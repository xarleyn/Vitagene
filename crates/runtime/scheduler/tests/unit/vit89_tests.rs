//! VIT-89 wiring tests: toxins/PUNCTURE/DIGEST through envelope and pigment
//! protection, pigment maintenance/light capture/photodamage, REPAIR,
//! diffusion/CFL, exact audit closure, snapshot roundtrip and determinism.

#![allow(clippy::field_reassign_with_default)]

use super::*;
use vitagene_cell::units::{Q_RAW, q_to_raw, u_raw};
use vitagene_cell::{DeathCause, PhenotypeMechanicsConfig, Q16_ONE_RAW};
use vitagene_core::{CellId, Fx, GenomeId, Vec2};
use vitagene_genevm::ActionIntent;
use vitagene_genome::PhenotypeV1;
use vitagene_protocol::WorldId;
use vitagene_world::FieldChannel;

const TEST_WORLD: WorldId = WorldId::from_bytes(*b"vitagene-vit89-t");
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

fn asm_with_phenotype(phenotype: PhenotypeV1) -> String {
    let cassette = phenotype.encode_cassette();
    format!(
        "NONCODING {}\nGENE Idle\n    HALT\nEND\n",
        hex_bytes(&cassette)
    )
}

fn test_config() -> SimConfig {
    let mut config = SimConfig {
        initial_cells: 0,
        max_cells: 32,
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
    config.cell.maintenance_cost_raw = 0;
    config.vm.gene_activation_base_cost = 0;
    config.vm.fault_cost = 0;
    config.vm.costs = [0; 64];
    config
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

fn step_checked(sim: &mut Simulation) {
    sim.step().unwrap();
    let audit = sim.audit();
    assert!(
        audit.balanced,
        "audit unbalanced at tick {}: matter={} energy={} heat={} pool={}",
        sim.tick().get(),
        audit.matter_residual_raw,
        audit.energy_residual_raw,
        audit.heat_raw,
        audit.energy_pool_raw
    );
    assert_eq!(audit.matter_residual_raw, 0);
    assert_eq!(audit.energy_residual_raw, 0);
}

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

fn relocate(sim: &mut Simulation, id: CellId, position: Vec2) {
    let normalized = sim.world.normalize_position(position);
    if let Some(cell) = sim.cells.get_mut(id) {
        cell.position = normalized;
    }
    sim.world.move_cell(id, normalized).unwrap();
}

fn wall_phenotype() -> PhenotypeV1 {
    PhenotypeV1 {
        wall_thickness: 32_768,
        ..PhenotypeV1::default()
    }
}

fn build_wall_to(sim: &mut Simulation, id: CellId, target_q16: i32) {
    let mut attempts = 0;
    while sim
        .cells
        .get(id)
        .is_some_and(|cell| cell.is_alive() && cell.envelope_q16 < target_q16)
    {
        step_checked(sim);
        attempts += 1;
        assert!(attempts < 128, "wall should reach target in bounded ticks");
    }
}

fn run_until_dead(sim: &mut Simulation, max_ticks: u64) -> u64 {
    for tick in 1..=max_ticks {
        step_checked(sim);
        if sim.cells().iter().all(|cell| !cell.is_alive()) {
            return tick;
        }
    }
    panic!("cell did not die within {max_ticks} ticks");
}

fn step_metabolic_window(sim: &mut Simulation) {
    let cadence = &sim.config().cadence;
    for _ in 0..cadence.base_hz / cadence.metabolism_hz {
        step_checked(sim);
    }
}

#[test]
fn pigments_change_time_to_photosynthesis_but_not_energy_per_quantum() {
    let warm = PhenotypeV1 {
        pigment_warm: u16::MAX,
        ..PhenotypeV1::default()
    };
    let dark = PhenotypeV1 {
        pigment_dark: u16::MAX,
        ..PhenotypeV1::default()
    };
    let cool = PhenotypeV1 {
        pigment_cool: u16::MAX,
        ..PhenotypeV1::default()
    };
    let cosmetic = PhenotypeV1 {
        pigment_sat: u16::MAX,
        ..PhenotypeV1::default()
    };
    let dim = Q16_ONE_RAW / 4;
    let full = Q16_ONE_RAW;
    // ADR-0013 §4.2 at I=1/4: warm adds 8192; dark shades 1843.
    // Same gene, no VM or basal cost, canonical metabolism and light audit.
    for (cassette, light, increment, first_window, cost_u) in [
        (None, dim, dim, 4, 0),
        (Some(cosmetic), dim, dim, 4, 0),
        (Some(cool), dim, dim, 4, 1),
        (Some(warm), dim, 24_576, 3, 1),
        (Some(dark), dim, 14_541, 5, 1),
        (Some(warm), full, full, 1, 1),
        (Some(dark), full, full, 1, 1),
    ] {
        let mut config = test_config();
        config.light_uniform_raw = light;
        let start = config.cell.initial_energy_raw;
        let prefix = cassette
            .map(|p| format!("NONCODING {}\n", hex_bytes(&p.encode_cassette())))
            .unwrap_or_default();
        let asm = format!("{prefix}GENE Capture\n    LOAD R0, #1\n    CONVERT R0, 0, 1\nEND\n");
        let (mut sim, id) = spawn_one(config, &asm, Vec2::from_ints(2, 2));
        for window in 1..=first_window {
            step_metabolic_window(&mut sim);
            let cell = sim.cells().get(id).unwrap();
            let ran = i32::from(window == first_window);
            let cost = u_raw(window * cost_u);
            let charged = if ran == 1 { 0 } else { window * increment };
            assert_eq!(
                cell.light_accumulator_raw, charged,
                "{cassette:?} window {window}"
            );
            assert_eq!(cell.f_raw, ran * Q16_ONE_RAW);
            assert_eq!(cell.energy_raw, start - cost + u_raw(ran * 96));
            assert_eq!(sim.counters().pigment_maint_paid_raw, i64::from(cost));
            assert_eq!(sim.heat_raw(), i64::from(cost + u_raw(ran * 16)));
            assert_eq!(sim.external_energy_input_raw(), i64::from(u_raw(ran * 176)));
            assert_eq!(sim.counters().photodamage_applied_raw, 0);
        }
    }
}

#[test]
fn warm_capture_requires_maintenance_and_overflow_is_lost_without_conversion() {
    let asm = asm_with_phenotype(PhenotypeV1 {
        pigment_warm: u16::MAX,
        ..PhenotypeV1::default()
    });
    for (light, energy, increment, paid) in [
        (0, u_raw(10), 0, true),
        (Q16_ONE_RAW / 4, u_raw(10), 24_576, true),
        (Q16_ONE_RAW / 4, 1, Q16_ONE_RAW / 4, false),
    ] {
        let mut config = test_config();
        config.light_uniform_raw = light;
        config.cell.initial_energy_raw = energy;
        let (mut sim, id) = spawn_one(config, &asm, Vec2::from_ints(2, 2));
        for window in 1..=5 {
            step_metabolic_window(&mut sim);
            let cell = sim.cells().get(id).unwrap();
            let cost = if paid { u_raw(window) } else { 0 };
            assert_eq!(cell.phenotype_maintained, paid);
            assert_eq!(
                cell.light_accumulator_raw,
                (window * increment).min(Q16_ONE_RAW)
            );
            assert_eq!(cell.energy_raw, energy - cost);
            assert_eq!(cell.damage_raw, 0);
            assert_eq!(sim.heat_raw(), i64::from(cost));
            assert_eq!(sim.external_energy_input_raw(), 0);
        }
    }
}

#[test]
fn pigment_maintenance_is_paid_and_unpaid_wall_degrades_conservatively() {
    let phenotype = PhenotypeV1 {
        pigment_dark: u16::MAX,
        wall_thickness: u16::MAX / 2,
        ..PhenotypeV1::default()
    };
    let (mut sim, id) = spawn_one(
        test_config(),
        &asm_with_phenotype(phenotype),
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    // Tick 6 is the first metabolic tick: wall cost is zero at e=0, dark
    // pigment cost is 1u = 256 raw.
    for _ in 0..6 {
        step_checked(&mut sim);
    }
    let cell = sim.cells().get(id).unwrap().clone();
    assert!(cell.phenotype_maintained);
    assert_eq!(sim.counters().pigment_maint_paid_raw, 256);
    assert_eq!(sim.counters().pigment_maint_unpaid_ticks, 0);
    assert_eq!(cell.envelope_q16, 4_096);
    assert!(sim.phenotype_v2_extension_active());

    // Drop energy below the next combined maintenance cost (wall + pigment).
    set_cell_energy(&mut sim, id, 1);
    let heat_before = sim.heat_raw();
    let energy_before = sim.cells().get(id).unwrap().energy_raw;
    for _ in 0..6 {
        step_checked(&mut sim);
    }
    let cell = sim.cells().get(id).unwrap().clone();
    assert!(!cell.phenotype_maintained);
    assert_eq!(sim.counters().pigment_maint_unpaid_ticks, 1);
    assert_eq!(sim.counters().envelope_maint_unpaid_ticks, 1);
    assert_eq!(cell.energy_raw, energy_before);
    assert_eq!(sim.heat_raw(), heat_before);
    assert_eq!(
        cell.envelope_q16,
        4_096 - sim.config().phenotype.envelope_decay_rate_q16
    );
    assert_eq!(
        cell.envelope_integrity_q16,
        Q16_ONE_RAW - sim.config().phenotype.envelope_decay_rate_q16
    );
    assert!(sim.audit().balanced);
}

#[test]
fn thick_wall_and_pigments_survive_toxin_gradient_longer_and_exactly() {
    let toxin_uniform = 4 * Q_RAW as i32;
    let thin_asm = asm_with_phenotype(PhenotypeV1::default());
    let thick_asm = asm_with_phenotype(wall_phenotype());

    // Thin controls: no wall, no pigments.
    let (mut thin, thin_id) = spawn_one(
        test_config(),
        &thin_asm,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    let (mut thick, thick_id) = spawn_one(
        test_config(),
        &thick_asm,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    build_wall_to(&mut thick, thick_id, 32_768);
    assert!(thick.cells().get(thick_id).unwrap().envelope_q16 >= 32_768);
    // Align exposure start; the walled controller has paid maintenance.
    for _ in 0..6 {
        step_checked(&mut thin);
        step_checked(&mut thick);
    }
    thin.world
        .fill_field(FieldChannel::Toxins, Fx::from_raw(toxin_uniform));
    thick
        .world
        .fill_field(FieldChannel::Toxins, Fx::from_raw(toxin_uniform));
    rebaseline(&mut thin);
    rebaseline(&mut thick);

    let thin_lifetime = run_until_dead(&mut thin, 500);
    let thick_lifetime = run_until_dead(&mut thick, 500);
    assert!(
        thick_lifetime > thin_lifetime + 10,
        "thick wall should substantially outlive thin: thin={thin_lifetime} thick={thick_lifetime}"
    );
    assert_eq!(thin.counters().toxin_damage_applied_raw, 65_536);
    assert!(thick.counters().toxin_damage_applied_raw > 0);
    assert!(thin.audit().balanced && thick.audit().balanced);
    let _ = thin_id;

    // Exact dark + cool pigment residual chain on toxin damage (no wall).
    let pigmented_asm = asm_with_phenotype(PhenotypeV1 {
        pigment_dark: u16::MAX,
        pigment_cool: u16::MAX,
        ..PhenotypeV1::default()
    });
    let neutral_asm = asm_with_phenotype(PhenotypeV1::default());
    let mut config = test_config();
    config.toxins_uniform_raw = toxin_uniform;
    let build = |asm: &str| {
        let (mut sim, id) = spawn_one(
            config.clone(),
            asm,
            Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        );
        // First metabolic tick pays pigment maintenance (neutral pays 0),
        // but keep toxin field disabled until pigments are active.
        sim.world.fill_field(FieldChannel::Toxins, Fx::ZERO);
        rebaseline(&mut sim);
        for _ in 0..6 {
            step_checked(&mut sim);
        }
        sim.world
            .fill_field(FieldChannel::Toxins, Fx::from_raw(toxin_uniform));
        rebaseline(&mut sim);
        step_checked(&mut sim);
        (sim, id)
    };
    let (pigmented, pig_id) = build(&pigmented_asm);
    let (neutral, neutral_id) = build(&neutral_asm);
    let base_dose = (i64::from(toxin_uniform)
        * i64::from(neutral.config().combat.toxin_damage_per_q_tick_raw)
        + Q_RAW
        - 1)
        / Q_RAW;
    let dark = pigmented
        .config()
        .phenotype
        .dark_protection_residual_raw(base_dose, Q16_ONE_RAW);
    let expected = pigmented
        .config()
        .phenotype
        .cool_protection_residual_raw(dark, Q16_ONE_RAW);
    let protected = pigmented.cells().get(pig_id).unwrap().clone();
    let exposed = neutral.cells().get(neutral_id).unwrap().clone();
    assert_eq!(exposed.damage_raw as i64, base_dose);
    assert_eq!(protected.damage_raw as i64, expected);
    assert!(protected.damage_raw < exposed.damage_raw);
    assert_eq!(pigmented.counters().toxin_damage_applied_raw, expected);
    assert_eq!(neutral.counters().toxin_damage_applied_raw, base_dose);
    assert!(pigmented.counters().pigment_maint_paid_raw > 0);
    assert!(pigmented.audit().balanced && neutral.audit().balanced);
}

#[test]
fn dark_and_cool_pigments_reduce_photodamage_with_metadata_exact() {
    let build = |phenotype: PhenotypeV1| {
        let mut config = test_config();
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
    let (mut pigmented, pig_id) = build(PhenotypeV1 {
        pigment_dark: u16::MAX,
        pigment_cool: u16::MAX,
        ..PhenotypeV1::default()
    });
    let config = pigmented.config();
    let base = config.phenotype.photo_base_damage_raw(65_536);
    assert_eq!(base, 8_192);
    let dark = config
        .phenotype
        .dark_protection_residual_raw(base, Q16_ONE_RAW);
    let expected = config
        .phenotype
        .cool_protection_residual_raw(dark, Q16_ONE_RAW);
    assert_eq!(
        neutral.cells().get(neutral_id).unwrap().damage_raw as i64,
        base
    );
    assert_eq!(
        pigmented.cells().get(pig_id).unwrap().damage_raw as i64,
        expected
    );
    assert_eq!(neutral.counters().photodamage_applied_raw, base);
    assert_eq!(pigmented.counters().photodamage_applied_raw, expected);
    assert!(pigmented.counters().pigment_maint_paid_raw > 0);
    assert!(pigmented.audit().balanced && neutral.audit().balanced);

    // Light damages the membrane, never the wall. Two windows of residual
    // damage are repairable at the normal energy price.
    step_metabolic_window(&mut pigmented);
    let cell = pigmented.cells().get(pig_id).unwrap();
    let amount = i32::try_from(2 * expected).unwrap();
    assert_eq!(cell.damage_raw, amount);
    assert_eq!(cell.membrane_integrity_raw, Q16_ONE_RAW - amount);
    assert_eq!(cell.envelope_integrity_q16, Q16_ONE_RAW);
    let cost = pigmented.config().cell.repair_cost_raw(amount);
    let energy = i64::from(cell.energy_raw);
    let heat = pigmented.heat_raw();
    pigmented
        .resolve_action_envelopes(&[ActionEnvelope::new(
            pigmented.tick(),
            pig_id,
            0,
            ActionIntent::Repair { amount },
        )])
        .unwrap();
    let cell = pigmented.cells().get(pig_id).unwrap();
    assert_eq!(cell.damage_raw, 0);
    assert_eq!(cell.membrane_integrity_raw, Q16_ONE_RAW);
    assert_eq!(i64::from(cell.energy_raw), energy - cost);
    assert_eq!(pigmented.heat_raw(), heat + cost);
    assert!(pigmented.audit().balanced);
}

#[test]
fn puncture_digest_respect_wall_cool_and_repair_exactly() {
    let thin_asm = asm_with_phenotype(PhenotypeV1::default());
    let thick_asm = asm_with_phenotype(wall_phenotype());

    let run_punctures = |asm: &str, build: bool| -> (u64, Simulation, CellId, CellId) {
        let (mut sim, attacker, target) = spawn_two(
            test_config(),
            IDLE_ASM,
            asm,
            Vec2::new(Fx::from_int(1), Fx::from_int(1)),
            Vec2::new(Fx::from_int(6), Fx::from_int(6)),
        );
        if build {
            build_wall_to(&mut sim, target, 32_768);
        } else {
            for _ in 0..6 {
                step_checked(&mut sim);
            }
        }
        // Manual contact placement avoids physics separation over long builds.
        relocate(
            &mut sim,
            attacker,
            Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        );
        relocate(
            &mut sim,
            target,
            Vec2::new(Fx::from_int(4), Fx::from_int(2)),
        );
        let mut hits = 0u64;
        while sim.cells().get(target).is_some_and(|c| c.is_alive()) && hits < 20 {
            let envelope = ActionEnvelope::new(
                sim.tick(),
                attacker,
                0,
                ActionIntent::Puncture { target: 0 },
            );
            sim.resolve_action_envelopes(&[envelope]).unwrap();
            assert!(sim.audit().balanced);
            hits += 1;
        }
        (hits, sim, attacker, target)
    };
    let (thin_hits, _thin_sim, _, _) = run_punctures(&thin_asm, false);
    assert_eq!(thin_hits, 2);
    let (thick_hits, sim, attacker, target) = run_punctures(&thick_asm, true);
    assert!(
        thick_hits > thin_hits,
        "thick wall should absorb additional punctures: thin={thin_hits} thick={thick_hits}"
    );
    let death = sim
        .tick_capture()
        .deaths
        .iter()
        .find(|d| d.cell_id == target.raw())
        .expect("target death captured");
    assert_eq!(death.cause, DeathCause::MembraneRuptured);
    assert_eq!(sim.counters().puncture_attempts, thick_hits);
    assert_eq!(sim.counters().punctures, thick_hits);
    assert!(sim.counters().puncture_damage_applied_raw > 0);
    let _ = attacker;
    assert!(sim.audit().balanced);

    // One puncture absorbed by the wall, then REPAIR restores wall integrity
    // first with the exact existing repair rate and heat ledger.
    let (mut sim, attacker, target) = spawn_two(
        test_config(),
        IDLE_ASM,
        &thick_asm,
        Vec2::new(Fx::from_int(1), Fx::from_int(1)),
        Vec2::new(Fx::from_int(6), Fx::from_int(6)),
    );
    build_wall_to(&mut sim, target, 32_768);
    relocate(
        &mut sim,
        attacker,
        Vec2::new(Fx::from_int(2), Fx::from_int(2)),
    );
    relocate(
        &mut sim,
        target,
        Vec2::new(Fx::from_int(4), Fx::from_int(2)),
    );
    sim.resolve_action_envelopes(&[ActionEnvelope::new(
        sim.tick(),
        attacker,
        0,
        ActionIntent::Puncture { target: 0 },
    )])
    .unwrap();
    let damaged = sim.cells().get(target).unwrap().clone();
    assert!(damaged.envelope_integrity_q16 < Q16_ONE_RAW);
    assert_eq!(damaged.damage_raw, 0);
    assert_eq!(sim.counters().puncture_attempts, 1);
    assert_eq!(sim.counters().puncture_damage_applied_raw, 0);
    assert!(sim.audit().balanced);
    let repair_amount = 1_000;
    let expected_cost = sim.config().cell.repair_cost_raw(repair_amount);
    let heat_before = sim.heat_raw();
    let energy_before = sim.cells().get(target).unwrap().energy_raw;
    sim.resolve_action_envelopes(&[ActionEnvelope::new(
        sim.tick(),
        target,
        0,
        ActionIntent::Repair {
            amount: repair_amount,
        },
    )])
    .unwrap();
    let repaired = sim.cells().get(target).unwrap().clone();
    assert_eq!(
        repaired.envelope_integrity_q16,
        damaged.envelope_integrity_q16 + repair_amount
    );
    assert_eq!(repaired.damage_raw, 0);
    assert_eq!(
        i64::from(repaired.energy_raw),
        i64::from(energy_before) - expected_cost
    );
    assert_eq!(sim.heat_raw() - heat_before, expected_cost);
    assert_eq!(
        sim.counters().envelope_repair_energy_spent_raw,
        expected_cost
    );
    assert!(sim.audit().balanced);

    // DIGEST with active cool pigment protection on a wall-less target.
    let cool_asm = asm_with_phenotype(PhenotypeV1 {
        pigment_cool: u16::MAX,
        ..PhenotypeV1::default()
    });
    let digest_once = |target_asm: &str| {
        let (mut sim, attacker, target) = spawn_two(
            test_config(),
            IDLE_ASM,
            target_asm,
            Vec2::new(Fx::from_int(1), Fx::from_int(1)),
            Vec2::new(Fx::from_int(6), Fx::from_int(6)),
        );
        for _ in 0..6 {
            step_checked(&mut sim);
        }
        assert!(sim.cells().get(target).unwrap().phenotype_maintained);
        relocate(
            &mut sim,
            attacker,
            Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        );
        relocate(
            &mut sim,
            target,
            Vec2::new(Fx::from_int(4), Fx::from_int(2)),
        );
        sim.resolve_action_envelopes(&[ActionEnvelope::new(
            sim.tick(),
            attacker,
            0,
            ActionIntent::Digest {
                target: 0,
                amount: 65_536,
            },
        )])
        .unwrap();
        assert_eq!(sim.counters().digests, 1);
        (sim.cells().get(target).unwrap().clone(), sim)
    };
    let (cool_target, cool_sim) = digest_once(&cool_asm);
    let (neutral_target, neutral_sim) = digest_once(&thin_asm);
    let base = i64::from(cool_sim.config().combat.digest_damage_raw);
    let expected = cool_sim
        .config()
        .phenotype
        .cool_protection_residual_raw(base, Q16_ONE_RAW);
    assert_eq!(neutral_target.damage_raw as i64, base);
    assert_eq!(cool_target.damage_raw as i64, expected);
    assert!(cool_target.damage_raw < neutral_target.damage_raw);
    assert_eq!(cool_sim.counters().digest_damage_applied_raw, expected);
    assert_eq!(neutral_sim.counters().digest_damage_applied_raw, base);
    assert!(cool_sim.audit().balanced && neutral_sim.audit().balanced);
}

#[test]
fn diffusion_penalty_scales_toxin_entry_and_cfl_is_validated() {
    // Combined diffusion + advection CFL bound for toxins is validated.
    let mut bad = test_config();
    bad.chemistry.diffusion_rates[FieldChannel::Toxins.index()] = Fx::ONE;
    bad.chemistry.advection_strength = Fx::from_ratio(1, 4);
    assert!(bad.chemistry.validate_with_flow(Fx::ONE).is_err());

    let thick_asm = asm_with_phenotype(wall_phenotype());
    let thin_asm = asm_with_phenotype(PhenotypeV1::default());
    let build = |asm: &str, build_wall: bool| {
        let mut config = test_config();
        config.toxins_uniform_raw = 8 * Q_RAW as i32;
        config.combat.toxin_damage_per_q_tick_raw = 0;
        let (mut sim, id) = spawn_one(config, asm, Vec2::new(Fx::from_int(2), Fx::from_int(2)));
        if build_wall {
            build_wall_to(&mut sim, id, 32_768);
        } else {
            for _ in 0..6 {
                step_checked(&mut sim);
            }
        }
        let requested = q_to_raw(1) as i32;
        let tick = sim.tick();
        sim.pending_metabolic
            .entry(id)
            .or_default()
            .push(ActionEnvelope::new(
                tick,
                id,
                0,
                ActionIntent::Absorb {
                    channel: 5,
                    amount: requested,
                },
            ));
        for _ in 0..6 {
            step_checked(&mut sim);
        }
        (sim, id, requested)
    };
    let (thin, thin_id, requested) = build(&thin_asm, false);
    let (thick, thick_id, _) = build(&thick_asm, true);
    let scaled = thick
        .config()
        .phenotype
        .scale_absorb_amount_raw(requested, 32_768);
    assert!(scaled < requested);
    assert_eq!(thin.cells().get(thin_id).unwrap().x_raw, requested);
    assert_eq!(thick.cells().get(thick_id).unwrap().x_raw, scaled);
    assert!(thin.audit().balanced && thick.audit().balanced);
}

#[test]
fn snapshot_roundtrip_replay_and_determinism_with_pigment_extension() {
    let mut config = test_config();
    config.light_uniform_raw = 65_536;
    config.toxins_uniform_raw = 4 * Q_RAW as i32;
    config.phenotype.photo_safe_threshold_q16 = Q16_ONE_RAW / 2;
    config.phenotype.pigment_dark_protect_k_q16 = 20_000;
    let genome_asm = asm_with_phenotype(PhenotypeV1 {
        pigment_dark: u16::MAX,
        pigment_cool: u16::MAX,
        wall_thickness: u16::MAX / 4,
        ..PhenotypeV1::default()
    });
    let build = |config: SimConfig| {
        let (mut sim, id) = spawn_one(
            config,
            &genome_asm,
            Vec2::new(Fx::from_int(2), Fx::from_int(2)),
        );
        for _ in 0..12 {
            step_checked(&mut sim);
        }
        (sim, id)
    };
    let (sim, id) = build(config.clone());
    let (mut twin, _) = build(config.clone());
    assert_eq!(sim.state_hash(), twin.state_hash());
    assert_ne!(sim.config().phenotype, PhenotypeMechanicsConfig::default());
    assert!(sim.phenotype_v2_extension_active());
    assert!(sim.counters().pigment_maint_paid_raw > 0);
    let expected_hash = sim.state_hash();
    let snapshot = sim.to_snapshot_v2(TEST_WORLD).unwrap();
    assert!(snapshot.world_config.phenotype.is_some());
    assert!(snapshot.scheduler.phenotype.is_some());
    let config_payload = snapshot.world_config.encode_payload().unwrap();
    let decoded_config =
        vitagene_protocol::snapshot_v2::WorldConfigV2::decode_payload(&config_payload).unwrap();
    assert_eq!(decoded_config, snapshot.world_config);
    let scheduler_payload = snapshot.scheduler.encode_payload().unwrap();
    let decoded_scheduler =
        vitagene_protocol::snapshot_v2::SchedulerStateV2::decode_payload(&scheduler_payload)
            .unwrap();
    assert_eq!(decoded_scheduler, snapshot.scheduler);
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), expected_hash);
    assert_eq!(restored.counters(), sim.counters());
    assert_eq!(restored.config().phenotype, sim.config().phenotype);
    assert_eq!(
        restored.cells().get(id).unwrap().genome,
        sim.cells().get(id).unwrap().genome
    );

    // Deterministic continuation and 2-worker equivalence (no new RNG/order).
    let mut parallel = Simulation::from_snapshot_v2(&snapshot).unwrap();
    restored.set_workers(1).unwrap();
    parallel.set_workers(2).unwrap();
    let mut uninterrupted = sim;
    for _ in 0..18 {
        step_checked(&mut uninterrupted);
        step_checked(&mut restored);
        step_checked(&mut parallel);
        assert_eq!(restored.state_hash(), uninterrupted.state_hash());
        assert_eq!(parallel.state_hash(), uninterrupted.state_hash());
    }
    let _ = twin.step();
    assert!(uninterrupted.audit().balanced);
}
