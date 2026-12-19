//! Version and build metadata printed by `--version`.
//!
//! The crate version comes from Cargo (`version.workspace = true`); commit,
//! build profile and target triple are provided by `build.rs` (commit falls
//! back to `unknown` when neither git nor `GITHUB_SHA` is available).

/// Crate/semver version of the headless binary.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Short git commit (or `unknown`) captured at build time.
pub const GIT_COMMIT: &str = env!("VITAGENE_BUILD_COMMIT");
/// Cargo build profile (`release`, `debug`, ...).
pub const BUILD_PROFILE: &str = env!("VITAGENE_BUILD_PROFILE");
/// Rust target triple used for the build.
pub const BUILD_TARGET: &str = env!("VITAGENE_BUILD_TARGET");

/// Formats the one-line `--version` output:
/// `<binary> <semver> (commit <short>, <profile>, <target>)`.
pub fn version_line(binary: &str) -> String {
    format!("{binary} {VERSION} (commit {GIT_COMMIT}, {BUILD_PROFILE}, {BUILD_TARGET})")
}

/// Semver build metadata string (`<version>+<profile>.<target>.<commit>`)
/// for callers that need machine-readable versioning.
#[allow(dead_code)]
pub fn build_metadata() -> String {
    format!("{VERSION}+{BUILD_PROFILE}.{BUILD_TARGET}.{GIT_COMMIT}")
}
