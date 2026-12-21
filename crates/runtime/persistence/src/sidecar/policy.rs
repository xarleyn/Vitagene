//! Sidecar policy/capability grants: actor+capability bound to context, with
//! tick expiry, use limits, revocation and explicit consumption.

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use vitagene_protocol::sim_v2::ActorId;
use vitagene_protocol::{BranchId, WorldId};

use super::{
    SIDECAR_MAX_ID_TEXT_BYTES, SIDECAR_MAX_METADATA_TEXT_BYTES, SidecarContext,
    branch_id_from_blob, context_columns, i64_to_u64, reject_sensitive_text, u64_to_i64,
    validate_metadata_text, world_id_from_blob,
};
use crate::catalog::Catalog;
use crate::error::PersistenceError;

/// Input grant request for a capability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyGrant {
    pub grant_id: String,
    pub actor_id: ActorId,
    pub capability: String,
    pub context: SidecarContext,
    pub expires_at_tick: u64,
    pub max_uses: Option<u64>,
}

/// Lifecycle state of a policy grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyGrantState {
    Active,
    Revoked,
    Expired,
}

impl PolicyGrantState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Revoked => "revoked",
            Self::Expired => "expired",
        }
    }

    fn parse(value: &str) -> Result<Self, PersistenceError> {
        match value {
            "active" => Ok(Self::Active),
            "revoked" => Ok(Self::Revoked),
            "expired" => Ok(Self::Expired),
            other => Err(PersistenceError::InvalidCatalogData(format!(
                "invalid sidecar policy grant state {other}"
            ))),
        }
    }
}

/// Stored grant with use accounting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPolicyGrant {
    pub grant: PolicyGrant,
    pub uses: u64,
    pub state: PolicyGrantState,
    pub created_at: i64,
}

/// Filter for listing policy grants.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PolicyGrantQuery {
    pub world_id: Option<WorldId>,
    pub branch_id: Option<BranchId>,
    pub actor_id: Option<ActorId>,
    pub capability: Option<String>,
    pub include_inactive: bool,
}

impl Catalog {
    /// Create a capability grant. Duplicate grant ids are rejected.
    pub fn grant_policy(&self, grant: &PolicyGrant) -> Result<StoredPolicyGrant, PersistenceError> {
        grant.context.validate()?;
        validate_metadata_text(
            &grant.grant_id,
            "policy.grant_id",
            SIDECAR_MAX_ID_TEXT_BYTES,
        )?;
        validate_metadata_text(
            &grant.capability,
            "policy.capability",
            SIDECAR_MAX_METADATA_TEXT_BYTES,
        )?;
        reject_sensitive_text(grant.actor_id.as_str(), "policy.actor_id")?;
        if grant.expires_at_tick <= grant.context.tick {
            return Err(PersistenceError::InvalidRequest(
                "policy grant expires_at_tick must be greater than its context tick".to_owned(),
            ));
        }
        if grant.max_uses == Some(0) {
            return Err(PersistenceError::InvalidRequest(
                "policy grant max_uses must be greater than zero".to_owned(),
            ));
        }
        let (world_blob, branch_blob, tick, phase, command_seq) = context_columns(&grant.context)?;
        let expires = u64_to_i64(grant.expires_at_tick, "policy.expires_at_tick")?;
        let max_uses = grant
            .max_uses
            .map(|value| u64_to_i64(value, "policy.max_uses"))
            .transpose()?;
        let actor = grant.actor_id.as_str().to_owned();
        let now = crate::catalog::unix_now();
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT grant_id FROM sidecar_policy_grants WHERE grant_id = ?1",
                params![&grant.grant_id],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Err(PersistenceError::SidecarConflict {
                kind: "policy_grant",
                id: grant.grant_id.clone(),
                reason: "policy grant id already exists".to_owned(),
            });
        }
        tx.execute(
            "INSERT INTO sidecar_policy_grants \
             (grant_id, actor_id, capability, world_id, branch_id, context_tick, \
              context_phase, context_command_seq, expires_at_tick, max_uses, uses, \
              grant_state, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, 'active', ?11)",
            params![
                &grant.grant_id,
                &actor,
                &grant.capability,
                &world_blob,
                &branch_blob,
                tick,
                &phase,
                command_seq,
                expires,
                max_uses,
                now
            ],
        )?;
        tx.commit()?;
        Ok(StoredPolicyGrant {
            grant: grant.clone(),
            uses: 0,
            state: PolicyGrantState::Active,
            created_at: now,
        })
    }

    /// Load a grant by id.
    pub fn get_policy_grant(&self, grant_id: &str) -> Result<StoredPolicyGrant, PersistenceError> {
        let conn = self.conn()?;
        let row = conn
            .query_row(
                "SELECT grant_id, actor_id, capability, world_id, branch_id, context_tick, \
                        context_phase, context_command_seq, expires_at_tick, max_uses, uses, \
                        grant_state, created_at \
                 FROM sidecar_policy_grants WHERE grant_id = ?1",
                params![grant_id],
                map_grant_row,
            )
            .optional()?;
        let Some(row) = row else {
            return Err(PersistenceError::SidecarNotFound {
                kind: "policy_grant",
                id: grant_id.to_owned(),
            });
        };
        row
    }

    /// Query grants by optional world/branch/actor/capability.
    pub fn query_policy_grants(
        &self,
        query: &PolicyGrantQuery,
    ) -> Result<Vec<StoredPolicyGrant>, PersistenceError> {
        if let Some(capability) = &query.capability {
            validate_metadata_text(
                capability,
                "policy.capability",
                SIDECAR_MAX_METADATA_TEXT_BYTES,
            )?;
        }
        let actor = query
            .actor_id
            .as_ref()
            .map(|actor| actor.as_str().to_owned());
        if let Some(actor) = &actor {
            reject_sensitive_text(actor, "policy.actor_id")?;
        }
        let world: Option<Vec<u8>> = query.world_id.map(|id| id.as_bytes().to_vec());
        let branch: Option<Vec<u8>> = query.branch_id.map(|id| id.as_bytes().to_vec());
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT grant_id, actor_id, capability, world_id, branch_id, context_tick, \
                    context_phase, context_command_seq, expires_at_tick, max_uses, uses, \
                    grant_state, created_at \
             FROM sidecar_policy_grants \
             WHERE (?1 IS NULL OR world_id = ?1) \
               AND (?2 IS NULL OR branch_id = ?2) \
               AND (?3 IS NULL OR actor_id = ?3) \
               AND (?4 IS NULL OR capability = ?4) \
               AND (?5 = 1 OR grant_state = 'active') \
             ORDER BY rowid ASC",
        )?;
        let rows = stmt.query_map(
            params![
                world,
                branch,
                actor,
                query.capability,
                if query.include_inactive { 1i64 } else { 0i64 }
            ],
            map_grant_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Mark active grants expired when `expires_at_tick <= at_tick`.
    pub fn expire_policy_grants(&self, at_tick: u64) -> Result<u64, PersistenceError> {
        let at_tick_i64 = u64_to_i64(at_tick, "policy.expire_tick")?;
        let conn = self.conn()?;
        let changed = conn.execute(
            "UPDATE sidecar_policy_grants SET grant_state = 'expired' \
             WHERE grant_state = 'active' AND expires_at_tick <= ?1",
            [at_tick_i64],
        )?;
        Ok(changed as u64)
    }

    /// Revoke a grant; subsequently consuming it returns `SidecarRevoked`.
    pub fn revoke_policy_grant(&self, grant_id: &str) -> Result<(), PersistenceError> {
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state: Option<String> = tx
            .query_row(
                "SELECT grant_state FROM sidecar_policy_grants WHERE grant_id = ?1",
                params![grant_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(state) = state else {
            return Err(PersistenceError::SidecarNotFound {
                kind: "policy_grant",
                id: grant_id.to_owned(),
            });
        };
        match PolicyGrantState::parse(&state)? {
            PolicyGrantState::Active => {
                tx.execute(
                    "UPDATE sidecar_policy_grants SET grant_state = 'revoked' \
                     WHERE grant_id = ?1",
                    params![grant_id],
                )?;
                tx.commit()?;
                Ok(())
            }
            PolicyGrantState::Revoked => Err(PersistenceError::SidecarRevoked {
                kind: "policy_grant",
                id: grant_id.to_owned(),
            }),
            PolicyGrantState::Expired => Err(PersistenceError::SidecarExpired {
                kind: "policy_grant",
                id: grant_id.to_owned(),
            }),
        }
    }

    /// Consume one use of a grant if actor, capability and full context match,
    /// the grant is active and not expired/use-exhausted.
    pub fn consume_policy_grant(
        &self,
        grant_id: &str,
        context: &SidecarContext,
        actor_id: &ActorId,
        capability: &str,
    ) -> Result<StoredPolicyGrant, PersistenceError> {
        context.validate()?;
        validate_metadata_text(
            capability,
            "policy.capability",
            SIDECAR_MAX_METADATA_TEXT_BYTES,
        )?;
        reject_sensitive_text(actor_id.as_str(), "policy.actor_id")?;
        let (world_blob, branch_blob, tick, phase, command_seq) = context_columns(context)?;
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<PolicyConsumeRow> = tx
            .query_row(
                "SELECT grant_id, actor_id, capability, world_id, branch_id, context_phase, \
                        context_tick, context_command_seq, max_uses, uses, grant_state, \
                        expires_at_tick, created_at \
                 FROM sidecar_policy_grants WHERE grant_id = ?1",
                params![grant_id],
                |row| {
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
                        row.get(12)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            stored_id,
            stored_actor,
            stored_cap,
            stored_world,
            stored_branch,
            stored_phase,
            stored_tick,
            stored_seq,
            max_uses,
            uses,
            state_str,
            expires_at,
            created_at,
        )) = row
        else {
            return Err(PersistenceError::SidecarNotFound {
                kind: "policy_grant",
                id: grant_id.to_owned(),
            });
        };
        if stored_actor != actor_id.as_str() || stored_cap != capability {
            return Err(PersistenceError::SidecarConflict {
                kind: "policy_grant",
                id: grant_id.to_owned(),
                reason: "grant actor or capability does not match".to_owned(),
            });
        }
        if stored_world != world_blob
            || stored_branch != branch_blob
            || stored_tick != tick
            || stored_phase != phase
            || stored_seq != command_seq
        {
            return Err(PersistenceError::SidecarConflict {
                kind: "policy_grant",
                id: grant_id.to_owned(),
                reason: "grant context binding does not match".to_owned(),
            });
        }
        match PolicyGrantState::parse(&state_str)? {
            PolicyGrantState::Active => {}
            PolicyGrantState::Revoked => {
                return Err(PersistenceError::SidecarRevoked {
                    kind: "policy_grant",
                    id: grant_id.to_owned(),
                });
            }
            PolicyGrantState::Expired => {
                return Err(PersistenceError::SidecarExpired {
                    kind: "policy_grant",
                    id: grant_id.to_owned(),
                });
            }
        }
        if tick >= expires_at {
            return Err(PersistenceError::SidecarExpired {
                kind: "policy_grant",
                id: grant_id.to_owned(),
            });
        }
        if let Some(limit) = max_uses
            && uses >= limit
        {
            return Err(PersistenceError::SidecarConflict {
                kind: "policy_grant",
                id: grant_id.to_owned(),
                reason: "grant use limit exhausted".to_owned(),
            });
        }
        let new_uses = uses + 1;
        tx.execute(
            "UPDATE sidecar_policy_grants SET uses = ?1 WHERE grant_id = ?2",
            params![new_uses, &stored_id],
        )?;
        tx.commit()?;
        Ok(StoredPolicyGrant {
            grant: PolicyGrant {
                grant_id: stored_id,
                actor_id: ActorId::new(stored_actor)?,
                capability: stored_cap,
                context: context.clone(),
                expires_at_tick: i64_to_u64(expires_at, "policy.expires_at_tick")?,
                max_uses: max_uses
                    .map(|value| i64_to_u64(value, "policy.max_uses"))
                    .transpose()?,
            },
            uses: i64_to_u64(new_uses, "policy.uses")?,
            state: PolicyGrantState::Active,
            created_at,
        })
    }

    /// Find the first active, unconsumed capability grant matching
    /// `(world_id, branch_id, actor_id, capability)` that is valid at
    /// `at_tick`. This is a non-consuming pre-check used by the host before it
    /// commits world changes; the grant context's original tick/phase/seq are
    /// audit metadata, not an exact operation binding.
    pub fn find_policy_grant_at(
        &self,
        world_id: WorldId,
        branch_id: BranchId,
        actor_id: &ActorId,
        capability: &str,
        at_tick: u64,
    ) -> Result<Option<StoredPolicyGrant>, PersistenceError> {
        validate_metadata_text(
            capability,
            "policy.capability",
            SIDECAR_MAX_METADATA_TEXT_BYTES,
        )?;
        reject_sensitive_text(actor_id.as_str(), "policy.actor_id")?;
        let at_tick_i64 = u64_to_i64(at_tick, "policy.at_tick")?;
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT grant_id, actor_id, capability, world_id, branch_id, context_tick, \
                    context_phase, context_command_seq, expires_at_tick, max_uses, uses, \
                    grant_state, created_at \
             FROM sidecar_policy_grants \
             WHERE actor_id = ?1 AND capability = ?2 AND world_id = ?3 AND branch_id = ?4 \
               AND grant_state = 'active' AND expires_at_tick > ?5 \
               AND (max_uses IS NULL OR uses < max_uses) \
             ORDER BY rowid ASC",
        )?;
        let mut rows = stmt.query_map(
            params![
                actor_id.as_str(),
                capability,
                world_id.as_bytes().as_slice(),
                branch_id.as_bytes().as_slice(),
                at_tick_i64
            ],
            map_grant_row,
        )?;
        match rows.next() {
            Some(row) => Ok(Some(row??)),
            None => Ok(None),
        }
    }

    /// Consume one use of a matching active grant at `at_tick` (checked
    /// against the grant's expiry and use limit), updating all rows
    /// atomically. Fails without mutation when the grant is inactive,
    /// expired, exhausted, or bound to a different world/branch/actor/cap.
    pub fn consume_policy_grant_at(
        &self,
        grant_id: &str,
        world_id: WorldId,
        branch_id: BranchId,
        actor_id: &ActorId,
        capability: &str,
        at_tick: u64,
    ) -> Result<StoredPolicyGrant, PersistenceError> {
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let grant = Self::consume_policy_grant_at_tx(
            &tx, grant_id, world_id, branch_id, actor_id, capability, at_tick,
        )?;
        tx.commit()?;
        Ok(grant)
    }

    pub(crate) fn consume_policy_grant_at_tx(
        tx: &rusqlite::Transaction<'_>,
        grant_id: &str,
        world_id: WorldId,
        branch_id: BranchId,
        actor_id: &ActorId,
        capability: &str,
        at_tick: u64,
    ) -> Result<StoredPolicyGrant, PersistenceError> {
        validate_metadata_text(
            capability,
            "policy.capability",
            SIDECAR_MAX_METADATA_TEXT_BYTES,
        )?;
        reject_sensitive_text(actor_id.as_str(), "policy.actor_id")?;
        let at_tick_i64 = u64_to_i64(at_tick, "policy.at_tick")?;
        let world_blob = world_id.as_bytes().to_vec();
        let branch_blob = branch_id.as_bytes().to_vec();
        let row: Option<PolicyConsumeRow> = tx
            .query_row(
                "SELECT grant_id, actor_id, capability, world_id, branch_id, context_phase, \
                        context_tick, context_command_seq, max_uses, uses, grant_state, \
                        expires_at_tick, created_at \
                 FROM sidecar_policy_grants WHERE grant_id = ?1",
                params![grant_id],
                |row| {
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
                        row.get(12)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            stored_id,
            stored_actor,
            stored_cap,
            stored_world,
            stored_branch,
            stored_phase,
            stored_tick,
            stored_seq,
            max_uses,
            uses,
            state_str,
            expires_at,
            created_at,
        )) = row
        else {
            return Err(PersistenceError::SidecarNotFound {
                kind: "policy_grant",
                id: grant_id.to_owned(),
            });
        };
        if stored_actor != actor_id.as_str() || stored_cap != capability {
            return Err(PersistenceError::SidecarConflict {
                kind: "policy_grant",
                id: grant_id.to_owned(),
                reason: "grant actor or capability does not match".to_owned(),
            });
        }
        if stored_world != world_blob || stored_branch != branch_blob {
            return Err(PersistenceError::SidecarConflict {
                kind: "policy_grant",
                id: grant_id.to_owned(),
                reason: "grant world/branch binding does not match".to_owned(),
            });
        }
        match PolicyGrantState::parse(&state_str)? {
            PolicyGrantState::Active => {}
            PolicyGrantState::Revoked => {
                return Err(PersistenceError::SidecarRevoked {
                    kind: "policy_grant",
                    id: grant_id.to_owned(),
                });
            }
            PolicyGrantState::Expired => {
                return Err(PersistenceError::SidecarExpired {
                    kind: "policy_grant",
                    id: grant_id.to_owned(),
                });
            }
        }
        if at_tick_i64 >= expires_at {
            return Err(PersistenceError::SidecarExpired {
                kind: "policy_grant",
                id: grant_id.to_owned(),
            });
        }
        if let Some(limit) = max_uses
            && uses >= limit
        {
            return Err(PersistenceError::SidecarConflict {
                kind: "policy_grant",
                id: grant_id.to_owned(),
                reason: "grant use limit exhausted".to_owned(),
            });
        }
        let new_uses = uses
            .checked_add(1)
            .ok_or(PersistenceError::ValueOutOfRange("policy.uses"))?;
        tx.execute(
            "UPDATE sidecar_policy_grants SET uses = ?1 WHERE grant_id = ?2",
            params![new_uses, &stored_id],
        )?;
        let stored_context = SidecarContext::new(
            world_id_from_blob(&stored_world)?,
            branch_id_from_blob(&stored_branch)?,
            i64_to_u64(stored_tick, "policy.context_tick")?,
            stored_phase,
            i64_to_u64(stored_seq, "policy.context_command_seq")?,
        )?;
        Ok(StoredPolicyGrant {
            grant: PolicyGrant {
                grant_id: stored_id,
                actor_id: ActorId::new(stored_actor)?,
                capability: stored_cap,
                context: stored_context,
                expires_at_tick: i64_to_u64(expires_at, "policy.expires_at_tick")?,
                max_uses: max_uses
                    .map(|value| i64_to_u64(value, "policy.max_uses"))
                    .transpose()?,
            },
            uses: i64_to_u64(new_uses, "policy.uses")?,
            state: PolicyGrantState::Active,
            created_at,
        })
    }
}

type PolicyConsumeRow = (
    String,
    String,
    String,
    Vec<u8>,
    Vec<u8>,
    String,
    i64,
    i64,
    Option<i64>,
    i64,
    String,
    i64,
    i64,
);

type GrantRaw = (
    String,
    String,
    String,
    Vec<u8>,
    Vec<u8>,
    i64,
    String,
    i64,
    i64,
    Option<i64>,
    i64,
    String,
    i64,
);

fn map_grant_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<StoredPolicyGrant, PersistenceError>> {
    let raw: GrantRaw = (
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
    );
    Ok(parse_grant_row(raw))
}

fn parse_grant_row(raw: GrantRaw) -> Result<StoredPolicyGrant, PersistenceError> {
    let (
        grant_id,
        actor_id,
        capability,
        world_blob,
        branch_blob,
        tick,
        phase,
        command_seq,
        expires_at,
        max_uses,
        uses,
        state,
        created_at,
    ) = raw;
    let context = SidecarContext::new(
        world_id_from_blob(&world_blob)?,
        branch_id_from_blob(&branch_blob)?,
        i64_to_u64(tick, "policy.context_tick")?,
        phase,
        i64_to_u64(command_seq, "policy.context_command_seq")?,
    )?;
    Ok(StoredPolicyGrant {
        grant: PolicyGrant {
            grant_id,
            actor_id: ActorId::new(actor_id)?,
            capability,
            context,
            expires_at_tick: i64_to_u64(expires_at, "policy.expires_at_tick")?,
            max_uses: max_uses
                .map(|value| i64_to_u64(value, "policy.max_uses"))
                .transpose()?,
        },
        uses: i64_to_u64(uses, "policy.uses")?,
        state: PolicyGrantState::parse(&state)?,
        created_at,
    })
}
