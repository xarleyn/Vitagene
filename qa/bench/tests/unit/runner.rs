use super::*;
use crate::config::DEFAULT_SEED;

#[test]
fn evolving_window_note_uses_measured_ticks_only() {
    for ticks in [60, 299] {
        let note = evolving_window_note(ticks);
        assert!(note.contains(&format!(
            "{ticks} measured ticks, short of the 300-tick window"
        )));
    }
    for ticks in [300, 301] {
        let note = evolving_window_note(ticks);
        assert!(note.contains(&format!(
            "{ticks} measured ticks meet the 300-tick window length only"
        )));
        assert!(!note.contains("short of"));
    }
}

#[test]
fn runner_selects_expected_world_and_deterministic_hashes() {
    let mut options = RunOptions::for_kind(BenchmarkKind::P1k);
    options.ticks = 6;
    options.warmup_ticks = 2;
    options.seed = DEFAULT_SEED;
    let a = run_single(&options).unwrap();
    let b = run_single(&options).unwrap();
    assert_eq!(a.benchmark_id, "P1K");
    assert_eq!(a.config.world.width_cells, 80);
    assert_eq!(a.config.scale, 1_000);
    assert_eq!(a.config.profile, "passive");
    assert_eq!(a.checks.state_hash, b.checks.state_hash);
    assert_eq!(a.checks.vm_instructions, b.checks.vm_instructions);
    assert!(a.checks.audit_balanced);
    assert_eq!(a.status, "ok");
    assert_eq!(
        a.deterministic_json().unwrap(),
        b.deterministic_json().unwrap()
    );
    assert_eq!(a.checks.live_cells_start, 1_000);
    assert_eq!(a.checks.live_cells_end, 1_000);
    assert_eq!(a.checks.births, 0);
    assert_eq!(a.checks.deaths, 0);
    assert_eq!(a.checks.mutations, 0);
    assert_eq!(a.metrics.tick_latency_ms.count, 6);
    assert_eq!(a.metrics.hash.calls, HASH_CALLS);
}

#[test]
fn aggregate_statistics_is_deterministic_and_orders_raw_runs() {
    let mut options = RunOptions::for_kind(BenchmarkKind::P1k);
    options.ticks = 3;
    options.warmup_ticks = 1;
    let mut r1 = run_single(&RunOptions {
        repeat_index: 1,
        ..options.clone()
    })
    .unwrap();
    let mut r2 = run_single(&RunOptions {
        repeat_index: 2,
        ..options.clone()
    })
    .unwrap();
    r1.metrics.throughput.ticks_per_sec = 100.0;
    r2.metrics.throughput.ticks_per_sec = 200.0;
    let paths = [Some("r1.json".to_owned()), Some("r2.json".to_owned())];
    let stats = aggregate_statistics(&[&r1, &r2], &paths).unwrap();
    assert_eq!(stats.repeat_count, 2);
    assert_eq!(stats.aggregate_ticks_per_sec_median, Some(150.0));
    assert_eq!(stats.raw_runs.len(), 2);
    assert_eq!(stats.raw_runs[0].run_index, 1);
    assert_eq!(stats.raw_runs[1].run_index, 2);
    let stats_again = aggregate_statistics(&[&r1, &r2], &paths).unwrap();
    assert_eq!(stats, stats_again);
}

#[test]
fn hex_encode_is_lowercase_and_fixed_width() {
    assert_eq!(hex_encode(&[0, 1, 0xab, 0xff]), "0001abff");
}

#[test]
fn runner_worker_counts_preserve_state_hash() {
    let mut options = RunOptions::for_kind(BenchmarkKind::P1k);
    options.ticks = 2;
    options.warmup_ticks = 0;
    let mut hashes = Vec::new();
    for workers in [1u32, 2, 4, 8] {
        options.workers = workers;
        let report = run_single(&options).unwrap();
        assert_eq!(report.config.workers, workers);
        assert_eq!(report.config.parallel_backend, workers > 1);
        assert_eq!(report.status, "ok");
        assert!(
            report
                .checks
                .determinism
                .workers_hashes
                .contains_key(&workers.to_string())
        );
        hashes.push(report.checks.state_hash);
    }
    assert!(hashes.windows(2).all(|pair| pair[0] == pair[1]));
}
