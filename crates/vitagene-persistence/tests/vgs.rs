//! Portable `.vgs` container writer/reader validation tests.

use std::fs;

use proptest::prelude::*;
use tempfile::TempDir;
use vitagene_persistence::cas::CasStore;
use vitagene_persistence::vgs::{ValidatedVgs, export_vgs, read_vgs_bytes, read_vgs_file};
use vitagene_persistence::{CheckpointFilter, CommitRequest, PersistenceError, WorldRepository};
use vitagene_protocol::canonical::Encoder;
use vitagene_protocol::vgs::{
    VGIX_VERSION_V1, VGS_FOOTER_LEN, VGS_HEADER_LEN, VgsFooter, VgsHeader, VgsIndex, VgsIndexEntry,
    VgsLimits,
};
use vitagene_protocol::{BranchId, CheckpointId, Digest, ObjectKind, WorldSnapshot};

fn fixture() -> WorldSnapshot {
    WorldSnapshot::fixture_v1()
}

fn commit_manual(
    repo: &WorldRepository,
    snapshot: &WorldSnapshot,
    branch_id: BranchId,
    expected_head: Option<CheckpointId>,
) -> CheckpointId {
    repo.commit_snapshot(
        snapshot,
        CommitRequest::manual(branch_id, expected_head, "vitagene-test-build"),
    )
    .unwrap()
}

fn original_footer(bytes: &[u8]) -> VgsFooter {
    VgsFooter::decode(&bytes[bytes.len() - VGS_FOOTER_LEN..]).unwrap()
}

fn original_index(bytes: &[u8]) -> VgsIndex {
    let footer = original_footer(bytes);
    let start = footer.index_offset as usize;
    let end = start + footer.index_length as usize;
    VgsIndex::decode(&bytes[start..end], &VgsLimits::default()).unwrap()
}

/// Wrap the original record region with a replacement index and matching
/// footer.
fn wrap_with_index(valid: &[u8], index_bytes: &[u8]) -> Vec<u8> {
    let footer = original_footer(valid);
    let index_offset = footer.index_offset as usize;
    let mut out = Vec::new();
    out.extend_from_slice(&valid[..VGS_HEADER_LEN]);
    out.extend_from_slice(&valid[VGS_HEADER_LEN..index_offset]);
    out.extend_from_slice(index_bytes);
    let total_file_length = out.len() as u64 + VGS_FOOTER_LEN as u64;
    let index_digest = Digest::from_bytes(*blake3::hash(index_bytes).as_bytes());
    let new_footer = VgsFooter {
        index_offset: index_offset as u64,
        index_length: index_bytes.len() as u64,
        total_file_length,
        index_digest,
    };
    out.extend_from_slice(&new_footer.encode());
    out
}

#[test]
fn export_validate_single_and_multiple_roots() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = fixture();
    let branch = BranchId::from_u128(1);
    let c1 = commit_manual(&repo, &snapshot, branch, None);
    let mut changed = snapshot.clone();
    changed.cell_pages[0].energy_q16_16[0] += 1;
    let c2 = commit_manual(&repo, &changed, branch, Some(c1));

    let output = dir.path().join("exports").join("single.vgs");
    let summary = export_vgs(&repo, &[c1], &output, &VgsLimits::default()).unwrap();
    assert_eq!(summary.root_count, 1);
    assert_eq!(summary.object_count, 17); // manifest + 16 sections
    assert_eq!(summary.total_bytes, fs::metadata(&output).unwrap().len());
    assert!(summary.decompressed_bytes > summary.total_bytes);

    let validated = read_vgs_file(&output, &VgsLimits::default()).unwrap();
    assert_eq!(validated.header, VgsHeader::v1());
    assert_eq!(validated.roots, vec![c1.to_digest()]);
    assert_eq!(validated.entries.len(), 17);
    assert_eq!(validated.objects.len(), 17);
    let manifests = validated.root_manifests().unwrap();
    assert_eq!(manifests.len(), 1);
    assert_eq!(manifests[0].checkpoint_id().unwrap(), c1);
    assert_eq!(manifests[0].state_hash, snapshot.state_hash().unwrap());
    assert!(validated.objects.contains_key(&c1.to_digest()));
    assert!(!validated.objects.contains_key(&c2.to_digest()));
    assert_eq!(
        validated.object(&c1.to_digest()).unwrap().kind,
        ObjectKind::Manifest
    );

    // All entries are sorted by digest and records are strictly encoded once.
    let digests: Vec<Digest> = validated.entries.iter().map(|e| e.digest).collect();
    let mut sorted = digests.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(digests, sorted);

    // Multiple roots deduplicate shared objects.
    let output2 = dir.path().join("exports").join("multi.vgs");
    let summary2 = export_vgs(&repo, &[c2, c1], &output2, &VgsLimits::default()).unwrap();
    assert_eq!(summary2.root_count, 2);
    // 2 manifests + 15 shared sections + old page + new page = 19.
    assert_eq!(summary2.object_count, 19);
    let multi = read_vgs_file(&output2, &VgsLimits::default()).unwrap();
    assert_eq!(multi.roots.len(), 2);
    assert_eq!(multi.entries.len(), 19);
    let root_manifests = multi.root_manifests().unwrap();
    assert_eq!(root_manifests.len(), 2);
    assert_ne!(root_manifests[0].state_hash, root_manifests[1].state_hash);
    // c1 state still readable via validated payloads.
    assert_eq!(repo.load_checkpoint(c1).unwrap(), snapshot);
    assert_eq!(repo.load_checkpoint(c2).unwrap(), changed);

    // Store validated objects into a fresh CAS (object-store half of import).
    let cas_dir = TempDir::new().unwrap();
    let cas = CasStore::new(cas_dir.path()).unwrap();
    let imported = multi.store_objects_in_cas(&cas, 6).unwrap();
    assert_eq!(imported.objects_total, 19);
    assert_eq!(imported.objects_created, 19);
    let again = multi.store_objects_in_cas(&cas, 3).unwrap();
    assert_eq!(again.objects_created, 0);
    for (digest, object) in &multi.objects {
        assert_eq!(cas.get_payload(digest).unwrap(), object.payload);
    }
    assert_eq!(
        multi.object(&c2.to_digest()).unwrap().payload,
        root_manifests
            .iter()
            .find(|m| m.checkpoint_id().unwrap() == c2)
            .unwrap()
            .encode_payload()
            .unwrap()
    );
    assert!(repo.verify(true).unwrap().is_ok());
    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter::default())
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn export_requires_non_empty_existing_checkpoints() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = fixture();
    let out = dir.path().join("empty.vgs");
    assert!(matches!(
        export_vgs(&repo, &[], &out, &VgsLimits::default()),
        Err(PersistenceError::InvalidRequest(_))
    ));
    let missing = CheckpointId::from_bytes([0x42; 32]);
    assert!(matches!(
        export_vgs(&repo, &[missing], &out, &VgsLimits::default()),
        Err(PersistenceError::CheckpointNotFound { .. })
    ));
    let c1 = commit_manual(&repo, &snapshot, BranchId::from_u128(1), None);
    let summary = export_vgs(&repo, &[c1, c1], &out, &VgsLimits::default()).unwrap();
    assert_eq!(summary.root_count, 1);
    assert!(out.is_file());
}

#[test]
fn reader_rejects_malformed_containers() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = fixture();
    let c1 = commit_manual(&repo, &snapshot, BranchId::from_u128(1), None);
    let out = dir.path().join("valid.vgs");
    export_vgs(&repo, &[c1], &out, &VgsLimits::default()).unwrap();
    let valid = fs::read(&out).unwrap();
    let limits = VgsLimits::default();
    let check = |bytes: &[u8]| read_vgs_bytes(bytes, &limits);
    assert!(check(&valid).is_ok());

    // Bad magic / unsupported major / truncated header / truncated footer.
    let mut bad = valid.clone();
    bad[0] = b'X';
    assert!(check(&bad).is_err());

    let mut bad_major = valid.clone();
    // Header major lives at offset 8 (two little-endian bytes = 1).
    bad_major[8] = 3;
    assert!(check(&bad_major).is_err());

    assert!(check(&valid[..VGS_HEADER_LEN - 1]).is_err());
    assert!(check(&valid[..valid.len() - 10]).is_err());

    // Trailing byte after the footer.
    let mut trailing = valid.clone();
    trailing.push(0);
    assert!(check(&trailing).is_err());

    // Footer layout mismatch (total_file_length field).
    let mut bad_total = valid.clone();
    let total_off = valid.len() - VGS_FOOTER_LEN + 24;
    bad_total[total_off] ^= 1;
    assert!(check(&bad_total).is_err());

    // Footer index digest mismatch.
    let mut bad_index_digest = valid.clone();
    bad_index_digest[valid.len() - 1] ^= 0xff;
    assert!(check(&bad_index_digest).is_err());

    // Corrupt a compressed payload inside a record.
    let index = original_index(&valid);
    let first = index.entries[0];
    let mut corrupt_record = valid.clone();
    corrupt_record[first.offset as usize + 70] ^= 0xff;
    assert!(check(&corrupt_record).is_err());

    // Overlapping record ranges.
    let mut overlap = original_index(&valid);
    assert!(overlap.entries.len() >= 2);
    let (off0, len0) = (overlap.entries[0].offset, overlap.entries[0].record_length);
    overlap.entries[1].offset = off0;
    overlap.entries[1].record_length = len0;
    let overlap_index = overlap.encode(&limits).unwrap();
    let overlap_bytes = wrap_with_index(&valid, &overlap_index);
    assert!(check(&overlap_bytes).is_err());

    // Missing dependency object (removed from index, still physically in the
    // record region as a gap, so only closure validation catches it).
    let mut missing = original_index(&valid);
    let root = c1.to_digest();
    let removed_idx = missing
        .entries
        .iter()
        .position(|e| e.digest != root)
        .unwrap();
    let removed = missing.entries.remove(removed_idx);
    let missing_index = missing.encode(&limits).unwrap();
    let missing_bytes = wrap_with_index(&valid, &missing_index);
    assert!(check(&missing_bytes).is_err());
    assert!(removed.digest != root);

    // Duplicate digest entries in a raw VGIX index.
    let mut enc = Encoder::new();
    enc.write_raw(b"VGIX");
    enc.write_u16(VGIX_VERSION_V1);
    enc.write_u16(0);
    enc.write_u32(1);
    enc.write_u32(2);
    enc.write_digest(&root);
    let mut entry_bytes = Vec::new();
    VgsIndexEntry {
        digest: root,
        offset: VGS_HEADER_LEN as u64,
        record_length: 64,
    }
    .encode_into(&mut entry_bytes);
    enc.write_raw(&entry_bytes);
    enc.write_raw(&entry_bytes);
    let dup_bytes = wrap_with_index(&valid, &enc.into_bytes());
    assert!(check(&dup_bytes).is_err());

    // Root is not a manifest object.
    let mut bad_root = original_index(&valid);
    let non_manifest = bad_root
        .entries
        .iter()
        .find(|e| e.digest != root)
        .unwrap()
        .digest;
    bad_root.roots = vec![non_manifest];
    let bad_root_index = bad_root.encode(&limits).unwrap();
    let bad_root_bytes = wrap_with_index(&valid, &bad_root_index);
    assert!(check(&bad_root_bytes).is_err());

    // Limits: container bytes, entries, total decompressed bytes.
    let tiny_container = VgsLimits {
        max_container_bytes: 10,
        ..Default::default()
    };
    assert!(matches!(
        read_vgs_bytes(&valid, &tiny_container),
        Err(PersistenceError::SizeLimitExceeded { .. })
    ));
    let tiny_entries = VgsLimits {
        max_entries: 1,
        ..Default::default()
    };
    assert!(read_vgs_bytes(&valid, &tiny_entries).is_err());
    let tiny_decompressed = VgsLimits {
        max_total_decompressed_bytes: 10,
        ..Default::default()
    };
    assert!(matches!(
        read_vgs_bytes(&valid, &tiny_decompressed),
        Err(PersistenceError::SizeLimitExceeded { .. })
    ));

    // File reader path errors.
    assert!(matches!(
        read_vgs_file(dir.path().join("does-not-exist.vgs"), &limits),
        Err(PersistenceError::Io { .. })
    ));
}

fn make_valid_vgs_bytes() -> Vec<u8> {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = fixture();
    let c1 = commit_manual(&repo, &snapshot, BranchId::from_u128(1), None);
    let out = dir.path().join("valid.vgs");
    export_vgs(&repo, &[c1], &out, &VgsLimits::default()).unwrap();
    fs::read(out).unwrap()
}

fn valid_vgs_cached() -> &'static Vec<u8> {
    use std::sync::OnceLock;
    static VALID: OnceLock<Vec<u8>> = OnceLock::new();
    VALID.get_or_init(make_valid_vgs_bytes)
}

#[test]
fn read_vgs_bytes_returns_validated_root() {
    let bytes = valid_vgs_cached();
    let validated: ValidatedVgs = read_vgs_bytes(bytes, &VgsLimits::default()).unwrap();
    assert_eq!(validated.container_bytes, bytes.len() as u64);
    assert_eq!(validated.root_manifests().unwrap().len(), 1);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn random_bytes_never_panic_in_vgs_reader(data in proptest::collection::vec(any::<u8>(), 0..=512)) {
        let result = read_vgs_bytes(&data, &VgsLimits::default());
        prop_assert!(result.is_ok() || result.is_err());
    }

    #[test]
    fn single_byte_mutations_of_valid_vgs_never_panic(
        index in 0usize..1024,
        value in any::<u8>(),
    ) {
        let valid = valid_vgs_cached().clone();
        let mut mutated = valid.clone();
        let idx = index % mutated.len();
        mutated[idx] = value;
        let result = read_vgs_bytes(&mutated, &VgsLimits::default());
        prop_assert!(result.is_ok() || result.is_err());
    }
}
