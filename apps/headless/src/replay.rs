//! Headless replay runner/verifier command (`vitagene-headless replay ...`).

use std::path::Path;

use vitagene_core::Tick;
use vitagene_persistence::{PersistenceError, WorldRepository};
use vitagene_protocol::CheckpointId;
use vitagene_replay::{
    DEFAULT_HASH_CHECK_INTERVAL_TICKS, HashCheckFile, ReplayJsonlError, ReplayLog, ReplayReport,
    StateHashCheck, import_replay_jsonl,
};
use vitagene_scheduler::{
    ReplayCompatibilityCheck, ReplayEngineError, ReplayRunOptions, ReplayRunOutcome, Simulation,
    compatibility_from_manifest, run_replay, runtime_replay_compatibility,
    validate_replay_compatibility,
};

use crate::assets::AssetResolver;
use crate::cli::CliArgs;
use crate::export::{commit_checkpoint, write_hash_checks};
use crate::scenario::{
    ScenarioFile, apply_scenario, load_founders, parse_scenario_str, validate_scenario,
};
use crate::{HEADLESS_BRANCH_ID, HEADLESS_WORLD_ID};

pub(crate) fn engine_build_id() -> String {
    format!("vitagene-headless/{}", env!("CARGO_PKG_VERSION"))
}

fn write_and_print_report(args: &CliArgs, report: &ReplayReport) -> Result<(), String> {
    let json = report
        .to_json_pretty()
        .map_err(|error| format!("failed to serialize replay report: {error}"))?;
    if let Some(path) = args.json_out.as_deref()
        && path != "-"
    {
        std::fs::write(path, json.as_bytes())
            .map_err(|error| format!("failed to write replay report `{path}`: {error}"))?;
    }
    print!("{json}");
    Ok(())
}

fn fail_with_report(
    args: &CliArgs,
    status: &'static str,
    code: &'static str,
    detail: impl Into<String>,
    compatibility: Option<&vitagene_replay::CompatibilityReport>,
) -> Result<(), String> {
    let detail = detail.into();
    let report = ReplayReport::failure(status, code, detail.clone(), compatibility);
    write_and_print_report(args, &report)?;
    Err(format!("replay failed ({code}): {detail}"))
}

fn validate_cli(args: &CliArgs) -> Result<(), String> {
    if args.gas_region.is_some() {
        return Err("replay does not support --gas-region".to_owned());
    }
    if args.bench
        || args.verify_artifacts.is_some()
        || args.verify_bundle.is_some()
        || args.verify_report.is_some()
        || args.compare_hash_files.is_some()
        || args.compare_hash_format.is_some()
        || args.report_json.is_some()
        || args.lod_level.is_some()
        || args.lod_out.is_some()
        || args.lod_offset.is_some()
        || args.lod_limit.is_some()
        || args.lod_cell.is_some()
        || args.metrics_out.is_some()
        || args.replay_out.is_some()
        || args.artifacts_out.is_some()
        || args.bundle_out.is_some()
        || args.pre_registration.is_some()
        || args.device_info.is_some()
    {
        return Err(
            "replay cannot be combined with bench/verify/export/artifacts/bundle/LOD options"
                .to_owned(),
        );
    }
    if args.replay_journal.is_none() && args.checkpoint_in.is_none() {
        return Err("replay requires --journal and/or --checkpoint".to_owned());
    }
    Ok(())
}

fn resolve_checkpoint_id(
    repo: &WorldRepository,
    explicit: Option<&str>,
) -> Result<CheckpointId, String> {
    if let Some(hex) = explicit {
        return CheckpointId::from_hex(hex)
            .map_err(|error| format!("invalid checkpoint id `{hex}`: {error}"));
    }
    match repo.branch_head(HEADLESS_BRANCH_ID) {
        Ok(Some(id)) => return Ok(id),
        Ok(None) => {
            return Err("checkpoint repository headless branch has no head checkpoint".to_owned());
        }
        Err(PersistenceError::BranchNotFound { .. }) => {}
        Err(error) => return Err(format!("failed to read checkpoint branch head: {error}")),
    }
    let branches = repo
        .list_branches()
        .map_err(|error| format!("failed to list checkpoint branches: {error}"))?;
    let mut heads: Vec<CheckpointId> = Vec::new();
    for branch in branches {
        if let Some(head) = branch.head_checkpoint
            && !heads.contains(&head)
        {
            heads.push(head);
        }
    }
    match heads.as_slice() {
        [id] => Ok(*id),
        [] => Err("checkpoint repository has no branch head checkpoint".to_owned()),
        _ => Err(
            "checkpoint repository has multiple branch heads; use <repo>#<checkpoint-id>"
                .to_owned(),
        ),
    }
}

pub(crate) fn load_checkpoint(
    value: &str,
) -> Result<(Simulation, vitagene_protocol::ManifestV1), String> {
    let (repo_path, explicit) = match value.split_once('#') {
        Some((repo, id)) => (repo, Some(id)),
        None => (value, None),
    };
    let repo = WorldRepository::open(Path::new(repo_path))
        .map_err(|error| format!("failed to open checkpoint repository `{repo_path}`: {error}"))?;
    let checkpoint_id = resolve_checkpoint_id(&repo, explicit)?;
    let loaded = repo
        .load_checkpoint_v2_detailed(checkpoint_id)
        .map_err(|error| {
            format!(
                "failed to load checkpoint `{}` from `{repo_path}`: {error}",
                checkpoint_id.to_hex()
            )
        })?;
    let sim = Simulation::from_snapshot_v2(&loaded.snapshot).map_err(|error| {
        format!(
            "failed to restore checkpoint `{}` snapshot: {error}",
            checkpoint_id.to_hex()
        )
    })?;
    Ok((sim, loaded.manifest))
}

fn build_genesis_simulation(args: &CliArgs) -> Result<Simulation, String> {
    let resolver = AssetResolver::from_env(args.assets_dir.as_deref());
    let (scenario, scenario_dir): (Option<ScenarioFile>, Option<std::path::PathBuf>) =
        if let Some(path) = args.scenario.as_deref() {
            let loaded = resolver
                .load_scenario(path)
                .map_err(|error| format!("failed to read scenario `{path}`: {error}"))?;
            let scenario = parse_scenario_str(&loaded.source)
                .map_err(|error| format!("failed to parse scenario `{path}`: {error}"))?;
            (Some(scenario), loaded.dir)
        } else {
            (None, None)
        };
    let mut config = vitagene_scheduler::SimConfig::default();
    if let Some(scenario) = &scenario {
        validate_scenario(scenario)?;
        apply_scenario(&mut config, scenario);
    }
    if let Some(value) = args.seed {
        config.seed = value;
    }
    if let Some(value) = args.cells {
        config.initial_cells = value;
    }
    if let Some(value) = args.width {
        config.world.width_cells = value;
    }
    if let Some(value) = args.height {
        config.world.height_cells = value;
    }
    if let Some(value) = args.max_cells {
        config.max_cells = value;
    }
    config
        .validate()
        .map_err(|error| format!("invalid configuration: {error}"))?;
    let founder_load = load_founders(
        &resolver,
        args.genome.as_deref(),
        scenario.as_ref(),
        scenario_dir.as_deref(),
        &config,
    )?;
    let founder_positions = founder_load.positions;
    let mut genomes = Vec::new();
    for (path, source) in founder_load.roster {
        let genome = vitagene_genome::assemble(&source).map_err(|e| format!("{path}: {e}"))?;
        genomes.push(genome);
    }
    Simulation::new_with_founders_at(config, &genomes, founder_positions.as_deref())
        .map_err(|error| format!("failed to initialize replay simulation: {error}"))
}

fn journal_error_code(error: &ReplayJsonlError) -> &'static str {
    match error {
        ReplayJsonlError::Replay(vitagene_replay::ReplayError::SequenceGap { .. }) => {
            "sequence_gap"
        }
        ReplayJsonlError::Replay(vitagene_replay::ReplayError::InvalidSegmentOrder { .. }) => {
            "missing_segment"
        }
        ReplayJsonlError::Replay(vitagene_replay::ReplayError::InvalidSnapshot { .. }) => {
            "invalid_journal"
        }
        ReplayJsonlError::Json(_) | ReplayJsonlError::Invalid(_) => "invalid_journal",
        ReplayJsonlError::Replay(_) => "replay_error",
    }
}

fn report_failure_for_engine_error(
    args: &CliArgs,
    error: &ReplayEngineError,
) -> Result<(), String> {
    fail_with_report(
        args,
        error.report_status(),
        error.code(),
        error.to_string(),
        error.compatibility_report(),
    )
}

pub(crate) fn run_replay_command(args: &CliArgs) -> Result<(), String> {
    validate_cli(args)?;
    args.export_profile
        .validate(args.checkpoint_out.is_some())?;

    // Load external journal (if supplied).
    let journal = match args.replay_journal.as_deref() {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|error| format!("failed to read replay journal `{path}`: {error}"))?;
            match import_replay_jsonl(&text) {
                Ok(log) => log,
                Err(error) => {
                    let code = journal_error_code(&error);
                    return fail_with_report(
                        args,
                        "error",
                        code,
                        format!("failed to parse replay journal `{path}`: {error}"),
                        None,
                    );
                }
            }
        }
        None => ReplayLog::with_default_limits(),
    };
    if args.checkpoint_in.is_none() && journal.record_at(0).is_none_or(|record| record.seq != 0) {
        return fail_with_report(
            args,
            "error",
            "unverified_genesis",
            "replay without a checkpoint requires a full journal starting at genesis",
            None,
        );
    }

    // Build/restore simulation.
    let (mut sim, expected_compatibility, checkpoint_world_id) =
        if let Some(value) = args.checkpoint_in.as_deref() {
            let (sim, manifest) = match load_checkpoint(value) {
                Ok(loaded) => loaded,
                Err(error) => {
                    return fail_with_report(args, "error", "checkpoint_load_failed", error, None);
                }
            };
            let expected = match compatibility_from_manifest(&manifest) {
                Ok(value) => value,
                Err(error) => {
                    return fail_with_report(
                        args,
                        "error",
                        "invalid_compatibility_metadata",
                        error.to_string(),
                        None,
                    );
                }
            };
            (sim, Some(expected), Some(manifest.world_id))
        } else {
            let sim = match build_genesis_simulation(args) {
                Ok(sim) => sim,
                Err(error) => {
                    return fail_with_report(args, "error", "simulation_init_failed", error, None);
                }
            };
            (sim, None, None)
        };

    if let Err(error) = args.prepare_export(&mut sim) {
        return fail_with_report(args, "error", "unsupported_export_profile", error, None);
    }
    let compatibility_world_id = checkpoint_world_id.unwrap_or(HEADLESS_WORLD_ID);
    let actual_compatibility =
        match runtime_replay_compatibility(engine_build_id(), sim.config(), compatibility_world_id)
        {
            Ok(value) => value,
            Err(error) => {
                return fail_with_report(
                    args,
                    "error",
                    "invalid_compatibility_metadata",
                    format!("failed to derive runtime compatibility: {error}"),
                    None,
                );
            }
        };

    // Validate journal compatibility metadata (if present).
    if let Some(expected) = journal.compatibility()
        && let Err(error) = validate_replay_compatibility(expected, &actual_compatibility)
    {
        return report_failure_for_engine_error(args, &error);
    }

    // Validate checkpoint compatibility (if present) and construct the
    // comparison embedded in the replay report.
    let compatibility_check = if let Some(expected) = expected_compatibility {
        match validate_replay_compatibility(&expected, &actual_compatibility) {
            Ok(_) => Some(ReplayCompatibilityCheck {
                expected,
                actual: actual_compatibility.clone(),
            }),
            Err(error) => return report_failure_for_engine_error(args, &error),
        }
    } else {
        journal
            .compatibility()
            .cloned()
            .map(|expected| ReplayCompatibilityCheck {
                expected,
                actual: actual_compatibility.clone(),
            })
    };

    // Expected hash checks (existing file = expected input; absent path = output).
    let mut hash_checks_outputs: Vec<String> = Vec::new();
    let expected_file = match args.hash_checks.as_deref() {
        Some(path) if Path::new(path).exists() => {
            let text = std::fs::read_to_string(path)
                .map_err(|error| format!("failed to read hash checks `{path}`: {error}"))?;
            match HashCheckFile::from_json(&text) {
                Ok(file) => Some(file),
                Err(error) => {
                    return fail_with_report(
                        args,
                        "error",
                        "invalid_hash_checks",
                        format!("failed to parse hash checks `{path}`: {error}"),
                        None,
                    );
                }
            }
        }
        Some(path) => {
            hash_checks_outputs.push(path.to_owned());
            None
        }
        None => None,
    };
    if let Some(path) = args.hash_checks_out.as_deref()
        && !hash_checks_outputs.iter().any(|existing| existing == path)
    {
        hash_checks_outputs.push(path.to_owned());
    }
    let expected_checks: Vec<StateHashCheck> = match expected_file
        .as_ref()
        .map(HashCheckFile::to_checks)
        .transpose()
    {
        Ok(checks) => checks.unwrap_or_default(),
        Err(error) => {
            return fail_with_report(
                args,
                "error",
                "invalid_hash_checks",
                error.to_string(),
                None,
            );
        }
    };
    let expected_interval = expected_file.as_ref().map(|file| file.interval_ticks);
    let hash_interval = match args.hash_every {
        Some(0) => {
            return fail_with_report(
                args,
                "error",
                "invalid_hash_interval",
                "--hash-every must be greater than zero",
                None,
            );
        }
        Some(value) => value,
        None => expected_interval.unwrap_or(DEFAULT_HASH_CHECK_INTERVAL_TICKS),
    };
    let journal_last_tick = journal.records().map(|record| record.tick).max();
    let expected_last_tick = expected_checks.last().map(|check| check.tick);
    let background_ticks = [
        sim.tick(),
        journal_last_tick.unwrap_or(Tick::ZERO),
        expected_last_tick.unwrap_or(Tick::ZERO),
    ];
    let end_tick = match args.ticks {
        Some(value) => Tick::new(value),
        None => background_ticks
            .into_iter()
            .max()
            .unwrap_or_else(|| sim.tick()),
    };
    let options = ReplayRunOptions {
        end_tick: Some(end_tick),
        hash_interval_ticks: hash_interval,
        expected_checks,
        expected_interval_ticks: expected_interval,
        compatibility: compatibility_check,
    };

    let outcome: ReplayRunOutcome = match run_replay(&mut sim, &journal, options) {
        Ok(outcome) => outcome,
        Err(error) => return report_failure_for_engine_error(args, &error),
    };

    for path in &hash_checks_outputs {
        write_hash_checks(path, hash_interval, &outcome.actual_checks)?;
    }
    if outcome.report.compatible
        && outcome.report.status == "compatible"
        && let Some(dir) = args.checkpoint_out.as_deref()
        && let Err(error) = commit_checkpoint(&sim, dir, args.export_profile)
    {
        return fail_with_report(args, "error", "checkpoint_commit_failed", error, None);
    }

    write_and_print_report(args, &outcome.report)?;
    if !outcome.report.compatible || outcome.report.status != "compatible" {
        let detail = outcome
            .report
            .first_mismatching_check
            .as_ref()
            .map(|mismatch| {
                format!(
                    "first mismatching check at tick {} (kind {})",
                    mismatch.tick, mismatch.kind
                )
            })
            .unwrap_or_else(|| "replay report is incompatible".to_owned());
        return Err(format!("replay verification failed: {detail}"));
    }
    Ok(())
}
