//! Durable publication of one intervention at a paused tick boundary.
//! Object bytes precede the catalog transaction. Only a successful commit
//! authorizes the host to install its staged simulation.
use rusqlite::TransactionBehavior;
use vitagene_protocol::VersionRegistry;
use vitagene_protocol::sim_v2::{InterventionAppliedV1, InterventionOutcomeV1};

use super::commit::encode_snapshot_v2;
use super::*;
use crate::catalog::CommitProvenance;
use crate::error::PersistenceError;
use crate::sidecar::{IdempotencyInput, IdempotencyRecord, insert_provenance_tx};

/// One side of an intervention. Both inputs are immutable snapshots.
pub struct InterventionSnapshot<'a> {
    pub snapshot: &'a WorldSnapshotV2,
    pub metrics: GenerationMetricsV1,
    pub cursor: JournalCursorV1,
}

/// Authorization has already been checked by the host. The catalog rechecks
/// the mutable grant, quota, approval, proposal, root and key under its lock.
pub struct InterventionCommit<'a> {
    pub before: InterventionSnapshot<'a>,
    pub after: InterventionSnapshot<'a>,
    pub expected_head: Option<CheckpointId>,
    pub engine_build_id: &'a str,
    pub grant_id: &'a str,
    pub capability: &'a str,
    pub quota_scope: &'a str,
    pub quota_unit: &'a str,
    pub provenance: CommitProvenance,
    pub outcome: InterventionOutcomeV1,
}

/// A second publisher may have committed the key after the host's initial
/// lookup. A replay must never replace the current simulation.
pub enum InterventionCommitOutcome {
    Committed(InterventionAppliedV1),
    Replayed(IdempotencyRecord),
}

impl WorldRepository {
    pub fn commit_intervention_v2(
        &self,
        input: InterventionCommit<'_>,
    ) -> Result<InterventionCommitOutcome, PersistenceError> {
        let _writer = self.writer_guard()?;
        let mut created = Vec::new();
        let result = self.publish_intervention(input, &mut created);
        if !matches!(result, Ok(InterventionCommitOutcome::Committed(_))) {
            rollback_created_objects(self, &created);
        }
        result
    }

    fn publish_intervention(
        &self,
        input: InterventionCommit<'_>,
        created: &mut Vec<Digest>,
    ) -> Result<InterventionCommitOutcome, PersistenceError> {
        let CommitProvenance { context, record } = input.provenance;
        context.validate()?;
        record.validate()?;
        if record.approval.proposal_id != record.proposal_id
            || record.world_id != context.world_id
            || record.branch_id != context.branch_id
            || record.applied_at_tick != context.tick
            || [input.before.snapshot, input.after.snapshot]
                .iter()
                .any(|snapshot| {
                    snapshot.world_config.world_id != context.world_id
                        || snapshot.scheduler.tick != context.tick
                })
        {
            return Err(PersistenceError::InvalidRequest(
                "intervention snapshots and provenance must match the execution context".to_owned(),
            ));
        }

        // Drop the encoded sections of the first snapshot before encoding
        // the second. Both manifests use the original branch CAS chain.
        let mut prepare = |side: InterventionSnapshot<'_>, parent, pending| {
            let request = CommitRequest::manual(context.branch_id, parent, input.engine_build_id)
                .with_reasons(vec![CheckpointReason::UserIntervention])
                .with_pinned(true)
                .with_generation_metrics(side.metrics)
                .with_journal_cursor(side.cursor);
            let (sections, manifest) = encode_snapshot_v2(side.snapshot, &request)?;
            self.prepare_sections(
                context.world_id,
                V2_SCHEMA_VERSION,
                context.tick,
                &sections,
                manifest,
                request,
                VersionRegistry::V2,
                None,
                pending,
                created,
            )
        };
        let before = prepare(input.before, input.expected_head, 0)?;
        let after = prepare(
            input.after,
            Some(before.checkpoint_id),
            before.objects.len() as u64,
        )?;

        let applied = InterventionAppliedV1 {
            proposal_id: record.proposal_id,
            approval_id: record.approval.approval_id,
            idempotency_key: record.idempotency_key.clone(),
            provenance_kind: record.provenance_kind,
            selection_origin: record.selection_origin,
            external_delta: record.external_delta,
            outcome: input.outcome,
            checkpoint_before: before.checkpoint_id,
            checkpoint_after: after.checkpoint_id,
            counts_as_natural_mutation: false,
        };
        let idem = IdempotencyInput {
            context: context.clone(),
            key: record.idempotency_key.clone(),
            request_id: None,
            command_id: None,
            content_hash: record.content_hash,
            proposal_id: Some(record.proposal_id),
            approval_id: Some(record.approval.approval_id),
            result_payload: applied.encode()?,
        };

        let mut conn = self.catalog.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) =
            Catalog::lookup_idempotency(&tx, context.world_id, context.branch_id, &idem.key)?
        {
            if !existing.matches_intervention(
                &record.actor_id,
                record.content_hash,
                record.proposal_id,
                record.approval.approval_id,
            ) {
                return Err(PersistenceError::IdempotencyConflict {
                    key: idem.key.to_string(),
                    existing_content_hash: existing.content_hash,
                    incoming_content_hash: idem.content_hash,
                });
            }
            return Ok(InterventionCommitOutcome::Replayed(existing));
        }
        for checkpoint in [&before, &after] {
            Catalog::commit_checkpoint_tx(&tx, checkpoint, |object| {
                self.check_prepared_object(object)
            })?;
        }
        Catalog::consume_policy_grant_at_tx(
            &tx,
            input.grant_id,
            context.world_id,
            context.branch_id,
            &record.actor_id,
            input.capability,
            context.tick,
        )?;
        Catalog::consume_request_tx(&tx, input.quota_scope, input.quota_unit, &context)?;
        Catalog::consume_approval_tx(
            &tx,
            &context,
            record.approval.approval_id,
            record.proposal_id,
            record.content_hash,
        )?;
        insert_provenance_tx(&tx, &context, &record)?;
        Catalog::record_idempotency_tx(&tx, &idem, Some(&record.actor_id))?;
        tx.commit()?;
        Ok(InterventionCommitOutcome::Committed(applied))
    }
}
