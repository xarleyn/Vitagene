//! Criterion micro-benchmarks for GeneVM instruction throughput.
//!
//! Run with:
//! `cargo bench -p vitagene-bench --bench genevm`

use std::hint::black_box;
use std::time::Duration;

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use vitagene_bench::config::{G0_GENOME_ASM, PASSIVE_GENOME_ASM};
use vitagene_genevm::{CellActions, GeneVm, SenseInputs, VmConfig};
use vitagene_genome::{Channel, assemble};

const BENCH_FUEL_U: i32 = 1_000_000;
const BENCH_FUEL_RAW: i32 = BENCH_FUEL_U * vitagene_genevm::U_RAW;
const FULL_LIGHT_RAW: i32 = 65_536;
const ENERGY_ABOVE_REPRODUCE_THRESHOLD: i32 = 2_000 * 65_536;

fn bench_genome(c: &mut Criterion, name: &str, source: &str) {
    let genome = assemble(source).expect("benchmark genome assembles");
    let config = VmConfig {
        trace_capacity: 0,
        ..VmConfig::default()
    };
    let mut inputs = SenseInputs::new();
    inputs.set_channel(Channel::Light, FULL_LIGHT_RAW);
    inputs.set_channel(Channel::Nutrients, 24 * 65_536);
    inputs.set_channel(Channel::Energy, ENERGY_ABOVE_REPRODUCE_THRESHOLD);

    // Snapshot instruction count on a fresh tick for Criterion throughput.
    let mut probe_vm = GeneVm::with_fuel(config.clone(), BENCH_FUEL_RAW);
    let mut probe_actions = CellActions::new();
    let report = probe_vm.run_tick(&genome, &inputs, &mut probe_actions);
    let instructions = u64::from(report.executed_instructions.max(1));

    let mut group = c.benchmark_group("genevm_tick");
    group.sample_size(100);
    group.measurement_time(Duration::from_secs(3));
    group.throughput(Throughput::Elements(instructions));
    group.bench_function(name, |b| {
        b.iter_batched(
            || {
                (
                    GeneVm::with_fuel(config.clone(), BENCH_FUEL_RAW),
                    CellActions::new(),
                )
            },
            |(mut vm, mut actions)| {
                let report = vm.run_tick(black_box(&genome), black_box(&inputs), &mut actions);
                black_box((report.executed_instructions, actions.len()))
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

fn bench_instruction_step(c: &mut Criterion) {
    let genome = assemble(G0_GENOME_ASM).expect("g0 genome assembles");
    let config = VmConfig {
        trace_capacity: 0,
        ..VmConfig::default()
    };
    let inputs = SenseInputs::new();
    let mut group = c.benchmark_group("genevm_step_instruction");
    group.sample_size(100);
    group.measurement_time(Duration::from_secs(3));
    group.bench_function("g0_step_until_tick_end", |b| {
        b.iter_batched(
            || {
                (
                    GeneVm::with_fuel(config.clone(), BENCH_FUEL_RAW),
                    CellActions::new(),
                )
            },
            |(mut vm, mut actions)| {
                let mut executed = 0u64;
                loop {
                    let outcome = vm.step_instruction(&genome, &inputs, &mut actions);
                    if outcome.executed {
                        executed += 1;
                    }
                    if outcome.tick_finished {
                        break;
                    }
                }
                black_box(executed)
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

fn genevm_benches(c: &mut Criterion) {
    bench_genome(c, "g0_phototroph_tick", G0_GENOME_ASM);
    bench_genome(c, "idle_halt_tick", PASSIVE_GENOME_ASM);
    bench_instruction_step(c);
}

criterion_group!(benches, genevm_benches);
criterion_main!(benches);
