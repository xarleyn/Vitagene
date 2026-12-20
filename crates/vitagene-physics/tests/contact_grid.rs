//! Versioned contact discovery on sparse, narrow and partially wrapped grids.

use vitagene_core::{CellId, Fx, Tick, Vec2};
use vitagene_physics::{
    BondStore, PhysicsBody, PhysicsConfig, PhysicsStepReport, step_physics, step_physics_with_flow,
};
use vitagene_world::{Boundary, World, WorldConfig};

fn config(solver_version: u16) -> PhysicsConfig {
    PhysicsConfig {
        solver_version,
        ..PhysicsConfig::default()
    }
}

fn disc(id: u64, x_eighths: i64, y_eighths: i64) -> PhysicsBody {
    PhysicsBody::new(
        CellId(id),
        Vec2::new(Fx::from_ratio(x_eighths, 8), Fx::from_ratio(y_eighths, 8)),
        Fx::ONE,
        Fx::from_int(12),
    )
}

// Direct reference for small, unbonded fixtures only. No bucket arithmetic.
fn overlaps(world: &World, bodies: &[PhysicsBody]) -> u32 {
    let mut count = 0;
    for (i, a) in bodies.iter().enumerate() {
        for b in &bodies[i + 1..] {
            if !a.alive || !b.alive {
                continue;
            }
            let d = world.min_image_delta(a.pos, b.pos);
            let dx = i128::from(d.x.raw());
            let dy = i128::from(d.y.raw());
            let radii = i128::from(a.radius.raw()) + i128::from(b.radius.raw());
            if dx * dx + dy * dy < radii * radii {
                count += 1;
            }
        }
    }
    count
}

fn step(world: &World, bodies: &mut [PhysicsBody], version: u16) -> PhysicsStepReport {
    step_physics(
        world,
        bodies,
        &mut BondStore::new(),
        &config(version),
        Tick(1),
    )
    .unwrap()
}

fn check_v2_both_orders(world: &World, bodies: &[PhysicsBody]) {
    let expected = overlaps(world, bodies);
    let mut forward = bodies.to_vec();
    let mut backward = bodies.to_vec();
    backward.reverse();
    let run = |bodies: &mut [PhysicsBody]| {
        step_physics_with_flow(world, bodies, &mut BondStore::new(), &config(2), Tick(1)).unwrap()
    };
    let report = run(&mut forward);
    assert_eq!(report.contact_pairs, expected, "world={:?}", world.config());
    assert_eq!(run(&mut backward), report);
    // A single bucket makes every live pair a candidate under solver 1.
    // Compare forces via the full integrated body states, not just counts.
    let one_bucket = PhysicsConfig {
        neighbor_search_radius: world.world_width().max(world.world_height()),
        ..config(1)
    };
    let mut reference = bodies.to_vec();
    let direct = step_physics_with_flow(
        world,
        &mut reference,
        &mut BondStore::new(),
        &one_bucket,
        Tick(1),
    )
    .unwrap();
    assert_eq!(report, direct);
    assert_eq!(forward, reference);
    forward.sort_unstable_by_key(|b| b.id);
    backward.sort_unstable_by_key(|b| b.id);
    assert_eq!(backward, forward);
}

#[test]
fn wide_offset_motion_preserves_distance_and_remainders() {
    let extent = Fx::from_int(32_767);
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let world = World::new(WorldConfig::new(1, 1, extent).with_boundary(boundary)).unwrap();
        let start = extent.saturating_sub(Fx::from_ratio(1, 2));
        let velocity = Fx::from_raw(Fx::from_int(4).raw() + 1);
        for solver_version in [1, 2] {
            let settings = PhysicsConfig {
                tick_hz: 2,
                drag: Fx::ZERO,
                ..config(solver_version)
            };
            let mut body = disc(1, 0, 0);
            body.pos = Vec2::new(start, start);
            body.vel = Vec2::new(velocity, velocity);
            step_physics(
                &world,
                std::slice::from_mut(&mut body),
                &mut BondStore::new(),
                &settings,
                Tick(1),
            )
            .unwrap();
            let expected = match (boundary, solver_version) {
                (Boundary::Walled, _) => extent,
                (Boundary::Toroidal, 1) => Fx::from_raw(Fx::ONE_RAW - 1),
                _ => Fx::from_ratio(3, 2),
            };
            assert_eq!(body.pos, Vec2::new(expected, expected));
            assert_eq!((body.remainders.pos_x, body.remainders.pos_y), (1, 1));
            assert_eq!(body.vel, Vec2::new(velocity, velocity));
        }
    }
}

#[test]
fn short_final_bucket_wraps_on_each_axis_and_across_the_corner() {
    // A 13-unit axis with search width 4 used to leave a 1-unit bucket
    // between buckets 0 and 2. A pair in those buckets can still overlap.
    for (width, height, a, b) in [
        (13, 1, disc(1, 2, 4), disc(2, 94, 4)),
        (1, 13, disc(1, 4, 2), disc(2, 4, 94)),
        (13, 13, disc(1, 1, 1), disc(2, 95, 95)),
    ] {
        let geometry = WorldConfig::new(width, height, Fx::ONE);
        let torus = World::new(geometry).unwrap();
        assert_eq!(overlaps(&torus, &[a, b]), 1);
        let mut old = [a, b];
        assert_eq!(step(&torus, &mut old, 1).contact_pairs, 0);
        assert_eq!(old, [a, b]);
        let mut fixed = [a, b];
        assert_eq!(step(&torus, &mut fixed, 2).contact_pairs, 1);
        if width == 13 {
            assert!(fixed[0].vel.x > Fx::ZERO && fixed[1].vel.x < Fx::ZERO);
        }
        if height == 13 {
            assert!(fixed[0].vel.y > Fx::ZERO && fixed[1].vel.y < Fx::ZERO);
        }
        let walls = World::new(geometry.with_boundary(Boundary::Walled)).unwrap();
        assert_eq!(step(&walls, &mut [a, b], 2).contact_pairs, 0);
    }
}

#[test]
fn sparse_contacts_match_a_dense_world_without_allocating_a_large_field() {
    // A single field cell and one world spatial bucket, but 2049^2 physics
    // buckets. Both configurations are valid with the original solver.
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let large =
            World::new(WorldConfig::new(1, 1, Fx::from_int(8196)).with_boundary(boundary)).unwrap();
        let small = World::new(WorldConfig::new(16, 16, Fx::ONE).with_boundary(boundary)).unwrap();
        let initial = [disc(1, 28, 28), disc(2, 36, 36)];
        assert_eq!(overlaps(&large, &initial), 1);
        let mut old = initial;
        assert_eq!(step(&large, &mut old, 1).contact_pairs, 0);
        assert_eq!(old, initial);
        let mut dense = initial;
        let reference = step(&small, &mut dense, 1);
        assert_eq!(reference.contact_pairs, 1);
        for world in [&large, &small] {
            let mut fixed = initial;
            assert_eq!(step(world, &mut fixed, 2), reference);
            assert_eq!(fixed, dense);
        }
    }
}

#[test]
fn sparse_torus_matches_direct_search_with_a_short_corner_and_reversed_input() {
    let world = World::new(WorldConfig::new(1, 1, Fx::from_int(8197))).unwrap();
    let high = 8196 * 8 - 1;
    let mut dead = disc(9, 1, 1);
    dead.alive = false;
    let bodies = [
        disc(8, high, high),
        disc(2, 1, high),
        disc(6, 1, 1),
        disc(3, high, 1),
        disc(4, 32, 32),
        disc(5, 48, 32), // Tangent, no overlap.
        dead,
    ];
    assert_eq!(overlaps(&world, &bodies), 6);
    check_v2_both_orders(&world, &bodies);
}

#[test]
fn narrow_and_partial_grids_match_direct_search_without_duplicate_contacts() {
    // Include 1- and 2-bucket axes, both exact and partial last buckets,
    // plus longer axes where a short last bucket can hide seam contacts.
    for width in [3, 4, 5, 8, 13, 16, 17] {
        for height in [3, 4, 5, 8, 13, 16, 17] {
            let axis = |size: u32| {
                let end = i64::from(size) * 8;
                [1, end / 2, end - 9, end - 1]
            };
            let mut bodies = Vec::new();
            for x in axis(width) {
                for y in axis(height) {
                    let mut body = disc(bodies.len() as u64 + 1, x, y);
                    if body.id.raw().is_multiple_of(3) {
                        body.radius = Fx::from_ratio(3, 2);
                    }
                    bodies.push(body);
                }
            }
            for boundary in [Boundary::Toroidal, Boundary::Walled] {
                let world =
                    World::new(WorldConfig::new(width, height, Fx::ONE).with_boundary(boundary))
                        .unwrap();
                check_v2_both_orders(&world, &bodies);
            }
        }
    }
}
