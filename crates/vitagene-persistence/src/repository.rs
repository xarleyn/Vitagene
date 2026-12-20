//! High-level checkpoint repository: atomic commit, verified load, listing,
//! tags/pins, branches and verification.
//!
//! Reference implementation is synchronous. Object bytes are durably
//! published to the CAS before the single SQLite catalog transaction updates
//! checkpoint/branch metadata and moves the branch head with compare-and-swap.
//! Failures leave the previously committed head untouched; unreferenced
//! objects may remain on disk for a future GC pass.

use std::path::PathBuf;
use std::sync::Mutex;

use vitagene_protocol::{
    BranchId, CheckpointId, CheckpointReason, Digest, GenerationMetricsV1, JournalCursorV1,
    ManifestV1, SectionDescriptorV1, V1_SCHEMA_VERSION, V2_SCHEMA_VERSION, WorldId, WorldSnapshot,
    WorldSnapshotV2,
};

use crate::cas::{CasStore, DEFAULT_AUTOSAVE_COMPRESSION_LEVEL, DEFAULT_MANUAL_COMPRESSION_LEVEL};
use crate::catalog::{Catalog, CheckpointStatus};
use crate::retention::RepoLimits;

pub use crate::catalog::BranchRow as BranchInfo;
pub use crate::catalog::CheckpointStatus as CheckpointState;

/// Request parameters for committing a snapshot checkpoint.
#[derive(Debug, Clone)]
pub struct CommitRequest {
    pub branch_id: BranchId,
    pub branch_name: Option<String>,
    /// Expected current head of the branch (CAS precondition).
    pub expected_head: Option<CheckpointId>,
    pub reasons: Vec<CheckpointReason>,
    /// Explicit parent link; defaults to `expected_head` when `None`.
    pub parent_checkpoint_id: Option<CheckpointId>,
    pub engine_build_id: String,
    pub generation_metrics: GenerationMetricsV1,
    pub journal_cursor: JournalCursorV1,
    pub pinned: bool,
    pub tags: Vec<String>,
    /// Override Zstd compression level (1..=22). Defaults to 6, or 3 for
    /// autosave-only commits.
    pub compression_level: Option<i32>,
    /// Optional wall-clock override for catalog `created_at` (Unix seconds).
    /// Used by deterministic retention tests; defaults to the current clock.
    pub created_at: Option<i64>,
}

impl CommitRequest {
    /// Manual save request (pinned by default).
    pub fn manual(
        branch_id: BranchId,
        expected_head: Option<CheckpointId>,
        engine_build_id: impl Into<String>,
    ) -> Self {
        Self {
            branch_id,
            branch_name: None,
            expected_head,
            reasons: vec![CheckpointReason::Manual],
            parent_checkpoint_id: None,
            engine_build_id: engine_build_id.into(),
            generation_metrics: GenerationMetricsV1::default(),
            journal_cursor: JournalCursorV1::default(),
            pinned: true,
            tags: Vec::new(),
            compression_level: None,
            created_at: None,
        }
    }

    /// Autosave request (not pinned, autosave compression level).
    pub fn autosave(
        branch_id: BranchId,
        expected_head: Option<CheckpointId>,
        engine_build_id: impl Into<String>,
    ) -> Self {
        Self {
            reasons: vec![CheckpointReason::Autosave],
            pinned: false,
            ..Self::manual(branch_id, expected_head, engine_build_id)
        }
    }

    pub fn with_reasons(mut self, reasons: Vec<CheckpointReason>) -> Self {
        self.reasons = reasons;
        self
    }

    pub fn with_parent(mut self, parent: Option<CheckpointId>) -> Self {
        self.parent_checkpoint_id = parent;
        self
    }

    pub fn with_pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    pub fn with_tags(mut self, tags: Vec<String>) -> Self {
        self.tags = tags;
        self
    }

    pub fn with_branch_name(mut self, name: impl Into<String>) -> Self {
        self.branch_name = Some(name.into());
        self
    }

    pub fn with_compression_level(mut self, level: i32) -> Self {
        self.compression_level = Some(level);
        self
    }

    pub fn with_generation_metrics(mut self, metrics: GenerationMetricsV1) -> Self {
        self.generation_metrics = metrics;
        self
    }

    pub fn with_journal_cursor(mut self, cursor: JournalCursorV1) -> Self {
        self.journal_cursor = cursor;
        self
    }

    /// Override the catalog `created_at` timestamp (Unix seconds). Intended
    /// for deterministic tests and replay imports.
    pub fn with_created_at_unix(mut self, created_at: i64) -> Self {
        self.created_at = Some(created_at);
        self
    }

    fn resolved_compression_level(&self) -> i32 {
        if let Some(level) = self.compression_level {
            return level;
        }
        if self.reasons.contains(&CheckpointReason::Autosave)
            && !self.reasons.contains(&CheckpointReason::Manual)
        {
            DEFAULT_AUTOSAVE_COMPRESSION_LEVEL
        } else {
            DEFAULT_MANUAL_COMPRESSION_LEVEL
        }
    }
}

/// Result of a successful restore/load, including any skipped optional
/// sections that this build did not understand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedCheckpoint {
    pub id: CheckpointId,
    pub manifest: ManifestV1,
    pub snapshot: WorldSnapshot,
    pub skipped_optional_sections: Vec<SectionDescriptorV1>,
}

/// Result of loading a v2 checkpoint snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedCheckpointV2 {
    pub id: CheckpointId,
    pub manifest: ManifestV1,
    pub snapshot: WorldSnapshotV2,
    pub skipped_optional_sections: Vec<SectionDescriptorV1>,
}

impl LoadedCheckpointV2 {
    /// Computes the placement-independent logical `StateRootHash` v2 for the
    /// loaded v2 snapshot (ADR-0022). Legacy v1 `state_hash` is unchanged.
    pub fn state_root_v2(
        &self,
    ) -> Result<vitagene_protocol::StateRootV2, vitagene_protocol::StateRootV2Error> {
        self.snapshot.state_root_v2()
    }
}

/// Snapshot payload selected by the manifest's explicit snapshot schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadedSnapshot {
    V1(Box<WorldSnapshot>),
    V2(Box<WorldSnapshotV2>),
}

/// Result of the unified reader that dispatches solely on
/// `ManifestV1.snapshot_schema_version` (no try-both fallback).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedCheckpointUnified {
    pub id: CheckpointId,
    pub manifest: ManifestV1,
    pub snapshot: LoadedSnapshot,
    pub skipped_optional_sections: Vec<SectionDescriptorV1>,
}

impl LoadedCheckpointUnified {
    pub fn schema_version(&self) -> u16 {
        match &self.snapshot {
            LoadedSnapshot::V1(_) => V1_SCHEMA_VERSION,
            LoadedSnapshot::V2(_) => V2_SCHEMA_VERSION,
        }
    }

    pub fn as_v1(&self) -> Option<&WorldSnapshot> {
        match &self.snapshot {
            LoadedSnapshot::V1(snapshot) => Some(snapshot.as_ref()),
            LoadedSnapshot::V2(_) => None,
        }
    }

    pub fn as_v2(&self) -> Option<&WorldSnapshotV2> {
        match &self.snapshot {
            LoadedSnapshot::V1(_) => None,
            LoadedSnapshot::V2(snapshot) => Some(snapshot.as_ref()),
        }
    }
}

/// Filter for `list_checkpoints`.
#[derive(Debug, Clone, Default)]
pub struct CheckpointFilter {
    pub branch_id: Option<BranchId>,
    pub tick_min: Option<u64>,
    pub tick_max: Option<u64>,
    pub pinned: Option<bool>,
    pub tag: Option<String>,
    pub reason: Option<CheckpointReason>,
    /// Include pruned checkpoints (default false).
    pub include_pruned: bool,
}

/// Catalog-level checkpoint summary returned by listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointSummary {
    pub id: CheckpointId,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub parent_id: Option<CheckpointId>,
    pub tick: u64,
    pub created_at: i64,
    pub state_hash: Digest,
    pub status: CheckpointStatus,
    pub pinned: bool,
    pub tags: Vec<String>,
    pub reasons: Vec<CheckpointReason>,
}

/// Corrupt object reported by verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorruptObject {
    pub digest: Digest,
    pub reason: String,
}

/// Per-checkpoint health report returned by [`WorldRepository::verify_checkpoint`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointHealth {
    pub id: CheckpointId,
    pub status: CheckpointStatus,
    pub healthy: bool,
    pub manifest_present: bool,
    pub manifest_valid: bool,
    pub objects_total: u64,
    pub objects_ok: u64,
    pub missing_objects: Vec<Digest>,
    pub corrupt_objects: Vec<CorruptObject>,
    pub issues: Vec<String>,
}

/// Result of `verify(quick | full)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    pub full: bool,
    pub objects_checked: u64,
    pub checkpoints_checked: u64,
    /// Number of section objects decoded while deep-verifying snapshots
    /// (zero for quick verify).
    pub sections_checked: u64,
    pub missing_objects: Vec<Digest>,
    pub corrupt_objects: Vec<CorruptObject>,
    pub catalog_issues: Vec<String>,
    pub closure_issues: Vec<String>,
    /// Deep snapshot issues: validly-hashed section payloads that failed
    /// decoding or snapshot/manifest invariant checks (distinct from CAS object
    /// hash/decompression corruption reported in `corrupt_objects`).
    pub snapshot_issues: Vec<String>,
}

impl VerifyReport {
    pub fn is_ok(&self) -> bool {
        self.missing_objects.is_empty()
            && self.corrupt_objects.is_empty()
            && self.catalog_issues.is_empty()
            && self.closure_issues.is_empty()
            && self.snapshot_issues.is_empty()
    }
}

/// Local persistent world repository (`worlds/<world-id>/` layout).
pub struct WorldRepository {
    pub(crate) world_dir: PathBuf,
    pub(crate) cas: CasStore,
    pub(crate) catalog: Catalog,
    pub(crate) writer_lock: Mutex<()>,
    pub(crate) repo_limits: Mutex<RepoLimits>,
}

mod commit;
mod helpers;
mod intervention;
mod load;
mod manage;
mod open;
mod verify;

pub(crate) use helpers::rollback_created_objects;
pub use intervention::{InterventionCommit, InterventionCommitOutcome, InterventionSnapshot};

#[cfg(test)]
#[path = "../tests/unit/repository_publication.rs"]
mod publication_tests;
