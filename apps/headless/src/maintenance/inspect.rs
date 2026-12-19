//! Read-only inspection, deep verify and fsck commands.

use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};
use vitagene_persistence::{
    CheckpointFilter, FsckAction, FsckIssue, FsckOptions, FsckReport, WorldRepository,
    fsck_repository,
};
use vitagene_protocol::{ManifestV1, ObjectKind};

use super::common::{
    MaintResult, Parsed, branch_json, checkpoint_json, checkpoint_reason_from_str, data_root,
    failed, open_repo, parse_bool, parse_flags, parse_u64, print_output, resolve_branch,
    resolve_checkpoint, resolve_world_dir, usage,
};

const WORLDS_HELP: &str = "\
vitagene-headless worlds <list|show|manifest> [--data-dir <dir>] [--world <id|dir>] [--json]

  list      list world repositories under <data-dir>/worlds/
  show      show one world repository summary (requires --world)
  manifest  emit a deterministic catalog manifest for one world (requires --world)";

const CHECKPOINTS_HELP: &str = "\
vitagene-headless checkpoints <list|show|manifest> --world <id|dir> [options] [--json]

  list      list checkpoints with filters:
              --branch <id|name> --tick-min <n> --tick-max <n>
              --pinned <true|false> --tag <tag> --reason <reason> --include-pruned
  show      show checkpoint summary, deep health and manifest metadata
              --checkpoint <id|prefix|tag>
  manifest  emit the canonical ManifestV1 JSON for a checkpoint
              --checkpoint <id|prefix|tag>";

const VERIFY_HELP: &str = "\
vitagene-headless verify --world <id|dir> [--full] [--checkpoint <id|prefix|tag>] [--json]

  --full   deep verification: decompress every object, decode every v1/v2
           snapshot section and check snapshot/manifest invariants;
           --checkpoint verifies one checkpoint (deep by default).
  Exit code 0 when healthy, 1 when issues are found.";

const FSCK_HELP: &str = "\
vitagene-headless fsck --world <id|dir> [--repair] [--repair-head] [--dry-run] [--json]

  (no flags)            read-only inspection (no mutation)
  --repair              rebuild missing/mismatched catalog rows from CAS manifests
  --repair --dry-run    preview repair actions without mutating anything
  --repair-head         explicitly allow branch head repair/clear (requires --repair)
  Exit code 0 when no remaining issues, 1 otherwise.";

pub(crate) fn maintenance_help() -> &'static str {
    "vitagene-headless maintenance commands:\n\
  worlds list|show|manifest ...\n\
  checkpoints list|show|manifest ...\n\
  verify --world <id|dir> [--full] [--json]\n\
  fsck --world <id|dir> [--repair] [--repair-head] [--dry-run] [--json]\n\
  gc --world <id|dir> --dry-run|--apply [--json]\n\
  retention --world <id|dir> --dry-run|--apply [--json]\n\
  backup --world <id|dir> --output <file> [--json]\n\
  restore --backup <file> --target <new-file> | --target-dir <new-dir> [--json]\n\
  quota show|set|ledger --world <id|dir> [options] [--json]\n\
  research prune --world <id|dir> --tick <n> [--dry-run] [--json]\n\
  leaderboard import|export|verify|list|pin|hall-of-fame|compare ... [--json]\n\
  pin --world <id|dir> --checkpoint <id> [--unpin] [--json]\n\
  tag --world <id|dir> --checkpoint <id> [--add <tag>]... [--remove <tag>]... [--json]\n\
  export --world <id|dir> --checkpoint <id>... --output <file.vgs> [--container v1|v2] [--json]\n\
  import --vgs <file> --world <id|dir> [options] [--json]\n\
  migrate --world <id|dir> --checkpoint <id> --target-branch <id-hex> [options] [--json]\n\
\nUse `vitagene-headless <command> --help` for details."
}

fn manifests_json(manifest: &ManifestV1) -> MaintResult<Value> {
    let checkpoint_id = manifest
        .checkpoint_id()
        .map_err(|error| failed(format!("manifest checkpoint id error: {error}")))?;
    let sections: Vec<Value> = manifest
        .sections
        .iter()
        .map(|desc| {
            let kind_name = ObjectKind::from_u16(desc.kind)
                .map(|kind| kind.name().to_owned())
                .unwrap_or_else(|_| "unknown".to_owned());
            json!({
                "kind": desc.kind,
                "kind_name": kind_name,
                "schema_version": desc.schema_version,
                "logical_key_hex": hex(&desc.logical_key),
                "object_digest": desc.object_digest.to_hex(),
                "required": desc.required,
            })
        })
        .collect();
    Ok(json!({
        "schema_version": manifest.schema_version,
        "checkpoint_id": checkpoint_id.to_hex(),
        "world_id": manifest.world_id.to_hex(),
        "branch_id": manifest.branch_id.to_hex(),
        "tick": manifest.tick,
        "sim_time_q32_32": manifest.sim_time_q32_32,
        "reasons": manifest.reasons.iter().map(|r| r.name()).collect::<Vec<_>>(),
        "parent_checkpoint_id": manifest.parent_checkpoint_id.map(|id| id.to_hex()),
        "engine_build_id": manifest.engine_build_id,
        "ruleset_hash": manifest.ruleset_hash.to_hex(),
        "isa_version": manifest.isa_version,
        "snapshot_schema_version": manifest.snapshot_schema_version,
        "determinism_profile": manifest.determinism_profile,
        "generation_metrics": {
            "population": manifest.generation_metrics.population,
            "median_birth_depth_q16_16": manifest.generation_metrics.median_birth_depth_q16_16,
            "p95_birth_depth": manifest.generation_metrics.p95_birth_depth,
            "max_birth_depth": manifest.generation_metrics.max_birth_depth,
            "median_depth_high_water_q16_16": manifest.generation_metrics.median_depth_high_water_q16_16,
            "max_depth_high_water": manifest.generation_metrics.max_depth_high_water,
        },
        "journal_cursor": {
            "segment_index": manifest.journal_cursor.segment_index,
            "record_offset": manifest.journal_cursor.record_offset,
            "sequence": manifest.journal_cursor.sequence,
        },
        "state_hash": manifest.state_hash.to_hex(),
        "sections": sections,
    }))
}

fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn issue_json(issue: &FsckIssue) -> Value {
    json!({
        "code": issue.code,
        "target": issue.target,
        "message": issue.message,
        "repairable": issue.repairable,
    })
}

fn action_json(action_value: &FsckAction) -> Value {
    json!({
        "code": action_value.code,
        "target": action_value.target,
        "detail": action_value.detail,
    })
}

fn fsck_json(report: &FsckReport) -> Value {
    json!({
        "schema": "vitagene.store-fsck",
        "schema_version": 1,
        "dry_run": report.dry_run,
        "repair": report.repair,
        "repair_heads": report.repair_heads,
        "applied": report.applied,
        "status": if report.is_ok() { "ok" } else { "issues" },
        "manifests_scanned": report.manifests_scanned,
        "manifests_valid": report.manifests_valid,
        "checkpoints_expected": report.checkpoints_expected,
        "objects_expected": report.objects_expected,
        "issues": report.issues.iter().map(issue_json).collect::<Vec<_>>(),
        "actions": report.actions.iter().map(action_json).collect::<Vec<_>>(),
        "remaining_issues": report.remaining_issues.iter().map(issue_json).collect::<Vec<_>>(),
        "quarantined_catalog": report.quarantined_catalog.as_ref().map(|p| p.display().to_string()),
    })
}

pub(crate) fn cmd_worlds(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_flags(args, &["--world"], &[], &[], true)?;
    if parsed.globals.help {
        println!("{WORLDS_HELP}");
        return Ok(0);
    }
    let action = parsed
        .positionals
        .first()
        .ok_or_else(|| usage("worlds requires an action: list, show or manifest"))?
        .as_str();
    if parsed.positionals.len() > 1 {
        return Err(usage("unexpected extra positional argument for worlds"));
    }
    match action {
        "list" => worlds_list(&parsed),
        "show" => worlds_show(&parsed),
        "manifest" => worlds_manifest(&parsed),
        other => Err(usage(format!(
            "unknown worlds action `{other}`: expected list, show or manifest"
        ))),
    }
}

fn is_repo_dir(dir: &std::path::Path) -> bool {
    dir.join("objects").is_dir() || dir.join("catalog.sqlite").is_file()
}

fn worlds_list(parsed: &Parsed) -> MaintResult<u8> {
    let root = data_root(parsed)?;
    let mut dirs: Vec<PathBuf> = Vec::new();
    let worlds_dir = root.join("worlds");
    for scan_root in [&worlds_dir, &root] {
        if !scan_root.is_dir() {
            continue;
        }
        let mut entries: Vec<PathBuf> = fs::read_dir(scan_root)
            .map_err(|error| failed(format!("failed to read {}: {error}", scan_root.display())))?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.is_dir() && is_repo_dir(path))
            .collect();
        entries.sort();
        dirs.extend(entries);
    }
    if is_repo_dir(&root) {
        dirs.push(root.clone());
    }
    dirs.sort();
    dirs.dedup();

    let mut worlds = Vec::new();
    for dir in dirs {
        let entry = match WorldRepository::open(&dir) {
            Ok(repo) => {
                let world_id = repo.catalog().world_id()?.map(|id| id.to_hex());
                let branches = repo.list_branches()?.len();
                let rows = repo.catalog().checkpoint_rows()?;
                let committed = rows
                    .iter()
                    .filter(|row| row.status == vitagene_persistence::CheckpointStatus::Committed)
                    .count();
                let pruned = rows.len() - committed;
                json!({
                    "world_dir": dir.display().to_string(),
                    "world_id": world_id,
                    "branches": branches,
                    "checkpoints_committed": committed,
                    "checkpoints_pruned": pruned,
                })
            }
            Err(error) => json!({
                "world_dir": dir.display().to_string(),
                "world_id": null,
                "error": error.to_string(),
            }),
        };
        worlds.push(entry);
    }
    let value = json!({
        "schema": "vitagene.store-worlds",
        "schema_version": 1,
        "data_dir": root.display().to_string(),
        "worlds": worlds,
    });
    print_output(&value, parsed.globals.json, || {
        println!("data_dir: {}", root.display());
        for world in &worlds {
            println!(
                "world: dir={} id={} branches={} committed={} pruned={}",
                world["world_dir"].as_str().unwrap_or(""),
                world["world_id"].as_str().unwrap_or("-"),
                world["branches"],
                world["checkpoints_committed"],
                world["checkpoints_pruned"],
            );
        }
    })?;
    Ok(0)
}

fn usage_json(repo: &WorldRepository) -> MaintResult<Value> {
    let usage = repo.storage_usage()?;
    let limits = repo.repo_limits()?;
    Ok(json!({
        "logical_bytes": usage.logical_bytes,
        "unique_raw_bytes": usage.unique_raw_bytes,
        "shared_bytes": usage.shared_bytes,
        "physical_object_bytes": usage.physical_object_bytes,
        "catalog_bytes": usage.catalog_bytes,
        "staging_bytes": usage.staging_bytes,
        "overhead_bytes": usage.overhead_bytes,
        "physical_bytes": usage.physical_bytes,
        "object_count": usage.object_count,
        "checkpoint_count": usage.checkpoint_count,
        "pruned_checkpoint_count": usage.pruned_checkpoint_count,
        "dedup_ratio": usage.dedup_ratio,
        "storage_ratio": usage.storage_ratio,
        "soft_quota_bytes": usage.soft_quota_bytes,
        "hard_quota_bytes": usage.hard_quota_bytes,
        "pressure": format!("{:?}", usage.pressure).to_ascii_lowercase(),
        "repo_limits": {
            "soft_quota_bytes": limits.soft_quota_bytes,
            "hard_quota_bytes": limits.hard_quota_bytes,
        },
    }))
}

fn worlds_show(parsed: &Parsed) -> MaintResult<u8> {
    let world = parsed.require_world()?;
    let repo = open_repo(world, parsed)?;
    let world_id = repo.catalog().world_id()?.map(|id| id.to_hex());
    let branches: Vec<Value> = repo.list_branches()?.iter().map(branch_json).collect();
    let rows = repo.catalog().checkpoint_rows()?;
    let committed = rows
        .iter()
        .filter(|row| row.status == vitagene_persistence::CheckpointStatus::Committed)
        .count();
    let pruned = rows.len() - committed;
    let value = json!({
        "schema": "vitagene.store-world",
        "schema_version": 1,
        "world_dir": repo.world_dir().display().to_string(),
        "world_id": world_id,
        "branches": branches,
        "checkpoints": {
            "total": rows.len(),
            "committed": committed,
            "pruned": pruned,
        },
        "usage": usage_json(&repo)?,
    });
    print_output(&value, parsed.globals.json, || {
        println!(
            "world: dir={} id={} branches={} checkpoints={} committed={} pruned={}",
            repo.world_dir().display(),
            world_id.as_deref().unwrap_or("-"),
            branches.len(),
            rows.len(),
            committed,
            pruned
        );
    })?;
    Ok(0)
}

fn worlds_manifest(parsed: &Parsed) -> MaintResult<u8> {
    let world = parsed.require_world()?;
    let repo = open_repo(world, parsed)?;
    let world_id = repo.catalog().world_id()?.map(|id| id.to_hex());
    let branches: Vec<Value> = repo.list_branches()?.iter().map(branch_json).collect();
    let checkpoints: Vec<Value> = repo
        .catalog()
        .checkpoint_rows()?
        .into_iter()
        .map(|row| {
            json!({
                "checkpoint_id": row.id.to_hex(),
                "branch_id": row.branch_id.to_hex(),
                "parent_id": row.parent_id.map(|id| id.to_hex()),
                "tick": row.tick,
                "state_hash": row.state_hash.to_hex(),
                "status": row.status.as_str(),
            })
        })
        .collect();
    let value = json!({
        "schema": "vitagene.store-world-manifest",
        "schema_version": 1,
        "world_id": world_id,
        "branches": branches,
        "checkpoints": checkpoints,
    });
    print_output(&value, parsed.globals.json, || {
        println!(
            "world_manifest: world_id={} branches={} checkpoints={}",
            world_id.as_deref().unwrap_or("-"),
            branches.len(),
            checkpoints.len()
        );
    })?;
    Ok(0)
}

pub(crate) fn cmd_checkpoints(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_flags(
        args,
        &[
            "--world",
            "--branch",
            "--checkpoint",
            "--tick-min",
            "--tick-max",
            "--pinned",
            "--tag",
            "--reason",
        ],
        &["--include-pruned"],
        &[],
        true,
    )?;
    if parsed.globals.help {
        println!("{CHECKPOINTS_HELP}");
        return Ok(0);
    }
    let action = parsed
        .positionals
        .first()
        .ok_or_else(|| usage("checkpoints requires an action: list, show or manifest"))?
        .as_str();
    if parsed.positionals.len() > 1 {
        return Err(usage(
            "unexpected extra positional argument for checkpoints",
        ));
    }
    match action {
        "list" => checkpoints_list(&parsed),
        "show" => checkpoints_show(&parsed),
        "manifest" => checkpoints_manifest(&parsed),
        other => Err(usage(format!(
            "unknown checkpoints action `{other}`: expected list, show or manifest"
        ))),
    }
}

fn checkpoints_list(parsed: &Parsed) -> MaintResult<u8> {
    let world = parsed.require_world()?;
    let repo = open_repo(world, parsed)?;
    let mut filter = CheckpointFilter {
        include_pruned: parsed.has("--include-pruned"),
        ..Default::default()
    };
    if let Some(branch) = parsed.value("--branch") {
        filter.branch_id = Some(resolve_branch(&repo, branch)?.id);
    }
    if let Some(value) = parsed.value("--tick-min") {
        filter.tick_min = Some(parse_u64(value, "--tick-min")?);
    }
    if let Some(value) = parsed.value("--tick-max") {
        filter.tick_max = Some(parse_u64(value, "--tick-max")?);
    }
    if let (Some(min), Some(max)) = (filter.tick_min, filter.tick_max)
        && min > max
    {
        return Err(usage("--tick-min must not exceed --tick-max"));
    }
    if let Some(value) = parsed.value("--pinned") {
        filter.pinned = Some(parse_bool(value, "--pinned")?);
    }
    filter.tag = parsed.value("--tag").map(str::to_owned);
    if let Some(value) = parsed.value("--reason") {
        filter.reason = Some(checkpoint_reason_from_str(value)?);
    }
    let list = repo.list_checkpoints(&filter)?;
    let items: Vec<Value> = list.iter().map(checkpoint_json).collect();
    let value = json!({
        "schema": "vitagene.store-checkpoints",
        "schema_version": 1,
        "world_dir": repo.world_dir().display().to_string(),
        "count": items.len(),
        "checkpoints": items,
    });
    print_output(&value, parsed.globals.json, || {
        for item in &items {
            println!(
                "checkpoint: id={} branch={} tick={} status={} pinned={} tags={}",
                item["checkpoint_id"].as_str().unwrap_or(""),
                item["branch_id"].as_str().unwrap_or(""),
                item["tick"],
                item["status"].as_str().unwrap_or(""),
                item["pinned"],
                item["tags"]
                    .as_array()
                    .map(|tags| tags
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(","))
                    .unwrap_or_default(),
            );
        }
    })?;
    Ok(0)
}

fn checkpoint_selector_required(parsed: &Parsed) -> MaintResult<&str> {
    parsed.require_value("--checkpoint")
}

fn health_json(health: &vitagene_persistence::CheckpointHealth) -> Value {
    json!({
        "checkpoint_id": health.id.to_hex(),
        "status": health.status.as_str(),
        "healthy": health.healthy,
        "manifest_present": health.manifest_present,
        "manifest_valid": health.manifest_valid,
        "objects_total": health.objects_total,
        "objects_ok": health.objects_ok,
        "missing_objects": health.missing_objects.iter().map(|d| d.to_hex()).collect::<Vec<_>>(),
        "corrupt_objects": health.corrupt_objects.iter().map(|c| json!({
            "digest": c.digest.to_hex(),
            "reason": c.reason,
        })).collect::<Vec<_>>(),
        "issues": health.issues,
    })
}

fn checkpoints_show(parsed: &Parsed) -> MaintResult<u8> {
    let world = parsed.require_world()?;
    let repo = open_repo(world, parsed)?;
    let selector = checkpoint_selector_required(parsed)?;
    let id = resolve_checkpoint(&repo, selector)?;
    let all = repo.list_checkpoints(&CheckpointFilter {
        include_pruned: true,
        ..Default::default()
    })?;
    let summary = all
        .iter()
        .find(|summary| summary.id == id)
        .ok_or_else(|| failed(format!("checkpoint {id} not found in catalog")))?;
    let health = repo.verify_checkpoint(id)?;
    let manifest = repo
        .load_manifest(id)
        .ok()
        .map(|manifest| manifests_json(&manifest))
        .transpose()?;
    let value = json!({
        "schema": "vitagene.store-checkpoint",
        "schema_version": 1,
        "world_dir": repo.world_dir().display().to_string(),
        "checkpoint": checkpoint_json(summary),
        "health": health_json(&health),
        "manifest": manifest,
    });
    print_output(&value, parsed.globals.json, || {
        println!(
            "checkpoint: id={} tick={} healthy={} objects={}/{}",
            summary.id, summary.tick, health.healthy, health.objects_ok, health.objects_total
        );
    })?;
    Ok(0)
}

fn checkpoints_manifest(parsed: &Parsed) -> MaintResult<u8> {
    let world = parsed.require_world()?;
    let repo = open_repo(world, parsed)?;
    let selector = checkpoint_selector_required(parsed)?;
    let id = resolve_checkpoint(&repo, selector)?;
    let manifest = repo.load_manifest(id)?;
    let manifest_value = manifests_json(&manifest)?;
    let value = json!({
        "schema": "vitagene.store-checkpoint-manifest",
        "schema_version": 1,
        "world_dir": repo.world_dir().display().to_string(),
        "checkpoint_id": id.to_hex(),
        "manifest": manifest_value,
    });
    print_output(&value, parsed.globals.json, || {
        println!(
            "manifest: checkpoint={} world={} branch={} tick={} sections={}",
            id,
            manifest.world_id,
            manifest.branch_id,
            manifest.tick,
            manifest.sections.len()
        );
    })?;
    Ok(0)
}

pub(crate) fn cmd_verify(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_flags(args, &["--world", "--checkpoint"], &["--full"], &[], false)?;
    if parsed.globals.help {
        println!("{VERIFY_HELP}");
        return Ok(0);
    }
    let world = parsed.require_world()?;
    let repo = open_repo(world, &parsed)?;
    if let Some(selector) = parsed.value("--checkpoint") {
        let id = resolve_checkpoint(&repo, selector)?;
        let health = repo.verify_checkpoint(id)?;
        let value = json!({
            "schema": "vitagene.store-verify-checkpoint",
            "schema_version": 1,
            "world_dir": repo.world_dir().display().to_string(),
            "status": if health.healthy { "ok" } else { "failed" },
            "checkpoint": health_json(&health),
        });
        print_output(&value, parsed.globals.json, || {
            println!(
                "verify_checkpoint: id={} healthy={} objects={}/{}",
                id, health.healthy, health.objects_ok, health.objects_total
            );
        })?;
        return Ok(if health.healthy { 0 } else { 1 });
    }
    let full = parsed.has("--full");
    let report = repo.verify(full)?;
    let value = json!({
        "schema": "vitagene.store-verify",
        "schema_version": 1,
        "world_dir": repo.world_dir().display().to_string(),
        "full": report.full,
        "status": if report.is_ok() { "ok" } else { "failed" },
        "objects_checked": report.objects_checked,
        "sections_checked": report.sections_checked,
        "checkpoints_checked": report.checkpoints_checked,
        "missing_objects": report.missing_objects.iter().map(|d| d.to_hex()).collect::<Vec<_>>(),
        "corrupt_objects": report.corrupt_objects.iter().map(|c| json!({
            "digest": c.digest.to_hex(),
            "reason": c.reason,
        })).collect::<Vec<_>>(),
        "catalog_issues": report.catalog_issues,
        "closure_issues": report.closure_issues,
        "snapshot_issues": report.snapshot_issues,
    });
    print_output(&value, parsed.globals.json, || {
        println!(
            "verify: full={} status={} objects={} sections={} checkpoints={} missing={} corrupt={} catalog_issues={} closure_issues={} snapshot_issues={}",
            report.full,
            if report.is_ok() { "ok" } else { "failed" },
            report.objects_checked,
            report.sections_checked,
            report.checkpoints_checked,
            report.missing_objects.len(),
            report.corrupt_objects.len(),
            report.catalog_issues.len(),
            report.closure_issues.len(),
            report.snapshot_issues.len(),
        );
    })?;
    Ok(if report.is_ok() { 0 } else { 1 })
}

pub(crate) fn cmd_fsck(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_flags(
        args,
        &["--world"],
        &["--repair", "--repair-head", "--dry-run"],
        &[],
        false,
    )?;
    if parsed.globals.help {
        println!("{FSCK_HELP}");
        return Ok(0);
    }
    let world = parsed.require_world()?;
    let repair = parsed.has("--repair");
    let repair_heads = parsed.has("--repair-head");
    if repair_heads && !repair {
        return Err(usage("--repair-head requires --repair"));
    }
    let dry_run = parsed.has("--dry-run") || !repair;
    let options = FsckOptions {
        dry_run,
        repair,
        repair_heads,
    };
    let dir = resolve_world_dir(world, &parsed)?;
    if !dir.is_dir() {
        return Err(failed(format!(
            "world repository not found at {}",
            dir.display()
        )));
    }
    let report = fsck_repository(&dir, &options)?;
    let value = fsck_json(&report);
    print_output(&value, parsed.globals.json, || {
        println!(
            "fsck: applied={} status={} manifests_valid={}/{} checkpoints_expected={} objects_expected={} issues={} actions={} remaining={}",
            report.applied,
            if report.is_ok() { "ok" } else { "issues" },
            report.manifests_valid,
            report.manifests_scanned,
            report.checkpoints_expected,
            report.objects_expected,
            report.issues.len(),
            report.actions.len(),
            report.remaining_issues.len(),
        );
    })?;
    Ok(if report.is_ok() { 0 } else { 1 })
}
