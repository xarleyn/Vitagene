//! VIT-221. Reproducible, isolated trials defined in breathing-lagoon-trials.md.
//! Opt in with an empty VIT221_OUT directory and --ignored --test-threads=3.
#![allow(dead_code)]

#[path = "../src/assets.rs"]
mod assets;
#[path = "../src/scenario_json.rs"]
mod scenario_json;
#[path = "../src/scenario_shared.rs"]
mod scenario_shared;

use assets::AssetResolver;
use scenario_shared::{apply_scenario, load_founders, parse_scenario_str, validate_scenario};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use vitagene_core::{CellId, Fx, GenomeId};
use vitagene_genome::assemble;
use vitagene_persistence::{CommitRequest, WorldRepository};
use vitagene_scheduler::{
    GasFailure, HOST_BRANCH_ID, HOST_WORLD_ID, Ruleset, SimConfig, Simulation,
};
use vitagene_world::FieldChannel;

const DAY: u64 = 300;
const LONG: u64 = 60;
const SHORT: u64 = 6;
const CROSS_CHECK: u64 = 60;
const SIDE: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Variant {
    Baseline,
    Mutations,
    NoLightCapture,
    NoGrazing,
    NoCellRecycling,
    NoDecay,
    NoGasDiffusion,
}

use Variant::*;

impl Variant {
    fn days(self) -> u64 {
        if matches!(self, Baseline | Mutations) {
            LONG
        } else {
            SHORT
        }
    }

    fn launch(self, seed: u64) -> Simulation {
        let dir = tempfile::tempdir().unwrap();
        let resolver = AssetResolver::new(None, None, None, dir.path().to_path_buf());
        let input = resolver
            .load_scenario("scenarios/breathing_lagoon.json")
            .unwrap();
        assert!(input.dir.is_none());
        let file = parse_scenario_str(&input.source).unwrap();
        validate_scenario(&file).unwrap();
        let mut cfg = SimConfig::default();
        apply_scenario(&mut cfg, &file);
        assert_eq!(cfg.ruleset, Ruleset::EcologyV4);
        assert_eq!(cfg.light_cycle.unwrap().period_ticks, DAY);
        assert_eq!(cfg.light_cycle.unwrap().on_ticks, 240);
        assert_eq!((cfg.initial_cells, cfg.max_cells), (64, 320));
        assert_eq!(cfg.offspring.mutation_rate_ppm, 20_000);
        cfg.seed = seed;
        cfg.abiotic.oxygen_patches.as_mut().unwrap().seed = seed;
        cfg.offspring.mutation_enabled = self == Mutations;
        if self == NoDecay {
            cfg.abiotic.decomposition_rate_q16 = Fx::ZERO;
        }
        if self == NoGasDiffusion {
            cfg.chemistry = cfg
                .chemistry
                .with_diffusion_rate(FieldChannel::Oxygen, Fx::ZERO)
                .with_diffusion_rate(FieldChannel::CarbonDioxide, Fx::ZERO);
        }
        let founders = load_founders(&resolver, None, Some(&file), None, &cfg).unwrap();
        let (disabled, expected) = match self {
            NoLightCapture => (Some("CONVERT R0, 0, 1"), 14),
            NoGrazing => (Some("DIGEST R1, R2"), 2),
            NoCellRecycling => (Some("CONVERT R0, 4, 0"), 4),
            _ => (None, 0),
        };
        let mut changes = 0;
        let genomes: Vec<_> = founders
            .roster
            .iter()
            .map(|(_, source)| {
                let original = assemble(source).unwrap();
                if let Some(instruction) = disabled {
                    assert!(!source.contains("R8"));
                    changes += source.matches(instruction).count();
                    let variant = assemble(&source.replace(instruction, "LOAD R8, #0")).unwrap();
                    assert_eq!(variant.instruction_count(), original.instruction_count());
                    variant
                } else {
                    original
                }
            })
            .collect();
        assert_eq!(changes, expected);
        let sim =
            Simulation::new_with_founders_at(cfg, &genomes, founders.positions.as_deref()).unwrap();
        assert_eq!(sim.world().width_cells() as usize, SIDE);
        assert_eq!(sim.world().height_cells() as usize, SIDE);
        sim
    }
}

#[derive(Default, Debug, Serialize)]
struct Day {
    day: u64,
    hash: String,
    // NW, NE, SW, SE, with [min O2, max O2, min CO2, max CO2] in each.
    extremes: [[i32; 4]; 4],
    // Gross successful flows indexed by the ADR-0034 reaction ID.
    flow: [i64; 9],
    // Failed attempts in light and darkness, separately for cells and the environment.
    cell_oxygen: [u64; 2],
    water_oxygen: [u64; 2],
    co2_shortage: u64,
    gas_capacity: u64,
    temperature: u64,
    other: u64,
    bites: u64,
    bite_fbm: [i64; 3],
    picked_up: i64,
    built: u64,
    // Living founders, unmodified descendants, changed descendants.
    live: [usize; 3],
    // Living members by founding programme, including descendants.
    families: [usize; 4],
    surviving_roots: usize,
    distinct_genomes: usize,
    bonds: usize,
    births: u64,
    deaths: BTreeMap<String, u64>,
    costs_vm_maintenance_heat: [i64; 3],
    stock_o2_co2_n_u_d: [i64; 5],
}

// Additional descriptive breakdown for VIT-218. The primary outcome still
// uses the pre-registered, run-wide daily measurements.
#[derive(Default, Debug, Serialize)]
struct Cohort {
    entered: u64,
    children: u64,
    deaths: u64,
    last_death_tick: Option<u64>,
    bite_fbm: [i64; 3],
    photosynthesis: i64,
    respiration: i64,
    recycled: i64,
}

#[derive(Clone, Copy)]
struct Descent {
    root: u64,
    family: usize,
    // Founders, unchanged descendants, changed, reverted to root sequence.
    group: usize,
}

struct Ancestry {
    founding_programs: [GenomeId; 4],
    roots: BTreeMap<u64, Descent>,
    cohorts: [[Cohort; 4]; 4],
    built_by_dead: u64,
}

impl Ancestry {
    fn new(sim: &Simulation) -> Self {
        // The embedded roster starts with Meadow, Grazer, Meadow, Skimmer.
        // The tenth founder is Bough.
        let founding_programs = [1, 10, 4, 2].map(|id| sim.cells().get(CellId(id)).unwrap().genome);
        let mut roots = BTreeMap::new();
        let mut cohorts = <[[Cohort; 4]; 4]>::default();
        for c in sim.cells().iter() {
            let family = founding_programs
                .iter()
                .position(|g| *g == c.genome)
                .unwrap();
            roots.insert(
                c.id.raw(),
                Descent {
                    root: c.id.raw(),
                    family,
                    group: 0,
                },
            );
            cohorts[family][0].entered += 1;
        }
        Self {
            founding_programs,
            roots,
            cohorts,
            built_by_dead: 0,
        }
    }

    fn cohort(&mut self, id: u64) -> &mut Cohort {
        let descent = self.roots[&id];
        &mut self.cohorts[descent.family][descent.group]
    }

    fn observe(&mut self, sim: &Simulation, day: &mut Day) {
        for birth in &sim.tick_capture().divisions {
            let parent = self.roots[&birth.parent_cell_id];
            let group = if birth.child_genome_id != self.founding_programs[parent.family] {
                2
            } else if parent.group >= 2 {
                3
            } else {
                1
            };
            self.roots
                .insert(birth.child_cell_id, Descent { group, ..parent });
            self.cohort(birth.parent_cell_id).children += 1;
            self.cohort(birth.child_cell_id).entered += 1;
            day.births += 1;
        }
        for death in &sim.tick_capture().deaths {
            let cohort = self.cohort(death.cell_id);
            cohort.deaths += 1;
            cohort.last_death_tick = Some(death.tick);
            let record = sim.career(CellId(death.cell_id)).unwrap();
            self.built_by_dead += record.counts.built_raw;
            *day.deaths.entry(format!("{:?}", death.cause)).or_default() += 1;
        }
        let gas = sim.gas_activity();
        day.picked_up += gas.detritus_absorbed_raw;
        for bite in &gas.bites {
            day.bites += 1;
            let cohort = self.cohort(bite.eater.raw());
            for (i, amount) in [bite.fuel_raw, bite.biomass_raw, bite.membrane_raw]
                .into_iter()
                .enumerate()
            {
                day.bite_fbm[i] += amount;
                cohort.bite_fbm[i] += amount;
            }
        }
        let night = usize::from(sim.config().light_cycle.unwrap().level_raw_at(sim.tick()) == 0);
        for f in &gas.flows {
            match f.failure {
                None => {
                    day.flow[usize::from(f.reaction_id)] += f.amount_raw;
                    if let Some(id) = f.cell_id {
                        let cohort = self.cohort(id.raw());
                        match f.reaction_id {
                            0 => cohort.photosynthesis += f.amount_raw,
                            1 => cohort.respiration += f.amount_raw,
                            2 => cohort.recycled += f.amount_raw,
                            _ => {}
                        }
                    }
                }
                Some(GasFailure::Oxygen) if f.cell_id.is_some() => day.cell_oxygen[night] += 1,
                Some(GasFailure::Oxygen) => day.water_oxygen[night] += 1,
                Some(GasFailure::CarbonDioxide) => day.co2_shortage += 1,
                Some(GasFailure::GasCapacity) => day.gas_capacity += 1,
                Some(GasFailure::Temperature) => day.temperature += 1,
                Some(GasFailure::Reaction) => day.other += 1,
            }
        }
        if sim.tick().get().is_multiple_of(3) {
            let fields = sim.world().fields();
            let oxygen = fields.current(FieldChannel::Oxygen);
            let carbon = fields.current(FieldChannel::CarbonDioxide);
            for (i, (&o, &c)) in oxygen.iter().zip(carbon).enumerate() {
                let quadrant =
                    usize::from(i % SIDE >= SIDE / 2) + 2 * usize::from(i / SIDE >= SIDE / 2);
                let span = &mut day.extremes[quadrant];
                span[0] = span[0].min(o.raw());
                span[1] = span[1].max(o.raw());
                span[2] = span[2].min(c.raw());
                span[3] = span[3].max(c.raw());
            }
        }
    }

    fn census(&self, sim: &Simulation, day: &mut Day) -> u64 {
        let mut families = BTreeSet::new();
        let mut genomes = BTreeSet::new();
        let mut built = self.built_by_dead;
        for c in sim.cells().iter() {
            let Descent {
                root,
                family,
                group,
            } = self.roots[&c.id.raw()];
            families.insert(root);
            genomes.insert(c.genome);
            assert_eq!(self.founding_programs[family] != c.genome, group == 2);
            day.families[family] += 1;
            day.live[if root == c.id.raw() {
                0
            } else if group != 2 {
                1
            } else {
                2
            }] += 1;
            built += sim.career(c.id).unwrap().counts.built_raw;
        }
        day.surviving_roots = families.len();
        day.distinct_genomes = genomes.len();
        day.bonds = sim.bonds().len();
        built
    }
}

fn costs(sim: &Simulation) -> [i64; 3] {
    let c = sim.counters();
    [
        c.vm_energy_spent_raw,
        c.maintenance_paid_raw,
        sim.audit().heat_raw,
    ]
}

fn audit(sim: &Simulation, sums: [i128; 3]) {
    assert!(sim.audit().balanced, "ledger at tick {}", sim.tick().get());
    assert_eq!(sim.gas_inventory().unwrap().closed_sums(), sums);
}

fn restore(sim: &Simulation) -> Simulation {
    let dir = tempfile::tempdir().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let id = repo
        .commit_snapshot_v2(
            &snapshot,
            CommitRequest::manual(HOST_BRANCH_ID, None, "VIT-221"),
        )
        .unwrap();
    let restored = Simulation::from_snapshot_v2(&repo.load_checkpoint_v2(id).unwrap()).unwrap();
    assert_eq!(sim.state_hash(), restored.state_hash());
    restored
}

#[derive(Serialize)]
struct Trial {
    seed: u64,
    variant: Variant,
    genesis: String,
    initial_hash: String,
    closed: [i128; 3],
    mean_step_ns: u128,
    days: Vec<Day>,
    cohorts: [[Cohort; 4]; 4],
}

fn measure(variant: Variant, seed: u64, sim: &mut Simulation) -> Trial {
    let mut trial = Trial {
        seed,
        variant,
        genesis: sim.genesis_digest_hex(),
        initial_hash: sim.state_hash_hex(),
        closed: sim.gas_inventory().unwrap().closed_sums(),
        mean_step_ns: 0,
        days: Vec::new(),
        cohorts: Default::default(),
    };
    let mut ancestry = Ancestry::new(sim);
    let mut elapsed = Duration::ZERO;
    let mut built_before = 0;
    for day in 1..=variant.days() {
        let mut row = Day {
            day,
            extremes: [[i32::MAX, 0, i32::MAX, 0]; 4],
            ..Day::default()
        };
        let before = costs(sim);
        for _ in 0..DAY {
            let now = Instant::now();
            sim.step().unwrap();
            elapsed += now.elapsed();
            ancestry.observe(sim, &mut row);
        }
        audit(sim, trial.closed);
        let after = costs(sim);
        row.costs_vm_maintenance_heat = std::array::from_fn(|i| after[i] - before[i]);
        let built = ancestry.census(sim, &mut row);
        row.built = built - built_before;
        built_before = built;
        let inv = sim.gas_inventory().unwrap();
        row.stock_o2_co2_n_u_d = [
            inv.oxygen_raw,
            inv.carbon_dioxide_raw,
            inv.nutrients_raw,
            inv.organic_raw,
            sim.audit().matter_detritus_pool_raw,
        ];
        row.hash = sim.state_hash_hex();
        trial.days.push(row);
    }
    assert_eq!(
        sim.counters().births,
        trial.days.iter().map(|r| r.births).sum::<u64>()
    );
    assert_eq!(
        sim.counters().deaths,
        trial
            .days
            .iter()
            .flat_map(|r| r.deaths.values())
            .sum::<u64>()
    );
    trial.mean_step_ns = elapsed.as_nanos() / u128::from(sim.tick().get());
    // These trials assign identity at birth. A future HGT-enabled roster
    // would need to partition a cell's observations at the transfer tick.
    assert_eq!(sim.counters().hgt_integrations, 0);
    trial.cohorts = ancestry.cohorts;
    let rows = trial.cohorts.iter().flatten();
    assert_eq!(
        rows.clone().map(|g| g.children).sum::<u64>(),
        sim.counters().births
    );
    assert_eq!(
        rows.map(|g| g.entered - g.deaths).sum::<u64>(),
        sim.cells().len() as u64
    );
    trial
}

fn repeat(trial: &Trial) {
    let mut sim = trial.variant.launch(trial.seed);
    assert_eq!(sim.state_hash_hex(), trial.initial_hash);
    for sample in &trial.days {
        sim.run_ticks(sample.day * DAY - sim.tick().get()).unwrap();
        audit(&sim, trial.closed);
        assert_eq!(sim.state_hash_hex(), sample.hash, "day {}", sample.day);
        if sample.day == trial.variant.days() / 2 {
            let mut other = restore(&sim);
            for _ in 0..CROSS_CHECK {
                sim.step().unwrap();
                other.step().unwrap();
                assert_eq!(sim.gas_activity(), other.gas_activity());
            }
            assert_eq!(sim.state_hash(), other.state_hash());
            sim = other;
        }
    }
}

fn series(seed: u64) {
    let folder = PathBuf::from(std::env::var_os("VIT221_OUT").expect("set VIT221_OUT"));
    std::fs::create_dir_all(&folder).unwrap();
    let mut file = File::create_new(folder.join(format!("lagoon-{seed}.jsonl"))).unwrap();
    let mut initial = None;
    for variant in [
        Baseline,
        Mutations,
        NoLightCapture,
        NoGrazing,
        NoCellRecycling,
        NoDecay,
        NoGasDiffusion,
    ] {
        eprintln!("{seed} {variant:?} starting");
        let mut sim = variant.launch(seed);
        let positions: Vec<_> = sim.cells().iter().map(|c| c.position).collect();
        let start = (positions, sim.gas_inventory(), sim.audit().energy_pool_raw);
        assert_eq!(initial.get_or_insert_with(|| start.clone()), &start);
        let trial = measure(variant, seed, &mut sim);
        let last = trial.days.last().unwrap();
        eprintln!(
            "{seed} {variant:?} live {:?} families {:?}, {} ns/step, checking repeat",
            last.live, last.families, trial.mean_step_ns
        );
        repeat(&trial);
        serde_json::to_writer(&mut file, &trial).unwrap();
        writeln!(file).unwrap();
        file.flush().unwrap();
    }
}

#[test]
#[ignore = "VIT-221 paired long trials, needs VIT221_OUT"]
fn lagoon_42() {
    series(42);
}
#[test]
#[ignore = "VIT-221 paired long trials, needs VIT221_OUT"]
fn lagoon_43() {
    series(43);
}
#[test]
#[ignore = "VIT-221 paired long trials, needs VIT221_OUT"]
fn lagoon_44() {
    series(44);
}
