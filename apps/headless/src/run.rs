use std::path::PathBuf;
use std::time::Instant;

use vitagene_core::{CellId, Tick, Vec2};
use vitagene_replay::{
    DEFAULT_HASH_CHECK_INTERVAL_TICKS, HashCheckCadence, StateHashCheck, export_replay_jsonl,
};
use vitagene_scheduler::lod::{LOD_DEFAULT_CELL_LIMIT, LodLevel, LodQuery};
use vitagene_scheduler::{SimConfig, SimSummary, Simulation};

use crate::assets::AssetResolver;
use crate::cli::{CliArgs, ExportProfile, print_help};
use crate::export::{
    commit_checkpoint_at, write_artifacts_report, write_experiment_bundle, write_hash_checks,
};
use crate::manifest::{self, ManifestMeta, RuntimeInfo, build_run_manifest, manifest_to_json};
use crate::metrics::{build_metrics_series, metrics_to_json};
use crate::scenario::{
    FeedingStats, ScenarioFile, apply_scenario, bench_config, load_founders, parse_scenario_str,
    validate_scenario,
};
use crate::verify::{run_compare_hash_files, run_verify};
use crate::version;
use crate::{
    BENCH_GENOME_ASM, BENCH_INITIAL_ENERGY_RAW, DEFAULT_BENCH_CELLS, DEFAULT_BENCH_TICKS,
    DEFAULT_SUMMARY_EVERY, DEFAULT_TICKS,
};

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

fn print_gas(
    monitor: Option<&vitagene_scheduler::GasMonitor>,
    sim: &Simulation,
    site: Option<(u32, u32)>,
) {
    let Some(monitor) = monitor else {
        return;
    };
    let report = monitor.report(sim);
    let print = |name: &str, r: &vitagene_scheduler::GasRegion| {
        let id = |cell: Option<CellId>| cell.map_or_else(|| "-".into(), |id| id.raw().to_string());
        let photo = if sim.config().ruleset.uses_photooxidation() {
            format!(
                " toxin_absorbed_raw={} photooxidized_raw={}",
                r.toxin_absorbed_raw, r.photooxidized_raw
            )
        } else {
            String::new()
        };
        println!(
            "gas: scope={name} from={} to={} oxygen_raw={} carbon_dioxide_raw={} oxygen_inflow_raw={} carbon_dioxide_inflow_raw={} produced_raw={} consumed_raw={} detritus_raw={} returned_nutrients_raw={} grazed_raw={} shortages={} last_failure={:?} producer={} eater={} scavenger={} toxins_raw={} detoxified_raw={}{photo}",
            report.start_tick,
            report.end_tick,
            r.oxygen_raw,
            r.carbon_dioxide_raw,
            r.oxygen_inflow_raw,
            r.carbon_dioxide_inflow_raw,
            r.produced_raw,
            r.consumed_raw,
            r.detritus_raw,
            r.returned_nutrients_raw,
            r.grazed_raw,
            r.shortages,
            r.last_failure,
            id(r.producer),
            id(r.eater),
            id(r.scavenger),
            r.toxins_raw,
            r.detoxified_raw
        );
    };
    print("world", &report.total);
    if let Some((x, y)) = site
        && let Some(region) = report.region(x, y)
    {
        print(&format!("{x},{y}"), region);
    }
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

pub(crate) struct PreparedWorld {
    pub(crate) sim: Simulation,
    pub(crate) ticks: u64,
    summary_every: u64,
    scenario: Option<ScenarioFile>,
    founders: Vec<manifest::GenomeRefInfo>,
}

/// Keep scenario resolution, founder order and CLI overrides identical across runners.
pub(crate) fn prepare_world(args: &CliArgs) -> Result<PreparedWorld, String> {
    let resolver = AssetResolver::from_env(args.assets_dir.as_deref());
    // Optional scenario JSON (explicit path, asset root, or embedded fixture).
    let (scenario, scenario_dir): (Option<ScenarioFile>, Option<PathBuf>) =
        if let Some(path) = args.scenario.as_deref() {
            let loaded = resolver
                .load_scenario(path)
                .map_err(|error| format!("failed to read scenario `{path}`: {error}"))?;
            let scenario = parse_scenario_str(&loaded.source)
                .map_err(|error| format!("failed to parse scenario `{path}`: {error}"))?;
            (Some(scenario), loaded.dir)
        } else {
            (None, None)
        };

    let mut config = SimConfig::default();
    let mut ticks = DEFAULT_TICKS;
    let mut summary_every = DEFAULT_SUMMARY_EVERY;
    if let Some(scenario) = &scenario {
        validate_scenario(scenario)?;
        apply_scenario(&mut config, scenario);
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

    let founder_load = load_founders(
        &resolver,
        args.genome.as_deref(),
        scenario.as_ref(),
        scenario_dir.as_deref(),
        &config,
    )?;
    let founder_positions = founder_load.positions;
    let mut founders = Vec::new();
    let mut genomes = Vec::new();
    for (path, source) in founder_load.roster {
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
    let mut sim = Simulation::new_with_founders_at(config, &genomes, founder_positions.as_deref())
        .map_err(|error| format!("failed to initialize simulation: {error}"))?;
    args.prepare_export(&mut sim)?;
    Ok(PreparedWorld {
        sim,
        ticks,
        summary_every,
        scenario,
        founders,
    })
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
    let PreparedWorld {
        mut sim,
        ticks,
        summary_every,
        scenario,
        founders,
    } = prepare_world(args)?;
    let initial_founder_positions: Vec<Vec2> =
        sim.cells().iter().map(|cell| cell.position).collect();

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
    let mut gas = vitagene_scheduler::GasMonitor::new(&sim);
    if let Some((x, y)) = args.gas_region {
        if gas.is_none() {
            return Err("--gas-region requires the gas cycle".into());
        }
        if x >= sim.world().width_cells() || y >= sim.world().height_cells() {
            return Err("--gas-region outside field grid".into());
        }
    }
    let initial_inventory = sim.gas_inventory().map(|g| g.closed_sums());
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
        if let Some(monitor) = &mut gas {
            monitor.observe(&sim);
        }
        let tick = sim.tick().get();
        if summary_every > 0 && tick.is_multiple_of(summary_every) {
            print_summary_line(&sim.summary());
            feeding.print(&sim);
            print_gas(gas.as_ref(), &sim, args.gas_region);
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
        print_gas(gas.as_ref(), &sim, args.gas_region);
    }
    if sim.gas_inventory().map(|g| g.closed_sums()) != initial_inventory {
        return Err(format!(
            "gas inventory mismatch at tick {}",
            sim.tick().get()
        ));
    }
    if !summary.balanced {
        return Err(format!(
            "conservation audit failed at tick {}: matter_residual={} energy_residual={}",
            sim.tick().get(),
            summary.matter_residual_raw,
            summary.energy_residual_raw
        ));
    }
    if let Some(path) = args.leaderboard_out.as_deref() {
        let json = crate::leaderboard::build_run_leaderboard_json(&sim, args)?;
        if path == "-" {
            println!("\n{json}");
        } else {
            std::fs::write(path, json.as_bytes()).map_err(|error| {
                format!("failed to write leaderboard snapshot `{path}`: {error}")
            })?;
        }
    }
    if let Some(path) = args.hash_checks.as_deref() {
        write_hash_checks(path, hash_interval, &hash_checks)?;
    }
    let scenario_meta = scenario.as_ref();
    let meta = ManifestMeta {
        genesis_binding_v1: match args.export_profile {
            ExportProfile::Current => Some(
                sim.replay_log()
                    .genesis_binding_v1_hex()
                    .ok_or("missing genesis binding")?,
            ),
            ExportProfile::LegacyV11 => None,
        },
        scenario_name,
        scenario_path: args.scenario.as_deref(),
        description: scenario_meta.and_then(|value| value.description.as_deref()),
        scenario_schema_version: scenario_meta
            .and_then(|value| value.schema_version)
            .unwrap_or(1),
        seeds_planned: scenario_meta
            .and_then(|value| value.seeds_planned.as_deref())
            .unwrap_or(&[]),
        ticks,
        summary_every,
        founders,
        founder_positions: &initial_founder_positions,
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
        let mut log = sim.replay_log().clone();
        let compatibility = vitagene_scheduler::runtime_replay_compatibility(
            crate::replay::engine_build_id(),
            sim.config(),
            crate::HEADLESS_WORLD_ID,
        )
        .map_err(|error| format!("failed to derive replay compatibility: {error}"))?;
        log.set_compatibility(Some(compatibility));
        if args.export_profile == ExportProfile::LegacyV11 {
            log.set_genesis_binding_v1(None);
        }
        let jsonl = export_replay_jsonl(&log)
            .map_err(|error| format!("failed to export replay JSONL: {error}"))?;
        std::fs::write(path, jsonl.as_bytes())
            .map_err(|error| format!("failed to write replay JSONL `{path}`: {error}"))?;
    }

    // Committed v2 checkpoint export through the persistence repository.
    let checkpoint_commit = args
        .checkpoint_out
        .as_deref()
        // The v2 portable container also stores the branch creation timestamp.
        .map(|dir| {
            commit_checkpoint_at(&sim, dir, args.export_profile, args.no_timing.then_some(0))
        })
        .transpose()?;

    // Canonical artifacts references (`vitagene.run-artifacts` v1).
    if let Some(artifacts_path) = args.artifacts_out.as_deref() {
        write_artifacts_report(
            args,
            artifacts_path,
            manifest_file_path.as_ref(),
            &canonical_manifest,
            checkpoint_commit.as_ref(),
        )?;
    }

    // Canonical experiment bundle (`vitagene.experiment-bundle` v1).
    if let Some(bundle_path) = args.bundle_out.as_deref() {
        write_experiment_bundle(
            args,
            bundle_path,
            &canonical_manifest,
            &canonical_manifest_value,
            manifest_file_path.as_ref(),
            &meta,
            checkpoint_commit.as_ref(),
            metrics_sample_count,
            metrics_sample_interval,
            metrics_last_sample.as_ref(),
        )?;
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
pub(crate) fn run(args: CliArgs) -> Result<(), String> {
    if args.help {
        print_help();
        return Ok(());
    }
    if args.version {
        println!("{}", version::version_line("vitagene-headless"));
        return Ok(());
    }
    args.export_profile.validate(
        args.report_json.is_some()
            || args.artifacts_out.is_some()
            || args.bundle_out.is_some()
            || args.replay_out.is_some()
            || args.checkpoint_out.is_some(),
    )?;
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
            || args.leaderboard_out.is_some()
            || crate::leaderboard::has_tuning_flags(&args)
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
    if args.replay_journal.is_some()
        || args.checkpoint_in.is_some()
        || args.json_out.is_some()
        || args.hash_checks_out.is_some()
    {
        return Err(
            "--journal/--checkpoint/--json-out/--hash-checks-out require the `replay` subcommand"
                .to_owned(),
        );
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
            || args.leaderboard_out.is_some()
            || crate::leaderboard::has_tuning_flags(&args)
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
    if args.leaderboard_out.is_none() && crate::leaderboard::has_tuning_flags(&args) {
        return Err("--leaderboard-* options require --leaderboard-out".to_owned());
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
            || args.leaderboard_out.is_some()
            || crate::leaderboard::has_tuning_flags(&args)
        {
            return Err("reproducibility export options are not supported with --bench".to_owned());
        }
        run_bench(&args)
    } else {
        run_normal(&args)
    }
}
