//! Content-addressed research artifact store linked to sidecar v2 metadata.
//!
//! Artifact bytes live outside the catalog in `research_artifacts/objects/ab/cd/<blake3>.bin`
//! and are addressed by their raw BLAKE3-256 digest. Sidecar
//! `ResearchArtifact` rows store only bounded metadata (label, media type,
//! digest, size, pin/expiry); no artifact bytes or prompts are written to the
//! SQLite catalog.
//!
//! Storage accounting uses the sidecar quota account (`scope`, `unit`
//! configurable; defaults `research_artifacts` / `bytes`):
//! - reserve raw bytes before publishing a new object;
//! - settle (consume reserved) after metadata insertion succeeds;
//! - release reserved capacity on failure or content-addressed dedup.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;
use vitagene_protocol::Digest;

use crate::catalog::Catalog;
use crate::error::PersistenceError;
use crate::sidecar::{
    QuotaAccount, ResearchArtifact, ResearchPruneReport, SidecarContext, validate_opaque_payload,
};

/// Default sidecar quota scope for research artifact storage.
pub const RESEARCH_ARTIFACT_QUOTA_SCOPE: &str = "research_artifacts";
/// Default sidecar quota unit for research artifact storage.
pub const RESEARCH_ARTIFACT_QUOTA_UNIT: &str = "bytes";
/// Default per-artifact raw byte ceiling (64 MiB).
pub const DEFAULT_RESEARCH_ARTIFACT_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Subdirectory (relative to the store root/world directory) holding blobs.
pub const RESEARCH_ARTIFACT_OBJECT_DIR: &str = "research_artifacts";

/// Explicit size limits for [`ResearchArtifactStore`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResearchArtifactLimits {
    /// Maximum raw bytes of one artifact.
    pub max_artifact_bytes: u64,
    /// Sidecar quota scope used for total-byte quota accounting.
    pub quota_scope: String,
    /// Sidecar quota unit used for total-byte quota accounting.
    pub quota_unit: String,
}

impl Default for ResearchArtifactLimits {
    fn default() -> Self {
        Self {
            max_artifact_bytes: DEFAULT_RESEARCH_ARTIFACT_MAX_BYTES,
            quota_scope: RESEARCH_ARTIFACT_QUOTA_SCOPE.to_owned(),
            quota_unit: RESEARCH_ARTIFACT_QUOTA_UNIT.to_owned(),
        }
    }
}

/// Result of storing and linking one research artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredResearchArtifact {
    /// Metadata row persisted in the sidecar catalog.
    pub metadata: ResearchArtifact,
    /// True when a new content-addressed blob was published.
    pub created_object: bool,
    /// True when an existing verified blob was reused (deduplicated).
    pub deduplicated: bool,
    /// Raw artifact size in bytes.
    pub raw_bytes: u64,
    /// Quota account state after the operation.
    pub quota: QuotaAccount,
}

/// Report of pin-aware research artifact metadata/blob pruning.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResearchArtifactPruneReport {
    /// Sidecar metadata pruning result (expired unpinned rows removed only).
    pub metadata: ResearchPruneReport,
    /// Unreferenced blob files removed from disk.
    pub objects_removed: u64,
    /// Bytes freed by blob removal.
    pub bytes_freed: u64,
    /// Referenced blob files retained (including pinned/shared objects).
    pub objects_retained: u64,
    /// Quota bytes refunded via `adjust_consumed_quota`.
    pub quota_refunded: u64,
}

/// Verification summary for all blobs referenced by sidecar metadata.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResearchArtifactVerification {
    pub referenced_objects: u64,
    pub verified_objects: u64,
    pub missing_objects: Vec<Digest>,
    pub corrupt_objects: Vec<(Digest, String)>,
}

impl ResearchArtifactVerification {
    pub fn is_ok(&self) -> bool {
        self.missing_objects.is_empty() && self.corrupt_objects.is_empty()
    }
}

/// Filesystem content-addressed byte store with sidecar metadata/quota link.
#[derive(Debug, Clone)]
pub struct ResearchArtifactStore {
    root_dir: PathBuf,
    limits: ResearchArtifactLimits,
}

impl ResearchArtifactStore {
    /// Open or create a store rooted at `root_dir` with default limits.
    pub fn open(root_dir: impl AsRef<Path>) -> Result<Self, PersistenceError> {
        Self::with_limits(root_dir, ResearchArtifactLimits::default())
    }

    /// Open an existing store root without creating directories or files
    /// (used by read-only maintenance previews).
    pub fn open_existing(root_dir: impl AsRef<Path>) -> Result<Self, PersistenceError> {
        let limits = ResearchArtifactLimits::default();
        validate_label(&limits.quota_scope, "research_artifact.quota_scope")?;
        validate_label(&limits.quota_unit, "research_artifact.quota_unit")?;
        Ok(Self {
            root_dir: root_dir.as_ref().to_path_buf(),
            limits,
        })
    }

    /// Open or create a store with explicit per-artifact size and quota
    /// account labels.
    pub fn with_limits(
        root_dir: impl AsRef<Path>,
        limits: ResearchArtifactLimits,
    ) -> Result<Self, PersistenceError> {
        if limits.max_artifact_bytes == 0 {
            return Err(PersistenceError::InvalidRequest(
                "research artifact max_artifact_bytes must be greater than zero".to_owned(),
            ));
        }
        validate_label(&limits.quota_scope, "research_artifact.quota_scope")?;
        validate_label(&limits.quota_unit, "research_artifact.quota_unit")?;
        let root_dir = root_dir.as_ref().to_path_buf();
        let store = Self { root_dir, limits };
        fs::create_dir_all(store.objects_dir())
            .map_err(|error| PersistenceError::io(store.objects_dir(), error))?;
        fs::create_dir_all(store.staging_dir())
            .map_err(|error| PersistenceError::io(store.staging_dir(), error))?;
        Ok(store)
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    pub fn limits(&self) -> &ResearchArtifactLimits {
        &self.limits
    }

    pub fn artifact_root(&self) -> PathBuf {
        self.root_dir.join(RESEARCH_ARTIFACT_OBJECT_DIR)
    }

    pub fn objects_dir(&self) -> PathBuf {
        self.artifact_root().join("objects")
    }

    pub fn staging_dir(&self) -> PathBuf {
        self.artifact_root().join("staging")
    }

    /// Blob path for a raw BLAKE3 digest: `research_artifacts/objects/ab/cd/<hex>.bin`.
    pub fn object_path(&self, digest: &Digest) -> PathBuf {
        let hex = digest.to_hex();
        self.objects_dir()
            .join(&hex[0..2])
            .join(&hex[2..4])
            .join(format!("{hex}.bin"))
    }

    pub fn object_exists(&self, digest: &Digest) -> bool {
        self.object_path(digest).is_file()
    }

    /// Configure soft/hard total-byte quota limits for this store's quota
    /// account (delegates to [`Catalog::set_quota_limits`]).
    pub fn set_quota_limits(
        &self,
        catalog: &Catalog,
        soft_limit: Option<u64>,
        hard_limit: Option<u64>,
    ) -> Result<QuotaAccount, PersistenceError> {
        catalog.set_quota_limits(
            &self.limits.quota_scope,
            &self.limits.quota_unit,
            soft_limit,
            hard_limit,
        )
    }

    /// Read the store's quota account.
    pub fn quota_account(&self, catalog: &Catalog) -> Result<QuotaAccount, PersistenceError> {
        catalog.get_quota_account(&self.limits.quota_scope, &self.limits.quota_unit)
    }

    /// Store bytes and link sidecar `ResearchArtifact` metadata to the job.
    ///
    /// Content-addressed blobs are deduplicated: if a verified blob with the
    /// same BLAKE3 digest already exists, it is reused and reserved quota is
    /// released instead of consumed. New blobs are written atomically via a
    /// synced staging file and no-clobber publish before metadata insertion.
    pub fn put_artifact(
        &self,
        catalog: &Catalog,
        artifact: &ResearchArtifact,
        bytes: &[u8],
    ) -> Result<StoredResearchArtifact, PersistenceError> {
        let raw_len = u64::try_from(bytes.len())
            .map_err(|_| PersistenceError::ValueOutOfRange("research artifact size"))?;
        if raw_len > self.limits.max_artifact_bytes {
            return Err(PersistenceError::SizeLimitExceeded {
                context: "research artifact raw bytes",
                actual: raw_len,
                limit: self.limits.max_artifact_bytes,
            });
        }
        if artifact.size_bytes != raw_len {
            return Err(PersistenceError::InvalidRequest(format!(
                "research artifact size_bytes {} does not match payload length {raw_len}",
                artifact.size_bytes
            )));
        }
        // Sidecar metadata must never carry prompts/credentials; also reject
        // obvious credential-like material in artifact bytes before storage.
        validate_opaque_payload(bytes, "research.artifact.bytes", usize::MAX)?;
        let actual_digest = Digest::from_bytes(*blake3::hash(bytes).as_bytes());
        if artifact.content_hash != actual_digest {
            return Err(PersistenceError::InvalidRequest(format!(
                "research artifact content_hash {} does not match payload blake3 {}",
                artifact.content_hash, actual_digest
            )));
        }

        let path = self.object_path(&actual_digest);
        let blob_already_exists = path.is_file();
        if blob_already_exists {
            self.verify_object(&actual_digest)?;
        }

        let scope = &self.limits.quota_scope;
        let unit = &self.limits.quota_unit;
        if raw_len > 0 {
            catalog.reserve_quota(scope, unit, raw_len, &artifact.context, None)?;
        }

        let mut created_object = false;
        if !blob_already_exists {
            if let Err(error) = self.publish_blob(bytes, &actual_digest, &path) {
                if raw_len > 0 {
                    let _ = catalog.release_reserved_quota(
                        scope,
                        unit,
                        raw_len,
                        &artifact.context,
                        None,
                    );
                }
                return Err(error);
            }
            created_object = true;
        }

        let metadata = match catalog.put_research_artifact(artifact) {
            Ok(metadata) => metadata,
            Err(error) => {
                if created_object {
                    let _ = fs::remove_file(&path);
                }
                if raw_len > 0 {
                    let _ = catalog.release_reserved_quota(
                        scope,
                        unit,
                        raw_len,
                        &artifact.context,
                        None,
                    );
                }
                return Err(error);
            }
        };

        if raw_len > 0 {
            if created_object {
                catalog.consume_reserved_quota(scope, unit, raw_len, &artifact.context, None)?;
            } else {
                catalog.release_reserved_quota(scope, unit, raw_len, &artifact.context, None)?;
            }
        }
        let quota = self.quota_account(catalog)?;
        Ok(StoredResearchArtifact {
            metadata,
            created_object,
            deduplicated: !created_object,
            raw_bytes: raw_len,
            quota,
        })
    }

    fn publish_blob(
        &self,
        bytes: &[u8],
        digest: &Digest,
        path: &Path,
    ) -> Result<(), PersistenceError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| PersistenceError::io(parent, error))?;
        }
        let staging = self.staging_dir();
        fs::create_dir_all(&staging).map_err(|error| PersistenceError::io(&staging, error))?;
        let mut tmp = NamedTempFile::new_in(&staging)
            .map_err(|error| PersistenceError::io(&staging, error))?;
        tmp.write_all(bytes)
            .map_err(|error| PersistenceError::io(tmp.path(), error))?;
        tmp.flush()
            .map_err(|error| PersistenceError::io(tmp.path(), error))?;
        tmp.as_file()
            .sync_all()
            .map_err(|error| PersistenceError::io(tmp.path(), error))?;
        match tmp.persist_noclobber(path) {
            Ok(_) => {
                #[cfg(unix)]
                if let Some(parent) = path.parent()
                    && let Ok(dir) = fs::File::open(parent)
                {
                    let _ = dir.sync_all();
                }
                Ok(())
            }
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                // Another writer published the same digest concurrently.
                self.verify_object(digest).map(|_| ())
            }
            Err(error) => {
                let tempfile::PersistError { error, file } = error;
                let tmp_path = file.path().to_path_buf();
                drop(file);
                Err(PersistenceError::io(tmp_path, error))
            }
        }
    }

    /// Read a blob and verify its BLAKE3 digest against its address.
    pub fn get_artifact(&self, digest: &Digest) -> Result<Vec<u8>, PersistenceError> {
        self.verify_object(digest)?;
        let path = self.object_path(digest);
        fs::read(&path).map_err(|error| PersistenceError::io(&path, error))
    }

    /// Verify one blob exists and its raw BLAKE3 digest matches `digest`.
    pub fn verify_object(&self, digest: &Digest) -> Result<u64, PersistenceError> {
        let path = self.object_path(digest);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(PersistenceError::ObjectNotFound { digest: *digest });
            }
            Err(error) => return Err(PersistenceError::io(&path, error)),
        };
        let actual = Digest::from_bytes(*blake3::hash(&bytes).as_bytes());
        if actual != *digest {
            return Err(PersistenceError::corrupt(
                *digest,
                format!("research artifact blob blake3 mismatch: computed {actual}"),
            ));
        }
        Ok(bytes.len() as u64)
    }

    /// Verify every blob referenced by surviving sidecar artifact metadata.
    pub fn verify_all(
        &self,
        catalog: &Catalog,
    ) -> Result<ResearchArtifactVerification, PersistenceError> {
        let mut references = BTreeSet::new();
        for artifact in catalog.list_all_research_artifacts()? {
            references.insert(artifact.content_hash);
        }
        let mut report = ResearchArtifactVerification {
            referenced_objects: references.len() as u64,
            ..Default::default()
        };
        for digest in references {
            match self.verify_object(&digest) {
                Ok(_) => report.verified_objects += 1,
                Err(PersistenceError::ObjectNotFound { .. }) => {
                    report.missing_objects.push(digest);
                }
                Err(error) => report.corrupt_objects.push((digest, error.to_string())),
            }
        }
        Ok(report)
    }

    /// Read-only preview of [`ResearchArtifactStore::prune_expired`]: predicts
    /// metadata/blob removal counts, freed bytes and quota refund without
    /// mutating the catalog or filesystem.
    pub fn preview_prune_expired(
        &self,
        catalog: &Catalog,
        at_tick: u64,
    ) -> Result<ResearchArtifactPruneReport, PersistenceError> {
        let metadata = catalog.preview_prune_expired_research(at_tick)?;
        let referenced: BTreeSet<Digest> = catalog
            .list_all_research_artifacts()?
            .into_iter()
            .filter(|artifact| {
                !(!artifact.pinned && artifact.expires_at_tick.is_some_and(|e| e <= at_tick))
            })
            .map(|artifact| artifact.content_hash)
            .collect();
        let mut files = Vec::new();
        collect_blob_files(&self.objects_dir(), &mut files)?;
        files.sort();
        let mut report = ResearchArtifactPruneReport {
            metadata,
            ..Default::default()
        };
        for (digest, path) in files {
            if referenced.contains(&digest) {
                report.objects_retained += 1;
                continue;
            }
            let len = match fs::metadata(&path) {
                Ok(meta) => meta.len(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(PersistenceError::io(&path, error)),
            };
            report.objects_removed += 1;
            report.bytes_freed = report.bytes_freed.saturating_add(len);
        }
        let account = self.quota_account(catalog)?;
        report.quota_refunded = report.bytes_freed.min(account.consumed);
        Ok(report)
    }

    /// Prune expired unpinned research metadata and then remove unreferenced
    /// blobs. Pinned metadata is retained by the sidecar prune, so blobs it
    /// references (including blobs shared with pruned rows) stay on disk.
    /// Freed unique bytes are refunded from the quota account using `context`.
    pub fn prune_expired(
        &self,
        catalog: &Catalog,
        at_tick: u64,
        context: &SidecarContext,
    ) -> Result<ResearchArtifactPruneReport, PersistenceError> {
        context.validate()?;
        let metadata = catalog.prune_expired_research(at_tick)?;
        let referenced: BTreeSet<Digest> = catalog
            .list_all_research_artifacts()?
            .into_iter()
            .map(|artifact| artifact.content_hash)
            .collect();
        let mut files = Vec::new();
        collect_blob_files(&self.objects_dir(), &mut files)?;
        files.sort();
        let mut report = ResearchArtifactPruneReport {
            metadata,
            ..Default::default()
        };
        for (digest, path) in files {
            if referenced.contains(&digest) {
                report.objects_retained += 1;
                continue;
            }
            let len = match fs::metadata(&path) {
                Ok(meta) => meta.len(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(PersistenceError::io(&path, error)),
            };
            match fs::remove_file(&path) {
                Ok(()) => {
                    report.objects_removed += 1;
                    report.bytes_freed = report.bytes_freed.saturating_add(len);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(PersistenceError::io(&path, error)),
            }
        }
        if report.bytes_freed > 0 {
            let account = self.quota_account(catalog)?;
            let refundable = report.bytes_freed.min(account.consumed);
            if refundable > 0 {
                let delta = i64::try_from(refundable)
                    .map_err(|_| PersistenceError::ValueOutOfRange("quota refund"))?;
                catalog.adjust_consumed_quota(
                    &self.limits.quota_scope,
                    &self.limits.quota_unit,
                    -delta,
                    context,
                    None,
                )?;
                report.quota_refunded = refundable;
            }
        }
        Ok(report)
    }
}

fn validate_label(value: &str, field: &'static str) -> Result<(), PersistenceError> {
    if value.is_empty() {
        return Err(PersistenceError::InvalidRequest(format!(
            "{field} must not be empty"
        )));
    }
    if value.len() > 128 {
        return Err(PersistenceError::SizeLimitExceeded {
            context: field,
            actual: value.len() as u64,
            limit: 128,
        });
    }
    if value.chars().any(char::is_control) {
        return Err(PersistenceError::InvalidRequest(format!(
            "{field} must not contain control characters"
        )));
    }
    Ok(())
}

fn collect_blob_files(
    dir: &Path,
    out: &mut Vec<(Digest, PathBuf)>,
) -> Result<(), PersistenceError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(PersistenceError::io(dir, error)),
    };
    for entry in entries {
        let entry = entry.map_err(|error| PersistenceError::io(dir, error))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| PersistenceError::io(&path, error))?;
        if file_type.is_dir() {
            collect_blob_files(&path, out)?;
        } else if file_type.is_file()
            && path.extension().and_then(|value| value.to_str()) == Some("bin")
            && let Some(stem) = path.file_stem().and_then(|value| value.to_str())
            && let Ok(digest) = Digest::from_hex(stem)
        {
            out.push((digest, path));
        }
    }
    Ok(())
}
