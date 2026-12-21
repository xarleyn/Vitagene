//! P1 acceptance tests for the durable CAS, SQLite catalog and checkpoint
//! repository.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use proptest::prelude::*;
use tempfile::TempDir;
use vitagene_persistence::cas::{CasLimits, CasStore};
use vitagene_persistence::{
    CATALOG_FILENAME, CheckpointFilter, CheckpointStatus, CommitRequest, PersistenceError,
    WorldRepository,
};
use vitagene_protocol::{
    BranchId, CheckpointId, CheckpointReason, Digest, ObjectKind, WorldId, WorldSnapshot,
};

fn fixture() -> WorldSnapshot {
    WorldSnapshot::fixture_v1()
}

fn branch(id: u128) -> BranchId {
    BranchId::from_u128(id)
}

fn engine() -> &'static str {
    "vitagene-test-build"
}

fn all_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn vgo_files(repo: &WorldRepository) -> Vec<PathBuf> {
    all_files(&repo.cas().objects_dir())
        .into_iter()
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("vgo"))
        .collect()
}

fn section_map(snapshot: &WorldSnapshot) -> BTreeMap<Digest, (ObjectKind, u16, Vec<u8>)> {
    snapshot
        .encode_sections()
        .unwrap()
        .into_iter()
        .map(|s| {
            (
                s.object_digest,
                (s.kind, s.schema_version, s.canonical_payload),
            )
        })
        .collect()
}

fn restore_object(repo: &WorldRepository, snapshot: &WorldSnapshot, digest: Digest) {
    let sections = section_map(snapshot);
    let (kind, schema, payload) = sections
        .get(&digest)
        .unwrap_or_else(|| panic!("fixture has no section with digest {digest}"));
    let _ = fs::remove_file(repo.cas().object_path(&digest));
    let outcome = repo.cas().put_raw(*kind, *schema, payload, 6).unwrap();
    assert_eq!(outcome.digest, digest);
}

#[test]
fn commit_load_roundtrip_layout_reopen_verify() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    assert!(dir.path().join(CATALOG_FILENAME).is_file());
    for sub in ["objects", "staging", "locks", "exports"] {
        assert!(dir.path().join(sub).is_dir(), "missing {sub}");
    }

    let snapshot = fixture();
    let request = CommitRequest::manual(branch(1), None, engine())
        .with_branch_name("main")
        .with_tags(vec!["day-1".to_owned(), "milestone".to_owned()]);
    let checkpoint_id = repo.commit_snapshot(&snapshot, request).unwrap();

    // Envelope/layout sanity: manifest and every section object exist as .vgo.
    let manifest = repo.load_manifest(checkpoint_id).unwrap();
    assert_eq!(manifest.tick, snapshot.scheduler.tick);
    assert_eq!(manifest.branch_id, branch(1));
    assert_eq!(manifest.engine_build_id, engine());
    assert_eq!(manifest.state_hash, snapshot.state_hash().unwrap());
    assert_eq!(manifest.reasons, vec![CheckpointReason::Manual]);
    let loaded = repo.load_checkpoint_detailed(checkpoint_id).unwrap();
    assert_eq!(loaded.id, checkpoint_id);
    assert_eq!(loaded.snapshot, snapshot);
    assert!(loaded.skipped_optional_sections.is_empty());

    let sections = snapshot.encode_sections().unwrap();
    let mut expected_digests: BTreeSet<Digest> = sections.iter().map(|s| s.object_digest).collect();
    expected_digests.insert(checkpoint_id.to_digest());
    let files = vgo_files(&repo);
    assert_eq!(files.len(), expected_digests.len());
    for digest in &expected_digests {
        let path = repo.cas().object_path(digest);
        assert!(
            path.is_file(),
            "missing object {} at {}",
            digest,
            path.display()
        );
        // objects/ab/cd/<hex>.vgo layout
        assert_eq!(
            path.file_name().and_then(|n| n.to_str()),
            Some(format!("{digest}.vgo").as_str())
        );
    }
    let manifest_bytes = repo.cas().get_payload(&checkpoint_id.to_digest()).unwrap();
    assert_eq!(manifest_bytes, manifest.encode_payload().unwrap());

    // Catalog summary/branch view.
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(checkpoint_id));
    let list = repo.list_checkpoints(&CheckpointFilter::default()).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, checkpoint_id);
    assert_eq!(list[0].status, CheckpointStatus::Committed);
    assert!(list[0].pinned);
    assert_eq!(
        list[0].tags,
        vec!["day-1".to_owned(), "milestone".to_owned()]
    );
    assert_eq!(list[0].reasons, vec![CheckpointReason::Manual]);
    let branches = repo.list_branches().unwrap();
    assert_eq!(branches.len(), 1);
    assert_eq!(branches[0].name, "main");
    assert_eq!(branches[0].head_checkpoint, Some(checkpoint_id));

    let report = repo.verify(false).unwrap();
    assert!(report.is_ok(), "quick verify report: {report:?}");
    assert_eq!(report.objects_checked, expected_digests.len() as u64);
    let report = repo.verify(true).unwrap();
    assert!(report.is_ok(), "full verify report: {report:?}");
    assert_eq!(report.checkpoints_checked, 1);

    // Reopen from disk.
    drop(repo);
    let reopened = WorldRepository::open(dir.path()).unwrap();
    assert_eq!(reopened.load_checkpoint(checkpoint_id).unwrap(), snapshot);
    assert_eq!(
        reopened.branch_head(branch(1)).unwrap(),
        Some(checkpoint_id)
    );
    assert_eq!(
        reopened.list_tags(checkpoint_id).unwrap(),
        vec!["day-1".to_owned(), "milestone".to_owned()]
    );
    assert!(reopened.verify(true).unwrap().is_ok());
}

#[test]
fn open_in_root_uses_worlds_world_id_layout() {
    let dir = TempDir::new().unwrap();
    let snapshot = fixture();
    let world_id: WorldId = snapshot.world_config.world_id;
    let repo = WorldRepository::open_in_root(dir.path(), world_id).unwrap();
    let expected_dir = dir.path().join("worlds").join(world_id.to_hex());
    assert_eq!(repo.world_dir(), expected_dir.as_path());
    let id = repo
        .commit_snapshot(&snapshot, CommitRequest::manual(branch(1), None, engine()))
        .unwrap();
    assert!(expected_dir.join(CATALOG_FILENAME).is_file());
    assert!(expected_dir.join("objects").is_dir());
    let reopened = WorldRepository::open_in_root(dir.path(), world_id).unwrap();
    assert_eq!(reopened.load_checkpoint(id).unwrap(), snapshot);
}

#[test]
fn unchanged_snapshot_creates_no_new_section_objects() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = fixture();
    let c1 = repo
        .commit_snapshot(&snapshot, CommitRequest::manual(branch(1), None, engine()))
        .unwrap();
    let files_after_first = vgo_files(&repo).len();
    let report_first = repo.verify(true).unwrap();
    assert!(report_first.is_ok());

    let c2 = repo
        .commit_snapshot(
            &snapshot,
            CommitRequest::manual(branch(1), Some(c1), engine()),
        )
        .unwrap();
    assert_ne!(c1, c2);
    let files_after_second = vgo_files(&repo).len();
    // Only the new manifest object is added; all state section objects reused.
    assert_eq!(files_after_second, files_after_first + 1);

    let m1 = repo.load_manifest(c1).unwrap();
    let m2 = repo.load_manifest(c2).unwrap();
    assert_eq!(m1.state_hash, m2.state_hash);
    assert_eq!(m1.sections, m2.sections);
    assert_eq!(m2.parent_checkpoint_id, Some(c1));
    let report_second = repo.verify(true).unwrap();
    assert!(report_second.is_ok());
    assert_eq!(report_second.objects_checked as usize, files_after_second);
    assert_eq!(repo.load_checkpoint(c2).unwrap(), snapshot);
    // First checkpoint remains loadable and immutable.
    assert_eq!(repo.load_checkpoint(c1).unwrap(), snapshot);
}

#[test]
fn changing_one_page_creates_only_changed_section_object() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = fixture();
    let base_sections = base.encode_sections().unwrap();
    let c1 = repo
        .commit_snapshot(&base, CommitRequest::manual(branch(1), None, engine()))
        .unwrap();
    let files_after_first = vgo_files(&repo).len();

    let mut changed = base.clone();
    changed.cell_pages[0].energy_q16_16[0] += 1;
    let changed_sections = changed.encode_sections().unwrap();
    let changed_digests: Vec<Digest> = base_sections
        .iter()
        .zip(changed_sections.iter())
        .filter(|(a, b)| a.object_digest != b.object_digest)
        .map(|(_, b)| b.object_digest)
        .collect();
    assert_eq!(changed_digests.len(), 1);

    let c2 = repo
        .commit_snapshot(
            &changed,
            CommitRequest::manual(branch(1), Some(c1), engine()),
        )
        .unwrap();
    let new_manifest_digest = c2.to_digest();
    let files_after_second = vgo_files(&repo).len();
    // Exactly changed page + new manifest.
    assert_eq!(files_after_second, files_after_first + 2);
    assert!(repo.cas().object_exists(&changed_digests[0]));
    assert!(repo.cas().object_exists(&new_manifest_digest));
    assert_eq!(repo.load_checkpoint(c1).unwrap(), base);
    assert_eq!(repo.load_checkpoint(c2).unwrap(), changed);
    let m1 = repo.load_manifest(c1).unwrap();
    let m2 = repo.load_manifest(c2).unwrap();
    assert_ne!(m1.state_hash, m2.state_hash);
    assert!(repo.verify(true).unwrap().is_ok());

    // Another change on a field tile only adds the tile object + manifest.
    let mut changed_tile = changed.clone();
    changed_tile.field_tiles[0].values_q16_16[7] += 9;
    let c3 = repo
        .commit_snapshot(
            &changed_tile,
            CommitRequest::manual(branch(1), Some(c2), engine()),
        )
        .unwrap();
    assert_eq!(vgo_files(&repo).len(), files_after_second + 2);
    assert_eq!(repo.load_checkpoint(c3).unwrap(), changed_tile);
    assert_eq!(repo.load_checkpoint(c2).unwrap(), changed);
}

#[test]
fn missing_or_corrupt_object_fails_load_cleanly() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = fixture();
    let c1 = repo
        .commit_snapshot(&snapshot, CommitRequest::manual(branch(1), None, engine()))
        .unwrap();
    let manifest = repo.load_manifest(c1).unwrap();
    let cell_desc = manifest
        .sections
        .iter()
        .find(|d| d.kind == ObjectKind::CellPage.as_u16() && d.logical_key == 0u64.to_le_bytes())
        .unwrap();
    let target = cell_desc.object_digest;
    let path = repo.cas().object_path(&target);
    assert!(path.is_file());

    // 1. Delete an object file: load fails cleanly with ObjectNotFound.
    fs::remove_file(&path).unwrap();
    let err = repo.load_checkpoint(c1).unwrap_err();
    assert!(
        matches!(err, PersistenceError::ObjectNotFound { digest } if digest == target),
        "unexpected error: {err:?}"
    );
    // Repository/catalog state untouched and head still valid.
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c1));
    assert_eq!(repo.load_manifest(c1).unwrap(), manifest);
    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter::default())
            .unwrap()
            .len(),
        1
    );

    let quick = repo.verify(false).unwrap();
    assert!(!quick.is_ok());
    assert_eq!(quick.missing_objects, vec![target]);
    let full = repo.verify(true).unwrap();
    assert!(!full.is_ok());
    assert_eq!(full.missing_objects, vec![target]);

    // Re-committing the same snapshot restores missing objects on demand.
    let c1_again = repo
        .commit_snapshot(
            &snapshot,
            CommitRequest::manual(branch(1), Some(c1), engine()),
        )
        .unwrap();
    assert_ne!(c1_again, c1);
    // Existing object c1 can now be loaded again (shared section object).
    assert_eq!(repo.load_checkpoint(c1).unwrap(), snapshot);
    assert!(repo.verify(true).unwrap().is_ok());

    // 2. Corrupt an object file: load fails with CorruptObject, no panic.
    let vm_desc = manifest
        .sections
        .iter()
        .find(|d| d.kind == ObjectKind::VmPage.as_u16() && d.logical_key == 0u64.to_le_bytes())
        .unwrap();
    let vm_digest = vm_desc.object_digest;
    let vm_path = repo.cas().object_path(&vm_digest);
    fs::write(&vm_path, b"garbage, not a vgo envelope").unwrap();
    let err = repo.load_checkpoint(c1).unwrap_err();
    assert!(
        matches!(err, PersistenceError::CorruptObject { digest, .. } if digest == vm_digest),
        "unexpected error: {err:?}"
    );
    // Existing corrupt object is never overwritten by put_raw.
    let sections = section_map(&snapshot);
    let (kind, schema, payload) = &sections[&vm_digest];
    let err = repo.cas().put_raw(*kind, *schema, payload, 6).unwrap_err();
    assert!(matches!(err, PersistenceError::CorruptObject { .. }));
    assert_eq!(fs::read(&vm_path).unwrap(), b"garbage, not a vgo envelope");
    let report = repo.verify(true).unwrap();
    assert!(!report.is_ok());
    assert!(report.corrupt_objects.iter().any(|c| c.digest == vm_digest));
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c1_again));

    // Restore and confirm loads work again.
    restore_object(&repo, &snapshot, vm_digest);
    assert_eq!(repo.load_checkpoint(c1).unwrap(), snapshot);
    assert!(repo.verify(true).unwrap().is_ok());

    // 3. Missing manifest object also fails cleanly.
    let manifest_path = repo.cas().object_path(&c1_again.to_digest());
    fs::remove_file(&manifest_path).unwrap();
    let err = repo.load_checkpoint(c1_again).unwrap_err();
    assert!(matches!(err, PersistenceError::ObjectNotFound { .. }));
    let report = repo.verify(false).unwrap();
    assert!(report.missing_objects.contains(&c1_again.to_digest()));
}

#[test]
fn verify_quick_vs_full_detects_header_and_payload_corruption() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = fixture();
    let c1 = repo
        .commit_snapshot(&snapshot, CommitRequest::manual(branch(1), None, engine()))
        .unwrap();
    assert!(repo.verify(true).unwrap().is_ok());
    let manifest = repo.load_manifest(c1).unwrap();
    let tile_desc = manifest
        .sections
        .iter()
        .find(|d| d.kind == ObjectKind::FieldTile.as_u16())
        .unwrap();
    let digest = tile_desc.object_digest;
    let path = repo.cas().object_path(&digest);
    let original = fs::read(&path).unwrap();

    // Payload-only corruption (same length, header intact): quick passes,
    // full detects digest/decompression corruption.
    let mut payload_corrupt = original.clone();
    let last = payload_corrupt.len() - 1;
    payload_corrupt[last] ^= 0xff;
    let mid = 64 + (original.len() - 64) / 2;
    payload_corrupt[mid] ^= 0x55;
    fs::write(&path, &payload_corrupt).unwrap();
    let quick = repo.verify(false).unwrap();
    assert!(
        quick.is_ok(),
        "quick verify should only check framing: {quick:?}"
    );
    let full = repo.verify(true).unwrap();
    assert!(!full.is_ok());
    assert!(full.corrupt_objects.iter().any(|c| c.digest == digest));

    // Header corruption (magic byte): quick also detects it.
    let mut header_corrupt = original.clone();
    header_corrupt[0] = b'X';
    fs::write(&path, &header_corrupt).unwrap();
    let quick = repo.verify(false).unwrap();
    assert!(!quick.is_ok());
    assert!(quick.corrupt_objects.iter().any(|c| c.digest == digest));

    // Restore original bytes.
    fs::remove_file(&path).unwrap();
    restore_object(&repo, &snapshot, digest);
    assert!(repo.verify(true).unwrap().is_ok());
}

#[test]
fn stale_head_commit_rejected_and_branch_not_created() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = fixture();
    let c1 = repo
        .commit_snapshot(&snapshot, CommitRequest::manual(branch(1), None, engine()))
        .unwrap();
    let mut changed = snapshot.clone();
    changed.cell_pages[0].energy_q16_16[0] += 1;
    let c2 = repo
        .commit_snapshot(
            &changed,
            CommitRequest::manual(branch(1), Some(c1), engine()),
        )
        .unwrap();

    let mut third = changed.clone();
    third.cell_pages[0].energy_q16_16[0] += 1;
    let err = repo
        .commit_snapshot(&third, CommitRequest::manual(branch(1), Some(c1), engine()))
        .unwrap_err();
    match err {
        PersistenceError::StaleHead {
            branch_id,
            expected,
            actual,
        } => {
            assert_eq!(branch_id, branch(1));
            assert_eq!(expected, Some(c1));
            assert_eq!(actual, Some(c2));
        }
        other => panic!("unexpected error: {other:?}"),
    }
    // Head did not move back and the rejected checkpoint never entered catalog.
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c2));
    let list = repo.list_checkpoints(&CheckpointFilter::default()).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(repo.load_checkpoint(c2).unwrap(), changed);

    // Branch absent with Some(expected) is stale and creates no branch.
    let fake = CheckpointId::from_bytes([0xaa; 32]);
    let err = repo
        .commit_snapshot(
            &snapshot,
            CommitRequest::manual(branch(2), Some(fake), engine()),
        )
        .unwrap_err();
    assert!(matches!(err, PersistenceError::StaleHead { .. }));
    assert_eq!(repo.list_branches().unwrap().len(), 1);
    assert!(matches!(
        repo.branch_head(branch(2)),
        Err(PersistenceError::BranchNotFound { .. })
    ));
    assert!(repo.verify(true).unwrap().is_ok());
}

#[test]
fn filters_tags_pins_and_branch_helpers() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = fixture();
    let c1 = repo
        .commit_snapshot(
            &snapshot,
            CommitRequest::manual(branch(1), None, engine())
                .with_branch_name("main")
                .with_tags(vec!["milestone".to_owned(), "day-1".to_owned()]),
        )
        .unwrap();
    let c2 = repo
        .commit_snapshot(
            &snapshot,
            CommitRequest::autosave(branch(2), None, engine()).with_branch_name("experiment"),
        )
        .unwrap();

    let all = repo.list_checkpoints(&CheckpointFilter::default()).unwrap();
    assert_eq!(all.len(), 2);
    let by_branch = repo
        .list_checkpoints(&CheckpointFilter {
            branch_id: Some(branch(1)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(by_branch.iter().map(|s| s.id).collect::<Vec<_>>(), vec![c1]);
    let by_tag = repo
        .list_checkpoints(&CheckpointFilter {
            tag: Some("milestone".to_owned()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(by_tag.iter().map(|s| s.id).collect::<Vec<_>>(), vec![c1]);
    let pinned = repo
        .list_checkpoints(&CheckpointFilter {
            pinned: Some(true),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(pinned.iter().map(|s| s.id).collect::<Vec<_>>(), vec![c1]);
    let unpinned = repo
        .list_checkpoints(&CheckpointFilter {
            pinned: Some(false),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(unpinned.iter().map(|s| s.id).collect::<Vec<_>>(), vec![c2]);
    let autosaves = repo
        .list_checkpoints(&CheckpointFilter {
            reason: Some(CheckpointReason::Autosave),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(autosaves.iter().map(|s| s.id).collect::<Vec<_>>(), vec![c2]);
    let manual = repo
        .list_checkpoints(&CheckpointFilter {
            reason: Some(CheckpointReason::Manual),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(manual.iter().map(|s| s.id).collect::<Vec<_>>(), vec![c1]);
    assert!(
        repo.list_checkpoints(&CheckpointFilter {
            tick_min: Some(1001),
            ..Default::default()
        })
        .unwrap()
        .is_empty()
    );
    assert!(
        repo.list_checkpoints(&CheckpointFilter {
            tick_max: Some(999),
            ..Default::default()
        })
        .unwrap()
        .is_empty()
    );
    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter {
            tick_min: Some(1000),
            tick_max: Some(1000),
            ..Default::default()
        })
        .unwrap()
        .len(),
        2
    );

    // Tags / pins persistence and validation.
    repo.add_tag(c2, "manual").unwrap();
    assert_eq!(repo.list_tags(c2).unwrap(), vec!["manual".to_owned()]);
    assert!(repo.remove_tag(c1, "day-1").unwrap());
    assert!(!repo.remove_tag(c1, "missing").unwrap());
    assert_eq!(repo.list_tags(c1).unwrap(), vec!["milestone".to_owned()]);
    repo.set_pinned(c1, false).unwrap();
    assert!(!repo.is_pinned(c1).unwrap());
    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter {
            pinned: Some(true),
            ..Default::default()
        })
        .unwrap()
        .len(),
        0
    );
    let missing = CheckpointId::from_bytes([0x11; 32]);
    assert!(matches!(
        repo.add_tag(missing, "x"),
        Err(PersistenceError::CheckpointNotFound { .. })
    ));
    assert!(matches!(
        repo.list_tags(missing),
        Err(PersistenceError::CheckpointNotFound { .. })
    ));
    assert!(matches!(
        repo.set_pinned(missing, true),
        Err(PersistenceError::CheckpointNotFound { .. })
    ));
    assert!(matches!(
        repo.add_tag(c1, ""),
        Err(PersistenceError::InvalidTag(_))
    ));
    assert!(matches!(
        repo.add_tag(c1, "bad\ntag"),
        Err(PersistenceError::InvalidTag(_))
    ));
    assert!(matches!(
        repo.add_tag(c1, &"x".repeat(129)),
        Err(PersistenceError::InvalidTag(_))
    ));

    // Branch fork helper: create a branch at c1 and commit on it.
    let b3 = branch(3);
    repo.create_branch(b3, "forked", Some(c1)).unwrap();
    let branches = repo.list_branches().unwrap();
    assert_eq!(branches.len(), 3);
    let fork = branches.iter().find(|b| b.id == b3).unwrap();
    assert_eq!(fork.head_checkpoint, Some(c1));
    assert_eq!(fork.fork_checkpoint, Some(c1));
    assert_eq!(repo.branch_head(b3).unwrap(), Some(c1));
    let mut forked_snapshot = snapshot.clone();
    forked_snapshot.cell_pages[1].energy_q16_16[0] += 1;
    let c3 = repo
        .commit_snapshot(
            &forked_snapshot,
            CommitRequest::manual(b3, Some(c1), engine()),
        )
        .unwrap();
    assert_eq!(repo.branch_head(b3).unwrap(), Some(c3));
    // Original branch head unaffected.
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c1));
    assert_eq!(repo.load_checkpoint(c3).unwrap(), forked_snapshot);
    assert_eq!(repo.load_checkpoint(c1).unwrap(), snapshot);
    assert!(repo.verify(true).unwrap().is_ok());
}

#[test]
fn cas_put_get_limits_malformed_and_error_paths() {
    let dir = TempDir::new().unwrap();
    let limits = CasLimits {
        max_raw_bytes: 32,
        max_compressed_bytes: 128,
        zstd_window_log_max: 26,
    };
    let cas = CasStore::with_limits(dir.path(), limits).unwrap();
    let payload = b"canonical-payload-01";

    // Schema/codec validation.
    assert!(matches!(
        cas.put_raw(ObjectKind::WorldConfig, 2, payload, 3),
        Err(PersistenceError::Protocol(
            vitagene_protocol::ProtocolError::UnsupportedSchemaVersion { .. }
        ))
    ));
    assert!(matches!(
        cas.put_raw(ObjectKind::WorldConfig, 1, payload, 0),
        Err(PersistenceError::InvalidRequest(_))
    ));
    let too_big = vec![0u8; 33];
    assert!(matches!(
        cas.put_raw(ObjectKind::Genome, 1, &too_big, 3),
        Err(PersistenceError::SizeLimitExceeded { .. })
    ));

    let first = cas.put_raw(ObjectKind::WorldConfig, 1, payload, 3).unwrap();
    assert!(first.created);
    assert_eq!(first.raw_bytes, payload.len() as u64);
    assert!(first.stored_bytes > payload.len() as u64);
    let second = cas.put_raw(ObjectKind::WorldConfig, 1, payload, 9).unwrap();
    assert!(!second.created);
    assert_eq!(second.digest, first.digest);
    assert_eq!(second.stored_bytes, first.stored_bytes);
    assert_eq!(cas.get_payload(&first.digest).unwrap(), payload);
    let stored = cas
        .get_checked(&first.digest, ObjectKind::WorldConfig, 1)
        .unwrap();
    assert_eq!(stored.kind, ObjectKind::WorldConfig);
    assert_eq!(stored.schema_version, 1);
    assert_eq!(stored.raw_bytes, payload.len() as u64);
    // Wrong expected kind/schema is a typed mismatch.
    assert!(matches!(
        cas.get_checked(&first.digest, ObjectKind::Genome, 1),
        Err(PersistenceError::ObjectMetadataMismatch { .. })
    ));
    assert!(matches!(
        cas.get_checked(&first.digest, ObjectKind::WorldConfig, 2),
        Err(PersistenceError::ObjectMetadataMismatch { .. })
    ));
    let header = cas.inspect_header(&first.digest).unwrap();
    assert_eq!(header.kind, ObjectKind::WorldConfig);
    assert_eq!(header.uncompressed_length, payload.len() as u64);
    assert_eq!(header.stored_bytes, first.stored_bytes);

    // Missing object.
    let missing = Digest::from_bytes([0x77; 32]);
    assert!(matches!(
        cas.get_payload(&missing),
        Err(PersistenceError::ObjectNotFound { digest }) if digest == missing
    ));

    // Corrupt existing object is never overwritten.
    let path = cas.object_path(&first.digest);
    fs::write(&path, b"garbage").unwrap();
    assert!(matches!(
        cas.get_payload(&first.digest),
        Err(PersistenceError::CorruptObject { .. })
    ));
    assert!(matches!(
        cas.put_raw(ObjectKind::WorldConfig, 1, payload, 3),
        Err(PersistenceError::CorruptObject { .. })
    ));
    assert_eq!(fs::read(&path).unwrap(), b"garbage");

    // Valid object with header-level / framing corruptions.
    fs::remove_file(&path).unwrap();
    let outcome = cas.put_raw(ObjectKind::WorldConfig, 1, payload, 3).unwrap();
    assert!(outcome.created);
    let valid = fs::read(&path).unwrap();

    // Wrong file address (digest B path contains digest A envelope).
    let other_digest = Digest::from_bytes([0x33; 32]);
    let other_path = cas.object_path(&other_digest);
    fs::create_dir_all(other_path.parent().unwrap()).unwrap();
    fs::write(&other_path, &valid).unwrap();
    assert!(matches!(
        cas.get_payload(&other_digest),
        Err(PersistenceError::CorruptObject { .. })
    ));

    // Trailing byte after compressed frame.
    let mut trailing = valid.clone();
    trailing.push(0);
    fs::write(&path, &trailing).unwrap();
    assert!(matches!(
        cas.get_payload(&first.digest),
        Err(PersistenceError::CorruptObject { .. })
    ));

    // Header claims raw length above limit.
    let mut huge_raw = valid.clone();
    huge_raw[16..24].copy_from_slice(&(limits.max_raw_bytes + 1).to_le_bytes());
    fs::write(&path, &huge_raw).unwrap();
    assert!(matches!(
        cas.get_payload(&first.digest),
        Err(PersistenceError::CorruptObject { .. })
    ));

    // Compressed payload modified: digest/decompression failure.
    let mut flipped = valid.clone();
    flipped[valid.len() - 1] ^= 0xff;
    fs::write(&path, &flipped).unwrap();
    assert!(matches!(
        cas.get_payload(&first.digest),
        Err(PersistenceError::CorruptObject { .. })
    ));

    // Truncated file.
    fs::write(&path, &valid[..valid.len() - 1]).unwrap();
    assert!(matches!(
        cas.get_payload(&first.digest),
        Err(PersistenceError::CorruptObject { .. })
    ));

    // Restore valid bytes and check successful read again.
    fs::write(&path, &valid).unwrap();
    assert_eq!(cas.get_payload(&first.digest).unwrap(), payload);
}

#[test]
fn cas_handles_empty_payload_and_rejects_window_over_limit() {
    let dir = TempDir::new().unwrap();
    let cas = CasStore::new(dir.path()).unwrap();
    let empty = cas
        .put_raw(ObjectKind::AnalyticsSegment, 1, &[], 3)
        .unwrap();
    assert!(empty.created);
    assert_eq!(empty.raw_bytes, 0);
    assert_eq!(cas.get_payload(&empty.digest).unwrap(), Vec::<u8>::new());

    // Build a valid `.vgo` whose Zstd frame declares a 1 MiB window; a
    // repository configured with a smaller window cap must reject it.
    let payload: Vec<u8> = (0..(256 * 1024u32))
        .map(|i| ((i * 31 + i / 7) % 251) as u8)
        .collect();
    let mut compressor = zstd::bulk::Compressor::new(3).unwrap();
    compressor
        .set_parameter(zstd::zstd_safe::CParameter::WindowLog(20))
        .unwrap();
    let frame = compressor.compress(&payload).unwrap();
    let digest = vitagene_protocol::compute_content_digest(ObjectKind::Genome, 1, &payload);
    let header = vitagene_protocol::VgoHeader::new_v1(
        ObjectKind::Genome,
        1,
        payload.len() as u64,
        frame.len() as u64,
        digest,
    );
    let bytes = vitagene_protocol::encode_vgo_object(
        &header,
        &frame,
        &vitagene_protocol::VgoLimits::default(),
    )
    .unwrap();
    let path = cas.object_path(&digest);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert_eq!(cas.get_payload(&digest).unwrap(), payload);

    let restricted = CasStore::with_limits(
        dir.path(),
        CasLimits {
            zstd_window_log_max: 10,
            ..CasLimits::default()
        },
    )
    .unwrap();
    assert!(matches!(
        restricted.get_payload(&digest),
        Err(PersistenceError::CorruptObject { .. })
    ));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn random_object_file_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..=512)) {
        let dir = TempDir::new().unwrap();
        let cas = CasStore::new(dir.path()).unwrap();
        let digest = Digest::from_bytes([0x5a; 32]);
        let path = cas.object_path(&digest);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &data).unwrap();
        let result = cas.get_payload(&digest);
        prop_assert!(result.is_err() || result.unwrap() == data);
        let header = cas.inspect_header(&digest);
        prop_assert!(header.is_err() || header.is_ok());
    }
}
