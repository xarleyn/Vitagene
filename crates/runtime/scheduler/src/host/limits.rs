//! Explicit host/session resource limits, cooperative cancellation and
//! deterministic work budgets.
//!
//! These limits are local host policy (not part of the simulation state or
//! wire DTOs). Rejections return existing typed protocol error codes and never
//! mutate the world, RNG streams or repository.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use vitagene_protocol::sim::{SIM_MAX_STEP_COUNT, SimErrorCode, SimErrorV1};

use super::{protocol_error, truncate_utf8};

/// Default maximum number of concurrent trace subscriptions per host session.
pub const DEFAULT_MAX_TRACE_SUBSCRIPTIONS: usize = 8;
/// Default global cap on trace ring accounting bytes across all subscriptions.
///
/// Each subscription reserves `capacity` entries for both the v1 and v2.1
/// typed trace rings, accounting for their fixed inline size plus a per-entry
/// variable budget. Exceeding the cap rejects the subscription before any
/// ring allocation.
pub const DEFAULT_MAX_TRACE_RING_BYTES: u64 = 16 * 1024 * 1024;
/// Default maximum number of debugger breakpoints per host session.
pub const DEFAULT_MAX_BREAKPOINTS: usize = 256;
/// Default maximum number of queued host requests (bounded worker channel).
pub const DEFAULT_MAX_PENDING_REQUESTS: usize = 64;
/// Default maximum number of queued/pending checkpoint save jobs.
pub const DEFAULT_MAX_PENDING_JOBS: usize = 32;
/// Default host/session request rate limit (requests per window).
pub const DEFAULT_MAX_REQUESTS_PER_WINDOW: u32 = 2048;
/// Default host/session request rate limit window.
pub const DEFAULT_RATE_LIMIT_WINDOW_MS: u64 = 60_000;
/// Default deterministic Step tick budget per request.
///
/// A `Step` whose requested count exceeds this budget runs exactly the budget
/// ticks and returns `SimStatus::Cancelled` with `StepStopReasonV1::Cancelled`
/// and an honest `completed_count`. Deployments can configure any budget in
/// `1..=SIM_MAX_STEP_COUNT`; the wire limit `Step.count ≤ 1_000_000` is
/// unchanged.
pub const DEFAULT_STEP_TICK_BUDGET: u32 = 100_000;
/// Default deterministic work budget for one heavy read-only query.
pub const DEFAULT_QUERY_WORK_BUDGET: u64 = 1_000_000;
/// Snapshot work is unmetered by default. Estimates saturate at u64::MAX,
/// so even a growing lineage cannot exhaust the default budget.
pub const DEFAULT_SAVE_RESTORE_WORK_BUDGET: u64 = u64::MAX;

/// Host/session resource limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostLimits {
    /// Maximum concurrent trace subscriptions.
    pub max_trace_subscriptions: usize,
    /// Maximum accounted trace ring bytes across all subscriptions.
    pub max_trace_ring_bytes: u64,
    /// Maximum active debugger breakpoints.
    pub max_breakpoints: usize,
    /// Maximum queued host requests before the host returns `Busy`.
    pub max_pending_requests: usize,
    /// Maximum pending checkpoint save jobs before `Save` returns
    /// `QuotaExceeded`.
    pub max_pending_jobs: usize,
    /// Maximum requests accepted per rate-limit window.
    pub max_requests_per_window: u32,
    /// Rate-limit window duration.
    pub rate_limit_window: Duration,
    /// Deterministic maximum ticks executed by one `Step` request.
    pub step_tick_budget: u32,
    /// Deterministic work budget per heavy query.
    pub query_work_budget: u64,
    /// Optional deployment quota for Save/Restore/Fork and intervention
    /// checkpoints. u64::MAX disables it without relaxing format limits.
    pub save_restore_work_budget: u64,
}

impl Default for HostLimits {
    fn default() -> Self {
        Self {
            max_trace_subscriptions: DEFAULT_MAX_TRACE_SUBSCRIPTIONS,
            max_trace_ring_bytes: DEFAULT_MAX_TRACE_RING_BYTES,
            max_breakpoints: DEFAULT_MAX_BREAKPOINTS,
            max_pending_requests: DEFAULT_MAX_PENDING_REQUESTS,
            max_pending_jobs: DEFAULT_MAX_PENDING_JOBS,
            max_requests_per_window: DEFAULT_MAX_REQUESTS_PER_WINDOW,
            rate_limit_window: Duration::from_millis(DEFAULT_RATE_LIMIT_WINDOW_MS),
            step_tick_budget: DEFAULT_STEP_TICK_BUDGET,
            query_work_budget: DEFAULT_QUERY_WORK_BUDGET,
            save_restore_work_budget: DEFAULT_SAVE_RESTORE_WORK_BUDGET,
        }
    }
}

impl HostLimits {
    /// Validates every configured limit. Invalid configurations are rejected
    /// with `InvalidArgument` before a host worker is spawned.
    pub fn validate(&self) -> Result<(), SimErrorV1> {
        if self.max_trace_subscriptions == 0 {
            return Err(protocol_error(
                SimErrorCode::InvalidArgument,
                false,
                "max_trace_subscriptions must be greater than zero",
            ));
        }
        if self.max_trace_ring_bytes == 0 {
            return Err(protocol_error(
                SimErrorCode::InvalidArgument,
                false,
                "max_trace_ring_bytes must be greater than zero",
            ));
        }
        if self.max_breakpoints == 0 {
            return Err(protocol_error(
                SimErrorCode::InvalidArgument,
                false,
                "max_breakpoints must be greater than zero",
            ));
        }
        if self.max_pending_requests == 0 {
            return Err(protocol_error(
                SimErrorCode::InvalidArgument,
                false,
                "max_pending_requests must be greater than zero",
            ));
        }
        if self.max_pending_jobs == 0 {
            return Err(protocol_error(
                SimErrorCode::InvalidArgument,
                false,
                "max_pending_jobs must be greater than zero",
            ));
        }
        if self.max_requests_per_window == 0 {
            return Err(protocol_error(
                SimErrorCode::InvalidArgument,
                false,
                "max_requests_per_window must be greater than zero",
            ));
        }
        if self.rate_limit_window.is_zero() {
            return Err(protocol_error(
                SimErrorCode::InvalidArgument,
                false,
                "rate_limit_window must be greater than zero",
            ));
        }
        if !(1..=SIM_MAX_STEP_COUNT).contains(&self.step_tick_budget) {
            return Err(protocol_error(
                SimErrorCode::InvalidArgument,
                false,
                format!(
                    "step_tick_budget {} out of range 1..={SIM_MAX_STEP_COUNT}",
                    self.step_tick_budget
                ),
            ));
        }
        if self.query_work_budget == 0 {
            return Err(protocol_error(
                SimErrorCode::InvalidArgument,
                false,
                "query_work_budget must be greater than zero",
            ));
        }
        if self.save_restore_work_budget == 0 {
            return Err(protocol_error(
                SimErrorCode::InvalidArgument,
                false,
                "save_restore_work_budget must be greater than zero",
            ));
        }
        Ok(())
    }

    /// Deterministic accounted bytes reserved by one trace subscription.
    pub fn trace_ring_accounted_bytes(capacity: u32) -> u64 {
        // Fixed inline cost for both rings plus a conservative per-entry
        // budget covering the small delta vectors.
        const V1_ENTRY_ACCOUNTED: u64 = 160;
        const V2_ENTRY_ACCOUNTED: u64 = 224;
        (V1_ENTRY_ACCOUNTED + V2_ENTRY_ACCOUNTED).saturating_mul(u64::from(capacity))
    }
}

/// Cooperative cancellation token shared between a caller (e.g. the MCP
/// bounded executor on timeout) and a host request.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests cooperative cancellation. Idempotent and safe from any thread.
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Release);
    }

    /// Returns true once cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }
}

pub(super) fn cancelled_error() -> SimErrorV1 {
    protocol_error(
        SimErrorCode::Busy,
        true,
        truncate_utf8("request cancelled by caller", 256),
    )
}
