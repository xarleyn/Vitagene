//! VIT-101 bounded viewport capture tests (in-crate, deterministic, small).

use super::*;
use vitagene_protocol::sim::{SimFrameV1, SubscriptionId};
use vitagene_protocol::{BranchId, WorldId};

use crate::viewport_capture::{
    BoundedFrameQueue, CaptureProgress, CooperativeViewportCapture, FrameQueuePushOutcome,
    ViewportCaptureError, ViewportCaptureLimits, ViewportCaptureOutcome, ViewportFrameHeader,
};

const G0_ASM: &str = include_str!("../../../../../assets/genomes/reference/g0_phototroph.asm");

fn small_sim() -> Simulation {
    let config = SimConfig {
        initial_cells: 8,
        max_cells: 32,
        seed: 42,
        ..SimConfig::default()
    };
    let mut sim = Simulation::from_asm(config, G0_ASM).expect("small sim builds");
    sim.run_ticks(60).expect("60 ticks run");
    sim
}

fn header(
    frame_id: u64,
    revision: u64,
    state: vitagene_protocol::sim::SimState,
) -> ViewportFrameHeader {
    ViewportFrameHeader {
        frame_id,
        world_id: WorldId::from_u128(0x101),
        branch_id: BranchId::from_u128(0x202),
        world_epoch: 0,
        revision,
        state,
        speed_numerator: 1,
        speed_denominator: 1,
    }
}

#[test]
fn recent_defense_requires_payment_and_expires_in_both_frame_paths() {
    use vitagene_protocol::sim::{FrameCellV1 as Cell, SimState};
    let mut sim = Simulation::from_asm(
        SimConfig {
            initial_cells: 1,
            ..SimConfig::default()
        },
        "GENE Prime PRIORITY 40 WHEN AGE < 7
            LOAD R0, #1
            EMIT TOXINS, R0
            REINFORCE R1
            CONVERT R0, 0, 1
            SYNTHESIZE 5, R0
         END
         GENE Escape PRIORITY 30 WHEN AGE >= 7
            EMIT TOXINS, R0
            REINFORCE R0
            SILENCE Escape
         END",
    )
    .unwrap();
    let mask = Cell::REINFORCED | Cell::TOXIN_RELEASE;
    let read = |s: &Simulation| {
        let h = header(1, s.tick().get(), SimState::Paused);
        let full = s
            .snapshot_frame(1, h.world_id, h.branch_id, h.revision)
            .unwrap();
        let view = s
            .capture_viewport_frame(h, ViewportCaptureLimits::default())
            .unwrap();
        assert_eq!(view.frame, full);
        assert_eq!(SimFrameV1::decode(&full.encode().unwrap()).unwrap(), full);
        full.cells[0].visual_flags & mask
    };
    sim.run_ticks(6).unwrap();
    assert_eq!(read(&sim), 0);
    assert_eq!(sim.counters().toxin_excretions, 0);
    assert_eq!(sim.counters().reinforces, 0);
    sim.run_ticks(2).unwrap();
    assert_eq!(sim.counters().toxin_excretions, 1);
    assert_eq!(sim.counters().reinforces, 1);
    assert_eq!(read(&sim), mask);
    let snapshot = sim.to_snapshot_v2(crate::HOST_WORLD_ID).unwrap();
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(read(&restored), 0);
    assert_eq!(sim.state_hash(), restored.state_hash());
    let window = u64::from(sim.config().cadence.base_hz).div_ceil(2);
    sim.run_ticks(window - 1).unwrap();
    assert_eq!(read(&sim), mask);
    sim.step().unwrap();
    assert_eq!(read(&sim), 0);
    restored.run_ticks(window).unwrap();
    assert!(sim.audit().balanced && restored.audit().balanced);
    assert_eq!(sim.state_hash(), restored.state_hash());
}

#[test]
fn toxin_uptake_and_detox_are_independent_in_both_frame_paths() {
    use vitagene_core::Fx;
    use vitagene_protocol::sim::{FrameCellV1 as Cell, SimState};
    use vitagene_world::FieldChannel;
    const Q: i32 = Fx::ONE_RAW;
    const COLLECT_THEN_CONVERT: &str = "GENE Collect PRIORITY 40 WHEN AGE < 7
        LOAD R0, #1
        ABSORB 5, R0
    END
    GENE ConvertStock PRIORITY 30 WHEN AGE >= 7
        CONVERT R0, 5, 0
    END";
    let read = |s: &Simulation| {
        let h = header(1, s.tick().get(), SimState::Paused);
        let full = s
            .snapshot_frame(1, h.world_id, h.branch_id, h.revision)
            .unwrap();
        let view = s
            .capture_viewport_frame(h, ViewportCaptureLimits::default())
            .unwrap();
        assert_eq!(view.frame, full);
        assert_eq!(SimFrameV1::decode(&full.encode().unwrap()).unwrap(), full);
        full.cells[0].visual_flags & (Cell::TOXIN_UPTAKE | Cell::DETOXIFICATION)
    };
    for (x, oxygen, converted) in [(0, Q, 0), (Q / 2, Q, 0), (Q, 0, 0), (Q, Q, Q)] {
        let mut cfg = SimConfig {
            initial_cells: 1,
            toxins_uniform_raw: x,
            ..SimConfig::default()
        };
        cfg.set_ruleset_profile(crate::Ruleset::EcologyV4);
        cfg.abiotic.oxygen_uniform_raw = oxygen;
        let mut sim = Simulation::from_asm(cfg, COLLECT_THEN_CONVERT).unwrap();
        let mut monitor = crate::GasMonitor::new(&sim).unwrap();
        let before = sim.world().field_total_raw(FieldChannel::Toxins);
        let closed = sim.gas_inventory().unwrap().closed_sums();
        let window = u64::from(sim.config().cadence.base_hz).div_ceil(2);
        for tick in 1..=12 + window {
            sim.step().unwrap();
            monitor.observe(&sim);
            let uptake = tick == 6;
            assert_eq!(
                sim.gas_activity().toxin_absorbed_raw,
                if uptake { i64::from(x) } else { 0 }
            );
            let mut expected = 0;
            if x > 0 && (6..6 + window).contains(&tick) {
                expected |= Cell::TOXIN_UPTAKE;
            }
            if converted > 0 && (12..12 + window).contains(&tick) {
                expected |= Cell::DETOXIFICATION;
            }
            assert_eq!(read(&sim), expected, "tick {tick}, X {x}, oxygen {oxygen}");
            if [6, 12, 12 + window].contains(&tick) {
                let report = monitor.report(&sim);
                assert_eq!(report.total.toxins_raw, before - i64::from(x));
                let amount = if tick >= 12 { i64::from(converted) } else { 0 };
                assert_eq!(report.total.detoxified_raw, amount);
                assert_eq!(report.total.consumed_raw, amount);
                assert_eq!(report.total.returned_nutrients_raw, 0);
                assert_eq!(
                    report.regions.iter().map(|r| r.detoxified_raw).sum::<i64>(),
                    amount
                );
            }
        }
        assert!(sim.audit().balanced);
        assert_eq!(sim.gas_inventory().unwrap().closed_sums(), closed);
    }
}

#[test]
fn bounded_capture_matches_v1_full_frame_and_keeps_state_hash() {
    let sim = small_sim();
    let tick = sim.tick().get();
    let h = header(11, tick, vitagene_protocol::sim::SimState::Paused);
    let hash_before = sim.state_hash();
    let reference = sim
        .snapshot_frame(11, h.world_id, h.branch_id, h.revision)
        .expect("reference v1 frame");
    let captured = sim
        .capture_viewport_frame(h, ViewportCaptureLimits::default())
        .expect("bounded capture");
    assert_eq!(captured.frame, reference);
    assert_eq!(sim.state_hash(), hash_before);
    assert_eq!(captured.metrics.cells_included, sim.cells().len());
    assert_eq!(captured.metrics.bonds_included, sim.bonds().len());
    assert_eq!(
        captured.metrics.work_units,
        (sim.cells().len() + sim.bonds().len() + 1) as u64
    );
    assert!(captured.metrics.accounted_bytes <= ViewportCaptureLimits::default().max_frame_bytes);
    // v1 wire encoding is unchanged and round-trips.
    let encoded = captured.frame.encode().expect("frame encodes");
    assert_eq!(SimFrameV1::decode(&encoded).unwrap(), captured.frame);
    // Deterministic repeat produces the identical frame and metrics.
    let again = sim
        .capture_viewport_frame(h, ViewportCaptureLimits::default())
        .expect("second capture");
    assert_eq!(again, captured);
    assert_eq!(sim.state_hash(), hash_before);
}

#[test]
fn cooperative_slices_produce_identical_frame() {
    let sim = small_sim();
    let h = header(
        12,
        sim.tick().get(),
        vitagene_protocol::sim::SimState::Running,
    );
    let limits = ViewportCaptureLimits::default();
    let one_shot = sim.capture_viewport_frame(h, limits).unwrap();
    for slice in [1u64, 2, 7, 64, 4_096] {
        let mut capture = CooperativeViewportCapture::new(&sim, h, limits).unwrap();
        let mut completed = None;
        for _ in 0..10_000 {
            match capture.advance(&sim, slice).unwrap() {
                CaptureProgress::InProgress { .. } => continue,
                CaptureProgress::Complete(frame) => {
                    completed = Some(frame);
                    break;
                }
            }
        }
        assert_eq!(
            *completed.expect("capture completes"),
            one_shot,
            "slice={slice}"
        );
    }
    let mut capture = CooperativeViewportCapture::new(&sim, h, limits).unwrap();
    assert!(matches!(
        capture.advance(&sim, 0),
        Err(ViewportCaptureError::InvalidWorkSlice(_))
    ));
}

#[test]
fn cooperative_capture_reports_stale_tick_without_panic() {
    let mut sim = small_sim();
    let h = header(
        13,
        sim.tick().get(),
        vitagene_protocol::sim::SimState::Paused,
    );
    let limits = ViewportCaptureLimits::default();
    let mut capture = CooperativeViewportCapture::new(&sim, h, limits).unwrap();
    let progress = capture.advance(&sim, 1).unwrap();
    assert!(matches!(progress, CaptureProgress::InProgress { .. }));
    sim.run_ticks(1).unwrap();
    let error = capture.advance(&sim, 1).unwrap_err();
    assert_eq!(error.code(), "stale_tick");
    assert!(error.is_gap_reason());
}

#[test]
fn cell_byte_and_work_overflow_return_typed_gap_errors() {
    let sim = small_sim();
    let tick = sim.tick().get();
    let h = header(21, tick, vitagene_protocol::sim::SimState::Paused);
    let cells = sim.cells().len();
    let bonds = sim.bonds().len();
    let base = ViewportCaptureLimits::default();

    // Cell cap overflow.
    let cell_limited = ViewportCaptureLimits {
        max_cells: cells - 1,
        ..base
    };
    let error = sim.capture_viewport_frame(h, cell_limited).unwrap_err();
    assert_eq!(
        error,
        ViewportCaptureError::CellLimitExceeded {
            limit: cells - 1,
            actual: cells,
        }
    );
    let outcome = sim
        .capture_viewport_or_gap(h, cell_limited, SubscriptionId::new(9), 3)
        .unwrap();
    match outcome {
        ViewportCaptureOutcome::Gap(gap) => {
            assert_eq!(gap.subscription_id, SubscriptionId::new(9));
            assert_eq!(gap.last_frame_id, 3);
            assert_eq!(gap.next_available_frame_id, 22);
            assert!(gap.next_available_frame_id > gap.last_frame_id);
            assert_eq!(gap.error.code(), "cell_limit");
            let event = gap.to_protocol_event();
            assert_eq!(event.subscription_id, SubscriptionId::new(9));
            assert_eq!(event.last_frame_id, 3);
            assert_eq!(event.next_available_frame_id, 22);
        }
        ViewportCaptureOutcome::Frame(_) => panic!("cell limit must map to FrameGap"),
    }
    assert_eq!(
        sim.capture_viewport_frame(h, cell_limited)
            .unwrap_err()
            .code(),
        "cell_limit"
    );

    // Byte budget overflow (one byte below the exact accounted requirement).
    let required_bytes = ViewportCaptureLimits::heap_bytes_for(cells, bonds)
        .max(ViewportCaptureLimits::wire_bytes_estimate(cells, bonds));
    let exact = ViewportCaptureLimits {
        max_frame_bytes: required_bytes,
        ..base
    };
    let captured = sim.capture_viewport_frame(h, exact).unwrap();
    assert_eq!(captured.metrics.accounted_bytes, required_bytes);
    assert!(captured.metrics.accounted_bytes <= exact.max_frame_bytes);
    let byte_limited = ViewportCaptureLimits {
        max_frame_bytes: required_bytes - 1,
        ..base
    };
    assert_eq!(
        sim.capture_viewport_frame(h, byte_limited).unwrap_err(),
        ViewportCaptureError::ByteLimitExceeded {
            limit: required_bytes - 1,
            required: required_bytes,
        }
    );

    // Deterministic work budget overflow.
    let required_work = (cells + bonds + 1) as u64;
    let work_limited = ViewportCaptureLimits {
        max_work_units: required_work - 1,
        ..base
    };
    assert_eq!(
        sim.capture_viewport_frame(h, work_limited).unwrap_err(),
        ViewportCaptureError::WorkBudgetExceeded {
            limit: required_work - 1,
            required: required_work,
        }
    );
    assert_eq!(
        sim.capture_viewport_frame(h, work_limited)
            .unwrap_err()
            .code(),
        "work_budget"
    );
}

#[test]
fn invalid_limits_header_and_queue_capacity_are_typed_errors() {
    let sim = small_sim();
    let h = header(1, 0, vitagene_protocol::sim::SimState::Paused);
    let base = ViewportCaptureLimits::default();
    for limits in [
        ViewportCaptureLimits {
            max_cells: 0,
            ..base
        },
        ViewportCaptureLimits {
            max_cells: 131_073,
            ..base
        },
        ViewportCaptureLimits {
            max_bonds: 0,
            ..base
        },
        ViewportCaptureLimits {
            max_frame_bytes: 10,
            ..base
        },
        ViewportCaptureLimits {
            max_frame_bytes: 32 * 1024 * 1024 + 1,
            ..base
        },
        ViewportCaptureLimits {
            max_work_units: 0,
            ..base
        },
    ] {
        assert!(matches!(
            sim.capture_viewport_frame(h, limits),
            Err(ViewportCaptureError::InvalidLimits(_))
        ));
    }
    let bad_header = ViewportFrameHeader { frame_id: 0, ..h };
    assert!(matches!(
        sim.capture_viewport_frame(bad_header, base),
        Err(ViewportCaptureError::InvalidHeader(_))
    ));
    // Invalid caller configuration is not mapped to a FrameGap.
    assert!(matches!(
        sim.capture_viewport_or_gap(bad_header, base, SubscriptionId::new(1), 0),
        Err(ViewportCaptureError::InvalidHeader(_))
    ));
    assert_eq!(
        BoundedFrameQueue::new(0).unwrap_err(),
        ViewportCaptureError::InvalidQueueCapacity
    );
}

#[test]
fn bounded_queue_coalesces_oldest_and_reports_dropped_id() {
    let sim = small_sim();
    let tick = sim.tick().get();
    let limits = ViewportCaptureLimits::default();
    let make = |id: u64| {
        sim.capture_viewport_frame(
            header(id, tick, vitagene_protocol::sim::SimState::Paused),
            limits,
        )
        .unwrap()
        .frame
    };
    let f1 = make(1);
    let f2 = make(2);
    let f3 = make(3);
    let mut queue = BoundedFrameQueue::new(2).unwrap();
    assert_eq!(queue.push(f1), FrameQueuePushOutcome::Enqueued { depth: 1 });
    assert_eq!(queue.push(f2), FrameQueuePushOutcome::Enqueued { depth: 2 });
    assert_eq!(
        queue.push(f3),
        FrameQueuePushOutcome::Coalesced {
            dropped_frame_id: 1,
            depth: 2,
        }
    );
    assert_eq!(queue.len(), 2);
    assert_eq!(queue.stats().coalesced_drops, 1);
    assert_eq!(queue.stats().max_depth, 2);
    assert_eq!(queue.pop().unwrap().frame_id, 2);
    assert_eq!(queue.pop().unwrap().frame_id, 3);
    assert!(queue.pop().is_none());
    assert_eq!(queue.stats().popped, 2);
}
