//! End-to-end packaging/smoke tests: copy the compiled binary and/or assets
//! to temp directories and run from an unrelated working directory.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn binary_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_vitagene-headless"))
}

fn binary_name() -> String {
    if cfg!(windows) {
        "vitagene-headless.exe".to_owned()
    } else {
        "vitagene-headless".to_owned()
    }
}

fn copy_file(source: &Path, destination: &Path) {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::copy(source, destination).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(destination).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(destination, permissions).unwrap();
    }
}

fn copy_dir(source: &Path, destination: &Path) {
    fs::create_dir_all(destination).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = destination.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            copy_file(&entry.path(), &target);
        }
    }
}

fn run_from(cwd: &Path, binary: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(binary);
    command
        .current_dir(cwd)
        .args(args)
        .env_remove("VITAGENE_ASSETS_DIR")
        .env_remove("VITAGENE_ASSETS")
        .env_remove("VITAGENE_DATA_DIR");
    for (key, value) in envs {
        command.env(key, value);
    }
    // A concurrent fork can briefly inherit the writer for the copied binary.
    // ETXTBSY means exec never started. Never rerun a completed process.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        match command.output() {
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            result => return result.expect("run vitagene-headless"),
        }
    }
}

fn assert_success(output: &Output, context: &str) -> String {
    assert!(
        output.status.success(),
        "{context} failed with {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn packaged_binary_with_next_to_exe_assets_runs_from_arbitrary_cwd() {
    let temp = tempfile::tempdir().unwrap();
    let package = temp.path().join("vitagene-headless-package");
    let run_cwd = temp.path().join("unrelated-cwd");
    fs::create_dir_all(&package).unwrap();
    fs::create_dir_all(&run_cwd).unwrap();

    let packaged_binary = package.join(binary_name());
    copy_file(&binary_path(), &packaged_binary);
    copy_dir(
        &repo_root().join("assets/genomes"),
        &package.join("genomes"),
    );
    copy_dir(
        &repo_root().join("assets/scenarios"),
        &package.join("scenarios"),
    );

    // A scenario shipped next to the exe, resolved by bare filename from an
    // unrelated CWD; its `genome` is relative to the scenario directory
    // (`../genomes/reference/...`).
    fs::write(
        package.join("scenarios/package_custom.json"),
        r#"{
  "name": "package_custom",
  "genome": "../genomes/reference/g0_phototroph.asm",
  "seed": 42,
  "ticks": 120,
  "initial_cells": 2,
  "summary_every": 0
}"#,
    )
    .unwrap();

    let stdout = assert_success(
        &run_from(
            &run_cwd,
            &packaged_binary,
            &[
                "--scenario",
                "genesis_phototroph.json",
                "--ticks",
                "2",
                "--summary-every",
                "0",
            ],
            &[],
        ),
        "packaged genesis scenario",
    );
    assert!(
        stdout.contains("scenario=genesis_phototroph"),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("balanced=true"), "stdout: {stdout}");

    let stdout = assert_success(
        &run_from(
            &run_cwd,
            &packaged_binary,
            &[
                "--scenario",
                "package_custom.json",
                "--ticks",
                "2",
                "--summary-every",
                "0",
            ],
            &[],
        ),
        "packaged custom scenario",
    );
    assert!(
        stdout.contains("scenario=package_custom"),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("balanced=true"), "stdout: {stdout}");

    // Relative path with the `scenarios/` prefix also resolves via the
    // install root next to the executable.
    let stdout = assert_success(
        &run_from(
            &run_cwd,
            &packaged_binary,
            &[
                "--scenario",
                "scenarios/dark_starvation.json",
                "--ticks",
                "2",
                "--summary-every",
                "0",
            ],
            &[],
        ),
        "packaged prefixed scenario",
    );
    assert!(
        stdout.contains("scenario=dark_starvation"),
        "stdout: {stdout}"
    );

    // Packaged directories next to the exe are preferred over embedded
    // fallback: point a custom asset file through --genome.
    fs::write(
        package.join("genomes/reference/custom_idle.asm"),
        "GENE Idle\n    HALT\nEND\n",
    )
    .unwrap();
    let stdout = assert_success(
        &run_from(
            &run_cwd,
            &packaged_binary,
            &[
                "--genome",
                "custom_idle.asm",
                "--ticks",
                "2",
                "--summary-every",
                "0",
            ],
            &[],
        ),
        "packaged custom genome",
    );
    assert!(stdout.contains("genome_instructions=1"), "stdout: {stdout}");
}

#[test]
fn binary_copied_alone_uses_embedded_assets_from_arbitrary_cwd() {
    let temp = tempfile::tempdir().unwrap();
    let alone = temp.path().join("alone");
    let run_cwd = temp.path().join("empty-cwd");
    fs::create_dir_all(&alone).unwrap();
    fs::create_dir_all(&run_cwd).unwrap();
    let binary = alone.join(binary_name());
    copy_file(&binary_path(), &binary);

    let stdout = assert_success(
        &run_from(
            &run_cwd,
            &binary,
            &["--ticks", "2", "--cells", "2", "--summary-every", "0"],
            &[],
        ),
        "embedded default genome",
    );
    assert!(stdout.contains("balanced=true"), "stdout: {stdout}");
    assert!(
        stdout.contains("genomes/reference/g0_phototroph.asm"),
        "stdout: {stdout}"
    );

    let stdout = assert_success(
        &run_from(
            &run_cwd,
            &binary,
            &[
                "--genome",
                "g1_dark_response.asm",
                "--ticks",
                "2",
                "--cells",
                "2",
                "--summary-every",
                "0",
            ],
            &[],
        ),
        "embedded g1 genome",
    );
    assert!(stdout.contains("g1_dark_response.asm"), "stdout: {stdout}");

    let stdout = assert_success(
        &run_from(
            &run_cwd,
            &binary,
            &[
                "--scenario",
                "genesis_phototroph.json",
                "--ticks",
                "2",
                "--summary-every",
                "0",
            ],
            &[],
        ),
        "embedded scenario",
    );
    assert!(
        stdout.contains("scenario=genesis_phototroph"),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("balanced=true"), "stdout: {stdout}");
}

#[test]
fn assets_dir_cli_and_env_override_embedded_assets() {
    let temp = tempfile::tempdir().unwrap();
    let assets = temp.path().join("custom-assets");
    let run_cwd = temp.path().join("cwd");
    fs::create_dir_all(assets.join("scenarios")).unwrap();
    fs::create_dir_all(assets.join("genomes/reference")).unwrap();
    fs::create_dir_all(&run_cwd).unwrap();
    fs::write(
        assets.join("scenarios/from_assets_dir.json"),
        r#"{
  "name": "from_assets_dir",
  "genome": "local_g0.asm",
  "seed": 42,
  "ticks": 120,
  "initial_cells": 2,
  "summary_every": 0
}"#,
    )
    .unwrap();
    fs::write(
        assets.join("scenarios/local_g0.asm"),
        "GENE LocalAsset\n    HALT\nEND\n",
    )
    .unwrap();

    let binary = binary_path();
    let assets_arg = assets.to_str().unwrap();
    let stdout = assert_success(
        &run_from(
            &run_cwd,
            &binary,
            &[
                "--assets-dir",
                assets_arg,
                "--scenario",
                "from_assets_dir.json",
                "--ticks",
                "2",
                "--summary-every",
                "0",
            ],
            &[],
        ),
        "--assets-dir scenario",
    );
    assert!(
        stdout.contains("scenario=from_assets_dir"),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("genome_instructions=1"), "stdout: {stdout}");

    let stdout = assert_success(
        &run_from(
            &run_cwd,
            &binary,
            &[
                "--scenario",
                "from_assets_dir.json",
                "--ticks",
                "2",
                "--summary-every",
                "0",
            ],
            &[("VITAGENE_ASSETS_DIR", assets_arg)],
        ),
        "VITAGENE_ASSETS_DIR scenario",
    );
    assert!(
        stdout.contains("scenario=from_assets_dir"),
        "stdout: {stdout}"
    );

    // CLI --assets-dir wins over the environment variable.
    let other = temp.path().join("other-assets");
    fs::create_dir_all(other.join("scenarios")).unwrap();
    fs::write(
        other.join("scenarios/from_assets_dir.json"),
        r#"{"name":"from_cli_priority","initial_cells":2,"ticks":2,"summary_every":0}"#,
    )
    .unwrap();
    let stdout = assert_success(
        &run_from(
            &run_cwd,
            &binary,
            &[
                "--assets-dir",
                other.to_str().unwrap(),
                "--scenario",
                "from_assets_dir.json",
                "--ticks",
                "2",
                "--summary-every",
                "0",
            ],
            &[("VITAGENE_ASSETS_DIR", assets_arg)],
        ),
        "CLI assets-dir priority",
    );
    assert!(
        stdout.contains("scenario=from_cli_priority"),
        "stdout: {stdout}"
    );
}

#[test]
fn scenario_absolute_path_resolves_genome_relative_to_its_directory() {
    let temp = tempfile::tempdir().unwrap();
    let scenario_dir = temp.path().join("my-scenario");
    let run_cwd = temp.path().join("other-cwd");
    fs::create_dir_all(&scenario_dir).unwrap();
    fs::create_dir_all(&run_cwd).unwrap();
    fs::write(
        scenario_dir.join("custom.json"),
        r#"{
  "name": "relative_genome",
  "genome": "nearby.asm",
  "initial_cells": 2,
  "summary_every": 0
}"#,
    )
    .unwrap();
    fs::write(
        scenario_dir.join("nearby.asm"),
        "GENE Nearby\n    HALT\nEND\n",
    )
    .unwrap();
    fs::write(run_cwd.join("nearby.asm"), "GENE WrongCwd\n    HALT\nEND\n").unwrap();

    let scenario = scenario_dir.join("custom.json");
    let stdout = assert_success(
        &run_from(
            &run_cwd,
            &binary_path(),
            &[
                "--scenario",
                scenario.to_str().unwrap(),
                "--ticks",
                "2",
                "--summary-every",
                "0",
            ],
            &[],
        ),
        "scenario-relative genome",
    );
    assert!(
        stdout.contains("scenario=relative_genome"),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("genome_instructions=1"), "stdout: {stdout}");
}

#[test]
fn missing_asset_reports_searched_paths_and_fails_nonzero() {
    let temp = tempfile::tempdir().unwrap();
    let run_cwd = temp.path().join("cwd");
    fs::create_dir_all(&run_cwd).unwrap();
    let output = run_from(
        &run_cwd,
        &binary_path(),
        &["--genome", "definitely_missing.asm", "--ticks", "1"],
        &[],
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("failed to read genome `definitely_missing.asm`"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("searched paths"), "stderr: {stderr}");
    assert!(
        stderr.contains("definitely_missing.asm"),
        "stderr: {stderr}"
    );
}

#[test]
fn cli_version_prints_semver_commit_and_build_info() {
    let output = run_from(&std::env::temp_dir(), &binary_path(), &["--version"], &[]);
    let stdout = assert_success(&output, "--version");
    assert!(stdout.starts_with("vitagene-headless "), "stdout: {stdout}");
    assert!(
        stdout.contains(env!("CARGO_PKG_VERSION")),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("(commit "), "stdout: {stdout}");
    assert!(stdout.contains(", "), "stdout: {stdout}");
}
