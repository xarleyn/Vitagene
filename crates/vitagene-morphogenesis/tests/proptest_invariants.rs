//! Property invariants for component tracking and division planning (VIT-100).

use std::collections::BTreeSet;

use proptest::prelude::*;
use vitagene_core::{CellId, Fx, Tick, Vec2};
use vitagene_morphogenesis::{
    ComponentTracker, DIVISION_DIRECTIONS, DivisionPlacement, MorphogenesisConfig,
    division_direction, plan_division_spawn,
};
use vitagene_physics::PhysicsBody;
use vitagene_world::{World, WorldConfig};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn ordered_removals_preserve_repeated_splits_and_duplicate_deletions(
        extra_edges in prop::collection::vec((1u64..=20, 1u64..=20), 0..=24),
        order in prop::collection::vec(1u64..=22, 0..=28),
    ) {
        let mut tracker = ComponentTracker::new();
        for id in 1..20 {
            tracker.add_bond(CellId(id), CellId(id+1), Tick(id));
        }
        for (a, b) in extra_edges {
            tracker.add_bond(CellId(a), CellId(b), Tick(21));
        }
        let order: Vec<_> = order.into_iter().map(CellId).collect();
        compare_ordered_removals(&tracker, &order);
        tracker.remove_bond(CellId(8), CellId(9));
        compare_ordered_removals(&tracker, &order);
    }

    #[test]
    fn component_tracker_partitions_cells_and_roundtrips_snapshots(
        n in 1u64..=6,
        ops in prop::collection::vec((0u8..=2, 1u8..=8, 1u8..=8), 0..=12),
    ) {
        let mut tracker = ComponentTracker::new();
        let mut twin = ComponentTracker::new();
        for id in 1..=n {
            tracker.add_cell(CellId(id), Tick::ZERO);
            twin.add_cell(CellId(id), Tick::ZERO);
        }
        prop_assert_eq!(tracker.cell_count(), n as usize);
        prop_assert_eq!(tracker.component_count(), n as usize);

        for (step, (op, raw_a, raw_b)) in ops.iter().enumerate() {
            let a = CellId(u64::from(*raw_a).min(n));
            let b = CellId(u64::from(*raw_b).min(n));
            let tick = Tick(step as u64 + 1);
            match *op % 3 {
                0 => {
                    tracker.add_bond(a, b, tick);
                    twin.add_bond(a, b, tick);
                }
                1 => {
                    tracker.remove_bond(a, b);
                    twin.remove_bond(a, b);
                }
                _ => {
                    tracker.resolve_removals(tick);
                    twin.resolve_removals(tick);
                }
            }
            tracker.resolve_removals(tick);
            twin.resolve_removals(tick);
            prop_assert_eq!(&tracker, &twin);
            prop_assert_eq!(tracker.cell_count(), n as usize);
            let ids = tracker.component_ids();
            prop_assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));

            let mut seen = BTreeSet::new();
            for component in tracker.components() {
                prop_assert!(!component.cells.is_empty());
                prop_assert!(component.cells.windows(2).all(|pair| pair[0] < pair[1]));
                for &cell in &component.cells {
                    prop_assert!(seen.insert(cell), "cell tracked in two components");
                    prop_assert_eq!(tracker.component_of(cell), Some(component.id));
                }
                prop_assert_eq!(tracker.component_size(component.id), Some(component.cells.len()));
            }
            prop_assert_eq!(seen.len(), n as usize);

            let snapshot = tracker.snapshot();
            let restored = ComponentTracker::from_snapshot(snapshot.clone()).unwrap();
            prop_assert_eq!(&restored, &tracker);
            prop_assert_eq!(restored.snapshot(), snapshot);
        }

        // Neighbor lists are symmetric and reference only tracked cells.
        for id in 1..=n {
            let cell = CellId(id);
            prop_assert!(tracker.component_of(cell).is_some());
            for neighbor in tracker.neighbors_of(cell) {
                prop_assert_eq!(tracker.component_of(neighbor), tracker.component_of(cell));
                prop_assert!(tracker.neighbors_of(neighbor).contains(&cell));
            }
        }
        prop_assert_eq!(tracker.edge_count(), tracker.snapshot().edges.len());
    }
}

fn compare_ordered_removals(initial: &ComponentTracker, order: &[CellId]) {
    let mut reference = initial.clone();
    for &id in order {
        reference.remove_cell(id);
        reference.resolve_removals(Tick(30));
    }
    let mut actual = initial.clone();
    actual.remove_cells_in_order(order, Tick(30));
    assert_eq!(actual, reference, "initial {initial:?}, removals {order:?}");
}

#[test]
fn ordered_removals_match_all_four_cell_graphs_and_deletion_prefixes() {
    let edges = [(1, 2), (1, 3), (1, 4), (2, 3), (2, 4), (3, 4)];
    for mask in 0..(1 << edges.len()) {
        let mut tracker = ComponentTracker::new();
        for id in 1..=4 {
            tracker.add_cell(CellId(id), Tick(id));
        }
        for (bit, (a, b)) in edges.iter().copied().enumerate() {
            if mask & (1 << bit) != 0 {
                tracker.add_bond(CellId(a), CellId(b), Tick(5));
            }
        }
        fn prefixes(tracker: &ComponentTracker, order: &mut Vec<CellId>) {
            compare_ordered_removals(tracker, order);
            for id in (1..=4).map(CellId) {
                if !order.contains(&id) {
                    order.push(id);
                    prefixes(tracker, order);
                    order.pop();
                }
            }
        }
        prefixes(&tracker, &mut Vec::new());
    }
}

#[test]
fn ordered_removals_allocate_transient_ids_across_interleaved_components() {
    let mut tracker = ComponentTracker::new();
    for first in [1, 8] {
        for id in first..first + 6 {
            tracker.add_bond(CellId(id), CellId(id + 1), Tick(2));
        }
    }
    let order = [4, 11, 6, 9, 7, 5, 10, 2, 1, 3].map(CellId);
    for n in 0..=order.len() {
        compare_ordered_removals(&tracker, &order[..n]);
    }
}

/// Regression (VIT-100 finding): snapshotting a tracker right after a bond
/// split must roundtrip even though the new fragment lists the still-live kept
/// `OrganismId` in `predecessors`.
#[test]
fn component_tracker_snapshot_after_split_roundtrips() {
    let mut tracker = ComponentTracker::new();
    for (a, b) in [(1, 2), (2, 3), (3, 4)] {
        tracker.add_bond(CellId(a), CellId(b), Tick(1));
    }
    tracker.remove_bond(CellId(2), CellId(3));
    let events = tracker.resolve_removals(Tick(2));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, vitagene_morphogenesis::ComponentEvent::Split { .. }))
    );
    let snapshot = tracker.snapshot();
    assert!(snapshot.components.iter().any(|component| {
        component
            .predecessors
            .contains(&vitagene_core::OrganismId(1))
    }));
    let restored =
        ComponentTracker::from_snapshot(snapshot.clone()).expect("split snapshot must roundtrip");
    assert_eq!(restored, tracker);
    assert_eq!(restored.snapshot(), snapshot);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn division_planning_is_deterministic_with_room(
        x in 0i32..=1_048_000,
        y in 0i32..=1_048_000,
        direction in 0u8..=255,
    ) {
        let world = World::new(WorldConfig::new(16, 16, Fx::ONE)).unwrap();
        let config = MorphogenesisConfig::default();
        let parent = PhysicsBody::new(
            CellId(1),
            Vec2::new(Fx::from_raw(x), Fx::from_raw(y)),
            Fx::ONE,
            Fx::from_int(12),
        );
        let bodies = [parent];
        let first = plan_division_spawn(
            &world,
            &bodies,
            CellId(1),
            Fx::ONE,
            Fx::ONE,
            Some(direction),
            &config,
        )
        .unwrap();
        let second = plan_division_spawn(
            &world,
            &bodies,
            CellId(1),
            Fx::ONE,
            Fx::ONE,
            Some(direction),
            &config,
        )
        .unwrap();
        prop_assert_eq!(first, second);
        match first {
            DivisionPlacement::Ready { position, direction_index } => {
                prop_assert!(direction_index < 16);
                prop_assert_ne!(position, Vec2::new(Fx::from_raw(x), Fx::from_raw(y)));
                let extent = world.world_size();
                prop_assert!(position.x.raw() >= 0 && position.x.raw() < extent.x.raw());
                prop_assert!(position.y.raw() >= 0 && position.y.raw() < extent.y.raw());
            }
            DivisionPlacement::NoSpace => {
                return Err(TestCaseError::fail("open torus must have room to divide"));
            }
        }
        prop_assert_eq!(DIVISION_DIRECTIONS.len(), 16);
        prop_assert_eq!(division_direction(direction), division_direction(direction % 16));
    }
}
