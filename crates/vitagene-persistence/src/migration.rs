//! Explicit checkpoint migration (v1 snapshot schema -> v2 snapshot schema),
//! downgrade refusal and migration orchestration on the repository/catalog.
//!
//! Migration is:
//! - explicit and dry-runnable (`MigrationV1ToV2Request::with_dry_run`);
//! - lossless-only (`vitagene_protocol::migrate_v1_to_v2` returns a typed
//!   `MigrationError::LosslessImpossible` listing every unmappable field);
//! - staged through the same CAS + single catalog transaction commit barrier as
//!   normal saves, with the provenance sidecar record committed atomically;
//! - origin-preserving: source checkpoint/objects/pins/tags/branch stay
//!   untouched and the target requires a distinct branch;
//! - idempotent for an identical repeat (same target checkpoint already present
//!   at the branch head) and otherwise returns a typed `MigrationConflict`.

use std::collections::BTreeMap;

use vitagene_protocol::sim_v2::{
    ActorId, ActorKindV1, ApprovalId, ApprovalReferenceV1, ClientIdentityV1,
    ExternalConservationDeltaV1, IdempotencyKey, ProposalId, ProvenanceKindV1, ProvenanceRecordV1,
    SIM_V2_PROVENANCE_SCHEMA_VERSION, SelectionOriginV1,
};
use vitagene_protocol::{
    BranchId, CheckpointId, CheckpointReason, Digest, JournalCursorV1, ManifestBuildParams,
    ManifestV1, MigrationCompatibility, MigrationError, V1_SCHEMA_VERSION, V1ToV2MigrationPolicy,
    V2_SCHEMA_VERSION, VersionRegistry, WorldSnapshotV2, migrate_v1_to_v2,
};

use crate::catalog::{CheckpointStatus, CommitProvenance, validate_branch_name, validate_tag};
use crate::error::PersistenceError;
use crate::repository::WorldRepository;
use crate::repository::{CommitRequest, LoadedCheckpoint};
use crate::sidecar::{ProvenanceFilter, SidecarContext};

/// Provenance sidecar metadata recorded for an explicit migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationProvenanceOptions {
    pub actor_id: String,
    pub actor_kind: ActorKindV1,
    pub session_id: u128,
}

impl Default for MigrationProvenanceOptions {
    fn default() -> Self {
        Self {
            actor_id: "system-migration".to_owned(),
            actor_kind: ActorKindV1::System,
            session_id: 0,
        }
    }
}

/// Explicit v1 -> v2 migration request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationV1ToV2Request {
    pub source_checkpoint: CheckpointId,
    pub target_branch_id: BranchId,
    pub target_branch_name: Option<String>,
    pub expected_target_head: Option<CheckpointId>,
    pub engine_build_id: String,
    /// `None` preserves the source manifest reasons.
    pub reasons: Option<Vec<CheckpointReason>>,
    /// Pin policy for the new checkpoint (source pin is never transferred or
    /// cleared).
    pub pinned: bool,
    /// Tags for the new checkpoint only (source tags remain untouched).
    pub tags: Vec<String>,
    pub compression_level: Option<i32>,
    pub created_at: Option<i64>,
    pub policy: V1ToV2MigrationPolicy,
    pub provenance: MigrationProvenanceOptions,
    pub record_provenance: bool,
    pub dry_run: bool,
}

impl MigrationV1ToV2Request {
    pub fn new(
        source_checkpoint: CheckpointId,
        target_branch_id: BranchId,
        target_branch_name: impl Into<String>,
        engine_build_id: impl Into<String>,
        policy: V1ToV2MigrationPolicy,
    ) -> Self {
        Self {
            source_checkpoint,
            target_branch_id,
            target_branch_name: Some(target_branch_name.into()),
            expected_target_head: None,
            engine_build_id: engine_build_id.into(),
            reasons: None,
            pinned: false,
            tags: Vec::new(),
            compression_level: None,
            created_at: None,
            policy,
            provenance: MigrationProvenanceOptions::default(),
            record_provenance: true,
            dry_run: false,
        }
    }

    pub fn with_dry_run(mut self, dry_run: bool) -> Self {
        self.dry_run = dry_run;
        self
    }

    pub fn with_pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    pub fn with_tags(mut self, tags: Vec<String>) -> Self {
        self.tags = tags;
        self
    }

    pub fn with_expected_target_head(mut self, head: Option<CheckpointId>) -> Self {
        self.expected_target_head = head;
        self
    }

    pub fn with_created_at_unix(mut self, created_at: i64) -> Self {
        self.created_at = Some(created_at);
        self
    }

    pub fn with_provenance_actor(
        mut self,
        actor_id: impl Into<String>,
        actor_kind: ActorKindV1,
    ) -> Self {
        self.provenance.actor_id = actor_id.into();
        self.provenance.actor_kind = actor_kind;
        self
    }

    pub fn with_record_provenance(mut self, record: bool) -> Self {
        self.record_provenance = record;
        self
    }
}

/// Fully planned migration result (computed identically for dry-run and real
/// execution).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationPlanV1ToV2 {
    pub source_checkpoint: CheckpointId,
    pub source_state_hash: Digest,
    pub source_snapshot_schema_version: u16,
    pub target_snapshot_schema_version: u16,
    pub target_checkpoint_id: CheckpointId,
    pub target_state_hash: Digest,
    pub target_manifest: ManifestV1,
    pub target_snapshot: WorldSnapshotV2,
    pub compatibility: MigrationCompatibility,
    pub provenance: Option<ProvenanceRecordV1>,
    pub provenance_context: Option<SidecarContext>,
}

/// Result of a migration call (dry-run, executed or idempotent repeat).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationResultV1ToV2 {
    pub dry_run: bool,
    pub already_present: bool,
    pub plan: MigrationPlanV1ToV2,
    pub provenance_id: Option<i64>,
}

fn migration_content_hash(
    source: CheckpointId,
    target_branch: BranchId,
    target_state_hash: Digest,
) -> Digest {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"VGMIGRATE1");
    hasher.update(source.as_bytes());
    hasher.update(target_branch.as_bytes());
    hasher.update(target_state_hash.as_bytes());
    Digest::from_bytes(*hasher.finalize().as_bytes())
}

fn migration_ids(content_hash: Digest) -> (ProposalId, ApprovalId) {
    let mut proposal_hasher = blake3::Hasher::new();
    proposal_hasher.update(b"VGMIGRATE-PROPOSAL1");
    proposal_hasher.update(&content_hash.as_bytes()[..]);
    let proposal = *proposal_hasher.finalize().as_bytes();
    let mut approval_hasher = blake3::Hasher::new();
    approval_hasher.update(b"VGMIGRATE-APPROVAL1");
    approval_hasher.update(&content_hash.as_bytes()[..]);
    let approval = *approval_hasher.finalize().as_bytes();
    let mut proposal_id = [0u8; 16];
    proposal_id.copy_from_slice(&proposal[..16]);
    let mut approval_id = [0u8; 16];
    approval_id.copy_from_slice(&approval[..16]);
    (
        ProposalId::from_bytes(proposal_id),
        ApprovalId::from_bytes(approval_id),
    )
}

fn migration_idempotency_key(source: CheckpointId, target_branch: BranchId) -> String {
    format!(
        "migrate-v1-v2-{}-{}",
        source.to_hex(),
        target_branch.to_hex()
    )
}

fn verify_canonical_roundtrip(
    snapshot: &WorldSnapshotV2,
    manifest: &ManifestV1,
    sections: &[vitagene_protocol::EncodedSection],
) -> Result<(), PersistenceError> {
    let manifest_bytes = manifest.encode_payload()?;
    let decoded_manifest = ManifestV1::decode_payload(&manifest_bytes)?;
    if decoded_manifest != *manifest {
        return Err(MigrationError::InvalidSource(
            "migrated manifest did not round-trip canonically".to_owned(),
        )
        .into());
    }
    decoded_manifest.verify_state_hash()?;
    if decoded_manifest.checkpoint_id()? != manifest.checkpoint_id()? {
        return Err(MigrationError::InvalidSource(
            "migrated manifest checkpoint id is not deterministic".to_owned(),
        )
        .into());
    }
    let payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|s| {
            (
                (s.kind.as_u16(), s.logical_key.clone()),
                s.canonical_payload.clone(),
            )
        })
        .collect();
    let restored = WorldSnapshotV2::from_manifest_sections(&decoded_manifest, &payloads)?;
    if restored != *snapshot {
        return Err(MigrationError::InvalidSource(
            "migrated v2 snapshot did not round-trip canonically".to_owned(),
        )
        .into());
    }
    if restored.state_hash()? != manifest.state_hash {
        return Err(MigrationError::InvalidSource(
            "migrated v2 state_hash drifted after round-trip".to_owned(),
        )
        .into());
    }
    Ok(())
}

impl WorldRepository {
    /// Plan/execute an explicit v1 -> v2 checkpoint migration.
    ///
    /// Dry-run computes the full target checkpoint id, state hash and
    /// provenance preview without writing any CAS object or catalog row.
    pub fn migrate_v1_to_v2(
        &self,
        request: &MigrationV1ToV2Request,
    ) -> Result<MigrationResultV1ToV2, PersistenceError> {
        if let Some(name) = &request.target_branch_name {
            validate_branch_name(name)?;
        }
        for tag in &request.tags {
            validate_tag(tag)?;
        }

        let source_manifest = self.load_manifest(request.source_checkpoint)?;
        if source_manifest.snapshot_schema_version != V1_SCHEMA_VERSION {
            return Err(MigrationError::InvalidSource(format!(
                "source checkpoint {} uses snapshot schema v{}; only v1 sources can be migrated to v2",
                request.source_checkpoint, source_manifest.snapshot_schema_version
            ))
            .into());
        }
        let source: LoadedCheckpoint = self.load_checkpoint_detailed(request.source_checkpoint)?;
        if request.target_branch_id == source.manifest.branch_id {
            return Err(PersistenceError::MigrationConflict(format!(
                "target branch {} must differ from source branch {} so originals and branch head remain untouched",
                request.target_branch_id, source.manifest.branch_id
            )));
        }

        let migrated = migrate_v1_to_v2(&source.snapshot, &source.manifest, &request.policy)?;
        let target_snapshot = migrated.snapshot;
        let target_sections = target_snapshot.encode_sections()?;
        let reasons = request
            .reasons
            .clone()
            .unwrap_or_else(|| source.manifest.reasons.clone());
        let journal_cursor = JournalCursorV1 {
            segment_index: target_snapshot.replay.sealed_segments.len() as u64,
            record_offset: target_snapshot.replay.active_records.len() as u64,
            sequence: target_snapshot.replay.cursor,
        };
        let target_manifest = target_snapshot.build_manifest(
            &target_sections,
            ManifestBuildParams {
                branch_id: request.target_branch_id,
                reasons: reasons.clone(),
                parent_checkpoint_id: Some(request.source_checkpoint),
                engine_build_id: request.engine_build_id.clone(),
                generation_metrics: source.manifest.generation_metrics.clone(),
                journal_cursor,
            },
        )?;
        verify_canonical_roundtrip(&target_snapshot, &target_manifest, &target_sections)?;
        let target_checkpoint_id = target_manifest.checkpoint_id()?;
        let target_state_hash = target_manifest.state_hash;

        let (provenance_record, provenance_context) = {
            let content_hash = migration_content_hash(
                request.source_checkpoint,
                request.target_branch_id,
                target_state_hash,
            );
            let (proposal_id, approval_id) = migration_ids(content_hash);
            let actor_id = ActorId::new(request.provenance.actor_id.clone())?;
            let record = ProvenanceRecordV1 {
                schema_version: SIM_V2_PROVENANCE_SCHEMA_VERSION,
                // Sidecar provenance schema v1 has no migration-specific kind
                // (IDs are permanent); a zero-delta user-directed
                // EnvironmentEdit record is used as the immutable audit entry
                // while the deterministic idempotency key marks the migration.
                provenance_kind: ProvenanceKindV1::EnvironmentEdit,
                actor_id: actor_id.clone(),
                actor_kind: request.provenance.actor_kind,
                client_identity: ClientIdentityV1::Claimed(actor_id),
                skill: None,
                session_id: request.provenance.session_id,
                proposal_id,
                approval: ApprovalReferenceV1 {
                    approval_id,
                    proposal_id,
                    content_hash,
                },
                idempotency_key: IdempotencyKey::new(migration_idempotency_key(
                    request.source_checkpoint,
                    request.target_branch_id,
                ))?,
                content_hash,
                world_id: source.manifest.world_id,
                branch_id: request.target_branch_id,
                world_epoch: 0,
                applied_at_tick: source.manifest.tick,
                revision: 0,
                selection_origin: SelectionOriginV1::UserDirected,
                external_delta: ExternalConservationDeltaV1::new(0, 0),
                counts_as_natural_mutation: false,
            };
            if request.record_provenance {
                record.validate()?;
            }
            let context = SidecarContext::new(
                source.manifest.world_id,
                request.target_branch_id,
                source.manifest.tick,
                "migration",
                0,
            )?;
            (record, context)
        };

        let plan = MigrationPlanV1ToV2 {
            source_checkpoint: request.source_checkpoint,
            source_state_hash: source.manifest.state_hash,
            source_snapshot_schema_version: source.manifest.snapshot_schema_version,
            target_snapshot_schema_version: V2_SCHEMA_VERSION,
            target_checkpoint_id,
            target_state_hash,
            target_manifest: target_manifest.clone(),
            target_snapshot: target_snapshot.clone(),
            compatibility: migrated.compatibility,
            provenance: request
                .record_provenance
                .then_some(provenance_record.clone()),
            provenance_context: request
                .record_provenance
                .then_some(provenance_context.clone()),
        };

        // Idempotency/conflict resolution before any write.
        let existing_target = self.catalog.checkpoint_row(target_checkpoint_id)?;
        let existing_branch = self.catalog.branch_row(request.target_branch_id)?;
        if let Some(row) = existing_target {
            if row.status != CheckpointStatus::Committed {
                return Err(PersistenceError::MigrationConflict(format!(
                    "target checkpoint {target_checkpoint_id} already exists but is pruned"
                )));
            }
            if row.world_id != source.manifest.world_id
                || row.branch_id != request.target_branch_id
                || row.tick != source.manifest.tick
                || row.state_hash != target_state_hash
            {
                return Err(PersistenceError::MigrationConflict(format!(
                    "target checkpoint {target_checkpoint_id} exists with conflicting catalog metadata"
                )));
            }
            match &existing_branch {
                Some(branch) if branch.head_checkpoint == Some(target_checkpoint_id) => {
                    if let Some(expected) = request.expected_target_head
                        && expected != target_checkpoint_id
                    {
                        return Err(PersistenceError::MigrationConflict(format!(
                            "idempotent target branch {} already has head {target_checkpoint_id}, expected {expected}",
                            request.target_branch_id
                        )));
                    }
                    let provenance_id = if request.record_provenance {
                        self.find_migration_provenance_id(
                            source.manifest.world_id,
                            request.target_branch_id,
                            &provenance_record,
                        )?
                    } else {
                        None
                    };
                    return Ok(MigrationResultV1ToV2 {
                        dry_run: request.dry_run,
                        already_present: true,
                        plan,
                        provenance_id,
                    });
                }
                Some(branch) => {
                    return Err(PersistenceError::MigrationConflict(format!(
                        "target checkpoint {target_checkpoint_id} already exists but branch {} head is {:?}",
                        request.target_branch_id, branch.head_checkpoint
                    )));
                }
                None => {
                    return Err(PersistenceError::MigrationConflict(format!(
                        "target checkpoint {target_checkpoint_id} exists without target branch {}",
                        request.target_branch_id
                    )));
                }
            }
        }

        match &existing_branch {
            Some(branch) if branch.head_checkpoint != request.expected_target_head => {
                return Err(PersistenceError::MigrationConflict(format!(
                    "target branch {} head is {:?}, expected {:?}",
                    request.target_branch_id, branch.head_checkpoint, request.expected_target_head
                )));
            }
            None if request.expected_target_head.is_some() => {
                return Err(PersistenceError::MigrationConflict(format!(
                    "target branch {} does not exist but expected head {:?} was supplied",
                    request.target_branch_id, request.expected_target_head
                )));
            }
            _ => {}
        }

        if request.dry_run {
            return Ok(MigrationResultV1ToV2 {
                dry_run: true,
                already_present: false,
                plan,
                provenance_id: None,
            });
        }

        let commit_request = CommitRequest {
            branch_id: request.target_branch_id,
            branch_name: request.target_branch_name.clone(),
            expected_head: request.expected_target_head,
            reasons,
            parent_checkpoint_id: Some(request.source_checkpoint),
            engine_build_id: request.engine_build_id.clone(),
            generation_metrics: source.manifest.generation_metrics.clone(),
            journal_cursor,
            pinned: request.pinned,
            tags: request.tags.clone(),
            compression_level: request.compression_level,
            created_at: request.created_at,
        };
        let provenance = request.record_provenance.then(|| CommitProvenance {
            context: provenance_context,
            record: provenance_record.clone(),
        });
        let committed_id = self.commit_sections(
            source.manifest.world_id,
            V2_SCHEMA_VERSION,
            source.manifest.tick,
            &target_sections,
            target_manifest,
            commit_request,
            VersionRegistry::V2,
            provenance,
        )?;
        if committed_id != target_checkpoint_id {
            return Err(PersistenceError::MigrationConflict(format!(
                "committed checkpoint id {committed_id} differs from planned {target_checkpoint_id}"
            )));
        }
        let provenance_id = if request.record_provenance {
            self.find_migration_provenance_id(
                source.manifest.world_id,
                request.target_branch_id,
                &provenance_record,
            )?
        } else {
            None
        };
        Ok(MigrationResultV1ToV2 {
            dry_run: false,
            already_present: false,
            plan,
            provenance_id,
        })
    }

    /// Hard refusal of a v2 -> v1 checkpoint downgrade. Always returns
    /// `PersistenceError::DowngradeNotSupported` and never mutates the
    /// repository, CAS, catalog, pins, tags or branch heads.
    pub fn downgrade_v2_to_v1(
        &self,
        checkpoint_id: CheckpointId,
    ) -> Result<CheckpointId, PersistenceError> {
        let manifest = self.load_manifest(checkpoint_id)?;
        Err(PersistenceError::DowngradeNotSupported {
            checkpoint_id,
            from_schema: manifest.snapshot_schema_version,
            to_schema: V1_SCHEMA_VERSION,
            reason: "v2->v1 downgrade is forbidden; create a new forward checkpoint on a separate branch instead".to_owned(),
        })
    }

    /// Alias for [`WorldRepository::downgrade_v2_to_v1`].
    pub fn downgrade_checkpoint_to_v1(
        &self,
        checkpoint_id: CheckpointId,
    ) -> Result<CheckpointId, PersistenceError> {
        self.downgrade_v2_to_v1(checkpoint_id)
    }

    fn find_migration_provenance_id(
        &self,
        world_id: vitagene_protocol::WorldId,
        branch_id: BranchId,
        record: &ProvenanceRecordV1,
    ) -> Result<Option<i64>, PersistenceError> {
        let rows = self.catalog.query_provenance(&ProvenanceFilter {
            world_id: Some(world_id),
            branch_id: Some(branch_id),
            ..Default::default()
        })?;
        Ok(rows
            .into_iter()
            .find(|row| {
                row.record.idempotency_key == record.idempotency_key
                    && row.record.content_hash == record.content_hash
            })
            .map(|row| row.id))
    }
}
