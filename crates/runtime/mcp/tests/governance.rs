//! Tests for pre-gateway ingress limits and opt-in sidecar v2 policy/quota
//! governance (atomic reserve/settle/release, denials before any host call).

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};
use vitagene_mcp::adapter::Adapter;
use vitagene_mcp::governance::{
    GovernanceConfig, QUOTA_UNIT_HEAVY_QUERY, QUOTA_UNIT_REQUEST_COUNT,
};
use vitagene_mcp::launch::build_gateway;
use vitagene_persistence::catalog::Catalog;
use vitagene_persistence::{PolicyGrant, SidecarContext};
use vitagene_protocol::sim_v2::ActorId;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

struct TempDir {
    dir: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::AcqRel);
        let dir =
            std::env::temp_dir().join(format!("vitagene-mcp-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self { dir }
    }

    fn catalog_path(&self) -> PathBuf {
        self.dir.join("catalog.sqlite")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn arguments(value: Value) -> Option<Map<String, Value>> {
    match value {
        Value::Null => None,
        Value::Object(map) => Some(map),
        other => panic!("test arguments must be object or null, got {other}"),
    }
}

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

fn call_err(adapter: &Adapter, name: &str, args: Value) -> Value {
    let map = arguments(args);
    let result = adapter
        .call_tool(name, map.as_ref())
        .expect("known tool must return a tool result");
    assert_eq!(
        result.is_error,
        Some(true),
        "tool {name} did not return isError"
    );
    result.structured_content.expect("structuredContent")
}

struct SidecarFixture {
    _temp: TempDir,
    catalog: Arc<Catalog>,
    actor: ActorId,
    world_id: vitagene_protocol::WorldId,
    branch_id: vitagene_protocol::BranchId,
    tick: u64,
    session_id: u64,
}

impl SidecarFixture {
    fn new(tag: &str) -> Self {
        let temp = TempDir::new(tag);
        let catalog = Arc::new(Catalog::open(&temp.catalog_path()).expect("open sidecar catalog"));
        let gateway = build_gateway(42, 2).expect("world");
        let world_id = gateway.world_id();
        let branch_id = gateway.branch_id();
        let tick = gateway.tick_hint();
        let actor = ActorId::new("agent-alpha").expect("actor");
        drop(gateway);
        Self {
            _temp: temp,
            catalog,
            actor,
            world_id,
            branch_id,
            tick,
            session_id: 11,
        }
    }

    fn actor_scope(&self) -> String {
        format!("actor:{}", self.actor.as_str())
    }

    fn session_scope(&self) -> String {
        format!("mcp-session:{}", self.session_id)
    }

    fn grant(&self, capability: &str, grant_id: &str, max_uses: Option<u64>) {
        let context =
            SidecarContext::new(self.world_id, self.branch_id, self.tick, "mcp.test", 1).unwrap();
        self.catalog
            .grant_policy(&PolicyGrant {
                grant_id: grant_id.to_owned(),
                actor_id: self.actor.clone(),
                capability: capability.to_owned(),
                context,
                expires_at_tick: self.tick.saturating_add(10_000),
                max_uses,
            })
            .expect("grant policy");
    }

    fn grant_read(&self) {
        self.grant("mcp.read", "grant-read", None);
    }

    fn adapter(&self, rate_limit: u32, max_in_flight: usize) -> Adapter {
        let config = GovernanceConfig::new(self.actor.clone(), self.session_id)
            .with_sidecar(Arc::clone(&self.catalog))
            .with_rate_limit(rate_limit, Duration::from_secs(60))
            .with_max_in_flight(max_in_flight);
        let gateway = build_gateway(42, 2).expect("world");
        Adapter::with_config(gateway, config).expect("adapter")
    }
}

#[test]
fn sidecar_policy_denial_happens_before_any_gateway_call() {
    let fixture = SidecarFixture::new("policy");
    let adapter = fixture.adapter(100, 4);

    let denied = call_err(&adapter, "get_capabilities", Value::Null);
    assert_eq!(denied["error"]["code"], "PolicyDenied");
    assert_eq!(denied["error"]["retryable"], false);
    assert_eq!(denied["error"]["principal"], "agent-alpha");
    assert_eq!(denied["error"]["tool"], "get_capabilities");
    assert!(denied["error"]["required_capabilities"].is_array());
    assert_eq!(
        adapter.gateway().request_count(),
        0,
        "policy denial must happen before the discovery/gateway call"
    );

    let denied_summary = call_err(&adapter, "get_world_summary", Value::Null);
    assert_eq!(denied_summary["error"]["code"], "PolicyDenied");
    assert_eq!(adapter.gateway().request_count(), 0);

    fixture.grant_read();
    let ok = call_ok(&adapter, "get_world_summary", Value::Null);
    assert_eq!(ok["ok"], true);
    assert!(adapter.gateway().request_count() > 0);

    let capabilities = call_ok(&adapter, "get_capabilities", Value::Null);
    let governance = &capabilities["data"]["adapter"]["governance"];
    assert_eq!(governance["mode"], "sidecar_v2");
    assert_eq!(governance["transport"], "stdio_local_in_process");
    assert_eq!(governance["network_service"], false);
    assert_eq!(governance["policy_sidecar_enabled"], true);
    assert_eq!(governance["quota_sidecar_enabled"], true);
    assert_eq!(governance["principal"], "agent-alpha");
    assert_eq!(governance["session_id"], 11);
    assert_eq!(governance["quota_scopes"]["actor"], "actor:agent-alpha");
    assert_eq!(governance["quota_scopes"]["session"], "mcp-session:11");
    assert_eq!(
        governance["quota_units"]["heavy_query_count"],
        QUOTA_UNIT_HEAVY_QUERY
    );
    let accounts = governance["sidecar_quota_accounts"]["accounts"]
        .as_array()
        .unwrap();
    assert_eq!(accounts.len(), 4);
    let text = serde_json::to_string(&capabilities).unwrap();
    assert!(!text.contains("catalog.sqlite"));
    assert!(!text.contains("vitagene-mcp-policy"));
    assert!(!text.contains("online\":true"));
}

#[test]
fn sidecar_grant_use_limit_and_revocation_are_enforced_before_gateway() {
    let fixture = SidecarFixture::new("grants");
    fixture.grant("mcp.get_branches", "grant-one-use", Some(1));
    let adapter = fixture.adapter(100, 4);

    let first = call_ok(&adapter, "get_branches", json!({}));
    assert_eq!(first["ok"], true);
    assert_eq!(first["data"]["world"]["seed"], 42);
    let calls_after_first = adapter.gateway().request_count();

    let exhausted = call_err(&adapter, "get_branches", json!({}));
    assert_eq!(exhausted["error"]["code"], "PolicyDenied");
    assert_eq!(adapter.gateway().request_count(), calls_after_first);

    // A different tool is still denied because only mcp.get_branches was granted.
    let other = call_err(&adapter, "get_world_summary", Value::Null);
    assert_eq!(other["error"]["code"], "PolicyDenied");
    assert_eq!(adapter.gateway().request_count(), calls_after_first);

    fixture.grant_read();
    let ok = call_ok(&adapter, "get_world_summary", Value::Null);
    assert_eq!(ok["ok"], true);
    fixture
        .catalog
        .revoke_policy_grant("grant-read")
        .expect("revoke");
    let calls_before_revoked = adapter.gateway().request_count();
    let revoked = call_err(&adapter, "get_world_summary", Value::Null);
    assert_eq!(revoked["error"]["code"], "PolicyDenied");
    assert_eq!(adapter.gateway().request_count(), calls_before_revoked);
}

#[test]
fn rate_limit_denies_before_gateway_and_recovers_after_window() {
    let fixture = SidecarFixture::new("rate");
    fixture.grant_read();
    let adapter = fixture
        .adapter_builder()
        .with_rate_limit(1, Duration::from_millis(500))
        .with_max_in_flight(2)
        .build();
    let first = call_ok(&adapter, "get_world_summary", Value::Null);
    assert_eq!(first["ok"], true);
    let calls_after_first = adapter.gateway().request_count();

    let denied = call_err(&adapter, "get_world_summary", Value::Null);
    assert_eq!(denied["error"]["code"], "QuotaExceeded");
    assert_eq!(denied["error"]["retryable"], true);
    assert_eq!(denied["error"]["scope"], "rate_limit");
    assert_eq!(denied["error"]["limit"], 1);
    assert_eq!(denied["error"]["window_ms"], 500);
    assert_eq!(adapter.gateway().request_count(), calls_after_first);

    std::thread::sleep(Duration::from_millis(650));
    let after_window = call_ok(&adapter, "get_world_summary", Value::Null);
    assert_eq!(after_window["ok"], true);
}

trait FixtureBuilderExt {
    fn adapter_builder(&self) -> AdapterBuilder<'_>;
}

impl FixtureBuilderExt for SidecarFixture {
    fn adapter_builder(&self) -> AdapterBuilder<'_> {
        AdapterBuilder {
            fixture: self,
            rate_limit: 100,
            rate_window: Duration::from_secs(60),
            max_in_flight: 4,
        }
    }
}

struct AdapterBuilder<'a> {
    fixture: &'a SidecarFixture,
    rate_limit: u32,
    rate_window: Duration,
    max_in_flight: usize,
}

impl AdapterBuilder<'_> {
    fn with_rate_limit(mut self, max_requests: u32, window: Duration) -> Self {
        self.rate_limit = max_requests;
        self.rate_window = window;
        self
    }

    fn with_max_in_flight(mut self, max_in_flight: usize) -> Self {
        self.max_in_flight = max_in_flight;
        self
    }

    fn build(self) -> Adapter {
        let config = GovernanceConfig::new(self.fixture.actor.clone(), self.fixture.session_id)
            .with_sidecar(Arc::clone(&self.fixture.catalog))
            .with_rate_limit(self.rate_limit, self.rate_window)
            .with_max_in_flight(self.max_in_flight);
        let gateway = build_gateway(42, 2).expect("world");
        Adapter::with_config(gateway, config).expect("adapter")
    }
}

#[test]
fn sidecar_request_count_quota_denies_before_gateway() {
    let fixture = SidecarFixture::new("request-quota");
    fixture.grant_read();
    fixture
        .catalog
        .set_quota_limits(
            &fixture.actor_scope(),
            QUOTA_UNIT_REQUEST_COUNT,
            None,
            Some(1),
        )
        .expect("set limit");
    let adapter = fixture.adapter(100, 4);

    let first = call_ok(&adapter, "get_world_summary", Value::Null);
    assert_eq!(first["ok"], true);
    let calls_after_first = adapter.gateway().request_count();
    let account = fixture
        .catalog
        .get_quota_account(&fixture.actor_scope(), QUOTA_UNIT_REQUEST_COUNT)
        .unwrap();
    assert_eq!(account.consumed, 1);
    assert_eq!(account.reserved, 0);

    let denied = call_err(&adapter, "get_world_summary", Value::Null);
    assert_eq!(denied["error"]["code"], "QuotaExceeded");
    assert_eq!(denied["error"]["retryable"], false);
    assert_eq!(denied["error"]["unit"], QUOTA_UNIT_REQUEST_COUNT);
    assert_eq!(denied["error"]["limit"], 1);
    assert_eq!(denied["error"]["required"], 2);
    assert_eq!(adapter.gateway().request_count(), calls_after_first);
    let ledger = fixture
        .catalog
        .list_quota_ledger(&fixture.actor_scope(), QUOTA_UNIT_REQUEST_COUNT)
        .unwrap();
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0].operation, "consume_direct");
    assert_eq!(ledger[0].context.phase, "mcp.query");
    assert!(ledger[0].idempotency_key.is_none());
    let session_account = fixture
        .catalog
        .get_quota_account(&fixture.session_scope(), QUOTA_UNIT_REQUEST_COUNT)
        .unwrap();
    assert_eq!(session_account.consumed, 1);
    assert_eq!(session_account.reserved, 0);
}

#[test]
fn heavy_query_reserves_settles_and_denies_before_gateway() {
    let fixture = SidecarFixture::new("heavy-settle");
    fixture.grant_read();
    fixture
        .catalog
        .set_quota_limits(
            &fixture.actor_scope(),
            QUOTA_UNIT_HEAVY_QUERY,
            None,
            Some(1),
        )
        .expect("set limit");
    let adapter = fixture.adapter(100, 4);

    let first = call_ok(
        &adapter,
        "get_analytics",
        json!({"from_tick": 0, "to_tick": 2, "max_samples": 8}),
    );
    assert_eq!(first["ok"], true);
    let heavy = fixture
        .catalog
        .get_quota_account(&fixture.actor_scope(), QUOTA_UNIT_HEAVY_QUERY)
        .unwrap();
    assert_eq!(heavy.consumed, 1);
    assert_eq!(heavy.reserved, 0);
    let ledger = fixture
        .catalog
        .list_quota_ledger(&fixture.actor_scope(), QUOTA_UNIT_HEAVY_QUERY)
        .unwrap();
    assert_eq!(
        ledger
            .iter()
            .map(|e| e.operation.as_str())
            .collect::<Vec<_>>(),
        vec!["reserve", "consume_reserved"]
    );
    let calls_after_first = adapter.gateway().request_count();

    let denied = call_err(
        &adapter,
        "get_analytics",
        json!({"from_tick": 0, "to_tick": 2, "max_samples": 8}),
    );
    assert_eq!(denied["error"]["code"], "QuotaExceeded");
    assert_eq!(denied["error"]["unit"], QUOTA_UNIT_HEAVY_QUERY);
    assert_eq!(denied["error"]["limit"], 1);
    assert_eq!(denied["error"]["required"], 2);
    assert_eq!(
        adapter.gateway().request_count(),
        calls_after_first,
        "heavy quota denial must happen before gateway"
    );
    // The denied heavy query did not consume request_count either.
    let requests = fixture
        .catalog
        .get_quota_account(&fixture.actor_scope(), QUOTA_UNIT_REQUEST_COUNT)
        .unwrap();
    assert_eq!(requests.consumed, 1);
}

#[test]
fn heavy_query_releases_reservation_on_error() {
    let fixture = SidecarFixture::new("heavy-release");
    fixture.grant_read();
    let adapter = fixture.adapter(100, 4);

    let stale = call_err(
        &adapter,
        "get_analytics",
        json!({
            "from_tick": 0,
            "to_tick": 2,
            "max_samples": 8,
            "snapshot_tick": 999
        }),
    );
    assert_eq!(stale["error"]["code"], "StaleSnapshot");
    let heavy = fixture
        .catalog
        .get_quota_account(&fixture.actor_scope(), QUOTA_UNIT_HEAVY_QUERY)
        .unwrap();
    assert_eq!(heavy.consumed, 0);
    assert_eq!(heavy.reserved, 0);
    let ledger = fixture
        .catalog
        .list_quota_ledger(&fixture.actor_scope(), QUOTA_UNIT_HEAVY_QUERY)
        .unwrap();
    assert_eq!(
        ledger
            .iter()
            .map(|e| e.operation.as_str())
            .collect::<Vec<_>>(),
        vec!["reserve", "release_reserved"]
    );
    // Only the discovery/snapshot call reached the gateway; the v2 GetAnalytics
    // query itself was not sent because the expected snapshot was stale.
    assert_eq!(adapter.gateway().request_count(), 1);
    let requests = fixture
        .catalog
        .get_quota_account(&fixture.actor_scope(), QUOTA_UNIT_REQUEST_COUNT)
        .unwrap();
    assert_eq!(requests.consumed, 1);
}

#[test]
fn oversized_arguments_and_invalid_governance_config_are_rejected() {
    let adapter = Adapter::new(build_gateway(42, 0).expect("world"));
    let oversized = call_err(
        &adapter,
        "get_world_summary",
        json!({"padding": "x".repeat(20_000)}),
    );
    assert_eq!(oversized["error"]["code"], "InvalidArgument");
    assert_eq!(
        adapter.gateway().request_count(),
        0,
        "argument size rejection must happen before gateway"
    );
    assert_eq!(adapter.gateway().gateway_in_flight(), 0);

    let secret_actor = ActorId::new("sk-secret-token").unwrap();
    let config = GovernanceConfig::new(secret_actor, 1);
    let error = Adapter::with_config(build_gateway(42, 0).expect("world"), config)
        .err()
        .expect("secret-like principal must be rejected");
    assert!(error.contains("invalid principal"));

    let config = GovernanceConfig::new(ActorId::new("agent").unwrap(), 1).with_max_in_flight(0);
    assert!(Adapter::with_config(build_gateway(42, 0).expect("world"), config).is_err());

    let config = GovernanceConfig::new(ActorId::new("agent").unwrap(), 1)
        .with_rate_limit(0, Duration::from_secs(1));
    assert!(Adapter::with_config(build_gateway(42, 0).expect("world"), config).is_err());
}
