//! Deterministic continuations and paired observations from a common checkpoint.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};
use vitagene_core::{Fx, Tick};
use vitagene_persistence::{
    CATALOG_FILENAME, CommitRequest, DiffOptions, ImportCollisionPolicy, VgsImportOptions,
    WorldRepository, read_vgs_file,
};
use vitagene_protocol::vgs::MAX_VGS_BRANCH_NAME_BYTES;
use vitagene_protocol::{
    BranchId, CheckpointId, CheckpointReason, GenerationMetricsV1, JournalCursorV1, ManifestV1,
    ObjectKind, WorldSnapshotV2,
};
use vitagene_replay::{ReplayLog, import_replay_jsonl};
use vitagene_scheduler::{
    ReplayCompatibilityCheck, ReplayRunOptions, Simulation, compatibility_from_manifest,
    run_replay, runtime_replay_compatibility, validate_replay_compatibility,
};

use crate::replay::engine_build_id;

type TreeResult<T> = Result<T, Box<dyn std::error::Error>>;
const PAIRED_WARNING: &str =
    "У ветвей общий предок. Продолжения одного мира не увеличивают число независимых наблюдений.";

pub(crate) fn run(args: &[String]) -> Result<(), String> {
    let report = dispatch(args).map_err(|error| error.to_string())?;
    println!("{report:#}");
    Ok(())
}

fn dispatch(args: &[String]) -> TreeResult<Value> {
    let (command, args) = args.split_first().ok_or("Укажите fork или compare")?;
    let allowed: &[&str] = match command.as_str() {
        "fork" => &["--repo", "--checkpoint", "--branch", "--ticks", "--journal"],
        "compare" => &["--repo", "--left", "--right"],
        _ => return Err(format!("Неизвестная команда {command}").into()),
    };
    let mut options = BTreeMap::new();
    for pair in args.chunks(2) {
        let key = pair[0].as_str();
        if !allowed.contains(&key) {
            return Err(format!("Команда {command} не принимает {key}").into());
        }
        let Some(value) = pair
            .get(1)
            .filter(|s| !s.starts_with("--") && !s.trim().is_empty())
        else {
            return Err(format!("Не указано значение {key}").into());
        };
        if options.insert(key, value.as_str()).is_some() {
            return Err(format!("Параметр {key} повторяется").into());
        }
    }
    let required = |key: &str| {
        options
            .get(key)
            .copied()
            .ok_or_else(|| format!("Укажите {key}"))
    };
    let path = Path::new(required("--repo")?);
    if command == "compare" {
        let left = BranchId::from_hex(required("--left")?)?;
        let right = BranchId::from_hex(required("--right")?)?;
        if left == right {
            return Err("Для сравнения нужны две разные ветви".into());
        }
        return compare(&existing_repo(path)?, left, right);
    }

    let name = required("--branch")?;
    if name.len() > MAX_VGS_BRANCH_NAME_BYTES || name.chars().any(char::is_control) {
        return Err("Недопустимое имя ветви".into());
    }
    let ticks = required("--ticks")?
        .parse::<u64>()
        .map_err(|_| "Некорректное число тактов")?;
    if ticks == 0 {
        return Err("Укажите положительное число тактов в --ticks".into());
    }
    let journal = match options.get("--journal") {
        Some(file) => import_replay_jsonl(&std::fs::read_to_string(file)?)?,
        None => ReplayLog::with_default_limits(),
    };
    let (repo, parent) = open_source(path, required("--checkpoint")?)?;
    fork(&repo, parent, name, ticks, &journal)
}

fn existing_repo(path: &Path) -> TreeResult<WorldRepository> {
    if !path.join(CATALOG_FILENAME).is_file() {
        return Err(format!("Репозиторий не найден в {}", path.display()).into());
    }
    Ok(WorldRepository::open(path)?)
}

fn open_source(path: &Path, source: &str) -> TreeResult<(WorldRepository, CheckpointId)> {
    if !Path::new(source)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("vgs"))
    {
        return Ok((existing_repo(path)?, CheckpointId::from_hex(source)?));
    }
    let options =
        VgsImportOptions::new().with_collision_policy(ImportCollisionPolicy::SkipIdentical);
    let archive = read_vgs_file(Path::new(source), &options.limits)?;
    let [root] = archive.roots.as_slice() else {
        return Err("Выберите .vgs с одной контрольной точкой либо импортируйте архив и укажите идентификатор точки".into());
    };
    let repo = WorldRepository::open(path)?;
    repo.import_validated_vgs(&archive, &options)?;
    Ok((repo, CheckpointId::from_digest(*root)))
}

fn branch_id(parent: CheckpointId, name: &str) -> BranchId {
    let mut hash = blake3::Hasher::new_derive_key("vitagene.grid.fork.v1");
    hash.update(parent.as_bytes());
    hash.update(name.as_bytes());
    let mut bytes = [0; BranchId::LEN];
    hash.finalize_xof().fill(&mut bytes);
    BranchId::from_bytes(bytes)
}

fn restore(
    repo: &WorldRepository,
    checkpoint: CheckpointId,
) -> TreeResult<(ManifestV1, Simulation)> {
    let loaded = repo.load_checkpoint_v2_detailed(checkpoint)?;
    Ok((
        loaded.manifest,
        Simulation::from_snapshot_v2(&loaded.snapshot)?,
    ))
}

fn fork(
    repo: &WorldRepository,
    parent: CheckpointId,
    name: &str,
    ticks: u64,
    journal: &ReplayLog,
) -> TreeResult<Value> {
    let (source, mut sim) = restore(repo, parent)?;
    let end = Tick::new(
        source
            .tick
            .checked_add(ticks)
            .ok_or("Переполнение номера такта")?,
    );
    if journal.last_tick().is_some_and(|tick| tick > end) {
        return Err("Журнал содержит записи за пределами выбранного интервала".into());
    }
    let actual = runtime_replay_compatibility(engine_build_id(), sim.config(), source.world_id)?;
    if let Some(expected) = journal.compatibility() {
        validate_replay_compatibility(expected, &actual)?;
    }
    let inputs_before = sim.replay_log().total_records();
    let options = ReplayRunOptions {
        end_tick: Some(end),
        compatibility: Some(ReplayCompatibilityCheck {
            expected: compatibility_from_manifest(&source)?,
            actual,
        }),
        ..Default::default()
    };
    run_replay(&mut sim, journal, options)?;
    let applied = sim.replay_log().total_records() - inputs_before;
    let branch = branch_id(parent, name);
    let snapshot = sim.to_snapshot_v2_complete(source.world_id)?;
    let checkpoint = publish(repo, parent, branch, name, &sim, &snapshot)?;
    let manifest = repo.load_manifest(checkpoint)?;
    let mut report = observation(checkpoint, &manifest, name, &sim);
    report["schema"] = json!("vitagene.grid.fork");
    report["schema_version"] = json!(1);
    report["independent"] = json!(false);
    report["warning"] = json!(PAIRED_WARNING);
    report["parent_tick"] = json!(source.tick);
    report["ticks"] = json!(ticks);
    report["applied_inputs"] = json!(applied);
    Ok(report)
}

fn publish(
    repo: &WorldRepository,
    parent: CheckpointId,
    branch: BranchId,
    name: &str,
    sim: &Simulation,
    snapshot: &WorldSnapshotV2,
) -> TreeResult<CheckpointId> {
    // A previous attempt can leave a newly created branch at its fork point.
    // Retry that commit with the same CAS precondition. Never advance another head.
    if let Some(existing) = repo.catalog().branch_row(branch)? {
        if existing.name != name || existing.fork_checkpoint != Some(parent) {
            return Err("Идентификатор ветви уже занят".into());
        }
        if let Some(head) = existing.head_checkpoint
            && head != parent
        {
            let saved = repo.load_checkpoint_v2_detailed(head)?;
            if saved.manifest.parent_checkpoint_id == Some(parent)
                && saved.manifest.branch_id == branch
                && saved.snapshot == *snapshot
            {
                return Ok(head);
            }
            return Err("У ветви уже есть другое продолжение. Укажите новое имя в --branch".into());
        }
    } else {
        repo.create_branch(branch, name, Some(parent))?;
    }
    let log = sim.replay_log().metadata();
    let request = CommitRequest::manual(branch, Some(parent), engine_build_id())
        .with_branch_name(name)
        .with_parent(Some(parent))
        .with_reasons(vec![CheckpointReason::BranchFork])
        .with_generation_metrics(generation_metrics(sim))
        .with_journal_cursor(JournalCursorV1 {
            segment_index: log.sealed_segment_count,
            record_offset: log.active_record_count,
            sequence: log.last_seq.unwrap_or(0),
        });
    Ok(repo.commit_snapshot_v2(snapshot, request)?)
}

fn generation_metrics(sim: &Simulation) -> GenerationMetricsV1 {
    let mut depths: Vec<_> = sim.cells().iter().map(|cell| cell.birth_depth).collect();
    let n = depths.len();
    if n == 0 {
        return GenerationMetricsV1::default();
    }
    depths.sort_unstable();
    let middle_pair = i64::from(depths[(n - 1) / 2]) + i64::from(depths[n / 2]);
    let median = Some(middle_pair * i64::from(Fx::ONE_RAW) / 2);
    GenerationMetricsV1 {
        population: n as u64,
        median_birth_depth_q16_16: median,
        p95_birth_depth: depths[(n * 95).div_ceil(100) - 1],
        max_birth_depth: depths[n - 1],
        median_depth_high_water_q16_16: median,
        max_depth_high_water: depths[n - 1],
    }
}

fn observation(id: CheckpointId, manifest: &ManifestV1, name: &str, sim: &Simulation) -> Value {
    let config_hash = manifest
        .sections
        .iter()
        .find(|section| section.kind == ObjectKind::WorldConfig.as_u16())
        .map(|section| section.object_digest);
    json!({
        "branch": name,
        "branch_id": manifest.branch_id,
        "checkpoint_id": id.to_hex(),
        "parent_checkpoint_id": manifest.parent_checkpoint_id.map(|cp| cp.to_hex()),
        "world_id": manifest.world_id,
        "tick": manifest.tick,
        "seed": sim.config().seed,
        "engine_build_id": manifest.engine_build_id,
        "ruleset_hash": manifest.ruleset_hash,
        "isa_version": manifest.isa_version,
        "world_config_digest": config_hash,
        "manifest_state_hash": manifest.state_hash,
        "state_hash": sim.state_hash_hex(),
        "live_cells": sim.cells().len(),
        "births": sim.counters().births,
        "deaths": sim.counters().deaths,
        "mutations": sim.counters().mutation_events,
        "journal_records": sim.replay_log().total_records(),
        "external_matter_raw": sim.external_matter_input_raw(),
        "external_energy_raw": sim.external_energy_input_raw(),
    })
}

fn compare(repo: &WorldRepository, left: BranchId, right: BranchId) -> TreeResult<Value> {
    let pair = repo.compare_branches(left, right, DiffOptions::new(0, 0))?;
    let diff = &pair.diff;
    let ancestor = &diff.ancestor;
    let common = ancestor
        .lca_checkpoint_id
        .ok_or("Общий предок недоступен (Unavailable)")?;
    let observations = |id, name: &str| -> TreeResult<Value> {
        let (manifest, sim) = restore(repo, id)?;
        Ok(observation(id, &manifest, name, &sim))
    };
    let left = observations(diff.left.checkpoint_id, &pair.left_branch.name)?;
    let right = observations(diff.right.checkpoint_id, &pair.right_branch.name)?;
    let collections: Vec<_> = diff
        .collections
        .iter()
        .filter(|c| c.changed)
        .map(|c| {
            json!({
                "collection": c.collection.as_str(),
                "added": c.added,
                "removed": c.removed,
                "modified": c.modified,
                "metadata_changes": c.metadata.len(),
            })
        })
        .collect();
    Ok(json!({
        "schema": "vitagene.grid.compare",
        "schema_version": 1,
        "independent": false,
        "warning": PAIRED_WARNING,
        "common_ancestor_checkpoint_id": common.to_hex(),
        "common_ancestor_tick": ancestor.lca_tick,
        "common_ancestor_manifest_state_hash": ancestor.lca_state_hash,
        "same_tick": diff.left.tick == diff.right.tick,
        "state_hash_equal": left["state_hash"] == right["state_hash"],
        "manifest_state_hash_equal": diff.state_hash_equal,
        "snapshots_equal": diff.snapshots_equal,
        "changed_collections": collections,
        "left": left,
        "right": right,
    }))
}
