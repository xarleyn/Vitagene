//! Research artifact CAS store tests: dedup, quota reserve/settle, limits,
//! sidecar metadata link, pin-aware prune and blob verification.

use std::fs;

use tempfile::TempDir;
use vitagene_persistence::{
    CATALOG_FILENAME, PersistenceError, ResearchArtifact, ResearchArtifactLimits,
    ResearchArtifactStore, ResearchJob, SidecarContext, catalog::Catalog, validate_opaque_payload,
};
use vitagene_protocol::{BranchId, Digest, WorldId};

fn context(tick: u64) -> SidecarContext {
    SidecarContext::new(
        WorldId::from_bytes([3; 16]),
        BranchId::from_bytes([4; 16]),
        tick,
        "research",
        1,
    )
    .unwrap()
}

fn job(id: &str, pinned: bool, expires_at_tick: Option<u64>) -> ResearchJob {
    ResearchJob {
        job_id: id.to_owned(),
        context: context(10),
        label: "grid-job".to_owned(),
        state: "running".to_owned(),
        pinned,
        expires_at_tick,
        created_at: 0,
    }
}

fn artifact(
    id: &str,
    job_id: &str,
    bytes: &[u8],
    pinned: bool,
    expires_at_tick: Option<u64>,
) -> ResearchArtifact {
    ResearchArtifact {
        artifact_id: id.to_owned(),
        job_id: job_id.to_owned(),
        context: context(10),
        label: "metrics-series".to_owned(),
        media_type: "application/json".to_owned(),
        content_hash: Digest::from_bytes(*blake3::hash(bytes).as_bytes()),
        size_bytes: bytes.len() as u64,
        pinned,
        expires_at_tick,
        created_at: 0,
    }
}

#[test]
fn store_links_metadata_dedups_and_tracks_quota() {
    let dir = TempDir::new().unwrap();
    let catalog = Catalog::open(&dir.path().join(CATALOG_FILENAME)).unwrap();
    catalog
        .put_research_job(&job("job-1", false, None))
        .unwrap();
    let store = ResearchArtifactStore::open(dir.path()).unwrap();
    store
        .set_quota_limits(&catalog, Some(150), Some(200))
        .unwrap();

    let bytes = br#"{"schema":"vitagene.metrics-series","schema_version":1}"#;
    let first = store
        .put_artifact(
            &catalog,
            &artifact("art-1", "job-1", bytes, false, None),
            bytes,
        )
        .unwrap();
    assert!(first.created_object);
    assert!(!first.deduplicated);
    assert_eq!(first.raw_bytes, bytes.len() as u64);
    assert_eq!(first.quota.consumed, bytes.len() as u64);
    assert_eq!(first.quota.reserved, 0);
    assert_eq!(
        first.metadata.content_hash,
        artifact("art-1", "job-1", bytes, false, None).content_hash
    );
    assert!(store.object_exists(&first.metadata.content_hash));

    // Sidecar row carries metadata only and resolves through the job link.
    let listed = catalog.list_research_artifacts("job-1").unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].size_bytes, bytes.len() as u64);
    assert_eq!(listed[0].content_hash, first.metadata.content_hash);
    let all = catalog.list_all_research_artifacts().unwrap();
    assert_eq!(all.len(), 1);

    // Identical bytes under a new artifact id deduplicate the blob; quota is
    // not charged twice and reserved capacity is released.
    let second = store
        .put_artifact(
            &catalog,
            &artifact("art-2", "job-1", bytes, false, None),
            bytes,
        )
        .unwrap();
    assert!(!second.created_object);
    assert!(second.deduplicated);
    assert_eq!(second.quota.consumed, bytes.len() as u64);
    assert_eq!(second.quota.reserved, 0);
    assert_eq!(catalog.list_research_artifacts("job-1").unwrap().len(), 2);

    let ledger = catalog
        .list_quota_ledger("research_artifacts", "bytes")
        .unwrap();
    let ops: Vec<&str> = ledger
        .iter()
        .map(|entry| entry.operation.as_str())
        .collect();
    assert_eq!(
        ops,
        vec!["reserve", "consume_reserved", "reserve", "release_reserved"]
    );

    let stored = store.get_artifact(&second.metadata.content_hash).unwrap();
    assert_eq!(stored, bytes);
    let verification = store.verify_all(&catalog).unwrap();
    assert!(verification.is_ok(), "{verification:?}");
    assert_eq!(verification.referenced_objects, 1);
    assert_eq!(verification.verified_objects, 1);
}

#[test]
fn store_enforces_size_quota_hash_and_secret_limits() {
    let dir = TempDir::new().unwrap();
    let catalog = Catalog::open(&dir.path().join(CATALOG_FILENAME)).unwrap();
    catalog
        .put_research_job(&job("job-1", false, None))
        .unwrap();
    let limits = ResearchArtifactLimits {
        max_artifact_bytes: 16,
        ..ResearchArtifactLimits::default()
    };
    let store = ResearchArtifactStore::with_limits(dir.path(), limits).unwrap();
    store.set_quota_limits(&catalog, None, Some(20)).unwrap();

    // Per-artifact size ceiling.
    let too_big = vec![b'a'; 17];
    let err = store
        .put_artifact(
            &catalog,
            &artifact("art-big", "job-1", &too_big, false, None),
            &too_big,
        )
        .unwrap_err();
    assert!(matches!(err, PersistenceError::SizeLimitExceeded { .. }));

    // Declared size and content hash must match the payload.
    let bytes = b"0123456789abcdef";
    let mut wrong_hash = artifact("art-hash", "job-1", bytes, false, None);
    wrong_hash.content_hash = Digest::from_bytes([9; 32]);
    assert!(matches!(
        store.put_artifact(&catalog, &wrong_hash, bytes),
        Err(PersistenceError::InvalidRequest(_))
    ));
    let mut wrong_size = artifact("art-size", "job-1", bytes, false, None);
    wrong_size.size_bytes = 1;
    assert!(matches!(
        store.put_artifact(&catalog, &wrong_size, bytes),
        Err(PersistenceError::InvalidRequest(_))
    ));

    // Credential-like bytes are rejected before storage/quota reservation.
    let secret = b"password=hunter2";
    let err = store
        .put_artifact(
            &catalog,
            &artifact("art-secret", "job-1", secret, false, None),
            secret,
        )
        .unwrap_err();
    assert!(matches!(
        err,
        PersistenceError::SidecarSensitiveMaterial { .. }
    ));
    assert!(
        !store.object_exists(&artifact("art-secret", "job-1", secret, false, None).content_hash)
    );
    assert_eq!(store.quota_account(&catalog).unwrap().consumed, 0);

    // Quota hard limit is enforced atomically: reserve fails before publish.
    let first = store
        .put_artifact(
            &catalog,
            &artifact("art-a", "job-1", bytes, false, None),
            bytes,
        )
        .unwrap();
    assert!(first.created_object);
    let other = b"different-bytes!";
    let err = store
        .put_artifact(
            &catalog,
            &artifact("art-b", "job-1", other, false, None),
            other,
        )
        .unwrap_err();
    assert!(matches!(err, PersistenceError::SidecarQuotaExceeded { .. }));
    assert!(!store.object_exists(&artifact("art-b", "job-1", other, false, None).content_hash));
    assert_eq!(catalog.list_research_artifacts("job-1").unwrap().len(), 1);
    assert_eq!(store.quota_account(&catalog).unwrap().consumed, 16);
    assert_eq!(store.quota_account(&catalog).unwrap().reserved, 0);

    // Tampered blob is detected by verification and read.
    let path = store.object_path(&first.metadata.content_hash);
    let original = fs::read(&path).unwrap();
    fs::write(&path, b"tampered-bytes!!").unwrap();
    assert!(matches!(
        store.get_artifact(&first.metadata.content_hash),
        Err(PersistenceError::CorruptObject { .. })
    ));
    let verification = store.verify_all(&catalog).unwrap();
    assert!(!verification.is_ok());
    fs::write(&path, original).unwrap();
    assert!(store.verify_all(&catalog).unwrap().is_ok());
}

#[test]
fn store_pin_aware_prune_keeps_pinned_and_shared_blobs_and_refunds_quota() {
    let dir = TempDir::new().unwrap();
    let catalog = Catalog::open(&dir.path().join(CATALOG_FILENAME)).unwrap();
    catalog
        .put_research_job(&job("job-pinned", true, Some(20)))
        .unwrap();
    catalog
        .put_research_job(&job("job-expiring", false, Some(20)))
        .unwrap();
    let store = ResearchArtifactStore::open(dir.path()).unwrap();

    let shared = b"shared-blob-content";
    let unique = b"unique-expiring-blob";
    let pinned = store
        .put_artifact(
            &catalog,
            &artifact("art-shared-pinned", "job-pinned", shared, true, Some(20)),
            shared,
        )
        .unwrap();
    store
        .put_artifact(
            &catalog,
            &artifact(
                "art-shared-expiring",
                "job-expiring",
                shared,
                false,
                Some(20),
            ),
            shared,
        )
        .unwrap();
    let unique_meta = store
        .put_artifact(
            &catalog,
            &artifact(
                "art-unique-expiring",
                "job-expiring",
                unique,
                false,
                Some(20),
            ),
            unique,
        )
        .unwrap();
    assert_eq!(
        store.quota_account(&catalog).unwrap().consumed,
        (shared.len() + unique.len()) as u64
    );

    let report = store.prune_expired(&catalog, 20, &context(21)).unwrap();
    assert_eq!(report.metadata.artifacts_removed, 2);
    assert_eq!(report.metadata.jobs_removed, 1);
    assert_eq!(report.metadata.pinned_retained, 2);
    assert_eq!(report.objects_removed, 1);
    assert_eq!(report.bytes_freed, unique.len() as u64);
    assert_eq!(report.objects_retained, 1);
    assert_eq!(report.quota_refunded, unique.len() as u64);
    assert_eq!(
        store.quota_account(&catalog).unwrap().consumed,
        shared.len() as u64
    );

    // Pinned and shared blobs stay; the unique unpinned blob is gone.
    assert!(store.object_exists(&pinned.metadata.content_hash));
    assert!(!store.object_exists(&unique_meta.metadata.content_hash));
    assert_eq!(
        store.get_artifact(&pinned.metadata.content_hash).unwrap(),
        shared
    );
    assert_eq!(catalog.list_all_research_artifacts().unwrap().len(), 1);
    assert!(store.verify_all(&catalog).unwrap().is_ok());
    // Existing helper validation rejects obvious secret text in metadata.
    assert!(validate_opaque_payload(b"api_key=1", "test", 64).is_err());
}
