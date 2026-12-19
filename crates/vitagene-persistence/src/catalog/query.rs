use super::*;
use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};

use super::convert::{
    checkpoint_from_blob, digest_from_blob, row_to_branch, row_to_checkpoint, row_to_object,
    validate_tag, world_id_from_blob,
};
use super::{BranchRow, Catalog, CatalogObjectRow, CheckpointRow};
use crate::error::PersistenceError;

impl Catalog {
    pub fn checkpoint_row(
        &self,
        id: CheckpointId,
    ) -> Result<Option<CheckpointRow>, PersistenceError> {
        let conn = self.conn()?;
        let blob = id.as_bytes().to_vec();
        let row = conn
            .query_row(
                "SELECT id, world_id, branch_id, parent_id, tick, created_at, state_hash, status, pinned
                 FROM checkpoints WHERE id = ?1",
                params![blob],
                row_to_checkpoint,
            )
            .optional()?;
        row.transpose()
    }

    pub fn checkpoint_rows(&self) -> Result<Vec<CheckpointRow>, PersistenceError> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, world_id, branch_id, parent_id, tick, created_at, state_hash, status, pinned
             FROM checkpoints ORDER BY tick ASC, created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map([], row_to_checkpoint)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn checkpoint_exists(&self, id: CheckpointId) -> Result<bool, PersistenceError> {
        let conn = self.conn()?;
        let blob = id.as_bytes().to_vec();
        let found: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM checkpoints WHERE id = ?1",
                params![blob],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    pub fn tags_for(&self, id: CheckpointId) -> Result<Vec<String>, PersistenceError> {
        let conn = self.conn()?;
        let blob = id.as_bytes().to_vec();
        let mut stmt = conn
            .prepare("SELECT tag FROM checkpoint_tags WHERE checkpoint_id = ?1 ORDER BY tag ASC")?;
        let rows = stmt.query_map(params![blob], |row| row.get::<_, String>(0))?;
        let mut tags = Vec::new();
        for row in rows {
            tags.push(row?);
        }
        Ok(tags)
    }

    pub fn all_tags(&self) -> Result<BTreeMap<CheckpointId, Vec<String>>, PersistenceError> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT checkpoint_id, tag FROM checkpoint_tags ORDER BY checkpoint_id ASC, tag ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out: BTreeMap<CheckpointId, Vec<String>> = BTreeMap::new();
        for row in rows {
            let (blob, tag) = row?;
            let id = checkpoint_from_blob(&blob)?;
            out.entry(id).or_default().push(tag);
        }
        Ok(out)
    }

    pub fn add_tag(&self, id: CheckpointId, tag: &str) -> Result<(), PersistenceError> {
        validate_tag(tag)?;
        let conn = self.conn()?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM checkpoints WHERE id = ?1",
                params![id.as_bytes().to_vec()],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(PersistenceError::CheckpointNotFound { id });
        }
        conn.execute(
            "INSERT OR IGNORE INTO checkpoint_tags(checkpoint_id, tag) VALUES (?1, ?2)",
            params![id.as_bytes().to_vec(), tag],
        )?;
        Ok(())
    }

    pub fn remove_tag(&self, id: CheckpointId, tag: &str) -> Result<bool, PersistenceError> {
        let conn = self.conn()?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM checkpoints WHERE id = ?1",
                params![id.as_bytes().to_vec()],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(PersistenceError::CheckpointNotFound { id });
        }
        let removed = conn.execute(
            "DELETE FROM checkpoint_tags WHERE checkpoint_id = ?1 AND tag = ?2",
            params![id.as_bytes().to_vec(), tag],
        )?;
        Ok(removed > 0)
    }

    pub fn set_pinned(&self, id: CheckpointId, pinned: bool) -> Result<(), PersistenceError> {
        let conn = self.conn()?;
        let updated = conn.execute(
            "UPDATE checkpoints SET pinned = ?1 WHERE id = ?2",
            params![i64::from(pinned), id.as_bytes().to_vec()],
        )?;
        if updated == 0 {
            return Err(PersistenceError::CheckpointNotFound { id });
        }
        Ok(())
    }

    pub fn branch_rows(&self) -> Result<Vec<BranchRow>, PersistenceError> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, world_id, name, head_checkpoint, fork_checkpoint, created_at
             FROM branches ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map([], row_to_branch)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// The world ID registered in this repository directory, if any.
    pub fn world_id(&self) -> Result<Option<WorldId>, PersistenceError> {
        let conn = self.conn()?;
        let blob: Option<Vec<u8>> = conn
            .query_row("SELECT id FROM worlds LIMIT 1", [], |row| row.get(0))
            .optional()?;
        match blob {
            Some(bytes) => Ok(Some(world_id_from_blob(&bytes)?)),
            None => Ok(None),
        }
    }

    pub fn branch_row(&self, branch_id: BranchId) -> Result<Option<BranchRow>, PersistenceError> {
        let conn = self.conn()?;
        let row = conn
            .query_row(
                "SELECT id, world_id, name, head_checkpoint, fork_checkpoint, created_at
                 FROM branches WHERE id = ?1",
                params![branch_id.as_bytes().to_vec()],
                row_to_branch,
            )
            .optional()?;
        row.transpose()
    }

    pub fn object_rows(&self) -> Result<Vec<CatalogObjectRow>, PersistenceError> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT hash, kind, schema_version, raw_bytes, stored_bytes
             FROM objects ORDER BY hash ASC",
        )?;
        let rows = stmt.query_map([], row_to_object)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn checkpoint_objects(&self) -> Result<Vec<(CheckpointId, Digest)>, PersistenceError> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT checkpoint_id, object_hash FROM checkpoint_objects
             ORDER BY checkpoint_id ASC, object_hash ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (cp_blob, obj_blob) = row?;
            out.push((
                checkpoint_from_blob(&cp_blob)?,
                digest_from_blob(&obj_blob)?,
            ));
        }
        Ok(out)
    }

    /// SQLite `integrity_check` and `foreign_key_check` issues (empty = ok).
    pub fn integrity_issues(&self) -> Result<Vec<String>, PersistenceError> {
        let conn = self.conn()?;
        let mut issues = Vec::new();
        {
            let mut stmt = conn.prepare("PRAGMA integrity_check")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for row in rows {
                let text = row?;
                if text != "ok" {
                    issues.push(format!("integrity_check: {text}"));
                }
            }
        }
        {
            let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })?;
            for row in rows {
                let (table, rowid, parent, fk) = row?;
                issues.push(format!(
                    "foreign_key_check: table {table} rowid {rowid:?} references {parent} fk#{fk}"
                ));
            }
        }
        Ok(issues)
    }
}
