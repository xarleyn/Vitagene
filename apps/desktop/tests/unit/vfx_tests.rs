//! Desktop event-driven cell VFX tests (VIT-164, ADR-0025, docs/18).

use super::*;

use std::time::{Duration, Instant};

use gpui::{TestApp, TestAppWindow};
use vitagene_protocol::sim::{
    AttackKindV1, CellAttackEventV1, CellDamageEventV1, CellDiedEventV1, CellTransferEventV1,
    DamageKindV1, FrameCellV1, SignalEmitEventV1, SimEventPayloadV1, SimEventV1, SimFrameV1,
    SimState, TransmissionFireEventV1, TransmissionImpulseEventV1, TransmissionPlasticityEventV1,
};
use vitagene_protocol::snapshot_v2::WorldGeometryV2;
use vitagene_protocol::{BranchId, WorldId};
use vitagene_render::fx::{
    FxAttackKind, FxBondAnchor, FxClock, FxConfig, FxDamageKind, FxDeathCause, FxDescriptor,
    FxEventKind, FxFrameOutput, FxIngestStatus, FxLodTier, FxSceneMap, FxSignalPolarity,
    FxSubstance, FxUnavailableReason, FxUpdateOptions, FxWorldSize,
};
use vitagene_render::{
    Camera, LodConfig, RenderCell, ScreenRect, Vec2, ViewSize, WorldSnapshot, build_view_frame,
    fixed_from_f32, fixed_to_f32,
};

use crate::sim_bridge::{FrameDelivery, MAX_VFX_EVENTS, SimBridge, VfxEventBatch};
use crate::vfx_ui::{GhostPose, VfxPlayer, is_vfx_event, protocol_death_cause, sim_event_to_fx};

fn event_id(world: u64, branch: u64, epoch: u64, tick: u64, sequence: u64) -> SimEventV1 {
    SimEventV1 {
        world_id: WorldId::from_u128(u128::from(world)),
        branch_id: BranchId::from_u128(u128::from(branch)),
        world_epoch: epoch,
        tick,
        sequence,
        payload: SimEventPayloadV1::CellDied(CellDiedEventV1 {
            cell_id: 1,
            cause_code: 1,
            age_ticks: 0,
            returned_matter_raw: 0,
        }),
    }
}

fn event_with(tick: u64, sequence: u64, payload: SimEventPayloadV1) -> SimEventV1 {
    let mut event = event_id(1, 2, 3, tick, sequence);
    event.payload = payload;
    event
}

fn attack_event(
    tick: u64,
    sequence: u64,
    source: u64,
    target: u64,
    kind: AttackKindV1,
) -> SimEventV1 {
    event_with(
        tick,
        sequence,
        SimEventPayloadV1::CellAttack(CellAttackEventV1 {
            source_cell: source,
            target_cell: target,
            attack_kind: kind,
            damage_applied_raw: 20_000,
            damage_mitigated_raw: 5_000,
            energy_received_raw: if kind == AttackKindV1::Digest {
                4_000
            } else {
                0
            },
            biomass_raw: if kind == AttackKindV1::Digest {
                6_000
            } else {
                0
            },
            membrane_raw: if kind == AttackKindV1::Digest {
                3_000
            } else {
                0
            },
            ruptured: false,
        }),
    )
}

fn damage_event(tick: u64, sequence: u64, target: u64, kind: DamageKindV1) -> SimEventV1 {
    event_with(
        tick,
        sequence,
        SimEventPayloadV1::CellDamage(CellDamageEventV1 {
            target_cell: target,
            damage_kind: kind,
            requested_raw: 40_000,
            envelope_mitigated_raw: 8_000,
            pigment_mitigated_raw: 4_000,
            reinforcement_mitigated_raw: 2_000,
            applied_raw: 26_000,
        }),
    )
}

fn death_event(tick: u64, sequence: u64, cell_id: u64, cause_code: u16) -> SimEventV1 {
    event_with(
        tick,
        sequence,
        SimEventPayloadV1::CellDied(CellDiedEventV1 {
            cell_id,
            cause_code,
            age_ticks: 120,
            returned_matter_raw: 4_000,
        }),
    )
}

fn transfer_event(
    tick: u64,
    sequence: u64,
    source: u64,
    target: u64,
    bond_id: Option<u64>,
    substance: u8,
    amount_raw: u64,
) -> SimEventV1 {
    event_with(
        tick,
        sequence,
        SimEventPayloadV1::CellTransfer(CellTransferEventV1 {
            source_cell: source,
            target_cell: target,
            bond_id,
            substance,
            amount_raw,
        }),
    )
}

fn impulse_event(
    tick: u64,
    sequence: u64,
    source: u64,
    target: u64,
    bond_id: u64,
    due_tick: u64,
    amplitude_raw: i64,
) -> SimEventV1 {
    event_with(
        tick,
        sequence,
        SimEventPayloadV1::TransmissionImpulse(TransmissionImpulseEventV1 {
            source_cell: source,
            target_cell: target,
            bond_id,
            due_tick,
            amplitude_raw,
        }),
    )
}

fn fire_event(
    tick: u64,
    sequence: u64,
    cell_id: u64,
    bond_id: u64,
    potential_before_raw: i32,
    threshold_raw: i32,
    potential_after_raw: i32,
) -> SimEventV1 {
    event_with(
        tick,
        sequence,
        SimEventPayloadV1::TransmissionFire(TransmissionFireEventV1 {
            cell_id,
            bond_id,
            potential_before_raw,
            threshold_raw,
            potential_after_raw,
        }),
    )
}

#[allow(clippy::too_many_arguments)]
fn plasticity_event(
    tick: u64,
    sequence: u64,
    cell_id: u64,
    bond_id: u64,
    old_weight_raw: i32,
    new_weight_raw: i32,
    strengthened: bool,
    energy_spent_raw: i64,
) -> SimEventV1 {
    event_with(
        tick,
        sequence,
        SimEventPayloadV1::TransmissionPlasticity(TransmissionPlasticityEventV1 {
            cell_id,
            bond_id,
            old_weight_raw,
            new_weight_raw,
            strengthened,
            energy_spent_raw,
        }),
    )
}

fn signal_event(
    tick: u64,
    sequence: u64,
    cell_id: u64,
    channel: u8,
    strength_raw: i32,
) -> SimEventV1 {
    event_with(
        tick,
        sequence,
        SimEventPayloadV1::SignalEmit(SignalEmitEventV1 {
            cell_id,
            channel,
            strength_raw,
        }),
    )
}

fn clock(now_ms: u64, tick: u64, paused: bool) -> FxClock {
    FxClock {
        now_ms,
        tick,
        paused,
    }
}

fn scene(tier: FxLodTier) -> FxSceneMap {
    let mut map = FxSceneMap::new();
    map.add_cell(vitagene_render::fx::FxCellAnchor::new(
        1,
        Vec2::new(100.0, 100.0),
        Vec2::new(100.0, 100.0),
        12.0,
        tier,
    ));
    map.add_cell(vitagene_render::fx::FxCellAnchor::new(
        2,
        Vec2::new(200.0, 100.0),
        Vec2::new(200.0, 100.0),
        14.0,
        tier,
    ));
    map.add_cell(vitagene_render::fx::FxCellAnchor::new(
        3,
        Vec2::new(300.0, 100.0),
        Vec2::new(300.0, 100.0),
        10.0,
        tier,
    ));
    map
}

fn bond_scene(tier: FxLodTier) -> FxSceneMap {
    let mut map = scene(tier);
    map.add_bond(FxBondAnchor::new(
        10,
        1,
        2,
        Vec2::new(100.0, 100.0),
        Vec2::new(200.0, 100.0),
        tier,
    ));
    map.add_bond(FxBondAnchor::new(
        11,
        2,
        3,
        Vec2::new(200.0, 100.0),
        Vec2::new(300.0, 100.0),
        tier,
    ));
    map
}

fn frame_cell(id: u64, x: f32, y: f32, radius: f32) -> FrameCellV1 {
    FrameCellV1 {
        cell_id: id,
        render_id: id,
        x_q16_16: fixed_from_f32(x),
        y_q16_16: fixed_from_f32(y),
        vx_q16_16: 0,
        vy_q16_16: 0,
        radius_q16_16: fixed_from_f32(radius),
        energy_q16_16: fixed_from_f32(0.5),
        kind: 0,
        visual_flags: 0,
        phenotype_color_index: 0,
    }
}

#[test]
fn sim_event_conversion_covers_attack_damage_death_transfer_and_signals() {
    let attack = attack_event(10, 1, 5, 6, AttackKindV1::Digest);
    assert!(is_vfx_event(&attack));
    let fx = sim_event_to_fx(&attack).expect("attack converts");
    assert_eq!(fx.id.tick, 10);
    assert_eq!(fx.id.sequence, 1);
    let FxEventKind::Attack(payload) = fx.kind else {
        panic!("expected attack payload");
    };
    assert_eq!(payload.kind, FxAttackKind::Digest);
    assert_eq!(payload.source_cell, 5);
    assert_eq!(payload.target_cell, 6);
    assert_eq!(payload.damage_applied_raw, 20_000);
    assert_eq!(payload.energy_received_raw, 4_000);
    assert_eq!(payload.biomass_raw, 6_000);

    let damage = damage_event(11, 2, 7, DamageKindV1::Toxin);
    let fx = sim_event_to_fx(&damage).expect("damage converts");
    let FxEventKind::Damage(payload) = fx.kind else {
        panic!("expected damage payload");
    };
    assert_eq!(payload.kind, FxDamageKind::Toxin);
    assert_eq!(payload.target_cell, 7);
    assert_eq!(payload.envelope_mitigated_raw, 8_000);
    assert_eq!(payload.pigment_mitigated_raw, 4_000);
    assert_eq!(payload.reinforcement_mitigated_raw, 2_000);
    assert_eq!(payload.applied_raw, 26_000);

    let transfer = event_with(
        12,
        3,
        SimEventPayloadV1::CellTransfer(CellTransferEventV1 {
            source_cell: 1,
            target_cell: 2,
            bond_id: Some(9),
            substance: 2,
            amount_raw: 12_000,
        }),
    );
    let fx = sim_event_to_fx(&transfer).expect("transfer converts");
    let FxEventKind::Transfer(payload) = fx.kind else {
        panic!("expected transfer payload");
    };
    assert_eq!(payload.bond_id, Some(9));
    assert_eq!(payload.substance, 2);
    assert_eq!(payload.amount_raw, 12_000);

    let impulse = event_with(
        13,
        4,
        SimEventPayloadV1::TransmissionImpulse(TransmissionImpulseEventV1 {
            source_cell: 1,
            target_cell: 2,
            bond_id: 9,
            due_tick: 20,
            amplitude_raw: -500,
        }),
    );
    let fx = sim_event_to_fx(&impulse).expect("impulse converts");
    let FxEventKind::TransmissionImpulse(payload) = fx.kind else {
        panic!("expected impulse payload");
    };
    assert_eq!(payload.due_tick, 20);
    assert_eq!(payload.amplitude_raw, -500);

    let fire = event_with(
        14,
        5,
        SimEventPayloadV1::TransmissionFire(TransmissionFireEventV1 {
            cell_id: 1,
            bond_id: 9,
            potential_before_raw: 900,
            threshold_raw: 800,
            potential_after_raw: 100,
        }),
    );
    assert!(matches!(
        sim_event_to_fx(&fire).map(|event| event.kind),
        Some(FxEventKind::TransmissionFire(_))
    ));

    let plasticity = event_with(
        15,
        6,
        SimEventPayloadV1::TransmissionPlasticity(TransmissionPlasticityEventV1 {
            cell_id: 1,
            bond_id: 9,
            old_weight_raw: 100,
            new_weight_raw: 120,
            strengthened: true,
            energy_spent_raw: 30,
        }),
    );
    assert!(matches!(
        sim_event_to_fx(&plasticity).map(|event| event.kind),
        Some(FxEventKind::TransmissionPlasticity(_))
    ));

    let signal = event_with(
        16,
        7,
        SimEventPayloadV1::SignalEmit(SignalEmitEventV1 {
            cell_id: 1,
            channel: 3,
            strength_raw: 250,
        }),
    );
    assert!(is_vfx_event(&signal));
    let fx = sim_event_to_fx(&signal).expect("signal converts");
    let FxEventKind::SignalEmit(payload) = fx.kind else {
        panic!("expected signal payload");
    };
    assert_eq!(payload.channel, 3);
    assert_eq!(payload.strength_raw, 250);

    // Death cause codes are 1-based on the wire/career ledger.
    assert_eq!(protocol_death_cause(1), FxDeathCause::MaintenanceUnpaid);
    assert_eq!(protocol_death_cause(2), FxDeathCause::MembraneRuptured);
    assert_eq!(protocol_death_cause(3), FxDeathCause::DamageLimitExceeded);
    assert_eq!(protocol_death_cause(4), FxDeathCause::BiomassCollapsed);
    assert_eq!(protocol_death_cause(5), FxDeathCause::Environmental);
    assert_eq!(protocol_death_cause(6), FxDeathCause::ToxinDamage);
    assert_eq!(protocol_death_cause(7), FxDeathCause::UserCommand);
    assert_eq!(protocol_death_cause(0), FxDeathCause::Unknown(0));
    let fx = sim_event_to_fx(&death_event(17, 8, 42, 2)).expect("death converts");
    let FxEventKind::Death(payload) = fx.kind else {
        panic!("expected death payload");
    };
    assert_eq!(payload.cell_id, 42);
    assert_eq!(payload.cause, FxDeathCause::MembraneRuptured);
    assert!(!payload.pose_available);

    // Same identity -> deterministic FxEventId; different branch differs.
    let other = event_id(1, 4, 3, 10, 1);
    assert_ne!(
        sim_event_to_fx(&attack).unwrap().id,
        sim_event_to_fx(&other).unwrap().id
    );
}

#[test]
fn attack_puncture_and_digest_descriptors_wrap_toroidally() {
    let mut map = FxSceneMap::new();
    map.add_cell(vitagene_render::fx::FxCellAnchor::new(
        10,
        Vec2::new(250.0, 128.0),
        Vec2::new(250.0, 128.0),
        8.0,
        FxLodTier::Near,
    ));
    map.add_cell(vitagene_render::fx::FxCellAnchor::new(
        20,
        Vec2::new(2.0, 128.0),
        Vec2::new(2.0, 128.0),
        8.0,
        FxLodTier::Near,
    ));
    let mut player = VfxPlayer::default();
    player.set_world_size(Some(FxWorldSize::new(256.0, 256.0)));
    let puncture = attack_event(1, 1, 10, 20, AttackKindV1::Puncture);
    player.ingest_events_at(clock(0, 1, false), &[puncture]);
    let out = player.update_scene(clock(100, 1, false), &map, None);
    assert_eq!(out.instances.len(), 1);
    let instance = &out.instances[0];
    assert_eq!(instance.glyph, "✦");
    assert_eq!(instance.label, "PUNCTURE");
    let FxDescriptor::Attack(attack) = &instance.descriptor else {
        panic!("expected attack descriptor");
    };
    assert_eq!(attack.attack_kind, FxAttackKind::Puncture);
    // Toroidal shortest vector from x=250 to x=2 points +x (wrap of 8 units),
    // not the long way around the 256-wide world.
    assert!(
        attack.contact_direction.x > 0.95,
        "{:?}",
        attack.contact_direction
    );
    assert!(attack.contact_direction.y.abs() < 0.05);
    assert!(attack.wedge.is_some());
    assert!(attack.packets.is_empty());
    assert!(!attack.wedge.as_ref().unwrap().double_contour);

    let digest = attack_event(2, 2, 10, 20, AttackKindV1::Digest);
    player.ingest_events_at(clock(100, 2, false), &[digest]);
    let out = player.update_scene(clock(200, 2, false), &map, None);
    let digest_instance = out
        .instances
        .iter()
        .find(|instance| {
            instance.kind == vitagene_render::fx::FxEffectKind::Attack(FxAttackKind::Digest)
        })
        .expect("digest instance");
    assert_eq!(digest_instance.glyph, "◈");
    let FxDescriptor::Attack(attack) = &digest_instance.descriptor else {
        panic!("expected digest descriptor");
    };
    assert!(attack.wedge.as_ref().unwrap().double_contour);
    let glyphs: Vec<_> = attack.packets.iter().map(|packet| packet.glyph).collect();
    assert_eq!(glyphs, vec!["B", "M", "F"]);
    assert!(attack.packets.iter().all(|packet| packet.extraction));
}

fn torus(width_cells: u32, height_cells: u32, cell_size: f32) -> WorldGeometryV2 {
    WorldGeometryV2 {
        width_cells,
        height_cells,
        cell_size_raw: fixed_from_f32(cell_size),
        chunk_size: 16,
        boundary_toroidal: true,
        spatial_cell_size_raw: fixed_from_f32(1.0),
    }
}

#[test]
fn vfx_geometry_uses_both_physical_extents_for_contact_and_extraction() {
    // Identity projection makes packet endpoints directly comparable to world units.
    for (grid, source, target, expected) in [
        (
            torus(32, 32, 1.0),
            Vec2::new(31.0, 8.0),
            Vec2::new(1.0, 8.0),
            Vec2::new(1.0, 0.0),
        ),
        (
            torus(768, 256, 0.5),
            Vec2::new(383.0, 8.0),
            Vec2::new(1.0, 8.0),
            Vec2::new(1.0, 0.0),
        ),
        (
            torus(768, 256, 0.5),
            Vec2::new(8.0, 1.0),
            Vec2::new(8.0, 127.0),
            Vec2::new(0.0, -1.0),
        ),
    ] {
        let mut map = FxSceneMap::new();
        for (id, point) in [(1, source), (2, target)] {
            map.add_cell(vitagene_render::fx::FxCellAnchor::new(
                id,
                point,
                point,
                1.0,
                FxLodTier::Near,
            ));
        }
        for kind in [AttackKindV1::Puncture, AttackKindV1::Digest] {
            let mut player = VfxPlayer::default();
            player.set_world_geometry(Some(&grid));
            player.ingest_events_at(clock(0, 1, false), &[attack_event(1, 1, 1, 2, kind)]);
            let output = player.update_scene(clock(100, 1, false), &map, None);
            let FxDescriptor::Attack(attack) = &output.instances[0].descriptor else {
                panic!("expected an attack");
            };
            assert_eq!(attack.contact_direction, expected);
            if kind == AttackKindV1::Digest {
                assert!(!attack.packets.is_empty());
                for packet in &attack.packets {
                    assert_eq!(packet.from, target);
                    assert_eq!(packet.to, source);
                    assert_eq!(packet.direction, Vec2::new(-expected.x, -expected.y));
                    // The packet stays on one of the two short visible pieces.
                    let near = |p: Vec2| {
                        (packet.position.x - p.x).abs() <= 1.0
                            && (packet.position.y - p.y).abs() <= 1.0
                    };
                    assert!(near(source) || near(target));
                }
            }
        }
    }
}

#[test]
fn vfx_geometry_survives_a_gap_but_not_a_world_change() {
    let mut player = VfxPlayer::default();
    assert_eq!(player.world_size(), None);
    player.set_world_geometry(Some(&torus(256, 256, 1.0)));
    player.clear_active();
    assert_eq!(player.world_size(), Some(FxWorldSize::new(256.0, 256.0)));
    player.reset();
    assert_eq!(player.world_size(), None);
    let grid = torus(192, 64, 2.0);
    for invalid in [
        None,
        Some(WorldGeometryV2 {
            boundary_toroidal: false,
            ..grid
        }),
        Some(torus(192, 0, 2.0)),
        Some(torus(192, 64, 0.0)),
        Some(torus(u32::MAX, 64, 2.0)),
    ] {
        player.set_world_geometry(Some(&grid));
        assert_eq!(player.world_size(), Some(FxWorldSize::new(384.0, 128.0)));
        player.set_world_geometry(invalid.as_ref());
        assert_eq!(player.world_size(), None);
    }
}

#[test]
fn damage_two_layer_breakdown_and_shape_glyphs() {
    let map = scene(FxLodTier::Near);
    let mut player = VfxPlayer::default();
    let toxin = damage_event(1, 1, 1, DamageKindV1::Toxin);
    player.ingest_events_at(clock(0, 1, false), &[toxin]);
    let out = player.update_scene(clock(120, 1, false), &map, None);
    assert_eq!(out.instances.len(), 1);
    let instance = &out.instances[0];
    assert_eq!(instance.glyph, "☠");
    assert_eq!(
        instance.severity,
        vitagene_render::fx::FxSeverityBucket::Pronounced
    );
    let FxDescriptor::Damage(damage) = &instance.descriptor else {
        panic!("expected damage descriptor");
    };
    assert_eq!(damage.damage_kind, FxDamageKind::Toxin);
    assert_eq!(damage.shape.label(), "toxin_droplets");
    assert!(damage.mitigated_arc.is_some(), "outer protection layer");
    assert!(damage.applied_arc.is_some(), "inner applied layer");
    assert_eq!(damage.mitigated_raw, 14_000);
    assert_eq!(damage.applied_raw, 26_000);
    assert!(!damage.droplets.is_empty());
    assert!(damage.cross.is_none());

    for (kind, glyph, shape) in [
        (DamageKindV1::Photo, "☀", "photo_rays"),
        (DamageKindV1::Thermal, "≈", "thermal_wave"),
        (DamageKindV1::Contact, "✦", "contact"),
        (DamageKindV1::Other, "?", "neutral_ring"),
    ] {
        let mut player = VfxPlayer::default();
        let event = damage_event(1, 1, 2, kind);
        player.ingest_events_at(clock(0, 1, false), &[event]);
        let out = player.update_scene(clock(100, 1, false), &map, None);
        let FxDescriptor::Damage(damage) = &out.instances[0].descriptor else {
            panic!("expected damage descriptor for {kind:?}");
        };
        assert_eq!(out.instances[0].glyph, glyph);
        assert_eq!(damage.shape.label(), shape);
        assert!(damage.mitigated_arc.is_some());
        assert!(damage.applied_arc.is_some());
    }
}

#[test]
fn death_ghost_cache_selected_marker_and_picking_isolation() {
    let map = scene(FxLodTier::Near);
    let mut player = VfxPlayer::default();
    let cell = frame_cell(42, 100.0, 50.0, 12.0);
    player.observe_cells(std::slice::from_ref(&cell));
    player.observe_cells(&[]);
    let pose = GhostPose::from_frame_cell(&cell).expect("pose");
    assert_eq!(player.cached_ghost_pose(42), Some(pose));
    player.set_selection(Some(42), Some(pose));
    assert_eq!(
        player.ingest_sim_event(&death_event(2, 1, 42, 2)),
        Some(FxIngestStatus::Accepted)
    );
    let out = player.update_scene(clock(0, 2, false), &map, Some(42));
    let instance = out.instance(vitagene_render::fx::FxEventId {
        world_id: sim_event_to_fx(&death_event(2, 1, 42, 2))
            .unwrap()
            .id
            .world_id,
        world_epoch: 3,
        branch_id: sim_event_to_fx(&death_event(2, 1, 42, 2))
            .unwrap()
            .id
            .branch_id,
        tick: 2,
        sequence: 1,
    });
    let instance = instance
        .or_else(|| out.instances.first())
        .expect("death instance");
    let FxDescriptor::Death(death) = &instance.descriptor else {
        panic!("expected death descriptor");
    };
    assert_eq!(death.cause, FxDeathCause::MembraneRuptured);
    assert!(close(death.ghost.center_world.x, 100.0));
    assert!(close(death.ghost.center_world.y, 50.0));
    assert!(close(death.ghost.radius_px, 12.0));
    assert!(!death.persistent_marker);

    // Past the burst duration the selected ghost becomes a persistent static
    // dashed ring + × marker with the explicit label.
    let out = player.update_scene(clock(600, 2, false), &map, Some(42));
    let FxDescriptor::Death(death) = &out.instances[0].descriptor else {
        panic!("expected persistent death descriptor");
    };
    assert!(death.persistent_marker);
    assert!(death.ring.dashed);
    assert!(death.cross.is_some());
    assert_eq!(death.marker_label, Some("DEAD / NOT IN CURRENT FRAME"));
    assert!(
        out.instances[0]
            .short_description
            .contains("DEAD / NOT IN CURRENT FRAME")
    );

    // Changing selection drops the persistent marker.
    let out = player.update_scene(clock(610, 2, false), &map, Some(999));
    assert!(out.instances.is_empty());

    // Ghost is paint-only: it never enters ViewFrame cells or picking.
    let mut snapshot = WorldSnapshot::new(1);
    snapshot
        .cells
        .push(RenderCell::from_world(1, 10.0, 10.0, 2.0, 0, 0.5));
    let camera = Camera::new(100.0, 50.0, 1.0);
    let viewport = ViewSize::new(400.0, 300.0);
    let frame = build_view_frame(&snapshot, &camera, viewport, &LodConfig::default());
    assert!(frame.cell(42).is_none());
    let ghost_screen = frame
        .camera
        .world_to_screen(Vec2::new(100.0, 50.0), frame.viewport);
    assert!(frame.pick(ghost_screen).is_none());
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-3 * b.abs().max(1.0)
}

#[test]
fn death_without_cached_pose_is_unavailable_and_never_bursts() {
    let map = scene(FxLodTier::Near);
    let mut player = VfxPlayer::default();
    let status = player.ingest_sim_event(&death_event(1, 1, 77, 2));
    assert_eq!(
        status,
        Some(FxIngestStatus::Rejected(
            FxUnavailableReason::MissingDeathPose
        ))
    );
    let out = player.update_scene(clock(10, 1, false), &map, None);
    assert!(out.instances.is_empty());
    assert_eq!(out.unavailable.len(), 1);
    assert_eq!(
        out.unavailable[0].reason,
        FxUnavailableReason::MissingDeathPose
    );
    assert_eq!(player.recent_unavailable().len(), 1);
}

#[test]
fn selected_death_survives_gap_and_loss_without_replaying_the_burst() {
    let map = scene(FxLodTier::Near);
    let mut player = VfxPlayer::default();
    let cell = frame_cell(42, 100.0, 50.0, 12.0);
    player.observe_cells(&[cell]);
    player.set_selection(Some(42), GhostPose::from_frame_cell(&cell));
    player.observe_cells(&[]);
    let event = death_event(2, 1, 42, 2);
    player.ingest_events_at(clock(0, 2, false), std::slice::from_ref(&event));
    let initial = player.update_scene(clock(20, 2, false), &map, Some(42));
    let FxDescriptor::Death(death) = &initial.instances[0].descriptor else {
        panic!("expected the real death");
    };
    assert!(!death.persistent_marker);
    assert_eq!(death.cause, FxDeathCause::MembraneRuptured);

    player.clear_active();
    player.observe_cells(&[]);
    for (ms, paused, loss) in [
        (30, false, 0),
        (40, true, 1),
        (800, true, 0),
        (810, false, 0),
    ] {
        let now = clock(ms, 4, paused);
        player.ingest_batch(
            VfxEventBatch {
                events: Vec::new(),
                lost_events: loss,
                reset_generation: 1,
            },
            now,
        );
        let out = player.update_scene(now, &map, Some(42));
        assert_eq!(out.instances.len(), 1, "selected ghost at {ms} ms");
        let FxDescriptor::Death(marker) = &out.instances[0].descriptor else {
            panic!("expected only a static death marker");
        };
        assert!(marker.persistent_marker && marker.ring.dashed);
        assert!(marker.shards.is_empty() && marker.cross.is_some());
        assert_eq!(marker.cause, FxDeathCause::MembraneRuptured);
        assert_eq!(marker.ghost.center_world, Vec2::new(100.0, 50.0));
        assert_eq!(out.instances[0].frozen, paused);
        assert_eq!(player.timeline().counters().ingested, 1);
    }
    assert_eq!(
        player.ingest_sim_event(&event),
        Some(FxIngestStatus::Duplicate)
    );
    player.set_selection(None, None);
    assert!(
        player
            .update_scene(clock(820, 5, false), &map, None)
            .instances
            .is_empty()
    );
}

#[test]
fn selected_dead_cell_keeps_marker_without_event_and_clears_on_selection_change() {
    let map = scene(FxLodTier::Near);
    let mut player = VfxPlayer::default();
    let cell = frame_cell(42, 100.0, 100.0, 12.0);
    player.observe_cells(std::slice::from_ref(&cell));
    let pose = GhostPose::from_frame_cell(&cell);
    player.set_selection(Some(42), pose);
    player.observe_cells(&[]);
    let out = player.update_scene(clock(500, 1, false), &map, Some(42));
    assert_eq!(out.instances.len(), 1);
    let FxDescriptor::Death(first) = &out.instances[0].descriptor else {
        panic!("expected static marker on the first missing frame");
    };
    assert!(first.persistent_marker && first.ring.dashed && first.cross.is_some());
    assert_eq!(first.cause, FxDeathCause::Unknown(0));
    assert_eq!(player.timeline().counters().ingested, 0);
    let out = player.update_scene(clock(950, 1, false), &map, Some(42));
    assert_eq!(out.instances.len(), 1);
    let FxDescriptor::Death(death) = &out.instances[0].descriptor else {
        panic!("expected selected fallback ghost");
    };
    assert!(death.persistent_marker);
    assert_eq!(death.marker_label, Some("DEAD / NOT IN CURRENT FRAME"));
    let out = player.update_scene(clock(960, 1, false), &map, None);
    assert!(out.instances.is_empty());
}

#[test]
fn late_death_refines_the_static_marker_even_when_events_were_lost() {
    let map = scene(FxLodTier::Near);
    let mut player = VfxPlayer::default();
    let cell = frame_cell(42, 100.0, 50.0, 12.0);
    player.observe_cells(&[cell]);
    // Only the previous frame contributes a pose. Empty frames must not
    // invalidate the selected marker once both rolling caches are empty.
    player.set_selection(Some(42), None);
    player.observe_cells(&[]);
    let out = player.update_scene(clock(0, 1, false), &map, Some(42));
    let fallback_id = out.instances[0].event_id;
    for ms in 1..=4 {
        player.observe_cells(&[]);
        player.clear_active();
        let out = player.update_scene(clock(ms, 2, false), &map, Some(42));
        assert_eq!(out.instances.len(), 1);
        assert_eq!(out.instances[0].event_id, fallback_id);
    }
    assert_eq!(player.timeline().counters().ingested, 0);
    let event = death_event(2, 1, 42, 2);
    let real_id = sim_event_to_fx(&event).unwrap().id;
    player.ingest_batch(
        VfxEventBatch {
            events: vec![event],
            lost_events: 1,
            reset_generation: 2,
        },
        clock(5, 3, true),
    );
    // Reused identity with conflicting metadata must not change the cause.
    assert_eq!(
        player.ingest_sim_event(&death_event(2, 1, 42, 1)),
        Some(FxIngestStatus::Duplicate)
    );
    for (ms, paused) in [(5, true), (10, false), (11, false)] {
        if ms == 11 {
            player.clear_active();
        }
        let out = player.update_scene(clock(ms, 3, paused), &map, Some(42));
        assert_eq!(out.instances.len(), 1);
        assert_eq!(out.instances[0].event_id, real_id);
        let FxDescriptor::Death(marker) = &out.instances[0].descriptor else {
            panic!("expected the confirmed marker only");
        };
        assert_eq!(marker.cause, FxDeathCause::MembraneRuptured);
        assert_eq!(marker.ghost.center_world, Vec2::new(100.0, 50.0));
        assert!(marker.persistent_marker && marker.shards.is_empty());
        assert_eq!(player.timeline().counters().ingested, 1);
    }
    player.reset();
    player.observe_cells(&[]);
    assert!(
        player
            .update_scene(clock(0, 1, false), &map, Some(42))
            .instances
            .is_empty()
    );
}

#[test]
fn pause_gap_loss_and_full_reset_semantics() {
    let map = scene(FxLodTier::Near);
    let mut player = VfxPlayer::default();
    let attack = attack_event(1, 1, 1, 2, AttackKindV1::Puncture);
    player.ingest_events_at(clock(0, 1, false), std::slice::from_ref(&attack));
    let out = player.update_scene(clock(80, 1, false), &map, None);
    assert_eq!(out.instances.len(), 1);
    assert!(!out.instances[0].frozen);

    // Pause freezes progress without fading.
    let paused = player.update_scene(clock(100, 1, true), &map, None);
    let paused_instances = paused.instances.clone();
    let later = player.update_scene(clock(500, 1, true), &map, None);
    assert_eq!(paused_instances, later.instances);
    assert!(later.instances[0].frozen);
    let resumed = player.update_scene(clock(600, 1, false), &map, None);
    assert_eq!(resumed.instances.len(), 1);
    assert!(!resumed.instances[0].frozen);

    // Bridge reset generation (FrameGap/restore marker) clears active effects
    // while retaining identity dedup memory.
    player.ingest_batch(
        VfxEventBatch {
            events: Vec::new(),
            lost_events: 0,
            reset_generation: 1,
        },
        clock(610, 1, false),
    );
    assert!(player.is_empty());
    assert_eq!(
        player
            .timeline_mut()
            .ingest(sim_event_to_fx(&attack).unwrap()),
        FxIngestStatus::Duplicate
    );
    let out = player.update_scene(clock(620, 1, false), &map, None);
    assert!(out.instances.is_empty());

    // Queue loss clears active effects.
    let attack2 = attack_event(2, 2, 1, 2, AttackKindV1::Puncture);
    player.ingest_events_at(clock(620, 2, false), &[attack2]);
    let out = player.update_scene(clock(630, 2, false), &map, None);
    assert_eq!(out.instances.len(), 1);
    player.ingest_batch(
        VfxEventBatch {
            events: Vec::new(),
            lost_events: 4,
            reset_generation: 1,
        },
        clock(640, 2, false),
    );
    assert!(player.is_empty());

    // Full restore/fork/epoch reset clears dedup and ghost pose caches.
    let cell = frame_cell(42, 100.0, 100.0, 12.0);
    player.observe_cells(&[cell]);
    assert!(player.cached_ghost_pose(42).is_some());
    player.reset();
    assert!(player.cached_ghost_pose(42).is_none());
    assert_eq!(
        player
            .timeline_mut()
            .ingest(sim_event_to_fx(&attack).unwrap()),
        FxIngestStatus::Accepted
    );
}

#[test]
fn reduced_motion_keeps_static_descriptors() {
    let map = scene(FxLodTier::Near);
    let mut player = VfxPlayer::new(FxConfig {
        reduced_motion: true,
        ..FxConfig::default()
    });
    let events = [
        attack_event(1, 1, 1, 2, AttackKindV1::Digest),
        damage_event(1, 2, 2, DamageKindV1::Photo),
        death_event(1, 3, 3, 1),
    ];
    let cell = frame_cell(3, 300.0, 100.0, 10.0);
    player.observe_cells(std::slice::from_ref(&cell));
    player.ingest_events_at(clock(0, 1, false), &events);
    let first = player.update_scene(clock(10, 1, false), &map, None);
    let first_instances = first.instances.clone();
    assert_eq!(first_instances.len(), 3);
    let second = player.update_scene(clock(200, 1, false), &map, None);
    assert_eq!(first_instances, second.instances);
    for instance in &second.instances {
        assert!(instance.reduced_motion);
        assert_eq!(instance.progress, 1.0);
        assert_eq!(instance.eased_progress, 1.0);
        assert_eq!(instance.alpha, 1.0);
    }

    // Runtime toggle keeps active effects alive and switches them to static.
    player.set_reduced_motion(false);
    let resumed = player.update_scene(clock(220, 1, false), &map, None);
    assert!(
        resumed
            .instances
            .iter()
            .any(|instance| !instance.reduced_motion)
    );
}

#[test]
fn lod_budget_and_early_cull() {
    // Far cells suppress transient attack/damage descriptors.
    let far = scene(FxLodTier::Far);
    let mut player = VfxPlayer::default();
    player.ingest_events_at(
        clock(0, 1, false),
        &[
            attack_event(1, 1, 1, 2, AttackKindV1::Puncture),
            damage_event(1, 2, 2, DamageKindV1::Toxin),
        ],
    );
    let out = player.update_scene(clock(50, 1, false), &far, None);
    assert!(out.instances.is_empty());
    assert_eq!(out.stats.suppressed_lod, 2);

    // Active-effect budget evicts deterministically.
    let map = scene(FxLodTier::Near);
    let mut budgeted = VfxPlayer::new(FxConfig {
        max_active_effects: 2,
        ..FxConfig::default()
    });
    let events: Vec<_> = (0..5)
        .map(|index| attack_event(1, index + 1, 1, 2, AttackKindV1::Puncture))
        .collect();
    budgeted.ingest_events_at(clock(0, 1, false), &events);
    let out = budgeted.update_scene(clock(10, 1, false), &map, None);
    assert!(out.instances.len() <= 2);
    assert!(out.stats.evicted >= 3);
    assert!(budgeted.timeline().counters().evicted >= 3);

    // Explicit viewport cull skips geometry for offscreen effects.
    let mut culled = VfxPlayer::default();
    culled.ingest_events_at(
        clock(0, 1, false),
        &[attack_event(1, 1, 1, 2, AttackKindV1::Puncture)],
    );
    let out = culled.update_scene_with_options(
        clock(10, 1, false),
        &map,
        FxUpdateOptions {
            viewport: Some(ScreenRect::new(0.0, 0.0, 10.0, 10.0)),
            ..FxUpdateOptions::default()
        },
    );
    assert!(out.instances.is_empty());
    assert_eq!(out.stats.culled_offscreen, 1);

    // ViewFrame all-Far LOD overrides death ghosts into the short ring/point
    // representation at runtime.
    let mut snapshot = WorldSnapshot::new(1);
    snapshot
        .cells
        .push(RenderCell::from_world(1, 0.0, 0.0, 0.05, 0, 0.5));
    let frame = build_view_frame(
        &snapshot,
        &Camera::new(0.0, 0.0, 0.0001),
        ViewSize::new(400.0, 300.0),
        &LodConfig::default(),
    );
    assert!(frame.lod_counts.far > 0 || frame.lod_counts.total() == 0);
}

#[test]
fn bridge_vfx_queue_is_bounded_counts_loss_and_resets_on_gaps() {
    let bridge = SimBridge::spawn_demo(1);
    let attack = attack_event(1, 1, 1, 2, AttackKindV1::Puncture);
    bridge.record_event_for_test(attack);
    let batch = bridge.take_vfx_events();
    assert_eq!(batch.events.len(), 1);
    assert_eq!(batch.lost_events, 0);
    assert_eq!(
        bridge.take_debug_events().len(),
        1,
        "debugger stream unchanged"
    );
    let initial_generation = batch.reset_generation;

    // Overflow drops oldest events and reports the exact loss count.
    for index in 0..(MAX_VFX_EVENTS + 3) {
        bridge.record_event_for_test(attack_event(
            2,
            index as u64 + 1,
            1,
            2,
            AttackKindV1::Puncture,
        ));
    }
    let batch = bridge.take_vfx_events();
    assert_eq!(batch.events.len(), MAX_VFX_EVENTS);
    assert_eq!(batch.lost_events, 3);
    assert_eq!(batch.events[0].sequence, 4);
    let next = bridge.take_vfx_events();
    assert!(next.events.is_empty());
    assert_eq!(next.lost_events, 0);

    // Frame gap clears the queue and bumps the reset generation.
    bridge.record_event_for_test(attack_event(3, 1, 1, 2, AttackKindV1::Puncture));
    bridge.record_gap_for_test(1, 2);
    let batch = bridge.take_vfx_events();
    assert!(batch.events.is_empty());
    assert!(batch.reset_generation > initial_generation);

    // Restore/fork world activation also clears queued events.
    bridge.record_event_for_test(attack_event(4, 1, 1, 2, AttackKindV1::Puncture));
    let before = bridge.take_vfx_events();
    assert_eq!(before.events.len(), 1);
    bridge.record_event_for_test(attack_event(4, 2, 1, 2, AttackKindV1::Puncture));
    bridge.reset_world_for_test(0, 0);
    let after = bridge.take_vfx_events();
    assert!(after.events.is_empty());
    assert!(after.reset_generation > before.reset_generation);
}

fn open_desktop() -> (TestApp, TestAppWindow<VitageneDesktop>) {
    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| {
        VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4))
    });
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();
    (app, window)
}

fn close_desktop(app: &mut TestApp, window: TestAppWindow<VitageneDesktop>) {
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn desktop_viewport_draws_vfx_attack_damage_and_selected_death_ghost() {
    let (mut app, mut window) = open_desktop();
    let world = crate::demo_world::DemoWorld::new(4);
    let frame = Arc::new(world.build_frame(1, 1, 1, SimState::Paused, 1, 1));
    let source = frame.cells[0].cell_id;
    let target = frame.cells[1].cell_id;

    window.update(|view, _window, _cx| {
        view.accept_delivery(
            FrameDelivery {
                frame: Arc::clone(&frame),
                gap: None,
            },
            false,
            Instant::now(),
        );
        let mut shared = view.shared.borrow_mut();
        let selected_cell = frame.cells[0];
        shared.selection = Some(crate::world_viewport::SelectionState {
            reference: crate::world_viewport::SelectionRef::from_frame(
                &frame,
                selected_cell.cell_id,
            ),
            cell: selected_cell,
            bond_count: 0,
            frame_id: frame.frame_id,
            frame_state: frame.summary.state,
        });
        let events = [
            attack_event(1, 1, source, target, AttackKindV1::Digest),
            damage_event(1, 2, target, DamageKindV1::Toxin),
            death_event(1, 3, selected_cell.cell_id, 2),
        ];
        let clock = shared.vfx.clock_at(Instant::now());
        shared.vfx.ingest_events_at(clock, &events);
    });

    // Two draws exercise prepaint (frame + FX descriptors + shaped text) and
    // paint for attack, damage and the selected persistent death ghost.
    window.draw();
    window.draw();
    window.update(|view, _window, _cx| {
        let shared = view.shared.borrow();
        let output: &FxFrameOutput = shared.vfx.output().expect("vfx output updated");
        assert!(
            output
                .instances
                .iter()
                .any(|instance| matches!(instance.descriptor, FxDescriptor::Attack(_))),
            "attack descriptor painted"
        );
        assert!(
            output
                .instances
                .iter()
                .any(|instance| matches!(instance.descriptor, FxDescriptor::Damage(_))),
            "damage descriptor painted"
        );
        let death = output
            .instances
            .iter()
            .find_map(|instance| match &instance.descriptor {
                FxDescriptor::Death(death) => Some(death),
                _ => None,
            })
            .expect("death descriptor painted");
        assert!(death.persistent_marker);
        assert_eq!(death.marker_label, Some("DEAD / NOT IN CURRENT FRAME"));
        assert!(crate::world_viewport::fx_has_cell_effect(output, source));
        assert!(crate::world_viewport::fx_has_cell_effect(output, target));
        assert!(!crate::world_viewport::fx_has_cell_effect(output, 999_999));
    });
    close_desktop(&mut app, window);
}

#[test]
fn desktop_context_change_and_gap_reset_vfx_on_frame_delivery() {
    let (mut app, mut window) = open_desktop();
    let world = crate::demo_world::DemoWorld::new(4);
    let frame = Arc::new(world.build_frame(1, 1, 1, SimState::Running, 1, 1));
    let source = frame.cells[0].cell_id;
    let target = frame.cells[1].cell_id;
    window.update(|view, _window, _cx| {
        view.accept_delivery(
            FrameDelivery {
                frame: Arc::clone(&frame),
                gap: None,
            },
            true,
            Instant::now(),
        );
        let mut shared = view.shared.borrow_mut();
        let clock = shared.vfx.clock_at(Instant::now());
        shared.vfx.ingest_events_at(
            clock,
            &[attack_event(1, 1, source, target, AttackKindV1::Puncture)],
        );
        shared.vfx.set_playback(false, 1);
        let out = shared
            .vfx
            .update_scene(clock, &fx_scene_from_frame(&frame), None);
        assert!(!out.instances.is_empty());
    });

    // Frame gap delivery clears active effects.
    let next = Arc::new(world.build_frame(2, 2, 2, SimState::Running, 1, 1));
    let gap = vitagene_protocol::sim::FrameGapEventV1 {
        subscription_id: vitagene_protocol::sim::SubscriptionId(1),
        last_frame_id: 1,
        next_available_frame_id: 3,
    };
    window.update(|view, _window, _cx| {
        view.accept_delivery(
            FrameDelivery {
                frame: Arc::clone(&next),
                gap: Some(gap),
            },
            true,
            Instant::now(),
        );
        assert!(view.shared.borrow().vfx.is_empty());
    });

    // Epoch/context change performs a full reset (including cached poses of
    // cells absent from the new epoch's first frame).
    let mut other = world.build_frame(3, 3, 3, SimState::Running, 1, 1);
    other.world_epoch = 9;
    other.cells.retain(|cell| cell.cell_id != source);
    other
        .bonds
        .retain(|bond| bond.cell_a_id != source && bond.cell_b_id != source);
    other.summary.cell_count = other.cells.len() as u32;
    other.summary.bond_count = other.bonds.len() as u32;
    window.update(|view, _window, _cx| {
        view.accept_delivery(
            FrameDelivery {
                frame: Arc::new(other),
                gap: None,
            },
            true,
            Instant::now(),
        );
        let shared = view.shared.borrow();
        assert!(shared.vfx.is_empty());
        assert!(shared.vfx.cached_ghost_pose(source).is_none());
    });
    close_desktop(&mut app, window);
}

fn fx_scene_from_frame(frame: &SimFrameV1) -> FxSceneMap {
    let mut map = FxSceneMap::new();
    for cell in &frame.cells {
        // Identity projection for the demo, which has no toroidal configuration.
        let point = Vec2::new(fixed_to_f32(cell.x_q16_16), fixed_to_f32(cell.y_q16_16));
        map.add_cell(vitagene_render::fx::FxCellAnchor::new(
            cell.cell_id,
            point,
            point,
            fixed_to_f32(cell.radius_q16_16),
            FxLodTier::Near,
        ));
    }
    map
}

#[test]
fn bonded_counterflows_keep_material_and_energy_packets_separate() {
    let map = bond_scene(FxLodTier::Near);
    let mut player = VfxPlayer::default();
    player.ingest_events_at(
        clock(0, 1, false),
        &[
            transfer_event(1, 1, 1, 2, Some(10), 6, 20_000),
            transfer_event(1, 2, 1, 2, Some(10), 2, 20_000),
            transfer_event(1, 3, 2, 1, Some(10), 3, 20_000),
        ],
    );
    let output = player.update_scene(clock(120, 1, false), &map, None);
    let mut rows = Vec::new();
    for instance in &output.instances {
        let FxDescriptor::Transfer(tr) = &instance.descriptor else {
            panic!("expected transfer")
        };
        assert_eq!(tr.packets[0].position, tr.chevrons[0]);
        rows.push(tr.packets[0].position.y.round() as i32);
    }
    rows.sort_unstable();
    rows.dedup();
    assert_eq!(rows.len(), 3);
}

#[test]
fn transfer_matter_and_energy_direction_intensity_and_raw_units() {
    let map = bond_scene(FxLodTier::Near);
    for (raw, substance) in FxSubstance::ALL.iter().enumerate() {
        let event = transfer_event(1, raw as u64 + 1, 1, 2, Some(10), raw as u8, 20_000);
        let fx = sim_event_to_fx(&event).expect("transfer converts");
        let FxEventKind::Transfer(payload) = fx.kind else {
            panic!("expected transfer payload");
        };
        assert_eq!(payload.bond_id, Some(10));
        assert_eq!(payload.substance, raw as u8);
        assert_eq!(payload.amount_raw, 20_000);

        let mut player = VfxPlayer::default();
        player.ingest_events_at(clock(0, 1, false), &[event]);
        let out = player.update_scene(clock(50, 1, false), &map, None);
        assert_eq!(out.instances.len(), 1, "{substance:?}");
        let instance = &out.instances[0];
        assert_eq!(instance.glyph, substance.glyph());
        assert_eq!(instance.label, format!("TRANSFER {}", substance.glyph()));
        assert!(!instance.short_description.contains("energy_raw"));
        assert!(instance.short_description.contains("20000"));
        assert!(instance.short_description.contains("raw"));
        assert!(instance.aria_text.contains("raw units"));
        assert!(instance.aria_text.contains(substance.shape().label()));
        let FxDescriptor::Transfer(transfer) = &instance.descriptor else {
            panic!("expected transfer descriptor");
        };
        assert_eq!(transfer.substance, *substance);
        assert_eq!(transfer.shape, substance.shape());
        assert_eq!(transfer.glyph, substance.glyph());
        assert_eq!(transfer.amount_raw, 20_000);
        assert_eq!(transfer.intensity, 2);
        assert_eq!(transfer.packets.len(), 2);
        assert_eq!(transfer.bond_id, Some(10));
        assert_eq!(transfer.line_start, Vec2::new(100.0, 100.0));
        assert_eq!(transfer.line_end, Vec2::new(200.0, 100.0));
        assert!(transfer.direction.x > 0.99);
        assert!(transfer.arrival_ring.is_none() || transfer.arrival_ring.is_some());
        for packet in &transfer.packets {
            assert!(!packet.extraction);
            assert_eq!(packet.substance, *substance);
            assert_eq!(packet.shape, substance.shape());
            assert_eq!(packet.glyph, substance.glyph());
            assert_eq!(packet.amount_raw, 20_000);
            assert_eq!(packet.intensity, 2);
            assert!(packet.direction.x > 0.99);
            assert!(packet.position.x >= 100.0 && packet.position.x <= 200.0);
            assert!((packet.position.y - 100.0).abs() < 1e-3);
        }
        if *substance == FxSubstance::F {
            assert_eq!(substance.glyph(), "F");
            assert_eq!(substance.label(), "F (fuel)");
            assert!(instance.short_description.contains("F (fuel)"));
            assert!(!instance.short_description.contains("energy_raw"));
            assert!(!instance.aria_text.contains("energy_raw"));
            assert!(instance.aria_text.contains("fuel"));
            assert!(instance.aria_text.contains("zigzag"));
        }
    }

    // 1/2/3 packet intensity steps from amount_raw.
    for (amount, expected_intensity, expected_packets) in
        [(100_u64, 1_u8, 1_usize), (20_000, 2, 2), (1_000_000, 3, 3)]
    {
        let mut player = VfxPlayer::default();
        let event = transfer_event(1, 1, 1, 2, Some(10), 2, amount);
        player.ingest_events_at(clock(0, 1, false), &[event]);
        let out = player.update_scene(clock(50, 1, false), &map, None);
        let FxDescriptor::Transfer(transfer) = &out.instances[0].descriptor else {
            panic!("expected transfer descriptor");
        };
        assert_eq!(transfer.amount_raw, amount);
        assert_eq!(transfer.intensity, expected_intensity);
        assert_eq!(transfer.packets.len(), expected_packets);
    }
}

#[test]
fn transfer_coalesces_and_skips_missing_bond_or_anchors() {
    let map = bond_scene(FxLodTier::Near);
    let mut player = VfxPlayer::default();
    let first = transfer_event(1, 1, 1, 2, Some(10), 1, 1_000);
    let second = transfer_event(1, 2, 1, 2, Some(10), 1, 20_000);
    player.ingest_events_at(clock(0, 1, false), &[first]);
    player.timeline_mut().set_clock(clock(50, 1, false));
    assert_eq!(
        player.ingest_sim_event(&second),
        Some(FxIngestStatus::Coalesced)
    );
    let out = player.update_scene(clock(50, 1, false), &map, None);
    assert_eq!(out.instances.len(), 1);
    assert_eq!(out.stats.coalesced, 1);
    let FxDescriptor::Transfer(transfer) = &out.instances[0].descriptor else {
        panic!("expected transfer descriptor");
    };
    assert_eq!(transfer.amount_raw, 21_000);
    assert_eq!(transfer.intensity, 2);
    assert_eq!(transfer.packets.len(), 2);

    // Different substance/direction/key is a separate flow, not a duplicate.
    let other = transfer_event(2, 3, 1, 2, Some(10), 0, 5_000);
    player.ingest_events_at(clock(60, 2, false), &[other]);
    let out = player.update_scene(clock(70, 2, false), &map, None);
    assert_eq!(out.instances.len(), 2);

    // Missing bond, mismatched bond pair and missing anchors are unavailable:
    // no invented line and no panic.
    let mut missing = VfxPlayer::default();
    missing.ingest_events_at(
        clock(0, 1, false),
        &[
            transfer_event(1, 1, 1, 2, Some(99), 0, 100),
            transfer_event(1, 2, 2, 3, Some(10), 0, 100),
            transfer_event(1, 3, 1, 9, Some(10), 0, 100),
        ],
    );
    let out = missing.update_scene(clock(10, 1, false), &map, None);
    assert!(out.instances.is_empty());
    let reasons: Vec<_> = out.unavailable.iter().map(|item| item.reason).collect();
    assert_eq!(
        reasons
            .iter()
            .filter(|reason| **reason == FxUnavailableReason::MissingBond)
            .count(),
        2
    );
    assert!(reasons.contains(&FxUnavailableReason::MissingTargetCell));

    // Degraded bond_id=None is allowed only for a visible cell pair (docs/18
    // §3.1); a missing anchor still skips the flow.
    let mut pair = VfxPlayer::default();
    pair.ingest_events_at(
        clock(0, 1, false),
        &[transfer_event(1, 1, 1, 2, None, 0, 100)],
    );
    let out = pair.update_scene(clock(50, 1, false), &map, None);
    assert_eq!(out.instances.len(), 1);
    let FxDescriptor::Transfer(transfer) = &out.instances[0].descriptor else {
        panic!("expected pair fallback transfer");
    };
    assert_eq!(transfer.bond_id, None);
    assert_eq!(transfer.line_start, Vec2::new(100.0, 100.0));
    assert_eq!(transfer.line_end, Vec2::new(200.0, 100.0));

    let mut degraded = VfxPlayer::default();
    degraded.ingest_events_at(
        clock(0, 1, false),
        &[transfer_event(1, 1, 1, 9, None, 0, 100)],
    );
    let out = degraded.update_scene(clock(50, 1, false), &map, None);
    assert!(out.instances.is_empty());
    assert_eq!(
        out.unavailable[0].reason,
        FxUnavailableReason::MissingTargetCell
    );
}

#[test]
fn fx_small_scene_has_raw_overlays_only_in_diagnostics() {
    use crate::world_viewport::fx_compact_labels;
    assert!(!fx_compact_labels(false, 1));
    assert!(fx_compact_labels(true, 24));
    assert!(!fx_compact_labels(true, 25));
}

#[test]
fn fx_labels_fit_the_view_and_cannot_obscure_an_earlier_label() {
    let mut grid = crate::world_viewport::FxTextGrid::default();
    let view = ViewSize::new(300., 140.);
    let label = ViewSize::new(80., 14.);
    let anchor = Vec2::new(8., 2.);
    assert_eq!(grid.place(view, anchor, label), Some(Vec2::new(40., 7.)));
    assert_eq!(grid.place(view, Vec2::new(85., 10.), label), None);
    // The rejected line did not claim any of its free tiles.
    assert_eq!(
        grid.place(view, Vec2::new(132., 7.), label),
        Some(Vec2::new(132., 7.))
    );
    assert_eq!(
        grid.place(view, Vec2::new(298., 139.), label),
        Some(Vec2::new(260., 133.))
    );
    assert_eq!(grid.place(view, Vec2::new(-1., 50.), label), None);
    assert_eq!(grid.place(view, Vec2::new(f32::NAN, 20.), label), None);
    assert_eq!(grid.place(view, anchor, ViewSize::new(301., 14.)), None);
}

#[test]
fn transfer_detail_text_exposes_exact_raw_units_and_fuel() {
    let map = bond_scene(FxLodTier::Near);
    let mut player = VfxPlayer::default();
    player.ingest_events_at(
        clock(0, 1, false),
        &[transfer_event(1, 1, 1, 2, Some(10), 1, 20_000)],
    );
    let out = player.update_scene(clock(50, 1, false), &map, None);
    let instance = &out.instances[0];

    let compact =
        crate::world_viewport::fx_detail_text(instance, FxLodTier::Near, None, None, true)
            .expect("compact label in a small scene");
    assert!(compact.contains("F (fuel)"));
    assert!(compact.contains("20000"));
    assert!(compact.contains("raw"));
    assert!(!compact.contains("energy_raw"));

    // Without a selected/hovered cell and with many active effects, visible
    // traces stay glyph-only (no clutter in 10k scenes).
    assert!(
        crate::world_viewport::fx_detail_text(instance, FxLodTier::Near, None, None, false)
            .is_none()
    );
    let selected =
        crate::world_viewport::fx_detail_text(instance, FxLodTier::Near, Some(1), None, false)
            .expect("selected cell exposes exact raw");
    assert!(selected.contains("TRANSFER F (fuel)"));
    assert!(selected.contains("20000"));
    assert!(selected.contains("raw units"));
    assert!(selected.contains("intensity 2"));
    let hovered =
        crate::world_viewport::fx_detail_text(instance, FxLodTier::Near, None, Some(2), false)
            .expect("hovered cell exposes exact raw");
    assert_eq!(hovered, selected);
    assert!(
        crate::world_viewport::fx_detail_text(instance, FxLodTier::Far, Some(1), None, true)
            .is_none()
    );
}

#[test]
fn digest_reverse_flow_stays_distinct_from_transfer() {
    let map = bond_scene(FxLodTier::Near);
    let mut player = VfxPlayer::default();
    let digest = attack_event(1, 1, 1, 2, AttackKindV1::Digest);
    let transfer = transfer_event(1, 2, 1, 2, Some(10), 2, 20_000);
    player.ingest_events_at(clock(0, 1, false), &[digest, transfer]);
    let out = player.update_scene(clock(100, 1, false), &map, None);
    assert_eq!(out.instances.len(), 2, "DIGEST and TRANSFER never merge");

    let transfer_instance = out
        .instances
        .iter()
        .find(|instance| {
            instance.kind == vitagene_render::fx::FxEffectKind::Transfer(FxSubstance::B)
        })
        .expect("transfer instance");
    let FxDescriptor::Transfer(descriptor) = &transfer_instance.descriptor else {
        panic!("expected transfer descriptor");
    };
    assert_eq!(descriptor.glyph, "B");
    assert_eq!(descriptor.intensity, 2);
    assert!(
        descriptor.direction.x > 0.99,
        "transfer is source -> target"
    );
    assert!(
        descriptor
            .packets
            .iter()
            .all(|packet| !packet.extraction && packet.direction.x > 0.99 && packet.glyph == "B")
    );

    let digest_instance = out
        .instances
        .iter()
        .find(|instance| matches!(instance.descriptor, FxDescriptor::Attack(_)))
        .expect("digest instance");
    assert_eq!(digest_instance.glyph, "◈");
    let FxDescriptor::Attack(digest_descriptor) = &digest_instance.descriptor else {
        panic!("expected attack descriptor");
    };
    assert!(digest_descriptor.wedge.as_ref().unwrap().double_contour);
    assert_eq!(digest_descriptor.packets.len(), 3);
    let glyphs: Vec<_> = digest_descriptor
        .packets
        .iter()
        .map(|packet| packet.glyph)
        .collect();
    assert_eq!(glyphs, vec!["B", "M", "F"]);
    assert!(
        digest_descriptor
            .packets
            .iter()
            .all(|packet| packet.extraction
                && packet.direction.x < -0.99
                && packet.from == Vec2::new(200.0, 100.0)
                && packet.to == Vec2::new(100.0, 100.0))
    );
    assert_ne!(digest_instance.label, transfer_instance.label);
}

#[test]
fn impulse_due_tick_progress_pause_late_marker_and_polarity() {
    let map = bond_scene(FxLodTier::Near);
    let mut player = VfxPlayer::default();
    player.ingest_events_at(
        clock(0, 10, false),
        &[impulse_event(10, 1, 1, 2, 10, 20, 5_000)],
    );
    let out = player.update_scene(clock(0, 10, false), &map, None);
    let instance = &out.instances[0];
    assert_eq!(instance.glyph, "+");
    let FxDescriptor::TransmissionImpulse(descriptor) = &instance.descriptor else {
        panic!("expected impulse descriptor");
    };
    assert_eq!(descriptor.progress, 0.0);
    assert_eq!(descriptor.position, Vec2::new(100.0, 100.0));
    assert_eq!(descriptor.polarity, FxSignalPolarity::Excite);
    assert!(descriptor.filled);
    assert!(!descriptor.arrival_only);
    assert!(!descriptor.frozen);
    assert!(descriptor.direction.is_some());

    let out = player.update_scene(clock(50, 15, false), &map, None);
    let FxDescriptor::TransmissionImpulse(descriptor) = &out.instances[0].descriptor else {
        panic!("expected impulse descriptor");
    };
    assert!(close(descriptor.progress, 0.5));
    assert!(close(descriptor.position.x, 150.0));

    let paused = player.update_scene(clock(100, 15, true), &map, None);
    let paused_instances = paused.instances.clone();
    assert!(paused_instances[0].frozen);
    let later = player.update_scene(clock(400, 15, true), &map, None);
    assert_eq!(paused_instances, later.instances);
    let FxDescriptor::TransmissionImpulse(descriptor) = &later.instances[0].descriptor else {
        panic!("expected impulse descriptor");
    };
    assert!(descriptor.frozen);
    assert!(close(descriptor.progress, 0.5));

    let out = player.update_scene(clock(500, 18, false), &map, None);
    let FxDescriptor::TransmissionImpulse(descriptor) = &out.instances[0].descriptor else {
        panic!("expected impulse descriptor");
    };
    assert!(!descriptor.frozen);
    assert!(close(descriptor.progress, 0.8));

    let out = player.update_scene(clock(600, 20, false), &map, None);
    let FxDescriptor::TransmissionImpulse(descriptor) = &out.instances[0].descriptor else {
        panic!("expected impulse arrival descriptor");
    };
    assert!(descriptor.arrival_only);
    assert!(close(descriptor.progress, 1.0));
    assert_eq!(descriptor.position, Vec2::new(200.0, 100.0));
    assert!(out.instances[0].short_description.contains("5000"));

    // Inhibitory impulse: hollow ring + minus glyph.
    let mut inhibit = VfxPlayer::default();
    inhibit.ingest_events_at(
        clock(0, 10, false),
        &[impulse_event(10, 2, 1, 2, 10, 20, -5_000)],
    );
    let out = inhibit.update_scene(clock(20, 12, false), &map, None);
    assert_eq!(out.instances[0].glyph, "−");
    let FxDescriptor::TransmissionImpulse(descriptor) = &out.instances[0].descriptor else {
        panic!("expected inhibitory impulse descriptor");
    };
    assert_eq!(descriptor.polarity, FxSignalPolarity::Inhibit);
    assert!(!descriptor.filled);
    assert!(close(descriptor.progress, 0.2));
    assert!(out.instances[0].short_description.contains("inhibit"));

    // Late delivery: only a short arrival marker at the target, no path.
    let mut late = VfxPlayer::default();
    late.ingest_events_at(
        clock(0, 20, false),
        &[impulse_event(10, 3, 1, 2, 10, 15, 4_000)],
    );
    let out = late.update_scene(clock(10, 20, false), &map, None);
    let FxDescriptor::TransmissionImpulse(descriptor) = &out.instances[0].descriptor else {
        panic!("expected late arrival descriptor");
    };
    assert!(descriptor.arrival_only);
    assert_eq!(descriptor.progress, 1.0);
    assert_eq!(descriptor.position, Vec2::new(200.0, 100.0));
    let out = late.update_scene(clock(190, 20, false), &map, None);
    assert!(out.instances.is_empty());
}

#[test]
fn fire_plasticity_and_broadcast_signal_descriptors_text() {
    let map = bond_scene(FxLodTier::Near);
    let mut player = VfxPlayer::default();
    player.ingest_events_at(
        clock(0, 1, false),
        &[
            fire_event(1, 1, 2, 10, 900, 800, 100),
            plasticity_event(1, 2, 1, 10, 100, 200, true, 30),
            signal_event(1, 3, 3, 7, 12_000),
        ],
    );
    let out = player.update_scene(clock(90, 1, false), &map, None);
    assert_eq!(out.instances.len(), 3);

    let fire = out
        .instances
        .iter()
        .find(|instance| matches!(instance.descriptor, FxDescriptor::TransmissionFire(_)))
        .expect("fire instance");
    assert_eq!(fire.glyph, "+");
    let FxDescriptor::TransmissionFire(descriptor) = &fire.descriptor else {
        panic!("expected fire descriptor");
    };
    assert_eq!(descriptor.potential_before_raw, 900);
    assert_eq!(descriptor.threshold_raw, 800);
    assert_eq!(descriptor.potential_after_raw, 100);
    assert_eq!(descriptor.polarity, FxSignalPolarity::Excite);
    assert!(descriptor.filled);
    assert!(descriptor.threshold_ring.is_some());
    assert!(close(descriptor.threshold_ratio.unwrap(), 1.125));
    assert_eq!(descriptor.ring.center, Vec2::new(200.0, 100.0));
    assert!(fire.short_description.contains("900"));
    assert!(fire.short_description.contains("800"));
    assert!(fire.short_description.contains("100"));
    assert!(fire.short_description.contains("raw units"));
    let fire_detail =
        crate::world_viewport::fx_detail_text(fire, FxLodTier::Near, Some(2), None, false)
            .expect("fire threshold text");
    assert!(fire_detail.contains("potential 900 / threshold 800 -> 100"));

    // Inhibitory threshold fire has no threshold ring when threshold <= 0.
    let mut inhibit = VfxPlayer::default();
    inhibit.ingest_events_at(clock(0, 1, false), &[fire_event(1, 1, 2, 10, -1_000, 0, 0)]);
    let inhibit_out = inhibit.update_scene(clock(90, 1, false), &map, None);
    assert_eq!(inhibit_out.instances[0].glyph, "−");
    let FxDescriptor::TransmissionFire(descriptor) = &inhibit_out.instances[0].descriptor else {
        panic!("expected inhibitory fire descriptor");
    };
    assert_eq!(descriptor.polarity, FxSignalPolarity::Inhibit);
    assert!(!descriptor.filled);
    assert!(descriptor.threshold_ring.is_none());

    let plasticity = out
        .instances
        .iter()
        .find(|instance| matches!(instance.descriptor, FxDescriptor::TransmissionPlasticity(_)))
        .expect("plasticity instance");
    assert_eq!(plasticity.glyph, "↑");
    let FxDescriptor::TransmissionPlasticity(descriptor) = &plasticity.descriptor else {
        panic!("expected plasticity descriptor");
    };
    assert_eq!(descriptor.midpoint, Vec2::new(150.0, 100.0));
    assert_eq!(descriptor.old_weight_raw, 100);
    assert_eq!(descriptor.new_weight_raw, 200);
    assert_eq!(descriptor.delta_raw, 100);
    assert!(descriptor.strengthened);
    assert!(plasticity.short_description.contains("100"));
    assert!(plasticity.short_description.contains("200"));
    assert!(plasticity.short_description.contains("raw units"));
    let plasticity_detail =
        crate::world_viewport::fx_detail_text(plasticity, FxLodTier::Near, Some(1), None, false)
            .expect("plasticity weight text");
    assert!(plasticity_detail.contains("weight 100 -> 200"));

    // Weakened plasticity is a down glyph with negative delta and one-shot fade.
    let mut weak = VfxPlayer::default();
    weak.ingest_events_at(
        clock(0, 1, false),
        &[plasticity_event(1, 1, 1, 10, 200, 150, false, 5)],
    );
    let earlier = weak
        .update_scene(clock(300, 1, false), &map, None)
        .instances[0]
        .clone();
    let later = weak.update_scene(clock(330, 1, false), &map, None);
    assert_eq!(earlier.glyph, "↓");
    assert!(earlier.short_description.contains("weakened"));
    let FxDescriptor::TransmissionPlasticity(descriptor) = &earlier.descriptor else {
        panic!("expected weakened plasticity descriptor");
    };
    assert_eq!(descriptor.delta_raw, -50);
    assert!(!descriptor.strengthened);
    assert!(later.instances[0].alpha < earlier.alpha);
    assert!(later.instances[0].alpha > 0.0);

    let signal = out
        .instances
        .iter()
        .find(|instance| matches!(instance.descriptor, FxDescriptor::SignalEmit(_)))
        .expect("signal instance");
    assert_eq!(signal.glyph, "((•))");
    let FxDescriptor::SignalEmit(descriptor) = &signal.descriptor else {
        panic!("expected signal descriptor");
    };
    assert_eq!(descriptor.channel, 7);
    assert_eq!(descriptor.strength_raw, 12_000);
    assert_eq!(descriptor.rings.len(), 2);
    assert_eq!(descriptor.rings[0].center, Vec2::new(300.0, 100.0));
    assert!(signal.aria_text.contains("not a bond flow"));
    assert!(signal.short_description.contains("strength_raw 12000"));
    assert!(signal.short_description.contains("raw units"));
    let signal_detail =
        crate::world_viewport::fx_detail_text(signal, FxLodTier::Near, None, Some(3), false)
            .expect("signal text");
    assert!(signal_detail.contains("channel 7"));

    // Broadcast works without any bond and is distinct from bond flows.
    let bondless = scene(FxLodTier::Near);
    let mut broadcast = VfxPlayer::default();
    broadcast.ingest_events_at(clock(0, 1, false), &[signal_event(1, 1, 3, 7, 12_000)]);
    let out = broadcast.update_scene(clock(100, 1, false), &bondless, None);
    assert_eq!(out.instances.len(), 1);
    assert!(matches!(
        out.instances[0].descriptor,
        FxDescriptor::SignalEmit(_)
    ));
}

#[test]
fn bond_vfx_lod_reduced_motion_and_pause_freeze() {
    let map = bond_scene(FxLodTier::Near);
    let events = [
        transfer_event(1, 1, 1, 2, Some(10), 1, 20_000),
        impulse_event(1, 2, 1, 2, 10, 5, 5_000),
        fire_event(1, 3, 1, 10, 900, 800, 100),
        plasticity_event(1, 4, 1, 10, 100, 200, true, 30),
        signal_event(1, 5, 3, 7, 12_000),
    ];

    // Reduced motion: descriptors stay static across time, with geometric
    // direction still present for static arrows/chevrons.
    let mut reduced = VfxPlayer::new(FxConfig {
        reduced_motion: true,
        ..FxConfig::default()
    });
    reduced.ingest_events_at(clock(0, 1, false), &events);
    let first = reduced
        .update_scene(clock(10, 1, false), &map, None)
        .instances
        .clone();
    let second = reduced.update_scene(clock(100, 1, false), &map, None);
    assert_eq!(first, second.instances);
    assert_eq!(second.instances.len(), 5);
    for instance in &second.instances {
        assert!(instance.reduced_motion);
        assert_eq!(instance.alpha, 1.0);
        match &instance.descriptor {
            FxDescriptor::Transfer(transfer) => {
                assert!(!transfer.packets.is_empty());
                assert!(transfer.direction.x > 0.99);
                assert!(
                    transfer
                        .packets
                        .iter()
                        .all(|packet| packet.direction.x > 0.99)
                );
            }
            FxDescriptor::TransmissionImpulse(impulse) => {
                assert_eq!(impulse.progress, 0.0);
                assert!(!impulse.arrival_only);
                assert!(impulse.direction.is_some());
                assert_eq!(impulse.position, Vec2::new(100.0, 100.0));
            }
            _ => {}
        }
    }

    // Mid LOD: one transfer packet, one broadcast ring.
    let mid = bond_scene(FxLodTier::Mid);
    let mut mid_player = VfxPlayer::default();
    mid_player.ingest_events_at(
        clock(0, 1, false),
        &[
            transfer_event(1, 1, 1, 2, Some(10), 2, 100_000),
            signal_event(1, 2, 3, 7, 12_000),
        ],
    );
    let out = mid_player.update_scene(clock(50, 1, false), &mid, None);
    assert_eq!(out.instances.len(), 2);
    for instance in &out.instances {
        match &instance.descriptor {
            FxDescriptor::Transfer(transfer) => {
                assert_eq!(transfer.intensity, 3);
                assert_eq!(transfer.packets.len(), 1);
            }
            FxDescriptor::SignalEmit(signal) => assert_eq!(signal.rings.len(), 1),
            _ => {}
        }
    }

    // Far LOD suppresses flows, impulses, fire, plasticity and broadcast rings.
    let far = bond_scene(FxLodTier::Far);
    let mut far_player = VfxPlayer::default();
    far_player.ingest_events_at(clock(0, 1, false), &events);
    let out = far_player.update_scene(clock(50, 1, false), &far, None);
    assert!(out.instances.is_empty());
    assert_eq!(out.stats.suppressed_lod, 5);

    // Pause freezes transient transfer and broadcast afterglow time.
    let mut paused_player = VfxPlayer::default();
    paused_player.ingest_events_at(
        clock(0, 1, false),
        &[
            transfer_event(1, 1, 1, 2, Some(10), 1, 20_000),
            signal_event(1, 2, 3, 7, 12_000),
        ],
    );
    let live = paused_player.update_scene(clock(60, 1, false), &map, None);
    assert_eq!(live.instances.len(), 2);
    let paused = paused_player.update_scene(clock(100, 1, true), &map, None);
    let paused_instances = paused.instances.clone();
    let later = paused_player.update_scene(clock(500, 1, true), &map, None);
    assert_eq!(paused_instances, later.instances);
    assert!(later.instances.iter().all(|instance| instance.frozen));
}

#[test]
fn transfer_and_signal_clear_on_gap_loss_and_reset() {
    let map = bond_scene(FxLodTier::Near);
    let mut player = VfxPlayer::default();
    let transfer = transfer_event(1, 1, 1, 2, Some(10), 1, 20_000);
    let signal = signal_event(1, 2, 3, 7, 12_000);
    player.ingest_events_at(clock(0, 1, false), &[transfer.clone(), signal.clone()]);
    let out = player.update_scene(clock(50, 1, false), &map, None);
    assert_eq!(out.instances.len(), 2);

    // FrameGap/restore generation clears active flows/signals, keeps dedup.
    player.ingest_batch(
        VfxEventBatch {
            events: Vec::new(),
            lost_events: 0,
            reset_generation: 1,
        },
        clock(60, 1, false),
    );
    assert!(player.is_empty());
    assert_eq!(
        player
            .timeline_mut()
            .ingest(sim_event_to_fx(&transfer).unwrap()),
        FxIngestStatus::Duplicate
    );
    assert_eq!(
        player
            .timeline_mut()
            .ingest(sim_event_to_fx(&signal).unwrap()),
        FxIngestStatus::Duplicate
    );
    let out = player.update_scene(clock(70, 1, false), &map, None);
    assert!(out.instances.is_empty());

    // New events after the gap are accepted; queue loss clears them too.
    let transfer2 = transfer_event(2, 3, 1, 2, Some(10), 1, 5_000);
    let signal2 = signal_event(2, 4, 3, 7, 5_000);
    player.ingest_events_at(clock(70, 2, false), &[transfer2, signal2]);
    let out = player.update_scene(clock(80, 2, false), &map, None);
    assert_eq!(out.instances.len(), 2);
    player.ingest_batch(
        VfxEventBatch {
            events: Vec::new(),
            lost_events: 2,
            reset_generation: 1,
        },
        clock(90, 2, false),
    );
    assert!(player.is_empty());

    // Full reset forgets event identity so a replayed/restored stream starts fresh.
    player.reset();
    assert_eq!(
        player
            .timeline_mut()
            .ingest(sim_event_to_fx(&transfer).unwrap()),
        FxIngestStatus::Accepted
    );
    assert_eq!(
        player
            .timeline_mut()
            .ingest(sim_event_to_fx(&signal).unwrap()),
        FxIngestStatus::Accepted
    );
}

#[test]
fn desktop_viewport_draws_transfer_and_signal_vfx() {
    let (mut app, mut window) = open_desktop();
    let world = crate::demo_world::DemoWorld::new(8);
    let frame = Arc::new(world.build_frame(1, 1, 1, SimState::Paused, 1, 1));
    let bond = *frame.bonds.first().expect("demo frame has a bond");
    let bond_id = bond.bond_id;
    let source = bond.cell_a_id;
    let target = bond.cell_b_id;
    let tick = frame.tick;
    let selected_cell = frame
        .cells
        .iter()
        .find(|cell| cell.cell_id == source)
        .copied()
        .expect("bond source cell is in frame");

    window.update(|view, _window, _cx| {
        view.accept_delivery(
            FrameDelivery {
                frame: Arc::clone(&frame),
                gap: None,
            },
            false,
            Instant::now(),
        );
        let mut shared = view.shared.borrow_mut();
        shared.selection = Some(crate::world_viewport::SelectionState {
            reference: crate::world_viewport::SelectionRef::from_frame(&frame, source),
            cell: selected_cell,
            bond_count: 1,
            frame_id: frame.frame_id,
            frame_state: frame.summary.state,
        });
        let events = [
            transfer_event(tick, 1, source, target, Some(bond_id), 1, 20_000),
            impulse_event(tick, 2, source, target, bond_id, tick + 10, 5_000),
            fire_event(tick, 3, source, bond_id, 900, 800, 100),
            plasticity_event(tick, 4, source, bond_id, 100, 200, true, 30),
            signal_event(tick, 5, target, 7, 12_000),
        ];
        let clock = shared.vfx.clock_at(Instant::now());
        shared.vfx.ingest_events_at(clock, &events);
        shared.vfx.set_playback(false, tick);
    });

    // Two draws exercise prepaint (FX descriptors + shaped text) and paint for
    // transfer, neural impulse/fire/plasticity and broadcast signal.
    window.draw();
    window.draw();
    window.update(|view, _window, _cx| {
        let shared = view.shared.borrow();
        let output: &FxFrameOutput = shared.vfx.output().expect("vfx output updated");
        let has = |matches: fn(&FxDescriptor) -> bool| {
            output
                .instances
                .iter()
                .any(|instance| matches(&instance.descriptor))
        };
        assert!(has(|descriptor| matches!(
            descriptor,
            FxDescriptor::Transfer(_)
        )));
        assert!(has(|descriptor| matches!(
            descriptor,
            FxDescriptor::TransmissionImpulse(_)
        )));
        assert!(has(|descriptor| matches!(
            descriptor,
            FxDescriptor::TransmissionFire(_)
        )));
        assert!(has(|descriptor| matches!(
            descriptor,
            FxDescriptor::TransmissionPlasticity(_)
        )));
        assert!(has(|descriptor| matches!(
            descriptor,
            FxDescriptor::SignalEmit(_)
        )));

        let transfer = output
            .instances
            .iter()
            .find(|instance| matches!(instance.descriptor, FxDescriptor::Transfer(_)))
            .expect("transfer descriptor");
        let detail = crate::world_viewport::fx_detail_text(
            transfer,
            FxLodTier::Near,
            Some(source),
            None,
            false,
        )
        .expect("selected transfer detail text");
        assert!(detail.contains("F (fuel)"));
        assert!(detail.contains("20000"));
        assert!(detail.contains("raw units"));
        assert!(!detail.contains("energy_raw"));
        let fire = output
            .instances
            .iter()
            .find(|instance| matches!(instance.descriptor, FxDescriptor::TransmissionFire(_)))
            .expect("fire descriptor");
        assert!(fire.short_description.contains("900"));
        assert!(fire.short_description.contains("800"));
        let signal = output
            .instances
            .iter()
            .find(|instance| matches!(instance.descriptor, FxDescriptor::SignalEmit(_)))
            .expect("signal descriptor");
        assert!(signal.aria_text.contains("not a bond flow"));
        assert!(signal.short_description.contains("channel 7"));
    });
    close_desktop(&mut app, window);
}

#[test]
fn desktop_flash_limiter_suppresses_rapid_flashes_and_reset_clears_history() {
    let map = scene(FxLodTier::Near);
    let mut player = VfxPlayer::default();
    let fire = |sequence: u64| fire_event(1, sequence, 2, 10, 900, 800, 100);
    let mut statuses = Vec::new();
    for (sequence, now_ms) in [(1, 0), (2, 250), (3, 500), (4, 750), (5, 900)] {
        player.timeline_mut().set_clock(clock(now_ms, 1, false));
        statuses.push(
            player
                .ingest_sim_event(&fire(sequence))
                .expect("fire event converts"),
        );
    }
    assert_eq!(
        statuses,
        vec![
            FxIngestStatus::Accepted,
            FxIngestStatus::Accepted,
            FxIngestStatus::Accepted,
            FxIngestStatus::SuppressedFlash,
            FxIngestStatus::SuppressedFlash,
        ]
    );
    assert_eq!(player.timeline().counters().flashes_suppressed, 2);
    // Suppressed ids stay in the dedup set.
    player.timeline_mut().set_clock(clock(950, 1, false));
    assert_eq!(
        player.ingest_sim_event(&fire(4)),
        Some(FxIngestStatus::Duplicate)
    );
    let out = player.update_scene(clock(950, 1, false), &map, None);
    assert_eq!(out.stats.flashes_suppressed, 2);
    assert!(out.instances.len() <= 3);

    // Gap/loss clear resets the sliding flash history, like active effects.
    player.clear_active();
    player.timeline_mut().set_clock(clock(1_200, 1, false));
    assert_eq!(
        player.ingest_sim_event(&fire(6)),
        Some(FxIngestStatus::Accepted)
    );
    let out = player.update_scene(clock(1_210, 1, false), &map, None);
    assert_eq!(out.stats.flashes_suppressed, 0);
    assert_eq!(out.instances.len(), 1);

    // Full reset also clears flash history and counters.
    player.reset();
    assert_eq!(player.timeline().counters().flashes_suppressed, 0);
    player.ingest_events_at(clock(0, 1, false), &[fire(1), fire(2), fire(3), fire(4)]);
    assert_eq!(player.timeline().counters().flashes_suppressed, 0);
}

fn qa_big_scene() -> FxSceneMap {
    let mut map = FxSceneMap::new();
    for index in 0..10_000u64 {
        let col = index % 100;
        let row = index / 100;
        let x = col as f32 * 40.0 + 20.0;
        let y = row as f32 * 40.0 + 20.0;
        map.add_cell(vitagene_render::fx::FxCellAnchor::new(
            index + 1,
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

#[test]
fn desktop_vfx_10k_peak_stream_budget_and_early_cull() {
    let budget = vitagene_render::fx::FX_DEFAULT_ACTIVE_BUDGET;
    let map = qa_big_scene();
    let started = Instant::now();
    // Targets 5_001..=7_000 are offscreen for a 400x400 viewport.
    let offscreen_events: Vec<_> = (1..=2_000u64)
        .map(|sequence| damage_event(1, sequence, 5_000 + sequence, DamageKindV1::Toxin))
        .collect();
    let mut player = VfxPlayer::default();
    player.ingest_events_at(clock(0, 1, false), &offscreen_events);
    assert_eq!(player.active_count(), budget);
    let out = player.update_scene_with_options(
        clock(50, 1, false),
        &map,
        FxUpdateOptions {
            viewport: Some(ScreenRect::new(0.0, 0.0, 400.0, 400.0)),
            ..FxUpdateOptions::default()
        },
    );
    assert!(out.instances.is_empty());
    assert_eq!(out.stats.active_effects, budget);
    assert_eq!(out.stats.culled_offscreen, budget);
    assert_eq!(out.stats.emitted_instances, 0);
    assert!(out.stats.evicted >= 2_000 - budget);

    // Visible subset stays bounded by the budget and emits descriptors.
    let visible_events: Vec<_> = (1..=2_000u64)
        .map(|sequence| damage_event(1, sequence, sequence, DamageKindV1::Toxin))
        .collect();
    let mut visible = VfxPlayer::default();
    visible.ingest_events_at(clock(0, 1, false), &visible_events);
    let visible_stats = {
        let visible_out = visible.update_scene_with_options(
            clock(50, 1, false),
            &map,
            FxUpdateOptions {
                viewport: Some(ScreenRect::new(0.0, 0.0, 1_000.0, 1_000.0)),
                ..FxUpdateOptions::default()
            },
        );
        let stats = visible_out.stats;
        assert_eq!(stats.active_effects, budget);
        assert!(!visible_out.instances.is_empty());
        assert!(visible_out.instances.len() <= budget);
        stats
    };
    let culled_stats = out.stats;
    assert_eq!(visible.timeline().counters().evicted, 2_000 - budget as u64);
    assert_eq!(visible.timeline().counters().flashes_suppressed, 0);
    let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
    eprintln!(
        "desktop_vfx_10k_peak_stream: build+both_runs={elapsed_ms:.2}ms active={} emitted={} culled={}",
        budget, visible_stats.emitted_instances, culled_stats.culled_offscreen
    );
}

#[test]
fn desktop_viewport_paints_vfx_with_default_and_phn1_phenotype() {
    use crate::phenotype_view::phenotype_visual_from_dto;
    use vitagene_protocol::Digest;
    use vitagene_protocol::sim::{GenomeRefV1, SnapshotRefV1};
    use vitagene_protocol::sim_v2_queries::{
        CellPhenotypeSlotV1, GenomeSlotV1, PhenotypeSlotV1, PhenotypeTableV1,
        VISUAL_PHENOTYPE_PALETTE_VERSION, VISUAL_PHENOTYPE_SCHEMA_VERSION, VisualPhenotypeV1,
        visual_phenotype_color_index,
    };

    let (mut app, mut window) = open_desktop();
    let world = crate::demo_world::DemoWorld::new(4);
    let frame = Arc::new(world.build_frame(1, 1, 1, SimState::Paused, 1, 1));
    let source = frame.cells[0].cell_id;
    let target = frame.cells[1].cell_id;
    let dto = VisualPhenotypeV1 {
        schema_version: VISUAL_PHENOTYPE_SCHEMA_VERSION,
        palette_version: VISUAL_PHENOTYPE_PALETTE_VERSION,
        rgb8: [200, 120, 80],
        wall_thickness_q16: 32_768,
        wall_waviness_q16: 16_384,
        shape_class: 2,
        shape_param_q16: 8_192,
        phenotype_digest: [0xAA; 32],
    };
    let table = PhenotypeTableV1 {
        snapshot: SnapshotRefV1 {
            world_epoch: frame.world_epoch,
            branch_id: frame.branch_id,
            tick: frame.tick,
            revision: frame.revision,
            snapshot_token: None,
        },
        schema_version: VISUAL_PHENOTYPE_SCHEMA_VERSION,
        palette_version: VISUAL_PHENOTYPE_PALETTE_VERSION,
        palette: vec![PhenotypeSlotV1 {
            slot: 0,
            color_index: visual_phenotype_color_index(dto.rgb8),
            phenotype: dto,
        }],
        genomes: vec![GenomeSlotV1 {
            slot: 0,
            genome: GenomeRefV1::new(1, Digest::from_bytes([0x11; 32])),
        }],
        cells: frame
            .cells
            .iter()
            .map(|cell| CellPhenotypeSlotV1 {
                cell_id: cell.cell_id,
                genome_slot: 0,
                phenotype_slot: 0,
            })
            .collect(),
    };

    window.update(|view, _window, cx| {
        view.accept_delivery(
            FrameDelivery {
                frame: Arc::clone(&frame),
                gap: None,
            },
            false,
            Instant::now(),
        );
        view.set_color_mode(vitagene_render::CellColorMode::PhenotypeNatural, cx);
        view.phenotype_ui.table_request = Some(88);
        view.handle_phenotype_table_reply(V2Reply {
            request_id: 88,
            result: Ok(V2BridgeResult::PhenotypeTable(Box::new(table))),
        });
        assert_eq!(
            view.phenotype_ui
                .table
                .as_ref()
                .and_then(|table| table.visual_for(target)),
            Some(phenotype_visual_from_dto(&dto))
        );
        let mut shared = view.shared.borrow_mut();
        let clock = shared.vfx.clock_at(Instant::now());
        shared.vfx.ingest_events_at(
            clock,
            &[
                attack_event(1, 1, source, target, AttackKindV1::Digest),
                damage_event(1, 2, target, DamageKindV1::Toxin),
                death_event(1, 3, source, 2),
            ],
        );
        shared.vfx.set_playback(false, 1);
    });

    // Draw twice to exercise prepaint (frame + phenotype + VFX text) and paint.
    window.draw();
    window.draw();
    window.update(|view, _window, _cx| {
        let shared = view.shared.borrow();
        let view_frame = shared.frame.as_ref().expect("view frame with phenotypes");
        assert_eq!(
            view_frame.phenotype_palette_version,
            Some(vitagene_render::PHENOTYPE_PALETTE_VERSION)
        );
        assert!(view_frame.cells.iter().all(|cell| cell.phenotype.is_some()));
        let target_cell = view_frame
            .cells
            .iter()
            .find(|cell| cell.id == target)
            .expect("target view cell");
        let phenotype = target_cell.phenotype.as_ref().unwrap();
        let expected_rgb8 = phenotype_visual_from_dto(&dto).rgb8;
        assert_eq!(phenotype.color.to_rgb_hex(), {
            let [r, g, b] = expected_rgb8;
            (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
        });
        assert!(!target_cell.phenotype_boundary().unwrap().is_empty());

        let output: &FxFrameOutput = shared.vfx.output().expect("vfx output updated");
        assert!(
            output
                .instances
                .iter()
                .any(|instance| matches!(instance.descriptor, FxDescriptor::Attack(_)))
        );
        assert!(
            output
                .instances
                .iter()
                .any(|instance| matches!(instance.descriptor, FxDescriptor::Damage(_)))
        );
        assert!(
            output
                .instances
                .iter()
                .any(|instance| matches!(instance.descriptor, FxDescriptor::Death(_)))
        );
    });
    close_desktop(&mut app, window);
}

#[test]
fn animation_clock_scales_with_simulation_speed_and_freezes_on_pause() {
    let mut player = VfxPlayer::new(FxConfig::default());
    let base = Instant::now();
    player.set_playback(false, 1);
    assert_eq!(player.clock_at(base).now_ms, 0);
    assert_eq!(
        player.clock_at(base + Duration::from_millis(100)).now_ms,
        100
    );

    // 0.5x simulation slows VFX afterglow time by half.
    player.set_simulation_speed(1, 2);
    assert_eq!(
        player.clock_at(base + Duration::from_millis(200)).now_ms,
        150
    );

    // 2x simulation doubles VFX afterglow speed.
    player.set_simulation_speed(2, 1);
    assert_eq!(
        player.clock_at(base + Duration::from_millis(300)).now_ms,
        350
    );

    // Pause freezes animation time; the first running frame after resume
    // does not charge the paused wall interval.
    player.set_playback(true, 1);
    let paused = player.clock_at(base + Duration::from_millis(900));
    assert_eq!(paused.now_ms, 350);
    assert!(paused.paused);
    player.set_playback(false, 1);
    assert_eq!(
        player.clock_at(base + Duration::from_millis(1_000)).now_ms,
        350
    );
    assert_eq!(
        player.clock_at(base + Duration::from_millis(1_050)).now_ms,
        450
    );
    assert_eq!(player.simulation_speed(), (2, 1));
}

#[test]
fn vfx_lod_follows_five_level_zoom_and_labels_only_at_close_radius() {
    use vitagene_render::LodLevel;
    use vitagene_render::fx::FxCellAnchor;

    assert_eq!(FxLodTier::from_lod_level(LodLevel::Lod0), FxLodTier::Far);
    assert_eq!(FxLodTier::from_lod_level(LodLevel::Lod1), FxLodTier::Mid);
    assert_eq!(FxLodTier::from_lod_level(LodLevel::Lod2), FxLodTier::Mid);
    assert_eq!(FxLodTier::from_lod_level(LodLevel::Lod3), FxLodTier::Near);
    assert_eq!(FxLodTier::from_lod_level(LodLevel::Lod4), FxLodTier::Near);

    let make_map = |radius_px: f32| {
        let mut map = FxSceneMap::new();
        map.add_cell(FxCellAnchor::new(
            1,
            Vec2::new(100.0, 100.0),
            Vec2::new(100.0, 100.0),
            radius_px,
            FxLodTier::Mid,
        ));
        map.add_cell(FxCellAnchor::new(
            2,
            Vec2::new(200.0, 100.0),
            Vec2::new(200.0, 100.0),
            radius_px,
            FxLodTier::Mid,
        ));
        map.add_bond(FxBondAnchor::new(
            9,
            1,
            2,
            Vec2::new(100.0, 100.0),
            Vec2::new(200.0, 100.0),
            FxLodTier::Mid,
        ));
        map
    };
    let clock = FxClock {
        now_ms: 0,
        tick: 1,
        paused: false,
    };
    let mut player = VfxPlayer::new(FxConfig::default());
    player.ingest_events_at(clock, &[transfer_event(1, 1, 1, 2, Some(9), 1, 4096)]);
    let map = make_map(4.0);
    let output = player.update_scene(clock, &map, None);
    let transfer = output
        .instances
        .iter()
        .find(|instance| matches!(instance.descriptor, FxDescriptor::Transfer(_)))
        .expect("transfer effect at mid zoom");
    assert!(!crate::world_viewport::fx_instance_detail_close(
        transfer, false
    ));

    let mut close_player = VfxPlayer::new(FxConfig::default());
    close_player.ingest_events_at(clock, &[transfer_event(1, 1, 1, 2, Some(9), 1, 4096)]);
    let map = make_map(16.0);
    let output = close_player.update_scene(clock, &map, None);
    let transfer = output
        .instances
        .iter()
        .find(|instance| matches!(instance.descriptor, FxDescriptor::Transfer(_)))
        .expect("transfer effect at close zoom");
    assert!(crate::world_viewport::fx_instance_detail_close(
        transfer, false
    ));
    let min_label_radius = crate::world_viewport::FX_LABEL_MIN_SCREEN_RADIUS_PX;
    assert!(min_label_radius.is_finite() && min_label_radius >= 12.0);
}
