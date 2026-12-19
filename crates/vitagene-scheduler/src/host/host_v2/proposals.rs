use super::*;

impl HostCore {
    pub(super) fn handle_propose_v2(
        &mut self,
        request: &SimV2Request,
        payload: &vitagene_protocol::sim_v2::ProposeInterventionV1,
    ) -> SimV2Reply {
        if let Err(error) = payload.validate() {
            return self.v2_error_reply(request, SimStatus::Rejected, map_protocol_to_v2(&error));
        }
        if let Err(error) = self.require_persistence() {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        let actor = request.claimed_actor.clone();
        let tick = self.tick_u64();
        let content_hash = match payload.compute_content_hash() {
            Ok(hash) => hash,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    map_protocol_to_v2(&error),
                );
            }
        };
        let existing_proposals = match self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .catalog()
            .list_proposals(self.world_id, self.branch_id)
        {
            Ok(list) => list,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    map_persistence_to_v2(&error),
                );
            }
        };
        if let Some(stored) = existing_proposals
            .iter()
            .find(|stored| stored.idempotency_key == payload.idempotency_key)
        {
            if stored.content_hash != content_hash {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    v2_ext(
                        SimV2ExtensionCode::IdempotencyConflict,
                        false,
                        "proposal idempotency_key was already used with a different payload",
                    ),
                );
            }
            let proposal = match self
                .persistence
                .as_ref()
                .expect("checked")
                .repo
                .catalog()
                .get_proposal_payload(stored.proposal_id)
            {
                Ok(proposal) => proposal,
                Err(error) => {
                    return self.v2_error_reply(
                        request,
                        SimStatus::Rejected,
                        map_persistence_to_v2(&error),
                    );
                }
            };
            let mut reply = self.v2_result_reply(
                request,
                SimStatus::Applied,
                SimV2ReplyResultV1::ProposalReceipt(Box::new(ProposalReceiptV1 { proposal })),
            );
            reply.applied_at_tick = Some(tick);
            reply.effective_from_tick = Some(tick);
            return reply;
        }

        let policy = match self.require_policy(
            &actor,
            &[
                CAP_INTERVENTION_PROPOSE,
                CAP_INTERVENTION,
                CAP_INTERVENTION_WILDCARD,
                CAP_ALL,
            ],
            tick,
        ) {
            Ok(policy) => policy,
            Err(error) => return self.v2_error_reply(request, SimStatus::Rejected, error),
        };
        if let Err(error) = self.check_preconditions(&payload.preconditions) {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        if let Err(error) = self.sim.validate_intervention(&payload.intervention) {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                map_intervention_to_v2(&error),
            );
        }

        let existing_ids: std::collections::BTreeSet<ProposalId> = existing_proposals
            .iter()
            .map(|stored| stored.proposal_id)
            .collect();
        let proposal_id = derive_proposal_id(
            self.world_id,
            self.branch_id,
            request.session_id,
            request.request_id,
            &actor,
            content_hash,
            &existing_ids,
        );
        let proposal = match payload.clone().into_proposal(proposal_id) {
            Ok(proposal) => proposal,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    map_protocol_to_v2(&error),
                );
            }
        };
        let expires_at_tick = tick
            .saturating_add(DEFAULT_PROPOSAL_TTL_TICKS)
            .min(i64::MAX as u64);
        if expires_at_tick <= tick {
            return self.v2_error_reply(
                request,
                SimStatus::Failed,
                v2_core(
                    SimErrorCode::InvalidState,
                    false,
                    "cannot assign proposal expiry at maximum tick",
                ),
            );
        }
        let context = self.next_sidecar_context(SIDECAR_PHASE_PROPOSE);
        if let Err(error) = self.consume_request_quota(&actor, &context, tick) {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        if let Err(error) = self.consume_policy(&actor, &policy, tick) {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        if let Err(error) = self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .catalog()
            .store_proposal(&context, &proposal, expires_at_tick)
        {
            return self.v2_error_reply(request, SimStatus::Failed, map_persistence_to_v2(&error));
        }
        let mut reply = self.v2_result_reply(
            request,
            SimStatus::Applied,
            SimV2ReplyResultV1::ProposalReceipt(Box::new(ProposalReceiptV1 { proposal })),
        );
        reply.applied_at_tick = Some(tick);
        reply.effective_from_tick = Some(tick);
        reply
    }

    pub(super) fn handle_approve_v2(
        &mut self,
        request: &SimV2Request,
        payload: &vitagene_protocol::sim_v2::ApproveProposalV1,
        trusted_valid: bool,
    ) -> SimV2Reply {
        if !trusted_valid {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_ext(
                    SimV2ExtensionCode::ApprovalInvalid,
                    false,
                    "ApproveProposal requires a trusted local UI context",
                ),
            );
        }
        if let Err(error) = payload.validate() {
            return self.v2_error_reply(request, SimStatus::Rejected, map_protocol_to_v2(&error));
        }
        if let Err(error) = self.require_persistence() {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        let tick = self.tick_u64();
        let stored = match self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .catalog()
            .get_proposal(payload.proposal_id)
        {
            Ok(stored) => stored,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    map_persistence_to_v2(&error),
                );
            }
        };
        match stored.state {
            ProposalState::Open => {}
            ProposalState::Revoked => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    v2_core(SimErrorCode::InvalidState, false, "proposal was revoked"),
                );
            }
            ProposalState::Consumed => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    v2_ext(
                        SimV2ExtensionCode::ApprovalAlreadyUsed,
                        false,
                        "proposal was already consumed",
                    ),
                );
            }
            ProposalState::Expired => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    v2_ext(
                        SimV2ExtensionCode::ProposalExpired,
                        false,
                        "proposal has expired",
                    ),
                );
            }
        }
        if tick >= stored.expires_at_tick {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_ext(
                    SimV2ExtensionCode::ProposalExpired,
                    false,
                    format!(
                        "proposal expired at tick {} (current tick {tick})",
                        stored.expires_at_tick
                    ),
                ),
            );
        }
        if stored.preconditions.world_id != self.world_id
            || stored.preconditions.branch_id != self.branch_id
            || stored.preconditions.world_epoch != self.world_epoch
        {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_core(
                    SimErrorCode::StaleEpoch,
                    true,
                    "proposal belongs to a different world/branch/epoch",
                ),
            );
        }
        if stored.content_hash != payload.content_hash {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_ext(
                    SimV2ExtensionCode::ApprovalInvalid,
                    false,
                    "approval content_hash does not match proposal",
                ),
            );
        }
        let requested = payload.requested_expires_at_tick;
        if let Some(value) = requested
            && value <= tick
        {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_core(
                    SimErrorCode::InvalidPayload,
                    false,
                    "requested_expires_at_tick must be greater than the current tick",
                ),
            );
        }
        let expires_at_tick = requested
            .unwrap_or_else(|| tick.saturating_add(DEFAULT_APPROVAL_TTL_TICKS))
            .min(stored.expires_at_tick);
        if expires_at_tick <= tick {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_ext(
                    SimV2ExtensionCode::ProposalExpired,
                    false,
                    "proposal expiry leaves no valid approval window",
                ),
            );
        }
        let approval_id = derive_approval_id(
            self.world_id,
            self.branch_id,
            request.session_id,
            request.request_id,
            payload.proposal_id,
            payload.content_hash,
            &payload.approver,
            tick,
            expires_at_tick,
        );
        let approval = ApprovalV1 {
            approval_id,
            proposal_id: payload.proposal_id,
            content_hash: payload.content_hash,
            approver: payload.approver.clone(),
            issued_at_tick: tick,
            expires_at_tick,
            single_use: true,
        };
        if let Err(error) = approval.validate() {
            return self.v2_error_reply(request, SimStatus::Rejected, map_protocol_to_v2(&error));
        }
        let context = self.next_sidecar_context(SIDECAR_PHASE_APPROVE);
        if let Err(error) = self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .catalog()
            .issue_approval(&context, &approval, true)
        {
            return self.v2_error_reply(request, SimStatus::Failed, map_persistence_to_v2(&error));
        }
        let mut reply = self.v2_result_reply(
            request,
            SimStatus::Applied,
            SimV2ReplyResultV1::Approval(Box::new(approval)),
        );
        reply.applied_at_tick = Some(tick);
        reply.effective_from_tick = Some(tick);
        reply
    }

    pub(super) fn execute_capabilities(kind: &InterventionKindV1) -> Vec<&'static str> {
        let specific = match kind {
            InterventionKindV1::InjectGenome(_) => CAP_INTERVENTION_EXECUTE_INJECT_GENOME,
            InterventionKindV1::ReplaceGenomeResetVm(_) => CAP_INTERVENTION_EXECUTE_REPLACE_GENOME,
            InterventionKindV1::EditEnvironment(_) => CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT,
        };
        vec![
            specific,
            CAP_INTERVENTION_EXECUTE,
            CAP_INTERVENTION,
            CAP_INTERVENTION_WILDCARD,
            CAP_ALL,
        ]
    }

    pub(super) fn precheck_approval(
        &self,
        payload: &vitagene_protocol::sim_v2::InterventionExecuteV1,
        tick: u64,
    ) -> Result<(), SimV2ErrorV1> {
        let persistence = self
            .persistence
            .as_ref()
            .ok_or_else(|| v2_core(SimErrorCode::CheckpointUnavailable, false, "no repository"))?;
        let stored = persistence
            .repo
            .catalog()
            .get_approval(payload.approval.approval_id)
            .map_err(|error| map_persistence_to_v2(&error))?;
        if stored.context.world_id != self.world_id || stored.context.branch_id != self.branch_id {
            return Err(v2_ext(
                SimV2ExtensionCode::ApprovalInvalid,
                false,
                "approval belongs to a different world/branch",
            ));
        }
        match stored.state {
            ApprovalState::Active => {}
            ApprovalState::Consumed => {
                return Err(v2_ext(
                    SimV2ExtensionCode::ApprovalAlreadyUsed,
                    false,
                    "approval is single-use and was already consumed",
                ));
            }
            ApprovalState::Revoked => {
                return Err(v2_ext(
                    SimV2ExtensionCode::ApprovalInvalid,
                    false,
                    "approval was revoked",
                ));
            }
            ApprovalState::Expired => {
                return Err(v2_ext(
                    SimV2ExtensionCode::ApprovalExpired,
                    false,
                    "approval has expired",
                ));
            }
        }
        let approval = &stored.approval;
        if approval.approval_id != payload.approval.approval_id
            || approval.proposal_id != payload.proposal_id
            || approval.content_hash != payload.content_hash
            || approval.proposal_id != payload.approval.proposal_id
            || approval.content_hash != payload.approval.content_hash
        {
            return Err(v2_ext(
                SimV2ExtensionCode::ApprovalInvalid,
                false,
                "approval binding does not match proposal_id/content_hash",
            ));
        }
        if !approval.single_use {
            return Err(v2_ext(
                SimV2ExtensionCode::ApprovalInvalid,
                false,
                "approval is not single-use",
            ));
        }
        if tick < approval.issued_at_tick {
            return Err(v2_ext(
                SimV2ExtensionCode::ApprovalInvalid,
                false,
                format!(
                    "approval issued_at_tick {} is after current tick {tick}",
                    approval.issued_at_tick
                ),
            ));
        }
        if tick >= approval.expires_at_tick {
            return Err(v2_ext(
                SimV2ExtensionCode::ApprovalExpired,
                false,
                format!(
                    "approval expired at tick {} (current tick {tick})",
                    approval.expires_at_tick
                ),
            ));
        }
        Ok(())
    }
}
