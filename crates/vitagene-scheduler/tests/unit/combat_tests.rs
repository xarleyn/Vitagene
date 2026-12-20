//! VIT-107 base attack/defense primitives, toxin excretion and dose-response.
//!
//! Covers PUNCTURE/DIGEST contact validation and exact costs/value flow,
//! REINFORCE mitigation/bounds/duration, material toxin excretion, local
//! Toxins dose-response with REPAIR mitigation, determinism and v2 snapshot
//! round-trip, plus legacy ruleset inertness.

#![allow(clippy::field_reassign_with_default)]

use super::*;
use vitagene_cell::{Cell, DeathCause};
use vitagene_chemistry::ChemistryConfig;
use vitagene_core::{CellId, Fx, GenomeId, Tick, Vec2};
use vitagene_genevm::ActionIntent;
use vitagene_metabolism::ResourceKind;
use vitagene_world::{FieldChannel, WorldConfig};

const PASSIVE_ASM: &str = "GENE Rest\n    HALT\nEND\n";
const STRIKE_ASM: &str = "GENE Break\n    LOAD R0, #0\n    PUNCTURE R0\nEND\n";
const BITE_ASM: &str = "GENE Feed\n    LOAD R1, #1\n    DIGEST R0, R1\nEND\n";
const STRIKE_BITE_ASM: &str =
    "GENE Break\n    LOAD R1, #1\n    LOAD R0, #0\n    PUNCTURE R0\n    DIGEST R0, R1\nEND\n";
const EXCRETE_ASM: &str =
    "GENE Excrete\n    LOAD R0, #1\n    EMIT TOXINS, R0\n    SILENCE Excrete\nEND\n";
const REINFORCE_QUARTER_ASM: &str =
    "GENE Guard\n    LOAD R0, 0.25\n    REINFORCE R0\n    SILENCE Guard\nEND\n";
const REINFORCE_FULL_ASM: &str =
    "GENE Guard\n    LOAD R0, #1\n    REINFORCE R0\n    SILENCE Guard\nEND\n";
const REINFORCE_OVER_ASM: &str =
    "GENE Guard\n    LOAD R0, #2\n    REINFORCE R0\n    SILENCE Guard\nEND\n";
const FIX_ASM: &str = "GENE Fix\n    LOAD R0, #1\n    REPAIR R0\n    SILENCE Fix\nEND\n";
const LEGACY_INERT_ASM: &str =
    "GENE Inert\n    LOAD R0, #1\n    REINFORCE R0\n    DIGEST R0, R0\n    PUNCTURE R0\nEND\n";

fn base_config() -> SimConfig {
    let mut config = SimConfig::default();
    config.initial_cells = 0;
    config.world = WorldConfig::new(8, 8, Fx::from_int(4)).with_chunk_size(8);
    config.light_uniform_raw = 0;
    config.nutrients_uniform_raw = 0;
    config.initial_fuel_raw_per_cell = 0;
    config.initial_detritus_raw_per_cell = 0;
    config.chemistry = ChemistryConfig::default();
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
    let genome = vitagene_genome::assemble(asm).expect("asm assembles");
    sim.genomes.intern_genome(&genome).expect("intern")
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

fn spawn_three(
    config: SimConfig,
    asm1: &str,
    asm2: &str,
    asm3: &str,
    p1: Vec2,
    p2: Vec2,
    p3: Vec2,
) -> (Simulation, CellId, CellId, CellId) {
    let mut sim = Simulation::from_asm(config, asm1).expect("sim builds");
    let g1 = sim.genomes().iter().next().expect("founder").0;
    let id1 = sim.spawn_cell_at(g1, p1).expect("spawn c1");
    let g2 = intern_asm(&mut sim, asm2);
    let id2 = sim.spawn_cell_at(g2, p2).expect("spawn c2");
    let g3 = intern_asm(&mut sim, asm3);
    let id3 = sim.spawn_cell_at(g3, p3).expect("spawn c3");
    (sim, id1, id2, id3)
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

#[test]
fn puncture_and_digest_require_contact_and_charge_exact_costs() {
    // Out of contact: both actions reject atomically with no contact/counter.
    for source in [STRIKE_ASM, BITE_ASM] {
        let (mut far, _attacker, far_target) = spawn_two(
            base_config(),
            source,
            PASSIVE_ASM,
            Vec2::new(Fx::from_int(1), Fx::from_int(1)),
            Vec2::new(Fx::from_int(6), Fx::from_int(6)),
        );
        step_checked(&mut far);
        step_checked(&mut far);
        assert!(far.tick_capture().contacts.is_empty());
        assert_eq!(far.counters().punctures, 0);
        assert_eq!(far.counters().digests, 0);
        assert_eq!(far.counters().unsupported_actions, 0);
        assert!(far.counters().action_rejected >= 1);
        assert_eq!(far.cells().get(far_target).unwrap().damage_raw, 0);
    }

    // PUNCTURE in contact: 8u cost to heat, half integrity damage.
    let (mut sim, attacker, target) = spawn_two(
        base_config(),
        STRIKE_ASM,
        PASSIVE_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        Vec2::new(Fx::from_int(3), Fx::from_int(2)),
    );
    step_checked(&mut sim);
    step_checked(&mut sim);
    let contact = sim.tick_capture().contacts[0];
    assert!(!contact.digest);
    assert_eq!(contact.source, attacker);
    assert_eq!(contact.target, target);
    assert_eq!(contact.damage_raw, Fx::HALF.raw());
    assert_eq!(contact.energy_received_raw, 0);
    assert_eq!(sim.counters().punctures, 1);
    assert_eq!(sim.counters().puncture_energy_spent_raw, 8 * 256);
    assert_eq!(sim.counters().unsupported_actions, 0);
    let cell = sim.cells().get(target).unwrap();
    assert_eq!(cell.damage_raw, Fx::HALF.raw());
    assert_eq!(cell.membrane_integrity_raw, Fx::HALF.raw());

    // DIGEST in contact: exact ADR-0014 transfer, damage and heat loss.
    let (mut sim, _attacker, target) = spawn_two(
        base_config(),
        BITE_ASM,
        PASSIVE_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        Vec2::new(Fx::from_int(3), Fx::from_int(2)),
    );
    let (mut control, _control_attacker, control_target) = spawn_two(
        base_config(),
        BITE_ASM,
        PASSIVE_ASM,
        Vec2::new(Fx::from_int(1), Fx::from_int(1)),
        Vec2::new(Fx::from_int(6), Fx::from_int(6)),
    );
    let matter_before = sim.audit().matter_total_raw;
    step_checked(&mut sim);
    step_checked(&mut sim);
    step_checked(&mut control);
    step_checked(&mut control);
    let contact = sim.tick_capture().contacts[0];
    assert!(contact.digest);
    assert_eq!(contact.damage_raw, Fx::from_int(1).raw() / 4);
    assert_eq!(contact.biomass_raw, 2 * 65_536);
    assert_eq!(contact.membrane_raw, 65_536);
    assert_eq!(contact.energy_received_raw, 144 * 256);
    assert_eq!(sim.counters().digests, 1);
    assert_eq!(sim.counters().digest_energy_spent_raw, 4 * 256);
    assert_eq!(sim.counters().unsupported_actions, 0);
    let target = sim.cells().get(target).unwrap();
    let control_target = control.cells().get(control_target).unwrap();
    assert_eq!(cell_pool(target, ResourceKind::Biomass), 6 * 65_536);
    assert_eq!(cell_pool(target, ResourceKind::Membrane), 3 * 65_536);
    assert_eq!(
        i64::from(control_target.energy_raw) - i64::from(target.energy_raw),
        192 * 256
    );
    assert_eq!(target.damage_raw, Fx::from_int(1).raw() / 4);
    assert_eq!(target.membrane_integrity_raw, Fx::from_int(1).raw() * 3 / 4);
    assert_eq!(sim.audit().matter_total_raw, matter_before);
}

#[test]
fn digest_heat_rounds_up_without_overflow_for_every_positive_divisor() {
    for divisor in [i32::MAX, 49_153, 49_152, 49_151, 5, 4, 1] {
        let mut config = base_config();
        config.combat.digest_heat_divisor = divisor;
        let extracted = i64::from(config.combat.digest_energy_raw);
        let (mut sim, _, _) = spawn_two(
            config,
            BITE_ASM,
            PASSIVE_ASM,
            Vec2::from_ints(2, 2),
            Vec2::from_ints(3, 2),
        );
        step_checked(&mut sim);
        step_checked(&mut sim);
        let contact = sim.tick_capture().contacts[0];
        assert!(contact.digest);
        let lost = (extracted + i64::from(divisor) - 1) / i64::from(divisor);
        assert_eq!(
            i64::from(contact.energy_received_raw),
            extracted - lost,
            "divisor={divisor}"
        );
        assert!(sim.audit().balanced);
    }
}

#[test]
fn puncture_kill_thresholds_and_reinforce_mitigation_bounds_and_duration() {
    // Two hits rupture the membrane and kill with MembraneRuptured.
    let (mut sim, _attacker, target) = spawn_two(
        base_config(),
        STRIKE_ASM,
        PASSIVE_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        Vec2::new(Fx::from_int(3), Fx::from_int(2)),
    );
    for _ in 0..4 {
        step_checked(&mut sim);
    }
    assert_eq!(sim.cells().len(), 1);
    assert_eq!(sim.counters().punctures, 2);
    assert_eq!(sim.counters().unsupported_actions, 0);
    assert!(sim.tick_capture().contacts[0].ruptured);
    let death = sim
        .tick_capture()
        .deaths
        .iter()
        .find(|d| d.cell_id == target.raw())
        .expect("death captured");
    assert_eq!(death.cause, DeathCause::MembraneRuptured);

    // Reinforced target (id 1) acts before attacker (id 2) on tick 2:
    // 0.25 protection mitigates 0.25 of the 0.5 puncture damage.
    let mut config = base_config();
    config.combat.reinforce_duration_ticks = 4;
    let (mut sim, target, attacker) = spawn_two(
        config,
        REINFORCE_QUARTER_ASM,
        STRIKE_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        Vec2::new(Fx::from_int(3), Fx::from_int(2)),
    );
    step_checked(&mut sim);
    step_checked(&mut sim);
    let contact = sim.tick_capture().contacts[0];
    assert_eq!(contact.source, attacker);
    assert_eq!(contact.mitigated_raw, Fx::from_int(1).raw() / 4);
    assert_eq!(contact.damage_raw, Fx::from_int(1).raw() / 4);
    let cell = sim.cells().get(target).unwrap();
    assert_eq!(cell.damage_raw, Fx::from_int(1).raw() / 4);
    assert_eq!(cell.membrane_integrity_raw, Fx::from_int(1).raw() * 3 / 4);
    assert_eq!(sim.counters().reinforces, 1);
    assert_eq!(
        sim.counters().damage_mitigated_raw,
        i64::from(Fx::from_int(1).raw() / 4)
    );
    assert_eq!(sim.counters().reinforce_energy_spent_raw, 512 + 128);
    assert_eq!(
        sim.reinforcement_of(target),
        None,
        "consumed protection removed"
    );
    let reinforcement = sim.tick_capture().reinforcements[0];
    assert_eq!(reinforcement.granted_raw, Fx::from_int(1).raw() / 4);
    assert_eq!(reinforcement.total_raw, Fx::from_int(1).raw() / 4);
    assert_eq!(reinforcement.expires_tick, 2 + 4);
    assert_eq!(sim.counters().unsupported_actions, 0);

    // Expiry duration: protection is active through expires-1 and gone at expiry.
    let mut config = base_config();
    config.combat.reinforce_duration_ticks = 4;
    let (mut sim, id) = spawn_one(
        config,
        REINFORCE_QUARTER_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(
        sim.reinforcement_of(id),
        Some((Fx::from_int(1).raw() / 4, Tick(6)))
    );
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.tick(), Tick(4));
    assert!(sim.reinforcement_of(id).is_some());
    step_checked(&mut sim);
    assert!(sim.reinforcement_of(id).is_some());
    step_checked(&mut sim);
    assert_eq!(sim.tick(), Tick(6));
    assert_eq!(sim.reinforcement_of(id), None);
    assert_eq!(sim.active_reinforcement_count(), 0);

    // Over-sized REINFORCE is clamped to the configured maximum and priced on
    // the granted amount.
    let (mut sim, id) = spawn_one(
        base_config(),
        REINFORCE_OVER_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(
        sim.reinforcement_of(id),
        Some((DEFAULT_REINFORCE_MAX_AMOUNT_RAW, Tick(122)))
    );
    assert_eq!(sim.counters().reinforce_energy_spent_raw, 1024);
    assert_eq!(
        sim.tick_capture().reinforcements[0].granted_raw,
        DEFAULT_REINFORCE_MAX_AMOUNT_RAW
    );
}

#[test]
fn toxin_excretion_moves_x_to_field_preserves_mass_and_charges_energy() {
    let mut config = base_config();
    config.combat.toxin_damage_per_q_tick_raw = 0;
    let (mut sim, id) = spawn_one(
        config.clone(),
        EXCRETE_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    grant_cell_pool(&mut sim, id, ResourceKind::Toxin, 65_536);
    step_checked(&mut sim);
    step_checked(&mut sim);
    let (fx, fy, _) = field_cell_coords(sim.world(), Vec2::new(Fx::from_int(2), Fx::from_int(2)));
    assert_eq!(
        cell_pool(sim.cells().get(id).unwrap(), ResourceKind::Toxin),
        0
    );
    assert_eq!(
        sim.world().get_field(FieldChannel::Toxins, fx, fy).raw(),
        65_536
    );
    assert_eq!(sim.counters().toxin_excretions, 1);
    assert_eq!(sim.counters().toxin_excreted_raw, 65_536);
    assert_eq!(sim.counters().toxin_excretion_energy_spent_raw, 768);
    assert_eq!(sim.counters().unsupported_actions, 0);
    let event = sim.tick_capture().excretions[0];
    assert_eq!(event.cell_id, id);
    assert_eq!(event.amount_raw, 65_536);
    assert_eq!(event.energy_spent_raw, 768);
    assert_eq!(sim.audit().matter_total_raw, sim.audit().matter_initial_raw);

    // Rejection with an empty X pool: no mass moves, no action cost charged.
    let (mut control, id2) = spawn_one(
        config,
        EXCRETE_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    step_checked(&mut control);
    step_checked(&mut control);
    assert_eq!(control.counters().toxin_excretions, 0);
    assert_eq!(control.counters().toxin_excretion_energy_spent_raw, 0);
    assert!(control.counters().action_rejected >= 1);
    assert_eq!(
        cell_pool(control.cells().get(id2).unwrap(), ResourceKind::Toxin),
        0
    );
    assert_eq!(
        control
            .world()
            .get_field(FieldChannel::Toxins, fx, fy)
            .raw(),
        0
    );
    assert_eq!(sim.heat_raw() - control.heat_raw(), 768);
}

#[test]
fn toxin_returned_by_unpaid_maintenance_affects_survivor_in_the_same_tick() {
    let mut config = base_config();
    config.world = WorldConfig::new(4, 4, Fx::from_int(4));
    config.combat.toxin_damage_per_q_tick_raw = 8192;
    let center = Vec2::from_ints(14, 14);
    let (mut sim, first, second) = spawn_two(config, PASSIVE_ASM, PASSIVE_ASM, center, center);
    grant_cell_pool(&mut sim, first, ResourceKind::Toxin, Fx::ONE_RAW);
    let debtor = sim.cells.get_mut(first).unwrap();
    sim.initial_energy_pool_raw -= i64::from(debtor.energy_raw);
    debtor.energy_raw = 0;
    assert_eq!(sim.world.field_total_raw(FieldChannel::Toxins), 0);
    assert!(sim.audit().balanced);
    step_checked(&mut sim);
    assert_eq!(sim.counters().deaths, 1);
    assert_eq!(sim.world.get_field(FieldChannel::Toxins, 3, 3), Fx::ONE);
    assert_eq!(sim.cells.get(second).unwrap().damage_raw, 8192);
    assert_eq!(sim.tick_capture().toxin_damage.len(), 1);
    assert_eq!(sim.tick_capture().toxin_damage[0].cell_id, second);
}

#[test]
fn toxin_dose_response_scales_with_concentration_and_kills_at_threshold() {
    let mut config = base_config();
    config.toxins_uniform_raw = 65_536; // 1q uniform
    config.combat.toxin_damage_per_q_tick_raw = 8192; // 1/8 integrity per tick
    let (mut sim, id) = spawn_one(
        config.clone(),
        PASSIVE_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    step_checked(&mut sim);
    let cell = sim.cells().get(id).unwrap();
    assert_eq!(cell.damage_raw, 8192);
    assert_eq!(cell.membrane_integrity_raw, 65_536 - 8192);
    assert_eq!(sim.counters().toxin_damage_raw, 8192);
    assert_eq!(sim.tick_capture().toxin_damage.len(), 1);
    for _ in 0..7 {
        step_checked(&mut sim);
    }
    assert_eq!(sim.tick(), Tick(8));
    assert!(sim.cells().is_empty());
    assert_eq!(sim.counters().deaths, 1);
    assert_eq!(sim.counters().toxin_damage_raw, 65_536);
    let death = sim.tick_capture().deaths[0];
    assert_eq!(death.cause, DeathCause::ToxinDamage);
    assert_eq!(
        sim.tick_capture().toxin_damage.last().unwrap().applied_raw,
        8192
    );

    // Half concentration halves the per-tick damage (linear dose-response).
    let mut half_config = config.clone();
    half_config.toxins_uniform_raw = 32_768;
    let (mut half, id) = spawn_one(
        half_config,
        PASSIVE_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    step_checked(&mut half);
    assert_eq!(half.cells().get(id).unwrap().damage_raw, 4096);
    assert_eq!(half.counters().toxin_damage_raw, 4096);

    // REPAIR removes accumulated toxin damage before the next dose.
    let mut repair_config = config;
    repair_config.toxins_uniform_raw = 65_536;
    repair_config.combat.toxin_damage_per_q_tick_raw = 4096;
    let (mut repair_sim, repair_id) = spawn_one(
        repair_config.clone(),
        FIX_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    let (mut control, control_id) = spawn_one(
        repair_config,
        PASSIVE_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    step_checked(&mut repair_sim);
    step_checked(&mut repair_sim);
    step_checked(&mut control);
    step_checked(&mut control);
    assert_eq!(repair_sim.cells().get(repair_id).unwrap().damage_raw, 4096);
    assert_eq!(control.cells().get(control_id).unwrap().damage_raw, 8192);
    assert!(repair_sim.counters().repairs >= 1);
    assert_eq!(repair_sim.counters().toxin_damage_raw, 8192);
}

#[test]
fn combat_snapshot_roundtrip_determinism_and_legacy_compatibility() {
    let mut config = base_config();
    config.combat.reinforce_duration_ticks = 20;
    config.combat.toxin_damage_per_q_tick_raw = 256;
    config.toxins_uniform_raw = 65_536;

    let build = |config: SimConfig| {
        let (mut sim, _id1, _id2, id3) = spawn_three(
            config,
            REINFORCE_FULL_ASM,
            STRIKE_BITE_ASM,
            EXCRETE_ASM,
            Vec2::new(Fx::from_int(2), Fx::from_int(2)),
            Vec2::new(Fx::from_int(3), Fx::from_int(2)),
            Vec2::new(Fx::from_int(6), Fx::from_int(2)),
        );
        grant_cell_pool(&mut sim, id3, ResourceKind::Toxin, 65_536);
        sim
    };

    let mut sim = build(config.clone());
    step_checked(&mut sim);
    step_checked(&mut sim);
    assert_eq!(sim.counters().punctures, 1);
    assert_eq!(sim.counters().digests, 1);
    assert_eq!(sim.counters().reinforces, 1);
    assert_eq!(sim.counters().toxin_excretions, 1);
    assert!(sim.counters().toxin_damage_raw > 0);
    assert!(sim.counters().damage_mitigated_raw > 0);
    let reinforced = sim
        .cells()
        .iter()
        .find_map(|cell| sim.reinforcement_of(cell.id).map(|state| (cell.id, state)));
    let (reinforced_id, state) = reinforced.expect("active reinforcement before snapshot");
    assert!(state.0 > 0);

    let expected_hash = sim.state_hash();
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    assert!(snapshot.world_config.combat.is_some());
    assert!(snapshot.scheduler.combat.is_some());
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), expected_hash);
    assert_eq!(restored.counters(), sim.counters());
    assert_eq!(restored.config().combat, sim.config().combat);
    assert_eq!(restored.reinforcement_of(reinforced_id), Some(state));
    assert_eq!(restored.audit(), sim.audit());

    let mut uninterrupted = sim;
    let mut continued = restored;
    for _ in 0..20 {
        step_checked(&mut uninterrupted);
        step_checked(&mut continued);
        assert_eq!(continued.state_hash(), uninterrupted.state_hash());
    }
    assert_eq!(continued.state_hash(), uninterrupted.state_hash());

    // Deterministic twin produces the same hash.
    let mut twin = build(config);
    step_checked(&mut twin);
    step_checked(&mut twin);
    assert_eq!(twin.state_hash(), expected_hash);

    // Legacy ruleset preserves inert PUNCTURE/DIGEST/REINFORCE and no toxin dose.
    let mut legacy = base_config();
    legacy.ruleset = Ruleset::Legacy;
    legacy.toxins_uniform_raw = 65_536;
    legacy.combat.toxin_damage_per_q_tick_raw = 8192;
    let (mut legacy_sim, id) = spawn_one(
        legacy,
        LEGACY_INERT_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    step_checked(&mut legacy_sim);
    step_checked(&mut legacy_sim);
    assert_eq!(legacy_sim.counters().unsupported_actions, 3);
    assert_eq!(legacy_sim.counters().punctures, 0);
    assert_eq!(legacy_sim.counters().digests, 0);
    assert_eq!(legacy_sim.counters().reinforces, 0);
    assert_eq!(legacy_sim.cells().get(id).unwrap().damage_raw, 0);
    assert_eq!(legacy_sim.reinforcement_of(id), None);
}

#[test]
fn contact_attack_conflict_cluster_is_order_independent_and_audits_balanced() {
    let build = || {
        let (sim, attacker_a, target, attacker_b) = spawn_three(
            base_config(),
            BITE_ASM,
            PASSIVE_ASM,
            BITE_ASM,
            Vec2::new(Fx::from_int(1), Fx::from_int(2)),
            Vec2::new(Fx::from_int(2), Fx::from_int(2)),
            Vec2::new(Fx::from_int(3), Fx::from_int(2)),
        );
        let tick = sim.tick();
        let attack_a = ActionEnvelope::new(
            tick,
            attacker_a,
            0,
            ActionIntent::Digest {
                target: 0,
                amount: 65_536,
            },
        );
        let attack_b = ActionEnvelope::new(
            tick,
            attacker_b,
            0,
            ActionIntent::Digest {
                target: 0,
                amount: 65_536,
            },
        );
        (sim, attacker_a, target, attacker_b, attack_a, attack_b)
    };
    let (mut first, a1, target, a2, e1, e2) = build();
    let (mut second, _, _, _, _, _) = build();
    first
        .resolve_action_envelopes(&[e1.clone(), e2.clone()])
        .unwrap();
    second.resolve_action_envelopes(&[e2, e1]).unwrap();
    assert_eq!(first.state_hash(), second.state_hash());
    assert_eq!(first.audit(), second.audit());
    assert!(first.audit().balanced);
    assert_eq!(first.counters().digests, 2);
    assert_eq!(first.counters().action_rejected, 0);
    let target_cell = first.cells().get(target).unwrap();
    assert_eq!(target_cell.damage_raw, Fx::ONE.raw() / 2);
    assert!(target_cell.energy_raw >= 0);
    assert!(cell_pool(target_cell, ResourceKind::Biomass) >= 0);
    assert!(cell_pool(target_cell, ResourceKind::Membrane) >= 0);
    let source_a = first.cells().get(a1).unwrap();
    let source_b = first.cells().get(a2).unwrap();
    assert_eq!(
        cell_pool(source_a, ResourceKind::Biomass) + cell_pool(source_b, ResourceKind::Biomass),
        16 * 65_536 + 4 * 65_536,
        "both attackers together receive exactly the target biomass debit"
    );
    assert!(first.reservation_ledger().is_empty());
    assert!(first.reservation_ledger().settled_count() > 0);
    assert_eq!(first.reservation_ledger().released_count(), 0);
}

#[test]
fn attack_on_dead_target_is_rejected_without_spend_or_partial_mutation() {
    let (mut sim, attacker, target) = spawn_two(
        base_config(),
        STRIKE_ASM,
        PASSIVE_ASM,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        Vec2::new(Fx::from_int(3), Fx::from_int(2)),
    );
    let outcome = sim
        .kill_cell(target, DeathCause::Environmental)
        .unwrap()
        .expect("target killed");
    assert!(outcome.is_conserved());
    let heat_before = sim.heat_raw();
    let energy_before = sim.cells().get(attacker).unwrap().energy_raw;
    let rejects_before = sim.counters().action_rejected;
    let envelope = ActionEnvelope::new(
        sim.tick(),
        attacker,
        0,
        ActionIntent::Puncture { target: 0 },
    );
    sim.resolve_action_envelopes(&[envelope]).unwrap();
    assert_eq!(sim.counters().punctures, 0);
    assert_eq!(sim.heat_raw(), heat_before);
    assert_eq!(sim.cells().get(attacker).unwrap().energy_raw, energy_before);
    assert_eq!(sim.counters().action_rejected, rejects_before + 1);
    assert!(sim.tick_capture().contacts.is_empty());
    assert!(sim.reservation_ledger().is_empty());
    assert!(sim.audit().balanced);
}
