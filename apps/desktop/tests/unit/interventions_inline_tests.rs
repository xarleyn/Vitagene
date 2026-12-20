use super::*;
use vitagene_protocol::sim_v2::{ApprovalId, ProposalId as ProtocolProposalId};
use vitagene_protocol::{BranchId, WorldId};

fn context(tick: u64, revision: u64) -> ApplyWorldContext {
    ApplyWorldContext {
        world_id: WorldId::from_bytes([0x11; 16]),
        branch_id: BranchId::from_bytes([0x22; 16]),
        world_epoch: 1,
        expected_tick: tick,
        expected_revision: revision,
        expected_state_hash: None,
        current_tick: tick,
        selected_cell: None,
    }
}

fn genome() -> GenomeV1 {
    GenomeV1::new(1, vec![1, 2, 3, 4])
}

#[test]
fn default_deny_and_capability_status_tracking() {
    let mut state = InterventionsState::new();
    assert_eq!(state.actor_id.as_str(), LOCAL_ACTOR_ID);
    assert!(state.is_default_deny(10));
    for choice in CAPABILITY_CHOICES {
        assert_eq!(
            state.capability_status(choice.capability, 10),
            CapabilityUiStatus::Missing
        );
    }
    for choice in CAPABILITY_CHOICES {
        assert!(!tr_nonempty(choice.label_key));
    }
    let make = |capability: &str,
                state_kind: PolicyGrantState,
                expires: u64,
                uses: u64,
                max: Option<u64>| {
        StoredPolicyGrant {
            grant: vitagene_persistence::PolicyGrant {
                grant_id: format!("grant-{capability}-{expires}"),
                actor_id: state.actor_id.clone(),
                capability: capability.to_owned(),
                context: vitagene_persistence::SidecarContext {
                    world_id: WorldId::from_bytes([0x11; 16]),
                    branch_id: BranchId::from_bytes([0x22; 16]),
                    tick: 0,
                    phase: "policy".to_owned(),
                    command_seq: 0,
                },
                expires_at_tick: expires,
                max_uses: max,
            },
            uses,
            state: state_kind,
            created_at: 0,
        }
    };
    state.capabilities = vec![
        make(
            CAP_INTERVENTION_PROPOSE,
            PolicyGrantState::Active,
            100,
            0,
            None,
        ),
        make(
            CAP_INTERVENTION_EXECUTE,
            PolicyGrantState::Active,
            5,
            0,
            None,
        ),
    ];
    assert!(state.has_capability(CAP_INTERVENTION_PROPOSE, 10));
    assert_eq!(
        state.capability_status(CAP_INTERVENTION_EXECUTE, 10),
        CapabilityUiStatus::Expired
    );
    assert_eq!(
        state.capability_status(CAP_INTERVENTION_EXECUTE, 4),
        CapabilityUiStatus::Active
    );
    // The umbrella execute grant covers kind-specific capabilities.
    assert_eq!(
        state.capability_status(CAP_INTERVENTION_EXECUTE_INJECT_GENOME, 4),
        CapabilityUiStatus::Active
    );
    assert_eq!(
        state.capability_status(CAP_INTERVENTION_EXECUTE_INJECT_GENOME, 10),
        CapabilityUiStatus::Expired
    );
    state.capabilities = vec![
        make(
            CAP_INTERVENTION_EXECUTE_INJECT_GENOME,
            PolicyGrantState::Active,
            100,
            1,
            Some(1),
        ),
        make(
            CAP_INTERVENTION_EXECUTE_REPLACE_GENOME,
            PolicyGrantState::Revoked,
            100,
            0,
            None,
        ),
        make(
            CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT,
            PolicyGrantState::Expired,
            100,
            0,
            None,
        ),
    ];
    assert_eq!(
        state.capability_status(CAP_INTERVENTION_EXECUTE_INJECT_GENOME, 10),
        CapabilityUiStatus::Exhausted
    );
    assert_eq!(
        state.capability_status(CAP_INTERVENTION_EXECUTE_REPLACE_GENOME, 10),
        CapabilityUiStatus::Revoked
    );
    assert_eq!(
        state.capability_status(CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT, 10),
        CapabilityUiStatus::Expired
    );
    assert_eq!(
        state.capability_status(CAP_INTERVENTION_PROPOSE, 10),
        CapabilityUiStatus::Missing
    );
    assert!(state.is_default_deny(10));
    state.capabilities.clear();
    assert!(state.is_default_deny(10));
}

fn tr_nonempty(key: &str) -> bool {
    let value = crate::i18n::tr(crate::i18n::Language::En, key);
    value.is_empty() || value.contains("missing:") || value.contains("EN fallback")
}

#[test]
fn prepare_preview_blocks_and_builds_all_three_kinds() {
    let mut state = InterventionsState::new();
    let ctx = context(20, 24);
    assert_eq!(
        state.prepare_preview(&ctx, Some(genome())),
        Err(InterventionBlock::NoSelectedCell)
    );
    assert_eq!(state.block, Some(InterventionBlock::NoSelectedCell));

    // Inject requires a validated genome and builds external delta diff.
    state.select_kind(InterventionKindChoice::InjectGenome);
    assert_eq!(
        state.prepare_preview(&ctx, None),
        Err(InterventionBlock::NoValidatedGenome)
    );
    let preview = state.prepare_preview(&ctx, Some(genome())).unwrap().clone();
    assert!(preview.has_plan());
    assert_eq!(preview.kind, InterventionKindChoice::InjectGenome);
    assert_eq!(preview.diff.external_delta.matter_raw, 65536);
    assert_eq!(preview.diff.external_delta.energy_raw, 65536);
    assert_eq!(preview.content_hash.to_hex().len(), 64);
    assert_eq!(preview.preconditions.expected_tick, 20);
    assert!(
        preview
            .diff
            .notes
            .contains(&"interventions.note.external_input")
    );
    assert!(state.prepare_propose().is_ok());

    // Invalid numeric field is a typed local block, never a panic.
    state.set_field(InterventionField::InjectMatter, "not-a-number");
    assert!(matches!(
        state.prepare_preview(&ctx, Some(genome())),
        Err(InterventionBlock::InvalidDraft(_))
    ));
    state.set_field(InterventionField::InjectMatter, "65536");

    // Replace requires selected cell context and reports before/after.
    state.select_kind(InterventionKindChoice::ReplaceGenomeResetVm);
    let mut ctx_cell = ctx.clone();
    ctx_cell.selected_cell = Some(crate::genome_lab::SelectedCellContext {
        cell_id: 7,
        genome: vitagene_protocol::sim::GenomeRefV1::new(1, Digest::from_bytes([0xAA; 32])),
    });
    let preview = state
        .prepare_preview(&ctx_cell, Some(genome()))
        .unwrap()
        .clone();
    assert_eq!(preview.diff.target, "cell #7");
    assert_eq!(
        preview.diff.genome_before,
        Some(Digest::from_bytes([0xAA; 32]))
    );
    assert!(preview.diff.genome_after.is_some());
    assert_eq!(
        preview.diff.external_delta,
        ExternalConservationDeltaV1::default()
    );

    // Edit environment builds allowlisted op; ScenarioDirected allowed only here.
    state.select_kind(InterventionKindChoice::EditEnvironment);
    assert_eq!(
        state.select_origin(SelectionOriginV1::ScenarioDirected),
        Ok(())
    );
    let preview = state.prepare_preview(&ctx_cell, None).unwrap().clone();
    assert_eq!(
        preview.selection_origin,
        SelectionOriginV1::ScenarioDirected
    );
    assert!(
        preview
            .diff
            .operation
            .as_deref()
            .unwrap()
            .contains("SetLightChunk")
    );
    assert_eq!(preview.diff.audit_label.as_deref(), Some("desktop-edit"));
    state.select_kind(InterventionKindChoice::ReplaceGenomeResetVm);
    // Switching kind resets disallowed origin.
    assert_eq!(
        state.draft.selection_origin,
        SelectionOriginV1::UserDirected
    );
    assert!(
        state
            .select_origin(SelectionOriginV1::ScenarioDirected)
            .is_err()
    );

    // Blank idempotency auto-generates deterministic key.
    state.set_field(InterventionField::IdempotencyKey, "");
    let preview = state
        .prepare_preview(&ctx_cell, Some(genome()))
        .unwrap()
        .clone();
    assert!(preview.idempotency_key.as_str().contains("replace_genome"));
}

#[test]
fn generated_keys_follow_the_reviewed_world_and_content_without_becoming_manual() {
    let mut state = InterventionsState::new();
    let mut ctx = context(5, 6);
    state.select_kind(InterventionKindChoice::InjectGenome);
    let auto = |state: &mut InterventionsState, ctx: &ApplyWorldContext| {
        state
            .prepare_preview(ctx, Some(genome()))
            .unwrap()
            .idempotency_key
            .clone()
    };
    let first = auto(&mut state, &ctx);
    assert_eq!(auto(&mut state, &ctx), first);
    assert!(state.draft.idempotency_key.is_empty());
    state.set_field(InterventionField::InjectMatter, "65537");
    assert_eq!(state.prepare_propose(), Err(InterventionBlock::NotReviewed));
    let changed = auto(&mut state, &ctx);
    assert_ne!(changed, first);
    ctx.world_epoch += 1;
    assert_ne!(auto(&mut state, &ctx), changed);
    state.set_field(InterventionField::IdempotencyKey, "manual-key");
    assert_eq!(auto(&mut state, &ctx).as_str(), "manual-key");
    ctx.expected_revision += 1;
    assert_eq!(auto(&mut state, &ctx).as_str(), "manual-key");
    state.backspace_field(InterventionField::InjectMatter);
    assert_eq!(
        state.prepare_execute(5),
        Err(InterventionBlock::NotReviewed)
    );
    auto(&mut state, &ctx);
    state.push_field_char(InterventionField::InjectMatter, 'x');
    assert!(state.prepare_preview(&ctx, Some(genome())).is_err());
    assert_eq!(state.prepare_propose(), Err(InterventionBlock::NotReviewed));
    for field in [
        InterventionField::IdempotencyKey,
        InterventionField::EnvAuditLabel,
    ] {
        state.set_field(field, "я".repeat(63));
        state.push_field_char(field, 'я');
        state.push_field_char(field, 'я');
        assert_eq!(state.draft.field(field).len(), 128);
        state.backspace_field(field);
        state.push_field_char(field, 'x');
        state.push_field_char(field, 'я');
        assert_eq!(state.draft.field(field).len(), 127);
    }
}

#[test]
fn failed_or_changed_review_cannot_resubmit_the_previous_plan() {
    let mut state = InterventionsState::new();
    let ctx = context(5, 6);
    state.select_kind(InterventionKindChoice::InjectGenome);
    state.prepare_preview(&ctx, Some(genome())).unwrap();
    assert!(state.prepare_preview(&ctx, None).is_err());
    assert_eq!(state.prepare_propose(), Err(InterventionBlock::NotReviewed));
    state.prepare_preview(&ctx, Some(genome())).unwrap();
    state.select_kind(InterventionKindChoice::EditEnvironment);
    assert_eq!(state.prepare_propose(), Err(InterventionBlock::NotReviewed));
    state.prepare_preview(&ctx, None).unwrap();
    state
        .select_origin(SelectionOriginV1::ScenarioDirected)
        .unwrap();
    assert_eq!(state.prepare_propose(), Err(InterventionBlock::NotReviewed));
    state.prepare_preview(&ctx, None).unwrap();
    state.select_env_op(EnvironmentOpDraftKind::ApplyMatterPulse);
    assert_eq!(state.prepare_propose(), Err(InterventionBlock::NotReviewed));
}

#[test]
fn flow_accepts_proposal_approval_applied_and_checks_bindings() {
    let mut state = InterventionsState::new();
    let ctx = context(5, 6);
    state.select_kind(InterventionKindChoice::InjectGenome);
    let preview = state.prepare_preview(&ctx, Some(genome())).unwrap().clone();
    let propose = state.prepare_propose().unwrap();
    assert_eq!(propose, preview.propose);

    let receipt = ProposalReceiptV1 {
        proposal: propose
            .clone()
            .into_proposal(ProtocolProposalId::from_bytes([0x44; 16]))
            .unwrap(),
    };
    // Mismatched receipt content is rejected.
    let mut wrong = receipt.clone();
    wrong.proposal.content_hash = Digest::from_bytes([0x99; 32]);
    assert!(matches!(
        state.accept_proposal_receipt(wrong),
        Err(InterventionBlock::Protocol(_))
    ));
    state.accept_proposal_receipt(receipt).unwrap();
    assert_eq!(
        state.status_note_key,
        Some("interventions.proposal_received")
    );

    let approve = state.prepare_approval(5).unwrap();
    assert_eq!(approve.approver.as_str(), TRUSTED_UI_ACTOR);
    let approval = ApprovalV1 {
        approval_id: ApprovalId::from_bytes([0x55; 16]),
        proposal_id: preview
            .propose
            .clone()
            .into_proposal(ProtocolProposalId::from_bytes([0x44; 16]))
            .unwrap()
            .proposal_id,
        content_hash: preview.content_hash,
        approver: ActorId::new(TRUSTED_UI_ACTOR).unwrap(),
        issued_at_tick: 5,
        expires_at_tick: 9,
        single_use: true,
    };
    let mut bad_approver = approval.clone();
    bad_approver.approver = ActorId::new("not-trusted").unwrap();
    assert_eq!(
        state.accept_approval(bad_approver),
        Err(InterventionBlock::ApprovalInvalid)
    );
    state.accept_approval(approval.clone()).unwrap();
    assert_eq!(
        state.status_note_key,
        Some("interventions.approval_received")
    );

    // Expired approval is blocked before transport dispatch.
    assert_eq!(
        state.prepare_execute(9),
        Err(InterventionBlock::ApprovalExpired)
    );
    let execute = state.prepare_execute(6).unwrap();
    assert_eq!(execute.proposal_id, approval.proposal_id);
    assert_eq!(execute.idempotency_key, preview.idempotency_key);
    assert!(!state.approval_consumed);

    // Wrong applied binding rejected; valid applied marks consumed.
    let applied = InterventionAppliedV1 {
        proposal_id: approval.proposal_id,
        approval_id: approval.approval_id,
        idempotency_key: preview.idempotency_key.clone(),
        provenance_kind: vitagene_protocol::sim_v2::ProvenanceKindV1::ArtificialGenomeInjection,
        selection_origin: SelectionOriginV1::UserDirected,
        external_delta: ExternalConservationDeltaV1::new(65536, 65536),
        outcome: InterventionOutcomeV1::InjectedGenome {
            cell_id: 9,
            genome: vitagene_protocol::sim::GenomeRefV1::from_genome(&genome()),
        },
        checkpoint_before: CheckpointId::from_bytes([0x66; 32]),
        checkpoint_after: CheckpointId::from_bytes([0x77; 32]),
        counts_as_natural_mutation: false,
    };
    let mut edited = state.clone();
    edited.begin_pending(321, InterventionOp::Execute);
    edited.set_field(InterventionField::InjectMatter, "65537");
    assert_eq!(
        edited.prepare_preview(&ctx, Some(genome())),
        Err(InterventionBlock::ExecutionPending)
    );
    assert_eq!(edited.take_pending(321), Some(InterventionOp::Execute));
    edited.accept_applied(applied.clone()).unwrap();
    assert_eq!(edited.applied_history, vec![applied.clone()]);
    assert_eq!(
        edited.prepare_execute(6),
        Err(InterventionBlock::NotReviewed)
    );
    let mut wrong_applied = applied.clone();
    wrong_applied.approval_id = ApprovalId::from_bytes([0xEE; 16]);
    assert_eq!(
        state.accept_applied(wrong_applied),
        Err(InterventionBlock::ContentMismatch)
    );
    state.accept_applied(applied.clone()).unwrap();
    assert!(state.approval_consumed);
    assert_eq!(state.status_note_key, Some("interventions.applied"));
    assert_eq!(
        state.checkpoints_for_proposal(approval.proposal_id),
        Some((
            CheckpointId::from_bytes([0x66; 32]),
            CheckpointId::from_bytes([0x77; 32])
        ))
    );
    // Idempotent replay returns same applied and flags replay honestly.
    state.accept_applied(applied).unwrap();
    assert!(state.applied_replayed);
    assert_eq!(
        state.status_note_key,
        Some("interventions.applied_replayed")
    );
    // Single-use blocks a fresh execute after apply.
    assert_eq!(
        state.prepare_execute(6),
        Err(InterventionBlock::ApprovalAlreadyUsed)
    );
    // Second approval after expired/used state denied.
    assert_eq!(
        state.prepare_approval(9),
        Err(InterventionBlock::ProposalNotOpen)
    );
}

#[test]
fn revocation_metadata_and_idempotency_state_updates() {
    let mut state = InterventionsState::new();
    let grant = StoredPolicyGrant {
        grant: vitagene_persistence::PolicyGrant {
            grant_id: "grant-1".to_owned(),
            actor_id: state.actor_id.clone(),
            capability: CAP_INTERVENTION_PROPOSE.to_owned(),
            context: vitagene_persistence::SidecarContext {
                world_id: WorldId::from_bytes([0x11; 16]),
                branch_id: BranchId::from_bytes([0x22; 16]),
                tick: 0,
                phase: "policy".to_owned(),
                command_seq: 0,
            },
            expires_at_tick: 100,
            max_uses: None,
        },
        uses: 0,
        state: PolicyGrantState::Active,
        created_at: 0,
    };
    state.apply_grant_result(Ok(grant));
    assert!(state.has_capability(CAP_INTERVENTION_PROPOSE, 10));
    state.apply_revoke_result(
        &InterventionOp::RevokeCapability {
            grant_id: "grant-1".to_owned(),
        },
        Ok(()),
    );
    assert_eq!(
        state.capability_status(CAP_INTERVENTION_PROPOSE, 10),
        CapabilityUiStatus::Revoked
    );
    assert_eq!(state.status_note_key, Some("interventions.cap_revoked"));

    // Proposal metadata merge updates list and current meta.
    state.proposals.push(StoredProposal {
        proposal_id: ProtocolProposalId::from_bytes([0x44; 16]),
        content_hash: Digest::from_bytes([0x55; 32]),
        context: vitagene_persistence::SidecarContext {
            world_id: WorldId::from_bytes([0x11; 16]),
            branch_id: BranchId::from_bytes([0x22; 16]),
            tick: 0,
            phase: "propose".to_owned(),
            command_seq: 0,
        },
        preconditions: PreconditionsV1 {
            world_id: WorldId::from_bytes([0x11; 16]),
            branch_id: BranchId::from_bytes([0x22; 16]),
            world_epoch: 1,
            expected_tick: 0,
            expected_revision: 0,
            expected_state_hash: None,
        },
        idempotency_key: IdempotencyKey::new("key").unwrap(),
        intervention_kind: 1,
        selection_origin: 2,
        state: vitagene_persistence::ProposalState::Open,
        expires_at_tick: 50,
        created_at: 1,
    });
    let mut meta = state.proposals[0].clone();
    meta.state = vitagene_persistence::ProposalState::Revoked;
    state.apply_proposal_meta_result(Ok(meta));
    assert_eq!(
        state.proposals[0].state,
        vitagene_persistence::ProposalState::Revoked
    );
    state.apply_approval_meta_result(Ok(StoredApproval {
        approval: ApprovalV1 {
            approval_id: ApprovalId::from_bytes([0x66; 16]),
            proposal_id: ProtocolProposalId::from_bytes([0x44; 16]),
            content_hash: Digest::from_bytes([0x55; 32]),
            approver: ActorId::new(TRUSTED_UI_ACTOR).unwrap(),
            issued_at_tick: 0,
            expires_at_tick: 10,
            single_use: true,
        },
        context: vitagene_persistence::SidecarContext {
            world_id: WorldId::from_bytes([0x11; 16]),
            branch_id: BranchId::from_bytes([0x22; 16]),
            tick: 0,
            phase: "approve".to_owned(),
            command_seq: 0,
        },
        state: ApprovalState::Revoked,
        created_at: 1,
    }));
    assert_eq!(state.known_approvals.len(), 1);
    assert_eq!(state.known_approvals[0].state, ApprovalState::Revoked);
    state.apply_idempotency_result(Ok(None));
    assert!(state.idempotency_record.is_none());
}

#[test]
fn transport_error_and_pending_tracking() {
    let mut state = InterventionsState::new();
    state.begin_pending(1, InterventionOp::LoadCapabilities);
    state.begin_pending(2, InterventionOp::Propose);
    assert!(state.has_pending_work());
    assert_eq!(
        state.take_pending(1),
        Some(InterventionOp::LoadCapabilities)
    );
    assert_eq!(state.take_pending(2), Some(InterventionOp::Propose));
    assert!(!state.has_pending_work());
    let error = V2BridgeError::V2(vitagene_protocol::sim_v2::SimV2ErrorV1::extension(
        vitagene_protocol::sim_v2::SimV2ExtensionCode::ApprovalAlreadyUsed,
        false,
        "already consumed",
    ));
    state.record_transport_error(error);
    assert_eq!(state.status_note_key, Some("interventions.host_error"));
    assert!(state.approval_consumed);
    assert!(
        state
            .error
            .as_ref()
            .unwrap()
            .is_extension(vitagene_protocol::sim_v2::SimV2ExtensionCode::ApprovalAlreadyUsed)
    );
}
