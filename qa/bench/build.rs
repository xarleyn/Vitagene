//! Record the source revision at build time, independently of the launch path.

#[path = "../../scripts/build_revision.rs"]
mod build_revision;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let commit = build_revision::build_commit("../..").unwrap_or_default();
    println!("cargo:rustc-env=VITAGENE_BENCH_COMMIT={commit}");
}
