use vitagene_render::{
    CellColorMode, CellLifecycleStatus, CellVisualInput, DamageSeverity, FieldRange, FieldScale,
    FieldUnavailableReason, ObservedBehavior, RawFieldLayer, RenderFieldLayer, Vec2, VisualPattern,
    WorldRect, arrowhead_points, bond_overlay_availability, bond_tension_ratio,
    build_field_overlays_from_render_layers, build_field_overlays_raw, build_raw_field_heatmap,
    build_render_field_heatmap, compute_cell_visual, contains_role_class_label,
    damage_fraction_from_integrity, directional_chevron_points, energy_fraction, field_ramp_color,
    genome_color, genome_palette_slot, normalize_absolute, signal_pulse_point, stable_visual_hash,
};

fn raw_layer(
    id: u32,
    field_id: u16,
    layer: u16,
    values: Vec<i32>,
    range: FieldRange,
) -> RawFieldLayer {
    let width = u16::try_from(values.len()).unwrap_or(1);
    RawFieldLayer {
        id,
        bounds: WorldRect::new(-10.0, -10.0, 10.0, 10.0),
        width,
        height: 1,
        values_q16_16: values,
        opacity: 0.5,
        field_id,
        layer,
        channel: 3,
        units: Some("mg/L".to_string()),
        range,
        scale: FieldScale::Absolute,
        derived: false,
        tick: 7,
    }
}

#[test]
fn absolute_scale_normalizes_clamps_and_handles_degenerate_ranges() {
    let range = FieldRange::new(-65_536, 327_680);
    assert_eq!(normalize_absolute(-65_536, range), Some(0.0));
    assert_eq!(normalize_absolute(327_680, range), Some(1.0));
    let middle = normalize_absolute(131_072, range).unwrap();
    assert!((middle - 0.5).abs() < 1e-6);
    assert_eq!(normalize_absolute(-1_000_000, range), Some(0.0));
    assert_eq!(normalize_absolute(1_000_000, range), Some(1.0));

    assert_eq!(
        normalize_absolute(5, FieldRange::new(10, 0)),
        None,
        "min > max must not normalize"
    );
    assert_eq!(
        normalize_absolute(42, FieldRange::new(42, 42)),
        Some(0.5),
        "flat range maps to a flat neutral value without dividing by zero"
    );
}

#[test]
fn field_heatmap_carries_full_legend_and_deterministic_pixels() {
    let mut layer = raw_layer(
        1,
        12,
        3,
        vec![-65_536, 327_680],
        FieldRange::new(-65_536, 327_680),
    );
    layer.channel = 7;
    layer.derived = true;
    layer.tick = 9;
    layer.opacity = 0.4;
    let heatmap = build_raw_field_heatmap(&layer, 10).expect("valid absolute layer");
    assert_eq!(heatmap.width, 2);
    assert_eq!(heatmap.height, 1);
    assert_eq!(heatmap.rgba.len(), 2 * 4);

    let dark = field_ramp_color(0.0);
    let bright = field_ramp_color(1.0);
    assert_ne!(dark, bright, "ramp must increase brightness");
    let alpha = (0.4_f32 * 255.0).round() as u8;
    assert_eq!(&heatmap.rgba[0..4], &[dark.r, dark.g, dark.b, alpha]);
    assert_eq!(&heatmap.rgba[4..8], &[bright.r, bright.g, bright.b, alpha]);

    let legend = &heatmap.legend;
    assert_eq!(legend.field_id, 12);
    assert_eq!(legend.layer, 3);
    assert_eq!(legend.channel, 7);
    assert_eq!(legend.units_label, "mg/L");
    assert_eq!(legend.units.as_deref(), Some("mg/L"));
    assert_eq!(legend.range, FieldRange::new(-65_536, 327_680));
    assert_eq!(legend.scale, FieldScale::Absolute);
    assert_eq!(legend.scale_label, "ABSOLUTE");
    assert!(legend.derived);
    assert_eq!(legend.tick, 9);
    assert!(legend.stale, "frame tick 10 differs from layer tick 9");
    assert_eq!(legend.palette_version, 1);

    let title = legend.format_title();
    assert!(title.contains("FIELD 12/3"));
    assert!(title.contains("CH 7"));
    assert!(title.contains("PALETTE v1"));
    let metadata = legend.format_metadata();
    assert!(metadata.contains("mg/L"));
    assert!(metadata.contains("ABSOLUTE"));
    assert!(metadata.contains("-65536..327680"));
    assert!(metadata.contains("DERIVED YES"));
    assert!(metadata.contains("TICK 9"));
    assert!(metadata.contains("STALE"));
    assert!(legend.format_line().contains("mg/L"));

    // Same tick clears the stale marker; PNG encoding is deterministic.
    let fresh = build_raw_field_heatmap(&layer, 9).unwrap();
    assert!(!fresh.legend.stale);
    assert_eq!(fresh.to_png_rgba(), heatmap.to_png_rgba());
}

#[test]
fn missing_units_are_unavailable_not_invented() {
    let mut layer = raw_layer(1, 4, 0, vec![0, 65_536], FieldRange::new(0, 65_536));
    layer.units = None;
    let heatmap = build_raw_field_heatmap(&layer, 7).unwrap();
    assert_eq!(heatmap.legend.units, None);
    assert_eq!(heatmap.legend.units_label, "Unavailable (raw Q16.16)");
    assert!(heatmap.legend.units_label.contains("raw Q16.16"));
    assert!(heatmap.legend.range_label.contains("raw 0..65536"));

    layer.units = Some("   ".to_string());
    let blank = build_raw_field_heatmap(&layer, 7).unwrap();
    assert_eq!(blank.legend.units, None);
    assert_eq!(blank.legend.units_label, "Unavailable (raw Q16.16)");
}

#[test]
fn invalid_or_reserved_field_metadata_is_unavailable_without_pixels() {
    let base = raw_layer(1, 2, 1, vec![0, 1], FieldRange::new(0, 10));

    let mut bad_range = base.clone();
    bad_range.range = FieldRange::new(10, 0);
    assert!(matches!(
        build_raw_field_heatmap(&bad_range, 7).unwrap_err().reason,
        FieldUnavailableReason::InvalidRange { .. }
    ));

    for scale in [FieldScale::Relative, FieldScale::Log] {
        let mut reserved = base.clone();
        reserved.scale = scale;
        let err = build_raw_field_heatmap(&reserved, 7).unwrap_err();
        assert!(matches!(
            err.reason,
            FieldUnavailableReason::ReservedScale(_)
        ));
        assert!(err.message().contains("reserved"));
    }

    let mut mismatch = base.clone();
    mismatch.values_q16_16.pop();
    assert!(matches!(
        build_raw_field_heatmap(&mismatch, 7).unwrap_err().reason,
        FieldUnavailableReason::ValueCountMismatch { .. }
    ));

    let mut zero_dim = base.clone();
    zero_dim.width = 0;
    assert!(matches!(
        build_raw_field_heatmap(&zero_dim, 7).unwrap_err().reason,
        FieldUnavailableReason::InvalidDimensions
    ));

    let mut bad_bounds = base.clone();
    bad_bounds.bounds = WorldRect::new(10.0, 0.0, 0.0, 10.0);
    assert!(matches!(
        build_raw_field_heatmap(&bad_bounds, 7).unwrap_err().reason,
        FieldUnavailableReason::InvalidBounds
    ));

    for opacity in [0.0, f32::NAN] {
        let mut bad_opacity = base.clone();
        bad_opacity.opacity = opacity;
        assert!(matches!(
            build_raw_field_heatmap(&bad_opacity, 7).unwrap_err().reason,
            FieldUnavailableReason::InvalidOpacity
        ));
    }

    let mut too_large = base.clone();
    too_large.width = 513;
    too_large.height = 512;
    assert!(matches!(
        build_raw_field_heatmap(&too_large, 7).unwrap_err().reason,
        FieldUnavailableReason::TooLarge { .. }
    ));
}

#[test]
fn field_overlay_plan_limits_to_one_or_two_layers_deterministically() {
    let layers: Vec<RawFieldLayer> = [30, 10, 20]
        .into_iter()
        .map(|field_id| {
            raw_layer(
                u32::from(field_id),
                field_id,
                field_id / 10,
                vec![65_536],
                FieldRange::new(0, 65_536),
            )
        })
        .collect();

    let plan = build_field_overlays_raw(&layers, 7, 2);
    assert_eq!(plan.max_layers, 2);
    assert_eq!(plan.requested_layers, 3);
    assert_eq!(
        plan.active
            .iter()
            .map(|heatmap| heatmap.legend.field_id)
            .collect::<Vec<_>>(),
        vec![10, 20]
    );
    assert_eq!(plan.skipped_due_to_limit, vec![(30, 3)]);
    assert!(plan.unavailable.is_empty());
    assert!(plan.summary().contains("limit 2/2"));

    // Input permutation does not change the selected layers.
    let mut reversed = layers.clone();
    reversed.reverse();
    let plan_reversed = build_field_overlays_raw(&reversed, 7, 2);
    assert_eq!(
        plan_reversed
            .active
            .iter()
            .map(|heatmap| heatmap.legend.field_id)
            .collect::<Vec<_>>(),
        vec![10, 20]
    );

    // The limit is clamped to 1..=2.
    let one = build_field_overlays_raw(&layers, 7, 0);
    assert_eq!(one.max_layers, 1);
    assert_eq!(one.active.len(), 1);
    let two = build_field_overlays_raw(&layers, 7, 99);
    assert_eq!(two.max_layers, 2);
    assert_eq!(two.active.len(), 2);

    // Invalid layers are reported separately and never draw pixels.
    let mut with_bad = layers.clone();
    let mut bad = raw_layer(99, 99, 9, vec![65_536], FieldRange::new(0, 65_536));
    bad.scale = FieldScale::Log;
    with_bad.push(bad);
    let plan = build_field_overlays_raw(&with_bad, 7, 2);
    assert_eq!(plan.active.len(), 2);
    assert_eq!(plan.unavailable.len(), 1);
    assert_eq!(plan.unavailable[0].field_id, 99);
    assert!(plan.summary().contains("1 unavailable"));
}

#[test]
fn normalized_render_field_layers_build_heatmaps_through_the_same_contract() {
    let layer = RenderFieldLayer {
        id: 5,
        bounds: WorldRect::new(-10.0, -10.0, 10.0, 10.0),
        width: 2,
        height: 1,
        values: vec![0, 255],
        opacity: 0.5,
        field_id: 12,
        layer: 3,
        channel: 4,
        units: "raw-units".to_string(),
        range: FieldRange::new(0, 65_536),
        scale: FieldScale::Absolute,
        derived: true,
        tick: 100,
    };
    let heatmap = build_render_field_heatmap(&layer, 100).unwrap();
    assert_eq!(heatmap.rgba.len(), 8);
    let dark = field_ramp_color(0.0);
    let bright = field_ramp_color(1.0);
    assert_eq!(heatmap.rgba[0], dark.r);
    assert_eq!(heatmap.rgba[4], bright.r);
    assert_eq!(heatmap.legend.units_label, "raw-units");
    assert!(heatmap.legend.derived);
    assert!(!heatmap.legend.stale);

    let mut reserved = layer.clone();
    reserved.scale = FieldScale::Relative;
    let plan = build_field_overlays_from_render_layers(&[reserved], 100, 2);
    assert!(plan.active.is_empty());
    assert_eq!(plan.unavailable.len(), 1);
    assert!(plan.summary().contains("UNAVAILABLE"));
    assert!(plan.summary().contains("reserved"));
}

#[test]
fn field_pixels_project_world_rows_top_first_and_preserve_x_alpha_and_channels() {
    let source = RenderFieldLayer {
        width: 2,
        height: 3,
        bounds: WorldRect::new(0.0, 0.0, 2.0, 3.0),
        values: vec![0, 32, 64, 96, 128, 255],
        range: FieldRange::new(0, 255),
        opacity: 0.5,
        tick: 7,
        ..Default::default()
    };
    let plan = vitagene_render::field_overlay::plan_render_field_overlays([&source], 8, 2);
    assert_eq!(plan.active.len(), 1);
    let planned = &plan.active[0];
    assert!(std::ptr::eq(planned.source(), &source));
    assert!(planned.legend.stale);
    let bgra = planned.bgra8();
    let heatmap = build_render_field_heatmap(&source, 8).unwrap();
    assert_eq!(heatmap.legend, planned.legend);
    let mut raw = raw_layer(
        0,
        0,
        0,
        source.values.iter().copied().map(i32::from).collect(),
        source.range,
    );
    raw.width = source.width;
    raw.height = source.height;
    assert_eq!(build_raw_field_heatmap(&raw, 8).unwrap().rgba, heatmap.rgba);
    assert_eq!(bgra.len(), 2 * 3 * 4);
    for (index, sample) in [128u8, 255, 64, 96, 0, 32].into_iter().enumerate() {
        let rgb = field_ramp_color(f32::from(sample) / 255.0);
        let pixel = index * 4..index * 4 + 4;
        assert_eq!(&bgra[pixel.clone()], &[rgb.b, rgb.g, rgb.r, 128]);
        assert_eq!(&heatmap.rgba[pixel], &[rgb.r, rgb.g, rgb.b, 128]);
    }
}

#[test]
fn field_metadata_plan_applies_rectangular_pixel_budget_before_generating_pixels() {
    let mut source = RenderFieldLayer {
        width: 1024,
        height: 256,
        bounds: WorldRect::new(0.0, 0.0, 1024.0, 256.0),
        values: vec![0; vitagene_render::MAX_FIELD_HEATMAP_PIXELS],
        opacity: 1.0,
        ..Default::default()
    };
    let plan = vitagene_render::field_overlay::plan_render_field_overlays([&source], 0, 2);
    assert!(plan.has_active());
    source.width = 1025;
    let rejected = vitagene_render::field_overlay::plan_render_field_overlays([&source], 0, 2);
    assert!(!rejected.has_active());
    assert_eq!(
        rejected.unavailable[0].reason,
        FieldUnavailableReason::TooLarge {
            width: 1025,
            height: 256,
        }
    );
}

#[test]
fn two_full_512_heatmaps_keep_pixels_and_legends_separate() {
    let layer = |id, intensity| RenderFieldLayer {
        field_id: id,
        width: 512,
        height: 512,
        bounds: WorldRect::new(0.0, 0.0, 512.0, 512.0),
        values: vec![intensity; 512 * 512],
        opacity: 1.0,
        range: FieldRange::new(0, 255),
        tick: 100 + u64::from(id),
        ..Default::default()
    };
    let fields = [layer(1, 255), layer(0, 0)];
    let plan = build_field_overlays_from_render_layers(&fields, 101, 2);
    assert_eq!(plan.active.len(), 2);
    assert!(plan.unavailable.is_empty());
    assert!(plan.skipped_due_to_limit.is_empty());
    for (index, image) in plan.active.iter().enumerate() {
        assert_eq!(image.legend.field_id, index as u16);
        assert_eq!(image.legend.stale, index == 0);
        assert_eq!((image.width, image.height), (512, 512));
        assert_eq!(image.rgba.len(), 1024 * 1024);
        let color = field_ramp_color(index as f32);
        let pixel = [color.r, color.g, color.b, 255];
        assert_eq!(&image.rgba[..4], &pixel);
        assert_eq!(&image.rgba[image.rgba.len() - 4..], &pixel);
    }
}

#[test]
fn genome_colour_is_deterministic_versioned_and_never_role_based() {
    let digest = [0x11_u8; 32];
    let slot = genome_palette_slot(&digest, 1);
    assert_eq!(slot, genome_palette_slot(&digest, 1));
    assert_eq!(genome_color(&digest, 1), genome_color(&digest, 1));
    assert_eq!(
        stable_visual_hash(b"vitagene-genome-color", 1, &digest),
        stable_visual_hash(b"vitagene-genome-color", 1, &digest)
    );
    assert_ne!(
        stable_visual_hash(b"vitagene-genome-color", 1, &digest),
        stable_visual_hash(b"vitagene-genome-color", 2, &digest)
    );
    assert_ne!(
        genome_palette_slot(&digest, 1),
        genome_palette_slot(&digest, 2),
        "palette_version must be an explicit visual change"
    );

    let style = compute_cell_visual(
        CellColorMode::GenomeHash,
        CellVisualInput {
            genome_digest: Some(digest),
            ..CellVisualInput::default()
        },
    );
    assert!(style.available);
    assert_eq!(style.mode, CellColorMode::GenomeHash);
    assert_eq!(style.palette_version, 1);
    assert_eq!(style.color, genome_color(&digest, 1));
    assert!(style.label.contains("GENOME 11111111"));
    assert!(style.label.contains("palette v1"));
    assert_eq!(style.glyph, "◈");
    assert_eq!(style.pattern, VisualPattern::Solid);
    assert!(!contains_role_class_label(&style.label));

    let missing = compute_cell_visual(CellColorMode::GenomeHash, CellVisualInput::default());
    assert!(!missing.available);
    assert!(missing.unavailable_reason.is_some());
    assert!(missing.label.contains("Unavailable"));
    assert_eq!(missing.pattern, VisualPattern::DashedRing);
}

#[test]
fn energy_mode_uses_raw_over_emax_and_reports_missing_capacity() {
    assert_eq!(energy_fraction(50, 100), Some(0.5));
    assert_eq!(energy_fraction(200, 100), Some(1.0));
    assert_eq!(energy_fraction(-5, 100), Some(0.0));
    assert_eq!(energy_fraction(50, 0), None);
    assert_eq!(energy_fraction(50, -1), None);

    let style = compute_cell_visual(
        CellColorMode::EnergyRawEmax,
        CellVisualInput {
            energy_q16_16: Some(50),
            energy_capacity_q16_16: Some(100),
            ..CellVisualInput::default()
        },
    );
    assert!(style.available);
    assert!(style.label.contains("raw 50"));
    assert!(style.label.contains("E_max 100"));
    assert!(style.label.contains("50.0%"));
    assert_eq!(style.glyph, "E");
    assert_eq!(style.pattern, VisualPattern::Ring);
    assert!(!contains_role_class_label(&style.label));

    let no_capacity = compute_cell_visual(
        CellColorMode::EnergyRawEmax,
        CellVisualInput {
            energy_q16_16: Some(50),
            energy_capacity_q16_16: None,
            ..CellVisualInput::default()
        },
    );
    assert!(!no_capacity.available);
    assert!(no_capacity.label.contains("raw 50"));
    assert!(no_capacity.label.contains("E_max Unavailable"));
    assert!(!no_capacity.label.contains('%'));
    assert_eq!(no_capacity.pattern, VisualPattern::DashedRing);
    assert_eq!(
        no_capacity.unavailable_reason,
        Some("Energy capacity (E_max) unavailable")
    );

    let invalid_capacity = compute_cell_visual(
        CellColorMode::EnergyRawEmax,
        CellVisualInput {
            energy_q16_16: Some(50),
            energy_capacity_q16_16: Some(0),
            ..CellVisualInput::default()
        },
    );
    assert!(!invalid_capacity.available);
    assert!(invalid_capacity.label.contains("E_max invalid"));

    let no_energy = compute_cell_visual(CellColorMode::EnergyRawEmax, CellVisualInput::default());
    assert!(!no_energy.available);
    assert!(no_energy.label.contains("ENERGY Unavailable"));
}

#[test]
fn damage_and_mutation_use_separate_channels() {
    assert_eq!(damage_fraction_from_integrity(65_536), 0.0);
    assert!((damage_fraction_from_integrity(32_768) - 0.5).abs() < 1e-6);
    assert_eq!(damage_fraction_from_integrity(0), 1.0);
    assert_eq!(damage_fraction_from_integrity(-100), 1.0);
    assert_eq!(DamageSeverity::from_fraction(0.0), DamageSeverity::None);
    assert_eq!(DamageSeverity::from_fraction(0.1), DamageSeverity::Mild);
    assert_eq!(
        DamageSeverity::from_fraction(0.5),
        DamageSeverity::Pronounced
    );
    assert_eq!(DamageSeverity::from_fraction(0.9), DamageSeverity::Critical);

    let damaged = compute_cell_visual(
        CellColorMode::DamageVsMutation,
        CellVisualInput {
            integrity_q16_16: Some(32_768),
            mutation_marker: Some(true),
            ..CellVisualInput::default()
        },
    );
    assert!(damaged.available);
    assert!(damaged.label.contains("DAMAGE 50%"));
    assert!(damaged.label.contains("pronounced"));
    assert_eq!(damaged.glyph, "▲");
    assert_eq!(damaged.pattern, VisualPattern::SegmentedRing);
    assert_eq!(damaged.secondary_glyph, Some("✦"));
    assert!(
        damaged
            .secondary_label
            .as_deref()
            .unwrap()
            .contains("MUTATION")
    );
    assert!(
        damaged
            .secondary_label
            .as_deref()
            .unwrap()
            .contains("not damage")
    );
    assert_ne!(damaged.color, damaged.secondary_color.unwrap());

    let undamaged = compute_cell_visual(
        CellColorMode::DamageVsMutation,
        CellVisualInput {
            integrity_q16_16: Some(65_536),
            mutation_marker: Some(false),
            ..CellVisualInput::default()
        },
    );
    assert!(undamaged.available);
    assert!(undamaged.label.contains("DAMAGE 0%"));
    assert_eq!(undamaged.glyph, "✓");
    assert_eq!(undamaged.secondary_glyph, Some("○"));
    assert!(
        undamaged
            .secondary_label
            .as_deref()
            .unwrap()
            .contains("NO MUTATION")
    );

    let missing = compute_cell_visual(CellColorMode::DamageVsMutation, CellVisualInput::default());
    assert!(!missing.available);
    assert!(missing.label.contains("DAMAGE Unavailable"));
    assert!(
        missing
            .secondary_label
            .as_deref()
            .unwrap()
            .contains("MUTATION Unavailable")
    );
    assert_eq!(missing.pattern, VisualPattern::DashedRing);
}

#[test]
fn observed_behaviour_labels_are_observable_and_never_roles() {
    assert!(!ObservedBehavior::ALL.is_empty());
    for (index, behavior) in ObservedBehavior::ALL.iter().enumerate() {
        assert!(!behavior.label().is_empty());
        assert!(!behavior.glyph().is_empty());
        assert!(!behavior.pattern().label().is_empty());
        assert!(!contains_role_class_label(behavior.label()));
        assert!(!contains_role_class_label(behavior.glyph()));
        let style = compute_cell_visual(
            CellColorMode::ObservedBehavior,
            CellVisualInput {
                observed_behavior: Some(*behavior),
                ..CellVisualInput::default()
            },
        );
        assert!(
            style.available,
            "behavior index {index} should be available"
        );
        assert!(style.label.contains(behavior.label()));
        assert_eq!(style.glyph, behavior.glyph());
        assert_eq!(style.pattern, behavior.pattern());
        assert!(!contains_role_class_label(&style.label));
    }

    let unavailable =
        compute_cell_visual(CellColorMode::ObservedBehavior, CellVisualInput::default());
    assert!(!unavailable.available);
    assert!(unavailable.label.contains("Unavailable"));
    assert!(unavailable.label.contains("roles are never inferred"));
    assert!(!contains_role_class_label(&unavailable.label));
    assert_eq!(unavailable.pattern, VisualPattern::DashedRing);
}

#[test]
fn lifecycle_and_modes_are_non_color_only_and_never_role_classes() {
    assert_eq!(CellColorMode::ALL.len(), 5);
    let mut mode = CellColorMode::GenomeHash;
    for _ in 0..CellColorMode::ALL.len() {
        assert!(!mode.label().is_empty());
        assert!(!mode.glyph().is_empty());
        assert!(!mode.description().is_empty());
        assert!(!contains_role_class_label(mode.label()));
        assert!(!contains_role_class_label(mode.description()));
        mode = mode.next();
    }
    assert_eq!(mode, CellColorMode::GenomeHash);

    for status in CellLifecycleStatus::ALL {
        assert!(!status.label().is_empty());
        assert!(!status.glyph().is_empty());
        assert!(!status.pattern().label().is_empty());
        assert!(!contains_role_class_label(status.label()));
    }
    assert_eq!(CellLifecycleStatus::default(), CellLifecycleStatus::Unknown);
    assert!(!CellLifecycleStatus::Unknown.is_available());
    assert!(CellLifecycleStatus::Alive.is_available());
    assert_ne!(
        CellLifecycleStatus::Alive.pattern(),
        CellLifecycleStatus::Dead.pattern()
    );
    assert_ne!(
        CellLifecycleStatus::Alive.glyph(),
        CellLifecycleStatus::Dividing.glyph()
    );
}

#[test]
fn bond_overlay_availability_and_directional_geometry_are_honest() {
    assert_eq!(bond_tension_ratio(50, 100), Some(0.5));
    assert_eq!(bond_tension_ratio(-150, 100), Some(1.0));
    assert_eq!(bond_tension_ratio(50, 0), None);
    assert_eq!(bond_tension_ratio(50, -10), None);

    let unavailable = bond_overlay_availability(false, None, None, false, false);
    for line in unavailable.lines() {
        assert!(
            line.contains("Unavailable"),
            "missing DTO data must be explicit: {line}"
        );
    }
    assert!(unavailable.tension.contains("strain"));
    assert!(unavailable.tension.contains("not tension"));

    let available = bond_overlay_availability(true, Some(5), Some(10), true, true);
    assert!(available.endpoints.contains("supplied"));
    assert!(available.tension.contains("available"));
    assert!(available.signal.contains("available"));
    assert!(available.transport.contains("available"));

    let a = Vec2::new(0.0, 0.0);
    let b = Vec2::new(10.0, 0.0);
    let chevrons = directional_chevron_points(a, b, 3);
    assert_eq!(chevrons.len(), 3);
    assert!((chevrons[0].x - 2.5).abs() < 1e-5);
    assert!((chevrons[1].x - 5.0).abs() < 1e-5);
    assert!((chevrons[2].x - 7.5).abs() < 1e-5);
    assert!(chevrons.iter().all(|p| p.y.abs() < 1e-5));
    assert_eq!(directional_chevron_points(a, b, 0).len(), 1);
    assert_eq!(directional_chevron_points(a, b, 100).len(), 8);
    assert!(directional_chevron_points(a, a, 3).is_empty());

    let pulse = signal_pulse_point(a, b, 0.25);
    assert!((pulse.x - 2.5).abs() < 1e-5);
    assert!((signal_pulse_point(a, b, -1.0).x - 0.0).abs() < 1e-6);
    assert!((signal_pulse_point(a, b, 5.0).x - 10.0).abs() < 1e-6);
    assert!((signal_pulse_point(a, b, f32::NAN).x - 0.0).abs() < 1e-6);

    let head = arrowhead_points(a, b, b, 2.0).expect("valid arrowhead");
    assert!((head[0].x - 10.0).abs() < 1e-5);
    assert!((head[0].y - 0.0).abs() < 1e-5);
    assert!((head[1].x - 8.0).abs() < 1e-5);
    assert!((head[1].y - 1.0).abs() < 1e-5);
    assert!((head[2].x - 8.0).abs() < 1e-5);
    assert!((head[2].y + 1.0).abs() < 1e-5);
    assert!(arrowhead_points(a, a, a, 2.0).is_none());
}
