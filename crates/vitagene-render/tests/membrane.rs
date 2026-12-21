use vitagene_render::{
    Camera, LodConfig, RenderBond, RenderCell, Vec2, ViewFrame, ViewSize, WorldSnapshot,
    build_view_frame, build_view_frame_interpolated_with_topology, fx::FxWorldSize,
    membrane::membranes,
};

fn tissue(points: &[(f32, f32)], links: &[(u64, u64)]) -> WorldSnapshot {
    let mut scene = WorldSnapshot::new(1);
    for (i, &(x, y)) in points.iter().enumerate() {
        scene
            .cells
            .push(RenderCell::from_world(i as u64 + 1, x, y, 1.0, 0, 0.5));
    }
    for (i, &(a, b)) in links.iter().enumerate() {
        scene
            .bonds
            .push(RenderBond::from_strength(i as u64 + 1, a, b, 0, 1.0));
    }
    scene
}

fn project(scene: &WorldSnapshot, zoom: f32) -> ViewFrame {
    build_view_frame(
        scene,
        &Camera::new(0.0, 0.0, zoom),
        ViewSize::new(1024.0, 768.0),
        &LodConfig::default(),
    )
}

#[test]
fn only_bonded_neighbours_merge_and_breaking_the_bridge_separates_them() {
    let mut scene = tissue(
        &[(-4.0, 0.0), (-2.0, 0.0), (0.0, 0.0), (2.0, 0.0), (4.0, 0.0)],
        &[(1, 2), (3, 4), (2, 3)],
    );
    let frame = project(&scene, 30.0);
    let all = membranes(&frame, None);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].loops.len(), 1);
    let edge = frame.cell(4).unwrap().screen_x;
    let stranger = frame.cell(5).unwrap().screen_x;
    let max_x = all[0].loops[0].iter().map(|p| p.x).fold(0.0, f32::max);
    assert!(max_x > edge + 30.0 && max_x < stranger);
    assert!(membranes(&project(&scene, 4.0), None).is_empty());
    scene.bonds.pop();
    let cut = project(&scene, 30.0);
    let split = membranes(&cut, None);
    assert_eq!(split.len(), 2);
    assert_eq!(membranes(&cut, Some(4))[0], split[1]);
    scene.bonds.clear();
    assert!(membranes(&project(&scene, 30.0), None).is_empty());
}

#[test]
fn hollow_ring_has_two_oppositely_wound_paths_and_no_pick_in_the_hole() {
    let points: Vec<_> = (0..12)
        .map(|i| {
            let (y, x) = (i as f32 * std::f32::consts::TAU / 12.0).sin_cos();
            (4.0 * x, 4.0 * y)
        })
        .collect();
    let links: Vec<_> = (1..=12).map(|i| (i, i % 12 + 1)).collect();
    let frame = project(&tissue(&points, &links), 35.0);
    let shapes = membranes(&frame, None);
    assert_eq!(shapes.len(), 1);
    let rings = &shapes[0].loops;
    assert_eq!(rings.len(), 2);
    let winding = |ring: &[Vec2]| {
        ring.iter()
            .zip(ring.iter().cycle().skip(1))
            .map(|(a, b)| a.x * b.y - a.y * b.x)
            .sum::<f32>()
    };
    assert!(winding(&rings[0]) * winding(&rings[1]) < 0.0);
    assert!(frame.pick(frame.viewport.center()).is_none());
}

#[test]
fn skip_seam_fragments_long_bonds_and_culled_endpoints() {
    let scene = tissue(&[(0.2, 1.0), (2.8, 1.0)], &[(1, 2)]);
    let frame = build_view_frame_interpolated_with_topology(
        &scene,
        &scene,
        0.5,
        &Camera::new(1.5, 1.0, 20.0),
        ViewSize::new(100.0, 100.0),
        &LodConfig::default(),
        Some(FxWorldSize::new(3.0, 4.0)),
    );
    assert_eq!(frame.bonds.len(), 2);
    assert!(membranes(&frame, None).is_empty());
    assert_eq!(membranes(&project(&scene, 20.0), None).len(), 1);
    for x in [9.0, 100.0] {
        let scene = tissue(&[(0.0, 0.0), (x, 0.0)], &[(1, 2)]);
        let frame = build_view_frame_interpolated_with_topology(
            &scene,
            &scene,
            0.5,
            &Camera::new(0.0, 0.0, 20.0),
            ViewSize::new(1024.0, 768.0),
            &LodConfig::default(),
            Some(FxWorldSize::new(256.0, 256.0)),
        );
        assert_eq!(frame.cells.len(), if x == 9.0 { 2 } else { 1 });
        assert_eq!(frame.bonds.len(), 1);
        assert!(membranes(&frame, None).is_empty());
    }
}

#[test]
fn limits_favour_selected_tissue_and_never_emit_partial_paths() {
    let points: Vec<_> = (0..80)
        .map(|i| ((i % 10) as f32 * 2.0, (i / 10) as f32 * 3.0))
        .collect();
    let links: Vec<_> = (1..80).step_by(2).map(|i| (i, i + 1)).collect();
    let frame = project(&tissue(&points, &links), 12.0);
    let shapes = membranes(&frame, Some(80));
    assert!(!shapes.is_empty() && shapes.len() <= 32);
    assert!(shapes[0].loops[0].iter().all(|p| p.y < 160.0));
    let rings = shapes.iter().flat_map(|s| &s.loops);
    assert!(rings.clone().map(Vec::len).sum::<usize>() <= 1600);
    for ring in rings {
        assert!(ring[0].distance(ring[ring.len() - 1]) < 9.0);
        assert!(ring.iter().all(|p| p.is_finite()));
    }
}
