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
use vitagene_core::{Fx, Vec2};
use vitagene_genome::assemble;
use vitagene_scheduler::{Ruleset, SimConfig, Simulation};
use vitagene_world::WorldConfig;

#[path = "scheduler/division.rs"]
mod division;
#[path = "scheduler/kin.rs"]
mod kin;
#[path = "scheduler/population.rs"]
mod population;
#[path = "../examples/baseline_10k/workloads.rs"]
mod workloads;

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

/// Isolated striker/target pairs. Hit one at tick 2, rupture at tick 4.
fn setup_contact_death(kind: BenchmarkKind) -> Simulation {
    let mut sim = contact_pairs(kind, "GENE Break\n    PUNCTURE R0\nEND\n");
    sim.run_ticks(3).expect("first contact");
    sim
}

fn contact_pairs(kind: BenchmarkKind, source: &str) -> Simulation {
    let (columns, width, height) = match kind {
        BenchmarkKind::P1k => (25, 256, 256),
        BenchmarkKind::P10k => (100, 1024, 512),
        _ => unreachable!("only P1K/P10K are contact profiles"),
    };
    let config = SimConfig {
        ruleset: Ruleset::Ecology,
        seed: DEFAULT_SEED,
        initial_cells: kind.cells(),
        max_cells: kind.cells(),
        world: WorldConfig::new(width, height, Fx::ONE).with_chunk_size(DEFAULT_CHUNK_SIZE),
        light_uniform_raw: 0,
        nutrients_uniform_raw: 0,
        ..SimConfig::default()
    };
    let founders = [
        assemble(source).unwrap(),
        assemble("GENE Rest WHEN ENERGY > 5000\n    HALT\nEND\n").unwrap(),
    ];
    let mut positions = Vec::with_capacity(kind.cells() as usize);
    for pair in 0..kind.cells() as i32 / 2 {
        let x = 2 + 10 * (pair % columns);
        let y = 2 + 10 * (pair / columns);
        positions.extend([Vec2::from_ints(x, y), Vec2::from_ints(x + 2, y)]);
    }
    let mut sim = Simulation::new_with_founders_at(config, &founders, Some(&positions))
        .expect("contact death simulation");
    sim.set_workers(1).unwrap();
    sim
}

fn bench_contact_death(c: &mut Criterion) {
    let mut group = c.benchmark_group("scheduler_contact_death");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(5));
    for kind in [BenchmarkKind::P1k, BenchmarkKind::P10k] {
        let pairs = kind.cells() as usize / 2;
        group.throughput(Throughput::Elements(pairs as u64));
        let mut checked = false;
        group.bench_function(kind.id(), |b| {
            if !checked {
                let mut sample = setup_contact_death(kind);
                assert_eq!(sample.counters().deaths, 0);
                let before = sample.state_hash_hex();
                sample.step().expect("second contact");
                assert_eq!(sample.tick().get(), 4);
                assert_eq!(sample.tick_capture().contacts.len(), pairs);
                assert_eq!(sample.counters().deaths, pairs as u64);
                assert_eq!(sample.cells().len(), pairs);
                assert_eq!(sample.bodies().len(), pairs);
                assert!(sample.audit().balanced);
                eprintln!("{} {before} -> {}", kind.id(), sample.state_hash_hex());
                checked = true;
            }
            b.iter_batched_ref(
                || setup_contact_death(kind),
                |sim| {
                    sim.step().expect("contact death tick");
                    black_box(sim.counters().deaths);
                },
                BatchSize::PerIteration,
            );
        });
    }
    group.finish();
}

fn bench_isolated_10k(c: &mut Criterion) {
    let mut group = c.benchmark_group("scheduler_isolated_10k");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(5));
    group.throughput(Throughput::Elements(u64::from(BenchmarkKind::P10k.cells())));
    let mut checked = false;
    group.bench_function("resolve_moves", |b| {
        if !checked {
            let (mut sim, moves) = workloads::movement_batch();
            sim.resolve_action_envelopes(&moves).expect("sample moves");
            workloads::check_movement(&sim);
            checked = true;
        }
        b.iter_batched_ref(
            workloads::movement_batch,
            |(sim, moves)| {
                sim.resolve_action_envelopes(moves).expect("resolve moves");
                black_box(sim.counters().moves);
            },
            BatchSize::PerIteration,
        );
    });
    let side = u64::from(vitagene_bench::config::E10K_WORLD_CELLS);
    group.throughput(Throughput::Elements(side * side));
    let world = std::cell::OnceCell::new();
    group.bench_function("chemistry_step", |b| {
        let sim = world.get_or_init(|| {
            let sim = workloads::evolving();
            let report = sim
                .chemistry()
                .clone()
                .step(&mut sim.world().clone())
                .expect("sample fields");
            assert!(report.is_conserved());
            sim
        });
        b.iter_batched_ref(
            || (sim.chemistry().clone(), sim.world().clone()),
            |(chemistry, fields)| black_box(chemistry.step(fields).expect("field update")),
            BatchSize::PerIteration,
        );
    });
    group.finish();
}

criterion_group!(
    scheduler_benches,
    bench_passive_tick,
    bench_full_run_ticks,
    bench_mass_death,
    bench_contact_death,
    bench_isolated_10k,
    division::bench_mass_division,
    kin::bench_kin,
    population::bench_population
);
criterion_main!(scheduler_benches);
