use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use vitagene_protocol::{
    BranchId, CheckpointId, Digest, ManifestV1, ObjectKind, ProtocolError, V1_SCHEMA_VERSION,
};

use super::{ValidatedVgs, VgsCasImportSummary, VgsImportOptions, VgsImportSummary, VgsObject};
use crate::cas::CasStore;
use crate::catalog::{ImportBranchInput, ImportCatalogInput, ImportCheckpointInput, ObjectRecord};
use crate::error::PersistenceError;
use crate::repository::{WorldRepository, rollback_created_objects};
use crate::retention::enforce_hard_quota_after_write;

impl ValidatedVgs {
    pub fn object(&self, digest: &Digest) -> Option<&VgsObject> {
        self.objects.get(digest)
    }

    /// Decode and verify every root manifest.
    pub fn root_manifests(&self) -> Result<Vec<ManifestV1>, PersistenceError> {
        let mut out = Vec::with_capacity(self.roots.len());
        for root in &self.roots {
            let object = self
                .objects
                .get(root)
                .ok_or_else(|| ProtocolError::InvalidVgs(format!("missing root object {root}")))?;
            if object.kind != ObjectKind::Manifest {
                return Err(ProtocolError::InvalidVgs(format!(
                    "root object {root} is {} not Manifest",
                    object.kind
                ))
                .into());
            }
            let manifest = ManifestV1::decode_payload(&object.payload)?;
            if manifest.checkpoint_id()? != CheckpointId::from_digest(*root) {
                return Err(ProtocolError::InvalidVgs(format!(
                    "root manifest {root} does not hash to its digest"
                ))
                .into());
            }
            manifest.verify_state_hash()?;
            out.push(manifest);
        }
        Ok(out)
    }

    /// Store all validated objects into a CAS (recompressing payloads at
    /// `compression_level`). Catalog/checkpoint registration is left to the
    /// caller; existing objects are verified and reused.
    pub fn store_objects_in_cas(
        &self,
        cas: &CasStore,
        compression_level: i32,
    ) -> Result<VgsCasImportSummary, PersistenceError> {
        let mut created = 0usize;
        for object in self.objects.values() {
            let outcome = cas.put_raw_v2(
                object.kind,
                object.schema_version,
                &object.payload,
                compression_level,
            )?;
            if outcome.digest != object.digest {
                return Err(ProtocolError::DigestMismatch {
                    expected: object.digest,
                    actual: outcome.digest,
                }
                .into());
            }
            if outcome.created {
                created += 1;
            }
        }
        Ok(VgsCasImportSummary {
            objects_total: self.objects.len(),
            objects_created: created,
        })
    }
}

impl WorldRepository {
    /// Read/validate a `.vgs` file and import it into this repository.
    pub fn import_vgs(
        &self,
        path: impl AsRef<Path>,
        options: &VgsImportOptions,
    ) -> Result<VgsImportSummary, PersistenceError> {
        let validated = read_vgs_file(path, &options.limits)?;
        self.import_validated_vgs(&validated, options)
    }

    /// Validate `.vgs` bytes and import them into this repository.
    pub fn import_vgs_bytes(
        &self,
        bytes: &[u8],
        options: &VgsImportOptions,
    ) -> Result<VgsImportSummary, PersistenceError> {
        let validated = read_vgs_bytes(bytes, &options.limits)?;
        self.import_validated_vgs(&validated, options)
    }

    /// Import an already validated `.vgs` container into this repository.
    ///
    /// Validation happens before any repository mutation. Objects are staged
    /// into the CAS with hash checks, hard quota is enforced, then world,
    /// branches, checkpoints, object metadata and closure edges are committed
    /// atomically in one SQLite transaction. Existing branch heads are never
    /// overwritten unless `options.head_policy` explicitly requests it.
    pub fn import_validated_vgs(
        &self,
        validated: &ValidatedVgs,
        options: &VgsImportOptions,
    ) -> Result<VgsImportSummary, PersistenceError> {
        let manifests_vec = validated.root_manifests()?;
        if manifests_vec.is_empty() {
            return Err(PersistenceError::InvalidRequest(
                ".vgs import requires at least one root manifest".to_owned(),
            ));
        }
        let world_id = manifests_vec[0].world_id;
        let mut manifests: BTreeMap<CheckpointId, ManifestV1> = BTreeMap::new();
        for manifest in manifests_vec {
            if manifest.world_id != world_id {
                return Err(PersistenceError::WorldMismatch {
                    expected: world_id,
                    actual: manifest.world_id,
                });
            }
            let id = manifest.checkpoint_id()?;
            manifests.insert(id, manifest);
        }
        let world_config_version = manifests
            .values()
            .map(|manifest| manifest.snapshot_schema_version)
            .max()
            .unwrap_or(V1_SCHEMA_VERSION);

        let _writer = self.writer_guard()?;

        // Stage/verify objects into the CAS. Existing objects are reused after
        // hash verification; newly created ones are tracked for rollback.
        let mut created_objects: Vec<Digest> = Vec::new();
        let mut records: BTreeMap<Digest, ObjectRecord> = BTreeMap::new();
        for object in validated.objects.values() {
            let outcome = match self.cas.put_raw_v2(
                object.kind,
                object.schema_version,
                &object.payload,
                options.compression_level,
            ) {
                Ok(outcome) => outcome,
                Err(err) => {
                    rollback_created_objects(self, &created_objects);
                    return Err(err);
                }
            };
            if outcome.digest != object.digest {
                rollback_created_objects(self, &created_objects);
                return Err(ProtocolError::DigestMismatch {
                    expected: object.digest,
                    actual: outcome.digest,
                }
                .into());
            }
            if outcome.created {
                created_objects.push(outcome.digest);
            }
            records.insert(
                outcome.digest,
                ObjectRecord {
                    digest: outcome.digest,
                    kind: object.kind,
                    schema_version: object.schema_version,
                    raw_bytes: outcome.raw_bytes,
                    stored_bytes: outcome.stored_bytes,
                },
            );
        }

        if let Err(err) = enforce_hard_quota_after_write(self, records.len() as u64) {
            rollback_created_objects(self, &created_objects);
            return Err(err);
        }

        // Group manifests by branch and derive deterministic branch names.
        let existing_branches = self.catalog.branch_rows()?;
        let existing_branch_names: BTreeSet<String> =
            existing_branches.iter().map(|b| b.name.clone()).collect();
        let mut by_branch: BTreeMap<BranchId, Vec<(CheckpointId, u64)>> = BTreeMap::new();
        for (id, manifest) in &manifests {
            by_branch
                .entry(manifest.branch_id)
                .or_default()
                .push((*id, manifest.tick));
        }

        let metadata_by_branch: BTreeMap<BranchId, &VgsBranchMetadata> = validated
            .branches
            .iter()
            .map(|branch| (branch.branch_id, branch))
            .collect();
        let root_set: BTreeSet<CheckpointId> = manifests.keys().copied().collect();
        let mut branches_input: Vec<ImportBranchInput> = Vec::new();
        for (branch_id, mut roots) in by_branch {
            roots.sort_by_key(|(id, tick)| (*tick, *id));
            let (derived_head, _) = roots.last().copied().ok_or_else(|| {
                PersistenceError::InvalidCatalogData(format!(
                    "branch {branch_id} has no root checkpoint"
                ))
            })?;
            let existing_name = existing_branches
                .iter()
                .find(|b| b.id == branch_id)
                .map(|b| b.name.clone());
            let metadata = metadata_by_branch.get(&branch_id).copied();
            let name = match (&existing_name, metadata) {
                (Some(existing), _) => existing.clone(),
                (None, Some(meta)) => meta.name.clone(),
                (None, None) => {
                    let base = format!("imported-{}", branch_id.to_hex());
                    let mut candidate = base.clone();
                    let mut suffix = 2u32;
                    while existing_branch_names.contains(&candidate) {
                        candidate = format!("{base}-{suffix}");
                        suffix += 1;
                    }
                    candidate
                }
            };
            let (root_id, preserve_metadata, fork_checkpoint, created_at) = match metadata {
                Some(meta) => {
                    let head = meta.head_checkpoint.unwrap_or(derived_head);
                    if !root_set.contains(&head) {
                        rollback_created_objects(self, &created_objects);
                        return Err(ProtocolError::InvalidVgs(format!(
                            "branch metadata {branch_id} head {head} is not a root checkpoint"
                        ))
                        .into());
                    }
                    if let Some(fork) = meta.fork_checkpoint
                        && !root_set.contains(&fork)
                    {
                        rollback_created_objects(self, &created_objects);
                        return Err(ProtocolError::InvalidVgs(format!(
                            "branch metadata {branch_id} fork {fork} is not a root checkpoint"
                        ))
                        .into());
                    }
                    (head, true, meta.fork_checkpoint, Some(meta.created_at))
                }
                None => (derived_head, false, None, None),
            };
            branches_input.push(ImportBranchInput {
                branch_id,
                name,
                root_checkpoint: Some(root_id),
                preserve_metadata,
                fork_checkpoint,
                created_at,
            });
        }
        branches_input.sort_by_key(|branch| branch.branch_id);

        // Build per-checkpoint closure object records.
        let mut checkpoints_input: Vec<ImportCheckpointInput> = Vec::new();
        for (id, manifest) in &manifests {
            let mut closure: BTreeMap<Digest, ObjectRecord> = BTreeMap::new();
            let manifest_digest = id.to_digest();
            let manifest_record = records.get(&manifest_digest).ok_or_else(|| {
                ProtocolError::InvalidVgs(format!(
                    "root manifest object {manifest_digest} missing from validated objects"
                ))
            })?;
            closure.insert(manifest_digest, manifest_record.clone());
            for desc in &manifest.sections {
                if let Some(record) = records.get(&desc.object_digest) {
                    closure.insert(desc.object_digest, record.clone());
                } else if desc.required {
                    rollback_created_objects(self, &created_objects);
                    return Err(ProtocolError::InvalidVgs(format!(
                        "missing required dependency object {} for checkpoint {id}",
                        desc.object_digest
                    ))
                    .into());
                }
            }
            checkpoints_input.push(ImportCheckpointInput {
                id: *id,
                world_id: manifest.world_id,
                branch_id: manifest.branch_id,
                parent_id: manifest.parent_checkpoint_id,
                tick: manifest.tick,
                state_hash: manifest.state_hash,
                objects: closure.into_values().collect(),
            });
        }

        let input = ImportCatalogInput {
            world_id,
            world_config_version,
            collision_policy: options.collision_policy,
            head_policy: options.head_policy,
            branches: branches_input,
            checkpoints: checkpoints_input,
            created_at: options.created_at,
        };
        let catalog_summary = match self
            .catalog
            .import_checkpoints_checked(&input, |object| self.check_prepared_object(object))
        {
            Ok(summary) => summary,
            Err(err) => {
                rollback_created_objects(self, &created_objects);
                return Err(err);
            }
        };
        let checkpoint_ids: Vec<CheckpointId> = manifests.keys().copied().collect();
        Ok(VgsImportSummary {
            world_id,
            root_count: validated.roots.len(),
            checkpoint_ids,
            checkpoints_inserted: catalog_summary.checkpoints_inserted,
            checkpoints_skipped: catalog_summary.checkpoints_skipped,
            branches_created: catalog_summary.branches_created,
            branches_head_updated: catalog_summary.branches_head_updated,
            objects_total: validated.objects.len(),
            objects_created: created_objects.len(),
            container_bytes: validated.container_bytes,
        })
    }
}
/// Free-function alias for [`WorldRepository::import_vgs`].
pub fn import_vgs(
    repo: &WorldRepository,
    path: impl AsRef<Path>,
    options: &VgsImportOptions,
) -> Result<VgsImportSummary, PersistenceError> {
    repo.import_vgs(path, options)
}
