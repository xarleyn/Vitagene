//! Portable `.vgs` container writer/reader with full validation and
//! atomic catalog import/registration.
//!
//! Export resolves the closure of the requested root checkpoints (manifest +
//! all section descriptor objects), writes every `.vgo` envelope exactly once,
//! appends the `VGIX` index and `VGSEND01` footer via a temp sibling + sync +
//! atomic rename. The reader validates header/footer/index digests,
//! non-overlapping bounded record ranges, each `.vgo` envelope, root
//! manifests, state hashes, dependency closure and decompressed-size limits.

use std::collections::BTreeMap;
use std::path::PathBuf;

use vitagene_protocol::vgs::{VgsBranchMetadata, VgsHeader, VgsIndexEntry, VgsLimits};
use vitagene_protocol::{CheckpointId, Digest, ObjectKind, WorldId};

use crate::cas::DEFAULT_MANUAL_COMPRESSION_LEVEL;

pub use crate::catalog::{ImportCollisionPolicy, ImportHeadPolicy};

mod export;
mod import;
mod read;

pub use export::{export_vgs, export_vgs_v2, export_vgs_with_container};
pub use import::import_vgs;
pub use read::{read_vgs_bytes, read_vgs_file, read_vgs_v1_bytes, read_vgs_v1_file};

/// Options for importing/registering a validated `.vgs` into a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsImportOptions {
    /// Duplicate world/branch/checkpoint collision policy.
    pub collision_policy: ImportCollisionPolicy,
    /// Whether existing branch heads may be changed (default: never).
    pub head_policy: ImportHeadPolicy,
    /// Zstd level used when writing new objects into the CAS.
    pub compression_level: i32,
    /// Container validation limits.
    pub limits: VgsLimits,
    /// Optional catalog `created_at` override (Unix seconds).
    pub created_at: Option<i64>,
}

impl Default for VgsImportOptions {
    fn default() -> Self {
        Self {
            collision_policy: ImportCollisionPolicy::FailOnConflict,
            head_policy: ImportHeadPolicy::NeverOverwrite,
            compression_level: DEFAULT_MANUAL_COMPRESSION_LEVEL,
            limits: VgsLimits::default(),
            created_at: None,
        }
    }
}

impl VgsImportOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_collision_policy(mut self, policy: ImportCollisionPolicy) -> Self {
        self.collision_policy = policy;
        self
    }

    pub fn with_head_policy(mut self, policy: ImportHeadPolicy) -> Self {
        self.head_policy = policy;
        self
    }

    pub fn with_compression_level(mut self, level: i32) -> Self {
        self.compression_level = level;
        self
    }

    pub fn with_limits(mut self, limits: VgsLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn with_created_at_unix(mut self, created_at: i64) -> Self {
        self.created_at = Some(created_at);
        self
    }
}

/// Summary of a successful `.vgs` catalog import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsImportSummary {
    pub world_id: WorldId,
    pub root_count: usize,
    pub checkpoint_ids: Vec<CheckpointId>,
    pub checkpoints_inserted: usize,
    pub checkpoints_skipped: usize,
    pub branches_created: usize,
    pub branches_head_updated: usize,
    pub objects_total: usize,
    pub objects_created: usize,
    pub container_bytes: u64,
}

/// Summary of a successful `.vgs` export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsExportSummary {
    pub output: PathBuf,
    pub root_count: usize,
    pub object_count: usize,
    pub total_bytes: u64,
    pub index_length: u64,
    pub decompressed_bytes: u64,
}

/// One validated object from a `.vgs` container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsObject {
    pub digest: Digest,
    pub kind: ObjectKind,
    pub schema_version: u16,
    pub raw_bytes: u64,
    pub stored_bytes: u64,
    pub payload: Vec<u8>,
}

/// Portable container generation for export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VgsContainerVersion {
    /// Legacy v1 container (major 1, VGIX v1, v1 snapshots only; frozen bytes).
    #[default]
    V1,
    /// Portable v2 container (major 2, VGIX v2 with branch metadata; v1/v2
    /// snapshot roots selected by manifest `snapshot_schema_version`).
    V2,
}

/// Fully validated portable container contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedVgs {
    pub header: VgsHeader,
    pub roots: Vec<Digest>,
    pub entries: Vec<VgsIndexEntry>,
    /// Branch metadata (empty for v1 containers; sorted for v2 containers).
    pub branches: Vec<VgsBranchMetadata>,
    pub objects: BTreeMap<Digest, VgsObject>,
    pub container_bytes: u64,
}

/// Summary of storing validated container objects into a CAS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VgsCasImportSummary {
    pub objects_total: usize,
    pub objects_created: usize,
}
