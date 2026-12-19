#[allow(unused_imports)]
use super::*;

impl VitageneDesktop {
    pub(crate) fn open_ai_activity(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn ai_activity_seed_session_knowledge(&mut self) {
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

    pub(crate) fn ai_activity_sync_context(&mut self) {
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

    pub(super) fn ai_activity_persist_prefs(&mut self) {
        self.ui.ai_activity_tab = self.ai_activity.tab;
        self.ui.ai_activity_focus = self.ai_activity.focus;
        self.ui.ai_activity_actor_filter =
            self.ai_activity.actor_filter.clone().unwrap_or_default();
        self.ui.ai_activity_kind_filter = self.ai_activity.kind_filter;
        self.ui.ai_activity_branch_scoped = self.ai_activity.branch_scoped;
        self.ui.ai_activity_tick_window = self.ai_activity.tick_window;
    }

    pub(crate) fn ai_activity_has_pending_work(&self) -> bool {
        self.ai_activity.has_pending_work()
            || (self.ui.overlay == Overlay::AiActivity && self.ai_activity.refresh_needed)
    }

    pub(crate) fn ai_activity_drive(&mut self) {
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

    pub(super) fn ai_activity_request_all(&mut self) {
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

    pub(super) fn ai_activity_request_provenance(&mut self) {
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

    pub(super) fn ai_activity_request_proposals(&mut self) {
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

    pub(super) fn ai_activity_request_payload(&mut self, proposal_id: ProposalId) {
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

    pub(super) fn ai_activity_request_approvals(&mut self) {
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

    pub(super) fn ai_activity_request_grants(&mut self) {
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

    pub(super) fn ai_activity_request_research(&mut self) {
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

    pub(super) fn ai_activity_request_quota(&mut self) {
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

    pub(crate) fn ai_activity_refresh_action(&mut self, cx: &mut Context<Self>) {
        self.ai_activity_request_all();
        self.ai_activity_persist_prefs();
        cx.notify();
    }

    pub(crate) fn ai_activity_next_page_action(&mut self, cx: &mut Context<Self>) {
        if self.ai_activity.next_page() {
            self.ai_activity_request_provenance();
        }
        cx.notify();
    }

    pub(crate) fn ai_activity_prev_page_action(&mut self, cx: &mut Context<Self>) {
        if self.ai_activity.prev_page() {
            self.ai_activity_request_provenance();
        }
        cx.notify();
    }

    pub(crate) fn ai_activity_select_proposal_action(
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

    pub(crate) fn ai_activity_review_selected_action(&mut self, cx: &mut Context<Self>) {
        if let Some(proposal_id) = self.ai_activity.selected_proposal {
            self.ai_activity.payloads.remove(&proposal_id);
            self.ai_activity_request_payload(proposal_id);
        }
        cx.notify();
    }

    pub(crate) fn ai_activity_approve_selected_action(&mut self, cx: &mut Context<Self>) {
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

    pub(crate) fn ai_activity_revoke_proposal_action(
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

    pub(crate) fn ai_activity_revoke_approval_action(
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

    pub(crate) fn ai_activity_revoke_grant_action(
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

    pub(crate) fn ai_activity_pause_selected_actor_action(&mut self, cx: &mut Context<Self>) {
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

    pub(crate) fn ai_activity_confirm_pause_action(&mut self, cx: &mut Context<Self>) {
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

    pub(crate) fn ai_activity_cancel_pause_action(&mut self, cx: &mut Context<Self>) {
        self.ai_activity.cancel_pause();
        cx.notify();
    }

    pub(crate) fn ai_activity_regrant_action(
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
                    detail: tr(self.ui.language, "ai.error.invalid_actor"),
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
}
