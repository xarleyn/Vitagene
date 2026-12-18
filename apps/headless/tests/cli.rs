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
    let version = run_ok(&["--version"]);
    assert!(
        version.starts_with("vitagene-headless "),
        "version: {version}"
    );
}
