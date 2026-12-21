//! Safe catalog backup/restore and stale backup-artifact recovery.
//!
//! `rusqlite` in this workspace is built without the `backup` feature, so the
//! online backup uses SQLite `VACUUM INTO` into a deterministic staging file,
//! verifies integrity/schema version/sidecar tables on the staged copy, fsyncs
//! it and atomically renames it to the destination. The live catalog and its
//! `-wal`/`-shm`/`-journal` files are never modified or deleted by backup,
//! restore or stale-artifact cleanup.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};

use crate::catalog::{CATALOG_FILENAME, CATALOG_SCHEMA_VERSION, Catalog, unix_now};
use crate::error::PersistenceError;
use crate::repository::WorldRepository;
use crate::sidecar;

/// Default age after which orphaned backup staging/lock files are considered
/// stale and eligible for cleanup.
pub const DEFAULT_BACKUP_STALE_AGE_SECS: u64 = 3600;

/// Report of stale backup artifact cleanup.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BackupCleanupReport {
    pub removed_staging: Vec<PathBuf>,
    pub removed_locks: Vec<PathBuf>,
    pub retained_fresh: Vec<PathBuf>,
}

/// Metadata returned by a successful catalog backup or restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogBackupInfo {
    pub destination: PathBuf,
    pub schema_version: i64,
    pub size_bytes: u64,
    pub created_at: i64,
}

struct BackupLockGuard {
    path: PathBuf,
}

impl BackupLockGuard {
    fn acquire(lock_path: &Path) -> Result<Self, PersistenceError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(lock_path)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    PersistenceError::RepositoryLocked(format!(
                        "catalog backup lock is held: {}",
                        lock_path.display()
                    ))
                } else {
                    PersistenceError::io(lock_path, e)
                }
            })?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(file, "pid={};created_unix={stamp}", std::process::id());
        let _ = file.sync_all();
        Ok(Self {
            path: lock_path.to_path_buf(),
        })
    }
}

impl Drop for BackupLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

struct StagingGuard {
    path: PathBuf,
    armed: bool,
}

impl StagingGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl Catalog {
    /// Back up the live catalog to a new file at `destination`.
    ///
    /// The destination must not already exist and must not refer to the live
    /// catalog or its `-wal`/`-shm`/`-journal` companions. The backup is staged
    /// with `VACUUM INTO`, verified (`integrity_check`, schema version and
    /// sidecar tables), synced and atomically renamed; failures remove only
    /// this backup's staging file and never touch the live database.
    pub fn backup_to(&self, destination: &Path) -> Result<CatalogBackupInfo, PersistenceError> {
        let catalog_path = self.path();
        cleanup_stale_on_open(catalog_path)?;

        let destination = normalized_new_path(destination)?;
        reject_live_paths(catalog_path, &destination)?;
        if destination.exists() {
            return Err(PersistenceError::BackupDestinationExists(destination));
        }
        if destination.is_dir() {
            return Err(PersistenceError::InvalidBackupTarget(format!(
                "backup destination is a directory: {}",
                destination.display()
            )));
        }
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|e| PersistenceError::io(parent, e))?;

        let lock_path = catalog_aux_path(catalog_path, "backup.lock");
        let _lock = BackupLockGuard::acquire(&lock_path)?;

        let stage_path = unique_stage_path(catalog_path, "backup-staging")?;
        let mut stage_guard = StagingGuard::new(stage_path.clone());
        let stage_str = stage_path.to_str().ok_or_else(|| {
            PersistenceError::InvalidBackupTarget(format!(
                "backup staging path is not valid UTF-8: {}",
                stage_path.display()
            ))
        })?;
        {
            let conn = self.conn()?;
            conn.execute("VACUUM INTO ?1", [stage_str])
                .map_err(|e| PersistenceError::BackupFailed(format!("VACUUM INTO failed: {e}")))?;
        }
        verify_catalog_file(&stage_path, "backup staging")?;
        let size_bytes = sync_file(&stage_path)?;
        if destination.exists() {
            return Err(PersistenceError::BackupDestinationExists(destination));
        }
        fs::rename(&stage_path, &destination).map_err(|e| {
            PersistenceError::BackupFailed(format!(
                "failed to atomically publish backup {}: {e}",
                destination.display()
            ))
        })?;
        stage_guard.disarm();
        sync_parent_best_effort(parent);
        let created_at = unix_now();
        Ok(CatalogBackupInfo {
            destination,
            schema_version: CATALOG_SCHEMA_VERSION,
            size_bytes,
            created_at,
        })
    }

    /// Clean stale backup staging/lock files next to this catalog.
    pub fn cleanup_stale_backup_artifacts(
        &self,
        max_age: Duration,
    ) -> Result<BackupCleanupReport, PersistenceError> {
        cleanup_stale_backup_artifacts(self.path(), SystemTime::now(), max_age)
    }
}

impl WorldRepository {
    /// Back up this repository's catalog via [`Catalog::backup_to`].
    pub fn backup_catalog(
        &self,
        destination: &Path,
    ) -> Result<CatalogBackupInfo, PersistenceError> {
        self.catalog().backup_to(destination)
    }
}

/// Restore a verified catalog backup to a new path. The target must not exist:
/// restoring never silently deletes or overwrites a live catalog. The copied
/// file is verified, synced and atomically renamed into place.
pub fn restore_catalog_backup(
    backup: &Path,
    target: &Path,
) -> Result<CatalogBackupInfo, PersistenceError> {
    if !backup.is_file() {
        return Err(PersistenceError::InvalidBackupTarget(format!(
            "backup source is not a file: {}",
            backup.display()
        )));
    }
    let backup = fs::canonicalize(backup).map_err(|e| PersistenceError::io(backup, e))?;
    let target = normalized_new_path(target)?;
    if target.exists() {
        return Err(PersistenceError::BackupDestinationExists(target));
    }
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| PersistenceError::io(parent, e))?;
    verify_catalog_file(&backup, "backup source")?;

    let target_name = target.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
        PersistenceError::InvalidBackupTarget(format!(
            "restore target has no UTF-8 file name: {}",
            target.display()
        ))
    })?;
    let (stage_path, mut stage_guard) =
        unique_stage_path_named(parent, &format!(".{target_name}.restore-staging"))?;
    fs::copy(&backup, &stage_path).map_err(|e| {
        PersistenceError::BackupFailed(format!(
            "failed to copy backup {} to staging: {e}",
            backup.display()
        ))
    })?;
    verify_catalog_file(&stage_path, "restore staging")?;
    let size_bytes = sync_file(&stage_path)?;
    if target.exists() {
        return Err(PersistenceError::BackupDestinationExists(target));
    }
    fs::rename(&stage_path, &target).map_err(|e| {
        PersistenceError::BackupFailed(format!(
            "failed to atomically restore catalog to {}: {e}",
            target.display()
        ))
    })?;
    stage_guard.disarm();
    sync_parent_best_effort(parent);
    Ok(CatalogBackupInfo {
        destination: target,
        schema_version: CATALOG_SCHEMA_VERSION,
        size_bytes,
        created_at: unix_now(),
    })
}

/// Remove stale backup/restore staging files and stale backup lock files next
/// to `catalog_path`. Only files matching our own deterministic prefixes and
/// older than `max_age` are removed; the live catalog, its WAL/SHM/journal
/// companions and unrelated lock files are never considered.
pub fn cleanup_stale_backup_artifacts(
    catalog_path: &Path,
    now: SystemTime,
    max_age: Duration,
) -> Result<BackupCleanupReport, PersistenceError> {
    let mut report = BackupCleanupReport::default();
    let parent = catalog_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        return Ok(report);
    }
    let catalog_name = catalog_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(CATALOG_FILENAME);
    let backup_prefix = format!("{catalog_name}.backup-staging-");
    let restore_prefix = format!("{catalog_name}.restore-staging-");
    let dotted_backup_prefix = format!(".{backup_prefix}");
    let dotted_restore_prefix = format!(".{restore_prefix}");
    let lock_name = format!("{catalog_name}.backup.lock");
    let entries = fs::read_dir(parent).map_err(|e| PersistenceError::io(parent, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| PersistenceError::io(parent, e))?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let is_lock = name == lock_name;
        let is_staging = name.starts_with(&backup_prefix)
            || name.starts_with(&restore_prefix)
            || name.starts_with(&dotted_backup_prefix)
            || name.starts_with(&dotted_restore_prefix);
        if !is_lock && !is_staging {
            continue;
        }
        let meta = match fs::metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(PersistenceError::io(&path, e)),
        };
        if !meta.is_file() {
            continue;
        }
        if !is_stale(&path, &meta, now, max_age) {
            report.retained_fresh.push(path);
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => {
                if is_lock {
                    report.removed_locks.push(path);
                } else {
                    report.removed_staging.push(path);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(PersistenceError::io(&path, e)),
        }
    }
    Ok(report)
}

pub(crate) fn cleanup_stale_on_open(catalog_path: &Path) -> Result<(), PersistenceError> {
    let _ = cleanup_stale_backup_artifacts(
        catalog_path,
        SystemTime::now(),
        Duration::from_secs(DEFAULT_BACKUP_STALE_AGE_SECS),
    )?;
    Ok(())
}

fn is_stale(path: &Path, meta: &fs::Metadata, now: SystemTime, max_age: Duration) -> bool {
    if let Ok(modified) = meta.modified()
        && let Ok(age) = now.duration_since(modified)
        && age > max_age
    {
        return true;
    }
    // Lock files also carry `created_unix=<secs>` allowing deterministic stale
    // detection even if filesystem mtime was preserved/copied.
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(".backup.lock"))
        && let Ok(content) = fs::read_to_string(path)
        && let Some(stamp) = content
            .split(';')
            .find_map(|part| part.strip_prefix("created_unix="))
            .and_then(|value| value.trim().parse::<u64>().ok())
    {
        let now_secs = now
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if now_secs.saturating_sub(stamp) > max_age.as_secs() {
            return true;
        }
    }
    false
}

fn verify_catalog_file(path: &Path, label: &str) -> Result<(), PersistenceError> {
    let conn =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| {
            PersistenceError::BackupVerificationFailed(format!(
                "{label} cannot be opened as SQLite database {}: {e}",
                path.display()
            ))
        })?;
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|e| {
            PersistenceError::BackupVerificationFailed(format!(
                "{label} integrity_check failed: {e}"
            ))
        })?;
    if !integrity.eq_ignore_ascii_case("ok") {
        return Err(PersistenceError::BackupVerificationFailed(format!(
            "{label} failed integrity_check: {integrity}"
        )));
    }
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|e| {
            PersistenceError::BackupVerificationFailed(format!(
                "{label} user_version query failed: {e}"
            ))
        })?;
    if version != CATALOG_SCHEMA_VERSION {
        if version > CATALOG_SCHEMA_VERSION {
            return Err(PersistenceError::UnsupportedCatalogVersion(version));
        }
        return Err(PersistenceError::BackupVerificationFailed(format!(
            "{label} has unsupported catalog schema version {version}"
        )));
    }
    sidecar::verify_schema(&conn).map_err(|e| {
        PersistenceError::BackupVerificationFailed(format!(
            "{label} sidecar schema check failed: {e}"
        ))
    })?;
    for table in ["worlds", "branches", "checkpoints", "objects", "leases"] {
        let exists: Option<String> = conn
            .query_row(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |row| row.get(0),
            )
            .ok();
        if exists.is_none() {
            return Err(PersistenceError::BackupVerificationFailed(format!(
                "{label} is missing required catalog table {table}"
            )));
        }
    }
    Ok(())
}

fn normalized_new_path(path: &Path) -> Result<PathBuf, PersistenceError> {
    let file_name = path.file_name().ok_or_else(|| {
        PersistenceError::InvalidBackupTarget(format!("path has no file name: {}", path.display()))
    })?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        fs::create_dir_all(parent).map_err(|e| PersistenceError::io(parent, e))?;
    }
    let canonical_parent = fs::canonicalize(parent).map_err(|e| PersistenceError::io(parent, e))?;
    Ok(canonical_parent.join(file_name))
}

fn reject_live_paths(catalog_path: &Path, destination: &Path) -> Result<(), PersistenceError> {
    let live = if catalog_path.exists() {
        fs::canonicalize(catalog_path).map_err(|e| PersistenceError::io(catalog_path, e))?
    } else {
        normalized_new_path(catalog_path)?
    };
    let mut live_related = vec![live.clone()];
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut os: OsString = live.as_os_str().to_os_string();
        os.push(suffix);
        live_related.push(PathBuf::from(os));
    }
    if live_related.iter().any(|path| path == destination) {
        return Err(PersistenceError::InvalidBackupTarget(format!(
            "backup destination collides with live catalog file: {}",
            destination.display()
        )));
    }
    Ok(())
}

fn catalog_aux_path(catalog_path: &Path, suffix: &str) -> PathBuf {
    let name = catalog_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(CATALOG_FILENAME);
    let parent = catalog_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    parent.join(format!("{name}.{suffix}"))
}

fn unique_stage_path(catalog_path: &Path, kind: &str) -> Result<PathBuf, PersistenceError> {
    let parent = catalog_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = catalog_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(CATALOG_FILENAME);
    let (path, guard) = unique_stage_path_named(parent, &format!("{name}.{kind}"))?;
    drop(guard);
    Ok(path)
}

fn unique_stage_path_named(
    parent: &Path,
    prefix: &str,
) -> Result<(PathBuf, StagingGuard), PersistenceError> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0..128u32 {
        let name = format!(".{prefix}-{}-{nanos}-{attempt}.tmp", std::process::id());
        let path = parent.join(name);
        if !path.exists() {
            return Ok((path.clone(), StagingGuard::new(path)));
        }
    }
    Err(PersistenceError::BackupFailed(
        "could not allocate unique backup staging file name".to_owned(),
    ))
}

fn sync_file(path: &Path) -> Result<u64, PersistenceError> {
    let file = OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(|e| PersistenceError::io(path, e))?;
    file.sync_all().map_err(|e| PersistenceError::io(path, e))?;
    let meta = fs::metadata(path).map_err(|e| PersistenceError::io(path, e))?;
    Ok(meta.len())
}

#[cfg(unix)]
fn sync_parent_best_effort(parent: &Path) {
    if let Ok(dir) = std::fs::File::open(parent) {
        let _ = dir.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_parent_best_effort(_parent: &Path) {}
