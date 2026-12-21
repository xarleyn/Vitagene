//! End-to-end tests for the headless reproducibility pack: metrics series,
//! replay JSONL, v2 checkpoint export, artifact refs, experiment bundle v1 and
//! verify commands (success and tamper failures).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use vitagene_replay::{export_replay_jsonl, import_replay_jsonl};

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_vitagene-headless"))
}

fn run_ok(args: &[&str]) -> String {
    let output = binary().args(args).output().expect("run headless binary");
    assert!(
        output.status.success(),
        "headless failed with {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn run_fail(args: &[&str]) -> (i32, String, String) {
    let output = binary().args(args).output().expect("run headless binary");
    assert!(
        !output.status.success(),
        "expected nonzero exit\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn scenario(name: &str) -> String {
    format!(
        "{}/../../assets/scenarios/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_files(&path, out);
            } else if path.is_file() {
                out.push(path);
            }
        }
    }
}

#[test]
fn cli_metrics_series_is_canonical_with_units_and_explicit_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("metrics-a.json");
    let b = dir.path().join("metrics-b.json");
    let dark = scenario("dark_starvation.json");
    let common = [
        "--scenario",
        &dark,
        "--ticks",
        "180",
        "--summary-every",
        "0",
        "--no-timing",
    ];
    let mut args_a = common.to_vec();
    args_a.extend(["--metrics-out", a.to_str().unwrap()]);
    let mut args_b = common.to_vec();
    args_b.extend(["--metrics-out", b.to_str().unwrap()]);
    let _ = run_ok(&args_a);
    let _ = run_ok(&args_b);
    let bytes_a = fs::read(&a).unwrap();
    let bytes_b = fs::read(&b).unwrap();
    assert_eq!(bytes_a, bytes_b, "metrics bytes are deterministic");
    assert!(bytes_a.ends_with(b"\n"));

    let value: Value = serde_json::from_slice(&bytes_a).unwrap();
    assert_eq!(value["schema"], "vitagene.metrics-series");
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["sample_interval_ticks"], 60);
    assert_eq!(value["engine"]["seed"], 7);
    assert_eq!(value["engine"]["ticks"], 180);
    assert_eq!(
        value["units"]["median_energy_raw"],
        "Q16.16 raw (energy units)"
    );
    assert_eq!(value["units"]["mean_age_ticks"], "ticks");
    let samples = value["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 3);
    assert_eq!(samples[0]["tick"], 60);
    assert_eq!(samples[0]["cell_count"], 8);
    assert_eq!(samples[0]["diversity_raw"], 8192);
    assert_eq!(samples[1]["tick"], 120);
    assert_eq!(samples[1]["cell_count"], 0);
    assert!(samples[1]["median_energy_raw"].is_null());
    let reasons = samples[1]["unavailable"].as_object().unwrap();
    assert!(
        reasons["median_energy_raw"]
            .as_str()
            .unwrap()
            .contains("no living cells")
    );
    assert!(samples[2]["median_birth_depth_raw"].is_null());
    assert_eq!(samples[2]["tick"], 180);
    let unavailable_metrics = value["unavailable_metrics"].as_array().unwrap();
    assert!(unavailable_metrics.len() >= 3);
    assert!(unavailable_metrics.iter().all(|entry| {
        entry["reason"]
            .as_str()
            .unwrap()
            .starts_with("Unavailable:")
    }));
}

#[test]
fn cli_artifacts_without_checkpoint_writes_auto_manifest_and_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let metrics_path = dir.path().join("metrics.json");
    let artifacts = dir.path().join("artifacts.json");
    let _ = run_ok(&[
        "--seed",
        "42",
        "--ticks",
        "5",
        "--cells",
        "1",
        "--width",
        "8",
        "--height",
        "8",
        "--summary-every",
        "0",
        "--no-timing",
        "--metrics-out",
        metrics_path.to_str().unwrap(),
        "--artifacts-out",
        artifacts.to_str().unwrap(),
    ]);
    let auto_manifest = dir.path().join("artifacts.json.manifest.json");
    assert!(auto_manifest.is_file());
    let value: Value = serde_json::from_slice(&fs::read(&artifacts).unwrap()).unwrap();
    assert!(value["checkpoint"].is_null());
    assert!(
        value["unavailable"]["checkpoint"]
            .as_str()
            .unwrap()
            .contains("--checkpoint-out")
    );
    assert_eq!(value["manifest"]["path"], "artifacts.json.manifest.json");
    let _ = run_ok(&["--verify-artifacts", artifacts.to_str().unwrap()]);
}

#[test]
fn cli_replay_jsonl_is_canonical_and_roundtrips_into_replay_log() {
    let dir = tempfile::tempdir().unwrap();
    let replay_a = dir.path().join("replay-a.jsonl");
    let replay_b = dir.path().join("replay-b.jsonl");
    let manifest = dir.path().join("manifest.json");
    let common = [
        "--seed",
        "42",
        "--ticks",
        "60",
        "--cells",
        "4",
        "--summary-every",
        "0",
        "--no-timing",
        "--report-json",
        manifest.to_str().unwrap(),
    ];
    let mut args_a = common.to_vec();
    args_a.extend(["--replay-out", replay_a.to_str().unwrap()]);
    let mut args_b = common.to_vec();
    args_b.extend(["--replay-out", replay_b.to_str().unwrap()]);
    let _ = run_ok(&args_a);
    let _ = run_ok(&args_b);
    let text_a = fs::read_to_string(&replay_a).unwrap();
    let text_b = fs::read_to_string(&replay_b).unwrap();
    assert_eq!(text_a, text_b, "replay JSONL is deterministic");
    assert!(text_a.ends_with('\n'));

    let log = import_replay_jsonl(&text_a).expect("import replay JSONL");
    assert_eq!(export_replay_jsonl(&log).unwrap(), text_a);
    let manifest: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(manifest["schema"], "vitagene.run-manifest");
    assert_eq!(manifest["schema_version"], 1);
    assert_eq!(
        log.total_records(),
        manifest["replay"]["total_records"].as_u64().unwrap()
    );
    assert_eq!(log.cursor(), manifest["replay"]["cursor"].as_u64().unwrap());
    assert_eq!(
        log.next_seq(),
        manifest["replay"]["next_seq"].as_u64().unwrap()
    );
    let first = log.records().next().expect("at least one journal record");
    assert_eq!(first.seq, 0);
    assert_eq!(first.tick.get(), 0);
}

#[test]
fn cli_checkpoint_artifacts_verify_success_and_tamper_fail_nonzero() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let manifest = root.join("manifest.json");
    let metrics = root.join("metrics.json");
    let replay = root.join("replay.jsonl");
    let hash_checks = root.join("hash_checks.json");
    let checkpoint = root.join("checkpoint");
    let artifacts = root.join("artifacts.json");
    let _ = run_ok(&[
        "--seed",
        "42",
        "--ticks",
        "120",
        "--cells",
        "8",
        "--summary-every",
        "0",
        "--no-timing",
        "--report-json",
        manifest.to_str().unwrap(),
        "--metrics-out",
        metrics.to_str().unwrap(),
        "--replay-out",
        replay.to_str().unwrap(),
        "--hash-checks",
        hash_checks.to_str().unwrap(),
        "--hash-every",
        "20",
        "--checkpoint-out",
        checkpoint.to_str().unwrap(),
        "--artifacts-out",
        artifacts.to_str().unwrap(),
    ]);
    let manifest_value: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    let artifacts_value: Value = serde_json::from_slice(&fs::read(&artifacts).unwrap()).unwrap();
    assert_eq!(artifacts_value["schema"], "vitagene.run-artifacts");
    assert_eq!(artifacts_value["schema_version"], 1);
    assert_eq!(
        artifacts_value["run"]["state_hash"],
        manifest_value["state_hash"]
    );
    for (key, file) in [
        ("manifest", &manifest),
        ("metrics", &metrics),
        ("replay", &replay),
        ("hash_checks", &hash_checks),
    ] {
        let bytes = fs::read(file).unwrap();
        assert_eq!(
            artifacts_value[key]["blake3"],
            blake3::hash(&bytes).to_hex().as_str()
        );
        assert_eq!(artifacts_value[key]["size_bytes"], bytes.len() as u64);
        assert_eq!(
            artifacts_value[key]["path"],
            file.file_name().unwrap().to_str().unwrap()
        );
    }
    assert_eq!(artifacts_value["checkpoint"]["snapshot_schema_version"], 2);
    assert_eq!(
        artifacts_value["checkpoint"]["state_hash"],
        manifest_value["state_hash"]
    );
    assert_ne!(
        artifacts_value["checkpoint"]["manifest_state_hash"],
        artifacts_value["checkpoint"]["state_hash"]
    );

    let verify_report = root.join("verify.json");
    let stdout = run_ok(&[
        "--verify-artifacts",
        artifacts.to_str().unwrap(),
        "--verify-report",
        verify_report.to_str().unwrap(),
    ]);
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["schema"], "vitagene.verify-report");
    assert_eq!(report["status"], "ok");
    assert_eq!(report["restored_state_hash"], manifest_value["state_hash"]);
    assert_eq!(report["failures"].as_array().unwrap().len(), 0);
    assert!(report["verified_files"].as_u64().unwrap() >= 4);

    // A mismatched run binding must fail even if all content hashes still match.
    let mut wrong_run = artifacts_value.clone();
    wrong_run["run"]["genesis_binding_v1"] = Value::String("00".repeat(32));
    let wrong_path = root.join("wrong-run.json");
    fs::write(&wrong_path, serde_json::to_vec(&wrong_run).unwrap()).unwrap();
    let (_, stdout, _) = run_fail(&["--verify-artifacts", wrong_path.to_str().unwrap()]);
    let wrong_report: Value = serde_json::from_str(&stdout).unwrap();
    let failures = wrong_report["failures"].as_array().unwrap();
    for code in [
        "manifest_invalid",
        "replay_roundtrip_failed",
        "genesis_mismatch",
    ] {
        assert!(
            failures.iter().any(|failure| failure == code),
            "{wrong_report}"
        );
    }

    // Tamper a referenced file: verify fails nonzero and writes machine report.
    let original_metrics = fs::read(&metrics).unwrap();
    let mut tampered = original_metrics.clone();
    tampered.push(b' ');
    fs::write(&metrics, &tampered).unwrap();
    let (code, _stdout, stderr) = run_fail(&["--verify-artifacts", artifacts.to_str().unwrap()]);
    assert_ne!(code, 0, "stderr: {stderr}");
    let failure_report: Value =
        serde_json::from_slice(&fs::read(root.join("artifacts.json.verify.json")).unwrap())
            .unwrap();
    assert_eq!(failure_report["status"], "failed");
    assert!(
        failure_report["failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "file_hash_mismatch")
    );
    assert!(
        failure_report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|check| check["name"] == "file:metrics:blake3" && check["ok"] == false)
    );
    fs::write(&metrics, &original_metrics).unwrap();

    // Tamper a checkpoint CAS object: health/restore check fails nonzero.
    let mut object_files = Vec::new();
    collect_files(&checkpoint.join("objects"), &mut object_files);
    object_files.sort();
    assert!(!object_files.is_empty());
    let target_object = &object_files[0];
    let original_object = fs::read(target_object).unwrap();
    fs::write(target_object, b"corrupted checkpoint object").unwrap();
    let (_code, _stdout, _stderr) = run_fail(&["--verify-artifacts", artifacts.to_str().unwrap()]);
    let failure_report: Value =
        serde_json::from_slice(&fs::read(root.join("artifacts.json.verify.json")).unwrap())
            .unwrap();
    assert_eq!(failure_report["status"], "failed");
    assert!(
        failure_report["failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "checkpoint_unhealthy" || value == "checkpoint_load_failed")
    );
    fs::write(target_object, original_object).unwrap();

    // Tamper recorded state_hash in artifacts report: restore comparison fails.
    let mut edited = serde_json::from_slice::<Value>(&fs::read(&artifacts).unwrap()).unwrap();
    let other_hash = "0".repeat(64);
    edited["run"]["state_hash"] = Value::String(other_hash.clone());
    edited["checkpoint"]["state_hash"] = Value::String(other_hash);
    fs::write(&artifacts, serde_json::to_string_pretty(&edited).unwrap()).unwrap();
    let (_code, _stdout, _stderr) = run_fail(&["--verify-artifacts", artifacts.to_str().unwrap()]);
    let failure_report: Value =
        serde_json::from_slice(&fs::read(root.join("artifacts.json.verify.json")).unwrap())
            .unwrap();
    assert_eq!(failure_report["status"], "failed");
    assert!(
        failure_report["failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "state_hash_mismatch")
    );
}

fn run_full_pack(dir: &Path, with_docs: bool) {
    let manifest = dir.join("manifest.json");
    let metrics = dir.join("metrics.json");
    let replay = dir.join("replay.jsonl");
    let hash_checks = dir.join("hash_checks.json");
    let checkpoint = dir.join("checkpoint");
    let artifacts = dir.join("artifacts.json");
    let bundle = dir.join("bundle.json");
    let pre = dir.join("pre_registration.json");
    let device = dir.join("device_info.json");
    let mut args: Vec<String> = vec![
        "--seed".into(),
        "42".into(),
        "--ticks".into(),
        "120".into(),
        "--cells".into(),
        "8".into(),
        "--summary-every".into(),
        "0".into(),
        "--no-timing".into(),
        "--report-json".into(),
        manifest.to_string_lossy().into_owned(),
        "--metrics-out".into(),
        metrics.to_string_lossy().into_owned(),
        "--replay-out".into(),
        replay.to_string_lossy().into_owned(),
        "--hash-checks".into(),
        hash_checks.to_string_lossy().into_owned(),
        "--hash-every".into(),
        "20".into(),
        "--checkpoint-out".into(),
        checkpoint.to_string_lossy().into_owned(),
        "--artifacts-out".into(),
        artifacts.to_string_lossy().into_owned(),
        "--bundle-out".into(),
        bundle.to_string_lossy().into_owned(),
    ];
    if with_docs {
        fs::write(
            &pre,
            r#"{"schema_version":1,"hypothesis":"deterministic bundle test"}"#,
        )
        .unwrap();
        fs::write(&device, r#"{"schema_version":1,"label":"test-device"}"#).unwrap();
        args.extend([
            "--pre-registration".into(),
            pre.to_string_lossy().into_owned(),
            "--device-info".into(),
            device.to_string_lossy().into_owned(),
        ]);
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let _ = run_ok(&refs);
}

#[test]
fn cli_experiment_bundle_v1_is_deterministic_and_verifiable() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    run_full_pack(&a, false);
    run_full_pack(&b, false);
    for name in [
        "bundle.json",
        "artifacts.json",
        "metrics.json",
        "replay.jsonl",
    ] {
        assert_eq!(
            fs::read(a.join(name)).unwrap(),
            fs::read(b.join(name)).unwrap(),
            "{name} differs across reruns"
        );
    }
    let bundle_bytes = fs::read(a.join("bundle.json")).unwrap();
    assert!(bundle_bytes.ends_with(b"\n"));
    let bundle: Value = serde_json::from_slice(&bundle_bytes).unwrap();
    assert_eq!(bundle["schema"], "vitagene.experiment-bundle");
    assert_eq!(bundle["schema_version"], 1);
    assert_eq!(bundle["bundle_id"].as_str().unwrap().len(), 64);
    assert_eq!(bundle["run"]["seed"], 42);
    assert_eq!(bundle["run"]["ticks"], 120);
    let manifest: Value =
        serde_json::from_slice(&fs::read(a.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(bundle["run"]["state_hash"], manifest["state_hash"]);
    assert_eq!(
        bundle["manifest"]["embedded"]["schema"],
        "vitagene.run-manifest"
    );
    assert_eq!(bundle["scenario"]["schema_version"], 1);
    assert_eq!(bundle["config"]["schema_version"], 1);
    assert_eq!(bundle["config"]["snapshot_schema_version"], 2);
    assert_eq!(
        bundle["genomes"][0]["source_blake3"],
        manifest["genomes"][0]["source_blake3"]
    );
    assert!(
        bundle["journal"]["summary"]["total_records"]
            .as_u64()
            .unwrap()
            >= 1
    );
    assert_eq!(bundle["hash_checks"]["status"], "Present");
    assert_eq!(bundle["metrics"]["status"], "Present");
    assert_eq!(bundle["checkpoint"]["status"], "Present");
    assert_eq!(bundle["artifacts"]["status"], "Present");
    assert_eq!(bundle["pre_registration"]["status"], "Unavailable");
    assert!(
        bundle["pre_registration"]["reason"]
            .as_str()
            .unwrap()
            .contains("--pre-registration")
    );
    assert_eq!(bundle["device_info"]["status"], "Unavailable");

    let verify_path = a.join("bundle-verify.json");
    let stdout = run_ok(&[
        "--verify-bundle",
        a.join("bundle.json").to_str().unwrap(),
        "--verify-report",
        verify_path.to_str().unwrap(),
    ]);
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["status"], "ok");
    assert_eq!(report["restored_state_hash"], manifest["state_hash"]);
    assert_eq!(report["failures"].as_array().unwrap().len(), 0);

    // Tamper bundle state_hash: bundle_id mismatch -> nonzero + report.
    let mut tampered = bundle.clone();
    tampered["run"]["state_hash"] = Value::String("f".repeat(64));
    let tampered_path = a.join("bundle-tampered.json");
    fs::write(
        &tampered_path,
        serde_json::to_string_pretty(&tampered).unwrap(),
    )
    .unwrap();
    let (_code, _stdout, _stderr) = run_fail(&["--verify-bundle", tampered_path.to_str().unwrap()]);
    let failure_report: Value =
        serde_json::from_slice(&fs::read(a.join("bundle-tampered.json.verify.json")).unwrap())
            .unwrap();
    assert_eq!(failure_report["status"], "failed");
    assert!(
        failure_report["failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "bundle_id_mismatch")
    );

    // Tamper metrics file referenced by bundle: file hash/verify fails nonzero.
    let metrics = a.join("metrics.json");
    let original = fs::read(&metrics).unwrap();
    fs::write(&metrics, b"{}").unwrap();
    let (_code, _stdout, _stderr) =
        run_fail(&["--verify-bundle", a.join("bundle.json").to_str().unwrap()]);
    let failure_report: Value =
        serde_json::from_slice(&fs::read(a.join("bundle.json.verify.json")).unwrap()).unwrap();
    assert!(failure_report["failures"].as_array().unwrap().len() >= 2);
    fs::write(&metrics, original).unwrap();

    // Bundle with provided pre-registration/device info verifies including
    // document hashes.
    let c = dir.path().join("c");
    fs::create_dir_all(&c).unwrap();
    run_full_pack(&c, true);
    let c_bundle: Value =
        serde_json::from_slice(&fs::read(c.join("bundle.json")).unwrap()).unwrap();
    assert_eq!(c_bundle["pre_registration"]["status"], "Provided");
    assert_eq!(c_bundle["pre_registration"]["schema_version"], 1);
    assert_eq!(c_bundle["device_info"]["status"], "Provided");
    let _ = run_ok(&["--verify-bundle", c.join("bundle.json").to_str().unwrap()]);
    fs::write(c.join("pre_registration.json"), b"changed").unwrap();
    let (_code, _stdout, _stderr) =
        run_fail(&["--verify-bundle", c.join("bundle.json").to_str().unwrap()]);
    let failure_report: Value =
        serde_json::from_slice(&fs::read(c.join("bundle.json.verify.json")).unwrap()).unwrap();
    assert!(
        failure_report["failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "file_hash_mismatch")
    );
}
