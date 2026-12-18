//! Replay compatibility metadata, periodic state-hash checks and hash comparison.

use std::fmt;

use vitagene_core::Tick;

use crate::error::ReplayError;

/// Default periodic state-hash cadence: every 1000 ticks.
pub const DEFAULT_HASH_CHECK_INTERVAL_TICKS: u64 = 1000;

/// Determinism profile of the engine/runtime that produced or will replay a log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeterminismProfile {
    /// Reference deterministic CPU fixed-point mode; bit-exact replay supported.
    ReferenceCpu,
    /// Parallel/alternative mode whose replay has been verified via hashes.
    VerifiedParallel,
    /// Mode that is not bit-for-bit deterministic; only checkpoint restore is
    /// supported, never exact replay.
    SnapshotOnly,
}

impl DeterminismProfile {
    /// Stable snake_case name.
    pub const fn as_str(self) -> &'static str {
        match self {
            DeterminismProfile::ReferenceCpu => "reference_cpu",
            DeterminismProfile::VerifiedParallel => "verified_parallel",
            DeterminismProfile::SnapshotOnly => "snapshot_only",
        }
    }

    /// Returns `true` when this profile can in principle replay bit-exactly.
    pub const fn is_bit_exact(self) -> bool {
        !matches!(self, DeterminismProfile::SnapshotOnly)
    }
}

impl fmt::Display for DeterminismProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Compatibility metadata required to replay a journal or continue a world.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReplayCompatibility {
    /// Engine build identifier.
    pub engine_build_id: String,
    /// Hash of the simulation ruleset/configuration (256-bit).
    pub ruleset_hash: [u8; 32],
    /// GeneVM instruction-set version.
    pub isa_version: u32,
    /// Determinism profile of the runtime.
    pub determinism_profile: DeterminismProfile,
}

impl ReplayCompatibility {
    /// Convenience constructor for the reference deterministic CPU profile.
    pub fn reference_cpu(
        engine_build_id: impl Into<String>,
        ruleset_hash: [u8; 32],
        isa_version: u32,
    ) -> Self {
        Self {
            engine_build_id: engine_build_id.into(),
            ruleset_hash,
            isa_version,
            determinism_profile: DeterminismProfile::ReferenceCpu,
        }
    }

    /// Returns `true` when this descriptor itself is snapshot-only.
    pub const fn is_snapshot_only(&self) -> bool {
        !self.determinism_profile.is_bit_exact()
    }

    /// Compares expected (journal/checkpoint) metadata with actual (current engine) metadata.
    ///
    /// Mismatches are reported in fixed field order. If any field differs the
    /// mode is [`ReplayMode::Incompatible`]; otherwise a non-bit-exact profile
    /// yields [`ReplayMode::SnapshotOnly`], and matching bit-exact profiles
    /// yield [`ReplayMode::ExactReplay`].
    pub fn compare(&self, actual: &ReplayCompatibility) -> CompatibilityReport {
        let mut mismatches = Vec::new();
        if self.engine_build_id != actual.engine_build_id {
            mismatches.push(CompatibilityMismatch::EngineBuildId {
                expected: self.engine_build_id.clone(),
                actual: actual.engine_build_id.clone(),
            });
        }
        if self.ruleset_hash != actual.ruleset_hash {
            mismatches.push(CompatibilityMismatch::RulesetHash {
                expected: self.ruleset_hash,
                actual: actual.ruleset_hash,
            });
        }
        if self.isa_version != actual.isa_version {
            mismatches.push(CompatibilityMismatch::IsaVersion {
                expected: self.isa_version,
                actual: actual.isa_version,
            });
        }
        if self.determinism_profile != actual.determinism_profile {
            mismatches.push(CompatibilityMismatch::DeterminismProfile {
                expected: self.determinism_profile,
                actual: actual.determinism_profile,
            });
        }
        let mode = if !mismatches.is_empty() {
            ReplayMode::Incompatible
        } else if self.determinism_profile.is_bit_exact()
            && actual.determinism_profile.is_bit_exact()
        {
            ReplayMode::ExactReplay
        } else {
            ReplayMode::SnapshotOnly
        };
        CompatibilityReport { mode, mismatches }
    }

    /// Returns `true` when no metadata field mismatches (exact or snapshot-only).
    pub fn is_compatible_with(&self, actual: &ReplayCompatibility) -> bool {
        self.compare(actual).is_compatible()
    }
}

/// Field identifier for compatibility mismatches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CompatibilityField {
    /// Engine build identifier.
    EngineBuildId,
    /// Ruleset hash.
    RulesetHash,
    /// GeneVM ISA version.
    IsaVersion,
    /// Determinism profile.
    DeterminismProfile,
}

/// One concrete compatibility mismatch with expected and actual values.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum CompatibilityMismatch {
    /// Engine build identifier differs.
    EngineBuildId {
        /// Expected build identifier.
        expected: String,
        /// Actual build identifier.
        actual: String,
    },
    /// Ruleset hash differs.
    RulesetHash {
        /// Expected hash.
        expected: [u8; 32],
        /// Actual hash.
        actual: [u8; 32],
    },
    /// GeneVM ISA version differs.
    IsaVersion {
        /// Expected version.
        expected: u32,
        /// Actual version.
        actual: u32,
    },
    /// Determinism profile differs.
    DeterminismProfile {
        /// Expected profile.
        expected: DeterminismProfile,
        /// Actual profile.
        actual: DeterminismProfile,
    },
}

impl CompatibilityMismatch {
    /// Field identifier of this mismatch.
    pub const fn field(&self) -> CompatibilityField {
        match self {
            CompatibilityMismatch::EngineBuildId { .. } => CompatibilityField::EngineBuildId,
            CompatibilityMismatch::RulesetHash { .. } => CompatibilityField::RulesetHash,
            CompatibilityMismatch::IsaVersion { .. } => CompatibilityField::IsaVersion,
            CompatibilityMismatch::DeterminismProfile { .. } => {
                CompatibilityField::DeterminismProfile
            }
        }
    }
}

/// Outcome mode of comparing replay compatibility metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReplayMode {
    /// Compatible metadata and a bit-exact determinism profile.
    ExactReplay,
    /// Compatible metadata but snapshot-only determinism; use checkpoints only.
    SnapshotOnly,
    /// Metadata mismatch; replay is not compatible.
    Incompatible,
}

/// Result of comparing expected and actual compatibility metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatibilityReport {
    /// Resulting replay mode.
    pub mode: ReplayMode,
    /// Deterministic mismatch list in fixed field order.
    pub mismatches: Vec<CompatibilityMismatch>,
}

impl CompatibilityReport {
    /// Returns `true` when mode is not [`ReplayMode::Incompatible`].
    pub const fn is_compatible(&self) -> bool {
        !matches!(self.mode, ReplayMode::Incompatible)
    }

    /// Returns `true` only for [`ReplayMode::ExactReplay`].
    pub const fn can_exact_replay(&self) -> bool {
        matches!(self.mode, ReplayMode::ExactReplay)
    }

    /// Returns `true` for [`ReplayMode::SnapshotOnly`].
    pub const fn is_snapshot_only(&self) -> bool {
        matches!(self.mode, ReplayMode::SnapshotOnly)
    }
}

/// Periodic state-hash check cadence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HashCheckCadence {
    interval_ticks: u64,
}

impl Default for HashCheckCadence {
    fn default() -> Self {
        Self {
            interval_ticks: DEFAULT_HASH_CHECK_INTERVAL_TICKS,
        }
    }
}

impl HashCheckCadence {
    /// Creates a cadence with a non-zero interval.
    pub fn new(interval_ticks: u64) -> Result<Self, ReplayError> {
        if interval_ticks == 0 {
            return Err(ReplayError::InvalidHashInterval);
        }
        Ok(Self { interval_ticks })
    }

    /// Interval in ticks.
    pub const fn interval_ticks(self) -> u64 {
        self.interval_ticks
    }

    /// Returns `true` when a state-hash check is due at `tick`.
    ///
    /// Due ticks are positive multiples of the interval (for the default 1000
    /// ticks: 1000, 2000, 3000, ...); genesis tick 0 is not a periodic check.
    pub const fn is_due(self, tick: Tick) -> bool {
        tick.get() > 0 && tick.is_multiple_of(self.interval_ticks)
    }
}

/// Expected or actual canonical state hash at a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StateHashCheck {
    /// Tick of the hashed state.
    pub tick: Tick,
    /// Canonical state hash (256-bit).
    pub hash: [u8; 32],
}

impl StateHashCheck {
    /// Creates a state hash check.
    pub const fn new(tick: Tick, hash: [u8; 32]) -> Self {
        Self { tick, hash }
    }

    /// Returns `true` when the hash equals `actual_hash` (tick is not checked).
    pub fn matches_hash(&self, actual_hash: &[u8; 32]) -> bool {
        self.hash == *actual_hash
    }

    /// Compares this expected check against an actual check.
    pub fn compare(&self, actual: &StateHashCheck) -> StateHashComparison {
        compare_state_hashes(self, actual)
    }
}

/// Result of comparing an expected and actual state hash check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateHashComparison {
    /// Ticks and hashes match.
    Match,
    /// Ticks match but hashes differ.
    HashMismatch {
        /// Checked tick.
        tick: Tick,
        /// Expected hash.
        expected: [u8; 32],
        /// Actual hash.
        actual: [u8; 32],
    },
    /// Checks were taken at different ticks.
    TickMismatch {
        /// Expected tick.
        expected_tick: Tick,
        /// Actual tick.
        actual_tick: Tick,
    },
}

impl StateHashComparison {
    /// Returns `true` only for [`StateHashComparison::Match`].
    pub const fn is_match(&self) -> bool {
        matches!(self, StateHashComparison::Match)
    }
}

/// Compares expected and actual state hash checks.
pub fn compare_state_hashes(
    expected: &StateHashCheck,
    actual: &StateHashCheck,
) -> StateHashComparison {
    if expected.tick != actual.tick {
        return StateHashComparison::TickMismatch {
            expected_tick: expected.tick,
            actual_tick: actual.tick,
        };
    }
    if expected.hash != actual.hash {
        return StateHashComparison::HashMismatch {
            tick: expected.tick,
            expected: expected.hash,
            actual: actual.hash,
        };
    }
    StateHashComparison::Match
}

/// Types and helper for locating the first state-hash divergence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirstDivergence {
    /// Tick of the first differing check (or first missing check).
    pub tick: Tick,
    /// Expected state hash at that tick, if available.
    pub expected_hash: Option<[u8; 32]>,
    /// Actual state hash at that tick, if available.
    pub actual_hash: Option<[u8; 32]>,
    /// Optional caller-supplied phase label for diagnostics.
    pub phase: Option<u16>,
    /// Optional caller-supplied cell identifier for diagnostics.
    pub cell_id: Option<u64>,
    /// Optional caller-supplied field identifier for diagnostics.
    pub field_id: Option<u16>,
}

impl FirstDivergence {
    /// Creates a first-divergence report from two hash checks.
    pub const fn from_checks(
        tick: Tick,
        expected_hash: Option<[u8; 32]>,
        actual_hash: Option<[u8; 32]>,
    ) -> Self {
        Self {
            tick,
            expected_hash,
            actual_hash,
            phase: None,
            cell_id: None,
            field_id: None,
        }
    }

    /// Attaches optional phase/cell/field context for UI/debug output.
    pub const fn with_detail(
        mut self,
        phase: u16,
        cell_id: Option<u64>,
        field_id: Option<u16>,
    ) -> Self {
        self.phase = Some(phase);
        self.cell_id = cell_id;
        self.field_id = field_id;
        self
    }

    /// Returns `true` when both sides had hashes and they differed.
    pub fn is_hash_mismatch(&self) -> bool {
        matches!(
            (self.expected_hash, self.actual_hash),
            (Some(expected), Some(actual)) if expected != actual
        )
    }
}

/// Finds the first divergence between two chronological hash-check streams.
///
/// Compares checks pairwise by index; the first tick mismatch, hash mismatch
/// (including either side missing a check) returns a [`FirstDivergence`].
/// Identical streams return `None`.
pub fn find_first_divergence(
    expected: &[StateHashCheck],
    actual: &[StateHashCheck],
) -> Option<FirstDivergence> {
    let max_len = expected.len().max(actual.len());
    for index in 0..max_len {
        match (expected.get(index), actual.get(index)) {
            (Some(expected_check), Some(actual_check)) => {
                if expected_check.tick != actual_check.tick {
                    return Some(FirstDivergence::from_checks(
                        expected_check.tick.min(actual_check.tick),
                        Some(expected_check.hash),
                        Some(actual_check.hash),
                    ));
                }
                if expected_check.hash != actual_check.hash {
                    return Some(FirstDivergence::from_checks(
                        expected_check.tick,
                        Some(expected_check.hash),
                        Some(actual_check.hash),
                    ));
                }
            }
            (Some(expected_check), None) => {
                return Some(FirstDivergence::from_checks(
                    expected_check.tick,
                    Some(expected_check.hash),
                    None,
                ));
            }
            (None, Some(actual_check)) => {
                return Some(FirstDivergence::from_checks(
                    actual_check.tick,
                    None,
                    Some(actual_check.hash),
                ));
            }
            (None, None) => break,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(byte: u8) -> [u8; 32] {
        [byte; 32]
    }

    #[test]
    fn default_cadence_checks_every_1000_ticks() {
        let cadence = HashCheckCadence::default();
        assert_eq!(cadence.interval_ticks(), 1000);
        assert!(!cadence.is_due(Tick(0)));
        assert!(!cadence.is_due(Tick(1)));
        assert!(!cadence.is_due(Tick(999)));
        assert!(cadence.is_due(Tick(1000)));
        assert!(!cadence.is_due(Tick(1001)));
        assert!(cadence.is_due(Tick(2000)));

        let custom = HashCheckCadence::new(60).unwrap();
        assert_eq!(custom.interval_ticks(), 60);
        assert!(custom.is_due(Tick(60)));
        assert!(!custom.is_due(Tick(59)));
        assert_eq!(
            HashCheckCadence::new(0),
            Err(ReplayError::InvalidHashInterval)
        );
    }

    #[test]
    fn compatibility_match_mismatch_and_snapshot_only() {
        let expected = ReplayCompatibility::reference_cpu("build-1", hash(1), 1);
        assert_eq!(
            expected.determinism_profile,
            DeterminismProfile::ReferenceCpu
        );
        assert!(!expected.is_snapshot_only());
        let report = expected.compare(&expected);
        assert_eq!(report.mode, ReplayMode::ExactReplay);
        assert!(report.mismatches.is_empty());
        assert!(report.is_compatible());
        assert!(report.can_exact_replay());
        assert!(!report.is_snapshot_only());
        assert!(expected.is_compatible_with(&expected));

        let actual = ReplayCompatibility {
            engine_build_id: "build-2".into(),
            ruleset_hash: hash(2),
            isa_version: 2,
            determinism_profile: DeterminismProfile::SnapshotOnly,
        };
        let report = expected.compare(&actual);
        assert_eq!(report.mode, ReplayMode::Incompatible);
        assert!(!report.is_compatible());
        assert!(!report.can_exact_replay());
        assert_eq!(report.mismatches.len(), 4);
        assert_eq!(
            report.mismatches[0].field(),
            CompatibilityField::EngineBuildId
        );
        assert_eq!(
            report.mismatches[1].field(),
            CompatibilityField::RulesetHash
        );
        assert_eq!(report.mismatches[2].field(), CompatibilityField::IsaVersion);
        assert_eq!(
            report.mismatches[3].field(),
            CompatibilityField::DeterminismProfile
        );
        assert_eq!(
            report.mismatches[0],
            CompatibilityMismatch::EngineBuildId {
                expected: "build-1".into(),
                actual: "build-2".into()
            }
        );
        assert!(!expected.is_compatible_with(&actual));

        // Matching metadata but snapshot-only profile -> snapshot-only mode.
        let snapshot = ReplayCompatibility {
            determinism_profile: DeterminismProfile::SnapshotOnly,
            ..expected.clone()
        };
        assert!(snapshot.is_snapshot_only());
        let report = snapshot.compare(&snapshot);
        assert_eq!(report.mode, ReplayMode::SnapshotOnly);
        assert!(report.is_compatible());
        assert!(!report.can_exact_replay());
        assert!(report.is_snapshot_only());
        assert!(report.mismatches.is_empty());

        // Different determinism profiles are a metadata mismatch.
        let report = expected.compare(&snapshot);
        assert_eq!(report.mode, ReplayMode::Incompatible);
        assert_eq!(report.mismatches.len(), 1);
        assert_eq!(
            report.mismatches[0].field(),
            CompatibilityField::DeterminismProfile
        );
        assert_eq!(
            DeterminismProfile::ReferenceCpu.to_string(),
            "reference_cpu"
        );
        assert!(!DeterminismProfile::SnapshotOnly.is_bit_exact());
        assert!(DeterminismProfile::VerifiedParallel.is_bit_exact());
    }

    #[test]
    fn state_hash_checks_compare_ticks_and_hashes() {
        let expected = StateHashCheck::new(Tick(1000), hash(7));
        assert!(expected.matches_hash(&hash(7)));
        assert!(!expected.matches_hash(&hash(8)));
        assert_eq!(expected.compare(&expected), StateHashComparison::Match);
        assert!(expected.compare(&expected).is_match());

        let hash_mismatch = StateHashCheck::new(Tick(1000), hash(8));
        assert_eq!(
            compare_state_hashes(&expected, &hash_mismatch),
            StateHashComparison::HashMismatch {
                tick: Tick(1000),
                expected: hash(7),
                actual: hash(8)
            }
        );
        let tick_mismatch = StateHashCheck::new(Tick(2000), hash(7));
        assert_eq!(
            expected.compare(&tick_mismatch),
            StateHashComparison::TickMismatch {
                expected_tick: Tick(1000),
                actual_tick: Tick(2000)
            }
        );
        assert!(!expected.compare(&tick_mismatch).is_match());
    }

    #[test]
    fn find_first_divergence_reports_tick_and_hash_mismatch() {
        let expected = [
            StateHashCheck::new(Tick(1000), hash(1)),
            StateHashCheck::new(Tick(2000), hash(2)),
            StateHashCheck::new(Tick(3000), hash(3)),
        ];
        let actual = [
            StateHashCheck::new(Tick(1000), hash(1)),
            StateHashCheck::new(Tick(2000), hash(9)),
            StateHashCheck::new(Tick(3000), hash(3)),
        ];
        let divergence = find_first_divergence(&expected, &actual).expect("divergence");
        assert_eq!(divergence.tick, Tick(2000));
        assert_eq!(divergence.expected_hash, Some(hash(2)));
        assert_eq!(divergence.actual_hash, Some(hash(9)));
        assert!(divergence.is_hash_mismatch());
        assert_eq!(
            divergence.with_detail(2, Some(42), Some(7)),
            FirstDivergence {
                tick: Tick(2000),
                expected_hash: Some(hash(2)),
                actual_hash: Some(hash(9)),
                phase: Some(2),
                cell_id: Some(42),
                field_id: Some(7),
            }
        );

        assert_eq!(find_first_divergence(&expected, &expected), None);
        // Missing actual check is a divergence with expected hash only.
        let shorter = &actual[..1];
        let divergence = find_first_divergence(&expected, shorter).expect("missing check");
        assert_eq!(divergence.tick, Tick(2000));
        assert_eq!(divergence.expected_hash, Some(hash(2)));
        assert_eq!(divergence.actual_hash, None);
        assert!(!divergence.is_hash_mismatch());
        // Tick mismatch at the same index is reported.
        let shifted = [
            StateHashCheck::new(Tick(1000), hash(1)),
            StateHashCheck::new(Tick(2500), hash(2)),
        ];
        let divergence = find_first_divergence(&expected, &shifted).expect("tick mismatch");
        assert_eq!(divergence.tick, Tick(2000));
    }
}
