//! Basic portable `.vgs` container writer/reader with full validation.
//!
//! Export resolves the closure of the requested root checkpoints (manifest +
//! all section descriptor objects), writes every `.vgo` envelope exactly once,
//! appends the `VGIX` index and `VGSEND01` footer via a temp sibling + sync +
//! atomic rename. The reader is an in-memory reference validator: it checks
//! header/footer/index digests, non-overlapping bounded record ranges, each
//! `.vgo` envelope, root manifests, state hashes, dependency closure and
//! decompressed-size limits.
//!
//! Catalog import (recreating checkpoints/branches/head policies in a
//! repository) is a later P3 step; [`ValidatedVgs::store_objects_in_cas`]
//! covers the object-store half of import.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;
use vitagene_protocol::registry::DEFAULT_ZSTD_WINDOW_LOG_MAX;
use vitagene_protocol::vgs::{
    VGIX_VERSION_V1, VGS_FOOTER_LEN, VGS_HEADER_LEN, VgsFooter, VgsHeader, VgsIndex, VgsIndexEntry,
    VgsLimits,
};
use vitagene_protocol::{
    CheckpointId, Digest, ManifestV1, ObjectKind, ProtocolError, SectionDescriptorV1,
    V1_SCHEMA_VERSION, VGO_HEADER_LEN, VersionRegistry, WorldSnapshot,
};

use crate::cas::{CasLimits, CasStore, decode_vgo_bytes};
use crate::error::PersistenceError;
use crate::repository::WorldRepository;

/// Summary of a successful `.vgs` export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsExportSummary {
    pub output: PathBuf,
    pub root_count: usize,
    pub object_count: usize,
    pub total_bytes: u64,
    pub index_length: u64,
    pub decompressed_bytes: u64,
}

/// One validated object from a `.vgs` container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsObject {
    pub digest: Digest,
    pub kind: ObjectKind,
    pub schema_version: u16,
    pub raw_bytes: u64,
    pub stored_bytes: u64,
    pub payload: Vec<u8>,
}

/// Fully validated portable container contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedVgs {
    pub header: VgsHeader,
    pub roots: Vec<Digest>,
    pub entries: Vec<VgsIndexEntry>,
    pub objects: BTreeMap<Digest, VgsObject>,
    pub container_bytes: u64,
}

/// Summary of storing validated container objects into a CAS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VgsCasImportSummary {
    pub objects_total: usize,
    pub objects_created: usize,
}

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
            let outcome = cas.put_raw(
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
    /// Export the closure of `checkpoint_ids` to a portable `.vgs` file.
    pub fn export_vgs(
        &self,
        checkpoint_ids: &[CheckpointId],
        output: impl AsRef<Path>,
    ) -> Result<VgsExportSummary, PersistenceError> {
        export_vgs(self, checkpoint_ids, output.as_ref(), &VgsLimits::default())
    }
}

/// Export selected checkpoint roots and their transitive object closure.
pub fn export_vgs(
    repo: &WorldRepository,
    checkpoint_ids: &[CheckpointId],
    output: &Path,
    limits: &VgsLimits,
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
    let mut digests: BTreeSet<Digest> = BTreeSet::new();
    for id in &roots {
        let manifest = repo.load_manifest(*id)?;
        digests.insert(id.to_digest());
        for desc in &manifest.sections {
            digests.insert(desc.object_digest);
        }
    }

    let mut records: Vec<(Digest, Vec<u8>)> = Vec::with_capacity(digests.len());
    let mut decompressed_bytes = 0u64;
    for digest in &digests {
        // Fully verify the object payload before including its envelope.
        let object = repo.cas().get_object(digest)?;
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

    let header_bytes = VgsHeader::v1().encode()?;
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
    let index = VgsIndex {
        version: VGIX_VERSION_V1,
        roots: roots.iter().map(|id| id.to_digest()).collect(),
        entries,
    };
    let index_bytes = index.encode(limits)?;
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

/// Read and fully validate a `.vgs` file into memory.
pub fn read_vgs_file(
    path: impl AsRef<Path>,
    limits: &VgsLimits,
) -> Result<ValidatedVgs, PersistenceError> {
    let path = path.as_ref();
    let metadata = fs::metadata(path).map_err(|e| PersistenceError::io(path, e))?;
    if metadata.len() > limits.max_container_bytes {
        return Err(PersistenceError::SizeLimitExceeded {
            context: ".vgs container file",
            actual: metadata.len(),
            limit: limits.max_container_bytes,
        });
    }
    let bytes = fs::read(path).map_err(|e| PersistenceError::io(path, e))?;
    read_vgs_bytes(&bytes, limits)
}

/// Validate a `.vgs` container from raw bytes.
pub fn read_vgs_bytes(bytes: &[u8], limits: &VgsLimits) -> Result<ValidatedVgs, PersistenceError> {
    let file_len = bytes.len() as u64;
    if file_len > limits.max_container_bytes {
        return Err(PersistenceError::SizeLimitExceeded {
            context: ".vgs container bytes",
            actual: file_len,
            limit: limits.max_container_bytes,
        });
    }
    if bytes.len() < VGS_HEADER_LEN + VGS_FOOTER_LEN {
        return Err(ProtocolError::InvalidVgs(format!(
            ".vgs file too short: {} bytes",
            bytes.len()
        ))
        .into());
    }
    let header = VgsHeader::decode(&bytes[..VGS_HEADER_LEN])?;
    let footer = VgsFooter::decode(&bytes[bytes.len() - VGS_FOOTER_LEN..])?;
    if footer.total_file_length != file_len {
        return Err(ProtocolError::InvalidVgs(format!(
            "footer total_file_length {} != file size {file_len}",
            footer.total_file_length
        ))
        .into());
    }
    if footer.index_offset < VGS_HEADER_LEN as u64 {
        return Err(ProtocolError::InvalidVgs("index overlaps file header".to_owned()).into());
    }
    let index_end = footer
        .index_offset
        .checked_add(footer.index_length)
        .ok_or(ProtocolError::ArithmeticOverflow)?;
    if index_end.checked_add(VGS_FOOTER_LEN as u64) != Some(file_len) {
        return Err(ProtocolError::InvalidVgs(
            "index/footer layout does not reach end of file".to_owned(),
        )
        .into());
    }
    let index_start_usize = usize::try_from(footer.index_offset)
        .map_err(|_| ProtocolError::InvalidVgs("index offset overflows usize".to_owned()))?;
    let index_len_usize = usize::try_from(footer.index_length)
        .map_err(|_| ProtocolError::InvalidVgs("index length overflows usize".to_owned()))?;
    let index_end_usize = index_start_usize
        .checked_add(index_len_usize)
        .ok_or(ProtocolError::ArithmeticOverflow)?;
    let index_slice = bytes
        .get(index_start_usize..index_end_usize)
        .ok_or_else(|| ProtocolError::InvalidVgs("index out of file bounds".to_owned()))?;
    let actual_index_digest = Digest::from_bytes(*blake3::hash(index_slice).as_bytes());
    if actual_index_digest != footer.index_digest {
        return Err(ProtocolError::InvalidVgs(format!(
            "VGIX digest mismatch: footer {}, actual {actual_index_digest}",
            footer.index_digest
        ))
        .into());
    }
    let index = VgsIndex::decode(index_slice, limits)?;
    if index.roots.is_empty() {
        return Err(ProtocolError::InvalidVgs("VGIX contains no roots".to_owned()).into());
    }

    // Bounds and non-overlap of record ranges.
    let mut ranges: Vec<(u64, u64)> = Vec::with_capacity(index.entries.len());
    for entry in &index.entries {
        if entry.record_length < VGO_HEADER_LEN as u64 {
            return Err(ProtocolError::InvalidVgs(format!(
                "record for {} shorter than .vgo header",
                entry.digest
            ))
            .into());
        }
        let end = entry
            .offset
            .checked_add(entry.record_length)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        if entry.offset < VGS_HEADER_LEN as u64 || end > footer.index_offset {
            return Err(ProtocolError::InvalidVgs(format!(
                "record for {} out of bounds [{}, {end}) vs index {}",
                entry.digest, entry.offset, footer.index_offset
            ))
            .into());
        }
        ranges.push((entry.offset, end));
    }
    ranges.sort_unstable();
    for pair in ranges.windows(2) {
        if pair[0].1 > pair[1].0 {
            return Err(ProtocolError::InvalidVgs(format!(
                "overlapping record ranges [{}, {}) and [{}, {})",
                pair[0].0, pair[0].1, pair[1].0, pair[1].1
            ))
            .into());
        }
    }

    let cas_limits = CasLimits {
        max_raw_bytes: limits.object.max_uncompressed_bytes,
        max_compressed_bytes: limits.object.max_compressed_bytes,
        zstd_window_log_max: DEFAULT_ZSTD_WINDOW_LOG_MAX,
    };
    let mut objects: BTreeMap<Digest, VgsObject> = BTreeMap::new();
    let mut total_decompressed = 0u64;
    for entry in &index.entries {
        let start = usize::try_from(entry.offset)
            .map_err(|_| ProtocolError::InvalidVgs("record offset overflows usize".to_owned()))?;
        let end = usize::try_from(entry.offset + entry.record_length)
            .map_err(|_| ProtocolError::InvalidVgs("record end overflows usize".to_owned()))?;
        let record = bytes
            .get(start..end)
            .ok_or_else(|| ProtocolError::InvalidVgs("record out of file bounds".to_owned()))?;
        let object = decode_vgo_bytes(record, &entry.digest, &cas_limits)?;
        if object.stored_bytes != entry.record_length {
            return Err(ProtocolError::InvalidVgs(format!(
                "record length mismatch for {}",
                entry.digest
            ))
            .into());
        }
        total_decompressed = total_decompressed
            .checked_add(object.raw_bytes)
            .ok_or(PersistenceError::ValueOutOfRange("decompressed byte sum"))?;
        if total_decompressed > limits.max_total_decompressed_bytes {
            return Err(PersistenceError::SizeLimitExceeded {
                context: "vgs total decompressed bytes",
                actual: total_decompressed,
                limit: limits.max_total_decompressed_bytes,
            });
        }
        objects.insert(
            entry.digest,
            VgsObject {
                digest: entry.digest,
                kind: object.kind,
                schema_version: object.schema_version,
                raw_bytes: object.raw_bytes,
                stored_bytes: object.stored_bytes,
                payload: object.payload,
            },
        );
    }

    // Root manifest and dependency closure validation.
    let payloads_for = |manifest: &ManifestV1| -> BTreeMap<(u16, Vec<u8>), Vec<u8>> {
        let mut payloads = BTreeMap::new();
        for desc in &manifest.sections {
            if let Ok(kind) = desc.object_kind()
                && VersionRegistry::V1.is_supported(kind, desc.schema_version)
                && let Some(dep) = objects.get(&desc.object_digest)
            {
                payloads.insert((desc.kind, desc.logical_key.clone()), dep.payload.clone());
            }
        }
        payloads
    };

    for root in &index.roots {
        let root_obj = objects.get(root).ok_or_else(|| {
            ProtocolError::InvalidVgs(format!("missing root manifest object {root}"))
        })?;
        if root_obj.kind != ObjectKind::Manifest || root_obj.schema_version != V1_SCHEMA_VERSION {
            return Err(ProtocolError::InvalidVgs(format!(
                "root object {root} is {} v{}, expected Manifest v1",
                root_obj.kind, root_obj.schema_version
            ))
            .into());
        }
        let manifest = ManifestV1::decode_payload(&root_obj.payload)?;
        if manifest.checkpoint_id()? != CheckpointId::from_digest(*root) {
            return Err(
                ProtocolError::InvalidVgs(format!("root manifest {root} digest mismatch")).into(),
            );
        }
        manifest.verify_state_hash()?;
        validate_section_dependencies(&manifest, &objects)?;
        let payloads = payloads_for(&manifest);
        let snapshot = WorldSnapshot::from_manifest_sections(&manifest, &payloads)?;
        if snapshot.state_hash()? != manifest.state_hash {
            return Err(ProtocolError::InvalidVgs(format!(
                "root manifest {root} state hash mismatch after decoding"
            ))
            .into());
        }
    }

    Ok(ValidatedVgs {
        header,
        roots: index.roots,
        entries: index.entries,
        objects,
        container_bytes: file_len,
    })
}

fn validate_section_dependencies(
    manifest: &ManifestV1,
    objects: &BTreeMap<Digest, VgsObject>,
) -> Result<(), PersistenceError> {
    for desc in &manifest.sections {
        validate_one_dependency(desc, objects)?;
    }
    Ok(())
}

fn validate_one_dependency(
    desc: &SectionDescriptorV1,
    objects: &BTreeMap<Digest, VgsObject>,
) -> Result<(), PersistenceError> {
    let kind = match desc.object_kind() {
        Ok(kind) => kind,
        Err(err) => {
            if desc.required {
                return Err(err.into());
            }
            return Ok(());
        }
    };
    if kind == ObjectKind::Manifest {
        return Err(ProtocolError::InvalidPayload(
            "manifest kind is not allowed as a snapshot section".to_owned(),
        )
        .into());
    }
    if let Err(err) = VersionRegistry::V1.check(kind, desc.schema_version) {
        if desc.required {
            return Err(err.into());
        }
        return Ok(());
    }
    let dep = objects.get(&desc.object_digest).ok_or_else(|| {
        ProtocolError::InvalidVgs(format!(
            "missing dependency object {} for section kind {kind}",
            desc.object_digest
        ))
    })?;
    if dep.kind != kind || dep.schema_version != desc.schema_version {
        return Err(ProtocolError::InvalidVgs(format!(
            "dependency object {} has {} v{}, descriptor expects {kind} v{}",
            desc.object_digest, dep.kind, dep.schema_version, desc.schema_version
        ))
        .into());
    }
    Ok(())
}
