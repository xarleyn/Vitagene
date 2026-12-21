//! Property invariants for deterministic physics stepping (VIT-100).

use proptest::prelude::*;
use vitagene_core::{CellId, Fx, Tick, Vec2};
use vitagene_physics::{BondStore, PhysicsBody, PhysicsConfig, step_physics};
use vitagene_world::{World, WorldConfig};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn physics_step_is_deterministic_and_bounded(
        raw in prop::collection::vec(
            (0i32..=1_048_575, 0i32..=1_048_575, -65_536i32..=65_536, -65_536i32..=65_536),
            1..=4,
        ),
        tick in any::<u64>(),
    ) {
        let world = World::new(WorldConfig::new(16, 16, Fx::ONE)).unwrap();
        let config = PhysicsConfig::default();
        prop_assert_eq!(config.validate(), Ok(()));
        let mut bodies = Vec::with_capacity(raw.len());
        for (index, (x, y, vx, vy)) in raw.iter().enumerate() {
            let position = Vec2::new(Fx::from_raw(*x), Fx::from_raw(*y));
            let velocity = Vec2::new(Fx::from_raw(*vx), Fx::from_raw(*vy));
            let body = PhysicsBody::new(
                CellId(index as u64 + 1),
                position,
                Fx::ONE,
                Fx::from_int(12),
            )
            .with_velocity(velocity);
            bodies.push(body);
        }
        let mut bodies_a = bodies.clone();
        let mut bodies_b = bodies;
        let mut bonds_a = BondStore::new();
        let mut bonds_b = BondStore::new();
        let report_a =
            step_physics(&world, &mut bodies_a, &mut bonds_a, &config, Tick(tick)).unwrap();
        let report_b =
            step_physics(&world, &mut bodies_b, &mut bonds_b, &config, Tick(tick)).unwrap();
        prop_assert_eq!(&report_a, &report_b);
        prop_assert_eq!(&bodies_a, &bodies_b);
        prop_assert_eq!(&bonds_a, &bonds_b);
        prop_assert_eq!(report_a.tick, Tick(tick));
        prop_assert_eq!(report_a.body_count, bodies_a.len() as u32);
        prop_assert_eq!(report_a.alive_count, bodies_a.len() as u32);
        prop_assert_eq!(report_a.active_bonds, 0);
        for body in &bodies_a {
            prop_assert!(body.alive);
            prop_assert!(body.radius > Fx::ZERO);
            prop_assert!(body.mass > Fx::ZERO);
            prop_assert!(body.vel.x.raw().abs() <= config.max_speed.raw());
            prop_assert!(body.vel.y.raw().abs() <= config.max_speed.raw());
            prop_assert!(body.pos.x.raw() >= 0);
            prop_assert!(body.pos.y.raw() >= 0);
        }
    }
}

#[test]
fn component_helpers_are_monotonic() {
    let config = PhysicsConfig::default();
    let small_radius = vitagene_physics::radius_from_components(
        Fx::from_raw(65_536),
        Fx::from_raw(65_536),
        &config,
    );
    let large_radius = vitagene_physics::radius_from_components(
        Fx::from_raw(4 * 65_536),
        Fx::from_raw(4 * 65_536),
        &config,
    );
    assert!(large_radius >= small_radius);
    let small_mass = vitagene_physics::mass_for_components(
        Fx::from_raw(65_536),
        Fx::from_raw(0),
        Fx::from_raw(0),
        Fx::from_raw(0),
        Fx::from_raw(0),
        &config,
    );
    let large_mass = vitagene_physics::mass_for_components(
        Fx::from_raw(4 * 65_536),
        Fx::from_raw(0),
        Fx::from_raw(0),
        Fx::from_raw(0),
        Fx::from_raw(0),
        &config,
    );
    assert!(large_mass >= small_mass);
    assert_eq!(
        vitagene_physics::radius_from_mass(small_mass, &config),
        vitagene_physics::radius_from_mass(small_mass, &config)
    );
}
