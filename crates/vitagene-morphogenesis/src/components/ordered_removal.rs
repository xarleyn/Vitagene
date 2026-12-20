//! Ordered cell deletion without rebuilding the same graph after each death.

use super::*;
use std::cmp::Reverse;

/// A connected fragment seen while reversing a series of deletions. Leaves
/// are the final surviving fragments. Each later node adds one deleted cell.
struct Fragment {
    parent: usize,
    size: usize,
    first: CellId,
    children: Vec<usize>,
    owner: Option<OrganismId>,
}

/// Path compression keeps a long chain of deletions off the call stack.
fn root(nodes: &mut [Fragment], mut index: usize) -> usize {
    while nodes[index].parent != index {
        let parent = nodes[index].parent;
        nodes[index].parent = nodes[parent].parent;
        index = nodes[index].parent;
    }
    index
}

impl ComponentTracker {
    /// Equivalent final state to calling `remove_cell` and `resolve_removals`
    /// for each ID in order, including all intermediate split IDs. Use this
    /// only when intermediate component events are not needed.
    ///
    /// # Panics
    /// Panics before mutation on ID exhaustion. See [`Self::try_remove_cells_in_order`].
    #[track_caller]
    pub fn remove_cells_in_order(&mut self, cells: &[CellId], tick: Tick) {
        self.try_remove_cells_in_order(cells, tick)
            .expect("organism id space exhausted")
    }

    /// Commits the entire ordered series only if all intermediate IDs fit.
    pub fn try_remove_cells_in_order(
        &mut self,
        cells: &[CellId],
        tick: Tick,
    ) -> Result<(), MorphogenesisError> {
        self.with_split_budget(0, |tracker| {
            tracker.remove_cells_in_order_in_place(cells, tick)
        })
    }

    fn remove_cells_in_order_in_place(
        &mut self,
        cells: &[CellId],
        tick: Tick,
    ) -> Result<(), MorphogenesisError> {
        let mut ids = cells.iter().copied();
        // The first deletion also resolves any earlier dirty edges.
        if self.has_pending_removals()
            && let Some(id) = ids.next()
        {
            self.remove_cell(id);
            self.resolve_removals_in_place(tick)?;
        }
        let mut order = Vec::new();
        let mut removed = BTreeSet::new();
        let mut affected = BTreeSet::new();
        for id in ids {
            let Some(owner) = self.component_of(id) else {
                continue;
            };
            if self.adjacency[&id].is_empty() {
                // Isolated cells cannot split or consume an organism ID.
                self.adjacency.remove(&id);
                self.cell_to_component.remove(&id);
                self.components.remove(&owner);
            } else if removed.insert(id) {
                order.push(id);
                affected.insert(owner);
            }
        }
        if order.is_empty() {
            return Ok(());
        }

        // Discover the surviving fragments once. Components store cells in
        // ascending order, so each first unseen seed is its fragment minimum.
        let mut nodes = Vec::new();
        let mut active = BTreeMap::new();
        for owner in &affected {
            for &seed in &self.components[owner].cells {
                if removed.contains(&seed) || active.contains_key(&seed) {
                    continue;
                }
                let index = nodes.len();
                let mut stack = vec![seed];
                active.insert(seed, index);
                let mut size = 0;
                while let Some(cell) = stack.pop() {
                    size += 1;
                    for &neighbor in &self.adjacency[&cell] {
                        if !removed.contains(&neighbor) && !active.contains_key(&neighbor) {
                            active.insert(neighbor, index);
                            stack.push(neighbor);
                        }
                    }
                }
                nodes.push(Fragment {
                    parent: index,
                    size,
                    first: seed,
                    children: Vec::new(),
                    owner: None,
                });
            }
        }
        let leaves = nodes.len();
        // Before restoring a cell, the distinct roots adjacent to it are
        // exactly the fragments that its forward deletion will produce.
        for &cell in order.iter().rev() {
            let mut children: Vec<_> = self.adjacency[&cell]
                .iter()
                .filter_map(|neighbor| active.get(neighbor))
                .map(|&index| root(&mut nodes, index))
                .collect();
            children
                .sort_unstable_by_key(|&index| (Reverse(nodes[index].size), nodes[index].first));
            children.dedup();
            let index = nodes.len();
            let mut size = 1;
            let mut first = cell;
            for &child in &children {
                nodes[child].parent = index;
                size += nodes[child].size;
                first = first.min(nodes[child].first);
            }
            nodes.push(Fragment {
                parent: index,
                size,
                first,
                children,
                owner: None,
            });
            active.insert(cell, index);
        }
        for &owner in &affected {
            let seed = self.components[&owner].cells[0];
            let index = root(&mut nodes, active[&seed]);
            nodes[index].owner = Some(owner);
        }

        // Replay splits in the original global order. Allocate even for
        // fragments that will disappear later in this very batch.
        let mut parents = BTreeMap::new();
        for index in (leaves..nodes.len()).rev() {
            let owner = nodes[index]
                .owner
                .expect("parent fragment was visited first");
            let children = std::mem::take(&mut nodes[index].children);
            if let Some((&kept, rest)) = children.split_first() {
                nodes[kept].owner = Some(owner);
                for &child in rest {
                    let new_id = self.allocate_organism_id()?;
                    parents.insert(new_id, owner);
                    nodes[child].owner = Some(new_id);
                }
            }
        }

        for id in order {
            self.remove_cell(id);
        }
        self.dirty_components.clear();
        // Copy predecessor history only for final survivors, never for
        // transient fragments. Reuse original cell order within each leaf.
        for owner in affected {
            let old = self.components.remove(&owner).expect("affected component");
            for cell in old.cells {
                let index = active[&cell];
                if index >= leaves {
                    continue;
                }
                let id = nodes[index].owner.expect("surviving fragment has an owner");
                let component = self.components.entry(id).or_insert_with(|| {
                    let mut predecessors = old.predecessors.clone();
                    let mut ancestor = id;
                    while let Some(&parent) = parents.get(&ancestor) {
                        predecessors.push(parent);
                        ancestor = parent;
                    }
                    predecessors.sort_unstable();
                    predecessors.dedup();
                    OrganismComponent {
                        id,
                        cells: Vec::with_capacity(nodes[index].size),
                        creation_tick: if id == owner { old.creation_tick } else { tick },
                        predecessors,
                    }
                });
                component.cells.push(cell);
                self.cell_to_component.insert(cell, id);
            }
        }
        Ok(())
    }
}
