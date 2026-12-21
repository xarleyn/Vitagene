//! Mutating store maintenance commands: GC, retention, backup/restore,
//! quota, research prune, pins/tags, VGS export/import and migration.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use vitagene_persistence::{
    CATALOG_FILENAME, DEFAULT_GC_GRACE_PERIOD_SECS, DEFAULT_STAGING_MAX_AGE_SECS, GcOptions,
    ImportCollisionPolicy, ImportHeadPolicy, MigrationV1ToV2Request, RESEARCH_ARTIFACT_QUOTA_SCOPE,
    RESEARCH_ARTIFACT_QUOTA_UNIT, ResearchArtifactStore, RetentionPolicy, SidecarContext,
    VgsContainerVersion, VgsExportSummary, VgsImportOptions, WorldRepository,
    restore_catalog_backup,
};
use vitagene_protocol::dto::TopologyV1;
use vitagene_protocol::{BranchId, V1ToV2MigrationPolicy, WorldSnapshotV2};

use super::common::{
    MaintResult, Parsed, failed, open_repo, parse_flags, parse_i64, parse_u64, print_output,
    resolve_branch, resolve_checkpoint, resolve_world_dir, usage,
};

const GC_HELP: &str = "\
vitagene-headless gc --world <id|dir> --dry-run|--apply [options] [--json]

  --grace-secs <n>           unmarked object grace period (default 86400)
  --staging-max-age-secs <n> stale staging age threshold (default 86400)
  --now <unix>               evaluation time override
  --no-staging               skip stale staging cleanup";

const RETENTION_HELP: &str = "\
vitagene-headless retention --world <id|dir> --dry-run|--apply [options] [--json]

  --now <unix>                      evaluation time override
  --latest-autosaves <n>            latest autosaves per branch (default 10)
  --max-unpinned-milestones <n>     unpinned milestone cap per branch (default 20)
  --hourly-window-secs <n>          hourly thinning window
  --daily-window-secs <n>           daily thinning window
  --weekly-window-secs <n>          weekly thinning window
  --hourly-bucket-secs <n>          hourly bucket width
  --daily-bucket-secs <n>           daily bucket width
  --weekly-bucket-secs <n>          weekly bucket width";

const BACKUP_HELP: &str = "\
vitagene-headless backup --world <id|dir> --output <new-catalog-file> [--json]

  Writes a verified VACUUM INTO catalog backup to a new destination path.";

const RESTORE_HELP: &str = "\
vitagene-headless restore --backup <file> (--target <new-file> | --target-dir <new-dir> | --world <new-dir>) [--json]

  Restores a verified catalog backup only to a new path; existing targets
  (including a live catalog) are rejected.";

const QUOTA_HELP: &str = "\
vitagene-headless quota <show|set|ledger> --world <id|dir> [options] [--json]

  --scope <s>   quota scope (default research_artifacts)
  --unit <u>    quota unit (default bytes)
  show          show the account, all accounts and repository storage usage
  set           set persisted account limits: --soft <n|none> --hard <n|none>
  ledger        list append-ordered quota ledger entries (optional --limit <n>)";

const RESEARCH_HELP: &str = "\
vitagene-headless research prune --world <id|dir> --tick <n> [--branch <id|name>] [--dry-run] [--json]

  Prunes expired unpinned research metadata and unreferenced artifact blobs.
  --dry-run previews counts/bytes/quota refund without mutating anything.";

const PIN_HELP: &str = "\
vitagene-headless pin --world <id|dir> --checkpoint <id|prefix|tag> [--unpin] [--json]";

const TAG_HELP: &str = "\
vitagene-headless tag --world <id|dir> --checkpoint <id|prefix|tag>
                      [--add <tag>]... [--remove <tag>]... [--list] [--json]";

const EXPORT_HELP: &str = "\
vitagene-headless export --world <id|dir> --checkpoint <id|prefix|tag>... --output <file.vgs>
                         [--container v1|v2] [--json]

  Exports the transitive checkpoint closure to a portable .vgs container.
  Container v2 is the default and supports both v1 and v2 snapshot roots.";

const IMPORT_HELP: &str = "\
vitagene-headless import --vgs <file.vgs> --world <id|dir> [options] [--json]

  --collision fail|skip      duplicate world/branch/checkpoint policy (default fail)
  --head never|fill|replace  existing branch head policy (default never)
  --created-at <unix>        deterministic catalog created_at override
  --compression-level <n>    Zstd level for newly stored objects";

const MIGRATE_HELP: &str = "\
vitagene-headless migrate --world <id|dir> --checkpoint <v1-id|prefix|tag>
                          --target-branch <32-hex> [options] [--json]

  --branch-name <name>   target branch name (default migrated-<branch-id>)
  --engine-build <str>   engine build id recorded in target manifest
  --tag <tag>            tag for target checkpoint (repeatable)
  --created-at <unix>    deterministic created_at override
  --pinned               pin target checkpoint
  --dry-run              compute target id/state hash without mutating";

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn require_apply_mode(parsed: &Parsed) -> MaintResult<bool> {
    let dry_run = parsed.has("--dry-run");
    let apply = parsed.has("--apply");
    match (dry_run, apply) {
        (true, false) => Ok(true),
        (false, true) => Ok(false),
        (true, true) => Err(usage("--dry-run and --apply are mutually exclusive")),
        (false, false) => Err(usage("exactly one of --dry-run or --apply is required")),
    }
}

fn plan_candidate_json(objects: &[vitagene_persistence::GcObjectCandidate]) -> Vec<Value> {
    objects
        .iter()
        .map(|candidate| {
            json!({
                "digest": candidate.digest.to_hex(),
                "stored_bytes": candidate.stored_bytes,
                "age_secs": candidate.age_secs,
            })
        })
        .collect()
}

fn staging_candidate_json(files: &[vitagene_persistence::StagingFileCandidate]) -> Vec<Value> {
    files
        .iter()
        .map(|file| {
            json!({
                "path": file.path.display().to_string(),
                "bytes": file.bytes,
                "age_secs": file.age_secs,
            })
        })
        .collect()
}

pub(crate) fn cmd_gc(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_flags(
        args,
        &["--world", "--grace-secs", "--staging-max-age-secs", "--now"],
        &["--dry-run", "--apply", "--no-staging"],
        &[],
        false,
    )?;
    if parsed.globals.help {
        println!("{GC_HELP}");
        return Ok(0);
    }
    let dry_run = require_apply_mode(&parsed)?;
    let world = parsed.require_world()?;
    let repo = open_repo(world, &parsed)?;
    let now_unix = match parsed.value("--now") {
        Some(value) => parse_i64(value, "--now")?,
        None => now_unix(),
    };
    let grace_period_secs = match parsed.value("--grace-secs") {
        Some(value) => parse_i64(value, "--grace-secs")?,
        None => DEFAULT_GC_GRACE_PERIOD_SECS,
    };
    let staging_max_age_secs = match parsed.value("--staging-max-age-secs") {
        Some(value) => parse_i64(value, "--staging-max-age-secs")?,
        None => DEFAULT_STAGING_MAX_AGE_SECS,
    };
    let options = GcOptions {
        now_unix,
        grace_period_secs,
        staging_max_age_secs,
        clean_staging: !parsed.has("--no-staging"),
    };
    let report = if dry_run {
        repo.gc_dry_run(&options)?
    } else {
        repo.gc_apply(&options)?
    };
    let plan = &report.plan;
    let ok = report.errors.is_empty()
        && plan.missing_referenced_objects.is_empty()
        && plan.corrupt_referenced_objects.is_empty();
    let value = json!({
        "schema": "vitagene.store-gc",
        "schema_version": 1,
        "world_dir": repo.world_dir().display().to_string(),
        "dry_run": report.dry_run,
        "status": if ok { "ok" } else { "issues" },
        "now_unix": plan.now_unix,
        "grace_period_secs": plan.grace_period_secs,
        "active_leases": plan.active_leases.iter().map(|id| id.as_str().to_owned()).collect::<Vec<_>>(),
        "lease_pins_all_objects": plan.lease_pins_all_objects,
        "mark_roots": plan.mark_roots.iter().map(|id| id.to_hex()).collect::<Vec<_>>(),
        "marked_object_count": plan.marked_object_count(),
        "marked_bytes": plan.marked_bytes,
        "grace_kept_objects": plan.grace_kept_objects.iter().map(|d| d.to_hex()).collect::<Vec<_>>(),
        "grace_kept_bytes": plan.grace_kept_bytes,
        "sweep_objects": plan_candidate_json(&plan.sweep_objects),
        "sweep_bytes": plan.sweep_bytes,
        "stale_staging_files": staging_candidate_json(&plan.stale_staging_files),
        "stale_staging_bytes": plan.stale_staging_bytes,
        "missing_referenced_objects": plan.missing_referenced_objects.iter().map(|d| d.to_hex()).collect::<Vec<_>>(),
        "corrupt_referenced_objects": plan.corrupt_referenced_objects.iter().map(|c| json!({
            "digest": c.digest.to_hex(),
            "reason": c.reason,
        })).collect::<Vec<_>>(),
        "swept_objects": report.swept_objects.iter().map(|d| d.to_hex()).collect::<Vec<_>>(),
        "swept_bytes": report.swept_bytes,
        "catalog_rows_removed": report.catalog_rows_removed,
        "cleaned_staging_files": report.cleaned_staging_files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "cleaned_staging_bytes": report.cleaned_staging_bytes,
        "errors": report.errors,
    });
    print_output(&value, parsed.globals.json, || {
        println!(
            "gc: dry_run={} status={} sweep_objects={} sweep_bytes={} staging_files={} errors={}",
            report.dry_run,
            if ok { "ok" } else { "issues" },
            plan.sweep_object_count(),
            plan.sweep_bytes,
            plan.stale_staging_files.len(),
            report.errors.len(),
        );
    })?;
    Ok(if ok { 0 } else { 1 })
}

fn retention_policy(parsed: &Parsed) -> MaintResult<RetentionPolicy> {
    let mut policy = RetentionPolicy::default();
    if let Some(value) = parsed.value("--latest-autosaves") {
        policy.latest_autosaves_per_branch =
            usize::try_from(parse_u64(value, "--latest-autosaves")?)
                .map_err(|_| usage("--latest-autosaves is out of range"))?;
    }
    if let Some(value) = parsed.value("--max-unpinned-milestones") {
        policy.max_unpinned_milestones_per_branch =
            usize::try_from(parse_u64(value, "--max-unpinned-milestones")?)
                .map_err(|_| usage("--max-unpinned-milestones is out of range"))?;
    }
    if let Some(value) = parsed.value("--hourly-window-secs") {
        policy.hourly_window_secs = parse_i64(value, "--hourly-window-secs")?;
    }
    if let Some(value) = parsed.value("--daily-window-secs") {
        policy.daily_window_secs = parse_i64(value, "--daily-window-secs")?;
    }
    if let Some(value) = parsed.value("--weekly-window-secs") {
        policy.weekly_window_secs = parse_i64(value, "--weekly-window-secs")?;
    }
    if let Some(value) = parsed.value("--hourly-bucket-secs") {
        policy.hourly_bucket_secs = parse_i64(value, "--hourly-bucket-secs")?;
    }
    if let Some(value) = parsed.value("--daily-bucket-secs") {
        policy.daily_bucket_secs = parse_i64(value, "--daily-bucket-secs")?;
    }
    if let Some(value) = parsed.value("--weekly-bucket-secs") {
        policy.weekly_bucket_secs = parse_i64(value, "--weekly-bucket-secs")?;
    }
    Ok(policy)
}

fn usage_json(usage: &vitagene_persistence::StorageUsage) -> Value {
    json!({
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
    })
}

pub(crate) fn cmd_retention(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_flags(
        args,
        &[
            "--world",
            "--now",
            "--latest-autosaves",
            "--max-unpinned-milestones",
            "--hourly-window-secs",
            "--daily-window-secs",
            "--weekly-window-secs",
            "--hourly-bucket-secs",
            "--daily-bucket-secs",
            "--weekly-bucket-secs",
        ],
        &["--dry-run", "--apply"],
        &[],
        false,
    )?;
    if parsed.globals.help {
        println!("{RETENTION_HELP}");
        return Ok(0);
    }
    let dry_run = require_apply_mode(&parsed)?;
    let world = parsed.require_world()?;
    let repo = open_repo(world, &parsed)?;
    let policy = retention_policy(&parsed)?;
    let now_unix = match parsed.value("--now") {
        Some(value) => parse_i64(value, "--now")?,
        None => now_unix(),
    };
    let report = repo.apply_retention(&policy, now_unix, dry_run)?;
    let plan = &report.plan;
    let decisions: Vec<Value> = plan
        .decisions
        .iter()
        .map(|decision| {
            json!({
                "checkpoint_id": decision.checkpoint_id.to_hex(),
                "branch_id": decision.branch_id.to_hex(),
                "tick": decision.tick,
                "created_at": decision.created_at,
                "pinned": decision.pinned,
                "reasons": decision.reasons.iter().map(|r| r.name()).collect::<Vec<_>>(),
                "keep": decision.keep,
                "keep_rules": decision.keep_rules.iter().map(|r| format!("{r:?}")).collect::<Vec<_>>(),
                "protections": decision.protections.iter().map(|p| format!("{p:?}")).collect::<Vec<_>>(),
            })
        })
        .collect();
    let protected_excess = json!({
        "checkpoints": plan.protected_excess.checkpoints.iter().map(|id| id.to_hex()).collect::<Vec<_>>(),
        "logical_bytes": plan.protected_excess.logical_bytes,
        "entries": plan.protected_excess.entries.iter().map(|entry| json!({
            "checkpoint_id": entry.checkpoint_id.to_hex(),
            "branch_id": entry.branch_id.to_hex(),
            "created_at": entry.created_at,
            "protections": entry.protections.iter().map(|p| format!("{p:?}")).collect::<Vec<_>>(),
            "logical_bytes": entry.logical_bytes,
        })).collect::<Vec<_>>(),
    });
    let value = json!({
        "schema": "vitagene.store-retention",
        "schema_version": 1,
        "world_dir": repo.world_dir().display().to_string(),
        "dry_run": report.dry_run,
        "now_unix": plan.now_unix,
        "decisions": decisions,
        "prune_candidates": plan.prune_candidates.iter().map(|id| id.to_hex()).collect::<Vec<_>>(),
        "protected_excess": protected_excess,
        "pruned": report.pruned.iter().map(|id| id.to_hex()).collect::<Vec<_>>(),
        "usage": usage_json(&plan.usage),
        "usage_after": report.usage_after.as_ref().map(usage_json),
        "policy": {
            "latest_autosaves_per_branch": policy.latest_autosaves_per_branch,
            "max_unpinned_milestones_per_branch": policy.max_unpinned_milestones_per_branch,
            "protect_tagged": policy.protect_tagged,
            "hourly_window_secs": policy.hourly_window_secs,
            "hourly_bucket_secs": policy.hourly_bucket_secs,
            "daily_window_secs": policy.daily_window_secs,
            "daily_bucket_secs": policy.daily_bucket_secs,
            "weekly_window_secs": policy.weekly_window_secs,
            "weekly_bucket_secs": policy.weekly_bucket_secs,
        },
    });
    print_output(&value, parsed.globals.json, || {
        println!(
            "retention: dry_run={} prune_candidates={} pruned={} protected_excess={}",
            report.dry_run,
            plan.prune_candidates.len(),
            report.pruned.len(),
            plan.protected_excess.checkpoints.len(),
        );
    })?;
    Ok(0)
}

pub(crate) fn cmd_backup(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_flags(args, &["--world", "--output"], &[], &[], false)?;
    if parsed.globals.help {
        println!("{BACKUP_HELP}");
        return Ok(0);
    }
    let world = parsed.require_world()?;
    let output = parsed.require_value("--output")?;
    let repo = open_repo(world, &parsed)?;
    let info = repo.backup_catalog(Path::new(output))?;
    let value = json!({
        "schema": "vitagene.store-backup",
        "schema_version": 1,
        "destination": info.destination.display().to_string(),
        "catalog_schema_version": info.schema_version,
        "size_bytes": info.size_bytes,
        "created_at": info.created_at,
    });
    print_output(&value, parsed.globals.json, || {
        println!(
            "backup: destination={} size_bytes={} schema_version={}",
            info.destination.display(),
            info.size_bytes,
            info.schema_version,
        );
    })?;
    Ok(0)
}

pub(crate) fn cmd_restore(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_flags(
        args,
        &["--backup", "--target", "--target-dir", "--world"],
        &[],
        &[],
        false,
    )?;
    if parsed.globals.help {
        println!("{RESTORE_HELP}");
        return Ok(0);
    }
    let backup = parsed.require_value("--backup")?;
    let target = match (
        parsed.value("--target"),
        parsed.value("--target-dir"),
        parsed.value("--world"),
    ) {
        (Some(target), None, None) => PathBuf::from(target),
        (None, Some(dir), None) => Path::new(dir).join(CATALOG_FILENAME),
        (None, None, Some(world)) => resolve_world_dir(world, &parsed)?.join(CATALOG_FILENAME),
        (None, None, None) => {
            return Err(usage(
                "restore requires --target <new-file>, --target-dir <new-dir> or --world <new-dir>",
            ));
        }
        _ => {
            return Err(usage(
                "--target, --target-dir and --world are mutually exclusive for restore",
            ));
        }
    };
    let info = restore_catalog_backup(Path::new(backup), &target)?;
    let value = json!({
        "schema": "vitagene.store-restore",
        "schema_version": 1,
        "destination": info.destination.display().to_string(),
        "catalog_schema_version": info.schema_version,
        "size_bytes": info.size_bytes,
        "created_at": info.created_at,
    });
    print_output(&value, parsed.globals.json, || {
        println!(
            "restore: destination={} size_bytes={} schema_version={}",
            info.destination.display(),
            info.size_bytes,
            info.schema_version,
        );
    })?;
    Ok(0)
}

fn account_json(account: &vitagene_persistence::QuotaAccount) -> Value {
    json!({
        "scope": account.scope,
        "unit": account.unit,
        "consumed": account.consumed,
        "reserved": account.reserved,
        "committed": account.committed().ok(),
        "soft_limit": account.soft_limit,
        "hard_limit": account.hard_limit,
        "soft_limit_exceeded": account.soft_limit_exceeded(),
        "updated_at": account.updated_at,
    })
}

fn parse_optional_limit(value: &str, flag: &str) -> MaintResult<Option<u64>> {
    if value.eq_ignore_ascii_case("none") || value.eq_ignore_ascii_case("null") {
        Ok(None)
    } else {
        Ok(Some(parse_u64(value, flag)?))
    }
}

pub(crate) fn cmd_quota(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_flags(
        args,
        &[
            "--world", "--scope", "--unit", "--soft", "--hard", "--limit",
        ],
        &[],
        &[],
        true,
    )?;
    if parsed.globals.help {
        println!("{QUOTA_HELP}");
        return Ok(0);
    }
    let action = parsed
        .positionals
        .first()
        .ok_or_else(|| usage("quota requires an action: show, set or ledger"))?
        .as_str();
    if parsed.positionals.len() > 1 {
        return Err(usage("unexpected extra positional argument for quota"));
    }
    let world = parsed.require_world()?;
    let repo = open_repo(world, &parsed)?;
    let scope = parsed
        .value("--scope")
        .unwrap_or(RESEARCH_ARTIFACT_QUOTA_SCOPE);
    let unit = parsed
        .value("--unit")
        .unwrap_or(RESEARCH_ARTIFACT_QUOTA_UNIT);
    match action {
        "show" => {
            let catalog = repo.catalog();
            let quota = catalog.get_quota_account(scope, unit)?;
            let accounts: Vec<Value> = catalog
                .list_quota_accounts()?
                .iter()
                .map(account_json)
                .collect();
            let limits = repo.repo_limits()?;
            let value = json!({
                "schema": "vitagene.store-quota",
                "schema_version": 1,
                "world_dir": repo.world_dir().display().to_string(),
                "scope": scope,
                "unit": unit,
                "account": account_json(&quota),
                "accounts": accounts,
                "storage_usage": usage_json(&repo.storage_usage()?),
                "repo_limits": {
                    "soft_quota_bytes": limits.soft_quota_bytes,
                    "hard_quota_bytes": limits.hard_quota_bytes,
                },
            });
            print_output(&value, parsed.globals.json, || {
                // Only the requested labels and public storage counters belong in the summary.
                let usage = &value["account"];
                println!(
                    "quota: scope={scope} unit={unit} consumed={} reserved={} soft={:?} hard={:?}",
                    usage["consumed"],
                    usage["reserved"],
                    usage["soft_limit"].as_u64(),
                    usage["hard_limit"].as_u64(),
                );
            })?;
            Ok(0)
        }
        "set" => {
            let soft_arg = parsed.value("--soft");
            let hard_arg = parsed.value("--hard");
            if soft_arg.is_none() && hard_arg.is_none() {
                return Err(usage("quota set requires --soft and/or --hard"));
            }
            let current = repo.catalog().get_quota_account(scope, unit)?;
            let soft_limit = match soft_arg {
                Some(value) => parse_optional_limit(value, "--soft")?,
                None => current.soft_limit,
            };
            let hard_limit = match hard_arg {
                Some(value) => parse_optional_limit(value, "--hard")?,
                None => current.hard_limit,
            };
            let quota = repo
                .catalog()
                .set_quota_limits(scope, unit, soft_limit, hard_limit)?;
            let value = json!({
                "schema": "vitagene.store-quota-set",
                "schema_version": 1,
                "account": account_json(&quota),
            });
            print_output(&value, parsed.globals.json, || {
                let limits = &value["account"];
                println!(
                    "quota_set: scope={scope} unit={unit} soft={:?} hard={:?}",
                    limits["soft_limit"].as_u64(),
                    limits["hard_limit"].as_u64(),
                );
            })?;
            Ok(0)
        }
        "ledger" => {
            let mut entries = repo.catalog().list_quota_ledger(scope, unit)?;
            if let Some(value) = parsed.value("--limit") {
                let limit = usize::try_from(parse_u64(value, "--limit")?)
                    .map_err(|_| usage("--limit is out of range"))?;
                if entries.len() > limit {
                    entries = entries.split_off(entries.len() - limit);
                }
            }
            let serialized: Vec<Value> = entries
                .iter()
                .map(|entry| {
                    json!({
                        "entry_id": entry.entry_id,
                        "scope": entry.scope,
                        "unit": entry.unit,
                        "operation": entry.operation,
                        "amount": entry.amount,
                        "delta_consumed": entry.delta_consumed,
                        "delta_reserved": entry.delta_reserved,
                        "consumed_after": entry.consumed_after,
                        "reserved_after": entry.reserved_after,
                        "context": {
                            "world_id": entry.context.world_id.to_hex(),
                            "branch_id": entry.context.branch_id.to_hex(),
                            "tick": entry.context.tick,
                            "phase": entry.context.phase,
                            "command_seq": entry.context.command_seq,
                        },
                        "idempotency_key": entry.idempotency_key,
                        "created_at": entry.created_at,
                    })
                })
                .collect();
            let value = json!({
                "schema": "vitagene.store-quota-ledger",
                "schema_version": 1,
                "scope": scope,
                "unit": unit,
                "entries": serialized,
            });
            print_output(&value, parsed.globals.json, || {
                for entry in &serialized {
                    println!(
                        "ledger: id={} op={} amount={} consumed_after={} reserved_after={}",
                        entry["entry_id"],
                        entry["operation"].as_str().unwrap_or(""),
                        entry["amount"],
                        entry["consumed_after"],
                        entry["reserved_after"],
                    );
                }
            })?;
            Ok(0)
        }
        other => Err(usage(format!(
            "unknown quota action `{other}`: expected show, set or ledger"
        ))),
    }
}

fn research_report_json(
    metadata: &vitagene_persistence::ResearchPruneReport,
    objects_removed: u64,
    bytes_freed: u64,
    objects_retained: u64,
    quota_refunded: u64,
    dry_run: bool,
    at_tick: u64,
) -> Value {
    json!({
        "schema": "vitagene.store-research-prune",
        "schema_version": 1,
        "dry_run": dry_run,
        "at_tick": at_tick,
        "metadata": {
            "jobs_removed": metadata.jobs_removed,
            "artifacts_removed": metadata.artifacts_removed,
            "pinned_retained": metadata.pinned_retained,
        },
        "jobs_removed": metadata.jobs_removed,
        "artifacts_removed": metadata.artifacts_removed,
        "pinned_retained": metadata.pinned_retained,
        "objects_removed": objects_removed,
        "bytes_freed": bytes_freed,
        "objects_retained": objects_retained,
        "quota_refunded": quota_refunded,
    })
}

pub(crate) fn cmd_research(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_flags(
        args,
        &["--world", "--tick", "--branch"],
        &["--dry-run"],
        &[],
        true,
    )?;
    if parsed.globals.help {
        println!("{RESEARCH_HELP}");
        return Ok(0);
    }
    let action = parsed
        .positionals
        .first()
        .ok_or_else(|| usage("research requires an action: prune"))?
        .as_str();
    if parsed.positionals.len() > 1 {
        return Err(usage("unexpected extra positional argument for research"));
    }
    if action != "prune" {
        return Err(usage(format!(
            "unknown research action `{action}`: expected prune"
        )));
    }
    let world = parsed.require_world()?;
    let tick = parse_u64(parsed.require_value("--tick")?, "--tick")?;
    let repo = open_repo(world, &parsed)?;
    let world_id = repo
        .catalog()
        .world_id()?
        .ok_or_else(|| failed("world is not registered in the catalog"))?;
    let branch_id = if let Some(selector) = parsed.value("--branch") {
        resolve_branch(&repo, selector)?.id
    } else {
        repo.list_branches()?
            .first()
            .map(|branch| branch.id)
            .unwrap_or_else(|| BranchId::from_bytes([0u8; 16]))
    };
    let context = SidecarContext::new(world_id, branch_id, tick, "maintenance", 0)?;
    let dry_run = parsed.has("--dry-run");
    if dry_run {
        let store = ResearchArtifactStore::open_existing(repo.world_dir())?;
        let report = store.preview_prune_expired(repo.catalog(), tick)?;
        let value = research_report_json(
            &report.metadata,
            report.objects_removed,
            report.bytes_freed,
            report.objects_retained,
            report.quota_refunded,
            true,
            tick,
        );
        print_output(&value, parsed.globals.json, || {
            println!(
                "research_prune: dry_run=true jobs={} artifacts={} objects_removed={} bytes_freed={}",
                report.metadata.jobs_removed,
                report.metadata.artifacts_removed,
                report.objects_removed,
                report.bytes_freed,
            );
        })?;
        return Ok(0);
    }
    let store = ResearchArtifactStore::open(repo.world_dir())?;
    let report = store.prune_expired(repo.catalog(), tick, &context)?;
    let value = research_report_json(
        &report.metadata,
        report.objects_removed,
        report.bytes_freed,
        report.objects_retained,
        report.quota_refunded,
        false,
        tick,
    );
    print_output(&value, parsed.globals.json, || {
        println!(
            "research_prune: dry_run=false jobs={} artifacts={} objects_removed={} bytes_freed={}",
            report.metadata.jobs_removed,
            report.metadata.artifacts_removed,
            report.objects_removed,
            report.bytes_freed,
        );
    })?;
    Ok(0)
}

pub(crate) fn cmd_pin(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_flags(args, &["--world", "--checkpoint"], &["--unpin"], &[], false)?;
    if parsed.globals.help {
        println!("{PIN_HELP}");
        return Ok(0);
    }
    let world = parsed.require_world()?;
    let selector = parsed.require_value("--checkpoint")?;
    let repo = open_repo(world, &parsed)?;
    let id = resolve_checkpoint(&repo, selector)?;
    let pinned = !parsed.has("--unpin");
    repo.set_pinned(id, pinned)?;
    let value = json!({
        "schema": "vitagene.store-pin",
        "schema_version": 1,
        "checkpoint_id": id.to_hex(),
        "pinned": pinned,
    });
    print_output(&value, parsed.globals.json, || {
        println!("pin: checkpoint={id} pinned={pinned}");
    })?;
    Ok(0)
}

pub(crate) fn cmd_tag(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_flags(
        args,
        &["--world", "--checkpoint", "--add", "--remove"],
        &["--list"],
        &["--add", "--remove"],
        false,
    )?;
    if parsed.globals.help {
        println!("{TAG_HELP}");
        return Ok(0);
    }
    let world = parsed.require_world()?;
    let selector = parsed.require_value("--checkpoint")?;
    let repo = open_repo(world, &parsed)?;
    let id = resolve_checkpoint(&repo, selector)?;
    let mut added = Vec::new();
    let mut removed = Vec::new();
    for tag in parsed.values("--add") {
        repo.add_tag(id, tag)?;
        added.push(tag.clone());
    }
    for tag in parsed.values("--remove") {
        let existed = repo.remove_tag(id, tag)?;
        removed.push(json!({"tag": tag, "removed": existed}));
    }
    let tags = repo.list_tags(id)?;
    let value = json!({
        "schema": "vitagene.store-tag",
        "schema_version": 1,
        "checkpoint_id": id.to_hex(),
        "added": added,
        "removed": removed,
        "tags": tags,
    });
    print_output(&value, parsed.globals.json, || {
        println!("tag: checkpoint={id} tags={}", tags.join(","));
    })?;
    Ok(0)
}

fn export_summary_json(summary: &VgsExportSummary, container: &str) -> Value {
    json!({
        "schema": "vitagene.store-export",
        "schema_version": 1,
        "output": summary.output.display().to_string(),
        "container": container,
        "root_count": summary.root_count,
        "object_count": summary.object_count,
        "total_bytes": summary.total_bytes,
        "index_length": summary.index_length,
        "decompressed_bytes": summary.decompressed_bytes,
    })
}

pub(crate) fn cmd_export(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_flags(
        args,
        &["--world", "--checkpoint", "--output", "--container"],
        &[],
        &["--checkpoint"],
        false,
    )?;
    if parsed.globals.help {
        println!("{EXPORT_HELP}");
        return Ok(0);
    }
    let world = parsed.require_world()?;
    let output = parsed.require_value("--output")?;
    let selectors = parsed.values("--checkpoint");
    if selectors.is_empty() {
        return Err(usage("export requires at least one --checkpoint"));
    }
    let container_arg = parsed.value("--container").unwrap_or("v2");
    let container = match container_arg {
        "v1" => VgsContainerVersion::V1,
        "v2" => VgsContainerVersion::V2,
        other => {
            return Err(usage(format!(
                "invalid value `{other}` for --container: expected v1 or v2"
            )));
        }
    };
    let repo = open_repo(world, &parsed)?;
    let mut ids = Vec::with_capacity(selectors.len());
    for selector in selectors {
        ids.push(resolve_checkpoint(&repo, selector)?);
    }
    let summary = match container {
        VgsContainerVersion::V1 => repo.export_vgs(&ids, Path::new(output))?,
        VgsContainerVersion::V2 => repo.export_vgs_v2(&ids, Path::new(output))?,
    };
    let container_name = match container {
        VgsContainerVersion::V1 => "v1",
        VgsContainerVersion::V2 => "v2",
    };
    let value = export_summary_json(&summary, container_name);
    print_output(&value, parsed.globals.json, || {
        println!(
            "export: output={} container={} roots={} objects={} bytes={}",
            summary.output.display(),
            container_name,
            summary.root_count,
            summary.object_count,
            summary.total_bytes,
        );
    })?;
    Ok(0)
}

pub(crate) fn cmd_import(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_flags(
        args,
        &[
            "--vgs",
            "--world",
            "--collision",
            "--head",
            "--created-at",
            "--compression-level",
        ],
        &[],
        &[],
        true,
    )?;
    if parsed.globals.help {
        println!("{IMPORT_HELP}");
        return Ok(0);
    }
    let vgs = match parsed.value("--vgs") {
        Some(vgs) => {
            if !parsed.positionals.is_empty() {
                return Err(usage("unexpected positional argument for import"));
            }
            vgs
        }
        None => {
            if parsed.positionals.len() != 1 {
                return Err(usage(
                    "import requires --vgs <file.vgs> (or one positional .vgs path)",
                ));
            }
            parsed.positionals[0].as_str()
        }
    };
    let world = parsed.require_world()?;
    let mut options = VgsImportOptions::default();
    if let Some(value) = parsed.value("--collision") {
        options.collision_policy = match value {
            "fail" | "fail_on_conflict" => ImportCollisionPolicy::FailOnConflict,
            "skip" | "skip_identical" => ImportCollisionPolicy::SkipIdentical,
            other => {
                return Err(usage(format!(
                    "invalid value `{other}` for --collision: expected fail or skip"
                )));
            }
        };
    }
    if let Some(value) = parsed.value("--head") {
        options.head_policy = match value {
            "never" | "never_overwrite" => ImportHeadPolicy::NeverOverwrite,
            "fill" | "fill_empty" => ImportHeadPolicy::FillEmpty,
            "replace" | "replace_head" => ImportHeadPolicy::ReplaceHead,
            other => {
                return Err(usage(format!(
                    "invalid value `{other}` for --head: expected never, fill or replace"
                )));
            }
        };
    }
    if let Some(value) = parsed.value("--created-at") {
        options.created_at = Some(parse_i64(value, "--created-at")?);
    }
    if let Some(value) = parsed.value("--compression-level") {
        let level = parse_i64(value, "--compression-level")?;
        let level =
            i32::try_from(level).map_err(|_| usage("--compression-level is out of range"))?;
        options.compression_level = level;
    }
    let target_dir = resolve_world_dir(world, &parsed)?;
    let repo = WorldRepository::open(&target_dir)?;
    let summary = repo.import_vgs(Path::new(vgs), &options)?;
    let value = json!({
        "schema": "vitagene.store-import",
        "schema_version": 1,
        "world_dir": repo.world_dir().display().to_string(),
        "world_id": summary.world_id.to_hex(),
        "root_count": summary.root_count,
        "checkpoint_ids": summary.checkpoint_ids.iter().map(|id| id.to_hex()).collect::<Vec<_>>(),
        "checkpoints_inserted": summary.checkpoints_inserted,
        "checkpoints_skipped": summary.checkpoints_skipped,
        "branches_created": summary.branches_created,
        "branches_head_updated": summary.branches_head_updated,
        "objects_total": summary.objects_total,
        "objects_created": summary.objects_created,
        "container_bytes": summary.container_bytes,
    });
    print_output(&value, parsed.globals.json, || {
        println!(
            "import: world={} roots={} checkpoints_inserted={} objects_created={}",
            summary.world_id,
            summary.root_count,
            summary.checkpoints_inserted,
            summary.objects_created,
        );
    })?;
    Ok(0)
}

fn target_config_for_v1(config: &vitagene_protocol::WorldConfigV1) -> V1ToV2MigrationPolicy {
    let mut target = WorldSnapshotV2::fixture_v2().world_config;
    target.world_id = config.world_id;
    target.isa_version = config.isa_version;
    target.ruleset_version = config.ruleset_version;
    target.ruleset_hash = config.ruleset_hash;
    target.determinism_profile = config.determinism_profile.clone();
    target.seed = config.seed;
    target.geometry.width_cells = config.width_chunks * u32::from(config.chunk_size);
    target.geometry.height_cells = config.height_chunks * u32::from(config.chunk_size);
    target.geometry.chunk_size = u32::from(config.chunk_size);
    target.geometry.boundary_toroidal = config.topology == TopologyV1::Toroidal;
    target.cadence.base_hz = u32::from(config.tick_rate_hz);
    target.physics.tick_hz = u32::from(config.tick_rate_hz);
    V1ToV2MigrationPolicy::new(target)
}

pub(crate) fn cmd_migrate(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_flags(
        args,
        &[
            "--world",
            "--checkpoint",
            "--target-branch",
            "--branch-name",
            "--engine-build",
            "--tag",
            "--created-at",
        ],
        &["--dry-run", "--pinned"],
        &["--tag"],
        false,
    )?;
    if parsed.globals.help {
        println!("{MIGRATE_HELP}");
        return Ok(0);
    }
    let world = parsed.require_world()?;
    let checkpoint_selector = parsed.require_value("--checkpoint")?;
    let target_branch = BranchId::from_hex(parsed.require_value("--target-branch")?)
        .map_err(|_| usage("invalid --target-branch: expected 32-hex branch id"))?;
    let repo = open_repo(world, &parsed)?;
    let source = resolve_checkpoint(&repo, checkpoint_selector)?;
    let loaded = repo.load_checkpoint_detailed(source)?;
    let policy = target_config_for_v1(&loaded.snapshot.world_config);
    let branch_name = parsed
        .value("--branch-name")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("migrated-{}", target_branch.to_hex()));
    let engine_build = parsed
        .value("--engine-build")
        .unwrap_or(concat!("vitagene-headless/", env!("CARGO_PKG_VERSION")));
    let mut request =
        MigrationV1ToV2Request::new(source, target_branch, branch_name, engine_build, policy)
            .with_dry_run(parsed.has("--dry-run"))
            .with_pinned(parsed.has("--pinned"));
    let tags: Vec<String> = parsed.values("--tag").to_vec();
    if !tags.is_empty() {
        request = request.with_tags(tags);
    }
    if let Some(value) = parsed.value("--created-at") {
        request = request.with_created_at_unix(parse_i64(value, "--created-at")?);
    }
    let result = repo.migrate_v1_to_v2(&request)?;
    let value = json!({
        "schema": "vitagene.store-migrate",
        "schema_version": 1,
        "dry_run": result.dry_run,
        "already_present": result.already_present,
        "source_checkpoint": result.plan.source_checkpoint.to_hex(),
        "source_snapshot_schema_version": result.plan.source_snapshot_schema_version,
        "target_checkpoint": result.plan.target_checkpoint_id.to_hex(),
        "target_snapshot_schema_version": result.plan.target_snapshot_schema_version,
        "target_state_hash": result.plan.target_state_hash.to_hex(),
        "structurally_compatible": result.plan.compatibility.structurally_compatible(),
        "behaviorally_exact": result.plan.compatibility.behaviorally_exact(),
        "provenance_id": result.provenance_id,
    });
    print_output(&value, parsed.globals.json, || {
        println!(
            "migrate: dry_run={} source={} target={} schema={}",
            result.dry_run,
            result.plan.source_checkpoint,
            result.plan.target_checkpoint_id,
            result.plan.target_snapshot_schema_version,
        );
    })?;
    Ok(0)
}
