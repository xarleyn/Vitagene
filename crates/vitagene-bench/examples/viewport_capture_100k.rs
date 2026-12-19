//! Synthetic 100k bounded viewport capture benchmark (VIT-101).
//!
//! Builds a deterministic 100,000-cell passive world, captures bounded
//! v1-compatible Full frames with explicit limits, and reports capture CPU,
//! accounted heap/wire bytes, process memory and overflow behavior.
//!
//! Run (release recommended; numbers in docs/research/scalability-100k-1m-path.md):
//! `cargo run --release -p vitagene-bench --example viewport_capture_100k -- --samples 30`

use std::time::Instant;

use vitagene_bench::config::{
    BENCH_SPACING_RAW, PASSIVE_GENOME_ASM, PASSIVE_INITIAL_ENERGY_U, auto_world_cells,
};
use vitagene_bench::memory;
use vitagene_core::Fx;
use vitagene_genevm::U_RAW;
use vitagene_scheduler::viewport_capture::{
    BoundedFrameQueue, CaptureProgress, CooperativeViewportCapture, FrameQueuePushOutcome,
    SubscriptionId, ViewportCaptureError, ViewportCaptureLimits, ViewportCaptureOutcome,
    ViewportFrameHeader,
};
use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID, SimConfig, Simulation};
use vitagene_world::WorldConfig;

/// Explicit acceptance budget for the 100k capture pause proxy:
/// half of one 60 Hz base tick (16,667 µs / 2 = 8,333 µs) at p95.
const CAPTURE_100K_P95_BUDGET_US: u64 = 8_333;
/// Synthetic founder count.
const SYNTHETIC_CELLS: u32 = 100_000;
/// Explicit per-frame heap+wire byte cap used by the benchmark (8 MiB).
const BENCH_FRAME_BYTE_CAP: usize = 8 * 1024 * 1024;
/// Cooperative capture slice size in deterministic work units.
const COOPERATIVE_SLICE_UNITS: u64 = 8_192;

fn parse_samples() -> usize {
    let args: Vec<String> = std::env::args().collect();
    let mut samples = 15usize;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--samples" => {
                if let Some(value) = args.get(i + 1) {
                    samples = value.parse().unwrap_or_else(|_| {
                        panic!("--samples expects a positive integer, got `{value}`")
                    });
                    i += 1;
                }
            }
            other => panic!("unknown argument `{other}` (supported: --samples N)"),
        }
        i += 1;
    }
    samples.max(1)
}

fn percentile(sorted: &[u64], pct: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = ((pct * sorted.len()).div_ceil(100)).max(1);
    sorted[rank - 1]
}

fn capture_config() -> SimConfig {
    let side = auto_world_cells(SYNTHETIC_CELLS);
    let mut config = SimConfig {
        seed: 42,
        initial_cells: SYNTHETIC_CELLS,
        max_cells: 131_072,
        ..SimConfig::default()
    };
    config.world = WorldConfig::new(side, side, Fx::ONE).with_chunk_size(16);
    config.initial_spacing = Fx::from_raw(BENCH_SPACING_RAW);
    config.cell.initial_energy_raw = PASSIVE_INITIAL_ENERGY_U * U_RAW;
    config.light_uniform_raw = 0;
    config.nutrients_uniform_raw = 0;
    config.temperature_uniform_raw = 0;
    config
}

fn header(frame_id: u64, revision: u64) -> ViewportFrameHeader {
    ViewportFrameHeader::paused(frame_id, HOST_WORLD_ID, HOST_BRANCH_ID, revision)
}

fn main() {
    let samples = parse_samples();
    let env =
        vitagene_bench::env::probe_environment("VIT-101 synthetic 100k bounded viewport capture");
    println!("vitagene viewport_capture_100k (VIT-101)");
    println!("cpu: {}", env.cpu);
    println!("os: {}", env.os);
    println!("rustc: {}", env.rustc);
    println!("cargo_profile: {}", env.cargo_profile);

    let config = capture_config();
    let side = config.world.width_cells;
    let build_start = Instant::now();
    let sim = Simulation::from_asm(config, PASSIVE_GENOME_ASM).expect("100k synthetic sim builds");
    let build_us = build_start.elapsed().as_micros();
    let cells = sim.cells().len();
    let bonds = sim.bonds().len();
    println!("world_side_cells: {side}");
    println!("synthetic_cells: {cells}");
    println!("synthetic_bonds: {bonds}");
    println!("simulation_build_us: {build_us}");

    let limits = ViewportCaptureLimits {
        max_cells: 131_072,
        max_bonds: 262_144,
        max_frame_bytes: BENCH_FRAME_BYTE_CAP,
        max_work_units: 1_000_000,
    };
    limits.validate().expect("benchmark limits validate");
    let required_bytes = ViewportCaptureLimits::heap_bytes_for(cells, bonds)
        .max(ViewportCaptureLimits::wire_bytes_estimate(cells, bonds));
    println!("frame_byte_cap: {BENCH_FRAME_BYTE_CAP}");
    println!("frame_work_cap: {}", limits.max_work_units);
    println!("frame_required_accounted_bytes: {required_bytes}");

    let revision = sim.tick().get();
    // Warmup: resolve phenotype cache and page-in allocations once.
    let warm = sim
        .capture_viewport_frame(header(1, revision), limits)
        .expect("warmup capture");
    assert_eq!(warm.frame.cells.len(), cells);
    assert!(warm.metrics.accounted_bytes <= limits.max_frame_bytes);
    let mut last_metrics = warm.metrics;
    let mut last_frame_cells = warm.frame.cells.len();
    drop(warm);

    let mut times_us = Vec::with_capacity(samples);
    for sample in 0..samples {
        let frame_id = (sample as u64) + 2;
        let start = Instant::now();
        let captured = sim
            .capture_viewport_frame(header(frame_id, revision), limits)
            .expect("bounded capture succeeds under limits");
        let elapsed = start.elapsed().as_micros() as u64;
        assert_eq!(captured.frame.cells.len(), cells);
        assert_eq!(captured.frame.bonds.len(), bonds);
        assert!(captured.metrics.accounted_bytes <= limits.max_frame_bytes);
        last_metrics = captured.metrics;
        last_frame_cells = captured.frame.cells.len();
        times_us.push(elapsed);
    }
    let mut sorted = times_us.clone();
    sorted.sort_unstable();
    let sum: u64 = times_us.iter().sum();
    let p50 = percentile(&sorted, 50);
    let p95 = percentile(&sorted, 95);
    let max = sorted.last().copied().unwrap_or(0);
    let mean = sum / times_us.len() as u64;
    println!("capture_samples: {samples}");
    println!("capture_cpu_us_samples: {times_us:?}");
    println!("capture_cpu_us_p50: {p50}");
    println!("capture_cpu_us_p95: {p95}");
    println!("capture_cpu_us_max: {max}");
    println!("capture_cpu_us_mean: {mean}");
    println!("capture_p95_budget_us: {CAPTURE_100K_P95_BUDGET_US}");
    println!(
        "capture_within_budget: {}",
        p95 <= CAPTURE_100K_P95_BUDGET_US
    );
    println!("captured_cells: {last_frame_cells}");
    println!("capture_work_units: {}", last_metrics.work_units);
    println!("capture_accounted_bytes: {}", last_metrics.accounted_bytes);
    println!(
        "capture_wire_bytes_estimate: {}",
        last_metrics.wire_bytes_estimate
    );

    let memory_after = memory::sample();
    if let Some(sample) = memory_after {
        println!("process_steady_bytes: {}", sample.steady_bytes);
        println!("process_peak_bytes: {}", sample.peak_bytes);
        println!("memory_method: {}", sample.method);
    }

    // Cooperative capture: same frame across deterministic slices.
    let coop_header = header(100, revision);
    let one_shot = sim
        .capture_viewport_frame(coop_header, limits)
        .expect("one-shot reference capture");
    let slice_start = Instant::now();
    let mut cooperative = CooperativeViewportCapture::new(&sim, coop_header, limits)
        .expect("cooperative capture starts");
    let mut slices = 0u64;
    let coop_frame = loop {
        slices += 1;
        match cooperative
            .advance(&sim, COOPERATIVE_SLICE_UNITS)
            .expect("cooperative slice")
        {
            CaptureProgress::InProgress { .. } => continue,
            CaptureProgress::Complete(frame) => break *frame,
        }
    };
    let coop_us = slice_start.elapsed().as_micros() as u64;
    assert_eq!(coop_frame, one_shot);
    println!("cooperative_slice_units: {COOPERATIVE_SLICE_UNITS}");
    println!("cooperative_slices: {slices}");
    println!("cooperative_cpu_us: {coop_us}");
    println!("cooperative_matches_one_shot: true");

    // Bounded queue: pushing three 100k frames into capacity 2 coalesces the oldest.
    let mut queue = BoundedFrameQueue::new(2).expect("queue capacity 2");
    let mut queue_peak_bytes = 0usize;
    for frame_id in 200..203u64 {
        let captured = sim
            .capture_viewport_frame(header(frame_id, revision), limits)
            .expect("queue capture");
        let frame_bytes = captured.metrics.accounted_bytes;
        let outcome = queue.push(captured.frame);
        if let FrameQueuePushOutcome::Coalesced {
            dropped_frame_id, ..
        } = outcome
        {
            println!("queue_coalesced_dropped_frame_id: {dropped_frame_id}");
        }
        queue_peak_bytes = queue_peak_bytes.max(queue.len() * frame_bytes);
    }
    println!("queue_capacity: 2");
    println!("queue_depth: {}", queue.len());
    println!("queue_coalesced_drops: {}", queue.stats().coalesced_drops);
    println!("queue_peak_accounted_bytes: {queue_peak_bytes}");
    while let Some(frame) = queue.pop() {
        assert!(frame.validate().is_ok());
    }

    // Explicit 100k overflow behavior: typed errors/gap, no panic.
    let cell_limited = ViewportCaptureLimits {
        max_cells: 99_999,
        ..limits
    };
    let cell_error = sim
        .capture_viewport_frame(header(300, revision), cell_limited)
        .expect_err("100k cells exceed 99,999 cap");
    assert!(matches!(
        &cell_error,
        ViewportCaptureError::CellLimitExceeded { .. }
    ));
    let gap = sim
        .capture_viewport_or_gap(
            header(300, revision),
            cell_limited,
            SubscriptionId::new(1),
            299,
        )
        .expect("gap outcome");
    match gap {
        ViewportCaptureOutcome::Gap(gap) => {
            assert_eq!(gap.error.code(), "cell_limit");
            assert!(gap.next_available_frame_id > gap.last_frame_id);
            println!("overflow_gap_event_valid: true");
        }
        ViewportCaptureOutcome::Frame(_) => panic!("expected FrameGap"),
    }
    let byte_limited = ViewportCaptureLimits {
        max_frame_bytes: 4 * 1024 * 1024,
        ..limits
    };
    assert!(matches!(
        sim.capture_viewport_frame(header(301, revision), byte_limited),
        Err(ViewportCaptureError::ByteLimitExceeded { .. })
    ));
    let work_limited = ViewportCaptureLimits {
        max_work_units: 50_000,
        ..limits
    };
    assert!(matches!(
        sim.capture_viewport_frame(header(302, revision), work_limited),
        Err(ViewportCaptureError::WorkBudgetExceeded { .. })
    ));
    println!("overflow_cell_limit: {}", cell_error.code());
    println!("overflow_byte_limit: byte_limit");
    println!("overflow_work_limit: work_budget");
    println!("overflow_panic: false");

    if p95 > CAPTURE_100K_P95_BUDGET_US {
        eprintln!("capture p95 {p95} us exceeds explicit budget {CAPTURE_100K_P95_BUDGET_US} us");
        std::process::exit(1);
    }
}
