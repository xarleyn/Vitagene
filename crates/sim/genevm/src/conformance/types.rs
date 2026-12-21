/// Outcome of one conformance case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConformanceStatus {
    /// Implementation matches the hard-coded normative expectation.
    Pass,
    /// Implementation diverges from the normative expectation.
    Fail {
        /// Expected behavior (with a short description).
        expected: String,
        /// Observed behavior (with a short description).
        actual: String,
    },
    /// Specification does not pin down the behavior; a decision is required.
    SpecGap {
        /// Concrete question to resolve before this case can assert a verdict.
        question: String,
    },
}

impl ConformanceStatus {
    /// Convenience constructor for [`ConformanceStatus::Fail`].
    pub fn fail(expected: impl Into<String>, actual: impl Into<String>) -> Self {
        Self::Fail {
            expected: expected.into(),
            actual: actual.into(),
        }
    }

    /// Convenience constructor for [`ConformanceStatus::SpecGap`].
    pub fn spec_gap(question: impl Into<String>) -> Self {
        Self::SpecGap {
            question: question.into(),
        }
    }

    /// True for [`ConformanceStatus::Pass`].
    pub const fn is_pass(&self) -> bool {
        matches!(self, Self::Pass)
    }

    /// Stable short status label (`PASS`, `FAIL`, `SPEC_GAP`).
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Fail { .. } => "FAIL",
            Self::SpecGap { .. } => "SPEC_GAP",
        }
    }
}

/// One executable conformance case definition.
#[derive(Clone, Copy)]
pub struct ConformanceCase {
    /// Stable unique case id.
    pub id: &'static str,
    /// Short description of the checked contract.
    pub description: &'static str,
    /// Deterministic fixture runner.
    pub runner: fn() -> ConformanceStatus,
}

impl ConformanceCase {
    /// Create a case definition.
    pub const fn new(
        id: &'static str,
        description: &'static str,
        runner: fn() -> ConformanceStatus,
    ) -> Self {
        Self {
            id,
            description,
            runner,
        }
    }
}

/// Result of running one case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConformanceRow {
    /// Stable unique case id.
    pub id: &'static str,
    /// Short description of the checked contract.
    pub description: &'static str,
    /// Case outcome.
    pub status: ConformanceStatus,
}

/// Aggregate counts for a conformance run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConformanceSummary {
    /// Total number of cases run.
    pub total: usize,
    /// Cases that passed.
    pub passed: usize,
    /// Cases that failed.
    pub failed: usize,
    /// Cases reported as specification gaps (not failures).
    pub spec_gaps: usize,
}

/// Complete deterministic conformance report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConformanceReport {
    /// One row per case in definition order.
    pub rows: Vec<ConformanceRow>,
    /// Aggregate counts.
    pub summary: ConformanceSummary,
}

impl ConformanceReport {
    /// True when no case failed (specification gaps do not fail the run).
    pub const fn is_ok(&self) -> bool {
        self.summary.failed == 0
    }

    /// Iterate over failed rows.
    pub fn failed_rows(&self) -> impl Iterator<Item = &ConformanceRow> {
        self.rows
            .iter()
            .filter(|row| matches!(row.status, ConformanceStatus::Fail { .. }))
    }

    /// Iterate over specification-gap rows.
    pub fn spec_gap_rows(&self) -> impl Iterator<Item = &ConformanceRow> {
        self.rows
            .iter()
            .filter(|row| matches!(row.status, ConformanceStatus::SpecGap { .. }))
    }

    /// One-line machine-friendly summary.
    pub fn summary_line(&self) -> String {
        format!(
            "conformance: {} total, {} pass, {} fail, {} spec_gap",
            self.summary.total, self.summary.passed, self.summary.failed, self.summary.spec_gaps
        )
    }
}
