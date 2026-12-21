//! VIT-110 / ADR-0019 cell polarity and oriented division placement helpers.

use vitagene_core::{CellId, Fx, Vec2};
use vitagene_morphogenesis::{
    CellPolarity, DIVISION_DIRECTIONS, HEADING_FULL_TURN_RAW, MorphogenesisConfig,
    direction_from_vector, heading_direction_index, heading_for_direction_index,
    plan_division_spawn,
};
use vitagene_physics::PhysicsBody;
use vitagene_world::{Boundary, World, WorldConfig};

fn body(id: u64, x: Fx, y: Fx) -> PhysicsBody {
    PhysicsBody::new(CellId(id), Vec2::new(x, y), Fx::ONE, Fx::from_int(12))
}

#[test]
fn heading_and_direction_index_roundtrip_for_all_16_directions() {
    assert_eq!(HEADING_FULL_TURN_RAW, 65_536);
    for index in 0..16u8 {
        let heading = heading_for_direction_index(index);
        assert_eq!(heading, i32::from(index) * 4_096);
        assert_eq!(heading_direction_index(heading), index);
        let polarity = CellPolarity::from_heading(heading);
        assert_eq!(polarity.direction_index, index);
        assert_eq!(polarity.heading_raw, heading);
        let from_index = CellPolarity::from_direction_index(index);
        assert_eq!(from_index.direction_index, index);
        assert_eq!(from_index.heading_raw, heading);
    }
    // Wrapping and negative raw headings are safe and stay in 0..16.
    assert_eq!(heading_direction_index(65_536 + 4_096), 1);
    assert_eq!(heading_direction_index(-1) % 16, 15);
    assert_eq!(
        heading_for_direction_index(17),
        heading_for_direction_index(1)
    );
}

#[test]
fn direction_from_vector_selects_aligned_fixed_direction() {
    assert_eq!(direction_from_vector(0, 0), 0);
    assert_eq!(direction_from_vector(65_536, 0), 0);
    assert_eq!(direction_from_vector(0, 65_536), 4);
    assert_eq!(direction_from_vector(-65_536, 0), 8);
    assert_eq!(direction_from_vector(0, -65_536), 12);
    assert_eq!(direction_from_vector(-30_000, 30_000), 6);
    assert_eq!(
        direction_from_vector(0, -1),
        heading_direction_index(heading_for_direction_index(12))
    );
}

#[test]
fn preferred_direction_places_daughter_along_heading_on_torus_and_walled_world() {
    let cfg = MorphogenesisConfig::default();
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let world = World::new(
            WorldConfig::new(32, 32, Fx::ONE)
                .with_boundary(boundary)
                .with_chunk_size(8),
        )
        .unwrap();
        let parent = body(1, Fx::from_int(16), Fx::from_int(16));
        let bodies = vec![parent];
        for index in [0u8, 4, 8, 12] {
            let heading = heading_for_direction_index(index);
            let preferred = Some(heading_direction_index(heading));
            let placement = plan_division_spawn(
                &world,
                &bodies,
                parent.id,
                Fx::ONE,
                Fx::ONE,
                preferred,
                &cfg,
            )
            .unwrap();
            match placement {
                vitagene_morphogenesis::DivisionPlacement::Ready {
                    position,
                    direction_index,
                } => {
                    assert_eq!(direction_index, index);
                    let dir = DIVISION_DIRECTIONS[index as usize];
                    let delta = world.min_image_delta(parent.pos, position);
                    let along = i64::from(delta.x.raw()) * i64::from(dir.x.raw())
                        + i64::from(delta.y.raw()) * i64::from(dir.y.raw());
                    assert!(along > 0, "daughter must lie along preferred direction");
                }
                vitagene_morphogenesis::DivisionPlacement::NoSpace => {
                    panic!("open world must allow division")
                }
            }
        }
    }
}
