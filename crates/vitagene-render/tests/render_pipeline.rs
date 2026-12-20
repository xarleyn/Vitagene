//! Integration tests for the public `vitagene-render` API.

use vitagene_render::{
    Camera, FieldRange, FieldScale, LodConfig, LodLevel, LodState, LodTier, MAX_ZOOM, MIN_ZOOM,
    RenderBond, RenderCell, RenderFieldLayer, Vec2, ViewSize, WorldRect, WorldSnapshot,
    WorldSnapshotLike, build_view_frame, build_view_frame_interpolated,
    build_view_frame_interpolated_with_lod_state, build_view_frame_with_lod_state,
};

fn viewport() -> ViewSize {
    ViewSize::new(400.0, 300.0)
}

fn assert_close(actual: f32, expected: f32, tolerance: f32, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: expected {expected}, got {actual}"
    );
}

fn cell(id: u64, x: f32, y: f32, radius: f32, kind: u16, energy: f32) -> RenderCell {
    RenderCell::from_world(id, x, y, radius, kind, energy)
}

#[test]
fn camera_roundtrip_pan_and_orientation() {
    let camera = Camera::new(12.5, -7.25, 2.5);
    let vp = ViewSize::new(1280.0, 720.0);

    for world in [
        Vec2::new(0.0, 0.0),
        Vec2::new(12.5, -7.25),
        Vec2::new(-140.0, 88.0),
        Vec2::new(333.25, 17.75),
    ] {
        let screen = camera.world_to_screen(world, vp);
        let back = camera.screen_to_world(screen, vp);
        assert_close(back.x, world.x, 1e-3, "roundtrip x");
        assert_close(back.y, world.y, 1e-3, "roundtrip y");
    }

    // Camera centre maps to the viewport centre.
    let centre = camera.world_to_screen(camera.center(), vp);
    assert_close(centre.x, 640.0, 1e-3, "centre x");
    assert_close(centre.y, 360.0, 1e-3, "centre y");

    // World y up: a point above the centre appears higher on screen (smaller y).
    let above = camera.world_to_screen(Vec2::new(12.5, -7.25 + 10.0), vp);
    assert!(above.y < centre.y);

    // Panning shifts every world point by the exact screen delta.
    let mut panned = camera;
    let probe = Vec2::new(40.0, 20.0);
    let before = panned.world_to_screen(probe, vp);
    panned.pan_by_screen_delta(40.0, -25.0);
    let after = panned.world_to_screen(probe, vp);
    assert_close(after.x - before.x, 40.0, 1e-3, "pan dx");
    assert_close(after.y - before.y, -25.0, 1e-3, "pan dy");
    assert_eq!(panned.zoom(), camera.zoom(), "pan must not change zoom");

    // Visible world rect matches the screen corners.
    let rect = camera.visible_world_rect(vp);
    let top_left = camera.world_to_screen(Vec2::new(rect.min_x, rect.max_y), vp);
    let bottom_right = camera.world_to_screen(Vec2::new(rect.max_x, rect.min_y), vp);
    assert_close(top_left.x, 0.0, 1e-3, "view rect left");
    assert_close(top_left.y, 0.0, 1e-3, "view rect top");
    assert_close(bottom_right.x, vp.width, 1e-3, "view rect right");
    assert_close(bottom_right.y, vp.height, 1e-3, "view rect bottom");
    assert!(rect.contains(Vec2::new(12.5, -7.25)));
}

#[test]
fn zoom_to_cursor_keeps_world_point_under_cursor() {
    let vp = ViewSize::new(800.0, 600.0);
    let cursor = Vec2::new(620.0, 140.0);
    let mut camera = Camera::new(-30.0, 15.0, 1.0);
    let anchor = camera.screen_to_world(cursor, vp);

    for factor in [1.3, 1.3, 0.7, 4.0, 0.4, 1.0, 0.01, 100.0, 0.005, 250.0] {
        camera.zoom_at_screen(cursor, factor, vp);
        assert!(camera.zoom() >= MIN_ZOOM && camera.zoom() <= MAX_ZOOM);
        let screen = camera.world_to_screen(anchor, vp);
        assert_close(screen.x, cursor.x, 1e-2, "anchor screen x");
        assert_close(screen.y, cursor.y, 1e-2, "anchor screen y");
    }

    // Zoom-by-steps in and back out around the cursor restores the camera.
    let mut stepped = Camera::new(5.0, -3.0, 1.2);
    let stepped_anchor = stepped.screen_to_world(cursor, vp);
    assert!(stepped.zoom_by_steps(3.0, cursor, vp));
    assert_close(
        stepped.zoom(),
        1.2 * vitagene_render::ZOOM_STEP_FACTOR.powi(3),
        1e-4,
        "zoom after 3 steps",
    );
    assert!(stepped.zoom_by_steps(-3.0, cursor, vp));
    assert_close(stepped.zoom(), 1.2, 1e-4, "zoom restored");
    let restored = stepped.world_to_screen(stepped_anchor, vp);
    assert_close(restored.x, cursor.x, 1e-2, "stepped anchor x");
    assert_close(restored.y, cursor.y, 1e-2, "stepped anchor y");

    // Clamping reports "no change" once the limit is reached.
    let mut clamped = Camera::new(0.0, 0.0, 1.0);
    assert!(clamped.zoom_at_screen(cursor, 1.0e9, vp));
    assert_eq!(clamped.zoom(), MAX_ZOOM);
    assert!(!clamped.zoom_at_screen(cursor, 1.0e9, vp));
    assert!(clamped.zoom_at_screen(cursor, 1.0e-12, vp));
    assert_eq!(clamped.zoom(), MIN_ZOOM);
    assert!(!clamped.zoom_at_screen(cursor, 1.0e-12, vp));
}

#[test]
fn fit_bounds_centres_and_respects_padding() {
    let bounds = WorldRect::new(-640.0, -400.0, 640.0, 400.0);
    let vp = ViewSize::new(958.0, 600.0);
    let mut camera = Camera::default();
    assert!(camera.fit_bounds(bounds, vp, 0.05));
    assert_close(camera.center_x(), 0.0, 1e-4, "fit centre x");
    assert_close(camera.center_y(), 0.0, 1e-4, "fit centre y");

    let top_left = camera.world_to_screen(Vec2::new(bounds.min_x, bounds.max_y), vp);
    let bottom_right = camera.world_to_screen(Vec2::new(bounds.max_x, bounds.min_y), vp);
    assert!(top_left.x >= vp.width * 0.05 - 1e-2);
    assert!(top_left.y >= vp.height * 0.05 - 1e-2);
    assert!(bottom_right.x <= vp.width * 0.95 + 1e-2);
    assert!(bottom_right.y <= vp.height * 0.95 + 1e-2);
    // At least one axis touches the requested padding.
    assert!(
        (top_left.x - vp.width * 0.05).abs() < 1e-2 || (top_left.y - vp.height * 0.05).abs() < 1e-2
    );

    assert!(!camera.fit_bounds(bounds, ViewSize::new(0.0, 0.0), 0.05));
    assert!(!camera.fit_bounds(WorldRect::default(), vp, 0.05));
}

#[test]
fn culling_lod_counts_tiers_and_bonds() {
    let camera = Camera::new(0.0, 0.0, 1.0);
    let vp = viewport();
    let mut snapshot = WorldSnapshot::new(7);
    // Screen positions with viewport 400x300 and zoom 1: sx = 200 + x, sy = 150 - y.
    snapshot.cells = vec![
        cell(1, 0.0, 0.0, 6.0, 0, 1.0),     // Near (r=6 >= 4.5)
        cell(2, 100.0, 50.0, 2.5, 1, 0.5),  // Mid (1.6 <= r < 4.5)
        cell(3, 150.0, 100.0, 0.5, 2, 0.8), // Far (r=0.5 < 1.6)
        cell(4, 1000.0, 0.0, 6.0, 0, 1.0),  // Culled (far outside)
        cell(5, 205.0, 0.0, 2.0, 3, 0.7),   // Mid, outside viewport but inside glow+margin
        cell(6, 230.0, 0.0, 2.0, 3, 0.7),   // Culled (beyond margin reach)
        cell(9, -150.0, 60.0, 0.5, 1, 0.4), // Far
    ];
    snapshot.bonds = vec![
        RenderBond::from_strength(100, 1, 2, 0, 0.9), // Near + Mid -> Near, drawn
        RenderBond::from_strength(101, 2, 3, 1, 0.9), // Mid + Far -> Mid, drawn
        RenderBond::from_strength(102, 1, 2, 2, 0.1), // Below alpha floor -> skipped
        RenderBond::from_strength(103, 1, 4, 0, 0.9), // Endpoint culled -> skipped
        RenderBond::from_strength(104, 3, 9, 0, 0.9), // Both Far -> skipped
        RenderBond::from_strength(105, 2, 2, 0, 0.9), // Self bond -> skipped
    ];

    let config = LodConfig::default();
    let frame = build_view_frame(&snapshot, &camera, vp, &config);

    let ids: Vec<u64> = frame.cells.iter().map(|c| c.id).collect();
    assert_eq!(ids, vec![1, 2, 3, 5, 9]);
    assert_eq!(frame.total_cells, 7);
    assert_eq!(frame.total_bonds, 6);
    assert_eq!(frame.visible_cell_count(), 5);
    assert_eq!(
        frame.lod_counts,
        vitagene_render::LodCounts {
            near: 1,
            mid: 2,
            far: 2
        }
    );
    assert!(!frame.interpolated);
    assert_eq!(frame.alpha, 1.0);

    let c1 = frame.cell(1).unwrap();
    assert_eq!(c1.tier, LodTier::Near);
    assert_close(c1.screen_x, 200.0, 1e-4, "c1 sx");
    assert_close(c1.screen_y, 150.0, 1e-4, "c1 sy");
    assert_close(c1.screen_radius, 6.0, 1e-4, "c1 radius");
    assert_close(c1.glow, 1.0, 1e-4, "c1 glow");
    assert_close(
        c1.glow_radius,
        6.0 * config.glow_radius_scale,
        1e-4,
        "c1 glow radius",
    );
    assert_eq!(c1.palette, 0);

    let c2 = frame.cell(2).unwrap();
    assert_eq!(c2.tier, LodTier::Mid);
    assert_close(
        c2.glow,
        config.mid_glow_factor * (0.45 + 0.55 * 0.5),
        1e-4,
        "c2 glow",
    );
    assert_eq!(c2.palette, 1);
    assert_eq!(c2.kind, 1);

    let c3 = frame.cell(3).unwrap();
    assert_eq!(c3.tier, LodTier::Far);
    assert_eq!(c3.glow, 0.0);
    assert_eq!(c3.glow_radius, 0.0);
    // Far cells are clamped to the minimum point radius so they stay visible.
    assert_close(
        c3.screen_radius,
        config.far_point_radius_px,
        1e-4,
        "far radius",
    );
    assert_eq!(c3.palette, 2);

    // Margin culling: cell 5 stays because its glow reaches into the viewport.
    let c5 = frame.cell(5).unwrap();
    assert!(c5.screen_x > vp.width);
    assert_eq!(c5.tier, LodTier::Mid);
    assert!(frame.cell(6).is_none());
    assert!(frame.cell(4).is_none());

    // Bonds are sorted by id and classified by their strongest endpoint.
    let bond_ids: Vec<u64> = frame.bonds.iter().map(|b| b.bond_id).collect();
    assert_eq!(bond_ids, vec![100, 101]);
    let b100 = &frame.bonds[0];
    assert_eq!(b100.tier, LodTier::Near);
    assert_close(
        b100.width_px,
        config.bond_width_near_px,
        1e-6,
        "bond near width",
    );
    assert_close(b100.alpha, 0.9, 1e-5, "bond strength alpha");
    assert_close(b100.a.x, 200.0, 1e-4, "b100 a.x");
    assert_close(b100.b.x, 300.0, 1e-4, "b100 b.x");
    assert_close(b100.b.y, 100.0, 1e-4, "b100 b.y");
    let b101 = &frame.bonds[1];
    assert_eq!(b101.tier, LodTier::Mid);
    assert_close(
        b101.width_px,
        config.bond_width_mid_px,
        1e-6,
        "bond mid width",
    );
    assert_eq!(b101.signal, 1);

    // With connections_in_far enabled the far-far bond appears as a Far bond.
    let far_config = LodConfig {
        connections_in_far: true,
        ..config
    };
    let far_frame = build_view_frame(&snapshot, &camera, vp, &far_config);
    let far_bond = far_frame
        .bonds
        .iter()
        .find(|b| b.bond_id == 104)
        .expect("far-far bond should be drawn when connections_in_far is true");
    assert_eq!(far_bond.tier, LodTier::Far);
    assert_close(
        far_bond.width_px,
        config.bond_width_mid_px,
        1e-6,
        "far bond width",
    );
}

#[test]
fn lod_thresholds_are_inclusive_at_boundaries() {
    let camera = Camera::new(0.0, 0.0, 1.0);
    let vp = ViewSize::new(800.0, 600.0);
    let config = LodConfig::default();
    let mut snapshot = WorldSnapshot::new(1);
    snapshot.cells = vec![
        cell(1, 0.0, 0.0, config.near_radius_px, 0, 0.0),
        cell(2, 20.0, 0.0, config.mid_radius_px, 1, 0.0),
        cell(3, 40.0, 0.0, config.mid_radius_px - 0.01, 2, 1.0),
    ];
    let frame = build_view_frame(&snapshot, &camera, vp, &config);
    assert_eq!(frame.cell(1).unwrap().tier, LodTier::Near);
    // Zero energy still leaves the 45% minimum glow factor.
    assert_close(
        frame.cell(1).unwrap().glow,
        config.near_glow_factor * 0.45,
        1e-5,
        "zero-energy near glow",
    );
    assert_eq!(frame.cell(2).unwrap().tier, LodTier::Mid);
    assert_eq!(frame.cell(3).unwrap().tier, LodTier::Far);
    assert_eq!(frame.lod_counts.near, 1);
    assert_eq!(frame.lod_counts.mid, 1);
    assert_eq!(frame.lod_counts.far, 1);
}

#[test]
fn interpolation_matches_unsorted_snapshots_with_births_gaps_and_duplicate_ids() {
    let mut prev = WorldSnapshot::new(7);
    let mut cur = WorldSnapshot::new(8);
    for id in 1..=85 {
        let x = id as f32;
        if id % 4 != 0 {
            prev.cells.push(cell(id, x, 0.0, 4.0, 0, 0.5));
        }
        if id % 5 != 0 {
            cur.cells.push(cell(id, -x, 2.0, 5.0, 0, 0.8));
        }
    }
    cur.bonds.push(RenderBond::from_strength(9, 1, 4, 0, 1.0));
    let make = |left: &WorldSnapshot, right: &WorldSnapshot, alpha| {
        build_view_frame_interpolated(
            left,
            right,
            alpha,
            &Camera::new(0.0, 0.0, 1.0),
            viewport(),
            &LodConfig::default(),
        )
    };
    let mut reversed = prev.clone();
    reversed.cells.reverse();
    let mut rotated = cur.clone();
    rotated.cells.rotate_left(13);
    for alpha in [0.0, 0.25, 0.75, 1.0] {
        let expected = make(&prev, &cur, alpha);
        for (left, right) in [(&prev, &rotated), (&reversed, &cur), (&reversed, &rotated)] {
            let got = make(left, right, alpha);
            assert_eq!(got.cells, expected.cells);
            assert_eq!(got.bonds, expected.bonds);
        }
    }
    // Non-protocol callers can supply duplicate ids. Keep the previous
    // last-write-wins lookup even for an otherwise sorted input.
    prev.cells.insert(0, cell(1, -60.0, 0.0, 3.0, 0, 0.1));
    assert_eq!(make(&prev, &cur, 0.0).cell(1).unwrap().world_x, 1.0);
}

#[test]
fn interpolation_blends_position_radius_energy_and_bonds() {
    let camera = Camera::new(0.0, 0.0, 1.0);
    let vp = viewport();
    let config = LodConfig::default();

    let mut prev = WorldSnapshot::new(10);
    prev.cells = vec![
        cell(1, 0.0, 0.0, 4.0, 0, 0.2),
        cell(2, 10.0, 0.0, 2.0, 1, 0.5), // disappears in current
        cell(4, 0.0, 0.0, 5.0, 0, 1.0),  // present in both, stationary anchor
    ];
    let mut cur = WorldSnapshot::new(11);
    cur.cells = vec![
        cell(1, 10.0, 4.0, 6.0, 0, 1.0),
        cell(3, -5.0, 0.0, 3.0, 2, 0.8), // newly appearing
        cell(4, 0.0, 0.0, 5.0, 0, 1.0),
    ];
    cur.bonds = vec![RenderBond::from_strength(200, 1, 3, 0, 1.0)];

    let frame = build_view_frame_interpolated(&prev, &cur, 0.25, &camera, vp, &config);
    assert!(frame.interpolated);
    assert_eq!(frame.alpha, 0.25);

    let c1 = frame.cell(1).unwrap();
    assert_close(c1.world_x, 2.5, 1e-4, "c1 world x");
    assert_close(c1.world_y, 1.0, 1e-4, "c1 world y");
    assert_close(c1.screen_x, 202.5, 1e-4, "c1 screen x");
    assert_close(c1.screen_y, 149.0, 1e-4, "c1 screen y");
    assert_close(c1.screen_radius, 4.5, 1e-4, "c1 radius");
    assert_close(c1.energy, 0.4, 1e-4, "c1 energy");
    assert_close(c1.alpha, 1.0, 1e-6, "c1 alpha");
    assert_eq!(c1.tier, LodTier::Near);

    // Vanished cell is not drawn.
    assert!(frame.cell(2).is_none());
    assert_eq!(frame.total_cells, 3);

    // New cell fades in with the interpolation weight and uses its current position.
    let c3 = frame.cell(3).unwrap();
    assert_close(c3.world_x, -5.0, 1e-4, "c3 world x");
    assert_close(c3.alpha, 0.25, 1e-4, "c3 fade-in alpha");
    assert_close(c3.screen_x, 195.0, 1e-4, "c3 screen x");
    assert_eq!(c3.tier, LodTier::Mid);

    // Bond endpoints follow the interpolated cell positions.
    assert_eq!(frame.bonds.len(), 1);
    let bond = &frame.bonds[0];
    assert_eq!(bond.bond_id, 200);
    assert_close(bond.a.x, 202.5, 1e-4, "bond a.x");
    assert_close(bond.a.y, 149.0, 1e-4, "bond a.y");
    assert_close(bond.b.x, 195.0, 1e-4, "bond b.x");
    assert_close(bond.b.y, 150.0, 1e-4, "bond b.y");
    assert_eq!(bond.tier, LodTier::Near);

    // alpha = 0 shows the previous snapshot for cells that still exist.
    let frame0 = build_view_frame_interpolated(&prev, &cur, 0.0, &camera, vp, &config);
    assert!(!frame0.interpolated);
    assert_close(frame0.cell(1).unwrap().world_x, 0.0, 1e-4, "alpha 0 x");
    assert_close(
        frame0.cell(1).unwrap().screen_radius,
        4.0,
        1e-4,
        "alpha 0 radius",
    );
    assert!(frame0.cell(3).is_none());
    // Cells missing from `current` are dropped even at alpha = 0.
    assert!(frame0.cell(2).is_none());
    assert!(frame0.bonds.is_empty());

    // alpha = 1 equals a plain frame of the current snapshot.
    let frame1 = build_view_frame_interpolated(&prev, &cur, 1.0, &camera, vp, &config);
    assert!(!frame1.interpolated);
    let plain = build_view_frame(&cur, &camera, vp, &config);
    assert_eq!(
        frame1
            .cells
            .iter()
            .map(|c| (c.id, c.screen_x, c.screen_radius, c.alpha))
            .collect::<Vec<_>>(),
        plain
            .cells
            .iter()
            .map(|c| (c.id, c.screen_x, c.screen_radius, c.alpha))
            .collect::<Vec<_>>()
    );

    // Out-of-range alpha is clamped.
    let clamped = build_view_frame_interpolated(&prev, &cur, 7.5, &camera, vp, &config);
    assert_eq!(clamped.alpha, 1.0);
    assert_close(
        clamped.cell(1).unwrap().world_x,
        10.0,
        1e-4,
        "clamped alpha x",
    );
}

#[test]
fn picking_finds_nearest_cell_with_deterministic_tie_break() {
    let camera = Camera::new(0.0, 0.0, 1.0);
    let vp = viewport();
    let config = LodConfig::default();
    let mut snapshot = WorldSnapshot::new(1);
    snapshot.cells = vec![
        cell(5, 0.0, 0.0, 5.0, 0, 1.0),     // screen (200, 150), Near
        cell(3, 10.0, 0.0, 5.0, 1, 1.0),    // screen (210, 150), Near (smaller id)
        cell(9, 0.0, 30.0, 1.0, 2, 0.6),    // screen (200, 120), Far (body radius clamped to 0.8)
        cell(20, -150.0, 0.0, 5.0, 3, 1.0), // screen (50, 150)
    ];
    let frame = build_view_frame(&snapshot, &camera, vp, &config);
    assert_eq!(frame.cells[1].id, 5);

    // Inside the body of cell 5.
    let hit = frame.pick(Vec2::new(200.0, 150.0)).unwrap();
    assert_eq!(hit.cell_id, 5);
    assert!(hit.inside_radius);
    assert_close(hit.distance_px, 0.0, 1e-6, "exact centre distance");
    assert_eq!(frame.cells[hit.cell_index].id, 5);

    // Exact midpoint between cells 5 and 3: equal distance -> smaller id wins.
    let tie = frame.pick(Vec2::new(205.0, 150.0)).unwrap();
    assert_eq!(tie.cell_id, 3);
    assert_close(tie.distance_px, 5.0, 1e-4, "tie distance");

    // Closer to cell 3.
    assert_eq!(frame.pick(Vec2::new(208.0, 150.0)).unwrap().cell_id, 3);
    // Closer to cell 5.
    assert_eq!(frame.pick(Vec2::new(202.0, 150.0)).unwrap().cell_id, 5);

    // Far cell: pickable inside body and within slop, misses just beyond slop.
    let far_hit = frame.pick(Vec2::new(200.0, 120.0)).unwrap();
    assert_eq!(far_hit.cell_id, 9);
    assert!(far_hit.inside_radius);
    let slop_hit = frame.pick(Vec2::new(200.0, 116.0)).unwrap();
    assert_eq!(slop_hit.cell_id, 9);
    assert!(!slop_hit.inside_radius);
    assert!(slop_hit.distance_px <= config.pick_slop_px + config.far_point_radius_px + 1e-4);
    assert!(frame.pick(Vec2::new(200.0, 113.5)).is_none());

    // Empty space far from every cell.
    assert!(frame.pick(Vec2::new(300.0, 60.0)).is_none());
    // Outside the picking grid.
    assert!(frame.pick(Vec2::new(-10.0, 150.0)).is_none());
    assert!(frame.pick(Vec2::new(5000.0, 150.0)).is_none());

    // After pan + zoom the screen-space pick still resolves the same cell id.
    let mut moved = camera;
    moved.pan_by_screen_delta(30.0, -20.0);
    moved.zoom_at_screen(Vec2::new(220.0, 140.0), 2.0, vp);
    let moved_frame = build_view_frame(&snapshot, &moved, vp, &config);
    let target = moved.world_to_screen(Vec2::new(10.0, 0.0), vp);
    assert_eq!(
        moved_frame
            .pick(Vec2::new(target.x + 1.5, target.y - 1.0))
            .unwrap()
            .cell_id,
        3
    );
    assert!(moved_frame.pick(Vec2::new(200.0, 150.0)).is_none());
}

#[test]
fn empty_and_invalid_inputs_are_safe() {
    let camera = Camera::default();
    let config = LodConfig::default();
    let empty = WorldSnapshot::new(0);
    let frame = build_view_frame(&empty, &camera, viewport(), &config);
    assert!(frame.cells.is_empty());
    assert!(frame.bonds.is_empty());
    assert!(frame.field_layers.is_empty());
    assert!(frame.pick(Vec2::new(10.0, 10.0)).is_none());

    // Degenerate viewport produces an empty frame rather than panicking.
    let invalid = build_view_frame(&empty, &camera, ViewSize::new(0.0, 10.0), &config);
    assert!(invalid.cells.is_empty());
    assert!(invalid.pick(Vec2::new(1.0, 1.0)).is_none());

    // Zero / negative radius cells are skipped.
    let mut bad = WorldSnapshot::new(1);
    bad.cells = vec![
        cell(1, 0.0, 0.0, 0.0, 0, 1.0),
        cell(2, 0.0, 0.0, -3.0, 0, 1.0),
        cell(3, 0.0, 0.0, 1.0, 0, 1.0),
    ];
    let frame = build_view_frame(&bad, &camera, viewport(), &config);
    assert_eq!(frame.cells.len(), 1);
    assert_eq!(frame.cells[0].id, 3);
}

fn build_deterministic_snapshot(tick: u64) -> WorldSnapshot {
    let mut snapshot = WorldSnapshot::new(tick);
    // Deterministic pseudo-random cells (xorshift).
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };
    for index in 0..300u64 {
        let x = ((next() % 1200) as f32) - 600.0;
        let y = ((next() % 800) as f32) - 400.0;
        let radius = 0.4 + (next() % 70) as f32 / 10.0;
        let kind = (next() % 10) as u16;
        let energy = (next() % 101) as f32 / 100.0;
        snapshot
            .cells
            .push(cell(index + 1, x, y, radius, kind, energy));
    }
    for index in 0..160u64 {
        let a = index % 300 + 1;
        let b = (index * 7 + 13) % 300 + 1;
        let signal = (index % 5) as u16;
        let strength = 0.2 + (index % 9) as f32 / 10.0;
        snapshot.bonds.push(RenderBond::from_strength(
            1000 + index,
            a,
            b,
            signal,
            strength,
        ));
    }
    snapshot.field_layers = vec![
        RenderFieldLayer {
            id: 8,
            bounds: WorldRect::new(-300.0, -200.0, 100.0, 50.0),
            width: 4,
            height: 4,
            values: vec![128; 16],
            opacity: 0.4,
            ..RenderFieldLayer::default()
        },
        RenderFieldLayer {
            id: 3,
            bounds: WorldRect::new(-100.0, -100.0, 300.0, 200.0),
            width: 2,
            height: 2,
            values: vec![255; 4],
            opacity: 0.7,
            ..RenderFieldLayer::default()
        },
    ];
    snapshot
}

fn frame_summary(frame: &vitagene_render::ViewFrame) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "cells={} bonds={} layers={}",
        frame.cells.len(),
        frame.bonds.len(),
        frame.field_layers.len()
    );
    let _ = writeln!(
        out,
        "lod={:?} total={} alpha={:.4} interp={}",
        frame.lod_counts, frame.total_cells, frame.alpha, frame.interpolated
    );
    for c in &frame.cells {
        let _ = writeln!(
            out,
            "C {} kind={} pal={} w=({:.4},{:.4}) s=({:.3},{:.3}) r={:.3} gr={:.3} e={:.4} g={:.4} a={:.4} {:?}",
            c.id,
            c.kind,
            c.palette,
            c.world_x,
            c.world_y,
            c.screen_x,
            c.screen_y,
            c.screen_radius,
            c.glow_radius,
            c.energy,
            c.glow,
            c.alpha,
            c.tier
        );
    }
    for b in &frame.bonds {
        let _ = writeln!(
            out,
            "B {} {}->{} a=({:.3},{:.3}) b=({:.3},{:.3}) sig={} s={:.4} a={:.4} w={:.3} {:?}",
            b.bond_id,
            b.a_id,
            b.b_id,
            b.a.x,
            b.a.y,
            b.b.x,
            b.b.y,
            b.signal,
            b.strength,
            b.alpha,
            b.width_px,
            b.tier
        );
    }
    for l in &frame.field_layers {
        let _ = writeln!(
            out,
            "F {} idx={} bounds=({:.3},{:.3},{:.3},{:.3}) op={:.3}",
            l.id,
            l.layer_index,
            l.screen_bounds.min_x,
            l.screen_bounds.min_y,
            l.screen_bounds.max_x,
            l.screen_bounds.max_y,
            l.opacity
        );
    }
    out
}

#[test]
fn frame_is_deterministic_under_input_permutation() {
    let base = build_deterministic_snapshot(42);
    let camera = Camera::new(15.0, -20.0, 0.9);
    let vp = ViewSize::new(960.0, 600.0);
    let config = LodConfig::default();

    let reference = build_view_frame(&base, &camera, vp, &config);
    assert!(
        reference.cells.len() > 50,
        "test world should have visible cells"
    );
    assert!(
        !reference.bonds.is_empty(),
        "test world should have visible bonds"
    );
    assert_eq!(reference.field_layers.len(), 2);
    assert_eq!(reference.field_layers[0].id, 3);
    assert_eq!(reference.field_layers[1].id, 8);

    // Cells sorted ascending, bonds sorted ascending, layers sorted by id.
    assert!(reference.cells.windows(2).all(|w| w[0].id < w[1].id));
    assert!(
        reference
            .bonds
            .windows(2)
            .all(|w| w[0].bond_id < w[1].bond_id)
    );
    assert!(
        reference
            .field_layers
            .windows(2)
            .all(|w| w[0].id <= w[1].id)
    );

    // Permute every input collection deterministically.
    let mut permuted = base.clone();
    permuted.cells.reverse();
    permuted.cells.rotate_left(37);
    permuted.bonds.reverse();
    permuted.bonds.rotate_left(11);
    // Field layers keep their order: `layer_index` intentionally refers to the
    // source snapshot position. Output ordering by id is covered above.

    let other = build_view_frame(&permuted, &camera, vp, &config);
    assert_eq!(frame_summary(&reference), frame_summary(&other));

    // Picking results are identical too.
    for point in [
        Vec2::new(10.0, 10.0),
        Vec2::new(480.0, 300.0),
        Vec2::new(700.5, 190.25),
        Vec2::new(250.0, 450.0),
    ] {
        assert_eq!(reference.pick(point), other.pick(point));
    }

    // The same build repeated yields the same summary.
    let again = build_view_frame(&base, &camera, vp, &config);
    assert_eq!(frame_summary(&reference), frame_summary(&again));
    assert_eq!(
        reference.pick(Vec2::new(480.0, 300.0)),
        again.pick(Vec2::new(480.0, 300.0))
    );
}

#[test]
fn field_layers_are_culled_validated_and_positioned() {
    let camera = Camera::new(0.0, 0.0, 2.0);
    let vp = ViewSize::new(400.0, 300.0);
    let config = LodConfig::default();
    let mut snapshot = WorldSnapshot::new(1);
    snapshot.field_layers = vec![
        // Valid, visible: world (-50..50, -25..25) -> screen (100..300, 100..200)
        RenderFieldLayer {
            id: 9,
            bounds: WorldRect::new(-50.0, -25.0, 50.0, 25.0),
            width: 4,
            height: 2,
            values: vec![10; 8],
            opacity: 0.5,
            ..RenderFieldLayer::default()
        },
        // Invalid: values length mismatch -> skipped.
        RenderFieldLayer {
            id: 1,
            bounds: WorldRect::new(-50.0, -25.0, 50.0, 25.0),
            width: 4,
            height: 2,
            values: vec![10; 7],
            opacity: 0.5,
            ..RenderFieldLayer::default()
        },
        // Outside the viewport -> culled.
        RenderFieldLayer {
            id: 2,
            bounds: WorldRect::new(500.0, 500.0, 600.0, 600.0),
            width: 2,
            height: 2,
            values: vec![1; 4],
            opacity: 0.8,
            ..RenderFieldLayer::default()
        },
        // Zero opacity -> culled.
        RenderFieldLayer {
            id: 3,
            bounds: WorldRect::new(-50.0, -25.0, 50.0, 25.0),
            width: 2,
            height: 2,
            values: vec![1; 4],
            opacity: 0.0,
            ..RenderFieldLayer::default()
        },
        // Valid, visible, smaller id: sorts before id 9.
        RenderFieldLayer {
            id: 4,
            bounds: WorldRect::new(0.0, 0.0, 100.0, 50.0),
            width: 2,
            height: 2,
            values: vec![200; 4],
            opacity: 1.4,
            ..RenderFieldLayer::default()
        },
    ];
    let frame = build_view_frame(&snapshot, &camera, vp, &config);
    let ids: Vec<u32> = frame.field_layers.iter().map(|l| l.id).collect();
    assert_eq!(ids, vec![4, 9]);
    // layer_index refers to the source snapshot index, not the output position.
    let layer9 = &frame.field_layers[1];
    assert_eq!(layer9.layer_index, 0);
    assert_close(layer9.screen_bounds.min_x, 100.0, 1e-4, "layer9 min x");
    assert_close(layer9.screen_bounds.max_x, 300.0, 1e-4, "layer9 max x");
    assert_close(layer9.screen_bounds.min_y, 100.0, 1e-4, "layer9 min y");
    assert_close(layer9.screen_bounds.max_y, 200.0, 1e-4, "layer9 max y");
    assert_close(layer9.opacity, 0.5, 1e-6, "layer9 opacity");
    let layer4 = &frame.field_layers[0];
    assert_eq!(layer4.layer_index, 4);
    assert_close(layer4.opacity, 1.0, 1e-6, "opacity clamped to 1");
    assert_close(layer4.screen_bounds.min_x, 200.0, 1e-4, "layer4 min x");
    assert_close(layer4.screen_bounds.min_y, 50.0, 1e-4, "layer4 min y");
    assert_close(layer4.screen_bounds.max_x, 400.0, 1e-4, "layer4 max x");
    assert_close(layer4.screen_bounds.max_y, 150.0, 1e-4, "layer4 max y");
}

#[test]
fn custom_snapshot_impl_and_single_snapshot_api() {
    struct BorrowedSnapshot<'a> {
        tick: u64,
        cells: &'a [RenderCell],
        bonds: &'a [RenderBond],
    }
    impl WorldSnapshotLike for BorrowedSnapshot<'_> {
        fn tick(&self) -> u64 {
            self.tick
        }
        fn cells(&self) -> &[RenderCell] {
            self.cells
        }
        fn bonds(&self) -> &[RenderBond] {
            self.bonds
        }
        fn field_layers(&self) -> &[RenderFieldLayer] {
            &[]
        }
    }

    let cells = [cell(7, 0.0, 0.0, 5.0, 3, 0.5)];
    let bonds: [RenderBond; 0] = [];
    let snapshot = BorrowedSnapshot {
        tick: 99,
        cells: &cells,
        bonds: &bonds,
    };
    assert_eq!(snapshot.tick(), 99);
    assert!(snapshot.field_layers().is_empty());

    let camera = Camera::new(0.0, 0.0, 1.0);
    let frame = build_view_frame(&snapshot, &camera, viewport(), &LodConfig::default());
    assert_eq!(frame.cells.len(), 1);
    assert_eq!(frame.cells[0].id, 7);
    assert_eq!(frame.cells[0].palette, 3);
    assert_eq!(frame.bonds.len(), 0);
    assert!(frame.field_layers.is_empty());
}

fn lod_levels(frame: &vitagene_render::ViewFrame) -> Vec<(u64, LodLevel)> {
    frame
        .cells
        .iter()
        .map(|cell| (cell.id, cell.lod_level))
        .collect()
}

#[test]
fn target_lod_levels_are_classified_on_the_five_level_scale() {
    let camera = Camera::new(0.0, 0.0, 1.0);
    let vp = viewport();
    let config = LodConfig::default();
    let mut snapshot = WorldSnapshot::new(1);
    snapshot.cells = vec![
        cell(1, -120.0, 0.0, 1.0, 0, 0.5),
        cell(2, -60.0, 0.0, 2.0, 0, 0.5),
        cell(3, 0.0, 0.0, 5.0, 0, 0.5),
        cell(4, 60.0, 0.0, 16.0, 0, 0.5),
        cell(5, 120.0, 0.0, 40.0, 0, 0.5),
    ];
    let frame = build_view_frame(&snapshot, &camera, vp, &config);
    let levels = lod_levels(&frame);
    assert_eq!(
        levels,
        vec![
            (1, LodLevel::Lod0),
            (2, LodLevel::Lod1),
            (3, LodLevel::Lod2),
            (4, LodLevel::Lod3),
            (5, LodLevel::Lod4),
        ]
    );
}

#[test]
fn target_lod_hysteresis_is_per_cell_and_deterministic() {
    let camera = Camera::new(0.0, 0.0, 1.0);
    let vp = viewport();
    let config = LodConfig::default();

    let snapshot_with = |radius_a: f32, radius_b: f32| {
        let mut snapshot = WorldSnapshot::new(5);
        snapshot.cells = vec![
            cell(10, -40.0, 0.0, radius_a, 0, 0.5),
            cell(20, 40.0, 0.0, radius_b, 0, 0.5),
        ];
        snapshot
    };

    let mut state = LodState::new();
    let first =
        build_view_frame_with_lod_state(&snapshot_with(5.0, 1.0), &camera, vp, &config, &mut state);
    assert_eq!(first.cell(10).unwrap().lod_level, LodLevel::Lod2);
    assert_eq!(first.cell(20).unwrap().lod_level, LodLevel::Lod0);
    assert_eq!(state.level(10), Some(LodLevel::Lod2));
    assert_eq!(state.level(20), Some(LodLevel::Lod0));

    // Inside the ±10% band around 4.0 px: cell 10 stays LOD2.
    let inside =
        build_view_frame_with_lod_state(&snapshot_with(4.0, 1.0), &camera, vp, &config, &mut state);
    assert_eq!(inside.cell(10).unwrap().lod_level, LodLevel::Lod2);

    let boundary = 4.0_f32;
    let hysteresis = config.target_lod.hysteresis_ratio;
    let lower_edge = boundary * (1.0 - hysteresis);
    let upper_edge = boundary * (1.0 + hysteresis);
    // `RenderCell` stores radii in Q16.16, so stay clear of quantized edges.
    let below_lower = lower_edge - 0.05;
    let above_upper = upper_edge + 0.05;

    // Crossing the lower hysteresis edge (4.0 * 0.9 = 3.6) demotes to LOD1.
    let lowered = build_view_frame_with_lod_state(
        &snapshot_with(below_lower, 1.0),
        &camera,
        vp,
        &config,
        &mut state,
    );
    assert_eq!(lowered.cell(10).unwrap().lod_level, LodLevel::Lod1);

    // Back inside the band at 4.0 stays LOD1 until the upper edge 4.4.
    let inside_again =
        build_view_frame_with_lod_state(&snapshot_with(4.0, 1.0), &camera, vp, &config, &mut state);
    assert_eq!(inside_again.cell(10).unwrap().lod_level, LodLevel::Lod1);
    let raised = build_view_frame_with_lod_state(
        &snapshot_with(above_upper, 1.0),
        &camera,
        vp,
        &config,
        &mut state,
    );
    assert_eq!(raised.cell(10).unwrap().lod_level, LodLevel::Lod2);

    // Repeating the same input keeps the same levels.
    let repeated = build_view_frame_with_lod_state(
        &snapshot_with(above_upper, 1.0),
        &camera,
        vp,
        &config,
        &mut state,
    );
    assert_eq!(lod_levels(&raised), lod_levels(&repeated));

    // Fresh state on the same input, and on a permuted input, yields the same
    // deterministic levels.
    let mut fresh_state = LodState::new();
    let fresh = build_view_frame_with_lod_state(
        &snapshot_with(above_upper, 1.0),
        &camera,
        vp,
        &config,
        &mut fresh_state,
    );
    assert_eq!(lod_levels(&raised), lod_levels(&fresh));

    let mut permuted = snapshot_with(above_upper, 1.0);
    permuted.cells.reverse();
    let mut permuted_state = LodState::new();
    let permuted_frame =
        build_view_frame_with_lod_state(&permuted, &camera, vp, &config, &mut permuted_state);
    assert_eq!(lod_levels(&raised), lod_levels(&permuted_frame));
    assert_eq!(fresh_state, permuted_state);
}

#[test]
fn interpolated_lod_state_uses_interpolated_radius_with_hysteresis() {
    let camera = Camera::new(0.0, 0.0, 1.0);
    let vp = viewport();
    let config = LodConfig::default();
    let mut prev = WorldSnapshot::new(1);
    prev.cells = vec![cell(1, 0.0, 0.0, 5.0, 0, 0.5)];
    let mut cur = WorldSnapshot::new(2);
    cur.cells = vec![cell(1, 0.0, 0.0, 2.6, 0, 0.5)];

    let mut state = LodState::new();
    let initial = build_view_frame_with_lod_state(&prev, &camera, vp, &config, &mut state);
    assert_eq!(initial.cell(1).unwrap().lod_level, LodLevel::Lod2);

    let frame = build_view_frame_interpolated_with_lod_state(
        &prev, &cur, 0.5, &camera, vp, &config, &mut state,
    );
    // Interpolated radius = 3.8 px, inside the LOD2 hysteresis band [3.6, 4.4].
    assert_eq!(frame.cell(1).unwrap().lod_level, LodLevel::Lod2);
    assert_eq!(state.level(1), Some(LodLevel::Lod2));
}

#[test]
fn field_metadata_is_carried_into_view_frame() {
    let camera = Camera::new(0.0, 0.0, 2.0);
    let vp = ViewSize::new(400.0, 300.0);
    let config = LodConfig::default();
    let mut snapshot = WorldSnapshot::new(77);
    snapshot.field_layers = vec![RenderFieldLayer {
        id: 5,
        bounds: WorldRect::new(-50.0, -25.0, 50.0, 25.0),
        width: 2,
        height: 2,
        values: vec![10; 4],
        opacity: 0.6,
        field_id: 12,
        layer: 3,
        channel: 7,
        units: "mg/L".to_string(),
        range: FieldRange::from_f32(-1.0, 5.0),
        scale: FieldScale::Absolute,
        derived: true,
        tick: 77,
    }];
    let frame = build_view_frame(&snapshot, &camera, vp, &config);
    let view = frame
        .field_layer(12, 3)
        .expect("visible field layer with metadata");
    assert_eq!(view.id, 5);
    assert_eq!(view.layer_index, 0);
    assert_eq!(view.field_id, 12);
    assert_eq!(view.layer, 3);
    assert_eq!(view.channel, 7);
    assert_eq!(view.units, "mg/L");
    assert_eq!(
        view.range,
        FieldRange::new(
            vitagene_render::fixed_from_f32(-1.0),
            vitagene_render::fixed_from_f32(5.0)
        )
    );
    assert!(view.range.is_valid());
    assert_eq!(view.scale, FieldScale::Absolute);
    assert!(view.derived);
    assert_eq!(view.tick, 77);
    assert!(frame.field_layer(99, 3).is_none());
}
