//! Time tick 4 with kin sensing alone or two NonKinOnly bites per hunter.
//! The pre-VM and post-VM identities deliberately disagree on the best target.

use std::hint::black_box;
use std::time::Duration;

use criterion::{BatchSize, BenchmarkId, Criterion, SamplingMode, Throughput};
use vitagene_bench::config::{DEFAULT_CHUNK_SIZE, DEFAULT_SEED};
use vitagene_core::{CellId, Fx, Vec2};
use vitagene_genome::assemble;
use vitagene_scheduler::{Ruleset, SimConfig, Simulation};
use vitagene_world::WorldConfig;

const FAMILY: &str = "NONCODING 4B494E31010001A102A103A104A105A106A107A108A1";
const STRANGER: &str = "NONCODING 4B494E310100015A025A035A045A055A065A075A085A";
const PROBE: &str = r#"
GENE Probe PRIORITY 30
    SCAN KIN_COUNT -> R0
    SCAN KIN_NEAREST_DIST -> R1
    SCAN NONKIN_NEAREST_DIST -> R2
    SCAN NONKIN_NEAREST_DIR -> R3
END
GENE Mask PRIORITY 20
    LOAD R4, 0.000030517578125
    LOAD R5, #1
END
GENE Bite PRIORITY 10 WHEN AGE >= 4
"#;
const BITES: &str = "    DIGEST R4, R5\n    DIGEST R4, R5";
const REST: &str = "    HALT";
// Without a cassette this neighbor uses active marker Jaccard. After tick 2
// {Probe, Mask} matches 2/3 of the hunter. On tick 4 only {Mask} remains.
const SWITCH: &str = r#"
GENE Birth PRIORITY 40
    SILENCE Birth
END
GENE Mask PRIORITY 30 WHEN AGE >= 4
    SILENCE Probe
END
GENE Probe PRIORITY 20
    SCAN KIN_COUNT -> R0
END
"#;

fn fixture(cells: u32, bites: bool) -> Simulation {
    let columns = (cells / 4).isqrt().next_power_of_two();
    let side = columns * 4;
    let mut config = SimConfig {
        ruleset: Ruleset::Ecology,
        seed: DEFAULT_SEED,
        initial_cells: cells,
        max_cells: cells,
        world: WorldConfig::new(side, side, Fx::from_int(4)).with_chunk_size(DEFAULT_CHUNK_SIZE),
        light_uniform_raw: 0,
        nutrients_uniform_raw: 0,
        ..SimConfig::default()
    };
    config.physics.contact_stiffness = Fx::ZERO;
    config.physics.contact_damping = Fx::ZERO;
    let action = if bites { BITES } else { REST };
    let founders = [
        assemble(&format!("{FAMILY}{PROBE}{action}\nEND\n")).unwrap(),
        assemble(&format!("{FAMILY}\nGENE Relative\n    HALT\nEND\n")).unwrap(),
        assemble(SWITCH).unwrap(),
        assemble(&format!("{STRANGER}{PROBE}{REST}\nEND\n")).unwrap(),
    ];
    let mut positions = Vec::with_capacity(cells as usize);
    // All three neighbors are two units away. CellId breaks the tie:
    // same cassette first, switching surface second, different cassette last.
    for group in 0..cells / 4 {
        let x = 8 + 16 * (group % columns) as i32;
        let y = 8 + 16 * (group / columns) as i32;
        positions.extend([
            Vec2::from_ints(x, y),
            Vec2::from_ints(x, y + 2),
            Vec2::from_ints(x + 2, y),
            Vec2::from_ints(x - 2, y),
        ]);
    }
    let mut sim = Simulation::new_with_founders_at(config, &founders, Some(&positions)).unwrap();
    sim.set_workers(1).unwrap();
    sim.run_ticks(3).unwrap();
    sim
}

fn validate(cells: u32, bites: bool) {
    let mut sim = fixture(cells, bites);
    let mut parallel = fixture(cells, bites);
    parallel.set_workers(4).unwrap();
    assert_eq!(
        sim.relatedness_q16(CellId(1), CellId(3)),
        Some(2 * Fx::ONE_RAW / 3)
    );
    sim.step().unwrap();
    parallel.step().unwrap();
    assert_eq!(sim.state_hash(), parallel.state_hash());
    assert_eq!(sim.counters(), parallel.counters());
    assert_eq!(
        sim.tick_capture().contacts,
        parallel.tick_capture().contacts
    );
    assert!(sim.audit().balanced && parallel.audit().balanced);
    assert_eq!(sim.counters().vm_faults, 0);
    assert_eq!(sim.counters().deaths, 0);
    assert_eq!(
        sim.relatedness_q16(CellId(1), CellId(3)),
        Some(Fx::ONE_RAW / 3)
    );
    let contacts = &sim.tick_capture().contacts;
    let groups = cells as usize / 4;
    assert_eq!(contacts.len(), if bites { groups * 2 } else { 0 });
    for group in 0..groups {
        let hunter = CellId(1 + 4 * group as u64);
        let state = sim.vm_state(hunter).unwrap();
        assert_eq!(state.register(0), 2 * Fx::ONE_RAW);
        assert_eq!(state.register(3), Fx::ONE_RAW / 2); // west before SILENCE
        if bites {
            for hit in &contacts[2 * group..2 * group + 2] {
                assert_eq!(hit.source, hunter);
                assert_eq!(hit.target, CellId(hunter.raw() + 2)); // east after SILENCE
                assert!(hit.digest && hit.energy_received_raw > 0);
            }
        }
    }
    eprintln!(
        "cells={cells} bites={bites} tick=4 hash={}",
        sim.state_hash_hex()
    );
}

pub(super) fn bench_kin(c: &mut Criterion) {
    let mut group = c.benchmark_group("scheduler_kin");
    group.sample_size(10);
    group.sampling_mode(SamplingMode::Flat);
    group.measurement_time(Duration::from_secs(3));
    for cells in [1_000, 4_000] {
        group.throughput(Throughput::Elements(u64::from(cells)));
        for (label, bites) in [("scan", false), ("scan_nonkin", true)] {
            let mut checked = false;
            group.bench_function(BenchmarkId::new(label, cells), |b| {
                if !checked {
                    validate(cells, bites);
                    checked = true;
                }
                b.iter_batched_ref(
                    || fixture(cells, bites),
                    |sim| {
                        sim.step().unwrap();
                        black_box(sim.counters().digests);
                    },
                    BatchSize::PerIteration,
                );
            });
        }
    }
    group.finish();
}
