//! Exercise the real CLI and compute a separate single-process reference.

#![cfg(feature = "virtual-cluster")]

use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output};

fn launch(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_vitagene-headless"))
        .current_dir(dir)
        .env_remove("VITAGENE_ASSETS_DIR")
        .env_remove("VITAGENE_ASSETS")
        .args(args)
        .output()
        .unwrap()
}

fn run(dir: &Path, args: &[&str]) -> Value {
    let output = launch(dir, args);
    assert!(
        output.status.success(),
        "{args:?} — {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn reference(dir: &Path) -> String {
    let output = launch(
        dir,
        &[
            "--scenario",
            "genesis_phototroph",
            "--seed",
            "810",
            "--ticks",
            "12",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("state_hash: "))
        .unwrap()
        .to_owned()
}

#[test]
fn transport_faults_have_a_deterministic_commit_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let expected = reference(path);
    for workers in ["1", "2"] {
        let report = run(
            path,
            &[
                "cluster",
                "check",
                "--scenario",
                "genesis_phototroph",
                "--seed",
                "810",
                "--ticks",
                "12",
                "--partitions",
                workers,
                "--transport-seed",
                "97",
                "--max-delay",
                "11",
                "--duplicate",
                "--reorder",
                "--swap-every",
                "2",
            ],
        );
        assert_eq!(report["state_hash"], expected);
        assert!(report["duplicates"].as_u64().unwrap() > 0);
        assert!(report["delayed"].as_u64().unwrap() > 0);
        assert!(report["vm_rounds"].as_u64().unwrap() > 0);
    }
    for (flag, cause) in [("--drop", "dropped"), ("--fail", "worker_failed")] {
        let args = [
            "cluster",
            "check",
            "--ticks",
            "12",
            "--reorder",
            "--duplicate",
            flag,
            "4:1",
        ];
        let failure = launch(path, &args);
        assert_eq!(failure.status.code(), Some(1));
        assert!(failure.stdout.is_empty());
        assert_eq!(launch(path, &args).stderr, failure.stderr);
        let report: Value = serde_json::from_slice(&failure.stderr).unwrap();
        let d = &report["divergence"];
        assert_eq!(d["actual"], cause);
        assert_eq!(d["tick"], 4);
        assert_eq!(d["worker"], 1);
        assert_eq!(d["last_committed_tick"], 3);
        assert_eq!(
            d["last_committed_hash"],
            run(path, &["cluster", "check", "--ticks", "3"])["state_hash"]
        );
    }
}

#[cfg(feature = "network-cluster")]
#[test]
fn tcp_processes_run_distinct_lanes_of_the_same_world() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let expected = reference(path);
    for count in [1, 2, 3] {
        let mut args = vec![
            "cluster",
            "run",
            "--scenario",
            "genesis_phototroph",
            "--seed",
            "810",
            "--ticks",
            "12",
        ];
        for _ in 0..count {
            args.extend(["--worker", "local"]);
        }
        if count == 2 {
            args.push("--verify");
        }
        let report = run(path, &args);
        assert_eq!(report["state_hash"], expected);
        assert_eq!(report["balanced"], true);
        assert_eq!(report["verified_ticks"], if count == 2 { 12 } else { 0 });
        assert!(report["request_payload_bytes"].as_u64().unwrap() > 0);
        assert!(report["reply_payload_bytes"].as_u64().unwrap() > 0);
        let lanes = report["vm_lanes"].as_array().unwrap();
        assert_eq!(lanes.len(), count);
        assert!(lanes.iter().all(|n| n.as_u64().unwrap() > 0));
        assert_eq!(
            lanes.iter().map(|n| n.as_u64().unwrap()).sum::<u64>(),
            8 * report["vm_rounds"].as_u64().unwrap()
        );
    }
}

#[cfg(feature = "network-cluster")]
#[test]
fn broken_socket_leaves_only_complete_saves_and_recovery_matches_the_reference() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let failed = launch(
        path,
        &[
            "cluster",
            "run",
            "--worker",
            "local",
            "--worker",
            "local",
            "--scenario",
            "genesis_phototroph",
            "--seed",
            "810",
            "--ticks",
            "12",
            "--save",
            "world.vgs",
            "--save-every",
            "3",
            "--verify",
            "--disconnect",
            "6:1",
        ],
    );
    assert_eq!(
        failed.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&failed.stderr)
    );
    assert!(failed.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("Тик 6 не завершён"),
        "{}",
        String::from_utf8_lossy(&failed.stderr)
    );
    assert!(!path.join("world.vgs").exists());
    assert!(!path.join("world.tick-6.vgs").exists());
    let resumed = run(
        path,
        &[
            "cluster",
            "run",
            "--worker",
            "local",
            "--checkpoint",
            "world.tick-3.vgs",
            "--ticks",
            "9",
        ],
    );
    assert_eq!(resumed["state_hash"], reference(path));
}

#[test]
fn malformed_plans_cannot_silently_run() {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["cluster", "check", "--fail", "1:1", "--drop", "2:1"][..],
        &["cluster", "check", "--fail", "1"],
        &["cluster", "check", "--ticks", "0"],
        &["cluster", "check", "--partitions", "3"],
        &["cluster", "check", "--ticks", "2", "--ticks", "3"],
        &["cluster", "check", "--fail", "3:9"],
        &["cluster", "check", "--typo"],
        &["cluster", "run", "--worker", "-oProxyCommand=x"],
        &[
            "cluster",
            "run",
            "--worker",
            "local",
            "--checkpoint",
            "wrong",
            "--seed",
            "1",
        ],
        &["cluster", "run", "--worker", "local", "--timeout-ms", "0"],
        &["cluster", "run", "--worker", "local", "--disconnect", "6:0"],
        &["cluster", "run", "--ticks", "2"],
    ] {
        let output = launch(dir.path(), args);
        assert!(matches!(output.status.code(), Some(1 | 2)), "{args:?}");
    }
}

/// Exercise the exact stdin/stdout endpoint invoked by OpenSSH without a server.
#[cfg(feature = "network-cluster")]
#[test]
fn remote_command_accepts_binary_frames_across_multiple_rounds() {
    use std::io::{Read, Write};
    use std::process::Stdio;
    use vitagene_scheduler::virtual_cluster::{execute_vm_request_v1, step_distributed_v1};
    use vitagene_scheduler::{SimConfig, Simulation};

    let mut child = Command::new(env!("CARGO_BIN_EXE_vitagene-headless"))
        .args(["cluster", "worker"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut sender = child.stdin.take().unwrap();
    let mut receiver = child.stdout.take().unwrap();
    let mut hello = [0; 32];
    receiver.read_exact(&mut hello).unwrap();
    sender.write_all(&hello).unwrap();
    let genome = vitagene_genome::assemble("GENE Idle\n HALT\nEND\n").unwrap();
    let mut sim = Simulation::new(SimConfig::default(), &genome).unwrap();
    let mut rounds = 0;
    for _ in 0..8 {
        sim = step_distributed_v1(sim, 1, |mut jobs| {
            rounds += 1;
            let job = jobs.pop().unwrap();
            let mut header = job.tick.to_le_bytes().to_vec();
            header.push(job.worker);
            header.extend(job.lanes.to_le_bytes());
            header.extend((job.payload.len() as u32).to_le_bytes());
            let digest = blake3::Hasher::new()
                .update(&header)
                .update(&job.payload)
                .finalize();
            sender.write_all(&header).unwrap();
            sender.write_all(digest.as_bytes()).unwrap();
            sender.write_all(&job.payload).unwrap();
            sender.flush().unwrap();
            let reply = execute_vm_request_v1(job).unwrap();
            header[13..].copy_from_slice(&(reply.payload.len() as u32).to_le_bytes());
            let digest = blake3::Hasher::new()
                .update(&header)
                .update(&reply.payload)
                .finalize();
            header.extend(digest.as_bytes());
            header.extend(&reply.payload);
            let mut actual = vec![0; header.len()];
            receiver.read_exact(&mut actual).unwrap();
            assert_eq!(actual, header);
            Ok(vec![reply])
        })
        .unwrap();
    }
    assert!(rounds > 1);
    drop(sender);
    assert!(child.wait().unwrap().success());
}
