//! Accessibility and QA checks for the headless VFX model (VIT-166):
//! reduced motion, non-colour glyphs/labels/aria text, palette contrast on a
//! dark background and the per-cell flash limiter.

use vitagene_render::atlas::Rgb8;
use vitagene_render::fx::*;
use vitagene_render::math::Vec2;

fn clock(now_ms: u64, tick: u64, paused: bool) -> FxClock {
    FxClock {
        now_ms,
        tick,
        paused,
    }
}

fn scene(tier: FxLodTier) -> FxSceneMap {
    let mut map = FxSceneMap::new();
    for (id, x, radius) in [(1, 100.0, 12.0), (2, 200.0, 14.0), (3, 300.0, 10.0)] {
        map.add_cell(FxCellAnchor::new(
            id,
            Vec2::new(x, 100.0),
            Vec2::new(x, 100.0),
            radius,
            tier,
        ));
    }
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

fn all_event_kinds() -> Vec<FxEvent> {
    let mut events = Vec::new();
    let mut seq = 0u64;
    let mut next = |kind| {
        seq += 1;
        FxEvent::at(1, seq, kind)
    };
    events.push(next(FxEventKind::Attack(FxAttackEvent {
        source_cell: 1,
        target_cell: 2,
        kind: FxAttackKind::Digest,
        damage_applied_raw: 30_000,
        damage_mitigated_raw: 10_000,
        energy_received_raw: 5_000,
        biomass_raw: 4_000,
        membrane_raw: 3_000,
        ruptured: false,
    })));
    events.push(next(FxEventKind::Damage(FxDamageEvent {
        target_cell: 2,
        kind: FxDamageKind::Toxin,
        requested_raw: 40_000,
        envelope_mitigated_raw: 10_000,
        pigment_mitigated_raw: 5_000,
        reinforcement_mitigated_raw: 0,
        applied_raw: 25_000,
    })));
    events.push(next(FxEventKind::Death(FxDeathEvent {
        selected: true,
        ..FxDeathEvent::with_pose(77, FxDeathCause::UserCommand, 300.0, 100.0, 10.0)
    })));
    events.push(next(FxEventKind::Transfer(FxTransferEvent::new(
        1,
        2,
        Some(10),
        1,
        20_000,
    ))));
    events.push(next(FxEventKind::TransmissionImpulse(
        FxTransmissionImpulseEvent::new(1, 2, 10, 20, 5_000),
    )));
    events.push(next(FxEventKind::TransmissionImpulse(
        FxTransmissionImpulseEvent::new(2, 3, 11, 20, -5_000),
    )));
    events.push(next(FxEventKind::TransmissionFire(
        FxTransmissionFireEvent::new(2, 10, 1_000, 800, 100),
    )));
    events.push(next(FxEventKind::TransmissionFire(
        FxTransmissionFireEvent::new(3, 11, -1_000, 0, 0),
    )));
    events.push(next(FxEventKind::TransmissionPlasticity(
        FxTransmissionPlasticityEvent::new(1, 10, 100, 200, true, 30),
    )));
    events.push(next(FxEventKind::TransmissionPlasticity(
        FxTransmissionPlasticityEvent::new(2, 11, 200, 150, false, 5),
    )));
    events.push(next(FxEventKind::SignalEmit(FxSignalEmitEvent::new(
        3, 7, 12_000,
    ))));
    events
}

#[test]
fn reduced_motion_keeps_every_effect_static_with_glyphs_and_directions() {
    let map = scene(FxLodTier::Near);
    let mut timeline = FxTimeline::new(FxConfig {
        reduced_motion: true,
        ..FxConfig::default()
    });
    timeline.set_clock(clock(0, 10, false));
    timeline.ingest_batch(all_event_kinds());
    let first = timeline.update(clock(10, 12, false), &map, FxUpdateOptions::default());
    let second = timeline.update(clock(100, 12, false), &map, FxUpdateOptions::default());
    assert!(first.reduced_motion);
    assert_eq!(first.instances, second.instances);
    assert_eq!(first.instances.len(), 11);
    for instance in &first.instances {
        assert!(instance.reduced_motion, "{:?}", instance.kind);
        if matches!(instance.kind, FxEffectKind::TransmissionImpulse) {
            // A reduced-motion impulse stays as a static source marker (tick
            // progress is not animated until the due tick).
            assert_eq!(instance.progress, 0.0);
            assert_eq!(instance.eased_progress, 0.0);
        } else {
            assert_eq!(instance.progress, FX_REDUCED_MOTION_PROGRESS);
            assert_eq!(instance.eased_progress, FX_REDUCED_MOTION_PROGRESS);
        }
        assert_eq!(instance.alpha, 1.0);
        assert!(!instance.glyph.is_empty());
        assert!(!instance.short_description.is_empty());
        assert!(!instance.aria_text.is_empty());
    }

    // Direction, glyphs, +/−, × and shapes remain in reduced motion.
    let by_kind = |predicate: fn(&FxDescriptor) -> bool| {
        first
            .instances
            .iter()
            .find(|instance| predicate(&instance.descriptor))
            .unwrap_or_else(|| panic!("missing reduced-motion descriptor"))
    };
    let attack = by_kind(|descriptor| matches!(descriptor, FxDescriptor::Attack(_)));
    assert_eq!(attack.glyph, "◈");
    let FxDescriptor::Attack(attack) = &attack.descriptor else {
        unreachable!()
    };
    assert!(attack.contact_direction.x > 0.99);
    assert_eq!(attack.wedge.as_ref().unwrap().progress, 1.0);
    assert_eq!(attack.impact_ring.alpha, 1.0);
    assert!(attack.packets.iter().all(|packet| !packet.extraction
        || (packet.direction.x < -0.99 && packet.alpha == 1.0)));
    assert!(attack.mitigated_arc.is_some());

    let damage = by_kind(|descriptor| matches!(descriptor, FxDescriptor::Damage(_)));
    assert_eq!(damage.glyph, "☠");
    let FxDescriptor::Damage(damage) = &damage.descriptor else {
        unreachable!()
    };
    assert!(damage.mitigated_arc.as_ref().unwrap().alpha == 1.0);
    assert!(damage.applied_arc.as_ref().unwrap().alpha == 1.0);
    assert!(!damage.droplets.is_empty());

    let death = by_kind(|descriptor| matches!(descriptor, FxDescriptor::Death(_)));
    assert_eq!(death.glyph, "×");
    let FxDescriptor::Death(death) = &death.descriptor else {
        unreachable!()
    };
    assert!(death.persistent_marker);
    assert!(death.ring.dashed);
    assert!(death.ring.alpha == 1.0);
    assert!(death.cross.is_some());
    assert_eq!(death.marker_label, Some("DEAD / NOT IN CURRENT FRAME"));

    let transfer = by_kind(|descriptor| matches!(descriptor, FxDescriptor::Transfer(_)));
    assert_eq!(transfer.glyph, "F");
    let FxDescriptor::Transfer(transfer) = &transfer.descriptor else {
        unreachable!()
    };
    assert!(transfer.direction.x > 0.99);
    assert!(
        transfer
            .packets
            .iter()
            .all(|packet| packet.direction.x > 0.99 && packet.alpha == 1.0)
    );
    assert_eq!(transfer.arrival_ring.as_ref().unwrap().alpha, 1.0);

    let impulses: Vec<_> = first
        .instances
        .iter()
        .filter_map(|instance| match &instance.descriptor {
            FxDescriptor::TransmissionImpulse(impulse) => Some(impulse),
            _ => None,
        })
        .collect();
    assert_eq!(impulses.len(), 2);
    let excite = impulses
        .iter()
        .find(|impulse| impulse.polarity == FxSignalPolarity::Excite)
        .unwrap();
    assert_eq!(excite.glyph, "+");
    assert!(excite.filled);
    assert!(excite.direction.is_some());
    assert_eq!(excite.progress, 0.0);
    let inhibit = impulses
        .iter()
        .find(|impulse| impulse.polarity == FxSignalPolarity::Inhibit)
        .unwrap();
    assert_eq!(inhibit.glyph, "−");
    assert!(!inhibit.filled);
    assert!(inhibit.direction.is_some());

    let fires: Vec<_> = first
        .instances
        .iter()
        .filter_map(|instance| match &instance.descriptor {
            FxDescriptor::TransmissionFire(fire) => Some(fire),
            _ => None,
        })
        .collect();
    assert!(fires.iter().any(|fire| fire.glyph == "+" && fire.filled));
    assert!(fires.iter().any(|fire| fire.glyph == "−" && !fire.filled));
    assert!(fires.iter().all(|fire| fire.ring.alpha == 1.0));

    let plasticities: Vec<_> = first
        .instances
        .iter()
        .filter_map(|instance| match &instance.descriptor {
            FxDescriptor::TransmissionPlasticity(plasticity) => Some(plasticity),
            _ => None,
        })
        .collect();
    assert!(plasticities.iter().any(|item| item.glyph == "↑"));
    assert!(plasticities.iter().any(|item| item.glyph == "↓"));
    assert!(plasticities.iter().all(|item| item.alpha == 1.0));

    let signal = by_kind(|descriptor| matches!(descriptor, FxDescriptor::SignalEmit(_)));
    assert_eq!(signal.glyph, "((•))");
    let FxDescriptor::SignalEmit(signal) = &signal.descriptor else {
        unreachable!()
    };
    assert!(!signal.rings.is_empty());
    assert!(signal.rings.iter().all(|ring| ring.alpha == 1.0));
}

#[test]
fn every_effect_has_non_colour_glyph_label_and_text() {
    let map = scene(FxLodTier::Near);
    let mut cases: Vec<FxEvent> = Vec::new();
    let mut seq = 0u64;
    let mut add = |kind| {
        seq += 1;
        cases.push(FxEvent::at(1, seq, kind));
    };
    for kind in [FxAttackKind::Puncture, FxAttackKind::Digest] {
        add(FxEventKind::Attack(FxAttackEvent {
            source_cell: 1,
            target_cell: 2,
            kind,
            damage_applied_raw: 20_000,
            ..FxAttackEvent::default()
        }));
    }
    for kind in [
        FxDamageKind::Contact,
        FxDamageKind::Toxin,
        FxDamageKind::Photo,
        FxDamageKind::Thermal,
        FxDamageKind::Other,
    ] {
        add(FxEventKind::Damage(FxDamageEvent {
            target_cell: 2,
            kind,
            requested_raw: 20_000,
            applied_raw: 20_000,
            ..FxDamageEvent::default()
        }));
    }
    for cause in FxDeathCause::ALL {
        add(FxEventKind::Death(FxDeathEvent::with_pose(
            77, cause, 200.0, 100.0, 12.0,
        )));
    }
    for substance in FxSubstance::ALL {
        add(FxEventKind::Transfer(FxTransferEvent::new(
            1,
            2,
            Some(10),
            substance.raw(),
            20_000,
        )));
    }
    add(FxEventKind::TransmissionImpulse(
        FxTransmissionImpulseEvent::new(1, 2, 10, 20, 5_000),
    ));
    add(FxEventKind::TransmissionImpulse(
        FxTransmissionImpulseEvent::new(2, 3, 11, 20, -5_000),
    ));
    add(FxEventKind::TransmissionFire(FxTransmissionFireEvent::new(
        2, 10, 1_000, 800, 100,
    )));
    add(FxEventKind::TransmissionFire(FxTransmissionFireEvent::new(
        3, 11, -1_000, 0, 0,
    )));
    add(FxEventKind::TransmissionPlasticity(
        FxTransmissionPlasticityEvent::new(1, 10, 100, 200, true, 30),
    ));
    add(FxEventKind::TransmissionPlasticity(
        FxTransmissionPlasticityEvent::new(2, 11, 200, 150, false, 5),
    ));
    add(FxEventKind::SignalEmit(FxSignalEmitEvent::new(
        3, 7, 12_000,
    )));

    // Keep the flash budget permissive so every kind renders in this audit.
    let mut timeline = FxTimeline::new(FxConfig {
        max_flashes_per_cell_per_second: 0,
        ..FxConfig::default()
    });
    timeline.set_clock(clock(0, 10, false));
    timeline.ingest_batch(cases);
    let out = timeline.update(clock(50, 12, false), &map, FxUpdateOptions::default());
    assert!(out.unavailable.is_empty());
    assert_eq!(out.instances.len(), 2 + 5 + 7 + 7 + 2 + 2 + 2 + 1);
    for instance in &out.instances {
        assert!(!instance.glyph.trim().is_empty(), "{:?}", instance.kind);
        assert!(!instance.label.trim().is_empty(), "{:?}", instance.kind);
        assert!(
            !instance.short_description.trim().is_empty(),
            "{:?}",
            instance.kind
        );
        assert!(!instance.aria_text.trim().is_empty(), "{:?}", instance.kind);
        assert_eq!(instance.palette_version, FX_PALETTE_VERSION);
    }

    // Non-colour shape/glyph families stay distinct.
    let substance_shapes: std::collections::BTreeSet<_> =
        FxSubstance::ALL.iter().map(|s| s.shape().label()).collect();
    assert_eq!(substance_shapes.len(), 7);
    let substance_glyphs: std::collections::BTreeSet<_> =
        FxSubstance::ALL.iter().map(|s| s.glyph()).collect();
    assert_eq!(substance_glyphs.len(), 7);
    let damage_glyphs: std::collections::BTreeSet<_> = [
        FxDamageKind::Contact,
        FxDamageKind::Toxin,
        FxDamageKind::Photo,
        FxDamageKind::Thermal,
        FxDamageKind::Other,
    ]
    .iter()
    .map(|kind| kind.glyph())
    .collect();
    assert_eq!(damage_glyphs.len(), 5);
    for cause in FxDeathCause::ALL {
        assert!(!cause.glyph().is_empty());
        assert!(!cause.label().is_empty());
        assert!(!cause.name().is_empty());
    }
    let death_groups: std::collections::BTreeSet<_> = FxDeathCause::ALL
        .iter()
        .map(|cause| cause.group().label())
        .collect();
    assert_eq!(death_groups.len(), 4);
}

fn relative_luminance(color: Rgb8) -> f64 {
    fn channel(byte: u8) -> f64 {
        let value = f64::from(byte) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
}

fn contrast_ratio(foreground: Rgb8, background: Rgb8) -> f64 {
    let a = relative_luminance(foreground);
    let b = relative_luminance(background);
    let (lighter, darker) = if a >= b { (a, b) } else { (b, a) };
    (lighter + 0.05) / (darker + 0.05)
}

#[test]
fn palette_v1_colours_meet_wcag_aa_contrast_on_dark_viewport() {
    let palette = FxPalette::v1();
    let dark = Rgb8::new(11, 15, 20); // dark viewport background (#0B0F14)
    let mut colors: Vec<(&str, Rgb8)> = vec![
        ("attack", palette.attack),
        ("digest", palette.digest),
        ("damage_contact", palette.damage_contact),
        ("damage_toxin", palette.damage_toxin),
        ("damage_photo", palette.damage_photo),
        ("damage_thermal", palette.damage_thermal),
        ("damage_other", palette.damage_other),
        ("mitigated", palette.mitigated),
        ("death", palette.death),
        ("death_ghost", palette.death_ghost),
        ("signal_excite", palette.signal_excite),
        ("signal_inhibit", palette.signal_inhibit),
        ("signal_emit", palette.signal_emit),
        ("plasticity_up", palette.plasticity_up),
        ("plasticity_down", palette.plasticity_down),
    ];
    for substance in FxSubstance::ALL {
        colors.push((
            match substance {
                FxSubstance::N => "transfer_N",
                FxSubstance::F => "transfer_F",
                FxSubstance::B => "transfer_B",
                FxSubstance::M => "transfer_M",
                FxSubstance::D => "transfer_D",
                FxSubstance::X => "transfer_X",
                FxSubstance::Energy => "transfer_E",
            },
            palette.transfer_color(substance),
        ));
    }
    for (name, color) in colors {
        let ratio = contrast_ratio(color, dark);
        assert!(
            ratio >= 4.5,
            "{name} #{:06X} contrast {ratio:.2}:1 on dark background is below 4.5:1",
            color.to_rgb_hex()
        );
    }
    // Colour is secondary: every substance and damage kind also has its own
    // shape/glyph. Ensure the palette colours themselves are not duplicated
    // where the shape differs anyway (documented, not required to be unique).
    assert_eq!(FX_PALETTE_VERSION, 1);
}

#[test]
fn flash_limiter_caps_onsets_at_three_per_cell_per_second() {
    assert_eq!(FX_MAX_FLASHES_PER_CELL_PER_SECOND, 3);
    assert_eq!(
        FxConfig::default().max_flashes_per_cell_per_second,
        FX_MAX_FLASHES_PER_CELL_PER_SECOND
    );
    let map = scene(FxLodTier::Near);
    let fire = |tick: u64, sequence: u64| {
        FxEvent::at(
            tick,
            sequence,
            FxEventKind::TransmissionFire(FxTransmissionFireEvent::new(2, 10, 900, 800, 100)),
        )
    };
    let mut timeline = FxTimeline::new(FxConfig::default());
    timeline.set_clock(clock(0, 1, false));

    // Several flash events within the same UI millisecond are one visual
    // burst: they all pass and count as one onset.
    for sequence in 1..=4 {
        assert_eq!(timeline.ingest(fire(1, sequence)), FxIngestStatus::Accepted);
    }
    assert_eq!(timeline.counters().flashes_suppressed, 0);

    // Three distinct onsets per second pass; the 4th and 5th are suppressed.
    for (sequence, now) in [(5, 200), (6, 400), (7, 600), (8, 800)] {
        timeline.set_clock(clock(now, 1, false));
        let status = timeline.ingest(fire(1, sequence));
        if sequence <= 6 {
            assert_eq!(status, FxIngestStatus::Accepted, "onset at {now} ms");
        } else {
            assert_eq!(status, FxIngestStatus::SuppressedFlash, "onset at {now} ms");
        }
    }
    assert_eq!(timeline.counters().flashes_suppressed, 2);
    // Suppression does not break identity deduplication.
    assert_eq!(
        timeline.ingest(fire(1, 7)),
        FxIngestStatus::Duplicate,
        "suppressed event id is still remembered"
    );
    let out = timeline.update(clock(850, 1, false), &map, FxUpdateOptions::default());
    assert_eq!(out.stats.flashes_suppressed, 2);
    assert!(out.instances.len() <= 3);

    // After the sliding window expires a new onset is accepted again.
    timeline.set_clock(clock(1_000, 1, false));
    assert_eq!(
        timeline.ingest(fire(1, 9)),
        FxIngestStatus::Accepted,
        "onset at 1000 ms is outside 0 ms onset window"
    );

    // A permissive/disabled limiter remains available for diagnostic scenes.
    let mut unlimited = FxTimeline::new(FxConfig {
        max_flashes_per_cell_per_second: 0,
        ..FxConfig::default()
    });
    unlimited.set_clock(clock(0, 1, false));
    for sequence in 1..=5 {
        unlimited.set_clock(clock(sequence * 300, 1, false));
        assert_eq!(
            unlimited.ingest(fire(1, sequence)),
            FxIngestStatus::Accepted
        );
    }
    assert_eq!(unlimited.counters().flashes_suppressed, 0);

    // Sanitization bounds the configurable limit.
    assert_eq!(
        FxConfig {
            max_flashes_per_cell_per_second: u32::MAX,
            ..FxConfig::default()
        }
        .sanitized()
        .max_flashes_per_cell_per_second,
        60
    );
}
