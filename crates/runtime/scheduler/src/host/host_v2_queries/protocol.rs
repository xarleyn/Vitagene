use super::*;
use crate::host::CachedQueryReply;

impl HostCore {
    pub(super) fn base_v2_query_reply(
        &self,
        request: &SimV2QueryRequest,
        status: SimStatus,
    ) -> vitagene_protocol::sim_v2_queries::SimV2QueryReply {
        vitagene_protocol::sim_v2_queries::SimV2QueryReply {
            request_id: request.request_id,
            message_type: request.message_type(),
            world_epoch: self.world_epoch,
            branch_id: self.branch_id,
            revision: self.revision,
            status,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: vitagene_protocol::sim_v2_queries::SimV2QueryReplyBodyV1::Empty,
        }
    }

    pub(super) fn v2_query_error_reply(
        &self,
        request: &SimV2QueryRequest,
        status: SimStatus,
        error: SimV2ErrorV1,
    ) -> vitagene_protocol::sim_v2_queries::SimV2QueryReply {
        let mut reply = self.base_v2_query_reply(request, status);
        reply.accepted_at_tick = Some(self.tick_u64());
        reply.body = vitagene_protocol::sim_v2_queries::SimV2QueryReplyBodyV1::Error(error);
        reply
    }

    pub(super) fn v2_query_result_reply(
        &self,
        request: &SimV2QueryRequest,
        status: SimStatus,
        result: SimV2QueryResultV1,
    ) -> vitagene_protocol::sim_v2_queries::SimV2QueryReply {
        let mut reply = self.base_v2_query_reply(request, status);
        reply.accepted_at_tick = Some(self.tick_u64());
        reply.body = vitagene_protocol::sim_v2_queries::SimV2QueryReplyBodyV1::Result(result);
        reply
    }

    pub(super) fn cache_v2_query(
        &mut self,
        request: &SimV2QueryRequest,
        reply: &mut vitagene_protocol::sim_v2_queries::SimV2QueryReply,
    ) {
        let key = (request.session_id, request.request_id);
        if self.v2_query_cache.contains_key(&key) {
            return;
        }
        while self.v2_query_cache.len() >= crate::host::MAX_REQUEST_CACHE {
            if let Some(oldest) = self.v2_query_cache_order.pop_front() {
                self.v2_query_cache.remove(&oldest);
            } else {
                break;
            }
        }
        self.v2_query_cache_order.push_back(key);
        self.v2_query_cache
            .insert(key, (request.clone(), CachedQueryReply::capture(reply)));
    }

    pub(super) fn check_v2_query_snapshot(
        &self,
        snapshot: &SnapshotRefV1,
    ) -> Result<(), SimV2ErrorV1> {
        if snapshot.world_epoch != self.world_epoch || snapshot.branch_id != self.branch_id {
            return Err(qerr(
                SimErrorCode::StaleEpoch,
                true,
                format!(
                    "stale snapshot branch/epoch (expected branch {}, epoch {})",
                    self.branch_id, self.world_epoch
                ),
            ));
        }
        let tick = self.tick_u64();
        if snapshot.tick != tick || snapshot.revision != self.revision {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                true,
                format!(
                    "snapshot does not match committed state (tick {tick}, revision {})",
                    self.revision
                ),
            ));
        }
        if snapshot.snapshot_token.is_some() {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                true,
                "snapshot_token is not issued by this host snapshot",
            ));
        }
        Ok(())
    }

    pub(super) fn cursor_prefix(&self, magic: &[u8; 4]) -> Vec<u8> {
        let mut out = Vec::with_capacity(96);
        out.extend_from_slice(magic);
        out.extend_from_slice(&self.world_epoch.to_le_bytes());
        out.extend_from_slice(self.branch_id.as_bytes());
        out.extend_from_slice(&self.tick_u64().to_le_bytes());
        out.extend_from_slice(&self.revision.to_le_bytes());
        out
    }

    pub(super) fn parse_cursor_header(
        &self,
        cursor: &[u8],
        magic: &[u8; 4],
        expected_len: usize,
        what: &str,
    ) -> Result<(), SimV2ErrorV1> {
        if cursor.len() != expected_len || &cursor[0..4] != magic {
            return Err(qerr(
                SimErrorCode::InvalidPayload,
                false,
                format!("invalid {what} cursor"),
            ));
        }
        let epoch = read_cursor_u64(cursor, 4)?;
        let branch = cursor
            .get(12..28)
            .ok_or_else(|| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
        let tick = read_cursor_u64(cursor, 28)?;
        let revision = read_cursor_u64(cursor, 36)?;
        if epoch != self.world_epoch
            || branch != self.branch_id.as_bytes().as_slice()
            || tick != self.tick_u64()
            || revision != self.revision
        {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                true,
                format!("{what} cursor does not match the current snapshot, epoch or branch"),
            ));
        }
        Ok(())
    }

    /// Called only after validating the original envelope, branch and epoch.
    /// Each normal tick advances the revision once. An extra revision may
    /// reflect a genome or environment edit and must not be crossed here.
    fn can_follow_visual(&self, request: &SimV2QueryRequest) -> bool {
        let snapshot = match &request.payload {
            SimV2QueryPayloadV1::GetField(query) => {
                let GetFieldQueryV1 {
                    snapshot,
                    range,
                    page,
                } = query.as_ref();
                // The validated inclusive rectangle must fit before clipping
                // to the world. Never splice pages from different ticks.
                let width = i64::from(range.max_chunk_x) - i64::from(range.min_chunk_x) + 1;
                let height = i64::from(range.max_chunk_y) - i64::from(range.min_chunk_y) + 1;
                if page.cursor.is_some() || width * height > i64::from(page.limit) {
                    return false;
                }
                snapshot
            }
            SimV2QueryPayloadV1::GetPhenotype(query) => {
                let GetPhenotypeQueryV1 {
                    snapshot,
                    target: PhenotypeTargetV1::Cell { .. },
                } = query.as_ref()
                else {
                    return false;
                };
                snapshot
            }
            SimV2QueryPayloadV1::GetPhenotypeTable(query) => {
                // Exhaustive on purpose: a future cursor must stay snapshot-bound.
                let GetPhenotypeTableQueryV1 { snapshot } = query.as_ref();
                snapshot
            }
            // Lineage explorer reads are exact-snapshot only: never follow
            // newer ticks while paging or comparing.
            SimV2QueryPayloadV1::GetLineageMap(_)
            | SimV2QueryPayloadV1::GetLineageJournal(_)
            | SimV2QueryPayloadV1::CompareGenomes(_)
            | SimV2QueryPayloadV1::EvaluatePromoters(_)
            | SimV2QueryPayloadV1::GetLineageRelationship(_)
            | SimV2QueryPayloadV1::GetLineageHead(_) => return false,
            _ => return false,
        };
        snapshot.snapshot_token.is_none()
            && snapshot.revision == request.revision
            && self.revision != u64::MAX
            && self
                .tick_u64()
                .checked_sub(snapshot.tick)
                .is_some_and(|ticks| {
                    ticks > 0 && self.revision.checked_sub(snapshot.revision) == Some(ticks)
                })
    }

    pub(crate) fn handle_request_v2_query(
        &mut self,
        request: SimV2QueryRequest,
        follow_visual: bool,
        reply_tx: SyncSender<vitagene_protocol::sim_v2_queries::SimV2QueryReply>,
    ) {
        if let Err(error) = request.validate() {
            let error = map_protocol_error_to_v2_query(&error);
            let reply = self.v2_query_error_reply(&request, SimStatus::Rejected, error);
            let _ = reply_tx.try_send(reply);
            return;
        }
        if let Err(error) = self.take_rate_limit_slot() {
            let reply = self.v2_query_error_reply(
                &request,
                SimStatus::Rejected,
                qerr(error.code, error.retryable, error.detail),
            );
            let _ = reply_tx.try_send(reply);
            return;
        }
        if let Err(error) = self.check_cancelled_v2() {
            let reply = self.v2_query_error_reply(&request, SimStatus::Rejected, error);
            let _ = reply_tx.try_send(reply);
            return;
        }

        let is_head = matches!(&request.payload, SimV2QueryPayloadV1::GetLineageHead(_));
        let key = (request.session_id, request.request_id);
        if let Some((cached_request, cached_reply)) = self.v2_query_cache.get(&key) {
            // A retry is correlated with the original request. A strict read
            // must never reuse a newer visual reply under the same ID.
            if cached_request != &request {
                let reply = self.v2_query_error_reply(
                    &request,
                    SimStatus::Rejected,
                    qerr(
                        SimErrorCode::RequestIdConflict,
                        false,
                        "request_id was already used with a different v2 query payload or envelope",
                    ),
                );
                let _ = reply_tx.try_send(reply);
                return;
            }
            if !is_head && (follow_visual || cached_reply.revision() == request.revision) {
                let _ = reply_tx.try_send(cached_reply.replay());
                return;
            }
            if !is_head {
                let reply = self.v2_query_error_reply(
                    &request,
                    SimStatus::Rejected,
                    qerr(
                        SimErrorCode::RequestIdConflict,
                        false,
                        "request_id was already used with a different v2 query payload or envelope",
                    ),
                );
                let _ = reply_tx.try_send(reply);
                return;
            }
            // A retried GetLineageHead must resolve the current head again,
            // never replay a stale snapshot cached under the same ID.
        }

        if self.state == SimState::Restoring || self.state == SimState::Stepping {
            let detail = if self.state == SimState::Restoring {
                "host is restoring; v2 queries require a committed tick boundary"
            } else {
                "host is stepping; v2 queries require a committed tick boundary"
            };
            let reply = self.v2_query_error_reply(
                &request,
                SimStatus::Rejected,
                qerr(SimErrorCode::Busy, true, detail),
            );
            let _ = reply_tx.try_send(reply);
            return;
        }
        if self.state == SimState::Error {
            let reply = self.v2_query_error_reply(
                &request,
                SimStatus::Rejected,
                qerr(
                    SimErrorCode::InvalidState,
                    false,
                    "host is in error state; restore a valid world first",
                ),
            );
            let _ = reply_tx.try_send(reply);
            return;
        }

        if request.world_id != self.world_id {
            let reply = self.v2_query_error_reply(
                &request,
                SimStatus::Rejected,
                qerr(SimErrorCode::NotFound, false, "unknown world_id"),
            );
            let _ = reply_tx.try_send(reply);
            return;
        }
        if request.branch_id != self.branch_id || request.world_epoch != self.world_epoch {
            let reply = self.v2_query_error_reply(
                &request,
                SimStatus::Rejected,
                qerr(
                    SimErrorCode::StaleEpoch,
                    true,
                    format!(
                        "stale branch/epoch (expected branch {}, epoch {})",
                        self.branch_id, self.world_epoch
                    ),
                ),
            );
            let _ = reply_tx.try_send(reply);
            return;
        }
        if is_head {
            // GetLineageHead deliberately accepts a stale frame tick/revision
            // and resolves the current committed head for this world/branch/
            // epoch. Tokens identify a specific snapshot and are rejected.
            if request.payload.snapshot().snapshot_token.is_some() {
                let reply = self.v2_query_error_reply(
                    &request,
                    SimStatus::Rejected,
                    qerr(
                        SimErrorCode::InvalidPayload,
                        false,
                        "snapshot_token must be absent for GetLineageHead",
                    ),
                );
                let _ = reply_tx.try_send(reply);
                return;
            }
        } else {
            let advancing = follow_visual && self.can_follow_visual(&request);
            if !advancing
                && let Err(error) = self.check_v2_query_snapshot(request.payload.snapshot())
            {
                let reply = self.v2_query_error_reply(&request, SimStatus::Rejected, error);
                let _ = reply_tx.try_send(reply);
                return;
            }
            if !advancing && request.revision != self.revision {
                let reply = self.v2_query_error_reply(
                    &request,
                    SimStatus::Rejected,
                    qerr(
                        SimErrorCode::RevisionConflict,
                        true,
                        format!(
                            "request revision {} does not match current revision {}",
                            request.revision, self.revision
                        ),
                    ),
                );
                let _ = reply_tx.try_send(reply);
                return;
            }
        }

        self.begin_query_budget();
        match self.execute_v2_query(&request) {
            Ok(result) => match result.validate() {
                Ok(()) => {
                    let mut reply =
                        self.v2_query_result_reply(&request, SimStatus::Completed, result);
                    self.cache_v2_query(&request, &mut reply);
                    debug_assert!(reply.validate().is_ok());
                    let _ = reply_tx.try_send(reply);
                }
                Err(error) => {
                    let reply = self.v2_query_error_reply(
                        &request,
                        SimStatus::Rejected,
                        qerr(
                            SimErrorCode::Internal,
                            false,
                            format!("host built invalid v2 query result: {error}"),
                        ),
                    );
                    let _ = reply_tx.try_send(reply);
                }
            },
            Err(error) => {
                let reply = self.v2_query_error_reply(&request, SimStatus::Rejected, error);
                let _ = reply_tx.try_send(reply);
            }
        }
    }

    pub(super) fn execute_v2_query(
        &self,
        request: &SimV2QueryRequest,
    ) -> Result<SimV2QueryResultV1, SimV2ErrorV1> {
        match &request.payload {
            SimV2QueryPayloadV1::GetCellVm(query) => self
                .query_cell_vm(query)
                .map(|view| SimV2QueryResultV1::CellVm(Box::new(view))),
            SimV2QueryPayloadV1::GetField(query) => self
                .query_field(query)
                .map(|view| SimV2QueryResultV1::FieldTiles(Box::new(view))),
            SimV2QueryPayloadV1::GetOrganism(query) => self
                .query_organism(query)
                .map(|view| SimV2QueryResultV1::Organism(Box::new(view))),
            SimV2QueryPayloadV1::GetLineage(query) => self
                .query_lineage(query)
                .map(|view| SimV2QueryResultV1::Lineage(Box::new(view))),
            SimV2QueryPayloadV1::GetAnalytics(query) => self
                .query_analytics(query)
                .map(|view| SimV2QueryResultV1::Analytics(Box::new(view))),
            SimV2QueryPayloadV1::GetMilestones(query) => self
                .query_milestones(query)
                .map(|view| SimV2QueryResultV1::Milestones(Box::new(view))),
            SimV2QueryPayloadV1::GetBranches(query) => self
                .query_branches(query)
                .map(|view| SimV2QueryResultV1::Branches(Box::new(view))),
            SimV2QueryPayloadV1::GetTraceV2(query) => self
                .query_trace_v2(query)
                .map(|view| SimV2QueryResultV1::TraceV2(Box::new(view))),
            SimV2QueryPayloadV1::GetPhenotype(query) => self
                .query_phenotype(query)
                .map(|view| SimV2QueryResultV1::Phenotype(Box::new(view))),
            SimV2QueryPayloadV1::GetPhenotypeTable(query) => self
                .query_phenotype_table(query)
                .map(|view| SimV2QueryResultV1::PhenotypeTable(Box::new(view))),
            SimV2QueryPayloadV1::GetCellScorecard(q) => self
                .query_leaderboard(q, true)
                .map(|view| SimV2QueryResultV1::CellScorecard(Box::new(view))),
            SimV2QueryPayloadV1::GetGenomeLeaderboard(q) => self
                .query_leaderboard(q, false)
                .map(|view| SimV2QueryResultV1::GenomeLeaderboard(Box::new(view))),
            SimV2QueryPayloadV1::GetGenomeScorecard(q) => self
                .query_leaderboard(q, true)
                .map(|view| SimV2QueryResultV1::GenomeScorecard(Box::new(view))),
            SimV2QueryPayloadV1::GetEnergyLedger(query) => self
                .query_energy_ledger(query)
                .map(|view| SimV2QueryResultV1::EnergyLedger(Box::new(view))),
            SimV2QueryPayloadV1::GetLineageMap(query) => self
                .query_lineage_map(query)
                .map(|view| SimV2QueryResultV1::LineageMap(Box::new(view))),
            SimV2QueryPayloadV1::GetLineageJournal(query) => self
                .query_lineage_journal(query)
                .map(|view| SimV2QueryResultV1::LineageJournal(Box::new(view))),
            SimV2QueryPayloadV1::CompareGenomes(query) => self
                .query_compare_genomes(query)
                .map(|view| SimV2QueryResultV1::GenomeComparison(Box::new(view))),
            SimV2QueryPayloadV1::EvaluatePromoters(query) => self
                .query_evaluate_promoters(query)
                .map(|view| SimV2QueryResultV1::PromoterEvaluation(Box::new(view))),
            SimV2QueryPayloadV1::GetLineageRelationship(query) => self
                .query_lineage_relationship(query)
                .map(|view| SimV2QueryResultV1::LineageRelationship(Box::new(view))),
            SimV2QueryPayloadV1::GetLineageHead(query) => self
                .query_lineage_head(query)
                .map(|view| SimV2QueryResultV1::LineageHead(Box::new(view))),
        }
    }
}
