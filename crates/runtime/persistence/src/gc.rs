//! Mark/sweep garbage collection, leases, staging cleanup and crash recovery.
//!
//! GC mark roots are all committed checkpoints, pinned/tagged checkpoints,
//! branch heads and fork checkpoints, plus every transitive object reference
//! reachable from their manifests and catalog closure edges. Active leases are
//! treated conservatively as repository-wide read/write guards: while any
//! lease is active, every CAS object is treated as marked and no object files
//! are swept (stale staging files may still be cleaned by age).
//!
//! GC coordinates with writers through the in-process writer mutex and a
//! conservative exclusive lock file `<world>/locks/gc.lock` created with
//! `create_new` and removed on drop. A second GC/cleanup attempt while the
//! lock exists fails with [`PersistenceError::RepositoryLocked`]. If the
//! process crashes while holding the lock the file remains on disk and must be
//! removed manually after confirming no GC process is running; this MVP
//! limitation is documented in the crate README.
//!
//! Unmarked object files are swept only after `grace_period_secs` from their
//! filesystem modification time. `grace_period_secs <= 0` sweeps immediately.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use vitagene_protocol::{BranchId, CheckpointId, Digest, ManifestV1, ObjectKind};

use crate::catalog::{CheckpointRow, CheckpointStatus, Lease, LeaseId, unix_now};
use crate::error::PersistenceError;
use crate::repository::{CheckpointHealth, CorruptObject, WorldRepository};

/// Default GC grace period: 24 hours.
pub const DEFAULT_GC_GRACE_PERIOD_SECS: i64 = 24 * 60 * 60;
/// Default stale staging threshold: 24 hours.
pub const DEFAULT_STAGING_MAX_AGE_SECS: i64 = 24 * 60 * 60;
/// Lock file name used for conservative exclusive GC coordination.
pub const GC_LOCK_FILENAME: &str = "gc.lock";

/// Options for a GC pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GcOptions {
    /// Evaluation time (Unix seconds) used for lease expiry, grace and staging
    /// age calculations.
    pub now_unix: i64,
    /// Unmarked objects younger than this are kept. `<= 0` sweeps now.
    pub grace_period_secs: i64,
    /// Staging files older than this are removed. `<= 0` removes all staged
    /// files.
    pub staging_max_age_secs: i64,
    /// Whether the GC plan/apply includes stale staging cleanup.
    pub clean_staging: bool,
}

impl Default for GcOptions {
    fn default() -> Self {
        Self {
            now_unix: unix_now(),
            grace_period_secs: DEFAULT_GC_GRACE_PERIOD_SECS,
            staging_max_age_secs: DEFAULT_STAGING_MAX_AGE_SECS,
            clean_staging: true,
        }
    }
}

impl GcOptions {
    /// Default grace/staging options evaluated at an explicit Unix time.
    pub fn at(now_unix: i64) -> Self {
        Self {
            now_unix,
            ..Self::default()
        }
    }

    /// Immediate-sweep test/short-lived options at an explicit Unix time.
    pub fn immediate(now_unix: i64) -> Self {
        Self {
            now_unix,
            grace_period_secs: 0,
            staging_max_age_secs: 0,
            clean_staging: true,
        }
    }
}

/// One unreferenced object eligible for sweeping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GcObjectCandidate {
    pub digest: Digest,
    pub stored_bytes: u64,
    /// Age in seconds relative to `GcOptions::now_unix` (may be negative if
    /// timestamps are in the future).
    pub age_secs: i64,
}

/// One stale file under `staging/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagingFileCandidate {
    pub path: PathBuf,
    pub bytes: u64,
    pub age_secs: i64,
}

/// Mark/sweep GC plan. Produced without mutating the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GcPlan {
    pub now_unix: i64,
    pub grace_period_secs: i64,
    pub mark_roots: Vec<CheckpointId>,
    pub active_leases: Vec<LeaseId>,
    /// True when active leases conservatively mark every CAS object.
    pub lease_pins_all_objects: bool,
    pub marked_objects: Vec<Digest>,
    pub marked_bytes: u64,
    /// Unmarked objects still inside the grace period.
    pub grace_kept_objects: Vec<Digest>,
    pub grace_kept_bytes: u64,
    pub sweep_objects: Vec<GcObjectCandidate>,
    pub sweep_bytes: u64,
    pub stale_staging_files: Vec<StagingFileCandidate>,
    pub stale_staging_bytes: u64,
    pub missing_referenced_objects: Vec<Digest>,
    pub corrupt_referenced_objects: Vec<CorruptObject>,
}

impl GcPlan {
    pub fn sweep_object_count(&self) -> usize {
        self.sweep_objects.len()
    }

    pub fn marked_object_count(&self) -> usize {
        self.marked_objects.len()
    }

    pub fn total_sweep_bytes(&self) -> u64 {
        self.sweep_bytes.saturating_add(self.stale_staging_bytes)
    }
}

/// Result of applying (or dry-running) GC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GcReport {
    pub plan: GcPlan,
    pub dry_run: bool,
    pub swept_objects: Vec<Digest>,
    pub swept_bytes: u64,
    pub catalog_rows_removed: usize,
    pub cleaned_staging_files: Vec<PathBuf>,
    pub cleaned_staging_bytes: u64,
    pub errors: Vec<String>,
}

/// Result of staging cleanup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagingCleanupReport {
    pub now_unix: i64,
    pub max_age_secs: i64,
    pub dry_run: bool,
    pub stale_files: Vec<StagingFileCandidate>,
    pub removed_files: Vec<PathBuf>,
    pub removed_bytes: u64,
    pub errors: Vec<String>,
}

/// Options for crash recovery / consistency scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryOptions {
    pub now_unix: i64,
    pub staging_max_age_secs: i64,
    pub dry_run: bool,
}

impl Default for RecoveryOptions {
    fn default() -> Self {
        Self {
            now_unix: unix_now(),
            staging_max_age_secs: DEFAULT_STAGING_MAX_AGE_SECS,
            dry_run: false,
        }
    }
}

impl RecoveryOptions {
    pub fn at(now_unix: i64) -> Self {
        Self {
            now_unix,
            ..Self::default()
        }
    }

    pub fn dry_run_at(now_unix: i64) -> Self {
        Self {
            now_unix,
            staging_max_age_secs: 0,
            dry_run: true,
        }
    }
}

/// Per-branch recovery assessment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchRecovery {
    pub branch_id: BranchId,
    pub name: String,
    pub current_head: Option<CheckpointId>,
    pub head_healthy: bool,
    /// Latest healthy committed checkpoint on this branch when the current
    /// head is missing/unhealthy/empty. Never applied automatically.
    pub proposed_head: Option<CheckpointId>,
    pub issues: Vec<String>,
}

/// Crash recovery report. Missing/corrupt objects and unhealthy heads are
/// reported explicitly; no branch head is changed and no alternative snapshot
/// is loaded silently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryReport {
    pub catalog_issues: Vec<String>,
    pub missing_objects: Vec<Digest>,
    pub corrupt_objects: Vec<CorruptObject>,
    pub branches: Vec<BranchRecovery>,
    pub proposed_last_good_checkpoint: Option<CheckpointId>,
    pub staging_cleanup: StagingCleanupReport,
    pub issues: Vec<String>,
}

impl RecoveryReport {
    pub fn is_ok(&self) -> bool {
        self.catalog_issues.is_empty()
            && self.missing_objects.is_empty()
            && self.corrupt_objects.is_empty()
            && self.branches.iter().all(|branch| branch.head_healthy)
            && self.issues.is_empty()
    }
}

struct GcLockGuard {
    path: PathBuf,
}

impl GcLockGuard {
    fn acquire(repo: &WorldRepository) -> Result<Self, PersistenceError> {
        let lock_dir = repo.world_dir.join("locks");
        fs::create_dir_all(&lock_dir).map_err(|e| PersistenceError::io(&lock_dir, e))?;
        let path = lock_dir.join(GC_LOCK_FILENAME);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                let _ = writeln!(file, "pid={} now_unix={}", std::process::id(), unix_now());
                let _ = file.sync_all();
                Ok(Self { path })
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(PersistenceError::RepositoryLocked(format!(
                    "GC lock already held at {}",
                    path.display()
                )))
            }
            Err(err) => Err(PersistenceError::io(path, err)),
        }
    }
}

impl Drop for GcLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Debug, Clone)]
struct CasFileInfo {
    digest: Digest,
    bytes: u64,
    modified_unix: i64,
}

impl WorldRepository {
    // ---- Lease wrappers (catalog-backed) ----

    pub fn acquire_lease(&self, owner: &str, ttl_secs: i64) -> Result<Lease, PersistenceError> {
        let _writer = self.writer_guard()?;
        self.catalog.acquire_lease(owner, ttl_secs)
    }

    pub fn acquire_lease_until(
        &self,
        owner: &str,
        expires_at: i64,
    ) -> Result<Lease, PersistenceError> {
        let _writer = self.writer_guard()?;
        self.catalog.acquire_lease_until(owner, expires_at)
    }

    pub fn renew_lease(&self, id: &LeaseId, ttl_secs: i64) -> Result<Lease, PersistenceError> {
        let _writer = self.writer_guard()?;
        self.catalog.renew_lease(id, ttl_secs)
    }

    pub fn renew_lease_until(
        &self,
        id: &LeaseId,
        expires_at: i64,
    ) -> Result<Lease, PersistenceError> {
        let _writer = self.writer_guard()?;
        self.catalog.renew_lease_until(id, expires_at)
    }

    pub fn release_lease(&self, id: &LeaseId) -> Result<bool, PersistenceError> {
        let _writer = self.writer_guard()?;
        self.catalog.release_lease(id)
    }

    pub fn list_leases(&self) -> Result<Vec<Lease>, PersistenceError> {
        self.catalog.list_leases()
    }

    pub fn active_leases(&self, now_unix: i64) -> Result<Vec<Lease>, PersistenceError> {
        self.catalog.active_leases(now_unix)
    }

    pub fn expire_leases(&self, now_unix: i64) -> Result<Vec<LeaseId>, PersistenceError> {
        let _writer = self.writer_guard()?;
        self.catalog.expire_leases(now_unix)
    }

    // ---- GC ----

    /// Produce a read-only GC mark/sweep plan. No files or catalog rows are
    /// mutated. Coordinates via the exclusive GC lock file and writer mutex.
    pub fn gc_plan(&self, options: &GcOptions) -> Result<GcPlan, PersistenceError> {
        let _writer = self.writer_guard()?;
        let _lock = GcLockGuard::acquire(self)?;
        build_gc_plan(self, options)
    }

    /// Apply GC, deleting only unmarked objects beyond the grace period and
    /// stale staging files. Returns the plan and what was actually removed.
    pub fn gc_apply(&self, options: &GcOptions) -> Result<GcReport, PersistenceError> {
        let _writer = self.writer_guard()?;
        let _lock = GcLockGuard::acquire(self)?;
        let plan = build_gc_plan(self, options)?;
        apply_gc_plan(self, plan)
    }

    /// Dry-run GC: returns a report marked `dry_run = true` with no mutations.
    pub fn gc_dry_run(&self, options: &GcOptions) -> Result<GcReport, PersistenceError> {
        let plan = self.gc_plan(options)?;
        Ok(GcReport {
            plan,
            dry_run: true,
            swept_objects: Vec::new(),
            swept_bytes: 0,
            catalog_rows_removed: 0,
            cleaned_staging_files: Vec::new(),
            cleaned_staging_bytes: 0,
            errors: Vec::new(),
        })
    }

    /// Convenience GC entry point: dry-run plan or apply.
    pub fn gc(&self, options: &GcOptions, dry_run: bool) -> Result<GcReport, PersistenceError> {
        if dry_run {
            self.gc_dry_run(options)
        } else {
            self.gc_apply(options)
        }
    }

    // ---- Staging cleanup ----

    /// Remove stale files under `staging/` older than `max_age_secs` at
    /// `now_unix`. `dry_run` reports candidates without deleting.
    pub fn cleanup_staging(
        &self,
        max_age_secs: i64,
        now_unix: i64,
        dry_run: bool,
    ) -> Result<StagingCleanupReport, PersistenceError> {
        let _writer = self.writer_guard()?;
        let _lock = GcLockGuard::acquire(self)?;
        cleanup_staging_locked(self, max_age_secs, now_unix, dry_run)
    }

    // ---- Crash recovery ----

    /// Run crash recovery with default options (current time, 24h stale
    /// staging): checks catalog heads/health, cleans stale staging, reports
    /// missing/corrupt objects and proposes a last verified checkpoint.
    pub fn recover(&self) -> Result<RecoveryReport, PersistenceError> {
        self.recover_with(&RecoveryOptions::default())
    }

    /// Run crash recovery with explicit options. Branch heads are never
    /// modified; `dry_run` skips staging deletion.
    pub fn recover_with(
        &self,
        options: &RecoveryOptions,
    ) -> Result<RecoveryReport, PersistenceError> {
        let _writer = self.writer_guard()?;
        let _lock = GcLockGuard::acquire(self)?;
        let verify = self.verify(true)?;
        let staging_cleanup = cleanup_staging_locked(
            self,
            options.staging_max_age_secs,
            options.now_unix,
            options.dry_run,
        )?;
        let rows = self.catalog.checkpoint_rows()?;
        let rows_by_id: BTreeMap<CheckpointId, CheckpointRow> =
            rows.iter().cloned().map(|row| (row.id, row)).collect();
        let mut health_cache: BTreeMap<CheckpointId, CheckpointHealth> = BTreeMap::new();
        let mut branches = Vec::new();
        let mut issues = Vec::new();

        for branch in self.catalog.branch_rows()? {
            let mut branch_issues = Vec::new();
            let mut head_healthy = true;
            if let Some(head) = branch.head_checkpoint {
                if !rows_by_id.contains_key(&head) {
                    head_healthy = false;
                    branch_issues.push(format!(
                        "branch head {head} is missing from checkpoints table"
                    ));
                } else {
                    let health = cached_health(self, &mut health_cache, head)?;
                    head_healthy = health.healthy;
                    if !health.healthy {
                        branch_issues.push(format!(
                            "branch head {head} is unhealthy: {} issue(s), {} missing, {} corrupt",
                            health.issues.len(),
                            health.missing_objects.len(),
                            health.corrupt_objects.len()
                        ));
                        for issue in &health.issues {
                            branch_issues.push(issue.clone());
                        }
                    }
                }
            }

            let mut proposed_head = None;
            if !head_healthy || branch.head_checkpoint.is_none() {
                let mut candidates: Vec<&CheckpointRow> = rows
                    .iter()
                    .filter(|row| {
                        row.branch_id == branch.id && row.status == CheckpointStatus::Committed
                    })
                    .collect();
                candidates.sort_by_key(|row| (row.tick, row.created_at, row.id));
                for candidate in candidates.into_iter().rev() {
                    if Some(candidate.id) == branch.head_checkpoint && head_healthy {
                        continue;
                    }
                    let health = cached_health(self, &mut health_cache, candidate.id)?;
                    if health.healthy {
                        proposed_head = Some(candidate.id);
                        break;
                    }
                }
                if proposed_head.is_none() && !head_healthy {
                    issues.push(format!(
                        "branch {} ({:?}) has no healthy committed checkpoint to propose",
                        branch.id, branch.name
                    ));
                }
            }

            branches.push(BranchRecovery {
                branch_id: branch.id,
                name: branch.name,
                current_head: branch.head_checkpoint,
                head_healthy,
                proposed_head,
                issues: branch_issues,
            });
        }

        let mut last_good: Option<CheckpointId> = None;
        let mut committed: Vec<&CheckpointRow> = rows
            .iter()
            .filter(|row| row.status == CheckpointStatus::Committed)
            .collect();
        committed.sort_by_key(|row| (row.tick, row.created_at, row.id));
        for row in committed.into_iter().rev() {
            let health = cached_health(self, &mut health_cache, row.id)?;
            if health.healthy {
                last_good = Some(row.id);
                break;
            }
        }

        Ok(RecoveryReport {
            catalog_issues: verify.catalog_issues,
            missing_objects: verify.missing_objects,
            corrupt_objects: verify.corrupt_objects,
            branches,
            proposed_last_good_checkpoint: last_good,
            staging_cleanup,
            issues,
        })
    }
}

fn cached_health(
    repo: &WorldRepository,
    cache: &mut BTreeMap<CheckpointId, CheckpointHealth>,
    id: CheckpointId,
) -> Result<CheckpointHealth, PersistenceError> {
    if let Some(health) = cache.get(&id) {
        return Ok(health.clone());
    }
    let health = repo.verify_checkpoint(id)?;
    cache.insert(id, health.clone());
    Ok(health)
}

fn build_gc_plan(repo: &WorldRepository, options: &GcOptions) -> Result<GcPlan, PersistenceError> {
    let rows = repo.catalog.checkpoint_rows()?;
    let branches = repo.catalog.branch_rows()?;
    let tags = repo.catalog.all_tags()?;
    let checkpoint_objects = repo.catalog.checkpoint_objects()?;

    let mut mark_roots: BTreeSet<CheckpointId> = BTreeSet::new();
    for row in &rows {
        let tagged = tags
            .get(&row.id)
            .map(|list| !list.is_empty())
            .unwrap_or(false);
        if row.status == CheckpointStatus::Committed || row.pinned || tagged {
            mark_roots.insert(row.id);
        }
    }
    for (id, list) in &tags {
        if !list.is_empty() {
            mark_roots.insert(*id);
        }
    }
    for branch in &branches {
        if let Some(head) = branch.head_checkpoint {
            mark_roots.insert(head);
        }
        if let Some(fork) = branch.fork_checkpoint {
            mark_roots.insert(fork);
        }
    }

    let mut closure_by_checkpoint: BTreeMap<CheckpointId, Vec<Digest>> = BTreeMap::new();
    for (cp_id, digest) in &checkpoint_objects {
        closure_by_checkpoint
            .entry(*cp_id)
            .or_default()
            .push(*digest);
    }

    let cas_files = scan_cas_objects(repo)?;
    let cas_by_digest: BTreeMap<Digest, CasFileInfo> = cas_files
        .into_iter()
        .map(|info| (info.digest, info))
        .collect();

    let mut marked: BTreeSet<Digest> = BTreeSet::new();
    let mut queue: VecDeque<Digest> = VecDeque::new();
    for root in &mark_roots {
        let manifest_digest = root.to_digest();
        if marked.insert(manifest_digest) {
            queue.push_back(manifest_digest);
        }
        if let Some(extra) = closure_by_checkpoint.get(root) {
            for digest in extra {
                if marked.insert(*digest) {
                    queue.push_back(*digest);
                }
            }
        }
    }

    let mut missing: BTreeSet<Digest> = BTreeSet::new();
    let mut corrupt: BTreeMap<Digest, String> = BTreeMap::new();
    while let Some(digest) = queue.pop_front() {
        if !cas_by_digest.contains_key(&digest) {
            missing.insert(digest);
            continue;
        }
        let header = match repo.cas.inspect_header(&digest) {
            Ok(header) => header,
            Err(PersistenceError::ObjectNotFound { .. }) => {
                missing.insert(digest);
                continue;
            }
            Err(err) => {
                corrupt.insert(digest, err.to_string());
                continue;
            }
        };
        if header.kind == ObjectKind::Manifest {
            match repo.cas.get_object(&digest) {
                Ok(object) => match ManifestV1::decode_payload(&object.payload) {
                    Ok(manifest) => {
                        for desc in &manifest.sections {
                            if marked.insert(desc.object_digest) {
                                queue.push_back(desc.object_digest);
                            }
                        }
                    }
                    Err(err) => {
                        corrupt.insert(digest, format!("manifest decode failed: {err}"));
                    }
                },
                Err(PersistenceError::ObjectNotFound { .. }) => {
                    missing.insert(digest);
                }
                Err(err) => {
                    corrupt.insert(digest, err.to_string());
                }
            }
        }
    }

    let active_leases = repo.catalog.active_leases(options.now_unix)?;
    let lease_pins_all_objects = !active_leases.is_empty();
    if lease_pins_all_objects {
        for digest in cas_by_digest.keys() {
            marked.insert(*digest);
        }
    }

    let mut marked_objects = Vec::new();
    let mut marked_bytes = 0u64;
    let mut grace_kept_objects = Vec::new();
    let mut grace_kept_bytes = 0u64;
    let mut sweep_objects = Vec::new();
    let mut sweep_bytes = 0u64;
    for info in cas_by_digest.values() {
        if marked.contains(&info.digest) {
            marked_objects.push(info.digest);
            marked_bytes = marked_bytes
                .checked_add(info.bytes)
                .ok_or(PersistenceError::ValueOutOfRange("GC marked bytes"))?;
            continue;
        }
        let age_secs = options.now_unix.saturating_sub(info.modified_unix);
        let beyond_grace = options.grace_period_secs <= 0 || age_secs >= options.grace_period_secs;
        if beyond_grace {
            sweep_objects.push(GcObjectCandidate {
                digest: info.digest,
                stored_bytes: info.bytes,
                age_secs,
            });
            sweep_bytes = sweep_bytes
                .checked_add(info.bytes)
                .ok_or(PersistenceError::ValueOutOfRange("GC sweep bytes"))?;
        } else {
            grace_kept_objects.push(info.digest);
            grace_kept_bytes = grace_kept_bytes
                .checked_add(info.bytes)
                .ok_or(PersistenceError::ValueOutOfRange("GC grace-kept bytes"))?;
        }
    }

    let stale_staging_files = if options.clean_staging {
        scan_staging_files(repo, options.now_unix, options.staging_max_age_secs)?
    } else {
        Vec::new()
    };
    let mut stale_staging_bytes = 0u64;
    for file in &stale_staging_files {
        stale_staging_bytes = stale_staging_bytes
            .checked_add(file.bytes)
            .ok_or(PersistenceError::ValueOutOfRange("GC staging bytes"))?;
    }

    Ok(GcPlan {
        now_unix: options.now_unix,
        grace_period_secs: options.grace_period_secs,
        mark_roots: mark_roots.into_iter().collect(),
        active_leases: active_leases.into_iter().map(|lease| lease.id).collect(),
        lease_pins_all_objects,
        marked_objects,
        marked_bytes,
        grace_kept_objects,
        grace_kept_bytes,
        sweep_objects,
        sweep_bytes,
        stale_staging_files,
        stale_staging_bytes,
        missing_referenced_objects: missing.into_iter().collect(),
        corrupt_referenced_objects: corrupt
            .into_iter()
            .map(|(digest, reason)| CorruptObject { digest, reason })
            .collect(),
    })
}

fn apply_gc_plan(repo: &WorldRepository, plan: GcPlan) -> Result<GcReport, PersistenceError> {
    let mut report = GcReport {
        plan: plan.clone(),
        dry_run: false,
        swept_objects: Vec::new(),
        swept_bytes: 0,
        catalog_rows_removed: 0,
        cleaned_staging_files: Vec::new(),
        cleaned_staging_bytes: 0,
        errors: Vec::new(),
    };
    let catalog_rows: BTreeSet<Digest> = repo
        .catalog
        .object_rows()?
        .into_iter()
        .map(|row| row.digest)
        .collect();
    let catalog_candidates: Vec<Digest> = plan
        .sweep_objects
        .iter()
        .map(|candidate| candidate.digest)
        .filter(|digest| catalog_rows.contains(digest))
        .collect();
    let removed_rows: BTreeSet<Digest> = repo
        .catalog
        .remove_unreferenced_object_rows(&catalog_candidates)?
        .into_iter()
        .collect();
    report.catalog_rows_removed = removed_rows.len();

    for candidate in &plan.sweep_objects {
        if catalog_rows.contains(&candidate.digest) && !removed_rows.contains(&candidate.digest) {
            report.errors.push(format!(
                "object {} is still referenced by a protected checkpoint; skipped sweep",
                candidate.digest
            ));
            continue;
        }
        let path = repo.cas.object_path(&candidate.digest);
        match fs::remove_file(&path) {
            Ok(()) => {
                report.swept_objects.push(candidate.digest);
                report.swept_bytes = report
                    .swept_bytes
                    .checked_add(candidate.stored_bytes)
                    .ok_or(PersistenceError::ValueOutOfRange("GC swept bytes"))?;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                report.swept_objects.push(candidate.digest);
            }
            Err(err) => {
                report.errors.push(format!(
                    "failed to remove object {} at {}: {err}",
                    candidate.digest,
                    path.display()
                ));
            }
        }
    }

    for candidate in &plan.stale_staging_files {
        match fs::remove_file(&candidate.path) {
            Ok(()) => {
                report.cleaned_staging_files.push(candidate.path.clone());
                report.cleaned_staging_bytes = report
                    .cleaned_staging_bytes
                    .checked_add(candidate.bytes)
                    .ok_or(PersistenceError::ValueOutOfRange("staging swept bytes"))?;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                report.errors.push(format!(
                    "failed to remove staging file {}: {err}",
                    candidate.path.display()
                ));
            }
        }
    }

    Ok(report)
}

fn scan_cas_objects(repo: &WorldRepository) -> Result<Vec<CasFileInfo>, PersistenceError> {
    let objects_dir = repo.cas.objects_dir();
    let mut out = Vec::new();
    for path in collect_files(&objects_dir)? {
        if path.extension().and_then(|ext| ext.to_str()) != Some("vgo") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Ok(digest) = Digest::from_hex(stem) else {
            continue;
        };
        let metadata = fs::metadata(&path).map_err(|e| PersistenceError::io(&path, e))?;
        let modified_unix = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| i64::try_from(duration.as_secs()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        out.push(CasFileInfo {
            digest,
            bytes: metadata.len(),
            modified_unix,
        });
    }
    out.sort_by_key(|info| info.digest);
    Ok(out)
}

fn scan_staging_files(
    repo: &WorldRepository,
    now_unix: i64,
    max_age_secs: i64,
) -> Result<Vec<StagingFileCandidate>, PersistenceError> {
    let staging_dir = repo.cas.staging_dir();
    let mut out = Vec::new();
    for path in collect_files(&staging_dir)? {
        let metadata = fs::metadata(&path).map_err(|e| PersistenceError::io(&path, e))?;
        let modified_unix = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| i64::try_from(duration.as_secs()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        let age_secs = now_unix.saturating_sub(modified_unix);
        if max_age_secs <= 0 || age_secs >= max_age_secs {
            out.push(StagingFileCandidate {
                path,
                bytes: metadata.len(),
                age_secs,
            });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn cleanup_staging_locked(
    repo: &WorldRepository,
    max_age_secs: i64,
    now_unix: i64,
    dry_run: bool,
) -> Result<StagingCleanupReport, PersistenceError> {
    let stale_files = scan_staging_files(repo, now_unix, max_age_secs)?;
    let mut removed_files = Vec::new();
    let mut removed_bytes = 0u64;
    let mut errors = Vec::new();
    if !dry_run {
        for candidate in &stale_files {
            match fs::remove_file(&candidate.path) {
                Ok(()) => {
                    removed_files.push(candidate.path.clone());
                    removed_bytes = removed_bytes
                        .checked_add(candidate.bytes)
                        .ok_or(PersistenceError::ValueOutOfRange("staging removed bytes"))?;
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => errors.push(format!(
                    "failed to remove staging file {}: {err}",
                    candidate.path.display()
                )),
            }
        }
    }
    Ok(StagingCleanupReport {
        now_unix,
        max_age_secs,
        dry_run,
        stale_files,
        removed_files,
        removed_bytes,
        errors,
    })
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
