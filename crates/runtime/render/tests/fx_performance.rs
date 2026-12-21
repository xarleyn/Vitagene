//! 10k-cell VFX budget, early-cull, LOD and steady-state performance checks
//! (VIT-166, docs/18 §6). Deterministic assertions cover counters and bounds;
//! timing is printed for the recorded measurement and deliberately has no
//! fragile absolute CI threshold.

use std::time::Instant;

use vitagene_render::fx::*;
use vitagene_render::math::{ScreenRect, Vec2};

const CELLS: usize = 10_000;
const COLS: usize = 100;
const SPACING: f32 = 40.0;
const DEFAULT_BUDGET: usize = 384;

fn clock(now_ms: u64, tick: u64, paused: bool) -> FxClock {
    FxClock {
        now_ms,
        tick,
        paused,
    }
}

fn big_scene(tier: FxLodTier) -> FxSceneMap {
    let mut map = FxSceneMap::new();
    for index in 0..CELLS {
        let cell_id = index as u64 + 1;
        let col = index % COLS;
        let row = index / COLS;
        let x = col as f32 * SPACING + 20.0;
        let y = row as f32 * SPACING + 20.0;
        map.add_cell(FxCellAnchor::new(
            cell_id,
            Vec2::new(x, y),
            Vec2::new(x, y),
            8.0,
            tier,
        ));
    }
    map.add_bond(FxBondAnchor::new(
        10,
        1,
        2,
        Vec2::new(20.0, 20.0),
        Vec2::new(60.0, 20.0),
        tier,
    ));
    map
}

fn mixed_event(sequence: u64) -> FxEvent {
    let index = sequence.saturating_sub(1);
    let cell = (index % CELLS as u64) + 1;
    let next = (cell % CELLS as u64) + 1;
    let kind = match index % 10 {
        0 | 1 | 8 => FxEventKind::Damage(FxDamageEvent {
            target_cell: cell,
            kind: match index % 5 {
                0 => FxDamageKind::Contact,
                1 => FxDamageKind::Toxin,
                2 => FxDamageKind::Photo,
                3 => FxDamageKind::Thermal,
                _ => FxDamageKind::Other,
            },
            requested_raw: 30_000,
            envelope_mitigated_raw: 5_000,
            applied_raw: 25_000,
            ..FxDamageEvent::default()
        }),
        2 | 9 => FxEventKind::Attack(FxAttackEvent {
            source_cell: cell,
            target_cell: next,
            kind: if index.is_multiple_of(2) {
                FxAttackKind::Puncture
            } else {
                FxAttackKind::Digest
            },
            damage_applied_raw: 20_000,
            damage_mitigated_raw: 5_000,
            energy_received_raw: 2_000,
            biomass_raw: 3_000,
            membrane_raw: 1_000,
            ruptured: false,
        }),
        3 => FxEventKind::Transfer(FxTransferEvent::new(
            cell,
            next,
            None,
            (index % 6) as u8,
            20_000,
        )),
        4 => FxEventKind::TransmissionFire(FxTransmissionFireEvent::new(cell, 10, 900, 800, 100)),
        5 => FxEventKind::SignalEmit(FxSignalEmitEvent::new(cell, 7, 12_000)),
        6 => FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(
            1,
            2,
            10,
            100 + sequence,
            5_000,
        )),
        _ => FxEventKind::TransmissionPlasticity(FxTransmissionPlasticityEvent::new(
            1, 10, 100, 200, true, 30,
        )),
    };
    FxEvent::at(1, sequence, kind)
}

fn mixed_batch(count: u64) -> Vec<FxEvent> {
    (1..=count).map(mixed_event).collect()
}

#[test]
fn fx_10k_peak_burst_respects_budget_and_is_deterministic() {
    assert_eq!(FX_DEFAULT_ACTIVE_BUDGET, DEFAULT_BUDGET);
    assert!(
        (FX_BUDGET_RECOMMENDED_MIN..=FX_BUDGET_RECOMMENDED_MAX).contains(&FX_DEFAULT_ACTIVE_BUDGET)
    );
    let build_started = Instant::now();
    let map = big_scene(FxLodTier::Near);
    let build_ms = build_started.elapsed().as_secs_f64() * 1_000.0;
    let events = mixed_batch(10_000);

    let run = || {
        let mut timeline = FxTimeline::new(FxConfig::default());
        timeline.set_clock(clock(0, 1, false));
        let ingest_started = Instant::now();
        let statuses = timeline.ingest_batch(events.clone());
        let ingest_ms = ingest_started.elapsed().as_secs_f64() * 1_000.0;
        assert_eq!(statuses.len(), 10_000);
        assert_eq!(timeline.counters().ingested, 10_000);
        assert_eq!(timeline.active_count(), DEFAULT_BUDGET);
        assert_eq!(timeline.counters().evicted, 10_000 - DEFAULT_BUDGET as u64);
        assert_eq!(timeline.counters().flashes_suppressed, 0);
        let update_started = Instant::now();
        let output = timeline.update(
            clock(100, 1, false),
            &map,
            FxUpdateOptions {
                viewport: Some(ScreenRect::new(0.0, 0.0, 4_020.0, 4_020.0)),
                ..FxUpdateOptions::default()
            },
        );
        let update_ms = update_started.elapsed().as_secs_f64() * 1_000.0;
        (timeline, output, ingest_ms, update_ms)
    };

    let (timeline, first, ingest_ms, update_ms) = run();
    let (_, second, _, _) = run();
    assert_eq!(first.instances, second.instances);
    assert_eq!(first.stats, second.stats);
    assert_eq!(first.unavailable, second.unavailable);
    assert_eq!(first.stats.active_effects, DEFAULT_BUDGET);
    assert!(first.instances.len() <= DEFAULT_BUDGET);
    assert!(!first.instances.is_empty());
    assert_eq!(first.stats.evicted, 10_000 - DEFAULT_BUDGET);
    assert_eq!(first.stats.culled_offscreen, 0);
    assert_eq!(first.stats.flashes_suppressed, 0);
    assert_eq!(timeline.counters().evicted, 10_000 - DEFAULT_BUDGET as u64);
    for instance in &first.instances {
        assert!(instance.progress.is_finite());
        assert!(instance.alpha.is_finite());
    }
    eprintln!(
        "fx_10k_peak_burst: scene_build={build_ms:.2}ms ingest_10k={ingest_ms:.2}ms update_384={update_ms:.2}ms active={} emitted={}",
        first.stats.active_effects, first.stats.emitted_instances
    );
}

#[test]
fn fx_10k_early_cull_and_far_lod_drop_geometry() {
    let near = big_scene(FxLodTier::Near);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    // Targets 5_001..=6_000 live at x/y >= 2_020 px, outside the tiny viewport.
    for sequence in 1..=1_000u64 {
        let cell = 5_000 + sequence;
        timeline.ingest(FxEvent::at(
            1,
            sequence,
            FxEventKind::Damage(FxDamageEvent {
                target_cell: cell,
                kind: FxDamageKind::Toxin,
                applied_raw: 20_000,
                ..FxDamageEvent::default()
            }),
        ));
    }
    assert_eq!(timeline.active_count(), DEFAULT_BUDGET);
    let cull_started = Instant::now();
    let culled = timeline.update(
        clock(50, 1, false),
        &near,
        FxUpdateOptions {
            viewport: Some(ScreenRect::new(0.0, 0.0, 400.0, 400.0)),
            ..FxUpdateOptions::default()
        },
    );
    let cull_ms = cull_started.elapsed().as_secs_f64() * 1_000.0;
    assert!(culled.instances.is_empty());
    assert_eq!(culled.stats.culled_offscreen, DEFAULT_BUDGET);
    assert_eq!(culled.stats.emitted_instances, 0);

    let far = big_scene(FxLodTier::Far);
    let mut far_timeline = FxTimeline::new(FxConfig::default());
    far_timeline.set_clock(clock(0, 1, false));
    for sequence in 1..=1_000u64 {
        far_timeline.ingest(FxEvent::at(
            1,
            sequence,
            FxEventKind::Damage(FxDamageEvent {
                target_cell: sequence,
                kind: FxDamageKind::Toxin,
                applied_raw: 20_000,
                ..FxDamageEvent::default()
            }),
        ));
    }
    let far_started = Instant::now();
    let suppressed = far_timeline.update(clock(50, 1, false), &far, FxUpdateOptions::default());
    let far_ms = far_started.elapsed().as_secs_f64() * 1_000.0;
    assert!(suppressed.instances.is_empty());
    assert_eq!(suppressed.stats.suppressed_lod, DEFAULT_BUDGET);
    assert_eq!(suppressed.stats.emitted_instances, 0);
    eprintln!("fx_10k_cull/lod: early_cull_384={cull_ms:.2}ms far_suppress_384={far_ms:.2}ms");
}

#[test]
fn fx_10k_steady_state_never_grows_past_budget() {
    let map = big_scene(FxLodTier::Near);
    let mut timeline = FxTimeline::new(FxConfig::default());
    let started = Instant::now();
    let mut max_emitted = 0usize;
    let mut total_emitted = 0usize;
    for frame in 0..60u64 {
        let tick = frame + 1;
        let now_ms = frame * 16;
        timeline.set_clock(clock(now_ms, tick, false));
        for index in 1..=500u64 {
            let sequence = frame * 500 + index;
            let event = mixed_event(sequence);
            let _ = timeline.ingest(event);
        }
        assert!(
            timeline.active_count() <= DEFAULT_BUDGET,
            "active count grew past budget at frame {frame}"
        );
        let output = timeline.update(
            clock(now_ms + 16, tick, false),
            &map,
            FxUpdateOptions {
                viewport: Some(ScreenRect::new(0.0, 0.0, 4_020.0, 4_020.0)),
                ..FxUpdateOptions::default()
            },
        );
        assert!(output.instances.len() <= DEFAULT_BUDGET);
        assert_eq!(output.stats.active_effects, timeline.active_count());
        max_emitted = max_emitted.max(output.instances.len());
        total_emitted += output.instances.len();
    }
    let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
    assert!(timeline.active_count() <= DEFAULT_BUDGET);
    assert!(max_emitted <= DEFAULT_BUDGET);
    eprintln!(
        "fx_10k_steady_state: 60 frames x 500 events = 30k events, elapsed={elapsed_ms:.2}ms, max_emitted={max_emitted}, total_emitted={total_emitted}, active={}, evicted={}, flashes_suppressed={}",
        timeline.active_count(),
        timeline.counters().evicted,
        timeline.counters().flashes_suppressed
    );
}
