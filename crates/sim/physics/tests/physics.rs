use vitagene_core::{BondId, CellId, Fx, Tick, Vec2};
use vitagene_physics::{
    Bond, BondBreakCause, BondStore, BondStoreError, PHYSICS_CONFIG_VERSION,
    PHYSICS_SOLVER_VERSION, PhysicsBody, PhysicsConfig, PhysicsConfigError, PhysicsError,
    PhysicsRemainders, deterministic_normal, mass_for_components, radius_from_components,
    radius_from_mass, step_physics, step_physics_with_flow,
};
use vitagene_world::{Boundary, World, WorldConfig};

const ONE: i32 = 65536;

fn world(width: u32, height: u32, boundary: Boundary) -> World {
    World::new(WorldConfig::new(width, height, Fx::ONE).with_boundary(boundary)).unwrap()
}

fn torus_world(size: u32) -> World {
    world(size, size, Boundary::Toroidal)
}

fn body(id: u64, x: Fx, y: Fx) -> PhysicsBody {
    PhysicsBody::new(CellId(id), Vec2::new(x, y), Fx::ONE, Fx::from_int(12))
}

fn body_at_raw(id: u64, x_raw: i32, y_raw: i32) -> PhysicsBody {
    PhysicsBody::new(
        CellId(id),
        Vec2::new(Fx::from_raw(x_raw), Fx::from_raw(y_raw)),
        Fx::ONE,
        Fx::from_int(12),
    )
}

fn len_sq_raw(v: Vec2) -> i128 {
    let x = v.x.raw() as i128;
    let y = v.y.raw() as i128;
    x * x + y * y
}

#[allow(clippy::too_many_arguments)]
fn make_bond(
    id: u64,
    a: u64,
    b: u64,
    slot_a: u8,
    slot_b: u8,
    rest: Fx,
    stiffness: Fx,
    damping: Fx,
) -> Bond {
    Bond {
        bond_id: BondId(id),
        cell_a: CellId(a),
        cell_b: CellId(b),
        slot_a,
        slot_b,
        rest_length: rest,
        stiffness,
        damping,
        strain_ticks: 0,
    }
}

#[test]
fn config_defaults_validate_and_reject_bad_tuning() {
    let cfg = PhysicsConfig::default();
    assert_eq!(cfg.validate(), Ok(()));
    assert_eq!(cfg.version, PHYSICS_CONFIG_VERSION);
    assert_eq!(cfg.solver_version, PHYSICS_SOLVER_VERSION);
    assert_eq!(cfg.tick_hz, 60);
    assert_eq!(cfg.max_bonds_per_cell, 6);
    assert_eq!(cfg.base_radius, Fx::ONE);
    assert_eq!(cfg.base_structural_mass, Fx::from_int(12));
    assert_eq!(cfg.min_radius, Fx::from_ratio(1, 2));
    assert_eq!(cfg.max_radius, Fx::from_ratio(3, 2));
    assert_eq!(cfg.contact_stiffness, Fx::from_int(120));
    assert_eq!(cfg.contact_damping, Fx::from_int(12));
    assert_eq!(cfg.bond_stiffness, Fx::from_int(24));
    assert_eq!(cfg.bond_damping, Fx::from_int(4));
    assert_eq!(cfg.drag, Fx::from_int(2));
    assert_eq!(cfg.max_speed, Fx::from_int(8));
    assert_eq!(cfg.max_acceleration, Fx::from_int(32));
    assert_eq!(cfg.neighbor_search_radius, Fx::from_int(4));

    let mut bad = cfg;
    bad.version = 2;
    assert_eq!(
        bad.validate(),
        Err(PhysicsConfigError::UnsupportedVersion(2))
    );
    let mut bad = cfg;
    bad.solver_version = 0;
    assert_eq!(
        bad.validate(),
        Err(PhysicsConfigError::UnsupportedSolverVersion(0))
    );
    let mut bad = cfg;
    bad.tick_hz = 0;
    assert_eq!(bad.validate(), Err(PhysicsConfigError::InvalidTickRate(0)));
    let mut bad = cfg;
    bad.base_radius = Fx::ZERO;
    assert_eq!(bad.validate(), Err(PhysicsConfigError::InvalidBaseRadius));
    let mut bad = cfg;
    bad.min_radius = Fx::from_int(2);
    assert_eq!(bad.validate(), Err(PhysicsConfigError::InvalidRadiusRange));
    let mut bad = cfg;
    bad.structural_mass_divisor = Fx::ZERO;
    assert_eq!(
        bad.validate(),
        Err(PhysicsConfigError::InvalidStructuralMass)
    );
    let mut bad = cfg;
    bad.min_mass = Fx::ZERO;
    assert_eq!(bad.validate(), Err(PhysicsConfigError::InvalidMinMass));
    let mut bad = cfg;
    bad.contact_damping = Fx::NEG_ONE;
    assert_eq!(bad.validate(), Err(PhysicsConfigError::NegativeTuning));
    let mut bad = cfg;
    bad.bond_stiffness = Fx::NEG_ONE;
    assert_eq!(bad.validate(), Err(PhysicsConfigError::NegativeTuning));
    let mut bad = cfg;
    bad.drag = Fx::NEG_ONE;
    assert_eq!(bad.validate(), Err(PhysicsConfigError::NegativeTuning));
    let mut bad = cfg;
    bad.max_speed = Fx::ZERO;
    assert_eq!(bad.validate(), Err(PhysicsConfigError::InvalidMaxSpeed));
    let mut bad = cfg;
    bad.max_acceleration = Fx::ZERO;
    assert_eq!(
        bad.validate(),
        Err(PhysicsConfigError::InvalidMaxAcceleration)
    );
    let mut bad = cfg;
    bad.max_bonds_per_cell = 0;
    assert_eq!(bad.validate(), Err(PhysicsConfigError::InvalidMaxBonds(0)));
    let mut bad = cfg;
    bad.max_bonds_per_cell = 7;
    assert_eq!(bad.validate(), Err(PhysicsConfigError::InvalidMaxBonds(7)));
    let mut bad = cfg;
    bad.neighbor_search_radius = Fx::from_int(2);
    assert_eq!(
        bad.validate(),
        Err(PhysicsConfigError::InvalidNeighborSearchRadius)
    );
    let mut bad = cfg;
    bad.bond_overstrain_ratio = Fx::HALF;
    assert_eq!(
        bad.validate(),
        Err(PhysicsConfigError::InvalidStrainThresholds)
    );
    let mut bad = cfg;
    bad.bond_rupture_ratio = Fx::ONE;
    assert_eq!(
        bad.validate(),
        Err(PhysicsConfigError::InvalidStrainThresholds)
    );
    let mut bad = cfg;
    bad.bond_overstrain_ticks = 0;
    assert_eq!(
        bad.validate(),
        Err(PhysicsConfigError::InvalidOverstrainTicks)
    );

    // Zero force/damping coefficients are valid tuning choices.
    let mut zero = cfg;
    zero.contact_stiffness = Fx::ZERO;
    zero.contact_damping = Fx::ZERO;
    zero.bond_stiffness = Fx::ZERO;
    zero.bond_damping = Fx::ZERO;
    zero.drag = Fx::ZERO;
    assert_eq!(zero.validate(), Ok(()));
}

#[test]
fn component_mass_and_radius_helpers() {
    let cfg = PhysicsConfig::default();
    // B=8, M=4 => structural 12 -> radius 1.
    assert_eq!(
        radius_from_components(Fx::from_int(8), Fx::from_int(4), &cfg),
        Fx::ONE
    );
    // Radius clamps at min 0.5 and max 1.5.
    assert_eq!(
        radius_from_components(Fx::ZERO, Fx::ZERO, &cfg),
        cfg.min_radius
    );
    assert_eq!(
        radius_from_components(Fx::from_int(1000), Fx::from_int(1000), &cfg),
        cfg.max_radius
    );
    // Radius ignores F/N/X; mass sums all five components.
    let radius = radius_from_components(Fx::from_int(8), Fx::from_int(4), &cfg);
    let mass = mass_for_components(
        Fx::from_int(8),
        Fx::from_int(4),
        Fx::from_int(16),
        Fx::from_int(16),
        Fx::from_int(8),
        &cfg,
    );
    assert_eq!(radius, Fx::ONE);
    assert_eq!(mass, Fx::from_ratio(52, 12));
    // Minimum mass floor applies to empty cells.
    assert_eq!(
        mass_for_components(Fx::ZERO, Fx::ZERO, Fx::ZERO, Fx::ZERO, Fx::ZERO, &cfg),
        cfg.min_mass
    );
    // Negative components are treated as zero.
    assert_eq!(
        mass_for_components(
            Fx::NEG_ONE,
            Fx::NEG_ONE,
            Fx::NEG_ONE,
            Fx::NEG_ONE,
            Fx::NEG_ONE,
            &cfg
        ),
        cfg.min_mass
    );
    assert_eq!(radius_from_mass(Fx::from_int(12), &cfg), Fx::ONE);
    let derived = PhysicsBody::from_components(
        CellId(9),
        Vec2::from_ints(1, 2),
        Fx::from_int(8),
        Fx::from_int(4),
        Fx::from_int(8),
        Fx::from_int(4),
        Fx::from_int(4),
        &cfg,
    );
    assert_eq!(derived.radius, Fx::ONE);
    assert_eq!(
        derived.mass,
        mass_for_components(
            Fx::from_int(8),
            Fx::from_int(4),
            Fx::from_int(8),
            Fx::from_int(4),
            Fx::from_int(4),
            &cfg
        )
    );
    assert!(derived.alive);
    assert_eq!(derived.remainders, PhysicsRemainders::ZERO);
}

#[test]
fn bond_store_slots_canonical_order_and_validation() {
    let mut store = BondStore::new();
    assert!(store.is_empty());
    assert_eq!(store.next_bond_id_raw(), 1);
    let id1 = store.allocate_bond_id();
    assert_eq!(id1, BondId(1));
    let bond = make_bond(
        1,
        1,
        2,
        0,
        0,
        Fx::from_int(2),
        Fx::from_int(24),
        Fx::from_int(4),
    );
    store.insert(bond).unwrap();
    assert_eq!(store.len(), 1);
    assert_eq!(store.bond_between(CellId(2), CellId(1)), Some(BondId(1)));
    assert!(store.has_bond(CellId(1), CellId(2)));
    assert_eq!(store.cell_bond_count(CellId(1)), 1);
    assert_eq!(store.find_free_slot(CellId(1), 6), Some(1));
    assert_eq!(store.slots(CellId(1))[0], Some(BondId(1)));
    assert_eq!(store.slots(CellId(3)), [None; 6]);
    assert_eq!(store.neighbors_sorted(CellId(1)), vec![CellId(2)]);

    // Non-canonical order and self bonds are rejected.
    let err = store
        .insert(make_bond(2, 3, 2, 0, 0, Fx::ONE, Fx::ONE, Fx::ONE))
        .unwrap_err();
    assert!(matches!(err, BondStoreError::NonCanonicalPair { .. }));
    assert_eq!(
        store
            .insert(make_bond(2, 2, 2, 0, 0, Fx::ONE, Fx::ONE, Fx::ONE))
            .unwrap_err(),
        BondStoreError::SelfBond
    );
    // Duplicate pair, duplicate ID, occupied slot.
    assert!(matches!(
        store
            .insert(make_bond(2, 1, 2, 1, 1, Fx::ONE, Fx::ONE, Fx::ONE))
            .unwrap_err(),
        BondStoreError::DuplicatePair { .. }
    ));
    assert!(matches!(
        store
            .insert(make_bond(1, 1, 3, 1, 0, Fx::ONE, Fx::ONE, Fx::ONE))
            .unwrap_err(),
        BondStoreError::DuplicateBondId(BondId(1))
    ));
    assert!(matches!(
        store
            .insert(make_bond(3, 1, 3, 0, 0, Fx::ONE, Fx::ONE, Fx::ONE))
            .unwrap_err(),
        BondStoreError::SlotOccupied {
            cell: CellId(1),
            slot: 0
        }
    ));
    assert!(matches!(
        store
            .insert(make_bond(4, 1, 3, 6, 0, Fx::ONE, Fx::ONE, Fx::ONE))
            .unwrap_err(),
        BondStoreError::SlotOutOfRange { slot: 6, .. }
    ));
    assert_eq!(
        store
            .insert(make_bond(5, 1, 3, 1, 0, Fx::ZERO, Fx::ONE, Fx::ONE))
            .unwrap_err(),
        BondStoreError::InvalidRestLength
    );
    assert_eq!(
        store
            .insert(make_bond(5, 1, 3, 1, 0, Fx::ONE, Fx::NEG_ONE, Fx::ONE))
            .unwrap_err(),
        BondStoreError::InvalidBondMechanics
    );

    // Allocate all six slots on cell 1 and verify the seventh is refused.
    for slot in 1..6u8 {
        let other = 10 + slot as u64;
        store
            .insert(make_bond(
                10 + slot as u64,
                1,
                other,
                slot,
                0,
                Fx::ONE,
                Fx::ONE,
                Fx::ONE,
            ))
            .unwrap();
    }
    assert_eq!(store.cell_bond_count(CellId(1)), 6);
    assert_eq!(store.find_free_slot(CellId(1), 6), None);
    assert_eq!(store.neighbors_sorted(CellId(1)).len(), 6);
    assert_eq!(store.validate(6), Ok(()));

    // Removing frees the exact slot and pair entry.
    let removed = store.remove(BondId(1)).unwrap();
    assert_eq!(removed.bond_id, BondId(1));
    assert_eq!(store.cell_bond_count(CellId(1)), 5);
    assert_eq!(store.find_free_slot(CellId(1), 6), Some(0));
    assert!(!store.has_bond(CellId(1), CellId(2)));
    assert_eq!(store.remove(BondId(1)), None);
    assert_eq!(
        store.remove_between(CellId(1), CellId(11)).unwrap().bond_id,
        BondId(11)
    );
    assert_eq!(store.validate(6), Ok(()));
    store.clear();
    assert!(store.is_empty());
    // Manually inserted high ID advances allocator.
    store
        .insert(make_bond(50, 2, 3, 0, 0, Fx::ONE, Fx::ONE, Fx::ONE))
        .unwrap();
    assert_eq!(store.allocate_bond_id(), BondId(51));
    assert_eq!(store.validate(6), Ok(()));
}

#[test]
fn empty_single_and_invalid_scenarios_do_not_panic() {
    let world = torus_world(20);
    let cfg = PhysicsConfig::default();
    let mut bodies: Vec<PhysicsBody> = Vec::new();
    let mut bonds = BondStore::new();
    let report = step_physics(&world, &mut bodies, &mut bonds, &cfg, Tick(1)).unwrap();
    assert_eq!(report.body_count, 0);
    assert_eq!(report.alive_count, 0);
    assert_eq!(report.contact_pairs, 0);
    assert!(report.ruptured_bonds.is_empty());
    assert_eq!(report.total_heat, Fx::ZERO);

    let mut single = vec![body(1, Fx::from_int(5), Fx::from_int(5))];
    let report = step_physics(&world, &mut single, &mut bonds, &cfg, Tick(2)).unwrap();
    assert_eq!(report.body_count, 1);
    assert_eq!(report.alive_count, 1);
    assert_eq!(single[0].vel, Vec2::ZERO);
    assert_eq!(single[0].pos, Vec2::from_ints(5, 5));

    // Dead body is not integrated even with velocity.
    let dead = PhysicsBody {
        alive: false,
        vel: Vec2::from_ints(3, 4),
        ..body(1, Fx::from_int(5), Fx::from_int(5))
    };
    let mut dead_bodies = vec![dead];
    let report = step_physics(&world, &mut dead_bodies, &mut bonds, &cfg, Tick(3)).unwrap();
    assert_eq!(report.alive_count, 0);
    assert_eq!(dead_bodies[0].vel, Vec2::from_ints(3, 4));
    assert_eq!(dead_bodies[0].pos, Vec2::from_ints(5, 5));

    // Duplicate body IDs and invalid alive body values are errors.
    let mut duplicate = vec![body(1, Fx::ZERO, Fx::ZERO), body(1, Fx::ONE, Fx::ONE)];
    assert_eq!(
        step_physics(&world, &mut duplicate, &mut bonds, &cfg, Tick(4)),
        Err(PhysicsError::DuplicateBodyId(CellId(1)))
    );
    let mut bad_radius = vec![PhysicsBody::new(CellId(1), Vec2::ZERO, Fx::ZERO, Fx::ONE)];
    assert!(matches!(
        step_physics(&world, &mut bad_radius, &mut bonds, &cfg, Tick(4)),
        Err(PhysicsError::InvalidBody {
            field: "radius",
            ..
        })
    ));
    let mut bad_mass = vec![PhysicsBody::new(CellId(1), Vec2::ZERO, Fx::ONE, Fx::ZERO)];
    assert!(matches!(
        step_physics(&world, &mut bad_mass, &mut bonds, &cfg, Tick(4)),
        Err(PhysicsError::InvalidBody { field: "mass", .. })
    ));
    let mut bad_cfg = cfg;
    bad_cfg.version = 9;
    let mut bodies = vec![body(1, Fx::ONE, Fx::ONE)];
    assert!(matches!(
        step_physics(&world, &mut bodies, &mut bonds, &bad_cfg, Tick(4)),
        Err(PhysicsError::Config(
            PhysicsConfigError::UnsupportedVersion(9)
        ))
    ));

    // Dangling bond endpoints rupture on death without panicking.
    let mut store = BondStore::new();
    store
        .insert(make_bond(1, 1, 99, 0, 0, Fx::ONE, Fx::ONE, Fx::ONE))
        .unwrap();
    let mut none: Vec<PhysicsBody> = Vec::new();
    let report = step_physics(&world, &mut none, &mut store, &cfg, Tick(5)).unwrap();
    assert_eq!(report.ruptured_bonds.len(), 1);
    assert_eq!(report.ruptured_bonds[0].cause, BondBreakCause::Death);
    assert_eq!(report.ruptured_bonds[0].bond_id, BondId(1));
    assert!(store.is_empty());
}

#[test]
fn contact_push_apart_and_deterministic_coincident_normal() {
    let world = torus_world(40);
    let cfg = PhysicsConfig::default();
    let mut bonds = BondStore::new();
    let mut bodies = vec![
        body(1, Fx::from_int(10), Fx::from_int(10)),
        body(2, Fx::from_int(11), Fx::from_int(10)),
    ];
    let report = step_physics(&world, &mut bodies, &mut bonds, &cfg, Tick(1)).unwrap();
    assert_eq!(report.contact_pairs, 1);
    assert!(bodies[0].vel.x < Fx::ZERO);
    assert!(bodies[1].vel.x > Fx::ZERO);
    assert_eq!(bodies[0].vel.y, Fx::ZERO);
    assert_eq!(bodies[1].vel.y, Fx::ZERO);
    // Symmetric forces; stored integer velocities differ by at most one raw
    // unit because negative/positive acceleration remainders are carried
    // separately, while exact values are symmetric.
    let velocity_sum = bodies[0].vel.x.raw() + bodies[1].vel.x.raw();
    assert!((-2..=2).contains(&velocity_sum));
    let velocity_diff = (bodies[0].vel.x.raw() as i64 + bodies[1].vel.x.raw() as i64).abs();
    assert!(velocity_diff <= 2);
    assert!(bodies[0].pos.x < Fx::from_int(10));
    assert!(bodies[1].pos.x > Fx::from_int(11));

    // Coincident centers use a deterministic ID-derived normal.
    let normal = deterministic_normal(CellId(1), CellId(2));
    assert_eq!(normal, deterministic_normal(CellId(1), CellId(2)));
    assert_eq!(deterministic_normal(CellId(2), CellId(1)), -normal);
    let unit = normal
        .x
        .saturating_mul(normal.x)
        .saturating_add(normal.y.saturating_mul(normal.y));
    assert_eq!(unit, Fx::ONE);
    // The normal is one of the four cardinal axes.
    assert!(
        (normal.x.abs() == Fx::ONE && normal.y == Fx::ZERO)
            || (normal.y.abs() == Fx::ONE && normal.x == Fx::ZERO)
    );

    let spawn = || {
        vec![
            body(1, Fx::from_int(7), Fx::from_int(7)),
            body(2, Fx::from_int(7), Fx::from_int(7)),
        ]
    };
    let mut first_bodies = spawn();
    let mut first_bonds = BondStore::new();
    let first = step_physics(&world, &mut first_bodies, &mut first_bonds, &cfg, Tick(2)).unwrap();
    let mut replay_bodies = spawn();
    let mut replay_bonds = BondStore::new();
    let replay =
        step_physics(&world, &mut replay_bodies, &mut replay_bonds, &cfg, Tick(2)).unwrap();
    assert_eq!(first, replay);
    assert_eq!(first_bodies, replay_bodies);
    assert_eq!(first_bonds, replay_bonds);
    assert_eq!(first.contact_pairs, 1);
    assert_ne!(first_bodies[0].vel, first_bodies[1].vel);
    // Separation along the deterministic normal.
    let separation = first_bodies[0].pos.saturating_sub(first_bodies[1].pos);
    let along = separation
        .x
        .saturating_mul(normal.x)
        .saturating_add(separation.y.saturating_mul(normal.y));
    assert!(along.abs() > Fx::from_raw(1));
    // Running one more tick is stable and deterministic.
    let report = step_physics(&world, &mut first_bodies, &mut first_bonds, &cfg, Tick(3)).unwrap();
    assert_eq!(report.body_count, 2);
    assert_eq!(report.contact_pairs, 1);
}

#[test]
fn torus_wraps_positions_and_contacts_across_seam() {
    let world = torus_world(20);
    let cfg = PhysicsConfig::default();
    let mut bonds = BondStore::new();
    let near_left = Fx::from_ratio(1, 5); // 0.2
    let near_right = Fx::from_int(20).saturating_sub(near_left); // 19.8
    let mut bodies = vec![
        body(1, near_left, Fx::from_int(10)),
        body(2, near_right, Fx::from_int(10)),
    ];
    let report = step_physics(&world, &mut bodies, &mut bonds, &cfg, Tick(1)).unwrap();
    assert_eq!(report.contact_pairs, 1);
    // Across the seam B is to the left of A (delta = -0.4 X), so repulsion
    // pushes A toward +X and B toward -X without crossing the seam.
    assert!(bodies[0].vel.x > Fx::ZERO);
    assert!(bodies[1].vel.x < Fx::ZERO);
    assert!(bodies[0].pos.x > near_left);
    assert!(bodies[1].pos.x < near_right);
    for b in &bodies {
        assert!(b.pos.x.raw() >= 0);
        assert!(b.pos.x.raw() < 20 * ONE);
        assert!(b.pos.y.raw() >= 0);
        assert!(b.pos.y.raw() < 20 * ONE);
    }

    // A fast body at the right border crosses the torus seam and wraps to 0.
    let mut fast = vec![
        PhysicsBody::new(
            CellId(7),
            Vec2::new(Fx::from_ratio(399, 20), Fx::from_int(5)),
            Fx::from_ratio(1, 2),
            Fx::from_int(12),
        )
        .with_velocity(Vec2::from_ints(8, 0)),
    ];
    let mut fast_bonds = BondStore::new();
    let zeros = PhysicsConfig {
        drag: Fx::ZERO,
        ..PhysicsConfig::default()
    };
    let report = step_physics(&world, &mut fast, &mut fast_bonds, &zeros, Tick(2)).unwrap();
    assert_eq!(report.alive_count, 1);
    assert!(fast[0].pos.x >= Fx::ZERO && fast[0].pos.x < Fx::from_int(20));
    assert!(fast[0].pos.x < Fx::ONE);
    assert!(fast[0].vel.x <= Fx::from_int(8));
}

#[test]
fn bond_rupture_thresholds_and_strain_reset() {
    let world = world(80, 40, Boundary::Walled);
    let cfg = PhysicsConfig::default();
    let mut bonds = BondStore::new();
    // rest length 2, radii 1+1.
    let far = Fx::from_ratio(31, 10); // 3.1 > 1.5*2, < 2*2
    let mut bodies = vec![
        body(1, Fx::from_int(10), Fx::from_int(10)),
        body(2, Fx::from_int(10).saturating_add(far), Fx::from_int(10)),
    ];
    bonds
        .insert(make_bond(
            1,
            1,
            2,
            0,
            0,
            Fx::from_int(2),
            Fx::ZERO,
            Fx::ZERO,
        ))
        .unwrap();

    let r1 = step_physics(&world, &mut bodies, &mut bonds, &cfg, Tick(1)).unwrap();
    assert!(r1.ruptured_bonds.is_empty());
    assert_eq!(bonds.get(BondId(1)).unwrap().strain_ticks, 1);
    assert_eq!(r1.active_bonds, 1);

    // Returning inside the overstrain ratio resets the counter.
    let rest_pos = Fx::from_int(10).saturating_add(Fx::from_ratio(5, 2));
    bodies[1].pos.x = rest_pos;
    let reset = step_physics(&world, &mut bodies, &mut bonds, &cfg, Tick(2)).unwrap();
    assert!(reset.ruptured_bonds.is_empty());
    assert_eq!(bonds.get(BondId(1)).unwrap().strain_ticks, 0);

    // Two overstrained ticks are tolerated; the third ruptures.
    bodies[1].pos.x = Fx::from_int(10).saturating_add(far);
    for tick in 3..=4 {
        let r = step_physics(&world, &mut bodies, &mut bonds, &cfg, Tick(tick)).unwrap();
        assert!(r.ruptured_bonds.is_empty());
    }
    assert_eq!(bonds.get(BondId(1)).unwrap().strain_ticks, 2);
    let r5 = step_physics(&world, &mut bodies, &mut bonds, &cfg, Tick(5)).unwrap();
    assert_eq!(r5.active_bonds, 0);
    assert_eq!(r5.ruptured_bonds.len(), 1);
    let event = r5.ruptured_bonds[0];
    assert_eq!(event.bond_id, BondId(1));
    assert_eq!(event.cell_a, CellId(1));
    assert_eq!(event.cell_b, CellId(2));
    assert_eq!(event.cause, BondBreakCause::Overstrain);
    assert_eq!(event.strain_ticks, 3);
    assert_eq!(event.tick, Tick(5));
    assert!(bonds.is_empty());
    assert_eq!(bonds.find_free_slot(CellId(1), 6), Some(0));

    // Immediate rupture: d > 2 * rest on the first tick.
    let mut bodies = vec![
        body(1, Fx::from_int(10), Fx::from_int(10)),
        body(
            2,
            Fx::from_int(10).saturating_add(Fx::from_ratio(41, 10)),
            Fx::from_int(10),
        ),
    ];
    let mut bonds = BondStore::new();
    bonds
        .insert(make_bond(
            7,
            1,
            2,
            2,
            3,
            Fx::from_int(2),
            Fx::ZERO,
            Fx::ZERO,
        ))
        .unwrap();
    let report = step_physics(&world, &mut bodies, &mut bonds, &cfg, Tick(9)).unwrap();
    assert_eq!(report.ruptured_bonds.len(), 1);
    assert_eq!(report.ruptured_bonds[0].cause, BondBreakCause::Rupture);
    assert_eq!(report.ruptured_bonds[0].bond_id, BondId(7));
    assert!(bonds.is_empty());
    assert_eq!(bonds.find_free_slot(CellId(1), 6), Some(0));
    assert_eq!(bonds.find_free_slot(CellId(2), 6), Some(0));

    // Exact 1.5*rest is not overstrained (strict inequality).
    let mut bodies = vec![
        body(1, Fx::from_int(10), Fx::from_int(10)),
        body(2, Fx::from_int(13), Fx::from_int(10)),
    ];
    let mut bonds = BondStore::new();
    bonds
        .insert(make_bond(
            8,
            1,
            2,
            0,
            0,
            Fx::from_int(2),
            Fx::ZERO,
            Fx::ZERO,
        ))
        .unwrap();
    for tick in 1..=10 {
        let report = step_physics(&world, &mut bodies, &mut bonds, &cfg, Tick(tick)).unwrap();
        assert!(report.ruptured_bonds.is_empty());
        assert_eq!(bonds.get(BondId(8)).unwrap().strain_ticks, 0);
    }
}

#[test]
fn bonded_pairs_skip_contact_and_bond_forces_restore() {
    let world = torus_world(60);
    let cfg = PhysicsConfig::default();

    // Overlapping bonded pair at distance 1.5 with rest length 2.
    let initial = vec![
        body(1, Fx::from_int(10), Fx::from_int(10)),
        body(2, Fx::from_ratio(23, 2), Fx::from_int(10)),
    ];
    let mut with_contacts = initial.clone();
    let mut bonds_a = BondStore::new();
    bonds_a
        .insert(make_bond(
            1,
            1,
            2,
            0,
            0,
            Fx::from_int(2),
            Fx::from_int(24),
            Fx::from_int(4),
        ))
        .unwrap();
    let report_a = step_physics(&world, &mut with_contacts, &mut bonds_a, &cfg, Tick(1)).unwrap();
    assert_eq!(report_a.contact_pairs, 0);
    assert_eq!(report_a.active_bonds, 1);
    assert!(with_contacts[0].vel.x < Fx::ZERO);
    assert!(with_contacts[1].vel.x > Fx::ZERO);

    // Same run with contact stiffness zero must be identical: bonded pairs do
    // not also receive contact forces.
    let cfg_no_contact = PhysicsConfig {
        contact_stiffness: Fx::ZERO,
        contact_damping: Fx::ZERO,
        ..cfg
    };
    let mut without_contacts = initial;
    let mut bonds_b = bonds_a.clone();
    let report_b = step_physics(
        &world,
        &mut without_contacts,
        &mut bonds_b,
        &cfg_no_contact,
        Tick(1),
    )
    .unwrap();
    assert_eq!(report_a, report_b);
    assert_eq!(with_contacts, without_contacts);

    // Non-bonded overlapping pair gets a larger contact force.
    let cfg_contact = PhysicsConfig {
        drag: Fx::ZERO,
        ..PhysicsConfig::default()
    };
    let mut free_pair = vec![
        body(1, Fx::from_int(10), Fx::from_int(10)),
        body(2, Fx::from_ratio(23, 2), Fx::from_int(10)),
    ];
    let mut no_bonds = BondStore::new();
    let report =
        step_physics(&world, &mut free_pair, &mut no_bonds, &cfg_contact, Tick(1)).unwrap();
    assert_eq!(report.contact_pairs, 1);
    assert!(free_pair[0].vel.x.abs() > with_contacts[0].vel.x.abs());

    // Stretched bond at distance 3 pulls endpoints together and settles near
    // rest length over time.
    let settle_cfg = PhysicsConfig {
        drag: Fx::from_int(3),
        ..PhysicsConfig::default()
    };
    let mut settling = vec![
        body(1, Fx::from_int(10), Fx::from_int(10)),
        body(2, Fx::from_int(13), Fx::from_int(10)),
    ];
    let mut settle_bonds = BondStore::new();
    settle_bonds
        .insert(make_bond(
            1,
            1,
            2,
            0,
            0,
            Fx::from_int(2),
            Fx::from_int(24),
            Fx::from_int(4),
        ))
        .unwrap();
    let first = step_physics(
        &world,
        &mut settling,
        &mut settle_bonds,
        &settle_cfg,
        Tick(1),
    )
    .unwrap();
    assert!(first.bond_heat >= Fx::ZERO);
    assert!(settling[0].vel.x > Fx::ZERO);
    assert!(settling[1].vel.x < Fx::ZERO);
    for tick in 2..=600 {
        let report = step_physics(
            &world,
            &mut settling,
            &mut settle_bonds,
            &settle_cfg,
            Tick(tick),
        )
        .unwrap();
        assert!(report.ruptured_bonds.is_empty());
    }
    let distance = settling[1].pos.x.saturating_sub(settling[0].pos.x);
    assert!(distance > Fx::from_ratio(19, 10));
    assert!(distance < Fx::from_ratio(21, 10));
}

#[test]
fn speed_and_acceleration_clamps_hold() {
    let world = torus_world(40);
    let cfg = PhysicsConfig {
        max_speed: Fx::ONE,
        max_acceleration: Fx::from_int(2),
        drag: Fx::ZERO,
        ..PhysicsConfig::default()
    };
    let mut bonds = BondStore::new();
    let mut bodies = vec![
        body(1, Fx::from_int(10), Fx::from_int(10)),
        body(2, Fx::from_ratio(21, 2), Fx::from_int(10)),
    ];
    let report = step_physics(&world, &mut bodies, &mut bonds, &cfg, Tick(1)).unwrap();
    assert_eq!(report.contact_pairs, 1);
    // Unclamped acceleration would be 180 / 12 = 15; clamp to 2 =>
    // |dv| <= 2/60 + 1 raw unit of remainder representation.
    let limit = (Fx::from_int(2).raw() as i128 / 60) + 2;
    assert!((bodies[0].vel.x.raw() as i128).abs() <= limit);
    assert!(bodies[0].vel.x < Fx::ZERO);
    assert!(bodies[1].vel.x > Fx::ZERO);
    for b in &bodies {
        assert!(len_sq_raw(b.vel) <= (Fx::ONE.raw() as i128).pow(2));
    }

    // Existing huge velocity is clamped to max_speed immediately.
    let mut fast = [PhysicsBody::new(
        CellId(5),
        Vec2::from_ints(10, 10),
        Fx::ONE,
        Fx::from_int(12),
    )
    .with_velocity(Vec2::from_ints(100, -100))];
    let mut bonds = BondStore::new();
    let report = step_physics(&world, &mut fast, &mut bonds, &cfg, Tick(2)).unwrap();
    assert_eq!(report.contact_pairs, 0);
    let max_sq = (Fx::ONE.raw() as i128).pow(2);
    assert!(len_sq_raw(fast[0].vel) <= max_sq);
    assert!(len_sq_raw(fast[0].vel) > 0);
}

#[test]
fn remainders_prevent_velocity_and_position_drift() {
    let world = torus_world(100);
    let cfg = PhysicsConfig {
        drag: Fx::ZERO,
        ..PhysicsConfig::default()
    };
    let mut bonds = BondStore::new();
    let start_x = 10 * ONE;
    // Tiny positive velocity: 1 raw unit/tick should move exactly 1 raw unit
    // after 60 ticks, not vanish via a pre-rounded 1/60 factor.
    let mut bodies = vec![body_at_raw(1, start_x, 20 * ONE)];
    bodies[0].vel.x = Fx::from_raw(1);
    for tick in 1..=60 {
        step_physics(&world, &mut bodies, &mut bonds, &cfg, Tick(tick)).unwrap();
    }
    assert_eq!(bodies[0].pos.x.raw(), start_x + 1);
    assert_eq!(bodies[0].remainders.pos_x, 0);
    for tick in 61..=120 {
        step_physics(&world, &mut bodies, &mut bonds, &cfg, Tick(tick)).unwrap();
    }
    assert_eq!(bodies[0].pos.x.raw(), start_x + 2);

    // Negative velocity works with Euclidean remainder carry too.
    let mut neg = vec![body_at_raw(2, start_x, 20 * ONE)];
    neg[0].vel.x = Fx::from_raw(-1);
    for tick in 1..=60 {
        step_physics(&world, &mut neg, &mut bonds, &cfg, Tick(tick)).unwrap();
    }
    assert_eq!(neg[0].pos.x.raw(), start_x - 1);
    assert_eq!(neg[0].remainders.pos_x, 0);

    // Remainders are serializable plain fields that survive clone/copy.
    let mut carried = body_at_raw(3, start_x, 20 * ONE);
    carried.remainders = PhysicsRemainders {
        pos_x: 5,
        pos_y: 0,
        vel_x: 7,
        vel_y: 13,
    };
    let saved = carried;
    assert_eq!(saved.remainders, carried.remainders);
    assert_eq!(saved.remainders.pos_x, 5);
    assert_eq!(saved.remainders.vel_y, 13);
}

#[test]
fn drag_contact_and_bond_heat_are_reported() {
    let world = torus_world(60);
    let cfg = PhysicsConfig::default();
    let mut bonds = BondStore::new();
    let mut moving = vec![
        PhysicsBody::new(
            CellId(1),
            Vec2::from_ints(10, 10),
            Fx::ONE,
            Fx::from_int(12),
        )
        .with_velocity(Vec2::from_ints(4, 0)),
    ];
    let report = step_physics(&world, &mut moving, &mut bonds, &cfg, Tick(1)).unwrap();
    assert!(moving[0].vel.x < Fx::from_int(4));
    assert!(moving[0].vel.x > Fx::ZERO);
    assert!(report.drag_heat > Fx::ZERO);
    assert_eq!(report.contact_heat, Fx::ZERO);
    assert_eq!(report.bond_heat, Fx::ZERO);
    assert_eq!(report.total_heat, report.drag_heat);
    assert!(!report.flow_applied);

    // Resting body dissipates nothing.
    let mut resting = vec![body(1, Fx::from_int(10), Fx::from_int(10))];
    let rest_report = step_physics(&world, &mut resting, &mut bonds, &cfg, Tick(1)).unwrap();
    assert_eq!(rest_report.total_heat, Fx::ZERO);

    // Contact damping heat with approaching overlapping bodies.
    let mut approaching = vec![
        PhysicsBody::new(
            CellId(1),
            Vec2::from_ints(10, 10),
            Fx::ONE,
            Fx::from_int(12),
        )
        .with_velocity(Vec2::from_ints(1, 0)),
        PhysicsBody::new(
            CellId(2),
            Vec2::from_ints(11, 10),
            Fx::ONE,
            Fx::from_int(12),
        )
        .with_velocity(Vec2::from_ints(-1, 0)),
    ];
    let contact_report = step_physics(&world, &mut approaching, &mut bonds, &cfg, Tick(2)).unwrap();
    assert_eq!(contact_report.contact_pairs, 1);
    assert!(contact_report.contact_heat > Fx::ZERO);
    assert_eq!(contact_report.bond_heat, Fx::ZERO);

    // Bond damping heat with stretching relative velocity.
    let mut bonded = vec![
        PhysicsBody::new(
            CellId(1),
            Vec2::from_ints(10, 10),
            Fx::ONE,
            Fx::from_int(12),
        )
        .with_velocity(Vec2::from_ints(-1, 0)),
        PhysicsBody::new(
            CellId(2),
            Vec2::from_ints(12, 10),
            Fx::ONE,
            Fx::from_int(12),
        )
        .with_velocity(Vec2::from_ints(1, 0)),
    ];
    let mut bond_store = BondStore::new();
    bond_store
        .insert(make_bond(
            1,
            1,
            2,
            0,
            0,
            Fx::from_int(2),
            Fx::from_int(24),
            Fx::from_int(4),
        ))
        .unwrap();
    let bond_report = step_physics(&world, &mut bonded, &mut bond_store, &cfg, Tick(3)).unwrap();
    assert_eq!(bond_report.contact_pairs, 0);
    assert!(bond_report.bond_heat > Fx::ZERO);
    assert_eq!(bond_report.contact_heat, Fx::ZERO);
}

#[test]
fn flow_coupling_uses_relative_velocity() {
    let mut world = torus_world(20);
    world.fill_flow(Vec2::from_ints(4, 0));
    let cfg = PhysicsConfig::default();
    let mut bonds = BondStore::new();
    let mut no_flow = vec![body(1, Fx::from_int(10), Fx::from_int(10))];
    let r_no = step_physics(&world, &mut no_flow, &mut bonds, &cfg, Tick(1)).unwrap();
    assert!(!r_no.flow_applied);
    assert_eq!(no_flow[0].vel, Vec2::ZERO);
    assert_eq!(r_no.drag_heat, Fx::ZERO);

    let mut with_flow = vec![body(1, Fx::from_int(10), Fx::from_int(10))];
    let r_flow = step_physics_with_flow(&world, &mut with_flow, &mut bonds, &cfg, Tick(1)).unwrap();
    assert!(r_flow.flow_applied);
    assert!(with_flow[0].vel.x > Fx::ZERO);
    assert!(with_flow[0].vel.x < Fx::from_int(4));
    assert!(r_flow.drag_heat > Fx::ZERO);

    // Body already moving with the flow experiences zero relative drag.
    let mut co_moving =
        vec![body(1, Fx::from_int(10), Fx::from_int(10)).with_velocity(Vec2::from_ints(4, 0))];
    let r_co = step_physics_with_flow(&world, &mut co_moving, &mut bonds, &cfg, Tick(2)).unwrap();
    assert_eq!(co_moving[0].vel, Vec2::from_ints(4, 0));
    assert_eq!(r_co.drag_heat, Fx::ZERO);
    assert_eq!(r_co.total_heat, Fx::ZERO);
}

#[test]
fn death_ruptures_bonds_and_frees_slots() {
    let world = torus_world(40);
    let cfg = PhysicsConfig::default();
    let mut bonds = BondStore::new();
    bonds
        .insert(make_bond(
            4,
            1,
            2,
            1,
            2,
            Fx::from_int(2),
            Fx::from_int(24),
            Fx::from_int(4),
        ))
        .unwrap();
    let mut bodies = vec![
        body(1, Fx::from_int(10), Fx::from_int(10)),
        PhysicsBody {
            alive: false,
            vel: Vec2::from_ints(5, 5),
            ..body(2, Fx::from_int(10), Fx::from_int(10))
        },
    ];
    let report = step_physics(&world, &mut bodies, &mut bonds, &cfg, Tick(7)).unwrap();
    assert_eq!(report.ruptured_bonds.len(), 1);
    let event = report.ruptured_bonds[0];
    assert_eq!(event.bond_id, BondId(4));
    assert_eq!(event.cause, BondBreakCause::Death);
    assert_eq!(event.tick, Tick(7));
    assert!(bonds.is_empty());
    assert_eq!(bonds.find_free_slot(CellId(1), 6), Some(0));
    assert_eq!(bonds.find_free_slot(CellId(2), 6), Some(0));
    assert_eq!(bodies[1].vel, Vec2::from_ints(5, 5));
}

#[test]
fn deterministic_permutation_and_order_independence() {
    let world = torus_world(30);
    let cfg = PhysicsConfig::default();

    let make_scene = || {
        let mut bodies = vec![
            body(5, Fx::from_int(10), Fx::from_int(10)),
            body(
                1,
                Fx::from_int(10).saturating_add(Fx::from_ratio(3, 2)),
                Fx::from_int(10),
            ),
            body(3, Fx::from_int(10), Fx::from_int(11)),
            body(2, Fx::from_int(11), Fx::from_int(11)),
            body(4, Fx::from_int(12), Fx::from_int(10)),
        ];
        bodies[0].vel = Vec2::from_ints(1, 0);
        bodies[1].vel = Vec2::from_ints(-1, 0);
        bodies[2].vel = Vec2::from_ints(0, 1);
        let mut bonds = BondStore::new();
        bonds
            .insert(make_bond(
                1,
                1,
                3,
                0,
                0,
                Fx::from_int(2),
                Fx::from_int(24),
                Fx::from_int(4),
            ))
            .unwrap();
        bonds
            .insert(make_bond(
                2,
                3,
                5,
                1,
                1,
                Fx::from_ratio(3, 2),
                Fx::from_int(24),
                Fx::from_int(4),
            ))
            .unwrap();
        (bodies, bonds)
    };

    let run = |bodies: &mut Vec<PhysicsBody>, bonds: &mut BondStore, ticks: u64| {
        for tick in 1..=ticks {
            step_physics(&world, bodies, bonds, &cfg, Tick(tick)).unwrap();
        }
    };

    let (mut base_bodies, mut base_bonds) = make_scene();
    run(&mut base_bodies, &mut base_bonds, 40);

    let (mut reversed_bodies, mut reversed_bonds) = make_scene();
    reversed_bodies.reverse();
    run(&mut reversed_bodies, &mut reversed_bonds, 40);

    let (mut shuffled_bodies, mut shuffled_bonds) = make_scene();
    shuffled_bodies.swap(0, 3);
    shuffled_bodies.swap(1, 4);
    run(&mut shuffled_bodies, &mut shuffled_bonds, 40);

    for variant in [&reversed_bodies, &shuffled_bodies] {
        let mut expected: Vec<PhysicsBody> = base_bodies.clone();
        let mut actual: Vec<PhysicsBody> = variant.clone();
        expected.sort_by_key(|b| b.id);
        actual.sort_by_key(|b| b.id);
        assert_eq!(actual, expected);
    }
    assert_eq!(base_bonds, reversed_bonds);
    assert_eq!(base_bonds, shuffled_bonds);

    // Request order independence with a fresh seed state.
    let (mut replay_bodies, mut replay_bonds) = make_scene();
    run(&mut replay_bodies, &mut replay_bonds, 40);
    assert_eq!(replay_bodies, base_bodies);
    assert_eq!(replay_bonds, base_bonds);
}

#[test]
fn dense_packing_and_extreme_overlap_stay_bounded() {
    let world = torus_world(30);
    let cfg = PhysicsConfig::default();
    let mut bonds = BondStore::new();
    let mut bodies = Vec::new();
    let mut id = 1u64;
    for gy in 0..7 {
        for gx in 0..7 {
            let x = Fx::from_ratio(4, 1)
                .saturating_add(Fx::from_ratio(6, 5).saturating_mul_int(gx as i64));
            let y = Fx::from_ratio(4, 1)
                .saturating_add(Fx::from_ratio(6, 5).saturating_mul_int(gy as i64));
            let mass = Fx::from_ratio(1 + (id as i64 % 4), 2).max(cfg.min_mass);
            bodies.push(PhysicsBody::new(CellId(id), Vec2::new(x, y), Fx::ONE, mass));
            id += 1;
        }
    }
    for tick in 1..=240 {
        let report = step_physics(&world, &mut bodies, &mut bonds, &cfg, Tick(tick)).unwrap();
        assert_eq!(report.body_count, bodies.len() as u32);
        assert_eq!(report.alive_count, bodies.len() as u32);
    }
    let max_sq = (cfg.max_speed.raw() as i128).pow(2);
    for body in &bodies {
        assert!(body.pos.x.raw() >= 0 && body.pos.x.raw() < 30 * ONE);
        assert!(body.pos.y.raw() >= 0 && body.pos.y.raw() < 30 * ONE);
        assert!(len_sq_raw(body.vel) <= max_sq);
    }

    // Extreme coincident overlap: 12 bodies at the exact same point.
    let small = torus_world(10);
    let mut stacked: Vec<PhysicsBody> = (1..=12)
        .map(|n| body(n, Fx::from_int(5), Fx::from_int(5)))
        .collect();
    let mut stack_bonds = BondStore::new();
    for tick in 1..=120 {
        let report =
            step_physics(&small, &mut stacked, &mut stack_bonds, &cfg, Tick(tick)).unwrap();
        assert_eq!(report.alive_count, 12);
    }
    let max_sq = (cfg.max_speed.raw() as i128).pow(2);
    for body in &stacked {
        assert!(body.pos.x.raw() >= 0 && body.pos.x.raw() < 10 * ONE);
        assert!(body.pos.y.raw() >= 0 && body.pos.y.raw() < 10 * ONE);
        assert!(len_sq_raw(body.vel) <= max_sq);
    }
}
