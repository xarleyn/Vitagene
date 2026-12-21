//! Deep verify tests: decode all v1/v2 sections, distinguish CAS hash
//! corruption from validly-hashed malformed section payloads, and check
//! snapshot/manifest invariants.

use std::fs;

use tempfile::TempDir;
use vitagene_persistence::catalog::{CommitInput, ObjectRecord};
use vitagene_persistence::{CommitRequest, WorldRepository};
use vitagene_protocol::{
    BranchId, CheckpointReason, GenerationMetricsV1, JournalCursorV1, ManifestV1, ObjectKind,
    SectionDescriptorV1, V1_SCHEMA_VERSION, WorldSnapshot, WorldSnapshotV2, compute_content_digest,
    compute_state_hash,
};

fn branch(id: u128) -> BranchId {
    BranchId::from_u128(id)
}

#[test]
fn deep_verify_decodes_v1_and_v2_sections_and_counts() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let v1 = WorldSnapshot::fixture_v1();
    let c1 = repo
        .commit_snapshot(
            &v1,
            CommitRequest::manual(branch(1), None, "test-deep").with_branch_name("main"),
        )
        .unwrap();
    let mut v2 = WorldSnapshotV2::fixture_v2();
    v2.world_config.world_id = v1.world_config.world_id;
    v2.scheduler.tick = 5;
    let c2 = repo
        .commit_snapshot_v2(
            &v2,
            CommitRequest::manual(branch(2), None, "test-deep").with_branch_name("v2"),
        )
        .unwrap();

    let quick = repo.verify(false).unwrap();
    assert!(quick.is_ok());
    assert_eq!(quick.sections_checked, 0);
    assert!(quick.snapshot_issues.is_empty());

    let full = repo.verify(true).unwrap();
    assert!(full.is_ok(), "full report: {full:?}");
    assert_eq!(full.checkpoints_checked, 2);
    assert!(full.sections_checked > 0);
    assert!(full.snapshot_issues.is_empty());
    assert!(full.corrupt_objects.is_empty());

    let h1 = repo.verify_checkpoint(c1).unwrap();
    let h2 = repo.verify_checkpoint(c2).unwrap();
    assert!(h1.healthy, "{h1:?}");
    assert!(h2.healthy, "{h2:?}");
}

#[test]
fn deep_verify_distinguishes_hash_mismatch_from_section_payload_corruption() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = WorldSnapshot::fixture_v1();
    let c1 = repo
        .commit_snapshot(
            &snapshot,
            CommitRequest::manual(branch(1), None, "test-deep").with_branch_name("main"),
        )
        .unwrap();

    // 1. Tamper compressed payload bytes: CAS content hash/decompression error.
    let manifest = repo.load_manifest(c1).unwrap();
    let tile = manifest
        .sections
        .iter()
        .find(|desc| desc.kind == ObjectKind::FieldTile.as_u16())
        .unwrap();
    let digest = tile.object_digest;
    let path = repo.cas().object_path(&digest);
    let original = fs::read(&path).unwrap();
    let mut tampered = original.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0xff;
    tampered[64 + (original.len() - 64) / 2] ^= 0x55;
    fs::write(&path, &tampered).unwrap();

    let quick = repo.verify(false).unwrap();
    assert!(
        quick.is_ok(),
        "quick verify should stay framing-only: {quick:?}"
    );
    let full = repo.verify(true).unwrap();
    assert!(!full.is_ok());
    assert!(
        full.corrupt_objects.iter().any(|c| c.digest == digest),
        "hash/decompression corruption must be a corrupt object: {full:?}"
    );
    assert!(
        full.snapshot_issues.is_empty(),
        "CAS corruption must not be mislabeled as a snapshot decode issue: {full:?}"
    );
    let health = repo.verify_checkpoint(c1).unwrap();
    assert!(!health.healthy);
    assert!(health.corrupt_objects.iter().any(|c| c.digest == digest));
    fs::write(&path, &original).unwrap();
    assert!(repo.verify(true).unwrap().is_ok());

    // 2. Validly-hashed CAS object with malformed section payload: object
    // hash is correct, but full snapshot decoding must fail as a snapshot
    // issue rather than a corrupt object.
    let malformed_payload = b"not-a-canonical-field-tile-payload".to_vec();
    let put = repo
        .cas()
        .put_raw(
            ObjectKind::FieldTile,
            V1_SCHEMA_VERSION,
            &malformed_payload,
            6,
        )
        .unwrap();
    let desc = SectionDescriptorV1::new(
        ObjectKind::FieldTile,
        V1_SCHEMA_VERSION,
        0u64.to_le_bytes().to_vec(),
        put.digest,
        true,
    );
    let descriptors = vec![desc];
    let state_hash = compute_state_hash(&descriptors).unwrap();
    let bad_manifest = ManifestV1 {
        schema_version: 1,
        world_id: snapshot.world_config.world_id,
        branch_id: branch(9),
        tick: 7,
        sim_time_q32_32: 0,
        reasons: vec![CheckpointReason::Manual],
        parent_checkpoint_id: None,
        engine_build_id: "bad-section-test".to_owned(),
        ruleset_hash: snapshot.world_config.ruleset_hash,
        isa_version: snapshot.world_config.isa_version,
        snapshot_schema_version: 1,
        determinism_profile: snapshot.world_config.determinism_profile.clone(),
        generation_metrics: GenerationMetricsV1::default(),
        journal_cursor: JournalCursorV1::default(),
        state_hash,
        sections: descriptors.clone(),
    };
    let manifest_payload = bad_manifest.encode_payload().unwrap();
    let manifest_put = repo
        .cas()
        .put_raw(
            ObjectKind::Manifest,
            V1_SCHEMA_VERSION,
            &manifest_payload,
            6,
        )
        .unwrap();
    let checkpoint_id = bad_manifest.checkpoint_id().unwrap();
    assert_eq!(manifest_put.digest, checkpoint_id.to_digest());
    assert_eq!(
        digest_of_desc(&descriptors[0]),
        put.digest,
        "descriptor digest sanity"
    );
    // Manifest digest must equal content digest of its canonical payload.
    assert_eq!(
        compute_content_digest(ObjectKind::Manifest, 1, &manifest_payload),
        manifest_put.digest
    );
    let input = CommitInput {
        world_id: snapshot.world_config.world_id,
        world_config_version: 1,
        branch_id: branch(9),
        branch_name: "bad".to_owned(),
        expected_head: None,
        checkpoint_id,
        parent_id: None,
        tick: 7,
        state_hash,
        pinned: false,
        tags: Vec::new(),
        objects: vec![
            ObjectRecord {
                digest: manifest_put.digest,
                kind: ObjectKind::Manifest,
                schema_version: 1,
                raw_bytes: manifest_put.raw_bytes,
                stored_bytes: manifest_put.stored_bytes,
            },
            ObjectRecord {
                digest: put.digest,
                kind: ObjectKind::FieldTile,
                schema_version: 1,
                raw_bytes: put.raw_bytes,
                stored_bytes: put.stored_bytes,
            },
        ],
        created_at: Some(0),
        provenance: None,
    };
    repo.catalog().commit(&input).unwrap();

    let full = repo.verify(true).unwrap();
    assert!(!full.is_ok());
    assert!(
        full.corrupt_objects.is_empty(),
        "validly-hashed malformed payload is not a CAS hash mismatch: {full:?}"
    );
    assert!(
        full.missing_objects.is_empty(),
        "object is present: {full:?}"
    );
    assert!(
        full.snapshot_issues
            .iter()
            .any(|issue| issue.contains("decode failed") && issue.contains(&checkpoint_id.to_hex())),
        "expected snapshot decode issue: {full:?}"
    );
    let health = repo.verify_checkpoint(checkpoint_id).unwrap();
    assert!(!health.healthy);
    assert!(health.corrupt_objects.is_empty());
    assert!(
        health
            .issues
            .iter()
            .any(|issue| issue.contains("decode failed")),
        "health issues: {health:?}"
    );
}

fn digest_of_desc(desc: &SectionDescriptorV1) -> vitagene_protocol::Digest {
    desc.object_digest
}
