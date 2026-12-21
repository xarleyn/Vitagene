use std::collections::{BTreeMap, BTreeSet};

use vitagene_core::{BondId, CellId, Fx, OrganismId, Tick, Vec2};
use vitagene_morphogenesis::{
    AttachRejectReason, AttachRequest, CellBalance, ComponentEvent, ComponentTracker,
    ComponentTrackerSnapshot, DEFAULT_ATTACH_INTENT_WINDOW_TICKS, DIVISION_DIRECTIONS,
    DivisionPlacement, DivisionSearch, MORPHOGENESIS_CONFIG_VERSION, MorphogenesisConfig,
    MorphogenesisConfigError, MorphogenesisError, break_bond, charge_bond_upkeep, detach_bond,
    detach_pair, division_direction, plan_division_spawn, resolve_attach_requests,
    spawn_daughter_body,
};
use vitagene_physics::{
    BOND_CREATION_ENERGY_PER_SIDE, BOND_UPKEEP_ENERGY_PER_SIDE, BondBreakCause, BondStore,
    PhysicsBody, PhysicsConfigError,
};
use vitagene_world::{Boundary, World, WorldConfig};

const ONE: i32 = 65536;

fn cell(n: u64) -> CellId {
    CellId(n)
}

fn world(size: u32, boundary: Boundary) -> World {
    World::new(WorldConfig::new(size, size, Fx::ONE).with_boundary(boundary)).unwrap()
}

fn body(id: u64, x: Fx, y: Fx) -> PhysicsBody {
    PhysicsBody::new(CellId(id), Vec2::new(x, y), Fx::ONE, Fx::from_int(12))
}

fn rich_balance() -> CellBalance {
    CellBalance::new(Fx::from_raw(100 * 256), Fx::from_int(10))
}

fn make_bond_store_with_bond(id: u64, a: u64, b: u64) -> BondStore {
    let bond = vitagene_physics::Bond {
        bond_id: BondId(id),
        cell_a: CellId(a),
        cell_b: CellId(b),
        slot_a: 0,
        slot_b: 0,
        rest_length: Fx::from_int(2),
        stiffness: Fx::from_int(24),
        damping: Fx::from_int(4),
        strain_ticks: 0,
    };
    let mut store = BondStore::new();
    store.insert(bond).unwrap();
    store
}

#[test]
fn config_defaults_validate() {
    let cfg = MorphogenesisConfig::default();
    assert_eq!(cfg.validate(), Ok(()));
    assert_eq!(cfg.version, MORPHOGENESIS_CONFIG_VERSION);
    assert_eq!(cfg.attach_max_distance_factor, Fx::from_raw(78_643));
    assert_eq!(
        cfg.attach_intent_window_ticks,
        DEFAULT_ATTACH_INTENT_WINDOW_TICKS
    );
    assert_eq!(
        cfg.bond_creation_energy_per_side,
        BOND_CREATION_ENERGY_PER_SIDE
    );
    assert_eq!(cfg.bond_creation_energy_per_side, Fx::from_raw(2048));
    assert_eq!(cfg.bond_upkeep_energy_per_side, BOND_UPKEEP_ENERGY_PER_SIDE);
    assert_eq!(cfg.bond_upkeep_energy_per_side, Fx::from_raw(256));
    assert_eq!(cfg.bond_upkeep_interval_ticks, 6);
    assert_eq!(cfg.bond_creation_matter_per_side, Fx::ZERO);
    assert_eq!(cfg.division_spawn_gap, Fx::from_raw(3_277));
    assert_eq!(cfg.physics.max_bonds_per_cell, 6);

    let mut bad = cfg;
    bad.version = 2;
    assert_eq!(
        bad.validate(),
        Err(MorphogenesisConfigError::UnsupportedVersion(2))
    );
    let mut bad = cfg;
    bad.physics.version = 5;
    assert!(matches!(
        bad.validate(),
        Err(MorphogenesisConfigError::InvalidPhysics(_))
    ));
    let mut bad = cfg;
    bad.attach_max_distance_factor = Fx::ZERO;
    assert_eq!(
        bad.validate(),
        Err(MorphogenesisConfigError::InvalidAttachDistanceFactor)
    );
    let mut bad = cfg;
    bad.attach_intent_window_ticks = 0;
    assert_eq!(
        bad.validate(),
        Err(MorphogenesisConfigError::InvalidAttachWindow)
    );
    let mut bad = cfg;
    bad.bond_creation_energy_per_side = Fx::NEG_ONE;
    assert_eq!(bad.validate(), Err(MorphogenesisConfigError::NegativeCost));
    let mut bad = cfg;
    bad.bond_creation_matter_per_side = Fx::NEG_ONE;
    assert_eq!(bad.validate(), Err(MorphogenesisConfigError::NegativeCost));
    let mut bad = cfg;
    bad.bond_upkeep_energy_per_side = Fx::NEG_ONE;
    assert_eq!(bad.validate(), Err(MorphogenesisConfigError::NegativeCost));
    let mut bad = cfg;
    bad.bond_upkeep_interval_ticks = 0;
    assert_eq!(
        bad.validate(),
        Err(MorphogenesisConfigError::InvalidUpkeepInterval)
    );
    let mut bad = cfg;
    bad.division_spawn_gap = Fx::NEG_ONE;
    assert_eq!(
        bad.validate(),
        Err(MorphogenesisConfigError::NegativeSpawnGap)
    );
    let mut bad = cfg;
    bad.physics = vitagene_physics::PhysicsConfig {
        version: 0,
        ..bad.physics
    };
    assert!(matches!(
        bad.validate(),
        Err(MorphogenesisConfigError::InvalidPhysics(
            PhysicsConfigError::UnsupportedVersion(0)
        ))
    ));
}

#[test]
fn attach_mutual_intent_forms_bond_and_charges_both_sides() {
    let world = world(40, Boundary::Toroidal);
    let cfg = MorphogenesisConfig::default();
    let bodies = vec![
        body(2, Fx::from_int(11), Fx::from_int(10)),
        body(1, Fx::from_int(10), Fx::from_int(10)),
    ];
    let mut bonds = BondStore::new();
    let mut balances: BTreeMap<CellId, CellBalance> = BTreeMap::new();
    balances.insert(cell(1), rich_balance());
    balances.insert(cell(2), rich_balance());
    let requests = vec![
        AttachRequest::new(cell(1), cell(2), Tick(1)),
        AttachRequest::new(cell(2), cell(1), Tick(1)),
    ];
    let report = resolve_attach_requests(
        &world,
        &bodies,
        &mut bonds,
        &mut balances,
        &requests,
        &cfg,
        Tick(1),
    )
    .unwrap();
    assert_eq!(report.tick, Tick(1));
    assert_eq!(report.formed.len(), 1);
    assert!(report.rejected.is_empty());
    let bond = report.formed[0];
    assert_eq!(bond.bond_id, BondId(1));
    assert_eq!(bond.cell_a, cell(1));
    assert_eq!(bond.cell_b, cell(2));
    assert_eq!(bond.slot_a, 0);
    assert_eq!(bond.slot_b, 0);
    assert_eq!(bond.rest_length, Fx::from_int(2));
    assert_eq!(bond.stiffness, cfg.physics.bond_stiffness);
    assert_eq!(bond.damping, cfg.physics.bond_damping);
    assert_eq!(bond.strain_ticks, 0);
    assert_eq!(report.energy_spent, Fx::from_raw(2 * 2048));
    assert_eq!(report.matter_spent, Fx::ZERO);
    for c in [cell(1), cell(2)] {
        let b = balances[&c];
        assert_eq!(b.energy, Fx::from_raw(100 * 256 - 2048));
        assert_eq!(b.matter, Fx::from_int(10));
    }
    assert_eq!(bonds.len(), 1);
    assert!(bonds.has_bond(cell(2), cell(1)));

    // Re-resolving with the same requests now rejects AlreadyBonded.
    let second = resolve_attach_requests(
        &world,
        &bodies,
        &mut bonds,
        &mut balances,
        &requests,
        &cfg,
        Tick(2),
    )
    .unwrap();
    assert!(second.formed.is_empty());
    assert_eq!(second.rejected.len(), 1);
    assert_eq!(second.rejected[0].cell_a, cell(1));
    assert_eq!(second.rejected[0].cell_b, cell(2));
    assert_eq!(second.rejected[0].reason, AttachRejectReason::AlreadyBonded);
    assert_eq!(second.rejected[0].tick, Tick(2));
}

#[test]
fn attach_resolution_is_permutation_independent_and_includes_matter_cost() {
    let world = world(40, Boundary::Toroidal);
    let cfg = MorphogenesisConfig {
        bond_creation_matter_per_side: Fx::from_int(1),
        ..MorphogenesisConfig::default()
    };
    let bodies = vec![
        body(3, Fx::from_int(12), Fx::from_int(10)),
        body(1, Fx::from_int(10), Fx::from_int(10)),
        body(2, Fx::from_int(11), Fx::from_int(10)),
    ];
    let mut balances: BTreeMap<CellId, CellBalance> = BTreeMap::new();
    for id in 1..=3 {
        balances.insert(
            cell(id),
            CellBalance::new(Fx::from_raw(20 * 256), Fx::from_int(1)),
        );
    }
    let requests = vec![
        AttachRequest::new(cell(1), cell(2), Tick(1)),
        AttachRequest::new(cell(2), cell(1), Tick(1)),
        AttachRequest::new(cell(2), cell(1), Tick(1)),
    ];
    let mut bodies_reversed = bodies.clone();
    bodies_reversed.reverse();
    let mut requests_reversed = requests.clone();
    requests_reversed.reverse();

    let mut bonds_a = BondStore::new();
    let mut balances_a = balances.clone();
    let report_a = resolve_attach_requests(
        &world,
        &bodies,
        &mut bonds_a,
        &mut balances_a,
        &requests,
        &cfg,
        Tick(1),
    )
    .unwrap();

    let mut bonds_b = BondStore::new();
    let mut balances_b = balances;
    let report_b = resolve_attach_requests(
        &world,
        &bodies_reversed,
        &mut bonds_b,
        &mut balances_b,
        &requests_reversed,
        &cfg,
        Tick(1),
    )
    .unwrap();
    assert_eq!(report_a, report_b);
    assert_eq!(bonds_a, bonds_b);
    assert_eq!(balances_a, balances_b);
    assert_eq!(report_a.formed.len(), 1);
    assert_eq!(report_a.matter_spent, Fx::from_int(2));
    assert_eq!(balances_a[&cell(1)].matter, Fx::ZERO);
    assert_eq!(balances_a[&cell(2)].matter, Fx::ZERO);
    // Cell 3 was not mutually requested and is untouched.
    assert_eq!(balances_a[&cell(3)].matter, Fx::from_int(1));
}

#[test]
fn attach_intent_window_and_stale_or_overridden_intents() {
    let world = world(40, Boundary::Toroidal);
    let cfg = MorphogenesisConfig::default(); // window = 2 ticks
    let bodies = vec![
        body(1, Fx::from_int(10), Fx::from_int(10)),
        body(2, Fx::from_int(11), Fx::from_int(10)),
        body(3, Fx::from_int(10), Fx::from_int(11)),
    ];

    // Requests 2 ticks apart are accepted.
    let mut bonds = BondStore::new();
    let mut balances = BTreeMap::from([(cell(1), rich_balance()), (cell(2), rich_balance())]);
    let requests = vec![
        AttachRequest::new(cell(1), cell(2), Tick(1)),
        AttachRequest::new(cell(2), cell(1), Tick(3)),
    ];
    let report = resolve_attach_requests(
        &world,
        &bodies,
        &mut bonds,
        &mut balances,
        &requests,
        &cfg,
        Tick(3),
    )
    .unwrap();
    assert_eq!(report.formed.len(), 1);

    // Requests 3 ticks apart are outside the window.
    let mut bonds = BondStore::new();
    let mut balances = BTreeMap::from([(cell(1), rich_balance()), (cell(2), rich_balance())]);
    let requests = vec![
        AttachRequest::new(cell(1), cell(2), Tick(1)),
        AttachRequest::new(cell(2), cell(1), Tick(4)),
    ];
    let report = resolve_attach_requests(
        &world,
        &bodies,
        &mut bonds,
        &mut balances,
        &requests,
        &cfg,
        Tick(4),
    )
    .unwrap();
    assert!(report.formed.is_empty());
    assert!(report.rejected.is_empty());
    assert!(bonds.is_empty());

    // Stale intents expire relative to the resolution tick.
    let mut bonds = BondStore::new();
    let mut balances = BTreeMap::from([(cell(1), rich_balance()), (cell(2), rich_balance())]);
    let requests = vec![
        AttachRequest::new(cell(1), cell(2), Tick(1)),
        AttachRequest::new(cell(2), cell(1), Tick(1)),
    ];
    let report = resolve_attach_requests(
        &world,
        &bodies,
        &mut bonds,
        &mut balances,
        &requests,
        &cfg,
        Tick(4),
    )
    .unwrap();
    assert!(report.formed.is_empty());
    assert!(bonds.is_empty());

    // Future requests (tick > resolution tick) are ignored.
    let mut bonds = BondStore::new();
    let mut balances = BTreeMap::from([(cell(1), rich_balance()), (cell(2), rich_balance())]);
    let report = resolve_attach_requests(
        &world,
        &bodies,
        &mut bonds,
        &mut balances,
        &[AttachRequest::new(cell(1), cell(2), Tick(5))],
        &cfg,
        Tick(4),
    )
    .unwrap();
    assert!(report.formed.is_empty());
    assert!(bonds.is_empty());

    // A newer intent to a different partner supersedes the older one.
    let mut bonds = BondStore::new();
    let mut balances = BTreeMap::from([
        (cell(1), rich_balance()),
        (cell(2), rich_balance()),
        (cell(3), rich_balance()),
    ]);
    let requests = vec![
        AttachRequest::new(cell(1), cell(2), Tick(1)),
        AttachRequest::new(cell(1), cell(3), Tick(2)),
        AttachRequest::new(cell(2), cell(1), Tick(2)),
        AttachRequest::new(cell(3), cell(1), Tick(2)),
    ];
    let report = resolve_attach_requests(
        &world,
        &bodies,
        &mut bonds,
        &mut balances,
        &requests,
        &cfg,
        Tick(2),
    )
    .unwrap();
    assert_eq!(report.formed.len(), 1);
    assert_eq!(report.formed[0].cell_a, cell(1));
    assert_eq!(report.formed[0].cell_b, cell(3));
    assert!(bonds.has_bond(cell(1), cell(3)));
    assert!(!bonds.has_bond(cell(1), cell(2)));

    // Requests at the same tick pick the smaller partner deterministically.
    let mut bonds = BondStore::new();
    let mut balances = BTreeMap::from([
        (cell(1), rich_balance()),
        (cell(2), rich_balance()),
        (cell(3), rich_balance()),
    ]);
    let requests = vec![
        AttachRequest::new(cell(1), cell(3), Tick(1)),
        AttachRequest::new(cell(1), cell(2), Tick(1)),
        AttachRequest::new(cell(2), cell(1), Tick(1)),
        AttachRequest::new(cell(3), cell(1), Tick(1)),
    ];
    let report = resolve_attach_requests(
        &world,
        &bodies,
        &mut bonds,
        &mut balances,
        &requests,
        &cfg,
        Tick(1),
    )
    .unwrap();
    assert_eq!(report.formed.len(), 1);
    assert_eq!(report.formed[0].cell_b, cell(2));
}

#[test]
fn attach_rejects_invalid_geometry_death_slots_and_budget() {
    let world = world(40, Boundary::Toroidal);
    let cfg = MorphogenesisConfig::default();
    let mut bonds = BondStore::new();
    let mut balances = BTreeMap::from([
        (cell(1), rich_balance()),
        (cell(2), rich_balance()),
        (cell(3), rich_balance()),
    ]);

    // Too far: distance 2.5 > 1.2 * 2.4? radii sum 2 -> limit 2.4.
    let far_bodies = vec![
        body(1, Fx::from_int(10), Fx::from_int(10)),
        body(2, Fx::from_ratio(25, 2), Fx::from_int(10)),
    ];
    let req = [
        AttachRequest::new(cell(1), cell(2), Tick(1)),
        AttachRequest::new(cell(2), cell(1), Tick(1)),
    ];
    let report = resolve_attach_requests(
        &world,
        &far_bodies,
        &mut bonds,
        &mut balances,
        &req,
        &cfg,
        Tick(1),
    )
    .unwrap();
    assert_eq!(report.rejected.len(), 1);
    assert_eq!(report.rejected[0].reason, AttachRejectReason::TooFar);

    // Exact limit distance is accepted: 1.2 * 2 = 2.4.
    let limit_bodies = vec![
        body(1, Fx::from_int(10), Fx::from_int(10)),
        body(
            2,
            Fx::from_int(10).saturating_add(Fx::from_ratio(12, 5)),
            Fx::from_int(10),
        ),
    ];
    let report = resolve_attach_requests(
        &world,
        &limit_bodies,
        &mut bonds,
        &mut balances,
        &req,
        &cfg,
        Tick(1),
    )
    .unwrap();
    assert_eq!(report.formed.len(), 1);

    // Dead / missing endpoint.
    let mut dead_bodies = vec![
        body(1, Fx::from_int(10), Fx::from_int(10)),
        PhysicsBody {
            alive: false,
            ..body(2, Fx::from_int(11), Fx::from_int(10))
        },
    ];
    let mut bonds_dead = BondStore::new();
    let report = resolve_attach_requests(
        &world,
        &dead_bodies,
        &mut bonds_dead,
        &mut balances,
        &req,
        &cfg,
        Tick(1),
    )
    .unwrap();
    assert_eq!(
        report.rejected[0].reason,
        AttachRejectReason::MissingOrDeadCell
    );
    dead_bodies.pop();
    let report = resolve_attach_requests(
        &world,
        &dead_bodies,
        &mut bonds_dead,
        &mut balances,
        &req,
        &cfg,
        Tick(1),
    )
    .unwrap();
    assert_eq!(
        report.rejected[0].reason,
        AttachRejectReason::MissingOrDeadCell
    );

    // Insufficient resources: no charge and no bond.
    let close_bodies = vec![
        body(1, Fx::from_int(10), Fx::from_int(10)),
        body(2, Fx::from_int(11), Fx::from_int(10)),
        body(3, Fx::from_int(10), Fx::from_int(11)),
    ];
    let mut poor_balances = BTreeMap::from([
        (cell(1), CellBalance::new(Fx::from_raw(2047), Fx::ZERO)),
        (cell(2), rich_balance()),
    ]);
    let mut bonds_poor = BondStore::new();
    let report = resolve_attach_requests(
        &world,
        &close_bodies,
        &mut bonds_poor,
        &mut poor_balances,
        &req,
        &cfg,
        Tick(1),
    )
    .unwrap();
    assert_eq!(
        report.rejected[0].reason,
        AttachRejectReason::InsufficientResources
    );
    assert_eq!(poor_balances[&cell(1)].energy, Fx::from_raw(2047));
    assert_eq!(poor_balances[&cell(2)], rich_balance());
    assert!(bonds_poor.is_empty());

    // Missing balance entry also cannot pay.
    let mut missing_balances = BTreeMap::from([(cell(2), rich_balance())]);
    let report = resolve_attach_requests(
        &world,
        &close_bodies,
        &mut bonds_poor,
        &mut missing_balances,
        &req,
        &cfg,
        Tick(1),
    )
    .unwrap();
    assert_eq!(
        report.rejected[0].reason,
        AttachRejectReason::InsufficientResources
    );

    // Slot limit: fill cell 1 and reject the next bond.
    let mut cfg_one_slot = cfg;
    cfg_one_slot.physics.max_bonds_per_cell = 1;
    let mut bonds_slots = BondStore::new();
    let mut balances_slots = BTreeMap::from([
        (cell(1), rich_balance()),
        (cell(2), rich_balance()),
        (cell(3), rich_balance()),
    ]);
    let req23 = [
        AttachRequest::new(cell(1), cell(2), Tick(1)),
        AttachRequest::new(cell(2), cell(1), Tick(1)),
    ];
    let first = resolve_attach_requests(
        &world,
        &close_bodies,
        &mut bonds_slots,
        &mut balances_slots,
        &req23,
        &cfg_one_slot,
        Tick(1),
    )
    .unwrap();
    assert_eq!(first.formed.len(), 1);
    // Now cell 1 has no free slot; request 1 <-> 3 fails.
    let req13 = [
        AttachRequest::new(cell(1), cell(3), Tick(2)),
        AttachRequest::new(cell(3), cell(1), Tick(2)),
    ];
    let second = resolve_attach_requests(
        &world,
        &close_bodies,
        &mut bonds_slots,
        &mut balances_slots,
        &req13,
        &cfg_one_slot,
        Tick(2),
    )
    .unwrap();
    assert_eq!(second.rejected[0].reason, AttachRejectReason::NoFreeSlot);
    assert_eq!(bonds_slots.len(), 1);

    // Fill all six slots in order, then detach slot 3 and reuse it.
    let cfg_six = MorphogenesisConfig::default();
    let mut bodies_many = vec![body(1, Fx::from_int(10), Fx::from_int(10))];
    let mut balances_many = BTreeMap::new();
    balances_many.insert(cell(1), rich_balance());
    for partner in 2..=8u64 {
        bodies_many.push(body(partner, Fx::from_int(10), Fx::from_int(10)));
        balances_many.insert(cell(partner), rich_balance());
    }
    let mut bonds_six = BondStore::new();
    for partner in 2..=7u64 {
        let request = [
            AttachRequest::new(cell(1), cell(partner), Tick(1)),
            AttachRequest::new(cell(partner), cell(1), Tick(1)),
        ];
        let report = resolve_attach_requests(
            &world,
            &bodies_many,
            &mut bonds_six,
            &mut balances_many,
            &request,
            &cfg_six,
            Tick(1),
        )
        .unwrap();
        assert_eq!(report.formed.len(), 1);
        assert_eq!(report.formed[0].slot_a, (partner - 2) as u8);
    }
    assert_eq!(bonds_six.cell_bond_count(cell(1)), 6);
    let request8 = [
        AttachRequest::new(cell(1), cell(8), Tick(2)),
        AttachRequest::new(cell(8), cell(1), Tick(2)),
    ];
    let rejected = resolve_attach_requests(
        &world,
        &bodies_many,
        &mut bonds_six,
        &mut balances_many,
        &request8,
        &cfg,
        Tick(2),
    )
    .unwrap();
    assert_eq!(rejected.rejected[0].reason, AttachRejectReason::NoFreeSlot);
    let detached = detach_pair(&mut bonds_six, cell(1), cell(5), Tick(3)).unwrap();
    assert_eq!(detached.cause, BondBreakCause::Voluntary);
    assert_eq!(bonds_six.cell_bond_count(cell(1)), 5);
    let reused = resolve_attach_requests(
        &world,
        &bodies_many,
        &mut bonds_six,
        &mut balances_many,
        &request8,
        &cfg,
        Tick(4),
    )
    .unwrap();
    assert_eq!(reused.formed.len(), 1);
    assert_eq!(reused.formed[0].slot_a, 3);
}

#[test]
fn detach_and_break_explicit_causes() {
    let mut bonds = make_bond_store_with_bond(9, 1, 2);
    let event = detach_pair(&mut bonds, cell(2), cell(1), Tick(4)).unwrap();
    assert_eq!(event.bond_id, BondId(9));
    assert_eq!(event.cell_a, cell(1));
    assert_eq!(event.cell_b, cell(2));
    assert_eq!(event.cause, BondBreakCause::Voluntary);
    assert_eq!(event.tick, Tick(4));
    assert!(bonds.is_empty());
    assert!(detach_pair(&mut bonds, cell(1), cell(2), Tick(4)).is_none());

    let mut bonds = make_bond_store_with_bond(1, 1, 2);
    let event = break_bond(&mut bonds, BondId(1), Tick(5), BondBreakCause::Intervention).unwrap();
    assert_eq!(event.cause, BondBreakCause::Intervention);
    assert!(detach_bond(&mut bonds, BondId(1), Tick(5)).is_none());

    let mut bonds = make_bond_store_with_bond(2, 1, 2);
    let event = detach_bond(&mut bonds, BondId(2), Tick(6)).unwrap();
    assert_eq!(event.cause, BondBreakCause::Voluntary);
    assert_eq!(event.tick, Tick(6));
}

#[test]
fn bond_upkeep_charges_periodically_and_ruptures_on_unpaid_energy() {
    let cfg = MorphogenesisConfig::default();
    let mut bonds = make_bond_store_with_bond(1, 1, 2);
    let mut balances = BTreeMap::from([
        (cell(1), CellBalance::new(Fx::from_raw(10 * 256), Fx::ZERO)),
        (cell(2), CellBalance::new(Fx::from_raw(10 * 256), Fx::ZERO)),
    ]);

    // Tick 0 is the initial state; non-multiples are no-ops.
    let r0 = charge_bond_upkeep(&mut bonds, &mut balances, &cfg, Tick(0)).unwrap();
    assert!(!r0.applied);
    assert_eq!(r0.energy_spent, Fx::ZERO);
    let r1 = charge_bond_upkeep(&mut bonds, &mut balances, &cfg, Tick(1)).unwrap();
    assert!(!r1.applied);
    assert_eq!(balances[&cell(1)].energy, Fx::from_raw(10 * 256));

    // Tick 6 charges 1u per side (256 raw each).
    let r6 = charge_bond_upkeep(&mut bonds, &mut balances, &cfg, Tick(6)).unwrap();
    assert!(r6.applied);
    assert_eq!(r6.charged_bonds, 1);
    assert!(r6.ruptured_bonds.is_empty());
    assert_eq!(r6.energy_spent, Fx::from_raw(2 * 256));
    assert_eq!(balances[&cell(1)].energy, Fx::from_raw(9 * 256));
    assert_eq!(balances[&cell(2)].energy, Fx::from_raw(9 * 256));

    // One side cannot pay at tick 12: bond ruptures, neither side charged.
    balances.get_mut(&cell(1)).unwrap().energy = Fx::ZERO;
    let r12 = charge_bond_upkeep(&mut bonds, &mut balances, &cfg, Tick(12)).unwrap();
    assert!(r12.applied);
    assert_eq!(r12.charged_bonds, 0);
    assert_eq!(r12.energy_spent, Fx::ZERO);
    assert_eq!(r12.ruptured_bonds.len(), 1);
    assert_eq!(r12.ruptured_bonds[0].bond_id, BondId(1));
    assert_eq!(r12.ruptured_bonds[0].cause, BondBreakCause::Energy);
    assert_eq!(r12.ruptured_bonds[0].tick, Tick(12));
    assert!(bonds.is_empty());
    assert_eq!(balances[&cell(1)].energy, Fx::ZERO);
    assert_eq!(balances[&cell(2)].energy, Fx::from_raw(9 * 256));

    // Missing balance is treated as unable to pay.
    let mut bonds = make_bond_store_with_bond(2, 3, 4);
    let mut balances = BTreeMap::new();
    let r = charge_bond_upkeep(&mut bonds, &mut balances, &cfg, Tick(6)).unwrap();
    assert_eq!(r.ruptured_bonds.len(), 1);
    assert_eq!(r.ruptured_bonds[0].cause, BondBreakCause::Energy);
    assert!(bonds.is_empty());

    // Custom interval/cost.
    let mut custom = cfg;
    custom.bond_upkeep_interval_ticks = 3;
    custom.bond_upkeep_energy_per_side = Fx::from_raw(2 * 256);
    let mut bonds = make_bond_store_with_bond(3, 5, 6);
    let mut balances = BTreeMap::from([
        (cell(5), CellBalance::new(Fx::from_raw(4 * 256), Fx::ZERO)),
        (cell(6), CellBalance::new(Fx::from_raw(4 * 256), Fx::ZERO)),
    ]);
    assert!(
        !charge_bond_upkeep(&mut bonds, &mut balances, &custom, Tick(2))
            .unwrap()
            .applied
    );
    let due = charge_bond_upkeep(&mut bonds, &mut balances, &custom, Tick(3)).unwrap();
    assert!(due.applied);
    assert_eq!(due.energy_spent, Fx::from_raw(4 * 256));
    assert_eq!(balances[&cell(5)].energy, Fx::from_raw(2 * 256));
    assert_eq!(balances[&cell(6)].energy, Fx::from_raw(2 * 256));
}

#[test]
fn division_geometry_skips_wrapped_directions_that_overlap_the_parent() {
    let torus = World::new(
        WorldConfig::new(3, 8, Fx::ONE)
            .with_chunk_size(1)
            .with_boundary(Boundary::Toroidal),
    )
    .unwrap();
    let parent = body(1, Fx::from_int(2), Fx::from_int(4));
    let historical = plan_division_spawn(
        &torus,
        &[parent],
        parent.id,
        Fx::ONE,
        Fx::ONE,
        Some(0),
        &MorphogenesisConfig::default(),
    )
    .unwrap();
    assert!(matches!(
        historical,
        DivisionPlacement::Ready {
            direction_index: 0,
            ..
        }
    ));
    let placement = DivisionSearch {
        parent_id: parent.id,
        parent_radius_after: Fx::ONE,
        daughter_radius: Fx::ONE,
        preferred_direction: Some(0),
        check_parent_clearance: true,
    }
    .plan_linear(&torus, &[parent], &MorphogenesisConfig::default())
    .unwrap();
    // At distance 2.05, directions 0 and 1 fold back into the parent.
    // The first legal axis on this torus is 45 degrees.
    let DivisionPlacement::Ready {
        position,
        direction_index,
    } = placement
    else {
        panic!("a diagonal placement fits on this torus");
    };
    assert_eq!(direction_index, 2);
    let delta = torus.min_image_delta(parent.pos, position);
    let dx = i128::from(delta.x.raw());
    let dy = i128::from(delta.y.raw());
    assert!(dx * dx + dy * dy >= i128::from(Fx::from_int(2).raw()).pow(2));
}

#[test]
fn wide_offset_division_keeps_the_preferred_direction_across_either_seam() {
    let config = MorphogenesisConfig::default();
    let grid = WorldConfig::new(7, 7, Fx::from_int(4_681));
    let torus = World::new(grid).unwrap();
    let walls = World::new(grid.with_boundary(Boundary::Walled)).unwrap();
    let edge = Fx::from_int(32_766);
    let middle = Fx::from_int(10);
    let wrapped = Fx::ONE + config.division_spawn_gap;
    for (parent, direction, position) in [
        (body(1, edge, middle), 0, Vec2::new(wrapped, middle)),
        (body(1, middle, edge), 4, Vec2::new(middle, wrapped)),
    ] {
        let plan = |world: &World, check_parent_clearance| {
            DivisionSearch {
                parent_id: parent.id,
                parent_radius_after: Fx::ONE,
                daughter_radius: Fx::ONE,
                preferred_direction: Some(direction),
                check_parent_clearance,
            }
            .plan_linear(world, &[parent], &config)
            .unwrap()
        };
        // Historical geometry rejected overflow before wrapping. Walls must
        // still reject out-of-range candidates instead of clamping them.
        assert!(
            matches!(plan(&torus, false), DivisionPlacement::Ready { direction_index, .. } if direction_index == direction + 1)
        );
        assert!(
            matches!(plan(&walls, true), DivisionPlacement::Ready { direction_index, .. } if direction_index == direction + 3)
        );
        assert_eq!(
            plan(&torus, true),
            DivisionPlacement::Ready {
                position,
                direction_index: direction
            }
        );
    }
}

#[test]
fn checked_zero_gap_allows_touching_but_not_fixed_point_overlap() {
    let world = World::new(
        WorldConfig::new(16, 16, Fx::ONE)
            .with_chunk_size(4)
            .with_boundary(Boundary::Walled),
    )
    .unwrap();
    let parent = body(1, Fx::from_int(8), Fx::from_int(8));
    let config = MorphogenesisConfig {
        division_spawn_gap: Fx::ZERO,
        ..MorphogenesisConfig::default()
    };
    for (start, expected) in [(0, 0), (1, 2), (3, 4), (15, 0)] {
        let search = DivisionSearch {
            parent_id: parent.id,
            parent_radius_after: Fx::ONE,
            daughter_radius: Fx::ONE,
            preferred_direction: Some(start),
            check_parent_clearance: true,
        };
        let DivisionPlacement::Ready {
            position,
            direction_index,
        } = search.plan_linear(&world, &[parent], &config).unwrap()
        else {
            panic!("at least one axis must allow contact");
        };
        assert_eq!(direction_index, expected);
        let delta = world.min_image_delta(parent.pos, position);
        let squared = i128::from(delta.x.raw()).pow(2) + i128::from(delta.y.raw()).pow(2);
        assert!(squared >= i128::from(Fx::from_int(2).raw()).pow(2));
    }
}

#[test]
fn division_directions_and_spawn_planning() {
    assert_eq!(DIVISION_DIRECTIONS.len(), 16);
    for (index, direction) in DIVISION_DIRECTIONS.iter().enumerate() {
        assert_eq!(division_direction(index as u8), *direction);
        assert_eq!(division_direction(index as u8 + 16), *direction);
        let norm_sq = direction
            .x
            .saturating_mul(direction.x)
            .saturating_add(direction.y.saturating_mul(direction.y));
        assert!(norm_sq > Fx::from_raw(63_000));
        assert!(norm_sq < Fx::from_raw(68_000));
    }
    assert_eq!(division_direction(0), Vec2::from_ints(1, 0));
    assert_eq!(division_direction(4), Vec2::from_ints(0, 1));
    assert_eq!(division_direction(8), Vec2::from_ints(-1, 0));
    assert_eq!(division_direction(12), Vec2::from_ints(0, -1));

    let cfg = MorphogenesisConfig::default();
    let torus = world(40, Boundary::Toroidal);
    let parent = body(1, Fx::from_int(20), Fx::from_int(20));
    let bodies = vec![parent];
    let placement =
        plan_division_spawn(&torus, &bodies, cell(1), Fx::ONE, Fx::ONE, Some(0), &cfg).unwrap();
    let expected_distance = Fx::ONE
        .saturating_add(Fx::ONE)
        .saturating_add(cfg.division_spawn_gap);
    let expected = Vec2::new(
        Fx::from_int(20).saturating_add(expected_distance),
        Fx::from_int(20),
    );
    assert_eq!(
        placement,
        DivisionPlacement::Ready {
            position: expected,
            direction_index: 0,
        }
    );

    // Blocked preferred direction falls through to the next free direction.
    let blocker = body(2, expected.x, expected.y);
    let bodies = vec![parent, blocker];
    let placement =
        plan_division_spawn(&torus, &bodies, cell(1), Fx::ONE, Fx::ONE, Some(0), &cfg).unwrap();
    // Blocking direction 0 also overlaps the two adjacent candidate positions
    // at radius 2.05 with cell radius 1; the search deterministically skips
    // blocked candidates and picks the next free direction.
    match placement {
        DivisionPlacement::Ready {
            direction_index,
            position,
        } => {
            assert_eq!(direction_index, 3);
            let delta = torus.min_image_delta(parent.pos, position);
            assert!(delta.x > Fx::ZERO);
            assert!(delta.y > Fx::ZERO);
            let to_blocker = torus.min_image_delta(position, blocker.pos);
            let gap_sq = (to_blocker.x.raw() as i128) * (to_blocker.x.raw() as i128)
                + (to_blocker.y.raw() as i128) * (to_blocker.y.raw() as i128);
            assert!(gap_sq >= (2 * ONE as i128).pow(2));
        }
        DivisionPlacement::NoSpace => panic!("a free direction should exist"),
    }

    // Default preferred direction is deterministic from the parent ID.
    let placement =
        plan_division_spawn(&torus, &[parent], cell(1), Fx::ONE, Fx::ONE, None, &cfg).unwrap();
    match placement {
        DivisionPlacement::Ready {
            direction_index, ..
        } => {
            assert_eq!(
                direction_index,
                vitagene_morphogenesis::default_replication_direction(cell(1))
            );
        }
        DivisionPlacement::NoSpace => panic!("empty torus has space"),
    }

    // All 16 directions blocked -> NoSpace and no state mutation.
    let mut crowded = vec![parent];
    for (index, dir) in DIVISION_DIRECTIONS.iter().enumerate() {
        let offset = Vec2::new(
            dir.x.saturating_mul(expected_distance),
            dir.y.saturating_mul(expected_distance),
        );
        let pos = parent.pos.saturating_add(offset);
        crowded.push(body(10 + index as u64, pos.x, pos.y));
    }
    let snapshot_before = (crowded.clone(), torus.clone());
    let placement =
        plan_division_spawn(&torus, &crowded, cell(1), Fx::ONE, Fx::ONE, Some(0), &cfg).unwrap();
    assert_eq!(placement, DivisionPlacement::NoSpace);
    assert_eq!(crowded, snapshot_before.0);

    // Walled world with no room returns NoSpace.
    let tiny = world(2, Boundary::Walled);
    let corner_parent = body(1, Fx::ONE, Fx::ONE);
    let placement = plan_division_spawn(
        &tiny,
        &[corner_parent],
        cell(1),
        Fx::ONE,
        Fx::ONE,
        Some(0),
        &cfg,
    )
    .unwrap();
    assert_eq!(placement, DivisionPlacement::NoSpace);

    // Error cases.
    assert_eq!(
        plan_division_spawn(&torus, &[], cell(1), Fx::ONE, Fx::ONE, Some(0), &cfg),
        Err(MorphogenesisError::UnknownCell(cell(1)))
    );
    assert!(matches!(
        plan_division_spawn(&torus, &[parent], cell(1), Fx::ONE, Fx::ZERO, Some(0), &cfg),
        Err(MorphogenesisError::InvalidBody { .. })
    ));
}

#[test]
fn daughter_spawn_creates_no_bonds() {
    let cfg = MorphogenesisConfig::default();
    let world = world(20, Boundary::Toroidal);
    let parent = body(1, Fx::from_int(10), Fx::from_int(10));
    let bonds = make_bond_store_with_bond(1, 1, 2);
    let bonds_before = bonds.clone();
    let placement = plan_division_spawn(
        &world,
        &[parent, body(2, Fx::from_int(12), Fx::from_int(12))],
        cell(1),
        Fx::ONE,
        Fx::ONE,
        Some(0),
        &cfg,
    )
    .unwrap();
    let DivisionPlacement::Ready { position, .. } = placement else {
        panic!("space expected");
    };
    let daughter = spawn_daughter_body(cell(3), position, Fx::ONE, Fx::from_int(12));
    assert_eq!(daughter.id, cell(3));
    assert_eq!(daughter.pos, position);
    assert_eq!(daughter.radius, Fx::ONE);
    assert_eq!(daughter.mass, Fx::from_int(12));
    assert!(daughter.alive);
    assert_eq!(daughter.vel, Vec2::ZERO);
    assert_eq!(
        daughter.remainders,
        vitagene_physics::PhysicsRemainders::ZERO
    );
    assert_eq!(bonds, bonds_before);
    assert_eq!(bonds.cell_bond_count(cell(3)), 0);
}

#[test]
fn component_tracker_chain4_and_bridge_break() {
    let mut tracker = ComponentTracker::new();
    assert!(tracker.is_empty());
    assert_eq!(tracker.next_organism_id_raw(), 1);

    // Add a chain 1-2-3-4 over ticks 1..=3.
    let e1 = tracker.add_bond(cell(1), cell(2), Tick(1));
    assert_eq!(e1.len(), 3);
    assert_eq!(
        e1[0],
        ComponentEvent::Created {
            tick: Tick(1),
            organism_id: OrganismId(1),
            cell: cell(1),
        }
    );
    assert_eq!(
        e1[1],
        ComponentEvent::Created {
            tick: Tick(1),
            organism_id: OrganismId(2),
            cell: cell(2),
        }
    );
    assert_eq!(
        e1[2],
        ComponentEvent::Merged {
            tick: Tick(1),
            kept: OrganismId(1),
            absorbed: OrganismId(2),
            cells: vec![cell(1), cell(2)],
        }
    );
    // Tie on size and creation tick is broken by minimum CellId (1 < 2).
    let e2 = tracker.add_bond(cell(3), cell(2), Tick(2));
    assert_eq!(e2.len(), 2); // Created cell 3, then Merged
    assert!(matches!(
        e2[1],
        ComponentEvent::Merged {
            kept: OrganismId(1),
            absorbed: OrganismId(3),
            ..
        }
    ));
    let e3 = tracker.add_bond(cell(4), cell(3), Tick(3));
    assert_eq!(e3.len(), 2);
    assert_eq!(tracker.component_count(), 1);
    assert_eq!(tracker.cell_count(), 4);
    assert_eq!(tracker.edge_count(), 3);
    let organism = tracker.component(OrganismId(1)).unwrap().clone();
    assert_eq!(organism.id, OrganismId(1));
    assert_eq!(organism.cells, vec![cell(1), cell(2), cell(3), cell(4)]);
    assert_eq!(organism.creation_tick, Tick(1));
    assert_eq!(
        organism.predecessors,
        vec![OrganismId(2), OrganismId(3), OrganismId(4)]
    );
    assert_eq!(organism.cell_count(), 4);
    assert!(organism.contains(cell(3)));
    assert!(!organism.contains(cell(9)));
    assert_eq!(tracker.component_of(cell(3)), Some(OrganismId(1)));
    assert_eq!(tracker.component_of(cell(9)), None);
    assert_eq!(tracker.component_ids(), vec![OrganismId(1)]);
    assert_eq!(tracker.component_size(OrganismId(1)), Some(4));
    assert_eq!(
        tracker.cells_of(OrganismId(1)),
        Some(&[cell(1), cell(2), cell(3), cell(4)][..])
    );
    assert_eq!(tracker.neighbors_of(cell(2)), vec![cell(1), cell(3)]);
    // Adding a cycle edge emits no component events.
    assert!(tracker.add_bond(cell(1), cell(4), Tick(4)).is_empty());
    assert_eq!(tracker.edge_count(), 4);
    // Removing a non-bridge cycle edge keeps one component.
    assert!(
        tracker
            .remove_bonds_batch(&[(cell(1), cell(4))], Tick(5))
            .is_empty()
    );
    assert_eq!(tracker.edge_count(), 3);
    assert_eq!(tracker.component_count(), 1);

    // Break the middle bridge edge (2-3): two fragments of equal size; the
    // old ID stays with the fragment containing the minimum CellId (1,2).
    assert_eq!(tracker.edge_count(), 3);
    let events = tracker.remove_bonds_batch(&[(cell(2), cell(3))], Tick(10));
    assert_eq!(events.len(), 1);
    let ComponentEvent::Split {
        tick,
        source,
        fragments,
    } = &events[0]
    else {
        panic!("expected split event");
    };
    assert_eq!(*tick, Tick(10));
    assert_eq!(*source, OrganismId(1));
    assert_eq!(fragments.len(), 2);
    assert_eq!(fragments[0].organism_id, OrganismId(1));
    assert_eq!(fragments[0].cells, vec![cell(1), cell(2)]);
    assert!(!fragments[0].is_new);
    assert_eq!(fragments[1].organism_id, OrganismId(5));
    assert_eq!(fragments[1].cells, vec![cell(3), cell(4)]);
    assert!(fragments[1].is_new);
    assert_eq!(tracker.component_count(), 2);
    assert_eq!(tracker.component_of(cell(1)), Some(OrganismId(1)));
    assert_eq!(tracker.component_of(cell(2)), Some(OrganismId(1)));
    assert_eq!(tracker.component_of(cell(3)), Some(OrganismId(5)));
    assert_eq!(tracker.component_of(cell(4)), Some(OrganismId(5)));
    let kept = tracker.component(OrganismId(1)).unwrap();
    assert_eq!(kept.cells, vec![cell(1), cell(2)]);
    assert_eq!(kept.creation_tick, Tick(1));
    assert_eq!(
        kept.predecessors,
        vec![OrganismId(2), OrganismId(3), OrganismId(4)]
    );
    let new_component = tracker.component(OrganismId(5)).unwrap();
    assert_eq!(new_component.cells, vec![cell(3), cell(4)]);
    assert_eq!(new_component.creation_tick, Tick(10));
    assert_eq!(
        new_component.predecessors,
        vec![OrganismId(1), OrganismId(2), OrganismId(3), OrganismId(4)]
    );
    assert_eq!(tracker.next_organism_id_raw(), 6);
}

#[test]
fn component_tracker_split_largest_keeps_old_id() {
    let mut tracker = ComponentTracker::new();
    for (a, b) in [(1, 2), (2, 3), (3, 4), (4, 5)] {
        tracker.add_bond(cell(a), cell(b), Tick(1));
    }
    assert_eq!(tracker.component_count(), 1);
    assert_eq!(tracker.component_of(cell(1)), Some(OrganismId(1)));
    // Break 3-4 => {1,2,3} size 3 vs {4,5} size 2; old ID keeps larger.
    let events = tracker.remove_bonds_batch(&[(cell(3), cell(4))], Tick(20));
    let ComponentEvent::Split {
        source, fragments, ..
    } = &events[0]
    else {
        panic!("expected split");
    };
    assert_eq!(*source, OrganismId(1));
    assert_eq!(fragments.len(), 2);
    assert_eq!(fragments[0].organism_id, OrganismId(1));
    assert_eq!(fragments[0].cells, vec![cell(1), cell(2), cell(3)]);
    assert!(!fragments[0].is_new);
    assert_eq!(fragments[1].organism_id, OrganismId(6));
    assert_eq!(fragments[1].cells, vec![cell(4), cell(5)]);
    assert!(fragments[1].is_new);
    assert_eq!(
        tracker.component(OrganismId(6)).unwrap().creation_tick,
        Tick(20)
    );
}

#[test]
fn component_tracker_merge_tie_breaks_creation_tick_and_min_cell() {
    // Tie on size, earlier creation tick wins even if its ID is larger.
    let mut tracker = ComponentTracker::new();
    // Component A (cells 10,11) created at tick 5 -> kept id 1.
    tracker.add_bond(cell(10), cell(11), Tick(5));
    // Component B (cells 1,2) created at tick 3 -> ids 3,4 merge into id 3.
    let events = tracker.add_bond(cell(1), cell(2), Tick(3));
    assert!(matches!(
        events[2],
        ComponentEvent::Merged {
            kept: OrganismId(3),
            absorbed: OrganismId(4),
            ..
        }
    ));
    assert_eq!(tracker.component_of(cell(1)), Some(OrganismId(3)));
    let merged = tracker.add_bond(cell(11), cell(1), Tick(7));
    let ComponentEvent::Merged {
        kept,
        absorbed,
        cells,
        ..
    } = &merged[0]
    else {
        panic!("expected merge event");
    };
    // B has earlier creation tick (3 < 5), so id 3 survives.
    assert_eq!(*kept, OrganismId(3));
    assert_eq!(*absorbed, OrganismId(1));
    assert_eq!(cells, &vec![cell(1), cell(2), cell(10), cell(11)]);
    assert!(tracker.component(OrganismId(1)).is_none());
    let kept_comp = tracker.component(OrganismId(3)).unwrap();
    assert_eq!(kept_comp.creation_tick, Tick(3));
    assert_eq!(
        kept_comp.predecessors,
        vec![OrganismId(1), OrganismId(2), OrganismId(4)]
    );

    // Tie on size and creation tick: smaller minimum CellId wins even when
    // its OrganismId is larger.
    let mut tracker = ComponentTracker::new();
    tracker.add_bond(cell(10), cell(11), Tick(4)); // id 1, cells 10,11
    tracker.add_bond(cell(1), cell(2), Tick(4)); // id 3, cells 1,2
    let events = tracker.add_bond(cell(2), cell(10), Tick(6));
    let ComponentEvent::Merged {
        kept,
        absorbed,
        cells,
        ..
    } = &events[0]
    else {
        panic!("expected merge");
    };
    assert_eq!(*kept, OrganismId(3));
    assert_eq!(*absorbed, OrganismId(1));
    assert_eq!(cells, &vec![cell(1), cell(2), cell(10), cell(11)]);
    assert_eq!(tracker.component_of(cell(10)), Some(OrganismId(3)));

    // Larger size wins regardless of earlier creation tick / min CellId.
    let mut tracker = ComponentTracker::new();
    tracker.add_bond(cell(1), cell(2), Tick(1)); // id1 size2
    tracker.add_bond(cell(1), cell(3), Tick(1)); // id1 size3
    tracker.add_bond(cell(10), cell(11), Tick(0)); // id4 size2, earlier tick
    let events = tracker.add_bond(cell(3), cell(10), Tick(5));
    let ComponentEvent::Merged { kept, absorbed, .. } = &events[0] else {
        panic!("expected merge");
    };
    assert_eq!(*kept, OrganismId(1));
    assert_eq!(tracker.component(OrganismId(1)).unwrap().cells.len(), 5);
    let _ = absorbed;
    assert_eq!(tracker.component_count(), 1);
}

#[test]
fn component_tracker_cell_removal_split_and_extinction() {
    let mut tracker = ComponentTracker::new();
    tracker.add_bond(cell(1), cell(2), Tick(1));
    tracker.add_bond(cell(2), cell(3), Tick(1));
    assert_eq!(tracker.component_count(), 1);
    assert!(tracker.remove_cell(cell(2)));
    assert!(!tracker.remove_cell(cell(2)));
    assert_eq!(tracker.component_of(cell(2)), None);
    assert!(tracker.has_pending_removals());
    let events = tracker.resolve_removals(Tick(5));
    assert_eq!(events.len(), 1);
    let ComponentEvent::Split {
        source, fragments, ..
    } = &events[0]
    else {
        panic!("expected split");
    };
    assert_eq!(*source, OrganismId(1));
    assert_eq!(fragments.len(), 2);
    // Size 1 ties broken by minimum CellId: cell 1 keeps old id.
    assert_eq!(fragments[0].organism_id, OrganismId(1));
    assert_eq!(fragments[0].cells, vec![cell(1)]);
    assert!(fragments[1].is_new);
    assert_eq!(fragments[1].cells, vec![cell(3)]);
    assert_eq!(tracker.component_count(), 2);
    assert_eq!(tracker.cell_count(), 2);
    assert!(!tracker.has_pending_removals());

    // Removing the last cell of a singleton emits Extinct.
    assert!(tracker.remove_cell(cell(1)));
    let events = tracker.resolve_removals(Tick(6));
    assert_eq!(
        events,
        vec![ComponentEvent::Extinct {
            tick: Tick(6),
            organism_id: OrganismId(1),
        }]
    );
    assert!(tracker.component(OrganismId(1)).is_none());
    assert_eq!(tracker.component_count(), 1);
    assert_eq!(tracker.cell_count(), 1);

    // Batch remove remaining component entirely -> one Extinct event.
    let remaining = tracker.remove_cells_batch(&[cell(3)], Tick(7));
    assert_eq!(
        remaining,
        vec![ComponentEvent::Extinct {
            tick: Tick(7),
            organism_id: OrganismId(4),
        }]
    );
    assert!(tracker.is_empty());
    assert_eq!(tracker.component_count(), 0);
}

#[test]
fn component_tracker_non_bridge_removal_keeps_component() {
    let mut tracker = ComponentTracker::new();
    tracker.add_bond(cell(1), cell(2), Tick(1));
    tracker.add_bond(cell(2), cell(3), Tick(1));
    tracker.add_bond(cell(3), cell(1), Tick(1));
    assert_eq!(tracker.component_count(), 1);
    let events = tracker.remove_bonds_batch(&[(cell(1), cell(2))], Tick(4));
    assert!(events.is_empty());
    assert_eq!(tracker.component_count(), 1);
    assert_eq!(tracker.component_of(cell(1)), Some(OrganismId(1)));
    assert_eq!(tracker.component_of(cell(2)), Some(OrganismId(1)));
    assert_eq!(tracker.component(OrganismId(1)).unwrap().cells.len(), 3);
    assert_eq!(tracker.neighbors_of(cell(1)), vec![cell(3)]);
    assert_eq!(tracker.edge_count(), 2);
}

#[test]
fn component_tracker_pending_removal_resolves_before_add_bond() {
    let mut tracker = ComponentTracker::new();
    tracker.add_bond(cell(1), cell(2), Tick(1));
    tracker.add_bond(cell(2), cell(3), Tick(1));
    assert!(tracker.remove_bond(cell(1), cell(2)));
    assert!(tracker.has_pending_removals());
    // add_bond resolves pending removals first, then creates cell 4 and
    // merges it into the {2,3} fragment.
    let events = tracker.add_bond(cell(3), cell(4), Tick(3));
    assert!(matches!(events[0], ComponentEvent::Split { .. }));
    assert!(matches!(events[1], ComponentEvent::Created { cell: c, .. } if c == cell(4)));
    assert!(matches!(events[2], ComponentEvent::Merged { .. }));
    assert_eq!(tracker.component_count(), 2);
    assert_eq!(tracker.component_of(cell(1)), Some(OrganismId(4)));
    assert_eq!(tracker.component_of(cell(2)), Some(OrganismId(1)));
    assert_eq!(tracker.component_of(cell(3)), Some(OrganismId(1)));
    assert_eq!(tracker.component_of(cell(4)), Some(OrganismId(1)));
}

#[test]
fn component_tracker_founder_fraction_and_observations() {
    let mut tracker = ComponentTracker::new();
    for (a, b) in [(1, 2), (2, 3), (3, 4)] {
        tracker.add_bond(cell(a), cell(b), Tick(1));
    }
    let id = OrganismId(1);
    let labels: BTreeMap<CellId, &'static str> = BTreeMap::from([
        (cell(1), "A"),
        (cell(2), "A"),
        (cell(3), "A"),
        (cell(4), "B"),
    ]);
    let (label, count) = tracker.founder_lineage_counts(id, &labels).unwrap();
    assert_eq!(label, "A");
    assert_eq!(count, 3);
    let fraction = tracker.founder_lineage_fraction(id, &labels).unwrap();
    assert_eq!(fraction, Fx::from_ratio(3, 4));
    assert_eq!(fraction.raw(), 49_152);

    // Tie on count picks the smaller label deterministically.
    let tie_labels: BTreeMap<CellId, u64> =
        BTreeMap::from([(cell(1), 20), (cell(2), 10), (cell(3), 20), (cell(4), 10)]);
    let (label, count) = tracker.founder_lineage_counts(id, &tie_labels).unwrap();
    assert_eq!(label, 10);
    assert_eq!(count, 2);
    assert_eq!(
        tracker.founder_lineage_fraction(id, &tie_labels),
        Some(Fx::HALF)
    );

    // Missing labels count toward the denominator but no lineage.
    let partial: BTreeMap<CellId, u64> = BTreeMap::from([(cell(1), 7), (cell(2), 7), (cell(3), 7)]);
    assert_eq!(
        tracker.founder_lineage_fraction(id, &partial),
        Some(Fx::from_ratio(3, 4))
    );
    assert_eq!(
        tracker.founder_lineage_counts::<u64>(id, &BTreeMap::new()),
        None
    );
    assert_eq!(
        tracker.founder_lineage_fraction::<u64>(id, &BTreeMap::new()),
        None
    );
    assert_eq!(
        tracker.founder_lineage_fraction(OrganismId(99), &labels),
        None
    );

    // MulticellularObservation conversion.
    let obs = tracker.to_observation(id, Tick(77), true).unwrap();
    assert_eq!(obs.tick, Tick(77));
    assert_eq!(obs.organism_id, id);
    assert_eq!(obs.cell_count, 4);
    assert!(obs.connected);
    assert!(obs.reproduced_multicellular);
    assert_eq!(
        tracker
            .component(id)
            .unwrap()
            .to_observation(Tick(78), false),
        vitagene_analytics::MulticellularObservation {
            tick: Tick(78),
            organism_id: id,
            cell_count: 4,
            connected: true,
            reproduced_multicellular: false,
        }
    );
    assert_eq!(tracker.to_observation(OrganismId(99), Tick(1), false), None);

    // Split: observations list sorted by organism ID, reproduced set flags.
    tracker.remove_bonds_batch(&[(cell(2), cell(3))], Tick(2));
    let reproduced = BTreeSet::from([OrganismId(5)]);
    let observations = tracker.observations(Tick(80), &reproduced);
    assert_eq!(observations.len(), 2);
    assert_eq!(observations[0].organism_id, OrganismId(1));
    assert_eq!(observations[0].cell_count, 2);
    assert!(!observations[0].reproduced_multicellular);
    assert_eq!(observations[1].organism_id, OrganismId(5));
    assert_eq!(observations[1].cell_count, 2);
    assert!(observations[1].reproduced_multicellular);
    assert!(observations.iter().all(|obs| obs.connected));
}

#[test]
fn component_tracker_borrowed_graph_matches_canonical_snapshot() {
    let mut tracker = ComponentTracker::new();
    for (a, b) in [(7, 4), (5, 2), (3, 2), (5, 3), (2, 5)] {
        tracker.add_bond(cell(a), cell(b), Tick(1));
    }
    let expected = [
        (cell(2), cell(3)),
        (cell(2), cell(5)),
        (cell(3), cell(5)),
        (cell(4), cell(7)),
    ];
    let snapshot = tracker.snapshot();
    assert_eq!(snapshot.edges, expected);
    assert!(tracker.edges().eq(expected));
    assert_eq!(tracker.edge_count(), expected.len());
    assert!(tracker.components().eq(&snapshot.components));
    assert_eq!(tracker.next_organism_id_raw(), snapshot.next_organism_id);
}

#[test]
fn component_tracker_snapshot_restore_preserves_ids_at_tick_999() {
    let mut tracker = ComponentTracker::new();
    tracker.add_bond(cell(1), cell(2), Tick(1));
    tracker.add_bond(cell(2), cell(3), Tick(1));
    tracker.add_bond(cell(3), cell(4), Tick(1));
    // Another component created earlier in history.
    tracker.add_bond(cell(10), cell(11), Tick(1));
    // Advance simulated ticks to a 999-like checkpoint state.
    for tick in 2..=999u64 {
        let events = tracker.resolve_removals(Tick(tick));
        assert!(events.is_empty());
    }
    let snapshot = tracker.snapshot();
    assert_eq!(snapshot.next_organism_id, 7);
    assert_eq!(snapshot.components.len(), 2);
    assert_eq!(snapshot.edges.len(), 4);
    // Snapshot edges are canonical and sorted.
    assert!(snapshot.edges.windows(2).all(|w| w[0] < w[1]));
    assert!(snapshot.edges.iter().all(|(a, b)| a < b));

    let restored = ComponentTracker::from_snapshot(snapshot.clone()).unwrap();
    assert_eq!(restored.snapshot(), snapshot);
    assert_eq!(restored.cell_count(), 6);
    assert_eq!(restored.component_count(), 2);
    assert_eq!(restored.component_of(cell(1)), Some(OrganismId(1)));
    assert_eq!(restored.component_of(cell(10)), Some(OrganismId(5)));
    assert_eq!(restored.next_organism_id_raw(), 7);
    assert_eq!(
        restored.component(OrganismId(1)).unwrap().creation_tick,
        Tick(1)
    );

    // Both original and restored split identically and allocate identical new
    // stable IDs in the same order.
    let mut original = tracker.clone();
    let events_original = original.remove_bonds_batch(&[(cell(2), cell(3))], Tick(1000));
    let events_restored = {
        let mut restored_mut = restored.clone();
        restored_mut.remove_bonds_batch(&[(cell(2), cell(3))], Tick(1000))
    };
    assert_eq!(events_original, events_restored);
    assert_eq!(original.snapshot(), {
        let mut restored_mut = restored.clone();
        restored_mut.remove_bonds_batch(&[(cell(2), cell(3))], Tick(1000));
        restored_mut.snapshot()
    });
    assert_eq!(original.next_organism_id_raw(), 8);
    assert_eq!(
        original.component(OrganismId(1)).unwrap().cells,
        vec![cell(1), cell(2)]
    );
    assert_eq!(
        original.component(OrganismId(7)).unwrap().cells,
        vec![cell(3), cell(4)]
    );
    assert_eq!(
        original.component(OrganismId(7)).unwrap().creation_tick,
        Tick(1000)
    );

    // Mutating the source after snapshot does not affect restored state.
    let snapshot2 = restored.snapshot();
    let mut source = tracker;
    source.remove_bonds_batch(&[(cell(1), cell(2))], Tick(2000));
    assert_ne!(source.snapshot(), snapshot2);
    let restored_again = ComponentTracker::from_snapshot(snapshot2.clone()).unwrap();
    assert_eq!(restored_again.snapshot(), snapshot2);
    let mut target = ComponentTracker::new();
    target.restore_snapshot(snapshot2.clone()).unwrap();
    assert_eq!(target.snapshot(), snapshot2);
}

#[test]
fn component_tracker_restore_rejects_corrupt_snapshots() {
    let mut tracker = ComponentTracker::new();
    tracker.add_bond(cell(1), cell(2), Tick(1));
    let good = tracker.snapshot();

    let mut bad = good.clone();
    bad.next_organism_id = 2; // not greater than live id 1
    assert!(matches!(
        ComponentTracker::from_snapshot(bad),
        Err(MorphogenesisError::InvalidSnapshot(_))
    ));

    let mut bad = good.clone();
    bad.next_organism_id = 0;
    assert!(matches!(
        ComponentTracker::from_snapshot(bad),
        Err(MorphogenesisError::InvalidSnapshot(_))
    ));

    let mut bad = good.clone();
    bad.components.push(good.components[0].clone());
    assert!(matches!(
        ComponentTracker::from_snapshot(bad),
        Err(MorphogenesisError::InvalidSnapshot(_))
    ));

    let mut bad = good.clone();
    bad.components[0].cells = Vec::new();
    bad.edges.clear();
    assert!(matches!(
        ComponentTracker::from_snapshot(bad),
        Err(MorphogenesisError::InvalidSnapshot(_))
    ));

    let mut bad = good.clone();
    bad.components[0].cells = vec![cell(1), cell(2)];
    bad.edges.clear();
    assert!(matches!(
        ComponentTracker::from_snapshot(bad),
        Err(MorphogenesisError::InvalidSnapshot(_))
    ));

    let mut bad = good.clone();
    bad.edges = vec![(cell(1), cell(9))];
    assert!(matches!(
        ComponentTracker::from_snapshot(bad),
        Err(MorphogenesisError::InvalidSnapshot(_))
    ));

    let mut bad = good.clone();
    bad.components
        .push(vitagene_morphogenesis::OrganismComponent {
            id: OrganismId(2),
            cells: vec![cell(3), cell(4)],
            creation_tick: Tick(1),
            predecessors: vec![],
        });
    bad.next_organism_id = 3;
    bad.edges = vec![(cell(1), cell(2)), (cell(3), cell(4)), (cell(2), cell(3))];
    assert!(matches!(
        ComponentTracker::from_snapshot(bad),
        Err(MorphogenesisError::InvalidSnapshot(_))
    ));

    for (id, predecessors) in [(0, vec![]), (1, vec![OrganismId(0)])] {
        let mut bad = good.clone();
        bad.components[0].id = OrganismId(id);
        bad.components[0].predecessors = predecessors;
        assert!(matches!(
            ComponentTracker::from_snapshot(bad),
            Err(MorphogenesisError::InvalidSnapshot(_))
        ));
    }
    let mut bad = good.clone();
    bad.components[0].predecessors = vec![OrganismId(1)];
    assert!(matches!(
        ComponentTracker::from_snapshot(bad),
        Err(MorphogenesisError::InvalidSnapshot(_))
    ));

    let mut bad = good.clone();
    bad.edges = vec![(cell(2), cell(2))];
    assert!(matches!(
        ComponentTracker::from_snapshot(bad),
        Err(MorphogenesisError::InvalidSnapshot(_))
    ));

    // Predecessor IDs must remain below the allocator as well.
    let mut bad = good.clone();
    bad.components[0].predecessors = vec![OrganismId(10)];
    bad.next_organism_id = 5;
    assert!(matches!(
        ComponentTracker::from_snapshot(bad),
        Err(MorphogenesisError::InvalidSnapshot(_))
    ));

    // A valid snapshot with unsorted components/cells is canonicalized.
    let mut canonical = ComponentTrackerSnapshot {
        next_organism_id: 10,
        components: vec![
            vitagene_morphogenesis::OrganismComponent {
                id: OrganismId(3),
                cells: vec![cell(4), cell(3)],
                creation_tick: Tick(2),
                predecessors: vec![OrganismId(2), OrganismId(2)],
            },
            vitagene_morphogenesis::OrganismComponent {
                id: OrganismId(1),
                cells: vec![cell(2), cell(1)],
                creation_tick: Tick(1),
                predecessors: vec![],
            },
        ],
        edges: vec![(cell(2), cell(1)), (cell(4), cell(3))],
    };
    let restored = ComponentTracker::from_snapshot(canonical.clone()).unwrap();
    assert_eq!(
        restored.component(OrganismId(1)).unwrap().cells,
        vec![cell(1), cell(2)]
    );
    assert_eq!(
        restored.component(OrganismId(3)).unwrap().cells,
        vec![cell(3), cell(4)]
    );
    assert_eq!(
        restored.component(OrganismId(3)).unwrap().predecessors,
        vec![OrganismId(2)]
    );
    // Pred 2 is not live and less than allocator 10; valid.
    canonical.next_organism_id = 0;
    assert!(matches!(
        ComponentTracker::from_snapshot(canonical),
        Err(MorphogenesisError::InvalidSnapshot(_))
    ));
}

#[test]
fn component_tracker_single_cell_and_deterministic_replay() {
    let run = || {
        let mut tracker = ComponentTracker::new();
        let mut events = Vec::new();
        events.extend(tracker.add_bond(cell(5), cell(1), Tick(2)));
        events.extend(tracker.add_bond(cell(3), cell(1), Tick(2)));
        events.extend(tracker.remove_bonds_batch(&[(cell(5), cell(1))], Tick(5)));
        (tracker, events)
    };
    let (a, events_a) = run();
    let (b, events_b) = run();
    assert_eq!(a, b);
    assert_eq!(events_a, events_b);
    // add_bond canonicalizes endpoints before auto-creating cells.
    let first_event = &events_a[0];
    assert_eq!(
        first_event,
        &ComponentEvent::Created {
            tick: Tick(2),
            organism_id: OrganismId(1),
            cell: cell(1),
        }
    );
    assert!(matches!(
        events_a[1],
        ComponentEvent::Created { cell: c, .. } if c == cell(5)
    ));
    assert!(matches!(events_a[5], ComponentEvent::Split { .. }));

    // Single cell organisms are valid.
    let mut single = ComponentTracker::new();
    let created = single.add_cell(cell(42), Tick(3));
    assert_eq!(
        created,
        vec![ComponentEvent::Created {
            tick: Tick(3),
            organism_id: OrganismId(1),
            cell: cell(42),
        }]
    );
    assert!(single.add_cell(cell(42), Tick(4)).is_empty());
    let id = single.component_of(cell(42)).unwrap();
    assert_eq!(single.component_size(id), Some(1));
    let obs = single.to_observation(id, Tick(4), false).unwrap();
    assert_eq!(obs.cell_count, 1);
    assert!(obs.connected);
    // Self bond request is ignored and emits no component events.
    assert!(single.add_bond(cell(42), cell(42), Tick(5)).is_empty());
    let extinct = single.remove_cells_batch(&[cell(42)], Tick(5));
    assert_eq!(
        extinct,
        vec![ComponentEvent::Extinct {
            tick: Tick(5),
            organism_id: OrganismId(1),
        }]
    );
    assert!(single.is_empty());
}
