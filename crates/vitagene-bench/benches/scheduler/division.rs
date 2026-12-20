//! VIT-207. Time just the first synchronous division tick, not preparation,
//! v2 restoration, validation or destruction of the two populations.

use std::cell::OnceCell;
use std::hint::black_box;
use std::time::Duration;

use criterion::{BatchSize, Criterion, SamplingMode, Throughput};
use vitagene_bench::config::{BenchmarkKind, DEFAULT_CHUNK_SIZE, DEFAULT_SEED, build_sim_config};
use vitagene_protocol::WorldSnapshotV2;
use vitagene_scheduler::{HOST_WORLD_ID, Simulation};

const PROFILE: BenchmarkKind = BenchmarkKind::E10k;

fn prepare(cap: u32, expected_births: u64) -> WorldSnapshotV2 {
    let attempts = u64::from(PROFILE.cells());
    let mut config = build_sim_config(PROFILE, DEFAULT_SEED, 1, DEFAULT_CHUNK_SIZE).unwrap();
    config.max_cells = cap;
    let start = || Simulation::from_asm(config.clone(), PROFILE.genome_asm()).unwrap();

    // Discover the wave from actual G0 execution rather than fixing a tick or
    // constructing ReadyToDivide cells with a synthetic lifecycle.
    let mut reference = start();
    for _ in 0..PROFILE.default_warmup_ticks() + PROFILE.default_ticks() {
        reference.step().unwrap();
        if reference.counters().division_attempts != 0 {
            break;
        }
    }
    let tick = reference.tick().get();
    let checks = reference.counters();
    assert_eq!(checks.division_attempts, attempts);
    assert_eq!(checks.births, expected_births);
    assert_eq!(checks.division_rejections, attempts - expected_births);
    assert_eq!(checks.deaths, 0);
    assert_eq!(checks.vm_faults, 0);
    assert_eq!(reference.cells().len() as u64, attempts + expected_births);
    assert_eq!(reference.bodies().len(), reference.cells().len());
    assert_eq!(
        reference.tick_capture().divisions.len() as u64,
        expected_births
    );
    assert!(reference.reservation_ledger().is_empty());
    assert!(reference.audit().balanced);

    let mut previous = start();
    previous.run_ticks(tick - 1).unwrap();
    assert_eq!(previous.counters().division_attempts, 0);
    assert_eq!(previous.cells().len() as u64, attempts);
    assert!(previous.reservation_ledger().is_empty());
    assert!(previous.audit().balanced);
    let before = previous.reservation_ledger();
    let after = reference.reservation_ledger();
    assert_eq!(after.next_id() - before.next_id(), attempts);
    assert_eq!(
        after.settled_count() - before.settled_count(),
        expected_births
    );
    assert_eq!(
        after.released_count() - before.released_count(),
        attempts - expected_births
    );
    let snapshot = previous.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let mut control = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(control.state_hash(), previous.state_hash());
    control.step().unwrap();
    assert!(control.audit().balanced);
    assert_eq!(control.counters(), reference.counters());
    assert_eq!(control.state_hash(), reference.state_hash());
    assert!(
        control.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap()
            == reference.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap(),
        "restored division differs from uninterrupted G0"
    );
    eprintln!(
        "E10K cap={cap} tick={tick} attempts={attempts} births={} rejected={} before={} after={}",
        checks.births,
        checks.division_rejections,
        previous.state_hash_hex(),
        reference.state_hash_hex()
    );
    snapshot
}

pub(super) fn bench_mass_division(c: &mut Criterion) {
    let mut group = c.benchmark_group("scheduler_mass_division");
    group.sample_size(10);
    group.sampling_mode(SamplingMode::Flat);
    group.measurement_time(Duration::from_secs(5));
    let attempts = u64::from(PROFILE.cells());
    group.throughput(Throughput::Elements(attempts));
    for (label, cap, births) in [
        ("E10K_success", PROFILE.max_cells(), attempts),
        ("E10K_at_cap", PROFILE.cells(), 0),
    ] {
        let snapshot = OnceCell::new();
        group.bench_function(label, |b| {
            let snapshot = snapshot.get_or_init(|| prepare(cap, births));
            b.iter_batched_ref(
                || Simulation::from_snapshot_v2(snapshot).expect("restore pre-division tick"),
                |sim| {
                    sim.step().expect("division tick");
                    black_box(sim.counters().division_attempts);
                },
                BatchSize::PerIteration,
            );
        });
    }
    group.finish();
}
