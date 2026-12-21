//! Content-addressed `.vgo` object store with Zstandard compression.
//!
//! On-disk layout relative to the world directory:
//! ```text
//! objects/ab/cd/<64-hex-digest>.vgo
//! staging/
//! ```
//! Each object is one independent Zstd frame wrapped in the 64-byte `.vgo`
//! envelope. Objects are immutable: publication uses a temporary file in
//! `staging/` on the same filesystem, `sync_all`, then a no-clobber hard-link
//! publish (`persist_noclobber`). Existing objects are re-verified on reuse and
//! are never overwritten, even when corrupt.
//!
//! Durability note: directory fsync is performed on Unix where supported.
//! Windows does not expose directory fsync through std; file data is synced
//! before atomic no-clobber publication there.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;
use vitagene_protocol::snapshot_v2::MAX_PAGED_SECTION_BYTES;
use vitagene_protocol::{
    Digest, ObjectKind, PAGED_SECTION_SCHEMA, V2_SCHEMA_VERSION, VGO_HEADER_LEN, VersionRegistry,
    VgoEnvelope, VgoHeader, VgoLimits, compute_content_digest, encode_vgo_object,
    supports_v2_section,
};

use crate::error::PersistenceError;

/// Default Zstd level for autosaves (v1 policy).
pub const DEFAULT_AUTOSAVE_COMPRESSION_LEVEL: i32 = 3;
/// Default Zstd level for manual saves/exports (v1 policy).
pub const DEFAULT_MANUAL_COMPRESSION_LEVEL: i32 = 6;

const MAX_ZSTD_LEVEL: i32 = 22;
const MIN_ZSTD_LEVEL: i32 = 1;

/// Configurable CAS limits (defaults per `save-format-v1.md` §2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CasLimits {
    pub max_raw_bytes: u64,
    pub max_compressed_bytes: u64,
    pub zstd_window_log_max: u32,
}

impl Default for CasLimits {
    fn default() -> Self {
        Self {
            max_raw_bytes: vitagene_protocol::DEFAULT_MAX_RAW_OBJECT_BYTES,
            max_compressed_bytes: vitagene_protocol::DEFAULT_MAX_COMPRESSED_OBJECT_BYTES,
            zstd_window_log_max: vitagene_protocol::registry::DEFAULT_ZSTD_WINDOW_LOG_MAX,
        }
    }
}

impl CasLimits {
    pub fn vgo_limits(&self) -> VgoLimits {
        VgoLimits {
            max_uncompressed_bytes: self.max_raw_bytes,
            max_compressed_bytes: self.max_compressed_bytes,
        }
    }
}

/// Outcome of storing an object payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PutOutcome {
    pub digest: Digest,
    pub raw_bytes: u64,
    pub stored_bytes: u64,
    /// `true` if a new `.vgo` file was published, `false` if an existing
    /// verified object was reused.
    pub created: bool,
}

/// Fully read, decompressed and verified object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredObject {
    pub digest: Digest,
    pub kind: ObjectKind,
    pub schema_version: u16,
    pub raw_bytes: u64,
    pub stored_bytes: u64,
    pub payload: Vec<u8>,
}

/// Header-level information read without decompressing the payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredHeader {
    pub digest: Digest,
    pub kind: ObjectKind,
    pub schema_version: u16,
    pub uncompressed_length: u64,
    pub compressed_length: u64,
    pub stored_bytes: u64,
}

/// Filesystem content-addressed store for one world directory.
#[derive(Debug, Clone)]
pub struct CasStore {
    world_dir: PathBuf,
    limits: CasLimits,
    read_legacy_sections: bool,
}

impl CasStore {
    /// Open or create the CAS layout under `world_dir` with default limits.
    pub fn new(world_dir: impl AsRef<Path>) -> Result<Self, PersistenceError> {
        Self::with_limits(world_dir, CasLimits::default())
    }

    /// Open or create the CAS layout with explicit limits.
    pub fn with_limits(
        world_dir: impl AsRef<Path>,
        limits: CasLimits,
    ) -> Result<Self, PersistenceError> {
        let world_dir = world_dir.as_ref().to_path_buf();
        let store = Self {
            world_dir,
            limits,
            read_legacy_sections: false,
        };
        create_dir(&store.objects_dir())?;
        create_dir(&store.staging_dir())?;
        Ok(store)
    }

    /// Open an existing world directory without creating any directories or
    /// files. Used by read-only maintenance operations (fsck dry-run).
    pub fn open_existing(world_dir: impl AsRef<Path>) -> Result<Self, PersistenceError> {
        Self::open_existing_with_limits(world_dir, CasLimits::default())
    }

    /// Open an existing world directory without creating directories, with
    /// explicit CAS limits.
    pub fn open_existing_with_limits(
        world_dir: impl AsRef<Path>,
        limits: CasLimits,
    ) -> Result<Self, PersistenceError> {
        let world_dir = world_dir.as_ref().to_path_buf();
        if !world_dir.is_dir() {
            return Err(PersistenceError::InvalidRequest(format!(
                "world directory does not exist: {}",
                world_dir.display()
            )));
        }
        Ok(Self {
            world_dir,
            limits,
            read_legacy_sections: false,
        })
    }

    /// Only for the default local repository reader and its consistency scan.
    /// Explicit store limits, writes and VGS decoding remain strict.
    pub(crate) fn enable_legacy_section_reads(&mut self) {
        self.read_legacy_sections = true;
    }

    fn read_limits(&self, bytes: &[u8]) -> CasLimits {
        // Pre-ADR-0033 stores could use an enlarged object limit for one
        // whole section. Bound it by the same limit as a reassembled section.
        if self.read_legacy_sections
            && let Some(prefix) = bytes.get(..VGO_HEADER_LEN)
            && let Ok(header) = VgoHeader::decode(prefix)
            && header.schema_version == V2_SCHEMA_VERSION
            && supports_v2_section(header.kind, PAGED_SECTION_SCHEMA)
        {
            return CasLimits {
                max_raw_bytes: MAX_PAGED_SECTION_BYTES,
                ..self.limits
            };
        }
        self.limits
    }

    pub fn world_dir(&self) -> &Path {
        &self.world_dir
    }

    pub fn limits(&self) -> CasLimits {
        self.limits
    }

    pub fn objects_dir(&self) -> PathBuf {
        self.world_dir.join("objects")
    }

    pub fn staging_dir(&self) -> PathBuf {
        self.world_dir.join("staging")
    }

    /// `objects/ab/cd/<hex>.vgo` path for a digest.
    pub fn object_path(&self, digest: &Digest) -> PathBuf {
        let hex = digest.to_hex();
        self.objects_dir()
            .join(&hex[0..2])
            .join(&hex[2..4])
            .join(format!("{hex}.vgo"))
    }

    /// Store a canonical v1 payload (schema version 1 only), reusing an
    /// existing verified object.
    pub fn put_raw(
        &self,
        kind: ObjectKind,
        schema_version: u16,
        payload: &[u8],
        compression_level: i32,
    ) -> Result<PutOutcome, PersistenceError> {
        self.put_raw_with_registry(
            VersionRegistry::V1,
            kind,
            schema_version,
            payload,
            compression_level,
        )
    }

    /// Store a canonical payload using the additive v2 schema registry
    /// (``schema_version`` 1 or an explicitly defined v2 snapshot section).
    pub fn put_raw_v2(
        &self,
        kind: ObjectKind,
        schema_version: u16,
        payload: &[u8],
        compression_level: i32,
    ) -> Result<PutOutcome, PersistenceError> {
        self.put_raw_with_registry(
            VersionRegistry::V2,
            kind,
            schema_version,
            payload,
            compression_level,
        )
    }

    fn put_raw_with_registry(
        &self,
        registry: VersionRegistry,
        kind: ObjectKind,
        schema_version: u16,
        payload: &[u8],
        compression_level: i32,
    ) -> Result<PutOutcome, PersistenceError> {
        if !(MIN_ZSTD_LEVEL..=MAX_ZSTD_LEVEL).contains(&compression_level) {
            return Err(PersistenceError::InvalidRequest(format!(
                "compression level {compression_level} out of supported range {MIN_ZSTD_LEVEL}..={MAX_ZSTD_LEVEL}"
            )));
        }
        registry.check(kind, schema_version)?;
        let raw_len = u64::try_from(payload.len())
            .map_err(|_| PersistenceError::ValueOutOfRange("payload length"))?;
        if raw_len > self.limits.max_raw_bytes {
            return Err(PersistenceError::SizeLimitExceeded {
                context: "uncompressed object payload",
                actual: raw_len,
                limit: self.limits.max_raw_bytes,
            });
        }
        let digest = compute_content_digest(kind, schema_version, payload);
        let path = self.object_path(&digest);
        if path.exists() {
            let existing = self.read_object(&digest)?;
            if existing.kind != kind || existing.schema_version != schema_version {
                return Err(PersistenceError::ImmutableObjectConflict {
                    digest,
                    reason: format!(
                        "existing object has kind {} v{}, requested {} v{}",
                        existing.kind, existing.schema_version, kind, schema_version
                    ),
                });
            }
            return Ok(PutOutcome {
                digest,
                raw_bytes: existing.raw_bytes,
                stored_bytes: existing.stored_bytes,
                created: false,
            });
        }

        let mut compressor = zstd::bulk::Compressor::new(compression_level)
            .map_err(|e| PersistenceError::Compression(e.to_string()))?;
        compressor
            .set_parameter(zstd::zstd_safe::CParameter::WindowLog(
                self.limits.zstd_window_log_max,
            ))
            .map_err(|e| PersistenceError::Compression(e.to_string()))?;
        let compressed = compressor
            .compress(payload)
            .map_err(|e| PersistenceError::Compression(e.to_string()))?;
        let compressed_len = u64::try_from(compressed.len())
            .map_err(|_| PersistenceError::ValueOutOfRange("compressed length"))?;
        if compressed_len > self.limits.max_compressed_bytes {
            return Err(PersistenceError::SizeLimitExceeded {
                context: "compressed object frame",
                actual: compressed_len,
                limit: self.limits.max_compressed_bytes,
            });
        }
        let header = VgoHeader::new_v1(kind, schema_version, raw_len, compressed_len, digest);
        let bytes = encode_vgo_object(&header, &compressed, &self.limits.vgo_limits())?;

        if let Some(parent) = path.parent() {
            create_dir(parent)?;
        }
        let staging = self.staging_dir();
        create_dir(&staging)?;
        let mut tmp =
            NamedTempFile::new_in(&staging).map_err(|e| PersistenceError::io(&staging, e))?;
        tmp.write_all(&bytes)
            .map_err(|e| PersistenceError::io(tmp.path(), e))?;
        tmp.flush()
            .map_err(|e| PersistenceError::io(tmp.path(), e))?;
        tmp.as_file()
            .sync_all()
            .map_err(|e| PersistenceError::io(tmp.path(), e))?;

        match tmp.persist_noclobber(&path) {
            Ok(_) => {
                sync_parent_dir(&path);
                Ok(PutOutcome {
                    digest,
                    raw_bytes: raw_len,
                    stored_bytes: bytes.len() as u64,
                    created: true,
                })
            }
            Err(err) => {
                let kind_of_error = err.error.kind();
                if kind_of_error == std::io::ErrorKind::AlreadyExists {
                    drop(err); // drops and removes the temp file
                    let existing = self.read_object(&digest)?;
                    if existing.kind != kind || existing.schema_version != schema_version {
                        return Err(PersistenceError::ImmutableObjectConflict {
                            digest,
                            reason: format!(
                                "existing object has kind {} v{}, requested {} v{}",
                                existing.kind, existing.schema_version, kind, schema_version
                            ),
                        });
                    }
                    Ok(PutOutcome {
                        digest,
                        raw_bytes: existing.raw_bytes,
                        stored_bytes: existing.stored_bytes,
                        created: false,
                    })
                } else {
                    let tempfile::PersistError { error, file } = err;
                    let tmp_path = file.path().to_path_buf();
                    drop(file);
                    Err(PersistenceError::io(tmp_path, error))
                }
            }
        }
    }

    /// Read and fully verify an object (header, lengths, Zstd frame, digest).
    pub fn get_object(&self, digest: &Digest) -> Result<StoredObject, PersistenceError> {
        self.read_object(digest)
    }

    /// Convenience: verified canonical payload bytes for `digest`.
    pub fn get_payload(&self, digest: &Digest) -> Result<Vec<u8>, PersistenceError> {
        Ok(self.read_object(digest)?.payload)
    }

    /// Read a verified object and enforce expected kind/schema version.
    pub fn get_checked(
        &self,
        digest: &Digest,
        expected_kind: ObjectKind,
        expected_schema: u16,
    ) -> Result<StoredObject, PersistenceError> {
        let object = self.read_object(digest)?;
        if object.kind != expected_kind || object.schema_version != expected_schema {
            return Err(PersistenceError::ObjectMetadataMismatch {
                digest: *digest,
                expected_kind,
                expected_schema,
                found_kind: object.kind,
                found_schema: object.schema_version,
            });
        }
        Ok(object)
    }

    /// Quick verification helper: read and structurally validate header and
    /// framing without decompressing payload.
    pub fn inspect_header(&self, digest: &Digest) -> Result<StoredHeader, PersistenceError> {
        let bytes = self.read_file_bounded(digest)?;
        let envelope = VgoEnvelope::parse(&bytes, &self.read_limits(&bytes).vgo_limits())
            .map_err(|e| PersistenceError::corrupt(*digest, e.to_string()))?;
        let header = envelope.header();
        if header.content_digest != *digest {
            return Err(PersistenceError::corrupt(
                *digest,
                "envelope content_digest does not match its address",
            ));
        }
        Ok(StoredHeader {
            digest: *digest,
            kind: header.kind,
            schema_version: header.schema_version,
            uncompressed_length: header.uncompressed_length,
            compressed_length: header.compressed_length,
            stored_bytes: bytes.len() as u64,
        })
    }

    pub fn object_exists(&self, digest: &Digest) -> bool {
        self.object_path(digest).is_file()
    }

    /// Read raw `.vgo` envelope bytes after validating header framing and
    /// that the header digest matches its address (does not decompress).
    pub fn raw_object_bytes(&self, digest: &Digest) -> Result<Vec<u8>, PersistenceError> {
        let bytes = self.read_file_bounded(digest)?;
        let envelope = VgoEnvelope::parse(&bytes, &self.read_limits(&bytes).vgo_limits())
            .map_err(|e| PersistenceError::corrupt(*digest, e.to_string()))?;
        if envelope.header().content_digest != *digest {
            return Err(PersistenceError::corrupt(
                *digest,
                "envelope content_digest does not match its address",
            ));
        }
        Ok(bytes)
    }

    fn read_object(&self, digest: &Digest) -> Result<StoredObject, PersistenceError> {
        let bytes = self.read_file_bounded(digest)?;
        decode_vgo_bytes(&bytes, digest, &self.read_limits(&bytes))
    }

    fn read_file_bounded(&self, digest: &Digest) -> Result<Vec<u8>, PersistenceError> {
        let path = self.object_path(digest);
        let metadata = match fs::metadata(&path) {
            Ok(m) => m,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(PersistenceError::ObjectNotFound { digest: *digest });
            }
            Err(err) => return Err(PersistenceError::io(&path, err)),
        };
        let max_file = header_overhead_plus(self.limits.max_compressed_bytes);
        if metadata.len() > max_file {
            return Err(PersistenceError::SizeLimitExceeded {
                context: "stored .vgo file",
                actual: metadata.len(),
                limit: max_file,
            });
        }
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(PersistenceError::ObjectNotFound { digest: *digest });
            }
            Err(err) => return Err(PersistenceError::io(&path, err)),
        };
        if bytes.len() as u64 > max_file {
            return Err(PersistenceError::SizeLimitExceeded {
                context: "stored .vgo file",
                actual: bytes.len() as u64,
                limit: max_file,
            });
        }
        Ok(bytes)
    }
}

/// Decode and fully verify a raw `.vgo` byte buffer against an expected
/// digest and explicit limits (header, framing, bounded single-frame Zstd
/// decompression, length and content digest).
pub fn decode_vgo_bytes(
    bytes: &[u8],
    digest: &Digest,
    limits: &CasLimits,
) -> Result<StoredObject, PersistenceError> {
    let envelope = VgoEnvelope::parse(bytes, &limits.vgo_limits())
        .map_err(|e| PersistenceError::corrupt(*digest, e.to_string()))?;
    let header = *envelope.header();
    if header.content_digest != *digest {
        return Err(PersistenceError::corrupt(
            *digest,
            "envelope content_digest does not match its address",
        ));
    }
    let expected_len = usize::try_from(header.uncompressed_length)
        .map_err(|_| PersistenceError::corrupt(*digest, "uncompressed length overflows usize"))?;
    // Header validation already enforced max_raw_bytes; re-check defensively.
    if header.uncompressed_length > limits.max_raw_bytes {
        return Err(PersistenceError::corrupt(
            *digest,
            "uncompressed length exceeds configured limit",
        ));
    }
    let compressed = envelope.compressed_payload();
    let payload = decompress_single_frame(compressed, expected_len, limits.zstd_window_log_max)
        .map_err(|reason| PersistenceError::corrupt(*digest, reason))?;
    let actual = compute_content_digest(header.kind, header.schema_version, &payload);
    if actual != *digest {
        return Err(PersistenceError::corrupt(
            *digest,
            format!("content digest mismatch: recomputed {actual}"),
        ));
    }
    Ok(StoredObject {
        digest: *digest,
        kind: header.kind,
        schema_version: header.schema_version,
        raw_bytes: header.uncompressed_length,
        stored_bytes: bytes.len() as u64,
        payload,
    })
}

fn header_overhead_plus(max_compressed: u64) -> u64 {
    max_compressed.saturating_add(VGO_HEADER_LEN as u64)
}

fn decompress_single_frame(
    compressed: &[u8],
    expected_len: usize,
    window_log_max: u32,
) -> Result<Vec<u8>, String> {
    if compressed.is_empty() {
        return Err("empty compressed payload".to_owned());
    }
    let mut decoder = zstd::stream::read::Decoder::with_buffer(compressed)
        .map_err(|e| format!("zstd decoder init failed: {e}"))?;
    decoder
        .window_log_max(window_log_max)
        .map_err(|e| format!("zstd window limit rejected: {e}"))?;
    let mut decoder = decoder.single_frame();
    let limit = (expected_len as u64)
        .checked_add(1)
        .ok_or_else(|| "uncompressed length overflow".to_owned())?;
    let mut payload = Vec::new();
    {
        let mut limited = (&mut decoder).take(limit);
        limited
            .read_to_end(&mut payload)
            .map_err(|e| format!("zstd decompression failed: {e}"))?;
    }
    if payload.len() != expected_len {
        return Err(format!(
            "decompressed length {} does not match header length {expected_len}",
            payload.len()
        ));
    }
    decoder
        .finish_frame()
        .map_err(|e| format!("zstd frame did not finish cleanly: {e}"))?;
    let remaining = decoder.into_inner();
    if !remaining.is_empty() {
        return Err(format!(
            "trailing compressed bytes after Zstd frame: {}",
            remaining.len()
        ));
    }
    Ok(payload)
}

fn create_dir(path: &Path) -> Result<(), PersistenceError> {
    fs::create_dir_all(path).map_err(|e| PersistenceError::io(path, e))
}

#[cfg(unix)]
fn sync_parent_dir(path: &Path) {
    if let Some(parent) = path.parent() {
        if let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }
}

#[cfg(not(unix))]
fn sync_parent_dir(_path: &Path) {
    // Directory fsync is not exposed by std on this platform.
}
