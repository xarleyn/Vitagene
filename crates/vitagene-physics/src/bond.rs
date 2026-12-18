//! Deterministic bond storage with per-cell slot allocation.

use std::collections::BTreeMap;

use vitagene_core::{BondId, CellId, Fx, Tick};

use crate::config::MAX_BOND_SLOTS;

/// Reason a bond stopped existing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BondBreakCause {
    /// One-sided voluntary `DETACH` (or explicit script command).
    Voluntary,
    /// Distance exceeded `overstrain_ratio * rest_length` for the configured
    /// number of consecutive ticks.
    Overstrain,
    /// Distance exceeded `rupture_ratio * rest_length` immediately.
    Rupture,
    /// A side could not pay bond upkeep.
    Energy,
    /// An endpoint died or disappeared.
    Death,
    /// Explicit scenario intervention.
    Intervention,
}

/// Event emitted when a bond is removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BondRuptureEvent {
    /// Tick at which the rupture occurred.
    pub tick: Tick,
    /// Identifier of the removed bond.
    pub bond_id: BondId,
    /// Canonical endpoint (`cell_a < cell_b`).
    pub cell_a: CellId,
    /// Canonical endpoint (`cell_a < cell_b`).
    pub cell_b: CellId,
    /// Why the bond broke.
    pub cause: BondBreakCause,
    /// Accumulated strain ticks at rupture.
    pub strain_ticks: u32,
}

/// Mechanical intercellular bond.
///
/// Endpoints are stored canonically (`cell_a < cell_b`). `slot_a` and `slot_b`
/// are per-cell slot indices in `0..MAX_BOND_SLOTS`. Transport/signal queues
/// are deliberately not part of the physics bond (deferred to signaling).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bond {
    /// Stable bond identifier.
    pub bond_id: BondId,
    /// Lower-id endpoint.
    pub cell_a: CellId,
    /// Higher-id endpoint.
    pub cell_b: CellId,
    /// Slot on `cell_a`.
    pub slot_a: u8,
    /// Slot on `cell_b`.
    pub slot_b: u8,
    /// Rest length (`r_a + r_b` at formation; not auto-updated on radius
    /// change, callers may refresh it explicitly).
    pub rest_length: Fx,
    /// Spring stiffness along the center line.
    pub stiffness: Fx,
    /// Damping along the center line.
    pub damping: Fx,
    /// Consecutive ticks above the overstrain threshold.
    pub strain_ticks: u32,
}

impl Bond {
    /// Returns the other endpoint if `cell` is an endpoint.
    pub fn other(&self, cell: CellId) -> Option<CellId> {
        if cell == self.cell_a {
            Some(self.cell_b)
        } else if cell == self.cell_b {
            Some(self.cell_a)
        } else {
            None
        }
    }

    /// Returns `true` if `cell` is an endpoint.
    pub fn contains(&self, cell: CellId) -> bool {
        cell == self.cell_a || cell == self.cell_b
    }
}

/// Canonicalizes an unordered endpoint pair to `(min, max)`.
pub const fn canonical_pair(a: CellId, b: CellId) -> (CellId, CellId) {
    if a.raw() <= b.raw() { (a, b) } else { (b, a) }
}

/// Errors from bond storage operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BondStoreError {
    #[error("bond endpoints must be distinct")]
    SelfBond,
    #[error("bond endpoints must be canonical with cell_a < cell_b, got {cell_a} and {cell_b}")]
    NonCanonicalPair {
        /// Supplied `cell_a`.
        cell_a: CellId,
        /// Supplied `cell_b`.
        cell_b: CellId,
    },
    #[error("bond slot {slot} is outside 0..{max}")]
    SlotOutOfRange {
        /// Invalid slot index.
        slot: u8,
        /// Maximum slot count.
        max: u8,
    },
    #[error("bond slot {slot} on cell {cell} is already occupied")]
    SlotOccupied {
        /// Cell owning the slot.
        cell: CellId,
        /// Occupied slot.
        slot: u8,
    },
    #[error("bond id {0} already exists")]
    DuplicateBondId(BondId),
    #[error("bond between {cell_a} and {cell_b} already exists")]
    DuplicatePair {
        /// Lower endpoint.
        cell_a: CellId,
        /// Higher endpoint.
        cell_b: CellId,
    },
    #[error("bond id {0} does not exist")]
    UnknownBond(BondId),
    #[error("bond rest length must be positive")]
    InvalidRestLength,
    #[error("bond stiffness and damping must be non-negative")]
    InvalidBondMechanics,
    #[error("bond store invariant violated: {0}")]
    Invariant(&'static str),
}

/// Deterministic store of active bonds keyed by `BondId` with a canonical
/// pair index and per-cell slot tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BondStore {
    bonds: BTreeMap<BondId, Bond>,
    pair_index: BTreeMap<(CellId, CellId), BondId>,
    slots: BTreeMap<CellId, [Option<BondId>; MAX_BOND_SLOTS]>,
    next_bond_id: u64,
}

impl Default for BondStore {
    fn default() -> Self {
        Self::new()
    }
}

impl BondStore {
    /// Creates an empty store; allocated IDs start at `BondId(1)`.
    pub fn new() -> Self {
        Self {
            bonds: BTreeMap::new(),
            pair_index: BTreeMap::new(),
            slots: BTreeMap::new(),
            next_bond_id: 1,
        }
    }

    /// Number of active bonds.
    pub fn len(&self) -> usize {
        self.bonds.len()
    }

    /// Returns `true` if no bonds exist.
    pub fn is_empty(&self) -> bool {
        self.bonds.is_empty()
    }

    /// Next raw bond-id counter used by [`BondStore::allocate_bond_id`].
    pub fn next_bond_id_raw(&self) -> u64 {
        self.next_bond_id
    }

    /// Restores the allocator floor, never moving it below `max_id + 1`.
    pub fn set_next_bond_id_raw(&mut self, next: u64) {
        let floor = self
            .bonds
            .keys()
            .next_back()
            .map(|id| id.raw().saturating_add(1))
            .unwrap_or(1);
        self.next_bond_id = next.max(floor).max(1);
    }

    /// Allocates the next stable bond identifier (skipping any manually
    /// inserted IDs).
    pub fn allocate_bond_id(&mut self) -> BondId {
        let mut raw = self.next_bond_id.max(1);
        while self.bonds.contains_key(&BondId(raw)) {
            raw = raw.saturating_add(1);
        }
        self.next_bond_id = raw.saturating_add(1);
        BondId(raw)
    }

    /// Looks up a bond by ID.
    pub fn get(&self, bond_id: BondId) -> Option<&Bond> {
        self.bonds.get(&bond_id)
    }

    /// Mutable lookup of a bond by ID.
    pub fn get_mut(&mut self, bond_id: BondId) -> Option<&mut Bond> {
        self.bonds.get_mut(&bond_id)
    }

    /// Iterates bonds in ascending `BondId` order.
    pub fn iter(&self) -> impl Iterator<Item = (BondId, &Bond)> {
        self.bonds.iter().map(|(&id, bond)| (id, bond))
    }

    /// Iterates bonds in ascending `BondId` order.
    pub fn bonds(&self) -> impl Iterator<Item = &Bond> {
        self.bonds.values()
    }

    /// Returns the bond ID between `a` and `b` in either endpoint order.
    pub fn bond_between(&self, a: CellId, b: CellId) -> Option<BondId> {
        if a == b {
            return None;
        }
        let pair = canonical_pair(a, b);
        self.pair_index.get(&pair).copied()
    }

    /// Returns `true` if `a` and `b` are bonded.
    pub fn has_bond(&self, a: CellId, b: CellId) -> bool {
        self.bond_between(a, b).is_some()
    }

    /// Per-cell slot table (all `None` when the cell has no bonds).
    pub fn slots(&self, cell: CellId) -> [Option<BondId>; MAX_BOND_SLOTS] {
        self.slots
            .get(&cell)
            .copied()
            .unwrap_or([None; MAX_BOND_SLOTS])
    }

    /// Returns the bond ID occupying `slot` on `cell`, if any.
    pub fn slot_bond(&self, cell: CellId, slot: u8) -> Option<BondId> {
        let index = slot as usize;
        if index >= MAX_BOND_SLOTS {
            return None;
        }
        self.slots.get(&cell).and_then(|table| table[index])
    }

    /// Number of occupied slots on `cell`.
    pub fn cell_bond_count(&self, cell: CellId) -> usize {
        self.slots
            .get(&cell)
            .map(|table| table.iter().filter(|entry| entry.is_some()).count())
            .unwrap_or(0)
    }

    /// Finds the lowest free slot index in `0..max_slots` for `cell`.
    pub fn find_free_slot(&self, cell: CellId, max_slots: u8) -> Option<u8> {
        let limit = (max_slots as usize).min(MAX_BOND_SLOTS);
        let table = self.slots.get(&cell);
        for index in 0..limit {
            let occupied = table.is_some_and(|table| table[index].is_some());
            if !occupied {
                return Some(index as u8);
            }
        }
        None
    }

    /// Alias for [`BondStore::find_free_slot`] used by morphogenesis.
    pub fn allocate_slot(&self, cell: CellId, max_slots: u8) -> Option<u8> {
        self.find_free_slot(cell, max_slots)
    }

    /// Inserts a bond after validating endpoints, slots, uniqueness and
    /// mechanics. Fails on duplicate pair/id or occupied slots without
    /// modifying the store.
    pub fn insert(&mut self, bond: Bond) -> Result<(), BondStoreError> {
        if bond.cell_a == bond.cell_b {
            return Err(BondStoreError::SelfBond);
        }
        if bond.cell_a > bond.cell_b {
            return Err(BondStoreError::NonCanonicalPair {
                cell_a: bond.cell_a,
                cell_b: bond.cell_b,
            });
        }
        if bond.rest_length <= Fx::ZERO {
            return Err(BondStoreError::InvalidRestLength);
        }
        if bond.stiffness < Fx::ZERO || bond.damping < Fx::ZERO {
            return Err(BondStoreError::InvalidBondMechanics);
        }
        if bond.slot_a as usize >= MAX_BOND_SLOTS {
            return Err(BondStoreError::SlotOutOfRange {
                slot: bond.slot_a,
                max: MAX_BOND_SLOTS as u8,
            });
        }
        if bond.slot_b as usize >= MAX_BOND_SLOTS {
            return Err(BondStoreError::SlotOutOfRange {
                slot: bond.slot_b,
                max: MAX_BOND_SLOTS as u8,
            });
        }
        if self.bonds.contains_key(&bond.bond_id) {
            return Err(BondStoreError::DuplicateBondId(bond.bond_id));
        }
        let pair = (bond.cell_a, bond.cell_b);
        if self.pair_index.contains_key(&pair) {
            return Err(BondStoreError::DuplicatePair {
                cell_a: bond.cell_a,
                cell_b: bond.cell_b,
            });
        }
        if self.slot_bond(bond.cell_a, bond.slot_a).is_some() {
            return Err(BondStoreError::SlotOccupied {
                cell: bond.cell_a,
                slot: bond.slot_a,
            });
        }
        if self.slot_bond(bond.cell_b, bond.slot_b).is_some() {
            return Err(BondStoreError::SlotOccupied {
                cell: bond.cell_b,
                slot: bond.slot_b,
            });
        }
        self.pair_index.insert(pair, bond.bond_id);
        self.slots
            .entry(bond.cell_a)
            .or_insert([None; MAX_BOND_SLOTS])[bond.slot_a as usize] = Some(bond.bond_id);
        self.slots
            .entry(bond.cell_b)
            .or_insert([None; MAX_BOND_SLOTS])[bond.slot_b as usize] = Some(bond.bond_id);
        self.bonds.insert(bond.bond_id, bond);
        if bond.bond_id.raw() >= self.next_bond_id {
            self.next_bond_id = bond.bond_id.raw().saturating_add(1);
        }
        Ok(())
    }

    /// Removes a bond by ID, freeing endpoints slots and the pair entry.
    pub fn remove(&mut self, bond_id: BondId) -> Option<Bond> {
        let bond = self.bonds.remove(&bond_id)?;
        let pair = (bond.cell_a, bond.cell_b);
        if self.pair_index.get(&pair) == Some(&bond_id) {
            self.pair_index.remove(&pair);
        }
        self.clear_slot(bond.cell_a, bond.slot_a);
        self.clear_slot(bond.cell_b, bond.slot_b);
        Some(bond)
    }

    /// Removes the bond between `a` and `b`, if present.
    pub fn remove_between(&mut self, a: CellId, b: CellId) -> Option<Bond> {
        let id = self.bond_between(a, b)?;
        self.remove(id)
    }

    /// Removes all bonds.
    pub fn clear(&mut self) {
        self.bonds.clear();
        self.pair_index.clear();
        self.slots.clear();
    }

    /// Returns sorted unique neighbors of `cell` over active bonds (iterating
    /// only the cell's slot table, at most [`MAX_BOND_SLOTS`] entries).
    pub fn neighbors_sorted(&self, cell: CellId) -> Vec<CellId> {
        let mut neighbors: Vec<CellId> = self
            .bond_ids_for_cell_sorted(cell)
            .into_iter()
            .filter_map(|id| self.bonds.get(&id).and_then(|bond| bond.other(cell)))
            .collect();
        neighbors.sort_unstable();
        neighbors.dedup();
        neighbors
    }

    /// Returns bond IDs incident to `cell` sorted by `BondId`, collected from
    /// the cell's slot table.
    pub fn bond_ids_for_cell_sorted(&self, cell: CellId) -> Vec<BondId> {
        let mut ids: Vec<BondId> = self
            .slots
            .get(&cell)
            .map(|table| table.iter().flatten().copied().collect())
            .unwrap_or_default();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// Validates internal consistency and configured per-cell slot limit.
    pub fn validate(&self, max_bonds_per_cell: u8) -> Result<(), BondStoreError> {
        let limit = (max_bonds_per_cell as usize).min(MAX_BOND_SLOTS);
        if self.pair_index.len() != self.bonds.len() {
            return Err(BondStoreError::Invariant("pair index length mismatch"));
        }
        let mut seen_slots: BTreeMap<CellId, [Option<BondId>; MAX_BOND_SLOTS]> = BTreeMap::new();
        for (&id, bond) in &self.bonds {
            if bond.bond_id != id {
                return Err(BondStoreError::Invariant("bond id key mismatch"));
            }
            if bond.cell_a >= bond.cell_b {
                return Err(BondStoreError::Invariant("non-canonical endpoints"));
            }
            let pair = (bond.cell_a, bond.cell_b);
            if self.pair_index.get(&pair) != Some(&id) {
                return Err(BondStoreError::Invariant("pair index entry mismatch"));
            }
            let slot_a = bond.slot_a as usize;
            let slot_b = bond.slot_b as usize;
            if slot_a >= MAX_BOND_SLOTS || slot_b >= MAX_BOND_SLOTS {
                return Err(BondStoreError::Invariant("slot out of range"));
            }
            let entry_a = seen_slots
                .entry(bond.cell_a)
                .or_insert([None; MAX_BOND_SLOTS]);
            if entry_a[slot_a].replace(id).is_some() {
                return Err(BondStoreError::Invariant("duplicate slot_a"));
            }
            let entry_b = seen_slots
                .entry(bond.cell_b)
                .or_insert([None; MAX_BOND_SLOTS]);
            if entry_b[slot_b].replace(id).is_some() {
                return Err(BondStoreError::Invariant("duplicate slot_b"));
            }
        }
        if self.slots.len() != seen_slots.len() {
            // Cells with all-free slot tables may be absent from `slots`.
            for (&cell, table) in &seen_slots {
                if self.slots.get(&cell) != Some(table) {
                    return Err(BondStoreError::Invariant("slot table mismatch"));
                }
            }
        }
        for (&cell, table) in &self.slots {
            let expected = seen_slots
                .get(&cell)
                .copied()
                .unwrap_or([None; MAX_BOND_SLOTS]);
            if *table != expected {
                return Err(BondStoreError::Invariant("slot table mismatch"));
            }
            let count = table.iter().filter(|entry| entry.is_some()).count();
            if count > limit {
                return Err(BondStoreError::Invariant("per-cell bond limit exceeded"));
            }
        }
        if let Some(max_id) = self.bonds.keys().next_back()
            && self.next_bond_id <= max_id.raw()
        {
            return Err(BondStoreError::Invariant("allocator would collide"));
        }
        Ok(())
    }

    fn clear_slot(&mut self, cell: CellId, slot: u8) {
        let index = slot as usize;
        if index >= MAX_BOND_SLOTS {
            return;
        }
        let remove_cell = if let Some(table) = self.slots.get_mut(&cell) {
            table[index] = None;
            table.iter().all(Option::is_none)
        } else {
            false
        };
        if remove_cell {
            self.slots.remove(&cell);
        }
    }
}
