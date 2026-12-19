//! Golden tests for genome-driven visual phenotype rendering (VIT-84).

use vitagene_render::{
    Camera, CellColorMode, CellVisualInput, CellWallShape, LOD_MIN_SHAPE_PX, LodConfig, LodTier,
    PHENOTYPE_PALETTE_VERSION, PhenotypeLoci, PhenotypeShapeDetail, PhenotypeVisual, RenderCell,
    ViewSize, VisualPattern, WorldSnapshot, build_view_frame, build_view_frame_interpolated,
    compute_cell_visual, phenotype_boundary, phenotype_rgb8,
};

fn viewport() -> ViewSize {
    ViewSize::new(400.0, 300.0)
}

fn loci(shape_class: u8) -> PhenotypeLoci {
    PhenotypeLoci {
        pigment_warm: 32768,
        pigment_cool: 16384,
        pigment_dark: 8192,
        pigment_sat: 49152,
        wall_thickness: 32768,
        wall_waviness: 32768,
        shape_class,
        shape_param: 0,
    }
}

fn visual(shape_class: u8) -> PhenotypeVisual {
    PhenotypeVisual::from_loci(&loci(shape_class))
}

fn radii(points: &[vitagene_render::Vec2]) -> Vec<f32> {
    points.iter().map(|p| p.x.hypot(p.y)).collect()
}

#[test]
fn phenotype_rgb_golden_vectors_and_smooth_pigment_variation() {
    assert_eq!(
        phenotype_rgb8(&PhenotypeLoci::default()),
        [128, 128, 128],
        "neutral default phenotype colour"
    );
    assert_eq!(
        phenotype_rgb8(&PhenotypeLoci {
            pigment_warm: 65_535,
            pigment_sat: 65_535,
            ..PhenotypeLoci::default()
        }),
        [255, 255, 187]
    );
    assert_eq!(
        phenotype_rgb8(&PhenotypeLoci {
            pigment_cool: 65_535,
            pigment_sat: 65_535,
            ..PhenotypeLoci::default()
        }),
        [181, 255, 255]
    );
    assert_eq!(
        phenotype_rgb8(&PhenotypeLoci {
            pigment_warm: 65_535,
            pigment_cool: 65_535,
            pigment_dark: 65_535,
            pigment_sat: 65_535,
            ..PhenotypeLoci::default()
        }),
        [109, 129, 110]
    );
    assert_eq!(
        phenotype_rgb8(&loci(0)),
        [193, 177, 158],
        "mixed warm/cool/dark/sat golden colour"
    );

    // Smooth dependence: small pigment shifts give a subtle shift rather than
    // a completely different palette slot (unlike a digest hash).
    let base = phenotype_rgb8(&loci(0));
    let near = phenotype_rgb8(&PhenotypeLoci {
        pigment_warm: loci(0).pigment_warm.saturating_add(3277), // +5%
        ..loci(0)
    });
    assert_ne!(base, near);
    let max_delta = base
        .iter()
        .zip(near.iter())
        .map(|(a, b)| i32::from(*a).abs_diff(i32::from(*b)) as u8)
        .max()
        .unwrap_or(0);
    assert!(
        max_delta <= 16,
        "5% pigment shift should be subtle, got delta {max_delta}"
    );

    let from_loci = PhenotypeVisual::from_loci(&loci(0));
    assert_eq!(from_loci.rgb8, base);
    assert_eq!(from_loci.palette_version, PHENOTYPE_PALETTE_VERSION);
    assert_eq!(from_loci.color().to_rgb_hex(), 0xC1B19E);
}

#[test]
fn five_shape_boundary_golden_and_waviness_zero_is_round() {
    let r = 20.0_f32;
    let param0 = 0;
    let full = PhenotypeShapeDetail::Full;

    // Round: exact circle with 48 full-detail boundary points.
    let round = phenotype_boundary(CellWallShape::Round, r, 32_768, param0, 0.0, full);
    assert_eq!(round.len(), 48);
    for radius in radii(&round) {
        assert!((radius - r).abs() < 1e-4, "round radius {radius}");
    }

    // Wavy: zero waviness gives a smooth circle even for the Wavy class.
    let wavy_flat = phenotype_boundary(CellWallShape::Wavy, r, 0, param0, 0.0, full);
    assert_eq!(wavy_flat.len(), 48);
    for (a, b) in wavy_flat.iter().zip(round.iter()) {
        assert!((a.x - b.x).abs() < 1e-4 && (a.y - b.y).abs() < 1e-4);
    }
    let wavy = phenotype_boundary(CellWallShape::Wavy, r, 32_768, param0, 0.0, full);
    let wavy_radii = radii(&wavy);
    let amp = 0.04 + 0.14 * 0.5;
    assert!(wavy_radii.iter().any(|v| (*v - r).abs() > 0.5));
    assert!(
        wavy_radii
            .iter()
            .all(|v| { *v >= r * (1.0 - amp) - 1e-3 && *v <= r * (1.0 + amp) + 1e-3 })
    );
    // Deterministic repeat.
    assert_eq!(
        wavy,
        phenotype_boundary(CellWallShape::Wavy, r, 32_768, param0, 0.0, full)
    );

    // Lobed: cosine lobes; zero waviness also degrades to round.
    let lobed_flat = phenotype_boundary(CellWallShape::Lobed, r, 0, param0, 0.0, full);
    assert_eq!(radii(&lobed_flat), radii(&round));
    let lobed = phenotype_boundary(CellWallShape::Lobed, r, 32_768, param0, 0.0, full);
    assert_eq!(lobed.len(), 48);
    assert_ne!(radii(&lobed), radii(&round));

    // Rod: ellipse with aspect 1.3 at param 0; rotated by heading.
    let rod = phenotype_boundary(CellWallShape::Rod, r, 0, 0, 0.0, full);
    assert_eq!(rod.len(), 48);
    let minor = r / 1.3;
    assert!((rod[0].x - r).abs() < 1e-3 && rod[0].y.abs() < 1e-3);
    assert!(rod[12].x.abs() < 1e-3 && (rod[12].y.abs() - minor).abs() < 1e-3);
    let rod_rotated = phenotype_boundary(
        CellWallShape::Rod,
        r,
        0,
        0,
        std::f32::consts::FRAC_PI_2,
        full,
    );
    // Heading +90 deg (world y up) maps the major axis to screen -y.
    assert!(rod_rotated[0].x.abs() < 1e-3 && (rod_rotated[0].y + r).abs() < 1e-3);
    assert_ne!(rod, rod_rotated);
    // Max aspect 2.2 at param 1.0.
    let rod_slim = phenotype_boundary(CellWallShape::Rod, r, 0, 65_536, 0.0, full);
    assert!((rod_slim[12].y.abs() - r / 2.2).abs() < 1e-3);

    // Polygon: regular n-gon, n = 5 + raw_shape_param % 4.
    for (raw_param, expected_sides) in [(0_u16, 5_usize), (1, 6), (2, 7), (3, 8)] {
        let mut l = loci(4);
        l.shape_param = raw_param;
        let v = PhenotypeVisual::from_loci(&l);
        let poly = phenotype_boundary(
            v.shape(),
            r,
            v.wall_waviness_q16,
            v.shape_param_q16,
            0.0,
            full,
        );
        assert_eq!(poly.len(), expected_sides, "raw param {raw_param}");
        for radius in radii(&poly) {
            assert!((radius - r).abs() < 1e-3);
        }
        // First vertex sits at the top (screen -y).
        assert!(poly[0].x.abs() < 1e-3 && (poly[0].y + r).abs() < 1e-3);
    }
}

#[test]
fn lod_fallbacks_and_wall_thickness_formula() {
    let phenotype = PhenotypeVisual::from_parts(
        1,
        [200, 120, 80],
        65_536, // max thickness -> ratio 0.22
        32_768,
        0,
        0,
        Some([7; 32]),
    );
    let camera = Camera::new(0.0, 0.0, 1.0);
    let vp = ViewSize::new(600.0, 400.0);
    let config = LodConfig::default();
    let mut snapshot = WorldSnapshot::new(1);
    snapshot.cells = vec![
        RenderCell::from_world(1, -120.0, 0.0, 20.0, 0, 0.5)
            .with_phenotype(Some(phenotype))
            .with_orientation_rad(0.0),
        RenderCell::from_world(2, -40.0, 0.0, 2.0, 0, 0.5).with_phenotype(Some(phenotype)),
        RenderCell::from_world(3, 40.0, 0.0, 4.0, 0, 0.5).with_phenotype(Some(phenotype)),
        RenderCell::from_world(4, 120.0, 0.0, 0.5, 0, 0.5).with_phenotype(Some(phenotype)),
        RenderCell::from_world(5, 160.0, 0.0, 20.0, 0, 0.5),
    ];
    let frame = build_view_frame(&snapshot, &camera, vp, &config);
    assert_eq!(frame.phenotype_palette_version, Some(1));
    assert_eq!(frame.cells.len(), 5);

    let near = frame.cell(1).unwrap();
    assert_eq!(near.tier, LodTier::Near);
    let near_p = near.phenotype.as_ref().unwrap();
    assert_eq!(near_p.detail, PhenotypeShapeDetail::Full);
    assert!((near_p.screen_wall_px - 20.0 * 0.22).abs() < 1e-4);
    assert_eq!(near_p.wall_stroke_px(), Some(near_p.screen_wall_px));
    assert_eq!(near_p.color.to_rgb_hex(), 0xC87850);
    assert_eq!(near_p.detail.label(), "full");
    let outer = near.phenotype_boundary().unwrap();
    let inner = near.phenotype_inner_boundary().unwrap();
    assert_eq!(outer.len(), 48);
    assert!(radii(&inner)[0] < radii(&outer)[0]);

    let mid_small = frame.cell(2).unwrap();
    assert_eq!(mid_small.tier, LodTier::Mid);
    let mid_small_p = mid_small.phenotype.as_ref().unwrap();
    assert_eq!(mid_small_p.detail, PhenotypeShapeDetail::Simplified);
    assert!(mid_small.screen_radius < LOD_MIN_SHAPE_PX);
    assert_eq!(mid_small_p.screen_wall_px, 0.0);
    assert_eq!(mid_small_p.wall_stroke_px(), None);
    assert!(mid_small.phenotype_inner_boundary().is_none());

    let mid_wall = frame.cell(3).unwrap();
    assert_eq!(mid_wall.tier, LodTier::Mid);
    let mid_wall_p = mid_wall.phenotype.as_ref().unwrap();
    assert_eq!(mid_wall_p.detail, PhenotypeShapeDetail::Simplified);
    assert!(mid_wall.screen_radius >= LOD_MIN_SHAPE_PX);
    // At 4 px radius the formula yields 0.88 px, clamped to the 1 px minimum.
    assert_eq!(mid_wall_p.screen_wall_px, 1.0);
    assert_eq!(mid_wall.phenotype_boundary().unwrap().len(), 16);

    let far = frame.cell(4).unwrap();
    assert_eq!(far.tier, LodTier::Far);
    let far_p = far.phenotype.as_ref().unwrap();
    assert_eq!(far_p.detail, PhenotypeShapeDetail::Flat);
    assert_eq!(far_p.screen_wall_px, 0.0);
    assert_eq!(far.phenotype_boundary().unwrap().len(), 4);

    // Cells without phenotype data stay unchanged.
    let plain = frame.cell(5).unwrap();
    assert!(plain.phenotype.is_none());
    assert!(plain.phenotype_boundary().is_none());

    // Minimum wall thickness ratio still enforces 1px at visible LOD.
    let thin = PhenotypeVisual::from_parts(1, [10, 20, 30], 0, 0, 0, 0, None);
    let mut thin_snapshot = WorldSnapshot::new(2);
    thin_snapshot.cells = vec![
        RenderCell::from_world(1, -20.0, 0.0, 10.0, 0, 0.5).with_phenotype(Some(thin)),
        RenderCell::from_world(2, 20.0, 0.0, 0.5, 0, 0.5).with_phenotype(Some(thin)),
    ];
    let thin_frame = build_view_frame(&thin_snapshot, &camera, vp, &config);
    let near_thin = thin_frame.cell(1).unwrap().phenotype.as_ref().unwrap();
    assert_eq!(near_thin.screen_wall_px, 1.0);
    let far_thin = thin_frame.cell(2).unwrap().phenotype.as_ref().unwrap();
    assert_eq!(far_thin.screen_wall_px, 0.0);
}

#[test]
fn phenotype_frame_is_deterministic_under_permutation_and_interpolation() {
    let camera = Camera::new(0.0, 0.0, 1.0);
    let vp = viewport();
    let config = LodConfig::default();
    let make = |cells: &[u64]| {
        let mut snapshot = WorldSnapshot::new(10);
        snapshot.cells = cells
            .iter()
            .map(|id| {
                let mut phenotype = visual((*id % 5) as u8);
                phenotype.shape_param_q16 = ((*id as i32) * 4096).min(65_536);
                RenderCell::from_world(*id, 0.0, (*id as f32 - 3.0) * 20.0, 12.0, 0, 0.5)
                    .with_phenotype(Some(phenotype))
                    .with_orientation_rad((*id as f32) * 0.3)
            })
            .collect();
        snapshot
    };
    let a = make(&[1, 2, 3, 4, 5]);
    let b = make(&[5, 3, 1, 4, 2]);
    let frame_a = build_view_frame(&a, &camera, vp, &config);
    let frame_b = build_view_frame(&b, &camera, vp, &config);
    let frame_a2 = build_view_frame(&a, &camera, vp, &config);
    assert_eq!(frame_a.cells, frame_a2.cells);
    assert_eq!(frame_a.cells, frame_b.cells);
    assert_eq!(
        frame_a.phenotype_palette_version,
        frame_b.phenotype_palette_version
    );

    let interpolated = build_view_frame_interpolated(&a, &b, 0.5, &camera, vp, &config);
    assert_eq!(interpolated.cells, frame_a.cells);
    assert_eq!(interpolated.phenotype_palette_version, Some(1));
}

#[test]
fn phenotype_natural_mode_uses_pigments_and_keeps_genome_hash_diagnostic() {
    let phenotype = visual(1);
    let style = compute_cell_visual(
        CellColorMode::PhenotypeNatural,
        CellVisualInput {
            phenotype: Some(phenotype),
            genome_digest: Some([0x11; 32]),
            ..CellVisualInput::default()
        },
    );
    assert!(style.available);
    assert_eq!(style.mode, CellColorMode::PhenotypeNatural);
    assert_eq!(style.palette_version, PHENOTYPE_PALETTE_VERSION);
    assert_eq!(style.color, phenotype.color());
    assert_eq!(style.phenotype, Some(phenotype));
    assert_eq!(style.glyph, CellWallShape::Wavy.glyph());
    assert_eq!(style.pattern, VisualPattern::Solid);
    assert!(style.label.contains("PHENOTYPE RGB("));
    assert!(style.label.contains("shape Wavy"));
    assert!(style.label.contains("wall"));
    assert!(style.label.contains("waviness"));
    assert!(style.label.contains("palette v1"));

    let unavailable =
        compute_cell_visual(CellColorMode::PhenotypeNatural, CellVisualInput::default());
    assert!(!unavailable.available);
    assert_eq!(unavailable.palette_version, PHENOTYPE_PALETTE_VERSION);
    assert_eq!(unavailable.pattern, VisualPattern::DashedRing);
    assert!(unavailable.label.contains("PHENOTYPE Unavailable"));
    assert!(unavailable.unavailable_reason.is_some());
    assert!(unavailable.phenotype.is_none());

    // GenomeHash remains a diagnostic digest mode, independent of phenotype.
    let hash_style = compute_cell_visual(
        CellColorMode::GenomeHash,
        CellVisualInput {
            phenotype: Some(phenotype),
            genome_digest: Some([0x11; 32]),
            ..CellVisualInput::default()
        },
    );
    assert_eq!(hash_style.palette_version, 1);
    assert!(hash_style.phenotype.is_none());
    assert_ne!(hash_style.color, style.color);

    // Global: all modes have labels/glyphs/descriptions and cycle cleanly.
    assert_eq!(CellColorMode::ALL.len(), 5);
    let mut mode = CellColorMode::GenomeHash;
    for _ in 0..CellColorMode::ALL.len() {
        assert!(!mode.label().is_empty());
        assert!(!mode.glyph().is_empty());
        assert!(!mode.description().is_empty());
        mode = mode.next();
    }
    assert_eq!(mode, CellColorMode::GenomeHash);
}

#[test]
fn ten_thousand_phenotype_cells_build_deterministically() {
    let camera = Camera::new(0.0, 0.0, 1.0);
    let vp = ViewSize::new(1200.0, 1200.0);
    let config = LodConfig::default();
    let mut snapshot = WorldSnapshot::new(77);
    snapshot.cells = (0..10_000_u64)
        .map(|id| {
            let x = (id % 100) as f32 * 10.0 - 500.0;
            let y = (id / 100) as f32 * 10.0 - 500.0;
            let shape = (id % 5) as u8;
            RenderCell::from_world(id + 1, x, y, 3.0, (id % 8) as u16, 0.5)
                .with_phenotype(Some(visual(shape)))
                .with_orientation_rad((id as f32) * 0.01)
        })
        .collect();
    let frame = build_view_frame(&snapshot, &camera, vp, &config);
    assert_eq!(frame.cells.len(), 10_000);
    assert_eq!(
        frame.phenotype_palette_version,
        Some(PHENOTYPE_PALETTE_VERSION)
    );
    assert!(frame.cells.iter().all(|cell| cell.phenotype.is_some()));
    let repeated = build_view_frame(&snapshot, &camera, vp, &config);
    assert_eq!(frame.cells, repeated.cells);
    // Deterministic order by ascending id.
    assert!(frame.cells.windows(2).all(|pair| pair[0].id < pair[1].id));
    // Shapes are computed only on demand (boundary generation is not stored
    // per cell); verify one from each class round-trips.
    for shape in 0..5_u8 {
        let cell = frame
            .cells
            .iter()
            .find(|cell| cell.phenotype.as_ref().unwrap().shape_class == shape)
            .unwrap();
        assert!(!cell.phenotype_boundary().unwrap().is_empty());
    }
}
