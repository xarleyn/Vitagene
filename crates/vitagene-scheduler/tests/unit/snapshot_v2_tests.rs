use std::collections::BTreeMap;

use tempfile::TempDir;
use vitagene_cell::LifecycleState;
use vitagene_core::{BondId, Fx, GenomeId, Tick};
use vitagene_genevm::ActionIntent;
use vitagene_protocol::snapshot_v2::{ReplayStateV2, WorldSnapshotV2};
use vitagene_protocol::{CheckpointReason, ManifestV1};
use vitagene_world::FieldChannel;

use crate::actions::ActionEnvelope;
use crate::config::SimConfig;
use crate::host::{G0_PHOTOTROPH_ASM, HOST_BRANCH_ID, HOST_WORLD_ID};
use crate::sim::{PendingHgt, Simulation};
use vitagene_persistence::{CommitRequest, WorldRepository};

fn small_config() -> SimConfig {
    SimConfig {
        initial_cells: 4,
        max_cells: 32,
        seed: 42,
        ..SimConfig::default()
    }
}

fn write_signal_field(sim: &mut Simulation) {
    sim.world
        .set_field(FieldChannel::Signal, 0, 0, Fx::from_int(10));
}

#[test]
fn snapshot_v2_roundtrip_preserves_full_state_hash_and_continuation() {
    let mut sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    write_signal_field(&mut sim);
    sim.run_ticks(20).unwrap();
    // Advance both authoritative RNG streams to non-initial states.
    let _ = sim.stream_simulation.next_u32();
    let _ = sim.rng_mutation.next_u32();

    // Exercise pending queues, reservations/timers, headings, attach/HGT
    // staging and bond slots in the captured state.
    let first_cell = sim.cells().iter().next().expect("founder exists").id;
    let second_cell = sim
        .cells()
        .iter()
        .nth(1)
        .map(|cell| cell.id)
        .unwrap_or(first_cell);
    if let Some(cell) = sim.cells.get_mut(first_cell) {
        cell.lifecycle = LifecycleState::ReadyToDivide {
            started_tick: Tick(1),
            ready_tick: Tick(5),
            expires_tick: Tick(700),
            genome_len_instructions: 4,
            duration_ticks: 2,
            reserved_b_raw: 5_242_880,
            reserved_m_raw: 262_144,
        };
        cell.bond_slots[0] = Some(BondId(7));
    }
    let current_tick = sim.tick().get();
    sim.pending_metabolic.insert(
        first_cell,
        vec![ActionEnvelope::new(
            sim.tick(),
            first_cell,
            0,
            ActionIntent::Absorb {
                channel: 0,
                amount: 65_536,
            },
        )],
    );
    sim.divide_requests.insert(second_cell);
    sim.headings.insert(first_cell, 12_345);
    sim.pending_attach.insert(
        first_cell,
        vitagene_morphogenesis::AttachRequest::new(first_cell, second_cell, sim.tick()),
    );
    sim.pending_hgt.insert(
        first_cell,
        PendingHgt {
            donor_genome: GenomeId(1),
            donor_cell: second_cell,
            tick: sim.tick(),
        },
    );
    assert!(
        sim.chemistry()
            .cumulative_sinks_raw()
            .iter()
            .any(|sink| *sink != 0),
        "signal decay should have produced a non-zero chemistry sink"
    );

    let expected_hash = sim.state_hash();
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    let snapshot_again = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    assert_eq!(snapshot, snapshot_again);
    assert_eq!(
        snapshot.encode_sections().unwrap(),
        snapshot_again.encode_sections().unwrap()
    );
    assert_eq!(snapshot.scheduler.tick, current_tick);
    assert_eq!(snapshot.scheduler.sim_state_hash.as_bytes(), &expected_hash);
    assert!(
        snapshot
            .fields
            .chemistry_cumulative_sinks_raw
            .iter()
            .any(|v| *v != 0)
    );

    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), expected_hash);
    assert_eq!(restored.tick(), sim.tick());
    assert_eq!(restored.cells().len(), sim.cells().len());
    assert_eq!(restored.bonds().len(), sim.bonds().len());
    assert_eq!(
        restored.pending_metabolic_count(),
        sim.pending_metabolic_count()
    );
    assert_eq!(
        restored.chemistry().cumulative_sinks_raw(),
        sim.chemistry().cumulative_sinks_raw()
    );
    assert_eq!(
        restored.replay_log().snapshot(),
        sim.replay_log().snapshot()
    );
    assert_eq!(
        restored.cells().get(first_cell).unwrap().lifecycle,
        sim.cells().get(first_cell).unwrap().lifecycle
    );
    assert_eq!(
        restored.cells().get(first_cell).unwrap().bond_slots,
        sim.cells().get(first_cell).unwrap().bond_slots
    );
    assert_eq!(restored.cell_heading_raw(first_cell), Some(12_345));
    assert_eq!(restored.pending_hgt_genome(first_cell), Some(GenomeId(1)));
    assert_eq!(restored.audit(), sim.audit());

    // Continuing from the restored state matches the uninterrupted run.
    let mut uninterrupted = sim;
    let mut continued = restored;
    for _ in 0..15 {
        uninterrupted.step().unwrap();
        continued.step().unwrap();
        assert_eq!(continued.state_hash(), uninterrupted.state_hash());
    }
    assert_eq!(continued.state_hash(), uninterrupted.state_hash());
}

#[test]
fn snapshot_v2_manifest_payload_and_repository_roundtrip() {
    let mut sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    write_signal_field(&mut sim);
    sim.run_ticks(12).unwrap();
    let expected_hash = sim.state_hash();
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    let sections = snapshot.encode_sections().unwrap();
    let manifest = snapshot
        .build_manifest(
            &sections,
            vitagene_protocol::fixture_manifest_params_v2(HOST_BRANCH_ID, None),
        )
        .unwrap();
    assert_eq!(manifest.snapshot_schema_version, 2);
    assert_eq!(manifest.tick, 12);
    let bytes = manifest.encode_payload().unwrap();
    let decoded = ManifestV1::decode_payload(&bytes).unwrap();
    assert_eq!(decoded, manifest);
    decoded.verify_state_hash().unwrap();
    let payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|section| {
            (
                (section.kind.as_u16(), section.logical_key.clone()),
                section.canonical_payload.clone(),
            )
        })
        .collect();
    let from_sections = WorldSnapshotV2::from_manifest_sections(&decoded, &payloads).unwrap();
    assert_eq!(from_sections, snapshot);

    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let checkpoint_id = repo
        .commit_snapshot_v2(
            &snapshot,
            CommitRequest::manual(HOST_BRANCH_ID, None, "vitagene-test").with_reasons(vec![
                CheckpointReason::Manual,
                CheckpointReason::UserIntervention,
            ]),
        )
        .unwrap();
    let loaded = repo.load_checkpoint_v2(checkpoint_id).unwrap();
    let restored = Simulation::from_snapshot_v2(&loaded).unwrap();
    assert_eq!(restored.state_hash(), expected_hash);
    assert_eq!(
        repo.load_manifest(checkpoint_id).unwrap().state_hash,
        snapshot.state_hash().unwrap()
    );
    assert!(repo.verify(true).unwrap().is_ok());
}

#[test]
fn snapshot_v2_restore_rejects_hash_mismatch_and_bad_payloads() {
    let mut sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    sim.run_ticks(3).unwrap();
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();

    let mut tampered = snapshot.clone();
    tampered.scheduler.sim_state_hash = vitagene_protocol::Digest::from_bytes([0xee; 32]);
    let err = Simulation::from_snapshot_v2(&tampered).unwrap_err();
    assert!(matches!(err, crate::error::SimError::Snapshot(_)), "{err}");

    let mut bad_rng = snapshot.clone();
    bad_rng.rng.streams.retain(|stream| stream.stream_id != 0);
    assert!(Simulation::from_snapshot_v2(&bad_rng).is_err());

    let mut bad_fields = snapshot.clone();
    bad_fields.fields.width = 999;
    assert!(Simulation::from_snapshot_v2(&bad_fields).is_err());

    // Protocol-level encode validation also rejects non-canonical ordering.
    let mut bad_cells = snapshot.cells.clone();
    if bad_cells.cells.len() >= 2 {
        bad_cells.cells.reverse();
        assert!(bad_cells.encode_payload().is_err());
    }

    // Replay snapshot fixture checks the unused import path stays exercised.
    let replay = ReplayStateV2::decode_payload(&snapshot.replay.encode_payload().unwrap()).unwrap();
    assert_eq!(replay, snapshot.replay);
    assert_eq!(
        snapshot.lineage.next_event_id,
        sim.lineage().next_event_id().raw()
    );
    assert_eq!(
        snapshot.organisms.next_organism_id,
        sim.components().next_organism_id_raw()
    );
    assert_eq!(
        snapshot.cells.next_cell_id,
        sim.cells().snapshot().next_cell_id
    );
}
