//! Acceptance tests for sidecar schema v2, backup/restore and recovery.

use std::fs::{self, FileTimes, OpenOptions};
use std::path::Path;
use std::time::{Duration, SystemTime};

use rusqlite::Connection;
use tempfile::TempDir;
use vitagene_persistence::backup::{
    DEFAULT_BACKUP_STALE_AGE_SECS, cleanup_stale_backup_artifacts, restore_catalog_backup,
};
use vitagene_persistence::{
    CATALOG_FILENAME, CATALOG_SCHEMA_VERSION, CommitRequest, IdempotencyInput, IdempotencyOutcome,
    PolicyGrant, PolicyGrantQuery, PolicyGrantState, ProposalState, ProvenanceFilter,
    ResearchArtifact, ResearchJob, SIDECAR_TABLES, SidecarContext, WorldRepository,
    backup::CatalogBackupInfo, catalog::Catalog, error::PersistenceError,
};
use vitagene_protocol::sim_v2::{
    ActorId, ActorKindV1, ApprovalId, ApprovalReferenceV1, ApprovalV1, ClientIdentityV1,
    EditEnvironmentProposalV1, EnvironmentOperationV1, ExternalConservationDeltaV1, IdempotencyKey,
    InterventionKindV1, InterventionProposalV1, PreconditionsV1, ProposalId, ProposeInterventionV1,
    ProvenanceKindV1, ProvenanceRecordV1, SIM_V2_PROVENANCE_SCHEMA_VERSION, SelectionOriginV1,
    SkillId, SkillRefV1,
};
use vitagene_protocol::{BranchId, Digest, ObjectKind, WorldId, WorldSnapshot};

#[path = "unit/intervention_publication.rs"]
mod publication;

fn world() -> WorldId {
    WorldId::from_bytes([7u8; 16])
}

fn branch() -> BranchId {
    BranchId::from_bytes([3u8; 16])
}

fn ctx(tick: u64, phase: &str, seq: u64) -> SidecarContext {
    SidecarContext::new(world(), branch(), tick, phase, seq).unwrap()
}

fn proposal_with_key(context: &SidecarContext, tag: u8, key: &str) -> InterventionProposalV1 {
    let preconditions = PreconditionsV1 {
        world_id: context.world_id,
        branch_id: context.branch_id,
        world_epoch: 1,
        expected_tick: context.tick,
        expected_revision: 2,
        expected_state_hash: Some(Digest::from_bytes([tag; 32])),
    };
    let intervention = InterventionKindV1::EditEnvironment(EditEnvironmentProposalV1 {
        operations: vec![EnvironmentOperationV1::ApplyMatterPulse {
            field_id: 1,
            layer: 0,
            chunk_x: 0,
            chunk_y: 0,
            delta_q16_16: 65_536,
        }],
        declared_external_delta: ExternalConservationDeltaV1::new(65_536, 0),
        audit_label: "environment-pulse".to_owned(),
        selection_origin: SelectionOriginV1::UserDirected,
    });
    ProposeInterventionV1 {
        preconditions,
        idempotency_key: IdempotencyKey::new(key).unwrap(),
        intervention,
    }
    .into_proposal(ProposalId::from_bytes([tag; 16]))
    .unwrap()
}

fn proposal(context: &SidecarContext, tag: u8) -> InterventionProposalV1 {
    proposal_with_key(context, tag, &format!("proposal-key-{tag}"))
}

fn approval(
    context: &SidecarContext,
    proposal: &InterventionProposalV1,
    tag: u8,
    ttl: u64,
) -> ApprovalV1 {
    ApprovalV1 {
        approval_id: ApprovalId::from_bytes([tag; 16]),
        proposal_id: proposal.proposal_id,
        content_hash: proposal.content_hash,
        approver: ActorId::new("trusted-local-ui").unwrap(),
        issued_at_tick: context.tick,
        expires_at_tick: context.tick + ttl,
        single_use: true,
    }
}

fn provenance(
    context: &SidecarContext,
    proposal: &InterventionProposalV1,
    approval: &ApprovalV1,
) -> ProvenanceRecordV1 {
    let actor = ActorId::new("agent-alpha").unwrap();
    let verifier = ActorId::new("local-ui").unwrap();
    ProvenanceRecordV1 {
        schema_version: SIM_V2_PROVENANCE_SCHEMA_VERSION,
        provenance_kind: ProvenanceKindV1::EnvironmentEdit,
        actor_id: actor.clone(),
        actor_kind: ActorKindV1::AiAgent,
        client_identity: ClientIdentityV1::Verified {
            actor: actor.clone(),
            verifier,
        },
        skill: Some(
            SkillRefV1::new(
                SkillId::new("skill-observer").unwrap(),
                Some("1.0".to_owned()),
            )
            .unwrap(),
        ),
        session_id: 99,
        proposal_id: proposal.proposal_id,
        approval: ApprovalReferenceV1 {
            approval_id: approval.approval_id,
            proposal_id: proposal.proposal_id,
            content_hash: proposal.content_hash,
        },
        idempotency_key: IdempotencyKey::new("provenance-key-1").unwrap(),
        content_hash: proposal.content_hash,
        world_id: context.world_id,
        branch_id: context.branch_id,
        world_epoch: 1,
        applied_at_tick: context.tick,
        revision: 7,
        selection_origin: SelectionOriginV1::UserDirected,
        external_delta: ExternalConservationDeltaV1::new(65_536, 0),
        counts_as_natural_mutation: false,
    }
}

fn raw(path: &Path) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.busy_timeout(Duration::from_secs(5)).unwrap();
    conn
}

fn user_version(path: &Path) -> i64 {
    raw(path)
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap()
}

fn sidecar_table_names(path: &Path) -> Vec<String> {
    let conn = raw(path);
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
        .unwrap();
    let rows = stmt.query_map([], |row| row.get::<_, String>(0)).unwrap();
    rows.map(|r| r.unwrap()).collect()
}

#[test]
fn migration_from_v1_adds_sidecar_tables_and_is_idempotent() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(CATALOG_FILENAME);
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE worlds (
                id BLOB PRIMARY KEY NOT NULL CHECK(length(id) = 16),
                created_at INTEGER NOT NULL,
                config_version INTEGER NOT NULL
             );
             INSERT INTO worlds (id, created_at, config_version) VALUES (X'07070707070707070707070707070707', 1, 1);
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }
    assert_eq!(user_version(&path), 1);

    let catalog = Catalog::open(&path).unwrap();
    assert_eq!(user_version(&path), CATALOG_SCHEMA_VERSION);
    assert_eq!(catalog.path(), path.as_path());
    let tables = sidecar_table_names(&path);
    for expected in SIDECAR_TABLES {
        assert!(
            tables.iter().any(|name| name == expected),
            "missing {expected}"
        );
    }
    let worlds: i64 = raw(&path)
        .query_row("SELECT COUNT(*) FROM worlds", [], |row| row.get(0))
        .unwrap();
    assert_eq!(worlds, 1);

    // Reopen is idempotent and keeps the migrated row.
    drop(catalog);
    let reopened = Catalog::open(&path).unwrap();
    assert_eq!(user_version(&path), CATALOG_SCHEMA_VERSION);
    let worlds: i64 = raw(&path)
        .query_row("SELECT COUNT(*) FROM worlds", [], |row| row.get(0))
        .unwrap();
    assert_eq!(worlds, 1);
    drop(reopened);

    // A fresh v0 catalog also initializes directly at v2.
    let fresh = dir.path().join("fresh.sqlite");
    let _fresh = Catalog::open(&fresh).unwrap();
    assert_eq!(user_version(&fresh), 2);
    let fresh_tables = sidecar_table_names(&fresh);
    for expected in SIDECAR_TABLES {
        assert!(fresh_tables.iter().any(|name| name == expected));
    }
}

#[test]
fn future_catalog_version_is_rejected_cleanly() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(CATALOG_FILENAME);
    drop(Catalog::open(&path).unwrap());
    raw(&path).pragma_update(None, "user_version", 99).unwrap();
    assert!(matches!(
        Catalog::open(&path),
        Err(PersistenceError::UnsupportedCatalogVersion(99))
    ));
    assert_eq!(user_version(&path), 99);
}

#[test]
fn proposals_approvals_provenance_persist_across_reopen() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(CATALOG_FILENAME);
    let catalog = Catalog::open(&path).unwrap();
    let context = ctx(10, "execute", 3);
    let p = proposal(&context, 1);
    let stored = catalog.store_proposal(&context, &p, 50).unwrap();
    assert_eq!(stored.state, ProposalState::Open);
    assert_eq!(stored.intervention_kind, 3);
    assert_eq!(stored.selection_origin, 2);
    assert_eq!(stored.preconditions.expected_revision, 2);

    let a = approval(&context, &p, 2, 20);
    assert!(matches!(
        catalog.issue_approval(&context, &a, false),
        Err(PersistenceError::SidecarConflict { .. })
    ));
    let issued = catalog.issue_approval(&context, &a, true).unwrap();
    assert_eq!(issued.state, vitagene_persistence::ApprovalState::Active);

    drop(catalog);
    let reopened = Catalog::open(&path).unwrap();
    assert_eq!(reopened.get_proposal(p.proposal_id).unwrap(), stored);
    assert_eq!(reopened.get_approval(a.approval_id).unwrap().approval, a);
    assert_eq!(reopened.list_proposals(world(), branch()).unwrap().len(), 1);

    // Consuming the approval atomically consumes the bound proposal.
    let consumed = reopened
        .consume_approval(&context, a.approval_id, p.proposal_id, p.content_hash)
        .unwrap();
    assert_eq!(
        consumed.state,
        vitagene_persistence::ApprovalState::Consumed
    );
    assert_eq!(
        reopened.get_proposal(p.proposal_id).unwrap().state,
        ProposalState::Consumed
    );
    assert!(matches!(
        reopened.consume_approval(&context, a.approval_id, p.proposal_id, p.content_hash),
        Err(PersistenceError::SidecarConflict { .. })
    ));

    // Provenance record stores canonical protocol bytes and is queryable.
    let provenance_context = ctx(11, "commit", 4);
    let record = provenance(&provenance_context, &p, &a);
    let id = reopened
        .put_provenance(&provenance_context, &record)
        .unwrap();
    assert!(matches!(
        reopened.put_provenance(&provenance_context, &record),
        Err(PersistenceError::SidecarConflict { .. })
    ));
    let loaded = reopened.get_provenance(id).unwrap();
    assert_eq!(loaded.record, record);
    assert_eq!(loaded.context, provenance_context);
    let by_context = reopened
        .query_provenance(&ProvenanceFilter {
            world_id: Some(world()),
            branch_id: Some(branch()),
            tick_min: Some(11),
            tick_max: Some(11),
            proposal_id: Some(p.proposal_id),
            actor_id: Some("agent-alpha".to_owned()),
        })
        .unwrap();
    assert_eq!(by_context.len(), 1);
    assert_eq!(by_context[0].id, id);
    let empty = reopened
        .query_provenance(&ProvenanceFilter {
            tick_min: Some(12),
            ..ProvenanceFilter::default()
        })
        .unwrap();
    assert!(empty.is_empty());

    drop(reopened);
    let after_reopen = Catalog::open(&path).unwrap();
    assert_eq!(after_reopen.get_provenance(id).unwrap().record, record);
}

#[test]
fn expiry_and_revocation_transitions_are_enforced() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(CATALOG_FILENAME);
    let catalog = Catalog::open(&path).unwrap();
    let context = ctx(10, "approve", 1);

    // Approval expiry at tick boundary.
    let p1 = proposal(&context, 1);
    let a1 = approval(&context, &p1, 2, 10); // expires at 20
    catalog.store_proposal(&context, &p1, 50).unwrap();
    catalog.issue_approval(&context, &a1, true).unwrap();
    assert_eq!(catalog.expire_approvals(20).unwrap(), 1);
    assert_eq!(
        catalog.get_approval(a1.approval_id).unwrap().state,
        vitagene_persistence::ApprovalState::Expired
    );
    assert!(matches!(
        catalog.consume_approval(&context, a1.approval_id, p1.proposal_id, p1.content_hash),
        Err(PersistenceError::SidecarExpired { .. })
    ));

    // Proposal expiry.
    let p2 = proposal(&context, 2);
    catalog.store_proposal(&context, &p2, 20).unwrap();
    assert_eq!(catalog.expire_proposals(20).unwrap(), 1);
    assert_eq!(
        catalog.get_proposal(p2.proposal_id).unwrap().state,
        ProposalState::Expired
    );
    assert!(matches!(
        catalog.consume_proposal(p2.proposal_id, 20),
        Err(PersistenceError::SidecarExpired { .. })
    ));

    // Approval revocation blocks consumption.
    let p3 = proposal(&context, 3);
    let a3 = approval(&context, &p3, 4, 20);
    catalog.store_proposal(&context, &p3, 50).unwrap();
    catalog.issue_approval(&context, &a3, true).unwrap();
    catalog.revoke_approval(a3.approval_id).unwrap();
    assert!(matches!(
        catalog.revoke_approval(a3.approval_id),
        Err(PersistenceError::SidecarRevoked { .. })
    ));
    assert!(matches!(
        catalog.consume_approval(&context, a3.approval_id, p3.proposal_id, p3.content_hash),
        Err(PersistenceError::SidecarRevoked { .. })
    ));

    // Proposal revocation blocks approval issuance and consumption.
    let p4 = proposal(&context, 4);
    catalog.store_proposal(&context, &p4, 50).unwrap();
    catalog.revoke_proposal(p4.proposal_id).unwrap();
    assert!(matches!(
        catalog.revoke_proposal(p4.proposal_id),
        Err(PersistenceError::SidecarRevoked { .. })
    ));
    assert!(matches!(
        catalog.consume_proposal(p4.proposal_id, 10),
        Err(PersistenceError::SidecarRevoked { .. })
    ));
    let a4 = approval(&context, &p4, 5, 20);
    assert!(matches!(
        catalog.issue_approval(&context, &a4, true),
        Err(PersistenceError::SidecarRevoked { .. })
    ));

    // Wrong content hash is rejected without consuming anything.
    let p5 = proposal(&context, 5);
    let a5 = approval(&context, &p5, 6, 20);
    catalog.store_proposal(&context, &p5, 50).unwrap();
    catalog.issue_approval(&context, &a5, true).unwrap();
    let wrong_hash = Digest::from_bytes([0xAA; 32]);
    assert!(matches!(
        catalog.consume_approval(&context, a5.approval_id, p5.proposal_id, wrong_hash),
        Err(PersistenceError::SidecarConflict { .. })
    ));
    assert_eq!(
        catalog.get_approval(a5.approval_id).unwrap().state,
        vitagene_persistence::ApprovalState::Active
    );
    assert_eq!(
        catalog.get_proposal(p5.proposal_id).unwrap().state,
        ProposalState::Open
    );
}

#[test]
fn idempotency_replay_conflict_and_context_binding() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(CATALOG_FILENAME);
    let catalog = Catalog::open(&path).unwrap();
    let context = ctx(10, "execute", 3);
    let key = IdempotencyKey::new("intervention-idem-1").unwrap();
    let input = IdempotencyInput {
        context: context.clone(),
        key: key.clone(),
        request_id: Some("req-1".to_owned()),
        command_id: Some("cmd-1".to_owned()),
        content_hash: Digest::from_bytes([1u8; 32]),
        proposal_id: Some(ProposalId::from_bytes([2u8; 16])),
        approval_id: Some(ApprovalId::from_bytes([3u8; 16])),
        result_payload: b"canonical-result-v1".to_vec(),
    };
    let first = catalog.record_idempotency(&input).unwrap();
    assert!(!first.is_replayed());
    assert_eq!(first.record().result_payload, b"canonical-result-v1");

    let replay = catalog.record_idempotency(&input).unwrap();
    assert!(replay.is_replayed());
    assert_eq!(replay.record().result_payload, b"canonical-result-v1");
    assert_eq!(replay.record().created_at, first.record().created_at);

    let mut different_content = input.clone();
    different_content.content_hash = Digest::from_bytes([9u8; 32]);
    assert!(matches!(
        catalog.record_idempotency(&different_content),
        Err(PersistenceError::IdempotencyConflict {
            existing_content_hash,
            incoming_content_hash,
            ..
        }) if existing_content_hash == Digest::from_bytes([1u8; 32])
            && incoming_content_hash == Digest::from_bytes([9u8; 32])
    ));

    let mut different_command = input.clone();
    different_command.command_id = Some("cmd-2".to_owned());
    assert!(matches!(
        catalog.record_idempotency(&different_command),
        Err(PersistenceError::SidecarConflict { .. })
    ));

    let mut different_context = input.clone();
    different_context.context = ctx(11, "execute", 3);
    assert!(matches!(
        catalog.record_idempotency(&different_context),
        Err(PersistenceError::SidecarConflict { .. })
    ));

    // Different key is independent.
    let mut other_key = input.clone();
    other_key.key = IdempotencyKey::new("intervention-idem-2").unwrap();
    assert!(matches!(
        catalog.record_idempotency(&other_key).unwrap(),
        IdempotencyOutcome::Created(_)
    ));

    // Reopen keeps durable idempotency and replay result.
    drop(catalog);
    let reopened = Catalog::open(&path).unwrap();
    let stored = reopened
        .get_idempotency(world(), branch(), &key)
        .unwrap()
        .unwrap();
    assert_eq!(stored.result_payload, b"canonical-result-v1");
    assert!(reopened.record_idempotency(&input).unwrap().is_replayed());
    assert!(matches!(
        reopened.record_idempotency(&different_content),
        Err(PersistenceError::IdempotencyConflict { .. })
    ));
}

#[test]
fn policy_grants_context_expiry_usage_and_revocation() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(CATALOG_FILENAME);
    let catalog = Catalog::open(&path).unwrap();
    let context = ctx(10, "execute", 3);
    let actor = ActorId::new("agent-alpha").unwrap();
    let grant = PolicyGrant {
        grant_id: "grant-1".to_owned(),
        actor_id: actor.clone(),
        capability: "intervention.execute".to_owned(),
        context: context.clone(),
        expires_at_tick: 30,
        max_uses: Some(2),
    };
    let stored = catalog.grant_policy(&grant).unwrap();
    assert_eq!(stored.state, PolicyGrantState::Active);
    assert_eq!(stored.uses, 0);

    let used1 = catalog
        .consume_policy_grant("grant-1", &context, &actor, "intervention.execute")
        .unwrap();
    assert_eq!(used1.uses, 1);
    let used2 = catalog
        .consume_policy_grant("grant-1", &context, &actor, "intervention.execute")
        .unwrap();
    assert_eq!(used2.uses, 2);
    assert!(matches!(
        catalog.consume_policy_grant("grant-1", &context, &actor, "intervention.execute"),
        Err(PersistenceError::SidecarConflict { .. })
    ));

    // Context binding is exact.
    let other_context = ctx(10, "execute", 4);
    assert!(matches!(
        catalog.consume_policy_grant("grant-1", &other_context, &actor, "intervention.execute"),
        Err(PersistenceError::SidecarConflict { .. })
    ));

    // Wrong actor/capability.
    let other_actor = ActorId::new("agent-beta").unwrap();
    assert!(matches!(
        catalog.consume_policy_grant("grant-1", &context, &other_actor, "intervention.execute"),
        Err(PersistenceError::SidecarConflict { .. })
    ));
    assert!(matches!(
        catalog.consume_policy_grant("grant-1", &context, &actor, "world.edit"),
        Err(PersistenceError::SidecarConflict { .. })
    ));

    let query = PolicyGrantQuery {
        world_id: Some(world()),
        branch_id: Some(branch()),
        actor_id: Some(actor.clone()),
        capability: Some("intervention.execute".to_owned()),
        include_inactive: false,
    };
    assert_eq!(catalog.query_policy_grants(&query).unwrap().len(), 1);

    // Expiry.
    let expiring = PolicyGrant {
        grant_id: "grant-exp".to_owned(),
        actor_id: actor.clone(),
        capability: "intervention.propose".to_owned(),
        context: context.clone(),
        expires_at_tick: 15,
        max_uses: None,
    };
    catalog.grant_policy(&expiring).unwrap();
    assert_eq!(catalog.expire_policy_grants(15).unwrap(), 1);
    assert_eq!(
        catalog.get_policy_grant("grant-exp").unwrap().state,
        PolicyGrantState::Expired
    );
    assert!(matches!(
        catalog.consume_policy_grant("grant-exp", &context, &actor, "intervention.propose"),
        Err(PersistenceError::SidecarExpired { .. })
    ));

    // Revocation.
    let revocable = PolicyGrant {
        grant_id: "grant-rev".to_owned(),
        actor_id: actor.clone(),
        capability: "intervention.propose".to_owned(),
        context: context.clone(),
        expires_at_tick: 30,
        max_uses: None,
    };
    catalog.grant_policy(&revocable).unwrap();
    catalog.revoke_policy_grant("grant-rev").unwrap();
    assert!(matches!(
        catalog.revoke_policy_grant("grant-rev"),
        Err(PersistenceError::SidecarRevoked { .. })
    ));
    assert!(matches!(
        catalog.consume_policy_grant("grant-rev", &context, &actor, "intervention.propose"),
        Err(PersistenceError::SidecarRevoked { .. })
    ));

    drop(catalog);
    let reopened = Catalog::open(&path).unwrap();
    assert_eq!(reopened.get_policy_grant("grant-1").unwrap().uses, 2);
    assert_eq!(
        reopened.get_policy_grant("grant-rev").unwrap().state,
        PolicyGrantState::Revoked
    );
}

#[test]
fn quota_ledger_accounting_limits_replay_and_reopen() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(CATALOG_FILENAME);
    let catalog = Catalog::open(&path).unwrap();
    let context = ctx(10, "quota", 1);
    let account = catalog
        .set_quota_limits("agent-alpha", "llm_tokens", Some(80), Some(100))
        .unwrap();
    assert_eq!(account.consumed, 0);
    assert_eq!(account.reserved, 0);
    assert_eq!(account.soft_limit, Some(80));
    assert_eq!(account.hard_limit, Some(100));

    let reserved = catalog
        .reserve_quota("agent-alpha", "llm_tokens", 40, &context, Some("res-1"))
        .unwrap();
    assert_eq!(reserved.reserved, 40);
    // Idempotent replay does not double-reserve.
    let replay = catalog
        .reserve_quota("agent-alpha", "llm_tokens", 40, &context, Some("res-1"))
        .unwrap();
    assert_eq!(replay.reserved, 40);
    assert_eq!(
        catalog
            .list_quota_ledger("agent-alpha", "llm_tokens")
            .unwrap()
            .len(),
        1
    );
    // Same key with different amount conflicts.
    assert!(matches!(
        catalog.reserve_quota("agent-alpha", "llm_tokens", 41, &context, Some("res-1")),
        Err(PersistenceError::SidecarConflict { .. })
    ));

    let consumed = catalog
        .consume_reserved_quota("agent-alpha", "llm_tokens", 30, &context, None)
        .unwrap();
    assert_eq!((consumed.consumed, consumed.reserved), (30, 10));
    let released = catalog
        .release_reserved_quota("agent-alpha", "llm_tokens", 10, &context, None)
        .unwrap();
    assert_eq!((released.consumed, released.reserved), (30, 0));

    let direct = catalog
        .consume_quota("agent-alpha", "llm_tokens", 40, &context, None)
        .unwrap();
    assert_eq!(direct.consumed, 70);
    assert!(!direct.soft_limit_exceeded());
    let soft = catalog
        .consume_quota("agent-alpha", "llm_tokens", 15, &context, None)
        .unwrap();
    assert_eq!(soft.consumed, 85);
    assert!(soft.soft_limit_exceeded());

    // Hard limit blocks atomically and does not append a ledger entry.
    assert!(matches!(
        catalog.reserve_quota("agent-alpha", "llm_tokens", 20, &context, None),
        Err(PersistenceError::SidecarQuotaExceeded {
            required: 105,
            limit: 100,
            ..
        })
    ));
    let unchanged = catalog
        .get_quota_account("agent-alpha", "llm_tokens")
        .unwrap();
    assert_eq!((unchanged.consumed, unchanged.reserved), (85, 0));
    assert_eq!(
        catalog
            .list_quota_ledger("agent-alpha", "llm_tokens")
            .unwrap()
            .len(),
        5
    );

    // Insufficient reserved capacity is rejected.
    assert!(matches!(
        catalog.consume_reserved_quota("agent-alpha", "llm_tokens", 1, &context, None),
        Err(PersistenceError::SidecarConflict { .. })
    ));
    assert!(matches!(
        catalog.release_reserved_quota("agent-alpha", "llm_tokens", 1, &context, None),
        Err(PersistenceError::SidecarConflict { .. })
    ));

    let refunded = catalog
        .adjust_consumed_quota("agent-alpha", "llm_tokens", -5, &context, None)
        .unwrap();
    assert_eq!(refunded.consumed, 80);
    let adjusted = catalog
        .adjust_consumed_quota("agent-alpha", "llm_tokens", 1, &context, None)
        .unwrap();
    assert_eq!(adjusted.consumed, 81);
    assert!(matches!(
        catalog.adjust_consumed_quota("agent-alpha", "llm_tokens", -100, &context, None),
        Err(PersistenceError::SidecarConflict { .. })
    ));

    let ledger = catalog
        .list_quota_ledger("agent-alpha", "llm_tokens")
        .unwrap();
    assert_eq!(ledger.len(), 7);
    let ops: Vec<&str> = ledger
        .iter()
        .map(|entry| entry.operation.as_str())
        .collect();
    assert_eq!(
        ops,
        vec![
            "reserve",
            "consume_reserved",
            "release_reserved",
            "consume_direct",
            "consume_direct",
            "adjust",
            "adjust"
        ]
    );
    assert_eq!(ledger[0].context, context);
    assert_eq!(ledger[0].amount, 40);

    drop(catalog);
    let reopened = Catalog::open(&path).unwrap();
    let account = reopened
        .get_quota_account("agent-alpha", "llm_tokens")
        .unwrap();
    assert_eq!((account.consumed, account.reserved), (81, 0));
    assert_eq!(account.hard_limit, Some(100));
    assert_eq!(
        reopened
            .list_quota_ledger("agent-alpha", "llm_tokens")
            .unwrap()
            .len(),
        7
    );
}

#[test]
fn research_metadata_expiry_prune_and_retention() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(CATALOG_FILENAME);
    let catalog = Catalog::open(&path).unwrap();
    let context = ctx(10, "research", 1);

    let job1 = catalog
        .put_research_job(&ResearchJob {
            job_id: "job-unpinned".to_owned(),
            context: context.clone(),
            label: "grid-experiment".to_owned(),
            state: "running".to_owned(),
            pinned: false,
            expires_at_tick: Some(20),
            created_at: 0,
        })
        .unwrap();
    assert!(job1.created_at > 0);
    catalog
        .put_research_job(&ResearchJob {
            job_id: "job-pinned".to_owned(),
            context: context.clone(),
            label: "grid-pinned".to_owned(),
            state: "running".to_owned(),
            pinned: true,
            expires_at_tick: Some(20),
            created_at: 0,
        })
        .unwrap();

    let artifact =
        |id: &str, job: &str, pinned: bool, expiry: Option<u64>, tag: u8| ResearchArtifact {
            artifact_id: id.to_owned(),
            job_id: job.to_owned(),
            context: context.clone(),
            label: "report".to_owned(),
            media_type: "application/json".to_owned(),
            content_hash: Digest::from_bytes([tag; 32]),
            size_bytes: 123,
            pinned,
            expires_at_tick: expiry,
            created_at: 0,
        };
    catalog
        .put_research_artifact(&artifact(
            "art-unpinned",
            "job-unpinned",
            false,
            Some(20),
            1,
        ))
        .unwrap();
    catalog
        .put_research_artifact(&artifact("art-pinned", "job-pinned", true, Some(20), 2))
        .unwrap();
    catalog
        .put_research_artifact(&artifact("art-keep", "job-pinned", false, None, 3))
        .unwrap();
    assert_eq!(
        catalog.list_research_artifacts("job-pinned").unwrap().len(),
        2
    );

    // World/branch mismatch relative to job is rejected.
    let mut wrong = artifact("art-wrong", "job-pinned", false, None, 4);
    wrong.context = ctx(10, "research", 2);
    wrong.context.branch_id = BranchId::from_bytes([9u8; 16]);
    assert!(matches!(
        catalog.put_research_artifact(&wrong),
        Err(PersistenceError::SidecarConflict { .. })
    ));

    let report = catalog.prune_expired_research(20).unwrap();
    assert_eq!(report.artifacts_removed, 1);
    assert_eq!(report.jobs_removed, 1);
    assert_eq!(report.pinned_retained, 2);
    assert!(matches!(
        catalog.get_research_job("job-unpinned"),
        Err(PersistenceError::SidecarNotFound { .. })
    ));
    assert_eq!(
        catalog.list_research_artifacts("job-pinned").unwrap().len(),
        2
    );

    catalog.revoke_research_job("job-pinned").unwrap();
    assert_eq!(
        catalog.get_research_job("job-pinned").unwrap().state,
        "revoked"
    );

    drop(catalog);
    let reopened = Catalog::open(&path).unwrap();
    assert_eq!(
        reopened.get_research_job("job-pinned").unwrap().state,
        "revoked"
    );
    assert_eq!(
        reopened
            .list_research_artifacts("job-pinned")
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn catalog_backup_and_restore_roundtrip() {
    let dir = TempDir::new().unwrap();
    let world_dir = dir.path().join("world");
    let repo = WorldRepository::open(&world_dir).unwrap();
    let snapshot = WorldSnapshot::fixture_v1();
    let checkpoint = repo
        .commit_snapshot(
            &snapshot,
            CommitRequest::manual(branch(), None, "test-build"),
        )
        .unwrap();

    let context = ctx(10, "backup", 1);
    let p = proposal(&context, 1);
    repo.catalog().store_proposal(&context, &p, 50).unwrap();
    repo.catalog()
        .set_quota_limits("agent-alpha", "tokens", Some(10), Some(20))
        .unwrap();
    repo.catalog()
        .reserve_quota("agent-alpha", "tokens", 5, &context, None)
        .unwrap();
    let idem_key = IdempotencyKey::new("backup-idem").unwrap();
    repo.catalog()
        .record_idempotency(&IdempotencyInput {
            context: context.clone(),
            key: idem_key.clone(),
            request_id: None,
            command_id: None,
            content_hash: Digest::from_bytes([4u8; 32]),
            proposal_id: Some(p.proposal_id),
            approval_id: None,
            result_payload: b"backup-result".to_vec(),
        })
        .unwrap();

    let backup_path = dir.path().join("exports").join("catalog-backup.sqlite");
    let info: CatalogBackupInfo = repo.backup_catalog(&backup_path).unwrap();
    assert_eq!(info.destination, fs::canonicalize(&backup_path).unwrap());
    assert_eq!(info.schema_version, CATALOG_SCHEMA_VERSION);
    assert!(info.size_bytes > 0);
    assert!(backup_path.is_file());
    assert_eq!(user_version(&backup_path), 2);
    assert!(
        !world_dir
            .join("locks")
            .join("catalog.sqlite.backup.lock")
            .exists()
    );

    // Active DB remains intact and writable after backup.
    assert!(repo.verify(true).unwrap().is_ok());
    assert_eq!(repo.load_checkpoint(checkpoint).unwrap(), snapshot);
    let active = repo
        .catalog()
        .get_quota_account("agent-alpha", "tokens")
        .unwrap();
    assert_eq!((active.consumed, active.reserved), (0, 5));

    // Safe target validation.
    assert!(matches!(
        repo.backup_catalog(&backup_path),
        Err(PersistenceError::BackupDestinationExists(_))
    ));
    let live_catalog = world_dir.join(CATALOG_FILENAME);
    assert!(matches!(
        repo.backup_catalog(&live_catalog),
        Err(PersistenceError::InvalidBackupTarget(_))
    ));
    let mut wal = live_catalog.as_os_str().to_os_string();
    wal.push("-wal");
    assert!(matches!(
        repo.backup_catalog(Path::new(&wal)),
        Err(PersistenceError::InvalidBackupTarget(_))
    ));

    // Restore to a new path (never overwrites a live DB), then open it.
    let restored_path = dir.path().join("restored").join("catalog.sqlite");
    let restored = restore_catalog_backup(&backup_path, &restored_path).unwrap();
    assert_eq!(restored.schema_version, CATALOG_SCHEMA_VERSION);
    assert!(matches!(
        restore_catalog_backup(&backup_path, &restored_path),
        Err(PersistenceError::BackupDestinationExists(_))
    ));
    let restored_catalog = Catalog::open(&restored_path).unwrap();
    assert_eq!(
        restored_catalog
            .get_proposal(p.proposal_id)
            .unwrap()
            .content_hash,
        p.content_hash
    );
    let account = restored_catalog
        .get_quota_account("agent-alpha", "tokens")
        .unwrap();
    assert_eq!((account.consumed, account.reserved), (0, 5));
    assert!(
        restored_catalog
            .record_idempotency(&IdempotencyInput {
                context,
                key: idem_key,
                request_id: None,
                command_id: None,
                content_hash: Digest::from_bytes([4u8; 32]),
                proposal_id: Some(p.proposal_id),
                approval_id: None,
                result_payload: b"backup-result".to_vec(),
            })
            .unwrap()
            .is_replayed()
    );
    let checkpoints: i64 = raw(&restored_path)
        .query_row("SELECT COUNT(*) FROM checkpoints", [], |row| row.get(0))
        .unwrap();
    assert_eq!(checkpoints, 1);
    assert!(restored_catalog.get_proposal(p.proposal_id).is_ok());
}

#[test]
fn stale_backup_artifacts_are_cleaned_without_touching_live_db() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(CATALOG_FILENAME);
    let catalog = Catalog::open(&path).unwrap();
    let context = ctx(10, "backup", 1);
    let p = proposal(&context, 1);
    catalog.store_proposal(&context, &p, 50).unwrap();

    let stale_stage = dir
        .path()
        .join(format!("{CATALOG_FILENAME}.backup-staging-old.tmp"));
    fs::write(&stale_stage, b"stale-stage").unwrap();
    let old = SystemTime::now() - Duration::from_secs(DEFAULT_BACKUP_STALE_AGE_SECS + 120);
    OpenOptions::new()
        .write(true)
        .open(&stale_stage)
        .unwrap()
        .set_times(FileTimes::new().set_modified(old))
        .unwrap();

    let fresh_stage = dir
        .path()
        .join(format!("{CATALOG_FILENAME}.backup-staging-fresh.tmp"));
    fs::write(&fresh_stage, b"fresh-stage").unwrap();

    let stale_lock = dir.path().join(format!("{CATALOG_FILENAME}.backup.lock"));
    fs::write(&stale_lock, "pid=1;created_unix=0").unwrap();

    let unrelated_lock = dir.path().join("other.backup.lock");
    fs::write(&unrelated_lock, "pid=2;created_unix=0").unwrap();

    assert!(path.is_file());
    let wal_path = dir.path().join(format!("{CATALOG_FILENAME}-wal"));
    let shm_path = dir.path().join(format!("{CATALOG_FILENAME}-shm"));
    let wal_existed = wal_path.exists();
    let shm_existed = shm_path.exists();

    let report = cleanup_stale_backup_artifacts(
        &path,
        SystemTime::now(),
        Duration::from_secs(DEFAULT_BACKUP_STALE_AGE_SECS),
    )
    .unwrap();
    assert_eq!(report.removed_staging, vec![stale_stage.clone()]);
    assert_eq!(report.removed_locks, vec![stale_lock.clone()]);
    assert!(report.retained_fresh.contains(&fresh_stage));
    assert!(!stale_stage.exists());
    assert!(!stale_lock.exists());
    assert!(fresh_stage.exists());
    assert!(unrelated_lock.exists());
    assert!(path.is_file());
    if wal_existed {
        assert!(wal_path.is_file(), "live WAL must never be removed");
    }
    if shm_existed {
        assert!(shm_path.is_file(), "live SHM must never be removed");
    }

    // Reopen cleans stale artifacts from a crashed backup, retains live DB.
    fs::write(&stale_stage, b"stale-stage-2").unwrap();
    OpenOptions::new()
        .write(true)
        .open(&stale_stage)
        .unwrap()
        .set_times(FileTimes::new().set_modified(old))
        .unwrap();
    fs::write(&stale_lock, "pid=1;created_unix=0").unwrap();
    drop(catalog);
    let reopened = Catalog::open(&path).unwrap();
    assert!(!stale_stage.exists());
    assert!(!stale_lock.exists());
    assert!(fresh_stage.exists());
    assert_eq!(
        reopened.get_proposal(p.proposal_id).unwrap().proposal_id,
        p.proposal_id
    );

    // A fresh backup lock blocks backup with an explicit lock error.
    let fresh_lock = dir.path().join(format!("{CATALOG_FILENAME}.backup.lock"));
    fs::write(&fresh_lock, "pid=12345;created_unix=9999999999").unwrap();
    let destination = dir.path().join("blocked-backup.sqlite");
    assert!(matches!(
        reopened.backup_to(&destination),
        Err(PersistenceError::RepositoryLocked(_))
    ));
    assert!(fresh_lock.exists());
    assert!(!destination.exists());
    fs::remove_file(&fresh_lock).unwrap();
    fs::remove_file(&fresh_stage).unwrap();
}

#[test]
fn transactions_roll_back_on_simulated_sqlite_failures() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(CATALOG_FILENAME);
    let catalog = Catalog::open(&path).unwrap();
    let context = ctx(10, "execute", 1);

    let p = proposal(&context, 1);
    let a = approval(&context, &p, 2, 20);
    catalog.store_proposal(&context, &p, 50).unwrap();
    catalog.issue_approval(&context, &a, true).unwrap();

    // Fail the approval update after the proposal update inside consume_approval.
    raw(&path)
        .execute_batch(
            "CREATE TRIGGER fail_approval_update BEFORE UPDATE ON sidecar_approvals \
             BEGIN SELECT RAISE(ABORT, 'simulated approval failure'); END;",
        )
        .unwrap();
    assert!(
        catalog
            .consume_approval(&context, a.approval_id, p.proposal_id, p.content_hash)
            .is_err()
    );
    assert_eq!(
        catalog.get_approval(a.approval_id).unwrap().state,
        vitagene_persistence::ApprovalState::Active
    );
    assert_eq!(
        catalog.get_proposal(p.proposal_id).unwrap().state,
        ProposalState::Open
    );
    raw(&path)
        .execute_batch("DROP TRIGGER fail_approval_update;")
        .unwrap();
    assert_eq!(
        catalog
            .consume_approval(&context, a.approval_id, p.proposal_id, p.content_hash)
            .unwrap()
            .state,
        vitagene_persistence::ApprovalState::Consumed
    );

    // Fail the ledger insert after the account update inside reserve_quota.
    catalog
        .set_quota_limits("agent-alpha", "tokens", None, Some(100))
        .unwrap();
    raw(&path)
        .execute_batch(
            "CREATE TRIGGER fail_ledger_insert BEFORE INSERT ON sidecar_quota_ledger \
             BEGIN SELECT RAISE(ABORT, 'simulated ledger failure'); END;",
        )
        .unwrap();
    assert!(
        catalog
            .reserve_quota("agent-alpha", "tokens", 25, &context, None)
            .is_err()
    );
    let account = catalog.get_quota_account("agent-alpha", "tokens").unwrap();
    assert_eq!((account.consumed, account.reserved), (0, 0));
    assert!(
        catalog
            .list_quota_ledger("agent-alpha", "tokens")
            .unwrap()
            .is_empty()
    );
    raw(&path)
        .execute_batch("DROP TRIGGER fail_ledger_insert;")
        .unwrap();
    let account = catalog
        .reserve_quota("agent-alpha", "tokens", 25, &context, None)
        .unwrap();
    assert_eq!(account.reserved, 25);
    assert_eq!(
        catalog
            .list_quota_ledger("agent-alpha", "tokens")
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn sidecar_schema_has_no_prompt_or_secret_columns_and_rejects_secrets() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(CATALOG_FILENAME);
    let catalog = Catalog::open(&path).unwrap();
    {
        let conn = raw(&path);
        for table in SIDECAR_TABLES {
            let mut stmt = conn
                .prepare(&format!("PRAGMA table_info({table})"))
                .unwrap();
            let columns: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(1))
                .unwrap()
                .map(|r| r.unwrap().to_ascii_lowercase())
                .collect();
            assert!(!columns.is_empty(), "missing columns for {table}");
            for column in columns {
                for banned in [
                    "prompt",
                    "secret",
                    "password",
                    "transcript",
                    "message_body",
                    "raw_text",
                ] {
                    assert!(
                        !column.contains(banned),
                        "sidecar table {table} must not have column {column}"
                    );
                }
            }
        }
    }

    let context = ctx(10, "execute", 1);
    let secret_proposal = proposal_with_key(&context, 1, "sk-live-token");
    assert!(matches!(
        catalog.store_proposal(&context, &secret_proposal, 50),
        Err(PersistenceError::SidecarSensitiveMaterial { .. })
    ));
    assert!(
        catalog
            .list_proposals(world(), branch())
            .unwrap()
            .is_empty()
    );

    let actor = ActorId::new("agent-alpha").unwrap();
    let secret_grant = PolicyGrant {
        grant_id: "grant-1".to_owned(),
        actor_id: actor.clone(),
        capability: "api_key=abc".to_owned(),
        context: context.clone(),
        expires_at_tick: 30,
        max_uses: None,
    };
    assert!(matches!(
        catalog.grant_policy(&secret_grant),
        Err(PersistenceError::SidecarSensitiveMaterial { .. })
    ));

    assert!(matches!(
        catalog.put_research_job(&ResearchJob {
            job_id: "job-1".to_owned(),
            context: context.clone(),
            label: "system prompt password".to_owned(),
            state: "queued".to_owned(),
            pinned: false,
            expires_at_tick: None,
            created_at: 0,
        }),
        Err(PersistenceError::SidecarSensitiveMaterial { .. })
    ));

    let mut provenance_record = provenance(&context, &proposal(&context, 2), &{
        let p = proposal(&context, 2);
        approval(&context, &p, 3, 20)
    });
    provenance_record.actor_id = ActorId::new("ghp_abc").unwrap();
    provenance_record.client_identity =
        ClientIdentityV1::Claimed(provenance_record.actor_id.clone());
    assert!(matches!(
        catalog.put_provenance(&context, &provenance_record),
        Err(PersistenceError::SidecarSensitiveMaterial { .. })
    ));

    assert!(matches!(
        catalog.record_idempotency(&IdempotencyInput {
            context: context.clone(),
            key: IdempotencyKey::new("idem-1").unwrap(),
            request_id: None,
            command_id: None,
            content_hash: Digest::from_bytes([1u8; 32]),
            proposal_id: None,
            approval_id: None,
            result_payload: b"Authorization: Bearer abc".to_vec(),
        }),
        Err(PersistenceError::SidecarSensitiveMaterial { .. })
    ));

    // Invalid context text is rejected.
    assert!(matches!(
        SidecarContext::new(world(), branch(), 1, "bad\nphase", 0),
        Err(PersistenceError::InvalidRequest(_))
    ));
}

#[test]
fn sidecar_v2_is_isolated_from_v1_manifest_state_hash_and_vgs() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path().join("world")).unwrap();
    let snapshot = WorldSnapshot::fixture_v1();
    let checkpoint = repo
        .commit_snapshot(
            &snapshot,
            CommitRequest::manual(branch(), None, "test-build"),
        )
        .unwrap();
    let manifest_before = repo.load_manifest(checkpoint).unwrap();
    let state_hash_before = manifest_before.state_hash;

    let count = |table: &str| -> i64 {
        raw(repo.catalog().path())
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    };
    let worlds_before = count("worlds");
    let branches_before = count("branches");
    let checkpoints_before = count("checkpoints");
    let objects_before = count("objects");
    let cp_objects_before = count("checkpoint_objects");

    let context = ctx(10, "execute", 1);
    let p = proposal(&context, 1);
    repo.catalog().store_proposal(&context, &p, 50).unwrap();
    let a = approval(&context, &p, 2, 20);
    repo.catalog().issue_approval(&context, &a, true).unwrap();
    let record = provenance(&context, &p, &a);
    repo.catalog().put_provenance(&context, &record).unwrap();
    repo.catalog()
        .record_idempotency(&IdempotencyInput {
            context: context.clone(),
            key: IdempotencyKey::new("isolation-idem").unwrap(),
            request_id: Some("req".to_owned()),
            command_id: Some("cmd".to_owned()),
            content_hash: Digest::from_bytes([5u8; 32]),
            proposal_id: Some(p.proposal_id),
            approval_id: Some(a.approval_id),
            result_payload: b"result".to_vec(),
        })
        .unwrap();
    repo.catalog()
        .set_quota_limits("agent-alpha", "tokens", None, Some(10))
        .unwrap();
    repo.catalog()
        .reserve_quota("agent-alpha", "tokens", 2, &context, None)
        .unwrap();
    repo.catalog()
        .put_research_job(&ResearchJob {
            job_id: "isolation-job".to_owned(),
            context: context.clone(),
            label: "isolation".to_owned(),
            state: "done".to_owned(),
            pinned: true,
            expires_at_tick: None,
            created_at: 0,
        })
        .unwrap();

    assert_eq!(count("worlds"), worlds_before);
    assert_eq!(count("branches"), branches_before);
    assert_eq!(count("checkpoints"), checkpoints_before);
    assert_eq!(count("objects"), objects_before);
    assert_eq!(count("checkpoint_objects"), cp_objects_before);
    let manifest_after = repo.load_manifest(checkpoint).unwrap();
    assert_eq!(manifest_after, manifest_before);
    assert_eq!(manifest_after.state_hash, state_hash_before);
    assert_eq!(repo.load_checkpoint(checkpoint).unwrap(), snapshot);
    assert!(repo.verify(true).unwrap().is_ok());
    for tag in 1..=14u16 {
        assert!(ObjectKind::from_u16(tag).is_ok());
    }

    // v1 export still succeeds and does not serialize sidecar tables/rows.
    let vgs_path = dir.path().join("export.vgs");
    let export = repo.export_vgs(&[checkpoint], &vgs_path).unwrap();
    assert_eq!(export.root_count, 1);
    assert!(vgs_path.is_file());
    let vgs_bytes = fs::read(&vgs_path).unwrap();
    let haystack = String::from_utf8_lossy(&vgs_bytes);
    for marker in ["sidecar_provenance", "isolation-job", "isolation-idem"] {
        assert!(!haystack.contains(marker), "vgs must not contain {marker}");
    }
}
