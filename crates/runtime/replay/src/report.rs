//! Deterministic replay runner report reusing the hash-check comparison
//! schema, [`FirstMismatchingCheck`] and the honesty caveat.

use std::fmt;

use serde::Serialize;

use vitagene_core::Tick;

use crate::compat::{CompatibilityMismatch, CompatibilityReport, ReplayMode, StateHashCheck};
use crate::error::ReplayError;
use crate::hash_report::{
    FirstMismatchingCheck, HASH_CHECK_HONESTY_CAVEAT, HashCheckComparisonReport, HashCheckJson,
    HashCheckReason, PositionalFirstDivergence, hash_hex,
};

/// Schema identifier for replay runner/verifier reports.
pub const REPLAY_REPORT_SCHEMA: &str = "vitagene.replay-report";
/// Version of the replay runner report layout.
pub const REPLAY_REPORT_SCHEMA_VERSION: u32 = 1;

/// Serializable compatibility mismatch detail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompatibilityMismatchJson {
    /// Field name (`engine_build_id`, `ruleset_hash`, `isa_version`,
    /// `determinism_profile`).
    pub field: &'static str,
    /// Expected value rendered deterministically.
    pub expected: String,
    /// Actual value rendered deterministically.
    pub actual: String,
}

/// Serializable replay compatibility comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompatibilityReportJson {
    /// `exact_replay`, `snapshot_only` or `incompatible`.
    pub mode: &'static str,
    /// True unless mode is `incompatible`.
    pub compatible: bool,
    /// True only for `exact_replay`.
    pub can_exact_replay: bool,
    /// Mismatches in fixed field order.
    pub mismatches: Vec<CompatibilityMismatchJson>,
}

fn mode_name(mode: ReplayMode) -> &'static str {
    match mode {
        ReplayMode::ExactReplay => "exact_replay",
        ReplayMode::SnapshotOnly => "snapshot_only",
        ReplayMode::Incompatible => "incompatible",
    }
}

fn mismatch_json(mismatch: &CompatibilityMismatch) -> CompatibilityMismatchJson {
    match mismatch {
        CompatibilityMismatch::EngineBuildId { expected, actual } => CompatibilityMismatchJson {
            field: "engine_build_id",
            expected: expected.clone(),
            actual: actual.clone(),
        },
        CompatibilityMismatch::RulesetHash { expected, actual } => CompatibilityMismatchJson {
            field: "ruleset_hash",
            expected: hash_hex(expected),
            actual: hash_hex(actual),
        },
        CompatibilityMismatch::IsaVersion { expected, actual } => CompatibilityMismatchJson {
            field: "isa_version",
            expected: expected.to_string(),
            actual: actual.to_string(),
        },
        CompatibilityMismatch::DeterminismProfile { expected, actual } => {
            CompatibilityMismatchJson {
                field: "determinism_profile",
                expected: expected.as_str().to_owned(),
                actual: actual.as_str().to_owned(),
            }
        }
    }
}

impl CompatibilityReportJson {
    /// Converts a compatibility comparison into its deterministic JSON view.
    pub fn from_report(report: &CompatibilityReport) -> Self {
        Self {
            mode: mode_name(report.mode),
            compatible: report.is_compatible(),
            can_exact_replay: report.can_exact_replay(),
            mismatches: report.mismatches.iter().map(mismatch_json).collect(),
        }
    }
}

/// Typed error summary embedded in failed replay reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplayReportError {
    /// Stable machine-readable error code.
    pub code: &'static str,
    /// Human-readable detail.
    pub detail: String,
}

/// Metadata attached to a successful replay run report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayReportContext {
    /// Tick at which replay started (checkpoint tick or genesis 0).
    pub start_tick: Tick,
    /// Tick reached when replay stopped (end tick or first mismatch tick).
    pub end_tick: Tick,
    /// Number of base ticks actually stepped during replay.
    pub replayed_ticks: u64,
    /// Number of external journal records applied during this run.
    pub applied_input_count: u64,
    /// Cursor position in the external journal where this run started.
    pub start_cursor: u64,
    /// Cursor position in the external journal after this run.
    pub final_cursor: u64,
    /// Total number of records in the external journal.
    pub journal_total_records: u64,
    /// Next sequence number of the simulation journal after this run.
    pub next_seq: u64,
    /// Expected checks at ticks before the replay start that were omitted
    /// because they belong to the approved checkpoint prefix.
    pub ignored_prefix_check_count: usize,
    /// State hash at the end of the replayed prefix.
    pub final_state_hash: [u8; 32],
    /// Periodic checks actually collected during this run.
    pub actual_checks: Vec<StateHashCheck>,
    /// Compatibility comparison, when requested.
    pub compatibility: Option<CompatibilityReport>,
}

/// Deterministic replay runner/verifier report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplayReport {
    /// Fixed schema identifier ([`REPLAY_REPORT_SCHEMA`]).
    pub schema: &'static str,
    /// Report schema version.
    pub schema_version: u32,
    /// `compatible`, `incompatible` or `error`.
    pub status: &'static str,
    /// True only when verification succeeded with no mismatch or error.
    pub compatible: bool,
    /// Replay start tick.
    pub start_tick: u64,
    /// Replay stop/end tick.
    pub end_tick: u64,
    /// Number of ticks stepped during replay.
    pub replayed_ticks: u64,
    /// Number of external journal inputs applied during replay.
    pub applied_input_count: u64,
    /// External journal cursor where replay started.
    pub start_cursor: u64,
    /// External journal cursor where replay ended.
    pub final_cursor: u64,
    /// Total records in the external journal.
    pub journal_total_records: u64,
    /// Simulation journal next sequence number after replay.
    pub next_seq: u64,
    /// Expected hash checks before the checkpoint prefix that were omitted.
    pub ignored_prefix_check_count: usize,
    /// State hash at the replay stop/end tick.
    pub final_state_hash: Option<String>,
    /// Expected sampling interval, when known from a file.
    pub expected_interval_ticks: Option<u64>,
    /// Actual sampling interval used during replay.
    pub actual_interval_ticks: Option<u64>,
    /// Number of expected checks considered.
    pub expected_check_count: usize,
    /// Number of actual checks collected.
    pub actual_check_count: usize,
    /// Number of common ticks compared.
    pub compared_check_count: usize,
    /// Number of compared checks whose hashes matched.
    pub matching_check_count: usize,
    /// Number of common ticks with differing hashes.
    pub hash_mismatch_count: usize,
    /// Expected checks missing from actual.
    pub missing_in_actual_count: usize,
    /// Actual checks absent from expected.
    pub extra_in_actual_count: usize,
    /// Expected checks missing from actual.
    pub missing_in_actual: Vec<HashCheckJson>,
    /// Actual checks absent from expected.
    pub extra_in_actual: Vec<HashCheckJson>,
    /// First sampled mismatch aligned by tick, if any.
    pub first_mismatching_check: Option<FirstMismatchingCheck>,
    /// Positional divergence helper cross-reference.
    pub positional_first_divergence: Option<PositionalFirstDivergence>,
    /// Machine-readable reasons.
    pub reasons: Vec<HashCheckReason>,
    /// Compatibility metadata comparison, if performed.
    pub compatibility: Option<CompatibilityReportJson>,
    /// Typed failure summary for `error`/pre-flight `incompatible` reports.
    pub error: Option<ReplayReportError>,
    /// Actual checks collected during replay.
    pub actual_checks: Vec<HashCheckJson>,
    /// Honesty caveat about sampled hashes and non-monotonic predicates.
    pub honesty_caveat: &'static str,
}

fn check_json(check: &StateHashCheck) -> HashCheckJson {
    HashCheckJson {
        tick: check.tick.get(),
        hash: hash_hex(&check.hash),
    }
}

impl ReplayReport {
    /// Builds a report from a hash-check comparison.
    pub fn from_comparison(
        comparison: HashCheckComparisonReport,
        context: ReplayReportContext,
    ) -> Self {
        let actual_checks = context.actual_checks.iter().map(check_json).collect();
        Self {
            schema: REPLAY_REPORT_SCHEMA,
            schema_version: REPLAY_REPORT_SCHEMA_VERSION,
            status: comparison.status,
            compatible: comparison.compatible,
            start_tick: context.start_tick.get(),
            end_tick: context.end_tick.get(),
            replayed_ticks: context.replayed_ticks,
            applied_input_count: context.applied_input_count,
            start_cursor: context.start_cursor,
            final_cursor: context.final_cursor,
            journal_total_records: context.journal_total_records,
            next_seq: context.next_seq,
            ignored_prefix_check_count: context.ignored_prefix_check_count,
            final_state_hash: Some(hash_hex(&context.final_state_hash)),
            expected_interval_ticks: comparison.expected_interval_ticks,
            actual_interval_ticks: comparison.actual_interval_ticks,
            expected_check_count: comparison.expected_check_count,
            actual_check_count: comparison.actual_check_count,
            compared_check_count: comparison.compared_check_count,
            matching_check_count: comparison.matching_check_count,
            hash_mismatch_count: comparison.hash_mismatch_count,
            missing_in_actual_count: comparison.missing_in_actual_count,
            extra_in_actual_count: comparison.extra_in_actual_count,
            missing_in_actual: comparison.missing_in_actual,
            extra_in_actual: comparison.extra_in_actual,
            first_mismatching_check: comparison.first_mismatching_check,
            positional_first_divergence: comparison.positional_first_divergence,
            reasons: comparison.reasons,
            compatibility: context
                .compatibility
                .as_ref()
                .map(CompatibilityReportJson::from_report),
            error: None,
            actual_checks,
            honesty_caveat: HASH_CHECK_HONESTY_CAVEAT,
        }
    }

    /// Builds a report for a successful replay where no expected hash-check
    /// file was supplied (checks collected without comparison evidence).
    pub fn without_expected_checks(context: ReplayReportContext) -> Self {
        let actual_check_count = context.actual_checks.len();
        let actual_checks = context.actual_checks.iter().map(check_json).collect();
        Self {
            schema: REPLAY_REPORT_SCHEMA,
            schema_version: REPLAY_REPORT_SCHEMA_VERSION,
            status: "compatible",
            compatible: true,
            start_tick: context.start_tick.get(),
            end_tick: context.end_tick.get(),
            replayed_ticks: context.replayed_ticks,
            applied_input_count: context.applied_input_count,
            start_cursor: context.start_cursor,
            final_cursor: context.final_cursor,
            journal_total_records: context.journal_total_records,
            next_seq: context.next_seq,
            ignored_prefix_check_count: 0,
            final_state_hash: Some(hash_hex(&context.final_state_hash)),
            expected_interval_ticks: None,
            actual_interval_ticks: None,
            expected_check_count: 0,
            actual_check_count,
            compared_check_count: 0,
            matching_check_count: 0,
            hash_mismatch_count: 0,
            missing_in_actual_count: 0,
            extra_in_actual_count: 0,
            missing_in_actual: Vec::new(),
            extra_in_actual: Vec::new(),
            first_mismatching_check: None,
            positional_first_divergence: None,
            reasons: vec![HashCheckReason {
                code: "no_expected_hash_checks",
                detail: format!(
                    "{actual_check_count} check(s) collected without an expected hash-check file"
                ),
            }],
            compatibility: context
                .compatibility
                .as_ref()
                .map(CompatibilityReportJson::from_report),
            error: None,
            actual_checks,
            honesty_caveat: HASH_CHECK_HONESTY_CAVEAT,
        }
    }

    /// Builds a deterministic failure report for a typed pre-flight/run error.
    ///
    /// Never reports a first mismatching check or a first-tick divergence claim.
    pub fn failure(
        status: &'static str,
        code: &'static str,
        detail: impl Into<String>,
        compatibility: Option<&CompatibilityReport>,
    ) -> Self {
        let detail = detail.into();
        Self {
            schema: REPLAY_REPORT_SCHEMA,
            schema_version: REPLAY_REPORT_SCHEMA_VERSION,
            status,
            compatible: false,
            start_tick: 0,
            end_tick: 0,
            replayed_ticks: 0,
            applied_input_count: 0,
            start_cursor: 0,
            final_cursor: 0,
            journal_total_records: 0,
            next_seq: 0,
            ignored_prefix_check_count: 0,
            final_state_hash: None,
            expected_interval_ticks: None,
            actual_interval_ticks: None,
            expected_check_count: 0,
            actual_check_count: 0,
            compared_check_count: 0,
            matching_check_count: 0,
            hash_mismatch_count: 0,
            missing_in_actual_count: 0,
            extra_in_actual_count: 0,
            missing_in_actual: Vec::new(),
            extra_in_actual: Vec::new(),
            first_mismatching_check: None,
            positional_first_divergence: None,
            reasons: vec![HashCheckReason {
                code,
                detail: detail.clone(),
            }],
            compatibility: compatibility.map(CompatibilityReportJson::from_report),
            error: Some(ReplayReportError { code, detail }),
            actual_checks: Vec::new(),
            honesty_caveat: HASH_CHECK_HONESTY_CAVEAT,
        }
    }

    /// Serializes as pretty canonical JSON with trailing newline.
    pub fn to_json_pretty(&self) -> Result<String, ReplayError> {
        let mut json = serde_json::to_string_pretty(self).map_err(|error| {
            ReplayError::InvalidHashCheckFile {
                reason: format!("replay report JSON serialization error: {error}"),
            }
        })?;
        json.push('\n');
        Ok(json)
    }
}

impl fmt::Display for ReplayReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "replay report: status={} compatible={} start_tick={} end_tick={} replayed_ticks={} applied_inputs={} cursor={}..{}",
            self.status,
            self.compatible,
            self.start_tick,
            self.end_tick,
            self.replayed_ticks,
            self.applied_input_count,
            self.start_cursor,
            self.final_cursor
        )?;
        if let Some(error) = &self.error {
            writeln!(f, "error: {} — {}", error.code, error.detail)?;
        }
        if let Some(mismatch) = &self.first_mismatching_check {
            writeln!(
                f,
                "first_mismatching_check: kind={} tick={} interval=[{}, {}]",
                mismatch.kind,
                mismatch.tick,
                mismatch
                    .interval_start_tick
                    .map_or_else(|| "none".to_owned(), |tick| tick.to_string()),
                mismatch.interval_end_tick
            )?;
        } else {
            writeln!(f, "first_mismatching_check: none")?;
        }
        for reason in &self.reasons {
            writeln!(f, "reason: {} — {}", reason.code, reason.detail)?;
        }
        writeln!(f, "caveat: {}", self.honesty_caveat)
    }
}

#[cfg(test)]
#[path = "../tests/unit/report.rs"]
mod tests;
