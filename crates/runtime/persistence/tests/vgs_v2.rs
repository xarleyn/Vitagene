//! Portable `.vgs` v2 container tests: export/import/read preserving
//! checkpoint id, manifest, journal segments and branch metadata, plus
//! explicit major/minor/flags policy and corruption/limits handling.

use std::fs;

use tempfile::TempDir;
use vitagene_persistence::vgs::{
    VgsImportOptions, export_vgs_v2, read_vgs_bytes, read_vgs_v1_bytes, read_vgs_v1_file,
};
use vitagene_persistence::{
    CommitRequest, ImportCollisionPolicy, PersistenceError, WorldRepository,
};
use vitagene_protocol::snapshot_v2::{ReplayInputRecordV2, ReplaySegmentV2};
use vitagene_protocol::vgs::{VGS_FOOTER_LEN, VgsFooter, VgsHeader, VgsIndexV2, VgsLimits};
use vitagene_protocol::{
    BranchId, CheckpointId, Digest, ObjectKind, ProtocolError, WorldSnapshotV2,
};

fn branch(id: u128) -> BranchId {
    BranchId::from_u128(id)
}

fn engine() -> &'static str {
    "vitagene-vgs-v2-test"
}

fn v2_snapshot_with_journal() -> WorldSnapshotV2 {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    snapshot.replay.sealed_segments = vec![ReplaySegmentV2 {
        index: 0,
        records: vec![ReplayInputRecordV2 {
            seq: 1,
            tick: 10,
            phase: 1,
            kind_code: 4,
            kind_other_tag: Some(9),
            payload: vec![1, 2, 3],
        }],
    }];
    snapshot.replay.active_records = vec![ReplayInputRecordV2 {
        seq: 2,
        tick: 11,
        phase: 0,
        kind_code: 1,
        kind_other_tag: None,
        payload: vec![4, 5],
    }];
    snapshot.replay.cursor = 2;
    snapshot
}

fn v2_variant(base: &WorldSnapshotV2, tick: u64) -> WorldSnapshotV2 {
    let mut next = base.clone();
    next.scheduler.tick = tick;
    next.scheduler.sim_time_q32_32 = tick as i64 * 65_536;
    next.scheduler.sim_state_hash = Digest::from_bytes([tick as u8; 32]);
    next
}

fn original_footer(bytes: &[u8]) -> VgsFooter {
    VgsFooter::decode(&bytes[bytes.len() - VGS_FOOTER_LEN..]).unwrap()
}

fn wrap_with_index_v2(valid: &[u8], index_bytes: &[u8], index_offset: u64) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&valid[..index_offset as usize]);
    out.extend_from_slice(index_bytes);
    let total_file_length = out.len() as u64 + VGS_FOOTER_LEN as u64;
    let index_digest = Digest::from_bytes(*blake3::hash(index_bytes).as_bytes());
    let footer = VgsFooter {
        index_offset,
        index_length: index_bytes.len() as u64,
        total_file_length,
        index_digest,
    };
    out.extend_from_slice(&footer.encode());
    out
}

fn build_v2_export() -> (
    TempDir,
    Vec<u8>,
    WorldSnapshotV2,
    WorldSnapshotV2,
    CheckpointId,
    CheckpointId,
) {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let s1 = v2_snapshot_with_journal();
    let s2 = v2_variant(&s1, 9);
    let c1 = repo
        .commit_snapshot_v2(
            &s1,
            CommitRequest::manual(branch(1), None, engine())
                .with_branch_name("main")
                .with_created_at_unix(1_700_100_000)
                .with_pinned(true)
                .with_tags(vec!["v2".to_owned()]),
        )
        .unwrap();
    repo.create_branch(branch(2), "experiment", Some(c1))
        .unwrap();
    let c2 = repo
        .commit_snapshot_v2(
            &s2,
            CommitRequest::manual(branch(2), Some(c1), engine())
                .with_created_at_unix(1_700_100_200),
        )
        .unwrap();
    let out = dir.path().join("world-v2.vgs");
    let summary = repo.export_vgs_v2(&[c1, c2], &out).unwrap();
    assert_eq!(summary.root_count, 2);
    let bytes = fs::read(&out).unwrap();
    (dir, bytes, s1, s2, c1, c2)
}

#[test]
fn vgs_v2_roundtrip_preserves_ids_manifest_journal_and_branch_metadata() {
    let (dir, bytes, s1, s2, c1, c2) = build_v2_export();
    let validated = read_vgs_bytes(&bytes, &VgsLimits::default()).unwrap();
    assert_eq!(validated.header, VgsHeader::v2());
    assert_eq!(validated.header.major, 2);
    assert_eq!(validated.header.minor, 0);
    assert_eq!(validated.header.flags, 0);
    assert_eq!(validated.container_bytes, bytes.len() as u64);
    let roots: std::collections::BTreeSet<Digest> = validated.roots.iter().copied().collect();
    assert_eq!(roots.len(), 2);
    assert!(roots.contains(&c1.to_digest()));
    assert!(roots.contains(&c2.to_digest()));
    assert_eq!(validated.branches.len(), 2);
    let meta1 = validated
        .branches
        .iter()
        .find(|b| b.branch_id == branch(1))
        .unwrap();
    assert_eq!(meta1.name, "main");
    assert_eq!(meta1.head_checkpoint, Some(c1));
    assert_eq!(meta1.fork_checkpoint, None);
    assert_eq!(meta1.created_at, 1_700_100_000);
    let meta2 = validated
        .branches
        .iter()
        .find(|b| b.branch_id == branch(2))
        .unwrap();
    assert_eq!(meta2.name, "experiment");
    assert_eq!(meta2.head_checkpoint, Some(c2));
    assert_eq!(meta2.fork_checkpoint, Some(c1));

    let manifests = validated.root_manifests().unwrap();
    assert_eq!(manifests.len(), 2);
    let manifest1 = manifests
        .iter()
        .find(|m| m.checkpoint_id().unwrap() == c1)
        .unwrap();
    assert_eq!(manifest1.snapshot_schema_version, 2);
    assert_eq!(manifest1.state_hash, s1.state_hash().unwrap());
    assert_eq!(
        manifest1.encode_payload().unwrap(),
        repo_manifest_bytes(&dir, c1)
    );
    // Journal segment object is present with v2 schema and exact replay payload.
    let journal_desc = manifest1
        .sections
        .iter()
        .find(|d| d.kind == ObjectKind::JournalSegment.as_u16())
        .unwrap();
    assert_eq!(journal_desc.schema_version, 2);
    let journal_obj = validated.object(&journal_desc.object_digest).unwrap();
    assert_eq!(journal_obj.kind, ObjectKind::JournalSegment);
    assert_eq!(journal_obj.schema_version, 2);
    assert_eq!(journal_obj.payload, s1.replay.encode_payload().unwrap());

    // Export bytes are deterministic for the same roots.
    let repo = WorldRepository::open(dir.path()).unwrap();
    let out2 = dir.path().join("world-v2-again.vgs");
    export_vgs_v2(&repo, &[c2, c1], &out2, &VgsLimits::default()).unwrap();
    assert_eq!(fs::read(&out2).unwrap(), bytes);

    // Import into a fresh repository preserves IDs/manifests/journal/branches.
    let import_dir = TempDir::new().unwrap();
    let fresh = WorldRepository::open(import_dir.path()).unwrap();
    let summary = fresh
        .import_vgs(
            dir.path().join("world-v2.vgs"),
            &VgsImportOptions::default(),
        )
        .unwrap();
    assert_eq!(summary.root_count, 2);
    assert_eq!(summary.checkpoints_inserted, 2);
    assert_eq!(summary.branches_created, 2);
    assert_eq!(summary.objects_total, validated.objects.len());
    assert_eq!(fresh.branch_head(branch(1)).unwrap(), Some(c1));
    assert_eq!(fresh.branch_head(branch(2)).unwrap(), Some(c2));
    let fresh_branches = fresh.list_branches().unwrap();
    assert_eq!(fresh_branches.len(), 2);
    let b1 = fresh_branches.iter().find(|b| b.id == branch(1)).unwrap();
    assert_eq!(b1.name, "main");
    assert_eq!(b1.head_checkpoint, Some(c1));
    assert_eq!(b1.fork_checkpoint, None);
    assert_eq!(b1.created_at, 1_700_100_000);
    let b2 = fresh_branches.iter().find(|b| b.id == branch(2)).unwrap();
    assert_eq!(b2.name, "experiment");
    assert_eq!(b2.head_checkpoint, Some(c2));
    assert_eq!(b2.fork_checkpoint, Some(c1));
    let src_branches = repo.list_branches().unwrap();
    assert_eq!(
        b2.created_at,
        src_branches
            .iter()
            .find(|b| b.id == branch(2))
            .unwrap()
            .created_at
    );

    assert_eq!(
        fresh.load_manifest(c1).unwrap(),
        repo.load_manifest(c1).unwrap()
    );
    assert_eq!(
        fresh.load_manifest(c2).unwrap(),
        repo.load_manifest(c2).unwrap()
    );
    let loaded1 = fresh.load_checkpoint_v2(c1).unwrap();
    assert_eq!(loaded1, s1);
    assert_eq!(loaded1.replay, s1.replay);
    assert_eq!(fresh.load_checkpoint_v2(c2).unwrap(), s2);
    assert!(matches!(
        fresh.load_checkpoint(c1),
        Err(PersistenceError::Protocol(
            ProtocolError::UnsupportedSnapshotSchemaVersion(2)
        ))
    ));
    assert!(fresh.verify(true).unwrap().is_ok());

    // Idempotent re-import with SkipIdentical changes nothing.
    let skip = VgsImportOptions::new().with_collision_policy(ImportCollisionPolicy::SkipIdentical);
    let again = fresh
        .import_vgs(dir.path().join("world-v2.vgs"), &skip)
        .unwrap();
    assert_eq!(again.checkpoints_inserted, 0);
    assert_eq!(again.checkpoints_skipped, 2);
    assert_eq!(again.branches_created, 0);
}

fn repo_manifest_bytes(dir: &TempDir, id: CheckpointId) -> Vec<u8> {
    let repo = WorldRepository::open(dir.path()).unwrap();
    repo.load_manifest(id).unwrap().encode_payload().unwrap()
}

#[test]
fn vgs_v2_header_policy_and_v1_reader_refusal() {
    let (_dir, bytes, _s1, _s2, _c1, _c2) = build_v2_export();
    let limits = VgsLimits::default();
    let check = |mutated: &[u8]| read_vgs_bytes(mutated, &limits);

    // Unknown major -> explicit error.
    let mut major3 = bytes.clone();
    major3[8..10].copy_from_slice(&3u16.to_le_bytes());
    assert!(matches!(
        check(&major3),
        Err(PersistenceError::Protocol(ProtocolError::InvalidVgs(ref m)))
            if m.contains("unsupported .vgs major version 3")
    ));
    // Unknown required flag -> explicit error.
    let mut flags = bytes.clone();
    flags[12..16].copy_from_slice(&1u32.to_le_bytes());
    assert!(matches!(
        check(&flags),
        Err(PersistenceError::Protocol(ProtocolError::InvalidVgs(ref m)))
            if m.contains("unsupported .vgs flags 0x00000001")
    ));
    // Unknown additive minor with flags == 0 is accepted (same layout).
    let mut minor1 = bytes.clone();
    minor1[10..12].copy_from_slice(&1u16.to_le_bytes());
    let validated = check(&minor1).unwrap();
    assert_eq!(validated.header.minor, 1);
    // Unknown minor with unknown required flag is rejected.
    let mut minor1_flags1 = bytes.clone();
    minor1_flags1[10..12].copy_from_slice(&1u16.to_le_bytes());
    minor1_flags1[12..16].copy_from_slice(&1u32.to_le_bytes());
    assert!(check(&minor1_flags1).is_err());

    // Strict v1 reader refuses a v2 container without partial load.
    assert!(matches!(
        read_vgs_v1_bytes(&bytes, &limits),
        Err(PersistenceError::Protocol(ProtocolError::InvalidVgs(ref m)))
            if m.contains("unsupported .vgs major version 2")
    ));
    let path = _dir.path().join("world-v2.vgs");
    assert!(matches!(
        read_vgs_v1_file(&path, &limits),
        Err(PersistenceError::Protocol(ProtocolError::InvalidVgs(ref m)))
            if m.contains("unsupported .vgs major version 2")
    ));
}

#[test]
fn vgs_v2_corruption_limits_and_branch_metadata_validation() {
    let (_dir, bytes, _s1, _s2, _c1, _c2) = build_v2_export();
    let limits = VgsLimits::default();
    let check = |candidate: &[u8]| read_vgs_bytes(candidate, &limits);
    assert!(check(&bytes).is_ok());

    // Truncated footer / trailing byte / corrupted index digest.
    assert!(check(&bytes[..bytes.len() - 10]).is_err());
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(check(&trailing).is_err());
    let mut bad_index_digest = bytes.clone();
    let last = bad_index_digest.len() - 1;
    bad_index_digest[last] ^= 0xff;
    assert!(check(&bad_index_digest).is_err());

    // Corrupt compressed payload inside one record.
    let validated = check(&bytes).unwrap();
    let entry = validated
        .entries
        .iter()
        .find(|e| e.record_length > 80)
        .unwrap();
    let mut corrupt = bytes.clone();
    corrupt[entry.offset as usize + 70] ^= 0xff;
    assert!(check(&corrupt).is_err());

    // Limits: branches, entries, decompressed bytes, container bytes.
    let tiny_branches = VgsLimits {
        max_branches: 0,
        ..Default::default()
    };
    assert!(matches!(
        read_vgs_bytes(&bytes, &tiny_branches),
        Err(PersistenceError::Protocol(
            ProtocolError::LengthLimitExceeded {
                field: "vgs.branch_count",
                ..
            }
        ))
    ));
    let tiny_entries = VgsLimits {
        max_entries: 1,
        ..Default::default()
    };
    assert!(read_vgs_bytes(&bytes, &tiny_entries).is_err());
    let tiny_decompressed = VgsLimits {
        max_total_decompressed_bytes: 10,
        ..Default::default()
    };
    assert!(matches!(
        read_vgs_bytes(&bytes, &tiny_decompressed),
        Err(PersistenceError::SizeLimitExceeded { .. })
    ));
    let tiny_container = VgsLimits {
        max_container_bytes: 10,
        ..Default::default()
    };
    assert!(matches!(
        read_vgs_bytes(&bytes, &tiny_container),
        Err(PersistenceError::SizeLimitExceeded { .. })
    ));

    // Branch metadata referencing a checkpoint that is not a root is rejected.
    let footer = original_footer(&bytes);
    let index_start = footer.index_offset as usize;
    let index_end = index_start + footer.index_length as usize;
    let mut index = VgsIndexV2::decode(&bytes[index_start..index_end], &limits).unwrap();
    index.branches[0].head_checkpoint = Some(CheckpointId::from_bytes([0xee; 32]));
    let bad_index = index.encode(&limits).unwrap();
    let bad_meta = wrap_with_index_v2(&bytes, &bad_index, footer.index_offset);
    assert!(matches!(
        check(&bad_meta),
        Err(PersistenceError::Protocol(ProtocolError::InvalidVgs(ref m)))
            if m.contains("is not a root")
    ));
    // Validation is complete before import: nothing is registered in a fresh
    // repository on a corrupt v2 container.
    let import_dir = TempDir::new().unwrap();
    let fresh = WorldRepository::open(import_dir.path()).unwrap();
    assert!(
        fresh
            .import_vgs_bytes(&bad_meta, &VgsImportOptions::default())
            .is_err()
    );
    assert!(
        fresh
            .list_checkpoints(&Default::default())
            .unwrap()
            .is_empty()
    );
    assert!(fresh.list_branches().unwrap().is_empty());
}

#[test]
fn v1_fixture_and_v1_export_bytes_still_validate_with_strict_v1_reader() {
    let fixture = include_bytes!("fixtures/fixture_checkpoint.vgs");
    let validated = read_vgs_v1_bytes(fixture, &VgsLimits::default()).unwrap();
    assert_eq!(validated.header, VgsHeader::v1());
    assert_eq!(validated.roots.len(), 1);
    assert_eq!(validated.objects.len(), 17);
    assert!(validated.branches.is_empty());
    // Read via unified reader too.
    let unified = read_vgs_bytes(fixture, &VgsLimits::default()).unwrap();
    assert_eq!(unified.header, VgsHeader::v1());
}
