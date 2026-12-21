//! End-to-end stdio tests: handshake (legacy 2025-11-25 and modern
//! 2026-07-28), tools/resources over JSON-RPC, clean stdout and error
//! resilience of the real `vitagene-mcp` binary.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vitagene_persistence::catalog::Catalog;
use vitagene_persistence::{PolicyGrant, SidecarContext};
use vitagene_protocol::sim_v2::ActorId;
use vitagene_scheduler::{HOST_BRANCH_ID, HOST_WORLD_ID};

static CLI_TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

const RESPONSE_TIMEOUT: Duration = Duration::from_secs(15);

struct StdioClient {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    reader_handle: Option<thread::JoinHandle<()>>,
    stderr: Arc<Mutex<String>>,
    notifications: Mutex<Vec<Value>>,
}

impl StdioClient {
    fn spawn(args: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_vitagene-mcp"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn vitagene-mcp");
        let stdout = child.stdout.take().expect("stdout pipe");
        let stderr = child.stderr.take().expect("stderr pipe");
        let (tx, rx) = mpsc::channel();
        let reader_handle = thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let stderr_buf = Arc::new(Mutex::new(String::new()));
        let stderr_clone = Arc::clone(&stderr_buf);
        thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                let mut guard = stderr_clone.lock().unwrap_or_else(|p| p.into_inner());
                guard.push_str(&line);
                guard.push('\n');
            }
        });
        let stdin = child.stdin.take().expect("stdin pipe");
        Self {
            child,
            stdin: Some(stdin),
            lines: rx,
            reader_handle: Some(reader_handle),
            stderr: stderr_buf,
            notifications: Mutex::new(Vec::new()),
        }
    }

    fn stderr_snapshot(&self) -> String {
        self.stderr
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn send_value(&mut self, value: &Value) {
        let text = serde_json::to_string(value).expect("serialize JSON-RPC");
        self.send_raw(&text);
    }

    fn send_raw(&mut self, text: &str) {
        let stdin = self.stdin.as_mut().expect("stdin is open");
        stdin.write_all(text.as_bytes()).expect("write MCP message");
        stdin.write_all(b"\n").expect("write newline");
        stdin.flush().expect("flush stdin");
    }

    fn read_json_line(&self, deadline: Instant) -> Value {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .unwrap_or(Duration::ZERO);
        let line = match self.lines.recv_timeout(remaining) {
            Ok(line) => line,
            Err(_) => panic!(
                "timed out waiting for protocol line; stderr:\n{}",
                self.stderr_snapshot()
            ),
        };
        let value: Value = serde_json::from_str(&line).unwrap_or_else(|error| {
            panic!(
                "non-JSON stdout line (protocol must be stdout-only): {line:?}: {error}; stderr:\n{}",
                self.stderr_snapshot()
            )
        });
        assert_eq!(
            value.get("jsonrpc").and_then(Value::as_str),
            Some("2.0"),
            "stdout line is not JSON-RPC 2.0: {line}"
        );
        value
    }

    fn read_response(&self, id: u64) -> Value {
        let deadline = Instant::now() + RESPONSE_TIMEOUT;
        loop {
            let value = self.read_json_line(deadline);
            match value.get("id").and_then(Value::as_u64) {
                Some(found) if found == id => return value,
                Some(other) => panic!("unexpected response id {other}: {value}"),
                None => {
                    // Server notifications are allowed; everything else must be JSON-RPC.
                    assert!(
                        value.get("method").is_some(),
                        "response without id: {value}"
                    );
                    self.notifications
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push(value);
                }
            }
        }
    }

    fn request(&mut self, message: Value) -> Value {
        let id = message
            .get("id")
            .and_then(Value::as_u64)
            .expect("request must carry numeric id");
        self.send_value(&message);
        self.read_response(id)
    }

    fn wait_for_notification(&mut self, method: &str, timeout: Duration) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            let buffered = {
                let mut guard = self
                    .notifications
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard
                    .iter()
                    .position(|value| value.get("method").and_then(Value::as_str) == Some(method))
                    .map(|index| guard.remove(index))
            };
            if let Some(value) = buffered {
                return value;
            }
            let value = self.read_json_line(deadline);
            match value.get("method").and_then(Value::as_str) {
                Some(found) if found == method => return value,
                Some(_) => self
                    .notifications
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(value),
                None => panic!("unexpected non-notification line: {value}"),
            }
        }
    }

    fn close_and_wait(mut self) -> std::process::ExitStatus {
        drop(self.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            match self.child.try_wait().expect("wait child") {
                Some(status) => break status,
                None if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                None => {
                    let _ = self.child.kill();
                    panic!(
                        "server did not exit after stdin EOF; stderr:\n{}",
                        self.stderr_snapshot()
                    );
                }
            }
        };
        if let Some(handle) = self.reader_handle.take() {
            let _ = handle.join();
        }
        status
    }
}

fn tool_result_payload(response: &Value) -> &Value {
    assert!(
        response.get("error").is_none(),
        "unexpected JSON-RPC error: {response}"
    );
    let result = &response["result"];
    assert_eq!(
        result["isError"], false,
        "tool returned isError: {response}"
    );
    &result["structuredContent"]
}

#[test]
fn legacy_initialize_stdio_surface_is_clean_and_resilient() {
    let mut client = StdioClient::spawn(&["--seed", "42", "--ticks", "0"]);

    let init = client.request(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "vitagene-mcp-test", "version": "0.1.0"}
        }
    }));
    let result = &init["result"];
    assert_eq!(result["protocolVersion"], "2025-11-25");
    assert_eq!(result["serverInfo"]["name"], "vitagene-mcp");
    assert!(result["capabilities"]["tools"].is_object());
    assert!(result["capabilities"]["resources"].is_object());
    assert!(
        result["instructions"]
            .as_str()
            .unwrap()
            .contains("Read-only")
    );
    assert!(
        result["instructions"]
            .as_str()
            .unwrap()
            .contains("untrusted")
    );

    client.send_value(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }));

    let ping = client.request(json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}));
    assert!(ping.get("result").is_some(), "ping failed: {ping}");

    let tools = client.request(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}));
    let listed = tools["result"]["tools"].as_array().expect("tools array");
    assert_eq!(listed.len(), 14);
    let names: Vec<&str> = listed
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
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
        ]
    );
    for tool in listed {
        assert_eq!(
            tool["annotations"]["readOnlyHint"], true,
            "{} must be readOnly",
            tool["name"]
        );
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    }

    let capabilities = client.request(json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {"name": "get_capabilities", "arguments": {}}
    }));
    let payload = tool_result_payload(&capabilities);
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["data"]["adapter"]["read_only"], true);
    assert_eq!(capabilities["result"]["content"][0]["type"], "text");
    let content_text = capabilities["result"]["content"][0]["text"]
        .as_str()
        .expect("text content");
    let parsed: Value = serde_json::from_str(content_text).expect("content JSON");
    assert_eq!(parsed, *payload);

    let resources = client.request(json!({"jsonrpc": "2.0", "id": 5, "method": "resources/list"}));
    assert_eq!(
        resources["result"]["resources"].as_array().unwrap().len(),
        5
    );
    let templates = client.request(json!({
        "jsonrpc": "2.0",
        "id": 6,
        "method": "resources/templates/list"
    }));
    assert_eq!(
        templates["result"]["resourceTemplates"][0]["uriTemplate"],
        "vitagene://genome/{id}/disasm{?offset,limit}"
    );

    let isa = client.request(json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "resources/read",
        "params": {"uri": "vitagene://isa/v1"}
    }));
    let isa_text = isa["result"]["contents"][0]["text"].as_str().unwrap();
    let isa_json: Value = serde_json::from_str(isa_text).expect("ISA resource JSON");
    assert_eq!(isa_json["isa_version"], 1);
    assert_eq!(isa_json["opcode_count"], 45);

    let world = client.request(json!({
        "jsonrpc": "2.0",
        "id": 8,
        "method": "resources/read",
        "params": {"uri": "vitagene://world/summary"}
    }));
    let world_text = world["result"]["contents"][0]["text"].as_str().unwrap();
    let world_json: Value = serde_json::from_str(world_text).expect("world resource JSON");
    assert_eq!(world_json["snapshot"]["tick"], 0);
    assert_eq!(world_json["data"]["state"], "Paused");

    let cells = client.request(json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": {"name": "get_cells", "arguments": {"limit": 1}}
    }));
    let cells_payload = tool_result_payload(&cells);
    let cell_id = cells_payload["data"]["cells"][0]["cell_id"]
        .as_u64()
        .expect("cell id");
    let cell = client.request(json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "tools/call",
        "params": {"name": "get_cell", "arguments": {"cell_id": cell_id}}
    }));
    let cell_payload = tool_result_payload(&cell);
    assert_eq!(cell_payload["data"]["cell_id"], cell_id);

    // Unknown tool is a JSON-RPC error; the server must stay alive.
    let unknown = client.request(json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "tools/call",
        "params": {"name": "set_breakpoint", "arguments": {}}
    }));
    assert_eq!(unknown["error"]["code"], -32602);

    // Invalid arguments are tool-level errors with stable codes.
    let invalid = client.request(json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "tools/call",
        "params": {"name": "get_cell", "arguments": {"cell_id": "nope"}}
    }));
    assert_eq!(invalid["result"]["isError"], true);
    assert_eq!(
        invalid["result"]["structuredContent"]["error"]["code"],
        "InvalidArgument"
    );

    // Malformed JSON must not kill the server; the next request still works.
    client.send_raw("{this is not valid json");
    client.send_value(&json!({"jsonrpc": "2.0", "id": 13, "method": "ping"}));
    let deadline = Instant::now() + RESPONSE_TIMEOUT;
    loop {
        let value = client.read_json_line(deadline);
        if value.get("id").and_then(Value::as_u64) == Some(13) {
            assert!(
                value.get("result").is_some(),
                "ping after bad JSON failed: {value}"
            );
            break;
        }
        assert!(
            value.get("error").is_some() || value.get("id").is_none(),
            "unexpected message after malformed JSON: {value}"
        );
    }

    let status = client.close_and_wait();
    assert!(status.success(), "server exit status: {status}");
}

#[test]
fn modern_discover_and_inline_meta_requests_work_over_stdio() {
    let mut client = StdioClient::spawn(&[]);
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "vitagene-mcp-test", "version": "0.1.0"},
        "io.modelcontextprotocol/clientCapabilities": {}
    });

    let discover = client.request(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "server/discover",
        "params": {"_meta": meta}
    }));
    let result = &discover["result"];
    assert_eq!(result["resultType"], "complete");
    let versions: Vec<&str> = result["supportedVersions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(versions.contains(&"2026-07-28"));
    assert!(versions.contains(&"2025-11-25"));
    assert!(result["capabilities"]["tools"].is_object());
    assert!(result["capabilities"]["resources"].is_object());
    assert!(
        result["instructions"]
            .as_str()
            .unwrap()
            .contains("Read-only")
    );

    let tools = client.request(json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": {"_meta": meta}
    }));
    assert_eq!(tools["result"]["resultType"], "complete");
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 14);

    let summary = client.request(json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "_meta": meta,
            "name": "get_world_summary",
            "arguments": {}
        }
    }));
    let payload = tool_result_payload(&summary);
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["snapshot"]["tick"], 0);
    assert_eq!(payload["data"]["launch"]["seed"], 42);

    let unavailable = client.request(json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "_meta": meta,
            "name": "get_trace_v2",
            "arguments": {
                "subscription_id": 1
            }
        }
    }));
    assert_eq!(unavailable["result"]["isError"], true);
    assert_eq!(
        unavailable["result"]["structuredContent"]["error"]["code"],
        "Unavailable"
    );

    let status = client.close_and_wait();
    assert!(status.success(), "server exit status: {status}");
}

#[test]
fn opt_in_sidecar_cli_enforces_policy_and_quota_end_to_end() {
    let id = CLI_TEMP_COUNTER.fetch_add(1, Ordering::AcqRel);
    let dir: PathBuf =
        std::env::temp_dir().join(format!("vitagene-mcp-cli-{}-{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    let catalog_path = dir.join("catalog.sqlite");
    let catalog = Arc::new(Catalog::open(&catalog_path).expect("open sidecar catalog"));
    let actor = ActorId::new("agent-alpha").expect("actor");
    let context = SidecarContext::new(HOST_WORLD_ID, HOST_BRANCH_ID, 0, "mcp.test", 1).unwrap();
    catalog
        .grant_policy(&PolicyGrant {
            grant_id: "cli-grant".to_owned(),
            actor_id: actor.clone(),
            capability: "mcp.read".to_owned(),
            context,
            expires_at_tick: 10_000,
            max_uses: None,
        })
        .expect("grant");
    catalog
        .set_quota_limits("actor:agent-alpha", "request_count", None, Some(1))
        .expect("quota limit");

    let path_text = catalog_path.to_string_lossy().into_owned();
    let args = [
        "--sidecar".to_owned(),
        path_text,
        "--principal".to_owned(),
        "agent-alpha".to_owned(),
        "--session".to_owned(),
        "9".to_owned(),
    ];
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut client = StdioClient::spawn(&arg_refs);
    let init = client.request(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "vitagene-mcp-test", "version": "0.1.0"}
        }
    }));
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    client.send_value(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }));

    let capabilities = client.request(json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {"name": "get_capabilities", "arguments": {}}
    }));
    let payload = tool_result_payload(&capabilities);
    let governance = &payload["data"]["adapter"]["governance"];
    assert_eq!(governance["mode"], "sidecar_v2");
    assert_eq!(governance["principal"], "agent-alpha");
    assert_eq!(governance["session_id"], 9);
    assert_eq!(governance["policy_sidecar_enabled"], true);

    let denied = client.request(json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {"name": "get_world_summary", "arguments": {}}
    }));
    assert_eq!(denied["result"]["isError"], true);
    assert_eq!(
        denied["result"]["structuredContent"]["error"]["code"],
        "QuotaExceeded"
    );
    assert_eq!(
        denied["result"]["structuredContent"]["error"]["unit"],
        "request_count"
    );

    let status = client.close_and_wait();
    assert!(status.success(), "server exit status: {status}");
    drop(catalog);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sidecar_flag_requires_explicit_principal() {
    let output = Command::new(env!("CARGO_BIN_EXE_vitagene-mcp"))
        .args(["--sidecar", "some-catalog.sqlite"])
        .output()
        .expect("run binary");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--principal"), "stderr: {stderr}");
    assert!(output.stdout.is_empty());
}

#[test]
fn control_mode_stdio_exposes_and_runs_autonomous_lab_tools() {
    let id = CLI_TEMP_COUNTER.fetch_add(1, Ordering::AcqRel);
    let dir: PathBuf = std::env::temp_dir().join(format!(
        "vitagene-mcp-control-cli-{}-{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    let data_dir = dir.to_string_lossy().into_owned();
    let args = [
        "--control",
        "--auto-approve",
        "--data-dir",
        &data_dir,
        "--principal",
        "agent-lab",
        "--seed",
        "42",
        "--ticks",
        "0",
    ];
    let mut client = StdioClient::spawn(&args);
    let init = client.request(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "vitagene-mcp-test", "version": "0.1.0"}
        }
    }));
    assert!(
        init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("control tools")
    );
    client.send_value(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }));

    let listed = client.request(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 35);
    for expected in [
        "reset_world",
        "step_world",
        "inject_genome",
        "save_checkpoint",
    ] {
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == expected)
            .unwrap_or_else(|| panic!("missing control tool {expected}"));
        assert_eq!(tool["annotations"]["readOnlyHint"], false);
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    }

    let capabilities = client.request(json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {"name": "get_capabilities", "arguments": {}}
    }));
    let caps = tool_result_payload(&capabilities);
    assert_eq!(caps["data"]["adapter"]["read_only"], false);
    assert_eq!(caps["data"]["adapter"]["control"]["enabled"], true);
    assert_eq!(caps["data"]["adapter"]["control"]["auto_approve"], true);
    assert_eq!(caps["data"]["state_hash"]["available"], true);

    let g0 = include_str!("../../../../assets/genomes/reference/g0_phototroph.asm");
    let reset = client.request(json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {"name": "reset_world", "arguments": {"genome_asm": g0, "initial_cells": 2, "seed": 1}}
    }));
    let reset_payload = tool_result_payload(&reset);
    assert_eq!(reset_payload["data"]["summary"]["cell_count"], 2);

    let stepped = client.request(json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": {"name": "step_world", "arguments": {"ticks": 3}}
    }));
    let stepped_payload = tool_result_payload(&stepped);
    assert_eq!(stepped_payload["data"]["summary"]["tick"], 3);

    let injected = client.request(json!({
        "jsonrpc": "2.0",
        "id": 6,
        "method": "tools/call",
        "params": {"name": "inject_genome", "arguments": {
            "assembly": g0,
            "x_q16_16": 5 * 65536,
            "y_q16_16": 5 * 65536
        }}
    }));
    let injected_payload = tool_result_payload(&injected);
    assert_eq!(
        injected_payload["data"]["outcome"]["kind"],
        "injected_genome"
    );

    let saved = client.request(json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {"name": "save_checkpoint", "arguments": {"label": "stdio"}}
    }));
    let saved_payload = tool_result_payload(&saved);
    assert_eq!(saved_payload["data"]["job"]["state"], "Committed");
    assert!(saved_payload["data"]["checkpoint"]["checkpoint_id"].is_string());

    // Event subscriptions: subscribe, step and receive the custom push
    // notification notifications/vitagene/event on stdio.
    let event_caps = client.request(json!({
        "jsonrpc": "2.0",
        "id": 8,
        "method": "tools/call",
        "params": {"name": "get_capabilities", "arguments": {}}
    }));
    let event_caps_payload = tool_result_payload(&event_caps);
    assert_eq!(
        event_caps_payload["data"]["adapter"]["events"]["notifications"]["method"],
        "notifications/vitagene/event"
    );
    let subscribed = client.request(json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": {"name": "subscribe_events", "arguments": {
            "name": "stdio-events",
            "events": ["state_changed"],
            "max_queue": 64
        }}
    }));
    let subscribed_payload = tool_result_payload(&subscribed);
    let subscription_id = subscribed_payload["data"]["subscription_id"]
        .as_u64()
        .expect("subscription id");
    let event_step = client.request(json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "tools/call",
        "params": {"name": "step_world", "arguments": {"ticks": 1}}
    }));
    let event_step_payload = tool_result_payload(&event_step);
    assert_eq!(event_step_payload["data"]["step"]["completed_count"], 1);
    let notification =
        client.wait_for_notification("notifications/vitagene/event", Duration::from_secs(5));
    let params = &notification["params"];
    assert_eq!(params["data_classification"], "untrusted_world_data");
    assert!(params["notice"].as_str().unwrap().contains("untrusted"));
    let event = &params["event"];
    assert_eq!(event["subscription_id"], subscription_id);
    assert_eq!(event["kind"], "state_changed");
    assert_eq!(event["source"], "host");
    assert!(event["payload"]["state"].is_string());
    assert!(event["sequence"].as_u64().unwrap() >= 1);

    let status = client.close_and_wait();
    assert!(status.success(), "server exit status: {status}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn help_and_version_exit_without_mcp_traffic() {
    let output = Command::new(env!("CARGO_BIN_EXE_vitagene-mcp"))
        .arg("--help")
        .output()
        .expect("run --help");
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("--seed"));
    assert!(text.contains("stdio"));

    let output = Command::new(env!("CARGO_BIN_EXE_vitagene-mcp"))
        .arg("--version")
        .output()
        .expect("run --version");
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("vitagene-mcp"));
}

fn open_read_only(args: &[&str]) -> StdioClient {
    let mut client = StdioClient::spawn(args);
    let init = client.request(json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "vitagene-mcp-launch-test", "version": "0.1.0"}
        }
    }));
    assert!(init["result"]["capabilities"]["tools"].is_object());
    client.send_value(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    client
}

fn read_tool(client: &mut StdioClient, id: u64, name: &str, args: Value) -> Value {
    let response = client.request(json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": name, "arguments": args}
    }));
    assert!(!response.to_string().contains("private-marker"));
    tool_result_payload(&response).clone()
}

#[test]
fn running_schema_matches_the_offline_binary_and_warns_on_stale_clients() {
    let offline = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_vitagene-mcp"))
            .arg("--build-info")
            .args(args)
            .output()
            .expect("read build identity");
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let local = offline(&[]);
    let control = offline(&["--control"]);
    assert_ne!(local["schema_hash"], control["schema_hash"]);
    assert_eq!(local["git_commit"], control["git_commit"]);
    let expected_commit = env!("VITAGENE_MCP_COMMIT");
    assert_eq!(
        local["git_commit"].as_str(),
        (!expected_commit.is_empty()).then_some(expected_commit)
    );
    assert!(local["build_timestamp_unix"].is_u64());
    assert_eq!(local["read_only"], true);
    assert_eq!(control["read_only"], false);
    assert_eq!(local["tool_count"], vitagene_mcp::tools::TOOL_NAMES.len());
    assert_eq!(
        control["tool_count"],
        vitagene_mcp::tools::tool_names_for(true).len()
    );

    let mut client = open_read_only(&["--ticks", "3", "--seed", "73"]);
    let list = client.request(json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}
    }));
    let caps = read_tool(&mut client, 3, "get_capabilities", json!({}));
    let adapter = &caps["data"]["adapter"];
    assert_eq!(adapter["build"], local);
    assert_eq!(adapter["tools"], json!(vitagene_mcp::tools::TOOL_NAMES));
    let availability = adapter["tool_availability"].as_array().unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), vitagene_mcp::tools::TOOL_NAMES.len());
    assert_eq!(tools.len(), availability.len());
    for ((name, tool), state) in vitagene_mcp::tools::TOOL_NAMES
        .iter()
        .zip(tools)
        .zip(availability)
    {
        assert_eq!(&tool["name"], name);
        assert_eq!(&state["tool"], name);
        let status = if *name == "get_trace_v2" {
            "Unavailable"
        } else {
            "Available"
        };
        assert_eq!(state["status"], status, "{name}");
    }
    // Recompute from what actually travelled over stdio; rotating worlds,
    // executable paths, timestamps and session policies must not affect it.
    let mut surface = json!({
        "version": 1, "tools": tools, "tool_availability": availability,
        "v2_queries": adapter["v2_queries"],
    });
    surface.sort_all_objects();
    let expected = blake3::hash(surface.to_string().as_bytes())
        .to_hex()
        .to_string();
    assert_eq!(local["schema_hash"], expected);
    for (id, hash, matches) in [
        (4, json!(expected), true),
        (5, control["schema_hash"].clone(), false),
    ] {
        let response = read_tool(
            &mut client,
            id,
            "get_capabilities",
            json!({"expected_schema_hash": hash}),
        );
        assert_eq!(response["snapshot"], caps["snapshot"]);
        assert_eq!(response["data"]["state_hash"], caps["data"]["state_hash"]);
        let build = &response["data"]["adapter"]["build"];
        assert_eq!(build["schema_hash_matches"], matches);
        assert_eq!(build["warning"].is_null(), matches);
        if !matches {
            assert!(
                build["warning"]
                    .as_str()
                    .unwrap()
                    .contains("SchemaMismatch")
            );
        }
    }
    assert!(client.close_and_wait().success());
}

fn launch_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "vitagene-mcp-private-marker-{}-{}",
        std::process::id(),
        CLI_TEMP_COUNTER.fetch_add(1, Ordering::AcqRel)
    ));
    fs::create_dir(&dir).unwrap();
    dir
}

#[test]
fn read_only_launch_mixed_founders_match_paused_cells_without_disclosing_paths() {
    let dir = launch_dir();
    let scenarios = dir.join("scenarios");
    fs::create_dir(&scenarios).unwrap();
    fs::write(
        scenarios.join("private-marker-g0.asm"),
        vitagene_scheduler::G0_PHOTOTROPH_ASM,
    )
    .unwrap();
    let scenario = json!({
        "schema_version": 2, "name": "private-marker", "description": "private-marker",
        "ruleset_version": 2, "seed": 17, "ticks": 1234,
        "founders": [
            {"genome": "private-marker-g0.asm", "count": 2},
            {"genome": "genomes/reference/g10_stalker.asm", "count": 1}
        ],
        "founder_layout": "explicit",
        "founder_positions_q16": [
            {"x_q16": 262144, "y_q16": 262144},
            {"x_q16": 524288, "y_q16": 262144},
            {"x_q16": 786432, "y_q16": 262144}
        ]
    });
    fs::write(scenarios.join("private-marker.json"), scenario.to_string()).unwrap();
    let mut client = open_read_only(&[
        "--assets-dir",
        dir.to_str().unwrap(),
        "--scenario",
        "private-marker.json",
    ]);
    let caps = read_tool(&mut client, 2, "get_capabilities", json!({}));
    assert_eq!(caps["data"]["adapter"]["read_only"], true);
    let launch = &caps["data"]["adapter"]["launch"];
    assert_eq!(launch["scenario"], "custom");
    assert_eq!(launch["seed"], 17);
    assert_eq!(launch["seed_source"], "scenario");
    assert_eq!(launch["ruleset_version"], 2);
    assert_eq!(launch["initial_cells"], 3);
    assert_eq!(launch["pre_run_ticks"], 0);
    assert_eq!(launch["control_enabled"], false);
    assert_eq!(launch["ticks_advance_via_mcp"], false);
    assert!(launch["genesis_binding_v1"].is_string());
    let founders = &launch["founders"];
    assert_eq!(founders["source"], "scenario");
    assert_eq!(founders["layout"], "explicit");
    assert_eq!(founders["cell_count"], 3);
    assert_eq!(founders["roster_slots"], 3);
    assert_eq!(founders["unique_genomes"], 2);
    assert_eq!(founders["order"], json!([0, 0, 1]));
    assert_eq!(founders["truncated"], false);
    let genomes = &founders["genomes"];
    assert_eq!(genomes[0]["name"], "g0_phototroph");
    assert_eq!(genomes[0]["count"], 2);
    assert_eq!(genomes[1]["name"], "g10_stalker");
    assert_eq!(genomes[1]["count"], 1);
    let summary = read_tool(&mut client, 3, "get_world_summary", json!({}));
    assert_eq!(summary["snapshot"]["tick"], 0);
    assert_eq!(summary["data"]["state"], "Paused");
    assert_eq!(summary["data"]["launch"], *launch);
    let page = read_tool(&mut client, 4, "get_cells", json!({"limit": 3}));
    let cells = page["data"]["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 3);
    for (i, index) in [0, 0, 1].into_iter().enumerate() {
        assert_eq!(cells[i]["genome"], genomes[index]["genome"]);
        let position = &scenario["founder_positions_q16"][i];
        assert_eq!(cells[i]["x_q16_16"], position["x_q16"]);
        assert_eq!(cells[i]["y_q16_16"], position["y_q16"]);
    }
    let stalker = read_tool(
        &mut client,
        5,
        "get_cell",
        json!({"cell_id": cells[2]["cell_id"]}),
    );
    assert_eq!(stalker["data"]["genome"], genomes[1]["genome"]);
    let tools = client.request(json!({"jsonrpc": "2.0", "id": 6, "method": "tools/list"}));
    for tool in tools["result"]["tools"].as_array().unwrap() {
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert!(!matches!(
            tool["name"].as_str(),
            Some("play_world" | "step_world" | "reset_world")
        ));
    }
    let denied = client.request(json!({
        "jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": {"name": "step_world", "arguments": {"ticks": 1}}
    }));
    assert!(denied.get("error").is_some() || denied["result"]["isError"] == true);
    let after = read_tool(&mut client, 8, "get_world_summary", json!({}));
    assert_eq!(after["snapshot"], summary["snapshot"]);
    assert_eq!(after["data"]["state"], "Paused");
    assert!(!client.stderr_snapshot().contains("private-marker"));
    assert!(client.close_and_wait().success());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn read_only_launch_lagoon_counts_materialized_founders_and_roster_separately() {
    let mut client = open_read_only(&["--scenario", "scenarios/desktop_living.json"]);
    let summary = read_tool(&mut client, 2, "get_world_summary", json!({}));
    let launch = &summary["data"]["launch"];
    assert_eq!(launch["scenario"], "desktop_living");
    assert_eq!(launch["seed_source"], "scenario");
    assert_eq!(summary["snapshot"]["tick"], 0);
    let founders = &launch["founders"];
    assert_eq!(founders["source"], "lagoon");
    assert_eq!(founders["roster_slots"], 32);
    assert_eq!(founders["cell_count"], 64);
    assert_eq!(founders["unique_genomes"], 15);
    let order = founders["order"].as_array().unwrap();
    assert_eq!(order.len(), 64);
    assert_eq!(order[..32], order[32..]);
    assert!(client.close_and_wait().success());
}

#[test]
fn read_only_launch_open_lagoon_reports_four_shoals() {
    let mut client = open_read_only(&["--scenario", "scenarios/open_lagoon.json"]);
    let summary = read_tool(&mut client, 2, "get_world_summary", json!({}));
    let launch = &summary["data"]["launch"];
    assert_eq!(launch["scenario"], "open_lagoon");
    let founders = &launch["founders"];
    assert_eq!(founders["source"], "open_lagoon");
    assert_eq!(founders["layout"], "four_shoals");
    assert_eq!(founders["roster_slots"], 32);
    assert_eq!(founders["cell_count"], 128);
    assert_eq!(founders["unique_genomes"], 14);
    let order = founders["order"].as_array().unwrap();
    assert_eq!(order.len(), 128);
    let (shoals, tail) = order.as_chunks::<32>();
    assert!(tail.is_empty());
    assert!(shoals.iter().all(|shoal| shoal == &shoals[0]));
    assert!(client.close_and_wait().success());
}

#[test]
fn read_only_launch_cli_overrides_roster_seed_and_ticks_without_trusting_file_name() {
    let dir = launch_dir();
    let genome = dir.join("g0_phototroph.asm");
    fs::write(&genome, "GENE Pause\n    HALT\nEND\n").unwrap();
    let mut client = open_read_only(&[
        "--scenario",
        "scenarios/s4_predation_detritus.json",
        "--genome",
        genome.to_str().unwrap(),
        "--seed",
        "42",
        "--ticks",
        "3",
    ]);
    let summary = read_tool(&mut client, 2, "get_world_summary", json!({}));
    assert_eq!(summary["snapshot"]["tick"], 3);
    assert_eq!(summary["data"]["state"], "Paused");
    let launch = &summary["data"]["launch"];
    assert_eq!(launch["scenario"], "s4_predation_detritus");
    assert_eq!(launch["seed"], 42);
    assert_eq!(launch["seed_source"], "explicit");
    assert_eq!(launch["pre_run_ticks"], 3);
    assert_eq!(launch["control_enabled"], false);
    let founders = &launch["founders"];
    assert_eq!(founders["source"], "genome");
    assert_eq!(founders["layout"], "lattice");
    assert_eq!(founders["roster_slots"], 1);
    assert_eq!(founders["cell_count"], 12);
    assert_eq!(founders["unique_genomes"], 1);
    assert_eq!(founders["genomes"][0]["name"], "custom");
    assert_eq!(
        founders["genomes"][0]["genome"]["digest"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    assert!(client.close_and_wait().success());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn read_only_launch_defaults_to_embedded_g0_and_bounds_large_rosters() {
    let mut client = open_read_only(&[]);
    let caps = read_tool(&mut client, 2, "get_capabilities", json!({}));
    let launch = &caps["data"]["adapter"]["launch"];
    assert!(launch["scenario"].is_null());
    assert_eq!(launch["seed"], 42);
    assert_eq!(launch["seed_source"], "default");
    assert_eq!(launch["founders"]["source"], "embedded_g0");
    assert_eq!(launch["founders"]["genomes"][0]["name"], "g0_phototroph");
    assert!(client.close_and_wait().success());

    let dir = launch_dir();
    let path = dir.join("large.json");
    fs::write(
        &path,
        json!({"initial_cells": 300, "max_cells": 1024}).to_string(),
    )
    .unwrap();
    let mut client = open_read_only(&["--scenario", path.to_str().unwrap()]);
    let caps = read_tool(&mut client, 2, "get_capabilities", json!({}));
    let founders = &caps["data"]["adapter"]["launch"]["founders"];
    assert_eq!(founders["cell_count"], 300);
    assert_eq!(founders["genomes"][0]["count"], 300);
    assert_eq!(founders["order"].as_array().unwrap().len(), 256);
    assert_eq!(founders["truncated"], true);
    assert!(client.close_and_wait().success());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn read_only_launch_rejects_bad_inputs_before_serving() {
    let dir = launch_dir();
    let invalid = dir.join("private-marker.json");
    fs::write(&invalid, json!({"ruleset_version": 999}).to_string()).unwrap();
    let malformed = dir.join("malformed.json");
    fs::write(&malformed, "{private-marker").unwrap();
    for (code, args) in [
        (2, vec!["--scenario"]),
        (2, vec!["--genome", ""]),
        (2, vec!["--assets-dir", "--ticks", "1"]),
        (2, vec!["--scenario", "x", "--scenario", "y"]),
        (2, vec!["--control", "--scenario", "private-marker.json"]),
        (2, vec!["--control", "--genome", "private-marker.asm"]),
        (2, vec!["--control", "--assets-dir", dir.to_str().unwrap()]),
        (1, vec!["--genome", "missing-private-marker.asm"]),
        (1, vec!["--scenario", invalid.to_str().unwrap()]),
        (1, vec!["--scenario", malformed.to_str().unwrap()]),
        (1, vec!["--assets-dir", invalid.to_str().unwrap()]),
        (1, vec!["--ticks", "100001"]),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_vitagene-mcp"))
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}");
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private-marker"));
    }
    fs::remove_dir_all(dir).unwrap();
}
