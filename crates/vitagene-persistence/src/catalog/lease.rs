use rusqlite::{TransactionBehavior, params};

use super::convert::unix_now;
use super::{Catalog, Lease, LeaseId};
use crate::error::PersistenceError;

fn validate_lease_owner(owner: &str) -> Result<(), PersistenceError> {
    if owner.is_empty() || owner.len() > 256 || owner.chars().any(char::is_control) {
        return Err(PersistenceError::InvalidRequest(
            "lease owner must be 1..=256 bytes without control characters".to_owned(),
        ));
    }
    Ok(())
}

impl Catalog {
    /// Acquire a time-limited lease expiring `ttl_secs` from now.
    pub fn acquire_lease(&self, owner: &str, ttl_secs: i64) -> Result<Lease, PersistenceError> {
        if ttl_secs <= 0 {
            return Err(PersistenceError::InvalidRequest(format!(
                "lease ttl must be positive, got {ttl_secs}"
            )));
        }
        let expires_at = unix_now()
            .checked_add(ttl_secs)
            .ok_or(PersistenceError::ValueOutOfRange("lease expiry"))?;
        self.acquire_lease_until(owner, expires_at)
    }

    /// Acquire a lease with an explicit absolute expiry (Unix seconds).
    pub fn acquire_lease_until(
        &self,
        owner: &str,
        expires_at: i64,
    ) -> Result<Lease, PersistenceError> {
        validate_lease_owner(owner)?;
        let id = LeaseId::generate(owner);
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO leases(id, owner, expires_at) VALUES (?1, ?2, ?3)",
            params![id.as_str(), owner, expires_at],
        )?;
        Ok(Lease {
            id,
            owner: owner.to_owned(),
            expires_at,
        })
    }

    /// Renew a lease for `ttl_secs` from now.
    pub fn renew_lease(&self, id: &LeaseId, ttl_secs: i64) -> Result<Lease, PersistenceError> {
        if ttl_secs <= 0 {
            return Err(PersistenceError::InvalidRequest(format!(
                "lease ttl must be positive, got {ttl_secs}"
            )));
        }
        let expires_at = unix_now()
            .checked_add(ttl_secs)
            .ok_or(PersistenceError::ValueOutOfRange("lease expiry"))?;
        self.renew_lease_until(id, expires_at)
    }

    /// Renew a lease to an explicit absolute expiry (Unix seconds).
    pub fn renew_lease_until(
        &self,
        id: &LeaseId,
        expires_at: i64,
    ) -> Result<Lease, PersistenceError> {
        let conn = self.conn()?;
        let updated = conn.execute(
            "UPDATE leases SET expires_at = ?1 WHERE id = ?2",
            params![expires_at, id.as_str()],
        )?;
        if updated == 0 {
            return Err(PersistenceError::LeaseNotFound { id: id.clone() });
        }
        let lease = conn.query_row(
            "SELECT id, owner, expires_at FROM leases WHERE id = ?1",
            params![id.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )?;
        Ok(Lease {
            id: LeaseId::from_raw(lease.0)?,
            owner: lease.1,
            expires_at: lease.2,
        })
    }

    /// Release a lease. Returns `false` if it did not exist.
    pub fn release_lease(&self, id: &LeaseId) -> Result<bool, PersistenceError> {
        let conn = self.conn()?;
        let removed = conn.execute("DELETE FROM leases WHERE id = ?1", params![id.as_str()])?;
        Ok(removed > 0)
    }

    /// List all lease rows (active and expired) ordered deterministically.
    pub fn list_leases(&self) -> Result<Vec<Lease>, PersistenceError> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare("SELECT id, owner, expires_at FROM leases ORDER BY expires_at ASC, id ASC")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, owner, expires_at) = row?;
            out.push(Lease {
                id: LeaseId::from_raw(id)?,
                owner,
                expires_at,
            });
        }
        Ok(out)
    }

    /// List leases whose expiry is strictly after `now_unix`.
    pub fn active_leases(&self, now_unix: i64) -> Result<Vec<Lease>, PersistenceError> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, owner, expires_at FROM leases
             WHERE expires_at > ?1 ORDER BY expires_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![now_unix], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, owner, expires_at) = row?;
            out.push(Lease {
                id: LeaseId::from_raw(id)?,
                owner,
                expires_at,
            });
        }
        Ok(out)
    }

    /// Delete leases expired at or before `now_unix`, returning their ids.
    pub fn expire_leases(&self, now_unix: i64) -> Result<Vec<LeaseId>, PersistenceError> {
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut expired = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT id FROM leases WHERE expires_at <= ?1 ORDER BY expires_at ASC, id ASC",
            )?;
            let rows = stmt.query_map(params![now_unix], |row| row.get::<_, String>(0))?;
            for row in rows {
                expired.push(LeaseId::from_raw(row?)?);
            }
        }
        tx.execute(
            "DELETE FROM leases WHERE expires_at <= ?1",
            params![now_unix],
        )?;
        tx.commit()?;
        Ok(expired)
    }
}
