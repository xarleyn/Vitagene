//! Run one real headless simulation and seal its portable evidence.

use std::{fs, path::Path, process::Command};

use serde_json::{Value, json};
use vitagene_analytics::{DetectorConfig, MilestoneDetector, MilestoneReason};
use vitagene_core::Tick;
use vitagene_persistence::{WorldRepository, read_vgs_file};
use vitagene_protocol::vgs::VgsLimits;
use vitagene_scheduler::Simulation;

use super::{
    encode, hash,
    plan::Trial,
    store::{Scratch, check_file, read_file, trial_dir},
};
use crate::{HEADLESS_BRANCH_ID, HEADLESS_WORLD_ID, metrics::MetricsSeries, version};

const MANIFEST: &str = "run_manifest.json";
const METRICS: &str = "metrics.json";
const SNAPSHOT: &str = "checkpoint.vgs";
const RECORD: &str = "result.json";
const MAX_REPORT_BYTES: u64 = 256 * 1024 * 1024;

fn execute(work: &Path, out: &Path, trial: Trial<'_>, ticks: u64) -> Result<(), String> {
    trial.condition.materialize(work)?;
    let process = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .current_dir(work)
        .args([
            "--scenario",
            "scenario.json",
            "--seed",
            &trial.seed.to_string(),
            "--ticks",
            &ticks.to_string(),
            "--summary-every",
            "0",
            "--no-timing",
            "--report-json",
            MANIFEST,
            "--metrics-out",
            METRICS,
            "--checkpoint-out",
            "repo",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !process.status.success() {
        return Err(format!(
            "сбой симуляции {}: {}",
            process.status,
            String::from_utf8_lossy(&process.stderr)
        ));
    }

    let repo = WorldRepository::open(work.join("repo")).map_err(|e| e.to_string())?;
    let id = repo
        .branch_head(HEADLESS_BRANCH_ID)
        .map_err(|e| e.to_string())?
        .ok_or("нет контрольной точки")?;
    let snapshot = repo.load_checkpoint_v2(id).map_err(|e| e.to_string())?;
    let restored = Simulation::from_snapshot_v2(&snapshot).map_err(|e| e.to_string())?;
    let manifest = read_manifest(work)?;
    if restored.tick().get() != ticks
        || restored.config().seed != trial.seed
        || manifest["state_hash"] != restored.state_hash_hex()
        || manifest["genesis_binding_v1"].as_str()
            != restored.replay_log().genesis_binding_v1_hex().as_deref()
    {
        return Err("восстановленный мир отличается от сохранённого".into());
    }
    drop(restored);
    drop(snapshot);
    repo.export_vgs_v2(&[id], out.join(SNAPSHOT))
        .map_err(|e| e.to_string())?;
    for file in [MANIFEST, METRICS] {
        fs::rename(work.join(file), out.join(file)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn read_manifest(dir: &Path) -> Result<Value, String> {
    let mut manifest: Value =
        serde_json::from_slice(&read_file(&dir.join(MANIFEST), MAX_REPORT_BYTES)?)
            .map_err(|e| format!("ошибка чтения манифеста: {e}"))?;
    manifest.sort_all_objects();
    Ok(manifest)
}

fn file_hash(path: &Path) -> Result<String, String> {
    if !path
        .symlink_metadata()
        .map_err(|e| e.to_string())?
        .is_file()
    {
        return Err(format!("ожидался обычный файл {}", path.display()));
    }
    let mut hasher = blake3::Hasher::new();
    hasher
        .update_reader(fs::File::open(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    Ok(hasher.finalize().to_hex().to_string())
}

fn milestones(
    series: &MetricsSeries,
    final_count: u32,
    extinction_tick: Option<u64>,
) -> Vec<Value> {
    let mut events = Vec::new();
    let config = DetectorConfig::default();
    let step = u64::from(config.generation_step);
    let mut highest = 0;
    let mut detector = MilestoneDetector::new(config);
    let tail = (series.samples.last().map(|r| r.tick) != Some(series.engine.ticks)).then_some((
        series.engine.ticks,
        final_count,
        None,
    ));
    for (tick, population, median) in series
        .samples
        .iter()
        .map(|r| (r.tick, r.cell_count, r.median_birth_depth_x2))
        .chain(tail)
    {
        if let Some(depth) = median
            && step > 0
        {
            let threshold = (depth / 2 / step) * step;
            if threshold > highest {
                highest = threshold;
                events.push(json!({"tick": tick, "kind": "generation", "threshold": threshold}));
            }
        }
        for event in detector.observe_population(Tick(tick), population) {
            for reason in event.reasons {
                if let MilestoneReason::PopulationCrash {
                    baseline,
                    population,
                    drop_percent,
                } = reason
                {
                    events.push(json!({"tick": tick, "kind": "population_crash",
                        "baseline": baseline, "population": population, "drop_percent": drop_percent}));
                }
            }
        }
    }
    // No interventions can re-seed this run. Last death is exact even between samples.
    if let Some(tick) = extinction_tick {
        events.push(json!({"tick": tick, "kind": "extinction"}));
        events.sort_by_key(|event| event["tick"].as_u64());
    }
    events
}

fn record(dir: &Path, trial: Trial<'_>, ticks: u64, plan_hash: &str) -> Result<Value, String> {
    let manifest = read_manifest(dir)?;
    let engine = &manifest["engine"];
    let summary = &manifest["final_summary"];
    let metrics_raw = read_file(&dir.join(METRICS), MAX_REPORT_BYTES)?;
    let series: MetricsSeries = serde_json::from_slice(&metrics_raw).map_err(|e| e.to_string())?;
    if manifest["seed"] != trial.seed
        || manifest["ticks"] != ticks
        || summary["tick"] != ticks
        || summary["balanced"] != true
        || series.engine.seed != trial.seed
        || series.engine.ticks != ticks
        || manifest["state_hash"] != series.engine.state_hash
        || manifest.get("runtime").is_some()
    {
        return Err("манифест или метрики не совпадают с прогоном".into());
    }
    let checkpoint = dir.join(SNAPSHOT);
    let checkpoint_hash = file_hash(&checkpoint)?;
    let container = read_vgs_file(&checkpoint, &VgsLimits::default()).map_err(|e| e.to_string())?;
    let roots = container.root_manifests().map_err(|e| e.to_string())?;
    let [root] = roots.as_slice() else {
        return Err("ожидалась ровно одна контрольная точка".into());
    };
    if root.world_id != HEADLESS_WORLD_ID
        || root.branch_id != HEADLESS_BRANCH_ID
        || root.tick != ticks
        || engine["isa_version"] != root.isa_version
    {
        return Err("контрольная точка не соответствует прогону".into());
    }
    let id = root.checkpoint_id().map_err(|e| e.to_string())?.to_hex();
    let live = summary["live_cells"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or("неверное значение live_cells")?;
    let extinction_tick = if live == 0 {
        manifest["counters"]["last_death_tick"].as_u64()
    } else {
        None
    };
    let path = trial.path();
    let mut result = json!({
        "schema": "vitagene.grid-result.v1",
        "plan_blake3": plan_hash,
        "seed": trial.seed, "condition": trial.name, "ticks": ticks,
        "config_hash": hash(&encode(&manifest["world"])?),
        "condition_hash": hash(&encode(trial.condition)?),
        "engine_hash": hash(&encode(&(engine, version::GIT_COMMIT))?),
        "ruleset_hash": root.ruleset_hash.to_hex(),
        "isa_hash": hash(&encode(&(&engine["isa_version"], &engine["genome_format_version"]))?),
        "genesis_binding_v1": manifest["genesis_binding_v1"],
        "state_hash": manifest["state_hash"],
        "checkpoint": {"path": format!("{path}/{SNAPSHOT}"), "id": id, "blake3": checkpoint_hash},
        "manifest": {"path": format!("{path}/{MANIFEST}"), "blake3": file_hash(&dir.join(MANIFEST))?},
        "metrics": {"path": format!("{path}/{METRICS}"), "blake3": hash(&metrics_raw),
            "samples": series.samples.len(), "live_cells": live, "births": summary["births"], "deaths": summary["deaths"]},
        "milestones": milestones(&series, live, extinction_tick),
        "extinct": extinction_tick.is_some(), "extinction_tick": extinction_tick,
        "interventions": [],
    });
    result.sort_all_objects();
    Ok(result)
}

pub(super) fn verified(
    root: &Path,
    trial: Trial<'_>,
    ticks: u64,
    plan_hash: &str,
) -> Result<Value, String> {
    let dir = trial_dir(root, trial, false)?;
    let data = record(&dir, trial, ticks, plan_hash)?;
    check_file(&dir.join(RECORD), &encode(&data)?)?;
    Ok(data)
}

pub(super) fn run(
    root: &Path,
    trial: Trial<'_>,
    ticks: u64,
    plan_hash: &str,
) -> Result<Value, String> {
    let path = trial_dir(root, trial, true)?;
    if path.try_exists().map_err(|e| e.to_string())? {
        return verified(root, trial, ticks, plan_hash);
    }
    let work = Scratch::new(root)?;
    let out = work.0.join("ready");
    fs::create_dir(&out).map_err(|e| e.to_string())?;
    execute(&work.0, &out, trial, ticks)?;
    let result = record(&out, trial, ticks, plan_hash)?;
    fs::write(out.join(RECORD), encode(&result)?).map_err(|e| e.to_string())?;
    fs::rename(out, path).map_err(|e| e.to_string())?;
    Ok(result)
}

pub(super) fn copy(
    from: &Path,
    root: &Path,
    trial: Trial<'_>,
    result: &Value,
) -> Result<(), String> {
    let source = trial_dir(from, trial, false)?;
    let dest = trial_dir(root, trial, true)?;
    let temp = Scratch::new(root)?;
    let ready = temp.0.join("ready");
    fs::create_dir(&ready).map_err(|e| e.to_string())?;
    for (name, field) in [
        (MANIFEST, "manifest"),
        (METRICS, "metrics"),
        (SNAPSHOT, "checkpoint"),
    ] {
        let target = ready.join(name);
        fs::copy(source.join(name), &target).map_err(|e| e.to_string())?;
        if result[field]["blake3"] != file_hash(&target)? {
            return Err(format!("ошибка проверки копии {}", target.display()));
        }
    }
    fs::write(ready.join(RECORD), encode(result)?).map_err(|e| e.to_string())?;
    fs::rename(ready, dest).map_err(|e| e.to_string())
}
