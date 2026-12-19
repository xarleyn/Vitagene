use super::*;
use crate::hash_report::{HASH_CHECK_HONESTY_CAVEAT, compare_hash_check_sequences};
use vitagene_core::Tick;

fn context(checks: Vec<StateHashCheck>) -> ReplayReportContext {
    ReplayReportContext {
        start_tick: Tick(0),
        end_tick: Tick(20),
        replayed_ticks: 20,
        applied_input_count: 0,
        start_cursor: 0,
        final_cursor: 0,
        journal_total_records: 0,
        next_seq: 1,
        ignored_prefix_check_count: 0,
        final_state_hash: [7; 32],
        actual_checks: checks,
        compatibility: None,
    }
}

#[test]
fn replay_report_serializes_deterministically_and_reuses_honesty() {
    let expected = vec![
        StateHashCheck::new(Tick(10), [1; 32]),
        StateHashCheck::new(Tick(20), [2; 32]),
    ];
    let actual = vec![
        StateHashCheck::new(Tick(10), [1; 32]),
        StateHashCheck::new(Tick(20), [9; 32]),
    ];
    let comparison = compare_hash_check_sequences(&expected, &actual).unwrap();
    let report = ReplayReport::from_comparison(comparison, context(actual));
    assert_eq!(report.schema, REPLAY_REPORT_SCHEMA);
    assert_eq!(report.schema_version, REPLAY_REPORT_SCHEMA_VERSION);
    assert_eq!(report.status, "incompatible");
    assert!(!report.compatible);
    assert_eq!(report.honesty_caveat, HASH_CHECK_HONESTY_CAVEAT);
    let mismatch = report.first_mismatching_check.as_ref().unwrap();
    assert_eq!(mismatch.tick, 20);
    assert_eq!(mismatch.interval_start_tick, Some(10));
    assert_eq!(mismatch.interval_end_tick, 20);
    let json = report.to_json_pretty().unwrap();
    assert!(json.ends_with('\n'));
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["schema"], "vitagene.replay-report");
    assert_eq!(value["first_mismatching_check"]["tick"], 20);
    assert!(
        value["honesty_caveat"]
            .as_str()
            .unwrap()
            .contains("NOT necessarily the first divergent tick")
    );
    assert_eq!(report.to_json_pretty().unwrap(), json);
}

#[test]
fn failure_report_never_claims_a_first_mismatch() {
    let report = ReplayReport::failure("error", "invalid_payload", "bad bytes", None);
    assert_eq!(report.status, "error");
    assert!(!report.compatible);
    assert!(report.first_mismatching_check.is_none());
    assert!(report.positional_first_divergence.is_none());
    assert_eq!(report.error.as_ref().unwrap().code, "invalid_payload");
    assert_eq!(report.honesty_caveat, HASH_CHECK_HONESTY_CAVEAT);
    let text = report.to_string();
    assert!(text.contains("first_mismatching_check: none"));
}
