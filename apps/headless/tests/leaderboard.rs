//! End-to-end leaderboard snapshot CLI/archive tests (VIT-143).

use std::fs;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;
use vitagene_persistence::WorldRepository;
use vitagene_protocol::leaderboard_archive::LeaderboardSnapshotV1;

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

fn state_hash_line(stdout: &[u8]) -> String {
    String::from_utf8_lossy(stdout)
        .lines()
        .find(|line| line.starts_with("state_hash: "))
        .map(str::to_owned)
        .expect("state_hash line")
}

#[test]
fn leaderboard_snapshot_generation_is_deterministic_and_does_not_change_state_hash() {
    let temp = TempDir::new().unwrap();
    let first_path = temp.path().join("first.json");
    let second_path = temp.path().join("second.json");
    let first_str = first_path.to_str().unwrap();
    let second_str = second_path.to_str().unwrap();

    let baseline = run_ok(&[
        "--seed",
        "42",
        "--ticks",
        "60",
        "--cells",
        "4",
        "--summary-every",
        "0",
    ]);
    let baseline_hash = state_hash_line(&baseline.stdout);

    let first = run_ok(&[
        "--seed",
        "42",
        "--ticks",
        "60",
        "--cells",
        "4",
        "--summary-every",
        "0",
        "--leaderboard-out",
        first_str,
        "--leaderboard-top",
        "2",
        "--leaderboard-sort",
        "age",
    ]);
    assert_eq!(state_hash_line(&first.stdout), baseline_hash);

    let second = run_ok(&[
        "--seed",
        "42",
        "--ticks",
        "60",
        "--cells",
        "4",
        "--summary-every",
        "0",
        "--leaderboard-out",
        second_str,
        "--leaderboard-top",
        "2",
        "--leaderboard-sort",
        "age",
    ]);
    assert_eq!(state_hash_line(&second.stdout), baseline_hash);
    let first_bytes = fs::read(&first_path).unwrap();
    let second_bytes = fs::read(&second_path).unwrap();
    assert_eq!(first_bytes, second_bytes);

    let snapshot = LeaderboardSnapshotV1::from_canonical_json(&first_bytes).unwrap();
    assert_eq!(snapshot.query.top_n, 2);
    assert_eq!(snapshot.rows.len(), 2);
    assert_eq!(snapshot.total, 4);
    assert!(snapshot.truncated);
    assert_eq!(snapshot.summary.living_records, 2);
    assert_eq!(snapshot.summary.right_censored_records, 2);
    assert_eq!(snapshot.versions.leaderboard_protocol_minor, 2);

    // Tuning flags without --leaderboard-out are rejected.
    let bad = run(&[
        "--seed",
        "42",
        "--ticks",
        "1",
        "--cells",
        "1",
        "--summary-every",
        "0",
        "--leaderboard-sort",
        "age",
    ]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("require --leaderboard-out"));
}

#[test]
fn leaderboard_cli_archive_export_compare_hall_of_fame_and_prune_roundtrip() {
    let temp = TempDir::new().unwrap();
    let snapshot_path = temp.path().join("snapshot.json");
    let snapshot_str = snapshot_path.to_str().unwrap();
    let world_dir = temp.path().join("world");
    WorldRepository::open(&world_dir).unwrap();
    let world_str = world_dir.to_str().unwrap();
    run_ok(&[
        "--seed",
        "42",
        "--ticks",
        "60",
        "--cells",
        "4",
        "--summary-every",
        "0",
        "--leaderboard-out",
        snapshot_str,
        "--leaderboard-top",
        "4",
        "--checkpoint-out",
        world_str,
    ]);

    // File verify.
    let verified = run_json(&["leaderboard", "verify", "--input", snapshot_str, "--json"]);
    assert_eq!(verified["status"], "ok");
    assert_eq!(verified["rows"], 4);

    // Import into sidecar v2/research artifact store (pinned by default).
    let imported = run_json(&[
        "leaderboard",
        "import",
        "--world",
        world_str,
        "--input",
        snapshot_str,
        "--json",
    ]);
    let artifact_id = imported["artifact_id"].as_str().unwrap().to_owned();
    assert_eq!(imported["pinned"], true);
    assert_eq!(imported["created_object"], true);
    assert_eq!(
        imported["size_bytes"],
        fs::metadata(&snapshot_path).unwrap().len()
    );

    let listed = run_json(&["leaderboard", "list", "--world", world_str, "--json"]);
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["artifacts"][0]["artifact_id"], artifact_id);
    let verified_artifact = run_json(&[
        "leaderboard",
        "verify",
        "--world",
        world_str,
        "--artifact",
        &artifact_id,
        "--json",
    ]);
    assert_eq!(verified_artifact["status"], "ok");
    assert_eq!(verified_artifact["artifact_id"], artifact_id);

    // Export JSON/CSV/Markdown/snapshot from archive; snapshot matches original
    // canonical file bytes and all exports are deterministic.
    let csv_path = temp.path().join("export.csv");
    let csv_str = csv_path.to_str().unwrap();
    run_ok(&[
        "leaderboard",
        "export",
        "--world",
        world_str,
        "--artifact",
        &artifact_id,
        "--format",
        "csv",
        "--output",
        csv_str,
    ]);
    let csv = fs::read_to_string(&csv_path).unwrap();
    assert!(csv.contains("metric_lifespan_ticks_raw[ticks]"));
    assert!(csv.contains("Unavailable: no_completed_lifespans"));
    assert!(csv.contains("censored=true"));
    assert!(csv.contains("\"metric_policy: partial ignored, right-censored excluded"));
    let csv_path2 = temp.path().join("export2.csv");
    run_ok(&[
        "leaderboard",
        "export",
        "--world",
        world_str,
        "--artifact",
        &artifact_id,
        "--format",
        "csv",
        "--output",
        csv_path2.to_str().unwrap(),
    ]);
    assert_eq!(csv, fs::read_to_string(&csv_path2).unwrap());

    let md_path = temp.path().join("export.md");
    run_ok(&[
        "leaderboard",
        "export",
        "--world",
        world_str,
        "--artifact",
        &artifact_id,
        "--format",
        "markdown",
        "--output",
        md_path.to_str().unwrap(),
    ]);
    let md = fs::read_to_string(&md_path).unwrap();
    assert!(md.contains("# Vitagene leaderboard snapshot"));
    assert!(md.contains("## Units"));
    assert!(md.contains("Unavailable"));
    assert!(md.contains("censored=true"));

    let export_json = run_json(&[
        "leaderboard",
        "export",
        "--world",
        world_str,
        "--artifact",
        &artifact_id,
        "--format",
        "json",
    ]);
    assert_eq!(export_json["schema"], "vitagene.leaderboard-export");
    assert_eq!(export_json["units"]["lifespan_ticks"], "ticks");
    assert!(export_json["rows"][0]["censoring"]["censored"].is_boolean());

    let canonical_path = temp.path().join("canonical.json");
    run_ok(&[
        "leaderboard",
        "export",
        "--world",
        world_str,
        "--artifact",
        &artifact_id,
        "--format",
        "snapshot",
        "--output",
        canonical_path.to_str().unwrap(),
    ]);
    assert_eq!(
        fs::read(&canonical_path).unwrap(),
        fs::read(&snapshot_path).unwrap()
    );

    // Hall of Fame archive from archived snapshots.
    let hof_path = temp.path().join("hof.json");
    run_ok(&[
        "leaderboard",
        "hall-of-fame",
        "--world",
        world_str,
        "--output",
        hof_path.to_str().unwrap(),
    ]);
    let hof: Value = serde_json::from_str(&fs::read_to_string(&hof_path).unwrap()).unwrap();
    assert_eq!(hof["schema"], "vitagene.hall-of-fame");
    assert_eq!(hof["boards"].as_array().unwrap().len(), 1);
    assert_eq!(hof["boards"][0]["evolution"].as_array().unwrap().len(), 1);
    assert!(
        !hof["boards"][0]["best_by_category"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Compatible cross-seed snapshot comparison is allowed; query mismatch
    // yields explicit Incomparable with exit code 1.
    let other_path = temp.path().join("other-seed.json");
    run_ok(&[
        "--seed",
        "43",
        "--ticks",
        "60",
        "--cells",
        "4",
        "--summary-every",
        "0",
        "--leaderboard-out",
        other_path.to_str().unwrap(),
        "--leaderboard-top",
        "4",
    ]);
    let comparable = run_ok(&[
        "leaderboard",
        "compare",
        "--left",
        snapshot_str,
        "--right",
        other_path.to_str().unwrap(),
        "--json",
    ]);
    let comparable: Value = serde_json::from_slice(&comparable.stdout).unwrap();
    assert_eq!(comparable["status"], "comparable");

    let incompatible_path = temp.path().join("incompatible.json");
    run_ok(&[
        "--seed",
        "42",
        "--ticks",
        "60",
        "--cells",
        "4",
        "--summary-every",
        "0",
        "--leaderboard-out",
        incompatible_path.to_str().unwrap(),
        "--leaderboard-top",
        "2",
    ]);
    let incomparable = run(&[
        "leaderboard",
        "compare",
        "--left",
        snapshot_str,
        "--right",
        incompatible_path.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(incomparable.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&incomparable.stdout).unwrap();
    assert_eq!(report["status"], "incomparable");
    assert!(
        report["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason["field"] == "query.top_n")
    );

    // Tampered snapshot file (field changed, digest stale) fails verify/import.
    let canonical = fs::read_to_string(&snapshot_path).unwrap();
    let snapshot = LeaderboardSnapshotV1::from_canonical_json(canonical.as_bytes()).unwrap();
    let tampered_text = canonical.replacen(&snapshot.state_hash.to_hex(), &"00".repeat(32), 1);
    let tampered_path = temp.path().join("tampered.json");
    fs::write(&tampered_path, tampered_text).unwrap();
    let tampered = run(&[
        "leaderboard",
        "verify",
        "--input",
        tampered_path.to_str().unwrap(),
    ]);
    assert_eq!(tampered.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&tampered.stderr).contains("digest mismatch"));
    let tampered_import = run(&[
        "leaderboard",
        "import",
        "--world",
        world_str,
        "--input",
        tampered_path.to_str().unwrap(),
    ]);
    assert_eq!(tampered_import.status.code(), Some(1));

    // Unpinned expiring import can be pruned; pinned snapshot survives.
    let unpinned = run_json(&[
        "leaderboard",
        "import",
        "--world",
        world_str,
        "--input",
        snapshot_str,
        "--artifact",
        "unpinned-exp",
        "--unpinned",
        "--expires-at-tick",
        "5",
        "--json",
    ]);
    assert_eq!(unpinned["pinned"], false);
    let prune = run_json(&[
        "research", "prune", "--world", world_str, "--tick", "100", "--json",
    ]);
    assert_eq!(prune["artifacts_removed"], 1);
    let after = run_json(&["leaderboard", "list", "--world", world_str, "--json"]);
    assert_eq!(after["count"], 1);
    assert_eq!(after["artifacts"][0]["artifact_id"], artifact_id);

    // Pin toggle works and is visible in list/verify.
    let unpinned_pin = run_json(&[
        "leaderboard",
        "pin",
        "--world",
        world_str,
        "--artifact",
        &artifact_id,
        "--unpin",
        "--json",
    ]);
    assert_eq!(unpinned_pin["pinned"], false);
    let pinned_pin = run_json(&[
        "leaderboard",
        "pin",
        "--world",
        world_str,
        "--artifact",
        &artifact_id,
        "--json",
    ]);
    assert_eq!(pinned_pin["pinned"], true);
}
