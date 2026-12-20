//! Deterministic interleaving of two independent repository writers.
use super::*;
use crate::catalog::CommitInput;
use tempfile::TempDir;
use vitagene_protocol::VersionRegistry;

fn stage(repo: &WorldRepository, created: &mut Vec<Digest>) -> CommitInput {
    let snapshot = WorldSnapshotV2::fixture_v2();
    let request = CommitRequest::manual(BranchId::from_u128(1), None, "test");
    let (sections, manifest) = commit::encode_snapshot_v2(&snapshot, &request).unwrap();
    repo.prepare_sections(
        snapshot.world_config.world_id,
        V2_SCHEMA_VERSION,
        snapshot.scheduler.tick,
        &sections,
        manifest,
        request,
        VersionRegistry::V2,
        None,
        0,
        created,
    )
    .unwrap()
}

#[test]
fn rollback_protects_files_adopted_by_a_second_handle() {
    let dir = TempDir::new().unwrap();
    let first = WorldRepository::open(dir.path()).unwrap();
    let second = WorldRepository::open(dir.path()).unwrap();
    let _writer = first.writer_guard().unwrap();
    let mut created = Vec::new();
    let pending = stage(&first, &mut created);
    assert!(!created.is_empty());
    let snapshot = WorldSnapshotV2::fixture_v2();
    let id = second
        .commit_snapshot_v2(
            &snapshot,
            CommitRequest::manual(pending.branch_id, None, "test"),
        )
        .unwrap();
    assert_eq!(id, pending.checkpoint_id);
    rollback_created_objects(&first, &created);
    assert_eq!(second.load_checkpoint_v2(id).unwrap(), snapshot);
}

#[test]
fn rollback_before_second_publication_cannot_leave_a_dangling_checkpoint() {
    let dir = TempDir::new().unwrap();
    let first = WorldRepository::open(dir.path()).unwrap();
    let second = WorldRepository::open(dir.path()).unwrap();
    let _first_writer = first.writer_guard().unwrap();
    let _second_writer = second.writer_guard().unwrap();
    let mut owned = Vec::new();
    let mut reused = Vec::new();
    stage(&first, &mut owned);
    let pending = stage(&second, &mut reused);
    assert!(!owned.is_empty());
    assert!(reused.is_empty());
    rollback_created_objects(&first, &owned);
    let result = second
        .catalog
        .commit_checked(&pending, |object| second.check_prepared_object(object));
    assert!(matches!(result, Err(crate::PersistenceError::Io { .. })));
    assert!(second.catalog.checkpoint_rows().unwrap().is_empty());
    assert!(second.catalog.branch_rows().unwrap().is_empty());
    assert_eq!(second.storage_usage().unwrap().object_count, 0);
}
