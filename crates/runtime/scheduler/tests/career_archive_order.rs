//! Same-tick career retention order across real v2 checkpoint round trips.

use tempfile::TempDir;
use vitagene_cell::DeathCause;
use vitagene_core::CellId;
use vitagene_persistence::{
    CommitRequest, DiffCollection, DiffOptions, FieldChange, WorldRepository,
};
use vitagene_protocol::{StateRootCollectionKind, WorldSnapshotV2, diff_state_root_v2};
use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID, SimConfig, Simulation};

fn snapshot<const N: usize>(order: [u64; N]) -> WorldSnapshotV2 {
    let mut config = SimConfig {
        initial_cells: N as u32 + 1,
        ..SimConfig::default()
    };
    // The remaining cell will fail maintenance on the next step.
    config.cell.initial_energy_raw = config.cell.maintenance_cost_raw - 1;
    let mut sim = Simulation::from_asm(config, "GENE Idle\n    HALT\nEND\n").unwrap();
    sim.set_career_retention(N as u32).unwrap();
    for id in order {
        sim.kill_cell(CellId(id), DeathCause::UserCommand)
            .unwrap()
            .unwrap();
    }
    assert!(sim.audit().balanced);
    sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap()
}

fn queue(sim: &Simulation) -> Vec<u64> {
    sim.career_snapshot()
        .archived
        .iter()
        .map(|r| r.cell_id)
        .collect()
}

#[test]
fn same_tick_archives_have_equal_v2_roots_but_evict_different_records_after_restore() {
    let ab = snapshot([1, 2]);
    let ba = snapshot([2, 1]);
    let mut reordered = ab.clone();
    reordered
        .scheduler
        .careers
        .as_mut()
        .unwrap()
        .archived
        .swap(0, 1);
    assert_eq!(reordered, ba, "only the archive queue order differs");
    let roots = diff_state_root_v2(&ab, &ba).unwrap();
    assert!(roots.equal);
    assert!(roots.first_leaf_divergence.is_none());
    assert_ne!(ab.state_hash().unwrap(), ba.state_hash().unwrap());

    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let request = |parent| CommitRequest::manual(HOST_BRANCH_ID, parent, "career-archive-order");
    let left = repo.commit_snapshot_v2(&ab, request(None)).unwrap();
    let right = repo.commit_snapshot_v2(&ba, request(Some(left))).unwrap();
    let diff = repo
        .diff_checkpoints(left, right, DiffOptions::default())
        .unwrap();
    assert!(!diff.state_hash_equal && !diff.snapshots_equal);
    let scheduler = diff.collection(DiffCollection::Scheduler).unwrap();
    assert!(scheduler.changed);
    let fields = &scheduler.entries[0].fields;
    assert!(fields.contains(&FieldChange::modified(
        "careers.archived[0].cell_id",
        "1",
        "2"
    )));
    assert!(fields.iter().all(|f| f.field != "unlisted_change"));

    let restore = |id| Simulation::from_snapshot_v2(&repo.load_checkpoint_v2(id).unwrap()).unwrap();
    let mut a = restore(left);
    let mut b = restore(right);
    assert_eq!(queue(&a), [1, 2]);
    assert_eq!(queue(&b), [2, 1]);
    assert_eq!(a.state_hash(), b.state_hash());
    for sim in [&mut a, &mut b] {
        sim.step().unwrap();
        assert!(sim.audit().balanced);
        assert!(sim.cells().is_empty());
        assert_eq!(sim.careers_evicted(), 1);
    }
    assert_eq!(queue(&a), [2, 3]);
    assert_eq!(queue(&b), [1, 3]);
    assert_eq!(a.state_hash(), b.state_hash());
    let after = diff_state_root_v2(
        &a.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap(),
        &b.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap(),
    )
    .unwrap();
    assert!(!after.equal);
    assert_eq!(
        after.first_leaf_divergence.unwrap().collection,
        StateRootCollectionKind::CareerRecord
    );
}

#[test]
fn checkpoint_diff_distinguishes_record_content_queue_order_and_missing_extension() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let request = |parent| CommitRequest::manual(HOST_BRANCH_ID, parent, "career-archive-diff");
    let base = snapshot([1, 2, 3]);
    let first = repo.commit_snapshot_v2(&base, request(None)).unwrap();
    let mut head = first;
    let mut compare = |other: &WorldSnapshotV2| {
        head = repo.commit_snapshot_v2(other, request(Some(head))).unwrap();
        let diff = repo
            .diff_checkpoints(first, head, DiffOptions::default())
            .unwrap();
        diff.collection(DiffCollection::Scheduler).unwrap().entries[0]
            .fields
            .clone()
    };

    // An earlier change to a counter must not mask a later change of order.
    let mut mixed = base.clone();
    mixed.scheduler.counters.vm_faults += 1;
    let careers = mixed.scheduler.careers.as_mut().unwrap();
    careers.capacity += 1;
    careers.evicted += 1;
    careers.live[0].counts.actions += 1;
    careers.archived[0].counts.actions += 1;
    careers.archived.swap(1, 2);
    let fields = compare(&mixed);
    for field in [
        "counters.vm_faults",
        "careers.capacity",
        "careers.evicted",
        "careers.live",
        "careers.archived",
    ] {
        assert!(fields.iter().any(|f| f.field == field), "missing {field}");
    }
    assert!(fields.contains(&FieldChange::modified(
        "careers.archived[1].cell_id",
        "2",
        "3"
    )));

    let mut content = base.clone();
    content.scheduler.careers.as_mut().unwrap().archived[0]
        .counts
        .actions += 1;
    let fields = compare(&content);
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].field, "careers.archived");

    let mut legacy = base.clone();
    legacy.scheduler.careers = None;
    assert_eq!(
        compare(&legacy),
        [FieldChange::modified("careers.present", "true", "false")]
    );
}
