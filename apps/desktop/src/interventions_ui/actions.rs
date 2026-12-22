#[allow(unused_imports)]
use super::*;

pub(super) fn unexpected_v2(lang: Language, what: &str) -> V2BridgeError {
    V2BridgeError::Sim(SimErrorV1 {
        code: SimErrorCode::Internal,
        retryable: false,
        detail: tr_fmt(lang, "interventions.unexpected_reply_payload", &[what]),
    })
}

impl DesktopRuntime {
    pub(crate) fn open_interventions(&mut self, cx: &mut Context<Self>) {
        if self.ui.overlay == Overlay::Interventions {
            self.ui.close_overlay();
            cx.notify();
            return;
        }
        self.interventions_sync_context();
        self.ui.open_overlay(Overlay::Interventions);
        if self.bridge.status().checkpoint_support.is_available() {
            self.interventions_refresh_capabilities();
            self.interventions_refresh_quota();
            self.interventions_refresh_proposals();
            self.interventions_refresh_provenance();
        }
        cx.notify();
    }

    pub(crate) fn interventions_sync_context(&mut self) {
        let context = self.apply_world_context();
        let host_state = self.bridge.status().state;
        self.interventions.observe_context(context, host_state);
    }

    pub(crate) fn v2_has_pending_work(&self) -> bool {
        self.interventions.has_pending_work()
            || self.genome_lab_apply_pending.is_some()
            || self.debugger_v2.has_pending_work()
    }

    /// Refresh GetCell/GetGenome/genome viewer after a real host `Applied`
    /// reply so replaced genomes and world summary reflect the new revision.
    pub(crate) fn refresh_after_intervention_applied(&mut self, applied: &InterventionAppliedV1) {
        self.last_cell_query_snapshot = None;
        self.pending_cell_query_retry = None;
        self.cell_query_attempt = 0;
        self.last_cell_query_error = None;
        if let InterventionOutcomeV1::ReplacedGenomeResetVm {
            cell_id,
            new_genome,
            ..
        } = &applied.outcome
            && self.selected_cell_id() == Some(*cell_id)
        {
            self.request_genome_view(new_genome);
        }
        self.poll_requested = true;
    }

    pub(super) fn interventions_local_actor(&self) -> vitagene_protocol::sim_v2::ActorId {
        self.interventions.actor_id.clone()
    }

    pub(super) fn interventions_refresh_capabilities(&mut self) {
        let status = self.bridge.status();
        let query = PolicyGrantQuery {
            world_id: status.world_id,
            branch_id: status.branch_id,
            actor_id: Some(self.interventions.actor_id.clone()),
            capability: None,
            include_inactive: true,
        };
        match self.bridge.v2_list_capabilities(query) {
            Ok(request_id) => {
                self.interventions
                    .begin_pending(request_id, InterventionOp::LoadCapabilities);
                self.poll_requested = true;
            }
            Err(error) => {
                self.interventions.set_capabilities_loading(false);
                self.interventions.record_transport_error(error);
            }
        }
    }

    pub(super) fn interventions_refresh_quota(&mut self) {
        let scope = crate::interventions::actor_quota_scope(&self.interventions.actor_id);
        match self
            .bridge
            .v2_get_quota_account(&scope, crate::interventions::QUOTA_UNIT)
        {
            Ok(request_id) => {
                self.interventions
                    .begin_pending(request_id, InterventionOp::LoadQuota);
                self.poll_requested = true;
            }
            Err(error) => self.interventions.record_transport_error(error),
        }
    }

    pub(super) fn interventions_refresh_proposals(&mut self) {
        match self.bridge.v2_list_proposals() {
            Ok(request_id) => {
                self.interventions
                    .begin_pending(request_id, InterventionOp::LoadProposals);
                self.poll_requested = true;
            }
            Err(error) => {
                self.interventions.proposals_loading = false;
                self.interventions.record_transport_error(error);
            }
        }
    }

    pub(super) fn interventions_refresh_provenance(&mut self) {
        let status = self.bridge.status();
        let filter = ProvenanceFilter {
            world_id: status.world_id,
            branch_id: status.branch_id,
            ..ProvenanceFilter::default()
        };
        match self.bridge.v2_query_provenance(filter) {
            Ok(request_id) => {
                self.interventions
                    .begin_pending(request_id, InterventionOp::LoadProvenance);
                self.poll_requested = true;
            }
            Err(error) => {
                self.interventions.provenance_loading = false;
                self.interventions.record_transport_error(error);
            }
        }
    }

    pub(crate) fn interventions_grant_action(
        &mut self,
        capability: &'static str,
        cx: &mut Context<Self>,
    ) {
        let tick = self.interventions.current_tick();
        let expires_at_tick = tick.saturating_add(GRANT_TTL_TICKS);
        let actor = self.interventions_local_actor();
        match self
            .bridge
            .v2_grant_capability_for_actor(actor, capability, expires_at_tick, None)
        {
            Ok(request_id) => {
                self.interventions.begin_pending(
                    request_id,
                    InterventionOp::GrantCapability {
                        capability: capability.to_owned(),
                    },
                );
                self.interventions.clear_error();
                self.interventions.status_note_key = Some("interventions.note.granted");
                self.poll_requested = true;
            }
            Err(error) => self.interventions.record_transport_error(error),
        }
        cx.notify();
    }

    pub(crate) fn interventions_revoke_capability_action(
        &mut self,
        grant_id: String,
        cx: &mut Context<Self>,
    ) {
        match self.bridge.v2_revoke_capability(&grant_id) {
            Ok(request_id) => {
                self.interventions.begin_pending(
                    request_id,
                    InterventionOp::RevokeCapability {
                        grant_id: grant_id.clone(),
                    },
                );
                self.poll_requested = true;
            }
            Err(error) => self.interventions.record_transport_error(error),
        }
        cx.notify();
    }

    pub(crate) fn interventions_refresh_capabilities_action(&mut self, cx: &mut Context<Self>) {
        self.interventions_refresh_capabilities();
        cx.notify();
    }

    pub(crate) fn interventions_refresh_quota_action(&mut self, cx: &mut Context<Self>) {
        self.interventions_refresh_quota();
        cx.notify();
    }

    pub(crate) fn interventions_refresh_proposals_action(&mut self, cx: &mut Context<Self>) {
        self.interventions_refresh_proposals();
        cx.notify();
    }

    pub(crate) fn interventions_refresh_provenance_action(&mut self, cx: &mut Context<Self>) {
        self.interventions_refresh_provenance();
        cx.notify();
    }

    pub(crate) fn interventions_prepare_action(&mut self, cx: &mut Context<Self>) {
        let context = self.apply_world_context();
        let genome = self.interventions_genome_payload();
        match context {
            Some(context) => {
                let _ = self.interventions.prepare_preview(&context, genome);
            }
            None => {
                self.interventions.invalidate_review();
                self.interventions
                    .record_block(InterventionBlock::NoContext);
            }
        }
        cx.notify();
    }

    pub(super) fn interventions_genome_payload(&self) -> Option<GenomeV1> {
        let gate = self.genome_lab.apply_gate()?.ok()?;
        let ApplyGate::Available { digest, .. } = gate else {
            return None;
        };
        let compiled = self.genome_lab.compiled()?;
        if compiled.digest != digest {
            return None;
        }
        Some(GenomeV1::new(compiled.isa_version, compiled.bytes.clone()))
    }

    pub(super) fn interventions_genome_ready(&self) -> Option<(u32, String)> {
        let gate = self.genome_lab.apply_gate()?.ok()?;
        let ApplyGate::Available { digest, .. } = gate else {
            return None;
        };
        let compiled = self.genome_lab.compiled()?;
        if compiled.digest != digest {
            return None;
        }
        Some((
            compiled.isa_version,
            Digest::from_bytes(compiled.digest).to_hex(),
        ))
    }

    pub(crate) fn interventions_propose_action(&mut self, cx: &mut Context<Self>) {
        let request = match self.interventions.prepare_propose() {
            Ok(request) => request,
            Err(block) => {
                self.interventions.record_block(block);
                cx.notify();
                return;
            }
        };
        let actor = self.interventions_local_actor();
        match self
            .bridge
            .v2_request(actor, SimV2RequestPayloadV1::Propose(Box::new(request)))
        {
            Ok(request_id) => {
                self.interventions
                    .begin_pending(request_id, InterventionOp::Propose);
                self.interventions.clear_error();
                self.interventions.status_note_key = Some("interventions.propose_pending");
                self.poll_requested = true;
            }
            Err(error) => self.interventions.record_transport_error(error),
        }
        cx.notify();
    }

    pub(crate) fn interventions_approve_action(&mut self, cx: &mut Context<Self>) {
        let now = self.interventions.current_tick();
        let request = match self.interventions.prepare_approval(now) {
            Ok(request) => request,
            Err(block) => {
                self.interventions.record_block(block);
                cx.notify();
                return;
            }
        };
        match self.bridge.v2_trusted_approve(request) {
            Ok(request_id) => {
                self.interventions
                    .begin_pending(request_id, InterventionOp::Approve);
                self.interventions.clear_error();
                self.interventions.status_note_key = Some("interventions.approve_pending");
                self.poll_requested = true;
            }
            Err(error) => self.interventions.record_transport_error(error),
        }
        cx.notify();
    }

    pub(crate) fn interventions_execute_action(&mut self, cx: &mut Context<Self>) {
        let now = self.interventions.current_tick();
        let request = match self.interventions.prepare_execute(now) {
            Ok(request) => request,
            Err(block) => {
                self.interventions.record_block(block);
                cx.notify();
                return;
            }
        };
        let actor = self.interventions_local_actor();
        match self
            .bridge
            .v2_request(actor, SimV2RequestPayloadV1::Execute(Box::new(request)))
        {
            Ok(request_id) => {
                self.interventions
                    .begin_pending(request_id, InterventionOp::Execute);
                self.interventions.clear_error();
                self.interventions.status_note_key = Some("interventions.execute_pending");
                self.poll_requested = true;
            }
            Err(error) => self.interventions.record_transport_error(error),
        }
        cx.notify();
    }

    pub(crate) fn interventions_replay_action(&mut self, cx: &mut Context<Self>) {
        if self.interventions.preview.is_none() {
            self.interventions
                .record_block(InterventionBlock::NotReviewed);
            cx.notify();
            return;
        }
        let Some(request) = self.interventions.execute_request.clone() else {
            return;
        };
        let actor = self.interventions_local_actor();
        match self
            .bridge
            .v2_request(actor, SimV2RequestPayloadV1::Execute(Box::new(request)))
        {
            Ok(request_id) => {
                self.interventions
                    .begin_pending(request_id, InterventionOp::ReplayExecute);
                self.interventions.clear_error();
                self.interventions.status_note_key = Some("interventions.replay_pending");
                self.poll_requested = true;
            }
            Err(error) => self.interventions.record_transport_error(error),
        }
        cx.notify();
    }

    pub(crate) fn interventions_select_proposal_action(
        &mut self,
        proposal_id: ProposalId,
        cx: &mut Context<Self>,
    ) {
        self.interventions.select_proposal(Some(proposal_id));
        match self.bridge.v2_get_proposal_payload(proposal_id) {
            Ok(request_id) => {
                self.interventions
                    .begin_pending(request_id, InterventionOp::GetProposalPayload(proposal_id));
                self.poll_requested = true;
            }
            Err(error) => self.interventions.record_transport_error(error),
        }
        match self.bridge.v2_get_proposal(proposal_id) {
            Ok(request_id) => {
                self.interventions
                    .begin_pending(request_id, InterventionOp::GetProposal(proposal_id));
                self.poll_requested = true;
            }
            Err(error) => self.interventions.record_transport_error(error),
        }
        cx.notify();
    }

    pub(crate) fn interventions_revoke_proposal_action(
        &mut self,
        proposal_id: ProposalId,
        cx: &mut Context<Self>,
    ) {
        match self.bridge.v2_revoke_proposal(proposal_id) {
            Ok(request_id) => {
                self.interventions
                    .begin_pending(request_id, InterventionOp::RevokeProposal(proposal_id));
                self.poll_requested = true;
            }
            Err(error) => self.interventions.record_transport_error(error),
        }
        cx.notify();
    }

    pub(crate) fn interventions_revoke_approval_action(
        &mut self,
        approval_id: vitagene_protocol::sim_v2::ApprovalId,
        cx: &mut Context<Self>,
    ) {
        match self.bridge.v2_revoke_approval(approval_id) {
            Ok(request_id) => {
                self.interventions
                    .begin_pending(request_id, InterventionOp::RevokeApproval(approval_id));
                self.poll_requested = true;
            }
            Err(error) => self.interventions.record_transport_error(error),
        }
        cx.notify();
    }

    pub(crate) fn interventions_select_provenance_action(
        &mut self,
        row_id: i64,
        cx: &mut Context<Self>,
    ) {
        self.interventions.select_provenance(Some(row_id));
        match self.bridge.v2_get_provenance(row_id) {
            Ok(request_id) => {
                self.interventions
                    .begin_pending(request_id, InterventionOp::GetProvenance(row_id));
                self.poll_requested = true;
            }
            Err(error) => self.interventions.record_transport_error(error),
        }
        cx.notify();
    }

    pub(crate) fn handle_v2_reply(&mut self, reply: V2Reply, now: Instant) {
        if self.lineage.is_pending(reply.request_id) {
            self.lineage_on_v2_reply(reply);
            return;
        }
        if self.leaderboard.pending.contains_key(&reply.request_id) {
            self.leaderboard.incoming.push(reply);
            self.poll_requested = true;
            return;
        }
        if self.phenotype_ui.table_request == Some(reply.request_id) {
            self.handle_phenotype_table_reply(reply);
            self.poll_requested = true;
            return;
        }
        if self.phenotype_ui.selected_request == Some(reply.request_id) {
            // LatestVisual may reach a conjugation tick after the exact
            // GetCell read. Keep the inspector bound to that read's genome.
            if let Ok(V2BridgeResult::Phenotype(result)) = &reply.result
                && self.genome_view.genome.as_ref() != Some(&result.genome)
            {
                self.phenotype_ui.reset_selected();
                return;
            }
            self.handle_selected_phenotype_reply(reply);
            self.poll_requested = true;
            return;
        }
        if self.field_layers.has_pending(reply.request_id) {
            self.handle_field_layer_reply(reply, now);
            self.poll_requested = true;
            return;
        }
        if self.debugger_v2.is_vm_pending(reply.request_id) {
            self.handle_vm_v2_reply(reply);
            return;
        }
        if self.debugger_v2.is_trace_pending(reply.request_id) {
            self.handle_trace_v2_reply(reply);
            return;
        }
        if self.ai_activity.is_pending(reply.request_id) {
            self.ai_activity_on_reply(reply, now);
            self.poll_requested = true;
            return;
        }
        if self.world_browser.is_pending_v2(reply.request_id) {
            self.world_browser
                .on_v2_reply(reply.request_id, reply.result);
            self.poll_requested = true;
            return;
        }
        if self.timeline.is_pending(reply.request_id) {
            self.timeline.on_query_reply(reply.request_id, reply.result);
            self.poll_requested = true;
            return;
        }
        if let Some(pending) = self.genome_lab_apply_pending
            && pending.request_id == reply.request_id
        {
            self.handle_genome_lab_v2_reply(reply, now);
            return;
        }
        let Some(op) = self.interventions.take_pending(reply.request_id) else {
            return;
        };
        self.handle_interventions_reply(op, reply.result);
        self.poll_requested = true;
    }

    pub(super) fn handle_interventions_reply(
        &mut self,
        op: InterventionOp,
        result: Result<V2BridgeResult, V2BridgeError>,
    ) {
        let lang = self.ui.language;
        match op {
            InterventionOp::LoadCapabilities => {
                let mapped = match result {
                    Ok(V2BridgeResult::Capabilities(grants)) => Ok(grants),
                    Ok(_) => Err(unexpected_v2(lang, "list_capabilities")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_capabilities_result(mapped);
            }
            InterventionOp::LoadQuota => {
                let mapped = match result {
                    Ok(V2BridgeResult::Quota(account)) => Ok(*account),
                    Ok(_) => Err(unexpected_v2(lang, "get_quota_account")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_quota_result(mapped);
            }
            InterventionOp::LoadProposals => {
                let mapped = match result {
                    Ok(V2BridgeResult::Proposals(list)) => Ok(list),
                    Ok(_) => Err(unexpected_v2(lang, "list_proposals")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_proposals_result(mapped);
            }
            InterventionOp::LoadProvenance => {
                let mapped = match result {
                    Ok(V2BridgeResult::Provenance(rows)) => Ok(rows),
                    Ok(_) => Err(unexpected_v2(lang, "query_provenance")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_provenance_result(mapped);
            }
            InterventionOp::GrantCapability { .. } => {
                let mapped = match result {
                    Ok(V2BridgeResult::Grant(grant)) => Ok(*grant),
                    Ok(_) => Err(unexpected_v2(lang, "grant_capability")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_grant_result(mapped);
            }
            InterventionOp::RevokeCapability { .. } => {
                let mapped = match result {
                    Ok(V2BridgeResult::Ack) => Ok(()),
                    Ok(_) => Err(unexpected_v2(lang, "revoke_capability")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_revoke_result(&op, mapped);
            }
            InterventionOp::Propose => match result {
                Ok(V2BridgeResult::Host(host_reply)) => match host_reply.body {
                    SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::ProposalReceipt(receipt)) => {
                        let accepted = self.interventions.accept_proposal_receipt(*receipt);
                        if accepted.is_ok() {
                            let proposal_id = self
                                .interventions
                                .proposal
                                .as_ref()
                                .map(|proposal| proposal.proposal_id);
                            if let Some(proposal_id) = proposal_id {
                                match self.bridge.v2_get_proposal(proposal_id) {
                                    Ok(request_id) => {
                                        self.interventions.begin_pending(
                                            request_id,
                                            InterventionOp::GetProposal(proposal_id),
                                        );
                                    }
                                    Err(error) => {
                                        self.interventions.record_transport_error(error);
                                    }
                                }
                            }
                            self.interventions_refresh_proposals();
                        }
                    }
                    _ => self
                        .interventions
                        .record_transport_error(unexpected_v2(lang, "propose")),
                },
                Ok(_) => self
                    .interventions
                    .record_transport_error(unexpected_v2(lang, "propose")),
                Err(error) => self.interventions.record_transport_error(error),
            },
            InterventionOp::Approve => match result {
                Ok(V2BridgeResult::Host(host_reply)) => match host_reply.body {
                    SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::Approval(approval)) => {
                        let approved_approval_id = approval.approval_id;
                        let approved = self.interventions.accept_approval(*approval);
                        if approved.is_ok() {
                            self.ai_activity.track_approval_id(approved_approval_id);
                            let approval_id = self
                                .interventions
                                .approval
                                .as_ref()
                                .map(|approval| approval.approval_id);
                            if let Some(approval_id) = approval_id {
                                match self.bridge.v2_get_approval(approval_id) {
                                    Ok(request_id) => {
                                        self.interventions.begin_pending(
                                            request_id,
                                            InterventionOp::GetApproval(approval_id),
                                        );
                                    }
                                    Err(error) => {
                                        self.interventions.record_transport_error(error);
                                    }
                                }
                            }
                        }
                    }
                    _ => self
                        .interventions
                        .record_transport_error(unexpected_v2(lang, "approve")),
                },
                Ok(_) => self
                    .interventions
                    .record_transport_error(unexpected_v2(lang, "approve")),
                Err(error) => self.interventions.record_transport_error(error),
            },
            InterventionOp::Execute | InterventionOp::ReplayExecute => match result {
                Ok(V2BridgeResult::Host(host_reply)) => match host_reply.body {
                    SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::InterventionApplied(applied)) => {
                        let accepted = self.interventions.accept_applied(*applied);
                        if accepted.is_ok() {
                            if let Some(applied) = self.interventions.applied.clone() {
                                self.ai_activity.note_session_checkpoint(
                                    applied.proposal_id,
                                    applied.checkpoint_before,
                                    applied.checkpoint_after,
                                );
                                self.refresh_after_intervention_applied(&applied);
                            }
                            if let Some(key) = self
                                .interventions
                                .proposal
                                .as_ref()
                                .map(|proposal| proposal.idempotency_key.clone())
                            {
                                match self.bridge.v2_get_idempotency(&key) {
                                    Ok(request_id) => {
                                        self.interventions.begin_pending(
                                            request_id,
                                            InterventionOp::GetIdempotency,
                                        );
                                    }
                                    Err(error) => {
                                        self.interventions.record_transport_error(error);
                                    }
                                }
                            }
                            self.interventions_refresh_proposals();
                            self.interventions_refresh_provenance();
                            self.interventions_refresh_capabilities();
                            self.interventions_refresh_quota();
                        }
                    }
                    _ => self
                        .interventions
                        .record_transport_error(unexpected_v2(lang, "execute")),
                },
                Ok(_) => self
                    .interventions
                    .record_transport_error(unexpected_v2(lang, "execute")),
                Err(error) => self.interventions.record_transport_error(error),
            },
            InterventionOp::RevokeProposal(proposal_id) => {
                let mapped = match result {
                    Ok(V2BridgeResult::Ack) => Ok(()),
                    Ok(_) => Err(unexpected_v2(lang, "revoke_proposal")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_revoke_result(&op, mapped);
                match self.bridge.v2_get_proposal(proposal_id) {
                    Ok(request_id) => {
                        self.interventions
                            .begin_pending(request_id, InterventionOp::GetProposal(proposal_id));
                    }
                    Err(error) => self.interventions.record_transport_error(error),
                }
                self.interventions_refresh_proposals();
            }
            InterventionOp::RevokeApproval(approval_id) => {
                let mapped = match result {
                    Ok(V2BridgeResult::Ack) => Ok(()),
                    Ok(_) => Err(unexpected_v2(lang, "revoke_approval")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_revoke_result(&op, mapped);
                match self.bridge.v2_get_approval(approval_id) {
                    Ok(request_id) => {
                        self.interventions
                            .begin_pending(request_id, InterventionOp::GetApproval(approval_id));
                    }
                    Err(error) => self.interventions.record_transport_error(error),
                }
                self.interventions_refresh_proposals();
            }
            InterventionOp::GetProposal(_) => {
                let mapped = match result {
                    Ok(V2BridgeResult::Proposal(meta)) => Ok(*meta),
                    Ok(_) => Err(unexpected_v2(lang, "get_proposal")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_proposal_meta_result(mapped);
            }
            InterventionOp::GetProposalPayload(_) => {
                let mapped = match result {
                    Ok(V2BridgeResult::ProposalPayload(payload)) => Ok(*payload),
                    Ok(_) => Err(unexpected_v2(lang, "get_proposal_payload")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_proposal_payload_result(mapped);
            }
            InterventionOp::GetApproval(_) => {
                let mapped = match result {
                    Ok(V2BridgeResult::Approval(meta)) => Ok(*meta),
                    Ok(_) => Err(unexpected_v2(lang, "get_approval")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_approval_meta_result(mapped);
            }
            InterventionOp::GetProvenance(_) => {
                let mapped = match result {
                    Ok(V2BridgeResult::ProvenanceRow(row)) => Ok(*row),
                    Ok(_) => Err(unexpected_v2(lang, "get_provenance")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_provenance_row_result(mapped);
            }
            InterventionOp::GetIdempotency => {
                let mapped = match result {
                    Ok(V2BridgeResult::Idempotency(record)) => Ok(record.map(|row| *row)),
                    Ok(_) => Err(unexpected_v2(lang, "get_idempotency")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_idempotency_result(mapped);
            }
        }
    }

    pub(crate) fn interventions_handle_key(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            self.close_overlay(cx);
            return;
        }
        if key == "tab" {
            let forward = !event.keystroke.modifiers.shift;
            self.interventions.cycle_focus(forward);
            cx.notify();
            return;
        }
        if self.interventions.focus == InterventionFocus::Draft {
            match key {
                "up" => {
                    self.interventions.cycle_field(-1);
                    cx.notify();
                }
                "down" => {
                    self.interventions.cycle_field(1);
                    cx.notify();
                }
                "backspace" => {
                    if let Some(field) = self.interventions.active_field_or_first() {
                        self.interventions.backspace_field(field);
                        cx.notify();
                    }
                }
                "enter" => self.interventions_prepare_action(cx),
                "space" => {
                    if !event.is_held
                        && let Some(field) = self.interventions.active_field_or_first()
                    {
                        self.interventions.push_field_char(field, ' ');
                        cx.notify();
                    }
                }
                _ => {
                    let text = event.keystroke.key_char.as_deref().unwrap_or(key);
                    if !event.is_held
                        && text.chars().count() == 1
                        && let Some(ch) = text.chars().next()
                        && !ch.is_control()
                        && let Some(field) = self.interventions.active_field_or_first()
                    {
                        self.interventions.push_field_char(field, ch);
                        cx.notify();
                    }
                }
            }
        }
    }
}
