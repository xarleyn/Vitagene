#[path = "../../../scripts/build_revision.rs"]
mod build_revision;

fn main() {
    let revision = build_revision::build_commit("../../..").unwrap_or_else(|| "unknown".into());
    println!(
        "cargo:rustc-env=VITAGENE_LAN_REVISION={}",
        revision.chars().take(12).collect::<String>()
    );
}
