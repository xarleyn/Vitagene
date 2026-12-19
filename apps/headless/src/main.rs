//! Vitagene headless CLI: deterministic fixed-step simulation runner.
//!
//! Runs the real scheduler vertical slice (`vitagene-scheduler`) from the
//! command line with no UI/GPU dependencies. Prints periodic summaries, a
//! final conservation audit/summary, counters and the canonical state hash.
//! Also provides a `--bench` throughput mode for 1k/10k+ cell baselines.
//!
//! # Usage
//! ```text
//! vitagene-headless [--seed <u64>] [--ticks <u64>] [--cells <u32>]
//!                   [--width <u32>] [--height <u32>] [--max-cells <u32>]
//!                   [--genome <path>] [--scenario <json>]
//!                   [--summary-every <ticks>] [--report-json <path|->]
//!                   [--metrics-out <path>] [--checkpoint-out <dir>]
//!                   [--replay-out <path>] [--artifacts-out <path>]
//!                   [--bundle-out <path>] [--verify-artifacts <path>]
//!                   [--verify-bundle <path>] [--verify-report <path>]
//!                   [--no-timing] [--bench]
//! ```
//!
//! Defaults: scenario-less Genesis-like world (`SimConfig::default`), 8
//! founder cells, 120 ticks (2 seconds at 60 Hz), 60-tick summary cadence,
//! genome `genomes/reference/g0_phototroph.asm`.

mod artifacts;
mod bundle;
mod manifest;
mod metrics;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use artifacts::{
    ARTIFACTS_SCHEMA, ARTIFACTS_SCHEMA_VERSION, ArtifactsReport, ArtifactsRun,
    CHECKPOINT_REF_SCHEMA, CHECKPOINT_REF_SCHEMA_VERSION, CheckpointRef, VerifyReport,
    build_file_ref, verify_artifacts,
};
use bundle::{
    BundleGenome, BundleInputs, BundleJournalSummary, build_experiment_bundle, bundle_to_json,
    verify_experiment_bundle,
};
use manifest::{ManifestMeta, RuntimeInfo, build_run_manifest, manifest_to_json};
use metrics::{
    METRICS_SERIES_SCHEMA, METRICS_SERIES_SCHEMA_VERSION, build_metrics_series, metrics_to_json,
};
use serde::Deserialize;
use vitagene_cell::{CellConfig, units::u_raw};
use vitagene_core::{CellId, Fx, Tick};
use vitagene_persistence::{CommitRequest, WorldRepository};
use vitagene_protocol::{BranchId, WorldId};
use vitagene_replay::{
    DEFAULT_HASH_CHECK_INTERVAL_TICKS, HashCheckCadence, HashCheckFile, StateHashCheck,
    compare_hash_check_files, export_replay_jsonl,
};
use vitagene_scheduler::lod::{LOD_DEFAULT_CELL_LIMIT, LodLevel, LodQuery};
use vitagene_scheduler::{
    LightAxis, LightCycle, LightGradient, NutrientPatchPattern, SimConfig, SimSummary, Simulation,
};
use vitagene_world::WorldConfig;

/// Default founder genome path (relative to the repository root / CWD).
const DEFAULT_GENOME_PATH: &str = "genomes/reference/g0_phototroph.asm";
/// Built-in passive genome used by `--bench` (1 instruction: HALT).
const BENCH_GENOME_ASM: &str = "GENE Idle\n    HALT\nEND\n";
/// Default tick count for normal runs.
const DEFAULT_TICKS: u64 = 120;
/// Default summary interval in ticks.
const DEFAULT_SUMMARY_EVERY: u64 = 60;
/// Default founder cell count for `--bench`.
const DEFAULT_BENCH_CELLS: u32 = 1_000;
/// Default tick count for `--bench`.
const DEFAULT_BENCH_TICKS: u64 = 30;
/// Initial cell energy for benchmark runs (`4096u`, max cell capacity) so
/// 1k/10k cells stay alive for the measured window without evolving.
const BENCH_INITIAL_ENERGY_RAW: i32 = u_raw(4_096);
/// Benchmark founder spacing (~2.2 world units) to fit 1k/10k cells without
/// overlapping soft-disc contacts in the auto-sized benchmark world.
const BENCH_SPACING_RAW: i32 = 144_179;
/// Deterministic world identity used for headless v2 checkpoint exports.
const HEADLESS_WORLD_ID: WorldId = WorldId::from_bytes(*b"vitagene-head001");
/// Deterministic branch identity used for headless v2 checkpoint exports.
const HEADLESS_BRANCH_ID: BranchId = BranchId::from_bytes(*b"vitagene-br-0001");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompareHashFormat {
    Json,
    Text,
}

fn parse_compare_hash_format(value: &str) -> Result<CompareHashFormat, String> {
    match value {
        "json" => Ok(CompareHashFormat::Json),
        "text" => Ok(CompareHashFormat::Text),
        other => Err(format!(
            "invalid value `{other}` for --compare-hash-format: expected json or text"
        )),
    }
}

fn parse_lod_level(value: &str) -> Result<LodLevel, String> {
    LodLevel::parse(value).ok_or_else(|| {
        format!(
            "invalid value `{value}` for --lod-level: expected 0..=3 (world, chunks, cells, cell_detail)"
        )
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CliArgs {
    seed: Option<u64>,
    ticks: Option<u64>,
    cells: Option<u32>,
    width: Option<u32>,
    height: Option<u32>,
    max_cells: Option<u32>,
    genome: Option<String>,
    scenario: Option<String>,
    summary_every: Option<u64>,
    report_json: Option<String>,
    lod_level: Option<LodLevel>,
    lod_out: Option<String>,
    lod_offset: Option<u32>,
    lod_limit: Option<u32>,
    lod_cell: Option<u64>,
    hash_every: Option<u64>,
    hash_checks: Option<String>,
    compare_hash_files: Option<(String, String)>,
    compare_hash_format: Option<CompareHashFormat>,
    metrics_out: Option<String>,
    checkpoint_out: Option<String>,
    replay_out: Option<String>,
    artifacts_out: Option<String>,
    bundle_out: Option<String>,
    verify_artifacts: Option<String>,
    verify_bundle: Option<String>,
    verify_report: Option<String>,
    pre_registration: Option<String>,
    device_info: Option<String>,
    no_timing: bool,
    bench: bool,
    help: bool,
    version: bool,
}

fn parse_value<I: Iterator<Item = String>>(iter: &mut I, flag: &str) -> Result<String, String> {
    iter.next()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_u64_flag(value: &str, flag: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .map_err(|_| format!("invalid value `{value}` for {flag}: expected unsigned integer"))
}

fn parse_u32_flag(value: &str, flag: &str) -> Result<u32, String> {
    value.parse::<u32>().map_err(|_| {
        format!("invalid value `{value}` for {flag}: expected unsigned 32-bit integer")
    })
}

/// Parses command-line arguments (without program name). Supports
/// `--flag value` pairs and boolean flags; rejects unknown arguments.
fn parse_args<I>(iter: I) -> Result<CliArgs, String>
where
    I: IntoIterator<Item = String>,
{
    let mut args = CliArgs::default();
    let mut iter = iter.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--seed" => {
                let value = parse_value(&mut iter, "--seed")?;
                args.seed = Some(parse_u64_flag(&value, "--seed")?);
            }
            "--ticks" => {
                let value = parse_value(&mut iter, "--ticks")?;
                args.ticks = Some(parse_u64_flag(&value, "--ticks")?);
            }
            "--cells" => {
                let value = parse_value(&mut iter, "--cells")?;
                args.cells = Some(parse_u32_flag(&value, "--cells")?);
            }
            "--width" => {
                let value = parse_value(&mut iter, "--width")?;
                args.width = Some(parse_u32_flag(&value, "--width")?);
            }
            "--height" => {
                let value = parse_value(&mut iter, "--height")?;
                args.height = Some(parse_u32_flag(&value, "--height")?);
            }
            "--max-cells" => {
                let value = parse_value(&mut iter, "--max-cells")?;
                args.max_cells = Some(parse_u32_flag(&value, "--max-cells")?);
            }
            "--genome" => {
                args.genome = Some(parse_value(&mut iter, "--genome")?);
            }
            "--scenario" => {
                args.scenario = Some(parse_value(&mut iter, "--scenario")?);
            }
            "--summary-every" => {
                let value = parse_value(&mut iter, "--summary-every")?;
                args.summary_every = Some(parse_u64_flag(&value, "--summary-every")?);
            }
            "--report-json" => {
                args.report_json = Some(parse_value(&mut iter, "--report-json")?);
            }
            "--lod-level" => {
                let value = parse_value(&mut iter, "--lod-level")?;
                args.lod_level = Some(parse_lod_level(&value)?);
            }
            "--lod-out" => {
                args.lod_out = Some(parse_value(&mut iter, "--lod-out")?);
            }
            "--lod-offset" => {
                let value = parse_value(&mut iter, "--lod-offset")?;
                args.lod_offset = Some(parse_u32_flag(&value, "--lod-offset")?);
            }
            "--lod-limit" => {
                let value = parse_value(&mut iter, "--lod-limit")?;
                args.lod_limit = Some(parse_u32_flag(&value, "--lod-limit")?);
            }
            "--lod-cell" => {
                let value = parse_value(&mut iter, "--lod-cell")?;
                args.lod_cell = Some(parse_u64_flag(&value, "--lod-cell")?);
            }
            "--hash-every" => {
                let value = parse_value(&mut iter, "--hash-every")?;
                args.hash_every = Some(parse_u64_flag(&value, "--hash-every")?);
            }
            "--hash-checks" => {
                args.hash_checks = Some(parse_value(&mut iter, "--hash-checks")?);
            }
            "--compare-hash-files" => {
                let expected = parse_value(&mut iter, "--compare-hash-files")?;
                let actual = iter
                    .next()
                    .ok_or_else(|| "missing second value for --compare-hash-files".to_owned())?;
                args.compare_hash_files = Some((expected, actual));
            }
            "--compare-hash-format" => {
                let value = parse_value(&mut iter, "--compare-hash-format")?;
                args.compare_hash_format = Some(parse_compare_hash_format(&value)?);
            }
            "--metrics-out" => {
                args.metrics_out = Some(parse_value(&mut iter, "--metrics-out")?);
            }
            "--checkpoint-out" => {
                args.checkpoint_out = Some(parse_value(&mut iter, "--checkpoint-out")?);
            }
            "--replay-out" => {
                args.replay_out = Some(parse_value(&mut iter, "--replay-out")?);
            }
            "--artifacts-out" => {
                args.artifacts_out = Some(parse_value(&mut iter, "--artifacts-out")?);
            }
            "--bundle-out" => {
                args.bundle_out = Some(parse_value(&mut iter, "--bundle-out")?);
            }
            "--verify-artifacts" => {
                args.verify_artifacts = Some(parse_value(&mut iter, "--verify-artifacts")?);
            }
            "--verify-bundle" => {
                args.verify_bundle = Some(parse_value(&mut iter, "--verify-bundle")?);
            }
            "--verify-report" => {
                args.verify_report = Some(parse_value(&mut iter, "--verify-report")?);
            }
            "--pre-registration" => {
                args.pre_registration = Some(parse_value(&mut iter, "--pre-registration")?);
            }
            "--device-info" => {
                args.device_info = Some(parse_value(&mut iter, "--device-info")?);
            }
            "--no-timing" => args.no_timing = true,
            "--bench" => args.bench = true,
            "--help" | "-h" => args.help = true,
            "--version" | "-V" => args.version = true,
            other => {
                return Err(format!("unknown argument `{other}` (try --help)"));
            }
        }
    }
    Ok(args)
}

/// Optional JSON scenario file applied on top of `SimConfig::default()`;
/// explicit CLI arguments override scenario fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScenarioFile {
    name: Option<String>,
    description: Option<String>,
    seeds_planned: Option<Vec<u64>>,
    founder_roster: Option<FounderRoster>,
    ruleset_version: Option<u32>,
    genome: Option<String>,
    seed: Option<u64>,
    ticks: Option<u64>,
    initial_cells: Option<u32>,
    max_cells: Option<u32>,
    world_width_cells: Option<u32>,
    world_height_cells: Option<u32>,
    cell_size_q16: Option<i32>,
    chunk_size: Option<u32>,
    founder_spacing_q16: Option<i32>,
    light_q16: Option<i32>,
    light_gradient_q16: Option<i32>,
    light_gradient: Option<LightGradientFile>,
    light_cycle: Option<LightCycleFile>,
    nutrients_q16: Option<i32>,
    nutrient_patches: Option<NutrientPatchesFile>,
    toxins_q16: Option<i32>,
    temperature_q16: Option<i32>,
    initial_fuel_raw: Option<i64>,
    initial_detritus_raw: Option<i64>,
    mutation_enabled: Option<bool>,
    mutation_rate_ppm: Option<u32>,
    summary_every: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum GradientAxisFile {
    X,
    Y,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct LightGradientFile {
    min_q16: i32,
    max_q16: i32,
    axis: GradientAxisFile,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct NutrientPatchesFile {
    seed: Option<u64>,
    count: u32,
    radius: u32,
    inside_q16: i32,
    outside_q16: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct LightCycleFile {
    period_ticks: u64,
    on_ticks: u64,
    on_level_q16: i32,
    off_level_q16: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
enum FounderRoster {
    Preset(String),
    Paths(Vec<String>),
}

fn load_founders(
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
struct FeedingStats {
    bites: u64,
    punctures: u64,
    ruptures: u64,
    received: i64,
}

impl FeedingStats {
    fn record(&mut self, sim: &Simulation) {
        for contact in &sim.tick_capture().contacts {
            self.bites += u64::from(contact.digest);
            self.punctures += u64::from(!contact.digest);
            self.ruptures += u64::from(contact.ruptured);
            self.received += i64::from(contact.energy_received_raw);
        }
    }

    fn print(&self, sim: &Simulation) {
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
fn apply_scenario(config: &mut SimConfig, scenario: &ScenarioFile) {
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
fn bench_config(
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

fn resolve_genome_path(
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

fn opt_tick(value: Option<Tick>) -> String {
    value.map_or_else(|| "-".to_owned(), |tick| tick.get().to_string())
}

fn print_summary_line(summary: &SimSummary) {
    println!(
        "summary: tick={} live_cells={} births={} deaths={} free_energy_raw={} matter_total_raw={} heat_raw={} external_energy_input_raw={} matter_residual_raw={} energy_residual_raw={} balanced={}",
        summary.tick.get(),
        summary.live_cells,
        summary.births,
        summary.deaths,
        summary.free_energy_raw,
        summary.matter_total_raw,
        summary.heat_raw,
        summary.external_energy_input_raw,
        summary.matter_residual_raw,
        summary.energy_residual_raw,
        summary.balanced
    );
}

fn print_final(sim: &Simulation, summary: &SimSummary) {
    let metadata = sim.metrics();
    let last_metrics = sim.last_metrics();
    let counters = sim.counters();
    println!(
        "final: tick={} live_cells={} births={} deaths={} genomes={} lineage_nodes={} bonds={}",
        summary.tick.get(),
        summary.live_cells,
        summary.births,
        summary.deaths,
        summary.genomes,
        summary.lineage_nodes,
        summary.bonds
    );
    println!(
        "audit: free_energy_raw={} matter_total_raw={} heat_raw={} external_energy_input_raw={} matter_residual_raw={} energy_residual_raw={} balanced={}",
        summary.free_energy_raw,
        summary.matter_total_raw,
        summary.heat_raw,
        summary.external_energy_input_raw,
        summary.matter_residual_raw,
        summary.energy_residual_raw,
        summary.balanced
    );
    println!(
        "metrics: samples={} sample_interval_ticks={} unique_genomes={} median_birth_depth_q16={} max_birth_depth={} last_birth_tick={}",
        metadata.len(),
        metadata.sample_interval_ticks(),
        last_metrics.map_or(0, |m| m.unique_genomes),
        last_metrics
            .and_then(|m| m.median_birth_depth)
            .map_or_else(|| "-".to_owned(), |v| v.raw().to_string()),
        last_metrics
            .and_then(|m| m.max_birth_depth)
            .map_or_else(|| "-".to_owned(), |v| v.to_string()),
        opt_tick(summary.last_birth_tick)
    );
    println!(
        "counters: ticks_stepped={} births={} deaths={} replication_starts={} replication_rejections={} division_attempts={} division_rejections={} mutation_events={} vm_ticks={} vm_instructions={} vm_faults={} vm_energy_spent_raw={} metabolic_applied={} metabolic_rejected={} metabolic_deduplicated={} unsupported_actions={} chemistry_steps={} metabolism_steps={} evolution_steps={} physics_steps={} stats_samples={}",
        counters.ticks_stepped,
        counters.births,
        counters.deaths,
        counters.replication_starts,
        counters.replication_rejections,
        counters.division_attempts,
        counters.division_rejections,
        counters.mutation_events,
        counters.vm_ticks,
        counters.vm_instructions,
        counters.vm_faults,
        counters.vm_energy_spent_raw,
        counters.metabolic_applied,
        counters.metabolic_rejected,
        counters.metabolic_deduplicated,
        counters.unsupported_actions,
        counters.chemistry_steps,
        counters.metabolism_steps,
        counters.evolution_steps,
        counters.physics_steps,
        counters.stats_samples
    );
    let replay = sim.replay_log();
    println!(
        "replay: records={} sealed_segments={}",
        replay.total_records(),
        replay.sealed_segment_count()
    );
    println!("state_hash: {}", sim.state_hash_hex());
}

fn run_bench(args: &CliArgs) -> Result<(), String> {
    let cells = args.cells.unwrap_or(DEFAULT_BENCH_CELLS);
    let ticks = args.ticks.unwrap_or(DEFAULT_BENCH_TICKS);
    let seed = args.seed.unwrap_or(42);
    let config = bench_config(cells, seed, args.width, args.height, args.max_cells)?;
    let mut sim = Simulation::from_asm(config, BENCH_GENOME_ASM)
        .map_err(|error| format!("failed to initialize benchmark simulation: {error}"))?;
    let start = Instant::now();
    sim.run_ticks(ticks)
        .map_err(|error| format!("benchmark simulation failed: {error}"))?;
    let elapsed = start.elapsed();
    let seconds = elapsed.as_secs_f64();
    let ticks_per_sec = if seconds > 0.0 {
        ticks as f64 / seconds
    } else {
        0.0
    };
    let ns_per_tick = if ticks > 0 {
        elapsed.as_nanos() as f64 / ticks as f64
    } else {
        0.0
    };
    let summary = sim.summary();
    let hash = sim.state_hash_hex();
    let world = sim.world();
    println!(
        "bench_config: cells={} ticks={} seed={} genome=builtin_idle_halt world={}x{} spacing_raw={} initial_energy_raw={} max_cells={} summary_every=0",
        cells,
        ticks,
        seed,
        world.width_cells(),
        world.height_cells(),
        config_spacing_raw(&sim),
        BENCH_INITIAL_ENERGY_RAW,
        sim.config().max_cells
    );
    println!(
        "bench: elapsed_ms={:.2} ticks_per_sec={:.2} ns_per_tick={:.1} live_cells={} births={} deaths={} balanced={} hash={}",
        seconds * 1000.0,
        ticks_per_sec,
        ns_per_tick,
        summary.live_cells,
        summary.births,
        summary.deaths,
        summary.balanced,
        hash
    );
    if !summary.balanced {
        return Err(format!(
            "benchmark conservation audit failed: matter_residual={} energy_residual={}",
            summary.matter_residual_raw, summary.energy_residual_raw
        ));
    }
    Ok(())
}

fn config_spacing_raw(sim: &Simulation) -> i32 {
    sim.config().initial_spacing.raw()
}

struct CheckpointCommit {
    repository_dir: PathBuf,
    world_id: String,
    branch_id: String,
    checkpoint_id: String,
    state_hash: String,
    manifest_state_hash: String,
    snapshot_schema_version: u16,
    manifest_schema_version: u16,
    tick: u64,
}

impl CheckpointCommit {
    fn to_ref(&self, base_dir: &Path) -> CheckpointRef {
        CheckpointRef {
            schema: CHECKPOINT_REF_SCHEMA.to_owned(),
            schema_version: CHECKPOINT_REF_SCHEMA_VERSION,
            repository_path: artifacts::portable_path(&self.repository_dir, base_dir),
            world_id: self.world_id.clone(),
            branch_id: self.branch_id.clone(),
            checkpoint_id: self.checkpoint_id.clone(),
            state_hash: self.state_hash.clone(),
            manifest_state_hash: self.manifest_state_hash.clone(),
            snapshot_schema_version: self.snapshot_schema_version,
            manifest_schema_version: self.manifest_schema_version,
            tick: self.tick,
        }
    }
}

fn parent_or_dot(path: &str) -> PathBuf {
    Path::new(path)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf()
}

fn write_verify_report(
    args: &CliArgs,
    target_path: &str,
    report: &VerifyReport,
) -> Result<PathBuf, String> {
    let report_path = args
        .verify_report
        .clone()
        .unwrap_or_else(|| format!("{target_path}.verify.json"));
    let json = report.to_json_pretty()?;
    std::fs::write(&report_path, json.as_bytes())
        .map_err(|error| format!("failed to write verify report `{report_path}`: {error}"))?;
    print!("{json}");
    Ok(PathBuf::from(report_path))
}

fn run_verify(args: &CliArgs) -> Result<(), String> {
    let (is_bundle, target_path) = match (&args.verify_artifacts, &args.verify_bundle) {
        (Some(path), None) => (false, path.as_str()),
        (None, Some(path)) => (true, path.as_str()),
        _ => {
            return Err(
                "exactly one of --verify-artifacts or --verify-bundle is required".to_owned(),
            );
        }
    };
    let base_dir = parent_or_dot(target_path);
    let report = match std::fs::read_to_string(target_path) {
        Ok(text) => {
            if is_bundle {
                verify_experiment_bundle(&text, target_path, &base_dir)
            } else {
                verify_artifacts(&text, target_path, &base_dir)
            }
        }
        Err(error) => {
            let schema = if is_bundle {
                bundle::EXPERIMENT_BUNDLE_SCHEMA
            } else {
                ARTIFACTS_SCHEMA
            };
            let mut report = VerifyReport::new(schema, target_path);
            report.push(
                "target:read",
                "file_missing",
                Err(format!("failed to read `{target_path}`: {error}")),
            );
            report
        }
    };
    let report_path = write_verify_report(args, target_path, &report)?;
    if report.is_ok() {
        Ok(())
    } else {
        Err(format!(
            "verification failed (report `{}`): {:?}",
            report_path.display(),
            report.failures
        ))
    }
}

fn run_normal(args: &CliArgs) -> Result<(), String> {
    let run_started = Instant::now();
    if args.lod_out.is_some() && args.lod_level.is_none() {
        return Err("--lod-out requires --lod-level".to_owned());
    }
    if (args.lod_offset.is_some() || args.lod_limit.is_some())
        && args.lod_level != Some(LodLevel::Cells)
    {
        return Err("--lod-offset/--lod-limit require --lod-level 2 (cells)".to_owned());
    }
    if args.lod_cell.is_some() && args.lod_level != Some(LodLevel::CellDetail) {
        return Err("--lod-cell requires --lod-level 3 (cell_detail)".to_owned());
    }
    let lod_query = args.lod_level.map(|level| LodQuery {
        level,
        offset: args.lod_offset.unwrap_or(0),
        limit: args.lod_limit.unwrap_or(LOD_DEFAULT_CELL_LIMIT),
        cell_id: args.lod_cell.map(CellId::new),
    });
    if let Some(query) = &lod_query {
        query
            .validate()
            .map_err(|error| format!("invalid LOD query: {error}"))?;
    }
    let hash_interval = args.hash_every.unwrap_or(DEFAULT_HASH_CHECK_INTERVAL_TICKS);
    let hash_cadence = if args.hash_checks.is_some() {
        Some(
            HashCheckCadence::new(hash_interval)
                .map_err(|error| format!("invalid --hash-every: {error}"))?,
        )
    } else {
        if args.hash_every.is_some() {
            return Err("--hash-every requires --hash-checks".to_owned());
        }
        None
    };
    // Optional scenario JSON.
    let (scenario, scenario_dir): (Option<ScenarioFile>, Option<PathBuf>) =
        if let Some(path) = args.scenario.as_deref() {
            let text = std::fs::read_to_string(path)
                .map_err(|error| format!("failed to read scenario `{path}`: {error}"))?;
            let scenario: ScenarioFile = serde_json::from_str(&text)
                .map_err(|error| format!("failed to parse scenario `{path}`: {error}"))?;
            let dir = Path::new(path).parent().map(Path::to_path_buf);
            (Some(scenario), dir)
        } else {
            (None, None)
        };

    let mut config = SimConfig::default();
    let mut ticks = DEFAULT_TICKS;
    let mut summary_every = DEFAULT_SUMMARY_EVERY;
    if let Some(scenario) = &scenario {
        apply_scenario(&mut config, scenario);
        config.ruleset = match scenario.ruleset_version {
            Some(1) => vitagene_scheduler::Ruleset::Legacy,
            Some(2) | None => vitagene_scheduler::Ruleset::Ecology,
            Some(version) => return Err(format!("unknown ruleset_version {version}")),
        };
        if let Some(value) = scenario.ticks {
            ticks = value;
        }
        if let Some(value) = scenario.summary_every {
            summary_every = value;
        }
    }
    // CLI overrides scenario and defaults.
    if let Some(value) = args.seed {
        config.seed = value;
    }
    if let Some(value) = args.cells {
        config.initial_cells = value;
    }
    if let Some(value) = args.width {
        config.world.width_cells = value;
    }
    if let Some(value) = args.height {
        config.world.height_cells = value;
    }
    if let Some(value) = args.max_cells {
        config.max_cells = value;
    }
    if let Some(value) = args.summary_every {
        summary_every = value;
    }
    if let Some(value) = args.ticks {
        ticks = value;
    }
    config
        .validate()
        .map_err(|error| format!("invalid configuration: {error}"))?;

    let sources = load_founders(
        args.genome.as_deref(),
        scenario.as_ref(),
        scenario_dir.as_deref(),
        config.initial_cells,
    )?;
    let mut founders = Vec::new();
    let mut genomes = Vec::new();
    for (path, source) in sources {
        let genome = vitagene_genome::assemble(&source).map_err(|e| format!("{path}: {e}"))?;
        let bytes = genome.encode().map_err(|e| format!("{path}: {e}"))?;
        founders.push(manifest::GenomeRefInfo {
            role: "founder",
            path,
            source_blake3: manifest::hex(blake3::hash(source.as_bytes()).as_bytes()),
            canonical_blake3: manifest::hex(blake3::hash(&bytes).as_bytes()),
            instructions: genome.instruction_count(),
            genes: genome.genes.len(),
        });
        genomes.push(genome);
    }
    let mut sim = Simulation::new_with_founders(config, &genomes)
        .map_err(|error| format!("failed to initialize simulation: {error}"))?;

    let scenario_name = scenario
        .as_ref()
        .and_then(|s| s.name.as_deref())
        .unwrap_or("default");
    let genome_label = if founders.len() == 1 {
        &founders[0].path
    } else {
        "mixed"
    };
    let instruction_count: usize = founders.iter().map(|g| g.instructions).sum();
    let mut feeding = FeedingStats::default();
    println!(
        "Vitagene headless simulation: scenario={} seed={} ticks={} cells={} genome={} genome_instructions={} world={}x{} cell_size_q16={} max_cells={} summary_every={}",
        scenario_name,
        sim.config().seed,
        ticks,
        sim.cells().len(),
        genome_label,
        instruction_count,
        sim.world().width_cells(),
        sim.world().height_cells(),
        sim.world().cell_size().raw(),
        sim.config().max_cells,
        summary_every
    );

    let mut hash_checks = Vec::new();
    for _ in 0..ticks {
        sim.step().map_err(|error| {
            format!(
                "simulation failed at tick {}: {error}",
                sim.tick().get() + 1
            )
        })?;
        feeding.record(&sim);
        let tick = sim.tick().get();
        if summary_every > 0 && tick.is_multiple_of(summary_every) {
            print_summary_line(&sim.summary());
            feeding.print(&sim);
        }
        if let Some(cadence) = hash_cadence
            && cadence.is_due(sim.tick())
        {
            hash_checks.push(StateHashCheck::new(sim.tick(), sim.state_hash()));
        }
    }

    let summary = sim.summary();
    print_final(&sim, &summary);
    if summary_every == 0 || !sim.tick().get().is_multiple_of(summary_every) {
        feeding.print(&sim);
    }
    if !summary.balanced {
        return Err(format!(
            "conservation audit failed at tick {}: matter_residual={} energy_residual={}",
            sim.tick().get(),
            summary.matter_residual_raw,
            summary.energy_residual_raw
        ));
    }
    if let Some(path) = args.hash_checks.as_deref() {
        let file = HashCheckFile::new(hash_interval, &hash_checks);
        let json = file
            .to_json_pretty()
            .map_err(|error| format!("failed to serialize hash checks: {error}"))?;
        std::fs::write(path, json.as_bytes())
            .map_err(|error| format!("failed to write hash checks `{path}`: {error}"))?;
    }
    let scenario_meta = scenario.as_ref();
    let meta = ManifestMeta {
        scenario_name,
        scenario_path: args.scenario.as_deref(),
        description: scenario_meta.and_then(|value| value.description.as_deref()),
        seeds_planned: scenario_meta
            .and_then(|value| value.seeds_planned.as_deref())
            .unwrap_or(&[]),
        ticks,
        summary_every,
        founders,
    };
    let canonical_manifest = build_run_manifest(&sim, &meta, None);
    let canonical_manifest_value = serde_json::to_value(&canonical_manifest)
        .map_err(|error| format!("failed to serialize canonical run manifest: {error}"))?;
    let report_manifest_path: Option<PathBuf> = args
        .report_json
        .as_deref()
        .filter(|path| *path != "-")
        .map(PathBuf::from);
    let auto_manifest_path = if report_manifest_path.is_none() && args.artifacts_out.is_some() {
        args.artifacts_out
            .as_deref()
            .map(|path| PathBuf::from(format!("{path}.manifest.json")))
    } else {
        None
    };
    if let Some(report_path) = args.report_json.as_deref() {
        let runtime = if args.no_timing {
            None
        } else {
            Some(RuntimeInfo {
                elapsed_ms: u64::try_from(run_started.elapsed().as_millis()).unwrap_or(u64::MAX),
            })
        };
        let manifest = build_run_manifest(&sim, &meta, runtime);
        let json = manifest_to_json(&manifest)?;
        if report_path == "-" {
            println!("\n{json}");
        } else {
            std::fs::write(report_path, json.as_bytes()).map_err(|error| {
                format!("failed to write report manifest `{report_path}`: {error}")
            })?;
        }
    }
    if let Some(path) = &auto_manifest_path {
        let json = manifest_to_json(&canonical_manifest)?;
        std::fs::write(path, json.as_bytes()).map_err(|error| {
            format!(
                "failed to write canonical run manifest `{}`: {error}",
                path.display()
            )
        })?;
    }
    let manifest_file_path = report_manifest_path.or(auto_manifest_path);

    // Canonical metrics-series v1 export.
    let metrics_series = if args.metrics_out.is_some() || args.bundle_out.is_some() {
        Some(build_metrics_series(&sim))
    } else {
        None
    };
    let metrics_last_sample = metrics_series
        .as_ref()
        .and_then(|series| series.samples.last())
        .map(serde_json::to_value)
        .transpose()
        .map_err(|error| format!("failed to serialize last metrics sample: {error}"))?;
    if let (Some(path), Some(series)) = (args.metrics_out.as_deref(), metrics_series.as_ref()) {
        let json = metrics_to_json(series)?;
        std::fs::write(path, json.as_bytes())
            .map_err(|error| format!("failed to write metrics series `{path}`: {error}"))?;
    }
    let metrics_sample_count = metrics_series
        .as_ref()
        .map(|series| series.samples.len() as u64);
    let metrics_sample_interval = metrics_series
        .as_ref()
        .map(|series| series.sample_interval_ticks);

    // Canonical replay journal JSONL export.
    if let Some(path) = args.replay_out.as_deref() {
        let jsonl = export_replay_jsonl(sim.replay_log())
            .map_err(|error| format!("failed to export replay JSONL: {error}"))?;
        std::fs::write(path, jsonl.as_bytes())
            .map_err(|error| format!("failed to write replay JSONL `{path}`: {error}"))?;
    }

    // Committed v2 checkpoint export through the persistence repository.
    let checkpoint_commit = if let Some(dir) = args.checkpoint_out.as_deref() {
        let repo = WorldRepository::open(dir)
            .map_err(|error| format!("failed to open checkpoint repository `{dir}`: {error}"))?;
        let snapshot = sim
            .to_snapshot_v2(HEADLESS_WORLD_ID)
            .map_err(|error| format!("failed to capture v2 snapshot: {error}"))?;
        let expected_head = match repo.branch_head(HEADLESS_BRANCH_ID) {
            Ok(head) => head,
            Err(vitagene_persistence::PersistenceError::BranchNotFound { .. }) => None,
            Err(error) => {
                return Err(format!(
                    "failed to read checkpoint branch head in `{dir}`: {error}"
                ));
            }
        };
        let engine_build = format!("vitagene-headless/{}", env!("CARGO_PKG_VERSION"));
        let request = CommitRequest::manual(HEADLESS_BRANCH_ID, expected_head, engine_build)
            .with_branch_name("headless")
            .with_pinned(true)
            .with_tags(vec!["headless".to_owned(), "reproducibility".to_owned()]);
        let checkpoint_id = repo
            .commit_snapshot_v2(&snapshot, request)
            .map_err(|error| format!("failed to commit v2 checkpoint in `{dir}`: {error}"))?;
        let manifest = repo.load_manifest(checkpoint_id).map_err(|error| {
            format!("failed to load committed checkpoint manifest in `{dir}`: {error}")
        })?;
        Some(CheckpointCommit {
            repository_dir: PathBuf::from(dir),
            world_id: manifest.world_id.to_hex(),
            branch_id: manifest.branch_id.to_hex(),
            checkpoint_id: checkpoint_id.to_hex(),
            state_hash: sim.state_hash_hex(),
            manifest_state_hash: manifest.state_hash.to_hex(),
            snapshot_schema_version: manifest.snapshot_schema_version,
            manifest_schema_version: 1,
            tick: sim.tick().get(),
        })
    } else {
        None
    };

    // Canonical artifacts references (`vitagene.run-artifacts` v1).
    if let Some(artifacts_path) = args.artifacts_out.as_deref() {
        let base_dir = parent_or_dot(artifacts_path);
        let manifest_ref = match &manifest_file_path {
            Some(path) => Some(build_file_ref(
                "manifest",
                path,
                Some("vitagene.run-manifest"),
                Some(1),
                &base_dir,
            )?),
            None => None,
        };
        let metrics_ref = match args.metrics_out.as_deref() {
            Some(path) => Some(build_file_ref(
                "metrics",
                Path::new(path),
                Some(METRICS_SERIES_SCHEMA),
                Some(METRICS_SERIES_SCHEMA_VERSION),
                &base_dir,
            )?),
            None => None,
        };
        let replay_ref = match args.replay_out.as_deref() {
            Some(path) => Some(build_file_ref(
                "replay",
                Path::new(path),
                Some("vitagene.replay-journal"),
                Some(1),
                &base_dir,
            )?),
            None => None,
        };
        let hash_checks_ref = match args.hash_checks.as_deref() {
            Some(path) => Some(build_file_ref(
                "hash_checks",
                Path::new(path),
                Some("vitagene.hash-checks"),
                Some(1),
                &base_dir,
            )?),
            None => None,
        };
        let checkpoint_ref = checkpoint_commit
            .as_ref()
            .map(|commit| commit.to_ref(&base_dir));
        let mut unavailable = std::collections::BTreeMap::new();
        if manifest_ref.is_none() {
            unavailable.insert(
                "manifest".to_owned(),
                "Unavailable: no manifest file written".to_owned(),
            );
        }
        if metrics_ref.is_none() {
            unavailable.insert(
                "metrics".to_owned(),
                "Unavailable: --metrics-out not supplied".to_owned(),
            );
        }
        if replay_ref.is_none() {
            unavailable.insert(
                "replay".to_owned(),
                "Unavailable: --replay-out not supplied".to_owned(),
            );
        }
        if hash_checks_ref.is_none() {
            unavailable.insert(
                "hash_checks".to_owned(),
                "Unavailable: --hash-checks not supplied".to_owned(),
            );
        }
        if checkpoint_ref.is_none() {
            unavailable.insert(
                "checkpoint".to_owned(),
                "Unavailable: --checkpoint-out not supplied".to_owned(),
            );
        }
        let mut report = ArtifactsReport {
            schema: ARTIFACTS_SCHEMA.to_owned(),
            schema_version: ARTIFACTS_SCHEMA_VERSION,
            generator: "vitagene-headless".to_owned(),
            generator_version: env!("CARGO_PKG_VERSION").to_owned(),
            run: ArtifactsRun {
                seed: canonical_manifest.seed,
                ticks: canonical_manifest.ticks,
                state_hash: canonical_manifest.state_hash.clone(),
                state_hash_algorithm: "blake3-256".to_owned(),
                replay_total_records: canonical_manifest.replay.total_records,
                replay_cursor: canonical_manifest.replay.cursor,
            },
            manifest: manifest_ref,
            metrics: metrics_ref,
            replay: replay_ref,
            hash_checks: hash_checks_ref,
            checkpoint: checkpoint_ref,
            files: Vec::new(),
            unavailable,
        };
        report.finalize_files();
        let json = report.to_json_pretty()?;
        std::fs::write(artifacts_path, json.as_bytes()).map_err(|error| {
            format!("failed to write artifacts report `{artifacts_path}`: {error}")
        })?;
    }

    // Canonical experiment bundle (`vitagene.experiment-bundle` v1).
    if let Some(bundle_path) = args.bundle_out.as_deref() {
        let base_dir = parent_or_dot(bundle_path);
        let scenario_source = match args.scenario.as_deref() {
            Some(path) => {
                let bytes = std::fs::read(path)
                    .map_err(|error| format!("failed to read scenario `{path}`: {error}"))?;
                Some((
                    PathBuf::from(path),
                    artifacts::blake3_hex(&bytes),
                    bytes.len() as u64,
                ))
            }
            None => None,
        };
        let genomes = canonical_manifest
            .genomes
            .iter()
            .map(|genome| BundleGenome {
                role: genome.role.to_owned(),
                path: genome.path.clone(),
                source_blake3: genome.source_blake3.clone(),
                canonical_blake3: genome.canonical_blake3.clone(),
                instructions: genome.instructions as u64,
                genes: genome.genes as u64,
            })
            .collect();
        let replay = &canonical_manifest.replay;
        let journal = BundleJournalSummary {
            total_records: replay.total_records,
            sealed_segments: replay.sealed_segments,
            active_records: replay.active_records,
            sealed_bytes: replay.sealed_bytes,
            active_bytes: replay.active_bytes,
            cursor: replay.cursor,
            next_seq: replay.next_seq,
            first_seq: replay.first_seq,
            last_seq: replay.last_seq,
            first_tick: replay.first_tick,
            last_tick: replay.last_tick,
        };
        let checkpoint_ref = checkpoint_commit
            .as_ref()
            .map(|commit| commit.to_ref(&base_dir));
        let inputs = BundleInputs {
            run: bundle::BundleRun {
                seed: canonical_manifest.seed,
                ticks: canonical_manifest.ticks,
                state_hash: canonical_manifest.state_hash.clone(),
                state_hash_algorithm: "blake3-256".to_owned(),
            },
            manifest_manifest: canonical_manifest_value.clone(),
            manifest_file: manifest_file_path.clone(),
            ruleset_version: canonical_manifest.engine.ruleset_version,
            world_id: HEADLESS_WORLD_ID.to_hex(),
            protocol_schema_version: canonical_manifest.engine.protocol_schema_version,
            scenario_name: meta.scenario_name.to_owned(),
            scenario_path: meta.scenario_path.map(str::to_owned),
            scenario_description: meta.description.map(str::to_owned),
            scenario_source,
            seeds_planned: meta.seeds_planned.to_vec(),
            summary_every: meta.summary_every,
            genomes,
            journal,
            replay_file: args.replay_out.as_ref().map(PathBuf::from),
            hash_checks_file: args.hash_checks.as_ref().map(PathBuf::from),
            metrics_file: args.metrics_out.as_ref().map(PathBuf::from),
            metrics_sample_count,
            metrics_sample_interval_ticks: metrics_sample_interval,
            metrics_last_sample: metrics_last_sample.clone(),
            final_summary: canonical_manifest_value["final_summary"].clone(),
            audit: canonical_manifest_value["audit"].clone(),
            counters: canonical_manifest_value["counters"].clone(),
            checkpoint: checkpoint_ref,
            artifacts_report_file: args.artifacts_out.as_ref().map(PathBuf::from),
            pre_registration_file: args.pre_registration.as_ref().map(PathBuf::from),
            device_info_file: args.device_info.as_ref().map(PathBuf::from),
            base_dir,
        };
        let bundle = build_experiment_bundle(inputs)?;
        let json = bundle_to_json(&bundle)?;
        std::fs::write(bundle_path, json.as_bytes()).map_err(|error| {
            format!("failed to write experiment bundle `{bundle_path}`: {error}")
        })?;
    }

    if let Some(query) = &lod_query {
        let report = sim
            .lod_view(query)
            .map_err(|error| format!("failed to build LOD report: {error}"))?;
        let mut json = serde_json::to_string_pretty(&report)
            .map_err(|error| format!("failed to serialize LOD report: {error}"))?;
        json.push('\n');
        match args.lod_out.as_deref() {
            Some("-") | None => println!("\n{json}"),
            Some(path) => std::fs::write(path, json.as_bytes())
                .map_err(|error| format!("failed to write LOD report `{path}`: {error}"))?,
        }
    }
    Ok(())
}

fn run_compare_hash_files(args: &CliArgs) -> Result<(), String> {
    let (expected_path, actual_path) = args
        .compare_hash_files
        .as_ref()
        .ok_or_else(|| "internal error: missing compare paths".to_owned())?;
    let expected_text = std::fs::read_to_string(expected_path)
        .map_err(|error| format!("failed to read hash check file `{expected_path}`: {error}"))?;
    let actual_text = std::fs::read_to_string(actual_path)
        .map_err(|error| format!("failed to read hash check file `{actual_path}`: {error}"))?;
    let expected = HashCheckFile::from_json(&expected_text)
        .map_err(|error| format!("failed to parse hash check file `{expected_path}`: {error}"))?;
    let actual = HashCheckFile::from_json(&actual_text)
        .map_err(|error| format!("failed to parse hash check file `{actual_path}`: {error}"))?;
    let report = compare_hash_check_files(&expected, &actual)
        .map_err(|error| format!("failed to compare hash check files: {error}"))?;
    match args.compare_hash_format.unwrap_or(CompareHashFormat::Json) {
        CompareHashFormat::Json => {
            let json = report
                .to_json_pretty()
                .map_err(|error| format!("failed to serialize comparison report: {error}"))?;
            print!("{json}");
        }
        CompareHashFormat::Text => print!("{}", report.to_text()),
    }
    Ok(())
}

fn run(args: CliArgs) -> Result<(), String> {
    if args.help {
        print_help();
        return Ok(());
    }
    if args.version {
        println!("vitagene-headless {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.verify_artifacts.is_some() || args.verify_bundle.is_some() {
        if args.verify_artifacts.is_some() && args.verify_bundle.is_some() {
            return Err("--verify-artifacts and --verify-bundle are mutually exclusive".to_owned());
        }
        if args.bench
            || args.compare_hash_files.is_some()
            || args.compare_hash_format.is_some()
            || args.report_json.is_some()
            || args.lod_level.is_some()
            || args.lod_out.is_some()
            || args.lod_offset.is_some()
            || args.lod_limit.is_some()
            || args.lod_cell.is_some()
            || args.hash_checks.is_some()
            || args.hash_every.is_some()
            || args.metrics_out.is_some()
            || args.checkpoint_out.is_some()
            || args.replay_out.is_some()
            || args.artifacts_out.is_some()
            || args.bundle_out.is_some()
            || args.pre_registration.is_some()
            || args.device_info.is_some()
        {
            return Err(
                "verification options cannot be combined with simulation/output options".to_owned(),
            );
        }
        return run_verify(&args);
    }
    if args.verify_report.is_some() {
        return Err("--verify-report requires --verify-artifacts or --verify-bundle".to_owned());
    }
    if args.compare_hash_files.is_some() {
        if args.bench
            || args.report_json.is_some()
            || args.lod_level.is_some()
            || args.lod_out.is_some()
            || args.lod_offset.is_some()
            || args.lod_limit.is_some()
            || args.lod_cell.is_some()
            || args.hash_checks.is_some()
            || args.hash_every.is_some()
            || args.metrics_out.is_some()
            || args.checkpoint_out.is_some()
            || args.replay_out.is_some()
            || args.artifacts_out.is_some()
            || args.bundle_out.is_some()
            || args.pre_registration.is_some()
            || args.device_info.is_some()
        {
            return Err(
                "--compare-hash-files cannot be combined with simulation output options".to_owned(),
            );
        }
        return run_compare_hash_files(&args);
    }
    if args.compare_hash_format.is_some() {
        return Err("--compare-hash-format requires --compare-hash-files".to_owned());
    }
    if args.bench {
        if args.report_json.is_some() {
            return Err("--report-json is not supported with --bench".to_owned());
        }
        if args.lod_level.is_some()
            || args.lod_out.is_some()
            || args.lod_offset.is_some()
            || args.lod_limit.is_some()
            || args.lod_cell.is_some()
        {
            return Err("LOD options are not supported with --bench".to_owned());
        }
        if args.hash_checks.is_some() || args.hash_every.is_some() {
            return Err("--hash-checks/--hash-every are not supported with --bench".to_owned());
        }
        if args.metrics_out.is_some()
            || args.checkpoint_out.is_some()
            || args.replay_out.is_some()
            || args.artifacts_out.is_some()
            || args.bundle_out.is_some()
            || args.pre_registration.is_some()
            || args.device_info.is_some()
        {
            return Err("reproducibility export options are not supported with --bench".to_owned());
        }
        run_bench(&args)
    } else {
        run_normal(&args)
    }
}

fn print_help() {
    println!(
        "vitagene-headless {} — deterministic headless simulation\n\
\n\
USAGE:\n\
  vitagene-headless [OPTIONS]\n\
\n\
OPTIONS:\n\
  --seed <u64>            master RNG seed (default 42)\n\
  --ticks <u64>           base ticks to simulate (default 120 normal, 30 bench)\n\
  --cells <u32>           initial cells (default 8 normal, 1000 bench)\n\
  --width <u32>           world field grid width (default 32 normal; auto bench)\n\
  --height <u32>          world field grid height (default 32 normal; auto bench)\n\
  --max-cells <u32>       live-cell cap (default 4096 normal; 2*cells+16 bench)\n\
  --genome <path>         founder genome assembly (default genomes/reference/g0_phototroph.asm)\n\
  --scenario <json>       scenario JSON applied on top of defaults (CLI overrides)\n\
  --summary-every <n>     print a summary every n ticks; 0 disables (default 60)\n\
  --report-json <path|-> write canonical run manifest JSON to path (or stdout)\n\
  --lod-level <0..3>      semantic LOD JSON for final tick: 0 world, 1 chunks,\n\
                          2 cells, 3 cell_detail (names accepted)\n\
  --lod-out <path|->      write LOD JSON to path (stdout when omitted or `-`)\n\
  --lod-offset <u32>      L2 cells page offset (default 0)\n\
  --lod-limit <u32>       L2 cells page limit 1..=4096 (default 256)\n\
  --lod-cell <u64>        target cell id for L3 cell_detail (default lowest live)\n\
  --hash-checks <path>    write periodic state-hash checks JSON for the run\n\
  --hash-every <ticks>    hash-check interval in ticks (default 1000; needs --hash-checks)\n\
  --compare-hash-files <a.json> <b.json>\n\
                          compare two hash-check files and print a report\n\
  --compare-hash-format <json|text>\n\
                          comparison report format (default json)\n\
  --metrics-out <path>    write canonical metrics-series v1 JSON (Q16.16 raw values,\n\
                          units, explicit null/Unavailable reasons)\n\
  --checkpoint-out <dir>  commit a v2 snapshot checkpoint through persistence into\n\
                          the world repository directory <dir>\n\
  --replay-out <path>     write canonical replay journal JSONL importable by ReplayLog\n\
  --artifacts-out <path>  write BLAKE3/size/schema-version artifact refs report\n\
                          (manifest/metrics/replay/hash-checks/checkpoint)\n\
  --bundle-out <path>     write canonical experiment-bundle v1 JSON\n\
  --pre-registration <path> optional pre-registration file hashed into the bundle\n\
  --device-info <path>    optional device-info file hashed into the bundle\n\
  --verify-artifacts <path> verify artifact refs, files and checkpoint restore/hash\n\
  --verify-bundle <path>  verify experiment bundle, files and checkpoint restore/hash\n\
  --verify-report <path>  machine-readable verify report path (default <target>.verify.json)\n\
  --no-timing             omit the non-deterministic runtime block from --report-json\n\
  --bench                 throughput benchmark mode: passive HALT genome, 4096u cells\n\
  --help, -h              show this help\n\
  --version, -V           print version\n\
\n\
Exit code 0 on success; nonzero on argument, I/O, simulation, or audit errors.",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(2);
        }
    };
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_parses_all_flags() {
        let args = parse_args(
            [
                "--seed",
                "7",
                "--ticks",
                "15",
                "--cells",
                "3",
                "--width",
                "16",
                "--height",
                "20",
                "--max-cells",
                "50",
                "--genome",
                "g.asm",
                "--scenario",
                "s.json",
                "--summary-every",
                "5",
                "--report-json",
                "out.json",
                "--lod-level",
                "2",
                "--lod-out",
                "lod.json",
                "--lod-offset",
                "4",
                "--lod-limit",
                "8",
                "--lod-cell",
                "7",
                "--hash-every",
                "10",
                "--hash-checks",
                "checks.json",
                "--compare-hash-files",
                "a.json",
                "b.json",
                "--compare-hash-format",
                "text",
                "--metrics-out",
                "metrics.json",
                "--checkpoint-out",
                "checkpoint",
                "--replay-out",
                "replay.jsonl",
                "--artifacts-out",
                "artifacts.json",
                "--bundle-out",
                "bundle.json",
                "--verify-artifacts",
                "verify-artifacts.json",
                "--verify-bundle",
                "verify-bundle.json",
                "--verify-report",
                "verify-report.json",
                "--pre-registration",
                "pre.json",
                "--device-info",
                "device.json",
                "--no-timing",
                "--bench",
            ]
            .into_iter()
            .map(String::from),
        )
        .unwrap();
        assert_eq!(
            args,
            CliArgs {
                seed: Some(7),
                ticks: Some(15),
                cells: Some(3),
                width: Some(16),
                height: Some(20),
                max_cells: Some(50),
                genome: Some("g.asm".to_owned()),
                scenario: Some("s.json".to_owned()),
                summary_every: Some(5),
                report_json: Some("out.json".to_owned()),
                lod_level: Some(LodLevel::Cells),
                lod_out: Some("lod.json".to_owned()),
                lod_offset: Some(4),
                lod_limit: Some(8),
                lod_cell: Some(7),
                hash_every: Some(10),
                hash_checks: Some("checks.json".to_owned()),
                compare_hash_files: Some(("a.json".to_owned(), "b.json".to_owned())),
                compare_hash_format: Some(CompareHashFormat::Text),
                metrics_out: Some("metrics.json".to_owned()),
                checkpoint_out: Some("checkpoint".to_owned()),
                replay_out: Some("replay.jsonl".to_owned()),
                artifacts_out: Some("artifacts.json".to_owned()),
                bundle_out: Some("bundle.json".to_owned()),
                verify_artifacts: Some("verify-artifacts.json".to_owned()),
                verify_bundle: Some("verify-bundle.json".to_owned()),
                verify_report: Some("verify-report.json".to_owned()),
                pre_registration: Some("pre.json".to_owned()),
                device_info: Some("device.json".to_owned()),
                no_timing: true,
                bench: true,
                help: false,
                version: false,
            }
        );
    }

    #[test]
    fn parse_args_rejects_bad_input() {
        assert!(parse_args(["--seed"].into_iter().map(String::from)).is_err());
        assert!(parse_args(["--seed", "abc"].into_iter().map(String::from)).is_err());
        assert!(parse_args(["--ticks", "-1"].into_iter().map(String::from)).is_err());
        assert!(parse_args(["--lod-level", "9"].into_iter().map(String::from)).is_err());
        assert!(
            parse_args(
                ["--compare-hash-files", "only.json"]
                    .into_iter()
                    .map(String::from)
            )
            .is_err()
        );
        assert!(
            parse_args(
                ["--compare-hash-format", "yaml"]
                    .into_iter()
                    .map(String::from)
            )
            .is_err()
        );
        assert!(parse_args(["--bogus"].into_iter().map(String::from)).is_err());
        let help = parse_args(["--help"].into_iter().map(String::from)).unwrap();
        assert!(help.help);
    }

    #[test]
    fn scenario_json_applies_overrides_and_rejects_unknown_fields() {
        let text = r#"{
            "name": "test",
            "seed": 9,
            "ticks": 12,
            "initial_cells": 2,
            "world_width_cells": 8,
            "world_height_cells": 6,
            "light_q16": 0,
            "nutrients_q16": 65536,
            "mutation_enabled": false
        }"#;
        let scenario: ScenarioFile = serde_json::from_str(text).unwrap();
        let mut config = SimConfig::default();
        apply_scenario(&mut config, &scenario);
        assert_eq!(config.seed, 9);
        assert_eq!(config.initial_cells, 2);
        assert_eq!(config.world.width_cells, 8);
        assert_eq!(config.world.height_cells, 6);
        assert_eq!(config.light_uniform_raw, 0);
        assert_eq!(config.nutrients_uniform_raw, 65_536);
        config.validate().unwrap();
        let bad = serde_json::from_str::<ScenarioFile>(r#"{"unknown_field": 1}"#);
        assert!(bad.is_err());

        let patterned: ScenarioFile = serde_json::from_str(
            r#"{
                "name": "patterns",
                "seeds_planned": [1, 2],
                "light_gradient": {"min_q16": 6554, "max_q16": 65536, "axis": "x"},
                "nutrient_patches": {"count": 2, "radius": 3, "inside_q16": 4194304, "outside_q16": 131072},
                "light_cycle": {"period_ticks": 12, "on_ticks": 8, "on_level_q16": 65536, "off_level_q16": 0},
                "seed": 77
            }"#,
        )
        .unwrap();
        let mut config = SimConfig::default();
        apply_scenario(&mut config, &patterned);
        assert_eq!(
            config.light_gradient,
            Some(LightGradient {
                min_raw: 6554,
                max_raw: 65536,
                axis: LightAxis::X
            })
        );
        let patches = config.nutrient_patches.unwrap();
        assert_eq!(patches.seed, 77);
        assert_eq!(patches.count, 2);
        let cycle = config.light_cycle.unwrap();
        assert_eq!(cycle.period_ticks, 12);
        assert_eq!(cycle.level_raw_at(Tick(8)), 0);
        assert!(config.validate().is_err(), "gradient + cycle conflict");
        config.light_gradient = None;
        config.validate().unwrap();
    }

    #[test]
    fn bench_config_auto_sizes_world_for_thousand_and_ten_thousand_cells() {
        let c1k = bench_config(1_000, 42, None, None, None).unwrap();
        c1k.validate().unwrap();
        assert_eq!(c1k.initial_cells, 1_000);
        assert_eq!(c1k.max_cells, 2_016);
        assert_eq!(c1k.cell.initial_energy_raw, BENCH_INITIAL_ENERGY_RAW);
        assert!(c1k.world.width_cells >= 80);

        let c10k = bench_config(10_000, 42, None, None, None).unwrap();
        c10k.validate().unwrap();
        assert_eq!(c10k.initial_cells, 10_000);
        assert!(c10k.world.width_cells >= 224);
        assert!(bench_config(0, 42, None, None, None).is_err());
        assert!(bench_config(10, 42, None, None, Some(5)).is_err());
    }

    #[test]
    fn run_small_simulation_succeeds_and_reports_division() {
        let args = CliArgs {
            seed: Some(42),
            ticks: Some(100),
            cells: Some(2),
            summary_every: Some(0),
            ..CliArgs::default()
        };
        run(args).unwrap();
    }

    #[test]
    fn s2_uniform_control_scenario_has_equal_total_nutrient_mass() {
        let patchy: ScenarioFile =
            serde_json::from_str(include_str!("../../../scenarios/s2_patchy_nutrients.json"))
                .unwrap();
        let uniform: ScenarioFile =
            serde_json::from_str(include_str!("../../../scenarios/s2_uniform_control.json"))
                .unwrap();
        let mut patchy_config = SimConfig::default();
        apply_scenario(&mut patchy_config, &patchy);
        patchy_config.validate().unwrap();
        let mut uniform_config = SimConfig::default();
        apply_scenario(&mut uniform_config, &uniform);
        uniform_config.validate().unwrap();
        assert_eq!(patchy_config.world.width_cells, 512);
        assert_eq!(patchy_config.world.height_cells, 512);

        let pattern = patchy_config.nutrient_patches.unwrap();
        let width = patchy_config.world.width_cells;
        let height = patchy_config.world.height_cells;
        let mut grid = vec![false; (width * height) as usize];
        for (cx, cy) in vitagene_scheduler::nutrient_patch_centers(&pattern, width, height) {
            let r = i64::from(pattern.radius);
            let y0 = (i64::from(cy) - r).max(0) as u32;
            let y1 = (i64::from(cy) + r).min(i64::from(height) - 1) as u32;
            let x0 = (i64::from(cx) - r).max(0) as u32;
            let x1 = (i64::from(cx) + r).min(i64::from(width) - 1) as u32;
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let dx = i64::from(x) - i64::from(cx);
                    let dy = i64::from(y) - i64::from(cy);
                    if dx * dx + dy * dy <= r * r {
                        grid[(y * width + x) as usize] = true;
                    }
                }
            }
        }
        let inside = grid.iter().filter(|value| **value).count() as i64;
        let cells = i64::from(width) * i64::from(height);
        let patchy_total = inside * i64::from(pattern.inside_raw)
            + (cells - inside) * i64::from(pattern.outside_raw);
        let uniform_total = cells * i64::from(uniform_config.nutrients_uniform_raw);
        assert_eq!(inside, 5_654);
        assert_eq!(patchy_total, uniform_total);
        assert_eq!(patchy_total, 57_333_252_096);
    }
}
