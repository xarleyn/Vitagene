//! End-to-end CLI tests for the offline store maintenance commands.

use std::fs;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;
use vitagene_persistence::{
    CATALOG_FILENAME, CommitRequest, ResearchArtifact, ResearchArtifactStore, ResearchJob,
    SidecarContext, WorldRepository, catalog::Catalog,
};
use vitagene_protocol::dto::{
    CellPageV1, EvolutionStateV1, GenomeV1, PhysicsStateV1, RngStateV1, RngStreamV1,
    SchedulerStateV1, VmPageV1,
};
use vitagene_protocol::{
    BranchId, CheckpointId, Digest, ObjectKind, V1_SCHEMA_VERSION, WorldId, WorldSnapshot,
    WorldSnapshotV2, compute_content_digest,
};

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_vitagene-headless"))
}

fn run(args: &[&str]) -> Output {
    binary().args(args).output().expect("run headless binary")
}

fn run_ok(args: &[&str]) -> Output {
    let output = run(args);
    assert!(
        output.status.success(),
        "command failed ({:?})\nargs: {args:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn run_json(args: &[&str]) -> Value {
    let output = run_ok(args);
    let text = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&text).unwrap_or_else(|error| {
        panic!("invalid JSON output: {error}\nargs: {args:?}\nstdout:\n{text}")
    })
}

fn run_fail(args: &[&str], expected_code: i32) -> Output {
    let output = run(args);
    assert_eq!(
        output.status.code(),
        Some(expected_code),
        "unexpected exit code for {args:?}\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn branch(id: u128) -> BranchId {
    BranchId::from_u128(id)
}

fn variant(base: &WorldSnapshot, delta: i64) -> WorldSnapshot {
    let mut next = base.clone();
    next.cell_pages[0].energy_q16_16[0] += delta as i32;
    next.scheduler.tick = base.scheduler.tick + delta.max(0) as u64;
    next
}

fn v2_variant(base: &WorldSnapshotV2, tick: u64) -> WorldSnapshotV2 {
    let mut next = base.clone();
    next.scheduler.tick = tick;
    next.scheduler.sim_time_q32_32 = tick as i64 * 65_536;
    next
}

struct RepoFixture {
    _temp: TempDir,
    dir: std::path::PathBuf,
    c1: CheckpointId,
    c2: CheckpointId,
    world_id: WorldId,
}

fn commit_fixture_repo(temp: TempDir, dir: std::path::PathBuf) -> RepoFixture {
    let repo = WorldRepository::open(&dir).unwrap();
    let base = WorldSnapshot::fixture_v1();
    let world_id = base.world_config.world_id;
    let s1 = variant(&base, 1);
    let s2 = variant(&base, 2);
    let s3 = variant(&base, 3);
    let c1 = repo
        .commit_snapshot(
            &s1,
            CommitRequest::manual(branch(1), None, "cli-test")
                .with_branch_name("main")
                .with_created_at_unix(100)
                .with_pinned(true)
                .with_tags(vec!["milestone".to_owned()])
                .with_reasons(vec![vitagene_protocol::CheckpointReason::Milestone]),
        )
        .unwrap();
    let c2 = repo
        .commit_snapshot(
            &s2,
            CommitRequest::autosave(branch(1), Some(c1), "cli-test").with_created_at_unix(200),
        )
        .unwrap();
    let _c3 = repo
        .commit_snapshot(
            &s3,
            CommitRequest::manual(branch(2), None, "cli-test")
                .with_branch_name("fork")
                .with_created_at_unix(300),
        )
        .unwrap();
    let mut v2 = v2_variant(&WorldSnapshotV2::fixture_v2(), 40);
    v2.world_config.world_id = world_id;
    repo.commit_snapshot_v2(
        &v2,
        CommitRequest::manual(branch(3), None, "cli-test")
            .with_branch_name("v2")
            .with_created_at_unix(400),
    )
    .unwrap();
    RepoFixture {
        _temp: temp,
        dir,
        c1,
        c2,
        world_id,
    }
}

fn simple_repo() -> RepoFixture {
    let temp = TempDir::new().unwrap();
    let dir = temp.path().join("world");
    commit_fixture_repo(temp, dir)
}

fn hex_world(id: WorldId) -> String {
    id.to_hex()
}

fn migratable_v1() -> WorldSnapshot {
    let mut base = WorldSnapshot::fixture_v1();
    base.world_config.scenario_id = String::new();
    base.world_config.chunk_size = 16;
    base.world_config.width_chunks = 1;
    base.world_config.height_chunks = 1;
    let genome = GenomeV1::new(1, vec![0x10, 0x20, 0x30]);
    let payload = genome.encode_payload().unwrap();
    let genome_digest = compute_content_digest(ObjectKind::Genome, V1_SCHEMA_VERSION, &payload);
    base.genomes = vec![genome];
    base.scheduler = SchedulerStateV1 {
        schema_version: V1_SCHEMA_VERSION,
        tick: 5,
        sim_time_q32_32: 5i64 << 32,
        phase: 0,
        accumulators: Vec::new(),
        scheduled_events: Vec::new(),
        next_cell_id: 2,
        next_bond_id: 1,
        next_organism_id: 2,
        next_lineage_id: 0,
        next_event_seq: 1,
    };
    base.cell_pages = vec![CellPageV1 {
        schema_version: V1_SCHEMA_VERSION,
        start_id: 0,
        ids: vec![1],
        pos_x_q16_16: vec![100],
        pos_y_q16_16: vec![-200],
        vel_x_q16_16: vec![10],
        vel_y_q16_16: vec![-20],
        orientation_q16_16: vec![1234],
        age_ticks: vec![3],
        integrity_q16_16: vec![65_000],
        energy_q16_16: vec![5_000],
        resources_q16_16: vec![0],
        phenotype_q16_16: vec![0],
        genome_digests: vec![genome_digest],
    }];
    base.vm_pages = vec![VmPageV1 {
        schema_version: V1_SCHEMA_VERSION,
        start_id: 0,
        ids: vec![1],
        ip: vec![7],
        active_gene: vec![2],
        exec_state: vec![0],
        fuel_q16_16: vec![100],
        timers: vec![0],
        memory: vec![vec![1, 2, 3]],
        epigenome: vec![vec![0, 1]],
    }];
    base.bond_pages = Vec::new();
    base.field_tiles = Vec::new();
    base.rng_state = RngStateV1 {
        schema_version: V1_SCHEMA_VERSION,
        algorithm_id: 1,
        algorithm_version: 1,
        streams: vec![RngStreamV1 {
            stream_id: 0,
            state: [42, 7, 0, 0],
            counter: 0,
        }],
    };
    base.lineage_segments = Vec::new();
    base.journal_segments = Vec::new();
    base.analytics_segments = Vec::new();
    base.physics_state = PhysicsStateV1 {
        schema_version: V1_SCHEMA_VERSION,
        solver_version: 1,
        warm_start_impulses: Vec::new(),
    };
    base.evolution_state = EvolutionStateV1 {
        schema_version: V1_SCHEMA_VERSION,
        median_depth_high_water_q16_16: None,
        max_depth_high_water: 0,
        detectors: Vec::new(),
    };
    base
}

#[test]
fn cli_help_and_argument_errors_are_clear() {
    let help = String::from_utf8_lossy(&run_ok(&["--help"]).stdout).into_owned();
    assert!(help.contains("MAINTENANCE COMMANDS"));
    assert!(help.contains("fsck"));
    let fsck_help = String::from_utf8_lossy(&run_ok(&["fsck", "--help"]).stdout).into_owned();
    assert!(fsck_help.contains("vitagene-headless fsck"));
    assert!(fsck_help.contains("--repair-head"));
    let worlds_help = String::from_utf8_lossy(&run_ok(&["help", "worlds"]).stdout).into_owned();
    assert!(worlds_help.contains("worlds <list|show|manifest>"));

    let out = run_fail(&["worlds", "bogus"], 2);
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown worlds action"));
    let out = run_fail(&["verify", "--bogus"], 2);
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown argument"));
    let out = run_fail(&["verify"], 2);
    assert!(String::from_utf8_lossy(&out.stderr).contains("missing required option --world"));
    let out = run_fail(&["fsck", "--world", "x", "--repair-head"], 2);
    assert!(String::from_utf8_lossy(&out.stderr).contains("requires --repair"));
    let out = run_fail(&["gc", "--world", "x"], 2);
    assert!(String::from_utf8_lossy(&out.stderr).contains("--dry-run or --apply"));
    let out = run_fail(&["gc", "--world", "x", "--dry-run", "--apply"], 2);
    assert!(String::from_utf8_lossy(&out.stderr).contains("mutually exclusive"));
}

#[test]
fn cli_worlds_and_checkpoints_list_show_manifest_filters_and_determinism() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("data");
    let fixture = {
        // Place repository under <data-dir>/worlds/<world-id-hex>.
        let repo_path = root
            .join("worlds")
            .join(hex_world(WorldSnapshot::fixture_v1().world_config.world_id));
        commit_fixture_repo(temp, repo_path)
    };
    let data_dir = root.to_str().unwrap();
    let world_hex = hex_world(fixture.world_id);
    let dir_str = fixture.dir.to_str().unwrap();

    let first = run_ok(&["worlds", "list", "--data-dir", data_dir, "--json"]);
    let second = run_ok(&["worlds", "list", "--data-dir", data_dir, "--json"]);
    assert_eq!(
        first.stdout, second.stdout,
        "worlds list must be deterministic"
    );
    let list: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(list["schema"], "vitagene.store-worlds");
    assert_eq!(list["worlds"].as_array().unwrap().len(), 1);
    assert_eq!(list["worlds"][0]["world_id"], world_hex);
    assert_eq!(list["worlds"][0]["branches"], 3);

    let show = run_json(&[
        "worlds",
        "show",
        "--world",
        &world_hex,
        "--data-dir",
        data_dir,
        "--json",
    ]);
    assert_eq!(show["schema"], "vitagene.store-world");
    assert_eq!(show["world_id"], world_hex);
    assert_eq!(show["checkpoints"]["committed"], 4);
    assert_eq!(show["branches"].as_array().unwrap().len(), 3);
    assert!(show["usage"]["physical_bytes"].as_u64().unwrap() > 0);

    let manifest = run_json(&["worlds", "manifest", "--world", dir_str, "--json"]);
    assert_eq!(manifest["schema"], "vitagene.store-world-manifest");
    assert_eq!(manifest["checkpoints"].as_array().unwrap().len(), 4);

    let all = run_json(&["checkpoints", "list", "--world", dir_str, "--json"]);
    assert_eq!(all["count"], 4);
    let by_branch = run_json(&[
        "checkpoints",
        "list",
        "--world",
        dir_str,
        "--branch",
        "main",
        "--json",
    ]);
    assert_eq!(by_branch["count"], 2);
    for item in by_branch["checkpoints"].as_array().unwrap() {
        assert_eq!(item["branch_id"], branch(1).to_hex());
    }
    let by_tag = run_json(&[
        "checkpoints",
        "list",
        "--world",
        dir_str,
        "--tag",
        "milestone",
        "--json",
    ]);
    assert_eq!(by_tag["count"], 1);
    assert_eq!(
        by_tag["checkpoints"][0]["checkpoint_id"],
        fixture.c1.to_hex()
    );
    let by_pinned = run_json(&[
        "checkpoints",
        "list",
        "--world",
        dir_str,
        "--pinned",
        "false",
        "--json",
    ]);
    assert_eq!(by_pinned["count"], 1);
    assert_eq!(
        by_pinned["checkpoints"][0]["checkpoint_id"],
        fixture.c2.to_hex()
    );
    let by_reason = run_json(&[
        "checkpoints",
        "list",
        "--world",
        dir_str,
        "--reason",
        "autosave",
        "--json",
    ]);
    assert_eq!(by_reason["count"], 1);
    assert_eq!(
        by_reason["checkpoints"][0]["checkpoint_id"],
        fixture.c2.to_hex()
    );
    let by_ticks = run_json(&[
        "checkpoints",
        "list",
        "--world",
        dir_str,
        "--tick-min",
        "1002",
        "--tick-max",
        "1003",
        "--json",
    ]);
    // Fixture base tick is 1000: c1=1001, c2=1002, c3=1003, v2=40.
    assert_eq!(by_ticks["count"], 2);

    // Unique id prefix and tag resolution work for show/manifest.
    let prefix = &fixture.c1.to_hex()[..12];
    let cshow = run_json(&[
        "checkpoints",
        "show",
        "--world",
        dir_str,
        "--checkpoint",
        prefix,
        "--json",
    ]);
    assert_eq!(cshow["checkpoint"]["checkpoint_id"], fixture.c1.to_hex());
    assert_eq!(cshow["health"]["healthy"], true);
    assert!(!cshow["manifest"]["sections"].as_array().unwrap().is_empty());
    let cmanifest = run_json(&[
        "checkpoints",
        "manifest",
        "--world",
        dir_str,
        "--checkpoint",
        "milestone",
        "--json",
    ]);
    assert_eq!(
        cmanifest["checkpoint_id"],
        fixture.c1.to_hex(),
        "tag selector resolves checkpoint"
    );
    assert_eq!(cmanifest["manifest"]["world_id"], world_hex);

    let missing = run_fail(
        &[
            "checkpoints",
            "show",
            "--world",
            dir_str,
            "--checkpoint",
            "deadbeef",
            "--json",
        ],
        1,
    );
    assert!(String::from_utf8_lossy(&missing.stderr).contains("not found"));
}

#[test]
fn cli_verify_full_detects_hash_and_section_corruption() {
    let fixture = simple_repo();
    let dir_str = fixture.dir.to_str().unwrap();
    let healthy = run_json(&["verify", "--world", dir_str, "--full", "--json"]);
    assert_eq!(healthy["status"], "ok");
    assert_eq!(healthy["full"], true);
    assert!(healthy["sections_checked"].as_u64().unwrap() > 0);

    let manifest = {
        let repo = WorldRepository::open(&fixture.dir).unwrap();
        repo.load_manifest(fixture.c1).unwrap()
    };
    let tile = manifest
        .sections
        .iter()
        .find(|desc| desc.kind == vitagene_protocol::ObjectKind::FieldTile.as_u16())
        .unwrap();
    let digest = tile.object_digest;
    let path = {
        let repo = WorldRepository::open(&fixture.dir).unwrap();
        repo.cas().object_path(&digest)
    };
    let original = fs::read(&path).unwrap();
    let mut corrupt = original.clone();
    let last = corrupt.len() - 1;
    corrupt[last] ^= 0xff;
    corrupt[64 + (original.len() - 64) / 2] ^= 0x55;
    fs::write(&path, &corrupt).unwrap();

    let out = run_fail(&["verify", "--world", dir_str, "--full", "--json"], 1);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["status"], "failed");
    assert!(
        report["corrupt_objects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["digest"] == digest.to_hex())
    );
    assert!(report["snapshot_issues"].as_array().unwrap().is_empty());

    // Checkpoint verify is deep too.
    let cp_out = run_fail(
        &[
            "verify",
            "--world",
            dir_str,
            "--checkpoint",
            &fixture.c1.to_hex(),
            "--json",
        ],
        1,
    );
    let cp_report: Value = serde_json::from_slice(&cp_out.stdout).unwrap();
    assert_eq!(cp_report["status"], "failed");
    assert_eq!(cp_report["checkpoint"]["healthy"], false);

    // fsck reports CAS corruption without erasing it.
    let fsck_out = run_fail(
        &[
            "fsck",
            "--world",
            dir_str,
            "--repair",
            "--repair-head",
            "--json",
        ],
        1,
    );
    let fsck: Value = serde_json::from_slice(&fsck_out.stdout).unwrap();
    assert_eq!(fsck["applied"], true);
    assert!(
        fsck["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["repairable"] == false)
    );
    assert_eq!(
        fs::read(&path).unwrap(),
        corrupt,
        "corrupt CAS object erased"
    );

    fs::write(&path, &original).unwrap();
    let healthy_again = run_json(&["verify", "--world", dir_str, "--full", "--json"]);
    assert_eq!(healthy_again["status"], "ok");
}

#[test]
fn cli_fsck_rebuilds_missing_catalog_dry_run_repair_and_head_flag() {
    let fixture = simple_repo();
    let dir_str = fixture.dir.to_str().unwrap();
    for name in [CATALOG_FILENAME, "catalog.sqlite-wal", "catalog.sqlite-shm"] {
        let path = fixture.dir.join(name);
        if path.exists() {
            fs::remove_file(&path).unwrap();
        }
    }
    let dry = run_fail(
        &[
            "fsck",
            "--world",
            dir_str,
            "--repair",
            "--dry-run",
            "--json",
        ],
        1,
    );
    let dry_report: Value = serde_json::from_slice(&dry.stdout).unwrap();
    assert_eq!(dry_report["applied"], false);
    assert_eq!(dry_report["dry_run"], true);
    assert!(
        dry_report["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["code"] == "catalog_missing")
    );
    assert!(
        dry_report["actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|action| action["code"] == "create_catalog")
    );
    assert!(
        !fixture.dir.join(CATALOG_FILENAME).exists(),
        "dry-run created catalog"
    );

    // Repair without --repair-head rebuilds rows but leaves heads pending.
    let no_head = run_fail(&["fsck", "--world", dir_str, "--repair", "--json"], 1);
    let no_head_report: Value = serde_json::from_slice(&no_head.stdout).unwrap();
    assert_eq!(no_head_report["applied"], true);
    assert!(
        no_head_report["remaining_issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["code"] == "branch_head_missing")
    );

    let repaired = run_json(&[
        "fsck",
        "--world",
        dir_str,
        "--repair",
        "--repair-head",
        "--json",
    ]);
    assert_eq!(repaired["status"], "ok");
    assert_eq!(repaired["applied"], true);
    assert!(repaired["remaining_issues"].as_array().unwrap().is_empty());
    let verify = run_json(&["verify", "--world", dir_str, "--full", "--json"]);
    assert_eq!(verify["status"], "ok");
    let list = run_json(&["checkpoints", "list", "--world", dir_str, "--json"]);
    assert_eq!(list["count"], 4);
}

#[test]
fn cli_gc_and_retention_dry_run_and_apply() {
    let temp = TempDir::new().unwrap();
    let dir = temp.path().join("world");
    let repo = WorldRepository::open(&dir).unwrap();
    let base = WorldSnapshot::fixture_v1();
    let start = 6_000_000_000i64 - 100 * 86_400;
    let mut head = None;
    let mut ids = Vec::new();
    for i in 0..12i64 {
        let snapshot = variant(&base, i + 1);
        let mut request = CommitRequest::autosave(branch(1), head, "cli-test")
            .with_created_at_unix(start + i * 60);
        if i == 0 {
            request = request.with_branch_name("main");
        }
        let id = repo.commit_snapshot(&snapshot, request).unwrap();
        head = Some(id);
        ids.push(id);
    }
    drop(repo);
    let dir_str = dir.to_str().unwrap();
    let now = "6000000000";

    // Retention dry-run: two old autosaves are prune candidates, no mutation.
    let dry = run_json(&[
        "retention",
        "--world",
        dir_str,
        "--dry-run",
        "--now",
        now,
        "--json",
    ]);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["prune_candidates"].as_array().unwrap().len(), 2);
    assert!(dry["pruned"].as_array().unwrap().is_empty());
    let listed = run_json(&["checkpoints", "list", "--world", dir_str, "--json"]);
    assert_eq!(listed["count"], 12);

    let applied = run_json(&[
        "retention",
        "--world",
        dir_str,
        "--apply",
        "--now",
        now,
        "--json",
    ]);
    assert_eq!(applied["dry_run"], false);
    assert_eq!(applied["pruned"].as_array().unwrap().len(), 2);
    assert_eq!(applied["pruned"][0], ids[0].to_hex());
    assert_eq!(applied["pruned"][1], ids[1].to_hex());
    let listed = run_json(&["checkpoints", "list", "--world", dir_str, "--json"]);
    assert_eq!(listed["count"], 10);
    let with_pruned = run_json(&[
        "checkpoints",
        "list",
        "--world",
        dir_str,
        "--include-pruned",
        "--json",
    ]);
    assert_eq!(with_pruned["count"], 12);

    // GC dry-run sees unreferenced objects from pruned checkpoints.
    let gc_dry = run_json(&[
        "gc",
        "--world",
        dir_str,
        "--dry-run",
        "--grace-secs",
        "0",
        "--staging-max-age-secs",
        "0",
        "--now",
        now,
        "--json",
    ]);
    assert_eq!(gc_dry["dry_run"], true);
    assert!(gc_dry["swept_objects"].as_array().unwrap().is_empty());
    assert!(!gc_dry["sweep_objects"].as_array().unwrap().is_empty());
    let sweep_digest = gc_dry["sweep_objects"][0]["digest"]
        .as_str()
        .unwrap()
        .to_owned();

    // GC apply removes objects and catalog rows.
    let gc_apply = run_json(&[
        "gc",
        "--world",
        dir_str,
        "--apply",
        "--grace-secs",
        "0",
        "--staging-max-age-secs",
        "0",
        "--now",
        now,
        "--json",
    ]);
    assert_eq!(gc_apply["dry_run"], false);
    assert!(!gc_apply["swept_objects"].as_array().unwrap().is_empty());
    assert!(gc_apply["catalog_rows_removed"].as_u64().unwrap() > 0);
    let path = dir
        .join("objects")
        .join(&sweep_digest[0..2])
        .join(&sweep_digest[2..4])
        .join(format!("{sweep_digest}.vgo"));
    assert!(
        !path.is_file(),
        "swept object still exists at {}",
        path.display()
    );
    let verify = run_json(&["verify", "--world", dir_str, "--full", "--json"]);
    assert_eq!(verify["status"], "ok");
}

#[test]
fn cli_backup_restore_only_to_new_path() {
    let fixture = simple_repo();
    let dir_str = fixture.dir.to_str().unwrap();
    let backup = fixture.dir.parent().unwrap().join("catalog-backup.sqlite");
    let backup_str = backup.to_str().unwrap();
    let info = run_json(&[
        "backup", "--world", dir_str, "--output", backup_str, "--json",
    ]);
    assert_eq!(info["schema"], "vitagene.store-backup");
    assert!(backup.is_file());
    assert!(info["size_bytes"].as_u64().unwrap() > 0);

    // Existing destination and live catalog path are rejected.
    run_fail(
        &[
            "backup", "--world", dir_str, "--output", backup_str, "--json",
        ],
        1,
    );
    let live = fixture.dir.join(CATALOG_FILENAME);
    let live_str = live.to_str().unwrap();
    run_fail(
        &["backup", "--world", dir_str, "--output", live_str, "--json"],
        1,
    );

    let restored = fixture
        .dir
        .parent()
        .unwrap()
        .join("restored-catalog.sqlite");
    let restored_str = restored.to_str().unwrap();
    let restore_info = run_json(&[
        "restore",
        "--backup",
        backup_str,
        "--target",
        restored_str,
        "--json",
    ]);
    assert_eq!(restore_info["schema"], "vitagene.store-restore");
    assert!(restored.is_file());
    let catalog = Catalog::open(&restored).unwrap();
    assert!(catalog.world_id().unwrap().is_some());
    drop(catalog);

    // Repair destination must be new; existing target rejected.
    run_fail(
        &[
            "restore",
            "--backup",
            backup_str,
            "--target",
            restored_str,
            "--json",
        ],
        1,
    );
    // Restoring over/create target via new directory works.
    let new_dir = fixture.dir.parent().unwrap().join("restored-world");
    let new_dir_str = new_dir.to_str().unwrap();
    run_json(&[
        "restore",
        "--backup",
        backup_str,
        "--target-dir",
        new_dir_str,
        "--json",
    ]);
    assert!(new_dir.join(CATALOG_FILENAME).is_file());
    run_fail(
        &[
            "restore",
            "--backup",
            backup_str,
            "--target-dir",
            new_dir_str,
            "--json",
        ],
        1,
    );
    run_fail(
        &[
            "restore",
            "--backup",
            backup_str,
            "--target",
            restored_str,
            "--target-dir",
            new_dir_str,
            "--json",
        ],
        2,
    );
}

#[test]
fn cli_quota_research_prune_pin_and_tag() {
    let fixture = simple_repo();
    let dir_str = fixture.dir.to_str().unwrap();
    let c1 = fixture.c1.to_hex();

    // Pin/tag maintenance.
    let tagged = run_json(&[
        "tag",
        "--world",
        dir_str,
        "--checkpoint",
        &c1,
        "--add",
        "alpha",
        "--add",
        "beta",
        "--json",
    ]);
    assert_eq!(
        tagged["tags"],
        serde_json::json!(["alpha", "beta", "milestone"])
    );
    let filtered = run_json(&[
        "checkpoints",
        "list",
        "--world",
        dir_str,
        "--tag",
        "beta",
        "--json",
    ]);
    assert_eq!(filtered["count"], 1);
    let tagged2 = run_json(&[
        "tag",
        "--world",
        dir_str,
        "--checkpoint",
        &c1,
        "--remove",
        "beta",
        "--json",
    ]);
    assert_eq!(tagged2["tags"], serde_json::json!(["alpha", "milestone"]));
    let unpinned = run_json(&[
        "pin",
        "--world",
        dir_str,
        "--checkpoint",
        &c1,
        "--unpin",
        "--json",
    ]);
    assert_eq!(unpinned["pinned"], false);
    let pinned = run_json(&["pin", "--world", dir_str, "--checkpoint", &c1, "--json"]);
    assert_eq!(pinned["pinned"], true);

    // Quota accounts and ledger.
    let quota = run_json(&["quota", "show", "--world", dir_str, "--json"]);
    assert_eq!(quota["schema"], "vitagene.store-quota");
    assert_eq!(quota["scope"], "research_artifacts");
    assert_eq!(quota["unit"], "bytes");
    assert_eq!(quota["account"]["consumed"], 0);

    let set = run_json(&[
        "quota", "set", "--world", dir_str, "--soft", "1024", "--hard", "4096", "--json",
    ]);
    assert_eq!(set["account"]["soft_limit"], 1024);
    assert_eq!(set["account"]["hard_limit"], 4096);
    let update = run_json(&[
        "quota", "set", "--world", dir_str, "--hard", "8192", "--json",
    ]);
    assert_eq!(update["account"]["soft_limit"], 1024);
    assert_eq!(update["account"]["hard_limit"], 8192);
    let output = run_ok(&["quota", "set", "--world", dir_str, "--hard", "8192"]);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "quota_set: scope=research_artifacts unit=bytes soft=Some(1024) hard=Some(8192)"
    );
    let output = run_ok(&["quota", "show", "--world", dir_str]);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "quota: scope=research_artifacts unit=bytes consumed=0 reserved=0 soft=Some(1024) hard=Some(8192)"
    );
    run_fail(
        &[
            "quota", "set", "--world", dir_str, "--soft", "10000", "--hard", "10", "--json",
        ],
        1,
    );
    let cleared = run_json(&[
        "quota", "set", "--world", dir_str, "--soft", "none", "--hard", "none", "--json",
    ]);
    assert!(cleared["account"]["soft_limit"].is_null());
    assert!(cleared["account"]["hard_limit"].is_null());
    let output = run_ok(&[
        "quota", "show", "--world", dir_str, "--scope", "exports", "--unit", "files",
    ]);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "quota: scope=exports unit=files consumed=0 reserved=0 soft=None hard=None"
    );

    // Seed a research job/artifact and a quota ledger entry through persistence.
    {
        let repo = WorldRepository::open(&fixture.dir).unwrap();
        let context = SidecarContext::new(fixture.world_id, branch(1), 10, "research", 1).unwrap();
        repo.catalog()
            .reserve_quota("research_artifacts", "bytes", 7, &context, None)
            .unwrap();
        repo.catalog()
            .consume_reserved_quota("research_artifacts", "bytes", 7, &context, None)
            .unwrap();
        let job = ResearchJob {
            job_id: "job-exp".to_owned(),
            context: context.clone(),
            label: "expired-job".to_owned(),
            state: "running".to_owned(),
            pinned: false,
            expires_at_tick: Some(5),
            created_at: 0,
        };
        repo.catalog().put_research_job(&job).unwrap();
        let store = ResearchArtifactStore::open(&fixture.dir).unwrap();
        let bytes = b"artifact-alpha-bytes".to_vec();
        let artifact = ResearchArtifact {
            artifact_id: "art-exp".to_owned(),
            job_id: "job-exp".to_owned(),
            context: context.clone(),
            label: "expired-artifact".to_owned(),
            media_type: "application/octet-stream".to_owned(),
            content_hash: Digest::from_bytes(*blake3::hash(&bytes).as_bytes()),
            size_bytes: bytes.len() as u64,
            pinned: false,
            expires_at_tick: Some(5),
            created_at: 0,
        };
        store
            .put_artifact(repo.catalog(), &artifact, &bytes)
            .unwrap();
    }
    let ledger = run_json(&["quota", "ledger", "--world", dir_str, "--json"]);
    assert_eq!(ledger["schema"], "vitagene.store-quota-ledger");
    let entries = ledger["entries"].as_array().unwrap();
    assert!(entries.len() >= 4);
    let limited = run_json(&[
        "quota", "ledger", "--world", dir_str, "--limit", "2", "--json",
    ]);
    assert_eq!(limited["entries"].as_array().unwrap().len(), 2);

    // Research prune dry-run previews without mutating; apply removes blob and
    // metadata while respecting pins.
    let dry = run_json(&[
        "research",
        "prune",
        "--world",
        dir_str,
        "--tick",
        "100",
        "--dry-run",
        "--json",
    ]);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["artifacts_removed"], 1);
    assert_eq!(dry["jobs_removed"], 1);
    assert_eq!(dry["objects_removed"], 1);
    assert!(dry["bytes_freed"].as_u64().unwrap() > 0);
    let still = run_json(&["quota", "ledger", "--world", dir_str, "--json"]);
    assert_eq!(
        still["entries"].as_array().unwrap().len(),
        ledger["entries"].as_array().unwrap().len()
    );

    let applied = run_json(&[
        "research", "prune", "--world", dir_str, "--tick", "100", "--json",
    ]);
    assert_eq!(applied["dry_run"], false);
    assert_eq!(applied["artifacts_removed"], 1);
    assert_eq!(applied["objects_removed"], 1);
    let after = run_json(&["quota", "show", "--world", dir_str, "--json"]);
    assert!(after["account"]["consumed"].as_u64().unwrap() < 30);
}

#[test]
fn cli_vgs_export_import_and_v2_migration_roundtrip() {
    let fixture = simple_repo();
    let dir_str = fixture.dir.to_str().unwrap();
    let out_dir = fixture.dir.parent().unwrap();

    // Export v1 checkpoint(s) into a v1 container and import into a fresh repo.
    let v1_vgs = out_dir.join("v1.vgs");
    let v1_vgs_str = v1_vgs.to_str().unwrap();
    let exported = run_json(&[
        "export",
        "--world",
        dir_str,
        "--checkpoint",
        &fixture.c1.to_hex(),
        "--checkpoint",
        &fixture.c2.to_hex(),
        "--output",
        v1_vgs_str,
        "--container",
        "v1",
        "--json",
    ]);
    assert_eq!(exported["schema"], "vitagene.store-export");
    assert_eq!(exported["container"], "v1");
    assert_eq!(exported["root_count"], 2);
    assert!(v1_vgs.is_file());

    let imported_dir = out_dir.join("imported-v1");
    let imported_dir_str = imported_dir.to_str().unwrap();
    let imported = run_json(&[
        "import",
        "--vgs",
        v1_vgs_str,
        "--world",
        imported_dir_str,
        "--created-at",
        "0",
        "--json",
    ]);
    assert_eq!(imported["schema"], "vitagene.store-import");
    assert_eq!(imported["root_count"], 2);
    assert_eq!(imported["checkpoints_inserted"], 2);
    let verify = run_json(&["verify", "--world", imported_dir_str, "--full", "--json"]);
    assert_eq!(verify["status"], "ok");
    let list = run_json(&["checkpoints", "list", "--world", imported_dir_str, "--json"]);
    assert_eq!(list["count"], 2);

    // Re-import default collision policy fails; skip accepts identical rows.
    run_fail(
        &[
            "import",
            "--vgs",
            v1_vgs_str,
            "--world",
            imported_dir_str,
            "--created-at",
            "0",
            "--json",
        ],
        1,
    );
    let skipped = run_json(&[
        "import",
        "--vgs",
        v1_vgs_str,
        "--world",
        imported_dir_str,
        "--collision",
        "skip",
        "--created-at",
        "0",
        "--json",
    ]);
    assert_eq!(skipped["checkpoints_skipped"], 2);

    // Export v2 checkpoint through CLI (v2 container) and import into new repo;
    // v2 checkpoints are rejected by a v1 container.
    let list = run_json(&[
        "checkpoints",
        "list",
        "--world",
        dir_str,
        "--branch",
        "v2",
        "--json",
    ]);
    let v2_id = list["checkpoints"][0]["checkpoint_id"]
        .as_str()
        .unwrap()
        .to_owned();
    run_fail(
        &[
            "export",
            "--world",
            dir_str,
            "--checkpoint",
            &v2_id,
            "--output",
            out_dir.join("bad-v2-v1.vgs").to_str().unwrap(),
            "--container",
            "v1",
            "--json",
        ],
        1,
    );
    let v2_vgs = out_dir.join("v2.vgs");
    let v2_vgs_str = v2_vgs.to_str().unwrap();
    let exported_v2 = run_json(&[
        "export",
        "--world",
        dir_str,
        "--checkpoint",
        &v2_id,
        "--output",
        v2_vgs_str,
        "--container",
        "v2",
        "--json",
    ]);
    assert_eq!(exported_v2["container"], "v2");
    let imported_v2_dir = out_dir.join("imported-v2");
    let imported_v2_dir_str = imported_v2_dir.to_str().unwrap();
    run_json(&[
        "import",
        "--vgs",
        v2_vgs_str,
        "--world",
        imported_v2_dir_str,
        "--created-at",
        "0",
        "--json",
    ]);
    let verify_v2 = run_json(&["verify", "--world", imported_v2_dir_str, "--full", "--json"]);
    assert_eq!(verify_v2["status"], "ok");

    // Explicit v1 -> v2 migration via CLI (dry-run and apply). Uses a
    // losslessly migratable v1 snapshot in a dedicated repository.
    let mig_temp = TempDir::new().unwrap();
    let mig_dir = mig_temp.path().join("world");
    let mig_source = {
        let repo = WorldRepository::open(&mig_dir).unwrap();
        repo.commit_snapshot(
            &migratable_v1(),
            CommitRequest::manual(branch(1), None, "cli-migrate-test")
                .with_branch_name("main")
                .with_created_at_unix(100),
        )
        .unwrap()
    };
    let mig_dir_str = mig_dir.to_str().unwrap();
    let target_branch = branch(77).to_hex();
    let dry = run_json(&[
        "migrate",
        "--world",
        mig_dir_str,
        "--checkpoint",
        &mig_source.to_hex(),
        "--target-branch",
        &target_branch,
        "--branch-name",
        "migrated",
        "--engine-build",
        "cli-migrate-test",
        "--created-at",
        "0",
        "--dry-run",
        "--json",
    ]);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["already_present"], false);
    assert_eq!(dry["target_snapshot_schema_version"], 2);
    let target_id = dry["target_checkpoint"].as_str().unwrap().to_owned();

    let applied = run_json(&[
        "migrate",
        "--world",
        mig_dir_str,
        "--checkpoint",
        &mig_source.to_hex(),
        "--target-branch",
        &target_branch,
        "--branch-name",
        "migrated",
        "--engine-build",
        "cli-migrate-test",
        "--created-at",
        "0",
        "--json",
    ]);
    assert_eq!(applied["dry_run"], false);
    assert_eq!(applied["target_checkpoint"], target_id);
    assert_eq!(applied["target_snapshot_schema_version"], 2);
    let verify_after = run_json(&["verify", "--world", mig_dir_str, "--full", "--json"]);
    assert_eq!(verify_after["status"], "ok");
    let show = run_json(&[
        "checkpoints",
        "show",
        "--world",
        mig_dir_str,
        "--checkpoint",
        &target_id,
        "--json",
    ]);
    assert_eq!(show["health"]["healthy"], true);
    assert_eq!(show["manifest"]["snapshot_schema_version"], 2);
}
