//! GPUI rendering and desktop wiring for the AI Activity / Interventions panel
//! (VIT-65 desktop flow) plus the shared protocol-v2 reply dispatcher used by
//! Genome Lab safe apply (VIT-70).

use super::*;

use std::time::Instant;

use vitagene_genome_lab::ApplyGate;
use vitagene_persistence::{PolicyGrantQuery, ProvenanceFilter, StoredPolicyGrant};
use vitagene_protocol::sim::{SimErrorCode, SimErrorV1};
use vitagene_protocol::sim_v2::{
    InterventionAppliedV1, InterventionKindV1, InterventionOutcomeV1, ProposalId,
    SelectionOriginV1, SimV2ReplyBodyV1, SimV2ReplyResultV1, SimV2RequestPayloadV1,
};
use vitagene_protocol::{Digest, GenomeV1};

use crate::i18n::sanitize_display;
use crate::interventions::{
    CAPABILITY_CHOICES, CapabilityUiStatus, GRANT_TTL_TICKS, InterventionBlock, InterventionField,
    InterventionFocus, InterventionKindChoice, InterventionOp,
};
use crate::sim_bridge::{V2BridgeError, V2BridgeResult, V2Reply};

fn unexpected_v2(what: &str) -> V2BridgeError {
    V2BridgeError::Sim(SimErrorV1 {
        code: SimErrorCode::Internal,
        retryable: false,
        detail: format!("unexpected v2 reply payload for {what}"),
    })
}

impl VitageneDesktop {
    pub(super) fn open_interventions(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn interventions_sync_context(&mut self) {
        let context = self.apply_world_context();
        let host_state = self.bridge.status().state;
        self.interventions.observe_context(context, host_state);
    }

    pub(super) fn v2_has_pending_work(&self) -> bool {
        self.interventions.has_pending_work()
            || self.genome_lab_apply_pending.is_some()
            || self.debugger_v2.has_pending_work()
    }

    /// Refresh GetCell/GetGenome/genome viewer after a real host `Applied`
    /// reply so replaced genomes and world summary reflect the new revision.
    pub(super) fn refresh_after_intervention_applied(&mut self, applied: &InterventionAppliedV1) {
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

    fn interventions_local_actor(&self) -> vitagene_protocol::sim_v2::ActorId {
        self.interventions.actor_id.clone()
    }

    fn interventions_refresh_capabilities(&mut self) {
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

    fn interventions_refresh_quota(&mut self) {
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

    fn interventions_refresh_proposals(&mut self) {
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

    fn interventions_refresh_provenance(&mut self) {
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

    pub(super) fn interventions_grant_action(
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

    pub(super) fn interventions_revoke_capability_action(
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

    pub(super) fn interventions_refresh_capabilities_action(&mut self, cx: &mut Context<Self>) {
        self.interventions_refresh_capabilities();
        cx.notify();
    }

    pub(super) fn interventions_refresh_quota_action(&mut self, cx: &mut Context<Self>) {
        self.interventions_refresh_quota();
        cx.notify();
    }

    pub(super) fn interventions_refresh_proposals_action(&mut self, cx: &mut Context<Self>) {
        self.interventions_refresh_proposals();
        cx.notify();
    }

    pub(super) fn interventions_refresh_provenance_action(&mut self, cx: &mut Context<Self>) {
        self.interventions_refresh_provenance();
        cx.notify();
    }

    pub(super) fn interventions_prepare_action(&mut self, cx: &mut Context<Self>) {
        let context = self.apply_world_context();
        let genome = self.interventions_genome_payload();
        match context {
            Some(context) => {
                let _ = self.interventions.prepare_preview(&context, genome);
            }
            None => {
                self.interventions
                    .record_block(InterventionBlock::NoContext);
            }
        }
        cx.notify();
    }

    fn interventions_genome_payload(&self) -> Option<GenomeV1> {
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

    fn interventions_genome_ready(&self) -> Option<(u32, String)> {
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

    pub(super) fn interventions_propose_action(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn interventions_approve_action(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn interventions_execute_action(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn interventions_replay_action(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn interventions_select_proposal_action(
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

    pub(super) fn interventions_revoke_proposal_action(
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

    pub(super) fn interventions_revoke_approval_action(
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

    pub(super) fn interventions_select_provenance_action(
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

    pub(super) fn handle_v2_reply(&mut self, reply: V2Reply, now: Instant) {
        if self.field_layers.has_pending(reply.request_id) {
            self.handle_field_layer_reply(reply);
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

    fn handle_interventions_reply(
        &mut self,
        op: InterventionOp,
        result: Result<V2BridgeResult, V2BridgeError>,
    ) {
        match op {
            InterventionOp::LoadCapabilities => {
                let mapped = match result {
                    Ok(V2BridgeResult::Capabilities(grants)) => Ok(grants),
                    Ok(_) => Err(unexpected_v2("list_capabilities")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_capabilities_result(mapped);
            }
            InterventionOp::LoadQuota => {
                let mapped = match result {
                    Ok(V2BridgeResult::Quota(account)) => Ok(*account),
                    Ok(_) => Err(unexpected_v2("get_quota_account")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_quota_result(mapped);
            }
            InterventionOp::LoadProposals => {
                let mapped = match result {
                    Ok(V2BridgeResult::Proposals(list)) => Ok(list),
                    Ok(_) => Err(unexpected_v2("list_proposals")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_proposals_result(mapped);
            }
            InterventionOp::LoadProvenance => {
                let mapped = match result {
                    Ok(V2BridgeResult::Provenance(rows)) => Ok(rows),
                    Ok(_) => Err(unexpected_v2("query_provenance")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_provenance_result(mapped);
            }
            InterventionOp::GrantCapability { .. } => {
                let mapped = match result {
                    Ok(V2BridgeResult::Grant(grant)) => Ok(*grant),
                    Ok(_) => Err(unexpected_v2("grant_capability")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_grant_result(mapped);
            }
            InterventionOp::RevokeCapability { .. } => {
                let mapped = match result {
                    Ok(V2BridgeResult::Ack) => Ok(()),
                    Ok(_) => Err(unexpected_v2("revoke_capability")),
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
                        .record_transport_error(unexpected_v2("propose")),
                },
                Ok(_) => self
                    .interventions
                    .record_transport_error(unexpected_v2("propose")),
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
                        .record_transport_error(unexpected_v2("approve")),
                },
                Ok(_) => self
                    .interventions
                    .record_transport_error(unexpected_v2("approve")),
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
                        .record_transport_error(unexpected_v2("execute")),
                },
                Ok(_) => self
                    .interventions
                    .record_transport_error(unexpected_v2("execute")),
                Err(error) => self.interventions.record_transport_error(error),
            },
            InterventionOp::RevokeProposal(proposal_id) => {
                let mapped = match result {
                    Ok(V2BridgeResult::Ack) => Ok(()),
                    Ok(_) => Err(unexpected_v2("revoke_proposal")),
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
                    Ok(_) => Err(unexpected_v2("revoke_approval")),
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
                    Ok(_) => Err(unexpected_v2("get_proposal")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_proposal_meta_result(mapped);
            }
            InterventionOp::GetProposalPayload(_) => {
                let mapped = match result {
                    Ok(V2BridgeResult::ProposalPayload(payload)) => Ok(*payload),
                    Ok(_) => Err(unexpected_v2("get_proposal_payload")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_proposal_payload_result(mapped);
            }
            InterventionOp::GetApproval(_) => {
                let mapped = match result {
                    Ok(V2BridgeResult::Approval(meta)) => Ok(*meta),
                    Ok(_) => Err(unexpected_v2("get_approval")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_approval_meta_result(mapped);
            }
            InterventionOp::GetProvenance(_) => {
                let mapped = match result {
                    Ok(V2BridgeResult::ProvenanceRow(row)) => Ok(*row),
                    Ok(_) => Err(unexpected_v2("get_provenance")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_provenance_row_result(mapped);
            }
            InterventionOp::GetIdempotency => {
                let mapped = match result {
                    Ok(V2BridgeResult::Idempotency(record)) => Ok(record.map(|row| *row)),
                    Ok(_) => Err(unexpected_v2("get_idempotency")),
                    Err(error) => Err(error),
                };
                self.interventions.apply_idempotency_result(mapped);
            }
        }
    }

    pub(super) fn interventions_handle_key(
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

    // ------------------------------------------------------------------
    // Overlay rendering
    // ------------------------------------------------------------------

    fn int_section(title: impl Into<SharedString>, focused: bool, color: u32) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(if focused { CYAN } else { LINE }))
            .bg(rgb(if focused { 0x0A1924 } else { PANEL_ALT }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(color))
                            .child(if focused { "▸" } else { "·" }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(color))
                            .child(title.into()),
                    ),
            )
    }

    pub(super) fn interventions_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let state = &self.interventions;
        let status = self.bridge.status();
        let tick = state.current_tick();
        let focus = state.focus;
        let mut body = div().flex().flex_col().gap_2();

        // Common status/error banner.
        if let Some(reason) = status.checkpoint_support.unavailable_reason() {
            body = body.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "⚠ {}",
                tr_fmt(lang, "interventions.checkpoint_unavailable", &[reason])
            )));
        }
        if state.host_state != SimState::Paused {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "interventions.host_running_hint")),
            );
        }
        if let Some(note) = state.status_note_key {
            body = body.child(div().text_xs().text_color(rgb(CYAN)).child(format!(
                "{} {}",
                tr(lang, "interventions.status_note"),
                tr(lang, note)
            )));
        }
        if let Some(error) = &state.error {
            let class = if error.is_policy_denied() {
                "POLICY DENIED"
            } else if error.is_core(SimErrorCode::CheckpointUnavailable) {
                "UNAVAILABLE"
            } else if error.retryable() {
                "RETRYABLE"
            } else {
                "TERMINAL"
            };
            body = body.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "⚠ {} · {class} · {} · {}",
                tr(lang, "interventions.error"),
                error.code_name(),
                sanitize_display(error.detail())
            )));
        }
        if let Some(block) = &state.block {
            let detail = block.detail();
            let text = if detail.is_empty() {
                tr(lang, block.label_key())
            } else {
                tr_fmt(lang, block.label_key(), &[&sanitize_display(&detail)])
            };
            body = body.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "✕ {} {}",
                tr(lang, "interventions.blocked"),
                text
            )));
        }

        // Policy / local actor section.
        let mut policy = Self::int_section(
            tr(lang, "interventions.capabilities"),
            focus == InterventionFocus::Policy,
            CYAN,
        )
        .child(Self::metric_row(
            tr(lang, "interventions.actor"),
            state.actor_id.as_str(),
        ));
        if state.is_default_deny(tick) {
            policy = policy.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("○ {}", tr(lang, "interventions.default_deny"))),
            );
        }
        policy = policy.child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "interventions.policy_note")),
        );
        for choice in CAPABILITY_CHOICES {
            let capability = choice.capability;
            let cap_status = state.capability_status(capability, tick);
            let glyph = cap_status.glyph();
            let status_text = tr(lang, cap_status.label_key());
            let active = cap_status == CapabilityUiStatus::Active;
            let row = div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .py_1()
                .border_b_1()
                .border_color(rgb(LINE))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .min_w(px(0.0))
                        .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                            "{glyph} {} · {status_text}",
                            tr(lang, choice.label_key)
                        )))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(capability)),
                )
                .child(Self::compact_button(
                    "int-grant",
                    format!("{} {}", "＋", tr(lang, "interventions.cap_grant")),
                    active,
                    CYAN,
                    cx,
                    move |this, _w, cx| this.interventions_grant_action(capability, cx),
                ));
            policy = policy.child(row);
        }
        policy = policy.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(Self::compact_button(
                    "int-refresh-caps",
                    tr(lang, "interventions.cap_refresh"),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| this.interventions_refresh_capabilities_action(cx),
                ))
                .child(Self::compact_button(
                    "int-refresh-quota",
                    tr(lang, "interventions.quota_refresh"),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| this.interventions_refresh_quota_action(cx),
                )),
        );
        policy = policy.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
            "{}: {}",
            tr(lang, "interventions.cap_grants"),
            state.actor_grants().len()
        )));
        let grants: Vec<StoredPolicyGrant> = state.actor_grants().into_iter().cloned().collect();
        if grants.is_empty() {
            policy = policy.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.cap_none")),
            );
        } else {
            for grant in grants {
                let grant_id = grant.grant.grant_id.clone();
                let state_label = grant.state.as_str();
                let uses_text = match grant.grant.max_uses {
                    Some(max) => tr_fmt(
                        lang,
                        "interventions.cap_uses",
                        &[&grant.uses.to_string(), &max.to_string()],
                    ),
                    None => tr_fmt(
                        lang,
                        "interventions.cap_uses",
                        &[&grant.uses.to_string(), "∞"],
                    ),
                };
                let expires_text = tr_fmt(
                    lang,
                    "interventions.cap_expires",
                    &[&grant.grant.expires_at_tick.to_string()],
                );
                policy = policy.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .py_1()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .min_w(px(0.0))
                                .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                                    "{} · {} · {} · {}",
                                    grant.grant.capability, state_label, uses_text, expires_text
                                )))
                                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                    "{} {}…",
                                    tr(lang, "interventions.provenance_id"),
                                    short_hex(&grant.grant.grant_id, 16)
                                ))),
                        )
                        .child(Self::compact_button(
                            "int-revoke-grant",
                            tr(lang, "interventions.cap_revoke"),
                            false,
                            AMBER,
                            cx,
                            move |this, _w, cx| {
                                this.interventions_revoke_capability_action(grant_id.clone(), cx)
                            },
                        )),
                );
            }
        }
        policy = policy.child(Self::metric_row(
            tr(lang, "interventions.quota"),
            match &state.quota {
                Some(account) => tr_fmt(
                    lang,
                    "interventions.quota_value",
                    &[
                        &account.consumed.to_string(),
                        &account.reserved.to_string(),
                        &account
                            .soft_limit
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "—".to_owned()),
                        &account
                            .hard_limit
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "—".to_owned()),
                    ],
                ),
                None => tr(lang, "interventions.quota_none"),
            },
        ));
        body = body.child(policy);

        // Draft / review section.
        let draft = &state.draft;
        let mut draft_section = Self::int_section(
            tr(lang, "interventions.draft"),
            focus == InterventionFocus::Draft,
            CYAN,
        )
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "interventions.draft_note")),
        );
        if let Some(context) = &state.context {
            draft_section = draft_section.child(Self::metric_row(
                tr(lang, "interventions.context"),
                format!(
                    "world {}… · branch {}… · epoch {} · tick {} · rev {}",
                    short_hex(&context.world_id.to_hex(), 8),
                    short_hex(&context.branch_id.to_hex(), 8),
                    context.world_epoch,
                    context.expected_tick,
                    context.expected_revision
                ),
            ));
        } else {
            draft_section = draft_section.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "interventions.context_none")),
            );
        }
        let kind_buttons = InterventionKindChoice::ALL
            .into_iter()
            .map(|kind| {
                let active = draft.kind == kind;
                Self::compact_button(
                    match kind {
                        InterventionKindChoice::InjectGenome => "int-kind-inject",
                        InterventionKindChoice::ReplaceGenomeResetVm => "int-kind-replace",
                        InterventionKindChoice::EditEnvironment => "int-kind-edit",
                    },
                    format!(
                        "{} {}",
                        if active { "▸" } else { "·" },
                        tr(lang, kind.label_key())
                    ),
                    active,
                    CYAN,
                    cx,
                    move |this, _w, cx| {
                        this.interventions.select_kind(kind);
                        cx.notify();
                    },
                )
            })
            .collect::<Vec<_>>();
        draft_section = draft_section.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!("{}:", tr(lang, "interventions.kind"))),
                )
                .children(kind_buttons),
        );
        let origin_buttons = draft
            .kind
            .allowed_origins()
            .iter()
            .map(|origin| {
                let origin = *origin;
                let active = draft.selection_origin == origin;
                let key = match origin {
                    SelectionOriginV1::UserDirected => "interventions.origin.user",
                    SelectionOriginV1::Mixed => "interventions.origin.mixed",
                    SelectionOriginV1::ScenarioDirected => "interventions.origin.scenario",
                    _ => "interventions.origin.user",
                };
                Self::compact_button(
                    match origin {
                        SelectionOriginV1::UserDirected => "int-origin-user",
                        SelectionOriginV1::Mixed => "int-origin-mixed",
                        _ => "int-origin-scenario",
                    },
                    format!("{} {}", if active { "▸" } else { "·" }, tr(lang, key)),
                    active,
                    CYAN,
                    cx,
                    move |this, _w, cx| {
                        let _ = this.interventions.select_origin(origin);
                        cx.notify();
                    },
                )
            })
            .collect::<Vec<_>>();
        draft_section = draft_section.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!("{}:", tr(lang, "interventions.origin"))),
                )
                .children(origin_buttons),
        );
        if draft.kind == InterventionKindChoice::EditEnvironment {
            let op_buttons = crate::interventions::EnvironmentOpDraftKind::ALL
                .into_iter()
                .map(|op| {
                    let active = draft.env_op == op;
                    Self::compact_button(
                        match op {
                            crate::interventions::EnvironmentOpDraftKind::SetLightChunk => {
                                "int-env-light"
                            }
                            crate::interventions::EnvironmentOpDraftKind::ApplyMatterPulse => {
                                "int-env-matter"
                            }
                        },
                        format!(
                            "{} {}",
                            if active { "▸" } else { "·" },
                            tr(lang, op.label_key())
                        ),
                        active,
                        CYAN,
                        cx,
                        move |this, _w, cx| {
                            this.interventions.select_env_op(op);
                            cx.notify();
                        },
                    )
                })
                .collect::<Vec<_>>();
            draft_section = draft_section.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(format!("{}:", tr(lang, "interventions.env_op"))),
                    )
                    .children(op_buttons),
            );
        }
        if draft.kind != InterventionKindChoice::EditEnvironment {
            let source_text = match self.interventions_genome_ready() {
                Some((isa, digest)) => tr_fmt(
                    lang,
                    "interventions.genome_source_lab_ready",
                    &[&format!("ISA v{isa} · {}…", short_hex(&digest, 24))],
                ),
                None => tr(lang, "interventions.genome_source_missing"),
            };
            draft_section = draft_section.child(
                div()
                    .text_xs()
                    .text_color(rgb(
                        if source_text == tr(lang, "interventions.genome_source_missing") {
                            AMBER
                        } else {
                            TEAL
                        },
                    ))
                    .child(format!(
                        "{}: {source_text}",
                        tr(lang, "interventions.genome_source")
                    )),
            );
        }
        let active_field = state.active_field_or_first();
        for field in InterventionField::for_kind(draft.kind).iter().copied() {
            let focused_field = focus == InterventionFocus::Draft && active_field == Some(field);
            let value = draft.field(field);
            draft_section = draft_section.child(
                div()
                    .id(field.label_key())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_1()
                    .py(scaled_rem(2.0))
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if focused_field { CYAN } else { LINE }))
                    .bg(rgb(if focused_field { 0x0E2635 } else { PANEL }))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{} {}",
                        if focused_field { "▸" } else { "·" },
                        tr(lang, field.label_key())
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(if value.is_empty() {
                                "—".to_owned()
                            } else {
                                sanitize_display(value)
                            }),
                    ),
            );
        }
        draft_section = draft_section.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(Self::compact_button(
                    "int-prepare",
                    tr(lang, "interventions.prepare"),
                    state.preview.is_some(),
                    CYAN,
                    cx,
                    |this, _w, cx| this.interventions_prepare_action(cx),
                ))
                .child(Self::compact_button(
                    "int-refresh-context",
                    tr(lang, "interventions.refresh_context"),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| {
                        this.interventions_sync_context();
                        cx.notify();
                    },
                )),
        );
        body = body.child(draft_section);

        // Review + flow section.
        let mut flow = Self::int_section(
            tr(lang, "interventions.review"),
            focus == InterventionFocus::Flow,
            CYAN,
        );
        if let Some(preview) = &state.preview {
            let diff = &preview.diff;
            flow = flow
                .child(Self::metric_row(
                    tr(lang, "interventions.preview_kind"),
                    tr(lang, preview.kind.label_key()),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.preview_hash"),
                    preview.content_hash.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.preview_idempotency"),
                    preview.idempotency_key.as_str(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.preview_preconditions"),
                    format!(
                        "tick {} · rev {} · epoch {}",
                        preview.preconditions.expected_tick,
                        preview.preconditions.expected_revision,
                        preview.preconditions.world_epoch
                    ),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.preview_target"),
                    diff.target.clone(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.preview_origin"),
                    diff.selection_origin.name(),
                ));
            if let Some(before) = diff.genome_before {
                flow = flow.child(Self::metric_row(
                    tr(lang, "interventions.preview_genome_before"),
                    before.to_hex(),
                ));
            }
            if let Some(after) = diff.genome_after {
                flow = flow.child(Self::metric_row(
                    tr(lang, "interventions.preview_genome_after"),
                    after.to_hex(),
                ));
            }
            if let Some(placement) = diff.placement {
                flow = flow.child(Self::metric_row(
                    tr(lang, "interventions.preview_placement"),
                    format!(
                        "({}, {}, {})",
                        placement.x_q16_16, placement.y_q16_16, placement.orientation_q16_16
                    ),
                ));
            }
            flow = flow.child(Self::metric_row(
                tr(lang, "interventions.preview_external_delta"),
                format!(
                    "matter {} raw · energy {} raw",
                    diff.external_delta.matter_raw, diff.external_delta.energy_raw
                ),
            ));
            if let Some(operation) = &diff.operation {
                flow = flow.child(Self::metric_row(
                    tr(lang, "interventions.preview_operation"),
                    operation.clone(),
                ));
            }
            if let Some(label) = &diff.audit_label {
                flow = flow.child(Self::metric_row(
                    tr(lang, "interventions.preview_audit_label"),
                    label.clone(),
                ));
            }
            for note in &diff.notes {
                flow = flow.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!("· {}", tr(lang, note))),
                );
            }
        } else {
            flow = flow.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.review_none")),
            );
        }

        // Step 1: propose.
        let propose_pending = state.is_pending(|op| matches!(op, InterventionOp::Propose));
        let mut propose_section =
            Self::int_section(tr(lang, "interventions.step_propose"), false, AMBER);
        let propose_status = if propose_pending {
            format!("◇ {}", tr(lang, "interventions.propose_pending"))
        } else if let Some(proposal) = &state.proposal {
            format!("✓ {}…", short_hex(&proposal.proposal_id.to_hex(), 12))
        } else {
            tr(lang, "interventions.proposal_none")
        };
        propose_section = propose_section.child(
            div()
                .text_xs()
                .text_color(rgb(if state.proposal.is_some() {
                    TEAL
                } else {
                    AMBER
                }))
                .child(propose_status),
        );
        propose_section = propose_section.child(Self::compact_button(
            "int-propose",
            tr(lang, "interventions.propose"),
            state.preview.is_some() && !propose_pending,
            CYAN,
            cx,
            |this, _w, cx| this.interventions_propose_action(cx),
        ));
        if let Some(proposal) = &state.proposal {
            let proposal_state = state
                .proposal_meta
                .as_ref()
                .map(|meta| meta.state.as_str().to_owned())
                .unwrap_or_else(|| "—".to_owned());
            let expiry = state
                .proposal_meta
                .as_ref()
                .map(|meta| meta.expires_at_tick.to_string())
                .unwrap_or_else(|| tr(lang, "interventions.proposal_expiry_unknown"));
            propose_section = propose_section
                .child(Self::metric_row(
                    tr(lang, "interventions.proposal_id"),
                    proposal.proposal_id.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.proposal_content_hash"),
                    proposal.content_hash.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.proposal_state"),
                    proposal_state,
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.proposal_expires"),
                    expiry,
                ))
                .child(Self::compact_button(
                    "int-revoke-proposal",
                    tr(lang, "interventions.proposal_revoke"),
                    false,
                    AMBER,
                    cx,
                    {
                        let proposal_id = proposal.proposal_id;
                        move |this, _w, cx| {
                            this.interventions_revoke_proposal_action(proposal_id, cx)
                        }
                    },
                ));
        }
        flow = flow.child(propose_section);

        // Step 2: trusted approval.
        let approve_pending = state.is_pending(|op| matches!(op, InterventionOp::Approve));
        let mut approve_section =
            Self::int_section(tr(lang, "interventions.step_approve"), false, AMBER).child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.approve_note")),
            );
        if approve_pending {
            approve_section = approve_section.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("◇ {}", tr(lang, "interventions.approve_pending"))),
            );
        }
        let can_approve = state.proposal.is_some()
            && state.approval.is_none()
            && !approve_pending
            && !propose_pending;
        approve_section = approve_section.child(Self::compact_button(
            "int-approve",
            tr(lang, "interventions.approve"),
            can_approve,
            CYAN,
            cx,
            |this, _w, cx| this.interventions_approve_action(cx),
        ));
        if let Some(approval) = &state.approval {
            let approval_status = if state.approval_consumed {
                format!("■ {}", tr(lang, "interventions.approval_consumed"))
            } else if approval.is_expired_at(tick) {
                format!(
                    "⚠ {}",
                    tr_fmt(
                        lang,
                        "interventions.approval_expired",
                        &[&approval.expires_at_tick.to_string()]
                    )
                )
            } else {
                format!("✓ single_use={} · tick {}", approval.single_use, tick)
            };
            approve_section = approve_section
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(
                            if state.approval_consumed || approval.is_expired_at(tick) {
                                AMBER
                            } else {
                                TEAL
                            },
                        ))
                        .child(approval_status),
                )
                .child(Self::metric_row(
                    tr(lang, "interventions.approval_id"),
                    approval.approval_id.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.approval_approver"),
                    approval.approver.as_str(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.approval_window"),
                    format!("{} / {}", approval.issued_at_tick, approval.expires_at_tick),
                ))
                .child(Self::compact_button(
                    "int-revoke-approval",
                    tr(lang, "interventions.approval_revoke"),
                    false,
                    AMBER,
                    cx,
                    {
                        let approval_id = approval.approval_id;
                        move |this, _w, cx| {
                            this.interventions_revoke_approval_action(approval_id, cx)
                        }
                    },
                ));
        } else {
            approve_section = approve_section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.approval_none")),
            );
        }
        flow = flow.child(approve_section);

        // Step 3: execute / replay.
        let execute_pending = state.is_pending(|op| matches!(op, InterventionOp::Execute));
        let replay_pending = state.is_pending(|op| matches!(op, InterventionOp::ReplayExecute));
        let mut execute_section =
            Self::int_section(tr(lang, "interventions.step_execute"), false, AMBER).child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.execute_note")),
            );
        let execute_status = if state.applied.is_some() {
            if state.applied_replayed {
                format!("✓ {}", tr(lang, "interventions.applied_replayed"))
            } else {
                format!("✓ {}", tr(lang, "interventions.applied"))
            }
        } else if execute_pending {
            format!("◇ {}", tr(lang, "interventions.execute_pending"))
        } else if replay_pending {
            format!("◇ {}", tr(lang, "interventions.replay_pending"))
        } else {
            tr(lang, "interventions.applied_none")
        };
        execute_section = execute_section.child(
            div()
                .text_xs()
                .text_color(rgb(if state.applied.is_some() { TEAL } else { AMBER }))
                .child(execute_status),
        );
        let can_execute = state.preview.is_some()
            && state.proposal.is_some()
            && state.approval.is_some()
            && !state.approval_consumed
            && state.applied.is_none()
            && !execute_pending
            && !replay_pending;
        execute_section = execute_section.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(Self::compact_button(
                    "int-execute",
                    tr(lang, "interventions.execute"),
                    can_execute,
                    AMBER,
                    cx,
                    |this, _w, cx| this.interventions_execute_action(cx),
                ))
                .child(Self::compact_button(
                    "int-replay",
                    tr(lang, "interventions.replay"),
                    state.applied.is_some()
                        && state.execute_request.is_some()
                        && !execute_pending
                        && !replay_pending,
                    CYAN,
                    cx,
                    |this, _w, cx| this.interventions_replay_action(cx),
                )),
        );
        if let Some(applied) = &state.applied {
            execute_section = execute_section
                .child(Self::metric_row(
                    tr(lang, "interventions.applied_provenance"),
                    applied.provenance_kind.name(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.applied_outcome"),
                    applied_outcome_text(lang, &applied.outcome),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.applied_delta"),
                    format!(
                        "matter {} raw · energy {} raw",
                        applied.external_delta.matter_raw, applied.external_delta.energy_raw
                    ),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.applied_natural"),
                    tr(lang, "interventions.applied_natural_false"),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.applied_checkpoint_before"),
                    applied.checkpoint_before.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.applied_checkpoint_after"),
                    applied.checkpoint_after.to_hex(),
                ));
            if let Some(record) = &state.idempotency_record {
                execute_section = execute_section.child(Self::metric_row(
                    "idempotency",
                    format!(
                        "key {} · proposal {}… · approval {}… · actor {}",
                        record.key.as_str(),
                        record
                            .proposal_id
                            .map(|id| short_hex(&id.to_hex(), 12))
                            .unwrap_or_else(|| "—".to_owned()),
                        record
                            .approval_id
                            .map(|id| short_hex(&id.to_hex(), 12))
                            .unwrap_or_else(|| "—".to_owned()),
                        record
                            .actor_id
                            .as_ref()
                            .map(|actor| actor.as_str())
                            .unwrap_or("—")
                    ),
                ));
            }
        }
        execute_section = execute_section.child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "interventions.rejection_unchanged")),
        );
        flow = flow.child(execute_section);
        body = body.child(flow);

        // Proposals / known approvals lists.
        let mut proposals = Self::int_section(
            tr(lang, "interventions.proposals"),
            focus == InterventionFocus::Proposals,
            TEAL,
        )
        .child(Self::compact_button(
            "int-refresh-proposals",
            tr(lang, "interventions.proposals_refresh"),
            false,
            CYAN,
            cx,
            |this, _w, cx| this.interventions_refresh_proposals_action(cx),
        ));
        if state.proposals_loading {
            proposals = proposals.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.proposals_loading")),
            );
        }
        if state.proposals.is_empty() {
            proposals = proposals.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.proposals_empty")),
            );
        } else {
            for row in state.proposals.clone() {
                let id = row.proposal_id;
                let state_glyph = match row.state {
                    vitagene_persistence::ProposalState::Open => "○",
                    vitagene_persistence::ProposalState::Consumed => "✓",
                    vitagene_persistence::ProposalState::Revoked => "✕",
                    vitagene_persistence::ProposalState::Expired => "⚠",
                };
                let selected = state.selected_proposal == Some(id);
                let proposal_short = format!("{}…", short_hex(&row.proposal_id.to_hex(), 12));
                let row_div = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .py_1()
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .min_w(px(0.0))
                            .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                                "{} {} · kind {} · {} · expires tick {}",
                                if selected { "▸" } else { state_glyph },
                                row.state.as_str().to_uppercase(),
                                row.intervention_kind,
                                proposal_short,
                                row.expires_at_tick
                            )))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "hash {} · idem {}",
                                short_hex(&row.content_hash.to_hex(), 20),
                                row.idempotency_key.as_str()
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(Self::compact_button(
                                "int-select-proposal",
                                tr(lang, "interventions.proposal_select"),
                                selected,
                                CYAN,
                                cx,
                                move |this, _w, cx| {
                                    this.interventions_select_proposal_action(id, cx)
                                },
                            ))
                            .child(Self::compact_button(
                                "int-revoke-proposal-row",
                                tr(lang, "interventions.proposal_revoke"),
                                false,
                                AMBER,
                                cx,
                                move |this, _w, cx| {
                                    this.interventions_revoke_proposal_action(id, cx)
                                },
                            )),
                    );
                proposals = proposals.child(row_div);
            }
        }
        if let Some(payload) = &state.selected_payload {
            proposals = proposals
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(CYAN))
                        .child(tr(lang, "interventions.proposal_selected")),
                )
                .child(Self::metric_row(
                    tr(lang, "interventions.proposal_id"),
                    payload.proposal_id.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.proposal_content_hash"),
                    payload.content_hash.to_hex(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.proposal_diff"),
                    selected_payload_summary(payload),
                ));
        } else if state.selected_proposal.is_some() {
            proposals = proposals.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.proposal_payload_loading")),
            );
        } else {
            proposals = proposals.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.proposal_payload_none")),
            );
        }
        proposals = proposals.child(
            div()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(CYAN))
                .child(tr(lang, "interventions.approvals_known")),
        );
        if state.known_approvals.is_empty() {
            proposals = proposals.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.approvals_none")),
            );
        } else {
            for approval in state.known_approvals.clone() {
                let approval_short = format!(
                    "{}…",
                    short_hex(&approval.approval.approval_id.to_hex(), 12)
                );
                proposals = proposals.child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "{} · {} · approver {} · tick {}/{} · single_use={}",
                    approval.state.as_str().to_uppercase(),
                    approval_short,
                    approval.approval.approver.as_str(),
                    approval.approval.issued_at_tick,
                    approval.approval.expires_at_tick,
                    approval.approval.single_use
                )));
            }
        }
        body = body.child(proposals);

        // Read-only provenance/audit section.
        let mut provenance = Self::int_section(
            tr(lang, "interventions.provenance"),
            focus == InterventionFocus::Provenance,
            TEAL,
        )
        .child(Self::compact_button(
            "int-refresh-provenance",
            tr(lang, "interventions.provenance_refresh"),
            false,
            CYAN,
            cx,
            |this, _w, cx| this.interventions_refresh_provenance_action(cx),
        ));
        if state.provenance_loading {
            provenance = provenance.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.provenance_loading")),
            );
        }
        if state.provenance.is_empty() {
            provenance = provenance.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.provenance_empty")),
            );
        } else {
            for row in state.provenance.clone() {
                let row_id = row.id;
                let selected = state.selected_provenance == Some(row_id);
                provenance = provenance.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .py_1()
                        .border_b_1()
                        .border_color(rgb(LINE))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .min_w(px(0.0))
                                .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                                    "{} #{} · {} · actor {} · tick {} / rev {}",
                                    if selected { "▸" } else { "·" },
                                    row.id,
                                    row.record.provenance_kind.name(),
                                    row.record.actor_id.as_str(),
                                    row.record.applied_at_tick,
                                    row.record.revision
                                )))
                                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                    "proposal {}… · approval {}… · delta m{} e{} · {}",
                                    short_hex(&row.record.proposal_id.to_hex(), 12),
                                    short_hex(&row.record.approval.approval_id.to_hex(), 12),
                                    row.record.external_delta.matter_raw,
                                    row.record.external_delta.energy_raw,
                                    row.record.selection_origin.name()
                                ))),
                        )
                        .child(Self::compact_button(
                            "int-provenance-detail",
                            tr(lang, "interventions.provenance_select"),
                            selected,
                            CYAN,
                            cx,
                            move |this, _w, cx| {
                                this.interventions_select_provenance_action(row_id, cx)
                            },
                        )),
                );
            }
        }
        if let Some(row) = state
            .selected_provenance
            .and_then(|row_id| state.provenance_by_id(row_id))
        {
            provenance = provenance.child(Self::metric_row(
                tr(lang, "interventions.provenance_id"),
                row.id.to_string(),
            ));
            provenance = provenance
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_actor"),
                    format!(
                        "{} ({}) · {}",
                        row.record.actor_id.as_str(),
                        row.record.actor_kind.name(),
                        client_identity_text(&row.record.client_identity)
                    ),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_refs"),
                    format!(
                        "{} / {}",
                        row.record.proposal_id.to_hex(),
                        row.record.approval.approval_id.to_hex()
                    ),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_hashes"),
                    format!(
                        "{} / {}",
                        row.record.content_hash.to_hex(),
                        row.record.idempotency_key.as_str()
                    ),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_tick"),
                    format!("{} / {}", row.record.applied_at_tick, row.record.revision),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_origin"),
                    row.record.selection_origin.name(),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_delta"),
                    format!(
                        "matter {} raw · energy {} raw",
                        row.record.external_delta.matter_raw, row.record.external_delta.energy_raw
                    ),
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_skill"),
                    match &row.record.skill {
                        Some(skill) => format!(
                            "{}@{}",
                            skill.skill_id.as_str(),
                            skill.version.as_deref().unwrap_or("—")
                        ),
                        None => tr(lang, "interventions.none"),
                    },
                ))
                .child(Self::metric_row(
                    tr(lang, "interventions.provenance_natural"),
                    tr(lang, "interventions.provenance_natural_false"),
                ));
            let checkpoint_text = match state.checkpoints_for_proposal(row.record.proposal_id) {
                Some((before, after)) => format!("{} / {}", before.to_hex(), after.to_hex()),
                None => tr(lang, "interventions.provenance_checkpoints_unknown"),
            };
            provenance = provenance.child(Self::metric_row(
                tr(lang, "interventions.provenance_checkpoints"),
                checkpoint_text,
            ));
        } else {
            provenance = provenance.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "interventions.provenance_none")),
            );
        }
        provenance = provenance.child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "interventions.secrets_note")),
        );
        body = body.child(provenance);

        // Keyboard hint.
        body = body.child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child("Tab: focus section · ↑/↓: draft field · Enter: prepare · Esc: close"),
        );

        let card = div()
            .id("interventions-overlay")
            .w(relative(0.92))
            .max_w(scaled_rem(1380.0))
            .max_h(scaled_rem(920.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .overflow_y_scroll()
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(CYAN))
                                    .child(tr(lang, "interventions.title")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(tr(lang, "interventions.subtitle")),
                            ),
                    )
                    .child(Self::compact_button(
                        "int-close",
                        tr(lang, "interventions.close"),
                        false,
                        CYAN,
                        cx,
                        |this, _w, cx| this.close_overlay(cx),
                    )),
            )
            .child(body);
        Self::modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }
}

fn applied_outcome_text(lang: Language, outcome: &InterventionOutcomeV1) -> String {
    match outcome {
        InterventionOutcomeV1::InjectedGenome { cell_id, genome } => format!(
            "{}: {} · {} {}…",
            tr(lang, "interventions.kind.inject_genome"),
            cell_id,
            tr(lang, "interventions.applied_genome"),
            short_hex(&genome.digest.to_hex(), 20)
        ),
        InterventionOutcomeV1::ReplacedGenomeResetVm {
            cell_id,
            previous_genome,
            new_genome,
        } => format!(
            "{}: {} · {} {}… → {}…",
            tr(lang, "interventions.kind.replace_genome"),
            cell_id,
            tr(lang, "interventions.applied_genome"),
            short_hex(&previous_genome.digest.to_hex(), 16),
            short_hex(&new_genome.digest.to_hex(), 16)
        ),
        InterventionOutcomeV1::EditedEnvironment {
            operation_count,
            audit_label,
        } => format!(
            "{}: {} ops · label {}",
            tr(lang, "interventions.kind.edit_environment"),
            operation_count,
            sanitize_display(audit_label)
        ),
    }
}

fn client_identity_text(identity: &vitagene_protocol::sim_v2::ClientIdentityV1) -> String {
    match identity {
        vitagene_protocol::sim_v2::ClientIdentityV1::Claimed(actor) => {
            format!("claimed {}", actor.as_str())
        }
        vitagene_protocol::sim_v2::ClientIdentityV1::Verified { actor, verifier } => {
            format!("verified {} by {}", actor.as_str(), verifier.as_str())
        }
    }
}

fn selected_payload_summary(payload: &vitagene_protocol::sim_v2::InterventionProposalV1) -> String {
    match &payload.intervention {
        InterventionKindV1::InjectGenome(params) => format!(
            "InjectGenome · placement ({}, {}, {}) · matter {} raw · energy {} raw · genome {}… · origin {}",
            params.placement.x_q16_16,
            params.placement.y_q16_16,
            params.placement.orientation_q16_16,
            params.initial_matter_raw,
            params.initial_energy_raw,
            short_hex(&params.genome.genome_hash().to_hex(), 20),
            params.selection_origin.name()
        ),
        InterventionKindV1::ReplaceGenomeResetVm(params) => format!(
            "ReplaceGenomeResetVm · cell {} · before {}… → after {}… · origin {}",
            params.cell_id,
            short_hex(&params.expected_current_genome.digest.to_hex(), 20),
            short_hex(&params.replacement_genome.genome_hash().to_hex(), 20),
            params.selection_origin.name()
        ),
        InterventionKindV1::EditEnvironment(params) => format!(
            "EditEnvironment · {} ops · delta m{} e{} · label {} · origin {}",
            params.operations.len(),
            params.declared_external_delta.matter_raw,
            params.declared_external_delta.energy_raw,
            sanitize_display(&params.audit_label),
            params.selection_origin.name()
        ),
    }
}
