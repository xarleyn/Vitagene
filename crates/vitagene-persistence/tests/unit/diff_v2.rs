use super::*;
use vitagene_protocol::snapshot_v2::{BondPageV2, BondStateV2};

use crate::diff::{DiffChangeKind, DiffCollection, DiffKey, DiffOptions};

fn bond(bond_id: u64, stiffness_raw: i32) -> BondStateV2 {
    BondStateV2 {
        bond_id,
        cell_a: 1,
        cell_b: 2,
        slot_a: 0,
        slot_b: 0,
        rest_length_raw: 65_536,
        stiffness_raw,
        damping_raw: 500,
        strain_ticks: 0,
    }
}

fn collection(diffs: &[CollectionDiff], collection: DiffCollection) -> &CollectionDiff {
    diffs
        .iter()
        .find(|diff| diff.collection == collection)
        .unwrap()
}

#[test]
fn v2_bond_changes_and_allocator_metadata_are_precise() {
    let mut left = WorldSnapshotV2::fixture_v2();
    left.bonds = BondPageV2 {
        next_bond_id: 2,
        bonds: vec![bond(1, 100)],
    };

    let mut changed = left.clone();
    changed.bonds.bonds[0].stiffness_raw = 200;
    let diffs = diff_v2(&left, &changed, DiffOptions::default());
    let bonds = collection(&diffs, DiffCollection::Bonds);
    assert!(bonds.changed);
    assert_eq!((bonds.added, bonds.removed, bonds.modified), (0, 0, 1));
    assert!(bonds.metadata.is_empty());
    assert_eq!(bonds.entries[0].key, DiffKey::Bond(1));
    let fields: Vec<&str> = bonds.entries[0]
        .fields
        .iter()
        .map(|field| field.field.as_str())
        .collect();
    assert_eq!(fields, vec!["stiffness_raw"]);

    let mut allocator = left.clone();
    allocator.bonds.next_bond_id = 9;
    let diffs = diff_v2(&left, &allocator, DiffOptions::default());
    let bonds = collection(&diffs, DiffCollection::Bonds);
    assert!(bonds.changed);
    assert_eq!((bonds.added, bonds.removed, bonds.modified), (0, 0, 0));
    assert!(bonds.entries.is_empty());
    assert_eq!(bonds.metadata.len(), 1);
    assert_eq!(bonds.metadata[0].field, "next_bond_id");

    let mut added = left.clone();
    added.bonds.next_bond_id = 3;
    added.bonds.bonds.push(bond(2, 100));
    let diffs = diff_v2(&left, &added, DiffOptions::default());
    let bonds = collection(&diffs, DiffCollection::Bonds);
    assert_eq!((bonds.added, bonds.removed, bonds.modified), (1, 0, 0));
    assert_eq!(bonds.entries[0].key, DiffKey::Bond(2));
    assert_eq!(bonds.entries[0].change, DiffChangeKind::Added);
    assert_eq!(bonds.metadata[0].field, "next_bond_id");
    assert!(!collection(&diffs, DiffCollection::Cells).changed);
}
