//! VIT-34 scheduler integration: StateRootHash v2 capture/restore/continuation,
//! additive long-state extension v12 (external matter ledger + u128 global and
//! scoped instruction counters), legacy snapshot compatibility and placement
//! independence.

use vitagene_cell::DeathCause;
use vitagene_core::{CellId, Fx};
use vitagene_protocol::snapshot_v2::{
    CellInstructionCounterV2, HeadingV2, SchedulerLongStateV2, SchedulerStateV2, V2_MAX_CELLS,
};
use vitagene_protocol::{ObjectKind, PAGED_SECTION_SCHEMA, ProtocolError, WorldId};
use vitagene_scheduler::{G0_PHOTOTROPH_ASM, HOST_WORLD_ID, SimConfig, SimError, Simulation};
use vitagene_world::WorldConfig;

const DIFFERENT_WORLD_ID: WorldId = WorldId::from_bytes([0x77; 16]);

fn small_config() -> SimConfig {
    SimConfig {
        initial_cells: 4,
        max_cells: 32,
        seed: 42,
        world: WorldConfig::new(16, 16, Fx::from_int(4)).with_chunk_size(16),
        ..SimConfig::default()
    }
}

#[test]
fn state_root_v2_roundtrip_captures_authoritative_state_and_continuation() {
    let mut sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    sim.run_ticks(20).unwrap();
    let legacy_before = sim.state_hash();
    let root_before = sim.state_root_v2(HOST_WORLD_ID).unwrap();

    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let snapshot_root = snapshot.state_root_v2().unwrap();
    assert_eq!(snapshot_root.root(), root_before.root());
    assert_eq!(snapshot.scheduler.sim_state_hash.as_bytes(), &legacy_before);
    assert_ne!(snapshot.state_hash().unwrap(), snapshot_root.root());

    // Legacy capture API remains byte-compatible with pre-ADR-0022 captures:
    // no extension v12 and no scoped counters, so its logical root differs
    // from the complete capture once scoped instruction counters exist.
    let legacy_snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    assert!(legacy_snapshot.scheduler.long_state.is_none());
    assert_ne!(
        legacy_snapshot.state_root_v2().unwrap().root(),
        snapshot_root.root()
    );
    assert_eq!(
        Simulation::from_snapshot_v2(&legacy_snapshot)
            .unwrap()
            .state_hash(),
        legacy_before
    );

    // Additive long-state extension v12 is active for a live world with VM
    // instructions and captures global/scoped u128 counters honestly.
    let long_state = snapshot
        .scheduler
        .long_state
        .as_ref()
        .expect("long state captured");
    assert_eq!(
        long_state.vm_instructions_u128,
        u128::from(snapshot.scheduler.counters.vm_instructions)
    );
    assert!(!long_state.cell_instructions.is_empty());
    let scoped_sum: u128 = long_state
        .cell_instructions
        .iter()
        .map(|entry| entry.instructions)
        .sum();
    assert!(scoped_sum >= long_state.vm_instructions_u128);
    assert!(
        long_state
            .cell_instructions
            .windows(2)
            .all(|pair| pair[0].cell_id < pair[1].cell_id)
    );

    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), legacy_before);
    assert_eq!(
        restored.state_root_v2(HOST_WORLD_ID).unwrap().root(),
        root_before.root()
    );
    assert_eq!(
        restored.external_matter_input_raw(),
        snapshot
            .scheduler
            .long_state
            .as_ref()
            .unwrap()
            .external_matter_input_raw
    );

    // Deterministic continuation matches both legacy hash and v2 root.
    let mut uninterrupted = sim;
    let mut continued = restored;
    for _ in 0..15 {
        uninterrupted.step().unwrap();
        continued.step().unwrap();
        assert_eq!(continued.state_hash(), uninterrupted.state_hash());
    }
    assert_eq!(
        continued.state_root_v2(HOST_WORLD_ID).unwrap().root(),
        uninterrupted.state_root_v2(HOST_WORLD_ID).unwrap().root()
    );
}

#[test]
fn state_root_v2_explicit_long_state_ledger_and_legacy_fallback() {
    let mut sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    sim.run_ticks(5).unwrap();
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();

    // Mutating the new u128/global/scoped instruction counters is preserved on
    // restore even though the frozen legacy state_hash does not cover them.
    // (The legacy hash does cover the audit ledger's external matter input,
    // so that field must stay consistent with the recorded sim_state_hash.)
    let mut explicit = snapshot.clone();
    let original_external = snapshot
        .scheduler
        .long_state
        .as_ref()
        .unwrap()
        .external_matter_input_raw;
    let long_state = explicit.scheduler.long_state.as_mut().unwrap();
    long_state.vm_instructions_u128 = u128::from(u64::MAX) + 99;
    long_state.cell_instructions[0].instructions = u128::from(u64::MAX) + 7;
    let explicit_root = explicit.state_root_v2().unwrap();
    assert_ne!(
        explicit_root.root(),
        snapshot.state_root_v2().unwrap().root()
    );
    let restored = Simulation::from_snapshot_v2(&explicit).unwrap();
    assert_eq!(restored.external_matter_input_raw(), original_external);
    let recaptured = restored.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    assert_eq!(
        recaptured.state_root_v2().unwrap().root(),
        explicit_root.root()
    );

    // Old v2 snapshots without extension v12 remain readable and restore via
    // the documented replay-derived external matter fallback; their root
    // normalizes the missing scoped counters and uses the legacy u64 counter
    // widened to the global u128 leaf.
    let mut legacy = snapshot.clone();
    legacy.scheduler.long_state = None;
    let legacy_root = legacy.state_root_v2().unwrap();
    let restored_legacy = Simulation::from_snapshot_v2(&legacy).unwrap();
    assert_eq!(
        restored_legacy.external_matter_input_raw(),
        sim.external_matter_input_raw()
    );
    assert_eq!(
        restored_legacy
            .to_snapshot_v2_complete(HOST_WORLD_ID)
            .unwrap()
            .state_root_v2()
            .unwrap()
            .root(),
        legacy_root.root()
    );
}

#[test]
fn state_root_v2_scheduler_capture_is_placement_independent_and_world_id_sensitive() {
    let mut sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    sim.run_ticks(8).unwrap();
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let base_root = snapshot.state_root_v2().unwrap();

    // Runtime chunk_size only changes the legacy v2 section payload/hash.
    let mut other_layout = snapshot.clone();
    other_layout.world_config.geometry.chunk_size += 7;
    assert_eq!(
        other_layout.state_root_v2().unwrap().root(),
        base_root.root()
    );
    assert_ne!(
        other_layout.state_hash().unwrap(),
        snapshot.state_hash().unwrap()
    );

    // World identity is semantic state and changes the root.
    assert_ne!(
        sim.state_root_v2(DIFFERENT_WORLD_ID).unwrap().root(),
        base_root.root()
    );

    // Mutating a runtime scheduler timer/pending field changes root even
    // though the C++-free deterministic layout is otherwise identical.
    let mut timer = snapshot.clone();
    timer.scheduler.headings.push(HeadingV2 {
        cell_id: u64::MAX,
        heading_raw: 1,
    });
    assert_ne!(timer.state_root_v2().unwrap().root(), base_root.root());
}

#[test]
fn instruction_history_survives_death_and_career_eviction() {
    let mut sim = Simulation::from_asm(small_config(), "GENE Live\n    HALT\nEND\n").unwrap();
    sim.set_career_retention(0).unwrap();
    sim.run_ticks(2).unwrap();
    for id in 2..=4 {
        sim.kill_cell(CellId(id), DeathCause::UserCommand)
            .unwrap()
            .unwrap();
    }
    assert_eq!(sim.cells().len(), 1);
    assert_eq!(sim.careers_evicted(), 3);
    let mut snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let root = snapshot.state_root_v2().unwrap().root();
    let sections = snapshot.state_hash().unwrap();
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_root_v2(HOST_WORLD_ID).unwrap().root(), root);

    let long = snapshot.scheduler.long_state.as_mut().unwrap();
    assert_eq!(long.cell_instructions.len(), 4);
    assert_eq!(
        long.cell_instructions
            .iter()
            .map(|r| r.instructions)
            .sum::<u128>(),
        long.vm_instructions_u128
    );
    // Dropping one dead cell's history changes both full hashes. It is
    // invisible to the legacy simulation hash and ordinary world counters.
    let removed = long.cell_instructions.remove(1);
    assert_eq!(removed.cell_id, 2);
    assert!(removed.instructions > 0);
    assert_ne!(snapshot.state_root_v2().unwrap().root(), root);
    assert_ne!(snapshot.state_hash().unwrap(), sections);
    let mut reduced = Simulation::from_snapshot_v2(&snapshot).unwrap();
    sim.run_ticks(8).unwrap();
    reduced.run_ticks(8).unwrap();
    assert_eq!(sim.state_hash(), reduced.state_hash());
    assert_eq!(sim.counters(), reduced.counters());
    assert_ne!(
        sim.state_root_v2(HOST_WORLD_ID).unwrap().root(),
        reduced.state_root_v2(HOST_WORLD_ID).unwrap().root()
    );
}

#[test]
fn direct_restore_rejects_duplicate_or_unsorted_instruction_counters() {
    let mut sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    sim.run_ticks(2).unwrap();
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    for duplicate in [true, false] {
        let mut invalid = snapshot.clone();
        let rows = &mut invalid
            .scheduler
            .long_state
            .as_mut()
            .unwrap()
            .cell_instructions;
        if duplicate {
            rows[1].cell_id = rows[0].cell_id;
            rows[1].instructions = 42;
        } else {
            rows.swap(0, 1);
        }
        let codec_error = invalid.scheduler.encode_payload().unwrap_err();
        assert!(matches!(
            Simulation::from_snapshot_v2(&invalid),
            Err(SimError::Protocol(error)) if error == codec_error
        ));
    }
}

#[test]
#[ignore = "allocates the complete v12 history at its wire limit"]
fn instruction_history_at_limit_then_one_real_vm_tick() {
    let config = SimConfig {
        initial_cells: 1,
        ..small_config()
    };
    let sim =
        Simulation::from_asm(config, "GENE Rest WHEN ENERGY > 5000\n    HALT\nEND\n").unwrap();
    let mut snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    // Synthetic history at the wire limit. Only cell 1 is alive and its
    // first VM turn will create a new entry even with no gene activated.
    let limit = V2_MAX_CELLS as u64;
    snapshot.cells.next_cell_id = limit + 2;
    snapshot.scheduler.long_state = Some(SchedulerLongStateV2 {
        external_matter_input_raw: 0,
        vm_instructions_u128: 0,
        cell_instructions: (2..=limit + 1)
            .map(|cell_id| CellInstructionCounterV2 {
                cell_id,
                instructions: 0,
            })
            .collect(),
    });
    let bytes = snapshot.scheduler.encode_payload().unwrap();
    assert_eq!(
        SchedulerStateV2::decode_payload(&bytes).unwrap(),
        snapshot.scheduler
    );
    drop(bytes);
    let mut sim = Simulation::from_snapshot_v2(&snapshot).unwrap();
    drop(snapshot);
    sim.run_ticks(2).unwrap();
    let over = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let long = over.scheduler.long_state.as_ref().unwrap();
    assert_eq!(long.cell_instructions.len(), V2_MAX_CELLS + 1);
    assert_eq!(
        long.cell_instructions[0],
        CellInstructionCounterV2 {
            cell_id: 1,
            instructions: 0
        }
    );
    let error = ProtocolError::LengthLimitExceeded {
        field: "long_state.cell_instructions",
        actual: limit + 1,
        limit,
    };
    assert_eq!(over.scheduler.encode_payload().unwrap_err(), error);
    let pages = over.encode_sections().unwrap();
    assert_eq!(
        pages
            .iter()
            .filter(|s| s.kind == ObjectKind::SchedulerState
                && s.schema_version == PAGED_SECTION_SCHEMA)
            .count(),
        7
    );
    drop(pages);
    let hash = over.state_hash().unwrap();
    let root = over.state_root_v2().unwrap().root();
    let restored = Simulation::from_snapshot_v2(&over).unwrap();
    let copy = restored.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    assert!(copy == over);
    assert_eq!(copy.state_hash().unwrap(), hash);
    assert_eq!(copy.state_root_v2().unwrap().root(), root);
}
