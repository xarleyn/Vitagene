//! End-to-end CLI tests for `vitagene-headless replay`.

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use vitagene_persistence::WorldRepository;
use vitagene_protocol::WorldSnapshotV2;
use vitagene_replay::{
    ExternalInputKind, HashCheckFile, InputRecord, Phase, ReplayLog, export_replay_jsonl,
    import_replay_jsonl,
};

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_vitagene-headless"))
}

fn run_ok(args: &[&str]) -> String {
    let output = binary().args(args).output().expect("run headless binary");
    assert!(
        output.status.success(),
        "headless failed with {:?}\nargs: {args:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn run_fail(args: &[&str]) -> (String, String) {
    let output = binary().args(args).output().expect("run headless binary");
    assert!(
        !output.status.success(),
        "expected nonzero exit\nargs: {args:?}\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn head_snapshot(path: &Path) -> WorldSnapshotV2 {
    let repo = WorldRepository::open(path).unwrap();
    let id = repo.list_branches().unwrap()[0].head_checkpoint.unwrap();
    repo.load_checkpoint_v2(id).unwrap()
}

fn original_run(dir: &Path, ticks: &str) -> (String, String, String) {
    let checks = dir.join(format!("checks-{ticks}.json"));
    let replay = dir.join(format!("replay-{ticks}.jsonl"));
    let manifest = dir.join(format!("manifest-{ticks}.json"));
    let _ = run_ok(&[
        "--seed",
        "42",
        "--cells",
        "4",
        "--ticks",
        ticks,
        "--summary-every",
        "0",
        "--hash-checks",
        checks.to_str().unwrap(),
        "--hash-every",
        "10",
        "--replay-out",
        replay.to_str().unwrap(),
        "--report-json",
        manifest.to_str().unwrap(),
        "--no-timing",
    ]);
    (
        checks.to_string_lossy().into_owned(),
        replay.to_string_lossy().into_owned(),
        manifest.to_string_lossy().into_owned(),
    )
}

#[test]
fn four_shoals_uses_effective_geometry_in_the_manifest_and_replay() {
    let dir = tempfile::tempdir().unwrap();
    let scenario = dir.path().join("shoals.json");
    let journal = dir.path().join("journal.jsonl");
    let manifest = dir.path().join("manifest.json");
    let report = dir.path().join("replay.json");
    let genome = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/genomes/reference/g0_phototroph.asm");
    let mut input = serde_json::json!({
        "schema_version": 2,
        "founder_layout": "four_shoals",
        "founder_roster": "lagoon",
        "world_width_cells": 40,
        "world_height_cells": 40,
        "initial_cells": 4,
        "cell_size_q16": 131072,
        "founder_spacing_q16": 393216
    });
    fs::write(&scenario, input.to_string()).unwrap();
    let common = [
        "--scenario",
        scenario.to_str().unwrap(),
        "--width",
        "128",
        "--height",
        "64",
        "--cells",
        "9",
        "--ticks",
        "3",
        "--genome",
        genome.to_str().unwrap(),
    ];
    let mut args = common.to_vec();
    args.extend([
        "--report-json",
        manifest.to_str().unwrap(),
        "--replay-out",
        journal.to_str().unwrap(),
        "--no-timing",
    ]);
    run_ok(&args);
    let original = read_json(&manifest);
    let positions = original["world"]["founder_positions_q16"]
        .as_array()
        .unwrap();
    assert_eq!(positions.len(), 9);
    assert_eq!(positions[0]["x_q16"], 85 * 65_536);
    assert_eq!(positions[0]["y_q16"], 41 * 65_536);
    assert_eq!(positions[8]["x_q16"], 171 * 65_536);
    assert_eq!(positions[8]["y_q16"], 84 * 65_536);
    assert_eq!(original["genomes"].as_array().unwrap().len(), 1);
    let mut replay = vec!["replay"];
    replay.extend(common);
    replay.extend([
        "--journal",
        journal.to_str().unwrap(),
        "--json-out",
        report.to_str().unwrap(),
    ]);
    run_ok(&replay);
    let replayed = read_json(&report);
    assert_eq!(replayed["status"], "compatible");
    assert_eq!(replayed["final_state_hash"], original["state_hash"]);

    // Explicit coordinates belong to their original slots. A CLI genome
    // override still discards them for older scenarios.
    input.as_object_mut().unwrap().remove("founder_roster");
    input["founders"] = serde_json::json!([{"genome": genome, "count": 4}]);
    input["founder_positions_q16"] = serde_json::json!([[0, 0], [1, 1], [2, 2], [3, 3]]);
    fs::write(&scenario, input.to_string()).unwrap();
    let (_, stderr) = run_fail(&common);
    assert!(stderr.contains("four_shoals conflicts with founder_positions_q16"));
    input["founder_layout"] = "explicit".into();
    fs::write(&scenario, input.to_string()).unwrap();
    run_ok(&args);
    let lattice = read_json(&manifest);
    assert_eq!(
        lattice["world"]["founder_positions_q16"][0]["x_q16"],
        122 * 65_536
    );
    assert_ne!(lattice["genesis_digest"], original["genesis_digest"]);
}

#[test]
fn cli_replay_genesis_journal_matches_original_hash_checks_and_report_is_deterministic() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (checks, replay, manifest) = original_run(root, "40");
    let checks_path = Path::new(&checks);
    let manifest_value = read_json(Path::new(&manifest));

    let report_a = root.join("report-a.json");
    let report_b = root.join("report-b.json");
    let actual_checks_a = root.join("actual-a.json");
    let actual_checks_b = root.join("actual-b.json");
    let base = [
        "replay",
        "--seed",
        "42",
        "--cells",
        "4",
        "--ticks",
        "40",
        "--journal",
        &replay,
        "--hash-checks",
        &checks,
    ];
    let run = |report: &Path, actual: &Path| {
        let mut args = base.to_vec();
        let report_s = report.to_string_lossy().into_owned();
        let actual_s = actual.to_string_lossy().into_owned();
        args.extend([
            "--json-out",
            report_s.as_str(),
            "--hash-checks-out",
            actual_s.as_str(),
        ]);
        let owned: Vec<String> = args.iter().map(|value| (*value).to_owned()).collect();
        run_ok(&owned.iter().map(String::as_str).collect::<Vec<_>>())
    };
    run(&report_a, &actual_checks_a);
    run(&report_b, &actual_checks_b);

    assert_eq!(
        fs::read(&report_a).unwrap(),
        fs::read(&report_b).unwrap(),
        "replay JSON report is deterministic"
    );
    assert_eq!(
        fs::read(&actual_checks_a).unwrap(),
        fs::read(checks_path).unwrap(),
        "actual replay checks match original hash-check file bytes"
    );
    assert_eq!(
        fs::read(&actual_checks_a).unwrap(),
        fs::read(&actual_checks_b).unwrap()
    );
    let report = read_json(&report_a);
    assert_eq!(report["schema"], "vitagene.replay-report");
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["status"], "compatible");
    assert_eq!(report["compatible"], true);
    assert_eq!(report["start_tick"], 0);
    assert_eq!(report["end_tick"], 40);
    assert_eq!(report["applied_input_count"], 0);
    assert!(report["first_mismatching_check"].is_null());
    assert!(
        report["honesty_caveat"]
            .as_str()
            .unwrap()
            .contains("NOT necessarily the first divergent tick")
    );
    assert_eq!(
        report["final_state_hash"].as_str().unwrap(),
        manifest_value["state_hash"].as_str().unwrap()
    );
    assert_eq!(report["compatibility"]["mode"], "exact_replay");
    assert_eq!(report["compatibility"]["compatible"], true);
}

#[test]
fn single_founder_replay_binds_the_program_and_rejects_unverified_legacy_journals() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/scenarios/genesis_phototroph.json"
    );
    let g1 = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/genomes/reference/g1_dark_response.asm"
    );
    let current = root.join("current.jsonl");
    let legacy = root.join("legacy.jsonl");
    let legacy_checkpoint = root.join("legacy-checkpoint");
    let checks = root.join("checks.json");
    let manifest = root.join("manifest.json");
    run_ok(&[
        "--scenario",
        scenario,
        "--replay-out",
        current.to_str().unwrap(),
        "--report-json",
        manifest.to_str().unwrap(),
        "--hash-checks",
        checks.to_str().unwrap(),
        "--hash-every",
        "60",
    ]);
    let new_manifest = read_json(&manifest);
    let text = fs::read_to_string(&current).unwrap();
    let binding = import_replay_jsonl(&text)
        .unwrap()
        .genesis_binding_v1_hex()
        .unwrap();
    assert_eq!(new_manifest["genesis_binding_v1"], binding);
    let replay = [
        "replay",
        "--scenario",
        scenario,
        "--ticks",
        "120",
        "--journal",
        current.to_str().unwrap(),
    ];
    run_ok(&replay);
    let mut foreign = replay.to_vec();
    foreign.extend(["--genome", g1]);
    let failure: Value = serde_json::from_str(&run_fail(&foreign).0).unwrap();
    assert_eq!(failure["error"]["code"], "genesis_mismatch");
    assert_eq!(failure["compatible"], false);
    assert_eq!(failure["replayed_ticks"], 0);

    run_ok(&[
        "--scenario",
        scenario,
        "--export-profile",
        "legacy-v11",
        "--replay-out",
        legacy.to_str().unwrap(),
        "--report-json",
        manifest.to_str().unwrap(),
        "--checkpoint-out",
        legacy_checkpoint.to_str().unwrap(),
    ]);
    let old_manifest = read_json(&manifest);
    assert!(old_manifest.get("genesis_binding_v1").is_none());
    assert_eq!(old_manifest["state_hash"], new_manifest["state_hash"]);
    assert!(
        head_snapshot(&legacy_checkpoint)
            .scheduler
            .long_state
            .is_none()
    );
    let old_text = fs::read_to_string(&legacy).unwrap();
    assert!(
        import_replay_jsonl(&old_text)
            .unwrap()
            .genesis_binding_v1()
            .is_none()
    );
    assert_eq!(text.lines().nth(1), old_text.lines().nth(1));
    let mut old = vec![
        "replay",
        "--scenario",
        scenario,
        "--ticks",
        "120",
        "--journal",
        legacy.to_str().unwrap(),
    ];
    let failure: Value = serde_json::from_str(&run_fail(&old).0).unwrap();
    assert_eq!(failure["status"], "error");
    assert_eq!(failure["error"]["code"], "unverified_genesis");
    assert_eq!(failure["compatible"], false);
    let continued = root.join("legacy-replayed");
    old.extend([
        "--export-profile",
        "legacy-v11",
        "--checkpoint-out",
        continued.to_str().unwrap(),
    ]);
    let failure: Value = serde_json::from_str(&run_fail(&old).0).unwrap();
    assert_eq!(failure["error"]["code"], "unverified_genesis");
    assert!(!continued.exists());
    old.extend(["--hash-checks", checks.to_str().unwrap()]);
    run_ok(&old);
    assert_eq!(head_snapshot(&continued), head_snapshot(&legacy_checkpoint));
    old.extend(["--genome", g1]);
    let failure: Value = serde_json::from_str(&run_fail(&old).0).unwrap();
    assert_eq!(failure["first_mismatching_check"]["tick"], 60);
}

#[test]
fn gas_worlds_require_complete_exports_from_genesis_and_checkpoint() {
    for (ruleset, scenario) in [
        (4, "scenarios/filter_bay.json"),
        (5, "scenarios/sunlit_refuge.json"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let checkpoint = dir.path().join("start");
        let journal = dir.path().join("journal.jsonl");
        let rejected = dir.path().join("rejected");
        let continued = dir.path().join("continued");
        let direct = dir.path().join("direct");
        let start = checkpoint.to_str().unwrap();
        let log = journal.to_str().unwrap();
        let output = run_ok(&[
            "--scenario",
            scenario,
            "--ticks",
            "6",
            "--gas-region",
            "0,0",
            "--checkpoint-out",
            start,
            "--replay-out",
            log,
        ]);
        assert!(output.contains("gas: scope=0,0 "));
        let saved = head_snapshot(&checkpoint);
        assert_eq!(saved.world_config.ruleset_version, ruleset);
        assert!(saved.world_config.gas_cycle.is_some());
        assert!(saved.scheduler.long_state.is_some());

        for mut args in [
            vec!["--scenario", scenario],
            vec!["replay", "--scenario", scenario, "--journal", log],
            vec!["replay", "--checkpoint", start],
        ] {
            args.extend([
                "--ticks",
                "12",
                "--export-profile",
                "legacy-v11",
                "--checkpoint-out",
                rejected.to_str().unwrap(),
            ]);
            let (stdout, stderr) = run_fail(&args);
            assert!(
                stderr.contains(&format!(
                    "ruleset {ruleset} requires --export-profile current"
                )),
                "{stderr}"
            );
            if args[0] == "replay" {
                let report: Value = serde_json::from_str(&stdout).unwrap();
                assert_eq!(report["error"]["code"], "unsupported_export_profile");
                assert_eq!(report["replayed_ticks"], 0);
            }
            assert!(!rejected.exists());
        }

        let (_, stderr) = run_fail(&["replay", "--checkpoint", start, "--gas-region", "0,0"]);
        assert!(stderr.contains("replay does not support --gas-region"));
        run_ok(&[
            "replay",
            "--checkpoint",
            start,
            "--ticks",
            "12",
            "--checkpoint-out",
            continued.to_str().unwrap(),
        ]);
        run_ok(&[
            "--scenario",
            scenario,
            "--ticks",
            "12",
            "--checkpoint-out",
            direct.to_str().unwrap(),
        ]);
        assert_eq!(head_snapshot(&checkpoint), saved);
        assert_eq!(head_snapshot(&continued), head_snapshot(&direct));
    }
}

#[test]
fn empty_journal_cannot_establish_genesis_without_a_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.jsonl");
    fs::write(
        &path,
        export_replay_jsonl(&ReplayLog::with_default_limits()).unwrap(),
    )
    .unwrap();
    let (stdout, _) = run_fail(&["replay", "--journal", path.to_str().unwrap()]);
    let failure: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(failure["error"]["code"], "unverified_genesis");
    assert_eq!(failure["compatible"], false);
}

#[test]
fn cli_replay_mid_checkpoint_matches_original_subset_and_checkpoint_continuation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (checks, replay, manifest_60) = original_run(root, "60");
    let manifest_60_value = read_json(Path::new(&manifest_60));

    let ckpt_30 = root.join("ckpt-30");
    let _ = run_ok(&[
        "--seed",
        "42",
        "--cells",
        "4",
        "--ticks",
        "30",
        "--summary-every",
        "0",
        "--checkpoint-out",
        ckpt_30.to_str().unwrap(),
    ]);

    let ckpt_30_s = ckpt_30.to_string_lossy().into_owned();
    let report_path = root.join("mid-report.json");
    let actual_checks = root.join("mid-actual.json");
    let ckpt_60 = root.join("ckpt-60-replayed");
    let report_s = report_path.to_string_lossy().into_owned();
    let actual_s = actual_checks.to_string_lossy().into_owned();
    let ckpt_60_s = ckpt_60.to_string_lossy().into_owned();
    let _ = run_ok(&[
        "replay",
        "--checkpoint",
        &ckpt_30_s,
        "--journal",
        &replay,
        "--hash-checks",
        &checks,
        "--ticks",
        "60",
        "--json-out",
        &report_s,
        "--hash-checks-out",
        &actual_s,
        "--checkpoint-out",
        &ckpt_60_s,
    ]);
    let report = read_json(&report_path);
    assert_eq!(report["status"], "compatible", "{report}");
    let ckpt_60_direct = root.join("ckpt-60-direct");
    run_ok(&[
        "--seed",
        "42",
        "--cells",
        "4",
        "--ticks",
        "60",
        "--checkpoint-out",
        ckpt_60_direct.to_str().unwrap(),
    ]);
    let mid = head_snapshot(&ckpt_30);
    let continued = head_snapshot(&ckpt_60);
    let direct = head_snapshot(&ckpt_60_direct);
    assert!(
        !mid.scheduler
            .long_state
            .unwrap()
            .cell_instructions
            .is_empty()
    );
    assert!(continued.scheduler.long_state.is_some());
    assert_eq!(continued.scheduler.long_state, direct.scheduler.long_state);
    assert_eq!(
        continued.state_root_v2().unwrap().root(),
        direct.state_root_v2().unwrap().root()
    );
    assert_eq!(report["compatible"], true);
    assert_eq!(report["start_tick"], 30);
    assert_eq!(report["end_tick"], 60);
    assert_eq!(report["ignored_prefix_check_count"], 2);
    assert_eq!(report["applied_input_count"], 0);
    assert!(report["first_mismatching_check"].is_null());
    assert_eq!(
        report["final_state_hash"].as_str().unwrap(),
        manifest_60_value["state_hash"].as_str().unwrap()
    );
    let actual: HashCheckFile =
        HashCheckFile::from_json(&fs::read_to_string(&actual_checks).unwrap()).unwrap();
    let actual_ticks: Vec<u64> = actual.checks.iter().map(|check| check.tick).collect();
    assert_eq!(actual_ticks, vec![30, 40, 50, 60]);
    let expected = HashCheckFile::from_json(&fs::read_to_string(&checks).unwrap()).unwrap();
    for actual_check in &actual.checks {
        let expected_check = expected
            .checks
            .iter()
            .find(|check| check.tick == actual_check.tick)
            .expect("original check at tick");
        assert_eq!(actual_check.hash, expected_check.hash);
    }

    // Continue from the checkpoint produced by replaying to tick 60.
    let report_continue = root.join("continue-report.json");
    let report_continue_s = report_continue.to_string_lossy().into_owned();
    let _ = run_ok(&[
        "replay",
        "--checkpoint",
        &ckpt_60_s,
        "--journal",
        &replay,
        "--hash-checks",
        &checks,
        "--ticks",
        "60",
        "--json-out",
        &report_continue_s,
    ]);
    let continued = read_json(&report_continue);
    assert_eq!(continued["status"], "compatible", "{continued}");
    assert_eq!(continued["start_tick"], 60);
    assert_eq!(continued["end_tick"], 60);
    assert_eq!(continued["ignored_prefix_check_count"], 5);
    assert_eq!(
        continued["final_state_hash"].as_str().unwrap(),
        manifest_60_value["state_hash"].as_str().unwrap()
    );
}

#[test]
fn cli_replay_reports_first_mismatch_and_typed_errors_without_false_first_tick() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (checks, replay, _manifest) = original_run(root, "40");

    // Mismatch report with honest interval.
    let mut file = HashCheckFile::from_json(&fs::read_to_string(&checks).unwrap()).unwrap();
    let mismatch = file
        .checks
        .iter_mut()
        .find(|check| check.tick == 20)
        .unwrap();
    mismatch.hash = "ff".repeat(32);
    let bad_checks_path = root.join("bad-checks.json");
    fs::write(&bad_checks_path, file.to_json_pretty().unwrap()).unwrap();
    let mismatch_report = root.join("mismatch-report.json");
    let mismatch_report_s = mismatch_report.to_string_lossy().into_owned();
    let (_stdout, _stderr) = run_fail(&[
        "replay",
        "--seed",
        "42",
        "--cells",
        "4",
        "--ticks",
        "40",
        "--journal",
        &replay,
        "--hash-checks",
        bad_checks_path.to_str().unwrap(),
        "--json-out",
        &mismatch_report_s,
    ]);
    let report = read_json(&mismatch_report);
    assert_eq!(report["status"], "incompatible");
    assert_eq!(report["compatible"], false);
    assert_eq!(report["end_tick"], 20);
    let first = &report["first_mismatching_check"];
    assert_eq!(first["kind"], "hash_mismatch");
    assert_eq!(first["tick"], 20);
    assert_eq!(first["prior_matching_check_tick"], 10);
    assert_eq!(first["interval_start_tick"], 10);
    assert_eq!(first["interval_end_tick"], 20);
    assert!(
        report["honesty_caveat"]
            .as_str()
            .unwrap()
            .contains("NOT necessarily the first divergent tick")
    );

    // Incompatibility in journal compatibility metadata is typed and never
    // claims a first mismatching tick.
    let journal_text = fs::read_to_string(&replay).unwrap();
    let header_line = journal_text.lines().next().expect("journal header");
    let header: Value = serde_json::from_str(header_line).unwrap();
    let old_engine = header["compatibility"]["engine_build_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let incompatible_journal = root.join("incompatible.jsonl");
    fs::write(
        &incompatible_journal,
        journal_text.replacen(&old_engine, "other-engine-build", 1),
    )
    .unwrap();
    let incompat_report = root.join("incompat-report.json");
    let incompat_report_s = incompat_report.to_string_lossy().into_owned();
    let (_stdout, _stderr) = run_fail(&[
        "replay",
        "--seed",
        "42",
        "--cells",
        "4",
        "--ticks",
        "40",
        "--journal",
        incompatible_journal.to_str().unwrap(),
        "--hash-checks",
        &checks,
        "--json-out",
        &incompat_report_s,
    ]);
    let report = read_json(&incompat_report);
    assert_eq!(report["status"], "incompatible");
    assert_eq!(report["compatible"], false);
    assert!(report["first_mismatching_check"].is_null());
    assert_eq!(report["error"]["code"], "incompatible");
    assert_eq!(
        report["compatibility"]["mismatches"][0]["field"],
        "engine_build_id"
    );

    // Unknown kind in JSONL is a typed import failure, no first-tick claim.
    let unknown_kind = root.join("unknown-kind.jsonl");
    fs::write(
        &unknown_kind,
        journal_text.replacen("\"kind\":\"scenario_change\"", "\"kind\":\"mystery\"", 1),
    )
    .unwrap();
    let unknown_report = root.join("unknown-report.json");
    let unknown_report_s = unknown_report.to_string_lossy().into_owned();
    let (_stdout, _stderr) = run_fail(&[
        "replay",
        "--seed",
        "42",
        "--cells",
        "4",
        "--ticks",
        "40",
        "--journal",
        unknown_kind.to_str().unwrap(),
        "--json-out",
        &unknown_report_s,
    ]);
    let report = read_json(&unknown_report);
    assert_eq!(report["status"], "error");
    assert!(report["first_mismatching_check"].is_null());
    assert_eq!(report["error"]["code"], "invalid_journal");

    // Sequence gap 0 -> 2 is rejected as `sequence_gap`.
    let gapped_journal = root.join("gapped.jsonl");
    let genesis_line = journal_text.lines().nth(1).unwrap();
    let mut gap_lines = [
        header_line.to_owned(),
        genesis_line.to_owned(),
        "{\"type\":\"record\",\"segment\":null,\"seq\":2,\"tick\":0,\"phase\":0,\"kind\":\"command\",\"other_tag\":null,\"payload_hex\":\"00\"}".to_owned(),
    ];
    let gap_header = header_line
        .replace("\"active_records\":1", "\"active_records\":2")
        .replace("\"total_records\":1", "\"total_records\":2");
    gap_lines[0] = gap_header;
    fs::write(&gapped_journal, gap_lines.join("\n") + "\n").unwrap();
    let gap_report = root.join("gap-report.json");
    let gap_report_s = gap_report.to_string_lossy().into_owned();
    let (_stdout, _stderr) = run_fail(&[
        "replay",
        "--seed",
        "42",
        "--cells",
        "4",
        "--ticks",
        "40",
        "--journal",
        gapped_journal.to_str().unwrap(),
        "--json-out",
        &gap_report_s,
    ]);
    let report = read_json(&gap_report);
    assert_eq!(report["status"], "error");
    assert!(report["first_mismatching_check"].is_null());
    assert_eq!(report["error"]["code"], "sequence_gap");

    // Corrupted intervention payload in a journal record is typed before any
    // world mutation and never reported as a first-tick mismatch.
    let mut corrupt_log = import_replay_jsonl(&journal_text).expect("import original journal");
    let mut records = corrupt_log.export_all_records();
    corrupt_log.set_cursor(0).unwrap();
    let mut bad_payload = b"VGV2INT1".to_vec();
    bad_payload.extend_from_slice(&[0u8; 16]);
    bad_payload.extend_from_slice(&[0xff, 0xff, 0xff, 0xff]);
    records.push(InputRecord::new(
        1,
        vitagene_core::Tick(0),
        Phase::COMMIT_BARRIER,
        ExternalInputKind::GenomeInject,
        bad_payload,
    ));
    let mut rebuilt = ReplayLog::with_default_limits();
    for record in records {
        rebuilt.append(record).unwrap();
    }
    let corrupt_journal = root.join("corrupt-payload.jsonl");
    fs::write(&corrupt_journal, export_replay_jsonl(&rebuilt).unwrap()).unwrap();
    let corrupt_report = root.join("corrupt-report.json");
    let corrupt_report_s = corrupt_report.to_string_lossy().into_owned();
    let (_stdout, _stderr) = run_fail(&[
        "replay",
        "--seed",
        "42",
        "--cells",
        "4",
        "--ticks",
        "10",
        "--journal",
        corrupt_journal.to_str().unwrap(),
        "--json-out",
        &corrupt_report_s,
    ]);
    let report = read_json(&corrupt_report);
    assert_eq!(report["status"], "error");
    assert!(report["first_mismatching_check"].is_null());
    assert_eq!(report["error"]["code"], "invalid_payload");
    assert_eq!(report["replayed_ticks"], 0);
}
