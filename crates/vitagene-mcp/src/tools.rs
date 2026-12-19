//! Read-only MCP tool definitions (deterministic order, strict JSON schemas).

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

mod catalog;
mod data_schemas;
mod definitions;
mod schema;

pub use catalog::{
    EXCLUDED_MUTATING_COMMANDS, tool_availability_json, unavailable_views_json,
    unsupported_queries_json, v2_queries_json,
};
pub use definitions::tool_definitions;
