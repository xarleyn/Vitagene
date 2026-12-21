//! One-shot seed corpus generator for the checked-in fuzz corpus.
//!
//! Run with:
//! `cargo run --manifest-path fuzz/Cargo.toml --no-default-features --example gen_seeds`
//!
//! It derives valid VGEN genomes from the reference `.asm` sources and valid
//! v2 snapshot section payloads from `WorldSnapshotV2::fixture_v2()`, so the
//! checked-in corpus contains real encoded fixtures rather than only malformed
//! text.

use std::fs;
use std::path::Path;

use vitagene_genome::assemble;
use vitagene_protocol::WorldSnapshotV2;
use vitagene_protocol::fixture_manifest_params_v2;

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo = root.parent().expect("fuzz/ sits in repository root");
    for (src, dst) in [
        (
            "assets/genomes/reference/g0_phototroph.asm",
            "g0_phototroph.vgen",
        ),
        (
            "assets/genomes/reference/g1_dark_response.asm",
            "g1_dark_response.vgen",
        ),
        (
            "assets/genomes/reference/g2_detritivore.asm",
            "g2_detritivore.vgen",
        ),
    ] {
        let asm = fs::read_to_string(repo.join(src)).expect("reference genome source");
        let genome = assemble(&asm).expect("reference genome assembles");
        let bytes = genome.encode().expect("reference genome encodes");
        for target in [
            "genevm_decode",
            "genevm_mutate",
            "vgen_decode",
            "genome_mutate",
        ] {
            let dir = root.join("corpus").join(target);
            fs::create_dir_all(&dir).expect("create corpus target dir");
            fs::write(dir.join(dst), &bytes).expect("write vgen seed");
        }
    }

    let snapshot = WorldSnapshotV2::fixture_v2();
    let sections = snapshot.encode_sections().expect("v2 fixture sections");
    let manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params_v2(vitagene_protocol::BranchId::from_u128(1), None),
        )
        .expect("v2 fixture manifest");
    let payload = manifest.encode_payload().expect("manifest payload");
    let dir = root.join("corpus").join("snapshot_v2");
    fs::create_dir_all(&dir).expect("create snapshot_v2 seed dir");
    fs::write(dir.join("manifest_v2.bin"), payload).expect("write v2 manifest seed");
    for section in &sections {
        let name = format!(
            "section_{:02}_{}.bin",
            section.kind.as_u16(),
            section.logical_key.len()
        );
        fs::write(dir.join(name), &section.canonical_payload).expect("write v2 section seed");
    }
}
