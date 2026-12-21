//! VIT-224. Eight controlled branches per seed, all from new worlds.
//! cargo test --release -p vitagene-headless --test filter_garden -- --ignored --nocapture --test-threads=1
#[allow(dead_code)]
#[path = "../src/assets.rs"]
mod assets;
#[allow(dead_code)]
#[path = "../src/scenario_json.rs"]
mod scenario_json;
#[allow(dead_code)]
#[path = "../src/scenario_shared.rs"]
mod scenario_shared;
#[path = "filter_garden/summary.rs"]
mod summary;

use assets::AssetResolver;
use scenario_shared::{apply_scenario, load_founders, parse_scenario_str, validate_scenario};
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::PathBuf;
use vitagene_cell::units::Q_RAW;
use vitagene_core::{CellId, Fx};
use vitagene_genome::assemble;
use vitagene_scheduler::{GasFailure, HOST_WORLD_ID, Ruleset, SimConfig, Simulation};
use vitagene_world::FieldChannel::{Oxygen, Toxins};

const MAP: &str = "scenarios/filter_garden.json";
const PAIRS: usize = 8;
const PARTNERS: usize = PAIRS * 2;
const FOUNDERS: usize = PARTNERS + 2;
const DAY: u64 = 300;
const DETOX: u8 = 6;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Design {
    near: bool,
    filtration: bool,
    hunt: bool,
}
impl Design {
    const GAME: Self = Self {
        near: true,
        filtration: true,
        hunt: true,
    };
    fn variants() -> impl Iterator<Item = Self> {
        (0..8).map(|id| Self {
            near: id & 1 == 0,
            filtration: id & 2 == 0,
            hunt: id & 4 == 0,
        })
    }
    fn name(self) -> String {
        format!(
            "{}{}{}",
            if self.near { "N" } else { "F" },
            if self.filtration { "+" } else { "-" },
            if self.hunt { "H" } else { "0" }
        )
    }
}

// VM controls only exist in newly constructed worlds. Each substitute writes
// to the unused R15 and preserves instruction count and cost (2u, 3u).
fn program(file: &str, source: &str, d: Design) -> String {
    let source = source.to_owned();
    if file.ends_with("filter.asm") && !d.filtration {
        assert!(!source.contains("R15"));
        assert_eq!(source.matches("ABSORB 5, R0").count(), 1);
        assert_eq!(source.matches("CONVERT R0, 5, 0").count(), 1);
        return source
            .replace("ABSORB 5, R0", "LOAD R15, #0")
            .replace("CONVERT R0, 5, 0", "LOAD R15, #0");
    }
    if file.ends_with("g19_needle.asm") && !d.hunt {
        assert!(!source.contains("R15"));
        assert_eq!(source.matches("DIGEST R1, R0").count(), 2);
        return source.replace("DIGEST R1, R0", "GRADIENT LIGHT -> R15");
    }
    source
}

fn start(seed: u64, d: Design) -> Simulation {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let resolver = AssetResolver::new(None, None, None, root.clone());
    let loaded = resolver
        .load_scenario(root.join(MAP).to_str().unwrap())
        .unwrap();
    let file = parse_scenario_str(&loaded.source).unwrap();
    validate_scenario(&file).unwrap();
    let mut cfg = SimConfig::default();
    apply_scenario(&mut cfg, &file);
    assert_eq!(cfg.ruleset, Ruleset::EcologyV4);
    assert_eq!(cfg.light_cycle.unwrap().period_ticks, DAY);
    cfg.seed = seed;
    let input = load_founders(&resolver, None, Some(&file), loaded.dir.as_deref(), &cfg).unwrap();
    let mut positions = input.positions.unwrap();
    let genomes = input
        .roster
        .iter()
        .enumerate()
        .map(|(i, (path, src))| {
            let expected = match i {
                0..PAIRS => "g23_meadow.asm",
                PAIRS..PARTNERS => "filter.asm",
                _ => "g19_needle.asm",
            };
            assert!(path.ends_with(expected));
            let gene = assemble(&program(path, src, d)).unwrap();
            assert_eq!(
                gene.instruction_count(),
                assemble(src).unwrap().instruction_count()
            );
            gene
        })
        .collect::<Vec<_>>();
    assert_eq!(positions.len(), FOUNDERS);
    if !d.near {
        for pos in &mut positions[PAIRS..PARTNERS] {
            pos.y = pos.y.saturating_add(Fx::from_int(10));
        }
    }
    Simulation::new_with_founders_at(cfg, &genomes, Some(&positions)).unwrap()
}

// Separate the eight fixed field sites from the two lineages, whose cells
// can move and whose genomes can change. IDs are local to a single simulation.
#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
struct Phase {
    samples: u64,
    local_x_raw: i64,
    local_o2_raw: i64,
    gas_attempts: u64,
    gas_refusals: u64,
    o2_refusals: u64,
    mat_photos: u64,
    mat_breaths: u64,
    filter_breaths: u64,
    rinse_o2_refusals: u64,
    rinse_successes: u64,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
struct Window {
    day: Phase,
    night: Phase,
    uptake_raw: i64,
    converted_raw: i64,
    founder_x_damage_raw: [i64; 2],
    bites: u64,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
struct Checkpoint {
    tick: u64,
    hash: String,
    founder_deaths: [Option<u64>; PARTNERS],
    live_founders: [u32; 2],
    descendants: [u32; 2],
    surviving_pairs: u32,
    hunters: u32,
    water_raw: i64,
    body_raw: i64,
    filter_stock_raw: i64,
    diversity: usize,
    bonds: usize,
    window: Window,
}

struct Garden {
    sim: Simulation,
    plots: [(u32, u32); PAIRS],
    roots: Vec<usize>,
    deaths: [Option<u64>; PARTNERS],
    closed: [i128; 3],
    window: Window,
}

impl Garden {
    fn new(sim: Simulation) -> Self {
        let at = |i: usize| sim.cells().get(CellId(i as u64 + 1)).unwrap().position;
        let size = sim.world().cell_size().raw();
        let tile = |n: Fx| u32::try_from(n.raw() / size).unwrap();
        let plots = std::array::from_fn(|i| (tile(at(i).x), tile(at(i).y)));
        let closed = sim.gas_inventory().unwrap().closed_sums();
        Self {
            sim,
            plots,
            roots: (0..=FOUNDERS).collect(),
            deaths: [None; PARTNERS],
            closed,
            window: Window::default(),
        }
    }

    fn step(&mut self) {
        self.sim.step().unwrap();
        let tick = self.sim.tick();
        let capture = self.sim.tick_capture();
        // Division is the only route to a new cell after genesis.
        for b in &capture.divisions {
            assert_eq!(b.child_cell_id, self.roots.len() as u64);
            self.roots.push(self.roots[b.parent_cell_id as usize]);
        }
        for death in &capture.deaths {
            if let Some(record) = self.deaths.get_mut(death.cell_id as usize - 1) {
                assert!(record.replace(tick.get()).is_none());
            }
        }
        for hit in &capture.toxin_damage {
            let id = hit.cell_id.0 as usize;
            if id <= PARTNERS {
                self.window.founder_x_damage_raw[(id - 1) / PAIRS] += i64::from(hit.applied_raw);
            }
        }
        self.window.bites += capture.contacts.iter().filter(|hit| hit.digest).count() as u64;
        let phase = if self.sim.config().light_cycle.unwrap().level_raw_at(tick) > 0 {
            &mut self.window.day
        } else {
            &mut self.window.night
        };
        for &(x, y) in &self.plots {
            phase.samples += 1;
            phase.local_x_raw += i64::from(self.sim.world().get_field(Toxins, x, y).raw());
            phase.local_o2_raw += i64::from(self.sim.world().get_field(Oxygen, x, y).raw());
        }
        self.window.uptake_raw += self.sim.gas_activity().toxin_absorbed_raw;
        for flow in &self.sim.gas_activity().flows {
            let Some(id) = flow.cell_id else { continue };
            let root = self.roots[id.0 as usize];
            if flow.reaction_id == DETOX {
                self.window.converted_raw += flow.amount_raw;
            }
            // The denominator admits a reaction only if its non-gas inputs fit.
            if matches!(
                flow.failure,
                Some(GasFailure::Reaction | GasFailure::Temperature)
            ) {
                continue;
            }
            phase.gas_attempts += 1;
            phase.gas_refusals += u64::from(flow.failure.is_some());
            let o2 = flow.failure == Some(GasFailure::Oxygen);
            phase.o2_refusals += u64::from(o2);
            if root <= PAIRS {
                phase.mat_photos += u64::from(flow.reaction_id == 0 && flow.amount_raw > 0);
                phase.mat_breaths += u64::from(flow.reaction_id == 1 && flow.amount_raw > 0);
            } else if root <= PARTNERS {
                phase.filter_breaths += u64::from(flow.reaction_id == 1 && flow.amount_raw > 0);
                if flow.reaction_id == DETOX {
                    phase.rinse_o2_refusals += u64::from(o2);
                    phase.rinse_successes += u64::from(flow.amount_raw > 0);
                }
            }
        }
    }

    fn checkpoint(&self) -> Checkpoint {
        let sim = &self.sim;
        let audit = sim.audit();
        assert!(audit.balanced);
        assert_eq!(sim.gas_inventory().unwrap().closed_sums(), self.closed);
        let mut live_founders = [0; 2];
        let mut descendants = [0; 2];
        let mut hunters = 0;
        let mut filter_stock_raw = 0;
        let mut body_raw = 0;
        let mut genomes = BTreeSet::new();
        for cell in sim.cells().iter() {
            let id = cell.id.0 as usize;
            let root = self.roots[id];
            genomes.insert(cell.genome);
            body_raw += i64::from(cell.x_raw);
            if root > PARTNERS {
                hunters += 1;
                continue;
            }
            if root > PAIRS {
                filter_stock_raw += i64::from(cell.x_raw);
            }
            let tally = if id <= PARTNERS {
                &mut live_founders
            } else {
                &mut descendants
            };
            tally[(root - 1) / PAIRS] += 1;
        }
        let water_raw = sim.world().field_total_raw(Toxins);
        assert_eq!(audit.matter_by_resource[5], water_raw + body_raw);
        let surviving_pairs = (0..PAIRS)
            .filter(|&i| self.deaths[i].is_none() && self.deaths[i + PAIRS].is_none())
            .count() as u32;
        Checkpoint {
            tick: sim.tick().get(),
            hash: sim.state_hash_hex(),
            founder_deaths: self.deaths,
            live_founders,
            descendants,
            surviving_pairs,
            hunters,
            water_raw,
            body_raw,
            filter_stock_raw,
            diversity: genomes.len(),
            bonds: sim.bonds().len(),
            window: self.window.clone(),
        }
    }
}

#[test]
fn same_slots_fixed_plots_and_repeatable_branches() {
    let baseline = Garden::new(start(42, Design::GAME));
    assert_eq!(
        baseline.plots.into_iter().collect::<BTreeSet<_>>().len(),
        PAIRS
    );
    for d in Design::variants() {
        let mut world = Garden::new(start(42, d));
        assert_eq!(world.plots, baseline.plots);
        assert_eq!(world.sim.config(), baseline.sim.config());
        for (pair, cell) in baseline.sim.cells().iter().zip(world.sim.cells().iter()) {
            let id = cell.id.0 as usize;
            let is_filter = (PAIRS + 1..=PARTNERS).contains(&id);
            let shift = if is_filter && !d.near {
                Fx::from_int(10)
            } else {
                Fx::ZERO
            };
            assert_eq!(pair.position.x, cell.position.x);
            assert_eq!(pair.position.y.saturating_add(shift), cell.position.y);
            for field in [Oxygen, Toxins] {
                assert_eq!(
                    baseline.sim.world().sample_field(field, pair.position),
                    world.sim.world().sample_field(field, cell.position)
                );
            }
        }
        // Split between metabolism pulses with live cells and pending actions.
        for _ in 0..137 {
            world.step();
        }
        let snapshot = world.sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
        let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
        for _ in 137..DAY {
            world.step();
            restored.step().unwrap();
        }
        assert_eq!(world.sim.state_hash(), restored.state_hash());
        let row = world.checkpoint();
        assert_eq!(row.window.bites > 0, d.hunt);
        assert_eq!(row.window.uptake_raw > 0, d.filtration);
        assert_eq!(row.window.converted_raw > 0, d.filtration);
        assert_eq!(row.window.day.samples, 240 * PAIRS as u64);
        assert_eq!(row.window.night.samples, 60 * PAIRS as u64);
        assert_eq!(
            row.water_raw + row.body_raw + row.window.converted_raw,
            1024 * Q_RAW
        );
    }
}

fn run(seed: u64, design: Design) -> [Checkpoint; 3] {
    let mut garden = Garden::new(start(seed, design));
    [1, 12, 24].map(|day| {
        while garden.sim.tick().get() < day * DAY {
            garden.step();
        }
        let row = garden.checkpoint();
        let key = design.name();
        println!(
            "GARDEN {seed} {key} {day} {}",
            serde_json::to_string(&row).unwrap()
        );
        if day == 12 {
            garden.window = Window::default();
        }
        row
    })
}

#[test]
#[ignore = "32 matched starts, 8 worlds per start, 24 days"]
fn sweep() {
    summary::screen();
}

#[test]
#[ignore = "published garden and the seven matched controls"]
fn showcase() {
    for d in Design::variants() {
        run(42, d);
    }
}
