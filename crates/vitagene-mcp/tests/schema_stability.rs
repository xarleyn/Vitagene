//! Golden/schema-stability tests: tool names, input/output schemas and stable
//! adapter error codes are pinned so accidental public-surface changes fail.

use serde_json::{Value, json};
use vitagene_mcp::adapter::Adapter;
use vitagene_mcp::error::ErrorCode;
use vitagene_mcp::launch::build_gateway;
use vitagene_mcp::tools::{TOOL_NAMES, tool_definitions};

const EXPECTED_TOOL_NAMES: &[&str] = &[
    "get_capabilities",
    "get_world_summary",
    "get_cell",
    "get_cells",
    "get_genome",
    "disassemble_genome",
    "get_cell_vm",
    "get_field",
    "get_organism",
    "get_lineage",
    "get_analytics",
    "get_milestones",
    "get_branches",
    "get_trace_v2",
];

const EXPECTED_ERROR_CODES: &[&str] = &[
    "InvalidArgument",
    "Unavailable",
    "StaleSnapshot",
    "NotFound",
    "Timeout",
    "ResponseTooLarge",
    "QuotaExceeded",
    "PolicyDenied",
    "Busy",
    "Gateway",
    "Internal",
];

fn sorted_keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value.as_object().expect("object").keys().cloned().collect();
    keys.sort();
    keys
}

fn argument_errors(adapter: &Adapter, name: &str, args: Value) -> Value {
    let map = match args {
        Value::Object(map) => Some(map),
        Value::Null => None,
        other => panic!("unexpected args {other}"),
    };
    let result = adapter
        .call_tool(name, map.as_ref())
        .expect("known tool returns result");
    assert_eq!(result.is_error, Some(true));
    result.structured_content.expect("structuredContent")
}

#[test]
fn tool_names_and_error_codes_are_pinned() {
    let definitions = tool_definitions();
    let names: Vec<&str> = definitions.iter().map(|tool| tool.name.as_ref()).collect();
    assert_eq!(names, EXPECTED_TOOL_NAMES);
    assert_eq!(TOOL_NAMES, EXPECTED_TOOL_NAMES);

    let codes: Vec<&str> = ErrorCode::ALL.iter().map(|code| code.as_str()).collect();
    assert_eq!(codes, EXPECTED_ERROR_CODES);
}

#[test]
fn tool_definitions_match_golden_schema_fixture() {
    let actual = serde_json::to_value(tool_definitions()).expect("serialize tools");
    let golden_text = include_str!("fixtures/tool_definitions.golden.json");
    let golden: Value = serde_json::from_str(golden_text).expect("parse golden fixture");
    assert_eq!(
        actual, golden,
        "tool definitions changed; update the fixture deliberately if this is an intentional schema change"
    );
}

#[test]
fn state_hash_schema_is_shared_versioned_and_matches_summary_fields() {
    let tools = serde_json::to_value(tool_definitions()).unwrap();
    let capabilities = &tools[0]["outputSchema"]["properties"]["data"]["properties"];
    let summary = &tools[1]["outputSchema"]["properties"]["data"]["properties"];
    let hash = &capabilities["state_hash"];
    assert_eq!(hash, &summary["state_hash"]);
    assert_eq!(hash["properties"]["schema_version"]["const"], 1);
    assert_eq!(
        hash["properties"]["state_hash"]["pattern"],
        "^[0-9a-f]{64}$"
    );
    assert_eq!(hash["required"], json!(["available"]));
    assert_eq!(hash["oneOf"][0]["required"], json!(["state_hash"]));
    assert_eq!(hash["oneOf"][1]["required"], json!(["reason"]));
    assert_eq!(hash["additionalProperties"], false);
    assert_eq!(summary["world_meta"]["type"], "object");
}

#[test]
fn output_and_input_schemas_are_strict_and_pinned_per_tool() {
    let tools = tool_definitions();
    for tool in &tools {
        let name = tool.name.as_ref();
        assert_eq!(
            tool.input_schema.get("type").and_then(Value::as_str),
            Some("object"),
            "{name}"
        );
        assert_eq!(
            tool.input_schema
                .get("additionalProperties")
                .and_then(Value::as_bool),
            Some(false),
            "{name} input schema must be strict"
        );
        let output = tool.output_schema.as_ref().expect("output schema required");
        assert_eq!(
            output.get("type").and_then(Value::as_str),
            Some("object"),
            "{name}"
        );
        assert_eq!(
            output.get("additionalProperties").and_then(Value::as_bool),
            Some(false),
            "{name} output schema must be strict"
        );
        assert_eq!(
            sorted_keys(&Value::Object(output.as_ref().clone())),
            vec![
                "$schema".to_owned(),
                "additionalProperties".to_owned(),
                "properties".to_owned(),
                "required".to_owned(),
                "type".to_owned(),
            ]
        );
        let output_props = output
            .get("properties")
            .and_then(Value::as_object)
            .expect("output properties");
        assert_eq!(
            sorted_keys(&Value::Object(output_props.clone())),
            vec![
                "data".to_owned(),
                "data_classification".to_owned(),
                "notice".to_owned(),
                "ok".to_owned(),
                "snapshot".to_owned(),
                "world_id".to_owned(),
            ]
        );
    }
}

#[test]
fn error_envelopes_keep_stable_codes_and_shapes() {
    let adapter = Adapter::new(build_gateway(42, 0).expect("world"));

    let invalid = argument_errors(&adapter, "get_cell", json!({}));
    assert_eq!(invalid["error"]["code"], "InvalidArgument");
    assert_eq!(
        sorted_keys(&invalid),
        vec![
            "data_classification".to_owned(),
            "error".to_owned(),
            "notice".to_owned(),
            "ok".to_owned(),
            "world_id".to_owned(),
        ]
    );
    assert_eq!(invalid["ok"], false);
    assert_eq!(
        sorted_keys(&invalid["error"]),
        vec![
            "code".to_owned(),
            "message".to_owned(),
            "retryable".to_owned(),
        ]
    );

    let stale = argument_errors(
        &adapter,
        "get_cell",
        json!({"cell_id": 1, "snapshot_tick": 99}),
    );
    assert_eq!(stale["error"]["code"], "StaleSnapshot");
    assert_eq!(stale["error"]["retryable"], true);
    assert_eq!(
        sorted_keys(&stale["error"]),
        vec![
            "code".to_owned(),
            "hint".to_owned(),
            "message".to_owned(),
            "retryable".to_owned(),
        ]
    );
    assert!(stale["snapshot"].is_object());

    let not_found = argument_errors(&adapter, "get_cell_vm", json!({"cell_id": u64::MAX}));
    assert_eq!(not_found["error"]["code"], "NotFound");
    assert_eq!(
        sorted_keys(&not_found["error"]),
        vec![
            "code".to_owned(),
            "gateway".to_owned(),
            "message".to_owned(),
            "retryable".to_owned(),
        ]
    );
    assert_eq!(
        sorted_keys(&not_found["error"]["gateway"]),
        vec![
            "code".to_owned(),
            "code_id".to_owned(),
            "code_space".to_owned(),
            "detail".to_owned(),
            "retryable".to_owned(),
        ]
    );

    let unavailable = argument_errors(&adapter, "get_trace_v2", json!({"subscription_id": 1}));
    assert_eq!(unavailable["error"]["code"], "Unavailable");
    assert_eq!(
        sorted_keys(&unavailable["error"]),
        vec![
            "code".to_owned(),
            "dependency".to_owned(),
            "docs".to_owned(),
            "hint".to_owned(),
            "message".to_owned(),
            "query_id".to_owned(),
            "retryable".to_owned(),
            "view".to_owned(),
        ]
    );
    assert_eq!(unavailable["error"]["query_id"], "0x4008");
}
