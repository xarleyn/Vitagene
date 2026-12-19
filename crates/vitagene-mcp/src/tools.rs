//! Read-only MCP tool definitions (deterministic order, strict JSON schemas).

use std::sync::Arc;

use rmcp::model::{JsonObject, Tool, ToolAnnotations};
use serde_json::{Map, Value, json};
use vitagene_protocol::sim_v2_queries::SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES;

use crate::limits::{
    DEFAULT_DISASM_LIMIT, DEFAULT_FIELD_PAGE_LIMIT, DEFAULT_PAGE_LIMIT, MAX_CURSOR_HEX_CHARS,
    MAX_DISASM_LIMIT, MAX_FIELD_PAGE_LIMIT, MAX_PAGE_LIMIT,
};

/// All tool names exposed by this adapter, in deterministic `tools/list` order.
pub const TOOL_NAMES: &[&str] = &[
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

/// Returns true when `name` is one of the read-only adapter tools.
pub fn is_known_tool(name: &str) -> bool {
    TOOL_NAMES.contains(&name)
}

pub const TRACE_V2_UNAVAILABLE_REASON: &str = "GetTraceV2 requires an existing trace subscription created by SubscribeTrace; the read-only adapter exposes no subscription/breakpoint mutation commands and the local host starts with no trace subscription, so no read-only trace source is available.";

fn strict_object(properties: Value, required: &[&str]) -> JsonObject {
    let mut schema = Map::new();
    schema.insert("type".to_owned(), json!("object"));
    schema.insert("properties".to_owned(), properties);
    if !required.is_empty() {
        schema.insert("required".to_owned(), json!(required));
    }
    schema.insert("additionalProperties".to_owned(), json!(false));
    schema
}

fn tool_schema(properties: Value, required: &[&str]) -> JsonObject {
    let mut schema = strict_object(properties, required);
    schema.insert(
        "$schema".to_owned(),
        json!("https://json-schema.org/draft/2020-12/schema"),
    );
    schema
}

fn nullable(schema: Value) -> Value {
    match schema {
        Value::Object(mut map) => {
            let kind = map.remove("type");
            let mut types = match kind {
                Some(Value::String(kind)) => vec![Value::String(kind)],
                Some(Value::Array(types)) => types,
                _ => Vec::new(),
            };
            types.push(Value::String("null".to_owned()));
            let mut out = Map::new();
            out.insert("type".to_owned(), Value::Array(types));
            for (key, value) in map {
                out.insert(key, value);
            }
            Value::Object(out)
        }
        other => json!({"anyOf": [other, {"type": "null"}]}),
    }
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

fn page_fields(limit: u32, max_limit: u32, description: &str) -> Value {
    json!({
        "limit": {
            "type": "integer",
            "minimum": 1,
            "maximum": max_limit,
            "default": limit,
            "description": description
        },
        "cursor": {
            "type": "string",
            "maxLength": MAX_CURSOR_HEX_CHARS,
            "pattern": "^([0-9a-f]{2})+$",
            "description": "Opaque gateway cursor encoded as lowercase hexadecimal; pass next_cursor from the previous page."
        }
    })
}

fn with_page_fields(props: Value, limit: u32, max_limit: u32, description: &str) -> Value {
    let Value::Object(mut map) = props else {
        return props;
    };
    if let Value::Object(page) = page_fields(limit, max_limit, description) {
        for (key, value) in page {
            map.insert(key, value);
        }
    }
    Value::Object(map)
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

// ---------------------------------------------------------------------------
// Output schemas (stable success envelope + tool-specific data shapes)
// ---------------------------------------------------------------------------

fn hex_id_schema() -> Value {
    json!({"type": "string", "pattern": "^[0-9a-f]{32}$"})
}

fn digest_schema() -> Value {
    json!({"type": "string", "pattern": "^[0-9a-f]{64}$"})
}

fn cursor_schema() -> Value {
    nullable(json!({"type": "string", "pattern": "^([0-9a-f]{2})+$"}))
}

fn snapshot_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "world_epoch": {"type": "integer", "minimum": 0},
            "branch_id": hex_id_schema(),
            "tick": {"type": "integer", "minimum": 0},
            "revision": {"type": "integer", "minimum": 0},
            "snapshot_token_hex": {"type": "string", "pattern": "^([0-9a-f]{2})+$"}
        },
        "required": ["world_epoch", "branch_id", "tick", "revision"],
        "additionalProperties": false
    })
}

fn genome_ref_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "isa_version": {"type": "integer", "minimum": 1},
            "digest": digest_schema()
        },
        "required": ["isa_version", "digest"],
        "additionalProperties": false
    })
}

fn success_envelope_schema(data: Value) -> JsonObject {
    let mut schema = strict_object(
        json!({
            "ok": {"type": "boolean", "const": true},
            "data_classification": {"type": "string"},
            "notice": {"type": "string"},
            "world_id": hex_id_schema(),
            "snapshot": snapshot_schema(),
            "data": data
        }),
        &[
            "ok",
            "data_classification",
            "notice",
            "world_id",
            "snapshot",
            "data",
        ],
    );
    schema.insert(
        "$schema".to_owned(),
        json!("https://json-schema.org/draft/2020-12/schema"),
    );
    schema
}

fn object_value(properties: Value, required: &[&str]) -> Value {
    Value::Object(strict_object(properties, required))
}

fn capabilities_data_schema() -> Value {
    object_value(
        json!({
            "adapter": {"type": "object"},
            "gateway": {"type": "object"},
            "state_hash": {
                "type": "object",
                "properties": {
                    "available": {"type": "boolean", "const": false},
                    "reason": {"type": "string"}
                },
                "required": ["available", "reason"],
                "additionalProperties": false
            },
            "config_source": {"type": "string"}
        }),
        &["adapter", "gateway", "state_hash", "config_source"],
    )
}

fn world_summary_data_schema() -> Value {
    object_value(
        json!({
            "world_id": hex_id_schema(),
            "tick": {"type": "integer", "minimum": 0},
            "state": {"type": "string"},
            "state_id": {"type": "integer"},
            "cell_count": {"type": "integer", "minimum": 0},
            "bond_count": {"type": "integer", "minimum": 0},
            "genome_count": {"type": "integer", "minimum": 0},
            "median_birth_depth_q16_16": nullable(json!({"type": "integer"})),
            "max_birth_depth": {"type": "integer", "minimum": 0},
            "launch": {"type": "object"},
            "state_hash": {"type": "object"},
            "config_source": {"type": "string"}
        }),
        &[
            "world_id",
            "tick",
            "state",
            "state_id",
            "cell_count",
            "bond_count",
            "genome_count",
            "median_birth_depth_q16_16",
            "max_birth_depth",
            "launch",
            "state_hash",
            "config_source",
        ],
    )
}

fn cell_details_data_schema() -> Value {
    object_value(
        json!({
            "cell_id": {"type": "integer", "minimum": 0},
            "genome": genome_ref_schema(),
            "x_q16_16": {"type": "integer"},
            "y_q16_16": {"type": "integer"},
            "vx_q16_16": {"type": "integer"},
            "vy_q16_16": {"type": "integer"},
            "orientation_q16_16": {"type": "integer"},
            "radius_q16_16": {"type": "integer"},
            "energy_q16_16": {"type": "integer"},
            "integrity_q16_16": {"type": "integer"},
            "phenotype_q16_16": {"type": "integer"},
            "age_ticks": {"type": "integer", "minimum": 0},
            "birth_depth": {"type": "integer", "minimum": 0},
            "bond_ids": {"type": "array", "items": {"type": "integer", "minimum": 0}}
        }),
        &[
            "cell_id",
            "genome",
            "x_q16_16",
            "y_q16_16",
            "vx_q16_16",
            "vy_q16_16",
            "orientation_q16_16",
            "radius_q16_16",
            "energy_q16_16",
            "integrity_q16_16",
            "phenotype_q16_16",
            "age_ticks",
            "birth_depth",
            "bond_ids",
        ],
    )
}

fn cell_summary_schema() -> Value {
    object_value(
        json!({
            "cell_id": {"type": "integer", "minimum": 0},
            "genome": genome_ref_schema(),
            "x_q16_16": {"type": "integer"},
            "y_q16_16": {"type": "integer"},
            "radius_q16_16": {"type": "integer"},
            "energy_q16_16": {"type": "integer"},
            "kind": {"type": "integer"},
            "visual_flags": {"type": "integer"},
            "birth_depth": {"type": "integer", "minimum": 0}
        }),
        &[
            "cell_id",
            "genome",
            "x_q16_16",
            "y_q16_16",
            "radius_q16_16",
            "energy_q16_16",
            "kind",
            "visual_flags",
            "birth_depth",
        ],
    )
}

fn cell_page_data_schema() -> Value {
    object_value(
        json!({
            "cell_count": {"type": "integer", "minimum": 0},
            "cells": {"type": "array", "items": cell_summary_schema()},
            "next_cursor": cursor_schema()
        }),
        &["cell_count", "cells", "next_cursor"],
    )
}

fn genome_data_schema() -> Value {
    object_value(
        json!({
            "genome": genome_ref_schema(),
            "byte_length": {"type": "integer", "minimum": 0},
            "validation": {"type": "object"},
            "assembly_available": {"type": "boolean"},
            "assembly": nullable(json!({"type": "string"})),
            "assembly_omitted_reason": nullable(json!({"type": "string"}))
        }),
        &[
            "genome",
            "byte_length",
            "validation",
            "assembly_available",
            "assembly",
            "assembly_omitted_reason",
        ],
    )
}

fn disassembly_data_schema() -> Value {
    object_value(
        json!({
            "genome": genome_ref_schema(),
            "total_instructions": {"type": "integer", "minimum": 0},
            "offset": {"type": "integer", "minimum": 0},
            "limit": {"type": "integer", "minimum": 1},
            "returned": {"type": "integer", "minimum": 0},
            "next_offset": nullable(json!({"type": "integer", "minimum": 0})),
            "instructions": {
                "type": "array",
                "items": object_value(
                    json!({
                        "address": {"type": "integer", "minimum": 0},
                        "raw_word": {"type": "integer", "minimum": 0},
                        "mnemonic": {"type": "string"},
                        "operands": {"type": "string"}
                    }),
                    &["address", "raw_word", "mnemonic", "operands"]
                )
            }
        }),
        &[
            "genome",
            "total_instructions",
            "offset",
            "limit",
            "returned",
            "next_offset",
            "instructions",
        ],
    )
}

fn cell_vm_data_schema() -> Value {
    object_value(
        json!({
            "cell_id": {"type": "integer", "minimum": 0},
            "vm_tick": {"type": "integer", "minimum": 0},
            "ip": {"type": "integer", "minimum": 0},
            "active_gene": nullable(json!({"type": "integer", "minimum": 0})),
            "halted": {"type": "boolean"},
            "stop_reason": nullable(json!({"type": "string"})),
            "flags": {"type": "integer", "minimum": 0, "maximum": 7},
            "registers": {"type": "array", "minItems": 16, "maxItems": 16, "items": {"type": "integer"}},
            "memory_hex": {"type": "string", "pattern": "^[0-9a-f]{128}$"},
            "fuel_q16_16": {"type": "integer", "minimum": 0},
            "faults": {"type": "integer", "minimum": 0},
            "last_fault": nullable(json!({"type": "string"})),
            "gene_count": {"type": "integer", "minimum": 0},
            "gene_states": {"type": "array", "items": {"type": "string"}},
            "promoter_reasons": {"type": "array", "items": {"type": "string"}},
            "epigenome_hex": {"type": "string", "pattern": "^([0-9a-f]{2})*$"}
        }),
        &[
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
        ],
    )
}

fn field_catalog_entry_schema() -> Value {
    object_value(
        json!({
            "field_id": {"type": "integer", "minimum": 0, "maximum": 65535},
            "layer": {"type": "integer", "minimum": 0, "maximum": 65535},
            "channel": {"type": "string"},
            "units": nullable(json!({"type": "string"})),
            "scale": {"type": "string"},
            "derived": {"type": "boolean"},
            "opacity_q16_16": {"type": "integer", "minimum": 0},
            "range_min_q16_16": {"type": "integer"},
            "range_max_q16_16": {"type": "integer"}
        }),
        &[
            "field_id",
            "layer",
            "channel",
            "units",
            "scale",
            "derived",
            "opacity_q16_16",
            "range_min_q16_16",
            "range_max_q16_16",
        ],
    )
}

fn field_tiles_data_schema() -> Value {
    object_value(
        json!({
            "field_id": {"type": "integer", "minimum": 0, "maximum": 65535},
            "layer": {"type": "integer", "minimum": 0, "maximum": 65535},
            "channel": {"type": "string"},
            "units": nullable(json!({"type": "string"})),
            "scale": {"type": "string"},
            "derived": {"type": "boolean"},
            "opacity_q16_16": {"type": "integer", "minimum": 0},
            "range_min_q16_16": {"type": "integer"},
            "range_max_q16_16": {"type": "integer"},
            "tile_width": {"type": "integer", "minimum": 1},
            "tile_height": {"type": "integer", "minimum": 1},
            "tile_count": {"type": "integer", "minimum": 0},
            "tiles": {
                "type": "array",
                "items": object_value(
                    json!({
                        "chunk_x": {"type": "integer"},
                        "chunk_y": {"type": "integer"},
                        "values_q16_16": {"type": "array", "minItems": 4096, "maxItems": 4096, "items": {"type": "integer"}}
                    }),
                    &["chunk_x", "chunk_y", "values_q16_16"]
                )
            },
            "catalog": {"type": "array", "items": field_catalog_entry_schema()},
            "next_cursor": cursor_schema()
        }),
        &[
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
        ],
    )
}

fn organism_data_schema() -> Value {
    object_value(
        json!({
            "anchor_cell_id": {"type": "integer", "minimum": 0},
            "organism_id": {"type": "integer", "minimum": 0},
            "component_cell_count": {"type": "integer", "minimum": 1},
            "cell_count": {"type": "integer", "minimum": 1},
            "cell_ids": {"type": "array", "minItems": 1, "items": {"type": "integer", "minimum": 0}},
            "next_cursor": cursor_schema()
        }),
        &[
            "anchor_cell_id",
            "organism_id",
            "component_cell_count",
            "cell_count",
            "cell_ids",
            "next_cursor",
        ],
    )
}

fn lineage_data_schema() -> Value {
    object_value(
        json!({
            "start_lineage_id": nullable(json!({"type": "integer", "minimum": 0})),
            "node_count": {"type": "integer", "minimum": 0},
            "nodes": {
                "type": "array",
                "items": object_value(
                    json!({
                        "lineage_id": {"type": "integer", "minimum": 0},
                        "parent_lineage_id": nullable(json!({"type": "integer", "minimum": 0})),
                        "birth_tick": {"type": "integer", "minimum": 0},
                        "birth_depth": {"type": "integer", "minimum": 0},
                        "genome_digest": digest_schema(),
                        "mutation_count": {"type": "integer", "minimum": 0}
                    }),
                    &[
                        "lineage_id",
                        "parent_lineage_id",
                        "birth_tick",
                        "birth_depth",
                        "genome_digest",
                        "mutation_count",
                    ]
                )
            },
            "event_count": {"type": "integer", "minimum": 0},
            "events": {
                "type": "array",
                "items": object_value(
                    json!({
                        "sequence": {"type": "integer", "minimum": 0},
                        "tick": {"type": "integer", "minimum": 0},
                        "kind": {"type": "string"},
                        "payload": {"type": "object"}
                    }),
                    &["sequence", "tick", "kind", "payload"]
                )
            },
            "next_cursor": cursor_schema()
        }),
        &[
            "start_lineage_id",
            "node_count",
            "nodes",
            "event_count",
            "events",
            "next_cursor",
        ],
    )
}

fn analytics_data_schema() -> Value {
    object_value(
        json!({
            "from_tick": {"type": "integer", "minimum": 0},
            "to_tick": {"type": "integer", "minimum": 0},
            "sample_count": {"type": "integer", "minimum": 0},
            "truncated": {"type": "boolean"},
            "samples": {
                "type": "array",
                "items": object_value(
                    json!({
                        "tick": {"type": "integer", "minimum": 0},
                        "cell_count": {"type": "integer", "minimum": 0},
                        "organism_count": {"type": "integer", "minimum": 0},
                        "unique_genomes": {"type": "integer", "minimum": 0},
                        "median_birth_depth_q16_16": nullable(json!({"type": "integer"})),
                        "median_birth_depth_x2": nullable(json!({"type": "integer", "minimum": 0})),
                        "p95_birth_depth_q16_16": nullable(json!({"type": "integer"})),
                        "max_birth_depth": nullable(json!({"type": "integer", "minimum": 0})),
                        "mean_energy_q16_16": nullable(json!({"type": "integer"})),
                        "median_energy_q16_16": nullable(json!({"type": "integer"})),
                        "mean_age_ticks": nullable(json!({"type": "integer", "minimum": 0})),
                        "diversity_q16_16": nullable(json!({"type": "integer"})),
                        "gini_simpson_q16_16": nullable(json!({"type": "integer"})),
                        "shannon_entropy_q16_16": nullable(json!({"type": "integer"})),
                        "effective_genomes_q16_16": nullable(json!({"type": "integer"})),
                        "largest_organism_size": nullable(json!({"type": "integer", "minimum": 0})),
                        "mean_organism_size_q16_16": nullable(json!({"type": "integer"})),
                        "field_totals": {
                            "type": "array",
                            "items": object_value(
                                json!({
                                    "field_id": {"type": "integer", "minimum": 0, "maximum": 65535},
                                    "total_q16_16": {"type": "integer"}
                                }),
                                &["field_id", "total_q16_16"]
                            )
                        }
                    }),
                    &[
                        "tick",
                        "cell_count",
                        "organism_count",
                        "unique_genomes",
                        "median_birth_depth_q16_16",
                        "median_birth_depth_x2",
                        "p95_birth_depth_q16_16",
                        "max_birth_depth",
                        "mean_energy_q16_16",
                        "median_energy_q16_16",
                        "mean_age_ticks",
                        "diversity_q16_16",
                        "gini_simpson_q16_16",
                        "shannon_entropy_q16_16",
                        "effective_genomes_q16_16",
                        "largest_organism_size",
                        "mean_organism_size_q16_16",
                        "field_totals",
                    ]
                )
            }
        }),
        &[
            "from_tick",
            "to_tick",
            "sample_count",
            "truncated",
            "samples",
        ],
    )
}

fn milestones_data_schema() -> Value {
    object_value(
        json!({
            "event_count": {"type": "integer", "minimum": 0},
            "events": {
                "type": "array",
                "items": object_value(
                    json!({
                        "sequence": {"type": "integer", "minimum": 0},
                        "tick": {"type": "integer", "minimum": 0},
                        "reasons": {"type": "array", "items": {"type": "object"}},
                        "metrics": {"type": "object"}
                    }),
                    &["sequence", "tick", "reasons", "metrics"]
                )
            },
            "detector_state": nullable(json!({"type": "object"})),
            "next_cursor": cursor_schema()
        }),
        &["event_count", "events", "detector_state", "next_cursor"],
    )
}

fn branches_data_schema() -> Value {
    object_value(
        json!({
            "world": object_value(
                json!({
                    "world_id": hex_id_schema(),
                    "seed": {"type": "integer", "minimum": 0},
                    "tick_rate_hz": {"type": "integer", "minimum": 1},
                    "chunk_size": {"type": "integer", "minimum": 1},
                    "width_chunks": {"type": "integer", "minimum": 1},
                    "height_chunks": {"type": "integer", "minimum": 1},
                    "topology": {"type": "string"},
                    "scenario_id": {"type": "string"},
                    "isa_version": {"type": "integer", "minimum": 1},
                    "ruleset_version": {"type": "integer", "minimum": 0},
                    "ruleset_hash": digest_schema(),
                    "determinism_profile": {"type": "string"}
                }),
                &[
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
                ]
            ),
            "current_branch_id": hex_id_schema(),
            "branch_count": {"type": "integer", "minimum": 0},
            "branches": {
                "type": "array",
                "items": object_value(
                    json!({
                        "branch_id": hex_id_schema(),
                        "branch_name": {"type": "string"},
                        "parent_branch_id": nullable(hex_id_schema()),
                        "fork_checkpoint_id": nullable(digest_schema()),
                        "head_checkpoint_id": nullable(digest_schema()),
                        "is_current": {"type": "boolean"}
                    }),
                    &[
                        "branch_id",
                        "branch_name",
                        "parent_branch_id",
                        "fork_checkpoint_id",
                        "head_checkpoint_id",
                        "is_current",
                    ]
                )
            },
            "next_cursor": cursor_schema()
        }),
        &[
            "world",
            "current_branch_id",
            "branch_count",
            "branches",
            "next_cursor",
        ],
    )
}

fn trace_v2_data_schema() -> Value {
    object_value(
        json!({
            "subscription_id": {"type": "integer", "minimum": 0},
            "world_epoch": {"type": "integer", "minimum": 0},
            "branch_id": hex_id_schema(),
            "capacity": {"type": "integer", "minimum": 1},
            "dropped_count": {"type": "integer", "minimum": 0},
            "entry_count": {"type": "integer", "minimum": 0},
            "entries": {"type": "array", "items": {"type": "object"}},
            "next_cursor": cursor_schema()
        }),
        &[
            "subscription_id",
            "world_epoch",
            "branch_id",
            "capacity",
            "dropped_count",
            "entry_count",
            "entries",
            "next_cursor",
        ],
    )
}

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
        "Read adapter/gateway capabilities, MCP versions, limits, launch configuration summary, v2.1 query availability (honest Unavailable views), governance/sidecar status and the current snapshot binding. Read-only.",
        tool_schema(Value::Object(Map::new()), &[]),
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

/// Machine-readable v2.1 query capability matrix (honest host availability).
pub fn v2_queries_json() -> Value {
    json!([
        {
            "query": "GetCellVm",
            "query_id": "0x4001",
            "tool": "get_cell_vm",
            "status": "Available",
            "host_api": "vitagene-scheduler::SimHost::request_v2_query"
        },
        {
            "query": "GetField",
            "query_id": "0x4002",
            "tool": "get_field",
            "status": "Available",
            "host_api": "vitagene-scheduler::SimHost::request_v2_query"
        },
        {
            "query": "GetOrganism",
            "query_id": "0x4003",
            "tool": "get_organism",
            "status": "Available",
            "host_api": "vitagene-scheduler::SimHost::request_v2_query"
        },
        {
            "query": "GetLineage",
            "query_id": "0x4004",
            "tool": "get_lineage",
            "status": "Available",
            "host_api": "vitagene-scheduler::SimHost::request_v2_query"
        },
        {
            "query": "GetAnalytics",
            "query_id": "0x4005",
            "tool": "get_analytics",
            "status": "Available",
            "host_api": "vitagene-scheduler::SimHost::request_v2_query"
        },
        {
            "query": "GetMilestones",
            "query_id": "0x4006",
            "tool": "get_milestones",
            "status": "Available",
            "host_api": "vitagene-scheduler::SimHost::request_v2_query"
        },
        {
            "query": "GetBranches",
            "query_id": "0x4007",
            "tool": "get_branches",
            "status": "Available",
            "host_api": "vitagene-scheduler::SimHost::request_v2_query"
        },
        {
            "query": "GetTraceV2",
            "query_id": "0x4008",
            "tool": "get_trace_v2",
            "status": "Unavailable",
            "reason": TRACE_V2_UNAVAILABLE_REASON,
            "host_api": "vitagene-scheduler::SimHost::request_v2_query"
        }
    ])
}

/// Queries that are deliberately not exposed because no protocol/DTO exists in
/// this wave. They are reported as `Unavailable`, never fabricated.
pub fn unsupported_queries_json() -> Value {
    json!([
        {
            "query": "Sensors",
            "view": "sensors",
            "tool": null,
            "exposed": false,
            "status": "Unavailable",
            "reason": "No Sensors query/DTO is defined in protocol v2.1; the adapter does not expose observer/cell-perspective sensors and never fabricates values."
        },
        {
            "query": "ActionResolution",
            "view": "action_resolution",
            "tool": null,
            "exposed": false,
            "status": "Unavailable",
            "reason": "No ActionResolution query/DTO is defined in protocol v2.1; the adapter does not expose action success/reason/reservation results and never fabricates values."
        }
    ])
}

/// Per-tool availability list (capability filtering for `tools/call`).
pub fn tool_availability_json() -> Value {
    let mut entries = Vec::new();
    for name in TOOL_NAMES {
        let (status, query_id, reason) = match *name {
            "get_trace_v2" => (
                "Unavailable",
                Value::String("0x4008".to_owned()),
                Value::String(TRACE_V2_UNAVAILABLE_REASON.to_owned()),
            ),
            "get_cell_vm" => ("Available", json!("0x4001"), Value::Null),
            "get_field" => ("Available", json!("0x4002"), Value::Null),
            "get_organism" => ("Available", json!("0x4003"), Value::Null),
            "get_lineage" => ("Available", json!("0x4004"), Value::Null),
            "get_analytics" => ("Available", json!("0x4005"), Value::Null),
            "get_milestones" => ("Available", json!("0x4006"), Value::Null),
            "get_branches" => ("Available", json!("0x4007"), Value::Null),
            _ => ("Available", Value::Null, Value::Null),
        };
        entries.push(json!({
            "tool": name,
            "status": status,
            "query_id": query_id,
            "reason": reason,
        }));
    }
    Value::Array(entries)
}

/// Machine-readable list of unavailable views for the limitations resource.
pub fn unavailable_views_json() -> Value {
    json!([
        {
            "tool": "get_trace_v2",
            "view": "trace_v2",
            "query_id": "0x4008",
            "exposed": true,
            "status": "Unavailable",
            "reason": TRACE_V2_UNAVAILABLE_REASON
        },
        {
            "tool": null,
            "view": "sensors",
            "query_id": null,
            "exposed": false,
            "status": "Unavailable",
            "reason": "No Sensors query/DTO is defined in protocol v2.1; not exposed."
        },
        {
            "tool": null,
            "view": "action_resolution",
            "query_id": null,
            "exposed": false,
            "status": "Unavailable",
            "reason": "No ActionResolution query/DTO is defined in protocol v2.1; not exposed."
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
