use std::sync::Arc;

use rmcp::model::{JsonObject, Tool};
use serde_json::{Map, Value, json};
use vitagene_protocol::sim_v2_queries::SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES;

use crate::limits::{
    DEFAULT_DISASM_LIMIT, DEFAULT_FIELD_PAGE_LIMIT, DEFAULT_PAGE_LIMIT, MAX_CURSOR_HEX_CHARS,
    MAX_DISASM_LIMIT, MAX_FIELD_PAGE_LIMIT, MAX_PAGE_LIMIT,
};

use super::TOOL_NAMES;
use super::data_schemas::*;
use super::schema::*;

fn tool(name: &str, description: &str, input_schema: JsonObject, output_data: Value) -> Tool {
    let output_schema = Arc::new(success_envelope_schema(output_data));
    Tool::new(name.to_owned(), description.to_owned(), input_schema)
        .with_raw_output_schema(output_schema)
        .with_annotations(read_only_annotations())
}

/// Builds the deterministic list of read-only tool definitions.
pub fn tool_definitions() -> Vec<Tool> {
    let mut tools = Vec::with_capacity(TOOL_NAMES.len());

    tools.push(tool(
        "get_capabilities",
        "Read adapter/gateway capabilities, launch, limits, query availability, governance and snapshot. Compare data.adapter.build.schema_hash to --build-info or pass expected_schema_hash for a mismatch warning. Read-only.",
        tool_schema(json!({"expected_schema_hash": digest_schema()}), &[]),
        capabilities_data_schema(),
    ));

    tools.push(tool(
        "get_world_summary",
        "Read the committed world summary (tick, state, live cell/bond/genome counts, birth depth) and deterministic launch configuration summary via Gateway v1 GetWorldSummary. Read-only.",
        tool_schema(with_snapshot_fields(Value::Object(Map::new())), &[]),
        world_summary_data_schema(),
    ));

    tools.push(tool(
        "get_cell",
        "Read committed details of one live cell (Q16.16 position/velocity/energy fields, genome reference, bonds) by cell_id via GetCell. Read-only.",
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
        cell_details_data_schema(),
    ));

    tools.push(tool(
        "get_cells",
        "Read one page of live cell summaries, optionally filtered by inclusive Q16.16 world bounds. Uses opaque hex cursors; adapter cap is 256 cells per page. Read-only.",
        tool_schema(
            with_page_fields(
                with_snapshot_fields(json!({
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
                })),
                DEFAULT_PAGE_LIMIT,
                MAX_PAGE_LIMIT,
                "Page size accepted by the adapter.",
            ),
            &[],
        ),
        cell_page_data_schema(),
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
        genome_data_schema(),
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
        disassembly_data_schema(),
    ));

    tools.push(tool(
        "get_cell_vm",
        "Read derived GeneVM state for one live cell via v2.1 GetCellVm (registers, hex memory/epigenome, IP, fuel, faults, gene states, promoter reasons). Read-only.",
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
        cell_vm_data_schema(),
    ));

    tools.push(tool(
        "get_field",
        "Read one page of scalar field tiles for a field/layer chunk range via v2.1 GetField (Q16.16 values, metadata and full field catalog). Adapter page cap is 4 tiles (default 1) to bound response bytes; use the opaque hex cursor to paginate. Read-only.",
        tool_schema(
            with_page_fields(
                with_snapshot_fields(json!({
                    "field_id": {"type": "integer", "minimum": 0, "maximum": 65535},
                    "layer": {"type": "integer", "minimum": 0, "maximum": 65535},
                    "min_chunk_x": {"type": "integer", "minimum": -2147483648, "maximum": 2147483647},
                    "min_chunk_y": {"type": "integer", "minimum": -2147483648, "maximum": 2147483647},
                    "max_chunk_x": {"type": "integer", "minimum": -2147483648, "maximum": 2147483647},
                    "max_chunk_y": {"type": "integer", "minimum": -2147483648, "maximum": 2147483647}
                })),
                DEFAULT_FIELD_PAGE_LIMIT,
                MAX_FIELD_PAGE_LIMIT,
                "Field tiles per page accepted by the adapter (each tile carries 4096 Q16.16 values).",
            ),
            &[
                "field_id",
                "layer",
                "min_chunk_x",
                "min_chunk_y",
                "max_chunk_x",
                "max_chunk_y",
            ],
        ),
        field_tiles_data_schema(),
    ));

    tools.push(tool(
        "get_organism",
        "Read the derived connected-component organism containing anchor_cell_id via v2.1 GetOrganism, paginated by sorted cell ids with opaque hex cursors. Read-only.",
        tool_schema(
            with_page_fields(
                with_snapshot_fields(json!({
                    "anchor_cell_id": {"type": "integer", "minimum": 0},
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_PAGE_LIMIT,
                        "default": DEFAULT_PAGE_LIMIT
                    },
                    "cursor": {
                        "type": "string",
                        "maxLength": MAX_CURSOR_HEX_CHARS,
                        "pattern": "^([0-9a-f]{2})+$"
                    }
                })),
                DEFAULT_PAGE_LIMIT,
                MAX_PAGE_LIMIT,
                "Page size accepted by the adapter.",
            ),
            &["anchor_cell_id"],
        ),
        organism_data_schema(),
    ));

    tools.push(tool(
        "get_lineage",
        "Read a lineage DAG page (nodes) and optional typed events (birth/division/death/mutation/horizontal transfer) via v2.1 GetLineage with opaque hex cursors. Read-only.",
        tool_schema(
            with_page_fields(
                with_snapshot_fields(json!({
                    "start_lineage_id": {"type": "integer", "minimum": 0},
                    "include_events": {"type": "boolean", "default": false}
                })),
                DEFAULT_PAGE_LIMIT,
                MAX_PAGE_LIMIT,
                "Page size accepted by the adapter.",
            ),
            &[],
        ),
        lineage_data_schema(),
    ));

    tools.push(tool(
        "get_analytics",
        "Read derived population analytics samples for a committed tick window via v2.1 GetAnalytics (from_tick <= to_tick, max_samples 1..=1024; response size is capped so narrow the window if needed). Windowed queries have no cursor; truncated reports the sample cap. Read-only.",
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
        analytics_data_schema(),
    ));

    tools.push(tool(
        "get_milestones",
        "Read milestone events and (when include_detector_state is true) the canonical typed DetectorState via v2.1 GetMilestones with opaque hex cursors. Read-only.",
        tool_schema(
            with_page_fields(
                with_snapshot_fields(json!({
                    "include_detector_state": {"type": "boolean", "default": false}
                })),
                DEFAULT_PAGE_LIMIT,
                MAX_PAGE_LIMIT,
                "Page size accepted by the adapter.",
            ),
            &[],
        ),
        milestones_data_schema(),
    ));

    tools.push(tool(
        "get_branches",
        "Read world metadata (seed, cadence, geometry, ruleset, topology) and repository/current branch summaries via v2.1 GetBranches with opaque hex cursors. Read-only.",
        tool_schema(
            with_page_fields(
                with_snapshot_fields(json!({})),
                DEFAULT_PAGE_LIMIT,
                MAX_PAGE_LIMIT,
                "Page size accepted by the adapter.",
            ),
            &[],
        ),
        branches_data_schema(),
    ));

    tools.push(tool(
        "get_trace_v2",
        "Honest unavailable view: GetTraceV2 (protocol v2.1 DTO/host query exists, but requires an existing trace subscription created by the excluded SubscribeTrace command). Arguments are validated against the v2.1 query DTO and then an Unavailable error is returned; no subscription is ever mutated. Read-only.",
        tool_schema(
            with_page_fields(
                with_snapshot_fields(json!({
                    "subscription_id": {"type": "integer", "minimum": 0}
                })),
                DEFAULT_PAGE_LIMIT,
                MAX_PAGE_LIMIT,
                "Page size accepted by the adapter.",
            ),
            &["subscription_id"],
        ),
        trace_v2_data_schema(),
    ));

    debug_assert_eq!(tools.len(), TOOL_NAMES.len());
    tools
}
