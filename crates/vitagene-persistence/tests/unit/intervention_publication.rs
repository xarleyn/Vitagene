//! All fixtures, including competing handles, use a private temporary store.
use super::*;
use vitagene_persistence::repository::{
    InterventionCommit, InterventionCommitOutcome, InterventionSnapshot,
};
use vitagene_persistence::{ApprovalState, CommitProvenance, RepoLimits};
use vitagene_protocol::WorldSnapshotV2;
use vitagene_protocol::sim_v2::{InterventionAppliedV1, InterventionOutcomeV1};

const CAPABILITY: &str = "intervention.execute";
const GRANT: &str = "execute-once";
const SCOPE: &str = "actor-agent-alpha";
const UNIT: &str = "request-count";

struct Intervention {
    before: WorldSnapshotV2,
    after: WorldSnapshotV2,
    proof: CommitProvenance,
}

impl Intervention {
    fn prepare(repo: &WorldRepository) -> Self {
        let mut before = WorldSnapshotV2::fixture_v2();
        before.world_config.world_id = world();
        let mut after = before.clone();
        after.fields.channels[1].current_raw[0] = 65_536;
        let context = ctx(before.scheduler.tick, "execute", 3);
        let proposal = proposal_with_key(&context, 1, "provenance-key-1");
        let approval = approval(&context, &proposal, 2, 30);
        let record = provenance(&context, &proposal, &approval);
        let catalog = repo.catalog();
        catalog.store_proposal(&context, &proposal, 60).unwrap();
        catalog.issue_approval(&context, &approval, true).unwrap();
        catalog
            .grant_policy(&PolicyGrant {
                grant_id: GRANT.to_owned(),
                actor_id: record.actor_id.clone(),
                capability: CAPABILITY.to_owned(),
                context: context.clone(),
                expires_at_tick: 60,
                max_uses: Some(1),
            })
            .unwrap();
        Self {
            before,
            after,
            proof: CommitProvenance { context, record },
        }
    }

    fn request(&self) -> InterventionCommit<'_> {
        fn side(snapshot: &WorldSnapshotV2) -> InterventionSnapshot<'_> {
            InterventionSnapshot {
                snapshot,
                metrics: Default::default(),
                cursor: Default::default(),
            }
        }
        InterventionCommit {
            before: side(&self.before),
            after: side(&self.after),
            expected_head: None,
            engine_build_id: "atomic-execute",
            grant_id: GRANT,
            capability: CAPABILITY,
            quota_scope: SCOPE,
            quota_unit: UNIT,
            provenance: self.proof.clone(),
            outcome: InterventionOutcomeV1::EditedEnvironment {
                operation_count: 1,
                audit_label: "environment-pulse".to_owned(),
            },
        }
    }

    /// No new catalog rows or files may survive a failed first publication.
    fn assert_unpublished(&self, path: &Path) {
        let reader = WorldRepository::open(path).unwrap();
        let catalog = reader.catalog();
        assert!(catalog.branch_rows().unwrap().is_empty());
        assert!(catalog.checkpoint_rows().unwrap().is_empty());
        assert!(catalog.object_rows().unwrap().is_empty());
        assert!(catalog.checkpoint_objects().unwrap().is_empty());
        assert_eq!(reader.storage_usage().unwrap().object_count, 0);
        assert_eq!(reader.storage_usage().unwrap().staging_bytes, 0);
        self.assert_unspent(catalog);
    }

    fn assert_unspent(&self, catalog: &Catalog) {
        let record = &self.proof.record;
        assert_eq!(catalog.get_policy_grant(GRANT).unwrap().uses, 0);
        assert_eq!(
            catalog
                .get_quota_account(SCOPE, UNIT)
                .unwrap()
                .committed()
                .unwrap(),
            0
        );
        assert!(catalog.list_quota_ledger(SCOPE, UNIT).unwrap().is_empty());
        assert_eq!(
            catalog.get_proposal(record.proposal_id).unwrap().state,
            ProposalState::Open
        );
        assert!(
            catalog
                .query_provenance(&ProvenanceFilter::default())
                .unwrap()
                .is_empty()
        );
        assert!(
            catalog
                .get_idempotency(world(), branch(), &record.idempotency_key)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn concurrent_first_save_cannot_be_overwritten_by_an_empty_expected_head() {
    let dir = TempDir::new().unwrap();
    let publisher = WorldRepository::open(dir.path()).unwrap();
    let intervention = Intervention::prepare(&publisher);
    let other = WorldRepository::open(dir.path()).unwrap();
    let root = other
        .commit_snapshot_v2(
            &intervention.before,
            CommitRequest::manual(branch(), None, "other").with_pinned(false),
        )
        .unwrap();
    let rows = other.catalog().checkpoint_rows().unwrap();
    let objects = other.catalog().object_rows().unwrap();
    let result = publisher.commit_intervention_v2(intervention.request());
    assert!(matches!(result, Err(PersistenceError::StaleHead {
        expected: None, actual: Some(id), ..
    }) if id == root));
    assert_eq!(other.branch_head(branch()).unwrap(), Some(root));
    assert_eq!(other.catalog().checkpoint_rows().unwrap(), rows);
    assert_eq!(other.catalog().object_rows().unwrap(), objects);
    assert_eq!(
        other.storage_usage().unwrap().object_count,
        objects.len() as u64
    );
    assert_eq!(other.load_checkpoint_v2(root).unwrap(), intervention.before);
    intervention.assert_unspent(other.catalog());
}

#[test]
fn second_snapshot_does_not_fit_first_snapshots_disk_budget() {
    let dir = TempDir::new().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let intervention = Intervention::prepare(&repo);
    let try_budget = |hard_quota_bytes| {
        repo.set_repo_limits(RepoLimits {
            soft_quota_bytes: 0,
            hard_quota_bytes,
        })
        .unwrap();
        let Err(PersistenceError::QuotaExceeded { required_bytes, .. }) =
            repo.commit_intervention_v2(intervention.request())
        else {
            panic!("disk quota must reject the publication");
        };
        required_bytes
    };
    let first = try_budget(0);
    let both = try_budget(first);
    assert!(both > first);
    intervention.assert_unpublished(dir.path());
}

#[test]
fn rechecks_grant_quota_and_approval_after_preparation() {
    for reason in ["grant", "quota", "approval"] {
        let dir = TempDir::new().unwrap();
        let publisher = WorldRepository::open(dir.path()).unwrap();
        let intervention = Intervention::prepare(&publisher);
        let approval = intervention.proof.record.approval.approval_id;
        let other = WorldRepository::open(dir.path()).unwrap();
        let catalog = other.catalog();
        match reason {
            "grant" => catalog.revoke_policy_grant(GRANT).unwrap(),
            "quota" => {
                catalog
                    .set_quota_limits(SCOPE, UNIT, None, Some(0))
                    .unwrap();
            }
            "approval" => catalog.revoke_approval(approval).unwrap(),
            _ => unreachable!(),
        }
        let expected = catalog.get_approval(approval).unwrap();
        let result = publisher.commit_intervention_v2(intervention.request());
        assert!(
            matches!(
                (reason, result),
                (
                    "grant",
                    Err(PersistenceError::SidecarRevoked {
                        kind: "policy_grant",
                        ..
                    })
                ) | ("quota", Err(PersistenceError::SidecarQuotaExceeded { .. }))
                    | (
                        "approval",
                        Err(PersistenceError::SidecarRevoked {
                            kind: "approval",
                            ..
                        })
                    )
            ),
            "{reason}"
        );
        assert_eq!(catalog.get_approval(approval).unwrap(), expected);
        intervention.assert_unpublished(dir.path());
    }
}

#[test]
fn late_rejection_can_retry_once_and_reopen_the_pair_with_one_charge() {
    let dir = TempDir::new().unwrap();
    let publisher = WorldRepository::open(dir.path()).unwrap();
    let intervention = Intervention::prepare(&publisher);
    let approval = intervention.proof.record.approval.approval_id;
    let mut rejected = intervention.request();
    rejected.outcome = InterventionOutcomeV1::EditedEnvironment {
        operation_count: 1,
        audit_label: "dusk-trial".to_owned(),
    };
    assert!(matches!(
        publisher.commit_intervention_v2(rejected),
        Err(PersistenceError::SidecarSensitiveMaterial {
            field: "idempotency.result_payload",
            ..
        })
    ));
    intervention.assert_unpublished(dir.path());
    assert_eq!(
        publisher.catalog().get_approval(approval).unwrap().state,
        ApprovalState::Active
    );
    let InterventionCommitOutcome::Committed(applied) = publisher
        .commit_intervention_v2(intervention.request())
        .unwrap()
    else {
        panic!("retry must commit");
    };
    drop(publisher);
    let repo = WorldRepository::open(dir.path()).unwrap();
    let InterventionCommitOutcome::Replayed(previous) =
        repo.commit_intervention_v2(intervention.request()).unwrap()
    else {
        panic!("duplicate execution must replay");
    };
    assert_eq!(
        InterventionAppliedV1::decode(&previous.result_payload).unwrap(),
        applied
    );
    assert_eq!(
        previous.actor_id.as_ref(),
        Some(&intervention.proof.record.actor_id)
    );
    let catalog = repo.catalog();
    let rows = catalog.checkpoint_rows().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.pinned));
    assert_eq!(
        repo.branch_head(branch()).unwrap(),
        Some(applied.checkpoint_after)
    );
    assert_eq!(
        repo.load_manifest(applied.checkpoint_after)
            .unwrap()
            .parent_checkpoint_id,
        Some(applied.checkpoint_before)
    );
    assert_eq!(
        repo.load_checkpoint_v2(applied.checkpoint_before).unwrap(),
        intervention.before
    );
    assert_eq!(
        repo.load_checkpoint_v2(applied.checkpoint_after).unwrap(),
        intervention.after
    );
    assert_eq!(catalog.get_policy_grant(GRANT).unwrap().uses, 1);
    assert_eq!(catalog.get_quota_account(SCOPE, UNIT).unwrap().consumed, 1);
    assert_eq!(catalog.list_quota_ledger(SCOPE, UNIT).unwrap().len(), 1);
    assert_eq!(
        catalog.get_approval(approval).unwrap().state,
        ApprovalState::Consumed
    );
    assert_eq!(
        catalog.get_proposal(applied.proposal_id).unwrap().state,
        ProposalState::Consumed
    );
    assert_eq!(
        catalog
            .query_provenance(&ProvenanceFilter::default())
            .unwrap()
            .len(),
        1
    );
}
