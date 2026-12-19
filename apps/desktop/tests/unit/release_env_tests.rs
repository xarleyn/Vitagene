use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

use crate::assets::{AssetOrigin, AssetResolver, DEFAULT_GENOME_REL};
use crate::data_dir::{
    DataDirEnv, DataDirError, DataPlatform, ensure_writable_dir, resolve_repository_dir,
};

#[test]
fn desktop_shared_data_dir_resolves_windows_and_linux_paths() {
    let windows = DataDirEnv {
        platform: Some(DataPlatform::Windows),
        explicit_data_dir: None,
        local_app_data: Some(OsString::from("C:/Users/test/AppData/Local")),
        xdg_data_home: None,
        home: None,
        allow_temp_for_tests: false,
        temp_dir: PathBuf::from("C:/temp"),
    };
    assert_eq!(
        resolve_repository_dir(&windows, "world").unwrap(),
        PathBuf::from("C:/Users/test/AppData/Local")
            .join("Vitagene")
            .join("worlds")
            .join("world")
    );

    let linux = DataDirEnv {
        platform: Some(DataPlatform::Linux),
        local_app_data: None,
        xdg_data_home: Some(OsString::from("/home/test/.local/share")),
        home: Some(OsString::from("/home/test")),
        allow_temp_for_tests: false,
        temp_dir: PathBuf::from("/tmp"),
        explicit_data_dir: None,
    };
    assert_eq!(
        resolve_repository_dir(&linux, "world").unwrap(),
        PathBuf::from("/home/test/.local/share")
            .join("vitagene")
            .join("worlds")
            .join("world")
    );

    let missing = DataDirEnv {
        platform: Some(DataPlatform::Linux),
        local_app_data: None,
        xdg_data_home: None,
        home: None,
        allow_temp_for_tests: false,
        temp_dir: PathBuf::from("/tmp"),
        explicit_data_dir: None,
    };
    assert!(matches!(
        resolve_repository_dir(&missing, "world"),
        Err(DataDirError::MissingBaseDir { .. })
    ));
}

#[test]
fn desktop_shared_assets_resolver_has_embedded_references() {
    let temp = std::env::temp_dir().join(format!(
        "vitagene-desktop-assets-test-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&temp);
    fs::create_dir_all(&temp).unwrap();
    let resolver = AssetResolver::new(None, None, None, temp.clone());
    let g0 = resolver.default_genome().unwrap();
    assert_eq!(g0.origin, AssetOrigin::Embedded(DEFAULT_GENOME_REL));
    let g2 = resolver
        .resolve_cli_genome(Some("g2_detritivore.asm"))
        .unwrap();
    assert!(matches!(g2.origin, AssetOrigin::Embedded(_)));
    let scenario = resolver.load_scenario("genesis_phototroph.json").unwrap();
    assert!(matches!(scenario.origin, AssetOrigin::Embedded(_)));
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn desktop_data_dir_writable_probe_creates_and_checks() {
    let root = std::env::temp_dir().join(format!(
        "vitagene-desktop-writable-test-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let target = root.join("worlds");
    ensure_writable_dir(&target).unwrap();
    assert!(target.is_dir());
    let _ = fs::remove_dir_all(&root);
}
