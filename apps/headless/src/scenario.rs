use std::path::{Path, PathBuf};

use serde::Deserialize;
use vitagene_cell::CellConfig;
use vitagene_core::Fx;
use vitagene_scheduler::{
    LightAxis, LightCycle, LightGradient, NutrientPatchPattern, SimConfig, Simulation,
};
use vitagene_world::WorldConfig;

use crate::{BENCH_INITIAL_ENERGY_RAW, BENCH_SPACING_RAW, DEFAULT_GENOME_PATH};

/// Optional JSON scenario file applied on top of `SimConfig::default()`;
/// explicit CLI arguments override scenario fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ScenarioFile {
    pub(crate) name: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) seeds_planned: Option<Vec<u64>>,
    pub(crate) founder_roster: Option<FounderRoster>,
    pub(crate) ruleset_version: Option<u32>,
    pub(crate) genome: Option<String>,
    pub(crate) seed: Option<u64>,
    pub(crate) ticks: Option<u64>,
    pub(crate) initial_cells: Option<u32>,
    pub(crate) max_cells: Option<u32>,
    pub(crate) world_width_cells: Option<u32>,
    pub(crate) world_height_cells: Option<u32>,
    cell_size_q16: Option<i32>,
    pub(crate) chunk_size: Option<u32>,
    founder_spacing_q16: Option<i32>,
    light_q16: Option<i32>,
    light_gradient_q16: Option<i32>,
    pub(crate) light_gradient: Option<LightGradientFile>,
    pub(crate) light_cycle: Option<LightCycleFile>,
    nutrients_q16: Option<i32>,
    pub(crate) nutrient_patches: Option<NutrientPatchesFile>,
    toxins_q16: Option<i32>,
    temperature_q16: Option<i32>,
    pub(crate) initial_fuel_raw: Option<i64>,
    pub(crate) initial_detritus_raw: Option<i64>,
    pub(crate) mutation_enabled: Option<bool>,
    pub(crate) mutation_rate_ppm: Option<u32>,
    pub(crate) summary_every: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum GradientAxisFile {
    X,
    Y,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LightGradientFile {
    min_q16: i32,
    max_q16: i32,
    pub(crate) axis: GradientAxisFile,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NutrientPatchesFile {
    pub(crate) seed: Option<u64>,
    pub(crate) count: u32,
    pub(crate) radius: u32,
    inside_q16: i32,
    outside_q16: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LightCycleFile {
    pub(crate) period_ticks: u64,
    pub(crate) on_ticks: u64,
    on_level_q16: i32,
    off_level_q16: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub(crate) enum FounderRoster {
    Preset(String),
    Paths(Vec<String>),
}

pub(crate) fn load_founders(
    override_path: Option<&str>,
    scenario: Option<&ScenarioFile>,
    dir: Option<&Path>,
    initial_cells: u32,
) -> Result<Vec<(String, String)>, String> {
    use vitagene_scheduler::host::{LIVING_ROSTER, REFERENCE_GENOMES};
    let single = scenario.and_then(|s| s.genome.as_deref());
    let roster = scenario.and_then(|s| s.founder_roster.as_ref());
    if single.is_some() && roster.is_some() {
        return Err("use either genome or founder_roster".into());
    }
    let read = |path: PathBuf| {
        std::fs::read_to_string(&path)
            .map(|source| (path.display().to_string(), source))
            .map_err(|error| format!("failed to read genome `{}`: {error}", path.display()))
    };
    if override_path.is_some() || roster.is_none() {
        return Ok(vec![read(resolve_genome_path(
            override_path,
            single,
            dir,
        )?)?]);
    }
    match roster {
        Some(FounderRoster::Preset(name)) if name == "lagoon" => Ok(LIVING_ROSTER
            .iter()
            .take(initial_cells as usize)
            .map(|&index| {
                let (name, source) = REFERENCE_GENOMES[index];
                (format!("genomes/reference/{name}.asm"), source.to_owned())
            })
            .collect()),
        Some(FounderRoster::Paths(paths))
            if !paths.is_empty() && paths.len() <= initial_cells as usize =>
        {
            paths
                .iter()
                .map(|path| read(resolve_genome_path(None, Some(path), dir)?))
                .collect()
        }
        _ => {
            Err("founder_roster must be lagoon or an array of 1..initial_cells genome paths".into())
        }
    }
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

/// Applies scenario field overrides to `config`.
pub(crate) fn apply_scenario(config: &mut SimConfig, scenario: &ScenarioFile) {
    if let Some(seed) = scenario.seed {
        config.seed = seed;
    }
    if let Some(cells) = scenario.initial_cells {
        config.initial_cells = cells;
    }
    if let Some(max_cells) = scenario.max_cells {
        config.max_cells = max_cells;
    }
    if let Some(width) = scenario.world_width_cells {
        config.world.width_cells = width;
    }
    if let Some(height) = scenario.world_height_cells {
        config.world.height_cells = height;
    }
    if let Some(cell_size) = scenario.cell_size_q16 {
        config.world.cell_size = Fx::from_raw(cell_size);
        config.world.spatial_cell_size = Fx::from_raw(cell_size);
    }
    if let Some(chunk_size) = scenario.chunk_size {
        config.world.chunk_size = chunk_size;
    }
    if let Some(spacing) = scenario.founder_spacing_q16 {
        config.initial_spacing = Fx::from_raw(spacing);
    }
    if let Some(light) = scenario.light_q16 {
        config.light_uniform_raw = light;
    }
    if let Some(gradient) = scenario.light_gradient_q16 {
        config.light_gradient_raw_per_cell = gradient;
    }
    if let Some(gradient) = &scenario.light_gradient {
        config.light_gradient = Some(LightGradient {
            min_raw: gradient.min_q16,
            max_raw: gradient.max_q16,
            axis: match gradient.axis {
                GradientAxisFile::X => LightAxis::X,
                GradientAxisFile::Y => LightAxis::Y,
            },
        });
    }
    if let Some(cycle) = &scenario.light_cycle {
        config.light_cycle = Some(LightCycle {
            period_ticks: cycle.period_ticks,
            on_ticks: cycle.on_ticks,
            on_level_raw: cycle.on_level_q16,
            off_level_raw: cycle.off_level_q16,
        });
    }
    if let Some(nutrients) = scenario.nutrients_q16 {
        config.nutrients_uniform_raw = nutrients;
    }
    if let Some(patches) = &scenario.nutrient_patches {
        config.nutrient_patches = Some(NutrientPatchPattern {
            seed: patches.seed.unwrap_or(config.seed),
            count: patches.count,
            radius: patches.radius,
            inside_raw: patches.inside_q16,
            outside_raw: patches.outside_q16,
        });
    }
    if let Some(toxins) = scenario.toxins_q16 {
        config.toxins_uniform_raw = toxins;
    }
    if let Some(temperature) = scenario.temperature_q16 {
        config.temperature_uniform_raw = temperature;
    }
    if let Some(fuel) = scenario.initial_fuel_raw {
        config.initial_fuel_raw_per_cell = fuel;
    }
    if let Some(detritus) = scenario.initial_detritus_raw {
        config.initial_detritus_raw_per_cell = detritus;
    }
    if let Some(enabled) = scenario.mutation_enabled {
        config.offspring.mutation_enabled = enabled;
    }
    if let Some(rate) = scenario.mutation_rate_ppm {
        config.offspring.mutation_rate_ppm = rate;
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
) -> Result<SimConfig, String> {
    if cells == 0 {
        return Err("--bench requires --cells >= 1".to_owned());
    }
    let mut config = SimConfig {
        seed,
        initial_cells: cells,
        max_cells: max_cells.unwrap_or_else(|| cells.saturating_mul(2).saturating_add(16)),
        ..SimConfig::default()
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

pub(crate) fn resolve_genome_path(
    cli_genome: Option<&str>,
    scenario_genome: Option<&str>,
    scenario_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    if let Some(path) = cli_genome {
        return Ok(PathBuf::from(path));
    }
    if let Some(genome) = scenario_genome {
        let path = PathBuf::from(genome);
        if path.is_absolute() {
            return Ok(path);
        }
        return Ok(scenario_dir.unwrap_or_else(|| Path::new(".")).join(path));
    }
    let relative = PathBuf::from(DEFAULT_GENOME_PATH);
    if relative.exists() {
        return Ok(relative);
    }
    // Fallback for binaries invoked outside the repository root.
    let fallback = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(DEFAULT_GENOME_PATH);
    if fallback.exists() {
        return Ok(fallback);
    }
    Err(format!(
        "default genome `{DEFAULT_GENOME_PATH}` not found; pass --genome <path>"
    ))
}
