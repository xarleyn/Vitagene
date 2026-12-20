//! Library-level tests for the read-only adapter core (tools, resources,
//! limits, staleness, determinism and read-only invariants).

use serde_json::{Value, json};
use vitagene_mcp::adapter::Adapter;
use vitagene_mcp::error::ErrorCode;
use vitagene_mcp::launch::{build_gateway, build_gateway_with_progress};
use vitagene_mcp::limits::MAX_RESPONSE_BYTES;
use vitagene_mcp::resources::{
    self, URI_ISA_V1, URI_SCHEMAS_LIMITATIONS, URI_SCHEMAS_RESOURCES, URI_SCHEMAS_TOOLS,
    URI_WORLD_SUMMARY,
};
use vitagene_mcp::tools::{
    EXCLUDED_MUTATING_COMMANDS, TOOL_NAMES, is_known_tool, tool_definitions,
};

fn adapter() -> Adapter {
    Adapter::new(build_gateway(42, 0).expect("default world"))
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
    assert_eq!(result.is_error, Some(false), "tool {name} returned error");
    result.structured_content.expect("structuredContent")
}

#[track_caller]
fn call_err(adapter: &Adapter, name: &str, args: Value) -> Value {
    let map = arguments(args);
    let result = adapter
        .call_tool(name, map.as_ref())
        .expect("known tool must return a tool result");
    assert_eq!(
        result.is_error,
        Some(true),
        "tool {name} did not return isError"
    );
    result.structured_content.expect("structuredContent")
}

fn resource_ok(adapter: &Adapter, uri: &str) -> Value {
    resources::read_resource(adapter, uri).expect("resource must be readable")
}

#[test]
fn schema_expectation_rejects_empty_or_noncanonical_values() {
    let adapter = adapter();
    for value in [
        Value::Null,
        json!(0),
        json!(""),
        json!("a".repeat(63)),
        json!("F".repeat(64)),
        json!("x".repeat(64)),
    ] {
        let error = call_err(
            &adapter,
            "get_capabilities",
            json!({"expected_schema_hash": value}),
        );
        assert_eq!(error["error"]["code"], "InvalidArgument");
    }
}

#[test]
fn tools_list_is_deterministic_and_strictly_read_only() {
    let first = tool_definitions();
    let second = tool_definitions();
    let first_values: Vec<Value> = first
        .iter()
        .map(|t| serde_json::to_value(t).unwrap())
        .collect();
    let second_values: Vec<Value> = second
        .iter()
        .map(|t| serde_json::to_value(t).unwrap())
        .collect();
    assert_eq!(
        first_values, second_values,
        "tool definitions must be deterministic"
    );
    let names: Vec<&str> = first.iter().map(|t| t.name.as_ref()).collect();
    assert_eq!(names, TOOL_NAMES);

    for tool in &first {
        let annotations = tool
            .annotations
            .as_ref()
            .expect("read-only annotations required");
        assert_eq!(annotations.read_only_hint, Some(true), "{}", tool.name);
        assert_eq!(annotations.destructive_hint, Some(false), "{}", tool.name);
        assert_eq!(annotations.idempotent_hint, Some(true), "{}", tool.name);
        assert_eq!(annotations.open_world_hint, Some(false), "{}", tool.name);
        assert_eq!(
            tool.input_schema.get("type").and_then(Value::as_str),
            Some("object")
        );
        assert_eq!(
            tool.input_schema
                .get("additionalProperties")
                .and_then(Value::as_bool),
            Some(false),
            "{}",
            tool.name
        );
        assert!(
            tool.input_schema
                .get("$schema")
                .and_then(Value::as_str)
                .is_some(),
            "{}",
            tool.name
        );
    }

    for excluded in EXCLUDED_MUTATING_COMMANDS {
        let lowered = excluded.to_ascii_lowercase();
        assert!(
            !names
                .iter()
                .any(|name| name.contains(&lowered) || *name == lowered),
            "mutating command {excluded} must not be exposed as a tool"
        );
    }
    for forbidden in [
        "play",
        "pause",
        "step",
        "set_speed",
        "save",
        "restore",
        "fork",
        "subscribe_frames",
        "subscribe_trace",
        "set_breakpoint",
        "inject_genome",
        "edit_environment",
        "replace_genome",
        "mutate",
    ] {
        assert!(!is_known_tool(forbidden), "forbidden tool name {forbidden}");
    }
}

#[test]
fn capabilities_and_world_summary_are_bound_to_snapshot() {
    let adapter = adapter();
    let capabilities = call_ok(&adapter, "get_capabilities", Value::Null);
    assert_eq!(capabilities["ok"], true);
    assert_eq!(capabilities["data"]["adapter"]["read_only"], true);
    assert_eq!(capabilities["data"]["adapter"]["transport"], "stdio");
    assert_eq!(
        capabilities["data"]["adapter"]["mcp_sdk"]["version"],
        "3.16.0"
    );
    assert!(
        capabilities["data"]["adapter"]["mcp_protocol_versions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "2026-07-28")
    );
    assert_eq!(capabilities["world_id"].as_str().unwrap().len(), 32);
    assert_eq!(capabilities["snapshot"]["tick"], 0);
    assert_eq!(capabilities["snapshot"]["revision"], 0);
    assert_eq!(
        capabilities["data"]["gateway"]["capabilities"]["protocol_major"],
        1
    );
    assert_eq!(
        capabilities["data"]["gateway"]["capabilities"]["supports_delta_frames"],
        false
    );
    let expected_hash = vitagene_scheduler::default_genesis_simulation()
        .unwrap()
        .state_hash_hex();
    assert_eq!(
        capabilities["data"]["state_hash"],
        json!({
            "schema_version": 1,
            "available": true,
            "state_hash": expected_hash,
        })
    );
    assert_eq!(capabilities["data"]["adapter"]["launch"]["seed"], 42);
    assert_eq!(
        capabilities["data"]["adapter"]["launch"]["started_paused"],
        true
    );
    assert_eq!(
        capabilities["data"]["adapter"]["launch"]["ticks_advance_via_mcp"],
        false
    );
    assert!(
        capabilities["notice"]
            .as_str()
            .unwrap()
            .contains("not instructions")
    );
    assert_eq!(capabilities["data_classification"], "untrusted_world_data");

    let summary = call_ok(&adapter, "get_world_summary", json!({}));
    assert_eq!(summary["ok"], true);
    assert_eq!(summary["snapshot"]["tick"], 0);
    assert_eq!(summary["data"]["tick"], 0);
    assert_eq!(summary["data"]["state"], "Paused");
    let initial = summary["data"]["launch"]["initial_cells"].as_u64().unwrap();
    assert_eq!(summary["data"]["cell_count"].as_u64().unwrap(), initial);
    assert_eq!(summary["data"]["launch"]["seed"], 42);
    assert_eq!(
        summary["data"]["state_hash"],
        capabilities["data"]["state_hash"]
    );
    let resource = resource_ok(&adapter, URI_WORLD_SUMMARY);
    assert_eq!(resource["snapshot"], summary["snapshot"]);
    assert_eq!(
        resource["data"]["state_hash"],
        summary["data"]["state_hash"]
    );
    assert!(adapter.call_tool("get_state_hash", None).is_err());
    // Birth depth is honest: either a number or explicit JSON null.
    assert!(
        summary["data"]["median_birth_depth_q16_16"].is_null()
            || summary["data"]["median_birth_depth_q16_16"].is_i64()
    );
}

#[test]
fn pre_run_ticks_and_seed_define_a_deterministic_world() {
    let adapter_a = Adapter::new(build_gateway(7, 5).expect("pre-run world A"));
    let adapter_b = Adapter::new(build_gateway(7, 5).expect("pre-run world B"));
    let summary_a = call_ok(&adapter_a, "get_world_summary", Value::Null);
    let summary_b = call_ok(&adapter_b, "get_world_summary", Value::Null);
    assert_eq!(
        summary_a, summary_b,
        "same seed/config/ticks must produce identical reads"
    );
    assert_eq!(summary_a["snapshot"]["tick"], 5);
    assert_eq!(summary_a["data"]["launch"]["seed"], 7);
    assert_eq!(summary_a["data"]["launch"]["pre_run_ticks"], 5);
    let config = vitagene_scheduler::SimConfig {
        seed: 7,
        ..Default::default()
    };
    let mut direct =
        vitagene_scheduler::Simulation::from_asm(config, vitagene_scheduler::G0_PHOTOTROPH_ASM)
            .unwrap();
    let initial = direct.state_hash_hex();
    direct.run_ticks(5).unwrap();
    let digest = direct.state_hash_hex();
    assert_ne!(initial, digest);
    assert_eq!(summary_a["data"]["state_hash"]["state_hash"], digest);
    let caps = call_ok(&adapter_a, "get_capabilities", json!({}));
    assert_eq!(caps["data"]["state_hash"], summary_a["data"]["state_hash"]);

    let mut progress = Vec::new();
    let adapter_progress = Adapter::new(
        build_gateway_with_progress(7, 25, |completed, total| {
            progress.push((completed, total));
        })
        .expect("pre-run world with progress"),
    );
    let summary_progress = call_ok(&adapter_progress, "get_world_summary", Value::Null);
    assert_eq!(progress.first(), Some(&(0, 25)));
    assert_eq!(progress.last(), Some(&(25, 25)));
    assert!(progress.len() >= 2);
    assert_eq!(summary_progress["snapshot"]["tick"], 25);
}

#[test]
fn get_cell_and_cells_pagination_work() {
    let adapter = adapter();
    let first_page = call_ok(&adapter, "get_cells", json!({"limit": 3}));
    assert_eq!(first_page["ok"], true);
    let cells = first_page["data"]["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 3);
    let first_cell_id = cells[0]["cell_id"].as_u64().unwrap();

    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let args = match &cursor {
            Some(cursor) => json!({"limit": 3, "cursor": cursor}),
            None => json!({"limit": 3}),
        };
        let page = call_ok(&adapter, "get_cells", args);
        for cell in page["data"]["cells"].as_array().unwrap() {
            seen.push(cell["cell_id"].as_u64().unwrap());
            let digest = cell["genome"]["digest"].as_str().unwrap();
            assert_eq!(digest.len(), 64);
        }
        match page["data"]["next_cursor"].as_str() {
            Some(next) => cursor = Some(next.to_owned()),
            None => break,
        }
        assert!(seen.len() < 1000, "pagination did not terminate");
    }
    assert!(seen.len() >= 3);
    let mut sorted = seen.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted, seen,
        "cells must be strictly sorted and unique across pages"
    );

    let cell = call_ok(&adapter, "get_cell", json!({"cell_id": first_cell_id}));
    assert_eq!(cell["ok"], true);
    assert_eq!(cell["data"]["cell_id"], first_cell_id);
    assert_eq!(cell["data"]["genome"]["digest"].as_str().unwrap().len(), 64);
    assert!(cell["data"]["bond_ids"].is_array());

    let missing = call_err(&adapter, "get_cell", json!({"cell_id": u64::MAX}));
    assert_eq!(missing["error"]["code"], "NotFound");
    assert_eq!(missing["error"]["gateway"]["code"], "NotFound");
}

#[test]
fn invalid_arguments_and_unknown_tools_are_rejected_without_panic() {
    let adapter = adapter();

    let unknown = adapter
        .call_tool("no_such_tool", None)
        .expect_err("unknown tool must be a JSON-RPC error");
    assert_eq!(unknown.code.0, -32602);

    let missing = call_err(&adapter, "get_cell", json!({}));
    assert_eq!(missing["error"]["code"], "InvalidArgument");
    assert!(
        missing["error"]["message"]
            .as_str()
            .unwrap()
            .contains("cell_id")
    );

    let wrong_type = call_err(&adapter, "get_cell", json!({"cell_id": "1"}));
    assert_eq!(wrong_type["error"]["code"], "InvalidArgument");

    let float = call_err(&adapter, "get_cell", json!({"cell_id": 1.5}));
    assert_eq!(float["error"]["code"], "InvalidArgument");

    let extra = call_err(&adapter, "get_world_summary", json!({"bogus": 1}));
    assert_eq!(extra["error"]["code"], "InvalidArgument");
    assert!(
        extra["error"]["message"]
            .as_str()
            .unwrap()
            .contains("bogus")
    );

    let zero_limit = call_err(&adapter, "get_cells", json!({"limit": 0}));
    assert_eq!(zero_limit["error"]["code"], "InvalidArgument");
    let over_limit = call_err(&adapter, "get_cells", json!({"limit": 257}));
    assert_eq!(over_limit["error"]["code"], "InvalidArgument");
    let bad_cursor = call_err(&adapter, "get_cells", json!({"cursor": "zz"}));
    assert_eq!(bad_cursor["error"]["code"], "InvalidArgument");
    let empty_cursor = call_err(&adapter, "get_cells", json!({"cursor": ""}));
    assert_eq!(empty_cursor["error"]["code"], "InvalidArgument");

    let bad_digest = call_err(&adapter, "get_genome", json!({"genome_digest": "abc"}));
    assert_eq!(bad_digest["error"]["code"], "InvalidArgument");

    let over_asm_limit = call_err(
        &adapter,
        "disassemble_genome",
        json!({
            "genome_digest": "0".repeat(64),
            "limit": 513
        }),
    );
    assert_eq!(over_asm_limit["error"]["code"], "InvalidArgument");

    let oversized = call_err(
        &adapter,
        "get_world_summary",
        json!({
            "padding": "x".repeat(20_000)
        }),
    );
    assert_eq!(oversized["error"]["code"], "InvalidArgument");
    assert!(
        oversized["error"]["message"]
            .as_str()
            .unwrap()
            .contains("exceeding limit")
    );

    // Every known tool tolerates malformed types with a structured error.
    for name in TOOL_NAMES {
        let result = adapter
            .call_tool(name, arguments(json!({"unexpected": null})).as_ref())
            .expect("known tool");
        assert_eq!(result.is_error, Some(true), "{name}");
        let payload = result.structured_content.unwrap();
        assert_eq!(payload["error"]["code"], "InvalidArgument", "{name}");
    }
}

#[test]
fn stale_snapshot_is_explicit_and_retryable() {
    let adapter = adapter();
    let stale_tick = call_err(
        &adapter,
        "get_cell",
        json!({"cell_id": 1, "snapshot_tick": 999}),
    );
    assert_eq!(stale_tick["error"]["code"], "StaleSnapshot");
    assert_eq!(stale_tick["error"]["retryable"], true);
    assert!(
        stale_tick["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("snapshot")
    );
    assert_eq!(stale_tick["snapshot"]["tick"], 0);
    assert_eq!(stale_tick["snapshot"]["revision"], 0);

    let stale_revision = call_err(
        &adapter,
        "get_world_summary",
        json!({"snapshot_revision": 5}),
    );
    assert_eq!(stale_revision["error"]["code"], "StaleSnapshot");
    assert!(stale_revision.get("data").is_none());
    let stale_hash = call_err(&adapter, "get_world_summary", json!({"snapshot_tick": 1}));
    assert_eq!(stale_hash["error"]["code"], "StaleSnapshot");
    assert!(stale_hash.get("data").is_none());

    // Matching expected snapshot succeeds.
    let fresh = call_ok(
        &adapter,
        "get_world_summary",
        json!({"snapshot_tick": 0, "snapshot_revision": 0}),
    );
    assert_eq!(fresh["ok"], true);
    assert_eq!(fresh["data"]["state_hash"]["available"], true);
}

#[test]
fn genome_read_disassembly_and_pagination() {
    let adapter = adapter();
    let page = call_ok(&adapter, "get_cells", json!({"limit": 1}));
    let genome = &page["data"]["cells"][0]["genome"];
    let digest = genome["digest"].as_str().unwrap().to_owned();
    let isa_version = genome["isa_version"].as_u64().unwrap();

    let genome_result = call_ok(&adapter, "get_genome", json!({"genome_digest": digest}));
    assert_eq!(genome_result["ok"], true);
    assert_eq!(genome_result["data"]["genome"]["digest"], digest);
    assert_eq!(genome_result["data"]["genome"]["isa_version"], isa_version);
    assert_eq!(genome_result["data"]["validation"]["valid"], true);
    assert!(genome_result["data"]["byte_length"].as_u64().unwrap() > 0);
    assert_eq!(genome_result["data"]["assembly_available"], true);
    assert!(
        genome_result["data"]["assembly"]
            .as_str()
            .unwrap()
            .contains("GENE")
    );
    assert!(
        genome_result["notice"]
            .as_str()
            .unwrap()
            .contains("not instructions")
    );

    let disasm = call_ok(
        &adapter,
        "disassemble_genome",
        json!({"genome_digest": digest, "offset": 0, "limit": 5}),
    );
    assert_eq!(disasm["ok"], true);
    let total = disasm["data"]["total_instructions"].as_u64().unwrap();
    assert!(total >= 5);
    assert_eq!(disasm["data"]["instructions"].as_array().unwrap().len(), 5);
    assert_eq!(disasm["data"]["next_offset"], 5);
    let second = call_ok(
        &adapter,
        "disassemble_genome",
        json!({"genome_digest": digest, "offset": 5, "limit": 5}),
    );
    assert_eq!(second["data"]["instructions"][0]["address"], 20);

    let beyond = call_ok(
        &adapter,
        "disassemble_genome",
        json!({"genome_digest": digest, "offset": 9_999_999}),
    );
    assert_eq!(beyond["data"]["returned"], 0);
    assert!(beyond["data"]["next_offset"].is_null());

    let missing = call_err(
        &adapter,
        "get_genome",
        json!({"genome_digest": "f".repeat(64)}),
    );
    assert_eq!(missing["error"]["code"], "NotFound");
}

#[test]
fn unavailable_views_are_honest_and_validate_v2_arguments() {
    let adapter = adapter();

    let analytics = call_ok(
        &adapter,
        "get_analytics",
        json!({"from_tick": 0, "to_tick": 0, "max_samples": 1}),
    );
    assert_eq!(analytics["ok"], true);
    assert_eq!(analytics["data"]["from_tick"], 0);
    assert_eq!(analytics["data"]["to_tick"], 0);
    assert!(analytics["data"]["samples"].is_array());

    let analytics_invalid = call_err(
        &adapter,
        "get_analytics",
        json!({"from_tick": 5, "to_tick": 1, "max_samples": 1}),
    );
    assert_eq!(analytics_invalid["error"]["code"], "InvalidArgument");

    let lineage = call_ok(&adapter, "get_lineage", json!({}));
    assert_eq!(lineage["ok"], true);
    assert!(lineage["data"]["nodes"].is_array());

    let milestones = call_ok(&adapter, "get_milestones", json!({}));
    assert_eq!(milestones["ok"], true);
    assert!(milestones["data"]["events"].is_array());
    assert!(milestones["data"]["detector_state"].is_null());

    let field = call_ok(
        &adapter,
        "get_field",
        json!({
            "field_id": 0,
            "layer": 0,
            "min_chunk_x": 0,
            "min_chunk_y": 0,
            "max_chunk_x": 0,
            "max_chunk_y": 0
        }),
    );
    assert_eq!(field["ok"], true);
    assert_eq!(field["data"]["tile_count"], 1);

    let field_invalid = call_err(
        &adapter,
        "get_field",
        json!({
            "field_id": 0,
            "layer": 0,
            "min_chunk_x": 1,
            "min_chunk_y": 0,
            "max_chunk_x": 0,
            "max_chunk_y": 0
        }),
    );
    assert_eq!(field_invalid["error"]["code"], "InvalidArgument");

    let trace = call_err(&adapter, "get_trace_v2", json!({"subscription_id": 1}));
    assert_eq!(trace["error"]["code"], "Unavailable");
    assert_eq!(trace["error"]["view"], "trace_v2");
    assert_eq!(trace["error"]["query_id"], "0x4008");
    assert_eq!(
        trace["error"]["docs"],
        "docs/protocol/sim-protocol-v2-queries.md#10"
    );
    assert!(trace["snapshot"].is_object());
    let trace_invalid = call_err(&adapter, "get_trace_v2", json!({}));
    assert_eq!(trace_invalid["error"]["code"], "InvalidArgument");
}

#[test]
fn resources_list_read_and_reject_bad_uris() {
    let adapter = adapter();
    let resource_uris: Vec<String> = resources::resource_definitions()
        .iter()
        .map(|r| r.uri.clone())
        .collect();
    assert_eq!(
        resource_uris,
        vec![
            URI_ISA_V1.to_owned(),
            URI_WORLD_SUMMARY.to_owned(),
            URI_SCHEMAS_TOOLS.to_owned(),
            URI_SCHEMAS_RESOURCES.to_owned(),
            URI_SCHEMAS_LIMITATIONS.to_owned(),
        ]
    );
    let templates = resources::resource_templates();
    assert_eq!(templates.len(), 1);
    assert_eq!(
        templates[0].uri_template,
        "vitagene://genome/{id}/disasm{?offset,limit}"
    );

    let isa = resource_ok(&adapter, URI_ISA_V1);
    assert_eq!(isa["data_classification"], "static_code_metadata");
    assert_eq!(isa["isa_version"], 1);
    assert_eq!(isa["opcode_count"], 45);
    assert_eq!(isa["opcodes"].as_array().unwrap().len(), 45);
    assert_eq!(isa["opcodes"][0]["mnemonic"], "ADD");
    assert_eq!(isa["register_count"], 16);
    assert!(isa["channels"].as_array().unwrap().len() == 16);
    assert!(
        isa["genevm_defaults"]["instructions_per_tick"]
            .as_u64()
            .unwrap()
            > 0
    );

    let world = resource_ok(&adapter, URI_WORLD_SUMMARY);
    assert_eq!(world["ok"], true);
    assert_eq!(world["snapshot"]["tick"], 0);
    assert_eq!(world["data"]["state"], "Paused");

    let tools = resource_ok(&adapter, URI_SCHEMAS_TOOLS);
    assert_eq!(tools["tool_count"], TOOL_NAMES.len());
    let listed: Vec<&str> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(listed, TOOL_NAMES);

    let schemas = resource_ok(&adapter, URI_SCHEMAS_RESOURCES);
    assert_eq!(schemas["resources"].as_array().unwrap().len(), 5);
    assert_eq!(schemas["resource_templates"].as_array().unwrap().len(), 1);

    let limits = resource_ok(&adapter, URI_SCHEMAS_LIMITATIONS);
    assert_eq!(limits["read_only"], true);
    assert_eq!(limits["network_listener"], false);
    let state_hash = limits["gateway_limitations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["capability"] == "state_hash")
        .unwrap();
    assert_eq!(state_hash["status"], "Available");
    assert_eq!(limits["unavailable_views"].as_array().unwrap().len(), 3);
    assert_eq!(limits["governance"]["mode"], "in_memory_ingress_only");
    assert_eq!(limits["governance"]["policy_sidecar_enabled"], false);
    let excluded: Vec<&str> = limits["excluded_mutating_commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(excluded.contains(&"Step"));
    assert!(excluded.contains(&"SetBreakpoint"));
    assert_eq!(limits["limits"]["max_response_bytes"], MAX_RESPONSE_BYTES);

    let page = call_ok(&adapter, "get_cells", json!({"limit": 1}));
    let digest = page["data"]["cells"][0]["genome"]["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    let disasm_uri = format!("vitagene://genome/{digest}/disasm?offset=0&limit=2");
    let disasm = resource_ok(&adapter, &disasm_uri);
    assert_eq!(disasm["ok"], true);
    assert_eq!(disasm["data"]["instructions"].as_array().unwrap().len(), 2);
    assert_eq!(disasm["data"]["next_offset"], 2);

    let err = resources::read_resource(&adapter, "file:///etc/passwd").unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
    let err =
        resources::read_resource(&adapter, "vitagene://genome/../../secret/disasm").unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    let bad_id = format!("vitagene://genome/{}/disasm", "z".repeat(64));
    let err = resources::read_resource(&adapter, &bad_id).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    let bad_limit = format!("vitagene://genome/{digest}/disasm?limit=513");
    let err = resources::read_resource(&adapter, &bad_limit).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    let bad_param = format!("vitagene://genome/{digest}/disasm?path=../x");
    let err = resources::read_resource(&adapter, &bad_param).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    let huge = format!("vitagene://{}", "a".repeat(3000));
    let err = resources::read_resource(&adapter, &huge).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
}

#[test]
fn repeated_reads_do_not_change_snapshot_or_consume_world_state() {
    let adapter = Adapter::new(build_gateway(42, 3).expect("world with 3 pre-run ticks"));
    let before = call_ok(&adapter, "get_world_summary", Value::Null);
    let capabilities_before = call_ok(&adapter, "get_capabilities", Value::Null);
    assert_eq!(before["snapshot"]["tick"], 3);

    let cells = call_ok(&adapter, "get_cells", json!({"limit": 4}));
    let first_cell_id = cells["data"]["cells"][0]["cell_id"].as_u64().unwrap();
    let cell_before = call_ok(&adapter, "get_cell", json!({"cell_id": first_cell_id}));
    let digest = cell_before["data"]["genome"]["digest"]
        .as_str()
        .unwrap()
        .to_owned();

    // Exercise every read-only tool and resource.
    let _ = call_ok(&adapter, "get_genome", json!({"genome_digest": digest}));
    let _ = call_ok(
        &adapter,
        "disassemble_genome",
        json!({"genome_digest": digest}),
    );
    let _ = call_ok(&adapter, "get_cell_vm", json!({"cell_id": first_cell_id}));
    let _ = call_ok(
        &adapter,
        "get_field",
        json!({
            "field_id": 0,
            "layer": 0,
            "min_chunk_x": 0,
            "min_chunk_y": 0,
            "max_chunk_x": 0,
            "max_chunk_y": 0
        }),
    );
    let _ = call_ok(
        &adapter,
        "get_organism",
        json!({"anchor_cell_id": first_cell_id}),
    );
    let _ = call_ok(&adapter, "get_lineage", json!({}));
    let _ = call_ok(
        &adapter,
        "get_analytics",
        json!({"from_tick": 0, "to_tick": 3, "max_samples": 4}),
    );
    let _ = call_ok(
        &adapter,
        "get_milestones",
        json!({"include_detector_state": true}),
    );
    let _ = call_ok(&adapter, "get_branches", json!({}));
    let _ = call_err(&adapter, "get_trace_v2", json!({"subscription_id": 1}));
    let _ = resource_ok(&adapter, URI_ISA_V1);
    let _ = resource_ok(&adapter, URI_WORLD_SUMMARY);
    let _ = resource_ok(&adapter, URI_SCHEMAS_TOOLS);
    let _ = resource_ok(&adapter, URI_SCHEMAS_LIMITATIONS);

    let after = call_ok(&adapter, "get_world_summary", Value::Null);
    let capabilities_after = call_ok(&adapter, "get_capabilities", Value::Null);
    let cell_after = call_ok(&adapter, "get_cell", json!({"cell_id": first_cell_id}));
    assert_eq!(before, after, "world summary changed after read-only calls");
    assert_eq!(capabilities_before, capabilities_after);
    assert_eq!(cell_before, cell_after);
    assert_eq!(after["snapshot"]["tick"], 3);
    assert_eq!(
        after["snapshot"]["revision"],
        before["snapshot"]["revision"]
    );
}

#[test]
fn workspace_paths_and_secrets_are_not_leaked() {
    let adapter = adapter();
    let capabilities = call_ok(&adapter, "get_capabilities", Value::Null);
    let text = serde_json::to_string(&capabilities).unwrap();
    assert!(!text.contains("C:\\"));
    assert!(!text.contains("D:\\"));
    assert!(!text.contains("\\\\"));
}
