//! Vitagene persistence: durable content-addressed `.vgo` store (Zstandard),
//! transactional SQLite catalog, checkpoint manifests and synchronous
//! reference commit/load/verify repository.
//!
//! This crate consumes snapshot DTOs from `vitagene-protocol`; it does not
//! know about ECS memory, pointers, GPU buffers or simulation crates.
#![forbid(unsafe_code)]

pub mod backup;
pub mod cas;
pub mod catalog;
pub mod diff;
pub mod error;
pub mod fsck;
pub mod gc;
pub mod leaderboard_archive;
pub mod migration;
pub mod repository;
pub mod research_store;
pub mod retention;
pub mod sidecar;
pub mod vgs;

pub use backup::{
    BackupCleanupReport, CatalogBackupInfo, DEFAULT_BACKUP_STALE_AGE_SECS,
    cleanup_stale_backup_artifacts, restore_catalog_backup,
};
pub use cas::{
    CasLimits, CasStore, DEFAULT_AUTOSAVE_COMPRESSION_LEVEL, DEFAULT_MANUAL_COMPRESSION_LEVEL,
    PutOutcome, StoredHeader, StoredObject, decode_vgo_bytes,
};
pub use catalog::CommitProvenance;
pub use catalog::{
    CATALOG_FILENAME, CATALOG_SCHEMA_VERSION, CATALOG_SCHEMA_VERSION_V1, CheckpointStatus,
    ImportCollisionPolicy, ImportHeadPolicy, Lease, LeaseId,
};
pub use diff::{
    AncestorInfo, AncestorSource, AncestorStatus, BranchCompareReport, BranchIdentity,
    CheckpointDiff, CheckpointIdentity, CollectionDiff, DEFAULT_DIFF_LIMIT,
    DEFAULT_DIFF_PAGE_LIMIT, DiffChangeKind, DiffCollection, DiffEntry, DiffKey, DiffOptions,
    FieldChange, MAX_DIFF_LIMIT,
};
pub use error::PersistenceError;
pub use fsck::{FsckAction, FsckIssue, FsckOptions, FsckReport, fsck_repository};
pub use gc::{
    BranchRecovery, DEFAULT_GC_GRACE_PERIOD_SECS, DEFAULT_STAGING_MAX_AGE_SECS, GC_LOCK_FILENAME,
    GcObjectCandidate, GcOptions, GcPlan, GcReport, RecoveryOptions, RecoveryReport,
    StagingCleanupReport, StagingFileCandidate,
};
pub use leaderboard_archive::{
    LEADERBOARD_ARCHIVE_JOB_LABEL, LEADERBOARD_ARCHIVE_JOB_STATE, LEADERBOARD_SNAPSHOT_LABEL,
    LEADERBOARD_SNAPSHOT_MEDIA_TYPE, LEADERBOARD_SNAPSHOT_SCHEMA_ID,
    LEADERBOARD_SNAPSHOT_SCHEMA_REVISION, LeaderboardArchive, LeaderboardArchiveVerification,
    LeaderboardArtifactIssue, LoadedLeaderboardSnapshot, PublishLeaderboardSnapshot,
    PublishedLeaderboardSnapshot,
};
pub use migration::{
    MigrationPlanV1ToV2, MigrationProvenanceOptions, MigrationResultV1ToV2, MigrationV1ToV2Request,
};
pub use repository::{
    BranchInfo, CheckpointFilter, CheckpointHealth, CheckpointState, CheckpointSummary,
    CommitRequest, CorruptObject, LoadedCheckpoint, LoadedCheckpointUnified, LoadedCheckpointV2,
    LoadedSnapshot, VerifyReport, WorldRepository,
};
pub use research_store::{
    DEFAULT_RESEARCH_ARTIFACT_MAX_BYTES, RESEARCH_ARTIFACT_OBJECT_DIR,
    RESEARCH_ARTIFACT_QUOTA_SCOPE, RESEARCH_ARTIFACT_QUOTA_UNIT, ResearchArtifactLimits,
    ResearchArtifactPruneReport, ResearchArtifactStore, ResearchArtifactVerification,
    StoredResearchArtifact,
};
pub use retention::{
    CATALOG_COMMIT_RESERVATION_BASE_BYTES, CATALOG_COMMIT_RESERVATION_PER_OBJECT_BYTES,
    DEFAULT_DAILY_BUCKET_SECS, DEFAULT_DAILY_WINDOW_SECS, DEFAULT_HARD_QUOTA_BYTES,
    DEFAULT_HOURLY_BUCKET_SECS, DEFAULT_HOURLY_WINDOW_SECS, DEFAULT_LATEST_AUTOSAVES_PER_BRANCH,
    DEFAULT_MAX_UNPINNED_MILESTONES_PER_BRANCH, DEFAULT_SOFT_QUOTA_BYTES,
    DEFAULT_WEEKLY_BUCKET_SECS, DEFAULT_WEEKLY_WINDOW_SECS, ProtectedExcess, ProtectedExcessEntry,
    ProtectionReason, QuotaPressure, RepoLimits, RetentionDecision, RetentionPlan, RetentionPolicy,
    RetentionReport, RetentionRule, StorageUsage,
};
pub use sidecar::{
    ApprovalState, IdempotencyInput, IdempotencyOutcome, IdempotencyRecord, PolicyGrant,
    PolicyGrantQuery, PolicyGrantState, ProposalState, ProvenanceFilter, ProvenanceRecordRow,
    QuotaAccount, QuotaLedgerEntry, QuotaOperation, ResearchArtifact, ResearchJob,
    ResearchPruneReport, StoredApproval, StoredPolicyGrant, StoredProposal,
};
pub use sidecar::{
    SIDECAR_MAX_ID_TEXT_BYTES, SIDECAR_MAX_METADATA_TEXT_BYTES, SIDECAR_MAX_OPAQUE_PAYLOAD_BYTES,
    SIDECAR_SCHEMA_VERSION, SIDECAR_TABLES, SidecarContext, reject_sensitive_text,
    validate_metadata_text, validate_opaque_payload,
};
pub use vgs::{
    ValidatedVgs, VgsCasImportSummary, VgsContainerVersion, VgsExportSummary, VgsImportOptions,
    VgsImportSummary, VgsObject, export_vgs, export_vgs_v2, export_vgs_with_container, import_vgs,
    read_vgs_bytes, read_vgs_file, read_vgs_v1_bytes, read_vgs_v1_file,
};
