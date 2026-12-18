//! Sidecar provenance/audit records: canonical protocol bytes plus indexed
//! context binding. Provenance rows are immutable audit entries.

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use vitagene_protocol::sim_v2::{ProposalId, ProvenanceRecordV1};
use vitagene_protocol::{BranchId, WorldId};

use super::{
    SIDECAR_MAX_ID_TEXT_BYTES, SIDECAR_MAX_OPAQUE_PAYLOAD_BYTES, SidecarContext,
    branch_id_from_blob, context_columns, i64_to_u64, reject_sensitive_text, u64_to_i64,
    validate_metadata_text, validate_opaque_payload, world_id_from_blob,
};
use crate::catalog::Catalog;
use crate::error::PersistenceError;

/// Stored provenance row with its execution context and audit id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenanceRecordRow {
    pub id: i64,
    pub context: SidecarContext,
    pub record: ProvenanceRecordV1,
    pub created_at: i64,
}

/// Query filter for sidecar provenance records.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProvenanceFilter {
    pub world_id: Option<WorldId>,
    pub branch_id: Option<BranchId>,
    pub tick_min: Option<u64>,
    pub tick_max: Option<u64>,
    pub proposal_id: Option<ProposalId>,
    pub actor_id: Option<String>,
}

impl Catalog {
    /// Append an immutable provenance/audit record bound to `context`.
    ///
    /// The canonical [`ProvenanceRecordV1`] bytes are stored; no prompt,
    /// secret or free-form model content is accepted by this record.
    pub fn put_provenance(
        &self,
        context: &SidecarContext,
        record: &ProvenanceRecordV1,
    ) -> Result<i64, PersistenceError> {
        context.validate()?;
        record.validate()?;
        if record.world_id != context.world_id || record.branch_id != context.branch_id {
            return Err(PersistenceError::SidecarConflict {
                kind: "provenance",
                id: context.world_id.to_hex(),
                reason: "record world/branch does not match sidecar context".to_owned(),
            });
        }
        if record.applied_at_tick != context.tick {
            return Err(PersistenceError::SidecarConflict {
                kind: "provenance",
                id: record.proposal_id.to_hex(),
                reason: "record applied_at_tick does not match sidecar context tick".to_owned(),
            });
        }
        reject_sensitive_text(record.actor_id.as_str(), "provenance.actor_id")?;
        reject_sensitive_text(
            record.idempotency_key.as_str(),
            "provenance.idempotency_key",
        )?;
        if let Some(actor) = match &record.client_identity {
            vitagene_protocol::sim_v2::ClientIdentityV1::Claimed(actor) => Some(actor),
            vitagene_protocol::sim_v2::ClientIdentityV1::Verified { actor, verifier } => {
                reject_sensitive_text(actor.as_str(), "provenance.client_identity.actor")?;
                reject_sensitive_text(verifier.as_str(), "provenance.client_identity.verifier")?;
                Some(actor)
            }
        } {
            reject_sensitive_text(actor.as_str(), "provenance.client_identity.actor")?;
        }
        if let Some(skill) = &record.skill {
            reject_sensitive_text(skill.skill_id.as_str(), "provenance.skill_id")?;
            if let Some(version) = &skill.version {
                reject_sensitive_text(version, "provenance.skill_version")?;
            }
        }
        let record_bytes = record.encode()?;
        validate_opaque_payload(
            &record_bytes,
            "provenance.record",
            SIDECAR_MAX_OPAQUE_PAYLOAD_BYTES,
        )?;
        let (world_blob, branch_blob, tick, phase, command_seq) = context_columns(context)?;
        let proposal_blob = record.proposal_id.as_bytes().to_vec();
        let approval_blob = record.approval.approval_id.as_bytes().to_vec();
        let content_hash_blob = record.content_hash.as_bytes().to_vec();
        let actor_id = record.actor_id.as_str().to_owned();
        let now = crate::catalog::unix_now();
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<i64> = tx
            .query_row(
                "SELECT provenance_id FROM sidecar_provenance \
                 WHERE world_id = ?1 AND branch_id = ?2 AND proposal_id = ?3 AND approval_id = ?4",
                params![&world_blob, &branch_blob, &proposal_blob, &approval_blob],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Err(PersistenceError::SidecarConflict {
                kind: "provenance",
                id: record.proposal_id.to_hex(),
                reason: "provenance record for proposal/approval already exists".to_owned(),
            });
        }
        tx.execute(
            "INSERT INTO sidecar_provenance \
             (world_id, branch_id, tick, phase, command_seq, proposal_id, approval_id, \
              content_hash, actor_id, record_bytes, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                &world_blob,
                &branch_blob,
                tick,
                &phase,
                command_seq,
                &proposal_blob,
                &approval_blob,
                &content_hash_blob,
                &actor_id,
                &record_bytes,
                now
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    /// Load one stored provenance record by audit id.
    pub fn get_provenance(&self, id: i64) -> Result<ProvenanceRecordRow, PersistenceError> {
        let conn = self.conn()?;
        let row = conn
            .query_row(
                "SELECT provenance_id, world_id, branch_id, tick, phase, command_seq, \
                        record_bytes, created_at FROM sidecar_provenance WHERE provenance_id = ?1",
                [id],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, Vec<u8>>(6)?,
                        row.get::<_, i64>(7)?,
                    ))
                },
            )
            .optional()?;
        let Some((id, world, branch, tick, phase, command_seq, bytes, created_at)) = row else {
            return Err(PersistenceError::SidecarNotFound {
                kind: "provenance",
                id: id.to_string(),
            });
        };
        let record = ProvenanceRecordV1::decode(&bytes)?;
        let context = SidecarContext::new(
            world_id_from_blob(&world)?,
            branch_id_from_blob(&branch)?,
            i64_to_u64(tick, "provenance.tick")?,
            phase,
            i64_to_u64(command_seq, "provenance.command_seq")?,
        )?;
        Ok(ProvenanceRecordRow {
            id,
            context,
            record,
            created_at,
        })
    }

    /// Query stored provenance rows with an optional context/proposal filter.
    pub fn query_provenance(
        &self,
        filter: &ProvenanceFilter,
    ) -> Result<Vec<ProvenanceRecordRow>, PersistenceError> {
        let world: Option<Vec<u8>> = filter.world_id.map(|id| id.as_bytes().to_vec());
        let branch: Option<Vec<u8>> = filter.branch_id.map(|id| id.as_bytes().to_vec());
        let tick_min: Option<i64> = filter
            .tick_min
            .map(|v| u64_to_i64(v, "provenance.tick_min"))
            .transpose()?;
        let tick_max: Option<i64> = filter
            .tick_max
            .map(|v| u64_to_i64(v, "provenance.tick_max"))
            .transpose()?;
        let proposal: Option<Vec<u8>> = filter.proposal_id.map(|id| id.as_bytes().to_vec());
        let actor = filter.actor_id.clone();
        if let Some(actor) = &actor {
            validate_metadata_text(actor, "provenance.actor_id", SIDECAR_MAX_ID_TEXT_BYTES)?;
        }
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT provenance_id, world_id, branch_id, tick, phase, command_seq, \
                    record_bytes, created_at FROM sidecar_provenance \
             WHERE (?1 IS NULL OR world_id = ?1) \
               AND (?2 IS NULL OR branch_id = ?2) \
               AND (?3 IS NULL OR tick >= ?3) \
               AND (?4 IS NULL OR tick <= ?4) \
               AND (?5 IS NULL OR proposal_id = ?5) \
               AND (?6 IS NULL OR actor_id = ?6) \
             ORDER BY provenance_id ASC",
        )?;
        let rows = stmt.query_map(
            params![world, branch, tick_min, tick_max, proposal, actor],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, Vec<u8>>(6)?,
                    row.get::<_, i64>(7)?,
                ))
            },
        )?;
        let mut result = Vec::new();
        for row in rows {
            let (id, world, branch, tick, phase, command_seq, bytes, created_at) = row?;
            let record = ProvenanceRecordV1::decode(&bytes)?;
            let context = SidecarContext::new(
                world_id_from_blob(&world)?,
                branch_id_from_blob(&branch)?,
                i64_to_u64(tick, "provenance.tick")?,
                phase,
                i64_to_u64(command_seq, "provenance.command_seq")?,
            )?;
            result.push(ProvenanceRecordRow {
                id,
                context,
                record,
                created_at,
            });
        }
        Ok(result)
    }
}
