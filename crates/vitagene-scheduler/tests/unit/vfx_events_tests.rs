//! VIT-162 host VFX event emission tests: committed `TickCapture` ->
//! `SimEventV1`/`SimEventBatchV1` conversion, deterministic ordering,
//! `CellBorn`/`CellDied` fields, version gating, explicit loss counters and
//! isolation from `state_hash`/RNG/audit/frames.

#![allow(clippy::field_reassign_with_default)]

use super::*;
use vitagene_cell::LifecycleState;
use vitagene_cell::units::u_raw;
use vitagene_core::{CellId, Fx, GenomeId, Tick, Vec2};
use vitagene_genevm::VmState;
use vitagene_genome::{PhenotypeV1, assemble};
use vitagene_metabolism::ResourceKind;
use vitagene_protocol::sim::{
    AttackKindV1, CellAttackEventV1, CellBornEventV1, CellDamageEventV1, CellTransferEventV1,
    DamageKindV1, EventType, FrameKindV1, SignalEmitEventV1, SimCommandV1, SimEventBatchV1,
    SimEventPayloadV1, SimEventV1, SimReplyBodyV1, SimReplyResultV1, SimReplyV1, SimRequestV1,
    SimStatus, StepCommandV1, StepResultV1, SubscribeFramesCommandV1, TransmissionFireEventV1,
    TransmissionImpulseEventV1, TransmissionPlasticityEventV1,
};
use vitagene_signaling::TransmissionConfig;
use vitagene_world::WorldConfig;

const SESSION: u128 = 0x1620_0561;
const PASSIVE_ASM: &str = "GENE Rest\n    HALT\nEND\n";
const JOIN_ASM: &str = "GENE Join\n    LOAD R0, #0\n    ATTACH R0\n    SILENCE Join\nEND\n";
const STRIKE_ASM: &str = "GENE Break\n    LOAD R0, #0\n    PUNCTURE R0\nEND\n";
const BITE_ASM: &str = "GENE Feed\n    LOAD R1, #1\n    DIGEST R0, R1\nEND\n";
const SHOUT_ASM: &str = "GENE Shout\n    LOAD R0, #1\n    EMIT 0, R0\n    SILENCE Shout\nEND\n";
const PULSE_ONE_ASM: &str = "GENE Pulse\n    LOAD R0, #1\n    EMIT 0, R0\n    SILENCE Pulse\nEND\n";

struct HostHarness {
    host: SimHost,
    revision: u64,
    next_id: u128,
}

impl HostHarness {
    fn spawn(sim: Simulation) -> Self {
        Self {
            host: SimHost::spawn(sim).expect("host spawns"),
            revision: 0,
            next_id: 1,
        }
    }

    fn next_id(&mut self) -> u128 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    fn command(&mut self, command: SimCommandV1) -> SimReplyV1 {
        let id = self.next_id();
        let request = SimRequestV1::command(
            id,
            SESSION,
            self.host.world_id(),
            self.host.branch_id(),
            self.host.world_epoch(),
            self.revision,
            command,
        );
        let reply = self.host.request(request).expect("host reply");
        self.revision = reply.revision;
        reply
    }

    fn step(&mut self, count: u32) -> StepResultV1 {
        let reply = self.command(SimCommandV1::Step(StepCommandV1 { count }));
        assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
        let SimReplyBodyV1::Result(SimReplyResultV1::Step(result)) = reply.body else {
            panic!("expected Step result, got {:?}", reply.body);
        };
        result
    }

    fn drain(&self) -> Vec<SimEventV1> {
        self.host.drain_events()
    }
}

fn base_config() -> SimConfig {
    let mut config = SimConfig::default();
    config.initial_cells = 0;
    config.world = WorldConfig::new(8, 8, Fx::from_int(4)).with_chunk_size(8);
    config.light_uniform_raw = 0;
    config.nutrients_uniform_raw = 0;
    config.initial_fuel_raw_per_cell = 0;
    config.initial_detritus_raw_per_cell = 0;
    config
}

fn rich_config() -> SimConfig {
    let mut config = base_config();
    config.cell.initial_energy_raw = u_raw(4000);
    config.cell.maintenance_cost_raw = 0;
    config.vm.gene_activation_base_cost = 0;
    config.vm.fault_cost = 0;
    config.vm.costs = [0; 64];
    config
}

fn step_checked(sim: &mut Simulation) {
    sim.step().unwrap();
    let audit = sim.audit();
    assert!(audit.balanced, "audit unbalanced: {audit:?}");
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
}

fn intern_asm(sim: &mut Simulation, asm: &str) -> GenomeId {
    let genome = assemble(asm).expect("asm assembles");
    sim.genomes.intern_genome(&genome).expect("intern")
}

fn replace_genome(sim: &mut Simulation, id: CellId, asm: &str) {
    let genome = intern_asm(sim, asm);
    sim.cells.get_mut(id).unwrap().genome = genome;
    sim.vm_states.insert(id, VmState::new(0));
}

fn spawn_one(config: SimConfig, asm: &str, pos: Vec2) -> (Simulation, CellId) {
    let mut sim = Simulation::from_asm(config, asm).expect("sim builds");
    let genome = sim.genomes().iter().next().expect("founder").0;
    let id = sim.spawn_cell_at(genome, pos).expect("spawn");
    (sim, id)
}

fn spawn_two(
    config: SimConfig,
    asm1: &str,
    asm2: &str,
    p1: Vec2,
    p2: Vec2,
) -> (Simulation, CellId, CellId) {
    let mut sim = Simulation::from_asm(config, asm1).expect("sim builds");
    let g1 = sim.genomes().iter().next().expect("founder").0;
    let id1 = sim.spawn_cell_at(g1, p1).expect("spawn c1");
    let g2 = intern_asm(&mut sim, asm2);
    let id2 = sim.spawn_cell_at(g2, p2).expect("spawn c2");
    (sim, id1, id2)
}

fn spawn_two_same(
    config: SimConfig,
    asm: &str,
    p1: Vec2,
    p2: Vec2,
) -> (Simulation, CellId, CellId) {
    let mut sim = Simulation::from_asm(config, asm).expect("sim builds");
    let genome = sim.genomes().iter().next().expect("founder").0;
    let c1 = sim.spawn_cell_at(genome, p1).expect("spawn c1");
    let c2 = sim.spawn_cell_at(genome, p2).expect("spawn c2");
    (sim, c1, c2)
}

fn form_bond_pair(config: SimConfig) -> (Simulation, CellId, CellId) {
    let (mut sim, c1, c2) = spawn_two_same(
        config,
        JOIN_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        Vec2::new(Fx::from_raw(3 * 65_536 + 32_768), Fx::from_int(2)),
    );
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.bonds().len(), 1, "mutual attach forms a bond");
    (sim, c1, c2)
}

fn grant_cell_pool(sim: &mut Simulation, id: CellId, resource: ResourceKind, amount_raw: i32) {
    let cell = sim.cells.get_mut(id).expect("cell exists");
    match resource {
        ResourceKind::Nutrients => cell.n_raw += amount_raw,
        ResourceKind::Fuel => cell.f_raw += amount_raw,
        ResourceKind::Biomass => cell.b_raw += amount_raw,
        ResourceKind::Membrane => cell.m_raw += amount_raw,
        ResourceKind::Detritus => cell.d_raw += amount_raw,
        ResourceKind::Toxin => cell.x_raw += amount_raw,
    }
    let raw = i64::from(amount_raw);
    let potential_before = crate::sim::potential_from_weighted_matter(sim.weighted_matter_sum);
    sim.weighted_matter_sum += i128::from(raw) * i128::from(resource.potential_u_per_q());
    let potential_after = crate::sim::potential_from_weighted_matter(sim.weighted_matter_sum);
    sim.initial_matter_raw += raw;
    sim.initial_energy_pool_raw += potential_after - potential_before;
}

fn transfer_asm(channel: u8) -> String {
    format!(
        "GENE Give\n    LOAD R0, #1\n    LOAD R1, #0\n    TRANSFER R0, R1, {channel}\n    SILENCE Give\nEND\n"
    )
}

fn enabled_transmission() -> TransmissionConfig {
    let mut config = TransmissionConfig::default()
        .with_enabled(true)
        .with_channels(0, 0)
        .with_delay(0, 64)
        .with_weight_range(Fx::from_int(1), Fx::from_int(-2), Fx::from_int(2));
    config.decay_rate = Fx::ZERO;
    config.maintenance_cost_per_side_raw = 0;
    config.transmit_cost_raw = 0;
    config.plasticity_rate = Fx::ZERO;
    config.plasticity_cost_raw = 0;
    config
}

fn hex_bytes(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn asm_with_phenotype(phenotype: PhenotypeV1) -> String {
    let cassette = phenotype.encode_cassette();
    format!(
        "NONCODING {}\nGENE Idle\n    HALT\nEND\n",
        hex_bytes(&cassette)
    )
}

fn assert_sequences_and_batch_roundtrip(events: &[SimEventV1]) {
    assert!(!events.is_empty());
    assert!(
        events
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence),
        "event sequence must be strictly increasing"
    );
    let batch = SimEventBatchV1 {
        events: events.to_vec(),
    };
    batch.validate().expect("canonical event order");
    let bytes = batch.encode().expect("encode event batch");
    assert_eq!(SimEventBatchV1::decode(&bytes).unwrap(), batch);
}

#[test]
fn host_emits_attack_and_death_from_committed_capture() {
    let p1 = Vec2::new(Fx::from_int(2), Fx::from_int(2));
    let p2 = Vec2::new(Fx::from_int(3), Fx::from_int(2));
    let (sim, attacker, target) = spawn_two(base_config(), STRIKE_ASM, PASSIVE_ASM, p1, p2);
    let mut harness = HostHarness::spawn(sim);
    let mut events = Vec::new();
    for _ in 0..4 {
        harness.step(1);
        events.extend(harness.drain());
    }
    assert_sequences_and_batch_roundtrip(&events);

    let attacks: Vec<(u64, CellAttackEventV1)> = events
        .iter()
        .filter_map(|event| match &event.payload {
            SimEventPayloadV1::CellAttack(attack) => Some((event.tick, *attack)),
            _ => None,
        })
        .collect();
    assert!(!attacks.is_empty(), "PUNCTURE must emit CellAttack");
    for (_, attack) in &attacks {
        assert_eq!(attack.source_cell, attacker.raw());
        assert_eq!(attack.target_cell, target.raw());
        assert_eq!(attack.attack_kind, AttackKindV1::Puncture);
        assert_eq!(attack.damage_applied_raw, Fx::HALF.raw());
        assert_eq!(attack.damage_mitigated_raw, 0);
        assert_eq!(attack.energy_received_raw, 0);
        assert_eq!(attack.biomass_raw, 0);
        assert_eq!(attack.membrane_raw, 0);
    }
    let (death_attack_tick, killing_attack) = attacks
        .iter()
        .find(|(_, attack)| attack.ruptured)
        .copied()
        .expect("lethal puncture carries ruptured=true");
    assert!(
        !attacks
            .iter()
            .any(|(_, attack)| attack.ruptured && attack.attack_kind == AttackKindV1::Digest)
    );

    let death_event = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::CellDied(death) if death.cell_id == target.raw() => {
                Some((event.tick, *death))
            }
            _ => None,
        })
        .expect("killing attack emits CellDied");
    assert_eq!(death_event.0, death_attack_tick);
    assert_eq!(death_event.1.cause_code, 2, "MembraneRuptured");
    assert_eq!(death_event.1.age_ticks, death_event.0);
    assert!(death_event.1.returned_matter_raw > 0);
    assert_eq!(killing_attack.target_cell, target.raw());

    // New payloads encode with schema version 3; CellDied stays schema 1.
    let attack_event = events
        .iter()
        .find(|event| matches!(event.payload, SimEventPayloadV1::CellAttack(_)))
        .unwrap();
    assert_eq!(attack_event.event_type(), EventType::CellAttack);
    let attack_bytes = SimEventBatchV1 {
        events: vec![attack_event.clone()],
    }
    .encode()
    .unwrap();
    assert_eq!(&attack_bytes[4..6], &0x200Cu16.to_le_bytes());
    assert_eq!(&attack_bytes[6..8], &3u16.to_le_bytes());
    let death_event = events
        .iter()
        .find(|event| matches!(event.payload, SimEventPayloadV1::CellDied(_)))
        .unwrap();
    let death_bytes = SimEventBatchV1 {
        events: vec![death_event.clone()],
    }
    .encode()
    .unwrap();
    assert_eq!(&death_bytes[4..6], &0x2002u16.to_le_bytes());
    assert_eq!(&death_bytes[6..8], &1u16.to_le_bytes());
}

#[test]
fn host_emits_cell_damage_kind_mapping_for_non_contact_sources() {
    // Toxin.
    let mut toxin_config = base_config();
    toxin_config.toxins_uniform_raw = 65_536;
    toxin_config.combat.toxin_damage_per_q_tick_raw = 8_192;
    let pos = Vec2::new(Fx::from_int(2), Fx::from_int(2));
    let (sim, toxin_cell) = spawn_one(toxin_config, PASSIVE_ASM, pos);
    let mut toxin_host = HostHarness::spawn(sim);
    toxin_host.step(1);
    let toxin_events = toxin_host.drain();
    assert_sequences_and_batch_roundtrip(&toxin_events);
    let toxin_damage = toxin_events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::CellDamage(damage) if damage.damage_kind == DamageKindV1::Toxin => {
                Some(*damage)
            }
            _ => None,
        })
        .expect("toxin field damage emits CellDamage(Toxin)");
    assert_eq!(toxin_damage.target_cell, toxin_cell.raw());
    assert_eq!(
        toxin_damage,
        CellDamageEventV1 {
            target_cell: toxin_cell.raw(),
            damage_kind: DamageKindV1::Toxin,
            requested_raw: 8_192,
            envelope_mitigated_raw: 0,
            pigment_mitigated_raw: 0,
            reinforcement_mitigated_raw: 0,
            applied_raw: 8_192,
        }
    );

    // Thermal.
    let mut thermal_config = base_config();
    thermal_config.temperature_uniform_raw = 65_536;
    let expected_thermal = thermal_config
        .abiotic
        .temperature
        .thermal_damage_raw_per_tick(65_536);
    let (sim, thermal_cell) = spawn_one(thermal_config, PASSIVE_ASM, pos);
    let mut thermal_host = HostHarness::spawn(sim);
    thermal_host.step(1);
    let thermal_events = thermal_host.drain();
    let thermal_damage = thermal_events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::CellDamage(damage)
                if damage.damage_kind == DamageKindV1::Thermal =>
            {
                Some(*damage)
            }
            _ => None,
        })
        .expect("thermal damage emits CellDamage(Thermal)");
    assert_eq!(thermal_damage.target_cell, thermal_cell.raw());
    assert_eq!(thermal_damage.requested_raw, expected_thermal);
    assert_eq!(thermal_damage.applied_raw, expected_thermal);

    // Photo (pigment-protected default phenotype has zero mitigation share
    // but still reports the Photo kind).
    let mut photo_config = rich_config();
    photo_config.light_uniform_raw = 65_536;
    photo_config.phenotype.photo_safe_threshold_q16 = 65_536 / 2;
    let (sim, _photo_cell) = spawn_one(
        photo_config,
        &asm_with_phenotype(PhenotypeV1::default()),
        pos,
    );
    let mut photo_host = HostHarness::spawn(sim);
    let mut photo_events = Vec::new();
    for _ in 0..6 {
        photo_host.step(1);
        photo_events.extend(photo_host.drain());
    }
    let photo_damage = photo_events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::CellDamage(damage) if damage.damage_kind == DamageKindV1::Photo => {
                Some(*damage)
            }
            _ => None,
        })
        .expect("photo damage emits CellDamage(Photo)");
    assert!(photo_damage.requested_raw > 0);
    assert_eq!(
        photo_damage.requested_raw,
        photo_damage.envelope_mitigated_raw
            + photo_damage.pigment_mitigated_raw
            + photo_damage.reinforcement_mitigated_raw
            + photo_damage.applied_raw
    );
    assert!(photo_damage.envelope_mitigated_raw == 0);
    assert!(photo_damage.pigment_mitigated_raw == 0);
}

#[test]
fn host_emits_digest_attack_fields_without_contact_damage_duplication() {
    let p1 = Vec2::new(Fx::from_int(2), Fx::from_int(2));
    let p2 = Vec2::new(Fx::from_int(3), Fx::from_int(2));
    let (sim, attacker, target) = spawn_two(base_config(), BITE_ASM, PASSIVE_ASM, p1, p2);
    let mut harness = HostHarness::spawn(sim);
    let mut events = Vec::new();
    for _ in 0..2 {
        harness.step(1);
        events.extend(harness.drain());
    }
    let attack = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::CellAttack(attack) => Some(*attack),
            _ => None,
        })
        .expect("DIGEST emits CellAttack");
    assert_eq!(attack.source_cell, attacker.raw());
    assert_eq!(attack.target_cell, target.raw());
    assert_eq!(attack.attack_kind, AttackKindV1::Digest);
    assert_eq!(attack.damage_applied_raw, Fx::from_int(1).raw() / 4);
    assert_eq!(attack.damage_mitigated_raw, 0);
    assert_eq!(attack.energy_received_raw, 144 * 256);
    assert_eq!(attack.biomass_raw, 2 * 65_536);
    assert_eq!(attack.membrane_raw, 65_536);
    assert!(!attack.ruptured);
    assert!(
        events
            .iter()
            .all(|event| !matches!(event.payload, SimEventPayloadV1::CellDamage(_))),
        "contact damage must not be duplicated as CellDamage"
    );
}

#[test]
fn host_emits_cell_transfer_and_broadcast_signal_emit() {
    let (mut sim, c1, c2) = form_bond_pair(base_config());
    let bond = sim.bonds().bond_between(c1, c2).expect("bond id");
    replace_genome(&mut sim, c1, &transfer_asm(ResourceKind::Fuel.channel()));
    grant_cell_pool(&mut sim, c1, ResourceKind::Fuel, 65_536);
    let mut harness = HostHarness::spawn(sim);
    harness.step(2);
    let events = harness.drain();
    assert_sequences_and_batch_roundtrip(&events);
    let transfer = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::CellTransfer(transfer) => Some((event.tick, *transfer)),
            _ => None,
        })
        .expect("TRANSFER emits CellTransfer");
    assert_eq!(transfer.0, 4);
    assert_eq!(
        transfer.1,
        CellTransferEventV1 {
            source_cell: c1.raw(),
            target_cell: c2.raw(),
            bond_id: Some(bond.raw()),
            substance: ResourceKind::Fuel.channel(),
            amount_raw: 65_536,
        }
    );
    assert!(
        events
            .iter()
            .all(|event| !matches!(event.payload, SimEventPayloadV1::SignalEmit(_))),
        "bond TRANSFER must not emit broadcast SignalEmit"
    );

    // Broadcast EMIT writes the signal field, not a neural bond impulse.
    let (sim, cell) = spawn_one(
        base_config(),
        SHOUT_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    let mut signal_host = HostHarness::spawn(sim);
    signal_host.step(2);
    let signal_events = signal_host.drain();
    let emit = signal_events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::SignalEmit(emit) => Some((event.tick, *emit)),
            _ => None,
        })
        .expect("EMIT emits SignalEmit");
    assert_eq!(emit.0, 2);
    assert_eq!(
        emit.1,
        SignalEmitEventV1 {
            cell_id: cell.raw(),
            channel: 0,
            strength_raw: Fx::ONE.raw(),
        }
    );
    assert!(
        signal_events
            .iter()
            .all(|event| !matches!(event.payload, SimEventPayloadV1::TransmissionImpulse(_)))
    );
}

#[test]
fn host_emits_transmission_impulse_fire_and_plasticity_with_due_tick_and_sign() {
    let mut tx = enabled_transmission();
    tx.threshold = Fx::ONE;
    tx.potential_cap = Fx::from_int(4);
    tx.plasticity_rate = Fx::from_ratio(1, 4);
    tx.min_weight = Fx::from_ratio(1, 2);
    tx.max_weight = Fx::from_ratio(3, 2);
    tx.plasticity_cost_raw = 10;
    let mut config = base_config();
    config.cell.maintenance_cost_raw = 0;
    config.transmission = tx;
    let (mut sim, c1, c2) = form_bond_pair(config);
    let bond = sim.bonds().bond_between(c1, c2).expect("bond id");
    replace_genome(&mut sim, c1, PULSE_ONE_ASM);
    let mut harness = HostHarness::spawn(sim);
    harness.step(2);
    let events = harness.drain();
    assert_sequences_and_batch_roundtrip(&events);

    let impulse = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::TransmissionImpulse(impulse) => Some((event.tick, *impulse)),
            _ => None,
        })
        .expect("neural EMIT emits TransmissionImpulse");
    assert_eq!(impulse.0, 4);
    assert_eq!(
        impulse.1,
        TransmissionImpulseEventV1 {
            source_cell: c1.raw(),
            target_cell: c2.raw(),
            bond_id: bond.raw(),
            due_tick: 4,
            amplitude_raw: i64::from(65_536),
        }
    );

    let fire = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::TransmissionFire(fire) => Some((event.tick, *fire)),
            _ => None,
        })
        .expect("threshold crossing emits TransmissionFire");
    assert_eq!(fire.0, 4);
    assert_eq!(
        fire.1,
        TransmissionFireEventV1 {
            cell_id: c2.raw(),
            bond_id: bond.raw(),
            potential_before_raw: 65_536,
            threshold_raw: 65_536,
            potential_after_raw: 0,
        }
    );

    let plasticity = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::TransmissionPlasticity(plasticity) => {
                Some((event.tick, *plasticity))
            }
            _ => None,
        })
        .expect("activity-dependent update emits TransmissionPlasticity");
    assert_eq!(plasticity.0, 4);
    assert_eq!(
        plasticity.1,
        TransmissionPlasticityEventV1 {
            cell_id: c2.raw(),
            bond_id: bond.raw(),
            old_weight_raw: 65_536,
            new_weight_raw: 81_920,
            strengthened: true,
            energy_spent_raw: 10,
        }
    );

    // Inhibitory weight preserves the signed amplitude and due tick.
    let mut inhibitory = enabled_transmission();
    inhibitory.decay_rate = Fx::ZERO;
    inhibitory = inhibitory.with_weight_range(Fx::from_int(-1), Fx::from_int(-2), Fx::from_int(2));
    let mut config = base_config();
    config.cell.maintenance_cost_raw = 0;
    config.transmission = inhibitory;
    let (mut sim, c1, c2) = form_bond_pair(config);
    let bond = sim.bonds().bond_between(c1, c2).expect("bond id");
    replace_genome(&mut sim, c1, PULSE_ONE_ASM);
    let mut inhibitory_host = HostHarness::spawn(sim);
    inhibitory_host.step(2);
    let events = inhibitory_host.drain();
    let impulse = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::TransmissionImpulse(impulse) => Some(*impulse),
            _ => None,
        })
        .expect("inhibitory impulse emitted");
    assert_eq!(impulse.source_cell, c1.raw());
    assert_eq!(impulse.target_cell, c2.raw());
    assert_eq!(impulse.bond_id, bond.raw());
    assert_eq!(impulse.due_tick, 4);
    assert_eq!(impulse.amplitude_raw, -65_536);
    assert!(
        events
            .iter()
            .all(|event| !matches!(event.payload, SimEventPayloadV1::TransmissionFire(_)))
    );
}

#[test]
fn host_emits_cell_born_with_consistent_child_genome_and_pose() {
    let build = || {
        let mut config = SimConfig {
            initial_cells: 1,
            max_cells: 16,
            seed: 42,
            ..SimConfig::default()
        };
        config.cell = vitagene_cell::CellConfig {
            initial_energy_raw: 2_000 * 256,
            initial_biomass_raw: 16 * 65_536,
            initial_membrane_raw: 8 * 65_536,
            ..vitagene_cell::CellConfig::default()
        };
        let genome = assemble("GENE Hold\n    LOAD R0, #0\n    HALT\nEND\n").unwrap();
        let mut sim = Simulation::new(config, &genome).unwrap();
        let parent_id = sim.cells().iter().next().expect("founder cell").id;
        let cell = sim.cells.get_mut(parent_id).unwrap();
        cell.lifecycle = LifecycleState::ReadyToDivide {
            started_tick: Tick(0),
            ready_tick: Tick(0),
            expires_tick: Tick(100_000),
            genome_len_instructions: 2,
            duration_ticks: 1,
            reserved_b_raw: 8 * 65_536,
            reserved_m_raw: 4 * 65_536,
        };
        sim.divide_requests.insert(parent_id);
        (sim, parent_id)
    };

    let (sim, parent_id) = build();
    let mut harness = HostHarness::spawn(sim);
    harness.step(6);
    let events = harness.drain();
    assert_sequences_and_batch_roundtrip(&events);
    let birth_event = events
        .iter()
        .find_map(|event| match &event.payload {
            SimEventPayloadV1::CellBorn(birth) => Some((event.tick, birth.clone())),
            _ => None,
        })
        .expect("division emits CellBorn");
    assert_eq!(birth_event.1.parent_cell_id, Some(parent_id.raw()));
    assert_ne!(birth_event.1.cell_id, parent_id.raw());
    assert_eq!(birth_event.1.genome.isa_version, 1);
    assert_ne!(
        birth_event.1.genome.digest,
        vitagene_protocol::Digest::from_bytes([0; 32])
    );

    let (mut twin, _) = build();
    twin.run_ticks(6).unwrap();
    let child = twin
        .cells()
        .iter()
        .find(|cell| cell.id != parent_id)
        .expect("child cell exists in twin");
    assert_eq!(
        birth_event.1,
        CellBornEventV1 {
            cell_id: child.id.raw(),
            parent_cell_id: Some(parent_id.raw()),
            genome: birth_event.1.genome.clone(),
            birth_depth: child.birth_depth,
            x_q16_16: child.position.x.raw(),
            y_q16_16: child.position.y.raw(),
        }
    );
    assert_eq!(birth_event.0, child.birth_tick.get());
}

#[test]
fn host_vfx_emission_does_not_change_state_hash_rng_audit_or_frame() {
    let build = || {
        let mut config = base_config();
        config.toxins_uniform_raw = 65_536;
        config.combat.toxin_damage_per_q_tick_raw = 512;
        config.cell.initial_energy_raw = 1_000_000;
        config.cell.maintenance_cost_raw = 0;
        config.vm.gene_activation_base_cost = 0;
        config.vm.fault_cost = 0;
        config.vm.costs = [0; 64];
        spawn_one(
            config,
            SHOUT_ASM,
            Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        )
    };
    let (observed_sim, cell_observed) = build();
    let (mut twin, cell_twin) = build();
    assert_eq!(cell_observed, cell_twin);
    let mut harness = HostHarness::spawn(observed_sim);
    let subscribe = harness.command(SimCommandV1::SubscribeFrames(SubscribeFramesCommandV1 {
        max_rate_hz: 30,
        frame_kind: FrameKindV1::Full,
    }));
    assert_eq!(subscribe.status, SimStatus::Applied, "{subscribe:?}");
    let _ = harness.host.take_latest_frame();

    harness.step(8);
    let host_frame = harness.host.take_latest_frame().expect("step frame");
    let events = harness.drain();
    assert_sequences_and_batch_roundtrip(&events);
    assert!(
        events
            .iter()
            .any(|event| matches!(event.payload, SimEventPayloadV1::SignalEmit(_)))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event.payload, SimEventPayloadV1::CellDamage(_)))
    );

    for _ in 0..8 {
        step_checked(&mut twin);
    }
    let observed_hash = twin.state_hash();
    let mut expected_frame = twin
        .snapshot_frame(
            host_frame.frame_id,
            harness.host.world_id(),
            harness.host.branch_id(),
            host_frame.revision,
        )
        .unwrap();
    expected_frame.world_epoch = harness.host.world_epoch();
    assert_eq!(host_frame, expected_frame);
    assert_eq!(observed_hash, twin.state_hash());

    // Continuation (RNG/next ticks) also matches after draining events.
    harness.step(4);
    let next_frame = harness.host.take_latest_frame().expect("next frame");
    for _ in 0..4 {
        step_checked(&mut twin);
    }
    let mut expected_next = twin
        .snapshot_frame(
            next_frame.frame_id,
            harness.host.world_id(),
            harness.host.branch_id(),
            next_frame.revision,
        )
        .unwrap();
    expected_next.world_epoch = harness.host.world_epoch();
    assert_eq!(next_frame, expected_next);
}

#[test]
fn host_event_buffer_overflow_is_counted_and_visible_as_sequence_gap() {
    let mut config = SimConfig::default();
    config.initial_cells = 1_050;
    config.max_cells = 2_048;
    config.world = WorldConfig::new(128, 128, Fx::from_int(1)).with_chunk_size(16);
    config.light_uniform_raw = 0;
    config.nutrients_uniform_raw = 0;
    config.initial_fuel_raw_per_cell = 0;
    config.initial_detritus_raw_per_cell = 0;
    config.cell.initial_energy_raw = u_raw(4_000);
    config.cell.maintenance_cost_raw = 0;
    config.vm.gene_activation_base_cost = 0;
    config.vm.fault_cost = 0;
    config.vm.costs = [0; 64];
    let sim = Simulation::from_asm(config, SHOUT_ASM).expect("large signal simulation builds");
    let mut harness = HostHarness::spawn(sim);
    harness.step(2);
    let lost = harness.host.lost_event_count();
    assert!(lost > 0, "1050 signal emits overflow the 1024-slot buffer");
    let events = harness.drain();
    assert!(!events.is_empty());
    assert_eq!(
        events[0].sequence,
        lost + 1,
        "first surviving event shows the sequence gap"
    );
    assert!(
        events
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence)
    );
}

#[test]
fn host_counts_loss_instead_of_inventing_death_fields_when_career_missing() {
    let mut config = base_config();
    config.cell.initial_energy_raw = 3 * 256;
    let (mut sim, id) = spawn_one(
        config,
        PASSIVE_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    sim.set_career_retention(0).unwrap();
    let mut harness = HostHarness::spawn(sim);
    harness.step(2);
    let events = harness.drain();
    assert!(
        events
            .iter()
            .all(|event| !matches!(event.payload, SimEventPayloadV1::CellDied(_))),
        "death without career age/matter data must not fabricate zeros"
    );
    assert!(
        harness.host.lost_event_count() >= 1,
        "unmapped death capture must increment the explicit loss counter"
    );
    let _ = id;
}

#[test]
fn vfx_events_and_capture_do_not_change_snapshot_v2_state_root_or_replay_log() {
    let world_id = vitagene_protocol::WorldId::from_u128(0x1660_0001);
    let branch_id = vitagene_protocol::BranchId::from_u128(0x1660_0002);

    let assert_isolated = |mut observed: Simulation,
                           mut cleared: Simulation,
                           steps: u64,
                           label: &str|
     -> (bool, bool) {
        assert_eq!(observed.state_hash(), cleared.state_hash(), "{label}");
        let mut saw_contacts = false;
        let mut saw_deaths = false;
        for tick in 1..=steps {
            step_checked(&mut observed);
            step_checked(&mut cleared);
            let capture = observed.tick_capture().clone();
            saw_contacts |= !capture.contacts.is_empty();
            saw_deaths |= !capture.deaths.is_empty();
            // Drop the ephemeral VFX capture on the twin, then prove every
            // persisted/authoritative projection stays identical.
            cleared.tick_capture = TickCapture::default();
            assert_eq!(
                observed.state_hash(),
                cleared.state_hash(),
                "{label} state_hash at tick {tick}"
            );
            assert_eq!(
                observed.audit(),
                cleared.audit(),
                "{label} audit at tick {tick}"
            );
            assert_eq!(
                observed.replay_log().snapshot(),
                cleared.replay_log().snapshot(),
                "{label} replay log at tick {tick}"
            );
            assert_eq!(
                observed
                    .snapshot_frame(tick, world_id, branch_id, tick)
                    .unwrap(),
                cleared
                    .snapshot_frame(tick, world_id, branch_id, tick)
                    .unwrap(),
                "{label} frame at tick {tick}"
            );
            let observed_snapshot = observed.to_snapshot_v2(world_id).unwrap();
            let cleared_snapshot = cleared.to_snapshot_v2(world_id).unwrap();
            assert_eq!(
                observed_snapshot, cleared_snapshot,
                "{label} snapshot v2 at tick {tick}"
            );
            assert_eq!(
                observed_snapshot.encode_sections().unwrap(),
                cleared_snapshot.encode_sections().unwrap(),
                "{label} snapshot v2 bytes at tick {tick}"
            );
            assert_eq!(
                observed.state_root_v2(world_id).unwrap(),
                cleared.state_root_v2(world_id).unwrap(),
                "{label} state root v2 at tick {tick}"
            );
        }
        (saw_contacts, saw_deaths)
    };

    // Attack + death capture.
    let build_attack = || {
        let p1 = Vec2::new(Fx::from_int(2), Fx::from_int(2));
        let p2 = Vec2::new(Fx::from_int(3), Fx::from_int(2));
        spawn_two(base_config(), STRIKE_ASM, PASSIVE_ASM, p1, p2).0
    };
    let (saw_contacts, saw_deaths) = assert_isolated(build_attack(), build_attack(), 6, "attack");
    assert!(saw_contacts, "attack capture must be observed");
    assert!(saw_deaths, "death capture must be observed");

    // TRANSFER capture on a bond.
    let build_transfer = || {
        let (mut sim, c1, _c2) = form_bond_pair(base_config());
        replace_genome(&mut sim, c1, &transfer_asm(ResourceKind::Fuel.channel()));
        grant_cell_pool(&mut sim, c1, ResourceKind::Fuel, 65_536);
        sim
    };
    let _ = assert_isolated(build_transfer(), build_transfer(), 5, "transfer");

    // Host emission of these events must not change the committed frame /
    // state hash compared with a twin simulation stepped without a host.
    let p1 = Vec2::new(Fx::from_int(2), Fx::from_int(2));
    let p2 = Vec2::new(Fx::from_int(3), Fx::from_int(2));
    let (observed_sim, _, _) = spawn_two(base_config(), STRIKE_ASM, PASSIVE_ASM, p1, p2);
    let (mut twin, _, _) = spawn_two(base_config(), STRIKE_ASM, PASSIVE_ASM, p1, p2);
    let mut harness = HostHarness::spawn(observed_sim);
    let subscribe = harness.command(SimCommandV1::SubscribeFrames(SubscribeFramesCommandV1 {
        max_rate_hz: 30,
        frame_kind: FrameKindV1::Full,
    }));
    assert_eq!(subscribe.status, SimStatus::Applied, "{subscribe:?}");
    let _ = harness.host.take_latest_frame();
    harness.step(4);
    let host_frame = harness.host.take_latest_frame().expect("step frame");
    let events = harness.drain();
    assert_sequences_and_batch_roundtrip(&events);
    assert!(
        events
            .iter()
            .any(|event| matches!(event.payload, SimEventPayloadV1::CellAttack(_)))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event.payload, SimEventPayloadV1::CellDied(_)))
    );
    for _ in 0..4 {
        step_checked(&mut twin);
    }
    let mut expected = twin
        .snapshot_frame(
            host_frame.frame_id,
            harness.host.world_id(),
            harness.host.branch_id(),
            host_frame.revision,
        )
        .unwrap();
    expected.world_epoch = harness.host.world_epoch();
    assert_eq!(host_frame, expected);
}
