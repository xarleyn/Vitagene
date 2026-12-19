#[allow(unused_imports)]
use super::*;

impl AiActivityState {
    // -- activity track ---------------------------------------------------

    pub fn activity_entries(&self) -> Vec<AiActivityEntry> {
        let mut entries = Vec::new();
        let tick_min = self.tick_window.tick_min(self.current_tick);
        if self.kind_filter.includes_provenance() {
            for row in &self.provenance {
                if let Some(kind) = self.kind_filter.provenance_kind()
                    && row.record.provenance_kind != kind
                {
                    continue;
                }
                if let Some(actor) = &self.actor_filter
                    && row.record.actor_id.as_str() != actor.as_str()
                {
                    continue;
                }
                if self.branch_scoped
                    && let Some(branch) = self.branch_id
                    && row.context.branch_id != branch
                {
                    continue;
                }
                if let Some(min) = tick_min
                    && row.context.tick < min
                {
                    continue;
                }
                entries.push(AiActivityEntry {
                    tick: row.context.tick,
                    kind: AiActivityEntryKind::Provenance,
                    provenance: Some(row.clone()),
                    research_job: None,
                    research_artifact: None,
                });
            }
        }
        if self.kind_filter.includes_research() && self.actor_filter.is_none() {
            for job in &self.research_jobs {
                if self.branch_scoped
                    && let Some(branch) = self.branch_id
                    && job.job.context.branch_id != branch
                {
                    continue;
                }
                if let Some(min) = tick_min
                    && job.job.context.tick < min
                {
                    continue;
                }
                entries.push(AiActivityEntry {
                    tick: job.job.context.tick,
                    kind: AiActivityEntryKind::ResearchJob,
                    provenance: None,
                    research_job: Some(job.job.clone()),
                    research_artifact: None,
                });
                for artifact in &job.artifacts {
                    if let Some(min) = tick_min
                        && artifact.context.tick < min
                    {
                        continue;
                    }
                    entries.push(AiActivityEntry {
                        tick: artifact.context.tick,
                        kind: AiActivityEntryKind::ResearchArtifact,
                        provenance: None,
                        research_job: None,
                        research_artifact: Some(artifact.clone()),
                    });
                }
            }
        }
        entries.sort_by(|a, b| {
            b.tick.cmp(&a.tick).then_with(|| {
                let rank = |kind| match kind {
                    AiActivityEntryKind::Provenance => 0,
                    AiActivityEntryKind::ResearchJob => 1,
                    AiActivityEntryKind::ResearchArtifact => 2,
                };
                rank(a.kind).cmp(&rank(b.kind)).then_with(|| {
                    let a_id = a
                        .provenance
                        .as_ref()
                        .map(|row| row.id.to_string())
                        .or_else(|| a.research_job.as_ref().map(|job| job.job_id.clone()))
                        .or_else(|| {
                            a.research_artifact
                                .as_ref()
                                .map(|artifact| artifact.artifact_id.clone())
                        })
                        .unwrap_or_default();
                    let b_id = b
                        .provenance
                        .as_ref()
                        .map(|row| row.id.to_string())
                        .or_else(|| b.research_job.as_ref().map(|job| job.job_id.clone()))
                        .or_else(|| {
                            b.research_artifact
                                .as_ref()
                                .map(|artifact| artifact.artifact_id.clone())
                        })
                        .unwrap_or_default();
                    b_id.cmp(&a_id)
                })
            })
        });
        entries
    }

    pub fn session_checkpoints_for(
        &self,
        proposal_id: ProposalId,
    ) -> Option<(CheckpointId, CheckpointId)> {
        self.session_checkpoints
            .iter()
            .rev()
            .find(|(id, _, _)| *id == proposal_id)
            .map(|(_, before, after)| (*before, *after))
    }

    pub fn note_session_checkpoint(
        &mut self,
        proposal_id: ProposalId,
        before: CheckpointId,
        after: CheckpointId,
    ) {
        self.session_checkpoints
            .retain(|(id, _, _)| *id != proposal_id);
        self.session_checkpoints.push((proposal_id, before, after));
    }

    // -- proposals / approvals --------------------------------------------

    pub fn proposal_meta(&self, proposal_id: ProposalId) -> Option<&StoredProposal> {
        self.proposals
            .iter()
            .find(|row| row.proposal_id == proposal_id)
    }

    /// Review of a loaded payload bound to the indexed proposal metadata hash.
    pub fn review_for(&self, proposal_id: ProposalId) -> Option<ProposalReview> {
        let payload = self.payloads.get(&proposal_id)?;
        if payload.proposal_id != proposal_id {
            return None;
        }
        let mut review = review_proposal_payload(payload);
        let meta_matches = self
            .proposal_meta(proposal_id)
            .is_some_and(|meta| meta.content_hash == review.content_hash);
        review.hash_matches = review.hash_matches && meta_matches;
        Some(review)
    }

    pub fn proposal_display_state(&self, proposal: &StoredProposal, at_tick: u64) -> &'static str {
        match proposal.state {
            vitagene_persistence::ProposalState::Open => {
                if at_tick >= proposal.expires_at_tick {
                    "expired"
                } else {
                    "open"
                }
            }
            vitagene_persistence::ProposalState::Consumed => "consumed",
            vitagene_persistence::ProposalState::Revoked => "revoked",
            vitagene_persistence::ProposalState::Expired => "expired",
        }
    }

    pub fn approval_status(&self, approval: &StoredApproval) -> ApprovalDisplayStatus {
        ApprovalDisplayStatus::for_stored(approval, self.current_tick)
    }

    /// Build an explicit trusted-local-UI approval request. Requires the
    /// reviewed payload to exist and its recomputed canonical content hash to
    /// match both the proposal payload and indexed metadata.
    pub fn prepare_approve(
        &mut self,
        proposal_id: ProposalId,
        now_tick: u64,
    ) -> Result<ApproveProposalV1, AiActivityBlock> {
        if !self.repo_available {
            return Err(self.set_block(AiActivityBlock::Unavailable));
        }
        let Some(proposal) = self.proposal_meta(proposal_id).cloned() else {
            return Err(self.set_block(AiActivityBlock::ProposalNotOpen));
        };
        if proposal.state != vitagene_persistence::ProposalState::Open {
            return Err(self.set_block(AiActivityBlock::ProposalNotOpen));
        }
        if now_tick >= proposal.expires_at_tick {
            return Err(self.set_block(AiActivityBlock::ProposalExpired));
        }
        let Some(payload) = self.payloads.get(&proposal_id).cloned() else {
            return Err(self.set_block(AiActivityBlock::PayloadNotReviewed));
        };
        if payload.proposal_id != proposal_id {
            return Err(self.set_block(AiActivityBlock::PayloadMismatch));
        }
        let Some(review) = self.review_for(proposal_id) else {
            return Err(self.set_block(AiActivityBlock::PayloadMismatch));
        };
        if !review.hash_matches
            || payload.content_hash != proposal.content_hash
            || payload.preconditions.branch_id != proposal.context.branch_id
        {
            return Err(self.set_block(AiActivityBlock::HashMismatch));
        }
        let approver = ActorId::new(TRUSTED_UI_ACTOR).expect("static trusted UI actor is valid");
        let request = ApproveProposalV1 {
            proposal_id,
            content_hash: proposal.content_hash,
            approver,
            requested_expires_at_tick: None,
        };
        if request.validate().is_err() {
            return Err(self.set_block(AiActivityBlock::HashMismatch));
        }
        self.block = None;
        self.error = None;
        self.status_note_key = Some("ai.note.approve_prepared");
        Ok(request)
    }

    // -- local actor policy controls -------------------------------------

    pub fn is_intervention_capability(capability: &str) -> bool {
        matches!(
            capability,
            CAP_ALL
                | CAP_INTERVENTION
                | CAP_INTERVENTION_WILDCARD
                | CAP_INTERVENTION_PROPOSE
                | CAP_INTERVENTION_EXECUTE
                | CAP_INTERVENTION_EXECUTE_INJECT_GENOME
                | CAP_INTERVENTION_EXECUTE_REPLACE_GENOME
                | CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT
        ) || capability.starts_with("intervention.")
    }

    pub fn grant_usable_at(grant: &StoredPolicyGrant, at_tick: u64) -> bool {
        grant.state == PolicyGrantState::Active
            && grant.grant.expires_at_tick > at_tick
            && grant.grant.max_uses.is_none_or(|max| grant.uses < max)
    }

    pub fn active_intervention_grants_for(&self, actor: &str) -> Vec<StoredPolicyGrant> {
        self.grants
            .iter()
            .filter(|grant| grant.grant.actor_id.as_str() == actor)
            .filter(|grant| Self::is_intervention_capability(&grant.grant.capability))
            .filter(|grant| Self::grant_usable_at(grant, self.current_tick))
            .cloned()
            .collect()
    }

    pub fn grants_for_selected_actor(&self) -> Vec<StoredPolicyGrant> {
        let actor = self
            .selected_actor
            .clone()
            .unwrap_or_else(|| LOCAL_ACTOR_ID.to_owned());
        let mut list: Vec<StoredPolicyGrant> = self
            .grants
            .iter()
            .filter(|grant| grant.grant.actor_id.as_str() == actor)
            .cloned()
            .collect();
        list.sort_by(|a, b| {
            a.grant
                .capability
                .cmp(&b.grant.capability)
                .then_with(|| a.grant.grant_id.cmp(&b.grant.grant_id))
        });
        list
    }

    pub fn selected_grant(&self) -> Option<StoredPolicyGrant> {
        let list = self.grants_for_selected_actor();
        if list.is_empty() {
            None
        } else {
            Some(list[self.selected_grant_index.min(list.len() - 1)].clone())
        }
    }

    /// First step of the confirmed pause flow. Returns the number of active
    /// intervention grants that would be revoked.
    pub fn request_pause(&mut self, actor: &str) -> Result<usize, AiActivityBlock> {
        if !self.repo_available {
            return Err(self.set_block(AiActivityBlock::Unavailable));
        }
        let active = self.active_intervention_grants_for(actor);
        if active.is_empty() {
            return Err(self.set_block(AiActivityBlock::NoActiveGrants));
        }
        self.pause_confirm = Some(actor.to_owned());
        self.block = None;
        self.error = None;
        self.status_note_key = Some("ai.note.pause_confirm");
        Ok(active.len())
    }

    pub fn cancel_pause(&mut self) {
        self.pause_confirm = None;
    }

    /// Second step of the confirmed pause flow: returns `(actor, grant_ids)`
    /// that the UI must revoke through the policy store.
    pub fn confirm_pause(&mut self) -> Option<(String, Vec<String>)> {
        let actor = self.pause_confirm.take()?;
        let active = self.active_intervention_grants_for(&actor);
        if active.is_empty() {
            self.block = Some(AiActivityBlock::NoActiveGrants);
            return None;
        }
        let ids: Vec<String> = active
            .into_iter()
            .map(|grant| grant.grant.grant_id)
            .collect();
        self.pause_batch = Some(PauseBatch {
            actor: actor.clone(),
            total: ids.len(),
            completed: 0,
            failed: 0,
        });
        self.block = None;
        self.error = None;
        self.status_note_key = Some("ai.note.pause_in_progress");
        Some((actor, ids))
    }

    pub fn pause_confirm_count(&self) -> usize {
        self.pause_confirm
            .as_ref()
            .map(|actor| self.active_intervention_grants_for(actor).len())
            .unwrap_or(0)
    }

    pub fn regrant_ttl_expiry(&self) -> u64 {
        self.current_tick.saturating_add(GRANT_TTL_TICKS)
    }

    // -- results ----------------------------------------------------------

    pub fn record_error(&mut self, error: V2BridgeError) {
        if error.is_core(vitagene_protocol::sim::SimErrorCode::CheckpointUnavailable) {
            self.unavailable_reason = Some(error.detail().to_owned());
        }
        self.error = Some(error);
        self.block = None;
    }

    pub(super) fn set_block(&mut self, block: AiActivityBlock) -> AiActivityBlock {
        self.block = Some(block.clone());
        self.error = None;
        block
    }
}
