//! Offline fsck/rebuild tests: damaged catalog rows, missing/corrupt catalog,
//! explicit head repair, dry-run no-mutation, idempotent apply and CAS
//! corruption preservation.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use tempfile::TempDir;
use vitagene_persistence::{
    CATALOG_FILENAME, CommitRequest, FsckOptions, WorldRepository, fsck_repository,
};
use vitagene_protocol::{BranchId, CheckpointId, ObjectKind, WorldSnapshot, WorldSnapshotV2};

fn branch(id: u128) -> BranchId {
    BranchId::from_u128(id)
}

fn variant(base: &WorldSnapshot, delta: i64) -> WorldSnapshot {
    let mut next = base.clone();
    next.cell_pages[0].energy_q16_16[0] += delta as i32;
    next.scheduler.tick = base.scheduler.tick + delta.max(0) as u64;
    next
}

fn snapshot_tree(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, current: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let Ok(entries) = fs::read_dir(current) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let key = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
                out.insert(key, fs::read(&path).unwrap_or_default());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn commit_repo(repo: &WorldRepository) -> (CheckpointId, CheckpointId, CheckpointId) {
    let base = WorldSnapshot::fixture_v1();
    let s1 = variant(&base, 1);
    let s2 = variant(&base, 2);
    let s3 = variant(&base, 3);
    let c1 = repo
        .commit_snapshot(
            &s1,
            CommitRequest::manual(branch(1), None, "fsck-test")
                .with_branch_name("main")
                .with_created_at_unix(100)
                .with_tags(vec!["keep".to_owned()]),
        )
        .unwrap();
    let c2 = repo
        .commit_snapshot(
            &s2,
            CommitRequest::manual(branch(1), Some(c1), "fsck-test").with_created_at_unix(200),
        )
        .unwrap();
    let c3 = repo
        .commit_snapshot(
            &s3,
            CommitRequest::manual(branch(2), None, "fsck-test")
                .with_branch_name("fork")
                .with_created_at_unix(300),
        )
        .unwrap();
    // Also include one v2 checkpoint to ensure rebuild covers both schemas.
    let mut v2 = WorldSnapshotV2::fixture_v2();
    v2.world_config.world_id = base.world_config.world_id;
    v2.scheduler.tick = 99;
    let _c4 = repo
        .commit_snapshot_v2(
            &v2,
            CommitRequest::manual(branch(3), None, "fsck-test")
                .with_branch_name("v2")
                .with_created_at_unix(400),
        )
        .unwrap();
    (c1, c2, c3)
}

#[test]
fn fsck_healthy_repo_is_clean_and_idempotent() {
    let dir = TempDir::new().unwrap();
    let (c1, c2, _c3) = {
        let repo = WorldRepository::open(dir.path()).unwrap();
        commit_repo(&repo)
    };
    let inspect = fsck_repository(dir.path(), &FsckOptions::inspect()).unwrap();
    assert!(inspect.is_ok(), "inspect: {inspect:?}");
    assert!(inspect.issues.is_empty());
    assert!(inspect.actions.is_empty());
    assert!(!inspect.applied);
    assert_eq!(inspect.manifests_valid, 4);
    assert_eq!(inspect.checkpoints_expected, 4);

    let repair = fsck_repository(dir.path(), &FsckOptions::repair()).unwrap();
    assert!(repair.is_ok(), "repair: {repair:?}");
    assert!(repair.applied);
    assert!(repair.actions.is_empty());
    assert_eq!(repair.remaining_issues, Vec::new());

    let again = fsck_repository(dir.path(), &FsckOptions::repair()).unwrap();
    assert!(again.is_ok());
    assert!(again.actions.is_empty());
    let repo = WorldRepository::open(dir.path()).unwrap();
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c2));
    assert!(repo.verify(true).unwrap().is_ok());
    assert_eq!(repo.list_tags(c1).unwrap(), vec!["keep".to_owned()]);
}

#[test]
fn fsck_rebuilds_damaged_catalog_rows_and_heads_only_with_explicit_flag() {
    let dir = TempDir::new().unwrap();
    let (c1, c2, c3) = {
        let repo = WorldRepository::open(dir.path()).unwrap();
        commit_repo(&repo)
    };
    {
        let conn = Connection::open(dir.path().join(CATALOG_FILENAME)).unwrap();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute_batch(
            "DELETE FROM checkpoint_objects;
             DELETE FROM checkpoints;
             DELETE FROM branches;
             DELETE FROM objects;
             DELETE FROM worlds;",
        )
        .unwrap();
    }

    // Dry-run preview must not mutate any bytes.
    let before = snapshot_tree(dir.path());
    let preview = fsck_repository(
        dir.path(),
        &FsckOptions::repair_dry_run().with_repair_heads(true),
    )
    .unwrap();
    assert!(!preview.applied);
    assert!(!preview.is_ok());
    assert!(!preview.issues.is_empty());
    assert!(!preview.actions.is_empty());
    assert_eq!(preview.remaining_issues, preview.issues);
    let after_preview = snapshot_tree(dir.path());
    let added: Vec<_> = after_preview
        .keys()
        .filter(|key| !before.contains_key(*key))
        .collect();
    let removed: Vec<_> = before
        .keys()
        .filter(|key| !after_preview.contains_key(*key))
        .collect();
    assert!(
        added.is_empty() && removed.is_empty(),
        "dry-run changed file list: added={added:?} removed={removed:?}"
    );
    for (path, bytes) in &before {
        assert_eq!(
            after_preview.get(path),
            Some(bytes),
            "dry-run mutated {}",
            path.display()
        );
    }

    // Apply without --repair-head: metadata rebuilt, branch heads left empty.
    let no_head = fsck_repository(dir.path(), &FsckOptions::repair()).unwrap();
    assert!(no_head.applied);
    assert!(!no_head.is_ok(), "head issue must remain without flag");
    assert!(
        no_head
            .remaining_issues
            .iter()
            .any(|issue| issue.code == "branch_head_missing"),
        "remaining: {:?}",
        no_head.remaining_issues
    );
    let repo = WorldRepository::open(dir.path()).unwrap();
    assert!(repo.verify(true).unwrap().is_ok());
    assert_eq!(
        repo.load_checkpoint(c1).unwrap(),
        variant(&WorldSnapshot::fixture_v1(), 1)
    );
    assert_eq!(repo.branch_head(branch(1)).unwrap(), None);
    drop(repo);

    // Explicit --repair-head repairs heads to newest healthy checkpoint.
    let with_head =
        fsck_repository(dir.path(), &FsckOptions::repair().with_repair_heads(true)).unwrap();
    assert!(with_head.applied);
    assert!(
        with_head.is_ok(),
        "explicit head repair should resolve issues: {with_head:?}"
    );
    assert!(with_head.remaining_issues.is_empty());
    let repo = WorldRepository::open(dir.path()).unwrap();
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c2));
    assert_eq!(repo.branch_head(branch(2)).unwrap(), Some(c3));
    assert!(repo.verify(true).unwrap().is_ok());
    drop(repo);

    // Idempotent: second repair has no actions and no issues.
    let again =
        fsck_repository(dir.path(), &FsckOptions::repair().with_repair_heads(true)).unwrap();
    assert!(again.is_ok());
    assert!(again.actions.is_empty(), "actions: {:?}", again.actions);
    assert!(again.issues.is_empty());
}

#[test]
fn fsck_repairs_dangling_head_only_with_flag_and_dry_run_is_read_only() {
    let dir = TempDir::new().unwrap();
    let (_c1, c2, _c3) = {
        let repo = WorldRepository::open(dir.path()).unwrap();
        commit_repo(&repo)
    };
    let bogus = CheckpointId::from_bytes([0xab; 32]);
    {
        let conn = Connection::open(dir.path().join(CATALOG_FILENAME)).unwrap();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute(
            "UPDATE branches SET head_checkpoint = ?1 WHERE id = ?2",
            rusqlite::params![bogus.as_bytes().to_vec(), branch(1).as_bytes().to_vec()],
        )
        .unwrap();
    }
    let inspect = fsck_repository(dir.path(), &FsckOptions::inspect()).unwrap();
    assert!(!inspect.is_ok());
    assert!(
        inspect
            .issues
            .iter()
            .any(|issue| issue.code == "branch_head_missing_checkpoint"),
        "issues: {:?}",
        inspect.issues
    );

    let before = snapshot_tree(dir.path());
    let preview = fsck_repository(
        dir.path(),
        &FsckOptions::repair_dry_run().with_repair_heads(true),
    )
    .unwrap();
    assert!(!preview.applied);
    assert!(
        preview
            .actions
            .iter()
            .any(|action| action.code == "set_branch_head"),
        "actions: {:?}",
        preview.actions
    );
    assert_eq!(snapshot_tree(dir.path()), before);

    let repaired =
        fsck_repository(dir.path(), &FsckOptions::repair().with_repair_heads(true)).unwrap();
    assert!(repaired.is_ok(), "repaired: {repaired:?}");
    let repo = WorldRepository::open(dir.path()).unwrap();
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c2));
}

#[test]
fn fsck_reports_cas_corruption_without_erasing_it() {
    let dir = TempDir::new().unwrap();
    let c1 = {
        let repo = WorldRepository::open(dir.path()).unwrap();
        let snapshot = WorldSnapshot::fixture_v1();
        repo.commit_snapshot(
            &snapshot,
            CommitRequest::manual(branch(1), None, "fsck-test").with_branch_name("main"),
        )
        .unwrap()
    };
    let manifest = {
        let repo = WorldRepository::open(dir.path()).unwrap();
        repo.load_manifest(c1).unwrap()
    };
    let desc = manifest
        .sections
        .iter()
        .find(|desc| desc.kind == ObjectKind::CellPage.as_u16())
        .unwrap();
    let digest = desc.object_digest;
    let path = {
        let repo = WorldRepository::open(dir.path()).unwrap();
        repo.cas().object_path(&digest)
    };
    let original = fs::read(&path).unwrap();
    let mut corrupt = original.clone();
    let last = corrupt.len() - 1;
    corrupt[last] ^= 0xff;
    corrupt[64 + (original.len() - 64) / 2] ^= 0x55;
    fs::write(&path, &corrupt).unwrap();

    let inspect = fsck_repository(dir.path(), &FsckOptions::inspect()).unwrap();
    assert!(!inspect.is_ok());
    assert!(
        inspect.issues.iter().any(|issue| {
            issue.target == digest.to_hex()
                && (issue.code == "section_object_corrupt" || issue.code == "cas_object_corrupt")
        }),
        "issues: {:?}",
        inspect.issues
    );
    assert!(inspect.issues.iter().any(|issue| !issue.repairable));

    let repair =
        fsck_repository(dir.path(), &FsckOptions::repair().with_repair_heads(true)).unwrap();
    assert!(repair.applied);
    assert!(!repair.is_ok(), "CAS corruption must remain reported");
    assert_eq!(
        fs::read(&path).unwrap(),
        corrupt,
        "fsck must never erase or overwrite corrupt CAS objects"
    );
    // Non-corrupt metadata is still healthy enough to load from intact copy.
    fs::write(&path, &original).unwrap();
    let again = fsck_repository(dir.path(), &FsckOptions::inspect()).unwrap();
    assert!(again.is_ok(), "restored object should verify: {again:?}");
}

#[test]
fn fsck_rebuilds_missing_and_corrupt_catalog_from_cas_and_quarantines_garbage() {
    // 1. Missing catalog file.
    let dir = TempDir::new().unwrap();
    let (c1, c2, _c3) = {
        let repo = WorldRepository::open(dir.path()).unwrap();
        commit_repo(&repo)
    };
    for name in [CATALOG_FILENAME, "catalog.sqlite-wal", "catalog.sqlite-shm"] {
        let path = dir.path().join(name);
        if path.exists() {
            fs::remove_file(&path).unwrap();
        }
    }
    let before = snapshot_tree(dir.path());
    let dry = fsck_repository(
        dir.path(),
        &FsckOptions::repair_dry_run().with_repair_heads(true),
    )
    .unwrap();
    assert!(!dry.applied);
    assert!(
        dry.issues
            .iter()
            .any(|issue| issue.code == "catalog_missing"),
        "issues: {:?}",
        dry.issues
    );
    assert!(
        dry.actions
            .iter()
            .any(|action| action.code == "create_catalog"),
        "actions: {:?}",
        dry.actions
    );
    assert_eq!(snapshot_tree(dir.path()), before, "dry-run created files");
    assert!(!dir.path().join(CATALOG_FILENAME).exists());

    let repaired =
        fsck_repository(dir.path(), &FsckOptions::repair().with_repair_heads(true)).unwrap();
    assert!(repaired.applied, "report: {repaired:?}");
    assert!(repaired.is_ok(), "report: {repaired:?}");
    assert!(dir.path().join(CATALOG_FILENAME).is_file());
    let repo = WorldRepository::open(dir.path()).unwrap();
    assert!(repo.verify(true).unwrap().is_ok());
    assert_eq!(
        repo.load_checkpoint(c1).unwrap(),
        variant(&WorldSnapshot::fixture_v1(), 1)
    );
    assert_eq!(repo.branch_head(branch(1)).unwrap(), Some(c2));
    drop(repo);

    // 2. Corrupt (garbage) catalog file is quarantined, not silently destroyed.
    let dir2 = TempDir::new().unwrap();
    {
        let repo = WorldRepository::open(dir2.path()).unwrap();
        commit_repo(&repo);
    }
    for name in [CATALOG_FILENAME, "catalog.sqlite-wal", "catalog.sqlite-shm"] {
        let path = dir2.path().join(name);
        if path.exists() {
            fs::remove_file(&path).unwrap();
        }
    }
    fs::write(dir2.path().join(CATALOG_FILENAME), b"not a sqlite database").unwrap();
    let dry2 = fsck_repository(
        dir2.path(),
        &FsckOptions::repair_dry_run().with_repair_heads(true),
    )
    .unwrap();
    assert!(!dry2.applied);
    assert!(
        dry2.issues
            .iter()
            .any(|issue| issue.code == "catalog_corrupt"),
        "issues: {:?}",
        dry2.issues
    );
    assert_eq!(
        fs::read(dir2.path().join(CATALOG_FILENAME)).unwrap(),
        b"not a sqlite database"
    );
    let repaired2 =
        fsck_repository(dir2.path(), &FsckOptions::repair().with_repair_heads(true)).unwrap();
    assert!(repaired2.applied);
    assert!(repaired2.is_ok(), "report: {repaired2:?}");
    let quarantined = repaired2
        .quarantined_catalog
        .expect("corrupt catalog must be quarantined");
    assert!(quarantined.is_file());
    assert_eq!(fs::read(&quarantined).unwrap(), b"not a sqlite database");
    let repo2 = WorldRepository::open(dir2.path()).unwrap();
    assert!(repo2.verify(true).unwrap().is_ok());
}
