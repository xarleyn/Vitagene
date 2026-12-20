//! Execute must publish all durable effects together or none of them.
use super::*;
use vitagene_core::Fx;
use vitagene_persistence::CommitRequest;
use vitagene_protocol::CheckpointId;
use vitagene_protocol::sim::{SaveCommandV1, SimErrorCode};
use vitagene_protocol::sim_v2::{SkillId, SkillRefV1};
use vitagene_world::WorldConfig;

// This harmless label contains the substring "sk-". It passes the protocol's
// bounded text checks but is rejected by the sidecar's sensitive text filter.
const FILTERED_LABEL: &str = "dusk-trial";

#[test]
fn provenance_rejection_preserves_world_branch_and_permissions() {
    let skill = SkillRefV1::new(SkillId::new(FILTERED_LABEL).unwrap(), None).unwrap();
    assert_atomic_rejection("light-target", Some(skill), "provenance.skill_id");
}

#[test]
fn idempotency_rejection_preserves_world_branch_and_permissions() {
    assert_atomic_rejection(FILTERED_LABEL, None, "idempotency.result_payload");
}

#[derive(Debug, PartialEq, Eq)]
struct PublicationState {
    head: Option<CheckpointId>,
    checkpoints: Vec<(CheckpointId, bool)>,
    approval: ApprovalState,
    proposal: ProposalState,
    execute_uses: u64,
    consumed: u64,
    reserved: u64,
    ledger_entries: usize,
    provenance_entries: usize,
    has_cached_result: bool,
    object_count: u64,
    physical_object_bytes: u64,
}

fn assert_atomic_rejection(audit_label: &str, skill: Option<SkillRefV1>, expected_field: &str) {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let sim = Simulation::from_asm(
        SimConfig {
            initial_cells: 1,
            world: WorldConfig::new(8, 8, Fx::ONE),
            ..small_config()
        },
        G0_PHOTOTROPH_ASM,
    )
    .unwrap();
    let original = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let root = repo
        .commit_snapshot_v2(
            &original,
            CommitRequest::manual(HOST_BRANCH_ID, None, "publication-test").with_pinned(true),
        )
        .unwrap();
    let host = SimHost::spawn_with_repository(sim, HOST_WORLD_ID, HOST_BRANCH_ID, 0, repo).unwrap();
    let actor = ActorId::new("publication-test").unwrap();
    for cap in [CAP_INTERVENTION_PROPOSE, CAP_INTERVENTION_EXECUTE] {
        host.grant_capability_for_actor(actor.clone(), cap, 1_000, Some(1))
            .unwrap();
    }
    let hash = host.state_hash().unwrap();
    let expected = preconditions(0, 0, Some(hash));
    let key = IdempotencyKey::new("publish-light").unwrap();
    let draft = ProposeInterventionV1 {
        preconditions: expected.clone(),
        idempotency_key: key.clone(),
        intervention: InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
            operations: vec![EnvironmentOperationV1::SetLightChunk {
                field_id: 1,
                layer: 0,
                chunk_x: 0,
                chunk_y: 0,
                target_q16_16: 12_345,
            }],
            declared_external_delta: ExternalConservationDeltaV1::new(0, 0),
            audit_label: audit_label.to_owned(),
            selection_origin: SelectionOriginV1::ScenarioDirected,
        }),
    };
    let SimV2ReplyResultV1::ProposalReceipt(receipt) =
        v2_result(propose(&host, 1, 0, actor.as_str(), draft))
    else {
        panic!("expected proposal receipt");
    };
    let proposal = receipt.proposal;
    let SimV2ReplyResultV1::Approval(approval) =
        v2_result(approve_trusted(&host, 2, 0, &proposal, None))
    else {
        panic!("expected approval");
    };
    let scope = format!("{QUOTA_SCOPE_ACTOR_PREFIX}{actor}");
    let reader = WorldRepository::open(dir.path()).unwrap();
    let inspect = || {
        let catalog = reader.catalog();
        let account = host
            .get_quota_account(&scope, QUOTA_UNIT_REQUEST_COUNT)
            .unwrap();
        let grants = host
            .list_capabilities(PolicyGrantQuery {
                actor_id: Some(actor.clone()),
                capability: Some(CAP_INTERVENTION_EXECUTE.to_owned()),
                include_inactive: true,
                ..PolicyGrantQuery::default()
            })
            .unwrap();
        assert_eq!(grants.len(), 1);
        let usage = reader.storage_usage().unwrap();
        PublicationState {
            head: reader.branch_head(HOST_BRANCH_ID).unwrap(),
            checkpoints: catalog
                .checkpoint_rows()
                .unwrap()
                .into_iter()
                .map(|row| (row.id, row.pinned))
                .collect(),
            approval: host.get_approval(approval.approval_id).unwrap().state,
            proposal: host.get_proposal(proposal.proposal_id).unwrap().state,
            execute_uses: grants[0].uses,
            consumed: account.consumed,
            reserved: account.reserved,
            ledger_entries: catalog
                .list_quota_ledger(&scope, QUOTA_UNIT_REQUEST_COUNT)
                .unwrap()
                .len(),
            provenance_entries: host
                .query_provenance(ProvenanceFilter::default())
                .unwrap()
                .len(),
            has_cached_result: host.get_idempotency(&key).unwrap().is_some(),
            object_count: usage.object_count,
            physical_object_bytes: usage.physical_object_bytes,
        }
    };
    let baseline = inspect();
    assert_eq!(baseline.head, Some(root));
    assert_eq!(baseline.checkpoints, vec![(root, true)]);
    assert_eq!(baseline.approval, ApprovalState::Active);
    assert_eq!(baseline.proposal, ProposalState::Open);
    assert_eq!(baseline.execute_uses, 0);
    let mut request = v2_request(
        3,
        0,
        actor.as_str(),
        SimV2RequestPayloadV1::Execute(Box::new(InterventionExecuteV1 {
            proposal_id: proposal.proposal_id,
            content_hash: proposal.content_hash,
            approval: ApprovalReferenceV1 {
                approval_id: approval.approval_id,
                proposal_id: approval.proposal_id,
                content_hash: approval.content_hash,
            },
            idempotency_key: key.clone(),
            expected,
        })),
    );
    request.skill = skill;
    let reply = host.request_v2(request).unwrap();
    assert!(
        matches!(reply.status, SimStatus::Rejected | SimStatus::Failed),
        "{reply:?}"
    );
    assert_eq!(reply.revision, 0);
    let error = v2_error(reply);
    assert_eq!(
        error.code,
        SimV2ErrorCode::Core(SimErrorCode::InvalidPayload)
    );
    assert!(error.detail.contains(expected_field), "{error:?}");
    assert_eq!(host.state_hash().unwrap(), hash);
    let actual = inspect();
    assert_eq!(reader.load_checkpoint_v2(root).unwrap(), original);

    // Capture a fresh snapshot only after sampling all publication effects.
    // The full DTO comparison covers the replay journal, RNG and counters.
    let saved = host
        .request(v1_command(
            4,
            0,
            SimCommandV1::Save(SaveCommandV1 {
                reason: CheckpointReason::Manual,
                label: None,
                pin: true,
            }),
        ))
        .unwrap();
    assert_eq!(saved.status, SimStatus::Accepted, "{saved:?}");
    let rows = list_checkpoints(&host, 0, 5);
    let fresh = reader.branch_head(HOST_BRANCH_ID).unwrap().unwrap();
    assert_ne!(Some(fresh), actual.head);
    assert_eq!(rows.checkpoints.len(), actual.checkpoints.len() + 1);
    assert_eq!(reader.load_checkpoint_v2(fresh).unwrap(), original);
    assert_eq!(
        actual, baseline,
        "partial publication after {expected_field} rejection"
    );
}

#[test]
fn replay_is_bound_to_the_executing_actor_and_approval() {
    let (host, _dir) = new_host_with_repo();
    let actor = "publish-once";
    for cap in [CAP_INTERVENTION_PROPOSE, CAP_INTERVENTION_EXECUTE] {
        host.grant_capability_for_actor(ActorId::new(actor).unwrap(), cap, 1_000, Some(1))
            .unwrap();
    }
    let key = "publish-once-key";
    let expected = preconditions(0, 0, None);
    let (genome, _) = genome_v1(G0_PHOTOTROPH_ASM);
    let draft = inject_payload(expected.clone(), key, genome, 4096, 65_536);
    let SimV2ReplyResultV1::ProposalReceipt(receipt) =
        v2_result(propose(&host, 1, 0, actor, draft))
    else {
        panic!("expected proposal receipt");
    };
    let proposal = receipt.proposal;
    let SimV2ReplyResultV1::Approval(approval) =
        v2_result(approve_trusted(&host, 2, 0, &proposal, None))
    else {
        panic!("expected approval");
    };
    let execute = |id, revision, actor: &str, approval: &vitagene_protocol::sim_v2::ApprovalV1| {
        execute_reply(
            &host,
            id,
            revision,
            actor,
            &proposal,
            approval,
            key,
            expected.clone(),
        )
    };
    let applied = execute(3, 0, actor, &approval);
    assert_eq!(applied.status, SimStatus::Applied, "{applied:?}");
    let hash = host.state_hash().unwrap();
    let mut other = approval.as_ref().clone();
    other.approval_id = vitagene_protocol::sim_v2::ApprovalId::from_bytes([7; 16]);
    assert_ne!(other.approval_id, approval.approval_id);
    for reply in [
        execute(4, 1, "other-actor", &approval),
        execute(5, 1, actor, &other),
    ] {
        assert_eq!(reply.status, SimStatus::Rejected, "{reply:?}");
        assert_eq!(
            v2_error(reply).code,
            SimV2ErrorCode::Extension(SimV2ExtensionCode::IdempotencyConflict)
        );
    }
    assert_eq!(
        v2_result(execute(6, 1, actor, &approval)),
        v2_result(applied)
    );
    assert_eq!(host.state_hash().unwrap(), hash);
    assert_eq!(list_checkpoints(&host, 1, 7).checkpoints.len(), 2);
}
