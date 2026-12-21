use super::*;
use crate::{HOST_WORLD_ID, Ruleset};
use vitagene_cell::units::u_raw;
use vitagene_metabolism::REACTION_DETOXIFICATION;
use vitagene_world::WorldConfig;

const BLOOM: &str = include_str!("../../../../../assets/genomes/defense/toxin_bloom.asm");

const ID: CellId = CellId(1);
const FILTER: &str = "GENE Filter\n LOAD R0, #1\n ABSORB 5, R0\n CONVERT R0, 5, 0\nEND\n";

fn launch(rules: Ruleset, program: &str, toxin: bool, oxygen: bool) -> Simulation {
    let mut cfg = SimConfig {
        initial_cells: 1,
        world: WorldConfig::new(96, 96, Fx::from_int(8)).with_chunk_size(16),
        toxins_uniform_raw: if toxin { 2 * Fx::ONE_RAW } else { 0 },
        light_cycle: Some(crate::config::LightCycle {
            period_ticks: 300,
            on_ticks: 0,
            on_level_raw: Fx::ONE_RAW,
            off_level_raw: 0,
        }),
        ..Default::default()
    };
    cfg.set_ruleset_profile(rules);
    if oxygen {
        cfg.abiotic.oxygen_uniform_raw = 4 * Fx::ONE_RAW;
    }
    Simulation::new_with_founders_at(
        cfg,
        &[assemble(program).unwrap()],
        Some(&[Vec2::from_ints(4, 4)]),
    )
    .unwrap()
}

#[test]
fn oxidation_spends_real_substrate_and_oxygen_and_redirects_heat() {
    let mut old = launch(Ruleset::EcologyV8, FILTER, true, true);
    let mut new = launch(Ruleset::EcologyV12, FILTER, true, true);
    let mut anoxic = launch(Ruleset::EcologyV12, FILTER, true, false);
    let before = new.gas_inventory().unwrap();
    for sim in [&mut old, &mut new, &mut anoxic] {
        sim.run_ticks(6).unwrap();
        assert!(sim.audit().balanced);
    }
    let after = new.gas_inventory().unwrap();
    assert_eq!(before.oxygen_raw - after.oxygen_raw, Q_RAW);
    assert_eq!(after.carbon_dioxide_raw - before.carbon_dioxide_raw, Q_RAW);
    assert_eq!(before.closed_sums(), after.closed_sums());
    assert_eq!(new.cells.get(ID).unwrap().n_raw, Fx::ONE_RAW);
    assert_eq!(new.cells.get(ID).unwrap().x_raw, 0);
    assert_eq!(anoxic.cells.get(ID).unwrap().x_raw, Fx::ONE_RAW);
    assert_eq!(anoxic.cells.get(ID).unwrap().n_raw, 0);
    assert_eq!(
        new.cells.get(ID).unwrap().energy_raw - old.cells.get(ID).unwrap().energy_raw,
        u_raw(32)
    );
    assert_eq!(old.heat_raw() - new.heat_raw(), i64::from(u_raw(32)));
}

#[test]
fn own_shield_is_read_only_while_active() {
    let program = "GENE Check\n LOAD R0, #1\n LOAD R1, #0\n RECEIVE 15 -> R2\n CMP R2, R1\n JNE Hold\n REINFORCE R0\nHold:\n HALT\nEND\n";
    let mut sim = launch(Ruleset::EcologyV12, program, false, true);
    let read = |s: &Simulation| {
        s.sense_inputs(ID).unwrap().received_signals[usize::from(crate::config::SHIELD_RECEPTOR)]
    };
    assert_eq!(read(&sim), 0);
    sim.run_ticks(2).unwrap();
    assert_eq!(read(&sim), Fx::ONE_RAW);
    let expiry = sim.reinforcement_of(ID).unwrap().1;
    sim.run_ticks(20).unwrap();
    assert_eq!(sim.reinforcement_of(ID).unwrap().1, expiry);
    sim.reinforcements.get_mut(&ID).unwrap().expires_tick = sim.tick();
    assert_eq!(read(&sim), 0);
    sim.run_ticks(2).unwrap();
    assert!(sim.reinforcement_of(ID).unwrap().1 > expiry);
    assert!(sim.audit().balanced);
}

#[test]
fn clean_water_sleep_survives_save_and_a_toxin_pulse_wakes_the_genome() {
    use vitagene_protocol::sim_v2::{
        EditEnvironmentProposalV1, EnvironmentOperationV1, ExternalConservationDeltaV1,
        InterventionKindV1, SelectionOriginV1,
    };
    let mut sim = launch(Ruleset::EcologyV12, BLOOM, false, true);
    sim.run_ticks(6).unwrap();
    assert!(sim.is_dormant(ID));
    let before = sim.counters.maintenance_paid_raw;
    sim.run_ticks(8).unwrap();
    assert_eq!(
        sim.counters.maintenance_paid_raw - before,
        i64::from(u_raw(1))
    );
    let mut restored =
        Simulation::from_snapshot_v2(&sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap()).unwrap();
    let chunk = 16 * 16;
    let pulse = InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
        operations: vec![EnvironmentOperationV1::ApplyMatterPulse {
            field_id: 4,
            layer: 0,
            chunk_x: 0,
            chunk_y: 0,
            delta_q16_16: 2 * Q_RAW,
        }],
        declared_external_delta: ExternalConservationDeltaV1::new(
            chunk * 2 * Q_RAW,
            chunk * 2 * i64::from(u_raw(32)),
        ),
        audit_label: "wake".into(),
        selection_origin: SelectionOriginV1::ScenarioDirected,
    });
    for s in [&mut sim, &mut restored] {
        assert!(s.is_dormant(ID));
        s.apply_intervention(&pulse).unwrap();
        s.run_ticks(10).unwrap();
        assert!(!s.is_dormant(ID));
        assert!(s.cells.get(ID).unwrap().n_raw > 0);
        assert!(s.audit().balanced);
    }
    assert_eq!(sim.state_hash(), restored.state_hash());
}

#[test]
fn sleeping_actions_are_rejected_in_all_vm_paths() {
    let program =
        "GENE Cheat\n LOAD R0, #1\n STORE R0, [R1 + 15]\n REINFORCE R0\n ABSORB 5, R0\nEND\n";
    for (workers, trace) in [(1, false), (2, false), (1, true)] {
        let mut sim = launch(Ruleset::EcologyV12, program, true, true);
        sim.set_workers(workers).unwrap();
        if trace {
            sim.set_capture_plan(TickCapturePlan {
                instruction_cells: BTreeSet::from([ID]),
            });
        }
        sim.run_ticks(12).unwrap();
        assert!(sim.is_dormant(ID));
        assert!(sim.reinforcement_of(ID).is_none());
        assert_eq!(sim.cells.get(ID).unwrap().x_raw, 0);
        assert!(sim.counters.action_envelopes > 0);
        assert_eq!(sim.counters.action_rejected, sim.counters.action_envelopes);
        assert!(sim.audit().balanced);
        assert_eq!(
            sim.state_hash_hex(),
            "447f07418607f4c82e431cc5c8f7a643ffd33e936a7004d2ddc7f008af3779e3"
        );
    }
}

#[path = "toxin_trial.rs"]
mod trial;
