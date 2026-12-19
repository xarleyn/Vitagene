//! `vitagene.bench-report` v1 schema types, serialization and deterministic
//! projection.
//!
//! Field order matches `docs/research/benchmark-plan-10k-100k-1m.md` §7.2.
//! Struct fields use `BTreeMap` instead of `HashMap` so serialization order is
//! always canonical.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const SCHEMA_NAME: &str = "vitagene.bench-report";
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Environment {
    pub cpu: String,
    pub cores_physical: Option<u32>,
    pub cores_logical: Option<u32>,
    pub ram_bytes: Option<u64>,
    pub gpu: Option<String>,
    pub gpu_driver: Option<String>,
    pub os: String,
    pub power_plan: Option<String>,
    pub rustc: String,
    pub cargo_profile: String,
    pub wgpu_version: Option<String>,
    pub wgpu_backend: Option<String>,
    pub background_load_notes: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineInfo {
    pub engine_build: String,
    pub isa_version: u16,
    pub ruleset_hash: Option<String>,
    pub state_hash_algorithm: String,
    pub cargo_lock_blake3: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldInfo {
    pub width_cells: u32,
    pub height_cells: u32,
    pub cell_size_q16: i32,
    pub field_mode: String,
    pub chunk_size: u32,
    pub max_cells: u32,
    pub density_cells_per_field_cell: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenomeInfo {
    pub path: String,
    pub instructions: u32,
    pub canonical_blake3: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReportConfig {
    pub scale: u32,
    pub profile: String,
    pub scenario: String,
    pub seed: u64,
    pub ticks: u64,
    pub warmup_ticks: u64,
    pub measured_ticks: u64,
    pub repeat_index: u32,
    pub workers: u32,
    pub chunk_size: u32,
    pub parallel_backend: bool,
    pub world: WorldInfo,
    pub genome: GenomeInfo,
    pub mutation_enabled: bool,
    pub mutation_rate_ppm: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeterminismChecks {
    pub workers_hashes: BTreeMap<String, String>,
    pub dto_byte_equal: Option<bool>,
    pub checkpoint_byte_equal: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Checks {
    pub state_hash: String,
    pub golden_match: Option<bool>,
    pub audit_balanced: bool,
    pub live_cells_start: u32,
    pub live_cells_end: u32,
    pub live_cells_mean: f64,
    pub births: u64,
    pub deaths: u64,
    pub mutations: u64,
    pub vm_instructions: u64,
    pub determinism: DeterminismChecks,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Throughput {
    pub ticks_per_sec: f64,
    pub ns_per_tick: f64,
    pub instructions_per_sec: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TickLatency {
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhaseLatency {
    pub p50: Option<f64>,
    pub p95: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhasesMs {
    pub environment: PhaseLatency,
    pub perception: PhaseLatency,
    pub genevm: PhaseLatency,
    pub actions: PhaseLatency,
    pub metabolism: PhaseLatency,
    pub physics: PhaseLatency,
    pub evolution: PhaseLatency,
    pub analytics: PhaseLatency,
    pub hash: PhaseLatency,
    pub capture: PhaseLatency,
}

impl PhasesMs {
    /// All per-phase timings unavailable (scheduler exposes no timers).
    pub fn unavailable() -> Self {
        let empty = || PhaseLatency {
            p50: None,
            p95: None,
        };
        Self {
            environment: empty(),
            perception: empty(),
            genevm: empty(),
            actions: empty(),
            metabolism: empty(),
            physics: empty(),
            evolution: empty(),
            analytics: empty(),
            hash: empty(),
            capture: empty(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryMetrics {
    pub rss_steady_bytes: Option<u64>,
    pub rss_peak_bytes: Option<u64>,
    pub bytes_per_cell_peak: Option<f64>,
    pub allocations_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StateMetrics {
    pub raw_snapshot_bytes: Option<u64>,
    pub stored_bytes: Option<u64>,
    pub sections: BTreeMap<String, u64>,
    pub bytes_per_cell_state: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HashMetrics {
    pub calls: u32,
    pub total_ms: Option<f64>,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub per_tick_overhead_ms: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Metrics {
    pub throughput: Throughput,
    pub tick_latency_ms: TickLatency,
    pub phases_ms: PhasesMs,
    pub memory: MemoryMetrics,
    pub state: StateMetrics,
    pub hash: HashMetrics,
    pub persistence: Option<PersistenceSection>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Percentiles {
    pub p50: Option<f64>,
    pub p95: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapturePauseMs {
    pub p50: Option<f64>,
    pub p95: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveBreakdownMs {
    pub encode: Option<f64>,
    pub compress: Option<f64>,
    pub cas_fsync: Option<f64>,
    pub catalog: Option<f64>,
    pub verify: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersistenceSection {
    pub capture_pause_ms: CapturePauseMs,
    pub save_wall_ms: Percentiles,
    pub save_breakdown_ms: SaveBreakdownMs,
    pub load_restore_ms: Percentiles,
    pub verify_ms: Option<f64>,
    pub gc_ms: Option<f64>,
    pub gc_throughput_mb_s: Option<f64>,
    pub logical_bytes: Option<u64>,
    pub unique_raw_bytes: Option<u64>,
    pub stored_bytes: Option<u64>,
    pub physical_bytes: Option<u64>,
    pub object_count: Option<u64>,
    pub dedup_ratio: Option<f64>,
    pub churn_profile: Option<String>,
    pub checkpoint_interval_ticks: Option<u64>,
    pub queue_max_depth: Option<u32>,
    pub backpressure_events: Option<u64>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameMs {
    pub p50: Option<f64>,
    pub p95: Option<f64>,
    pub p99: Option<f64>,
    pub max: Option<f64>,
    pub avg: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderSection {
    pub backend: Option<String>,
    pub adapter: Option<String>,
    pub resolution: Option<String>,
    pub pixel_format: Option<String>,
    pub frames: Option<u64>,
    pub warmup_frames: Option<u64>,
    pub frame_ms: FrameMs,
    pub fps: Option<f64>,
    pub readback_payload_mb_s: Option<f64>,
    pub readback_ms: Option<FrameMs>,
    pub upload_paint_ms: Option<f64>,
    pub sim_frame_ms: Option<f64>,
    pub view_frame_ms: Option<f64>,
    pub dropped_frames: Option<u64>,
    pub sim_state_hash_unchanged: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawRun {
    pub run_index: u32,
    pub report_file: Option<String>,
    pub wall_secs: f64,
    pub ticks_per_sec: f64,
    pub ns_per_tick: f64,
    pub tick_p50_ms: f64,
    pub tick_p95_ms: f64,
    pub tick_p99_ms: f64,
    pub tick_max_ms: f64,
    pub live_cells_start: u32,
    pub live_cells_end: u32,
    pub live_cells_mean: f64,
    pub births: u64,
    pub deaths: u64,
    pub mutations: u64,
    pub vm_instructions: u64,
    pub balanced: bool,
    pub state_hash: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunStatistics {
    pub repeat_count: u32,
    pub aggregate_ticks_per_sec_median: Option<f64>,
    pub ci95_low: Option<f64>,
    pub ci95_high: Option<f64>,
    pub cv_percent: Option<f64>,
    pub raw_runs: Vec<RawRun>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Artifacts {
    pub stdout_log: Option<String>,
    pub criterion_dir: Option<String>,
    pub tracy_trace: Option<String>,
    pub checkpoint_dir: Option<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchReport {
    pub schema: String,
    pub schema_version: u32,
    pub run_id: String,
    pub benchmark_id: String,
    pub status: String,
    pub invalid_reason: Option<String>,
    pub environment: Environment,
    pub engine: EngineInfo,
    pub config: ReportConfig,
    pub checks: Checks,
    pub metrics: Metrics,
    pub render: Option<RenderSection>,
    pub statistics: RunStatistics,
    pub artifacts: Artifacts,
}

/// Deterministic projection of the report: excludes `run_id`, environment
/// probing, wall-time metrics, statistics timings and artifact notes.
#[derive(Debug, Serialize)]
struct DeterministicView<'a> {
    schema: &'a str,
    schema_version: u32,
    benchmark_id: &'a str,
    status: &'a str,
    invalid_reason: Option<&'a str>,
    engine: &'a EngineInfo,
    config: &'a ReportConfig,
    checks: &'a Checks,
}

impl BenchReport {
    /// Serializes the full report as pretty JSON with a trailing newline.
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        Ok(text)
    }

    /// Serializes the deterministic projection (schema, status, engine,
    /// config, checks) as pretty JSON with a trailing newline.
    ///
    /// `config.repeat_index` is normalized to `0` because the repeat ordinal is
    /// run metadata, not deterministic simulation state; all other config
    /// fields and checks must match byte-for-byte across repeats.
    pub fn deterministic_json(&self) -> Result<String, serde_json::Error> {
        let mut config = self.config.clone();
        config.repeat_index = 0;
        let view = DeterministicView {
            schema: &self.schema,
            schema_version: self.schema_version,
            benchmark_id: &self.benchmark_id,
            status: &self.status,
            invalid_reason: self.invalid_reason.as_deref(),
            engine: &self.engine,
            config: &config,
            checks: &self.checks,
        };
        let mut text = serde_json::to_string_pretty(&view)?;
        text.push('\n');
        Ok(text)
    }
}

/// Formats the current UTC instant as `YYYY-MM-DDTHH-MM-SSZ`.
pub fn utc_timestamp_compact() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_utc_compact(seconds)
}

/// Formats Unix seconds as `YYYY-MM-DDTHH-MM-SSZ` (civil date conversion,
/// no external time crate).
pub fn format_utc_compact(unix_seconds: u64) -> String {
    let days = (unix_seconds / 86_400) as i64;
    let secs_of_day = unix_seconds % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    let mut out = String::new();
    let _ = write!(
        out,
        "{year:04}-{month:02}-{day:02}T{hour:02}-{minute:02}-{second:02}Z"
    );
    out
}

/// Howard Hinnant's `civil_from_days` (days since 1970-01-01).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

/// Builds the canonical `run_id`: `<utc-timestamp>-<benchmark_id>-w<workers>-r<repeat>`.
pub fn default_run_id(benchmark_id: &str, workers: u32, repeat_index: u32) -> String {
    format!(
        "{}-{benchmark_id}-w{workers}-r{repeat_index}",
        utc_timestamp_compact()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{BenchmarkKind, DEFAULT_SEED};
    use crate::env::{probe_engine, probe_environment};
    use crate::runner::{RunOptions, run_single};

    fn sample_report() -> BenchReport {
        let options = RunOptions {
            kind: BenchmarkKind::P1k,
            seed: DEFAULT_SEED,
            ticks: 4,
            warmup_ticks: 2,
            repeat_index: 1,
            workers: 1,
            notes: "unit test".to_owned(),
            environment_override: None,
            run_id: Some("fixed-run-id".to_owned()),
        };
        run_single(&options).expect("tiny benchmark run succeeds")
    }

    #[test]
    fn schema_fields_and_order_match_plan_v1() {
        let report = sample_report();
        assert_eq!(report.schema, SCHEMA_NAME);
        assert_eq!(report.schema_version, SCHEMA_VERSION);
        let json = report.to_json_pretty().unwrap();
        let keys = [
            "\"schema\"",
            "\"schema_version\"",
            "\"run_id\"",
            "\"benchmark_id\"",
            "\"status\"",
            "\"invalid_reason\"",
            "\"environment\"",
            "\"engine\"",
            "\"config\"",
            "\"checks\"",
            "\"metrics\"",
            "\"render\"",
            "\"statistics\"",
            "\"artifacts\"",
        ];
        let mut last = 0;
        for key in keys {
            let pos = json.find(key).unwrap_or_else(|| panic!("missing {key}"));
            assert!(pos >= last, "field {key} out of order");
            last = pos;
        }
        assert!(json.contains("\"throughput\""));
        assert!(json.contains("\"tick_latency_ms\""));
        assert!(json.contains("\"phases_ms\""));
        assert!(json.contains("\"memory\""));
        assert!(json.contains("\"state\""));
        assert!(json.contains("\"hash\""));
        assert!(json.contains("\"persistence\""));
        let parsed: BenchReport = serde_json::from_str(&json).unwrap();
        // serde_json without `float_roundtrip` may round timing floats by one
        // ULP on parse, so assert deterministic/identity fields instead of
        // exact timing-float equality.
        assert_eq!(parsed.schema, report.schema);
        assert_eq!(parsed.benchmark_id, report.benchmark_id);
        assert_eq!(parsed.status, report.status);
        assert_eq!(parsed.engine, report.engine);
        assert_eq!(parsed.checks, report.checks);
    }

    #[test]
    fn deterministic_projection_is_byte_identical_across_timing_changes() {
        let mut a = sample_report();
        let mut b = a.clone();
        b.run_id = "another-run-id".to_owned();
        b.config.repeat_index = 7;
        b.environment.cpu = "different-cpu".to_owned();
        b.metrics.throughput.ticks_per_sec += 123.0;
        b.metrics.tick_latency_ms.p50 += 1.0;
        b.statistics.aggregate_ticks_per_sec_median = Some(1.0);
        b.artifacts.notes.push("timing-only note".to_owned());
        assert_eq!(
            a.deterministic_json().unwrap(),
            b.deterministic_json().unwrap()
        );

        // Changing a deterministic field must change the projection.
        a.checks.state_hash = "00".repeat(32);
        assert_ne!(
            a.deterministic_json().unwrap(),
            b.deterministic_json().unwrap()
        );
    }

    #[test]
    fn two_identical_runs_produce_identical_deterministic_projection() {
        let first = sample_report();
        let second = sample_report();
        assert_eq!(
            first.deterministic_json().unwrap(),
            second.deterministic_json().unwrap()
        );
        assert_eq!(first.checks.state_hash, second.checks.state_hash);
        assert_eq!(first.checks.vm_instructions, second.checks.vm_instructions);
    }

    #[test]
    fn utc_format_matches_known_timestamps() {
        assert_eq!(format_utc_compact(0), "1970-01-01T00-00-00Z");
        assert_eq!(format_utc_compact(1_700_000_000), "2023-11-14T22-13-20Z");
        assert_eq!(format_utc_compact(1_798_761_600), "2027-01-01T00-00-00Z");
    }

    #[test]
    fn default_run_id_has_expected_suffix() {
        let run_id = default_run_id("P10K", 1, 3);
        assert!(run_id.ends_with("-P10K-w1-r3"), "run_id={run_id}");
    }

    #[test]
    fn environment_probe_struct_roundtrips() {
        let env = probe_environment("notes");
        let engine = probe_engine();
        let json = serde_json::to_string(&env).unwrap();
        let back: Environment = serde_json::from_str(&json).unwrap();
        assert_eq!(back, env);
        let engine_json = serde_json::to_string(&engine).unwrap();
        let engine_back: EngineInfo = serde_json::from_str(&engine_json).unwrap();
        assert_eq!(engine_back, engine);
    }
}
