//! ADR-0044. Keep nutrient transport independent of uptake and cell motion.
use vitagene_core::{Fx, Tick};
use vitagene_scheduler::{
    ExecutionRuntime, G0_PHOTOTROPH_ASM, HOST_WORLD_ID, LightCycle, NutrientPatchPattern, Ruleset,
    SimConfig, Simulation, straits_nutrient_direction, straits_reef,
};
use vitagene_world::{Boundary, FieldChannel as Field, WorldConfig};

const Q: i32 = Fx::ONE_RAW;
const INITIAL: i32 = 24 * Q;
const SIDE: u32 = 96;
const DAY: u64 = 300;
const ENV: u64 = 3;
const HALT: &str = "GENE Idle\n    HALT\nEND\n";

fn water(width: u32, height: u32) -> SimConfig {
    let mut cfg = SimConfig {
        world: WorldConfig::new(width, height, Fx::from_int(8)).with_chunk_size(16),
        seed: 43,
        initial_cells: 0,
        light_cycle: Some(LightCycle {
            period_ticks: DAY,
            on_ticks: 240,
            on_level_raw: Q,
            off_level_raw: 0,
        }),
        nutrients_uniform_raw: INITIAL,
        ..SimConfig::default()
    };
    cfg.set_ruleset_profile(Ruleset::EcologyV8);
    cfg.abiotic.oxygen_uniform_raw = 6 * Q;
    cfg.abiotic.carbon_dioxide_uniform_raw = 32 * Q;
    cfg.chemistry = cfg
        .chemistry
        .with_diffusion_rate(Field::Nutrients, Fx::ZERO);
    cfg
}

fn nutrients(sim: &Simulation) -> &[Fx] {
    sim.world().fields().current(Field::Nutrients)
}

fn check_closed(sim: &Simulation, start: [i128; 3]) {
    assert_eq!(sim.gas_inventory().unwrap().closed_sums(), start);
    let audit = sim.audit();
    assert_eq!(audit.energy_residual_raw, 0);
    assert_eq!(audit.matter_residual_raw, 0);
    assert!(audit.balanced);
}

#[test]
fn each_season_advects_along_the_advertised_axis_even_in_darkness() {
    // With two sites on either axis both lie on speed minima (1/32).
    // Walled boundaries make each of the four directions unambiguous.
    let mut cfg = water(2, 2);
    cfg.world.boundary = Boundary::Walled;
    cfg.light_cycle = Some(LightCycle {
        period_ticks: ENV,
        on_ticks: 0,
        on_level_raw: Q,
        off_level_raw: 0,
    });
    let mut sim = Simulation::from_asm(cfg.clone(), HALT).unwrap();
    let start = sim.gas_inventory().unwrap().closed_sums();
    let mut expected = [INITIAL; 4];
    assert_eq!(straits_nutrient_direction(4), None);
    assert_eq!(straits_nutrient_direction(u8::MAX), None);
    for t in 1..=16 * ENV {
        let (direction, pairs) = match t / (4 * ENV) % 4 {
            0 => ((1, 0), [(0, 1), (2, 3)]),
            1 => ((0, -1), [(2, 0), (3, 1)]),
            2 => ((-1, 0), [(1, 0), (3, 2)]),
            _ => ((0, 1), [(0, 2), (1, 3)]),
        };
        assert_eq!(cfg.nutrient_drift_at(Tick(t)), Some(direction));
        assert_eq!(
            straits_nutrient_direction(sim.config().seasonal_phase_at(Tick(t)).unwrap().index),
            Some(direction)
        );
        if t.is_multiple_of(ENV) {
            for (from, to) in pairs {
                let amount = expected[from] / 32;
                expected[from] -= amount;
                expected[to] += amount;
            }
        }
        sim.step().unwrap();
        assert_eq!(nutrients(&sim), expected.map(Fx::from_raw), "tick {t}");
        assert_eq!(sim.external_energy_input_raw(), 0);
        assert_eq!(sim.heat_raw(), 0);
        check_closed(&sim, start);
    }
}

#[test]
fn a_receiver_takes_only_its_available_capacity() {
    for (stock, sent) in [
        (0, 0),
        (1, 0),
        (31, 0),
        (32, 1),
        (33, 1),
        (i32::MAX, 0),
        (i32::MAX - 7, 7),
    ] {
        let mut cfg = water(2, 1);
        cfg.world.boundary = Boundary::Walled;
        cfg.nutrients_uniform_raw = stock;
        let mut sim = Simulation::from_asm(cfg, HALT).unwrap();
        let start = sim.gas_inventory().unwrap().closed_sums();
        sim.run_ticks(ENV).unwrap();
        assert_eq!(
            nutrients(&sim),
            [Fx::from_raw(stock - sent), Fx::from_raw(stock + sent)]
        );
        assert_eq!(sim.external_energy_input_raw(), 0);
        assert_eq!(sim.heat_raw(), 0);
        check_closed(&sim, start);
    }
}

#[test]
fn sub_quantum_stock_never_rounds_up_or_escapes_at_a_border() {
    // At the fastest rate, even ten raw units cannot move a single unit.
    for (width, height) in [(1, 1), (1, 9), (8, 1), (17, 7)] {
        for boundary in [Boundary::Toroidal, Boundary::Walled] {
            let mut cfg = water(width, height);
            cfg.world.boundary = boundary;
            cfg.nutrients_uniform_raw = 10;
            cfg.light_cycle = None;
            let mut sim = Simulation::from_asm(cfg, HALT).unwrap();
            let start = sim.gas_inventory().unwrap().closed_sums();
            sim.run_ticks(16 * DAY).unwrap();
            assert!(nutrients(&sim).iter().all(|v| v.raw() == 10));
            assert_eq!(sim.external_energy_input_raw(), 0);
            assert_eq!(sim.heat_raw(), 0);
            check_closed(&sim, start);
        }
    }
}

#[test]
fn a_pulse_crosses_the_seam_but_never_skips_a_site() {
    let (width, height) = (17, 13);
    let mut cfg = water(width, height);
    let patch = NutrientPatchPattern {
        seed: 3,
        count: 1,
        radius: 1,
        inside_raw: INITIAL + 1,
        outside_raw: 0,
    };
    // Start the tiny patch on the last column with no nutrient at x=0.
    assert_eq!(
        vitagene_scheduler::nutrient_patch_centers(&patch, width, height)[0].0,
        width - 1
    );
    cfg.nutrient_patches = Some(patch);
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        cfg.world.boundary = boundary;
        let mut sim = Simulation::from_asm(cfg.clone(), HALT).unwrap();
        let start = sim.gas_inventory().unwrap().closed_sums();
        let before = nutrients(&sim).to_vec();
        sim.run_ticks(ENV).unwrap();
        let mut crossed = false;
        for (old, new) in before
            .chunks(width as usize)
            .zip(nutrients(&sim).chunks(width as usize))
        {
            crossed |= new[0] > Fx::ZERO;
            assert_eq!(new[1], Fx::ZERO);
            assert!(new.iter().all(|v| *v >= Fx::ZERO));
            assert_eq!(
                old.iter().map(|v| v.raw()).sum::<i32>(),
                new.iter().map(|v| v.raw()).sum::<i32>()
            );
        }
        assert_eq!(crossed, boundary.is_toroidal());
        assert_eq!(sim.external_energy_input_raw(), 0);
        assert_eq!(sim.heat_raw(), 0);
        check_closed(&sim, start);
    }
}

#[test]
fn reefs_block_the_layer_at_both_faces_but_allow_molecular_diffusion() {
    for diffusion in [Fx::ZERO, Fx::from_ratio(1, 8)] {
        let mut cfg = water(SIDE, SIDE);
        cfg.chemistry = cfg
            .chemistry
            .with_diffusion_rate(Field::Nutrients, diffusion);
        let mut sim = Simulation::from_asm(cfg, HALT).unwrap();
        let start = sim.gas_inventory().unwrap().closed_sums();
        sim.run_ticks(ENV).unwrap();
        let mut reef_sites = vec![];
        let mut contacts = [0; 2];
        for y in 0..SIDE {
            let reef = |x| straits_reef(SIDE, SIDE, x, y);
            for x in 0..SIDE {
                let n = sim.world().get_field(Field::Nutrients, x, y).raw();
                if reef(x) {
                    reef_sites.push((x, y));
                    assert_eq!(n, INITIAL);
                } else if reef((x + 1) % SIDE) && !reef((x + SIDE - 1) % SIDE) {
                    assert!(n > INITIAL);
                    contacts[0] += 1;
                } else if !reef((x + 1) % SIDE) && reef((x + SIDE - 1) % SIDE) {
                    assert!(n < INITIAL);
                    contacts[1] += 1;
                }
            }
        }
        assert!(contacts.iter().all(|n| *n > 0));
        sim.run_ticks(ENV).unwrap();
        let changed = reef_sites
            .iter()
            .any(|&(x, y)| sim.world().get_field(Field::Nutrients, x, y).raw() != INITIAL);
        assert_eq!(changed, diffusion != Fx::ZERO);
        check_closed(&sim, start);
    }
}

#[test]
fn older_profiles_leave_uniform_nutrients_untouched() {
    for version in 1..=6 {
        let mut cfg = water(17, 13);
        cfg.set_ruleset_profile(Ruleset::from_version(version).unwrap());
        assert_eq!(cfg.nutrient_drift_at(Tick::ZERO), None);
        let mut sim = Simulation::from_asm(cfg, HALT).unwrap();
        sim.run_ticks(DAY).unwrap();
        assert!(nutrients(&sim).iter().all(|v| v.raw() == INITIAL));
        assert!(sim.audit().balanced);
    }
}

#[test]
fn a_restored_world_with_cells_matches_both_worker_plans() {
    let mut cfg = water(32, 32);
    cfg.initial_cells = 4;
    cfg.chemistry = cfg
        .chemistry
        .with_diffusion_rate(Field::Nutrients, Fx::from_ratio(1, 8));
    cfg.light_cycle = Some(LightCycle {
        period_ticks: 12,
        on_ticks: 8,
        on_level_raw: Q,
        off_level_raw: 0,
    });
    let mut sim = Simulation::from_asm(cfg.clone(), G0_PHOTOTROPH_ASM).unwrap();
    let mut parallel = Simulation::from_asm(cfg, G0_PHOTOTROPH_ASM).unwrap();
    parallel
        .set_execution_runtime(ExecutionRuntime::new(2, 1).unwrap())
        .unwrap();
    let mut restored: Option<Simulation> = None;
    let start = sim.gas_inventory().unwrap().closed_sums();
    for tick in 1..=192 {
        sim.step().unwrap();
        parallel.step().unwrap();
        check_closed(&sim, start);
        assert_eq!(sim.state_hash(), parallel.state_hash(), "repeat at {tick}");
        if tick == 71 {
            let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
            restored = Some(Simulation::from_snapshot_v2(&snapshot).unwrap());
        } else if let Some(other) = &mut restored {
            other.step().unwrap();
        }
        if let Some(other) = &restored {
            assert_eq!(sim.state_hash(), other.state_hash(), "resume at {tick}");
            assert_eq!(nutrients(&sim), nutrients(other));
        }
    }
    assert_eq!(
        sim.state_hash_hex(),
        "4ab7e2cd6d2ad1ea2007399642324580a6a2b80addeea0c55b92e8ae3c8fa28d"
    );
}

#[test]
#[ignore = "full year in the 96x96 straits with no cells"]
fn measure_rich_water_over_a_year() {
    const RICH: i32 = 36 * Q;
    let mut cfg = water(SIDE, SIDE);
    cfg.chemistry = cfg
        .chemistry
        .with_diffusion_rate(Field::Nutrients, Fx::from_ratio(1, 8));
    cfg.chemistry = cfg
        .chemistry
        .with_diffusion_rate(Field::Oxygen, Fx::from_ratio(1, 16))
        .with_diffusion_rate(Field::CarbonDioxide, Fx::from_ratio(1, 16));
    cfg.abiotic.decomposition_rate_q16 = Fx::from_raw(128);
    let mut baseline = cfg.clone();
    baseline.set_ruleset_profile(Ruleset::EcologyV6);
    let mut control = Simulation::from_asm(baseline, HALT).unwrap();
    let mut sim = Simulation::from_asm(cfg, HALT).unwrap();
    let start = sim.gas_inventory().unwrap().closed_sums();
    let water: Vec<_> = (0..SIDE * SIDE)
        .filter(|i| !straits_reef(SIDE, SIDE, i % SIDE, i / SIDE))
        .map(|i| i as usize)
        .collect();
    let mut previous = nutrients(&sim).to_vec();
    println!(
        "water_sites={} total_raw={}",
        water.len(),
        sim.world().field_total_raw(Field::Nutrients)
    );
    for day in 1..=16 {
        // The last tick of a day precedes the next season's first flux.
        let duration = DAY - u64::from(day == 1);
        sim.run_ticks(duration).unwrap();
        control.run_ticks(duration).unwrap();
        assert!(nutrients(&control).iter().all(|v| v.raw() == INITIAL));
        check_closed(&control, start);
        let stock = nutrients(&sim);
        let mut rich = 0;
        let mut new_rich = 0;
        let mut lost = 0;
        for &i in &water {
            let now = stock[i].raw() >= RICH;
            let before = previous[i].raw() >= RICH;
            rich += usize::from(now);
            new_rich += usize::from(now && !before);
            lost += usize::from(!now && before);
        }
        let max = *water.iter().max_by_key(|&&i| stock[i]).unwrap();
        let gained: i64 = stock
            .iter()
            .zip(&previous)
            .map(|(a, b)| i64::from((a.raw() - b.raw()).max(0)))
            .sum();
        println!(
            "day={day} rich={rich} new={new_rich} lost={lost} peak=({}, {}) max_raw={} gained_raw={gained}",
            max % SIDE as usize,
            max / SIDE as usize,
            stock[max].raw()
        );
        assert!(rich > 0 && new_rich > 0 && gained > 0);
        assert!(stock.iter().all(|v| *v >= Fx::ZERO));
        assert_eq!(
            sim.world().field_total_raw(Field::Nutrients),
            i64::from(INITIAL) * i64::from(SIDE * SIDE)
        );
        assert_eq!(sim.external_energy_input_raw(), 0);
        assert_eq!(sim.heat_raw(), 0);
        check_closed(&sim, start);
        previous.copy_from_slice(stock);
    }
    println!(
        "year at {} = {} control={}",
        sim.tick().get(),
        sim.state_hash_hex(),
        control.state_hash_hex()
    );
}
