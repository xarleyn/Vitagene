//! Integration test for the deterministic ISA v1 conformance harness.
//!
//! Asserts that every normative fixture passes (0 failures). Documented
//! specification gaps are printed with their open questions so they are
//! visible in test output and never hidden as passes.

use vitagene_genevm::{ConformanceStatus, run_conformance};

#[test]
fn isa_v1_conformance_report_has_no_failures() {
    let report = run_conformance();
    println!("{}", report.summary_line());
    for row in report.spec_gap_rows() {
        if let ConformanceStatus::SpecGap { question } = &row.status {
            println!("SPEC_GAP [{}] {} — {}", row.id, row.description, question);
        }
    }
    for row in report.failed_rows() {
        if let ConformanceStatus::Fail { expected, actual } = &row.status {
            println!("FAIL [{}] {}", row.id, row.description);
            println!("  expected: {expected}");
            println!("  actual:   {actual}");
        }
    }

    assert_eq!(
        report.summary.failed,
        0,
        "conformance failures: {:?}",
        report
            .failed_rows()
            .map(|row| (row.id, &row.status))
            .collect::<Vec<_>>()
    );
    assert!(
        report.summary.total >= 20,
        "expected at least 20 conformance cases, got {}",
        report.summary.total
    );

    // The only spec gap is the documented docs/13 §13.6 vs vm.rs discrepancy
    // (EXPRESS on already-active / SILENCE on already-silenced).
    assert_eq!(
        report.summary.spec_gaps, 1,
        "expected exactly one documented specification gap"
    );
    let gap = report
        .spec_gap_rows()
        .next()
        .expect("documented spec gap row");
    assert_eq!(gap.id, "express_silence_idempotent_policy");
    assert_eq!(
        report.summary.passed + report.summary.failed + report.summary.spec_gaps,
        report.summary.total
    );
}
