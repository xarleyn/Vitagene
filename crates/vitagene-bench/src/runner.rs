//! End-to-end simulation benchmark runner producing `vitagene.bench-report`
//! v1 JSON reports from real `vitagene-scheduler` runs.

use std::collections::BTreeMap;
use std::time::Instant;

use vitagene_scheduler::{ExecutionRuntime, Simulation};

use crate::config::{BenchmarkKind, DEFAULT_CHUNK_SIZE, build_sim_config};
use crate::env::{probe_engine, probe_environment, probe_git_commit};
use crate::memory;
use crate::report::{
    Artifacts, BenchReport, Checks, DeterminismChecks, Environment, GenomeInfo, HashMetrics,
    MemoryMetrics, Metrics, PhasesMs, RawRun, ReportConfig, RunStatistics, SCHEMA_NAME,
    SCHEMA_VERSION, StateMetrics, Throughput, TickLatency, WorldInfo, default_run_id,
};
use crate::stats::{bootstrap_median_ci95, cv_percent, median, percentile_sorted};

/// Number of separate `state_hash()` calls timed after the measured window.
pub const HASH_CALLS: u32 = 5;

/// Default canonical VM chunk size used by benchmark runs.
pub const DEFAULT_EXECUTION_CHUNK_SIZE: u32 = 64;
/// Base note recorded in every report's `artifacts.notes`.
pub const BASELINE_STATE_NOTE: &str = "execution: deterministic reference backend; workers>1 runs chunked GeneVM batches on scoped OS threads with canonical CellId merge; ephemeral workers/chunk size are excluded from state_hash";
/// Method note for comparison and aggregation.
pub const METHOD_NOTE: &str = "method: one fresh process per run; warmup ticks excluded; measured window timed around Simulation::step with per-tick Instant samples; state_hash excluded from throughput timing";
/// Counters note.
pub const COUNTERS_NOTE: &str = "checks.births/deaths/mutations/vm_instructions are deltas over the measured window after warmup; live_cells_start/end/mean are from the same window (mean over post-step samples)";
/// Latency method note.
pub const LATENCY_NOTE: &str = "tick_latency_ms percentiles use nearest-rank on sorted per-tick samples; wall time includes per-tick Instant::now calls";
/// Phases note.
pub const PHASES_NOTE: &str = "phases_ms fields are null: vitagene-scheduler exposes no per-phase wall-time instrumentation (only deterministic SimCounters)";
/// Hash note.
pub const HASH_NOTE: &str = "hash: timed calls measure Simulation::state_hash() digest only (hex formatting excluded), called once per entry after the measured window; per_tick_overhead_ms is null";
/// State/memory note.
pub const STATE_NOTE: &str = "metrics.state raw/stored snapshot bytes are null: scheduler has no populated snapshot DTO pipeline in this harness; memory is OS working set (see memory.allocations_note)";
/// CI method note.
pub const CI_NOTE: &str = "ci95: deterministic percentile bootstrap of the median of repeat ticks_per_sec (SplitMix64 seed 0x5649544147454e45, 2000 resamples)";

/// Options for one end-to-end report run.
#[derive(Debug, Clone)]
pub struct RunOptions {
    pub kind: BenchmarkKind,
    pub seed: u64,
    pub ticks: u64,
    pub warmup_ticks: u64,
    pub repeat_index: u32,
    pub workers: u32,
    pub notes: String,
    pub environment_override: Option<Environment>,
    pub run_id: Option<String>,
}

impl RunOptions {
    /// Default options for a built-in profile.
    pub fn for_kind(kind: BenchmarkKind) -> Self {
        Self {
            kind,
            seed: crate::config::DEFAULT_SEED,
            ticks: kind.default_ticks(),
            warmup_ticks: kind.default_warmup_ticks(),
            repeat_index: 1,
            workers: 1,
            notes: String::new(),
            environment_override: None,
            run_id: None,
        }
    }
}

/// Runs one simulation benchmark and returns its full report.
pub fn run_single(options: &RunOptions) -> Result<BenchReport, String> {
    if options.ticks == 0 {
        return Err("measured ticks must be positive".to_owned());
    }
    if options.repeat_index == 0 {
        return Err("repeat index starts at 1".to_owned());
    }
    if options.workers == 0 {
        return Err("workers must be positive".to_owned());
    }
    let kind = options.kind;
    let config = build_sim_config(kind, options.seed, options.ticks, DEFAULT_CHUNK_SIZE)?;
    let genome = vitagene_genome::assemble(kind.genome_asm())
        .map_err(|error| format!("failed to assemble founder genome: {error}"))?;
    let genome_bytes = genome
        .encode()
        .map_err(|error| format!("failed to encode founder genome: {error}"))?;
    let genome_digest = vitagene_genome::digest_bytes(&genome_bytes);
    let genome_blake3 = format!("blake3:{}", hex_encode(&genome_digest));

    let mut sim = Simulation::from_asm(config.clone(), kind.genome_asm())
        .map_err(|error| format!("failed to initialize simulation: {error}"))?;
    sim.set_execution_runtime(
        ExecutionRuntime::new(options.workers, DEFAULT_EXECUTION_CHUNK_SIZE)
            .map_err(|error| format!("invalid execution runtime: {error}"))?,
    )
    .map_err(|error| format!("failed to set execution runtime: {error}"))?;

    for tick in 0..options.warmup_ticks {
        sim.step()
            .map_err(|error| format!("warmup failed at tick {}: {error}", tick + 1))?;
    }

    let live_start = sim.cells().len() as u32;
    let counters_start = sim.counters().clone();

    let mut tick_ms = Vec::with_capacity(options.ticks as usize);
    let mut live_sum: u64 = 0;
    let wall_start = Instant::now();
    for tick in 0..options.ticks {
        let tick_start = Instant::now();
        sim.step()
            .map_err(|error| format!("measured run failed at tick {}: {error}", tick + 1))?;
        tick_ms.push(tick_start.elapsed().as_secs_f64() * 1_000.0);
        live_sum += sim.cells().len() as u64;
    }
    let wall_secs = wall_start.elapsed().as_secs_f64();
    let summary = sim.summary();
    let counters_end = sim.counters().clone();
    let live_end = summary.live_cells;
    let live_mean = if options.ticks > 0 {
        live_sum as f64 / options.ticks as f64
    } else {
        f64::from(live_start)
    };

    let memory_sample = memory::sample();

    // Time state_hash separately, outside the throughput window.
    let mut hash_ms = Vec::with_capacity(HASH_CALLS as usize);
    let mut state_hash_bytes = [0u8; 32];
    for _ in 0..HASH_CALLS {
        let start = Instant::now();
        state_hash_bytes = sim.state_hash();
        hash_ms.push(start.elapsed().as_secs_f64() * 1_000.0);
    }
    let state_hash = hex_encode(&state_hash_bytes);
    let mut sorted_hash_ms = hash_ms.clone();
    sorted_hash_ms.sort_by(|a, b| a.total_cmp(b));
    let hash_total_ms = hash_ms.iter().sum::<f64>();

    let births = counters_end.births.saturating_sub(counters_start.births);
    let deaths = counters_end.deaths.saturating_sub(counters_start.deaths);
    let mutations = counters_end
        .mutation_events
        .saturating_sub(counters_start.mutation_events);
    let vm_instructions = counters_end
        .vm_instructions
        .saturating_sub(counters_start.vm_instructions);

    let ticks_per_sec = if wall_secs > 0.0 {
        options.ticks as f64 / wall_secs
    } else {
        0.0
    };
    let ns_per_tick = if options.ticks > 0 {
        wall_secs * 1e9 / options.ticks as f64
    } else {
        0.0
    };
    let instructions_per_sec = if wall_secs > 0.0 {
        vm_instructions as f64 / wall_secs
    } else {
        0.0
    };

    let mut sorted_tick_ms = tick_ms.clone();
    sorted_tick_ms.sort_by(|a, b| a.total_cmp(b));
    let tick_p50 = percentile_sorted(&sorted_tick_ms, 0.50).unwrap_or(0.0);
    let tick_p95 = percentile_sorted(&sorted_tick_ms, 0.95).unwrap_or(0.0);
    let tick_p99 = percentile_sorted(&sorted_tick_ms, 0.99).unwrap_or(0.0);
    let tick_max = sorted_tick_ms.last().copied().unwrap_or(0.0);

    let world = sim.world();
    let width = world.width_cells();
    let height = world.height_cells();
    let field_cells = f64::from(width) * f64::from(height);
    let density = if field_cells > 0.0 {
        f64::from(kind.cells()) / field_cells
    } else {
        0.0
    };
    let world_info = WorldInfo {
        width_cells: width,
        height_cells: height,
        cell_size_q16: world.cell_size().raw(),
        field_mode: kind.field_mode().to_owned(),
        chunk_size: config.world.chunk_size,
        max_cells: config.max_cells,
        density_cells_per_field_cell: density,
    };
    let genome_info = GenomeInfo {
        path: kind.genome_path().to_owned(),
        instructions: u32::try_from(genome.instruction_count()).unwrap_or(u32::MAX),
        canonical_blake3: genome_blake3,
    };
    let report_config = ReportConfig {
        scale: kind.cells(),
        profile: kind.profile().to_owned(),
        scenario: kind.scenario().to_owned(),
        seed: options.seed,
        ticks: options.ticks,
        warmup_ticks: options.warmup_ticks,
        measured_ticks: options.ticks,
        repeat_index: options.repeat_index,
        workers: options.workers,
        chunk_size: config.world.chunk_size,
        parallel_backend: options.workers > 1,
        world: world_info,
        genome: genome_info,
        mutation_enabled: kind.mutation_enabled(),
        mutation_rate_ppm: kind.mutation_rate_ppm(),
    };

    let mut workers_hashes = BTreeMap::new();
    workers_hashes.insert(options.workers.to_string(), state_hash.clone());
    let determinism = DeterminismChecks {
        workers_hashes,
        dto_byte_equal: None,
        checkpoint_byte_equal: None,
    };
    let checks = Checks {
        state_hash: state_hash.clone(),
        golden_match: None,
        audit_balanced: summary.balanced,
        live_cells_start: live_start,
        live_cells_end: live_end,
        live_cells_mean: live_mean,
        births,
        deaths,
        mutations,
        vm_instructions,
        determinism,
    };

    let (status, invalid_reason) = if summary.balanced {
        ("ok".to_owned(), None)
    } else {
        (
            "invalid".to_owned(),
            Some(format!(
                "conservation audit unbalanced: matter_residual_raw={} energy_residual_raw={}",
                summary.matter_residual_raw, summary.energy_residual_raw
            )),
        )
    };

    let memory_metrics = MemoryMetrics {
        rss_steady_bytes: memory_sample.map(|m| m.steady_bytes),
        rss_peak_bytes: memory_sample.map(|m| m.peak_bytes),
        bytes_per_cell_peak: memory_sample.and_then(|m| {
            if live_end > 0 {
                Some(m.peak_bytes as f64 / f64::from(live_end))
            } else {
                None
            }
        }),
        allocations_note: Some(match memory_sample {
            Some(sample) => format!("{}; no allocation counter", sample.method),
            None => "memory probe unavailable on this platform".to_owned(),
        }),
    };

    let metrics = Metrics {
        throughput: Throughput {
            ticks_per_sec,
            ns_per_tick,
            instructions_per_sec,
        },
        tick_latency_ms: TickLatency {
            p50: tick_p50,
            p95: tick_p95,
            p99: tick_p99,
            max: tick_max,
            count: options.ticks,
        },
        phases_ms: PhasesMs::unavailable(),
        memory: memory_metrics,
        state: StateMetrics {
            raw_snapshot_bytes: None,
            stored_bytes: None,
            sections: BTreeMap::new(),
            bytes_per_cell_state: None,
        },
        hash: HashMetrics {
            calls: HASH_CALLS,
            total_ms: Some(hash_total_ms),
            p50_ms: percentile_sorted(&sorted_hash_ms, 0.50),
            p95_ms: percentile_sorted(&sorted_hash_ms, 0.95),
            per_tick_overhead_ms: None,
        },
        persistence: None,
    };

    let raw_run = RawRun {
        run_index: options.repeat_index,
        report_file: None,
        wall_secs,
        ticks_per_sec,
        ns_per_tick,
        tick_p50_ms: tick_p50,
        tick_p95_ms: tick_p95,
        tick_p99_ms: tick_p99,
        tick_max_ms: tick_max,
        live_cells_start: live_start,
        live_cells_end: live_end,
        live_cells_mean: live_mean,
        births,
        deaths,
        mutations,
        vm_instructions,
        balanced: summary.balanced,
        state_hash: state_hash.clone(),
        status: status.clone(),
    };
    let statistics = RunStatistics {
        repeat_count: 1,
        aggregate_ticks_per_sec_median: Some(ticks_per_sec),
        ci95_low: Some(ticks_per_sec),
        ci95_high: Some(ticks_per_sec),
        cv_percent: Some(0.0),
        raw_runs: vec![raw_run],
    };

    let environment = match &options.environment_override {
        Some(env) => {
            let mut env = env.clone();
            if !options.notes.is_empty() {
                env.background_load_notes = options.notes.clone();
            }
            env
        }
        None => probe_environment(&options.notes),
    };

    let run_id = options
        .run_id
        .clone()
        .unwrap_or_else(|| default_run_id(kind.id(), options.workers, options.repeat_index));

    let mut notes = vec![
        BASELINE_STATE_NOTE.to_owned(),
        METHOD_NOTE.to_owned(),
        COUNTERS_NOTE.to_owned(),
        LATENCY_NOTE.to_owned(),
        PHASES_NOTE.to_owned(),
        HASH_NOTE.to_owned(),
        STATE_NOTE.to_owned(),
        CI_NOTE.to_owned(),
    ];
    notes.push(format!(
        "cargo_profile={}; chunk_size={}; world_config_width={}; world_config_height={}; measured_ticks={}; warmup_ticks={}",
        if cfg!(debug_assertions) { "debug" } else { "release" },
        config.world.chunk_size,
        config.world.width_cells,
        config.world.height_cells,
        options.ticks,
        options.warmup_ticks
    ));
    notes.push(format!(
        "profile_params: initial_spacing_raw={}; light_uniform_raw={}; nutrients_uniform_raw={}; cell_initial_energy_raw={}; max_cells={}; metrics_max_rows={:?}",
        config.initial_spacing.raw(),
        config.light_uniform_raw,
        config.nutrients_uniform_raw,
        config.cell.initial_energy_raw,
        config.max_cells,
        config.metrics_max_rows
    ));
    if let Some(commit) = probe_git_commit() {
        notes.push(format!("git_commit={commit}"));
    }
    notes.push(format!(
        "command=vitagene-bench run --benchmark-id {} --seed {} --ticks {} --warmup-ticks {} --repeat-index {} --workers {}",
        kind.id(),
        options.seed,
        options.ticks,
        options.warmup_ticks,
        options.repeat_index,
        options.workers
    ));
    notes.push(format!(
        "execution_runtime: workers={}; execution_chunk_size={}; parallel_backend={}",
        options.workers,
        DEFAULT_EXECUTION_CHUNK_SIZE,
        options.workers > 1
    ));
    if kind == BenchmarkKind::E10k {
        notes.push(
            "E10K is a short throughput slice across the first division (population doubles 10000 -> 20000; mutations enabled at 250000 ppm); it is not a long biological run and does not satisfy the full 300-tick E10K gate window"
                .to_owned(),
        );
    }

    Ok(BenchReport {
        schema: SCHEMA_NAME.to_owned(),
        schema_version: SCHEMA_VERSION,
        run_id,
        benchmark_id: kind.id().to_owned(),
        status,
        invalid_reason,
        environment,
        engine: probe_engine(),
        config: report_config,
        checks,
        metrics,
        render: None,
        statistics,
        artifacts: Artifacts {
            stdout_log: None,
            criterion_dir: None,
            tracy_trace: None,
            checkpoint_dir: None,
            notes,
        },
    })
}

/// Appends a note to an existing report's artifacts.
pub fn append_note(report: &mut BenchReport, note: impl Into<String>) {
    report.artifacts.notes.push(note.into());
}

/// Recomputes aggregate `statistics` from raw run reports.
///
/// The reports must be ordered by `config.repeat_index`; returns an error on
/// an empty slice or inconsistent benchmark/seed/config metadata.
pub fn aggregate_statistics(
    runs: &[&BenchReport],
    report_files: &[Option<String>],
) -> Result<RunStatistics, String> {
    if runs.is_empty() {
        return Err("no runs to aggregate".to_owned());
    }
    let first = runs[0];
    for run in runs {
        if run.benchmark_id != first.benchmark_id
            || run.config.seed != first.config.seed
            || run.config.workers != first.config.workers
            || run.config.scale != first.config.scale
            || run.config.ticks != first.config.ticks
            || run.config.warmup_ticks != first.config.warmup_ticks
        {
            return Err(
                "cannot aggregate reports with different benchmark/config metadata".to_owned(),
            );
        }
    }
    let mut raw_runs = Vec::with_capacity(runs.len());
    for (index, run) in runs.iter().enumerate() {
        let latency = &run.metrics.tick_latency_ms;
        raw_runs.push(RawRun {
            run_index: run.config.repeat_index,
            report_file: report_files.get(index).cloned().unwrap_or(None),
            wall_secs: run
                .statistics
                .raw_runs
                .first()
                .map(|raw| raw.wall_secs)
                .unwrap_or(0.0),
            ticks_per_sec: run.metrics.throughput.ticks_per_sec,
            ns_per_tick: run.metrics.throughput.ns_per_tick,
            tick_p50_ms: latency.p50,
            tick_p95_ms: latency.p95,
            tick_p99_ms: latency.p99,
            tick_max_ms: latency.max,
            live_cells_start: run.checks.live_cells_start,
            live_cells_end: run.checks.live_cells_end,
            live_cells_mean: run.checks.live_cells_mean,
            births: run.checks.births,
            deaths: run.checks.deaths,
            mutations: run.checks.mutations,
            vm_instructions: run.checks.vm_instructions,
            balanced: run.checks.audit_balanced,
            state_hash: run.checks.state_hash.clone(),
            status: run.status.clone(),
        });
    }
    let throughputs: Vec<f64> = raw_runs.iter().map(|raw| raw.ticks_per_sec).collect();
    let med = median(&throughputs);
    let (ci_low, ci_high) = match bootstrap_median_ci95(&throughputs) {
        Some((low, high)) => (Some(low), Some(high)),
        None => (None, None),
    };
    let cv = cv_percent(&throughputs);
    Ok(RunStatistics {
        repeat_count: u32::try_from(raw_runs.len()).unwrap_or(u32::MAX),
        aggregate_ticks_per_sec_median: med,
        ci95_low: ci_low,
        ci95_high: ci_high,
        cv_percent: cv,
        raw_runs,
    })
}

/// Hex-encodes bytes (lowercase).
pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Convenience accessor used by tests: `serialize` helper for report files.
pub fn write_report_file(report: &BenchReport, path: &std::path::Path) -> Result<(), String> {
    let json = report
        .to_json_pretty()
        .map_err(|error| format!("failed to serialize report: {error}"))?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create `{}`: {error}", parent.display()))?;
    }
    std::fs::write(path, json.as_bytes())
        .map_err(|error| format!("failed to write report `{}`: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DEFAULT_SEED;

    #[test]
    fn runner_selects_expected_world_and_deterministic_hashes() {
        let mut options = RunOptions::for_kind(BenchmarkKind::P1k);
        options.ticks = 6;
        options.warmup_ticks = 2;
        options.seed = DEFAULT_SEED;
        let a = run_single(&options).unwrap();
        let b = run_single(&options).unwrap();
        assert_eq!(a.benchmark_id, "P1K");
        assert_eq!(a.config.world.width_cells, 80);
        assert_eq!(a.config.scale, 1_000);
        assert_eq!(a.config.profile, "passive");
        assert_eq!(a.checks.state_hash, b.checks.state_hash);
        assert_eq!(a.checks.vm_instructions, b.checks.vm_instructions);
        assert!(a.checks.audit_balanced);
        assert_eq!(a.status, "ok");
        assert_eq!(
            a.deterministic_json().unwrap(),
            b.deterministic_json().unwrap()
        );
        assert_eq!(a.checks.live_cells_start, 1_000);
        assert_eq!(a.checks.live_cells_end, 1_000);
        assert_eq!(a.checks.births, 0);
        assert_eq!(a.checks.deaths, 0);
        assert_eq!(a.checks.mutations, 0);
        assert_eq!(a.metrics.tick_latency_ms.count, 6);
        assert_eq!(a.metrics.hash.calls, HASH_CALLS);
    }

    #[test]
    fn aggregate_statistics_is_deterministic_and_orders_raw_runs() {
        let mut options = RunOptions::for_kind(BenchmarkKind::P1k);
        options.ticks = 3;
        options.warmup_ticks = 1;
        let mut r1 = run_single(&RunOptions {
            repeat_index: 1,
            ..options.clone()
        })
        .unwrap();
        let mut r2 = run_single(&RunOptions {
            repeat_index: 2,
            ..options.clone()
        })
        .unwrap();
        r1.metrics.throughput.ticks_per_sec = 100.0;
        r2.metrics.throughput.ticks_per_sec = 200.0;
        let paths = [Some("r1.json".to_owned()), Some("r2.json".to_owned())];
        let stats = aggregate_statistics(&[&r1, &r2], &paths).unwrap();
        assert_eq!(stats.repeat_count, 2);
        assert_eq!(stats.aggregate_ticks_per_sec_median, Some(150.0));
        assert_eq!(stats.raw_runs.len(), 2);
        assert_eq!(stats.raw_runs[0].run_index, 1);
        assert_eq!(stats.raw_runs[1].run_index, 2);
        let stats_again = aggregate_statistics(&[&r1, &r2], &paths).unwrap();
        assert_eq!(stats, stats_again);
    }

    #[test]
    fn hex_encode_is_lowercase_and_fixed_width() {
        assert_eq!(hex_encode(&[0, 1, 0xab, 0xff]), "0001abff");
    }

    #[test]
    fn runner_worker_counts_preserve_state_hash() {
        let mut options = RunOptions::for_kind(BenchmarkKind::P1k);
        options.ticks = 2;
        options.warmup_ticks = 0;
        let mut hashes = Vec::new();
        for workers in [1u32, 2, 4, 8] {
            options.workers = workers;
            let report = run_single(&options).unwrap();
            assert_eq!(report.config.workers, workers);
            assert_eq!(report.config.parallel_backend, workers > 1);
            assert_eq!(report.status, "ok");
            assert!(
                report
                    .checks
                    .determinism
                    .workers_hashes
                    .contains_key(&workers.to_string())
            );
            hashes.push(report.checks.state_hash);
        }
        assert!(hashes.windows(2).all(|pair| pair[0] == pair[1]));
    }
}
