use super::*;
use crate::{
    config::SimConfig,
    replay::{ReplayEngineError, apply_replay_input},
};
use vitagene_cell::units::{POTENTIAL_X_U_PER_Q, Q_RAW, U_RAW, potential_raw};
use vitagene_protocol::{WorldId, sim_v2::SelectionOriginV1};
use vitagene_world::WorldConfig;

const WORLD: WorldId = WorldId::from_bytes(*b"vitagene-rplaybk");
const TOXIN_ENERGY: i64 = POTENTIAL_X_U_PER_Q * U_RAW;

fn new_sim() -> Simulation {
    let config = SimConfig {
        initial_cells: 1,
        world: WorldConfig::new(17, 17, Fx::ONE).with_chunk_size(16),
        light_uniform_raw: 0,
        nutrients_uniform_raw: 0,
        toxins_uniform_raw: 0,
        ..SimConfig::default()
    };
    Simulation::from_asm(config, "GENE Rest\n    HALT\nEND\n").unwrap()
}

fn toxin(chunk: i32, delta: i64) -> EnvironmentOperationV1 {
    EnvironmentOperationV1::ApplyMatterPulse {
        field_id: 4,
        layer: 0,
        chunk_x: chunk,
        chunk_y: chunk,
        delta_q16_16: delta,
    }
}

fn edit(operations: Vec<EnvironmentOperationV1>, matter: i64, energy: i64) -> InterventionKindV1 {
    InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
        operations,
        declared_external_delta: ExternalConservationDeltaV1::new(matter, energy),
        audit_label: "environment-test".to_owned(),
        selection_origin: SelectionOriginV1::UserDirected,
    })
}

fn record(sim: &Simulation, kind: &InterventionKindV1, matter: i64, energy: i64) -> InputRecord {
    let mut payload = b"VGV2INT1".to_vec();
    payload.extend_from_slice(&matter.to_le_bytes());
    payload.extend_from_slice(&energy.to_le_bytes());
    payload.extend_from_slice(&kind.encode().unwrap());
    InputRecord::new(
        sim.replay_log().next_seq(),
        sim.tick(),
        Phase::COMMIT_BARRIER,
        ExternalInputKind::EnvironmentEdit,
        payload,
    )
}

fn reject(sim: &mut Simulation, kind: &InterventionKindV1) -> InterventionError {
    let hash = sim.state_hash();
    let audit = sim.audit();
    let log = sim.replay_log().snapshot();
    let error = sim.validate_intervention(kind).unwrap_err();
    assert_eq!(sim.apply_intervention(kind).unwrap_err(), error);
    assert_eq!(sim.state_hash(), hash);
    assert_eq!(sim.audit(), audit);
    assert_eq!(sim.replay_log().snapshot(), log);
    error
}

fn apply(sim: &mut Simulation, operations: Vec<EnvironmentOperationV1>, matter: i64, energy: i64) {
    let kind = edit(operations, matter, energy);
    let expected = record(sim, &kind, matter, energy);
    let before = sim.audit();
    sim.validate_intervention(&kind).unwrap();
    let applied = sim.apply_intervention(&kind).unwrap();
    assert_eq!(
        applied.external_delta,
        ExternalConservationDeltaV1::new(matter, energy)
    );
    assert_eq!(sim.replay_log().records().last(), Some(&expected));
    let after = sim.audit();
    assert!(after.balanced);
    assert_eq!(
        after.external_matter_input_raw - before.external_matter_input_raw,
        matter
    );
    assert_eq!(
        after.external_energy_input_raw - before.external_energy_input_raw,
        energy
    );
    assert_eq!(after.potential_raw - before.potential_raw, energy);
}

#[test]
fn closed_gas_intervals_record_external_organic_input_and_replay_it_exactly() {
    let mut cfg = new_sim().config().clone();
    cfg.set_ruleset_profile(crate::Ruleset::EcologyV4);
    cfg.abiotic.oxygen_uniform_raw = Fx::ONE_RAW;
    let mut sim = Simulation::from_asm(cfg, "GENE Rest\n    HALT\nEND\n").unwrap();
    sim.run_ticks(6).unwrap();
    let before = sim.to_snapshot_v2_complete(WORLD).unwrap();
    let [mass, carbon, gases] = sim.gas_inventory().unwrap().closed_sums();
    for field_id in [5, 6] {
        let direct = EnvironmentOperationV1::ApplyMatterPulse {
            field_id,
            layer: 0,
            chunk_x: 1,
            chunk_y: 1,
            delta_q16_16: Q_RAW,
        };
        reject(&mut sim, &edit(vec![direct], Q_RAW, 0));
    }
    apply(&mut sim, vec![toxin(1, Q_RAW)], Q_RAW, TOXIN_ENERGY);
    let expected = [mass + i128::from(Q_RAW), carbon + i128::from(Q_RAW), gases];
    assert_eq!(sim.gas_inventory().unwrap().closed_sums(), expected);
    let mut replayed = Simulation::from_snapshot_v2(&before).unwrap();
    apply_replay_input(&mut replayed, sim.replay_log().records().last().unwrap()).unwrap();
    assert_eq!(replayed.state_hash(), sim.state_hash());
    sim.run_ticks(12).unwrap();
    replayed.run_ticks(12).unwrap();
    assert_eq!(sim.gas_inventory().unwrap().closed_sums(), expected);
    assert!(
        replayed.to_snapshot_v2_complete(WORLD).unwrap()
            == sim.to_snapshot_v2_complete(WORLD).unwrap()
    );
}

#[test]
fn full_chunk_toxin_requires_both_deltas_before_journaling() {
    let mut sim = new_sim();
    let matter = 16 * 16 * Q_RAW;
    let energy = 16 * 16 * TOXIN_ENERGY;
    for (m, e) in [(matter, 0), (matter - 1, energy)] {
        assert!(matches!(
            reject(&mut sim, &edit(vec![toxin(0, Q_RAW)], m, e)),
            InterventionError::InvalidEnvironment(_)
        ));
    }
    apply(&mut sim, vec![toxin(0, Q_RAW)], matter, energy);
    assert_eq!(sim.world().get_field(FieldChannel::Toxins, 15, 15), Fx::ONE);
    assert_eq!(
        sim.world().get_field(FieldChannel::Toxins, 16, 15),
        Fx::ZERO
    );
    apply(&mut sim, vec![toxin(0, -Q_RAW)], -matter, -energy);
    assert_eq!(sim.audit().external_energy_input_raw, 0);
    assert_eq!(sim.audit().external_matter_input_raw, 0);
}

#[test]
fn single_cell_edge_chunk_uses_difference_of_rounded_world_potentials() {
    let mut sim = new_sim();
    // One raw unit of energy per eight raw units of X. The change across
    // 7 <-> 8 cannot be obtained by rounding the pulse in isolation.
    for (pulse, energy, remaining) in [(7, 0, 7), (1, 1, 8), (-1, -1, 7), (-7, 0, 0)] {
        if energy != 0 {
            assert!(matches!(
                reject(&mut sim, &edit(vec![toxin(1, pulse)], pulse, 0)),
                InterventionError::InvalidEnvironment(_)
            ));
        }
        apply(&mut sim, vec![toxin(1, pulse)], pulse, energy);
        assert_eq!(
            sim.world().get_field(FieldChannel::Toxins, 16, 16),
            Fx::from_raw(remaining)
        );
    }
}

#[test]
fn light_has_zero_delta_and_failed_batches_are_atomic() {
    let mut sim = new_sim();
    let light = EnvironmentOperationV1::SetLightChunk {
        field_id: 1,
        layer: 0,
        chunk_x: 1,
        chunk_y: 1,
        target_q16_16: LIGHT_FULL_RAW,
    };
    let overflowing_field = i64::from(i32::MAX) + 1;
    for invalid in [
        edit(vec![light.clone()], 0, 1),
        edit(vec![light.clone(), toxin(1, 1), toxin(1, -2)], -1, 0),
        edit(
            vec![light.clone(), toxin(1, i64::from(i32::MAX)), toxin(1, 1)],
            overflowing_field,
            potential_raw(overflowing_field, POTENTIAL_X_U_PER_Q),
        ),
    ] {
        assert!(matches!(
            reject(&mut sim, &invalid),
            InterventionError::InvalidEnvironment(_)
        ));
    }
    apply(&mut sim, vec![light], 0, 0);
    assert_eq!(
        sim.world().get_field(FieldChannel::Light, 16, 16),
        Fx::from_raw(LIGHT_FULL_RAW)
    );
    let nutrients = EnvironmentOperationV1::ApplyMatterPulse {
        field_id: 2,
        layer: 0,
        chunk_x: 1,
        chunk_y: 1,
        delta_q16_16: Q_RAW,
    };
    // Both pulses land in one cell. Nutrients add matter but no potential.
    apply(
        &mut sim,
        vec![nutrients, toxin(1, 7), toxin(1, 1)],
        Q_RAW + 8,
        1,
    );
}

#[test]
fn both_signed_accumulators_are_checked_before_writes() {
    for (limit, direction) in [(i64::MAX, 1), (i64::MIN, -1)] {
        let mut sim = new_sim();
        if direction < 0 {
            apply(&mut sim, vec![toxin(1, Q_RAW)], Q_RAW, TOXIN_ENERGY);
        }
        let matter = direction * Q_RAW;
        let kind = edit(vec![toxin(1, matter)], matter, direction * TOXIN_ENERGY);
        let old_matter = sim.external_matter_input_raw;
        sim.external_matter_input_raw = limit;
        assert_eq!(
            reject(&mut sim, &kind),
            InterventionError::Overflow("external matter input")
        );
        sim.external_matter_input_raw = old_matter;
        sim.external_energy_input_raw = limit;
        assert_eq!(
            reject(&mut sim, &kind),
            InterventionError::Overflow("external energy input")
        );
    }
}

#[test]
fn legacy_energy_declaration_survives_replay_and_snapshot_without_changing_physics() {
    let mut sim = new_sim();
    let kind = edit(vec![toxin(1, Q_RAW)], Q_RAW, 0);
    let legacy = record(&sim, &kind, Q_RAW, 0);
    assert!(matches!(
        reject(&mut sim, &kind),
        InterventionError::InvalidEnvironment(_)
    ));
    apply_replay_input(&mut sim, &legacy).unwrap();
    assert_eq!(sim.replay_log().records().last(), Some(&legacy));

    let mut control = new_sim();
    apply(&mut control, vec![toxin(1, Q_RAW)], Q_RAW, TOXIN_ENERGY);
    assert_eq!(sim.state_hash(), control.state_hash());
    assert_eq!(sim.audit(), control.audit());
    let snapshots = [
        sim.to_snapshot_v2(WORLD).unwrap(),
        sim.to_snapshot_v2_complete(WORLD).unwrap(),
    ];
    control.run_ticks(12).unwrap();
    for snapshot in snapshots {
        let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
        assert_eq!(restored.state_hash(), sim.state_hash());
        assert_eq!(restored.audit(), sim.audit());
        assert_eq!(restored.replay_log().records().last(), Some(&legacy));
        restored.run_ticks(12).unwrap();
        assert_eq!(restored.state_hash(), control.state_hash());
        assert_eq!(restored.audit(), control.audit());
        assert!(restored.audit().balanced);
    }
}

#[test]
fn legacy_replay_requires_matching_header_and_actual_matter() {
    let mut sim = new_sim();
    let hash = sim.state_hash();
    let log = sim.replay_log().snapshot();
    for (declared, header_energy) in [(Q_RAW, 1), (Q_RAW - 1, 0)] {
        let kind = edit(vec![toxin(1, Q_RAW)], declared, 0);
        let invalid = record(&sim, &kind, declared, header_energy);
        assert!(matches!(
            apply_replay_input(&mut sim, &invalid),
            Err(ReplayEngineError::InvalidPayload { .. })
        ));
        assert_eq!(sim.state_hash(), hash);
        assert_eq!(sim.replay_log().snapshot(), log);
        assert!(sim.audit().balanced);
    }
}
