//! VIT-73 tests: AI Activity & provenance read-only panel + approvals/revocation.
//! Pure state, real SimHost + tempdir repository transport, trusted local-UI
//! approve/revoke/pause/resume flow, honest Unavailable paths, i18n parity,
//! UiSession persistence, palette/shortcut/render/keyboard and display hygiene.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use gpui::{KeyDownEvent, Keystroke, Modifiers, TestApp, TestAppWindow};
use vitagene_persistence::{
    ApprovalState, PolicyGrant, PolicyGrantState, ProposalState, ResearchArtifact, ResearchJob,
    SidecarContext, StoredProposal, WorldRepository,
};
use vitagene_protocol::sim::{
    GetWorldSummaryQueryV1, SimErrorCode, SimQueryV1, SimReplyResultV1, SimState, SnapshotRefV1,
    WorldSummaryV1,
};
use vitagene_protocol::sim_v2::{
    ActorId, ActorKindV1, ApprovalId, ApprovalReferenceV1, ApprovalV1, ApproveProposalV1,
    ClientIdentityV1, EditEnvironmentProposalV1, EnvironmentOperationV1,
    ExternalConservationDeltaV1, IdempotencyKey, InjectGenomeProposalV1, InterventionExecuteV1,
    InterventionKindV1, InterventionProposalV1, PreconditionsV1, ProposalId, ProposeInterventionV1,
    ProvenanceKindV1, ProvenanceRecordV1, SIM_V2_PROVENANCE_SCHEMA_VERSION, SelectionOriginV1,
    SimV2ReplyBodyV1, SimV2ReplyResultV1, SimV2RequestPayloadV1, SkillId, SkillRefV1,
    SpawnPlacementV1,
};
use vitagene_protocol::{BranchId, CheckpointId, Digest, GenomeV1};
use vitagene_scheduler::{
    CAP_INTERVENTION_EXECUTE, CAP_INTERVENTION_PROPOSE, HOST_BRANCH_ID, HOST_WORLD_ID,
    QUOTA_SCOPE_ACTOR_PREFIX, QUOTA_UNIT_REQUEST_COUNT,
};

use crate::ai_activity::{
    ActivityKindFilter, AiActivityBlock, AiActivityEntryKind, AiActivityFocus, AiActivityState,
    AiActivityTab, AiLoadState, ApprovalDisplayStatus, TickWindow, actor_kind_label_key,
    provenance_summary, review_proposal_payload,
};
use crate::command_palette::{
    PaletteAction, PaletteContext, PaletteGroup, build_palette_entries, filter_entries,
};
use crate::genome_lab::TRUSTED_UI_ACTOR;
use crate::i18n::{Language, catalog_parity_report, tr};
use crate::interventions::LOCAL_ACTOR_ID;
use crate::sim_bridge::{
    AiActivityProvenanceQuery, AiActivityResult, BridgeConfig, SimBridge, V2BridgeError,
    V2BridgeResult,
};
use crate::{Overlay, UiSession, VitageneDesktop};

const VALID_ASM: &str = "GENE Main\n    SENSE NUTRIENTS -> R0\n    THRUST R0\n    HALT\nEND\n";

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "vitagene-ai-test-{tag}-{}-{id}",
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

fn sidecar_ctx(tick: u64, phase: &str, seq: u64) -> SidecarContext {
    SidecarContext::new(HOST_WORLD_ID, HOST_BRANCH_ID, tick, phase, seq).expect("sidecar context")
}

fn preconditions() -> PreconditionsV1 {
    PreconditionsV1 {
        world_id: HOST_WORLD_ID,
        branch_id: HOST_BRANCH_ID,
        world_epoch: 0,
        expected_tick: 0,
        expected_revision: 0,
        expected_state_hash: None,
    }
}

fn edit_proposal(proposal_id: ProposalId, key: &str, target: i32) -> InterventionProposalV1 {
    ProposeInterventionV1 {
        preconditions: preconditions(),
        idempotency_key: IdempotencyKey::new(key).unwrap(),
        intervention: InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
            operations: vec![EnvironmentOperationV1::SetLightChunk {
                field_id: 1,
                layer: 0,
                chunk_x: 1,
                chunk_y: 2,
                target_q16_16: target,
            }],
            declared_external_delta: ExternalConservationDeltaV1::new(10, -4),
            audit_label: "ai-edit".to_owned(),
            selection_origin: SelectionOriginV1::UserDirected,
        }),
    }
    .into_proposal(proposal_id)
    .expect("valid edit proposal")
}

fn provenance_record(
    proposal: &InterventionProposalV1,
    approval_id: ApprovalId,
    actor: &ActorId,
    tick: u64,
) -> ProvenanceRecordV1 {
    ProvenanceRecordV1 {
        schema_version: SIM_V2_PROVENANCE_SCHEMA_VERSION,
        provenance_kind: ProvenanceKindV1::EnvironmentEdit,
        actor_id: actor.clone(),
        actor_kind: ActorKindV1::AiAgent,
        client_identity: ClientIdentityV1::Claimed(actor.clone()),
        skill: Some(SkillRefV1 {
            skill_id: SkillId::new("ai.skill").unwrap(),
            version: Some("0.1".to_owned()),
        }),
        session_id: 0xABCD_1234,
        proposal_id: proposal.proposal_id,
        approval: ApprovalReferenceV1 {
            approval_id,
            proposal_id: proposal.proposal_id,
            content_hash: proposal.content_hash,
        },
        idempotency_key: proposal.idempotency_key.clone(),
        content_hash: proposal.content_hash,
        world_id: HOST_WORLD_ID,
        branch_id: HOST_BRANCH_ID,
        world_epoch: 0,
        applied_at_tick: tick,
        revision: tick + 1,
        selection_origin: SelectionOriginV1::UserDirected,
        external_delta: ExternalConservationDeltaV1::new(10, -4),
        counts_as_natural_mutation: false,
    }
}

fn genome_v1() -> GenomeV1 {
    let assembled = vitagene_genome_lab::assemble(VALID_ASM).expect("assembly");
    GenomeV1::new(assembled.isa_version, assembled.bytes)
}

fn inject_draft(key: &str) -> ProposeInterventionV1 {
    ProposeInterventionV1 {
        preconditions: preconditions(),
        idempotency_key: IdempotencyKey::new(key).unwrap(),
        intervention: InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
            genome: genome_v1(),
            placement: SpawnPlacementV1 {
                x_q16_16: 5 * 65_536,
                y_q16_16: 6 * 65_536,
                orientation_q16_16: 16_384,
            },
            initial_matter_raw: 4096,
            initial_energy_raw: 65_536,
            selection_origin: SelectionOriginV1::UserDirected,
        }),
    }
}

fn grant_direct(
    bridge: &SimBridge,
    actor: &ActorId,
    capability: &str,
) -> vitagene_persistence::StoredPolicyGrant {
    let rid = bridge
        .v2_grant_capability_for_actor(actor.clone(), capability, 100_000, None)
        .expect("grant queued");
    match wait_v2_reply(bridge, rid) {
        Ok(V2BridgeResult::Grant(grant)) => *grant,
        other => panic!("unexpected grant reply {other:?}"),
    }
}

fn propose_direct(
    bridge: &SimBridge,
    actor: &ActorId,
    payload: ProposeInterventionV1,
) -> Result<InterventionProposalV1, V2BridgeError> {
    let rid = bridge
        .v2_request(
            actor.clone(),
            SimV2RequestPayloadV1::Propose(Box::new(payload)),
        )
        .expect("propose queued");
    match wait_v2_reply(bridge, rid)? {
        V2BridgeResult::Host(reply) => match reply.body {
            SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::ProposalReceipt(receipt)) => {
                Ok(receipt.proposal)
            }
            other => panic!("unexpected propose body {other:?}"),
        },
        other => panic!("unexpected propose result {other:?}"),
    }
}

fn approve_direct(
    bridge: &SimBridge,
    proposal: &InterventionProposalV1,
) -> Result<ApprovalV1, V2BridgeError> {
    let request = ApproveProposalV1 {
        proposal_id: proposal.proposal_id,
        content_hash: proposal.content_hash,
        approver: ActorId::new(TRUSTED_UI_ACTOR).unwrap(),
        requested_expires_at_tick: None,
    };
    let rid = bridge
        .v2_trusted_approve(request)
        .expect("trusted approve queued");
    match wait_v2_reply(bridge, rid)? {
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
        expected: proposal.preconditions.clone(),
    }
}

fn snapshot_like(bridge: &SimBridge) -> SnapshotRefV1 {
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
    let rid = bridge
        .query(SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
            snapshot: snapshot_like(bridge),
        }))
        .expect("summary queued");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        for reply in bridge.take_query_results() {
            if reply.request_id == rid {
                return match reply.result.expect("summary reply") {
                    SimReplyResultV1::WorldSummary(summary) => summary,
                    other => panic!("unexpected summary reply {other:?}"),
                };
            }
        }
        assert!(Instant::now() < deadline, "timed out waiting for summary");
        thread::sleep(Duration::from_millis(3));
    }
}

struct SeedInfo {
    proposals: Vec<InterventionProposalV1>,
    proposal_ids: Vec<ProposalId>,
    approval_ids: Vec<ApprovalId>,
    missing_approval: ApprovalId,
    provenance_ids: Vec<i64>,
    job_id: String,
    artifact_hash: Digest,
    quota_scope: String,
}

fn seed_sidecar_repo(path: &std::path::Path) -> SeedInfo {
    let repo = WorldRepository::open(path).expect("open repo");
    let catalog = repo.catalog();
    let mut proposals = Vec::new();
    let mut proposal_ids = Vec::new();
    let mut approval_ids = Vec::new();
    let mut provenance_ids = Vec::new();
    let actors = [
        ActorId::new("agent-alpha").unwrap(),
        ActorId::new("agent-beta").unwrap(),
        ActorId::new("agent-alpha").unwrap(),
    ];
    let ticks = [5u64, 6, 7];
    for index in 0..3 {
        let proposal_id = ProposalId::from_bytes([0x41 + index as u8; 16]);
        let proposal = edit_proposal(
            proposal_id,
            &format!("ai-seed-key-{index}"),
            65_536 + index as i32,
        );
        catalog
            .store_proposal(&sidecar_ctx(0, "propose", index as u64), &proposal, 2000)
            .expect("store proposal");
        let approval_id = ApprovalId::from_bytes([0x51 + index as u8; 16]);
        let approval = ApprovalV1 {
            approval_id,
            proposal_id,
            content_hash: proposal.content_hash,
            approver: ActorId::new("local-approver").unwrap(),
            issued_at_tick: 0,
            expires_at_tick: 1000,
            single_use: true,
        };
        catalog
            .issue_approval(&sidecar_ctx(0, "approve", index as u64), &approval, true)
            .expect("issue approval");
        let record = provenance_record(&proposal, approval_id, &actors[index], ticks[index]);
        let provenance_id = catalog
            .put_provenance(
                &sidecar_ctx(ticks[index], "execute", 10 + index as u64),
                &record,
            )
            .expect("put provenance");
        provenance_ids.push(provenance_id);
        proposal_ids.push(proposal_id);
        approval_ids.push(approval_id);
        proposals.push(proposal);
    }
    for (index, (grant_id, actor, capability)) in [
        (
            "grant-alpha-propose",
            "agent-alpha",
            CAP_INTERVENTION_PROPOSE,
        ),
        (
            "grant-alpha-execute",
            "agent-alpha",
            CAP_INTERVENTION_EXECUTE,
        ),
        ("grant-beta-propose", "agent-beta", CAP_INTERVENTION_PROPOSE),
    ]
    .into_iter()
    .enumerate()
    {
        catalog
            .grant_policy(&PolicyGrant {
                grant_id: grant_id.to_owned(),
                actor_id: ActorId::new(actor).unwrap(),
                capability: capability.to_owned(),
                context: sidecar_ctx(0, "policy", index as u64),
                expires_at_tick: 500,
                max_uses: None,
            })
            .expect("grant policy");
    }
    catalog
        .revoke_policy_grant("grant-beta-propose")
        .expect("revoke beta grant");

    let job_id = "research-job-1".to_owned();
    catalog
        .put_research_job(&ResearchJob {
            job_id: job_id.clone(),
            context: sidecar_ctx(3, "research", 0),
            label: "lineage-scan".to_owned(),
            state: "queued".to_owned(),
            pinned: true,
            expires_at_tick: Some(800),
            created_at: 0,
        })
        .expect("put job");
    let artifact_hash = Digest::from_bytes([0x77; 32]);
    catalog
        .put_research_artifact(&ResearchArtifact {
            artifact_id: "artifact-1".to_owned(),
            job_id: job_id.clone(),
            context: sidecar_ctx(4, "research", 1),
            label: "summary-json".to_owned(),
            media_type: "application/json".to_owned(),
            content_hash: artifact_hash,
            size_bytes: 4096,
            pinned: true,
            expires_at_tick: Some(600),
            created_at: 0,
        })
        .expect("put artifact");

    let quota_scope = format!("{QUOTA_SCOPE_ACTOR_PREFIX}agent-alpha");
    catalog
        .set_quota_limits(&quota_scope, QUOTA_UNIT_REQUEST_COUNT, Some(5), Some(10))
        .expect("set limits");
    let quota_ctx = sidecar_ctx(0, "quota", 0);
    catalog
        .reserve_quota(&quota_scope, QUOTA_UNIT_REQUEST_COUNT, 4, &quota_ctx, None)
        .expect("reserve");
    catalog
        .consume_reserved_quota(&quota_scope, QUOTA_UNIT_REQUEST_COUNT, 3, &quota_ctx, None)
        .expect("consume reserved");

    SeedInfo {
        proposals,
        proposal_ids,
        approval_ids,
        missing_approval: ApprovalId::from_bytes([0xFE; 16]),
        provenance_ids,
        job_id,
        artifact_hash,
        quota_scope,
    }
}

fn digest(seed: u8) -> Digest {
    Digest::from_bytes([seed; 32])
}

fn make_row(
    id: i64,
    tick: u64,
    actor: &str,
    kind: ProvenanceKindV1,
    branch: BranchId,
    approval_seed: u8,
) -> vitagene_persistence::ProvenanceRecordRow {
    let actor_id = ActorId::new(actor).unwrap();
    let proposal_id = ProposalId::from_bytes([0x40 + approval_seed; 16]);
    let approval_id = ApprovalId::from_bytes([0x50 + approval_seed; 16]);
    let content_hash = digest(0x20 + approval_seed);
    vitagene_persistence::ProvenanceRecordRow {
        id,
        context: SidecarContext::new(HOST_WORLD_ID, branch, tick, "execute", 1).unwrap(),
        record: ProvenanceRecordV1 {
            schema_version: SIM_V2_PROVENANCE_SCHEMA_VERSION,
            provenance_kind: kind,
            actor_id: actor_id.clone(),
            actor_kind: ActorKindV1::AiAgent,
            client_identity: ClientIdentityV1::Verified {
                actor: actor_id,
                verifier: ActorId::new("local-verifier").unwrap(),
            },
            skill: Some(SkillRefV1 {
                skill_id: SkillId::new("ai.skill").unwrap(),
                version: Some("1.0".to_owned()),
            }),
            session_id: 0x42,
            proposal_id,
            approval: ApprovalReferenceV1 {
                approval_id,
                proposal_id,
                content_hash,
            },
            idempotency_key: IdempotencyKey::new(format!("key-{approval_seed}")).unwrap(),
            content_hash,
            world_id: HOST_WORLD_ID,
            branch_id: branch,
            world_epoch: 1,
            applied_at_tick: tick,
            revision: tick + 1,
            selection_origin: SelectionOriginV1::UserDirected,
            external_delta: match kind {
                ProvenanceKindV1::ArtificialGenomeInjection => {
                    ExternalConservationDeltaV1::new(4096, 65_536)
                }
                _ => ExternalConservationDeltaV1::default(),
            },
            counts_as_natural_mutation: false,
        },
        created_at: 1,
    }
}

fn stored_grant(
    id: &str,
    actor: &str,
    capability: &str,
    state: PolicyGrantState,
    expires: u64,
    uses: u64,
) -> vitagene_persistence::StoredPolicyGrant {
    vitagene_persistence::StoredPolicyGrant {
        grant: PolicyGrant {
            grant_id: id.to_owned(),
            actor_id: ActorId::new(actor).unwrap(),
            capability: capability.to_owned(),
            context: sidecar_ctx(0, "policy", 0),
            expires_at_tick: expires,
            max_uses: None,
        },
        uses,
        state,
        created_at: 0,
    }
}

fn stored_proposal(id_seed: u8, state: ProposalState, expires: u64) -> StoredProposal {
    StoredProposal {
        proposal_id: ProposalId::from_bytes([id_seed; 16]),
        content_hash: digest(0x60 + id_seed),
        context: sidecar_ctx(0, "propose", 0),
        preconditions: preconditions(),
        idempotency_key: IdempotencyKey::new(format!("proposal-key-{id_seed}")).unwrap(),
        intervention_kind: 3,
        selection_origin: 2,
        state,
        expires_at_tick: expires,
        created_at: 1,
    }
}

#[test]
fn ai_activity_state_filters_paging_timeline_and_safe_display() {
    let branch = HOST_BRANCH_ID;
    let other_branch = BranchId::from_bytes([0x99; 16]);
    let mut state = AiActivityState::new();
    state.observe_context(
        Some(HOST_WORLD_ID),
        Some(branch),
        Some(1),
        50,
        SimState::Paused,
        true,
        None,
    );
    state.provenance = vec![
        make_row(
            1,
            10,
            "agent-a",
            ProvenanceKindV1::EnvironmentEdit,
            branch,
            1,
        ),
        make_row(
            2,
            20,
            "agent-b",
            ProvenanceKindV1::ArtificialGenomeInjection,
            branch,
            2,
        ),
        make_row(
            3,
            45,
            "agent-a",
            ProvenanceKindV1::ArtificialGenomeReplacement,
            branch,
            3,
        ),
        make_row(
            4,
            5,
            "agent-c",
            ProvenanceKindV1::EnvironmentEdit,
            other_branch,
            4,
        ),
    ];
    state.provenance_total = 4;
    state.provenance_state = AiLoadState::Loaded;
    state
        .research_jobs
        .push(crate::sim_bridge::AiActivityResearchJob {
            job: ResearchJob {
                job_id: "job-1".to_owned(),
                context: sidecar_ctx(30, "research", 0),
                label: "scan".to_owned(),
                state: "done".to_owned(),
                pinned: false,
                expires_at_tick: Some(90),
                created_at: 1,
            },
            artifacts: vec![ResearchArtifact {
                artifact_id: "artifact-1".to_owned(),
                job_id: "job-1".to_owned(),
                context: sidecar_ctx(31, "research", 1),
                label: "report".to_owned(),
                media_type: "application/json".to_owned(),
                content_hash: digest(0x88),
                size_bytes: 128,
                pinned: true,
                expires_at_tick: Some(95),
                created_at: 1,
            }],
        });

    // Default activity is chronological descending, provenance + research.
    let entries = state.activity_entries();
    let ticks: Vec<u64> = entries.iter().map(|entry| entry.tick).collect();
    assert_eq!(ticks, vec![45, 31, 30, 20, 10]);
    assert_eq!(entries[0].kind, AiActivityEntryKind::Provenance);
    assert!(
        entries
            .iter()
            .any(|entry| entry.kind == AiActivityEntryKind::ResearchJob)
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry.kind == AiActivityEntryKind::ResearchArtifact)
    );

    // Actor filter.
    state.actor_filter = Some("agent-b".to_owned());
    let entries = state.activity_entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].tick, 20);
    state.actor_filter = None;

    // Kind filters (provenance + research).
    state.kind_filter = ActivityKindFilter::Research;
    let entries = state.activity_entries();
    assert_eq!(entries.len(), 2);
    assert!(
        entries
            .iter()
            .all(|entry| entry.kind != AiActivityEntryKind::Provenance)
    );
    state.kind_filter = ActivityKindFilter::InjectGenome;
    let entries = state.activity_entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].tick, 20);
    state.kind_filter = ActivityKindFilter::All;

    // Branch scope + tick window.
    state.toggle_branch_scope();
    let entries = state.activity_entries();
    assert_eq!(entries.len(), 6);
    assert!(entries.iter().any(|entry| entry.tick == 5));
    state.toggle_branch_scope();
    state.cycle_tick_window(true);
    assert_eq!(state.tick_window, TickWindow::Last100);
    let query = state.provenance_query();
    assert_eq!(query.tick_min, Some(0));
    state.current_tick = 200;
    let query = state.provenance_query();
    assert_eq!(query.tick_min, Some(100));
    let entries = state.activity_entries();
    assert!(entries.iter().all(|entry| entry.tick >= 100));
    state.tick_window = TickWindow::All;

    // Paging state.
    state.provenance_limit = 2;
    state.provenance_has_more = true;
    assert!(state.next_page());
    assert_eq!(state.provenance_query().offset, 2);
    assert!(state.prev_page());
    assert_eq!(state.provenance_query().offset, 0);
    assert!(!state.prev_page());

    // Selection clamps and cycles.
    state.cycle_activity(1);
    assert_eq!(state.activity_index, 1);
    state.cycle_activity(-1);
    assert_eq!(state.activity_index, 0);

    // Session checkpoints are explicitly session-scoped.
    let proposal_id = state.provenance[1].record.proposal_id;
    let before = CheckpointId::from_bytes([0xAA; 32]);
    let after = CheckpointId::from_bytes([0xBB; 32]);
    state.note_session_checkpoint(proposal_id, before, after);
    assert_eq!(
        state.session_checkpoints_for(proposal_id),
        Some((before, after))
    );

    // Research job ids are session-known and explicit (no enumeration API).
    let mut research_state = AiActivityState::new();
    research_state.track_research_job_id("job-tracked");
    assert_eq!(
        research_state.desired_research_ids(),
        vec!["job-tracked".to_owned()]
    );
    research_state.track_research_job_id("job-tracked");
    assert_eq!(research_state.desired_research_ids().len(), 1);

    // Safe provenance summary: no prompt/secret/opaque payload fields.
    let summary = provenance_summary(&state.provenance[1]);
    assert!(summary.contains("agent-b"));
    assert!(summary.contains("skill ai.skill@1.0"));
    assert!(summary.contains("verified agent-b by local-verifier"));
    assert!(summary.contains("natural=false"));
    let lower = summary.to_ascii_lowercase();
    assert!(!lower.contains("prompt"));
    assert!(!lower.contains("password"));
    assert!(!lower.contains("bearer"));
    // Required metadata keys are localized in both languages and non-empty.
    for key in [
        actor_kind_label_key(ActorKindV1::AiAgent),
        "ai.review.hash_match",
        "ai.policy_store.unavailable",
    ] {
        for lang in Language::ALL {
            let value = tr(lang, key);
            assert!(!value.contains("missing:") && !value.contains("fallback"));
        }
    }

    // Review summary must never include raw genome bytes, only digests/metadata.
    let payload = inject_draft("safe-review");
    let proposal = ProposeInterventionV1 {
        preconditions: payload.preconditions.clone(),
        idempotency_key: payload.idempotency_key.clone(),
        intervention: payload.intervention.clone(),
    }
    .into_proposal(ProposalId::from_bytes([0x71; 16]))
    .unwrap();
    let review = review_proposal_payload(&proposal);
    assert!(review.hash_matches);
    let review_summary = review.summary();
    assert!(review_summary.contains("InjectGenome"));
    assert!(review_summary.contains("new founder cell"));
    assert!(!review_summary.contains("prompt"));
    assert!(!review_summary.contains("GENE Main"));
    assert!(!review_summary.contains("SENSE NUTRIENTS"));
}

#[test]
fn ai_activity_approval_inbox_expiry_single_use_and_pause_state() {
    let mut state = AiActivityState::new();
    state.observe_context(
        Some(HOST_WORLD_ID),
        Some(HOST_BRANCH_ID),
        Some(0),
        10,
        SimState::Paused,
        true,
        None,
    );
    state.grants = vec![
        stored_grant(
            "g-propose",
            LOCAL_ACTOR_ID,
            CAP_INTERVENTION_PROPOSE,
            PolicyGrantState::Active,
            100,
            0,
        ),
        stored_grant(
            "g-execute",
            LOCAL_ACTOR_ID,
            CAP_INTERVENTION_EXECUTE,
            PolicyGrantState::Active,
            100,
            0,
        ),
        stored_grant(
            "g-other",
            "other-agent",
            CAP_INTERVENTION_PROPOSE,
            PolicyGrantState::Active,
            100,
            0,
        ),
        stored_grant(
            "g-revoked",
            LOCAL_ACTOR_ID,
            "intervention.execute.inject_genome",
            PolicyGrantState::Revoked,
            100,
            0,
        ),
    ];

    // Pause requires confirmation, then revokes only active intervention grants
    // for the selected actor.
    assert_eq!(state.request_pause(LOCAL_ACTOR_ID), Ok(2));
    assert_eq!(state.pause_confirm.as_deref(), Some(LOCAL_ACTOR_ID));
    assert_eq!(
        state.active_intervention_grants_for(LOCAL_ACTOR_ID).len(),
        2
    );
    let (actor, ids) = state.confirm_pause().expect("pause confirmed");
    assert_eq!(actor, LOCAL_ACTOR_ID);
    assert_eq!(ids.len(), 2);
    assert!(state.pause_batch.is_some());
    for id in &ids {
        state.apply_revoke_grant_result(id, Some(actor.clone()), Ok(()));
    }
    assert!(state.pause_batch.is_none());
    assert_eq!(state.status_note_key, Some("ai.note.paused"));
    assert!(
        state
            .active_intervention_grants_for(LOCAL_ACTOR_ID)
            .is_empty()
    );
    // Other actor grants untouched.
    assert_eq!(state.active_intervention_grants_for("other-agent").len(), 1);
    assert_eq!(
        state
            .grants
            .iter()
            .find(|g| g.grant.grant_id == "g-propose")
            .unwrap()
            .state,
        PolicyGrantState::Revoked
    );
    // Resume via re-grant.
    state.apply_grant_capability_result(
        LOCAL_ACTOR_ID,
        CAP_INTERVENTION_PROPOSE,
        Ok(stored_grant(
            "g-regrant",
            LOCAL_ACTOR_ID,
            CAP_INTERVENTION_PROPOSE,
            PolicyGrantState::Active,
            200,
            0,
        )),
    );
    assert_eq!(
        state.active_intervention_grants_for(LOCAL_ACTOR_ID).len(),
        1
    );
    assert_eq!(state.status_note_key, Some("ai.note.regranted_propose"));
    // Pausing with no active grants is blocked honestly.
    let mut empty = AiActivityState::new();
    empty.observe_context(
        Some(HOST_WORLD_ID),
        Some(HOST_BRANCH_ID),
        Some(0),
        10,
        SimState::Paused,
        true,
        None,
    );
    assert_eq!(
        empty.request_pause(LOCAL_ACTOR_ID),
        Err(AiActivityBlock::NoActiveGrants)
    );

    // Approval inbox: review required, hash bound, single-use/expiry states.
    let payload = edit_proposal(ProposalId::from_bytes([0x41; 16]), "approval-key", 65_536);
    let proposal_id = payload.proposal_id;
    let mut meta = stored_proposal(0x41, ProposalState::Open, 100);
    meta.proposal_id = proposal_id;
    meta.content_hash = payload.content_hash;
    state.proposals = vec![meta, stored_proposal(0x42, ProposalState::Expired, 5)];
    state.proposals_state = AiLoadState::Loaded;
    state.selected_proposal = Some(proposal_id);
    assert_eq!(
        state.prepare_approve(proposal_id, 10),
        Err(AiActivityBlock::PayloadNotReviewed)
    );
    state.apply_payload_result(proposal_id, Ok(payload.clone()));
    let review = state.review_for(proposal_id).expect("review");
    assert!(review.hash_matches);
    let request = state
        .prepare_approve(proposal_id, 10)
        .expect("approve request");
    assert_eq!(request.proposal_id, proposal_id);
    assert_eq!(request.content_hash, payload.content_hash);
    assert_eq!(request.approver.as_str(), TRUSTED_UI_ACTOR);
    assert!(request.requested_expires_at_tick.is_none());

    // Tampered payload content hash blocks approval.
    let mut tampered_payload = payload.clone();
    tampered_payload.content_hash = digest(0xFF);
    state.apply_payload_result(proposal_id, Ok(tampered_payload));
    assert_eq!(
        state.prepare_approve(proposal_id, 10),
        Err(AiActivityBlock::HashMismatch)
    );
    // Expired proposal blocks approval.
    state.apply_payload_result(proposal_id, Ok(payload.clone()));
    assert_eq!(
        state.prepare_approve(proposal_id, 100),
        Err(AiActivityBlock::ProposalExpired)
    );

    // Approval lifecycle display status is tick-derived and single-use aware.
    let approval = ApprovalV1 {
        approval_id: ApprovalId::from_bytes([0x51; 16]),
        proposal_id,
        content_hash: payload.content_hash,
        approver: ActorId::new(TRUSTED_UI_ACTOR).unwrap(),
        issued_at_tick: 10,
        expires_at_tick: 20,
        single_use: true,
    };
    state.apply_approve_result(proposal_id, Ok(approval.clone()));
    assert!(state.known_approval_ids.contains(&approval.approval_id));
    let stored = vitagene_persistence::StoredApproval {
        approval: approval.clone(),
        context: sidecar_ctx(10, "approve", 0),
        state: ApprovalState::Active,
        created_at: 1,
    };
    assert_eq!(
        ApprovalDisplayStatus::for_stored(&stored, 15),
        ApprovalDisplayStatus::Active
    );
    assert_eq!(
        ApprovalDisplayStatus::for_stored(&stored, 20),
        ApprovalDisplayStatus::Expired
    );
    let consumed = vitagene_persistence::StoredApproval {
        state: ApprovalState::Consumed,
        ..stored.clone()
    };
    assert_eq!(
        ApprovalDisplayStatus::for_stored(&consumed, 15),
        ApprovalDisplayStatus::Consumed
    );
    let revoked = vitagene_persistence::StoredApproval {
        state: ApprovalState::Revoked,
        ..stored
    };
    assert_eq!(
        ApprovalDisplayStatus::for_stored(&revoked, 15),
        ApprovalDisplayStatus::Revoked
    );

    // Honest unavailable without repository.
    let mut no_repo = AiActivityState::new();
    let err = V2BridgeError::Sim(vitagene_protocol::sim::SimErrorV1 {
        code: SimErrorCode::CheckpointUnavailable,
        retryable: false,
        detail: "no repository".to_owned(),
    });
    no_repo.apply_provenance_result(Err(err.clone()));
    assert_eq!(no_repo.provenance_state, AiLoadState::Unavailable);
    assert!(no_repo.provenance.is_empty());
    assert_eq!(
        no_repo.prepare_approve(proposal_id, 0),
        Err(AiActivityBlock::Unavailable)
    );
    assert_eq!(
        no_repo.request_pause(LOCAL_ACTOR_ID),
        Err(AiActivityBlock::Unavailable)
    );
    no_repo.apply_proposals_result(Err(err.clone()));
    no_repo.apply_grants_result(Err(err.clone()));
    assert_eq!(no_repo.proposals_state, AiLoadState::Unavailable);
    assert_eq!(no_repo.grants_state, AiLoadState::Unavailable);
    assert!(no_repo.proposals.is_empty() && no_repo.grants.is_empty());
    assert!(
        !AiActivityState::policy_store_label_key(false)
            .to_ascii_lowercase()
            .contains("online")
    );
}

#[test]
fn ai_activity_i18n_parity_session_and_palette() {
    catalog_parity_report().expect("catalog parity");
    let keys = [
        "palette.action.open_ai_activity",
        "ai.rail",
        "ai.title",
        "ai.subtitle",
        "ai.refresh",
        "ai.local_only_badge",
        "ai.hint",
        "ai.tab.activity",
        "ai.tab.approvals",
        "ai.tab.agents",
        "ai.tab.research",
        "ai.tab.quota",
        "ai.focus.tabs",
        "ai.focus.list",
        "ai.focus.actions",
        "ai.kind.all",
        "ai.kind.inject_genome",
        "ai.kind.replace_genome",
        "ai.kind.environment_edit",
        "ai.kind.research",
        "ai.window.all",
        "ai.window.100",
        "ai.window.1000",
        "ai.window.10000",
        "ai.state.idle",
        "ai.state.loading",
        "ai.state.loaded",
        "ai.state.empty",
        "ai.state.error",
        "ai.state.unavailable",
        "ai.block.unavailable",
        "ai.block.no_selection",
        "ai.block.proposal_not_open",
        "ai.block.proposal_expired",
        "ai.block.payload_not_reviewed",
        "ai.block.payload_mismatch",
        "ai.block.hash_mismatch",
        "ai.block.approval_expired",
        "ai.block.approval_consumed",
        "ai.block.approval_revoked",
        "ai.block.no_active_grants",
        "ai.policy_store.available",
        "ai.policy_store.unavailable",
        "ai.note.approve_prepared",
        "ai.note.payload_loaded",
        "ai.note.approved",
        "ai.note.pause_confirm",
        "ai.note.paused",
        "ai.note.pause_partial",
        "ai.note.pause_in_progress",
        "ai.note.grant_revoked",
        "ai.note.approval_revoked",
        "ai.note.proposal_revoked",
        "ai.note.regranted_propose",
        "ai.note.regranted_execute",
        "ai.filter.actor",
        "ai.filter.kind",
        "ai.filter.branch",
        "ai.filter.tick",
        "ai.filter.all",
        "ai.filter.current_branch",
        "ai.filter.all_branches",
        "ai.page.prev",
        "ai.page.next",
        "ai.page.offset",
        "ai.note.history_incomplete",
        "ai.note.session_checkpoints",
        "ai.activity.empty",
        "ai.select",
        "ai.proposal.id",
        "ai.proposal.hash",
        "ai.proposal.review",
        "ai.proposal.revoke",
        "ai.approval.review",
        "ai.review.computed_hash",
        "ai.review.hash_match",
        "ai.review.hash_mismatch",
        "ai.review.preconditions",
        "ai.review.diff",
        "ai.review.idempotency",
        "ai.review.single_use_note",
        "ai.review.approve_blocked_hash",
        "ai.review.loading",
        "ai.review.error",
        "ai.review.none",
        "ai.review.reload",
        "ai.approve.trusted",
        "ai.approve.ready",
        "ai.approve.not_ready",
        "ai.proposals.empty",
        "ai.note.approval_enumeration",
        "ai.approvals.known",
        "ai.approvals.empty",
        "ai.approvals.missing",
        "ai.approval.revoke",
        "ai.actor.select",
        "ai.actor.selected",
        "ai.regrant.propose",
        "ai.regrant.execute",
        "ai.pause.action",
        "ai.pause.confirm_note",
        "ai.pause.grants_affected",
        "ai.pause.confirm",
        "ai.pause.in_progress",
        "ai.note.policy_store_only",
        "ai.grants.empty",
        "ai.grant.active",
        "ai.grant.expired",
        "ai.grant.exhausted",
        "ai.grant.revoked",
        "ai.grant.revoke",
        "ai.note.research_enumeration",
        "ai.research.known",
        "ai.research.empty",
        "ai.research.metadata_only",
        "ai.research.missing",
        "ai.quota.readonly_note",
        "ai.quota.empty",
        "ai.quota.account_created",
        "ai.quota.account_not_created",
        "ai.quota.soft_exceeded",
        "ai.quota.ledger_entries",
    ];
    for key in keys {
        for lang in Language::ALL {
            let value = tr(lang, key);
            assert!(
                !value.contains("missing:") && !value.contains("fallback") && !value.is_empty(),
                "missing key {key} in {lang:?}: {value}"
            );
            assert!(
                !value.to_ascii_lowercase().contains("online"),
                "no fake online status in {key}: {value}"
            );
        }
    }

    let mut session = UiSession::new(Language::Ru);
    session.ai_activity_tab = AiActivityTab::Agents;
    session.ai_activity_focus = AiActivityFocus::Actions;
    session.ai_activity_actor_filter = "agent-alpha".to_owned();
    session.ai_activity_kind_filter = ActivityKindFilter::Research;
    session.ai_activity_branch_scoped = false;
    session.ai_activity_tick_window = TickWindow::Last1000;
    let text = session.persist_local();
    let mut restored = UiSession::new(Language::En);
    restored.restore_local(&text).expect("restore ai prefs");
    assert_eq!(restored.ai_activity_tab, AiActivityTab::Agents);
    assert_eq!(restored.ai_activity_focus, AiActivityFocus::Actions);
    assert_eq!(restored.ai_activity_actor_filter, "agent-alpha");
    assert_eq!(
        restored.ai_activity_kind_filter,
        ActivityKindFilter::Research
    );
    assert!(!restored.ai_activity_branch_scoped);
    assert_eq!(restored.ai_activity_tick_window, TickWindow::Last1000);
    // Malformed persisted values are rejected without mutating the session.
    let before = restored.ai_activity_tab;
    let err = restored
        .restore_local("version=1\nai_activity_tab=not-a-tab\n")
        .unwrap_err();
    assert!(err.contains("ai_activity_tab"));
    assert_eq!(restored.ai_activity_tab, before);
    let err = restored
        .restore_local("version=1\nai_activity_actor_filter=bad\nvalue\n")
        .unwrap_err();
    assert!(err.contains("malformed") || err.contains("invalid"));
    // Overlay focus opens on the overlay region.
    restored.open_overlay(Overlay::AiActivity);
    assert_eq!(restored.overlay, Overlay::AiActivity);
    assert_eq!(
        restored.focus.focused(),
        crate::ui_session::FocusRegion::Overlay
    );

    let entries = build_palette_entries(
        PaletteContext::new(SimState::Paused, true, false, true, false),
        &restored.layout,
        Language::Ru,
    );
    let entry = entries
        .iter()
        .find(|entry| entry.id == "settings.ai_activity")
        .expect("palette entry");
    assert_eq!(entry.group, PaletteGroup::Settings);
    assert_eq!(entry.shortcut, Some("Ctrl+Shift+A"));
    assert_eq!(entry.action, Some(PaletteAction::OpenAiActivity));
    assert!(entry.label.contains("AI Activity"));
    let found = filter_entries(&entries, "провенанс");
    assert!(found.iter().any(|entry| entry.id == "settings.ai_activity"));
}

#[test]
fn ai_activity_transport_sidecar_queries_are_read_only() {
    let dir = TestDir::new("transport");
    let seed = seed_sidecar_repo(&dir.path);
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .expect("spawn bridge over seeded repo");
    wait_until(
        || {
            let status = bridge.status();
            status.world_id.is_some()
                && status.branch_id == Some(HOST_BRANCH_ID)
                && status.subscription.is_some()
        },
        "initial frame context",
    );
    let status_before = bridge.status();
    let summary_before = world_summary(&bridge);

    // Provenance filtering + pagination.
    let query = |offset, limit, actor: Option<&str>, tick_min: Option<u64>, kind, approval_id| {
        AiActivityProvenanceQuery {
            world_id: Some(HOST_WORLD_ID),
            branch_id: Some(HOST_BRANCH_ID),
            tick_min,
            tick_max: None,
            proposal_id: None,
            approval_id,
            actor_id: actor.map(str::to_owned),
            kind,
            offset,
            limit,
        }
    };
    let rid = bridge
        .ai_activity_query_provenance(query(0, 2, None, None, None, None))
        .unwrap();
    let page = match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::Provenance(page) => page,
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(page.total_matched, 3);
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.offset, 0);
    assert_eq!(page.limit, 2);
    assert!(page.has_more);
    assert_eq!(page.rows[0].id, seed.provenance_ids[0]);

    let rid = bridge
        .ai_activity_query_provenance(query(2, 2, None, None, None, None))
        .unwrap();
    let page = match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::Provenance(page) => page,
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(page.rows.len(), 1);
    assert!(!page.has_more);
    assert_eq!(page.rows[0].id, seed.provenance_ids[2]);

    // Filter by actor, tick, proposal, approval, kind, branch.
    let rid = bridge
        .ai_activity_query_provenance(query(0, 50, Some("agent-beta"), None, None, None))
        .unwrap();
    let page = match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::Provenance(page) => page,
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(page.total_matched, 1);
    assert_eq!(page.rows[0].record.actor_id.as_str(), "agent-beta");

    let rid = bridge
        .ai_activity_query_provenance(query(0, 50, None, Some(6), None, None))
        .unwrap();
    let page = match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::Provenance(page) => page,
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(page.total_matched, 2);

    let mut by_proposal = query(0, 50, None, None, None, None);
    by_proposal.proposal_id = Some(seed.proposal_ids[1]);
    let rid = bridge.ai_activity_query_provenance(by_proposal).unwrap();
    let page = match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::Provenance(page) => page,
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(page.total_matched, 1);
    assert_eq!(page.rows[0].record.proposal_id, seed.proposal_ids[1]);

    let mut by_approval = query(0, 50, None, None, None, Some(seed.approval_ids[2]));
    by_approval.proposal_id = Some(seed.proposal_ids[2]);
    let rid = bridge.ai_activity_query_provenance(by_approval).unwrap();
    let page = match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::Provenance(page) => page,
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(page.total_matched, 1);
    assert_eq!(
        page.rows[0].record.approval.approval_id,
        seed.approval_ids[2]
    );

    let rid = bridge
        .ai_activity_query_provenance(query(
            0,
            50,
            None,
            None,
            Some(ProvenanceKindV1::EnvironmentEdit),
            None,
        ))
        .unwrap();
    let page = match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::Provenance(page) => page,
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(page.total_matched, 3);
    let mut wrong_branch = query(0, 50, None, None, None, None);
    wrong_branch.branch_id = Some(BranchId::from_bytes([0x99; 16]));
    let rid = bridge.ai_activity_query_provenance(wrong_branch).unwrap();
    let page = match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::Provenance(page) => page,
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(page.total_matched, 0);

    let mut invalid = query(0, 50, None, None, None, None);
    invalid.tick_min = Some(10);
    invalid.tick_max = Some(5);
    let rid = bridge.ai_activity_query_provenance(invalid).unwrap();
    let err = wait_v2_reply(&bridge, rid).unwrap_err();
    assert!(err.is_core(SimErrorCode::InvalidArgument), "{err:?}");

    // Proposals + canonical payload.
    let rid = bridge
        .ai_activity_list_proposals(HOST_WORLD_ID, HOST_BRANCH_ID)
        .unwrap();
    let proposals = match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::Proposals(list) => list,
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(proposals.len(), 3);
    let rid = bridge
        .ai_activity_get_proposal_payload(seed.proposal_ids[0])
        .unwrap();
    let payload = match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::ProposalPayload(payload) => *payload,
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(payload, seed.proposals[0]);
    let review = review_proposal_payload(&payload);
    assert!(review.hash_matches);

    // Approvals: found + explicit missing id.
    let rid = bridge
        .ai_activity_get_approvals(vec![
            seed.approval_ids[0],
            seed.missing_approval,
            seed.approval_ids[0],
        ])
        .unwrap();
    match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::Approvals(page) => {
                assert_eq!(page.approvals.len(), 1);
                assert_eq!(page.approvals[0].approval.approval_id, seed.approval_ids[0]);
                assert_eq!(page.approvals[0].state, ApprovalState::Active);
                assert_eq!(page.missing, vec![seed.missing_approval]);
            }
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    }

    // Policy grants: include_inactive toggles honest lifecycle visibility.
    let rid = bridge
        .ai_activity_list_policy_grants(HOST_WORLD_ID, HOST_BRANCH_ID, true)
        .unwrap();
    let grants = match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::PolicyGrants(list) => list,
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(grants.len(), 3);
    assert!(
        grants
            .iter()
            .any(|grant| grant.grant.grant_id == "grant-beta-propose"
                && grant.state == PolicyGrantState::Revoked)
    );
    let rid = bridge
        .ai_activity_list_policy_grants(HOST_WORLD_ID, HOST_BRANCH_ID, false)
        .unwrap();
    let grants = match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::PolicyGrants(list) => list,
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(grants.len(), 2);

    // Research metadata (hash/size/status only, never bytes).
    let rid = bridge
        .ai_activity_research_metadata(vec![seed.job_id.clone(), "missing-job".to_owned()])
        .unwrap();
    match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::Research(page) => {
                assert_eq!(page.jobs.len(), 1);
                assert_eq!(page.jobs[0].job.job_id, seed.job_id);
                assert_eq!(page.jobs[0].artifacts.len(), 1);
                assert_eq!(page.jobs[0].artifacts[0].content_hash, seed.artifact_hash);
                assert_eq!(page.jobs[0].artifacts[0].size_bytes, 4096);
                assert_eq!(page.jobs[0].artifacts[0].media_type, "application/json");
                assert_eq!(page.missing, vec!["missing-job".to_owned()]);
            }
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    }

    // Quota account + ledger read-only.
    let missing_scope = format!("{QUOTA_SCOPE_ACTOR_PREFIX}none");
    let rid = bridge
        .ai_activity_quota_snapshot(vec![
            (
                seed.quota_scope.clone(),
                QUOTA_UNIT_REQUEST_COUNT.to_owned(),
            ),
            (missing_scope.clone(), QUOTA_UNIT_REQUEST_COUNT.to_owned()),
        ])
        .unwrap();
    match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::Quota(snapshot) => {
                assert_eq!(snapshot.accounts.len(), 2);
                let account = &snapshot.accounts[0];
                assert_eq!(account.account.scope, seed.quota_scope);
                assert_eq!(account.account.consumed, 3);
                assert_eq!(account.account.reserved, 1);
                assert_eq!(account.account.soft_limit, Some(5));
                assert_eq!(account.account.hard_limit, Some(10));
                assert_eq!(account.ledger.len(), 2);
                assert_eq!(account.ledger[0].operation, "reserve");
                assert_eq!(account.ledger[1].operation, "consume_reserved");
                let absent = &snapshot.accounts[1];
                assert_eq!(absent.account.scope, missing_scope);
                assert_eq!(absent.account.updated_at, 0);
                assert!(absent.ledger.is_empty());
            }
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    }

    // Read-only guarantee: revision/tick/frames/world summary unchanged.
    let status_after = bridge.status();
    assert_eq!(status_before.revision, status_after.revision);
    assert_eq!(status_before.tick, status_after.tick);
    assert_eq!(status_before.last_frame_id, status_after.last_frame_id);
    assert_eq!(
        status_before.frames_published,
        status_after.frames_published
    );
    assert_eq!(
        status_before.frames_delivered,
        status_after.frames_delivered
    );
    assert_eq!(world_summary(&bridge), summary_before);

    // Same query helpers do not change provenance/proposal counts on re-read.
    let rid = bridge
        .ai_activity_query_provenance(query(0, 50, None, None, None, None))
        .unwrap();
    match wait_v2_reply(&bridge, rid).unwrap() {
        V2BridgeResult::AiActivity(result) => match *result {
            AiActivityResult::Provenance(page) => assert_eq!(page.total_matched, 3),
            other => panic!("unexpected result {other:?}"),
        },
        other => panic!("unexpected reply {other:?}"),
    }

    // Demo/no-repository bridge: every AI Activity op returns honest Unavailable.
    let demo = SimBridge::spawn_demo(1);
    let expect_unavailable = |label: &str, request_id: Result<u128, V2BridgeError>| {
        let request_id = request_id.expect("queued");
        let err = wait_v2_reply(&demo, request_id).unwrap_err();
        assert!(
            err.is_core(SimErrorCode::CheckpointUnavailable),
            "{label}: {err:?}"
        );
    };
    expect_unavailable(
        "provenance",
        demo.ai_activity_query_provenance(AiActivityProvenanceQuery::default()),
    );
    expect_unavailable(
        "proposals",
        demo.ai_activity_list_proposals(HOST_WORLD_ID, HOST_BRANCH_ID),
    );
    expect_unavailable(
        "payload",
        demo.ai_activity_get_proposal_payload(ProposalId::from_bytes([1; 16])),
    );
    expect_unavailable("approvals", demo.ai_activity_get_approvals(vec![]));
    expect_unavailable(
        "grants",
        demo.ai_activity_list_policy_grants(HOST_WORLD_ID, HOST_BRANCH_ID, true),
    );
    expect_unavailable("research", demo.ai_activity_research_metadata(vec![]));
    expect_unavailable(
        "quota",
        demo.ai_activity_quota_snapshot(vec![(
            "actor:x".to_owned(),
            QUOTA_UNIT_REQUEST_COUNT.to_owned(),
        )]),
    );
}

fn open_desktop(bridge: SimBridge) -> (TestApp, TestAppWindow<VitageneDesktop>) {
    let mut app = TestApp::new();
    let mut window =
        app.open_window(|window, cx| VitageneDesktop::new_for_test(window, cx, bridge));
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();
    (app, window)
}

fn key_event(key: &str, modifiers: Modifiers) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke {
            modifiers,
            key: key.to_owned(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    }
}

fn pump(
    window: &mut TestAppWindow<VitageneDesktop>,
    what: &str,
    mut done: Box<dyn FnMut(&VitageneDesktop) -> bool>,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let mut finished = false;
        window.update(|view, _, cx| {
            view.poll_bridge(Instant::now());
            finished = done(view);
            cx.notify();
        });
        if finished {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(4));
    }
}

fn wait_bridge_v2_window(
    window: &mut TestAppWindow<VitageneDesktop>,
    request_id: u128,
) -> Result<V2BridgeResult, V2BridgeError> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let mut found: Option<Result<V2BridgeResult, V2BridgeError>> = None;
        window.update(|view, _, _| {
            for reply in view.bridge.take_v2_results() {
                if reply.request_id == request_id {
                    found = Some(reply.result);
                }
            }
        });
        if let Some(result) = found {
            return result;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for bridge v2 reply {request_id}"
        );
        thread::sleep(Duration::from_millis(3));
    }
}

#[test]
fn ai_activity_overlay_approval_inbox_trusted_approve_revoke() {
    let (bridge, _dir) = open_repo_bridge("approval-ui");
    let actor = ActorId::new(LOCAL_ACTOR_ID).unwrap();
    grant_direct(&bridge, &actor, CAP_INTERVENTION_PROPOSE);
    let proposal = propose_direct(&bridge, &actor, inject_draft("ai-ui-approve-key"))
        .expect("proposal created");
    let proposal_id = proposal.proposal_id;
    let (mut app, mut window) = open_desktop(bridge);
    pump(
        &mut window,
        "initial frame",
        Box::new(|view| {
            view.bridge.status().subscription.is_some()
                && view.bridge.status().branch_id == Some(HOST_BRANCH_ID)
        }),
    );
    let revision_before = window.update(|view, _, cx| {
        view.open_ai_activity(cx);
        assert_eq!(view.ui.overlay, Overlay::AiActivity);
        view.bridge.status().revision
    });
    pump(
        &mut window,
        "ai activity proposals + payload loaded",
        Box::new(move |view| {
            let state = &view.ai_activity;
            state.proposals_state == AiLoadState::Loaded
                && state.selected_proposal == Some(proposal_id)
                && state.review_for(proposal_id).is_some()
                && state.approvals_state == AiLoadState::Empty
                && !state.has_pending_work()
        }),
    );
    window.update(|view, _, cx| {
        let state = &view.ai_activity;
        // Opening/reviewing must not auto-approve anything.
        assert!(state.approvals.is_empty());
        assert!(state.known_approval_ids.is_empty());
        let review = state.review_for(proposal_id).expect("review loaded");
        assert!(review.hash_matches);
        assert!(review.summary().contains("InjectGenome"));
        assert!(!review.summary().contains("GENE Main"));
        assert_eq!(state.block, None);
        view.ai_activity_approve_selected_action(cx);
    });
    pump(
        &mut window,
        "trusted approval issued and loaded back",
        Box::new(move |view| {
            let state = &view.ai_activity;
            state.approvals.iter().any(|row| {
                row.approval.proposal_id == proposal_id && row.state == ApprovalState::Active
            }) && state.approvals_state == AiLoadState::Loaded
                && !state.has_pending_work()
        }),
    );
    let (approval_id, approval_expires) = window.update(|view, _, cx| {
        let state = &view.ai_activity;
        assert_eq!(state.status_note_key, Some("ai.note.approved"));
        let stored = state
            .approvals
            .iter()
            .find(|row| row.approval.proposal_id == proposal_id)
            .expect("approval");
        assert!(stored.approval.single_use);
        assert_eq!(stored.approval.approver.as_str(), TRUSTED_UI_ACTOR);
        assert_eq!(
            stored.approval.content_hash,
            state.proposal_meta(proposal_id).unwrap().content_hash
        );
        assert!(stored.approval.expires_at_tick > stored.approval.issued_at_tick);
        let approval_id = stored.approval.approval_id;
        let expires = stored.approval.expires_at_tick;
        view.ai_activity_revoke_approval_action(approval_id, cx);
        (approval_id, expires)
    });
    assert!(approval_expires > 0);
    pump(
        &mut window,
        "approval revoked",
        Box::new(move |view| {
            let state = &view.ai_activity;
            state.approvals.iter().any(|row| {
                row.approval.approval_id == approval_id && row.state == ApprovalState::Revoked
            }) && state.approvals_state == AiLoadState::Loaded
                && !state.has_pending_work()
        }),
    );
    window.update(|view, _, cx| {
        assert_eq!(
            view.ai_activity.status_note_key,
            Some("ai.note.approval_revoked")
        );
        view.ai_activity_revoke_proposal_action(proposal_id, cx);
    });
    pump(
        &mut window,
        "proposal revoked",
        Box::new(move |view| {
            let state = &view.ai_activity;
            state
                .proposal_meta(proposal_id)
                .is_some_and(|meta| meta.state == ProposalState::Revoked)
                && state.proposals_state == AiLoadState::Loaded
                && !state.has_pending_work()
        }),
    );
    window.update(|view, _, cx| {
        assert_eq!(
            view.ai_activity.status_note_key,
            Some("ai.note.proposal_revoked")
        );
        assert_eq!(view.bridge.status().revision, revision_before);
        // Render every AI Activity tab with populated/revoked data.
        for tab in AiActivityTab::ALL {
            view.ai_activity.tab = tab;
            cx.notify();
        }
        cx.notify();
    });
    for tab in AiActivityTab::ALL {
        window.update(|view, _, cx| {
            view.ai_activity.tab = tab;
            cx.notify();
        });
        window.draw();
    }
    window.update(|view, _, cx| view.close_overlay(cx));
    window.draw();
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn ai_activity_pause_agent_revokes_grants_and_blocks_until_regrant() {
    let (bridge, _dir) = open_repo_bridge("pause-ui");
    let actor = ActorId::new(LOCAL_ACTOR_ID).unwrap();
    grant_direct(&bridge, &actor, CAP_INTERVENTION_PROPOSE);
    grant_direct(&bridge, &actor, CAP_INTERVENTION_EXECUTE);
    let proposal =
        propose_direct(&bridge, &actor, inject_draft("ai-pause-key-1")).expect("proposal");
    let approval = approve_direct(&bridge, &proposal).expect("approval");
    let execute = execute_request(&proposal, &approval, "ai-pause-exec-1");
    let (mut app, mut window) = open_desktop(bridge);
    pump(
        &mut window,
        "initial frame",
        Box::new(|view| {
            view.bridge.status().subscription.is_some()
                && view.bridge.status().branch_id == Some(HOST_BRANCH_ID)
        }),
    );
    window.update(|view, _, cx| {
        view.open_ai_activity(cx);
        view.ai_activity.tab = AiActivityTab::Agents;
        cx.notify();
    });
    pump(
        &mut window,
        "grants loaded in AI Activity",
        Box::new(|view| {
            let state = &view.ai_activity;
            state.grants_state == AiLoadState::Loaded
                && state.active_intervention_grants_for(LOCAL_ACTOR_ID).len() == 2
                && state.proposals_state == AiLoadState::Loaded
                && !state.has_pending_work()
        }),
    );
    window.update(|view, _, cx| {
        view.ai_activity_pause_selected_actor_action(cx);
        assert_eq!(
            view.ai_activity.pause_confirm.as_deref(),
            Some(LOCAL_ACTOR_ID)
        );
        assert!(view.ai_activity.pause_batch.is_none());
        assert_eq!(
            view.ai_activity
                .active_intervention_grants_for(LOCAL_ACTOR_ID)
                .len(),
            2
        );
        // Second explicit action confirms the pause.
        view.ai_activity_pause_selected_actor_action(cx);
        assert!(view.ai_activity.pause_batch.is_some());
    });
    pump(
        &mut window,
        "pause revokes active intervention grants",
        Box::new(|view| {
            let state = &view.ai_activity;
            state.pause_batch.is_none()
                && state.grants_state == AiLoadState::Loaded
                && state
                    .active_intervention_grants_for(LOCAL_ACTOR_ID)
                    .is_empty()
                && !state.has_pending_work()
        }),
    );
    window.update(|view, _, cx| {
        assert_eq!(view.ai_activity.status_note_key, Some("ai.note.paused"));
        let _ = cx;
    });

    // Propose is denied after pause and succeeds again after explicit re-grant.
    let rid = window.update(|view, _, _| {
        view.bridge
            .v2_request(
                actor.clone(),
                SimV2RequestPayloadV1::Propose(Box::new(inject_draft("ai-pause-key-2"))),
            )
            .unwrap()
    });
    let denied = wait_bridge_v2_window(&mut window, rid).unwrap_err();
    assert!(denied.is_policy_denied(), "{denied:?}");
    window.update(|view, _, cx| {
        view.ai_activity_regrant_action(CAP_INTERVENTION_PROPOSE, cx);
        cx.notify();
    });
    pump(
        &mut window,
        "re-grant propose",
        Box::new(|view| {
            let state = &view.ai_activity;
            state.status_note_key == Some("ai.note.regranted_propose")
                && state.grants.iter().any(|grant| {
                    grant.grant.actor_id.as_str() == LOCAL_ACTOR_ID
                        && grant.grant.capability == CAP_INTERVENTION_PROPOSE
                        && AiActivityState::grant_usable_at(grant, state.current_tick)
                })
                && !state.has_pending_work()
        }),
    );
    let rid = window.update(|view, _, _| {
        view.bridge
            .v2_request(
                actor.clone(),
                SimV2RequestPayloadV1::Propose(Box::new(inject_draft("ai-pause-key-3"))),
            )
            .unwrap()
    });
    match wait_bridge_v2_window(&mut window, rid).expect("re-granted propose succeeds") {
        V2BridgeResult::Host(reply) => assert!(matches!(
            reply.body,
            SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::ProposalReceipt(_))
        )),
        other => panic!("unexpected reply {other:?}"),
    }

    // Execute is denied after pause (approval remains active) and succeeds
    // after explicit re-grant of intervention.execute.
    let rid = window.update(|view, _, _| {
        view.bridge
            .v2_request(
                actor.clone(),
                SimV2RequestPayloadV1::Execute(Box::new(execute.clone())),
            )
            .unwrap()
    });
    let denied = wait_bridge_v2_window(&mut window, rid).unwrap_err();
    assert!(denied.is_policy_denied(), "{denied:?}");
    window.update(|view, _, cx| {
        view.ai_activity_regrant_action(CAP_INTERVENTION_EXECUTE, cx);
        cx.notify();
    });
    pump(
        &mut window,
        "re-grant execute",
        Box::new(|view| {
            let state = &view.ai_activity;
            state.status_note_key == Some("ai.note.regranted_execute")
                && state.grants.iter().any(|grant| {
                    grant.grant.actor_id.as_str() == LOCAL_ACTOR_ID
                        && grant.grant.capability == CAP_INTERVENTION_EXECUTE
                        && AiActivityState::grant_usable_at(grant, state.current_tick)
                })
                && !state.has_pending_work()
        }),
    );
    let rid = window.update(|view, _, _| {
        view.bridge
            .v2_request(
                actor.clone(),
                SimV2RequestPayloadV1::Execute(Box::new(execute)),
            )
            .unwrap()
    });
    match wait_bridge_v2_window(&mut window, rid).expect("re-granted execute succeeds") {
        V2BridgeResult::Host(reply) => assert!(matches!(
            reply.body,
            SimV2ReplyBodyV1::Result(SimV2ReplyResultV1::InterventionApplied(_))
        )),
        other => panic!("unexpected reply {other:?}"),
    }
    window.draw();
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn ai_activity_shortcut_palette_keyboard_render_and_honest_unavailable() {
    let (mut app, mut window) = open_desktop(SimBridge::spawn_demo(4));
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        view.on_root_key_down(
            &key_event(
                "a",
                Modifiers {
                    control: true,
                    shift: true,
                    ..Modifiers::none()
                },
            ),
            window,
            cx,
        );
        assert_eq!(view.ui.overlay, Overlay::AiActivity);
        assert_eq!(view.ai_activity.tab, AiActivityTab::Activity);
        assert_eq!(view.ai_activity.focus, AiActivityFocus::Tabs);
        // Tab switching and focus cycling.
        view.ai_activity_handle_key(&key_event("2", Modifiers::none()), cx);
        assert_eq!(view.ai_activity.tab, AiActivityTab::Approvals);
        view.ai_activity_handle_key(&key_event("3", Modifiers::none()), cx);
        assert_eq!(view.ai_activity.tab, AiActivityTab::Agents);
        view.ai_activity_handle_key(&key_event("4", Modifiers::none()), cx);
        assert_eq!(view.ai_activity.tab, AiActivityTab::Research);
        view.ai_activity_handle_key(&key_event("5", Modifiers::none()), cx);
        assert_eq!(view.ai_activity.tab, AiActivityTab::Quota);
        view.ai_activity_handle_key(&key_event("1", Modifiers::none()), cx);
        assert_eq!(view.ai_activity.tab, AiActivityTab::Activity);
        view.ai_activity_handle_key(&key_event("tab", Modifiers::none()), cx);
        assert_eq!(view.ai_activity.focus, AiActivityFocus::List);
        view.ai_activity_handle_key(&key_event("tab", Modifiers::none()), cx);
        assert_eq!(view.ai_activity.focus, AiActivityFocus::Actions);
        // Filters mutate state and request refreshed read-only provenance.
        view.ai_activity_handle_key(&key_event("k", Modifiers::none()), cx);
        assert_eq!(
            view.ai_activity.kind_filter,
            ActivityKindFilter::InjectGenome
        );
        view.ai_activity_handle_key(&key_event("b", Modifiers::none()), cx);
        assert!(!view.ai_activity.branch_scoped);
        view.ai_activity_handle_key(&key_event("t", Modifiers::none()), cx);
        assert_eq!(view.ai_activity.tick_window, TickWindow::Last100);
        cx.notify();
    });
    pump(
        &mut window,
        "demo AI Activity honest unavailable",
        Box::new(|view| {
            let state = &view.ai_activity;
            state.provenance_state == AiLoadState::Unavailable
                && state.proposals_state == AiLoadState::Unavailable
                && state.approvals_state == AiLoadState::Unavailable
                && state.grants_state == AiLoadState::Unavailable
                && state.research_state == AiLoadState::Unavailable
                && state.quota_state == AiLoadState::Unavailable
                && !state.has_pending_work()
                && !state.refresh_needed
        }),
    );
    window.update(|view, _, cx| {
        let state = &view.ai_activity;
        assert!(state.provenance.is_empty());
        assert!(state.proposals.is_empty());
        assert!(state.approvals.is_empty());
        assert!(state.grants.is_empty());
        assert!(state.research_jobs.is_empty());
        assert!(state.quota_accounts.is_empty());
        assert!(state.unavailable_reason.is_some());
        assert_eq!(
            state
                .error
                .as_ref()
                .map(V2BridgeError::code_name)
                .as_deref(),
            Some("CheckpointUnavailable")
        );
        assert!(!state.repo_available);
        assert_eq!(
            AiActivityState::policy_store_label_key(false),
            "ai.policy_store.unavailable"
        );
        for tab in AiActivityTab::ALL {
            view.ai_activity.tab = tab;
            cx.notify();
        }
        cx.notify();
    });
    for tab in AiActivityTab::ALL {
        window.update(|view, _, cx| {
            view.ai_activity.tab = tab;
            cx.notify();
        });
        window.draw();
    }
    window.update(|view, window, cx| {
        view.on_root_key_down(&key_event("escape", Modifiers::none()), window, cx);
        assert_eq!(view.ui.overlay, Overlay::None);
        view.invoke_palette_action(PaletteAction::OpenAiActivity, cx);
        assert_eq!(view.ui.overlay, Overlay::AiActivity);
    });
    window.draw();
    drop(window);
    app.update(|cx| cx.shutdown());
}
