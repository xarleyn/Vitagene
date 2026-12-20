//! VIT-114 bond-mediated neural-like transmission tests: threshold firing,
//! tick-accurate delay rings, excitatory/inhibitory signs, decay/accumulation,
//! bounded plasticity + costs, maintenance/transmission heat accounting,
//! VIT-108 receptor routing, determinism and snapshot-v2 roundtrip/continue.

#![allow(clippy::field_reassign_with_default)]

use super::*;
use vitagene_core::{BondId, CellId, Fx, GenomeId, Vec2};
use vitagene_genevm::VmState;
use vitagene_genome::{Genome, assemble};
use vitagene_signaling::{SignalingConfig, TransmissionConfig};
use vitagene_world::WorldConfig;

const JOIN_ASM: &str = "GENE Join\n    LOAD R0, #0\n    ATTACH R0\n    SILENCE Join\nEND\n";
const PULSE_HALF_ASM: &str =
    "GENE Pulse\n    LOAD R0, 0.5\n    EMIT 0, R0\n    SILENCE Pulse\nEND\n";
const PULSE_ONE_ASM: &str = "GENE Pulse\n    LOAD R0, #1\n    EMIT 0, R0\n    SILENCE Pulse\nEND\n";
const PULSE_QUARTER_REPEAT_ASM: &str = "GENE Pulse\n    LOAD R0, 0.25\n    EMIT 0, R0\nEND\n";
const PULSE_ONE_REPEAT_ASM: &str = "GENE Pulse\n    LOAD R0, #1\n    EMIT 0, R0\nEND\n";
const LISTEN_SLOT2_ASM: &str = "GENE Listen2\n    RECEIVE 2 -> R3\n    SILENCE Listen2\nEND\n";
const EMIT_CH1_ASM: &str =
    "GENE Shout1\n    LOAD R0, #1\n    EMIT 1, R0\n    SILENCE Shout1\nEND\n";

fn base_config(transmission: TransmissionConfig) -> SimConfig {
    let mut config = SimConfig::default();
    config.initial_cells = 0;
    config.world = WorldConfig::new(8, 8, Fx::from_int(4)).with_chunk_size(8);
    config.light_uniform_raw = 0;
    config.nutrients_uniform_raw = 0;
    config.initial_fuel_raw_per_cell = 0;
    config.initial_detritus_raw_per_cell = 0;
    config.signaling = SignalingConfig::default();
    config.transmission = transmission;
    config
}

fn enabled_config() -> TransmissionConfig {
    let mut config = TransmissionConfig::default()
        .with_enabled(true)
        .with_channels(0, 0)
        .with_delay(0, 64)
        .with_weight_range(
            Fx::from_int(1),
            Fx::from_raw(-2 * Fx::ONE_RAW),
            Fx::from_int(2),
        );
    config.decay_rate = Fx::ZERO;
    config.maintenance_cost_per_side_raw = 0;
    config.transmit_cost_raw = 0;
    config.plasticity_rate = Fx::ZERO;
    config.plasticity_cost_raw = 0;
    config
}

fn step_checked(sim: &mut Simulation) {
    sim.step().unwrap();
    let audit = sim.audit();
    assert!(
        audit.balanced,
        "audit unbalanced at tick {}: matter_residual={} energy_residual={} heat={} pool={}",
        sim.tick(),
        audit.matter_residual_raw,
        audit.energy_residual_raw,
        audit.heat_raw,
        audit.energy_pool_raw
    );
}

fn intern_asm(sim: &mut Simulation, asm: &str) -> GenomeId {
    let genome: Genome = assemble(asm).expect("asm assembles");
    sim.genomes.intern_genome(&genome).expect("intern")
}

fn replace_genome(sim: &mut Simulation, id: CellId, asm: &str) {
    let genome = intern_asm(sim, asm);
    sim.cells.get_mut(id).unwrap().genome = genome;
    sim.vm_states.insert(id, VmState::new(0));
}

fn spawn_two(config: SimConfig) -> (Simulation, CellId, CellId) {
    let mut sim = Simulation::from_asm(config, JOIN_ASM).expect("sim builds");
    let genome = sim.genomes().iter().next().expect("founder").0;
    let c1 = sim
        .spawn_cell_at(genome, Vec2::new(Fx::from_int(2), Fx::from_int(2)))
        .expect("spawn c1");
    let c2 = sim
        .spawn_cell_at(
            genome,
            Vec2::new(Fx::from_raw(3 * 65_536 + 32_768), Fx::from_int(2)),
        )
        .expect("spawn c2");
    (sim, c1, c2)
}

fn form_bond_pair(config: SimConfig) -> (Simulation, CellId, CellId) {
    let (mut sim, c1, c2) = spawn_two(config);
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.bonds().len(), 1, "mutual attach forms a bond");
    if sim.config().transmission.enabled {
        assert_eq!(sim.transmission_junction_count(), 1);
    } else {
        assert_eq!(sim.transmission_junction_count(), 0);
    }
    (sim, c1, c2)
}

fn bond_id(sim: &Simulation) -> BondId {
    sim.bonds().iter().next().unwrap().0
}

/// Advances until tick 4 where a replaced one-shot emitter genome executes.
fn run_to_first_action(sim: &mut Simulation) {
    step_checked(sim);
    step_checked(sim);
    assert_eq!(sim.tick(), vitagene_core::Tick(4));
}

#[test]
fn death_clears_the_junction_and_pending_impulse_before_the_next_tick() {
    let mut tx = enabled_config();
    tx.delay_ticks = 3;
    let (mut sim, source, receiver) = form_bond_pair(base_config(tx));
    let bid = bond_id(&sim);
    replace_genome(&mut sim, source, PULSE_HALF_ASM);
    run_to_first_action(&mut sim);
    assert_eq!(
        sim.transmission_junction(bid).unwrap().a_to_b.pending.len(),
        1
    );
    sim.kill_cell(source, vitagene_cell::DeathCause::Environmental)
        .unwrap()
        .unwrap();
    assert!(sim.bonds().is_empty());
    assert_eq!(sim.transmission_junction_count(), 0);
    assert_eq!(sim.cells().get(receiver).unwrap().bond_count(), 0);
    let snapshot = sim.to_snapshot_v2(crate::host::HOST_WORLD_ID).unwrap();
    assert!(
        snapshot
            .scheduler
            .transmission
            .as_ref()
            .is_none_or(|tx| tx.junctions.is_empty())
    );
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    for _ in 0..3 {
        step_checked(&mut sim);
        step_checked(&mut restored);
        assert_eq!(sim.state_hash(), restored.state_hash());
        assert_eq!(sim.counters().transmission_impulses_delivered, 0);
    }
}

#[test]
fn delayed_excitatory_impulse_arrives_on_exact_tick_and_fires_only_at_threshold() {
    // Delay 2: emit at tick 4 -> due tick 6 (tick-accurate).
    let mut tx = enabled_config();
    tx.delay_ticks = 2;
    tx.max_delay_ticks = 8;
    let mut config = base_config(tx);
    config.cell.maintenance_cost_raw = 0;
    let (mut sim, c1, c2) = form_bond_pair(config);
    let bid = bond_id(&sim);
    replace_genome(&mut sim, c1, PULSE_HALF_ASM);

    // tick 3: no VM; tick 4: EMIT enqueues impulse due at tick 6.
    step_checked(&mut sim); // tick 3
    step_checked(&mut sim); // tick 4
    assert_eq!(sim.counters().transmission_emits, 1);
    assert_eq!(sim.counters().transmission_impulses_queued, 1);
    assert_eq!(sim.counters().transmission_impulses_delivered, 0);
    assert_eq!(sim.transmission_potential_raw(c2), 0);
    let junction = sim.transmission_junction(bid).expect("junction exists");
    let pending: Vec<_> = junction.a_to_b.pending.iter().collect();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].due_tick, 6);
    assert_eq!(pending[0].amplitude_raw, Fx::from_ratio(1, 2).raw());
    assert_eq!(sim.tick_capture().transmissions.len(), 1);
    assert_eq!(sim.tick_capture().transmissions[0].due_tick, 6);

    // tick 5: still waiting; potential stays zero.
    step_checked(&mut sim);
    assert_eq!(sim.transmission_potential_raw(c2), 0);
    assert_eq!(sim.counters().transmission_impulses_delivered, 0);

    // tick 6: delivered; 0.5 < threshold 1.0 => subthreshold, no firing.
    step_checked(&mut sim);
    assert_eq!(sim.tick(), vitagene_core::Tick(6));
    assert_eq!(sim.counters().transmission_impulses_delivered, 1);
    assert_eq!(sim.counters().transmission_fires, 0);
    assert_eq!(
        sim.transmission_potential_raw(c2),
        Fx::from_ratio(1, 2).raw()
    );

    // A second subthreshold pulse accumulates to the threshold and fires,
    // retaining the remainder (exact zero here after subtracting threshold).
    replace_genome(&mut sim, c1, PULSE_HALF_ASM);
    // At tick 6 the next VM boundary is tick 8 -> emit due tick 10.
    step_checked(&mut sim); // tick 7
    step_checked(&mut sim); // tick 8 (emit enqueued)
    assert_eq!(
        sim.transmission_potential_raw(c2),
        Fx::from_ratio(1, 2).raw()
    );
    step_checked(&mut sim); // tick 9
    step_checked(&mut sim); // tick 10 (delivery crosses threshold)
    assert_eq!(sim.tick(), vitagene_core::Tick(10));
    assert_eq!(sim.counters().transmission_emits, 2);
    assert_eq!(sim.counters().transmission_impulses_delivered, 2);
    assert_eq!(sim.counters().transmission_fires, 1);
    assert_eq!(sim.transmission_potential_raw(c2), 0);
    assert_eq!(sim.tick_capture().transmission_fires.len(), 1);
    assert!(sim.audit().balanced);
}

#[test]
fn suprathreshold_impulse_fires_and_subthreshold_does_not() {
    // Subthreshold strength 0.5, threshold 1.0.
    let mut config = base_config(enabled_config());
    config.cell.maintenance_cost_raw = 0;
    let (mut sub, c1, c2) = form_bond_pair(config.clone());
    replace_genome(&mut sub, c1, PULSE_HALF_ASM);
    run_to_first_action(&mut sub);
    assert_eq!(sub.counters().transmission_fires, 0);
    assert_eq!(sub.transmission_potential_raw(c2), 32_768);

    // Suprathreshold strength 1.0 fires once and subtracts threshold.
    let (mut sup, c1, c2) = form_bond_pair(config);
    replace_genome(&mut sup, c1, PULSE_ONE_ASM);
    run_to_first_action(&mut sup);
    assert_eq!(sup.counters().transmission_fires, 1);
    assert_eq!(sup.transmission_potential_raw(c2), 0);
    assert_eq!(sup.tick_capture().transmission_fires.len(), 1);
    assert_eq!(sup.tick_capture().transmission_fires[0].cell_id, c2);
    assert!(sup.audit().balanced);
}

#[test]
fn inhibitory_synapse_is_opposite_excitatory_and_receive_reads_potential() {
    let signaling = SignalingConfig::new(2)
        .with_emit_route(1, 1)
        .with_receive_slot(2, 1);
    let mut config = base_config(enabled_config().with_channels(1, 2).with_weight_range(
        Fx::NEG_ONE,
        Fx::from_raw(-2 * Fx::ONE_RAW),
        Fx::from_int(2),
    ));
    config.signaling = signaling;
    config.cell.maintenance_cost_raw = 0;
    let (mut inhibitory, c1, c2) = form_bond_pair(config);
    replace_genome(&mut inhibitory, c1, EMIT_CH1_ASM);
    run_to_first_action(&mut inhibitory);
    assert_eq!(inhibitory.counters().transmission_fires, 0);
    assert_eq!(inhibitory.transmission_potential_raw(c2), -Fx::ONE_RAW);
    // Chemical field on the routed species is untouched: the configured EMIT
    // channel is consumed by bond transmission instead.
    assert_eq!(inhibitory.world().get_signal_field(1, 0, 0), Fx::ZERO);
    // At the next VM tick the receiver's RECEIVE slot 2 reads the routed
    // junction potential (negative inhibitory value).
    replace_genome(&mut inhibitory, c2, LISTEN_SLOT2_ASM);
    step_checked(&mut inhibitory); // tick 5
    step_checked(&mut inhibitory); // tick 6
    assert_eq!(inhibitory.vm_state(c2).unwrap().registers[3], -Fx::ONE_RAW);

    // Same topology with positive/excitatory weight fires and receives zero
    // remainder after subtracting the threshold.
    let mut positive = base_config(enabled_config().with_channels(1, 2).with_weight_range(
        Fx::ONE,
        Fx::from_raw(-2 * Fx::ONE_RAW),
        Fx::from_int(2),
    ));
    positive.signaling = signaling;
    positive.cell.maintenance_cost_raw = 0;
    let (mut excitatory, c1, c2) = form_bond_pair(positive);
    replace_genome(&mut excitatory, c1, EMIT_CH1_ASM);
    run_to_first_action(&mut excitatory);
    assert_eq!(excitatory.counters().transmission_fires, 1);
    assert_eq!(excitatory.transmission_potential_raw(c2), 0);
    assert!(excitatory.audit().balanced && inhibitory.audit().balanced);
}

#[test]
fn potential_decays_per_tick_and_subthreshold_pulses_accumulate() {
    let mut tx = enabled_config();
    tx.decay_rate = Fx::HALF;
    tx.threshold = Fx::from_int(4);
    tx.potential_cap = Fx::from_int(4);
    let mut config = base_config(tx);
    config.cell.maintenance_cost_raw = 0;
    let (mut sim, c1, c2) = form_bond_pair(config);
    replace_genome(&mut sim, c1, PULSE_ONE_ASM);
    run_to_first_action(&mut sim); // tick 4
    // Delivered at tick 4 then one half-life leak: 1.0 -> 0.5.
    assert_eq!(sim.counters().transmission_impulses_delivered, 1);
    assert_eq!(sim.transmission_potential_raw(c2), Fx::HALF.raw());
    step_checked(&mut sim); // tick 5: 0.5 -> 0.25
    assert_eq!(
        sim.transmission_potential_raw(c2),
        Fx::from_ratio(1, 4).raw()
    );
    step_checked(&mut sim); // tick 6: 0.25 -> 0.125 (emitter genome still silenced)
    assert_eq!(
        sim.transmission_potential_raw(c2),
        Fx::from_ratio(1, 8).raw()
    );
    assert!(sim.audit().balanced);
}

#[test]
fn plasticity_strengthens_weakens_clamps_and_charges_energy_to_heat() {
    // Strengthening: every delivery fires, weight rises to max then clamps.
    let mut tx = enabled_config();
    tx.threshold = Fx::ONE;
    tx.potential_cap = Fx::from_int(4);
    tx.plasticity_rate = Fx::from_ratio(1, 4);
    tx.min_weight = Fx::from_ratio(1, 2);
    tx.max_weight = Fx::from_ratio(3, 2);
    tx.plasticity_cost_raw = 10;
    let mut config = base_config(tx);
    config.cell.maintenance_cost_raw = 0;
    let (mut strong, c1, _c2) = form_bond_pair(config);
    let bid = bond_id(&strong);
    replace_genome(&mut strong, c1, PULSE_ONE_REPEAT_ASM);
    // Ticks 3..=6: emissions resolve at VM ticks 4 and 6.
    for _ in 0..4 {
        step_checked(&mut strong);
    }
    let junction = strong.transmission_junction(bid).unwrap();
    assert_eq!(junction.weight_raw, Fx::from_ratio(3, 2).raw());
    assert_eq!(strong.counters().transmission_plasticity_strengthened, 2);
    assert_eq!(strong.counters().transmission_plasticity_updates, 2);
    assert_eq!(
        strong.counters().transmission_plasticity_energy_spent_raw,
        20
    );
    assert_eq!(strong.tick_capture().transmission_plasticity.len(), 1);
    assert!(strong.tick_capture().transmission_plasticity[0].strengthened);
    // Tick 8 delivers another firing at the max clamp: no update and no cost.
    step_checked(&mut strong); // tick 7
    step_checked(&mut strong); // tick 8
    let junction = strong.transmission_junction(bid).unwrap();
    assert_eq!(junction.weight_raw, Fx::from_ratio(3, 2).raw());
    assert_eq!(strong.counters().transmission_plasticity_updates, 2);
    assert_eq!(
        strong.counters().transmission_plasticity_energy_spent_raw,
        20
    );
    assert!(strong.heat_raw() > 0);

    // Weakening: subthreshold deliveries decrease weight to min then clamp.
    let mut tx = enabled_config();
    tx.threshold = Fx::from_int(4);
    tx.potential_cap = Fx::from_int(4);
    tx.plasticity_rate = Fx::from_ratio(1, 4);
    tx.min_weight = Fx::from_ratio(1, 2);
    tx.max_weight = Fx::from_int(2);
    tx.plasticity_cost_raw = 7;
    let mut config = base_config(tx);
    config.cell.maintenance_cost_raw = 0;
    let (mut weak, c1, _c2) = form_bond_pair(config);
    let bid = bond_id(&weak);
    replace_genome(&mut weak, c1, PULSE_QUARTER_REPEAT_ASM);
    // Weight 1.0 -> 0.75 -> 0.5 -> clamp (no further cost).
    for _ in 0..6 {
        step_checked(&mut weak);
    }
    let junction = weak.transmission_junction(bid).unwrap();
    assert_eq!(junction.weight_raw, Fx::from_ratio(1, 2).raw());
    assert_eq!(weak.counters().transmission_plasticity_weakened, 2);
    assert_eq!(weak.counters().transmission_plasticity_updates, 2);
    assert_eq!(weak.counters().transmission_plasticity_energy_spent_raw, 14);
    assert_eq!(weak.counters().transmission_fires, 0);
    assert!(weak.audit().balanced && strong.audit().balanced);
}

#[test]
fn maintenance_and_transmission_costs_are_charged_to_heat_with_closed_audit() {
    let mut tx = enabled_config();
    tx.maintenance_cost_per_side_raw = 7;
    tx.transmit_cost_raw = 13;
    let mut config = base_config(tx);
    config.cell.maintenance_cost_raw = 0;
    let (mut sim, c1, c2) = form_bond_pair(config.clone());
    // Bond formed during tick 2; transmission phase charged both sides once.
    assert_eq!(sim.counters().transmission_maintenance_charged, 2);
    assert_eq!(sim.counters().transmission_maintenance_energy_spent_raw, 14);
    let heat_after_bond = sim.heat_raw();
    let energy_a = i64::from(sim.cells().get(c1).unwrap().energy_raw);
    let energy_b = i64::from(sim.cells().get(c2).unwrap().energy_raw);
    // Tick 3 has no VM phase; the only heat source is junction maintenance.
    step_checked(&mut sim);
    assert_eq!(sim.heat_raw() - heat_after_bond, 14);
    assert_eq!(sim.counters().transmission_maintenance_charged, 4);
    assert_eq!(sim.counters().transmission_maintenance_energy_spent_raw, 28);
    assert_eq!(
        energy_a - i64::from(sim.cells().get(c1).unwrap().energy_raw),
        7
    );
    assert_eq!(
        energy_b - i64::from(sim.cells().get(c2).unwrap().energy_raw),
        7
    );

    // Transmission cost: identical run with transmit_cost 0 vs 13 differs in
    // heat and recorded transmission energy by exactly one emission cost.
    let mut control_tx = sim.config().transmission;
    control_tx.transmit_cost_raw = 0;
    let mut control_config = config.clone();
    control_config.transmission = control_tx;
    let (mut control, cc1, _cc2) = form_bond_pair(control_config);
    let mut actual_config = config.clone();
    actual_config.transmission = sim.config().transmission;
    let (mut actual, ac1, _ac2) = form_bond_pair(actual_config);
    replace_genome(&mut control, cc1, PULSE_ONE_ASM);
    replace_genome(&mut actual, ac1, PULSE_ONE_ASM);
    // Keep bond formatting symmetric: both already at tick 2.
    step_checked(&mut control);
    step_checked(&mut control);
    step_checked(&mut actual);
    step_checked(&mut actual);
    assert_eq!(control.counters().transmission_emits, 1);
    assert_eq!(actual.counters().transmission_emits, 1);
    assert_eq!(actual.counters().transmission_energy_spent_raw, 13);
    assert_eq!(control.counters().transmission_energy_spent_raw, 0);
    assert_eq!(actual.heat_raw() - control.heat_raw(), 13);
    assert!(actual.audit().balanced && control.audit().balanced);
}

#[test]
fn rejected_emission_without_bond_is_atomic_and_costs_nothing() {
    let mut config = base_config({
        let mut tx = enabled_config();
        tx.transmit_cost_raw = 13;
        tx
    });
    config.cell.maintenance_cost_raw = 0;
    let mut sim = Simulation::from_asm(config, PULSE_ONE_ASM).unwrap();
    let genome = sim.genomes().iter().next().unwrap().0;
    let id = sim
        .spawn_cell_at(genome, Vec2::new(Fx::from_int(2), Fx::from_int(2)))
        .unwrap();
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.counters().transmission_emits, 0);
    assert_eq!(sim.counters().transmission_rejections, 1);
    assert_eq!(sim.counters().transmission_energy_spent_raw, 0);
    assert!(sim.audit().balanced);
    let _ = id;
}

#[test]
fn snapshot_v2_roundtrip_preserves_pending_ring_potential_counters_and_continuation() {
    let mut tx = enabled_config();
    tx.delay_ticks = 3;
    tx.max_delay_ticks = 8;
    tx.decay_rate = Fx::from_ratio(1, 8);
    tx.maintenance_cost_per_side_raw = 3;
    tx.transmit_cost_raw = 5;
    tx.plasticity_rate = Fx::from_ratio(1, 16);
    tx.plasticity_cost_raw = 2;
    let mut config = base_config(tx);
    config.cell.maintenance_cost_raw = 32;
    let (mut sim, c1, c2) = form_bond_pair(config);
    replace_genome(&mut sim, c1, PULSE_ONE_REPEAT_ASM);
    // ticks 3,4: emit at tick 4 -> due tick 7 (pending in snapshot).
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.tick(), vitagene_core::Tick(4));
    assert_eq!(
        sim.transmission_junction(bond_id(&sim))
            .unwrap()
            .a_to_b
            .pending
            .len(),
        1
    );
    let expected_hash = sim.state_hash();
    let snapshot = sim.to_snapshot_v2(crate::host::HOST_WORLD_ID).unwrap();
    let dto_tx = snapshot
        .world_config
        .transmission
        .expect("non-default transmission config persisted");
    assert!(dto_tx.enabled);
    assert_eq!(dto_tx.delay_ticks, 3);
    let dto_state = snapshot
        .scheduler
        .transmission
        .as_ref()
        .expect("active transmission state persisted");
    assert_eq!(dto_state.junctions.len(), 1);
    assert_eq!(dto_state.junctions[0].bond_id, bond_id(&sim).raw());
    assert_eq!(dto_state.junctions[0].a_to_b.pending.len(), 1);
    assert_eq!(dto_state.transmission_maintenance_energy_spent_raw, 18);

    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), expected_hash);
    assert_eq!(restored.config().transmission, sim.config().transmission);
    assert_eq!(
        restored.transmission_junction(bond_id(&sim)),
        sim.transmission_junction(bond_id(&sim))
    );
    assert_eq!(
        restored.counters().transmission_emits,
        sim.counters().transmission_emits
    );
    assert_eq!(
        restored.transmission_potential_raw(c2),
        sim.transmission_potential_raw(c2)
    );

    // Continue both worlds: pending delivery, firing/plasticity and counters
    // must remain identical at every tick boundary.
    let mut uninterrupted = sim;
    let mut continued = restored;
    for _ in 0..10 {
        uninterrupted.step().unwrap();
        continued.step().unwrap();
        assert_eq!(continued.state_hash(), uninterrupted.state_hash());
        assert_eq!(
            continued.transmission_potential_raw(c2),
            uninterrupted.transmission_potential_raw(c2)
        );
        assert_eq!(
            continued.counters().transmission_fires,
            uninterrupted.counters().transmission_fires
        );
        assert!(continued.audit().balanced && uninterrupted.audit().balanced);
    }
    assert_eq!(continued.state_hash(), uninterrupted.state_hash());
}

#[test]
fn default_disabled_transmission_keeps_legacy_snapshots_and_zero_state() {
    let mut config = base_config(TransmissionConfig::default());
    config.cell.maintenance_cost_raw = 0;
    let (mut sim, c1, c2) = form_bond_pair(config);
    step_checked(&mut sim);
    assert!(sim.config().transmission.is_default());
    assert_eq!(sim.transmission_junction_count(), 0);
    assert_eq!(sim.counters().transmission_emits, 0);
    assert_eq!(sim.counters().transmission_maintenance_energy_spent_raw, 0);
    assert_eq!(sim.transmission_potential_raw(c1), 0);
    assert_eq!(sim.transmission_potential_raw(c2), 0);
    let snapshot = sim.to_snapshot_v2(crate::host::HOST_WORLD_ID).unwrap();
    assert!(snapshot.world_config.transmission.is_none());
    assert!(snapshot.scheduler.transmission.is_none());
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), sim.state_hash());
    assert!(restored.config().transmission.is_default());
    // Default disabled world still uses the legacy chemical EMIT path.
    let mut chemical = base_config(TransmissionConfig::default());
    chemical.cell.maintenance_cost_raw = 0;
    let (mut chem_sim, chem_c1, _chem_c2) = form_bond_pair(chemical);
    replace_genome(&mut chem_sim, chem_c1, PULSE_ONE_ASM);
    run_to_first_action(&mut chem_sim);
    assert_eq!(chem_sim.counters().emits, 1);
    assert_eq!(chem_sim.counters().transmission_emits, 0);
}
