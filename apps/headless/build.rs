//! Embed version/build metadata available at compile time.

use std::env;

#[path = "../../scripts/build_revision.rs"]
mod build_revision;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let commit = build_revision::build_commit("../..")
        .map(|s| s.chars().take(12).collect::<String>())
        .unwrap_or_else(|| "unknown".to_owned());
    let profile = env::var("PROFILE").unwrap_or_else(|_| "unknown".to_owned());
    let target = env::var("TARGET").unwrap_or_else(|_| "unknown".to_owned());
    println!("cargo:rustc-env=VITAGENE_BUILD_COMMIT={commit}");
    println!("cargo:rustc-env=VITAGENE_BUILD_PROFILE={profile}");
    println!("cargo:rustc-env=VITAGENE_BUILD_TARGET={target}");
}
