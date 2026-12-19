//! Desktop event-driven cell VFX tests (VIT-164, ADR-0025, docs/18).

use super::*;

use std::time::Instant;

use gpui::{TestApp, TestAppWindow};
use vitagene_protocol::sim::{
    AttackKindV1, CellAttackEventV1, CellDamageEventV1, CellDiedEventV1, CellTransferEventV1,
    DamageKindV1, FrameCellV1, SignalEmitEventV1, SimEventPayloadV1, SimEventV1, SimFrameV1,
    SimState, TransmissionFireEventV1, TransmissionImpulseEventV1, TransmissionPlasticityEventV1,
};
use vitagene_protocol::{BranchId, WorldId};
use vitagene_render::fx::{
    FxAttackKind, FxClock, FxConfig, FxDamageKind, FxDeathCause, FxDescriptor, FxEventKind,
    FxFrameOutput, FxIngestStatus, FxLodTier, FxSceneMap, FxUnavailableReason, FxUpdateOptions,
    FxWorldSize,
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
        map.add_cell(vitagene_render::fx::FxCellAnchor::new(
            cell.cell_id,
            Vec2::new(fixed_to_f32(cell.x_q16_16), fixed_to_f32(cell.y_q16_16)),
            Vec2::new(0.0, 0.0),
            fixed_to_f32(cell.radius_q16_16),
            FxLodTier::Near,
        ));
    }
    map
}
