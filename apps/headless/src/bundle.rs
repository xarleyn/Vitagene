//! Experiment bundle v1 (`vitagene.experiment-bundle` v1).
//!
//! Combines the canonical run manifest (embedded, runtime-free), run identity
//! (seed/state_hash), scenario/config schema versions and config summary,
//! genome digests, journal summary and optional replay/hash-check/metrics/
//! artifact/checkpoint references, aggregate summaries, and pre-registration/
//! device-info document metadata. Encoding is canonical deterministic pretty
//! JSON (sorted JSON-object keys inside `serde_json::Value` fields, fixed
//! struct field order, trailing newline); `bundle_id` is the BLAKE3 digest of
//! the canonical bundle body with an empty `bundle_id`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use vitagene_replay::{HashCheckFile, import_replay_jsonl};

use crate::artifacts::{
    CheckpointRef, FileRef, VERIFY_REPORT_SCHEMA, VERIFY_REPORT_SCHEMA_VERSION, VerifyReport,
    blake3_hex, build_file_ref, canonical_value_json, resolve_recorded_path, verify_artifacts,
    verify_checkpoint_ref, verify_manifest_value,
};
use crate::metrics::validate_metrics_json;

/// Schema identifier for experiment bundles.
pub const EXPERIMENT_BUNDLE_SCHEMA: &str = "vitagene.experiment-bundle";
/// Version of the experiment bundle schema.
pub const EXPERIMENT_BUNDLE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleRun {
    pub seed: u64,
    pub ticks: u64,
    pub state_hash: String,
    pub state_hash_algorithm: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleManifest {
    pub schema: String,
    pub schema_version: u32,
    pub canonical_blake3: String,
    pub canonical_size_bytes: u64,
    pub file: Option<FileRef>,
    pub file_reason: Option<String>,
    pub embedded: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleScenario {
    pub schema: String,
    pub schema_version: u32,
    pub name: String,
    pub path: Option<String>,
    pub description: Option<String>,
    pub source_blake3: Option<String>,
    pub source_size_bytes: Option<u64>,
    pub source_unavailable_reason: Option<String>,
    pub seeds_planned: Vec<u64>,
    pub summary_every: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleConfig {
    pub schema: String,
    pub schema_version: u32,
    pub ruleset_version: u32,
    pub world_id: String,
    pub protocol_schema_version: u16,
    pub snapshot_schema_version: u16,
    pub world: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleGenome {
    pub role: String,
    pub path: String,
    pub source_blake3: String,
    pub canonical_blake3: String,
    pub instructions: u64,
    pub genes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleJournalSummary {
    pub total_records: u64,
    pub sealed_segments: u64,
    pub active_records: u64,
    pub sealed_bytes: u64,
    pub active_bytes: u64,
    pub cursor: u64,
    pub next_seq: u64,
    pub first_seq: Option<u64>,
    pub last_seq: Option<u64>,
    pub first_tick: Option<u64>,
    pub last_tick: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleReplay {
    pub summary: BundleJournalSummary,
    pub file: Option<FileRef>,
    pub file_status: String,
    pub file_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleHashChecks {
    pub status: String,
    pub schema: Option<String>,
    pub schema_version: Option<u32>,
    pub interval_ticks: Option<u64>,
    pub check_count: Option<u64>,
    pub file: Option<FileRef>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleMetrics {
    pub status: String,
    pub schema: Option<String>,
    pub schema_version: Option<u32>,
    pub sample_count: Option<u64>,
    pub sample_interval_ticks: Option<u64>,
    pub last_sample: Option<Value>,
    pub file: Option<FileRef>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleAggregates {
    pub final_summary: Value,
    pub audit: Value,
    pub counters: Value,
    pub metrics_last_sample: Option<Value>,
    pub unavailable: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleOptionalFile {
    pub status: String,
    pub file: Option<FileRef>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleCheckpoint {
    pub status: String,
    pub reference: Option<CheckpointRef>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleDocument {
    pub status: String,
    pub path: Option<String>,
    pub blake3: Option<String>,
    pub size_bytes: Option<u64>,
    pub schema_version: Option<u32>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentBundle {
    pub schema: String,
    pub schema_version: u32,
    pub bundle_id: String,
    pub run: BundleRun,
    pub manifest: BundleManifest,
    pub scenario: BundleScenario,
    pub config: BundleConfig,
    pub genomes: Vec<BundleGenome>,
    pub journal: BundleReplay,
    pub hash_checks: BundleHashChecks,
    pub metrics: BundleMetrics,
    pub aggregates: BundleAggregates,
    pub checkpoint: BundleCheckpoint,
    pub artifacts: BundleOptionalFile,
    pub pre_registration: BundleDocument,
    pub device_info: BundleDocument,
    pub unavailable: BTreeMap<String, String>,
}

/// Inputs for building one experiment bundle. `base_dir` is the directory of
/// the bundle file (all recorded paths are portable relative to it when
/// possible).
pub struct BundleInputs {
    pub run: BundleRun,
    pub manifest_manifest: Value,
    pub manifest_file: Option<PathBuf>,
    pub ruleset_version: u32,
    pub world_id: String,
    pub protocol_schema_version: u16,
    pub scenario_name: String,
    pub scenario_path: Option<String>,
    pub scenario_description: Option<String>,
    pub scenario_source: Option<(PathBuf, String, u64)>,
    pub seeds_planned: Vec<u64>,
    pub summary_every: u64,
    pub genomes: Vec<BundleGenome>,
    pub journal: BundleJournalSummary,
    pub replay_file: Option<PathBuf>,
    pub hash_checks_file: Option<PathBuf>,
    pub metrics_file: Option<PathBuf>,
    pub metrics_sample_count: Option<u64>,
    pub metrics_sample_interval_ticks: Option<u64>,
    pub metrics_last_sample: Option<Value>,
    pub final_summary: Value,
    pub audit: Value,
    pub counters: Value,
    pub checkpoint: Option<CheckpointRef>,
    pub artifacts_report_file: Option<PathBuf>,
    pub pre_registration_file: Option<PathBuf>,
    pub device_info_file: Option<PathBuf>,
    pub base_dir: PathBuf,
}

fn optional_document(
    path: Option<&Path>,
    base_dir: &Path,
    flag: &str,
) -> Result<BundleDocument, String> {
    let Some(path) = path else {
        return Ok(BundleDocument {
            status: "Unavailable".to_owned(),
            path: None,
            blake3: None,
            size_bytes: None,
            schema_version: None,
            reason: Some(format!("Unavailable: {flag} not supplied")),
        });
    };
    let bytes =
        fs::read(path).map_err(|error| format!("failed to read `{}`: {error}", path.display()))?;
    let schema_version = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|value| value.get("schema_version").and_then(Value::as_u64))
        .and_then(|value| u32::try_from(value).ok());
    Ok(BundleDocument {
        status: "Provided".to_owned(),
        path: Some(crate::artifacts::portable_path(path, base_dir)),
        blake3: Some(blake3_hex(&bytes)),
        size_bytes: Some(bytes.len() as u64),
        schema_version,
        reason: None,
    })
}

/// Canonical body bytes with `bundle_id` cleared (used for `bundle_id`).
pub fn canonical_bundle_body(bundle: &ExperimentBundle) -> Result<String, String> {
    let mut body = bundle.clone();
    body.bundle_id.clear();
    let mut json = serde_json::to_string_pretty(&body)
        .map_err(|error| format!("failed to serialize bundle body: {error}"))?;
    json.push('\n');
    Ok(json)
}

/// Build the experiment bundle and compute its canonical `bundle_id`.
pub fn build_experiment_bundle(mut inputs: BundleInputs) -> Result<ExperimentBundle, String> {
    let manifest_json = canonical_value_json(&inputs.manifest_manifest)?;
    let manifest_hash = blake3_hex(manifest_json.as_bytes());
    let manifest_size = manifest_json.len() as u64;
    let manifest_file = match &inputs.manifest_file {
        Some(path) => Some(build_file_ref(
            "manifest",
            path,
            Some("vitagene.run-manifest"),
            Some(1),
            &inputs.base_dir,
        )?),
        None => None,
    };
    let scenario = BundleScenario {
        schema: "vitagene.scenario".to_owned(),
        schema_version: 1,
        name: inputs.scenario_name,
        path: inputs.scenario_path,
        description: inputs.scenario_description,
        source_blake3: inputs
            .scenario_source
            .as_ref()
            .map(|(_, hash, _)| hash.clone()),
        source_size_bytes: inputs.scenario_source.as_ref().map(|(_, _, size)| *size),
        source_unavailable_reason: if inputs.scenario_source.is_some() {
            None
        } else {
            Some("Unavailable: no scenario JSON file supplied (default SimConfig)".to_owned())
        },
        seeds_planned: inputs.seeds_planned,
        summary_every: inputs.summary_every,
    };
    let world_value = inputs.manifest_manifest["world"].clone();
    let config = BundleConfig {
        schema: "vitagene.world-config-summary".to_owned(),
        schema_version: 1,
        ruleset_version: inputs.ruleset_version,
        world_id: inputs.world_id,
        protocol_schema_version: inputs.protocol_schema_version,
        snapshot_schema_version: 2,
        world: world_value,
    };

    let replay_file = match &inputs.replay_file {
        Some(path) => Some(build_file_ref(
            "replay",
            path,
            Some("vitagene.replay-journal"),
            Some(1),
            &inputs.base_dir,
        )?),
        None => None,
    };
    let journal = BundleReplay {
        summary: inputs.journal,
        file: replay_file,
        file_status: if inputs.replay_file.is_some() {
            "Present".to_owned()
        } else {
            "Unavailable".to_owned()
        },
        file_reason: if inputs.replay_file.is_some() {
            None
        } else {
            Some("Unavailable: --replay-out not supplied".to_owned())
        },
    };

    let hash_checks = match &inputs.hash_checks_file {
        Some(path) => {
            let text = fs::read_to_string(path).map_err(|error| {
                format!("failed to read hash checks `{}`: {error}", path.display())
            })?;
            let parsed = HashCheckFile::from_json(&text).map_err(|error| {
                format!("failed to parse hash checks `{}`: {error}", path.display())
            })?;
            BundleHashChecks {
                status: "Present".to_owned(),
                schema: Some("vitagene.hash-checks".to_owned()),
                schema_version: Some(1),
                interval_ticks: Some(parsed.interval_ticks),
                check_count: Some(parsed.checks.len() as u64),
                file: Some(build_file_ref(
                    "hash_checks",
                    path,
                    Some("vitagene.hash-checks"),
                    Some(1),
                    &inputs.base_dir,
                )?),
                reason: None,
            }
        }
        None => BundleHashChecks {
            status: "Unavailable".to_owned(),
            schema: None,
            schema_version: None,
            interval_ticks: None,
            check_count: None,
            file: None,
            reason: Some("Unavailable: --hash-checks not supplied".to_owned()),
        },
    };

    let metrics = match &inputs.metrics_file {
        Some(path) => BundleMetrics {
            status: "Present".to_owned(),
            schema: Some("vitagene.metrics-series".to_owned()),
            schema_version: Some(1),
            sample_count: inputs.metrics_sample_count,
            sample_interval_ticks: inputs.metrics_sample_interval_ticks,
            last_sample: inputs.metrics_last_sample.clone(),
            file: Some(build_file_ref(
                "metrics",
                path,
                Some("vitagene.metrics-series"),
                Some(1),
                &inputs.base_dir,
            )?),
            reason: None,
        },
        None => BundleMetrics {
            status: "Unavailable".to_owned(),
            schema: None,
            schema_version: None,
            sample_count: None,
            sample_interval_ticks: None,
            last_sample: None,
            file: None,
            reason: Some("Unavailable: --metrics-out not supplied".to_owned()),
        },
    };
    let metrics_last = inputs.metrics_last_sample.take();

    let mut unavailable = BTreeMap::new();
    unavailable.insert(
        "cas_research_artifacts".to_owned(),
        "Unavailable: headless CLI does not publish this bundle into the persistence research artifact store"
            .to_owned(),
    );
    unavailable.insert(
        "statistical_aggregates".to_owned(),
        "Unavailable: single-run bundle carries raw summaries only; multi-seed CI/effect tests are outside headless"
            .to_owned(),
    );
    let aggregates = BundleAggregates {
        final_summary: inputs.final_summary,
        audit: inputs.audit,
        counters: inputs.counters,
        metrics_last_sample: metrics_last,
        unavailable,
    };

    let checkpoint = match inputs.checkpoint {
        Some(reference) => BundleCheckpoint {
            status: "Present".to_owned(),
            reference: Some(reference),
            reason: None,
        },
        None => BundleCheckpoint {
            status: "Unavailable".to_owned(),
            reference: None,
            reason: Some("Unavailable: --checkpoint-out not supplied".to_owned()),
        },
    };

    let artifacts = match &inputs.artifacts_report_file {
        Some(path) => BundleOptionalFile {
            status: "Present".to_owned(),
            file: Some(build_file_ref(
                "artifacts",
                path,
                Some("vitagene.run-artifacts"),
                Some(1),
                &inputs.base_dir,
            )?),
            reason: None,
        },
        None => BundleOptionalFile {
            status: "Unavailable".to_owned(),
            file: None,
            reason: Some("Unavailable: --artifacts-out not supplied".to_owned()),
        },
    };
    let pre_registration = optional_document(
        inputs.pre_registration_file.as_deref(),
        &inputs.base_dir,
        "--pre-registration",
    )?;
    let device_info = optional_document(
        inputs.device_info_file.as_deref(),
        &inputs.base_dir,
        "--device-info",
    )?;

    let mut bundle = ExperimentBundle {
        schema: EXPERIMENT_BUNDLE_SCHEMA.to_owned(),
        schema_version: EXPERIMENT_BUNDLE_SCHEMA_VERSION,
        bundle_id: String::new(),
        run: inputs.run,
        manifest: BundleManifest {
            schema: "vitagene.run-manifest".to_owned(),
            schema_version: 1,
            canonical_blake3: manifest_hash,
            canonical_size_bytes: manifest_size,
            file: manifest_file,
            file_reason: if inputs.manifest_file.is_some() {
                None
            } else {
                Some("Unavailable: no manifest file written".to_owned())
            },
            embedded: inputs.manifest_manifest,
        },
        scenario,
        config,
        genomes: inputs.genomes,
        journal,
        hash_checks,
        metrics,
        aggregates,
        checkpoint,
        artifacts,
        pre_registration,
        device_info,
        unavailable: {
            let mut map = BTreeMap::new();
            map.insert(
                "experiment_execution".to_owned(),
                "Unavailable: bundle is a reproducibility record, not proof of a confirmed experiment"
                    .to_owned(),
            );
            map
        },
    };
    let body = canonical_bundle_body(&bundle)?;
    bundle.bundle_id = blake3_hex(body.as_bytes());
    Ok(bundle)
}

/// Canonical deterministic bundle bytes (pretty JSON + trailing newline).
pub fn bundle_to_json(bundle: &ExperimentBundle) -> Result<String, String> {
    let mut json = serde_json::to_string_pretty(bundle)
        .map_err(|error| format!("failed to serialize experiment bundle: {error}"))?;
    json.push('\n');
    Ok(json)
}

fn verify_document(
    name: &str,
    document: &BundleDocument,
    base_dir: &Path,
    report: &mut VerifyReport,
) {
    if document.status == "Unavailable" {
        report.push(
            format!("{name}:availability"),
            "document_unavailable_reason_missing",
            match &document.reason {
                Some(reason) if !reason.trim().is_empty() => Ok(()),
                _ => Err("Unavailable document without reason".to_owned()),
            },
        );
        return;
    }
    if document.status != "Provided" {
        report.push(
            format!("{name}:status"),
            "document_status_invalid",
            Err(format!("unknown document status {:?}", document.status)),
        );
        return;
    }
    let Some(path_text) = &document.path else {
        report.push(
            format!("{name}:path"),
            "document_invalid",
            Err("Provided document has no path".to_owned()),
        );
        return;
    };
    let Some(expected_hash) = &document.blake3 else {
        report.push(
            format!("{name}:hash"),
            "document_invalid",
            Err("Provided document has no blake3".to_owned()),
        );
        return;
    };
    let Some(expected_size) = document.size_bytes else {
        report.push(
            format!("{name}:size"),
            "document_invalid",
            Err("Provided document has no size_bytes".to_owned()),
        );
        return;
    };
    let path = resolve_recorded_path(path_text, base_dir);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            report.push(
                format!("{name}:file"),
                "file_missing",
                Err(format!("failed to read `{}`: {error}", path.display())),
            );
            return;
        }
    };
    let actual_hash = blake3_hex(&bytes);
    report.push(
        format!("{name}:file"),
        "file_hash_mismatch",
        if bytes.len() as u64 == expected_size && &actual_hash == expected_hash {
            Ok(())
        } else {
            Err(format!(
                "document hash/size mismatch: expected {expected_hash}/{} bytes, got {actual_hash}/{} bytes",
                expected_size,
                bytes.len()
            ))
        },
    );
    report.verified_files += 1;
}

fn verify_file_ref_semantic(
    name: &str,
    file: &FileRef,
    expected_schema: &str,
    expected_version: u32,
    base_dir: &Path,
    report: &mut VerifyReport,
) -> Option<Vec<u8>> {
    report.push(
        format!("{name}:schema"),
        "file_schema_mismatch",
        if file.schema.as_deref() == Some(expected_schema)
            && file.schema_version == Some(expected_version)
        {
            Ok(())
        } else {
            Err(format!(
                "expected {expected_schema} v{expected_version}, got {:?} v{:?}",
                file.schema, file.schema_version
            ))
        },
    );
    let path = resolve_recorded_path(&file.path, base_dir);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            report.push(
                format!("{name}:file"),
                "file_missing",
                Err(format!("failed to read `{}`: {error}", path.display())),
            );
            return None;
        }
    };
    let actual_hash = blake3_hex(&bytes);
    report.push(
        format!("{name}:file"),
        "file_hash_mismatch",
        if bytes.len() as u64 == file.size_bytes && actual_hash == file.blake3 {
            Ok(())
        } else {
            Err(format!(
                "file hash/size mismatch: expected {}/{} bytes, got {actual_hash}/{} bytes",
                file.blake3,
                file.size_bytes,
                bytes.len()
            ))
        },
    );
    if bytes.len() as u64 == file.size_bytes && actual_hash == file.blake3 {
        report.verified_files += 1;
    }
    Some(bytes)
}

/// Verify an experiment bundle text. `base_dir` resolves relative file paths
/// (call with the bundle's parent directory).
pub fn verify_experiment_bundle(
    bundle_text: &str,
    target_path: &str,
    base_dir: &Path,
) -> VerifyReport {
    let mut report = VerifyReport::new(EXPERIMENT_BUNDLE_SCHEMA, target_path);
    report.schema = VERIFY_REPORT_SCHEMA.to_owned();
    report.schema_version = VERIFY_REPORT_SCHEMA_VERSION;
    let bundle: ExperimentBundle = match serde_json::from_str(bundle_text) {
        Ok(bundle) => bundle,
        Err(error) => {
            report.push(
                "bundle:parse",
                "bundle_invalid",
                Err(format!("failed to parse experiment bundle: {error}")),
            );
            return report;
        }
    };
    report.push(
        "bundle:schema",
        "bundle_schema_mismatch",
        if bundle.schema == EXPERIMENT_BUNDLE_SCHEMA
            && bundle.schema_version == EXPERIMENT_BUNDLE_SCHEMA_VERSION
        {
            Ok(())
        } else {
            Err(format!(
                "expected {EXPERIMENT_BUNDLE_SCHEMA} v{EXPERIMENT_BUNDLE_SCHEMA_VERSION}, got {} v{}",
                bundle.schema, bundle.schema_version
            ))
        },
    );
    match canonical_bundle_body(&bundle) {
        Ok(body) => {
            let expected = blake3_hex(body.as_bytes());
            report.push(
                "bundle:bundle_id",
                "bundle_id_mismatch",
                if expected == bundle.bundle_id {
                    Ok(())
                } else {
                    Err(format!(
                        "bundle_id {} does not match canonical body blake3 {expected}",
                        bundle.bundle_id
                    ))
                },
            );
        }
        Err(error) => report.push("bundle:bundle_id", "bundle_id_mismatch", Err(error)),
    }

    // Embedded canonical manifest.
    match canonical_value_json(&bundle.manifest.embedded) {
        Ok(canonical) => {
            let actual_hash = blake3_hex(canonical.as_bytes());
            report.push(
                "manifest:embedded_blake3",
                "manifest_invalid",
                if actual_hash == bundle.manifest.canonical_blake3
                    && canonical.len() as u64 == bundle.manifest.canonical_size_bytes
                {
                    Ok(())
                } else {
                    Err(format!(
                        "embedded manifest expected {}/{} bytes, got {actual_hash}/{} bytes",
                        bundle.manifest.canonical_blake3,
                        bundle.manifest.canonical_size_bytes,
                        canonical.len()
                    ))
                },
            );
        }
        Err(error) => report.push("manifest:embedded_blake3", "manifest_invalid", Err(error)),
    }
    verify_manifest_value(
        &bundle.manifest.embedded,
        &bundle.run.state_hash,
        bundle.run.seed,
        bundle.run.ticks,
        &mut report,
        "manifest:embedded_semantics",
    );
    match &bundle.manifest.file {
        Some(file) => {
            if let Some(bytes) = verify_file_ref_semantic(
                "manifest",
                file,
                "vitagene.run-manifest",
                1,
                base_dir,
                &mut report,
            ) && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
            {
                verify_manifest_value(
                    &value,
                    &bundle.run.state_hash,
                    bundle.run.seed,
                    bundle.run.ticks,
                    &mut report,
                    "manifest:file_semantics",
                );
            }
        }
        None => report.push(
            "manifest:file",
            "manifest_file_reason_missing",
            match &bundle.manifest.file_reason {
                Some(reason) if !reason.trim().is_empty() => Ok(()),
                _ => Err("manifest file absent without reason".to_owned()),
            },
        ),
    }

    // Scenario/config/genomes.
    report.push(
        "scenario:schema",
        "scenario_schema_mismatch",
        if bundle.scenario.schema == "vitagene.scenario" && bundle.scenario.schema_version == 1 {
            Ok(())
        } else {
            Err(format!(
                "unexpected scenario schema {} v{}",
                bundle.scenario.schema, bundle.scenario.schema_version
            ))
        },
    );
    match (&bundle.scenario.path, &bundle.scenario.source_blake3) {
        (Some(path), Some(expected_hash)) => {
            let resolved = resolve_recorded_path(path, base_dir);
            match fs::read(&resolved) {
                Ok(bytes) => {
                    let actual = blake3_hex(&bytes);
                    report.push(
                        "scenario:source",
                        "scenario_source_mismatch",
                        if &actual == expected_hash
                            && bundle.scenario.source_size_bytes == Some(bytes.len() as u64)
                        {
                            Ok(())
                        } else {
                            Err(format!(
                                "scenario source mismatch: expected {expected_hash}, got {actual}"
                            ))
                        },
                    );
                    report.verified_files += 1;
                }
                Err(error) => report.push(
                    "scenario:source",
                    "file_missing",
                    Err(format!("failed to read `{}`: {error}", resolved.display())),
                ),
            }
        }
        (None, None) => report.push(
            "scenario:source",
            "scenario_unavailable_reason_missing",
            match &bundle.scenario.source_unavailable_reason {
                Some(reason) if !reason.trim().is_empty() => Ok(()),
                _ => Err("default scenario without source reason".to_owned()),
            },
        ),
        _ => report.push(
            "scenario:source",
            "scenario_source_mismatch",
            Err("scenario path/source hash presence mismatch".to_owned()),
        ),
    }
    report.push(
        "config:schema",
        "config_schema_mismatch",
        if bundle.config.schema == "vitagene.world-config-summary"
            && bundle.config.schema_version == 1
            && bundle.config.snapshot_schema_version == 2
        {
            Ok(())
        } else {
            Err(format!(
                "unexpected config schema {} v{} snapshot v{}",
                bundle.config.schema,
                bundle.config.schema_version,
                bundle.config.snapshot_schema_version
            ))
        },
    );
    let genome_matches_manifest = bundle.manifest.embedded["genomes"]
        .as_array()
        .map(|entries| {
            entries.len() == bundle.genomes.len()
                && entries.iter().zip(&bundle.genomes).all(|(entry, genome)| {
                    entry["source_blake3"] == genome.source_blake3.as_str()
                        && entry["canonical_blake3"] == genome.canonical_blake3.as_str()
                        && entry["path"] == genome.path.as_str()
                })
        })
        .unwrap_or(false);
    report.push(
        "genomes:digests",
        "genome_digest_mismatch",
        if genome_matches_manifest {
            Ok(())
        } else {
            Err("bundle genome digests differ from embedded manifest genomes".to_owned())
        },
    );

    // Journal summary + optional replay file.
    match &bundle.journal.file {
        Some(file) => {
            if let Some(bytes) = verify_file_ref_semantic(
                "replay",
                file,
                "vitagene.replay-journal",
                1,
                base_dir,
                &mut report,
            ) {
                let result = (|| -> Result<(), String> {
                    let text = std::str::from_utf8(&bytes)
                        .map_err(|_| "replay JSONL is not UTF-8".to_owned())?;
                    let log = import_replay_jsonl(text)
                        .map_err(|error| format!("replay import failed: {error}"))?;
                    if log.total_records() != bundle.journal.summary.total_records {
                        return Err(format!(
                            "replay records {} differ from journal summary {}",
                            log.total_records(),
                            bundle.journal.summary.total_records
                        ));
                    }
                    if log.cursor() != bundle.journal.summary.cursor {
                        return Err(format!(
                            "replay cursor {} differs from journal summary {}",
                            log.cursor(),
                            bundle.journal.summary.cursor
                        ));
                    }
                    if log.sealed_segment_count() as u64 != bundle.journal.summary.sealed_segments {
                        return Err("replay sealed segment count mismatch".to_owned());
                    }
                    Ok(())
                })();
                report.push("replay:roundtrip", "replay_roundtrip_failed", result);
            }
        }
        None => report.push(
            "replay:file",
            "replay_file_reason_missing",
            match &bundle.journal.file_reason {
                Some(reason) if !reason.trim().is_empty() => Ok(()),
                _ => Err("replay file absent without reason".to_owned()),
            },
        ),
    }

    // Hash checks.
    if bundle.hash_checks.status == "Present" {
        if let Some(file) = &bundle.hash_checks.file {
            if let Some(bytes) = verify_file_ref_semantic(
                "hash_checks",
                file,
                "vitagene.hash-checks",
                1,
                base_dir,
                &mut report,
            ) {
                let result = (|| -> Result<(), String> {
                    let text = std::str::from_utf8(&bytes)
                        .map_err(|_| "hash-check file is not UTF-8".to_owned())?;
                    let parsed = HashCheckFile::from_json(text)
                        .map_err(|error| format!("hash-check parse failed: {error}"))?;
                    if bundle.hash_checks.interval_ticks != Some(parsed.interval_ticks)
                        || bundle.hash_checks.check_count != Some(parsed.checks.len() as u64)
                    {
                        return Err(
                            "hash-check interval/count differs from bundle metadata".to_owned()
                        );
                    }
                    if let Some(last) = parsed.checks.last()
                        && last.tick > bundle.run.ticks
                    {
                        return Err("hash-check tick exceeds run ticks".to_owned());
                    }
                    Ok(())
                })();
                report.push("hash_checks:semantics", "hash_checks_invalid", result);
            }
        } else {
            report.push(
                "hash_checks:file",
                "hash_checks_invalid",
                Err("Present hash_checks without file reference".to_owned()),
            );
        }
    } else {
        report.push(
            "hash_checks:availability",
            "hash_checks_invalid",
            match &bundle.hash_checks.reason {
                Some(reason) if !reason.trim().is_empty() => Ok(()),
                _ => Err("Unavailable hash_checks without reason".to_owned()),
            },
        );
    }

    // Metrics.
    if bundle.metrics.status == "Present" {
        if let Some(file) = &bundle.metrics.file {
            if let Some(bytes) = verify_file_ref_semantic(
                "metrics",
                file,
                "vitagene.metrics-series",
                1,
                base_dir,
                &mut report,
            ) {
                let result = (|| -> Result<(), String> {
                    let text = std::str::from_utf8(&bytes)
                        .map_err(|_| "metrics file is not UTF-8".to_owned())?;
                    let summary = validate_metrics_json(text)?;
                    if bundle.metrics.sample_count != Some(summary.sample_count)
                        || bundle.metrics.sample_interval_ticks
                            != Some(summary.sample_interval_ticks)
                    {
                        return Err(
                            "metrics sample count/interval differs from bundle metadata".to_owned()
                        );
                    }
                    let series: Value = serde_json::from_slice(&bytes)
                        .map_err(|error| format!("metrics JSON parse failed: {error}"))?;
                    if series["engine"]["state_hash"] != bundle.run.state_hash.as_str() {
                        return Err("metrics state_hash differs from bundle run".to_owned());
                    }
                    Ok(())
                })();
                report.push("metrics:semantics", "metrics_invalid", result);
            }
        } else {
            report.push(
                "metrics:file",
                "metrics_invalid",
                Err("Present metrics without file reference".to_owned()),
            );
        }
    } else {
        report.push(
            "metrics:availability",
            "metrics_invalid",
            match &bundle.metrics.reason {
                Some(reason) if !reason.trim().is_empty() => Ok(()),
                _ => Err("Unavailable metrics without reason".to_owned()),
            },
        );
    }

    // Aggregates consistency + audit balance.
    let final_equals_manifest = bundle.manifest.embedded["final_summary"]
        == bundle.aggregates.final_summary
        && bundle.manifest.embedded["audit"] == bundle.aggregates.audit
        && bundle.manifest.embedded["counters"] == bundle.aggregates.counters;
    report.push(
        "aggregates:consistency",
        "aggregate_mismatch",
        if final_equals_manifest {
            Ok(())
        } else {
            Err("aggregates differ from embedded manifest summaries".to_owned())
        },
    );
    report.push(
        "aggregates:balanced",
        "audit_unbalanced",
        if bundle.aggregates.audit["balanced"] == true
            && bundle.aggregates.final_summary["balanced"] == true
        {
            Ok(())
        } else {
            Err("embedded manifest audit/final_summary are not balanced".to_owned())
        },
    );

    // Optional artifacts report (full verification).
    if bundle.artifacts.status == "Present" {
        if let Some(file) = &bundle.artifacts.file {
            if let Some(bytes) = verify_file_ref_semantic(
                "artifacts",
                file,
                "vitagene.run-artifacts",
                1,
                base_dir,
                &mut report,
            ) {
                let result = (|| -> Result<(), String> {
                    let text = std::str::from_utf8(&bytes)
                        .map_err(|_| "artifacts report is not UTF-8".to_owned())?;
                    let nested = verify_artifacts(text, &file.path, base_dir);
                    if !nested.is_ok() {
                        return Err(format!(
                            "nested artifacts verification failed: {:?}",
                            nested.failures
                        ));
                    }
                    Ok(())
                })();
                report.push("artifacts:verify", "artifacts_verify_failed", result);
            }
        } else {
            report.push(
                "artifacts:file",
                "artifacts_verify_failed",
                Err("Present artifacts report without file reference".to_owned()),
            );
        }
    } else {
        report.push(
            "artifacts:availability",
            "artifacts_verify_failed",
            match &bundle.artifacts.reason {
                Some(reason) if !reason.trim().is_empty() => Ok(()),
                _ => Err("Unavailable artifacts ref without reason".to_owned()),
            },
        );
    }

    // Optional checkpoint reference.
    if bundle.checkpoint.status == "Present" {
        match &bundle.checkpoint.reference {
            Some(checkpoint) => {
                verify_checkpoint_ref(
                    checkpoint,
                    &bundle.run.state_hash,
                    Some(bundle.run.ticks),
                    base_dir,
                    "checkpoint",
                    &mut report,
                );
            }
            None => report.push(
                "checkpoint:reference",
                "checkpoint_schema_mismatch",
                Err("Present checkpoint without reference".to_owned()),
            ),
        }
    } else {
        report.push(
            "checkpoint:availability",
            "checkpoint_absent",
            match &bundle.checkpoint.reason {
                Some(reason) if !reason.trim().is_empty() => Ok(()),
                _ => Err("Unavailable checkpoint without reason".to_owned()),
            },
        );
    }

    verify_document(
        "pre_registration",
        &bundle.pre_registration,
        base_dir,
        &mut report,
    );
    verify_document("device_info", &bundle.device_info, base_dir, &mut report);
    report
}
