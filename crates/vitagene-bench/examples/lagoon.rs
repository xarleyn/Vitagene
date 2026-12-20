//! VIT-210. Paired Lagoon trials. Classify descendants by their founder
//! program, and report unchanged, actively feeding descendants separately.
//! The observer never modifies the world or gives any extra input to cells.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fs;

use serde::Serialize;
use serde_json::json;
use vitagene_core::{Fx, GenomeId, Vec2};
use vitagene_genome::{Genome, Opcode, assemble};
use vitagene_scheduler::{
    Simulation, founder_positions, four_shoals,
    host::{LIVING_ROSTER, OPEN_LAGOON_ROSTER, REFERENCE_GENOMES, desktop_living_simulation},
};
use vitagene_world::World;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const USAGE: &str = "lagoon <seed> <ticks> <every> <width> <initial> <cap> <four_shoals, offset or 0> <original, open_lagoon or slots separated by commas> [index=path.asm ...]";
const RADIUS: Fx = Fx::from_int(4);
const TILE: i32 = 32 * Fx::ONE.raw();

#[derive(Clone, Copy, Default)]
struct Origin {
    group: usize,
    ancestor: u64,
    genome: Option<GenomeId>,
    vm_raw: u64,
}

#[derive(Default, Serialize)]
struct Diet {
    founders: u64,
    births: u64,
    deaths: u64,
    starvation: u64,
    bites: u64,
    sibling_bites: u64,
    same_program_bites: u64,
    other_hunter_bites: u64,
    family_kills: u64,
    family_energy_raw: u64,
    energy_raw: u64,
    last_meal: u64,
    exact_last_meal: u64,
    exact_bites: u64,
    exact_family_bites: u64,
    exact_cycles: u64,
    exact_idle: u64,
    exact_vm_raw: u64,
}

#[derive(Default, Serialize)]
struct Population {
    live: u64,
    exact: u64,
    exact_fed: u64,
    exact_solar: u64,
    exact_with_absorb: u64,
    exact_faults: u64,
    exact_recycling: u64,
    depth: u32,
    exact_depth: u32,
    peak_energy_raw: i32,
    peak_b_raw: i32,
    peak_m_raw: i32,
}

struct Census {
    origins: Vec<Origin>,
    feeding: BTreeSet<usize>,
    totals: BTreeMap<usize, Diet>,
}

impl Census {
    fn start(sim: &Simulation, slots: &[usize]) -> Self {
        let mut census = Self {
            origins: vec![Origin::default()],
            feeding: BTreeSet::new(),
            totals: BTreeMap::new(),
        };
        for (cell, &group) in sim.cells().iter().zip(slots.iter().cycle()) {
            let genome = sim.genomes().get(cell.genome).unwrap();
            if genome
                .genes
                .iter()
                .flat_map(|g| &g.instructions)
                .any(|i| i.opcode() == Some(Opcode::Digest))
            {
                census.feeding.insert(group);
            }
            let id = cell.id.raw();
            census.origins.resize(id as usize + 1, Origin::default());
            census.origins[id as usize] = Origin {
                group,
                ancestor: id,
                genome: Some(cell.genome),
                vm_raw: 0,
            };
            census.totals.entry(group).or_default().founders += 1;
        }
        census
    }

    fn observe(&mut self, sim: &Simulation) {
        let capture = sim.tick_capture();
        let tick = sim.tick().get();
        for event in &capture.divisions {
            let parent = self.origins[event.parent_cell_id as usize];
            self.totals.get_mut(&parent.group).unwrap().births += 1;
            let child = event.child_cell_id as usize;
            assert!(child >= self.origins.len());
            self.origins.resize(child + 1, Origin::default());
            self.origins[child] = Origin {
                vm_raw: 0,
                ..parent
            };
        }
        // A cell may have fed and died during the same tick. Index the
        // capture once, independently of the bounded career archive.
        let mut dead_genomes = BTreeMap::new();
        for event in &capture.deaths {
            dead_genomes.insert(event.cell_id, event.genome_id);
            let origin = self.origins[event.cell_id as usize];
            let row = self.totals.get_mut(&origin.group).unwrap();
            row.deaths += 1;
            row.starvation += u64::from(event.cause.name() == "maintenance_unpaid");
        }
        for hit in capture.contacts.iter().filter(|hit| hit.digest) {
            let source = self.origins[hit.source.raw() as usize];
            let target = self.origins[hit.target.raw() as usize];
            let row = self.totals.get_mut(&source.group).unwrap();
            let energy = u64::try_from(hit.energy_received_raw).unwrap();
            let genome = sim
                .cells()
                .get(hit.source)
                .map(|c| c.genome)
                .or_else(|| dead_genomes.get(&hit.source.raw()).copied())
                .expect("every feeding cell is alive or recorded in this tick's deaths");
            let exact = Some(genome) == source.genome;
            row.bites += 1;
            row.exact_bites += u64::from(exact);
            row.energy_raw += energy;
            if energy > 0 {
                row.last_meal = tick;
                if exact {
                    row.exact_last_meal = tick;
                }
            }
            row.sibling_bites += u64::from(source.ancestor == target.ancestor);
            row.same_program_bites += u64::from(source.group == target.group);
            if self.feeding.contains(&target.group) {
                row.other_hunter_bites += u64::from(source.group != target.group);
                row.family_kills += u64::from(hit.ruptured);
                row.family_energy_raw += energy;
                row.exact_family_bites += u64::from(exact);
            }
        }
        if sim.cadence().is_due(sim.tick(), sim.cadence().genevm_hz) {
            // Compare fuel only for completed, surviving VM opportunities.
            // A resting cell still pays basal and envelope maintenance.
            for cell in sim.cells().iter() {
                let origin = &mut self.origins[cell.id.raw() as usize];
                if cell.birth_tick == sim.tick() || !self.feeding.contains(&origin.group) {
                    continue;
                }
                let vm = sim.career(cell.id).unwrap().counts.vm_raw;
                let spent = vm - origin.vm_raw;
                origin.vm_raw = vm;
                if origin.genome == Some(cell.genome) {
                    let row = self.totals.get_mut(&origin.group).unwrap();
                    row.exact_cycles += 1;
                    row.exact_idle += u64::from(spent == 0);
                    row.exact_vm_raw += spent;
                }
            }
        }
    }

    fn print(&self, sim: &Simulation, last: bool) {
        let mut population = BTreeMap::<usize, Population>::new();
        let frame = sim
            .snapshot_frame(
                sim.tick().get() + 1,
                vitagene_scheduler::HOST_WORLD_ID,
                vitagene_scheduler::HOST_BRANCH_ID,
                0,
            )
            .unwrap();
        let mut neighbors = Vec::new();
        let mut tiles = BTreeSet::new();
        for (cell, shown) in sim.cells().iter().zip(&frame.cells) {
            assert_eq!(cell.id.raw(), shown.cell_id);
            let origin = self.origins[cell.id.raw() as usize];
            let row = population.entry(origin.group).or_default();
            row.live += 1;
            row.depth = row.depth.max(cell.birth_depth);
            if origin.genome == Some(cell.genome) {
                let counts = &sim.career(cell.id).unwrap().counts;
                row.exact += 1;
                row.exact_depth = row.exact_depth.max(cell.birth_depth);
                row.exact_fed += u64::from(counts.prey_energy_raw > 0);
                row.exact_solar += u64::from(counts.external_raw > 0);
                row.exact_with_absorb += u64::from(counts.absorptions > 0);
                row.exact_faults += u64::from(sim.vm_state(cell.id).unwrap().faults);
                row.exact_recycling += u64::from(
                    shown.visual_flags & vitagene_protocol::sim::FrameCellV1::RECYCLE != 0,
                );
                row.peak_energy_raw = row.peak_energy_raw.max(cell.energy_raw);
                row.peak_b_raw = row.peak_b_raw.max(cell.b_raw);
                row.peak_m_raw = row.peak_m_raw.max(cell.m_raw);
            }
            neighbors.push(
                sim.world()
                    .query_radius(cell.position, RADIUS)
                    .len()
                    .saturating_sub(1),
            );
            tiles.insert((cell.position.x.raw() / TILE, cell.position.y.raw() / TILE));
        }
        neighbors.sort_unstable();
        let quantile = |pct: usize| {
            neighbors
                .get(neighbors.len().saturating_sub(1) * pct / 100)
                .copied()
        };
        let counts = sim.counters();
        let audit = sim.audit();
        assert!(audit.balanced, "{audit:?}");
        assert_eq!(audit.external_matter_input_raw, 0);
        assert_eq!(
            counts.digests,
            self.totals.values().map(|row| row.bites).sum::<u64>()
        );
        assert_eq!(
            u64::from(sim.config().initial_cells) + counts.births,
            sim.cells().len() as u64 + counts.deaths
        );
        for (index, diet) in &self.totals {
            assert_eq!(
                diet.founders + diet.births,
                diet.deaths + population.entry(*index).or_default().live
            );
        }
        println!(
            "{}",
            json!({
                "tick":sim.tick().get(), "live":sim.cells().len(), "bonds":sim.bonds().len(),
                "births":counts.births,"deaths":counts.deaths,"genomes":sim.genomes().len(),
                "digests":counts.digests,"faults":counts.vm_faults,
                "detritus_raw":audit.matter_detritus_pool_raw,
                "n4_p50":quantile(50),"n4_p90":quantile(90),"tiles32":tiles.len(),
                "population":population, "diet":self.totals,
                "hash":last.then(||sim.state_hash_hex())
            })
        );
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() < 8 {
        return Err(USAGE.into());
    }
    let mut cfg = desktop_living_simulation()?.config().clone();
    cfg.seed = args[0].parse()?;
    let ticks: u64 = args[1].parse()?;
    let every: u64 = args[2].parse()?;
    let width: u32 = args[3].parse()?;
    cfg.initial_cells = args[4].parse()?;
    cfg.max_cells = args[5].parse()?;
    let preset = args[6] == "four_shoals";
    let offset: i32 = if preset { 0 } else { args[6].parse()? };
    if every == 0
        || !(32..=512).contains(&width)
        || !(0..width as i32 / 2).contains(&offset)
        || cfg.max_cells > 16384
        || cfg.initial_cells > cfg.max_cells
        || ticks > 1_000_000
    {
        return Err(USAGE.into());
    }
    cfg.world.width_cells = width;
    cfg.world.height_cells = width;
    let slots: Vec<usize> = if args[7] == "original" {
        LIVING_ROSTER.to_vec()
    } else if args[7] == "open_lagoon" {
        OPEN_LAGOON_ROSTER.to_vec()
    } else {
        args[7]
            .split(',')
            .map(str::parse)
            .collect::<std::result::Result<_, _>>()?
    };
    let mut extra = BTreeMap::<usize, Genome>::new();
    for arg in &args[8..] {
        let (idx, path) = arg.split_once('=').ok_or(USAGE)?;
        extra.insert(idx.parse()?, assemble(&fs::read_to_string(path)?)?);
    }
    let mut roster = Vec::new();
    for slot in &slots {
        let genome = match extra.get(slot) {
            Some(g) => g.clone(),
            None => assemble(REFERENCE_GENOMES.get(*slot).ok_or(USAGE)?.1)?,
        };
        roster.push(genome);
    }
    let positions = if preset {
        Some(four_shoals(&cfg)?)
    } else if offset == 0 {
        None
    } else {
        let world = World::new(cfg.world)?;
        if !cfg.initial_cells.is_multiple_of(4) {
            return Err(USAGE.into());
        }
        let base = founder_positions(cfg.initial_cells / 4, &world, cfg.initial_spacing);
        Some(
            [
                (-offset, -offset),
                (offset, -offset),
                (-offset, offset),
                (offset, offset),
            ]
            .into_iter()
            .flat_map(|(x, y)| base.iter().map(move |&v| v + Vec2::from_ints(x, y)))
            .collect::<Vec<_>>(),
        )
    };
    let mut sim = Simulation::new_with_founders_at(cfg, &roster, positions.as_deref())?;
    let mut census = Census::start(&sim, &slots);
    println!(
        "{}",
        json!({"args":args,"feeding":census.feeding,"initial_hash":sim.state_hash_hex()})
    );
    census.print(&sim, ticks == 0);
    for t in 1..=ticks {
        sim.step()?;
        census.observe(&sim);
        if t.is_multiple_of(every) || t == ticks {
            census.print(&sim, t == ticks);
        }
    }
    Ok(())
}
