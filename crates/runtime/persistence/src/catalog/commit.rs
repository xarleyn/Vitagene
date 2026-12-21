use super::*;
use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use super::convert::{
    branch_id_from_blob, checkpoint_from_blob, digest_from_blob, raw_bytes_to_i64, unix_now,
    validate_branch_name, validate_tag, world_id_from_blob,
};
use super::{Catalog, CommitInput};
use crate::error::PersistenceError;

impl Catalog {
    /// Atomically register world/branch/checkpoint/objects/tags and move the
    /// branch head with compare-and-swap against `expected_head`.
    pub fn commit(&self, input: &CommitInput) -> Result<(), PersistenceError> {
        self.commit_checked(input, |_| Ok(()))
    }

    pub(crate) fn commit_checked(
        &self,
        input: &CommitInput,
        check_new: impl Fn(&ObjectRecord) -> Result<(), PersistenceError>,
    ) -> Result<(), PersistenceError> {
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::commit_checkpoint_tx(&tx, input, check_new)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn commit_checkpoint_tx(
        tx: &rusqlite::Transaction<'_>,
        input: &CommitInput,
        check_new: impl Fn(&ObjectRecord) -> Result<(), PersistenceError>,
    ) -> Result<(), PersistenceError> {
        validate_branch_name(&input.branch_name)?;
        for tag in &input.tags {
            validate_tag(tag)?;
        }
        let tick_i64 =
            i64::try_from(input.tick).map_err(|_| PersistenceError::ValueOutOfRange("tick"))?;
        let now = input.created_at.unwrap_or_else(unix_now);
        if now < 0 {
            return Err(PersistenceError::ValueOutOfRange("checkpoint created_at"));
        }
        let world_blob = input.world_id.as_bytes().to_vec();
        let branch_blob = input.branch_id.as_bytes().to_vec();
        let checkpoint_blob = input.checkpoint_id.as_bytes().to_vec();
        let parent_blob = input.parent_id.map(|p| p.as_bytes().to_vec());
        let state_hash_blob = input.state_hash.as_bytes().to_vec();
        let expected_blob = input.expected_head.map(|h| h.as_bytes().to_vec());

        {
            // 1. Ensure the world row (one world per repository directory).
            let existing_world: Option<Vec<u8>> = tx
                .query_row("SELECT id FROM worlds LIMIT 1", [], |row| row.get(0))
                .optional()?;
            if let Some(existing) = existing_world {
                let existing_world_id = world_id_from_blob(&existing)?;
                if existing_world_id != input.world_id {
                    return Err(PersistenceError::WorldMismatch {
                        expected: existing_world_id,
                        actual: input.world_id,
                    });
                }
            } else {
                tx.execute(
                    "INSERT INTO worlds(id, created_at, config_version) VALUES (?1, ?2, ?3)",
                    params![&world_blob, now, input.world_config_version as i64],
                )?;
            }

            // 2. Ensure branch and check its current head against expected.
            let existing_branch: Option<(Vec<u8>, Option<Vec<u8>>)> = tx
                .query_row(
                    "SELECT world_id, head_checkpoint FROM branches WHERE id = ?1",
                    params![&branch_blob],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            match existing_branch {
                Some((branch_world_blob, head_blob)) => {
                    let branch_world = world_id_from_blob(&branch_world_blob)?;
                    if branch_world != input.world_id {
                        return Err(PersistenceError::WorldMismatch {
                            expected: branch_world,
                            actual: input.world_id,
                        });
                    }
                    let actual_head = match head_blob {
                        Some(blob) => Some(checkpoint_from_blob(&blob)?),
                        None => None,
                    };
                    if actual_head != input.expected_head {
                        return Err(PersistenceError::StaleHead {
                            branch_id: input.branch_id,
                            expected: input.expected_head,
                            actual: actual_head,
                        });
                    }
                }
                None => {
                    if let Some(expected) = input.expected_head {
                        return Err(PersistenceError::StaleHead {
                            branch_id: input.branch_id,
                            expected: Some(expected),
                            actual: None,
                        });
                    }
                    let name_conflict: Option<Vec<u8>> = tx
                        .query_row(
                            "SELECT id FROM branches WHERE world_id = ?1 AND name = ?2",
                            params![&world_blob, &input.branch_name],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if name_conflict.is_some() {
                        return Err(PersistenceError::InvalidRequest(format!(
                            "branch name {:?} is already used in this world",
                            input.branch_name
                        )));
                    }
                    tx.execute(
                        "INSERT INTO branches(id, world_id, name, head_checkpoint, fork_checkpoint, created_at)
                         VALUES (?1, ?2, ?3, NULL, NULL, ?4)",
                        params![&branch_blob, &world_blob, &input.branch_name, now],
                    )?;
                }
            }

            // 3. Insert or verify object metadata rows.
            let mut unique_objects: BTreeMap<Digest, &ObjectRecord> = BTreeMap::new();
            for record in &input.objects {
                if let Some(prev) = unique_objects.insert(record.digest, record)
                    && prev != record
                {
                    return Err(PersistenceError::ImmutableObjectConflict {
                        digest: record.digest,
                        reason: "conflicting metadata for the same digest in commit input"
                            .to_owned(),
                    });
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
                            reason: "existing catalog object metadata differs from commit record"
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

            // 4. Insert or verify checkpoint row.
            let existing_checkpoint: Option<ExistingCheckpointRow> = tx
                .query_row(
                    "SELECT world_id, branch_id, parent_id, tick, state_hash, status
                     FROM checkpoints WHERE id = ?1",
                    params![&checkpoint_blob],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                        ))
                    },
                )
                .optional()?;
            if let Some((world_b, branch_b, parent_b, tick, state_b, status)) = existing_checkpoint
            {
                let existing_world = world_id_from_blob(&world_b)?;
                let existing_branch = branch_id_from_blob(&branch_b)?;
                let existing_parent = match parent_b {
                    Some(b) => Some(checkpoint_from_blob(&b)?),
                    None => None,
                };
                let existing_state = digest_from_blob(&state_b)?;
                let existing_status = CheckpointStatus::parse(&status)?;
                if existing_status != CheckpointStatus::Committed {
                    return Err(PersistenceError::CheckpointPruned {
                        id: input.checkpoint_id,
                    });
                }
                if existing_world != input.world_id
                    || existing_branch != input.branch_id
                    || existing_parent != input.parent_id
                    || tick < 0
                    || tick as u64 != input.tick
                    || existing_state != input.state_hash
                {
                    return Err(PersistenceError::InvalidCatalogData(format!(
                        "existing checkpoint {} metadata conflicts with commit",
                        input.checkpoint_id
                    )));
                }
                if input.pinned {
                    tx.execute(
                        "UPDATE checkpoints SET pinned = 1 WHERE id = ?1",
                        params![&checkpoint_blob],
                    )?;
                }
            } else {
                tx.execute(
                    "INSERT INTO checkpoints(id, world_id, branch_id, parent_id, tick, created_at, state_hash, status, pinned)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'committed', ?8)",
                    params![
                        &checkpoint_blob,
                        &world_blob,
                        &branch_blob,
                        &parent_blob,
                        tick_i64,
                        now,
                        &state_hash_blob,
                        i64::from(input.pinned),
                    ],
                )?;
            }

            // 5. Checkpoint -> object closure edges (manifest + all sections).
            for digest in unique_objects.keys() {
                let hash_blob = digest.as_bytes().to_vec();
                tx.execute(
                    "INSERT OR IGNORE INTO checkpoint_objects(checkpoint_id, object_hash)
                     VALUES (?1, ?2)",
                    params![&checkpoint_blob, &hash_blob],
                )?;
            }

            // 6. Tags metadata.
            let mut tags: BTreeSet<&str> = BTreeSet::new();
            for tag in &input.tags {
                tags.insert(tag.as_str());
            }
            for tag in tags {
                tx.execute(
                    "INSERT OR IGNORE INTO checkpoint_tags(checkpoint_id, tag) VALUES (?1, ?2)",
                    params![&checkpoint_blob, tag],
                )?;
            }

            // 6b. Optional provenance sidecar record, in the same transaction
            // as the checkpoint commit so failures cannot leave one without
            // the other.
            if let Some(provenance) = &input.provenance {
                crate::sidecar::insert_provenance_tx(tx, &provenance.context, &provenance.record)?;
            }

            // 7. Compare-and-swap branch head.
            let updated = tx.execute(
                "UPDATE branches SET head_checkpoint = ?1
                 WHERE id = ?2
                   AND ((head_checkpoint IS NULL AND ?3 IS NULL) OR head_checkpoint = ?4)",
                params![
                    &checkpoint_blob,
                    &branch_blob,
                    expected_blob.clone(),
                    expected_blob.clone()
                ],
            )?;
            if updated != 1 {
                let actual: Option<Vec<u8>> = tx
                    .query_row(
                        "SELECT head_checkpoint FROM branches WHERE id = ?1",
                        params![&branch_blob],
                        |row| row.get(0),
                    )
                    .optional()?
                    .flatten();
                let actual_head = match actual {
                    Some(blob) => Some(checkpoint_from_blob(&blob)?),
                    None => None,
                };
                return Err(PersistenceError::StaleHead {
                    branch_id: input.branch_id,
                    expected: input.expected_head,
                    actual: actual_head,
                });
            }
        }
        Ok(())
    }
}
