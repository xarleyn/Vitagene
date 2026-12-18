//! Durable idempotency keys scoped per `(world_id, branch_id)` with replay of
//! cached result bytes and explicit `IdempotencyConflict` on content mismatch.

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use vitagene_protocol::sim_v2::{ApprovalId, IdempotencyKey, ProposalId};
use vitagene_protocol::{BranchId, Digest, WorldId};

use super::{
    SIDECAR_MAX_ID_TEXT_BYTES, SIDECAR_MAX_OPAQUE_PAYLOAD_BYTES, SidecarContext,
    approval_id_from_blob, context_columns, digest_from_blob, i64_to_u64, proposal_id_from_blob,
    reject_sensitive_text, validate_opaque_payload, validate_optional_text,
};
use crate::catalog::Catalog;
use crate::error::PersistenceError;

/// Input recorded for an idempotent command/intervention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyInput {
    pub context: SidecarContext,
    pub key: IdempotencyKey,
    pub request_id: Option<String>,
    pub command_id: Option<String>,
    pub content_hash: Digest,
    pub proposal_id: Option<ProposalId>,
    pub approval_id: Option<ApprovalId>,
    pub result_payload: Vec<u8>,
}

/// Stored idempotency record with cached result bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyRecord {
    pub context: SidecarContext,
    pub key: IdempotencyKey,
    pub request_id: Option<String>,
    pub command_id: Option<String>,
    pub content_hash: Digest,
    pub proposal_id: Option<ProposalId>,
    pub approval_id: Option<ApprovalId>,
    pub result_payload: Vec<u8>,
    pub created_at: i64,
}

/// Outcome of recording an idempotent operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotencyOutcome {
    Created(IdempotencyRecord),
    Replayed(IdempotencyRecord),
}

impl IdempotencyOutcome {
    pub fn record(&self) -> &IdempotencyRecord {
        match self {
            Self::Created(record) | Self::Replayed(record) => record,
        }
    }

    pub fn is_replayed(&self) -> bool {
        matches!(self, Self::Replayed(_))
    }
}

impl Catalog {
    /// Record an idempotent operation, or replay the cached result when the
    /// same `(world, branch, key)` was already recorded with the same content
    /// and binding. Different content returns `IdempotencyConflict`.
    pub fn record_idempotency(
        &self,
        input: &IdempotencyInput,
    ) -> Result<IdempotencyOutcome, PersistenceError> {
        input.context.validate()?;
        reject_sensitive_text(input.key.as_str(), "idempotency.key")?;
        validate_optional_text(
            input.request_id.as_deref(),
            "idempotency.request_id",
            SIDECAR_MAX_ID_TEXT_BYTES,
        )?;
        validate_optional_text(
            input.command_id.as_deref(),
            "idempotency.command_id",
            SIDECAR_MAX_ID_TEXT_BYTES,
        )?;
        validate_opaque_payload(
            &input.result_payload,
            "idempotency.result_payload",
            SIDECAR_MAX_OPAQUE_PAYLOAD_BYTES,
        )?;
        let (world_blob, branch_blob, tick, phase, command_seq) = context_columns(&input.context)?;
        let key = input.key.as_str().to_owned();
        let hash_blob = input.content_hash.as_bytes().to_vec();
        let proposal_blob = input.proposal_id.map(|id| id.as_bytes().to_vec());
        let approval_blob = input.approval_id.map(|id| id.as_bytes().to_vec());
        let now = crate::catalog::unix_now();

        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = load_idempotency_tx(&tx, &world_blob, &branch_blob, &key, &input.key)?;
        if let Some(existing) = existing {
            if existing.content_hash != input.content_hash {
                return Err(PersistenceError::IdempotencyConflict {
                    key: key.clone(),
                    existing_content_hash: existing.content_hash,
                    incoming_content_hash: input.content_hash,
                });
            }
            if existing.context != input.context
                || existing.request_id != input.request_id
                || existing.command_id != input.command_id
                || existing.proposal_id != input.proposal_id
                || existing.approval_id != input.approval_id
            {
                return Err(PersistenceError::SidecarConflict {
                    kind: "idempotency",
                    id: key,
                    reason: "idempotency key is bound to a different context/request binding"
                        .to_owned(),
                });
            }
            return Ok(IdempotencyOutcome::Replayed(existing));
        }

        tx.execute(
            "INSERT INTO sidecar_idempotency \
             (world_id, branch_id, idem_key, context_tick, context_phase, context_command_seq, \
              request_id, command_id, content_hash, proposal_id, approval_id, result_payload, \
              created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                &world_blob,
                &branch_blob,
                &key,
                tick,
                &phase,
                command_seq,
                input.request_id.as_deref(),
                input.command_id.as_deref(),
                &hash_blob,
                &proposal_blob,
                &approval_blob,
                &input.result_payload,
                now
            ],
        )?;
        tx.commit()?;
        Ok(IdempotencyOutcome::Created(IdempotencyRecord {
            context: input.context.clone(),
            key: input.key.clone(),
            request_id: input.request_id.clone(),
            command_id: input.command_id.clone(),
            content_hash: input.content_hash,
            proposal_id: input.proposal_id,
            approval_id: input.approval_id,
            result_payload: input.result_payload.clone(),
            created_at: now,
        }))
    }

    /// Look up a stored idempotency record without mutating it.
    pub fn get_idempotency(
        &self,
        world_id: WorldId,
        branch_id: BranchId,
        key: &IdempotencyKey,
    ) -> Result<Option<IdempotencyRecord>, PersistenceError> {
        let world_blob = world_id.as_bytes().to_vec();
        let branch_blob = branch_id.as_bytes().to_vec();
        let conn = self.conn()?;
        let row = load_idempotency_row_with_conn(&conn, &world_blob, &branch_blob, key.as_str())?;
        match row {
            Some((
                world_blob,
                branch_blob,
                tick,
                phase,
                command_seq,
                request_id,
                command_id,
                hash_blob,
                proposal_blob,
                approval_blob,
                result_payload,
                created_at,
            )) => Ok(Some(IdempotencyRecord {
                context: SidecarContext::new(
                    super::world_id_from_blob(&world_blob)?,
                    super::branch_id_from_blob(&branch_blob)?,
                    i64_to_u64(tick, "idempotency.context_tick")?,
                    phase,
                    i64_to_u64(command_seq, "idempotency.context_command_seq")?,
                )?,
                key: key.clone(),
                request_id,
                command_id,
                content_hash: digest_from_blob(&hash_blob)?,
                proposal_id: proposal_blob
                    .as_deref()
                    .map(proposal_id_from_blob)
                    .transpose()?,
                approval_id: approval_blob
                    .as_deref()
                    .map(approval_id_from_blob)
                    .transpose()?,
                result_payload,
                created_at,
            })),
            None => Ok(None),
        }
    }
}

type IdempotencyRaw = (
    Vec<u8>,
    Vec<u8>,
    i64,
    String,
    i64,
    Option<String>,
    Option<String>,
    Vec<u8>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Vec<u8>,
    i64,
);

fn load_idempotency_row_with_conn(
    conn: &rusqlite::Connection,
    world_blob: &[u8],
    branch_blob: &[u8],
    key: &str,
) -> Result<Option<IdempotencyRaw>, PersistenceError> {
    let row = conn
        .query_row(
            "SELECT world_id, branch_id, context_tick, context_phase, context_command_seq, \
                    request_id, command_id, content_hash, proposal_id, approval_id, \
                    result_payload, created_at \
             FROM sidecar_idempotency \
             WHERE world_id = ?1 AND branch_id = ?2 AND idem_key = ?3",
            params![world_blob, branch_blob, key],
            map_idempotency_row,
        )
        .optional()?;
    Ok(row)
}

fn load_idempotency_tx(
    tx: &rusqlite::Transaction<'_>,
    world_blob: &[u8],
    branch_blob: &[u8],
    key: &str,
    key_value: &IdempotencyKey,
) -> Result<Option<IdempotencyRecord>, PersistenceError> {
    let row = tx
        .query_row(
            "SELECT world_id, branch_id, context_tick, context_phase, context_command_seq, \
                    request_id, command_id, content_hash, proposal_id, approval_id, \
                    result_payload, created_at \
             FROM sidecar_idempotency \
             WHERE world_id = ?1 AND branch_id = ?2 AND idem_key = ?3",
            params![world_blob, branch_blob, key],
            map_idempotency_row,
        )
        .optional()?;
    let Some((
        world_blob,
        branch_blob,
        tick,
        phase,
        command_seq,
        request_id,
        command_id,
        hash_blob,
        proposal_blob,
        approval_blob,
        result_payload,
        created_at,
    )) = row
    else {
        return Ok(None);
    };
    Ok(Some(IdempotencyRecord {
        context: SidecarContext::new(
            super::world_id_from_blob(&world_blob)?,
            super::branch_id_from_blob(&branch_blob)?,
            i64_to_u64(tick, "idempotency.context_tick")?,
            phase,
            i64_to_u64(command_seq, "idempotency.context_command_seq")?,
        )?,
        key: key_value.clone(),
        request_id,
        command_id,
        content_hash: digest_from_blob(&hash_blob)?,
        proposal_id: proposal_blob
            .as_deref()
            .map(proposal_id_from_blob)
            .transpose()?,
        approval_id: approval_blob
            .as_deref()
            .map(approval_id_from_blob)
            .transpose()?,
        result_payload,
        created_at,
    }))
}

fn map_idempotency_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<IdempotencyRaw> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
        row.get(11)?,
    ))
}
