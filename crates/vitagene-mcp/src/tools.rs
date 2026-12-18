//! Read-only MCP tool definitions (deterministic order, strict JSON schemas).

use rmcp::model::{JsonObject, Tool, ToolAnnotations};
use serde_json::{Map, Value, json};

use crate::limits::{DEFAULT_DISASM_LIMIT, DEFAULT_PAGE_LIMIT, MAX_DISASM_LIMIT, MAX_PAGE_LIMIT};
use vitagene_protocol::sim_v2_queries::SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES;

/// All tool names exposed by this adapter, in deterministic `tools/list` order.
pub const TOOL_NAMES: &[&str] = &[
    "get_capabilities",
    "get_world_summary",
    "get_cell",
    "get_cells",
    "get_genome",
    "disassemble_genome",
    "get_analytics",
    "get_lineage",
    "get_milestones",
    "get_field",
];

/// Returns true when `name` is one of the read-only adapter tools.
pub fn is_known_tool(name: &str) -> bool {
    TOOL_NAMES.contains(&name)
}

fn tool_schema(properties: Value, required: &[&str]) -> JsonObject {
    let mut schema = Map::new();
    schema.insert(
        "$schema".to_owned(),
        json!("https://json-schema.org/draft/2020-12/schema"),
    );
    schema.insert("type".to_owned(), json!("object"));
    schema.insert("properties".to_owned(), properties);
    if !required.is_empty() {
        schema.insert("required".to_owned(), json!(required));
    }
    schema.insert("additionalProperties".to_owned(), json!(false));
    schema
}

fn snapshot_fields() -> Vec<(&'static str, Value)> {
    vec![
        (
            "snapshot_tick",
            json!({
                "type": "integer",
                "minimum": 0,
                "description": "Optional expected committed tick. If it differs from the current snapshot, the call fails with code StaleSnapshot."
            }),
        ),
        (
            "snapshot_revision",
            json!({
                "type": "integer",
                "minimum": 0,
                "description": "Optional expected committed revision. If it differs from the current snapshot, the call fails with code StaleSnapshot."
            }),
        ),
    ]
}

fn with_snapshot_fields(extra: Value) -> Value {
    let mut map = match extra {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    for (key, value) in snapshot_fields() {
        map.insert(key.to_owned(), value);
    }
    Value::Object(map)
}

fn with_page_fields(props: Value) -> Value {
    let Value::Object(mut map) = props else {
        return props;
    };
    if let Value::Object(page) = page_fields() {
        for (key, value) in page {
            map.insert(key, value);
        }
    }
    Value::Object(map)
}

fn page_fields() -> Value {
    json!({
        "limit": {
            "type": "integer",
            "minimum": 1,
            "maximum": MAX_PAGE_LIMIT,
            "default": DEFAULT_PAGE_LIMIT,
            "description": "Page size accepted by the adapter."
        },
        "cursor": {
            "type": "string",
            "maxLength": crate::limits::MAX_CURSOR_HEX_CHARS,
            "description": "Opaque gateway cursor encoded as lowercase hexadecimal; pass next_cursor from the previous page."
        }
    })
}

fn genome_digest_property() -> Value {
    json!({
        "type": "string",
        "pattern": "^[0-9a-fA-F]{64}$",
        "minLength": 64,
        "maxLength": 64,
        "description": "Content-addressed genome digest (BLAKE3 domain VGEG1, 32 bytes) as 64 hexadecimal characters."
    })
}

fn isa_version_property() -> Value {
    json!({
        "type": "integer",
        "minimum": 1,
        "default": u32::from(vitagene_genome::ISA_VERSION),
        "description": "ISA version of the genome; defaults to the ISA v1 version."
    })
}

fn read_only_annotations() -> ToolAnnotations {
    ToolAnnotations::new()
        .read_only(true)
        .destructive(false)
        .idempotent(true)
        .open_world(false)
}

fn tool(name: &str, description: &str, schema: JsonObject) -> Tool {
    Tool::new(name.to_owned(), description.to_owned(), schema)
        .with_annotations(read_only_annotations())
}

/// Builds the deterministic list of read-only tool definitions.
pub fn tool_definitions() -> Vec<Tool> {
    let mut tools = Vec::with_capacity(TOOL_NAMES.len());

    tools.push(tool(
        "get_capabilities",
        "Read adapter/gateway capabilities, MCP versions, limits, launch configuration summary and the current snapshot binding. Read-only.",
        tool_schema(Value::Object(Map::new()), &[]),
    ));

    tools.push(tool(
        "get_world_summary",
        "Read the committed world summary (tick, state, live cell/bond/genome counts, birth depth) and deterministic launch configuration summary. Read-only.",
        tool_schema(
            with_snapshot_fields(Value::Object(Map::new())),
            &[],
        ),
    ));

    tools.push(tool(
        "get_cell",
        "Read committed details of one live cell (Q16.16 position/velocity/energy fields, genome reference, bonds) by cell_id. Read-only.",
        tool_schema(
            with_snapshot_fields(json!({
                "cell_id": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "Stable cell identifier."
                }
            })),
            &["cell_id"],
        ),
    ));

    tools.push(tool(
        "get_cells",
        "Read one page of live cell summaries, optionally filtered by inclusive Q16.16 world bounds. Uses opaque hex cursors; adapter cap is 256 cells per page. Read-only.",
        tool_schema(
            with_page_fields(with_snapshot_fields(json!({
                "bounds": {
                    "type": "object",
                    "properties": {
                        "min_x_q16_16": {"type": "integer"},
                        "min_y_q16_16": {"type": "integer"},
                        "max_x_q16_16": {"type": "integer"},
                        "max_y_q16_16": {"type": "integer"}
                    },
                    "required": ["min_x_q16_16", "min_y_q16_16", "max_x_q16_16", "max_y_q16_16"],
                    "additionalProperties": false
                }
            }))),
            &[],
        ),
    ));

    tools.push(tool(
        "get_genome",
        "Read an interned genome by content-addressed digest via GetGenome, with canonical validation stats and (when within limits) disassembly text. Read-only.",
        tool_schema(
            with_snapshot_fields(json!({
                "genome_digest": genome_digest_property(),
                "isa_version": isa_version_property()
            })),
            &["genome_digest"],
        ),
    ));

    tools.push(tool(
        "disassemble_genome",
        "Disassemble an interned genome via DisassembleGenome with offset/limit pagination (max 512 instructions per page). Read-only.",
        tool_schema(
            with_snapshot_fields(json!({
                "genome_digest": genome_digest_property(),
                "isa_version": isa_version_property(),
                "offset": {
                    "type": "integer",
                    "minimum": 0,
                    "default": 0,
                    "description": "Zero-based instruction offset."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_DISASM_LIMIT,
                    "default": DEFAULT_DISASM_LIMIT,
                    "description": "Number of instructions per page."
                }
            })),
            &["genome_digest"],
        ),
    ));

    tools.push(tool(
        "get_analytics",
        "Honest unavailable view: GetAnalytics (protocol v2.1 DTO exists, host execution deferred). Arguments are validated against the v2.1 query DTO and then an Unavailable error is returned. Read-only.",
        tool_schema(
            with_snapshot_fields(json!({
                "from_tick": {"type": "integer", "minimum": 0},
                "to_tick": {"type": "integer", "minimum": 0},
                "max_samples": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES
                }
            })),
            &["from_tick", "to_tick", "max_samples"],
        ),
    ));

    tools.push(tool(
        "get_lineage",
        "Honest unavailable view: GetLineage (protocol v2.1 DTO exists, host execution deferred). Arguments are validated against the v2.1 query DTO and then an Unavailable error is returned. Read-only.",
        tool_schema(
            with_page_fields(with_snapshot_fields(json!({
                "start_lineage_id": {"type": "integer", "minimum": 0},
                "include_events": {"type": "boolean", "default": false}
            }))),
            &[],
        ),
    ));

    tools.push(tool(
        "get_milestones",
        "Honest unavailable view: GetMilestones (protocol v2.1 DTO exists, host execution deferred). Arguments are validated against the v2.1 query DTO and then an Unavailable error is returned. Read-only.",
        tool_schema(
            with_page_fields(with_snapshot_fields(json!({
                "include_detector_state": {"type": "boolean", "default": false}
            }))),
            &[],
        ),
    ));

    tools.push(tool(
        "get_field",
        "Honest unavailable view: GetField (protocol v2.1 DTO exists, host execution deferred). Arguments are validated against the v2.1 query DTO and then an Unavailable error is returned. Read-only.",
        tool_schema(
            with_page_fields(with_snapshot_fields(json!({
                "field_id": {"type": "integer", "minimum": 0, "maximum": 65535},
                "layer": {"type": "integer", "minimum": 0, "maximum": 65535},
                "min_chunk_x": {"type": "integer", "minimum": -2147483648, "maximum": 2147483647},
                "min_chunk_y": {"type": "integer", "minimum": -2147483648, "maximum": 2147483647},
                "max_chunk_x": {"type": "integer", "minimum": -2147483648, "maximum": 2147483647},
                "max_chunk_y": {"type": "integer", "minimum": -2147483648, "maximum": 2147483647}
            }))),
            &[
                "field_id",
                "layer",
                "min_chunk_x",
                "min_chunk_y",
                "max_chunk_x",
                "max_chunk_y",
            ],
        ),
    ));

    debug_assert_eq!(tools.len(), TOOL_NAMES.len());
    tools
}

/// Machine-readable list of unavailable views for the limitations resource.
pub fn unavailable_views_json() -> Value {
    json!([
        {
            "tool": "get_analytics",
            "view": "analytics",
            "query_id": "0x4005",
            "status": "Unavailable",
            "reason": "vitagene-protocol::sim_v2_queries defines AnalyticsViewV1 and GetAnalyticsQueryV1, but host execution in vitagene-scheduler/SimHost is deferred; SimHost implements Simulation Gateway v1 only."
        },
        {
            "tool": "get_lineage",
            "view": "lineage",
            "query_id": "0x4004",
            "status": "Unavailable",
            "reason": "vitagene-protocol::sim_v2_queries defines LineageViewV1 and GetLineageQueryV1, but host execution in vitagene-scheduler/SimHost is deferred; SimHost implements Simulation Gateway v1 only."
        },
        {
            "tool": "get_milestones",
            "view": "milestones",
            "query_id": "0x4006",
            "status": "Unavailable",
            "reason": "vitagene-protocol::sim_v2_queries defines MilestonesResultV1 and GetMilestonesQueryV1, but host execution in vitagene-scheduler/SimHost is deferred; SimHost implements Simulation Gateway v1 only."
        },
        {
            "tool": "get_field",
            "view": "field",
            "query_id": "0x4002",
            "status": "Unavailable",
            "reason": "vitagene-protocol::sim_v2_queries defines FieldTilesResultV1 and GetFieldQueryV1, but host execution in vitagene-scheduler/SimHost is deferred; SimHost implements Simulation Gateway v1 only."
        }
    ])
}

/// Commands deliberately excluded from the read-only adapter.
pub const EXCLUDED_MUTATING_COMMANDS: &[&str] = &[
    "Play",
    "Pause",
    "Step",
    "SetSpeed",
    "CancelStep",
    "Save",
    "Restore",
    "Fork",
    "SubscribeFrames",
    "RequestKeyframe",
    "SubscribeTrace",
    "UnsubscribeTrace",
    "SetBreakpoint",
    "RemoveBreakpoint",
];
