use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

use vitagene_protocol::registry::DEFAULT_ZSTD_WINDOW_LOG_MAX;
use vitagene_protocol::vgs::{
    VGS_FOOTER_LEN, VGS_HEADER_LEN, VGS_MAJOR_V1, VGS_MAJOR_V2, VgsFooter, VgsHeader, VgsIndex,
    VgsIndexV2, VgsLimits,
};
use vitagene_protocol::{
    Digest, ManifestV1, ObjectKind, ProtocolError, SectionDescriptorV1, V1_SCHEMA_VERSION,
    V2_SCHEMA_VERSION, VGO_HEADER_LEN, VersionRegistry, VgoHeader, WorldSnapshot, WorldSnapshotV2,
};

use super::{ValidatedVgs, VgsObject};
use crate::cas::{CasLimits, decode_vgo_bytes};
use crate::error::PersistenceError;

/// Read and fully validate a `.vgs` file into memory.
///
/// The container file is read via `seek` + bounded record reads instead of
/// loading the whole container into a single buffer, so validation avoids the
/// duplicate full-container copy while still materializing validated object
/// payloads for closure/state-hash checks.
pub fn read_vgs_file(
    path: impl AsRef<Path>,
    limits: &VgsLimits,
) -> Result<ValidatedVgs, PersistenceError> {
    let path = path.as_ref();
    let file = fs::File::open(path).map_err(|e| PersistenceError::io(path, e))?;
    let metadata = file.metadata().map_err(|e| PersistenceError::io(path, e))?;
    if metadata.len() > limits.max_container_bytes {
        return Err(PersistenceError::SizeLimitExceeded {
            context: ".vgs container file",
            actual: metadata.len(),
            limit: limits.max_container_bytes,
        });
    }
    let mut source = FileSource {
        path: path.to_path_buf(),
        file,
        len: metadata.len(),
    };
    validate_vgs_source(&mut source, limits, VgsReadMode::Unified)
}

/// Strict v1-only `.vgs` reader: accepts major 1 containers only and rejects
/// v2 containers (and v2 snapshot roots) without partial loading.
pub fn read_vgs_v1_file(
    path: impl AsRef<Path>,
    limits: &VgsLimits,
) -> Result<ValidatedVgs, PersistenceError> {
    let path = path.as_ref();
    let file = fs::File::open(path).map_err(|e| PersistenceError::io(path, e))?;
    let metadata = file.metadata().map_err(|e| PersistenceError::io(path, e))?;
    if metadata.len() > limits.max_container_bytes {
        return Err(PersistenceError::SizeLimitExceeded {
            context: ".vgs container file",
            actual: metadata.len(),
            limit: limits.max_container_bytes,
        });
    }
    let mut source = FileSource {
        path: path.to_path_buf(),
        file,
        len: metadata.len(),
    };
    validate_vgs_source(&mut source, limits, VgsReadMode::V1Only)
}

/// Validate a `.vgs` container from raw bytes (unified reader chooses major
/// 1 or major 2 by the explicit header, never by trying both layouts).
pub fn read_vgs_bytes(bytes: &[u8], limits: &VgsLimits) -> Result<ValidatedVgs, PersistenceError> {
    let file_len = bytes.len() as u64;
    if file_len > limits.max_container_bytes {
        return Err(PersistenceError::SizeLimitExceeded {
            context: ".vgs container bytes",
            actual: file_len,
            limit: limits.max_container_bytes,
        });
    }
    let mut source = SliceSource { bytes };
    validate_vgs_source(&mut source, limits, VgsReadMode::Unified)
}

/// Strict v1-only `.vgs` bytes reader.
pub fn read_vgs_v1_bytes(
    bytes: &[u8],
    limits: &VgsLimits,
) -> Result<ValidatedVgs, PersistenceError> {
    let file_len = bytes.len() as u64;
    if file_len > limits.max_container_bytes {
        return Err(PersistenceError::SizeLimitExceeded {
            context: ".vgs container bytes",
            actual: file_len,
            limit: limits.max_container_bytes,
        });
    }
    let mut source = SliceSource { bytes };
    validate_vgs_source(&mut source, limits, VgsReadMode::V1Only)
}

trait VgsSource {
    fn len(&self) -> u64;
    fn read_range(&mut self, offset: u64, len: u64) -> Result<Vec<u8>, PersistenceError>;
}

struct SliceSource<'a> {
    bytes: &'a [u8],
}

impl VgsSource for SliceSource<'_> {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_range(&mut self, offset: u64, len: u64) -> Result<Vec<u8>, PersistenceError> {
        let end = offset
            .checked_add(len)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        if end > self.len() {
            return Err(ProtocolError::InvalidVgs(format!(
                "range [{offset}, {end}) out of file bounds"
            ))
            .into());
        }
        let start_usize = usize::try_from(offset)
            .map_err(|_| ProtocolError::InvalidVgs("offset overflows usize".to_owned()))?;
        let end_usize = usize::try_from(end)
            .map_err(|_| ProtocolError::InvalidVgs("offset overflows usize".to_owned()))?;
        let slice = self
            .bytes
            .get(start_usize..end_usize)
            .ok_or_else(|| ProtocolError::InvalidVgs("range out of file bounds".to_owned()))?;
        Ok(slice.to_vec())
    }
}

struct FileSource {
    path: PathBuf,
    file: fs::File,
    len: u64,
}

impl VgsSource for FileSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_range(&mut self, offset: u64, len: u64) -> Result<Vec<u8>, PersistenceError> {
        let end = offset
            .checked_add(len)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        if end > self.len {
            return Err(ProtocolError::InvalidVgs(format!(
                "range [{offset}, {end}) out of file bounds"
            ))
            .into());
        }
        let len_usize = usize::try_from(len)
            .map_err(|_| ProtocolError::InvalidVgs("range length overflows usize".to_owned()))?;
        let mut buf = vec![0u8; len_usize];
        self.file
            .seek(SeekFrom::Start(offset))
            .map_err(|e| PersistenceError::io(&self.path, e))?;
        self.file
            .read_exact(&mut buf)
            .map_err(|e| PersistenceError::io(&self.path, e))?;
        Ok(buf)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VgsReadMode {
    /// Select major 1 / major 2 and snapshot schema from explicit fields.
    Unified,
    /// Strict v1 reader: reject major 2 and any non-v1 snapshot root.
    V1Only,
}

fn check_validation_budget(
    limits: &VgsLimits,
    started: Instant,
    context: &'static str,
) -> Result<(), PersistenceError> {
    if limits.max_validation_millis == 0 {
        return Ok(());
    }
    let elapsed = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    if elapsed > limits.max_validation_millis {
        return Err(PersistenceError::SizeLimitExceeded {
            context,
            actual: elapsed,
            limit: limits.max_validation_millis,
        });
    }
    Ok(())
}

fn validate_vgs_source<S: VgsSource>(
    source: &mut S,
    limits: &VgsLimits,
    mode: VgsReadMode,
) -> Result<ValidatedVgs, PersistenceError> {
    let started = Instant::now();
    check_validation_budget(limits, started, ".vgs validation time budget (ms)")?;
    let file_len = source.len();
    if file_len < (VGS_HEADER_LEN + VGS_FOOTER_LEN) as u64 {
        return Err(
            ProtocolError::InvalidVgs(format!(".vgs file too short: {file_len} bytes")).into(),
        );
    }
    let header_bytes = source.read_range(0, VGS_HEADER_LEN as u64)?;
    let header = VgsHeader::decode(&header_bytes)?;
    if mode == VgsReadMode::V1Only && header.major != VGS_MAJOR_V1 {
        return Err(ProtocolError::InvalidVgs(format!(
            "unsupported .vgs major version {}",
            header.major
        ))
        .into());
    }
    let footer_bytes =
        source.read_range(file_len - VGS_FOOTER_LEN as u64, VGS_FOOTER_LEN as u64)?;
    let footer = VgsFooter::decode(&footer_bytes)?;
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
    let index_bytes = source.read_range(footer.index_offset, footer.index_length)?;
    let actual_index_digest = Digest::from_bytes(*blake3::hash(&index_bytes).as_bytes());
    if actual_index_digest != footer.index_digest {
        return Err(ProtocolError::InvalidVgs(format!(
            "VGIX digest mismatch: footer {}, actual {actual_index_digest}",
            footer.index_digest
        ))
        .into());
    }
    let (roots, entries, branches) = match header.major {
        VGS_MAJOR_V1 => {
            let index = VgsIndex::decode(&index_bytes, limits)?;
            (index.roots, index.entries, Vec::new())
        }
        VGS_MAJOR_V2 => {
            let index = VgsIndexV2::decode(&index_bytes, limits)?;
            (index.roots, index.entries, index.branches)
        }
        other => {
            return Err(ProtocolError::InvalidVgs(format!(
                "unsupported .vgs major version {other}"
            ))
            .into());
        }
    };
    if roots.is_empty() {
        return Err(ProtocolError::InvalidVgs("VGIX contains no roots".to_owned()).into());
    }

    // Bounds and non-overlap of record ranges.
    let max_record_bytes =
        (VGO_HEADER_LEN as u64).saturating_add(limits.object.max_compressed_bytes);
    let mut ranges: Vec<(u64, u64)> = Vec::with_capacity(entries.len());
    for entry in &entries {
        if entry.record_length < VGO_HEADER_LEN as u64 {
            return Err(ProtocolError::InvalidVgs(format!(
                "record for {} shorter than .vgo header",
                entry.digest
            ))
            .into());
        }
        if entry.record_length > max_record_bytes {
            return Err(PersistenceError::SizeLimitExceeded {
                context: ".vgs record bytes",
                actual: entry.record_length,
                limit: max_record_bytes,
            });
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
    // Preflight: read only the fixed `.vgo` headers and declared lengths
    // before decompressing or materializing any payload. A valid-looking
    // container whose declared decompressed total (or per-object size) exceeds
    // the configured budget is rejected here without allocation of payload
    // buffers.
    let vgo_limits = cas_limits.vgo_limits();
    let mut declared_total = 0u64;
    for entry in &entries {
        check_validation_budget(limits, started, ".vgs validation time budget (ms)")?;
        let header_bytes = source.read_range(entry.offset, VGO_HEADER_LEN as u64)?;
        let header = VgoHeader::decode(&header_bytes)
            .map_err(|err| PersistenceError::corrupt(entry.digest, err.to_string()))?;
        header
            .validate(&vgo_limits)
            .map_err(|err| PersistenceError::corrupt(entry.digest, err.to_string()))?;
        if header.content_digest != entry.digest {
            return Err(PersistenceError::corrupt(
                entry.digest,
                "envelope content_digest does not match its address",
            ));
        }
        if (VGO_HEADER_LEN as u64).saturating_add(header.compressed_length) != entry.record_length {
            return Err(ProtocolError::InvalidVgs(format!(
                "record length mismatch for {}",
                entry.digest
            ))
            .into());
        }
        declared_total = declared_total
            .checked_add(header.uncompressed_length)
            .ok_or(PersistenceError::ValueOutOfRange(
                "declared decompressed byte sum",
            ))?;
        if declared_total > limits.max_total_decompressed_bytes {
            return Err(PersistenceError::SizeLimitExceeded {
                context: ".vgs preflight declared decompressed bytes",
                actual: declared_total,
                limit: limits.max_total_decompressed_bytes,
            });
        }
    }

    let mut objects: BTreeMap<Digest, VgsObject> = BTreeMap::new();
    let mut total_decompressed = 0u64;
    for entry in &entries {
        check_validation_budget(limits, started, ".vgs validation time budget (ms)")?;
        let record = source.read_range(entry.offset, entry.record_length)?;
        let object = decode_vgo_bytes(&record, &entry.digest, &cas_limits)?;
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

    // Root manifest and dependency closure validation. The snapshot decoder is
    // selected solely by the manifest's explicit snapshot_schema_version.
    let payloads_for = |manifest: &ManifestV1| -> BTreeMap<(u16, Vec<u8>), Vec<u8>> {
        let mut payloads = BTreeMap::new();
        for desc in &manifest.sections {
            if let Ok(_kind) = desc.object_kind()
                && let Some(dep) = objects.get(&desc.object_digest)
            {
                payloads.insert((desc.kind, desc.logical_key.clone()), dep.payload.clone());
            }
        }
        payloads
    };

    let mut root_manifests: BTreeMap<Digest, ManifestV1> = BTreeMap::new();
    for root in &roots {
        check_validation_budget(limits, started, ".vgs validation time budget (ms)")?;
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
        match manifest.snapshot_schema_version {
            V1_SCHEMA_VERSION => {
                validate_section_dependencies(
                    &manifest,
                    &objects,
                    VersionRegistry::V1,
                    Some(V1_SCHEMA_VERSION),
                )?;
                let payloads = payloads_for(&manifest);
                let snapshot = WorldSnapshot::from_manifest_sections(&manifest, &payloads)?;
                if snapshot.state_hash()? != manifest.state_hash {
                    return Err(ProtocolError::InvalidVgs(format!(
                        "root manifest {root} state hash mismatch after decoding"
                    ))
                    .into());
                }
            }
            V2_SCHEMA_VERSION => {
                if header.major == VGS_MAJOR_V1 {
                    return Err(ProtocolError::InvalidVgs(format!(
                        "root manifest {root} uses snapshot schema v2; .vgs container v1 supports v1 only"
                    ))
                    .into());
                }
                validate_section_dependencies(
                    &manifest,
                    &objects,
                    VersionRegistry::V2,
                    Some(V2_SCHEMA_VERSION),
                )?;
                let payloads = payloads_for(&manifest);
                let snapshot = WorldSnapshotV2::from_manifest_sections(&manifest, &payloads)?;
                if snapshot.state_hash_like(&manifest)? != manifest.state_hash {
                    return Err(ProtocolError::InvalidVgs(format!(
                        "root manifest {root} state hash mismatch after decoding"
                    ))
                    .into());
                }
            }
            other => {
                return Err(ProtocolError::UnsupportedSnapshotSchemaVersion(other).into());
            }
        }
        root_manifests.insert(*root, manifest);
    }

    if header.major == VGS_MAJOR_V2 {
        let root_ids: BTreeSet<Digest> = roots.iter().copied().collect();
        for branch in &branches {
            if !root_manifests
                .values()
                .any(|manifest| manifest.branch_id == branch.branch_id)
            {
                return Err(ProtocolError::InvalidVgs(format!(
                    "branch metadata {} has no root manifest in the container",
                    branch.branch_id
                ))
                .into());
            }
            if let Some(head) = branch.head_checkpoint {
                let head_digest = head.to_digest();
                if !root_ids.contains(&head_digest) {
                    return Err(ProtocolError::InvalidVgs(format!(
                        "branch metadata {} head {} is not a root",
                        branch.branch_id, head
                    ))
                    .into());
                }
                if let Some(manifest) = root_manifests.get(&head_digest)
                    && manifest.branch_id != branch.branch_id
                {
                    return Err(ProtocolError::InvalidVgs(format!(
                        "branch metadata {} head {} belongs to branch {}",
                        branch.branch_id, head, manifest.branch_id
                    ))
                    .into());
                }
            }
            if let Some(fork) = branch.fork_checkpoint
                && !root_ids.contains(&fork.to_digest())
            {
                return Err(ProtocolError::InvalidVgs(format!(
                    "branch metadata {} fork {} is not a root",
                    branch.branch_id, fork
                ))
                .into());
            }
        }
    }

    // The last root can include a large packed history. Its decoding and
    // canonical re-encoding must count towards the same import budget.
    check_validation_budget(limits, started, ".vgs validation time budget (ms)")?;
    Ok(ValidatedVgs {
        header,
        roots,
        entries,
        branches,
        objects,
        container_bytes: file_len,
    })
}

fn validate_section_dependencies(
    manifest: &ManifestV1,
    objects: &BTreeMap<Digest, VgsObject>,
    registry: VersionRegistry,
    required_schema_version: Option<u16>,
) -> Result<(), PersistenceError> {
    for desc in &manifest.sections {
        validate_one_dependency(desc, objects, registry, required_schema_version)?;
    }
    Ok(())
}

fn validate_one_dependency(
    desc: &SectionDescriptorV1,
    objects: &BTreeMap<Digest, VgsObject>,
    registry: VersionRegistry,
    required_schema_version: Option<u16>,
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
    if let Err(err) = registry.check(kind, desc.schema_version) {
        if desc.required {
            return Err(err.into());
        }
        return Ok(());
    }
    if let Some(expected) = required_schema_version
        && desc.schema_version != expected
        && !(expected == V2_SCHEMA_VERSION
            && vitagene_protocol::supports_v2_section(kind, desc.schema_version))
    {
        if desc.required {
            return Err(ProtocolError::UnsupportedSchemaVersion {
                kind,
                version: desc.schema_version,
            }
            .into());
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
