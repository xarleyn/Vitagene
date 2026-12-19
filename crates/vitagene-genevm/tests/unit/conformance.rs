
use super::*;

fn synthetic_pass() -> ConformanceStatus {
    ConformanceStatus::Pass
}

fn synthetic_fail() -> ConformanceStatus {
    ConformanceStatus::fail("expected 1", "actual 2")
}

fn synthetic_gap() -> ConformanceStatus {
    ConformanceStatus::spec_gap("synthetic specification question")
}

#[test]
fn run_case_preserves_statuses_including_spec_gap() {
    let pass = run_case(&ConformanceCase::new("p", "synthetic pass", synthetic_pass));
    assert_eq!(pass.status, ConformanceStatus::Pass);
    assert!(pass.status.is_pass());
    assert_eq!(pass.status.label(), "PASS");

    let fail = run_case(&ConformanceCase::new("f", "synthetic fail", synthetic_fail));
    assert_eq!(
        fail.status,
        ConformanceStatus::Fail {
            expected: "expected 1".to_string(),
            actual: "actual 2".to_string(),
        }
    );
    assert!(!fail.status.is_pass());
    assert_eq!(fail.status.label(), "FAIL");

    let gap = run_case(&ConformanceCase::new("g", "synthetic gap", synthetic_gap));
    assert_eq!(
        gap.status,
        ConformanceStatus::SpecGap {
            question: "synthetic specification question".to_string(),
        }
    );
    assert!(!gap.status.is_pass());
    assert_eq!(gap.status.label(), "SPEC_GAP");
}

#[test]
fn run_conformance_is_deterministic_and_well_formed() {
    let first = run_conformance();
    let second = run_conformance();
    assert_eq!(first, second);
    assert!(first.is_ok());
    assert_eq!(first.summary.failed, 0);
    assert!(first.summary.total >= 20);
    assert_eq!(first.summary.total, conformance_cases().len());
    assert_eq!(first.summary.total, first.rows.len());
    assert_eq!(
        first.summary.passed + first.summary.failed + first.summary.spec_gaps,
        first.summary.total
    );
    assert_eq!(first.summary.spec_gaps, 1);
    assert_eq!(first.summary.passed, first.summary.total - 1);
    let gaps: Vec<&ConformanceRow> = first.spec_gap_rows().collect();
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0].id, "express_silence_idempotent_policy");
    assert!(first.failed_rows().next().is_none());

    let mut ids: Vec<&str> = first.rows.iter().map(|row| row.id).collect();
    assert!(ids.iter().all(|id| !id.is_empty()));
    assert!(first.rows.iter().all(|row| !row.description.is_empty()));
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), first.rows.len());
    assert!(first.summary_line().contains("conformance:"));
}
