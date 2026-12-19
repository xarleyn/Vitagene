//! SQLite sidecar schema v2 for agent/audit/policy/quota/research metadata.
//!
//! The sidecar tables live in `catalog.sqlite` under `PRAGMA user_version = 2`
//! (an additive migration from v1) but are completely outside `ManifestV1`,
//! `state_hash`, `ObjectKind 1..=14`, `.vgo`/`.vgs` and checkpoint payloads.
//! They store only bounded identifiers, hashes, counters and canonical protocol
//! bytes; there are no prompt, secret, model-content or free-form transcript
//! columns, and text fields/payloads are validated to reject obvious secret
//! material.

use rusqlite::Connection;
use vitagene_protocol::sim_v2::{ApprovalId, ProposalId, SIM_V2_MAX_AUDIT_LABEL_BYTES};
use vitagene_protocol::{BranchId, Digest, WorldId};

use crate::error::PersistenceError;

mod approvals;
mod idempotency;
mod policy;
mod proposals;
mod provenance;
mod quota;
mod research;

pub use approvals::{ApprovalState, StoredApproval};
pub use idempotency::{IdempotencyInput, IdempotencyOutcome, IdempotencyRecord};
pub use policy::{PolicyGrant, PolicyGrantQuery, PolicyGrantState, StoredPolicyGrant};
pub use proposals::{ProposalState, StoredProposal};
pub(crate) use provenance::insert_provenance_tx;
pub use provenance::{ProvenanceFilter, ProvenanceRecordRow};
pub use quota::{QuotaAccount, QuotaLedgerEntry, QuotaOperation};
pub use research::{ResearchArtifact, ResearchJob, ResearchPruneReport};

/// Schema version stored in `PRAGMA user_version` once the sidecar tables
/// exist (matches [`crate::CATALOG_SCHEMA_VERSION`]).
pub const SIDECAR_SCHEMA_VERSION: i64 = 2;

/// Maximum size of opaque canonical payloads stored in sidecar metadata rows.
pub const SIDECAR_MAX_OPAQUE_PAYLOAD_BYTES: usize = 4 * 1024 * 1024 + 4096;

/// Maximum size of a validated sidecar label/phase/id string.
pub const SIDECAR_MAX_METADATA_TEXT_BYTES: usize = SIM_V2_MAX_AUDIT_LABEL_BYTES;

/// Maximum size of an identifier string (proposal/token keys etc.).
pub const SIDECAR_MAX_ID_TEXT_BYTES: usize = 128;

/// Expected sidecar tables after the v2 migration.
pub const SIDECAR_TABLES: [&str; 11] = [
    "sidecar_provenance",
    "sidecar_proposals",
    "sidecar_proposal_payloads",
    "sidecar_approvals",
    "sidecar_idempotency",
    "sidecar_idempotency_actors",
    "sidecar_policy_grants",
    "sidecar_research_jobs",
    "sidecar_research_artifacts",
    "sidecar_quota_accounts",
    "sidecar_quota_ledger",
];

/// Additive sidecar tables for canonical proposal payload bytes and
/// idempotency-actor association. These tables are created with
/// `IF NOT EXISTS` so existing schema-v2 catalogs gain them without a
/// user_version bump and without touching any v1/v2 checkpoint formats.
pub(crate) const SCHEMA_V2_ADDITIVE_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS sidecar_proposal_payloads (
    proposal_id BLOB PRIMARY KEY NOT NULL CHECK(length(proposal_id) = 16),
    proposal_bytes BLOB NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS sidecar_idempotency_actors (
    world_id BLOB NOT NULL CHECK(length(world_id) = 16),
    branch_id BLOB NOT NULL CHECK(length(branch_id) = 16),
    idem_key TEXT NOT NULL,
    actor_id TEXT NOT NULL,
    PRIMARY KEY (world_id, branch_id, idem_key),
    FOREIGN KEY (world_id, branch_id, idem_key)
        REFERENCES sidecar_idempotency (world_id, branch_id, idem_key) ON DELETE CASCADE
);
"#;

/// Additive v2 migration: sidecar tables only. Existing v1 tables are not
/// altered, so this SQL is safe to apply to a v1 catalog and never touches
/// `.vgo`/`.vgs` or manifest/state-hash semantics.
pub(crate) const SCHEMA_V2_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS sidecar_provenance (
    provenance_id INTEGER PRIMARY KEY AUTOINCREMENT,
    world_id BLOB NOT NULL CHECK(length(world_id) = 16),
    branch_id BLOB NOT NULL CHECK(length(branch_id) = 16),
    tick INTEGER NOT NULL CHECK(tick >= 0),
    phase TEXT NOT NULL,
    command_seq INTEGER NOT NULL CHECK(command_seq >= 0),
    proposal_id BLOB NOT NULL CHECK(length(proposal_id) = 16),
    approval_id BLOB NOT NULL CHECK(length(approval_id) = 16),
    content_hash BLOB NOT NULL CHECK(length(content_hash) = 32),
    actor_id TEXT NOT NULL,
    record_bytes BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE(world_id, branch_id, proposal_id, approval_id)
);
CREATE INDEX IF NOT EXISTS idx_sidecar_provenance_context
    ON sidecar_provenance(world_id, branch_id, tick);
CREATE INDEX IF NOT EXISTS idx_sidecar_provenance_proposal
    ON sidecar_provenance(proposal_id);

CREATE TABLE IF NOT EXISTS sidecar_proposals (
    proposal_id BLOB PRIMARY KEY NOT NULL CHECK(length(proposal_id) = 16),
    content_hash BLOB NOT NULL CHECK(length(content_hash) = 32),
    world_id BLOB NOT NULL CHECK(length(world_id) = 16),
    branch_id BLOB NOT NULL CHECK(length(branch_id) = 16),
    context_tick INTEGER NOT NULL CHECK(context_tick >= 0),
    context_phase TEXT NOT NULL,
    context_command_seq INTEGER NOT NULL CHECK(context_command_seq >= 0),
    world_epoch INTEGER NOT NULL CHECK(world_epoch >= 0),
    expected_tick INTEGER NOT NULL CHECK(expected_tick >= 0),
    expected_revision INTEGER NOT NULL CHECK(expected_revision >= 0),
    expected_state_hash BLOB NULL CHECK(expected_state_hash IS NULL OR length(expected_state_hash) = 32),
    idempotency_key TEXT NOT NULL,
    intervention_kind INTEGER NOT NULL CHECK(intervention_kind BETWEEN 1 AND 3),
    selection_origin INTEGER NOT NULL CHECK(selection_origin BETWEEN 1 AND 5),
    proposal_state TEXT NOT NULL
        CHECK(proposal_state IN ('open', 'consumed', 'revoked', 'expired')),
    expires_at_tick INTEGER NOT NULL CHECK(expires_at_tick >= 0),
    created_at INTEGER NOT NULL,
    UNIQUE(world_id, branch_id, idempotency_key)
);
CREATE INDEX IF NOT EXISTS idx_sidecar_proposals_context
    ON sidecar_proposals(world_id, branch_id, proposal_state);
CREATE INDEX IF NOT EXISTS idx_sidecar_proposals_expiry
    ON sidecar_proposals(proposal_state, expires_at_tick);

CREATE TABLE IF NOT EXISTS sidecar_proposal_payloads (
    proposal_id BLOB PRIMARY KEY NOT NULL CHECK(length(proposal_id) = 16),
    proposal_bytes BLOB NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS sidecar_approvals (
    approval_id BLOB PRIMARY KEY NOT NULL CHECK(length(approval_id) = 16),
    proposal_id BLOB NOT NULL CHECK(length(proposal_id) = 16),
    content_hash BLOB NOT NULL CHECK(length(content_hash) = 32),
    approver TEXT NOT NULL,
    issued_at_tick INTEGER NOT NULL CHECK(issued_at_tick >= 0),
    expires_at_tick INTEGER NOT NULL CHECK(expires_at_tick >= 0),
    single_use INTEGER NOT NULL CHECK(single_use = 1),
    world_id BLOB NOT NULL CHECK(length(world_id) = 16),
    branch_id BLOB NOT NULL CHECK(length(branch_id) = 16),
    context_tick INTEGER NOT NULL CHECK(context_tick >= 0),
    context_phase TEXT NOT NULL,
    context_command_seq INTEGER NOT NULL CHECK(context_command_seq >= 0),
    approval_state TEXT NOT NULL
        CHECK(approval_state IN ('active', 'consumed', 'revoked', 'expired')),
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sidecar_approvals_proposal
    ON sidecar_approvals(proposal_id);
CREATE INDEX IF NOT EXISTS idx_sidecar_approvals_expiry
    ON sidecar_approvals(approval_state, expires_at_tick);

CREATE TABLE IF NOT EXISTS sidecar_idempotency (
    world_id BLOB NOT NULL CHECK(length(world_id) = 16),
    branch_id BLOB NOT NULL CHECK(length(branch_id) = 16),
    idem_key TEXT NOT NULL,
    context_tick INTEGER NOT NULL CHECK(context_tick >= 0),
    context_phase TEXT NOT NULL,
    context_command_seq INTEGER NOT NULL CHECK(context_command_seq >= 0),
    request_id TEXT NULL,
    command_id TEXT NULL,
    content_hash BLOB NOT NULL CHECK(length(content_hash) = 32),
    proposal_id BLOB NULL CHECK(proposal_id IS NULL OR length(proposal_id) = 16),
    approval_id BLOB NULL CHECK(approval_id IS NULL OR length(approval_id) = 16),
    result_payload BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (world_id, branch_id, idem_key)
);

CREATE TABLE IF NOT EXISTS sidecar_idempotency_actors (
    world_id BLOB NOT NULL CHECK(length(world_id) = 16),
    branch_id BLOB NOT NULL CHECK(length(branch_id) = 16),
    idem_key TEXT NOT NULL,
    actor_id TEXT NOT NULL,
    PRIMARY KEY (world_id, branch_id, idem_key),
    FOREIGN KEY (world_id, branch_id, idem_key)
        REFERENCES sidecar_idempotency (world_id, branch_id, idem_key) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS sidecar_policy_grants (
    grant_id TEXT PRIMARY KEY NOT NULL,
    actor_id TEXT NOT NULL,
    capability TEXT NOT NULL,
    world_id BLOB NOT NULL CHECK(length(world_id) = 16),
    branch_id BLOB NOT NULL CHECK(length(branch_id) = 16),
    context_tick INTEGER NOT NULL CHECK(context_tick >= 0),
    context_phase TEXT NOT NULL,
    context_command_seq INTEGER NOT NULL CHECK(context_command_seq >= 0),
    expires_at_tick INTEGER NOT NULL CHECK(expires_at_tick >= 0),
    max_uses INTEGER NULL CHECK(max_uses IS NULL OR max_uses > 0),
    uses INTEGER NOT NULL DEFAULT 0 CHECK(uses >= 0),
    grant_state TEXT NOT NULL
        CHECK(grant_state IN ('active', 'revoked', 'expired')),
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sidecar_policy_grants_actor
    ON sidecar_policy_grants(actor_id, capability, grant_state);
CREATE INDEX IF NOT EXISTS idx_sidecar_policy_grants_expiry
    ON sidecar_policy_grants(grant_state, expires_at_tick);

CREATE TABLE IF NOT EXISTS sidecar_research_jobs (
    job_id TEXT PRIMARY KEY NOT NULL,
    world_id BLOB NOT NULL CHECK(length(world_id) = 16),
    branch_id BLOB NOT NULL CHECK(length(branch_id) = 16),
    context_tick INTEGER NOT NULL CHECK(context_tick >= 0),
    context_phase TEXT NOT NULL,
    context_command_seq INTEGER NOT NULL CHECK(context_command_seq >= 0),
    label TEXT NOT NULL,
    job_state TEXT NOT NULL,
    pinned INTEGER NOT NULL CHECK(pinned IN (0, 1)),
    expires_at_tick INTEGER NULL CHECK(expires_at_tick IS NULL OR expires_at_tick >= 0),
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sidecar_research_jobs_context
    ON sidecar_research_jobs(world_id, branch_id);

CREATE TABLE IF NOT EXISTS sidecar_research_artifacts (
    artifact_id TEXT PRIMARY KEY NOT NULL,
    job_id TEXT NOT NULL REFERENCES sidecar_research_jobs(job_id),
    world_id BLOB NOT NULL CHECK(length(world_id) = 16),
    branch_id BLOB NOT NULL CHECK(length(branch_id) = 16),
    context_tick INTEGER NOT NULL CHECK(context_tick >= 0),
    context_phase TEXT NOT NULL,
    context_command_seq INTEGER NOT NULL CHECK(context_command_seq >= 0),
    label TEXT NOT NULL,
    media_type TEXT NOT NULL,
    content_hash BLOB NOT NULL CHECK(length(content_hash) = 32),
    size_bytes INTEGER NOT NULL CHECK(size_bytes >= 0),
    pinned INTEGER NOT NULL CHECK(pinned IN (0, 1)),
    expires_at_tick INTEGER NULL CHECK(expires_at_tick IS NULL OR expires_at_tick >= 0),
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sidecar_research_artifacts_job
    ON sidecar_research_artifacts(job_id);

CREATE TABLE IF NOT EXISTS sidecar_quota_accounts (
    scope TEXT NOT NULL,
    unit TEXT NOT NULL,
    consumed INTEGER NOT NULL DEFAULT 0 CHECK(consumed >= 0),
    reserved INTEGER NOT NULL DEFAULT 0 CHECK(reserved >= 0),
    soft_limit INTEGER NULL CHECK(soft_limit IS NULL OR soft_limit >= 0),
    hard_limit INTEGER NULL CHECK(hard_limit IS NULL OR hard_limit >= 0),
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (scope, unit)
);

CREATE TABLE IF NOT EXISTS sidecar_quota_ledger (
    entry_id INTEGER PRIMARY KEY AUTOINCREMENT,
    scope TEXT NOT NULL,
    unit TEXT NOT NULL,
    operation TEXT NOT NULL,
    amount INTEGER NOT NULL CHECK(amount >= 0),
    delta_consumed INTEGER NOT NULL,
    delta_reserved INTEGER NOT NULL,
    consumed_after INTEGER NOT NULL CHECK(consumed_after >= 0),
    reserved_after INTEGER NOT NULL CHECK(reserved_after >= 0),
    world_id BLOB NOT NULL CHECK(length(world_id) = 16),
    branch_id BLOB NOT NULL CHECK(length(branch_id) = 16),
    context_tick INTEGER NOT NULL CHECK(context_tick >= 0),
    context_phase TEXT NOT NULL,
    context_command_seq INTEGER NOT NULL CHECK(context_command_seq >= 0),
    idempotency_key TEXT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sidecar_quota_ledger_account
    ON sidecar_quota_ledger(scope, unit, entry_id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_sidecar_quota_ledger_idem
    ON sidecar_quota_ledger(scope, unit, idempotency_key)
    WHERE idempotency_key IS NOT NULL;
"#;

/// Verify that a v2 catalog actually contains all sidecar tables; a missing
/// table is a corrupt/partial migration and fails explicitly rather than
/// surfacing later as an opaque SQL error.
pub(crate) fn verify_schema(conn: &Connection) -> Result<(), PersistenceError> {
    for table in SIDECAR_TABLES {
        let exists: Option<String> = conn
            .query_row(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |row| row.get(0),
            )
            .ok();
        if exists.is_none() {
            return Err(PersistenceError::InvalidCatalogData(format!(
                "sidecar v2 catalog is missing required table {table}"
            )));
        }
    }
    Ok(())
}

/// Execution/commit context bound to every sidecar record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarContext {
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub tick: u64,
    pub phase: String,
    pub command_seq: u64,
}

impl SidecarContext {
    /// Construct and validate a sidecar context.
    pub fn new(
        world_id: WorldId,
        branch_id: BranchId,
        tick: u64,
        phase: impl Into<String>,
        command_seq: u64,
    ) -> Result<Self, PersistenceError> {
        let context = Self {
            world_id,
            branch_id,
            tick,
            phase: phase.into(),
            command_seq,
        };
        context.validate()?;
        Ok(context)
    }

    /// Validate the phase text and numeric ranges.
    pub fn validate(&self) -> Result<(), PersistenceError> {
        validate_metadata_text(
            &self.phase,
            "context.phase",
            SIDECAR_MAX_METADATA_TEXT_BYTES,
        )?;
        u64_to_i64(self.tick, "context.tick")?;
        u64_to_i64(self.command_seq, "context.command_seq")?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Shared conversions and validation
// ---------------------------------------------------------------------------

pub(crate) fn u64_to_i64(value: u64, field: &'static str) -> Result<i64, PersistenceError> {
    i64::try_from(value).map_err(|_| PersistenceError::ValueOutOfRange(field))
}

pub(crate) fn i64_to_u64(value: i64, field: &'static str) -> Result<u64, PersistenceError> {
    u64::try_from(value).map_err(|_| {
        PersistenceError::InvalidCatalogData(format!("negative {field} value {value}"))
    })
}

pub(crate) type ContextColumns = (Vec<u8>, Vec<u8>, i64, String, i64);

pub(crate) fn context_columns(
    context: &SidecarContext,
) -> Result<ContextColumns, PersistenceError> {
    context.validate()?;
    Ok((
        context.world_id.as_bytes().to_vec(),
        context.branch_id.as_bytes().to_vec(),
        u64_to_i64(context.tick, "context.tick")?,
        context.phase.clone(),
        u64_to_i64(context.command_seq, "context.command_seq")?,
    ))
}

pub(crate) fn world_id_from_blob(blob: &[u8]) -> Result<WorldId, PersistenceError> {
    let bytes: [u8; 16] = blob.try_into().map_err(|_| {
        PersistenceError::InvalidCatalogData(format!(
            "sidecar world id blob has length {}, expected 16",
            blob.len()
        ))
    })?;
    Ok(WorldId::from_bytes(bytes))
}

pub(crate) fn branch_id_from_blob(blob: &[u8]) -> Result<BranchId, PersistenceError> {
    let bytes: [u8; 16] = blob.try_into().map_err(|_| {
        PersistenceError::InvalidCatalogData(format!(
            "sidecar branch id blob has length {}, expected 16",
            blob.len()
        ))
    })?;
    Ok(BranchId::from_bytes(bytes))
}

pub(crate) fn digest_from_blob(blob: &[u8]) -> Result<Digest, PersistenceError> {
    let bytes: [u8; 32] = blob.try_into().map_err(|_| {
        PersistenceError::InvalidCatalogData(format!(
            "sidecar digest blob has length {}, expected 32",
            blob.len()
        ))
    })?;
    Ok(Digest::from_bytes(bytes))
}

pub(crate) fn proposal_id_from_blob(blob: &[u8]) -> Result<ProposalId, PersistenceError> {
    let bytes: [u8; 16] = blob.try_into().map_err(|_| {
        PersistenceError::InvalidCatalogData(format!(
            "sidecar proposal id blob has length {}, expected 16",
            blob.len()
        ))
    })?;
    Ok(ProposalId::from_bytes(bytes))
}

pub(crate) fn approval_id_from_blob(blob: &[u8]) -> Result<ApprovalId, PersistenceError> {
    let bytes: [u8; 16] = blob.try_into().map_err(|_| {
        PersistenceError::InvalidCatalogData(format!(
            "sidecar approval id blob has length {}, expected 16",
            blob.len()
        ))
    })?;
    Ok(ApprovalId::from_bytes(bytes))
}

/// Stable lowercase patterns that indicate credential material. Sidecar rows
/// are not a secret store, so any such text is rejected instead of stored.
const SENSITIVE_PATTERNS: [&str; 14] = [
    "sk-",
    "ghp_",
    "github_pat_",
    "bearer ",
    "password",
    "passwd",
    "secret",
    "api_key",
    "apikey",
    "private key",
    "-----begin",
    "xoxb-",
    "aws_secret",
    "token=",
];

fn find_sensitive_pattern(value: &str) -> Option<&'static str> {
    let lower = value.to_ascii_lowercase();
    SENSITIVE_PATTERNS
        .iter()
        .copied()
        .find(|pattern| lower.contains(pattern))
}

/// Validate a bounded metadata string: non-empty, length-limited, no control
/// characters and no obvious secret material.
pub fn validate_metadata_text(
    value: &str,
    field: &'static str,
    max_bytes: usize,
) -> Result<(), PersistenceError> {
    if value.is_empty() {
        return Err(PersistenceError::InvalidRequest(format!(
            "sidecar field {field} must not be empty"
        )));
    }
    if value.len() > max_bytes {
        return Err(PersistenceError::SizeLimitExceeded {
            context: field,
            actual: value.len() as u64,
            limit: max_bytes as u64,
        });
    }
    if value.chars().any(char::is_control) {
        return Err(PersistenceError::InvalidRequest(format!(
            "sidecar field {field} must not contain control characters"
        )));
    }
    reject_sensitive_text(value, field)
}

/// Check text for credential-like patterns and return `SidecarSensitiveMaterial`.
pub fn reject_sensitive_text(value: &str, field: &'static str) -> Result<(), PersistenceError> {
    if let Some(pattern) = find_sensitive_pattern(value) {
        return Err(PersistenceError::SidecarSensitiveMaterial {
            field,
            reason: format!(
                "credential-like pattern {pattern:?} is not allowed in sidecar metadata"
            ),
        });
    }
    Ok(())
}

/// Validate optional bounded metadata string.
pub(crate) fn validate_optional_text(
    value: Option<&str>,
    field: &'static str,
    max_bytes: usize,
) -> Result<(), PersistenceError> {
    if let Some(value) = value {
        validate_metadata_text(value, field, max_bytes)?;
    }
    Ok(())
}

/// Validate an opaque canonical payload (bounded bytes, no credential-like
/// ASCII text). Sidecar rows never accept prompts/free-form model transcripts
/// as a separate field; opaque payloads are canonical protocol/result bytes.
pub fn validate_opaque_payload(
    bytes: &[u8],
    field: &'static str,
    max_bytes: usize,
) -> Result<(), PersistenceError> {
    if bytes.len() > max_bytes {
        return Err(PersistenceError::SizeLimitExceeded {
            context: field,
            actual: bytes.len() as u64,
            limit: max_bytes as u64,
        });
    }
    let lower = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    if let Some(pattern) = SENSITIVE_PATTERNS
        .iter()
        .copied()
        .find(|pattern| lower.contains(pattern))
    {
        return Err(PersistenceError::SidecarSensitiveMaterial {
            field,
            reason: format!(
                "credential-like pattern {pattern:?} is not allowed in sidecar payload"
            ),
        });
    }
    Ok(())
}
