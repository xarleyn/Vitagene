#[allow(unused_imports)]
use super::*;

impl InterventionsState {
    // -- preparation / review --------------------------------------------

    pub fn prepare_preview(
        &mut self,
        context: &ApplyWorldContext,
        genome: Option<GenomeV1>,
    ) -> Result<&InterventionPreview, InterventionBlock> {
        self.context = Some(context.clone());
        self.block = None;
        self.error = None;
        self.status_note_key = None;

        let kind = self.draft.kind;
        let origin = self.draft.selection_origin;
        if !kind.origin_allowed(origin) {
            return Err(self.set_block(InterventionBlock::Protocol(format!(
                "selection_origin {origin} is not allowed for {}",
                kind.id()
            ))));
        }
        let key_text = if self.draft.idempotency_key.trim().is_empty() {
            format!(
                "desktop-intervention/{}/t{}/r{}",
                kind.id(),
                context.expected_tick,
                context.expected_revision
            )
        } else {
            self.draft.idempotency_key.trim().to_owned()
        };
        let idempotency_key = match IdempotencyKey::new(key_text.clone()) {
            Ok(key) => key,
            Err(error) => {
                return Err(self.set_block(InterventionBlock::InvalidDraft(format!(
                    "idempotency_key: {error}"
                ))));
            }
        };
        self.draft.idempotency_key = key_text;

        let preconditions = PreconditionsV1 {
            world_id: context.world_id,
            branch_id: context.branch_id,
            world_epoch: context.world_epoch,
            expected_tick: context.expected_tick,
            expected_revision: context.expected_revision,
            expected_state_hash: context.expected_state_hash,
        };
        let (intervention, diff) = match kind {
            InterventionKindChoice::InjectGenome => {
                let Some(genome) = genome else {
                    return Err(self.set_block(InterventionBlock::NoValidatedGenome));
                };
                let x = match parse_i32(InterventionField::InjectX, &self.draft.inject_x_q16_16) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let y = match parse_i32(InterventionField::InjectY, &self.draft.inject_y_q16_16) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let orientation = match parse_i32(
                    InterventionField::InjectOrientation,
                    &self.draft.inject_orientation_q16_16,
                ) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let matter = match parse_u64(
                    InterventionField::InjectMatter,
                    &self.draft.inject_matter_raw,
                ) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let energy = match parse_u64(
                    InterventionField::InjectEnergy,
                    &self.draft.inject_energy_raw,
                ) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let placement = SpawnPlacementV1 {
                    x_q16_16: x,
                    y_q16_16: y,
                    orientation_q16_16: orientation,
                };
                let digest = genome.genome_hash();
                let params = InjectGenomeProposalV1 {
                    genome,
                    placement,
                    initial_matter_raw: matter,
                    initial_energy_raw: energy,
                    selection_origin: origin,
                };
                let delta = ExternalConservationDeltaV1::new(
                    i64::try_from(matter).unwrap_or(i64::MAX),
                    i64::try_from(energy).unwrap_or(i64::MAX),
                );
                let diff = InterventionDiff {
                    kind,
                    target: format!("new founder cell @ ({x}, {y}, {orientation})"),
                    selection_origin: origin,
                    genome_before: None,
                    genome_after: Some(digest),
                    placement: Some(placement),
                    external_delta: delta,
                    operation: None,
                    audit_label: None,
                    notes: vec![
                        "interventions.note.new_founder",
                        "interventions.note.external_input",
                    ],
                };
                (InterventionKindV1::InjectGenome(params), diff)
            }
            InterventionKindChoice::ReplaceGenomeResetVm => {
                let Some(selected) = context.selected_cell.clone() else {
                    return Err(self.set_block(InterventionBlock::NoSelectedCell));
                };
                let Some(genome) = genome else {
                    return Err(self.set_block(InterventionBlock::NoValidatedGenome));
                };
                let new_digest = genome.genome_hash();
                let params = ReplaceGenomeResetVmProposalV1 {
                    cell_id: selected.cell_id,
                    expected_current_genome: selected.genome.clone(),
                    replacement_genome: genome,
                    selection_origin: origin,
                };
                let diff = InterventionDiff {
                    kind,
                    target: format!("cell #{}", selected.cell_id),
                    selection_origin: origin,
                    genome_before: Some(selected.genome.digest),
                    genome_after: Some(new_digest),
                    placement: None,
                    external_delta: ExternalConservationDeltaV1::default(),
                    operation: None,
                    audit_label: None,
                    notes: vec![
                        "interventions.note.vm_reset",
                        "interventions.note.zero_delta",
                    ],
                };
                (InterventionKindV1::ReplaceGenomeResetVm(params), diff)
            }
            InterventionKindChoice::EditEnvironment => {
                let field_id =
                    match parse_u16(InterventionField::EnvFieldId, &self.draft.env_field_id) {
                        Ok(value) => value,
                        Err(block) => return Err(self.set_block(block)),
                    };
                let layer = match parse_u16(InterventionField::EnvLayer, &self.draft.env_layer) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let chunk_x = match parse_i32(InterventionField::EnvChunkX, &self.draft.env_chunk_x)
                {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let chunk_y = match parse_i32(InterventionField::EnvChunkY, &self.draft.env_chunk_y)
                {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let matter_delta = match parse_i64(
                    InterventionField::EnvMatterDelta,
                    &self.draft.env_matter_delta_raw,
                ) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let energy_delta = match parse_i64(
                    InterventionField::EnvEnergyDelta,
                    &self.draft.env_energy_delta_raw,
                ) {
                    Ok(value) => value,
                    Err(block) => return Err(self.set_block(block)),
                };
                let audit_label = self.draft.env_audit_label.trim().to_owned();
                if audit_label.is_empty() {
                    return Err(self.set_block(InterventionBlock::InvalidDraft(
                        "audit_label must not be empty".to_owned(),
                    )));
                }
                let (operation, description) = match self.draft.env_op {
                    EnvironmentOpDraftKind::SetLightChunk => {
                        let target =
                            match parse_i32(InterventionField::EnvValue, &self.draft.env_value) {
                                Ok(value) => value,
                                Err(block) => return Err(self.set_block(block)),
                            };
                        (
                            EnvironmentOperationV1::SetLightChunk {
                                field_id,
                                layer,
                                chunk_x,
                                chunk_y,
                                target_q16_16: target,
                            },
                            format!(
                                "SetLightChunk(field={field_id}, layer={layer}, chunk=({chunk_x},{chunk_y}), target={target})"
                            ),
                        )
                    }
                    EnvironmentOpDraftKind::ApplyMatterPulse => {
                        let delta =
                            match parse_i64(InterventionField::EnvValue, &self.draft.env_value) {
                                Ok(value) => value,
                                Err(block) => return Err(self.set_block(block)),
                            };
                        (
                            EnvironmentOperationV1::ApplyMatterPulse {
                                field_id,
                                layer,
                                chunk_x,
                                chunk_y,
                                delta_q16_16: delta,
                            },
                            format!(
                                "ApplyMatterPulse(field={field_id}, layer={layer}, chunk=({chunk_x},{chunk_y}), delta={delta})"
                            ),
                        )
                    }
                };
                let delta = ExternalConservationDeltaV1::new(matter_delta, energy_delta);
                let params = EditEnvironmentProposalV1 {
                    operations: vec![operation],
                    declared_external_delta: delta,
                    audit_label: audit_label.clone(),
                    selection_origin: origin,
                };
                let diff = InterventionDiff {
                    kind,
                    target: format!("field chunk ({chunk_x}, {chunk_y})"),
                    selection_origin: origin,
                    genome_before: None,
                    genome_after: None,
                    placement: None,
                    external_delta: delta,
                    operation: Some(description),
                    audit_label: Some(audit_label),
                    notes: vec!["interventions.note.environment_audited"],
                };
                (InterventionKindV1::EditEnvironment(params), diff)
            }
        };
        if let Err(error) = intervention.validate() {
            return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
        }
        let propose = ProposeInterventionV1 {
            preconditions: preconditions.clone(),
            idempotency_key: idempotency_key.clone(),
            intervention: intervention.clone(),
        };
        if let Err(error) = propose.validate() {
            return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
        }
        let content_hash =
            match compute_proposal_content_hash(&preconditions, &idempotency_key, &intervention) {
                Ok(hash) => hash,
                Err(error) => {
                    return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
                }
            };
        self.preview = Some(InterventionPreview {
            kind,
            selection_origin: origin,
            preconditions,
            idempotency_key,
            intervention,
            propose,
            content_hash,
            diff,
        });
        self.proposal = None;
        self.proposal_meta = None;
        self.approve_request = None;
        self.approval = None;
        self.approval_meta = None;
        self.approval_consumed = false;
        self.execute_request = None;
        self.applied = None;
        self.applied_replayed = false;
        self.status_note_key = Some("interventions.review_ready");
        Ok(self.preview.as_ref().expect("preview stored"))
    }

    pub fn prepare_propose(&mut self) -> Result<ProposeInterventionV1, InterventionBlock> {
        let Some(preview) = self.preview.as_ref() else {
            return Err(self.set_block(InterventionBlock::NotReviewed));
        };
        if !preview.has_plan() {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        Ok(preview.propose.clone())
    }

    // -- protocol transitions --------------------------------------------

    pub fn accept_proposal_receipt(
        &mut self,
        receipt: ProposalReceiptV1,
    ) -> Result<(), InterventionBlock> {
        let Some(preview) = self.preview.clone() else {
            return Err(self.set_block(InterventionBlock::NotReviewed));
        };
        if !preview.has_plan() {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        let proposal = receipt.proposal;
        if let Err(error) = proposal.validate() {
            return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
        }
        if proposal.preconditions != preview.preconditions
            || proposal.idempotency_key != preview.idempotency_key
            || proposal.intervention != preview.intervention
            || proposal.content_hash != preview.content_hash
        {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        self.proposal = Some(proposal);
        self.proposal_meta = None;
        self.approve_request = None;
        self.approval = None;
        self.approval_meta = None;
        self.approval_consumed = false;
        self.execute_request = None;
        self.applied = None;
        self.applied_replayed = false;
        self.error = None;
        self.block = None;
        self.status_note_key = Some("interventions.proposal_received");
        Ok(())
    }

    pub fn prepare_approval(
        &mut self,
        now_tick: u64,
    ) -> Result<ApproveProposalV1, InterventionBlock> {
        let Some(preview) = self.preview.clone() else {
            return Err(self.set_block(InterventionBlock::NotReviewed));
        };
        let Some(proposal) = self.proposal.clone() else {
            return Err(self.set_block(InterventionBlock::NotProposed));
        };
        if proposal.content_hash != preview.content_hash {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        if self.approval_consumed || self.applied.is_some() {
            return Err(self.set_block(InterventionBlock::ProposalNotOpen));
        }
        if let Some(meta) = &self.proposal_meta {
            if meta.proposal_id == proposal.proposal_id
                && meta.state != vitagene_persistence::ProposalState::Open
            {
                return Err(self.set_block(InterventionBlock::ProposalNotOpen));
            }
            if now_tick >= meta.expires_at_tick && meta.proposal_id == proposal.proposal_id {
                return Err(self.set_block(InterventionBlock::ProposalNotOpen));
            }
        }
        let approver = ActorId::new(TRUSTED_UI_ACTOR).expect("static trusted UI actor is valid");
        let request = ApproveProposalV1 {
            proposal_id: proposal.proposal_id,
            content_hash: proposal.content_hash,
            approver,
            requested_expires_at_tick: None,
        };
        if let Err(error) = request.validate() {
            return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
        }
        self.approve_request = Some(request.clone());
        self.error = None;
        self.block = None;
        self.status_note_key = Some("interventions.approval_prepared");
        Ok(request)
    }

    pub fn accept_approval(&mut self, approval: ApprovalV1) -> Result<(), InterventionBlock> {
        let Some(preview) = self.preview.clone() else {
            return Err(self.set_block(InterventionBlock::NotReviewed));
        };
        let Some(proposal) = self.proposal.as_ref() else {
            return Err(self.set_block(InterventionBlock::NotProposed));
        };
        if let Err(error) = approval.validate() {
            return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
        }
        if approval.proposal_id != proposal.proposal_id
            || approval.content_hash != preview.content_hash
        {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        if approval.approver.as_str() != TRUSTED_UI_ACTOR {
            return Err(self.set_block(InterventionBlock::ApprovalInvalid));
        }
        if let Some(request) = &self.approve_request
            && approval.proposal_id != request.proposal_id
        {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        self.approval = Some(approval);
        self.approval_meta = None;
        self.approval_consumed = false;
        self.error = None;
        self.block = None;
        self.status_note_key = Some("interventions.approval_received");
        Ok(())
    }

    pub fn prepare_execute(
        &mut self,
        now_tick: u64,
    ) -> Result<InterventionExecuteV1, InterventionBlock> {
        let Some(preview) = self.preview.clone() else {
            return Err(self.set_block(InterventionBlock::NotReviewed));
        };
        if !preview.has_plan() {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        let Some(proposal) = self.proposal.clone() else {
            return Err(self.set_block(InterventionBlock::NotProposed));
        };
        if self.approval_consumed {
            return Err(self.set_block(InterventionBlock::ApprovalAlreadyUsed));
        }
        if let Some(meta) = &self.proposal_meta
            && meta.state != vitagene_persistence::ProposalState::Open
        {
            return Err(self.set_block(InterventionBlock::ProposalNotOpen));
        }
        let Some(approval) = self.approval.clone() else {
            return Err(self.set_block(InterventionBlock::NotApproved));
        };
        if let Some(meta) = &self.approval_meta {
            match meta.state {
                ApprovalState::Consumed => {
                    self.approval_consumed = true;
                    return Err(self.set_block(InterventionBlock::ApprovalAlreadyUsed));
                }
                ApprovalState::Revoked => {
                    return Err(self.set_block(InterventionBlock::ApprovalInvalid));
                }
                ApprovalState::Expired => {
                    return Err(self.set_block(InterventionBlock::ApprovalExpired));
                }
                ApprovalState::Active => {}
            }
        }
        if approval.is_expired_at(now_tick) {
            return Err(self.set_block(InterventionBlock::ApprovalExpired));
        }
        if approval.proposal_id != proposal.proposal_id
            || approval.content_hash != preview.content_hash
        {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        let request = InterventionExecuteV1 {
            proposal_id: proposal.proposal_id,
            content_hash: preview.content_hash,
            approval: ApprovalReferenceV1 {
                approval_id: approval.approval_id,
                proposal_id: approval.proposal_id,
                content_hash: approval.content_hash,
            },
            idempotency_key: proposal.idempotency_key.clone(),
            expected: preview.preconditions.clone(),
        };
        if let Err(error) = request.validate() {
            return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
        }
        self.execute_request = Some(request.clone());
        self.error = None;
        self.block = None;
        self.status_note_key = Some("interventions.execute_prepared");
        Ok(request)
    }

    pub fn accept_applied(
        &mut self,
        applied: InterventionAppliedV1,
    ) -> Result<(), InterventionBlock> {
        let Some(proposal) = self.proposal.as_ref() else {
            return Err(self.set_block(InterventionBlock::NotProposed));
        };
        let Some(approval) = self.approval.as_ref() else {
            return Err(self.set_block(InterventionBlock::NotApproved));
        };
        if self.execute_request.is_none() {
            return Err(self.set_block(InterventionBlock::NotDispatched));
        }
        if let Err(error) = applied.validate() {
            return Err(self.set_block(InterventionBlock::Protocol(error.to_string())));
        }
        if applied.proposal_id != proposal.proposal_id
            || applied.approval_id != approval.approval_id
            || applied.idempotency_key != proposal.idempotency_key
            || applied.selection_origin != proposal.intervention.selection_origin()
            || applied.provenance_kind != proposal.intervention.provenance_kind()
        {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        let outcome_matches = matches!(
            (&proposal.intervention, &applied.outcome),
            (
                InterventionKindV1::InjectGenome(_),
                InterventionOutcomeV1::InjectedGenome { .. }
            ) | (
                InterventionKindV1::ReplaceGenomeResetVm(_),
                InterventionOutcomeV1::ReplacedGenomeResetVm { .. }
            ) | (
                InterventionKindV1::EditEnvironment(_),
                InterventionOutcomeV1::EditedEnvironment { .. }
            )
        );
        if !outcome_matches {
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        if let Some(existing) = &self.applied {
            if existing == &applied {
                self.applied_replayed = true;
                self.error = None;
                self.block = None;
                self.status_note_key = Some("interventions.applied_replayed");
                return Ok(());
            }
            return Err(self.set_block(InterventionBlock::ContentMismatch));
        }
        self.applied = Some(applied.clone());
        self.applied_replayed = false;
        self.approval_consumed = true;
        self.applied_history.push(applied.clone());
        if let Some(meta) = self.proposal_meta.as_mut()
            && meta.proposal_id == applied.proposal_id
        {
            meta.state = vitagene_persistence::ProposalState::Consumed;
        }
        if let Some(stored) = self
            .proposals
            .iter_mut()
            .find(|row| row.proposal_id == applied.proposal_id)
        {
            stored.state = vitagene_persistence::ProposalState::Consumed;
        }
        if let Some(meta) = self.approval_meta.as_mut()
            && meta.approval.approval_id == applied.approval_id
        {
            meta.state = ApprovalState::Consumed;
        }
        if let Some(meta) = self
            .known_approvals
            .iter_mut()
            .find(|row| row.approval.approval_id == applied.approval_id)
        {
            meta.state = ApprovalState::Consumed;
        }
        self.error = None;
        self.block = None;
        self.status_note_key = Some("interventions.applied");
        Ok(())
    }

    pub fn record_transport_error(&mut self, error: V2BridgeError) {
        if error.is_extension(vitagene_protocol::sim_v2::SimV2ExtensionCode::ApprovalAlreadyUsed) {
            self.approval_consumed = true;
        }
        if error.is_extension(vitagene_protocol::sim_v2::SimV2ExtensionCode::ApprovalExpired) {
            // Leave the approval visible; expiry is derived from its tick.
        }
        self.error = Some(error);
        self.block = None;
        self.status_note_key = Some("interventions.host_error");
    }

    pub fn record_block(&mut self, block: InterventionBlock) {
        self.error = None;
        self.block = Some(block);
        self.status_note_key = Some("interventions.blocked");
    }

    pub fn clear_error(&mut self) {
        self.error = None;
        self.block = None;
    }

    // -- admin/list updates ----------------------------------------------

    pub fn set_capabilities_loading(&mut self, loading: bool) {
        self.capabilities_loading = loading;
    }
}
