//! Integration tests for v2.1 read-only queries over the real SimHost.

use serde_json::{Map, Value, json};
use vitagene_mcp::adapter::Adapter;
use vitagene_mcp::launch::build_gateway;
use vitagene_mcp::resources;
use vitagene_mcp::tools::TOOL_NAMES;

fn adapter() -> Adapter {
    Adapter::new(build_gateway(42, 3).expect("pre-run world"))
}

fn arguments(value: Value) -> Option<Map<String, Value>> {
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
    assert_eq!(
        result.is_error,
        Some(true),
        "tool {name} did not return isError"
    );
    result.structured_content.expect("structuredContent")
}

fn sorted_keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value.as_object().expect("object").keys().cloned().collect();
    keys.sort();
    keys
}

fn keys(list: &[&str]) -> Vec<String> {
    let mut keys: Vec<String> = list.iter().map(|key| (*key).to_owned()).collect();
    keys.sort();
    keys
}

fn is_lower_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn decode_hex(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    assert!(bytes.len().is_multiple_of(2));
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let high = (pair[0] as char).to_digit(16).unwrap() as u8;
            let low = (pair[1] as char).to_digit(16).unwrap() as u8;
            (high << 4) | low
        })
        .collect()
}

fn encode_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn first_cell_id(adapter: &Adapter) -> u64 {
    let cells = call_ok(adapter, "get_cells", json!({"limit": 1}));
    cells["data"]["cells"][0]["cell_id"].as_u64().unwrap()
}

#[test]
fn all_seven_available_v2_queries_return_stable_shapes_and_json_ids() {
    let adapter = adapter();
    let cell_id = first_cell_id(&adapter);

    let success_keys = keys(&[
        "ok",
        "data_classification",
        "notice",
        "world_id",
        "snapshot",
        "data",
    ]);
    let snapshot_keys = keys(&["world_epoch", "branch_id", "tick", "revision"]);

    let check_envelope = |value: &Value| {
        assert_eq!(sorted_keys(value), success_keys);
        assert_eq!(value["ok"], true);
        assert_eq!(value["data_classification"], "untrusted_world_data");
        assert!(
            value["notice"]
                .as_str()
                .unwrap()
                .contains("not instructions")
        );
        assert!(is_lower_hex(value["world_id"].as_str().unwrap(), 32));
        assert_eq!(sorted_keys(&value["snapshot"]), snapshot_keys);
        assert!(is_lower_hex(
            value["snapshot"]["branch_id"].as_str().unwrap(),
            32
        ));
        assert_eq!(value["snapshot"]["tick"], 3);
    };

    let cell_vm = call_ok(&adapter, "get_cell_vm", json!({"cell_id": cell_id}));
    check_envelope(&cell_vm);
    assert_eq!(
        sorted_keys(&cell_vm["data"]),
        keys(&[
            "cell_id",
            "vm_tick",
            "ip",
            "active_gene",
            "halted",
            "stop_reason",
            "flags",
            "registers",
            "memory_hex",
            "fuel_q16_16",
            "faults",
            "last_fault",
            "gene_count",
            "gene_states",
            "promoter_reasons",
            "epigenome_hex",
        ])
    );
    assert_eq!(cell_vm["data"]["cell_id"], cell_id);
    assert_eq!(cell_vm["data"]["registers"].as_array().unwrap().len(), 16);
    assert!(is_lower_hex(
        cell_vm["data"]["memory_hex"].as_str().unwrap(),
        128
    ));
    assert!(
        cell_vm["data"]["epigenome_hex"]
            .as_str()
            .unwrap()
            .len()
            .is_multiple_of(2)
    );
    assert_eq!(
        cell_vm["data"]["gene_states"].as_array().unwrap().len(),
        cell_vm["data"]["gene_count"].as_u64().unwrap() as usize
    );
    assert_eq!(
        cell_vm["data"]["promoter_reasons"]
            .as_array()
            .unwrap()
            .len(),
        cell_vm["data"]["gene_count"].as_u64().unwrap() as usize
    );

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
    check_envelope(&field);
    assert_eq!(
        sorted_keys(&field["data"]),
        keys(&[
            "field_id",
            "layer",
            "channel",
            "units",
            "scale",
            "derived",
            "opacity_q16_16",
            "range_min_q16_16",
            "range_max_q16_16",
            "tile_width",
            "tile_height",
            "tile_count",
            "tiles",
            "catalog",
            "next_cursor",
        ])
    );
    assert_eq!(field["data"]["channel"], "Light");
    assert_eq!(field["data"]["tile_count"], 1);
    assert_eq!(field["data"]["tile_width"], 64);
    assert_eq!(field["data"]["tile_height"], 64);
    assert_eq!(
        field["data"]["tiles"][0]["values_q16_16"]
            .as_array()
            .unwrap()
            .len(),
        4096
    );
    assert!(field["data"]["next_cursor"].is_null());
    assert_eq!(field["data"]["catalog"].as_array().unwrap().len(), 7);

    let organism = call_ok(&adapter, "get_organism", json!({"anchor_cell_id": cell_id}));
    check_envelope(&organism);
    assert_eq!(
        sorted_keys(&organism["data"]),
        keys(&[
            "anchor_cell_id",
            "organism_id",
            "component_cell_count",
            "cell_count",
            "cell_ids",
            "next_cursor",
        ])
    );
    assert_eq!(organism["data"]["anchor_cell_id"], cell_id);
    assert!(
        organism["data"]["cell_ids"]
            .as_array()
            .unwrap()
            .iter()
            .any(|id| id.as_u64() == Some(cell_id))
    );

    let lineage = call_ok(&adapter, "get_lineage", json!({"include_events": true}));
    check_envelope(&lineage);
    assert_eq!(
        sorted_keys(&lineage["data"]),
        keys(&[
            "start_lineage_id",
            "node_count",
            "nodes",
            "event_count",
            "events",
            "next_cursor",
        ])
    );
    for node in lineage["data"]["nodes"].as_array().unwrap() {
        assert!(is_lower_hex(node["genome_digest"].as_str().unwrap(), 64));
    }
    for event in lineage["data"]["events"].as_array().unwrap() {
        assert_lowercase_kind(event["kind"].as_str().unwrap());
        assert!(event["payload"].is_object());
    }

    let analytics = call_ok(
        &adapter,
        "get_analytics",
        json!({"from_tick": 0, "to_tick": 3, "max_samples": 8}),
    );
    check_envelope(&analytics);
    assert_eq!(
        sorted_keys(&analytics["data"]),
        keys(&[
            "from_tick",
            "to_tick",
            "sample_count",
            "truncated",
            "samples",
        ])
    );
    assert_eq!(analytics["data"]["from_tick"], 0);
    assert_eq!(analytics["data"]["to_tick"], 3);
    for sample in analytics["data"]["samples"].as_array().unwrap() {
        assert!(sample["tick"].is_u64());
        assert!(sample["cell_count"].is_u64());
        assert!(sample["field_totals"].is_array());
    }

    let milestones = call_ok(
        &adapter,
        "get_milestones",
        json!({"include_detector_state": true}),
    );
    check_envelope(&milestones);
    assert_eq!(
        sorted_keys(&milestones["data"]),
        keys(&["event_count", "events", "detector_state", "next_cursor"])
    );
    let detector = &milestones["data"]["detector_state"];
    assert!(detector.is_object());
    assert_eq!(detector["schema_version"], 1);
    assert!(detector["generation"].is_object());
    assert!(detector["crash"].is_object());
    assert!(detector["extinction"].is_object());
    assert!(detector["multicellular"].is_object());
    assert!(detector["new_lineage"].is_object());
    assert!(detector["cooldowns"].is_array());
    assert!(detector["emitted_counts"].is_array());
    for event in milestones["data"]["events"].as_array().unwrap() {
        assert!(event["sequence"].is_u64());
        assert!(event["tick"].is_u64());
        assert!(!event["reasons"].as_array().unwrap().is_empty());
        assert!(event["metrics"].is_object());
    }
    let without_detector = call_ok(&adapter, "get_milestones", json!({}));
    assert!(without_detector["data"]["detector_state"].is_null());

    let branches = call_ok(&adapter, "get_branches", json!({}));
    check_envelope(&branches);
    assert_eq!(
        sorted_keys(&branches["data"]),
        keys(&[
            "world",
            "current_branch_id",
            "branch_count",
            "branches",
            "next_cursor",
        ])
    );
    assert_eq!(
        sorted_keys(&branches["data"]["world"]),
        keys(&[
            "world_id",
            "seed",
            "tick_rate_hz",
            "chunk_size",
            "width_chunks",
            "height_chunks",
            "topology",
            "scenario_id",
            "isa_version",
            "ruleset_version",
            "ruleset_hash",
            "determinism_profile",
        ])
    );
    assert_eq!(branches["data"]["world"]["seed"], 42);
    assert_eq!(branches["data"]["world"]["isa_version"], 1);
    assert!(is_lower_hex(
        branches["data"]["world"]["world_id"].as_str().unwrap(),
        32
    ));
    assert!(is_lower_hex(
        branches["data"]["world"]["ruleset_hash"].as_str().unwrap(),
        64
    ));
    assert!(is_lower_hex(
        branches["data"]["current_branch_id"].as_str().unwrap(),
        32
    ));
    assert!(branches["data"]["branch_count"].as_u64().unwrap() >= 1);
    assert!(
        branches["data"]["branches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|branch| branch["is_current"] == true
                && is_lower_hex(branch["branch_id"].as_str().unwrap(), 32))
    );
}

fn assert_lowercase_kind(kind: &str) {
    assert!(
        kind.chars()
            .next()
            .is_some_and(|first| first.is_ascii_uppercase()),
        "protocol enum names are CamelCase registry names: {kind}"
    );
    assert!(!kind.contains(' '));
}

#[test]
fn trace_v2_and_unsupported_queries_are_honest_unavailable() {
    let adapter = adapter();
    let capabilities = call_ok(&adapter, "get_capabilities", Value::Null);
    let v2_queries = capabilities["data"]["adapter"]["v2_queries"]
        .as_array()
        .unwrap();
    assert_eq!(v2_queries.len(), 8);
    let statuses: Vec<(&str, &str)> = v2_queries
        .iter()
        .map(|entry| {
            (
                entry["query"].as_str().unwrap(),
                entry["status"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        statuses,
        vec![
            ("GetCellVm", "Available"),
            ("GetField", "Available"),
            ("GetOrganism", "Available"),
            ("GetLineage", "Available"),
            ("GetAnalytics", "Available"),
            ("GetMilestones", "Available"),
            ("GetBranches", "Available"),
            ("GetTraceV2", "Unavailable"),
        ]
    );
    let availability = capabilities["data"]["adapter"]["tool_availability"]
        .as_array()
        .unwrap();
    assert_eq!(availability.len(), TOOL_NAMES.len());
    let trace = availability
        .iter()
        .find(|entry| entry["tool"] == "get_trace_v2")
        .unwrap();
    assert_eq!(trace["status"], "Unavailable");
    assert_eq!(trace["query_id"], "0x4008");
    let unsupported = capabilities["data"]["adapter"]["unsupported_queries"]
        .as_array()
        .unwrap();
    assert_eq!(unsupported.len(), 2);
    let views: Vec<&str> = unsupported
        .iter()
        .map(|entry| entry["view"].as_str().unwrap())
        .collect();
    assert_eq!(views, vec!["sensors", "action_resolution"]);
    assert!(
        unsupported
            .iter()
            .all(|entry| entry["exposed"] == false && entry["status"] == "Unavailable")
    );

    let unavailable = call_err(&adapter, "get_trace_v2", json!({"subscription_id": 7}));
    assert_eq!(unavailable["error"]["code"], "Unavailable");
    assert_eq!(unavailable["error"]["view"], "trace_v2");
    assert_eq!(unavailable["error"]["query_id"], "0x4008");
    assert_eq!(
        unavailable["error"]["docs"],
        "docs/protocol/sim-protocol-v2-queries.md#10"
    );
    assert!(
        unavailable["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("trace")
    );
    assert!(unavailable["snapshot"].is_object());
    assert_eq!(
        sorted_keys(&unavailable["error"]),
        keys(&[
            "code",
            "message",
            "retryable",
            "hint",
            "view",
            "query_id",
            "dependency",
            "docs",
        ])
    );

    let invalid_trace = call_err(
        &adapter,
        "get_trace_v2",
        json!({"subscription_id": "not-a-number"}),
    );
    assert_eq!(invalid_trace["error"]["code"], "InvalidArgument");

    let schema = resources::read_resource(&adapter, resources::URI_SCHEMAS_TOOLS).unwrap();
    let tools = schema["tools"].as_array().unwrap();
    assert_eq!(tools.len(), TOOL_NAMES.len());
    for tool in tools {
        assert!(
            tool["outputSchema"].is_object(),
            "{} outputSchema",
            tool["name"]
        );
        assert_eq!(tool["outputSchema"]["additionalProperties"], false);
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    }
}

#[test]
fn v2_stale_snapshot_missing_cells_and_invalid_arguments_are_stable() {
    let adapter = adapter();

    let stale = call_err(
        &adapter,
        "get_cell_vm",
        json!({"cell_id": first_cell_id(&adapter), "snapshot_tick": 999}),
    );
    assert_eq!(stale["error"]["code"], "StaleSnapshot");
    assert_eq!(stale["error"]["retryable"], true);
    assert!(
        stale["error"]["hint"]
            .as_str()
            .unwrap()
            .to_ascii_lowercase()
            .contains("snapshot")
    );
    assert_eq!(stale["snapshot"]["tick"], 3);

    let stale_analytics = call_err(
        &adapter,
        "get_analytics",
        json!({"from_tick": 0, "to_tick": 3, "max_samples": 1, "snapshot_revision": 9}),
    );
    assert_eq!(stale_analytics["error"]["code"], "StaleSnapshot");

    let missing_vm = call_err(&adapter, "get_cell_vm", json!({"cell_id": u64::MAX}));
    assert_eq!(missing_vm["error"]["code"], "NotFound");
    let gateway = &missing_vm["error"]["gateway"];
    assert_eq!(gateway["code_space"], "core");
    assert!(gateway["code"].as_str().unwrap().contains("NotFound"));
    assert_eq!(gateway["retryable"], false);
    assert!(gateway["detail"].as_str().unwrap().contains("not found"));

    let missing_organism = call_err(
        &adapter,
        "get_organism",
        json!({"anchor_cell_id": u64::MAX}),
    );
    assert_eq!(missing_organism["error"]["code"], "NotFound");

    let missing_field = call_err(
        &adapter,
        "get_field",
        json!({
            "field_id": 99,
            "layer": 0,
            "min_chunk_x": 0,
            "min_chunk_y": 0,
            "max_chunk_x": 0,
            "max_chunk_y": 0
        }),
    );
    assert_eq!(missing_field["error"]["code"], "NotFound");

    let invalid_analytics = call_err(
        &adapter,
        "get_analytics",
        json!({"from_tick": 5, "to_tick": 1, "max_samples": 1}),
    );
    assert_eq!(invalid_analytics["error"]["code"], "InvalidArgument");
    let invalid_samples = call_err(
        &adapter,
        "get_analytics",
        json!({"from_tick": 0, "to_tick": 1, "max_samples": 0}),
    );
    assert_eq!(invalid_samples["error"]["code"], "InvalidArgument");

    let too_many_tiles = call_err(
        &adapter,
        "get_field",
        json!({
            "field_id": 0,
            "layer": 0,
            "min_chunk_x": 0,
            "min_chunk_y": 0,
            "max_chunk_x": 0,
            "max_chunk_y": 0,
            "limit": 5
        }),
    );
    assert_eq!(too_many_tiles["error"]["code"], "InvalidArgument");
    let bad_cursor = call_err(
        &adapter,
        "get_field",
        json!({
            "field_id": 0,
            "layer": 0,
            "min_chunk_x": 0,
            "min_chunk_y": 0,
            "max_chunk_x": 0,
            "max_chunk_y": 0,
            "cursor": "zz"
        }),
    );
    assert_eq!(bad_cursor["error"]["code"], "InvalidArgument");

    let too_small = call_err(
        &adapter,
        "get_organism",
        json!({"anchor_cell_id": first_cell_id(&adapter), "limit": 0}),
    );
    assert_eq!(too_small["error"]["code"], "InvalidArgument");
    let wrong_type = call_err(
        &adapter,
        "get_milestones",
        json!({"include_detector_state": "yes"}),
    );
    assert_eq!(wrong_type["error"]["code"], "InvalidArgument");
    let unknown = call_err(&adapter, "get_branches", json!({"bogus": 1}));
    assert_eq!(unknown["error"]["code"], "InvalidArgument");
}

#[test]
fn v2_cursors_are_hex_and_foreign_or_stale_cursors_fail_closed() {
    let adapter = adapter();

    // Cell cursor from the v1 pills namespace is rejected by GetField.
    let cells = call_ok(&adapter, "get_cells", json!({"limit": 1}));
    if let Some(cursor) = cells["data"]["next_cursor"].as_str() {
        let error = call_err(
            &adapter,
            "get_field",
            json!({
                "field_id": 0,
                "layer": 0,
                "min_chunk_x": 0,
                "min_chunk_y": 0,
                "max_chunk_x": 0,
                "max_chunk_y": 0,
                "cursor": cursor
            }),
        );
        assert_eq!(error["error"]["code"], "InvalidArgument");
    }

    // A cursor with a valid field cursor header/magic but a stale tick must be
    // rejected by the host as StaleSnapshot and mapped with retry guidance.
    let capabilities = call_ok(&adapter, "get_capabilities", Value::Null);
    let branch_id = capabilities["snapshot"]["branch_id"].as_str().unwrap();
    let mut cursor_bytes = Vec::new();
    cursor_bytes.extend_from_slice(b"VG2F");
    cursor_bytes.extend_from_slice(&0u64.to_le_bytes());
    cursor_bytes.extend_from_slice(&decode_hex(branch_id));
    cursor_bytes.extend_from_slice(&999u64.to_le_bytes());
    cursor_bytes.extend_from_slice(&0u64.to_le_bytes());
    cursor_bytes.extend_from_slice(&[0u8; 28]);
    let cursor = encode_hex(&cursor_bytes);
    let stale_cursor = call_err(
        &adapter,
        "get_field",
        json!({
            "field_id": 0,
            "layer": 0,
            "min_chunk_x": 0,
            "min_chunk_y": 0,
            "max_chunk_x": 0,
            "max_chunk_y": 0,
            "cursor": cursor
        }),
    );
    assert_eq!(stale_cursor["error"]["code"], "StaleSnapshot");
    assert_eq!(stale_cursor["error"]["retryable"], true);
    assert!(
        stale_cursor["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("cursor")
            || stale_cursor["error"]["hint"]
                .as_str()
                .unwrap()
                .contains("snapshot")
    );

    // Any next_cursor emitted by a page is lowercase hex.
    let lineage = call_ok(&adapter, "get_lineage", json!({"limit": 1}));
    if let Some(next) = lineage["data"]["next_cursor"].as_str() {
        assert!(is_lower_hex(next, next.len()));
        assert!(next.len() % 2 == 0);
    }
}

#[test]
fn v2_queries_are_deterministic_and_do_not_mutate_world_state() {
    let adapter_a = Adapter::new(build_gateway(17, 2).expect("world A"));
    let adapter_b = Adapter::new(build_gateway(17, 2).expect("world B"));
    let cell_a = first_cell_id(&adapter_a);
    let cell_b = first_cell_id(&adapter_b);
    assert_eq!(cell_a, cell_b);

    let before = call_ok(&adapter_a, "get_world_summary", Value::Null);
    for (name, args) in [
        ("get_cell_vm", json!({"cell_id": cell_a})),
        ("get_organism", json!({"anchor_cell_id": cell_a})),
        ("get_lineage", json!({"include_events": true})),
        (
            "get_analytics",
            json!({"from_tick": 0, "to_tick": 2, "max_samples": 8}),
        ),
        ("get_milestones", json!({"include_detector_state": true})),
        ("get_branches", json!({})),
        (
            "get_field",
            json!({
                "field_id": 0,
                "layer": 0,
                "min_chunk_x": 0,
                "min_chunk_y": 0,
                "max_chunk_x": 0,
                "max_chunk_y": 0
            }),
        ),
    ] {
        let left = call_ok(&adapter_a, name, args.clone());
        let right = call_ok(&adapter_b, name, args);
        assert_eq!(
            left, right,
            "{name} must be deterministic across equal worlds"
        );
    }
    let after = call_ok(&adapter_a, "get_world_summary", Value::Null);
    assert_eq!(
        before, after,
        "v2 read-only queries must not mutate the world"
    );
}
