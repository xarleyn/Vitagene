//! The largest raw value is a valid exhausted cursor, never an assignable ID.

use vitagene_core::{CellId, OrganismId, Tick};
use vitagene_morphogenesis::{ComponentTracker, MorphogenesisError};

fn star(next: u64) -> ComponentTracker {
    let mut tracker = ComponentTracker::new();
    for leaf in 2..=4 {
        tracker
            .try_add_bond(CellId(1), CellId(leaf), Tick::ZERO)
            .unwrap();
    }
    tracker.try_add_cell(CellId(5), Tick::ZERO).unwrap();
    let mut snapshot = tracker.snapshot();
    snapshot.next_organism_id = next;
    ComponentTracker::from_snapshot(snapshot).unwrap()
}

fn assert_exhausted<T>(
    tracker: &mut ComponentTracker,
    op: impl FnOnce(&mut ComponentTracker) -> Result<T, MorphogenesisError>,
) {
    let before = tracker.clone();
    assert!(matches!(
        op(tracker),
        Err(MorphogenesisError::OrganismIdExhausted)
    ));
    assert_eq!(*tracker, before);
}

#[test]
fn split_checks_the_exact_number_of_ids_and_roundtrips_the_exhausted_cursor() {
    let tick = Tick(7);
    for next in [u64::MAX, u64::MAX - 1] {
        let mut tracker = star(next);
        assert_eq!(
            tracker.ensure_cell_removal_capacity(CellId(1), tick),
            Err(MorphogenesisError::OrganismIdExhausted)
        );
        for order in [&[1, 5][..], &[5, 1], &[1, 3, 4, 5]] {
            let ids: Vec<_> = order.iter().copied().map(CellId).collect();
            assert_exhausted(&mut tracker, |t| t.try_remove_cells_in_order(&ids, tick));
        }
        assert_exhausted(&mut tracker, |t| {
            t.try_remove_cells_batch(&[CellId(1), CellId(5)], tick)
        });
        assert_exhausted(&mut tracker, |t| {
            t.try_remove_bonds_batch(&[(CellId(1), CellId(2)), (CellId(1), CellId(3))], tick)
        });
    }
    let mut tracker = star(u64::MAX - 2);
    tracker
        .ensure_cell_removal_capacity(CellId(1), tick)
        .unwrap();
    tracker
        .try_remove_cells_in_order(&[CellId(1), CellId(5)], tick)
        .unwrap();
    assert_eq!(tracker.component_count(), 3);
    assert_eq!(tracker.cell_count(), 3);
    for (cell, owner) in [(2, 1), (3, u64::MAX - 2), (4, u64::MAX - 1)] {
        assert_eq!(tracker.component_of(CellId(cell)), Some(OrganismId(owner)));
        assert_eq!(
            tracker.cells_of(OrganismId(owner)),
            Some(&[CellId(cell)][..])
        );
    }
    assert_eq!(tracker.next_organism_id_raw(), u64::MAX);
    assert_eq!(
        ComponentTracker::from_snapshot(tracker.snapshot()).unwrap(),
        tracker
    );
}

#[test]
fn exhausted_cursor_allows_operations_that_need_no_new_ids() {
    let mut tracker = star(u64::MAX);
    tracker
        .ensure_cell_removal_capacity(CellId(2), Tick(1))
        .unwrap();
    assert!(tracker.ensure_organism_capacity(0).is_ok());
    assert!(tracker.try_add_cell(CellId(1), Tick(1)).unwrap().is_empty());
    assert!(
        tracker
            .try_add_bond(CellId(6), CellId(6), Tick(1))
            .unwrap()
            .is_empty()
    );
    tracker.try_add_bond(CellId(3), CellId(4), Tick(1)).unwrap();
    tracker
        .ensure_cell_removal_capacity(CellId(4), Tick(1))
        .unwrap();
    tracker
        .try_remove_bonds_batch(&[(CellId(1), CellId(3))], Tick(2))
        .unwrap();
    tracker
        .try_remove_cells_in_order(&[CellId(5), CellId(2)], Tick(3))
        .unwrap();
    assert_eq!(tracker.component_count(), 1);
    assert_eq!(tracker.next_organism_id_raw(), u64::MAX);
    assert_eq!(
        ComponentTracker::from_snapshot(tracker.snapshot()).unwrap(),
        tracker
    );
    assert_exhausted(&mut tracker, |t| t.try_add_cell(CellId(6), Tick(4)));
    assert_exhausted(&mut tracker, |t| {
        t.try_add_bond(CellId(1), CellId(6), Tick(4))
    });
}

#[test]
fn pending_splits_and_unknown_bond_endpoints_share_one_checked_budget() {
    let mut tracker = star(u64::MAX - 1);
    assert_exhausted(&mut tracker, |t| {
        t.try_add_bond(CellId(6), CellId(7), Tick(1))
    });
    assert!(tracker.remove_bond(CellId(1), CellId(2)));
    assert_exhausted(&mut tracker, |t| {
        t.try_add_bond(CellId(1), CellId(6), Tick(1))
    });
    assert!(tracker.has_pending_removals());
    tracker.try_resolve_removals(Tick(1)).unwrap();
    assert_eq!(tracker.next_organism_id_raw(), u64::MAX);
    assert!(tracker.remove_bond(CellId(1), CellId(3)));
    assert_exhausted(&mut tracker, |t| t.try_resolve_removals(Tick(2)));
    assert!(tracker.has_pending_removals());
}

#[test]
fn legacy_infallible_entry_point_fails_before_mutating_the_tracker() {
    let mut original = star(u64::MAX - 1);
    let before = original.clone();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        original.remove_cells_in_order(&[CellId(5), CellId(1)], Tick(1));
    }));
    assert!(result.is_err());
    assert_eq!(original, before);
}
