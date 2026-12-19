#[allow(unused_imports)]
use super::*;

impl AiActivityState {
    pub(super) fn fail_result_state(
        &mut self,
        error: V2BridgeError,
    ) -> (AiLoadState, Option<V2BridgeError>) {
        if error.is_core(vitagene_protocol::sim::SimErrorCode::CheckpointUnavailable) {
            self.unavailable_reason = Some(error.detail().to_owned());
            (AiLoadState::Unavailable, Some(error))
        } else {
            (AiLoadState::Error, Some(error))
        }
    }

    pub fn apply_provenance_result(
        &mut self,
        result: Result<AiActivityProvenancePage, V2BridgeError>,
    ) {
        match result {
            Ok(page) => {
                self.provenance_state = if page.rows.is_empty() {
                    AiLoadState::Empty
                } else {
                    AiLoadState::Loaded
                };
                self.provenance = page.rows;
                self.provenance_total = page.total_matched;
                self.provenance_offset = page.offset;
                self.provenance_limit = page.limit.max(1);
                self.provenance_has_more = page.has_more;
                self.activity_index = 0;
                self.error = None;
                self.block = None;
            }
            Err(error) => {
                let (state, error) = self.fail_result_state(error);
                self.provenance_state = state;
                self.error = error;
            }
        }
    }

    pub fn apply_proposals_result(&mut self, result: Result<Vec<StoredProposal>, V2BridgeError>) {
        match result {
            Ok(mut list) => {
                list.sort_by(|a, b| {
                    let rank = |state| match state {
                        vitagene_persistence::ProposalState::Open => 0,
                        vitagene_persistence::ProposalState::Consumed => 1,
                        vitagene_persistence::ProposalState::Expired => 2,
                        vitagene_persistence::ProposalState::Revoked => 3,
                    };
                    rank(a.state)
                        .cmp(&rank(b.state))
                        .then_with(|| b.created_at.cmp(&a.created_at))
                        .then_with(|| a.proposal_id.to_hex().cmp(&b.proposal_id.to_hex()))
                });
                self.proposals = list;
                if self
                    .selected_proposal
                    .is_none_or(|id| !self.proposals.iter().any(|row| row.proposal_id == id))
                {
                    self.selected_proposal = self.proposals.first().map(|row| row.proposal_id);
                }
                self.proposals_state = if self.proposals.is_empty() {
                    AiLoadState::Empty
                } else {
                    AiLoadState::Loaded
                };
                self.error = None;
                self.block = None;
            }
            Err(error) => {
                let (state, error) = self.fail_result_state(error);
                self.proposals_state = state;
                self.error = error;
            }
        }
    }

    pub fn apply_payload_result(
        &mut self,
        proposal_id: ProposalId,
        result: Result<InterventionProposalV1, V2BridgeError>,
    ) {
        self.payload_loading = None;
        match result {
            Ok(payload) => {
                if payload.proposal_id != proposal_id {
                    self.block = Some(AiActivityBlock::PayloadMismatch);
                    return;
                }
                self.payloads.insert(proposal_id, payload);
                self.payload_error = None;
                self.error = None;
                self.block = None;
                self.status_note_key = Some("ai.note.payload_loaded");
            }
            Err(error) => {
                self.payload_error = Some(error.clone());
                self.record_error(error);
            }
        }
    }

    pub fn apply_approvals_result(&mut self, result: Result<AiActivityApprovals, V2BridgeError>) {
        match result {
            Ok(mut page) => {
                page.approvals.sort_by(|a, b| {
                    b.approval
                        .issued_at_tick
                        .cmp(&a.approval.issued_at_tick)
                        .then_with(|| {
                            a.approval
                                .approval_id
                                .to_hex()
                                .cmp(&b.approval.approval_id.to_hex())
                        })
                });
                self.approvals = page.approvals;
                self.approval_missing = page.missing;
                self.approvals_state = if self.approvals.is_empty() {
                    AiLoadState::Empty
                } else {
                    AiLoadState::Loaded
                };
                if self.selected_approval.is_none_or(|id| {
                    !self
                        .approvals
                        .iter()
                        .any(|row| row.approval.approval_id == id)
                }) {
                    self.selected_approval =
                        self.approvals.first().map(|row| row.approval.approval_id);
                }
                self.error = None;
            }
            Err(error) => {
                let (state, error) = self.fail_result_state(error);
                self.approvals_state = state;
                self.error = error;
            }
        }
    }

    pub fn apply_grants_result(&mut self, result: Result<Vec<StoredPolicyGrant>, V2BridgeError>) {
        match result {
            Ok(mut grants) => {
                grants.sort_by(|a, b| {
                    a.grant
                        .actor_id
                        .as_str()
                        .cmp(b.grant.actor_id.as_str())
                        .then_with(|| a.grant.capability.cmp(&b.grant.capability))
                        .then_with(|| a.grant.grant_id.cmp(&b.grant.grant_id))
                });
                self.grants = grants;
                self.grants_state = if self.grants.is_empty() {
                    AiLoadState::Empty
                } else {
                    AiLoadState::Loaded
                };
                let actors = self.known_actors();
                if self
                    .selected_actor
                    .as_ref()
                    .is_none_or(|actor| !actors.contains(actor))
                {
                    self.selected_actor = Some(LOCAL_ACTOR_ID.to_owned());
                }
                self.selected_grant_index = 0;
                self.error = None;
            }
            Err(error) => {
                let (state, error) = self.fail_result_state(error);
                self.grants_state = state;
                self.error = error;
            }
        }
    }

    pub fn apply_research_result(
        &mut self,
        result: Result<AiActivityResearchMetadata, V2BridgeError>,
    ) {
        match result {
            Ok(page) => {
                self.research_jobs = page.jobs;
                self.research_missing = page.missing;
                self.research_state = if self.research_jobs.is_empty() {
                    AiLoadState::Empty
                } else {
                    AiLoadState::Loaded
                };
                if self.selected_research_index >= self.research_jobs.len() {
                    self.selected_research_index = self.research_jobs.len().saturating_sub(1);
                }
                self.error = None;
            }
            Err(error) => {
                let (state, error) = self.fail_result_state(error);
                self.research_state = state;
                self.error = error;
            }
        }
    }

    pub fn apply_quota_result(&mut self, result: Result<AiActivityQuotaSnapshot, V2BridgeError>) {
        match result {
            Ok(snapshot) => {
                self.quota_accounts = snapshot.accounts;
                self.quota_state = if self.quota_accounts.is_empty() {
                    AiLoadState::Empty
                } else {
                    AiLoadState::Loaded
                };
                if self.selected_quota_index >= self.quota_accounts.len() {
                    self.selected_quota_index = self.quota_accounts.len().saturating_sub(1);
                }
                self.error = None;
            }
            Err(error) => {
                let (state, error) = self.fail_result_state(error);
                self.quota_state = state;
                self.error = error;
            }
        }
    }

    pub fn apply_approve_result(
        &mut self,
        proposal_id: ProposalId,
        result: Result<ApprovalV1, V2BridgeError>,
    ) {
        match result {
            Ok(approval) => {
                if approval.proposal_id != proposal_id || !approval.single_use {
                    self.block = Some(AiActivityBlock::HashMismatch);
                    return;
                }
                self.track_approval_id(approval.approval_id);
                self.error = None;
                self.block = None;
                self.status_note_key = Some("ai.note.approved");
            }
            Err(error) => {
                if error
                    .is_extension(vitagene_protocol::sim_v2::SimV2ExtensionCode::ProposalExpired)
                {
                    self.block = Some(AiActivityBlock::ProposalExpired);
                }
                self.record_error(error);
            }
        }
    }

    pub fn apply_revoke_approval_result(
        &mut self,
        approval_id: ApprovalId,
        result: Result<(), V2BridgeError>,
    ) {
        match result {
            Ok(()) => {
                if let Some(meta) = self
                    .approvals
                    .iter_mut()
                    .find(|row| row.approval.approval_id == approval_id)
                {
                    meta.state = ApprovalState::Revoked;
                }
                self.error = None;
                self.block = None;
                self.status_note_key = Some("ai.note.approval_revoked");
            }
            Err(error) => self.record_error(error),
        }
    }

    pub fn apply_revoke_proposal_result(
        &mut self,
        proposal_id: ProposalId,
        result: Result<(), V2BridgeError>,
    ) {
        match result {
            Ok(()) => {
                if let Some(meta) = self
                    .proposals
                    .iter_mut()
                    .find(|row| row.proposal_id == proposal_id)
                {
                    meta.state = vitagene_persistence::ProposalState::Revoked;
                }
                self.error = None;
                self.block = None;
                self.status_note_key = Some("ai.note.proposal_revoked");
            }
            Err(error) => self.record_error(error),
        }
    }

    pub fn apply_revoke_grant_result(
        &mut self,
        grant_id: &str,
        pause_actor: Option<String>,
        result: Result<(), V2BridgeError>,
    ) {
        let mut failed = result.is_err();
        match result {
            Ok(()) => {
                if let Some(grant) = self
                    .grants
                    .iter_mut()
                    .find(|row| row.grant.grant_id == grant_id)
                {
                    grant.state = PolicyGrantState::Revoked;
                }
                if pause_actor.is_none() {
                    self.error = None;
                    self.block = None;
                    self.status_note_key = Some("ai.note.grant_revoked");
                }
            }
            Err(error) => {
                self.record_error(error);
            }
        }
        if let Some(actor) = pause_actor {
            let mut finished = false;
            if let Some(batch) = self.pause_batch.as_mut()
                && batch.actor == actor
            {
                batch.completed += 1;
                if failed {
                    batch.failed += 1;
                }
                if batch.completed >= batch.total {
                    finished = true;
                    failed = batch.failed > 0;
                }
            }
            if finished {
                self.pause_batch = None;
                if failed {
                    self.status_note_key = Some("ai.note.pause_partial");
                } else {
                    self.error = None;
                    self.block = None;
                    self.status_note_key = Some("ai.note.paused");
                }
            }
        }
    }

    pub fn apply_grant_capability_result(
        &mut self,
        actor: &str,
        capability: &str,
        result: Result<StoredPolicyGrant, V2BridgeError>,
    ) {
        match result {
            Ok(grant) => {
                if let Some(existing) = self
                    .grants
                    .iter_mut()
                    .find(|row| row.grant.grant_id == grant.grant.grant_id)
                {
                    *existing = grant;
                } else {
                    self.grants.push(grant);
                }
                self.grants.sort_by(|a, b| {
                    a.grant
                        .actor_id
                        .as_str()
                        .cmp(b.grant.actor_id.as_str())
                        .then_with(|| a.grant.capability.cmp(&b.grant.capability))
                        .then_with(|| a.grant.grant_id.cmp(&b.grant.grant_id))
                });
                self.grants_state = AiLoadState::Loaded;
                self.selected_actor = Some(actor.to_owned());
                self.error = None;
                self.block = None;
                self.status_note_key = Some(if capability.ends_with(".propose") {
                    "ai.note.regranted_propose"
                } else {
                    "ai.note.regranted_execute"
                });
            }
            Err(error) => self.record_error(error),
        }
    }
}
