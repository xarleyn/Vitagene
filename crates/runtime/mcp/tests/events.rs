//! Integration tests for MCP control-mode event subscriptions and watchers.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vitagene_mcp::adapter::Adapter;
use vitagene_mcp::governance::GovernanceConfig;
use vitagene_mcp::lab::{ControlOptions, WorldSpec, spawn_built_world};
use vitagene_mcp::launch::build_gateway;

const G0_ASM: &str = include_str!("../../../../assets/genomes/reference/g0_phototroph.asm");

static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

fn unique_dir() -> PathBuf {
    let seq = TEST_SEQ.fetch_add(1, Ordering::AcqRel);
    let dir = std::env::temp_dir().join(format!(
        "vitagene-mcp-events-test-{}-{seq}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn control_adapter() -> Adapter {
    let data_root = unique_dir();
    let initial_repo = data_root.join("world-initial");
    let built = spawn_built_world(&WorldSpec::default(), 42, 0, initial_repo, true)
        .expect("build initial control world");
    let options = ControlOptions {
        enabled: true,
        auto_approve: true,
        data_dir: Some(data_root),
        seed: 42,
        pre_run_ticks: 0,
    };
    Adapter::with_control_config(
        built.gateway,
        built.meta,
        GovernanceConfig::default(),
        options,
    )
    .expect("control adapter")
}

fn arguments(value: Value) -> Option<serde_json::Map<String, Value>> {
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
    assert_eq!(result.is_error, Some(true), "tool {name} did not fail");
    result.structured_content.expect("structuredContent")
}

fn reset_g0(adapter: &Adapter, extra: Value) {
    let mut args = json!({
        "genome_asm": G0_ASM,
        "initial_cells": 2,
        "max_cells": 64,
        "seed": 11,
        "mutation_enabled": false,
        "mutation_rate_ppm": 0,
    });
    if let (Some(base), Value::Object(extra)) = (args.as_object_mut(), extra) {
        for (key, value) in extra {
            base.insert(key, value);
        }
    }
    call_ok(adapter, "reset_world", args);
}

fn subscribe(adapter: &Adapter, args: Value) -> u64 {
    let response = call_ok(adapter, "subscribe_events", args);
    response["data"]["subscription_id"]
        .as_u64()
        .expect("subscription id")
}

fn poll_all(adapter: &Adapter, subscription_id: u64, limit: u32) -> Value {
    call_ok(
        adapter,
        "poll_events",
        json!({"subscription_id": subscription_id, "limit": limit}),
    )
}

#[test]
fn event_tools_capabilities_schemas_and_argument_validation() {
    let read_only = Adapter::new(build_gateway(42, 0).expect("read-only world"));
    let error = read_only
        .call_tool("subscribe_events", Some(&serde_json::Map::new()))
        .expect_err("read-only mode must not know event tools");
    assert!(error.message.contains("tool not found"));

    let adapter = control_adapter();
    let caps = call_ok(&adapter, "get_capabilities", Value::Null);
    let events = &caps["data"]["adapter"]["events"];
    assert_eq!(events["enabled"], true);
    assert_eq!(events["session_scoped"], true);
    assert_eq!(events["durable_history"], false);
    assert_eq!(
        events["notifications"]["method"],
        "notifications/vitagene/event"
    );
    assert_eq!(events["limits"]["max_subscriptions"], 64);
    assert_eq!(events["limits"]["max_queue"], 4096);
    assert_eq!(events["limits"]["max_thresholds"], 32);
    let filters = events["event_filters"].as_array().unwrap();
    for expected in [
        "all",
        "mutation",
        "birth",
        "division",
        "death",
        "horizontal_transfer",
        "crossover",
        "extinction",
        "population_above",
        "population_below",
        "world_change",
        "state_changed",
        "error",
        "event_gap",
        "frame_gap",
        "cell_attack",
        "signal_emit",
        "checkpoint_completed",
    ] {
        assert!(
            filters.iter().any(|value| value == expected),
            "missing filter {expected}"
        );
    }
    let tools = caps["data"]["adapter"]["tools"].as_array().unwrap();
    let availability = caps["data"]["adapter"]["tool_availability"]
        .as_array()
        .unwrap();
    for expected in [
        "subscribe_events",
        "list_event_subscriptions",
        "unsubscribe_events",
        "poll_events",
        "wait_events",
    ] {
        assert!(
            tools.iter().any(|value| value == expected),
            "missing {expected}"
        );
        let entry = availability
            .iter()
            .find(|value| value["tool"] == expected)
            .unwrap_or_else(|| panic!("missing availability for {expected}"));
        assert_eq!(entry["status"], "Available");
        assert_eq!(entry["mode"], "control");
    }

    let definitions = adapter.tool_definitions();
    for (name, read_only_hint) in [
        ("subscribe_events", false),
        ("list_event_subscriptions", true),
        ("unsubscribe_events", false),
        ("poll_events", true),
        ("wait_events", true),
    ] {
        let tool = definitions
            .iter()
            .find(|tool| tool.name.as_ref() == name)
            .unwrap_or_else(|| panic!("missing definition for {name}"));
        assert_eq!(
            tool.input_schema
                .get("additionalProperties")
                .and_then(Value::as_bool),
            Some(false),
            "{name} input schema must be strict"
        );
        let output = tool.output_schema.as_ref().expect("output schema");
        assert_eq!(
            output.get("additionalProperties").and_then(Value::as_bool),
            Some(false)
        );
        let annotations = tool.annotations.as_ref().expect("annotations");
        assert_eq!(annotations.read_only_hint, Some(read_only_hint), "{name}");
        assert_eq!(annotations.destructive_hint, Some(false), "{name}");
    }

    let many_thresholds: Vec<Value> = (0..33)
        .map(|index| json!({"op": ">", "threshold": index}))
        .collect();
    let invalid_cases: Vec<(&str, Value)> = vec![
        ("subscribe_events", json!({"unknown": 1})),
        ("subscribe_events", json!({"events": ["not_an_event"]})),
        ("subscribe_events", json!({"events": ["death", "death"]})),
        ("subscribe_events", json!({"events": []})),
        ("subscribe_events", json!({"mutation_kinds": ["NotAKind"]})),
        ("subscribe_events", json!({"mutation_kinds": [3, "Point"]})),
        ("subscribe_events", json!({"mutation_kinds": [16]})),
        (
            "subscribe_events",
            json!({"thresholds": [{"metric": "nope", "op": ">", "threshold": 1}]}),
        ),
        (
            "subscribe_events",
            json!({"thresholds": [{"op": "==", "threshold": 1}]}),
        ),
        ("subscribe_events", json!({"thresholds": [{"op": ">"}]})),
        (
            "subscribe_events",
            json!({"thresholds": [{"op": ">", "threshold": 1, "extra": true}]}),
        ),
        ("subscribe_events", json!({"thresholds": many_thresholds})),
        (
            "subscribe_events",
            json!({"thresholds": [
                {"op": ">", "threshold": 1},
                {"op": ">", "threshold": 1, "cooldown_ticks": 5}
            ]}),
        ),
        (
            "subscribe_events",
            json!({"thresholds": [{"op": ">", "threshold": 1}], "population_above": 1}),
        ),
        ("subscribe_events", json!({"max_queue": 0})),
        ("subscribe_events", json!({"max_queue": 4097})),
        ("subscribe_events", json!({"name": ""})),
        ("subscribe_events", json!({"name": "a".repeat(121)})),
        ("subscribe_events", json!({"emit_initial": "yes"})),
        ("subscribe_events", json!({"notifications": 1})),
        ("subscribe_events", json!({"population_above": -1})),
        (
            "subscribe_events",
            json!({"population_above": {"threshold": 1, "unknown": 2}}),
        ),
        (
            "subscribe_events",
            json!({"population_below": {"metric": "cells"}}),
        ),
        ("list_event_subscriptions", json!({"extra": true})),
        ("unsubscribe_events", json!({})),
        ("poll_events", json!({"subscription_id": 1, "limit": 0})),
        ("poll_events", json!({"subscription_id": 1, "limit": 257})),
        (
            "poll_events",
            json!({"subscription_id": 1, "after_sequence": "x"}),
        ),
        ("poll_events", json!({"subscription_id": 1, "unknown": 1})),
        (
            "wait_events",
            json!({"subscription_id": 1, "timeout_ms": 30001}),
        ),
        ("wait_events", json!({"subscription_id": 1, "limit": 257})),
    ];
    for (name, args) in invalid_cases {
        let error = call_err(&adapter, name, args);
        assert_eq!(
            error["error"]["code"], "InvalidArgument",
            "tool {name} case should be InvalidArgument: {error}"
        );
    }

    let listed = call_ok(&adapter, "list_event_subscriptions", json!({}));
    assert_eq!(listed["data"]["count"], 0);
    assert_eq!(listed["data"]["subscriptions"].as_array().unwrap().len(), 0);
    assert_eq!(listed["data"]["durable_history"], false);
    let not_found = call_err(
        &adapter,
        "unsubscribe_events",
        json!({"subscription_id": 999}),
    );
    assert_eq!(not_found["error"]["code"], "NotFound");
    let not_found = call_err(&adapter, "poll_events", json!({"subscription_id": 999}));
    assert_eq!(not_found["error"]["code"], "NotFound");
    let not_found = call_err(&adapter, "wait_events", json!({"subscription_id": 999}));
    assert_eq!(not_found["error"]["code"], "NotFound");
}

#[test]
fn mutation_subscription_fires_on_real_mutations_with_kind_filters() {
    let adapter = control_adapter();
    reset_g0(
        &adapter,
        json!({
            "initial_cells": 2,
            "max_cells": 32,
            "seed": 11,
            "mutation_enabled": true,
            "mutation_rate_ppm": 1_000_000,
            "label": "mutation-world",
        }),
    );
    let all_sub = subscribe(
        &adapter,
        json!({"name": "mutations", "events": ["mutation"], "max_queue": 4096}),
    );
    let point_sub = subscribe(
        &adapter,
        json!({"events": ["mutation"], "mutation_kinds": ["point"], "max_queue": 4096}),
    );
    let snake_kind_sub = subscribe(
        &adapter,
        json!({"events": ["all"], "mutation_kinds": ["horizontal_transfer"], "max_queue": 4096}),
    );
    let ht_alias_sub = subscribe(
        &adapter,
        json!({"events": ["horizontal_transfer"], "max_queue": 4096}),
    );
    let crossover_alias_sub = subscribe(
        &adapter,
        json!({"events": ["crossover"], "max_queue": 4096}),
    );

    let stepped = call_ok(&adapter, "step_world", json!({"ticks": 420}));
    assert!(
        stepped["data"]["summary"]["cell_count"].as_u64().unwrap() >= 2,
        "world must survive the mutation run"
    );

    let polled = poll_all(&adapter, all_sub, 256);
    let events = polled["data"]["events"].as_array().unwrap();
    assert!(
        !events.is_empty(),
        "expected real mutation events, got {polled}"
    );
    let mut last_sequence = 0u64;
    for event in events {
        let sequence = event["sequence"].as_u64().unwrap();
        assert_eq!(sequence, last_sequence + 1);
        last_sequence = sequence;
        assert_eq!(event["kind"], "mutation");
        assert_eq!(event["source"], "host");
        assert_eq!(event["subscription_id"], all_sub);
        assert_eq!(event["world_id"].as_str().unwrap().len(), 32);
        assert_eq!(event["branch_id"].as_str().unwrap().len(), 32);
        let payload = &event["payload"];
        let kind = payload["mutation_kind"].as_str().unwrap();
        assert!(!kind.is_empty());
        let tag = payload["mutation_kind_tag"].as_u64().unwrap();
        assert!((1..=15).contains(&tag));
        assert_eq!(payload["genome"]["isa_version"], 1);
        assert_eq!(payload["genome"]["digest"].as_str().unwrap().len(), 64);
        assert!(payload["cell_id"].as_u64().unwrap() > 0);
        assert!(payload["parent_genomes"].is_array());
        assert!(payload["lineage_id"].as_u64().unwrap() > 0);
        assert!(payload["lineage_event_id"].as_u64().unwrap() > 0);
        assert!(payload["birth_depth"].as_u64().unwrap() >= 1);
    }

    let point_events = poll_all(&adapter, point_sub, 256);
    let point_list = point_events["data"]["events"].as_array().unwrap();
    for event in point_list {
        assert_eq!(event["kind"], "mutation");
        assert_eq!(event["payload"]["mutation_kind"], "Point");
    }
    let point_in_all = events
        .iter()
        .filter(|event| event["payload"]["mutation_kind"] == "Point")
        .count();
    assert_eq!(point_list.len(), point_in_all);
    assert!(
        point_in_all > 0,
        "seed 11 with mutation_rate_ppm=1_000_000 must produce at least one Point mutation among {:?}",
        events
            .iter()
            .map(|event| event["payload"]["mutation_kind"].clone())
            .collect::<Vec<_>>()
    );

    for event in poll_all(&adapter, snake_kind_sub, 256)["data"]["events"]
        .as_array()
        .unwrap()
    {
        if event["kind"] == "mutation" {
            assert_eq!(event["payload"]["mutation_kind"], "HorizontalTransfer");
        }
    }
    for event in poll_all(&adapter, ht_alias_sub, 256)["data"]["events"]
        .as_array()
        .unwrap()
    {
        assert_eq!(event["kind"], "mutation");
        assert_eq!(event["payload"]["mutation_kind"], "HorizontalTransfer");
    }
    for event in poll_all(&adapter, crossover_alias_sub, 256)["data"]["events"]
        .as_array()
        .unwrap()
    {
        assert_eq!(event["kind"], "mutation");
        assert_eq!(event["payload"]["mutation_kind"], "Crossover");
    }

    // Pre-subscription history is never replayed: a subscription created after
    // the step starts empty.
    let late_sub = subscribe(
        &adapter,
        json!({"name": "late", "events": ["mutation"], "max_queue": 64}),
    );
    let late = poll_all(&adapter, late_sub, 64);
    assert_eq!(late["data"]["events"].as_array().unwrap().len(), 0);
    assert_eq!(late["data"]["next_sequence"], 1);
}

#[test]
fn birth_division_state_changed_and_aliases_from_real_steps() {
    let adapter = control_adapter();
    reset_g0(
        &adapter,
        json!({"initial_cells": 4, "max_cells": 64, "seed": 11}),
    );
    let life_sub = subscribe(
        &adapter,
        json!({"events": ["birth", "division", "death"], "max_queue": 4096}),
    );
    let birth_sub = subscribe(&adapter, json!({"events": ["birth"], "max_queue": 4096}));
    let division_sub = subscribe(&adapter, json!({"events": ["division"], "max_queue": 4096}));
    let state_sub = subscribe(
        &adapter,
        json!({"events": ["state_changed"], "max_queue": 4096}),
    );
    let paused_sub = subscribe(&adapter, json!({"events": ["paused"], "max_queue": 1024}));
    let running_sub = subscribe(&adapter, json!({"events": ["running"], "max_queue": 1024}));

    call_ok(&adapter, "step_world", json!({"ticks": 300}));

    let life = poll_all(&adapter, life_sub, 256);
    let life_events = life["data"]["events"].as_array().unwrap();
    assert!(
        life_events.iter().any(|event| event["kind"] == "division"),
        "expected real division events"
    );
    for event in life_events {
        assert!(
            matches!(event["kind"].as_str(), Some("birth" | "division" | "death")),
            "unexpected life event: {event}"
        );
        if event["kind"] == "division" {
            let payload = &event["payload"];
            assert!(payload["parent_cell_id"].as_u64().is_some());
            assert!(payload["cell_id"].as_u64().unwrap() > 0);
            assert_eq!(payload["genome"]["isa_version"], 1);
            assert_eq!(payload["genome"]["digest"].as_str().unwrap().len(), 64);
            assert!(payload["x_q16_16"].is_number());
            assert!(payload["y_q16_16"].is_number());
            assert!(payload["birth_depth"].as_u64().unwrap() >= 1);
        }
        if event["kind"] == "birth" {
            assert_eq!(event["payload"]["parent_cell_id"], Value::Null);
        }
    }
    let births = poll_all(&adapter, birth_sub, 256);
    let birth_events = births["data"]["events"].as_array().unwrap();
    let divisions = poll_all(&adapter, division_sub, 256);
    let division_events = divisions["data"]["events"].as_array().unwrap();
    assert!(!division_events.is_empty());
    assert!(
        birth_events.len() >= division_events.len(),
        "birth filter must match division events too"
    );
    assert!(
        division_events
            .iter()
            .all(|event| event["kind"] == "division")
    );
    assert!(
        birth_events
            .iter()
            .all(|event| matches!(event["kind"].as_str(), Some("birth" | "division")))
    );

    let states = poll_all(&adapter, state_sub, 256);
    let state_events = states["data"]["events"].as_array().unwrap();
    assert!(
        state_events
            .iter()
            .any(|event| event["payload"]["state"] == "Stepping")
    );
    assert!(
        state_events
            .iter()
            .any(|event| event["payload"]["state"] == "Paused")
    );
    for event in state_events {
        assert_eq!(event["kind"], "state_changed");
        assert!(event["payload"]["state_id"].as_u64().is_some());
        assert!(event["payload"]["revision"].as_u64().is_some());
    }
    let paused = poll_all(&adapter, paused_sub, 64);
    let paused_events = paused["data"]["events"].as_array().unwrap();
    assert!(!paused_events.is_empty());
    assert!(paused_events.iter().all(|event| {
        event["kind"] == "state_changed" && event["payload"]["state"] == "Paused"
    }));
    assert_eq!(
        poll_all(&adapter, running_sub, 64)["data"]["events"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    call_ok(&adapter, "play_world", json!({}));
    thread::sleep(Duration::from_millis(30));
    call_ok(&adapter, "pause_world", json!({}));
    let running = poll_all(&adapter, running_sub, 64);
    let running_events = running["data"]["events"].as_array().unwrap();
    assert!(!running_events.is_empty(), "expected Running alias event");
    assert!(running_events.iter().all(|event| {
        event["kind"] == "state_changed" && event["payload"]["state"] == "Running"
    }));
}

#[test]
fn death_extinction_and_population_thresholds_on_real_world() {
    let adapter = control_adapter();
    reset_g0(
        &adapter,
        json!({
            "initial_cells": 1,
            "max_cells": 8,
            "seed": 42,
            "light_q16": 0,
            "nutrients_q16": 0,
        }),
    );
    let watch = subscribe(
        &adapter,
        json!({"events": ["death", "extinction"], "max_queue": 1024}),
    );
    let below = subscribe(
        &adapter,
        json!({
            "thresholds": [{"metric": "cells", "op": "<", "threshold": 1}],
            "max_queue": 64,
        }),
    );
    let below_le = subscribe(
        &adapter,
        json!({
            "thresholds": [{"metric": "cells", "op": "<=", "threshold": 0}],
            "max_queue": 64,
        }),
    );

    let stepped = call_ok(&adapter, "step_world", json!({"ticks": 600}));
    assert_eq!(stepped["data"]["summary"]["cell_count"], 0);

    let watched = poll_all(&adapter, watch, 256);
    let events = watched["data"]["events"].as_array().unwrap();
    let deaths: Vec<&Value> = events
        .iter()
        .filter(|event| event["kind"] == "death")
        .collect();
    assert!(!deaths.is_empty(), "expected real death events");
    for death in &deaths {
        let payload = &death["payload"];
        assert!(payload["cell_id"].as_u64().unwrap() > 0);
        assert!(payload["cause_code"].as_u64().is_some());
        assert!(payload["age_ticks"].as_u64().is_some());
        assert!(payload["returned_matter_raw"].as_u64().is_some());
    }
    let extinctions: Vec<&Value> = events
        .iter()
        .filter(|event| event["kind"] == "extinction")
        .collect();
    assert_eq!(extinctions.len(), 1, "exactly one synthetic extinction");
    let extinction = extinctions[0];
    assert_eq!(extinction["source"], "synthetic");
    assert_eq!(extinction["payload"]["previous_cell_count"], 1);
    assert_eq!(extinction["payload"]["cell_count"], 0);
    assert_eq!(extinction["payload"]["metric"], "cells");

    let below_events = poll_all(&adapter, below, 64);
    let below_list = below_events["data"]["events"].as_array().unwrap();
    assert_eq!(below_list.len(), 1);
    assert_eq!(below_list[0]["kind"], "population_below");
    assert_eq!(below_list[0]["source"], "threshold");
    assert_eq!(below_list[0]["payload"]["metric"], "cells");
    assert_eq!(below_list[0]["payload"]["op"], "<");
    assert_eq!(below_list[0]["payload"]["threshold"], 1);
    assert_eq!(below_list[0]["payload"]["value"], 0);
    assert_eq!(below_list[0]["payload"]["previous_value"], 1);
    let below_le_list = poll_all(&adapter, below_le, 64)["data"]["events"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(below_le_list.len(), 1);
    assert_eq!(below_le_list[0]["kind"], "population_below");
    assert_eq!(below_le_list[0]["payload"]["op"], "<=");
    assert_eq!(below_le_list[0]["payload"]["threshold"], 0);

    // Extinction does not repeat while the population stays at zero.
    let cursor = watched["data"]["next_cursor"].as_u64().unwrap();
    call_ok(&adapter, "step_world", json!({"ticks": 10}));
    let after = call_ok(
        &adapter,
        "poll_events",
        json!({"subscription_id": watch, "after_sequence": cursor, "limit": 256}),
    );
    assert_eq!(after["data"]["events"].as_array().unwrap().len(), 0);
}

#[test]
fn population_thresholds_initial_metrics_convenience_and_crossing() {
    let adapter = control_adapter();
    reset_g0(
        &adapter,
        json!({"initial_cells": 2, "max_cells": 64, "seed": 11}),
    );

    let initial_sub = subscribe(
        &adapter,
        json!({
            "thresholds": [
                {"metric": "bonds", "op": ">=", "threshold": 0},
                {"metric": "genomes", "op": ">=", "threshold": 1}
            ],
            "emit_initial": true,
            "max_queue": 64,
        }),
    );
    let initial_response = call_ok(&adapter, "list_event_subscriptions", json!({}));
    let descriptor = initial_response["data"]["subscriptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|sub| sub["subscription_id"] == initial_sub)
        .unwrap()
        .clone();
    assert_eq!(descriptor["events"].as_array().unwrap().len(), 0);
    assert_eq!(descriptor["thresholds"].as_array().unwrap().len(), 2);
    assert_eq!(descriptor["thresholds"][0]["current_condition"], true);
    assert_eq!(descriptor["thresholds"][0]["armed"], false);
    assert_eq!(descriptor["thresholds"][0]["fire_count"], 1);
    let initial_events = poll_all(&adapter, initial_sub, 64);
    let initial_list = initial_events["data"]["events"].as_array().unwrap();
    assert_eq!(initial_list.len(), 2);
    assert!(initial_list.iter().all(|event| {
        event["source"] == "threshold" && event["payload"]["trigger"] == "initial"
    }));
    let metrics: Vec<&str> = initial_list
        .iter()
        .map(|event| event["payload"]["metric"].as_str().unwrap())
        .collect();
    assert!(metrics.contains(&"bonds"));
    assert!(metrics.contains(&"genomes"));

    // Convenience top-level object form with metric/cooldown.
    let convenience = call_ok(
        &adapter,
        "subscribe_events",
        json!({
            "population_below": {"threshold": 10, "metric": "cells", "cooldown_ticks": 3},
            "emit_initial": true,
            "max_queue": 64,
        }),
    );
    assert_eq!(convenience["data"]["thresholds"][0]["metric"], "cells");
    assert_eq!(convenience["data"]["thresholds"][0]["op"], "<");
    assert_eq!(convenience["data"]["thresholds"][0]["threshold"], 10);
    assert_eq!(convenience["data"]["thresholds"][0]["cooldown_ticks"], 3);
    let convenience_id = convenience["data"]["subscription_id"].as_u64().unwrap();
    let convenience_events = poll_all(&adapter, convenience_id, 64);
    let list = convenience_events["data"]["events"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["kind"], "population_below");
    assert_eq!(list[0]["payload"]["value"], 2);
    assert_eq!(list[0]["payload"]["threshold"], 10);
    assert_eq!(list[0]["payload"]["cooldown_ticks"], 3);

    let above_sub = subscribe(
        &adapter,
        json!({
            "thresholds": [{"metric": "cells", "op": ">", "threshold": 2, "cooldown_ticks": 0}],
            "max_queue": 4096,
        }),
    );
    let stepped = call_ok(&adapter, "step_world", json!({"ticks": 300}));
    let final_cells = stepped["data"]["summary"]["cell_count"].as_u64().unwrap();
    assert!(
        final_cells > 2,
        "expected population growth, got {final_cells}"
    );
    let polled = call_ok(
        &adapter,
        "poll_events",
        json!({"subscription_id": above_sub, "limit": 256}),
    );
    let events = polled["data"]["events"].as_array().unwrap();
    assert!(!events.is_empty(), "expected population_above crossing");
    let first = &events[0];
    assert_eq!(first["kind"], "population_above");
    assert_eq!(first["source"], "threshold");
    assert_eq!(first["payload"]["metric"], "cells");
    assert_eq!(first["payload"]["op"], ">");
    assert_eq!(first["payload"]["threshold"], 2);
    assert_eq!(first["payload"]["previous_value"], 2);
    assert!(first["payload"]["value"].as_u64().unwrap() > 2);
    let tick = first["tick"].as_u64().unwrap();
    assert!(tick > 0 && tick <= stepped["data"]["summary"]["tick"].as_u64().unwrap());
    let listed = call_ok(&adapter, "list_event_subscriptions", json!({}));
    let above_descriptor = listed["data"]["subscriptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|sub| sub["subscription_id"] == above_sub)
        .unwrap()
        .clone();
    assert_eq!(above_descriptor["thresholds"][0]["current_condition"], true);
    assert_eq!(above_descriptor["thresholds"][0]["armed"], false);
    assert!(
        above_descriptor["thresholds"][0]["last_fired_tick"]
            .as_u64()
            .is_some()
    );
}

#[test]
fn world_change_on_reset_restore_and_fork_preserves_old_epoch_events() {
    let adapter = control_adapter();
    reset_g0(
        &adapter,
        json!({"initial_cells": 2, "max_cells": 32, "seed": 5}),
    );
    let watch = subscribe(
        &adapter,
        json!({"events": ["world_change", "state_changed"], "max_queue": 1024}),
    );
    let threshold = subscribe(
        &adapter,
        json!({
            "thresholds": [{"metric": "cells", "op": ">", "threshold": 2}],
            "max_queue": 64,
        }),
    );
    call_ok(&adapter, "step_world", json!({"ticks": 1}));
    let first_poll = poll_all(&adapter, watch, 256);
    let old_epoch = first_poll["snapshot"]["world_epoch"].as_u64().unwrap();
    assert_eq!(old_epoch, 1);
    let first_events = first_poll["data"]["events"].as_array().unwrap();
    assert!(
        first_events
            .iter()
            .all(|event| event["world_epoch"] == old_epoch)
    );
    let mut cursor = first_poll["data"]["next_cursor"].as_u64().unwrap();

    call_ok(
        &adapter,
        "reset_world",
        json!({
            "genome_asm": G0_ASM,
            "initial_cells": 4,
            "max_cells": 32,
            "seed": 5,
            "mutation_enabled": false,
            "mutation_rate_ppm": 0,
            "label": "reset-target"
        }),
    );
    let reset_poll = call_ok(
        &adapter,
        "poll_events",
        json!({"subscription_id": watch, "after_sequence": cursor, "limit": 256}),
    );
    let reset_epoch = reset_poll["snapshot"]["world_epoch"].as_u64().unwrap();
    assert_eq!(reset_epoch, old_epoch + 1);
    let reset_events = reset_poll["data"]["events"].as_array().unwrap();
    let reset_change = reset_events
        .iter()
        .find(|event| event["kind"] == "world_change")
        .expect("reset world_change");
    assert_eq!(reset_change["source"], "synthetic");
    assert_eq!(reset_change["payload"]["reason"], "reset_world");
    assert_eq!(reset_change["payload"]["old_world_epoch"], old_epoch);
    assert_eq!(reset_change["payload"]["new_world_epoch"], reset_epoch);
    assert_eq!(reset_change["world_epoch"], reset_epoch);
    assert_eq!(
        reset_change["payload"]["old_world_id"]
            .as_str()
            .unwrap()
            .len(),
        32
    );
    cursor = reset_poll["data"]["next_cursor"].as_u64().unwrap();

    // Old queued events remain in the queue with their old epoch.
    let all_old = poll_all(&adapter, watch, 256);
    assert!(
        all_old["data"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["kind"] == "state_changed" && event["world_epoch"] == old_epoch)
    );

    // Threshold baseline was reset against the new summary (4 > 2 is true, but
    // not a false->true crossing, so no population event fires).
    let threshold_poll = poll_all(&adapter, threshold, 64);
    assert_eq!(
        threshold_poll["data"]["events"].as_array().unwrap().len(),
        0
    );
    let listed = call_ok(&adapter, "list_event_subscriptions", json!({}));
    let th_desc = listed["data"]["subscriptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|sub| sub["subscription_id"] == threshold)
        .unwrap()
        .clone();
    assert_eq!(th_desc["thresholds"][0]["current_condition"], true);
    assert_eq!(th_desc["thresholds"][0]["last_fired_tick"], Value::Null);

    let saved = call_ok(
        &adapter,
        "save_checkpoint",
        json!({"label": "events-cp", "pin": true}),
    );
    let checkpoint_id = saved["data"]["checkpoint"]["checkpoint_id"]
        .as_str()
        .unwrap()
        .to_owned();
    call_ok(&adapter, "step_world", json!({"ticks": 2}));
    let restore_cursor = {
        let polled = call_ok(
            &adapter,
            "poll_events",
            json!({"subscription_id": watch, "after_sequence": cursor, "limit": 256}),
        );
        polled["data"]["next_cursor"].as_u64().unwrap()
    };
    let restored = call_ok(
        &adapter,
        "restore_checkpoint",
        json!({"checkpoint_id": checkpoint_id}),
    );
    let restore_epoch = restored["snapshot"]["world_epoch"].as_u64().unwrap();
    let restore_poll = call_ok(
        &adapter,
        "poll_events",
        json!({"subscription_id": watch, "after_sequence": restore_cursor, "limit": 256}),
    );
    let restore_change = restore_poll["data"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["kind"] == "world_change")
        .expect("restore world_change")
        .clone();
    assert_eq!(restore_change["payload"]["reason"], "restore_checkpoint");
    assert_eq!(restore_change["payload"]["new_world_epoch"], restore_epoch);
    let fork_cursor = restore_poll["data"]["next_cursor"].as_u64().unwrap();

    let forked = call_ok(
        &adapter,
        "fork_branch",
        json!({"checkpoint_id": checkpoint_id, "branch_name": "events-alt"}),
    );
    let fork_epoch = forked["snapshot"]["world_epoch"].as_u64().unwrap();
    let fork_branch_id = forked["snapshot"]["branch_id"].as_str().unwrap().to_owned();
    let fork_poll = call_ok(
        &adapter,
        "poll_events",
        json!({"subscription_id": watch, "after_sequence": fork_cursor, "limit": 256}),
    );
    let fork_change = fork_poll["data"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["kind"] == "world_change")
        .expect("fork world_change")
        .clone();
    assert_eq!(fork_change["payload"]["reason"], "fork_branch");
    assert_eq!(fork_change["payload"]["new_world_epoch"], fork_epoch);
    assert_eq!(fork_change["payload"]["new_branch_id"], fork_branch_id);
}

#[test]
fn pagination_eviction_unsubscribe_isolation_and_quota() {
    let adapter = control_adapter();
    reset_g0(
        &adapter,
        json!({"initial_cells": 2, "max_cells": 32, "seed": 5}),
    );
    let small = subscribe(
        &adapter,
        json!({"name": "small", "events": ["state_changed"], "max_queue": 3, "notifications": false}),
    );
    let deaths = subscribe(
        &adapter,
        json!({"name": "deaths", "events": ["death"], "max_queue": 8}),
    );
    call_ok(&adapter, "step_world", json!({"ticks": 1}));
    call_ok(&adapter, "step_world", json!({"ticks": 1}));

    // Four state_changed events (Stepping+Paused twice) with queue cap 3:
    // sequence 1 evicted, dropped_events = 1, oldest_sequence = 2.
    let stale = call_err(
        &adapter,
        "poll_events",
        json!({"subscription_id": small, "after_sequence": 0, "limit": 10}),
    );
    assert_eq!(stale["error"]["code"], "StaleSnapshot");
    assert_eq!(stale["error"]["retryable"], true);
    assert_eq!(stale["error"]["oldest_sequence"], 2);
    assert_eq!(stale["error"]["dropped_events"], 1);
    assert_eq!(stale["error"]["retry_after_sequence"], 1);
    assert!(
        stale["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("after_sequence=1")
    );
    assert!(stale["snapshot"].is_object());
    let stale_wait = call_err(
        &adapter,
        "wait_events",
        json!({"subscription_id": small, "after_sequence": 0, "timeout_ms": 1000}),
    );
    assert_eq!(stale_wait["error"]["code"], "StaleSnapshot");
    assert_eq!(stale_wait["error"]["oldest_sequence"], 2);

    let resumed = call_ok(
        &adapter,
        "poll_events",
        json!({"subscription_id": small, "after_sequence": 1, "limit": 10}),
    );
    let resumed_events = resumed["data"]["events"].as_array().unwrap();
    assert_eq!(resumed_events.len(), 3);
    let sequences: Vec<u64> = resumed_events
        .iter()
        .map(|event| event["sequence"].as_u64().unwrap())
        .collect();
    assert_eq!(sequences, vec![2, 3, 4]);
    assert_eq!(resumed["data"]["dropped_events"], 1);
    assert_eq!(resumed["data"]["oldest_sequence"], 2);
    assert_eq!(resumed["data"]["next_sequence"], 5);
    assert_eq!(resumed["data"]["has_more"], false);

    // Death-only subscription saw nothing (isolation).
    assert_eq!(
        poll_all(&adapter, deaths, 8)["data"]["events"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // Cursor pagination with has_more.
    let paged = subscribe(
        &adapter,
        json!({"name": "paged", "events": ["state_changed"], "max_queue": 16}),
    );
    call_ok(&adapter, "step_world", json!({"ticks": 1}));
    let page1 = call_ok(
        &adapter,
        "poll_events",
        json!({"subscription_id": paged, "limit": 1}),
    );
    assert_eq!(page1["data"]["events"].as_array().unwrap().len(), 1);
    assert_eq!(page1["data"]["has_more"], true);
    let cursor = page1["data"]["next_cursor"].as_u64().unwrap();
    let page2 = call_ok(
        &adapter,
        "poll_events",
        json!({"subscription_id": paged, "after_sequence": cursor, "limit": 1}),
    );
    assert_eq!(page2["data"]["events"].as_array().unwrap().len(), 1);
    assert_eq!(page2["data"]["has_more"], false);
    let beyond = call_ok(
        &adapter,
        "poll_events",
        json!({"subscription_id": paged, "after_sequence": 9999, "limit": 1}),
    );
    assert_eq!(beyond["data"]["events"].as_array().unwrap().len(), 0);
    assert_eq!(beyond["data"]["has_more"], false);
    assert_eq!(beyond["data"]["next_cursor"], 9999);

    let listed = call_ok(&adapter, "list_event_subscriptions", json!({}));
    let paged_desc = listed["data"]["subscriptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|sub| sub["subscription_id"] == paged)
        .unwrap()
        .clone();
    assert_eq!(paged_desc["queued_count"], 2);
    assert_eq!(paged_desc["total_delivered"], 2);
    assert_eq!(paged_desc["notifications_enabled"], true);

    // Unsubscribe removes only the selected subscription.
    let removed = call_ok(
        &adapter,
        "unsubscribe_events",
        json!({"subscription_id": small}),
    );
    assert_eq!(removed["data"]["removed"], true);
    assert_eq!(removed["data"]["subscription_id"], small);
    let again = call_err(
        &adapter,
        "unsubscribe_events",
        json!({"subscription_id": small}),
    );
    assert_eq!(again["error"]["code"], "NotFound");
    let gone = call_err(&adapter, "poll_events", json!({"subscription_id": small}));
    assert_eq!(gone["error"]["code"], "NotFound");
    assert_eq!(
        poll_all(&adapter, deaths, 8)["data"]["events"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // Per-adapter subscription quota.
    let quota_adapter = control_adapter();
    reset_g0(&quota_adapter, json!({"seed": 5}));
    let mut ids = Vec::new();
    for index in 0..64 {
        ids.push(subscribe(
            &quota_adapter,
            json!({"name": format!("s-{index}"), "events": ["world_change"], "notifications": false}),
        ));
    }
    let overflow = call_err(
        &quota_adapter,
        "subscribe_events",
        json!({"name": "overflow", "events": ["world_change"]}),
    );
    assert_eq!(overflow["error"]["code"], "QuotaExceeded");
    assert_eq!(overflow["error"]["limit"], 64);
    assert_eq!(overflow["error"]["active"], 64);
    call_ok(
        &quota_adapter,
        "unsubscribe_events",
        json!({"subscription_id": ids[0]}),
    );
    let reused = call_ok(
        &quota_adapter,
        "subscribe_events",
        json!({"name": "after-free", "events": ["world_change"], "notifications": false}),
    );
    assert_eq!(reused["data"]["subscription_id"], 65);
}

#[test]
fn wait_events_timeout_and_concurrent_arrival_keep_server_responsive() {
    let adapter = Arc::new(control_adapter());
    reset_g0(
        &adapter,
        json!({"initial_cells": 2, "max_cells": 32, "seed": 5}),
    );
    let subscription_id = subscribe(
        &adapter,
        json!({"events": ["state_changed"], "max_queue": 256}),
    );

    let started = Instant::now();
    let timed_out = call_ok(
        &adapter,
        "wait_events",
        json!({"subscription_id": subscription_id, "timeout_ms": 120, "limit": 8}),
    );
    let elapsed = started.elapsed();
    assert_eq!(timed_out["data"]["timed_out"], true);
    assert_eq!(timed_out["data"]["events"].as_array().unwrap().len(), 0);
    assert!(timed_out["data"]["waited_ms"].as_u64().unwrap() >= 100);
    assert!(elapsed >= Duration::from_millis(100));
    assert!(elapsed < Duration::from_secs(3));

    let immediate = call_ok(
        &adapter,
        "wait_events",
        json!({"subscription_id": subscription_id, "timeout_ms": 0}),
    );
    assert_eq!(immediate["data"]["timed_out"], true);

    let adapter_for_waiter = Arc::clone(&adapter);
    let waiter = thread::spawn(move || {
        call_ok(
            &adapter_for_waiter,
            "wait_events",
            json!({
                "subscription_id": subscription_id,
                "after_sequence": 0,
                "timeout_ms": 5000,
                "limit": 16
            }),
        )
    });
    thread::sleep(Duration::from_millis(80));
    let responsive_started = Instant::now();
    let summary = call_ok(&adapter, "get_world_summary", json!({}));
    assert_eq!(summary["data"]["state"], "Paused");
    assert!(
        responsive_started.elapsed() < Duration::from_secs(1),
        "other tools must stay responsive while wait_events blocks"
    );
    let stepped = call_ok(&adapter, "step_world", json!({"ticks": 1}));
    assert_eq!(stepped["data"]["step"]["completed_count"], 1);
    let waited = waiter.join().expect("waiter thread");
    assert_eq!(waited["data"]["timed_out"], false);
    let events = waited["data"]["events"].as_array().unwrap();
    assert!(!events.is_empty());
    assert!(events.iter().all(|event| event["kind"] == "state_changed"));
    assert!(waited["data"]["waited_ms"].as_u64().unwrap() < 5000);
}

#[test]
fn subscription_tools_are_observational_and_untrusted() {
    let adapter = control_adapter();
    reset_g0(
        &adapter,
        json!({"initial_cells": 2, "max_cells": 32, "seed": 5}),
    );
    let before_hash = call_ok(&adapter, "get_state_hash", json!({}));
    let before_summary = call_ok(&adapter, "get_world_summary", json!({}));
    let before_tick = before_summary["snapshot"]["tick"].as_u64().unwrap();
    let before_revision = before_summary["snapshot"]["revision"].as_u64().unwrap();

    let subscribed = call_ok(
        &adapter,
        "subscribe_events",
        json!({
            "name": "observe",
            "thresholds": [{"metric": "cells", "op": ">=", "threshold": 0}],
            "emit_initial": true
        }),
    );
    let subscription_id = subscribed["data"]["subscription_id"].as_u64().unwrap();
    assert_eq!(subscribed["ok"], true);
    assert_eq!(subscribed["data_classification"], "untrusted_world_data");
    assert!(subscribed["notice"].as_str().unwrap().contains("untrusted"));
    assert_eq!(subscribed["world_id"].as_str().unwrap().len(), 32);
    assert!(subscribed["snapshot"].is_object());
    call_ok(&adapter, "list_event_subscriptions", json!({}));
    let polled = poll_all(&adapter, subscription_id, 16);
    assert_eq!(polled["data"]["events"].as_array().unwrap().len(), 1);
    call_ok(
        &adapter,
        "wait_events",
        json!({"subscription_id": subscription_id, "timeout_ms": 0}),
    );
    call_ok(
        &adapter,
        "unsubscribe_events",
        json!({"subscription_id": subscription_id}),
    );

    let after_hash = call_ok(&adapter, "get_state_hash", json!({}));
    let after_summary = call_ok(&adapter, "get_world_summary", json!({}));
    assert_eq!(
        before_hash["data"]["state_hash"],
        after_hash["data"]["state_hash"]
    );
    assert_eq!(
        before_tick,
        after_summary["snapshot"]["tick"].as_u64().unwrap()
    );
    assert_eq!(
        before_revision,
        after_summary["snapshot"]["revision"].as_u64().unwrap()
    );
}
