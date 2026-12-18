//! Criterion micro-benchmarks for `Simulation::state_hash()` on 1k/10k cells.
//!
//! Run with:
//! `cargo bench -p vitagene-bench --bench state_hash`

use std::hint::black_box;
use std::time::Duration;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use vitagene_bench::config::{
    BenchmarkKind, DEFAULT_CHUNK_SIZE, DEFAULT_SEED, PASSIVE_GENOME_ASM, build_sim_config,
};
use vitagene_scheduler::Simulation;

const WARMUP_TICKS: u64 = 10;

fn setup_sim(kind: BenchmarkKind) -> Simulation {
    let config = build_sim_config(kind, DEFAULT_SEED, 1, DEFAULT_CHUNK_SIZE)
        .unwrap_or_else(|error| panic!("{} config: {error}", kind.id()));
    let mut sim = Simulation::from_asm(config, PASSIVE_GENOME_ASM)
        .unwrap_or_else(|error| panic!("{} simulation: {error}", kind.id()));
    sim.run_ticks(WARMUP_TICKS).expect("warmup succeeds");
    sim
}

fn bench_state_hash(c: &mut Criterion) {
    let mut group = c.benchmark_group("state_hash");
    group.sample_size(30);
    group.measurement_time(Duration::from_secs(3));
    for (kind, name) in [
        (BenchmarkKind::P1k, "P1K_passive_1000_cells"),
        (BenchmarkKind::P10k, "P10K_passive_10000_cells"),
    ] {
        let sim = setup_sim(kind);
        group.bench_with_input(BenchmarkId::from_parameter(name), &sim, |b, sim| {
            b.iter(|| black_box(sim.state_hash()));
        });
    }
    group.finish();
}

criterion_group!(benches, bench_state_hash);
criterion_main!(benches);
