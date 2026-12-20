use super::*;

use vitagene_protocol::{
    CheckpointId, Digest, EncodedSection, ManifestBuildParams, ManifestV1, ObjectKind,
    ProtocolError, VersionRegistry, WorldSnapshot, WorldSnapshotV2,
};

use crate::catalog::{
    CommitInput, CommitProvenance, ObjectRecord, validate_branch_name, validate_tag,
};
use crate::error::PersistenceError;
use crate::retention::enforce_hard_quota_after_write;

fn validate_commit_request_metadata(request: &CommitRequest) -> Result<(), PersistenceError> {
    if let Some(name) = &request.branch_name {
        validate_branch_name(name)?;
    }
    for tag in &request.tags {
        validate_tag(tag)?;
    }
    Ok(())
}

pub(super) fn encode_snapshot_v2(
    snapshot: &WorldSnapshotV2,
    request: &CommitRequest,
) -> Result<(Vec<EncodedSection>, ManifestV1), PersistenceError> {
    validate_commit_request_metadata(request)?;
    let sections = snapshot.encode_sections()?;
    let params = ManifestBuildParams {
        branch_id: request.branch_id,
        reasons: request.reasons.clone(),
        parent_checkpoint_id: request.parent_checkpoint_id.or(request.expected_head),
        engine_build_id: request.engine_build_id.clone(),
        generation_metrics: request.generation_metrics.clone(),
        journal_cursor: request.journal_cursor,
    };
    let manifest = snapshot.build_manifest(&sections, params)?;
    Ok((sections, manifest))
}

impl WorldRepository {
    pub fn commit_snapshot(
        &self,
        snapshot: &WorldSnapshot,
        request: CommitRequest,
    ) -> Result<CheckpointId, PersistenceError> {
        validate_commit_request_metadata(&request)?;
        let sections = snapshot.encode_sections()?;
        let parent = request.parent_checkpoint_id.or(request.expected_head);
        let manifest_params = ManifestBuildParams {
            branch_id: request.branch_id,
            reasons: request.reasons.clone(),
            parent_checkpoint_id: parent,
            engine_build_id: request.engine_build_id.clone(),
            generation_metrics: request.generation_metrics.clone(),
            journal_cursor: request.journal_cursor,
        };
        let manifest = snapshot.build_manifest(&sections, manifest_params)?;
        self.commit_sections(
            snapshot.world_config.world_id,
            snapshot.world_config.schema_version,
            snapshot.scheduler.tick,
            &sections,
            manifest,
            request,
            VersionRegistry::V1,
            None,
        )
    }

    /// Commit a v2 snapshot as a new checkpoint.
    ///
    /// The manifest is `ManifestV1` with `snapshot_schema_version = 2`; its
    /// section descriptors reference v2 payloads (`schema_version = 2`) stored
    /// in the same CAS/catalog. Publication follows the same barrier ordering
    /// as v1: verified objects first, quota check, then one catalog transaction
    /// with branch-head CAS. On any failure the previous committed head stays
    /// intact and newly created unreferenced objects are rolled back.
    pub fn commit_snapshot_v2(
        &self,
        snapshot: &WorldSnapshotV2,
        request: CommitRequest,
    ) -> Result<CheckpointId, PersistenceError> {
        let (sections, manifest) = encode_snapshot_v2(snapshot, &request)?;
        self.commit_sections(
            snapshot.world_config.world_id,
            V2_SCHEMA_VERSION,
            snapshot.scheduler.tick,
            &sections,
            manifest,
            request,
            VersionRegistry::V2,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn commit_sections(
        &self,
        world_id: WorldId,
        world_config_version: u16,
        tick: u64,
        sections: &[EncodedSection],
        manifest: ManifestV1,
        request: CommitRequest,
        registry: VersionRegistry,
        provenance: Option<CommitProvenance>,
    ) -> Result<CheckpointId, PersistenceError> {
        let _writer = self.writer_guard()?;
        let mut created = Vec::new();
        let result = self
            .prepare_sections(
                world_id,
                world_config_version,
                tick,
                sections,
                manifest,
                request,
                registry,
                provenance,
                0,
                &mut created,
            )
            .and_then(|input| {
                self.catalog
                    .commit_checked(&input, |object| self.check_prepared_object(object))?;
                Ok(input.checkpoint_id)
            });
        if result.is_err() {
            rollback_created_objects(self, &created);
        }
        result
    }

    /// Prepare one checkpoint while the caller owns the repository writer.
    /// The caller publishes all inputs together and owns cleanup on failure.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_sections(
        &self,
        world_id: WorldId,
        world_config_version: u16,
        tick: u64,
        sections: &[EncodedSection],
        manifest: ManifestV1,
        request: CommitRequest,
        registry: VersionRegistry,
        provenance: Option<CommitProvenance>,
        pending_object_records: u64,
        created_objects: &mut Vec<Digest>,
    ) -> Result<CommitInput, PersistenceError> {
        let compression_level = request.resolved_compression_level();

        let mut object_records: Vec<ObjectRecord> = Vec::with_capacity(sections.len() + 1);
        for section in sections {
            if !registry.is_supported(section.kind, section.schema_version) {
                return Err(ProtocolError::UnsupportedSchemaVersion {
                    kind: section.kind,
                    version: section.schema_version,
                }
                .into());
            }
            let outcome = self.cas.put_raw_v2(
                section.kind,
                section.schema_version,
                &section.canonical_payload,
                compression_level,
            )?;
            if outcome.created {
                created_objects.push(outcome.digest);
            }
            if outcome.digest != section.object_digest {
                return Err(ProtocolError::DigestMismatch {
                    expected: section.object_digest,
                    actual: outcome.digest,
                }
                .into());
            }
            object_records.push(ObjectRecord {
                digest: outcome.digest,
                kind: section.kind,
                schema_version: section.schema_version,
                raw_bytes: outcome.raw_bytes,
                stored_bytes: outcome.stored_bytes,
            });
        }

        let parent = request.parent_checkpoint_id.or(request.expected_head);
        let manifest_payload = manifest.encode_payload()?;
        let manifest_outcome = self.cas.put_raw(
            ObjectKind::Manifest,
            V1_SCHEMA_VERSION,
            &manifest_payload,
            compression_level,
        )?;
        if manifest_outcome.created {
            created_objects.push(manifest_outcome.digest);
        }
        let checkpoint_id = CheckpointId::from_digest(manifest_outcome.digest);
        let recomputed = manifest.checkpoint_id()?;
        if recomputed != checkpoint_id {
            return Err(PersistenceError::ManifestDigestMismatch {
                expected: checkpoint_id,
                actual: recomputed,
            });
        }
        object_records.push(ObjectRecord {
            digest: manifest_outcome.digest,
            kind: ObjectKind::Manifest,
            schema_version: V1_SCHEMA_VERSION,
            raw_bytes: manifest_outcome.raw_bytes,
            stored_bytes: manifest_outcome.stored_bytes,
        });

        // Hard quota enforcement happens after object publication but before
        // the catalog transaction. On rejection, only objects newly created by
        // this attempt are rolled back; the previous committed head is intact.
        enforce_hard_quota_after_write(
            self,
            pending_object_records.saturating_add(object_records.len() as u64),
        )?;

        let branch_name = request
            .branch_name
            .clone()
            .unwrap_or_else(|| format!("branch-{}", request.branch_id.to_hex()));
        Ok(CommitInput {
            world_id,
            world_config_version,
            branch_id: request.branch_id,
            branch_name,
            expected_head: request.expected_head,
            checkpoint_id,
            parent_id: parent,
            tick,
            state_hash: manifest.state_hash,
            pinned: request.pinned,
            tags: request.tags.clone(),
            objects: object_records,
            created_at: request.created_at,
            provenance,
        })
    }
}
