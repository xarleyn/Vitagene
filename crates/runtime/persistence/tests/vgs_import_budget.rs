//! `.vgs` untrusted-import budgets: preflight rejection of compressed bombs,
//! reduced defaults, and non-mutating repository behavior.

use std::time::{Duration, Instant};

use tempfile::TempDir;
use vitagene_persistence::vgs::{VgsImportOptions, export_vgs, read_vgs_bytes};
use vitagene_persistence::{CommitRequest, PersistenceError, WorldRepository};
use vitagene_protocol::vgo::{encode_vgo_object, make_v1_header};
use vitagene_protocol::vgs::{
    VGS_FOOTER_LEN, VGS_HEADER_LEN, VgsFooter, VgsHeader, VgsIndex, VgsIndexEntry, VgsLimits,
};
use vitagene_protocol::{
    BranchId, CheckpointId, Digest, ObjectKind, V1_SCHEMA_VERSION, VgoLimits, WorldSnapshot,
};

fn fixture_repo() -> (TempDir, WorldRepository, CheckpointId) {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = WorldSnapshot::fixture_v1();
    let branch = BranchId::from_u128(1);
    let checkpoint = repo
        .commit_snapshot(
            &snapshot,
            CommitRequest::manual(branch, None, "vitagene-vgs-budget-test"),
        )
        .unwrap();
    (dir, repo, checkpoint)
}

fn assert_repo_unchanged(
    repo: &WorldRepository,
    before_branches: usize,
    before_checkpoints: usize,
) {
    assert_eq!(repo.list_branches().unwrap().len(), before_branches);
    assert_eq!(
        repo.list_checkpoints(&vitagene_persistence::CheckpointFilter::default())
            .unwrap()
            .len(),
        before_checkpoints
    );
}

fn container_with_bomb_entry() -> Vec<u8> {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = WorldSnapshot::fixture_v1();
    let branch = BranchId::from_u128(1);
    let checkpoint = repo
        .commit_snapshot(
            &snapshot,
            CommitRequest::manual(branch, None, "vitagene-vgs-budget-test"),
        )
        .unwrap();
    let path = dir.path().join("base.vgs");
    export_vgs(&repo, &[checkpoint], &path, &VgsLimits::default()).unwrap();
    let valid = std::fs::read(&path).unwrap();

    let footer = VgsFooter::decode(&valid[valid.len() - VGS_FOOTER_LEN..]).unwrap();
    let old_index_offset = footer.index_offset as usize;
    let old_index_len = footer.index_length as usize;
    let mut index = VgsIndex::decode(
        &valid[old_index_offset..old_index_offset + old_index_len],
        &VgsLimits::default(),
    )
    .unwrap();

    // A real highly-compressible payload that expands to 8 MiB.
    let payload = vec![0u8; 8 * 1024 * 1024];
    let compressed = zstd::bulk::compress(&payload, 3).unwrap();
    let header = make_v1_header(
        ObjectKind::FieldTile,
        V1_SCHEMA_VERSION,
        payload.len() as u64,
        compressed.len() as u64,
        &payload,
    );
    let record = encode_vgo_object(&header, &compressed, &VgoLimits::default()).unwrap();

    let mut out = Vec::new();
    out.extend_from_slice(&valid[..old_index_offset]);
    let record_offset = out.len() as u64;
    out.extend_from_slice(&record);
    index.entries.push(VgsIndexEntry {
        digest: header.content_digest,
        offset: record_offset,
        record_length: record.len() as u64,
    });
    index.entries.sort_by_key(|entry| entry.digest);
    let index_bytes = index.encode(&VgsLimits::default()).unwrap();
    let new_index_offset = out.len() as u64;
    out.extend_from_slice(&index_bytes);
    let total_file_length = out.len() as u64 + VGS_FOOTER_LEN as u64;
    let new_footer = VgsFooter {
        index_offset: new_index_offset,
        index_length: index_bytes.len() as u64,
        total_file_length,
        index_digest: Digest::from_bytes(*blake3::hash(&index_bytes).as_bytes()),
    };
    out.extend_from_slice(&new_footer.encode());
    assert_eq!(
        VgsHeader::decode(&out[..VGS_HEADER_LEN]).unwrap(),
        VgsHeader::v1()
    );
    out
}

#[test]
fn vgs_export_checks_the_readers_compressed_object_limit_before_publishing() {
    let (dir, repo, checkpoint) = fixture_repo();
    let out = dir.path().join("limited.vgs");
    let mut limits = VgsLimits::default();
    limits.object.max_compressed_bytes = 1;
    assert!(matches!(
        export_vgs(&repo, &[checkpoint], &out, &limits),
        Err(PersistenceError::SizeLimitExceeded {
            context: ".vgs record bytes",
            ..
        })
    ));
    assert!(!out.exists());
}

#[test]
fn vgs_defaults_and_untrusted_profile_are_strict() {
    let defaults = VgsLimits::default();
    assert!(defaults.max_entries <= 65_536);
    assert!(defaults.max_total_decompressed_bytes <= 512 * 1024 * 1024);
    assert!(defaults.max_container_bytes <= 512 * 1024 * 1024);
    assert!(defaults.max_validation_millis > 0);

    let strict = VgsLimits::untrusted_import();
    assert!(strict.max_entries <= defaults.max_entries);
    assert!(strict.max_total_decompressed_bytes <= defaults.max_total_decompressed_bytes);
    assert!(strict.max_container_bytes <= defaults.max_container_bytes);
}

#[test]
fn vgs_preflight_rejects_decompression_bomb_before_materializing_payload() {
    let bomb = container_with_bomb_entry();
    let limits = VgsLimits {
        max_total_decompressed_bytes: 1024 * 1024,
        ..VgsLimits::default()
    };
    let started = Instant::now();
    let error = read_vgs_bytes(&bomb, &limits).unwrap_err();
    let elapsed = started.elapsed();
    match &error {
        PersistenceError::SizeLimitExceeded { context, limit, .. } => {
            assert!(
                context.contains("preflight"),
                "expected preflight rejection, got {error:?}"
            );
            assert_eq!(*limit, 1024 * 1024);
        }
        other => panic!("expected SizeLimitExceeded preflight error, got {other:?}"),
    }
    assert!(
        elapsed < Duration::from_secs(2),
        "bomb rejection took too long: {elapsed:?}"
    );

    // Importing the bomb leaves existing repository metadata untouched.
    let (dir, repo, checkpoint) = fixture_repo();
    let output = dir.path().join("bomb.vgs");
    export_vgs(&repo, &[checkpoint], &output, &VgsLimits::default()).unwrap();
    let before_branches = repo.list_branches().unwrap().len();
    let before_checkpoints = repo
        .list_checkpoints(&vitagene_persistence::CheckpointFilter::default())
        .unwrap()
        .len();
    let options = VgsImportOptions::default().with_limits(limits);
    let import_error = repo.import_vgs_bytes(&bomb, &options).unwrap_err();
    assert!(matches!(
        import_error,
        PersistenceError::SizeLimitExceeded { .. }
    ));
    assert_repo_unchanged(&repo, before_branches, before_checkpoints);
    assert!(
        repo.import_vgs(dir.path().join("bomb.vgs"), &options)
            .is_err()
    );
}

#[test]
fn vgs_preflight_rejects_declared_bomb_with_invalid_compressed_payload() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = WorldSnapshot::fixture_v1();
    let branch = BranchId::from_u128(1);
    let checkpoint = repo
        .commit_snapshot(
            &snapshot,
            CommitRequest::manual(branch, None, "vitagene-vgs-budget-test"),
        )
        .unwrap();
    let path = dir.path().join("valid.vgs");
    export_vgs(&repo, &[checkpoint], &path, &VgsLimits::default()).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    let footer = VgsFooter::decode(&bytes[bytes.len() - VGS_FOOTER_LEN..]).unwrap();
    let index = VgsIndex::decode(
        &bytes[footer.index_offset as usize..(footer.index_offset + footer.index_length) as usize],
        &VgsLimits::default(),
    )
    .unwrap();
    let entry = index.entries[0];
    // Patch the declared uncompressed length in the VGO header without
    // changing the invalid/short compressed payload. Preflight must reject on
    // declared size before attempting decompression (which would be corrupt).
    let header_offset = entry.offset as usize;
    let declared = 8u64 * 1024 * 1024;
    bytes[header_offset + 16..header_offset + 24].copy_from_slice(&declared.to_le_bytes());
    let limits = VgsLimits {
        max_total_decompressed_bytes: 1024 * 1024,
        ..VgsLimits::default()
    };
    let error = read_vgs_bytes(&bytes, &limits).unwrap_err();
    match &error {
        PersistenceError::SizeLimitExceeded { context, .. } => {
            assert!(
                context.contains("preflight"),
                "expected preflight rejection, got {error:?}"
            );
        }
        other => panic!("expected SizeLimitExceeded preflight error, got {other:?}"),
    }
}

#[test]
fn vgs_preflight_rejects_record_length_mismatch_before_decompression() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = WorldSnapshot::fixture_v1();
    let branch = BranchId::from_u128(1);
    let checkpoint = repo
        .commit_snapshot(
            &snapshot,
            CommitRequest::manual(branch, None, "vitagene-vgs-budget-test"),
        )
        .unwrap();
    let path = dir.path().join("valid.vgs");
    export_vgs(&repo, &[checkpoint], &path, &VgsLimits::default()).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let footer = VgsFooter::decode(&bytes[bytes.len() - VGS_FOOTER_LEN..]).unwrap();
    let mut index = VgsIndex::decode(
        &bytes[footer.index_offset as usize..(footer.index_offset + footer.index_length) as usize],
        &VgsLimits::default(),
    )
    .unwrap();
    // Change only the index length for the first entry and re-sign the index
    // so the container framing remains valid; preflight compares header
    // compressed_length to the index record length.
    index.entries[0].record_length = index.entries[0].record_length.saturating_sub(1);
    let index_bytes = index.encode(&VgsLimits::default()).unwrap();
    let new_index_offset = footer.index_offset as usize;
    let mut out = Vec::new();
    out.extend_from_slice(&bytes[..new_index_offset]);
    out.extend_from_slice(&index_bytes);
    let total_file_length = out.len() as u64 + VGS_FOOTER_LEN as u64;
    let new_footer = VgsFooter {
        index_offset: new_index_offset as u64,
        index_length: index_bytes.len() as u64,
        total_file_length,
        index_digest: Digest::from_bytes(*blake3::hash(&index_bytes).as_bytes()),
    };
    out.extend_from_slice(&new_footer.encode());
    let error = read_vgs_bytes(&out, &VgsLimits::default()).unwrap_err();
    assert!(matches!(error, PersistenceError::Protocol(_)), "{error:?}");
}
