use super::*;

#[test]
fn probe_returns_non_empty_required_fields() {
    let env = probe_environment("unit test");
    assert!(!env.cpu.is_empty());
    assert!(!env.os.is_empty());
    assert!(!env.rustc.is_empty());
    assert_eq!(
        env.cargo_profile,
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    assert_eq!(env.background_load_notes, "unit test");
}

#[test]
fn lock_parser_finds_known_workspace_packages() {
    assert!(read_lock_package_version("criterion").is_some());
    assert!(read_lock_package_version("serde_json").is_some());
    assert!(read_lock_package_version("definitely-not-a-package").is_none());
    assert!(cargo_lock_digest().is_some_and(|value| value.starts_with("blake3:")));
}

#[test]
fn engine_probe_has_fixed_algorithm_and_isa() {
    let engine = probe_engine();
    assert_eq!(engine.state_hash_algorithm, "blake3-256");
    assert_eq!(engine.isa_version, vitagene_genome::ISA_VERSION);
    assert!(engine.engine_build.starts_with("vitagene-bench "));
}
