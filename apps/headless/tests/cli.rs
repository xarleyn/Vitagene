//! End-to-end CLI tests: run the compiled `vitagene-headless` binary.

use std::process::Command;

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

#[test]
fn reef_contact_replays_the_shipped_scouts_and_preserves_balance() {
    let output = run_ok(&[
        "--scenario",
        "scenarios/reef_contact.json",
        "--summary-every",
        "0",
    ]);
    assert!(
        output.contains("final: tick=600 live_cells=4 births=0 deaths=0"),
        "{output}"
    );
    assert!(output.contains("matter_residual_raw=0 energy_residual_raw=0 balanced=true"));
    assert!(output.contains("vm_faults=0"));
    assert!(
        output.contains(
            "state_hash: 2c30a3d907fdafbc330140e5d1748864bcd02623e8312ae073ed357d31d971aa"
        ),
        "{output}"
    );
}

#[test]
fn cli_g0_sample_120_ticks_8_cells_divides_and_is_deterministic() {
    // All eight G0 founders divide at tick 104 in the default world.
    let args = [
        "--seed",
        "42",
        "--ticks",
        "120",
        "--cells",
        "8",
        "--summary-every",
        "0",
    ];
    let first = run_ok(&args);
    let second = run_ok(&args);
    assert_eq!(first, second, "same args produce byte-identical output");
    for (tick, live, births) in [("103", 8, 0), ("104", 16, 8)] {
        let text = run_ok(&[
            "--seed",
            "42",
            "--ticks",
            tick,
            "--cells",
            "8",
            "--summary-every",
            "0",
        ]);
        assert!(
            text.contains(&format!(
                "final: tick={tick} live_cells={live} births={births} deaths=0"
            )),
            "{text}"
        );
    }
    assert!(first.contains("genome_instructions=7"), "output: {first}");
    assert!(
        first.contains("final: tick=120 live_cells=16 births=8 deaths=0"),
        "output: {first}"
    );
    assert!(
        first.contains("matter_residual_raw=0 energy_residual_raw=0 balanced=true"),
        "output: {first}"
    );
    let hash_line = first
        .lines()
        .find(|line| line.starts_with("state_hash: "))
        .expect("state_hash line");
    let hash = hash_line.trim_start_matches("state_hash: ");
    assert_eq!(hash.len(), 64);
    assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
}

#[test]
fn cli_rejects_unknown_argument_and_bad_ticks_with_nonzero_exit() {
    let output = binary().arg("--bogus").output().unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unknown argument"), "stderr: {stderr}");

    let output = binary().args(["--ticks", "abc"]).output().unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("invalid value"), "stderr: {stderr}");

    let output = binary()
        .args(["--genome", "definitely/not/a/genome.asm", "--ticks", "1"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("failed to read genome"), "stderr: {stderr}");
}

#[test]
fn cli_scenario_genesis_and_dark_starvation() {
    let manifest = env!("CARGO_MANIFEST_DIR");
    let genesis = format!("{manifest}/../../assets/scenarios/genesis_phototroph.json");
    let stdout = run_ok(&["--scenario", &genesis]);
    assert!(
        stdout.contains("scenario=genesis_phototroph"),
        "output: {stdout}"
    );
    assert!(
        stdout.contains("final: tick=120 live_cells=16 births=8"),
        "output: {stdout}"
    );
    assert!(stdout.contains("balanced=true"), "output: {stdout}");

    let dark = format!("{manifest}/../../assets/scenarios/dark_starvation.json");
    let stdout = run_ok(&["--scenario", &dark]);
    assert!(
        stdout.contains("scenario=dark_starvation"),
        "output: {stdout}"
    );
    assert!(
        stdout.contains("final: tick=140 live_cells=0 births=0 deaths=8"),
        "output: {stdout}"
    );
    assert!(stdout.contains("balanced=true"), "output: {stdout}");
    // Death returns cell matter to the detritus pool; audit matter stays closed.
    assert!(stdout.contains("matter_residual_raw=0 energy_residual_raw=0 balanced=true"));
}

#[test]
fn cli_bench_small_run_succeeds() {
    let stdout = run_ok(&["--bench", "--cells", "16", "--ticks", "3"]);
    assert!(
        stdout.contains("bench_config: cells=16 ticks=3"),
        "output: {stdout}"
    );
    assert!(stdout.contains("bench: elapsed_ms="), "output: {stdout}");
    assert!(
        stdout.contains("live_cells=16 births=0 deaths=0 balanced=true"),
        "output: {stdout}"
    );
}

#[test]
fn cli_help_and_version_exit_zero() {
    let help = run_ok(&["--help"]);
    assert!(help.contains("USAGE:"), "help: {help}");
    assert!(help.contains("--bench"), "help: {help}");
    assert!(help.contains("--report-json"), "help: {help}");
    assert!(help.contains("--lod-level"), "help: {help}");
    assert!(help.contains("--hash-checks"), "help: {help}");
    assert!(help.contains("--compare-hash-files"), "help: {help}");
    let version = run_ok(&["--version"]);
    assert!(
        version.starts_with("vitagene-headless "),
        "version: {version}"
    );
}

fn state_hash_from_stdout(stdout: &str) -> &str {
    stdout
        .lines()
        .find(|line| line.starts_with("state_hash: "))
        .expect("state_hash line")
        .trim_start_matches("state_hash: ")
}

#[test]
fn cli_report_json_is_deterministic_and_matches_stdout_state_hash() {
    let dir = tempfile::tempdir().unwrap();
    let report_a = dir.path().join("run-a.json");
    let report_b = dir.path().join("run-b.json");
    let report_a_s = report_a.to_str().unwrap();
    let report_b_s = report_b.to_str().unwrap();
    let common = [
        "--seed",
        "42",
        "--ticks",
        "120",
        "--cells",
        "8",
        "--summary-every",
        "0",
    ];
    let mut args_a = common.to_vec();
    args_a.extend(["--report-json", report_a_s, "--no-timing"]);
    let mut args_b = common.to_vec();
    args_b.extend(["--report-json", report_b_s, "--no-timing"]);
    let stdout_a = run_ok(&args_a);
    let _stdout_b = run_ok(&args_b);

    let bytes_a = std::fs::read(&report_a).unwrap();
    let bytes_b = std::fs::read(&report_b).unwrap();
    assert_eq!(
        bytes_a, bytes_b,
        "canonical manifest bytes are deterministic"
    );
    let manifest: serde_json::Value = serde_json::from_slice(&bytes_a).unwrap();
    assert_eq!(manifest["schema"], "vitagene.run-manifest");
    assert_eq!(manifest["schema_version"], 1);
    assert_eq!(manifest["engine"]["name"], "vitagene-headless");
    assert_eq!(manifest["engine"]["isa_version"], 1);
    assert_eq!(manifest["engine"]["protocol_schema_version"], 1);
    assert_eq!(manifest["engine"]["state_hash_algorithm"], "blake3-256");
    assert_eq!(manifest["seed"], 42);
    assert_eq!(manifest["ticks"], 120);
    assert_eq!(manifest["scenario"]["name"], "default");
    assert_eq!(manifest["final_summary"]["live_cells"], 16);
    assert_eq!(manifest["final_summary"]["births"], 8);
    assert_eq!(manifest["final_summary"]["deaths"], 0);
    assert_eq!(manifest["audit"]["balanced"], true);
    assert_eq!(manifest["audit"]["matter_residual_raw"], 0);
    assert_eq!(manifest["audit"]["energy_residual_raw"], 0);
    assert_eq!(manifest["counters"]["births"], 8);
    assert_eq!(manifest["replay"]["total_records"], 1);
    assert_eq!(manifest["replay"]["next_seq"], 1);
    assert_eq!(
        manifest["state_hash"].as_str().unwrap(),
        state_hash_from_stdout(&stdout_a)
    );
    assert!(
        manifest.get("runtime").is_none(),
        "--no-timing omits runtime"
    );
    let genome = &manifest["genomes"][0];
    assert_eq!(genome["role"], "founder");
    assert_eq!(genome["instructions"], 7);
    assert_eq!(genome["genes"], 3);
    assert_eq!(genome["source_blake3"].as_str().unwrap().len(), 64);
    assert_eq!(genome["canonical_blake3"].as_str().unwrap().len(), 64);

    // With timing enabled, only the separated runtime block differs.
    let timed_a = dir.path().join("timed-a.json");
    let timed_b = dir.path().join("timed-b.json");
    let mut timed_args_a = common.to_vec();
    timed_args_a.extend(["--report-json", timed_a.to_str().unwrap()]);
    let mut timed_args_b = common.to_vec();
    timed_args_b.extend(["--report-json", timed_b.to_str().unwrap()]);
    let _ = run_ok(&timed_args_a);
    let _ = run_ok(&timed_args_b);
    let mut value_a: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&timed_a).unwrap()).unwrap();
    let mut value_b: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&timed_b).unwrap()).unwrap();
    assert!(value_a["runtime"]["elapsed_ms"].is_u64());
    assert!(value_b["runtime"]["elapsed_ms"].is_u64());
    value_a.as_object_mut().unwrap().remove("runtime");
    value_b.as_object_mut().unwrap().remove("runtime");
    assert_eq!(value_a, value_b, "deterministic part matches across runs");
    let without_runtime: serde_json::Value = serde_json::from_slice(&bytes_a).unwrap();
    assert_eq!(value_a, without_runtime);
}

#[test]
fn cli_scenario_report_manifests_for_genesis_dark_and_s_patterns() {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let dir = tempfile::tempdir().unwrap();
    let scenario_path = |name: &str| format!("{manifest_dir}/../../assets/scenarios/{name}");

    let genesis = scenario_path("genesis_phototroph.json");
    let genesis_report = dir.path().join("genesis.json");
    let stdout = run_ok(&[
        "--scenario",
        &genesis,
        "--report-json",
        genesis_report.to_str().unwrap(),
        "--no-timing",
    ]);
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&genesis_report).unwrap()).unwrap();
    assert_eq!(manifest["scenario"]["name"], "genesis_phototroph");
    assert_eq!(manifest["scenario"]["path"], genesis);
    assert_eq!(manifest["scenario"]["seeds_planned"], serde_json::json!([]));
    assert_eq!(manifest["seed"], 42);
    assert_eq!(manifest["ticks"], 120);
    assert_eq!(manifest["world"]["width_cells"], 32);
    assert_eq!(manifest["world"]["light"]["uniform_q16"], 65_536);
    assert_eq!(manifest["final_summary"]["live_cells"], 16);
    assert_eq!(manifest["final_summary"]["births"], 8);
    assert_eq!(manifest["audit"]["balanced"], true);
    assert!(
        manifest["world"].get("kin").is_none(),
        "legacy default manifest must not carry a kin section"
    );
    assert_eq!(
        manifest["state_hash"].as_str().unwrap(),
        state_hash_from_stdout(&stdout)
    );

    let dark = scenario_path("dark_starvation.json");
    let dark_report = dir.path().join("dark.json");
    let stdout = run_ok(&[
        "--scenario",
        &dark,
        "--report-json",
        dark_report.to_str().unwrap(),
        "--no-timing",
    ]);
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&dark_report).unwrap()).unwrap();
    assert_eq!(manifest["scenario"]["name"], "dark_starvation");
    assert_eq!(manifest["final_summary"]["live_cells"], 0);
    assert_eq!(manifest["final_summary"]["deaths"], 8);
    assert_eq!(manifest["final_summary"]["births"], 0);
    assert_eq!(manifest["audit"]["balanced"], true);
    assert_eq!(
        manifest["state_hash"].as_str().unwrap(),
        state_hash_from_stdout(&stdout)
    );

    // S1/S2/S3 short runs via CLI overrides keep full intended metadata while
    // running a small world/ticks.
    let cases = [
        (
            "s1_light_gradient.json",
            "s1_light_gradient",
            "light_gradient",
            "s1.json",
        ),
        (
            "s2_patchy_nutrients.json",
            "s2_patchy_nutrients",
            "nutrient_patches",
            "s2.json",
        ),
        (
            "s3_periodic_stress.json",
            "s3_periodic_stress",
            "light_cycle",
            "s3.json",
        ),
    ];
    for (file, expected_name, check, report_file) in cases {
        let path = scenario_path(file);
        let report_path = dir.path().join(report_file);
        let stdout = run_ok(&[
            "--scenario",
            &path,
            "--width",
            "32",
            "--height",
            "32",
            "--cells",
            "4",
            "--ticks",
            "12",
            "--summary-every",
            "0",
            "--report-json",
            report_path.to_str().unwrap(),
            "--no-timing",
        ]);
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&report_path).unwrap()).unwrap();
        assert_eq!(manifest["scenario"]["name"], expected_name);
        let seeds = manifest["scenario"]["seeds_planned"].as_array().unwrap();
        assert_eq!(seeds.len(), 32);
        assert_eq!(manifest["world"]["width_cells"], 32);
        assert_eq!(manifest["world"]["initial_cells"], 4);
        assert_eq!(manifest["ticks"], 12);
        assert_eq!(manifest["audit"]["balanced"], true);
        assert_eq!(manifest["final_summary"]["balanced"], true);
        assert_eq!(
            manifest["state_hash"].as_str().unwrap(),
            state_hash_from_stdout(&stdout)
        );
        assert_eq!(manifest["scenario"]["path"], path);
        match check {
            "light_gradient" => {
                assert_eq!(seeds[0], 1000);
                assert_eq!(seeds[31], 1031);
                assert_eq!(manifest["world"]["light"]["gradient"]["min_q16"], 6_554);
                assert_eq!(manifest["world"]["light"]["gradient"]["max_q16"], 65_536);
                assert_eq!(manifest["world"]["light"]["gradient"]["axis"], "x");
            }
            "nutrient_patches" => {
                assert_eq!(seeds[0], 2000);
                assert_eq!(manifest["world"]["nutrients"]["patches"]["count"], 32);
                assert_eq!(manifest["world"]["nutrients"]["patches"]["radius"], 8);
                assert_eq!(
                    manifest["world"]["nutrients"]["patches"]["inside_q16"],
                    4_194_304
                );
                assert_eq!(
                    manifest["world"]["nutrients"]["patches"]["outside_q16"],
                    131_072
                );
            }
            "light_cycle" => {
                assert_eq!(seeds[0], 3000);
                assert_eq!(manifest["world"]["light"]["cycle"]["period_ticks"], 600);
                assert_eq!(manifest["world"]["light"]["cycle"]["on_ticks"], 480);
                assert_eq!(manifest["world"]["light"]["cycle"]["on_level_q16"], 65_536);
                assert_eq!(manifest["world"]["light"]["cycle"]["off_level_q16"], 0);
            }
            other => panic!("unexpected case {other}"),
        }
    }
}

#[test]
fn cli_report_json_bad_path_fails_nonzero_and_stdout_dash_works() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing-subdir").join("report.json");
    let output = binary()
        .args([
            "--ticks",
            "1",
            "--cells",
            "1",
            "--width",
            "8",
            "--height",
            "8",
            "--report-json",
            missing.to_str().unwrap(),
            "--no-timing",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("failed to write report manifest"),
        "stderr: {stderr}"
    );

    let stdout = run_ok(&[
        "--ticks",
        "2",
        "--cells",
        "1",
        "--width",
        "8",
        "--height",
        "8",
        "--summary-every",
        "0",
        "--report-json",
        "-",
        "--no-timing",
    ]);
    assert!(stdout.contains("state_hash: "), "stdout: {stdout}");
    let start = stdout
        .find("{\n  \"schema\": \"vitagene.run-manifest\"")
        .expect("manifest JSON on stdout");
    let manifest: serde_json::Value = serde_json::from_str(&stdout[start..]).unwrap();
    assert_eq!(manifest["ticks"], 2);
    assert_eq!(manifest["audit"]["balanced"], true);
    assert_eq!(
        manifest["state_hash"].as_str().unwrap(),
        state_hash_from_stdout(&stdout[..start])
    );
}

#[test]
fn cli_lod_golden_outputs_for_genesis_and_dark_starvation() {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let scenario = |name: &str| format!("{manifest_dir}/../../assets/scenarios/{name}");
    let dir = tempfile::tempdir().unwrap();
    let genesis = scenario("genesis_phototroph.json");
    let dark = scenario("dark_starvation.json");
    let cases: Vec<(&str, &str, Vec<&str>)> = vec![
        ("genesis_l0.json", &genesis, vec!["--lod-level", "0"]),
        ("genesis_l1.json", &genesis, vec!["--lod-level", "1"]),
        (
            "genesis_l2_page.json",
            &genesis,
            vec!["--lod-level", "2", "--lod-offset", "2", "--lod-limit", "3"],
        ),
        (
            "genesis_l3_cell.json",
            &genesis,
            vec!["--lod-level", "3", "--lod-cell", "3"],
        ),
        ("dark_starvation_l0.json", &dark, vec!["--lod-level", "0"]),
        ("dark_starvation_l2.json", &dark, vec!["--lod-level", "2"]),
        ("dark_starvation_l3.json", &dark, vec!["--lod-level", "3"]),
    ];
    for (golden_name, scenario_path, lod_args) in cases {
        let out_path = dir.path().join(golden_name);
        let mut args = vec![
            "--scenario",
            scenario_path,
            "--summary-every",
            "0",
            "--lod-out",
            out_path.to_str().unwrap(),
        ];
        args.extend(lod_args);
        let stdout_a = run_ok(&args);
        let bytes = std::fs::read(&out_path).unwrap();
        let golden_path = format!("{manifest_dir}/tests/golden/{golden_name}");
        let golden = std::fs::read(&golden_path)
            .unwrap_or_else(|error| panic!("read golden {golden_path}: {error}"));
        assert_eq!(
            bytes, golden,
            "LOD golden mismatch for {golden_name}; stdout:\n{stdout_a}"
        );
        assert!(
            bytes.ends_with(b"\n"),
            "{golden_name} should end with newline"
        );
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["schema"], "vitagene.semantic-lod");
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["read_only"], true);
        assert_eq!(value["authoritative"], false);
        // Determinism: a second run writes byte-identical output.
        let out_again = dir.path().join(format!("again-{golden_name}"));
        let mut args_again = args.clone();
        let out_index = args_again
            .iter()
            .position(|arg| *arg == "--lod-out")
            .unwrap();
        args_again[out_index + 1] = out_again.to_str().unwrap();
        let _ = run_ok(&args_again);
        assert_eq!(std::fs::read(&out_again).unwrap(), bytes);
    }
}

#[test]
fn cli_lod_rejects_invalid_queries_and_supports_stdout() {
    let output = binary()
        .args(["--ticks", "1", "--lod-level", "2", "--lod-limit", "0"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid LOD"));

    let output = binary()
        .args(["--ticks", "1", "--lod-level", "1", "--lod-limit", "2"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("lod-limit"));

    let output = binary()
        .args(["--ticks", "1", "--lod-out", "x.json"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires --lod-level"));

    let stdout = run_ok(&[
        "--ticks",
        "1",
        "--cells",
        "1",
        "--width",
        "8",
        "--height",
        "8",
        "--summary-every",
        "0",
        "--lod-level",
        "2",
        "--lod-limit",
        "1",
    ]);
    let start = stdout
        .find("{\n  \"schema\": \"vitagene.semantic-lod\"")
        .expect("LOD JSON on stdout");
    let value: serde_json::Value = serde_json::from_str(&stdout[start..]).unwrap();
    assert_eq!(value["level"], 2);
    assert_eq!(value["data"]["returned"], 1);
    assert_eq!(value["data"]["has_more"], false);
}

#[test]
fn cli_hash_checks_identical_runs_and_compatible_compare() {
    let dir = tempfile::tempdir().unwrap();
    let checks_a = dir.path().join("checks-a.json");
    let checks_b = dir.path().join("checks-b.json");
    let common = [
        "--seed",
        "42",
        "--ticks",
        "60",
        "--cells",
        "2",
        "--width",
        "16",
        "--height",
        "16",
        "--summary-every",
        "0",
    ];
    let mut args_a = common.to_vec();
    args_a.extend([
        "--hash-checks",
        checks_a.to_str().unwrap(),
        "--hash-every",
        "10",
    ]);
    let mut args_b = common.to_vec();
    args_b.extend([
        "--hash-checks",
        checks_b.to_str().unwrap(),
        "--hash-every",
        "10",
    ]);
    let _ = run_ok(&args_a);
    let _ = run_ok(&args_b);
    let bytes_a = std::fs::read(&checks_a).unwrap();
    let bytes_b = std::fs::read(&checks_b).unwrap();
    assert_eq!(bytes_a, bytes_b, "identical runs produce identical checks");
    let value: serde_json::Value = serde_json::from_slice(&bytes_a).unwrap();
    assert_eq!(value["schema"], "vitagene.hash-checks");
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["interval_ticks"], 10);
    let checks = value["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 6);
    assert_eq!(checks[0]["tick"], 10);
    assert_eq!(checks[5]["tick"], 60);
    for check in checks {
        assert_eq!(check["hash"].as_str().unwrap().len(), 64);
    }

    let report_json = run_ok(&[
        "--compare-hash-files",
        checks_a.to_str().unwrap(),
        checks_b.to_str().unwrap(),
    ]);
    let report: serde_json::Value = serde_json::from_str(&report_json).unwrap();
    assert_eq!(report["schema"], "vitagene.hash-check-comparison");
    assert_eq!(report["status"], "compatible");
    assert_eq!(report["compatible"], true);
    assert_eq!(report["compared_check_count"], 6);
    assert_eq!(report["matching_check_count"], 6);
    assert!(report["first_mismatching_check"].is_null());
    assert_eq!(report["expected_interval_ticks"], 10);
    assert_eq!(report["actual_interval_ticks"], 10);
    assert!(
        report["honesty_caveat"]
            .as_str()
            .unwrap()
            .contains("NOT necessarily the first divergent tick")
    );

    let report_text = run_ok(&[
        "--compare-hash-files",
        checks_a.to_str().unwrap(),
        checks_b.to_str().unwrap(),
        "--compare-hash-format",
        "text",
    ]);
    assert!(report_text.contains("hash-check comparison: status=compatible compatible=true"));
    assert!(report_text.contains("first_mismatching_check: none"));
    assert!(report_text.contains("NOT necessarily the first divergent tick"));
}

#[test]
fn cli_hash_check_tamper_and_missing_produce_first_mismatching_check_report() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base.json");
    let _ = run_ok(&[
        "--seed",
        "42",
        "--ticks",
        "60",
        "--cells",
        "2",
        "--width",
        "16",
        "--height",
        "16",
        "--summary-every",
        "0",
        "--hash-checks",
        base.to_str().unwrap(),
        "--hash-every",
        "10",
    ]);
    let base_json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&base).unwrap()).unwrap();

    // Tamper with the tick-30 hash: prior matching check is tick 20.
    let mut tampered = base_json.clone();
    let old_hash = tampered["checks"][2]["hash"].as_str().unwrap().to_owned();
    let mut tampered_hash = old_hash.clone();
    let first_char = tampered_hash.remove(0);
    tampered_hash.insert(0, if first_char == '0' { '1' } else { '0' });
    assert_ne!(tampered_hash, old_hash);
    tampered["checks"][2]["hash"] = serde_json::Value::String(tampered_hash.clone());
    let tampered_path = dir.path().join("tampered.json");
    std::fs::write(
        &tampered_path,
        serde_json::to_string_pretty(&tampered).unwrap(),
    )
    .unwrap();

    let report_json = run_ok(&[
        "--compare-hash-files",
        base.to_str().unwrap(),
        tampered_path.to_str().unwrap(),
    ]);
    let report: serde_json::Value = serde_json::from_str(&report_json).unwrap();
    assert_eq!(report["status"], "incompatible");
    assert_eq!(report["compatible"], false);
    assert_eq!(report["hash_mismatch_count"], 1);
    assert_eq!(report["matching_check_count"], 5);
    let mismatch = &report["first_mismatching_check"];
    assert_eq!(mismatch["kind"], "hash_mismatch");
    assert_eq!(mismatch["tick"], 30);
    assert_eq!(mismatch["prior_matching_check_tick"], 20);
    assert_eq!(mismatch["interval_start_tick"], 20);
    assert_eq!(mismatch["interval_end_tick"], 30);
    assert_eq!(mismatch["expected_hash"], old_hash);
    assert_eq!(mismatch["actual_hash"], tampered_hash);
    assert_eq!(report["reasons"][0]["code"], "hash_mismatch");
    assert!(
        report["honesty_caveat"]
            .as_str()
            .unwrap()
            .contains("NOT necessarily the first divergent tick")
    );

    let text = run_ok(&[
        "--compare-hash-files",
        base.to_str().unwrap(),
        tampered_path.to_str().unwrap(),
        "--compare-hash-format",
        "text",
    ]);
    assert!(text.contains("hash-check comparison: status=incompatible compatible=false"));
    assert!(text.contains(
        "first_mismatching_check: kind=hash_mismatch tick=30 prior_matching_check_tick=20 interval=[20, 30]"
    ));
    assert!(text.contains("reason: hash_mismatch"));
    assert!(text.contains("caveat:"));
    assert!(text.contains("NOT necessarily the first divergent tick"));

    // Drop the tick-40 check: first mismatch is missing_in_actual at tick 40,
    // with prior matching check tick 30 and interval [30, 40].
    let mut missing = base_json.clone();
    missing["checks"].as_array_mut().unwrap().remove(3);
    let missing_path = dir.path().join("missing.json");
    std::fs::write(
        &missing_path,
        serde_json::to_string_pretty(&missing).unwrap(),
    )
    .unwrap();
    let report_json = run_ok(&[
        "--compare-hash-files",
        base.to_str().unwrap(),
        missing_path.to_str().unwrap(),
    ]);
    let report: serde_json::Value = serde_json::from_str(&report_json).unwrap();
    assert_eq!(report["status"], "incompatible");
    assert_eq!(report["missing_in_actual_count"], 1);
    assert_eq!(report["missing_in_actual"][0]["tick"], 40);
    let mismatch = &report["first_mismatching_check"];
    assert_eq!(mismatch["kind"], "missing_in_actual");
    assert_eq!(mismatch["tick"], 40);
    assert_eq!(mismatch["prior_matching_check_tick"], 30);
    assert_eq!(mismatch["interval_start_tick"], 30);
    assert_eq!(mismatch["interval_end_tick"], 40);
    assert_eq!(mismatch["expected_hash"].as_str().unwrap().len(), 64);
    assert!(mismatch["actual_hash"].is_null());
    assert_eq!(report["reasons"][0]["code"], "missing_checks_in_actual");
}

#[test]
fn cli_s4_s8_short_fixtures_validate_and_run_without_hidden_inputs() {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        (
            "s4_predation_detritus.json",
            "s4_predation_detritus",
            12usize,
        ),
        ("s5_parasitism_transfer.json", "s5_parasitism_transfer", 12),
        (
            "s6_mutualism_crossfeeding.json",
            "s6_mutualism_crossfeeding",
            12,
        ),
        ("s7_toxin_inhibition.json", "s7_toxin_inhibition", 12),
        (
            "s8_seasonal_closed_cycle.json",
            "s8_seasonal_closed_cycle",
            16,
        ),
    ];
    for (file, expected_name, expected_genomes) in cases {
        let path = format!("{manifest_dir}/../../assets/scenarios/{file}");
        let report = dir.path().join(format!("{expected_name}.json"));
        let stdout = run_ok(&[
            "--scenario",
            &path,
            "--report-json",
            report.to_str().unwrap(),
            "--no-timing",
        ]);
        assert!(
            stdout.contains(&format!("scenario={expected_name}")),
            "output: {stdout}"
        );
        assert!(
            stdout.contains("matter_residual_raw=0 energy_residual_raw=0 balanced=true"),
            "{file} unbalanced: {stdout}"
        );
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
        assert_eq!(manifest["scenario"]["name"], expected_name);
        assert_eq!(manifest["scenario"]["schema_version"], 2);
        assert_eq!(manifest["engine"]["ruleset_version"], 2);
        let genomes = manifest["genomes"].as_array().unwrap();
        assert_eq!(genomes.len(), expected_genomes, "{file} genome roster");
        assert!(
            genomes
                .iter()
                .any(|g| g["path"].as_str().unwrap().contains("g0_phototroph.asm"))
        );
        assert_eq!(
            manifest["replay"]["total_records"], 1,
            "{file} must have only the genesis journal record (no hidden interventions)"
        );
        assert_eq!(manifest["audit"]["balanced"], true);
        assert_eq!(manifest["final_summary"]["balanced"], true);
        assert_eq!(manifest["genesis_digest"].as_str().unwrap().len(), 64);
        assert!(
            manifest["world"]["abiotic"]["decomposition_rate_q16"]
                .as_i64()
                .unwrap()
                > 0
        );
    }
    // S8 explicitly exercises the periodic temperature/light cycle and
    // temperature response summary.
    let s8: serde_json::Value = serde_json::from_slice(
        &std::fs::read(dir.path().join("s8_seasonal_closed_cycle.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        s8["world"]["abiotic"]["temperature_cycle"]["period_ticks"],
        600
    );
    assert_eq!(s8["world"]["light"]["cycle"]["period_ticks"], 600);
}

#[test]
fn cli_ecology_v3_is_opt_in_and_checked_independently_of_the_json_schema() {
    let dir = tempfile::tempdir().unwrap();
    let scenario = dir.path().join("division.json");
    let report = dir.path().join("result.json");
    let run = |rules: Option<u32>| {
        let mut input =
            serde_json::json!({"schema_version": 2, "initial_cells": 8, "seed": 42, "ticks": 104});
        if let Some(version) = rules {
            input["ruleset_version"] = version.into();
        }
        std::fs::write(&scenario, input.to_string()).unwrap();
        run_ok(&[
            "--scenario",
            scenario.to_str().unwrap(),
            "--report-json",
            report.to_str().unwrap(),
            "--no-timing",
        ]);
        let result: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
        assert_eq!(result["engine"]["ruleset_version"], rules.unwrap_or(2));
        assert_eq!(result["audit"]["balanced"], true);
        result["state_hash"].as_str().unwrap().to_owned()
    };
    let default = run(None);
    assert_eq!(default, run(Some(2)));
    let checked = run(Some(3));
    assert_ne!(checked, default);
    assert_eq!(checked, run(Some(3)));
    assert_ne!(run(Some(8)), run(Some(6)));
    assert_ne!(run(Some(10)), run(Some(8)));
    assert_ne!(run(Some(12)), run(Some(8)));
    std::fs::write(&scenario, r#"{"ruleset_version":13}"#).unwrap();
    let invalid = binary().arg("--scenario").arg(&scenario).output().unwrap();
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("unknown ruleset_version 13"));
}

#[test]
fn cli_mixed_g0_g2_scenario_uses_explicit_positions_and_manifest_digest() {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let g0 = format!("{manifest_dir}/../../assets/genomes/reference/g0_phototroph.asm");
    let g2 = format!("{manifest_dir}/../../assets/genomes/reference/g2_detritivore.asm");
    let dir = tempfile::tempdir().unwrap();
    let scenario_path = dir.path().join("mixed_g0_g2.json");
    let scenario = serde_json::json!({
        "schema_version": 2,
        "name": "mixed_g0_g2",
        "ruleset_version": 2,
        "founders": [
            {"genome": g0, "count": 2},
            {"genome": g2, "count": 1}
        ],
        "founder_layout": "explicit",
        "founder_positions_q16": [
            {"x_q16": 131072, "y_q16": 131072},
            {"x_q16": 262144, "y_q16": 262144},
            {"x_q16": 393216, "y_q16": 393216}
        ],
        "seed": 113,
        "ticks": 4,
        "max_cells": 16,
        "world_width_cells": 16,
        "world_height_cells": 16,
        "cell_size_q16": 65536,
        "chunk_size": 8,
        "founder_spacing_q16": 131072,
        "light_q16": 65536,
        "nutrients_q16": 1572864,
        "toxins_q16": 0,
        "temperature_q16": 0,
        "decomposition_rate_q16": 512,
        "summary_every": 0
    });
    std::fs::write(
        &scenario_path,
        serde_json::to_vec_pretty(&scenario).unwrap(),
    )
    .unwrap();
    let report_a = dir.path().join("a.json");
    let report_b = dir.path().join("b.json");
    let stdout_a = run_ok(&[
        "--scenario",
        scenario_path.to_str().unwrap(),
        "--report-json",
        report_a.to_str().unwrap(),
        "--no-timing",
    ]);
    let stdout_b = run_ok(&[
        "--scenario",
        scenario_path.to_str().unwrap(),
        "--report-json",
        report_b.to_str().unwrap(),
        "--no-timing",
    ]);
    assert_eq!(stdout_a, stdout_b);
    assert!(stdout_a.contains("scenario=mixed_g0_g2"));
    assert!(stdout_a.contains("balanced=true"));
    let a: serde_json::Value = serde_json::from_slice(&std::fs::read(&report_a).unwrap()).unwrap();
    let b: serde_json::Value = serde_json::from_slice(&std::fs::read(&report_b).unwrap()).unwrap();
    assert_eq!(a["state_hash"], b["state_hash"]);
    assert_eq!(a["genesis_digest"], b["genesis_digest"]);
    assert_eq!(a["scenario"]["schema_version"], 2);
    let genomes = a["genomes"].as_array().unwrap();
    assert_eq!(genomes.len(), 3);
    assert!(
        genomes[0]["path"]
            .as_str()
            .unwrap()
            .contains("g0_phototroph.asm")
    );
    assert!(
        genomes[1]["path"]
            .as_str()
            .unwrap()
            .contains("g0_phototroph.asm")
    );
    assert!(
        genomes[2]["path"]
            .as_str()
            .unwrap()
            .contains("g2_detritivore.asm")
    );
    let positions = a["world"]["founder_positions_q16"].as_array().unwrap();
    assert_eq!(positions.len(), 3);
    assert_eq!(positions[0]["x_q16"], 131_072);
    assert_eq!(positions[0]["y_q16"], 131_072);
    assert_eq!(positions[1]["x_q16"], 262_144);
    assert_eq!(positions[2]["x_q16"], 393_216);
    assert_eq!(positions[2]["y_q16"], 393_216);
    assert_eq!(a["replay"]["total_records"], 1);
    assert_eq!(a["audit"]["balanced"], true);
}

#[test]
fn cli_rejects_unknown_scenario_schema_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad_schema.json");
    std::fs::write(
        &path,
        r#"{"schema_version":99,"name":"bad","genome":"genomes/reference/g0_phototroph.asm"}"#,
    )
    .unwrap();
    let output = binary()
        .args(["--scenario", path.to_str().unwrap(), "--ticks", "1"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unsupported scenario schema_version 99"),
        "stderr: {stderr}"
    );
}

#[test]
fn cli_kin_fields_mixed_scenario_manifest_and_determinism() {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let reference = format!("{manifest_dir}/../../assets/genomes/reference");
    let g16 = format!("{reference}/g16_family_hunter.asm");
    let g17 = format!("{reference}/g17_swarm.asm");
    let g18 = format!("{reference}/g18_mimic.asm");
    let g0 = format!("{reference}/g0_phototroph.asm");
    let dir = tempfile::tempdir().unwrap();
    let scenario_path = dir.path().join("mixed_kin.json");
    let scenario = serde_json::json!({
        "schema_version": 2,
        "name": "mixed_kin",
        "ruleset_version": 2,
        "founders": [
            {"genome": g16, "count": 2},
            {"genome": g18, "count": 2},
            {"genome": g17, "count": 1},
            {"genome": g0, "count": 2}
        ],
        "founder_layout": "explicit",
        "founder_positions_q16": [
            {"x_q16": 262144, "y_q16": 262144},
            {"x_q16": 327680, "y_q16": 262144},
            {"x_q16": 393216, "y_q16": 262144},
            {"x_q16": 458752, "y_q16": 262144},
            {"x_q16": 262144, "y_q16": 393216},
            {"x_q16": 327680, "y_q16": 393216},
            {"x_q16": 393216, "y_q16": 393216}
        ],
        "kin_relatedness_threshold_q16": 49152,
        "kin_mutation_probability_ppm": 1000000,
        "seed": 190,
        "ticks": 12,
        "initial_cells": 7,
        "max_cells": 64,
        "world_width_cells": 16,
        "world_height_cells": 16,
        "cell_size_q16": 65536,
        "chunk_size": 8,
        "founder_spacing_q16": 131072,
        "light_q16": 65536,
        "nutrients_q16": 1572864,
        "toxins_q16": 0,
        "temperature_q16": 0,
        "decomposition_rate_q16": 512,
        "summary_every": 0,
        "mutation_enabled": false,
        "mutation_rate_ppm": 0
    });
    std::fs::write(
        &scenario_path,
        serde_json::to_vec_pretty(&scenario).unwrap(),
    )
    .unwrap();
    let report_a = dir.path().join("a.json");
    let report_b = dir.path().join("b.json");
    let stdout_a = run_ok(&[
        "--scenario",
        scenario_path.to_str().unwrap(),
        "--report-json",
        report_a.to_str().unwrap(),
        "--no-timing",
    ]);
    let stdout_b = run_ok(&[
        "--scenario",
        scenario_path.to_str().unwrap(),
        "--report-json",
        report_b.to_str().unwrap(),
        "--no-timing",
    ]);
    assert_eq!(stdout_a, stdout_b);
    assert!(stdout_a.contains("scenario=mixed_kin"));
    assert!(stdout_a.contains("balanced=true"), "stdout: {stdout_a}");
    let a: serde_json::Value = serde_json::from_slice(&std::fs::read(&report_a).unwrap()).unwrap();
    let b: serde_json::Value = serde_json::from_slice(&std::fs::read(&report_b).unwrap()).unwrap();
    assert_eq!(a["state_hash"], b["state_hash"]);
    assert_eq!(a["genesis_digest"], b["genesis_digest"]);
    assert_eq!(a["scenario"]["schema_version"], 2);
    assert_eq!(a["world"]["kin"]["relatedness_threshold_q16"], 49_152);
    assert_eq!(a["world"]["kin"]["mutation_probability_ppm"], 1_000_000);
    assert_eq!(a["audit"]["balanced"], true);
}

#[test]
fn cli_rejects_out_of_range_and_mistyped_kin_fields() {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let g0 = format!("{manifest_dir}/../../assets/genomes/reference/g0_phototroph.asm");
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        (
            "bad_threshold",
            serde_json::json!({
                "schema_version": 2,
                "name": "bad_threshold",
                "genome": g0,
                "kin_relatedness_threshold_q16": 65537
            }),
            "kin_relatedness_threshold_q16 65537",
        ),
        (
            "bad_ppm",
            serde_json::json!({
                "schema_version": 2,
                "name": "bad_ppm",
                "genome": g0,
                "kin_mutation_probability_ppm": 1000001
            }),
            "kin_mutation_probability_ppm 1000001",
        ),
        (
            "bad_type",
            serde_json::json!({
                "schema_version": 2,
                "name": "bad_type",
                "genome": g0,
                "kin_relatedness_threshold_q16": "high"
            }),
            "invalid type for `kin_relatedness_threshold_q16`",
        ),
    ];
    for (file, scenario, expected) in cases {
        let path = dir.path().join(format!("{file}.json"));
        std::fs::write(&path, serde_json::to_vec_pretty(&scenario).unwrap()).unwrap();
        let output = binary()
            .args(["--scenario", path.to_str().unwrap(), "--ticks", "1"])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{file} must fail");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(expected),
            "{file} stderr `{stderr}` must contain `{expected}`"
        );
    }
}

#[test]
fn cli_kin_reference_scenarios_s9_s11_parse_run_and_are_balanced() {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        (
            "s9_family_predation.json",
            "s9_family_predation",
            10usize,
            "g16_family_hunter.asm",
        ),
        (
            "s10_swarm_cohesion.json",
            "s10_swarm_cohesion",
            12,
            "g17_swarm.asm",
        ),
        (
            "s11_green_beard.json",
            "s11_green_beard",
            12,
            "g18_mimic.asm",
        ),
    ];
    for (file, expected_name, expected_genomes, expected_genome) in cases {
        let path = format!("{manifest_dir}/../../assets/scenarios/{file}");
        let report = dir.path().join(format!("{expected_name}.json"));
        let stdout = run_ok(&[
            "--scenario",
            &path,
            "--report-json",
            report.to_str().unwrap(),
            "--no-timing",
        ]);
        assert!(
            stdout.contains(&format!("scenario={expected_name}")),
            "output: {stdout}"
        );
        assert!(
            stdout.contains("matter_residual_raw=0 energy_residual_raw=0 balanced=true"),
            "{file} unbalanced: {stdout}"
        );
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
        assert_eq!(manifest["scenario"]["name"], expected_name);
        assert_eq!(manifest["scenario"]["schema_version"], 2);
        assert_eq!(manifest["engine"]["ruleset_version"], 2);
        let genomes = manifest["genomes"].as_array().unwrap();
        assert_eq!(genomes.len(), expected_genomes, "{file} genome roster");
        assert!(
            genomes
                .iter()
                .any(|g| g["path"].as_str().unwrap().contains(expected_genome)),
            "{file} missing {expected_genome}"
        );
        assert_eq!(manifest["replay"]["total_records"], 1);
        assert_eq!(manifest["audit"]["balanced"], true);
        assert_eq!(manifest["final_summary"]["balanced"], true);
        assert_eq!(manifest["state_hash"].as_str().unwrap().len(), 64);
        assert_eq!(manifest["genesis_digest"].as_str().unwrap().len(), 64);
        assert!(
            manifest["world"].get("kin").is_none(),
            "{file} uses default kin config and must omit world.kin"
        );
    }
}
