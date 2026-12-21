//! VIT-223. Separate uptake, storage and paid X conversion in the lagoon.
use vitagene_cell::units::{Q_RAW, U_RAW, q_raw, u_raw};
use vitagene_core::{CellId, Fx, Vec2};
use vitagene_genome::assemble;
use vitagene_scheduler::{
    GasFailure, HOST_WORLD_ID, LightCycle, Ruleset, SimConfig, Simulation, ToxinPatchPattern,
    toxin_patch_centers,
};
use vitagene_world::FieldChannel;

const FILTER: &str = include_str!("../../../assets/genomes/defense/filter.asm");
const FIRST: CellId = CellId(1);
const PERIOD: u64 = 300;
const SIDE: u32 = 32;
// Stable resource index and reaction ID from the v1 economy catalog.
const X: usize = 5;
const DETOX: u8 = 6;
const PULSE: u64 = 6;

// LOAD and both replaced operations cost 2u in GeneVM. R15 is otherwise unused.
fn store_only() -> String {
    FILTER.replace("CONVERT R0, 5, 0", "LOAD R15, #0")
}

fn bypass() -> String {
    store_only().replace("ABSORB 5, R0", "LOAD R15, #0")
}

fn lagoon(dose: i32) -> SimConfig {
    let patch = ToxinPatchPattern {
        seed: 42,
        count: 1,
        radius: 8,
        inside_raw: dose,
        outside_raw: 0,
    };
    let mut cfg = SimConfig::default();
    cfg.set_ruleset_profile(Ruleset::EcologyV4);
    cfg.world.width_cells = SIDE;
    cfg.world.height_cells = SIDE;
    cfg.initial_cells = 1;
    cfg.max_cells = 128;
    cfg.offspring.mutation_enabled = false;
    cfg.nutrients_uniform_raw = q_raw(24);
    cfg.abiotic.oxygen_uniform_raw = q_raw(4);
    cfg.abiotic.carbon_dioxide_uniform_raw = q_raw(24);
    cfg.abiotic.toxin_patches = Some(patch);
    cfg.abiotic.decomposition_rate_q16 = Fx::from_ratio(1, 512);
    for channel in [FieldChannel::Oxygen, FieldChannel::CarbonDioxide] {
        cfg.chemistry = cfg
            .chemistry
            .with_diffusion_rate(channel, Fx::from_ratio(1, 16));
    }
    cfg.light_cycle = Some(LightCycle {
        period_ticks: PERIOD,
        on_ticks: 240,
        on_level_raw: Fx::ONE.raw(),
        off_level_raw: 0,
    });
    cfg
}

fn start(source: &str, cfg: SimConfig) -> Simulation {
    let patch = cfg.abiotic.toxin_patches.unwrap();
    let (x, y) = toxin_patch_centers(&patch, SIDE, SIDE)[0];
    let pos = Vec2::new(
        Fx::from_ratio(2 * i64::from(x) + 1, 2),
        Fx::from_ratio(2 * i64::from(y) + 1, 2),
    );
    Simulation::new_with_founders_at(cfg, &[assemble(source).unwrap()], Some(&[pos])).unwrap()
}

fn water(sim: &Simulation) -> i64 {
    sim.world().field_total_raw(FieldChannel::Toxins)
}

fn processed(sim: &Simulation) -> i64 {
    sim.gas_activity()
        .flows
        .iter()
        .filter(|flow| flow.reaction_id == DETOX)
        .map(|flow| flow.amount_raw)
        .sum()
}

fn step(sim: &mut Simulation) {
    sim.step().unwrap();
    assert_eq!(sim.counters().vm_faults, 0);
    assert!(sim.audit().balanced);
}

#[test]
fn one_quantum_costs_energy_and_oxygen_only_when_converted() {
    let cfg = lagoon(q_raw(4));
    let mut filter = start(FILTER, cfg.clone());
    let mut holding = start(&store_only(), cfg.clone());
    let mut passive = start(&bypass(), cfg);
    let initial = water(&filter);
    for sim in [&mut filter, &mut holding, &mut passive] {
        for _ in 0..PULSE {
            step(sim);
        }
    }
    assert_eq!(water(&passive), initial);
    assert_eq!(water(&holding), initial - Q_RAW);
    assert_eq!(water(&filter), water(&holding));
    assert_eq!(filter.gas_activity().toxin_absorbed_raw, Q_RAW);
    assert_eq!(holding.gas_activity().toxin_absorbed_raw, Q_RAW);
    assert_eq!(passive.gas_activity().toxin_absorbed_raw, 0);
    assert_eq!(processed(&filter), Q_RAW);
    assert_eq!(processed(&holding), 0);
    let clean = filter.cells().get(FIRST).unwrap();
    let store = holding.cells().get(FIRST).unwrap();
    assert_eq!(store.x_raw - clean.x_raw, q_raw(1));
    assert_eq!(clean.n_raw - store.n_raw, q_raw(1));
    assert_eq!(
        filter.counters().vm_energy_spent_raw,
        holding.counters().vm_energy_spent_raw
    );
    assert_eq!(store.energy_raw - clean.energy_raw, u_raw(8));
    assert_eq!(filter.heat_raw() - holding.heat_raw(), 40 * U_RAW);
    let after = filter.gas_inventory().unwrap();
    let before = holding.gas_inventory().unwrap();
    assert_eq!(before.oxygen_raw - after.oxygen_raw, Q_RAW);
    assert_eq!(after.carbon_dioxide_raw - before.carbon_dioxide_raw, Q_RAW);
    assert_eq!(after.closed_sums(), before.closed_sums());
}

#[test]
fn fractional_uptake_survives_restore_until_the_store_reaches_one_quantum() {
    let mut sim = start(FILTER, lagoon(q_raw(1) / 4));
    let initial = water(&sim);
    for _ in 0..PULSE {
        step(&mut sim);
    }
    assert_eq!(sim.gas_activity().toxin_absorbed_raw, Q_RAW / 4);
    assert_eq!(sim.cells().get(FIRST).unwrap().x_raw, q_raw(1) / 4);
    assert_eq!(processed(&sim), 0);
    assert_eq!(sim.audit().matter_by_resource[X], initial);
    let mut restored =
        Simulation::from_snapshot_v2(&sim.to_snapshot_v2(HOST_WORLD_ID).unwrap()).unwrap();
    let mut converted = 0;
    for _ in PULSE..PULSE * 8 {
        step(&mut sim);
        step(&mut restored);
        converted += processed(&sim);
        assert_eq!(sim.audit().matter_by_resource[X], initial - converted);
        assert_eq!(sim.state_hash(), restored.state_hash());
    }
    assert_eq!(converted, Q_RAW);
}

#[test]
fn a_new_oxygen_supply_reaches_a_store_carried_out_of_the_plume() {
    // Separate the boundaries. The centre has X and neither gas. Between
    // patches there is clear water with no oxygen. Outside, gas is available.
    let mut cfg = lagoon(q_raw(1));
    let patch = cfg.abiotic.toxin_patches.unwrap();
    cfg.abiotic.toxin_patches = Some(ToxinPatchPattern { radius: 1, ..patch });
    let pocket = ToxinPatchPattern {
        radius: 2,
        inside_raw: 0,
        outside_raw: q_raw(4),
        ..patch
    };
    cfg.abiotic.oxygen_patches = Some(pocket);
    cfg.abiotic.carbon_dioxide_patches = Some(ToxinPatchPattern {
        outside_raw: q_raw(24),
        ..pocket
    });
    for channel in [
        FieldChannel::Oxygen,
        FieldChannel::CarbonDioxide,
        FieldChannel::Toxins,
    ] {
        cfg.chemistry = cfg.chemistry.with_diffusion_rate(channel, Fx::ZERO);
    }
    let mut sim = start(FILTER, cfg);
    // Two pulses in the plume, four in clear but oxygen-poor water, then
    // two in clear water with the gases needed for conversion.
    for (pulse, stock) in [1, 2, 2, 2, 2, 2, 1, 0].into_iter().enumerate() {
        for _ in 0..PULSE {
            step(&mut sim);
        }
        let cell = sim.cells().get(FIRST).unwrap();
        assert_eq!(cell.x_raw, q_raw(stock));
        if pulse >= 2 {
            assert_eq!(
                sim.world()
                    .sample_field(FieldChannel::Toxins, cell.position),
                Fx::ZERO
            );
            assert_eq!(sim.gas_activity().toxin_absorbed_raw, 0);
        }
        if pulse < 6 {
            assert!(
                sim.gas_activity()
                    .flows
                    .iter()
                    .any(|flow| flow.reaction_id == DETOX
                        && flow.failure == Some(GasFailure::Oxygen))
            );
            assert_eq!(processed(&sim), 0);
        } else {
            assert_eq!(processed(&sim), Q_RAW);
        }
    }
}

#[test]
fn death_returns_the_unprocessed_remainder_once() {
    for oxygen in [0, q_raw(4)] {
        let mut cfg = lagoon(q_raw(4));
        cfg.light_uniform_raw = 0;
        cfg.light_cycle = None;
        cfg.abiotic.oxygen_uniform_raw = oxygen;
        let mut sim = start(FILTER, cfg);
        let initial = water(&sim);
        let mut converted = 0;
        let mut absorbed = 0;
        let initial_gases = sim.gas_inventory().unwrap().closed_sums();
        for _ in 0..PERIOD {
            step(&mut sim);
            absorbed += sim.gas_activity().toxin_absorbed_raw;
            converted += processed(&sim);
            if sim.cells().is_empty() {
                break;
            }
        }
        assert_eq!(sim.counters().deaths, 1);
        assert!(absorbed > converted);
        assert_eq!(converted > 0, oxygen > 0);
        assert_eq!(water(&sim), initial - converted);
        step(&mut sim);
        assert_eq!(water(&sim), initial - converted);
        assert_eq!(sim.gas_inventory().unwrap().closed_sums(), initial_gases);
    }
}

#[test]
fn daylight_supports_growth_and_clean_water_skips_both_operations() {
    for dose in [0, q_raw(1) / 4, q_raw(4)] {
        let mut sim = start(FILTER, lagoon(dose));
        let initial = water(&sim);
        let gases = sim.gas_inventory().unwrap().closed_sums();
        let mut converted = 0;
        for _ in 0..PERIOD * 2 {
            step(&mut sim);
            converted += processed(&sim);
            if dose == 0 {
                assert_eq!(sim.gas_activity().toxin_absorbed_raw, 0);
                assert!(
                    sim.gas_activity()
                        .flows
                        .iter()
                        .all(|flow| flow.reaction_id != DETOX)
                );
            }
        }
        assert!(sim.counters().births > 0 && sim.cells().len() > 1);
        assert_eq!(
            sim.career(FIRST).unwrap().counts.absorb_attempts > 0,
            dose > 0
        );
        assert_eq!(converted > 0, dose > 0);
        assert_eq!(sim.audit().matter_by_resource[X], initial - converted);
        assert_eq!(sim.gas_inventory().unwrap().closed_sums(), gases);
    }
}
