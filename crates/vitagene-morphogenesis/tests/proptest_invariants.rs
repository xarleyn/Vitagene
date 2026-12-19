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
            let live_ids: BTreeSet<vitagene_core::OrganismId> =
                tracker.component_ids().into_iter().collect();
            let has_live_predecessor = snapshot
                .components
                .iter()
                .any(|component| component.predecessors.iter().any(|p| live_ids.contains(p)));
            if !has_live_predecessor {
                let restored = ComponentTracker::from_snapshot(snapshot.clone()).unwrap();
                prop_assert_eq!(&restored, &tracker);
                prop_assert_eq!(restored.snapshot(), snapshot);
            } else {
                // Known VIT-100 finding: a split fragment records the kept old
                // OrganismId as a predecessor while that component is still
                // live, and `from_snapshot` rejects live predecessors. Keep
                // exercising the partition invariants; the dedicated test
                // below pins the current rejection until it is fixed.
                prop_assert!(ComponentTracker::from_snapshot(snapshot).is_err());
            }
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

/// Known VIT-100 finding (no src edits in this card): snapshotting a tracker
/// right after a bond split cannot be restored because the new fragment lists
/// the still-live kept `OrganismId` in `predecessors`, which
/// `ComponentTracker::from_snapshot` rejects with "predecessor is still a live
/// component". This regression test documents the reproducer; update it to
/// expect `Ok` once the morphogenesis snapshot rule is fixed.
#[test]
fn component_tracker_snapshot_after_split_reproducer() {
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
    let error = ComponentTracker::from_snapshot(snapshot)
        .expect_err("current behavior: split snapshot is rejected");
    assert!(
        format!("{error}").contains("predecessor is still a live component"),
        "unexpected error: {error}"
    );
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
