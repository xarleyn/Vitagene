//! Pre-gateway ingress limits and opt-in sidecar v2 policy/quota governance.
//!
//! The default adapter always enforces bounded tool-argument size, response
//! size, a bounded gateway worker executor, an in-memory request rate window
//! and an in-flight tool limit before any gateway call. When a
//! [`vitagene_persistence::Catalog`] is supplied (opt-in via
//! [`GovernanceConfig::with_sidecar`] or the CLI `--sidecar` flag), the
//! adapter additionally binds `(session, principal)` to:
//! - sidecar capability grants (`mcp.<tool>`, `mcp.read`, `*`), consumed
//!   atomically before the gateway is called;
//! - sidecar quota accounts for `request_count` (direct consume);
//! - atomic reserve/settle/release of `mcp_heavy_query_count` around heavy
//!   v2.1 queries.
//!
//! No prompts, tool arguments, model output or secrets are written to the
//! sidecar: only validated identifiers, fixed phase text, counters and ledger
//! rows produced by the sidecar quota API.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vitagene_persistence::catalog::Catalog;
use vitagene_persistence::{
    PersistenceError, SIDECAR_MAX_ID_TEXT_BYTES, SidecarContext, validate_metadata_text,
};
use vitagene_protocol::sim_v2::ActorId;

use crate::error::AdapterError;
use crate::host::WorldGateway;
use crate::limits::{
    DEFAULT_RATE_LIMIT_REQUESTS, DEFAULT_RATE_LIMIT_WINDOW_MS, MAX_GATEWAY_IN_FLIGHT,
    MAX_PRINCIPAL_BYTES,
};

/// Capability accepted for every read-only tool.
pub const CAP_MCP_READ: &str = "mcp.read";
/// Wildcard capability accepted by the sidecar policy check.
pub const CAP_WILDCARD: &str = "*";
/// Sidecar quota unit charged on every tool call attempt.
pub const QUOTA_UNIT_REQUEST_COUNT: &str = "request_count";
/// Sidecar quota unit reserved/settled/released around heavy v2.1 queries.
pub const QUOTA_UNIT_HEAVY_QUERY: &str = "mcp_heavy_query_count";
/// Sidecar ledger phase used by adapter query accounting.
pub const SIDECAR_PHASE_MCP_QUERY: &str = "mcp.query";
/// Heavy v2.1 query tools that reserve quota before hitting the gateway.
pub const HEAVY_QUERY_TOOLS: &[&str] = &[
    "get_cell_vm",
    "get_field",
    "get_organism",
    "get_lineage",
    "get_analytics",
    "get_milestones",
    "get_branches",
];

/// Per-adapter request rate policy (fixed window, monotonic clock).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitPolicy {
    pub max_requests: u32,
    pub window: Duration,
}

impl Default for RateLimitPolicy {
    fn default() -> Self {
        Self {
            max_requests: DEFAULT_RATE_LIMIT_REQUESTS,
            window: Duration::from_millis(DEFAULT_RATE_LIMIT_WINDOW_MS),
        }
    }
}

/// Opt-in governance configuration for an [`Adapter`](crate::Adapter).
#[derive(Clone)]
pub struct GovernanceConfig {
    pub session_id: u64,
    pub principal: ActorId,
    pub sidecar: Option<Arc<Catalog>>,
    pub rate_limit: RateLimitPolicy,
    pub max_in_flight: usize,
}

impl std::fmt::Debug for GovernanceConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GovernanceConfig")
            .field("session_id", &self.session_id)
            .field("principal", &self.principal.as_str())
            .field("sidecar_enabled", &self.sidecar.is_some())
            .field("rate_limit", &self.rate_limit)
            .field("max_in_flight", &self.max_in_flight)
            .finish()
    }
}

impl GovernanceConfig {
    /// Creates a config bound to `principal` and `session_id`; sidecar
    /// policy/quota enforcement stays disabled until [`Self::with_sidecar`].
    pub fn new(principal: ActorId, session_id: u64) -> Self {
        Self {
            session_id,
            principal,
            sidecar: None,
            rate_limit: RateLimitPolicy::default(),
            max_in_flight: MAX_GATEWAY_IN_FLIGHT,
        }
    }

    /// Enables opt-in sidecar v2 policy/quota enforcement using `catalog`.
    pub fn with_sidecar(mut self, catalog: Arc<Catalog>) -> Self {
        self.sidecar = Some(catalog);
        self
    }

    /// Overrides the in-memory rate limit.
    pub fn with_rate_limit(mut self, max_requests: u32, window: Duration) -> Self {
        self.rate_limit = RateLimitPolicy {
            max_requests,
            window,
        };
        self
    }

    /// Overrides the in-flight tool-call limit.
    pub fn with_max_in_flight(mut self, max_in_flight: usize) -> Self {
        self.max_in_flight = max_in_flight;
        self
    }

    pub(crate) fn actor_scope(&self) -> String {
        format!("actor:{}", self.principal.as_str())
    }

    pub(crate) fn session_scope(&self) -> String {
        format!("mcp-session:{}", self.session_id)
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.rate_limit.max_requests == 0 {
            return Err("rate limit max_requests must be greater than zero".to_owned());
        }
        if self.rate_limit.window.is_zero() {
            return Err("rate limit window must be greater than zero".to_owned());
        }
        if self.max_in_flight == 0 {
            return Err("max_in_flight must be greater than zero".to_owned());
        }
        if self.principal.as_str().len() > MAX_PRINCIPAL_BYTES {
            return Err(format!("principal exceeds {MAX_PRINCIPAL_BYTES} bytes"));
        }
        validate_metadata_text(
            self.principal.as_str(),
            "mcp.principal",
            MAX_PRINCIPAL_BYTES,
        )
        .map_err(|error| format!("invalid principal: {error}"))?;
        validate_metadata_text(
            &self.actor_scope(),
            "mcp.actor_scope",
            SIDECAR_MAX_ID_TEXT_BYTES,
        )
        .map_err(|error| format!("invalid principal scope: {error}"))?;
        validate_metadata_text(
            &self.session_scope(),
            "mcp.session_scope",
            SIDECAR_MAX_ID_TEXT_BYTES,
        )
        .map_err(|error| format!("invalid session scope: {error}"))?;
        Ok(())
    }
}

impl Default for GovernanceConfig {
    fn default() -> Self {
        let principal = ActorId::new("anonymous").expect("default principal is valid");
        Self::new(principal, 1)
    }
}

struct RateWindowState {
    window_start: Instant,
    count: u32,
}

struct InFlightGuard<'a> {
    counter: &'a AtomicUsize,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(crate) struct Governance {
    config: GovernanceConfig,
    in_flight: AtomicUsize,
    rate: Mutex<RateWindowState>,
    next_sequence: AtomicU64,
}

impl Governance {
    pub(crate) fn new(config: GovernanceConfig) -> Result<Self, String> {
        config.validate()?;
        Ok(Self {
            config,
            in_flight: AtomicUsize::new(0),
            rate: Mutex::new(RateWindowState {
                window_start: Instant::now(),
                count: 0,
            }),
            next_sequence: AtomicU64::new(1),
        })
    }

    pub(crate) fn config(&self) -> &GovernanceConfig {
        &self.config
    }

    /// Executes one tool dispatch behind pre-gateway ingress and optional
    /// sidecar governance.
    pub(crate) fn run<F>(
        &self,
        gateway: &WorldGateway,
        tool: &str,
        f: F,
    ) -> Result<Value, AdapterError>
    where
        F: FnOnce() -> Result<Value, AdapterError>,
    {
        self.check_rate()?;
        let _in_flight = self.acquire_in_flight()?;

        let Some(catalog) = self.config.sidecar.as_ref() else {
            return f();
        };

        let context = self.sidecar_context(gateway)?;
        self.authorize(catalog, &context, tool)?;

        let scopes = [self.config.actor_scope(), self.config.session_scope()];
        let heavy = HEAVY_QUERY_TOOLS.contains(&tool);

        if heavy {
            self.reserve_heavy(catalog, &scopes, &context)?;
        }
        if let Err(error) = self.consume_requests(catalog, &scopes, &context) {
            if heavy {
                let _ = self.release_heavy(catalog, &scopes, &context);
            }
            return Err(error);
        }

        let outcome = f();
        if heavy {
            match outcome {
                Ok(value) => {
                    self.settle_heavy(catalog, &scopes, &context)?;
                    Ok(value)
                }
                Err(error) => {
                    let release_result = self.release_heavy(catalog, &scopes, &context);
                    match release_result {
                        Ok(()) => Err(error),
                        Err(release_error) => Err(release_error),
                    }
                }
            }
        } else {
            outcome
        }
    }

    fn check_rate(&self) -> Result<(), AdapterError> {
        let policy = self.config.rate_limit;
        let now = Instant::now();
        let mut state = self
            .rate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if now.duration_since(state.window_start) >= policy.window {
            state.window_start = now;
            state.count = 0;
        }
        if state.count >= policy.max_requests {
            return Err(AdapterError::quota_exceeded(
                format!(
                    "request rate limit exceeded: max {} requests per {} ms",
                    policy.max_requests,
                    policy.window.as_millis()
                ),
                true,
            )
            .with_hint("Retry after the current rate-limit window elapses.")
            .with_extra(json!({
                "scope": "rate_limit",
                "limit": policy.max_requests,
                "window_ms": policy.window.as_millis() as u64,
            })));
        }
        state.count += 1;
        Ok(())
    }

    fn acquire_in_flight(&self) -> Result<InFlightGuard<'_>, AdapterError> {
        let limit = self.config.max_in_flight;
        let mut current = self.in_flight.load(Ordering::Acquire);
        loop {
            if current >= limit {
                return Err(AdapterError::busy(format!(
                    "in-flight limit reached ({limit} concurrent tool calls)"
                ))
                .with_hint("Retry after an in-flight call completes."));
            }
            match self.in_flight.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Ok(InFlightGuard {
                        counter: &self.in_flight,
                    });
                }
                Err(observed) => current = observed,
            }
        }
    }

    fn sidecar_context(&self, gateway: &WorldGateway) -> Result<SidecarContext, AdapterError> {
        let seq = self.next_sequence.fetch_add(1, Ordering::AcqRel);
        SidecarContext::new(
            gateway.world_id(),
            gateway.branch_id(),
            gateway.tick_hint(),
            SIDECAR_PHASE_MCP_QUERY,
            seq,
        )
        .map_err(|_| AdapterError::internal("failed to build sidecar query context"))
    }

    fn authorize(
        &self,
        catalog: &Catalog,
        context: &SidecarContext,
        tool: &str,
    ) -> Result<(), AdapterError> {
        let candidates = [
            format!("mcp.{tool}"),
            CAP_MCP_READ.to_owned(),
            CAP_WILDCARD.to_owned(),
        ];
        let mut last_error = None;
        for capability in &candidates {
            let found = match catalog.find_policy_grant_at(
                context.world_id,
                context.branch_id,
                &self.config.principal,
                capability,
                context.tick,
            ) {
                Ok(found) => found,
                Err(error) => {
                    last_error = Some(error);
                    continue;
                }
            };
            let Some(grant) = found else {
                continue;
            };
            match catalog.consume_policy_grant_at(
                &grant.grant.grant_id,
                context.world_id,
                context.branch_id,
                &self.config.principal,
                capability,
                context.tick,
            ) {
                Ok(_) => return Ok(()),
                Err(error) => {
                    return Err(policy_error(
                        error,
                        &self.config.principal,
                        tool,
                        &candidates,
                    ));
                }
            }
        }
        if let Some(error) = last_error {
            return Err(policy_error(
                error,
                &self.config.principal,
                tool,
                &candidates,
            ));
        }
        Err(AdapterError::policy_denied(format!(
            "no active capability grant for tool `{tool}` and principal `{}`",
            self.config.principal.as_str()
        ))
        .with_hint(
            "Grant `mcp.<tool>` or `mcp.read` (or `*`) to this principal in the local sidecar catalog.",
        )
        .with_extra(json!({
            "tool": tool,
            "principal": self.config.principal.as_str(),
            "required_capabilities": candidates,
        })))
    }

    fn reserve_heavy(
        &self,
        catalog: &Catalog,
        scopes: &[String],
        context: &SidecarContext,
    ) -> Result<(), AdapterError> {
        let mut reserved: Vec<&str> = Vec::new();
        for scope in scopes {
            match catalog.reserve_quota(scope, QUOTA_UNIT_HEAVY_QUERY, 1, context, None) {
                Ok(_) => reserved.push(scope.as_str()),
                Err(error) => {
                    for prior in reserved {
                        let _ = catalog.release_reserved_quota(
                            prior,
                            QUOTA_UNIT_HEAVY_QUERY,
                            1,
                            context,
                            None,
                        );
                    }
                    return Err(quota_error(error, scope, QUOTA_UNIT_HEAVY_QUERY));
                }
            }
        }
        Ok(())
    }

    fn consume_requests(
        &self,
        catalog: &Catalog,
        scopes: &[String],
        context: &SidecarContext,
    ) -> Result<(), AdapterError> {
        let mut consumed: Vec<&str> = Vec::new();
        for scope in scopes {
            match catalog.consume_quota(scope, QUOTA_UNIT_REQUEST_COUNT, 1, context, None) {
                Ok(_) => consumed.push(scope.as_str()),
                Err(error) => {
                    for prior in consumed {
                        let _ = catalog.adjust_consumed_quota(
                            prior,
                            QUOTA_UNIT_REQUEST_COUNT,
                            -1,
                            context,
                            None,
                        );
                    }
                    return Err(quota_error(error, scope, QUOTA_UNIT_REQUEST_COUNT));
                }
            }
        }
        Ok(())
    }

    fn settle_heavy(
        &self,
        catalog: &Catalog,
        scopes: &[String],
        context: &SidecarContext,
    ) -> Result<(), AdapterError> {
        for scope in scopes {
            catalog
                .consume_reserved_quota(scope, QUOTA_UNIT_HEAVY_QUERY, 1, context, None)
                .map_err(|error| quota_error(error, scope, QUOTA_UNIT_HEAVY_QUERY))?;
        }
        Ok(())
    }

    fn release_heavy(
        &self,
        catalog: &Catalog,
        scopes: &[String],
        context: &SidecarContext,
    ) -> Result<(), AdapterError> {
        for scope in scopes {
            catalog
                .release_reserved_quota(scope, QUOTA_UNIT_HEAVY_QUERY, 1, context, None)
                .map_err(|error| quota_error(error, scope, QUOTA_UNIT_HEAVY_QUERY))?;
        }
        Ok(())
    }

    /// Honest local governance status reported by `get_capabilities` and the
    /// limitations resource. Contains no paths, secrets, prompts or online
    /// service claims.
    pub(crate) fn status_json(&self, gateway: &WorldGateway) -> Value {
        let sidecar_enabled = self.config.sidecar.is_some();
        let quota_accounts = match self.config.sidecar.as_ref() {
            Some(catalog) => {
                let mut accounts = Vec::new();
                let mut failed = false;
                let scopes = [self.config.actor_scope(), self.config.session_scope()];
                let units = [QUOTA_UNIT_REQUEST_COUNT, QUOTA_UNIT_HEAVY_QUERY];
                for scope in &scopes {
                    for unit in units {
                        match catalog.get_quota_account(scope, unit) {
                            Ok(account) => accounts.push(json!({
                                "scope": scope,
                                "unit": unit,
                                "consumed": account.consumed,
                                "reserved": account.reserved,
                                "soft_limit": account.soft_limit,
                                "hard_limit": account.hard_limit,
                                "soft_limit_exceeded": account.soft_limit_exceeded(),
                            })),
                            Err(_) => failed = true,
                        }
                    }
                }
                if failed {
                    json!({"available": false, "reason": "sidecar quota account read failed"})
                } else {
                    json!({"available": true, "accounts": accounts})
                }
            }
            None => Value::Null,
        };

        json!({
            "mode": if sidecar_enabled { "sidecar_v2" } else { "in_memory_ingress_only" },
            "transport": "stdio_local_in_process",
            "network_service": false,
            "session_id": self.config.session_id,
            "principal": self.config.principal.as_str(),
            "policy_sidecar_enabled": sidecar_enabled,
            "quota_sidecar_enabled": sidecar_enabled,
            "required_capabilities": ["mcp.<tool>", CAP_MCP_READ, CAP_WILDCARD],
            "rate_limit": {
                "max_requests": self.config.rate_limit.max_requests,
                "window_ms": self.config.rate_limit.window.as_millis() as u64,
            },
            "max_in_flight": self.config.max_in_flight,
            "in_flight_current": self.in_flight.load(Ordering::Acquire),
            "gateway_in_flight_current": gateway.gateway_in_flight(),
            "gateway_max_in_flight": crate::limits::MAX_GATEWAY_IN_FLIGHT,
            "quota_scopes": if sidecar_enabled {
                json!({
                    "actor": self.config.actor_scope(),
                    "session": self.config.session_scope(),
                })
            } else {
                Value::Null
            },
            "quota_units": {
                "request_count": QUOTA_UNIT_REQUEST_COUNT,
                "heavy_query_count": QUOTA_UNIT_HEAVY_QUERY,
            },
            "heavy_query_tools": HEAVY_QUERY_TOOLS,
            "sidecar_quota_accounts": quota_accounts,
            "note": "Local in-process paused SimHost; sidecar policy/quota is local SQLite metadata, not a network or online service. No prompts or secrets are stored.",
        })
    }
}

fn safe_error_kind(error: &PersistenceError) -> &'static str {
    match error {
        PersistenceError::SidecarQuotaExceeded { .. } => "quota_exceeded",
        PersistenceError::SidecarNotFound { .. } => "not_found",
        PersistenceError::SidecarConflict { .. } => "conflict",
        PersistenceError::SidecarExpired { .. } => "expired",
        PersistenceError::SidecarRevoked { .. } => "revoked",
        PersistenceError::SidecarSensitiveMaterial { .. } => "sensitive_material",
        PersistenceError::InvalidRequest(_) => "invalid_request",
        PersistenceError::InvalidCatalogData(_) => "invalid_catalog_data",
        PersistenceError::LockPoisoned => "lock_poisoned",
        _ => "persistence_error",
    }
}

fn policy_error(
    error: PersistenceError,
    principal: &ActorId,
    tool: &str,
    candidates: &[String],
) -> AdapterError {
    let detail = match &error {
        PersistenceError::SidecarConflict { reason, .. } => format!(
            "capability policy denied tool `{tool}` for principal `{}`: {reason}",
            principal.as_str()
        ),
        PersistenceError::SidecarExpired { .. } => format!(
            "capability policy denied tool `{tool}` for principal `{}`: grant expired",
            principal.as_str()
        ),
        PersistenceError::SidecarRevoked { .. } => format!(
            "capability policy denied tool `{tool}` for principal `{}`: grant revoked",
            principal.as_str()
        ),
        PersistenceError::SidecarNotFound { .. } => format!(
            "capability policy denied tool `{tool}` for principal `{}`: grant unavailable",
            principal.as_str()
        ),
        PersistenceError::SidecarSensitiveMaterial { field, .. } => {
            format!("capability policy metadata rejected for field {field}")
        }
        _ => format!(
            "capability policy check failed for tool `{tool}`: {}",
            safe_error_kind(&error)
        ),
    };
    AdapterError::policy_denied(detail)
        .with_hint(
            "Grant `mcp.<tool>` or `mcp.read` (or `*`) to this principal in the local sidecar catalog.",
        )
        .with_extra(json!({
            "tool": tool,
            "principal": principal.as_str(),
            "required_capabilities": candidates,
            "sidecar_error": safe_error_kind(&error),
        }))
}

fn quota_error(error: PersistenceError, scope: &str, unit: &str) -> AdapterError {
    match error {
        PersistenceError::SidecarQuotaExceeded {
            scope: denied_scope,
            unit: denied_unit,
            required,
            limit,
        } => AdapterError::quota_exceeded(
            format!(
                "sidecar quota exceeded for {denied_scope}/{denied_unit}: required {required}, limit {limit}"
            ),
            false,
        )
        .with_hint("Raise the sidecar quota limit locally or wait for quota to be adjusted.")
        .with_extra(json!({
            "scope": denied_scope,
            "unit": denied_unit,
            "required": required,
            "limit": limit,
        })),
        other => AdapterError::internal(format!(
            "sidecar quota operation failed for {scope}/{unit}: {}",
            safe_error_kind(&other)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::build_gateway;
    use std::sync::mpsc;

    #[test]
    fn in_flight_limit_denies_before_dispatch_and_releases_guard() {
        let config = GovernanceConfig::new(ActorId::new("agent-inflight").unwrap(), 7)
            .with_max_in_flight(1)
            .with_rate_limit(100, Duration::from_secs(60));
        let governance = Arc::new(Governance::new(config).unwrap());
        let gateway = Arc::new(build_gateway(42, 0).unwrap());
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Arc::new(Mutex::new(release_rx));

        let worker_governance = Arc::clone(&governance);
        let worker_gateway = Arc::clone(&gateway);
        let entered_tx_clone = entered_tx.clone();
        let release_rx_clone = Arc::clone(&release_rx);
        let worker = std::thread::spawn(move || {
            worker_governance.run(&worker_gateway, "get_world_summary", move || {
                let _ = entered_tx_clone.send(());
                let guard = release_rx_clone.lock().unwrap();
                let _ = guard.recv();
                Ok(json!({"ok": true}))
            })
        });
        entered_rx.recv().unwrap();

        let mut dispatched = false;
        let error = governance
            .run(&gateway, "get_world_summary", || {
                dispatched = true;
                Ok(json!({"ok": true}))
            })
            .expect_err("second concurrent call must be rejected");
        assert!(!dispatched, "denied call must not dispatch");
        assert_eq!(error.code, crate::error::ErrorCode::Busy);
        assert!(error.retryable);
        assert_eq!(gateway.request_count(), 0);

        release_tx.send(()).unwrap();
        worker.join().unwrap().expect("first call succeeds");
        // Guard is released after the first call completes.
        governance
            .run(&gateway, "get_world_summary", || Ok(json!({"ok": true})))
            .expect("slot reusable");
    }
}
