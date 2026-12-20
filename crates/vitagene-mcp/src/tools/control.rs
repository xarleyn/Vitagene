//! MCP control-mode tool definitions (mutating lab tools).
//!
//! These definitions are only advertised when the adapter is launched with
//! `--control`; read-only mode keeps the frozen `TOOL_NAMES` surface.

use std::sync::Arc;

use rmcp::model::{JsonObject, Tool, ToolAnnotations};
use serde_json::{Map, Value, json};

use super::data_schemas::success_envelope_schema;
use super::schema::*;
use crate::events::{EVENT_FILTER_VALUES, MUTATION_KIND_VALUES};
use crate::lab::MAX_RESET_RULESET;
use crate::limits::{
    DEFAULT_EVENT_MAX_QUEUE, DEFAULT_EVENT_POLL_LIMIT, DEFAULT_EVENT_WAIT_TIMEOUT_MS,
    DEFAULT_PAGE_LIMIT, MAX_EMBEDDED_ASM_BYTES, MAX_EVENT_MAX_QUEUE, MAX_EVENT_POLL_LIMIT,
    MAX_EVENT_THRESHOLDS, MAX_EVENT_WAIT_TIMEOUT_MS, MAX_PAGE_LIMIT, MAX_PRE_RUN_TICKS,
};
use crate::tools::CONTROL_TOOL_NAMES;

fn control_tool(
    name: &str,
    description: &str,
    input_schema: JsonObject,
    destructive: bool,
    idempotent: bool,
) -> Tool {
    let annotations = ToolAnnotations::new()
        .read_only(false)
        .destructive(destructive)
        .idempotent(idempotent)
        .open_world(true);
    let output_schema = Arc::new(success_envelope_schema(json!({"type": "object"})));
    Tool::new(name.to_owned(), description.to_owned(), input_schema)
        .with_raw_output_schema(output_schema)
        .with_annotations(annotations)
}

fn snapshot_no_props() -> JsonObject {
    tool_schema(with_snapshot_fields(Value::Object(Map::new())), &[])
}

fn event_tool(
    name: &str,
    description: &str,
    input_schema: JsonObject,
    read_only: bool,
    idempotent: bool,
) -> Tool {
    let annotations = ToolAnnotations::new()
        .read_only(read_only)
        .destructive(false)
        .idempotent(idempotent)
        .open_world(false);
    let output_schema = Arc::new(success_envelope_schema(json!({"type": "object"})));
    Tool::new(name.to_owned(), description.to_owned(), input_schema)
        .with_raw_output_schema(output_schema)
        .with_annotations(annotations)
}

fn threshold_rule_properties() -> Value {
    json!({
        "metric": {
            "type": "string",
            "enum": ["cells", "bonds", "genomes"],
            "default": "cells",
            "description": "World summary metric (cells, bonds, genomes; default cells)."
        },
        "op": {
            "type": "string",
            "enum": [">", ">=", "<", "<="],
            "description": "Comparison operator; > and >= emit population_above, < and <= emit population_below."
        },
        "threshold": {
            "type": "integer",
            "minimum": 0,
            "maximum": u64::MAX,
            "description": "Threshold value in the metric's units."
        },
        "cooldown_ticks": {
            "type": "integer",
            "minimum": 0,
            "maximum": u32::MAX,
            "default": 0,
            "description": "After firing at tick T, suppress another fire until tick >= T + cooldown_ticks (0 = no cooldown)."
        }
    })
}

fn poll_events_schema(include_timeout: bool) -> JsonObject {
    let mut properties = Map::new();
    properties.insert(
        "subscription_id".to_owned(),
        json!({"type": "integer", "minimum": 1, "description": "Subscription id returned by subscribe_events."}),
    );
    properties.insert(
        "after_sequence".to_owned(),
        json!({
            "type": "integer",
            "minimum": 0,
            "default": 0,
            "description": "Return only retained events with sequence > after_sequence. Default 0. If the queue overflowed past this cursor, the call fails with StaleSnapshot (no silent skipping)."
        }),
    );
    properties.insert(
        "limit".to_owned(),
        json!({
            "type": "integer",
            "minimum": 1,
            "maximum": MAX_EVENT_POLL_LIMIT,
            "default": DEFAULT_EVENT_POLL_LIMIT,
            "description": "Maximum events returned in this call."
        }),
    );
    if include_timeout {
        properties.insert(
            "timeout_ms".to_owned(),
            json!({
                "type": "integer",
                "minimum": 0,
                "maximum": MAX_EVENT_WAIT_TIMEOUT_MS,
                "default": DEFAULT_EVENT_WAIT_TIMEOUT_MS,
                "description": "Bounded long-poll timeout in milliseconds (default 5000, max 30000)."
            }),
        );
    }
    tool_schema(Value::Object(properties), &["subscription_id"])
}

pub(super) fn control_tool_definitions() -> Vec<Tool> {
    let mut tools = Vec::with_capacity(CONTROL_TOOL_NAMES.len());

    tools.push(control_tool(
        "reset_world",
        "Replace the active lab world with a freshly built deterministic world from a scenario path/name, inline scenario JSON, genome path or inline genome assembly (plus optional config overrides). Read-only queries and control tools then target the new world.",
        tool_schema(
            json!({
                "label": {"type": "string", "minLength": 1, "maxLength": 120},
                "scenario": {"type": "string", "minLength": 1, "maxLength": 512, "description": "Scenario path/name resolved through the shared asset resolver, or an embedded scenario name."},
                "scenario_json": {"type": "string", "minLength": 1, "maxLength": 65536, "description": "Inline scenario JSON accepted by the shared scenario parser."},
                "genome": {"type": "string", "minLength": 1, "maxLength": 512, "description": "Genome path resolved through the shared asset resolver."},
                "genome_asm": {"type": "string", "minLength": 1, "maxLength": MAX_EMBEDDED_ASM_BYTES, "description": "Inline genome assembly source."},
                "seed": {"type": "integer", "minimum": 0},
                "pre_run_ticks": {"type": "integer", "minimum": 0, "maximum": MAX_PRE_RUN_TICKS},
                "initial_cells": {"type": "integer", "minimum": 1, "maximum": 65535},
                "max_cells": {"type": "integer", "minimum": 1, "maximum": 65535},
                "world_width_cells": {"type": "integer", "minimum": 1, "maximum": 4096},
                "world_height_cells": {"type": "integer", "minimum": 1, "maximum": 4096},
                "light_q16": {"type": "integer", "minimum": 0, "maximum": 65536},
                "nutrients_q16": {"type": "integer", "minimum": 0, "maximum": 2147483647},
                "mutation_enabled": {"type": "boolean"},
                "mutation_rate_ppm": {"type": "integer", "minimum": 0, "maximum": 1000000},
                "ruleset_version": {"type": "integer", "enum": (1..=MAX_RESET_RULESET)
                    .filter(|&v| vitagene_scheduler::Ruleset::from_version(v).is_some())
                    .collect::<Vec<_>>()}
            }),
            &[],
        ),
        true,
        false,
    ));

    tools.push(control_tool(
        "step_world",
        "Deterministically advance the paused world by exactly `ticks` base ticks through Simulation Gateway v1 Step (1..=100000; host may stop early at its work budget/cancel boundary and reports completed_count/stop_reason).",
        tool_schema(
            with_snapshot_fields(json!({
                "ticks": {"type": "integer", "minimum": 1, "maximum": 100000}
            })),
            &["ticks"],
        ),
        false,
        false,
    ));

    tools.push(control_tool(
        "play_world",
        "Start real-time execution of the world at the current speed (Play). Observations and queries remain available while running; use pause_world to stop deterministically.",
        snapshot_no_props(),
        false,
        false,
    ));

    tools.push(control_tool(
        "pause_world",
        "Pause real-time execution (Pause). The world returns to the committed paused boundary.",
        snapshot_no_props(),
        false,
        false,
    ));

    tools.push(control_tool(
        "set_speed",
        "Set real-time scheduling speed as an exact rational numerator/denominator (does not change simulation dt, phase order, RNG or state hash).",
        tool_schema(
            json!({
                "numerator": {"type": "integer", "minimum": 1, "maximum": 4294967295u32},
                "denominator": {"type": "integer", "minimum": 1, "maximum": 4294967295u32}
            }),
            &["numerator", "denominator"],
        ),
        false,
        true,
    ));

    tools.push(control_tool(
        "get_state_hash",
        "Read the committed authoritative state_hash from the active host (with optional stale-snapshot checks).",
        snapshot_no_props(),
        false,
        true,
    ));

    tools.push(control_tool(
        "assemble_genome",
        "Assemble and validate genome assembly text without mutating the world; returns canonical digest, byte length, validation report and disassembly.",
        tool_schema(
            json!({
                "assembly": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": MAX_EMBEDDED_ASM_BYTES,
                    "description": "Genome assembly source text."
                }
            }),
            &["assembly"],
        ),
        false,
        true,
    ));

    tools.push(control_tool(
        "inject_genome",
        "Create a new founder cell from a genome assembly (inline `assembly` or `genome` path) via the v2 InjectGenome intervention. In `--auto-approve` local autonomy mode the proposal is automatically approved and executed with durable checkpoints and provenance; the world must be paused. Defaults: matter 4096 raw, energy 65536 raw, orientation 0, selection_origin UserDirected.",
        tool_schema(
            json!({
                "assembly": {"type": "string", "minLength": 1, "maxLength": MAX_EMBEDDED_ASM_BYTES},
                "genome": {"type": "string", "minLength": 1, "maxLength": 512},
                "x_q16_16": {"type": "integer", "minimum": -2147483648, "maximum": 2147483647},
                "y_q16_16": {"type": "integer", "minimum": -2147483648, "maximum": 2147483647},
                "orientation_q16_16": {"type": "integer", "minimum": -2147483648, "maximum": 2147483647, "default": 0},
                "initial_matter_raw": {"type": "integer", "minimum": 1, "maximum": 2147483647, "default": 4096},
                "initial_energy_raw": {"type": "integer", "minimum": 1, "maximum": 2147483647, "default": 65536},
                "selection_origin": {"type": "string", "enum": ["UserDirected", "Mixed"], "default": "UserDirected"},
                "idempotency_key": {"type": "string", "minLength": 1, "maxLength": 128}
            }),
            &["x_q16_16", "y_q16_16"],
        ),
        false,
        false,
    ));

    tools.push(control_tool(
        "replace_genome_reset_vm",
        "Replace the genome of an existing live cell with a newly assembled genome via v2 ReplaceGenomeResetVm (resets that cell's GeneVM state; preserves identity/position/resources). The world must be paused.",
        tool_schema(
            json!({
                "cell_id": {"type": "integer", "minimum": 0},
                "assembly": {"type": "string", "minLength": 1, "maxLength": MAX_EMBEDDED_ASM_BYTES},
                "genome": {"type": "string", "minLength": 1, "maxLength": 512},
                "selection_origin": {"type": "string", "enum": ["UserDirected", "Mixed"], "default": "UserDirected"},
                "idempotency_key": {"type": "string", "minLength": 1, "maxLength": 128}
            }),
            &["cell_id"],
        ),
        true,
        false,
    ));

    tools.push(control_tool(
        "edit_environment",
        "Apply allowlisted typed environmental changes via v2 EditEnvironment: SetLightChunk (field_id=1 Light, layer=0) and/or ApplyMatterPulse (delta_q16_16 on an allowlisted matter field). declared_external_delta.matter_raw must equal the exact summed matter delta of the operations. The world must be paused.",
        tool_schema(
            json!({
                "operations": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 64,
                    "items": {
                        "type": "object",
                        "properties": {
                            "kind": {"type": "string", "enum": ["set_light_chunk", "apply_matter_pulse"]},
                            "field_id": {"type": "integer", "minimum": 0, "maximum": 65535},
                            "layer": {"type": "integer", "minimum": 0, "maximum": 65535},
                            "chunk_x": {"type": "integer", "minimum": -2147483648, "maximum": 2147483647},
                            "chunk_y": {"type": "integer", "minimum": -2147483648, "maximum": 2147483647},
                            "target_q16_16": {"type": "integer", "minimum": 0, "maximum": 65536},
                            "delta_q16_16": {"type": "integer", "minimum": -2147483648, "maximum": 2147483647}
                        },
                        "required": ["kind", "field_id", "layer", "chunk_x", "chunk_y"],
                        "additionalProperties": false
                    }
                },
                "declared_external_delta": {
                    "type": "object",
                    "properties": {
                        "matter_raw": {"type": "integer"},
                        "energy_raw": {"type": "integer"}
                    },
                    "required": ["matter_raw", "energy_raw"],
                    "additionalProperties": false
                },
                "audit_label": {"type": "string", "minLength": 1, "maxLength": 128},
                "selection_origin": {"type": "string", "enum": ["UserDirected", "Mixed", "ScenarioDirected"], "default": "UserDirected"},
                "idempotency_key": {"type": "string", "minLength": 1, "maxLength": 128}
            }),
            &["operations", "declared_external_delta", "audit_label"],
        ),
        true,
        false,
    ));

    tools.push(control_tool(
        "save_checkpoint",
        "Commit a checkpoint of the committed state through Gateway v1 Save, wait briefly for the async job, and return job/checkpoint metadata (label/pin are catalog metadata; not part of state_hash).",
        tool_schema(
            json!({
                "label": {"type": "string", "minLength": 1, "maxLength": 120},
                "pin": {"type": "boolean", "default": false},
                "reason": {
                    "type": "string",
                    "enum": ["manual", "autosave", "generation", "milestone", "fork", "population_crash", "extinction", "user_intervention", "branch_fork"],
                    "default": "manual"
                }
            }),
            &[],
        ),
        false,
        false,
    ));

    tools.push(control_tool(
        "list_checkpoints",
        "List checkpoints of the active branch via Gateway v1 GetCheckpoints with opaque hex pagination.",
        tool_schema(
            with_page_fields(
                Value::Object(Map::new()),
                DEFAULT_PAGE_LIMIT,
                MAX_PAGE_LIMIT,
                "Checkpoint page size accepted by the adapter.",
            ),
            &[],
        ),
        false,
        true,
    ));

    tools.push(control_tool(
        "get_checkpoint",
        "Read one checkpoint summary by its 64-hex checkpoint id via Gateway v1 GetCheckpoint.",
        tool_schema(
            json!({
                "checkpoint_id": {"type": "string", "pattern": "^[0-9a-fA-F]{64}$", "minLength": 64, "maxLength": 64}
            }),
            &["checkpoint_id"],
        ),
        false,
        true,
    ));

    tools.push(control_tool(
        "restore_checkpoint",
        "Restore the active world from a checkpoint via Gateway v1 Restore (requires paused state; bumps world_epoch and revision, starts Paused).",
        tool_schema(
            json!({
                "checkpoint_id": {"type": "string", "pattern": "^[0-9a-fA-F]{64}$", "minLength": 64, "maxLength": 64}
            }),
            &["checkpoint_id"],
        ),
        true,
        false,
    ));

    tools.push(control_tool(
        "fork_branch",
        "Fork a new branch at a checkpoint via Gateway v1 Fork and activate it (requires paused state; bumps world_epoch, starts Paused; source branch unchanged).",
        tool_schema(
            json!({
                "checkpoint_id": {"type": "string", "pattern": "^[0-9a-fA-F]{64}$", "minLength": 64, "maxLength": 64},
                "branch_name": {"type": "string", "minLength": 1, "maxLength": 64}
            }),
            &["checkpoint_id", "branch_name"],
        ),
        false,
        false,
    ));

    tools.push(control_tool(
        "get_job",
        "Read the status of an asynchronous checkpoint save job via Gateway v1 GetJob.",
        tool_schema(
            json!({
                "job_id": {"type": "integer", "minimum": 0}
            }),
            &["job_id"],
        ),
        false,
        true,
    ));

    let population_rule_schema = json!({
        "anyOf": [
            {"type": "integer", "minimum": 0},
            {
                "type": "object",
                "properties": {
                    "threshold": {"type": "integer", "minimum": 0, "maximum": u64::MAX},
                    "metric": {"type": "string", "enum": ["cells", "bonds", "genomes"], "default": "cells"},
                    "cooldown_ticks": {"type": "integer", "minimum": 0, "maximum": u32::MAX, "default": 0}
                },
                "required": ["threshold"],
                "additionalProperties": false
            }
        ]
    });
    tools.push(event_tool(
        "subscribe_events",
        "Create a session-scoped observational event subscription (max 64 per adapter) for host events (mutation, birth/division, death, state_changed, error, VFX, checkpoint events), synthetic events (extinction, world_change, event_gap) and/or population thresholds. Sessions are in-memory only (no durable history); queues are bounded per subscription and emit_initial delivers currently-true thresholds. Subscribing does not mutate the world/RNG/state_hash.",
        tool_schema(
            json!({
                "name": {"type": "string", "minLength": 1, "maxLength": 120},
                "events": {
                    "type": "array",
                    "minItems": 0,
                    "maxItems": EVENT_FILTER_VALUES.len(),
                    "uniqueItems": true,
                    "items": {"type": "string", "enum": EVENT_FILTER_VALUES},
                    "description": "Event filters. Omit with no thresholds to subscribe to [\"all\"]. \"birth\" matches both birth and division; \"horizontal_transfer\"/\"crossover\" match mutation events of that kind; \"running\"/\"paused\" match state_changed aliases. Threshold rules fire independently of this list."
                },
                "mutation_kinds": {
                    "type": "array",
                    "maxItems": MUTATION_KIND_VALUES.len(),
                    "uniqueItems": true,
                    "items": {
                        "anyOf": [
                            {"type": "string", "minLength": 1, "maxLength": 64},
                            {"type": "integer", "minimum": 1, "maximum": 15}
                        ]
                    },
                    "description": "Optional filter for mutation events only: canonical MutationKindV2 names (for example Point, HorizontalTransfer), case-insensitive snake_case aliases, or numeric tags 1..=15."
                },
                "thresholds": {
                    "type": "array",
                    "maxItems": MAX_EVENT_THRESHOLDS,
                    "items": {
                        "type": "object",
                        "properties": threshold_rule_properties(),
                        "required": ["op", "threshold"],
                        "additionalProperties": false
                    },
                    "description": "Edge-triggered population thresholds (false->true; re-arms when false; cooldown_ticks suppresses re-fires until tick >= last_fired_tick + cooldown_ticks)."
                },
                "population_above": population_rule_schema.clone(),
                "population_below": population_rule_schema,
                "max_queue": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_EVENT_MAX_QUEUE,
                    "default": DEFAULT_EVENT_MAX_QUEUE,
                    "description": "Bounded per-subscription queue; overflow drops the oldest queued event and increments dropped_events."
                },
                "emit_initial": {
                    "type": "boolean",
                    "default": false,
                    "description": "If true, enqueue threshold events that are already true at subscription creation."
                },
                "notifications": {
                    "type": "boolean",
                    "default": true,
                    "description": "Enable proactive MCP push notifications (notifications/vitagene/event) for newly queued events of this subscription."
                }
            }),
            &[],
        ),
        false,
        false,
    ));
    tools.push(event_tool(
        "list_event_subscriptions",
        "List active session-scoped event subscriptions with descriptors, queue/notification stats and threshold state; syncs host events first.",
        tool_schema(json!({}), &[]),
        true,
        true,
    ));
    tools.push(event_tool(
        "unsubscribe_events",
        "Remove a session-scoped event subscription; unknown ids return NotFound.",
        tool_schema(
            json!({
                "subscription_id": {"type": "integer", "minimum": 1}
            }),
            &["subscription_id"],
        ),
        false,
        false,
    ));
    tools.push(event_tool(
        "poll_events",
        "Synchronize host events/thresholds and return queued events with sequence > after_sequence (bounded by limit); stale/evicted cursors fail with StaleSnapshot instead of silently skipping events.",
        poll_events_schema(false),
        true,
        true,
    ));
    tools.push(event_tool(
        "wait_events",
        "Bounded long-poll: synchronize and wait until queued events with sequence > after_sequence appear or timeout_ms elapses (default 5000, max 30000); returns immediately with timed_out=false on events or timed_out=true on timeout. Other tool calls remain served while waiting.",
        poll_events_schema(true),
        true,
        true,
    ));

    debug_assert_eq!(tools.len(), CONTROL_TOOL_NAMES.len());
    tools
}
