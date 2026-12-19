//! Offline deep fsck and conservative catalog rebuild from CAS manifests.
//!
//! The CAS object directory is treated as the source of truth for durable
//! manifests and section objects. `fsck` compares that truth with the SQLite
//! catalog and reports issues; `repair` rebuilds missing/mismatched catalog
//! rows (`worlds`, `objects`, `branches`, `checkpoints`,
//! `checkpoint_objects`) from validated manifests inside one SQLite
//! transaction. Branch heads are only changed when `repair_heads` is
//! explicitly requested. CAS corruption is reported and never erased or
//! overwritten. Dry-run never creates, modifies or deletes any file.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, TransactionBehavior, params};
use vitagene_protocol::{
    BranchId, CheckpointId, Digest, ManifestV1, ObjectKind, V1_SCHEMA_VERSION, V2_SCHEMA_VERSION,
    VersionRegistry, WorldId, WorldSnapshot, WorldSnapshotV2,
};

use crate::cas::{CasStore, StoredHeader};
use crate::catalog::{CATALOG_FILENAME, Catalog, CatalogObjectRow, CheckpointStatus};
use crate::error::PersistenceError;
use crate::repository::WorldRepository;

const CORE_TABLES: [&str; 7] = [
    "worlds",
    "branches",
    "checkpoints",
    "checkpoint_tags",
    "objects",
    "checkpoint_objects",
    "leases",
];

/// Options for [`fsck_repository`] / [`WorldRepository::fsck`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsckOptions {
    /// Do not mutate anything (report only, or preview repair actions).
    pub dry_run: bool,
    /// Rebuild missing/mismatched catalog metadata from CAS manifests.
    pub repair: bool,
    /// Explicitly allow branch head repair/clear when a head is missing or
    /// unhealthy. Requires `repair`; never implied.
    pub repair_heads: bool,
}

impl Default for FsckOptions {
    fn default() -> Self {
        Self::inspect()
    }
}

impl FsckOptions {
    /// Read-only inspection (no repair, no mutation).
    pub fn inspect() -> Self {
        Self {
            dry_run: true,
            repair: false,
            repair_heads: false,
        }
    }

    /// Preview repair actions without mutating anything.
    pub fn repair_dry_run() -> Self {
        Self {
            dry_run: true,
            repair: true,
            repair_heads: false,
        }
    }

    /// Apply catalog repair (heads untouched).
    pub fn repair() -> Self {
        Self {
            dry_run: false,
            repair: true,
            repair_heads: false,
        }
    }

    pub fn with_repair_heads(mut self, repair_heads: bool) -> Self {
        self.repair_heads = repair_heads;
        self
    }
}

/// One detected fsck issue. Deterministic and stable codes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FsckIssue {
    pub code: String,
    pub target: String,
    pub message: String,
    pub repairable: bool,
}

/// One repair action (planned in dry-run/inspect, applied with `repair`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FsckAction {
    pub code: String,
    pub target: String,
    pub detail: String,
}

/// Result of an fsck/repair pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsckReport {
    pub dry_run: bool,
    pub repair: bool,
    pub repair_heads: bool,
    /// True only when `repair` was requested and mutations were applied.
    pub applied: bool,
    pub manifests_scanned: u64,
    pub manifests_valid: u64,
    pub checkpoints_expected: u64,
    pub objects_expected: u64,
    pub issues: Vec<FsckIssue>,
    pub actions: Vec<FsckAction>,
    /// Issues still present after the pass (same as `issues` when nothing was
    /// applied). Empty means the repository is healthy.
    pub remaining_issues: Vec<FsckIssue>,
    /// Backup path if a corrupt catalog was quarantined during repair.
    pub quarantined_catalog: Option<PathBuf>,
}

impl FsckReport {
    pub fn is_ok(&self) -> bool {
        self.remaining_issues.is_empty()
    }
}

/// Lowercase hex encoding helper shared with deep verify diagnostics.
pub(crate) fn hex_bytes(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ObjectMeta {
    kind: ObjectKind,
    schema_version: u16,
    raw_bytes: u64,
    stored_bytes: u64,
}

impl ObjectMeta {
    fn to_row(&self, digest: Digest) -> CatalogObjectRow {
        CatalogObjectRow {
            digest,
            kind: self.kind,
            schema_version: self.schema_version,
            raw_bytes: self.raw_bytes,
            stored_bytes: self.stored_bytes,
        }
    }
}

#[derive(Debug, Clone)]
struct ManifestInfo {
    id: CheckpointId,
    manifest: ManifestV1,
    manifest_meta: ObjectMeta,
    /// Valid section objects (descriptor digest -> metadata).
    closure: BTreeMap<Digest, ObjectMeta>,
    healthy: bool,
}

#[derive(Debug, Default)]
struct CasScan {
    headers: BTreeMap<Digest, StoredHeader>,
    object_meta: BTreeMap<Digest, ObjectMeta>,
    manifests: BTreeMap<CheckpointId, ManifestInfo>,
    file_errors: BTreeMap<Digest, String>,
    manifest_errors: BTreeMap<Digest, String>,
    manifests_scanned: u64,
    manifests_valid: u64,
    issues: BTreeSet<FsckIssue>,
}

fn issue(
    code: &str,
    target: impl Into<String>,
    message: impl Into<String>,
    repairable: bool,
) -> FsckIssue {
    FsckIssue {
        code: code.to_owned(),
        target: target.into(),
        message: message.into(),
        repairable,
    }
}

fn action(code: &str, target: impl Into<String>, detail: impl Into<String>) -> FsckAction {
    FsckAction {
        code: code.to_owned(),
        target: target.into(),
        detail: detail.into(),
    }
}

fn scan_cas(cas: &CasStore) -> Result<CasScan, PersistenceError> {
    let mut scan = CasScan::default();
    for path in collect_files(&cas.objects_dir())? {
        if path.extension().and_then(|ext| ext.to_str()) != Some("vgo") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            scan.issues.insert(issue(
                "cas_object_invalid_name",
                path.display().to_string(),
                "object file has no UTF-8 stem",
                false,
            ));
            continue;
        };
        let Ok(digest) = Digest::from_hex(stem) else {
            scan.issues.insert(issue(
                "cas_object_invalid_name",
                path.display().to_string(),
                "object file name is not a 64-hex digest",
                false,
            ));
            continue;
        };
        let expected_path = cas.object_path(&digest);
        if expected_path != path {
            scan.issues.insert(issue(
                "cas_object_stray_path",
                path.display().to_string(),
                format!(
                    "object {digest} is not at its canonical CAS path {}",
                    expected_path.display()
                ),
                false,
            ));
            continue;
        }
        match cas.inspect_header(&digest) {
            Ok(header) => {
                let meta = ObjectMeta {
                    kind: header.kind,
                    schema_version: header.schema_version,
                    raw_bytes: header.uncompressed_length,
                    stored_bytes: header.stored_bytes,
                };
                scan.object_meta.insert(digest, meta.clone());
                scan.headers.insert(digest, header.clone());
                if header.kind == ObjectKind::Manifest {
                    scan.manifests_scanned += 1;
                    if header.schema_version != V1_SCHEMA_VERSION {
                        let reason = format!(
                            "manifest object has unsupported schema version {}",
                            header.schema_version
                        );
                        scan.manifest_errors.insert(digest, reason.clone());
                        scan.issues.insert(issue(
                            "manifest_invalid",
                            digest.to_hex(),
                            reason,
                            false,
                        ));
                        continue;
                    }
                    match cas.get_object(&digest) {
                        Ok(object) => {
                            let decoded = ManifestV1::decode_payload(&object.payload)
                                .map_err(|err| err.to_string())
                                .and_then(|manifest| {
                                    let id = CheckpointId::from_digest(digest);
                                    match manifest.checkpoint_id() {
                                        Ok(computed) if computed == id => {}
                                        Ok(computed) => {
                                            return Err(format!(
                                                "manifest checkpoint id mismatch: computed {computed}"
                                            ));
                                        }
                                        Err(err) => return Err(err.to_string()),
                                    }
                                    manifest
                                        .verify_state_hash()
                                        .map_err(|err| err.to_string())?;
                                    Ok(manifest)
                                });
                            match decoded {
                                Ok(manifest) => {
                                    let id = CheckpointId::from_digest(digest);
                                    let manifest_meta = ObjectMeta {
                                        kind: ObjectKind::Manifest,
                                        schema_version: V1_SCHEMA_VERSION,
                                        raw_bytes: object.raw_bytes,
                                        stored_bytes: object.stored_bytes,
                                    };
                                    scan.manifests.insert(
                                        id,
                                        ManifestInfo {
                                            id,
                                            manifest,
                                            manifest_meta,
                                            closure: BTreeMap::new(),
                                            healthy: true,
                                        },
                                    );
                                    scan.manifests_valid += 1;
                                }
                                Err(reason) => {
                                    scan.manifest_errors.insert(digest, reason.clone());
                                    scan.issues.insert(issue(
                                        "manifest_invalid",
                                        digest.to_hex(),
                                        reason,
                                        false,
                                    ));
                                }
                            }
                        }
                        Err(err) => {
                            let reason = err.to_string();
                            scan.manifest_errors.insert(digest, reason.clone());
                            scan.issues.insert(issue(
                                "manifest_invalid",
                                digest.to_hex(),
                                reason,
                                false,
                            ));
                        }
                    }
                }
            }
            Err(err) => {
                let reason = err.to_string();
                scan.file_errors.insert(digest, reason.clone());
                scan.issues
                    .insert(issue("cas_object_corrupt", digest.to_hex(), reason, false));
            }
        }
    }
    validate_manifests(cas, &mut scan)?;
    Ok(scan)
}

fn validate_manifests(cas: &CasStore, scan: &mut CasScan) -> Result<(), PersistenceError> {
    let ids: Vec<CheckpointId> = scan.manifests.keys().copied().collect();
    for id in ids {
        let (manifest, manifest_meta) = {
            let info = &scan.manifests[&id];
            (info.manifest.clone(), info.manifest_meta.clone())
        };
        let mut closure: BTreeMap<Digest, ObjectMeta> = BTreeMap::new();
        let mut payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = BTreeMap::new();
        let mut healthy = true;
        let mut literal_issues: Vec<FsckIssue> = Vec::new();
        let mut skipped_optional = 0usize;

        for desc in &manifest.sections {
            let kind = match desc.object_kind() {
                Ok(kind) => kind,
                Err(_) => {
                    if desc.required {
                        healthy = false;
                        literal_issues.push(issue(
                            "manifest_section_unknown_required",
                            id.to_hex(),
                            format!("required section kind {} is unknown", desc.kind),
                            false,
                        ));
                    } else {
                        skipped_optional += 1;
                    }
                    continue;
                }
            };
            if kind == ObjectKind::Manifest {
                healthy = false;
                literal_issues.push(issue(
                    "manifest_section_invalid_kind",
                    id.to_hex(),
                    "manifest kind is not allowed as a snapshot section",
                    false,
                ));
                continue;
            }
            let supported = match manifest.snapshot_schema_version {
                V1_SCHEMA_VERSION => VersionRegistry::V1.check(kind, desc.schema_version).is_ok(),
                V2_SCHEMA_VERSION => {
                    VersionRegistry::V2.check(kind, desc.schema_version).is_ok()
                        && desc.schema_version == V2_SCHEMA_VERSION
                }
                _ => false,
            };
            if !supported {
                if desc.required {
                    healthy = false;
                    literal_issues.push(issue(
                        "manifest_section_unsupported",
                        id.to_hex(),
                        format!(
                            "required section {} v{} is unsupported",
                            desc.kind, desc.schema_version
                        ),
                        false,
                    ));
                } else {
                    skipped_optional += 1;
                }
                continue;
            }
            let digest = desc.object_digest;
            if let Some(reason) = scan.file_errors.get(&digest) {
                healthy = false;
                literal_issues.push(issue(
                    "section_object_corrupt",
                    digest.to_hex(),
                    reason.clone(),
                    false,
                ));
                continue;
            }
            if !scan.headers.contains_key(&digest) && !scan.object_meta.contains_key(&digest) {
                healthy = false;
                literal_issues.push(issue(
                    "section_object_missing",
                    digest.to_hex(),
                    format!(
                        "checkpoint {id} references missing section {} v{}",
                        desc.kind, desc.schema_version
                    ),
                    false,
                ));
                continue;
            }
            match cas.get_checked(&digest, kind, desc.schema_version) {
                Ok(object) => {
                    let meta = ObjectMeta {
                        kind: object.kind,
                        schema_version: object.schema_version,
                        raw_bytes: object.raw_bytes,
                        stored_bytes: object.stored_bytes,
                    };
                    scan.object_meta.insert(digest, meta.clone());
                    closure.insert(digest, meta);
                    payloads.insert((desc.kind, desc.logical_key.clone()), object.payload);
                }
                Err(PersistenceError::ObjectNotFound { .. }) => {
                    healthy = false;
                    literal_issues.push(issue(
                        "section_object_missing",
                        digest.to_hex(),
                        format!("checkpoint {id} references missing section object {digest}"),
                        false,
                    ));
                }
                Err(PersistenceError::CorruptObject { digest, reason }) => {
                    healthy = false;
                    scan.file_errors.insert(digest, reason.clone());
                    literal_issues.push(issue(
                        "section_object_corrupt",
                        digest.to_hex(),
                        reason,
                        false,
                    ));
                }
                Err(err) => {
                    healthy = false;
                    literal_issues.push(issue(
                        "section_object_corrupt",
                        digest.to_hex(),
                        err.to_string(),
                        false,
                    ));
                }
            }
        }

        if healthy {
            let decode_result =
                validate_snapshot_decode(id, &manifest, &payloads, skipped_optional);
            if let Some(snapshot_issue) = decode_result {
                healthy = false;
                literal_issues.push(snapshot_issue);
            }
        }

        let info = scan.manifests.get_mut(&id).expect("manifest exists");
        info.closure = closure;
        info.manifest_meta = manifest_meta;
        info.healthy = healthy;
        for item in literal_issues {
            scan.issues.insert(item);
        }
    }
    Ok(())
}

fn validate_snapshot_decode(
    id: CheckpointId,
    manifest: &ManifestV1,
    payloads: &BTreeMap<(u16, Vec<u8>), Vec<u8>>,
    skipped_optional: usize,
) -> Option<FsckIssue> {
    match manifest.snapshot_schema_version {
        V1_SCHEMA_VERSION => {
            let snapshot = match WorldSnapshot::from_manifest_sections(manifest, payloads) {
                Ok(snapshot) => snapshot,
                Err(err) => {
                    return Some(issue(
                        "snapshot_decode_failed",
                        id.to_hex(),
                        format!("v1 snapshot decode failed: {err}"),
                        false,
                    ));
                }
            };
            if snapshot.world_config.world_id != manifest.world_id
                || snapshot.scheduler.tick != manifest.tick
            {
                return Some(issue(
                    "snapshot_invariant_failed",
                    id.to_hex(),
                    "decoded v1 snapshot world_id/tick disagrees with manifest",
                    false,
                ));
            }
            if let Ok(actual) = snapshot.state_hash()
                && actual != manifest.state_hash
            {
                return Some(issue(
                    "snapshot_invariant_failed",
                    id.to_hex(),
                    format!(
                        "decoded v1 snapshot state_hash {actual} disagrees with manifest {}",
                        manifest.state_hash
                    ),
                    false,
                ));
            }
            if skipped_optional == 0
                && let Ok(encoded) = snapshot.encode_sections()
            {
                let mut expected: BTreeSet<_> = manifest
                    .sections
                    .iter()
                    .map(|d| {
                        (
                            d.kind,
                            d.schema_version,
                            d.logical_key.clone(),
                            d.object_digest,
                            d.required,
                        )
                    })
                    .collect();
                for section in &encoded {
                    let desc = section.descriptor();
                    let sig = (
                        desc.kind,
                        desc.schema_version,
                        desc.logical_key,
                        desc.object_digest,
                        desc.required,
                    );
                    if !expected.remove(&sig) {
                        return Some(issue(
                            "snapshot_invariant_failed",
                            id.to_hex(),
                            "decoded v1 snapshot re-encodes to descriptors absent from manifest",
                            false,
                        ));
                    }
                }
                if !expected.is_empty() {
                    return Some(issue(
                        "snapshot_invariant_failed",
                        id.to_hex(),
                        "decoded v1 snapshot re-encoding omits manifest descriptors",
                        false,
                    ));
                }
            }
            None
        }
        V2_SCHEMA_VERSION => {
            let snapshot = match WorldSnapshotV2::from_manifest_sections(manifest, payloads) {
                Ok(snapshot) => snapshot,
                Err(err) => {
                    return Some(issue(
                        "snapshot_decode_failed",
                        id.to_hex(),
                        format!("v2 snapshot decode failed: {err}"),
                        false,
                    ));
                }
            };
            if snapshot.world_config.world_id != manifest.world_id
                || snapshot.scheduler.tick != manifest.tick
            {
                return Some(issue(
                    "snapshot_invariant_failed",
                    id.to_hex(),
                    "decoded v2 snapshot world_id/tick disagrees with manifest",
                    false,
                ));
            }
            if let Ok(actual) = snapshot.state_hash()
                && actual != manifest.state_hash
            {
                return Some(issue(
                    "snapshot_invariant_failed",
                    id.to_hex(),
                    format!(
                        "decoded v2 snapshot state_hash {actual} disagrees with manifest {}",
                        manifest.state_hash
                    ),
                    false,
                ));
            }
            if skipped_optional == 0
                && let Ok(encoded) = snapshot.encode_sections()
            {
                let mut expected: BTreeSet<_> = manifest
                    .sections
                    .iter()
                    .map(|d| {
                        (
                            d.kind,
                            d.schema_version,
                            d.logical_key.clone(),
                            d.object_digest,
                            d.required,
                        )
                    })
                    .collect();
                for section in &encoded {
                    let desc = section.descriptor();
                    let sig = (
                        desc.kind,
                        desc.schema_version,
                        desc.logical_key,
                        desc.object_digest,
                        desc.required,
                    );
                    if !expected.remove(&sig) {
                        return Some(issue(
                            "snapshot_invariant_failed",
                            id.to_hex(),
                            "decoded v2 snapshot re-encodes to descriptors absent from manifest",
                            false,
                        ));
                    }
                }
                if !expected.is_empty() {
                    return Some(issue(
                        "snapshot_invariant_failed",
                        id.to_hex(),
                        "decoded v2 snapshot re-encoding omits manifest descriptors",
                        false,
                    ));
                }
            }
            None
        }
        _ => Some(issue(
            "snapshot_decode_failed",
            id.to_hex(),
            format!(
                "unsupported snapshot schema version {}",
                manifest.snapshot_schema_version
            ),
            false,
        )),
    }
}

#[derive(Debug, Clone)]
struct WorldRowLite {
    id: WorldId,
    created_at: i64,
    config_version: i64,
}

#[derive(Debug, Clone)]
struct BranchRowLite {
    id: BranchId,
    world_id: WorldId,
    name: String,
    head_checkpoint: Option<CheckpointId>,
    fork_checkpoint: Option<CheckpointId>,
    created_at: i64,
}

#[derive(Debug, Clone)]
struct CheckpointRowLite {
    id: CheckpointId,
    world_id: WorldId,
    branch_id: BranchId,
    parent_id: Option<CheckpointId>,
    tick: u64,
    created_at: i64,
    state_hash: Digest,
    status: CheckpointStatus,
    pinned: bool,
}

#[derive(Debug, Clone, Default)]
struct CatalogView {
    exists: bool,
    readable: bool,
    worlds: Vec<WorldRowLite>,
    branches: BTreeMap<BranchId, BranchRowLite>,
    checkpoints: BTreeMap<CheckpointId, CheckpointRowLite>,
    objects: BTreeMap<Digest, CatalogObjectRow>,
    checkpoint_objects: BTreeSet<(CheckpointId, Digest)>,
}

fn blob16(blob: &[u8]) -> Result<[u8; 16], PersistenceError> {
    blob.try_into().map_err(|_| {
        PersistenceError::InvalidCatalogData(format!(
            "id blob has length {}, expected 16",
            blob.len()
        ))
    })
}

fn blob32(blob: &[u8]) -> Result<[u8; 32], PersistenceError> {
    blob.try_into().map_err(|_| {
        PersistenceError::InvalidCatalogData(format!(
            "digest blob has length {}, expected 32",
            blob.len()
        ))
    })
}

fn read_catalog(world_dir: &Path) -> Result<(CatalogView, BTreeSet<FsckIssue>), PersistenceError> {
    let mut issues = BTreeSet::new();
    let path = world_dir.join(CATALOG_FILENAME);
    let mut view = CatalogView::default();
    if !path.exists() {
        issues.insert(issue(
            "catalog_missing",
            CATALOG_FILENAME,
            format!("catalog database is missing at {}", path.display()),
            true,
        ));
        return Ok((view, issues));
    }
    view.exists = true;
    // Inspect a private copy of the catalog (plus any WAL) so read-only
    // inspection never creates or mutates `-wal`/`-shm` files next to the live
    // catalog. The copy lives in an OS temp directory and is removed on drop.
    let temp = match tempfile::tempdir() {
        Ok(temp) => temp,
        Err(err) => {
            issues.insert(issue(
                "catalog_corrupt",
                CATALOG_FILENAME,
                format!("cannot create temporary inspection directory: {err}"),
                true,
            ));
            return Ok((view, issues));
        }
    };
    let copy_path = temp.path().join(CATALOG_FILENAME);
    if let Err(err) = fs::copy(&path, &copy_path) {
        issues.insert(issue(
            "catalog_corrupt",
            CATALOG_FILENAME,
            format!("cannot copy catalog for read-only inspection: {err}"),
            true,
        ));
        return Ok((view, issues));
    }
    let source_wal = PathBuf::from(format!("{}-wal", path.display()));
    if source_wal.is_file() {
        let copy_wal = PathBuf::from(format!("{}-wal", copy_path.display()));
        if let Err(err) = fs::copy(&source_wal, &copy_wal) {
            issues.insert(issue(
                "catalog_corrupt",
                CATALOG_FILENAME,
                format!("cannot copy catalog WAL for read-only inspection: {err}"),
                true,
            ));
            return Ok((view, issues));
        }
    }
    let conn = match Connection::open(&copy_path) {
        Ok(conn) => conn,
        Err(err) => {
            issues.insert(issue(
                "catalog_corrupt",
                CATALOG_FILENAME,
                format!("cannot open catalog copy: {err}"),
                true,
            ));
            return Ok((view, issues));
        }
    };
    let _ = conn.execute_batch("PRAGMA query_only = ON");
    let _ = conn.busy_timeout(Duration::from_secs(5));
    let integrity: Result<String, _> =
        conn.query_row("PRAGMA integrity_check", [], |row| row.get(0));
    match integrity {
        Ok(value) if value.eq_ignore_ascii_case("ok") => {}
        Ok(value) => {
            issues.insert(issue(
                "catalog_corrupt",
                CATALOG_FILENAME,
                format!("catalog integrity_check failed: {value}"),
                true,
            ));
            return Ok((view, issues));
        }
        Err(err) => {
            issues.insert(issue(
                "catalog_corrupt",
                CATALOG_FILENAME,
                format!("catalog integrity_check error: {err}"),
                true,
            ));
            return Ok((view, issues));
        }
    }
    for table in CORE_TABLES {
        let found: Option<String> = conn
            .query_row(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |row| row.get(0),
            )
            .ok();
        if found.is_none() {
            issues.insert(issue(
                "catalog_corrupt",
                CATALOG_FILENAME,
                format!("catalog is missing required table {table}"),
                true,
            ));
            return Ok((view, issues));
        }
    }

    let load_error = (|| -> Result<(), PersistenceError> {
        {
            let mut stmt =
                conn.prepare("SELECT id, created_at, config_version FROM worlds ORDER BY id ASC")?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows {
                let (blob, created_at, config_version) = row?;
                view.worlds.push(WorldRowLite {
                    id: WorldId::from_bytes(blob16(&blob)?),
                    created_at,
                    config_version,
                });
            }
        }
        {
            let mut stmt = conn.prepare(
                "SELECT id, world_id, name, head_checkpoint, fork_checkpoint, created_at
                 FROM branches ORDER BY id ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<Vec<u8>>>(3)?,
                    row.get::<_, Option<Vec<u8>>>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            })?;
            for row in rows {
                let (id, world, name, head, fork, created_at) = row?;
                let branch = BranchRowLite {
                    id: BranchId::from_bytes(blob16(&id)?),
                    world_id: WorldId::from_bytes(blob16(&world)?),
                    name,
                    head_checkpoint: head
                        .map(|b| blob32(&b).map(CheckpointId::from_bytes))
                        .transpose()?,
                    fork_checkpoint: fork
                        .map(|b| blob32(&b).map(CheckpointId::from_bytes))
                        .transpose()?,
                    created_at,
                };
                view.branches.insert(branch.id, branch);
            }
        }
        {
            let mut stmt = conn.prepare(
                "SELECT id, world_id, branch_id, parent_id, tick, created_at, state_hash, status, pinned
                 FROM checkpoints ORDER BY id ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                    row.get::<_, Option<Vec<u8>>>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, Vec<u8>>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            })?;
            for row in rows {
                let (id, world, branch, parent, tick, created_at, state_hash, status, pinned) =
                    row?;
                let tick = u64::try_from(tick)
                    .map_err(|_| PersistenceError::InvalidCatalogData("negative tick".into()))?;
                let checkpoint = CheckpointRowLite {
                    id: CheckpointId::from_bytes(blob32(&id)?),
                    world_id: WorldId::from_bytes(blob16(&world)?),
                    branch_id: BranchId::from_bytes(blob16(&branch)?),
                    parent_id: parent
                        .map(|b| blob32(&b).map(CheckpointId::from_bytes))
                        .transpose()?,
                    tick,
                    created_at,
                    state_hash: Digest::from_bytes(blob32(&state_hash)?),
                    status: CheckpointStatus::parse(&status)?,
                    pinned: match pinned {
                        0 => false,
                        1 => true,
                        other => {
                            return Err(PersistenceError::InvalidCatalogData(format!(
                                "invalid pinned flag {other}"
                            )));
                        }
                    },
                };
                view.checkpoints.insert(checkpoint.id, checkpoint);
            }
        }
        {
            let mut stmt = conn.prepare(
                "SELECT hash, kind, schema_version, raw_bytes, stored_bytes FROM objects ORDER BY hash ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })?;
            for row in rows {
                let (hash, kind, schema, raw, stored) = row?;
                let kind_u16 = u16::try_from(kind).map_err(|_| {
                    PersistenceError::InvalidCatalogData(format!("invalid object kind {kind}"))
                })?;
                let kind = ObjectKind::from_u16(kind_u16)?;
                let schema_version = u16::try_from(schema).map_err(|_| {
                    PersistenceError::InvalidCatalogData(format!("invalid schema version {schema}"))
                })?;
                let raw_bytes = u64::try_from(raw).map_err(|_| {
                    PersistenceError::InvalidCatalogData("negative raw_bytes".into())
                })?;
                let stored_bytes = u64::try_from(stored).map_err(|_| {
                    PersistenceError::InvalidCatalogData("negative stored_bytes".into())
                })?;
                let row = CatalogObjectRow {
                    digest: Digest::from_bytes(blob32(&hash)?),
                    kind,
                    schema_version,
                    raw_bytes,
                    stored_bytes,
                };
                view.objects.insert(row.digest, row);
            }
        }
        {
            let mut stmt = conn.prepare(
                "SELECT checkpoint_id, object_hash FROM checkpoint_objects
                 ORDER BY checkpoint_id ASC, object_hash ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?))
            })?;
            for row in rows {
                let (cp, obj) = row?;
                view.checkpoint_objects.insert((
                    CheckpointId::from_bytes(blob32(&cp)?),
                    Digest::from_bytes(blob32(&obj)?),
                ));
            }
        }
        Ok(())
    })();
    if let Err(err) = load_error {
        issues.insert(issue(
            "catalog_corrupt",
            CATALOG_FILENAME,
            format!("catalog rows cannot be read: {err}"),
            true,
        ));
        return Ok((
            CatalogView {
                exists: true,
                readable: false,
                ..Default::default()
            },
            issues,
        ));
    }
    view.readable = true;
    Ok((view, issues))
}

#[derive(Debug, Default)]
struct PlannedState {
    world: Option<WorldRowLite>,
    branches: BTreeMap<BranchId, BranchRowLite>,
    checkpoints: BTreeMap<CheckpointId, CheckpointRowLite>,
    objects: BTreeMap<Digest, CatalogObjectRow>,
    closure: BTreeMap<CheckpointId, BTreeSet<Digest>>,
}

#[derive(Debug, Default)]
struct Analysis {
    issues: BTreeSet<FsckIssue>,
    actions: BTreeSet<FsckAction>,
    planned: PlannedState,
    safe_to_repair: bool,
}

fn analyze(
    scan: &CasScan,
    catalog: &CatalogView,
    catalog_issues: &BTreeSet<FsckIssue>,
    options: &FsckOptions,
) -> Analysis {
    let mut out = Analysis {
        issues: scan.issues.clone(),
        actions: BTreeSet::new(),
        planned: PlannedState::default(),
        safe_to_repair: true,
    };
    for item in catalog_issues {
        out.issues.insert(item.clone());
    }
    if !catalog.exists {
        out.actions.insert(action(
            "create_catalog",
            CATALOG_FILENAME,
            "create a fresh catalog and rebuild metadata from CAS manifests",
        ));
    } else if !catalog.readable {
        out.actions.insert(action(
            "quarantine_corrupt_catalog",
            CATALOG_FILENAME,
            "quarantine the unreadable catalog file and rebuild a fresh catalog from CAS manifests",
        ));
    }

    // World truth from manifests.
    let world_ids: BTreeSet<WorldId> = scan
        .manifests
        .values()
        .map(|info| info.manifest.world_id)
        .collect();
    if world_ids.len() > 1 {
        out.issues.insert(issue(
            "multiple_worlds_in_cas",
            "objects",
            format!(
                "CAS contains manifests for {} different world ids",
                world_ids.len()
            ),
            false,
        ));
        out.safe_to_repair = false;
        return out;
    }
    if out.safe_to_repair
        && !catalog.worlds.is_empty()
        && (catalog.worlds.len() > 1
            || world_ids
                .iter()
                .next()
                .is_some_and(|id| catalog.worlds[0].id != *id))
    {
        out.issues.insert(issue(
            "world_row_conflict",
            "worlds",
            "existing catalog world row conflicts with CAS manifest world id",
            false,
        ));
        out.safe_to_repair = false;
    }
    if !out.safe_to_repair {
        return out;
    }

    if let Some(world_id) = world_ids.iter().next().copied() {
        let existing = catalog.worlds.first().filter(|row| row.id == world_id);
        let derived_config_version = scan
            .manifests
            .values()
            .map(|info| i64::from(info.manifest.snapshot_schema_version))
            .max()
            .unwrap_or(1);
        let config_version = existing
            .map(|row| row.config_version)
            .unwrap_or(derived_config_version);
        let planned_world = WorldRowLite {
            id: world_id,
            created_at: existing.map(|row| row.created_at).unwrap_or(0),
            config_version,
        };
        out.planned.world = Some(planned_world.clone());
        match existing {
            None => {
                out.issues.insert(issue(
                    "world_row_missing",
                    world_id.to_hex(),
                    "world row is missing from catalog",
                    true,
                ));
                out.actions.insert(action(
                    "upsert_world",
                    world_id.to_hex(),
                    format!("insert world row (created_at=0, config_version={config_version})"),
                ));
            }
            Some(row) if row.config_version != config_version => {
                out.issues.insert(issue(
                    "world_row_mismatch",
                    world_id.to_hex(),
                    format!(
                        "catalog world config_version {} differs from manifest schema version {}",
                        row.config_version, config_version
                    ),
                    true,
                ));
                out.actions.insert(action(
                    "upsert_world",
                    world_id.to_hex(),
                    format!("update world config_version to {config_version}"),
                ));
            }
            Some(_) => {}
        }
    }

    // Existing checkpoint rows that are pruned are preserved, never resurrected.
    let pruned_ids: BTreeSet<CheckpointId> = catalog
        .checkpoints
        .values()
        .filter(|row| row.status == CheckpointStatus::Pruned)
        .map(|row| row.id)
        .collect();

    for info in scan.manifests.values() {
        if pruned_ids.contains(&info.id) {
            continue;
        }
        let id = info.id;
        let manifest = &info.manifest;
        let existing = catalog.checkpoints.get(&id);
        let parent = match manifest.parent_checkpoint_id {
            Some(parent) => {
                let available = scan
                    .manifests
                    .get(&parent)
                    .is_some_and(|p| !pruned_ids.contains(&p.id))
                    || catalog.checkpoints.contains_key(&parent);
                if available {
                    Some(parent)
                } else {
                    out.issues.insert(issue(
                        "checkpoint_parent_missing",
                        id.to_hex(),
                        format!(
                            "parent checkpoint {parent} is missing from CAS/catalog; parent link cleared"
                        ),
                        true,
                    ));
                    out.actions.insert(action(
                        "clear_checkpoint_parent",
                        id.to_hex(),
                        format!("set parent_id to NULL (missing parent {parent})"),
                    ));
                    None
                }
            }
            None => None,
        };
        let planned_cp = CheckpointRowLite {
            id,
            world_id: manifest.world_id,
            branch_id: manifest.branch_id,
            parent_id: parent,
            tick: manifest.tick,
            created_at: existing.map(|row| row.created_at).unwrap_or(0),
            state_hash: manifest.state_hash,
            status: CheckpointStatus::Committed,
            pinned: existing.map(|row| row.pinned).unwrap_or(false),
        };
        match existing {
            None => {
                out.issues.insert(issue(
                    "checkpoint_row_missing",
                    id.to_hex(),
                    format!("checkpoint {id} is missing from the catalog"),
                    true,
                ));
                out.actions.insert(action(
                    "insert_checkpoint",
                    id.to_hex(),
                    format!(
                        "insert committed checkpoint row (branch {}, tick {})",
                        manifest.branch_id, manifest.tick
                    ),
                ));
            }
            Some(row) => {
                if row.world_id != planned_cp.world_id
                    || row.branch_id != planned_cp.branch_id
                    || row.parent_id != planned_cp.parent_id
                    || row.tick != planned_cp.tick
                    || row.state_hash != planned_cp.state_hash
                {
                    out.issues.insert(issue(
                        "checkpoint_row_mismatch",
                        id.to_hex(),
                        "catalog checkpoint row metadata differs from CAS manifest",
                        true,
                    ));
                    out.actions.insert(action(
                        "update_checkpoint",
                        id.to_hex(),
                        "rewrite checkpoint metadata from CAS manifest (pins/tags/created_at preserved)",
                    ));
                }
            }
        }
        out.planned.checkpoints.insert(id, planned_cp);

        // Objects + closure from this manifest.
        let mut insert_object = |digest: Digest, meta: &ObjectMeta| {
            let row = meta.to_row(digest);
            match catalog.objects.get(&digest) {
                None => {
                    out.issues.insert(issue(
                        "object_row_missing",
                        digest.to_hex(),
                        format!("object {digest} is missing from the catalog objects table"),
                        true,
                    ));
                    out.actions.insert(action(
                        "insert_object",
                        digest.to_hex(),
                        format!(
                            "insert object row kind={} schema={} raw={} stored={}",
                            row.kind, row.schema_version, row.raw_bytes, row.stored_bytes
                        ),
                    ));
                }
                Some(existing) => {
                    if existing.kind != row.kind
                        || existing.schema_version != row.schema_version
                        || existing.raw_bytes != row.raw_bytes
                        || existing.stored_bytes != row.stored_bytes
                    {
                        out.issues.insert(issue(
                            "object_row_mismatch",
                            digest.to_hex(),
                            "catalog object metadata differs from CAS object header",
                            true,
                        ));
                        out.actions.insert(action(
                            "update_object",
                            digest.to_hex(),
                            format!(
                                "rewrite object row kind={} schema={} raw={} stored={}",
                                row.kind, row.schema_version, row.raw_bytes, row.stored_bytes
                            ),
                        ));
                    }
                }
            }
            if let Some(previous) = out.planned.objects.get(&digest)
                && (previous.kind != row.kind
                    || previous.schema_version != row.schema_version
                    || previous.raw_bytes != row.raw_bytes
                    || previous.stored_bytes != row.stored_bytes)
            {
                out.issues.insert(issue(
                    "object_metadata_conflict",
                    digest.to_hex(),
                    "two manifests disagree on object metadata for the same digest",
                    false,
                ));
            }
            out.planned.objects.insert(digest, row);
        };

        insert_object(id.to_digest(), &info.manifest_meta);
        for (digest, meta) in &info.closure {
            insert_object(*digest, meta);
        }

        // Closure edges: rebuild exact set for the manifest's descriptors that
        // have metadata available in CAS truth or existing catalog.
        let mut desired: BTreeSet<Digest> = BTreeSet::new();
        desired.insert(id.to_digest());
        for desc in &manifest.sections {
            let digest = desc.object_digest;
            let known =
                out.planned.objects.contains_key(&digest) || catalog.objects.contains_key(&digest);
            let supported = match manifest.snapshot_schema_version {
                V1_SCHEMA_VERSION => desc.object_kind().ok().is_some_and(|kind| {
                    VersionRegistry::V1.check(kind, desc.schema_version).is_ok()
                }),
                V2_SCHEMA_VERSION => desc.object_kind().ok().is_some_and(|kind| {
                    VersionRegistry::V2.check(kind, desc.schema_version).is_ok()
                        && desc.schema_version == V2_SCHEMA_VERSION
                }),
                _ => false,
            };
            if supported && known {
                desired.insert(digest);
            }
        }
        let existing_edges: BTreeSet<Digest> = catalog
            .checkpoint_objects
            .iter()
            .filter(|(cp, _)| *cp == id)
            .map(|(_, digest)| *digest)
            .collect();
        for digest in desired.difference(&existing_edges) {
            out.issues.insert(issue(
                "closure_edge_missing",
                format!("{id}:{digest}"),
                "checkpoint_objects edge is missing from catalog",
                true,
            ));
            out.actions.insert(action(
                "insert_closure_edge",
                format!("{id}:{digest}"),
                "insert checkpoint_objects edge",
            ));
        }
        for digest in existing_edges.difference(&desired) {
            out.issues.insert(issue(
                "closure_edge_extra",
                format!("{id}:{digest}"),
                "checkpoint_objects contains an edge not present in the manifest closure",
                true,
            ));
            out.actions.insert(action(
                "delete_closure_edge",
                format!("{id}:{digest}"),
                "delete stale checkpoint_objects edge",
            ));
        }
        out.planned.closure.insert(id, desired);
    }

    // Catalog committed checkpoints that have no valid manifest in CAS.
    for row in catalog.checkpoints.values() {
        if row.status == CheckpointStatus::Pruned {
            continue;
        }
        if !scan.manifests.contains_key(&row.id) {
            out.issues.insert(issue(
                "checkpoint_manifest_unavailable",
                row.id.to_hex(),
                "catalog checkpoint has no valid manifest object in the CAS",
                false,
            ));
        }
    }

    // Branch grouping from non-pruned manifests.
    let mut branch_manifests: BTreeMap<BranchId, Vec<CheckpointId>> = BTreeMap::new();
    for info in scan.manifests.values() {
        if pruned_ids.contains(&info.id) {
            continue;
        }
        branch_manifests
            .entry(info.manifest.branch_id)
            .or_default()
            .push(info.id);
    }
    let mut branch_ids: BTreeSet<BranchId> = catalog.branches.keys().copied().collect();
    branch_ids.extend(branch_manifests.keys().copied());

    for branch_id in branch_ids {
        let manifest_ids = branch_manifests
            .get(&branch_id)
            .cloned()
            .unwrap_or_default();
        let existing = catalog.branches.get(&branch_id);
        let world_id = out
            .planned
            .world
            .as_ref()
            .map(|row| row.id)
            .or_else(|| existing.map(|row| row.world_id));
        let Some(world_id) = world_id else {
            continue;
        };

        // Newest healthy committed manifest on this branch (deterministic).
        let mut proposed: Option<(u64, String, CheckpointId)> = None;
        for cp_id in &manifest_ids {
            let Some(info) = scan.manifests.get(cp_id) else {
                continue;
            };
            if !info.healthy {
                continue;
            }
            let key = (info.manifest.tick, cp_id.to_hex(), *cp_id);
            if proposed
                .as_ref()
                .is_none_or(|(tick, hex, _)| (key.0, &key.1) > (*tick, hex))
            {
                proposed = Some(key);
            }
        }
        let proposed_head = proposed.map(|(_, _, id)| id);

        let existing_name = existing.map(|row| row.name.clone());
        let derived_name = {
            let base = format!("imported-{}", branch_id.to_hex());
            let mut candidate = base.clone();
            let mut suffix = 2u32;
            let used_names: BTreeSet<&str> =
                catalog.branches.values().map(|b| b.name.as_str()).collect();
            while used_names.contains(candidate.as_str()) {
                candidate = format!("{base}-{suffix}");
                suffix += 1;
            }
            candidate
        };
        let name = existing_name.clone().unwrap_or(derived_name);

        match existing {
            None => {
                out.issues.insert(issue(
                    "branch_row_missing",
                    branch_id.to_hex(),
                    format!("branch {branch_id} is missing from the catalog"),
                    true,
                ));
                let head = if options.repair_heads {
                    proposed_head
                } else {
                    None
                };
                out.actions.insert(action(
                    "insert_branch",
                    branch_id.to_hex(),
                    format!("insert branch row name={name:?} head={head:?}"),
                ));
                if !manifest_ids.is_empty() && head.is_none() {
                    out.issues.insert(issue(
                        "branch_head_missing",
                        branch_id.to_hex(),
                        format!(
                            "branch {branch_id} has no head; pass --repair-head with --repair to set head {:?}",
                            proposed_head
                        ),
                        false,
                    ));
                }
                out.planned.branches.insert(
                    branch_id,
                    BranchRowLite {
                        id: branch_id,
                        world_id,
                        name,
                        head_checkpoint: head,
                        fork_checkpoint: None,
                        created_at: 0,
                    },
                );
            }
            Some(row) => {
                if row.world_id != world_id {
                    out.issues.insert(issue(
                        "branch_world_mismatch",
                        branch_id.to_hex(),
                        "branch world_id differs from CAS manifest world id",
                        true,
                    ));
                    out.actions.insert(action(
                        "update_branch_world",
                        branch_id.to_hex(),
                        format!("set branch world_id to {world_id}"),
                    ));
                }
                let mut planned_head = row.head_checkpoint;
                let mut head_issue = None;
                match row.head_checkpoint {
                    None if !manifest_ids.is_empty() => {
                        head_issue = Some(issue(
                            "branch_head_missing",
                            branch_id.to_hex(),
                            format!(
                                "branch {branch_id} has no head; pass --repair-head with --repair to set head {:?}",
                                proposed_head
                            ),
                            false,
                        ));
                    }
                    Some(head) => {
                        let head_healthy = !pruned_ids.contains(&head)
                            && scan.manifests.get(&head).is_some_and(|info| {
                                info.healthy && info.manifest.branch_id == branch_id
                            });
                        if !head_healthy {
                            let present = scan.manifests.contains_key(&head)
                                || catalog.checkpoints.contains_key(&head);
                            let code = if present {
                                "branch_head_unhealthy"
                            } else {
                                "branch_head_missing_checkpoint"
                            };
                            head_issue = Some(issue(
                                code,
                                branch_id.to_hex(),
                                format!(
                                    "branch {branch_id} head {head} is invalid/unhealthy; proposed head {:?}",
                                    proposed_head
                                ),
                                false,
                            ));
                        }
                    }
                    None => {}
                }
                if let Some(mut head_issue_ref) = head_issue {
                    if options.repair_heads
                        && let Some(next) = proposed_head
                        && planned_head != Some(next)
                    {
                        head_issue_ref.repairable = true;
                        planned_head = Some(next);
                        out.actions.insert(action(
                            "set_branch_head",
                            branch_id.to_hex(),
                            format!("set branch head {:?} -> {:?}", row.head_checkpoint, next),
                        ));
                    }
                    out.issues.insert(head_issue_ref);
                }
                // Fork checkpoint FK validity.
                let fork_valid = row.fork_checkpoint.is_none_or(|fork| {
                    scan.manifests.contains_key(&fork) || catalog.checkpoints.contains_key(&fork)
                });
                let planned_fork = if fork_valid {
                    row.fork_checkpoint
                } else {
                    let missing = row.fork_checkpoint.expect("fork is invalid");
                    out.issues.insert(issue(
                        "branch_fork_missing",
                        branch_id.to_hex(),
                        format!("branch fork checkpoint {missing} is missing from CAS/catalog"),
                        true,
                    ));
                    out.actions.insert(action(
                        "clear_branch_fork",
                        branch_id.to_hex(),
                        format!("set fork_checkpoint to NULL (missing {missing})"),
                    ));
                    None
                };
                out.planned.branches.insert(
                    branch_id,
                    BranchRowLite {
                        id: branch_id,
                        world_id,
                        name,
                        head_checkpoint: planned_head,
                        fork_checkpoint: planned_fork,
                        created_at: row.created_at,
                    },
                );
            }
        }
    }

    out
}

/// Convenience free function: run fsck/repair directly on a world directory.
///
/// Supports damaged or missing catalogs (read-only inspection never creates
/// files; repair quarantines a corrupt/unreadable catalog before rebuilding).
pub fn fsck_repository(
    world_dir: impl AsRef<Path>,
    options: &FsckOptions,
) -> Result<FsckReport, PersistenceError> {
    if options.repair_heads && !options.repair {
        return Err(PersistenceError::InvalidRequest(
            "fsck repair_heads requires repair=true".to_owned(),
        ));
    }
    let world_dir = world_dir.as_ref();
    if !world_dir.is_dir() {
        return Err(PersistenceError::InvalidRequest(format!(
            "world directory does not exist: {}",
            world_dir.display()
        )));
    }
    let cas = CasStore::open_existing(world_dir)?;
    let scan = scan_cas(&cas)?;
    let (catalog, catalog_issues) = read_catalog(world_dir)?;
    let analysis = analyze(&scan, &catalog, &catalog_issues, options);

    let mut report = FsckReport {
        dry_run: options.dry_run,
        repair: options.repair,
        repair_heads: options.repair_heads,
        applied: false,
        manifests_scanned: scan.manifests_scanned,
        manifests_valid: scan.manifests_valid,
        checkpoints_expected: analysis.planned.checkpoints.len() as u64,
        objects_expected: analysis.planned.objects.len() as u64,
        issues: analysis.issues.iter().cloned().collect(),
        actions: analysis.actions.iter().cloned().collect(),
        remaining_issues: analysis.issues.iter().cloned().collect(),
        quarantined_catalog: None,
    };

    if options.repair && !options.dry_run && analysis.safe_to_repair {
        let catalog_path = world_dir.join(CATALOG_FILENAME);
        let fresh_catalog = !catalog.exists || !catalog.readable;
        let mut quarantined = None;
        if fresh_catalog && catalog.exists {
            quarantined = Some(quarantine_corrupt_catalog(&catalog_path)?);
        }
        // Re-open/create through the normal Catalog path (runs schema setup).
        let repo_catalog = Catalog::open(&catalog_path)?;
        apply_plan(&repo_catalog, &catalog, &analysis.planned, fresh_catalog)?;
        report.applied = true;
        report.quarantined_catalog = quarantined;
        // Rescan catalog for remaining issues (CAS scan unchanged).
        let (after_view, after_catalog_issues) = read_catalog(world_dir)?;
        let after = analyze(&scan, &after_view, &after_catalog_issues, options);
        report.remaining_issues = after.issues.iter().cloned().collect();
    }

    Ok(report)
}

impl WorldRepository {
    /// Inspect/repair this repository from its CAS manifests.
    pub fn fsck(&self, options: &FsckOptions) -> Result<FsckReport, PersistenceError> {
        fsck_repository(self.world_dir(), options)
    }
}

fn quarantine_corrupt_catalog(catalog_path: &Path) -> Result<PathBuf, PersistenceError> {
    let parent = catalog_path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = catalog_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(CATALOG_FILENAME);
    let mut attempt = 1u32;
    let backup = loop {
        let candidate = if attempt == 1 {
            parent.join(format!("{file_name}.fsck-corrupt"))
        } else {
            parent.join(format!("{file_name}.fsck-corrupt.{attempt}"))
        };
        if !candidate.exists() {
            break candidate;
        }
        attempt += 1;
        if attempt > 1000 {
            return Err(PersistenceError::BackupFailed(
                "could not allocate a quarantine path for corrupt catalog".to_owned(),
            ));
        }
    };
    fs::rename(catalog_path, &backup).map_err(|e| PersistenceError::io(catalog_path, e))?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let companion = PathBuf::from(format!("{}{suffix}", catalog_path.display()));
        if companion.exists() {
            let backup_companion = PathBuf::from(format!("{}{suffix}", backup.display()));
            fs::rename(&companion, &backup_companion)
                .map_err(|e| PersistenceError::io(&companion, e))?;
        }
    }
    Ok(backup)
}

fn apply_plan(
    catalog: &Catalog,
    current: &CatalogView,
    planned: &PlannedState,
    fresh_catalog: bool,
) -> Result<(), PersistenceError> {
    let conn = catalog.conn()?;
    let mut conn = conn;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    if let Some(world) = &planned.world {
        let existing = if fresh_catalog {
            None
        } else {
            current.worlds.first().filter(|row| row.id == world.id)
        };
        match existing {
            None => {
                tx.execute(
                    "INSERT OR REPLACE INTO worlds(id, created_at, config_version) VALUES (?1, ?2, ?3)",
                    params![
                        world.id.as_bytes().to_vec(),
                        world.created_at,
                        world.config_version
                    ],
                )?;
            }
            Some(row) => {
                if row.created_at != world.created_at || row.config_version != world.config_version
                {
                    tx.execute(
                        "UPDATE worlds SET created_at = ?1, config_version = ?2 WHERE id = ?3",
                        params![
                            world.created_at,
                            world.config_version,
                            world.id.as_bytes().to_vec()
                        ],
                    )?;
                }
            }
        }
    }

    for row in planned.objects.values() {
        let existing = if fresh_catalog {
            None
        } else {
            current.objects.get(&row.digest)
        };
        let needs = match existing {
            None => true,
            Some(existing) => {
                existing.kind != row.kind
                    || existing.schema_version != row.schema_version
                    || existing.raw_bytes != row.raw_bytes
                    || existing.stored_bytes != row.stored_bytes
            }
        };
        if needs {
            tx.execute(
                "INSERT INTO objects(hash, kind, schema_version, raw_bytes, stored_bytes)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(hash) DO UPDATE SET
                     kind = excluded.kind,
                     schema_version = excluded.schema_version,
                     raw_bytes = excluded.raw_bytes,
                     stored_bytes = excluded.stored_bytes",
                params![
                    row.digest.as_bytes().to_vec(),
                    row.kind.as_u16() as i64,
                    row.schema_version as i64,
                    i64::try_from(row.raw_bytes)
                        .map_err(|_| PersistenceError::ValueOutOfRange("raw_bytes"))?,
                    i64::try_from(row.stored_bytes)
                        .map_err(|_| PersistenceError::ValueOutOfRange("stored_bytes"))?,
                ],
            )?;
        }
    }

    // Insert/update branches without head/fork first (checkpoints not yet in).
    for branch in planned.branches.values() {
        let existing = if fresh_catalog {
            None
        } else {
            current.branches.get(&branch.id)
        };
        match existing {
            None => {
                tx.execute(
                    "INSERT INTO branches(id, world_id, name, head_checkpoint, fork_checkpoint, created_at)
                     VALUES (?1, ?2, ?3, NULL, NULL, ?4)",
                    params![
                        branch.id.as_bytes().to_vec(),
                        branch.world_id.as_bytes().to_vec(),
                        &branch.name,
                        branch.created_at
                    ],
                )?;
            }
            Some(row) => {
                if row.world_id != branch.world_id {
                    tx.execute(
                        "UPDATE branches SET world_id = ?1 WHERE id = ?2",
                        params![
                            branch.world_id.as_bytes().to_vec(),
                            branch.id.as_bytes().to_vec()
                        ],
                    )?;
                }
            }
        }
    }

    // Insert missing checkpoints in parent-before-child order.
    let existing_cp_ids: BTreeSet<CheckpointId> = if fresh_catalog {
        BTreeSet::new()
    } else {
        current.checkpoints.keys().copied().collect()
    };
    let mut inserted: BTreeSet<CheckpointId> = existing_cp_ids.clone();
    let mut pending: BTreeMap<CheckpointId, &CheckpointRowLite> = planned
        .checkpoints
        .iter()
        .filter(|(id, _)| !existing_cp_ids.contains(id))
        .map(|(id, row)| (*id, row))
        .collect();
    while !pending.is_empty() {
        let ready: Vec<CheckpointId> = pending
            .iter()
            .filter(|(_, row)| {
                row.parent_id
                    .is_none_or(|parent| inserted.contains(&parent))
            })
            .map(|(id, _)| *id)
            .collect();
        if ready.is_empty() {
            return Err(PersistenceError::InvalidCatalogData(
                "cannot rebuild checkpoints: cyclic or missing parent references".to_owned(),
            ));
        }
        for id in ready {
            let row = pending.remove(&id).expect("pending row exists");
            let tick =
                i64::try_from(row.tick).map_err(|_| PersistenceError::ValueOutOfRange("tick"))?;
            tx.execute(
                "INSERT INTO checkpoints(id, world_id, branch_id, parent_id, tick, created_at, state_hash, status, pinned)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'committed', ?8)",
                params![
                    row.id.as_bytes().to_vec(),
                    row.world_id.as_bytes().to_vec(),
                    row.branch_id.as_bytes().to_vec(),
                    row.parent_id.map(|p| p.as_bytes().to_vec()),
                    tick,
                    row.created_at,
                    row.state_hash.as_bytes().to_vec(),
                    i64::from(row.pinned),
                ],
            )?;
            inserted.insert(id);
        }
    }

    // Update existing checkpoints whose metadata differs from CAS truth.
    for row in planned.checkpoints.values() {
        if !existing_cp_ids.contains(&row.id) {
            continue;
        }
        let existing = current.checkpoints.get(&row.id).expect("existing row");
        if existing.world_id != row.world_id
            || existing.branch_id != row.branch_id
            || existing.parent_id != row.parent_id
            || existing.tick != row.tick
            || existing.state_hash != row.state_hash
        {
            let tick =
                i64::try_from(row.tick).map_err(|_| PersistenceError::ValueOutOfRange("tick"))?;
            tx.execute(
                "UPDATE checkpoints SET world_id = ?1, branch_id = ?2, parent_id = ?3, \
                 tick = ?4, state_hash = ?5 WHERE id = ?6",
                params![
                    row.world_id.as_bytes().to_vec(),
                    row.branch_id.as_bytes().to_vec(),
                    row.parent_id.map(|p| p.as_bytes().to_vec()),
                    tick,
                    row.state_hash.as_bytes().to_vec(),
                    row.id.as_bytes().to_vec(),
                ],
            )?;
        }
    }

    // Rebuild closure edges for each planned checkpoint.
    for (cp_id, desired) in &planned.closure {
        let existing: BTreeSet<Digest> = if fresh_catalog {
            BTreeSet::new()
        } else {
            current
                .checkpoint_objects
                .iter()
                .filter(|(cp, _)| cp == cp_id)
                .map(|(_, digest)| *digest)
                .collect()
        };
        for digest in existing.difference(desired) {
            tx.execute(
                "DELETE FROM checkpoint_objects WHERE checkpoint_id = ?1 AND object_hash = ?2",
                params![cp_id.as_bytes().to_vec(), digest.as_bytes().to_vec()],
            )?;
        }
        for digest in desired.difference(&existing) {
            tx.execute(
                "INSERT OR IGNORE INTO checkpoint_objects(checkpoint_id, object_hash) VALUES (?1, ?2)",
                params![
                    cp_id.as_bytes().to_vec(),
                    digest.as_bytes().to_vec()
                ],
            )?;
        }
    }

    // Finally apply branch head/fork final values (FK targets now exist).
    for branch in planned.branches.values() {
        let existing = if fresh_catalog {
            None
        } else {
            current.branches.get(&branch.id)
        };
        let needs = match existing {
            None => branch.head_checkpoint.is_some() || branch.fork_checkpoint.is_some(),
            Some(row) => {
                row.head_checkpoint != branch.head_checkpoint
                    || row.fork_checkpoint != branch.fork_checkpoint
            }
        };
        if needs {
            tx.execute(
                "UPDATE branches SET head_checkpoint = ?1, fork_checkpoint = ?2 WHERE id = ?3",
                params![
                    branch.head_checkpoint.map(|c| c.as_bytes().to_vec()),
                    branch.fork_checkpoint.map(|c| c.as_bytes().to_vec()),
                    branch.id.as_bytes().to_vec(),
                ],
            )?;
        }
    }

    tx.commit()?;
    Ok(())
}

fn collect_files(dir: &Path) -> Result<Vec<PathBuf>, PersistenceError> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let entries = match fs::read_dir(&current) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(PersistenceError::io(&current, err)),
        };
        for entry in entries {
            let entry = entry.map_err(|e| PersistenceError::io(&current, e))?;
            let path = entry.path();
            let file_type = entry
                .file_type()
                .map_err(|e| PersistenceError::io(&path, e))?;
            if file_type.is_dir() {
                stack.push(path);
            } else if file_type.is_file() {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}
