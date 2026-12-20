//! Sidecar approvals: trusted-local-UI issued, bound to proposal/content hash,
//! single-use and tick-expiring. Consumption is atomic with consuming the
//! referenced proposal.

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use vitagene_protocol::Digest;
use vitagene_protocol::sim_v2::{ActorId, ApprovalId, ApprovalV1, ProposalId};

use super::proposals::consume_proposal_tx;
use super::{
    SidecarContext, branch_id_from_blob, context_columns, digest_from_blob, i64_to_u64,
    proposal_id_from_blob, reject_sensitive_text, u64_to_i64, world_id_from_blob,
};
use crate::catalog::Catalog;
use crate::error::PersistenceError;

/// Lifecycle state of an approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalState {
    Active,
    Consumed,
    Revoked,
    Expired,
}

impl ApprovalState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Consumed => "consumed",
            Self::Revoked => "revoked",
            Self::Expired => "expired",
        }
    }

    fn parse(value: &str) -> Result<Self, PersistenceError> {
        match value {
            "active" => Ok(Self::Active),
            "consumed" => Ok(Self::Consumed),
            "revoked" => Ok(Self::Revoked),
            "expired" => Ok(Self::Expired),
            other => Err(PersistenceError::InvalidCatalogData(format!(
                "invalid sidecar approval state {other}"
            ))),
        }
    }
}

/// Stored approval with issuance context and lifecycle state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredApproval {
    pub approval: ApprovalV1,
    pub context: SidecarContext,
    pub state: ApprovalState,
    pub created_at: i64,
}

impl Catalog {
    /// Issue an approval from the trusted local UI.
    ///
    /// `trusted_local_ui` is a host-level policy assertion (never a wire field);
    /// `false` is rejected. The approval must reference an existing open
    /// proposal with the same `(proposal_id, content_hash)` and context.
    pub fn issue_approval(
        &self,
        context: &SidecarContext,
        approval: &ApprovalV1,
        trusted_local_ui: bool,
    ) -> Result<StoredApproval, PersistenceError> {
        context.validate()?;
        approval.validate()?;
        if !trusted_local_ui {
            return Err(PersistenceError::SidecarConflict {
                kind: "approval",
                id: approval.approval_id.to_hex(),
                reason: "approval requires trusted local UI origin".to_owned(),
            });
        }
        reject_sensitive_text(approval.approver.as_str(), "approval.approver")?;
        let (world_blob, branch_blob, tick, phase, command_seq) = context_columns(context)?;
        let approval_blob = approval.approval_id.as_bytes().to_vec();
        let proposal_blob = approval.proposal_id.as_bytes().to_vec();
        let content_blob = approval.content_hash.as_bytes().to_vec();
        let issued = u64_to_i64(approval.issued_at_tick, "approval.issued_at_tick")?;
        let expires = u64_to_i64(approval.expires_at_tick, "approval.expires_at_tick")?;
        let approver = approval.approver.as_str().to_owned();
        let now = crate::catalog::unix_now();

        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<Vec<u8>> = tx
            .query_row(
                "SELECT approval_id FROM sidecar_approvals WHERE approval_id = ?1",
                params![&approval_blob],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Err(PersistenceError::SidecarConflict {
                kind: "approval",
                id: approval.approval_id.to_hex(),
                reason: "approval id already exists".to_owned(),
            });
        }
        let proposal_row: Option<ProposalLookupRow> = tx
            .query_row(
                "SELECT content_hash, world_id, branch_id, proposal_state, expires_at_tick \
                 FROM sidecar_proposals WHERE proposal_id = ?1",
                params![&proposal_blob],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            proposal_hash,
            proposal_world,
            proposal_branch,
            proposal_state,
            proposal_expires,
        )) = proposal_row
        else {
            return Err(PersistenceError::SidecarNotFound {
                kind: "proposal",
                id: approval.proposal_id.to_hex(),
            });
        };
        if proposal_hash != content_blob {
            return Err(PersistenceError::SidecarConflict {
                kind: "approval",
                id: approval.approval_id.to_hex(),
                reason: "approval content_hash does not match proposal".to_owned(),
            });
        }
        if proposal_world != world_blob {
            return Err(PersistenceError::SidecarConflict {
                kind: "approval",
                id: approval.approval_id.to_hex(),
                reason: "approval context world does not match proposal".to_owned(),
            });
        }
        if proposal_branch != branch_blob {
            return Err(PersistenceError::SidecarConflict {
                kind: "approval",
                id: approval.approval_id.to_hex(),
                reason: "approval context branch does not match proposal".to_owned(),
            });
        }
        match proposal_state.as_str() {
            "open" => {}
            "revoked" => {
                return Err(PersistenceError::SidecarRevoked {
                    kind: "proposal",
                    id: approval.proposal_id.to_hex(),
                });
            }
            "expired" => {
                return Err(PersistenceError::SidecarExpired {
                    kind: "proposal",
                    id: approval.proposal_id.to_hex(),
                });
            }
            _ => {
                return Err(PersistenceError::SidecarConflict {
                    kind: "proposal",
                    id: approval.proposal_id.to_hex(),
                    reason: "proposal is not open".to_owned(),
                });
            }
        }
        if tick >= proposal_expires {
            return Err(PersistenceError::SidecarExpired {
                kind: "proposal",
                id: approval.proposal_id.to_hex(),
            });
        }
        tx.execute(
            "INSERT INTO sidecar_approvals \
             (approval_id, proposal_id, content_hash, approver, issued_at_tick, \
              expires_at_tick, single_use, world_id, branch_id, context_tick, context_phase, \
              context_command_seq, approval_state, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?9, ?10, ?11, 'active', ?12)",
            params![
                &approval_blob,
                &proposal_blob,
                &content_blob,
                &approver,
                issued,
                expires,
                &world_blob,
                &branch_blob,
                tick,
                &phase,
                command_seq,
                now
            ],
        )?;
        tx.commit()?;
        Ok(StoredApproval {
            approval: approval.clone(),
            context: context.clone(),
            state: ApprovalState::Active,
            created_at: now,
        })
    }

    /// Load an approval by id.
    pub fn get_approval(
        &self,
        approval_id: ApprovalId,
    ) -> Result<StoredApproval, PersistenceError> {
        let conn = self.conn()?;
        get_approval_with_conn(&conn, approval_id)
    }

    /// Mark active approvals expired when `expires_at_tick <= at_tick`.
    pub fn expire_approvals(&self, at_tick: u64) -> Result<u64, PersistenceError> {
        let at_tick_i64 = u64_to_i64(at_tick, "approval.expire_tick")?;
        let conn = self.conn()?;
        let changed = conn.execute(
            "UPDATE sidecar_approvals SET approval_state = 'expired' \
             WHERE approval_state = 'active' AND expires_at_tick <= ?1",
            [at_tick_i64],
        )?;
        Ok(changed as u64)
    }

    /// Revoke an active approval.
    pub fn revoke_approval(&self, approval_id: ApprovalId) -> Result<(), PersistenceError> {
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id_blob = approval_id.as_bytes().to_vec();
        let state: Option<String> = tx
            .query_row(
                "SELECT approval_state FROM sidecar_approvals WHERE approval_id = ?1",
                params![&id_blob],
                |row| row.get(0),
            )
            .optional()?;
        let Some(state) = state else {
            return Err(PersistenceError::SidecarNotFound {
                kind: "approval",
                id: approval_id.to_hex(),
            });
        };
        match ApprovalState::parse(&state)? {
            ApprovalState::Active => {
                tx.execute(
                    "UPDATE sidecar_approvals SET approval_state = 'revoked' \
                     WHERE approval_id = ?1",
                    params![&id_blob],
                )?;
                tx.commit()?;
                Ok(())
            }
            ApprovalState::Revoked => Err(PersistenceError::SidecarRevoked {
                kind: "approval",
                id: approval_id.to_hex(),
            }),
            ApprovalState::Expired => Err(PersistenceError::SidecarExpired {
                kind: "approval",
                id: approval_id.to_hex(),
            }),
            ApprovalState::Consumed => Err(PersistenceError::SidecarConflict {
                kind: "approval",
                id: approval_id.to_hex(),
                reason: "approval was already consumed".to_owned(),
            }),
        }
    }

    /// Atomically consume a single-use approval and its referenced proposal.
    ///
    /// Checks `(proposal_id, content_hash)` binding, world/branch context,
    /// tick expiry and single-use state before mutating anything. Any failed
    /// check rolls back without consuming the approval or the proposal.
    pub fn consume_approval(
        &self,
        context: &SidecarContext,
        approval_id: ApprovalId,
        proposal_id: ProposalId,
        content_hash: Digest,
    ) -> Result<StoredApproval, PersistenceError> {
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::consume_approval_tx(&tx, context, approval_id, proposal_id, content_hash)?;
        let stored = get_approval_with_conn(&tx, approval_id)?;
        tx.commit()?;
        Ok(stored)
    }

    pub(crate) fn consume_approval_tx(
        tx: &rusqlite::Transaction<'_>,
        context: &SidecarContext,
        approval_id: ApprovalId,
        proposal_id: ProposalId,
        content_hash: Digest,
    ) -> Result<(), PersistenceError> {
        context.validate()?;
        let (world_blob, branch_blob, tick, _phase, _command_seq) = context_columns(context)?;
        let approval_blob = approval_id.as_bytes().to_vec();
        let proposal_blob = proposal_id.as_bytes().to_vec();
        let content_blob = content_hash.as_bytes().to_vec();

        let row: Option<ApprovalConsumeRow> = tx
            .query_row(
                "SELECT proposal_id, content_hash, approval_state, expires_at_tick, \
                        issued_at_tick, world_id, branch_id \
                 FROM sidecar_approvals WHERE approval_id = ?1",
                params![&approval_blob],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            stored_proposal,
            stored_hash,
            state,
            expires_at,
            issued_at,
            stored_world,
            stored_branch,
        )) = row
        else {
            return Err(PersistenceError::SidecarNotFound {
                kind: "approval",
                id: approval_id.to_hex(),
            });
        };
        if stored_world != world_blob {
            return Err(PersistenceError::SidecarConflict {
                kind: "approval",
                id: approval_id.to_hex(),
                reason: "approval world context does not match".to_owned(),
            });
        }
        if stored_branch != branch_blob {
            return Err(PersistenceError::SidecarConflict {
                kind: "approval",
                id: approval_id.to_hex(),
                reason: "approval branch context does not match".to_owned(),
            });
        }
        if stored_proposal != proposal_blob {
            return Err(PersistenceError::SidecarConflict {
                kind: "approval",
                id: approval_id.to_hex(),
                reason: "approval proposal_id does not match".to_owned(),
            });
        }
        if stored_hash != content_blob {
            return Err(PersistenceError::SidecarConflict {
                kind: "approval",
                id: approval_id.to_hex(),
                reason: "approval content_hash does not match".to_owned(),
            });
        }
        if tick < issued_at {
            return Err(PersistenceError::SidecarConflict {
                kind: "approval",
                id: approval_id.to_hex(),
                reason: "approval cannot be consumed before issued_at_tick".to_owned(),
            });
        }
        match ApprovalState::parse(&state)? {
            ApprovalState::Active => {}
            ApprovalState::Consumed => {
                return Err(PersistenceError::SidecarConflict {
                    kind: "approval",
                    id: approval_id.to_hex(),
                    reason: "approval is single-use and was already consumed".to_owned(),
                });
            }
            ApprovalState::Revoked => {
                return Err(PersistenceError::SidecarRevoked {
                    kind: "approval",
                    id: approval_id.to_hex(),
                });
            }
            ApprovalState::Expired => {
                return Err(PersistenceError::SidecarExpired {
                    kind: "approval",
                    id: approval_id.to_hex(),
                });
            }
        }
        if tick >= expires_at {
            return Err(PersistenceError::SidecarExpired {
                kind: "approval",
                id: approval_id.to_hex(),
            });
        }
        // Consume proposal atomically; a failure rolls back the transaction.
        consume_proposal_tx(tx, &proposal_blob, Some(&content_blob), tick)?;
        tx.execute(
            "UPDATE sidecar_approvals SET approval_state = 'consumed' \
             WHERE approval_id = ?1 AND approval_state = 'active'",
            params![&approval_blob],
        )?;
        Ok(())
    }
}

type ProposalLookupRow = (Vec<u8>, Vec<u8>, Vec<u8>, String, i64);

type ApprovalConsumeRow = (Vec<u8>, Vec<u8>, String, i64, i64, Vec<u8>, Vec<u8>);

fn get_approval_with_conn(
    conn: &rusqlite::Connection,
    approval_id: ApprovalId,
) -> Result<StoredApproval, PersistenceError> {
    let row = conn
        .query_row(
            "SELECT approval_id, proposal_id, content_hash, approver, issued_at_tick, \
                    expires_at_tick, single_use, world_id, branch_id, context_tick, \
                    context_phase, context_command_seq, approval_state, created_at \
             FROM sidecar_approvals WHERE approval_id = ?1",
            params![approval_id.as_bytes().as_slice()],
            |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, Vec<u8>>(7)?,
                    row.get::<_, Vec<u8>>(8)?,
                    row.get::<_, i64>(9)?,
                    row.get::<_, String>(10)?,
                    row.get::<_, i64>(11)?,
                    row.get::<_, String>(12)?,
                    row.get::<_, i64>(13)?,
                ))
            },
        )
        .optional()?;
    let Some((
        id_blob,
        proposal_blob,
        hash_blob,
        approver,
        issued_at,
        expires_at,
        single_use,
        world_blob,
        branch_blob,
        tick,
        phase,
        command_seq,
        state,
        created_at,
    )) = row
    else {
        return Err(PersistenceError::SidecarNotFound {
            kind: "approval",
            id: approval_id.to_hex(),
        });
    };
    let approval = ApprovalV1 {
        approval_id: super::approval_id_from_blob(&id_blob)?,
        proposal_id: proposal_id_from_blob(&proposal_blob)?,
        content_hash: digest_from_blob(&hash_blob)?,
        approver: ActorId::new(approver)?,
        issued_at_tick: i64_to_u64(issued_at, "approval.issued_at_tick")?,
        expires_at_tick: i64_to_u64(expires_at, "approval.expires_at_tick")?,
        single_use: single_use != 0,
    };
    let context = SidecarContext::new(
        world_id_from_blob(&world_blob)?,
        branch_id_from_blob(&branch_blob)?,
        i64_to_u64(tick, "approval.context_tick")?,
        phase,
        i64_to_u64(command_seq, "approval.context_command_seq")?,
    )?;
    Ok(StoredApproval {
        approval,
        context,
        state: ApprovalState::parse(&state)?,
        created_at,
    })
}
