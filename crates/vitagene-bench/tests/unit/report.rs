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
