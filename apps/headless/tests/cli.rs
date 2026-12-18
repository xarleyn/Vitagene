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
fn cli_g0_sample_100_ticks_8_cells_divides_and_is_deterministic() {
    let args = [
        "--seed",
        "42",
        "--ticks",
        "100",
        "--cells",
        "8",
        "--summary-every",
        "0",
    ];
    let first = run_ok(&args);
    let second = run_ok(&args);
    assert_eq!(first, second, "same args produce byte-identical output");
    assert!(first.contains("genome_instructions=7"), "output: {first}");
    assert!(
        first.contains("final: tick=100 live_cells=16 births=8 deaths=0"),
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
    let genesis = format!("{manifest}/../../scenarios/genesis_phototroph.json");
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

    let dark = format!("{manifest}/../../scenarios/dark_starvation.json");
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
    let scenario_path = |name: &str| format!("{manifest_dir}/../../scenarios/{name}");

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
