//! Build-time revision shared by the CLI, benchmark and MCP adapter.

use std::env;
use std::path::Path;
use std::process::Command;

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

pub fn build_commit(root: &str) -> Option<String> {
    println!("cargo:rerun-if-changed={root}/scripts/build_revision.rs");
    for name in ["VITAGENE_BUILD_COMMIT", "GITHUB_SHA"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    for var in ["VITAGENE_BUILD_COMMIT", "GITHUB_SHA"] {
        if let Ok(value) = env::var(var)
            && let Some(commit) = revision(&value)
        {
            return Some(commit);
        }
    }
    // An exported source archive may sit inside an unrelated repository.
    if !Path::new(root).join(".git").exists() {
        return None;
    }
    let mut files = vec!["HEAD".to_owned(), "packed-refs".to_owned()];
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        files.push(branch);
    }
    for name in files {
        if let Some(path) = git(&["rev-parse", "--path-format=absolute", "--git-path", &name]) {
            let path = Path::new(&path);
            if path.is_file() {
                println!("cargo:rerun-if-changed={}", path.display());
            } else if name.starts_with("refs/") {
                // A commit on a packed branch creates a loose ref. Watch
                // its nearest existing ancestor until the file appears.
                if let Some(parent) = path.ancestors().find(|p| p.is_dir()) {
                    println!("cargo:rerun-if-changed={}", parent.display());
                }
            }
        }
    }
    revision(&git(&["rev-parse", "--verify", "HEAD"])?)
}
