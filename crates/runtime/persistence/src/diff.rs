//! Read-only checkpoint and branch diff/compare engine.
//!
//! The engine loads both checkpoints through the unified v1/v2 reader,
//! verifies their manifests and CAS objects, and compares the decoded snapshot
//! DTOs field-by-field. It never mutates the catalog, CAS objects, branch heads
//! or checkpoint `state_hash` values.
//!
//! Entries are ordered deterministically by [`DiffKey`]. Summary counts are
//! always computed over the full collection; the detailed `entries` vector is
//! bounded by [`DiffOptions::offset`] and [`DiffOptions::limit`].

use std::fmt;

use vitagene_protocol::{BranchId, CheckpointId, Digest, WorldId};

mod common;
mod engine;
mod lca;
mod v1;
mod v2;

pub use common::{DEFAULT_DIFF_LIMIT, MAX_DIFF_LIMIT};

/// Alias for [`DEFAULT_DIFF_LIMIT`] used by UI/API adapters.
pub use common::DEFAULT_DIFF_LIMIT as DEFAULT_DIFF_PAGE_LIMIT;

/// Bounds and pagination for per-collection detail entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffOptions {
    /// Number of deterministic entries to skip per collection.
    pub offset: usize,
    /// Maximum number of entries to return per collection. Values above
    /// [`MAX_DIFF_LIMIT`] are clamped.
    pub limit: usize,
}

impl DiffOptions {
    pub const fn new(offset: usize, limit: usize) -> Self {
        Self { offset, limit }
    }

    pub const fn page(offset: usize, limit: usize) -> Self {
        Self::new(offset, limit)
    }

    /// Effective per-collection entry limit after clamping to `MAX_DIFF_LIMIT`.
    pub const fn effective_limit(self) -> usize {
        if self.limit > MAX_DIFF_LIMIT {
            MAX_DIFF_LIMIT
        } else {
            self.limit
        }
    }
}

impl Default for DiffOptions {
    fn default() -> Self {
        Self {
            offset: 0,
            limit: DEFAULT_DIFF_LIMIT,
        }
    }
}

/// Stable section/collection order used by every diff report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DiffCollection {
    WorldConfig,
    Scheduler,
    Cells,
    Vm,
    Bonds,
    Fields,
    Genomes,
    Rng,
    Lineage,
    Physics,
    Evolution,
    Replay,
    Analytics,
}

impl DiffCollection {
    pub const ALL: [Self; 13] = [
        Self::WorldConfig,
        Self::Scheduler,
        Self::Cells,
        Self::Vm,
        Self::Bonds,
        Self::Fields,
        Self::Genomes,
        Self::Rng,
        Self::Lineage,
        Self::Physics,
        Self::Evolution,
        Self::Replay,
        Self::Analytics,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WorldConfig => "world_config",
            Self::Scheduler => "scheduler",
            Self::Cells => "cells",
            Self::Vm => "vm",
            Self::Bonds => "bonds",
            Self::Fields => "fields",
            Self::Genomes => "genomes",
            Self::Rng => "rng",
            Self::Lineage => "lineage",
            Self::Physics => "physics",
            Self::Evolution => "evolution",
            Self::Replay => "replay",
            Self::Analytics => "analytics",
        }
    }
}

impl fmt::Display for DiffCollection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Deterministic identity of one diff entry.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DiffKey {
    /// A singleton section (or metadata that has no stable item id).
    Section,
    Cell(u64),
    VmState(u64),
    Bond(u64),
    Genome(u64),
    GenomeDigest(Digest),
    RngStream(u64),
    LineageEvent(u64),
    LineageSegment(u64),
    PhysicsBody(u64),
    PhysicsImpulse(u64),
    Organism(u64),
    Detector(u16),
    ReplayRecord(u64),
    ReplaySegment(u64),
    JournalSegment(u64),
    AnalyticsSegment(u64),
    FieldTile {
        field_id: u16,
        layer: u16,
        chunk_x: i32,
        chunk_y: i32,
    },
}

impl DiffKey {
    /// Stable human-readable label used by diagnostics and UI adapters.
    pub fn label(&self) -> String {
        match self {
            Self::Section => "section".to_owned(),
            Self::Cell(id) => format!("cell:{id}"),
            Self::VmState(id) => format!("vm:{id}"),
            Self::Bond(id) => format!("bond:{id}"),
            Self::Genome(id) => format!("genome:{id}"),
            Self::GenomeDigest(digest) => format!("genome_digest:{digest}"),
            Self::RngStream(id) => format!("rng_stream:{id}"),
            Self::LineageEvent(id) => format!("lineage_event:{id}"),
            Self::LineageSegment(id) => format!("lineage_segment:{id}"),
            Self::PhysicsBody(id) => format!("physics_body:{id}"),
            Self::PhysicsImpulse(id) => format!("physics_impulse:{id}"),
            Self::Organism(id) => format!("organism:{id}"),
            Self::Detector(id) => format!("detector:{id}"),
            Self::ReplayRecord(seq) => format!("replay_record:{seq}"),
            Self::ReplaySegment(index) => format!("replay_segment:{index}"),
            Self::JournalSegment(id) => format!("journal_segment:{id}"),
            Self::AnalyticsSegment(id) => format!("analytics_segment:{id}"),
            Self::FieldTile {
                field_id,
                layer,
                chunk_x,
                chunk_y,
            } => format!("field_tile:{field_id}:{layer}:{chunk_x}:{chunk_y}"),
        }
    }
}

/// Kind of change for one collection item or section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DiffChangeKind {
    Added,
    Removed,
    Modified,
}

impl DiffChangeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Removed => "removed",
            Self::Modified => "modified",
        }
    }
}

impl fmt::Display for DiffChangeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One changed field inside a modified entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldChange {
    pub field: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

impl FieldChange {
    pub fn modified(
        field: impl Into<String>,
        before: impl Into<String>,
        after: impl Into<String>,
    ) -> Self {
        Self {
            field: field.into(),
            before: Some(before.into()),
            after: Some(after.into()),
        }
    }

    pub fn added(field: impl Into<String>, after: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            before: None,
            after: Some(after.into()),
        }
    }

    pub fn removed(field: impl Into<String>, before: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            before: Some(before.into()),
            after: None,
        }
    }
}

/// One deterministic entry in a collection diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffEntry {
    pub key: DiffKey,
    pub change: DiffChangeKind,
    /// Field-level changes for `Modified` entries; empty for added/removed.
    pub fields: Vec<FieldChange>,
}

/// Bounded, paginated diff for one snapshot collection/section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionDiff {
    pub collection: DiffCollection,
    /// True when metadata or any item differs (independent of pagination).
    pub changed: bool,
    /// Collection-level metadata changes (allocators, versions, section
    /// headers). Not counted in `added`/`removed`/`modified`.
    pub metadata: Vec<FieldChange>,
    pub added: usize,
    pub removed: usize,
    pub modified: usize,
    /// Total item entries (`added + removed + modified`).
    pub total_entries: usize,
    /// Deterministic page of item entries for this collection.
    pub entries: Vec<DiffEntry>,
    pub offset: usize,
    pub limit: usize,
    /// True when more item entries exist after `entries`.
    pub has_more: bool,
}

impl CollectionDiff {
    pub fn is_changed(&self) -> bool {
        self.changed
    }

    pub fn is_empty(&self) -> bool {
        !self.changed
    }

    pub fn entry(&self, key: &DiffKey) -> Option<&DiffEntry> {
        self.entries.iter().find(|entry| &entry.key == key)
    }
}

/// Catalog/manifest identity of a compared checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointIdentity {
    pub checkpoint_id: CheckpointId,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub parent_id: Option<CheckpointId>,
    pub tick: u64,
    /// Catalog state hash (already checked against the verified manifest).
    pub state_hash: Digest,
    pub snapshot_schema_version: u16,
}

/// Availability of the common ancestor/divergence point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AncestorStatus {
    Available,
    Unavailable,
}

/// How the common ancestor was established.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AncestorSource {
    SameCheckpoint,
    ParentLinks,
    BranchForkMetadata,
}

/// Common-ancestor / divergence metadata for two checkpoints or branch heads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AncestorInfo {
    pub status: AncestorStatus,
    pub lca_checkpoint_id: Option<CheckpointId>,
    pub lca_tick: Option<u64>,
    pub lca_state_hash: Option<Digest>,
    pub lca_branch_id: Option<BranchId>,
    pub source: Option<AncestorSource>,
    pub left_is_ancestor_of_right: bool,
    pub right_is_ancestor_of_left: bool,
    /// True only when both sides have commits after the LCA.
    pub diverged: bool,
    pub left_distance_to_lca: Option<u32>,
    pub right_distance_to_lca: Option<u32>,
    pub left_branch_fork_checkpoint: Option<CheckpointId>,
    pub right_branch_fork_checkpoint: Option<CheckpointId>,
    /// Present when `status == Unavailable`.
    pub unavailable_reason: Option<String>,
}

impl AncestorInfo {
    pub fn is_available(&self) -> bool {
        self.status == AncestorStatus::Available
    }
}

/// Full checkpoint diff across every supported collection/section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointDiff {
    pub left: CheckpointIdentity,
    pub right: CheckpointIdentity,
    /// Informational only; equality is never inferred from hashes.
    pub state_hash_equal: bool,
    /// True when every decoded collection/section matched field-by-field.
    pub snapshots_equal: bool,
    pub ancestor: AncestorInfo,
    /// Always contains every collection in [`DiffCollection::ALL`] order.
    pub collections: Vec<CollectionDiff>,
    pub total_changes: usize,
}

impl CheckpointDiff {
    pub fn collection(&self, collection: DiffCollection) -> Option<&CollectionDiff> {
        self.collections
            .iter()
            .find(|diff| diff.collection == collection)
    }
}

/// Branch metadata plus its current head identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchIdentity {
    pub branch_id: BranchId,
    pub name: String,
    pub head_checkpoint_id: Option<CheckpointId>,
    pub fork_checkpoint_id: Option<CheckpointId>,
    pub head_tick: Option<u64>,
    pub head_state_hash: Option<Digest>,
}

/// Result of comparing two branch heads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchCompareReport {
    pub left_branch: BranchIdentity,
    pub right_branch: BranchIdentity,
    pub diff: CheckpointDiff,
}

impl BranchCompareReport {
    pub fn ancestor(&self) -> &AncestorInfo {
        &self.diff.ancestor
    }

    pub fn collection(&self, collection: DiffCollection) -> Option<&CollectionDiff> {
        self.diff.collection(collection)
    }
}
