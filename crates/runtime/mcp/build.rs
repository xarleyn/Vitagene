//! Identify the compiled adapter, independently of the runtime working tree.

use std::env;
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "../../../scripts/build_revision.rs"]
mod build_revision;
use build_revision::build_commit;

fn main() {
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    for path in [
        "build.rs",
        "src",
        "Cargo.toml",
        "../../../Cargo.lock",
        "../../../apps/headless/src",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let commit = build_commit("../../..").unwrap_or_default();
    let epoch = env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
        });
    println!("cargo:rustc-env=VITAGENE_MCP_COMMIT={commit}");
    println!("cargo:rustc-env=VITAGENE_MCP_BUILD_EPOCH={epoch}");
}
