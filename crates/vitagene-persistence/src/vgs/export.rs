use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;
use vitagene_protocol::vgs::{
    VGIX_VERSION_V1, VGS_FOOTER_LEN, VGS_HEADER_LEN, VgsBranchMetadata, VgsFooter, VgsHeader,
    VgsIndex, VgsIndexEntry, VgsIndexV2, VgsLimits,
};
use vitagene_protocol::{
    BranchId, CheckpointId, Digest, ManifestV1, ProtocolError, V1_SCHEMA_VERSION,
    V2_SCHEMA_VERSION, VGO_HEADER_LEN,
};

use crate::error::PersistenceError;
use crate::repository::WorldRepository;
use crate::vgs::{VgsContainerVersion, VgsExportSummary};

impl WorldRepository {
    /// Export the closure of `checkpoint_ids` to a portable `.vgs` v1 file.
    pub fn export_vgs(
        &self,
        checkpoint_ids: &[CheckpointId],
        output: impl AsRef<Path>,
    ) -> Result<VgsExportSummary, PersistenceError> {
        export_vgs(self, checkpoint_ids, output.as_ref(), &VgsLimits::default())
    }

    /// Export the closure of `checkpoint_ids` to a portable `.vgs` v2 file
    /// (major 2, branch metadata, v1/v2 snapshot roots).
    pub fn export_vgs_v2(
        &self,
        checkpoint_ids: &[CheckpointId],
        output: impl AsRef<Path>,
    ) -> Result<VgsExportSummary, PersistenceError> {
        export_vgs_v2(self, checkpoint_ids, output.as_ref(), &VgsLimits::default())
    }
}
/// Export selected checkpoint roots and their transitive object closure as a
/// portable `.vgs` v1 container.
pub fn export_vgs(
    repo: &WorldRepository,
    checkpoint_ids: &[CheckpointId],
    output: &Path,
    limits: &VgsLimits,
) -> Result<VgsExportSummary, PersistenceError> {
    export_vgs_with_container(
        repo,
        checkpoint_ids,
        output,
        limits,
        VgsContainerVersion::V1,
    )
}

/// Export selected checkpoint roots and their transitive object closure as a
/// portable `.vgs` v2 container (major 2, branch metadata, v1/v2 roots).
pub fn export_vgs_v2(
    repo: &WorldRepository,
    checkpoint_ids: &[CheckpointId],
    output: &Path,
    limits: &VgsLimits,
) -> Result<VgsExportSummary, PersistenceError> {
    export_vgs_with_container(
        repo,
        checkpoint_ids,
        output,
        limits,
        VgsContainerVersion::V2,
    )
}

/// Export with an explicit container generation.
pub fn export_vgs_with_container(
    repo: &WorldRepository,
    checkpoint_ids: &[CheckpointId],
    output: &Path,
    limits: &VgsLimits,
    container: VgsContainerVersion,
) -> Result<VgsExportSummary, PersistenceError> {
    if checkpoint_ids.is_empty() {
        return Err(PersistenceError::InvalidRequest(
            "export requires at least one root checkpoint".to_owned(),
        ));
    }
    let mut roots: BTreeSet<CheckpointId> = BTreeSet::new();
    for id in checkpoint_ids {
        roots.insert(*id);
    }
    let mut manifests_by_root: BTreeMap<CheckpointId, ManifestV1> = BTreeMap::new();
    let mut digests: BTreeSet<Digest> = BTreeSet::new();
    for id in &roots {
        let manifest = repo.load_manifest(*id)?;
        match manifest.snapshot_schema_version {
            V1_SCHEMA_VERSION => {}
            V2_SCHEMA_VERSION => {
                if container == VgsContainerVersion::V1 {
                    return Err(PersistenceError::DowngradeNotSupported {
                        checkpoint_id: *id,
                        from_schema: V2_SCHEMA_VERSION,
                        to_schema: V1_SCHEMA_VERSION,
                        reason: ".vgs container v1 supports v1 snapshots only".to_owned(),
                    });
                }
            }
            other => {
                return Err(ProtocolError::UnsupportedSnapshotSchemaVersion(other).into());
            }
        }
        digests.insert(id.to_digest());
        for desc in &manifest.sections {
            digests.insert(desc.object_digest);
        }
        manifests_by_root.insert(*id, manifest);
    }

    let mut records: Vec<(Digest, Vec<u8>)> = Vec::with_capacity(digests.len());
    let mut decompressed_bytes = 0u64;
    let max_record_bytes =
        (VGO_HEADER_LEN as u64).saturating_add(limits.object.max_compressed_bytes);
    for digest in &digests {
        // Fully verify the object payload before including its envelope.
        let object = repo.cas().get_object(digest)?;
        // A legacy whole section may be readable locally but too large for
        // this container. Do not publish a file the same reader will reject.
        if object.raw_bytes > limits.object.max_uncompressed_bytes {
            return Err(PersistenceError::SizeLimitExceeded {
                context: "vgs raw object bytes",
                actual: object.raw_bytes,
                limit: limits.object.max_uncompressed_bytes,
            });
        }
        if object.stored_bytes > max_record_bytes {
            return Err(PersistenceError::SizeLimitExceeded {
                context: ".vgs record bytes",
                actual: object.stored_bytes,
                limit: max_record_bytes,
            });
        }
        decompressed_bytes = decompressed_bytes
            .checked_add(object.raw_bytes)
            .ok_or(PersistenceError::ValueOutOfRange("decompressed byte sum"))?;
        if decompressed_bytes > limits.max_total_decompressed_bytes {
            return Err(PersistenceError::SizeLimitExceeded {
                context: "vgs total decompressed bytes",
                actual: decompressed_bytes,
                limit: limits.max_total_decompressed_bytes,
            });
        }
        let raw = repo.cas().raw_object_bytes(digest)?;
        records.push((*digest, raw));
    }

    let header_bytes = match container {
        VgsContainerVersion::V1 => VgsHeader::v1(),
        VgsContainerVersion::V2 => VgsHeader::v2(),
    }
    .encode()?;
    let mut header_buf = [0u8; VGS_HEADER_LEN];
    header_buf.copy_from_slice(&header_bytes);

    let output = output.to_path_buf();
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    fs::create_dir_all(&parent).map_err(|e| PersistenceError::io(&parent, e))?;
    let mut tmp = NamedTempFile::new_in(&parent).map_err(|e| PersistenceError::io(&parent, e))?;
    tmp.write_all(&header_buf)
        .map_err(|e| PersistenceError::io(tmp.path(), e))?;

    let mut offset = VGS_HEADER_LEN as u64;
    let mut entries = Vec::with_capacity(records.len());
    for (digest, raw) in &records {
        let record_length = raw.len() as u64;
        if record_length < VGO_HEADER_LEN as u64 {
            return Err(ProtocolError::InvalidVgs(format!(
                "object {digest} record shorter than envelope header"
            ))
            .into());
        }
        tmp.write_all(raw)
            .map_err(|e| PersistenceError::io(tmp.path(), e))?;
        entries.push(VgsIndexEntry {
            digest: *digest,
            offset,
            record_length,
        });
        offset = offset
            .checked_add(record_length)
            .ok_or(PersistenceError::ValueOutOfRange("vgs offset"))?;
    }
    let index_offset = offset;

    let branches = if container == VgsContainerVersion::V2 {
        let mut branch_ids: BTreeSet<BranchId> = BTreeSet::new();
        for id in &roots {
            if let Some(manifest) = manifests_by_root.get(id) {
                branch_ids.insert(manifest.branch_id);
            }
        }
        let catalog_branches = repo.list_branches()?;
        let mut metadata = Vec::new();
        for branch_id in branch_ids {
            if let Some(row) = catalog_branches.iter().find(|b| b.id == branch_id) {
                let head = row.head_checkpoint.filter(|head| roots.contains(head));
                let fork = row.fork_checkpoint.filter(|fork| roots.contains(fork));
                metadata.push(VgsBranchMetadata {
                    branch_id,
                    name: row.name.clone(),
                    head_checkpoint: head,
                    fork_checkpoint: fork,
                    created_at: row.created_at.max(0),
                });
            }
        }
        metadata
    } else {
        Vec::new()
    };

    let index_bytes = match container {
        VgsContainerVersion::V1 => VgsIndex {
            version: VGIX_VERSION_V1,
            roots: roots.iter().map(|id| id.to_digest()).collect(),
            entries,
        }
        .encode(limits)?,
        VgsContainerVersion::V2 => VgsIndexV2 {
            roots: roots.iter().map(|id| id.to_digest()).collect(),
            entries,
            branches,
        }
        .encode(limits)?,
    };
    let index_length = index_bytes.len() as u64;
    let index_digest = Digest::from_bytes(*blake3::hash(&index_bytes).as_bytes());
    let total_bytes = index_offset
        .checked_add(index_length)
        .and_then(|v| v.checked_add(VGS_FOOTER_LEN as u64))
        .ok_or(PersistenceError::ValueOutOfRange("vgs total length"))?;
    if total_bytes > limits.max_container_bytes {
        return Err(PersistenceError::SizeLimitExceeded {
            context: ".vgs container bytes",
            actual: total_bytes,
            limit: limits.max_container_bytes,
        });
    }
    tmp.write_all(&index_bytes)
        .map_err(|e| PersistenceError::io(tmp.path(), e))?;
    let footer = VgsFooter {
        index_offset,
        index_length,
        total_file_length: total_bytes,
        index_digest,
    };
    tmp.write_all(&footer.encode())
        .map_err(|e| PersistenceError::io(tmp.path(), e))?;
    tmp.flush()
        .map_err(|e| PersistenceError::io(tmp.path(), e))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| PersistenceError::io(tmp.path(), e))?;

    match tmp.persist(&output) {
        Ok(_) => {}
        Err(err) => {
            let tempfile::PersistError { error, file } = err;
            let tmp_path = file.path().to_path_buf();
            drop(file);
            return Err(PersistenceError::io(tmp_path, error));
        }
    }
    Ok(VgsExportSummary {
        output,
        root_count: roots.len(),
        object_count: records.len(),
        total_bytes,
        index_length,
        decompressed_bytes,
    })
}
