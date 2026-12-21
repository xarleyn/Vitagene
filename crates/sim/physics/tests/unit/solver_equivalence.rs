//! Compare the optimized solver with the previous contact and integration paths.

use super::*;
use crate::math::{fx_sqrt, isqrt_ceil_u128};
use crate::{Bond, PhysicsRemainders};
use proptest::prelude::*;
use vitagene_world::{Boundary, WorldConfig};

// Check v2 against every live pair without reusing the grid or its arithmetic.
// V1 keeps its historical candidate omissions and saturated radius sums.
pub(super) fn reference_contacts(
    grid: &ContactGrid,
    world: &World,
    i: usize,
    bodies: &[PhysicsBody],
    v2: bool,
) -> Vec<Contact> {
    let mut indices = Vec::new();
    if v2 {
        for (j, b) in bodies.iter().enumerate() {
            if b.alive && b.id > bodies[i].id {
                indices.push(j);
            }
        }
    } else {
        grid.candidates(i, bodies, |j| indices.push(j));
    }
    indices.sort_unstable_by_key(|&j| bodies[j].id);
    indices.dedup_by_key(|j| bodies[*j].id);
    let expected: Vec<_> = indices
        .into_iter()
        .filter_map(|j| {
            let delta = world.min_image_delta(bodies[i].pos, bodies[j].pos);
            let dx = i128::from(delta.x.raw());
            let dy = i128::from(delta.y.raw());
            let sq = dx * dx + dy * dy;
            let sum = if v2 {
                i128::from(bodies[i].radius.raw()) + i128::from(bodies[j].radius.raw())
            } else {
                i128::from(bodies[i].radius.saturating_add(bodies[j].radius).raw())
            };
            (sum > 0 && sq < sum * sum).then(|| Contact {
                index: j,
                delta,
                distance_sq: u64::try_from(sq).unwrap(),
                radius_sum_raw: u32::try_from(sum).unwrap(),
            })
        })
        .collect();
    let mut actual = Vec::new();
    grid.contacts(i, bodies, &mut actual);
    assert_eq!(actual, expected, "contact geometry and order for body {i}");
    expected
}

fn old_root(n: u128) -> u128 {
    if n < 2 {
        return n;
    }
    let mut x = 1u128 << (128 - n.leading_zeros()).div_ceil(2);
    loop {
        let y = (x + n / x) >> 1;
        if y >= x {
            return x;
        }
        x = y;
    }
}

fn compare(world: &World, initial: &[PhysicsBody], bonds: &BondStore, config: PhysicsConfig) {
    for solver_version in [1, 2] {
        let config = PhysicsConfig {
            solver_version,
            ..config
        };
        let mut fast = initial.to_vec();
        let mut reference = initial.to_vec();
        let mut fast_bonds = bonds.clone();
        let mut reference_bonds = bonds.clone();
        for tick in 1..=3 {
            let actual =
                step_physics_with_flow(world, &mut fast, &mut fast_bonds, &config, Tick(tick));
            let expected = step_physics_impl(
                world,
                &mut reference,
                &mut reference_bonds,
                &config,
                Tick(tick),
                true,
                Execution::Reference,
            );
            assert_eq!(
                actual.unwrap(),
                expected.unwrap(),
                "version {solver_version}, tick {tick}"
            );
            assert_eq!(fast, reference, "version {solver_version}, tick {tick}");
            assert_eq!(fast_bonds, reference_bonds);
        }
    }
}

fn disc(id: u64, pos: Vec2) -> PhysicsBody {
    PhysicsBody::new(CellId(id), pos, Fx::ONE, Fx::ONE)
}

#[test]
fn rest_requires_zero_flow_and_force_and_valid_carries() {
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let mut world =
            World::new(WorldConfig::new(13, 8, Fx::ONE).with_boundary(boundary)).unwrap();
        let config = PhysicsConfig::default();
        let hz = config.tick_hz;
        for carry in [0, hz - 1, hz, u32::MAX] {
            let mut body = disc(1, Vec2::from_ints(5, 3));
            body.remainders = PhysicsRemainders {
                pos_x: carry,
                pos_y: hz - 1,
                vel_x: hz - 1,
                vel_y: carry,
            };
            compare(&world, &[body], &BondStore::new(), config);
        }
        let at_rest = disc(2, Vec2::from_ints(8, 5));
        let moving = disc(3, Vec2::from_ints(3, 2)).with_velocity(Vec2::splat(Fx::from_raw(15)));
        let outside = disc(4, Vec2::new(Fx::MIN, Fx::MAX));
        compare(
            &world,
            &[moving, outside, at_rest],
            &BondStore::new(),
            config,
        );
        world.fill_flow(Vec2::new(Fx::ONE, -Fx::ONE));
        compare(&world, &[at_rest], &BondStore::new(), config);
    }
}

#[test]
fn ordered_contacts_match_with_bonds_ties_tangency_and_saturation() {
    let config = PhysicsConfig {
        contact_stiffness: Fx::MAX,
        ..PhysicsConfig::default()
    };
    let mut bonds = BondStore::new();
    bonds
        .insert(Bond {
            bond_id: BondId(1),
            cell_a: CellId(1),
            cell_b: CellId(2),
            slot_a: 0,
            slot_b: 0,
            rest_length: Fx::ONE,
            stiffness: Fx::ONE,
            damping: Fx::ONE,
            strain_ticks: 0,
        })
        .unwrap();
    let mut bodies = [
        disc(6, Vec2::from_ints(2, 0)),
        disc(4, Vec2::from_ints(3, 0)),
        disc(1, Vec2::ZERO),
        disc(5, Vec2::from_ints(1, 0)),
        disc(2, Vec2::ZERO),
        disc(3, Vec2::new(Fx::HALF, Fx::ZERO)),
    ];
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let world = World::new(WorldConfig::new(4, 1, Fx::ONE).with_boundary(boundary)).unwrap();
        compare(&world, &bodies, &bonds, config);
        bodies.reverse();
        compare(&world, &bodies, &bonds, config);
    }
    // An exact half-period tie must point in the positive direction even
    // when the original displacement was negative.
    let tied = World::new(WorldConfig::new(2, 2, Fx::ONE)).unwrap();
    compare(
        &tied,
        &[disc(1, Vec2::splat(Fx::ONE)), disc(2, Vec2::ZERO)],
        &BondStore::new(),
        config,
    );
    let large =
        World::new(WorldConfig::new(1, 1, Fx::from_int(30_000)).with_boundary(Boundary::Walled))
            .unwrap();
    let mut a = disc(1, Vec2::ZERO);
    let mut b = disc(2, large.world_size());
    a.radius = Fx::from_int(22_000);
    b.radius = a.radius;
    compare(&large, &[a, b], &BondStore::new(), config);
    b.pos = Vec2::splat(Fx::MIN);
    a.radius = Fx::MAX;
    b.radius = Fx::MAX;
    compare(&large, &[b, a], &BondStore::new(), config);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn roots_match_newton(raw in any::<i32>(), square in any::<u64>()) {
        let expected = old_root(raw.max(0) as u128 * ONE_RAW as u128);
        prop_assert_eq!(fx_sqrt(Fx::from_raw(raw)).raw(), expected as i32);
        let sq = u128::from(square);
        let root = old_root(sq);
        prop_assert_eq!(u128::from(square.isqrt()), root);
        prop_assert_eq!(isqrt_ceil_u128(sq), root + u128::from(root * root < sq));
    }

    #[test]
    fn full_range_discs_match_direct_search(
        periodic in any::<bool>(),
        raw in prop::collection::vec((any::<i32>(), any::<i32>(), 1..=i32::MAX), 2..=10),
    ) {
        let boundary = if periodic { Boundary::Toroidal } else { Boundary::Walled };
        let world = World::new(WorldConfig::new(1, 1, Fx::MAX).with_boundary(boundary)).unwrap();
        let bodies: Vec<_> = raw.into_iter().enumerate().map(|(i, (x, y, radius))| {
            let mut body = disc(i as u64 + 1, Vec2::new(Fx::from_raw(x), Fx::from_raw(y)));
            body.radius = Fx::from_raw(radius);
            body
        }).collect();
        compare(&world, &bodies, &BondStore::new(), PhysicsConfig::default());
    }

    #[test]
    fn mixed_bodies_match_full_solver(
        periodic in any::<bool>(),
        width in 1u32..=17,
        height in 1u32..=17,
        fractional in any::<bool>(),
        flow in any::<bool>(),
        raw in prop::collection::vec(
            (-2_000_000i32..=2_000_000, -2_000_000i32..=2_000_000, any::<i32>(), any::<u8>()),
            1..=20,
        ),
    ) {
        let boundary = if periodic { Boundary::Toroidal } else { Boundary::Walled };
        let unit = if fractional { Fx::from_raw(Fx::ONE_RAW - 1) } else { Fx::ONE };
        let mut world = World::new(WorldConfig::new(width, height, unit).with_boundary(boundary)).unwrap();
        if flow {
            world.set_flow(0, 0, Vec2::new(Fx::HALF, -Fx::HALF));
        }
        let mut bodies = Vec::new();
        for (i, (x, y, v, flags)) in raw.into_iter().enumerate() {
            let mut b = disc(u64::MAX - i as u64, Vec2::new(Fx::from_raw(x), Fx::from_raw(y)));
            if flags & 1 == 0 {
                b.vel = Vec2::new(Fx::from_raw(v), Fx::from_raw(y));
            }
            b.alive = flags & 7 != 0;
            b.radius = Fx::from_ratio(1 + i64::from(flags % 3), 2);
            b.remainders.pos_x = u32::from(flags) % 60;
            b.remainders.vel_y = u32::from(flags) % 60;
            bodies.push(b);
        }
        compare(&world, &bodies, &BondStore::new(), PhysicsConfig::default());
    }
}
