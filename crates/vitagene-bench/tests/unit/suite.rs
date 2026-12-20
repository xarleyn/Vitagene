use super::*;

#[test]
fn invalid_child_reports_are_aggregated_only_for_matching_exit_codes() {
    assert!(child_status_matches(Some(0), "ok"));
    assert!(child_status_matches(Some(1), "invalid"));
    assert!(!child_status_matches(Some(0), "invalid"));
    assert!(!child_status_matches(Some(1), "ok"));
    assert!(!child_status_matches(Some(2), "invalid"));
    assert!(!child_status_matches(None, "invalid"));
    assert!(!child_status_matches(Some(0), "unknown"));
}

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
