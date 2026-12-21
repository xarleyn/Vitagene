//! Sidecar quota accounts and append-only quota ledger.
//!
//! Semantics: `consumed` is committed usage, `reserved` is held capacity, and
//! `consumed + reserved` is checked against the optional `hard_limit`.
//! `soft_limit` is reported via [`QuotaAccount::soft_limit_exceeded`] but never
//! blocks an operation. Every mutation writes one ledger row in the same
//! SQLite transaction; failures roll back both account and ledger.

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use super::{
    SIDECAR_MAX_ID_TEXT_BYTES, SidecarContext, branch_id_from_blob, context_columns, i64_to_u64,
    u64_to_i64, validate_metadata_text, world_id_from_blob,
};
use crate::catalog::Catalog;
use crate::error::PersistenceError;

/// Maximum length of quota scope and unit labels.
pub const SIDECAR_MAX_QUOTA_LABEL_BYTES: usize = SIDECAR_MAX_ID_TEXT_BYTES;

/// Current quota account state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaAccount {
    pub scope: String,
    pub unit: String,
    pub consumed: u64,
    pub reserved: u64,
    pub soft_limit: Option<u64>,
    pub hard_limit: Option<u64>,
    pub updated_at: i64,
}

impl QuotaAccount {
    /// Committed plus reserved usage.
    pub fn committed(&self) -> Result<u64, PersistenceError> {
        self.consumed
            .checked_add(self.reserved)
            .ok_or(PersistenceError::ValueOutOfRange("quota committed total"))
    }

    /// Soft limit exceeded flag (non-blocking).
    pub fn soft_limit_exceeded(&self) -> bool {
        match self.soft_limit {
            Some(limit) => self.consumed.saturating_add(self.reserved) > limit,
            None => false,
        }
    }
}

/// Ledger operation label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaOperation {
    Reserve,
    ConsumeReserved,
    ReleaseReserved,
    ConsumeDirect,
    Adjust,
}

impl QuotaOperation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reserve => "reserve",
            Self::ConsumeReserved => "consume_reserved",
            Self::ReleaseReserved => "release_reserved",
            Self::ConsumeDirect => "consume_direct",
            Self::Adjust => "adjust",
        }
    }
}

/// Immutable quota ledger entry bound to a sidecar context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaLedgerEntry {
    pub entry_id: i64,
    pub scope: String,
    pub unit: String,
    pub operation: String,
    pub amount: u64,
    pub delta_consumed: i64,
    pub delta_reserved: i64,
    pub consumed_after: u64,
    pub reserved_after: u64,
    pub context: SidecarContext,
    pub idempotency_key: Option<String>,
    pub created_at: i64,
}

impl Catalog {
    /// Set or clear soft/hard limits for a quota account (creating it if
    /// needed). Limits do not retroactively fail; future operations enforce
    /// the hard limit.
    pub fn set_quota_limits(
        &self,
        scope: &str,
        unit: &str,
        soft_limit: Option<u64>,
        hard_limit: Option<u64>,
    ) -> Result<QuotaAccount, PersistenceError> {
        validate_quota_labels(scope, unit)?;
        if let (Some(soft), Some(hard)) = (soft_limit, hard_limit)
            && soft > hard
        {
            return Err(PersistenceError::InvalidRequest(
                "quota soft_limit must not exceed hard_limit".to_owned(),
            ));
        }
        let soft = soft_limit
            .map(|value| u64_to_i64(value, "quota.soft_limit"))
            .transpose()?;
        let hard = hard_limit
            .map(|value| u64_to_i64(value, "quota.hard_limit"))
            .transpose()?;
        let now = crate::catalog::unix_now();
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_account(&tx, scope, unit, now)?;
        tx.execute(
            "UPDATE sidecar_quota_accounts SET soft_limit = ?1, hard_limit = ?2, \
             updated_at = ?3 WHERE scope = ?4 AND unit = ?5",
            params![soft, hard, now, scope, unit],
        )?;
        let account = load_account(&tx, scope, unit)?.ok_or_else(|| {
            PersistenceError::InvalidCatalogData("quota account missing".to_owned())
        })?;
        tx.commit()?;
        Ok(account)
    }

    /// Read a quota account; a missing account is reported as all-zero with no
    /// limits and `updated_at = 0`.
    pub fn get_quota_account(
        &self,
        scope: &str,
        unit: &str,
    ) -> Result<QuotaAccount, PersistenceError> {
        validate_quota_labels(scope, unit)?;
        let conn = self.conn()?;
        Ok(load_account(&conn, scope, unit)?.unwrap_or(QuotaAccount {
            scope: scope.to_owned(),
            unit: unit.to_owned(),
            consumed: 0,
            reserved: 0,
            soft_limit: None,
            hard_limit: None,
            updated_at: 0,
        }))
    }

    /// Reserve `amount` capacity; enforces hard limit atomically.
    pub fn reserve_quota(
        &self,
        scope: &str,
        unit: &str,
        amount: u64,
        context: &SidecarContext,
        idempotency_key: Option<&str>,
    ) -> Result<QuotaAccount, PersistenceError> {
        let delta = u64_to_i64(amount, "quota.amount")?;
        self.quota_mutation(
            scope,
            unit,
            amount,
            context,
            idempotency_key,
            QuotaOperation::Reserve,
            delta,
            delta,
        )
    }

    /// Move `amount` from reserved to consumed.
    pub fn consume_reserved_quota(
        &self,
        scope: &str,
        unit: &str,
        amount: u64,
        context: &SidecarContext,
        idempotency_key: Option<&str>,
    ) -> Result<QuotaAccount, PersistenceError> {
        let delta = u64_to_i64(amount, "quota.amount")?;
        self.quota_mutation(
            scope,
            unit,
            amount,
            context,
            idempotency_key,
            QuotaOperation::ConsumeReserved,
            delta,
            0,
        )
    }

    /// Release `amount` reserved capacity without consuming it.
    pub fn release_reserved_quota(
        &self,
        scope: &str,
        unit: &str,
        amount: u64,
        context: &SidecarContext,
        idempotency_key: Option<&str>,
    ) -> Result<QuotaAccount, PersistenceError> {
        let delta = u64_to_i64(amount, "quota.amount")?;
        self.quota_mutation(
            scope,
            unit,
            amount,
            context,
            idempotency_key,
            QuotaOperation::ReleaseReserved,
            0,
            -delta,
        )
    }

    /// Consume `amount` directly; enforces hard limit atomically.
    pub fn consume_quota(
        &self,
        scope: &str,
        unit: &str,
        amount: u64,
        context: &SidecarContext,
        idempotency_key: Option<&str>,
    ) -> Result<QuotaAccount, PersistenceError> {
        let delta = u64_to_i64(amount, "quota.amount")?;
        self.quota_mutation(
            scope,
            unit,
            amount,
            context,
            idempotency_key,
            QuotaOperation::ConsumeDirect,
            delta,
            0,
        )
    }

    /// Adjust consumed usage by signed `delta` (positive charge, negative
    /// refund), enforcing non-negative consumed and hard limit on charges.
    pub fn adjust_consumed_quota(
        &self,
        scope: &str,
        unit: &str,
        delta: i64,
        context: &SidecarContext,
        idempotency_key: Option<&str>,
    ) -> Result<QuotaAccount, PersistenceError> {
        let amount = delta.unsigned_abs();
        self.quota_mutation(
            scope,
            unit,
            amount,
            context,
            idempotency_key,
            QuotaOperation::Adjust,
            delta,
            0,
        )
    }

    /// List all quota accounts ordered deterministically by `(scope, unit)`.
    pub fn list_quota_accounts(&self) -> Result<Vec<QuotaAccount>, PersistenceError> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT scope, unit, consumed, reserved, soft_limit, hard_limit, updated_at \
             FROM sidecar_quota_accounts ORDER BY scope ASC, unit ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (scope, unit, consumed, reserved, soft, hard, updated_at) = row?;
            out.push(QuotaAccount {
                scope,
                unit,
                consumed: i64_to_u64(consumed, "quota.consumed")?,
                reserved: i64_to_u64(reserved, "quota.reserved")?,
                soft_limit: soft
                    .map(|value| i64_to_u64(value, "quota.soft_limit"))
                    .transpose()?,
                hard_limit: hard
                    .map(|value| i64_to_u64(value, "quota.hard_limit"))
                    .transpose()?,
                updated_at,
            });
        }
        Ok(out)
    }

    /// List quota ledger entries for an account in append order.
    pub fn list_quota_ledger(
        &self,
        scope: &str,
        unit: &str,
    ) -> Result<Vec<QuotaLedgerEntry>, PersistenceError> {
        validate_quota_labels(scope, unit)?;
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT entry_id, scope, unit, operation, amount, delta_consumed, \
                    delta_reserved, consumed_after, reserved_after, world_id, branch_id, \
                    context_tick, context_phase, context_command_seq, idempotency_key, \
                    created_at \
             FROM sidecar_quota_ledger WHERE scope = ?1 AND unit = ?2 ORDER BY entry_id ASC",
        )?;
        let rows = stmt.query_map(params![scope, unit], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, Vec<u8>>(9)?,
                row.get::<_, Vec<u8>>(10)?,
                row.get::<_, i64>(11)?,
                row.get::<_, String>(12)?,
                row.get::<_, i64>(13)?,
                row.get::<_, Option<String>>(14)?,
                row.get::<_, i64>(15)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (
                entry_id,
                scope,
                unit,
                operation,
                amount,
                delta_consumed,
                delta_reserved,
                consumed_after,
                reserved_after,
                world_blob,
                branch_blob,
                tick,
                phase,
                command_seq,
                idempotency_key,
                created_at,
            ) = row?;
            out.push(QuotaLedgerEntry {
                entry_id,
                scope,
                unit,
                operation,
                amount: i64_to_u64(amount, "quota.ledger.amount")?,
                delta_consumed,
                delta_reserved,
                consumed_after: i64_to_u64(consumed_after, "quota.ledger.consumed_after")?,
                reserved_after: i64_to_u64(reserved_after, "quota.ledger.reserved_after")?,
                context: SidecarContext::new(
                    world_id_from_blob(&world_blob)?,
                    branch_id_from_blob(&branch_blob)?,
                    i64_to_u64(tick, "quota.ledger.context_tick")?,
                    phase,
                    i64_to_u64(command_seq, "quota.ledger.context_command_seq")?,
                )?,
                idempotency_key,
                created_at,
            });
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn quota_mutation(
        &self,
        scope: &str,
        unit: &str,
        amount: u64,
        context: &SidecarContext,
        idempotency_key: Option<&str>,
        operation: QuotaOperation,
        delta_consumed: i64,
        delta_reserved: i64,
    ) -> Result<QuotaAccount, PersistenceError> {
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let updated = Self::quota_mutation_tx(
            &tx,
            scope,
            unit,
            amount,
            context,
            idempotency_key,
            operation,
            delta_consumed,
            delta_reserved,
        )?;
        tx.commit()?;
        Ok(updated)
    }

    pub(crate) fn consume_request_tx(
        tx: &Transaction<'_>,
        scope: &str,
        unit: &str,
        context: &SidecarContext,
    ) -> Result<QuotaAccount, PersistenceError> {
        Self::quota_mutation_tx(
            tx,
            scope,
            unit,
            1,
            context,
            None,
            QuotaOperation::ConsumeDirect,
            1,
            0,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn quota_mutation_tx(
        tx: &Transaction<'_>,
        scope: &str,
        unit: &str,
        amount: u64,
        context: &SidecarContext,
        idempotency_key: Option<&str>,
        operation: QuotaOperation,
        delta_consumed: i64,
        delta_reserved: i64,
    ) -> Result<QuotaAccount, PersistenceError> {
        validate_quota_labels(scope, unit)?;
        context.validate()?;
        if amount == 0 {
            return Err(PersistenceError::InvalidRequest(
                "quota operation amount must be greater than zero".to_owned(),
            ));
        }
        if let Some(key) = idempotency_key {
            validate_metadata_text(key, "quota.idempotency_key", SIDECAR_MAX_ID_TEXT_BYTES)?;
        }
        let (world_blob, branch_blob, tick, phase, command_seq) = context_columns(context)?;
        let scope_value = scope.to_owned();
        let unit_value = unit.to_owned();
        let key_value = idempotency_key.map(str::to_owned);
        let now = crate::catalog::unix_now();
        let amount_i64 = u64_to_i64(amount, "quota.amount")?;
        if let Some(key) = &key_value {
            let existing: Option<QuotaIdemRow> = tx
                .query_row(
                    "SELECT operation, amount, delta_consumed, delta_reserved, world_id, \
                            branch_id, context_tick, context_phase, context_command_seq \
                     FROM sidecar_quota_ledger \
                     WHERE scope = ?1 AND unit = ?2 AND idempotency_key = ?3",
                    params![&scope_value, &unit_value, key],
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
                        ))
                    },
                )
                .optional()?;
            if let Some((
                existing_op,
                existing_amount,
                existing_dc,
                existing_dr,
                existing_world,
                existing_branch,
                existing_tick,
                existing_phase,
                existing_seq,
            )) = existing
            {
                if existing_op != operation.as_str()
                    || existing_amount != amount_i64
                    || existing_dc != delta_consumed
                    || existing_dr != delta_reserved
                    || existing_world != world_blob
                    || existing_branch != branch_blob
                    || existing_tick != tick
                    || existing_phase != phase
                    || existing_seq != command_seq
                {
                    return Err(PersistenceError::SidecarConflict {
                        kind: "quota",
                        id: key.clone(),
                        reason: "quota idempotency key bound to a different operation/context"
                            .to_owned(),
                    });
                }
                let account = load_account(tx, scope, unit)?.unwrap_or_else(|| QuotaAccount {
                    scope: scope.to_owned(),
                    unit: unit.to_owned(),
                    consumed: 0,
                    reserved: 0,
                    soft_limit: None,
                    hard_limit: None,
                    updated_at: now,
                });
                return Ok(account);
            }
        }

        ensure_account(tx, scope, unit, now)?;
        let current = load_account(tx, scope, unit)?.ok_or_else(|| {
            PersistenceError::InvalidCatalogData("quota account missing after ensure".to_owned())
        })?;

        let (new_consumed, new_reserved) = match operation {
            QuotaOperation::Reserve => {
                let new_reserved = current
                    .reserved
                    .checked_add(amount)
                    .ok_or(PersistenceError::ValueOutOfRange("quota.reserved"))?;
                let new_total = current
                    .consumed
                    .checked_add(new_reserved)
                    .ok_or(PersistenceError::ValueOutOfRange("quota committed"))?;
                enforce_hard_limit(scope, unit, new_total, current.hard_limit)?;
                (current.consumed, new_reserved)
            }
            QuotaOperation::ConsumeReserved => {
                if current.reserved < amount {
                    return Err(PersistenceError::SidecarConflict {
                        kind: "quota",
                        id: format!("{scope}/{unit}"),
                        reason: format!(
                            "cannot consume {amount} reserved units; only {} reserved",
                            current.reserved
                        ),
                    });
                }
                let new_reserved = current.reserved - amount;
                let new_consumed = current
                    .consumed
                    .checked_add(amount)
                    .ok_or(PersistenceError::ValueOutOfRange("quota.consumed"))?;
                let new_total = new_consumed
                    .checked_add(new_reserved)
                    .ok_or(PersistenceError::ValueOutOfRange("quota committed"))?;
                enforce_hard_limit(scope, unit, new_total, current.hard_limit)?;
                (new_consumed, new_reserved)
            }
            QuotaOperation::ReleaseReserved => {
                if current.reserved < amount {
                    return Err(PersistenceError::SidecarConflict {
                        kind: "quota",
                        id: format!("{scope}/{unit}"),
                        reason: format!(
                            "cannot release {amount} reserved units; only {} reserved",
                            current.reserved
                        ),
                    });
                }
                (current.consumed, current.reserved - amount)
            }
            QuotaOperation::ConsumeDirect => {
                let new_consumed = current
                    .consumed
                    .checked_add(amount)
                    .ok_or(PersistenceError::ValueOutOfRange("quota.consumed"))?;
                let new_total = new_consumed
                    .checked_add(current.reserved)
                    .ok_or(PersistenceError::ValueOutOfRange("quota committed"))?;
                enforce_hard_limit(scope, unit, new_total, current.hard_limit)?;
                (new_consumed, current.reserved)
            }
            QuotaOperation::Adjust => {
                let new_consumed_i128 = i128::from(current.consumed) + i128::from(delta_consumed);
                if new_consumed_i128 < 0 || new_consumed_i128 > i128::from(u64::MAX) {
                    return Err(PersistenceError::SidecarConflict {
                        kind: "quota",
                        id: format!("{scope}/{unit}"),
                        reason: "quota adjustment would make consumed negative or overflow"
                            .to_owned(),
                    });
                }
                let new_consumed = new_consumed_i128 as u64;
                let new_total = new_consumed
                    .checked_add(current.reserved)
                    .ok_or(PersistenceError::ValueOutOfRange("quota committed"))?;
                if delta_consumed > 0 {
                    enforce_hard_limit(scope, unit, new_total, current.hard_limit)?;
                }
                (new_consumed, current.reserved)
            }
        };
        let new_consumed_i64 = u64_to_i64(new_consumed, "quota.consumed")?;
        let new_reserved_i64 = u64_to_i64(new_reserved, "quota.reserved")?;
        tx.execute(
            "UPDATE sidecar_quota_accounts SET consumed = ?1, reserved = ?2, updated_at = ?3 \
             WHERE scope = ?4 AND unit = ?5",
            params![new_consumed_i64, new_reserved_i64, now, scope, unit],
        )?;
        insert_ledger(
            tx,
            &scope_value,
            &unit_value,
            operation,
            amount_i64,
            delta_consumed,
            delta_reserved,
            new_consumed_i64,
            new_reserved_i64,
            &world_blob,
            &branch_blob,
            tick,
            &phase,
            command_seq,
            key_value.as_deref(),
            now,
        )?;
        let updated = load_account(tx, scope, unit)?.ok_or_else(|| {
            PersistenceError::InvalidCatalogData("quota account missing after update".to_owned())
        })?;
        Ok(updated)
    }
}

type QuotaIdemRow = (String, i64, i64, i64, Vec<u8>, Vec<u8>, i64, String, i64);

fn validate_quota_labels(scope: &str, unit: &str) -> Result<(), PersistenceError> {
    validate_metadata_text(scope, "quota.scope", SIDECAR_MAX_QUOTA_LABEL_BYTES)?;
    validate_metadata_text(unit, "quota.unit", SIDECAR_MAX_QUOTA_LABEL_BYTES)
}

fn enforce_hard_limit(
    scope: &str,
    unit: &str,
    required: u64,
    hard_limit: Option<u64>,
) -> Result<(), PersistenceError> {
    if let Some(limit) = hard_limit
        && required > limit
    {
        return Err(PersistenceError::SidecarQuotaExceeded {
            scope: scope.to_owned(),
            unit: unit.to_owned(),
            required,
            limit,
        });
    }
    Ok(())
}

fn ensure_account(
    conn: &rusqlite::Connection,
    scope: &str,
    unit: &str,
    now: i64,
) -> Result<(), PersistenceError> {
    conn.execute(
        "INSERT OR IGNORE INTO sidecar_quota_accounts \
         (scope, unit, consumed, reserved, soft_limit, hard_limit, updated_at) \
         VALUES (?1, ?2, 0, 0, NULL, NULL, ?3)",
        params![scope, unit, now],
    )?;
    Ok(())
}

fn load_account(
    conn: &rusqlite::Connection,
    scope: &str,
    unit: &str,
) -> Result<Option<QuotaAccount>, PersistenceError> {
    let row = conn
        .query_row(
            "SELECT scope, unit, consumed, reserved, soft_limit, hard_limit, updated_at \
             FROM sidecar_quota_accounts WHERE scope = ?1 AND unit = ?2",
            params![scope, unit],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            },
        )
        .optional()?;
    let Some((scope, unit, consumed, reserved, soft, hard, updated_at)) = row else {
        return Ok(None);
    };
    Ok(Some(QuotaAccount {
        scope,
        unit,
        consumed: i64_to_u64(consumed, "quota.consumed")?,
        reserved: i64_to_u64(reserved, "quota.reserved")?,
        soft_limit: soft
            .map(|value| i64_to_u64(value, "quota.soft_limit"))
            .transpose()?,
        hard_limit: hard
            .map(|value| i64_to_u64(value, "quota.hard_limit"))
            .transpose()?,
        updated_at,
    }))
}

#[allow(clippy::too_many_arguments)]
fn insert_ledger(
    tx: &Transaction<'_>,
    scope: &str,
    unit: &str,
    operation: QuotaOperation,
    amount: i64,
    delta_consumed: i64,
    delta_reserved: i64,
    consumed_after: i64,
    reserved_after: i64,
    world_blob: &[u8],
    branch_blob: &[u8],
    tick: i64,
    phase: &str,
    command_seq: i64,
    idempotency_key: Option<&str>,
    now: i64,
) -> Result<(), PersistenceError> {
    tx.execute(
        "INSERT INTO sidecar_quota_ledger \
         (scope, unit, operation, amount, delta_consumed, delta_reserved, consumed_after, \
          reserved_after, world_id, branch_id, context_tick, context_phase, \
          context_command_seq, idempotency_key, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            scope,
            unit,
            operation.as_str(),
            amount,
            delta_consumed,
            delta_reserved,
            consumed_after,
            reserved_after,
            world_blob,
            branch_blob,
            tick,
            phase,
            command_seq,
            idempotency_key,
            now
        ],
    )?;
    Ok(())
}
