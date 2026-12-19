//! Embed version/build metadata available at compile time.

use std::env;
use std::process::Command;

fn git_commit() -> String {
    if let Ok(value) = env::var("VITAGENE_BUILD_COMMIT")
        && !value.trim().is_empty()
    {
        return value.trim().chars().take(12).collect();
    }
    if let Ok(value) = env::var("GITHUB_SHA")
        && !value.trim().is_empty()
    {
        return value.trim().chars().take(12).collect();
    }
    let output = Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .current_dir(env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".to_owned()))
        .output();
    match output {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if text.is_empty() {
                "unknown".to_owned()
            } else {
                text
            }
        }
        _ => "unknown".to_owned(),
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=VITAGENE_BUILD_COMMIT");
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../.git/HEAD");

    let commit = git_commit();
    let profile = env::var("PROFILE").unwrap_or_else(|_| "unknown".to_owned());
    let target = env::var("TARGET").unwrap_or_else(|_| "unknown".to_owned());
    println!("cargo:rustc-env=VITAGENE_BUILD_COMMIT={commit}");
    println!("cargo:rustc-env=VITAGENE_BUILD_PROFILE={profile}");
    println!("cargo:rustc-env=VITAGENE_BUILD_TARGET={target}");
}
