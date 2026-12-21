//! Integration tests for explicit MCP control/lab mode.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use vitagene_mcp::adapter::Adapter;
use vitagene_mcp::governance::GovernanceConfig;
use vitagene_mcp::lab::{ControlOptions, WorldSpec, spawn_built_world};

const G0_ASM: &str = include_str!("../../../../assets/genomes/reference/g0_phototroph.asm");
const G10_ASM: &str = include_str!("../../../../assets/genomes/reference/g10_stalker.asm");

static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

fn unique_dir() -> PathBuf {
    // Windows can reuse a previous test PID while its grant catalog remains.
    // Claim a fresh directory atomically, never reopen another run's world.
    loop {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "vitagene-mcp-control-test-{}-{seq}",
            std::process::id()
        ));
        match std::fs::create_dir(&dir) {
            Ok(()) => return dir,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("cannot create test directory {}: {error}", dir.display()),
        }
    }
}

fn control_adapter() -> Adapter {
    let data_root = unique_dir();
    let initial_repo = data_root.join("world-initial");
    let built = spawn_built_world(&WorldSpec::default(), 42, 0, initial_repo, true)
        .expect("build initial control world");
    let options = ControlOptions {
        enabled: true,
        auto_approve: true,
        data_dir: Some(data_root),
        seed: 42,
        pre_run_ticks: 0,
    };
    Adapter::with_control_config(
        built.gateway,
        built.meta,
        GovernanceConfig::default(),
        options,
    )
    .expect("control adapter")
}

fn arguments(value: Value) -> Option<serde_json::Map<String, Value>> {
    match value {
        Value::Null => None,
        Value::Object(map) => Some(map),
        other => panic!("test arguments must be object or null, got {other}"),
    }
}

#[track_caller]
fn call_ok(adapter: &Adapter, name: &str, args: Value) -> Value {
    let map = arguments(args);
    let result = adapter
        .call_tool(name, map.as_ref())
        .expect("known tool must return a tool result");
    assert_eq!(
        result.is_error,
        Some(false),
        "tool {name} returned error: {:?}",
        result.structured_content
    );
    result.structured_content.expect("structuredContent")
}

#[track_caller]
fn call_err(adapter: &Adapter, name: &str, args: Value) -> Value {
    let map = arguments(args);
    let result = adapter
        .call_tool(name, map.as_ref())
        .expect("known tool must return a tool result");
    assert_eq!(result.is_error, Some(true), "tool {name} did not fail");
    result.structured_content.expect("structuredContent")
}

fn assert_committed_hash(adapter: &Adapter, expected_snapshot: &Value) -> Value {
    let caps = call_ok(adapter, "get_capabilities", json!({}));
    let expected = json!({
        "snapshot_tick": expected_snapshot["tick"],
        "snapshot_revision": expected_snapshot["revision"],
    });
    let summary = call_ok(adapter, "get_world_summary", expected.clone());
    let direct = call_ok(adapter, "get_state_hash", expected);
    for reply in [&caps, &summary, &direct] {
        assert_eq!(reply["snapshot"], *expected_snapshot);
    }
    assert_eq!(
        caps["data"]["gateway"]["branch_id"],
        expected_snapshot["branch_id"]
    );
    assert_eq!(
        caps["data"]["gateway"]["world_epoch"],
        expected_snapshot["world_epoch"]
    );
    assert_eq!(
        summary["data"]["world_meta"]["world_epoch"],
        expected_snapshot["world_epoch"]
    );
    let digest = &direct["data"]["state_hash"];
    assert!(digest.is_string());
    for reply in [&caps, &summary] {
        assert_eq!(
            reply["data"]["state_hash"],
            json!({
                "available": true, "schema_version": 1, "state_hash": digest,
            })
        );
    }
    digest.clone()
}

#[test]
fn control_mode_capabilities_and_reset_step_state_hash() {
    let adapter = control_adapter();
    let caps = call_ok(&adapter, "get_capabilities", Value::Null);
    assert_eq!(caps["data"]["adapter"]["read_only"], false);
    assert_eq!(caps["data"]["adapter"]["control"]["enabled"], true);
    assert_eq!(caps["data"]["adapter"]["control"]["auto_approve"], true);
    assert_eq!(caps["data"]["state_hash"]["available"], true);
    let tools = caps["data"]["adapter"]["tools"].as_array().unwrap();
    for expected in [
        "reset_world",
        "step_world",
        "play_world",
        "pause_world",
        "set_speed",
        "get_state_hash",
        "assemble_genome",
        "inject_genome",
        "replace_genome_reset_vm",
        "edit_environment",
        "save_checkpoint",
        "list_checkpoints",
        "get_checkpoint",
        "restore_checkpoint",
        "fork_branch",
        "get_job",
    ] {
        assert!(
            tools.iter().any(|value| value == expected),
            "missing control tool {expected}"
        );
    }

    let reset = call_ok(
        &adapter,
        "reset_world",
        json!({"genome_asm": G0_ASM, "initial_cells": 4, "seed": 7, "label": "g0-quad"}),
    );
    assert_eq!(reset["data"]["summary"]["cell_count"], 4);
    assert_eq!(reset["data"]["summary"]["tick"], 0);
    assert_eq!(reset["data"]["world"]["label"], "g0-quad");
    assert_eq!(reset["data"]["world"]["seed"], 7);

    let h0 = call_ok(&adapter, "get_state_hash", json!({}))["data"]["state_hash"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(reset["data"]["world"]["state_hash"], h0);
    assert_eq!(assert_committed_hash(&adapter, &reset["snapshot"]), h0);
    let step = call_ok(&adapter, "step_world", json!({"ticks": 5}));
    assert_eq!(step["data"]["step"]["completed_count"], 5);
    assert_eq!(step["data"]["summary"]["tick"], 5);
    let h1 = call_ok(&adapter, "get_state_hash", json!({}))["data"]["state_hash"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(h0, h1);
    assert_eq!(assert_committed_hash(&adapter, &step["snapshot"]), h1);
    for name in ["get_state_hash", "get_world_summary"] {
        let stale = call_err(&adapter, name, json!({"snapshot_tick": 0}));
        assert_eq!(stale["error"]["code"], "StaleSnapshot");
        assert!(stale.get("data").is_none());
    }
}

#[test]
fn reset_ruleset_is_explicit_and_unknown_versions_preserve_current_world() {
    use vitagene_scheduler::{Ruleset, SimConfig, Simulation};

    let adapter = control_adapter();
    let tools = adapter.tool_definitions();
    let tool = tools
        .iter()
        .find(|t| t.name.as_ref() == "reset_world")
        .unwrap();
    assert_eq!(
        tool.input_schema["properties"]["ruleset_version"]["enum"],
        json!([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12])
    );
    let reset = |version| {
        call_ok(
            &adapter,
            "reset_world",
            json!({"genome_asm": G0_ASM, "initial_cells": 4, "seed": 42, "ruleset_version": version}),
        )
    };
    let mut current = reset(1);
    for ruleset in [
        Ruleset::Ecology,
        Ruleset::EcologyV3,
        Ruleset::EcologyV4,
        Ruleset::EcologyV5,
        Ruleset::EcologyV6,
        Ruleset::EcologyV7,
        Ruleset::EcologyV8,
        Ruleset::EcologyV9,
        Ruleset::EcologyV10,
        Ruleset::EcologyV11,
        Ruleset::EcologyV12,
    ] {
        let next = reset(ruleset as u32);
        let mut expected = SimConfig {
            initial_cells: 4,
            seed: 42,
            ..Default::default()
        };
        expected.set_ruleset_profile(ruleset);
        if ruleset.uses_v3_mechanics() {
            assert_eq!(expected.physics.solver_version, 2);
        }
        let sim = Simulation::from_asm(expected, G0_ASM).unwrap();
        let hash = &next["data"]["world"]["state_hash"];
        assert_eq!(hash, &json!(sim.state_hash_hex()));
        assert_ne!(hash, &current["data"]["world"]["state_hash"]);
        current = next;
    }
    let rejected = call_err(
        &adapter,
        "reset_world",
        json!({"genome_asm": G0_ASM, "ruleset_version": 13}),
    );
    assert_eq!(rejected["error"]["code"], "InvalidArgument");
    let current_hash = &current["data"]["world"]["state_hash"];
    assert_eq!(
        &assert_committed_hash(&adapter, &current["snapshot"]),
        current_hash
    );
    assert_eq!(
        &reset(Ruleset::EcologyV12 as u32)["data"]["world"]["state_hash"],
        current_hash
    );
}

#[test]
fn control_mode_resets_from_scenario_path() {
    let adapter = control_adapter();
    let scenario = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../assets/scenarios/s4_predation_detritus.json");
    let reset = call_ok(
        &adapter,
        "reset_world",
        json!({"scenario": scenario.to_string_lossy(), "label": "predation-s4"}),
    );
    assert_eq!(reset["data"]["summary"]["cell_count"], 12);
    assert_eq!(reset["data"]["summary"]["tick"], 0);
    assert_eq!(reset["data"]["summary"]["genome_count"], 3);
    assert!(reset["data"]["world"]["state_hash"].is_string());

    let mut previous_hash = reset["data"]["world"]["state_hash"].clone();
    for version in [4, 5] {
        let result = call_ok(
            &adapter,
            "reset_world",
            json!({"scenario": scenario.to_string_lossy(), "ruleset_version": version}),
        );
        assert_eq!(result["data"]["summary"]["tick"], 0);
        let hash = assert_committed_hash(&adapter, &result["snapshot"]);
        assert_ne!(hash, previous_hash);
        previous_hash = hash;
        let step = call_ok(&adapter, "step_world", json!({"ticks": 6}));
        assert_eq!(step["data"]["step"]["completed_count"], 6);
    }
}

#[test]
fn control_mode_assembles_and_injects_predator_genome_with_autonomy() {
    let adapter = control_adapter();
    call_ok(
        &adapter,
        "reset_world",
        json!({"genome_asm": G0_ASM, "initial_cells": 4, "seed": 42}),
    );
    let assembled = call_ok(&adapter, "assemble_genome", json!({"assembly": G10_ASM}));
    assert_eq!(assembled["data"]["validation"]["valid"], true);
    let digest = assembled["data"]["genome"]["digest"]
        .as_str()
        .unwrap()
        .to_owned();

    let injected = call_ok(
        &adapter,
        "inject_genome",
        json!({
            "assembly": G10_ASM,
            "x_q16_16": 10 * 65536,
            "y_q16_16": 10 * 65536,
            "initial_matter_raw": 100_000,
            "initial_energy_raw": 262_144,
        }),
    );
    assert_eq!(injected["data"]["outcome"]["kind"], "injected_genome");
    assert_eq!(injected["data"]["outcome"]["genome"]["digest"], digest);
    assert_eq!(injected["data"]["counts_as_natural_mutation"], false);
    assert_eq!(
        injected["data"]["provenance_kind"],
        "ArtificialGenomeInjection"
    );
    let cell_id = injected["data"]["outcome"]["cell_id"].as_u64().unwrap();
    let cell = call_ok(&adapter, "get_cell", json!({"cell_id": cell_id}));
    assert_eq!(cell["data"]["genome"]["digest"], digest);

    // Intervention checkpoints before/after are durable and queryable.
    let before = injected["data"]["checkpoint_before"].as_str().unwrap();
    let checkpoint = call_ok(&adapter, "get_checkpoint", json!({"checkpoint_id": before}));
    assert_eq!(checkpoint["data"]["checkpoint_id"], before);

    // Replace the injected cell's genome with G0 and reset its VM.
    let replaced = call_ok(
        &adapter,
        "replace_genome_reset_vm",
        json!({"cell_id": cell_id, "assembly": G0_ASM}),
    );
    assert_eq!(
        replaced["data"]["outcome"]["kind"],
        "replaced_genome_reset_vm"
    );
    assert_eq!(replaced["data"]["outcome"]["cell_id"], cell_id);
}

#[test]
fn control_mode_edits_environment_and_saves_restores_forks() {
    let adapter = control_adapter();
    call_ok(
        &adapter,
        "reset_world",
        json!({"genome_asm": G0_ASM, "initial_cells": 2, "seed": 5, "max_cells": 64}),
    );
    let edited = call_ok(
        &adapter,
        "edit_environment",
        json!({
            "operations": [{
                "kind": "set_light_chunk",
                "field_id": 1,
                "layer": 0,
                "chunk_x": 0,
                "chunk_y": 0,
                "target_q16_16": 0
            }],
            "declared_external_delta": {"matter_raw": 0, "energy_raw": 0},
            "audit_label": "test-dark-chunk"
        }),
    );
    assert_eq!(edited["data"]["outcome"]["kind"], "edited_environment");
    assert_eq!(edited["data"]["outcome"]["operation_count"], 1);

    call_ok(&adapter, "step_world", json!({"ticks": 3}));
    let saved = call_ok(
        &adapter,
        "save_checkpoint",
        json!({"label": "base", "pin": true}),
    );
    assert_eq!(saved["data"]["job"]["state"], "Committed");
    let checkpoint_id = saved["data"]["checkpoint"]["checkpoint_id"]
        .as_str()
        .expect("checkpoint id")
        .to_owned();

    let listed = call_ok(&adapter, "list_checkpoints", json!({"limit": 10}));
    let checkpoints = listed["data"]["checkpoints"].as_array().unwrap();
    assert!(
        checkpoints
            .iter()
            .any(|item| item["checkpoint_id"] == checkpoint_id)
    );
    assert!(
        checkpoints
            .iter()
            .any(|item| item["label"] == "base" && item["pinned"] == true)
    );

    let stepped = call_ok(&adapter, "step_world", json!({"ticks": 4}));
    assert_eq!(stepped["data"]["summary"]["tick"], 7);
    let restored = call_ok(
        &adapter,
        "restore_checkpoint",
        json!({"checkpoint_id": checkpoint_id}),
    );
    assert_eq!(restored["data"]["restore"]["tick"], 3);
    assert_eq!(restored["snapshot"]["tick"], 3);
    let restored_hash = assert_committed_hash(&adapter, &restored["snapshot"]);

    let forked = call_ok(
        &adapter,
        "fork_branch",
        json!({"checkpoint_id": checkpoint_id, "branch_name": "alt-branch"}),
    );
    assert_eq!(forked["data"]["fork"]["tick"], 3);
    assert_eq!(
        forked["data"]["fork"]["branch_id"].as_str().unwrap().len(),
        32
    );
    assert_eq!(
        forked["snapshot"]["branch_id"],
        forked["data"]["fork"]["branch_id"]
    );
    assert_ne!(
        forked["snapshot"]["branch_id"],
        restored["snapshot"]["branch_id"]
    );
    assert_eq!(
        assert_committed_hash(&adapter, &forked["snapshot"]),
        restored_hash
    );
}

#[test]
fn control_mode_play_pause_and_speed_roundtrip() {
    let adapter = control_adapter();
    call_ok(
        &adapter,
        "reset_world",
        json!({"genome_asm": G0_ASM, "initial_cells": 2, "seed": 3}),
    );
    let speed = call_ok(
        &adapter,
        "set_speed",
        json!({"numerator": 1, "denominator": 2}),
    );
    assert_eq!(speed["data"]["numerator"], 1);
    assert_eq!(speed["data"]["denominator"], 2);
    let played = call_ok(&adapter, "play_world", json!({}));
    assert_eq!(played["data"]["control"]["state"], "Running");
    std::thread::sleep(std::time::Duration::from_millis(25));
    let paused = call_ok(&adapter, "pause_world", json!({}));
    assert_eq!(paused["data"]["control"]["state"], "Paused");
    assert_eq!(
        paused["data"]["state_hash"]["state_hash"],
        assert_committed_hash(&adapter, &paused["snapshot"])
    );
}

#[test]
fn anti_commands_require_autonomy_flag() {
    let data_root = unique_dir();
    let built = spawn_built_world(&WorldSpec::default(), 42, 0, data_root.join("world"), true)
        .expect("build world");
    let options = ControlOptions {
        enabled: true,
        auto_approve: false,
        data_dir: Some(data_root),
        seed: 42,
        pre_run_ticks: 0,
    };
    let adapter = Adapter::with_control_config(
        built.gateway,
        built.meta,
        GovernanceConfig::default(),
        options,
    )
    .expect("control adapter");
    let error = call_err(
        &adapter,
        "inject_genome",
        json!({"assembly": G0_ASM, "x_q16_16": 0, "y_q16_16": 0}),
    );
    assert_eq!(error["error"]["code"], "PolicyDenied");
}
