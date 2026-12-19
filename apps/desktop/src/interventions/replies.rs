#[allow(unused_imports)]
use super::*;

impl InterventionsState {
    pub fn apply_capabilities_result(
        &mut self,
        result: Result<Vec<StoredPolicyGrant>, V2BridgeError>,
    ) {
        self.capabilities_loading = false;
        match result {
            Ok(mut grants) => {
                grants.sort_by(|a, b| {
                    a.grant
                        .capability
                        .cmp(&b.grant.capability)
                        .then_with(|| a.grant.grant_id.cmp(&b.grant.grant_id))
                });
                self.capabilities = grants;
                self.capabilities_loaded = true;
            }
            Err(error) => {
                self.record_transport_error(error);
            }
        }
    }

    pub fn apply_grant_result(&mut self, result: Result<StoredPolicyGrant, V2BridgeError>) {
        match result {
            Ok(grant) => {
                if let Some(existing) = self
                    .capabilities
                    .iter_mut()
                    .find(|row| row.grant.grant_id == grant.grant.grant_id)
                {
                    *existing = grant;
                } else {
                    self.capabilities.push(grant);
                }
                self.error = None;
                self.status_note_key = Some("interventions.granted");
            }
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn apply_quota_result(&mut self, result: Result<QuotaAccount, V2BridgeError>) {
        match result {
            Ok(account) => {
                self.quota = Some(account);
            }
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn apply_proposals_result(&mut self, result: Result<Vec<StoredProposal>, V2BridgeError>) {
        self.proposals_loading = false;
        match result {
            Ok(mut list) => {
                list.sort_by(|a, b| {
                    b.created_at
                        .cmp(&a.created_at)
                        .then_with(|| a.proposal_id.to_hex().cmp(&b.proposal_id.to_hex()))
                });
                self.proposals = list;
                self.proposals_loaded = true;
            }
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn apply_proposal_meta_result(&mut self, result: Result<StoredProposal, V2BridgeError>) {
        match result {
            Ok(meta) => self.merge_proposal_meta(meta),
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn merge_proposal_meta(&mut self, meta: StoredProposal) {
        if self
            .proposal
            .as_ref()
            .is_some_and(|proposal| proposal.proposal_id == meta.proposal_id)
        {
            self.proposal_meta = Some(meta.clone());
        }
        if let Some(existing) = self
            .proposals
            .iter_mut()
            .find(|row| row.proposal_id == meta.proposal_id)
        {
            *existing = meta;
        }
    }

    pub fn apply_proposal_payload_result(
        &mut self,
        result: Result<InterventionProposalV1, V2BridgeError>,
    ) {
        match result {
            Ok(payload) => {
                if self
                    .selected_proposal
                    .is_none_or(|id| id == payload.proposal_id)
                {
                    self.selected_proposal = Some(payload.proposal_id);
                    self.selected_payload = Some(payload);
                }
            }
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn apply_approval_meta_result(&mut self, result: Result<StoredApproval, V2BridgeError>) {
        match result {
            Ok(meta) => self.merge_approval_meta(meta),
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn merge_approval_meta(&mut self, meta: StoredApproval) {
        let approval_id = meta.approval.approval_id;
        if let Some(existing) = self
            .known_approvals
            .iter_mut()
            .find(|row| row.approval.approval_id == approval_id)
        {
            *existing = meta.clone();
        } else {
            self.known_approvals.push(meta.clone());
        }
        if self
            .approval
            .as_ref()
            .is_some_and(|approval| approval.approval_id == approval_id)
        {
            if meta.state == ApprovalState::Consumed {
                self.approval_consumed = true;
            }
            self.approval_meta = Some(meta);
        }
    }

    pub fn apply_provenance_result(
        &mut self,
        result: Result<Vec<ProvenanceRecordRow>, V2BridgeError>,
    ) {
        self.provenance_loading = false;
        match result {
            Ok(mut rows) => {
                rows.sort_by(|a, b| {
                    b.context
                        .tick
                        .cmp(&a.context.tick)
                        .then_with(|| b.id.cmp(&a.id))
                });
                self.provenance = rows;
                self.provenance_loaded = true;
            }
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn apply_provenance_row_result(
        &mut self,
        result: Result<ProvenanceRecordRow, V2BridgeError>,
    ) {
        match result {
            Ok(row) => {
                if let Some(existing) = self.provenance.iter_mut().find(|item| item.id == row.id) {
                    *existing = row;
                } else {
                    self.provenance.push(row);
                }
            }
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn apply_revoke_result(&mut self, op: &InterventionOp, result: Result<(), V2BridgeError>) {
        match result {
            Ok(()) => {
                self.error = None;
                match op {
                    InterventionOp::RevokeProposal(_) | InterventionOp::RevokeApproval(_) => {
                        self.status_note_key = Some("interventions.revoked");
                    }
                    InterventionOp::RevokeCapability { .. } => {
                        if let InterventionOp::RevokeCapability { grant_id } = op
                            && let Some(grant) = self
                                .capabilities
                                .iter_mut()
                                .find(|row| row.grant.grant_id == *grant_id)
                        {
                            grant.state = PolicyGrantState::Revoked;
                        }
                        self.status_note_key = Some("interventions.cap_revoked");
                    }
                    _ => {}
                }
            }
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn apply_idempotency_result(
        &mut self,
        result: Result<Option<IdempotencyRecord>, V2BridgeError>,
    ) {
        match result {
            Ok(record) => self.idempotency_record = record,
            Err(error) => self.record_transport_error(error),
        }
    }

    pub fn select_proposal(&mut self, proposal_id: Option<ProposalId>) {
        self.selected_proposal = proposal_id;
        self.selected_payload = None;
    }

    pub fn select_provenance(&mut self, row_id: Option<i64>) {
        self.selected_provenance = row_id;
    }

    pub fn provenance_by_id(&self, row_id: i64) -> Option<&ProvenanceRecordRow> {
        self.provenance.iter().find(|row| row.id == row_id)
    }

    /// Checkpoint-before/after recorded by an applied result in this UI
    /// session for `proposal_id` (sidecar provenance itself does not store
    /// checkpoint IDs).
    pub fn checkpoints_for_proposal(
        &self,
        proposal_id: ProposalId,
    ) -> Option<(CheckpointId, CheckpointId)> {
        self.applied_history
            .iter()
            .rev()
            .find(|applied| applied.proposal_id == proposal_id)
            .map(|applied| (applied.checkpoint_before, applied.checkpoint_after))
    }

    pub(super) fn set_block(&mut self, block: InterventionBlock) -> InterventionBlock {
        self.block = Some(block.clone());
        self.error = None;
        block
    }
}

pub(super) fn parse_i32(field: InterventionField, raw: &str) -> Result<i32, InterventionBlock> {
    raw.trim()
        .parse::<i32>()
        .map_err(|error| InterventionBlock::InvalidDraft(format!("{}: {error}", field.label_key())))
}

pub(super) fn parse_i64(field: InterventionField, raw: &str) -> Result<i64, InterventionBlock> {
    raw.trim()
        .parse::<i64>()
        .map_err(|error| InterventionBlock::InvalidDraft(format!("{}: {error}", field.label_key())))
}

pub(super) fn parse_u16(field: InterventionField, raw: &str) -> Result<u16, InterventionBlock> {
    raw.trim()
        .parse::<u16>()
        .map_err(|error| InterventionBlock::InvalidDraft(format!("{}: {error}", field.label_key())))
}

pub(super) fn parse_u64(field: InterventionField, raw: &str) -> Result<u64, InterventionBlock> {
    raw.trim()
        .parse::<u64>()
        .map_err(|error| InterventionBlock::InvalidDraft(format!("{}: {error}", field.label_key())))
}

// Local helper used by tests/UI for quota scope formatting.
pub fn actor_quota_scope(actor: &ActorId) -> String {
    format!(
        "{}{}",
        vitagene_scheduler::QUOTA_SCOPE_ACTOR_PREFIX,
        actor.as_str()
    )
}
