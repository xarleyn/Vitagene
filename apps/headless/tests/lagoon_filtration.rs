//! VIT-223. Filter Bay, paired from genesis, without edits to a running world.
//! cargo test --release -p vitagene-headless --test lagoon_filtration -- --ignored --nocapture
//! VIT223_MAP=1 also prints the row-major water grid and live filter positions.
#![allow(dead_code)]

#[path = "../src/assets.rs"]
mod assets;
#[path = "../src/scenario_json.rs"]
mod scenario_json;
#[path = "../src/scenario_shared.rs"]
mod scenario_shared;

use assets::AssetResolver;
use scenario_shared::{
    FounderLoad, apply_scenario, load_founders, parse_scenario_str, validate_scenario,
};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::PathBuf;
use vitagene_cell::units::Q_RAW;
use vitagene_core::{CellId, Fx, Vec2};
use vitagene_genome::assemble;
use vitagene_scheduler::{DamageKind, GasFailure, Ruleset, SimConfig, Simulation};
use vitagene_world::FieldChannel::Toxins;

const BAY: &str = "scenarios/filter_bay.json";
const PHOTO: u8 = 0; // ADR-0034: CO2 and light to fuel and O2.
const DETOX: u8 = 6; // ADR-0034: X + O2 -> N + CO2.
const X: usize = 5; // ADR-0009: X in both water and living cells.
const FIRST_WINDOW: u64 = 30;
const NEIGHBOR_RADIUS: Fx = Fx::from_int(4);
const DAY: u64 = 300;
const INITIAL_TRIAL: u64 = 12 * DAY;
const LONG_TRIAL: u64 = 120 * DAY;
const SAMPLES: &[u64] = &[
    0,
    6,
    FIRST_WINDOW,
    60,
    120,
    DAY,
    600,
    1200,
    INITIAL_TRIAL,
    5400,
    7200,
    10_800,
    14_400,
    18_000,
    24_000,
    30_000,
    LONG_TRIAL,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Off,
    Store,
    Filter,
}

fn program(source: &str, mode: Mode) -> String {
    let mut result = source.to_owned();
    assert!(!source.contains("R15"));
    // Keep instruction count and VM cost. Disable conversion alone to tell
    // temporary transport into a body from actual removal of X.
    for (op, disable) in [
        ("ABSORB 5, R0", mode == Mode::Off),
        ("CONVERT R0, 5, 0", mode != Mode::Filter),
    ] {
        assert_eq!(source.matches(op).count(), 1);
        if disable {
            result = result.replace(op, "LOAD R15, #0");
        }
    }
    assert_eq!(
        assemble(source).unwrap().instruction_count(),
        assemble(&result).unwrap().instruction_count()
    );
    result
}

fn setup() -> (FounderLoad, SimConfig) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let resolver = AssetResolver::new(None, None, None, root.clone());
    let input = resolver
        .load_scenario(root.join(BAY).to_str().unwrap())
        .unwrap();
    let file = parse_scenario_str(&input.source).unwrap();
    validate_scenario(&file).unwrap();
    let mut config = SimConfig::default();
    apply_scenario(&mut config, &file);
    assert_eq!(config.ruleset, Ruleset::EcologyV4);
    let founders =
        load_founders(&resolver, None, Some(&file), input.dir.as_deref(), &config).unwrap();
    (founders, config)
}

#[derive(Default, Debug)]
struct Flux {
    uptake: i64,
    emitted: i64,
    converted: i64,
    by_filters: i64,
    oxygen_failures: u64,
    synthesized: i64,
    returned_at_death: i64,
}

struct Trial {
    sim: Simulation,
    filters: BTreeSet<CellId>,
    mantle: BTreeSet<CellId>,
    needles: BTreeSet<CellId>,
    sails: BTreeSet<CellId>,
    last_meal: Option<u64>,
    last_photo: Option<u64>,
    neighbors: BTreeSet<CellId>,
    initial_water: i64,
    closed: [i128; 3],
    flux: Flux,
    requested: i64,
    applied: i64,
}

impl Trial {
    fn new(sim: Simulation, filters: BTreeSet<CellId>, mantle: BTreeSet<CellId>) -> Self {
        assert!(!filters.is_empty());
        let initial_water = sim.world().field_total_raw(Toxins);
        assert_eq!(sim.audit().matter_by_resource[X], initial_water);
        let closed = sim.gas_inventory().unwrap().closed_sums();
        // Fix the exposed cohort before the first tick. Neither survival
        // nor later movement can change membership.
        let neighbors = sim
            .cells()
            .iter()
            .filter(|c| {
                !filters.contains(&c.id)
                    && sim.world().sample_field(Toxins, c.position).raw() > 0
                    && sim
                        .world()
                        .query_radius(c.position, NEIGHBOR_RADIUS)
                        .iter()
                        .any(|id| filters.contains(id))
            })
            .map(|c| c.id)
            .collect::<BTreeSet<_>>();
        assert!(!neighbors.is_empty());
        Self {
            sim,
            filters,
            mantle,
            needles: BTreeSet::new(),
            sails: BTreeSet::new(),
            last_meal: None,
            last_photo: None,
            neighbors,
            initial_water,
            closed,
            flux: Flux::default(),
            requested: 0,
            applied: 0,
        }
    }

    fn bay(seed: u64, mode: Mode) -> Self {
        let (founders, mut cfg) = setup();
        // Vary the mutation stream only. Keep the two patch centers fixed.
        cfg.seed = seed;
        let genomes: Vec<_> = founders
            .roster
            .iter()
            .map(|(path, src)| {
                if path.ends_with("filter.asm") {
                    assemble(&program(src, mode)).unwrap()
                } else {
                    assemble(src).unwrap()
                }
            })
            .collect();
        let sim =
            Simulation::new_with_founders_at(cfg, &genomes, founders.positions.as_deref()).unwrap();
        let family = |name: &str| {
            sim.cells()
                .iter()
                .zip(founders.roster.iter().cycle())
                .filter_map(|(c, (path, _))| path.ends_with(name).then_some(c.id))
                .collect::<BTreeSet<_>>()
        };
        let filters = family("filter.asm");
        let mantle = family("mantle.asm");
        let needles = family("g19_needle.asm");
        let sails = family("ink_sail.asm");
        let mut trial = Self::new(sim, filters, mantle);
        trial.needles = needles;
        trial.sails = sails;
        trial
    }

    fn pair(mode: Mode, anoxic_darkness: bool) -> Self {
        let (founders, mut cfg) = setup();
        // Same initial X as the inside of a patch, but uniform. No producers,
        // no mutations, and a stationary neighbor without repair or armor.
        cfg.toxins_uniform_raw = cfg.abiotic.toxin_patches.take().unwrap().inside_raw;
        if anoxic_darkness {
            cfg.light_cycle = None;
            cfg.light_uniform_raw = 0;
            cfg.abiotic.oxygen_uniform_raw = 0;
        }
        cfg.offspring.mutation_enabled = false;
        cfg.initial_cells = 2;
        cfg.max_cells = 2;
        let (_, filter) = founders
            .roster
            .iter()
            .find(|(path, _)| path.ends_with("filter.asm"))
            .unwrap();
        let genomes = [
            assemble(&program(filter, mode)).unwrap(),
            assemble("GENE Still\n    HALT\nEND").unwrap(),
        ];
        let positions = [Vec2::from_ints(9, 10), Vec2::from_ints(11, 10)];
        let sim = Simulation::new_with_founders_at(cfg, &genomes, Some(&positions)).unwrap();
        Self::new(sim, BTreeSet::from([CellId(1)]), BTreeSet::new())
    }

    fn step(&mut self, exposed: &BTreeSet<CellId>) {
        self.sim.step().unwrap();
        let capture = self.sim.tick_capture();
        for birth in &capture.divisions {
            for family in [
                &mut self.filters,
                &mut self.mantle,
                &mut self.needles,
                &mut self.sails,
            ] {
                if family.contains(&CellId(birth.parent_cell_id)) {
                    family.insert(CellId(birth.child_cell_id));
                }
            }
        }
        let gas = self.sim.gas_activity();
        if gas
            .bites
            .iter()
            .any(|b| b.fuel_raw + b.biomass_raw + b.membrane_raw > 0)
        {
            self.last_meal = Some(self.sim.tick().get());
        }
        if gas
            .flows
            .iter()
            .any(|f| f.reaction_id == PHOTO && f.amount_raw > 0)
        {
            self.last_photo = Some(self.sim.tick().get());
        }
        self.flux.uptake += gas.toxin_absorbed_raw;
        for flow in gas.flows.iter().filter(|f| f.reaction_id == DETOX) {
            if let Some(reason) = flow.failure {
                assert_eq!(flow.amount_raw, 0);
                self.flux.oxygen_failures += u64::from(reason == GasFailure::Oxygen);
                continue;
            }
            assert_eq!(flow.amount_raw, Q_RAW);
            self.flux.converted += flow.amount_raw;
            if self.filters.contains(&flow.cell_id.unwrap()) {
                self.flux.by_filters += flow.amount_raw;
            }
        }
        for d in &capture.damage {
            if d.kind == DamageKind::Toxin && exposed.contains(&d.cell_id) {
                self.requested += i64::from(d.requested_raw);
                self.applied += i64::from(d.applied_raw);
            }
        }
        for death in &capture.deaths {
            self.filters.remove(&CellId(death.cell_id));
            self.mantle.remove(&CellId(death.cell_id));
            self.needles.remove(&CellId(death.cell_id));
            self.sails.remove(&CellId(death.cell_id));
        }
        self.flux.emitted += capture
            .excretions
            .iter()
            .map(|e| i64::from(e.amount_raw))
            .sum::<i64>();
        let water = self.sim.world().field_total_raw(Toxins);
        let body = self
            .sim
            .cells()
            .iter()
            .map(|c| i64::from(c.x_raw))
            .sum::<i64>();
        // No external input, X decay or transport outside these two pools.
        // The returned stock and new synthesis are inferred, not VM intents.
        let returned = water + self.flux.uptake - self.initial_water - self.flux.emitted;
        let synthesized = water + body + self.flux.converted - self.initial_water;
        assert!(returned >= self.flux.returned_at_death);
        if capture.deaths.is_empty() {
            assert_eq!(returned, self.flux.returned_at_death);
        }
        assert!(synthesized >= self.flux.synthesized);
        assert_eq!(synthesized % Q_RAW, 0);
        self.flux.returned_at_death = returned;
        self.flux.synthesized = synthesized;
    }

    fn live_neighbors(&self) -> usize {
        self.neighbors
            .iter()
            .filter(|id| self.sim.cells().get(**id).is_some())
            .count()
    }

    fn report(&self, mode: Mode, map: bool) {
        let audit = self.sim.audit();
        assert!(audit.balanced, "{audit:?}");
        assert_eq!(audit.external_matter_input_raw, 0);
        assert_eq!(self.sim.gas_inventory().unwrap().closed_sums(), self.closed);
        assert_eq!(self.sim.counters().toxin_excreted_raw, self.flux.emitted);
        let water = self.sim.world().field_total_raw(Toxins);
        let body = audit.matter_by_resource[X] - water;
        assert_eq!(
            body,
            self.sim
                .cells()
                .iter()
                .map(|c| i64::from(c.x_raw))
                .sum::<i64>()
        );
        let stored = self
            .filters
            .iter()
            .map(|id| i64::from(self.sim.cells().get(*id).unwrap().x_raw))
            .sum::<i64>();
        let mut row = json!({
            "mode":format!("{mode:?}"), "seed":self.sim.config().seed, "tick":self.sim.tick().get(),
            "alive":audit.live_cells, "filters":self.filters.len(), "mantle":self.mantle.len(),
            "needles":self.needles.len(), "ink_sails":self.sails.len(),
            "last_meal":self.last_meal,"last_photo":self.last_photo,
            "neighbors":self.neighbors.len(), "surviving_neighbors":self.live_neighbors(),
            "matched_request_raw":self.requested, "matched_damage_raw":self.applied,
            "q_raw":Q_RAW,"initial_x_raw":self.initial_water, "water_raw":water, "body_raw":body,
            "total_x_raw":audit.matter_by_resource[X], "external_matter_raw":audit.external_matter_input_raw,
            "matter_residual_raw":audit.matter_residual_raw, "energy_residual_raw":audit.energy_residual_raw,
            "filter_stock_raw":stored, "absorbed_raw":self.flux.uptake,
            "converted_raw":self.flux.converted, "converted_by_filters_raw":self.flux.by_filters,
            "emitted_raw":self.flux.emitted, "synthesized_raw":self.flux.synthesized,
            "returned_at_death_raw":self.flux.returned_at_death, "oxygen_failures":self.flux.oxygen_failures,
            "hash":self.sim.state_hash_hex()
        });
        if map {
            let world = self.sim.world();
            row["width"] = json!(world.width_cells());
            row["height"] = json!(world.height_cells());
            row["cell_size_raw"] = json!(self.sim.config().world.cell_size.raw());
            let grid: Vec<_> = world
                .fields()
                .current(Toxins)
                .iter()
                .map(|v| v.raw())
                .collect();
            assert_eq!(
                grid.len(),
                (world.width_cells() * world.height_cells()) as usize
            );
            assert_eq!(grid.iter().map(|&v| i64::from(v)).sum::<i64>(), water);
            row["water_map_raw"] = json!(grid);
            row["filters_xy_raw"] = json!(
                self.filters
                    .iter()
                    .map(|id| {
                        let p = self.sim.cells().get(*id).unwrap().position;
                        [p.x.raw(), p.y.raw()]
                    })
                    .collect::<Vec<_>>()
            );
        }
        println!("\n{row}");
    }
}

#[test]
fn sensitive_neighbor_and_the_difference_between_storage_and_conversion() {
    let mut damage_without_uptake = None;
    let mut setup = None;
    for mode in [Mode::Off, Mode::Store, Mode::Filter] {
        let mut trial = Trial::pair(mode, false);
        let initial = trial.sim.audit();
        assert_eq!(setup.get_or_insert_with(|| initial.clone()), &initial);
        let exposed = trial.neighbors.clone();
        assert_eq!(exposed, BTreeSet::from([CellId(2)]));
        let mut death_tick = None;
        for tick in 1..=90 {
            trial.step(&exposed);
            if trial.live_neighbors() == 0 && death_tick.is_none() {
                death_tick = Some(tick);
            }
            if tick == 6 {
                let expected = if mode == Mode::Off { 0 } else { Q_RAW };
                assert_eq!(trial.flux.uptake, expected);
                assert_eq!(
                    trial.initial_water - trial.sim.world().field_total_raw(Toxins),
                    expected
                );
                assert_eq!(
                    trial.flux.converted,
                    if mode == Mode::Filter { Q_RAW } else { 0 }
                );
                assert_eq!(
                    trial.sim.audit().matter_by_resource[X],
                    trial.initial_water - trial.flux.converted
                );
            }
            if tick == FIRST_WINDOW {
                assert_eq!(trial.live_neighbors(), 1);
                trial.report(mode, false);
                if mode == Mode::Off {
                    damage_without_uptake = Some(trial.applied);
                } else {
                    assert!(trial.applied < damage_without_uptake.unwrap());
                }
            }
        }
        trial.report(mode, false);
        assert_eq!(trial.flux.emitted, 0);
        assert_eq!(trial.flux.synthesized, 0);
        assert_eq!(trial.flux.returned_at_death, 0);
        assert_eq!(trial.flux.converted, trial.flux.by_filters);
        let body = i64::from(trial.sim.cells().get(CellId(1)).unwrap().x_raw);
        assert_eq!(body + trial.flux.converted, trial.flux.uptake);
        println!("{mode:?} neighbor death tick: {death_tick:?}");
        if mode == Mode::Off {
            assert_eq!(death_tick, Some(32));
            assert_eq!(trial.flux.uptake, 0);
        } else {
            assert!(death_tick.unwrap() > 32);
            if mode == Mode::Store {
                assert_eq!(trial.flux.converted, 0);
                assert_eq!(body, 8 * Q_RAW);
            } else {
                assert!(trial.flux.converted > 8 * Q_RAW);
            }
        }
    }
}

#[test]
fn oxygen_failure_is_not_conversion_and_death_returns_the_stock() {
    let mut trial = Trial::pair(Mode::Filter, true);
    let exposed = trial.neighbors.clone();
    for _ in 0..600 {
        trial.step(&exposed);
        if trial.filters.is_empty() {
            break;
        }
    }
    assert!(trial.filters.is_empty());
    assert!(trial.flux.oxygen_failures > 0);
    assert!(trial.flux.uptake > 0);
    assert_eq!(trial.flux.uptake, trial.flux.returned_at_death);
    assert_eq!(trial.flux.converted, 0);
    assert_eq!(
        trial.initial_water,
        trial.sim.world().field_total_raw(Toxins)
    );
    trial.report(Mode::Filter, false);
}

fn compare_bay(seed: u64, ticks: u64) {
    let mut off = Trial::bay(seed, Mode::Off);
    let mut active = Trial::bay(seed, Mode::Filter);
    assert_eq!(off.sim.config(), active.sim.config());
    assert_eq!(off.sim.audit(), active.sim.audit());
    let positions = |trial: &Trial| {
        trial
            .sim
            .cells()
            .iter()
            .map(|c| (c.id, c.position))
            .collect::<Vec<_>>()
    };
    assert_eq!(positions(&off), positions(&active));
    assert_eq!(off.filters, active.filters);
    assert_eq!(off.neighbors, active.neighbors);
    assert_eq!(off.initial_water, active.initial_water);
    assert_eq!(active.initial_water, 392 * Q_RAW);
    let map = ticks > FIRST_WINDOW && std::env::var("VIT223_MAP").as_deref() == Ok("1");
    let mut exposed = off.neighbors.clone();
    for tick in 0..=ticks {
        if tick > 0 {
            off.step(&exposed);
            active.step(&exposed);
            // Stop counting damage for a pair as soon as either copy dies.
            exposed.retain(|id| {
                off.sim.cells().get(*id).is_some() && active.sim.cells().get(*id).is_some()
            });
        }
        if SAMPLES.contains(&tick) {
            off.report(Mode::Off, map);
            active.report(Mode::Filter, map);
        }
        if tick == FIRST_WINDOW {
            assert_eq!(off.flux.uptake, 0);
            assert_eq!(off.flux.converted, 0);
            assert!(active.flux.by_filters > 0);
            assert!(active.flux.uptake > active.flux.converted);
            assert!(active.requested < off.requested);
            assert!(active.applied < off.applied);
        }
        if tick == INITIAL_TRIAL {
            assert!(!active.filters.is_empty() && !active.mantle.is_empty());
            assert!(
                active.sim.world().field_total_raw(Toxins)
                    < off.sim.world().field_total_raw(Toxins)
            );
            assert!(active.applied < off.applied);
        }
    }
    if ticks == FIRST_WINDOW {
        for (trial, mode) in [(off, Mode::Off), (active, Mode::Filter)] {
            let mut repeat = Trial::bay(seed, mode).sim;
            repeat.run_ticks(ticks).unwrap();
            assert_eq!(trial.sim.state_hash(), repeat.state_hash());
        }
    } else if ticks == LONG_TRIAL {
        assert!(!active.filters.is_empty() && !active.needles.is_empty());
        assert!(active.last_photo.is_some_and(|t| t > ticks - DAY));
        assert!(active.last_meal.is_some_and(|t| t > ticks - DAY));
    }
}

#[test]
fn bay_is_measurable_at_the_first_window() {
    compare_bay(42, FIRST_WINDOW);
}

#[test]
#[ignore = "VIT-223 paired trials of the shipped Filter Bay"]
fn bay_with_mutations_and_new_sources() {
    for seed in [42, 43, 44] {
        compare_bay(seed, LONG_TRIAL);
    }
}

#[test]
#[ignore = "Trace changed genomes and account for every VM fault on the 120-day run"]
fn filter_bay_founder_programs_stay_fault_free() {
    use std::collections::BTreeMap;
    use vitagene_scheduler::TickCapturePlan;

    let mut sim = Trial::bay(42, Mode::Filter).sim;
    let original: BTreeSet<_> = sim.cells().iter().map(|c| c.genome).collect();
    let mut faults = BTreeMap::new();
    for _ in 0..LONG_TRIAL {
        let instruction_cells = sim
            .cells()
            .iter()
            .filter(|c| !original.contains(&c.genome))
            .map(|c| c.id)
            .collect();
        sim.set_capture_plan(TickCapturePlan { instruction_cells });
        sim.step().unwrap();
        for entry in &sim.tick_capture().entries {
            if let Some(reason) = entry.fault {
                assert!(!original.contains(&entry.genome_id));
                *faults.entry((entry.opcode, reason)).or_insert(0_u64) += 1;
            }
        }
    }
    println!("Changed programs (opcode, fault) {faults:?}");
    assert_eq!(faults.values().sum::<u64>(), sim.counters().vm_faults);
    // Same state as the untraced run of the shipped recipe.
    assert_eq!(
        sim.state_hash_hex(),
        "ca70a6fe8b6c9dc24b8d819eae56004c3628a5a9577531505310b7cb74b24166"
    );
}
