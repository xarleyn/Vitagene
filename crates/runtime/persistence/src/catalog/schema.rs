use std::fs;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use rusqlite::{Connection, TransactionBehavior};

use super::{CATALOG_SCHEMA_VERSION, CATALOG_SCHEMA_VERSION_V1, Catalog};
use crate::error::PersistenceError;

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

impl Catalog {
    /// Open or initialize the catalog at `path`, running migrations.
    pub fn open(path: &Path) -> Result<Self, PersistenceError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| PersistenceError::io(parent, e))?;
        }
        // Only stale backup staging/lock files matching our own deterministic
        // names are removed; the live catalog and its WAL/SHM/journal files are
        // never touched.
        crate::backup::cleanup_stale_on_open(path)?;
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
        match version {
            0 => {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                tx.execute_batch(SCHEMA_V1_SQL)?;
                tx.execute_batch(crate::sidecar::SCHEMA_V2_SQL)?;
                tx.pragma_update(None, "user_version", CATALOG_SCHEMA_VERSION)?;
                tx.commit()?;
            }
            CATALOG_SCHEMA_VERSION_V1 => {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                tx.execute_batch(crate::sidecar::SCHEMA_V2_SQL)?;
                tx.pragma_update(None, "user_version", CATALOG_SCHEMA_VERSION)?;
                tx.commit()?;
            }
            CATALOG_SCHEMA_VERSION => {
                // Additive idempotent table ensure for catalogs created before
                // the proposal payload table existed (still schema v2).
                conn.execute_batch(crate::sidecar::SCHEMA_V2_ADDITIVE_SQL)?;
                crate::sidecar::verify_schema(&conn)?;
            }
            _ => return Err(PersistenceError::UnsupportedCatalogVersion(version)),
        }
        Ok(Self {
            path: path.to_path_buf(),
            conn: Mutex::new(conn),
        })
    }

    /// Filesystem path of this catalog database.
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn conn(&self) -> Result<MutexGuard<'_, Connection>, PersistenceError> {
        self.conn.lock().map_err(|_| PersistenceError::LockPoisoned)
    }
}
