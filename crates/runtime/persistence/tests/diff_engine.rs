//! Checkpoint/branch diff engine acceptance tests (read-only, v1/v2, LCA,
//! collection diffs, pagination, typed errors).

use std::fs;

use tempfile::TempDir;
use vitagene_persistence::{
    AncestorSource, AncestorStatus, CheckpointDiff, CommitRequest, DiffChangeKind, DiffCollection,
    DiffKey, DiffOptions, MAX_DIFF_LIMIT, PersistenceError, WorldRepository,
};
use vitagene_protocol::snapshot_v2::{
    BondPageV2, CellLifecycleV2, CellPageV2, CellStateV2, CmpFlagsV2, GenomeEntryV2, GenomeStoreV2,
    LineageRecordV2, OrganismComponentV2, OrganismEdgeV2, OrganismStateV2, PhysicsBodyV2,
    PhysicsRemaindersV2, PhysicsStateV2, ReplayInputRecordV2, ReplayStateV2, V2_CELL_BOND_SLOTS,
    V2_VM_MEMORY_BYTES, V2_VM_REGISTER_COUNT, VmPageV2, VmStateV2, WorldSnapshotV2,
};
use vitagene_protocol::{BranchId, CheckpointId, Digest, WorldSnapshot};

fn branch(id: u128) -> BranchId {
    BranchId::from_u128(id)
}

fn engine() -> &'static str {
    "vitagene-diff-test"
}

fn commit_v2(
    repo: &WorldRepository,
    branch_id: BranchId,
    expected_head: Option<CheckpointId>,
    snapshot: &WorldSnapshotV2,
) -> CheckpointId {
    repo.commit_snapshot_v2(
        snapshot,
        CommitRequest::manual(branch_id, expected_head, engine()).with_pinned(false),
    )
    .unwrap()
}

fn commit_v1(
    repo: &WorldRepository,
    branch_id: BranchId,
    expected_head: Option<CheckpointId>,
    snapshot: &WorldSnapshot,
) -> CheckpointId {
    repo.commit_snapshot(
        snapshot,
        CommitRequest::manual(branch_id, expected_head, engine()).with_pinned(false),
    )
    .unwrap()
}

fn make_cell(id: u64) -> CellStateV2 {
    CellStateV2 {
        id,
        genome: 1,
        position_x_raw: 0,
        position_y_raw: 0,
        velocity_x_raw: 0,
        velocity_y_raw: 0,
        radius_raw: 65_536,
        energy_raw: 1_000,
        n_raw: 0,
        f_raw: 0,
        b_raw: 0,
        m_raw: 0,
        d_raw: 0,
        x_raw: 0,
        age_ticks: 0,
        birth_tick: 0,
        birth_depth: 0,
        membrane_integrity_raw: 65_536,
        damage_raw: 0,
        light_accumulator_raw: 0,
        alive: true,
        lifecycle: CellLifecycleV2::Active,
        bond_slots: vec![None; V2_CELL_BOND_SLOTS],
    }
}

fn make_vm(cell_id: u64) -> VmStateV2 {
    VmStateV2 {
        cell_id,
        registers: vec![0; V2_VM_REGISTER_COUNT],
        memory: vec![0; V2_VM_MEMORY_BYTES],
        ip: 0,
        active_gene: 0,
        fuel: 100,
        flags: CmpFlagsV2 {
            eq: false,
            lt: false,
            gt: false,
        },
        faults: 0,
        last_fault: None,
        halted: false,
        epigenome: vec![false; V2_VM_REGISTER_COUNT],
        tick: 0,
    }
}

fn populated_v2() -> WorldSnapshotV2 {
    let mut snapshot = WorldSnapshotV2::fixture_v2();
    snapshot.cells = CellPageV2 {
        next_cell_id: 2,
        cells: vec![make_cell(1)],
    };
    snapshot.vm = VmPageV2 {
        states: vec![make_vm(1)],
    };
    // Non-empty v2 BondPage decode currently fails in vitagene-protocol
    // (ensure_remaining uses 54 bytes per bond while canonical bonds are 42);
    // v2 bond diffs are covered by the diff unit test without a CAS roundtrip.
    snapshot.bonds = BondPageV2 {
        next_bond_id: 1,
        bonds: Vec::new(),
    };
    snapshot.genomes = GenomeStoreV2 {
        next_id: 2,
        entries: vec![GenomeEntryV2 {
            id: 1,
            digest: [0x33; 32],
            bytes: vec![0x10, 0x20, 0x30],
        }],
    };
    snapshot
}

fn field_names(fields: &[vitagene_persistence::FieldChange]) -> Vec<&str> {
    fields.iter().map(|change| change.field.as_str()).collect()
}

fn assert_empty_diff(diff: &CheckpointDiff) {
    assert!(diff.snapshots_equal, "expected equal snapshots: {diff:?}");
    assert_eq!(diff.total_changes, 0);
    assert_eq!(diff.collections.len(), DiffCollection::ALL.len());
    for collection in &diff.collections {
        assert!(
            !collection.changed,
            "{} unexpectedly changed",
            collection.collection
        );
        assert!(collection.metadata.is_empty());
        assert!(collection.entries.is_empty());
        assert_eq!(collection.total_entries, 0);
    }
}

#[test]
fn identical_snapshot_checkpoints_have_empty_deterministic_diff() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = populated_v2();
    let c1 = commit_v2(&repo, branch(1), None, &snapshot);
    let c2 = commit_v2(&repo, branch(1), Some(c1), &snapshot);

    let same_id = repo
        .diff_checkpoints(c1, c1, DiffOptions::default())
        .unwrap();
    assert_empty_diff(&same_id);
    assert!(same_id.state_hash_equal);
    assert_eq!(same_id.ancestor.status, AncestorStatus::Available);
    assert_eq!(
        same_id.ancestor.source,
        Some(AncestorSource::SameCheckpoint)
    );
    assert_eq!(same_id.ancestor.lca_checkpoint_id, Some(c1));
    assert!(!same_id.ancestor.diverged);

    let first = repo
        .diff_checkpoints(c1, c2, DiffOptions::default())
        .unwrap();
    let second = repo
        .diff_checkpoints(c1, c2, DiffOptions::default())
        .unwrap();
    assert_eq!(first, second, "diff must be deterministic");
    assert_empty_diff(&first);
    assert!(first.state_hash_equal);
    assert_eq!(first.ancestor.status, AncestorStatus::Available);
    assert_eq!(first.ancestor.source, Some(AncestorSource::ParentLinks));
    assert_eq!(first.ancestor.lca_checkpoint_id, Some(c1));
    assert!(first.ancestor.left_is_ancestor_of_right);
    assert!(!first.ancestor.right_is_ancestor_of_left);
    assert!(!first.ancestor.diverged);
    assert_eq!(first.ancestor.left_distance_to_lca, Some(0));
    assert_eq!(first.ancestor.right_distance_to_lca, Some(1));

    // Comparing in the other direction is symmetric in counts and flips the
    // ancestor flags.
    let reversed = repo
        .diff_checkpoints(c2, c1, DiffOptions::default())
        .unwrap();
    assert_empty_diff(&reversed);
    assert!(reversed.ancestor.right_is_ancestor_of_left);
    assert!(!reversed.ancestor.left_is_ancestor_of_right);
}

#[test]
fn single_field_cell_vm_bond_genome_and_section_changes_are_precise() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = populated_v2();
    let c1 = commit_v2(&repo, branch(1), None, &base);

    let mut changed = base.clone();
    changed.world_config.seed += 1;
    changed.scheduler.sim_state_hash = Digest::from_bytes([0x77; 32]);
    changed.cells.cells[0].energy_raw += 1;
    changed.vm.states[0].ip = 7;
    changed.genomes.entries[0].bytes[0] = 0x99;
    changed.fields.channels[1].current_raw[2] = 42;
    changed.rng.streams[0].state += 1;
    let c2 = commit_v2(&repo, branch(1), Some(c1), &changed);

    let diff = repo
        .diff_checkpoints(c1, c2, DiffOptions::default())
        .unwrap();
    assert!(!diff.snapshots_equal);
    assert!(!diff.state_hash_equal);
    assert_eq!(diff.ancestor.lca_checkpoint_id, Some(c1));
    assert!(!diff.ancestor.diverged);

    let expect_single_section = |collection: DiffCollection, expected_field: &str| {
        let diff_col = diff.collection(collection).unwrap();
        assert!(diff_col.changed, "{collection} must change");
        assert_eq!(diff_col.modified, 1, "{collection}");
        assert_eq!(diff_col.added, 0);
        assert_eq!(diff_col.removed, 0);
        assert_eq!(diff_col.entries.len(), 1);
        assert_eq!(diff_col.entries[0].key, DiffKey::Section);
        assert_eq!(diff_col.entries[0].change, DiffChangeKind::Modified);
        assert_eq!(
            field_names(&diff_col.entries[0].fields),
            vec![expected_field]
        );
    };

    expect_single_section(DiffCollection::WorldConfig, "seed");
    expect_single_section(DiffCollection::Scheduler, "sim_state_hash");
    expect_single_section(DiffCollection::Fields, "channels[1].current_raw");

    let cells = diff.collection(DiffCollection::Cells).unwrap();
    assert_eq!((cells.added, cells.removed, cells.modified), (0, 0, 1));
    assert!(cells.metadata.is_empty());
    let cell_entry = &cells.entries[0];
    assert_eq!(cell_entry.key, DiffKey::Cell(1));
    assert_eq!(field_names(&cell_entry.fields), vec!["energy_raw"]);

    let vm = diff.collection(DiffCollection::Vm).unwrap();
    assert_eq!((vm.added, vm.removed, vm.modified), (0, 0, 1));
    assert_eq!(vm.entries[0].key, DiffKey::VmState(1));
    assert_eq!(field_names(&vm.entries[0].fields), vec!["ip"]);

    let bonds = diff.collection(DiffCollection::Bonds).unwrap();
    assert!(!bonds.changed);

    let genomes = diff.collection(DiffCollection::Genomes).unwrap();
    assert_eq!(
        (genomes.added, genomes.removed, genomes.modified),
        (0, 0, 1)
    );
    assert_eq!(genomes.entries[0].key, DiffKey::Genome(1));
    assert_eq!(field_names(&genomes.entries[0].fields), vec!["bytes"]);

    let rng = diff.collection(DiffCollection::Rng).unwrap();
    assert_eq!((rng.added, rng.removed, rng.modified), (0, 0, 1));
    assert_eq!(rng.entries[0].key, DiffKey::RngStream(0));
    assert_eq!(field_names(&rng.entries[0].fields), vec!["state"]);

    for unchanged in [
        DiffCollection::Lineage,
        DiffCollection::Physics,
        DiffCollection::Evolution,
        DiffCollection::Replay,
        DiffCollection::Analytics,
    ] {
        assert!(
            !diff.collection(unchanged).unwrap().changed,
            "{unchanged} should be unchanged"
        );
    }
    assert_eq!(diff.total_changes, 7);
}

#[test]
fn added_removed_cells_and_metadata_respect_limits_and_pagination() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let mut base = WorldSnapshotV2::fixture_v2();
    base.cells = CellPageV2 {
        next_cell_id: 6,
        cells: (1..=5).map(make_cell).collect(),
    };
    let c1 = commit_v2(&repo, branch(1), None, &base);

    let mut changed = base.clone();
    changed.cells = CellPageV2 {
        next_cell_id: 8,
        cells: vec![
            make_cell(1),
            make_cell(3),
            make_cell(5),
            make_cell(6),
            make_cell(7),
        ],
    };
    let c2 = commit_v2(&repo, branch(1), Some(c1), &changed);

    let full = repo
        .diff_checkpoints(c1, c2, DiffOptions::default())
        .unwrap();
    let cells = full.collection(DiffCollection::Cells).unwrap();
    assert!(cells.changed);
    assert_eq!((cells.added, cells.removed, cells.modified), (2, 2, 0));
    assert_eq!(cells.total_entries, 4);
    assert_eq!(cells.metadata.len(), 1);
    assert_eq!(cells.metadata[0].field, "next_cell_id");
    assert_eq!(cells.entries.len(), 4);
    assert_eq!(
        cells
            .entries
            .iter()
            .map(|e| e.key.clone())
            .collect::<Vec<_>>(),
        vec![
            DiffKey::Cell(2),
            DiffKey::Cell(4),
            DiffKey::Cell(6),
            DiffKey::Cell(7),
        ]
    );
    assert_eq!(
        cells.entries.iter().map(|e| e.change).collect::<Vec<_>>(),
        vec![
            DiffChangeKind::Removed,
            DiffChangeKind::Removed,
            DiffChangeKind::Added,
            DiffChangeKind::Added,
        ]
    );

    let page_one = repo
        .diff_checkpoints(c1, c2, DiffOptions::new(1, 2))
        .unwrap();
    let cells_one = page_one.collection(DiffCollection::Cells).unwrap();
    assert_eq!(
        (cells_one.added, cells_one.removed, cells_one.modified),
        (2, 2, 0)
    );
    assert_eq!(cells_one.total_entries, 4);
    assert_eq!(cells_one.offset, 1);
    assert_eq!(cells_one.limit, 2);
    assert_eq!(cells_one.entries.len(), 2);
    assert_eq!(cells_one.entries[0].key, DiffKey::Cell(4));
    assert_eq!(cells_one.entries[1].key, DiffKey::Cell(6));
    assert!(cells_one.has_more);

    let page_two = repo
        .diff_checkpoints(c1, c2, DiffOptions::new(2, 2))
        .unwrap();
    let cells_two = page_two.collection(DiffCollection::Cells).unwrap();
    assert_eq!(cells_two.entries.len(), 2);
    assert_eq!(cells_two.entries[0].key, DiffKey::Cell(6));
    assert_eq!(cells_two.entries[1].key, DiffKey::Cell(7));
    assert!(!cells_two.has_more);
    assert_eq!(cells_two.total_entries, 4);

    let beyond = repo
        .diff_checkpoints(c1, c2, DiffOptions::new(4, 2))
        .unwrap();
    let cells_beyond = beyond.collection(DiffCollection::Cells).unwrap();
    assert!(cells_beyond.entries.is_empty());
    assert!(!cells_beyond.has_more);
    assert_eq!(cells_beyond.total_entries, 4);

    let zero_limit = repo
        .diff_checkpoints(c1, c2, DiffOptions::new(0, 0))
        .unwrap();
    let cells_zero = zero_limit.collection(DiffCollection::Cells).unwrap();
    assert!(cells_zero.entries.is_empty());
    assert!(cells_zero.has_more);

    let clamped = repo
        .diff_checkpoints(c1, c2, DiffOptions::new(0, MAX_DIFF_LIMIT + 500))
        .unwrap();
    assert_eq!(
        clamped.collection(DiffCollection::Cells).unwrap().limit,
        MAX_DIFF_LIMIT
    );
}

#[test]
fn forked_branches_report_lca_divergence_and_branch_compare_summary() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = populated_v2();
    let c1 = repo
        .commit_snapshot_v2(
            &base,
            CommitRequest::manual(branch(1), None, engine()).with_branch_name("main"),
        )
        .unwrap();
    repo.create_branch(branch(2), "forked", Some(c1)).unwrap();

    let mut right_snapshot = base.clone();
    right_snapshot.cells.cells[0].energy_raw += 5;
    let c2 = commit_v2(&repo, branch(2), Some(c1), &right_snapshot);

    let mut left_snapshot = base.clone();
    left_snapshot.cells.cells[0].position_x_raw += 7;
    let c3 = commit_v2(&repo, branch(1), Some(c1), &left_snapshot);

    let report = repo
        .compare_branches(branch(1), branch(2), DiffOptions::default())
        .unwrap();
    assert_eq!(report.left_branch.name, "main");
    assert_eq!(report.left_branch.head_checkpoint_id, Some(c3));
    assert_eq!(report.left_branch.fork_checkpoint_id, None);
    assert_eq!(report.right_branch.name, "forked");
    assert_eq!(report.right_branch.head_checkpoint_id, Some(c2));
    assert_eq!(report.right_branch.fork_checkpoint_id, Some(c1));
    assert_eq!(report.left_branch.head_tick, Some(base.scheduler.tick));
    assert_eq!(report.right_branch.head_tick, Some(base.scheduler.tick));

    let ancestor = report.ancestor();
    assert_eq!(ancestor.status, AncestorStatus::Available);
    assert_eq!(ancestor.source, Some(AncestorSource::ParentLinks));
    assert_eq!(ancestor.lca_checkpoint_id, Some(c1));
    assert_eq!(ancestor.lca_tick, Some(base.scheduler.tick));
    assert!(ancestor.diverged);
    assert!(!ancestor.left_is_ancestor_of_right);
    assert!(!ancestor.right_is_ancestor_of_left);
    assert_eq!(ancestor.left_distance_to_lca, Some(1));
    assert_eq!(ancestor.right_distance_to_lca, Some(1));
    assert_eq!(ancestor.left_branch_fork_checkpoint, None);
    assert_eq!(ancestor.right_branch_fork_checkpoint, Some(c1));
    assert!(ancestor.unavailable_reason.is_none());

    let cells = report.collection(DiffCollection::Cells).unwrap();
    assert_eq!((cells.added, cells.removed, cells.modified), (0, 0, 1));
    assert_eq!(cells.entries[0].key, DiffKey::Cell(1));
    assert_eq!(
        field_names(&cells.entries[0].fields),
        vec!["position_x_raw", "energy_raw"]
    );

    // Same checkpoint diff agrees with branch compare.
    let direct = repo
        .diff_checkpoints(c3, c2, DiffOptions::default())
        .unwrap();
    assert_eq!(direct, report.diff);

    // Fast-forward comparison: old branch is an ancestor of main.
    repo.create_branch(branch(3), "old", Some(c1)).unwrap();
    let fast_forward = repo
        .compare_branches(branch(3), branch(1), DiffOptions::default())
        .unwrap();
    assert!(fast_forward.ancestor().left_is_ancestor_of_right);
    assert!(!fast_forward.ancestor().right_is_ancestor_of_left);
    assert!(!fast_forward.ancestor().diverged);
    assert_eq!(fast_forward.ancestor().left_distance_to_lca, Some(0));
    assert_eq!(fast_forward.ancestor().right_distance_to_lca, Some(1));

    // Comparing a branch with itself is an empty diff at its own head.
    let self_compare = repo
        .compare_branches(branch(1), branch(1), DiffOptions::default())
        .unwrap();
    assert_eq!(
        self_compare.ancestor().source,
        Some(AncestorSource::SameCheckpoint)
    );
    assert_eq!(self_compare.ancestor().lca_checkpoint_id, Some(c3));
    assert_empty_diff(&self_compare.diff);
}

#[test]
fn lca_is_honestly_unavailable_without_parent_links_or_fork_metadata() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = populated_v2();
    let c1 = commit_v2(&repo, branch(1), None, &base);
    repo.create_branch(branch(2), "orphan", None).unwrap();
    let mut other = base.clone();
    other.cells.cells[0].energy_raw += 1;
    let c2 = commit_v2(&repo, branch(2), None, &other);

    let diff = repo
        .diff_checkpoints(c1, c2, DiffOptions::default())
        .unwrap();
    assert_eq!(diff.ancestor.status, AncestorStatus::Unavailable);
    assert_eq!(diff.ancestor.lca_checkpoint_id, None);
    assert_eq!(diff.ancestor.lca_tick, None);
    assert_eq!(diff.ancestor.lca_state_hash, None);
    assert_eq!(diff.ancestor.lca_branch_id, None);
    assert_eq!(diff.ancestor.source, None);
    assert!(!diff.ancestor.diverged);
    assert!(diff.ancestor.unavailable_reason.is_some());
    assert_eq!(diff.ancestor.left_branch_fork_checkpoint, None);
    assert_eq!(diff.ancestor.right_branch_fork_checkpoint, None);

    let report = repo
        .compare_branches(branch(1), branch(2), DiffOptions::default())
        .unwrap();
    assert_eq!(report.ancestor().status, AncestorStatus::Unavailable);
    assert_eq!(report.ancestor().lca_checkpoint_id, None);
}

#[test]
fn v1_snapshot_collections_diff_precisely_and_mixed_schema_is_rejected() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = WorldSnapshot::fixture_v1();
    let c1 = commit_v1(&repo, branch(1), None, &base);

    let identical = repo
        .diff_checkpoints(c1, c1, DiffOptions::default())
        .unwrap();
    assert_empty_diff(&identical);

    let mut changed = base.clone();
    changed.world_config.seed += 1;
    changed.cell_pages[0].energy_q16_16[0] += 1;
    changed.vm_pages[0].ip[0] = 9;
    changed.bond_pages[0].stiffness_q16_16[0] += 1;
    changed.field_tiles[0].values_q16_16[0] += 1;
    changed.rng_state.streams[0].state[0] += 1;
    changed.lineage_segments[0].sealed = false;
    changed.physics_state.warm_start_impulses[0].normal_impulse_q16_16 += 1;
    changed.evolution_state.detectors[0].armed = false;
    changed.journal_segments[0].records[0].payload.push(0xcc);
    changed.analytics_segments[0].payload[0] ^= 0xff;
    let c2 = commit_v1(&repo, branch(1), Some(c1), &changed);

    let diff = repo
        .diff_checkpoints(c1, c2, DiffOptions::default())
        .unwrap();
    assert!(!diff.snapshots_equal);
    assert_eq!(diff.left.snapshot_schema_version, 1);
    assert_eq!(diff.right.snapshot_schema_version, 1);
    assert_eq!(diff.ancestor.lca_checkpoint_id, Some(c1));

    let world_config = diff.collection(DiffCollection::WorldConfig).unwrap();
    assert_eq!(field_names(&world_config.entries[0].fields), vec!["seed"]);

    let cells = diff.collection(DiffCollection::Cells).unwrap();
    assert_eq!(cells.entries[0].key, DiffKey::Cell(1));
    assert_eq!(field_names(&cells.entries[0].fields), vec!["energy_q16_16"]);

    let vm = diff.collection(DiffCollection::Vm).unwrap();
    assert_eq!(vm.entries[0].key, DiffKey::VmState(1));
    assert_eq!(field_names(&vm.entries[0].fields), vec!["ip"]);

    let bonds = diff.collection(DiffCollection::Bonds).unwrap();
    assert_eq!(bonds.entries[0].key, DiffKey::Bond(1));
    assert_eq!(
        field_names(&bonds.entries[0].fields),
        vec!["stiffness_q16_16"]
    );

    let fields = diff.collection(DiffCollection::Fields).unwrap();
    assert_eq!(
        fields.entries[0].key,
        DiffKey::FieldTile {
            field_id: 1,
            layer: 0,
            chunk_x: 0,
            chunk_y: 0,
        }
    );
    assert_eq!(
        field_names(&fields.entries[0].fields),
        vec!["values_q16_16"]
    );

    let rng = diff.collection(DiffCollection::Rng).unwrap();
    assert_eq!(rng.entries[0].key, DiffKey::RngStream(1));
    assert_eq!(field_names(&rng.entries[0].fields), vec!["state"]);

    let lineage = diff.collection(DiffCollection::Lineage).unwrap();
    assert_eq!(lineage.entries[0].key, DiffKey::LineageSegment(1));
    assert_eq!(field_names(&lineage.entries[0].fields), vec!["sealed"]);

    let physics = diff.collection(DiffCollection::Physics).unwrap();
    assert_eq!(physics.entries[0].key, DiffKey::PhysicsImpulse(1));
    assert_eq!(
        field_names(&physics.entries[0].fields),
        vec!["normal_impulse_q16_16"]
    );

    let evolution = diff.collection(DiffCollection::Evolution).unwrap();
    assert_eq!(evolution.entries[0].key, DiffKey::Detector(1));
    assert_eq!(field_names(&evolution.entries[0].fields), vec!["armed"]);

    let replay = diff.collection(DiffCollection::Replay).unwrap();
    assert_eq!(replay.entries[0].key, DiffKey::JournalSegment(1));
    assert_eq!(field_names(&replay.entries[0].fields), vec!["records"]);

    let analytics = diff.collection(DiffCollection::Analytics).unwrap();
    assert_eq!(analytics.entries[0].key, DiffKey::AnalyticsSegment(1));
    assert_eq!(field_names(&analytics.entries[0].fields), vec!["payload"]);

    // Mixed v1/v2 comparison is rejected with a typed request error.
    repo.create_branch(branch(2), "v2", None).unwrap();
    let mut v2 = populated_v2();
    v2.world_config.world_id = base.world_config.world_id;
    let c_v2 = commit_v2(&repo, branch(2), None, &v2);
    let err = repo
        .diff_checkpoints(c1, c_v2, DiffOptions::default())
        .unwrap_err();
    assert!(
        matches!(err, PersistenceError::InvalidRequest(ref message) if message.contains("schema versions")),
        "{err:?}"
    );
}

#[test]
fn v2_remaining_collections_detect_added_items_and_metadata() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = WorldSnapshotV2::fixture_v2();
    let c1 = commit_v2(&repo, branch(1), None, &base);

    let mut changed = base.clone();
    changed.cells = CellPageV2 {
        next_cell_id: 2,
        cells: vec![make_cell(1)],
    };
    changed.vm = VmPageV2 {
        states: vec![make_vm(1)],
    };
    changed.fields.channels[0].next_raw[0] = 5;
    changed.genomes = GenomeStoreV2 {
        next_id: 2,
        entries: vec![GenomeEntryV2 {
            id: 1,
            digest: [0x44; 32],
            bytes: vec![0x0a],
        }],
    };
    changed
        .rng
        .streams
        .push(vitagene_protocol::snapshot_v2::RngStreamStateV2 {
            stream_id: 4,
            state: 9,
            increment: 11,
        });
    changed.lineage = vitagene_protocol::snapshot_v2::LineageStateV2 {
        next_event_id: 2,
        records: vec![LineageRecordV2 {
            event_id: 1,
            genome_id: 1,
            parent_genome_ids: Vec::new(),
            edges: Vec::new(),
            mutation_kind: "none".to_owned(),
            tick: 0,
            cell_id: 1,
            lineage_id: 1,
            birth_depth: 0,
            fate: 0,
            genome_digest: None,
        }],
    };
    changed.physics = PhysicsStateV2 {
        solver_version: 1,
        bodies: vec![PhysicsBodyV2 {
            id: 1,
            pos_x_raw: 10,
            pos_y_raw: 20,
            vel_x_raw: 0,
            vel_y_raw: 0,
            radius_raw: 65_536,
            mass_raw: 65_536,
            alive: true,
            remainders: PhysicsRemaindersV2 {
                pos_x: 0,
                pos_y: 0,
                vel_x: 0,
                vel_y: 0,
            },
        }],
    };
    changed.organisms = OrganismStateV2 {
        next_organism_id: 2,
        components: vec![OrganismComponentV2 {
            id: 1,
            cells: vec![1, 2],
            creation_tick: 3,
            predecessors: Vec::new(),
        }],
        edges: vec![OrganismEdgeV2 {
            cell_a: 1,
            cell_b: 2,
        }],
    };
    changed.replay = ReplayStateV2 {
        segment_target_bytes: base.replay.segment_target_bytes,
        segment_max_bytes: base.replay.segment_max_bytes,
        sealed_segments: Vec::new(),
        active_records: vec![ReplayInputRecordV2 {
            seq: 1,
            tick: 0,
            phase: 0,
            kind_code: 0,
            kind_other_tag: None,
            payload: vec![1, 2],
        }],
        cursor: 0,
    };
    changed.scheduler.divide_requests.push(1);
    let c2 = commit_v2(&repo, branch(1), Some(c1), &changed);

    let diff = repo
        .diff_checkpoints(c1, c2, DiffOptions::default())
        .unwrap();

    let scheduler = diff.collection(DiffCollection::Scheduler).unwrap();
    assert_eq!(
        field_names(&scheduler.entries[0].fields),
        vec!["divide_requests"]
    );

    let cells = diff.collection(DiffCollection::Cells).unwrap();
    assert_eq!((cells.added, cells.removed, cells.modified), (1, 0, 0));
    assert_eq!(cells.entries[0].key, DiffKey::Cell(1));
    assert_eq!(cells.metadata[0].field, "next_cell_id");

    let vm = diff.collection(DiffCollection::Vm).unwrap();
    assert_eq!(vm.entries[0].key, DiffKey::VmState(1));
    assert_eq!(vm.entries[0].change, DiffChangeKind::Added);

    let bonds = diff.collection(DiffCollection::Bonds).unwrap();
    assert!(!bonds.changed);

    let fields = diff.collection(DiffCollection::Fields).unwrap();
    assert_eq!(
        field_names(&fields.entries[0].fields),
        vec!["channels[0].next_raw"]
    );

    let genomes = diff.collection(DiffCollection::Genomes).unwrap();
    assert_eq!(genomes.entries[0].key, DiffKey::Genome(1));
    assert_eq!(genomes.metadata[0].field, "next_id");

    let rng = diff.collection(DiffCollection::Rng).unwrap();
    assert_eq!(rng.entries[0].key, DiffKey::RngStream(4));
    assert_eq!(rng.entries[0].change, DiffChangeKind::Added);

    let lineage = diff.collection(DiffCollection::Lineage).unwrap();
    assert_eq!(lineage.entries[0].key, DiffKey::LineageEvent(1));
    assert_eq!(lineage.metadata[0].field, "next_event_id");

    let physics = diff.collection(DiffCollection::Physics).unwrap();
    assert_eq!(physics.entries[0].key, DiffKey::PhysicsBody(1));
    assert_eq!(physics.entries[0].change, DiffChangeKind::Added);

    let evolution = diff.collection(DiffCollection::Evolution).unwrap();
    assert_eq!(evolution.entries[0].key, DiffKey::Organism(1));
    let evolution_metadata: Vec<&str> = evolution
        .metadata
        .iter()
        .map(|field| field.field.as_str())
        .collect();
    assert_eq!(evolution_metadata, vec!["next_organism_id", "edges"]);

    let replay = diff.collection(DiffCollection::Replay).unwrap();
    assert_eq!(replay.entries[0].key, DiffKey::ReplayRecord(1));
    assert!(replay.metadata.iter().any(|field| field.field == "layout"));
}

#[test]
fn missing_pruned_corrupt_and_headless_branch_errors_are_typed_and_read_only() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = populated_v2();
    let c1 = commit_v2(&repo, branch(1), None, &base);
    let mut changed = base.clone();
    changed.cells.cells[0].energy_raw += 1;
    let c2 = commit_v2(&repo, branch(1), Some(c1), &changed);

    let before_checkpoints = repo
        .list_checkpoints(&vitagene_persistence::CheckpointFilter {
            include_pruned: true,
            ..Default::default()
        })
        .unwrap();
    let before_head = repo.branch_head(branch(1)).unwrap();
    let before_verify = repo.verify(true).unwrap();
    assert!(before_verify.is_ok());

    let valid = repo
        .diff_checkpoints(c2, c1, DiffOptions::default())
        .unwrap();
    assert!(!valid.snapshots_equal);

    assert_eq!(
        repo.list_checkpoints(&vitagene_persistence::CheckpointFilter {
            include_pruned: true,
            ..Default::default()
        })
        .unwrap(),
        before_checkpoints
    );
    assert_eq!(repo.branch_head(branch(1)).unwrap(), before_head);
    assert_eq!(repo.verify(true).unwrap(), before_verify);

    let missing = CheckpointId::from_bytes([0xab; 32]);
    assert!(matches!(
        repo.diff_checkpoints(missing, c1, DiffOptions::default()),
        Err(PersistenceError::CheckpointNotFound { .. })
    ));
    assert!(matches!(
        repo.diff_checkpoints(c1, missing, DiffOptions::default()),
        Err(PersistenceError::CheckpointNotFound { .. })
    ));
    assert!(matches!(
        repo.compare_branches(branch(99), branch(1), DiffOptions::default()),
        Err(PersistenceError::BranchNotFound { .. })
    ));
    repo.create_branch(branch(4), "empty", None).unwrap();
    assert!(matches!(
        repo.compare_branches(branch(4), branch(1), DiffOptions::default()),
        Err(PersistenceError::InvalidRequest(_))
    ));

    // Prune c1 (not head/pinned/fork) and check typed error.
    repo.delete_checkpoint(c1).unwrap();
    assert!(matches!(
        repo.diff_checkpoints(c1, c2, DiffOptions::default()),
        Err(PersistenceError::CheckpointPruned { .. })
    ));

    // Missing/corrupt section objects surface as typed errors.
    let manifest = repo.load_manifest(c2).unwrap();
    let section = manifest
        .sections
        .iter()
        .find(|desc| desc.kind == vitagene_protocol::ObjectKind::SchedulerState.as_u16())
        .unwrap();
    let path = repo.cas().object_path(&section.object_digest);
    let original = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    assert!(matches!(
        repo.diff_checkpoints(c2, c2, DiffOptions::default()),
        Err(PersistenceError::ObjectNotFound { .. })
    ));
    fs::write(&path, b"corrupt-diff-object").unwrap();
    assert!(matches!(
        repo.diff_checkpoints(c2, c2, DiffOptions::default()),
        Err(PersistenceError::CorruptObject { .. })
    ));
    fs::write(&path, original).unwrap();
    assert_eq!(
        repo.diff_checkpoints(c2, c2, DiffOptions::default())
            .unwrap()
            .total_changes,
        0
    );
    assert!(repo.verify(true).unwrap().is_ok());
}
