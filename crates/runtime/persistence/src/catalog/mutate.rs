use super::*;
use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use vitagene_protocol::{BranchId, CheckpointId, Digest, WorldId};

use super::Catalog;
use super::convert::{checkpoint_from_blob, row_to_checkpoint, unix_now, validate_branch_name};
use crate::error::PersistenceError;

impl Catalog {
    /// Insert a branch row pointing at an existing checkpoint (fork helper).
    pub fn insert_branch(
        &self,
        branch_id: BranchId,
        world_id: WorldId,
        name: &str,
        head_checkpoint: Option<CheckpointId>,
        fork_checkpoint: Option<CheckpointId>,
    ) -> Result<(), PersistenceError> {
        validate_branch_name(name)?;
        let now = unix_now();
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let world_exists: Option<Vec<u8>> = tx
            .query_row(
                "SELECT id FROM worlds WHERE id = ?1",
                params![world_id.as_bytes().to_vec()],
                |row| row.get(0),
            )
            .optional()?;
        if world_exists.is_none() {
            return Err(PersistenceError::InvalidRequest(
                "world is not registered in catalog".to_owned(),
            ));
        }
        let existing: Option<Vec<u8>> = tx
            .query_row(
                "SELECT id FROM branches WHERE id = ?1",
                params![branch_id.as_bytes().to_vec()],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Err(PersistenceError::InvalidRequest(format!(
                "branch {branch_id} already exists"
            )));
        }
        let name_conflict: Option<Vec<u8>> = tx
            .query_row(
                "SELECT id FROM branches WHERE world_id = ?1 AND name = ?2",
                params![world_id.as_bytes().to_vec(), name],
                |row| row.get(0),
            )
            .optional()?;
        if name_conflict.is_some() {
            return Err(PersistenceError::InvalidRequest(format!(
                "branch name {name:?} is already used in this world"
            )));
        }
        if let Some(head) = head_checkpoint {
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM checkpoints WHERE id = ?1",
                    params![head.as_bytes().to_vec()],
                    |row| row.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(PersistenceError::CheckpointNotFound { id: head });
            }
        }
        let fork_blob = fork_checkpoint.map(|c| c.as_bytes().to_vec());
        tx.execute(
            "INSERT INTO branches(id, world_id, name, head_checkpoint, fork_checkpoint, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                branch_id.as_bytes().to_vec(),
                world_id.as_bytes().to_vec(),
                name,
                head_checkpoint.map(|c| c.as_bytes().to_vec()),
                &fork_blob,
                now,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Prune (soft-delete) checkpoints in one transaction. Refuses pinned
    /// checkpoints, branch heads and branch fork checkpoints. Metadata rows and
    /// tags are retained with status `pruned`; unreferenced objects become GC
    /// candidates.
    pub fn prune_checkpoints(
        &self,
        ids: &[CheckpointId],
    ) -> Result<Vec<CheckpointId>, PersistenceError> {
        let mut ordered: Vec<CheckpointId> = Vec::new();
        let mut seen: BTreeSet<CheckpointId> = BTreeSet::new();
        for id in ids {
            if seen.insert(*id) {
                ordered.push(*id);
            }
        }
        if ordered.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut protected: BTreeSet<CheckpointId> = BTreeSet::new();
        {
            let mut stmt = tx.prepare("SELECT head_checkpoint, fork_checkpoint FROM branches")?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, Option<Vec<u8>>>(0)?,
                    row.get::<_, Option<Vec<u8>>>(1)?,
                ))
            })?;
            for row in rows {
                let (head, fork) = row?;
                if let Some(blob) = head {
                    protected.insert(checkpoint_from_blob(&blob)?);
                }
                if let Some(blob) = fork {
                    protected.insert(checkpoint_from_blob(&blob)?);
                }
            }
        }
        for id in &ordered {
            let blob = id.as_bytes().to_vec();
            let row = match tx
                .query_row(
                    "SELECT id, world_id, branch_id, parent_id, tick, created_at, state_hash, status, pinned
                     FROM checkpoints WHERE id = ?1",
                    params![&blob],
                    row_to_checkpoint,
                )
                .optional()?
            {
                Some(row) => row?,
                None => return Err(PersistenceError::CheckpointNotFound { id: *id }),
            };
            if row.status != CheckpointStatus::Committed {
                return Err(PersistenceError::CheckpointPruned { id: *id });
            }
            if row.pinned {
                return Err(PersistenceError::CheckpointProtected {
                    id: *id,
                    reason: "pinned checkpoint".to_owned(),
                });
            }
            if protected.contains(id) {
                return Err(PersistenceError::CheckpointProtected {
                    id: *id,
                    reason: "branch head or fork checkpoint".to_owned(),
                });
            }
        }
        for id in &ordered {
            tx.execute(
                "UPDATE checkpoints SET status = 'pruned' WHERE id = ?1",
                params![id.as_bytes().to_vec()],
            )?;
        }
        tx.commit()?;
        Ok(ordered)
    }
    /// Remove catalog metadata rows for objects that are not referenced by a
    /// committed, pinned, or tagged checkpoint. Returns digests whose `objects`
    /// row was deleted. Callers must only pass GC-swept digests.
    pub fn remove_unreferenced_object_rows(
        &self,
        digests: &[Digest],
    ) -> Result<Vec<Digest>, PersistenceError> {
        let ordered: BTreeSet<Digest> = digests.iter().copied().collect();
        if ordered.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut removed = Vec::new();
        for digest in &ordered {
            let blob = digest.as_bytes().to_vec();
            let referenced: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM checkpoint_objects co
                     JOIN checkpoints c ON c.id = co.checkpoint_id
                     WHERE co.object_hash = ?1 AND (
                         c.status = 'committed' OR c.pinned = 1
                         OR EXISTS (
                             SELECT 1 FROM checkpoint_tags t WHERE t.checkpoint_id = c.id
                         )
                     ) LIMIT 1",
                    params![&blob],
                    |row| row.get(0),
                )
                .optional()?;
            if referenced.is_some() {
                continue;
            }
            tx.execute(
                "DELETE FROM checkpoint_objects WHERE object_hash = ?1",
                params![&blob],
            )?;
            let rows = tx.execute("DELETE FROM objects WHERE hash = ?1", params![&blob])?;
            if rows > 0 {
                removed.push(*digest);
            }
        }
        tx.commit()?;
        Ok(removed)
    }
}
