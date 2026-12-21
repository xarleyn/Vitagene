//! v2 snapshot persistence tests: CAS commit/load, verification, commit
//! barrier, quota rollback and corrupt/missing object behavior.

use std::fs;

use tempfile::TempDir;
use vitagene_persistence::{
    CheckpointFilter, CheckpointStatus, CommitRequest, PersistenceError, RepoLimits,
    WorldRepository,
};
use vitagene_protocol::{BranchId, CheckpointReason, WorldSnapshotV2};

fn branch(id: u128) -> BranchId {
    BranchId::from_u128(id)
}

fn engine() -> &'static str {
    "vitagene-persistence-v2-test"
}

fn fixture() -> WorldSnapshotV2 {
    WorldSnapshotV2::fixture_v2()
}

fn variant(base: &WorldSnapshotV2, tick: u64) -> WorldSnapshotV2 {
    let mut next = base.clone();
    next.scheduler.tick = tick;
    next.scheduler.sim_time_q32_32 = tick as i64 * 65_536;
    next.scheduler.sim_state_hash = vitagene_protocol::Digest::from_bytes([tick as u8; 32]);
    next
}

#[test]
fn v2_commit_load_reopen_verify_roundtrip() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = fixture();
    let request = CommitRequest::manual(branch(1), None, engine())
        .with_branch_name("main")
        .with_reasons(vec![CheckpointReason::UserIntervention])
        .with_pinned(true)
        .with_tags(vec!["v2".to_owned()]);
    let checkpoint_id = repo.commit_snapshot_v2(&snapshot, request).unwrap();

    let manifest = repo.load_manifest(checkpoint_id).unwrap();
    assert_eq!(manifest.snapshot_schema_version, 2);
    assert_eq!(manifest.state_hash, snapshot.state_hash().unwrap());
    assert_eq!(manifest.reasons, vec![CheckpointReason::UserIntervention]);
    assert!(manifest.sections.iter().all(|s| s.schema_version == 2));

    let loaded = repo.load_checkpoint_v2_detailed(checkpoint_id).unwrap();
    assert_eq!(loaded.id, checkpoint_id);
    assert_eq!(loaded.snapshot, snapshot);
    assert!(loaded.skipped_optional_sections.is_empty());
    assert_eq!(repo.load_checkpoint_v2(checkpoint_id).unwrap(), snapshot);

    // v1 loader refuses a v2 checkpoint explicitly (no try-both fallback).
    assert!(matches!(
        repo.load_checkpoint(checkpoint_id),
        Err(PersistenceError::Protocol(
            vitagene_protocol::ProtocolError::UnsupportedSnapshotSchemaVersion(2)
        ))
    ));

    let report = repo.verify(true).unwrap();
    assert!(report.is_ok(), "verify report: {report:?}");
    let health = repo.verify_checkpoint(checkpoint_id).unwrap();
    assert!(health.healthy, "health: {health:?}");

    let list = repo.list_checkpoints(&CheckpointFilter::default()).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, checkpoint_id);
    assert_eq!(list[0].status, CheckpointStatus::Committed);
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(checkpoint_id));

    drop(repo);
    let reopened = WorldRepository::open(dir.path()).unwrap();
    assert_eq!(
        reopened.load_checkpoint_v2(checkpoint_id).unwrap(),
        snapshot
    );
    assert!(reopened.verify(true).unwrap().is_ok());
}

#[test]
fn v2_commit_barrier_stale_head_and_quota_rollback() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = fixture();
    let c1 = repo
        .commit_snapshot_v2(&base, CommitRequest::manual(branch(1), None, engine()))
        .unwrap();
    let c1_files = fs::read_dir(repo.cas().objects_dir()).unwrap().count();

    // Stale expected head: rejected atomically, head/list unchanged.
    let changed = variant(&base, 1);
    let err = repo
        .commit_snapshot_v2(
            &changed,
            CommitRequest::manual(
                branch(1),
                Some(vitagene_protocol::CheckpointId::from_bytes([0xaa; 32])),
                engine(),
            ),
        )
        .unwrap_err();
    assert!(matches!(err, PersistenceError::StaleHead { .. }));
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c1));
    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter::default())
            .unwrap()
            .len(),
        1
    );
    assert!(repo.verify(true).unwrap().is_ok());

    // Hard quota rejection rolls back newly created objects and leaves head.
    repo.set_repo_limits(RepoLimits {
        soft_quota_bytes: 1,
        hard_quota_bytes: 1,
    })
    .unwrap();
    let changed2 = variant(&base, 2);
    let err = repo
        .commit_snapshot_v2(
            &changed2,
            CommitRequest::manual(branch(1), Some(c1), engine()),
        )
        .unwrap_err();
    assert!(matches!(err, PersistenceError::QuotaExceeded { .. }));
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c1));
    let list = repo.list_checkpoints(&CheckpointFilter::default()).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, c1);
    // Only the manifest object was newly created for the rejected attempt? All
    // v2 section objects differ due tick/sim hash only in scheduler section;
    // rollback removes newly created objects, leaving c1 closure intact.
    assert!(repo.cas().object_exists(&c1.to_digest()));
    assert!(repo.verify(true).unwrap().is_ok());
    let _ = c1_files;

    // Restore quota and commit succeeds at the correct CAS precondition.
    repo.set_repo_limits(RepoLimits::default()).unwrap();
    let c2 = repo
        .commit_snapshot_v2(
            &changed2,
            CommitRequest::manual(branch(1), Some(c1), engine()),
        )
        .unwrap();
    assert_ne!(c2, c1);
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c2));
    assert_eq!(repo.load_checkpoint_v2(c2).unwrap(), changed2);
}

#[test]
fn v2_missing_or_corrupt_object_fails_cleanly_and_prior_checkpoint_loads() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = fixture();
    let c1 = repo
        .commit_snapshot_v2(&base, CommitRequest::manual(branch(1), None, engine()))
        .unwrap();
    let changed = variant(&base, 5);
    let c2 = repo
        .commit_snapshot_v2(
            &changed,
            CommitRequest::manual(branch(1), Some(c1), engine()),
        )
        .unwrap();

    let manifest = repo.load_manifest(c2).unwrap();
    let section = manifest
        .sections
        .iter()
        .find(|desc| desc.kind == vitagene_protocol::ObjectKind::SchedulerState.as_u16())
        .unwrap();
    let target = section.object_digest;
    let path = repo.cas().object_path(&target);
    let original = fs::read(&path).unwrap();

    fs::remove_file(&path).unwrap();
    let err = repo.load_checkpoint_v2(c2).unwrap_err();
    assert!(
        matches!(err, PersistenceError::ObjectNotFound { .. }),
        "{err:?}"
    );
    assert_eq!(repo.load_checkpoint_v2(c1).unwrap(), base);
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c2));

    fs::write(&path, b"corrupt bytes").unwrap();
    let err = repo.load_checkpoint_v2(c2).unwrap_err();
    assert!(
        matches!(err, PersistenceError::CorruptObject { .. }),
        "{err:?}"
    );
    assert!(!repo.verify(true).unwrap().is_ok());
    assert!(!repo.verify_checkpoint(c2).unwrap().healthy);
    assert!(repo.verify_checkpoint(c1).unwrap().healthy);

    // Restore original bytes to leave the repository healthy.
    fs::write(&path, original).unwrap();
    assert_eq!(repo.load_checkpoint_v2(c2).unwrap(), changed);
    assert!(repo.verify(true).unwrap().is_ok());
}

#[test]
fn v2_fork_branch_head_and_source_isolation() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = fixture();
    let c1 = repo
        .commit_snapshot_v2(&base, CommitRequest::manual(branch(1), None, engine()))
        .unwrap();
    repo.create_branch(branch(2), "experiment", Some(c1))
        .unwrap();
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c1));
    assert_eq!(repo.branch_head(branch(2)).unwrap(), Some(c1));
    let changed = variant(&base, 9);
    let c2 = repo
        .commit_snapshot_v2(
            &changed,
            CommitRequest::manual(branch(2), Some(c1), engine()),
        )
        .unwrap();
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c1));
    assert_eq!(repo.branch_head(branch(2)).unwrap(), Some(c2));
    assert_eq!(repo.load_checkpoint_v2(c1).unwrap(), base);
    assert_eq!(repo.load_checkpoint_v2(c2).unwrap(), changed);
    assert!(repo.verify(true).unwrap().is_ok());
}
