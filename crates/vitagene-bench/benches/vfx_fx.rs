//! Criterion micro-benchmarks for the headless cell VFX timeline on a 10k-cell
//! scene with a peak event stream (VIT-166, docs/18 §6).
//!
//! Run with:
//! `cargo bench -p vitagene-bench --bench vfx_fx`

use std::hint::black_box;
use std::time::Duration;

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use vitagene_render::fx::*;
use vitagene_render::math::{ScreenRect, Vec2};

const CELLS: usize = 10_000;
const COLS: usize = 100;
const SPACING: f32 = 40.0;

fn clock(now_ms: u64, tick: u64) -> FxClock {
    FxClock {
        now_ms,
        tick,
        paused: false,
    }
}

fn big_scene() -> FxSceneMap {
    let mut map = FxSceneMap::new();
    for index in 0..CELLS {
        let cell_id = index as u64 + 1;
        let x = (index % COLS) as f32 * SPACING + 20.0;
        let y = (index / COLS) as f32 * SPACING + 20.0;
        map.add_cell(FxCellAnchor::new(
            cell_id,
            Vec2::new(x, y),
            Vec2::new(x, y),
            8.0,
            FxLodTier::Near,
        ));
    }
    map.add_bond(FxBondAnchor::new(
        10,
        1,
        2,
        Vec2::new(20.0, 20.0),
        Vec2::new(60.0, 20.0),
        FxLodTier::Near,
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

fn options() -> FxUpdateOptions {
    FxUpdateOptions {
        viewport: Some(ScreenRect::new(0.0, 0.0, 4_020.0, 4_020.0)),
        ..FxUpdateOptions::default()
    }
}

fn bench_vfx_10k(c: &mut Criterion) {
    let scene = big_scene();
    let burst: Vec<FxEvent> = (1..=10_000).map(mixed_event).collect();
    let frame_events: Vec<FxEvent> = (1..=500).map(mixed_event).collect();

    let mut group = c.benchmark_group("vfx_fx_10k");
    group.sample_size(20);
    group.measurement_time(Duration::from_secs(5));

    group.throughput(Throughput::Elements(10_000));
    group.bench_function("ingest_peak_10k_events", |b| {
        b.iter_batched(
            || {
                let mut timeline = FxTimeline::new(FxConfig::default());
                timeline.set_clock(clock(0, 1));
                timeline
            },
            |mut timeline| {
                let statuses = timeline.ingest_batch(burst.iter().cloned());
                black_box(statuses.len());
                black_box(timeline.active_count());
            },
            BatchSize::SmallInput,
        );
    });

    group.throughput(Throughput::Elements(1));
    group.bench_function("update_384_active_descriptors", |b| {
        b.iter_batched(
            || {
                let mut timeline = FxTimeline::new(FxConfig::default());
                timeline.set_clock(clock(0, 1));
                let _ = timeline.ingest_batch(burst.iter().cloned());
                timeline
            },
            |mut timeline| {
                let output = timeline.update(clock(100, 1), &scene, options());
                black_box(output.instances.len());
                black_box(output.stats);
            },
            BatchSize::PerIteration,
        );
    });

    group.throughput(Throughput::Elements(500));
    group.bench_function("steady_frame_500_events_ingest_and_update", |b| {
        b.iter_batched(
            || {
                let mut timeline = FxTimeline::new(FxConfig::default());
                timeline.set_clock(clock(0, 1));
                timeline
            },
            |mut timeline| {
                for frame in 0..10u64 {
                    timeline.set_clock(clock(frame * 16, frame + 1));
                    let _ = timeline.ingest_batch(frame_events.iter().cloned());
                    let output =
                        timeline.update(clock(frame * 16 + 16, frame + 1), &scene, options());
                    black_box(output.instances.len());
                }
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

criterion_group!(benches, bench_vfx_10k);
criterion_main!(benches);
