#[allow(unused_imports)]
use super::*;

impl SimBridge {
    /// Untrusted protocol-v2 request path (`SimHost::request_v2`). Approve
    /// requests sent here are rejected by the host as `ApprovalInvalid`; only
    /// [`SimBridge::v2_trusted_approve`] uses the trusted local-UI context.
    pub fn v2_request(
        &self,
        claimed_actor: ActorId,
        payload: SimV2RequestPayloadV1,
    ) -> Result<u128, V2BridgeError> {
        let request_id = self.next_v2_request_id();
        self.send_v2_command(BridgeCommand::V2Request {
            request_id,
            claimed_actor,
            skill: None,
            payload,
        })?;
        Ok(request_id)
    }

    /// Dedicated local trusted-UI approval API. This is the only path that
    /// calls `SimHost::request_v2_trusted_ui` with `trusted_ui_context()`.
    pub fn v2_trusted_approve(&self, request: ApproveProposalV1) -> Result<u128, V2BridgeError> {
        let request_id = self.next_v2_request_id();
        self.send_command(
            BridgeCommand::V2TrustedApprove {
                request_id,
                request: Box::new(request),
            },
            true,
        )
        .map_err(V2BridgeError::Sim)?;
        Ok(request_id)
    }

    pub(super) fn send_v2_admin(&self, op: V2AdminOp) -> Result<u128, V2BridgeError> {
        let request_id = self.next_v2_request_id();
        self.send_v2_command(BridgeCommand::V2Admin { request_id, op })?;
        Ok(request_id)
    }

    pub fn v2_get_proposal(&self, id: ProposalId) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::GetProposal(id))
    }

    pub fn v2_get_proposal_payload(&self, id: ProposalId) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::GetProposalPayload(id))
    }

    pub fn v2_list_proposals(&self) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::ListProposals)
    }

    pub fn v2_revoke_proposal(&self, id: ProposalId) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::RevokeProposal(id))
    }

    pub fn v2_get_approval(&self, id: ApprovalId) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::GetApproval(id))
    }

    pub fn v2_revoke_approval(&self, id: ApprovalId) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::RevokeApproval(id))
    }

    pub fn v2_query_provenance(&self, filter: ProvenanceFilter) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::QueryProvenance(filter))
    }

    pub fn v2_get_provenance(&self, id: i64) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::GetProvenance(id))
    }

    pub fn v2_list_capabilities(&self, query: PolicyGrantQuery) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::ListCapabilities(query))
    }

    pub fn v2_grant_capability_for_actor(
        &self,
        actor: ActorId,
        capability: impl Into<String>,
        expires_at_tick: u64,
        max_uses: Option<u64>,
    ) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::GrantCapabilityForActor {
            actor,
            capability: capability.into(),
            expires_at_tick,
            max_uses,
        })
    }

    pub fn v2_revoke_capability(&self, grant_id: &str) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::RevokeCapability(grant_id.to_owned()))
    }

    #[allow(dead_code)]
    pub fn v2_set_quota_limits(
        &self,
        scope: &str,
        unit: &str,
        soft_limit: Option<u64>,
        hard_limit: Option<u64>,
    ) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::SetQuotaLimits {
            scope: scope.to_owned(),
            unit: unit.to_owned(),
            soft_limit,
            hard_limit,
        })
    }

    pub fn v2_get_quota_account(&self, scope: &str, unit: &str) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::GetQuotaAccount {
            scope: scope.to_owned(),
            unit: unit.to_owned(),
        })
    }

    pub fn v2_get_idempotency(&self, key: &IdempotencyKey) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::GetIdempotency(key.clone()))
    }

    /// Read-only canonical `state_hash` diagnostic (no state mutation).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn v2_state_hash(&self) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::StateHash)
    }

    /// Drains correlated protocol-v2 replies (`V2Reply`) produced by the
    /// worker. Callers poll this on the UI thread.
    pub fn take_v2_results(&self) -> Vec<V2Reply> {
        lock(&self.shared).v2_results.drain(..).collect()
    }

    /// Waits (bounded) for any reply matching `request_ids` and removes only
    /// that reply from the shared queue; all other replies remain queued for
    /// the regular UI poll. Used to keep one live lineage generation coherent
    /// on a fast-running host without waiting for the next animation frame.
    pub fn wait_v2_reply_any(
        &self,
        request_ids: &[u128],
        timeout: std::time::Duration,
    ) -> Option<V2Reply> {
        if request_ids.is_empty() {
            return None;
        }
        let deadline = std::time::Instant::now() + timeout;
        loop {
            {
                let mut shared = lock(&self.shared);
                if let Some(index) = shared
                    .v2_results
                    .iter()
                    .position(|reply| request_ids.contains(&reply.request_id))
                {
                    return shared.v2_results.remove(index);
                }
                if shared.worker_stopped {
                    return None;
                }
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::yield_now();
        }
    }

    /// Submits one read-only protocol v2.1 query payload; returns the
    /// client-generated correlation `request_id`. Results arrive through
    /// `take_v2_results` as typed `V2BridgeResult` variants or typed
    /// `V2BridgeError` (`Sim` for transport/codec rejections, `V2` for
    /// domain errors such as `Busy`/`StaleSnapshot`/`StaleEpoch`/
    /// `RevisionConflict`/`InvalidPayload`).
    pub fn v2_query(&self, payload: SimV2QueryPayloadV1) -> Result<u128, V2BridgeError> {
        self.v2_query_with_mode(payload, V2QueryMode::Exact)
    }

    fn v2_query_with_mode(
        &self,
        payload: SimV2QueryPayloadV1,
        mode: V2QueryMode,
    ) -> Result<u128, V2BridgeError> {
        let request_id = self.next_v2_request_id();
        self.send_v2_command(BridgeCommand::V2Query {
            request_id,
            payload,
            mode,
        })?;
        Ok(request_id)
    }

    /// `GetAnalytics` (0x4005): metrics time series for `from_tick..=to_tick`
    /// capped at `max_samples` (1..=1024).
    pub fn v2_query_analytics(
        &self,
        snapshot: SnapshotRefV1,
        from_tick: u64,
        to_tick: u64,
        max_samples: u32,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetAnalytics(Box::new(
            GetAnalyticsQueryV1 {
                snapshot,
                from_tick,
                to_tick,
                max_samples,
            },
        )))
    }

    /// `GetMilestones` (0x4006): paged milestone events plus optional
    /// canonical `DetectorStateV1`.
    pub fn v2_query_milestones(
        &self,
        snapshot: SnapshotRefV1,
        include_detector_state: bool,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetMilestones(Box::new(
            GetMilestonesQueryV1 {
                snapshot,
                include_detector_state,
                page: PageRequestV1 { limit, cursor },
            },
        )))
    }

    /// `GetLineage` (0x4004): paged lineage DAG nodes plus optional typed
    /// lineage events (Event Log source).
    pub fn v2_query_lineage(
        &self,
        snapshot: SnapshotRefV1,
        start_lineage_id: Option<u64>,
        include_events: bool,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetLineage(Box::new(
            GetLineageQueryV1 {
                snapshot,
                start_lineage_id,
                include_events,
                page: PageRequestV1 { limit, cursor },
            },
        )))
    }

    /// `GetBranches` (0x4007): world metadata plus paged branch catalog view.
    pub fn v2_query_branches(
        &self,
        snapshot: SnapshotRefV1,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetBranches(Box::new(
            GetBranchesQueryV1 {
                snapshot,
                page: PageRequestV1 { limit, cursor },
            },
        )))
    }

    /// `GetOrganism` (0x4003): component-derived organism view for an anchor
    /// cell (VIT-71 Lineage Explorer node/cell provenance).
    pub fn v2_query_organism(
        &self,
        snapshot: SnapshotRefV1,
        anchor_cell_id: u64,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetOrganism(Box::new(
            GetOrganismQueryV1 {
                snapshot,
                anchor_cell_id,
                page: PageRequestV1 { limit, cursor },
            },
        )))
    }

    /// `GetCellVm` (0x4001): derived GeneVM state (registers, memory, flags,
    /// IP, active gene, fuel, faults, gene states, promoter reasons, epigenome)
    /// bound to a committed snapshot.
    pub fn v2_query_cell_vm(
        &self,
        snapshot: SnapshotRefV1,
        cell_id: u64,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetCellVm(Box::new(GetCellVmQueryV1 {
            snapshot,
            cell_id,
        })))
    }

    /// `GetTraceV2` (0x4008): paged typed trace ring (ip_after,
    /// budget_before/after, full intent payload, promoter reason, hit_count)
    /// for an existing trace subscription.
    pub fn v2_query_trace_v2(
        &self,
        snapshot: SnapshotRefV1,
        subscription_id: SubscriptionId,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetTraceV2(Box::new(
            GetTraceV2QueryV1 {
                snapshot,
                subscription_id,
                page: PageRequestV1 { limit, cursor },
            },
        )))
    }

    /// `GetPhenotype` (0x4009): derived visual phenotype (colour, wall
    /// thickness, membrane shape, digest) for one genome/cell.
    pub fn v2_query_phenotype(
        &self,
        snapshot: SnapshotRefV1,
        target: PhenotypeTargetV1,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query_with_mode(
            SimV2QueryPayloadV1::GetPhenotype(Box::new(GetPhenotypeQueryV1 { snapshot, target })),
            V2QueryMode::LatestVisual,
        )
    }

    /// `GetPhenotype` bound to a live cell id in `snapshot`.
    pub fn v2_query_cell_phenotype(
        &self,
        snapshot: SnapshotRefV1,
        cell_id: u64,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query_phenotype(snapshot, PhenotypeTargetV1::Cell { cell_id })
    }

    /// `GetLineageHead` (0x4014): current committed snapshot head for one
    /// lineage screen generation (VIT-257). Read-only; never advances/mutates.
    pub fn v2_query_lineage_head(
        &self,
        query: GetLineageHeadQueryV1,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetLineageHead(Box::new(query)))
    }

    /// `GetLineageMap` (0x400F): bounded lineage map around one cell plus
    /// passport, energy series, family summary and completeness (VIT-252).
    /// Read-only and snapshot-bound; never advances or mutates the world.
    pub fn v2_query_lineage_map(&self, query: GetLineageMapQueryV1) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetLineageMap(Box::new(query)))
    }

    /// `GetLineageJournal` (0x4010): paged family journal events with branch
    /// lanes and explicit completeness boundaries (VIT-252). Read-only.
    pub fn v2_query_lineage_journal(
        &self,
        query: GetLineageJournalQueryV1,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetLineageJournal(Box::new(query)))
    }

    /// `CompareGenomes` (0x4011): full structural genome comparison page
    /// (genes, instruction diffs, constants, noncoding, mutator locus).
    /// Read-only; never ranks fitness or mutates the world.
    pub fn v2_compare_genomes(
        &self,
        query: CompareLineageGenomesQueryV1,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::CompareGenomes(Box::new(query)))
    }

    /// `EvaluatePromoters` (0x4012): evaluates 1–2 promoters against a shared
    /// player-supplied ENERGY input. This sends no commands or steps and never
    /// applies a program to the world.
    pub fn v2_evaluate_promoters(
        &self,
        query: EvaluateLineagePromotersQueryV1,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::EvaluatePromoters(Box::new(query)))
    }

    /// `GetLineageRelationship` (0x4013): nearest confirmed common ancestors
    /// for a pair of cells, keeping ambiguity and archive gaps explicit.
    pub fn v2_query_lineage_relationship(
        &self,
        query: GetLineageRelationshipQueryV1,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetLineageRelationship(Box::new(query)))
    }

    /// `GetPhenotypeTable` (0x400A): compact per-cell phenotype slots for the
    /// whole viewport (VIT-84 natural phenotype colour mode).
    pub fn v2_query_phenotype_table(&self, snapshot: SnapshotRefV1) -> Result<u128, V2BridgeError> {
        self.v2_query_with_mode(
            SimV2QueryPayloadV1::GetPhenotypeTable(Box::new(GetPhenotypeTableQueryV1 { snapshot })),
            V2QueryMode::LatestVisual,
        )
    }

    /// `GetField` (0x4002) over an explicit validated `FieldTileRangeV1`.
    pub fn v2_query_field_range(
        &self,
        snapshot: SnapshotRefV1,
        range: FieldTileRangeV1,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query(SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
            snapshot,
            range,
            page: PageRequestV1 { limit, cursor },
        })))
    }

    /// A complete overlay may follow ordinary ticks. Always use the returned
    /// snapshot. Partial pages, cursors and pinned reads remain exact.
    pub fn v2_query_field_overlay(
        &self,
        snapshot: SnapshotRefV1,
        range: FieldTileRangeV1,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query_with_mode(
            SimV2QueryPayloadV1::GetField(Box::new(GetFieldQueryV1 {
                snapshot,
                range,
                page: PageRequestV1 { limit, cursor },
            })),
            V2QueryMode::LatestVisual,
        )
    }

    /// `GetField` (0x4002): paginated 64x64 field tiles + catalog metadata
    /// for one field/layer range (desktop overlay layers: Light, Nutrients...).
    #[cfg_attr(not(test), allow(dead_code))]
    #[allow(clippy::too_many_arguments)]
    pub fn v2_query_field(
        &self,
        snapshot: SnapshotRefV1,
        field_id: u16,
        layer: u16,
        min_chunk_x: i32,
        min_chunk_y: i32,
        max_chunk_x: i32,
        max_chunk_y: i32,
        limit: u32,
        cursor: Option<Vec<u8>>,
    ) -> Result<u128, V2BridgeError> {
        self.v2_query_field_range(
            snapshot,
            FieldTileRangeV1 {
                field_id,
                layer,
                min_chunk_x,
                min_chunk_y,
                max_chunk_x,
                max_chunk_y,
            },
            limit,
            cursor,
        )
    }

    pub(super) fn send_world_diagnostics(
        &self,
        op: WorldDiagnosticsOp,
    ) -> Result<u128, V2BridgeError> {
        let request_id = self.next_v2_request_id();
        self.send_v2_command(BridgeCommand::V2Admin {
            request_id,
            op: V2AdminOp::WorldDiagnostics(op),
        })?;
        Ok(request_id)
    }

    /// Read-only repository catalog snapshot for the World Browser (VIT-71).
    pub fn world_catalog_snapshot(&self) -> Result<u128, V2BridgeError> {
        self.send_world_diagnostics(WorldDiagnosticsOp::CatalogSnapshot)
    }

    /// Read-only repository verify diagnostic (`full = false` quick,
    /// `full = true` full payload/decompress verification).
    pub fn world_verify(&self, full: bool) -> Result<u128, V2BridgeError> {
        self.send_world_diagnostics(WorldDiagnosticsOp::Verify { full })
    }

    /// Staged `.vgs` import validation + collision-policy preview (never
    /// mutates the catalog).
    pub fn world_preview_vgs_import(
        &self,
        path: impl Into<String>,
        collision_policy: ImportCollisionPolicy,
        head_policy: ImportHeadPolicy,
    ) -> Result<u128, V2BridgeError> {
        self.send_world_diagnostics(WorldDiagnosticsOp::PreviewVgsImport {
            path: path.into(),
            collision_policy,
            head_policy,
        })
    }

    /// Staged `.vgs` export closure/path preview (never writes a file).
    pub fn world_preview_vgs_export(
        &self,
        checkpoint_ids: Vec<CheckpointId>,
        output_path: impl Into<String>,
    ) -> Result<u128, V2BridgeError> {
        self.send_world_diagnostics(WorldDiagnosticsOp::PreviewVgsExport {
            checkpoint_ids,
            output_path: output_path.into(),
        })
    }

    pub(super) fn send_ai_activity(&self, op: AiActivityOp) -> Result<u128, V2BridgeError> {
        self.send_v2_admin(V2AdminOp::AiActivity(op))
    }

    /// Read-only filtered/paginated provenance query (VIT-73).
    pub fn ai_activity_query_provenance(
        &self,
        query: AiActivityProvenanceQuery,
    ) -> Result<u128, V2BridgeError> {
        self.send_ai_activity(AiActivityOp::QueryProvenance(query))
    }

    /// Read-only proposal metadata list for a world/branch.
    pub fn ai_activity_list_proposals(
        &self,
        world_id: WorldId,
        branch_id: BranchId,
    ) -> Result<u128, V2BridgeError> {
        self.send_ai_activity(AiActivityOp::ListProposals {
            world_id,
            branch_id,
        })
    }

    /// Read-only canonical proposal payload for trusted-UI diff review.
    pub fn ai_activity_get_proposal_payload(
        &self,
        proposal_id: ProposalId,
    ) -> Result<u128, V2BridgeError> {
        self.send_ai_activity(AiActivityOp::GetProposalPayload(proposal_id))
    }

    /// Read-only approval metadata lookup for known approval ids.
    pub fn ai_activity_get_approvals(&self, ids: Vec<ApprovalId>) -> Result<u128, V2BridgeError> {
        self.send_ai_activity(AiActivityOp::GetApprovals { ids })
    }

    /// Read-only policy/capability grant list for a world/branch.
    pub fn ai_activity_list_policy_grants(
        &self,
        world_id: WorldId,
        branch_id: BranchId,
        include_inactive: bool,
    ) -> Result<u128, V2BridgeError> {
        self.send_ai_activity(AiActivityOp::ListPolicyGrants {
            world_id,
            branch_id,
            include_inactive,
        })
    }

    /// Read-only research job/artifact metadata for known job ids.
    pub fn ai_activity_research_metadata(
        &self,
        job_ids: Vec<String>,
    ) -> Result<u128, V2BridgeError> {
        self.send_ai_activity(AiActivityOp::ResearchMetadata { job_ids })
    }

    /// Read-only quota accounts + ledger for explicit (scope, unit) pairs.
    pub fn ai_activity_quota_snapshot(
        &self,
        accounts: Vec<(String, String)>,
    ) -> Result<u128, V2BridgeError> {
        self.send_ai_activity(AiActivityOp::QuotaSnapshot { accounts })
    }

    pub fn play(&self) -> Result<CommandOutcome, SimErrorV1> {
        self.command(BridgeCommand::Play)
    }

    pub fn pause(&self) -> Result<CommandOutcome, SimErrorV1> {
        self.command(BridgeCommand::Pause)
    }

    pub fn step(&self, count: u32) -> Result<CommandOutcome, SimErrorV1> {
        self.command(BridgeCommand::Step(StepCommandV1 { count }))
    }

    pub fn set_speed(
        &self,
        numerator: u32,
        denominator: u32,
    ) -> Result<CommandOutcome, SimErrorV1> {
        self.command(BridgeCommand::SetSpeed(SetSpeedCommandV1 {
            numerator,
            denominator,
        }))
    }

    pub fn request_keyframe(&self) -> Result<CommandOutcome, SimErrorV1> {
        self.command(BridgeCommand::RequestKeyframe)
    }
}

impl Drop for SimBridge {
    fn drop(&mut self) {
        if let Some(command_tx) = self.command_tx.take() {
            let _ = command_tx.try_send(BridgeCommand::Shutdown);
            drop(command_tx);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        lock(&self.shared).worker_stopped = true;
    }
}
