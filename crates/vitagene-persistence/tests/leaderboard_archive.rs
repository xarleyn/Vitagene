//! Leaderboard snapshot archive tests: sidecar v2/research artifact
//! roundtrip, tamper rejection, pin-aware prune and quota behavior (VIT-143).

use std::fs;

use tempfile::TempDir;
use vitagene_persistence::{
    CATALOG_FILENAME, LEADERBOARD_ARCHIVE_JOB_LABEL, LEADERBOARD_SNAPSHOT_LABEL,
    LEADERBOARD_SNAPSHOT_MEDIA_TYPE, LeaderboardArchive, PersistenceError,
    PublishLeaderboardSnapshot, ResearchArtifact, SidecarContext, catalog::Catalog,
};
use vitagene_protocol::career::{CareerCounters, CellCareerSummary};
use vitagene_protocol::leaderboard_archive::{
    LeaderboardCareerRefV1, LeaderboardSnapshotQueryV1, LeaderboardSnapshotRowV1,
    LeaderboardSnapshotV1, LeaderboardVersionsV1,
};
use vitagene_protocol::sim::{GenomeRefV1, SnapshotRefV1};
use vitagene_protocol::sim_v2_queries::{FitnessMetricsV1, ScorecardV1};
use vitagene_protocol::{BranchId, Digest, ProtocolError, WorldId};

fn world() -> WorldId {
    WorldId::from_bytes(*b"vitagene-test-w1")
}

fn branch() -> BranchId {
    BranchId::from_bytes(*b"vitagene-test-b1")
}

fn ctx(tick: u64) -> SidecarContext {
    SidecarContext::new(world(), branch(), tick, "leaderboard-archive", 0).unwrap()
}

fn make_snapshot(tick: u64, state_tag: u8) -> LeaderboardSnapshotV1 {
    let genome = GenomeRefV1::new(1, Digest::from_bytes([0x11; 32]));
    let sample = CellCareerSummary {
        cell_id: 7,
        genome: genome.clone(),
        lineage_id: 0,
        parent: None,
        birth_depth: 0,
        birth_tick: 0,
        observed_from: 0,
        age_ticks: tick,
        death: None,
        counts: CareerCounters {
            actions: 3,
            ..CareerCounters::default()
        },
    };
    let scorecard = ScorecardV1 {
        sample: sample.clone(),
        living: 1,
        dead: 0,
        partial: 0,
        total_ticks: tick,
        max_age: tick,
        median_age: tick,
        max_depth: 0,
        totals: sample.counts.clone(),
        metrics: FitnessMetricsV1::default(),
        rank: 1,
        pareto: Some(false),
        preview: None,
    };
    let row = LeaderboardSnapshotRowV1 {
        career_ref: LeaderboardCareerRefV1::from_sample(&sample),
        scorecard,
    };
    LeaderboardSnapshotV1::new(
        world(),
        branch(),
        tick,
        Digest::from_bytes([state_tag; 32]),
        SnapshotRefV1 {
            world_epoch: 0,
            branch_id: branch(),
            tick,
            revision: 0,
            snapshot_token: None,
        },
        LeaderboardVersionsV1::current(1, Digest::from_bytes([0x33; 32]), 1, 1),
        LeaderboardSnapshotQueryV1::default_cells(),
        60,
        1,
        0,
        vec![row],
    )
    .sealed()
    .unwrap()
}

#[test]
fn publish_load_and_verify_roundtrip_through_sidecar_research_artifacts() {
    let dir = TempDir::new().unwrap();
    let catalog = Catalog::open(&dir.path().join(CATALOG_FILENAME)).unwrap();
    let archive = LeaderboardArchive::open(dir.path()).unwrap();
    let snapshot = make_snapshot(10, 0x44);
    let request = PublishLeaderboardSnapshot::new("job-1", "snap-1", ctx(10));
    let published = archive
        .publish_snapshot(&catalog, &snapshot, &request)
        .unwrap();
    assert!(published.created_object);
    assert!(!published.deduplicated);
    assert_eq!(published.metadata.label, LEADERBOARD_SNAPSHOT_LABEL);
    assert_eq!(
        published.metadata.media_type,
        LEADERBOARD_SNAPSHOT_MEDIA_TYPE
    );
    let canonical = snapshot.to_canonical_json().unwrap();
    assert_eq!(published.raw_bytes, canonical.len() as u64);
    assert_eq!(
        published.artifact_digest.to_hex(),
        blake3::hash(canonical.as_bytes()).to_hex().to_string()
    );
    assert!(published.metadata.pinned);
    assert_eq!(published.quota.consumed, canonical.len() as u64);
    assert!(archive.store().object_exists(&published.artifact_digest));

    let job = catalog.get_research_job("job-1").unwrap();
    assert_eq!(job.label, LEADERBOARD_ARCHIVE_JOB_LABEL);
    assert_eq!(job.state, "archived");
    assert!(job.pinned);
    assert_eq!(catalog.list_research_artifacts("job-1").unwrap().len(), 1);
    assert_eq!(archive.list_snapshot_artifacts(&catalog).unwrap().len(), 1);

    let loaded = archive.load_snapshot(&catalog, "snap-1").unwrap();
    assert_eq!(loaded.snapshot, snapshot);
    assert_eq!(loaded.canonical_json, canonical);
    assert_eq!(
        loaded.snapshot_digest,
        Digest::from_hex(&snapshot.digest).unwrap()
    );
    assert_eq!(loaded.metadata.artifact_id, "snap-1");
    let verification = archive.verify_all(&catalog).unwrap();
    assert!(verification.is_ok(), "{verification:?}");
    assert_eq!(verification.artifacts_referenced, 1);
    assert_eq!(verification.valid_artifacts, 1);

    // Idempotent re-publish of the same artifact id/content.
    let replay = archive
        .publish_snapshot(&catalog, &snapshot, &request)
        .unwrap();
    assert!(replay.deduplicated);
    assert!(!replay.created_object);
    assert_eq!(replay.metadata.artifact_id, "snap-1");
    assert_eq!(replay.quota.consumed, canonical.len() as u64);

    // Reusing the artifact id for different content is a typed conflict.
    let other = make_snapshot(11, 0x45);
    let conflict = archive
        .publish_snapshot(
            &catalog,
            &other,
            &PublishLeaderboardSnapshot::new("job-1", "snap-1", ctx(11)),
        )
        .unwrap_err();
    assert!(matches!(
        conflict,
        PersistenceError::SidecarConflict {
            kind: "research_artifact",
            ..
        }
    ));

    // Context world/branch must match the snapshot.
    let wrong_context = SidecarContext::new(
        world(),
        BranchId::from_bytes([9; 16]),
        10,
        "leaderboard-archive",
        0,
    )
    .unwrap();
    let mismatch = archive
        .publish_snapshot(
            &catalog,
            &snapshot,
            &PublishLeaderboardSnapshot::new("job-2", "snap-wrong", wrong_context),
        )
        .unwrap_err();
    assert!(matches!(mismatch, PersistenceError::SidecarConflict { .. }));
    assert!(archive.list_snapshot_artifacts(&catalog).unwrap().len() == 1);
}

#[test]
fn tampered_blob_and_tampered_snapshot_digest_are_rejected_with_typed_errors() {
    let dir = TempDir::new().unwrap();
    let catalog = Catalog::open(&dir.path().join(CATALOG_FILENAME)).unwrap();
    let archive = LeaderboardArchive::open(dir.path()).unwrap();
    let snapshot = make_snapshot(10, 0x44);
    let request = PublishLeaderboardSnapshot::new("job-1", "snap-1", ctx(10));
    let published = archive
        .publish_snapshot(&catalog, &snapshot, &request)
        .unwrap();
    let blob_path = archive
        .store()
        .object_path(&published.metadata.content_hash);
    let original = fs::read(&blob_path).unwrap();

    // Tampering the blob bytes is a typed CorruptObject on load and verify.
    fs::write(&blob_path, b"tampered-snapshot-bytes").unwrap();
    let error = archive.load_snapshot(&catalog, "snap-1").unwrap_err();
    assert!(matches!(error, PersistenceError::CorruptObject { .. }));
    let report = archive.verify_all(&catalog).unwrap();
    assert!(!report.is_ok());
    assert_eq!(report.corrupt_objects.len(), 1);
    fs::write(&blob_path, &original).unwrap();
    assert!(archive.verify_all(&catalog).unwrap().is_ok());

    // Store modified canonical JSON under a new matching blob hash while
    // keeping the old snapshot digest: the blob hash matches metadata, but
    // the snapshot digest check rejects it with Protocol(DigestMismatch).
    let mut tampered = snapshot.clone();
    tampered.state_hash = Digest::from_bytes([0x99; 32]);
    let bytes = format!("{}\n", serde_json::to_string_pretty(&tampered).unwrap());
    let tampered_digest = Digest::from_bytes(*blake3::hash(bytes.as_bytes()).as_bytes());
    let artifact = ResearchArtifact {
        artifact_id: "snap-bad-digest".to_owned(),
        job_id: "job-1".to_owned(),
        context: ctx(10),
        label: LEADERBOARD_SNAPSHOT_LABEL.to_owned(),
        media_type: LEADERBOARD_SNAPSHOT_MEDIA_TYPE.to_owned(),
        content_hash: tampered_digest,
        size_bytes: bytes.len() as u64,
        pinned: true,
        expires_at_tick: None,
        created_at: 0,
    };
    archive
        .store()
        .put_artifact(&catalog, &artifact, bytes.as_bytes())
        .unwrap();
    let error = archive
        .load_snapshot(&catalog, "snap-bad-digest")
        .unwrap_err();
    assert!(matches!(
        error,
        PersistenceError::Protocol(ProtocolError::DigestMismatch { .. })
    ));
    let report = archive.verify_all(&catalog).unwrap();
    assert!(!report.is_ok());
    assert_eq!(report.valid_artifacts, 1);
    assert!(
        report
            .invalid_artifacts
            .iter()
            .any(|issue| issue.code == "digest_mismatch")
    );
}

#[test]
fn pinned_snapshots_survive_prune_and_quota_pressure_until_unpinned() {
    let dir = TempDir::new().unwrap();
    let catalog = Catalog::open(&dir.path().join(CATALOG_FILENAME)).unwrap();
    let archive = LeaderboardArchive::open(dir.path()).unwrap();
    let pinned_snapshot = make_snapshot(10, 0x44);
    let unpinned_snapshot = make_snapshot(10, 0x45);
    let pinned_req = PublishLeaderboardSnapshot::new("job-pinned", "art-pinned", ctx(10))
        .pinned(true)
        .expires_at_tick(Some(20));
    let unpinned_req = PublishLeaderboardSnapshot::new("job-unpinned", "art-unpinned", ctx(10))
        .pinned(false)
        .expires_at_tick(Some(20));
    let pinned = archive
        .publish_snapshot(&catalog, &pinned_snapshot, &pinned_req)
        .unwrap();
    let unpinned = archive
        .publish_snapshot(&catalog, &unpinned_snapshot, &unpinned_req)
        .unwrap();
    let pinned_size = pinned.raw_bytes;
    let unpinned_size = unpinned.raw_bytes;
    assert_eq!(unpinned.quota.consumed, pinned_size + unpinned_size);

    // Quota hard limit below consumed: existing pinned data stays readable,
    // new writes fail typed without deleting anything.
    archive.set_quota_limits(&catalog, None, Some(16)).unwrap();
    assert_eq!(
        archive.quota_account(&catalog).unwrap().consumed,
        pinned_size + unpinned_size
    );
    let third = make_snapshot(12, 0x46);
    let error = archive
        .publish_snapshot(
            &catalog,
            &third,
            &PublishLeaderboardSnapshot::new("job-third", "art-third", ctx(12)),
        )
        .unwrap_err();
    assert!(matches!(
        error,
        PersistenceError::SidecarQuotaExceeded { .. }
    ));
    assert!(matches!(
        catalog.get_research_job("job-third"),
        Err(PersistenceError::SidecarNotFound { .. })
    ));
    assert!(archive.load_snapshot(&catalog, "art-pinned").is_ok());
    assert!(archive.load_snapshot(&catalog, "art-unpinned").is_ok());

    // Dry-run preview does not mutate, apply removes only expired unpinned.
    let preview = archive.preview_prune_expired(&catalog, 20).unwrap();
    assert_eq!(preview.metadata.artifacts_removed, 1);
    assert_eq!(preview.metadata.pinned_retained, 2);
    assert_eq!(preview.objects_removed, 1);
    assert_eq!(preview.bytes_freed, unpinned_size);
    assert_eq!(preview.quota_refunded, unpinned_size);
    assert!(catalog.get_research_artifact("art-unpinned").is_ok());

    let report = archive.prune_expired(&catalog, 20, &ctx(21)).unwrap();
    assert_eq!(report.metadata.artifacts_removed, 1);
    assert_eq!(report.metadata.pinned_retained, 2);
    assert_eq!(report.objects_removed, 1);
    assert_eq!(report.bytes_freed, unpinned_size);
    assert_eq!(report.bytes_freed, unpinned_size);
    assert_eq!(report.objects_retained, 1);
    assert_eq!(report.quota_refunded, unpinned_size);
    assert!(archive.load_snapshot(&catalog, "art-pinned").is_ok());
    let missing = archive.load_snapshot(&catalog, "art-unpinned").unwrap_err();
    assert!(matches!(missing, PersistenceError::SidecarNotFound { .. }));
    assert_eq!(
        archive.quota_account(&catalog).unwrap().consumed,
        pinned_size
    );
    assert!(archive.store().object_exists(&pinned.artifact_digest));
    assert!(!archive.store().object_exists(&unpinned.artifact_digest));

    // Unpinning makes the expired pinned row eligible for a later prune and
    // refunds its final unique bytes.
    let unpinned_now = archive
        .set_snapshot_pinned(&catalog, "art-pinned", false)
        .unwrap();
    assert!(!unpinned_now.pinned);
    let final_report = archive.prune_expired(&catalog, 20, &ctx(21)).unwrap();
    assert_eq!(final_report.metadata.artifacts_removed, 1);
    assert_eq!(final_report.objects_removed, 1);
    assert_eq!(final_report.quota_refunded, pinned_size);
    assert_eq!(archive.quota_account(&catalog).unwrap().consumed, 0);
    assert!(
        archive
            .list_snapshot_artifacts(&catalog)
            .unwrap()
            .is_empty()
    );
}
