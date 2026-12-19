//! Sidecar v2 / research-artifact archive for canonical leaderboard snapshots.
//!
//! This module is a thin archival layer over [`ResearchArtifactStore`] and the
//! sidecar v2 research metadata tables. Snapshot bytes live in the
//! content-addressed `research_artifacts/objects/...` store; SQLite stores only
//! bounded metadata, hashes, pin/expiry flags and the job/artifact links. No
//! snapshot is written into checkpoints, `.vgo`/`.vgs`, `ObjectKind` or
//! `state_hash`.
//!
//! Pinned snapshots use the existing pin-aware research prune: expired pinned
//! metadata and the content-addressed blobs it references survive pruning,
//! while expired unpinned unique blobs are removed and their quota refunded.
//! Quota enforcement remains bounded and never deletes pinned data; new writes
//! fail with the existing typed `SidecarQuotaExceeded` error.

use vitagene_protocol::leaderboard_archive::{
    LEADERBOARD_SNAPSHOT_SCHEMA, LEADERBOARD_SNAPSHOT_SCHEMA_VERSION, LeaderboardSnapshotV1,
};
use vitagene_protocol::{Digest, ProtocolError};

use crate::catalog::Catalog;
use crate::error::PersistenceError;
use crate::research_store::{
    ResearchArtifactPruneReport, ResearchArtifactStore, StoredResearchArtifact,
};
use crate::sidecar::{
    QuotaAccount, ResearchArtifact, ResearchJob, SIDECAR_MAX_ID_TEXT_BYTES, SidecarContext,
    validate_metadata_text,
};

/// Sidecar job label used by the archive publisher.
pub const LEADERBOARD_ARCHIVE_JOB_LABEL: &str = "leaderboard-archive";
/// Sidecar job state used by the archive publisher.
pub const LEADERBOARD_ARCHIVE_JOB_STATE: &str = "archived";
/// Sidecar artifact label for canonical leaderboard snapshot artifacts.
pub const LEADERBOARD_SNAPSHOT_LABEL: &str = "leaderboard-snapshot";
/// Media type for canonical leaderboard snapshot JSON artifacts.
pub const LEADERBOARD_SNAPSHOT_MEDIA_TYPE: &str =
    "application/vnd.vitagene.leaderboard-snapshot.v1+json";

/// Request metadata for publishing/importing one snapshot artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishLeaderboardSnapshot {
    pub job_id: String,
    pub artifact_id: String,
    pub context: SidecarContext,
    /// Pinned artifacts survive expiry pruning and quota pressure.
    pub pinned: bool,
    pub expires_at_tick: Option<u64>,
}

impl PublishLeaderboardSnapshot {
    pub fn new(
        job_id: impl Into<String>,
        artifact_id: impl Into<String>,
        context: SidecarContext,
    ) -> Self {
        Self {
            job_id: job_id.into(),
            artifact_id: artifact_id.into(),
            context,
            pinned: true,
            expires_at_tick: None,
        }
    }

    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    pub fn expires_at_tick(mut self, expires_at_tick: Option<u64>) -> Self {
        self.expires_at_tick = expires_at_tick;
        self
    }
}

/// Result of publishing/importing one snapshot artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedLeaderboardSnapshot {
    pub metadata: ResearchArtifact,
    /// Digest carried by the canonical snapshot body.
    pub snapshot_digest: Digest,
    /// BLAKE3 digest of the exact canonical JSON artifact bytes.
    pub artifact_digest: Digest,
    pub raw_bytes: u64,
    pub created_object: bool,
    pub deduplicated: bool,
    pub quota: QuotaAccount,
}

/// Loaded and verified snapshot plus its sidecar metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedLeaderboardSnapshot {
    pub metadata: ResearchArtifact,
    pub snapshot: LeaderboardSnapshotV1,
    pub canonical_json: String,
    pub artifact_digest: Digest,
    pub snapshot_digest: Digest,
}

/// One invalid artifact found during archive-wide verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaderboardArtifactIssue {
    pub artifact_id: String,
    pub code: &'static str,
    pub message: String,
}

/// Verification summary for all snapshot artifacts in one catalog.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LeaderboardArchiveVerification {
    pub artifacts_referenced: u64,
    pub valid_artifacts: u64,
    pub invalid_artifacts: Vec<LeaderboardArtifactIssue>,
    pub missing_objects: Vec<Digest>,
    pub corrupt_objects: Vec<(Digest, String)>,
}

impl LeaderboardArchiveVerification {
    pub fn is_ok(&self) -> bool {
        self.invalid_artifacts.is_empty()
            && self.missing_objects.is_empty()
            && self.corrupt_objects.is_empty()
    }
}

/// Leaderboard archive facade over the existing research artifact store.
#[derive(Debug, Clone)]
pub struct LeaderboardArchive {
    store: ResearchArtifactStore,
}

impl LeaderboardArchive {
    /// Open or create the archive rooted at `root_dir`.
    pub fn open(root_dir: impl AsRef<std::path::Path>) -> Result<Self, PersistenceError> {
        Ok(Self {
            store: ResearchArtifactStore::open(root_dir)?,
        })
    }

    /// Open an existing archive root without creating directories (read-only).
    pub fn open_existing(root_dir: impl AsRef<std::path::Path>) -> Result<Self, PersistenceError> {
        Ok(Self {
            store: ResearchArtifactStore::open_existing(root_dir)?,
        })
    }

    /// Wrap an explicitly configured store.
    pub fn from_store(store: ResearchArtifactStore) -> Self {
        Self { store }
    }

    pub fn store(&self) -> &ResearchArtifactStore {
        &self.store
    }

    /// Publish a validated snapshot as a pinned/expiring research artifact.
    ///
    /// Publishing is idempotent for an existing `artifact_id` whose stored
    /// content hash and byte size match the canonical snapshot bytes; a
    /// conflicting reuse of the id yields `SidecarConflict`.
    pub fn publish_snapshot(
        &self,
        catalog: &Catalog,
        snapshot: &LeaderboardSnapshotV1,
        request: &PublishLeaderboardSnapshot,
    ) -> Result<PublishedLeaderboardSnapshot, PersistenceError> {
        snapshot.validate().map_err(PersistenceError::from)?;
        let canonical_json = snapshot
            .to_canonical_json()
            .map_err(PersistenceError::from)?;
        let bytes = canonical_json.as_bytes();
        let raw_bytes = u64::try_from(bytes.len())
            .map_err(|_| PersistenceError::ValueOutOfRange("leaderboard snapshot bytes"))?;
        let artifact_digest = Digest::from_bytes(*blake3::hash(bytes).as_bytes());
        let snapshot_digest = Digest::from_hex(&snapshot.digest)?;
        validate_metadata_text(
            &request.job_id,
            "leaderboard.snapshot.job_id",
            SIDECAR_MAX_ID_TEXT_BYTES,
        )?;
        validate_metadata_text(
            &request.artifact_id,
            "leaderboard.snapshot.artifact_id",
            SIDECAR_MAX_ID_TEXT_BYTES,
        )?;
        request.context.validate()?;
        if request.context.world_id != snapshot.world_id
            || request.context.branch_id != snapshot.branch_id
        {
            return Err(PersistenceError::SidecarConflict {
                kind: "research_artifact",
                id: request.artifact_id.clone(),
                reason: "artifact context world/branch does not match the leaderboard snapshot"
                    .to_owned(),
            });
        }

        // Idempotent replay of the same artifact id/content.
        match catalog.get_research_artifact(&request.artifact_id) {
            Ok(existing) => {
                if existing.content_hash != artifact_digest || existing.size_bytes != raw_bytes {
                    return Err(PersistenceError::SidecarConflict {
                        kind: "research_artifact",
                        id: request.artifact_id.clone(),
                        reason: "artifact id already exists with different content".to_owned(),
                    });
                }
                // Ensure the referenced blob is still present and intact.
                self.store.verify_object(&artifact_digest)?;
                let quota = self.store.quota_account(catalog)?;
                return Ok(PublishedLeaderboardSnapshot {
                    metadata: existing,
                    snapshot_digest,
                    artifact_digest,
                    raw_bytes,
                    created_object: false,
                    deduplicated: true,
                    quota,
                });
            }
            Err(PersistenceError::SidecarNotFound { .. }) => {}
            Err(error) => return Err(error),
        }

        let mut created_job = false;
        match catalog.get_research_job(&request.job_id) {
            Ok(job) => {
                if job.context.world_id != request.context.world_id
                    || job.context.branch_id != request.context.branch_id
                {
                    return Err(PersistenceError::SidecarConflict {
                        kind: "research_artifact",
                        id: request.artifact_id.clone(),
                        reason: "research job world/branch does not match artifact context"
                            .to_owned(),
                    });
                }
            }
            Err(PersistenceError::SidecarNotFound { .. }) => {
                catalog.put_research_job(&ResearchJob {
                    job_id: request.job_id.clone(),
                    context: request.context.clone(),
                    label: LEADERBOARD_ARCHIVE_JOB_LABEL.to_owned(),
                    state: LEADERBOARD_ARCHIVE_JOB_STATE.to_owned(),
                    pinned: request.pinned,
                    expires_at_tick: request.expires_at_tick,
                    created_at: 0,
                })?;
                created_job = true;
            }
            Err(error) => return Err(error),
        }

        let artifact = ResearchArtifact {
            artifact_id: request.artifact_id.clone(),
            job_id: request.job_id.clone(),
            context: request.context.clone(),
            label: LEADERBOARD_SNAPSHOT_LABEL.to_owned(),
            media_type: LEADERBOARD_SNAPSHOT_MEDIA_TYPE.to_owned(),
            content_hash: artifact_digest,
            size_bytes: raw_bytes,
            pinned: request.pinned,
            expires_at_tick: request.expires_at_tick,
            created_at: 0,
        };
        let stored: StoredResearchArtifact =
            match self.store.put_artifact(catalog, &artifact, bytes) {
                Ok(stored) => stored,
                Err(error) => {
                    if created_job {
                        let _ = catalog.delete_research_job_if_empty(&request.job_id);
                    }
                    return Err(error);
                }
            };
        Ok(PublishedLeaderboardSnapshot {
            metadata: stored.metadata,
            snapshot_digest,
            artifact_digest,
            raw_bytes: stored.raw_bytes,
            created_object: stored.created_object,
            deduplicated: stored.deduplicated,
            quota: stored.quota,
        })
    }

    /// Verify canonical snapshot bytes and import them into the archive.
    pub fn import_snapshot_bytes(
        &self,
        catalog: &Catalog,
        bytes: &[u8],
        request: &PublishLeaderboardSnapshot,
    ) -> Result<PublishedLeaderboardSnapshot, PersistenceError> {
        let snapshot = LeaderboardSnapshotV1::from_canonical_json(bytes)?;
        self.publish_snapshot(catalog, &snapshot, request)
    }

    /// Load one snapshot artifact, verifying the blob hash, metadata size,
    /// canonical JSON and snapshot digest.
    pub fn load_snapshot(
        &self,
        catalog: &Catalog,
        artifact_id: &str,
    ) -> Result<LoadedLeaderboardSnapshot, PersistenceError> {
        let metadata = catalog.get_research_artifact(artifact_id)?;
        if metadata.label != LEADERBOARD_SNAPSHOT_LABEL
            || metadata.media_type != LEADERBOARD_SNAPSHOT_MEDIA_TYPE
        {
            return Err(PersistenceError::InvalidRequest(format!(
                "research artifact {artifact_id} is not a leaderboard snapshot artifact"
            )));
        }
        let bytes = self.store.get_artifact(&metadata.content_hash)?;
        let raw_bytes = u64::try_from(bytes.len())
            .map_err(|_| PersistenceError::ValueOutOfRange("leaderboard snapshot bytes"))?;
        if metadata.size_bytes != raw_bytes {
            return Err(PersistenceError::InvalidRequest(format!(
                "leaderboard snapshot artifact {artifact_id} metadata size_bytes {} does not match blob size {raw_bytes}",
                metadata.size_bytes
            )));
        }
        let actual_blob = Digest::from_bytes(*blake3::hash(&bytes).as_bytes());
        if actual_blob != metadata.content_hash {
            return Err(PersistenceError::corrupt(
                metadata.content_hash,
                format!("leaderboard snapshot blob hash mismatch: computed {actual_blob}"),
            ));
        }
        let canonical_json = String::from_utf8(bytes).map_err(|error| {
            PersistenceError::Protocol(ProtocolError::InvalidPayload(format!(
                "leaderboard snapshot is not UTF-8: {error}"
            )))
        })?;
        let snapshot = LeaderboardSnapshotV1::from_canonical_json(canonical_json.as_bytes())?;
        let snapshot_digest = Digest::from_hex(&snapshot.digest)?;
        Ok(LoadedLeaderboardSnapshot {
            metadata,
            snapshot,
            canonical_json,
            artifact_digest: actual_blob,
            snapshot_digest,
        })
    }

    /// Metadata rows belonging to leaderboard snapshot artifacts in
    /// deterministic `artifact_id` order.
    pub fn list_snapshot_artifacts(
        &self,
        catalog: &Catalog,
    ) -> Result<Vec<ResearchArtifact>, PersistenceError> {
        Ok(catalog
            .list_all_research_artifacts()?
            .into_iter()
            .filter(|artifact| {
                artifact.label == LEADERBOARD_SNAPSHOT_LABEL
                    && artifact.media_type == LEADERBOARD_SNAPSHOT_MEDIA_TYPE
            })
            .collect())
    }

    /// Load every snapshot artifact in deterministic `artifact_id` order.
    pub fn load_all_snapshots(
        &self,
        catalog: &Catalog,
    ) -> Result<Vec<LoadedLeaderboardSnapshot>, PersistenceError> {
        self.list_snapshot_artifacts(catalog)?
            .into_iter()
            .map(|metadata| self.load_snapshot(catalog, &metadata.artifact_id))
            .collect()
    }

    /// Verify all snapshot artifacts, collecting typed issues without
    /// mutating anything.
    pub fn verify_all(
        &self,
        catalog: &Catalog,
    ) -> Result<LeaderboardArchiveVerification, PersistenceError> {
        let artifacts = self.list_snapshot_artifacts(catalog)?;
        let mut report = LeaderboardArchiveVerification {
            artifacts_referenced: artifacts.len() as u64,
            ..Default::default()
        };
        for metadata in artifacts {
            match self.load_snapshot(catalog, &metadata.artifact_id) {
                Ok(_) => report.valid_artifacts += 1,
                Err(PersistenceError::ObjectNotFound { digest }) => {
                    report.missing_objects.push(digest);
                }
                Err(PersistenceError::CorruptObject { digest, reason }) => {
                    report.corrupt_objects.push((digest, reason));
                }
                Err(error) => report.invalid_artifacts.push(LeaderboardArtifactIssue {
                    artifact_id: metadata.artifact_id,
                    code: match error {
                        PersistenceError::Protocol(ProtocolError::DigestMismatch { .. }) => {
                            "digest_mismatch"
                        }
                        PersistenceError::Protocol(_) => "invalid_snapshot",
                        PersistenceError::InvalidRequest(_) => "invalid_metadata",
                        PersistenceError::SidecarNotFound { .. } => "missing_metadata",
                        _ => "io_error",
                    },
                    message: error.to_string(),
                }),
            }
        }
        Ok(report)
    }

    /// Set/clear the pin flag of one snapshot artifact. The parent job's pin
    /// flag is kept in sync with whether it still has any pinned artifact.
    pub fn set_snapshot_pinned(
        &self,
        catalog: &Catalog,
        artifact_id: &str,
        pinned: bool,
    ) -> Result<ResearchArtifact, PersistenceError> {
        let artifact = catalog.set_research_artifact_pinned(artifact_id, pinned)?;
        let any_pinned = catalog
            .list_research_artifacts(&artifact.job_id)?
            .iter()
            .any(|row| row.pinned);
        let _ = catalog.set_research_job_pinned(&artifact.job_id, any_pinned)?;
        Ok(artifact)
    }

    /// Read-only preview of research prune (including archive snapshots).
    pub fn preview_prune_expired(
        &self,
        catalog: &Catalog,
        at_tick: u64,
    ) -> Result<ResearchArtifactPruneReport, PersistenceError> {
        self.store.preview_prune_expired(catalog, at_tick)
    }

    /// Prune expired unpinned metadata/blobs, honoring pins and refunding
    /// unique freed bytes through the sidecar quota ledger.
    pub fn prune_expired(
        &self,
        catalog: &Catalog,
        at_tick: u64,
        context: &SidecarContext,
    ) -> Result<ResearchArtifactPruneReport, PersistenceError> {
        self.store.prune_expired(catalog, at_tick, context)
    }

    pub fn quota_account(&self, catalog: &Catalog) -> Result<QuotaAccount, PersistenceError> {
        self.store.quota_account(catalog)
    }

    pub fn set_quota_limits(
        &self,
        catalog: &Catalog,
        soft_limit: Option<u64>,
        hard_limit: Option<u64>,
    ) -> Result<QuotaAccount, PersistenceError> {
        self.store.set_quota_limits(catalog, soft_limit, hard_limit)
    }
}

impl LeaderboardArchiveVerification {
    /// Human-readable schema-compatible check used by CLI summaries.
    pub fn status(&self) -> &'static str {
        if self.is_ok() { "ok" } else { "issues" }
    }
}

/// Schema/version constants re-exported for callers that only use this module.
pub const LEADERBOARD_SNAPSHOT_SCHEMA_ID: &str = LEADERBOARD_SNAPSHOT_SCHEMA;
pub const LEADERBOARD_SNAPSHOT_SCHEMA_REVISION: u32 = LEADERBOARD_SNAPSHOT_SCHEMA_VERSION;
