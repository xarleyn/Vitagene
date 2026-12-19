
use super::*;
use vitagene_core::Tick;

fn check(tick: u64, byte: u8) -> StateHashCheck {
    StateHashCheck::new(Tick(tick), [byte; 32])
}

fn file(interval: u64, checks: &[StateHashCheck]) -> HashCheckFile {
    HashCheckFile::new(interval, checks)
}

#[test]
fn hash_check_file_roundtrips_and_validates() {
    let checks = vec![check(10, 1), check(20, 2)];
    let document = file(10, &checks);
    let json = document.to_json_pretty().unwrap();
    assert!(json.ends_with('\n'));
    assert!(json.contains("\"schema\": \"vitagene.hash-checks\""));
    assert!(json.contains("\"interval_ticks\": 10"));
    let parsed = HashCheckFile::from_json(&json).unwrap();
    assert_eq!(parsed, document);
    let parsed_checks = parsed.to_checks().unwrap();
    assert_eq!(parsed_checks, checks);

    let bad_schema = json.replace("vitagene.hash-checks", "other");
    assert!(matches!(
        HashCheckFile::from_json(&bad_schema),
        Err(ReplayError::InvalidHashCheckFile { .. })
    ));
    let bad_version = json.replace("\"schema_version\": 1", "\"schema_version\": 2");
    assert!(matches!(
        HashCheckFile::from_json(&bad_version),
        Err(ReplayError::InvalidHashCheckFile { .. })
    ));
    let bad_hash = json.replace(
        "0101010101010101010101010101010101010101010101010101010101010101",
        "zz",
    );
    assert!(matches!(
        HashCheckFile::from_json(&bad_hash),
        Err(ReplayError::InvalidHashCheckFile { .. })
    ));
    let unordered = file(10, &[check(20, 2), check(20, 3)]);
    assert!(matches!(
        unordered.validate(),
        Err(ReplayError::InvalidHashCheckFile { .. })
    ));
}

#[test]
fn identical_sequences_are_compatible_with_no_mismatch() {
    let checks = vec![check(10, 1), check(20, 2), check(30, 3)];
    let report = compare_hash_check_sequences(&checks, &checks).unwrap();
    assert_eq!(report.schema, HASH_CHECK_COMPARISON_SCHEMA);
    assert_eq!(report.schema_version, 1);
    assert_eq!(report.status, "compatible");
    assert!(report.compatible);
    assert_eq!(report.compared_check_count, 3);
    assert_eq!(report.matching_check_count, 3);
    assert_eq!(report.hash_mismatch_count, 0);
    assert_eq!(report.missing_in_actual_count, 0);
    assert_eq!(report.extra_in_actual_count, 0);
    assert!(report.first_mismatching_check.is_none());
    assert!(report.positional_first_divergence.is_none());
    assert_eq!(report.reasons.len(), 1);
    assert_eq!(report.reasons[0].code, "all_checks_match");
    assert_eq!(report.honesty_caveat, HASH_CHECK_HONESTY_CAVEAT);
    let json = report.to_json_pretty().unwrap();
    assert!(json.ends_with('\n'));
    assert!(json.contains("\"status\": \"compatible\""));
    assert!(json.contains("\"compatible\": true"));
    assert!(json.contains("NOT necessarily the first divergent tick"));
    let text = report.to_text();
    assert!(text.contains("hash-check comparison: status=compatible compatible=true"));
    assert!(text.contains("first_mismatching_check: none"));
    assert!(text.contains("caveat:"));
    assert!(text.contains("NOT necessarily the first divergent tick"));
}

#[test]
fn hash_mismatch_reports_prior_match_and_interval() {
    let expected = vec![check(1000, 1), check(2000, 2), check(3000, 3)];
    let actual = vec![check(1000, 1), check(2000, 9), check(3000, 3)];
    let report = compare_hash_check_sequences(&expected, &actual).unwrap();
    assert!(!report.compatible);
    assert_eq!(report.status, "incompatible");
    assert_eq!(report.compared_check_count, 3);
    assert_eq!(report.matching_check_count, 2);
    assert_eq!(report.hash_mismatch_count, 1);
    let mismatch = report.first_mismatching_check.as_ref().unwrap();
    assert_eq!(mismatch.kind, "hash_mismatch");
    assert_eq!(mismatch.tick, 2000);
    assert_eq!(mismatch.prior_matching_check_tick, Some(1000));
    assert_eq!(mismatch.interval_start_tick, Some(1000));
    assert_eq!(mismatch.interval_end_tick, 2000);
    assert_eq!(mismatch.expected_hash, Some(hash_hex(&[2u8; 32])));
    assert_eq!(mismatch.actual_hash, Some(hash_hex(&[9u8; 32])));
    assert_eq!(
        report.reasons.iter().map(|r| r.code).collect::<Vec<_>>(),
        vec!["hash_mismatch"]
    );
    let positional = report.positional_first_divergence.as_ref().unwrap();
    assert_eq!(positional.tick, 2000);
    let text = report.to_text();
    assert!(
            text.contains(
                "first_mismatching_check: kind=hash_mismatch tick=2000 prior_matching_check_tick=1000 interval=[1000, 2000]"
            ),
            "{text}"
        );
    assert!(text.contains("reason: hash_mismatch"));
    assert!(text.contains("NOT necessarily the first divergent tick"));
    let json = report.to_json_pretty().unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["first_mismatching_check"]["tick"], 2000);
    assert_eq!(
        value["first_mismatching_check"]["prior_matching_check_tick"],
        1000
    );
    assert_eq!(
        value["first_mismatching_check"]["interval_start_tick"],
        1000
    );
    assert_eq!(value["first_mismatching_check"]["interval_end_tick"], 2000);
}

#[test]
fn mismatch_before_any_matching_check_has_no_prior_match() {
    let expected = vec![check(10, 1)];
    let actual = vec![check(10, 2)];
    let report = compare_hash_check_sequences(&expected, &actual).unwrap();
    let mismatch = report.first_mismatching_check.as_ref().unwrap();
    assert_eq!(mismatch.tick, 10);
    assert_eq!(mismatch.prior_matching_check_tick, None);
    assert_eq!(mismatch.interval_start_tick, None);
    assert_eq!(mismatch.interval_end_tick, 10);
    assert_eq!(report.compared_check_count, 1);
    assert_eq!(report.matching_check_count, 0);
    assert!(report.to_text().contains("interval=[none, 10]"));

    let both_empty = compare_hash_check_sequences(&[], &[]).unwrap();
    assert!(!both_empty.compatible);
    assert_eq!(both_empty.status, "incompatible");
    assert_eq!(both_empty.reasons[0].code, "no_checks_compared");
    assert!(both_empty.first_mismatching_check.is_none());
}

#[test]
fn missing_and_extra_checks_are_reported_explicitly() {
    let expected = vec![check(10, 1), check(20, 2), check(30, 3)];
    let actual = vec![check(10, 1), check(30, 3), check(40, 4)];
    let report = compare_hash_check_sequences(&expected, &actual).unwrap();
    assert!(!report.compatible);
    assert_eq!(report.compared_check_count, 2);
    assert_eq!(report.matching_check_count, 2);
    assert_eq!(report.hash_mismatch_count, 0);
    assert_eq!(report.missing_in_actual_count, 1);
    assert_eq!(report.extra_in_actual_count, 1);
    assert_eq!(report.missing_in_actual[0].tick, 20);
    assert_eq!(report.extra_in_actual[0].tick, 40);
    let mismatch = report.first_mismatching_check.as_ref().unwrap();
    assert_eq!(mismatch.kind, "missing_in_actual");
    assert_eq!(mismatch.tick, 20);
    assert_eq!(mismatch.prior_matching_check_tick, Some(10));
    assert_eq!(mismatch.interval_start_tick, Some(10));
    assert_eq!(mismatch.interval_end_tick, 20);
    assert_eq!(mismatch.expected_hash, Some(hash_hex(&[2u8; 32])));
    assert_eq!(mismatch.actual_hash, None);
    let codes = report
        .reasons
        .iter()
        .map(|reason| reason.code)
        .collect::<Vec<_>>();
    assert_eq!(
        codes,
        vec!["missing_checks_in_actual", "extra_checks_in_actual"]
    );
    let text = report.to_text();
    assert!(text.contains("missing_in_actual: tick=20:"));
    assert!(text.contains("extra_in_actual: tick=40:"));
}

#[test]
fn hash_check_files_compare_intervals_and_reject_bad_sequences() {
    let checks = vec![check(10, 1), check(20, 2)];
    let expected = file(10, &checks);
    let actual = file(10, &checks);
    let report = compare_hash_check_files(&expected, &actual).unwrap();
    assert!(report.compatible);
    assert_eq!(report.expected_interval_ticks, Some(10));
    assert_eq!(report.actual_interval_ticks, Some(10));

    let other_interval = file(20, &checks);
    let report = compare_hash_check_files(&expected, &other_interval).unwrap();
    assert!(!report.compatible);
    assert_eq!(report.status, "incompatible");
    assert!(report.first_mismatching_check.is_none());
    assert_eq!(report.reasons[0].code, "hash_check_interval_mismatch");
    assert!(!report.reasons.iter().any(|r| r.code == "all_checks_match"));
    assert!(report.to_text().contains("hash_check_interval_mismatch"));

    let unordered = [check(20, 2), check(10, 1)];
    assert!(matches!(
        compare_hash_check_sequences(&unordered, &checks),
        Err(ReplayError::InvalidHashCheckSequence {
            side: "expected",
            ..
        })
    ));
    assert_eq!(
        parse_hash_hex(&hash_hex(&[0xabu8; 32])).unwrap(),
        [0xab; 32]
    );
    assert!(parse_hash_hex("abc").is_err());
    assert!(parse_hash_hex(&"g".repeat(64)).is_err());
}
