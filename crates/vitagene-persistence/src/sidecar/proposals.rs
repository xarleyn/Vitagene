//! Sidecar proposals: reviewed interventions stored outside manifests/state
//! hashes with explicit open/consumed/revoked/expired lifecycle.

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use vitagene_protocol::sim_v2::{
    IdempotencyKey, InterventionProposalV1, PreconditionsV1, ProposalId,
};
use vitagene_protocol::{BranchId, Digest, WorldId};

use super::{
    SIDECAR_MAX_OPAQUE_PAYLOAD_BYTES, SidecarContext, branch_id_from_blob, context_columns,
    digest_from_blob, i64_to_u64, proposal_id_from_blob, reject_sensitive_text, u64_to_i64,
    world_id_from_blob,
};
use crate::catalog::Catalog;
use crate::error::PersistenceError;

/// Lifecycle state of a stored proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposalState {
    Open,
    Consumed,
    Revoked,
    Expired,
}

impl ProposalState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Consumed => "consumed",
            Self::Revoked => "revoked",
            Self::Expired => "expired",
        }
    }

    fn parse(value: &str) -> Result<Self, PersistenceError> {
        match value {
            "open" => Ok(Self::Open),
            "consumed" => Ok(Self::Consumed),
            "revoked" => Ok(Self::Revoked),
            "expired" => Ok(Self::Expired),
            other => Err(PersistenceError::InvalidCatalogData(format!(
                "invalid sidecar proposal state {other}"
            ))),
        }
    }
}

/// Stored proposal metadata indexed for query and lifecycle transitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredProposal {
    pub proposal_id: ProposalId,
    pub content_hash: Digest,
    pub context: SidecarContext,
    pub preconditions: PreconditionsV1,
    pub idempotency_key: IdempotencyKey,
    /// 1 = genome injection, 2 = genome replacement, 3 = environment edit.
    pub intervention_kind: u16,
    /// Protocol `SelectionOriginV1` numeric tag (1..=5).
    pub selection_origin: u16,
    pub state: ProposalState,
    pub expires_at_tick: u64,
    pub created_at: i64,
}

impl Catalog {
    /// Store a validated proposal bound to `context`; expiry is a tick boundary.
    pub fn store_proposal(
        &self,
        context: &SidecarContext,
        proposal: &InterventionProposalV1,
        expires_at_tick: u64,
    ) -> Result<StoredProposal, PersistenceError> {
        context.validate()?;
        proposal.validate()?;
        if proposal.preconditions.world_id != context.world_id
            || proposal.preconditions.branch_id != context.branch_id
        {
            return Err(PersistenceError::SidecarConflict {
                kind: "proposal",
                id: proposal.proposal_id.to_hex(),
                reason: "proposal preconditions world/branch do not match context".to_owned(),
            });
        }
        if expires_at_tick <= context.tick {
            return Err(PersistenceError::InvalidRequest(
                "proposal expires_at_tick must be greater than the storing context tick".to_owned(),
            ));
        }
        reject_sensitive_text(
            proposal.idempotency_key.as_str(),
            "proposal.idempotency_key",
        )?;
        let (world_blob, branch_blob, tick, phase, command_seq) = context_columns(context)?;
        let proposal_blob = proposal.proposal_id.as_bytes().to_vec();
        let content_blob = proposal.content_hash.as_bytes().to_vec();
        let expected_hash_blob = proposal
            .preconditions
            .expected_state_hash
            .map(|hash| hash.as_bytes().to_vec());
        let world_epoch = u64_to_i64(proposal.preconditions.world_epoch, "proposal.world_epoch")?;
        let expected_tick = u64_to_i64(
            proposal.preconditions.expected_tick,
            "proposal.expected_tick",
        )?;
        let expected_revision = u64_to_i64(
            proposal.preconditions.expected_revision,
            "proposal.expected_revision",
        )?;
        let expires_i64 = u64_to_i64(expires_at_tick, "proposal.expires_at_tick")?;
        let kind = proposal.intervention.provenance_kind().as_u16() as i64;
        let origin = proposal.intervention.selection_origin().as_u16() as i64;
        let idem = proposal.idempotency_key.as_str().to_owned();
        let proposal_bytes = proposal.encode()?;
        if proposal_bytes.is_empty() || proposal_bytes.len() > SIDECAR_MAX_OPAQUE_PAYLOAD_BYTES {
            return Err(PersistenceError::SizeLimitExceeded {
                context: "proposal.payload",
                actual: proposal_bytes.len() as u64,
                limit: SIDECAR_MAX_OPAQUE_PAYLOAD_BYTES as u64,
            });
        }
        let now = crate::catalog::unix_now();

        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<Vec<u8>> = tx
            .query_row(
                "SELECT proposal_id FROM sidecar_proposals WHERE proposal_id = ?1",
                params![&proposal_blob],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Err(PersistenceError::SidecarConflict {
                kind: "proposal",
                id: proposal.proposal_id.to_hex(),
                reason: "proposal id already exists".to_owned(),
            });
        }
        let existing_key: Option<Vec<u8>> = tx
            .query_row(
                "SELECT proposal_id FROM sidecar_proposals \
                 WHERE world_id = ?1 AND branch_id = ?2 AND idempotency_key = ?3",
                params![&world_blob, &branch_blob, &idem],
                |row| row.get(0),
            )
            .optional()?;
        if existing_key.is_some() {
            return Err(PersistenceError::SidecarConflict {
                kind: "proposal",
                id: proposal.proposal_id.to_hex(),
                reason: "proposal idempotency_key is already bound for this world/branch"
                    .to_owned(),
            });
        }
        tx.execute(
            "INSERT INTO sidecar_proposals \
             (proposal_id, content_hash, world_id, branch_id, context_tick, context_phase, \
              context_command_seq, world_epoch, expected_tick, expected_revision, \
              expected_state_hash, idempotency_key, intervention_kind, selection_origin, \
              proposal_state, expires_at_tick, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 'open', ?15, ?16)",
            params![
                &proposal_blob,
                &content_blob,
                &world_blob,
                &branch_blob,
                tick,
                &phase,
                command_seq,
                world_epoch,
                expected_tick,
                expected_revision,
                &expected_hash_blob,
                &idem,
                kind,
                origin,
                expires_i64,
                now
            ],
        )?;
        tx.execute(
            "INSERT INTO sidecar_proposal_payloads (proposal_id, proposal_bytes, created_at) \
             VALUES (?1, ?2, ?3)",
            params![&proposal_blob, &proposal_bytes, now],
        )?;
        tx.commit()?;
        Ok(StoredProposal {
            proposal_id: proposal.proposal_id,
            content_hash: proposal.content_hash,
            context: context.clone(),
            preconditions: proposal.preconditions.clone(),
            idempotency_key: proposal.idempotency_key.clone(),
            intervention_kind: kind as u16,
            selection_origin: origin as u16,
            state: ProposalState::Open,
            expires_at_tick,
            created_at: now,
        })
    }

    /// Load a proposal by id (including its current lifecycle state).
    pub fn get_proposal(
        &self,
        proposal_id: ProposalId,
    ) -> Result<StoredProposal, PersistenceError> {
        let conn = self.conn()?;
        get_proposal_with_conn(&conn, proposal_id)
    }

    /// Load the canonical stored proposal payload and verify it against the
    /// indexed metadata row.
    pub fn get_proposal_payload(
        &self,
        proposal_id: ProposalId,
    ) -> Result<InterventionProposalV1, PersistenceError> {
        let conn = self.conn()?;
        let row = conn
            .query_row(
                "SELECT proposal_bytes FROM sidecar_proposal_payloads WHERE proposal_id = ?1",
                params![proposal_id.as_bytes().as_slice()],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()?;
        let Some(bytes) = row else {
            return Err(PersistenceError::SidecarNotFound {
                kind: "proposal_payload",
                id: proposal_id.to_hex(),
            });
        };
        let proposal = InterventionProposalV1::decode(&bytes)?;
        if proposal.proposal_id != proposal_id {
            return Err(PersistenceError::InvalidCatalogData(
                "stored proposal payload id does not match row id".to_owned(),
            ));
        }
        let stored = get_proposal_with_conn(&conn, proposal_id)?;
        if stored.content_hash != proposal.content_hash {
            return Err(PersistenceError::InvalidCatalogData(
                "stored proposal payload content hash does not match row".to_owned(),
            ));
        }
        Ok(proposal)
    }

    /// List proposals for a world/branch ordered by creation order.
    pub fn list_proposals(
        &self,
        world_id: WorldId,
        branch_id: BranchId,
    ) -> Result<Vec<StoredProposal>, PersistenceError> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT proposal_id, content_hash, world_id, branch_id, context_tick, \
                    context_phase, context_command_seq, world_epoch, expected_tick, \
                    expected_revision, expected_state_hash, idempotency_key, \
                    intervention_kind, selection_origin, proposal_state, expires_at_tick, \
                    created_at \
             FROM sidecar_proposals WHERE world_id = ?1 AND branch_id = ?2 \
             ORDER BY rowid ASC",
        )?;
        let rows = stmt.query_map(
            params![
                world_id.as_bytes().as_slice(),
                branch_id.as_bytes().as_slice()
            ],
            map_proposal_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Mark all open proposals with `expires_at_tick <= at_tick` as expired.
    pub fn expire_proposals(&self, at_tick: u64) -> Result<u64, PersistenceError> {
        let at_tick_i64 = u64_to_i64(at_tick, "proposal.expire_tick")?;
        let conn = self.conn()?;
        let changed = conn.execute(
            "UPDATE sidecar_proposals SET proposal_state = 'expired' \
             WHERE proposal_state = 'open' AND expires_at_tick <= ?1",
            [at_tick_i64],
        )?;
        Ok(changed as u64)
    }

    /// Revoke an open proposal; consumed/expired proposals cannot be revoked.
    pub fn revoke_proposal(&self, proposal_id: ProposalId) -> Result<(), PersistenceError> {
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id_blob = proposal_id.as_bytes().to_vec();
        let row: Option<String> = tx
            .query_row(
                "SELECT proposal_state FROM sidecar_proposals WHERE proposal_id = ?1",
                params![&id_blob],
                |row| row.get(0),
            )
            .optional()?;
        let Some(state) = row else {
            return Err(PersistenceError::SidecarNotFound {
                kind: "proposal",
                id: proposal_id.to_hex(),
            });
        };
        match ProposalState::parse(&state)? {
            ProposalState::Open => {
                tx.execute(
                    "UPDATE sidecar_proposals SET proposal_state = 'revoked' \
                     WHERE proposal_id = ?1",
                    params![&id_blob],
                )?;
                tx.commit()?;
                Ok(())
            }
            ProposalState::Revoked => Err(PersistenceError::SidecarRevoked {
                kind: "proposal",
                id: proposal_id.to_hex(),
            }),
            ProposalState::Consumed => Err(PersistenceError::SidecarConflict {
                kind: "proposal",
                id: proposal_id.to_hex(),
                reason: "proposal was already consumed".to_owned(),
            }),
            ProposalState::Expired => Err(PersistenceError::SidecarExpired {
                kind: "proposal",
                id: proposal_id.to_hex(),
            }),
        }
    }

    /// Consume a single-use open proposal at `at_tick`.
    pub fn consume_proposal(
        &self,
        proposal_id: ProposalId,
        at_tick: u64,
    ) -> Result<(), PersistenceError> {
        let at_tick_i64 = u64_to_i64(at_tick, "proposal.consume_tick")?;
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        consume_proposal_tx(&tx, proposal_id.as_bytes(), None, at_tick_i64)?;
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn consume_proposal_tx(
    tx: &Transaction<'_>,
    proposal_id_blob: &[u8],
    expected_content_hash: Option<&[u8]>,
    at_tick: i64,
) -> Result<(), PersistenceError> {
    let row: Option<(String, Vec<u8>, i64)> = tx
        .query_row(
            "SELECT proposal_state, content_hash, expires_at_tick \
             FROM sidecar_proposals WHERE proposal_id = ?1",
            params![proposal_id_blob],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((state_str, content_hash, expires_at)) = row else {
        return Err(PersistenceError::SidecarNotFound {
            kind: "proposal",
            id: hex16(proposal_id_blob),
        });
    };
    let id = hex16(proposal_id_blob);
    if let Some(expected) = expected_content_hash
        && expected != content_hash.as_slice()
    {
        return Err(PersistenceError::SidecarConflict {
            kind: "proposal",
            id,
            reason: "proposal content_hash does not match approval/content hash".to_owned(),
        });
    }
    match ProposalState::parse(&state_str)? {
        ProposalState::Open => {
            if at_tick >= expires_at {
                return Err(PersistenceError::SidecarExpired {
                    kind: "proposal",
                    id,
                });
            }
            tx.execute(
                "UPDATE sidecar_proposals SET proposal_state = 'consumed' \
                 WHERE proposal_id = ?1 AND proposal_state = 'open'",
                params![proposal_id_blob],
            )?;
            Ok(())
        }
        ProposalState::Consumed => Err(PersistenceError::SidecarConflict {
            kind: "proposal",
            id,
            reason: "proposal was already consumed".to_owned(),
        }),
        ProposalState::Revoked => Err(PersistenceError::SidecarRevoked {
            kind: "proposal",
            id,
        }),
        ProposalState::Expired => Err(PersistenceError::SidecarExpired {
            kind: "proposal",
            id,
        }),
    }
}

fn hex16(blob: &[u8]) -> String {
    let mut out = String::with_capacity(blob.len() * 2);
    for byte in blob {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn get_proposal_with_conn(
    conn: &rusqlite::Connection,
    proposal_id: ProposalId,
) -> Result<StoredProposal, PersistenceError> {
    let row = conn
        .query_row(
            "SELECT proposal_id, content_hash, world_id, branch_id, context_tick, \
                    context_phase, context_command_seq, world_epoch, expected_tick, \
                    expected_revision, expected_state_hash, idempotency_key, \
                    intervention_kind, selection_origin, proposal_state, expires_at_tick, \
                    created_at \
             FROM sidecar_proposals WHERE proposal_id = ?1",
            params![proposal_id.as_bytes().as_slice()],
            map_proposal_row,
        )
        .optional()?;
    let Some(row) = row else {
        return Err(PersistenceError::SidecarNotFound {
            kind: "proposal",
            id: proposal_id.to_hex(),
        });
    };
    row
}

type ProposalRowRaw = (
    Vec<u8>,
    Vec<u8>,
    Vec<u8>,
    Vec<u8>,
    i64,
    String,
    i64,
    i64,
    i64,
    i64,
    Option<Vec<u8>>,
    String,
    i64,
    i64,
    String,
    i64,
    i64,
);

fn map_proposal_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<StoredProposal, PersistenceError>> {
    let raw: ProposalRowRaw = (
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
        row.get(12)?,
        row.get(13)?,
        row.get(14)?,
        row.get(15)?,
        row.get(16)?,
    );
    Ok(parse_proposal_row(raw))
}

fn parse_proposal_row(raw: ProposalRowRaw) -> Result<StoredProposal, PersistenceError> {
    let (
        proposal_blob,
        content_blob,
        world_blob,
        branch_blob,
        tick,
        phase,
        command_seq,
        world_epoch,
        expected_tick,
        expected_revision,
        expected_hash_blob,
        idem,
        kind,
        origin,
        state,
        expires_at,
        created_at,
    ) = raw;
    let proposal_id = proposal_id_from_blob(&proposal_blob)?;
    let content_hash = digest_from_blob(&content_blob)?;
    let world_id = world_id_from_blob(&world_blob)?;
    let branch_id = branch_id_from_blob(&branch_blob)?;
    let context = SidecarContext::new(
        world_id,
        branch_id,
        i64_to_u64(tick, "proposal.context_tick")?,
        phase,
        i64_to_u64(command_seq, "proposal.context_command_seq")?,
    )?;
    let preconditions = PreconditionsV1 {
        world_id,
        branch_id,
        world_epoch: i64_to_u64(world_epoch, "proposal.world_epoch")?,
        expected_tick: i64_to_u64(expected_tick, "proposal.expected_tick")?,
        expected_revision: i64_to_u64(expected_revision, "proposal.expected_revision")?,
        expected_state_hash: expected_hash_blob
            .as_deref()
            .map(digest_from_blob)
            .transpose()?,
    };
    let idempotency_key = IdempotencyKey::new(idem)?;
    let intervention_kind = u16::try_from(kind).map_err(|_| {
        PersistenceError::InvalidCatalogData(format!("invalid proposal kind {kind}"))
    })?;
    let selection_origin = u16::try_from(origin).map_err(|_| {
        PersistenceError::InvalidCatalogData(format!("invalid selection origin {origin}"))
    })?;
    let state = ProposalState::parse(&state)?;
    let expires_at_tick = i64_to_u64(expires_at, "proposal.expires_at_tick")?;
    Ok(StoredProposal {
        proposal_id,
        content_hash,
        context,
        preconditions,
        idempotency_key,
        intervention_kind,
        selection_origin,
        state,
        expires_at_tick,
        created_at,
    })
}
