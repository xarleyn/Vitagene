//! Geometry and allocation bounds of the opt-in four_shoals layout.

use vitagene_core::{Fx, Vec2};
use vitagene_scheduler::{SimConfig, founder_positions, four_shoals};
use vitagene_world::{Boundary, World, WorldConfig};

fn settings(side: u32, count: u32) -> SimConfig {
    SimConfig {
        world: WorldConfig::new(side, side, Fx::ONE),
        initial_cells: count,
        ..SimConfig::default()
    }
}

#[test]
fn four_shoals_keeps_the_original_row_major_order_inside_each_group() {
    let config = settings(512, 128);
    // Same physical extent without allocating a full field to get a lattice.
    let world = World::new(WorldConfig::new(1, 1, Fx::from_int(512))).unwrap();
    let reference = founder_positions(32, &world, Fx::from_int(4));
    let positions = four_shoals(&config).unwrap();
    assert_eq!(positions.len(), 128);
    for (group, (x, y)) in [(-80, -80), (80, -80), (-80, 80), (80, 80)]
        .into_iter()
        .enumerate()
    {
        for (slot, center) in reference.iter().enumerate() {
            assert_eq!(
                positions[group * 32 + slot],
                *center + Vec2::from_ints(x, y)
            );
        }
    }
    assert_eq!(positions[0], Vec2::from_ints(166, 166));
    assert_eq!(positions[31], Vec2::from_ints(170, 186));
}

#[test]
fn four_shoals_scales_each_physical_axis_and_assigns_remainders_in_order() {
    let mut config = SimConfig {
        world: WorldConfig::new(128, 64, Fx::from_int(2)),
        initial_spacing: Fx::from_int(6),
        ..SimConfig::default()
    };
    for count in 1..=35 {
        config.initial_cells = count;
        let positions = four_shoals(&config).unwrap();
        assert_eq!(positions.len(), count as usize);
        let mut previous = 0;
        let mut counts = [0; 4];
        for point in positions {
            let group = usize::from(point.x > Fx::from_int(128))
                + 2 * usize::from(point.y > Fx::from_int(64));
            assert!(group >= previous);
            counts[group] += 1;
            previous = group;
        }
        for (index, actual) in counts.into_iter().enumerate() {
            assert_eq!(actual, count / 4 + u32::from((index as u32) < count % 4));
        }
    }
    config.initial_cells = 9;
    let positions = four_shoals(&config).unwrap();
    let expected = [
        (85, 41),
        (91, 41),
        (85, 47),
        (165, 44),
        (171, 44),
        (85, 84),
        (91, 84),
        (165, 84),
        (171, 84),
    ];
    assert_eq!(positions, expected.map(|(x, y)| Vec2::from_ints(x, y)));
}

#[test]
fn four_shoals_respects_disc_diameters_at_the_seam_and_rejects_impossible_inputs() {
    for boundary in [Boundary::Walled, Boundary::Toroidal] {
        let mut config = settings(44, 128);
        config.world.boundary = boundary;
        let positions = four_shoals(&config).unwrap();
        let world = World::new(config.world).unwrap();
        let diameter = i64::from(Fx::from_int(2).raw());
        for (i, &a) in positions.iter().enumerate() {
            for &b in &positions[i + 1..] {
                let d = world.min_image_delta(a, b);
                let squared = i64::from(d.x.raw()).pow(2) + i64::from(d.y.raw()).pow(2);
                assert!(squared >= diameter * diameter);
            }
        }
        config.world.width_cells -= 1;
        assert!(four_shoals(&config).is_err());
    }
    let mut config = settings(512, 128);
    config.initial_spacing = Fx::ONE;
    assert!(four_shoals(&config).is_err());
    config.initial_spacing = Fx::MAX;
    assert!(four_shoals(&config).is_err());
    config.initial_cells = u32::MAX;
    config.max_cells = u32::MAX;
    let error = four_shoals(&config).unwrap_err().to_string();
    assert!(error.contains("65535"), "{error}");
    assert!(four_shoals(&settings(512, 0)).is_err());
}
