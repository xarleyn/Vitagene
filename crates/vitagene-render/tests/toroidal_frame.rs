//! Project one copy of a wrapping world, including the two visible seams.

use vitagene_render::fx::FxWorldSize;
use vitagene_render::{
    Camera, LodConfig, RenderBond, RenderCell, Vec2, ViewFrame, ViewSize, WorldSnapshot,
    build_view_frame_interpolated, build_view_frame_interpolated_with_topology,
};

const SIZE: FxWorldSize = FxWorldSize::new(256.0, 128.0);
const VIEW: ViewSize = ViewSize::new(512.0, 256.0);

fn cell(id: u64, x: f32, y: f32) -> RenderCell {
    RenderCell::from_world(id, x, y, 1.0, 0, 1.0)
}

fn frame(previous: &WorldSnapshot, current: &WorldSnapshot, alpha: f32) -> ViewFrame {
    build_view_frame_interpolated_with_topology(
        previous,
        current,
        alpha,
        &Camera::new(128.0, 64.0, 2.0),
        VIEW,
        &LodConfig::default(),
        Some(SIZE),
    )
}

fn bonded(a: Vec2, b: Vec2) -> WorldSnapshot {
    let mut scene = WorldSnapshot::new(1);
    scene.cells = vec![cell(7, b.x, b.y), cell(4, a.x, a.y)];
    scene
        .bonds
        .push(RenderBond::from_strength(91, 4, 7, 3, 1.0));
    scene
}

#[test]
fn crossing_cells_are_picked_only_at_the_interpolated_edge_by_id() {
    let mut prev = WorldSnapshot::new(10);
    prev.cells = vec![
        cell(9, 255.9, 64.0),
        cell(2, 24.0, 0.25),
        cell(5, 80.0, 50.0),
    ];
    let mut cur = WorldSnapshot::new(11);
    cur.cells = vec![
        cell(2, 24.0, 127.75),
        cell(7, 50.0, 30.0),
        cell(9, 0.1, 64.0),
    ];
    let mid = frame(&prev, &cur, 0.5);
    assert_eq!(
        mid.cells.iter().map(|c| c.id).collect::<Vec<_>>(),
        [2, 7, 9]
    );
    assert_eq!(mid.cell(9).unwrap().world_x, 0.0);
    assert_eq!(mid.cell(2).unwrap().world_y, 0.0);
    assert_eq!(mid.cell(7).unwrap().alpha, 0.5);
    assert_eq!(mid.pick(Vec2::new(0.0, 128.0)).unwrap().cell_id, 9);
    assert_eq!(mid.pick(Vec2::new(48.0, 255.0)).unwrap().cell_id, 2);
    assert!(mid.pick(VIEW.center()).is_none());
    assert!(frame(&prev, &cur, 0.25).cell(9).unwrap().world_x > 255.9);
    assert!(frame(&prev, &cur, 0.75).cell(9).unwrap().world_x < 0.1);
    assert!(frame(&prev, &cur, 0.0).cell(7).is_none());
    assert_eq!(
        frame(&prev, &cur, f32::NAN).cell(9).unwrap().world_x,
        cur.cells[2].world_position().x
    );
}

#[test]
fn flat_and_invalid_topologies_keep_the_original_projection() {
    let prev = bonded(Vec2::new(255.0, 64.0), Vec2::new(1.0, 64.0));
    let cur = bonded(Vec2::new(1.0, 64.0), Vec2::new(255.0, 64.0));
    let camera = Camera::new(128.0, 64.0, 2.0);
    let config = LodConfig::default();
    for alpha in [0.0, 0.5, 1.0] {
        let flat = build_view_frame_interpolated(&prev, &cur, alpha, &camera, VIEW, &config);
        assert_eq!(flat.cell(4).unwrap().world_x, 255.0 - 254.0 * alpha);
        assert_eq!(flat.bonds.len(), 1);
        for size in [
            None,
            Some(FxWorldSize::new(0.0, 10.0)),
            Some(FxWorldSize::new(10.0, f32::NAN)),
        ] {
            let actual = build_view_frame_interpolated_with_topology(
                &prev, &cur, alpha, &camera, VIEW, &config, size,
            );
            assert_eq!(actual.cells, flat.cells);
            assert_eq!(actual.bonds, flat.bonds);
        }
    }
}

#[test]
fn split_bond_follows_interpolated_endpoints_and_preserves_identity() {
    let prev = bonded(Vec2::new(253.0, 64.0), Vec2::new(1.0, 64.0));
    let cur = bonded(Vec2::new(255.0, 64.0), Vec2::new(3.0, 64.0));
    let mid = frame(&prev, &cur, 0.5);
    assert_eq!(mid.total_bonds, 1);
    assert_eq!(mid.bonds.len(), 2);
    for segment in &mid.bonds {
        assert_eq!(
            (segment.bond_id, segment.a_id, segment.b_id, segment.signal),
            (91, 4, 7, 3)
        );
        assert_eq!(segment.a.distance(segment.b), 4.0);
    }
    assert_eq!(mid.bonds[0].a.x, mid.cell(4).unwrap().screen_x);
    assert_eq!(mid.bonds[0].b.x, VIEW.width);
    assert_eq!(mid.bonds[1].a.x, 0.0);
    assert_eq!(mid.bonds[1].b.x, mid.cell(7).unwrap().screen_x);
}

#[test]
fn corner_crossings_are_ordered_and_do_not_create_empty_segments() {
    // Both axes wrap at the same instant, then at distinct instants.
    for (a, b, count, length) in [
        (
            Vec2::new(255.0, 127.0),
            Vec2::new(1.0, 1.0),
            2,
            8.0_f32.sqrt(),
        ),
        (
            Vec2::new(255.0, 125.0),
            Vec2::new(3.0, 1.0),
            3,
            32.0_f32.sqrt(),
        ),
        (
            Vec2::new(0.0, 0.0),
            Vec2::new(255.0, 127.0),
            1,
            2.0_f32.sqrt(),
        ),
    ] {
        for (start, end) in [(a, b), (b, a)] {
            let scene = bonded(start, end);
            let view = frame(&scene, &scene, 1.0);
            assert_eq!(view.bonds.len(), count);
            let mut total = 0.0;
            for segment in &view.bonds {
                assert_ne!(segment.a, segment.b);
                total += segment.a.distance(segment.b);
            }
            assert!((total - length * view.camera.zoom()).abs() < 0.001);
        }
    }
}

#[test]
fn zoomed_edge_keeps_the_local_segment_even_when_the_other_cell_is_culled() {
    let scene = bonded(Vec2::new(255.0, 64.0), Vec2::new(1.0, 64.0));
    let at = |x| {
        build_view_frame_interpolated_with_topology(
            &scene,
            &scene,
            1.0,
            &Camera::new(x, 64.0, 16.0),
            ViewSize::new(96.0, 96.0),
            &LodConfig::default(),
            Some(SIZE),
        )
    };
    for (x, id) in [(0.0, 7), (256.0, 4)] {
        let view = at(x);
        assert_eq!(view.cells.len(), 1);
        assert_eq!(view.cells[0].id, id);
        assert_eq!(view.bonds.len(), 1);
        assert_eq!(view.bonds[0].a.distance(view.bonds[0].b), 16.0);
    }
    assert!(at(128.0).bonds.is_empty());
}

#[test]
fn exact_half_period_moves_towards_positive_coordinates_on_both_axes() {
    let prev = bonded(Vec2::new(160.0, 16.0), Vec2::new(16.0, 80.0));
    let cur = bonded(Vec2::new(32.0, 80.0), Vec2::new(144.0, 16.0));
    let mid = frame(&prev, &cur, 0.5);
    let a = mid.cell(4).unwrap();
    let b = mid.cell(7).unwrap();
    assert_eq!((a.world_x, a.world_y), (224.0, 48.0));
    assert_eq!((b.world_x, b.world_y), (80.0, 112.0));
}
