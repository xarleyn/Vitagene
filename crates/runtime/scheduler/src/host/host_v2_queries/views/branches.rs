use super::*;

impl HostCore {
    pub(crate) fn query_branches(
        &self,
        query: &GetBranchesQueryV1,
    ) -> Result<BranchesViewV1, SimV2ErrorV1> {
        let world_config = crate::snapshot_v2::world_config_to_v2(self.sim.config(), self.world_id)
            .map_err(|error| {
                qerr(
                    SimErrorCode::Internal,
                    false,
                    format!("world config mapping failed: {error}"),
                )
            })?;
        let tick_rate_hz = u16::try_from(world_config.cadence.base_hz).map_err(|_| {
            qerr(
                SimErrorCode::InvalidState,
                false,
                "world tick rate does not fit the query DTO u16 field",
            )
        })?;
        let chunk_size = u16::try_from(world_config.geometry.chunk_size).map_err(|_| {
            qerr(
                SimErrorCode::InvalidState,
                false,
                "world chunk size does not fit the query DTO u16 field",
            )
        })?;
        let world = WorldMetadataViewV1 {
            world_id: self.world_id,
            seed: self.sim.config().seed,
            tick_rate_hz,
            chunk_size,
            width_chunks: self.sim.world().chunks_x(),
            height_chunks: self.sim.world().chunks_y(),
            topology: if world_config.geometry.boundary_toroidal {
                SimV2Topology::Toroidal
            } else {
                SimV2Topology::Bounded
            },
            scenario_id: HOST_SCENARIO_ID.to_owned(),
            isa_version: world_config.isa_version,
            ruleset_version: world_config.ruleset_version,
            ruleset_hash: world_config.ruleset_hash,
            determinism_profile: world_config.determinism_profile.clone(),
        };
        self.charge_query_work_v2(1)?;
        let mut branch_map: BTreeMap<[u8; 16], BranchSummaryV1> = BTreeMap::new();
        if let Some(persistence) = &self.persistence {
            let rows = persistence.repo.list_branches().map_err(|error| {
                qerr(
                    SimErrorCode::PersistenceFailure,
                    false,
                    format!("failed to list branches: {error}"),
                )
            })?;
            for row in rows {
                self.charge_query_work_v2(1)?;
                if row.world_id != self.world_id {
                    continue;
                }
                branch_map.insert(
                    *row.id.as_bytes(),
                    BranchSummaryV1 {
                        branch_id: row.id,
                        branch_name: row.name,
                        parent_branch_id: None,
                        fork_checkpoint_id: row.fork_checkpoint,
                        head_checkpoint_id: row.head_checkpoint,
                        is_current: row.id == self.branch_id,
                    },
                );
            }
        }
        let current_key = *self.branch_id.as_bytes();
        branch_map
            .entry(current_key)
            .or_insert_with(|| BranchSummaryV1 {
                branch_id: self.branch_id,
                branch_name: if self.branch_id == HOST_BRANCH_ID {
                    "main".to_owned()
                } else {
                    format!("branch-{}", hex_prefix(self.branch_id.as_bytes(), 16))
                },
                parent_branch_id: None,
                fork_checkpoint_id: None,
                head_checkpoint_id: None,
                is_current: true,
            });
        let after = match &query.page.cursor {
            Some(cursor) => {
                self.parse_cursor_header(
                    cursor,
                    BRANCHES_CURSOR_MAGIC,
                    BRANCHES_CURSOR_LEN,
                    "branches",
                )?;
                let slice = cursor
                    .get(44..60)
                    .ok_or_else(|| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
                let stored: [u8; 16] = slice
                    .try_into()
                    .map_err(|_| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
                Some(stored)
            }
            None => None,
        };
        let mut branches: Vec<BranchSummaryV1> = branch_map
            .into_iter()
            .filter(|(key, _)| after.is_none_or(|last| *key > last))
            .map(|(_, entry)| entry)
            .collect();
        if after.is_some() && branches.is_empty() {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                true,
                "branches cursor does not reference a remaining branch",
            ));
        }
        let limit = (query.page.limit as usize).min(SIM_V2_QUERY_MAX_BRANCHES);
        let has_more = branches.len() > limit;
        if has_more {
            branches.truncate(limit);
        }
        let next_cursor = if has_more {
            let Some(last) = branches.last() else {
                return Err(qerr(
                    SimErrorCode::Internal,
                    false,
                    "branches page has more entries but no last entry",
                ));
            };
            let mut cursor = self.cursor_prefix(BRANCHES_CURSOR_MAGIC);
            cursor.extend_from_slice(last.branch_id.as_bytes());
            Some(cursor)
        } else {
            None
        };
        let view = BranchesViewV1 {
            snapshot: self.current_snapshot(),
            world,
            current_branch_id: self.branch_id,
            branches,
            next_cursor,
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid BranchesViewV1: {error}"),
            )
        })?;
        Ok(view)
    }
}
