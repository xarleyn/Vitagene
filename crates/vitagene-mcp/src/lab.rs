//! World construction for the MCP control/lab mode.
//!
//! The control mode reuses the shared scenario parser and asset resolver from
//! the headless/desktop tooling, builds a deterministic `Simulation`, attaches
//! a `WorldRepository` (for checkpoints, forks and v2 intervention
//! checkpoints/provenance) and spawns an in-process `SimHost` wrapped in
//! `WorldGateway`.

use std::path::{Path, PathBuf};

use vitagene_persistence::WorldRepository;
use vitagene_scheduler::{
    G0_PHOTOTROPH_ASM, HOST_BRANCH_ID, HOST_WORLD_ID, Ruleset, SimConfig, SimHost, Simulation,
};

use crate::assets::AssetResolver;
use crate::host::WorldGateway;
use crate::limits::{LaunchInfo, MAX_PRE_RUN_TICKS};
use crate::scenario_shared::{
    ScenarioFile, apply_scenario, load_founders, parse_scenario_str, validate_scenario,
};

/// Control-mode configuration captured at server startup.
#[derive(Debug, Clone)]
pub struct ControlOptions {
    /// Enables control tools (world reset, time control, interventions,
    /// checkpoints). Read-only tools remain available.
    pub enabled: bool,
    /// Operator opt-in for local-headless automatic approval of v2
    /// interventions on worlds owned by this MCP server.
    pub auto_approve: bool,
    /// Persistent repository root; when `None` the server uses a per-process
    /// temporary directory.
    pub data_dir: Option<PathBuf>,
    /// Default seed for the initial/default world.
    pub seed: u64,
    /// Default offline pre-run ticks for the initial/default world.
    pub pre_run_ticks: u64,
}

impl Default for ControlOptions {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_approve: false,
            data_dir: None,
            seed: crate::limits::DEFAULT_SEED,
            pre_run_ticks: crate::limits::DEFAULT_PRE_RUN_TICKS,
        }
    }
}

/// Declarative world specification accepted by `reset_world` (and used for the
/// initial control-mode world).
#[derive(Debug, Clone, Default)]
pub struct WorldSpec {
    pub scenario: Option<String>,
    pub scenario_json: Option<String>,
    pub genome: Option<String>,
    pub genome_asm: Option<String>,
    pub seed: Option<u64>,
    pub pre_run_ticks: Option<u64>,
    pub initial_cells: Option<u32>,
    pub max_cells: Option<u32>,
    pub world_width_cells: Option<u32>,
    pub world_height_cells: Option<u32>,
    pub light_q16: Option<i32>,
    pub nutrients_q16: Option<i32>,
    pub mutation_enabled: Option<bool>,
    pub mutation_rate_ppm: Option<u32>,
    pub ruleset_version: Option<u32>,
    pub label: Option<String>,
}

/// Metadata describing the currently active lab world.
#[derive(Debug, Clone)]
pub struct WorldMeta {
    pub label: String,
    pub source: String,
    pub seed: u64,
    pub pre_run_ticks: u64,
    pub world_epoch: u64,
    pub repository_dir: PathBuf,
    pub control_enabled: bool,
}

/// A freshly built in-process world.
pub struct BuiltWorld {
    pub gateway: WorldGateway,
    pub launch: LaunchInfo,
    pub meta: WorldMeta,
}

fn ruleset_from_version(version: u32) -> Result<Ruleset, String> {
    match version {
        1 => Ok(Ruleset::Legacy),
        2 => Ok(Ruleset::Ecology),
        other => Err(format!(
            "unknown ruleset_version {other}: expected 1 (Legacy) or 2 (Ecology)"
        )),
    }
}

fn apply_file_overrides(file: &mut ScenarioFile, spec: &WorldSpec) -> Result<(), String> {
    if let Some(version) = spec.ruleset_version {
        let _ = ruleset_from_version(version)?;
        file.ruleset_version = Some(version);
    }
    if let Some(seed) = spec.seed {
        file.seed = Some(seed);
    }
    if let Some(cells) = spec.initial_cells {
        file.initial_cells = Some(cells);
    }
    if let Some(cells) = spec.max_cells {
        file.max_cells = Some(cells);
    }
    if let Some(width) = spec.world_width_cells {
        file.world_width_cells = Some(width);
    }
    if let Some(height) = spec.world_height_cells {
        file.world_height_cells = Some(height);
    }
    if let Some(light) = spec.light_q16 {
        file.light_q16 = Some(light);
    }
    if let Some(nutrients) = spec.nutrients_q16 {
        file.nutrients_q16 = Some(nutrients);
    }
    if let Some(enabled) = spec.mutation_enabled {
        file.mutation_enabled = Some(enabled);
    }
    if let Some(rate) = spec.mutation_rate_ppm {
        file.mutation_rate_ppm = Some(rate);
    }
    Ok(())
}

fn apply_config_overrides(config: &mut SimConfig, spec: &WorldSpec) -> Result<(), String> {
    if let Some(version) = spec.ruleset_version {
        config.ruleset = ruleset_from_version(version)?;
    }
    if let Some(seed) = spec.seed {
        config.seed = seed;
    }
    if let Some(cells) = spec.initial_cells {
        config.initial_cells = cells;
    }
    if let Some(cells) = spec.max_cells {
        config.max_cells = cells;
    }
    if let Some(width) = spec.world_width_cells {
        config.world.width_cells = width;
    }
    if let Some(height) = spec.world_height_cells {
        config.world.height_cells = height;
    }
    if let Some(light) = spec.light_q16 {
        config.light_uniform_raw = light;
    }
    if let Some(nutrients) = spec.nutrients_q16 {
        config.nutrients_uniform_raw = nutrients;
    }
    if let Some(enabled) = spec.mutation_enabled {
        config.offspring.mutation_enabled = enabled;
    }
    if let Some(rate) = spec.mutation_rate_ppm {
        config.offspring.mutation_rate_ppm = rate;
    }
    Ok(())
}

struct BuiltSimulation {
    simulation: Simulation,
    label: String,
    source: String,
    pre_run_ticks: u64,
}

fn build_simulation_from_scenario(
    spec: &WorldSpec,
    scenario_text: &str,
    scenario_dir: Option<&Path>,
    resolver: &AssetResolver,
    source: String,
) -> Result<BuiltSimulation, String> {
    let pre_run_ticks = spec.pre_run_ticks.unwrap_or(0);
    if pre_run_ticks > MAX_PRE_RUN_TICKS {
        return Err(format!(
            "pre_run_ticks {pre_run_ticks} exceed maximum {MAX_PRE_RUN_TICKS}"
        ));
    }
    let mut file = parse_scenario_str(scenario_text)?;
    apply_file_overrides(&mut file, spec)?;
    validate_scenario(&file)?;
    let mut config = SimConfig::default();
    apply_scenario(&mut config, &file);
    config
        .validate()
        .map_err(|error| format!("invalid scenario configuration: {error}"))?;
    let founders = load_founders(
        resolver,
        None,
        Some(&file),
        scenario_dir,
        config.initial_cells,
    )?;
    if founders.roster.is_empty() {
        return Err("scenario founder roster is empty".to_owned());
    }
    let mut genomes = Vec::with_capacity(founders.roster.len());
    for (path, genome_source) in &founders.roster {
        let genome =
            vitagene_genome::assemble(genome_source).map_err(|error| format!("{path}: {error}"))?;
        genomes.push(genome);
    }
    let positions = match &founders.positions {
        Some(raw) => {
            let mut template_config = SimConfig::default();
            template_config.world.width_cells = 16;
            template_config.world.height_cells = 16;
            template_config.initial_cells = 1;
            template_config.max_cells = 16;
            let template_sim = Simulation::new(template_config, &genomes[0])
                .map_err(|error| format!("failed to prepare founder position template: {error}"))?;
            let template = template_sim
                .cells()
                .iter()
                .next()
                .map(|cell| cell.position)
                .ok_or_else(|| "founder position template simulation has no cell".to_owned())?;
            Some(
                raw.iter()
                    .map(|&(x, y)| {
                        let mut position = template;
                        position.x.0 = x;
                        position.y.0 = y;
                        position
                    })
                    .collect::<Vec<_>>(),
            )
        }
        None => None,
    };
    let mut simulation =
        Simulation::new_with_founders_at(config, &genomes, positions.as_deref())
            .map_err(|error| format!("failed to initialize scenario simulation: {error}"))?;
    if pre_run_ticks > 0 {
        simulation
            .run_ticks(pre_run_ticks)
            .map_err(|error| format!("failed to pre-run world ticks: {error}"))?;
    }
    let label = spec
        .label
        .clone()
        .or_else(|| file.name.clone())
        .unwrap_or_else(|| "scenario".to_owned());
    Ok(BuiltSimulation {
        simulation,
        label,
        source,
        pre_run_ticks,
    })
}

fn build_simulation_from_genome(
    spec: &WorldSpec,
    fallback_seed: u64,
) -> Result<BuiltSimulation, String> {
    let pre_run_ticks = spec.pre_run_ticks.unwrap_or(0);
    if pre_run_ticks > MAX_PRE_RUN_TICKS {
        return Err(format!(
            "pre_run_ticks {pre_run_ticks} exceed maximum {MAX_PRE_RUN_TICKS}"
        ));
    }
    let resolver = AssetResolver::from_env(None);
    let (source_text, found_label, source) = if let Some(path) = &spec.genome {
        let loaded = resolver
            .resolve_cli_genome(Some(path))
            .map_err(|error| format!("failed to load genome `{path}`: {error}"))?;
        (loaded.source, loaded.label, format!("genome:{path}"))
    } else if let Some(asm) = &spec.genome_asm {
        (
            asm.clone(),
            "inline assembly".to_owned(),
            "genome:inline".to_owned(),
        )
    } else {
        (
            G0_PHOTOTROPH_ASM.to_owned(),
            "embedded g0_phototroph (G0_PHOTOTROPH_ASM)".to_owned(),
            "default:g0_phototroph".to_owned(),
        )
    };
    let mut config = SimConfig {
        seed: spec.seed.unwrap_or(fallback_seed),
        ..SimConfig::default()
    };
    apply_config_overrides(&mut config, spec)?;
    config
        .validate()
        .map_err(|error| format!("invalid world configuration: {error}"))?;
    let genome = vitagene_genome::assemble(&source_text)
        .map_err(|error| format!("failed to assemble founder genome: {error}"))?;
    let mut simulation = Simulation::new(config, &genome)
        .map_err(|error| format!("failed to initialize simulation: {error}"))?;
    if pre_run_ticks > 0 {
        simulation
            .run_ticks(pre_run_ticks)
            .map_err(|error| format!("failed to pre-run world ticks: {error}"))?;
    }
    let label = spec.label.clone().unwrap_or_else(|| found_label.clone());
    Ok(BuiltSimulation {
        simulation,
        label,
        source,
        pre_run_ticks,
    })
}

/// Builds the world, attaches a fresh repository at `repository_dir`, spawns
/// the paused `SimHost`, and wraps it into a `WorldGateway`.
pub fn spawn_built_world(
    spec: &WorldSpec,
    fallback_seed: u64,
    world_epoch: u64,
    repository_dir: PathBuf,
    control_enabled: bool,
) -> Result<BuiltWorld, String> {
    let selected = usize::from(spec.scenario.is_some())
        + usize::from(spec.scenario_json.is_some())
        + usize::from(spec.genome.is_some())
        + usize::from(spec.genome_asm.is_some());
    if selected > 1 {
        return Err(
            "use only one of `scenario`, `scenario_json`, `genome` or `genome_asm`".to_owned(),
        );
    }
    let built = if let Some(path) = &spec.scenario {
        let resolver = AssetResolver::from_env(None);
        let loaded = resolver
            .load_scenario(path)
            .map_err(|error| format!("failed to load scenario `{path}`: {error}"))?;
        build_simulation_from_scenario(
            spec,
            &loaded.source,
            loaded.dir.as_deref(),
            &resolver,
            format!("scenario:{}", loaded.label),
        )?
    } else if let Some(json) = &spec.scenario_json {
        let resolver = AssetResolver::from_env(None);
        build_simulation_from_scenario(
            spec,
            json,
            None,
            &resolver,
            "scenario:inline-json".to_owned(),
        )?
    } else {
        build_simulation_from_genome(spec, fallback_seed)?
    };
    let launch = LaunchInfo::from_config(built.simulation.config(), built.pre_run_ticks)
        .with_founder_genome(built.label.clone())
        .with_control_enabled(control_enabled);
    let repo = WorldRepository::open(&repository_dir)
        .map_err(|error| format!("failed to open world repository: {error}"))?;
    let host = SimHost::spawn_with_repository(
        built.simulation,
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        world_epoch,
        repo,
    )
    .map_err(|error| format!("failed to spawn Simulation Gateway host: {}", error.detail))?;
    let gateway = WorldGateway::new(host, launch.clone());
    let meta = WorldMeta {
        label: built.label.clone(),
        source: built.source,
        seed: launch.seed,
        pre_run_ticks: built.pre_run_ticks,
        world_epoch,
        repository_dir,
        control_enabled,
    };
    Ok(BuiltWorld {
        gateway,
        launch,
        meta,
    })
}

/// Convenience wrapper for `spawn_built_world` that creates `repository_dir`
/// when missing.
pub fn build_control_world(
    spec: &WorldSpec,
    fallback_seed: u64,
    world_epoch: u64,
    repository_dir: &Path,
    control_enabled: bool,
) -> Result<BuiltWorld, String> {
    std::fs::create_dir_all(repository_dir)
        .map_err(|error| format!("failed to create repository directory: {error}"))?;
    spawn_built_world(
        spec,
        fallback_seed,
        world_epoch,
        repository_dir.to_path_buf(),
        control_enabled,
    )
}
