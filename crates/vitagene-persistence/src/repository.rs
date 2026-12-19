//! High-level checkpoint repository: atomic commit, verified load, listing,
//! tags/pins, branches and verification.
//!
//! Reference implementation is synchronous. Object bytes are durably
//! published to the CAS before the single SQLite catalog transaction updates
//! checkpoint/branch metadata and moves the branch head with compare-and-swap.
//! Failures leave the previously committed head untouched; unreferenced
//! objects may remain on disk for a future GC pass.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use vitagene_protocol::{
    BranchId, CheckpointId, CheckpointReason, Digest, EncodedSection, GenerationMetricsV1,
    JournalCursorV1, ManifestBuildParams, ManifestV1, ObjectKind, ProtocolError,
    SectionDescriptorV1, V1_SCHEMA_VERSION, V2_SCHEMA_VERSION, VersionRegistry, WorldId,
    WorldSnapshot, WorldSnapshotV2,
};

use crate::cas::{
    CasLimits, CasStore, DEFAULT_AUTOSAVE_COMPRESSION_LEVEL, DEFAULT_MANUAL_COMPRESSION_LEVEL,
    StoredHeader,
};
use crate::catalog::{
    CATALOG_FILENAME, Catalog, CheckpointStatus, CommitInput, CommitProvenance, ObjectRecord,
    validate_branch_name, validate_tag,
};
use crate::error::PersistenceError;
use crate::retention::{RepoLimits, enforce_hard_quota_after_write};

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

fn validate_commit_request_metadata(request: &CommitRequest) -> Result<(), PersistenceError> {
    if let Some(name) = &request.branch_name {
        validate_branch_name(name)?;
    }
    for tag in &request.tags {
        validate_tag(tag)?;
    }
    Ok(())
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
    pub missing_objects: Vec<Digest>,
    pub corrupt_objects: Vec<CorruptObject>,
    pub catalog_issues: Vec<String>,
    pub closure_issues: Vec<String>,
}

impl VerifyReport {
    pub fn is_ok(&self) -> bool {
        self.missing_objects.is_empty()
            && self.corrupt_objects.is_empty()
            && self.catalog_issues.is_empty()
            && self.closure_issues.is_empty()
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

impl WorldRepository {
    /// Open or initialize a world repository at `world_dir`.
    pub fn open(world_dir: impl AsRef<Path>) -> Result<Self, PersistenceError> {
        Self::open_with_limits(world_dir, CasLimits::default())
    }

    /// Open or initialize a world repository with explicit CAS limits.
    pub fn open_with_limits(
        world_dir: impl AsRef<Path>,
        limits: CasLimits,
    ) -> Result<Self, PersistenceError> {
        Self::open_with_config(world_dir, limits, RepoLimits::default())
    }

    /// Open or initialize a world repository with explicit CAS limits and
    /// repository soft/hard quota configuration.
    pub fn open_with_config(
        world_dir: impl AsRef<Path>,
        cas_limits: CasLimits,
        repo_limits: RepoLimits,
    ) -> Result<Self, PersistenceError> {
        let world_dir = world_dir.as_ref().to_path_buf();
        fs::create_dir_all(&world_dir).map_err(|e| PersistenceError::io(&world_dir, e))?;
        for sub in ["objects", "staging", "locks", "exports"] {
            let path = world_dir.join(sub);
            fs::create_dir_all(&path).map_err(|e| PersistenceError::io(&path, e))?;
        }
        let cas = CasStore::with_limits(&world_dir, cas_limits)?;
        let catalog = Catalog::open(&world_dir.join(CATALOG_FILENAME))?;
        Ok(Self {
            world_dir,
            cas,
            catalog,
            writer_lock: Mutex::new(()),
            repo_limits: Mutex::new(repo_limits),
        })
    }

    /// Open or initialize `root/worlds/<world-id-hex>/`.
    pub fn open_in_root(
        root: impl AsRef<Path>,
        world_id: WorldId,
    ) -> Result<Self, PersistenceError> {
        let dir = root.as_ref().join("worlds").join(world_id.to_hex());
        Self::open(dir)
    }

    pub fn world_dir(&self) -> &Path {
        &self.world_dir
    }

    pub fn cas(&self) -> &CasStore {
        &self.cas
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub(crate) fn writer_guard(&self) -> Result<std::sync::MutexGuard<'_, ()>, PersistenceError> {
        self.writer_lock
            .lock()
            .map_err(|_| PersistenceError::LockPoisoned)
    }

    /// Replace the repository soft/hard quota configuration.
    pub fn set_repo_limits(&self, limits: RepoLimits) -> Result<(), PersistenceError> {
        let mut guard = self
            .repo_limits
            .lock()
            .map_err(|_| PersistenceError::LockPoisoned)?;
        *guard = limits;
        Ok(())
    }

    /// Current repository soft/hard quota configuration.
    pub fn repo_limits(&self) -> Result<RepoLimits, PersistenceError> {
        let guard = self
            .repo_limits
            .lock()
            .map_err(|_| PersistenceError::LockPoisoned)?;
        Ok(*guard)
    }

    /// Commit a v1 snapshot as a new checkpoint.
    ///
    /// Encodes all sections, stores/reuses objects, stores the manifest object
    /// and performs the single catalog transaction with branch-head CAS.
    pub fn commit_snapshot(
        &self,
        snapshot: &WorldSnapshot,
        request: CommitRequest,
    ) -> Result<CheckpointId, PersistenceError> {
        validate_commit_request_metadata(&request)?;
        let sections = snapshot.encode_sections()?;
        let parent = request.parent_checkpoint_id.or(request.expected_head);
        let manifest_params = ManifestBuildParams {
            branch_id: request.branch_id,
            reasons: request.reasons.clone(),
            parent_checkpoint_id: parent,
            engine_build_id: request.engine_build_id.clone(),
            generation_metrics: request.generation_metrics.clone(),
            journal_cursor: request.journal_cursor,
        };
        let manifest = snapshot.build_manifest(&sections, manifest_params)?;
        self.commit_sections(
            snapshot.world_config.world_id,
            snapshot.world_config.schema_version,
            snapshot.scheduler.tick,
            &sections,
            manifest,
            request,
            VersionRegistry::V1,
            None,
        )
    }

    /// Commit a v2 snapshot as a new checkpoint.
    ///
    /// The manifest is `ManifestV1` with `snapshot_schema_version = 2`; its
    /// section descriptors reference v2 payloads (`schema_version = 2`) stored
    /// in the same CAS/catalog. Publication follows the same barrier ordering
    /// as v1: verified objects first, quota check, then one catalog transaction
    /// with branch-head CAS. On any failure the previous committed head stays
    /// intact and newly created unreferenced objects are rolled back.
    pub fn commit_snapshot_v2(
        &self,
        snapshot: &WorldSnapshotV2,
        request: CommitRequest,
    ) -> Result<CheckpointId, PersistenceError> {
        validate_commit_request_metadata(&request)?;
        let sections = snapshot.encode_sections()?;
        let parent = request.parent_checkpoint_id.or(request.expected_head);
        let manifest_params = ManifestBuildParams {
            branch_id: request.branch_id,
            reasons: request.reasons.clone(),
            parent_checkpoint_id: parent,
            engine_build_id: request.engine_build_id.clone(),
            generation_metrics: request.generation_metrics.clone(),
            journal_cursor: request.journal_cursor,
        };
        let manifest = snapshot.build_manifest(&sections, manifest_params)?;
        self.commit_sections(
            snapshot.world_config.world_id,
            V2_SCHEMA_VERSION,
            snapshot.scheduler.tick,
            &sections,
            manifest,
            request,
            VersionRegistry::V2,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn commit_sections(
        &self,
        world_id: WorldId,
        world_config_version: u16,
        tick: u64,
        sections: &[EncodedSection],
        manifest: ManifestV1,
        request: CommitRequest,
        registry: VersionRegistry,
        provenance: Option<CommitProvenance>,
    ) -> Result<CheckpointId, PersistenceError> {
        let _writer = self.writer_guard()?;
        let compression_level = request.resolved_compression_level();

        let mut object_records: Vec<ObjectRecord> = Vec::with_capacity(sections.len() + 1);
        let mut created_objects: Vec<Digest> = Vec::new();
        for section in sections {
            if !registry.is_supported(section.kind, section.schema_version) {
                rollback_created_objects(self, &created_objects);
                return Err(ProtocolError::UnsupportedSchemaVersion {
                    kind: section.kind,
                    version: section.schema_version,
                }
                .into());
            }
            let outcome = match self.cas.put_raw_v2(
                section.kind,
                section.schema_version,
                &section.canonical_payload,
                compression_level,
            ) {
                Ok(outcome) => outcome,
                Err(err) => {
                    rollback_created_objects(self, &created_objects);
                    return Err(err);
                }
            };
            if outcome.digest != section.object_digest {
                rollback_created_objects(self, &created_objects);
                return Err(ProtocolError::DigestMismatch {
                    expected: section.object_digest,
                    actual: outcome.digest,
                }
                .into());
            }
            if outcome.created {
                created_objects.push(outcome.digest);
            }
            object_records.push(ObjectRecord {
                digest: outcome.digest,
                kind: section.kind,
                schema_version: section.schema_version,
                raw_bytes: outcome.raw_bytes,
                stored_bytes: outcome.stored_bytes,
            });
        }

        let parent = request.parent_checkpoint_id.or(request.expected_head);
        let manifest_payload = manifest.encode_payload()?;
        let manifest_outcome = match self.cas.put_raw(
            ObjectKind::Manifest,
            V1_SCHEMA_VERSION,
            &manifest_payload,
            compression_level,
        ) {
            Ok(outcome) => outcome,
            Err(err) => {
                rollback_created_objects(self, &created_objects);
                return Err(err);
            }
        };
        if manifest_outcome.created {
            created_objects.push(manifest_outcome.digest);
        }
        let checkpoint_id = CheckpointId::from_digest(manifest_outcome.digest);
        let recomputed = manifest.checkpoint_id()?;
        if recomputed != checkpoint_id {
            rollback_created_objects(self, &created_objects);
            return Err(PersistenceError::ManifestDigestMismatch {
                expected: checkpoint_id,
                actual: recomputed,
            });
        }
        object_records.push(ObjectRecord {
            digest: manifest_outcome.digest,
            kind: ObjectKind::Manifest,
            schema_version: V1_SCHEMA_VERSION,
            raw_bytes: manifest_outcome.raw_bytes,
            stored_bytes: manifest_outcome.stored_bytes,
        });

        // Hard quota enforcement happens after object publication but before
        // the catalog transaction. On rejection, only objects newly created by
        // this attempt are rolled back; the previous committed head is intact.
        if let Err(err) = enforce_hard_quota_after_write(self, object_records.len() as u64) {
            rollback_created_objects(self, &created_objects);
            return Err(err);
        }

        let branch_name = request
            .branch_name
            .clone()
            .unwrap_or_else(|| format!("branch-{}", request.branch_id.to_hex()));
        let input = CommitInput {
            world_id,
            world_config_version,
            branch_id: request.branch_id,
            branch_name,
            expected_head: request.expected_head,
            checkpoint_id,
            parent_id: parent,
            tick,
            state_hash: manifest.state_hash,
            pinned: request.pinned,
            tags: request.tags.clone(),
            objects: object_records,
            created_at: request.created_at,
            provenance,
        };
        if let Err(err) = self.catalog.commit(&input) {
            rollback_created_objects(self, &created_objects);
            return Err(err);
        }
        Ok(checkpoint_id)
    }

    /// Load and fully verify a committed checkpoint snapshot.
    pub fn load_checkpoint(&self, id: CheckpointId) -> Result<WorldSnapshot, PersistenceError> {
        Ok(self.load_checkpoint_detailed(id)?.snapshot)
    }

    fn load_v1_sections(
        &self,
        manifest: &ManifestV1,
    ) -> Result<(WorldSnapshot, Vec<SectionDescriptorV1>), PersistenceError> {
        let mut payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = BTreeMap::new();
        let mut skipped = Vec::new();
        for desc in &manifest.sections {
            let kind = match desc.object_kind() {
                Ok(kind) => kind,
                Err(_) => {
                    if desc.required {
                        return Err(ProtocolError::UnknownRequiredSectionKind(desc.kind).into());
                    }
                    skipped.push(desc.clone());
                    continue;
                }
            };
            if let Err(err) = VersionRegistry::V1.check(kind, desc.schema_version) {
                if desc.required {
                    return Err(err.into());
                }
                skipped.push(desc.clone());
                continue;
            }
            if kind == ObjectKind::Manifest {
                return Err(ProtocolError::InvalidPayload(
                    "manifest kind is not allowed as a snapshot section".to_owned(),
                )
                .into());
            }
            let object = self
                .cas
                .get_checked(&desc.object_digest, kind, desc.schema_version)?;
            payloads.insert((desc.kind, desc.logical_key.clone()), object.payload);
        }
        let snapshot = WorldSnapshot::from_manifest_sections(manifest, &payloads)?;
        Ok((snapshot, skipped))
    }

    fn load_v2_sections(
        &self,
        manifest: &ManifestV1,
    ) -> Result<(WorldSnapshotV2, Vec<SectionDescriptorV1>), PersistenceError> {
        let mut payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = BTreeMap::new();
        let mut skipped = Vec::new();
        for desc in &manifest.sections {
            let kind = match desc.object_kind() {
                Ok(kind) => kind,
                Err(_) => {
                    if desc.required {
                        return Err(ProtocolError::UnknownRequiredSectionKind(desc.kind).into());
                    }
                    skipped.push(desc.clone());
                    continue;
                }
            };
            if kind == ObjectKind::Manifest {
                return Err(ProtocolError::InvalidPayload(
                    "manifest kind is not allowed as a snapshot section".to_owned(),
                )
                .into());
            }
            if let Err(err) = VersionRegistry::V2.check(kind, desc.schema_version) {
                if desc.required {
                    return Err(err.into());
                }
                skipped.push(desc.clone());
                continue;
            }
            if desc.schema_version != V2_SCHEMA_VERSION {
                if desc.required {
                    return Err(ProtocolError::UnsupportedSchemaVersion {
                        kind,
                        version: desc.schema_version,
                    }
                    .into());
                }
                skipped.push(desc.clone());
                continue;
            }
            let object = self
                .cas
                .get_checked(&desc.object_digest, kind, desc.schema_version)?;
            payloads.insert((desc.kind, desc.logical_key.clone()), object.payload);
        }
        let snapshot = WorldSnapshotV2::from_manifest_sections(manifest, &payloads)?;
        Ok((snapshot, skipped))
    }

    /// Load a checkpoint with its manifest and list of skipped optional
    /// sections. On any validation failure an error is returned and no
    /// repository state is changed.
    pub fn load_checkpoint_detailed(
        &self,
        id: CheckpointId,
    ) -> Result<LoadedCheckpoint, PersistenceError> {
        let row = self
            .catalog
            .checkpoint_row(id)?
            .ok_or(PersistenceError::CheckpointNotFound { id })?;
        if row.status != CheckpointStatus::Committed {
            return Err(PersistenceError::CheckpointPruned { id });
        }
        let manifest = self.read_manifest_object(id)?;
        self.check_manifest_against_row(&manifest, &row)?;
        if manifest.snapshot_schema_version != V1_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedSnapshotSchemaVersion(
                manifest.snapshot_schema_version,
            )
            .into());
        }
        let (snapshot, skipped_optional_sections) = self.load_v1_sections(&manifest)?;
        Ok(LoadedCheckpoint {
            id,
            manifest,
            snapshot,
            skipped_optional_sections,
        })
    }

    /// Load and fully verify a v2 checkpoint snapshot.
    pub fn load_checkpoint_v2(
        &self,
        id: CheckpointId,
    ) -> Result<WorldSnapshotV2, PersistenceError> {
        Ok(self.load_checkpoint_v2_detailed(id)?.snapshot)
    }

    /// Load a v2 checkpoint with manifest and skipped optional sections.
    pub fn load_checkpoint_v2_detailed(
        &self,
        id: CheckpointId,
    ) -> Result<LoadedCheckpointV2, PersistenceError> {
        let row = self
            .catalog
            .checkpoint_row(id)?
            .ok_or(PersistenceError::CheckpointNotFound { id })?;
        if row.status != CheckpointStatus::Committed {
            return Err(PersistenceError::CheckpointPruned { id });
        }
        let manifest = self.read_manifest_object(id)?;
        self.check_manifest_against_row(&manifest, &row)?;
        if manifest.snapshot_schema_version != V2_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedSnapshotSchemaVersion(
                manifest.snapshot_schema_version,
            )
            .into());
        }
        let (snapshot, skipped_optional_sections) = self.load_v2_sections(&manifest)?;
        Ok(LoadedCheckpointV2 {
            id,
            manifest,
            snapshot,
            skipped_optional_sections,
        })
    }

    /// Unified reader: selects the snapshot decoder exclusively from
    /// `ManifestV1.snapshot_schema_version` (v1 or v2). Unknown/future schema
    /// versions are rejected explicitly before any section payload is read;
    /// there is no "try v1 then v2" heuristic.
    pub fn load_checkpoint_unified(
        &self,
        id: CheckpointId,
    ) -> Result<LoadedCheckpointUnified, PersistenceError> {
        let row = self
            .catalog
            .checkpoint_row(id)?
            .ok_or(PersistenceError::CheckpointNotFound { id })?;
        if row.status != CheckpointStatus::Committed {
            return Err(PersistenceError::CheckpointPruned { id });
        }
        let manifest = self.read_manifest_object(id)?;
        self.check_manifest_against_row(&manifest, &row)?;
        match manifest.snapshot_schema_version {
            V1_SCHEMA_VERSION => {
                let (snapshot, skipped_optional_sections) = self.load_v1_sections(&manifest)?;
                Ok(LoadedCheckpointUnified {
                    id,
                    manifest,
                    snapshot: LoadedSnapshot::V1(Box::new(snapshot)),
                    skipped_optional_sections,
                })
            }
            V2_SCHEMA_VERSION => {
                let (snapshot, skipped_optional_sections) = self.load_v2_sections(&manifest)?;
                Ok(LoadedCheckpointUnified {
                    id,
                    manifest,
                    snapshot: LoadedSnapshot::V2(Box::new(snapshot)),
                    skipped_optional_sections,
                })
            }
            other => Err(ProtocolError::UnsupportedSnapshotSchemaVersion(other).into()),
        }
    }

    /// Load and verify a checkpoint manifest.
    pub fn load_manifest(&self, id: CheckpointId) -> Result<ManifestV1, PersistenceError> {
        let row = self
            .catalog
            .checkpoint_row(id)?
            .ok_or(PersistenceError::CheckpointNotFound { id })?;
        let manifest = self.read_manifest_object(id)?;
        self.check_manifest_against_row(&manifest, &row)?;
        Ok(manifest)
    }

    /// List checkpoints with catalog-level filters.
    pub fn list_checkpoints(
        &self,
        filter: &CheckpointFilter,
    ) -> Result<Vec<CheckpointSummary>, PersistenceError> {
        let rows = self.catalog.checkpoint_rows()?;
        let all_tags = self.catalog.all_tags()?;
        let mut out = Vec::new();
        for row in rows {
            if !filter.include_pruned && row.status != CheckpointStatus::Committed {
                continue;
            }
            if let Some(branch) = filter.branch_id
                && row.branch_id != branch
            {
                continue;
            }
            if let Some(min) = filter.tick_min
                && row.tick < min
            {
                continue;
            }
            if let Some(max) = filter.tick_max
                && row.tick > max
            {
                continue;
            }
            if let Some(pinned) = filter.pinned
                && row.pinned != pinned
            {
                continue;
            }
            let tags = all_tags.get(&row.id).cloned().unwrap_or_default();
            if let Some(tag) = &filter.tag
                && !tags.contains(tag)
            {
                continue;
            }
            let manifest = self.read_manifest_object(row.id)?;
            if let Some(reason) = filter.reason
                && !manifest.reasons.contains(&reason)
            {
                continue;
            }
            out.push(CheckpointSummary {
                id: row.id,
                world_id: row.world_id,
                branch_id: row.branch_id,
                parent_id: row.parent_id,
                tick: row.tick,
                created_at: row.created_at,
                state_hash: row.state_hash,
                status: row.status,
                pinned: row.pinned,
                tags,
                reasons: manifest.reasons,
            });
        }
        Ok(out)
    }

    /// Current head of a branch (`Ok(None)` if the branch exists with no head;
    /// `BranchNotFound` if the branch is unknown).
    pub fn branch_head(
        &self,
        branch_id: BranchId,
    ) -> Result<Option<CheckpointId>, PersistenceError> {
        let branch = self
            .catalog
            .branch_row(branch_id)?
            .ok_or(PersistenceError::BranchNotFound { branch_id })?;
        Ok(branch.head_checkpoint)
    }

    /// List all branches in the catalog.
    pub fn list_branches(&self) -> Result<Vec<BranchInfo>, PersistenceError> {
        self.catalog.branch_rows()
    }

    /// Create a named branch pointing at an existing checkpoint (or empty).
    /// When `head_checkpoint` is `Some`, both head and fork checkpoint point
    /// to it so later commits invalidate the old head via CAS.
    pub fn create_branch(
        &self,
        branch_id: BranchId,
        name: &str,
        head_checkpoint: Option<CheckpointId>,
    ) -> Result<(), PersistenceError> {
        let _writer = self.writer_guard()?;
        let world_id = self.catalog.world_id()?.ok_or_else(|| {
            PersistenceError::InvalidRequest(
                "cannot create a branch before the first commit registers the world".to_owned(),
            )
        })?;
        self.catalog
            .insert_branch(branch_id, world_id, name, head_checkpoint, head_checkpoint)
    }

    pub fn add_tag(&self, id: CheckpointId, tag: &str) -> Result<(), PersistenceError> {
        self.catalog.add_tag(id, tag)
    }

    /// Soft-delete (prune) a checkpoint after verifying it is not a branch
    /// head, fork checkpoint, or pinned. The checkpoint row/tags remain in the
    /// catalog with status `pruned`; its unreferenced objects become GC
    /// candidates after the next retention/GC pass.
    pub fn delete_checkpoint(&self, id: CheckpointId) -> Result<(), PersistenceError> {
        let _writer = self.writer_guard()?;
        self.catalog.prune_checkpoints(&[id])?;
        Ok(())
    }

    /// Alias for [`WorldRepository::delete_checkpoint`].
    pub fn prune_checkpoint(&self, id: CheckpointId) -> Result<(), PersistenceError> {
        self.delete_checkpoint(id)
    }

    /// Soft-delete several checkpoints atomically; refuses if any is pinned,
    /// a branch head, or a fork checkpoint.
    pub fn delete_checkpoints(
        &self,
        ids: &[CheckpointId],
    ) -> Result<Vec<CheckpointId>, PersistenceError> {
        let _writer = self.writer_guard()?;
        self.catalog.prune_checkpoints(ids)
    }

    pub fn remove_tag(&self, id: CheckpointId, tag: &str) -> Result<bool, PersistenceError> {
        self.catalog.remove_tag(id, tag)
    }

    pub fn list_tags(&self, id: CheckpointId) -> Result<Vec<String>, PersistenceError> {
        if self.catalog.checkpoint_row(id)?.is_none() {
            return Err(PersistenceError::CheckpointNotFound { id });
        }
        self.catalog.tags_for(id)
    }

    pub fn set_pinned(&self, id: CheckpointId, pinned: bool) -> Result<(), PersistenceError> {
        self.catalog.set_pinned(id, pinned)
    }

    pub fn is_pinned(&self, id: CheckpointId) -> Result<bool, PersistenceError> {
        let row = self
            .catalog
            .checkpoint_row(id)?
            .ok_or(PersistenceError::CheckpointNotFound { id })?;
        Ok(row.pinned)
    }

    /// Verify catalog and CAS objects.
    ///
    /// - `full = false` (quick): checks catalog integrity, object existence,
    ///   `.vgo` header/framing structural validity and metadata consistency
    ///   with the catalog without decompressing payloads.
    /// - `full = true`: additionally decompresses and verifies every payload
    ///   digest, decodes manifests, verifies state hashes, and checks manifest
    ///   descriptor closure against the objects table/CAS.
    pub fn verify(&self, full: bool) -> Result<VerifyReport, PersistenceError> {
        let mut catalog_issues = self.catalog.integrity_issues()?;
        let object_rows = self.catalog.object_rows()?;
        let checkpoint_objects = self.catalog.checkpoint_objects()?;
        let checkpoints = self.catalog.checkpoint_rows()?;

        let object_map: BTreeMap<Digest, crate::catalog::CatalogObjectRow> = object_rows
            .iter()
            .cloned()
            .map(|row| (row.digest, row))
            .collect();
        let checkpoint_ids: BTreeSet<CheckpointId> = checkpoints.iter().map(|cp| cp.id).collect();
        let mut closure_edges: BTreeSet<(CheckpointId, Digest)> = BTreeSet::new();
        for (cp_id, digest) in &checkpoint_objects {
            closure_edges.insert((*cp_id, *digest));
            if !checkpoint_ids.contains(cp_id) {
                catalog_issues.push(format!(
                    "checkpoint_objects references missing checkpoint {cp_id}"
                ));
            }
            if !object_map.contains_key(digest) {
                catalog_issues.push(format!(
                    "checkpoint_objects ({cp_id}, {digest}) references missing objects row"
                ));
            }
        }

        let mut missing: BTreeSet<Digest> = BTreeSet::new();
        let mut corrupt: BTreeMap<Digest, String> = BTreeMap::new();
        let mut closure_issues: Vec<String> = Vec::new();

        for row in &object_rows {
            let digest = row.digest;
            if !self.cas.object_exists(&digest) {
                missing.insert(digest);
                continue;
            }
            if full {
                match self.cas.get_checked(&digest, row.kind, row.schema_version) {
                    Ok(obj) => {
                        if obj.raw_bytes != row.raw_bytes || obj.stored_bytes != row.stored_bytes {
                            corrupt.insert(
                                digest,
                                format!(
                                    "catalog sizes raw={}/stored={} differ from object raw={}/stored={}",
                                    row.raw_bytes,
                                    row.stored_bytes,
                                    obj.raw_bytes,
                                    obj.stored_bytes
                                ),
                            );
                            continue;
                        }
                        if row.kind == ObjectKind::Manifest {
                            match ManifestV1::decode_payload(&obj.payload) {
                                Ok(manifest) => {
                                    let id = CheckpointId::from_digest(digest);
                                    match manifest.checkpoint_id() {
                                        Ok(computed) if computed == id => {}
                                        Ok(computed) => {
                                            corrupt.insert(
                                                digest,
                                                format!(
                                                    "manifest checkpoint id mismatch: computed {computed}"
                                                ),
                                            );
                                            continue;
                                        }
                                        Err(err) => {
                                            corrupt.insert(digest, err.to_string());
                                            continue;
                                        }
                                    }
                                    if let Err(err) = manifest.verify_state_hash() {
                                        corrupt.insert(digest, err.to_string());
                                        continue;
                                    }
                                }
                                Err(err) => {
                                    corrupt.insert(digest, err.to_string());
                                    continue;
                                }
                            }
                        }
                    }
                    Err(PersistenceError::ObjectNotFound { .. }) => {
                        missing.insert(digest);
                    }
                    Err(err) => {
                        corrupt.insert(digest, err.to_string());
                    }
                }
            } else {
                match self.cas.inspect_header(&digest) {
                    Ok(header) => {
                        if let Some(reason) = header_mismatch(
                            &header,
                            row.kind,
                            row.schema_version,
                            row.raw_bytes,
                            row.stored_bytes,
                        ) {
                            corrupt.insert(digest, reason);
                        }
                    }
                    Err(PersistenceError::ObjectNotFound { .. }) => {
                        missing.insert(digest);
                    }
                    Err(err) => {
                        corrupt.insert(digest, err.to_string());
                    }
                }
            }
        }

        for cp in &checkpoints {
            if cp.status != CheckpointStatus::Committed {
                continue;
            }
            let manifest_digest = cp.id.to_digest();
            if !closure_edges.contains(&(cp.id, manifest_digest)) {
                catalog_issues.push(format!(
                    "checkpoint {} has no checkpoint_objects edge to its manifest",
                    cp.id
                ));
            }
            if !full {
                continue;
            }
            let manifest_payload = match self.cas.get_checked(
                &manifest_digest,
                ObjectKind::Manifest,
                V1_SCHEMA_VERSION,
            ) {
                Ok(obj) => obj.payload,
                Err(_) => continue, // already reported in object pass
            };
            let manifest = match ManifestV1::decode_payload(&manifest_payload) {
                Ok(m) => m,
                Err(_) => continue, // already reported
            };
            if manifest.world_id != cp.world_id
                || manifest.branch_id != cp.branch_id
                || manifest.tick != cp.tick
            {
                closure_issues.push(format!(
                    "checkpoint {} manifest metadata disagrees with catalog",
                    cp.id
                ));
            }
            if manifest.state_hash != cp.state_hash {
                closure_issues.push(format!(
                    "checkpoint {} manifest state_hash disagrees with catalog",
                    cp.id
                ));
            }
            for desc in &manifest.sections {
                match desc.object_kind() {
                    Ok(kind) => {
                        if let Err(err) = VersionRegistry::V2.check(kind, desc.schema_version) {
                            if desc.required {
                                closure_issues.push(format!(
                                    "checkpoint {} requires unsupported section {} v{}: {err}",
                                    cp.id, desc.kind, desc.schema_version
                                ));
                            }
                            continue;
                        }
                        match object_map.get(&desc.object_digest) {
                            Some(obj) => {
                                if obj.kind != kind || obj.schema_version != desc.schema_version {
                                    closure_issues.push(format!(
                                        "checkpoint {} section {} v{} digest {} catalog metadata mismatch",
                                        cp.id, desc.kind, desc.schema_version, desc.object_digest
                                    ));
                                }
                            }
                            None => {
                                if self.cas.object_exists(&desc.object_digest) {
                                    catalog_issues.push(format!(
                                        "checkpoint {} references object {} missing from objects table",
                                        cp.id, desc.object_digest
                                    ));
                                } else {
                                    missing.insert(desc.object_digest);
                                }
                            }
                        }
                        if desc.required && !closure_edges.contains(&(cp.id, desc.object_digest)) {
                            closure_issues.push(format!(
                                "checkpoint {} missing checkpoint_objects edge for {}",
                                cp.id, desc.object_digest
                            ));
                        }
                    }
                    Err(_) => {
                        if desc.required {
                            closure_issues.push(format!(
                                "checkpoint {} requires unknown section kind {}",
                                cp.id, desc.kind
                            ));
                        }
                    }
                }
            }
        }

        // A branch head must reference an existing catalog checkpoint.
        for branch in self.catalog.branch_rows()? {
            if let Some(head) = branch.head_checkpoint
                && !checkpoint_ids.contains(&head)
            {
                catalog_issues.push(format!(
                    "branch {} head {} missing from checkpoints table",
                    branch.id, head
                ));
            }
        }

        Ok(VerifyReport {
            full,
            objects_checked: object_rows.len() as u64,
            checkpoints_checked: checkpoints.len() as u64,
            missing_objects: missing.into_iter().collect(),
            corrupt_objects: corrupt
                .into_iter()
                .map(|(digest, reason)| CorruptObject { digest, reason })
                .collect(),
            catalog_issues,
            closure_issues,
        })
    }

    /// Verify a single checkpoint: catalog status, manifest integrity, state
    /// hash and every reachable section object (presence, kind/schema, hash).
    /// Missing/corrupt objects are reported in the result rather than silently
    /// ignored; an unknown checkpoint id returns `CheckpointNotFound`.
    pub fn verify_checkpoint(
        &self,
        id: CheckpointId,
    ) -> Result<CheckpointHealth, PersistenceError> {
        let row = self
            .catalog
            .checkpoint_row(id)?
            .ok_or(PersistenceError::CheckpointNotFound { id })?;
        let mut issues: Vec<String> = Vec::new();
        if row.status != CheckpointStatus::Committed {
            issues.push("checkpoint is pruned".to_owned());
            let manifest_present = self.cas.object_exists(&id.to_digest());
            return Ok(CheckpointHealth {
                id,
                status: row.status,
                healthy: false,
                manifest_present,
                manifest_valid: false,
                objects_total: 0,
                objects_ok: 0,
                missing_objects: Vec::new(),
                corrupt_objects: Vec::new(),
                issues,
            });
        }

        let mut missing: BTreeSet<Digest> = BTreeSet::new();
        let mut corrupt: BTreeMap<Digest, String> = BTreeMap::new();
        let manifest_digest = id.to_digest();
        let mut manifest_present = false;
        let mut manifest_valid = false;
        let mut objects_total = 1u64;
        let mut objects_ok = 0u64;

        match self
            .cas
            .get_checked(&manifest_digest, ObjectKind::Manifest, V1_SCHEMA_VERSION)
        {
            Ok(object) => {
                manifest_present = true;
                match ManifestV1::decode_payload(&object.payload) {
                    Ok(manifest) => {
                        let mut identity_ok = true;
                        match manifest.checkpoint_id() {
                            Ok(computed) if computed == id => {}
                            Ok(computed) => {
                                issues.push(format!(
                                    "manifest checkpoint id mismatch: computed {computed}"
                                ));
                                identity_ok = false;
                            }
                            Err(err) => {
                                issues.push(format!("manifest checkpoint id error: {err}"));
                                identity_ok = false;
                            }
                        }
                        if let Err(err) = manifest.verify_state_hash() {
                            issues.push(format!("manifest state hash error: {err}"));
                            identity_ok = false;
                        }
                        if let Err(err) = self.check_manifest_against_row(&manifest, &row) {
                            issues.push(format!("manifest/catalog mismatch: {err}"));
                        }
                        if identity_ok {
                            manifest_valid = true;
                            objects_ok += 1;
                        }
                        let object_rows: BTreeMap<Digest, crate::catalog::CatalogObjectRow> = self
                            .catalog
                            .object_rows()?
                            .into_iter()
                            .map(|r| (r.digest, r))
                            .collect();
                        for desc in &manifest.sections {
                            let kind = match desc.object_kind() {
                                Ok(kind) => kind,
                                Err(err) => {
                                    if desc.required {
                                        issues.push(format!(
                                            "required section kind {} unsupported: {err}",
                                            desc.kind
                                        ));
                                    }
                                    continue;
                                }
                            };
                            if let Err(err) = VersionRegistry::V2.check(kind, desc.schema_version) {
                                if desc.required {
                                    issues.push(format!(
                                        "required section {} v{} unsupported: {err}",
                                        desc.kind, desc.schema_version
                                    ));
                                }
                                continue;
                            }
                            if kind == ObjectKind::Manifest {
                                issues.push(
                                    "manifest kind is not allowed as a snapshot section".to_owned(),
                                );
                                continue;
                            }
                            objects_total += 1;
                            let catalog_row = object_rows.get(&desc.object_digest);
                            if catalog_row.is_none() {
                                issues.push(format!(
                                    "section {} references object {} missing from objects table",
                                    desc.kind, desc.object_digest
                                ));
                            }
                            match self.cas.get_checked(
                                &desc.object_digest,
                                kind,
                                desc.schema_version,
                            ) {
                                Ok(obj) => {
                                    if let Some(catalog_row) = catalog_row {
                                        if catalog_row.kind != kind
                                            || catalog_row.schema_version != desc.schema_version
                                        {
                                            corrupt.insert(
                                                desc.object_digest,
                                                format!(
                                                    "catalog metadata {} v{} differs from section {} v{}",
                                                    catalog_row.kind,
                                                    catalog_row.schema_version,
                                                    kind,
                                                    desc.schema_version
                                                ),
                                            );
                                            continue;
                                        }
                                        if catalog_row.raw_bytes != obj.raw_bytes
                                            || catalog_row.stored_bytes != obj.stored_bytes
                                        {
                                            corrupt.insert(
                                                desc.object_digest,
                                                format!(
                                                    "catalog sizes raw={}/stored={} differ from object raw={}/stored={}",
                                                    catalog_row.raw_bytes,
                                                    catalog_row.stored_bytes,
                                                    obj.raw_bytes,
                                                    obj.stored_bytes
                                                ),
                                            );
                                            continue;
                                        }
                                    }
                                    objects_ok += 1;
                                }
                                Err(PersistenceError::ObjectNotFound { digest }) => {
                                    missing.insert(digest);
                                }
                                Err(PersistenceError::CorruptObject { digest, reason }) => {
                                    corrupt.insert(digest, reason);
                                }
                                Err(err) => {
                                    corrupt.insert(desc.object_digest, err.to_string());
                                }
                            }
                        }
                    }
                    Err(err) => {
                        issues.push(format!("manifest payload decode failed: {err}"));
                    }
                }
            }
            Err(PersistenceError::ObjectNotFound { .. }) => {
                missing.insert(manifest_digest);
                issues.push("manifest object is missing".to_owned());
            }
            Err(PersistenceError::CorruptObject { digest, reason }) => {
                corrupt.insert(digest, reason);
            }
            Err(err) => {
                corrupt.insert(manifest_digest, err.to_string());
            }
        }

        let healthy = row.status == CheckpointStatus::Committed
            && manifest_valid
            && missing.is_empty()
            && corrupt.is_empty()
            && issues.is_empty();
        Ok(CheckpointHealth {
            id,
            status: row.status,
            healthy,
            manifest_present,
            manifest_valid,
            objects_total,
            objects_ok,
            missing_objects: missing.into_iter().collect(),
            corrupt_objects: corrupt
                .into_iter()
                .map(|(digest, reason)| CorruptObject { digest, reason })
                .collect(),
            issues,
        })
    }

    fn read_manifest_object(&self, id: CheckpointId) -> Result<ManifestV1, PersistenceError> {
        let object =
            self.cas
                .get_checked(&id.to_digest(), ObjectKind::Manifest, V1_SCHEMA_VERSION)?;
        let manifest = ManifestV1::decode_payload(&object.payload)?;
        let computed = manifest.checkpoint_id()?;
        if computed != id {
            return Err(PersistenceError::ManifestDigestMismatch {
                expected: id,
                actual: computed,
            });
        }
        match manifest.verify_state_hash() {
            Ok(()) => {}
            Err(ProtocolError::DigestMismatch { expected, actual }) => {
                return Err(PersistenceError::StateHashMismatch { expected, actual });
            }
            Err(err) => return Err(err.into()),
        }
        Ok(manifest)
    }

    fn check_manifest_against_row(
        &self,
        manifest: &ManifestV1,
        row: &crate::catalog::CheckpointRow,
    ) -> Result<(), PersistenceError> {
        if manifest.world_id != row.world_id
            || manifest.branch_id != row.branch_id
            || manifest.tick != row.tick
        {
            return Err(PersistenceError::InvalidCatalogData(format!(
                "checkpoint {} manifest metadata disagrees with catalog row",
                row.id
            )));
        }
        if manifest.state_hash != row.state_hash {
            return Err(PersistenceError::StateHashMismatch {
                expected: row.state_hash,
                actual: manifest.state_hash,
            });
        }
        Ok(())
    }
}

/// Best-effort rollback of object files newly created by a failed commit or
/// import attempt. Only call under the writer lock and only for digests that
/// did not exist before the attempt (never catalog-referenced).
pub(crate) fn rollback_created_objects(repo: &WorldRepository, created: &[Digest]) {
    for digest in created {
        let path = repo.cas.object_path(digest);
        let _ = fs::remove_file(path);
    }
}

fn header_mismatch(
    header: &StoredHeader,
    kind: ObjectKind,
    schema_version: u16,
    raw_bytes: u64,
    stored_bytes: u64,
) -> Option<String> {
    if header.kind != kind || header.schema_version != schema_version {
        return Some(format!(
            "header kind {} v{} disagrees with catalog {} v{}",
            header.kind, header.schema_version, kind, schema_version
        ));
    }
    if header.uncompressed_length != raw_bytes {
        return Some(format!(
            "header uncompressed_length {} disagrees with catalog raw_bytes {raw_bytes}",
            header.uncompressed_length
        ));
    }
    if header.stored_bytes != stored_bytes {
        return Some(format!(
            "file stored_bytes {} disagrees with catalog stored_bytes {stored_bytes}",
            header.stored_bytes
        ));
    }
    None
}
