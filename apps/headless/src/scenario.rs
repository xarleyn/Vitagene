use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use vitagene_cell::CellConfig;
use vitagene_core::{Fx, Vec2};
use vitagene_scheduler::{
    LightAxis, LightCycle, LightGradient, NutrientPatchPattern, SimConfig, Simulation,
    TemperatureCycle, TemperaturePatchPattern, ToxinPatchPattern,
};
use vitagene_world::WorldConfig;

use crate::assets::{AssetResolver, DEFAULT_GENOME_REL};
use crate::{BENCH_INITIAL_ENERGY_RAW, BENCH_SPACING_RAW};

/// Optional JSON scenario file applied on top of `SimConfig::default()`;
/// explicit CLI arguments override scenario fields.
///
/// Schema v1 fields (`genome`, `founder_roster` from VIT-121, ...) remain
/// accepted; schema v2 adds `schema_version: 2`, an ordered `founders` list
/// with optional explicit `founder_positions_q16`, toxin/temperature patches,
/// temperature cycle, static gas fields, abiotic decomposition rate and
/// temperature-response overrides. Unknown fields are rejected.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ScenarioFile {
    pub(crate) schema_version: Option<u32>,
    pub(crate) name: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) seeds_planned: Option<Vec<u64>>,
    pub(crate) founder_roster: Option<FounderRoster>,
    /// Schema v2 ordered founder list; repeated `genome` entries with `count`
    /// change abundance, never behavior.
    pub(crate) founders: Option<Vec<FounderSpecFile>>,
    /// Optional explicit deterministic founder positions in roster order.
    #[serde(alias = "founder_positions")]
    pub(crate) founder_positions_q16: Option<Vec<FounderPositionFile>>,
    /// Optional founder layout (`lattice` default or `explicit`).
    pub(crate) founder_layout: Option<String>,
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
    pub(crate) toxin_patches: Option<NutrientPatchesFile>,
    toxins_q16: Option<i32>,
    temperature_q16: Option<i32>,
    pub(crate) temperature_patches: Option<NutrientPatchesFile>,
    pub(crate) temperature_cycle: Option<TemperatureCycleFile>,
    #[serde(alias = "o2_q16")]
    oxygen_q16: Option<i32>,
    #[serde(alias = "co2_q16")]
    carbon_dioxide_q16: Option<i32>,
    decomposition_rate_q16: Option<i32>,
    pub(crate) temperature_response: Option<TemperatureResponseFile>,
    pub(crate) initial_fuel_raw: Option<i64>,
    pub(crate) initial_detritus_raw: Option<i64>,
    pub(crate) mutation_enabled: Option<bool>,
    pub(crate) mutation_rate_ppm: Option<u32>,
    pub(crate) summary_every: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FounderSpecFile {
    #[serde(alias = "path")]
    pub(crate) genome: String,
    pub(crate) count: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub(crate) enum FounderPositionFile {
    Object { x_q16: i32, y_q16: i32 },
    Pair([i32; 2]),
}

impl FounderPositionFile {
    fn to_vec2(self) -> Vec2 {
        match self {
            FounderPositionFile::Object { x_q16, y_q16 } => {
                Vec2::new(Fx::from_raw(x_q16), Fx::from_raw(y_q16))
            }
            FounderPositionFile::Pair([x_q16, y_q16]) => {
                Vec2::new(Fx::from_raw(x_q16), Fx::from_raw(y_q16))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TemperatureCycleFile {
    pub(crate) period_ticks: u64,
    #[serde(alias = "on_ticks")]
    pub(crate) high_ticks: u64,
    #[serde(alias = "on_level_q16")]
    high_level_q16: i32,
    #[serde(alias = "off_level_q16")]
    low_level_q16: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TemperatureResponseFile {
    reference_q16: Option<i32>,
    safe_min_q16: Option<i32>,
    safe_max_q16: Option<i32>,
    reaction_min_factor_q16: Option<i32>,
    maintenance_slope_q16: Option<i32>,
    thermal_damage_per_span_raw: Option<i32>,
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

fn read_resolved_genome(
    resolver: &AssetResolver,
    requested: &str,
    scenario_dir: Option<&Path>,
    from_scenario: bool,
) -> Result<(String, String), String> {
    let loaded = if from_scenario {
        resolver.resolve_scenario_genome(requested, scenario_dir)
    } else {
        resolver.resolve_cli_genome(Some(requested))
    };
    match loaded {
        Ok(asset) => Ok((asset.label, asset.source)),
        Err(error) => Err(format!("failed to read genome `{requested}`: {error}")),
    }
}

pub(crate) struct FounderLoad {
    pub(crate) roster: Vec<(String, String)>,
    pub(crate) positions: Option<Vec<Vec2>>,
}

/// Validates schema version and founder/pattern declarations for a scenario
/// file. Returns deterministic, user-readable errors; semantic field ranges
/// are additionally validated by [`SimConfig::validate`].
pub(crate) fn validate_scenario(scenario: &ScenarioFile) -> Result<(), String> {
    if let Some(version) = scenario.schema_version
        && version != 1
        && version != 2
    {
        return Err(format!(
            "unsupported scenario schema_version {version}: expected 1 or 2"
        ));
    }
    let selected = usize::from(scenario.genome.is_some())
        + usize::from(scenario.founder_roster.is_some())
        + usize::from(scenario.founders.is_some());
    if selected > 1 {
        return Err("use only one of genome, founder_roster or founders".into());
    }
    if scenario.founder_positions_q16.is_some() && scenario.founders.is_none() {
        return Err("founder_positions_q16 requires founders".into());
    }
    if let Some(layout) = scenario.founder_layout.as_deref() {
        match layout {
            "lattice" => {
                if scenario.founder_positions_q16.is_some() {
                    return Err(
                        "founder_layout=lattice conflicts with founder_positions_q16".into(),
                    );
                }
            }
            "explicit" => {
                if scenario.founders.is_none() || scenario.founder_positions_q16.is_none() {
                    return Err(
                        "founder_layout=explicit requires founders and founder_positions_q16"
                            .into(),
                    );
                }
            }
            other => {
                return Err(format!(
                    "unknown founder_layout `{other}`: expected `lattice` or `explicit`"
                ));
            }
        }
    }
    if let Some(specs) = &scenario.founders {
        if specs.is_empty() {
            return Err("founders must be a non-empty array".into());
        }
        let mut total: u64 = 0;
        for spec in specs {
            let count = spec.count.unwrap_or(1);
            if count == 0 {
                return Err(format!(
                    "founder genome `{}` requires count >= 1",
                    spec.genome
                ));
            }
            total = total
                .checked_add(u64::from(count))
                .ok_or_else(|| "founder count overflow".to_owned())?;
        }
        let total = u32::try_from(total).map_err(|_| "founder count overflow".to_owned())?;
        if let Some(cells) = scenario.initial_cells
            && cells != total
        {
            return Err(format!(
                "initial_cells {cells} does not match founders slot total {total}"
            ));
        }
        if let Some(positions) = &scenario.founder_positions_q16
            && positions.len() != total as usize
        {
            return Err(format!(
                "founder_positions_q16 length {} must equal founder slot total {total}",
                positions.len()
            ));
        }
    }
    Ok(())
}

pub(crate) fn load_founders(
    resolver: &AssetResolver,
    override_path: Option<&str>,
    scenario: Option<&ScenarioFile>,
    dir: Option<&Path>,
    initial_cells: u32,
) -> Result<FounderLoad, String> {
    use vitagene_scheduler::host::{LIVING_ROSTER, REFERENCE_GENOMES};
    if let Some(scenario) = scenario {
        validate_scenario(scenario)?;
    }
    let single = scenario.and_then(|s| s.genome.as_deref());
    let roster = scenario.and_then(|s| s.founder_roster.as_ref());
    let founders = scenario.and_then(|s| s.founders.as_ref());
    if usize::from(single.is_some())
        + usize::from(roster.is_some())
        + usize::from(founders.is_some())
        > 1
    {
        return Err("use only one of genome, founder_roster or founders".into());
    }
    if let Some(path) = override_path {
        return Ok(FounderLoad {
            roster: vec![read_resolved_genome(resolver, path, dir, false)?],
            positions: None,
        });
    }
    if let Some(genome) = single {
        return Ok(FounderLoad {
            roster: vec![read_resolved_genome(resolver, genome, dir, true)?],
            positions: None,
        });
    }
    if let Some(specs) = founders {
        let declared: usize = specs
            .iter()
            .map(|spec| spec.count.unwrap_or(1) as usize)
            .sum();
        let mut expanded: Vec<(String, String)> = Vec::with_capacity(declared);
        let mut cache: BTreeMap<&str, (String, String)> = BTreeMap::new();
        for spec in specs {
            let count = spec.count.unwrap_or(1) as usize;
            if count == 0 {
                return Err(format!(
                    "founder genome `{}` requires count >= 1",
                    spec.genome
                ));
            }
            let resolved = if let Some(cached) = cache.get(spec.genome.as_str()) {
                cached.clone()
            } else {
                let value = read_resolved_genome(resolver, &spec.genome, dir, true)?;
                cache.insert(spec.genome.as_str(), value.clone());
                value
            };
            for _ in 0..count {
                expanded.push(resolved.clone());
            }
        }
        let target = initial_cells as usize;
        if target == 0 {
            return Err("founders require initial_cells >= 1".into());
        }
        if expanded.is_empty() {
            return Err("founders must expand to at least one slot".into());
        }
        let base = expanded.clone();
        while expanded.len() < target {
            let remaining = target - expanded.len();
            expanded.extend(base.iter().take(remaining).cloned());
        }
        expanded.truncate(target);
        let positions = match scenario.and_then(|s| s.founder_positions_q16.as_ref()) {
            Some(positions) => {
                if positions.len() != declared {
                    return Err(format!(
                        "founder_positions_q16 length {} must equal founder slot total {declared}",
                        positions.len()
                    ));
                }
                if positions.len() < target {
                    return Err(format!(
                        "founder_positions_q16 has {} positions, need {target}",
                        positions.len()
                    ));
                }
                Some(
                    positions
                        .iter()
                        .take(target)
                        .copied()
                        .map(FounderPositionFile::to_vec2)
                        .collect(),
                )
            }
            None => None,
        };
        return Ok(FounderLoad {
            roster: expanded,
            positions,
        });
    }
    if roster.is_none() {
        let loaded = resolver
            .default_genome()
            .map_err(|error| format!("failed to read genome `{DEFAULT_GENOME_REL}`: {error}"))?;
        return Ok(FounderLoad {
            roster: vec![(loaded.label, loaded.source)],
            positions: None,
        });
    }
    let loaded = match roster {
        Some(FounderRoster::Preset(name)) if name == "lagoon" => LIVING_ROSTER
            .iter()
            .take(initial_cells as usize)
            .map(|&index| {
                let (name, source) = REFERENCE_GENOMES[index];
                (format!("genomes/reference/{name}.asm"), source.to_owned())
            })
            .collect(),
        Some(FounderRoster::Paths(paths))
            if !paths.is_empty() && paths.len() <= initial_cells as usize =>
        {
            paths
                .iter()
                .map(|path| read_resolved_genome(resolver, path, dir, true))
                .collect::<Result<Vec<_>, _>>()?
        }
        _ => {
            return Err(
                "founder_roster must be lagoon or an array of 1..initial_cells genome paths".into(),
            );
        }
    };
    Ok(FounderLoad {
        roster: loaded,
        positions: None,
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

/// Applies scenario field overrides to `config`.
pub(crate) fn apply_scenario(config: &mut SimConfig, scenario: &ScenarioFile) {
    if let Some(seed) = scenario.seed {
        config.seed = seed;
    }
    if let Some(cells) = scenario.initial_cells {
        config.initial_cells = cells;
    } else if let Some(specs) = &scenario.founders {
        let total = specs.iter().fold(0u64, |acc, spec| {
            acc.saturating_add(u64::from(spec.count.unwrap_or(1)))
        });
        config.initial_cells = u32::try_from(total).unwrap_or(u32::MAX);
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
    if let Some(patches) = &scenario.toxin_patches {
        config.abiotic.toxin_patches = Some(ToxinPatchPattern {
            seed: patches.seed.unwrap_or(config.seed),
            count: patches.count,
            radius: patches.radius,
            inside_raw: patches.inside_q16,
            outside_raw: patches.outside_q16,
        });
    }
    if let Some(temperature) = scenario.temperature_q16 {
        config.temperature_uniform_raw = temperature;
    }
    if let Some(patches) = &scenario.temperature_patches {
        config.abiotic.temperature_patches = Some(TemperaturePatchPattern {
            seed: patches.seed.unwrap_or(config.seed),
            count: patches.count,
            radius: patches.radius,
            inside_raw: patches.inside_q16,
            outside_raw: patches.outside_q16,
        });
    }
    if let Some(cycle) = &scenario.temperature_cycle {
        config.abiotic.temperature_cycle = Some(TemperatureCycle {
            period_ticks: cycle.period_ticks,
            high_ticks: cycle.high_ticks,
            high_level_raw: cycle.high_level_q16,
            low_level_raw: cycle.low_level_q16,
        });
    }
    if let Some(oxygen) = scenario.oxygen_q16 {
        config.abiotic.oxygen_uniform_raw = oxygen;
    }
    if let Some(carbon_dioxide) = scenario.carbon_dioxide_q16 {
        config.abiotic.carbon_dioxide_uniform_raw = carbon_dioxide;
    }
    if let Some(rate) = scenario.decomposition_rate_q16 {
        config.abiotic.decomposition_rate_q16 = Fx::from_raw(rate);
    }
    if let Some(response) = &scenario.temperature_response {
        let temperature = &mut config.abiotic.temperature;
        if let Some(value) = response.reference_q16 {
            temperature.reference_raw = value;
        }
        if let Some(value) = response.safe_min_q16 {
            temperature.safe_min_raw = value;
        }
        if let Some(value) = response.safe_max_q16 {
            temperature.safe_max_raw = value;
        }
        if let Some(value) = response.reaction_min_factor_q16 {
            temperature.reaction_min_factor_raw = value;
        }
        if let Some(value) = response.maintenance_slope_q16 {
            temperature.maintenance_slope_raw = value;
        }
        if let Some(value) = response.thermal_damage_per_span_raw {
            temperature.thermal_damage_per_span_raw = value;
        }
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
