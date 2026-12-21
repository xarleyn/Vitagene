//! Move a plan between disjoint directories, then branch from a merged checkpoint.

use std::{fs, path::Path, process::Command};

use serde_json::{Value, json};
use tempfile::tempdir;

fn grid(dir: &Path, args: &[&str]) -> Vec<u8> {
    let output = Command::new(env!("CARGO_BIN_EXE_vitagene-headless"))
        .current_dir(dir)
        .env_remove("VITAGENE_ASSETS_DIR")
        .env_remove("VITAGENE_ASSETS")
        .arg("grid")
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn transfer_plan_merge_and_fork_after_original_assets_are_gone() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let setup = tempdir().unwrap();
    let genome = setup.path().join("unique.asm");
    fs::write(&genome, "GENE Unique\r\n    HALT\r\nEND\r\n").unwrap();
    let scenario = setup.path().join("trial.json");
    let mut definition = json!({
        "name": "external",
        "ruleset_version": 1,
        "schema_version": 2,
        "initial_cells": 2,
        "world_width_cells": 32,
        "world_height_cells": 32,
        "chunk_size": 16,
        "founders": [{"genome": genome, "count":2}]
    });
    fs::write(&scenario, definition.to_string()).unwrap();
    let args = [
        "run",
        "--scenario",
        "trial.json",
        "--seeds",
        "2,1",
        "--ticks",
        "3",
        "--dry-run",
        "--out",
        "prepared",
    ];
    grid(setup.path(), &args);
    let plan = setup.path().join("prepared/plan.json");
    let plan_bytes = fs::read(&plan).unwrap();
    assert!(!String::from_utf8_lossy(&plan_bytes).contains("unique.asm"));
    // Relocated sources, a relative name and LF line endings must freeze identically.
    let moved = tempdir().unwrap();
    definition["founders"][0]["genome"] = "elsewhere.asm".into();
    fs::write(
        moved.path().join("trial.json"),
        serde_json::to_string_pretty(&definition).unwrap(),
    )
    .unwrap();
    fs::write(
        moved.path().join("elsewhere.asm"),
        "GENE Unique\n    HALT\nEND\n",
    )
    .unwrap();
    grid(moved.path(), &args);
    assert_eq!(
        fs::read(moved.path().join("prepared/plan.json")).unwrap(),
        plan_bytes
    );
    fs::write(root.join("plan.json"), &plan_bytes).unwrap();
    setup.close().unwrap();
    moved.close().unwrap();

    grid(root, &["run", "--plan", "plan.json", "--out", "local"]);
    for (name, shard) in [("a", "1/2"), ("b", "2/2")] {
        let worker = root.join(name);
        fs::create_dir(&worker).unwrap();
        fs::write(worker.join("plan.json"), &plan_bytes).unwrap();
        grid(
            &worker,
            &[
                "run",
                "--plan",
                "plan.json",
                "--shard",
                shard,
                "--out",
                "part",
            ],
        );
    }
    grid(
        root,
        &[
            "merge", "--part", "a/part", "--part", "b/part", "--out", "merged",
        ],
    );
    let merged = root.join("merged");
    let report = fs::read(merged.join("bundle.json")).unwrap();
    assert_eq!(report, fs::read(root.join("local/bundle.json")).unwrap());
    let bundle: Value = serde_json::from_slice(&report).unwrap();
    let record = &bundle["runs"][0];
    let path = merged.join(record["checkpoint"]["path"].as_str().unwrap());
    let original = fs::read(&path).unwrap();
    let fork = |branch: &str, ticks: &str| -> Value {
        serde_json::from_slice(&grid(
            root,
            &[
                "fork",
                "--repo",
                "tree",
                "--checkpoint",
                path.to_str().unwrap(),
                "--branch",
                branch,
                "--ticks",
                ticks,
            ],
        ))
        .unwrap()
    };
    let a = fork("short", "2");
    let b = fork("long", "4");
    let pair: Value = serde_json::from_slice(&grid(
        root,
        &[
            "compare",
            "--repo",
            "tree",
            "--left",
            a["branch_id"].as_str().unwrap(),
            "--right",
            b["branch_id"].as_str().unwrap(),
        ],
    ))
    .unwrap();
    assert_eq!(
        pair["common_ancestor_checkpoint_id"],
        record["checkpoint"]["id"]
    );
    assert_eq!(pair["common_ancestor_tick"], 3);
    assert_eq!(pair["independent"], false);
    assert_eq!(pair["left"]["tick"], 5);
    assert_eq!(pair["right"]["tick"], 7);
    assert_eq!(fs::read(path).unwrap(), original);
    assert_eq!(fs::read(merged.join("bundle.json")).unwrap(), report);
}
