use super::*;

pub(super) fn build_physics_organisms(
    snapshot: &WorldSnapshot,
    cfg: &WorldConfigV2,
    cell_states: &[CellStateV2],
    cell_index: &BTreeMap<u64, usize>,
    bonds: &[BondStateV2],
    push: &mut impl FnMut(&str, String),
) -> (PhysicsStateV2, OrganismStateV2) {
    if !snapshot.physics_state.warm_start_impulses.is_empty() {
        push(
            "physics_state.warm_start_impulses",
            "v1 warm-start impulses have no v2 physics state field".to_owned(),
        );
    }
    let bodies: Vec<PhysicsBodyV2> = cell_states
        .iter()
        .map(|cell| PhysicsBodyV2 {
            id: cell.id,
            pos_x_raw: cell.position_x_raw,
            pos_y_raw: cell.position_y_raw,
            vel_x_raw: cell.velocity_x_raw,
            vel_y_raw: cell.velocity_y_raw,
            radius_raw: cfg.cell.default_radius_raw,
            mass_raw: cfg.physics.base_structural_mass_raw,
            alive: true,
            remainders: PhysicsRemaindersV2 {
                pos_x: 0,
                pos_y: 0,
                vel_x: 0,
                vel_y: 0,
            },
        })
        .collect();
    let physics = PhysicsStateV2 {
        solver_version: snapshot.physics_state.solver_version,
        bodies,
    };

    let evo = &snapshot.evolution_state;
    if evo.median_depth_high_water_q16_16.is_some()
        || evo.max_depth_high_water != 0
        || !evo.detectors.is_empty()
    {
        push(
            "evolution_state",
            "v1 milestone detectors/high-water marks have no v2 EvolutionState(organism) representation"
                .to_owned(),
        );
    }
    // Derive organism components from cells + bonds (v1 has no organism state).
    let mut parent: Vec<usize> = (0..cell_states.len()).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    fn union(parent: &mut [usize], a: usize, b: usize) {
        let ra = find(parent, a);
        let rb = find(parent, b);
        if ra != rb {
            if ra < rb {
                parent[rb] = ra;
            } else {
                parent[ra] = rb;
            }
        }
    }
    for bond in bonds {
        if let (Some(&ia), Some(&ib)) = (cell_index.get(&bond.cell_a), cell_index.get(&bond.cell_b))
        {
            union(&mut parent, ia, ib);
        }
    }
    let mut groups: BTreeMap<usize, Vec<u64>> = BTreeMap::new();
    for (idx, cell) in cell_states.iter().enumerate() {
        let root = find(&mut parent, idx);
        groups.entry(root).or_default().push(cell.id);
    }
    let mut components: Vec<OrganismComponentV2> = Vec::new();
    for (idx, (_root, mut cells)) in groups.into_iter().enumerate() {
        cells.sort_unstable();
        components.push(OrganismComponentV2 {
            id: (idx as u64) + 1,
            cells,
            creation_tick: 0,
            predecessors: Vec::new(),
        });
    }
    let mut edges_set: BTreeSet<(u64, u64)> = BTreeSet::new();
    for bond in bonds {
        if cell_index.contains_key(&bond.cell_a) && cell_index.contains_key(&bond.cell_b) {
            let (a, b) = if bond.cell_a < bond.cell_b {
                (bond.cell_a, bond.cell_b)
            } else {
                (bond.cell_b, bond.cell_a)
            };
            edges_set.insert((a, b));
        }
    }
    let organism_edges: Vec<OrganismEdgeV2> = edges_set
        .into_iter()
        .map(|(cell_a, cell_b)| OrganismEdgeV2 { cell_a, cell_b })
        .collect();
    let max_organism_id = components.last().map(|c| c.id).unwrap_or(0);
    let next_organism_id = snapshot.scheduler.next_organism_id;
    if next_organism_id == 0 || next_organism_id <= max_organism_id {
        push(
            "scheduler.next_organism_id",
            format!(
                "next_organism_id {next_organism_id} must be non-zero and exceed max derived organism id {max_organism_id}"
            ),
        );
    }
    let organisms = OrganismStateV2 {
        next_organism_id: next_organism_id.max(max_organism_id + 1),
        components,
        edges: organism_edges,
    };
    (physics, organisms)
}
