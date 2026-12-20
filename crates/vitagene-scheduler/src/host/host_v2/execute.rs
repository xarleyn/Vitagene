use super::*;

impl HostCore {
    pub(super) fn rollback_branch_to_pre(
        &mut self,
        pre_snapshot: &WorldSnapshotV2,
        expected_head: Option<CheckpointId>,
        capture_tick: u64,
    ) {
        let metrics = self.generation_metrics_v1();
        let cursor = self.journal_cursor_v1();
        let _ = self.commit_snapshot_checkpoint(
            pre_snapshot,
            expected_head,
            capture_tick,
            metrics,
            cursor,
        );
    }

    pub(super) fn handle_execute_v2(
        &mut self,
        request: &SimV2Request,
        payload: &vitagene_protocol::sim_v2::InterventionExecuteV1,
        trusted_valid: bool,
    ) -> SimV2Reply {
        if self.state != SimState::Paused {
            let (code, retryable, detail) = match self.state {
                SimState::Running | SimState::Stepping | SimState::Restoring => (
                    SimErrorCode::Busy,
                    true,
                    "v2 interventions apply only at a committed boundary; pause the host first",
                ),
                SimState::Error => (
                    SimErrorCode::InvalidState,
                    false,
                    "v2 interventions cannot apply in error state",
                ),
                SimState::Paused => unreachable!(),
            };
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_core(code, retryable, detail),
            );
        }
        if let Err(error) = payload.validate() {
            return self.v2_error_reply(request, SimStatus::Rejected, map_protocol_to_v2(&error));
        }
        if let Err(error) = self.require_persistence() {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        let tick = self.tick_u64();
        // Durable idempotency replay happens before preconditions/approval/
        // policy spend: same key+content returns the original result.
        match self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .catalog()
            .get_idempotency(self.world_id, self.branch_id, &payload.idempotency_key)
        {
            Ok(Some(record)) => {
                let same_binding = record.content_hash == payload.content_hash
                    && record.proposal_id == Some(payload.proposal_id)
                    && record.approval_id == Some(payload.approval.approval_id);
                if !same_binding {
                    return self.v2_error_reply(
                        request,
                        SimStatus::Rejected,
                        v2_ext(
                            SimV2ExtensionCode::IdempotencyConflict,
                            false,
                            "idempotency_key was already used with a different intervention content/binding",
                        ),
                    );
                }
                match InterventionAppliedV1::decode(&record.result_payload) {
                    Ok(applied) => {
                        let mut reply = self.v2_result_reply(
                            request,
                            SimStatus::Applied,
                            SimV2ReplyResultV1::InterventionApplied(Box::new(applied)),
                        );
                        reply.accepted_at_tick = Some(record.context.tick);
                        reply.applied_at_tick = Some(record.context.tick);
                        reply.effective_from_tick = Some(record.context.tick);
                        return reply;
                    }
                    Err(error) => {
                        return self.v2_error_reply(
                            request,
                            SimStatus::Failed,
                            v2_core(
                                SimErrorCode::PersistenceFailure,
                                false,
                                format!("cached idempotency result is invalid: {error}"),
                            ),
                        );
                    }
                }
            }
            Ok(None) => {}
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Rejected,
                    map_persistence_to_v2(&error),
                );
            }
        }
        if let Err(error) = self.check_preconditions(&payload.expected) {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        let stored_proposal = match self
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
        match stored_proposal.state {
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
                        "proposal was already consumed by another execution",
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
        if tick >= stored_proposal.expires_at_tick {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_ext(
                    SimV2ExtensionCode::ProposalExpired,
                    false,
                    format!(
                        "proposal expired at tick {} (current tick {tick})",
                        stored_proposal.expires_at_tick
                    ),
                ),
            );
        }
        let proposal = match self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .catalog()
            .get_proposal_payload(payload.proposal_id)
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
        if proposal.proposal_id != payload.proposal_id
            || proposal.content_hash != payload.content_hash
            || stored_proposal.content_hash != payload.content_hash
        {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_ext(
                    SimV2ExtensionCode::ApprovalInvalid,
                    false,
                    "proposal_id/content_hash does not match stored proposal",
                ),
            );
        }
        let actor = request.claimed_actor.clone();
        let capabilities = Self::execute_capabilities(&proposal.intervention);
        let policy = match self.require_policy(&actor, &capabilities, tick) {
            Ok(policy) => policy,
            Err(error) => return self.v2_error_reply(request, SimStatus::Rejected, error),
        };
        if let Err(error) = self.precheck_approval(payload, tick) {
            return self.v2_error_reply(request, SimStatus::Rejected, error);
        }
        if let Err(error) = self.sim.validate_intervention(&proposal.intervention) {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                map_intervention_to_v2(&error),
            );
        }

        // Also reject hard actor quota before any durable checkpoint/approval
        // consumption.
        {
            let scope = format!("{QUOTA_SCOPE_ACTOR_PREFIX}{}", actor.as_str());
            let persistence = self.persistence.as_ref().expect("checked");
            match persistence
                .repo
                .catalog()
                .get_quota_account(&scope, QUOTA_UNIT_REQUEST_COUNT)
            {
                Ok(account) => {
                    if let Some(limit) = account.hard_limit {
                        let needed = account
                            .consumed
                            .checked_add(account.reserved)
                            .and_then(|value| value.checked_add(1))
                            .unwrap_or(u64::MAX);
                        if needed > limit {
                            return self.v2_error_reply(
                                request,
                                SimStatus::Rejected,
                                v2_core(
                                    SimErrorCode::QuotaExceeded,
                                    false,
                                    format!(
                                        "actor quota exhausted for {scope}/{QUOTA_UNIT_REQUEST_COUNT}: required {needed}, limit {limit}"
                                    ),
                                ),
                            );
                        }
                    }
                }
                Err(error) => {
                    return self.v2_error_reply(
                        request,
                        SimStatus::Rejected,
                        map_persistence_to_v2(&error),
                    );
                }
            }
        }

        // Both pinned checkpoints must be restorable under this host's
        // limits. Reject a large source world before copying it.
        let max_raw_bytes = self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .cas()
            .limits()
            .max_raw_bytes;
        let budget = self.limits.save_restore_work_budget;
        if let Err(error) =
            self.sim
                .check_snapshot_capture(max_raw_bytes, budget, "checkpoint-before")
        {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_core(error.code, error.retryable, error.detail),
            );
        }
        let pre_snapshot = match self.sim.to_snapshot_v2_complete(self.world_id) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Failed,
                    v2_core(
                        SimErrorCode::PersistenceFailure,
                        false,
                        format!("failed to capture checkpoint-before snapshot: {error}"),
                    ),
                );
            }
        };
        let metrics = self.generation_metrics_v1();
        let cursor = self.journal_cursor_v1();
        let pre_head = match self
            .persistence
            .as_ref()
            .expect("checked")
            .repo
            .branch_head(self.branch_id)
        {
            Ok(head) => head,
            Err(PersistenceError::BranchNotFound { .. }) => None,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Failed,
                    map_persistence_to_v2(&error),
                );
            }
        };
        // Dry-run on a private world with its own replay log. On rejection
        // discard both without advancing the branch or consuming approval.
        let mut staged = match Simulation::from_snapshot_v2(&pre_snapshot) {
            Ok(sim) => sim,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Failed,
                    v2_core(
                        SimErrorCode::Internal,
                        false,
                        format!("failed to stage simulation for intervention: {error}"),
                    ),
                );
            }
        };
        staged.runtime = self.sim.execution_runtime();
        let applied_sim = match staged.apply_intervention(&proposal.intervention) {
            Ok(applied) => applied,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Failed,
                    map_intervention_to_v2(&error),
                );
            }
        };
        if !staged.audit().balanced {
            return self.v2_error_reply(
                request,
                SimStatus::Failed,
                v2_core(
                    SimErrorCode::Internal,
                    false,
                    "intervention conservation audit did not close",
                ),
            );
        }
        let outcome = match &applied_sim.outcome {
            AppliedInterventionOutcome::InjectedGenome { cell_id, genome_id } => {
                let Some(genome) = genome_ref_for_id(&staged, *genome_id) else {
                    return self.v2_error_reply(
                        request,
                        SimStatus::Failed,
                        v2_core(SimErrorCode::Internal, false, "injected genome missing"),
                    );
                };
                InterventionOutcomeV1::InjectedGenome {
                    cell_id: *cell_id,
                    genome,
                }
            }
            AppliedInterventionOutcome::ReplacedGenomeResetVm {
                cell_id,
                previous_genome_id,
                new_genome_id,
            } => {
                let Some(previous_genome) = genome_ref_for_id(&staged, *previous_genome_id) else {
                    return self.v2_error_reply(
                        request,
                        SimStatus::Failed,
                        v2_core(SimErrorCode::Internal, false, "previous genome missing"),
                    );
                };
                let Some(new_genome) = genome_ref_for_id(&staged, *new_genome_id) else {
                    return self.v2_error_reply(
                        request,
                        SimStatus::Failed,
                        v2_core(SimErrorCode::Internal, false, "new genome missing"),
                    );
                };
                InterventionOutcomeV1::ReplacedGenomeResetVm {
                    cell_id: *cell_id,
                    previous_genome,
                    new_genome,
                }
            }
            AppliedInterventionOutcome::EditedEnvironment {
                operation_count,
                audit_label,
            } => InterventionOutcomeV1::EditedEnvironment {
                operation_count: *operation_count,
                audit_label: audit_label.clone(),
            },
        };
        if let Err(error) = staged.check_snapshot_capture(max_raw_bytes, budget, "checkpoint-after")
        {
            return self.v2_error_reply(
                request,
                SimStatus::Rejected,
                v2_core(error.code, error.retryable, error.detail),
            );
        }
        let post_snapshot = match staged.to_snapshot_v2_complete(self.world_id) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Failed,
                    v2_core(
                        SimErrorCode::PersistenceFailure,
                        false,
                        format!("failed to capture checkpoint-after snapshot: {error}"),
                    ),
                );
            }
        };
        let post_metrics = {
            let mut depths: Vec<u32> = staged.cells().iter().map(|cell| cell.birth_depth).collect();
            depths.sort_unstable();
            let population = depths.len() as u64;
            let median_birth_depth_q16_16 = if depths.is_empty() {
                None
            } else if depths.len() % 2 == 1 {
                Some(i64::from(depths[depths.len() / 2]) * 65_536)
            } else {
                let left = i64::from(depths[depths.len() / 2 - 1]);
                let right = i64::from(depths[depths.len() / 2]);
                Some((left + right) * 32_768)
            };
            let p95_birth_depth = if depths.is_empty() {
                0
            } else {
                let rank = (depths.len() * 95).div_ceil(100).max(1);
                depths[rank.saturating_sub(1).min(depths.len() - 1)]
            };
            let max_birth_depth = depths.last().copied().unwrap_or(0);
            vitagene_protocol::GenerationMetricsV1 {
                population,
                median_birth_depth_q16_16,
                p95_birth_depth,
                max_birth_depth,
                median_depth_high_water_q16_16: median_birth_depth_q16_16,
                max_depth_high_water: max_birth_depth,
            }
        };
        let post_cursor = {
            let metadata = staged.replay_log().metadata();
            vitagene_protocol::JournalCursorV1 {
                segment_index: metadata.sealed_segment_count,
                record_offset: metadata.active_record_count,
                sequence: metadata.last_seq.unwrap_or(0),
            }
        };
        // ADR-0012: make the before checkpoint durable before publishing
        // the after checkpoint or applying the staged world to the host.
        let checkpoint_before =
            match self.commit_snapshot_checkpoint(&pre_snapshot, pre_head, tick, metrics, cursor) {
                Ok(id) => id,
                Err(error) => {
                    return self.v2_error_reply(
                        request,
                        SimStatus::Failed,
                        map_persistence_to_v2(&error),
                    );
                }
            };
        if let Err(error) = self.verify_checkpoint_committed(checkpoint_before) {
            return self.v2_error_reply(request, SimStatus::Failed, error);
        }
        let checkpoint_after = match self.commit_snapshot_checkpoint(
            &post_snapshot,
            Some(checkpoint_before),
            tick,
            post_metrics,
            post_cursor,
        ) {
            Ok(id) => id,
            Err(error) => {
                return self.v2_error_reply(
                    request,
                    SimStatus::Failed,
                    map_persistence_to_v2(&error),
                );
            }
        };
        let new_revision = self.revision.saturating_add(1);
        let provenance_kind = proposal.intervention.provenance_kind();
        let selection_origin = proposal.intervention.selection_origin();
        let applied = InterventionAppliedV1 {
            proposal_id: payload.proposal_id,
            approval_id: payload.approval.approval_id,
            idempotency_key: payload.idempotency_key.clone(),
            provenance_kind,
            selection_origin,
            external_delta: applied_sim.external_delta,
            outcome,
            checkpoint_before,
            checkpoint_after,
            counts_as_natural_mutation: false,
        };
        if let Err(error) = applied.validate() {
            self.rollback_branch_to_pre(&pre_snapshot, Some(checkpoint_after), tick);
            return self.v2_error_reply(
                request,
                SimStatus::Failed,
                v2_core(
                    SimErrorCode::Internal,
                    false,
                    format!("builder produced invalid InterventionAppliedV1: {error}"),
                ),
            );
        }
        let result_payload = match applied.encode() {
            Ok(bytes) => bytes,
            Err(error) => {
                self.rollback_branch_to_pre(&pre_snapshot, Some(checkpoint_after), tick);
                return self.v2_error_reply(
                    request,
                    SimStatus::Failed,
                    v2_core(
                        SimErrorCode::Internal,
                        false,
                        format!("failed to encode applied result: {error}"),
                    ),
                );
            }
        };
        let client_identity = if trusted_valid {
            ClientIdentityV1::Verified {
                actor: actor.clone(),
                verifier: ActorId::new("local-ui").expect("static verifier id"),
            }
        } else {
            ClientIdentityV1::Claimed(actor.clone())
        };
        let actor_kind = if trusted_valid {
            ActorKindV1::Human
        } else if request.skill.is_some() {
            ActorKindV1::AiAgent
        } else {
            ActorKindV1::Cli
        };
        let provenance = ProvenanceRecordV1 {
            schema_version: SIM_V2_PROVENANCE_SCHEMA_VERSION,
            provenance_kind,
            actor_id: actor.clone(),
            actor_kind,
            client_identity,
            skill: request.skill.clone(),
            session_id: request.session_id,
            proposal_id: payload.proposal_id,
            approval: ApprovalReferenceV1 {
                approval_id: payload.approval.approval_id,
                proposal_id: payload.proposal_id,
                content_hash: payload.content_hash,
            },
            idempotency_key: payload.idempotency_key.clone(),
            content_hash: payload.content_hash,
            world_id: self.world_id,
            branch_id: self.branch_id,
            world_epoch: self.world_epoch,
            applied_at_tick: tick,
            revision: new_revision,
            selection_origin,
            external_delta: applied_sim.external_delta,
            counts_as_natural_mutation: false,
        };
        if let Err(error) = provenance.validate() {
            self.rollback_branch_to_pre(&pre_snapshot, Some(checkpoint_after), tick);
            return self.v2_error_reply(
                request,
                SimStatus::Failed,
                v2_core(
                    SimErrorCode::Internal,
                    false,
                    format!("invalid provenance record: {error}"),
                ),
            );
        }

        let execute_context = self.next_sidecar_context(SIDECAR_PHASE_EXECUTE);
        let finalize: Result<(), SimV2ErrorV1> = (|| {
            self.consume_policy(&actor, &policy, tick)?;
            self.consume_request_quota(&actor, &execute_context, tick)?;
            self.persistence
                .as_ref()
                .expect("checked")
                .repo
                .catalog()
                .consume_approval(
                    &execute_context,
                    payload.approval.approval_id,
                    payload.proposal_id,
                    payload.content_hash,
                )
                .map_err(|error| map_persistence_to_v2(&error))?;
            self.persistence
                .as_ref()
                .expect("checked")
                .repo
                .catalog()
                .put_provenance(&execute_context, &provenance)
                .map_err(|error| map_persistence_to_v2(&error))?;
            let input = IdempotencyInput {
                context: execute_context.clone(),
                key: payload.idempotency_key.clone(),
                request_id: None,
                command_id: None,
                content_hash: payload.content_hash,
                proposal_id: Some(payload.proposal_id),
                approval_id: Some(payload.approval.approval_id),
                result_payload,
            };
            self.persistence
                .as_ref()
                .expect("checked")
                .repo
                .catalog()
                .record_idempotency_for_actor(&input, &actor)
                .map(|_| ())
                .map_err(|error| map_persistence_to_v2(&error))
        })();
        if let Err(error) = finalize {
            self.rollback_branch_to_pre(&pre_snapshot, Some(checkpoint_after), tick);
            return self.v2_error_reply(request, SimStatus::Failed, error);
        }

        self.sim = staged;
        self.revision = new_revision;
        if self.subscription.is_some() {
            self.publish_frame(self.state);
        }
        let mut reply = self.v2_result_reply(
            request,
            SimStatus::Applied,
            SimV2ReplyResultV1::InterventionApplied(Box::new(applied)),
        );
        reply.accepted_at_tick = Some(tick);
        reply.applied_at_tick = Some(tick);
        reply.effective_from_tick = Some(tick);
        reply
    }
}
