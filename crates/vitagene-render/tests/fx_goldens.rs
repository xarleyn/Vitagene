//! Golden descriptor snapshots for the headless cell VFX model (VIT-166,
//! ADR-0025, docs/18).
//!
//! Each scenario is rendered at a fixed clock and serialized into a canonical
//! text block covering the descriptor fields that matter for visual review:
//! identity, timings/progress, easing, alpha, LOD, reduced motion, glyphs,
//! labels, aria/short text, colours and geometry. The manifest stores those
//! blocks plus an FNV-1a 64 digest per case, so a change in geometry, glyph or
//! timing fails with a readable diff.
//!
//! Regenerate intentionally after a visual change:
//! `UPDATE_VITAGENE_GOLDENS=1 cargo test -p vitagene-render --test fx_goldens`

use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use vitagene_render::atlas::Rgb8;
use vitagene_render::fx::*;
use vitagene_render::math::Vec2;

fn update_goldens() -> bool {
    std::env::var_os("UPDATE_VITAGENE_GOLDENS").is_some()
}

fn goldens_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("goldens")
        .join("fx")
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

#[derive(Clone)]
struct GoldenCase {
    id: &'static str,
    tier: FxLodTier,
    reduced_motion: bool,
    events: Vec<FxEvent>,
    start_clock: FxClock,
    update_clock: FxClock,
    options: FxUpdateOptions,
}

fn simple_case(
    id: &'static str,
    tier: FxLodTier,
    reduced_motion: bool,
    event: FxEvent,
    time_ms: u64,
) -> GoldenCase {
    GoldenCase {
        id,
        tier,
        reduced_motion,
        events: vec![event],
        start_clock: clock(0, 1, false),
        update_clock: clock(time_ms, 1, false),
        options: FxUpdateOptions::default(),
    }
}

fn attack_event(kind: FxAttackKind, ruptured: bool) -> FxEvent {
    let digest = kind == FxAttackKind::Digest;
    FxEvent::at(
        1,
        1,
        FxEventKind::Attack(FxAttackEvent {
            source_cell: 1,
            target_cell: 2,
            kind,
            damage_applied_raw: if digest { 50_000 } else { 30_000 },
            damage_mitigated_raw: if digest { 0 } else { 20_000 },
            energy_received_raw: if digest { 25_000 } else { 0 },
            biomass_raw: if digest { 9_000 } else { 0 },
            membrane_raw: if digest { 5_000 } else { 0 },
            ruptured,
        }),
    )
}

fn damage_event(kind: FxDamageKind) -> FxEvent {
    FxEvent::at(
        1,
        1,
        FxEventKind::Damage(FxDamageEvent {
            target_cell: 2,
            kind,
            requested_raw: 40_000,
            envelope_mitigated_raw: 10_000,
            pigment_mitigated_raw: 5_000,
            reinforcement_mitigated_raw: 0,
            applied_raw: 25_000,
        }),
    )
}

fn death_event(cause: FxDeathCause) -> FxEvent {
    FxEvent::at(
        1,
        1,
        FxEventKind::Death(FxDeathEvent::with_pose(77, cause, 200.0, 130.0, 14.0)),
    )
}

fn transfer_case(
    id: &'static str,
    substance: u8,
    source: u64,
    target: u64,
    amount_raw: u64,
) -> GoldenCase {
    simple_case(
        id,
        FxLodTier::Near,
        false,
        FxEvent::at(
            1,
            1,
            FxEventKind::Transfer(FxTransferEvent::new(
                source,
                target,
                Some(10),
                substance,
                amount_raw,
            )),
        ),
        140,
    )
}

#[allow(clippy::vec_init_then_push)]
fn golden_cases() -> Vec<GoldenCase> {
    let mut cases = Vec::new();

    // Attack: PUNCTURE, DIGEST (with reverse B/M/F extraction packets) and
    // ruptured transition.
    cases.push(simple_case(
        "attack_puncture_near",
        FxLodTier::Near,
        false,
        attack_event(FxAttackKind::Puncture, false),
        100,
    ));
    cases.push(simple_case(
        "attack_digest_near",
        FxLodTier::Near,
        false,
        attack_event(FxAttackKind::Digest, false),
        200,
    ));
    cases.push(simple_case(
        "attack_puncture_ruptured_near",
        FxLodTier::Near,
        false,
        attack_event(FxAttackKind::Puncture, true),
        250,
    ));
    cases.push(simple_case(
        "attack_digest_mid_lod",
        FxLodTier::Mid,
        false,
        attack_event(FxAttackKind::Digest, false),
        200,
    ));
    cases.push(simple_case(
        "attack_puncture_far_lod_suppressed",
        FxLodTier::Far,
        false,
        attack_event(FxAttackKind::Puncture, false),
        100,
    ));

    // Damage: two layers (mitigated + applied) for all four requested kinds.
    for (id, kind) in [
        ("damage_contact_two_layers", FxDamageKind::Contact),
        ("damage_toxin_two_layers", FxDamageKind::Toxin),
        ("damage_photo_two_layers", FxDamageKind::Photo),
        ("damage_thermal_two_layers", FxDamageKind::Thermal),
    ] {
        cases.push(simple_case(
            id,
            FxLodTier::Near,
            false,
            damage_event(kind),
            50,
        ));
    }

    // Death: four animation families plus the toxin variant.
    for (id, cause) in [
        ("death_rupture", FxDeathCause::MembraneRuptured),
        ("death_damage_limit", FxDeathCause::DamageLimitExceeded),
        ("death_toxin", FxDeathCause::ToxinDamage),
        ("death_starvation", FxDeathCause::MaintenanceUnpaid),
        ("death_biomass", FxDeathCause::BiomassCollapsed),
        ("death_environmental", FxDeathCause::Environmental),
        ("death_user_command", FxDeathCause::UserCommand),
    ] {
        cases.push(simple_case(
            id,
            FxLodTier::Near,
            false,
            death_event(cause),
            100,
        ));
    }
    cases.push(simple_case(
        "death_rupture_far_lod",
        FxLodTier::Far,
        false,
        death_event(FxDeathCause::MembraneRuptured),
        100,
    ));

    // TRANSFER: every substance (N/F/B/M/D/X) with forward/reverse direction
    // and intensity steps 1/2/3.
    for (raw, substance) in [(0u8, "N"), (1, "F"), (2, "B"), (3, "M"), (4, "D"), (5, "X")] {
        let forward_i1 = format!("transfer_{substance}_forward_i1");
        let id = Box::leak(forward_i1.into_boxed_str());
        cases.push(transfer_case(id, raw, 1, 2, 100));
        let forward_i2 = format!("transfer_{substance}_forward_i2");
        let id = Box::leak(forward_i2.into_boxed_str());
        cases.push(transfer_case(id, raw, 1, 2, 20_000));
        let reverse_i3 = format!("transfer_{substance}_reverse_i3");
        let id = Box::leak(reverse_i3.into_boxed_str());
        cases.push(transfer_case(id, raw, 2, 1, 1_000_000));
    }
    cases.push(simple_case(
        "transfer_f_mid_lod",
        FxLodTier::Mid,
        false,
        FxEvent::at(
            1,
            1,
            FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(10), 1, 1_000_000)),
        ),
        140,
    ));
    cases.push(simple_case(
        "transfer_f_far_lod_suppressed",
        FxLodTier::Far,
        false,
        FxEvent::at(
            1,
            1,
            FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(10), 1, 1_000_000)),
        ),
        140,
    ));

    // Neural impulse: excite/inhibit mid-flight and late arrival marker.
    for (id, amplitude) in [
        ("impulse_excite_midflight", 5_000),
        ("impulse_inhibit_midflight", -5_000),
    ] {
        cases.push(GoldenCase {
            id,
            tier: FxLodTier::Near,
            reduced_motion: false,
            events: vec![FxEvent::at(
                10,
                1,
                FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(
                    1, 2, 10, 20, amplitude,
                )),
            )],
            start_clock: clock(0, 10, false),
            update_clock: clock(50, 15, false),
            options: FxUpdateOptions::default(),
        });
    }
    cases.push(GoldenCase {
        id: "impulse_late_arrival_marker",
        tier: FxLodTier::Near,
        reduced_motion: false,
        events: vec![FxEvent::at(
            10,
            3,
            FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(1, 2, 10, 15, 4_000)),
        )],
        start_clock: clock(0, 20, false),
        update_clock: clock(10, 20, false),
        options: FxUpdateOptions::default(),
    });
    cases.push(GoldenCase {
        id: "impulse_excite_paused",
        tier: FxLodTier::Near,
        reduced_motion: false,
        events: vec![FxEvent::at(
            10,
            1,
            FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(1, 2, 10, 20, 5_000)),
        )],
        start_clock: clock(0, 10, false),
        update_clock: clock(100, 15, true),
        options: FxUpdateOptions::default(),
    });

    // Threshold fire excite/inhibit.
    for (id, before, threshold) in [("fire_excite", 1_000, 800), ("fire_inhibit", -1_000, 0)] {
        cases.push(simple_case(
            id,
            FxLodTier::Near,
            false,
            FxEvent::at(
                1,
                1,
                FxEventKind::TransmissionFire(FxTransmissionFireEvent::new(
                    2, 10, before, threshold, -50,
                )),
            ),
            90,
        ));
    }

    // Plasticity strengthen/weaken.
    cases.push(simple_case(
        "plasticity_strengthen",
        FxLodTier::Near,
        false,
        FxEvent::at(
            1,
            1,
            FxEventKind::TransmissionPlasticity(FxTransmissionPlasticityEvent::new(
                1, 10, 100, 200, true, 30,
            )),
        ),
        100,
    ));
    cases.push(simple_case(
        "plasticity_weaken",
        FxLodTier::Near,
        false,
        FxEvent::at(
            1,
            1,
            FxEventKind::TransmissionPlasticity(FxTransmissionPlasticityEvent::new(
                1, 10, 200, 150, false, 5,
            )),
        ),
        100,
    ));

    // Broadcast signal emit (Near two rings, Mid one ring, Far suppressed).
    cases.push(simple_case(
        "signal_emit_near",
        FxLodTier::Near,
        false,
        FxEvent::at(
            1,
            1,
            FxEventKind::SignalEmit(FxSignalEmitEvent::new(3, 7, 12_000)),
        ),
        100,
    ));
    cases.push(simple_case(
        "signal_emit_mid",
        FxLodTier::Mid,
        false,
        FxEvent::at(
            1,
            1,
            FxEventKind::SignalEmit(FxSignalEmitEvent::new(3, 7, 12_000)),
        ),
        100,
    ));
    cases.push(simple_case(
        "signal_emit_far_lod_suppressed",
        FxLodTier::Far,
        false,
        FxEvent::at(
            1,
            1,
            FxEventKind::SignalEmit(FxSignalEmitEvent::new(3, 7, 12_000)),
        ),
        100,
    ));

    // Reduced motion static descriptors for every effect family.
    cases.push(simple_case(
        "reduced_attack_digest",
        FxLodTier::Near,
        true,
        attack_event(FxAttackKind::Digest, false),
        10,
    ));
    cases.push(simple_case(
        "reduced_damage_toxin",
        FxLodTier::Near,
        true,
        damage_event(FxDamageKind::Toxin),
        10,
    ));
    cases.push(simple_case(
        "reduced_death_rupture",
        FxLodTier::Near,
        true,
        death_event(FxDeathCause::MembraneRuptured),
        10,
    ));
    cases.push(simple_case(
        "reduced_transfer_f",
        FxLodTier::Near,
        true,
        FxEvent::at(
            1,
            1,
            FxEventKind::Transfer(FxTransferEvent::new(1, 2, Some(10), 1, 20_000)),
        ),
        10,
    ));
    cases.push(GoldenCase {
        id: "reduced_impulse_excite",
        tier: FxLodTier::Near,
        reduced_motion: true,
        events: vec![FxEvent::at(
            10,
            1,
            FxEventKind::TransmissionImpulse(FxTransmissionImpulseEvent::new(1, 2, 10, 20, 5_000)),
        )],
        start_clock: clock(0, 10, false),
        update_clock: clock(10, 12, false),
        options: FxUpdateOptions::default(),
    });
    cases.push(simple_case(
        "reduced_fire_inhibit",
        FxLodTier::Near,
        true,
        FxEvent::at(
            1,
            1,
            FxEventKind::TransmissionFire(FxTransmissionFireEvent::new(2, 10, -1_000, 0, 0)),
        ),
        10,
    ));
    cases.push(simple_case(
        "reduced_plasticity_strengthen",
        FxLodTier::Near,
        true,
        FxEvent::at(
            1,
            1,
            FxEventKind::TransmissionPlasticity(FxTransmissionPlasticityEvent::new(
                1, 10, 100, 200, true, 30,
            )),
        ),
        10,
    ));
    cases.push(simple_case(
        "reduced_signal_emit",
        FxLodTier::Near,
        true,
        FxEvent::at(
            1,
            1,
            FxEventKind::SignalEmit(FxSignalEmitEvent::new(3, 7, 12_000)),
        ),
        10,
    ));
    cases.push(simple_case(
        "reduced_death_selected_persistent",
        FxLodTier::Near,
        true,
        FxEvent::at(
            1,
            1,
            FxEventKind::Death(FxDeathEvent {
                selected: true,
                ..FxDeathEvent::with_pose(42, FxDeathCause::Environmental, 100.0, 100.0, 12.0)
            }),
        ),
        10,
    ));

    cases
}

fn run_case(case: &GoldenCase) -> FxFrameOutput {
    let config = FxConfig {
        reduced_motion: case.reduced_motion,
        ..FxConfig::default()
    };
    let mut timeline = FxTimeline::new(config);
    timeline.set_clock(case.start_clock);
    for event in case.events.iter().cloned() {
        let _ = timeline.ingest(event);
    }
    let map = scene(case.tier);
    timeline.update(case.update_clock, &map, case.options)
}

fn q(value: f32) -> f64 {
    if !value.is_finite() {
        return f64::from(value);
    }
    let rounded = (f64::from(value) * 10_000.0).round() / 10_000.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn f(value: f32) -> String {
    format!("{:.4}", q(value))
}

fn hex_color(color: Rgb8) -> String {
    format!("#{:06X}", color.to_rgb_hex())
}

fn bool_str(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

fn optional_bytes(bytes: Option<[u8; 32]>) -> String {
    match bytes {
        Some(bytes) => {
            let mut out = String::with_capacity(64);
            for byte in bytes {
                let _ = write!(out, "{byte:02x}");
            }
            out
        }
        None => "none".to_owned(),
    }
}

fn vec2(value: Vec2) -> String {
    format!("{},{}", f(value.x), f(value.y))
}

fn optional_vec2(value: Option<Vec2>) -> String {
    match value {
        Some(value) => vec2(value),
        None => "none".to_owned(),
    }
}

fn anchor(value: &FxAnchor) -> String {
    format!(
        "cell={} world={} screen={} r={} tier={:?}",
        value.cell_id,
        vec2(value.world),
        vec2(value.screen),
        f(value.radius_px),
        value.tier
    )
}

fn ring(value: &FxRing) -> String {
    format!(
        "center={} r={} stroke={} progress={} alpha={} dashed={} color={}",
        vec2(value.center),
        f(value.radius_px),
        f(value.stroke_px),
        f(value.progress),
        f(value.alpha),
        bool_str(value.dashed),
        hex_color(value.color)
    )
}

fn optional_ring(value: Option<&FxRing>) -> String {
    value.map_or_else(|| "none".to_owned(), ring)
}

fn arc(value: &FxArc) -> String {
    format!(
        "center={} r={} start={} sweep={} width={} progress={} alpha={} dashed={} color={}",
        vec2(value.center),
        f(value.radius_px),
        f(value.start_angle_rad),
        f(value.sweep_rad),
        f(value.width_px),
        f(value.progress),
        f(value.alpha),
        bool_str(value.dashed),
        hex_color(value.color)
    )
}

fn optional_arc(value: Option<&FxArc>) -> String {
    value.map_or_else(|| "none".to_owned(), arc)
}

fn segment(value: &FxSegment) -> String {
    format!(
        "a={} b={} width={} alpha={} color={}",
        vec2(value.a),
        vec2(value.b),
        f(value.width_px),
        f(value.alpha),
        hex_color(value.color)
    )
}

fn segments(values: &[FxSegment]) -> String {
    if values.is_empty() {
        return "none".to_owned();
    }
    values.iter().map(segment).collect::<Vec<_>>().join(" ; ")
}

fn cross(value: &FxCross) -> String {
    format!(
        "center={} size={} rotation={} width={} alpha={} color={}",
        vec2(value.center),
        f(value.size_px),
        f(value.rotation_rad),
        f(value.width_px),
        f(value.alpha),
        hex_color(value.color)
    )
}

fn optional_cross(value: Option<&FxCross>) -> String {
    value.map_or_else(|| "none".to_owned(), cross)
}

fn wedge(value: &FxWedge) -> String {
    format!(
        "base_a={} base_b={} tip={} double={} progress={} alpha={} color={}",
        vec2(value.base_a),
        vec2(value.base_b),
        vec2(value.tip),
        bool_str(value.double_contour),
        f(value.progress),
        f(value.alpha),
        hex_color(value.color)
    )
}

fn optional_wedge(value: Option<&FxWedge>) -> String {
    value.map_or_else(|| "none".to_owned(), wedge)
}

fn shard(value: &FxShard) -> String {
    format!(
        "origin={} dir={} len={} width={} distance={} alpha={} color={}",
        vec2(value.origin),
        vec2(value.direction),
        f(value.length_px),
        f(value.width_px),
        f(value.distance_px),
        f(value.alpha),
        hex_color(value.color)
    )
}

fn shards(values: &[FxShard]) -> String {
    if values.is_empty() {
        return "none".to_owned();
    }
    values.iter().map(shard).collect::<Vec<_>>().join(" ; ")
}

fn glyph(value: &FxGlyph) -> String {
    format!(
        "pos={} glyph={} size={} alpha={} color={}",
        vec2(value.position),
        value.glyph,
        f(value.size_px),
        f(value.alpha),
        hex_color(value.color)
    )
}

fn glyphs(values: &[FxGlyph]) -> String {
    if values.is_empty() {
        return "none".to_owned();
    }
    values.iter().map(glyph).collect::<Vec<_>>().join(" ; ")
}

fn packet(value: &FxPacket) -> String {
    format!(
        "substance={:?} shape={} glyph={} extraction={} from={} to={} pos={} dir={} progress={} intensity={} amount={} size={} alpha={} color={}",
        value.substance,
        value.shape.label(),
        value.glyph,
        bool_str(value.extraction),
        vec2(value.from),
        vec2(value.to),
        vec2(value.position),
        vec2(value.direction),
        f(value.progress),
        value.intensity,
        value.amount_raw,
        f(value.size_px),
        f(value.alpha),
        hex_color(value.color)
    )
}

fn packets(values: &[FxPacket]) -> String {
    if values.is_empty() {
        return "none".to_owned();
    }
    values.iter().map(packet).collect::<Vec<_>>().join(" ; ")
}

fn points(values: &[Vec2]) -> String {
    if values.is_empty() {
        return "none".to_owned();
    }
    values
        .iter()
        .map(|point| vec2(*point))
        .collect::<Vec<_>>()
        .join(" ; ")
}

fn ghost(value: &FxGhostPose) -> String {
    format!(
        "world={} screen={} r={} color={} genome={} alpha={}",
        vec2(value.center_world),
        vec2(value.center_screen),
        f(value.radius_px),
        hex_color(value.color),
        optional_bytes(value.genome),
        f(value.alpha)
    )
}

fn serialize_descriptor(out: &mut String, descriptor: &FxDescriptor) {
    match descriptor {
        FxDescriptor::Attack(value) => {
            let _ = writeln!(
                out,
                "attack kind={:?} source=[{}] target=[{}] contact_from={} contact_to={} contact_dir={} wedge=[{}] ring=[{}] notches=[{}] packets=[{}] mitigated_arc=[{}] ruptured={} shards=[{}] applied_raw={} mitigated_raw={} applied_severity={} mitigated_severity={} energy={} biomass={} membrane={}",
                value.attack_kind,
                anchor(&value.source),
                anchor(&value.target),
                vec2(value.contact_from),
                vec2(value.contact_to),
                vec2(value.contact_direction),
                optional_wedge(value.wedge.as_ref()),
                ring(&value.impact_ring),
                segments(&value.notches),
                packets(&value.packets),
                optional_arc(value.mitigated_arc.as_ref()),
                bool_str(value.ruptured),
                shards(&value.rupture_shards),
                value.applied_raw,
                value.mitigated_raw,
                value.applied_severity.label(),
                value.mitigated_severity.label(),
                value.energy_received_raw,
                value.biomass_raw,
                value.membrane_raw
            );
        }
        FxDescriptor::Damage(value) => {
            let _ = writeln!(
                out,
                "damage kind={:?} shape={} target=[{}] requested={} applied={} envelope={} pigment={} reinforcement={} mitigated={} applied_severity={} mitigated_severity={} mitigated_arc=[{}] applied_arc=[{}] rays=[{}] droplets=[{}] wave=[{}] cross=[{}]",
                value.damage_kind,
                value.shape.label(),
                anchor(&value.target),
                value.requested_raw,
                value.applied_raw,
                value.envelope_mitigated_raw,
                value.pigment_mitigated_raw,
                value.reinforcement_mitigated_raw,
                value.mitigated_raw,
                value.applied_severity.label(),
                value.mitigated_severity.label(),
                optional_arc(value.mitigated_arc.as_ref()),
                optional_arc(value.applied_arc.as_ref()),
                segments(&value.rays),
                segments(&value.droplets),
                optional_arc(value.wave.as_ref()),
                optional_cross(value.cross.as_ref())
            );
        }
        FxDescriptor::Death(value) => {
            let _ = writeln!(
                out,
                "death cause={:?} group={} ghost=[{}] ring=[{}] shards=[{}] cross=[{}] evap=[{}] glyphs=[{}] persistent={} marker={} genome={}",
                value.cause,
                value.group.label(),
                ghost(&value.ghost),
                ring(&value.ring),
                shards(&value.shards),
                optional_cross(value.cross.as_ref()),
                segments(&value.evaporation_strokes),
                glyphs(&value.glyphs),
                bool_str(value.persistent_marker),
                value.marker_label.unwrap_or("none"),
                optional_bytes(value.genome)
            );
        }
        FxDescriptor::Transfer(value) => {
            let _ = writeln!(
                out,
                "transfer substance={:?} shape={} glyph={} source=[{}] target=[{}] bond={} line_start={} line_end={} dir={} amount={} intensity={} packets=[{}] chevrons=[{}] baseline=[{}] arrival=[{}] color={}",
                value.substance,
                value.shape.label(),
                value.glyph,
                anchor(&value.source),
                anchor(&value.target),
                value
                    .bond_id
                    .map_or_else(|| "none".to_owned(), |id| id.to_string()),
                vec2(value.line_start),
                vec2(value.line_end),
                vec2(value.direction),
                value.amount_raw,
                value.intensity,
                packets(&value.packets),
                points(&value.chevrons),
                segment(&value.baseline),
                optional_ring(value.arrival_ring.as_ref()),
                hex_color(value.color)
            );
        }
        FxDescriptor::TransmissionImpulse(value) => {
            let _ = writeln!(
                out,
                "impulse source=[{}] target=[{}] bond={} source_tick={} due_tick={} amplitude={} polarity={} glyph={} filled={} progress={} position={} dir={} radius={} arrival_only={} frozen={} color={}",
                value
                    .source
                    .as_ref()
                    .map_or_else(|| "none".to_owned(), anchor),
                anchor(&value.target),
                value.bond_id,
                value.source_tick,
                value.due_tick,
                value.amplitude_raw,
                value.polarity.label(),
                value.glyph,
                bool_str(value.filled),
                f(value.progress),
                vec2(value.position),
                optional_vec2(value.direction),
                f(value.radius_px),
                bool_str(value.arrival_only),
                bool_str(value.frozen),
                hex_color(value.color)
            );
        }
        FxDescriptor::TransmissionFire(value) => {
            let _ = writeln!(
                out,
                "fire cell=[{}] bond={} before={} threshold={} after={} polarity={} glyph={} filled={} threshold_ratio={} ring=[{}] threshold_ring=[{}] color={}",
                anchor(&value.cell),
                value.bond_id,
                value.potential_before_raw,
                value.threshold_raw,
                value.potential_after_raw,
                value.polarity.label(),
                value.glyph,
                bool_str(value.filled),
                value.threshold_ratio.map_or_else(|| "none".to_owned(), f),
                ring(&value.ring),
                optional_ring(value.threshold_ring.as_ref()),
                hex_color(value.color)
            );
        }
        FxDescriptor::TransmissionPlasticity(value) => {
            let _ = writeln!(
                out,
                "plasticity cell={} bond={} midpoint={} dir={} old={} new={} delta={} strengthened={} energy={} glyph={} size={} alpha={} color={}",
                value.cell_id,
                value.bond_id,
                vec2(value.midpoint),
                vec2(value.direction),
                value.old_weight_raw,
                value.new_weight_raw,
                value.delta_raw,
                bool_str(value.strengthened),
                value.energy_spent_raw,
                value.glyph,
                f(value.size_px),
                f(value.alpha),
                hex_color(value.color)
            );
        }
        FxDescriptor::SignalEmit(value) => {
            let rings = value.rings.iter().map(ring).collect::<Vec<_>>().join(" ; ");
            let _ = writeln!(
                out,
                "signal emitter=[{}] channel={} strength={} rings=[{}] glyph={} color={}",
                anchor(&value.emitter),
                value.channel,
                value.strength_raw,
                if rings.is_empty() { "none" } else { &rings },
                value.glyph,
                hex_color(value.color)
            );
        }
    }
}

fn serialize_instance(out: &mut String, instance: &FxInstance) {
    let _ = writeln!(
        out,
        "instance event={},{},{},{},{} kind={:?} palette={} progress={} eased={} easing={:?} alpha={} severity={} lod={:?} reduced={} frozen={} glyph={} label={} color={}",
        instance.event_id.world_id,
        instance.event_id.world_epoch,
        instance.event_id.branch_id,
        instance.event_id.tick,
        instance.event_id.sequence,
        instance.kind,
        instance.palette_version,
        f(instance.progress),
        f(instance.eased_progress),
        instance.easing,
        f(instance.alpha),
        instance.severity.label(),
        instance.lod,
        bool_str(instance.reduced_motion),
        bool_str(instance.frozen),
        instance.glyph,
        instance.label,
        hex_color(instance.color)
    );
    let _ = writeln!(out, "short_description={}", instance.short_description);
    let _ = writeln!(out, "aria_text={}", instance.aria_text);
    serialize_descriptor(out, &instance.descriptor);
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xCBF2_9CE4_8422_2325u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    hash
}

fn build_manifest() -> String {
    let mut out = String::new();
    out.push_str("# vitagene-render fx goldens v1\n");
    out.push_str(&format!(
        "# palette_version={} default_budget={} flash_limit_per_cell_per_second={} flash_window_ms={} coalesce_window_ms={}\n",
        FX_PALETTE_VERSION,
        FX_DEFAULT_ACTIVE_BUDGET,
        FX_MAX_FLASHES_PER_CELL_PER_SECOND,
        FX_FLASH_WINDOW_MS,
        FX_COALESCE_WINDOW_MS
    ));
    for case in golden_cases() {
        let output = run_case(&case);
        let mut block = String::new();
        let _ = writeln!(block, "tier={:?}", case.tier);
        let _ = writeln!(block, "reduced_motion={}", bool_str(case.reduced_motion));
        let _ = writeln!(
            block,
            "clocks=start({},{},{}),update({},{},{})",
            case.start_clock.now_ms,
            case.start_clock.tick,
            bool_str(case.start_clock.paused),
            case.update_clock.now_ms,
            case.update_clock.tick,
            bool_str(case.update_clock.paused)
        );
        let _ = writeln!(
            block,
            "frame effective_ms={} effective_tick={} paused={} reduced={} palette={} instances={} unavailable={} stats(active={},emitted={},expired={},evicted={},coalesced={},culled={},suppressed_lod={},flash_suppressed={},unavailable={})",
            output.effective_now_ms,
            output.effective_tick,
            bool_str(output.paused),
            bool_str(output.reduced_motion),
            output.palette_version,
            output.instances.len(),
            output.unavailable.len(),
            output.stats.active_effects,
            output.stats.emitted_instances,
            output.stats.expired,
            output.stats.evicted,
            output.stats.coalesced,
            output.stats.culled_offscreen,
            output.stats.suppressed_lod,
            output.stats.flashes_suppressed,
            output.stats.unavailable
        );
        for instance in &output.instances {
            serialize_instance(&mut block, instance);
        }
        for unavailable in &output.unavailable {
            let _ = writeln!(
                block,
                "unavailable event={},{},{},{},{} type={} reason={}",
                unavailable.event_id.world_id,
                unavailable.event_id.world_epoch,
                unavailable.event_id.branch_id,
                unavailable.event_id.tick,
                unavailable.event_id.sequence,
                unavailable.event_type.label(),
                unavailable.reason.label()
            );
        }
        let digest = fnv1a64(block.as_bytes());
        let _ = writeln!(out, "[case {}] fnv1a64={digest:016x}", case.id);
        out.push_str(&block);
        out.push('\n');
    }
    out
}

#[test]
fn fx_golden_manifest_covers_matrix_and_matches() {
    let dir = goldens_dir();
    let path = dir.join("manifest.txt");
    let manifest = build_manifest();
    if update_goldens() {
        fs::create_dir_all(&dir).expect("create fx golden directory");
        fs::write(&path, manifest.as_bytes()).expect("write fx golden manifest");
    } else {
        let expected = fs::read(&path).unwrap_or_else(|error| {
            panic!(
                "missing golden {}: {error}; run UPDATE_VITAGENE_GOLDENS=1 cargo test -p vitagene-render --test fx_goldens",
                path.display()
            )
        });
        assert_eq!(
            manifest.as_bytes(),
            expected.as_slice(),
            "fx golden manifest mismatch; regenerate with UPDATE_VITAGENE_GOLDENS=1"
        );
    }

    let ids: Vec<&str> = golden_cases().iter().map(|case| case.id).collect();
    for required in [
        "attack_puncture_near",
        "attack_digest_near",
        "damage_contact_two_layers",
        "damage_toxin_two_layers",
        "damage_photo_two_layers",
        "damage_thermal_two_layers",
        "death_rupture",
        "death_damage_limit",
        "death_toxin",
        "death_starvation",
        "death_biomass",
        "death_environmental",
        "death_user_command",
        "transfer_N_forward_i1",
        "transfer_F_forward_i2",
        "transfer_B_reverse_i3",
        "transfer_M_forward_i2",
        "transfer_D_reverse_i3",
        "transfer_X_forward_i1",
        "impulse_excite_midflight",
        "impulse_inhibit_midflight",
        "impulse_late_arrival_marker",
        "fire_excite",
        "fire_inhibit",
        "plasticity_strengthen",
        "plasticity_weaken",
        "signal_emit_near",
        "signal_emit_mid",
        "reduced_attack_digest",
        "reduced_damage_toxin",
        "reduced_death_rupture",
        "reduced_transfer_f",
        "reduced_impulse_excite",
        "reduced_fire_inhibit",
        "reduced_plasticity_strengthen",
        "reduced_signal_emit",
    ] {
        assert!(ids.contains(&required), "missing golden case {required}");
    }
    assert!(manifest.contains("# palette_version=1"));
    assert!(manifest.contains("attack_puncture_far_lod_suppressed]"));
    assert!(manifest.contains("suppressed_lod=1"));
}

#[test]
fn fx_goldens_are_stable_across_repeated_runs() {
    let first = build_manifest();
    let second = build_manifest();
    assert_eq!(first, second, "golden manifest must be reproducible");
}
