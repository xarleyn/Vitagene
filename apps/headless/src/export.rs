//! Reproducibility exports: hash checks, checkpoint commits, artifacts
//! references and the canonical experiment bundle.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use vitagene_persistence::{CommitRequest, WorldRepository};
use vitagene_replay::{HashCheckFile, StateHashCheck};
use vitagene_scheduler::Simulation;

use crate::artifacts::{
    ARTIFACTS_SCHEMA, ARTIFACTS_SCHEMA_VERSION, ArtifactsReport, ArtifactsRun,
    CHECKPOINT_REF_SCHEMA, CHECKPOINT_REF_SCHEMA_VERSION, CheckpointRef, build_file_ref,
};
use crate::bundle::{
    BundleGenome, BundleInputs, BundleJournalSummary, build_experiment_bundle, bundle_to_json,
};
use crate::cli::{CliArgs, ExportProfile};
use crate::manifest::{ManifestMeta, RunManifest};
use crate::metrics::{METRICS_SERIES_SCHEMA, METRICS_SERIES_SCHEMA_VERSION};
use crate::{HEADLESS_BRANCH_ID, HEADLESS_WORLD_ID};

pub(crate) struct CheckpointCommit {
    repository_dir: PathBuf,
    world_id: String,
    branch_id: String,
    checkpoint_id: String,
    state_hash: String,
    manifest_state_hash: String,
    snapshot_schema_version: u16,
    manifest_schema_version: u16,
    tick: u64,
}

impl CheckpointCommit {
    fn to_ref(&self, base_dir: &Path) -> CheckpointRef {
        CheckpointRef {
            schema: CHECKPOINT_REF_SCHEMA.to_owned(),
            schema_version: CHECKPOINT_REF_SCHEMA_VERSION,
            repository_path: crate::artifacts::portable_path(&self.repository_dir, base_dir),
            world_id: self.world_id.clone(),
            branch_id: self.branch_id.clone(),
            checkpoint_id: self.checkpoint_id.clone(),
            state_hash: self.state_hash.clone(),
            manifest_state_hash: self.manifest_state_hash.clone(),
            snapshot_schema_version: self.snapshot_schema_version,
            manifest_schema_version: self.manifest_schema_version,
            tick: self.tick,
        }
    }
}

pub(crate) fn parent_or_dot(path: &str) -> PathBuf {
    Path::new(path)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf()
}

pub(crate) fn write_hash_checks(
    path: &str,
    hash_interval: u64,
    hash_checks: &[StateHashCheck],
) -> Result<(), String> {
    let file = HashCheckFile::new(hash_interval, hash_checks);
    let json = file
        .to_json_pretty()
        .map_err(|error| format!("failed to serialize hash checks: {error}"))?;
    fs::write(path, json.as_bytes())
        .map_err(|error| format!("failed to write hash checks `{path}`: {error}"))?;
    Ok(())
}

pub(crate) fn commit_checkpoint(
    sim: &Simulation,
    dir: &str,
    profile: ExportProfile,
) -> Result<CheckpointCommit, String> {
    commit_checkpoint_at(sim, dir, profile, None)
}

pub(crate) fn commit_checkpoint_at(
    sim: &Simulation,
    dir: &str,
    profile: ExportProfile,
    created_at: Option<i64>,
) -> Result<CheckpointCommit, String> {
    let snapshot = match profile {
        ExportProfile::Current => sim.to_snapshot_v2_complete(HEADLESS_WORLD_ID),
        ExportProfile::LegacyV11 => sim.to_snapshot_v2(HEADLESS_WORLD_ID),
    }
    .map_err(|error| format!("failed to capture v2 snapshot: {error}"))?;
    if profile == ExportProfile::LegacyV11
        && snapshot
            .organisms
            .requires_compact_history()
            .map_err(|e| e.to_string())?
    {
        return Err("large organism histories require --export-profile current".to_owned());
    }
    let repo = WorldRepository::open(dir)
        .map_err(|error| format!("failed to open checkpoint repository `{dir}`: {error}"))?;
    let expected_head = match repo.branch_head(HEADLESS_BRANCH_ID) {
        Ok(head) => head,
        Err(vitagene_persistence::PersistenceError::BranchNotFound { .. }) => None,
        Err(error) => {
            return Err(format!(
                "failed to read checkpoint branch head in `{dir}`: {error}"
            ));
        }
    };
    let engine_build = crate::replay::engine_build_id();
    let mut request = CommitRequest::manual(HEADLESS_BRANCH_ID, expected_head, engine_build)
        .with_branch_name("headless")
        .with_pinned(true)
        .with_tags(vec!["headless".to_owned(), "reproducibility".to_owned()]);
    if let Some(time) = created_at {
        request = request.with_created_at_unix(time);
    }
    let checkpoint_id = repo
        .commit_snapshot_v2(&snapshot, request)
        .map_err(|error| format!("failed to commit v2 checkpoint in `{dir}`: {error}"))?;
    let manifest = repo.load_manifest(checkpoint_id).map_err(|error| {
        format!("failed to load committed checkpoint manifest in `{dir}`: {error}")
    })?;
    Ok(CheckpointCommit {
        repository_dir: PathBuf::from(dir),
        world_id: manifest.world_id.to_hex(),
        branch_id: manifest.branch_id.to_hex(),
        checkpoint_id: checkpoint_id.to_hex(),
        state_hash: sim.state_hash_hex(),
        manifest_state_hash: manifest.state_hash.to_hex(),
        snapshot_schema_version: manifest.snapshot_schema_version,
        manifest_schema_version: 1,
        tick: sim.tick().get(),
    })
}

pub(crate) fn write_artifacts_report(
    args: &CliArgs,
    artifacts_path: &str,
    manifest_file_path: Option<&PathBuf>,
    canonical_manifest: &RunManifest,
    checkpoint_commit: Option<&CheckpointCommit>,
) -> Result<(), String> {
    let base_dir = parent_or_dot(artifacts_path);
    let manifest_ref = match manifest_file_path {
        Some(path) => Some(build_file_ref(
            "manifest",
            path,
            Some("vitagene.run-manifest"),
            Some(1),
            &base_dir,
        )?),
        None => None,
    };
    let metrics_ref = match args.metrics_out.as_deref() {
        Some(path) => Some(build_file_ref(
            "metrics",
            Path::new(path),
            Some(METRICS_SERIES_SCHEMA),
            Some(METRICS_SERIES_SCHEMA_VERSION),
            &base_dir,
        )?),
        None => None,
    };
    let replay_ref = match args.replay_out.as_deref() {
        Some(path) => Some(build_file_ref(
            "replay",
            Path::new(path),
            Some("vitagene.replay-journal"),
            Some(1),
            &base_dir,
        )?),
        None => None,
    };
    let hash_checks_ref = match args.hash_checks.as_deref() {
        Some(path) => Some(build_file_ref(
            "hash_checks",
            Path::new(path),
            Some("vitagene.hash-checks"),
            Some(1),
            &base_dir,
        )?),
        None => None,
    };
    let checkpoint_ref = checkpoint_commit.map(|commit| commit.to_ref(&base_dir));
    let mut unavailable = std::collections::BTreeMap::new();
    if manifest_ref.is_none() {
        unavailable.insert(
            "manifest".to_owned(),
            "Unavailable: no manifest file written".to_owned(),
        );
    }
    if metrics_ref.is_none() {
        unavailable.insert(
            "metrics".to_owned(),
            "Unavailable: --metrics-out not supplied".to_owned(),
        );
    }
    if replay_ref.is_none() {
        unavailable.insert(
            "replay".to_owned(),
            "Unavailable: --replay-out not supplied".to_owned(),
        );
    }
    if hash_checks_ref.is_none() {
        unavailable.insert(
            "hash_checks".to_owned(),
            "Unavailable: --hash-checks not supplied".to_owned(),
        );
    }
    if checkpoint_ref.is_none() {
        unavailable.insert(
            "checkpoint".to_owned(),
            "Unavailable: --checkpoint-out not supplied".to_owned(),
        );
    }
    let mut report = ArtifactsReport {
        schema: ARTIFACTS_SCHEMA.to_owned(),
        schema_version: ARTIFACTS_SCHEMA_VERSION,
        generator: "vitagene-headless".to_owned(),
        generator_version: env!("CARGO_PKG_VERSION").to_owned(),
        run: ArtifactsRun {
            seed: canonical_manifest.seed,
            ticks: canonical_manifest.ticks,
            state_hash: canonical_manifest.state_hash.clone(),
            genesis_binding_v1: canonical_manifest.genesis_binding_v1.clone(),
            state_hash_algorithm: "blake3-256".to_owned(),
            replay_total_records: canonical_manifest.replay.total_records,
            replay_cursor: canonical_manifest.replay.cursor,
        },
        manifest: manifest_ref,
        metrics: metrics_ref,
        replay: replay_ref,
        hash_checks: hash_checks_ref,
        checkpoint: checkpoint_ref,
        files: Vec::new(),
        unavailable,
    };
    report.finalize_files();
    let json = report.to_json_pretty()?;
    fs::write(artifacts_path, json.as_bytes())
        .map_err(|error| format!("failed to write artifacts report `{artifacts_path}`: {error}"))?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn write_experiment_bundle(
    args: &CliArgs,
    bundle_path: &str,
    canonical_manifest: &RunManifest,
    canonical_manifest_value: &Value,
    manifest_file_path: Option<&PathBuf>,
    meta: &ManifestMeta<'_>,
    checkpoint_commit: Option<&CheckpointCommit>,
    metrics_sample_count: Option<u64>,
    metrics_sample_interval: Option<u64>,
    metrics_last_sample: Option<&Value>,
) -> Result<(), String> {
    let base_dir = parent_or_dot(bundle_path);
    let scenario_source = match args.scenario.as_deref() {
        Some(path) => {
            let bytes = fs::read(path)
                .map_err(|error| format!("failed to read scenario `{path}`: {error}"))?;
            Some((
                PathBuf::from(path),
                crate::artifacts::blake3_hex(&bytes),
                bytes.len() as u64,
            ))
        }
        None => None,
    };
    let genomes = canonical_manifest
        .genomes
        .iter()
        .map(|genome| BundleGenome {
            role: genome.role.to_owned(),
            path: genome.path.clone(),
            source_blake3: genome.source_blake3.clone(),
            canonical_blake3: genome.canonical_blake3.clone(),
            instructions: genome.instructions as u64,
            genes: genome.genes as u64,
        })
        .collect();
    let replay = &canonical_manifest.replay;
    let journal = BundleJournalSummary {
        total_records: replay.total_records,
        sealed_segments: replay.sealed_segments,
        active_records: replay.active_records,
        sealed_bytes: replay.sealed_bytes,
        active_bytes: replay.active_bytes,
        cursor: replay.cursor,
        next_seq: replay.next_seq,
        first_seq: replay.first_seq,
        last_seq: replay.last_seq,
        first_tick: replay.first_tick,
        last_tick: replay.last_tick,
    };
    let checkpoint_ref = checkpoint_commit.map(|commit| commit.to_ref(&base_dir));
    let inputs = BundleInputs {
        run: crate::bundle::BundleRun {
            seed: canonical_manifest.seed,
            ticks: canonical_manifest.ticks,
            state_hash: canonical_manifest.state_hash.clone(),
            state_hash_algorithm: "blake3-256".to_owned(),
        },
        manifest_manifest: canonical_manifest_value.clone(),
        manifest_file: manifest_file_path.cloned(),
        ruleset_version: canonical_manifest.engine.ruleset_version,
        world_id: HEADLESS_WORLD_ID.to_hex(),
        protocol_schema_version: canonical_manifest.engine.protocol_schema_version,
        scenario_name: meta.scenario_name.to_owned(),
        scenario_path: meta.scenario_path.map(str::to_owned),
        scenario_description: meta.description.map(str::to_owned),
        scenario_schema_version: meta.scenario_schema_version,
        scenario_source,
        seeds_planned: meta.seeds_planned.to_vec(),
        summary_every: meta.summary_every,
        genomes,
        journal,
        replay_file: args.replay_out.as_ref().map(PathBuf::from),
        hash_checks_file: args.hash_checks.as_ref().map(PathBuf::from),
        metrics_file: args.metrics_out.as_ref().map(PathBuf::from),
        metrics_sample_count,
        metrics_sample_interval_ticks: metrics_sample_interval,
        metrics_last_sample: metrics_last_sample.cloned(),
        final_summary: canonical_manifest_value["final_summary"].clone(),
        audit: canonical_manifest_value["audit"].clone(),
        counters: canonical_manifest_value["counters"].clone(),
        checkpoint: checkpoint_ref,
        artifacts_report_file: args.artifacts_out.as_ref().map(PathBuf::from),
        pre_registration_file: args.pre_registration.as_ref().map(PathBuf::from),
        device_info_file: args.device_info.as_ref().map(PathBuf::from),
        base_dir,
    };
    let bundle = build_experiment_bundle(inputs)?;
    let json = bundle_to_json(&bundle)?;
    fs::write(bundle_path, json.as_bytes())
        .map_err(|error| format!("failed to write experiment bundle `{bundle_path}`: {error}"))?;
    Ok(())
}
