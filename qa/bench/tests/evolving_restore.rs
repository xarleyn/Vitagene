//! Recover the long E10K run, including repeated mutation events and deaths.
//! cargo test --release -p vitagene-bench --test evolving_restore -- --ignored --nocapture

use tempfile::TempDir;
use vitagene_bench::config::{
    BenchmarkKind, DEFAULT_CHUNK_SIZE, DEFAULT_EVOLVING_WARMUP_TICKS, build_sim_config,
};
use vitagene_bench::runner::DEFAULT_EXECUTION_CHUNK_SIZE;
use vitagene_persistence::{CommitRequest, WorldRepository};
use vitagene_scheduler::{ExecutionRuntime, HOST_BRANCH_ID, HOST_WORLD_ID, Simulation};

const WINDOW_TICKS: u64 = 300;
const CONTINUE_TICKS: u64 = 12;

#[test]
#[ignore = "long E10K, three full worlds with real v2 checkpoints"]
fn evolving_checkpoints_survive_convergence_and_continue_exactly() {
    for seed in [42, 43, 44] {
        let kind = BenchmarkKind::E10k;
        let config = build_sim_config(kind, seed, WINDOW_TICKS, DEFAULT_CHUNK_SIZE).unwrap();
        let mut sim = Simulation::from_asm(config, kind.genome_asm()).unwrap();
        sim.set_execution_runtime(ExecutionRuntime::new(1, DEFAULT_EXECUTION_CHUNK_SIZE).unwrap())
            .unwrap();
        for _ in 0..DEFAULT_EVOLVING_WARMUP_TICKS + WINDOW_TICKS {
            sim.step().unwrap();
        }
        assert!(sim.audit().balanced);
        assert!(sim.counters().deaths > 0);
        assert!(sim.lineage().len() > sim.lineage().genome_count());
        let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
        let dir = TempDir::new().unwrap();
        let id = WorldRepository::open(dir.path())
            .unwrap()
            .commit_snapshot_v2(
                &snapshot,
                CommitRequest::manual(HOST_BRANCH_ID, None, "E10K"),
            )
            .unwrap();
        let repo = WorldRepository::open(dir.path()).unwrap();
        let saved = repo.load_checkpoint_v2(id).unwrap();
        assert!(saved == snapshot, "disk round trip, seed={seed}");
        let mut restored = Simulation::from_snapshot_v2(&saved).unwrap();
        assert!(
            restored.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap() == snapshot,
            "restored capture, seed={seed}"
        );
        assert_eq!(sim.lineage(), restored.lineage());
        assert_eq!(sim.state_hash(), restored.state_hash());
        let usage = repo.storage_usage().unwrap();
        println!(
            "seed={seed} tick={} live={} deaths={} events={} genomes={} raw_with_manifest={} cas={} hash={}",
            sim.tick(),
            sim.cells().len(),
            sim.counters().deaths,
            sim.lineage().len(),
            sim.lineage().genome_count(),
            usage.unique_raw_bytes,
            usage.physical_object_bytes,
            sim.state_hash_hex()
        );
        for _ in 0..CONTINUE_TICKS {
            sim.step().unwrap();
            restored.step().unwrap();
            assert!(sim.audit().balanced && restored.audit().balanced);
            assert_eq!(
                sim.state_hash(),
                restored.state_hash(),
                "seed={seed} tick={}",
                sim.tick()
            );
            assert_eq!(sim.counters(), restored.counters());
        }
        assert!(
            sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap()
                == restored.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap(),
            "continued capture, seed={seed}"
        );
        println!(
            "seed={seed} tick={} continued_hash={}",
            sim.tick(),
            sim.state_hash_hex()
        );
    }
}
