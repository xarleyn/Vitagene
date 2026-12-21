//! End-to-end grid checks use the same headless executable for all child worlds.

use std::{fs, path::Path, process::Command};

use serde_json::Value;
use tempfile::tempdir;

fn invoke(root: &Path, args: &[&str], success: bool) {
    let output = Command::new(env!("CARGO_BIN_EXE_vitagene-headless"))
        .current_dir(root)
        .env_remove("VITAGENE_ASSETS_DIR")
        .env_remove("VITAGENE_ASSETS")
        .arg("grid")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "{args:?} stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_ne!(output.status.code(), Some(101), "panic for {args:?}");
}

fn json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn jobs_and_out_of_order_parts_produce_one_identical_bundle() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    invoke(
        dir,
        &[
            "run",
            "--scenario",
            "genesis_phototroph",
            "--scenario",
            "dark_starvation",
            "--seeds",
            "12,2",
            "--ticks",
            "2",
            "--out",
            "all",
            "--jobs",
            "2",
        ],
        true,
    );
    let all = fs::read(dir.join("all/bundle.json")).unwrap();
    let bundle: Value = serde_json::from_slice(&all).unwrap();
    let rows = bundle["runs"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["seed"], 2);
    assert_eq!(rows[1]["condition"], "genesis_phototroph");
    assert_eq!(rows[2]["seed"], 12);
    for (out, shard) in [("west", "1/2"), ("east", "2/2")] {
        invoke(
            dir,
            &[
                "run",
                "--plan",
                "all/plan.json",
                "--shard",
                shard,
                "--out",
                out,
            ],
            true,
        );
    }
    invoke(
        dir,
        &["merge", "--part", "west", "--out", "incomplete"],
        false,
    );
    invoke(
        dir,
        &[
            "merge",
            "--part",
            "east",
            "--part",
            "east",
            "--out",
            "duplicate",
        ],
        false,
    );
    invoke(
        dir,
        &[
            "merge", "--part", "east", "--part", "west", "--out", "joined",
        ],
        true,
    );
    for filename in ["plan.json", "bundle.json", "assignment.json"] {
        assert_eq!(
            fs::read(dir.join("all").join(filename)).unwrap(),
            fs::read(dir.join("joined").join(filename)).unwrap(),
            "{filename}"
        );
    }
    for row in rows {
        for key in ["checkpoint", "manifest", "metrics"] {
            let path = row[key]["path"].as_str().unwrap();
            assert_eq!(
                fs::read(dir.join("all").join(path)).unwrap(),
                fs::read(dir.join("joined").join(path)).unwrap(),
                "{path}"
            );
        }
    }
    fs::write(
        dir.join("west/runs/2/dark_starvation/checkpoint.vgs"),
        b"broken",
    )
    .unwrap();
    invoke(
        dir,
        &[
            "merge", "--part", "east", "--part", "west", "--out", "broken",
        ],
        false,
    );
    assert!(!dir.join("broken/bundle.json").exists());
}

#[test]
fn interruption_reuses_committed_trials_but_corruption_is_never_overwritten() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    invoke(
        dir,
        &[
            "run",
            "--seeds",
            "3..=4",
            "--ticks",
            "1",
            "--scenario",
            "genesis_phototroph",
            "--out",
            "a",
        ],
        true,
    );
    let root = dir.join("a");
    let expected = fs::read(root.join("bundle.json")).unwrap();
    let first = root.join("runs/3/genesis_phototroph/result.json");
    let sentinel = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(12345);
    fs::File::options()
        .write(true)
        .open(&first)
        .unwrap()
        .set_modified(sentinel)
        .unwrap();
    // Model a crash after the first directory was published, before the next rename.
    fs::rename(root.join("runs/4"), root.join(".grid-work-interrupted")).unwrap();
    fs::remove_file(root.join("bundle.json")).unwrap();
    let resume = [
        "run",
        "--plan",
        "a/plan.json",
        "--out",
        "a",
        "--resume",
        "--jobs",
        "2",
    ];
    invoke(
        dir,
        &[
            "run",
            "--plan",
            "a/plan.json",
            "--out",
            "a",
            "--resume",
            "--shard",
            "1/2",
        ],
        false,
    );
    invoke(dir, &resume, true);
    assert_eq!(fs::read(root.join("bundle.json")).unwrap(), expected);
    assert_eq!(fs::metadata(&first).unwrap().modified().unwrap(), sentinel);
    assert!(root.join(".grid-work-interrupted").is_dir());
    invoke(dir, &resume, true);
    let damaged = root.join("runs/3/genesis_phototroph/metrics.json");
    fs::write(&damaged, b"{}").unwrap();
    invoke(dir, &resume, false);
    assert_eq!(fs::read(damaged).unwrap(), b"{}");
    assert_eq!(fs::read(root.join("bundle.json")).unwrap(), expected);
}

#[test]
fn extinction_is_an_outcome_with_a_restorable_checkpoint() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    invoke(
        dir,
        &[
            "run",
            "--scenario",
            "scenarios/dark_starvation.json",
            "--seeds",
            "7",
            "--ticks",
            "140",
            "--out",
            "dark",
        ],
        true,
    );
    let result = json(&dir.join("dark/runs/7/dark_starvation/result.json"));
    assert_eq!(result["extinct"], true);
    assert_eq!(result["metrics"]["live_cells"], 0);
    assert_eq!(result["metrics"]["deaths"], 8);
    let manifest = json(&dir.join("dark/runs/7/dark_starvation/run_manifest.json"));
    assert_eq!(
        result["extinction_tick"],
        manifest["counters"]["last_death_tick"]
    );
    assert!(
        result["milestones"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "extinction" && e["tick"] == result["extinction_tick"])
    );
    assert_eq!(result["state_hash"], manifest["state_hash"]);
    for key in ["config_hash", "engine_hash", "isa_hash", "ruleset_hash"] {
        assert_eq!(result[key].as_str().unwrap().len(), 64);
    }
}

#[test]
fn malformed_plans_and_excessive_or_overlapping_ranges_are_rejected() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    for seeds in ["0..=18446744073709551615", "1,1", "5..=4", "1..=4,3..=5"] {
        invoke(
            dir,
            &[
                "run",
                "--scenario",
                "genesis_phototroph",
                "--ticks",
                "0",
                "--seeds",
                seeds,
                "--out",
                "unused",
                "--dry-run",
            ],
            false,
        );
    }
    invoke(
        dir,
        &[
            "run",
            "--scenario",
            "genesis_phototroph",
            "--ticks",
            "0",
            "--seeds",
            "1",
            "--out",
            "p",
            "--dry-run",
        ],
        true,
    );
    assert!(!dir.join("p/runs").exists());
    let original = json(&dir.join("p/plan.json"));
    for (field, value) in [
        (
            "/conditions/genesis_phototroph/scenario/genome",
            "../../a.asm",
        ),
        ("/content_blake3", "bad"),
    ] {
        let mut bad = original.clone();
        *bad.pointer_mut(field).unwrap() = value.into();
        fs::write(
            dir.join("bad.json"),
            serde_json::to_string_pretty(&bad).unwrap() + "\n",
        )
        .unwrap();
        invoke(
            dir,
            &["run", "--plan", "bad.json", "--out", "unused"],
            false,
        );
    }
    for (flag, value) in [
        ("--jobs", "0"),
        ("--shard", "1/2"),
        ("--shard", "0/1"),
        ("--ticks", "2"),
    ] {
        invoke(
            dir,
            &[
                "run",
                "--plan",
                "p/plan.json",
                "--out",
                "unused",
                flag,
                value,
            ],
            false,
        );
    }
    assert!(!dir.join("unused").exists());
}

#[test]
fn plan_lock_excludes_a_second_writer_and_zero_tick_roundtrips_full_width_seed() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let args = [
        "run",
        "--scenario",
        "genesis_phototroph",
        "--ticks",
        "0",
        "--seeds",
        "18446744073709551615",
        "--out",
        "plan",
        "--dry-run",
    ];
    invoke(dir, &args, true);
    let lock = fs::File::options()
        .write(true)
        .open(dir.join("plan/.grid.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    let resume = [
        "run",
        "--plan",
        "plan/plan.json",
        "--out",
        "plan",
        "--resume",
    ];
    invoke(dir, &resume, false);
    assert!(!dir.join("plan/runs").exists());
    drop(lock);
    invoke(dir, &resume, true);
    let bundle = json(&dir.join("plan/bundle.json"));
    let row = &bundle["runs"][0];
    assert_eq!(row["seed"], u64::MAX);
    assert_eq!(row["ticks"], 0);
    assert_eq!(row["extinct"], false);
    assert_eq!(row["milestones"], serde_json::json!([]));
    invoke(dir, &args, false);
    assert_eq!(bundle, json(&dir.join("plan/bundle.json")));
}
