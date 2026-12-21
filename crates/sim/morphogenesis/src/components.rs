//! Deterministic connected-component tracker with stable `OrganismId`s.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use vitagene_analytics::MulticellularObservation;
use vitagene_core::{CellId, Fx, OrganismId, Tick};
use vitagene_physics::canonical_pair;

use crate::attach::MorphogenesisError;

mod ordered_removal;

/// Snapshot of one live connected component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganismComponent {
    /// Stable organism identifier.
    pub id: OrganismId,
    /// Live cells in ascending `CellId` order.
    pub cells: Vec<CellId>,
    /// Tick at which this organism ID was created (preserved across merge/split
    /// for the surviving ID).
    pub creation_tick: Tick,
    /// Sorted unique historical organism IDs absorbed by merges or split into
    /// this newly allocated component.
    pub predecessors: Vec<OrganismId>,
}

impl OrganismComponent {
    /// Number of cells in this component.
    pub fn cell_count(&self) -> u32 {
        self.cells.len().min(u32::MAX as usize) as u32
    }

    /// Returns `true` if `cell` belongs to this component.
    pub fn contains(&self, cell: CellId) -> bool {
        self.cells.binary_search(&cell).is_ok()
    }

    /// Builds an analytics observation for this connected component.
    pub fn to_observation(
        &self,
        tick: Tick,
        reproduced_multicellular: bool,
    ) -> MulticellularObservation {
        MulticellularObservation {
            tick,
            organism_id: self.id,
            cell_count: self.cell_count(),
            connected: true,
            reproduced_multicellular,
        }
    }
}

/// One fragment reported by a split event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentFragment {
    /// Organism ID assigned to the fragment (old ID for `is_new == false`).
    pub organism_id: OrganismId,
    /// Cells in ascending `CellId` order.
    pub cells: Vec<CellId>,
    /// `true` if the fragment received a newly allocated organism ID.
    pub is_new: bool,
}

/// Deterministic component topology events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComponentEvent {
    /// A previously unknown cell was registered as a singleton component.
    Created {
        /// Event tick.
        tick: Tick,
        /// Newly allocated organism ID.
        organism_id: OrganismId,
        /// Newly registered cell.
        cell: CellId,
    },
    /// Two components were joined by a bond; `kept` survives and `absorbed`
    /// becomes a historical predecessor.
    Merged {
        /// Event tick.
        tick: Tick,
        /// Surviving organism ID.
        kept: OrganismId,
        /// Absorbed organism ID.
        absorbed: OrganismId,
        /// Cells of the merged component after merging (sorted).
        cells: Vec<CellId>,
    },
    /// A component fragmented after removals.
    Split {
        /// Event tick.
        tick: Tick,
        /// Organism ID of the source component (kept by the largest fragment).
        source: OrganismId,
        /// Old-ID fragment first, then new fragments in allocated ID order.
        fragments: Vec<ComponentFragment>,
    },
    /// A component lost its last cell.
    Extinct {
        /// Event tick.
        tick: Tick,
        /// Organism ID that ceased to exist.
        organism_id: OrganismId,
    },
}

/// Serializable snapshot of tracker state.
///
/// Contains live components (IDs, cells, creation ticks, predecessors), the
/// stable `OrganismId` allocator, and the undirected cell graph edges so
/// future splits/merges behave identically after restore.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComponentTrackerSnapshot {
    /// Next raw `OrganismId` value, or `u64::MAX` if exhausted.
    pub next_organism_id: u64,
    /// Live components sorted by ID.
    pub components: Vec<OrganismComponent>,
    /// Undirected edges as canonical `(min, max)` pairs, sorted unique.
    pub edges: Vec<(CellId, CellId)>,
}

/// Connected-component tracker over bonds.
///
/// Edge additions are resolved incrementally with union; edge/cell removals
/// mark affected components dirty and are recomputed deterministically in
/// [`ComponentTracker::resolve_removals`] (BFS visiting neighbors in sorted
/// `CellId` order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentTracker {
    next_organism_id: u64,
    components: BTreeMap<OrganismId, OrganismComponent>,
    cell_to_component: BTreeMap<CellId, OrganismId>,
    adjacency: BTreeMap<CellId, BTreeSet<CellId>>,
    dirty_components: BTreeSet<OrganismId>,
}

impl Default for ComponentTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl ComponentTracker {
    /// Creates an empty tracker; allocated IDs start at `OrganismId(1)`.
    pub fn new() -> Self {
        Self {
            next_organism_id: 1,
            components: BTreeMap::new(),
            cell_to_component: BTreeMap::new(),
            adjacency: BTreeMap::new(),
            dirty_components: BTreeSet::new(),
        }
    }

    /// Next raw organism ID, or `u64::MAX` if exhausted.
    pub fn next_organism_id_raw(&self) -> u64 {
        self.next_organism_id
    }

    /// Check a budget without consuming IDs. The next value must still fit
    /// after allocation and exceed every issued ID, even after restore.
    pub fn ensure_organism_capacity(&self, count: u64) -> Result<(), MorphogenesisError> {
        self.next_organism_id
            .checked_add(count)
            .map(|_| ())
            .ok_or(MorphogenesisError::OrganismIdExhausted)
    }

    /// Preflight one removal before the caller updates non-graph state.
    /// A clean component splits into at most one fragment per neighbor and
    /// the first fragment retains its ID. Cycles can reduce the actual cost.
    pub fn ensure_cell_removal_capacity(
        &self,
        cell: CellId,
        tick: Tick,
    ) -> Result<(), MorphogenesisError> {
        if self
            .ensure_organism_capacity(self.cell_count() as u64)
            .is_ok()
        {
            return Ok(());
        }
        if !self.has_pending_removals() {
            let neighbors = self.adjacency.get(&cell).map_or(0, BTreeSet::len);
            if self
                .ensure_organism_capacity(neighbors.saturating_sub(1) as u64)
                .is_ok()
            {
                return Ok(());
            }
        }
        let mut staged = self.clone();
        staged.remove_cell(cell);
        staged.resolve_removals_in_place(tick)?;
        Ok(())
    }

    /// Number of live tracked cells.
    pub fn cell_count(&self) -> usize {
        self.cell_to_component.len()
    }

    /// Number of live components.
    pub fn component_count(&self) -> usize {
        self.components.len()
    }

    /// Returns `true` if no cells/components are tracked.
    pub fn is_empty(&self) -> bool {
        self.cell_to_component.is_empty()
    }

    /// Live edges count (undirected edges counted once).
    pub fn edge_count(&self) -> usize {
        self.edges().count()
    }

    /// Iterates undirected edges once in ascending (smaller ID, larger ID) order.
    pub fn edges(&self) -> impl Iterator<Item = (CellId, CellId)> {
        // Both the adjacency map and its neighbor sets are ordered and unique.
        self.adjacency.iter().flat_map(|(&cell, neighbors)| {
            neighbors
                .iter()
                .copied()
                .filter(move |&neighbor| cell < neighbor)
                .map(move |neighbor| (cell, neighbor))
        })
    }

    /// Returns `true` if removals are pending resolution.
    pub fn has_pending_removals(&self) -> bool {
        !self.dirty_components.is_empty()
    }

    /// Returns the component ID currently owning `cell`.
    pub fn component_of(&self, cell: CellId) -> Option<OrganismId> {
        self.cell_to_component.get(&cell).copied()
    }

    /// Looks up a live component by ID.
    pub fn component(&self, organism_id: OrganismId) -> Option<&OrganismComponent> {
        self.components.get(&organism_id)
    }

    /// Iterates live components in ascending `OrganismId` order.
    pub fn components(&self) -> impl Iterator<Item = &OrganismComponent> {
        self.components.values()
    }

    /// Returns all live component IDs sorted ascending.
    pub fn component_ids(&self) -> Vec<OrganismId> {
        self.components.keys().copied().collect()
    }

    /// Number of cells in a component, if it exists.
    pub fn component_size(&self, organism_id: OrganismId) -> Option<usize> {
        self.components
            .get(&organism_id)
            .map(|component| component.cells.len())
    }

    /// Sorted cell list of a component, if it exists.
    pub fn cells_of(&self, organism_id: OrganismId) -> Option<&[CellId]> {
        self.components
            .get(&organism_id)
            .map(|component| component.cells.as_slice())
    }

    /// Sorted live neighbors of a cell.
    pub fn neighbors_of(&self, cell: CellId) -> Vec<CellId> {
        self.adjacency
            .get(&cell)
            .map(|neighbors| neighbors.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Registers a new isolated cell as a singleton component.
    ///
    /// Returns a [`ComponentEvent::Created`] event, or an empty vector if the
    /// cell is already tracked.
    ///
    /// # Panics
    /// Panics before mutation on ID exhaustion. Use [`Self::try_add_cell`]
    /// to handle an exhausted allocator.
    #[track_caller]
    pub fn add_cell(&mut self, cell: CellId, tick: Tick) -> Vec<ComponentEvent> {
        self.try_add_cell(cell, tick)
            .expect("organism id space exhausted")
    }

    /// Registers an isolated cell, leaving the tracker unchanged on failure.
    pub fn try_add_cell(
        &mut self,
        cell: CellId,
        tick: Tick,
    ) -> Result<Vec<ComponentEvent>, MorphogenesisError> {
        if self.adjacency.contains_key(&cell) {
            return Ok(Vec::new());
        }
        let organism_id = self.allocate_organism_id()?;
        self.adjacency.insert(cell, BTreeSet::new());
        self.cell_to_component.insert(cell, organism_id);
        self.components.insert(
            organism_id,
            OrganismComponent {
                id: organism_id,
                cells: vec![cell],
                creation_tick: tick,
                predecessors: Vec::new(),
            },
        );
        Ok(vec![ComponentEvent::Created {
            tick,
            organism_id,
            cell,
        }])
    }

    /// Adds an undirected bond edge, resolving pending removals first.
    ///
    /// Unknown endpoints are auto-registered as singleton cells (emitting
    /// `Created` events in ascending cell ID order). If the endpoints belonged
    /// to different components they are merged according to the stable ID
    /// rules (larger component keeps its ID; ties: earlier `creation_tick`,
    /// then smaller minimum `CellId`, then smaller `OrganismId`).
    ///
    /// # Panics
    /// Panics before mutation on ID exhaustion. See [`Self::try_add_bond`].
    #[track_caller]
    pub fn add_bond(&mut self, cell_a: CellId, cell_b: CellId, tick: Tick) -> Vec<ComponentEvent> {
        self.try_add_bond(cell_a, cell_b, tick)
            .expect("organism id space exhausted")
    }

    /// Resolves pending splits and adds the edge as one atomic operation.
    pub fn try_add_bond(
        &mut self,
        cell_a: CellId,
        cell_b: CellId,
        tick: Tick,
    ) -> Result<Vec<ComponentEvent>, MorphogenesisError> {
        let missing = if cell_a == cell_b {
            0
        } else {
            [cell_a, cell_b]
                .into_iter()
                .filter(|id| !self.adjacency.contains_key(id))
                .count() as u64
        };
        self.ensure_organism_capacity(missing)?;
        if self.has_pending_removals() {
            return self.with_split_budget(missing, |tracker| {
                tracker.add_bond_in_place(cell_a, cell_b, tick)
            });
        }
        self.add_bond_in_place(cell_a, cell_b, tick)
    }

    fn add_bond_in_place(
        &mut self,
        cell_a: CellId,
        cell_b: CellId,
        tick: Tick,
    ) -> Result<Vec<ComponentEvent>, MorphogenesisError> {
        let mut events = self.resolve_removals_in_place(tick)?;
        if cell_a == cell_b {
            return Ok(events);
        }
        let (lo, hi) = canonical_pair(cell_a, cell_b);
        for cell in [lo, hi] {
            if !self.adjacency.contains_key(&cell) {
                events.extend(self.try_add_cell(cell, tick)?);
            }
        }
        if let Some(neighbors) = self.adjacency.get_mut(&lo) {
            neighbors.insert(hi);
        }
        if let Some(neighbors) = self.adjacency.get_mut(&hi) {
            neighbors.insert(lo);
        }
        let Some(&component_a) = self.cell_to_component.get(&lo) else {
            return Ok(events);
        };
        let Some(&component_b) = self.cell_to_component.get(&hi) else {
            return Ok(events);
        };
        if component_a == component_b {
            return Ok(events);
        }
        let kept = self.choose_merge_winner(component_a, component_b);
        let absorbed = if kept == component_a {
            component_b
        } else {
            component_a
        };
        if let Some(merged_cells) = self.merge_components(kept, absorbed) {
            events.push(ComponentEvent::Merged {
                tick,
                kept,
                absorbed,
                cells: merged_cells,
            });
        }
        Ok(events)
    }

    /// Removes an undirected bond edge, marking its component dirty.
    ///
    /// Returns `true` if the edge existed. Call [`ComponentTracker::resolve_removals`]
    /// (or a batch helper) to recompute components and emit split/extinct events.
    pub fn remove_bond(&mut self, cell_a: CellId, cell_b: CellId) -> bool {
        if cell_a == cell_b {
            return false;
        }
        let (lo, hi) = canonical_pair(cell_a, cell_b);
        let removed = match self.adjacency.get_mut(&lo) {
            Some(neighbors) => neighbors.remove(&hi),
            None => false,
        };
        if !removed {
            return false;
        }
        if let Some(neighbors) = self.adjacency.get_mut(&hi) {
            neighbors.remove(&lo);
        }
        if let Some(&component) = self.cell_to_component.get(&lo) {
            self.dirty_components.insert(component);
        }
        true
    }

    /// Removes a cell from the tracked graph, marking its component dirty.
    ///
    /// Returns `true` if the cell was tracked. Call
    /// [`ComponentTracker::resolve_removals`] to recompute the affected
    /// component (splitting or emitting extinction).
    pub fn remove_cell(&mut self, cell: CellId) -> bool {
        let Some(neighbors) = self.adjacency.remove(&cell) else {
            return false;
        };
        for neighbor in neighbors {
            if let Some(set) = self.adjacency.get_mut(&neighbor) {
                set.remove(&cell);
            }
        }
        if let Some(component) = self.cell_to_component.remove(&cell) {
            self.dirty_components.insert(component);
        }
        true
    }

    /// Removes multiple edges and resolves affected components in one batch.
    ///
    /// # Panics
    /// Panics before mutation on ID exhaustion. See [`Self::try_remove_bonds_batch`].
    #[track_caller]
    pub fn remove_bonds_batch(
        &mut self,
        edges: &[(CellId, CellId)],
        tick: Tick,
    ) -> Vec<ComponentEvent> {
        self.try_remove_bonds_batch(edges, tick)
            .expect("organism id space exhausted")
    }

    /// Removes edges and resolves splits, leaving the graph intact on error.
    pub fn try_remove_bonds_batch(
        &mut self,
        edges: &[(CellId, CellId)],
        tick: Tick,
    ) -> Result<Vec<ComponentEvent>, MorphogenesisError> {
        self.with_split_budget(0, |tracker| {
            for &(a, b) in edges {
                tracker.remove_bond(a, b);
            }
            tracker.resolve_removals_in_place(tick)
        })
    }

    /// Removes multiple cells and resolves affected components in one batch.
    ///
    /// # Panics
    /// Panics before mutation on ID exhaustion. See [`Self::try_remove_cells_batch`].
    #[track_caller]
    pub fn remove_cells_batch(&mut self, cells: &[CellId], tick: Tick) -> Vec<ComponentEvent> {
        self.try_remove_cells_batch(cells, tick)
            .expect("organism id space exhausted")
    }

    /// Removes cells and resolves splits, leaving the graph intact on error.
    pub fn try_remove_cells_batch(
        &mut self,
        cells: &[CellId],
        tick: Tick,
    ) -> Result<Vec<ComponentEvent>, MorphogenesisError> {
        self.with_split_budget(0, |tracker| {
            for &cell in cells {
                tracker.remove_cell(cell);
            }
            tracker.resolve_removals_in_place(tick)
        })
    }

    /// Recomputes all dirty components deterministically after removals.
    ///
    /// Affected components are processed in ascending old `OrganismId` order.
    /// Fragments are found by BFS over sorted neighbors and ordered by size
    /// descending then minimum `CellId` ascending. The first fragment keeps
    /// the old `OrganismId` and `creation_tick`; remaining fragments receive
    /// fresh stable IDs (creation tick = `tick`) and record the old ID plus
    /// its predecessors as historical predecessors. A component with no
    /// remaining cells emits [`ComponentEvent::Extinct`]. A component that
    /// remains connected emits no split event.
    ///
    /// # Panics
    /// Panics before resolution on ID exhaustion. See [`Self::try_resolve_removals`].
    #[track_caller]
    pub fn resolve_removals(&mut self, tick: Tick) -> Vec<ComponentEvent> {
        self.try_resolve_removals(tick)
            .expect("organism id space exhausted")
    }

    /// On failure, previously queued removals stay pending. Use a fallible
    /// batch method to include the removals themselves in the same operation.
    pub fn try_resolve_removals(
        &mut self,
        tick: Tick,
    ) -> Result<Vec<ComponentEvent>, MorphogenesisError> {
        if !self.has_pending_removals() {
            return Ok(Vec::new());
        }
        self.with_split_budget(0, |tracker| tracker.resolve_removals_in_place(tick))
    }

    fn resolve_removals_in_place(
        &mut self,
        tick: Tick,
    ) -> Result<Vec<ComponentEvent>, MorphogenesisError> {
        let mut dirty: Vec<OrganismId> = self.dirty_components.iter().copied().collect();
        self.dirty_components.clear();
        dirty.sort_unstable();
        let mut events = Vec::new();
        for old_id in dirty {
            let Some(record) = self.components.get(&old_id).cloned() else {
                continue;
            };
            let mut remaining: Vec<CellId> = record
                .cells
                .iter()
                .copied()
                .filter(|cell| self.adjacency.contains_key(cell))
                .collect();
            remaining.sort_unstable();
            remaining.dedup();

            let mut visited: BTreeSet<CellId> = BTreeSet::new();
            let mut groups: Vec<Vec<CellId>> = Vec::new();
            for seed in remaining {
                if !visited.insert(seed) {
                    continue;
                }
                let mut queue: VecDeque<CellId> = VecDeque::new();
                queue.push_back(seed);
                let mut group = Vec::new();
                while let Some(cell) = queue.pop_front() {
                    group.push(cell);
                    if let Some(neighbors) = self.adjacency.get(&cell) {
                        for &neighbor in neighbors {
                            if visited.insert(neighbor) {
                                queue.push_back(neighbor);
                            }
                        }
                    }
                }
                group.sort_unstable();
                groups.push(group);
            }

            if groups.is_empty() {
                self.components.remove(&old_id);
                self.cell_to_component.retain(|_, owner| *owner != old_id);
                events.push(ComponentEvent::Extinct {
                    tick,
                    organism_id: old_id,
                });
                continue;
            }

            groups.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a[0].cmp(&b[0])));
            let mut group_iter = groups.into_iter();
            let kept_cells = group_iter.next().unwrap_or_default();
            let other_groups: Vec<Vec<CellId>> = group_iter.collect();

            if let Some(kept_record) = self.components.get_mut(&old_id) {
                kept_record.cells = kept_cells.clone();
            }
            for &cell in &kept_cells {
                self.cell_to_component.insert(cell, old_id);
            }

            if other_groups.is_empty() {
                continue;
            }

            let mut new_predecessors = record.predecessors.clone();
            new_predecessors.push(old_id);
            new_predecessors.sort_unstable();
            new_predecessors.dedup();
            let mut fragments = vec![ComponentFragment {
                organism_id: old_id,
                cells: kept_cells,
                is_new: false,
            }];
            for cells in other_groups {
                let new_id = self.allocate_organism_id()?;
                let component = OrganismComponent {
                    id: new_id,
                    cells: cells.clone(),
                    creation_tick: tick,
                    predecessors: new_predecessors.clone(),
                };
                for &cell in &cells {
                    self.cell_to_component.insert(cell, new_id);
                }
                self.components.insert(new_id, component);
                fragments.push(ComponentFragment {
                    organism_id: new_id,
                    cells,
                    is_new: true,
                });
            }
            events.push(ComponentEvent::Split {
                tick,
                source: old_id,
                fragments,
            });
        }
        Ok(events)
    }

    /// Dominant founder-lineage label and its cell count within a component.
    ///
    /// Labels are looked up per cell; missing labels contribute to no lineage.
    /// Ties are resolved by the smallest label (deterministic `Ord`).
    /// Returns `None` if the component does not exist or no cell is labeled.
    pub fn founder_lineage_counts<T: Ord + Clone>(
        &self,
        organism_id: OrganismId,
        labels: &BTreeMap<CellId, T>,
    ) -> Option<(T, u32)> {
        let component = self.components.get(&organism_id)?;
        let mut counts: BTreeMap<T, u32> = BTreeMap::new();
        for cell in &component.cells {
            if let Some(label) = labels.get(cell) {
                let entry = counts.entry(label.clone()).or_insert(0);
                *entry = entry.saturating_add(1);
            }
        }
        let mut best: Option<(T, u32)> = None;
        for (label, count) in counts {
            match &best {
                Some((_, best_count)) if *best_count >= count => {}
                _ => best = Some((label, count)),
            }
        }
        best
    }

    /// Largest founder-lineage fraction within a component (`count / size`).
    ///
    /// Denominator is the component's total cell count; missing labels count
    /// toward the denominator but toward no lineage. Returns `None` if the
    /// component is unknown or has no labeled cells.
    pub fn founder_lineage_fraction<T: Ord + Clone>(
        &self,
        organism_id: OrganismId,
        labels: &BTreeMap<CellId, T>,
    ) -> Option<Fx> {
        let total = self.components.get(&organism_id)?.cells.len();
        if total == 0 || total > i64::MAX as usize {
            return None;
        }
        let (_, count) = self.founder_lineage_counts(organism_id, labels)?;
        Some(Fx::from_ratio(i64::from(count), total as i64))
    }

    /// Builds an analytics multicellular observation for one component.
    pub fn to_observation(
        &self,
        organism_id: OrganismId,
        tick: Tick,
        reproduced_multicellular: bool,
    ) -> Option<MulticellularObservation> {
        self.components
            .get(&organism_id)
            .map(|component| component.to_observation(tick, reproduced_multicellular))
    }

    /// Builds observations for all live components (ascending ID order).
    pub fn observations(
        &self,
        tick: Tick,
        reproduced: &BTreeSet<OrganismId>,
    ) -> Vec<MulticellularObservation> {
        self.components
            .values()
            .map(|component| component.to_observation(tick, reproduced.contains(&component.id)))
            .collect()
    }

    /// Exports a deterministic, self-contained snapshot of tracker state.
    ///
    /// Pending removals must be resolved before snapshotting; otherwise the
    /// snapshot reflects the last committed components (call
    /// [`ComponentTracker::resolve_removals`] first in simulation code).
    pub fn snapshot(&self) -> ComponentTrackerSnapshot {
        ComponentTrackerSnapshot {
            next_organism_id: self.next_organism_id,
            components: self.components().cloned().collect(),
            edges: self.edges().collect(),
        }
    }

    /// Restores a tracker from a snapshot, preserving IDs, creation ticks,
    /// predecessors and allocator state. The snapshot is validated for
    /// duplicate IDs/cells, self-predecessors, allocator collisions and
    /// component/edge connectivity consistency. A live predecessor is valid:
    /// split fragments record the still-live kept source organism ID.
    pub fn from_snapshot(snapshot: ComponentTrackerSnapshot) -> Result<Self, MorphogenesisError> {
        if snapshot.next_organism_id == 0 {
            return Err(MorphogenesisError::InvalidSnapshot(
                "allocator must be positive",
            ));
        }
        let mut components = snapshot.components;
        components.sort_by_key(|component| component.id);
        if components.windows(2).any(|pair| pair[0].id == pair[1].id) {
            return Err(MorphogenesisError::InvalidSnapshot("duplicate organism id"));
        }
        let mut max_live_raw = 0u64;
        for component in &components {
            if component.id.raw() == 0 {
                return Err(MorphogenesisError::InvalidSnapshot(
                    "organism id 0 is reserved",
                ));
            }
            max_live_raw = max_live_raw.max(component.id.raw());
        }
        if snapshot.next_organism_id <= max_live_raw {
            return Err(MorphogenesisError::InvalidSnapshot(
                "allocator does not exceed live organism ids",
            ));
        }

        let mut normalized_components = Vec::with_capacity(components.len());
        let mut cell_to_component: BTreeMap<CellId, OrganismId> = BTreeMap::new();
        let mut adjacency: BTreeMap<CellId, BTreeSet<CellId>> = BTreeMap::new();
        let mut max_predecessor_raw = 0u64;
        for mut component in components {
            if component.cells.is_empty() {
                return Err(MorphogenesisError::InvalidSnapshot(
                    "component has no cells",
                ));
            }
            component.cells.sort_unstable();
            if component.cells.windows(2).any(|pair| pair[0] == pair[1]) {
                return Err(MorphogenesisError::InvalidSnapshot(
                    "duplicate cell in component",
                ));
            }
            component.predecessors.sort_unstable();
            component.predecessors.dedup();
            if component.predecessors.first() == Some(&OrganismId(0)) {
                return Err(MorphogenesisError::InvalidSnapshot(
                    "predecessor id 0 is reserved",
                ));
            }
            if component.predecessors.binary_search(&component.id).is_ok() {
                return Err(MorphogenesisError::InvalidSnapshot(
                    "component lists itself as predecessor",
                ));
            }
            for &predecessor in &component.predecessors {
                // A live predecessor is expected after a split: the new
                // fragment records the kept source OrganismId while that
                // component remains live.
                max_predecessor_raw = max_predecessor_raw.max(predecessor.raw());
            }
            for &cell in &component.cells {
                if cell_to_component.insert(cell, component.id).is_some() {
                    return Err(MorphogenesisError::InvalidSnapshot(
                        "cell belongs to multiple components",
                    ));
                }
                adjacency.insert(cell, BTreeSet::new());
            }
            normalized_components.push(component);
        }
        if snapshot.next_organism_id <= max_predecessor_raw {
            return Err(MorphogenesisError::InvalidSnapshot(
                "allocator does not exceed historical organism ids",
            ));
        }

        let mut edges = Vec::new();
        for (a, b) in snapshot.edges {
            if a == b {
                return Err(MorphogenesisError::InvalidSnapshot("self edge"));
            }
            let (lo, hi) = canonical_pair(a, b);
            if !adjacency.contains_key(&lo) || !adjacency.contains_key(&hi) {
                return Err(MorphogenesisError::InvalidSnapshot(
                    "edge references unknown cell",
                ));
            }
            if cell_to_component.get(&lo) != cell_to_component.get(&hi) {
                return Err(MorphogenesisError::InvalidSnapshot(
                    "edge crosses components",
                ));
            }
            edges.push((lo, hi));
        }
        edges.sort_unstable();
        edges.dedup();
        for (lo, hi) in edges {
            if let Some(neighbors) = adjacency.get_mut(&lo) {
                neighbors.insert(hi);
            }
            if let Some(neighbors) = adjacency.get_mut(&hi) {
                neighbors.insert(lo);
            }
        }

        // Validate that every component is one connected subgraph.
        for component in &normalized_components {
            let mut visited: BTreeSet<CellId> = BTreeSet::new();
            let start = component.cells[0];
            let mut queue = VecDeque::new();
            queue.push_back(start);
            visited.insert(start);
            while let Some(cell) = queue.pop_front() {
                if let Some(neighbors) = adjacency.get(&cell) {
                    for &neighbor in neighbors {
                        if visited.insert(neighbor) {
                            queue.push_back(neighbor);
                        }
                    }
                }
            }
            if visited.len() != component.cells.len() {
                return Err(MorphogenesisError::InvalidSnapshot(
                    "component is disconnected",
                ));
            }
        }

        let mut tracker = Self::new();
        tracker.next_organism_id = snapshot.next_organism_id;
        tracker.cell_to_component = cell_to_component;
        tracker.adjacency = adjacency;
        tracker.components = normalized_components
            .into_iter()
            .map(|component| (component.id, component))
            .collect();
        Ok(tracker)
    }

    /// Replaces this tracker with state from `snapshot`.
    pub fn restore_snapshot(
        &mut self,
        snapshot: ComponentTrackerSnapshot,
    ) -> Result<(), MorphogenesisError> {
        *self = Self::from_snapshot(snapshot)?;
        Ok(())
    }

    // A deletion-only series issues at most one new ID per original cell:
    // a fragment either survives or goes extinct with a distinct deletion.
    // Only near exhaustion stage the exact operation on a tracker copy so
    // that a conservative bound never rejects a valid split or no-op.
    fn with_split_budget<T>(
        &mut self,
        extra: u64,
        operation: impl FnOnce(&mut Self) -> Result<T, MorphogenesisError>,
    ) -> Result<T, MorphogenesisError> {
        let bound = (self.cell_count() as u64).checked_add(extra);
        if bound.is_some_and(|count| self.ensure_organism_capacity(count).is_ok()) {
            return operation(self);
        }
        let mut staged = self.clone();
        let result = operation(&mut staged)?;
        *self = staged;
        Ok(result)
    }

    fn allocate_organism_id(&mut self) -> Result<OrganismId, MorphogenesisError> {
        let raw = self.next_organism_id;
        self.next_organism_id = raw
            .checked_add(1)
            .ok_or(MorphogenesisError::OrganismIdExhausted)?;
        Ok(OrganismId(raw))
    }

    fn choose_merge_winner(&self, component_a: OrganismId, component_b: OrganismId) -> OrganismId {
        let Some(a) = self.components.get(&component_a) else {
            return component_b;
        };
        let Some(b) = self.components.get(&component_b) else {
            return component_a;
        };
        if component_wins(a, b) {
            component_a
        } else {
            component_b
        }
    }

    fn merge_components(
        &mut self,
        kept_id: OrganismId,
        absorbed_id: OrganismId,
    ) -> Option<Vec<CellId>> {
        let absorbed = self.components.remove(&absorbed_id)?;
        let kept = self.components.get(&kept_id)?.clone();
        let mut cells = kept.cells.clone();
        cells.extend(absorbed.cells.iter().copied());
        cells.sort_unstable();
        cells.dedup();
        let mut predecessors = kept.predecessors.clone();
        predecessors.extend(absorbed.predecessors.iter().copied());
        predecessors.push(absorbed.id);
        // Re-merging split remnants must not leave the surviving component's
        // own ID in its historical predecessor list.
        predecessors.retain(|&id| id != kept_id);
        predecessors.sort_unstable();
        predecessors.dedup();
        for &cell in &cells {
            self.cell_to_component.insert(cell, kept_id);
        }
        if let Some(record) = self.components.get_mut(&kept_id) {
            record.cells = cells.clone();
            record.predecessors = predecessors;
        }
        Some(cells)
    }
}

fn component_wins(a: &OrganismComponent, b: &OrganismComponent) -> bool {
    if a.cells.len() != b.cells.len() {
        return a.cells.len() > b.cells.len();
    }
    if a.creation_tick != b.creation_tick {
        return a.creation_tick < b.creation_tick;
    }
    let min_a = a.cells.first().copied();
    let min_b = b.cells.first().copied();
    if min_a != min_b {
        return min_a < min_b;
    }
    a.id < b.id
}
