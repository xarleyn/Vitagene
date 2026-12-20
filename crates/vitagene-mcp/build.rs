//! Identify the compiled adapter, independently of the runtime working tree.

use std::env;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn git(args: &[&str]) -> Option<String> {
    let result = Command::new("git").args(args).output().ok()?;
    result.status.success().then_some(())?;
    Some(String::from_utf8(result.stdout).ok()?.trim().to_owned())
}

fn revision(value: &str) -> Option<String> {
    let value = value.trim();
    ((7..=64).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| value.to_ascii_lowercase())
}

fn build_commit() -> Option<String> {
    for var in ["VITAGENE_BUILD_COMMIT", "GITHUB_SHA"] {
        if let Ok(value) = env::var(var)
            && let Some(commit) = revision(&value)
        {
            return Some(commit);
        }
    }
    // An exported source archive may sit inside an unrelated repository.
    if !Path::new("../../.git").exists() {
        return None;
    }
    let mut files = vec!["HEAD".to_owned(), "packed-refs".to_owned()];
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        files.push(branch);
    }
    for name in files {
        if let Some(path) = git(&["rev-parse", "--path-format=absolute", "--git-path", &name])
            && Path::new(&path).is_file()
        {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    revision(&git(&["rev-parse", "--verify", "HEAD"])?)
}

fn main() {
    for name in ["VITAGENE_BUILD_COMMIT", "GITHUB_SHA", "SOURCE_DATE_EPOCH"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    for path in [
        "build.rs",
        "src",
        "Cargo.toml",
        "../../Cargo.lock",
        "../../apps/headless/src",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let commit = build_commit().unwrap_or_default();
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
