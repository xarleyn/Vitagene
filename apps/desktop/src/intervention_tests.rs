//! VIT-65 desktop interventions panel + VIT-70 real apply transport tests:
//! real SimHost/WorldRepository through SimBridge, pure state transitions,
//! error/revocation/expiry/idempotency paths, UI flow, keyboard/focus, i18n.

use super::*;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use gpui::{Keystroke, Modifiers, TestApp, TestAppWindow};
use vitagene_persistence::{ApprovalState, PolicyGrantQuery, ProposalState, ProvenanceFilter};
use vitagene_protocol::sim::{
    CellDetailsV1, CheckpointListV1, GenomeResultV1, GetWorldSummaryQueryV1, SimErrorCode,
    SimQueryV1, SimReplyResultV1, SimState, SnapshotRefV1, WorldSummaryV1,
};
use vitagene_protocol::sim_v2::{
    ActorId, ApprovalId, ApprovalReferenceV1, ApprovalV1, ApproveProposalV1,
    EditEnvironmentProposalV1, EnvironmentOperationV1, ExternalConservationDeltaV1, IdempotencyKey,
    InjectGenomeProposalV1, InterventionAppliedV1, InterventionExecuteV1, InterventionKindV1,
    InterventionOutcomeV1, InterventionProposalV1, PreconditionsV1, ProposalId, ProposalReceiptV1,
    ProposeInterventionV1, ReplaceGenomeResetVmProposalV1, SelectionOriginV1, SimV2ErrorCode,
    SimV2ErrorV1, SimV2ExtensionCode, SimV2ReplyBodyV1, SimV2ReplyResultV1, SimV2RequestPayloadV1,
    SpawnPlacementV1,
};
use vitagene_protocol::{BranchId, CheckpointId, Digest, GenomeV1, WorldId};
use vitagene_scheduler::{
    CAP_INTERVENTION_EXECUTE, CAP_INTERVENTION_EXECUTE_INJECT_GENOME, CAP_INTERVENTION_PROPOSE,
    HOST_BRANCH_ID, HOST_WORLD_ID, QUOTA_SCOPE_ACTOR_PREFIX, QUOTA_UNIT_REQUEST_COUNT,
};

use crate::genome_lab::{
    ApplyBlock, ApplyTargetChoice, ApplyWorldContext, ApprovalUiStatus, GenomeLabState,
    SelectedCellContext, TRUSTED_UI_ACTOR,
};
use crate::genome_lab_ui::apply_block_from_v2_error;
use crate::i18n::{Language, catalog_parity_report, tr};
use crate::interventions::{
    CAPABILITY_CHOICES, GRANT_TTL_TICKS, InterventionBlock, InterventionField, InterventionFocus,
    InterventionKindChoice, LOCAL_ACTOR_ID,
};
use crate::sim_bridge::{BridgeCommand, BridgeConfig, SimBridge, V2BridgeError, V2BridgeResult};

const VALID_ASM: &str = "GENE Main\n    SENSE NUTRIENTS -> R0\n    THRUST R0\n    HALT\nEND\n";
const REPLACEMENT_ASM: &str = "GENE Replaced\n    LOAD R0, #9\n    SILENCE Replaced\nEND\n";

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "vitagene-intervention-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp dir");
        Self { path }
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn wait_until(mut predicate: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if predicate() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(3));
    }
}

fn wait_v2_reply(bridge: &SimBridge, request_id: u128) -> Result<V2BridgeResult, V2BridgeError> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        for reply in bridge.take_v2_results() {
            if reply.request_id == request_id {
                return reply.result;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for v2 reply {request_id}"
        );
        thread::sleep(Duration::from_millis(3));
    }
}

fn wait_query_reply(
    bridge: &SimBridge,
    request_id: u128,
) -> Result<SimReplyResultV1, vitagene_protocol::sim::SimErrorV1> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        for reply in bridge.take_query_results() {
            if reply.request_id == request_id {
                return reply.result;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for query reply {request_id}"
        );
        thread::sleep(Duration::from_millis(3));
    }
}

fn open_repo_bridge(tag: &str) -> (SimBridge, TestDir) {
    let dir = TestDir::new(tag);
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .expect("spawn repo bridge");
    wait_until(
        || {
            let status = bridge.status();
            status.world_id.is_some()
                && status.branch_id == Some(HOST_BRANCH_ID)
                && status.subscription.is_some()
        },
        "initial frame context",
    );
    (bridge, dir)
}

fn wait_revision(bridge: &SimBridge, min_revision: u64) -> (u64, u64) {
    wait_until(
        || {
            let status = bridge.status();
            status.revision >= min_revision && !status.pending_any()
        },
        "bridge revision update",
    );
    let status = bridge.status();
    (status.tick, status.revision)
}

fn preconditions_from_status(bridge: &SimBridge) -> PreconditionsV1 {
    let status = bridge.status();
    PreconditionsV1 {
        world_id: status.world_id.unwrap_or(HOST_WORLD_ID),
        branch_id: status.branch_id.unwrap_or(HOST_BRANCH_ID),
        world_epoch: status.world_epoch.unwrap_or(0),
        expected_tick: status.tick,
        expected_revision: status.revision,
        expected_state_hash: None,
    }
}

fn genome_v1(asm: &str) -> (GenomeV1, Vec<u8>) {
    let assembled = vitagene_genome_lab::assemble(asm).expect("assembly");
    (
        GenomeV1::new(assembled.isa_version, assembled.bytes.clone()),
        assembled.bytes,
    )
}

fn grant(bridge: &SimBridge, actor: &ActorId, capability: &str) {
    let request_id = bridge
        .v2_grant_capability_for_actor(actor.clone(), capability, 100_000, None)
        .expect("grant queued");
    match wait_v2_reply(bridge, request_id) {
        Ok(V2BridgeResult::Grant(grant)) => assert!(grant.state.as_str() == "active"),
        Ok(other) => panic!("unexpected grant reply {other:?}"),
        Err(error) => panic!("grant failed: {error:?}"),
    }
}

fn propose(
    bridge: &SimBridge,
    actor: &ActorId,
    payload: ProposeInterventionV1,
) -> Result<InterventionProposalV1, V2BridgeError> {
    let request_id = bridge
        .v2_request(
            actor.clone(),
            SimV2RequestPayloadV1::Propose(Box::new(payload)),
        )
        .expect("propose queued");
    match wait_v2_reply(bridge, request_id)? {
        V2BridgeResult::Host(reply) => match reply.body {
            SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::ProposalReceipt(receipt)) => {
                Ok(receipt.proposal)
            }
            other => panic!("unexpected propose body {other:?}"),
        },
        other => panic!("unexpected propose result {other:?}"),
    }
}

fn approve_trusted(
    bridge: &SimBridge,
    proposal: &InterventionProposalV1,
    expires_at_tick: Option<u64>,
) -> Result<ApprovalV1, V2BridgeError> {
    let request = ApproveProposalV1 {
        proposal_id: proposal.proposal_id,
        content_hash: proposal.content_hash,
        approver: ActorId::new(TRUSTED_UI_ACTOR).unwrap(),
        requested_expires_at_tick: expires_at_tick,
    };
    let request_id = bridge
        .v2_trusted_approve(request)
        .expect("trusted approve queued");
    match wait_v2_reply(bridge, request_id)? {
        V2BridgeResult::Host(reply) => match reply.body {
            SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::Approval(approval)) => Ok(*approval),
            other => panic!("unexpected approve body {other:?}"),
        },
        other => panic!("unexpected approve result {other:?}"),
    }
}

fn execute_request(
    proposal: &InterventionProposalV1,
    approval: &ApprovalV1,
    expected: PreconditionsV1,
    key: &str,
) -> InterventionExecuteV1 {
    InterventionExecuteV1 {
        proposal_id: proposal.proposal_id,
        content_hash: proposal.content_hash,
        approval: ApprovalReferenceV1 {
            approval_id: approval.approval_id,
            proposal_id: proposal.proposal_id,
            content_hash: proposal.content_hash,
        },
        idempotency_key: IdempotencyKey::new(key).unwrap(),
        expected,
    }
}

fn execute(
    bridge: &SimBridge,
    actor: &ActorId,
    request: InterventionExecuteV1,
) -> Result<InterventionAppliedV1, V2BridgeError> {
    let request_id = bridge
        .v2_request(
            actor.clone(),
            SimV2RequestPayloadV1::Execute(Box::new(request)),
        )
        .expect("execute queued");
    match wait_v2_reply(bridge, request_id)? {
        V2BridgeResult::Host(reply) => match reply.body {
            SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::InterventionApplied(applied)) => {
                Ok(*applied)
            }
            other => panic!("unexpected execute body {other:?}"),
        },
        other => panic!("unexpected execute result {other:?}"),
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

fn snapshot_from_status(bridge: &SimBridge) -> SnapshotRefV1 {
    let status = bridge.status();
    SnapshotRefV1 {
        world_epoch: status.world_epoch.unwrap_or(0),
        branch_id: status.branch_id.unwrap_or(HOST_BRANCH_ID),
        tick: status.tick,
        revision: status.revision,
        snapshot_token: None,
    }
}

fn world_summary(bridge: &SimBridge) -> WorldSummaryV1 {
    let request_id = bridge
        .query(SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
            snapshot: snapshot_from_status(bridge),
        }))
        .expect("summary query queued");
    match wait_query_reply(bridge, request_id).expect("summary reply") {
        SimReplyResultV1::WorldSummary(summary) => summary,
        other => panic!("unexpected summary reply {other:?}"),
    }
}

fn list_checkpoints(bridge: &SimBridge) -> CheckpointListV1 {
    let request_id = bridge
        .get_checkpoints(snapshot_from_status(bridge).branch_id, 32, None)
        .expect("checkpoints query queued");
    match wait_query_reply(bridge, request_id).expect("checkpoints reply") {
        SimReplyResultV1::Checkpoints(list) => list,
        other => panic!("unexpected checkpoints reply {other:?}"),
    }
}

fn get_cell(bridge: &SimBridge, snapshot: SnapshotRefV1, cell_id: u64) -> CellDetailsV1 {
    let request_id = bridge.get_cell(snapshot, cell_id).expect("GetCell queued");
    match wait_query_reply(bridge, request_id).expect("GetCell reply") {
        SimReplyResultV1::Cell(details) => details,
        other => panic!("unexpected GetCell reply {other:?}"),
    }
}

fn get_genome(bridge: &SimBridge, genome: vitagene_protocol::sim::GenomeRefV1) -> GenomeResultV1 {
    let request_id = bridge.get_genome(genome).expect("GetGenome queued");
    match wait_query_reply(bridge, request_id).expect("GetGenome reply") {
        SimReplyResultV1::Genome(result) => result,
        other => panic!("unexpected GetGenome reply {other:?}"),
    }
}

fn list_proposals(bridge: &SimBridge) -> Vec<vitagene_persistence::StoredProposal> {
    let request_id = bridge.v2_list_proposals().expect("list proposals queued");
    match wait_v2_reply(bridge, request_id) {
        Ok(V2BridgeResult::Proposals(list)) => list,
        other => panic!("unexpected list proposals reply {other:?}"),
    }
}

fn get_proposal(bridge: &SimBridge, id: ProposalId) -> vitagene_persistence::StoredProposal {
    let request_id = bridge.v2_get_proposal(id).expect("get proposal queued");
    match wait_v2_reply(bridge, request_id) {
        Ok(V2BridgeResult::Proposal(meta)) => *meta,
        other => panic!("unexpected get proposal reply {other:?}"),
    }
}

fn get_approval(bridge: &SimBridge, id: ApprovalId) -> vitagene_persistence::StoredApproval {
    let request_id = bridge.v2_get_approval(id).expect("get approval queued");
    match wait_v2_reply(bridge, request_id) {
        Ok(V2BridgeResult::Approval(meta)) => *meta,
        other => panic!("unexpected get approval reply {other:?}"),
    }
}

fn query_provenance(
    bridge: &SimBridge,
    filter: ProvenanceFilter,
) -> Vec<vitagene_persistence::ProvenanceRecordRow> {
    let request_id = bridge
        .v2_query_provenance(filter)
        .expect("query provenance queued");
    match wait_v2_reply(bridge, request_id) {
        Ok(V2BridgeResult::Provenance(rows)) => rows,
        other => panic!("unexpected provenance reply {other:?}"),
    }
}

#[test]
fn bridge_inject_flow_policy_trusted_approval_idempotency_provenance_state_hash() {
    let (bridge, _dir) = open_repo_bridge("inject-flow");
    let actor = ActorId::new("agent-inject").unwrap();
    let (genome, _bytes) = genome_v1(VALID_ASM);
    let pre = preconditions_from_status(&bridge);
    let draft = inject_payload(pre.clone(), "inject-key-1", genome, 4096, 65_536);
    let before_summary = world_summary(&bridge);

    // Default-deny: propose fails with typed policy-denied core error.
    let denied = propose(&bridge, &actor, draft.clone()).unwrap_err();
    assert!(denied.is_policy_denied(), "{denied:?}");
    assert!(matches!(denied, V2BridgeError::V2(_)));
    assert!(list_proposals(&bridge).is_empty());

    // Grant propose/execute capabilities via local admin API.
    grant(&bridge, &actor, CAP_INTERVENTION_PROPOSE);
    grant(&bridge, &actor, CAP_INTERVENTION_EXECUTE);
    let caps = {
        let request_id = bridge
            .v2_list_capabilities(PolicyGrantQuery {
                actor_id: Some(actor.clone()),
                include_inactive: true,
                ..PolicyGrantQuery::default()
            })
            .unwrap();
        match wait_v2_reply(&bridge, request_id) {
            Ok(V2BridgeResult::Capabilities(caps)) => caps,
            other => panic!("unexpected caps reply {other:?}"),
        }
    };
    assert_eq!(caps.len(), 2);

    let quota_scope = format!("{QUOTA_SCOPE_ACTOR_PREFIX}{}", actor.as_str());
    let set_quota_id = bridge
        .v2_set_quota_limits(&quota_scope, QUOTA_UNIT_REQUEST_COUNT, None, Some(100))
        .unwrap();
    match wait_v2_reply(&bridge, set_quota_id) {
        Ok(V2BridgeResult::Quota(account)) => {
            assert_eq!(account.scope, quota_scope);
            assert_eq!(account.hard_limit, Some(100));
        }
        other => panic!("unexpected set quota reply {other:?}"),
    }

    let proposal = propose(&bridge, &actor, draft).expect("proposal");
    assert_eq!(proposal.preconditions, pre);
    let proposal_meta = get_proposal(&bridge, proposal.proposal_id);
    assert_eq!(proposal_meta.state, ProposalState::Open);
    assert!(proposal_meta.expires_at_tick > pre.expected_tick);
    let payload_id = bridge
        .v2_get_proposal_payload(proposal.proposal_id)
        .unwrap();
    match wait_v2_reply(&bridge, payload_id) {
        Ok(V2BridgeResult::ProposalPayload(payload)) => assert_eq!(*payload, proposal),
        other => panic!("unexpected proposal payload reply {other:?}"),
    }

    // Untrusted generic approve path returns ApprovalInvalid and leaves the proposal open.
    let untrusted_id = bridge
        .v2_request(
            actor.clone(),
            SimV2RequestPayloadV1::Approve(Box::new(ApproveProposalV1 {
                proposal_id: proposal.proposal_id,
                content_hash: proposal.content_hash,
                approver: ActorId::new(TRUSTED_UI_ACTOR).unwrap(),
                requested_expires_at_tick: None,
            })),
        )
        .unwrap();
    let untrusted = wait_v2_reply(&bridge, untrusted_id).unwrap_err();
    assert!(
        matches!(
            &untrusted,
            V2BridgeError::V2(error)
                if error.code == SimV2ErrorCode::Extension(SimV2ExtensionCode::ApprovalInvalid)
        ),
        "{untrusted:?}"
    );
    assert_eq!(
        get_proposal(&bridge, proposal.proposal_id).state,
        ProposalState::Open
    );

    // Generic BridgeCommand path cannot enqueue the trusted approval variant.
    let guard = bridge.command(BridgeCommand::V2TrustedApprove {
        request_id: 999,
        request: Box::new(ApproveProposalV1 {
            proposal_id: proposal.proposal_id,
            content_hash: proposal.content_hash,
            approver: ActorId::new(TRUSTED_UI_ACTOR).unwrap(),
            requested_expires_at_tick: None,
        }),
    });
    assert!(matches!(
        guard,
        Err(error) if error.code == SimErrorCode::InvalidArgument
    ));

    let approval = approve_trusted(&bridge, &proposal, None).expect("trusted approval");
    assert!(approval.single_use);
    assert!(approval.expires_at_tick > approval.issued_at_tick);
    assert_eq!(
        get_approval(&bridge, approval.approval_id).state,
        ApprovalState::Active
    );

    let request = execute_request(
        &proposal,
        &approval,
        pre.clone(),
        proposal.idempotency_key.as_str(),
    );
    let applied = execute(&bridge, &actor, request.clone()).expect("applied");
    assert!(!applied.counts_as_natural_mutation);
    assert_eq!(
        applied.external_delta,
        ExternalConservationDeltaV1::new(4096, 65_536)
    );
    assert_ne!(applied.checkpoint_before, applied.checkpoint_after);
    let InterventionOutcomeV1::InjectedGenome {
        cell_id,
        genome: genome_ref,
    } = &applied.outcome
    else {
        panic!("expected injected genome outcome");
    };
    let injected_cell = *cell_id;
    let (tick, revision) = wait_revision(&bridge, 1);
    let after_summary = world_summary(&bridge);
    assert_eq!(after_summary.cell_count, before_summary.cell_count + 1);
    let details = get_cell(
        &bridge,
        SnapshotRefV1 {
            world_epoch: 0,
            branch_id: HOST_BRANCH_ID,
            tick,
            revision,
            snapshot_token: None,
        },
        injected_cell,
    );
    assert_eq!(details.genome, *genome_ref);
    let _fetched = get_genome(&bridge, genome_ref.clone());

    // Provenance record links actor/proposal/approval and checkpoint refs exist.
    let rows = query_provenance(
        &bridge,
        ProvenanceFilter {
            world_id: Some(HOST_WORLD_ID),
            branch_id: Some(HOST_BRANCH_ID),
            proposal_id: Some(proposal.proposal_id),
            ..ProvenanceFilter::default()
        },
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].record.actor_id, actor);
    assert_eq!(rows[0].record.approval.approval_id, approval.approval_id);
    assert_eq!(
        rows[0].record.selection_origin,
        SelectionOriginV1::UserDirected
    );
    assert_eq!(rows[0].context.phase, "execute");
    let row_id = bridge.v2_get_provenance(rows[0].id).unwrap();
    match wait_v2_reply(&bridge, row_id) {
        Ok(V2BridgeResult::ProvenanceRow(row)) => assert_eq!(*row, rows[0]),
        other => panic!("unexpected provenance row reply {other:?}"),
    }
    let quota_id = bridge
        .v2_get_quota_account(&quota_scope, QUOTA_UNIT_REQUEST_COUNT)
        .unwrap();
    match wait_v2_reply(&bridge, quota_id) {
        Ok(V2BridgeResult::Quota(account)) => assert!(account.consumed >= 2),
        other => panic!("unexpected quota reply {other:?}"),
    }
    let checkpoints = list_checkpoints(&bridge);
    assert_eq!(checkpoints.checkpoints.len(), 2);
    let state_hash_before = checkpoints
        .checkpoints
        .iter()
        .find(|summary| summary.checkpoint_id == applied.checkpoint_after)
        .expect("checkpoint after")
        .state_hash;
    assert!(
        checkpoints
            .checkpoints
            .iter()
            .any(|summary| summary.checkpoint_id == applied.checkpoint_before)
    );

    // Read-only provenance query does not mutate state_hash/revision.
    let status_before = bridge.status();
    let rows_again = query_provenance(
        &bridge,
        ProvenanceFilter {
            world_id: Some(HOST_WORLD_ID),
            branch_id: Some(HOST_BRANCH_ID),
            ..ProvenanceFilter::default()
        },
    );
    assert_eq!(rows_again.len(), 1);
    let status_after = bridge.status();
    assert_eq!(status_before.revision, status_after.revision);
    assert_eq!(status_before.tick, status_after.tick);
    let checkpoints_again = list_checkpoints(&bridge);
    let state_hash_after = checkpoints_again
        .checkpoints
        .iter()
        .find(|summary| summary.checkpoint_id == applied.checkpoint_after)
        .expect("checkpoint after")
        .state_hash;
    assert_eq!(state_hash_before, state_hash_after);

    // Durable idempotency replay returns the cached applied result without re-applying.
    let replay = execute(&bridge, &actor, request.clone()).expect("idempotent replay");
    assert_eq!(replay, applied);
    assert_eq!(world_summary(&bridge).cell_count, after_summary.cell_count);
    assert_eq!(list_checkpoints(&bridge).checkpoints.len(), 2);
    assert_eq!(
        query_provenance(
            &bridge,
            ProvenanceFilter {
                proposal_id: Some(proposal.proposal_id),
                ..ProvenanceFilter::default()
            }
        )
        .len(),
        1
    );
    let idem_id = bridge
        .v2_get_idempotency(&proposal.idempotency_key)
        .unwrap();
    match wait_v2_reply(&bridge, idem_id) {
        Ok(V2BridgeResult::Idempotency(Some(record))) => {
            assert_eq!(record.proposal_id, Some(proposal.proposal_id));
            assert_eq!(record.approval_id, Some(approval.approval_id));
            assert_eq!(record.actor_id.as_ref(), Some(&actor));
        }
        other => panic!("unexpected idempotency reply {other:?}"),
    }

    // Same durable key with different content/binding -> IdempotencyConflict.
    let mut conflict = request.clone();
    let other_hash = Digest::from_bytes([0xAB; 32]);
    conflict.content_hash = other_hash;
    conflict.approval.content_hash = other_hash;
    let conflict_err = execute(&bridge, &actor, conflict).unwrap_err();
    assert!(
        conflict_err.is_extension(SimV2ExtensionCode::IdempotencyConflict),
        "{conflict_err:?}"
    );

    // Propose idempotency replay returns same proposal; content change conflicts.
    let replay_proposal = propose(
        &bridge,
        &actor,
        inject_payload(
            pre.clone(),
            "inject-key-1",
            genome_v1(VALID_ASM).0,
            4096,
            65_536,
        ),
    )
    .expect("propose replay");
    assert_eq!(replay_proposal, proposal);
    let conflict_propose =
        inject_payload(pre, "inject-key-1", genome_v1(VALID_ASM).0, 8192, 65_536);
    let conflict_propose_err = propose(&bridge, &actor, conflict_propose).unwrap_err();
    assert!(
        conflict_propose_err.is_extension(SimV2ExtensionCode::IdempotencyConflict),
        "{conflict_propose_err:?}"
    );

    // Approval/proposal consumed after first execution.
    assert_eq!(
        get_approval(&bridge, approval.approval_id).state,
        ApprovalState::Consumed
    );
    assert_eq!(
        get_proposal(&bridge, proposal.proposal_id).state,
        ProposalState::Consumed
    );

    // Single-use: fresh execute with same approval/proposal but new key is rejected.
    let mut second = execute_request(
        &proposal,
        &approval,
        pre_from_revision(tick, revision),
        "inject-key-2",
    );
    second.proposal_id = proposal.proposal_id;
    let single_use = execute(&bridge, &actor, second).unwrap_err();
    assert!(
        single_use.is_extension(SimV2ExtensionCode::ApprovalAlreadyUsed),
        "{single_use:?}"
    );

    // Capability revocation: revoke the propose grant and observe policy denial.
    let grant_id = caps
        .iter()
        .find(|grant| grant.grant.capability == CAP_INTERVENTION_PROPOSE)
        .expect("propose grant")
        .grant
        .grant_id
        .clone();
    let revoke_id = bridge.v2_revoke_capability(&grant_id).unwrap();
    assert!(matches!(
        wait_v2_reply(&bridge, revoke_id),
        Ok(V2BridgeResult::Ack)
    ));
    let denied_after_revoke = propose(
        &bridge,
        &actor,
        inject_payload(
            pre_from_revision(tick, revision),
            "inject-after-revoke",
            genome_v1(VALID_ASM).0,
            4096,
            65_536,
        ),
    )
    .unwrap_err();
    assert!(
        denied_after_revoke.is_policy_denied(),
        "{denied_after_revoke:?}"
    );
}

fn pre_from_revision(tick: u64, revision: u64) -> PreconditionsV1 {
    PreconditionsV1 {
        world_id: HOST_WORLD_ID,
        branch_id: HOST_BRANCH_ID,
        world_epoch: 0,
        expected_tick: tick,
        expected_revision: revision,
        expected_state_hash: None,
    }
}

#[test]
fn bridge_replace_edit_busy_revoke_expiry_and_unavailable_paths() {
    let (bridge, _dir) = open_repo_bridge("replace-edit");
    let actor = ActorId::new("agent-replace").unwrap();
    grant(&bridge, &actor, CAP_INTERVENTION_PROPOSE);
    grant(&bridge, &actor, CAP_INTERVENTION_EXECUTE);

    // ReplaceGenomeResetVm on a real existing cell.
    let (tick0, rev0) = (0u64, 0u64);
    let before = get_cell(
        &bridge,
        SnapshotRefV1 {
            world_epoch: 0,
            branch_id: HOST_BRANCH_ID,
            tick: tick0,
            revision: rev0,
            snapshot_token: None,
        },
        1,
    );
    let (replacement, replacement_bytes) = genome_v1(REPLACEMENT_ASM);
    let replace_pre = pre_from_revision(tick0, rev0);
    let replace_payload = ProposeInterventionV1 {
        preconditions: replace_pre.clone(),
        idempotency_key: IdempotencyKey::new("replace-1").unwrap(),
        intervention: InterventionKindV1::ReplaceGenomeResetVm(ReplaceGenomeResetVmProposalV1 {
            cell_id: 1,
            expected_current_genome: before.genome.clone(),
            replacement_genome: replacement,
            selection_origin: SelectionOriginV1::Mixed,
        }),
    };
    let replace_proposal = propose(&bridge, &actor, replace_payload).expect("replace proposal");
    let replace_approval = approve_trusted(&bridge, &replace_proposal, None).unwrap();
    let applied = execute(
        &bridge,
        &actor,
        execute_request(
            &replace_proposal,
            &replace_approval,
            replace_pre,
            "replace-1",
        ),
    )
    .expect("replace applied");
    let InterventionOutcomeV1::ReplacedGenomeResetVm {
        cell_id,
        previous_genome,
        new_genome,
    } = &applied.outcome
    else {
        panic!("expected replacement outcome");
    };
    assert_eq!(*cell_id, 1);
    assert_eq!(previous_genome, &before.genome);
    assert_eq!(
        applied.external_delta,
        ExternalConservationDeltaV1::default()
    );
    let (tick1, rev1) = wait_revision(&bridge, 1);
    let after = get_cell(
        &bridge,
        SnapshotRefV1 {
            world_epoch: 0,
            branch_id: HOST_BRANCH_ID,
            tick: tick1,
            revision: rev1,
            snapshot_token: None,
        },
        1,
    );
    assert_eq!(after.genome, *new_genome);
    assert_eq!(after.energy_q16_16, before.energy_q16_16);
    let fetched = get_genome(&bridge, new_genome.clone());
    assert_eq!(fetched.genome_bytes, replacement_bytes);

    // EditEnvironment SetLightChunk on the current revision.
    let edit_pre = pre_from_revision(tick1, rev1);
    let edit_payload = ProposeInterventionV1 {
        preconditions: edit_pre.clone(),
        idempotency_key: IdempotencyKey::new("env-1").unwrap(),
        intervention: InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
            operations: vec![EnvironmentOperationV1::SetLightChunk {
                field_id: 1,
                layer: 0,
                chunk_x: 0,
                chunk_y: 0,
                target_q16_16: 12_345,
            }],
            declared_external_delta: ExternalConservationDeltaV1::default(),
            audit_label: "light-target".to_owned(),
            selection_origin: SelectionOriginV1::ScenarioDirected,
        }),
    };
    let edit_proposal = propose(&bridge, &actor, edit_payload).expect("edit proposal");
    let edit_approval = approve_trusted(&bridge, &edit_proposal, None).unwrap();
    let edit_applied = execute(
        &bridge,
        &actor,
        execute_request(&edit_proposal, &edit_approval, edit_pre, "env-1"),
    )
    .expect("edit applied");
    assert!(matches!(
        edit_applied.outcome,
        InterventionOutcomeV1::EditedEnvironment {
            operation_count: 1,
            ..
        }
    ));
    let (tick2, rev2) = wait_revision(&bridge, 2);
    let rows = query_provenance(
        &bridge,
        ProvenanceFilter {
            world_id: Some(HOST_WORLD_ID),
            branch_id: Some(HOST_BRANCH_ID),
            ..ProvenanceFilter::default()
        },
    );
    assert_eq!(rows.len(), 2);

    // Busy host: execute while Running returns typed Core(Busy), no apply.
    let busy_pre = pre_from_revision(tick2, rev2);
    let busy_proposal = propose(
        &bridge,
        &actor,
        inject_payload(
            busy_pre.clone(),
            "busy-key",
            genome_v1(VALID_ASM).0,
            4096,
            65_536,
        ),
    )
    .expect("busy proposal");
    let busy_approval = approve_trusted(&bridge, &busy_proposal, None).unwrap();
    bridge.play().unwrap();
    wait_until(
        || bridge.status().state == SimState::Running,
        "host running",
    );
    let busy_request =
        execute_request(&busy_proposal, &busy_approval, busy_pre.clone(), "busy-key");
    let busy_error = execute(&bridge, &actor, busy_request).unwrap_err();
    assert!(busy_error.is_core(SimErrorCode::Busy), "{busy_error:?}");
    bridge.pause().unwrap();
    wait_until(
        || bridge.status().state == SimState::Paused,
        "host paused again",
    );
    assert_eq!(
        get_proposal(&bridge, busy_proposal.proposal_id).state,
        ProposalState::Open
    );

    // Revocation: revoked proposal cannot be approved; revoked approval cannot execute.
    let now_pre = preconditions_from_status(&bridge);
    let revoke_proposal = propose(
        &bridge,
        &actor,
        inject_payload(
            now_pre.clone(),
            "revoke-prop-key",
            genome_v1(VALID_ASM).0,
            4096,
            65_536,
        ),
    )
    .expect("revoke proposal");
    let revoke_id = bridge
        .v2_revoke_proposal(revoke_proposal.proposal_id)
        .unwrap();
    assert!(matches!(
        wait_v2_reply(&bridge, revoke_id),
        Ok(V2BridgeResult::Ack)
    ));
    assert_eq!(
        get_proposal(&bridge, revoke_proposal.proposal_id).state,
        ProposalState::Revoked
    );
    let revoked_approve = approve_trusted(&bridge, &revoke_proposal, None).unwrap_err();
    assert!(
        revoked_approve.is_core(SimErrorCode::InvalidState),
        "{revoked_approve:?}"
    );

    let now_pre = preconditions_from_status(&bridge);
    let revoke_approval_proposal = propose(
        &bridge,
        &actor,
        inject_payload(
            now_pre.clone(),
            "revoke-appr-key",
            genome_v1(VALID_ASM).0,
            4096,
            65_536,
        ),
    )
    .expect("revoke approval proposal");
    let revoke_approval = approve_trusted(&bridge, &revoke_approval_proposal, None).unwrap();
    let revoke_approval_id = bridge
        .v2_revoke_approval(revoke_approval.approval_id)
        .unwrap();
    assert!(matches!(
        wait_v2_reply(&bridge, revoke_approval_id),
        Ok(V2BridgeResult::Ack)
    ));
    let revoked_exec = execute(
        &bridge,
        &actor,
        execute_request(
            &revoke_approval_proposal,
            &revoke_approval,
            now_pre.clone(),
            "revoke-appr-key",
        ),
    )
    .unwrap_err();
    assert!(
        revoked_exec.is_extension(SimV2ExtensionCode::ApprovalInvalid),
        "{revoked_exec:?}"
    );

    // Approval expiry: issue approval expiring next tick, step, execute -> ApprovalExpired.
    let expiry_pre = preconditions_from_status(&bridge);
    let expiry_proposal = propose(
        &bridge,
        &actor,
        inject_payload(
            expiry_pre.clone(),
            "expiry-key",
            genome_v1(VALID_ASM).0,
            4096,
            65_536,
        ),
    )
    .expect("expiry proposal");
    let expiry_approval = approve_trusted(
        &bridge,
        &expiry_proposal,
        Some(expiry_pre.expected_tick + 1),
    )
    .unwrap();
    assert_eq!(
        expiry_approval.expires_at_tick,
        expiry_pre.expected_tick + 1
    );
    bridge.step(1).unwrap();
    let (tick3, rev3) = wait_revision(&bridge, expiry_pre.expected_revision + 1);
    let expired_exec = execute(
        &bridge,
        &actor,
        execute_request(
            &expiry_proposal,
            &expiry_approval,
            pre_from_revision(tick3, rev3),
            "expiry-key",
        ),
    )
    .unwrap_err();
    assert!(
        expired_exec.is_extension(SimV2ExtensionCode::ApprovalExpired),
        "{expired_exec:?}"
    );
    assert_eq!(
        get_proposal(&bridge, expiry_proposal.proposal_id).state,
        ProposalState::Open
    );

    // Unsupported environment layer is typed without mutating the world.
    let bad_pre = preconditions_from_status(&bridge);
    let bad_env = ProposeInterventionV1 {
        preconditions: bad_pre,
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
    let bad_err = propose(&bridge, &actor, bad_env).unwrap_err();
    assert!(
        bad_err.is_extension(SimV2ExtensionCode::EnvironmentOperationUnsupported),
        "{bad_err:?}"
    );

    // Demo bridge has no repository-backed v2 transport -> honest CheckpointUnavailable.
    let demo = SimBridge::spawn_demo(2);
    let list_id = demo.v2_list_proposals().unwrap();
    let list_err = wait_v2_reply(&demo, list_id).unwrap_err();
    assert!(
        list_err.is_core(SimErrorCode::CheckpointUnavailable),
        "{list_err:?}"
    );
    let demo_pre = PreconditionsV1 {
        world_id: WorldId::from_bytes([0x11; 16]),
        branch_id: BranchId::from_bytes([0x22; 16]),
        world_epoch: 0,
        expected_tick: 0,
        expected_revision: 0,
        expected_state_hash: None,
    };
    let demo_id = demo
        .v2_request(
            ActorId::new("demo-actor").unwrap(),
            SimV2RequestPayloadV1::Propose(Box::new(inject_payload(
                demo_pre,
                "demo-key",
                genome_v1(VALID_ASM).0,
                4096,
                65_536,
            ))),
        )
        .unwrap();
    let demo_err = wait_v2_reply(&demo, demo_id).unwrap_err();
    assert!(
        demo_err.is_core(SimErrorCode::CheckpointUnavailable),
        "{demo_err:?}"
    );
}

#[test]
fn genome_lab_apply_state_success_error_rollback_unavailable_expired_single_use() {
    let assembled = vitagene_genome_lab::assemble(VALID_ASM).unwrap();
    let reference = vitagene_protocol::sim::GenomeRefV1::new(
        assembled.isa_version,
        Digest::from_bytes(assembled.digest),
    );
    let mut state = GenomeLabState::new();
    state
        .load_genome(Some(reference.clone()), &assembled.bytes)
        .unwrap();
    state.validate().unwrap();
    let context = ApplyWorldContext {
        world_id: HOST_WORLD_ID,
        branch_id: HOST_BRANCH_ID,
        world_epoch: 0,
        expected_tick: 0,
        expected_revision: 0,
        expected_state_hash: None,
        current_tick: 0,
        selected_cell: Some(SelectedCellContext {
            cell_id: 1,
            genome: reference.clone(),
        }),
    };
    state.apply_open(context.clone()).unwrap();
    let propose = state.apply_prepare_propose().unwrap();

    // Policy denied from host maps to explicit PolicyDenied and leaves no proposal.
    let denied = apply_block_from_v2_error(V2BridgeError::V2(SimV2ErrorV1::core(
        SimErrorCode::InvalidState,
        false,
        "policy denied: actor has no capability grant",
    )));
    assert!(matches!(denied, ApplyBlock::PolicyDenied(_)));
    state.apply_propose_failed(denied);
    assert!(state.apply_state().proposal.is_none());
    assert_eq!(
        state
            .apply_state()
            .error
            .as_ref()
            .map(ApplyBlock::label_key),
        Some("lab.apply_block.policy_denied")
    );

    let proposal = propose
        .into_proposal(ProposalId::from_bytes([0x44; 16]))
        .unwrap();
    let receipt = ProposalReceiptV1 {
        proposal: proposal.clone(),
    };
    state.apply_receive_proposal(receipt).unwrap();
    state.apply_set_proposal_expiry(proposal.proposal_id, 50);

    let approve_request = state.apply_prepare_approval(None, 0).unwrap();
    let approval = ApprovalV1 {
        approval_id: ApprovalId::from_bytes([0x55; 16]),
        proposal_id: proposal.proposal_id,
        content_hash: proposal.content_hash,
        approver: approve_request.approver.clone(),
        issued_at_tick: 0,
        expires_at_tick: 5,
        single_use: true,
    };
    state.apply_receive_approval(approval.clone()).unwrap();
    assert_eq!(
        state.apply_state().approval_status(1),
        ApprovalUiStatus::Valid { expires_at_tick: 5 }
    );

    // Host busy/rollback: approval not consumed, world unchanged, retry allowed.
    let busy = apply_block_from_v2_error(V2BridgeError::V2(SimV2ErrorV1::core(
        SimErrorCode::Busy,
        true,
        "v2 interventions apply only at a committed boundary; pause the host first",
    )));
    assert!(matches!(busy, ApplyBlock::Busy(_)));
    state.apply_execute_failed(busy);
    assert!(!state.apply_state().approval_consumed);
    assert!(state.apply_state().applied.is_none());
    assert_eq!(
        state
            .apply_state()
            .error
            .as_ref()
            .map(ApplyBlock::label_key),
        Some("lab.apply_block.host_busy")
    );

    // Target busy / idempotency conflict / checkpoint unavailable mappings.
    assert!(matches!(
        apply_block_from_v2_error(V2BridgeError::V2(SimV2ErrorV1::extension(
            SimV2ExtensionCode::TargetBusyWithPendingLifecycle,
            false,
            "pending lifecycle",
        ))),
        ApplyBlock::TargetBusy(_)
    ));
    assert!(matches!(
        apply_block_from_v2_error(V2BridgeError::V2(SimV2ErrorV1::extension(
            SimV2ExtensionCode::IdempotencyConflict,
            false,
            "conflict",
        ))),
        ApplyBlock::IdempotencyConflict(_)
    ));
    assert!(matches!(
        apply_block_from_v2_error(V2BridgeError::Sim(SimErrorV1 {
            code: SimErrorCode::CheckpointUnavailable,
            retryable: false,
            detail: "no repository".to_owned(),
        })),
        ApplyBlock::HostError { .. }
    ));
    // Expired host approval mapping.
    assert_eq!(
        apply_block_from_v2_error(V2BridgeError::V2(SimV2ErrorV1::extension(
            SimV2ExtensionCode::ApprovalExpired,
            false,
            "expired",
        ))),
        ApplyBlock::ApprovalExpired
    );

    // Retry execute and receive real-applied acknowledgement.
    let execute = state.apply_begin_execute(1).unwrap();
    assert!(!state.apply_state().approval_consumed);
    assert_eq!(execute.proposal_id, proposal.proposal_id);
    let replacement = GenomeV1::new(1, assembled.bytes.clone());
    let new_ref = vitagene_protocol::sim::GenomeRefV1::from_genome(&replacement);
    let applied = InterventionAppliedV1 {
        proposal_id: proposal.proposal_id,
        approval_id: approval.approval_id,
        idempotency_key: proposal.idempotency_key.clone(),
        provenance_kind: vitagene_protocol::sim_v2::ProvenanceKindV1::ArtificialGenomeReplacement,
        selection_origin: SelectionOriginV1::UserDirected,
        external_delta: ExternalConservationDeltaV1::default(),
        outcome: InterventionOutcomeV1::ReplacedGenomeResetVm {
            cell_id: 1,
            previous_genome: reference.clone(),
            new_genome: new_ref,
        },
        checkpoint_before: CheckpointId::from_bytes([0x66; 32]),
        checkpoint_after: CheckpointId::from_bytes([0x77; 32]),
        counts_as_natural_mutation: false,
    };
    state.apply_receive_applied(applied.clone()).unwrap();
    assert!(state.apply_state().applied.is_some());
    assert!(!state.apply_state().applied_replayed);
    assert!(state.apply_state().approval_consumed);
    assert_eq!(
        state.apply_state().status_note_key,
        Some("lab.apply.applied")
    );
    assert_eq!(
        state.apply_state().approval_status(1),
        ApprovalUiStatus::Used
    );
    // Single-use guard blocks a fresh dispatch.
    assert_eq!(
        state.apply_begin_execute(1),
        Err(ApplyBlock::ApprovalAlreadyUsed)
    );
    // Idempotent replay of the same applied result is flagged honestly.
    state.apply_receive_applied(applied).unwrap();
    assert!(state.apply_state().applied_replayed);
    assert_eq!(
        state.apply_state().status_note_key,
        Some("lab.apply.applied_replayed")
    );

    // Expired approval blocks execution before transport.
    state.apply_open(context).unwrap();
    let second_propose = state.apply_prepare_propose().unwrap();
    let second_proposal = second_propose
        .into_proposal(ProposalId::from_bytes([0x88; 16]))
        .unwrap();
    state
        .apply_receive_proposal(ProposalReceiptV1 {
            proposal: second_proposal.clone(),
        })
        .unwrap();
    let second_approve_request = state.apply_prepare_approval(None, 0).unwrap();
    let expired_approval = ApprovalV1 {
        approval_id: ApprovalId::from_bytes([0x99; 16]),
        proposal_id: second_proposal.proposal_id,
        content_hash: second_proposal.content_hash,
        approver: second_approve_request.approver,
        issued_at_tick: 0,
        expires_at_tick: 2,
        single_use: true,
    };
    state.apply_receive_approval(expired_approval).unwrap();
    assert_eq!(
        state.apply_begin_execute(2),
        Err(ApplyBlock::ApprovalExpired)
    );
    assert!(!state.apply_state().approval_consumed);
}

#[test]
fn interventions_i18n_parity_and_palette_entry() {
    catalog_parity_report().expect("EN/RU parity");
    for choice in CAPABILITY_CHOICES {
        for language in Language::ALL {
            let text = tr(language, choice.label_key);
            assert!(!text.contains("missing:"), "{}", choice.label_key);
            assert!(!text.contains("EN fallback"), "{}", choice.label_key);
        }
    }
    for key in [
        "palette.action.open_interventions",
        "interventions.title",
        "interventions.rail",
        "interventions.default_deny",
        "interventions.preview_hash",
        "interventions.provenance",
        "interventions.block.no_context",
        "lab.apply_block.policy_denied",
        "lab.apply_block.host_busy",
        "lab.apply.applied_replayed",
    ] {
        for language in Language::ALL {
            let text = tr(language, key);
            assert!(!text.contains("missing:"), "{key} missing in {language:?}");
            assert!(!text.contains("EN fallback"), "{key} drifted in RU");
        }
    }
    for key in [
        InterventionBlock::NoContext,
        InterventionBlock::NoSelectedCell,
        InterventionBlock::NoValidatedGenome,
        InterventionBlock::NotReviewed,
        InterventionBlock::ApprovalExpired,
        InterventionBlock::ApprovalAlreadyUsed,
        InterventionBlock::NotDispatched,
    ] {
        for language in Language::ALL {
            assert!(!tr(language, key.label_key()).contains("missing:"));
        }
    }
    for kind in InterventionKindChoice::ALL {
        for language in Language::ALL {
            assert!(!tr(language, kind.label_key()).contains("missing:"));
        }
    }
    for status in [
        crate::interventions::CapabilityUiStatus::Active,
        crate::interventions::CapabilityUiStatus::Expired,
        crate::interventions::CapabilityUiStatus::Exhausted,
        crate::interventions::CapabilityUiStatus::Revoked,
        crate::interventions::CapabilityUiStatus::Missing,
    ] {
        for language in Language::ALL {
            assert!(!tr(language, status.label_key()).contains("missing:"));
        }
    }
    let entries = crate::command_palette::build_palette_entries(
        crate::command_palette::PaletteContext::new(SimState::Paused, true, false, true, false),
        &ui_session::PanelLayout::default(),
        Language::En,
    );
    assert!(entries.iter().any(|entry| {
        entry.action == Some(crate::command_palette::PaletteAction::OpenInterventions)
            && entry.is_executable()
            && entry.shortcut == Some("Ctrl+Shift+I")
    }));
}

#[test]
fn interventions_overlay_keyboard_focus_render_and_demo_unavailable() {
    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| {
        VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4))
    });
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();
    window.update(|view, window, cx| {
        view.interventions
            .select_kind(InterventionKindChoice::InjectGenome);
        view.interventions.set_field(InterventionField::InjectX, "");
        view.interventions.active_field = Some(InterventionField::InjectX);
        // Ctrl+Shift+I opens the panel via the global shortcut path.
        view.on_root_key_down(
            &KeyDownEvent {
                keystroke: Keystroke {
                    modifiers: Modifiers {
                        control: true,
                        shift: true,
                        ..Modifiers::none()
                    },
                    key: "i".to_owned(),
                    key_char: None,
                },
                is_held: false,
                prefer_character_input: false,
            },
            window,
            cx,
        );
        assert_eq!(view.ui.overlay, Overlay::Interventions);
        assert_eq!(view.interventions.focus, InterventionFocus::Draft);
        let field = view.interventions.active_field_or_first().unwrap();
        assert_eq!(field, InterventionField::InjectX);
        for ch in ['4', '2'] {
            view.interventions_handle_key(
                &KeyDownEvent {
                    keystroke: Keystroke {
                        modifiers: Modifiers::none(),
                        key: ch.to_string(),
                        key_char: Some(ch.to_string()),
                    },
                    is_held: false,
                    prefer_character_input: false,
                },
                cx,
            );
        }
        assert_eq!(
            view.interventions.draft.field(InterventionField::InjectX),
            "42"
        );
        // Tab cycles focus section; Down/Backspace operate on draft fields.
        view.interventions_handle_key(
            &KeyDownEvent {
                keystroke: Keystroke {
                    modifiers: Modifiers::none(),
                    key: "tab".to_owned(),
                    key_char: None,
                },
                is_held: false,
                prefer_character_input: false,
            },
            cx,
        );
        assert_eq!(view.interventions.focus, InterventionFocus::Flow);
        view.interventions.set_focus(InterventionFocus::Draft);
        view.interventions_handle_key(
            &KeyDownEvent {
                keystroke: Keystroke {
                    modifiers: Modifiers::none(),
                    key: "down".to_owned(),
                    key_char: None,
                },
                is_held: false,
                prefer_character_input: false,
            },
            cx,
        );
        assert_eq!(
            view.interventions.active_field,
            Some(InterventionField::InjectY)
        );
        // The demo source has no repository: refresh produces honest CheckpointUnavailable.
        view.interventions_refresh_capabilities_action(cx);
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let done = window.update(|view, _, _| {
            view.poll_bridge(Instant::now());
            view.interventions
                .error
                .as_ref()
                .is_some_and(|error| error.is_core(SimErrorCode::CheckpointUnavailable))
                && !view.interventions.has_pending_work()
        });
        if done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for demo unavailable"
        );
        thread::sleep(Duration::from_millis(4));
    }
    window.draw();
    // Palette action opens/closes the same overlay.
    window.update(|view, _, cx| {
        view.close_overlay(cx);
        assert_eq!(view.ui.overlay, Overlay::None);
        view.invoke_palette_action(crate::command_palette::PaletteAction::OpenInterventions, cx);
        assert_eq!(view.ui.overlay, Overlay::Interventions);
        view.close_overlay(cx);
    });
    drop(window);
    app.update(|cx| cx.shutdown());
}

fn open_desktop_with_bridge(bridge: SimBridge) -> (TestApp, TestAppWindow<VitageneDesktop>) {
    let mut app = TestApp::new();
    let mut window =
        app.open_window(|window, cx| VitageneDesktop::new_for_test(window, cx, bridge));
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();
    (app, window)
}

fn pump_desktop(
    window: &mut TestAppWindow<VitageneDesktop>,
    what: &str,
    mut done: impl FnMut(&VitageneDesktop) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let mut finished = false;
        window.update(|view, _, _| {
            view.poll_requested = false;
            view.poll_bridge(Instant::now());
            finished = done(view);
        });
        if finished {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(4));
    }
}

#[test]
fn interventions_panel_real_host_flow_policy_denied_grant_propose_approve_execute_replay() {
    let dir = TestDir::new("ui-panel");
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .expect("bridge spawns");
    let (mut app, mut window) = open_desktop_with_bridge(bridge);
    pump_desktop(&mut window, "initial frame", |view| {
        let status = view.bridge.status();
        status.subscription.is_some() && status.branch_id == Some(HOST_BRANCH_ID)
    });
    // Load and validate a Genome Lab draft so InjectGenome has a genome payload.
    window.update(|view, _, cx| {
        let assembled = vitagene_genome_lab::assemble(VALID_ASM).unwrap();
        let reference = vitagene_protocol::sim::GenomeRefV1::new(
            assembled.isa_version,
            Digest::from_bytes(assembled.digest),
        );
        view.genome_lab
            .load_genome(Some(reference), &assembled.bytes)
            .unwrap();
        view.genome_lab.validate().unwrap();
        view.open_interventions(cx);
        assert_eq!(view.ui.overlay, Overlay::Interventions);
    });
    pump_desktop(&mut window, "policy/proposals/provenance loaded", |view| {
        view.interventions.capabilities_loaded
            && view.interventions.proposals_loaded
            && view.interventions.provenance_loaded
    });
    window.update(|view, _, cx| {
        assert!(
            view.interventions
                .is_default_deny(view.interventions.current_tick())
        );
        view.interventions
            .select_kind(InterventionKindChoice::InjectGenome);
        view.interventions_prepare_action(cx);
        assert!(view.interventions.preview.is_some());
        assert!(view.interventions.block.is_none());
        view.interventions_propose_action(cx);
    });
    pump_desktop(&mut window, "policy-denied propose", |view| {
        view.interventions
            .error
            .as_ref()
            .is_some_and(V2BridgeError::is_policy_denied)
            && !view.interventions.has_pending_work()
    });
    window.update(|view, _, _| {
        assert!(view.interventions.proposal.is_none());
        assert!(view.interventions.applied.is_none());
    });

    // Explicit trusted-local-UI capability grants.
    window.update(|view, _, cx| {
        view.interventions.clear_error();
        view.interventions_grant_action(CAP_INTERVENTION_PROPOSE, cx);
    });
    pump_desktop(&mut window, "propose capability active", |view| {
        let tick = view.interventions.current_tick();
        view.interventions
            .has_capability(CAP_INTERVENTION_PROPOSE, tick)
            && !view.interventions.has_pending_work()
    });
    window.update(|view, _, cx| {
        view.interventions_grant_action(CAP_INTERVENTION_EXECUTE, cx);
    });
    pump_desktop(&mut window, "execute capability active", |view| {
        let tick = view.interventions.current_tick();
        view.interventions
            .has_capability(CAP_INTERVENTION_EXECUTE_INJECT_GENOME, tick)
            && !view.interventions.has_pending_work()
    });

    window.update(|view, _, cx| {
        view.interventions_propose_action(cx);
    });
    pump_desktop(&mut window, "proposal receipt + metadata", |view| {
        view.interventions.proposal.is_some()
            && view.interventions.proposal_meta.is_some()
            && !view.interventions.has_pending_work()
    });
    window.update(|view, _, _| {
        let proposal = view.interventions.proposal.as_ref().unwrap();
        assert_eq!(
            proposal.proposal_id,
            view.interventions
                .proposal_meta
                .as_ref()
                .unwrap()
                .proposal_id
        );
        assert!(
            view.interventions
                .proposal_meta
                .as_ref()
                .unwrap()
                .expires_at_tick
                > 0
        );
    });

    window.update(|view, _, cx| {
        view.interventions_approve_action(cx);
    });
    pump_desktop(&mut window, "trusted approval", |view| {
        view.interventions.approval.is_some()
            && view.interventions.approval_meta.is_some()
            && !view.interventions.has_pending_work()
    });
    window.update(|view, _, cx| {
        let approval = view.interventions.approval.as_ref().unwrap();
        assert!(approval.single_use);
        assert_eq!(approval.approver.as_str(), TRUSTED_UI_ACTOR);
        view.interventions_execute_action(cx);
    });
    pump_desktop(&mut window, "applied intervention", |view| {
        view.interventions.applied.is_some()
            && view.interventions.idempotency_record.is_some()
            && !view.interventions.provenance.is_empty()
            && !view.interventions.has_pending_work()
    });
    window.update(|view, _, _| {
        let applied = view.interventions.applied.as_ref().unwrap();
        assert!(!applied.counts_as_natural_mutation);
        assert_ne!(applied.checkpoint_before, applied.checkpoint_after);
        assert!(view.interventions.approval_consumed);
        assert_eq!(
            view.interventions.status_note_key,
            Some("interventions.applied")
        );
        assert!(view.interventions.proposals.iter().any(|proposal| {
            proposal.proposal_id == applied.proposal_id && proposal.state == ProposalState::Consumed
        }));
    });

    // Idempotent replay returns cached applied result (no second world apply).
    window.update(|view, _, cx| {
        view.interventions_replay_action(cx);
    });
    pump_desktop(&mut window, "idempotent replay", |view| {
        view.interventions.applied_replayed && !view.interventions.has_pending_work()
    });
    window.update(|view, _, _| {
        assert_eq!(
            view.interventions.status_note_key,
            Some("interventions.applied_replayed")
        );
    });

    // Revoke the local propose grant and verify the capability status updates.
    let grant_id = window.update(|view, _, _| {
        view.interventions
            .actor_grants()
            .into_iter()
            .find(|grant| {
                grant.grant.capability == CAP_INTERVENTION_PROPOSE
                    && grant.state.as_str() == "active"
            })
            .map(|grant| grant.grant.grant_id.clone())
            .expect("active propose grant")
    });
    window.update(|view, _, cx| {
        view.interventions_revoke_capability_action(grant_id, cx);
    });
    pump_desktop(&mut window, "capability revoked", |view| {
        let tick = view.interventions.current_tick();
        !view
            .interventions
            .has_capability(CAP_INTERVENTION_PROPOSE, tick)
            && !view.interventions.has_pending_work()
    });
    window.update(|view, _, _| {
        let tick = view.interventions.current_tick();
        assert_eq!(
            view.interventions
                .capability_status(CAP_INTERVENTION_PROPOSE, tick),
            crate::interventions::CapabilityUiStatus::Revoked
        );
    });
    window.draw();
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn genome_lab_apply_ui_real_host_policy_denied_then_success() {
    let dir = TestDir::new("ui-lab-apply");
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .expect("bridge spawns");
    let (mut app, mut window) = open_desktop_with_bridge(bridge);
    pump_desktop(&mut window, "initial frame", |view| {
        let status = view.bridge.status();
        status.subscription.is_some() && status.branch_id == Some(HOST_BRANCH_ID)
    });
    window.update(|view, _, cx| {
        let assembled = vitagene_genome_lab::assemble(VALID_ASM).unwrap();
        let reference = vitagene_protocol::sim::GenomeRefV1::new(
            assembled.isa_version,
            Digest::from_bytes(assembled.digest),
        );
        view.genome_lab
            .load_genome(Some(reference), &assembled.bytes)
            .unwrap();
        view.genome_lab.validate().unwrap();
        view.genome_lab
            .apply_set_target(ApplyTargetChoice::InjectFounder)
            .unwrap();
        let context = view.apply_world_context().expect("frame context");
        view.genome_lab.apply_open(context).unwrap();
        view.ui.open_overlay(Overlay::GenomeLab);
        view.genome_lab_apply_propose_action(cx);
        cx.notify();
    });
    // Policy is default-deny: the real host rejects and the dialog shows PolicyDenied.
    pump_desktop(&mut window, "lab propose policy denied", |view| {
        view.genome_lab.apply_state().error.is_some() && view.genome_lab_apply_pending.is_none()
    });
    window.update(|view, _, _| {
        assert!(matches!(
            view.genome_lab.apply_state().error,
            Some(ApplyBlock::PolicyDenied(_))
        ));
        assert!(view.genome_lab.apply_state().proposal.is_none());
    });

    // Grant local actor capabilities through host admin (wait synchronously on bridge).
    let actor = ActorId::new(LOCAL_ACTOR_ID).unwrap();
    let tick = window.update(|view, _, _| {
        view.genome_lab
            .apply_state()
            .context
            .as_ref()
            .map(|ctx| ctx.current_tick)
            .unwrap_or(0)
    });
    for capability in [CAP_INTERVENTION_PROPOSE, CAP_INTERVENTION_EXECUTE] {
        let request_id = window.update(|view, _, _| {
            view.bridge
                .v2_grant_capability_for_actor(
                    actor.clone(),
                    capability,
                    tick.saturating_add(GRANT_TTL_TICKS),
                    None,
                )
                .unwrap()
        });
        window.update(|view, _, _| {
            let _ = wait_v2_reply(&view.bridge, request_id).unwrap();
        });
    }
    window.update(|view, _, cx| {
        view.genome_lab.apply_state_mut().error = None;
        view.genome_lab_apply_propose_action(cx);
    });
    pump_desktop(&mut window, "lab proposal receipt", |view| {
        view.genome_lab.apply_state().proposal.is_some()
            && view
                .genome_lab
                .apply_state()
                .proposal_expires_at_tick
                .is_some()
            && view.genome_lab_apply_pending.is_none()
    });
    window.update(|view, _, cx| {
        let proposal = view.genome_lab.apply_state().proposal.as_ref().unwrap();
        assert_eq!(proposal.content_hash.to_hex().len(), 64);
        view.genome_lab_apply_approve_action(cx);
    });
    pump_desktop(&mut window, "lab trusted approval", |view| {
        view.genome_lab.apply_state().approval.is_some() && view.genome_lab_apply_pending.is_none()
    });
    window.update(|view, _, cx| {
        assert_eq!(
            view.genome_lab.apply_state().approval_status(0),
            ApprovalUiStatus::Valid {
                expires_at_tick: view
                    .genome_lab
                    .apply_state()
                    .approval
                    .as_ref()
                    .unwrap()
                    .expires_at_tick
            }
        );
        view.genome_lab_apply_execute_action(cx);
    });
    pump_desktop(&mut window, "lab applied", |view| {
        view.genome_lab.apply_state().applied.is_some() && view.genome_lab_apply_pending.is_none()
    });
    window.update(|view, _, _| {
        let apply = view.genome_lab.apply_state();
        let applied = apply.applied.as_ref().unwrap();
        assert!(apply.open);
        assert_eq!(apply.error, None);
        assert_eq!(apply.status_note_key, Some("lab.apply.applied"));
        assert!(apply.approval_consumed);
        assert!(!applied.counts_as_natural_mutation);
        assert_ne!(applied.checkpoint_before, applied.checkpoint_after);
        assert!(matches!(
            applied.outcome,
            InterventionOutcomeV1::InjectedGenome { .. }
        ));
    });
    window.draw();
    drop(window);
    app.update(|cx| cx.shutdown());
}
