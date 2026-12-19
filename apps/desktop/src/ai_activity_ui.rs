//! GPUI rendering and desktop wiring for the AI Activity & provenance overlay
//! (VIT-73). Transport requests go through `SimBridge`; state transitions live
//! in [`crate::ai_activity`].

use super::*;

use vitagene_protocol::sim::SimErrorCode;
use vitagene_protocol::sim_v2::{
    ActorId, ApprovalId, ProposalId, SimV2ReplyBodyV1, SimV2ReplyResultV1,
};
use vitagene_scheduler::{CAP_INTERVENTION_EXECUTE, CAP_INTERVENTION_PROPOSE};

use crate::ai_activity::{
    AiActivityBlock, AiActivityEntryKind, AiActivityFocus, AiActivityPending, AiActivityState,
    AiActivityTab, AiLoadState, ProposalReview, approval_expiry_countdown, provenance_summary,
    short_hex,
};
use crate::i18n::{sanitize_display, tr};
use crate::interventions::LOCAL_ACTOR_ID;
use crate::sim_bridge::{AiActivityResult, V2BridgeError, V2BridgeResult, V2Reply};

impl VitageneDesktop {
    pub(super) fn open_ai_activity(&mut self, cx: &mut Context<Self>) {
        if self.ui.overlay == Overlay::AiActivity {
            self.ui.close_overlay();
            cx.notify();
            return;
        }
        self.ai_activity.tab = self.ui.ai_activity_tab;
        self.ai_activity.focus = self.ui.ai_activity_focus;
        self.ai_activity.actor_filter = if self.ui.ai_activity_actor_filter.is_empty() {
            None
        } else {
            Some(self.ui.ai_activity_actor_filter.clone())
        };
        self.ai_activity.kind_filter = self.ui.ai_activity_kind_filter;
        self.ai_activity.branch_scoped = self.ui.ai_activity_branch_scoped;
        self.ai_activity.tick_window = self.ui.ai_activity_tick_window;
        self.ai_activity_sync_context();
        self.ai_activity_seed_session_knowledge();
        self.ui.open_overlay(Overlay::AiActivity);
        self.ai_activity_request_all();
        cx.notify();
    }

    fn ai_activity_seed_session_knowledge(&mut self) {
        for approval in &self.interventions.known_approvals {
            self.ai_activity
                .track_approval_id(approval.approval.approval_id);
        }
        if let Some(approval) = &self.interventions.approval {
            self.ai_activity.track_approval_id(approval.approval_id);
        }
        for applied in &self.interventions.applied_history {
            self.ai_activity.note_session_checkpoint(
                applied.proposal_id,
                applied.checkpoint_before,
                applied.checkpoint_after,
            );
        }
    }

    pub(super) fn ai_activity_sync_context(&mut self) {
        let status = self.bridge.status();
        let (available, reason) = match &status.checkpoint_support {
            crate::sim_bridge::CheckpointSupport::Available { .. } => (true, None),
            crate::sim_bridge::CheckpointSupport::Unavailable(reason) => {
                (false, Some(reason.clone()))
            }
        };
        self.ai_activity.observe_context(
            status.world_id,
            status.branch_id,
            status.world_epoch,
            status.tick,
            status.state,
            available,
            reason,
        );
    }

    fn ai_activity_persist_prefs(&mut self) {
        self.ui.ai_activity_tab = self.ai_activity.tab;
        self.ui.ai_activity_focus = self.ai_activity.focus;
        self.ui.ai_activity_actor_filter =
            self.ai_activity.actor_filter.clone().unwrap_or_default();
        self.ui.ai_activity_kind_filter = self.ai_activity.kind_filter;
        self.ui.ai_activity_branch_scoped = self.ai_activity.branch_scoped;
        self.ui.ai_activity_tick_window = self.ai_activity.tick_window;
    }

    pub(super) fn ai_activity_has_pending_work(&self) -> bool {
        self.ai_activity.has_pending_work()
            || (self.ui.overlay == Overlay::AiActivity && self.ai_activity.refresh_needed)
    }

    pub(super) fn ai_activity_drive(&mut self) {
        self.ai_activity_sync_context();
        if self.ui.overlay != Overlay::AiActivity {
            return;
        }
        if self.ai_activity.take_refresh_needed() {
            self.ai_activity_request_all();
            return;
        }
        if self.ai_activity.world_id.is_none() || self.ai_activity.branch_id.is_none() {
            return;
        }
        // Read-only payload preload for the selected proposal (never approves).
        if let Some(proposal_id) = self.ai_activity.selected_proposal
            && !self.ai_activity.payloads.contains_key(&proposal_id)
            && self.ai_activity.payload_loading != Some(proposal_id)
            && !self.ai_activity.has_pending_kind(
                |op| matches!(op, AiActivityPending::LoadPayload(id) if *id == proposal_id),
            )
        {
            self.ai_activity_request_payload(proposal_id);
        }
        // Incremental known-approval lookups (provenance/session ids).
        let desired_approvals = self.ai_activity.desired_approval_ids();
        if desired_approvals != self.ai_activity.requested_approval_ids
            && !self
                .ai_activity
                .has_pending_kind(|op| matches!(op, AiActivityPending::LoadApprovals))
        {
            if desired_approvals.is_empty() {
                if self.ai_activity.repo_available {
                    self.ai_activity.approvals.clear();
                    self.ai_activity.approval_missing.clear();
                    self.ai_activity.approvals_state = AiLoadState::Empty;
                    self.ai_activity.requested_approval_ids.clear();
                }
            } else {
                self.ai_activity_request_approvals();
            }
        }
        // Incremental research metadata lookups for known job ids.
        let desired_research = self.ai_activity.desired_research_ids();
        if desired_research != self.ai_activity.requested_research_ids
            && !self
                .ai_activity
                .has_pending_kind(|op| matches!(op, AiActivityPending::LoadResearch))
        {
            if desired_research.is_empty() {
                if self.ai_activity.repo_available {
                    self.ai_activity.research_jobs.clear();
                    self.ai_activity.research_missing.clear();
                    self.ai_activity.research_state = AiLoadState::Empty;
                    self.ai_activity.requested_research_ids.clear();
                }
            } else {
                self.ai_activity_request_research();
            }
        }
        // Incremental quota account/ledger lookup for known actor scopes.
        let desired_quota = self.ai_activity.desired_quota_scopes();
        if desired_quota != self.ai_activity.requested_quota_scopes
            && !self
                .ai_activity
                .has_pending_kind(|op| matches!(op, AiActivityPending::LoadQuota))
        {
            if desired_quota.is_empty() {
                if self.ai_activity.repo_available {
                    self.ai_activity.quota_accounts.clear();
                    self.ai_activity.quota_state = AiLoadState::Empty;
                    self.ai_activity.requested_quota_scopes.clear();
                }
            } else {
                self.ai_activity_request_quota();
            }
        }
    }

    fn ai_activity_request_all(&mut self) {
        self.ai_activity_sync_context();
        if self.ai_activity.world_id.is_none() || self.ai_activity.branch_id.is_none() {
            self.ai_activity.mark_refresh_needed();
            self.poll_requested = true;
            return;
        }
        self.ai_activity.clear_requested_tracking();
        self.ai_activity.provenance_offset = 0;
        self.ai_activity_request_provenance();
        self.ai_activity_request_proposals();
        self.ai_activity_request_grants();
        if self.ai_activity.repo_available && self.ai_activity.desired_approval_ids().is_empty() {
            self.ai_activity.approvals.clear();
            self.ai_activity.approval_missing.clear();
            self.ai_activity.approvals_state = AiLoadState::Empty;
        } else {
            self.ai_activity_request_approvals();
        }
        if self.ai_activity.repo_available && self.ai_activity.desired_research_ids().is_empty() {
            self.ai_activity.research_jobs.clear();
            self.ai_activity.research_missing.clear();
            self.ai_activity.research_state = AiLoadState::Empty;
        } else {
            self.ai_activity_request_research();
        }
        self.ai_activity_request_quota();
    }

    fn ai_activity_request_provenance(&mut self) {
        let query = self.ai_activity.provenance_query();
        match self.bridge.ai_activity_query_provenance(query) {
            Ok(request_id) => {
                self.ai_activity
                    .begin_pending(request_id, AiActivityPending::LoadProvenance);
                self.poll_requested = true;
            }
            Err(error) => self.ai_activity.apply_provenance_result(Err(error)),
        }
    }

    fn ai_activity_request_proposals(&mut self) {
        let (Some(world_id), Some(branch_id)) =
            (self.ai_activity.world_id, self.ai_activity.branch_id)
        else {
            self.ai_activity.mark_refresh_needed();
            self.poll_requested = true;
            return;
        };
        match self.bridge.ai_activity_list_proposals(world_id, branch_id) {
            Ok(request_id) => {
                self.ai_activity
                    .begin_pending(request_id, AiActivityPending::LoadProposals);
                self.poll_requested = true;
            }
            Err(error) => self.ai_activity.apply_proposals_result(Err(error)),
        }
    }

    fn ai_activity_request_payload(&mut self, proposal_id: ProposalId) {
        match self.bridge.ai_activity_get_proposal_payload(proposal_id) {
            Ok(request_id) => {
                self.ai_activity
                    .begin_pending(request_id, AiActivityPending::LoadPayload(proposal_id));
                self.poll_requested = true;
            }
            Err(error) => self
                .ai_activity
                .apply_payload_result(proposal_id, Err(error)),
        }
    }

    fn ai_activity_request_approvals(&mut self) {
        let ids = self.ai_activity.desired_approval_ids();
        match self.bridge.ai_activity_get_approvals(ids.clone()) {
            Ok(request_id) => {
                self.ai_activity.requested_approval_ids = ids;
                self.ai_activity
                    .begin_pending(request_id, AiActivityPending::LoadApprovals);
                self.poll_requested = true;
            }
            Err(error) => self.ai_activity.apply_approvals_result(Err(error)),
        }
    }

    fn ai_activity_request_grants(&mut self) {
        let (Some(world_id), Some(branch_id)) =
            (self.ai_activity.world_id, self.ai_activity.branch_id)
        else {
            self.ai_activity.mark_refresh_needed();
            self.poll_requested = true;
            return;
        };
        match self
            .bridge
            .ai_activity_list_policy_grants(world_id, branch_id, true)
        {
            Ok(request_id) => {
                self.ai_activity
                    .begin_pending(request_id, AiActivityPending::LoadGrants);
                self.poll_requested = true;
            }
            Err(error) => self.ai_activity.apply_grants_result(Err(error)),
        }
    }

    fn ai_activity_request_research(&mut self) {
        let ids = self.ai_activity.desired_research_ids();
        match self.bridge.ai_activity_research_metadata(ids.clone()) {
            Ok(request_id) => {
                self.ai_activity.requested_research_ids = ids;
                self.ai_activity
                    .begin_pending(request_id, AiActivityPending::LoadResearch);
                self.poll_requested = true;
            }
            Err(error) => self.ai_activity.apply_research_result(Err(error)),
        }
    }

    fn ai_activity_request_quota(&mut self) {
        let scopes = self.ai_activity.desired_quota_scopes();
        match self.bridge.ai_activity_quota_snapshot(scopes.clone()) {
            Ok(request_id) => {
                self.ai_activity.requested_quota_scopes = scopes;
                self.ai_activity
                    .begin_pending(request_id, AiActivityPending::LoadQuota);
                self.poll_requested = true;
            }
            Err(error) => self.ai_activity.apply_quota_result(Err(error)),
        }
    }

    pub(super) fn ai_activity_refresh_action(&mut self, cx: &mut Context<Self>) {
        self.ai_activity_request_all();
        self.ai_activity_persist_prefs();
        cx.notify();
    }

    pub(super) fn ai_activity_next_page_action(&mut self, cx: &mut Context<Self>) {
        if self.ai_activity.next_page() {
            self.ai_activity_request_provenance();
        }
        cx.notify();
    }

    pub(super) fn ai_activity_prev_page_action(&mut self, cx: &mut Context<Self>) {
        if self.ai_activity.prev_page() {
            self.ai_activity_request_provenance();
        }
        cx.notify();
    }

    pub(super) fn ai_activity_select_proposal_action(
        &mut self,
        proposal_id: ProposalId,
        cx: &mut Context<Self>,
    ) {
        self.ai_activity.selected_proposal = Some(proposal_id);
        self.ai_activity.block = None;
        if !self.ai_activity.payloads.contains_key(&proposal_id) {
            self.ai_activity_request_payload(proposal_id);
        }
        cx.notify();
    }

    pub(super) fn ai_activity_review_selected_action(&mut self, cx: &mut Context<Self>) {
        if let Some(proposal_id) = self.ai_activity.selected_proposal {
            self.ai_activity.payloads.remove(&proposal_id);
            self.ai_activity_request_payload(proposal_id);
        }
        cx.notify();
    }

    pub(super) fn ai_activity_approve_selected_action(&mut self, cx: &mut Context<Self>) {
        self.ai_activity_sync_context();
        let tick = self.ai_activity.current_tick;
        let Some(proposal_id) = self.ai_activity.selected_proposal else {
            self.ai_activity.block = Some(AiActivityBlock::NoSelection);
            cx.notify();
            return;
        };
        match self.ai_activity.prepare_approve(proposal_id, tick) {
            Ok(request) => match self.bridge.v2_trusted_approve(request) {
                Ok(request_id) => {
                    self.ai_activity
                        .begin_pending(request_id, AiActivityPending::ApproveProposal(proposal_id));
                    self.poll_requested = true;
                }
                Err(error) => self.ai_activity.record_error(error),
            },
            Err(_block) => {}
        }
        cx.notify();
    }

    pub(super) fn ai_activity_revoke_proposal_action(
        &mut self,
        proposal_id: ProposalId,
        cx: &mut Context<Self>,
    ) {
        match self.bridge.v2_revoke_proposal(proposal_id) {
            Ok(request_id) => {
                self.ai_activity
                    .begin_pending(request_id, AiActivityPending::RevokeProposal(proposal_id));
                self.poll_requested = true;
            }
            Err(error) => self.ai_activity.record_error(error),
        }
        cx.notify();
    }

    pub(super) fn ai_activity_revoke_approval_action(
        &mut self,
        approval_id: ApprovalId,
        cx: &mut Context<Self>,
    ) {
        match self.bridge.v2_revoke_approval(approval_id) {
            Ok(request_id) => {
                self.ai_activity
                    .begin_pending(request_id, AiActivityPending::RevokeApproval(approval_id));
                self.poll_requested = true;
            }
            Err(error) => self.ai_activity.record_error(error),
        }
        cx.notify();
    }

    pub(super) fn ai_activity_revoke_grant_action(
        &mut self,
        grant_id: String,
        cx: &mut Context<Self>,
    ) {
        match self.bridge.v2_revoke_capability(&grant_id) {
            Ok(request_id) => {
                self.ai_activity.begin_pending(
                    request_id,
                    AiActivityPending::RevokeGrant {
                        grant_id,
                        pause_actor: None,
                    },
                );
                self.poll_requested = true;
            }
            Err(error) => self.ai_activity.record_error(error),
        }
        cx.notify();
    }

    pub(super) fn ai_activity_pause_selected_actor_action(&mut self, cx: &mut Context<Self>) {
        let actor = self
            .ai_activity
            .selected_actor
            .clone()
            .unwrap_or_else(|| LOCAL_ACTOR_ID.to_owned());
        if self.ai_activity.pause_confirm.as_deref() == Some(actor.as_str()) {
            self.ai_activity_confirm_pause_action(cx);
            return;
        }
        let _ = self.ai_activity.request_pause(&actor);
        cx.notify();
    }

    pub(super) fn ai_activity_confirm_pause_action(&mut self, cx: &mut Context<Self>) {
        let Some((actor, grant_ids)) = self.ai_activity.confirm_pause() else {
            cx.notify();
            return;
        };
        for grant_id in grant_ids {
            match self.bridge.v2_revoke_capability(&grant_id) {
                Ok(request_id) => {
                    self.ai_activity.begin_pending(
                        request_id,
                        AiActivityPending::RevokeGrant {
                            grant_id,
                            pause_actor: Some(actor.clone()),
                        },
                    );
                    self.poll_requested = true;
                }
                Err(error) => {
                    self.ai_activity.apply_revoke_grant_result(
                        &grant_id,
                        Some(actor.clone()),
                        Err(error),
                    );
                }
            }
        }
        cx.notify();
    }

    pub(super) fn ai_activity_cancel_pause_action(&mut self, cx: &mut Context<Self>) {
        self.ai_activity.cancel_pause();
        cx.notify();
    }

    pub(super) fn ai_activity_regrant_action(
        &mut self,
        capability: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.ai_activity_sync_context();
        let actor = self
            .ai_activity
            .selected_actor
            .clone()
            .unwrap_or_else(|| LOCAL_ACTOR_ID.to_owned());
        let Ok(actor_id) = ActorId::new(actor.clone()) else {
            self.ai_activity
                .record_error(V2BridgeError::Sim(vitagene_protocol::sim::SimErrorV1 {
                    code: SimErrorCode::InvalidArgument,
                    retryable: false,
                    detail: "invalid selected actor id".to_owned(),
                }));
            cx.notify();
            return;
        };
        let expires = self.ai_activity.regrant_ttl_expiry();
        match self
            .bridge
            .v2_grant_capability_for_actor(actor_id, capability, expires, None)
        {
            Ok(request_id) => {
                self.ai_activity.begin_pending(
                    request_id,
                    AiActivityPending::GrantCapability {
                        actor,
                        capability: capability.to_owned(),
                    },
                );
                self.poll_requested = true;
            }
            Err(error) => self.ai_activity.record_error(error),
        }
        cx.notify();
    }

    pub(super) fn ai_activity_on_reply(&mut self, reply: V2Reply, _now: Instant) {
        let Some(pending) = self.ai_activity.take_pending(reply.request_id) else {
            return;
        };
        let unexpected = || {
            V2BridgeError::Sim(vitagene_protocol::sim::SimErrorV1 {
                code: SimErrorCode::Internal,
                retryable: false,
                detail: "unexpected v2 reply payload for AI Activity".to_owned(),
            })
        };
        match pending {
            AiActivityPending::LoadProvenance => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::AiActivity(result)) => match *result {
                        AiActivityResult::Provenance(page) => Ok(page),
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_provenance_result(mapped);
            }
            AiActivityPending::LoadProposals => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::AiActivity(result)) => match *result {
                        AiActivityResult::Proposals(list) => Ok(list),
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_proposals_result(mapped);
            }
            AiActivityPending::LoadPayload(proposal_id) => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::AiActivity(result)) => match *result {
                        AiActivityResult::ProposalPayload(payload) => Ok(*payload),
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_payload_result(proposal_id, mapped);
            }
            AiActivityPending::LoadApprovals => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::AiActivity(result)) => match *result {
                        AiActivityResult::Approvals(page) => Ok(page),
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_approvals_result(mapped);
            }
            AiActivityPending::LoadGrants => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::AiActivity(result)) => match *result {
                        AiActivityResult::PolicyGrants(list) => Ok(list),
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_grants_result(mapped);
            }
            AiActivityPending::LoadResearch => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::AiActivity(result)) => match *result {
                        AiActivityResult::Research(page) => Ok(page),
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_research_result(mapped);
            }
            AiActivityPending::LoadQuota => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::AiActivity(result)) => match *result {
                        AiActivityResult::Quota(page) => Ok(page),
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_quota_result(mapped);
            }
            AiActivityPending::ApproveProposal(proposal_id) => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::Host(host_reply)) => match host_reply.body {
                        SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::Approval(approval)) => {
                            Ok(*approval)
                        }
                        _ => Err(unexpected()),
                    },
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity.apply_approve_result(proposal_id, mapped);
            }
            AiActivityPending::RevokeProposal(proposal_id) => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::Ack) => Ok(()),
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity
                    .apply_revoke_proposal_result(proposal_id, mapped);
                self.ai_activity_request_proposals();
            }
            AiActivityPending::RevokeApproval(approval_id) => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::Ack) => Ok(()),
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity
                    .apply_revoke_approval_result(approval_id, mapped);
                self.ai_activity.requested_approval_ids.clear();
            }
            AiActivityPending::RevokeGrant {
                grant_id,
                pause_actor,
            } => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::Ack) => Ok(()),
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity
                    .apply_revoke_grant_result(&grant_id, pause_actor.clone(), mapped);
                if pause_actor.is_some() && self.ai_activity.pause_batch.is_none() {
                    self.ai_activity_request_grants();
                }
            }
            AiActivityPending::GrantCapability { actor, capability } => {
                let mapped = match reply.result {
                    Ok(V2BridgeResult::Grant(grant)) => Ok(*grant),
                    Ok(_) => Err(unexpected()),
                    Err(error) => Err(error),
                };
                self.ai_activity
                    .apply_grant_capability_result(&actor, &capability, mapped);
            }
        }
        self.poll_requested = true;
        self.ai_activity_persist_prefs();
    }

    fn ai_activity_after_filter_change(&mut self) {
        self.ai_activity_persist_prefs();
        self.ai_activity_request_provenance();
    }

    pub(super) fn ai_activity_handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            self.close_overlay(cx);
            return;
        }
        if key == "tab" {
            self.ai_activity
                .cycle_focus(!event.keystroke.modifiers.shift);
            self.ai_activity_persist_prefs();
            cx.notify();
            return;
        }
        if let Some(index) = key
            .chars()
            .next()
            .filter(|_| key.len() == 1)
            .and_then(|ch| ch.to_digit(10))
            .and_then(|digit| digit.checked_sub(1))
            .and_then(|index| AiActivityTab::from_index(index as usize))
        {
            self.ai_activity.select_tab(index);
            self.ai_activity_persist_prefs();
            cx.notify();
            return;
        }
        match self.ai_activity.tab {
            AiActivityTab::Activity => match key {
                "up" => {
                    self.ai_activity.cycle_activity(-1);
                    cx.notify();
                }
                "down" => {
                    self.ai_activity.cycle_activity(1);
                    cx.notify();
                }
                "a" => {
                    self.ai_activity.cycle_actor_filter();
                    self.ai_activity_after_filter_change();
                    cx.notify();
                }
                "k" => {
                    self.ai_activity.cycle_kind_filter(true);
                    self.ai_activity_after_filter_change();
                    cx.notify();
                }
                "b" => {
                    self.ai_activity.toggle_branch_scope();
                    self.ai_activity_after_filter_change();
                    cx.notify();
                }
                "t" => {
                    self.ai_activity.cycle_tick_window(true);
                    self.ai_activity_after_filter_change();
                    cx.notify();
                }
                "n" => self.ai_activity_next_page_action(cx),
                "p" => self.ai_activity_prev_page_action(cx),
                "r" => self.ai_activity_refresh_action(cx),
                _ => {}
            },
            AiActivityTab::Approvals => match key {
                "up" => {
                    self.ai_activity.cycle_proposal(-1);
                    let id = self.ai_activity.selected_proposal;
                    if let Some(id) = id {
                        self.ai_activity_select_proposal_action(id, cx);
                    } else {
                        cx.notify();
                    }
                }
                "down" => {
                    self.ai_activity.cycle_proposal(1);
                    let id = self.ai_activity.selected_proposal;
                    if let Some(id) = id {
                        self.ai_activity_select_proposal_action(id, cx);
                    } else {
                        cx.notify();
                    }
                }
                "left" => {
                    self.ai_activity.cycle_approval(-1);
                    cx.notify();
                }
                "right" => {
                    self.ai_activity.cycle_approval(1);
                    cx.notify();
                }
                "v" => self.ai_activity_review_selected_action(cx),
                "a" => self.ai_activity_approve_selected_action(cx),
                "x" => {
                    if let Some(id) = self.ai_activity.selected_proposal {
                        self.ai_activity_revoke_proposal_action(id, cx);
                    }
                }
                "y" => {
                    if let Some(id) = self.ai_activity.selected_approval {
                        self.ai_activity_revoke_approval_action(id, cx);
                    }
                }
                "r" => self.ai_activity_refresh_action(cx),
                _ => {}
            },
            AiActivityTab::Agents => match key {
                "up" => {
                    self.ai_activity.cycle_grant(-1);
                    cx.notify();
                }
                "down" => {
                    self.ai_activity.cycle_grant(1);
                    cx.notify();
                }
                "left" => {
                    self.ai_activity.cycle_actor_selection(-1);
                    cx.notify();
                }
                "right" => {
                    self.ai_activity.cycle_actor_selection(1);
                    cx.notify();
                }
                "p" => self.ai_activity_pause_selected_actor_action(cx),
                "g" => self.ai_activity_regrant_action(CAP_INTERVENTION_PROPOSE, cx),
                "e" => self.ai_activity_regrant_action(CAP_INTERVENTION_EXECUTE, cx),
                "x" => {
                    if let Some(grant) = self.ai_activity.selected_grant() {
                        self.ai_activity_revoke_grant_action(grant.grant.grant_id, cx);
                    }
                }
                "r" => self.ai_activity_refresh_action(cx),
                _ => {}
            },
            AiActivityTab::Research => match key {
                "up" => {
                    self.ai_activity.cycle_research(-1);
                    cx.notify();
                }
                "down" => {
                    self.ai_activity.cycle_research(1);
                    cx.notify();
                }
                "r" => self.ai_activity_refresh_action(cx),
                _ => {}
            },
            AiActivityTab::Quota => match key {
                "up" => {
                    self.ai_activity.cycle_quota(-1);
                    cx.notify();
                }
                "down" => {
                    self.ai_activity.cycle_quota(1);
                    cx.notify();
                }
                "r" => self.ai_activity_refresh_action(cx),
                _ => {}
            },
        }
    }

    // ------------------------------------------------------------------
    // Overlay rendering
    // ------------------------------------------------------------------

    fn ai_section(title: impl Into<SharedString>, focused: bool, color: u32) -> Div {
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
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(color))
                    .child(format!(
                        "{} {}",
                        if focused { "▸" } else { "·" },
                        title.into()
                    )),
            )
    }

    fn ai_state_line(lang: Language, state: AiLoadState) -> Div {
        div().text_xs().text_color(rgb(MUTED)).child(format!(
            "{} {} · {}",
            state.glyph(),
            tr(lang, state.label_key()),
            tr(lang, "ai.readonly_badge")
        ))
    }

    fn ai_error_banner(&self, lang: Language) -> Option<Div> {
        let state = &self.ai_activity;
        let mut banner = None;
        if let Some(error) = &state.error {
            let class = if error.is_core(SimErrorCode::CheckpointUnavailable) {
                "UNAVAILABLE"
            } else if error.retryable() {
                "RETRYABLE"
            } else {
                "TERMINAL"
            };
            banner = Some(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "⚠ {} · {class} · {} · {}",
                tr(lang, "ai.error"),
                error.code_name(),
                sanitize_display(error.detail())
            )));
        } else if let Some(reason) = &state.unavailable_reason
            && !state.repo_available
        {
            banner = Some(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "⚠ {} · {}",
                tr(lang, "ai.state.unavailable"),
                sanitize_display(reason)
            )));
        }
        if let Some(block) = &state.block {
            let block_line = div().text_xs().text_color(rgb(AMBER)).child(format!(
                "⚠ {} · {}",
                tr(lang, "ai.blocked"),
                tr(lang, block.label_key())
            ));
            banner = Some(match banner {
                Some(existing) => existing.child(block_line),
                None => block_line,
            });
        }
        banner
    }

    fn ai_activity_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.ai_activity;
        let mut section = Self::ai_section(
            tr(lang, "ai.tab.activity"),
            state.focus == AiActivityFocus::List,
            TEAL,
        )
        .child(Self::ai_state_line(lang, state.provenance_state));
        let filters = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(Self::compact_button(
                "ai-filter-actor",
                format!(
                    "{}: {}",
                    tr(lang, "ai.filter.actor"),
                    state
                        .actor_filter
                        .as_deref()
                        .map(sanitize_display)
                        .unwrap_or_else(|| tr(lang, "ai.filter.all"))
                ),
                state.actor_filter.is_some(),
                CYAN,
                cx,
                |this, _w, cx| {
                    this.ai_activity.cycle_actor_filter();
                    this.ai_activity_after_filter_change();
                    cx.notify();
                },
            ))
            .child(Self::compact_button(
                "ai-filter-kind",
                format!(
                    "{}: {}",
                    tr(lang, "ai.filter.kind"),
                    tr(lang, state.kind_filter.label_key())
                ),
                state.kind_filter != crate::ai_activity::ActivityKindFilter::All,
                CYAN,
                cx,
                |this, _w, cx| {
                    this.ai_activity.cycle_kind_filter(true);
                    this.ai_activity_after_filter_change();
                    cx.notify();
                },
            ))
            .child(Self::compact_button(
                "ai-filter-branch",
                format!(
                    "{}: {}",
                    tr(lang, "ai.filter.branch"),
                    if state.branch_scoped {
                        tr(lang, "ai.filter.current_branch")
                    } else {
                        tr(lang, "ai.filter.all_branches")
                    }
                ),
                state.branch_scoped,
                CYAN,
                cx,
                |this, _w, cx| {
                    this.ai_activity.toggle_branch_scope();
                    this.ai_activity_after_filter_change();
                    cx.notify();
                },
            ))
            .child(Self::compact_button(
                "ai-filter-window",
                format!(
                    "{}: {}",
                    tr(lang, "ai.filter.tick"),
                    tr(lang, state.tick_window.label_key())
                ),
                state.tick_window != crate::ai_activity::TickWindow::All,
                CYAN,
                cx,
                |this, _w, cx| {
                    this.ai_activity.cycle_tick_window(true);
                    this.ai_activity_after_filter_change();
                    cx.notify();
                },
            ))
            .child(Self::compact_button(
                "ai-activity-prev",
                tr(lang, "ai.page.prev"),
                false,
                CYAN,
                cx,
                |this, _w, cx| this.ai_activity_prev_page_action(cx),
            ))
            .child(Self::compact_button(
                "ai-activity-next",
                tr(lang, "ai.page.next"),
                false,
                CYAN,
                cx,
                |this, _w, cx| this.ai_activity_next_page_action(cx),
            ));
        section = section
            .child(filters)
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{} · {} {} / {} · {}",
                tr(lang, "ai.note.history_incomplete"),
                tr(lang, "ai.page.offset"),
                state.provenance_offset,
                state.provenance_total,
                tr(lang, "ai.note.session_checkpoints")
            )));
        if state.provenance_state == AiLoadState::Empty {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "ai.activity.empty")),
            );
        }
        for (index, entry) in self.ai_activity.activity_entries().into_iter().enumerate() {
            let selected = index == self.ai_activity.activity_index;
            let line = match entry.kind {
                AiActivityEntryKind::Provenance => {
                    let mut text = entry
                        .provenance
                        .as_ref()
                        .map(provenance_summary)
                        .unwrap_or_default();
                    if let Some(row) = &entry.provenance {
                        let record = &row.record;
                        if let Some((before, after)) =
                            self.ai_activity.session_checkpoints_for(record.proposal_id)
                        {
                            text.push_str(&format!(
                                " · {} before {}… after {}…",
                                tr(lang, "ai.note.session_checkpoints"),
                                short_hex(&before.to_hex(), 12),
                                short_hex(&after.to_hex(), 12)
                            ));
                        }
                    }
                    text
                }
                AiActivityEntryKind::ResearchJob => entry
                    .research_job
                    .as_ref()
                    .map(|job| {
                        format!(
                            "{} · {} · label {} · state {} · tick {} · pinned {} · expires {}",
                            tr(lang, "ai.entry.research_job"),
                            sanitize_display(&job.job_id),
                            sanitize_display(&job.label),
                            sanitize_display(&job.state),
                            job.context.tick,
                            job.pinned,
                            job.expires_at_tick
                                .map(|tick| tick.to_string())
                                .unwrap_or_else(|| "—".to_owned())
                        )
                    })
                    .unwrap_or_default(),
                AiActivityEntryKind::ResearchArtifact => entry
                    .research_artifact
                    .as_ref()
                    .map(|artifact| {
                        format!(
                            "{} · {} (job {}) · label {} · media {} · hash {}… · size {} B · pinned {} · expires {} · no bytes",
                            tr(lang, "ai.entry.research_artifact"),
                            sanitize_display(&artifact.artifact_id),
                            sanitize_display(&artifact.job_id),
                            sanitize_display(&artifact.label),
                            sanitize_display(&artifact.media_type),
                            short_hex(&artifact.content_hash.to_hex(), 16),
                            artifact.size_bytes,
                            artifact.pinned,
                            artifact
                                .expires_at_tick
                                .map(|tick| tick.to_string())
                                .unwrap_or_else(|| "—".to_owned())
                        )
                    })
                    .unwrap_or_default(),
            };
            let icon = match entry.kind {
                AiActivityEntryKind::Provenance => "◆",
                AiActivityEntryKind::ResearchJob => "▤",
                AiActivityEntryKind::ResearchArtifact => "▥",
            };
            section = section.child(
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
                            .min_w(px(0.0))
                            .text_xs()
                            .text_color(rgb(if selected { TEXT } else { MUTED }))
                            .child(format!(
                                "{} {} {}",
                                if selected { "▸" } else { "·" },
                                icon,
                                sanitize_display(&line)
                            )),
                    )
                    .child(Self::compact_button(
                        "ai-activity-select",
                        tr(lang, "ai.select"),
                        selected,
                        CYAN,
                        cx,
                        move |this, _w, cx| {
                            this.ai_activity.activity_index = index;
                            cx.notify();
                        },
                    )),
            );
        }
        section
    }

    fn ai_review_details(&self, lang: Language, review: &ProposalReview) -> Div {
        let mut details = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "ai.approval.review")),
            )
            .child(Self::metric_row(
                tr(lang, "ai.proposal.id"),
                review.proposal_id.to_hex(),
            ))
            .child(Self::metric_row(
                tr(lang, "ai.proposal.hash"),
                review.content_hash.to_hex(),
            ))
            .child(Self::metric_row(
                tr(lang, "ai.review.computed_hash"),
                review
                    .computed_hash
                    .map(|hash| hash.to_hex())
                    .unwrap_or_else(|| "—".to_owned()),
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(if review.hash_matches { TEAL } else { AMBER }))
                    .child(format!(
                        "{} {}",
                        if review.hash_matches { "✓" } else { "⚠" },
                        tr(
                            lang,
                            if review.hash_matches {
                                "ai.review.hash_match"
                            } else {
                                "ai.review.hash_mismatch"
                            }
                        )
                    )),
            )
            .child(Self::metric_row(
                tr(lang, "ai.review.preconditions"),
                format!(
                    "world {}… · branch {}… · epoch {} · tick {} · rev {}",
                    short_hex(&review.preconditions.world_id.to_hex(), 8),
                    short_hex(&review.preconditions.branch_id.to_hex(), 8),
                    review.preconditions.world_epoch,
                    review.preconditions.expected_tick,
                    review.preconditions.expected_revision
                ),
            ))
            .child(Self::metric_row(
                tr(lang, "ai.review.diff"),
                sanitize_display(&review.summary()),
            ))
            .child(Self::metric_row(
                tr(lang, "ai.review.idempotency"),
                sanitize_display(review.idempotency_key.as_str()),
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "ai.review.single_use_note")),
            );
        if !review.hash_matches {
            details = details.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "ai.review.approve_blocked_hash")),
            );
        }
        details
    }

    fn ai_approvals_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.ai_activity;
        let tick = state.current_tick;
        let mut section = Self::ai_section(
            tr(lang, "ai.tab.approvals"),
            state.focus == AiActivityFocus::List,
            AMBER,
        )
        .child(Self::ai_state_line(lang, state.proposals_state))
        .child(Self::ai_state_line(lang, state.approvals_state))
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "ai.note.approval_enumeration")),
        );
        if state.proposals.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "ai.proposals.empty")),
            );
        }
        for proposal in state.proposals.clone() {
            let id = proposal.proposal_id;
            let selected = state.selected_proposal == Some(id);
            let display_state = state.proposal_display_state(&proposal, tick);
            let glyph = match display_state {
                "open" => "✓",
                "expired" => "⚠",
                "consumed" => "■",
                "revoked" => "✕",
                _ => "○",
            };
            let expires_in = proposal.expires_at_tick.saturating_sub(tick);
            section = section.child(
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
                                "{} {} · {} · kind {} · origin {} · expires tick {} ({} ticks)",
                                if selected { "▸" } else { "·" },
                                glyph,
                                display_state.to_uppercase(),
                                proposal.intervention_kind,
                                proposal.selection_origin,
                                proposal.expires_at_tick,
                                expires_in
                            )))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "proposal {}… · hash {}… · idem {}",
                                short_hex(&id.to_hex(), 12),
                                short_hex(&proposal.content_hash.to_hex(), 16),
                                sanitize_display(proposal.idempotency_key.as_str())
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(Self::compact_button(
                                "ai-proposal-select",
                                tr(lang, "ai.proposal.review"),
                                selected,
                                CYAN,
                                cx,
                                move |this, _w, cx| this.ai_activity_select_proposal_action(id, cx),
                            ))
                            .child(Self::compact_button(
                                "ai-proposal-revoke",
                                tr(lang, "ai.proposal.revoke"),
                                false,
                                AMBER,
                                cx,
                                move |this, _w, cx| this.ai_activity_revoke_proposal_action(id, cx),
                            )),
                    ),
            );
        }
        if let Some(proposal_id) = state.selected_proposal {
            if let Some(review) = state.review_for(proposal_id) {
                section = section.child(self.ai_review_details(lang, &review));
            } else if state.payload_loading == Some(proposal_id) {
                section = section.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "ai.review.loading")),
                );
            } else if let Some(error) = &state.payload_error {
                section = section.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                    "⚠ {} · {} · {}",
                    tr(lang, "ai.review.error"),
                    error.code_name(),
                    sanitize_display(error.detail())
                )));
            } else {
                section = section.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "ai.review.none")),
                );
            }
            let proposal_open = state.proposal_meta(proposal_id).is_some_and(|meta| {
                meta.state == vitagene_persistence::ProposalState::Open
                    && tick < meta.expires_at_tick
            });
            let review_ready = state
                .review_for(proposal_id)
                .is_some_and(|review| review.hash_matches);
            let can_approve = state.repo_available && proposal_open && review_ready;
            section = section.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Self::compact_button(
                        "ai-review-refresh",
                        tr(lang, "ai.review.reload"),
                        false,
                        CYAN,
                        cx,
                        |this, _w, cx| this.ai_activity_review_selected_action(cx),
                    ))
                    .child(Self::compact_button(
                        "ai-approve-trusted",
                        format!(
                            "{} {}",
                            if can_approve { "✓" } else { "○" },
                            tr(lang, "ai.approve.trusted")
                        ),
                        can_approve,
                        TEAL,
                        cx,
                        |this, _w, cx| this.ai_activity_approve_selected_action(cx),
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if can_approve { TEAL } else { AMBER }))
                            .child(tr(
                                lang,
                                if can_approve {
                                    "ai.approve.ready"
                                } else {
                                    "ai.approve.not_ready"
                                },
                            )),
                    ),
            );
        }
        section = section.child(
            div()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(CYAN))
                .child(tr(lang, "ai.approvals.known")),
        );
        if state.approvals.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "ai.approvals.empty")),
            );
        }
        for approval in state.approvals.clone() {
            let approval_id = approval.approval.approval_id;
            let status = state.approval_status(&approval);
            let remaining = approval_expiry_countdown(&approval.approval, tick);
            let selected = state.selected_approval == Some(approval_id);
            section = section.child(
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
                                "{} {} {} · single-use {} · approver {} · issued {} expires {} ({} ticks left)",
                                if selected { "▸" } else { "·" },
                                status.glyph(),
                                tr(lang, status.label_key()),
                                if approval.approval.single_use { "✓" } else { "⚠" },
                                sanitize_display(approval.approval.approver.as_str()),
                                approval.approval.issued_at_tick,
                                approval.approval.expires_at_tick,
                                remaining
                            )))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "approval {}… · proposal {}… · hash {}… · stored {}",
                                short_hex(&approval_id.to_hex(), 12),
                                short_hex(&approval.approval.proposal_id.to_hex(), 12),
                                short_hex(&approval.approval.content_hash.to_hex(), 16),
                                approval.state.as_str().to_uppercase()
                            ))),
                    )
                    .child(Self::compact_button(
                        "ai-approval-revoke",
                        tr(lang, "ai.approval.revoke"),
                        false,
                        AMBER,
                        cx,
                        move |this, _w, cx| {
                            this.ai_activity_revoke_approval_action(approval_id, cx)
                        },
                    )),
            );
        }
        if !state.approval_missing.is_empty() {
            section = section.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                        "⚠ {} · {}",
                        tr(lang, "ai.approvals.missing"),
                        state
                            .approval_missing
                            .iter()
                            .map(|id| format!("{}…", short_hex(&id.to_hex(), 8)))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )));
        }
        section
    }

    fn ai_agents_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.ai_activity;
        let tick = state.current_tick;
        let actor = state
            .selected_actor
            .clone()
            .unwrap_or_else(|| LOCAL_ACTOR_ID.to_owned());
        let active_intervention = state.active_intervention_grants_for(&actor).len();
        let mut section = Self::ai_section(
            tr(lang, "ai.tab.agents"),
            state.focus == AiActivityFocus::Actions,
            CYAN,
        )
        .child(Self::ai_state_line(lang, state.grants_state))
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "ai.note.policy_store_only")),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(Self::compact_button(
                    "ai-actor-prev",
                    format!("◂ {}", tr(lang, "ai.actor.select")),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| {
                        this.ai_activity.cycle_actor_selection(-1);
                        cx.notify();
                    },
                ))
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "{} {}",
                    tr(lang, "ai.actor.selected"),
                    sanitize_display(&actor)
                )))
                .child(Self::compact_button(
                    "ai-actor-next",
                    format!("{} ▸", tr(lang, "ai.actor.select")),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| {
                        this.ai_activity.cycle_actor_selection(1);
                        cx.notify();
                    },
                ))
                .child(Self::compact_button(
                    "ai-regrant-propose",
                    tr(lang, "ai.regrant.propose"),
                    false,
                    TEAL,
                    cx,
                    |this, _w, cx| this.ai_activity_regrant_action(CAP_INTERVENTION_PROPOSE, cx),
                ))
                .child(Self::compact_button(
                    "ai-regrant-execute",
                    tr(lang, "ai.regrant.execute"),
                    false,
                    TEAL,
                    cx,
                    |this, _w, cx| this.ai_activity_regrant_action(CAP_INTERVENTION_EXECUTE, cx),
                ))
                .child(Self::compact_button(
                    "ai-pause-actor",
                    format!(
                        "■ {} ({})",
                        tr(lang, "ai.pause.action"),
                        active_intervention
                    ),
                    state.pause_confirm.as_deref() == Some(actor.as_str()),
                    AMBER,
                    cx,
                    |this, _w, cx| this.ai_activity_pause_selected_actor_action(cx),
                )),
        );
        if let Some(confirm_actor) = &state.pause_confirm {
            let count = state.pause_confirm_count();
            section = section
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .p_2()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(AMBER))
                        .child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                            "⚠ {} · actor {} · {} {}",
                            tr(lang, "ai.pause.confirm_note"),
                            sanitize_display(confirm_actor),
                            count,
                            tr(lang, "ai.pause.grants_affected")
                        ))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(Self::compact_button(
                            "ai-pause-confirm",
                            tr(lang, "ai.pause.confirm"),
                            true,
                            AMBER,
                            cx,
                            |this, _w, cx| this.ai_activity_confirm_pause_action(cx),
                        ))
                        .child(Self::compact_button(
                            "ai-pause-cancel",
                            tr(lang, "common.cancel"),
                            false,
                            CYAN,
                            cx,
                            |this, _w, cx| this.ai_activity_cancel_pause_action(cx),
                        )),
                );
        }
        if let Some(batch) = &state.pause_batch {
            section = section.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "… {} · actor {} · {}/{} · failed {}",
                tr(lang, "ai.pause.in_progress"),
                sanitize_display(&batch.actor),
                batch.completed,
                batch.total,
                batch.failed
            )));
        }
        let grants = state.grants_for_selected_actor();
        if grants.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "ai.grants.empty")),
            );
        }
        for (index, grant) in grants.into_iter().enumerate() {
            let selected = index
                == state
                    .selected_grant_index
                    .min(state.grants_for_selected_actor().len().saturating_sub(1));
            let status = if grant.state == vitagene_persistence::PolicyGrantState::Revoked {
                ("✕", "ai.grant.revoked")
            } else if grant.state == vitagene_persistence::PolicyGrantState::Expired
                || grant.grant.expires_at_tick <= tick
            {
                ("⚠", "ai.grant.expired")
            } else if grant.grant.max_uses.is_some_and(|max| grant.uses >= max) {
                ("■", "ai.grant.exhausted")
            } else {
                ("✓", "ai.grant.active")
            };
            let grant_id = grant.grant.grant_id.clone();
            section = section.child(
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
                                "{} {} {} · {} · expires tick {} · uses {}/{}",
                                if selected { "▸" } else { "·" },
                                status.0,
                                tr(lang, status.1),
                                sanitize_display(&grant.grant.capability),
                                grant.grant.expires_at_tick,
                                grant.uses,
                                grant
                                    .grant
                                    .max_uses
                                    .map(|max| max.to_string())
                                    .unwrap_or_else(|| "∞".to_owned())
                            )))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "grant {} · actor {}",
                                sanitize_display(&grant.grant.grant_id),
                                sanitize_display(grant.grant.actor_id.as_str())
                            ))),
                    )
                    .child(Self::compact_button(
                        "ai-grant-revoke",
                        tr(lang, "ai.grant.revoke"),
                        false,
                        AMBER,
                        cx,
                        move |this, _w, cx| {
                            this.ai_activity_revoke_grant_action(grant_id.clone(), cx)
                        },
                    )),
            );
        }
        section
    }

    fn ai_research_section(&self, lang: Language, _cx: &mut Context<Self>) -> Div {
        let state = &self.ai_activity;
        let mut section = Self::ai_section(
            tr(lang, "ai.tab.research"),
            state.focus == AiActivityFocus::List,
            TEAL,
        )
        .child(Self::ai_state_line(lang, state.research_state))
        .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
            "{} · {} {}",
            tr(lang, "ai.note.research_enumeration"),
            tr(lang, "ai.research.known"),
            state.known_research_job_ids.len()
        )));
        if state.research_jobs.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "ai.research.empty")),
            );
        }
        for (index, entry) in state.research_jobs.iter().enumerate() {
            let selected = index
                == state
                    .selected_research_index
                    .min(state.research_jobs.len().saturating_sub(1));
            section = section.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if selected { CYAN } else { LINE }))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                            "{} ▤ {} · label {} · state {} · tick {} · pinned {} · expires {}",
                            if selected { "▸" } else { "·" },
                            sanitize_display(&entry.job.job_id),
                            sanitize_display(&entry.job.label),
                            sanitize_display(&entry.job.state),
                            entry.job.context.tick,
                            entry.job.pinned,
                            entry
                                .job
                                .expires_at_tick
                                .map(|tick| tick.to_string())
                                .unwrap_or_else(|| "—".to_owned())
                        )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "ai.research.metadata_only")),
                    ),
            );
            for artifact in &entry.artifacts {
                section = section.child(
                    div().pl_4().text_xs().text_color(rgb(MUTED)).child(format!(
                        "▥ {} · label {} · media {} · hash {}… · size {} B · pinned {} · expires {} · no bytes",
                        sanitize_display(&artifact.artifact_id),
                        sanitize_display(&artifact.label),
                        sanitize_display(&artifact.media_type),
                        short_hex(&artifact.content_hash.to_hex(), 16),
                        artifact.size_bytes,
                        artifact.pinned,
                        artifact
                            .expires_at_tick
                            .map(|tick| tick.to_string())
                            .unwrap_or_else(|| "—".to_owned())
                    )),
                );
            }
        }
        if !state.research_missing.is_empty() {
            section = section.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "⚠ {} · {}",
                tr(lang, "ai.research.missing"),
                state
                    .research_missing
                    .iter()
                    .map(|id| sanitize_display(id))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        section
    }

    fn ai_quota_section(&self, lang: Language, _cx: &mut Context<Self>) -> Div {
        let state = &self.ai_activity;
        let mut section = Self::ai_section(
            tr(lang, "ai.tab.quota"),
            state.focus == AiActivityFocus::List,
            CYAN,
        )
        .child(Self::ai_state_line(lang, state.quota_state))
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "ai.quota.readonly_note")),
        );
        if state.quota_accounts.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "ai.quota.empty")),
            );
        }
        for (index, entry) in state.quota_accounts.iter().enumerate() {
            let selected = index
                == state
                    .selected_quota_index
                    .min(state.quota_accounts.len().saturating_sub(1));
            let account = &entry.account;
            let exists = account.updated_at != 0 || !entry.ledger.is_empty();
            let soft_exceeded = account
                .soft_limit
                .is_some_and(|limit| account.consumed.saturating_add(account.reserved) > limit);
            section = section.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if selected { CYAN } else { LINE }))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                        "{} {} {}/{} · consumed {} · reserved {} · soft {} · hard {} · {}",
                        if selected { "▸" } else { "·" },
                        if exists { "✓" } else { "○" },
                        sanitize_display(&account.scope),
                        sanitize_display(&account.unit),
                        account.consumed,
                        account.reserved,
                        account
                            .soft_limit
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "—".to_owned()),
                        account
                            .hard_limit
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "—".to_owned()),
                        if exists {
                            tr(lang, "ai.quota.account_created")
                        } else {
                            tr(lang, "ai.quota.account_not_created")
                        }
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if soft_exceeded { AMBER } else { MUTED }))
                            .child(format!(
                                "{} {} · {} {}",
                                if soft_exceeded { "⚠" } else { "·" },
                                tr(lang, "ai.quota.soft_exceeded"),
                                tr(lang, "ai.quota.ledger_entries"),
                                entry.ledger.len()
                            )),
                    ),
            );
            for ledger in entry.ledger.iter().take(12) {
                section =
                    section.child(div().pl_4().text_xs().text_color(rgb(MUTED)).child(format!(
                        "#{} · {} · amount {} · Δc {} Δr {} · after c{} r{} · tick {} · phase {}",
                        ledger.entry_id,
                        sanitize_display(&ledger.operation),
                        ledger.amount,
                        ledger.delta_consumed,
                        ledger.delta_reserved,
                        ledger.consumed_after,
                        ledger.reserved_after,
                        ledger.context.tick,
                        sanitize_display(&ledger.context.phase)
                    )));
            }
        }
        section
    }

    pub(super) fn ai_activity_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let state = &self.ai_activity;
        let status = self.bridge.status();
        let tabs = AiActivityTab::ALL
            .into_iter()
            .map(|tab| {
                let active = state.tab == tab;
                Self::compact_button(
                    match tab {
                        AiActivityTab::Activity => "ai-tab-activity",
                        AiActivityTab::Approvals => "ai-tab-approvals",
                        AiActivityTab::Agents => "ai-tab-agents",
                        AiActivityTab::Research => "ai-tab-research",
                        AiActivityTab::Quota => "ai-tab-quota",
                    },
                    format!(
                        "{} {} {}",
                        if active { "▸" } else { "·" },
                        tr(lang, tab.label_key()),
                        tab.index() + 1
                    ),
                    active,
                    CYAN,
                    cx,
                    move |this, _w, cx| {
                        this.ai_activity.select_tab(tab);
                        this.ai_activity_persist_prefs();
                        cx.notify();
                    },
                )
            })
            .collect::<Vec<_>>();
        let context_line = format!(
            "world={} · branch={} · epoch={} · tick {} · rev {} · host={} · {}",
            state
                .world_id
                .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                .unwrap_or_else(|| "—".to_owned()),
            state
                .branch_id
                .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                .unwrap_or_else(|| "—".to_owned()),
            state
                .world_epoch
                .map(|epoch| epoch.to_string())
                .unwrap_or_else(|| "—".to_owned()),
            status.tick,
            status.revision,
            status.state_label(),
            tr(
                lang,
                AiActivityState::policy_store_label_key(state.repo_available)
            )
        );
        let content = match state.tab {
            AiActivityTab::Activity => self.ai_activity_section(lang, cx),
            AiActivityTab::Approvals => self.ai_approvals_section(lang, cx),
            AiActivityTab::Agents => self.ai_agents_section(lang, cx),
            AiActivityTab::Research => self.ai_research_section(lang, cx),
            AiActivityTab::Quota => self.ai_quota_section(lang, cx),
        };
        let mut card = div()
            .id("ai-activity-overlay")
            .w(relative(0.92))
            .max_w(scaled_rem(1480.0))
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
                                    .child(tr(lang, "ai.title")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(tr(lang, "ai.subtitle")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Self::compact_button(
                                "ai-refresh",
                                tr(lang, "ai.refresh"),
                                false,
                                CYAN,
                                cx,
                                |this, _w, cx| this.ai_activity_refresh_action(cx),
                            ))
                            .child(Self::compact_button(
                                "ai-close",
                                tr(lang, "common.close"),
                                false,
                                AMBER,
                                cx,
                                |this, _w, cx| this.close_overlay(cx),
                            )),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(sanitize_display(&context_line)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "ai.local_only_badge")),
            );
        if let Some(banner) = self.ai_error_banner(lang) {
            card = card.child(banner);
        }
        if let Some(note) = state.status_note_key {
            card = card.child(div().text_xs().text_color(rgb(CYAN)).child(format!(
                "{} {}",
                tr(lang, "ai.status_note"),
                tr(lang, note)
            )));
        }
        Self::modal_backdrop(
            cx,
            card.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(tabs),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "◎ {} · {}",
                tr(lang, state.focus.label_key()),
                tr(lang, "ai.hint")
            )))
            .child(content),
            |this, cx| this.close_overlay(cx),
        )
    }
}
