//! SQLite catalog for worlds, branches, checkpoints, tags and object metadata.
//!
//! Uses WAL journaling and `synchronous = FULL` for durable commits, with an
//! explicit `PRAGMA user_version` migration slot. Branch head updates are
//! compare-and-swap inside a single `IMMEDIATE` transaction.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use vitagene_protocol::{BranchId, CheckpointId, Digest, ObjectKind, WorldId};

use crate::error::PersistenceError;

/// Current catalog schema version stored in `PRAGMA user_version`.
pub const CATALOG_SCHEMA_VERSION: i64 = 1;
/// Catalog file name inside a world directory.
pub const CATALOG_FILENAME: &str = "catalog.sqlite";

const SCHEMA_V1_SQL: &str = r#"
CREATE TABLE worlds (
    id BLOB PRIMARY KEY NOT NULL CHECK(length(id) = 16),
    created_at INTEGER NOT NULL,
    config_version INTEGER NOT NULL
);

CREATE TABLE branches (
    id BLOB PRIMARY KEY NOT NULL CHECK(length(id) = 16),
    world_id BLOB NOT NULL REFERENCES worlds(id),
    name TEXT NOT NULL,
    head_checkpoint BLOB NULL REFERENCES checkpoints(id),
    fork_checkpoint BLOB NULL REFERENCES checkpoints(id),
    created_at INTEGER NOT NULL,
    UNIQUE(world_id, name)
);

CREATE TABLE checkpoints (
    id BLOB PRIMARY KEY NOT NULL CHECK(length(id) = 32),
    world_id BLOB NOT NULL REFERENCES worlds(id),
    branch_id BLOB NOT NULL REFERENCES branches(id),
    parent_id BLOB NULL REFERENCES checkpoints(id),
    tick INTEGER NOT NULL CHECK(tick >= 0),
    created_at INTEGER NOT NULL,
    state_hash BLOB NOT NULL CHECK(length(state_hash) = 32),
    status TEXT NOT NULL DEFAULT 'committed'
        CHECK(status IN ('committed', 'pruned')),
    pinned INTEGER NOT NULL DEFAULT 0 CHECK(pinned IN (0, 1))
);
CREATE INDEX idx_checkpoints_branch_tick ON checkpoints(branch_id, tick);
CREATE INDEX idx_checkpoints_world ON checkpoints(world_id);
CREATE INDEX idx_checkpoints_parent ON checkpoints(parent_id);

CREATE TABLE checkpoint_tags (
    checkpoint_id BLOB NOT NULL REFERENCES checkpoints(id),
    tag TEXT NOT NULL CHECK(length(tag) BETWEEN 1 AND 128),
    PRIMARY KEY (checkpoint_id, tag)
);
CREATE INDEX idx_checkpoint_tags_tag ON checkpoint_tags(tag);

CREATE TABLE objects (
    hash BLOB PRIMARY KEY NOT NULL CHECK(length(hash) = 32),
    kind INTEGER NOT NULL CHECK(kind BETWEEN 1 AND 14),
    schema_version INTEGER NOT NULL CHECK(schema_version >= 1),
    raw_bytes INTEGER NOT NULL CHECK(raw_bytes >= 0),
    stored_bytes INTEGER NOT NULL CHECK(stored_bytes >= 0)
);

CREATE TABLE checkpoint_objects (
    checkpoint_id BLOB NOT NULL REFERENCES checkpoints(id),
    object_hash BLOB NOT NULL REFERENCES objects(hash),
    PRIMARY KEY (checkpoint_id, object_hash)
);
CREATE INDEX idx_checkpoint_objects_object ON checkpoint_objects(object_hash);

CREATE TABLE leases (
    id TEXT PRIMARY KEY NOT NULL,
    owner TEXT NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE INDEX idx_leases_expires ON leases(expires_at);
"#;

/// Checkpoint status stored in the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointStatus {
    Committed,
    Pruned,
}

impl CheckpointStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Committed => "committed",
            Self::Pruned => "pruned",
        }
    }

    pub fn parse(value: &str) -> Result<Self, PersistenceError> {
        match value {
            "committed" => Ok(Self::Committed),
            "pruned" => Ok(Self::Pruned),
            other => Err(PersistenceError::InvalidCatalogData(format!(
                "unknown checkpoint status {other:?}"
            ))),
        }
    }
}

/// Object metadata row in the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectRecord {
    pub digest: Digest,
    pub kind: ObjectKind,
    pub schema_version: u16,
    pub raw_bytes: u64,
    pub stored_bytes: u64,
}

/// Input for one atomic catalog commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInput {
    pub world_id: WorldId,
    pub world_config_version: u16,
    pub branch_id: BranchId,
    pub branch_name: String,
    pub expected_head: Option<CheckpointId>,
    pub checkpoint_id: CheckpointId,
    pub parent_id: Option<CheckpointId>,
    pub tick: u64,
    pub state_hash: Digest,
    pub pinned: bool,
    pub tags: Vec<String>,
    pub objects: Vec<ObjectRecord>,
}

/// Checkpoint row loaded from the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointRow {
    pub id: CheckpointId,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub parent_id: Option<CheckpointId>,
    pub tick: u64,
    pub created_at: i64,
    pub state_hash: Digest,
    pub status: CheckpointStatus,
    pub pinned: bool,
}

/// Branch row loaded from the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchRow {
    pub id: BranchId,
    pub world_id: WorldId,
    pub name: String,
    pub head_checkpoint: Option<CheckpointId>,
    pub fork_checkpoint: Option<CheckpointId>,
    pub created_at: i64,
}

/// Object row loaded from the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogObjectRow {
    pub digest: Digest,
    pub kind: ObjectKind,
    pub schema_version: u16,
    pub raw_bytes: u64,
    pub stored_bytes: u64,
}

/// Raw columns of an existing checkpoint row used during commit verification.
type ExistingCheckpointRow = (Vec<u8>, Vec<u8>, Option<Vec<u8>>, i64, Vec<u8>, String);

/// SQLite catalog handle (single connection guarded by a mutex).
pub struct Catalog {
    conn: Mutex<Connection>,
}

impl Catalog {
    /// Open or initialize the catalog at `path`, running migrations.
    pub fn open(path: &Path) -> Result<Self, PersistenceError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| PersistenceError::io(parent, e))?;
        }
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        let journal_mode: String =
            conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        if !journal_mode.eq_ignore_ascii_case("wal") {
            return Err(PersistenceError::InvalidCatalogData(format!(
                "catalog did not enter WAL mode: {journal_mode}"
            )));
        }
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;

        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version == 0 {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(SCHEMA_V1_SQL)?;
            tx.pragma_update(None, "user_version", CATALOG_SCHEMA_VERSION)?;
            tx.commit()?;
        } else if version != CATALOG_SCHEMA_VERSION {
            return Err(PersistenceError::UnsupportedCatalogVersion(version));
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> Result<MutexGuard<'_, Connection>, PersistenceError> {
        self.conn.lock().map_err(|_| PersistenceError::LockPoisoned)
    }

    /// Atomically register world/branch/checkpoint/objects/tags and move the
    /// branch head with compare-and-swap against `expected_head`.
    pub fn commit(&self, input: &CommitInput) -> Result<(), PersistenceError> {
        validate_branch_name(&input.branch_name)?;
        for tag in &input.tags {
            validate_tag(tag)?;
        }
        let tick_i64 =
            i64::try_from(input.tick).map_err(|_| PersistenceError::ValueOutOfRange("tick"))?;
        let now = unix_now();
        let world_blob = input.world_id.as_bytes().to_vec();
        let branch_blob = input.branch_id.as_bytes().to_vec();
        let checkpoint_blob = input.checkpoint_id.as_bytes().to_vec();
        let parent_blob = input.parent_id.map(|p| p.as_bytes().to_vec());
        let state_hash_blob = input.state_hash.as_bytes().to_vec();
        let expected_blob = input.expected_head.map(|h| h.as_bytes().to_vec());

        {
            let mut conn = self.conn()?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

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

            tx.commit()?;
        }
        Ok(())
    }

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
}

/// Validate a checkpoint tag (non-empty, <= 128 bytes, no control chars).
pub fn validate_tag(tag: &str) -> Result<(), PersistenceError> {
    if tag.is_empty() || tag.len() > 128 || tag.chars().any(char::is_control) {
        return Err(PersistenceError::InvalidTag(format!(
            "tag must be 1..=128 bytes without control characters: {tag:?}"
        )));
    }
    Ok(())
}

pub(crate) fn validate_branch_name(name: &str) -> Result<(), PersistenceError> {
    if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
        return Err(PersistenceError::InvalidRequest(format!(
            "branch name must be 1..=128 bytes without control characters: {name:?}"
        )));
    }
    Ok(())
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn raw_bytes_to_i64(value: u64) -> Result<i64, PersistenceError> {
    i64::try_from(value).map_err(|_| PersistenceError::ValueOutOfRange("object byte count"))
}

fn digest_from_blob(blob: &[u8]) -> Result<Digest, PersistenceError> {
    let bytes: [u8; 32] = blob.try_into().map_err(|_| {
        PersistenceError::InvalidCatalogData(format!(
            "digest blob has length {}, expected 32",
            blob.len()
        ))
    })?;
    Ok(Digest::from_bytes(bytes))
}

fn world_id_from_blob(blob: &[u8]) -> Result<WorldId, PersistenceError> {
    let bytes: [u8; 16] = blob.try_into().map_err(|_| {
        PersistenceError::InvalidCatalogData(format!(
            "world id blob has length {}, expected 16",
            blob.len()
        ))
    })?;
    Ok(WorldId::from_bytes(bytes))
}

fn branch_id_from_blob(blob: &[u8]) -> Result<BranchId, PersistenceError> {
    let bytes: [u8; 16] = blob.try_into().map_err(|_| {
        PersistenceError::InvalidCatalogData(format!(
            "branch id blob has length {}, expected 16",
            blob.len()
        ))
    })?;
    Ok(BranchId::from_bytes(bytes))
}

fn checkpoint_from_blob(blob: &[u8]) -> Result<CheckpointId, PersistenceError> {
    let digest = digest_from_blob(blob)?;
    Ok(CheckpointId::from_digest(digest))
}

fn opt_checkpoint_from_blob(
    blob: Option<Vec<u8>>,
) -> Result<Option<CheckpointId>, PersistenceError> {
    match blob {
        Some(b) => Ok(Some(checkpoint_from_blob(&b)?)),
        None => Ok(None),
    }
}

fn row_to_checkpoint(row: &Row<'_>) -> rusqlite::Result<Result<CheckpointRow, PersistenceError>> {
    let id_blob: Vec<u8> = row.get(0)?;
    let world_blob: Vec<u8> = row.get(1)?;
    let branch_blob: Vec<u8> = row.get(2)?;
    let parent_blob: Option<Vec<u8>> = row.get(3)?;
    let tick: i64 = row.get(4)?;
    let created_at: i64 = row.get(5)?;
    let state_blob: Vec<u8> = row.get(6)?;
    let status_text: String = row.get(7)?;
    let pinned: i64 = row.get(8)?;
    Ok((|| {
        let id = checkpoint_from_blob(&id_blob)?;
        let world_id = world_id_from_blob(&world_blob)?;
        let branch_id = branch_id_from_blob(&branch_blob)?;
        let parent_id = opt_checkpoint_from_blob(parent_blob)?;
        let tick = u64::try_from(tick).map_err(|_| {
            PersistenceError::InvalidCatalogData("negative checkpoint tick".to_owned())
        })?;
        let state_hash = digest_from_blob(&state_blob)?;
        let status = CheckpointStatus::parse(&status_text)?;
        let pinned = match pinned {
            0 => false,
            1 => true,
            other => {
                return Err(PersistenceError::InvalidCatalogData(format!(
                    "invalid pinned flag {other}"
                )));
            }
        };
        Ok(CheckpointRow {
            id,
            world_id,
            branch_id,
            parent_id,
            tick,
            created_at,
            state_hash,
            status,
            pinned,
        })
    })())
}

fn row_to_branch(row: &Row<'_>) -> rusqlite::Result<Result<BranchRow, PersistenceError>> {
    let id_blob: Vec<u8> = row.get(0)?;
    let world_blob: Vec<u8> = row.get(1)?;
    let name: String = row.get(2)?;
    let head_blob: Option<Vec<u8>> = row.get(3)?;
    let fork_blob: Option<Vec<u8>> = row.get(4)?;
    let created_at: i64 = row.get(5)?;
    Ok((|| {
        Ok(BranchRow {
            id: branch_id_from_blob(&id_blob)?,
            world_id: world_id_from_blob(&world_blob)?,
            name,
            head_checkpoint: opt_checkpoint_from_blob(head_blob)?,
            fork_checkpoint: opt_checkpoint_from_blob(fork_blob)?,
            created_at,
        })
    })())
}

fn row_to_object(row: &Row<'_>) -> rusqlite::Result<Result<CatalogObjectRow, PersistenceError>> {
    let hash_blob: Vec<u8> = row.get(0)?;
    let kind: i64 = row.get(1)?;
    let schema_version: i64 = row.get(2)?;
    let raw_bytes: i64 = row.get(3)?;
    let stored_bytes: i64 = row.get(4)?;
    Ok((|| {
        let digest = digest_from_blob(&hash_blob)?;
        let kind_u16 = u16::try_from(kind).map_err(|_| {
            PersistenceError::InvalidCatalogData(format!("invalid object kind {kind}"))
        })?;
        let kind = ObjectKind::from_u16(kind_u16).map_err(|_| {
            PersistenceError::InvalidCatalogData(format!("unknown object kind {kind}"))
        })?;
        let schema_version = u16::try_from(schema_version).map_err(|_| {
            PersistenceError::InvalidCatalogData(format!("invalid schema version {schema_version}"))
        })?;
        let raw_bytes = u64::try_from(raw_bytes).map_err(|_| {
            PersistenceError::InvalidCatalogData(format!("negative raw_bytes {raw_bytes}"))
        })?;
        let stored_bytes = u64::try_from(stored_bytes).map_err(|_| {
            PersistenceError::InvalidCatalogData(format!("negative stored_bytes {stored_bytes}"))
        })?;
        Ok(CatalogObjectRow {
            digest,
            kind,
            schema_version,
            raw_bytes,
            stored_bytes,
        })
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_initializes_wal_synchronous_and_schema_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CATALOG_FILENAME);
        let catalog = Catalog::open(&path).unwrap();
        {
            let conn = catalog.conn().unwrap();
            let journal: String = conn
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .unwrap();
            assert_eq!(journal.to_ascii_lowercase(), "wal");
            let synchronous: i64 = conn
                .query_row("PRAGMA synchronous", [], |row| row.get(0))
                .unwrap();
            assert_eq!(synchronous, 2); // FULL
            let foreign_keys: i64 = conn
                .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
                .unwrap();
            assert_eq!(foreign_keys, 1);
            let version: i64 = conn
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .unwrap();
            assert_eq!(version, CATALOG_SCHEMA_VERSION);
        }
        assert!(catalog.integrity_issues().unwrap().is_empty());

        // Reopen does not re-run migrations and keeps working.
        drop(catalog);
        let reopened = Catalog::open(&path).unwrap();
        assert_eq!(reopened.checkpoint_rows().unwrap().len(), 0);
    }

    #[test]
    fn rejects_future_catalog_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CATALOG_FILENAME);
        {
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "user_version", 99).unwrap();
        }
        assert!(matches!(
            Catalog::open(&path),
            Err(PersistenceError::UnsupportedCatalogVersion(99))
        ));
    }
}
