//! Descriptor-level tests for the headless, deterministic VFX model (VIT-163).

use vitagene_render::Camera;
use vitagene_render::fx::*;
use vitagene_render::math::{ScreenRect, Vec2, ViewSize};

fn clock(now_ms: u64, tick: u64, paused: bool) -> FxClock {
    FxClock {
        now_ms,
        tick,
        paused,
    }
}

fn event_id(tick: u64, sequence: u64) -> FxEventId {
    FxEventId::new(tick, sequence)
}

fn scene(tier: FxLodTier) -> FxSceneMap {
    let mut map = FxSceneMap::new();
    map.add_cell(FxCellAnchor::new(
        1,
        Vec2::new(100.0, 100.0),
        Vec2::new(100.0, 100.0),
        12.0,
        tier,
    ));
    map.add_cell(FxCellAnchor::new(
        2,
        Vec2::new(200.0, 100.0),
        Vec2::new(200.0, 100.0),
        14.0,
        tier,
    ));
    map.add_cell(FxCellAnchor::new(
        3,
        Vec2::new(300.0, 100.0),
        Vec2::new(300.0, 100.0),
        10.0,
        tier,
    ));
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

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-3 * b.abs().max(1.0)
}

fn assert_vec_finite(point: Vec2) {
    assert!(point.is_finite(), "point must be finite: {point:?}");
}

#[test]
fn timing_defaults_match_docs_ranges() {
    let style = FxStyle::default();
    assert_eq!(style, style.sanitized());
    assert!((70..=90).contains(&style.attack_spike_ms));
    assert!((180..=220).contains(&style.attack_ring_ms));
    assert_eq!(style.attack_fade_ms, 260);
    assert!((220..=300).contains(&style.digest_packet_ms));
    assert!((150..=200).contains(&style.damage_mitigated_ms));
    assert!((160..=220).contains(&style.damage_applied_ms));
    assert_eq!(style.damage_fade_ms, 280);
    assert!((350..=450).contains(&style.death_rupture_ms));
    assert!((300..=400).contains(&style.death_damage_ms));
    assert!((350..=450).contains(&style.death_quiet_ms));
    assert!((250..=350).contains(&style.death_neutral_ms));
    assert!((220..=320).contains(&style.transfer_packet_ms));
    assert!((150..=200).contains(&style.transfer_arrival_ms));
    assert!((150..=220).contains(&style.transmission_fire_ms));
    assert!((300..=450).contains(&style.signal_emit_ms));

    for group in [
        FxDeathGroup::Rupture,
        FxDeathGroup::DamageLimitToxin,
        FxDeathGroup::StarvationBiomass,
        FxDeathGroup::EnvironmentalUserCommand,
    ] {
        let duration = group.duration_ms();
        assert!((250..=450).contains(&duration));
    }

    for easing in [
        FxEasing::Linear,
        FxEasing::EaseOut,
        FxEasing::EaseIn,
        FxEasing::EaseInOut,
    ] {
        assert_eq!(easing.apply(0.0), 0.0);
        assert_eq!(easing.apply(1.0), 1.0);
        assert_eq!(easing.apply(f32::NAN), 0.0);
        assert_eq!(easing.apply(-1.0), 0.0);
        assert_eq!(easing.apply(2.0), 1.0);
    }
    assert!(FxEasing::EaseOut.apply(0.5) > 0.5);
    assert!(FxEasing::EaseIn.apply(0.5) < 0.5);
    assert_eq!(FxEasing::Linear.apply(0.25), 0.25);
}

#[test]
fn substance_shapes_glyphs_and_f_is_fuel_not_energy_raw() {
    let map = scene(FxLodTier::Near);
    let mut shapes = Vec::new();
    for (raw, substance) in FxSubstance::ALL.iter().enumerate() {
        let mut timeline = FxTimeline::new(FxConfig::default());
        timeline.set_clock(clock(0, 1, false));
        let id = event_id(1, raw as u64 + 1);
        let status = timeline.ingest(FxEvent::new(
            id,
            FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(10), raw as u8, 20_000)),
        ));
        assert_eq!(status, FxIngestStatus::Accepted);
        let out = timeline.update(clock(100, 1, false), &map, FxUpdateOptions::default());
        assert_eq!(out.instances.len(), 1);
        let instance = &out.instances[0];
        assert_eq!(
            instance.kind,
            FxEffectKind::Transfer(*substance),
            "{substance:?}"
        );
        assert_eq!(instance.glyph, substance.glyph());
        assert_eq!(instance.label, format!("TRANSFER {}", substance.glyph()));
        assert_eq!(instance.severity, FxSeverityBucket::Pronounced);
        assert!(!instance.short_description.contains("energy_raw"));
        assert!(!instance.aria_text.contains("energy_raw"));
        assert!(instance.short_description.contains("20000"));
        assert!(instance.short_description.contains("raw units"));
        assert!(instance.aria_text.contains("raw units"));
        let FxDescriptor::Transfer(transfer) = &instance.descriptor else {
            panic!("expected transfer descriptor");
        };
        assert_eq!(transfer.substance, *substance);
        assert_eq!(transfer.glyph, substance.glyph());
        assert_eq!(transfer.shape, substance.shape());
        assert_eq!(transfer.intensity, 2);
        assert_eq!(transfer.packets.len(), 2);
        assert_eq!(transfer.bond_id, Some(10));
        assert!(close(transfer.direction.x, 1.0));
        assert!(transfer.direction.y.abs() < 1e-4);
        assert_eq!(transfer.line_start, Vec2::new(100.0, 100.0));
        assert_eq!(transfer.line_end, Vec2::new(200.0, 100.0));
        assert_eq!(transfer.amount_raw, 20_000);
        for packet in &transfer.packets {
            assert!(!packet.extraction);
            assert_eq!(packet.substance, *substance);
            assert_eq!(packet.glyph, substance.glyph());
            assert_eq!(packet.shape, substance.shape());
            assert_eq!(packet.intensity, 2);
            assert!(packet.progress >= 0.0 && packet.progress <= 1.0);
            assert!(packet.position.x >= 100.0 && packet.position.x <= 200.0);
            assert!((packet.position.y - 100.0).abs() < 1e-3);
            assert!(!packet.position.x.is_nan());
        }
        if *substance == FxSubstance::F {
            assert_eq!(substance.glyph(), "F");
            assert_eq!(substance.label(), "F (fuel)");
            assert!(instance.short_description.contains("F (fuel)"));
            assert!(!instance.short_description.contains("energy_raw"));
            assert!(instance.aria_text.contains("fuel"));
            assert!(instance.aria_text.contains("zigzag"));
        }
        shapes.push(transfer.shape);
    }
    shapes.sort_by_key(|shape| shape.label());
    shapes.dedup();
    assert_eq!(shapes.len(), FxSubstance::ALL.len());
}

#[test]
fn transfer_intensity_steps_and_coalescence_window() {
    assert_eq!(transfer_intensity(0), 0);
    assert_eq!(transfer_intensity(1), 1);
    assert_eq!(
        transfer_intensity(u64::from(FX_SEVERITY_MILD_MAX_RAW as u32)),
        1
    );
    assert_eq!(transfer_intensity(FX_SEVERITY_MILD_MAX_RAW as u64 + 1), 2);
    assert_eq!(transfer_intensity(FX_SEVERITY_PRONOUNCED_MAX_RAW as u64), 2);
    assert_eq!(
        transfer_intensity(FX_SEVERITY_PRONOUNCED_MAX_RAW as u64 + 1),
        3
    );
    assert_eq!(transfer_intensity(u64::MAX), 3);

    let map = scene(FxLodTier::Near);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    let first = FxEvent::at(
        1,
        1,
        FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(10), 0, 1_000)),
    );
    assert_eq!(timeline.ingest(first.clone()), FxIngestStatus::Accepted);
    timeline.set_clock(clock(50, 1, false));
    let second = FxEvent::at(
        1,
        2,
        FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(10), 0, 20_000)),
    );
    assert_eq!(timeline.ingest(second), FxIngestStatus::Coalesced);
    assert_eq!(timeline.ingest(first), FxIngestStatus::Duplicate);
    assert_eq!(timeline.active_count(), 1);
    let out = timeline.update(clock(100, 1, false), &map, FxUpdateOptions::default());
    assert_eq!(out.instances.len(), 1);
    assert_eq!(out.stats.coalesced, 1);
    let FxDescriptor::Transfer(transfer) = &out.instances[0].descriptor else {
        panic!("expected transfer descriptor");
    };
    assert_eq!(transfer.amount_raw, 21_000);
    assert_eq!(transfer.intensity, 2);
    assert_eq!(transfer.packets.len(), 2);
    assert_eq!(timeline.counters().coalesced, 1);
    assert_eq!(timeline.counters().duplicates, 1);

    // Outside the ~100 ms window a second stream is kept separately.
    timeline.set_clock(clock(300, 1, false));
    let third = FxEvent::at(
        1,
        3,
        FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(10), 0, 5_000)),
    );
    assert_eq!(timeline.ingest(third), FxIngestStatus::Accepted);
    let out = timeline.update(clock(300, 1, false), &map, FxUpdateOptions::default());
    assert_eq!(out.instances.len(), 2);

    // One packet at Mild, three packets at Critical (Near LOD).
    let one = FxTransferEvent::new(1, 2, Some(10), 2, 100);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(1, 1, FxEventKind::Transfer(one)));
    let out = timeline.update(clock(40, 1, false), &map, FxUpdateOptions::default());
    let FxDescriptor::Transfer(transfer) = &out.instances[0].descriptor else {
        panic!("expected transfer descriptor");
    };
    assert_eq!(transfer.intensity, 1);
    assert_eq!(transfer.packets.len(), 1);

    let three = FxTransferEvent::new(1, 2, Some(10), 2, 1_000_000);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(1, 1, FxEventKind::Transfer(three)));
    let out = timeline.update(clock(40, 1, false), &map, FxUpdateOptions::default());
    let FxDescriptor::Transfer(transfer) = &out.instances[0].descriptor else {
        panic!("expected transfer descriptor");
    };
    assert_eq!(transfer.intensity, 3);
    assert_eq!(transfer.packets.len(), 3);
}

#[test]
fn damage_layers_severity_and_shapes() {
    assert_eq!(FxSeverityBucket::from_raw(-1), FxSeverityBucket::None);
    assert_eq!(FxSeverityBucket::from_raw(0), FxSeverityBucket::None);
    assert_eq!(FxSeverityBucket::from_raw(1), FxSeverityBucket::Mild);
    assert_eq!(
        FxSeverityBucket::from_raw(FX_SEVERITY_MILD_MAX_RAW),
        FxSeverityBucket::Mild
    );
    assert_eq!(
        FxSeverityBucket::from_raw(FX_SEVERITY_MILD_MAX_RAW + 1),
        FxSeverityBucket::Pronounced
    );
    assert_eq!(
        FxSeverityBucket::from_raw(FX_SEVERITY_PRONOUNCED_MAX_RAW),
        FxSeverityBucket::Pronounced
    );
    assert_eq!(
        FxSeverityBucket::from_raw(FX_SEVERITY_PRONOUNCED_MAX_RAW + 1),
        FxSeverityBucket::Critical
    );

    let map = scene(FxLodTier::Near);
    let damage = FxDamageEvent {
        target_cell: 1,
        kind: FxDamageKind::Toxin,
        requested_raw: 40_000,
        envelope_mitigated_raw: 10_000,
        pigment_mitigated_raw: 5_000,
        reinforcement_mitigated_raw: 0,
        applied_raw: 25_000,
    };
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(1, 1, FxEventKind::Damage(damage)));
    let out = timeline.update(clock(50, 1, false), &map, FxUpdateOptions::default());
    assert_eq!(out.instances.len(), 1);
    let instance = &out.instances[0];
    assert_eq!(instance.kind, FxEffectKind::Damage(FxDamageKind::Toxin));
    assert_eq!(instance.glyph, "☠");
    assert_eq!(instance.label, "Toxin");
    assert_eq!(instance.severity, FxSeverityBucket::Pronounced);
    let FxDescriptor::Damage(descriptor) = &instance.descriptor else {
        panic!("expected damage descriptor");
    };
    assert_eq!(descriptor.shape, FxDamageShape::ToxinDroplets);
    assert_eq!(descriptor.mitigated_raw, 15_000);
    assert_eq!(descriptor.applied_severity, FxSeverityBucket::Pronounced);
    assert_eq!(descriptor.mitigated_severity, FxSeverityBucket::Mild);
    let mitigated = descriptor.mitigated_arc.expect("outer mitigated arc");
    let applied = descriptor.applied_arc.expect("inner applied arc");
    assert!(mitigated.radius_px > applied.radius_px);
    assert_eq!(mitigated.color, FxPalette::v1().mitigated);
    assert_eq!(applied.color, FxPalette::v1().damage_toxin);
    assert!(applied.dashed);
    assert!(descriptor.droplets.len() >= 2 && descriptor.droplets.len() <= 3);
    assert!(descriptor.rays.is_empty());
    assert!(descriptor.wave.is_none());
    assert!(!instance.aria_text.is_empty());
    assert!(instance.aria_text.contains("envelope 10000"));
    assert!(instance.aria_text.contains("pigment 5000"));

    // Outer mitigated layer only.
    let outer_only = FxDamageEvent {
        target_cell: 1,
        kind: FxDamageKind::Other,
        requested_raw: 15_000,
        envelope_mitigated_raw: 15_000,
        pigment_mitigated_raw: 0,
        reinforcement_mitigated_raw: 0,
        applied_raw: 0,
    };
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(1, 1, FxEventKind::Damage(outer_only)));
    let out = timeline.update(clock(50, 1, false), &map, FxUpdateOptions::default());
    let FxDescriptor::Damage(descriptor) = &out.instances[0].descriptor else {
        panic!("expected damage descriptor");
    };
    assert!(descriptor.mitigated_arc.is_some());
    assert!(descriptor.applied_arc.is_none());
    assert_eq!(out.instances[0].severity, FxSeverityBucket::Mild);

    // Inner applied layer only.
    let inner_only = FxDamageEvent {
        target_cell: 1,
        kind: FxDamageKind::Photo,
        requested_raw: 25_000,
        envelope_mitigated_raw: 0,
        pigment_mitigated_raw: 0,
        reinforcement_mitigated_raw: 0,
        applied_raw: 25_000,
    };
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(1, 1, FxEventKind::Damage(inner_only)));
    let out = timeline.update(clock(50, 1, false), &map, FxUpdateOptions::default());
    let FxDescriptor::Damage(descriptor) = &out.instances[0].descriptor else {
        panic!("expected damage descriptor");
    };
    assert!(descriptor.mitigated_arc.is_none());
    assert!(descriptor.applied_arc.is_some());
    assert_eq!(descriptor.shape, FxDamageShape::PhotoRays);
    assert_eq!(out.instances[0].glyph, "☀");
    assert_eq!(descriptor.rays.len(), 6);

    // Thermal wave and Contact cross shapes.
    for (kind, expected_shape) in [
        (FxDamageKind::Thermal, FxDamageShape::ThermalWave),
        (FxDamageKind::Contact, FxDamageShape::Contact),
        (FxDamageKind::Other, FxDamageShape::NeutralRing),
    ] {
        let event = FxDamageEvent {
            target_cell: 1,
            kind,
            requested_raw: 10_000,
            applied_raw: 10_000,
            ..FxDamageEvent::default()
        };
        let mut timeline = FxTimeline::new(FxConfig::default());
        timeline.set_clock(clock(0, 1, false));
        timeline.ingest(FxEvent::at(1, 1, FxEventKind::Damage(event)));
        let out = timeline.update(clock(50, 1, false), &map, FxUpdateOptions::default());
        let FxDescriptor::Damage(descriptor) = &out.instances[0].descriptor else {
            panic!("expected damage descriptor");
        };
        assert_eq!(descriptor.shape, expected_shape);
        if kind == FxDamageKind::Thermal {
            assert!(descriptor.wave.is_some());
        }
        if matches!(kind, FxDamageKind::Contact | FxDamageKind::Other) {
            assert!(descriptor.cross.is_some());
        }
    }

    // No invented zero layer: both raw values zero is rejected/unavailable.
    let zero = FxDamageEvent {
        target_cell: 1,
        kind: FxDamageKind::Toxin,
        ..FxDamageEvent::default()
    };
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    assert_eq!(
        timeline.ingest(FxEvent::at(1, 1, FxEventKind::Damage(zero))),
        FxIngestStatus::Rejected(FxUnavailableReason::NoDamageLayers)
    );
    let out = timeline.update(clock(10, 1, false), &map, FxUpdateOptions::default());
    assert!(out.instances.is_empty());
    assert_eq!(out.unavailable.len(), 1);
    assert_eq!(
        out.unavailable[0].reason,
        FxUnavailableReason::NoDamageLayers
    );
}

#[test]
fn attack_puncture_digest_packets_and_rupture() {
    let map = scene(FxLodTier::Near);
    let puncture = FxAttackEvent {
        source_cell: 1,
        target_cell: 2,
        kind: FxAttackKind::Puncture,
        damage_applied_raw: 30_000,
        damage_mitigated_raw: 20_000,
        energy_received_raw: 0,
        biomass_raw: 0,
        membrane_raw: 0,
        ruptured: false,
    };
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(1, 1, FxEventKind::Attack(puncture.clone())));
    let out = timeline.update(clock(40, 1, false), &map, FxUpdateOptions::default());
    assert_eq!(out.instances.len(), 1);
    let instance = &out.instances[0];
    assert_eq!(instance.kind, FxEffectKind::Attack(FxAttackKind::Puncture));
    assert_eq!(instance.glyph, "✦");
    assert_eq!(instance.label, "PUNCTURE");
    assert_eq!(instance.severity, FxSeverityBucket::Pronounced);
    let FxDescriptor::Attack(descriptor) = &instance.descriptor else {
        panic!("expected attack descriptor");
    };
    assert!(descriptor.wedge.is_some());
    assert!(close(descriptor.contact_from.x, 112.0));
    assert!(close(descriptor.contact_from.y, 100.0));
    assert!(close(descriptor.contact_to.x, 186.0));
    assert!(close(descriptor.contact_to.y, 100.0));
    assert!(close(descriptor.contact_direction.x, 1.0));
    assert_eq!(descriptor.impact_ring.center, Vec2::new(200.0, 100.0));
    assert!(descriptor.notches.len() >= 3 && descriptor.notches.len() <= 4);
    assert!(descriptor.packets.is_empty());
    assert!(descriptor.mitigated_arc.is_some());
    assert_eq!(descriptor.applied_severity, FxSeverityBucket::Pronounced);
    assert_eq!(descriptor.mitigated_severity, FxSeverityBucket::Pronounced);
    assert!(!descriptor.ruptured);
    assert!(descriptor.rupture_shards.is_empty());

    // DIGEST emits reverse extraction packets only for nonzero B/M/F.
    let digest = FxAttackEvent {
        source_cell: 1,
        target_cell: 2,
        kind: FxAttackKind::Digest,
        damage_applied_raw: 50_000,
        damage_mitigated_raw: 0,
        energy_received_raw: 25_000,
        biomass_raw: 5_000,
        membrane_raw: 0,
        ruptured: false,
    };
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(1, 1, FxEventKind::Attack(digest.clone())));
    let out = timeline.update(clock(200, 1, false), &map, FxUpdateOptions::default());
    let instance = &out.instances[0];
    assert_eq!(instance.glyph, "◈");
    assert_eq!(instance.label, "DIGEST");
    assert_eq!(instance.severity, FxSeverityBucket::Critical);
    let FxDescriptor::Attack(descriptor) = &instance.descriptor else {
        panic!("expected attack descriptor");
    };
    assert_eq!(descriptor.packets.len(), 2);
    let glyphs: Vec<_> = descriptor.packets.iter().map(|p| p.glyph).collect();
    assert_eq!(glyphs, vec!["B", "F"]);
    for packet in &descriptor.packets {
        assert!(packet.extraction);
        assert_eq!(packet.from, Vec2::new(200.0, 100.0));
        assert_eq!(packet.to, Vec2::new(100.0, 100.0));
        assert!(close(packet.direction.x, -1.0));
        assert!(packet.position.x <= 200.0 && packet.position.x >= 100.0);
    }
    assert!(descriptor.mitigated_arc.is_none());

    // Zero resource amounts produce no packets at all.
    let empty_digest = FxAttackEvent {
        kind: FxAttackKind::Digest,
        source_cell: 1,
        target_cell: 2,
        damage_applied_raw: 10_000,
        ..FxAttackEvent::default()
    };
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(1, 1, FxEventKind::Attack(empty_digest)));
    let out = timeline.update(clock(200, 1, false), &map, FxUpdateOptions::default());
    let FxDescriptor::Attack(descriptor) = &out.instances[0].descriptor else {
        panic!("expected attack descriptor");
    };
    assert!(descriptor.packets.is_empty());

    // Mid LOD: no small notches, at most one digest packet.
    let mid = scene(FxLodTier::Mid);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(1, 1, FxEventKind::Attack(digest.clone())));
    let out = timeline.update(clock(200, 1, false), &mid, FxUpdateOptions::default());
    let FxDescriptor::Attack(descriptor) = &out.instances[0].descriptor else {
        panic!("expected attack descriptor");
    };
    assert!(descriptor.notches.is_empty());
    assert!(descriptor.packets.len() <= 1);
    assert_eq!(descriptor.packets[0].glyph, "B");

    // ruptured=true keeps 350–450 ms lifetime and deterministic 4–6 shards.
    let ruptured = FxAttackEvent {
        ruptured: true,
        ..puncture
    };
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(1, 1, FxEventKind::Attack(ruptured.clone())));
    let out = timeline.update(clock(250, 1, false), &map, FxUpdateOptions::default());
    assert_eq!(out.instances.len(), 1);
    let FxDescriptor::Attack(descriptor) = &out.instances[0].descriptor else {
        panic!("expected attack descriptor");
    };
    assert!(descriptor.ruptured);
    assert!((4..=6).contains(&descriptor.rupture_shards.len()));
    for shard in &descriptor.rupture_shards {
        assert!(close(
            shard.direction.x * shard.direction.x + shard.direction.y * shard.direction.y,
            1.0
        ));
    }
    let mut mid_rupture = FxTimeline::new(FxConfig::default());
    mid_rupture.set_clock(clock(0, 1, false));
    mid_rupture.ingest(FxEvent::at(1, 1, FxEventKind::Attack(ruptured)));
    let out = mid_rupture.update(clock(250, 1, false), &mid, FxUpdateOptions::default());
    let FxDescriptor::Attack(descriptor) = &out.instances[0].descriptor else {
        panic!("expected attack descriptor");
    };
    assert_eq!(descriptor.rupture_shards.len(), 3);

    // Far LOD suppresses attacks completely.
    let far = scene(FxLodTier::Far);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(1, 1, FxEventKind::Attack(puncture.clone())));
    let out = timeline.update(clock(40, 1, false), &far, FxUpdateOptions::default());
    assert!(out.instances.is_empty());
    assert_eq!(out.stats.suppressed_lod, 1);
}

#[test]
fn death_groups_ghosts_shards_and_selected_marker() {
    let map = scene(FxLodTier::Near);
    let expected_groups = [
        (FxDeathCause::MembraneRuptured, FxDeathGroup::Rupture),
        (
            FxDeathCause::DamageLimitExceeded,
            FxDeathGroup::DamageLimitToxin,
        ),
        (FxDeathCause::ToxinDamage, FxDeathGroup::DamageLimitToxin),
        (
            FxDeathCause::MaintenanceUnpaid,
            FxDeathGroup::StarvationBiomass,
        ),
        (
            FxDeathCause::BiomassCollapsed,
            FxDeathGroup::StarvationBiomass,
        ),
        (
            FxDeathCause::Environmental,
            FxDeathGroup::EnvironmentalUserCommand,
        ),
        (
            FxDeathCause::UserCommand,
            FxDeathGroup::EnvironmentalUserCommand,
        ),
    ];
    assert_eq!(FxDeathCause::ALL.len(), 7);
    for (index, (cause, expected_group)) in expected_groups.iter().enumerate() {
        assert_eq!(cause.group(), *expected_group);
        let mut timeline = FxTimeline::new(FxConfig::default());
        timeline.set_clock(clock(0, 1, false));
        let id = event_id(1, index as u64 + 1);
        timeline.ingest(FxEvent::new(
            id,
            FxEventKind::Death(FxDeathEvent::with_pose(77, *cause, 120.0, 130.0, 15.0)),
        ));
        let out = timeline.update(clock(100, 1, false), &map, FxUpdateOptions::default());
        assert_eq!(out.instances.len(), 1);
        let instance = &out.instances[0];
        assert_eq!(instance.kind, FxEffectKind::Death(*cause));
        assert_eq!(instance.label, cause.label());
        assert_eq!(instance.glyph, cause.glyph());
        let FxDescriptor::Death(descriptor) = &instance.descriptor else {
            panic!("expected death descriptor");
        };
        assert_eq!(descriptor.group, *expected_group);
        assert_eq!(descriptor.ghost.center_world, Vec2::new(120.0, 130.0));
        assert_eq!(descriptor.ghost.center_screen, Vec2::new(120.0, 130.0));
        assert!(descriptor.ghost.radius_px > 0.0 && descriptor.ghost.radius_px <= 15.0);
        assert_eq!(descriptor.cause, *cause);
    }

    // Rupture: deterministic 4–6 shards, Mid caps at 3, Far has none but keeps a ring.
    let rupture = FxEvent::at(
        1,
        1,
        FxEventKind::Death(FxDeathEvent::with_pose(
            9,
            FxDeathCause::MembraneRuptured,
            200.0,
            150.0,
            18.0,
        )),
    );
    let run = || {
        let mut timeline = FxTimeline::new(FxConfig::default());
        timeline.set_clock(clock(0, 1, false));
        timeline.ingest(rupture.clone());
        timeline.update(clock(180, 1, false), &map, FxUpdateOptions::default())
    };
    let first = run();
    let second = run();
    assert_eq!(first.instances, second.instances);
    let FxDescriptor::Death(descriptor) = &first.instances[0].descriptor else {
        panic!("expected death descriptor");
    };
    assert!((4..=6).contains(&descriptor.shards.len()));
    assert!(descriptor.cross.is_none());
    let mid = scene(FxLodTier::Mid);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(rupture.clone());
    let out = timeline.update(
        clock(180, 1, false),
        &mid,
        FxUpdateOptions {
            lod_override: Some(FxLodTier::Mid),
            ..FxUpdateOptions::default()
        },
    );
    let FxDescriptor::Death(descriptor) = &out.instances[0].descriptor else {
        panic!("expected death descriptor");
    };
    assert_eq!(descriptor.shards.len(), 3);
    let far = scene(FxLodTier::Far);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(rupture);
    let out = timeline.update(
        clock(180, 1, false),
        &far,
        FxUpdateOptions {
            lod_override: Some(FxLodTier::Far),
            ..FxUpdateOptions::default()
        },
    );
    assert_eq!(out.instances.len(), 1);
    let FxDescriptor::Death(descriptor) = &out.instances[0].descriptor else {
        panic!("expected death descriptor");
    };
    assert!(descriptor.shards.is_empty());
    assert!(descriptor.cross.is_none());
    assert!(descriptor.glyphs.is_empty());
    assert_eq!(descriptor.ring.center, Vec2::new(200.0, 150.0));

    // Toxin damage emits 2–3 evaporation strokes at Near only.
    let toxin = FxEvent::at(
        1,
        1,
        FxEventKind::Death(FxDeathEvent::with_pose(
            11,
            FxDeathCause::ToxinDamage,
            150.0,
            150.0,
            16.0,
        )),
    );
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(toxin.clone());
    let out = timeline.update(clock(100, 1, false), &map, FxUpdateOptions::default());
    let FxDescriptor::Death(descriptor) = &out.instances[0].descriptor else {
        panic!("expected death descriptor");
    };
    assert!(descriptor.evaporation_strokes.len() >= 2);
    assert!(descriptor.evaporation_strokes.len() <= 3);
    assert!(descriptor.cross.is_some());
    let mut mid_timeline = FxTimeline::new(FxConfig::default());
    mid_timeline.set_clock(clock(0, 1, false));
    mid_timeline.ingest(toxin);
    let out = mid_timeline.update(
        clock(100, 1, false),
        &mid,
        FxUpdateOptions {
            lod_override: Some(FxLodTier::Mid),
            ..FxUpdateOptions::default()
        },
    );
    let FxDescriptor::Death(descriptor) = &out.instances[0].descriptor else {
        panic!("expected death descriptor");
    };
    assert!(descriptor.evaporation_strokes.is_empty());

    // Selected death becomes a persistent static dashed ring + × marker.
    let selected = FxDeathEvent {
        selected: true,
        ..FxDeathEvent::with_pose(42, FxDeathCause::Environmental, 100.0, 100.0, 12.0)
    };
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(1, 1, FxEventKind::Death(selected)));
    let out = timeline.update(clock(500, 1, false), &map, FxUpdateOptions::default());
    assert_eq!(out.instances.len(), 1);
    let instance = &out.instances[0];
    assert!(
        instance
            .short_description
            .contains("DEAD / NOT IN CURRENT FRAME")
    );
    assert!(instance.aria_text.contains("DEAD / NOT IN CURRENT FRAME"));
    let FxDescriptor::Death(descriptor) = &instance.descriptor else {
        panic!("expected death descriptor");
    };
    assert!(descriptor.persistent_marker);
    assert!(descriptor.ring.dashed);
    assert!(descriptor.cross.is_some());
    assert!(descriptor.shards.is_empty());
    assert_eq!(descriptor.marker_label, Some("DEAD / NOT IN CURRENT FRAME"));
    // Selecting another cell drops the persistent ghost.
    let out = timeline.update(
        clock(510, 1, false),
        &map,
        FxUpdateOptions {
            selected_cell: Some(999),
            ..FxUpdateOptions::default()
        },
    );
    assert!(out.instances.is_empty());

    // Selection can also be supplied through update options.
    let unselected = FxEvent::at(
        1,
        1,
        FxEventKind::Death(FxDeathEvent::with_pose(
            43,
            FxDeathCause::UserCommand,
            100.0,
            100.0,
            12.0,
        )),
    );
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(unselected);
    let out = timeline.update(
        clock(500, 1, false),
        &map,
        FxUpdateOptions {
            selected_cell: Some(43),
            ..FxUpdateOptions::default()
        },
    );
    assert_eq!(out.instances.len(), 1);
    let FxDescriptor::Death(descriptor) = &out.instances[0].descriptor else {
        panic!("expected death descriptor");
    };
    assert!(descriptor.persistent_marker);

    // Missing pose is rejected without bursting.
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    assert_eq!(
        timeline.ingest(FxEvent::at(
            1,
            1,
            FxEventKind::Death(FxDeathEvent::without_pose(
                5,
                FxDeathCause::MembraneRuptured
            ))
        )),
        FxIngestStatus::Rejected(FxUnavailableReason::MissingDeathPose)
    );
    let out = timeline.update(clock(10, 1, false), &map, FxUpdateOptions::default());
    assert!(out.instances.is_empty());
    assert_eq!(out.unavailable.len(), 1);
    assert_eq!(
        out.unavailable[0].reason,
        FxUnavailableReason::MissingDeathPose
    );
}

#[test]
fn transmission_impulse_due_tick_progress_freeze_and_late_arrival() {
    let map = scene(FxLodTier::Near);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 10, false));
    let id = event_id(10, 1);
    let impulse = FxEvent::new(
        id,
        FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(1, 2, 10, 20, 5_000)),
    );
    assert_eq!(timeline.ingest(impulse), FxIngestStatus::Accepted);

    let out = timeline.update(clock(0, 10, false), &map, FxUpdateOptions::default());
    let instance = out.instance(id).expect("impulse instance");
    assert_eq!(instance.easing, FxEasing::Linear);
    assert_eq!(instance.glyph, "+");
    let FxDescriptor::TransmissionImpulse(descriptor) = &instance.descriptor else {
        panic!("expected impulse descriptor");
    };
    assert!(descriptor.progress.abs() < 1e-6);
    assert_eq!(descriptor.position, Vec2::new(100.0, 100.0));
    assert_eq!(descriptor.polarity, FxSignalPolarity::Excite);
    assert!(descriptor.filled);
    assert!(!descriptor.frozen);
    assert_eq!(descriptor.due_tick, 20);
    assert_eq!(descriptor.source_tick, 10);

    let out = timeline.update(clock(50, 15, false), &map, FxUpdateOptions::default());
    let FxDescriptor::TransmissionImpulse(descriptor) = &out.instances[0].descriptor else {
        panic!("expected impulse descriptor");
    };
    assert!(close(descriptor.progress, 0.5));
    assert!(close(descriptor.position.x, 150.0));

    // Pause freezes both UI time and tick progress.
    let out = timeline.update(clock(100, 15, true), &map, FxUpdateOptions::default());
    let FxDescriptor::TransmissionImpulse(descriptor) = &out.instances[0].descriptor else {
        panic!("expected impulse descriptor");
    };
    assert!(descriptor.frozen);
    assert!(close(descriptor.progress, 0.5));
    assert!(close(descriptor.position.x, 150.0));

    let out = timeline.update(clock(400, 19, true), &map, FxUpdateOptions::default());
    let FxDescriptor::TransmissionImpulse(descriptor) = &out.instances[0].descriptor else {
        panic!("expected impulse descriptor");
    };
    assert!(descriptor.frozen);
    assert!(close(descriptor.progress, 0.5));
    assert!(close(descriptor.position.x, 150.0));

    // Resume: paused interval is removed; progress advances with simulation tick.
    let out = timeline.update(clock(500, 18, false), &map, FxUpdateOptions::default());
    let FxDescriptor::TransmissionImpulse(descriptor) = &out.instances[0].descriptor else {
        panic!("expected impulse descriptor");
    };
    assert!(!descriptor.frozen);
    assert!(close(descriptor.progress, 0.8));

    let out = timeline.update(clock(600, 20, false), &map, FxUpdateOptions::default());
    let FxDescriptor::TransmissionImpulse(descriptor) = &out.instances[0].descriptor else {
        panic!("expected impulse descriptor");
    };
    assert!(descriptor.arrival_only);
    assert!(close(descriptor.progress, 1.0));
    assert_eq!(descriptor.position, Vec2::new(200.0, 100.0));
    assert_eq!(descriptor.direction, Some(Vec2::new(1.0, 0.0)));

    // Arrival marker fades/expires after its 150–220 ms afterglow.
    let out = timeline.update(clock(700, 20, false), &map, FxUpdateOptions::default());
    assert_eq!(out.instances.len(), 1);
    assert!(close(out.instances[0].alpha, 1.0 - 100.0 / 180.0));
    let out = timeline.update(clock(780, 20, false), &map, FxUpdateOptions::default());
    assert!(out.instances.is_empty());

    // Negative amplitude is an inhibitory hollow minus marker.
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 10, false));
    let inhibit = FxEvent::at(
        10,
        2,
        FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(1, 2, 10, 20, -5_000)),
    );
    timeline.ingest(inhibit);
    let out = timeline.update(clock(20, 12, false), &map, FxUpdateOptions::default());
    let instance = &out.instances[0];
    assert_eq!(instance.glyph, "−");
    let FxDescriptor::TransmissionImpulse(descriptor) = &instance.descriptor else {
        panic!("expected impulse descriptor");
    };
    assert_eq!(descriptor.polarity, FxSignalPolarity::Inhibit);
    assert!(!descriptor.filled);

    // Late delivery (due_tick already passed) shows only a target marker.
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 20, false));
    let late_id = event_id(10, 3);
    timeline.ingest(FxEvent::new(
        late_id,
        FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(1, 2, 10, 15, 4_000)),
    ));
    let out = timeline.update(clock(10, 20, false), &map, FxUpdateOptions::default());
    let instance = out.instance(late_id).expect("late arrival marker");
    let FxDescriptor::TransmissionImpulse(descriptor) = &instance.descriptor else {
        panic!("expected impulse descriptor");
    };
    assert!(descriptor.arrival_only);
    assert_eq!(descriptor.progress, 1.0);
    assert_eq!(descriptor.position, Vec2::new(200.0, 100.0));
    let out = timeline.update(clock(100, 20, false), &map, FxUpdateOptions::default());
    assert_eq!(out.instances.len(), 1);
    let out = timeline.update(clock(190, 20, false), &map, FxUpdateOptions::default());
    assert!(out.instances.is_empty());

    // Coalescence key: one impulse per (bond_id, direction, due_tick).
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 10, false));
    assert_eq!(
        timeline.ingest(FxEvent::at(
            10,
            1,
            FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(1, 2, 10, 20, 5_000))
        )),
        FxIngestStatus::Accepted
    );
    assert_eq!(
        timeline.ingest(FxEvent::at(
            10,
            2,
            FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(1, 2, 10, 20, 9_000))
        )),
        FxIngestStatus::Coalesced
    );
    let out = timeline.update(clock(50, 15, false), &map, FxUpdateOptions::default());
    assert_eq!(out.instances.len(), 1);
    assert_eq!(out.stats.coalesced, 1);
    let FxDescriptor::TransmissionImpulse(descriptor) = &out.instances[0].descriptor else {
        panic!("expected impulse descriptor");
    };
    assert_eq!(descriptor.amplitude_raw, 5_000);
    assert!(out.instances[0].short_description.contains("5000"));
    assert!(out.instances[0].short_description.contains("raw units"));
}

#[test]
fn transfer_bond_pair_rules_and_missing_anchor_fallback() {
    let map = scene(FxLodTier::Near);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    // Bond 10 connects cells 1-2, not 2-3: reject instead of drawing a
    // misleading line along an unrelated existing bond.
    timeline.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::Transfer(FxTransferEvent::new(2, 3, Some(10), 0, 100)),
    ));
    // Without bond_id, a visible cell pair is the documented degraded fallback.
    let pair_id = event_id(1, 2);
    timeline.ingest(FxEvent::new(
        pair_id,
        FxEventKind::Transfer(FxTransferEvent::new(1, 2, None, 0, 100)),
    ));
    let out = timeline.update(clock(50, 1, false), &map, FxUpdateOptions::default());
    assert_eq!(out.instances.len(), 1);
    assert_eq!(out.unavailable.len(), 1);
    assert_eq!(out.unavailable[0].reason, FxUnavailableReason::MissingBond);
    let FxDescriptor::Transfer(descriptor) = &out.instances[0].descriptor else {
        panic!("expected pair fallback transfer");
    };
    assert_eq!(descriptor.bond_id, None);
    assert_eq!(descriptor.line_start, Vec2::new(100.0, 100.0));
    assert_eq!(descriptor.line_end, Vec2::new(200.0, 100.0));
    assert!(out.instances[0].aria_text.contains("bond_id unavailable"));

    // Degraded bond_id=None with a missing cell still yields Unavailable and no
    // invented line.
    let mut missing = FxTimeline::new(FxConfig::default());
    missing.set_clock(clock(0, 1, false));
    missing.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::Transfer(FxTransferEvent::new(1, 9, None, 0, 100)),
    ));
    let out = missing.update(clock(50, 1, false), &map, FxUpdateOptions::default());
    assert!(out.instances.is_empty());
    assert_eq!(
        out.unavailable[0].reason,
        FxUnavailableReason::MissingTargetCell
    );
}

#[test]
fn fire_plasticity_and_broadcast_signal() {
    let map = scene(FxLodTier::Near);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::TransmissionFire(FxTransmissionFireEvent::new(2, 10, 1_000, 800, -50)),
    ));
    let out = timeline.update(clock(90, 1, false), &map, FxUpdateOptions::default());
    let instance = &out.instances[0];
    assert_eq!(instance.kind, FxEffectKind::TransmissionFire);
    assert_eq!(instance.glyph, "+");
    let FxDescriptor::TransmissionFire(descriptor) = &instance.descriptor else {
        panic!("expected fire descriptor");
    };
    assert_eq!(descriptor.polarity, FxSignalPolarity::Excite);
    assert!(descriptor.filled);
    assert!(close(descriptor.threshold_ratio.unwrap(), 1.25));
    assert!(descriptor.threshold_ring.is_some());
    assert!(close(descriptor.ring.alpha, 0.5));
    assert!(descriptor.ring.radius_px > descriptor.cell.radius_px);

    let mut issuer = FxTimeline::new(FxConfig::default());
    issuer.set_clock(clock(0, 1, false));
    issuer.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::TransmissionFire(FxTransmissionFireEvent::new(2, 10, -1_000, 0, 0)),
    ));
    let out = issuer.update(clock(90, 1, false), &map, FxUpdateOptions::default());
    let instance = &out.instances[0];
    assert_eq!(instance.glyph, "−");
    let FxDescriptor::TransmissionFire(descriptor) = &instance.descriptor else {
        panic!("expected fire descriptor");
    };
    assert_eq!(descriptor.polarity, FxSignalPolarity::Inhibit);
    assert!(!descriptor.filled);
    assert!(descriptor.threshold_ratio.is_none());
    assert!(descriptor.threshold_ring.is_none());

    // Plasticity glyph at bond midpoint.
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::TransmissionPlasticity(FxTransmissionPlasticityEvent::new(
            1, 10, 100, 200, true, 10,
        )),
    ));
    let out = timeline.update(clock(100, 1, false), &map, FxUpdateOptions::default());
    let instance = &out.instances[0];
    assert_eq!(instance.kind, FxEffectKind::TransmissionPlasticity);
    assert_eq!(instance.glyph, "↑");
    assert_eq!(instance.label, "Plasticity ↑");
    let FxDescriptor::TransmissionPlasticity(descriptor) = &instance.descriptor else {
        panic!("expected plasticity descriptor");
    };
    assert_eq!(descriptor.midpoint, Vec2::new(150.0, 100.0));
    assert!(close(descriptor.direction.x, 1.0));
    assert_eq!(descriptor.delta_raw, 100);
    assert!(descriptor.strengthened);
    assert_eq!(descriptor.color, FxPalette::v1().plasticity_up);

    let mut weak = FxTimeline::new(FxConfig::default());
    weak.set_clock(clock(0, 1, false));
    weak.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::TransmissionPlasticity(FxTransmissionPlasticityEvent::new(
            1, 10, 200, 150, false, 5,
        )),
    ));
    let out = weak.update(clock(100, 1, false), &map, FxUpdateOptions::default());
    let instance = &out.instances[0];
    assert_eq!(instance.glyph, "↓");
    let FxDescriptor::TransmissionPlasticity(descriptor) = &instance.descriptor else {
        panic!("expected plasticity descriptor");
    };
    assert_eq!(descriptor.delta_raw, -50);
    assert_eq!(descriptor.color, FxPalette::v1().plasticity_down);

    // Broadcast SignalEmit does not need a bond; Near has two rings, Mid one.
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::SignalEmit(FxSignalEmitEvent::new(3, 7, 12_000)),
    ));
    let out = timeline.update(clock(100, 1, false), &map, FxUpdateOptions::default());
    let instance = &out.instances[0];
    assert_eq!(instance.kind, FxEffectKind::SignalEmit);
    assert!(instance.aria_text.contains("not a bond flow"));
    assert!(instance.aria_text.contains("channel 7"));
    let FxDescriptor::SignalEmit(descriptor) = &instance.descriptor else {
        panic!("expected signal descriptor");
    };
    assert_eq!(descriptor.channel, 7);
    assert_eq!(descriptor.strength_raw, 12_000);
    assert_eq!(descriptor.rings.len(), 2);
    assert_eq!(descriptor.rings[0].center, Vec2::new(300.0, 100.0));

    let mid = scene(FxLodTier::Mid);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::SignalEmit(FxSignalEmitEvent::new(3, 7, 12_000)),
    ));
    let out = timeline.update(clock(100, 1, false), &mid, FxUpdateOptions::default());
    let FxDescriptor::SignalEmit(descriptor) = &out.instances[0].descriptor else {
        panic!("expected signal descriptor");
    };
    assert_eq!(descriptor.rings.len(), 1);

    // Far suppresses flows/particles (including broadcast rings).
    let far = scene(FxLodTier::Far);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::SignalEmit(FxSignalEmitEvent::new(3, 7, 12_000)),
    ));
    let out = timeline.update(clock(100, 1, false), &far, FxUpdateOptions::default());
    assert!(out.instances.is_empty());
    assert_eq!(out.stats.suppressed_lod, 1);
}

#[test]
fn toroidal_wrap_shortest_contact_vector() {
    let world = FxWorldSize::new(100.0, 100.0);
    let delta = toroidal_wrap_delta(Vec2::new(95.0, 50.0), Vec2::new(5.0, 50.0), world).unwrap();
    assert!(close(delta.x, 10.0));
    assert!(delta.y.abs() < 1e-4);
    let unit = toroidal_contact_vector(Vec2::new(95.0, 50.0), Vec2::new(5.0, 50.0), world).unwrap();
    assert!(close(unit.x, 1.0));
    assert!(
        toroidal_wrap_delta(
            Vec2::new(0.0, 0.0),
            Vec2::new(1.0, 0.0),
            FxWorldSize::new(0.0, 100.0)
        )
        .is_none()
    );
    assert!(toroidal_wrap_delta(Vec2::new(f32::NAN, 0.0), Vec2::new(1.0, 0.0), world).is_none());
    assert!(toroidal_contact_vector(Vec2::new(50.0, 50.0), Vec2::new(50.0, 50.0), world).is_none());

    let mut wrapped = FxSceneMap::new().with_world_size(world);
    wrapped.add_cell(FxCellAnchor::new(
        1,
        Vec2::new(95.0, 100.0),
        Vec2::new(95.0, 100.0),
        10.0,
        FxLodTier::Near,
    ));
    wrapped.add_cell(FxCellAnchor::new(
        2,
        Vec2::new(5.0, 100.0),
        Vec2::new(5.0, 100.0),
        10.0,
        FxLodTier::Near,
    ));
    let attack = FxAttackEvent::new(1, 2, FxAttackKind::Puncture);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(1, 1, FxEventKind::Attack(attack.clone())));
    let out = timeline.update(clock(20, 1, false), &wrapped, FxUpdateOptions::default());
    let FxDescriptor::Attack(descriptor) = &out.instances[0].descriptor else {
        panic!("expected attack descriptor");
    };
    assert!(close(descriptor.contact_direction.x, 1.0));

    // Without torus dimensions the same layout uses the raw short screen vector.
    let mut flat = FxSceneMap::new();
    flat.add_cell(FxCellAnchor::new(
        1,
        Vec2::new(95.0, 100.0),
        Vec2::new(95.0, 100.0),
        10.0,
        FxLodTier::Near,
    ));
    flat.add_cell(FxCellAnchor::new(
        2,
        Vec2::new(5.0, 100.0),
        Vec2::new(5.0, 100.0),
        10.0,
        FxLodTier::Near,
    ));
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(1, 1, FxEventKind::Attack(attack)));
    let out = timeline.update(clock(20, 1, false), &flat, FxUpdateOptions::default());
    let FxDescriptor::Attack(descriptor) = &out.instances[0].descriptor else {
        panic!("expected attack descriptor");
    };
    assert!(close(descriptor.contact_direction.x, -1.0));
}

#[test]
fn lod_and_viewport_early_cull() {
    let near = scene(FxLodTier::Near);
    let attack = FxEvent::at(
        1,
        1,
        FxEventKind::Attack(FxAttackEvent::new(1, 2, FxAttackKind::Puncture)),
    );
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(attack.clone());
    let out = timeline.update(
        clock(40, 1, false),
        &near,
        FxUpdateOptions {
            viewport: Some(ScreenRect::new(0.0, 0.0, 30.0, 30.0)),
            ..FxUpdateOptions::default()
        },
    );
    assert!(out.instances.is_empty());
    assert_eq!(out.stats.culled_offscreen, 1);

    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(attack);
    let out = timeline.update(
        clock(40, 1, false),
        &near,
        FxUpdateOptions {
            viewport: Some(ScreenRect::new(0.0, 0.0, 400.0, 300.0)),
            ..FxUpdateOptions::default()
        },
    );
    assert_eq!(out.instances.len(), 1);

    // Mid transfer: one chevron/packet.
    let mid = scene(FxLodTier::Mid);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(10), 0, 100_000)),
    ));
    let out = timeline.update(clock(40, 1, false), &mid, FxUpdateOptions::default());
    let FxDescriptor::Transfer(descriptor) = &out.instances[0].descriptor else {
        panic!("expected transfer descriptor");
    };
    assert_eq!(descriptor.intensity, 3);
    assert_eq!(descriptor.packets.len(), 1);

    // Far transfer is suppressed without packets/geometry.
    let far = scene(FxLodTier::Far);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(10), 0, 100_000)),
    ));
    let out = timeline.update(clock(40, 1, false), &far, FxUpdateOptions::default());
    assert!(out.instances.is_empty());
    assert_eq!(out.stats.suppressed_lod, 1);
}

#[test]
fn reduced_motion_returns_static_descriptors() {
    let map = scene(FxLodTier::Near);
    let config = FxConfig {
        reduced_motion: true,
        ..FxConfig::default()
    };
    let mut timeline = FxTimeline::new(config);
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::Attack(FxAttackEvent {
            source_cell: 1,
            target_cell: 2,
            kind: FxAttackKind::Digest,
            damage_applied_raw: 20_000,
            damage_mitigated_raw: 10_000,
            energy_received_raw: 5_000,
            biomass_raw: 4_000,
            membrane_raw: 3_000,
            ruptured: false,
        }),
    ));
    timeline.ingest(FxEvent::at(
        1,
        2,
        FxEventKind::Damage(FxDamageEvent {
            target_cell: 1,
            kind: FxDamageKind::Photo,
            requested_raw: 30_000,
            envelope_mitigated_raw: 5_000,
            applied_raw: 25_000,
            ..FxDamageEvent::default()
        }),
    ));
    timeline.ingest(FxEvent::at(
        1,
        3,
        FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(10), 1, 20_000)),
    ));
    timeline.ingest(FxEvent::at(
        1,
        4,
        FxEventKind::Death(FxDeathEvent::with_pose(
            3,
            FxDeathCause::MembraneRuptured,
            50.0,
            50.0,
            12.0,
        )),
    ));
    let first = timeline.update(clock(10, 1, false), &map, FxUpdateOptions::default());
    let second = timeline.update(clock(200, 1, false), &map, FxUpdateOptions::default());
    assert!(first.reduced_motion);
    assert_eq!(first.instances.len(), 4);
    assert_eq!(first.instances, second.instances);
    for instance in &first.instances {
        assert!(instance.reduced_motion);
        assert_eq!(instance.progress, FX_REDUCED_MOTION_PROGRESS);
        assert_eq!(instance.eased_progress, FX_REDUCED_MOTION_PROGRESS);
        assert_eq!(instance.alpha, 1.0);
    }
    let transfer = first
        .instances
        .iter()
        .find(|instance| matches!(instance.kind, FxEffectKind::Transfer(_)))
        .unwrap();
    let FxDescriptor::Transfer(descriptor) = &transfer.descriptor else {
        panic!("expected transfer descriptor");
    };
    assert_eq!(descriptor.packets.len(), 2);
    assert!(close(descriptor.packets[0].position.x, 130.0));
    assert!(close(descriptor.packets[1].position.x, 170.0));
    assert_eq!(descriptor.packets[0].position.y, 100.0);
    assert_eq!(descriptor.packets[1].position.y, 100.0);
}

#[test]
fn paused_transient_effects_freeze_without_fading() {
    let map = scene(FxLodTier::Near);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::Attack(FxAttackEvent::new(1, 2, FxAttackKind::Puncture)),
    ));
    let out = timeline.update(clock(80, 1, false), &map, FxUpdateOptions::default());
    assert_eq!(out.instances.len(), 1);
    let paused = timeline.update(clock(100, 1, true), &map, FxUpdateOptions::default());
    let later = timeline.update(clock(500, 1, true), &map, FxUpdateOptions::default());
    assert_eq!(paused.instances, later.instances);
    assert!(paused.instances[0].frozen);
    assert!(later.instances[0].frozen);
    // After resume, the paused gap is removed (progress continues from freeze).
    let resumed = timeline.update(clock(600, 1, false), &map, FxUpdateOptions::default());
    assert_eq!(resumed.instances.len(), 1);
    assert!(!resumed.instances[0].frozen);
    assert!(resumed.instances[0].progress < 1.0);
}

#[test]
fn selected_marker_shares_the_effect_budget_and_never_uses_a_flash() {
    let map = scene(FxLodTier::Near);
    let mut timeline = FxTimeline::new(FxConfig {
        max_active_effects: 1,
        max_flashes_per_cell_per_second: 1,
        ..FxConfig::default()
    });
    let marker = |cell_id| {
        Some((
            event_id(1, cell_id),
            FxDeathEvent::with_pose(cell_id, FxDeathCause::MembraneRuptured, 100.0, 100.0, 12.0),
        ))
    };
    timeline.set_selected_death_marker(marker(42));
    timeline.set_selected_death_marker(marker(43));
    assert_eq!(timeline.active_count(), 1);
    assert_eq!(timeline.counters(), FxTimelineCounters::default());
    timeline.set_clock(clock(1, 2, false));
    let event = FxEvent::at(
        2,
        1,
        FxEventKind::Attack(FxAttackEvent::new(1, 43, FxAttackKind::Puncture)),
    );
    assert_eq!(timeline.ingest(event), FxIngestStatus::Accepted);
    let out = timeline.update(
        clock(2, 2, false),
        &map,
        FxUpdateOptions {
            selected_cell: Some(43),
            ..FxUpdateOptions::default()
        },
    );
    assert_eq!(out.stats.active_effects, 1);
    assert_eq!(out.stats.evicted, 1);
    assert_eq!(out.instances.len(), 1);
    assert_eq!(out.instances[0].event_id, event_id(1, 43));
    let FxDescriptor::Death(marker) = &out.instances[0].descriptor else {
        panic!("expected the selected marker to survive budget pressure");
    };
    assert!(marker.persistent_marker && marker.shards.is_empty());
    let out = timeline.update(clock(3, 2, false), &map, FxUpdateOptions::default());
    assert!(out.instances.is_empty() && timeline.is_empty());
}

#[test]
fn selected_marker_requires_a_valid_pose_and_an_enabled_setting() {
    for (enabled, radius) in [(false, 12.0), (true, f32::NAN), (true, 0.0)] {
        let mut timeline = FxTimeline::new(FxConfig {
            keep_selected_death_marker: enabled,
            ..FxConfig::default()
        });
        timeline.set_selected_death_marker(Some((
            event_id(1, 1),
            FxDeathEvent::with_pose(42, FxDeathCause::Unknown(0), 10.0, 20.0, radius),
        )));
        assert!(timeline.is_empty());
        assert_eq!(timeline.counters(), FxTimelineCounters::default());
    }
}

#[test]
fn clear_active_for_gap_keeps_dedup_and_reset_clears_timeline() {
    let map = scene(FxLodTier::Near);
    let event = FxEvent::at(
        1,
        1,
        FxEventKind::Attack(FxAttackEvent::new(1, 2, FxAttackKind::Puncture)),
    );
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    assert_eq!(timeline.ingest(event.clone()), FxIngestStatus::Accepted);
    let out = timeline.update(clock(10, 1, false), &map, FxUpdateOptions::default());
    assert_eq!(out.instances.len(), 1);

    // FrameGap/restore: active effects are dropped, duplicate ids stay ignored.
    timeline.clear_active();
    assert!(timeline.is_empty());
    let out = timeline.update(clock(20, 1, false), &map, FxUpdateOptions::default());
    assert!(out.instances.is_empty());
    assert_eq!(timeline.ingest(event.clone()), FxIngestStatus::Duplicate);

    // Full reset also clears identity memory and counters.
    timeline.reset();
    assert_eq!(timeline.counters(), FxTimelineCounters::default());
    timeline.set_clock(clock(0, 1, false));
    assert_eq!(timeline.ingest(event), FxIngestStatus::Accepted);
    let out = timeline.update(clock(10, 1, false), &map, FxUpdateOptions::default());
    assert_eq!(out.instances.len(), 1);
}

#[test]
fn deterministic_outputs_for_identical_inputs_and_progress() {
    let map = scene(FxLodTier::Near);
    let run = || {
        let mut timeline = FxTimeline::new(FxConfig::default());
        timeline.set_clock(clock(0, 5, false));
        timeline.ingest_batch([
            FxEvent::at(
                5,
                1,
                FxEventKind::Attack(FxAttackEvent {
                    source_cell: 1,
                    target_cell: 2,
                    kind: FxAttackKind::Digest,
                    damage_applied_raw: 30_000,
                    damage_mitigated_raw: 10_000,
                    energy_received_raw: 8_000,
                    biomass_raw: 9_000,
                    membrane_raw: 7_000,
                    ruptured: false,
                }),
            ),
            FxEvent::at(
                5,
                2,
                FxEventKind::Damage(FxDamageEvent {
                    target_cell: 1,
                    kind: FxDamageKind::Toxin,
                    requested_raw: 30_000,
                    envelope_mitigated_raw: 5_000,
                    applied_raw: 25_000,
                    ..FxDamageEvent::default()
                }),
            ),
            FxEvent::at(
                5,
                3,
                FxEventKind::Death(FxDeathEvent::with_pose(
                    3,
                    FxDeathCause::MembraneRuptured,
                    300.0,
                    100.0,
                    10.0,
                )),
            ),
            FxEvent::at(
                5,
                4,
                FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(10), 5, 20_000)),
            ),
            FxEvent::at(
                5,
                5,
                FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(
                    1, 2, 10, 10, 4_000,
                )),
            ),
            FxEvent::at(
                5,
                6,
                FxEventKind::TransmissionFire(FxTransmissionFireEvent::new(2, 10, 900, 500, 10)),
            ),
            FxEvent::at(
                5,
                7,
                FxEventKind::TransmissionPlasticity(FxTransmissionPlasticityEvent::new(
                    1, 10, 100, 200, true, 10,
                )),
            ),
            FxEvent::at(
                5,
                8,
                FxEventKind::SignalEmit(FxSignalEmitEvent::new(3, 2, 4_000)),
            ),
        ]);
        timeline.update(clock(123, 8, false), &map, FxUpdateOptions::default())
    };
    let first = run();
    let second = run();
    assert_eq!(first.instances, second.instances);
    assert_eq!(first.unavailable, second.unavailable);
    assert_eq!(first.stats, second.stats);
    assert_eq!(first.instances.len(), 8);

    let id = FxEventId::new(5, 1)
        .with_world(7)
        .with_epoch(2)
        .with_branch(3);
    let a = fx_visual_hash(b"vitagene-test", 1, id);
    let b = fx_visual_hash(b"vitagene-test", 1, id);
    let c = fx_visual_hash(b"vitagene-test", 2, id);
    let d = fx_visual_hash(b"vitagene-test", 1, FxEventId::new(5, 2));
    assert_eq!(a, b);
    assert_ne!(a, c);
    assert_ne!(a, d);
    assert_eq!(id.tick(), 5);
    assert_eq!(id.sequence(), 1);
}

#[test]
fn active_budget_eviction_is_deterministic() {
    assert!(
        (FX_BUDGET_RECOMMENDED_MIN..=FX_BUDGET_RECOMMENDED_MAX).contains(&FX_DEFAULT_ACTIVE_BUDGET)
    );
    assert!(
        (FX_BUDGET_RECOMMENDED_MIN..=FX_BUDGET_RECOMMENDED_MAX)
            .contains(&FxConfig::default().max_active_effects)
    );
    assert_eq!(
        FxConfig {
            max_active_effects: 0,
            ..FxConfig::default()
        }
        .sanitized()
        .max_active_effects,
        1
    );
    assert_eq!(
        FxConfig {
            max_active_effects: usize::MAX,
            ..FxConfig::default()
        }
        .sanitized()
        .max_active_effects,
        4096
    );

    let mut map = FxSceneMap::new();
    for index in 1..=5 {
        map.add_cell(FxCellAnchor::new(
            index,
            Vec2::new(index as f32 * 50.0, 50.0),
            Vec2::new(index as f32 * 50.0, 50.0),
            8.0,
            FxLodTier::Near,
        ));
    }
    let config = FxConfig {
        max_active_effects: 3,
        ..FxConfig::default()
    };
    let run = || {
        let mut timeline = FxTimeline::new(config.clone());
        timeline.set_clock(clock(0, 1, false));
        for index in 1..=5u64 {
            assert_eq!(
                timeline.ingest(FxEvent::at(
                    1,
                    index,
                    FxEventKind::Damage(FxDamageEvent {
                        target_cell: index,
                        kind: FxDamageKind::Other,
                        requested_raw: 10_000,
                        applied_raw: 10_000,
                        ..FxDamageEvent::default()
                    }),
                )),
                FxIngestStatus::Accepted
            );
        }
        assert_eq!(timeline.active_count(), 3);
        assert_eq!(timeline.counters().evicted, 2);
        timeline.update(clock(10, 1, false), &map, FxUpdateOptions::default())
    };
    let first = run();
    let second = run();
    assert_eq!(first.instances, second.instances);
    assert_eq!(first.stats.evicted, 2);
    assert_eq!(first.instances.len(), 3);
    let kept: Vec<_> = first
        .instances
        .iter()
        .map(|instance| instance.event_id.sequence)
        .collect();
    assert_eq!(kept, vec![3, 4, 5]);
}

#[test]
fn missing_anchors_unknown_and_extreme_values_never_panic() {
    let empty = FxSceneMap::new();
    let map = scene(FxLodTier::Near);
    let no_bond = {
        let mut candidate = FxSceneMap::new();
        candidate.add_cell(FxCellAnchor::new(
            1,
            Vec2::new(100.0, 100.0),
            Vec2::new(100.0, 100.0),
            12.0,
            FxLodTier::Near,
        ));
        candidate.add_cell(FxCellAnchor::new(
            2,
            Vec2::new(200.0, 100.0),
            Vec2::new(200.0, 100.0),
            14.0,
            FxLodTier::Near,
        ));
        candidate
    };

    // Structural rejects are reported as unavailable without panicking.
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    assert_eq!(
        timeline.ingest(FxEvent::at(
            1,
            1,
            FxEventKind::Attack(FxAttackEvent::new(1, 1, FxAttackKind::Puncture))
        )),
        FxIngestStatus::Rejected(FxUnavailableReason::SelfTargetAttack)
    );
    assert_eq!(
        timeline.ingest(FxEvent::at(
            1,
            2,
            FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(10), 200, 100))
        )),
        FxIngestStatus::Rejected(FxUnavailableReason::UnknownSubstance(200))
    );
    assert_eq!(
        timeline.ingest(FxEvent::at(
            1,
            3,
            FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(10), 0, 0))
        )),
        FxIngestStatus::Rejected(FxUnavailableReason::ZeroTransferAmount)
    );
    let out = timeline.update(clock(10, 1, false), &empty, FxUpdateOptions::default());
    assert!(out.instances.is_empty());
    assert_eq!(out.unavailable.len(), 3);

    // Events with missing cells/bonds mark Unavailable instead of inventing geometry.
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(99), 0, 100)),
    ));
    timeline.ingest(FxEvent::at(
        1,
        2,
        FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(1, 2, 99, 5, 100)),
    ));
    timeline.ingest(FxEvent::at(
        1,
        3,
        FxEventKind::TransmissionPlasticity(FxTransmissionPlasticityEvent::new(
            1, 99, 1, 2, true, 1,
        )),
    ));
    timeline.ingest(FxEvent::at(
        1,
        4,
        FxEventKind::Damage(FxDamageEvent {
            target_cell: 9,
            kind: FxDamageKind::Other,
            applied_raw: 100,
            ..FxDamageEvent::default()
        }),
    ));
    timeline.ingest(FxEvent::at(
        1,
        5,
        FxEventKind::SignalEmit(FxSignalEmitEvent::new(9, 0, 100)),
    ));
    let out = timeline.update(clock(10, 1, false), &no_bond, FxUpdateOptions::default());
    assert!(out.instances.is_empty());
    assert_eq!(out.unavailable.len(), 5);
    let reasons: Vec<_> = out.unavailable.iter().map(|item| item.reason).collect();
    assert!(reasons.contains(&FxUnavailableReason::MissingBond));
    assert!(reasons.contains(&FxUnavailableReason::MissingTargetCell));

    // Missing cells in an empty scene are unavailable too.
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::Attack(FxAttackEvent::new(1, 2, FxAttackKind::Puncture)),
    ));
    let out = timeline.update(clock(10, 1, false), &empty, FxUpdateOptions::default());
    assert!(out.instances.is_empty());
    assert_eq!(
        out.unavailable[0].reason,
        FxUnavailableReason::MissingSourceCell
    );

    // Non-finite scene anchors are skipped safely.
    let mut broken = FxSceneMap::new();
    broken.add_cell(FxCellAnchor::new(
        1,
        Vec2::new(100.0, 100.0),
        Vec2::new(100.0, 100.0),
        f32::NAN,
        FxLodTier::Near,
    ));
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::Damage(FxDamageEvent {
            target_cell: 1,
            kind: FxDamageKind::Toxin,
            applied_raw: 100,
            ..FxDamageEvent::default()
        }),
    ));
    let out = timeline.update(clock(10, 1, false), &broken, FxUpdateOptions::default());
    assert!(out.instances.is_empty());
    assert_eq!(
        out.unavailable[0].reason,
        FxUnavailableReason::NonFiniteGeometry
    );

    // Negative raw values validate as errors and sanitize to zero.
    let mut negative = FxEvent::at(
        1,
        1,
        FxEventKind::Attack(FxAttackEvent {
            source_cell: 1,
            target_cell: 2,
            kind: FxAttackKind::Puncture,
            damage_applied_raw: -500,
            damage_mitigated_raw: -20,
            energy_received_raw: -1,
            biomass_raw: -2,
            membrane_raw: -3,
            ruptured: false,
        }),
    );
    assert!(negative.validate().is_err());
    negative.sanitize();
    match &negative.kind {
        FxEventKind::Attack(attack) => {
            assert_eq!(attack.damage_applied_raw, 0);
            assert_eq!(attack.damage_mitigated_raw, 0);
            assert_eq!(attack.energy_received_raw, 0);
        }
        _ => panic!("expected attack"),
    }
    negative.validate().unwrap();

    // Non-finite death pose sanitizes to unavailable, never panics.
    let mut nan_death = FxEvent::at(
        1,
        1,
        FxEventKind::Death(FxDeathEvent {
            cell_id: 1,
            cause: FxDeathCause::Environmental,
            x: f32::NAN,
            y: f32::INFINITY,
            radius: f32::INFINITY,
            pose_available: true,
            genome: None,
            color: None,
            selected: false,
        }),
    );
    assert!(nan_death.validate().is_err());
    nan_death.sanitize();
    assert!(nan_death.validate().is_err());
    assert!(matches!(
        nan_death.kind,
        FxEventKind::Death(FxDeathEvent {
            pose_available: false,
            ..
        })
    ));

    // Extreme but structurally valid values produce finite geometry.
    let mut huge = FxTimeline::new(FxConfig::default());
    huge.set_clock(clock(0, 1, false));
    let transfer_id = event_id(1, 1);
    huge.ingest(FxEvent::new(
        transfer_id,
        FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(10), 5, u64::MAX)),
    ));
    let signal_id = event_id(1, 2);
    huge.ingest(FxEvent::new(
        signal_id,
        FxEventKind::SignalEmit(FxSignalEmitEvent::new(1, 0, i64::MIN)),
    ));
    let fire_id = event_id(1, 3);
    huge.ingest(FxEvent::new(
        fire_id,
        FxEventKind::TransmissionFire(FxTransmissionFireEvent::new(1, 10, i64::MAX, 0, i64::MAX)),
    ));
    let death_id = event_id(1, 4);
    huge.ingest(FxEvent::new(
        death_id,
        FxEventKind::Death(FxDeathEvent::with_pose(
            5,
            FxDeathCause::MembraneRuptured,
            1.0e30,
            -1.0e30,
            1.0e30,
        )),
    ));
    let out = huge.update(clock(50, 1, false), &map, FxUpdateOptions::default());
    assert_eq!(out.instances.len(), 4);
    for instance in &out.instances {
        assert!(instance.progress.is_finite());
        assert!(instance.alpha.is_finite());
        match &instance.descriptor {
            FxDescriptor::Transfer(descriptor) => {
                assert_eq!(descriptor.intensity, FX_TRANSFER_MAX_INTENSITY);
                for packet in &descriptor.packets {
                    assert_vec_finite(packet.position);
                    assert!(packet.position.x.is_finite());
                }
            }
            FxDescriptor::SignalEmit(descriptor) => {
                for ring in &descriptor.rings {
                    assert_vec_finite(ring.center);
                    assert!(ring.radius_px.is_finite());
                }
            }
            FxDescriptor::TransmissionFire(descriptor) => {
                assert_eq!(descriptor.threshold_ratio, None);
                assert!(descriptor.ring.radius_px.is_finite());
            }
            FxDescriptor::Death(descriptor) => {
                assert!(descriptor.ghost.center_screen.is_finite());
                assert!(descriptor.ghost.radius_px.is_finite());
                assert!(descriptor.ring.radius_px.is_finite());
            }
            _ => {}
        }
    }
}

#[test]
fn golden_puncture_and_transfer_descriptors() {
    let map = scene(FxLodTier::Near);
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    let puncture_id = event_id(1, 1);
    timeline.ingest(FxEvent::new(
        puncture_id,
        FxEventKind::Attack(FxAttackEvent {
            source_cell: 1,
            target_cell: 2,
            kind: FxAttackKind::Puncture,
            damage_applied_raw: 30_000,
            damage_mitigated_raw: 20_000,
            energy_received_raw: 0,
            biomass_raw: 0,
            membrane_raw: 0,
            ruptured: false,
        }),
    ));
    let out = timeline.update(clock(100, 1, false), &map, FxUpdateOptions::default());
    let instance = out.instance(puncture_id).expect("puncture instance");
    assert_eq!(instance.kind, FxEffectKind::Attack(FxAttackKind::Puncture));
    assert_eq!(instance.label, "PUNCTURE");
    assert_eq!(instance.glyph, "✦");
    assert_eq!(instance.color, FxPalette::v1().attack);
    assert_eq!(instance.severity, FxSeverityBucket::Pronounced);
    assert_eq!(instance.easing, FxEasing::EaseOut);
    assert!(close(instance.progress, 100.0 / 260.0));
    assert!(close(
        instance.eased_progress,
        FxEasing::EaseOut.apply(100.0 / 260.0)
    ));
    assert_eq!(
        instance.short_description,
        "PUNCTURE cell 1 -> 2: applied 30000, mitigated 20000"
    );
    let FxDescriptor::Attack(descriptor) = &instance.descriptor else {
        panic!("expected attack descriptor");
    };
    assert_eq!(descriptor.contact_from, Vec2::new(112.0, 100.0));
    assert_eq!(descriptor.contact_to, Vec2::new(186.0, 100.0));
    assert_eq!(
        descriptor.wedge.as_ref().unwrap().tip,
        Vec2::new(186.0, 100.0)
    );
    assert!(descriptor.wedge.as_ref().unwrap().progress > 0.999);
    assert_eq!(descriptor.impact_ring.center, Vec2::new(200.0, 100.0));
    assert!(close(descriptor.impact_ring.progress, 0.875));
    assert!(close(descriptor.impact_ring.alpha, 0.5));
    assert!(close(descriptor.impact_ring.radius_px, 33.775));
    assert_eq!(descriptor.mitigated_arc.unwrap().radius_px, 17.0);

    // Golden TRANSFER F at 140 ms: two packets, deterministic ease-out positions.
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 2, false));
    let transfer_id = event_id(2, 1);
    timeline.ingest(FxEvent::new(
        transfer_id,
        FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(10), 1, 20_000)),
    ));
    let out = timeline.update(clock(140, 2, false), &map, FxUpdateOptions::default());
    let instance = out.instance(transfer_id).expect("transfer instance");
    assert_eq!(instance.label, "TRANSFER F");
    assert_eq!(instance.glyph, "F");
    assert_eq!(instance.severity, FxSeverityBucket::Pronounced);
    let FxDescriptor::Transfer(descriptor) = &instance.descriptor else {
        panic!("expected transfer descriptor");
    };
    assert_eq!(descriptor.glyph, "F");
    assert_eq!(descriptor.shape, FxSubstanceShape::Zigzag);
    assert_eq!(descriptor.amount_raw, 20_000);
    assert_eq!(descriptor.intensity, 2);
    assert_eq!(descriptor.packets.len(), 2);
    assert!(close(descriptor.packets[0].progress, 0.5 / 0.82));
    assert!(close(
        descriptor.packets[0].position.x,
        100.0 + 100.0 * FxEasing::EaseOut.apply(0.5 / 0.82)
    ));
    assert!(close(descriptor.packets[0].position.y, 100.0));
    assert!(close(descriptor.packets[1].progress, 0.32 / 0.82));
    assert!(close(
        descriptor.packets[1].position.x,
        100.0 + 100.0 * FxEasing::EaseOut.apply(0.32 / 0.82)
    ));
    assert!(!instance.aria_text.contains("energy_raw"));
    assert!(instance.aria_text.contains("fuel"));
}

#[test]
fn view_frame_scene_source_and_clock_camera_projection() {
    // ViewFrame implements FxSceneSource: use a minimal frame via public builder.
    use vitagene_render::{LodConfig, RenderBond, RenderCell, WorldSnapshot, build_view_frame};
    let snapshot = WorldSnapshot {
        tick: 1,
        cells: vec![
            RenderCell::from_world(1, 10.0, 0.0, 2.0, 0, 1.0),
            RenderCell::from_world(2, 20.0, 0.0, 2.0, 0, 1.0),
        ],
        bonds: vec![RenderBond::from_strength(7, 1, 2, 0, 1.0)],
        field_layers: Vec::new(),
    };
    let camera = Camera::new(15.0, 0.0, 10.0);
    let viewport = ViewSize::new(400.0, 300.0);
    let frame = build_view_frame(&snapshot, &camera, viewport, &LodConfig::default());
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));
    timeline.ingest(FxEvent::at(
        1,
        1,
        FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(7), 0, 20_000)),
    ));
    let out = timeline.update(clock(40, 1, false), &frame, FxUpdateOptions::default());
    assert_eq!(out.instances.len(), 1);
    let FxDescriptor::Transfer(descriptor) = &out.instances[0].descriptor else {
        panic!("expected transfer descriptor");
    };
    assert!(descriptor.line_start.x < descriptor.line_end.x);
    assert!((descriptor.line_start.y - 150.0).abs() < 1e-3);
    assert_eq!(descriptor.source.cell_id, 1);
    assert_eq!(descriptor.target.cell_id, 2);
}
