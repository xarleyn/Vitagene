//! Roundtrip, golden, validation, strict-versioning and fuzz tests for the
//! Simulation Gateway v2 extension (external interventions + provenance).

#![allow(dead_code)]

mod common;

use common::*;
use proptest::prelude::*;
use vitagene_protocol::canonical::Encoder;
use vitagene_protocol::dto::{GenomeV1, MAX_GENOME_BYTES};
use vitagene_protocol::sim::{
    CommandId, EventType, GenomeRefV1, QueryId, SimCommandV1, SimErrorCode, SimMessageKindV1,
    SimMessageV1, SimRequestV1, SimStatus,
};
use vitagene_protocol::sim_v2::*;
use vitagene_protocol::{BranchId, ProtocolError, WorldId};

const PROPOSE_FIXTURE: &[u8] = include_bytes!("fixtures/sim_v2_propose_inject_request.bin");
const APPROVAL_REPLY_FIXTURE: &[u8] = include_bytes!("fixtures/sim_v2_approve_reply.bin");
const PROVENANCE_FIXTURE: &[u8] = include_bytes!("fixtures/sim_v2_provenance_v1.bin");

fn actor(value: &str) -> ActorId {
    ActorId::new(value).unwrap()
}

fn proposal_id(byte: u8) -> ProposalId {
    ProposalId::from_bytes([byte; 16])
}

fn approval_id(byte: u8) -> ApprovalId {
    ApprovalId::from_bytes([byte; 16])
}

fn idem(value: &str) -> IdempotencyKey {
    IdempotencyKey::new(value).unwrap()
}

fn golden_skill() -> SkillRefV1 {
    SkillRefV1::new(
        SkillId::new("vitagene-lab").unwrap(),
        Some("0.1.0".to_owned()),
    )
    .unwrap()
}

fn golden_preconditions() -> PreconditionsV1 {
    PreconditionsV1 {
        world_id: world_id(),
        branch_id: branch_id(),
        world_epoch: 2,
        expected_tick: 100,
        expected_revision: 7,
        expected_state_hash: Some(digest(0x5a)),
    }
}

fn golden_propose_draft() -> ProposeInterventionV1 {
    ProposeInterventionV1 {
        preconditions: golden_preconditions(),
        idempotency_key: idem("intervention-001"),
        intervention: InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
            genome: genome(),
            placement: SpawnPlacementV1 {
                x_q16_16: 65_536,
                y_q16_16: -65_536,
                orientation_q16_16: 16_384,
            },
            initial_matter_raw: 4096,
            initial_energy_raw: 65_536,
            selection_origin: SelectionOriginV1::UserDirected,
        }),
    }
}

fn golden_proposal() -> InterventionProposalV1 {
    golden_propose_draft()
        .into_proposal(proposal_id(0x33))
        .unwrap()
}

fn golden_propose_request() -> SimV2Request {
    SimV2Request {
        protocol_major: SIM_V2_PROTOCOL_MAJOR,
        protocol_minor: SIM_V2_PROTOCOL_MINOR,
        request_id: FIXTURE_REQUEST_ID,
        session_id: FIXTURE_SESSION_ID,
        claimed_actor: actor("agent-1"),
        skill: Some(golden_skill()),
        world_id: world_id(),
        branch_id: branch_id(),
        world_epoch: 2,
        revision: 7,
        payload: SimV2RequestPayloadV1::Propose(Box::new(golden_propose_draft())),
    }
}

fn golden_approval() -> ApprovalV1 {
    ApprovalV1 {
        approval_id: approval_id(0x44),
        proposal_id: proposal_id(0x33),
        content_hash: golden_proposal().content_hash,
        approver: actor("operator-1"),
        issued_at_tick: 100,
        expires_at_tick: 200,
        single_use: true,
    }
}

fn golden_approve_reply() -> SimV2Reply {
    SimV2Reply {
        request_id: FIXTURE_REQUEST_ID,
        message_type: SimV2RequestType::ApproveProposal.as_u16(),
        world_epoch: 2,
        branch_id: branch_id(),
        revision: 7,
        status: SimStatus::Applied,
        accepted_at_tick: Some(100),
        applied_at_tick: Some(100),
        effective_from_tick: Some(100),
        body: SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::Approval(Box::new(golden_approval()))),
    }
}

fn golden_provenance_record() -> ProvenanceRecordV1 {
    let content_hash = golden_proposal().content_hash;
    ProvenanceRecordV1 {
        schema_version: SIM_V2_PROVENANCE_SCHEMA_VERSION,
        provenance_kind: ProvenanceKindV1::ArtificialGenomeInjection,
        actor_id: actor("agent-1"),
        actor_kind: ActorKindV1::AiAgent,
        client_identity: ClientIdentityV1::Verified {
            actor: actor("agent-1"),
            verifier: actor("local-host"),
        },
        skill: Some(golden_skill()),
        session_id: FIXTURE_SESSION_ID,
        proposal_id: proposal_id(0x33),
        approval: ApprovalReferenceV1 {
            approval_id: approval_id(0x44),
            proposal_id: proposal_id(0x33),
            content_hash,
        },
        idempotency_key: idem("intervention-001"),
        content_hash,
        world_id: world_id(),
        branch_id: branch_id(),
        world_epoch: 2,
        applied_at_tick: 100,
        revision: 8,
        selection_origin: SelectionOriginV1::UserDirected,
        external_delta: ExternalConservationDeltaV1::new(4096, 65_536),
        counts_as_natural_mutation: false,
    }
}

fn assert_roundtrip_request(request: SimV2Request) {
    let message = SimV2Message::from(request.clone());
    let bytes = message.encode().unwrap();
    assert_eq!(SimV2Message::decode(&bytes).unwrap(), message);
    assert_eq!(message.encode().unwrap(), bytes);
    let body = request.encode().unwrap();
    assert_eq!(&bytes[4..], body.as_slice());
    assert_eq!(SimV2Request::decode(&body).unwrap(), request);
    assert_eq!(request.encode().unwrap(), body);
}

fn assert_roundtrip_reply(reply: SimV2Reply) {
    let message = SimV2Message::from(reply.clone());
    let bytes = message.encode().unwrap();
    assert_eq!(SimV2Message::decode(&bytes).unwrap(), message);
    assert_eq!(message.encode().unwrap(), bytes);
    let body = reply.encode().unwrap();
    assert_eq!(&bytes[4..], body.as_slice());
    assert_eq!(SimV2Reply::decode(&body).unwrap(), reply);
    assert_eq!(reply.encode().unwrap(), body);
}

fn base_request(payload: SimV2RequestPayloadV1) -> SimV2Request {
    SimV2Request {
        protocol_major: SIM_V2_PROTOCOL_MAJOR,
        protocol_minor: SIM_V2_PROTOCOL_MINOR,
        request_id: FIXTURE_REQUEST_ID,
        session_id: FIXTURE_SESSION_ID,
        claimed_actor: actor("agent-1"),
        skill: None,
        world_id: world_id(),
        branch_id: branch_id(),
        world_epoch: 2,
        revision: 7,
        payload,
    }
}

fn base_reply(
    message_type: SimV2RequestType,
    status: SimStatus,
    body: SimV2ReplyBodyV1,
) -> SimV2Reply {
    SimV2Reply {
        request_id: FIXTURE_REQUEST_ID,
        message_type: message_type.as_u16(),
        world_epoch: 2,
        branch_id: branch_id(),
        revision: 7,
        status,
        accepted_at_tick: Some(100),
        applied_at_tick: Some(100),
        effective_from_tick: Some(100),
        body,
    }
}

fn replace_proposal() -> ProposeInterventionV1 {
    ProposeInterventionV1 {
        preconditions: golden_preconditions(),
        idempotency_key: idem("replace-001"),
        intervention: InterventionKindV1::ReplaceGenomeResetVm(ReplaceGenomeResetVmProposalV1 {
            cell_id: 7,
            expected_current_genome: genome_ref(),
            replacement_genome: GenomeV1::new(1, vec![0x10, 0x20, 0x30, 0x40]),
            selection_origin: SelectionOriginV1::Mixed,
        }),
    }
}

fn edit_environment_ops() -> Vec<EnvironmentOperationV1> {
    vec![
        EnvironmentOperationV1::SetLightChunk {
            field_id: 1,
            layer: 2,
            chunk_x: -1,
            chunk_y: 3,
            target_q16_16: 65_536,
        },
        EnvironmentOperationV1::ApplyMatterPulse {
            field_id: 1,
            layer: 2,
            chunk_x: 0,
            chunk_y: 0,
            delta_q16_16: -256,
        },
    ]
}

fn edit_proposal(origin: SelectionOriginV1) -> ProposeInterventionV1 {
    ProposeInterventionV1 {
        preconditions: golden_preconditions(),
        idempotency_key: idem("edit-001"),
        intervention: InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
            operations: edit_environment_ops(),
            declared_external_delta: ExternalConservationDeltaV1::new(-256, 65_536),
            audit_label: "light-and-matter-1".to_owned(),
            selection_origin: origin,
        }),
    }
}

fn execute_request(proposal: &InterventionProposalV1, approval_byte: u8) -> SimV2Request {
    let execute = InterventionExecuteV1 {
        proposal_id: proposal.proposal_id,
        content_hash: proposal.content_hash,
        approval: ApprovalReferenceV1 {
            approval_id: approval_id(approval_byte),
            proposal_id: proposal.proposal_id,
            content_hash: proposal.content_hash,
        },
        idempotency_key: proposal.idempotency_key.clone(),
        expected: proposal.preconditions.clone(),
    };
    base_request(SimV2RequestPayloadV1::Execute(Box::new(execute)))
}

#[test]
fn golden_v2_fixtures_are_stable_and_roundtrip() {
    assert_eq!(PROPOSE_FIXTURE.len(), 289);
    assert_eq!(APPROVAL_REPLY_FIXTURE.len(), 180);
    assert_eq!(PROVENANCE_FIXTURE.len(), 293);

    let propose_request = golden_propose_request();
    let propose_message = SimV2Message::from(propose_request.clone());
    assert_eq!(propose_message.encode().unwrap(), PROPOSE_FIXTURE);
    assert_eq!(
        SimV2Message::decode(PROPOSE_FIXTURE).unwrap(),
        propose_message
    );
    assert_eq!(
        SimV2Request::decode(&PROPOSE_FIXTURE[4..]).unwrap(),
        propose_request
    );
    assert_eq!(propose_request.encode().unwrap(), &PROPOSE_FIXTURE[4..]);

    let approve_reply = golden_approve_reply();
    let approve_message = SimV2Message::from(approve_reply.clone());
    assert_eq!(approve_message.encode().unwrap(), APPROVAL_REPLY_FIXTURE);
    assert_eq!(
        SimV2Message::decode(APPROVAL_REPLY_FIXTURE).unwrap(),
        approve_message
    );
    assert_eq!(
        SimV2Reply::decode(&APPROVAL_REPLY_FIXTURE[4..]).unwrap(),
        approve_reply
    );
    assert_eq!(
        approve_reply.encode().unwrap(),
        &APPROVAL_REPLY_FIXTURE[4..]
    );

    let provenance = golden_provenance_record();
    assert_eq!(provenance.encode().unwrap(), PROVENANCE_FIXTURE);
    assert_eq!(
        ProvenanceRecordV1::decode(PROVENANCE_FIXTURE).unwrap(),
        provenance
    );
}

#[test]
fn all_intervention_kinds_requests_and_replies_roundtrip() {
    let inject = golden_propose_draft();
    let replace = replace_proposal();
    let edit_user = edit_proposal(SelectionOriginV1::UserDirected);
    let edit_scenario = edit_proposal(SelectionOriginV1::ScenarioDirected);

    for draft in [&inject, &replace, &edit_user, &edit_scenario] {
        let request = base_request(SimV2RequestPayloadV1::Propose(Box::new(draft.clone())));
        assert_roundtrip_request(request);
    }

    // Approve requests with and without requested expiry.
    for expiry in [None, Some(300)] {
        let approve = ApproveProposalV1 {
            proposal_id: proposal_id(0x33),
            content_hash: golden_proposal().content_hash,
            approver: actor("operator-1"),
            requested_expires_at_tick: expiry,
        };
        let request = base_request(SimV2RequestPayloadV1::Approve(Box::new(approve)));
        assert_roundtrip_request(request);
    }

    // Proposal receipts for all intervention kinds.
    for (draft, byte) in [
        (inject.clone(), 0x31u8),
        (replace.clone(), 0x32),
        (edit_user.clone(), 0x33),
    ] {
        let proposal = draft.into_proposal(proposal_id(byte)).unwrap();
        let reply = base_reply(
            SimV2RequestType::ProposeIntervention,
            SimStatus::Completed,
            SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::ProposalReceipt(Box::new(
                ProposalReceiptV1 {
                    proposal: proposal.clone(),
                },
            ))),
        );
        assert_roundtrip_reply(reply);
        // Execute request bound to this proposal.
        assert_roundtrip_request(execute_request(&proposal, 0x44));
    }

    // Approval reply.
    assert_roundtrip_reply(golden_approve_reply());

    // Applied outcomes for all three kinds.
    let injection_proposal = inject.into_proposal(proposal_id(0x31)).unwrap();
    let injection_applied = InterventionAppliedV1 {
        proposal_id: injection_proposal.proposal_id,
        approval_id: approval_id(0x44),
        idempotency_key: idem("intervention-001"),
        provenance_kind: ProvenanceKindV1::ArtificialGenomeInjection,
        selection_origin: SelectionOriginV1::UserDirected,
        external_delta: ExternalConservationDeltaV1::new(4096, 65_536),
        outcome: InterventionOutcomeV1::InjectedGenome {
            cell_id: 9,
            genome: genome_ref(),
        },
        checkpoint_before: checkpoint_id(0xa1),
        checkpoint_after: checkpoint_id(0xa2),
        counts_as_natural_mutation: false,
    };
    let replacement_proposal = replace.into_proposal(proposal_id(0x32)).unwrap();
    let replacement_applied = InterventionAppliedV1 {
        proposal_id: replacement_proposal.proposal_id,
        approval_id: approval_id(0x45),
        idempotency_key: idem("replace-001"),
        provenance_kind: ProvenanceKindV1::ArtificialGenomeReplacement,
        selection_origin: SelectionOriginV1::Mixed,
        external_delta: ExternalConservationDeltaV1::default(),
        outcome: InterventionOutcomeV1::ReplacedGenomeResetVm {
            cell_id: 7,
            previous_genome: genome_ref(),
            new_genome: GenomeRefV1::new(1, digest(0x66)),
        },
        checkpoint_before: checkpoint_id(0xb1),
        checkpoint_after: checkpoint_id(0xb2),
        counts_as_natural_mutation: false,
    };
    let environment_proposal = edit_scenario.into_proposal(proposal_id(0x33)).unwrap();
    let environment_applied = InterventionAppliedV1 {
        proposal_id: environment_proposal.proposal_id,
        approval_id: approval_id(0x46),
        idempotency_key: idem("edit-001"),
        provenance_kind: ProvenanceKindV1::EnvironmentEdit,
        selection_origin: SelectionOriginV1::ScenarioDirected,
        external_delta: ExternalConservationDeltaV1::new(-256, 65_536),
        outcome: InterventionOutcomeV1::EditedEnvironment {
            operation_count: 2,
            audit_label: "light-and-matter-1".to_owned(),
        },
        checkpoint_before: checkpoint_id(0xc1),
        checkpoint_after: checkpoint_id(0xc2),
        counts_as_natural_mutation: false,
    };
    for applied in [injection_applied, replacement_applied, environment_applied] {
        let reply = base_reply(
            SimV2RequestType::ExecuteIntervention,
            SimStatus::Applied,
            SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::InterventionApplied(Box::new(applied))),
        );
        assert_roundtrip_reply(reply);
    }

    // Empty success and error replies (core + extension codes).
    assert_roundtrip_reply(base_reply(
        SimV2RequestType::ProposeIntervention,
        SimStatus::Completed,
        SimV2ReplyBodyV1::Empty,
    ));
    for error in [
        SimV2ErrorV1::core(SimErrorCode::RevisionConflict, false, "revision moved"),
        SimV2ErrorV1::core(SimErrorCode::StaleSnapshot, true, "tick moved"),
        SimV2ErrorV1::extension(
            SimV2ExtensionCode::TargetBusyWithPendingLifecycle,
            true,
            "cell has a pending division",
        ),
        SimV2ErrorV1::extension(
            SimV2ExtensionCode::ApprovalExpired,
            false,
            "approval expired at tick 200",
        ),
        SimV2ErrorV1::extension(SimV2ExtensionCode::IdempotencyConflict, false, "conflict"),
    ] {
        assert_roundtrip_reply(base_reply(
            SimV2RequestType::ExecuteIntervention,
            SimStatus::Rejected,
            SimV2ReplyBodyV1::Error(error.clone()),
        ));
        assert_roundtrip_reply(base_reply(
            SimV2RequestType::ExecuteIntervention,
            SimStatus::Failed,
            SimV2ReplyBodyV1::Error(error),
        ));
    }
}

#[test]
fn provenance_records_roundtrip_for_all_kinds_and_identities() {
    let injection = golden_provenance_record();
    assert_eq!(
        ProvenanceRecordV1::decode(&injection.encode().unwrap()).unwrap(),
        injection
    );

    let mut replacement = injection.clone();
    replacement.provenance_kind = ProvenanceKindV1::ArtificialGenomeReplacement;
    replacement.selection_origin = SelectionOriginV1::Mixed;
    replacement.external_delta = ExternalConservationDeltaV1::default();
    replacement.client_identity = ClientIdentityV1::Claimed(actor("agent-1"));
    replacement.skill = None;
    replacement.actor_kind = ActorKindV1::Human;
    replacement.approval.content_hash = replacement.content_hash;
    let bytes = replacement.encode().unwrap();
    assert_eq!(ProvenanceRecordV1::decode(&bytes).unwrap(), replacement);

    let mut environment = injection;
    environment.provenance_kind = ProvenanceKindV1::EnvironmentEdit;
    environment.selection_origin = SelectionOriginV1::ScenarioDirected;
    environment.external_delta = ExternalConservationDeltaV1::new(128, -64);
    environment.client_identity = ClientIdentityV1::Verified {
        actor: actor("agent-1"),
        verifier: actor("scenario-runner"),
    };
    environment.actor_kind = ActorKindV1::Scenario;
    environment.skill =
        Some(SkillRefV1::new(SkillId::new("environment-edit").unwrap(), None).unwrap());
    let bytes = environment.encode().unwrap();
    assert_eq!(ProvenanceRecordV1::decode(&bytes).unwrap(), environment);
}

#[test]
fn proposal_content_hash_binds_all_proposal_content() {
    let draft = golden_propose_draft();
    let hash = draft.compute_content_hash().unwrap();
    assert_eq!(draft.compute_content_hash().unwrap(), hash);

    // Proposal ID is a host handle and is not part of the content hash.
    let first = draft.clone().into_proposal(proposal_id(0x01)).unwrap();
    let second = draft.clone().into_proposal(proposal_id(0x02)).unwrap();
    assert_eq!(first.content_hash, hash);
    assert_eq!(second.content_hash, hash);
    assert_ne!(first.proposal_id, second.proposal_id);

    let baseline_inject = &draft;
    let mut variants: Vec<ProposeInterventionV1> = Vec::new();
    {
        let mut v = baseline_inject.clone();
        v.preconditions.expected_tick += 1;
        variants.push(v);
    }
    {
        let mut v = baseline_inject.clone();
        v.preconditions.expected_revision += 1;
        variants.push(v);
    }
    {
        let mut v = baseline_inject.clone();
        v.preconditions.expected_state_hash = None;
        variants.push(v);
    }
    {
        let mut v = baseline_inject.clone();
        v.preconditions.world_epoch += 1;
        variants.push(v);
    }
    {
        let mut v = baseline_inject.clone();
        v.preconditions.world_id = WorldId::from_bytes([0x99; 16]);
        variants.push(v);
    }
    {
        let mut v = baseline_inject.clone();
        v.preconditions.branch_id = BranchId::from_bytes([0x98; 16]);
        variants.push(v);
    }
    {
        let mut v = baseline_inject.clone();
        v.idempotency_key = idem("other-key");
        variants.push(v);
    }
    {
        let mut v = baseline_inject.clone();
        if let InterventionKindV1::InjectGenome(p) = &mut v.intervention {
            p.genome = GenomeV1::new(1, vec![0xaa, 0xbb, 0xcc, 0xdd, 0x01, 0x03]);
        }
        variants.push(v);
    }
    {
        let mut v = baseline_inject.clone();
        if let InterventionKindV1::InjectGenome(p) = &mut v.intervention {
            p.placement.x_q16_16 += 1;
        }
        variants.push(v);
    }
    {
        let mut v = baseline_inject.clone();
        if let InterventionKindV1::InjectGenome(p) = &mut v.intervention {
            p.initial_matter_raw += 1;
        }
        variants.push(v);
    }
    {
        let mut v = baseline_inject.clone();
        if let InterventionKindV1::InjectGenome(p) = &mut v.intervention {
            p.initial_energy_raw += 1;
        }
        variants.push(v);
    }
    {
        let mut v = baseline_inject.clone();
        if let InterventionKindV1::InjectGenome(p) = &mut v.intervention {
            p.selection_origin = SelectionOriginV1::Mixed;
        }
        variants.push(v);
    }
    {
        let mut v = edit_proposal(SelectionOriginV1::UserDirected);
        if let InterventionKindV1::EditEnvironment(p) = &mut v.intervention {
            p.audit_label = "other-label".to_owned();
        }
        variants.push(v);
    }
    {
        let mut v = edit_proposal(SelectionOriginV1::UserDirected);
        if let InterventionKindV1::EditEnvironment(p) = &mut v.intervention {
            p.declared_external_delta.energy_raw += 1;
        }
        variants.push(v);
    }
    {
        let mut v = edit_proposal(SelectionOriginV1::UserDirected);
        if let InterventionKindV1::EditEnvironment(p) = &mut v.intervention {
            p.operations.push(EnvironmentOperationV1::ApplyMatterPulse {
                field_id: 1,
                layer: 2,
                chunk_x: 0,
                chunk_y: 0,
                delta_q16_16: 1,
            });
        }
        variants.push(v);
    }
    {
        let mut v = edit_proposal(SelectionOriginV1::UserDirected);
        if let InterventionKindV1::EditEnvironment(p) = &mut v.intervention {
            p.selection_origin = SelectionOriginV1::Mixed;
        }
        variants.push(v);
    }
    {
        let mut v = replace_proposal();
        if let InterventionKindV1::ReplaceGenomeResetVm(p) = &mut v.intervention {
            p.cell_id += 1;
        }
        variants.push(v);
    }
    {
        let mut v = replace_proposal();
        if let InterventionKindV1::ReplaceGenomeResetVm(p) = &mut v.intervention {
            p.replacement_genome = GenomeV1::new(1, vec![0x99, 0x88]);
        }
        variants.push(v);
    }
    {
        let mut v = replace_proposal();
        if let InterventionKindV1::ReplaceGenomeResetVm(p) = &mut v.intervention {
            p.expected_current_genome = GenomeRefV1::new(1, digest(0x77));
        }
        variants.push(v);
    }
    for variant in variants {
        assert_ne!(variant.compute_content_hash().unwrap(), hash);
    }
    // Different intervention kinds always hash differently.
    assert_ne!(
        replace_proposal().compute_content_hash().unwrap(),
        edit_proposal(SelectionOriginV1::UserDirected)
            .compute_content_hash()
            .unwrap()
    );

    // Tampering with the stored content hash is rejected.
    let mut tampered = first.clone();
    tampered.content_hash = digest(0x00);
    assert!(matches!(
        tampered.validate(),
        Err(ProtocolError::DigestMismatch { .. })
    ));
    let mut request = base_request(SimV2RequestPayloadV1::Propose(Box::new(draft)));
    let receipt_request = base_request(SimV2RequestPayloadV1::Approve(Box::new(
        ApproveProposalV1 {
            proposal_id: tampered.proposal_id,
            content_hash: tampered.content_hash,
            approver: actor("operator-1"),
            requested_expires_at_tick: None,
        },
    )));
    assert_roundtrip_request(receipt_request);
    // Mutate the serialized stored content hash inside a proposal receipt.
    let receipt_proposal = golden_proposal();
    let stored_hash = receipt_proposal.content_hash;
    let receipt_reply = base_reply(
        SimV2RequestType::ProposeIntervention,
        SimStatus::Completed,
        SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::ProposalReceipt(Box::new(
            ProposalReceiptV1 {
                proposal: receipt_proposal,
            },
        ))),
    );
    let mut bytes = receipt_reply.encode().unwrap();
    let hash_pos = bytes
        .windows(32)
        .position(|window| window == stored_hash.as_bytes())
        .unwrap();
    bytes[hash_pos] ^= 0xff;
    assert!(SimV2Reply::decode(&bytes).is_err());
    // Envelope binding mismatch is rejected on encode.
    request.world_id = WorldId::from_bytes([0x77; 16]);
    assert!(request.encode().is_err());
}

#[test]
fn v2_validation_rejects_bad_payloads_and_limits() {
    // Bounded string identifiers.
    assert!(ActorId::new("").is_err());
    assert!(ActorId::new("a".repeat(SIM_V2_MAX_ACTOR_ID_BYTES)).is_ok());
    assert!(ActorId::new("a".repeat(SIM_V2_MAX_ACTOR_ID_BYTES + 1)).is_err());
    assert!(ActorId::new("bad\nactor").is_err());
    assert!(SkillId::new("").is_err());
    assert!(SkillId::new("a".repeat(SIM_V2_MAX_SKILL_ID_BYTES)).is_ok());
    assert!(SkillId::new("a".repeat(SIM_V2_MAX_SKILL_ID_BYTES + 1)).is_err());
    assert!(IdempotencyKey::new("").is_err());
    assert!(IdempotencyKey::new("k".repeat(SIM_V2_MAX_IDEMPOTENCY_KEY_BYTES)).is_ok());
    assert!(IdempotencyKey::new("k".repeat(SIM_V2_MAX_IDEMPOTENCY_KEY_BYTES + 1)).is_err());
    assert!(SkillRefV1::new(SkillId::new("s").unwrap(), Some(String::new())).is_err());
    assert!(
        SkillRefV1::new(
            SkillId::new("s").unwrap(),
            Some("v".repeat(SIM_V2_MAX_SKILL_VERSION_BYTES + 1))
        )
        .is_err()
    );
    assert!(SkillRefV1::new(SkillId::new("s").unwrap(), Some("v\n1".to_owned())).is_err());
    assert!(
        SkillRefV1::new(
            SkillId::new("s").unwrap(),
            Some("v".repeat(SIM_V2_MAX_SKILL_VERSION_BYTES))
        )
        .is_ok()
    );

    // InjectGenome validation.
    let mut bad_inject = golden_propose_draft();
    if let InterventionKindV1::InjectGenome(p) = &mut bad_inject.intervention {
        p.genome = GenomeV1::new(1, Vec::new());
    }
    assert!(bad_inject.validate().is_err());

    let mut bad_inject = golden_propose_draft();
    if let InterventionKindV1::InjectGenome(p) = &mut bad_inject.intervention {
        p.genome = GenomeV1::new(0, vec![1, 2, 3]);
    }
    assert!(bad_inject.validate().is_err());

    let mut bad_inject = golden_propose_draft();
    if let InterventionKindV1::InjectGenome(p) = &mut bad_inject.intervention {
        p.genome = GenomeV1::new(1, vec![1, 2, 3]);
        p.initial_matter_raw = 0;
    }
    assert!(bad_inject.validate().is_err());

    let mut bad_inject = golden_propose_draft();
    if let InterventionKindV1::InjectGenome(p) = &mut bad_inject.intervention {
        p.initial_energy_raw = 0;
    }
    assert!(bad_inject.validate().is_err());

    let mut bad_inject = golden_propose_draft();
    if let InterventionKindV1::InjectGenome(p) = &mut bad_inject.intervention {
        p.initial_matter_raw = i64::MAX as u64 + 1;
    }
    assert!(bad_inject.validate().is_err());

    for origin in [
        SelectionOriginV1::Evolved,
        SelectionOriginV1::ScenarioDirected,
        SelectionOriginV1::Unassessed,
    ] {
        let mut bad_inject = golden_propose_draft();
        if let InterventionKindV1::InjectGenome(p) = &mut bad_inject.intervention {
            p.selection_origin = origin;
        }
        assert!(bad_inject.validate().is_err());
    }

    // ReplaceGenomeResetVm validation.
    let mut bad_replace = replace_proposal();
    if let InterventionKindV1::ReplaceGenomeResetVm(p) = &mut bad_replace.intervention {
        p.expected_current_genome = GenomeRefV1::new(0, digest(0x11));
    }
    assert!(bad_replace.validate().is_err());

    let mut bad_replace = replace_proposal();
    if let InterventionKindV1::ReplaceGenomeResetVm(p) = &mut bad_replace.intervention {
        p.replacement_genome = GenomeV1::new(1, Vec::new());
    }
    assert!(bad_replace.validate().is_err());

    for origin in [
        SelectionOriginV1::Evolved,
        SelectionOriginV1::ScenarioDirected,
        SelectionOriginV1::Unassessed,
    ] {
        let mut bad_replace = replace_proposal();
        if let InterventionKindV1::ReplaceGenomeResetVm(p) = &mut bad_replace.intervention {
            p.selection_origin = origin;
        }
        assert!(bad_replace.validate().is_err());
    }

    // EditEnvironment validation.
    let mut bad_edit = edit_proposal(SelectionOriginV1::UserDirected);
    if let InterventionKindV1::EditEnvironment(p) = &mut bad_edit.intervention {
        p.operations.clear();
    }
    assert!(bad_edit.validate().is_err());

    let mut bad_edit = edit_proposal(SelectionOriginV1::UserDirected);
    if let InterventionKindV1::EditEnvironment(p) = &mut bad_edit.intervention {
        p.operations = vec![
            EnvironmentOperationV1::SetLightChunk {
                field_id: 1,
                layer: 1,
                chunk_x: 0,
                chunk_y: 0,
                target_q16_16: 1,
            };
            SIM_V2_MAX_ENV_OPS + 1
        ];
    }
    assert!(bad_edit.validate().is_err());

    let mut bad_edit = edit_proposal(SelectionOriginV1::UserDirected);
    if let InterventionKindV1::EditEnvironment(p) = &mut bad_edit.intervention {
        p.operations = vec![EnvironmentOperationV1::ApplyMatterPulse {
            field_id: 1,
            layer: 1,
            chunk_x: 0,
            chunk_y: 0,
            delta_q16_16: 0,
        }];
    }
    assert!(bad_edit.validate().is_err());

    for label in [
        String::new(),
        "l".repeat(SIM_V2_MAX_AUDIT_LABEL_BYTES + 1),
        "bad\nlabel".to_owned(),
    ] {
        let mut bad_edit = edit_proposal(SelectionOriginV1::UserDirected);
        if let InterventionKindV1::EditEnvironment(p) = &mut bad_edit.intervention {
            p.audit_label = label;
        }
        assert!(bad_edit.validate().is_err());
    }
    let mut ok_edit = edit_proposal(SelectionOriginV1::UserDirected);
    if let InterventionKindV1::EditEnvironment(p) = &mut ok_edit.intervention {
        p.audit_label = "l".repeat(SIM_V2_MAX_AUDIT_LABEL_BYTES);
        p.operations = vec![
            EnvironmentOperationV1::SetLightChunk {
                field_id: 1,
                layer: 1,
                chunk_x: 0,
                chunk_y: 0,
                target_q16_16: 1,
            };
            SIM_V2_MAX_ENV_OPS
        ];
    }
    assert_roundtrip_request(base_request(SimV2RequestPayloadV1::Propose(Box::new(
        ok_edit,
    ))));

    for origin in [SelectionOriginV1::Evolved, SelectionOriginV1::Unassessed] {
        assert!(edit_proposal(origin).validate().is_err());
    }

    // Approval invariants.
    let mut bad_approval = golden_approval();
    bad_approval.single_use = false;
    assert!(bad_approval.validate().is_err());
    let mut bad_approval = golden_approval();
    bad_approval.expires_at_tick = bad_approval.issued_at_tick;
    assert!(bad_approval.validate().is_err());
    let approval = golden_approval();
    assert!(!approval.is_expired_at(199));
    assert!(approval.is_expired_at(200));
    assert!(approval.is_expired_at(201));

    // Execute binding invariants.
    let proposal = golden_proposal();
    let mut bad_execute = InterventionExecuteV1 {
        proposal_id: proposal.proposal_id,
        content_hash: proposal.content_hash,
        approval: ApprovalReferenceV1 {
            approval_id: approval_id(0x44),
            proposal_id: proposal_id(0x99),
            content_hash: proposal.content_hash,
        },
        idempotency_key: idem("intervention-001"),
        expected: proposal.preconditions.clone(),
    };
    assert!(bad_execute.validate().is_err());
    bad_execute.approval.proposal_id = proposal.proposal_id;
    bad_execute.approval.content_hash = digest(0x01);
    assert!(bad_execute.validate().is_err());

    // Error details and error code spaces.
    let long_detail = "x".repeat(513);
    assert!(
        SimV2ErrorV1::core(SimErrorCode::Internal, false, long_detail)
            .validate()
            .is_err()
    );

    // Applied result invariants.
    let applied_base = InterventionAppliedV1 {
        proposal_id: proposal_id(0x33),
        approval_id: approval_id(0x44),
        idempotency_key: idem("intervention-001"),
        provenance_kind: ProvenanceKindV1::ArtificialGenomeInjection,
        selection_origin: SelectionOriginV1::UserDirected,
        external_delta: ExternalConservationDeltaV1::new(4096, 65_536),
        outcome: InterventionOutcomeV1::InjectedGenome {
            cell_id: 9,
            genome: genome_ref(),
        },
        checkpoint_before: checkpoint_id(0x01),
        checkpoint_after: checkpoint_id(0x02),
        counts_as_natural_mutation: false,
    };
    assert!(applied_base.validate().is_ok());
    let mut bad_applied = applied_base.clone();
    bad_applied.counts_as_natural_mutation = true;
    assert!(bad_applied.validate().is_err());
    let mut bad_applied = applied_base.clone();
    bad_applied.provenance_kind = ProvenanceKindV1::EnvironmentEdit;
    assert!(bad_applied.validate().is_err());
    let mut bad_applied = applied_base.clone();
    bad_applied.external_delta = ExternalConservationDeltaV1::default();
    assert!(bad_applied.validate().is_err());
    let mut bad_applied = applied_base.clone();
    bad_applied.selection_origin = SelectionOriginV1::Evolved;
    assert!(bad_applied.validate().is_err());
    let mut bad_applied = applied_base;
    bad_applied.outcome = InterventionOutcomeV1::InjectedGenome {
        cell_id: 9,
        genome: GenomeRefV1::new(0, digest(0x66)),
    };
    assert!(bad_applied.validate().is_err());

    let replacement_base = InterventionAppliedV1 {
        proposal_id: proposal_id(0x33),
        approval_id: approval_id(0x44),
        idempotency_key: idem("replace-001"),
        provenance_kind: ProvenanceKindV1::ArtificialGenomeReplacement,
        selection_origin: SelectionOriginV1::Mixed,
        external_delta: ExternalConservationDeltaV1::default(),
        outcome: InterventionOutcomeV1::ReplacedGenomeResetVm {
            cell_id: 7,
            previous_genome: genome_ref(),
            new_genome: GenomeRefV1::new(1, digest(0x66)),
        },
        checkpoint_before: checkpoint_id(0x01),
        checkpoint_after: checkpoint_id(0x02),
        counts_as_natural_mutation: false,
    };
    assert!(replacement_base.validate().is_ok());
    let mut bad_replacement = replacement_base;
    bad_replacement.external_delta = ExternalConservationDeltaV1::new(1, 0);
    assert!(bad_replacement.validate().is_err());

    let environment_base = InterventionAppliedV1 {
        proposal_id: proposal_id(0x33),
        approval_id: approval_id(0x44),
        idempotency_key: idem("edit-001"),
        provenance_kind: ProvenanceKindV1::EnvironmentEdit,
        selection_origin: SelectionOriginV1::ScenarioDirected,
        external_delta: ExternalConservationDeltaV1::new(-256, 65_536),
        outcome: InterventionOutcomeV1::EditedEnvironment {
            operation_count: 1,
            audit_label: "label-1".to_owned(),
        },
        checkpoint_before: checkpoint_id(0x01),
        checkpoint_after: checkpoint_id(0x02),
        counts_as_natural_mutation: false,
    };
    assert!(environment_base.validate().is_ok());
    let mut bad_environment = environment_base;
    bad_environment.outcome = InterventionOutcomeV1::EditedEnvironment {
        operation_count: 0,
        audit_label: "label-1".to_owned(),
    };
    assert!(bad_environment.validate().is_err());

    // Provenance record invariants.
    let provenance_base = golden_provenance_record();
    assert!(provenance_base.validate().is_ok());
    let mut bad_provenance = provenance_base.clone();
    bad_provenance.schema_version = 2;
    assert!(bad_provenance.validate().is_err());
    let mut bad_provenance = provenance_base.clone();
    bad_provenance.counts_as_natural_mutation = true;
    assert!(bad_provenance.validate().is_err());
    let mut bad_provenance = provenance_base.clone();
    bad_provenance.actor_id = actor("someone-else");
    assert!(bad_provenance.validate().is_err());
    let mut bad_provenance = provenance_base.clone();
    bad_provenance.approval.content_hash = digest(0x01);
    assert!(bad_provenance.validate().is_err());
    let mut bad_provenance = provenance_base.clone();
    bad_provenance.selection_origin = SelectionOriginV1::Evolved;
    assert!(bad_provenance.validate().is_err());
    let mut bad_provenance = provenance_base.clone();
    bad_provenance.provenance_kind = ProvenanceKindV1::ArtificialGenomeReplacement;
    assert!(bad_provenance.validate().is_err());
    let mut bad_provenance = provenance_base.clone();
    bad_provenance.skill = Some(SkillRefV1 {
        skill_id: SkillId::new("s").unwrap(),
        version: Some(String::new()),
    });
    assert!(bad_provenance.validate().is_err());
}

#[test]
fn v2_strict_versioning_reply_validation_and_envelope_binding() {
    let request = golden_propose_request();
    let message = SimV2Message::from(request.clone());
    let bytes = message.encode().unwrap();

    // Unknown framing kind and schema version.
    let mut bad = bytes.clone();
    bad[0..2].copy_from_slice(&0x0203u16.to_le_bytes());
    assert_eq!(
        SimV2Message::decode(&bad).unwrap_err(),
        ProtocolError::UnknownMessageKind(0x0203)
    );
    let mut bad = bytes.clone();
    bad[2..4].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(
        SimV2Message::decode(&bad).unwrap_err(),
        ProtocolError::UnsupportedMessageSchemaVersion {
            message: "sim_v2.message",
            version: 2
        }
    );
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert_eq!(
        SimV2Message::decode(&trailing).unwrap_err(),
        ProtocolError::TrailingBytes(1)
    );
    let mut trailing_body = request.encode().unwrap();
    trailing_body.push(1);
    assert_eq!(
        SimV2Request::decode(&trailing_body).unwrap_err(),
        ProtocolError::TrailingBytes(1)
    );
    let mut trailing_reply = golden_approve_reply().encode().unwrap();
    trailing_reply.push(0);
    assert_eq!(
        SimV2Reply::decode(&trailing_reply).unwrap_err(),
        ProtocolError::TrailingBytes(1)
    );
    let mut trailing_provenance = golden_provenance_record().encode().unwrap();
    trailing_provenance.push(0);
    assert_eq!(
        ProvenanceRecordV1::decode(&trailing_provenance).unwrap_err(),
        ProtocolError::TrailingBytes(1)
    );

    // v1 and v2 framing/registries are disjoint.
    assert_eq!(
        SimV2Message::decode(
            &SimMessageV1::from(SimRequestV1::command(
                1,
                2,
                world_id(),
                branch_id(),
                0,
                0,
                SimCommandV1::Play,
            ))
            .encode()
            .unwrap()
        )
        .unwrap_err(),
        ProtocolError::UnknownMessageKind(1)
    );
    assert_eq!(
        SimMessageV1::decode(&bytes).unwrap_err(),
        ProtocolError::UnknownMessageKind(SimV2MessageKindV1::Request.as_u16())
    );
    assert!(SimMessageKindV1::from_u16(0x0201).is_err());
    assert!(SimMessageKindV1::from_u16(0x0202).is_err());
    assert!(CommandId::from_u16(0x3001).is_err());
    assert!(QueryId::from_u16(0x3001).is_err());
    assert!(EventType::from_u16(0x3001).is_err());

    // Protocol major/minor strictness (encode and decode).
    let mut wrong_major = request.clone();
    wrong_major.protocol_major = 1;
    assert_eq!(
        wrong_major.encode().unwrap_err(),
        ProtocolError::UnsupportedProtocolVersion { major: 1, minor: 0 }
    );
    let mut wrong_minor = request.clone();
    wrong_minor.protocol_minor = 1;
    assert_eq!(
        wrong_minor.encode().unwrap_err(),
        ProtocolError::UnsupportedProtocolVersion { major: 2, minor: 1 }
    );
    let mut bad_body = request.encode().unwrap();
    bad_body[0..2].copy_from_slice(&1u16.to_le_bytes());
    assert_eq!(
        SimV2Request::decode(&bad_body).unwrap_err(),
        ProtocolError::UnsupportedProtocolVersion { major: 1, minor: 0 }
    );

    // Unknown request type / reply message type.
    let mut raw = encode_request_prefix(0x3004);
    raw.extend_from_slice(&[0u8; 8]);
    assert_eq!(
        SimV2Request::decode(&raw).unwrap_err(),
        ProtocolError::UnknownMessageType(0x3004)
    );
    let mut raw_reply = golden_approve_reply().encode().unwrap();
    raw_reply[16..18].copy_from_slice(&0x3004u16.to_le_bytes());
    assert_eq!(
        SimV2Reply::decode(&raw_reply).unwrap_err(),
        ProtocolError::UnknownMessageType(0x3004)
    );

    // Envelope/precondition binding for propose and execute.
    let mut bound = request.clone();
    bound.world_id = WorldId::from_bytes([0x77; 16]);
    assert!(bound.encode().is_err());
    let mut bound = request.clone();
    bound.branch_id = BranchId::from_bytes([0x77; 16]);
    assert!(bound.encode().is_err());
    let mut bound = request.clone();
    bound.world_epoch += 1;
    assert!(bound.encode().is_err());
    let mut exec = execute_request(&golden_proposal(), 0x44);
    if let SimV2RequestPayloadV1::Execute(execute) = &mut exec.payload {
        execute.expected.world_epoch += 1;
    }
    assert!(exec.encode().is_err());

    // Reply status/error/result compatibility.
    assert_roundtrip_reply(base_reply(
        SimV2RequestType::ApproveProposal,
        SimStatus::Completed,
        SimV2ReplyBodyV1::Empty,
    ));
    let rejected_without_error = base_reply(
        SimV2RequestType::ApproveProposal,
        SimStatus::Rejected,
        SimV2ReplyBodyV1::Empty,
    );
    assert!(rejected_without_error.encode().is_err());
    let failed_with_result = base_reply(
        SimV2RequestType::ApproveProposal,
        SimStatus::Failed,
        SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::Approval(Box::new(golden_approval()))),
    );
    assert!(failed_with_result.encode().is_err());
    let completed_with_error = base_reply(
        SimV2RequestType::ApproveProposal,
        SimStatus::Completed,
        SimV2ReplyBodyV1::Error(SimV2ErrorV1::core(
            SimErrorCode::InvalidState,
            false,
            "nope",
        )),
    );
    assert!(completed_with_error.encode().is_err());
    let incompatible_result = base_reply(
        SimV2RequestType::ProposeIntervention,
        SimStatus::Completed,
        SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::Approval(Box::new(golden_approval()))),
    );
    assert!(incompatible_result.encode().is_err());
    let mut unknown_type = golden_approve_reply();
    unknown_type.message_type = 0x3004;
    assert!(unknown_type.encode().is_err());

    // Unknown error code space / unknown v1 error code in raw bytes.
    let reply_bytes = golden_approve_reply().encode().unwrap();
    // Replace body with Error body for ApproveProposal.
    let mut enc = Encoder::new();
    enc.write_u128(FIXTURE_REQUEST_ID);
    enc.write_u16(SimV2RequestType::ApproveProposal.as_u16());
    enc.write_u64(2);
    enc.write_raw(branch_id().as_bytes());
    enc.write_u64(7);
    enc.write_u16(SimStatus::Rejected.as_u16());
    enc.write_option_tag(false);
    enc.write_option_tag(false);
    enc.write_option_tag(false);
    enc.write_u8(2);
    enc.write_u8(9); // unknown error code space
    enc.write_u16(1);
    assert_eq!(
        SimV2Reply::decode(&enc.into_bytes()).unwrap_err(),
        ProtocolError::InvalidEnumValue {
            name: "SimV2ErrorCodeSpace",
            value: 9
        }
    );
    let mut enc = Encoder::new();
    enc.write_u128(FIXTURE_REQUEST_ID);
    enc.write_u16(SimV2RequestType::ApproveProposal.as_u16());
    enc.write_u64(2);
    enc.write_raw(branch_id().as_bytes());
    enc.write_u64(7);
    enc.write_u16(SimStatus::Rejected.as_u16());
    enc.write_option_tag(false);
    enc.write_option_tag(false);
    enc.write_option_tag(false);
    enc.write_u8(2);
    enc.write_u8(0);
    enc.write_u16(99); // unknown v1 SimErrorCode
    assert!(SimV2Reply::decode(&enc.into_bytes()).is_err());

    // Truncating any golden fixture at any boundary fails cleanly (no panic).
    for fixture in [PROPOSE_FIXTURE, APPROVAL_REPLY_FIXTURE] {
        for len in 0..fixture.len() {
            assert!(SimV2Message::decode(&fixture[..len]).is_err());
        }
    }
    for len in 0..PROVENANCE_FIXTURE.len() {
        assert!(ProvenanceRecordV1::decode(&PROVENANCE_FIXTURE[..len]).is_err());
    }
    for len in 0..golden_propose_request().encode().unwrap().len() {
        assert!(SimV2Request::decode(&golden_propose_request().encode().unwrap()[..len]).is_err());
    }
    for len in 0..golden_approve_reply().encode().unwrap().len() {
        assert!(SimV2Reply::decode(&golden_approve_reply().encode().unwrap()[..len]).is_err());
    }
    assert_eq!(
        SimV2Reply::decode(&reply_bytes).unwrap(),
        golden_approve_reply()
    );
    assert_eq!(
        SimV2ErrorCode::Core(SimErrorCode::InvalidGenome).core_code(),
        Some(SimErrorCode::InvalidGenome)
    );
    assert_eq!(
        SimV2ErrorCode::Extension(SimV2ExtensionCode::ApprovalInvalid).extension_code(),
        Some(SimV2ExtensionCode::ApprovalInvalid)
    );
    assert_eq!(
        SimV2ErrorCode::Core(SimErrorCode::Internal).extension_code(),
        None
    );
}

#[test]
fn genome_limits_and_digest_domains_are_stable() {
    assert_eq!(SIM_V2_MAX_GENOME_PAYLOAD_BYTES, MAX_GENOME_BYTES + 10);
    let too_large = GenomeV1::new(1, vec![0u8; MAX_GENOME_BYTES + 1]);
    let mut draft = golden_propose_draft();
    if let InterventionKindV1::InjectGenome(p) = &mut draft.intervention {
        p.genome = too_large;
    }
    assert!(draft.compute_content_hash().is_err());
    assert!(draft.into_proposal(proposal_id(0x01)).is_err());

    // Domain separation: content hash must not equal a bare genome hash or
    // another domain's digest for the same bytes.
    let proposal_hash = golden_propose_draft().compute_content_hash().unwrap();
    assert_ne!(proposal_hash, genome().genome_hash());
    assert_eq!(SIM_V2_PROPOSAL_CONTENT_HASH_DOMAIN, b"VGV2PROP1");
    assert_eq!(golden_proposal().content_hash, proposal_hash);
    assert_eq!(
        golden_proposal().compute_content_hash().unwrap(),
        proposal_hash
    );
}

fn encode_request_prefix(request_type: u16) -> Vec<u8> {
    let mut enc = Encoder::new();
    enc.write_u16(SIM_V2_PROTOCOL_MAJOR);
    enc.write_u16(SIM_V2_PROTOCOL_MINOR);
    enc.write_u128(1);
    enc.write_u128(2);
    enc.write_str_u32("actor-1", SIM_V2_MAX_ACTOR_ID_BYTES, "actor_id")
        .unwrap();
    enc.write_option_tag(false);
    enc.write_raw(&[0u8; 16]);
    enc.write_raw(&[0u8; 16]);
    enc.write_u64(0);
    enc.write_u64(0);
    enc.write_u16(request_type);
    enc.into_bytes()
}

fn try_decode_v2(data: &[u8]) {
    let _ = SimV2Message::decode(data);
    let _ = SimV2Request::decode(data);
    let _ = SimV2Reply::decode(data);
    let _ = ProvenanceRecordV1::decode(data);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn random_bytes_never_panic_in_v2_codecs(data in proptest::collection::vec(any::<u8>(), 0..=1024)) {
        try_decode_v2(&data);
    }

    #[test]
    fn random_bytes_with_v2_framing_never_panic(
        kind in prop_oneof![Just(0x0201u16), Just(0x0202u16), any::<u16>()],
        schema in 0u16..=3,
        tail in proptest::collection::vec(any::<u8>(), 0..=512),
    ) {
        let mut data = Vec::with_capacity(tail.len() + 4);
        data.extend_from_slice(&kind.to_le_bytes());
        data.extend_from_slice(&schema.to_le_bytes());
        data.extend_from_slice(&tail);
        let _ = SimV2Message::decode(&data);
    }

    #[test]
    fn random_bytes_with_request_prefix_exercise_payload_decoders(
        request_type in prop_oneof![
            Just(0x3001u16),
            Just(0x3002u16),
            Just(0x3003u16),
            any::<u16>(),
        ],
        tail in proptest::collection::vec(any::<u8>(), 0..=512),
    ) {
        let mut data = encode_request_prefix(request_type);
        data.extend_from_slice(&tail);
        let _ = SimV2Request::decode(&data);
        let mut framed = Vec::with_capacity(data.len() + 4);
        framed.extend_from_slice(&SimV2MessageKindV1::Request.as_u16().to_le_bytes());
        framed.extend_from_slice(&SIM_V2_MESSAGE_SCHEMA_VERSION.to_le_bytes());
        framed.extend_from_slice(&data);
        let _ = SimV2Message::decode(&framed);
    }

    #[test]
    fn golden_fixture_mutations_never_panic(
        fixture_index in 0usize..3,
        byte_index in any::<prop::sample::Index>(),
        replacement in any::<u8>(),
    ) {
        let fixture: &[u8] = match fixture_index {
            0 => PROPOSE_FIXTURE,
            1 => APPROVAL_REPLY_FIXTURE,
            _ => PROVENANCE_FIXTURE,
        };
        let mut data = fixture.to_vec();
        if !data.is_empty() {
            let index = byte_index.index(data.len());
            data[index] = replacement;
        }
        try_decode_v2(&data);
    }
}
