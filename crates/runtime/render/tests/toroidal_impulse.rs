//! Impulses and material packets follow the same wrapped route as the displayed bond.

use vitagene_render::fx::*;
use vitagene_render::{
    Camera, LodConfig, RenderBond, RenderCell, ScreenRect, Vec2, ViewFrame, ViewSize,
    WorldSnapshot, build_view_frame_interpolated_with_topology,
};

const WORLD: FxWorldSize = FxWorldSize::new(256.0, 128.0);

fn frame(a: Vec2, b: Vec2, world: Option<FxWorldSize>) -> ViewFrame {
    let mut scene = WorldSnapshot::new(10);
    scene.cells = vec![
        RenderCell::from_world(1, a.x, a.y, 1.0, 0, 1.0),
        RenderCell::from_world(2, b.x, b.y, 1.0, 0, 1.0),
    ];
    scene
        .bonds
        .push(RenderBond::from_strength(91, 1, 2, 3, 1.0));
    build_view_frame_interpolated_with_topology(
        &scene,
        &scene,
        1.0,
        &Camera::new(128.0, 64.0, 2.0),
        ViewSize::new(512.0, 256.0),
        &LodConfig::default(),
        world,
    )
}

fn clock(tick: u64) -> FxClock {
    FxClock {
        now_ms: (tick - 10) * 10,
        tick,
        paused: false,
    }
}

fn timeline() -> FxTimeline {
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(10));
    timeline.ingest(FxEvent::at(
        10,
        1,
        FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(1, 2, 91, 18, 5000)),
    ));
    timeline
}

fn options() -> FxUpdateOptions {
    FxUpdateOptions {
        world_size: Some(WORLD),
        lod_override: Some(FxLodTier::Near),
        ..FxUpdateOptions::default()
    }
}

fn impulse(frame: &FxFrameOutput) -> &FxImpulseDescriptor {
    let FxDescriptor::TransmissionImpulse(descriptor) = &frame.instances[0].descriptor else {
        panic!("expected an impulse");
    };
    descriptor
}

#[test]
fn impulse_crosses_each_axis_at_its_own_tick_and_arrives_pointing_along_the_bond() {
    let scene = frame(Vec2::new(255.0, 125.0), Vec2::new(3.0, 1.0), Some(WORLD));
    assert_eq!(scene.bonds.len(), 3);
    let mut timeline = timeline();
    for (tick, expected) in [
        (11, Vec2::new(511.0, 5.0)),
        (14, Vec2::new(2.0, 2.0)),
        (17, Vec2::new(5.0, 255.0)),
        (18, Vec2::new(6.0, 254.0)),
    ] {
        let out = timeline.update(clock(tick), &scene, options());
        let marker = impulse(&out);
        assert_eq!(marker.position, expected);
        assert_eq!(marker.arrival_only, tick == 18);
        let direction = marker.direction.unwrap();
        assert!(direction.x > 0.0 && direction.y == -direction.x);
    }
}

#[test]
fn reverse_crossing_respects_reduced_motion_and_culls_the_false_middle_segment() {
    let scene = frame(Vec2::new(2.0, 64.0), Vec2::new(254.0, 64.0), Some(WORLD));
    let mut timeline = timeline();
    timeline.set_reduced_motion(true);
    let still = timeline.update(clock(12), &scene, options());
    assert_eq!(impulse(&still).position, Vec2::new(4.0, 128.0));
    timeline.set_reduced_motion(false);
    let middle = FxUpdateOptions {
        viewport: Some(ScreenRect::new(200.0, 100.0, 300.0, 150.0)),
        ..options()
    };
    let hidden = timeline.update(clock(14), &scene, middle);
    assert_eq!(hidden.stats.culled_offscreen, 1);
    let moving = timeline.update(clock(16), &scene, options());
    assert_eq!(impulse(&moving).position, Vec2::new(510.0, 128.0));
    assert_eq!(impulse(&moving).direction, Some(Vec2::new(-1.0, 0.0)));
}

#[test]
fn half_period_follows_physics_and_walled_world_keeps_the_direct_path() {
    let a = Vec2::new(224.0, 64.0);
    let b = Vec2::new(96.0, 64.0);
    for (world_size, x, dx) in [(Some(WORLD), 64.0, 1.0), (None, 320.0, -1.0)] {
        let scene = frame(a, b, world_size);
        let settings = FxUpdateOptions {
            world_size,
            ..options()
        };
        let out = timeline().update(clock(14), &scene, settings);
        assert_eq!(impulse(&out).position, Vec2::new(x, 128.0));
        assert_eq!(impulse(&out).direction, Some(Vec2::new(dx, 0.0)));
    }
}

fn transfer_timeline(source: u64, target: u64, bond: Option<u64>, amount: u64) -> FxTimeline {
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(10));
    timeline.ingest(FxEvent::at(
        10,
        1,
        FxEventKind::Transfer(FxTransferEvent::new(source, target, bond, 2, amount)),
    ));
    timeline
}

fn transfer(frame: &FxFrameOutput) -> &FxTransferDescriptor {
    let FxDescriptor::Transfer(descriptor) = &frame.instances[0].descriptor else {
        panic!("expected a transfer");
    };
    descriptor
}

#[test]
fn packets_start_at_the_sender_pass_both_edges_and_reach_the_receiver() {
    let scene = frame(Vec2::new(255.0, 125.0), Vec2::new(3.0, 1.0), Some(WORLD));
    for bond in [Some(91), None] {
        for (src, dst, start, end, sign) in [
            (1, 2, Vec2::new(510.0, 6.0), Vec2::new(6.0, 254.0), 1.0),
            (2, 1, Vec2::new(6.0, 254.0), Vec2::new(510.0, 6.0), -1.0),
        ] {
            let mut timeline = transfer_timeline(src, dst, bond, 1);
            for tick in [10, 11, 17, 24, 37] {
                let out = timeline.update(clock(tick), &scene, options());
                let flow = transfer(&out);
                assert_eq!(flow.continuation.len() + 1, scene.bonds.len());
                for (i, piece) in std::iter::once(&flow.baseline)
                    .chain(&flow.continuation)
                    .enumerate()
                {
                    if src == 1 {
                        assert_eq!((piece.a, piece.b), (scene.bonds[i].a, scene.bonds[i].b));
                    } else {
                        let segment = &scene.bonds[scene.bonds.len() - 1 - i];
                        assert_eq!((piece.a, piece.b), (segment.b, segment.a));
                    }
                }
                let packet = &flow.packets[0];
                let step = FxEasing::EaseOut.apply(packet.progress) * 8.0 * sign;
                let expected = Vec2::new(
                    (start.x + step).rem_euclid(512.0),
                    (start.y - step).rem_euclid(256.0),
                );
                assert!(packet.position.distance(expected) < 0.001, "{packet:?}");
                assert_eq!(flow.chevrons, [packet.position]);
                assert_eq!(flow.direction, packet.direction);
                assert!(flow.direction.x * sign > 0.0 && flow.direction.y == -flow.direction.x);
            }
            let out = timeline.update(clock(38), &scene, options());
            assert!(transfer(&out).packets.is_empty());
            assert_eq!(transfer(&out).arrival_ring.unwrap().center, end);
        }
    }
}

#[test]
fn digest_returns_extracted_biomass_to_the_attacker_through_the_edge() {
    let scene = frame(Vec2::new(254.0, 64.0), Vec2::new(2.0, 64.0), Some(WORLD));
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(10));
    let mut attack = FxAttackEvent::new(1, 2, FxAttackKind::Digest);
    attack.biomass_raw = 1;
    timeline.ingest(FxEvent::at(10, 1, FxEventKind::Attack(attack)));
    for (tick, x) in [(16, 4.0), (29, 509.0)] {
        let out = timeline.update(clock(tick), &scene, options());
        let FxDescriptor::Attack(hit) = &out.instances[0].descriptor else {
            panic!("expected an attack");
        };
        assert_eq!(hit.packets.len(), 1);
        let packet = &hit.packets[0];
        assert!(packet.extraction);
        assert_eq!(packet.position, Vec2::new(x, 128.0));
        assert_eq!(packet.direction, Vec2::new(-1.0, 0.0));
        assert_eq!(packet.to, Vec2::new(508.0, 128.0));
    }
}

#[test]
fn multiple_packets_can_span_the_seam_without_any_effect_in_the_middle() {
    let scene = frame(Vec2::new(2.0, 64.0), Vec2::new(254.0, 64.0), Some(WORLD));
    for bond in [Some(91), None] {
        let mut timeline = transfer_timeline(1, 2, bond, 20_000);
        timeline.set_reduced_motion(true);
        let out = timeline.update(clock(11), &scene, options());
        let flow = transfer(&out);
        assert_eq!(flow.packets.len(), 2);
        assert!((flow.packets[0].position.x - 1.6).abs() < 0.001);
        assert!((flow.packets[1].position.x - 510.4).abs() < 0.001);
        let middle = FxUpdateOptions {
            viewport: Some(ScreenRect::new(200.0, 100.0, 300.0, 150.0)),
            ..options()
        };
        assert_eq!(
            timeline
                .update(clock(12), &scene, middle)
                .stats
                .culled_offscreen,
            1
        );
    }
}

#[test]
fn reverse_signals_at_exact_half_period_retrace_the_displayed_bond() {
    let scene = frame(Vec2::new(224.0, 64.0), Vec2::new(96.0, 64.0), Some(WORLD));
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(10));
    timeline.ingest(FxEvent::at(
        10,
        1,
        FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(2, 1, 91, 18, 5000)),
    ));
    let out = timeline.update(clock(14), &scene, options());
    assert_eq!(impulse(&out).position, Vec2::new(64.0, 128.0));
    assert_eq!(impulse(&out).direction, Some(Vec2::new(-1.0, 0.0)));
    let out = timeline.update(clock(18), &scene, options());
    assert_eq!(impulse(&out).direction, Some(Vec2::new(-1.0, 0.0)));
}

#[test]
fn change_in_bond_strength_is_marked_at_the_midpoint_of_the_whole_path() {
    let scene = frame(Vec2::new(255.0, 125.0), Vec2::new(3.0, 1.0), Some(WORLD));
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(10));
    timeline.ingest(FxEvent::at(
        10,
        1,
        FxEventKind::TransmissionPlasticity(FxTransmissionPlasticityEvent::new(
            1, 91, 100, 200, true, 30,
        )),
    ));
    let out = timeline.update(clock(12), &scene, options());
    let FxDescriptor::TransmissionPlasticity(change) = &out.instances[0].descriptor else {
        panic!("expected a change in bond strength");
    };
    assert_eq!(change.midpoint, Vec2::new(2.0, 2.0));
}

#[test]
fn close_zoom_animates_a_visible_bond_without_revealing_or_picking_the_far_endpoint() {
    let mut scene = WorldSnapshot::new(10);
    scene.cells = vec![
        RenderCell::from_world(1, 255.0, 64.0, 1.0, 0, 1.0),
        RenderCell::from_world(2, 1.0, 64.0, 1.0, 0, 1.0),
    ];
    scene
        .bonds
        .push(RenderBond::from_strength(91, 1, 2, 3, 1.0));
    for (x, here, there, tick, px, packet_tick, packet_px) in [
        (256.0, 1, 2, 12, 40.0, 10, 32.0),
        (0.0, 2, 1, 16, 56.0, 24, 60.0),
    ] {
        let view = build_view_frame_interpolated_with_topology(
            &scene,
            &scene,
            1.0,
            &Camera::new(x, 64.0, 16.0),
            ViewSize::new(96.0, 96.0),
            &LodConfig::default(),
            Some(WORLD),
        );
        assert_eq!(view.cells.len(), 1);
        assert_eq!(view.cells[0].id, here);
        assert!(view.cell(there).is_none());
        assert!(FxSceneSource::cell(&view, there).is_none());
        assert_eq!(view.offscreen_bond_cells.len(), 1);
        assert_eq!(view.offscreen_bond_cells[0].cell_id, there);
        let out = timeline().update(clock(tick), &view, FxUpdateOptions::default());
        assert_eq!(impulse(&out).position, Vec2::new(px, 48.0));
        let out = transfer_timeline(1, 2, Some(91), 1).update(
            clock(packet_tick),
            &view,
            FxUpdateOptions::default(),
        );
        let flow = transfer(&out);
        assert_eq!(flow.packets[0].position, Vec2::new(packet_px, 48.0));
        assert_eq!(
            (flow.line_start, flow.line_end),
            (view.bonds[0].a, view.bonds[0].b)
        );
        assert!(flow.continuation.is_empty());
        let fallback = transfer_timeline(1, 2, None, 1).update(
            clock(packet_tick),
            &view,
            FxUpdateOptions::default(),
        );
        assert!(fallback.instances.is_empty());
        assert_eq!(fallback.unavailable.len(), 1);
    }
}
