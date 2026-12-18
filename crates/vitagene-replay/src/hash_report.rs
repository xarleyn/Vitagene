//! Hash-check file format and honest first-mismatching-check comparison report.
//!
//! A hash-check file stores periodic [`StateHashCheck`] samples in a
//! deterministic JSON document. Comparison aligns samples by tick (so missing
//! and extra checks are reported explicitly) and uses the existing
//! [`compare_state_hashes`] and [`find_first_divergence`] helpers.
//!
//! # Honesty caveat
//!
//! `first_mismatching_check` is the first sampled check that does not match.
//! It is **NOT** necessarily the first divergent tick: a state hash is a point
//! sample of a non-monotonic predicate (two states can diverge and later
//! reconverge to the same hash, or a divergence can happen between two
//! matching samples). The mismatch only bounds divergence to the interval
//! starting at the prior matching check tick and ending at the mismatching
//! check tick; matching checks after a mismatch do not prove reconvergence.

use std::fmt::{self, Write as _};

use serde::{Deserialize, Serialize};

use vitagene_core::Tick;

use crate::compat::{
    FirstDivergence, StateHashCheck, StateHashComparison, compare_state_hashes,
    find_first_divergence,
};
use crate::error::ReplayError;

/// Schema identifier of hash-check JSON files produced by tooling.
pub const HASH_CHECKS_SCHEMA: &str = "vitagene.hash-checks";
/// Version of the hash-check file layout.
pub const HASH_CHECKS_SCHEMA_VERSION: u32 = 1;
/// Schema identifier of comparison reports.
pub const HASH_CHECK_COMPARISON_SCHEMA: &str = "vitagene.hash-check-comparison";
/// Version of the comparison report layout.
pub const HASH_CHECK_COMPARISON_SCHEMA_VERSION: u32 = 1;
/// Stable honesty caveat embedded in every report and text formatter.
pub const HASH_CHECK_HONESTY_CAVEAT: &str = "First mismatching check is NOT necessarily the first divergent tick: a state hash is a point sample of a non-monotonic predicate, divergence may occur between checks, and later matching checks do not prove reconvergence.";

/// One hash check as serialized in files and reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HashCheckJson {
    /// Checked tick.
    pub tick: u64,
    /// Lowercase hex BLAKE3-256 state hash (64 hex characters).
    pub hash: String,
}

/// Canonical JSON file containing a periodic state-hash check sequence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HashCheckFile {
    /// Fixed schema identifier ([`HASH_CHECKS_SCHEMA`]).
    pub schema: String,
    /// Schema version ([`HASH_CHECKS_SCHEMA_VERSION`]).
    pub schema_version: u32,
    /// Sampling interval in ticks.
    pub interval_ticks: u64,
    /// Checks sorted strictly ascending by tick.
    pub checks: Vec<HashCheckJson>,
}

impl HashCheckFile {
    /// Builds a file document from checks taken at `interval_ticks`.
    pub fn new(interval_ticks: u64, checks: &[StateHashCheck]) -> Self {
        Self {
            schema: HASH_CHECKS_SCHEMA.to_owned(),
            schema_version: HASH_CHECKS_SCHEMA_VERSION,
            interval_ticks,
            checks: checks
                .iter()
                .map(|check| HashCheckJson {
                    tick: check.tick.get(),
                    hash: hash_hex(&check.hash),
                })
                .collect(),
        }
    }

    /// Parses and validates a JSON document.
    pub fn from_json(text: &str) -> Result<Self, ReplayError> {
        let file: Self =
            serde_json::from_str(text).map_err(|error| ReplayError::InvalidHashCheckFile {
                reason: format!("JSON parse error: {error}"),
            })?;
        file.validate()?;
        Ok(file)
    }

    /// Serializes as pretty canonical JSON with a trailing newline.
    pub fn to_json_pretty(&self) -> Result<String, ReplayError> {
        let mut json = serde_json::to_string_pretty(self).map_err(|error| {
            ReplayError::InvalidHashCheckFile {
                reason: format!("JSON serialization error: {error}"),
            }
        })?;
        json.push('\n');
        Ok(json)
    }

    /// Validates schema, version, interval and check ordering/hashes.
    pub fn validate(&self) -> Result<(), ReplayError> {
        if self.schema != HASH_CHECKS_SCHEMA {
            return Err(ReplayError::InvalidHashCheckFile {
                reason: format!(
                    "unsupported schema `{}` (expected `{HASH_CHECKS_SCHEMA}`)",
                    self.schema
                ),
            });
        }
        if self.schema_version != HASH_CHECKS_SCHEMA_VERSION {
            return Err(ReplayError::InvalidHashCheckFile {
                reason: format!(
                    "unsupported schema_version {} (expected {HASH_CHECKS_SCHEMA_VERSION})",
                    self.schema_version
                ),
            });
        }
        if self.interval_ticks == 0 {
            return Err(ReplayError::InvalidHashCheckFile {
                reason: "interval_ticks must be greater than zero".to_owned(),
            });
        }
        let mut previous: Option<u64> = None;
        for (index, entry) in self.checks.iter().enumerate() {
            if let Some(prev) = previous
                && entry.tick <= prev
            {
                return Err(ReplayError::InvalidHashCheckFile {
                    reason: format!(
                        "checks[{index}] tick {} is not strictly greater than previous tick {prev}",
                        entry.tick
                    ),
                });
            }
            parse_hash_hex(&entry.hash).map_err(|error| ReplayError::InvalidHashCheckFile {
                reason: format!("checks[{index}] hash is invalid: {error}"),
            })?;
            previous = Some(entry.tick);
        }
        Ok(())
    }

    /// Parses validated checks into [`StateHashCheck`] values.
    pub fn to_checks(&self) -> Result<Vec<StateHashCheck>, ReplayError> {
        self.validate()?;
        self.checks
            .iter()
            .map(|entry| {
                parse_hash_hex(&entry.hash)
                    .map(|hash| StateHashCheck::new(Tick::new(entry.tick), hash))
                    .map_err(|reason| ReplayError::InvalidHashCheckFile { reason })
            })
            .collect()
    }
}

/// First sampled mismatch in the tick-aligned comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FirstMismatchingCheck {
    /// `hash_mismatch`, `missing_in_actual`, or `extra_in_actual`.
    pub kind: &'static str,
    /// Tick of the first mismatching check.
    pub tick: u64,
    /// Tick of the immediately prior common matching check, if any.
    pub prior_matching_check_tick: Option<u64>,
    /// Start of the bounded mismatch interval (equal to the prior match tick).
    pub interval_start_tick: Option<u64>,
    /// End of the bounded mismatch interval (the mismatch tick).
    pub interval_end_tick: u64,
    /// Expected hash at the mismatch tick, if present.
    pub expected_hash: Option<String>,
    /// Actual hash at the mismatch tick, if present.
    pub actual_hash: Option<String>,
}

/// Positional (index-aligned) first divergence from [`find_first_divergence`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PositionalFirstDivergence {
    /// Tick reported by the positional helper.
    pub tick: u64,
    /// Expected hash at that position, if present.
    pub expected_hash: Option<String>,
    /// Actual hash at that position, if present.
    pub actual_hash: Option<String>,
}

/// Machine-readable compatibility reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HashCheckReason {
    /// Stable reason code.
    pub code: &'static str,
    /// Human-readable detail.
    pub detail: String,
}

/// Honest comparison report for two hash-check sequences/files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HashCheckComparisonReport {
    /// Fixed schema identifier.
    pub schema: &'static str,
    /// Report schema version.
    pub schema_version: u32,
    /// `compatible` or `incompatible`.
    pub status: &'static str,
    /// True only when at least one check was compared and nothing mismatched.
    pub compatible: bool,
    /// Expected sampling interval, when known from a file.
    pub expected_interval_ticks: Option<u64>,
    /// Actual sampling interval, when known from a file.
    pub actual_interval_ticks: Option<u64>,
    /// Number of expected checks.
    pub expected_check_count: usize,
    /// Number of actual checks.
    pub actual_check_count: usize,
    /// Number of common ticks compared with [`compare_state_hashes`].
    pub compared_check_count: usize,
    /// Number of compared common ticks whose hashes matched.
    pub matching_check_count: usize,
    /// Number of common ticks with differing hashes.
    pub hash_mismatch_count: usize,
    /// Number of expected checks missing from actual.
    pub missing_in_actual_count: usize,
    /// Number of actual checks absent from expected.
    pub extra_in_actual_count: usize,
    /// Expected checks missing from actual, sorted by tick.
    pub missing_in_actual: Vec<HashCheckJson>,
    /// Actual checks absent from expected, sorted by tick.
    pub extra_in_actual: Vec<HashCheckJson>,
    /// First sampled mismatch aligned by tick, if any.
    pub first_mismatching_check: Option<FirstMismatchingCheck>,
    /// Existing positional helper result for cross-reference.
    pub positional_first_divergence: Option<PositionalFirstDivergence>,
    /// Compatibility/incompatibility reasons.
    pub reasons: Vec<HashCheckReason>,
    /// Honesty caveat about sampled hashes and non-monotonic predicates.
    pub honesty_caveat: &'static str,
}

impl HashCheckComparisonReport {
    /// Serializes the report as pretty canonical JSON with trailing newline.
    pub fn to_json_pretty(&self) -> Result<String, ReplayError> {
        let mut json = serde_json::to_string_pretty(self).map_err(|error| {
            ReplayError::InvalidHashCheckFile {
                reason: format!("comparison JSON serialization error: {error}"),
            }
        })?;
        json.push('\n');
        Ok(json)
    }

    /// Formats the report as deterministic human-readable text.
    pub fn to_text(&self) -> String {
        format!("{self}")
    }
}

impl fmt::Display for HashCheckComparisonReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "hash-check comparison: status={} compatible={} expected_interval={} actual_interval={}",
            self.status,
            self.compatible,
            optional_u64(self.expected_interval_ticks),
            optional_u64(self.actual_interval_ticks)
        )?;
        writeln!(
            f,
            "expected_checks={} actual_checks={} compared={} matching={} hash_mismatches={} missing_in_actual={} extra_in_actual={}",
            self.expected_check_count,
            self.actual_check_count,
            self.compared_check_count,
            self.matching_check_count,
            self.hash_mismatch_count,
            self.missing_in_actual_count,
            self.extra_in_actual_count
        )?;
        match &self.first_mismatching_check {
            Some(mismatch) => {
                let interval = match mismatch.interval_start_tick {
                    Some(start) => format!("[{start}, {}]", mismatch.interval_end_tick),
                    None => format!("[none, {}]", mismatch.interval_end_tick),
                };
                writeln!(
                    f,
                    "first_mismatching_check: kind={} tick={} prior_matching_check_tick={} interval={} expected_hash={} actual_hash={}",
                    mismatch.kind,
                    mismatch.tick,
                    optional_u64(mismatch.prior_matching_check_tick),
                    interval,
                    mismatch.expected_hash.as_deref().unwrap_or("none"),
                    mismatch.actual_hash.as_deref().unwrap_or("none")
                )?;
            }
            None => writeln!(f, "first_mismatching_check: none")?,
        }
        match &self.positional_first_divergence {
            Some(divergence) => writeln!(
                f,
                "positional_first_divergence: tick={} expected_hash={} actual_hash={}",
                divergence.tick,
                divergence.expected_hash.as_deref().unwrap_or("none"),
                divergence.actual_hash.as_deref().unwrap_or("none")
            )?,
            None => writeln!(f, "positional_first_divergence: none")?,
        }
        if !self.missing_in_actual.is_empty() {
            writeln!(
                f,
                "missing_in_actual: {}",
                format_check_list(&self.missing_in_actual)
            )?;
        }
        if !self.extra_in_actual.is_empty() {
            writeln!(
                f,
                "extra_in_actual: {}",
                format_check_list(&self.extra_in_actual)
            )?;
        }
        for reason in &self.reasons {
            writeln!(f, "reason: {} — {}", reason.code, reason.detail)?;
        }
        writeln!(f, "caveat: {}", self.honesty_caveat)
    }
}

/// Compares two hash-check sequences aligned by tick.
///
/// Both sequences must be strictly increasing by tick. `first_mismatching_check`
/// reports the earliest tick with a hash mismatch, a missing actual check or an
/// extra actual check, together with the prior matching check tick and bounded
/// interval. Use [`HASH_CHECK_HONESTY_CAVEAT`] when presenting the result.
pub fn compare_hash_check_sequences(
    expected: &[StateHashCheck],
    actual: &[StateHashCheck],
) -> Result<HashCheckComparisonReport, ReplayError> {
    validate_sequence("expected", expected)?;
    validate_sequence("actual", actual)?;

    let mut expected_iter = expected.iter().peekable();
    let mut actual_iter = actual.iter().peekable();
    let mut compared_check_count = 0usize;
    let mut matching_check_count = 0usize;
    let mut hash_mismatch_count = 0usize;
    let mut missing_in_actual = Vec::new();
    let mut extra_in_actual = Vec::new();
    let mut first_mismatching_check: Option<FirstMismatchingCheck> = None;
    let mut last_matching_tick: Option<u64> = None;

    loop {
        let next_tick = match (expected_iter.peek(), actual_iter.peek()) {
            (Some(expected_check), Some(actual_check)) => {
                Some(expected_check.tick.get().min(actual_check.tick.get()))
            }
            (Some(expected_check), None) => Some(expected_check.tick.get()),
            (None, Some(actual_check)) => Some(actual_check.tick.get()),
            (None, None) => None,
        };
        let Some(next_tick) = next_tick else {
            break;
        };
        let expected_check = if expected_iter
            .peek()
            .is_some_and(|check| check.tick.get() == next_tick)
        {
            expected_iter.next()
        } else {
            None
        };
        let actual_check = if actual_iter
            .peek()
            .is_some_and(|check| check.tick.get() == next_tick)
        {
            actual_iter.next()
        } else {
            None
        };

        match (expected_check, actual_check) {
            (Some(expected_check), Some(actual_check)) => {
                compared_check_count += 1;
                match compare_state_hashes(expected_check, actual_check) {
                    StateHashComparison::Match => {
                        matching_check_count += 1;
                        last_matching_tick = Some(next_tick);
                    }
                    StateHashComparison::HashMismatch {
                        tick,
                        expected,
                        actual,
                    } => {
                        hash_mismatch_count += 1;
                        if first_mismatching_check.is_none() {
                            first_mismatching_check = Some(FirstMismatchingCheck {
                                kind: "hash_mismatch",
                                tick: tick.get(),
                                prior_matching_check_tick: last_matching_tick,
                                interval_start_tick: last_matching_tick,
                                interval_end_tick: tick.get(),
                                expected_hash: Some(hash_hex(&expected)),
                                actual_hash: Some(hash_hex(&actual)),
                            });
                        }
                    }
                    StateHashComparison::TickMismatch {
                        expected_tick,
                        actual_tick,
                    } => {
                        // Unreachable when aligned by tick; kept defensive.
                        hash_mismatch_count += 1;
                        let tick = expected_tick.get().min(actual_tick.get());
                        if first_mismatching_check.is_none() {
                            first_mismatching_check = Some(FirstMismatchingCheck {
                                kind: "tick_mismatch",
                                tick,
                                prior_matching_check_tick: last_matching_tick,
                                interval_start_tick: last_matching_tick,
                                interval_end_tick: tick,
                                expected_hash: Some(hash_hex(&expected_check.hash)),
                                actual_hash: Some(hash_hex(&actual_check.hash)),
                            });
                        }
                    }
                }
            }
            (Some(expected_check), None) => {
                missing_in_actual.push(HashCheckJson {
                    tick: expected_check.tick.get(),
                    hash: hash_hex(&expected_check.hash),
                });
                if first_mismatching_check.is_none() {
                    first_mismatching_check = Some(FirstMismatchingCheck {
                        kind: "missing_in_actual",
                        tick: expected_check.tick.get(),
                        prior_matching_check_tick: last_matching_tick,
                        interval_start_tick: last_matching_tick,
                        interval_end_tick: expected_check.tick.get(),
                        expected_hash: Some(hash_hex(&expected_check.hash)),
                        actual_hash: None,
                    });
                }
            }
            (None, Some(actual_check)) => {
                extra_in_actual.push(HashCheckJson {
                    tick: actual_check.tick.get(),
                    hash: hash_hex(&actual_check.hash),
                });
                if first_mismatching_check.is_none() {
                    first_mismatching_check = Some(FirstMismatchingCheck {
                        kind: "extra_in_actual",
                        tick: actual_check.tick.get(),
                        prior_matching_check_tick: last_matching_tick,
                        interval_start_tick: last_matching_tick,
                        interval_end_tick: actual_check.tick.get(),
                        expected_hash: None,
                        actual_hash: Some(hash_hex(&actual_check.hash)),
                    });
                }
            }
            (None, None) => break,
        }
    }

    let mismatch_total = hash_mismatch_count + missing_in_actual.len() + extra_in_actual.len();
    let compatible = compared_check_count > 0 && mismatch_total == 0;
    let status = if compatible {
        "compatible"
    } else {
        "incompatible"
    };
    let mut reasons = Vec::new();
    if hash_mismatch_count > 0 {
        reasons.push(HashCheckReason {
            code: "hash_mismatch",
            detail: format!("{hash_mismatch_count} common check(s) have different hashes"),
        });
    }
    if !missing_in_actual.is_empty() {
        reasons.push(HashCheckReason {
            code: "missing_checks_in_actual",
            detail: format!(
                "{} expected check(s) are missing from actual",
                missing_in_actual.len()
            ),
        });
    }
    if !extra_in_actual.is_empty() {
        reasons.push(HashCheckReason {
            code: "extra_checks_in_actual",
            detail: format!(
                "{} actual check(s) are absent from expected",
                extra_in_actual.len()
            ),
        });
    }
    if compared_check_count == 0 && mismatch_total == 0 {
        reasons.push(HashCheckReason {
            code: "no_checks_compared",
            detail: "both sequences are empty; there is no compatibility evidence".to_owned(),
        });
    }
    if compatible {
        reasons.push(HashCheckReason {
            code: "all_checks_match",
            detail: format!(
                "{matching_check_count} common check(s) match; no missing or extra checks"
            ),
        });
    }
    let positional_first_divergence = find_first_divergence(expected, actual).map(positional_view);

    Ok(HashCheckComparisonReport {
        schema: HASH_CHECK_COMPARISON_SCHEMA,
        schema_version: HASH_CHECK_COMPARISON_SCHEMA_VERSION,
        status,
        compatible,
        expected_interval_ticks: None,
        actual_interval_ticks: None,
        expected_check_count: expected.len(),
        actual_check_count: actual.len(),
        compared_check_count,
        matching_check_count,
        hash_mismatch_count,
        missing_in_actual_count: missing_in_actual.len(),
        extra_in_actual_count: extra_in_actual.len(),
        missing_in_actual,
        extra_in_actual,
        first_mismatching_check,
        positional_first_divergence,
        reasons,
        honesty_caveat: HASH_CHECK_HONESTY_CAVEAT,
    })
}

/// Compares two validated hash-check files, including interval compatibility.
pub fn compare_hash_check_files(
    expected: &HashCheckFile,
    actual: &HashCheckFile,
) -> Result<HashCheckComparisonReport, ReplayError> {
    let expected_checks = expected.to_checks()?;
    let actual_checks = actual.to_checks()?;
    let mut report = compare_hash_check_sequences(&expected_checks, &actual_checks)?;
    report.expected_interval_ticks = Some(expected.interval_ticks);
    report.actual_interval_ticks = Some(actual.interval_ticks);
    if expected.interval_ticks != actual.interval_ticks {
        report.compatible = false;
        report.status = "incompatible";
        report
            .reasons
            .retain(|reason| reason.code != "all_checks_match");
        report.reasons.insert(
            0,
            HashCheckReason {
                code: "hash_check_interval_mismatch",
                detail: format!(
                    "expected interval {} ticks differs from actual interval {} ticks",
                    expected.interval_ticks, actual.interval_ticks
                ),
            },
        );
    }
    Ok(report)
}

fn validate_sequence(side: &'static str, checks: &[StateHashCheck]) -> Result<(), ReplayError> {
    let mut previous: Option<u64> = None;
    for check in checks {
        let tick = check.tick.get();
        if let Some(prev) = previous
            && tick <= prev
        {
            return Err(ReplayError::InvalidHashCheckSequence {
                side,
                reason: format!("tick {tick} is not strictly greater than previous tick {prev}"),
            });
        }
        previous = Some(tick);
    }
    Ok(())
}

fn positional_view(divergence: FirstDivergence) -> PositionalFirstDivergence {
    PositionalFirstDivergence {
        tick: divergence.tick.get(),
        expected_hash: divergence.expected_hash.map(|hash| hash_hex(&hash)),
        actual_hash: divergence.actual_hash.map(|hash| hash_hex(&hash)),
    }
}

fn hash_hex(hash: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for byte in hash {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    out
}

/// Parses a 64-character hex string (case-insensitive) into a 32-byte hash.
pub fn parse_hash_hex(text: &str) -> Result<[u8; 32], String> {
    if text.len() != 64 {
        return Err(format!(
            "expected 64 hex characters, got {} characters",
            text.len()
        ));
    }
    let bytes = text.as_bytes();
    let mut out = [0u8; 32];
    for index in 0..32 {
        let hi = hex_nibble(bytes[index * 2])?;
        let lo = hex_nibble(bytes[index * 2 + 1])?;
        out[index] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, String> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        other => Err(format!("invalid hex character `{}`", char::from(other))),
    }
}

fn optional_u64(value: Option<u64>) -> String {
    value.map_or_else(|| "none".to_owned(), |value| value.to_string())
}

fn format_check_list(checks: &[HashCheckJson]) -> String {
    let mut out = String::new();
    for (index, check) in checks.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "tick={}:{}", check.tick, check.hash);
    }
    out
}

#[cfg(test)]
mod tests {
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
}
