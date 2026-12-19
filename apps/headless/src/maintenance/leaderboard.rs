//! Offline leaderboard snapshot archive/export commands (VIT-143).
//!
//! Snapshots are stored as sidecar v2 research artifacts in the world's
//! repository; nothing here writes `.vgs`/`.vgo` checkpoint payloads or
//! changes simulation `state_hash`.

use std::fs;

use serde_json::{Value, json};
use vitagene_analytics::leaderboard_archive::{
    LeaderboardComparisonV1, LeaderboardExportFormat, build_hall_of_fame, compare_snapshots,
    export_leaderboard, hall_of_fame_to_json,
};
use vitagene_persistence::{LeaderboardArchive, PublishLeaderboardSnapshot, SidecarContext};
use vitagene_protocol::leaderboard_archive::LeaderboardSnapshotV1;

use super::common::{
    MaintResult, Parsed, emit_json, failed, open_repo, parse_flags, parse_u64, print_output, usage,
};

const LEADERBOARD_HELP: &str = "\
vitagene-headless leaderboard <action> [options] [--json]

ACTIONS:
  import --world <id|dir> --input <snapshot.json> [--artifact <id>]
         [--job <id>] [--unpinned] [--expires-at-tick <n>]
         Publish a canonical leaderboard snapshot into the sidecar v2/research
         artifact store. Defaults: artifact id lb-<digest prefix>, job
         leaderboard-archive, pinned=true (pinned survives expiry prune).
  export (--input <snapshot.json> | --world <id|dir> --artifact <id>)
         --format <json|csv|markdown|snapshot> [--output <path|->]
         Deterministic JSON/CSV/Markdown export with units/raw/derived and
         explicit Unavailable/censored notes. `snapshot` emits canonical JSON.
  verify (--input <snapshot.json> | --world <id|dir> [--artifact <id>])
         Verify canonical bytes/digest; without --artifact verifies all
         snapshot artifacts in the world archive. Exit 1 on any issue.
  list --world <id|dir>
         List snapshot artifacts in deterministic artifact_id order.
  pin --world <id|dir> --artifact <id> [--unpin]
         Toggle the sidecar pin flag (pinned artifacts survive prune/quota).
  hall-of-fame (--world <id|dir> | --input <snapshot.json>...) [--output <path|->]
         Build deterministic Hall of Fame archive (best-by-category and
         evolution by tick/generation) from archived or local snapshots.
  compare --left <snapshot.json> --right <snapshot.json> [--output <path|->]
         Compare snapshots only when rules/versions/query/cadence match;
         otherwise emits explicit Incomparable and exits 1.";

fn parse_leaderboard_flags(args: &[String]) -> MaintResult<Parsed> {
    parse_flags(
        args,
        &[
            "--world",
            "--artifact",
            "--input",
            "--left",
            "--right",
            "--format",
            "--output",
            "--job",
            "--expires-at-tick",
        ],
        &["--pinned", "--unpinned", "--unpin"],
        &["--input"],
        true,
    )
}

fn single_input(parsed: &Parsed) -> MaintResult<Vec<String>> {
    let inputs = parsed.values("--input");
    if inputs.len() != 1 {
        return Err(usage(format!(
            "expected exactly one --input, got {}",
            inputs.len()
        )));
    }
    Ok(inputs.to_vec())
}

fn load_snapshot_file(path: &str) -> MaintResult<LeaderboardSnapshotV1> {
    let bytes = fs::read(path).map_err(|error| {
        failed(format!(
            "failed to read leaderboard snapshot `{path}`: {error}"
        ))
    })?;
    LeaderboardSnapshotV1::from_canonical_json(&bytes)
        .map_err(|error| failed(format!("invalid leaderboard snapshot `{path}`: {error}")))
}

fn read_snapshot_file_bytes(path: &str) -> MaintResult<Vec<u8>> {
    fs::read(path).map_err(|error| failed(format!("failed to read file `{path}`: {error}")))
}

fn write_or_stdout(output: Option<&str>, content: &str) -> MaintResult<()> {
    match output {
        None | Some("-") => {
            print!("{content}");
            Ok(())
        }
        Some(path) => fs::write(path, content.as_bytes())
            .map_err(|error| failed(format!("failed to write `{path}`: {error}"))),
    }
}

fn exit_for_verification(ok: bool) -> u8 {
    if ok { 0 } else { 1 }
}

fn snapshot_verify_json(snapshot: &LeaderboardSnapshotV1) -> Value {
    json!({
        "status": "ok",
        "snapshot_digest": snapshot.digest,
        "world_id": snapshot.world_id.to_hex(),
        "branch_id": snapshot.branch_id.to_hex(),
        "tick": snapshot.tick,
        "state_hash": snapshot.state_hash.to_hex(),
        "rows": snapshot.rows.len(),
        "total": snapshot.total,
        "evicted": snapshot.evicted,
        "truncated": snapshot.truncated,
        "summary": {
            "living_records": snapshot.summary.living_records,
            "dead_records": snapshot.summary.dead_records,
            "partial_records": snapshot.summary.partial_records,
            "right_censored_records": snapshot.summary.right_censored_records,
            "pareto_front_rows": snapshot.summary.pareto_front_rows,
        },
        "versions": {
            "ruleset_version": snapshot.versions.ruleset_version,
            "ruleset_hash": snapshot.versions.ruleset_hash.to_hex(),
            "isa_version": snapshot.versions.isa_version,
            "snapshot_schema_version": snapshot.versions.snapshot_schema_version,
            "palette_version": snapshot.versions.palette_version,
            "phenotype_schema_version": snapshot.versions.phenotype_schema_version,
            "fitness_version": snapshot.versions.fitness_version,
            "leaderboard_protocol_minor": snapshot.versions.leaderboard_protocol_minor,
        }
    })
}

pub(crate) fn cmd_leaderboard(args: &[String]) -> MaintResult<u8> {
    let parsed = parse_leaderboard_flags(args)?;
    if parsed.globals.help {
        println!("{LEADERBOARD_HELP}");
        return Ok(0);
    }
    let action = parsed
        .positionals
        .first()
        .ok_or_else(|| usage("leaderboard requires an action"))?
        .as_str();
    if parsed.positionals.len() > 1 {
        return Err(usage(
            "unexpected extra positional argument for leaderboard",
        ));
    }
    match action {
        "import" => cmd_import(&parsed),
        "export" => cmd_export(&parsed),
        "verify" => cmd_verify(&parsed),
        "list" => cmd_list(&parsed),
        "pin" => cmd_pin(&parsed),
        "hall-of-fame" => cmd_hall_of_fame(&parsed),
        "compare" => cmd_compare(&parsed),
        other => Err(usage(format!(
            "unknown leaderboard action `{other}`: expected import, export, verify, list, pin, hall-of-fame or compare"
        ))),
    }
}

fn cmd_import(parsed: &Parsed) -> MaintResult<u8> {
    let inputs = single_input(parsed)?;
    let input = inputs[0].as_str();
    let world = parsed.require_world()?;
    if parsed.has("--pinned") && parsed.has("--unpinned") {
        return Err(usage("--pinned and --unpinned are mutually exclusive"));
    }
    let bytes = read_snapshot_file_bytes(input)?;
    let snapshot = LeaderboardSnapshotV1::from_canonical_json(&bytes)
        .map_err(|error| failed(format!("invalid leaderboard snapshot `{input}`: {error}")))?;
    let artifact_id = parsed
        .value("--artifact")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("leaderboard-snapshot-{}", &snapshot.digest[..16]));
    let job_id = parsed
        .value("--job")
        .unwrap_or("leaderboard-archive")
        .to_owned();
    let pinned = !parsed.has("--unpinned");
    let expires_at_tick = parsed
        .value("--expires-at-tick")
        .map(|value| parse_u64(value, "--expires-at-tick"))
        .transpose()?;
    let context = SidecarContext::new(
        snapshot.world_id,
        snapshot.branch_id,
        snapshot.tick,
        "leaderboard-archive",
        0,
    )?;
    let request = PublishLeaderboardSnapshot::new(job_id.clone(), artifact_id.clone(), context)
        .pinned(pinned)
        .expires_at_tick(expires_at_tick);
    let repo = open_repo(world, parsed)?;
    let archive = LeaderboardArchive::open(repo.world_dir())?;
    let published = archive.publish_snapshot(repo.catalog(), &snapshot, &request)?;
    let value = json!({
        "schema": "vitagene.store-leaderboard-import",
        "schema_version": 1,
        "artifact_id": published.metadata.artifact_id,
        "job_id": published.metadata.job_id,
        "snapshot_digest": published.snapshot_digest.to_hex(),
        "artifact_digest": published.artifact_digest.to_hex(),
        "size_bytes": published.raw_bytes,
        "pinned": published.metadata.pinned,
        "expires_at_tick": published.metadata.expires_at_tick,
        "created_object": published.created_object,
        "deduplicated": published.deduplicated,
        "quota": {
            "scope": published.quota.scope,
            "unit": published.quota.unit,
            "consumed": published.quota.consumed,
            "reserved": published.quota.reserved,
            "soft_limit": published.quota.soft_limit,
            "hard_limit": published.quota.hard_limit,
        }
    });
    print_output(&value, parsed.globals.json, || {
        println!(
            "leaderboard_import: artifact={} snapshot={} size={} pinned={} deduplicated={}",
            published.metadata.artifact_id,
            published.snapshot_digest.to_hex(),
            published.raw_bytes,
            published.metadata.pinned,
            published.deduplicated
        );
    })?;
    Ok(0)
}

fn resolve_archive_snapshot(
    parsed: &Parsed,
    world: &str,
    artifact: &str,
) -> MaintResult<vitagene_persistence::LoadedLeaderboardSnapshot> {
    let repo = open_repo(world, parsed)?;
    let archive = LeaderboardArchive::open_existing(repo.world_dir())?;
    archive
        .load_snapshot(repo.catalog(), artifact)
        .map_err(|error| {
            failed(format!(
                "failed to verify leaderboard artifact `{artifact}`: {error}"
            ))
        })
}

fn cmd_export(parsed: &Parsed) -> MaintResult<u8> {
    let inputs = parsed.values("--input");
    let world = parsed.value("--world");
    let artifact = parsed.value("--artifact");
    let snapshot = match (inputs.len(), world, artifact) {
        (1, None, None) => load_snapshot_file(&inputs[0])?,
        (0, Some(world), Some(artifact)) => {
            resolve_archive_snapshot(parsed, world, artifact)?.snapshot
        }
        _ => {
            return Err(usage(
                "export requires either --input <snapshot.json> or --world <id|dir> --artifact <id>",
            ));
        }
    };
    let format = parsed.value("--format").unwrap_or("json");
    let content = if format == "snapshot" {
        snapshot
            .to_canonical_json()
            .map_err(|error| failed(format!("failed to serialize canonical snapshot: {error}")))?
    } else {
        let export_format = LeaderboardExportFormat::parse(format).ok_or_else(|| {
            usage(format!(
                "invalid --format `{format}`: expected json, csv, markdown or snapshot"
            ))
        })?;
        export_leaderboard(&snapshot, export_format)
            .map_err(|error| failed(format!("failed to export leaderboard snapshot: {error}")))?
    };
    write_or_stdout(parsed.value("--output"), &content)?;
    Ok(0)
}

fn cmd_verify(parsed: &Parsed) -> MaintResult<u8> {
    let inputs = parsed.values("--input");
    let world = parsed.value("--world");
    let artifact = parsed.value("--artifact");
    if !inputs.is_empty() && world.is_some() {
        return Err(usage("--input cannot be combined with --world for verify"));
    }
    if inputs.len() > 1 {
        return Err(usage("verify accepts at most one --input"));
    }
    if let Some(input) = inputs.first() {
        let snapshot = load_snapshot_file(input)?;
        let mut value = snapshot_verify_json(&snapshot);
        value["schema"] = json!("vitagene.store-leaderboard-verify");
        value["schema_version"] = json!(1);
        value["source"] = json!(input);
        print_output(&value, parsed.globals.json, || {
            println!(
                "leaderboard_verify: status=ok digest={} tick={} rows={} total={}",
                snapshot.digest,
                snapshot.tick,
                snapshot.rows.len(),
                snapshot.total
            );
        })?;
        return Ok(0);
    }
    let Some(world) = world else {
        return Err(usage("verify requires --input or --world"));
    };
    let repo = open_repo(world, parsed)?;
    let archive = LeaderboardArchive::open_existing(repo.world_dir())?;
    if let Some(artifact) = artifact {
        let loaded = archive
            .load_snapshot(repo.catalog(), artifact)
            .map_err(|error| {
                failed(format!("leaderboard artifact verification failed: {error}"))
            })?;
        let mut value = snapshot_verify_json(&loaded.snapshot);
        value["schema"] = json!("vitagene.store-leaderboard-verify");
        value["schema_version"] = json!(1);
        value["artifact_id"] = json!(loaded.metadata.artifact_id);
        value["artifact_digest"] = json!(loaded.artifact_digest.to_hex());
        value["pinned"] = json!(loaded.metadata.pinned);
        value["expires_at_tick"] = json!(loaded.metadata.expires_at_tick);
        print_output(&value, parsed.globals.json, || {
            println!(
                "leaderboard_verify: status=ok artifact={} digest={} pinned={}",
                loaded.metadata.artifact_id, loaded.snapshot.digest, loaded.metadata.pinned
            );
        })?;
        return Ok(0);
    }
    let report = archive.verify_all(repo.catalog())?;
    let value = json!({
        "schema": "vitagene.store-leaderboard-verify-all",
        "schema_version": 1,
        "status": report.status(),
        "artifacts_referenced": report.artifacts_referenced,
        "valid_artifacts": report.valid_artifacts,
        "invalid_artifacts": report.invalid_artifacts.iter().map(|issue| json!({
            "artifact_id": issue.artifact_id,
            "code": issue.code,
            "message": issue.message,
        })).collect::<Vec<_>>(),
        "missing_objects": report.missing_objects.iter().map(|digest| digest.to_hex()).collect::<Vec<_>>(),
        "corrupt_objects": report.corrupt_objects.iter().map(|(digest, reason)| json!({
            "digest": digest.to_hex(),
            "reason": reason,
        })).collect::<Vec<_>>(),
    });
    print_output(&value, parsed.globals.json, || {
        println!(
            "leaderboard_verify_all: status={} artifacts={} valid={} invalid={} missing={} corrupt={}",
            report.status(),
            report.artifacts_referenced,
            report.valid_artifacts,
            report.invalid_artifacts.len(),
            report.missing_objects.len(),
            report.corrupt_objects.len()
        );
    })?;
    Ok(exit_for_verification(report.is_ok()))
}

fn cmd_list(parsed: &Parsed) -> MaintResult<u8> {
    let world = parsed.require_world()?;
    let repo = open_repo(world, parsed)?;
    let archive = LeaderboardArchive::open_existing(repo.world_dir())?;
    let metadata = archive.list_snapshot_artifacts(repo.catalog())?;
    let mut artifacts = Vec::with_capacity(metadata.len());
    for row in metadata {
        let loaded = archive
            .load_snapshot(repo.catalog(), &row.artifact_id)
            .map_err(|error| failed(format!("failed to load {}: {error}", row.artifact_id)))?;
        artifacts.push(json!({
            "artifact_id": row.artifact_id,
            "job_id": row.job_id,
            "snapshot_digest": loaded.snapshot.digest,
            "artifact_digest": loaded.artifact_digest.to_hex(),
            "size_bytes": row.size_bytes,
            "tick": loaded.snapshot.tick,
            "world_id": loaded.snapshot.world_id.to_hex(),
            "branch_id": loaded.snapshot.branch_id.to_hex(),
            "rows": loaded.snapshot.rows.len(),
            "total": loaded.snapshot.total,
            "evicted": loaded.snapshot.evicted,
            "truncated": loaded.snapshot.truncated,
            "pinned": row.pinned,
            "expires_at_tick": row.expires_at_tick,
            "created_at": row.created_at,
        }));
    }
    let value = json!({
        "schema": "vitagene.store-leaderboard-list",
        "schema_version": 1,
        "count": artifacts.len(),
        "artifacts": artifacts,
    });
    print_output(&value, parsed.globals.json, || {
        println!("leaderboard_list: count={}", artifacts.len());
        for artifact in &artifacts {
            println!(
                "artifact: id={} tick={} snapshot={} rows={} total={} truncated={} pinned={}",
                artifact["artifact_id"],
                artifact["tick"],
                artifact["snapshot_digest"],
                artifact["rows"],
                artifact["total"],
                artifact["truncated"],
                artifact["pinned"]
            );
        }
    })?;
    Ok(0)
}

fn cmd_pin(parsed: &Parsed) -> MaintResult<u8> {
    let world = parsed.require_world()?;
    let artifact = parsed.require_value("--artifact")?;
    if parsed.has("--pinned") && parsed.has("--unpin") {
        return Err(usage("--pinned and --unpin are mutually exclusive"));
    }
    let pinned = !parsed.has("--unpin");
    let repo = open_repo(world, parsed)?;
    let archive = LeaderboardArchive::open_existing(repo.world_dir())?;
    let updated = archive.set_snapshot_pinned(repo.catalog(), artifact, pinned)?;
    let value = json!({
        "schema": "vitagene.store-leaderboard-pin",
        "schema_version": 1,
        "artifact_id": updated.artifact_id,
        "pinned": updated.pinned,
        "expires_at_tick": updated.expires_at_tick,
    });
    print_output(&value, parsed.globals.json, || {
        println!(
            "leaderboard_pin: artifact={} pinned={}",
            updated.artifact_id, updated.pinned
        );
    })?;
    Ok(0)
}

fn cmd_hall_of_fame(parsed: &Parsed) -> MaintResult<u8> {
    let inputs = parsed.values("--input");
    let world = parsed.value("--world");
    if !inputs.is_empty() && world.is_some() {
        return Err(usage(
            "hall-of-fame requires either --world or --input, not both",
        ));
    }
    let snapshots = if !inputs.is_empty() {
        let mut snapshots = Vec::with_capacity(inputs.len());
        for path in inputs {
            snapshots.push(load_snapshot_file(path)?);
        }
        snapshots
    } else {
        let Some(world) = world else {
            return Err(usage("hall-of-fame requires --world or --input"));
        };
        let repo = open_repo(world, parsed)?;
        let archive = LeaderboardArchive::open_existing(repo.world_dir())?;
        archive
            .load_all_snapshots(repo.catalog())?
            .into_iter()
            .map(|loaded| loaded.snapshot)
            .collect()
    };
    let archive = build_hall_of_fame(&snapshots)
        .map_err(|error| failed(format!("failed to build hall of fame: {error}")))?;
    let json = hall_of_fame_to_json(&archive)
        .map_err(|error| failed(format!("failed to serialize hall of fame: {error}")))?;
    write_or_stdout(parsed.value("--output"), &json)?;
    if parsed.globals.json && parsed.value("--output").is_some() {
        emit_json(&json!({
            "schema": "vitagene.store-leaderboard-hall-of-fame",
            "schema_version": 1,
            "output": parsed.value("--output"),
            "boards": archive.boards.len(),
        }))?;
    }
    Ok(0)
}

fn cmd_compare(parsed: &Parsed) -> MaintResult<u8> {
    let left_path = parsed.require_value("--left")?;
    let right_path = parsed.require_value("--right")?;
    let left = load_snapshot_file(left_path)?;
    let right = load_snapshot_file(right_path)?;
    let outcome = compare_snapshots(&left, &right)
        .map_err(|error| failed(format!("failed to compare snapshots: {error}")))?;
    let mut json = serde_json::to_string_pretty(&outcome)
        .map_err(|error| failed(format!("failed to serialize comparison: {error}")))?;
    json.push('\n');
    let comparable = match &outcome {
        LeaderboardComparisonV1::Comparable { .. } => true,
        LeaderboardComparisonV1::Incomparable { .. } => false,
    };
    write_or_stdout(parsed.value("--output"), &json)?;
    Ok(if comparable { 0 } else { 1 })
}
