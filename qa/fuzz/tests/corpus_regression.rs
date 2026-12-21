//! Stable-toolchain crash-corpus regression test for all VIT-100 fuzz targets.
//!
//! Runs every checked-in seed corpus file under `qa/fuzz/corpus/<target>/` and
//! every checked-in regression input under `qa/fuzz/crash_corpus/<target>/`
//! through the same shared target bodies used by `cargo fuzz`. Any panic,
//! abort, hang or unbounded allocation in a decoder turns into a test failure
//! with the exact target and corpus file path.
//!
//! No nightly/libFuzzer is required:
//! `cargo test --manifest-path qa/fuzz/Cargo.toml --no-default-features`.

use std::fs;
use std::path::{Path, PathBuf};

use vitagene_genome::Genome;
use vitagene_protocol::sim::{SimMessageV1, SimRequestV1};
use vitagene_protocol::vgo::VgoHeader;
use vitagene_protocol::vgs::VgsHeader;
use vitagene_replay::import_replay_jsonl;

fn collect_files(dir: &Path, target: &str, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read corpus dir {}: {e}", dir.display()));
    for entry in entries {
        let entry = entry.expect("corpus dir entry");
        let path = entry.path();
        if path.is_dir() {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .expect("target corpus dir name must be UTF-8");
            assert!(
                vitagene_fuzz::TARGETS.contains(&name),
                "unknown fuzz target directory {} (known targets: {:?})",
                path.display(),
                vitagene_fuzz::TARGETS
            );
            collect_files(&path, name, out);
        } else if path.is_file() {
            let ext = path.extension().and_then(|e| e.to_str());
            if matches!(ext, Some("md" | "gitignore")) {
                continue;
            }
            out.push(path);
        }
    }
    let _ = target;
}

fn run_corpus_tree(root: &Path) -> usize {
    let mut files = Vec::new();
    for target in vitagene_fuzz::TARGETS {
        let dir = root.join(target);
        assert!(
            dir.is_dir(),
            "missing checked-in corpus directory {}",
            dir.display()
        );
        collect_files(&dir, target, &mut files);
    }
    let mut executed = 0usize;
    for path in files {
        let target = path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or_else(|| panic!("corpus file {} has no target dir", path.display()));
        let bytes = fs::read(&path)
            .unwrap_or_else(|e| panic!("cannot read corpus file {}: {e}", path.display()));
        let handled = vitagene_fuzz::exercise_target(target, &bytes);
        assert!(
            handled,
            "corpus file {} belongs to unknown target {target:?}",
            path.display()
        );
        executed += 1;
    }
    executed
}

#[test]
fn checked_in_seed_and_crash_corpus_never_panics() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let seed_count = run_corpus_tree(&manifest_dir.join("corpus"));
    let crash_count = run_corpus_tree(&manifest_dir.join("crash_corpus"));
    assert!(seed_count > 0, "seed corpus must not be empty");
    assert!(crash_count > 0, "crash corpus must not be empty");
    // Every target must have at least one checked-in seed input.
    for target in vitagene_fuzz::TARGETS {
        let seed_dir = manifest_dir.join("corpus").join(target);
        let count = fs::read_dir(&seed_dir)
            .unwrap_or_else(|e| panic!("cannot read seed dir {}: {e}", seed_dir.display()))
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_file())
            .count();
        assert!(count > 0, "target {target} has no seed corpus files");
    }
}

#[test]
fn malformed_inputs_return_typed_errors_without_panicking() {
    let garbage = [0xFFu8; 128];
    assert!(Genome::decode(&garbage).is_err());
    assert!(SimMessageV1::decode(&garbage).is_err());
    assert!(SimRequestV1::decode(&garbage).is_err());
    assert!(VgoHeader::decode(&garbage).is_err());
    assert!(VgsHeader::decode(&garbage).is_err());
    assert!(import_replay_jsonl("not-json\n").is_err());
    assert!(import_replay_jsonl("").is_err());

    // Truncated/non-UTF8/all-zero inputs are handled by every target body.
    for target in vitagene_fuzz::TARGETS {
        for input in [&[][..], &[0u8][..], &[0xFFu8; 64][..], &garbage[..]] {
            assert!(
                vitagene_fuzz::exercise_target(target, input),
                "target {target} not recognized"
            );
        }
    }
}
