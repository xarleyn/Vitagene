//! Typed persistence errors.

use std::io;
use std::path::PathBuf;

use thiserror::Error;
use vitagene_protocol::{
    BranchId, CheckpointId, Digest, MigrationError, ObjectKind, ProtocolError, WorldId,
};

use crate::catalog::LeaseId;

/// Errors returned by the CAS store, catalog and checkpoint repository.
#[derive(Debug, Error)]
pub enum PersistenceError {
    #[error(transparent)]
    Protocol(#[from] ProtocolError),

    #[error(transparent)]
    Migration(#[from] MigrationError),

    #[error(
        "unsupported downgrade for checkpoint {checkpoint_id}: schema v{from_schema} -> v{to_schema}: {reason}"
    )]
    DowngradeNotSupported {
        checkpoint_id: CheckpointId,
        from_schema: u16,
        to_schema: u16,
        reason: String,
    },

    #[error("migration conflict: {0}")]
    MigrationConflict(String),

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("Zstandard compression failed: {0}")]
    Compression(String),

    #[error("Zstandard decompression failed: {0}")]
    Decompression(String),

    #[error("size limit exceeded for {context}: {actual} > {limit}")]
    SizeLimitExceeded {
        context: &'static str,
        actual: u64,
        limit: u64,
    },

    #[error("object {digest} not found")]
    ObjectNotFound { digest: Digest },

    #[error("object {digest} is corrupt: {reason}")]
    CorruptObject { digest: Digest, reason: String },

    #[error("cannot overwrite existing object {digest}: {reason}")]
    ImmutableObjectConflict { digest: Digest, reason: String },

    #[error("manifest digest mismatch: expected {expected}, computed {actual}")]
    ManifestDigestMismatch {
        expected: CheckpointId,
        actual: CheckpointId,
    },

    #[error("state hash mismatch: expected {expected}, computed {actual}")]
    StateHashMismatch { expected: Digest, actual: Digest },

    #[error("checkpoint {id} not found")]
    CheckpointNotFound { id: CheckpointId },

    #[error("checkpoint {id} is pruned")]
    CheckpointPruned { id: CheckpointId },

    #[error("branch {branch_id} not found")]
    BranchNotFound { branch_id: BranchId },

    #[error("world mismatch: catalog has {expected}, got {actual}")]
    WorldMismatch { expected: WorldId, actual: WorldId },

    #[error("stale head for branch {branch_id}: expected {expected:?}, actual {actual:?}")]
    StaleHead {
        branch_id: BranchId,
        expected: Option<CheckpointId>,
        actual: Option<CheckpointId>,
    },

    #[error(
        "object kind/schema mismatch for {digest}: expected {expected_kind} v{expected_schema}, found {found_kind} v{found_schema}"
    )]
    ObjectMetadataMismatch {
        digest: Digest,
        expected_kind: ObjectKind,
        expected_schema: u16,
        found_kind: ObjectKind,
        found_schema: u16,
    },

    #[error("catalog database error: {0}")]
    Catalog(#[from] rusqlite::Error),

    #[error("catalog integrity error: {0}")]
    InvalidCatalogData(String),

    #[error("unsupported catalog schema version: {0}")]
    UnsupportedCatalogVersion(i64),

    #[error("invalid request: {0}")]
    InvalidRequest(String),

    #[error("invalid tag: {0}")]
    InvalidTag(String),

    #[error("value out of range: {0}")]
    ValueOutOfRange(&'static str),

    #[error("internal lock poisoned")]
    LockPoisoned,

    #[error(
        "storage quota exceeded ({kind} quota): required {required_bytes} bytes, limit {limit_bytes} bytes"
    )]
    QuotaExceeded {
        kind: &'static str,
        required_bytes: u64,
        limit_bytes: u64,
    },

    #[error("checkpoint {id} is protected from deletion: {reason}")]
    CheckpointProtected { id: CheckpointId, reason: String },

    #[error("lease {id} not found")]
    LeaseNotFound { id: LeaseId },

    #[error("import collision: {0}")]
    ImportConflict(String),

    #[error("repository lock unavailable: {0}")]
    RepositoryLocked(String),

    #[error("sidecar {kind} not found: {id}")]
    SidecarNotFound { kind: &'static str, id: String },

    #[error("sidecar {kind} conflict ({id}): {reason}")]
    SidecarConflict {
        kind: &'static str,
        id: String,
        reason: String,
    },

    #[error("sidecar {kind} expired: {id}")]
    SidecarExpired { kind: &'static str, id: String },

    #[error("sidecar {kind} revoked: {id}")]
    SidecarRevoked { kind: &'static str, id: String },

    #[error(
        "idempotency conflict for key {key}: existing content {existing_content_hash}, incoming {incoming_content_hash}"
    )]
    IdempotencyConflict {
        key: String,
        existing_content_hash: Digest,
        incoming_content_hash: Digest,
    },

    #[error("sidecar quota exceeded for {scope}/{unit}: required {required}, limit {limit}")]
    SidecarQuotaExceeded {
        scope: String,
        unit: String,
        required: u64,
        limit: u64,
    },

    #[error("sensitive material rejected in sidecar field {field}: {reason}")]
    SidecarSensitiveMaterial { field: &'static str, reason: String },

    #[error("catalog backup destination already exists: {0}")]
    BackupDestinationExists(PathBuf),

    #[error("invalid catalog backup target: {0}")]
    InvalidBackupTarget(String),

    #[error("catalog backup verification failed: {0}")]
    BackupVerificationFailed(String),

    #[error("catalog backup failed: {0}")]
    BackupFailed(String),
}

impl PersistenceError {
    pub fn io(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    pub fn corrupt(digest: Digest, reason: impl Into<String>) -> Self {
        Self::CorruptObject {
            digest,
            reason: reason.into(),
        }
    }
}
