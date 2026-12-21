use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use crate::assets::{
    AssetOrigin, AssetResolver, DEFAULT_GENOME_REL, EMBEDDED_GENOMES, EMBEDDED_SCENARIOS,
};
use crate::data_dir::{
    DataDirEnv, DataDirError, DataPlatform, ensure_writable_dir, resolve_data_root,
    resolve_repository_dir,
};
use crate::version;

fn temp_dir(tag: &str) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "vitagene-release-test-{tag}-{}-{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn empty_resolver(cwd: PathBuf) -> AssetResolver {
    AssetResolver::new(None, None, None, cwd)
}

#[test]
fn embedded_g0_g1_g2_and_base_scenarios_are_available_without_files() {
    let root = temp_dir("embedded");
    let cwd = root.join("empty-cwd");
    fs::create_dir_all(&cwd).unwrap();
    let resolver = empty_resolver(cwd);

    assert!(EMBEDDED_GENOMES.len() >= 3);
    assert!(EMBEDDED_SCENARIOS.len() >= 2);

    let g0 = resolver.default_genome().unwrap();
    assert_eq!(g0.origin, AssetOrigin::Embedded(DEFAULT_GENOME_REL));
    assert_eq!(g0.label, DEFAULT_GENOME_REL);
    assert!(g0.source.contains("GENE"));
    assert!(!g0.source.is_empty());

    for name in ["g1_dark_response.asm", "g2_detritivore.asm"] {
        let asset = resolver.resolve_cli_genome(Some(name)).unwrap();
        assert!(
            matches!(asset.origin, AssetOrigin::Embedded(_)),
            "{name} should resolve to embedded asset"
        );
        assert!(asset.label.ends_with(name));
        assert!(!asset.source.is_empty());
    }

    for scenario in ["genesis_phototroph.json", "dark_starvation.json"] {
        let loaded = resolver.load_scenario(scenario).unwrap();
        assert!(matches!(loaded.origin, AssetOrigin::Embedded(_)));
        assert!(loaded.dir.is_none());
        assert!(loaded.source.contains("\"name\""));
    }
    let bare = resolver.load_scenario("dark_starvation").unwrap();
    assert!(matches!(bare.origin, AssetOrigin::Embedded(_)));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn workspace_assets_are_read_from_disk_from_root_and_cargo_profile() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let profile = root.join("target/debug");
    let assets = root.join("assets");
    fs::create_dir_all(&profile).unwrap();
    write_file(&root.join("Cargo.toml"), "[workspace]");
    write_file(&root.join("rust-toolchain.toml"), "[toolchain]");
    write_file(&assets.join(DEFAULT_GENOME_REL), "local genome");
    write_file(
        &assets.join("scenarios/dark_starvation.json"),
        "local scenario",
    );
    let relative = empty_resolver(assets);
    let scenario = relative
        .load_scenario("scenarios/dark_starvation.json")
        .unwrap();
    let genome = relative
        .resolve_scenario_genome(
            "../genomes/reference/g0_phototroph.asm",
            scenario.dir.as_deref(),
        )
        .unwrap();
    assert_eq!(
        genome.label,
        "scenarios/../genomes/reference/g0_phototroph.asm"
    );
    assert_eq!(genome.source, "local genome");
    for resolver in [
        empty_resolver(root.to_owned()),
        AssetResolver::new(None, None, Some(profile.clone()), profile),
    ] {
        let scenario = resolver
            .load_scenario("scenarios/dark_starvation.json")
            .unwrap();
        assert_eq!(scenario.source, "local scenario");
        assert_eq!(resolver.default_genome().unwrap().source, "local genome");
        let genome = resolver
            .resolve_scenario_genome(
                "../genomes/reference/g0_phototroph.asm",
                scenario.dir.as_deref(),
            )
            .unwrap();
        assert_eq!(genome.source, "local genome");
    }
}

#[test]
fn resolver_precedence_is_cli_then_env_then_executable_root() {
    let root = temp_dir("precedence");
    let explicit = root.join("explicit");
    let env = root.join("env");
    let exe = root.join("exe");
    let cwd = root.join("cwd");
    fs::create_dir_all(&cwd).unwrap();

    write_file(
        &explicit.join(DEFAULT_GENOME_REL),
        "GENE Explicit\n    HALT\nEND\n",
    );
    write_file(&env.join(DEFAULT_GENOME_REL), "GENE Env\n    HALT\nEND\n");
    write_file(&exe.join(DEFAULT_GENOME_REL), "GENE Exe\n    HALT\nEND\n");

    let cli_resolver = AssetResolver::new(
        Some(explicit.clone()),
        Some(env.clone()),
        Some(exe.clone()),
        cwd.clone(),
    );
    let from_cli = cli_resolver.default_genome().unwrap();
    assert_eq!(from_cli.source, "GENE Explicit\n    HALT\nEND\n");
    assert_eq!(
        from_cli.label,
        explicit.join(DEFAULT_GENOME_REL).display().to_string()
    );

    let env_resolver = AssetResolver::new(None, Some(env.clone()), Some(exe.clone()), cwd.clone());
    let from_env = env_resolver.default_genome().unwrap();
    assert_eq!(from_env.source, "GENE Env\n    HALT\nEND\n");

    let exe_resolver = AssetResolver::new(None, None, Some(exe.clone()), cwd);
    let from_exe = exe_resolver.default_genome().unwrap();
    assert_eq!(from_exe.source, "GENE Exe\n    HALT\nEND\n");

    let _ = fs::remove_dir_all(root);
}

#[test]
fn resolver_error_lists_every_searched_path_and_embedded_names() {
    let root = temp_dir("missing");
    let explicit = root.join("assets");
    let exe = root.join("install");
    let cwd = root.join("elsewhere");
    fs::create_dir_all(&cwd).unwrap();
    let resolver = AssetResolver::new(Some(explicit.clone()), None, Some(exe.clone()), cwd.clone());

    let error = resolver
        .resolve_cli_genome(Some("missing.asm"))
        .unwrap_err();
    let message = error.to_string();
    assert!(message.contains("missing.asm"), "message: {message}");
    assert!(message.contains("searched paths"), "message: {message}");
    assert!(
        message.contains(&explicit.join("missing.asm").display().to_string()),
        "message: {message}"
    );
    assert!(
        message.contains(&exe.join("assets").join("missing.asm").display().to_string()),
        "message: {message}"
    );
    assert!(message.contains("embedded genome"), "message: {message}");
    assert!(message.contains("g0_phototroph.asm"), "message: {message}");

    let scenario_error = resolver.load_scenario("missing-scenario.json").unwrap_err();
    let scenario_message = scenario_error.to_string();
    assert!(
        scenario_message.contains("searched paths"),
        "message: {scenario_message}"
    );
    assert!(
        scenario_message.contains("genesis_phototroph.json"),
        "message: {scenario_message}"
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn scenario_relative_genome_paths_resolve_from_scenario_directory() {
    let root = temp_dir("scenario-dir");
    let scenario_dir = root.join("scenarios");
    let other_cwd = root.join("cwd");
    fs::create_dir_all(&other_cwd).unwrap();
    let scenario_path = scenario_dir.join("custom.json");
    write_file(
        &scenario_path,
        r#"{"name":"custom","genome":"local_g0.asm"}"#,
    );
    write_file(
        &scenario_dir.join("local_g0.asm"),
        "GENE LocalG0\n    HALT\nEND\n",
    );
    write_file(
        &other_cwd.join("local_g0.asm"),
        "GENE WrongCwd\n    HALT\nEND\n",
    );

    let resolver = empty_resolver(other_cwd);
    let loaded = resolver
        .load_scenario(scenario_path.to_str().unwrap())
        .unwrap();
    assert_eq!(loaded.dir.as_deref(), Some(scenario_dir.as_path()));
    let genome = resolver
        .resolve_scenario_genome("local_g0.asm", loaded.dir.as_deref())
        .unwrap();
    assert_eq!(genome.source, "GENE LocalG0\n    HALT\nEND\n");
    assert_eq!(
        genome.label,
        scenario_dir.join("local_g0.asm").display().to_string()
    );

    // The shipped scenario layout uses `../genomes/reference/...` relative to
    // `<root>/scenarios/`.
    let package = root.join("package");
    let package_scenarios = package.join("scenarios");
    write_file(
        &package_scenarios.join("../genomes/reference/g0_phototroph.asm"),
        "GENE PackageRoot\n    HALT\nEND\n",
    );
    write_file(
        &package_scenarios.join("packaged.json"),
        r#"{"name":"packaged","genome":"../genomes/reference/g0_phototroph.asm"}"#,
    );
    let package_resolver = empty_resolver(root.join("unrelated"));
    let loaded = package_resolver
        .load_scenario(package_scenarios.join("packaged.json").to_str().unwrap())
        .unwrap();
    let genome = package_resolver
        .resolve_scenario_genome(
            "../genomes/reference/g0_phototroph.asm",
            loaded.dir.as_deref(),
        )
        .unwrap();
    assert_eq!(genome.source, "GENE PackageRoot\n    HALT\nEND\n");

    let _ = fs::remove_dir_all(root);
}

#[test]
fn scenario_bare_name_resolves_from_asset_root_scenarios_dir() {
    let root = temp_dir("scenario-root");
    let assets = root.join("assets");
    let cwd = root.join("cwd");
    fs::create_dir_all(&cwd).unwrap();
    write_file(
        &assets.join("scenarios/custom-asset.json"),
        r#"{"name":"custom-asset"}"#,
    );
    let resolver = AssetResolver::new(Some(assets.clone()), None, None, cwd);

    let by_name = resolver.load_scenario("custom-asset.json").unwrap();
    assert_eq!(by_name.source, r#"{"name":"custom-asset"}"#);
    assert_eq!(
        by_name.dir.as_deref(),
        Some(assets.join("scenarios").as_path())
    );

    let by_path = resolver
        .load_scenario("scenarios/custom-asset.json")
        .unwrap();
    assert_eq!(by_path.source, r#"{"name":"custom-asset"}"#);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn data_dir_resolves_windows_and_linux_defaults_without_temp_fallback() {
    let base = DataDirEnv {
        platform: Some(DataPlatform::Windows),
        explicit_data_dir: None,
        local_app_data: Some(OsString::from("C:/Users/test/AppData/Local")),
        xdg_data_home: None,
        home: None,
        allow_temp_for_tests: false,
        temp_dir: PathBuf::from("C:/temp"),
    };
    assert_eq!(
        resolve_data_root(&base).unwrap(),
        PathBuf::from("C:/Users/test/AppData/Local").join("Vitagene")
    );
    assert_eq!(
        resolve_repository_dir(&base, "abc").unwrap(),
        PathBuf::from("C:/Users/test/AppData/Local")
            .join("Vitagene")
            .join("worlds")
            .join("abc")
    );

    let linux_xdg = DataDirEnv {
        platform: Some(DataPlatform::Linux),
        local_app_data: Some(OsString::from("C:/ignored")),
        xdg_data_home: Some(OsString::from("/home/test/.local/share")),
        home: Some(OsString::from("/home/test")),
        ..base.clone()
    };
    assert_eq!(
        resolve_data_root(&linux_xdg).unwrap(),
        PathBuf::from("/home/test/.local/share").join("vitagene")
    );

    let linux_home = DataDirEnv {
        platform: Some(DataPlatform::Linux),
        xdg_data_home: None,
        home: Some(OsString::from("/home/test")),
        ..base.clone()
    };
    assert_eq!(
        resolve_data_root(&linux_home).unwrap(),
        PathBuf::from("/home/test")
            .join(".local")
            .join("share")
            .join("vitagene")
    );

    let explicit = DataDirEnv {
        explicit_data_dir: Some(OsString::from("D:/vitagene-data")),
        ..base.clone()
    };
    assert_eq!(
        resolve_data_root(&explicit).unwrap(),
        PathBuf::from("D:/vitagene-data")
    );

    let missing_windows = DataDirEnv {
        local_app_data: None,
        ..base.clone()
    };
    assert!(matches!(
        resolve_data_root(&missing_windows),
        Err(DataDirError::MissingBaseDir {
            platform: "Windows",
            ..
        })
    ));
    let missing_linux = DataDirEnv {
        platform: Some(DataPlatform::Linux),
        xdg_data_home: None,
        home: None,
        ..base.clone()
    };
    assert!(matches!(
        resolve_data_root(&missing_linux),
        Err(DataDirError::MissingBaseDir {
            platform: "Linux",
            ..
        })
    ));

    let temp_windows = DataDirEnv {
        allow_temp_for_tests: true,
        ..missing_windows
    };
    assert_eq!(
        resolve_data_root(&temp_windows).unwrap(),
        PathBuf::from("C:/temp").join("Vitagene")
    );
    let temp_linux = DataDirEnv {
        allow_temp_for_tests: true,
        ..missing_linux
    };
    assert_eq!(
        resolve_data_root(&temp_linux).unwrap(),
        PathBuf::from("C:/temp").join("vitagene")
    );

    let unsupported = DataDirEnv {
        platform: None,
        allow_temp_for_tests: true,
        ..base
    };
    assert!(matches!(
        resolve_data_root(&unsupported),
        Err(DataDirError::UnsupportedPlatform)
    ));
}

#[test]
fn data_dir_writable_check_creates_directory_and_rejects_non_directory() {
    let root = temp_dir("writable");
    let target = root.join("nested").join("worlds");
    ensure_writable_dir(&target).unwrap();
    assert!(target.is_dir());
    let leftovers: Vec<_> = fs::read_dir(&target)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .collect();
    assert!(
        leftovers.is_empty(),
        "probe file left behind: {leftovers:?}"
    );

    let file = root.join("not-a-dir");
    fs::write(&file, b"x").unwrap();
    let error = ensure_writable_dir(&file).unwrap_err();
    assert!(matches!(error, DataDirError::NotWritable { .. }));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn version_line_includes_semver_commit_and_build_info() {
    let line = version::version_line("vitagene-headless");
    assert!(line.starts_with("vitagene-headless "), "line: {line}");
    assert!(line.contains(env!("CARGO_PKG_VERSION")), "line: {line}");
    assert!(line.contains("(commit "), "line: {line}");
    assert!(!version::GIT_COMMIT.is_empty());
    assert!(!version::BUILD_PROFILE.is_empty());
    assert!(!version::BUILD_TARGET.is_empty());
    let metadata = version::build_metadata();
    assert!(metadata.starts_with(env!("CARGO_PKG_VERSION")));
    assert!(metadata.contains('+'));
    assert!(metadata.contains(version::GIT_COMMIT));
}
