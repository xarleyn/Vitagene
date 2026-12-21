use super::*;

impl HostCore {
    pub(crate) fn query_organism(
        &self,
        query: &GetOrganismQueryV1,
    ) -> Result<OrganismViewV1, SimV2ErrorV1> {
        let anchor = CellId::new(query.anchor_cell_id);
        if self.sim.cells().get(anchor).is_none() {
            return Err(qerr(
                SimErrorCode::NotFound,
                false,
                format!("cell {} not found", query.anchor_cell_id),
            ));
        }
        self.charge_query_work_v2(
            (self.sim.cells().len() as u64)
                .saturating_add(self.sim.bonds().len() as u64)
                .saturating_add(1),
        )?;
        let cells_set: BTreeSet<u64> = self.sim.cells().ids().map(|id| id.raw()).collect();
        let mut adjacency: BTreeMap<u64, BTreeSet<u64>> =
            cells_set.iter().map(|&id| (id, BTreeSet::new())).collect();
        for (_, bond) in self.sim.bonds().iter() {
            let a = bond.cell_a.raw();
            let b = bond.cell_b.raw();
            if a != b && cells_set.contains(&a) && cells_set.contains(&b) {
                if let Some(neighbors) = adjacency.get_mut(&a) {
                    neighbors.insert(b);
                }
                if let Some(neighbors) = adjacency.get_mut(&b) {
                    neighbors.insert(a);
                }
            }
        }
        let mut visited: BTreeSet<u64> = BTreeSet::new();
        let mut queue: VecDeque<u64> = VecDeque::new();
        visited.insert(anchor.raw());
        queue.push_back(anchor.raw());
        while let Some(current) = queue.pop_front() {
            if let Some(neighbors) = adjacency.get(&current) {
                for &next in neighbors {
                    if visited.insert(next) {
                        queue.push_back(next);
                    }
                }
            }
        }
        let component: Vec<u64> = visited.into_iter().collect();
        let component_cell_count = u32::try_from(component.len()).unwrap_or(u32::MAX);
        let Some(&organism_id) = component.first() else {
            return Err(qerr(
                SimErrorCode::Internal,
                false,
                "connected component unexpectedly empty",
            ));
        };
        let after = match &query.page.cursor {
            Some(cursor) => {
                self.parse_cursor_header(
                    cursor,
                    ORGANISM_CURSOR_MAGIC,
                    ORGANISM_CURSOR_LEN,
                    "organism",
                )?;
                let stored_anchor = read_cursor_u64(cursor, 44)?;
                let stored_organism = read_cursor_u64(cursor, 52)?;
                let last_cell = read_cursor_u64(cursor, 60)?;
                if stored_anchor != query.anchor_cell_id || stored_organism != organism_id {
                    return Err(qerr(
                        SimErrorCode::StaleSnapshot,
                        true,
                        "organism cursor does not match the anchor or component",
                    ));
                }
                Some(last_cell)
            }
            None => None,
        };
        let mut ids: Vec<u64> = component
            .into_iter()
            .filter(|id| after.is_none_or(|last| *id > last))
            .collect();
        if after.is_some() && ids.is_empty() {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                true,
                "organism cursor does not reference a remaining cell",
            ));
        }
        let limit = (query.page.limit as usize).min(SIM_V2_QUERY_MAX_ORGANISM_CELLS);
        let has_more = ids.len() > limit;
        if has_more {
            ids.truncate(limit);
        }
        let next_cursor = if has_more {
            let Some(&last) = ids.last() else {
                return Err(qerr(
                    SimErrorCode::Internal,
                    false,
                    "organism page has more cells but no last cell",
                ));
            };
            let mut cursor = self.cursor_prefix(ORGANISM_CURSOR_MAGIC);
            cursor.extend_from_slice(&query.anchor_cell_id.to_le_bytes());
            cursor.extend_from_slice(&organism_id.to_le_bytes());
            cursor.extend_from_slice(&last.to_le_bytes());
            Some(cursor)
        } else {
            None
        };
        let view = OrganismViewV1 {
            snapshot: self.current_snapshot(),
            anchor_cell_id: query.anchor_cell_id,
            organism_id,
            component_cell_count,
            cell_ids: ids,
            next_cursor,
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid OrganismViewV1: {error}"),
            )
        })?;
        Ok(view)
    }
}
