//! Criterion micro-benchmarks for the scheduler tick (passive P1K/P10K).
//!
//! Run with:
//! `cargo bench -p vitagene-bench --bench scheduler`

use std::hint::black_box;
use std::time::Duration;

use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use vitagene_bench::config::{
    BenchmarkKind, DEFAULT_CHUNK_SIZE, DEFAULT_SEED, PASSIVE_GENOME_ASM, build_sim_config,
};
use vitagene_scheduler::Simulation;

const P1K_SEED: u64 = DEFAULT_SEED;
const P1K_TICKS_PER_ITER: u64 = 10;
const P10K_TICKS_PER_ITER: u64 = 2;

fn setup_sim(kind: BenchmarkKind, seed: u64) -> Simulation {
    let config = build_sim_config(kind, seed, 1, DEFAULT_CHUNK_SIZE)
        .unwrap_or_else(|error| panic!("{} config: {error}", kind.id()));
    Simulation::from_asm(config, PASSIVE_GENOME_ASM)
        .unwrap_or_else(|error| panic!("{} simulation: {error}", kind.id()))
}

fn bench_passive_tick(c: &mut Criterion) {
    let mut group = c.benchmark_group("scheduler_tick");
    let cases = [
        (
            BenchmarkKind::P1k,
            "P1K_passive",
            P1K_SEED,
            P1K_TICKS_PER_ITER,
            50,
        ),
        (
            BenchmarkKind::P10k,
            "P10K_passive",
            P1K_SEED,
            P10K_TICKS_PER_ITER,
            10,
        ),
    ];
    for (kind, name, seed, ticks_per_iter, sample_size) in cases {
        group.sample_size(sample_size);
        group.measurement_time(Duration::from_secs(5));
        group.throughput(Throughput::Elements(ticks_per_iter));
        group.bench_with_input(
            BenchmarkId::new(name, kind.id()),
            &(kind, seed, ticks_per_iter),
            |b, &(kind, seed, ticks_per_iter)| {
                b.iter_batched(
                    || setup_sim(kind, seed),
                    |mut sim| {
                        for _ in 0..ticks_per_iter {
                            sim.step().expect("step succeeds");
                        }
                        black_box(sim.tick());
                    },
                    BatchSize::PerIteration,
                );
            },
        );
    }
    group.finish();
}

fn bench_full_run_ticks(c: &mut Criterion) {
    let mut group = c.benchmark_group("scheduler_run_ticks");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(3));
    group.bench_function("P1K_passive_30_ticks", |b| {
        b.iter_batched(
            || setup_sim(BenchmarkKind::P1k, P1K_SEED),
            |mut sim| {
                sim.run_ticks(30).expect("run succeeds");
                black_box(sim.tick());
            },
            BatchSize::PerIteration,
        );
    });
    group.finish();
}

/// Run the exact same tick on both revisions. One raw unit below maintenance
/// makes every founder die in the first survival phase, before VM or physics.
fn setup_mass_death(kind: BenchmarkKind) -> Simulation {
    let mut config =
        build_sim_config(kind, DEFAULT_SEED, 1, DEFAULT_CHUNK_SIZE).expect("mass death profile");
    assert!(config.cell.maintenance_cost_raw > 0);
    config.cell.initial_energy_raw = config.cell.maintenance_cost_raw - 1;
    Simulation::from_asm(config, PASSIVE_GENOME_ASM).expect("mass death simulation")
}

fn bench_mass_death(c: &mut Criterion) {
    let mut group = c.benchmark_group("scheduler_mass_death");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(5));
    for kind in [BenchmarkKind::P1k, BenchmarkKind::P10k] {
        group.throughput(Throughput::Elements(u64::from(kind.cells())));
        let mut checked = false;
        group.bench_function(kind.id(), |b| {
            // Keep validation, hashes, setup and teardown outside the timed region.
            if !checked {
                let mut sample = setup_mass_death(kind);
                let before = sample.state_hash_hex();
                sample.step().expect("mass death tick");
                assert_eq!(sample.counters().deaths, u64::from(kind.cells()));
                assert!(sample.cells().is_empty() && sample.bodies().is_empty());
                assert!(sample.audit().balanced);
                eprintln!("{} {before} -> {}", kind.id(), sample.state_hash_hex());
                checked = true;
            }
            b.iter_batched_ref(
                || setup_mass_death(kind),
                |sim| {
                    sim.step().expect("mass death tick");
                    black_box(sim.counters().deaths);
                },
                BatchSize::PerIteration,
            );
        });
    }
    group.finish();
}

criterion_group!(
    scheduler_benches,
    bench_passive_tick,
    bench_full_run_ticks,
    bench_mass_death
);
criterion_main!(scheduler_benches);
