//! P2 acceptance tests: GC mark/sweep, grace period, leases, lock file,
//! staging cleanup and crash recovery.

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use tempfile::TempDir;
use vitagene_persistence::{
    CheckpointFilter, CheckpointStatus, CommitRequest, GC_LOCK_FILENAME, GcOptions,
    PersistenceError, RecoveryOptions, WorldRepository,
};
use vitagene_protocol::{BranchId, CheckpointId, ObjectKind, WorldSnapshot};

fn fixture() -> WorldSnapshot {
    WorldSnapshot::fixture_v1()
}

fn branch(id: u128) -> BranchId {
    BranchId::from_u128(id)
}

fn engine() -> &'static str {
    "vitagene-test-build"
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn variant(base: &WorldSnapshot, delta: i64) -> WorldSnapshot {
    let mut snapshot = base.clone();
    snapshot.cell_pages[0].energy_q16_16[0] += delta as i32;
    snapshot.scheduler.tick = base.scheduler.tick + delta.max(0) as u64;
    snapshot
}

fn cell_page_digest(snapshot: &WorldSnapshot) -> vitagene_protocol::Digest {
    snapshot
        .encode_sections()
        .unwrap()
        .into_iter()
        .find(|section| {
            section.kind == ObjectKind::CellPage && section.logical_key == 0u64.to_le_bytes()
        })
        .unwrap()
        .object_digest
}

fn commit(
    repo: &WorldRepository,
    snapshot: &WorldSnapshot,
    _expected_head: Option<CheckpointId>,
    request: CommitRequest,
) -> CheckpointId {
    repo.commit_snapshot(snapshot, request).unwrap()
}

fn manual(branch_id: BranchId, expected_head: Option<CheckpointId>, pinned: bool) -> CommitRequest {
    CommitRequest::manual(branch_id, expected_head, engine()).with_pinned(pinned)
}

#[test]
fn gc_marks_roots_keeps_grace_and_sweeps_only_unreferenced() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = fixture();

    let s1 = variant(&base, 1);
    let s2 = variant(&base, 2);
    let s3 = variant(&base, 3);
    let s4 = variant(&base, 4);
    let s5 = variant(&base, 5);
    let s6 = variant(&base, 6);

    // branch 1: c1 (fork source, unpinned), c2 pinned, c3 tagged, c4 trash,
    // c5 head.
    let c1 = commit(
        &repo,
        &s1,
        None,
        CommitRequest::autosave(branch(1), None, engine()).with_branch_name("main"),
    );
    let c2 = commit(&repo, &s2, Some(c1), manual(branch(1), Some(c1), true));
    let c3 = commit(
        &repo,
        &s3,
        Some(c2),
        CommitRequest::autosave(branch(1), Some(c2), engine())
            .with_tags(vec!["keep-tag".to_owned()]),
    );
    let c4 = commit(
        &repo,
        &s4,
        Some(c3),
        CommitRequest::autosave(branch(1), Some(c3), engine()),
    );
    let c5 = commit(&repo, &s5, Some(c4), manual(branch(1), Some(c4), true));

    repo.create_branch(branch(2), "fork", Some(c1)).unwrap();
    let fork_head = commit(
        &repo,
        &s6,
        Some(c1),
        CommitRequest::autosave(branch(2), Some(c1), engine()),
    );

    // Prune c4: it is neither head, fork root, nor pinned.
    repo.delete_checkpoint(c4).unwrap();
    let status = repo
        .list_checkpoints(&CheckpointFilter {
            include_pruned: true,
            ..Default::default()
        })
        .unwrap()
        .into_iter()
        .find(|summary| summary.id == c4)
        .unwrap()
        .status;
    assert_eq!(status, CheckpointStatus::Pruned);

    let c4_manifest = c4.to_digest();
    let c4_page = cell_page_digest(&s4);
    let c4_scheduler = s4
        .encode_sections()
        .unwrap()
        .into_iter()
        .find(|section| section.kind == ObjectKind::SchedulerState)
        .unwrap()
        .object_digest;
    let c1_page = cell_page_digest(&s1);
    let c2_page = cell_page_digest(&s2);
    let c3_page = cell_page_digest(&s3);
    let shared_world_config = s1
        .encode_sections()
        .unwrap()
        .into_iter()
        .find(|section| section.kind == ObjectKind::WorldConfig)
        .unwrap()
        .object_digest;
    assert!(repo.cas().object_path(&c4_manifest).is_file());
    assert!(repo.cas().object_path(&c4_page).is_file());

    // An uncataloged orphan object to exercise the grace period directly.
    let orphan = repo
        .cas()
        .put_raw(ObjectKind::AnalyticsSegment, 1, b"orphan-grace-test", 3)
        .unwrap();
    assert!(orphan.created);
    let orphan_path = repo.cas().object_path(&orphan.digest);
    assert!(orphan_path.is_file());

    let now = unix_now();
    let within_grace = GcOptions {
        now_unix: now,
        grace_period_secs: 3600,
        staging_max_age_secs: 3600,
        clean_staging: true,
    };

    // Dry-run plan: shared and protected objects marked; pruned c4 objects and
    // orphan are unmarked but inside grace.
    let plan = repo.gc_plan(&within_grace).unwrap();
    assert!(plan.mark_roots.contains(&c1));
    assert!(plan.mark_roots.contains(&c2));
    assert!(plan.mark_roots.contains(&c3));
    assert!(plan.mark_roots.contains(&c5));
    assert!(plan.mark_roots.contains(&fork_head));
    assert!(!plan.mark_roots.contains(&c4));
    assert!(plan.marked_objects.contains(&shared_world_config));
    assert!(plan.marked_objects.contains(&c1_page));
    assert!(plan.marked_objects.contains(&c2_page));
    assert!(plan.marked_objects.contains(&c3_page));
    assert!(plan.grace_kept_objects.contains(&c4_manifest));
    assert!(plan.grace_kept_objects.contains(&c4_page));
    assert!(plan.grace_kept_objects.contains(&c4_scheduler));
    assert!(plan.grace_kept_objects.contains(&orphan.digest));
    assert!(plan.sweep_objects.is_empty());
    assert!(plan.missing_referenced_objects.is_empty());
    assert!(plan.marked_bytes > 0);

    let dry = repo.gc_dry_run(&within_grace).unwrap();
    assert!(dry.dry_run);
    assert!(dry.swept_objects.is_empty());
    assert!(repo.cas().object_path(&c4_manifest).is_file());
    assert!(repo.cas().object_path(&c4_page).is_file());
    assert!(orphan_path.is_file());
    assert!(repo.verify(true).unwrap().is_ok());

    // Apply inside grace: still no sweep.
    let report = repo.gc_apply(&within_grace).unwrap();
    assert!(!report.dry_run);
    assert!(report.swept_objects.is_empty());
    assert!(repo.cas().object_path(&c4_page).is_file());
    assert!(orphan_path.is_file());

    // Beyond grace: unmarked c4 manifest + unique page + orphan are swept.
    let beyond_grace = GcOptions {
        now_unix: now + 7200,
        grace_period_secs: 3600,
        staging_max_age_secs: 3600,
        clean_staging: true,
    };
    let report = repo.gc_apply(&beyond_grace).unwrap();
    assert_eq!(report.swept_objects.len(), 4);
    assert!(report.swept_objects.contains(&c4_manifest));
    assert!(report.swept_objects.contains(&c4_page));
    assert!(report.swept_objects.contains(&c4_scheduler));
    assert!(report.swept_objects.contains(&orphan.digest));
    assert_eq!(report.catalog_rows_removed, 3);
    assert!(report.swept_bytes > 0);
    assert!(report.errors.is_empty());
    assert!(report.cleaned_staging_files.is_empty());

    assert!(!repo.cas().object_path(&c4_manifest).is_file());
    assert!(!repo.cas().object_path(&c4_page).is_file());
    assert!(!repo.cas().object_path(&c4_scheduler).is_file());
    assert!(!orphan_path.is_file());
    // Shared and protected objects remain.
    assert!(repo.cas().object_path(&shared_world_config).is_file());
    assert!(repo.cas().object_path(&c1_page).is_file());
    assert!(repo.cas().object_path(&c2_page).is_file());
    assert!(repo.cas().object_path(&c3_page).is_file());
    assert_eq!(repo.load_checkpoint(c1).unwrap(), s1);
    assert_eq!(repo.load_checkpoint(c2).unwrap(), s2);
    assert_eq!(repo.load_checkpoint(c3).unwrap(), s3);
    assert_eq!(repo.load_checkpoint(c5).unwrap(), s5);
    assert_eq!(repo.load_checkpoint(fork_head).unwrap(), s6);
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c5));
    assert_eq!(repo.branch_head(branch(2)).unwrap(), Some(fork_head));
    assert!(repo.verify(true).unwrap().is_ok());

    // Second pass has nothing to sweep.
    let again = repo.gc_apply(&beyond_grace).unwrap();
    assert!(again.swept_objects.is_empty());
}

#[test]
fn leases_protect_objects_and_expire_renew_release_work() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = fixture();
    let c1 = commit(
        &repo,
        &base,
        None,
        manual(branch(1), None, true).with_branch_name("main"),
    );
    assert!(repo.verify_checkpoint(c1).unwrap().healthy);

    let orphan = repo
        .cas()
        .put_raw(ObjectKind::AnalyticsSegment, 1, b"leased-orphan", 3)
        .unwrap();
    let orphan_path = repo.cas().object_path(&orphan.digest);
    assert!(orphan_path.is_file());

    let now = unix_now();
    let lease = repo.acquire_lease("test-reader", 3600).unwrap();
    assert_eq!(lease.owner, "test-reader");
    assert!(lease.expires_at > now);
    let leases = repo.list_leases().unwrap();
    assert_eq!(leases, vec![lease.clone()]);
    assert_eq!(repo.active_leases(now).unwrap().len(), 1);

    // Active lease conservatively marks every CAS object.
    let immediate = GcOptions::immediate(now);
    let plan = repo.gc_plan(&immediate).unwrap();
    assert!(plan.lease_pins_all_objects);
    assert_eq!(plan.active_leases, vec![lease.id.clone()]);
    assert!(plan.sweep_objects.is_empty());
    assert!(plan.marked_objects.contains(&orphan.digest));
    let report = repo.gc_apply(&immediate).unwrap();
    assert!(report.swept_objects.is_empty());
    assert!(orphan_path.is_file());

    // Renew, then release.
    let renewed = repo.renew_lease_until(&lease.id, now + 7200).unwrap();
    assert_eq!(renewed.expires_at, now + 7200);
    assert!(repo.release_lease(&lease.id).unwrap());
    assert!(!repo.release_lease(&lease.id).unwrap());
    assert!(repo.list_leases().unwrap().is_empty());
    assert!(matches!(
        repo.renew_lease(&lease.id, 10),
        Err(PersistenceError::LeaseNotFound { .. })
    ));

    // Without leases, immediate GC sweeps the orphan.
    let report = repo.gc_apply(&immediate).unwrap();
    assert_eq!(report.swept_objects, vec![orphan.digest]);
    assert!(!orphan_path.is_file());

    // Expired leases are ignored by GC and removed by expire_leases.
    let expired = repo.acquire_lease_until("expired-owner", now - 1).unwrap();
    assert!(repo.active_leases(now).unwrap().is_empty());
    let orphan2 = repo
        .cas()
        .put_raw(ObjectKind::AnalyticsSegment, 1, b"leased-orphan-2", 3)
        .unwrap();
    let orphan2_path = repo.cas().object_path(&orphan2.digest);
    let report = repo.gc_apply(&immediate).unwrap();
    assert!(report.swept_objects.contains(&orphan2.digest));
    assert!(!orphan2_path.is_file());
    let expired_ids = repo.expire_leases(now).unwrap();
    assert_eq!(expired_ids, vec![expired.id]);
    assert!(repo.list_leases().unwrap().is_empty());

    // Invalid lease requests are typed errors.
    assert!(matches!(
        repo.acquire_lease("owner", 0),
        Err(PersistenceError::InvalidRequest(_))
    ));
    assert!(matches!(
        repo.acquire_lease("bad\nowner", 10),
        Err(PersistenceError::InvalidRequest(_))
    ));

    // Lock file prevents concurrent GC/cleanup attempts while held.
    let lock_path = dir.path().join("locks").join(GC_LOCK_FILENAME);
    fs::write(&lock_path, "held-by-test").unwrap();
    assert!(matches!(
        repo.gc_apply(&immediate),
        Err(PersistenceError::RepositoryLocked(_))
    ));
    assert!(matches!(
        repo.cleanup_staging(0, now, false),
        Err(PersistenceError::RepositoryLocked(_))
    ));
    fs::remove_file(&lock_path).unwrap();
    let report = repo.gc_apply(&immediate).unwrap();
    assert!(report.errors.is_empty());
    assert!(!lock_path.exists(), "GC lock must be released on drop");
    assert_eq!(repo.load_checkpoint(c1).unwrap(), base);
}

#[test]
fn staging_cleanup_and_recovery_reports_missing_and_corrupt_without_mutation() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = fixture();
    let c1 = commit(
        &repo,
        &base,
        None,
        manual(branch(1), None, true).with_branch_name("main"),
    );
    let s2 = variant(&base, 5);
    let c2 = commit(
        &repo,
        &s2,
        Some(c1),
        CommitRequest::autosave(branch(1), Some(c1), engine()),
    );
    assert!(repo.verify(true).unwrap().is_ok());

    let now = unix_now();

    // Staging cleanup dry-run vs apply.
    let staging_dir = repo.cas().staging_dir();
    let stale1 = staging_dir.join("stale-one.tmp");
    let nested = staging_dir.join("nested");
    fs::create_dir_all(&nested).unwrap();
    let stale2 = nested.join("stale-two.tmp");
    fs::write(&stale1, b"stale-data").unwrap();
    fs::write(&stale2, b"more-stale").unwrap();
    let dry = repo.cleanup_staging(3600, now + 7200, true).unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.stale_files.len(), 2);
    assert!(dry.removed_files.is_empty());
    assert!(stale1.is_file() && stale2.is_file());
    let cleaned = repo.cleanup_staging(3600, now + 7200, false).unwrap();
    assert_eq!(cleaned.removed_files.len(), 2);
    assert_eq!(cleaned.removed_bytes, 10 + 10);
    assert!(!stale1.exists() && !stale2.exists());

    // Simulate crash damage: remove the unique cell page object of c2.
    let missing_digest = cell_page_digest(&s2);
    let missing_path = repo.cas().object_path(&missing_digest);
    assert!(missing_path.is_file());
    fs::remove_file(&missing_path).unwrap();

    let health = repo.verify_checkpoint(c2).unwrap();
    assert!(!health.healthy);
    assert_eq!(health.status, CheckpointStatus::Committed);
    assert!(health.missing_objects.contains(&missing_digest));
    assert!(repo.verify_checkpoint(c1).unwrap().healthy);
    let full = repo.verify(true).unwrap();
    assert!(!full.is_ok());
    assert_eq!(full.missing_objects, vec![missing_digest]);

    // Add stale staging file; dry-run recovery reports without removing.
    let recover_stale = staging_dir.join("recover-stale.tmp");
    fs::write(&recover_stale, b"recover-me").unwrap();
    let dry_recover = repo
        .recover_with(&RecoveryOptions {
            now_unix: now + 7200,
            staging_max_age_secs: 3600,
            dry_run: true,
        })
        .unwrap();
    assert!(!dry_recover.is_ok());
    assert!(dry_recover.missing_objects.contains(&missing_digest));
    assert_eq!(dry_recover.staging_cleanup.removed_files.len(), 0);
    assert!(recover_stale.is_file());

    // Real recovery cleans stale staging, reports missing/corrupt objects and
    // proposes c1 for the unhealthy branch head without changing it.
    let recovery = repo
        .recover_with(&RecoveryOptions {
            now_unix: now + 7200,
            staging_max_age_secs: 3600,
            dry_run: false,
        })
        .unwrap();
    assert!(!recovery.is_ok());
    assert!(recovery.catalog_issues.is_empty());
    assert!(recovery.missing_objects.contains(&missing_digest));
    assert!(!recover_stale.exists());
    assert!(
        recovery
            .staging_cleanup
            .removed_files
            .iter()
            .any(|path| path == &recover_stale)
    );
    assert_eq!(recovery.branches.len(), 1);
    assert_eq!(recovery.branches[0].current_head, Some(c2));
    assert!(!recovery.branches[0].head_healthy);
    assert_eq!(recovery.branches[0].proposed_head, Some(c1));
    assert_eq!(recovery.proposed_last_good_checkpoint, Some(c1));
    // Head is untouched; loading the unhealthy head fails loudly.
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c2));
    assert_eq!(repo.load_checkpoint(c1).unwrap(), base);
    assert!(matches!(
        repo.load_checkpoint(c2),
        Err(PersistenceError::ObjectNotFound { digest }) if digest == missing_digest
    ));

    // Restore object and corrupt it instead: corrupt objects are reported too.
    let outcome = repo
        .cas()
        .put_raw(
            ObjectKind::CellPage,
            1,
            &s2.encode_sections()
                .unwrap()
                .into_iter()
                .find(|section| section.object_digest == missing_digest)
                .unwrap()
                .canonical_payload,
            3,
        )
        .unwrap();
    assert_eq!(outcome.digest, missing_digest);
    assert!(repo.verify_checkpoint(c2).unwrap().healthy);
    let original = fs::read(&missing_path).unwrap();
    let mut corrupt = original.clone();
    let last = corrupt.len() - 1;
    corrupt[last] ^= 0xff;
    corrupt[64 + (original.len() - 64) / 2] ^= 0x55;
    fs::write(&missing_path, &corrupt).unwrap();
    let health = repo.verify_checkpoint(c2).unwrap();
    assert!(!health.healthy);
    assert!(
        health
            .corrupt_objects
            .iter()
            .any(|c| c.digest == missing_digest)
    );
    let recovery = repo.recover().unwrap();
    assert!(!recovery.is_ok());
    assert!(
        recovery
            .corrupt_objects
            .iter()
            .any(|c| c.digest == missing_digest)
    );
    // Restore valid bytes and verify all healthy again.
    fs::write(&missing_path, &original).unwrap();
    assert!(repo.verify_checkpoint(c2).unwrap().healthy);
    assert!(
        repo.recover_with(&RecoveryOptions::at(now))
            .unwrap()
            .is_ok()
    );

    // An empty repository recovers cleanly.
    let empty_dir = TempDir::new().unwrap();
    let empty_repo = WorldRepository::open(empty_dir.path()).unwrap();
    let report = empty_repo.recover().unwrap();
    assert!(report.is_ok());
    assert!(report.branches.is_empty());
    assert_eq!(report.proposed_last_good_checkpoint, None);
}
