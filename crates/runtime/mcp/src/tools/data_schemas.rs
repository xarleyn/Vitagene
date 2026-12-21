use rmcp::model::JsonObject;
use serde_json::{Value, json};

use super::schema::*;

// ---------------------------------------------------------------------------
// Output schemas (stable success envelope + tool-specific data shapes)
// ---------------------------------------------------------------------------

pub(super) fn hex_id_schema() -> Value {
    json!({"type": "string", "pattern": "^[0-9a-f]{32}$"})
}

pub(super) fn digest_schema() -> Value {
    json!({"type": "string", "pattern": "^[0-9a-f]{64}$"})
}

pub(super) fn cursor_schema() -> Value {
    nullable(json!({"type": "string", "pattern": "^([0-9a-f]{2})+$"}))
}

pub(super) fn snapshot_schema() -> Value {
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

pub(super) fn genome_ref_schema() -> Value {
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

pub(super) fn success_envelope_schema(data: Value) -> JsonObject {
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

pub(super) fn object_value(properties: Value, required: &[&str]) -> Value {
    Value::Object(strict_object(properties, required))
}

fn state_hash_schema() -> Value {
    // New replies always include the field version. Accept unversioned
    // available/reason and available/state_hash replies from older servers.
    json!({
        "type": "object",
        "properties": {
            "schema_version": {"type": "integer", "const": crate::adapter::STATE_HASH_SCHEMA_VERSION},
            "available": {"type": "boolean"},
            "state_hash": digest_schema(),
            "reason": {"type": "string"}
        },
        "required": ["available"],
        "oneOf": [
            {"properties": {"available": {"const": true}}, "required": ["state_hash"], "not": {"required": ["reason"]}},
            {"properties": {"available": {"const": false}}, "required": ["reason"], "not": {"required": ["state_hash"]}}
        ],
        "additionalProperties": false
    })
}

pub(super) fn capabilities_data_schema() -> Value {
    object_value(
        json!({
            "adapter": {"type": "object"},
            "gateway": {"type": "object"},
            "state_hash": state_hash_schema(),
            "config_source": {"type": "string"}
        }),
        &["adapter", "gateway", "state_hash", "config_source"],
    )
}

pub(super) fn world_summary_data_schema() -> Value {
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
            "world_meta": {"type": "object"},
            "state_hash": state_hash_schema(),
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

pub(super) fn cell_details_data_schema() -> Value {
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

pub(super) fn cell_summary_schema() -> Value {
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

pub(super) fn cell_page_data_schema() -> Value {
    object_value(
        json!({
            "cell_count": {"type": "integer", "minimum": 0},
            "cells": {"type": "array", "items": cell_summary_schema()},
            "next_cursor": cursor_schema()
        }),
        &["cell_count", "cells", "next_cursor"],
    )
}

pub(super) fn genome_data_schema() -> Value {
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

pub(super) fn disassembly_data_schema() -> Value {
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

pub(super) fn cell_vm_data_schema() -> Value {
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

pub(super) fn field_catalog_entry_schema() -> Value {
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

pub(super) fn field_tiles_data_schema() -> Value {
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

pub(super) fn organism_data_schema() -> Value {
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

pub(super) fn lineage_data_schema() -> Value {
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

pub(super) fn analytics_data_schema() -> Value {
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

pub(super) fn milestones_data_schema() -> Value {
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

pub(super) fn branches_data_schema() -> Value {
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

pub(super) fn trace_v2_data_schema() -> Value {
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
