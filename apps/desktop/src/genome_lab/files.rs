//! Testable local file I/O for Genome Lab documents (`.asm`) and canonical
//! VGEN genomes (`.vgen`).
//!
//! Only the desktop UI layer reads/writes user-chosen files. The IO is behind
//! [`GenomeFileIo`] so unit tests can exercise limits and failures without
//! GPUI prompts; [`StdFileIo`] is the production implementation using atomic
//! sibling-temp-file + rename writes. Imported bytes are untrusted: sizes are
//! bounded, UTF-8 is strict and VGEN decoding/round-trip checks are total.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use vitagene_genome::{Genome, MAX_GENOME_BYTES};
use vitagene_genome_lab::genome_digest_v1;

/// Maximum accepted/saved `.asm` document size (1 MiB).
pub(crate) const MAX_ASM_FILE_BYTES: usize = 1024 * 1024;
/// Maximum accepted `.vgen` file size (canonical VGEN format limit).
pub(crate) const MAX_VGEN_FILE_BYTES: usize = MAX_GENOME_BYTES;
/// Most recent document paths persisted in `UiSession`/shown in Genome Lab.
pub(crate) const MAX_RECENT_FILES: usize = 8;

/// Required extension for assembly documents.
pub(crate) const ASM_EXTENSION: &str = "asm";
/// Required extension for canonical VGEN binary genomes.
pub(crate) const VGEN_EXTENSION: &str = "vgen";

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Honest, typed file/document error. Display strings are localized through
/// [`GenomeFileError::label_key`]; [`GenomeFileError::detail`] carries bounded
/// technical detail (numbers, codec errors, paths selected by the user).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GenomeFileError {
    Io(String),
    TooLarge {
        actual_bytes: usize,
        max_bytes: usize,
    },
    InvalidUtf8 {
        valid_up_to: usize,
        total_bytes: usize,
    },
    WrongExtension {
        path: PathBuf,
        expected: &'static str,
    },
    Assembly(String),
    InvalidVgen(String),
    RoundTripMismatch,
}

impl GenomeFileError {
    pub(crate) const fn label_key(&self) -> &'static str {
        match self {
            GenomeFileError::Io(_) => "lab.file.err.io",
            GenomeFileError::TooLarge { .. } => "lab.file.err.too_large",
            GenomeFileError::InvalidUtf8 { .. } => "lab.file.err.utf8",
            GenomeFileError::WrongExtension { .. } => "lab.file.err.extension",
            GenomeFileError::Assembly(_) => "lab.file.err.assembly",
            GenomeFileError::InvalidVgen(_) => "lab.file.err.vgen",
            GenomeFileError::RoundTripMismatch => "lab.file.err.roundtrip",
        }
    }

    pub(crate) fn detail(&self) -> String {
        match self {
            GenomeFileError::Io(message) => message.clone(),
            GenomeFileError::TooLarge {
                actual_bytes,
                max_bytes,
            } => format!("{actual_bytes} / {max_bytes} bytes"),
            GenomeFileError::InvalidUtf8 {
                valid_up_to,
                total_bytes,
            } => format!("valid prefix {valid_up_to} / {total_bytes} bytes"),
            GenomeFileError::WrongExtension { path, expected } => {
                format!("*.{expected}: {}", path.display())
            }
            GenomeFileError::Assembly(message) | GenomeFileError::InvalidVgen(message) => {
                message.clone()
            }
            GenomeFileError::RoundTripMismatch => String::new(),
        }
    }
}

impl std::fmt::Display for GenomeFileError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let detail = self.detail();
        if detail.is_empty() {
            formatter.write_str(self.label_key())
        } else {
            write!(formatter, "{}: {detail}", self.label_key())
        }
    }
}

impl std::error::Error for GenomeFileError {}

/// Minimal file IO seam used by Genome Lab document workflows.
pub(crate) trait GenomeFileIo {
    fn read_bytes(&self, path: &Path, max_bytes: usize) -> Result<Vec<u8>, GenomeFileError>;
    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> Result<(), GenomeFileError>;
}

/// Production filesystem IO backed by `std::fs`.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct StdFileIo;

impl GenomeFileIo for StdFileIo {
    fn read_bytes(&self, path: &Path, max_bytes: usize) -> Result<Vec<u8>, GenomeFileError> {
        let file = fs::File::open(path).map_err(|error| GenomeFileError::Io(error.to_string()))?;
        if let Ok(metadata) = file.metadata()
            && metadata.len() > max_bytes as u64
        {
            return Err(GenomeFileError::TooLarge {
                actual_bytes: usize::try_from(metadata.len()).unwrap_or(usize::MAX),
                max_bytes,
            });
        }
        let mut bytes = Vec::new();
        file.take(max_bytes as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| GenomeFileError::Io(error.to_string()))?;
        if bytes.len() > max_bytes {
            return Err(GenomeFileError::TooLarge {
                actual_bytes: bytes.len(),
                max_bytes,
            });
        }
        Ok(bytes)
    }

    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> Result<(), GenomeFileError> {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("genome.asm");
        let unique = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path = parent.join(format!(
            ".{file_name}.tmp.{}.{}",
            std::process::id(),
            unique
        ));
        let mut created_temp = false;
        let result = (|| -> Result<(), GenomeFileError> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp_path)
                .map_err(|error| GenomeFileError::Io(error.to_string()))?;
            created_temp = true;
            file.write_all(bytes)
                .map_err(|error| GenomeFileError::Io(error.to_string()))?;
            file.flush()
                .map_err(|error| GenomeFileError::Io(error.to_string()))?;
            file.sync_all()
                .map_err(|error| GenomeFileError::Io(error.to_string()))?;
            drop(file);
            fs::rename(&temp_path, path).map_err(|error| GenomeFileError::Io(error.to_string()))
        })();
        if result.is_err() && created_temp {
            let _ = fs::remove_file(&temp_path);
        }
        result
    }
}

fn has_extension(path: &Path, expected: &str) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case(expected))
}

/// Validates that `path` already has the expected extension (case-insensitive).
pub(crate) fn require_extension(
    path: &Path,
    expected: &'static str,
) -> Result<(), GenomeFileError> {
    if has_extension(path, expected) {
        Ok(())
    } else {
        Err(GenomeFileError::WrongExtension {
            path: path.to_path_buf(),
            expected,
        })
    }
}

/// Adds the expected extension when the path has none; rejects a different
/// explicit extension instead of silently overwriting it with another type.
pub(crate) fn ensure_extension(
    path: &Path,
    expected: &'static str,
) -> Result<PathBuf, GenomeFileError> {
    match path.extension().and_then(|extension| extension.to_str()) {
        None => {
            let mut value = path.as_os_str().to_os_string();
            value.push(".");
            value.push(expected);
            Ok(PathBuf::from(value))
        }
        Some(extension) if extension.eq_ignore_ascii_case(expected) => Ok(path.to_path_buf()),
        Some(_) => Err(GenomeFileError::WrongExtension {
            path: path.to_path_buf(),
            expected,
        }),
    }
}

/// Reads and strictly UTF-8 decodes an `.asm` file with the size limit.
pub(crate) fn read_asm_file(io: &dyn GenomeFileIo, path: &Path) -> Result<String, GenomeFileError> {
    require_extension(path, ASM_EXTENSION)?;
    let bytes = io.read_bytes(path, MAX_ASM_FILE_BYTES)?;
    let total_bytes = bytes.len();
    String::from_utf8(bytes).map_err(|error| GenomeFileError::InvalidUtf8 {
        valid_up_to: error.utf8_error().valid_up_to(),
        total_bytes,
    })
}

/// Atomically writes an `.asm` source (normalizing a missing extension to
/// `.asm`) and returns the actual written path.
pub(crate) fn write_asm_file(
    io: &dyn GenomeFileIo,
    path: &Path,
    source: &str,
) -> Result<PathBuf, GenomeFileError> {
    let path = ensure_extension(path, ASM_EXTENSION)?;
    if source.len() > MAX_ASM_FILE_BYTES {
        return Err(GenomeFileError::TooLarge {
            actual_bytes: source.len(),
            max_bytes: MAX_ASM_FILE_BYTES,
        });
    }
    io.write_atomic(&path, source.as_bytes())?;
    Ok(path)
}

/// Validated canonical VGEN import result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportedVgen {
    pub source: String,
    pub bytes: Vec<u8>,
    pub digest: [u8; 32],
}

/// Result of a canonical VGEN export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExportedVgen {
    pub path: PathBuf,
    pub bytes_len: usize,
    pub digest: [u8; 32],
}

/// Pure VGEN export: assembles valid `.asm` into canonical bytes/digest.
pub(crate) fn assemble_vgen_bytes(source: &str) -> Result<(Vec<u8>, [u8; 32]), GenomeFileError> {
    let bytes = vitagene_genome::assemble_to_bytes(source)
        .map_err(|error| GenomeFileError::Assembly(error.to_string()))?;
    if bytes.len() > MAX_VGEN_FILE_BYTES {
        return Err(GenomeFileError::TooLarge {
            actual_bytes: bytes.len(),
            max_bytes: MAX_VGEN_FILE_BYTES,
        });
    }
    let digest = genome_digest_v1(&bytes);
    Ok((bytes, digest))
}

/// Reads/validates an `.vgen` file, disassembles it and proves the canonical
/// round-trip `assemble(disassemble(bytes)) == bytes`.
pub(crate) fn import_vgen_file(
    io: &dyn GenomeFileIo,
    path: &Path,
) -> Result<ImportedVgen, GenomeFileError> {
    require_extension(path, VGEN_EXTENSION)?;
    let bytes = io.read_bytes(path, MAX_VGEN_FILE_BYTES)?;
    let genome = Genome::decode(&bytes)
        .map_err(|error| GenomeFileError::InvalidVgen(format!("decode: {error}")))?;
    genome
        .validate()
        .map_err(|error| GenomeFileError::InvalidVgen(format!("validate: {error}")))?;
    let canonical = genome
        .encode()
        .map_err(|error| GenomeFileError::InvalidVgen(format!("encode: {error}")))?;
    if canonical != bytes {
        return Err(GenomeFileError::RoundTripMismatch);
    }
    let source = vitagene_genome::disassemble(&genome);
    let reassembled = vitagene_genome::assemble_to_bytes(&source)
        .map_err(|error| GenomeFileError::InvalidVgen(format!("reassembly: {error}")))?;
    if reassembled != bytes {
        return Err(GenomeFileError::RoundTripMismatch);
    }
    let digest = genome_digest_v1(&bytes);
    Ok(ImportedVgen {
        source,
        bytes,
        digest,
    })
}

/// Assembles an `.asm` source and atomically writes canonical VGEN bytes.
/// Nothing is written when the assembly is invalid.
pub(crate) fn write_vgen_file(
    io: &dyn GenomeFileIo,
    path: &Path,
    source: &str,
) -> Result<ExportedVgen, GenomeFileError> {
    let path = ensure_extension(path, VGEN_EXTENSION)?;
    let (bytes, digest) = assemble_vgen_bytes(source)?;
    io.write_atomic(&path, &bytes)?;
    Ok(ExportedVgen {
        path,
        bytes_len: bytes.len(),
        digest,
    })
}

/// Inserts a path at the front of the bounded recent list (deduplicated).
/// Paths with control characters or non-UTF-8 content are rejected.
pub(crate) fn push_recent_file(recent: &mut Vec<PathBuf>, path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    if text.is_empty() || text.chars().any(char::is_control) {
        return false;
    }
    recent.retain(|existing| existing != path);
    recent.insert(0, path.to_path_buf());
    if recent.len() > MAX_RECENT_FILES {
        recent.truncate(MAX_RECENT_FILES);
    }
    true
}

/// Display file name of a path (lossy, without localization).
pub(crate) fn file_name_lossy(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}
