//! Observe the same input at different points in the E10K cadence. Use a
//! separate world for transfers, which are not common in this G0 profile.

use std::cell::OnceCell;
use std::hint::black_box;
use std::time::Duration;

use criterion::{BatchSize, Criterion, SamplingMode, Throughput};
use vitagene_bench::config::{BenchmarkKind, DEFAULT_CHUNK_SIZE, DEFAULT_SEED, build_sim_config};
use vitagene_protocol::WorldSnapshotV2;
use vitagene_scheduler::{HOST_WORLD_ID, Simulation};

const TRANSFER: &str =
    "GENE Host\n    LOAD R0, #0\n    EXCHANGE R0\n    INTEGRATE 1\n    SILENCE Host\nEND\n";

fn checked_step(mut sim: Simulation, label: &str) -> WorldSnapshotV2 {
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let mut control = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(sim.state_hash(), control.state_hash());
    sim.step().unwrap();
    control.step().unwrap();
    assert!(sim.audit().balanced && control.audit().balanced);
    assert_eq!(sim.state_hash(), control.state_hash());
    assert_eq!(sim.counters(), control.counters());
    assert!(
        sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap()
            == control.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap()
    );
    if label.starts_with("transfer_") {
        let pairs = sim.cells().len() as u64 / 2;
        assert_eq!(sim.counters().hgt_exchanges, pairs);
        assert_eq!(sim.counters().hgt_integrations, pairs);
        assert_eq!(sim.counters().hgt_rejections, 0);
        assert_eq!(sim.counters().deaths, 0);
    } else {
        assert!(sim.cells().len() >= BenchmarkKind::E10k.cells() as usize);
        assert!(sim.counters().mutation_events > 0);
    }
    eprintln!(
        "{label} tick={} cells={} transfers={} hash={}",
        sim.tick(),
        sim.cells().len(),
        sim.counters().hgt_integrations,
        sim.state_hash_hex()
    );
    snapshot
}

pub(super) fn bench_population(c: &mut Criterion) {
    let mut group = c.benchmark_group("scheduler_population");
    group.sample_size(10);
    group.sampling_mode(SamplingMode::Flat);
    group.measurement_time(Duration::from_secs(4));
    for (label, kind) in [
        ("transfer_500", BenchmarkKind::P1k),
        ("transfer_5000", BenchmarkKind::P10k),
    ] {
        let snapshot = OnceCell::new();
        group.throughput(Throughput::Elements(u64::from(kind.cells() / 2)));
        group.bench_function(label, |b| {
            let before = snapshot.get_or_init(|| {
                let mut sim = super::contact_pairs(kind, TRANSFER);
                sim.step().unwrap();
                checked_step(sim, label)
            });
            b.iter_batched_ref(
                || Simulation::from_snapshot_v2(before).unwrap(),
                |sim| {
                    sim.step().unwrap();
                    black_box(sim.counters().hgt_integrations);
                },
                BatchSize::PerIteration,
            );
        });
    }
    // 121: base / physics. 122: VM and division. 126: also fields and metabolism.
    // 300 captures all phases during the stalled division wave.
    let kind = BenchmarkKind::E10k;
    let mut population = OnceCell::new();
    for tick in [121, 122, 126, 300] {
        let label = format!("evolving_{tick}");
        let snapshot = OnceCell::new();
        group.throughput(Throughput::Elements(1));
        group.bench_function(&label, |b| {
            let before = snapshot.get_or_init(|| {
                population.get_or_init(|| {
                    let cfg =
                        build_sim_config(kind, DEFAULT_SEED, 300, DEFAULT_CHUNK_SIZE).unwrap();
                    Simulation::from_asm(cfg, kind.genome_asm()).unwrap()
                });
                let sim = population.get_mut().unwrap();
                sim.run_ticks(tick - 1 - sim.tick().get()).unwrap();
                let copy = Simulation::from_snapshot_v2(
                    &sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap(),
                )
                .unwrap();
                assert_eq!(copy.state_hash(), sim.state_hash());
                checked_step(copy, &label)
            });
            b.iter_batched_ref(
                || Simulation::from_snapshot_v2(before).unwrap(),
                |sim| {
                    sim.step().unwrap();
                    black_box(sim.counters().vm_instructions);
                },
                BatchSize::PerIteration,
            );
        });
    }
    group.finish();
}
