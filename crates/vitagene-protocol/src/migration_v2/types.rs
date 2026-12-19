use super::*;

/// Canonical v1 algorithm id/version meaning "PCG32 canonical stream state".
pub const V1_PCG32_ALGORITHM_ID: u16 = 1;
/// Canonical v1 PCG32 algorithm version.
pub const V1_PCG32_ALGORITHM_VERSION: u16 = 1;

/// One concrete reason a lossless v1->v2 migration cannot be performed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationIssue {
    pub field: String,
    pub detail: String,
}

impl MigrationIssue {
    pub fn new(field: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            detail: detail.into(),
        }
    }
}

impl fmt::Display for MigrationIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.field, self.detail)
    }
}

/// Typed migration failures.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MigrationError {
    /// A v1 field has no lossless v2 representation (or required policy
    /// configuration is missing/conflicting); nothing was migrated.
    #[error("lossless v1->v2 migration is impossible: {issues:?}")]
    LosslessImpossible { issues: Vec<MigrationIssue> },

    /// The supplied target v2 configuration is internally invalid or conflicts
    /// with v1 data that must be preserved.
    #[error("migration policy conflict: {0}")]
    PolicyConflict(String),

    /// The source checkpoint is not a valid self-consistent v1 snapshot.
    #[error("invalid v1 migration source: {0}")]
    InvalidSource(String),

    /// A protocol codec/validation error occurred while preparing the result.
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
}

/// One axis of compatibility between source and target representations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Compatibility {
    /// The migration preserves all authoritative fields structurally.
    Exact,
    /// Compatibility is not claimed; the reasons are listed.
    Changed { reasons: Vec<String> },
}

impl Compatibility {
    pub fn is_exact(&self) -> bool {
        matches!(self, Self::Exact)
    }

    pub fn reasons(&self) -> &[String] {
        match self {
            Self::Exact => &[],
            Self::Changed { reasons } => reasons,
        }
    }
}

/// Structural vs behavioural compatibility report for a migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationCompatibility {
    /// Whether every authoritative v1 field maps to a valid v2 field.
    pub structural: Compatibility,
    /// Whether continuation after migration is guaranteed behaviourally
    /// identical to the source ruleset/engine (never claimed by schema-only
    /// migration).
    pub behavioral: Compatibility,
}

impl MigrationCompatibility {
    pub fn structurally_compatible(&self) -> bool {
        self.structural.is_exact()
    }

    pub fn behaviorally_exact(&self) -> bool {
        self.behavioral.is_exact()
    }
}

/// Explicit policy for v1->v2 migration.
///
/// `target_config` supplies all v2-only world configuration values. Every
/// overlapping field must agree with the v1 world config (otherwise the
/// migration fails with [`MigrationError::PolicyConflict`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V1ToV2MigrationPolicy {
    pub target_config: WorldConfigV2,
    pub replay_segment_target_bytes: u64,
    pub replay_segment_max_bytes: u64,
}

impl V1ToV2MigrationPolicy {
    pub fn new(target_config: WorldConfigV2) -> Self {
        Self {
            target_config,
            replay_segment_target_bytes: 2 * 1024 * 1024,
            replay_segment_max_bytes: 4 * 1024 * 1024,
        }
    }
}

/// Successful lossless v1->v2 DTO migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V1ToV2MigrationResult {
    pub snapshot: WorldSnapshotV2,
    pub compatibility: MigrationCompatibility,
}
