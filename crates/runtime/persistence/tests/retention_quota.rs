//! P2 acceptance tests: retention policy union, protection, storage usage and
//! quota enforcement.

use tempfile::TempDir;
use vitagene_persistence::{
    CheckpointFilter, CheckpointStatus, CommitRequest, PersistenceError, ProtectionReason,
    QuotaPressure, RepoLimits, RetentionPolicy, RetentionRule, WorldRepository,
};
use vitagene_protocol::{BranchId, CheckpointId, CheckpointReason, WorldSnapshot};

/// Aligned to weeks/hours/days for deterministic bucket tests.
const NOW: i64 = 6_048_000_000;
const DAY: i64 = 86_400;

fn fixture() -> WorldSnapshot {
    WorldSnapshot::fixture_v1()
}

fn branch(id: u128) -> BranchId {
    BranchId::from_u128(id)
}

fn engine() -> &'static str {
    "vitagene-test-build"
}

fn variant(base: &WorldSnapshot, delta: i64) -> WorldSnapshot {
    let mut snapshot = base.clone();
    snapshot.cell_pages[0].energy_q16_16[0] += delta as i32;
    snapshot.scheduler.tick = base.scheduler.tick + delta.max(0) as u64;
    snapshot
}

#[allow(clippy::too_many_arguments)]
fn commit_at(
    repo: &WorldRepository,
    snapshot: &WorldSnapshot,
    branch_id: BranchId,
    expected_head: Option<CheckpointId>,
    reasons: Vec<CheckpointReason>,
    pinned: bool,
    tags: Vec<String>,
    created_at: i64,
    branch_name: Option<&str>,
) -> CheckpointId {
    let mut request = CommitRequest::manual(branch_id, expected_head, engine())
        .with_reasons(reasons)
        .with_pinned(pinned)
        .with_tags(tags)
        .with_created_at_unix(created_at);
    if let Some(name) = branch_name {
        request = request.with_branch_name(name);
    }
    repo.commit_snapshot(snapshot, request).unwrap()
}

#[test]
fn retention_defaults_and_latest_autosaves_dry_run_apply() {
    let default_policy = RetentionPolicy::default();
    assert_eq!(default_policy.latest_autosaves_per_branch, 10);
    assert_eq!(default_policy.hourly_window_secs, 24 * 3600);
    assert_eq!(default_policy.hourly_bucket_secs, 3600);
    assert_eq!(default_policy.daily_window_secs, 7 * 86_400);
    assert_eq!(default_policy.daily_bucket_secs, 86_400);
    assert_eq!(default_policy.weekly_window_secs, 4 * 7 * 86_400);
    assert_eq!(default_policy.weekly_bucket_secs, 7 * 86_400);
    assert_eq!(default_policy.max_unpinned_milestones_per_branch, 20);
    assert!(default_policy.protect_tagged);
    let default_limits = RepoLimits::default();
    assert_eq!(default_limits.soft_quota_bytes, 10 * 1024 * 1024 * 1024);
    assert_eq!(default_limits.hard_quota_bytes, 12 * 1024 * 1024 * 1024);

    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = fixture();

    // 12 old autosaves (> 4 weeks ago) so only the latest-10 rule applies.
    let start = NOW - 100 * DAY;
    let mut head = None;
    let mut ids = Vec::new();
    for i in 0..12i64 {
        let snapshot = variant(&base, i + 1);
        let id = commit_at(
            &repo,
            &snapshot,
            branch(1),
            head,
            vec![CheckpointReason::Autosave],
            false,
            Vec::new(),
            start + i * 60,
            if i == 0 { Some("main") } else { None },
        );
        head = Some(id);
        ids.push(id);
    }

    let policy = RetentionPolicy::default();
    let plan = repo.plan_retention(&policy, NOW).unwrap();
    assert_eq!(plan.decisions.len(), 12);
    assert_eq!(plan.prune_candidates, vec![ids[0], ids[1]]);
    for id in &ids[2..] {
        let decision = plan
            .decisions
            .iter()
            .find(|decision| decision.checkpoint_id == *id)
            .unwrap();
        assert!(decision.keep, "checkpoint {id} should be kept");
        assert!(
            decision
                .keep_rules
                .contains(&RetentionRule::LatestAutosaves)
        );
    }
    let head_decision = plan
        .decisions
        .iter()
        .find(|decision| decision.checkpoint_id == ids[11])
        .unwrap();
    assert!(
        head_decision
            .protections
            .contains(&ProtectionReason::BranchHead)
    );

    // Dry-run makes no catalog mutations.
    let dry = repo.apply_retention(&policy, NOW, true).unwrap();
    assert!(dry.dry_run);
    assert!(dry.pruned.is_empty());
    assert!(dry.usage_after.is_none());
    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter::default())
            .unwrap()
            .len(),
        12
    );
    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter {
            include_pruned: true,
            ..Default::default()
        })
        .unwrap()
        .len(),
        12
    );

    let report = repo.apply_retention(&policy, NOW, false).unwrap();
    assert!(!report.dry_run);
    assert_eq!(report.pruned, vec![ids[0], ids[1]]);
    assert!(report.usage_after.is_some());
    assert_eq!(report.usage_after.as_ref().unwrap().checkpoint_count, 10);
    assert_eq!(
        report.usage_after.as_ref().unwrap().pruned_checkpoint_count,
        2
    );

    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter::default())
            .unwrap()
            .len(),
        10
    );
    let all = repo
        .list_checkpoints(&CheckpointFilter {
            include_pruned: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(all.len(), 12);
    assert_eq!(
        all.iter()
            .filter(|summary| summary.status == CheckpointStatus::Pruned)
            .count(),
        2
    );
    assert!(matches!(
        repo.load_checkpoint(ids[0]),
        Err(PersistenceError::CheckpointPruned { .. })
    ));
    assert_eq!(repo.load_checkpoint(ids[11]).unwrap(), variant(&base, 12));
    assert!(repo.verify(true).unwrap().is_ok());
}

#[test]
fn retention_union_tiers_milestones_protections_and_protected_excess() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = fixture();
    let policy = RetentionPolicy {
        latest_autosaves_per_branch: 2,
        hourly_window_secs: 3 * 3600,
        hourly_bucket_secs: 3600,
        daily_window_secs: 3 * DAY,
        daily_bucket_secs: DAY,
        weekly_window_secs: 14 * DAY,
        weekly_bucket_secs: 7 * DAY,
        max_unpinned_milestones_per_branch: 2,
        protect_tagged: true,
    };

    let mut head: Option<CheckpointId> = None;
    let mut step = 1i64;
    let mut commit = |reasons: Vec<CheckpointReason>, pinned: bool, tags: Vec<String>, ts: i64| {
        let snapshot = variant(&base, step);
        step += 1;
        let id = commit_at(
            &repo,
            &snapshot,
            branch(1),
            head,
            reasons,
            pinned,
            tags,
            ts,
            if head.is_none() { Some("main") } else { None },
        );
        head = Some(id);
        id
    };

    let fork_src = commit(
        vec![CheckpointReason::Generation],
        false,
        Vec::new(),
        NOW - 65 * DAY,
    );
    let a_old = commit(
        vec![CheckpointReason::Autosave],
        false,
        Vec::new(),
        NOW - 100 * DAY,
    );
    let a_mid = commit(
        vec![CheckpointReason::Autosave],
        false,
        Vec::new(),
        NOW - 90 * DAY,
    );
    let a_new = commit(
        vec![CheckpointReason::Autosave],
        false,
        Vec::new(),
        NOW - 80 * DAY,
    );
    let h_old = commit(
        vec![CheckpointReason::Generation],
        false,
        Vec::new(),
        NOW - 2000,
    );
    let h_new = commit(
        vec![CheckpointReason::Generation],
        false,
        Vec::new(),
        NOW - 1000,
    );
    let h_prev = commit(
        vec![CheckpointReason::Generation],
        false,
        Vec::new(),
        NOW - 3 * 3600,
    );
    let d_old = commit(
        vec![CheckpointReason::Generation],
        false,
        Vec::new(),
        NOW - 10 * DAY,
    );
    let d_new = commit(
        vec![CheckpointReason::Generation],
        false,
        Vec::new(),
        NOW - 8 * DAY,
    );
    let m1 = commit(
        vec![CheckpointReason::Milestone],
        false,
        Vec::new(),
        NOW - 50 * DAY,
    );
    let m2 = commit(
        vec![CheckpointReason::Milestone],
        false,
        Vec::new(),
        NOW - 40 * DAY,
    );
    let m3 = commit(
        vec![CheckpointReason::Milestone],
        false,
        Vec::new(),
        NOW - 30 * DAY,
    );
    let m4 = commit(
        vec![CheckpointReason::Milestone],
        false,
        Vec::new(),
        NOW - 25 * DAY,
    );
    let t_tag = commit(
        vec![CheckpointReason::Generation],
        false,
        vec!["keep-me".to_owned()],
        NOW - 60 * DAY,
    );
    let pinned_old = commit(
        vec![CheckpointReason::Manual],
        true,
        Vec::new(),
        NOW - 70 * DAY,
    );
    let head_main = commit(
        vec![CheckpointReason::Generation],
        false,
        Vec::new(),
        NOW - 2 * 3600,
    );

    repo.create_branch(branch(2), "fork", Some(fork_src))
        .unwrap();
    let fork_head = commit_at(
        &repo,
        &variant(&base, 100),
        branch(2),
        Some(fork_src),
        vec![CheckpointReason::Generation],
        false,
        Vec::new(),
        NOW - 500,
        None,
    );

    let plan = repo.plan_retention(&policy, NOW).unwrap();
    let decision = |id: CheckpointId| {
        plan.decisions
            .iter()
            .find(|decision| decision.checkpoint_id == id)
            .unwrap_or_else(|| panic!("missing decision for {id}"))
    };

    // Latest autosaves: a_mid + a_new survive, a_old is pruned.
    assert!(
        decision(a_mid)
            .keep_rules
            .contains(&RetentionRule::LatestAutosaves)
    );
    assert!(
        decision(a_new)
            .keep_rules
            .contains(&RetentionRule::LatestAutosaves)
    );
    assert!(!decision(a_old).keep);

    // Hourly bucket: h_new beats h_old in the same hour; h_prev is kept.
    assert!(!decision(h_old).keep);
    assert!(
        decision(h_new)
            .keep_rules
            .contains(&RetentionRule::HourlyWindow)
    );
    assert!(
        decision(h_prev)
            .keep_rules
            .contains(&RetentionRule::HourlyWindow)
    );

    // Weekly bucket: d_new beats d_old in the same week bucket.
    assert!(!decision(d_old).keep);
    assert!(
        decision(d_new)
            .keep_rules
            .contains(&RetentionRule::WeeklyWindow)
    );

    // Milestone quota: newest two of four survive.
    assert!(!decision(m1).keep);
    assert!(!decision(m2).keep);
    assert!(
        decision(m3)
            .keep_rules
            .contains(&RetentionRule::MilestoneQuota)
    );
    assert!(
        decision(m4)
            .keep_rules
            .contains(&RetentionRule::MilestoneQuota)
    );

    // Protections survive regardless of age and are reported as excess when
    // no retention rule selects them.
    let fork_decision = decision(fork_src);
    assert!(fork_decision.keep);
    assert!(
        fork_decision
            .protections
            .contains(&ProtectionReason::ForkRoot)
    );
    assert!(fork_decision.keep_rules.is_empty());
    assert!(decision(pinned_old).keep);
    assert!(
        decision(pinned_old)
            .protections
            .contains(&ProtectionReason::Pinned)
    );
    assert!(decision(t_tag).keep);
    assert!(
        decision(t_tag)
            .protections
            .contains(&ProtectionReason::Tagged)
    );
    assert!(decision(head_main).keep);
    assert!(
        decision(head_main)
            .protections
            .contains(&ProtectionReason::BranchHead)
    );
    assert!(decision(fork_head).keep);
    assert!(
        decision(fork_head)
            .protections
            .contains(&ProtectionReason::BranchHead)
    );

    let mut expected_protected_excess = vec![fork_src, pinned_old, t_tag];
    expected_protected_excess.sort();
    let mut actual_protected_excess = plan.protected_excess.checkpoints.clone();
    actual_protected_excess.sort();
    assert_eq!(actual_protected_excess, expected_protected_excess);
    assert!(plan.protected_excess.logical_bytes > 0);
    assert_eq!(plan.protected_excess.entries.len(), 3);

    let mut expected_pruned = vec![a_old, h_old, d_old, m1, m2];
    expected_pruned.sort();
    let mut actual_pruned = plan.prune_candidates.clone();
    actual_pruned.sort();
    assert_eq!(actual_pruned, expected_pruned);

    let report = repo.apply_retention(&policy, NOW, false).unwrap();
    let mut pruned = report.pruned.clone();
    pruned.sort();
    assert_eq!(pruned, expected_pruned);
    for id in &expected_pruned {
        assert!(matches!(
            repo.load_checkpoint(*id),
            Err(PersistenceError::CheckpointPruned { .. })
        ));
    }
    for id in [
        a_mid, a_new, h_new, h_prev, d_new, m3, m4, fork_src, t_tag, pinned_old, head_main,
        fork_head,
    ] {
        assert!(repo.verify_checkpoint(id).unwrap().healthy);
    }
    assert!(repo.is_pinned(pinned_old).unwrap());
    assert_eq!(repo.list_tags(t_tag).unwrap(), vec!["keep-me".to_owned()]);
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(head_main));
    assert_eq!(repo.branch_head(branch(2)).unwrap(), Some(fork_head));
    assert!(repo.verify(true).unwrap().is_ok());
}

#[test]
fn usage_reports_dedup_and_hard_quota_rejection_preserves_head() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = fixture();

    let c1 = commit_at(
        &repo,
        &base,
        branch(1),
        None,
        vec![CheckpointReason::Manual],
        true,
        Vec::new(),
        NOW,
        Some("main"),
    );
    let usage1 = repo.storage_usage().unwrap();
    assert_eq!(usage1.checkpoint_count, 1);
    assert_eq!(usage1.pruned_checkpoint_count, 0);
    assert!(usage1.logical_bytes > 0);
    assert_eq!(usage1.logical_bytes, usage1.unique_raw_bytes);
    assert_eq!(usage1.shared_bytes, 0);
    assert!(usage1.physical_object_bytes > 0);
    assert!(usage1.overhead_bytes > 0);
    assert!(usage1.catalog_bytes > 0);
    assert_eq!(
        usage1.physical_bytes,
        usage1.physical_object_bytes + usage1.overhead_bytes
    );
    assert_eq!(usage1.object_count, 17);
    assert!((usage1.dedup_ratio - 1.0).abs() < 1e-9);
    assert_eq!(usage1.pressure, QuotaPressure::Ok);

    // Unchanged snapshot reuses all section objects; only a manifest is added.
    let c2 = commit_at(
        &repo,
        &base,
        branch(1),
        Some(c1),
        vec![CheckpointReason::Autosave],
        false,
        Vec::new(),
        NOW + 10,
        None,
    );
    let usage2 = repo.storage_usage().unwrap();
    assert_eq!(usage2.checkpoint_count, 2);
    assert_eq!(usage2.object_count, 18);
    assert!(usage2.logical_bytes > usage1.logical_bytes);
    assert!(usage2.shared_bytes > 0);
    assert_eq!(
        usage2.shared_bytes,
        usage2.logical_bytes - usage2.unique_raw_bytes
    );
    assert!(
        usage2.dedup_ratio > 1.2,
        "dedup ratio {}",
        usage2.dedup_ratio
    );
    assert!(
        usage2.physical_object_bytes > usage1.physical_object_bytes
            && usage2.physical_object_bytes - usage1.physical_object_bytes < 2048
    );

    let head_before = repo.branch_head(branch(1)).unwrap();
    assert_eq!(head_before, Some(c2));
    let usage_before = repo.storage_usage().unwrap();
    let object_files_before = usage_before.object_count;

    // Tiny hard quota: commit rejects after objects are staged, rolls back new
    // objects and leaves the previous head/state intact.
    repo.set_repo_limits(RepoLimits {
        soft_quota_bytes: 1,
        hard_quota_bytes: usage_before.physical_bytes,
    })
    .unwrap();
    let changed = variant(&base, 7);
    let err = repo
        .commit_snapshot(
            &changed,
            CommitRequest::manual(branch(1), Some(c2), engine()).with_created_at_unix(NOW + 20),
        )
        .unwrap_err();
    assert!(
        matches!(err, PersistenceError::QuotaExceeded { kind: "hard", .. }),
        "unexpected error: {err:?}"
    );
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c2));
    assert_eq!(repo.load_checkpoint(c2).unwrap(), base);
    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter::default())
            .unwrap()
            .len(),
        2
    );
    let usage_after_failure = repo.storage_usage().unwrap();
    assert_eq!(usage_after_failure.object_count, object_files_before);
    assert_eq!(
        usage_after_failure.physical_object_bytes,
        usage_before.physical_object_bytes
    );
    assert!(
        matches!(
            usage_after_failure.pressure,
            QuotaPressure::SoftExceeded | QuotaPressure::HardExceeded
        ),
        "expected storage pressure, got {:?}",
        usage_after_failure.pressure
    );

    // Raise the quota enough for one more commit; pressure can still be soft.
    repo.set_repo_limits(RepoLimits {
        soft_quota_bytes: usage_before.physical_bytes + 64,
        hard_quota_bytes: usage_before.physical_bytes + 10 * 1024 * 1024,
    })
    .unwrap();
    let c3 = repo
        .commit_snapshot(
            &changed,
            CommitRequest::autosave(branch(1), Some(c2), engine()).with_created_at_unix(NOW + 20),
        )
        .unwrap();
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c3));
    assert_eq!(repo.load_checkpoint(c3).unwrap(), changed);
    assert_eq!(repo.load_checkpoint(c2).unwrap(), base);
    let usage3 = repo.storage_usage().unwrap();
    assert_eq!(usage3.checkpoint_count, 3);
    assert_eq!(usage3.pressure, QuotaPressure::SoftExceeded);
    assert!(repo.verify(true).unwrap().is_ok());
}

#[test]
fn protected_excess_pressure_never_deletes_pins() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = fixture();
    let pinned = commit_at(
        &repo,
        &base,
        branch(1),
        None,
        vec![CheckpointReason::Manual],
        true,
        Vec::new(),
        NOW - 200 * DAY,
        Some("main"),
    );

    repo.set_repo_limits(RepoLimits {
        soft_quota_bytes: 1,
        hard_quota_bytes: 1,
    })
    .unwrap();
    let usage = repo.storage_usage().unwrap();
    assert_eq!(usage.pressure, QuotaPressure::HardExceeded);
    assert!(usage.physical_bytes > usage.hard_quota_bytes);

    let aggressive = RetentionPolicy {
        latest_autosaves_per_branch: 0,
        hourly_window_secs: 0,
        daily_window_secs: 0,
        weekly_window_secs: 0,
        max_unpinned_milestones_per_branch: 0,
        protect_tagged: true,
        ..RetentionPolicy::default()
    };
    let plan = repo.plan_retention(&aggressive, NOW).unwrap();
    assert!(plan.prune_candidates.is_empty());
    assert_eq!(plan.protected_excess.checkpoints, vec![pinned]);
    assert!(plan.protected_excess.logical_bytes > 0);
    assert_eq!(plan.usage.pressure, QuotaPressure::HardExceeded);
    let report = repo.apply_retention(&aggressive, NOW, false).unwrap();
    assert!(report.pruned.is_empty());
    assert!(repo.is_pinned(pinned).unwrap());
    assert_eq!(repo.load_checkpoint(pinned).unwrap(), base);

    // New commits that do not fit are rejected; the pin remains intact.
    let changed = variant(&base, 1);
    let err = repo
        .commit_snapshot(
            &changed,
            CommitRequest::manual(branch(1), Some(pinned), engine()),
        )
        .unwrap_err();
    assert!(matches!(
        err,
        PersistenceError::QuotaExceeded { kind: "hard", .. }
    ));
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(pinned));
    assert_eq!(repo.load_checkpoint(pinned).unwrap(), base);
}
