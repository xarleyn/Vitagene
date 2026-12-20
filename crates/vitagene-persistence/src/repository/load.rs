use super::*;
use std::collections::BTreeMap;

use vitagene_protocol::{
    CheckpointId, ManifestV1, ObjectKind, ProtocolError, SectionDescriptorV1, V1_SCHEMA_VERSION,
    V2_SCHEMA_VERSION, VersionRegistry, WorldSnapshot, WorldSnapshotV2,
};

use crate::error::PersistenceError;

impl WorldRepository {
    /// Load and fully verify a committed checkpoint snapshot.
    pub fn load_checkpoint(&self, id: CheckpointId) -> Result<WorldSnapshot, PersistenceError> {
        Ok(self.load_checkpoint_detailed(id)?.snapshot)
    }

    fn load_v1_sections(
        &self,
        manifest: &ManifestV1,
    ) -> Result<(WorldSnapshot, Vec<SectionDescriptorV1>), PersistenceError> {
        let mut payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = BTreeMap::new();
        let mut skipped = Vec::new();
        for desc in &manifest.sections {
            let kind = match desc.object_kind() {
                Ok(kind) => kind,
                Err(_) => {
                    if desc.required {
                        return Err(ProtocolError::UnknownRequiredSectionKind(desc.kind).into());
                    }
                    skipped.push(desc.clone());
                    continue;
                }
            };
            if let Err(err) = VersionRegistry::V1.check(kind, desc.schema_version) {
                if desc.required {
                    return Err(err.into());
                }
                skipped.push(desc.clone());
                continue;
            }
            if kind == ObjectKind::Manifest {
                return Err(ProtocolError::InvalidPayload(
                    "manifest kind is not allowed as a snapshot section".to_owned(),
                )
                .into());
            }
            let object = self
                .cas
                .get_checked(&desc.object_digest, kind, desc.schema_version)?;
            payloads.insert((desc.kind, desc.logical_key.clone()), object.payload);
        }
        let snapshot = WorldSnapshot::from_manifest_sections(manifest, &payloads)?;
        Ok((snapshot, skipped))
    }

    fn load_v2_sections(
        &self,
        manifest: &ManifestV1,
    ) -> Result<(WorldSnapshotV2, Vec<SectionDescriptorV1>), PersistenceError> {
        let mut payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = BTreeMap::new();
        let mut skipped = Vec::new();
        for desc in &manifest.sections {
            let kind = match desc.object_kind() {
                Ok(kind) => kind,
                Err(_) => {
                    if desc.required {
                        return Err(ProtocolError::UnknownRequiredSectionKind(desc.kind).into());
                    }
                    skipped.push(desc.clone());
                    continue;
                }
            };
            if kind == ObjectKind::Manifest {
                return Err(ProtocolError::InvalidPayload(
                    "manifest kind is not allowed as a snapshot section".to_owned(),
                )
                .into());
            }
            if let Err(err) = VersionRegistry::V2.check(kind, desc.schema_version) {
                if desc.required {
                    return Err(err.into());
                }
                skipped.push(desc.clone());
                continue;
            }
            if !vitagene_protocol::supports_v2_section(kind, desc.schema_version) {
                if desc.required {
                    return Err(ProtocolError::UnsupportedSchemaVersion {
                        kind,
                        version: desc.schema_version,
                    }
                    .into());
                }
                skipped.push(desc.clone());
                continue;
            }
            let object = self
                .cas
                .get_checked(&desc.object_digest, kind, desc.schema_version)?;
            payloads.insert((desc.kind, desc.logical_key.clone()), object.payload);
        }
        let snapshot = WorldSnapshotV2::from_manifest_sections(manifest, &payloads)?;
        Ok((snapshot, skipped))
    }

    /// Load a checkpoint with its manifest and list of skipped optional
    /// sections. On any validation failure an error is returned and no
    /// repository state is changed.
    pub fn load_checkpoint_detailed(
        &self,
        id: CheckpointId,
    ) -> Result<LoadedCheckpoint, PersistenceError> {
        let row = self
            .catalog
            .checkpoint_row(id)?
            .ok_or(PersistenceError::CheckpointNotFound { id })?;
        if row.status != CheckpointStatus::Committed {
            return Err(PersistenceError::CheckpointPruned { id });
        }
        let manifest = self.read_manifest_object(id)?;
        self.check_manifest_against_row(&manifest, &row)?;
        if manifest.snapshot_schema_version != V1_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedSnapshotSchemaVersion(
                manifest.snapshot_schema_version,
            )
            .into());
        }
        let (snapshot, skipped_optional_sections) = self.load_v1_sections(&manifest)?;
        Ok(LoadedCheckpoint {
            id,
            manifest,
            snapshot,
            skipped_optional_sections,
        })
    }

    /// Load and fully verify a v2 checkpoint snapshot.
    pub fn load_checkpoint_v2(
        &self,
        id: CheckpointId,
    ) -> Result<WorldSnapshotV2, PersistenceError> {
        Ok(self.load_checkpoint_v2_detailed(id)?.snapshot)
    }

    /// Load a v2 checkpoint with manifest and skipped optional sections.
    pub fn load_checkpoint_v2_detailed(
        &self,
        id: CheckpointId,
    ) -> Result<LoadedCheckpointV2, PersistenceError> {
        let row = self
            .catalog
            .checkpoint_row(id)?
            .ok_or(PersistenceError::CheckpointNotFound { id })?;
        if row.status != CheckpointStatus::Committed {
            return Err(PersistenceError::CheckpointPruned { id });
        }
        let manifest = self.read_manifest_object(id)?;
        self.check_manifest_against_row(&manifest, &row)?;
        if manifest.snapshot_schema_version != V2_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedSnapshotSchemaVersion(
                manifest.snapshot_schema_version,
            )
            .into());
        }
        let (snapshot, skipped_optional_sections) = self.load_v2_sections(&manifest)?;
        Ok(LoadedCheckpointV2 {
            id,
            manifest,
            snapshot,
            skipped_optional_sections,
        })
    }

    /// Unified reader: selects the snapshot decoder exclusively from
    /// `ManifestV1.snapshot_schema_version` (v1 or v2). Unknown/future schema
    /// versions are rejected explicitly before any section payload is read;
    /// there is no "try v1 then v2" heuristic.
    pub fn load_checkpoint_unified(
        &self,
        id: CheckpointId,
    ) -> Result<LoadedCheckpointUnified, PersistenceError> {
        let row = self
            .catalog
            .checkpoint_row(id)?
            .ok_or(PersistenceError::CheckpointNotFound { id })?;
        if row.status != CheckpointStatus::Committed {
            return Err(PersistenceError::CheckpointPruned { id });
        }
        let manifest = self.read_manifest_object(id)?;
        self.check_manifest_against_row(&manifest, &row)?;
        match manifest.snapshot_schema_version {
            V1_SCHEMA_VERSION => {
                let (snapshot, skipped_optional_sections) = self.load_v1_sections(&manifest)?;
                Ok(LoadedCheckpointUnified {
                    id,
                    manifest,
                    snapshot: LoadedSnapshot::V1(Box::new(snapshot)),
                    skipped_optional_sections,
                })
            }
            V2_SCHEMA_VERSION => {
                let (snapshot, skipped_optional_sections) = self.load_v2_sections(&manifest)?;
                Ok(LoadedCheckpointUnified {
                    id,
                    manifest,
                    snapshot: LoadedSnapshot::V2(Box::new(snapshot)),
                    skipped_optional_sections,
                })
            }
            other => Err(ProtocolError::UnsupportedSnapshotSchemaVersion(other).into()),
        }
    }

    /// Load and verify a checkpoint manifest.
    pub fn load_manifest(&self, id: CheckpointId) -> Result<ManifestV1, PersistenceError> {
        let row = self
            .catalog
            .checkpoint_row(id)?
            .ok_or(PersistenceError::CheckpointNotFound { id })?;
        let manifest = self.read_manifest_object(id)?;
        self.check_manifest_against_row(&manifest, &row)?;
        Ok(manifest)
    }
}
