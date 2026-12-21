//! MCP tool definitions (deterministic order, strict JSON schemas).

use rmcp::model::Tool;
use serde_json::{Value, json};

/// All tool names exposed by this adapter in read-only mode, in deterministic
/// `tools/list` order.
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

/// Additional mutating tools exposed only in explicit `--control` mode, in
/// deterministic `tools/list` order.
pub const CONTROL_TOOL_NAMES: &[&str] = &[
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
    "subscribe_events",
    "list_event_subscriptions",
    "unsubscribe_events",
    "poll_events",
    "wait_events",
];

/// Returns true when `name` is one of the read-only adapter tools.
pub fn is_known_tool(name: &str) -> bool {
    TOOL_NAMES.contains(&name)
}

/// Returns true when `name` is exposed in the selected adapter mode.
pub fn is_known_tool_for(name: &str, control_enabled: bool) -> bool {
    TOOL_NAMES.contains(&name) || (control_enabled && CONTROL_TOOL_NAMES.contains(&name))
}

/// Tool names advertised by the selected adapter mode.
pub fn tool_names_for(control_enabled: bool) -> Vec<&'static str> {
    let mut names = TOOL_NAMES.to_vec();
    if control_enabled {
        names.extend_from_slice(CONTROL_TOOL_NAMES);
    }
    names
}

/// Tool definitions for the selected adapter mode (read-only surface stays
/// byte-identical to the pinned read-only schema).
pub fn tool_definitions_for(control_enabled: bool) -> Vec<Tool> {
    let mut tools = tool_definitions();
    if control_enabled {
        tools.extend(control::control_tool_definitions());
    }
    tools
}

/// Per-tool availability list for the selected adapter mode.
pub fn tool_availability_json_for(control_enabled: bool) -> Value {
    let mut entries = tool_availability_json()
        .as_array()
        .cloned()
        .unwrap_or_default();
    if control_enabled {
        for name in CONTROL_TOOL_NAMES {
            entries.push(json!({
                "tool": name,
                "status": "Available",
                "query_id": null,
                "reason": null,
                "mode": "control",
            }));
        }
    }
    Value::Array(entries)
}

pub const TRACE_V2_UNAVAILABLE_REASON: &str = "GetTraceV2 requires an existing trace subscription created by SubscribeTrace; the read-only adapter exposes no subscription/breakpoint mutation commands and the local host starts with no trace subscription, so no read-only trace source is available.";

mod catalog;
mod control;
mod data_schemas;
mod definitions;
mod schema;

pub use catalog::{
    EXCLUDED_MUTATING_COMMANDS, tool_availability_json, unavailable_views_json,
    unsupported_queries_json, v2_queries_json,
};
pub use definitions::tool_definitions;
