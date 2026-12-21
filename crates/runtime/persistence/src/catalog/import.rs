use super::*;
use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use vitagene_protocol::{BranchId, CheckpointId, Digest};

use super::convert::{
    checkpoint_from_blob, raw_bytes_to_i64, row_to_branch, row_to_checkpoint, unix_now,
    validate_branch_name, world_id_from_blob,
};
use super::{
    Catalog, ImportCatalogInput, ImportCatalogSummary, ImportCollisionPolicy, ImportHeadPolicy,
};
use crate::error::PersistenceError;

impl Catalog {
    /// Atomically register imported world, branches, checkpoints, objects and
    /// closure edges in one SQLite `IMMEDIATE` transaction.
    pub fn import_checkpoints(
        &self,
        input: &ImportCatalogInput,
    ) -> Result<ImportCatalogSummary, PersistenceError> {
        self.import_checkpoints_checked(input, |_| Ok(()))
    }

    pub(crate) fn import_checkpoints_checked(
        &self,
        input: &ImportCatalogInput,
        check_new: impl Fn(&ObjectRecord) -> Result<(), PersistenceError>,
    ) -> Result<ImportCatalogSummary, PersistenceError> {
        for branch in &input.branches {
            validate_branch_name(&branch.name)?;
        }
        let mut branch_ids = BTreeSet::new();
        let mut branch_names = BTreeSet::new();
        for branch in &input.branches {
            if !branch_ids.insert(branch.branch_id) {
                return Err(PersistenceError::InvalidRequest(format!(
                    "duplicate branch {} in import input",
                    branch.branch_id
                )));
            }
            if !branch_names.insert(branch.name.as_str()) {
                return Err(PersistenceError::InvalidRequest(format!(
                    "duplicate branch name {:?} in import input",
                    branch.name
                )));
            }
        }
        let mut input_cp_ids = BTreeSet::new();
        for cp in &input.checkpoints {
            if !input_cp_ids.insert(cp.id) {
                return Err(PersistenceError::InvalidRequest(format!(
                    "duplicate checkpoint {} in import input",
                    cp.id
                )));
            }
            if cp.world_id != input.world_id {
                return Err(PersistenceError::WorldMismatch {
                    expected: input.world_id,
                    actual: cp.world_id,
                });
            }
            if !branch_ids.contains(&cp.branch_id) {
                return Err(PersistenceError::InvalidRequest(format!(
                    "checkpoint {} references branch {} absent from import branches",
                    cp.id, cp.branch_id
                )));
            }
        }
        let now = input.created_at.unwrap_or_else(unix_now);
        if now < 0 {
            return Err(PersistenceError::ValueOutOfRange("checkpoint created_at"));
        }
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut summary = ImportCatalogSummary::default();

        // 1. World: one world per repository directory.
        let existing_world: Option<Vec<u8>> = tx
            .query_row("SELECT id FROM worlds LIMIT 1", [], |row| row.get(0))
            .optional()?;
        match existing_world {
            Some(blob) => {
                let existing_id = world_id_from_blob(&blob)?;
                if existing_id != input.world_id {
                    return Err(PersistenceError::WorldMismatch {
                        expected: existing_id,
                        actual: input.world_id,
                    });
                }
                if input.collision_policy == ImportCollisionPolicy::FailOnConflict {
                    return Err(PersistenceError::ImportConflict(format!(
                        "world {} is already registered in this repository",
                        input.world_id
                    )));
                }
            }
            None => {
                tx.execute(
                    "INSERT INTO worlds(id, created_at, config_version) VALUES (?1, ?2, ?3)",
                    params![
                        input.world_id.as_bytes().to_vec(),
                        now,
                        input.world_config_version as i64
                    ],
                )?;
            }
        }

        // 2. Branches (all existing rows for FK/name checks).
        let mut existing_branches: BTreeMap<BranchId, BranchRow> = BTreeMap::new();
        {
            let mut stmt = tx.prepare(
                "SELECT id, world_id, name, head_checkpoint, fork_checkpoint, created_at
                 FROM branches",
            )?;
            let rows = stmt.query_map([], row_to_branch)?;
            for row in rows {
                let wrapped = row?;
                let branch = wrapped?;
                existing_branches.insert(branch.id, branch);
            }
        }
        let mut names_used: BTreeMap<String, BranchId> = existing_branches
            .values()
            .map(|b| (b.name.clone(), b.id))
            .collect();
        let mut created_branches: BTreeSet<BranchId> = BTreeSet::new();
        for branch in &input.branches {
            if let Some(existing) = existing_branches.get(&branch.branch_id) {
                if existing.world_id != input.world_id {
                    return Err(PersistenceError::WorldMismatch {
                        expected: existing.world_id,
                        actual: input.world_id,
                    });
                }
                if input.collision_policy == ImportCollisionPolicy::FailOnConflict {
                    return Err(PersistenceError::ImportConflict(format!(
                        "branch {} ({:?}) already exists in this repository",
                        branch.branch_id, existing.name
                    )));
                }
                continue;
            }
            if let Some(other) = names_used.get(&branch.name) {
                return Err(PersistenceError::ImportConflict(format!(
                    "branch name {:?} is already used by branch {other}",
                    branch.name
                )));
            }
            let branch_created_at = branch.created_at.unwrap_or(now);
            if branch_created_at < 0 {
                return Err(PersistenceError::ValueOutOfRange("branch created_at"));
            }
            tx.execute(
                "INSERT INTO branches(id, world_id, name, head_checkpoint, fork_checkpoint, created_at)
                 VALUES (?1, ?2, ?3, NULL, NULL, ?4)",
                params![
                    branch.branch_id.as_bytes().to_vec(),
                    input.world_id.as_bytes().to_vec(),
                    &branch.name,
                    branch_created_at
                ],
            )?;
            names_used.insert(branch.name.clone(), branch.branch_id);
            created_branches.insert(branch.branch_id);
            summary.branches_created += 1;
        }

        // 3. Existing checkpoints and collision policy.
        let mut existing_checkpoints: BTreeMap<CheckpointId, CheckpointRow> = BTreeMap::new();
        for cp in &input.checkpoints {
            let blob = cp.id.as_bytes().to_vec();
            let existing = match tx
                .query_row(
                    "SELECT id, world_id, branch_id, parent_id, tick, created_at, state_hash, status, pinned
                     FROM checkpoints WHERE id = ?1",
                    params![&blob],
                    row_to_checkpoint,
                )
                .optional()?
            {
                Some(row) => Some(row?),
                None => None,
            };
            if let Some(row) = existing {
                if input.collision_policy == ImportCollisionPolicy::FailOnConflict {
                    return Err(PersistenceError::ImportConflict(format!(
                        "checkpoint {} already exists in this repository",
                        cp.id
                    )));
                }
                if row.status != CheckpointStatus::Committed {
                    return Err(PersistenceError::CheckpointPruned { id: cp.id });
                }
                if row.world_id != cp.world_id
                    || row.branch_id != cp.branch_id
                    || row.tick != cp.tick
                    || row.state_hash != cp.state_hash
                {
                    return Err(PersistenceError::ImportConflict(format!(
                        "checkpoint {} conflicts with existing catalog metadata",
                        cp.id
                    )));
                }
                if let (Some(existing_parent), Some(input_parent)) = (row.parent_id, cp.parent_id)
                    && existing_parent != input_parent
                {
                    return Err(PersistenceError::ImportConflict(format!(
                        "checkpoint {} parent {} conflicts with existing parent {}",
                        cp.id, input_parent, existing_parent
                    )));
                }
                existing_checkpoints.insert(cp.id, row);
            }
        }

        // 4. Object metadata rows (for all checkpoints, including skipped).
        let mut unique_objects: BTreeMap<Digest, &ObjectRecord> = BTreeMap::new();
        for cp in &input.checkpoints {
            for record in &cp.objects {
                if let Some(prev) = unique_objects.insert(record.digest, record)
                    && prev != record
                {
                    return Err(PersistenceError::ImmutableObjectConflict {
                        digest: record.digest,
                        reason: "conflicting metadata for the same object in import input"
                            .to_owned(),
                    });
                }
            }
        }
        for record in unique_objects.values() {
            let hash_blob = record.digest.as_bytes().to_vec();
            let existing: Option<(i64, i64, i64, i64)> = tx
                .query_row(
                    "SELECT kind, schema_version, raw_bytes, stored_bytes FROM objects WHERE hash = ?1",
                    params![&hash_blob],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            if let Some((kind, schema, raw, stored)) = existing {
                if kind != record.kind.as_u16() as i64
                    || schema != record.schema_version as i64
                    || raw < 0
                    || stored < 0
                    || raw as u64 != record.raw_bytes
                    || stored as u64 != record.stored_bytes
                {
                    return Err(PersistenceError::ImmutableObjectConflict {
                        digest: record.digest,
                        reason: "existing catalog object metadata differs from import record"
                            .to_owned(),
                    });
                }
            } else {
                check_new(record)?;
                tx.execute(
                    "INSERT INTO objects(hash, kind, schema_version, raw_bytes, stored_bytes)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        &hash_blob,
                        record.kind.as_u16() as i64,
                        record.schema_version as i64,
                        raw_bytes_to_i64(record.raw_bytes)?,
                        raw_bytes_to_i64(record.stored_bytes)?,
                    ],
                )?;
            }
        }

        // 5. Insert new checkpoint rows (parent fixed up after all are present).
        let mut all_checkpoint_ids: BTreeSet<CheckpointId> =
            existing_checkpoints.keys().copied().collect();
        {
            let mut stmt = tx.prepare("SELECT id FROM checkpoints")?;
            let rows = stmt.query_map([], |row| row.get::<_, Vec<u8>>(0))?;
            for row in rows {
                all_checkpoint_ids.insert(checkpoint_from_blob(&row?)?);
            }
        }
        all_checkpoint_ids.extend(input_cp_ids.iter().copied());
        for cp in &input.checkpoints {
            if existing_checkpoints.contains_key(&cp.id) {
                summary.checkpoints_skipped += 1;
                continue;
            }
            let tick_i64 =
                i64::try_from(cp.tick).map_err(|_| PersistenceError::ValueOutOfRange("tick"))?;
            tx.execute(
                "INSERT INTO checkpoints(id, world_id, branch_id, parent_id, tick, created_at, state_hash, status, pinned)
                 VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6, 'committed', 0)",
                params![
                    cp.id.as_bytes().to_vec(),
                    cp.world_id.as_bytes().to_vec(),
                    cp.branch_id.as_bytes().to_vec(),
                    tick_i64,
                    now,
                    cp.state_hash.as_bytes().to_vec(),
                ],
            )?;
            summary.checkpoints_inserted += 1;
        }
        for cp in &input.checkpoints {
            if existing_checkpoints.contains_key(&cp.id) {
                continue;
            }
            if let Some(parent) = cp.parent_id.filter(|p| all_checkpoint_ids.contains(p)) {
                tx.execute(
                    "UPDATE checkpoints SET parent_id = ?1 WHERE id = ?2",
                    params![parent.as_bytes().to_vec(), cp.id.as_bytes().to_vec(),],
                )?;
            }
        }

        // 6. Checkpoint closure edges.
        for cp in &input.checkpoints {
            let cp_blob = cp.id.as_bytes().to_vec();
            let mut seen = BTreeSet::new();
            for record in &cp.objects {
                if seen.insert(record.digest) {
                    tx.execute(
                        "INSERT OR IGNORE INTO checkpoint_objects(checkpoint_id, object_hash)
                         VALUES (?1, ?2)",
                        params![&cp_blob, record.digest.as_bytes().to_vec()],
                    )?;
                }
            }
        }

        // 7. Branch heads per explicit import policy.
        for branch in &input.branches {
            let Some(root) = branch.root_checkpoint else {
                continue;
            };
            let root_blob = root.as_bytes().to_vec();
            let root_row = match tx
                .query_row(
                    "SELECT id, world_id, branch_id, parent_id, tick, created_at, state_hash, status, pinned
                     FROM checkpoints WHERE id = ?1",
                    params![&root_blob],
                    row_to_checkpoint,
                )
                .optional()?
            {
                Some(row) => row?,
                None => return Err(PersistenceError::CheckpointNotFound { id: root }),
            };
            if root_row.branch_id != branch.branch_id {
                return Err(PersistenceError::InvalidRequest(format!(
                    "branch {} root checkpoint {} belongs to branch {}",
                    branch.branch_id, root, root_row.branch_id
                )));
            }
            if root_row.status != CheckpointStatus::Committed {
                return Err(PersistenceError::CheckpointPruned { id: root });
            }
            if created_branches.contains(&branch.branch_id) {
                if branch.preserve_metadata {
                    let fork_blob = branch.fork_checkpoint.map(|c| c.as_bytes().to_vec());
                    if let Some(fork) = branch.fork_checkpoint
                        && !all_checkpoint_ids.contains(&fork)
                    {
                        return Err(PersistenceError::CheckpointNotFound { id: fork });
                    }
                    tx.execute(
                        "UPDATE branches SET head_checkpoint = ?1, fork_checkpoint = ?2
                         WHERE id = ?3",
                        params![&root_blob, fork_blob, branch.branch_id.as_bytes().to_vec()],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE branches SET head_checkpoint = ?1,
                            fork_checkpoint = COALESCE(fork_checkpoint, ?1)
                         WHERE id = ?2",
                        params![&root_blob, branch.branch_id.as_bytes().to_vec()],
                    )?;
                }
                continue;
            }
            let existing = existing_branches.get(&branch.branch_id).ok_or_else(|| {
                PersistenceError::InvalidCatalogData(format!(
                    "branch {} missing during import head update",
                    branch.branch_id
                ))
            })?;
            let fork_blob = branch.fork_checkpoint.map(|c| c.as_bytes().to_vec());
            if branch.preserve_metadata
                && let Some(fork) = branch.fork_checkpoint
                && !all_checkpoint_ids.contains(&fork)
            {
                return Err(PersistenceError::CheckpointNotFound { id: fork });
            }
            match input.head_policy {
                ImportHeadPolicy::NeverOverwrite => {}
                ImportHeadPolicy::FillEmpty => {
                    if existing.head_checkpoint.is_none() {
                        let rows = if branch.preserve_metadata {
                            tx.execute(
                                "UPDATE branches SET head_checkpoint = ?1, fork_checkpoint = ?2
                                 WHERE id = ?3 AND head_checkpoint IS NULL",
                                params![
                                    &root_blob,
                                    fork_blob,
                                    branch.branch_id.as_bytes().to_vec()
                                ],
                            )?
                        } else {
                            tx.execute(
                                "UPDATE branches SET head_checkpoint = ?1,
                                    fork_checkpoint = COALESCE(fork_checkpoint, ?1)
                                 WHERE id = ?2 AND head_checkpoint IS NULL",
                                params![&root_blob, branch.branch_id.as_bytes().to_vec()],
                            )?
                        };
                        if rows > 0 {
                            summary.branches_head_updated += 1;
                        }
                    }
                }
                ImportHeadPolicy::ReplaceHead => {
                    if existing.head_checkpoint != Some(root) {
                        let rows = if branch.preserve_metadata {
                            tx.execute(
                                "UPDATE branches SET head_checkpoint = ?1, fork_checkpoint = ?2
                                 WHERE id = ?3",
                                params![
                                    &root_blob,
                                    fork_blob,
                                    branch.branch_id.as_bytes().to_vec()
                                ],
                            )?
                        } else {
                            tx.execute(
                                "UPDATE branches SET head_checkpoint = ?1 WHERE id = ?2",
                                params![&root_blob, branch.branch_id.as_bytes().to_vec()],
                            )?
                        };
                        if rows > 0 {
                            summary.branches_head_updated += 1;
                        }
                    }
                }
            }
        }

        tx.commit()?;
        Ok(summary)
    }
}
