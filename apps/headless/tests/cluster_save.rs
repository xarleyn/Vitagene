//! A distributed tick boundary must round-trip like an ordinary headless world.
#![cfg(feature = "network-cluster")]

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use vitagene_persistence::{WorldRepository, read_vgs_file};

fn process(dir: &Path) -> Command {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_vitagene-headless"));
    cli.current_dir(dir)
        .env_remove("VITAGENE_ASSETS_DIR")
        .env_remove("VITAGENE_ASSETS");
    cli
}

fn cluster(dir: &Path, args: &[&str]) -> Output {
    process(dir)
        .args([
            "cluster", "run", "--worker", "local", "--worker", "local", "--verify",
        ])
        .args(args)
        .output()
        .unwrap()
}

fn run(dir: &Path, args: &[&str]) -> Value {
    let out = cluster(dir, args);
    assert!(
        out.status.success(),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn portable_resume_matches_uninterrupted_execution_and_refuses_overwrite() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let initial = run(
        dir,
        &[
            "--scenario",
            "genesis_phototroph",
            "--ticks",
            "3",
            "--save",
            "out/first.vgs",
        ],
    );
    assert_eq!(initial["final_tick"], 3);
    let file = dir.join("out/first.vgs");
    let original = fs::read(&file).unwrap();
    let archive = read_vgs_file(&file, &Default::default()).unwrap();
    let roots = archive.root_manifests().unwrap();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].tick, 3);
    assert!(roots[0].parent_checkpoint_id.is_none());

    let resumed = run(
        dir,
        &[
            "--checkpoint",
            "out/first.vgs",
            "--ticks",
            "5",
            "--save",
            "last.vgs",
        ],
    );
    let whole = run(
        dir,
        &[
            "--scenario",
            "genesis_phototroph",
            "--ticks",
            "8",
            "--save",
            "whole.vgs",
        ],
    );
    assert_eq!(resumed["final_tick"], 8);
    assert_eq!(whole["final_tick"], 8);
    assert!(whole["state_hash"].is_string());
    assert_eq!(resumed["state_hash"], whole["state_hash"]);
    assert_eq!(
        fs::read(dir.join("last.vgs")).unwrap(),
        fs::read(dir.join("whole.vgs")).unwrap()
    );
    let overwrite = cluster(
        dir,
        &[
            "--checkpoint",
            "out/first.vgs",
            "--ticks",
            "1",
            "--save",
            "out/first.vgs",
        ],
    );
    assert!(!overwrite.status.success());
    assert_ne!(overwrite.status.code(), Some(101));
    assert_eq!(fs::read(file).unwrap(), original);
}

#[test]
fn explicit_and_default_repository_selectors_agree() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let initial = process(dir)
        .args([
            "--scenario",
            "genesis_phototroph",
            "--ticks",
            "3",
            "--checkpoint-out",
            "repo",
        ])
        .output()
        .unwrap();
    assert!(
        initial.status.success(),
        "{}",
        String::from_utf8_lossy(&initial.stderr)
    );
    let repo = WorldRepository::open(dir.join("repo")).unwrap();
    let branch = repo.list_branches().unwrap().remove(0);
    let checkpoint = branch.head_checkpoint.unwrap();
    let implicit = run(dir, &["--checkpoint", "repo", "--ticks", "2"]);
    let explicit = run(
        dir,
        &[
            "--checkpoint",
            &format!("repo#{checkpoint}"),
            "--ticks",
            "2",
        ],
    );
    assert_eq!(explicit["final_tick"], 5);
    assert!(implicit["state_hash"].is_string());
    assert_eq!(implicit["state_hash"], explicit["state_hash"]);
    assert_eq!(repo.branch_head(branch.id).unwrap(), Some(checkpoint));
}

#[test]
fn invalid_input_cannot_publish_a_save_or_initialize_an_unknown_store() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("bad.vgs"), b"incomplete").unwrap();
    for source in ["missing", "bad.vgs"] {
        let out = cluster(
            dir,
            &["--checkpoint", source, "--ticks", "1", "--save", "new.vgs"],
        );
        assert!(!out.status.success());
        assert_ne!(out.status.code(), Some(101));
        assert!(!dir.join("new.vgs").exists());
    }
    assert!(!dir.join("missing").exists());
}
