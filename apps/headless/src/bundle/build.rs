use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_json::Value;
use vitagene_replay::HashCheckFile;

use super::{
    BundleAggregates, BundleCheckpoint, BundleConfig, BundleDocument, BundleHashChecks,
    BundleInputs, BundleManifest, BundleMetrics, BundleOptionalFile, BundleReplay, BundleScenario,
    EXPERIMENT_BUNDLE_SCHEMA, EXPERIMENT_BUNDLE_SCHEMA_VERSION, ExperimentBundle,
};
use crate::artifacts::{blake3_hex, build_file_ref, canonical_value_json};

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
        schema_version: inputs.scenario_schema_version,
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
