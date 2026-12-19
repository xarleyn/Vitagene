use serde_json::{Value, json};

use super::{TOOL_NAMES, TRACE_V2_UNAVAILABLE_REASON};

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
