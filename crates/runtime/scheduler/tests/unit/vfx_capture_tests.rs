//! VFX ephemeral capture tests (ADR-0025): bond `TRANSFER`, non-contact
//! damage-chain breakdown, death pose, broadcast/neural `EMIT` separation and
//! state-hash/audit isolation.

#![allow(clippy::field_reassign_with_default)]

use super::*;
use crate::sim::Reinforcement;
use vitagene_cell::units::u_raw;
use vitagene_cell::{Cell, DeathCause, Q16_ONE_RAW};
use vitagene_core::{CellId, Fx, GenomeId, Tick, Vec2};
use vitagene_genevm::VmState;
use vitagene_genome::{PhenotypeV1, assemble};
use vitagene_metabolism::ResourceKind;
use vitagene_protocol::{BranchId, WorldId};
use vitagene_signaling::{SignalingConfig, TransmissionConfig};
use vitagene_world::{FieldChannel, WorldConfig};

const PASSIVE_ASM: &str = "GENE Rest\n    HALT\nEND\n";
const JOIN_ASM: &str = "GENE Join\n    LOAD R0, #0\n    ATTACH R0\n    SILENCE Join\nEND\n";
const STRIKE_ASM: &str = "GENE Break\n    LOAD R0, #0\n    PUNCTURE R0\nEND\n";
const BITE_ASM: &str = "GENE Feed\n    LOAD R1, #1\n    DIGEST R0, R1\nEND\n";
const SHOUT_ASM: &str = "GENE Shout\n    LOAD R0, #1\n    EMIT 0, R0\n    SILENCE Shout\nEND\n";
const REINFORCE_QUARTER_ASM: &str =
    "GENE Guard\n    LOAD R0, 0.25\n    REINFORCE R0\n    SILENCE Guard\nEND\n";
const PULSE_HALF_ASM: &str =
    "GENE Pulse\n    LOAD R0, 0.5\n    EMIT 0, R0\n    SILENCE Pulse\nEND\n";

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
    assert!(
        audit.balanced,
        "audit unbalanced at tick {}: matter_residual={} energy_residual={} heat={} pool={}",
        sim.tick(),
        audit.matter_residual_raw,
        audit.energy_residual_raw,
        audit.heat_raw,
        audit.energy_pool_raw
    );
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

fn cell_pool(cell: &Cell, resource: ResourceKind) -> i32 {
    match resource {
        ResourceKind::Nutrients => cell.n_raw,
        ResourceKind::Fuel => cell.f_raw,
        ResourceKind::Biomass => cell.b_raw,
        ResourceKind::Membrane => cell.m_raw,
        ResourceKind::Detritus => cell.d_raw,
        ResourceKind::Toxin => cell.x_raw,
    }
}

fn transfer_asm(channel: u8) -> String {
    format!(
        "GENE Give\n    LOAD R0, #1\n    LOAD R1, #0\n    TRANSFER R0, R1, {channel}\n    SILENCE Give\nEND\n"
    )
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

fn enabled_transmission() -> TransmissionConfig {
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

fn assert_damage_sum_matches_requested(damage: &CapturedDamage) {
    assert_eq!(
        damage.applied_raw
            + damage.envelope_mitigated_raw
            + damage.pigment_mitigated_raw
            + damage.reinforcement_mitigated_raw,
        damage.requested_raw,
        "damage breakdown must partition the requested amount: {damage:?}"
    );
}

#[test]
fn transfer_capture_records_bonded_matter_for_each_substance() {
    for resource in ResourceKind::ALL {
        let (mut sim, c1, c2) = form_bond_pair(base_config());
        replace_genome(&mut sim, c1, &transfer_asm(resource.channel()));
        let one_q = 65_536;
        grant_cell_pool(&mut sim, c1, resource, one_q);
        let source_before = cell_pool(sim.cells().get(c1).unwrap(), resource);
        let target_before = cell_pool(sim.cells().get(c2).unwrap(), resource);
        let target_energy_before = sim.cells().get(c2).unwrap().energy_raw;

        step_checked(&mut sim); // tick 3
        step_checked(&mut sim); // tick 4: Give executes
        assert_eq!(sim.tick(), Tick(4));
        assert_eq!(sim.counters().transfers, 1);
        assert_eq!(sim.counters().action_rejected, 0);

        let bond = sim
            .bonds()
            .bond_between(c1, c2)
            .expect("bonded pair has a bond id");
        let transfers = &sim.tick_capture().transfers;
        assert_eq!(transfers.len(), 1, "one capture per successful transfer");
        let transfer = transfers[0];
        assert_eq!(transfer.tick, 4);
        assert_eq!(transfer.source, c1);
        assert_eq!(transfer.target, c2);
        assert_eq!(transfer.bond_id, Some(bond.raw()));
        assert_eq!(transfer.substance, resource.channel());
        assert_eq!(transfer.amount_raw, u64::try_from(one_q).unwrap());

        assert_eq!(
            cell_pool(sim.cells().get(c1).unwrap(), resource),
            source_before - one_q
        );
        assert_eq!(
            cell_pool(sim.cells().get(c2).unwrap(), resource),
            target_before + one_q
        );
        assert!(
            sim.cells().get(c2).unwrap().energy_raw <= target_energy_before,
            "TRANSFER must not credit energy_raw as a transferred substance"
        );
        // No separate energy_raw substance or pseudo-channel exists.
        assert!(transfer.substance <= ResourceKind::Toxin.channel());
        assert!(sim.audit().balanced);
    }
}

#[test]
fn transfer_capture_absent_on_rejected_or_unbonded_attempts() {
    // Unbonded close neighbors: selector requires a bond, action rejects.
    let (mut sim, c1, _c2) = spawn_two_same(
        base_config(),
        &transfer_asm(ResourceKind::Fuel.channel()),
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        Vec2::new(Fx::from_raw(3 * 65_536 + 32_768), Fx::from_int(2)),
    );
    grant_cell_pool(&mut sim, c1, ResourceKind::Fuel, 65_536);
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.counters().transfers, 0);
    assert!(sim.counters().action_rejected >= 1);
    assert!(sim.tick_capture().transfers.is_empty());

    // Bonded pair with invalid (zero) amount: no debit/credit and no capture.
    let (mut bonded, c1, c2) = form_bond_pair(base_config());
    replace_genome(
        &mut bonded,
        c1,
        "GENE GiveZero\n    LOAD R0, #0\n    LOAD R1, #0\n    TRANSFER R0, R1, 1\n    SILENCE GiveZero\nEND\n",
    );
    grant_cell_pool(&mut bonded, c1, ResourceKind::Fuel, 65_536);
    let source_before = cell_pool(bonded.cells().get(c1).unwrap(), ResourceKind::Fuel);
    let target_before = cell_pool(bonded.cells().get(c2).unwrap(), ResourceKind::Fuel);
    step_checked(&mut bonded);
    step_checked(&mut bonded);
    assert_eq!(bonded.counters().transfers, 0);
    assert!(bonded.counters().action_rejected >= 1);
    assert!(bonded.tick_capture().transfers.is_empty());
    assert_eq!(
        cell_pool(bonded.cells().get(c1).unwrap(), ResourceKind::Fuel),
        source_before
    );
    assert_eq!(
        cell_pool(bonded.cells().get(c2).unwrap(), ResourceKind::Fuel),
        target_before
    );
}

#[test]
fn contact_capture_keeps_puncture_and_digest_fields_without_damage_duplication() {
    let p1 = Vec2::new(Fx::from_int(2), Fx::from_int(2));
    let p2 = Vec2::new(Fx::from_int(3), Fx::from_int(2));

    // PUNCTURE.
    let (mut puncture, attacker, target) =
        spawn_two(base_config(), STRIKE_ASM, PASSIVE_ASM, p1, p2);
    step_checked(&mut puncture);
    step_checked(&mut puncture);
    let contact = puncture.tick_capture().contacts[0];
    assert!(!contact.digest);
    assert_eq!(contact.source, attacker);
    assert_eq!(contact.target, target);
    assert_eq!(contact.damage_raw, Fx::HALF.raw());
    assert_eq!(contact.mitigated_raw, 0);
    assert_eq!(contact.energy_received_raw, 0);
    assert_eq!(contact.biomass_raw, 0);
    assert_eq!(contact.membrane_raw, 0);
    assert!(!contact.ruptured);
    assert!(
        puncture.tick_capture().damage.is_empty(),
        "contact damage must not be duplicated in CapturedDamage"
    );

    // DIGEST.
    let (mut digest, attacker, target) = spawn_two(base_config(), BITE_ASM, PASSIVE_ASM, p1, p2);
    step_checked(&mut digest);
    step_checked(&mut digest);
    let contact = digest.tick_capture().contacts[0];
    assert!(contact.digest);
    assert_eq!(contact.source, attacker);
    assert_eq!(contact.target, target);
    assert_eq!(contact.damage_raw, Fx::from_int(1).raw() / 4);
    assert_eq!(contact.mitigated_raw, 0);
    assert_eq!(contact.energy_received_raw, 144 * 256);
    assert_eq!(contact.biomass_raw, 2 * 65_536);
    assert_eq!(contact.membrane_raw, 65_536);
    assert!(!contact.ruptured);
    assert!(digest.tick_capture().damage.is_empty());

    // Repeated PUNCTURE eventually ruptures the membrane: the killing contact
    // carries `ruptured = true` and the death capture carries the cause.
    let (mut lethal, _attacker, target) = spawn_two(base_config(), STRIKE_ASM, PASSIVE_ASM, p1, p2);
    for _ in 0..4 {
        step_checked(&mut lethal);
    }
    assert_eq!(lethal.cells().len(), 1);
    let killing = lethal.tick_capture().contacts[0];
    assert!(!killing.digest);
    assert_eq!(killing.target, target);
    assert!(killing.ruptured);
    let death = lethal
        .tick_capture()
        .deaths
        .iter()
        .find(|death| death.cell_id == target.raw())
        .expect("rupture death captured");
    assert_eq!(death.cause, DeathCause::MembraneRuptured);
}

#[test]
fn damage_chain_captures_layer_breakdown_without_changing_outcome() {
    let requested = 8_192i32;
    let dark_q16 = Q16_ONE_RAW / 2;
    let cool_q16 = Q16_ONE_RAW / 2;
    let reinforcement_raw = 500i32;
    let envelope_integrity = 30i32;

    let (mut sim, id) = spawn_one(
        base_config(),
        PASSIVE_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    step_checked(&mut sim); // tick 1, no other damage phases in base_config
    let phenotype = sim.config().phenotype;
    let effective = {
        let cell = sim.cells.get_mut(id).unwrap();
        cell.envelope_q16 = Q16_ONE_RAW;
        cell.envelope_integrity_q16 = envelope_integrity;
        cell.effective_envelope_q16()
    };
    let tick = sim.tick();
    sim.reinforcements.insert(
        id,
        Reinforcement {
            amount_raw: reinforcement_raw,
            expires_tick: Tick::new(tick.get() + 10),
        },
    );
    let after_wall = phenotype.protection_residual_raw(i64::from(requested), effective) as i32;
    let after_dark = phenotype.dark_protection_residual_raw(i64::from(after_wall), dark_q16) as i32;
    let after_cool = phenotype.cool_protection_residual_raw(i64::from(after_dark), cool_q16) as i32;
    let envelope_absorbed = after_cool.min(envelope_integrity);
    let after_envelope = after_cool - envelope_absorbed;
    let expected_reinforcement = after_envelope.min(reinforcement_raw);
    let expected_applied = after_envelope - expected_reinforcement;

    let (applied, mitigated) = sim
        .apply_damage_chain(
            id,
            requested,
            true,
            dark_q16,
            cool_q16,
            Some(DamageKind::Other),
        )
        .unwrap();
    assert_eq!(applied, expected_applied);
    assert_eq!(mitigated, expected_reinforcement);

    let capture = &sim.tick_capture().damage;
    assert_eq!(capture.len(), 1);
    let damage = capture[0];
    assert_eq!(damage.tick, tick.get());
    assert_eq!(damage.cell_id, id);
    assert_eq!(damage.kind, DamageKind::Other);
    assert_eq!(damage.requested_raw, requested);
    assert_eq!(
        damage.envelope_mitigated_raw,
        requested - after_wall + envelope_absorbed
    );
    assert_eq!(damage.pigment_mitigated_raw, after_wall - after_cool);
    assert_eq!(damage.reinforcement_mitigated_raw, expected_reinforcement);
    assert_eq!(damage.applied_raw, expected_applied);
    assert_damage_sum_matches_requested(&damage);

    let cell = sim.cells().get(id).unwrap();
    assert_eq!(cell.damage_raw, expected_applied);
    assert_eq!(cell.envelope_integrity_q16, 0);
    assert_eq!(cell.membrane_integrity_raw, Q16_ONE_RAW - expected_applied);
}

#[test]
fn toxin_capture_keeps_legacy_and_adds_breakdown() {
    let mut config = base_config();
    config.toxins_uniform_raw = 65_536;
    config.combat.toxin_damage_per_q_tick_raw = 8_192;
    let (mut sim, id) = spawn_one(
        config.clone(),
        PASSIVE_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    step_checked(&mut sim);
    let damage = sim.tick_capture().damage[0];
    assert_eq!(damage.tick, 1);
    assert_eq!(damage.cell_id, id);
    assert_eq!(damage.kind, DamageKind::Toxin);
    assert_eq!(damage.requested_raw, 8_192);
    assert_eq!(damage.envelope_mitigated_raw, 0);
    assert_eq!(damage.pigment_mitigated_raw, 0);
    assert_eq!(damage.reinforcement_mitigated_raw, 0);
    assert_eq!(damage.applied_raw, 8_192);
    assert_damage_sum_matches_requested(&damage);
    let legacy = sim.tick_capture().toxin_damage[0];
    assert_eq!(legacy.cell_id, id);
    assert_eq!(legacy.requested_raw, 8_192);
    assert_eq!(legacy.applied_raw, 8_192);
    assert_eq!(legacy.mitigated_raw, 0);
    let cell = sim.cells().get(id).unwrap();
    assert_eq!(cell.damage_raw, 8_192);
    assert_eq!(cell.membrane_integrity_raw, 65_536 - 8_192);

    // Active REINFORCE absorbs the full toxin dose; both captures agree.
    let (mut guarded, guarded_id) = spawn_one(
        config,
        REINFORCE_QUARTER_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    step_checked(&mut guarded); // tick 1: unmitigated dose
    step_checked(&mut guarded); // tick 2: REINFORCE then fully mitigated dose
    let damage = guarded.tick_capture().damage[0];
    assert_eq!(damage.kind, DamageKind::Toxin);
    assert_eq!(damage.requested_raw, 8_192);
    assert_eq!(damage.envelope_mitigated_raw, 0);
    assert_eq!(damage.pigment_mitigated_raw, 0);
    assert_eq!(damage.reinforcement_mitigated_raw, 8_192);
    assert_eq!(damage.applied_raw, 0);
    assert_damage_sum_matches_requested(&damage);
    let legacy = guarded.tick_capture().toxin_damage[0];
    assert_eq!(legacy.requested_raw, 8_192);
    assert_eq!(legacy.applied_raw, 0);
    assert_eq!(legacy.mitigated_raw, 8_192);
    let cell = guarded.cells().get(guarded_id).unwrap();
    assert_eq!(cell.damage_raw, 8_192, "only tick-1 damage was applied");
    assert_eq!(cell.membrane_integrity_raw, 65_536 - 8_192);
}

#[test]
fn photo_damage_capture_reports_pigment_breakdown() {
    let build = |phenotype: PhenotypeV1| {
        let mut config = rich_config();
        config.light_uniform_raw = 65_536;
        config.phenotype.photo_safe_threshold_q16 = Q16_ONE_RAW / 2;
        let (mut sim, id) = spawn_one(
            config,
            &asm_with_phenotype(phenotype),
            Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        );
        for _ in 0..6 {
            step_checked(&mut sim);
        }
        (sim, id)
    };
    let (neutral, neutral_id) = build(PhenotypeV1::default());
    let (pigmented, pigmented_id) = build(PhenotypeV1 {
        pigment_dark: u16::MAX,
        pigment_cool: u16::MAX,
        ..PhenotypeV1::default()
    });
    let phenotype = pigmented.config().phenotype;
    let base = phenotype.photo_base_damage_raw(65_536);
    assert!(base > 0);
    let dark = phenotype.dark_protection_residual_raw(base, Q16_ONE_RAW);
    let expected = phenotype.cool_protection_residual_raw(dark, Q16_ONE_RAW);
    assert!(expected > 0 && expected < base);

    let neutral_damage = &neutral.tick_capture().damage;
    assert_eq!(neutral_damage.len(), 1);
    let damage = neutral_damage[0];
    assert_eq!(damage.kind, DamageKind::Photo);
    assert_eq!(damage.cell_id, neutral_id);
    assert_eq!(i64::from(damage.requested_raw), base);
    assert_eq!(damage.envelope_mitigated_raw, 0);
    assert_eq!(damage.pigment_mitigated_raw, 0);
    assert_eq!(damage.reinforcement_mitigated_raw, 0);
    assert_eq!(i64::from(damage.applied_raw), base);
    assert_damage_sum_matches_requested(&damage);
    let cell = neutral.cells().get(neutral_id).unwrap();
    assert_eq!(i64::from(cell.damage_raw), base);
    assert_eq!(
        cell.membrane_integrity_raw,
        Q16_ONE_RAW - i32::try_from(base).unwrap()
    );

    let pigmented_damage = &pigmented.tick_capture().damage;
    assert_eq!(pigmented_damage.len(), 1);
    let damage = pigmented_damage[0];
    assert_eq!(damage.kind, DamageKind::Photo);
    assert_eq!(damage.cell_id, pigmented_id);
    assert_eq!(i64::from(damage.requested_raw), base);
    assert_eq!(damage.envelope_mitigated_raw, 0);
    assert_eq!(i64::from(damage.pigment_mitigated_raw), base - expected);
    assert_eq!(damage.reinforcement_mitigated_raw, 0);
    assert_eq!(i64::from(damage.applied_raw), expected);
    assert_damage_sum_matches_requested(&damage);
    let cell = pigmented.cells().get(pigmented_id).unwrap();
    assert_eq!(i64::from(cell.damage_raw), expected);
    assert_eq!(cell.membrane_integrity_raw, Q16_ONE_RAW - expected as i32);
}

#[test]
fn thermal_damage_capture_reports_kind_and_reinforcement_breakdown() {
    let mut config = base_config();
    config.temperature_uniform_raw = 65_536;
    let expected_dose = config
        .abiotic
        .temperature
        .thermal_damage_raw_per_tick(65_536);
    assert!(expected_dose > 0);
    let pos = Vec2::new(Fx::from_int(2), Fx::from_int(2));

    let (mut sim, id) = spawn_one(config.clone(), PASSIVE_ASM, pos);
    step_checked(&mut sim);
    let damage = sim.tick_capture().damage[0];
    assert_eq!(damage.tick, 1);
    assert_eq!(damage.cell_id, id);
    assert_eq!(damage.kind, DamageKind::Thermal);
    assert_eq!(damage.requested_raw, expected_dose);
    assert_eq!(damage.envelope_mitigated_raw, 0);
    assert_eq!(damage.pigment_mitigated_raw, 0);
    assert_eq!(damage.reinforcement_mitigated_raw, 0);
    assert_eq!(damage.applied_raw, expected_dose);
    assert_damage_sum_matches_requested(&damage);
    let cell = sim.cells().get(id).unwrap();
    assert_eq!(cell.damage_raw, expected_dose);
    assert_eq!(cell.membrane_integrity_raw, Q16_ONE_RAW - expected_dose);

    let (mut guarded, guarded_id) = spawn_one(config, REINFORCE_QUARTER_ASM, pos);
    step_checked(&mut guarded); // tick 1: unmitigated dose
    step_checked(&mut guarded); // tick 2: REINFORCE fully mitigates dose
    let damage = guarded.tick_capture().damage[0];
    assert_eq!(damage.kind, DamageKind::Thermal);
    assert_eq!(damage.requested_raw, expected_dose);
    assert_eq!(damage.envelope_mitigated_raw, 0);
    assert_eq!(damage.pigment_mitigated_raw, 0);
    assert_eq!(damage.reinforcement_mitigated_raw, expected_dose);
    assert_eq!(damage.applied_raw, 0);
    assert_damage_sum_matches_requested(&damage);
    let cell = guarded.cells().get(guarded_id).unwrap();
    assert_eq!(cell.damage_raw, expected_dose);
    assert_eq!(cell.membrane_integrity_raw, Q16_ONE_RAW - expected_dose);
}

#[test]
fn death_capture_includes_cause_and_last_pose() {
    let pos = Vec2::new(
        Fx::from_raw(2 * 65_536 + 16_384),
        Fx::from_raw(3 * 65_536 + 8_192),
    );
    let (mut sim, id) = spawn_one(base_config(), PASSIVE_ASM, pos);
    let (genome, radius) = {
        let cell = sim.cells().get(id).unwrap();
        (cell.genome, cell.radius.raw())
    };
    assert!(radius > 0, "cell radius must be initialized");
    let outcome = sim
        .kill_cell(id, DeathCause::MembraneRuptured)
        .unwrap()
        .expect("live cell dies");
    assert_eq!(outcome.cause, DeathCause::MembraneRuptured);
    let deaths = &sim.tick_capture().deaths;
    assert_eq!(deaths.len(), 1);
    let death = deaths[0];
    assert_eq!(death.tick, sim.tick().get());
    assert_eq!(death.cell_id, id.raw());
    assert_eq!(death.genome_id, genome);
    assert_eq!(death.cause, DeathCause::MembraneRuptured);
    assert_eq!(death.x_q16_16, pos.x.raw());
    assert_eq!(death.y_q16_16, pos.y.raw());
    assert_eq!(death.radius_q16_16, radius);
    assert!(death.x_q16_16 != 0 && death.y_q16_16 != 0 && death.radius_q16_16 > 0);

    // Maintenance-unpaid death path also carries the pre-removal pose.
    let mut starvation = base_config();
    starvation.cell.initial_energy_raw = 3 * 256;
    let (mut starved, starved_id) = spawn_one(starvation, PASSIVE_ASM, pos);
    let (starved_radius, starved_genome) = {
        let cell = starved.cells().get(starved_id).unwrap();
        (cell.radius.raw(), cell.genome)
    };
    step_checked(&mut starved); // tick 1 maintenance
    step_checked(&mut starved); // tick 2 VM spends fuel, maintenance unpaid
    assert!(starved.cells().get(starved_id).is_none());
    let death = starved.tick_capture().deaths[0];
    assert_eq!(death.cell_id, starved_id.raw());
    assert_eq!(death.genome_id, starved_genome);
    assert_eq!(death.cause, DeathCause::MaintenanceUnpaid);
    assert_eq!(death.x_q16_16, pos.x.raw());
    assert_eq!(death.y_q16_16, pos.y.raw());
    assert_eq!(death.radius_q16_16, starved_radius);
}

#[test]
fn broadcast_emit_captures_signal_emit_only() {
    let (mut sim, id) = spawn_one(
        base_config(),
        SHOUT_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    step_checked(&mut sim); // tick 1
    step_checked(&mut sim); // tick 2: SHOUT executes
    assert_eq!(sim.counters().emits, 1);
    let emits = &sim.tick_capture().signal_emits;
    assert_eq!(emits.len(), 1);
    let emit = emits[0];
    assert_eq!(emit.tick, 2);
    assert_eq!(emit.cell_id, id);
    assert_eq!(emit.channel, 0);
    assert_eq!(emit.strength_raw, Fx::ONE.raw());
    assert!(sim.tick_capture().transmissions.is_empty());
    let pos = sim.cells().get(id).unwrap().position;
    let (fx, fy, _) = field_cell_coords(sim.world(), pos);
    assert_eq!(
        sim.world().get_field(FieldChannel::Signal, fx, fy).raw(),
        Fx::ONE.raw()
    );
}

#[test]
fn neural_emit_captures_transmission_without_signal_emit() {
    let mut config = base_config();
    config.signaling = SignalingConfig::default();
    config.transmission = enabled_transmission();
    let (mut sim, c1, c2) = form_bond_pair(config);
    let bid = sim.bonds().iter().next().unwrap().0;
    replace_genome(&mut sim, c1, PULSE_HALF_ASM);
    step_checked(&mut sim); // tick 3
    step_checked(&mut sim); // tick 4: neural EMIT

    assert_eq!(sim.counters().transmission_emits, 1);
    assert_eq!(sim.tick_capture().transmissions.len(), 1);
    let transmission = sim.tick_capture().transmissions[0];
    assert_eq!(transmission.tick, 4);
    assert_eq!(transmission.source_cell, c1);
    assert_eq!(transmission.target_cell, c2);
    assert_eq!(transmission.bond_id, bid.raw());
    assert!(
        sim.tick_capture().signal_emits.is_empty(),
        "neural bond EMIT must not emit a broadcast SignalEmit"
    );
    let pos = sim.cells().get(c1).unwrap().position;
    let (fx, fy, _) = field_cell_coords(sim.world(), pos);
    assert_eq!(sim.world().get_field(FieldChannel::Signal, fx, fy).raw(), 0);
}

#[test]
fn capture_is_cleared_per_step_and_never_affects_hash_audit_or_frame() {
    let mut config = base_config();
    config.toxins_uniform_raw = 65_536;
    config.combat.toxin_damage_per_q_tick_raw = 512;
    let pos = Vec2::new(Fx::from_int(2), Fx::from_int(2));
    let (mut observed, a) = spawn_one(config.clone(), SHOUT_ASM, pos);
    let (mut cleared, b) = spawn_one(config, SHOUT_ASM, pos);
    assert_eq!(a, b);
    let world_id = WorldId::from_u128(0x161);
    let branch_id = BranchId::from_u128(0x0025);
    let mut saw_signal = false;
    let mut saw_damage = false;

    for tick in 1..=8u64 {
        step_checked(&mut observed);
        step_checked(&mut cleared);
        let captured = observed.tick_capture().clone();
        saw_signal |= !captured.signal_emits.is_empty();
        saw_damage |= !captured.damage.is_empty();
        assert!(
            captured.damage.iter().all(|damage| damage.tick == tick),
            "damage capture must hold only the current tick"
        );
        assert!(
            tick == 2 || captured.signal_emits.is_empty(),
            "stale broadcast emit leaked past its tick"
        );
        // Mutating/clearing the ephemeral capture must not affect authoritative
        // state, audit or snapshot frames.
        cleared.tick_capture = TickCapture::default();
        assert_eq!(
            observed.state_hash(),
            cleared.state_hash(),
            "state_hash must ignore ephemeral capture at tick {tick}"
        );
        assert_eq!(observed.audit(), cleared.audit(), "audit at tick {tick}");
        let frame_a = observed
            .snapshot_frame(tick, world_id, branch_id, tick)
            .unwrap();
        let frame_b = cleared
            .snapshot_frame(tick, world_id, branch_id, tick)
            .unwrap();
        assert_eq!(frame_a, frame_b, "snapshot frame at tick {tick}");
    }
    assert!(saw_signal, "broadcast EMIT should have been captured");
    assert!(saw_damage, "toxin damage should have been captured");

    // The next step starts from an empty capture: no stale records leak.
    step_checked(&mut cleared);
    assert!(cleared.tick_capture().signal_emits.is_empty());
    assert!(
        cleared
            .tick_capture()
            .damage
            .iter()
            .all(|damage| damage.tick == 9),
        "capture must not retain events from earlier ticks"
    );
}
