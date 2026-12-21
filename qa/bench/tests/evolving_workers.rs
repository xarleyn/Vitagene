//! Full E10K determinism check. Keep hash, DTO and disk I/O outside timings.
//! cargo test --locked --release -p vitagene-bench --test evolving_workers -- --ignored --nocapture

use tempfile::TempDir;
use vitagene_bench::config::{
    BenchmarkKind, DEFAULT_CHUNK_SIZE, DEFAULT_EVOLVING_WARMUP_TICKS, E10K_CELLS, build_sim_config,
};
use vitagene_bench::runner::DEFAULT_EXECUTION_CHUNK_SIZE;
use vitagene_persistence::{CommitRequest, WorldRepository};
use vitagene_scheduler::{ExecutionRuntime, HOST_BRANCH_ID, HOST_WORLD_ID, Simulation};

const WINDOW: u64 = 300;
const END: u64 = DEFAULT_EVOLVING_WARMUP_TICKS + WINDOW;
// Historical 1-worker runs, 60 + 300 ticks, benchmarks/baseline-2026-12-20/evolving.
const WORLDS: [(u64, &str); 3] = [
    (
        42,
        "0a54ce77b131668df4c0c1dc65a07b38ebbfcf8440f512fbea88ff652ee21c8a",
    ),
    (
        43,
        "52b737cc1de8a31e7da00344a0b44a396ab4647f4d5309e62314667cc91aa95c",
    ),
    (
        44,
        "156feef704e3414b4ecd6b93e957777be93f1910bab9e67a55db20642c97fea3",
    ),
];

#[test]
#[ignore = "12 complete E10K runs and independent v2 repositories"]
fn evolving_workers_agree_on_hash_checkpoint_bytes_and_minimum_population() {
    for (seed, golden) in WORLDS {
        let kind = BenchmarkKind::E10k;
        let config = build_sim_config(kind, seed, WINDOW, DEFAULT_CHUNK_SIZE).unwrap();
        let mut reference = None;
        for (workers, chunk) in [
            (1, DEFAULT_EXECUTION_CHUNK_SIZE),
            (2, 63),
            (4, 256),
            (8, 511),
        ] {
            let mut sim = Simulation::from_asm(config.clone(), kind.genome_asm()).unwrap();
            sim.set_execution_runtime(ExecutionRuntime::new(workers, chunk).unwrap())
                .unwrap();
            let mut minimum = usize::MAX;
            let mut hashes = Vec::new();
            for tick in 1..=END {
                sim.step().unwrap();
                if tick >= DEFAULT_EVOLVING_WARMUP_TICKS {
                    minimum = minimum.min(sim.cells().len());
                }
                // Compare at the warmup boundary, around division, and
                // throughout the crowded second half of the run.
                if matches!(tick, 103..=105) || tick % DEFAULT_EVOLVING_WARMUP_TICKS == 0 {
                    assert!(
                        sim.audit().balanced,
                        "seed={seed} workers={workers} tick={tick}"
                    );
                    hashes.push(sim.state_hash());
                }
            }
            assert!(minimum >= E10K_CELLS as usize);
            assert_eq!(
                sim.state_hash_hex(),
                golden,
                "seed={seed} workers={workers}"
            );
            let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
            let dir = TempDir::new().unwrap();
            let repo = WorldRepository::open(dir.path()).unwrap();
            let id = repo
                .commit_snapshot_v2(
                    &snapshot,
                    CommitRequest::manual(HOST_BRANCH_ID, None, "E10K"),
                )
                .unwrap();
            let manifest = repo.load_manifest(id).unwrap().encode_payload().unwrap();
            let disk = repo.load_checkpoint_v2(id).unwrap();
            assert!(
                disk == snapshot,
                "disk round trip seed={seed} workers={workers}"
            );
            let sections = disk.encode_sections().unwrap();
            if let Some((ref_hashes, ref_min, ref_dto, ref_sections, ref_manifest, ref_id)) =
                &reference
            {
                assert_eq!(ref_hashes, &hashes, "seed={seed} workers={workers}");
                assert_eq!(*ref_min, minimum);
                assert!(ref_dto == &snapshot, "DTO seed={seed} workers={workers}");
                assert!(
                    ref_sections == &sections,
                    "sections seed={seed} workers={workers}"
                );
                assert!(
                    ref_manifest == &manifest,
                    "manifest seed={seed} workers={workers}"
                );
                assert_eq!(*ref_id, id);
            } else {
                reference = Some((hashes, minimum, snapshot, sections, manifest, id));
            }
            println!(
                "seed={seed} workers={workers} chunk={chunk} min_live={minimum} tick={END} hash={golden} checkpoint={id}"
            );
        }
    }
}
