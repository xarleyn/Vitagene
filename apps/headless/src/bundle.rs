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
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::artifacts::{CheckpointRef, FileRef};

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
    pub scenario_schema_version: u32,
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

mod build;
mod verify;

pub use build::{build_experiment_bundle, bundle_to_json, canonical_bundle_body};
pub use verify::verify_experiment_bundle;
