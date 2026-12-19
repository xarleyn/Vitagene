//! VIT-34 persistence integration: additive long-state extension v12 roundtrip,
//! deterministic StateRootHash v2 over CAS/loaded checkpoints and diff coverage.

use tempfile::TempDir;
use vitagene_persistence::{CommitRequest, DiffCollection, WorldRepository};
use vitagene_protocol::BranchId;
use vitagene_protocol::snapshot_v2::{
    CellInstructionCounterV2, SchedulerLongStateV2, WorldSnapshotV2,
};

fn branch(id: u128) -> BranchId {
    BranchId::from_u128(id)
}

fn snapshot_with_long_state() -> WorldSnapshotV2 {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    snapshot.scheduler.long_state = Some(SchedulerLongStateV2 {
        external_matter_input_raw: 77,
        vm_instructions_u128: u128::from(u64::MAX) + 5,
        cell_instructions: vec![CellInstructionCounterV2 {
            cell_id: 1,
            instructions: u128::MAX,
        }],
    });
    snapshot
}

#[test]
fn v2_checkpoint_roundtrip_preserves_long_state_and_state_root_v2() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = snapshot_with_long_state();
    let root = snapshot.state_root_v2().unwrap();
    let legacy_hash = snapshot.state_hash().unwrap();
    let id = repo
        .commit_snapshot_v2(
            &snapshot,
            CommitRequest::manual(branch(1), None, "vitagene-state-root-v2-test").with_pinned(true),
        )
        .unwrap();

    let manifest = repo.load_manifest(id).unwrap();
    assert_eq!(manifest.snapshot_schema_version, 2);
    assert_eq!(manifest.state_hash, legacy_hash);
    assert_ne!(manifest.state_hash, root.root());

    let loaded = repo.load_checkpoint_v2_detailed(id).unwrap();
    assert_eq!(loaded.snapshot, snapshot);
    assert_eq!(loaded.state_root_v2().unwrap().root(), root.root());
    assert_eq!(
        loaded.snapshot.scheduler.long_state.as_ref().unwrap(),
        snapshot.scheduler.long_state.as_ref().unwrap()
    );
    assert!(repo.verify(true).unwrap().is_ok());
}

#[test]
fn v2_diff_reports_long_state_changes_and_keeps_roots_distinct() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = snapshot_with_long_state();
    let mut changed = base.clone();
    let long_state = changed.scheduler.long_state.as_mut().unwrap();
    long_state.vm_instructions_u128 += 1;
    long_state.cell_instructions[0].instructions -= 1;

    let c1 = repo
        .commit_snapshot_v2(
            &base,
            CommitRequest::manual(branch(2), None, "vitagene-state-root-v2-test")
                .with_pinned(false),
        )
        .unwrap();
    let c2 = repo
        .commit_snapshot_v2(
            &changed,
            CommitRequest::manual(branch(2), Some(c1), "vitagene-state-root-v2-test")
                .with_pinned(false),
        )
        .unwrap();
    assert_ne!(c1, c2);
    assert_ne!(
        base.state_root_v2().unwrap().root(),
        changed.state_root_v2().unwrap().root()
    );

    let diff = repo
        .diff_checkpoints(c1, c2, vitagene_persistence::DiffOptions::default())
        .unwrap();
    assert!(!diff.snapshots_equal);
    let scheduler = diff
        .collection(DiffCollection::Scheduler)
        .expect("scheduler collection present");
    assert!(scheduler.changed);
    let mut fields: Vec<String> = scheduler
        .metadata
        .iter()
        .map(|change| change.field.clone())
        .collect();
    for entry in &scheduler.entries {
        fields.extend(entry.fields.iter().map(|change| change.field.clone()));
    }
    assert!(
        fields
            .iter()
            .any(|field| field.contains("vm_instructions_u128")),
        "diff fields: {fields:?}"
    );
    assert!(
        fields
            .iter()
            .any(|field| field.contains("cell_instructions")),
        "diff fields: {fields:?}"
    );

    // The persisted checkpoints expose matching roots on both legs.
    assert_eq!(
        repo.load_checkpoint_v2_detailed(c1)
            .unwrap()
            .state_root_v2()
            .unwrap()
            .root(),
        base.state_root_v2().unwrap().root()
    );
    assert_eq!(
        repo.load_checkpoint_v2_detailed(c2)
            .unwrap()
            .state_root_v2()
            .unwrap()
            .root(),
        changed.state_root_v2().unwrap().root()
    );
}
