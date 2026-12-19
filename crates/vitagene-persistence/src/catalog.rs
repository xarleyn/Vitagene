//! SQLite catalog for worlds, branches, checkpoints, tags and object metadata.
//!
//! Uses WAL journaling and `synchronous = FULL` for durable commits, with an
//! explicit `PRAGMA user_version` migration slot. Branch head updates are
//! compare-and-swap inside a single `IMMEDIATE` transaction.

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use vitagene_protocol::{BranchId, CheckpointId, Digest, ObjectKind, WorldId};

use crate::error::PersistenceError;

mod commit;
mod convert;
mod import;
mod lease;
mod mutate;
mod query;
mod schema;

pub use convert::validate_tag;
pub(crate) use convert::{unix_now, validate_branch_name};

/// Current catalog schema version stored in `PRAGMA user_version`.
///
/// v1 holds checkpoint/world/branch/object/lease tables. v2 is an additive
/// migration that adds the sidecar tables (agent audit/provenance, proposals,
/// approvals, durable idempotency, policy/capability grants, research
/// metadata and quota ledger) without touching `ManifestV1`, `state_hash`,
/// `ObjectKind 1..=14` or `.vgs`.
pub const CATALOG_SCHEMA_VERSION: i64 = 2;
/// Prior v1 catalog schema version (without sidecar tables).
pub const CATALOG_SCHEMA_VERSION_V1: i64 = 1;
/// Catalog file name inside a world directory.
pub const CATALOG_FILENAME: &str = "catalog.sqlite";

/// Checkpoint status stored in the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointStatus {
    Committed,
    Pruned,
}

impl CheckpointStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Committed => "committed",
            Self::Pruned => "pruned",
        }
    }

    pub fn parse(value: &str) -> Result<Self, PersistenceError> {
        match value {
            "committed" => Ok(Self::Committed),
            "pruned" => Ok(Self::Pruned),
            other => Err(PersistenceError::InvalidCatalogData(format!(
                "unknown checkpoint status {other:?}"
            ))),
        }
    }
}

/// Object metadata row in the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectRecord {
    pub digest: Digest,
    pub kind: ObjectKind,
    pub schema_version: u16,
    pub raw_bytes: u64,
    pub stored_bytes: u64,
}

/// Input for one atomic catalog commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInput {
    pub world_id: WorldId,
    pub world_config_version: u16,
    pub branch_id: BranchId,
    pub branch_name: String,
    pub expected_head: Option<CheckpointId>,
    pub checkpoint_id: CheckpointId,
    pub parent_id: Option<CheckpointId>,
    pub tick: u64,
    pub state_hash: Digest,
    pub pinned: bool,
    pub tags: Vec<String>,
    pub objects: Vec<ObjectRecord>,
    /// Optional wall-clock timestamp override (Unix seconds); defaults to the
    /// current clock when `None`.
    pub created_at: Option<i64>,
    /// Optional provenance sidecar record committed atomically with the
    /// checkpoint (used by explicit migrations).
    pub provenance: Option<CommitProvenance>,
}

/// Provenance sidecar record committed atomically with a checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitProvenance {
    pub context: crate::sidecar::SidecarContext,
    pub record: vitagene_protocol::sim_v2::ProvenanceRecordV1,
}

/// Stable identifier of a catalog lease (opaque lowercase hex string).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LeaseId(String);

impl LeaseId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn from_raw(value: impl Into<String>) -> Result<Self, PersistenceError> {
        let value = value.into();
        if value.is_empty() || value.len() > 64 {
            return Err(PersistenceError::InvalidRequest(format!(
                "lease id must be 1..=64 bytes, got {}",
                value.len()
            )));
        }
        if !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(PersistenceError::InvalidRequest(
                "lease id may only contain ASCII alphanumerics, '-' and '_'".to_owned(),
            ));
        }
        Ok(Self(value))
    }

    fn generate(owner: &str) -> Self {
        static LEASE_COUNTER: AtomicU64 = AtomicU64::new(1);
        let counter = LEASE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let now_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id();
        let preimage = format!("vitagene-lease-v1|{owner}|{now_nanos}|{pid}|{counter}");
        let hash = blake3::hash(preimage.as_bytes());
        let hex = &hash.to_hex()[..32];
        Self(hex.to_owned())
    }
}

impl fmt::Display for LeaseId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for LeaseId {
    type Err = PersistenceError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_raw(s)
    }
}

/// Active or expired repository lease row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    pub id: LeaseId,
    pub owner: String,
    pub expires_at: i64,
}

/// Collision policy for catalog registration during `.vgs` import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImportCollisionPolicy {
    /// Reject the import if the world, a branch, or any checkpoint already
    /// exists in the catalog.
    #[default]
    FailOnConflict,
    /// Accept identical existing rows (same world/branch/checkpoint identity
    /// and metadata) and skip them; reject conflicting metadata.
    SkipIdentical,
}

/// Policy for existing branch heads during `.vgs` import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImportHeadPolicy {
    /// Never modify an existing branch head (new branches still get their
    /// imported root as head). This is the default.
    #[default]
    NeverOverwrite,
    /// Set the head of an existing branch only when it is currently empty.
    FillEmpty,
    /// Explicitly overwrite the head of an existing branch with the imported
    /// branch root.
    ReplaceHead,
}

/// One checkpoint to register during catalog import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportCheckpointInput {
    pub id: CheckpointId,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub parent_id: Option<CheckpointId>,
    pub tick: u64,
    pub state_hash: Digest,
    pub objects: Vec<ObjectRecord>,
}

/// One branch to ensure during catalog import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportBranchInput {
    pub branch_id: BranchId,
    pub name: String,
    /// Head/root checkpoint to install under the import head policy.
    pub root_checkpoint: Option<CheckpointId>,
    /// Whether `fork_checkpoint` / `created_at` come from explicit container
    /// metadata (v2 `.vgs`) instead of the legacy v1 root-derived fallback.
    pub preserve_metadata: bool,
    pub fork_checkpoint: Option<CheckpointId>,
    pub created_at: Option<i64>,
}

/// Atomic catalog registration input for `.vgs` import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportCatalogInput {
    pub world_id: WorldId,
    pub world_config_version: u16,
    pub collision_policy: ImportCollisionPolicy,
    pub head_policy: ImportHeadPolicy,
    pub branches: Vec<ImportBranchInput>,
    pub checkpoints: Vec<ImportCheckpointInput>,
    pub created_at: Option<i64>,
}

/// Summary returned by atomic catalog import.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportCatalogSummary {
    pub branches_created: usize,
    pub branches_head_updated: usize,
    pub checkpoints_inserted: usize,
    pub checkpoints_skipped: usize,
}

/// Checkpoint row loaded from the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointRow {
    pub id: CheckpointId,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub parent_id: Option<CheckpointId>,
    pub tick: u64,
    pub created_at: i64,
    pub state_hash: Digest,
    pub status: CheckpointStatus,
    pub pinned: bool,
}

/// Branch row loaded from the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchRow {
    pub id: BranchId,
    pub world_id: WorldId,
    pub name: String,
    pub head_checkpoint: Option<CheckpointId>,
    pub fork_checkpoint: Option<CheckpointId>,
    pub created_at: i64,
}

/// Object row loaded from the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogObjectRow {
    pub digest: Digest,
    pub kind: ObjectKind,
    pub schema_version: u16,
    pub raw_bytes: u64,
    pub stored_bytes: u64,
}

/// Raw columns of an existing checkpoint row used during commit verification.
type ExistingCheckpointRow = (Vec<u8>, Vec<u8>, Option<Vec<u8>>, i64, Vec<u8>, String);

/// SQLite catalog handle (single connection guarded by a mutex).
pub struct Catalog {
    path: PathBuf,
    conn: Mutex<Connection>,
}

#[cfg(test)]
#[path = "../tests/unit/catalog.rs"]
mod tests;
