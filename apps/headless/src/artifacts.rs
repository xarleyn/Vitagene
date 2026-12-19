//! Reproducibility artifact references and verification for headless runs.
//!
//! `--artifacts-out` writes schema `vitagene.run-artifacts` v1: BLAKE3 hashes,
//! sizes and schema versions for manifest/metrics/replay/hash-check files plus
//! an optional committed v2 checkpoint reference. `--verify-artifacts` checks
//! file hashes, re-imports replay JSONL, validates metrics, restores the v2
//! checkpoint through persistence into a `Simulation` and compares state_hash,
//! writing a machine-readable `vitagene.verify-report` on success and failure.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use vitagene_persistence::WorldRepository;
use vitagene_protocol::CheckpointId;
use vitagene_replay::{HashCheckFile, import_replay_jsonl};
use vitagene_scheduler::Simulation;

use crate::metrics::validate_metrics_json;

/// Schema identifier for the headless artifact references report.
pub const ARTIFACTS_SCHEMA: &str = "vitagene.run-artifacts";
/// Version of the artifact references report.
pub const ARTIFACTS_SCHEMA_VERSION: u32 = 1;
/// Schema identifier for a persisted checkpoint reference.
pub const CHECKPOINT_REF_SCHEMA: &str = "vitagene.checkpoint-ref";
/// Version of the checkpoint reference schema.
pub const CHECKPOINT_REF_SCHEMA_VERSION: u32 = 1;
/// Schema identifier for verification reports.
pub const VERIFY_REPORT_SCHEMA: &str = "vitagene.verify-report";
/// Version of verification reports.
pub const VERIFY_REPORT_SCHEMA_VERSION: u32 = 1;

/// File content reference (path is stored relative to the report directory
/// when the file is a sibling/descendant, otherwise as supplied).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    pub name: String,
    pub path: String,
    pub blake3: String,
    pub size_bytes: u64,
    pub schema: Option<String>,
    pub schema_version: Option<u32>,
}

/// Reference to a committed v2 checkpoint in a persistence repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointRef {
    pub schema: String,
    pub schema_version: u32,
    pub repository_path: String,
    pub world_id: String,
    pub branch_id: String,
    pub checkpoint_id: String,
    /// Expected simulation state_hash (scheduler `state_hash_hex`).
    pub state_hash: String,
    /// Manifest/snapshot descriptor state_hash (`ManifestV1.state_hash`).
    pub manifest_state_hash: String,
    pub snapshot_schema_version: u16,
    pub manifest_schema_version: u16,
    pub tick: u64,
}

/// Run identity embedded in the artifact references report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactsRun {
    pub seed: u64,
    pub ticks: u64,
    pub state_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genesis_binding_v1: Option<String>,
    pub state_hash_algorithm: String,
    pub replay_total_records: u64,
    pub replay_cursor: u64,
}

/// Canonical run-artifacts report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactsReport {
    pub schema: String,
    pub schema_version: u32,
    pub generator: String,
    pub generator_version: String,
    pub run: ArtifactsRun,
    pub manifest: Option<FileRef>,
    pub metrics: Option<FileRef>,
    pub replay: Option<FileRef>,
    pub hash_checks: Option<FileRef>,
    pub checkpoint: Option<CheckpointRef>,
    pub files: Vec<FileRef>,
    pub unavailable: BTreeMap<String, String>,
}

/// One check inside a verification report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyCheck {
    pub name: String,
    pub ok: bool,
    pub code: String,
    pub reason: Option<String>,
}

/// Machine-readable verification report (`vitagene.verify-report` v1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyReport {
    pub schema: String,
    pub schema_version: u32,
    pub target_schema: String,
    pub target_path: String,
    pub status: String,
    pub checks: Vec<VerifyCheck>,
    pub failures: Vec<String>,
    pub verified_files: u64,
    pub restored_state_hash: Option<String>,
    pub checkpoint_id: Option<String>,
}

impl VerifyReport {
    pub fn new(target_schema: &str, target_path: &str) -> Self {
        Self {
            schema: VERIFY_REPORT_SCHEMA.to_owned(),
            schema_version: VERIFY_REPORT_SCHEMA_VERSION,
            target_schema: target_schema.to_owned(),
            target_path: target_path.to_owned(),
            status: "ok".to_owned(),
            checks: Vec::new(),
            failures: Vec::new(),
            verified_files: 0,
            restored_state_hash: None,
            checkpoint_id: None,
        }
    }

    pub fn push(&mut self, name: impl Into<String>, code: &str, result: Result<(), String>) {
        match result {
            Ok(()) => self.checks.push(VerifyCheck {
                name: name.into(),
                ok: true,
                code: "ok".to_owned(),
                reason: None,
            }),
            Err(reason) => {
                self.status = "failed".to_owned();
                let name = name.into();
                if !self.failures.contains(&code.to_owned()) {
                    self.failures.push(code.to_owned());
                }
                self.checks.push(VerifyCheck {
                    name,
                    ok: false,
                    code: code.to_owned(),
                    reason: Some(reason),
                });
            }
        }
    }

    pub fn is_ok(&self) -> bool {
        self.status == "ok"
    }

    pub fn to_json_pretty(&self) -> Result<String, String> {
        let mut json = serde_json::to_string_pretty(self)
            .map_err(|error| format!("failed to serialize verify report: {error}"))?;
        json.push('\n');
        Ok(json)
    }
}

pub fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Absolute lexical path (without touching the filesystem).
fn absolute_lexical(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    }
}

/// Portable path string: relative to `base_dir` when the target lives under
/// it, otherwise the path as supplied. Keeps bundle bytes stable across
/// sibling output directories.
pub fn portable_path(target: &Path, base_dir: &Path) -> String {
    let abs_base = fs::canonicalize(base_dir).unwrap_or_else(|_| absolute_lexical(base_dir));
    let abs_target = fs::canonicalize(target).unwrap_or_else(|_| absolute_lexical(target));
    if let Ok(relative) = abs_target.strip_prefix(&abs_base) {
        return relative.to_string_lossy().replace('\\', "/");
    }
    // Fall back to comparing parent directories for not-yet-created targets.
    if let (Some(parent), Some(name)) = (target.parent(), target.file_name()) {
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        if let Ok(parent_canon) = fs::canonicalize(parent)
            && parent_canon == abs_base
        {
            return name.to_string_lossy().to_string();
        }
    }
    target.to_string_lossy().to_string()
}

/// Resolve a recorded path relative to the report/bundle directory.
pub fn resolve_recorded_path(recorded: &str, base_dir: &Path) -> PathBuf {
    let path = Path::new(recorded);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    let joined = base_dir.join(path);
    if joined.exists() {
        joined
    } else if path.exists() {
        path.to_path_buf()
    } else {
        joined
    }
}

/// Build a `FileRef` from a written file at `path`.
pub fn build_file_ref(
    name: &str,
    path: &Path,
    schema: Option<&str>,
    schema_version: Option<u32>,
    base_dir: &Path,
) -> Result<FileRef, String> {
    let bytes =
        fs::read(path).map_err(|error| format!("failed to read `{}`: {error}", path.display()))?;
    Ok(FileRef {
        name: name.to_owned(),
        path: portable_path(path, base_dir),
        blake3: blake3_hex(&bytes),
        size_bytes: bytes.len() as u64,
        schema: schema.map(str::to_owned),
        schema_version,
    })
}

impl ArtifactsReport {
    pub fn finalize_files(&mut self) {
        let mut by_name: BTreeMap<String, FileRef> = BTreeMap::new();
        for file in [
            self.manifest.as_ref(),
            self.metrics.as_ref(),
            self.replay.as_ref(),
            self.hash_checks.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            by_name.insert(file.name.clone(), file.clone());
        }
        self.files = by_name.into_values().collect();
    }

    pub fn to_json_pretty(&self) -> Result<String, String> {
        let mut json = serde_json::to_string_pretty(self)
            .map_err(|error| format!("failed to serialize artifacts report: {error}"))?;
        json.push('\n');
        Ok(json)
    }
}

/// Verify a single file reference (size, BLAKE3, and semantic schema checks).
fn verify_file_ref(
    file: &FileRef,
    base_dir: &Path,
    expected_run: Option<&ArtifactsRun>,
    report: &mut VerifyReport,
) -> Option<Vec<u8>> {
    let path = resolve_recorded_path(&file.path, base_dir);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            report.push(
                format!("file:{}", file.name),
                "file_missing",
                Err(format!("failed to read `{}`: {error}", path.display())),
            );
            return None;
        }
    };
    if bytes.len() as u64 != file.size_bytes {
        report.push(
            format!("file:{}", file.name),
            "file_size_mismatch",
            Err(format!(
                "expected {} bytes, got {}",
                file.size_bytes,
                bytes.len()
            )),
        );
    }
    let actual_hash = blake3_hex(&bytes);
    if actual_hash != file.blake3 {
        report.push(
            format!("file:{}:blake3", file.name),
            "file_hash_mismatch",
            Err(format!(
                "expected blake3 {}, got {actual_hash}",
                file.blake3
            )),
        );
        return Some(bytes);
    }
    report.push(format!("file:{}:blake3", file.name), "file_hash_ok", Ok(()));
    report.verified_files += 1;

    match (file.schema.as_deref(), file.schema_version) {
        (Some("vitagene.run-manifest"), Some(1)) => {
            let result = (|| -> Result<(), String> {
                let value: serde_json::Value = serde_json::from_slice(&bytes)
                    .map_err(|error| format!("manifest JSON parse failed: {error}"))?;
                if value["schema"] != "vitagene.run-manifest" || value["schema_version"] != 1 {
                    return Err("manifest schema/version mismatch".to_owned());
                }
                if let Some(run) = expected_run {
                    if value["genesis_binding_v1"].as_str() != run.genesis_binding_v1.as_deref() {
                        return Err(
                            "manifest genesis_binding_v1 differs from artifacts run".to_owned()
                        );
                    }
                    if value["state_hash"] != run.state_hash.as_str() {
                        return Err(format!(
                            "manifest state_hash {} differs from artifacts run {}",
                            value["state_hash"], run.state_hash
                        ));
                    }
                    if value["seed"] != run.seed || value["ticks"] != run.ticks {
                        return Err("manifest seed/ticks differ from artifacts run".to_owned());
                    }
                }
                Ok(())
            })();
            report.push("manifest:semantics", "manifest_invalid", result);
        }
        (Some("vitagene.metrics-series"), Some(1)) => {
            let result = (|| -> Result<(), String> {
                let summary = validate_metrics_json(
                    std::str::from_utf8(&bytes)
                        .map_err(|_| "metrics file is not UTF-8".to_owned())?,
                )?;
                if let Some(run) = expected_run {
                    let series: serde_json::Value = serde_json::from_slice(&bytes)
                        .map_err(|error| format!("metrics JSON parse failed: {error}"))?;
                    if series["engine"]["state_hash"] != run.state_hash.as_str() {
                        return Err(
                            "metrics engine state_hash differs from artifacts run".to_owned()
                        );
                    }
                    if series["engine"]["seed"] != run.seed
                        || series["engine"]["ticks"] != run.ticks
                    {
                        return Err(
                            "metrics engine seed/ticks differ from artifacts run".to_owned()
                        );
                    }
                    let _ = summary;
                }
                Ok(())
            })();
            report.push("metrics:semantics", "metrics_invalid", result);
        }
        (Some("vitagene.replay-journal"), Some(1)) => {
            let result = (|| -> Result<(), String> {
                let text = std::str::from_utf8(&bytes)
                    .map_err(|_| "replay JSONL is not UTF-8".to_owned())?;
                let log = import_replay_jsonl(text)
                    .map_err(|error| format!("replay JSONL import failed: {error}"))?;
                if let Some(run) = expected_run {
                    if log.genesis_binding_v1_hex() != run.genesis_binding_v1 {
                        return Err(
                            "replay genesis_binding_v1 differs from artifacts run".to_owned()
                        );
                    }
                    if log.total_records() != run.replay_total_records {
                        return Err(format!(
                            "replay record count {} differs from artifacts run {}",
                            log.total_records(),
                            run.replay_total_records
                        ));
                    }
                    if log.cursor() != run.replay_cursor {
                        return Err(format!(
                            "replay cursor {} differs from artifacts run {}",
                            log.cursor(),
                            run.replay_cursor
                        ));
                    }
                }
                Ok(())
            })();
            report.push("replay:roundtrip", "replay_roundtrip_failed", result);
        }
        (Some("vitagene.hash-checks"), Some(1)) => {
            let result = (|| -> Result<(), String> {
                let text = std::str::from_utf8(&bytes)
                    .map_err(|_| "hash-check file is not UTF-8".to_owned())?;
                let file = HashCheckFile::from_json(text)
                    .map_err(|error| format!("hash-check file parse failed: {error}"))?;
                if let Some(run) = expected_run
                    && let Some(last) = file.checks.last()
                    && last.tick > run.ticks
                {
                    return Err(format!(
                        "hash-check tick {} exceeds run ticks {}",
                        last.tick, run.ticks
                    ));
                }
                Ok(())
            })();
            report.push("hash_checks:semantics", "hash_checks_invalid", result);
        }
        _ => {}
    }
    Some(bytes)
}

/// Verify checkpoint existence, health, v2 snapshot load, Simulation restore
/// and state_hash equality. Adds checks to `report` and returns the restored
/// simulation state hash when restoration succeeded.
pub fn verify_checkpoint_ref(
    checkpoint: &CheckpointRef,
    expected_state_hash: &str,
    expected_genesis: Option<&str>,
    expected_ticks: Option<u64>,
    base_dir: &Path,
    prefix: &str,
    report: &mut VerifyReport,
) -> Option<String> {
    let repo_path = resolve_recorded_path(&checkpoint.repository_path, base_dir);
    if !repo_path.is_dir() {
        report.push(
            format!("{prefix}:repository"),
            "checkpoint_repository_missing",
            Err(format!(
                "repository `{}` is not a directory",
                repo_path.display()
            )),
        );
        return None;
    }
    let repo = match WorldRepository::open(&repo_path) {
        Ok(repo) => repo,
        Err(error) => {
            report.push(
                format!("{prefix}:open"),
                "checkpoint_repository_open_failed",
                Err(error.to_string()),
            );
            return None;
        }
    };
    let checkpoint_id = match CheckpointId::from_hex(&checkpoint.checkpoint_id) {
        Ok(id) => id,
        Err(error) => {
            report.push(
                format!("{prefix}:checkpoint_id"),
                "checkpoint_id_invalid",
                Err(error.to_string()),
            );
            return None;
        }
    };
    report.checkpoint_id = Some(checkpoint.checkpoint_id.clone());
    let health = match repo.verify_checkpoint(checkpoint_id) {
        Ok(health) => health,
        Err(error) => {
            report.push(
                format!("{prefix}:health"),
                "checkpoint_unhealthy",
                Err(error.to_string()),
            );
            return None;
        }
    };
    report.push(
        format!("{prefix}:health"),
        "checkpoint_unhealthy",
        if health.healthy {
            Ok(())
        } else {
            Err(format!("checkpoint health issues: {:?}", health.issues))
        },
    );
    let loaded = match repo.load_checkpoint_v2_detailed(checkpoint_id) {
        Ok(loaded) => loaded,
        Err(error) => {
            report.push(
                format!("{prefix}:load"),
                "checkpoint_load_failed",
                Err(error.to_string()),
            );
            return None;
        }
    };
    let snapshot = loaded.snapshot;
    let manifest_state_hash = loaded.manifest.state_hash.to_hex();
    let snapshot_hash = match snapshot.state_hash() {
        Ok(digest) => digest.to_hex(),
        Err(error) => {
            report.push(
                format!("{prefix}:snapshot_hash"),
                "state_hash_mismatch",
                Err(error.to_string()),
            );
            return None;
        }
    };
    report.push(
        format!("{prefix}:snapshot_state_hash"),
        "state_hash_mismatch",
        if snapshot_hash == manifest_state_hash
            && manifest_state_hash == checkpoint.manifest_state_hash
        {
            Ok(())
        } else {
            Err(format!(
                "snapshot state_hash {snapshot_hash} / manifest {manifest_state_hash} differs from checkpoint manifest_state_hash {}",
                checkpoint.manifest_state_hash
            ))
        },
    );
    let restored = match Simulation::from_snapshot_v2(&snapshot) {
        Ok(sim) => sim,
        Err(error) => {
            report.push(
                format!("{prefix}:restore"),
                "checkpoint_restore_failed",
                Err(error.to_string()),
            );
            return None;
        }
    };
    if let Some(expected) = expected_genesis {
        report.push(
            format!("{prefix}:genesis_binding_v1"),
            "genesis_mismatch",
            if restored.replay_log().genesis_binding_v1_hex().as_deref() == Some(expected) {
                Ok(())
            } else {
                Err("restored genesis_binding_v1 differs from run".to_owned())
            },
        );
        let check = (|| -> Result<(), String> {
            let saved_root = snapshot
                .state_root_v2()
                .map_err(|error| error.to_string())?;
            let restored_root = restored
                .state_root_v2(loaded.manifest.world_id)
                .map_err(|error| error.to_string())?;
            if saved_root.root() != restored_root.root() {
                return Err("restored state root differs from checkpoint".to_owned());
            }
            Ok(())
        })();
        report.push(
            format!("{prefix}:state_root_v2"),
            "state_root_mismatch",
            check,
        );
    }
    let restored_hash = restored.state_hash_hex();
    report.restored_state_hash = Some(restored_hash.clone());
    report.push(
        format!("{prefix}:restored_state_hash"),
        "state_hash_mismatch",
        if restored_hash == expected_state_hash && restored_hash == checkpoint.state_hash {
            Ok(())
        } else {
            Err(format!(
                "restored state_hash {restored_hash} differs from expected {expected_state_hash}"
            ))
        },
    );
    if let Some(ticks) = expected_ticks {
        report.push(
            format!("{prefix}:restored_tick"),
            "tick_mismatch",
            if restored.tick().get() == ticks && restored.tick().get() == checkpoint.tick {
                Ok(())
            } else {
                Err(format!(
                    "restored tick {} / checkpoint tick {} differs from expected {ticks}",
                    restored.tick().get(),
                    checkpoint.tick
                ))
            },
        );
    }
    Some(restored_hash)
}

/// Verify an artifacts report text; `base_dir` is the command working directory
/// or report parent used to resolve relative paths.
pub fn verify_artifacts(report_text: &str, target_path: &str, base_dir: &Path) -> VerifyReport {
    let mut report = VerifyReport::new(ARTIFACTS_SCHEMA, target_path);
    let parsed: ArtifactsReport = match serde_json::from_str(report_text) {
        Ok(parsed) => parsed,
        Err(error) => {
            report.push(
                "artifacts:parse",
                "artifacts_invalid",
                Err(format!("failed to parse artifacts report: {error}")),
            );
            return report;
        }
    };
    report.push(
        "artifacts:schema",
        "artifacts_schema_mismatch",
        if parsed.schema == ARTIFACTS_SCHEMA && parsed.schema_version == ARTIFACTS_SCHEMA_VERSION {
            Ok(())
        } else {
            Err(format!(
                "expected {ARTIFACTS_SCHEMA} v{ARTIFACTS_SCHEMA_VERSION}, got {} v{}",
                parsed.schema, parsed.schema_version
            ))
        },
    );
    // Verify every listed file (and any top-level ref missing from `files`).
    let mut seen = BTreeMap::new();
    for file in parsed.files.iter().chain(
        [
            parsed.manifest.as_ref(),
            parsed.metrics.as_ref(),
            parsed.replay.as_ref(),
            parsed.hash_checks.as_ref(),
        ]
        .into_iter()
        .flatten(),
    ) {
        seen.entry(file.name.clone())
            .or_insert_with(|| file.clone());
    }
    for file in seen.values() {
        verify_file_ref(file, base_dir, Some(&parsed.run), &mut report);
    }
    match &parsed.checkpoint {
        Some(checkpoint) => {
            if checkpoint.schema != CHECKPOINT_REF_SCHEMA
                || checkpoint.schema_version != CHECKPOINT_REF_SCHEMA_VERSION
                || checkpoint.snapshot_schema_version != 2
            {
                report.push(
                    "checkpoint:schema",
                    "checkpoint_schema_mismatch",
                    Err(format!(
                        "unexpected checkpoint ref schema {} v{} snapshot v{}",
                        checkpoint.schema,
                        checkpoint.schema_version,
                        checkpoint.snapshot_schema_version
                    )),
                );
            }
            if checkpoint.state_hash != parsed.run.state_hash {
                report.push(
                    "checkpoint:recorded_state_hash",
                    "state_hash_mismatch",
                    Err(format!(
                        "checkpoint state_hash {} differs from run state_hash {}",
                        checkpoint.state_hash, parsed.run.state_hash
                    )),
                );
            }
            verify_checkpoint_ref(
                checkpoint,
                &parsed.run.state_hash,
                parsed.run.genesis_binding_v1.as_deref(),
                Some(parsed.run.ticks),
                base_dir,
                "checkpoint",
                &mut report,
            );
        }
        None => {
            report.push(
                "checkpoint:availability",
                "checkpoint_absent",
                match parsed.unavailable.get("checkpoint") {
                    Some(reason) if !reason.trim().is_empty() => Ok(()),
                    _ => {
                        Err("artifacts report has no checkpoint reference and no reason".to_owned())
                    }
                },
            );
        }
    }
    report
}

/// Verify a manifest file body for bundle verification helper.
pub fn verify_manifest_value(
    value: &serde_json::Value,
    expected_state_hash: &str,
    expected_seed: u64,
    expected_ticks: u64,
    report: &mut VerifyReport,
    check_name: &str,
) {
    let result = (|| -> Result<(), String> {
        if value["schema"] != "vitagene.run-manifest" || value["schema_version"] != 1 {
            return Err("embedded manifest schema/version mismatch".to_owned());
        }
        if value["state_hash"] != expected_state_hash {
            return Err(format!(
                "embedded manifest state_hash {} differs from run state_hash {expected_state_hash}",
                value["state_hash"]
            ));
        }
        if value["seed"] != expected_seed || value["ticks"] != expected_ticks {
            return Err("embedded manifest seed/ticks mismatch".to_owned());
        }
        Ok(())
    })();
    report.push(check_name, "manifest_invalid", result);
}

/// Canonical JSON bytes for a `serde_json::Value` (sorted object keys, pretty,
/// trailing newline).
pub fn canonical_value_json(value: &serde_json::Value) -> Result<String, String> {
    let mut json = serde_json::to_string_pretty(value)
        .map_err(|error| format!("failed to serialize canonical JSON: {error}"))?;
    json.push('\n');
    Ok(json)
}
