//! VIT-108 multichannel chemical signaling tests: channel isolation,
//! receptor routing, energy/heat conservation, determinism and v2 snapshot
//! roundtrip with extra signal layers.

#![allow(clippy::field_reassign_with_default)]

use super::*;
use vitagene_chemistry::ChemistryConfig;
use vitagene_core::{CellId, Fx, Vec2};
use vitagene_genevm::VmState;
use vitagene_genome::{Genome, assemble};
use vitagene_signaling::{SignalChannelRate, SignalingConfig};
use vitagene_world::{FieldChannel, WorldConfig};

const EMIT_CH0_ASM: &str =
    "GENE Shout0\n    LOAD R0, #1\n    EMIT 0, R0\n    SILENCE Shout0\nEND\n";
const EMIT_CH1_ASM: &str =
    "GENE Shout1\n    LOAD R0, #1\n    EMIT 1, R0\n    SILENCE Shout1\nEND\n";
const LISTEN_SLOT0_ASM: &str = "GENE Listen0\n    RECEIVE 0 -> R1\n    SILENCE Listen0\nEND\n";
const LISTEN_SLOT1_ASM: &str = "GENE Listen1\n    RECEIVE 1 -> R2\n    SILENCE Listen1\nEND\n";

fn base_config(signaling: SignalingConfig) -> SimConfig {
    let mut config = SimConfig::default();
    config.initial_cells = 0;
    config.world = WorldConfig::new(8, 8, Fx::from_int(4)).with_chunk_size(8);
    config.light_uniform_raw = 0;
    config.nutrients_uniform_raw = 0;
    config.initial_fuel_raw_per_cell = 0;
    config.initial_detritus_raw_per_cell = 0;
    // Keep signal fields stable during these mechanics/routing assertions.
    config.chemistry = ChemistryConfig::default();
    config.signaling = signaling;
    config
}

fn two_channel_signaling() -> SignalingConfig {
    SignalingConfig::new(2)
        .with_emit_route(0, 0)
        .with_emit_route(1, 1)
        .with_receive_slot(0, 1)
        .with_receive_slot(1, 0)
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

fn intern_asm(sim: &mut Simulation, asm: &str) -> vitagene_core::GenomeId {
    let genome: Genome = assemble(asm).expect("asm assembles");
    sim.genomes.intern_genome(&genome).expect("intern")
}

fn replace_genome(sim: &mut Simulation, id: CellId, asm: &str) {
    let genome = intern_asm(sim, asm);
    sim.cells.get_mut(id).unwrap().genome = genome;
    sim.vm_states.insert(id, VmState::new(0));
}

#[test]
fn two_cells_emitting_different_channels_have_no_cross_talk_and_exact_cost() {
    let config = base_config(two_channel_signaling());
    let mut sim = Simulation::from_asm(config.clone(), EMIT_CH0_ASM).unwrap();
    let ch0_genome = sim.genomes().iter().next().unwrap().0;
    let ch1_genome = intern_asm(&mut sim, EMIT_CH1_ASM);
    // Cell centers: (2,2) -> field cell (0,0), (6,2) -> field cell (1,0).
    let cell_a = sim
        .spawn_cell_at(ch0_genome, Vec2::new(Fx::from_int(2), Fx::from_int(2)))
        .unwrap();
    let cell_b = sim
        .spawn_cell_at(ch1_genome, Vec2::new(Fx::from_int(6), Fx::from_int(2)))
        .unwrap();

    // Control run: the same cells and genomes with both EMIT channels unmapped.
    let control_signaling = two_channel_signaling()
        .without_emit_route(0)
        .without_emit_route(1);
    let mut control = Simulation::from_asm(base_config(control_signaling), EMIT_CH0_ASM).unwrap();
    let c_ch0_genome = control.genomes().iter().next().unwrap().0;
    let c_ch1_genome = intern_asm(&mut control, EMIT_CH1_ASM);
    control
        .spawn_cell_at(c_ch0_genome, Vec2::new(Fx::from_int(2), Fx::from_int(2)))
        .unwrap();
    control
        .spawn_cell_at(c_ch1_genome, Vec2::new(Fx::from_int(6), Fx::from_int(2)))
        .unwrap();

    for _ in 0..2 {
        step_checked(&mut sim);
        step_checked(&mut control);
    }

    // Both cells emitted once on their distinct channels, no cross-talk.
    assert_eq!(sim.counters().emits, 2);
    assert_eq!(sim.counters().emit_energy_spent_raw, 2 * (128 + 256));
    assert_eq!(
        sim.world().get_signal_field(0, 0, 0),
        Fx::from_int(1),
        "channel 0 emission must land in signal species 0"
    );
    assert_eq!(
        sim.world().get_signal_field(1, 0, 0),
        Fx::ZERO,
        "channel 0 emission must not write signal species 1"
    );
    assert_eq!(
        sim.world().get_signal_field(1, 1, 0),
        Fx::from_int(1),
        "channel 1 emission must land in signal species 1"
    );
    assert_eq!(
        sim.world().get_signal_field(0, 1, 0),
        Fx::ZERO,
        "channel 1 emission must not write signal species 0"
    );
    // Legacy `FieldChannel::Signal` is species 0.
    assert_eq!(
        sim.world().get_field(FieldChannel::Signal, 0, 0),
        sim.world().get_signal_field(0, 0, 0)
    );
    assert_eq!(sim.world().signal_total_raw(0), 65_536);
    assert_eq!(sim.world().signal_total_raw(1), 65_536);
    assert!(sim.cells().get(cell_a).is_some());
    assert!(sim.cells().get(cell_b).is_some());

    // Unmapped channels reject atomically: no emission, no emit cost.
    assert_eq!(control.counters().emits, 0);
    assert_eq!(control.counters().emit_energy_spent_raw, 0);
    assert!(control.counters().action_rejected >= 2);
    assert_eq!(control.world().get_signal_field(0, 0, 0), Fx::ZERO);
    assert_eq!(control.world().get_signal_field(1, 1, 0), Fx::ZERO);

    // Emitting cells pay exactly the emit cost in heat compared to the
    // otherwise identical rejecting control (same VM/instruction/maintenance).
    assert_eq!(
        sim.heat_raw() - control.heat_raw(),
        sim.counters().emit_energy_spent_raw
    );
    assert!(sim.audit().balanced);
}

#[test]
fn emit_channel_routes_to_matching_receptor_and_receive_slot_mapping() {
    // Emit channel 1 -> species 1; RECEIVE slot 0 -> species 1; slot 1 ->
    // legacy species 0; slot 2 has no receptor.
    let signaling = SignalingConfig::new(2)
        .with_emit_route(1, 1)
        .with_receive_slot(0, 1)
        .with_receive_slot(1, 0)
        .without_receive_slot(2)
        .without_receive_slot(15);
    let config = base_config(signaling);
    let mut sim = Simulation::from_asm(config, EMIT_CH1_ASM).unwrap();
    let genome = sim.genomes().iter().next().unwrap().0;
    let id = sim
        .spawn_cell_at(genome, Vec2::new(Fx::from_int(2), Fx::from_int(2)))
        .unwrap();
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.counters().emits, 1);
    assert_eq!(sim.counters().emit_energy_spent_raw, 384);

    // Put an independent value on legacy species 0 so slots 0 and 1 must
    // report different channels.
    sim.world.set_signal_field(0, 0, 0, Fx::from_int(2));
    let cell = sim.cells().get(id).unwrap().clone();
    let inputs = build_sense_inputs(sim.world(), &cell, sim.tick());
    assert_eq!(inputs.received_signals[0], 65_536);
    assert_eq!(inputs.received_signals[1], 2 * 65_536);
    assert_eq!(inputs.received_signals[2], 0);
    assert_eq!(inputs.received_signals[15], 0);

    // VM RECEIVE slot 0 reads receptor-mapped species 1 through the genome.
    replace_genome(&mut sim, id, LISTEN_SLOT0_ASM);
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.counters().receives, 1);
    assert_eq!(sim.vm_state(id).unwrap().registers[1], 65_536);

    // VM RECEIVE slot 1 reads receptor-mapped species 0.
    replace_genome(&mut sim, id, LISTEN_SLOT1_ASM);
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.counters().receives, 2);
    assert_eq!(sim.vm_state(id).unwrap().registers[2], 2 * 65_536);

    // No cross-talk between species 0 and species 1.
    assert_eq!(sim.world().get_signal_field(1, 0, 0), Fx::from_int(1));
    assert_eq!(sim.world().get_signal_field(0, 0, 0), Fx::from_int(2));
    assert!(sim.audit().balanced);
}

#[test]
fn multichannel_determinism_and_snapshot_v2_roundtrip_restore_config_and_layers() {
    let signaling = SignalingConfig::new(2)
        .with_channel_rate(
            1,
            SignalChannelRate::new(Fx::from_ratio(1, 4), Fx::from_ratio(1, 2)),
        )
        .with_emit_route(0, 0)
        .with_emit_route(1, 1)
        .with_receive_slot(0, 1)
        .with_receive_slot(1, 0);
    let mut config = base_config(signaling);
    config.chemistry = ChemistryConfig::default()
        .with_diffusion_rate(FieldChannel::Signal, Fx::from_ratio(1, 4))
        .with_decay_rate(FieldChannel::Signal, Fx::from_ratio(1, 4));
    let mut sim = Simulation::from_asm(config.clone(), EMIT_CH0_ASM).unwrap();
    let ch1_genome = intern_asm(&mut sim, EMIT_CH1_ASM);
    let ch0_genome = sim.genomes().iter().next().unwrap().0;
    sim.spawn_cell_at(ch0_genome, Vec2::new(Fx::from_int(2), Fx::from_int(2)))
        .unwrap();
    sim.spawn_cell_at(ch1_genome, Vec2::new(Fx::from_int(6), Fx::from_int(2)))
        .unwrap();
    // Pre-populate an extra signal layer away from emitters so chemistry
    // produces diffusion/decay and cumulative extra sinks before snapshotting.
    sim.world.set_signal_field(1, 4, 4, Fx::from_int(8));
    sim.run_ticks(12).unwrap();
    assert!(sim.chemistry().cumulative_signal_sink_raw(1) > 0);
    assert!(sim.world().signal_total_raw(1) > 0);

    let expected_hash = sim.state_hash();
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    let dto_signaling = snapshot
        .world_config
        .signaling
        .as_ref()
        .expect("non-legacy signaling config is persisted");
    assert_eq!(dto_signaling.channel_count, 2);
    assert_eq!(snapshot.fields.channels.len(), 8);
    assert_eq!(snapshot.fields.channels[7].channel_index, 7);
    assert_eq!(snapshot.fields.chemistry_cumulative_sinks_raw.len(), 8);
    assert!(snapshot.fields.chemistry_cumulative_sinks_raw[7] > 0);

    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.config().signaling, config.signaling);
    assert_eq!(restored.state_hash(), expected_hash);
    assert_eq!(
        restored.world().signal_total_raw(1),
        sim.world().signal_total_raw(1)
    );
    assert_eq!(
        restored.world().get_signal_field(1, 4, 4),
        sim.world().get_signal_field(1, 4, 4)
    );
    assert_eq!(
        restored.world().get_signal_field(0, 0, 0),
        sim.world().get_signal_field(0, 0, 0)
    );
    assert_eq!(
        restored.chemistry().cumulative_signal_sink_raw(1),
        sim.chemistry().cumulative_signal_sink_raw(1)
    );

    let mut uninterrupted = sim;
    let mut continued = restored;
    for _ in 0..12 {
        uninterrupted.step().unwrap();
        continued.step().unwrap();
        assert_eq!(continued.state_hash(), uninterrupted.state_hash());
    }
    assert_eq!(continued.state_hash(), uninterrupted.state_hash());
    assert!(uninterrupted.audit().balanced);
    assert!(continued.audit().balanced);

    // Determinism: identical config/seed produce identical hashes.
    let mut config2 = base_config(signaling);
    config2.chemistry = ChemistryConfig::default()
        .with_diffusion_rate(FieldChannel::Signal, Fx::from_ratio(1, 4))
        .with_decay_rate(FieldChannel::Signal, Fx::from_ratio(1, 4));
    let mut twin = Simulation::from_asm(config2, EMIT_CH0_ASM).unwrap();
    let twin_ch1 = intern_asm(&mut twin, EMIT_CH1_ASM);
    let twin_ch0 = twin.genomes().iter().next().unwrap().0;
    twin.spawn_cell_at(twin_ch0, Vec2::new(Fx::from_int(2), Fx::from_int(2)))
        .unwrap();
    twin.spawn_cell_at(twin_ch1, Vec2::new(Fx::from_int(6), Fx::from_int(2)))
        .unwrap();
    twin.world.set_signal_field(1, 4, 4, Fx::from_int(8));
    twin.run_ticks(12).unwrap();
    assert_eq!(twin.state_hash(), expected_hash);
}

#[test]
fn legacy_snapshot_omits_signaling_extension_and_preserves_defaults() {
    let config = base_config(SignalingConfig::default());
    let mut sim = Simulation::from_asm(config, EMIT_CH0_ASM).unwrap();
    let genome = sim.genomes().iter().next().unwrap().0;
    sim.spawn_cell_at(genome, Vec2::new(Fx::from_int(2), Fx::from_int(2)))
        .unwrap();
    step_checked(&mut sim);
    step_checked(&mut sim);
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    assert!(snapshot.world_config.signaling.is_none());
    assert_eq!(snapshot.fields.channels.len(), 7);
    assert_eq!(snapshot.fields.chemistry_cumulative_sinks_raw.len(), 7);
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.config().signaling, SignalingConfig::default());
    assert_eq!(restored.state_hash(), sim.state_hash());
}
