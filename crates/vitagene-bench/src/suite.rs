//! Multi-process baseline suite driver.
//!
//! Each raw run is a fresh child process of `vitagene-bench run` so allocator
//! state, caches and peak RSS are per-run. The driver aggregates raw reports
//! into one `*aggregate.json` per (benchmark, seed, workers) point.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::DEFAULT_CHUNK_SIZE;
use crate::config::{BenchmarkKind, DEFAULT_REPEATS, DEFAULT_SEED};
use crate::env::{ENV_JSON_ENV_VAR, probe_environment};
use crate::report::BenchReport;
use crate::runner::{CI_NOTE, aggregate_statistics, write_report_file};

/// Options for the suite driver.
#[derive(Debug, Clone)]
pub struct SuiteOptions {
    pub kinds: Vec<BenchmarkKind>,
    pub seeds: Vec<u64>,
    pub repeats: u32,
    pub out_dir: PathBuf,
    pub notes: String,
    pub ticks_override: Option<u64>,
    pub warmup_ticks_override: Option<u64>,
    pub workers: u32,
}

impl Default for SuiteOptions {
    fn default() -> Self {
        Self {
            kinds: BenchmarkKind::ALL.to_vec(),
            seeds: vec![DEFAULT_SEED],
            repeats: DEFAULT_REPEATS,
            out_dir: PathBuf::from("benchmarks/baseline"),
            notes: String::new(),
            ticks_override: None,
            warmup_ticks_override: None,
            workers: 1,
        }
    }
}

/// Summary of one aggregated point.
#[derive(Debug, Clone)]
pub struct SuitePointSummary {
    pub benchmark_id: String,
    pub seed: u64,
    pub repeats: u32,
    pub workers: u32,
    pub aggregate_path: PathBuf,
    pub aggregate_ticks_per_sec_median: Option<f64>,
    pub status: String,
    pub state_hash: String,
}

/// Runs the suite, spawning one child process per raw repeat.
pub fn run_suite(options: &SuiteOptions) -> Result<Vec<SuitePointSummary>, String> {
    if options.repeats == 0 {
        return Err("--repeats must be positive".to_owned());
    }
    if options.kinds.is_empty() {
        return Err("no benchmark profiles selected".to_owned());
    }
    if options.seeds.is_empty() {
        return Err("no seeds selected".to_owned());
    }
    if options.workers == 0 {
        return Err("--workers must be positive".to_owned());
    }
    let workers = options.workers;
    std::fs::create_dir_all(&options.out_dir)
        .map_err(|error| format!("failed to create `{}`: {error}", options.out_dir.display()))?;
    let exe = std::env::current_exe()
        .map_err(|error| format!("failed to resolve current executable: {error}"))?;
    let environment = probe_environment(&options.notes);
    let environment_json = serde_json::to_string(&environment)
        .map_err(|error| format!("failed to serialize environment: {error}"))?;

    let mut summaries = Vec::new();
    for kind in &options.kinds {
        for seed in &options.seeds {
            let mut reports = Vec::new();
            let mut report_files = Vec::new();
            for repeat in 1..=options.repeats {
                let raw_name = format!("{}-seed{seed}-w{workers}-r{repeat}.json", kind.id());
                let raw_path = options.out_dir.join(&raw_name);
                let mut command = Command::new(&exe);
                command
                    .arg("run")
                    .arg("--benchmark-id")
                    .arg(kind.id())
                    .arg("--seed")
                    .arg(seed.to_string())
                    .arg("--repeat-index")
                    .arg(repeat.to_string())
                    .arg("--workers")
                    .arg(workers.to_string())
                    .arg("--out")
                    .arg(&raw_path);
                if let Some(ticks) = options.ticks_override {
                    command.arg("--ticks").arg(ticks.to_string());
                }
                if let Some(warmup) = options.warmup_ticks_override {
                    command.arg("--warmup-ticks").arg(warmup.to_string());
                }
                if !options.notes.is_empty() {
                    command.arg("--notes").arg(&options.notes);
                }
                command.env(ENV_JSON_ENV_VAR, &environment_json);
                let output = command
                    .output()
                    .map_err(|error| format!("failed to launch child run `{raw_name}`: {error}"))?;
                if !output.status.success() {
                    return Err(format!(
                        "child run `{raw_name}` failed (status {}): {}",
                        output.status,
                        String::from_utf8_lossy(&output.stderr).trim()
                    ));
                }
                let report_text = std::fs::read_to_string(&raw_path)
                    .map_err(|error| format!("failed to read `{}`: {error}", raw_path.display()))?;
                let report: BenchReport = serde_json::from_str(&report_text).map_err(|error| {
                    format!("failed to parse `{}`: {error}", raw_path.display())
                })?;
                if report.benchmark_id != kind.id()
                    || report.config.seed != *seed
                    || report.config.workers != workers
                {
                    return Err(format!(
                        "child report `{raw_name}` metadata mismatch: benchmark={} seed={} workers={}",
                        report.benchmark_id, report.config.seed, report.config.workers
                    ));
                }
                eprintln!(
                    "vitagene-bench: {} seed={seed} repeat={repeat}: {:.2} ticks/s status={} state_hash={}",
                    kind.id(),
                    report.metrics.throughput.ticks_per_sec,
                    report.status,
                    &report.checks.state_hash[..report.checks.state_hash.len().min(12)]
                );
                reports.push(report);
                report_files.push(Some(raw_name));
            }

            let refs: Vec<&BenchReport> = reports.iter().collect();
            let statistics = aggregate_statistics(&refs, &report_files)?;

            // Pick the representative run closest to the median throughput.
            let median_tps = statistics.aggregate_ticks_per_sec_median.unwrap_or(0.0);
            let representative_index = reports
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| {
                    let da = (a.metrics.throughput.ticks_per_sec - median_tps).abs();
                    let db = (b.metrics.throughput.ticks_per_sec - median_tps).abs();
                    da.total_cmp(&db)
                })
                .map(|(index, _)| index)
                .unwrap_or(0);
            let mut aggregate = reports[representative_index].clone();

            let mut deterministic_mismatch: Option<String> = None;
            let first_det = reports[0].deterministic_json().map_err(|error| {
                format!("failed to serialize deterministic projection: {error}")
            })?;
            for report in reports.iter().skip(1) {
                let det = report.deterministic_json().map_err(|error| {
                    format!("failed to serialize deterministic projection: {error}")
                })?;
                if det != first_det {
                    deterministic_mismatch = Some(format!(
                        "deterministic projection differs between repeats (first vs repeat {})",
                        report.config.repeat_index
                    ));
                    break;
                }
            }
            let invalid_raw = reports
                .iter()
                .find(|report| !report.checks.audit_balanced || report.status != "ok");
            if invalid_raw.is_some() || deterministic_mismatch.is_some() {
                aggregate.status = "invalid".to_owned();
                aggregate.invalid_reason = deterministic_mismatch.or_else(|| {
                    invalid_raw.and_then(|report| {
                        report.invalid_reason.clone().or_else(|| {
                            Some(format!(
                                "repeat {} failed audit/status",
                                report.config.repeat_index
                            ))
                        })
                    })
                });
            } else {
                aggregate.status = "ok".to_owned();
                aggregate.invalid_reason = None;
            }
            aggregate.run_id = format!(
                "{}-{}-w{workers}-agg",
                crate::report::utc_timestamp_compact(),
                kind.id()
            );
            aggregate.statistics = statistics;
            aggregate.artifacts.criterion_dir = None;
            aggregate.artifacts.checkpoint_dir = None;
            aggregate.artifacts.stdout_log = None;
            aggregate.artifacts.tracy_trace = None;
            aggregate.artifacts.notes.push(format!(
                "aggregate: metrics/checks are from median-ticks_per_sec run repeat={} (config repeat_index); raw per-run reports are listed in statistics.raw_runs",
                aggregate.config.repeat_index
            ));
            aggregate.artifacts.notes.push(CI_NOTE.to_owned());
            aggregate.artifacts.notes.push(format!(
                "suite: benchmark={} seed={seed} repeats={} workers={workers} chunk_size={DEFAULT_CHUNK_SIZE}; each raw repeat ran in a separate child process",
                kind.id(),
                options.repeats
            ));
            if let Some(t) = options.ticks_override {
                aggregate
                    .artifacts
                    .notes
                    .push(format!("ticks_override={t}"));
            }
            if let Some(w) = options.warmup_ticks_override {
                aggregate
                    .artifacts
                    .notes
                    .push(format!("warmup_ticks_override={w}"));
            }

            let aggregate_path = options.out_dir.join(format!(
                "{}-seed{seed}-w{workers}-aggregate.json",
                kind.id()
            ));
            write_report_file(&aggregate, &aggregate_path)?;
            summaries.push(SuitePointSummary {
                benchmark_id: kind.id().to_owned(),
                seed: *seed,
                repeats: options.repeats,
                workers,
                aggregate_path,
                aggregate_ticks_per_sec_median: aggregate.statistics.aggregate_ticks_per_sec_median,
                status: aggregate.status.clone(),
                state_hash: aggregate.checks.state_hash.clone(),
            });
        }
    }
    Ok(summaries)
}

/// Default output directory tag used by the CLI when `--out-dir` is omitted.
pub fn default_output_dir() -> PathBuf {
    Path::new("benchmarks").join("baseline-unknown")
}

/// Convenience helper: reads a report JSON file.
pub fn load_report(path: &Path) -> Result<BenchReport, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("failed to read `{}`: {error}", path.display()))?;
    serde_json::from_str(&text)
        .map_err(|error| format!("failed to parse `{}`: {error}", path.display()))
}

/// Validates that a report has the expected schema tag/version.
pub fn validate_schema(report: &BenchReport) -> Result<(), String> {
    if report.schema != crate::report::SCHEMA_NAME {
        return Err(format!(
            "unexpected schema `{}` (expected `{}`)",
            report.schema,
            crate::report::SCHEMA_NAME
        ));
    }
    if report.schema_version != crate::report::SCHEMA_VERSION {
        return Err(format!(
            "unexpected schema_version {} (expected {})",
            report.schema_version,
            crate::report::SCHEMA_VERSION
        ));
    }
    Ok(())
}

/// Runs a pre-built command line helper for tests (child process invocation
/// is covered by the CLI tests).
pub fn driver_command_hint(
    exe: &Path,
    kind: BenchmarkKind,
    seed: u64,
    repeat: u32,
    out: &Path,
) -> String {
    format!(
        "{} run --benchmark-id {} --seed {seed} --repeat-index {repeat} --out {}",
        exe.display(),
        kind.id(),
        out.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_suite_options_cover_builtin_profiles() {
        let options = SuiteOptions::default();
        assert_eq!(options.kinds, BenchmarkKind::ALL.to_vec());
        assert_eq!(options.seeds, vec![DEFAULT_SEED]);
        assert_eq!(options.repeats, DEFAULT_REPEATS);
        assert!(!default_output_dir().as_os_str().is_empty());
    }

    #[test]
    fn schema_validation_rejects_wrong_schema() {
        let mut options = crate::runner::RunOptions::for_kind(BenchmarkKind::P1k);
        options.ticks = 2;
        options.warmup_ticks = 0;
        let report = crate::runner::run_single(&options).unwrap();
        validate_schema(&report).unwrap();
        let mut bad = report;
        bad.schema = "other".to_owned();
        assert!(validate_schema(&bad).is_err());
    }

    #[test]
    fn driver_command_hint_contains_expected_flags() {
        let hint = driver_command_hint(
            Path::new("vitagene-bench"),
            BenchmarkKind::P10k,
            42,
            2,
            Path::new("out.json"),
        );
        assert!(hint.contains("--benchmark-id P10K"));
        assert!(hint.contains("--seed 42"));
        assert!(hint.contains("--repeat-index 2"));
    }
}
