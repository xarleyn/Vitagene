//! Headless-only scenario helpers layered over the shared scenario schema.
//!
//! Parsing/validation/apply/founder resolution live in `scenario_shared.rs`
//! (also compiled into the desktop app). This module keeps CLI-only helpers
//! (`FounderLoad` with `vitagene_core::Vec2` positions, feeding counters and
//! benchmark configuration).

use std::path::Path;

use crate::scenario_shared::load_founders as load_founders_shared;
pub(crate) use crate::scenario_shared::{
    ScenarioFile, apply_scenario, parse_scenario_str, validate_scenario,
};

use vitagene_cell::CellConfig;
use vitagene_core::{Fx, Vec2};
use vitagene_scheduler::Simulation;
use vitagene_world::WorldConfig;

use crate::assets::AssetResolver;
use crate::{BENCH_INITIAL_ENERGY_RAW, BENCH_SPACING_RAW};

pub(crate) struct FounderLoad {
    pub(crate) roster: Vec<(String, String)>,
    pub(crate) positions: Option<Vec<Vec2>>,
}

pub(crate) fn load_founders(
    resolver: &AssetResolver,
    override_path: Option<&str>,
    scenario: Option<&ScenarioFile>,
    dir: Option<&Path>,
    initial_cells: u32,
) -> Result<FounderLoad, String> {
    let loaded = load_founders_shared(resolver, override_path, scenario, dir, initial_cells)?;
    let positions = loaded.positions.map(|positions| {
        positions
            .into_iter()
            .map(|(x, y)| Vec2::new(Fx::from_raw(x), Fx::from_raw(y)))
            .collect()
    });
    Ok(FounderLoad {
        roster: loaded.roster,
        positions,
    })
}

#[derive(Default)]
pub(crate) struct FeedingStats {
    bites: u64,
    punctures: u64,
    ruptures: u64,
    received: i64,
}

impl FeedingStats {
    pub(crate) fn record(&mut self, sim: &Simulation) {
        for contact in &sim.tick_capture().contacts {
            self.bites += u64::from(contact.digest);
            self.punctures += u64::from(!contact.digest);
            self.ruptures += u64::from(contact.ruptured);
            self.received += i64::from(contact.energy_received_raw);
        }
    }

    pub(crate) fn print(&self, sim: &Simulation) {
        let linked = sim
            .cells()
            .iter()
            .filter(|c| sim.bonds().slots(c.id).iter().any(Option::is_some))
            .count();
        let largest = sim
            .components()
            .components()
            .map(|body| body.cell_count())
            .max()
            .unwrap_or(0);
        println!(
            "ecology: tick={} bites={} punctures={} ruptures={} received_raw={} single={} linked={} bonds={} transfers={} moves={} largest={}",
            sim.tick().get(),
            self.bites,
            self.punctures,
            self.ruptures,
            self.received,
            sim.cells().len() - linked,
            linked,
            sim.bonds().len(),
            sim.counters().transfers,
            sim.counters().moves,
            largest
        );
    }
}

/// Builds the benchmark configuration for `cells` passive (`HALT`) cells.
///
/// Auto-sizes the world unless `width`/`height` are provided, uses spacing
/// ~2.2 world units (no initial overlap for 1k/10k cells), gives cells the
/// maximum 4096u initial energy so the passive population survives the
/// measured window, and caps live cells at `2 * cells + 16`.
pub(crate) fn bench_config(
    cells: u32,
    seed: u64,
    width: Option<u32>,
    height: Option<u32>,
    max_cells: Option<u32>,
) -> Result<vitagene_scheduler::SimConfig, String> {
    if cells == 0 {
        return Err("--bench requires --cells >= 1".to_owned());
    }
    let mut config = vitagene_scheduler::SimConfig {
        seed,
        initial_cells: cells,
        max_cells: max_cells.unwrap_or_else(|| cells.saturating_mul(2).saturating_add(16)),
        ..vitagene_scheduler::SimConfig::default()
    };
    if config.max_cells < cells {
        return Err(format!(
            "--max-cells {} is smaller than --cells {cells}",
            config.max_cells
        ));
    }
    // Integer ceil(sqrt(cells)) to avoid floats in configuration math.
    let mut cols = 1i64;
    while cols * cols < i64::from(cells) {
        cols += 1;
    }
    let rows = (i64::from(cells) + cols - 1) / cols;
    let spacing = i64::from(BENCH_SPACING_RAW);
    let extent_needed = ((cols.max(rows) - 1) * spacing + spacing * 2).max(16 * 65_536);
    let auto_world_cells = ((extent_needed + 65_535) / 65_536) as u32;
    let auto_world_cells = auto_world_cells.next_multiple_of(16).max(32);
    let w = width.unwrap_or(auto_world_cells);
    let h = height.unwrap_or(auto_world_cells);
    config.world = WorldConfig::new(w, h, Fx::ONE).with_chunk_size(16);
    config.initial_spacing = Fx::from_raw(BENCH_SPACING_RAW);
    config.cell = CellConfig {
        initial_energy_raw: BENCH_INITIAL_ENERGY_RAW,
        ..CellConfig::default()
    };
    config.light_uniform_raw = 0;
    config.nutrients_uniform_raw = 0;
    config.temperature_uniform_raw = 0;
    Ok(config)
}
