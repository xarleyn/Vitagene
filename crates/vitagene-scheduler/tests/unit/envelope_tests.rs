//! VIT-87 / ADR-0013 functional cell-envelope tests: growth, maintenance,
//! starvation decay, diffusion penalty, protection, repair, conservative
//! death, determinism/replay, snapshot v2 extension and legacy compatibility.

#![allow(clippy::field_reassign_with_default)]

use super::*;
use crate::replay::{ReplayRunOptions, ruleset_hash_for_config, run_replay};
use vitagene_cell::units::{q_raw, q_to_raw, u_raw, u_to_raw};
use vitagene_cell::{DeathCause, PhenotypeMechanicsConfig, Q16_ONE_RAW};
use vitagene_core::{CellId, Fx, Tick};
use vitagene_genevm::ActionIntent;
use vitagene_genome::PhenotypeV1;
use vitagene_protocol::WorldId;
use vitagene_replay::StateHashCheck;
use vitagene_world::FieldChannel;

const TEST_WORLD: WorldId = WorldId::from_bytes(*b"vitagene-vit87-t");
const IDLE_ASM: &str = "GENE Idle\n    HALT\nEND\n";

fn hex_bytes(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn asm_with_wall(wall_thickness: u16) -> String {
    let phenotype = PhenotypeV1 {
        wall_thickness,
        ..PhenotypeV1::default()
    };
    let cassette = phenotype.encode_cassette();
    format!(
        "NONCODING {}\nGENE Wall\n    HALT\nEND\n",
        hex_bytes(&cassette)
    )
}

fn test_config() -> SimConfig {
    let mut config = SimConfig {
        initial_cells: 1,
        max_cells: 16,
        seed: 42,
        world: vitagene_world::WorldConfig::new(8, 8, Fx::ONE).with_chunk_size(8),
        light_uniform_raw: 0,
        nutrients_uniform_raw: 24 * 65_536,
        toxins_uniform_raw: 0,
        initial_fuel_raw_per_cell: 0,
        initial_detritus_raw_per_cell: 0,
        ..SimConfig::default()
    };
    config.cell.initial_energy_raw = u_raw(4000);
    // Isolate wall/basal energy accounting: no VM fuel noise.
    config.vm.gene_activation_base_cost = 0;
    config.vm.fault_cost = 0;
    config.vm.costs = [0; 64];
    config
}

fn new_wall_sim(wall_thickness: u16, config: SimConfig) -> (Simulation, CellId) {
    let sim = Simulation::from_asm(config, &asm_with_wall(wall_thickness)).unwrap();
    let id = sim.cells().iter().next().expect("founder cell").id;
    (sim, id)
}

fn step_checked(sim: &mut Simulation) {
    sim.step().unwrap();
    let audit = sim.audit();
    assert!(
        audit.balanced,
        "audit unbalanced at tick {}: matter_residual={} energy_residual={} heat={} pool={}",
        sim.tick().get(),
        audit.matter_residual_raw,
        audit.energy_residual_raw,
        audit.heat_raw,
        audit.energy_pool_raw
    );
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
}

fn run_checked(sim: &mut Simulation, ticks: u64) {
    for _ in 0..ticks {
        step_checked(sim);
    }
}

/// Re-baselines the conservation ledger after an intentional test-only
/// mutation of authoritative state (simulation internals only).
fn rebaseline(sim: &mut Simulation) {
    sim.weighted_matter_sum = sim.recompute_weighted_matter_sum();
    let audit = sim.audit();
    sim.initial_matter_raw =
        audit.matter_total_raw + sim.matter_decay_sink_raw - sim.external_matter_input_raw;
    sim.initial_energy_pool_raw =
        audit.energy_pool_raw + sim.heat_raw - sim.external_energy_input_raw;
    assert!(sim.audit().balanced);
}

fn set_cell_energy(sim: &mut Simulation, id: CellId, new_energy_raw: i32) {
    let old = sim.cells.get(id).unwrap().energy_raw;
    let delta = i64::from(new_energy_raw) - i64::from(old);
    sim.cells.get_mut(id).unwrap().energy_raw = new_energy_raw;
    sim.initial_energy_pool_raw += delta;
    assert!(sim.audit().balanced);
}

fn build_wall_to(sim: &mut Simulation, target_q16: i32) {
    let mut attempts = 0;
    while sim
        .cells
        .iter()
        .next()
        .is_some_and(|cell| cell.envelope_q16 < target_q16)
    {
        step_checked(sim);
        attempts += 1;
        assert!(attempts < 128, "wall should reach target in bounded ticks");
    }
}

#[test]
fn growth_builds_wall_conservatively_and_waits_for_membrane_material() {
    let (mut sim, id) = new_wall_sim(u16::MAX, test_config());
    let initial_m = sim.cells().get(id).unwrap().m_raw;
    assert_eq!(sim.cells().get(id).unwrap().envelope_q16, 0);
    assert_eq!(
        sim.cells().get(id).unwrap().envelope_integrity_q16,
        Q16_ONE_RAW
    );
    assert!(!sim.cells().get(id).unwrap().phenotype_maintained);

    step_checked(&mut sim);
    assert_eq!(sim.cells().get(id).unwrap().envelope_q16, 0);
    run_checked(&mut sim, 5); // tick 6 = first metabolic tick
    let cell = sim.cells().get(id).unwrap().clone();
    assert_eq!(cell.envelope_q16, 4096);
    assert_eq!(cell.envelope_integrity_q16, Q16_ONE_RAW);
    assert!(cell.phenotype_maintained);
    assert_eq!(cell.m_raw, initial_m - 16_384);
    assert_eq!(sim.counters().envelope_build_energy_spent_raw, 1_024);
    assert_eq!(sim.counters().envelope_maint_paid_raw, 0);

    run_checked(&mut sim, 90); // tick 96 = 16th metabolic tick
    let cell = sim.cells().get(id).unwrap().clone();
    assert_eq!(cell.envelope_q16, Q16_ONE_RAW);
    assert_eq!(cell.m_raw, 0);
    assert_eq!(sim.counters().envelope_build_energy_spent_raw, u_to_raw(64));
    assert!(sim.counters().envelope_maint_paid_raw > 0);
    assert_eq!(sim.counters().envelope_maint_unpaid_ticks, 0);
    assert!(sim.phenotype_extension_active());
    let audit = sim.audit();
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
    assert_eq!(
        audit.matter_cells_raw,
        sim.cells().total_matter_raw_with(&sim.config().phenotype)
    );
    assert!(
        audit.matter_by_resource[vitagene_metabolism::ResourceKind::Membrane.index()]
            >= sim
                .cells()
                .get(id)
                .unwrap()
                .envelope_mass_raw(&sim.config().phenotype)
    );

    // Insufficient membrane material delays growth honestly (no free wall).
    let mut config = test_config();
    config.cell.initial_membrane_raw = q_raw(1);
    let (mut limited, id) = new_wall_sim(u16::MAX, config);
    run_checked(&mut limited, 60);
    let cell = limited.cells().get(id).unwrap().clone();
    assert_eq!(cell.envelope_q16, Q16_ONE_RAW / 4);
    assert_eq!(cell.m_raw, 0);
    assert_eq!(limited.counters().envelope_build_energy_spent_raw, 4_096);
    let audit = limited.audit();
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
}

#[test]
fn energy_limited_growth_takes_partial_step_then_waits_without_free_wall() {
    let mut config = test_config();
    config.cell.maintenance_cost_raw = 0;
    config.phenotype.envelope_build_energy_per_full_raw = u_to_raw(1_000_000);
    let (mut sim, id) = new_wall_sim(u16::MAX, config.clone());
    step_checked(&mut sim);
    run_checked(&mut sim, 5); // tick 6: first metabolic/build tick
    let cell = sim.cells().get(id).unwrap().clone();
    assert!(cell.envelope_q16 > 0 && cell.envelope_q16 < 4096);
    let built = cell.envelope_q16;
    let expected_cost = i64::try_from(config.phenotype.envelope_build_cost_raw(built)).unwrap();
    assert!(expected_cost > 0);
    assert_eq!(
        sim.counters().envelope_build_energy_spent_raw,
        expected_cost
    );
    assert_eq!(
        i64::from(cell.m_raw),
        q_to_raw(4) - config.phenotype.envelope_mass_raw(built)
    );
    assert!(cell.energy_raw > 0);
    assert!(cell.phenotype_maintained);
    let audit = sim.audit();
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);

    // Remaining energy is below the minimum 1-raw-thickness step cost, so the
    // wall waits instead of taking a free step or overdrawing energy.
    run_checked(&mut sim, 6); // tick 12: next metabolic tick
    let cell = sim.cells().get(id).unwrap().clone();
    assert_eq!(cell.envelope_q16, built);
    assert!(cell.energy_raw > 0);
    assert_eq!(
        sim.counters().envelope_build_energy_spent_raw,
        expected_cost
    );
    let audit = sim.audit();
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
}

#[test]
fn wall_maintenance_charges_heat_and_starvation_degrades_conservatively() {
    let (mut sim, id) = new_wall_sim(32_768, test_config());
    build_wall_to(&mut sim, 32_768);
    let cell = sim.cells().get(id).unwrap().clone();
    assert_eq!(cell.envelope_q16, 32_768);
    assert_eq!(cell.envelope_integrity_q16, Q16_ONE_RAW);
    assert_eq!(sim.tick().get(), 48);
    // At tick 48 the wall was just completed after maintenance was charged.
    // Measure one full metabolic interval with a completed wall.
    let energy_before = sim.cells().get(id).unwrap().energy_raw;
    let maint_before = sim.counters().envelope_maint_paid_raw;
    let heat_before = sim.heat_raw();
    let paid_before = sim.counters().maintenance_paid_raw;
    run_checked(&mut sim, 6); // ticks 49..54; tick 54 metabolic
    let expected_wall_cost = i64::try_from(
        test_config()
            .phenotype
            .envelope_maintenance_cost_raw(32_768),
    )
    .unwrap();
    let energy_after = sim.cells().get(id).unwrap().energy_raw;
    let basal_per_tick = i64::from(test_config().cell.maintenance_cost_raw);
    let basal_total = 6 * basal_per_tick;
    assert_eq!(expected_wall_cost, 640);
    assert_eq!(
        i64::from(energy_before) - i64::from(energy_after),
        basal_total + expected_wall_cost
    );
    assert_eq!(
        sim.counters().envelope_maint_paid_raw - maint_before,
        expected_wall_cost
    );
    assert_eq!(
        sim.heat_raw() - heat_before,
        basal_total + expected_wall_cost
    );
    assert_eq!(
        sim.counters().maintenance_paid_raw - paid_before,
        basal_total
    );
    assert!(sim.cells().get(id).unwrap().phenotype_maintained);
    assert_eq!(sim.counters().envelope_maint_unpaid_ticks, 0);
    let audit = sim.audit();
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);

    // Starvation: make energy insufficient for wall maintenance at tick 54
    // (520 raw < 640) but enough for basal maintenance (256 raw).
    let (mut starved, id) = new_wall_sim(32_768, test_config());
    build_wall_to(&mut starved, 32_768);
    set_cell_energy(&mut starved, id, 1_800);
    run_checked(&mut starved, 5); // ticks 49..53: energy becomes 520
    let cell = starved.cells().get(id).unwrap().clone();
    assert_eq!(cell.energy_raw, 520);
    assert_eq!(cell.envelope_q16, 32_768);
    assert_eq!(cell.envelope_integrity_q16, Q16_ONE_RAW);
    let build_before = starved.counters().envelope_build_energy_spent_raw;
    step_checked(&mut starved); // tick 54: unpaid maintenance + decay + basal
    let cell = starved.cells().get(id).unwrap().clone();
    let expected_release = test_config().phenotype.envelope_mass_raw(32_768)
        - test_config().phenotype.envelope_mass_raw(32_768 - 1_024);
    assert_eq!(cell.envelope_q16, 32_768 - 1_024);
    assert_eq!(cell.envelope_integrity_q16, Q16_ONE_RAW - 1_024);
    assert_eq!(cell.d_raw, expected_release as i32);
    assert!(!cell.phenotype_maintained);
    assert_eq!(cell.energy_raw, 520 - 256);
    assert_eq!(starved.counters().envelope_maint_unpaid_ticks, 1);
    assert_eq!(starved.counters().envelope_thickness_degraded_q16, 1_024);
    assert_eq!(
        starved.counters().envelope_build_energy_spent_raw,
        build_before
    );
    let audit = starved.audit();
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);

    // Excess decay release beyond cell D capacity spills into local detritus.
    let config = test_config();
    let max_d = config.metabolism.max_detritus_raw;
    let (mut spill, id) = new_wall_sim(32_768, config.clone());
    build_wall_to(&mut spill, 32_768);
    let pos = spill.cells().get(id).unwrap().position;
    let (fx, fy, index) = field_cell_coords(spill.world(), pos);
    let _ = (fx, fy);
    {
        let cell = spill.cells.get_mut(id).unwrap();
        cell.d_raw = i32::try_from(max_d - 100).unwrap();
    }
    rebaseline(&mut spill);
    set_cell_energy(&mut spill, id, 1_800);
    run_checked(&mut spill, 5);
    let detritus_before = spill.organic_detritus[index];
    step_checked(&mut spill);
    let release = test_config().phenotype.envelope_mass_raw(32_768)
        - test_config().phenotype.envelope_mass_raw(32_768 - 1_024);
    let cell = spill.cells().get(id).unwrap().clone();
    assert_eq!(i64::from(cell.d_raw), max_d);
    assert_eq!(
        spill.organic_detritus[index] - detritus_before,
        release - 100
    );
    let audit = spill.audit();
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
}

#[test]
fn diffusion_penalty_scales_nutrient_and_toxin_absorption_for_walls() {
    let expected_requested = q_to_raw(2); // 2q in raw matter
    let (mut wall_sim, id) = new_wall_sim(32_768, test_config());
    build_wall_to(&mut wall_sim, 32_768);
    let tick = wall_sim.tick();
    wall_sim
        .pending_metabolic
        .entry(id)
        .or_default()
        .push(ActionEnvelope::new(
            tick,
            id,
            0,
            ActionIntent::Absorb {
                channel: 0,
                amount: i32::try_from(expected_requested).unwrap(),
            },
        ));
    run_checked(&mut wall_sim, 6); // tick 54 applies pending ABSORB
    let expected_scaled = test_config()
        .phenotype
        .scale_absorb_amount_raw(i32::try_from(expected_requested).unwrap(), 32_768);
    assert!(expected_scaled < expected_requested as i32);
    assert_eq!(wall_sim.cells().get(id).unwrap().n_raw, expected_scaled);
    assert_eq!(wall_sim.audit().matter_residual_raw, 0);
    assert_eq!(wall_sim.audit().energy_residual_raw, 0);

    // No wall (neutral locus) absorbs the full request.
    let (mut legacy_wall, id) = new_wall_sim(0, test_config());
    let tick = legacy_wall.tick();
    legacy_wall
        .pending_metabolic
        .entry(id)
        .or_default()
        .push(ActionEnvelope::new(
            tick,
            id,
            0,
            ActionIntent::Absorb {
                channel: 0,
                amount: i32::try_from(expected_requested).unwrap(),
            },
        ));
    run_checked(&mut legacy_wall, 6);
    assert_eq!(
        legacy_wall.cells().get(id).unwrap().n_raw as i64,
        expected_requested
    );

    // Toxin channel X is a material absorption channel and is scaled too.
    let mut config = test_config();
    config.toxins_uniform_raw = 24 * 65_536;
    config.combat.toxin_damage_per_q_tick_raw = 0;
    let (mut toxin_sim, id) = new_wall_sim(32_768, config);
    build_wall_to(&mut toxin_sim, 32_768);
    let tick = toxin_sim.tick();
    toxin_sim
        .pending_metabolic
        .entry(id)
        .or_default()
        .push(ActionEnvelope::new(
            tick,
            id,
            0,
            ActionIntent::Absorb {
                channel: 5,
                amount: i32::try_from(q_to_raw(1)).unwrap(),
            },
        ));
    run_checked(&mut toxin_sim, 6);
    let expected_x = test_config()
        .phenotype
        .scale_absorb_amount_raw(i32::try_from(q_to_raw(1)).unwrap(), 32_768);
    assert!(expected_x < i32::try_from(q_to_raw(1)).unwrap());
    assert_eq!(toxin_sim.cells().get(id).unwrap().x_raw, expected_x);
    let audit = toxin_sim.audit();
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
}

#[test]
fn wall_protection_absorbs_damage_then_repair_restores_wall_and_cell() {
    let (mut sim, id) = new_wall_sim(32_768, test_config());
    build_wall_to(&mut sim, 32_768);
    let pos = sim.cells().get(id).unwrap().position;
    let (fx, fy, _) = field_cell_coords(sim.world(), pos);
    let local_toxin = 16 * 65_536i32;
    sim.world
        .set_field(FieldChannel::Toxins, fx, fy, Fx::from_raw(local_toxin));
    rebaseline(&mut sim);
    let local_sample = sim
        .world
        .sample_field(FieldChannel::Toxins, pos)
        .raw()
        .max(0);
    let dose = i64::from(local_sample)
        * i64::from(test_config().combat.toxin_damage_per_q_tick_raw)
        / 65_536;
    let expected_residual = test_config()
        .phenotype
        .protection_residual_raw(dose, 32_768);
    step_checked(&mut sim); // tick 49 toxin dose phase
    let cell = sim.cells().get(id).unwrap().clone();
    assert!(expected_residual > 0);
    assert_eq!(
        cell.envelope_integrity_q16,
        Q16_ONE_RAW - i32::try_from(expected_residual).unwrap()
    );
    assert_eq!(cell.damage_raw, 0);
    assert_eq!(cell.membrane_integrity_raw, 65_536);

    // Set up wall + cell damage and verify REPAIR ordering/cost/heat.
    {
        let cell = sim.cells.get_mut(id).unwrap();
        cell.envelope_integrity_q16 = Q16_ONE_RAW - 1_000;
        cell.apply_damage(500).unwrap();
    }
    let energy_before = sim.cells().get(id).unwrap().energy_raw;
    let heat_before = sim.heat_raw();
    let rejected_before = sim.counters().action_rejected;
    sim.resolve_action_envelopes(&[ActionEnvelope::new(
        sim.tick(),
        id,
        0,
        ActionIntent::Repair { amount: 800 },
    )])
    .unwrap();
    let cost1 = test_config().cell.repair_cost_raw(800);
    let cell = sim.cells().get(id).unwrap().clone();
    assert_eq!(cell.envelope_integrity_q16, Q16_ONE_RAW - 200);
    assert_eq!(cell.damage_raw, 500);
    assert_eq!(i64::from(cell.energy_raw), i64::from(energy_before) - cost1);
    assert_eq!(sim.heat_raw() - heat_before, cost1);
    assert_eq!(sim.counters().repairs, 1);
    assert_eq!(sim.counters().repair_energy_spent_raw, cost1);
    assert_eq!(sim.counters().envelope_repair_energy_spent_raw, cost1);
    assert_eq!(sim.counters().action_rejected, rejected_before);
    assert!(sim.audit().balanced);

    let energy_before = sim.cells().get(id).unwrap().energy_raw;
    let heat_before = sim.heat_raw();
    sim.resolve_action_envelopes(&[ActionEnvelope::new(
        sim.tick(),
        id,
        0,
        ActionIntent::Repair { amount: 5_000 },
    )])
    .unwrap();
    let cost2 = test_config().cell.repair_cost_raw(700);
    let envelope_share = cost2.min(test_config().cell.repair_cost_raw(200));
    let cell = sim.cells().get(id).unwrap().clone();
    assert_eq!(cell.envelope_integrity_q16, Q16_ONE_RAW);
    assert_eq!(cell.damage_raw, 0);
    assert_eq!(cell.membrane_integrity_raw, 65_536);
    assert_eq!(i64::from(cell.energy_raw), i64::from(energy_before) - cost2);
    assert_eq!(sim.heat_raw() - heat_before, cost2);
    assert_eq!(sim.counters().repairs, 2);
    assert_eq!(sim.counters().repair_energy_spent_raw, cost1 + cost2);
    assert_eq!(
        sim.counters().envelope_repair_energy_spent_raw,
        cost1 + envelope_share
    );
    assert!(sim.audit().balanced);

    // REPAIR on undamaged wall/cell is rejected without cost.
    let energy_before = sim.cells().get(id).unwrap().energy_raw;
    let heat_before = sim.heat_raw();
    let rejected_before = sim.counters().action_rejected;
    sim.resolve_action_envelopes(&[ActionEnvelope::new(
        sim.tick(),
        id,
        0,
        ActionIntent::Repair { amount: 100 },
    )])
    .unwrap();
    assert_eq!(sim.cells().get(id).unwrap().energy_raw, energy_before);
    assert_eq!(sim.heat_raw(), heat_before);
    assert_eq!(sim.counters().action_rejected, rejected_before + 1);

    // Breached wall passes residual damage to the cell.
    {
        let cell = sim.cells.get_mut(id).unwrap();
        cell.envelope_integrity_q16 = 50;
    }
    sim.world
        .set_field(FieldChannel::Toxins, fx, fy, Fx::from_raw(local_toxin));
    rebaseline(&mut sim);
    let breached_residual = test_config()
        .phenotype
        .protection_residual_raw(dose, (32_768 * 50 / Q16_ONE_RAW as i64) as i32);
    assert!(breached_residual > 50);
    step_checked(&mut sim);
    let cell = sim.cells().get(id).unwrap().clone();
    assert_eq!(cell.envelope_integrity_q16, 0);
    assert_eq!(
        cell.damage_raw,
        i32::try_from(breached_residual - 50).unwrap()
    );
    assert_eq!(
        cell.membrane_integrity_raw,
        65_536 - i32::try_from(breached_residual - 50).unwrap()
    );
    let audit = sim.audit();
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
}

#[test]
fn death_with_wall_releases_matter_and_energy_exactly() {
    let (mut sim, id) = new_wall_sim(32_768, test_config());
    build_wall_to(&mut sim, 32_768);
    let phenotype = test_config().phenotype;
    let cell_before = sim.cells().get(id).unwrap().clone();
    let wall_mass = cell_before.envelope_mass_raw(&phenotype);
    assert!(wall_mass > 0);
    let matter_before = cell_before.total_matter_raw_with(&phenotype);
    let pos = cell_before.position;
    let (fx, fy, index) = field_cell_coords(sim.world(), pos);
    let _ = (fx, fy);
    let detritus_before = sim.organic_detritus[index];
    let heat_before = sim.heat_raw();
    let outcome = sim
        .kill_cell(id, DeathCause::Environmental)
        .unwrap()
        .expect("live walled cell dies");
    assert_eq!(outcome.matter_in_raw, matter_before);
    assert_eq!(outcome.matter_out_raw, outcome.matter_in_raw);
    assert_eq!(
        outcome.to_detritus_q,
        sim.organic_detritus[index] - detritus_before
    );
    assert!(outcome.to_detritus_q >= wall_mass);
    assert!(outcome.is_matter_conserved());
    assert_eq!(sim.heat_raw() - heat_before, outcome.heat_raw);
    let audit = sim.audit();
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
    assert_eq!(audit.live_cells, 0);
    assert!(
        sim.kill_cell(id, DeathCause::Environmental)
            .unwrap()
            .is_none()
    );

    // Damaged wall integrity does not change the conservative release.
    let (mut damaged, id) = new_wall_sim(32_768, test_config());
    build_wall_to(&mut damaged, 32_768);
    damaged.cells.get_mut(id).unwrap().envelope_integrity_q16 = Q16_ONE_RAW / 2;
    let outcome = damaged
        .kill_cell(id, DeathCause::Environmental)
        .unwrap()
        .expect("damaged wall cell dies");
    assert!(outcome.is_matter_conserved());
    let audit = damaged.audit();
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);

    // Pipeline death (unpaid basal maintenance) with a wall returns it too.
    let (mut starved, id) = new_wall_sim(32_768, test_config());
    build_wall_to(&mut starved, 32_768);
    let wall_mass = starved
        .cells()
        .get(id)
        .unwrap()
        .envelope_mass_raw(&phenotype);
    let pos = starved.cells().get(id).unwrap().position;
    let (_, _, index) = field_cell_coords(starved.world(), pos);
    {
        let cell = starved.cells.get_mut(id).unwrap();
        cell.envelope_integrity_q16 = Q16_ONE_RAW / 2;
    }
    set_cell_energy(&mut starved, id, 1);
    let detritus_before = starved.organic_detritus[index];
    step_checked(&mut starved);
    assert!(starved.cells().get(id).is_none());
    assert_eq!(starved.counters().deaths, 1);
    assert!(starved.organic_detritus[index] - detritus_before >= wall_mass);
    let audit = starved.audit();
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
}

#[test]
fn stress_population_with_walls_stays_audited_through_deaths() {
    let mut config = test_config();
    config.initial_cells = 3;
    config.max_cells = 16;
    let mut sim = Simulation::from_asm(config, &asm_with_wall(16_384)).unwrap();
    let mut deaths = 0u64;
    for _ in 0..24 {
        step_checked(&mut sim);
        deaths = deaths.max(sim.counters().deaths);
    }
    assert_eq!(deaths, 0);
    sim.world
        .fill_field(FieldChannel::Toxins, Fx::from_raw(32 * 65_536));
    rebaseline(&mut sim);
    for _ in 0..60 {
        step_checked(&mut sim);
        deaths = deaths.max(sim.counters().deaths);
    }
    assert!(
        deaths > 0,
        "toxin stress should kill at least one walled cell"
    );
    assert!(sim.counters().envelope_build_energy_spent_raw > 0);
    let audit = sim.audit();
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
}

#[test]
fn legacy_world_without_phn1_omits_extension_and_keeps_behavior() {
    let mut sim = Simulation::from_asm(test_config(), IDLE_ASM).unwrap();
    let id = sim.cells().iter().next().unwrap().id;
    run_checked(&mut sim, 120);
    let cell = sim.cells().get(id).unwrap().clone();
    assert_eq!(cell.envelope_q16, 0);
    assert_eq!(cell.envelope_integrity_q16, Q16_ONE_RAW);
    assert!(cell.phenotype_maintained);
    let counts = sim.counters().clone();
    assert_eq!(counts.envelope_build_energy_spent_raw, 0);
    assert_eq!(counts.envelope_maint_paid_raw, 0);
    assert_eq!(counts.envelope_maint_unpaid_ticks, 0);
    assert_eq!(counts.envelope_thickness_degraded_q16, 0);
    assert_eq!(counts.envelope_repair_energy_spent_raw, 0);
    assert!(!sim.phenotype_extension_active());
    let snapshot = sim.to_snapshot_v2(TEST_WORLD).unwrap();
    assert!(snapshot.world_config.phenotype.is_none());
    assert!(snapshot.scheduler.phenotype.is_none());
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), sim.state_hash());
    assert!(restored.audit().balanced);

    // A default-config genome without PHN1 keeps working identically and
    // never activates the phenotype extension.
    let mut legacy = Simulation::from_asm(
        SimConfig {
            initial_cells: 1,
            max_cells: 16,
            ..SimConfig::default()
        },
        IDLE_ASM,
    )
    .unwrap();
    let (genome_id, _) = legacy.genomes().iter().next().unwrap();
    assert_eq!(
        legacy.genomes().get(genome_id).unwrap().phenotype(),
        vitagene_genome::PhenotypeV1::default()
    );
    for _ in 0..60 {
        step_checked(&mut legacy);
    }
    assert!(!legacy.phenotype_extension_active());
    assert!(legacy.audit().balanced);
    assert!(
        legacy
            .cells()
            .iter()
            .all(|cell| { cell.envelope_q16 == 0 && cell.envelope_integrity_q16 == Q16_ONE_RAW })
    );
    assert!(
        legacy
            .to_snapshot_v2(TEST_WORLD)
            .unwrap()
            .scheduler
            .phenotype
            .is_none()
    );
}

#[test]
fn walled_world_is_deterministic_restorable_and_replayable() {
    let config = test_config();
    let asm = asm_with_wall(32_768);
    let mut a = Simulation::from_asm(config.clone(), &asm).unwrap();
    let mut b = Simulation::from_asm(config.clone(), &asm).unwrap();
    for tick in 0..60 {
        if tick > 0 {
            step_checked(&mut a);
            step_checked(&mut b);
        }
        assert_eq!(a.state_hash(), b.state_hash(), "tick {tick} diverged");
    }
    assert!(a.phenotype_extension_active());
    assert!(a.counters().envelope_build_energy_spent_raw > 0);

    let snapshot = a.to_snapshot_v2(TEST_WORLD).unwrap();
    assert!(snapshot.world_config.phenotype.is_none());
    assert!(snapshot.scheduler.phenotype.is_some());
    let encoded = snapshot.scheduler.encode_payload().unwrap();
    assert_eq!(
        vitagene_protocol::snapshot_v2::SchedulerStateV2::decode_payload(&encoded).unwrap(),
        snapshot.scheduler
    );
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), a.state_hash());
    assert_eq!(restored.counters(), a.counters());
    for (orig, copy) in a.cells().iter().zip(restored.cells().iter()) {
        assert_eq!(orig.id, copy.id);
        assert_eq!(orig.envelope_q16, copy.envelope_q16);
        assert_eq!(orig.envelope_integrity_q16, copy.envelope_integrity_q16);
        assert_eq!(orig.phenotype_maintained, copy.phenotype_maintained);
    }
    for _ in 0..60 {
        step_checked(&mut a);
        step_checked(&mut restored);
        assert_eq!(restored.state_hash(), a.state_hash());
        assert_eq!(restored.counters(), a.counters());
    }

    // Replay from the genesis journal reproduces the PHN1 walled trajectory.
    let mut continuous = Simulation::from_asm(config.clone(), &asm).unwrap();
    let mut checks = Vec::new();
    for tick in 1..=24 {
        continuous.step().unwrap();
        if tick % 6 == 0 {
            checks.push(StateHashCheck::new(
                continuous.tick(),
                continuous.state_hash(),
            ));
        }
    }
    let journal = continuous.replay_log().clone();
    let mut replay = Simulation::from_asm(config, &asm).unwrap();
    let outcome = run_replay(
        &mut replay,
        &journal,
        ReplayRunOptions {
            end_tick: Some(Tick(24)),
            hash_interval_ticks: 6,
            expected_checks: checks,
            expected_interval_ticks: Some(6),
            compatibility: None,
        },
    )
    .unwrap();
    assert!(outcome.report.compatible, "{:?}", outcome.report);
    assert_eq!(replay.state_hash(), continuous.state_hash());
    assert_eq!(replay.counters(), continuous.counters());
}

#[test]
fn phenotype_config_fingerprint_validation_and_snapshot_roundtrip() {
    let base_hash = ruleset_hash_for_config(&test_config(), TEST_WORLD).unwrap();
    assert_eq!(
        base_hash,
        ruleset_hash_for_config(&test_config(), TEST_WORLD).unwrap()
    );
    let mutations: [fn(&mut PhenotypeMechanicsConfig); 9] = [
        |p| p.envelope_full_mass_q_raw += 1,
        |p| p.envelope_build_rate_q16 += 1,
        |p| p.envelope_build_energy_per_full_raw += 1,
        |p| p.envelope_maint_linear_raw += 1,
        |p| p.envelope_maint_quadratic_raw += 1,
        |p| p.envelope_decay_rate_q16 += 1,
        |p| p.envelope_protect_k_q16 += 1,
        |p| p.envelope_diffusion_penalty_k_q16 += 1,
        |p| p.envelope_full_mass_q_raw = 0,
    ];
    // Every actual field change must change both the config ruleset
    // fingerprint and the active simulation state hash.
    for (index, mutate) in mutations.iter().enumerate() {
        let mut config = test_config();
        mutate(&mut config.phenotype);
        assert_ne!(config.phenotype, PhenotypeMechanicsConfig::default());
        config.validate().unwrap();
        let hash = ruleset_hash_for_config(&config, TEST_WORLD).unwrap();
        assert_ne!(hash, base_hash, "mutation {index} must change ruleset hash");
        let a = Simulation::from_asm(test_config(), IDLE_ASM).unwrap();
        let b = Simulation::from_asm(config, IDLE_ASM).unwrap();
        assert_ne!(
            a.state_hash(),
            b.state_hash(),
            "mutation {index} must change active state hash"
        );
    }

    // Invalid configs are rejected by SimConfig::validate.
    let mut invalid = test_config();
    invalid.phenotype.envelope_protect_k_q16 = 0;
    assert!(invalid.validate().is_err());
    let mut invalid = test_config();
    invalid.phenotype.envelope_diffusion_penalty_k_q16 = Q16_ONE_RAW;
    assert!(invalid.validate().is_err());
    let mut invalid = test_config();
    invalid.phenotype.envelope_full_mass_q_raw = -1;
    assert!(invalid.validate().is_err());
    let mut invalid = test_config();
    invalid.phenotype.version = 2;
    assert!(invalid.validate().is_err());

    // Non-default config survives the additive v2 snapshot extension roundtrip.
    let mut config = test_config();
    config.phenotype.envelope_protect_k_q16 = 30_000;
    let expected_ruleset = ruleset_hash_for_config(&config, TEST_WORLD).unwrap();
    let (mut sim, _) = new_wall_sim(32_768, config.clone());
    run_checked(&mut sim, 60);
    assert_eq!(sim.config().phenotype, config.phenotype);
    assert!(sim.phenotype_extension_active());
    assert!(sim.audit().balanced);
    let snapshot = sim.to_snapshot_v2(TEST_WORLD).unwrap();
    assert!(snapshot.world_config.phenotype.is_some());
    assert_eq!(
        snapshot.world_config.ruleset_hash.as_bytes(),
        &expected_ruleset
    );
    let config_payload = snapshot.world_config.encode_payload().unwrap();
    let decoded_config =
        vitagene_protocol::snapshot_v2::WorldConfigV2::decode_payload(&config_payload).unwrap();
    assert_eq!(decoded_config, snapshot.world_config);
    let scheduler_payload = snapshot.scheduler.encode_payload().unwrap();
    let decoded_scheduler =
        vitagene_protocol::snapshot_v2::SchedulerStateV2::decode_payload(&scheduler_payload)
            .unwrap();
    assert_eq!(decoded_scheduler, snapshot.scheduler);
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.config().phenotype, config.phenotype);
    assert_eq!(restored.state_hash(), sim.state_hash());
    assert_eq!(restored.counters(), sim.counters());

    // Empty/undefaulted location keeps the legacy neutral behavior.
    let default_sim = Simulation::from_asm(test_config(), IDLE_ASM).unwrap();
    assert!(default_sim.config().phenotype.is_default());
    assert_eq!(
        ruleset_hash_for_config(default_sim.config(), TEST_WORLD).unwrap(),
        base_hash
    );
}
