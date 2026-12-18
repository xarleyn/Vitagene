//! P3/P2 tests: `.vgs` catalog import/collision policies, checkpoint health
//! and delete protection, plus crash-injection boundaries.

use std::collections::BTreeSet;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use tempfile::TempDir;
use vitagene_persistence::{
    CheckpointFilter, CheckpointStatus, CommitRequest, GcOptions, ImportCollisionPolicy,
    ImportHeadPolicy, PersistenceError, RepoLimits, VgsImportOptions, WorldRepository, export_vgs,
    read_vgs_file,
};
use vitagene_protocol::vgs::{VGS_FOOTER_LEN, VGS_HEADER_LEN, VgsFooter, VgsIndex, VgsLimits};
use vitagene_protocol::{
    BranchId, CheckpointId, CheckpointReason, Digest, GenerationMetricsV1, JournalCursorV1,
    ManifestBuildParams, ObjectKind, V1_SCHEMA_VERSION, WorldSnapshot,
};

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

fn commit_manual(
    repo: &WorldRepository,
    snapshot: &WorldSnapshot,
    branch_id: BranchId,
    expected_head: Option<CheckpointId>,
    branch_name: Option<&str>,
) -> CheckpointId {
    let mut request = CommitRequest::manual(branch_id, expected_head, engine());
    if let Some(name) = branch_name {
        request = request.with_branch_name(name);
    }
    repo.commit_snapshot(snapshot, request).unwrap()
}

fn vgo_files(repo: &WorldRepository) -> usize {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("vgo") {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(&repo.cas().objects_dir(), &mut files);
    files.len()
}

fn export_roots(
    repo: &WorldRepository,
    roots: &[CheckpointId],
    output: &std::path::Path,
) -> Vec<u8> {
    export_vgs(repo, roots, output, &VgsLimits::default()).unwrap();
    fs::read(output).unwrap()
}

fn original_footer(bytes: &[u8]) -> VgsFooter {
    VgsFooter::decode(&bytes[bytes.len() - VGS_FOOTER_LEN..]).unwrap()
}

fn original_index(bytes: &[u8]) -> VgsIndex {
    let footer = original_footer(bytes);
    let start = footer.index_offset as usize;
    let end = start + footer.index_length as usize;
    VgsIndex::decode(&bytes[start..end], &VgsLimits::default()).unwrap()
}

fn wrap_with_index(valid: &[u8], index_bytes: &[u8]) -> Vec<u8> {
    let footer = original_footer(valid);
    let index_offset = footer.index_offset as usize;
    let mut out = Vec::new();
    out.extend_from_slice(&valid[..VGS_HEADER_LEN]);
    out.extend_from_slice(&valid[VGS_HEADER_LEN..index_offset]);
    out.extend_from_slice(index_bytes);
    let total_file_length = out.len() as u64 + VGS_FOOTER_LEN as u64;
    let index_digest = Digest::from_bytes(*blake3::hash(index_bytes).as_bytes());
    let new_footer = VgsFooter {
        index_offset: index_offset as u64,
        index_length: index_bytes.len() as u64,
        total_file_length,
        index_digest,
    };
    out.extend_from_slice(&new_footer.encode());
    out
}

#[test]
fn vgs_export_import_into_empty_repo_preserves_ids_state_and_head() {
    let dir_a = TempDir::new().unwrap();
    let repo_a = WorldRepository::open(dir_a.path()).unwrap();
    let base = fixture();
    let changed = variant(&base, 1);
    let c1 = commit_manual(&repo_a, &base, branch(1), None, Some("main"));
    let c2 = commit_manual(&repo_a, &changed, branch(1), Some(c1), None);

    let file = dir_a.path().join("world.vgs");
    let bytes = export_roots(&repo_a, &[c1, c2], &file);
    let validated = read_vgs_file(&file, &VgsLimits::default()).unwrap();
    let validated_objects = validated.objects.len();

    // Fresh repository B: default FailOnConflict is fine for an empty repo.
    let dir_b = TempDir::new().unwrap();
    let repo_b = WorldRepository::open(dir_b.path()).unwrap();
    let summary = repo_b
        .import_vgs(&file, &VgsImportOptions::default())
        .unwrap();
    assert_eq!(summary.world_id, base.world_config.world_id);
    assert_eq!(summary.root_count, 2);
    assert_eq!(summary.checkpoints_inserted, 2);
    assert_eq!(summary.checkpoints_skipped, 0);
    assert_eq!(summary.branches_created, 1);
    assert_eq!(summary.branches_head_updated, 0);
    assert_eq!(summary.objects_total, validated_objects);
    assert_eq!(summary.objects_created, validated_objects);
    assert_eq!(summary.container_bytes, bytes.len() as u64);
    let mut ids = summary.checkpoint_ids.clone();
    ids.sort();
    let mut expected_ids = vec![c1, c2];
    expected_ids.sort();
    assert_eq!(ids, expected_ids);

    // Checkpoint IDs, manifests, state hashes and loaded snapshots match.
    assert_eq!(repo_b.branch_head(branch(1)).unwrap(), Some(c2));
    let branches = repo_b.list_branches().unwrap();
    assert_eq!(branches.len(), 1);
    assert_eq!(branches[0].head_checkpoint, Some(c2));
    assert_eq!(branches[0].fork_checkpoint, Some(c2));
    assert!(branches[0].name.starts_with("imported-"));

    assert_eq!(repo_b.load_checkpoint(c1).unwrap(), base);
    assert_eq!(repo_b.load_checkpoint(c2).unwrap(), changed);
    assert_eq!(
        repo_b.load_manifest(c1).unwrap(),
        repo_a.load_manifest(c1).unwrap()
    );
    assert_eq!(
        repo_b.load_manifest(c2).unwrap(),
        repo_a.load_manifest(c2).unwrap()
    );
    assert_eq!(
        repo_b.load_manifest(c1).unwrap().state_hash,
        base.state_hash().unwrap()
    );
    let report = repo_b.verify(true).unwrap();
    assert!(report.is_ok(), "verify report: {report:?}");
    assert_eq!(report.checkpoints_checked, 2);

    // Reopen from disk to ensure durability.
    drop(repo_b);
    let reopened = WorldRepository::open(dir_b.path()).unwrap();
    assert_eq!(reopened.load_checkpoint(c2).unwrap(), changed);
    assert_eq!(reopened.branch_head(branch(1)).unwrap(), Some(c2));

    // Export a single root whose parent is outside the container: import into
    // fresh repo C preserves manifest parent but omits catalog FK when absent.
    let file_single = dir_a.path().join("c2-only.vgs");
    export_roots(&repo_a, &[c2], &file_single);
    let dir_c = TempDir::new().unwrap();
    let repo_c = WorldRepository::open(dir_c.path()).unwrap();
    let summary_c = repo_c
        .import_vgs(&file_single, &VgsImportOptions::default())
        .unwrap();
    assert_eq!(summary_c.checkpoints_inserted, 1);
    assert_eq!(repo_c.branch_head(branch(1)).unwrap(), Some(c2));
    assert_eq!(repo_c.load_checkpoint(c2).unwrap(), changed);
    assert_eq!(
        repo_c.load_manifest(c2).unwrap().parent_checkpoint_id,
        Some(c1)
    );
    let row = repo_c.catalog().checkpoint_row(c2).unwrap().unwrap();
    assert_eq!(row.parent_id, None);
    assert!(repo_c.verify(true).unwrap().is_ok());
}

#[test]
fn vgs_import_collision_policies_never_overwrite_head_without_intent() {
    let dir_a = TempDir::new().unwrap();
    let repo_a = WorldRepository::open(dir_a.path()).unwrap();
    let base = fixture();
    let changed = variant(&base, 1);
    let c1 = commit_manual(&repo_a, &base, branch(1), None, Some("main"));
    let c2 = commit_manual(&repo_a, &changed, branch(1), Some(c1), None);
    let file = dir_a.path().join("world.vgs");
    export_roots(&repo_a, &[c1, c2], &file);

    let skip = VgsImportOptions::new().with_collision_policy(ImportCollisionPolicy::SkipIdentical);

    // Import into empty B with SkipIdentical.
    let dir_b = TempDir::new().unwrap();
    let repo_b = WorldRepository::open(dir_b.path()).unwrap();
    let first = repo_b.import_vgs(&file, &skip).unwrap();
    assert_eq!(first.checkpoints_inserted, 2);
    assert_eq!(first.branches_created, 1);
    assert_eq!(repo_b.branch_head(branch(1)).unwrap(), Some(c2));

    // Advance B's head to a new local checkpoint c3.
    let local = variant(&base, 2);
    let c3 = repo_b
        .commit_snapshot(
            &local,
            CommitRequest::autosave(branch(1), Some(c2), engine()),
        )
        .unwrap();
    assert_eq!(repo_b.branch_head(branch(1)).unwrap(), Some(c3));

    let list_before: Vec<CheckpointId> = repo_b
        .list_checkpoints(&CheckpointFilter {
            include_pruned: true,
            ..Default::default()
        })
        .unwrap()
        .into_iter()
        .map(|summary| summary.id)
        .collect();
    let objects_before = vgo_files(&repo_b);

    // Default FailOnConflict rejects duplicate world/catalog with no mutation.
    let err = repo_b
        .import_vgs(&file, &VgsImportOptions::default())
        .unwrap_err();
    assert!(
        matches!(err, PersistenceError::ImportConflict(_)),
        "{err:?}"
    );
    assert_eq!(repo_b.branch_head(branch(1)).unwrap(), Some(c3));
    let list_after: Vec<CheckpointId> = repo_b
        .list_checkpoints(&CheckpointFilter {
            include_pruned: true,
            ..Default::default()
        })
        .unwrap()
        .into_iter()
        .map(|summary| summary.id)
        .collect();
    assert_eq!(list_after, list_before);
    assert_eq!(vgo_files(&repo_b), objects_before);

    // SkipIdentical + NeverOverwrite (default head policy): skips identical
    // checkpoints and leaves the local head c3 untouched.
    let reimport = repo_b.import_vgs(&file, &skip).unwrap();
    assert_eq!(reimport.checkpoints_inserted, 0);
    assert_eq!(reimport.checkpoints_skipped, 2);
    assert_eq!(reimport.branches_created, 0);
    assert_eq!(reimport.branches_head_updated, 0);
    assert_eq!(reimport.objects_created, 0);
    assert_eq!(repo_b.branch_head(branch(1)).unwrap(), Some(c3));
    assert_eq!(repo_b.load_checkpoint(c1).unwrap(), base);
    assert_eq!(repo_b.load_checkpoint(c2).unwrap(), changed);
    assert_eq!(repo_b.load_checkpoint(c3).unwrap(), local);

    // Explicit ReplaceHead updates the head to the imported root (c2); c3
    // remains a committed historical checkpoint.
    let replace = skip.clone().with_head_policy(ImportHeadPolicy::ReplaceHead);
    let reimport = repo_b.import_vgs(&file, &replace).unwrap();
    assert_eq!(reimport.checkpoints_skipped, 2);
    assert_eq!(reimport.branches_head_updated, 1);
    assert_eq!(repo_b.branch_head(branch(1)).unwrap(), Some(c2));
    assert_eq!(repo_b.load_checkpoint(c3).unwrap(), local);
    assert!(repo_b.verify(true).unwrap().is_ok());

    // Importing back into the source repository: SkipIdentical succeeds,
    // FailOnConflict rejects.
    let same_skip = repo_a.import_vgs(&file, &skip).unwrap();
    assert_eq!(same_skip.checkpoints_skipped, 2);
    assert_eq!(same_skip.branches_head_updated, 0);
    assert_eq!(repo_a.branch_head(branch(1)).unwrap(), Some(c2));
    assert!(matches!(
        repo_a.import_vgs(&file, &VgsImportOptions::default()),
        Err(PersistenceError::ImportConflict(_))
    ));

    // FillEmpty only moves an existing empty branch head.
    let dir_f = TempDir::new().unwrap();
    let repo_f = WorldRepository::open(dir_f.path()).unwrap();
    // Register the same world with a baseline local commit on branch 1.
    let _baseline = commit_manual(&repo_f, &base, branch(1), None, Some("main"));
    repo_f.create_branch(branch(9), "empty", None).unwrap();
    let foreign_branch_commit =
        commit_manual(&repo_a, &variant(&base, 30), branch(9), None, Some("side"));
    let side_file = dir_a.path().join("side.vgs");
    export_roots(&repo_a, &[foreign_branch_commit], &side_file);

    let never = repo_f
        .import_vgs(
            &side_file,
            &skip
                .clone()
                .with_head_policy(ImportHeadPolicy::NeverOverwrite),
        )
        .unwrap();
    assert_eq!(never.checkpoints_inserted, 1);
    assert_eq!(never.branches_head_updated, 0);
    assert_eq!(repo_f.branch_head(branch(9)).unwrap(), None);

    let fill = repo_f
        .import_vgs(
            &side_file,
            &skip.clone().with_head_policy(ImportHeadPolicy::FillEmpty),
        )
        .unwrap();
    assert_eq!(fill.checkpoints_inserted, 0);
    assert_eq!(fill.checkpoints_skipped, 1);
    assert_eq!(fill.branches_head_updated, 1);
    assert_eq!(
        repo_f.branch_head(branch(9)).unwrap(),
        Some(foreign_branch_commit)
    );
    assert_eq!(
        repo_f.load_checkpoint(foreign_branch_commit).unwrap(),
        variant(&base, 30)
    );
}

#[test]
fn vgs_import_rejects_corrupt_truncated_missing_dependency_without_catalog_mutation() {
    let dir_a = TempDir::new().unwrap();
    let repo_a = WorldRepository::open(dir_a.path()).unwrap();
    let base = fixture();
    let c1 = commit_manual(&repo_a, &base, branch(1), None, Some("main"));
    let file = dir_a.path().join("valid.vgs");
    let valid = export_roots(&repo_a, &[c1], &file);

    // Target repository with an existing baseline commit.
    let dir_b = TempDir::new().unwrap();
    let repo_b = WorldRepository::open(dir_b.path()).unwrap();
    let baseline = commit_manual(&repo_b, &base, branch(1), None, Some("main"));
    let before_ids: Vec<CheckpointId> = repo_b
        .list_checkpoints(&CheckpointFilter {
            include_pruned: true,
            ..Default::default()
        })
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    let before_objects = vgo_files(&repo_b);
    let before_branches = repo_b.list_branches().unwrap();

    let assert_unchanged = || {
        assert_eq!(repo_b.branch_head(branch(1)).unwrap(), Some(baseline));
        let ids: Vec<CheckpointId> = repo_b
            .list_checkpoints(&CheckpointFilter {
                include_pruned: true,
                ..Default::default()
            })
            .unwrap()
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(ids, before_ids);
        assert_eq!(vgo_files(&repo_b), before_objects);
        assert_eq!(repo_b.list_branches().unwrap(), before_branches);
        assert_eq!(repo_b.load_checkpoint(baseline).unwrap(), base);
        assert!(repo_b.verify(true).unwrap().is_ok());
    };

    // Truncated container.
    let truncated = &valid[..valid.len() - 10];
    assert!(
        repo_b
            .import_vgs_bytes(truncated, &VgsImportOptions::default())
            .is_err()
    );
    assert_unchanged();

    // Corrupt compressed payload inside the first record.
    let index = original_index(&valid);
    let first = index.entries[0];
    let mut corrupt = valid.clone();
    corrupt[first.offset as usize + 70] ^= 0xff;
    assert!(
        repo_b
            .import_vgs_bytes(&corrupt, &VgsImportOptions::default())
            .is_err()
    );
    assert_unchanged();

    // Missing dependency: remove a non-root entry from the index and rewrap.
    let mut missing = original_index(&valid);
    let root = c1.to_digest();
    let removed_idx = missing
        .entries
        .iter()
        .position(|entry| entry.digest != root)
        .unwrap();
    let removed = missing.entries.remove(removed_idx);
    assert_ne!(removed.digest, root);
    let missing_index = missing.encode(&VgsLimits::default()).unwrap();
    let missing_bytes = wrap_with_index(&valid, &missing_index);
    assert!(
        repo_b
            .import_vgs_bytes(&missing_bytes, &VgsImportOptions::default())
            .is_err()
    );
    assert_unchanged();

    // Limit rejection.
    let tiny = VgsImportOptions::default().with_limits(VgsLimits {
        max_container_bytes: 16,
        ..VgsLimits::default()
    });
    assert!(matches!(
        repo_b.import_vgs_bytes(&valid, &tiny),
        Err(PersistenceError::SizeLimitExceeded { .. })
    ));
    assert_unchanged();

    // Sanity: the valid container can be imported explicitly with SkipIdentical
    // into a non-empty repo sharing the world.
    let imported = repo_b
        .import_vgs_bytes(
            &valid,
            &VgsImportOptions::new().with_collision_policy(ImportCollisionPolicy::SkipIdentical),
        )
        .unwrap();
    // The baseline checkpoint has the same id as the imported root, so the
    // duplicate is skipped and nothing changes.
    assert_eq!(imported.checkpoints_skipped, 1);
    assert_eq!(imported.checkpoints_inserted, 0);
    assert_unchanged();
}

#[test]
fn vgs_import_quota_rejection_leaves_repository_untouched() {
    let dir_a = TempDir::new().unwrap();
    let repo_a = WorldRepository::open(dir_a.path()).unwrap();
    let base = fixture();
    let c1 = commit_manual(&repo_a, &base, branch(1), None, Some("main"));
    let file = dir_a.path().join("valid.vgs");
    export_roots(&repo_a, &[c1], &file);

    let dir_b = TempDir::new().unwrap();
    let repo_b = WorldRepository::open(dir_b.path()).unwrap();
    repo_b
        .set_repo_limits(RepoLimits {
            soft_quota_bytes: 1,
            hard_quota_bytes: 1,
        })
        .unwrap();
    let err = repo_b
        .import_vgs(&file, &VgsImportOptions::default())
        .unwrap_err();
    assert!(matches!(
        err,
        PersistenceError::QuotaExceeded { kind: "hard", .. }
    ));
    assert_eq!(repo_b.catalog().world_id().unwrap(), None);
    assert!(repo_b.list_branches().unwrap().is_empty());
    assert!(
        repo_b
            .list_checkpoints(&CheckpointFilter {
                include_pruned: true,
                ..Default::default()
            })
            .unwrap()
            .is_empty()
    );
    assert_eq!(vgo_files(&repo_b), 0, "staged objects must be rolled back");

    // With adequate quota the same container imports successfully.
    repo_b.set_repo_limits(RepoLimits::default()).unwrap();
    let summary = repo_b
        .import_vgs(&file, &VgsImportOptions::default())
        .unwrap();
    assert_eq!(summary.checkpoints_inserted, 1);
    assert_eq!(repo_b.branch_head(branch(1)).unwrap(), Some(c1));
    assert_eq!(repo_b.load_checkpoint(c1).unwrap(), base);
    assert!(repo_b.verify(true).unwrap().is_ok());
}

#[test]
fn delete_checkpoint_protections_health_and_gc_of_pruned_objects() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = fixture();
    let s1 = variant(&base, 1);
    let s2 = variant(&base, 2);
    let s3 = variant(&base, 3);
    let s4 = variant(&base, 4);

    let c1 = commit_manual(&repo, &base, branch(1), None, Some("main"));
    let c2 = repo
        .commit_snapshot(&s1, CommitRequest::autosave(branch(1), Some(c1), engine()))
        .unwrap();
    let c3 = repo
        .commit_snapshot(&s2, CommitRequest::autosave(branch(1), Some(c2), engine()))
        .unwrap();

    // Branch head is protected.
    assert!(matches!(
        repo.delete_checkpoint(c3),
        Err(PersistenceError::CheckpointProtected { id, .. }) if id == c3
    ));
    // Pinned checkpoint is protected.
    assert!(matches!(
        repo.delete_checkpoint(c1),
        Err(PersistenceError::CheckpointProtected { id, .. }) if id == c1
    ));
    // Fork checkpoint and fork branch head are protected.
    repo.create_branch(branch(2), "fork", Some(c2)).unwrap();
    assert!(matches!(
        repo.delete_checkpoint(c2),
        Err(PersistenceError::CheckpointProtected { id, .. }) if id == c2
    ));
    let fork_head = repo
        .commit_snapshot(&s3, CommitRequest::autosave(branch(2), Some(c2), engine()))
        .unwrap();
    // c2 is now a non-head fork root of branch 2: still protected.
    assert!(matches!(
        repo.delete_checkpoint(c2),
        Err(PersistenceError::CheckpointProtected { id, .. }) if id == c2
    ));
    assert_eq!(repo.branch_head(branch(2)).unwrap(), Some(fork_head));

    // Move branch 1 head; c3 becomes an unprotected non-head checkpoint.
    let c5 = repo
        .commit_snapshot(&s4, CommitRequest::autosave(branch(1), Some(c3), engine()))
        .unwrap();
    repo.delete_checkpoint(c3).unwrap();
    let health = repo.verify_checkpoint(c3).unwrap();
    assert_eq!(health.status, CheckpointStatus::Pruned);
    assert!(!health.healthy);
    assert!(health.issues.iter().any(|issue| issue.contains("pruned")));
    assert!(matches!(
        repo.load_checkpoint(c3),
        Err(PersistenceError::CheckpointPruned { id }) if id == c3
    ));
    assert!(matches!(
        repo.delete_checkpoint(c3),
        Err(PersistenceError::CheckpointPruned { id }) if id == c3
    ));
    assert!(matches!(
        repo.delete_checkpoint(CheckpointId::from_bytes([0x11; 32])),
        Err(PersistenceError::CheckpointNotFound { .. })
    ));
    assert!(matches!(
        repo.delete_checkpoint(c5),
        Err(PersistenceError::CheckpointProtected { id, .. }) if id == c5
    ));

    // Healthy checkpoints report complete verified closures.
    let health = repo.verify_checkpoint(c5).unwrap();
    assert!(health.healthy, "health: {health:?}");
    assert!(health.manifest_present);
    assert!(health.manifest_valid);
    assert!(health.objects_total > 1);
    assert_eq!(health.objects_ok, health.objects_total);
    assert!(health.missing_objects.is_empty());
    assert!(health.corrupt_objects.is_empty());
    assert!(health.issues.is_empty());
    assert!(repo.verify_checkpoint(c1).unwrap().healthy);
    assert!(repo.verify_checkpoint(fork_head).unwrap().healthy);

    // GC sweeps c3's now-unreferenced objects; verify skips pruned rows.
    let now = unix_now();
    let gc_report = repo.gc_apply(&GcOptions::immediate(now)).unwrap();
    assert!(!gc_report.swept_objects.is_empty());
    assert!(!repo.cas().object_path(&c3.to_digest()).is_file());
    assert!(repo.verify(true).unwrap().is_ok());
    assert_eq!(repo.load_checkpoint(c5).unwrap(), s4);
    assert_eq!(repo.load_checkpoint(fork_head).unwrap(), s3);

    // Corrupt a unique section object of c5: health reports it loudly.
    let c5_sections = s4.encode_sections().unwrap();
    let target = c5_sections
        .iter()
        .find(|section| {
            section.kind == ObjectKind::CellPage && section.logical_key == 0u64.to_le_bytes()
        })
        .unwrap()
        .object_digest;
    let target_path = repo.cas().object_path(&target);
    let original = fs::read(&target_path).unwrap();
    let mut corrupt = original.clone();
    let last = corrupt.len() - 1;
    corrupt[last] ^= 0xff;
    corrupt[64 + (original.len() - 64) / 2] ^= 0x55;
    fs::write(&target_path, &corrupt).unwrap();
    let health = repo.verify_checkpoint(c5).unwrap();
    assert!(!health.healthy);
    assert!(health.manifest_present);
    assert!(health.manifest_valid);
    assert!(health.corrupt_objects.iter().any(|c| c.digest == target));
    assert!(matches!(
        repo.load_checkpoint(c5),
        Err(PersistenceError::CorruptObject { .. })
    ));
    assert!(!repo.verify(true).unwrap().is_ok());
    fs::write(&target_path, &original).unwrap();
    assert!(repo.verify_checkpoint(c5).unwrap().healthy);

    // Missing manifest object is reported distinctly.
    let manifest_path = repo.cas().object_path(&c5.to_digest());
    let manifest_bytes = fs::read(&manifest_path).unwrap();
    fs::remove_file(&manifest_path).unwrap();
    let health = repo.verify_checkpoint(c5).unwrap();
    assert!(!health.healthy);
    assert!(!health.manifest_present);
    assert!(!health.manifest_valid);
    assert!(health.missing_objects.contains(&c5.to_digest()));
    fs::write(&manifest_path, &manifest_bytes).unwrap();
    assert!(repo.verify_checkpoint(c5).unwrap().healthy);
    assert!(repo.verify(true).unwrap().is_ok());
}

#[test]
fn crash_injection_before_and_after_publish_and_catalog_commit() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let base = fixture();
    let c1 = commit_manual(&repo, &base, branch(1), None, Some("main"));
    assert!(repo.verify_checkpoint(c1).unwrap().healthy);

    // 1. Failure before catalog commit (hard quota): objects published then
    // rolled back; previous head stays readable.
    let usage_before = repo.storage_usage().unwrap();
    repo.set_repo_limits(RepoLimits {
        soft_quota_bytes: 1,
        hard_quota_bytes: usage_before.physical_bytes,
    })
    .unwrap();
    let err = repo
        .commit_snapshot(
            &variant(&base, 10),
            CommitRequest::manual(branch(1), Some(c1), engine()),
        )
        .unwrap_err();
    assert!(matches!(
        err,
        PersistenceError::QuotaExceeded { kind: "hard", .. }
    ));
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c1));
    assert_eq!(repo.load_checkpoint(c1).unwrap(), base);
    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter::default())
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        repo.storage_usage().unwrap().object_count,
        usage_before.object_count
    );
    repo.set_repo_limits(RepoLimits::default()).unwrap();

    // 2. Crash after section objects published, before manifest/catalog.
    let s2 = variant(&base, 20);
    let sections = s2.encode_sections().unwrap();
    let mut orphan_section_digests = BTreeSet::new();
    for section in &sections {
        let outcome = repo
            .cas()
            .put_raw(
                section.kind,
                section.schema_version,
                &section.canonical_payload,
                3,
            )
            .unwrap();
        assert_eq!(outcome.digest, section.object_digest);
        if outcome.created {
            orphan_section_digests.insert(outcome.digest);
        }
    }
    assert!(!orphan_section_digests.is_empty());
    for digest in &orphan_section_digests {
        assert!(repo.cas().object_path(digest).is_file());
    }
    drop(repo);
    let repo = WorldRepository::open(dir.path()).unwrap();
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c1));
    assert_eq!(repo.load_checkpoint(c1).unwrap(), base);
    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter::default())
            .unwrap()
            .len(),
        1
    );
    assert!(repo.verify(true).unwrap().is_ok());
    // Orphan section objects are swept after grace.
    let swept = repo.gc_apply(&GcOptions::immediate(unix_now())).unwrap();
    for digest in &orphan_section_digests {
        assert!(swept.swept_objects.contains(digest));
        assert!(!repo.cas().object_path(digest).is_file());
    }
    assert_eq!(repo.load_checkpoint(c1).unwrap(), base);

    // 3. Crash after manifest published, before catalog transaction.
    let s3 = variant(&base, 30);
    let sections = s3.encode_sections().unwrap();
    for section in &sections {
        let outcome = repo
            .cas()
            .put_raw(
                section.kind,
                section.schema_version,
                &section.canonical_payload,
                3,
            )
            .unwrap();
        assert_eq!(outcome.digest, section.object_digest);
    }
    let manifest = s3
        .build_manifest(
            &sections,
            ManifestBuildParams {
                branch_id: branch(1),
                reasons: vec![CheckpointReason::Autosave],
                parent_checkpoint_id: Some(c1),
                engine_build_id: engine().to_owned(),
                generation_metrics: GenerationMetricsV1::default(),
                journal_cursor: JournalCursorV1::default(),
            },
        )
        .unwrap();
    let manifest_payload = manifest.encode_payload().unwrap();
    let manifest_outcome = repo
        .cas()
        .put_raw(
            ObjectKind::Manifest,
            V1_SCHEMA_VERSION,
            &manifest_payload,
            3,
        )
        .unwrap();
    let crash_id = CheckpointId::from_digest(manifest_outcome.digest);
    assert_eq!(manifest.checkpoint_id().unwrap(), crash_id);
    assert!(repo.cas().object_path(&crash_id.to_digest()).is_file());

    drop(repo);
    let repo = WorldRepository::open(dir.path()).unwrap();
    // The unpublished checkpoint is not silently available in the catalog.
    assert!(repo.catalog().checkpoint_row(crash_id).unwrap().is_none());
    assert!(matches!(
        repo.load_checkpoint(crash_id),
        Err(PersistenceError::CheckpointNotFound { id }) if id == crash_id
    ));
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c1));
    assert_eq!(repo.load_checkpoint(c1).unwrap(), base);
    assert!(repo.verify(true).unwrap().is_ok());
    assert!(repo.verify_checkpoint(c1).unwrap().healthy);
    let swept = repo.gc_apply(&GcOptions::immediate(unix_now())).unwrap();
    assert!(swept.swept_objects.contains(&crash_id.to_digest()));
    assert!(!repo.cas().object_path(&crash_id.to_digest()).is_file());
    assert_eq!(repo.load_checkpoint(c1).unwrap(), base);

    // 4. Catalog transaction rejected (stale head): previous committed head
    // remains readable and readable history is consistent.
    let c2_snapshot = variant(&base, 40);
    let c2 = repo
        .commit_snapshot(
            &c2_snapshot,
            CommitRequest::autosave(branch(1), Some(c1), engine()),
        )
        .unwrap();
    let stale_snapshot = variant(&base, 50);
    let err = repo
        .commit_snapshot(
            &stale_snapshot,
            CommitRequest::manual(branch(1), Some(c1), engine()),
        )
        .unwrap_err();
    assert!(matches!(err, PersistenceError::StaleHead { .. }));
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c2));
    assert_eq!(repo.load_checkpoint(c2).unwrap(), c2_snapshot);
    assert_eq!(repo.load_checkpoint(c1).unwrap(), base);
    assert_eq!(
        repo.list_checkpoints(&CheckpointFilter::default())
            .unwrap()
            .len(),
        2
    );
    assert!(repo.verify(true).unwrap().is_ok());
    // Objects published for the rejected stale commit are GC candidates.
    let rejected_unique = cell_page_digest_of(&stale_snapshot);
    if repo.cas().object_exists(&rejected_unique) {
        let swept = repo.gc_apply(&GcOptions::immediate(unix_now())).unwrap();
        assert!(swept.swept_objects.contains(&rejected_unique));
    }
    assert_eq!(repo.load_checkpoint(c2).unwrap(), c2_snapshot);

    // 5. Failure leaves previous committed checkpoint readable after reopen.
    drop(repo);
    let reopened = WorldRepository::open(dir.path()).unwrap();
    assert_eq!(reopened.branch_head(branch(1)).unwrap(), Some(c2));
    assert_eq!(reopened.load_checkpoint(c2).unwrap(), c2_snapshot);
    assert!(reopened.verify(true).unwrap().is_ok());
}

fn cell_page_digest_of(snapshot: &WorldSnapshot) -> Digest {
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
