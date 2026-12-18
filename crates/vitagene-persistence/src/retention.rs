//! Retention policy, quota accounting and storage-usage reporting.
//!
//! Retention operates on checkpoint catalog metadata (wall-clock `created_at`,
//! pin flags, tags, branch heads/forks) and manifest reasons. Policy rules are
//! combined as a union: a checkpoint survives if any rule selects it or if it
//! is protected (pinned, branch head, fork root, optionally tagged). Protected
//! checkpoints are never silently deleted; protected data that would otherwise
//! be pruned is reported as `protected_excess` and quota pressure is surfaced
//! through [`StorageUsage::pressure`] / [`PersistenceError::QuotaExceeded`].

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use vitagene_protocol::{BranchId, CheckpointId, CheckpointReason, Digest};

use crate::catalog::CheckpointStatus;
use crate::error::PersistenceError;
use crate::repository::WorldRepository;

/// Default soft repository quota: 10 GiB.
pub const DEFAULT_SOFT_QUOTA_BYTES: u64 = 10 * 1024 * 1024 * 1024;
/// Default hard repository quota: 12 GiB.
pub const DEFAULT_HARD_QUOTA_BYTES: u64 = 12 * 1024 * 1024 * 1024;

/// Conservative catalog growth reservation per commit (bytes).
pub const CATALOG_COMMIT_RESERVATION_BASE_BYTES: u64 = 4096;
/// Conservative catalog growth reservation per object row (bytes).
pub const CATALOG_COMMIT_RESERVATION_PER_OBJECT_BYTES: u64 = 256;

/// Default latest-autosaves retained per branch.
pub const DEFAULT_LATEST_AUTOSAVES_PER_BRANCH: usize = 10;
/// Default hourly thinning window: 24 hours.
pub const DEFAULT_HOURLY_WINDOW_SECS: i64 = 24 * 60 * 60;
/// Default hourly bucket width: 1 hour.
pub const DEFAULT_HOURLY_BUCKET_SECS: i64 = 60 * 60;
/// Default daily thinning window: 7 days.
pub const DEFAULT_DAILY_WINDOW_SECS: i64 = 7 * 24 * 60 * 60;
/// Default daily bucket width: 1 day.
pub const DEFAULT_DAILY_BUCKET_SECS: i64 = 24 * 60 * 60;
/// Default weekly thinning window: 4 weeks.
pub const DEFAULT_WEEKLY_WINDOW_SECS: i64 = 4 * 7 * 24 * 60 * 60;
/// Default weekly bucket width: 1 week.
pub const DEFAULT_WEEKLY_BUCKET_SECS: i64 = 7 * 24 * 60 * 60;
/// Default cap of unpinned milestone checkpoints per branch.
pub const DEFAULT_MAX_UNPINNED_MILESTONES_PER_BRANCH: usize = 20;

/// Configurable repository quota limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepoLimits {
    /// Soft quota (advisory pressure threshold).
    pub soft_quota_bytes: u64,
    /// Hard quota (commits/imports exceeding it are rejected).
    pub hard_quota_bytes: u64,
}

impl Default for RepoLimits {
    fn default() -> Self {
        Self {
            soft_quota_bytes: DEFAULT_SOFT_QUOTA_BYTES,
            hard_quota_bytes: DEFAULT_HARD_QUOTA_BYTES,
        }
    }
}

/// Storage pressure classification relative to configured quotas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum QuotaPressure {
    Ok,
    SoftExceeded,
    HardExceeded,
}

/// Repository storage accounting snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct StorageUsage {
    /// Sum of raw payload bytes referenced by every committed checkpoint
    /// (shared objects counted once per checkpoint).
    pub logical_bytes: u64,
    /// Raw payload bytes of unique objects referenced by committed checkpoints.
    pub unique_raw_bytes: u64,
    /// Logical bytes deduplicated across checkpoints (`logical - unique_raw`).
    pub shared_bytes: u64,
    /// Bytes of unique `.vgo` files physically present under `objects/`.
    pub physical_object_bytes: u64,
    /// Bytes of catalog files (`catalog.sqlite*`).
    pub catalog_bytes: u64,
    /// Bytes of files under `staging/`.
    pub staging_bytes: u64,
    /// Catalog + staging overhead.
    pub overhead_bytes: u64,
    /// Physical object bytes plus overhead.
    pub physical_bytes: u64,
    /// Number of `.vgo` object files on disk.
    pub object_count: u64,
    /// Number of committed checkpoints.
    pub checkpoint_count: u64,
    /// Number of pruned (soft-deleted) checkpoints.
    pub pruned_checkpoint_count: u64,
    /// `logical_bytes / unique_raw_bytes` (1.0 when both are zero).
    pub dedup_ratio: f64,
    /// `logical_bytes / physical_bytes` (0.0 when physical bytes are zero).
    pub storage_ratio: f64,
    /// Configured soft quota at measurement time.
    pub soft_quota_bytes: u64,
    /// Configured hard quota at measurement time.
    pub hard_quota_bytes: u64,
    /// Pressure classification.
    pub pressure: QuotaPressure,
}

/// Retention rule that kept a checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RetentionRule {
    LatestAutosaves,
    HourlyWindow,
    DailyWindow,
    WeeklyWindow,
    MilestoneQuota,
}

/// Protection that overrides retention pruning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProtectionReason {
    Pinned,
    BranchHead,
    ForkRoot,
    Tagged,
}

/// Configurable retention policy with spec §7 defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionPolicy {
    /// Keep the latest N autosave-reason checkpoints per branch.
    pub latest_autosaves_per_branch: usize,
    /// Hourly thinning window in seconds (default 24h).
    pub hourly_window_secs: i64,
    /// Hourly bucket width in seconds (default 1h).
    pub hourly_bucket_secs: i64,
    /// Daily thinning window in seconds (default 7d).
    pub daily_window_secs: i64,
    /// Daily bucket width in seconds (default 1d).
    pub daily_bucket_secs: i64,
    /// Weekly thinning window in seconds (default 4w).
    pub weekly_window_secs: i64,
    /// Weekly bucket width in seconds (default 1w).
    pub weekly_bucket_secs: i64,
    /// Keep up to N unpinned milestone checkpoints per branch (newest first).
    pub max_unpinned_milestones_per_branch: usize,
    /// Protect checkpoints that carry any tag (default true).
    pub protect_tagged: bool,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            latest_autosaves_per_branch: DEFAULT_LATEST_AUTOSAVES_PER_BRANCH,
            hourly_window_secs: DEFAULT_HOURLY_WINDOW_SECS,
            hourly_bucket_secs: DEFAULT_HOURLY_BUCKET_SECS,
            daily_window_secs: DEFAULT_DAILY_WINDOW_SECS,
            daily_bucket_secs: DEFAULT_DAILY_BUCKET_SECS,
            weekly_window_secs: DEFAULT_WEEKLY_WINDOW_SECS,
            weekly_bucket_secs: DEFAULT_WEEKLY_BUCKET_SECS,
            max_unpinned_milestones_per_branch: DEFAULT_MAX_UNPINNED_MILESTONES_PER_BRANCH,
            protect_tagged: true,
        }
    }
}

impl RetentionPolicy {
    fn validate(&self) -> Result<(), PersistenceError> {
        if self.hourly_bucket_secs <= 0
            || self.daily_bucket_secs <= 0
            || self.weekly_bucket_secs <= 0
        {
            return Err(PersistenceError::InvalidRequest(
                "retention bucket widths must be positive".to_owned(),
            ));
        }
        if self.hourly_window_secs < 0 || self.daily_window_secs < 0 || self.weekly_window_secs < 0
        {
            return Err(PersistenceError::InvalidRequest(
                "retention windows must be non-negative".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Per-checkpoint retention decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionDecision {
    pub checkpoint_id: CheckpointId,
    pub branch_id: BranchId,
    pub tick: u64,
    pub created_at: i64,
    pub pinned: bool,
    pub reasons: Vec<CheckpointReason>,
    pub keep: bool,
    pub keep_rules: Vec<RetentionRule>,
    pub protections: Vec<ProtectionReason>,
}

impl RetentionDecision {
    pub fn is_protected(&self) -> bool {
        !self.protections.is_empty()
    }
}

/// One protected checkpoint that no retention rule would keep on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtectedExcessEntry {
    pub checkpoint_id: CheckpointId,
    pub branch_id: BranchId,
    pub created_at: i64,
    pub protections: Vec<ProtectionReason>,
    pub logical_bytes: u64,
}

/// Protected checkpoints beyond what retention rules alone would keep.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProtectedExcess {
    pub checkpoints: Vec<CheckpointId>,
    pub logical_bytes: u64,
    pub entries: Vec<ProtectedExcessEntry>,
}

/// Dry-run retention plan.
#[derive(Debug, Clone, PartialEq)]
pub struct RetentionPlan {
    pub now_unix: i64,
    pub policy: RetentionPolicy,
    pub decisions: Vec<RetentionDecision>,
    pub prune_candidates: Vec<CheckpointId>,
    pub protected_excess: ProtectedExcess,
    pub usage: StorageUsage,
}

/// Result of applying (or dry-running) retention.
#[derive(Debug, Clone, PartialEq)]
pub struct RetentionReport {
    pub plan: RetentionPlan,
    pub dry_run: bool,
    pub pruned: Vec<CheckpointId>,
    /// Usage after pruning (present when `dry_run == false`).
    pub usage_after: Option<StorageUsage>,
}

impl WorldRepository {
    /// Compute storage usage against the repository's configured quotas.
    pub fn storage_usage(&self) -> Result<StorageUsage, PersistenceError> {
        let limits = self.repo_limits()?;
        self.storage_usage_with_limits(&limits)
    }

    /// Compute storage usage against explicit quota limits.
    pub fn storage_usage_with_limits(
        &self,
        limits: &RepoLimits,
    ) -> Result<StorageUsage, PersistenceError> {
        let checkpoint_rows = self.catalog.checkpoint_rows()?;
        let object_rows = self.catalog.object_rows()?;
        let checkpoint_objects = self.catalog.checkpoint_objects()?;
        let raw_by_digest: BTreeMap<Digest, u64> = object_rows
            .iter()
            .map(|row| (row.digest, row.raw_bytes))
            .collect();

        let committed_ids: BTreeSet<CheckpointId> = checkpoint_rows
            .iter()
            .filter(|row| row.status == CheckpointStatus::Committed)
            .map(|row| row.id)
            .collect();
        let pruned_count = checkpoint_rows
            .iter()
            .filter(|row| row.status == CheckpointStatus::Pruned)
            .count() as u64;

        let mut closure_edges: BTreeMap<CheckpointId, BTreeSet<Digest>> = BTreeMap::new();
        for (cp_id, digest) in &checkpoint_objects {
            if committed_ids.contains(cp_id) {
                closure_edges.entry(*cp_id).or_default().insert(*digest);
            }
        }
        let mut logical_bytes = 0u64;
        let mut live_unique: BTreeSet<Digest> = BTreeSet::new();
        for cp_id in &committed_ids {
            let mut closure = closure_edges.remove(cp_id).unwrap_or_default();
            closure.insert(cp_id.to_digest());
            let mut cp_bytes = 0u64;
            for digest in &closure {
                cp_bytes = cp_bytes
                    .checked_add(raw_by_digest.get(digest).copied().unwrap_or(0))
                    .ok_or(PersistenceError::ValueOutOfRange("logical byte sum"))?;
                live_unique.insert(*digest);
            }
            logical_bytes = logical_bytes
                .checked_add(cp_bytes)
                .ok_or(PersistenceError::ValueOutOfRange("logical byte sum"))?;
        }
        let mut unique_raw_bytes = 0u64;
        for digest in &live_unique {
            unique_raw_bytes = unique_raw_bytes
                .checked_add(raw_by_digest.get(digest).copied().unwrap_or(0))
                .ok_or(PersistenceError::ValueOutOfRange("unique raw byte sum"))?;
        }
        let shared_bytes = logical_bytes.saturating_sub(unique_raw_bytes);

        let object_files = collect_files(&self.cas.objects_dir())?;
        let mut physical_object_bytes = 0u64;
        let mut object_count = 0u64;
        for path in &object_files {
            if path.extension().and_then(|e| e.to_str()) != Some("vgo") {
                continue;
            }
            object_count += 1;
            let len = fs::metadata(path)
                .map_err(|e| PersistenceError::io(path, e))?
                .len();
            physical_object_bytes = physical_object_bytes
                .checked_add(len)
                .ok_or(PersistenceError::ValueOutOfRange("physical object bytes"))?;
        }
        let catalog_bytes = catalog_overhead_bytes(&self.world_dir)?;
        let staging_bytes = dir_bytes(&self.cas.staging_dir())?;
        let overhead_bytes = catalog_bytes
            .checked_add(staging_bytes)
            .ok_or(PersistenceError::ValueOutOfRange("overhead bytes"))?;
        let physical_bytes = physical_object_bytes
            .checked_add(overhead_bytes)
            .ok_or(PersistenceError::ValueOutOfRange("physical bytes"))?;

        let dedup_ratio = if logical_bytes == 0 && unique_raw_bytes == 0 {
            1.0
        } else if unique_raw_bytes == 0 {
            0.0
        } else {
            logical_bytes as f64 / unique_raw_bytes as f64
        };
        let storage_ratio = if physical_bytes == 0 {
            0.0
        } else {
            logical_bytes as f64 / physical_bytes as f64
        };
        let pressure = if physical_bytes > limits.hard_quota_bytes {
            QuotaPressure::HardExceeded
        } else if physical_bytes > limits.soft_quota_bytes {
            QuotaPressure::SoftExceeded
        } else {
            QuotaPressure::Ok
        };

        Ok(StorageUsage {
            logical_bytes,
            unique_raw_bytes,
            shared_bytes,
            physical_object_bytes,
            catalog_bytes,
            staging_bytes,
            overhead_bytes,
            physical_bytes,
            object_count,
            checkpoint_count: committed_ids.len() as u64,
            pruned_checkpoint_count: pruned_count,
            dedup_ratio,
            storage_ratio,
            soft_quota_bytes: limits.soft_quota_bytes,
            hard_quota_bytes: limits.hard_quota_bytes,
            pressure,
        })
    }

    /// Compute a dry-run retention plan for `policy` at `now_unix`.
    pub fn plan_retention(
        &self,
        policy: &RetentionPolicy,
        now_unix: i64,
    ) -> Result<RetentionPlan, PersistenceError> {
        policy.validate()?;
        let limits = self.repo_limits()?;
        let usage = self.storage_usage_with_limits(&limits)?;
        let rows = self.catalog.checkpoint_rows()?;
        let branches = self.catalog.branch_rows()?;
        let all_tags = self.catalog.all_tags()?;
        let heads: BTreeSet<CheckpointId> = branches
            .iter()
            .filter_map(|branch| branch.head_checkpoint)
            .collect();
        let forks: BTreeSet<CheckpointId> = branches
            .iter()
            .filter_map(|branch| branch.fork_checkpoint)
            .collect();

        let mut decisions: BTreeMap<CheckpointId, RetentionDecision> = BTreeMap::new();
        for row in &rows {
            if row.status != CheckpointStatus::Committed {
                continue;
            }
            let manifest = self.load_manifest(row.id)?;
            let mut protections = Vec::new();
            if row.pinned {
                protections.push(ProtectionReason::Pinned);
            }
            if heads.contains(&row.id) {
                protections.push(ProtectionReason::BranchHead);
            }
            if forks.contains(&row.id)
                || manifest.reasons.contains(&CheckpointReason::Fork)
                || manifest.reasons.contains(&CheckpointReason::BranchFork)
            {
                protections.push(ProtectionReason::ForkRoot);
            }
            if policy.protect_tagged
                && all_tags
                    .get(&row.id)
                    .map(|tags| !tags.is_empty())
                    .unwrap_or(false)
            {
                protections.push(ProtectionReason::Tagged);
            }
            decisions.insert(
                row.id,
                RetentionDecision {
                    checkpoint_id: row.id,
                    branch_id: row.branch_id,
                    tick: row.tick,
                    created_at: row.created_at,
                    pinned: row.pinned,
                    reasons: manifest.reasons,
                    keep: false,
                    keep_rules: Vec::new(),
                    protections,
                },
            );
        }

        let mut by_branch: BTreeMap<BranchId, Vec<CheckpointId>> = BTreeMap::new();
        for decision in decisions.values() {
            by_branch
                .entry(decision.branch_id)
                .or_default()
                .push(decision.checkpoint_id);
        }

        for ids in by_branch.values_mut() {
            ids.sort_by_key(|id| {
                let decision = &decisions[id];
                (decision.created_at, decision.tick, *id)
            });

            // Rule: latest N autosaves per branch (newest by catalog time/tick).
            let mut autosaves: Vec<CheckpointId> = ids
                .iter()
                .filter(|id| decisions[*id].reasons.contains(&CheckpointReason::Autosave))
                .copied()
                .collect();
            if autosaves.len() > policy.latest_autosaves_per_branch {
                let keep_from = autosaves.len() - policy.latest_autosaves_per_branch;
                autosaves = autosaves.split_off(keep_from);
            }
            for id in autosaves {
                if let Some(decision) = decisions.get_mut(&id) {
                    decision.keep_rules.push(RetentionRule::LatestAutosaves);
                }
            }

            // Time-tier rules: keep the newest checkpoint per bucket inside
            // each window (union of hourly/daily/weekly).
            apply_time_tier(
                &mut decisions,
                ids,
                now_unix,
                policy.hourly_window_secs,
                policy.hourly_bucket_secs,
                RetentionRule::HourlyWindow,
            );
            apply_time_tier(
                &mut decisions,
                ids,
                now_unix,
                policy.daily_window_secs,
                policy.daily_bucket_secs,
                RetentionRule::DailyWindow,
            );
            apply_time_tier(
                &mut decisions,
                ids,
                now_unix,
                policy.weekly_window_secs,
                policy.weekly_bucket_secs,
                RetentionRule::WeeklyWindow,
            );

            // Rule: up to N unpinned milestone checkpoints per branch (newest).
            let mut milestones: Vec<CheckpointId> = ids
                .iter()
                .filter(|id| {
                    let decision = &decisions[*id];
                    decision.reasons.contains(&CheckpointReason::Milestone) && !decision.pinned
                })
                .copied()
                .collect();
            if milestones.len() > policy.max_unpinned_milestones_per_branch {
                let keep_from = milestones.len() - policy.max_unpinned_milestones_per_branch;
                milestones = milestones.split_off(keep_from);
            }
            for id in milestones {
                if let Some(decision) = decisions.get_mut(&id) {
                    decision.keep_rules.push(RetentionRule::MilestoneQuota);
                }
            }
        }

        let mut closure_edges: BTreeMap<CheckpointId, BTreeSet<Digest>> = BTreeMap::new();
        for (cp_id, digest) in self.catalog.checkpoint_objects()? {
            closure_edges.entry(cp_id).or_default().insert(digest);
        }
        let raw_by_digest: BTreeMap<Digest, u64> = self
            .catalog
            .object_rows()?
            .into_iter()
            .map(|row| (row.digest, row.raw_bytes))
            .collect();

        let mut ordered_decisions: Vec<RetentionDecision> = decisions.into_values().collect();
        ordered_decisions.sort_by_key(|decision| {
            (
                decision.created_at,
                decision.tick,
                decision.branch_id.to_hex(),
                decision.checkpoint_id.to_digest().to_hex(),
            )
        });
        let mut prune_candidates = Vec::new();
        let mut protected_excess = ProtectedExcess::default();
        for decision in &mut ordered_decisions {
            let protected = decision.is_protected();
            decision.keep = protected || !decision.keep_rules.is_empty();
            if !decision.keep {
                prune_candidates.push(decision.checkpoint_id);
            } else if protected && decision.keep_rules.is_empty() {
                let mut closure = closure_edges
                    .get(&decision.checkpoint_id)
                    .cloned()
                    .unwrap_or_default();
                closure.insert(decision.checkpoint_id.to_digest());
                let mut bytes = 0u64;
                for digest in &closure {
                    bytes = bytes
                        .checked_add(raw_by_digest.get(digest).copied().unwrap_or(0))
                        .ok_or(PersistenceError::ValueOutOfRange(
                            "protected excess byte sum",
                        ))?;
                }
                protected_excess.checkpoints.push(decision.checkpoint_id);
                protected_excess.logical_bytes =
                    protected_excess.logical_bytes.checked_add(bytes).ok_or(
                        PersistenceError::ValueOutOfRange("protected excess byte sum"),
                    )?;
                protected_excess.entries.push(ProtectedExcessEntry {
                    checkpoint_id: decision.checkpoint_id,
                    branch_id: decision.branch_id,
                    created_at: decision.created_at,
                    protections: decision.protections.clone(),
                    logical_bytes: bytes,
                });
            }
        }

        Ok(RetentionPlan {
            now_unix,
            policy: policy.clone(),
            decisions: ordered_decisions,
            prune_candidates,
            protected_excess,
            usage,
        })
    }

    /// Apply retention (or dry-run it without any catalog mutation). Pruned
    /// checkpoints are soft-deleted in the catalog; their unreferenced objects
    /// become GC candidates. Pins, branch heads and fork roots are never
    /// removed and are reported in `plan.protected_excess` when excess.
    pub fn apply_retention(
        &self,
        policy: &RetentionPolicy,
        now_unix: i64,
        dry_run: bool,
    ) -> Result<RetentionReport, PersistenceError> {
        let _writer = self.writer_guard()?;
        let plan = self.plan_retention(policy, now_unix)?;
        let pruned = if dry_run || plan.prune_candidates.is_empty() {
            Vec::new()
        } else {
            self.catalog.prune_checkpoints(&plan.prune_candidates)?
        };
        let usage_after = if dry_run {
            None
        } else {
            Some(self.storage_usage()?)
        };
        Ok(RetentionReport {
            plan,
            dry_run,
            pruned,
            usage_after,
        })
    }
}

fn apply_time_tier(
    decisions: &mut BTreeMap<CheckpointId, RetentionDecision>,
    sorted_ids: &[CheckpointId],
    now_unix: i64,
    window_secs: i64,
    bucket_secs: i64,
    rule: RetentionRule,
) {
    if window_secs <= 0 {
        return;
    }
    let mut newest_per_bucket: BTreeMap<i64, CheckpointId> = BTreeMap::new();
    for id in sorted_ids {
        let Some(decision) = decisions.get(id) else {
            continue;
        };
        let age = now_unix.saturating_sub(decision.created_at).max(0);
        if age <= window_secs {
            let bucket = decision.created_at.div_euclid(bucket_secs);
            newest_per_bucket.insert(bucket, *id);
        }
    }
    for id in newest_per_bucket.values() {
        if let Some(decision) = decisions.get_mut(id) {
            decision.keep_rules.push(rule);
        }
    }
}

/// Enforce the hard quota after objects were written but before the catalog
/// transaction. Returns `QuotaExceeded` when physical usage plus catalog
/// growth reservation would exceed the configured hard quota.
pub(crate) fn enforce_hard_quota_after_write(
    repo: &WorldRepository,
    object_records: u64,
) -> Result<(), PersistenceError> {
    let limits = repo.repo_limits()?;
    let usage = repo.storage_usage_with_limits(&limits)?;
    let reservation = CATALOG_COMMIT_RESERVATION_BASE_BYTES
        .saturating_add(CATALOG_COMMIT_RESERVATION_PER_OBJECT_BYTES.saturating_mul(object_records));
    let required_bytes = usage.physical_bytes.saturating_add(reservation);
    if required_bytes > limits.hard_quota_bytes {
        return Err(PersistenceError::QuotaExceeded {
            kind: "hard",
            required_bytes,
            limit_bytes: limits.hard_quota_bytes,
        });
    }
    Ok(())
}

fn collect_files(dir: &Path) -> Result<Vec<std::path::PathBuf>, PersistenceError> {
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

fn dir_bytes(dir: &Path) -> Result<u64, PersistenceError> {
    let mut total = 0u64;
    for path in collect_files(dir)? {
        let len = fs::metadata(&path)
            .map_err(|e| PersistenceError::io(&path, e))?
            .len();
        total = total
            .checked_add(len)
            .ok_or(PersistenceError::ValueOutOfRange("directory bytes"))?;
    }
    Ok(total)
}

fn catalog_overhead_bytes(world_dir: &Path) -> Result<u64, PersistenceError> {
    let mut total = 0u64;
    for name in ["catalog.sqlite", "catalog.sqlite-wal", "catalog.sqlite-shm"] {
        let path = world_dir.join(name);
        match fs::metadata(&path) {
            Ok(meta) => {
                total = total
                    .checked_add(meta.len())
                    .ok_or(PersistenceError::ValueOutOfRange("catalog bytes"))?;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(PersistenceError::io(path, err)),
        }
    }
    Ok(total)
}
