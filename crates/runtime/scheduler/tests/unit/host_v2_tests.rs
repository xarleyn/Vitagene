//! Integration/host tests for protocol-v2 external interventions, policy,
//! trusted approval, durable idempotency, checkpoints, provenance and
//! conservation/determinism.

use tempfile::TempDir;
use vitagene_cell::LifecycleState;
use vitagene_genome::{ISA_VERSION, assemble};
use vitagene_persistence::{
    ApprovalState, CheckpointStatus, PolicyGrantQuery, ProposalState, ProvenanceFilter,
    WorldRepository,
};
use vitagene_protocol::dto::GenomeV1;
use vitagene_protocol::sim::{
    CellDetailsV1, CheckpointListV1, DisassembleGenomeQueryV1, FrameKindV1, GenomeResultV1,
    GetCellQueryV1, GetGenomeQueryV1, GetWorldSummaryQueryV1, PageRequestV1, SimCommandV1,
    SimQueryV1, SimReplyBodyV1, SimReplyResultV1, SimReplyV1, SimRequestV1, SimStatus,
    SnapshotRefV1, StepCommandV1, SubscribeFramesCommandV1,
};
use vitagene_protocol::sim_v2::{
    ActorId, ApprovalReferenceV1, ApproveProposalV1, EditEnvironmentProposalV1,
    EnvironmentOperationV1, ExternalConservationDeltaV1, IdempotencyKey, InjectGenomeProposalV1,
    InterventionExecuteV1, InterventionKindV1, InterventionOutcomeV1, InterventionProposalV1,
    PreconditionsV1, ProposeInterventionV1, ReplaceGenomeResetVmProposalV1, SelectionOriginV1,
    SimV2ErrorCode, SimV2ExtensionCode, SimV2Reply, SimV2ReplyBodyV1, SimV2ReplyResultV1,
    SimV2Request, SimV2RequestPayloadV1, SpawnPlacementV1,
};
use vitagene_protocol::{BranchId, CheckpointReason, Digest, WorldId};

use crate::config::SimConfig;
use crate::host::{
    CAP_INTERVENTION_EXECUTE, CAP_INTERVENTION_PROPOSE, G0_PHOTOTROPH_ASM, HOST_BRANCH_ID,
    HOST_WORLD_ID, QUOTA_SCOPE_ACTOR_PREFIX, QUOTA_UNIT_REQUEST_COUNT, SimHost,
};
use crate::intervention::{AppliedInterventionOutcome, InterventionError};
use crate::sim::Simulation;

const SESSION: u128 = 0x7777_0001;

fn small_config() -> SimConfig {
    SimConfig {
        initial_cells: 4,
        max_cells: 32,
        seed: 42,
        ..SimConfig::default()
    }
}

fn new_host_with_repo() -> (SimHost, TempDir) {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    let host = SimHost::spawn_with_repository(sim, HOST_WORLD_ID, HOST_BRANCH_ID, 0, repo).unwrap();
    (host, dir)
}

fn v1_command(request_id: u128, revision: u64, command: SimCommandV1) -> SimRequestV1 {
    SimRequestV1::command(
        request_id,
        SESSION,
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        0,
        revision,
        command,
    )
}

fn v1_query(request_id: u128, revision: u64, query: SimQueryV1) -> SimRequestV1 {
    SimRequestV1::query(
        request_id,
        SESSION,
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        0,
        revision,
        query,
    )
}

fn v1_result(reply: SimReplyV1) -> SimReplyResultV1 {
    match reply.body {
        SimReplyBodyV1::Result(result) => result,
        other => panic!(
            "expected v1 result, got {other:?} (status {:?})",
            reply.status
        ),
    }
}

fn step_host(host: &SimHost, revision: u64, request_id: u128, count: u32) -> (u64, u64) {
    let reply = host
        .request(v1_command(
            request_id,
            revision,
            SimCommandV1::Step(StepCommandV1 { count }),
        ))
        .unwrap();
    assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
    let SimReplyResultV1::Step(result) = v1_result(reply) else {
        panic!("expected step result");
    };
    (result.tick, revision + u64::from(count))
}

#[allow(clippy::too_many_arguments)]
fn subscribe_frames(host: &SimHost, revision: u64, request_id: u128) {
    let reply = host
        .request(v1_command(
            request_id,
            revision,
            SimCommandV1::SubscribeFrames(SubscribeFramesCommandV1 {
                max_rate_hz: 30,
                frame_kind: FrameKindV1::Full,
            }),
        ))
        .unwrap();
    assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
    let _ = host.take_latest_frame();
}

fn get_cell(
    host: &SimHost,
    tick: u64,
    revision: u64,
    request_id: u128,
    cell_id: u64,
) -> CellDetailsV1 {
    let reply = host
        .request(v1_query(
            request_id,
            revision,
            SimQueryV1::GetCell(GetCellQueryV1 {
                snapshot: SnapshotRefV1 {
                    world_epoch: 0,
                    branch_id: HOST_BRANCH_ID,
                    tick,
                    revision,
                    snapshot_token: None,
                },
                cell_id,
            }),
        ))
        .unwrap();
    assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
    let SimReplyResultV1::Cell(details) = v1_result(reply) else {
        panic!("expected cell result");
    };
    details
}

fn get_world_summary(
    host: &SimHost,
    tick: u64,
    revision: u64,
    request_id: u128,
) -> vitagene_protocol::sim::WorldSummaryV1 {
    let reply = host
        .request(v1_query(
            request_id,
            revision,
            SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
                snapshot: SnapshotRefV1 {
                    world_epoch: 0,
                    branch_id: HOST_BRANCH_ID,
                    tick,
                    revision,
                    snapshot_token: None,
                },
            }),
        ))
        .unwrap();
    assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
    let SimReplyResultV1::WorldSummary(summary) = v1_result(reply) else {
        panic!("expected world summary");
    };
    summary
}

fn list_checkpoints(host: &SimHost, revision: u64, request_id: u128) -> CheckpointListV1 {
    let reply = host
        .request(v1_query(
            request_id,
            revision,
            SimQueryV1::GetCheckpoints(vitagene_protocol::sim::GetCheckpointsQueryV1 {
                branch_id: HOST_BRANCH_ID,
                page: PageRequestV1 {
                    limit: 64,
                    cursor: None,
                },
            }),
        ))
        .unwrap();
    assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
    let SimReplyResultV1::Checkpoints(list) = v1_result(reply) else {
        panic!("expected checkpoints list");
    };
    list
}

fn get_genome(
    host: &SimHost,
    revision: u64,
    request_id: u128,
    genome: vitagene_protocol::sim::GenomeRefV1,
) -> GenomeResultV1 {
    let reply = host
        .request(v1_query(
            request_id,
            revision,
            SimQueryV1::GetGenome(GetGenomeQueryV1 { genome }),
        ))
        .unwrap();
    assert_eq!(reply.status, SimStatus::Completed, "{reply:?}");
    let SimReplyResultV1::Genome(result) = v1_result(reply) else {
        panic!("expected genome result");
    };
    result
}

fn genome_v1(asm: &str) -> (GenomeV1, Vec<u8>) {
    let genome = assemble(asm).unwrap();
    let bytes = genome.encode().unwrap();
    (GenomeV1::new(u32::from(ISA_VERSION), bytes.clone()), bytes)
}

fn preconditions(tick: u64, revision: u64, state_hash: Option<Digest>) -> PreconditionsV1 {
    PreconditionsV1 {
        world_id: HOST_WORLD_ID,
        branch_id: HOST_BRANCH_ID,
        world_epoch: 0,
        expected_tick: tick,
        expected_revision: revision,
        expected_state_hash: state_hash,
    }
}

fn v2_request(
    request_id: u128,
    revision: u64,
    actor: &str,
    payload: SimV2RequestPayloadV1,
) -> SimV2Request {
    SimV2Request {
        protocol_major: 2,
        protocol_minor: 0,
        request_id,
        session_id: SESSION,
        claimed_actor: ActorId::new(actor).unwrap(),
        skill: None,
        world_id: HOST_WORLD_ID,
        branch_id: HOST_BRANCH_ID,
        world_epoch: 0,
        revision,
        payload,
    }
}

#[track_caller]
fn v2_result(reply: SimV2Reply) -> SimV2ReplyResultV1 {
    match reply.body {
        SimV2ReplyBodyV1::Result(result) => result,
        SimV2ReplyBodyV1::Empty => panic!("expected v2 result, got empty reply"),
        SimV2ReplyBodyV1::Error(_) => panic!("expected v2 result, got error"),
    }
}

#[track_caller]
fn v2_error(reply: SimV2Reply) -> vitagene_protocol::sim_v2::SimV2ErrorV1 {
    match reply.body {
        SimV2ReplyBodyV1::Error(error) => error,
        SimV2ReplyBodyV1::Empty => panic!("expected v2 error, got empty reply"),
        SimV2ReplyBodyV1::Result(_) => panic!("expected v2 error, got result"),
    }
}

fn inject_payload(
    pre: PreconditionsV1,
    key: &str,
    genome: GenomeV1,
    matter: u64,
    energy: u64,
) -> ProposeInterventionV1 {
    ProposeInterventionV1 {
        preconditions: pre,
        idempotency_key: IdempotencyKey::new(key).unwrap(),
        intervention: InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
            genome,
            placement: SpawnPlacementV1 {
                x_q16_16: 5 * 65_536,
                y_q16_16: 6 * 65_536,
                orientation_q16_16: 16_384,
            },
            initial_matter_raw: matter,
            initial_energy_raw: energy,
            selection_origin: SelectionOriginV1::UserDirected,
        }),
    }
}

fn propose(
    host: &SimHost,
    request_id: u128,
    revision: u64,
    actor: &str,
    payload: ProposeInterventionV1,
) -> SimV2Reply {
    host.request_v2(v2_request(
        request_id,
        revision,
        actor,
        SimV2RequestPayloadV1::Propose(Box::new(payload)),
    ))
    .unwrap()
}

fn approve_untrusted(
    host: &SimHost,
    request_id: u128,
    revision: u64,
    actor: &str,
    proposal: &InterventionProposalV1,
) -> SimV2Reply {
    host.request_v2(v2_request(
        request_id,
        revision,
        actor,
        SimV2RequestPayloadV1::Approve(Box::new(ApproveProposalV1 {
            proposal_id: proposal.proposal_id,
            content_hash: proposal.content_hash,
            approver: ActorId::new("operator-1").unwrap(),
            requested_expires_at_tick: None,
        })),
    ))
    .unwrap()
}

fn approve_trusted(
    host: &SimHost,
    request_id: u128,
    revision: u64,
    proposal: &InterventionProposalV1,
    expires: Option<u64>,
) -> SimV2Reply {
    let ctx = host.trusted_ui_context();
    host.request_v2_trusted_ui(
        &ctx,
        v2_request(
            request_id,
            revision,
            "operator-1",
            SimV2RequestPayloadV1::Approve(Box::new(ApproveProposalV1 {
                proposal_id: proposal.proposal_id,
                content_hash: proposal.content_hash,
                approver: ActorId::new("operator-1").unwrap(),
                requested_expires_at_tick: expires,
            })),
        ),
    )
    .unwrap()
}

#[allow(clippy::too_many_arguments)]
fn execute_reply(
    host: &SimHost,
    request_id: u128,
    revision: u64,
    actor: &str,
    proposal: &InterventionProposalV1,
    approval: &vitagene_protocol::sim_v2::ApprovalV1,
    key: &str,
    expected: PreconditionsV1,
) -> SimV2Reply {
    host.request_v2(v2_request(
        request_id,
        revision,
        actor,
        SimV2RequestPayloadV1::Execute(Box::new(InterventionExecuteV1 {
            proposal_id: proposal.proposal_id,
            content_hash: proposal.content_hash,
            approval: ApprovalReferenceV1 {
                approval_id: approval.approval_id,
                proposal_id: approval.proposal_id,
                content_hash: approval.content_hash,
            },
            idempotency_key: IdempotencyKey::new(key).unwrap(),
            expected,
        })),
    ))
    .unwrap()
}

#[test]
fn inject_genome_full_flow_reflects_in_queries_frame_provenance_and_idempotency() {
    let (host, _dir) = new_host_with_repo();
    let actor = "agent-inject";
    host.grant_capability_for_actor(
        ActorId::new(actor).unwrap(),
        CAP_INTERVENTION_PROPOSE,
        1_000,
        Some(10),
    )
    .unwrap();
    host.grant_capability_for_actor(
        ActorId::new(actor).unwrap(),
        CAP_INTERVENTION_EXECUTE,
        1_000,
        Some(10),
    )
    .unwrap();
    subscribe_frames(&host, 0, 1);

    let (genome, _bytes) = genome_v1(G0_PHOTOTROPH_ASM);
    let propose_draft = inject_payload(
        preconditions(0, 0, None),
        "inject-key-1",
        genome,
        4096,
        65_536,
    );
    let reply = propose(&host, 10, 0, actor, propose_draft.clone());
    assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
    let SimV2ReplyResultV1::ProposalReceipt(receipt) = v2_result(reply) else {
        panic!("expected proposal receipt");
    };
    let proposal = receipt.proposal;
    assert_eq!(proposal.preconditions, propose_draft.preconditions);

    // Propose idempotency replay with the same key/content returns the same
    // receipt without consuming another policy grant use.
    let replay_propose = propose(&host, 1_005, 0, actor, propose_draft.clone());
    assert_eq!(
        replay_propose.status,
        SimStatus::Applied,
        "{replay_propose:?}"
    );
    let SimV2ReplyResultV1::ProposalReceipt(replayed_receipt) = v2_result(replay_propose) else {
        panic!("expected proposal receipt replay");
    };
    assert_eq!(replayed_receipt.proposal, proposal);
    let grants = host
        .list_capabilities(PolicyGrantQuery {
            actor_id: Some(ActorId::new(actor).unwrap()),
            capability: Some(CAP_INTERVENTION_PROPOSE.to_owned()),
            ..PolicyGrantQuery::default()
        })
        .unwrap();
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].uses, 1);

    // Untrusted approval path is rejected; proposal stays open.
    let denied = approve_untrusted(&host, 11, 0, actor, &proposal);
    assert_eq!(denied.status, SimStatus::Rejected, "{denied:?}");
    assert_eq!(
        v2_error(denied).code,
        SimV2ErrorCode::Extension(SimV2ExtensionCode::ApprovalInvalid)
    );
    assert_eq!(
        host.get_proposal(proposal.proposal_id).unwrap().state,
        ProposalState::Open
    );

    let reply = approve_trusted(&host, 12, 0, &proposal, None);
    assert_eq!(reply.status, SimStatus::Applied);
    let SimV2ReplyResultV1::Approval(approval) = v2_result(reply) else {
        panic!("expected approval");
    };
    let approval = *approval;

    let reply = execute_reply(
        &host,
        13,
        0,
        actor,
        &proposal,
        &approval,
        "inject-key-1",
        preconditions(0, 0, None),
    );
    assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
    assert_eq!(reply.revision, 1);
    let SimV2ReplyResultV1::InterventionApplied(applied) = v2_result(reply) else {
        panic!("expected applied result");
    };
    let applied = *applied;
    assert_eq!(
        applied.external_delta,
        ExternalConservationDeltaV1::new(4096, 65_536)
    );
    assert!(!applied.counts_as_natural_mutation);
    assert_ne!(applied.checkpoint_before, applied.checkpoint_after);
    let InterventionOutcomeV1::InjectedGenome {
        cell_id,
        genome: genome_ref,
    } = &applied.outcome
    else {
        panic!("expected injected genome outcome");
    };
    let cell_id = *cell_id;

    let details = get_cell(&host, 0, 1, 20, cell_id);
    assert_eq!(details.genome, genome_ref.clone());
    assert_eq!(details.snapshot.revision, 1);
    let summary = get_world_summary(&host, 0, 1, 21);
    assert_eq!(summary.cell_count, 5);
    // New genome is retrievable/disassemblable.
    let _ = get_genome(&host, 1, 22, genome_ref.clone());
    let disasm = host
        .request(v1_query(
            23,
            1,
            SimQueryV1::DisassembleGenome(DisassembleGenomeQueryV1 {
                genome: genome_ref.clone(),
            }),
        ))
        .unwrap();
    assert_eq!(disasm.status, SimStatus::Completed, "{disasm:?}");
    let SimReplyResultV1::Disassembly(disassembly) = v1_result(disasm) else {
        panic!("expected disassembly");
    };
    assert!(!disassembly.instructions.is_empty());

    // SimFrame reflects the injected cell immediately.
    let frame = host.take_latest_frame().expect("frame after intervention");
    frame.validate().unwrap();
    assert_eq!(frame.revision, 1);
    assert_eq!(frame.summary.cell_count, 5);
    let framed = frame
        .cells
        .iter()
        .find(|cell| cell.cell_id == cell_id)
        .expect("new cell in frame");
    assert_eq!(framed.energy_q16_16, details.energy_q16_16);

    // Provenance sidecar row is inspectable and linked to actor/proposal/approval.
    let rows = host
        .query_provenance(ProvenanceFilter {
            world_id: Some(HOST_WORLD_ID),
            branch_id: Some(HOST_BRANCH_ID),
            proposal_id: Some(proposal.proposal_id),
            ..ProvenanceFilter::default()
        })
        .unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.context.phase, "execute");
    assert_eq!(row.record.actor_id.as_str(), actor);
    assert_eq!(row.record.proposal_id, proposal.proposal_id);
    assert_eq!(row.record.approval.approval_id, approval.approval_id);
    assert_eq!(row.record.approval.content_hash, proposal.content_hash);
    assert_eq!(row.record.idempotency_key.as_str(), "inject-key-1");
    assert_eq!(row.record.selection_origin, SelectionOriginV1::UserDirected);
    assert_eq!(
        row.record.external_delta,
        ExternalConservationDeltaV1::new(4096, 65_536)
    );
    assert!(!row.record.counts_as_natural_mutation);
    assert_eq!(row.record.applied_at_tick, 0);
    assert_eq!(row.record.revision, 1);

    // Checkpoint-before + checkpoint-after are UserIntervention and pinned.
    let checkpoints = list_checkpoints(&host, 1, 24);
    assert_eq!(checkpoints.checkpoints.len(), 2);
    assert!(
        checkpoints
            .checkpoints
            .iter()
            .all(|cp| cp.reasons == vec![CheckpointReason::UserIntervention] && cp.pinned)
    );
    assert!(
        checkpoints
            .checkpoints
            .iter()
            .any(|cp| cp.checkpoint_id == applied.checkpoint_before)
    );
    assert!(
        checkpoints
            .checkpoints
            .iter()
            .any(|cp| cp.checkpoint_id == applied.checkpoint_after)
    );

    // Durable idempotency replay returns original result without re-executing.
    let replay = execute_reply(
        &host,
        100,
        1,
        actor,
        &proposal,
        &approval,
        "inject-key-1",
        preconditions(0, 0, None),
    );
    assert_eq!(replay.status, SimStatus::Applied, "{replay:?}");
    let SimV2ReplyResultV1::InterventionApplied(replayed) = v2_result(replay) else {
        panic!("expected replayed applied result");
    };
    assert_eq!(*replayed, applied);
    assert_eq!(get_world_summary(&host, 0, 1, 101).cell_count, 5);
    let rows_after_replay = host
        .query_provenance(ProvenanceFilter {
            proposal_id: Some(proposal.proposal_id),
            ..ProvenanceFilter::default()
        })
        .unwrap();
    assert_eq!(rows_after_replay.len(), 1);
    assert_eq!(list_checkpoints(&host, 1, 102).checkpoints.len(), 2);
    let idem = host
        .get_idempotency(&IdempotencyKey::new("inject-key-1").unwrap())
        .unwrap()
        .expect("durable idempotency record");
    assert_eq!(idem.context.tick, 0);
    assert_eq!(idem.context.phase, "execute");
    assert_eq!(idem.proposal_id, Some(proposal.proposal_id));
    assert_eq!(idem.approval_id, Some(approval.approval_id));
    assert_eq!(idem.content_hash, proposal.content_hash);
    assert_eq!(idem.actor_id.as_ref().map(ActorId::as_str), Some(actor));

    // Same idempotency key with different content => IdempotencyConflict.
    let conflict = host
        .request_v2(v2_request(
            103,
            1,
            actor,
            SimV2RequestPayloadV1::Execute(Box::new(InterventionExecuteV1 {
                proposal_id: proposal.proposal_id,
                content_hash: Digest::from_bytes([0xAB; 32]),
                approval: ApprovalReferenceV1 {
                    approval_id: approval.approval_id,
                    proposal_id: proposal.proposal_id,
                    content_hash: Digest::from_bytes([0xAB; 32]),
                },
                idempotency_key: IdempotencyKey::new("inject-key-1").unwrap(),
                expected: preconditions(0, 0, None),
            })),
        ))
        .unwrap();
    assert_eq!(conflict.status, SimStatus::Rejected, "{conflict:?}");
    assert_eq!(
        v2_error(conflict).code,
        SimV2ErrorCode::Extension(SimV2ExtensionCode::IdempotencyConflict)
    );

    // Approval and proposal are consumed after first execution.
    assert_eq!(
        host.get_approval(approval.approval_id).unwrap().state,
        ApprovalState::Consumed
    );
    assert_eq!(
        host.get_proposal(proposal.proposal_id).unwrap().state,
        ProposalState::Consumed
    );
}

#[test]
fn replace_genome_reset_vm_updates_queries_and_rejects_busy_target() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    let first_cell = sim.cells().iter().next().unwrap().id.raw();
    let host = SimHost::spawn_with_repository(sim, HOST_WORLD_ID, HOST_BRANCH_ID, 0, repo).unwrap();
    let actor = "agent-replace";
    host.grant_capability_for_actor(
        ActorId::new(actor).unwrap(),
        CAP_INTERVENTION_PROPOSE,
        1_000,
        Some(10),
    )
    .unwrap();
    host.grant_capability_for_actor(
        ActorId::new(actor).unwrap(),
        CAP_INTERVENTION_EXECUTE,
        1_000,
        Some(10),
    )
    .unwrap();
    let (tick, revision) = (0u64, 0u64);
    let before = get_cell(&host, tick, revision, 2, first_cell);
    let old_genome = before.genome.clone();

    let replacement_asm = "GENE Replaced\n    LOAD R0, #9\n    SILENCE Replaced\nEND\n";
    let (replacement, replacement_bytes) = genome_v1(replacement_asm);
    let payload = ProposeInterventionV1 {
        preconditions: preconditions(tick, revision, None),
        idempotency_key: IdempotencyKey::new("replace-1").unwrap(),
        intervention: InterventionKindV1::ReplaceGenomeResetVm(ReplaceGenomeResetVmProposalV1 {
            cell_id: first_cell,
            expected_current_genome: old_genome.clone(),
            replacement_genome: replacement,
            selection_origin: SelectionOriginV1::Mixed,
        }),
    };
    let reply = propose(&host, 10, revision, actor, payload);
    assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
    let SimV2ReplyResultV1::ProposalReceipt(receipt) = v2_result(reply) else {
        panic!("expected proposal receipt");
    };
    let proposal = receipt.proposal;
    let reply = approve_trusted(&host, 11, revision, &proposal, None);
    let SimV2ReplyResultV1::Approval(approval) = v2_result(reply) else {
        panic!("expected approval");
    };
    let reply = execute_reply(
        &host,
        12,
        revision,
        actor,
        &proposal,
        &approval,
        "replace-1",
        preconditions(tick, revision, None),
    );
    assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
    let SimV2ReplyResultV1::InterventionApplied(applied) = v2_result(reply) else {
        panic!("expected applied result");
    };
    assert_eq!(
        applied.external_delta,
        ExternalConservationDeltaV1::default()
    );
    let InterventionOutcomeV1::ReplacedGenomeResetVm {
        cell_id,
        previous_genome,
        new_genome,
    } = &applied.outcome
    else {
        panic!("expected replacement outcome");
    };
    assert_eq!(*cell_id, first_cell);
    assert_eq!(previous_genome, &old_genome);
    assert_ne!(new_genome, &old_genome);

    let after = get_cell(&host, tick, revision + 1, 20, first_cell);
    assert_eq!(after.genome, *new_genome);
    assert_eq!(after.x_q16_16, before.x_q16_16);
    assert_eq!(after.y_q16_16, before.y_q16_16);
    assert_eq!(after.energy_q16_16, before.energy_q16_16);
    assert_eq!(after.age_ticks, before.age_ticks);
    let new_bytes = get_genome(&host, revision + 1, 21, new_genome.clone());
    assert_eq!(new_bytes.genome_bytes, replacement_bytes);
    // Old genome remains in history.
    let _old = get_genome(&host, revision + 1, 22, old_genome.clone());
    let summary = get_world_summary(&host, tick, revision + 1, 23);
    assert_eq!(summary.cell_count, 4);

    // Busy target: pending lifecycle state rejects ReplaceGenomeResetVm with
    // the typed extension error and leaves the world unchanged.
    let dir_busy = TempDir::new().unwrap();
    let repo_busy = WorldRepository::open(dir_busy.path()).unwrap();
    let mut busy_sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
    let cell = busy_sim.cells().iter().next().unwrap().id;
    busy_sim.cells.get_mut(cell).unwrap().lifecycle = LifecycleState::Replicating {
        started_tick: vitagene_core::Tick(0),
        genome_len_instructions: 4,
        duration_ticks: 2,
        elapsed_ticks: 0,
        reserved_b_raw: 0,
        reserved_m_raw: 0,
    };
    let busy_host =
        SimHost::spawn_with_repository(busy_sim, HOST_WORLD_ID, HOST_BRANCH_ID, 0, repo_busy)
            .unwrap();
    busy_host
        .grant_capability_for_actor(
            ActorId::new(actor).unwrap(),
            CAP_INTERVENTION_PROPOSE,
            1_000,
            Some(10),
        )
        .unwrap();
    let busy_cell_before = get_cell(&busy_host, 0, 0, 1, cell.raw());
    let busy_payload = ProposeInterventionV1 {
        preconditions: preconditions(0, 0, None),
        idempotency_key: IdempotencyKey::new("replace-busy").unwrap(),
        intervention: InterventionKindV1::ReplaceGenomeResetVm(ReplaceGenomeResetVmProposalV1 {
            cell_id: cell.raw(),
            expected_current_genome: busy_cell_before.genome,
            replacement_genome: genome_v1(replacement_asm).0,
            selection_origin: SelectionOriginV1::UserDirected,
        }),
    };
    let busy_reply = propose(&busy_host, 2, 0, actor, busy_payload);
    assert_eq!(busy_reply.status, SimStatus::Rejected, "{busy_reply:?}");
    assert_eq!(
        v2_error(busy_reply).code,
        SimV2ErrorCode::Extension(SimV2ExtensionCode::TargetBusyWithPendingLifecycle)
    );
    assert!(list_checkpoints(&busy_host, 0, 3).checkpoints.is_empty());
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BudgetCase {
    BelowBefore,
    BelowAfter,
    ExactAfter,
    PagedAfter,
}

#[test]
fn intervention_snapshot_budget_checks_the_before_checkpoint() {
    intervention_snapshot_budget(BudgetCase::BelowBefore);
}

#[test]
fn intervention_snapshot_budget_checks_the_larger_after_checkpoint() {
    intervention_snapshot_budget(BudgetCase::BelowAfter);
}

#[test]
fn intervention_snapshot_budget_allows_exact_cost_and_restore() {
    intervention_snapshot_budget(BudgetCase::ExactAfter);
}

#[test]
#[ignore = "large: both sides of a paged intervention and GC"]
fn paged_intervention_keeps_both_pinned_snapshots_after_gc() {
    intervention_snapshot_budget(BudgetCase::PagedAfter);
}

fn intervention_snapshot_budget(case: BudgetCase) {
    use crate::host::HostLimits;
    use vitagene_core::Fx;
    use vitagene_persistence::CommitRequest;
    use vitagene_protocol::sim::{RestoreCommandV1, SaveCommandV1, SimErrorCode};
    use vitagene_world::WorldConfig;

    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let side = if case == BudgetCase::PagedAfter {
        1024
    } else {
        8
    };
    let config = SimConfig {
        initial_cells: 1,
        world: WorldConfig::new(side, side, Fx::ONE),
        ..small_config()
    };
    let sim = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).unwrap();
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let root = repo
        .commit_snapshot_v2(
            &snapshot,
            CommitRequest::manual(HOST_BRANCH_ID, None, "intervention-budget-test")
                .with_pinned(true),
        )
        .unwrap();
    // One founder and one VM, no bonds, ancestors or instruction counters.
    // Injecting the same genome adds one cell and one VM, no new genome.
    let before = 4 * u64::from(side).pow(2) * 7
        + 2
        + (snapshot.genomes.entries[0].bytes.len() as u64).div_ceil(64);
    let after = before + 2;
    let budget = match case {
        BudgetCase::BelowBefore => before - 1,
        BudgetCase::BelowAfter => after - 1,
        BudgetCase::ExactAfter | BudgetCase::PagedAfter => after,
    };
    let host = SimHost::spawn_with_repository_and_limits(
        sim,
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        0,
        repo,
        HostLimits {
            save_restore_work_budget: budget,
            ..HostLimits::default()
        },
    )
    .unwrap();
    let actor = "intervention-budget";
    for cap in [CAP_INTERVENTION_PROPOSE, CAP_INTERVENTION_EXECUTE] {
        host.grant_capability_for_actor(ActorId::new(actor).unwrap(), cap, 1_000, Some(1))
            .unwrap();
    }
    let hash = host.state_hash().unwrap();
    let expected = preconditions(0, 0, Some(hash));
    let draft = inject_payload(
        expected.clone(),
        "inject-budget",
        genome_v1(G0_PHOTOTROPH_ASM).0,
        4096,
        65_536,
    );
    let SimV2ReplyResultV1::ProposalReceipt(receipt) =
        v2_result(propose(&host, 1, 0, actor, draft))
    else {
        panic!("expected receipt");
    };
    let proposal = receipt.proposal;
    let SimV2ReplyResultV1::Approval(approval) =
        v2_result(approve_trusted(&host, 2, 0, &proposal, None))
    else {
        panic!("expected approval");
    };
    let scope = format!("{QUOTA_SCOPE_ACTOR_PREFIX}{actor}");
    let consumed = || {
        host.get_quota_account(&scope, QUOTA_UNIT_REQUEST_COUNT)
            .unwrap()
            .consumed
    };
    let used = consumed();
    let reply = execute_reply(
        &host,
        3,
        0,
        actor,
        &proposal,
        &approval,
        "inject-budget",
        expected,
    );
    if let SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::InterventionApplied(applied)) = &reply.body
    {
        let rows = list_checkpoints(&host, reply.revision, 4);
        let applied_hash = host.state_hash().unwrap();
        let checkpoint_id = if case == BudgetCase::BelowBefore {
            applied.checkpoint_before
        } else {
            applied.checkpoint_after
        };
        let restore = host
            .request(v1_command(
                5,
                reply.revision,
                SimCommandV1::Restore(RestoreCommandV1 { checkpoint_id }),
            ))
            .unwrap();
        assert_eq!(
            restore.status,
            SimStatus::Completed,
            "Execute at budget {budget} left {} pinned checkpoints, then Restore returned {restore:?}",
            rows.checkpoints.iter().filter(|row| row.pinned).count()
        );
        assert!(
            matches!(case, BudgetCase::ExactAfter | BudgetCase::PagedAfter),
            "unexpected success at budget {budget}"
        );
        assert_eq!(rows.checkpoints.len(), 3);
        assert_ne!(applied_hash, hash);
        assert_eq!(host.state_hash().unwrap(), applied_hash);
        let original = host
            .request(SimRequestV1::command(
                6,
                SESSION,
                HOST_WORLD_ID,
                restore.branch_id,
                restore.world_epoch,
                restore.revision,
                SimCommandV1::Restore(RestoreCommandV1 {
                    checkpoint_id: applied.checkpoint_before,
                }),
            ))
            .unwrap();
        assert_eq!(original.status, SimStatus::Completed, "{original:?}");
        assert_eq!(host.state_hash().unwrap(), hash);
        if case == BudgetCase::PagedAfter {
            use vitagene_persistence::GcOptions;
            use vitagene_protocol::PAGED_SECTION_SCHEMA;
            drop(host);
            let repo = WorldRepository::open(dir.path()).unwrap();
            repo.gc(
                &GcOptions {
                    grace_period_secs: 0,
                    ..GcOptions::default()
                },
                false,
            )
            .unwrap();
            for (id, count) in [
                (applied.checkpoint_before, 1),
                (applied.checkpoint_after, 2),
            ] {
                assert!(
                    rows.checkpoints
                        .iter()
                        .any(|row| row.checkpoint_id == id && row.pinned)
                );
                let manifest = repo.load_manifest(id).unwrap();
                assert_eq!(
                    manifest
                        .sections
                        .iter()
                        .filter(|s| s.schema_version == PAGED_SECTION_SCHEMA)
                        .count(),
                    21
                );
                let saved = repo.load_checkpoint_v2(id).unwrap();
                assert_eq!(saved.cells.cells.len(), count);
                assert_eq!(saved.fields, snapshot.fields);
                assert!(
                    Simulation::from_snapshot_v2(&saved)
                        .unwrap()
                        .audit()
                        .balanced
                );
            }
        }
        return;
    }
    let (expected_work, phase) = match case {
        BudgetCase::BelowBefore => (before, "checkpoint-before"),
        BudgetCase::BelowAfter => (after, "checkpoint-after"),
        BudgetCase::ExactAfter | BudgetCase::PagedAfter => {
            panic!("exact cost must succeed: {reply:?}")
        }
    };
    assert_eq!(reply.status, SimStatus::Rejected, "{reply:?}");
    assert_eq!(reply.revision, 0);
    let error = v2_error(reply);
    assert!(error.detail.contains(phase), "{error:?}");
    assert_eq!(
        error.code,
        SimV2ErrorCode::Core(SimErrorCode::QuotaExceeded)
    );
    assert!(
        error
            .detail
            .contains(&format!("{expected_work} > {budget}")),
        "{error:?}"
    );
    assert_eq!(host.state_hash().unwrap(), hash);
    assert_eq!(get_world_summary(&host, 0, 0, 6).cell_count, 1);
    let rows = list_checkpoints(&host, 0, 7);
    assert_eq!(rows.checkpoints.len(), 1);
    assert_eq!(rows.checkpoints[0].checkpoint_id, root);
    assert!(rows.checkpoints[0].pinned);
    assert_eq!(
        host.get_proposal(proposal.proposal_id).unwrap().state,
        ProposalState::Open
    );
    assert_eq!(
        host.get_approval(approval.approval_id).unwrap().state,
        ApprovalState::Active
    );
    assert!(
        host.get_idempotency(&IdempotencyKey::new("inject-budget").unwrap())
            .unwrap()
            .is_none()
    );
    assert!(
        host.query_provenance(ProvenanceFilter::default())
            .unwrap()
            .is_empty()
    );
    assert_eq!(consumed(), used);
    let repo = WorldRepository::open(dir.path()).unwrap();
    assert_eq!(repo.branch_head(HOST_BRANCH_ID).unwrap(), Some(root));
    assert_eq!(repo.load_checkpoint_v2(root).unwrap(), snapshot);
    if case == BudgetCase::BelowAfter {
        // The live world still fits. Round-trip a fresh save to inspect its
        // actual replay log and RNG state, which the UI summary cannot show.
        let save = host
            .request(v1_command(
                8,
                0,
                SimCommandV1::Save(SaveCommandV1 {
                    reason: CheckpointReason::Manual,
                    label: None,
                    pin: true,
                }),
            ))
            .unwrap();
        assert_eq!(save.status, SimStatus::Accepted, "{save:?}");
        let rows = list_checkpoints(&host, 0, 9);
        assert_eq!(rows.checkpoints.len(), 2);
        let id = repo.branch_head(HOST_BRANCH_ID).unwrap().unwrap();
        assert_ne!(id, root);
        assert_eq!(repo.load_checkpoint_v2(id).unwrap(), snapshot);
    }
}

#[test]
fn execute_rejects_busy_target_after_proposal_without_checkpointing() {
    let (host, _dir) = new_host_with_repo();
    let actor = "agent-busy-exec";
    host.grant_capability_for_actor(
        ActorId::new(actor).unwrap(),
        CAP_INTERVENTION_PROPOSE,
        1_000,
        Some(10),
    )
    .unwrap();
    host.grant_capability_for_actor(
        ActorId::new(actor).unwrap(),
        CAP_INTERVENTION_EXECUTE,
        1_000,
        Some(10),
    )
    .unwrap();
    let first_cell = 1u64;
    let before = get_cell(&host, 0, 0, 1, first_cell);
    let old_genome = before.genome.clone();
    let replacement_asm = "GENE Replaced\n    LOAD R0, #9\n    SILENCE Replaced\nEND\n";
    let payload = ProposeInterventionV1 {
        preconditions: preconditions(0, 0, None),
        idempotency_key: IdempotencyKey::new("replace-busy-exec").unwrap(),
        intervention: InterventionKindV1::ReplaceGenomeResetVm(ReplaceGenomeResetVmProposalV1 {
            cell_id: first_cell,
            expected_current_genome: old_genome.clone(),
            replacement_genome: genome_v1(replacement_asm).0,
            selection_origin: SelectionOriginV1::UserDirected,
        }),
    };
    let reply = propose(&host, 2, 0, actor, payload);
    assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
    let SimV2ReplyResultV1::ProposalReceipt(receipt) = v2_result(reply) else {
        panic!("expected proposal receipt");
    };
    let proposal = receipt.proposal;
    let reply = approve_trusted(&host, 3, 0, &proposal, None);
    let SimV2ReplyResultV1::Approval(approval) = v2_result(reply) else {
        panic!("expected approval");
    };
    let (tick, rev) = step_host(&host, 0, 4, 4);
    assert_eq!((tick, rev), (4, 4));
    let reply = execute_reply(
        &host,
        5,
        rev,
        actor,
        &proposal,
        &approval,
        "replace-busy-exec",
        preconditions(tick, rev, None),
    );
    assert_eq!(reply.status, SimStatus::Rejected, "{reply:?}");
    assert_eq!(
        v2_error(reply).code,
        SimV2ErrorCode::Extension(SimV2ExtensionCode::TargetBusyWithPendingLifecycle)
    );
    assert!(list_checkpoints(&host, rev, 6).checkpoints.is_empty());
    assert_eq!(
        host.get_proposal(proposal.proposal_id).unwrap().state,
        ProposalState::Open
    );
    assert_eq!(
        host.get_approval(approval.approval_id).unwrap().state,
        ApprovalState::Active
    );
    let cell = get_cell(&host, tick, rev, 7, first_cell);
    assert_eq!(cell.genome, old_genome);
}

#[test]
fn edit_environment_light_and_matter_pulse_flow_and_unsupported_ops() {
    let (host, _dir) = new_host_with_repo();
    let actor = "agent-env";
    host.grant_capability_for_actor(
        ActorId::new(actor).unwrap(),
        CAP_INTERVENTION_PROPOSE,
        1_000,
        Some(10),
    )
    .unwrap();
    host.grant_capability_for_actor(
        ActorId::new(actor).unwrap(),
        CAP_INTERVENTION_EXECUTE,
        1_000,
        Some(10),
    )
    .unwrap();
    let env_payload = ProposeInterventionV1 {
        preconditions: preconditions(0, 0, None),
        idempotency_key: IdempotencyKey::new("env-1").unwrap(),
        intervention: InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
            operations: vec![EnvironmentOperationV1::SetLightChunk {
                field_id: 1,
                layer: 0,
                chunk_x: 0,
                chunk_y: 0,
                target_q16_16: 12_345,
            }],
            declared_external_delta: ExternalConservationDeltaV1::new(0, 0),
            audit_label: "light-target".to_owned(),
            selection_origin: SelectionOriginV1::ScenarioDirected,
        }),
    };
    let reply = propose(&host, 1, 0, actor, env_payload);
    assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
    let SimV2ReplyResultV1::ProposalReceipt(receipt) = v2_result(reply) else {
        panic!("expected proposal receipt");
    };
    let proposal = receipt.proposal;
    let reply = approve_trusted(&host, 2, 0, &proposal, None);
    let SimV2ReplyResultV1::Approval(approval) = v2_result(reply) else {
        panic!("expected approval");
    };
    let reply = execute_reply(
        &host,
        3,
        0,
        actor,
        &proposal,
        &approval,
        "env-1",
        preconditions(0, 0, None),
    );
    assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
    let SimV2ReplyResultV1::InterventionApplied(applied) = v2_result(reply) else {
        panic!("expected applied result");
    };
    let InterventionOutcomeV1::EditedEnvironment {
        operation_count,
        audit_label,
    } = &applied.outcome
    else {
        panic!("expected environment outcome");
    };
    assert_eq!(*operation_count, 1);
    assert_eq!(audit_label, "light-target");
    let rows = host
        .query_provenance(ProvenanceFilter {
            proposal_id: Some(proposal.proposal_id),
            ..ProvenanceFilter::default()
        })
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].record.selection_origin,
        SelectionOriginV1::ScenarioDirected
    );

    // Unsupported layer/field => typed EnvironmentOperationUnsupported.
    let bad = ProposeInterventionV1 {
        preconditions: preconditions(0, 1, None),
        idempotency_key: IdempotencyKey::new("env-bad").unwrap(),
        intervention: InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
            operations: vec![EnvironmentOperationV1::SetLightChunk {
                field_id: 1,
                layer: 2,
                chunk_x: 0,
                chunk_y: 0,
                target_q16_16: 1,
            }],
            declared_external_delta: ExternalConservationDeltaV1::default(),
            audit_label: "unsupported-layer".to_owned(),
            selection_origin: SelectionOriginV1::UserDirected,
        }),
    };
    let bad_reply = propose(&host, 4, 1, actor, bad);
    assert_eq!(bad_reply.status, SimStatus::Rejected, "{bad_reply:?}");
    assert_eq!(
        v2_error(bad_reply).code,
        SimV2ErrorCode::Extension(SimV2ExtensionCode::EnvironmentOperationUnsupported)
    );
}

#[test]
fn policy_quota_revocation_and_expiry_paths_are_typed_and_non_mutating() {
    // Policy denied (no grant).
    let (host, _dir) = new_host_with_repo();
    let actor = "agent-policy";
    let (genome, _) = genome_v1(G0_PHOTOTROPH_ASM);
    let draft = inject_payload(
        preconditions(0, 0, None),
        "policy-key",
        genome.clone(),
        4096,
        65_536,
    );
    let denied = propose(&host, 1, 0, actor, draft.clone());
    assert_eq!(denied.status, SimStatus::Rejected, "{denied:?}");
    assert_eq!(
        v2_error(denied).code,
        SimV2ErrorCode::Core(vitagene_protocol::sim::SimErrorCode::InvalidState)
    );
    assert!(
        host.list_proposals(HOST_WORLD_ID, HOST_BRANCH_ID)
            .unwrap()
            .is_empty()
    );

    // Grant propose only: propose + approve succeed, execute denied.
    host.grant_capability_for_actor(
        ActorId::new(actor).unwrap(),
        CAP_INTERVENTION_PROPOSE,
        1_000,
        Some(2),
    )
    .unwrap();
    let reply = propose(&host, 2, 0, actor, draft);
    let SimV2ReplyResultV1::ProposalReceipt(receipt) = v2_result(reply) else {
        panic!("expected proposal receipt");
    };
    let proposal = receipt.proposal;
    let reply = approve_trusted(&host, 3, 0, &proposal, None);
    let SimV2ReplyResultV1::Approval(approval) = v2_result(reply) else {
        panic!("expected approval");
    };
    let denied_exec = execute_reply(
        &host,
        4,
        0,
        actor,
        &proposal,
        &approval,
        "policy-key",
        preconditions(0, 0, None),
    );
    assert_eq!(denied_exec.status, SimStatus::Rejected, "{denied_exec:?}");
    assert_eq!(
        v2_error(denied_exec).code,
        SimV2ErrorCode::Core(vitagene_protocol::sim::SimErrorCode::InvalidState)
    );
    assert_eq!(
        host.get_proposal(proposal.proposal_id).unwrap().state,
        ProposalState::Open
    );
    assert_eq!(
        host.get_approval(approval.approval_id).unwrap().state,
        ApprovalState::Active
    );
    assert!(list_checkpoints(&host, 0, 5).checkpoints.is_empty());
    // Grant execute now succeeds.
    host.grant_capability_for_actor(
        ActorId::new(actor).unwrap(),
        CAP_INTERVENTION_EXECUTE,
        1_000,
        Some(2),
    )
    .unwrap();
    let ok = execute_reply(
        &host,
        6,
        0,
        actor,
        &proposal,
        &approval,
        "policy-key",
        preconditions(0, 0, None),
    );
    assert_eq!(ok.status, SimStatus::Applied, "{ok:?}");

    // Quota hard limit rejects execute without consuming approval.
    let (host2, _dir2) = new_host_with_repo();
    let actor2 = "quota-agent";
    host2
        .grant_capability_for_actor(
            ActorId::new(actor2).unwrap(),
            CAP_INTERVENTION_PROPOSE,
            1_000,
            Some(10),
        )
        .unwrap();
    host2
        .grant_capability_for_actor(
            ActorId::new(actor2).unwrap(),
            CAP_INTERVENTION_EXECUTE,
            1_000,
            Some(10),
        )
        .unwrap();
    host2
        .set_quota_limits(
            &format!("{QUOTA_SCOPE_ACTOR_PREFIX}{actor2}"),
            QUOTA_UNIT_REQUEST_COUNT,
            None,
            Some(1),
        )
        .unwrap();
    let reply = propose(
        &host2,
        10,
        0,
        actor2,
        inject_payload(
            preconditions(0, 0, None),
            "quota-key",
            genome.clone(),
            4096,
            65_536,
        ),
    );
    assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
    let SimV2ReplyResultV1::ProposalReceipt(receipt) = v2_result(reply) else {
        panic!("expected proposal receipt");
    };
    let proposal2 = receipt.proposal;
    let reply = approve_trusted(&host2, 11, 0, &proposal2, None);
    let SimV2ReplyResultV1::Approval(approval2) = v2_result(reply) else {
        panic!("expected approval");
    };
    let quota_reply = execute_reply(
        &host2,
        12,
        0,
        actor2,
        &proposal2,
        &approval2,
        "quota-key",
        preconditions(0, 0, None),
    );
    assert_eq!(quota_reply.status, SimStatus::Rejected, "{quota_reply:?}");
    assert_eq!(
        v2_error(quota_reply).code,
        SimV2ErrorCode::Core(vitagene_protocol::sim::SimErrorCode::QuotaExceeded)
    );
    assert_eq!(
        host2.get_approval(approval2.approval_id).unwrap().state,
        ApprovalState::Active
    );
    assert_eq!(
        host2.get_proposal(proposal2.proposal_id).unwrap().state,
        ProposalState::Open
    );
    assert!(list_checkpoints(&host2, 0, 13).checkpoints.is_empty());
    host2
        .set_quota_limits(
            &format!("{QUOTA_SCOPE_ACTOR_PREFIX}{actor2}"),
            QUOTA_UNIT_REQUEST_COUNT,
            None,
            Some(3),
        )
        .unwrap();
    let ok2 = execute_reply(
        &host2,
        14,
        0,
        actor2,
        &proposal2,
        &approval2,
        "quota-key",
        preconditions(0, 0, None),
    );
    assert_eq!(ok2.status, SimStatus::Applied, "{ok2:?}");

    // Revocation: revoked proposal cannot be approved; revoked approval cannot execute.
    let (host3, _dir3) = new_host_with_repo();
    host3
        .grant_capability_for_actor(
            ActorId::new(actor).unwrap(),
            CAP_INTERVENTION_PROPOSE,
            1_000,
            Some(10),
        )
        .unwrap();
    host3
        .grant_capability_for_actor(
            ActorId::new(actor).unwrap(),
            CAP_INTERVENTION_EXECUTE,
            1_000,
            Some(10),
        )
        .unwrap();
    let reply = propose(
        &host3,
        20,
        0,
        actor,
        inject_payload(
            preconditions(0, 0, None),
            "rev-key",
            genome.clone(),
            4096,
            65_536,
        ),
    );
    let SimV2ReplyResultV1::ProposalReceipt(receipt) = v2_result(reply) else {
        panic!("expected proposal receipt");
    };
    let proposal3 = receipt.proposal;
    host3.revoke_proposal(proposal3.proposal_id).unwrap();
    let revoked_approve = approve_trusted(&host3, 21, 0, &proposal3, None);
    assert_eq!(revoked_approve.status, SimStatus::Rejected);
    assert!(list_checkpoints(&host3, 0, 22).checkpoints.is_empty());

    let reply = propose(
        &host3,
        23,
        0,
        actor,
        inject_payload(
            preconditions(0, 0, None),
            "rev-key-2",
            genome.clone(),
            4096,
            65_536,
        ),
    );
    let SimV2ReplyResultV1::ProposalReceipt(receipt) = v2_result(reply) else {
        panic!("expected proposal receipt");
    };
    let proposal4 = receipt.proposal;
    let reply = approve_trusted(&host3, 24, 0, &proposal4, None);
    let SimV2ReplyResultV1::Approval(approval4) = v2_result(reply) else {
        panic!("expected approval");
    };
    host3.revoke_approval(approval4.approval_id).unwrap();
    let revoked_exec = execute_reply(
        &host3,
        25,
        0,
        actor,
        &proposal4,
        &approval4,
        "rev-key-2",
        preconditions(0, 0, None),
    );
    assert_eq!(revoked_exec.status, SimStatus::Rejected, "{revoked_exec:?}");
    assert_eq!(
        v2_error(revoked_exec).code,
        SimV2ErrorCode::Extension(SimV2ExtensionCode::ApprovalInvalid)
    );
    assert!(list_checkpoints(&host3, 0, 26).checkpoints.is_empty());

    // Approval expiry: expired approval rejected without consuming proposal/world;
    // a fresh approval later can execute the same proposal at a new tick/revision.
    let (host4, _dir4) = new_host_with_repo();
    host4
        .grant_capability_for_actor(
            ActorId::new(actor).unwrap(),
            CAP_INTERVENTION_PROPOSE,
            1_000,
            Some(10),
        )
        .unwrap();
    host4
        .grant_capability_for_actor(
            ActorId::new(actor).unwrap(),
            CAP_INTERVENTION_EXECUTE,
            1_000,
            Some(10),
        )
        .unwrap();
    let reply = propose(
        &host4,
        30,
        0,
        actor,
        inject_payload(
            preconditions(0, 0, None),
            "expiry-key",
            genome,
            4096,
            65_536,
        ),
    );
    let SimV2ReplyResultV1::ProposalReceipt(receipt) = v2_result(reply) else {
        panic!("expected proposal receipt");
    };
    let proposal5 = receipt.proposal;
    let reply = approve_trusted(&host4, 31, 0, &proposal5, Some(2));
    let SimV2ReplyResultV1::Approval(approval5) = v2_result(reply) else {
        panic!("expected approval");
    };
    let (tick, rev) = step_host(&host4, 0, 32, 2);
    assert_eq!((tick, rev), (2, 2));
    let expired = execute_reply(
        &host4,
        33,
        rev,
        actor,
        &proposal5,
        &approval5,
        "expiry-key",
        preconditions(tick, rev, None),
    );
    assert_eq!(expired.status, SimStatus::Rejected, "{expired:?}");
    assert_eq!(
        v2_error(expired).code,
        SimV2ErrorCode::Extension(SimV2ExtensionCode::ApprovalExpired)
    );
    assert_eq!(
        host4.get_proposal(proposal5.proposal_id).unwrap().state,
        ProposalState::Open
    );
    assert!(list_checkpoints(&host4, rev, 34).checkpoints.is_empty());
    let reply = approve_trusted(&host4, 35, rev, &proposal5, None);
    let SimV2ReplyResultV1::Approval(approval5b) = v2_result(reply) else {
        panic!("expected fresh approval");
    };
    let ok = execute_reply(
        &host4,
        36,
        rev,
        actor,
        &proposal5,
        &approval5b,
        "expiry-key",
        preconditions(tick, rev, None),
    );
    assert_eq!(ok.status, SimStatus::Applied, "{ok:?}");
    assert_eq!(ok.revision, rev + 1);
    // Single-use: a second execute with a new idempotency key is rejected.
    let reuse = execute_reply(
        &host4,
        37,
        rev + 1,
        actor,
        &proposal5,
        &approval5b,
        "expiry-key-2",
        preconditions(tick, rev + 1, None),
    );
    assert_eq!(reuse.status, SimStatus::Rejected, "{reuse:?}");
    assert_eq!(
        v2_error(reuse).code,
        SimV2ErrorCode::Extension(SimV2ExtensionCode::ApprovalAlreadyUsed)
    );
    assert_eq!(list_checkpoints(&host4, rev + 1, 38).checkpoints.len(), 2);
}

#[test]
fn invalid_genome_and_isa_incompatible_are_rejected_without_side_effects() {
    let (host, _dir) = new_host_with_repo();
    let actor = "agent-invalid";
    host.grant_capability_for_actor(
        ActorId::new(actor).unwrap(),
        CAP_INTERVENTION_PROPOSE,
        1_000,
        Some(10),
    )
    .unwrap();
    let invalid = ProposeInterventionV1 {
        preconditions: preconditions(0, 0, None),
        idempotency_key: IdempotencyKey::new("bad-genome").unwrap(),
        intervention: InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
            genome: GenomeV1::new(u32::from(ISA_VERSION), vec![1, 2, 3, 4]),
            placement: SpawnPlacementV1 {
                x_q16_16: 0,
                y_q16_16: 0,
                orientation_q16_16: 0,
            },
            initial_matter_raw: 4096,
            initial_energy_raw: 65_536,
            selection_origin: SelectionOriginV1::UserDirected,
        }),
    };
    let reply = propose(&host, 1, 0, actor, invalid);
    assert_eq!(reply.status, SimStatus::Rejected, "{reply:?}");
    assert_eq!(
        v2_error(reply).code,
        SimV2ErrorCode::Core(vitagene_protocol::sim::SimErrorCode::InvalidGenome)
    );
    let (genome, _) = genome_v1(G0_PHOTOTROPH_ASM);
    let wrong_isa = ProposeInterventionV1 {
        preconditions: preconditions(0, 0, None),
        idempotency_key: IdempotencyKey::new("bad-isa").unwrap(),
        intervention: InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
            genome: GenomeV1::new(u32::from(ISA_VERSION) + 1, genome.genome_bytes),
            placement: SpawnPlacementV1 {
                x_q16_16: 0,
                y_q16_16: 0,
                orientation_q16_16: 0,
            },
            initial_matter_raw: 4096,
            initial_energy_raw: 65_536,
            selection_origin: SelectionOriginV1::UserDirected,
        }),
    };
    let reply = propose(&host, 2, 0, actor, wrong_isa);
    assert_eq!(reply.status, SimStatus::Rejected, "{reply:?}");
    assert_eq!(
        v2_error(reply).code,
        SimV2ErrorCode::Extension(SimV2ExtensionCode::GenomeIsaIncompatible)
    );
    assert!(
        host.list_proposals(HOST_WORLD_ID, HOST_BRANCH_ID)
            .unwrap()
            .is_empty()
    );
    assert!(list_checkpoints(&host, 0, 3).checkpoints.is_empty());
    assert_eq!(get_world_summary(&host, 0, 0, 4).cell_count, 4);
}

#[test]
fn envelope_preconditions_and_request_id_conflicts_are_typed() {
    let (host, _dir) = new_host_with_repo();
    let actor = "agent-envelope";
    host.grant_capability_for_actor(
        ActorId::new(actor).unwrap(),
        CAP_INTERVENTION_PROPOSE,
        1_000,
        Some(10),
    )
    .unwrap();
    let (genome, _) = genome_v1(G0_PHOTOTROPH_ASM);
    let draft = inject_payload(preconditions(0, 0, None), "env-key", genome, 4096, 65_536);

    // Wrong protocol version.
    let mut bad = v2_request(
        1,
        0,
        actor,
        SimV2RequestPayloadV1::Propose(Box::new(draft.clone())),
    );
    bad.protocol_major = 9;
    let reply = host.request_v2(bad).unwrap();
    assert_eq!(reply.status, SimStatus::Rejected, "{reply:?}");
    assert_eq!(
        v2_error(reply).code,
        SimV2ErrorCode::Core(vitagene_protocol::sim::SimErrorCode::UnsupportedVersion)
    );

    // Wrong world / stale branch / tick mismatch / revision mismatch.
    let mut wrong_world_draft = draft.clone();
    wrong_world_draft.preconditions.world_id = WorldId::from_bytes([9; 16]);
    let mut bad = v2_request(
        2,
        0,
        actor,
        SimV2RequestPayloadV1::Propose(Box::new(wrong_world_draft)),
    );
    bad.world_id = WorldId::from_bytes([9; 16]);
    let reply = host.request_v2(bad).unwrap();
    assert_eq!(
        v2_error(reply).code,
        SimV2ErrorCode::Core(vitagene_protocol::sim::SimErrorCode::NotFound)
    );

    let mut wrong_branch_draft = draft.clone();
    wrong_branch_draft.preconditions.branch_id = BranchId::from_bytes([9; 16]);
    let mut bad = v2_request(
        3,
        0,
        actor,
        SimV2RequestPayloadV1::Propose(Box::new(wrong_branch_draft)),
    );
    bad.branch_id = BranchId::from_bytes([9; 16]);
    let reply = host.request_v2(bad).unwrap();
    assert_eq!(
        v2_error(reply).code,
        SimV2ErrorCode::Core(vitagene_protocol::sim::SimErrorCode::StaleEpoch)
    );

    let mut wrong_pre = draft.clone();
    wrong_pre.preconditions.expected_tick = 99;
    let reply = propose(&host, 4, 0, actor, wrong_pre);
    assert_eq!(
        v2_error(reply).code,
        SimV2ErrorCode::Core(vitagene_protocol::sim::SimErrorCode::StaleSnapshot)
    );
    let mut wrong_rev = draft.clone();
    wrong_rev.preconditions.expected_revision = 99;
    let reply = propose(&host, 5, 0, actor, wrong_rev);
    assert_eq!(
        v2_error(reply).code,
        SimV2ErrorCode::Core(vitagene_protocol::sim::SimErrorCode::RevisionConflict)
    );

    // Valid propose, then same session+request_id with different payload.
    let ok = propose(&host, 6, 0, actor, draft.clone());
    assert_eq!(ok.status, SimStatus::Applied, "{ok:?}");
    let mut conflicting = draft;
    conflicting.idempotency_key = IdempotencyKey::new("env-key-different").unwrap();
    let reply = propose(&host, 6, 0, actor, conflicting);
    assert_eq!(reply.status, SimStatus::Rejected, "{reply:?}");
    assert_eq!(
        v2_error(reply).code,
        SimV2ErrorCode::Core(vitagene_protocol::sim::SimErrorCode::RequestIdConflict)
    );
}

#[test]
fn checkpoints_provenance_replay_and_determinism_across_hosts() {
    fn run_inject(dir: &TempDir) -> (Digest, Digest, Vec<u8>) {
        let repo = WorldRepository::open(dir.path()).unwrap();
        let sim = Simulation::from_asm(small_config(), G0_PHOTOTROPH_ASM).unwrap();
        let host =
            SimHost::spawn_with_repository(sim, HOST_WORLD_ID, HOST_BRANCH_ID, 0, repo).unwrap();
        let actor = "determinism-agent";
        host.grant_capability_for_actor(
            ActorId::new(actor).unwrap(),
            CAP_INTERVENTION_PROPOSE,
            1_000,
            Some(10),
        )
        .unwrap();
        host.grant_capability_for_actor(
            ActorId::new(actor).unwrap(),
            CAP_INTERVENTION_EXECUTE,
            1_000,
            Some(10),
        )
        .unwrap();
        let (genome, _) = genome_v1(G0_PHOTOTROPH_ASM);
        let reply = propose(
            &host,
            1,
            0,
            actor,
            inject_payload(preconditions(0, 0, None), "det-key", genome, 4096, 65_536),
        );
        let SimV2ReplyResultV1::ProposalReceipt(receipt) = v2_result(reply) else {
            panic!("expected proposal receipt");
        };
        let proposal = receipt.proposal;
        let reply = approve_trusted(&host, 2, 0, &proposal, None);
        let SimV2ReplyResultV1::Approval(approval) = v2_result(reply) else {
            panic!("expected approval");
        };
        let reply = execute_reply(
            &host,
            3,
            0,
            actor,
            &proposal,
            &approval,
            "det-key",
            preconditions(0, 0, None),
        );
        assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
        let SimV2ReplyResultV1::InterventionApplied(applied) = v2_result(reply) else {
            panic!("expected applied");
        };
        let before_id = applied.checkpoint_before;
        let after_id = applied.checkpoint_after;
        let provenance = host
            .query_provenance(ProvenanceFilter {
                proposal_id: Some(proposal.proposal_id),
                ..ProvenanceFilter::default()
            })
            .unwrap();
        assert_eq!(provenance.len(), 1);
        let _ = host.get_provenance(provenance[0].id).unwrap();
        drop(host);
        let repo = WorldRepository::open(dir.path()).unwrap();
        let before_manifest = repo.load_manifest(before_id).unwrap();
        let after_manifest = repo.load_manifest(after_id).unwrap();
        assert_eq!(
            before_manifest.reasons,
            vec![CheckpointReason::UserIntervention]
        );
        assert_eq!(
            after_manifest.reasons,
            vec![CheckpointReason::UserIntervention]
        );
        let before_snapshot = repo.load_checkpoint_v2(before_id).unwrap();
        let before_sim_hash = before_snapshot.scheduler.sim_state_hash;
        assert_ne!(before_manifest.state_hash, after_manifest.state_hash);
        assert_eq!(
            repo.catalog()
                .checkpoint_row(before_id)
                .unwrap()
                .unwrap()
                .status,
            CheckpointStatus::Committed
        );
        assert_eq!(
            repo.catalog()
                .checkpoint_row(after_id)
                .unwrap()
                .unwrap()
                .status,
            CheckpointStatus::Committed
        );
        // No manifest section is provenance; provenance stays in the sidecar.
        assert!(
            after_manifest
                .sections
                .iter()
                .all(|section| section.kind <= 14)
        );
        // The applied canonical intervention is journaled without actor/approval metadata.
        let snapshot = repo.load_checkpoint_v2(after_id).unwrap();
        let journal = snapshot
            .replay
            .sealed_segments
            .iter()
            .flat_map(|segment| segment.records.iter())
            .chain(snapshot.replay.active_records.iter())
            .find(|record| record.payload.starts_with(b"VGV2INT1"))
            .expect("applied intervention journal record");
        assert!(
            !journal
                .payload
                .windows("determinism-agent".len())
                .any(|window| window == b"determinism-agent")
        );
        // The explicit ledger is captured even before the first VM tick.
        assert_eq!(
            snapshot
                .scheduler
                .long_state
                .as_ref()
                .unwrap()
                .external_matter_input_raw,
            4096
        );
        let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
        assert_eq!(restored.audit().external_matter_input_raw, 4096);
        assert!(restored.audit().balanced);
        assert_eq!(
            Digest::from_bytes(restored.state_hash()),
            snapshot.scheduler.sim_state_hash
        );
        assert!(repo.verify(true).unwrap().is_ok());
        (
            before_sim_hash,
            snapshot.scheduler.sim_state_hash,
            journal.payload.clone(),
        )
    }

    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let (before_a, after_a, payload_a) = run_inject(&dir_a);
    let (before_b, after_b, payload_b) = run_inject(&dir_b);
    assert_eq!(before_a, before_b);
    assert_eq!(after_a, after_b);
    assert_eq!(payload_a, payload_b);
}

#[test]
fn ruleset_three_revives_all_occurrences_when_replacement_or_injection_returns_an_extinct_program()
{
    use vitagene_lineage::LineageFate;
    let first = "GENE First\n HALT\nEND\n";
    let other = "GENE Other\n HALT\nEND\n";
    for ruleset in [crate::Ruleset::Ecology, crate::Ruleset::EcologyV3] {
        for inject in [false, true] {
            let cfg = SimConfig {
                initial_cells: 1,
                ruleset,
                ..small_config()
            };
            let mut sim = Simulation::from_asm(cfg, first).unwrap();
            let id = sim.cells().iter().next().unwrap().id;
            let original = sim.cells().get(id).unwrap().genome;
            let replace = |sim: &Simulation, source| {
                InterventionKindV1::ReplaceGenomeResetVm(ReplaceGenomeResetVmProposalV1 {
                    cell_id: id.raw(),
                    expected_current_genome: crate::intervention::genome_ref_for_id(
                        sim,
                        sim.cells().get(id).unwrap().genome,
                    )
                    .unwrap(),
                    replacement_genome: genome_v1(source).0,
                    selection_origin: SelectionOriginV1::UserDirected,
                })
            };
            sim.apply_intervention(&replace(&sim, other)).unwrap();
            assert_eq!(sim.lineage().fate_of(original), Some(LineageFate::Extinct));
            let reintroduce = if inject {
                InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
                    genome: genome_v1(first).0,
                    placement: SpawnPlacementV1 {
                        x_q16_16: 5 * 65_536,
                        y_q16_16: 6 * 65_536,
                        orientation_q16_16: 0,
                    },
                    initial_matter_raw: 4096,
                    initial_energy_raw: 65_536,
                    selection_origin: SelectionOriginV1::UserDirected,
                })
            } else {
                replace(&sim, first)
            };
            sim.apply_intervention(&reintroduce).unwrap();
            let records = sim.lineage().records_for_genome(original);
            assert_eq!(records.len(), 2);
            assert_eq!(
                records[0].fate,
                if ruleset == crate::Ruleset::EcologyV3 {
                    LineageFate::Extant
                } else {
                    LineageFate::Extinct
                }
            );
            assert_eq!(records[1].fate, LineageFate::Extant);
            assert!(sim.audit().balanced);
            let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
            let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
            assert_eq!(restored.state_hash(), sim.state_hash());
            assert_eq!(restored.lineage(), sim.lineage());
        }
    }
}

#[test]
fn direct_simulation_interventions_close_conservation_and_reset_vm_without_live_edits() {
    let config = small_config();
    let mut sim = Simulation::from_asm(config.clone(), G0_PHOTOTROPH_ASM).unwrap();
    assert!(sim.audit().balanced);

    let (genome, _) = genome_v1(G0_PHOTOTROPH_ASM);
    let inject = InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
        genome: genome.clone(),
        placement: SpawnPlacementV1 {
            x_q16_16: 5 * 65_536,
            y_q16_16: 6 * 65_536,
            orientation_q16_16: 0,
        },
        initial_matter_raw: 4096,
        initial_energy_raw: 65_536,
        selection_origin: SelectionOriginV1::UserDirected,
    });
    let applied = sim.apply_intervention(&inject).unwrap();
    assert_eq!(
        applied.external_delta,
        ExternalConservationDeltaV1::new(4096, 65_536)
    );
    assert!(sim.audit().balanced);
    assert_eq!(sim.audit().external_matter_input_raw, 4096);
    assert_eq!(sim.external_energy_input_raw(), 65_536);
    assert_eq!(sim.cells().len(), 5);
    let AppliedInterventionOutcome::InjectedGenome { .. } = applied.outcome else {
        panic!("expected inject outcome");
    };
    let hash_after_inject = sim.state_hash();
    // Snapshot roundtrip reconstructs external-matter ledger from replay journal.
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).unwrap();
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), hash_after_inject);
    assert_eq!(restored.audit(), sim.audit());

    // Replacement resets VM state and preserves external delta zero.
    let cell_id = sim.cells().iter().next().unwrap().id;
    let old_genome = sim.cells().get(cell_id).unwrap().genome;
    let old_energy = sim.cells().get(cell_id).unwrap().energy_raw;
    let vm_before = sim.vm_states.get_mut(&cell_id).unwrap();
    vm_before.set_register(0, 12_345);
    vm_before.ip = 7;
    vm_before.faults = 3;
    let replacement_asm = "GENE Replaced\n    LOAD R0, #9\n    SILENCE Replaced\nEND\n";
    let (replacement, _) = genome_v1(replacement_asm);
    let old_ref = crate::intervention::genome_ref_for_id(&sim, old_genome).unwrap();
    let replace = InterventionKindV1::ReplaceGenomeResetVm(ReplaceGenomeResetVmProposalV1 {
        cell_id: cell_id.raw(),
        expected_current_genome: old_ref,
        replacement_genome: replacement,
        selection_origin: SelectionOriginV1::UserDirected,
    });
    let applied = sim.apply_intervention(&replace).unwrap();
    assert_eq!(
        applied.external_delta,
        ExternalConservationDeltaV1::default()
    );
    assert!(sim.audit().balanced);
    let new_genome_id = sim.cells().get(cell_id).unwrap().genome;
    assert_ne!(new_genome_id, old_genome);
    assert_eq!(sim.cells().get(cell_id).unwrap().energy_raw, old_energy);
    let vm_after = sim.vm_states.get(&cell_id).unwrap();
    assert!(vm_after.registers.iter().all(|value| *value == 0));
    assert_eq!(vm_after.ip, 0);
    assert_eq!(vm_after.faults, 0);

    // Busy target rejection uses typed error and leaves state untouched.
    let busy_hash = sim.state_hash();
    {
        let cell = sim.cells.get_mut(cell_id).unwrap();
        cell.lifecycle = LifecycleState::Replicating {
            started_tick: vitagene_core::Tick(1),
            genome_len_instructions: 4,
            duration_ticks: 2,
            elapsed_ticks: 0,
            reserved_b_raw: 0,
            reserved_m_raw: 0,
        };
    }
    let busy_hash2 = sim.state_hash();
    let new_ref = crate::intervention::genome_ref_for_id(&sim, new_genome_id).unwrap();
    let busy = InterventionKindV1::ReplaceGenomeResetVm(ReplaceGenomeResetVmProposalV1 {
        cell_id: cell_id.raw(),
        expected_current_genome: new_ref,
        replacement_genome: genome.clone(),
        selection_origin: SelectionOriginV1::UserDirected,
    });
    assert!(matches!(
        sim.apply_intervention(&busy),
        Err(InterventionError::TargetBusyWithPendingLifecycle { .. })
    ));
    assert_eq!(sim.state_hash(), busy_hash2);
    assert_ne!(busy_hash, busy_hash2);

    // EditEnvironment matter pulse on Nutrients (potential 0) closes audit.
    let chunk_cells = 256u64;
    let delta: i64 = 65_536;
    let declared_matter = delta * chunk_cells as i64;
    let edit = InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
        operations: vec![EnvironmentOperationV1::ApplyMatterPulse {
            field_id: 2,
            layer: 0,
            chunk_x: 0,
            chunk_y: 0,
            delta_q16_16: delta,
        }],
        declared_external_delta: ExternalConservationDeltaV1::new(declared_matter, 0),
        audit_label: "nutrients-pulse".to_owned(),
        selection_origin: SelectionOriginV1::UserDirected,
    });
    let before_nutrients = sim
        .world()
        .get_field(vitagene_world::FieldChannel::Nutrients, 0, 0);
    let before_ext_matter = sim.audit().external_matter_input_raw;
    let applied = sim.apply_intervention(&edit).unwrap();
    assert_eq!(
        applied.external_delta,
        ExternalConservationDeltaV1::new(declared_matter, 0)
    );
    assert!(sim.audit().balanced);
    assert_eq!(
        sim.audit().external_matter_input_raw,
        before_ext_matter + declared_matter
    );
    let after_nutrients = sim
        .world()
        .get_field(vitagene_world::FieldChannel::Nutrients, 0, 0);
    assert_eq!(
        after_nutrients.raw() as i64 - before_nutrients.raw() as i64,
        delta
    );
    // Declared matter mismatch is rejected.
    let bad_edit = InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
        operations: vec![EnvironmentOperationV1::ApplyMatterPulse {
            field_id: 2,
            layer: 0,
            chunk_x: 0,
            chunk_y: 0,
            delta_q16_16: delta,
        }],
        declared_external_delta: ExternalConservationDeltaV1::new(1, 0),
        audit_label: "bad-decl".to_owned(),
        selection_origin: SelectionOriginV1::UserDirected,
    });
    assert!(matches!(
        sim.apply_intervention(&bad_edit),
        Err(InterventionError::InvalidEnvironment(_))
    ));

    // ISA-incompatible and invalid genomes.
    let bad_isa = InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
        genome: GenomeV1::new(u32::from(ISA_VERSION) + 1, genome.genome_bytes.clone()),
        placement: SpawnPlacementV1 {
            x_q16_16: 0,
            y_q16_16: 0,
            orientation_q16_16: 0,
        },
        initial_matter_raw: 4096,
        initial_energy_raw: 65_536,
        selection_origin: SelectionOriginV1::UserDirected,
    });
    assert!(matches!(
        sim.apply_intervention(&bad_isa),
        Err(InterventionError::GenomeIsaIncompatible { .. })
    ));
    let bad_genome = InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
        genome: GenomeV1::new(u32::from(ISA_VERSION), vec![9, 9, 9]),
        placement: SpawnPlacementV1 {
            x_q16_16: 0,
            y_q16_16: 0,
            orientation_q16_16: 0,
        },
        initial_matter_raw: 4096,
        initial_energy_raw: 65_536,
        selection_origin: SelectionOriginV1::UserDirected,
    });
    assert!(matches!(
        sim.apply_intervention(&bad_genome),
        Err(InterventionError::InvalidGenome(_))
    ));
}

#[test]
fn sidecar_proposal_payload_roundtrips_and_policy_query_helpers_work() {
    let (host, _dir) = new_host_with_repo();
    let actor = ActorId::new("payload-agent").unwrap();
    host.grant_capability_for_actor(actor.clone(), CAP_INTERVENTION_PROPOSE, 500, Some(1))
        .unwrap();
    let (genome, _) = genome_v1(G0_PHOTOTROPH_ASM);
    let reply = propose(
        &host,
        1,
        0,
        actor.as_str(),
        inject_payload(
            preconditions(0, 0, None),
            "payload-key",
            genome,
            4096,
            65_536,
        ),
    );
    assert_eq!(reply.status, SimStatus::Applied, "{reply:?}");
    let SimV2ReplyResultV1::ProposalReceipt(receipt) = v2_result(reply) else {
        panic!("expected proposal receipt");
    };
    let proposal = receipt.proposal;
    let stored = host.get_proposal(proposal.proposal_id).unwrap();
    assert_eq!(stored.content_hash, proposal.content_hash);
    let loaded = host.get_proposal_payload(proposal.proposal_id).unwrap();
    assert_eq!(loaded, proposal);
    let grants = host
        .list_capabilities(PolicyGrantQuery {
            actor_id: Some(actor),
            ..PolicyGrantQuery::default()
        })
        .unwrap();
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].uses, 1);
    // Second propose with exhausted grant denied.
    let denied = propose(
        &host,
        2,
        0,
        "payload-agent",
        inject_payload(
            preconditions(0, 0, None),
            "payload-key-2",
            genome_v1(G0_PHOTOTROPH_ASM).0,
            4096,
            65_536,
        ),
    );
    assert_eq!(denied.status, SimStatus::Rejected, "{denied:?}");
    let _ = v2_error(denied);
}

#[path = "host_v2_publication_tests.rs"]
mod publication;
