use super::*;
use proptest::prelude::*;

#[test]
fn new_and_geometry_accessors() {
    let config = WorldConfig::new(4, 2, Fx::from_int(2)).with_chunk_size(3);
    let world = World::new(config).unwrap();
    assert_eq!(world.width_cells(), 4);
    assert_eq!(world.height_cells(), 2);
    assert_eq!(world.cell_size(), Fx::from_int(2));
    assert_eq!(world.chunk_size(), 3);
    assert_eq!(world.chunks_x(), 2);
    assert_eq!(world.chunks_y(), 1);
    assert_eq!(world.chunk_count(), 2);
    assert_eq!(world.world_width(), Fx::from_int(8));
    assert_eq!(world.world_height(), Fx::from_int(4));
    assert_eq!(world.world_size(), Vec2::from_ints(8, 4));
    assert_eq!(world.iter_chunks().count(), 2);
    assert_eq!(world.chunk_rect(ChunkPos::new(1, 0)).unwrap().width, 1);
    assert!(world.chunk_rect(ChunkPos::new(2, 0)).is_none());
}

#[test]
fn invalid_config_is_rejected() {
    let config = WorldConfig {
        width_cells: 0,
        ..WorldConfig::default()
    };
    assert_eq!(
        World::new(config),
        Err(WorldError::Config(WorldConfigError::ZeroDimensions))
    );
}

#[test]
fn field_access_and_totals() {
    let mut world = World::new(WorldConfig::new(3, 3, Fx::ONE)).unwrap();
    world.set_field(FieldChannel::Light, 1, 2, Fx::from_int(4));
    assert_eq!(world.get_field(FieldChannel::Light, 1, 2), Fx::from_int(4));
    assert_eq!(world.try_get_field(FieldChannel::Light, 3, 2), None);
    assert_eq!(world.field_total_raw(FieldChannel::Light), 4 * 65536);
    world.set_field_next(FieldChannel::Light, 0, 0, Fx::ONE);
    assert_eq!(world.get_field_next(FieldChannel::Light, 0, 0), Fx::ONE);
    assert_eq!(world.get_field(FieldChannel::Light, 0, 0), Fx::ZERO);
    world.swap_field_buffers();
    assert_eq!(world.get_field(FieldChannel::Light, 0, 0), Fx::ONE);
    world.fill_field(FieldChannel::Nutrients, Fx::from_int(2));
    assert_eq!(
        world.field_totals_raw()[FieldChannel::Nutrients.index()],
        9 * 2 * 65536
    );
    world.fill_field(FieldChannel::Light, Fx::from_int(5));
    world.fill_field(FieldChannel::Toxins, Fx::from_int(1));
    assert_eq!(world.field_total_matter_raw(), 9 * (2 + 1) * 65536);
    world.set_flow(0, 1, Vec2::new(Fx::NEG_ONE, Fx::from_ratio(3, 2)));
    assert_eq!(world.max_abs_flow_component(), Fx::from_ratio(3, 2));
}

#[test]
fn coordinate_helpers() {
    let mut torus =
        World::new(WorldConfig::new(4, 4, Fx::from_int(10)).with_boundary(Boundary::Toroidal))
            .unwrap();
    assert_eq!(torus.cell_center(0, 0), Some(Vec2::from_ints(5, 5)));
    assert_eq!(torus.cell_center(1, 0), Some(Vec2::from_ints(15, 5)));
    assert_eq!(torus.cell_center(4, 0), None);
    assert_eq!(torus.world_to_cell(Vec2::from_ints(-1, 25)), Some((3, 2)));
    assert_eq!(
        torus.normalize_position(Vec2::from_ints(-1, 41)),
        Vec2::from_ints(39, 1)
    );
    torus.set_field(FieldChannel::Light, 0, 0, Fx::ONE);

    let walled =
        World::new(WorldConfig::new(4, 4, Fx::from_int(10)).with_boundary(Boundary::Walled))
            .unwrap();
    assert_eq!(walled.world_to_cell(Vec2::from_ints(40, 5)), Some((3, 0)));
    assert_eq!(walled.world_to_cell(Vec2::from_ints(-1, 5)), None);
    assert_eq!(walled.world_to_cell(Vec2::from_ints(41, 5)), None);
}

#[test]
fn wide_offset_position_wraps_both_axes_and_clamps_at_walls() {
    let grid = WorldConfig::new(7, 2, Fx::from_int(4_681));
    let torus = World::new(grid).unwrap();
    let walls = World::new(grid.with_boundary(Boundary::Walled)).unwrap();
    let start = Vec2::new(torus.world_width() - Fx::HALF, Fx::HALF);
    let step = Vec2::new(Fx::from_int(2), -Fx::from_ratio(3, 2));
    let wrapped = Vec2::new(Fx::from_ratio(3, 2), torus.world_height() - Fx::ONE);
    assert_eq!(torus.offset_position(start, step), wrapped);
    assert_eq!(torus.offset_position(wrapped, -step), start);
    assert_eq!(
        walls.offset_position(start, step),
        Vec2::new(walls.world_width(), Fx::ZERO)
    );

    // Both sums overflow i32. Modulo i32::MAX raw units they are
    // congruent to zero and minus two.
    let large = World::new(WorldConfig::new(1, 1, Fx::MAX)).unwrap();
    let extreme = Vec2::new(Fx::MAX, Fx::MIN);
    assert_eq!(
        large.offset_position(extreme, extreme),
        Vec2::new(Fx::ZERO, Fx::MAX - Fx::from_raw(2))
    );
}

#[test]
fn bilinear_sampling_constant_and_gradient() {
    let mut world =
        World::new(WorldConfig::new(4, 4, Fx::from_int(10)).with_boundary(Boundary::Walled))
            .unwrap();
    world.fill_field(FieldChannel::Temperature, Fx::from_int(5));
    for pos in [
        Vec2::from_ints(0, 0),
        Vec2::from_ints(12, 17),
        Vec2::from_ints(40, 40),
        Vec2::from_ints(-50, 500),
    ] {
        assert_eq!(
            world.sample_field(FieldChannel::Temperature, pos),
            Fx::from_int(5)
        );
    }
    world.fill_field(FieldChannel::Temperature, Fx::ZERO);
    world.set_field(FieldChannel::Temperature, 0, 0, Fx::from_int(1));
    world.set_field(FieldChannel::Temperature, 1, 0, Fx::from_int(3));
    world.set_field(FieldChannel::Temperature, 0, 1, Fx::from_int(5));
    world.set_field(FieldChannel::Temperature, 1, 1, Fx::from_int(7));
    // Cell centers return exact values.
    assert_eq!(
        world.sample_field(FieldChannel::Temperature, Vec2::from_ints(5, 5)),
        Fx::from_int(1)
    );
    assert_eq!(
        world.sample_field(FieldChannel::Temperature, Vec2::from_ints(15, 15)),
        Fx::from_int(7)
    );
    // Center of the 2x2 block is the average of 1, 3, 5, 7 -> 4.
    assert_eq!(
        world.sample_field(FieldChannel::Temperature, Vec2::from_ints(10, 10)),
        Fx::from_int(4)
    );
    // Midpoint of the top edge (between 1 and 3) -> 2.
    assert_eq!(
        world.sample_field(FieldChannel::Temperature, Vec2::from_ints(10, 5)),
        Fx::from_int(2)
    );
}

#[test]
fn toroidal_and_walled_interpolation_at_border() {
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let mut world =
            World::new(WorldConfig::new(4, 1, Fx::from_int(10)).with_boundary(boundary)).unwrap();
        world.set_field(FieldChannel::Light, 0, 0, Fx::from_int(1));
        world.set_field(FieldChannel::Light, 3, 0, Fx::from_int(3));
        let at_left_edge = world.sample_field(FieldChannel::Light, Vec2::from_ints(0, 5));
        if boundary == Boundary::Toroidal {
            assert_eq!(at_left_edge, Fx::from_int(2));
        } else {
            assert_eq!(at_left_edge, Fx::from_int(1));
        }
    }
}

#[test]
fn nearest_sampling_rounds_ties_up() {
    let mut world =
        World::new(WorldConfig::new(2, 1, Fx::from_int(10)).with_boundary(Boundary::Walled))
            .unwrap();
    world.set_field(FieldChannel::Light, 0, 0, Fx::from_int(1));
    world.set_field(FieldChannel::Light, 1, 0, Fx::from_int(3));
    // Cell centers are at x=5 and x=15; x=10 is the exact tie between them.
    assert_eq!(
        world.sample_field_nearest(FieldChannel::Light, Vec2::from_ints(5, 5)),
        Fx::from_int(1)
    );
    assert_eq!(
        world.sample_field_nearest(FieldChannel::Light, Vec2::from_ints(9, 5)),
        Fx::from_int(1)
    );
    assert_eq!(
        world.sample_field_nearest(FieldChannel::Light, Vec2::from_ints(10, 5)),
        Fx::from_int(3)
    );
    assert_eq!(
        world.sample_field_nearest(FieldChannel::Light, Vec2::from_ints(15, 5)),
        Fx::from_int(3)
    );
}

#[test]
fn flow_set_get_and_sampling() {
    let mut world =
        World::new(WorldConfig::new(2, 2, Fx::from_int(10)).with_boundary(Boundary::Walled))
            .unwrap();
    world.set_flow(0, 0, Vec2::from_ints(2, 0));
    world.set_flow(1, 0, Vec2::from_ints(4, 0));
    assert_eq!(world.get_flow(1, 0), Vec2::from_ints(4, 0));
    assert_eq!(world.flow().try_get(2, 0), None);
    // Midpoint between cell centers (5,5) and (15,5) is (10,5).
    assert_eq!(
        world.sample_flow(Vec2::from_ints(10, 5)),
        Vec2::from_ints(3, 0)
    );
    world.fill_flow(Vec2::from_ints(1, 1));
    assert_eq!(
        world.sample_flow(Vec2::from_ints(3, 7)),
        Vec2::from_ints(1, 1)
    );
}

#[test]
fn entity_lifecycle_with_world_wrappers() {
    let mut world =
        World::new(WorldConfig::new(10, 10, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
    let a = CellId::new(1);
    let b = CellId::new(2);
    world.insert_cell(a, Vec2::from_ints(2, 2)).unwrap();
    world.insert_cell(b, Vec2::from_ints(3, 3)).unwrap();
    assert_eq!(
        world.query_radius(Vec2::from_ints(2, 2), Fx::from_int(2)),
        vec![a, b]
    );
    world.move_cell(a, Vec2::from_ints(8, 8)).unwrap();
    assert_eq!(world.cell_position(a), Some(Vec2::from_ints(8, 8)));
    assert_eq!(world.query_aabb(Vec2::ZERO, Vec2::from_ints(4, 4)), vec![b]);
    assert_eq!(world.remove_cell(b), Some(Vec2::from_ints(3, 3)));
    assert_eq!(world.remove_cell(b), None);
}

#[test]
fn resize_preserves_fields_and_cells() {
    let mut world = World::new(
        WorldConfig::new(4, 4, Fx::ONE)
            .with_chunk_size(2)
            .with_boundary(Boundary::Walled),
    )
    .unwrap();
    world.set_field(FieldChannel::Nutrients, 1, 1, Fx::from_int(5));
    world.set_field(FieldChannel::Nutrients, 3, 3, Fx::from_int(9));
    world.set_flow(1, 1, Vec2::from_ints(2, 0));
    world
        .insert_cell(CellId::new(7), Vec2::from_ints(3, 3))
        .unwrap();
    world.resize(3, 5).unwrap();
    assert_eq!(world.width_cells(), 3);
    assert_eq!(world.height_cells(), 5);
    assert_eq!(
        world.get_field(FieldChannel::Nutrients, 1, 1),
        Fx::from_int(5)
    );
    assert_eq!(world.get_field(FieldChannel::Nutrients, 2, 2), Fx::ZERO);
    assert_eq!(world.get_flow(1, 1), Vec2::from_ints(2, 0));
    // The cell at (3,3) is clamped under the walled boundary of the smaller world.
    assert_eq!(
        world.cell_position(CellId::new(7)),
        Some(Vec2::from_ints(3, 3))
    );
    assert_eq!(world.chunks_x(), 2);
    assert_eq!(world.chunks_y(), 3);
}

#[test]
fn min_image_delta_toroidal_and_walled() {
    let torus =
        World::new(WorldConfig::new(10, 8, Fx::ONE).with_boundary(Boundary::Toroidal)).unwrap();
    // Wrap across the positive/negative world borders.
    assert_eq!(
        torus.min_image_delta(Vec2::from_ints(9, 1), Vec2::from_ints(0, 2)),
        Vec2::from_ints(1, 1)
    );
    assert_eq!(
        torus.min_image_delta(Vec2::from_ints(1, 7), Vec2::from_ints(9, 0)),
        Vec2::from_ints(-2, 1)
    );
    // Exact half-extent ties keep the positive direction.
    assert_eq!(
        torus.min_image_delta(Vec2::from_ints(0, 0), Vec2::from_ints(5, 4)),
        Vec2::from_ints(5, 4)
    );
    // Interior deltas are unchanged.
    assert_eq!(
        torus.min_image_delta(
            Vec2::new(Fx::from_ratio(3, 2), Fx::from_ratio(1, 4)),
            Vec2::new(Fx::from_ratio(7, 2), Fx::from_ratio(5, 4)),
        ),
        Vec2::from_ints(2, 1)
    );
    // Free function matches the World method.
    assert_eq!(
        min_image_delta(
            Vec2::from_ints(10, 8),
            Boundary::Toroidal,
            Vec2::from_ints(9, 1),
            Vec2::from_ints(0, 2),
        ),
        Vec2::from_ints(1, 1)
    );

    let walled =
        World::new(WorldConfig::new(10, 8, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
    assert_eq!(
        walled.min_image_delta(Vec2::from_ints(9, 1), Vec2::from_ints(0, 2)),
        Vec2::from_ints(-9, 1)
    );
    // A delta plus its reverse adds to zero away from half-extent ties.
    let a = Vec2::from_ints(2, 6);
    let b = Vec2::from_ints(9, 1);
    let ab = torus.min_image_delta(a, b);
    let ba = torus.min_image_delta(b, a);
    assert_eq!(ab + ba, Vec2::ZERO);
}

#[test]
fn default_world_is_valid() {
    let world = World::default();
    assert_eq!(world.width_cells(), 256);
    assert_eq!(world.height_cells(), 256);
    assert!(world.spatial().is_empty());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn resize_preserves_overlap(
        old_w in 1u32..=6,
        old_h in 1u32..=6,
        new_w in 1u32..=6,
        new_h in 1u32..=6,
        values in prop::collection::vec(-1000i32..=1000, 0..36),
    ) {
        let mut world = World::new(
            WorldConfig::new(old_w, old_h, Fx::ONE).with_boundary(Boundary::Walled),
        ).unwrap();
        let mut expected = vec![Fx::ZERO; (old_w * old_h) as usize];
        for (i, value) in values.iter().enumerate().take(expected.len()) {
            let x = i as u32 % old_w;
            let y = i as u32 / old_w;
            let fx = Fx::from_raw(*value);
            world.set_field(FieldChannel::Oxygen, x, y, fx);
            expected[i] = fx;
        }
        world.resize(new_w, new_h).unwrap();
        for y in 0..new_h {
            for x in 0..new_w {
                let got = world.get_field(FieldChannel::Oxygen, x, y);
                let want = if x < old_w && y < old_h {
                    expected[(y * old_w + x) as usize]
                } else {
                    Fx::ZERO
                };
                prop_assert_eq!(got, want);
            }
        }
    }
}
