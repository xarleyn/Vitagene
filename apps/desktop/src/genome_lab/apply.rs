#[allow(unused_imports)]
use super::*;

impl GenomeLabState {
    // -- safe apply workflow ----------------------------------------------

    pub fn apply_open(&mut self, context: ApplyWorldContext) -> Result<(), ApplyBlock> {
        self.apply.open = true;
        self.apply.context = Some(context.clone());
        self.apply.reset_flow();
        self.refresh_apply_preview(&context)
    }

    pub fn apply_close(&mut self) {
        self.apply.reset_all();
    }

    pub fn apply_set_target(&mut self, target: ApplyTargetChoice) -> Result<(), ApplyBlock> {
        if self.apply.target == target {
            return Ok(());
        }
        self.apply.target = target;
        if self.apply.open
            && let Some(context) = self.apply.context.clone()
        {
            self.apply.reset_flow();
            return self.refresh_apply_preview(&context);
        }
        Ok(())
    }

    pub fn apply_set_selection_origin(
        &mut self,
        origin: SelectionOriginV1,
    ) -> Result<(), ApplyBlock> {
        if !matches!(
            origin,
            SelectionOriginV1::UserDirected | SelectionOriginV1::Mixed
        ) {
            self.apply.error = Some(ApplyBlock::InvalidOrigin);
            return Err(ApplyBlock::InvalidOrigin);
        }
        if self.apply.selection_origin == origin {
            return Ok(());
        }
        self.apply.selection_origin = origin;
        if self.apply.open
            && let Some(context) = self.apply.context.clone()
        {
            self.apply.reset_flow();
            return self.refresh_apply_preview(&context);
        }
        Ok(())
    }

    /// Recompute review snapshot/preview from the stored world context.
    pub fn apply_refresh(&mut self) -> Result<(), ApplyBlock> {
        let Some(context) = self.apply.context.clone() else {
            self.apply.review_block = Some(ApplyBlock::NoWorldContext);
            return Err(ApplyBlock::NoWorldContext);
        };
        self.apply.reset_flow();
        self.refresh_apply_preview(&context)
    }

    pub(super) fn refresh_apply_preview(
        &mut self,
        context: &ApplyWorldContext,
    ) -> Result<(), ApplyBlock> {
        self.apply.preview = None;
        self.apply.review_diff = None;
        self.apply.review_block = None;
        self.apply.error = None;
        self.apply.status_note_key = None;

        let Some(id) = self.draft_id else {
            self.apply.review_block = Some(ApplyBlock::NoDraft);
            return Err(ApplyBlock::NoDraft);
        };
        let Some(draft) = self.lab.draft(id).cloned() else {
            self.apply.review_block = Some(ApplyBlock::NoDraft);
            return Err(ApplyBlock::NoDraft);
        };
        let gate = match self.lab.apply_gate_current(id) {
            Ok(gate) => gate,
            Err(error) => {
                let detail = error.to_string();
                self.apply.review_block = Some(ApplyBlock::Protocol(detail.clone()));
                return Err(ApplyBlock::Protocol(detail));
            }
        };
        let digest = match gate {
            ApplyGate::Available { digest, .. } => digest,
            ApplyGate::Unavailable { state, .. } => {
                let block = match state {
                    DraftState::Editing => ApplyBlock::DraftNotValidated,
                    DraftState::Invalid => ApplyBlock::DraftInvalid,
                    DraftState::Valid => ApplyBlock::DraftNotValidated,
                };
                self.apply.review_block = Some(block.clone());
                return Err(block);
            }
        };
        let compiled = match compile_draft_source(draft.source()) {
            Ok(compiled) => compiled,
            Err(error) => {
                let detail = error.to_string();
                self.apply.review_block = Some(ApplyBlock::Protocol(detail.clone()));
                return Err(ApplyBlock::Protocol(detail));
            }
        };
        if compiled.digest != digest {
            let block = ApplyBlock::Protocol("validation digest mismatch".to_string());
            self.apply.review_block = Some(block.clone());
            return Err(block);
        }
        if let Some(base) = &self.base {
            self.apply.review_diff = compare_bytes(&base.bytes, &compiled.bytes).ok();
        }

        let preconditions = PreconditionsV1 {
            world_id: context.world_id,
            branch_id: context.branch_id,
            world_epoch: context.world_epoch,
            expected_tick: context.expected_tick,
            expected_revision: context.expected_revision,
            expected_state_hash: context.expected_state_hash,
        };
        if !matches!(
            self.apply.selection_origin,
            SelectionOriginV1::UserDirected | SelectionOriginV1::Mixed
        ) {
            self.apply.error = Some(ApplyBlock::InvalidOrigin);
            return Err(ApplyBlock::InvalidOrigin);
        }
        let genome_v1 = GenomeV1::new(compiled.isa_version, compiled.bytes.clone());
        let intervention = match self.apply.target {
            ApplyTargetChoice::ReplaceSelectedCell => {
                let Some(selected) = context.selected_cell.as_ref() else {
                    self.apply.review_block = Some(ApplyBlock::NoSelectedCell);
                    return Err(ApplyBlock::NoSelectedCell);
                };
                InterventionKindV1::ReplaceGenomeResetVm(ReplaceGenomeResetVmProposalV1 {
                    cell_id: selected.cell_id,
                    expected_current_genome: selected.genome.clone(),
                    replacement_genome: genome_v1,
                    selection_origin: self.apply.selection_origin,
                })
            }
            ApplyTargetChoice::InjectFounder => {
                let params = self.apply.inject_params;
                InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
                    genome: genome_v1,
                    placement: SpawnPlacementV1 {
                        x_q16_16: params.x_q16_16,
                        y_q16_16: params.y_q16_16,
                        orientation_q16_16: params.orientation_q16_16,
                    },
                    initial_matter_raw: params.initial_matter_raw,
                    initial_energy_raw: params.initial_energy_raw,
                    selection_origin: self.apply.selection_origin,
                })
            }
        };
        if let Err(error) = intervention.validate() {
            let detail = error.to_string();
            self.apply.error = Some(ApplyBlock::Protocol(detail.clone()));
            return Err(ApplyBlock::Protocol(detail));
        }
        let idempotency_text = format!(
            "vitagene-desktop/genome-lab/{}/r{}/{}",
            draft.id(),
            draft.revision().raw(),
            short_hex_bytes(&digest, 8)
        );
        let idempotency_key = match IdempotencyKey::new(idempotency_text) {
            Ok(key) => key,
            Err(error) => {
                let detail = error.to_string();
                self.apply.error = Some(ApplyBlock::Protocol(detail.clone()));
                return Err(ApplyBlock::Protocol(detail));
            }
        };
        let propose = ProposeInterventionV1 {
            preconditions: preconditions.clone(),
            idempotency_key: idempotency_key.clone(),
            intervention: intervention.clone(),
        };
        if let Err(error) = propose.validate() {
            let detail = error.to_string();
            self.apply.error = Some(ApplyBlock::Protocol(detail.clone()));
            return Err(ApplyBlock::Protocol(detail));
        }
        let content_hash =
            match compute_proposal_content_hash(&preconditions, &idempotency_key, &intervention) {
                Ok(hash) => hash,
                Err(error) => {
                    let detail = error.to_string();
                    self.apply.error = Some(ApplyBlock::Protocol(detail.clone()));
                    return Err(ApplyBlock::Protocol(detail));
                }
            };
        let preview = ApplyPreview {
            draft_id: draft.id(),
            revision: draft.revision(),
            digest,
            target: self.apply.target,
            selection_origin: self.apply.selection_origin,
            preconditions,
            idempotency_key,
            intervention,
            propose,
            content_hash,
        };
        self.apply.preview = Some(preview);
        self.apply.status_note_key = Some("lab.apply.review_ready");
        Ok(())
    }

    /// Prepare the protocol v2 `ProposeIntervention` request. No host receipt
    /// is fabricated; the current SimBridge has no v2 transport.
    pub fn apply_prepare_propose(&mut self) -> Result<ProposeInterventionV1, ApplyBlock> {
        let preview = self
            .apply
            .preview
            .as_ref()
            .ok_or_else(|| {
                self.apply
                    .review_block
                    .clone()
                    .unwrap_or(ApplyBlock::DraftNotValidated)
            })?
            .clone();
        self.verify_preview_is_current(&preview)?;
        self.apply.propose_attempted = true;
        Ok(preview.propose)
    }

    /// UI attempt to send `ProposeIntervention`: records the honest
    /// `TransportUnavailable` state instead of faking a proposal receipt.
    pub fn apply_propose_unavailable(&mut self) -> ApplyBlock {
        self.apply.propose_attempted = true;
        self.apply.error = Some(ApplyBlock::TransportUnavailable);
        self.apply.status_note_key = Some("lab.apply.propose_unavailable");
        ApplyBlock::TransportUnavailable
    }

    pub(super) fn verify_preview_is_current(
        &self,
        preview: &ApplyPreview,
    ) -> Result<(), ApplyBlock> {
        let Some(draft) = self.draft() else {
            return Err(ApplyBlock::NoDraft);
        };
        if draft.id() != preview.draft_id || draft.revision() != preview.revision {
            return Err(ApplyBlock::ContentMismatch);
        }
        let gate = self
            .lab
            .apply_gate_current(draft.id())
            .map_err(|error| ApplyBlock::Protocol(error.to_string()))?;
        match gate {
            ApplyGate::Available { digest, .. } if digest == preview.digest => Ok(()),
            _ => Err(ApplyBlock::ContentMismatch),
        }
    }

    /// Accept a host `ProposalReceipt` (VIT-65 transport seam). Verifies the
    /// binding to the locally reviewed preconditions/idempotency/intervention
    /// and content hash.
    pub fn apply_receive_proposal(&mut self, receipt: ProposalReceiptV1) -> Result<(), ApplyBlock> {
        let preview = self
            .apply
            .preview
            .as_ref()
            .ok_or(ApplyBlock::NotProposed)?
            .clone();
        self.verify_preview_is_current(&preview)?;
        let proposal = receipt.proposal;
        if let Err(error) = proposal.validate() {
            return self.block_apply(ApplyBlock::Protocol(error.to_string()));
        }
        if proposal.preconditions != preview.preconditions
            || proposal.idempotency_key != preview.idempotency_key
            || proposal.intervention != preview.intervention
            || proposal.content_hash != preview.content_hash
        {
            return self.block_apply(ApplyBlock::ContentMismatch);
        }
        self.apply.proposal = Some(proposal);
        self.apply.proposal_expires_at_tick = None;
        self.apply.error = None;
        self.apply.status_note_key = Some("lab.apply.proposal_verified");
        Ok(())
    }

    /// Attach host-side proposal expiry metadata after `get_proposal`.
    pub fn apply_set_proposal_expiry(
        &mut self,
        proposal_id: vitagene_protocol::sim_v2::ProposalId,
        expires_at_tick: u64,
    ) {
        if self
            .apply
            .proposal
            .as_ref()
            .is_some_and(|proposal| proposal.proposal_id == proposal_id)
        {
            self.apply.proposal_expires_at_tick = Some(expires_at_tick);
        }
    }

    pub fn apply_propose_failed(&mut self, block: ApplyBlock) {
        self.apply.propose_attempted = true;
        self.apply.error = Some(block);
        self.apply.status_note_key = Some("lab.apply.propose_failed");
    }

    pub fn apply_approve_failed(&mut self, block: ApplyBlock) {
        self.apply.approve_request = None;
        self.apply.error = Some(block);
        self.apply.status_note_key = Some("lab.apply.approve_failed");
    }

    /// Prepare the trusted-UI `ApproveProposal` request bound to the host
    /// proposal id/content hash. No host approval is fabricated.
    pub fn apply_prepare_approval(
        &mut self,
        requested_expires_at_tick: Option<u64>,
        now_tick: u64,
    ) -> Result<ApproveProposalV1, ApplyBlock> {
        let Some(preview) = self.apply.preview.clone() else {
            return self.block_apply(ApplyBlock::NotProposed);
        };
        self.verify_preview_is_current(&preview)?;
        let Some(proposal) = self.apply.proposal.as_ref() else {
            return self.block_apply(ApplyBlock::NotProposed);
        };
        if proposal.content_hash != preview.content_hash {
            return self.block_apply(ApplyBlock::ContentMismatch);
        }
        if let Some(expires) = requested_expires_at_tick
            && expires <= now_tick
        {
            return self.block_apply(ApplyBlock::InvalidExpiry);
        }
        let approver = match ActorId::new(TRUSTED_UI_ACTOR) {
            Ok(actor) => actor,
            Err(error) => return self.block_apply(ApplyBlock::Protocol(error.to_string())),
        };
        let request = ApproveProposalV1 {
            proposal_id: proposal.proposal_id,
            content_hash: proposal.content_hash,
            approver,
            requested_expires_at_tick,
        };
        if let Err(error) = request.validate() {
            return self.block_apply(ApplyBlock::Protocol(error.to_string()));
        }
        self.apply.approve_request = Some(request.clone());
        self.apply.error = None;
        self.apply.status_note_key = Some("lab.apply.approval_unavailable");
        Ok(request)
    }

    /// Accept a host-issued `ApprovalV1` (VIT-65 transport seam).
    pub fn apply_receive_approval(&mut self, approval: ApprovalV1) -> Result<(), ApplyBlock> {
        let Some(preview) = self.apply.preview.clone() else {
            return self.block_apply(ApplyBlock::NotProposed);
        };
        self.verify_preview_is_current(&preview)?;
        let Some(proposal) = self.apply.proposal.as_ref() else {
            return self.block_apply(ApplyBlock::NotProposed);
        };
        if let Err(error) = approval.validate() {
            return self.block_apply(ApplyBlock::Protocol(error.to_string()));
        }
        if approval.proposal_id != proposal.proposal_id
            || approval.content_hash != proposal.content_hash
        {
            return self.block_apply(ApplyBlock::ContentMismatch);
        }
        if let Some(request) = self.apply.approve_request.as_ref()
            && approval.approver != request.approver
        {
            return self.block_apply(ApplyBlock::ApprovalMismatch);
        }
        self.apply.approval = Some(approval);
        self.apply.approval_consumed = false;
        self.apply.error = None;
        self.apply.status_note_key = Some("lab.apply.approval_received");
        Ok(())
    }

    /// Build the `ExecuteIntervention` request when approval is valid, unexpired
    /// and unused. Does not mark the approval consumed by itself.
    pub fn apply_prepare_execute(
        &mut self,
        current_tick: u64,
    ) -> Result<InterventionExecuteV1, ApplyBlock> {
        let Some(preview) = self.apply.preview.clone() else {
            return self.block_apply(ApplyBlock::NotProposed);
        };
        self.verify_preview_is_current(&preview)?;
        if self.apply.proposal.is_none() {
            return self.block_apply(ApplyBlock::NotProposed);
        }
        if self.apply.approval_consumed {
            return self.block_apply(ApplyBlock::ApprovalAlreadyUsed);
        }
        if let Some(expires) = self.apply.proposal_expires_at_tick
            && current_tick >= expires
        {
            return self.block_apply(ApplyBlock::InvalidExpiry);
        }
        let Some(proposal) = self.apply.proposal.as_ref() else {
            return self.block_apply(ApplyBlock::NotProposed);
        };
        let proposal_id = proposal.proposal_id;
        let Some(approval) = self.apply.approval.as_ref() else {
            return self.block_apply(ApplyBlock::NotApproved);
        };
        if approval.is_expired_at(current_tick) {
            return self.block_apply(ApplyBlock::ApprovalExpired);
        }
        if approval.proposal_id != proposal_id || approval.content_hash != preview.content_hash {
            return self.block_apply(ApplyBlock::ContentMismatch);
        }
        let request = InterventionExecuteV1 {
            proposal_id,
            content_hash: preview.content_hash,
            approval: ApprovalReferenceV1 {
                approval_id: approval.approval_id,
                proposal_id: approval.proposal_id,
                content_hash: approval.content_hash,
            },
            idempotency_key: preview.idempotency_key.clone(),
            expected: preview.preconditions.clone(),
        };
        if let Err(error) = request.validate() {
            return self.block_apply(ApplyBlock::Protocol(error.to_string()));
        }
        Ok(request)
    }

    /// Dispatch `ExecuteIntervention` through the transport seam. With
    /// `transport_available = false` this records an explicit
    /// `TransportUnavailable` error and never consumes approval or fakes apply.
    pub fn apply_execute_via_transport(
        &mut self,
        current_tick: u64,
        transport_available: bool,
    ) -> Result<(), ApplyBlock> {
        let request = self.apply_prepare_execute(current_tick)?;
        if !transport_available {
            self.apply.error = Some(ApplyBlock::TransportUnavailable);
            self.apply.status_note_key = Some("lab.apply.execute_unavailable");
            return Err(ApplyBlock::TransportUnavailable);
        }
        self.apply.execute_request = Some(request);
        self.apply.approval_consumed = true;
        self.apply.error = None;
        self.apply.status_note_key = Some("lab.apply.execute_dispatched");
        Ok(())
    }

    /// Begin a real transport execute: builds the request and records it for
    /// correlation, but does not mark the approval consumed until the host
    /// replies `InterventionApplied` (a rejected/busy execute leaves the
    /// approval usable for retry).
    pub fn apply_begin_execute(
        &mut self,
        current_tick: u64,
    ) -> Result<InterventionExecuteV1, ApplyBlock> {
        let request = self.apply_prepare_execute(current_tick)?;
        self.apply.execute_request = Some(request.clone());
        self.apply.error = None;
        self.apply.status_note_key = Some("lab.apply.execute_dispatched");
        Ok(request)
    }

    /// Record a typed host/transport failure for execute without faking apply
    /// or consuming the approval (except single-use already-used).
    pub fn apply_execute_failed(&mut self, block: ApplyBlock) {
        if matches!(block, ApplyBlock::ApprovalAlreadyUsed) {
            self.apply.approval_consumed = true;
        }
        self.apply.error = Some(block);
        self.apply.status_note_key = Some("lab.apply.execute_failed");
    }

    /// Accept the host `InterventionApplied` ack (VIT-65 transport seam).
    pub fn apply_receive_applied(
        &mut self,
        applied: InterventionAppliedV1,
    ) -> Result<(), ApplyBlock> {
        let Some(proposal) = self.apply.proposal.as_ref() else {
            return self.block_apply(ApplyBlock::NotProposed);
        };
        let Some(approval) = self.apply.approval.as_ref() else {
            return self.block_apply(ApplyBlock::NotApproved);
        };
        if self.apply.execute_request.is_none() {
            return self.block_apply(ApplyBlock::NotDispatched);
        }
        if let Err(error) = applied.validate() {
            return self.block_apply(ApplyBlock::Protocol(error.to_string()));
        }
        if applied.proposal_id != proposal.proposal_id
            || applied.approval_id != approval.approval_id
            || applied.idempotency_key != proposal.idempotency_key
            || applied.selection_origin != proposal.intervention.selection_origin()
        {
            return self.block_apply(ApplyBlock::ContentMismatch);
        }
        let outcome_matches = matches!(
            (&proposal.intervention, &applied.outcome),
            (
                InterventionKindV1::InjectGenome(_),
                InterventionOutcomeV1::InjectedGenome { .. }
            ) | (
                InterventionKindV1::ReplaceGenomeResetVm(_),
                InterventionOutcomeV1::ReplacedGenomeResetVm { .. }
            )
        );
        if !outcome_matches {
            return self.block_apply(ApplyBlock::ContentMismatch);
        }
        if let Some(existing) = &self.apply.applied {
            if existing == &applied {
                self.apply.applied_replayed = true;
                self.apply.approval_consumed = true;
                self.apply.error = None;
                self.apply.status_note_key = Some("lab.apply.applied_replayed");
                return Ok(());
            }
            return self.block_apply(ApplyBlock::ContentMismatch);
        }
        self.apply.applied = Some(applied);
        self.apply.applied_replayed = false;
        self.apply.approval_consumed = true;
        self.apply.error = None;
        self.apply.status_note_key = Some("lab.apply.applied");
        Ok(())
    }

    pub(super) fn block_apply<T>(&mut self, block: ApplyBlock) -> Result<T, ApplyBlock> {
        self.apply.error = Some(block.clone());
        Err(block)
    }
}
