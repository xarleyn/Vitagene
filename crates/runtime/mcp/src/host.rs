//! Read-only gateway client over an in-process `SimHost`.
//!
//! Every request constructed here is a read-only query: v1 `SimQueryV1`
//! queries or v2.1 `SimV2QueryPayloadV1` queries. Commands are never
//! constructed by this crate. Gateway calls run through a bounded worker
//! executor so timeouts cannot accumulate detached threads.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use vitagene_protocol::sim::{
    CapabilitiesV1, CellBoundsV1, CellDetailsV1, CellPageResultV1, DisassembleGenomeQueryV1,
    DisassemblyResultV1, GenomeRefV1, GenomeResultV1, GetCellQueryV1, GetCellsQueryV1,
    GetGenomeQueryV1, GetWorldSummaryQueryV1, PageRequestV1, SimErrorV1, SimEventV1, SimQueryV1,
    SimReplyBodyV1, SimReplyResultV1, SimReplyV1, SimRequestV1, SnapshotRefV1, WorldSummaryV1,
};
use vitagene_protocol::sim::{
    CheckpointListV1, CheckpointSummaryV1, ControlStateV1, ForkCommandV1, ForkResultV1,
    GetCheckpointQueryV1, GetCheckpointsQueryV1, GetJobQueryV1, JobId, JobStatusV1,
    RestoreCommandV1, RestoreResultV1, SaveCommandV1, SetSpeedCommandV1, SimCommandV1,
    SpeedResultV1, StepCommandV1, StepResultV1,
};
use vitagene_protocol::sim_v2::{
    ActorId, SimV2Reply, SimV2ReplyBodyV1, SimV2ReplyResultV1, SimV2Request, SimV2RequestPayloadV1,
};
use vitagene_protocol::sim_v2_queries::{
    AnalyticsViewV1, BranchesViewV1, CellVmViewV1, FieldTilesResultV1, GetAnalyticsQueryV1,
    GetBranchesQueryV1, GetCellVmQueryV1, GetFieldQueryV1, GetLineageQueryV1, GetMilestonesQueryV1,
    GetOrganismQueryV1, GetTraceV2QueryV1, LineageViewV1, MilestonesResultV1, OrganismViewV1,
    SIM_V2_QUERY_PROTOCOL_MAJOR, SIM_V2_QUERY_PROTOCOL_MINOR, SimV2QueryPayloadV1, SimV2QueryReply,
    SimV2QueryReplyBodyV1, SimV2QueryRequest, SimV2QueryResultV1, TracePageV2,
};
use vitagene_protocol::{BranchId, CheckpointId, CheckpointReason, Digest, WorldId};
use vitagene_scheduler::{CancelToken, SimHost};

use crate::error::AdapterError;
use crate::limits::{LaunchInfo, MAX_GATEWAY_IN_FLIGHT, REQUEST_TIMEOUT};

/// Fixed gateway session ID used by the adapter's internal read-only requests.
/// Requests are serialized per adapter, so a deterministic session ID plus a
/// monotonically increasing request ID keeps `request_id` unique.
pub const GATEWAY_SESSION_ID: u128 = 1;

/// Result of the discovery query used to bind subsequent queries to the
/// current committed snapshot.
#[derive(Debug, Clone)]
pub struct ObservedSnapshot {
    pub snapshot: SnapshotRefV1,
    pub capabilities: CapabilitiesV1,
}

static NEXT_EXECUTOR_WORKER: AtomicU64 = AtomicU64::new(1);

/// Bounded worker executor for blocking host requests.
///
/// At most `max_in_flight` worker threads exist at once. A timed-out job keeps
/// its slot and thread until the host returns (cancelling the wait only), so
/// callers see `Timeout` and subsequent calls fail fast with `Busy` instead of
/// spawning unbounded detached threads.
pub(crate) struct BoundedExecutor {
    timeout: Duration,
    max_in_flight: usize,
    in_flight: Arc<AtomicUsize>,
    active_workers: Arc<AtomicUsize>,
}

struct WorkerCleanup {
    in_flight: Arc<AtomicUsize>,
    active_workers: Arc<AtomicUsize>,
}

impl Drop for WorkerCleanup {
    fn drop(&mut self) {
        self.active_workers.fetch_sub(1, Ordering::AcqRel);
        self.in_flight.fetch_sub(1, Ordering::AcqRel);
    }
}

impl BoundedExecutor {
    pub(crate) fn new(timeout: Duration, max_in_flight: usize) -> Self {
        Self {
            timeout,
            max_in_flight: max_in_flight.max(1),
            in_flight: Arc::new(AtomicUsize::new(0)),
            active_workers: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub(crate) fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::Acquire)
    }

    fn try_acquire(&self) -> bool {
        let mut current = self.in_flight.load(Ordering::Acquire);
        loop {
            if current >= self.max_in_flight {
                return false;
            }
            match self.in_flight.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(observed) => current = observed,
            }
        }
    }

    pub(crate) fn run<F, T>(&self, job: F) -> Result<T, AdapterError>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        if !self.try_acquire() {
            return Err(AdapterError::busy(format!(
                "gateway worker pool is at its in-flight limit ({})",
                self.max_in_flight
            ))
            .with_hint("Retry after an in-flight query completes or times out."));
        }
        self.active_workers.fetch_add(1, Ordering::AcqRel);
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let cleanup = WorkerCleanup {
            in_flight: Arc::clone(&self.in_flight),
            active_workers: Arc::clone(&self.active_workers),
        };
        let worker_id = NEXT_EXECUTOR_WORKER.fetch_add(1, Ordering::Relaxed);
        let spawned = thread::Builder::new()
            .name(format!("vitagene-mcp-query-{worker_id}"))
            .spawn(move || {
                let _cleanup = cleanup;
                let result = job();
                let _ = reply_tx.send(result);
            });
        let handle = spawned.map_err(|error| {
            AdapterError::internal(format!("failed to spawn query worker: {error}"))
        })?;

        match reply_rx.recv_timeout(self.timeout) {
            Ok(result) => {
                // Release the slot before a follow-up snapshot check, even
                // when the caller configured a single worker.
                let _ = handle.join();
                Ok(result)
            }
            Err(RecvTimeoutError::Timeout) => Err(AdapterError::timeout(format!(
                "Simulation Gateway did not reply within {} ms; the bounded worker slot remains reserved until the host replies",
                self.timeout.as_millis()
            ))
            .with_hint("Treat the request as cancelled by the client; retry only after the host is responsive.")),
            Err(RecvTimeoutError::Disconnected) => {
                Err(AdapterError::internal("query worker disconnected"))
            }
        }
    }

    /// Runs a cooperative cancellable job with a hard per-call timeout.
    ///
    /// On timeout the shared cancellation token is signalled and the worker
    /// thread is joined/reaped before returning `Timeout`, so the bounded slot
    /// is released immediately and the next request is served. Callers must
    /// provide a job that observes the token at a safe boundary (the in-process
    /// host does so for queries and Step).
    pub(crate) fn run_cancellable<F, T>(&self, job: F) -> Result<T, AdapterError>
    where
        F: FnOnce(CancelToken) -> T + Send + 'static,
        T: Send + 'static,
    {
        if !self.try_acquire() {
            return Err(AdapterError::busy(format!(
                "gateway worker pool is at its in-flight limit ({})",
                self.max_in_flight
            ))
            .with_hint("Retry after an in-flight query completes or times out."));
        }
        self.active_workers.fetch_add(1, Ordering::AcqRel);
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let cleanup = WorkerCleanup {
            in_flight: Arc::clone(&self.in_flight),
            active_workers: Arc::clone(&self.active_workers),
        };
        let cancel = CancelToken::new();
        let worker_cancel = cancel.clone();
        let worker_id = NEXT_EXECUTOR_WORKER.fetch_add(1, Ordering::Relaxed);
        let spawned = thread::Builder::new()
            .name(format!("vitagene-mcp-query-{worker_id}"))
            .spawn(move || {
                let _cleanup = cleanup;
                let result = job(worker_cancel);
                let _ = reply_tx.send(result);
            });
        let handle = match spawned {
            Ok(handle) => handle,
            Err(error) => {
                // `cleanup` was moved into the closure and is dropped by the
                // failed spawn, releasing both counters exactly once.
                return Err(AdapterError::internal(format!(
                    "failed to spawn query worker: {error}"
                )));
            }
        };

        match reply_rx.recv_timeout(self.timeout) {
            Ok(result) => {
                let _ = handle.join();
                Ok(result)
            }
            Err(RecvTimeoutError::Timeout) => {
                cancel.cancel();
                // Reap the cooperative worker before returning so both the
                // thread and its bounded pool slot are released; the next
                // request is then served instead of failing fast with Busy.
                let _ = handle.join();
                Err(AdapterError::timeout(format!(
                    "Simulation Gateway did not reply within {} ms; request cancelled and reaped",
                    self.timeout.as_millis()
                ))
                .with_hint("Retry the read-only query; the cancelled worker slot was released."))
            }
            Err(RecvTimeoutError::Disconnected) => {
                let _ = handle.join();
                Err(AdapterError::internal("query worker disconnected"))
            }
        }
    }
}

/// Thread-safe read-only client around `SimHost`.
pub struct WorldGateway {
    host: Arc<SimHost>,
    session_id: u128,
    pub(crate) tap: Option<Arc<crate::desktop::EventTap>>,
    launch: LaunchInfo,
    next_request_id: Mutex<u128>,
    executor: BoundedExecutor,
    request_count: AtomicU64,
    tick_hint: Mutex<u64>,
}

impl WorldGateway {
    /// Wraps an in-process host together with its launch configuration summary.
    pub fn new(host: SimHost, launch: LaunchInfo) -> Self {
        Self::shared(Arc::new(host), launch, GATEWAY_SESSION_ID)
    }

    pub(crate) fn shared(host: Arc<SimHost>, launch: LaunchInfo, session_id: u128) -> Self {
        let tick_hint = launch.pre_run_ticks;
        Self {
            host,
            session_id,
            tap: None,
            launch,
            next_request_id: Mutex::new(1),
            executor: BoundedExecutor::new(REQUEST_TIMEOUT, MAX_GATEWAY_IN_FLIGHT),
            request_count: AtomicU64::new(0),
            tick_hint: Mutex::new(tick_hint),
        }
    }

    /// Overrides the gateway timeout and bounded worker pool size (used by
    /// tests and by explicit adapter configurations).
    pub fn with_limits(mut self, timeout: Duration, max_in_flight: usize) -> Self {
        self.executor = BoundedExecutor::new(timeout, max_in_flight);
        self
    }

    /// Updates the per-call timeout and bounded worker pool size in place.
    /// Any previous timed-out workers were already cancelled and reaped.
    pub fn set_limits(&mut self, timeout: Duration, max_in_flight: usize) {
        self.executor = BoundedExecutor::new(timeout, max_in_flight);
    }

    pub fn launch(&self) -> &LaunchInfo {
        &self.launch
    }

    pub fn world_id(&self) -> WorldId {
        self.host.world_id()
    }

    pub fn world_id_hex(&self) -> String {
        self.host.world_id().to_hex()
    }

    pub fn branch_id(&self) -> BranchId {
        self.host.branch_id()
    }

    pub fn world_epoch(&self) -> u64 {
        self.host.world_epoch()
    }

    /// Monotonic counter of gateway request attempts (including discovery
    /// queries). Useful to verify that policy/quota denials happen before any
    /// host call.
    pub fn request_count(&self) -> u64 {
        self.request_count.load(Ordering::Acquire)
    }

    /// In-flight worker slots currently occupied (including timed-out workers
    /// still waiting for the host reply).
    pub fn gateway_in_flight(&self) -> usize {
        self.executor.in_flight()
    }

    /// Best-effort current tick hint for pre-gateway sidecar policy checks.
    /// The adapter never advances the paused world, so the launch pre-run tick
    /// is exact; successful snapshot observations update it defensively.
    pub fn tick_hint(&self) -> u64 {
        *self
            .tick_hint
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn set_tick_hint(&self, tick: u64) {
        *self
            .tick_hint
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = tick;
    }

    fn next_request_id(&self) -> u128 {
        let mut guard = self
            .next_request_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let id = *guard;
        *guard = guard.wrapping_add(1);
        if *guard == 0 {
            *guard = 1;
        }
        id
    }

    fn request_with_timeout(&self, request: SimRequestV1) -> Result<SimReplyV1, AdapterError> {
        self.request_count.fetch_add(1, Ordering::AcqRel);
        let host = Arc::clone(&self.host);
        let outcome = self
            .executor
            .run_cancellable(move |cancel| host.request_cancellable(request, cancel))?;
        outcome.map_err(AdapterError::from_sim_error)
    }

    fn send_query_reply(
        &self,
        query: SimQueryV1,
        envelope_revision: u64,
    ) -> Result<SimReplyV1, AdapterError> {
        let request = SimRequestV1::query(
            self.next_request_id(),
            self.session_id,
            self.host.world_id(),
            self.host.branch_id(),
            self.host.world_epoch(),
            envelope_revision,
            query,
        );
        let reply = self.request_with_timeout(request)?;
        match &reply.body {
            SimReplyBodyV1::Result(_) => Ok(reply),
            SimReplyBodyV1::Error(error) => Err(AdapterError::from_sim_error(error.clone())),
            SimReplyBodyV1::Empty => Err(AdapterError::internal(
                "gateway returned an empty reply for a read-only query",
            )),
        }
    }

    fn send_query(
        &self,
        query: SimQueryV1,
        envelope_revision: u64,
    ) -> Result<SimReplyResultV1, AdapterError> {
        match self.send_query_reply(query, envelope_revision)?.body {
            SimReplyBodyV1::Result(result) => Ok(result),
            SimReplyBodyV1::Error(error) => Err(AdapterError::from_sim_error(error)),
            SimReplyBodyV1::Empty => Err(AdapterError::internal(
                "gateway returned an empty reply for a read-only query",
            )),
        }
    }

    /// Reads current gateway capabilities and derives the committed snapshot
    /// binding from the reply envelope (which carries `revision` and the tick
    /// at which the query was accepted).
    pub fn observe_snapshot(&self) -> Result<ObservedSnapshot, AdapterError> {
        let reply = self.send_query_reply(SimQueryV1::GetCapabilities, 0)?;
        let Some(tick) = reply.accepted_at_tick else {
            return Err(AdapterError::internal(
                "GetCapabilities reply is missing accepted_at_tick",
            ));
        };
        let snapshot = SnapshotRefV1 {
            world_epoch: reply.world_epoch,
            branch_id: reply.branch_id,
            tick,
            revision: reply.revision,
            snapshot_token: None,
        };
        let SimReplyBodyV1::Result(result) = reply.body else {
            return Err(AdapterError::internal(
                "GetCapabilities reply does not carry a result",
            ));
        };
        let SimReplyResultV1::Capabilities(capabilities) = result else {
            return Err(AdapterError::internal(
                "GetCapabilities reply carried an unexpected result variant",
            ));
        };
        self.set_tick_hint(tick);
        Ok(ObservedSnapshot {
            snapshot,
            capabilities,
        })
    }

    /// Two gateway queries can straddle a running desktop tick. Only repeat
    /// the unpinned observation, never a command or a caller-pinned read.
    pub(crate) fn latest_summary(
        &self,
    ) -> Result<(ObservedSnapshot, WorldSummaryV1), AdapterError> {
        let mut retries = if self.tap.is_some() { 3 } else { 0 };
        loop {
            let observed = self.observe_snapshot()?;
            match self.get_world_summary(&observed) {
                Err(error)
                    if retries > 0 && error.code == crate::error::ErrorCode::StaleSnapshot =>
                {
                    retries -= 1;
                }
                result => return result.map(|summary| (observed, summary)),
            }
        }
    }

    pub fn get_world_summary(
        &self,
        observed: &ObservedSnapshot,
    ) -> Result<WorldSummaryV1, AdapterError> {
        let result = self.send_query(
            SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
                snapshot: observed.snapshot.clone(),
            }),
            observed.snapshot.revision,
        )?;
        match result {
            SimReplyResultV1::WorldSummary(summary) => Ok(summary),
            _ => Err(AdapterError::internal(
                "GetWorldSummary reply carried an unexpected result variant",
            )),
        }
    }

    pub fn get_cell(
        &self,
        observed: &ObservedSnapshot,
        cell_id: u64,
    ) -> Result<CellDetailsV1, AdapterError> {
        let result = self.send_query(
            SimQueryV1::GetCell(GetCellQueryV1 {
                snapshot: observed.snapshot.clone(),
                cell_id,
            }),
            observed.snapshot.revision,
        )?;
        match result {
            SimReplyResultV1::Cell(cell) => Ok(cell),
            _ => Err(AdapterError::internal(
                "GetCell reply carried an unexpected result variant",
            )),
        }
    }

    pub fn get_cells(
        &self,
        observed: &ObservedSnapshot,
        bounds: Option<CellBoundsV1>,
        page: PageRequestV1,
    ) -> Result<CellPageResultV1, AdapterError> {
        let result = self.send_query(
            SimQueryV1::GetCells(GetCellsQueryV1 {
                snapshot: observed.snapshot.clone(),
                bounds,
                page,
            }),
            observed.snapshot.revision,
        )?;
        match result {
            SimReplyResultV1::Cells(page) => Ok(page),
            _ => Err(AdapterError::internal(
                "GetCells reply carried an unexpected result variant",
            )),
        }
    }

    pub fn get_genome(
        &self,
        observed: &ObservedSnapshot,
        genome: GenomeRefV1,
    ) -> Result<GenomeResultV1, AdapterError> {
        let result = self.send_query(
            SimQueryV1::GetGenome(GetGenomeQueryV1 { genome }),
            observed.snapshot.revision,
        )?;
        match result {
            SimReplyResultV1::Genome(genome) => Ok(genome),
            _ => Err(AdapterError::internal(
                "GetGenome reply carried an unexpected result variant",
            )),
        }
    }

    pub fn disassemble_genome(
        &self,
        observed: &ObservedSnapshot,
        genome: GenomeRefV1,
    ) -> Result<DisassemblyResultV1, AdapterError> {
        let result = self.send_query(
            SimQueryV1::DisassembleGenome(DisassembleGenomeQueryV1 { genome }),
            observed.snapshot.revision,
        )?;
        match result {
            SimReplyResultV1::Disassembly(disassembly) => Ok(disassembly),
            _ => Err(AdapterError::internal(
                "DisassembleGenome reply carried an unexpected result variant",
            )),
        }
    }

    /// Sends one v2.1 read-only query built from the observed committed
    /// snapshot and returns the typed result.
    fn send_v2_query(
        &self,
        observed: &ObservedSnapshot,
        payload: SimV2QueryPayloadV1,
    ) -> Result<SimV2QueryResultV1, AdapterError> {
        let query_id = payload.query_id();
        let request = SimV2QueryRequest {
            protocol_major: SIM_V2_QUERY_PROTOCOL_MAJOR,
            protocol_minor: SIM_V2_QUERY_PROTOCOL_MINOR,
            request_id: self.next_request_id(),
            session_id: self.session_id,
            world_id: self.host.world_id(),
            branch_id: observed.snapshot.branch_id,
            world_epoch: observed.snapshot.world_epoch,
            revision: observed.snapshot.revision,
            payload,
        };
        request.validate().map_err(|error| {
            AdapterError::invalid_argument(format!("invalid v2 query request: {error}"))
        })?;
        self.request_count.fetch_add(1, Ordering::AcqRel);
        let host = Arc::clone(&self.host);
        let outcome = self
            .executor
            .run_cancellable(move |cancel| host.request_v2_query_cancellable(request, cancel))?;
        let reply: SimV2QueryReply = outcome.map_err(AdapterError::from_sim_error)?;
        match reply.body {
            SimV2QueryReplyBodyV1::Result(result) => {
                if !result.is_compatible_with(query_id) {
                    return Err(AdapterError::internal(
                        "v2 query reply carried an incompatible result variant",
                    ));
                }
                Ok(result)
            }
            SimV2QueryReplyBodyV1::Error(error) => Err(AdapterError::from_sim_v2_error(error)),
            SimV2QueryReplyBodyV1::Empty => Err(AdapterError::internal(
                "gateway returned an empty reply for a read-only v2.1 query",
            )),
        }
    }

    fn unexpected_v2_result(query: &str) -> AdapterError {
        AdapterError::internal(format!(
            "{query} reply carried an unexpected result variant"
        ))
    }

    pub fn get_cell_vm(
        &self,
        observed: &ObservedSnapshot,
        query: GetCellVmQueryV1,
    ) -> Result<CellVmViewV1, AdapterError> {
        match self.send_v2_query(observed, SimV2QueryPayloadV1::GetCellVm(Box::new(query)))? {
            SimV2QueryResultV1::CellVm(view) => Ok(*view),
            _ => Err(Self::unexpected_v2_result("GetCellVm")),
        }
    }

    pub fn get_field(
        &self,
        observed: &ObservedSnapshot,
        query: GetFieldQueryV1,
    ) -> Result<FieldTilesResultV1, AdapterError> {
        match self.send_v2_query(observed, SimV2QueryPayloadV1::GetField(Box::new(query)))? {
            SimV2QueryResultV1::FieldTiles(view) => Ok(*view),
            _ => Err(Self::unexpected_v2_result("GetField")),
        }
    }

    pub fn get_organism(
        &self,
        observed: &ObservedSnapshot,
        query: GetOrganismQueryV1,
    ) -> Result<OrganismViewV1, AdapterError> {
        match self.send_v2_query(observed, SimV2QueryPayloadV1::GetOrganism(Box::new(query)))? {
            SimV2QueryResultV1::Organism(view) => Ok(*view),
            _ => Err(Self::unexpected_v2_result("GetOrganism")),
        }
    }

    pub fn get_lineage(
        &self,
        observed: &ObservedSnapshot,
        query: GetLineageQueryV1,
    ) -> Result<LineageViewV1, AdapterError> {
        match self.send_v2_query(observed, SimV2QueryPayloadV1::GetLineage(Box::new(query)))? {
            SimV2QueryResultV1::Lineage(view) => Ok(*view),
            _ => Err(Self::unexpected_v2_result("GetLineage")),
        }
    }

    pub fn get_analytics(
        &self,
        observed: &ObservedSnapshot,
        query: GetAnalyticsQueryV1,
    ) -> Result<AnalyticsViewV1, AdapterError> {
        match self.send_v2_query(observed, SimV2QueryPayloadV1::GetAnalytics(Box::new(query)))? {
            SimV2QueryResultV1::Analytics(view) => Ok(*view),
            _ => Err(Self::unexpected_v2_result("GetAnalytics")),
        }
    }

    pub fn get_milestones(
        &self,
        observed: &ObservedSnapshot,
        query: GetMilestonesQueryV1,
    ) -> Result<MilestonesResultV1, AdapterError> {
        match self.send_v2_query(
            observed,
            SimV2QueryPayloadV1::GetMilestones(Box::new(query)),
        )? {
            SimV2QueryResultV1::Milestones(view) => Ok(*view),
            _ => Err(Self::unexpected_v2_result("GetMilestones")),
        }
    }

    pub fn get_branches(
        &self,
        observed: &ObservedSnapshot,
        query: GetBranchesQueryV1,
    ) -> Result<BranchesViewV1, AdapterError> {
        match self.send_v2_query(observed, SimV2QueryPayloadV1::GetBranches(Box::new(query)))? {
            SimV2QueryResultV1::Branches(view) => Ok(*view),
            _ => Err(Self::unexpected_v2_result("GetBranches")),
        }
    }

    pub fn get_trace_v2(
        &self,
        observed: &ObservedSnapshot,
        query: GetTraceV2QueryV1,
    ) -> Result<TracePageV2, AdapterError> {
        match self.send_v2_query(observed, SimV2QueryPayloadV1::GetTraceV2(Box::new(query)))? {
            SimV2QueryResultV1::TraceV2(view) => Ok(*view),
            _ => Err(Self::unexpected_v2_result("GetTraceV2")),
        }
    }
}

impl WorldGateway {
    /// Drains buffered observational host events (session-scoped; consuming the
    /// queue never mutates the simulation, RNG, audit or state_hash).
    pub fn drain_events(&self) -> Vec<SimEventV1> {
        match &self.tap {
            Some(tap) => tap.drain(),
            None => self.host.drain_events(),
        }
    }

    /// Monotonic count of observational host events dropped since spawn
    /// (bounded buffer overflow or capture records that could not be mapped).
    pub fn lost_event_count(&self) -> u64 {
        self.host
            .lost_event_count()
            .saturating_add(self.tap.as_ref().map_or(0, |tap| tap.lost()))
    }

    /// Committed authoritative state hash (read-only v2 admin query).
    pub fn state_hash(&self) -> Result<Digest, AdapterError> {
        self.request_count.fetch_add(1, Ordering::AcqRel);
        let host = Arc::clone(&self.host);
        self.executor
            .run(move || host.state_hash())?
            .map_err(AdapterError::from_sim_error)
    }

    /// SimHost serializes reads and mutations on one thread, but the local
    /// hash API returns only a digest. Bracket the call with observations on
    /// this same gateway. Revisions advance on edits, epochs on restore/fork.
    pub(crate) fn state_hash_at(
        &self,
        observed: &ObservedSnapshot,
    ) -> Result<Digest, AdapterError> {
        let hash = self.state_hash()?;
        let current = self.observe_snapshot()?.snapshot;
        if current != observed.snapshot {
            return Err(AdapterError::stale_snapshot(
                "the committed snapshot changed while reading state_hash",
            )
            .with_hint("Re-read the current snapshot or pause the world before comparing hashes.")
            .with_snapshot(current));
        }
        Ok(hash)
    }

    /// Grants the local autonomy policy capabilities required by v2
    /// interventions. Called only when the operator opted into control mode.
    pub(crate) fn grant_intervention_capabilities(
        &self,
        actor: &ActorId,
        expires_at_tick: u64,
    ) -> Result<(), AdapterError> {
        for capability in ["intervention.propose", "intervention.execute"] {
            self.host
                .grant_capability_for_actor(actor.clone(), capability, expires_at_tick, None)
                .map_err(AdapterError::from_sim_error)?;
        }
        Ok(())
    }

    fn send_command_result(
        &self,
        observed: &ObservedSnapshot,
        command: SimCommandV1,
    ) -> Result<SimReplyResultV1, AdapterError> {
        if self
            .tap
            .as_ref()
            .is_some_and(|tap| !tap.accepts(&observed.snapshot))
        {
            return Err(AdapterError::stale_snapshot(
                "Read the current desktop world and branch before issuing commands.",
            ));
        }
        let request = SimRequestV1::command(
            self.next_request_id(),
            self.session_id,
            self.host.world_id(),
            observed.snapshot.branch_id,
            observed.snapshot.world_epoch,
            observed.snapshot.revision,
            command,
        );
        let reply = self.request_with_timeout(request)?;
        match reply.body {
            SimReplyBodyV1::Result(result) => Ok(result),
            SimReplyBodyV1::Error(error) => Err(AdapterError::from_sim_error(error)),
            SimReplyBodyV1::Empty => Err(AdapterError::internal(
                "gateway returned an empty reply for a command",
            )),
        }
    }

    pub fn play(&self, observed: &ObservedSnapshot) -> Result<ControlStateV1, AdapterError> {
        match self.send_command_result(observed, SimCommandV1::Play)? {
            SimReplyResultV1::Control(state) => {
                self.set_tick_hint(state.tick);
                Ok(state)
            }
            _ => Err(AdapterError::internal(
                "Play reply carried an unexpected result variant",
            )),
        }
    }

    pub fn pause(&self, observed: &ObservedSnapshot) -> Result<ControlStateV1, AdapterError> {
        match self.send_command_result(observed, SimCommandV1::Pause)? {
            SimReplyResultV1::Control(state) => {
                self.set_tick_hint(state.tick);
                Ok(state)
            }
            _ => Err(AdapterError::internal(
                "Pause reply carried an unexpected result variant",
            )),
        }
    }

    pub fn set_speed(
        &self,
        observed: &ObservedSnapshot,
        numerator: u32,
        denominator: u32,
    ) -> Result<SpeedResultV1, AdapterError> {
        let command = SimCommandV1::SetSpeed(SetSpeedCommandV1 {
            numerator,
            denominator,
        });
        match self.send_command_result(observed, command)? {
            SimReplyResultV1::Speed(result) => Ok(result),
            _ => Err(AdapterError::internal(
                "SetSpeed reply carried an unexpected result variant",
            )),
        }
    }

    pub fn step(
        &self,
        observed: &ObservedSnapshot,
        count: u32,
    ) -> Result<StepResultV1, AdapterError> {
        let command = SimCommandV1::Step(StepCommandV1 { count });
        match self.send_command_result(observed, command)? {
            SimReplyResultV1::Step(result) => {
                self.set_tick_hint(result.tick);
                Ok(result)
            }
            _ => Err(AdapterError::internal(
                "Step reply carried an unexpected result variant",
            )),
        }
    }

    pub fn save_checkpoint(
        &self,
        observed: &ObservedSnapshot,
        reason: CheckpointReason,
        label: Option<String>,
        pin: bool,
    ) -> Result<JobStatusV1, AdapterError> {
        let command = SimCommandV1::Save(SaveCommandV1 { reason, label, pin });
        match self.send_command_result(observed, command)? {
            SimReplyResultV1::Job(job) => Ok(job),
            _ => Err(AdapterError::internal(
                "Save reply carried an unexpected result variant",
            )),
        }
    }

    pub fn restore_checkpoint(
        &self,
        observed: &ObservedSnapshot,
        checkpoint_id: CheckpointId,
    ) -> Result<RestoreResultV1, AdapterError> {
        let command = SimCommandV1::Restore(RestoreCommandV1 { checkpoint_id });
        match self.send_command_result(observed, command)? {
            SimReplyResultV1::Restore(result) => {
                self.set_tick_hint(result.tick);
                Ok(result)
            }
            _ => Err(AdapterError::internal(
                "Restore reply carried an unexpected result variant",
            )),
        }
    }

    pub fn fork_branch(
        &self,
        observed: &ObservedSnapshot,
        checkpoint_id: CheckpointId,
        branch_name: String,
    ) -> Result<ForkResultV1, AdapterError> {
        let command = SimCommandV1::Fork(ForkCommandV1 {
            checkpoint_id,
            branch_name,
        });
        match self.send_command_result(observed, command)? {
            SimReplyResultV1::Fork(result) => {
                self.set_tick_hint(result.tick);
                Ok(result)
            }
            _ => Err(AdapterError::internal(
                "Fork reply carried an unexpected result variant",
            )),
        }
    }

    pub fn get_job(
        &self,
        observed: &ObservedSnapshot,
        job_id: JobId,
    ) -> Result<JobStatusV1, AdapterError> {
        let result = self.send_query(
            SimQueryV1::GetJob(GetJobQueryV1 { job_id }),
            observed.snapshot.revision,
        )?;
        match result {
            SimReplyResultV1::Job(job) => Ok(job),
            _ => Err(AdapterError::internal(
                "GetJob reply carried an unexpected result variant",
            )),
        }
    }

    pub fn get_checkpoints(
        &self,
        observed: &ObservedSnapshot,
        page: PageRequestV1,
    ) -> Result<CheckpointListV1, AdapterError> {
        let result = self.send_query(
            SimQueryV1::GetCheckpoints(GetCheckpointsQueryV1 {
                branch_id: observed.snapshot.branch_id,
                page,
            }),
            observed.snapshot.revision,
        )?;
        match result {
            SimReplyResultV1::Checkpoints(list) => Ok(list),
            _ => Err(AdapterError::internal(
                "GetCheckpoints reply carried an unexpected result variant",
            )),
        }
    }

    pub fn get_checkpoint(
        &self,
        observed: &ObservedSnapshot,
        checkpoint_id: CheckpointId,
    ) -> Result<CheckpointSummaryV1, AdapterError> {
        let result = self.send_query(
            SimQueryV1::GetCheckpoint(GetCheckpointQueryV1 { checkpoint_id }),
            observed.snapshot.revision,
        )?;
        match result {
            SimReplyResultV1::Checkpoint(summary) => Ok(*summary),
            _ => Err(AdapterError::internal(
                "GetCheckpoint reply carried an unexpected result variant",
            )),
        }
    }

    fn build_v2_request(
        &self,
        observed: &ObservedSnapshot,
        actor: &ActorId,
        payload: SimV2RequestPayloadV1,
    ) -> SimV2Request {
        SimV2Request {
            protocol_major: vitagene_protocol::sim_v2::SIM_V2_PROTOCOL_MAJOR,
            protocol_minor: vitagene_protocol::sim_v2::SIM_V2_PROTOCOL_MINOR,
            request_id: self.next_request_id(),
            session_id: self.session_id,
            claimed_actor: actor.clone(),
            skill: None,
            world_id: self.host.world_id(),
            branch_id: self.host.branch_id(),
            world_epoch: self.host.world_epoch(),
            revision: observed.snapshot.revision,
            payload,
        }
    }

    fn unwrap_v2_reply(reply: SimV2Reply) -> Result<SimV2ReplyResultV1, AdapterError> {
        match reply.body {
            SimV2ReplyBodyV1::Result(result) => Ok(result),
            SimV2ReplyBodyV1::Error(error) => Err(AdapterError::from_sim_v2_error(error)),
            SimV2ReplyBodyV1::Empty => Err(AdapterError::internal(
                "gateway returned an empty reply for a v2 request",
            )),
        }
    }

    /// Sends a v2 intervention proposal/approval/execute request through the
    /// ordinary untrusted wire path.
    pub fn request_v2_payload(
        &self,
        observed: &ObservedSnapshot,
        actor: &ActorId,
        payload: SimV2RequestPayloadV1,
    ) -> Result<SimV2ReplyResultV1, AdapterError> {
        let request = self.build_v2_request(observed, actor, payload);
        self.request_count.fetch_add(1, Ordering::AcqRel);
        let host = Arc::clone(&self.host);
        let outcome = self
            .executor
            .run_cancellable(move |cancel| host.request_v2_cancellable(request, cancel))?;
        let reply = outcome.map_err(AdapterError::from_sim_error)?;
        Self::unwrap_v2_reply(reply)
    }

    /// Sends an approval through the host's trusted-local-UI path. Only the
    /// MCP server's explicit local autonomy mode calls this for its own
    /// headless lab world.
    pub fn request_v2_trusted(
        &self,
        observed: &ObservedSnapshot,
        actor: &ActorId,
        payload: SimV2RequestPayloadV1,
    ) -> Result<SimV2ReplyResultV1, AdapterError> {
        let request = self.build_v2_request(observed, actor, payload);
        self.request_count.fetch_add(1, Ordering::AcqRel);
        let context = self.host.trusted_ui_context();
        let reply = self
            .host
            .request_v2_trusted_ui(&context, request)
            .map_err(AdapterError::from_sim_error)?;
        Self::unwrap_v2_reply(reply)
    }
}

/// Maps a transport-level `SimErrorV1` returned by `SimHost::request` into an
/// adapter error (kept for tests and future host adapters).
pub fn gateway_transport_error(error: SimErrorV1) -> AdapterError {
    AdapterError::from_sim_error(error)
}

#[cfg(test)]
#[path = "../tests/unit/host.rs"]
mod tests;
