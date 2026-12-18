//! Portable `.vgs` container writer/reader with full validation and
//! atomic catalog import/registration.
//!
//! Export resolves the closure of the requested root checkpoints (manifest +
//! all section descriptor objects), writes every `.vgo` envelope exactly once,
//! appends the `VGIX` index and `VGSEND01` footer via a temp sibling + sync +
//! atomic rename. The reader validates header/footer/index digests,
//! non-overlapping bounded record ranges, each `.vgo` envelope, root
//! manifests, state hashes, dependency closure and decompressed-size limits.
//!
//! [`WorldRepository::import_vgs`] validates the container before touching the
//! repository, stages/verifies objects in the CAS, enforces hard quota, and
//! registers world/branches/checkpoints/objects in one SQLite transaction with
//! an explicit collision/head policy. Failures before the catalog commit leave
//! no partial catalog state (staged objects are rolled back best-effort; a
//! process crash may leave them for GC).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;
use vitagene_protocol::registry::DEFAULT_ZSTD_WINDOW_LOG_MAX;
use vitagene_protocol::vgs::{
    VGIX_VERSION_V1, VGS_FOOTER_LEN, VGS_HEADER_LEN, VgsFooter, VgsHeader, VgsIndex, VgsIndexEntry,
    VgsLimits,
};
use vitagene_protocol::{
    BranchId, CheckpointId, Digest, ManifestV1, ObjectKind, ProtocolError, SectionDescriptorV1,
    V1_SCHEMA_VERSION, VGO_HEADER_LEN, VersionRegistry, WorldId, WorldSnapshot,
};

use crate::cas::{CasLimits, CasStore, DEFAULT_MANUAL_COMPRESSION_LEVEL, decode_vgo_bytes};
use crate::catalog::{ImportBranchInput, ImportCatalogInput, ImportCheckpointInput, ObjectRecord};
use crate::error::PersistenceError;
use crate::repository::{WorldRepository, rollback_created_objects};
use crate::retention::enforce_hard_quota_after_write;

pub use crate::catalog::{ImportCollisionPolicy, ImportHeadPolicy};

/// Options for importing/registering a validated `.vgs` into a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsImportOptions {
    /// Duplicate world/branch/checkpoint collision policy.
    pub collision_policy: ImportCollisionPolicy,
    /// Whether existing branch heads may be changed (default: never).
    pub head_policy: ImportHeadPolicy,
    /// Zstd level used when writing new objects into the CAS.
    pub compression_level: i32,
    /// Container validation limits.
    pub limits: VgsLimits,
    /// Optional catalog `created_at` override (Unix seconds).
    pub created_at: Option<i64>,
}

impl Default for VgsImportOptions {
    fn default() -> Self {
        Self {
            collision_policy: ImportCollisionPolicy::FailOnConflict,
            head_policy: ImportHeadPolicy::NeverOverwrite,
            compression_level: DEFAULT_MANUAL_COMPRESSION_LEVEL,
            limits: VgsLimits::default(),
            created_at: None,
        }
    }
}

impl VgsImportOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_collision_policy(mut self, policy: ImportCollisionPolicy) -> Self {
        self.collision_policy = policy;
        self
    }

    pub fn with_head_policy(mut self, policy: ImportHeadPolicy) -> Self {
        self.head_policy = policy;
        self
    }

    pub fn with_compression_level(mut self, level: i32) -> Self {
        self.compression_level = level;
        self
    }

    pub fn with_limits(mut self, limits: VgsLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn with_created_at_unix(mut self, created_at: i64) -> Self {
        self.created_at = Some(created_at);
        self
    }
}

/// Summary of a successful `.vgs` catalog import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgsImportSummary {
    pub world_id: WorldId,
    pub root_count: usize,
    pub checkpoint_ids: Vec<CheckpointId>,
    pub checkpoints_inserted: usize,
    pub checkpoints_skipped: usize,
    pub branches_created: usize,
    pub branches_head_updated: usize,
    pub objects_total: usize,
    pub objects_created: usize,
    pub container_bytes: u64,
}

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
            .next()
            .map(|manifest| manifest.snapshot_schema_version)
            .unwrap_or(V1_SCHEMA_VERSION);

        let _writer = self.writer_guard()?;

        // Stage/verify objects into the CAS. Existing objects are reused after
        // hash verification; newly created ones are tracked for rollback.
        let mut created_objects: Vec<Digest> = Vec::new();
        let mut records: BTreeMap<Digest, ObjectRecord> = BTreeMap::new();
        for object in validated.objects.values() {
            let outcome = match self.cas.put_raw(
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

        let mut branches_input: Vec<ImportBranchInput> = Vec::new();
        let mut root_heads: BTreeMap<BranchId, CheckpointId> = BTreeMap::new();
        for (branch_id, mut roots) in by_branch {
            roots.sort_by_key(|(id, tick)| (*tick, *id));
            let (root_id, _) = roots.last().copied().ok_or_else(|| {
                PersistenceError::InvalidCatalogData(format!(
                    "branch {branch_id} has no root checkpoint"
                ))
            })?;
            let name = if let Some(existing) = existing_branches.iter().find(|b| b.id == branch_id)
            {
                existing.name.clone()
            } else {
                let base = format!("imported-{}", branch_id.to_hex());
                let mut candidate = base.clone();
                let mut suffix = 2u32;
                while existing_branch_names.contains(&candidate) {
                    candidate = format!("{base}-{suffix}");
                    suffix += 1;
                }
                candidate
            };
            root_heads.insert(branch_id, root_id);
            branches_input.push(ImportBranchInput {
                branch_id,
                name,
                root_checkpoint: Some(root_id),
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
        let catalog_summary = match self.catalog.import_checkpoints(&input) {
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
        if manifest.snapshot_schema_version != V1_SCHEMA_VERSION {
            return Err(PersistenceError::InvalidRequest(format!(
                ".vgs container v1 export supports v1 snapshots only (checkpoint {id} is schema v{})",
                manifest.snapshot_schema_version
            )));
        }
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
    validate_vgs_source(&mut source, limits)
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
    let mut source = SliceSource { bytes };
    validate_vgs_source(&mut source, limits)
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

fn validate_vgs_source<S: VgsSource>(
    source: &mut S,
    limits: &VgsLimits,
) -> Result<ValidatedVgs, PersistenceError> {
    let file_len = source.len();
    if file_len < (VGS_HEADER_LEN + VGS_FOOTER_LEN) as u64 {
        return Err(
            ProtocolError::InvalidVgs(format!(".vgs file too short: {file_len} bytes")).into(),
        );
    }
    let header_bytes = source.read_range(0, VGS_HEADER_LEN as u64)?;
    let header = VgsHeader::decode(&header_bytes)?;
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
    let index = VgsIndex::decode(&index_bytes, limits)?;
    if index.roots.is_empty() {
        return Err(ProtocolError::InvalidVgs("VGIX contains no roots".to_owned()).into());
    }

    // Bounds and non-overlap of record ranges.
    let max_record_bytes =
        (VGO_HEADER_LEN as u64).saturating_add(limits.object.max_compressed_bytes);
    let mut ranges: Vec<(u64, u64)> = Vec::with_capacity(index.entries.len());
    for entry in &index.entries {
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
    let mut objects: BTreeMap<Digest, VgsObject> = BTreeMap::new();
    let mut total_decompressed = 0u64;
    for entry in &index.entries {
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
        if manifest.snapshot_schema_version != V1_SCHEMA_VERSION {
            return Err(ProtocolError::InvalidVgs(format!(
                "root manifest {root} uses snapshot schema v{}; .vgs container v1 supports v1 only",
                manifest.snapshot_schema_version
            ))
            .into());
        }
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
