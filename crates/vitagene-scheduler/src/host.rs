//! Simulation Gateway v1 host adapter over the deterministic scheduler.
//!
//! [`SimHost`] owns one [`Simulation`] on a dedicated worker thread and speaks
//! the protocol-typed `vitagene-protocol` v1 command/query/frame surface:
//! [`SimRequestV1`] in, [`SimReplyV1`] out, latest coalesced Full
//! [`SimFrameV1`] frames in a non-blocking slot, plus observational events.
//!
//! # Implemented surface
//! * Commands: `Play`, `Pause`, `Step`, `CancelStep`, `SetSpeed`,
//!   `SubscribeFrames`, `RequestKeyframe`, `SubscribeTrace`,
//!   `UnsubscribeTrace`, `SetBreakpoint`, `RemoveBreakpoint`.
//! * Queries: `GetCapabilities`, `GetWorldSummary`, `GetCell`, `GetCells`,
//!   `GetGenome`, `DisassembleGenome`, `GetTrace`.
//! * Persistence commands/queries (`Save`/`Restore`/`Fork`/checkpoints/jobs)
//!   are rejected with typed `SimErrorV1` errors.
//! * Debugger capture is opt-in per subscribed/breakpoint cell and is committed
//!   only at completed tick boundaries; breakpoints pause the world there.
//!
//! # Scheduling and determinism
//! * Base ticks run at `config.cadence.base_hz * numerator / denominator`
//!   wall-clock rate (`Play` changes only real-time pacing, never world dt,
//!   phase order, RNG or state hash).
//! * Full frames are published at the frame subscription's `max_rate_hz`
//!   (coalesced latest frame slot); when paused the worker blocks on its
//!   command channel and does not busy-loop.
//! * `Step { count }` runs exactly `count` base ticks while `Stepping`,
//!   checking for `CancelStep` and other requests between completed ticks.
//! * `revision` increments by 1 per committed base tick; `frame_id` is
//!   monotonically increasing; all IDs and frame headers are consistent.
//!
//! The crate remains headless, deterministic and free of `unsafe`; wall-clock
//! pacing uses `Instant`/`Duration` only, never floats.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use vitagene_core::{CellId, GenomeId};
use vitagene_genome::{Genome, ISA_VERSION};
use vitagene_persistence::{
    CheckpointFilter, CheckpointStatus, CommitRequest, PersistenceError, WorldRepository,
};
use vitagene_protocol::dto::GenomeV1 as ProtocolGenomeV1;
use vitagene_protocol::sim::{
    BreakpointHitEventV1, BreakpointId, BreakpointResultV1, BreakpointSpecV1, CapabilitiesV1,
    CellBoundsV1, CellDetailsV1, CellPageResultV1, CellSummaryV1, CheckpointCompletedEventV1,
    CheckpointFailedEventV1, CheckpointListV1, CheckpointStartedEventV1, CheckpointSummaryV1,
    ControlStateV1, DisassemblyInstructionV1, DisassemblyResultV1, ForkCommandV1, ForkResultV1,
    FrameKindV1, FrameSubscriptionV1, GenomeRefV1, GenomeResultV1, JobId, JobStateV1, JobStatusV1,
    KeyframeResultV1, RestoreCommandV1, RestoreResultV1, SIM_MAX_CELL_BONDS, SIM_MAX_DETAIL_BYTES,
    SIM_MAX_MNEMONIC_BYTES, SIM_MAX_OPERANDS_BYTES, SIM_PROTOCOL_MAJOR_V1, SIM_PROTOCOL_MINOR_V1,
    SaveCommandV1, SetSpeedCommandV1, SimCommandV1, SimErrorCode, SimErrorV1, SimEventPayloadV1,
    SimEventV1, SimFrameV1, SimQueryV1, SimReplyBodyV1, SimReplyResultV1, SimReplyV1,
    SimRequestMessageV1, SimRequestV1, SimState, SimStatus, SimulationErrorEventV1, SnapshotRefV1,
    SpeedResultV1, StateChangedEventV1, StepResultV1, StepStopReasonV1, SubscriptionId,
    TraceDroppedEventV1, TraceEntryV1, TraceFilterV1, TraceMemoryDeltaV1, TracePageV1,
    TraceRegisterDeltaV1, TraceSubscriptionV1, WorldSummaryV1,
};
use vitagene_protocol::sim_v2::{SimV2Reply, SimV2Request};
use vitagene_protocol::sim_v2_queries::{SimV2QueryReply, SimV2QueryRequest, TraceEntryV2};
use vitagene_protocol::{
    BranchId, CheckpointId, CheckpointReason, GenerationMetricsV1, JournalCursorV1, WorldId,
    WorldSnapshotV2,
};

use crate::capture::{CapturedTraceEntry, TickCapturePlan};
use crate::config::SimConfig;
use crate::error::SimError;
use crate::sim::Simulation;

/// Stable world ID used by the desktop/default Genesis host.
pub const HOST_WORLD_ID: WorldId = WorldId::from_bytes(*b"vitagene-genesis");
/// Stable initial branch ID used by the desktop/default Genesis host.
pub const HOST_BRANCH_ID: BranchId = BranchId::from_bytes(*b"main-branch-0001");
/// Initial protocol world epoch of a freshly spawned host.
pub const HOST_WORLD_EPOCH: u64 = 0;
/// Engine build identifier recorded in checkpoint manifests committed by the
/// scheduler host.
pub const HOST_ENGINE_BUILD_ID: &str = "vitagene-scheduler-v2-snapshot";
const MAX_HOST_JOBS: usize = 4096;
const MAX_HOST_LABELS: usize = 4096;
const CHECKPOINT_CURSOR_MAGIC: &[u8; 4] = b"VGCP";
const CHECKPOINT_CURSOR_LEN: usize = 4 + 16 + 8 + 8 + 32;
/// Embedded reference phototroph genome (`genomes/reference/g0_phototroph.asm`).
pub const G0_PHOTOTROPH_ASM: &str = include_str!("../../../genomes/reference/g0_phototroph.asm");

const DEFAULT_SEED: u64 = 42;
const MAX_REQUEST_CACHE: usize = 256;
const MAX_BUFFERED_EVENTS: usize = 1024;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

fn protocol_error(code: SimErrorCode, retryable: bool, detail: impl Into<String>) -> SimErrorV1 {
    SimErrorV1 {
        code,
        retryable,
        detail: truncate_utf8(&detail.into(), SIM_MAX_DETAIL_BYTES),
    }
}

fn internal_error(detail: impl Into<String>) -> SimErrorV1 {
    protocol_error(SimErrorCode::Internal, false, detail)
}

fn invalid_payload(detail: impl Into<String>) -> SimErrorV1 {
    protocol_error(SimErrorCode::InvalidPayload, false, detail)
}

fn not_found(detail: impl Into<String>) -> SimErrorV1 {
    protocol_error(SimErrorCode::NotFound, false, detail)
}

/// Builds the default Genesis-like simulation: `SimConfig::default()` with
/// seed 42, 8 founder cells, 32x32 world and the embedded G0 phototroph.
pub fn default_genesis_simulation() -> Result<Simulation, SimError> {
    let config = SimConfig {
        seed: DEFAULT_SEED,
        ..SimConfig::default()
    };
    Simulation::from_asm(config, G0_PHOTOTROPH_ASM)
}

/// Built-in sources remain available when the desktop starts outside the repository.
macro_rules! reference_genomes {
    ($($name:literal),+ $(,)?) => {
        &[$(($name, include_str!(concat!("../../../genomes/reference/", $name, ".asm")))),+]
    };
}

pub const REFERENCE_GENOMES: &[(&str, &str)] = reference_genomes![
    "g0_phototroph",
    "g1_dark_response",
    "g2_detritivore",
    "g3_sunseed",
    "g4_drifter",
    "g5_skittish",
    "g6_filament",
    "g7_rosette",
    "g8_recycler",
    "g9_reservoir",
    "g10_stalker",
    "g11_ambush",
    "g12_lancer",
    "g13_reef",
    "g14_tide",
    "g15_siphon",
];

/// Repeated slots set founder abundance only. No genome index is consulted after genesis.
pub const LIVING_ROSTER: &[usize] = &[
    13, 13, 6, 3, 4, 8, 5, 9, 13, 13, 7, 1, 0, 10, 3, 11, 3, 14, 8, 5, 6, 7, 6, 15, 9, 12, 0, 3, 7,
    6, 7, 5,
];

pub fn desktop_living_simulation() -> Result<Simulation, SimError> {
    let founders = LIVING_ROSTER
        .iter()
        .map(|&index| vitagene_genome::assemble(REFERENCE_GENOMES[index].1))
        .collect::<Result<Vec<_>, _>>()?;
    Simulation::new_with_founders(crate::config::desktop_living_config(), &founders)
}

/// Spawns the desktop living-world host without a checkpoint repository.
pub fn spawn_desktop_living() -> Result<SimHost, SimErrorV1> {
    let sim = desktop_living_simulation().map_err(|error| {
        internal_error(format!(
            "failed to build desktop living simulation: {error}"
        ))
    })?;
    SimHost::spawn_with(sim, HOST_WORLD_ID, HOST_BRANCH_ID, HOST_WORLD_EPOCH)
}

/// Spawns the desktop living-world host backed by a checkpoint repository.
pub fn spawn_desktop_living_with_repository(
    repository: WorldRepository,
) -> Result<SimHost, SimErrorV1> {
    let sim = desktop_living_simulation().map_err(|error| {
        internal_error(format!(
            "failed to build desktop living simulation: {error}"
        ))
    })?;
    SimHost::spawn_with_repository(
        sim,
        HOST_WORLD_ID,
        HOST_BRANCH_ID,
        HOST_WORLD_EPOCH,
        repository,
    )
}

struct HostShared {
    latest_frame: Mutex<Option<SimFrameV1>>,
    events: Mutex<VecDeque<SimEventV1>>,
}

impl HostShared {
    fn new() -> Self {
        Self {
            latest_frame: Mutex::new(None),
            events: Mutex::new(VecDeque::new()),
        }
    }

    fn publish_frame(&self, frame: SimFrameV1) {
        *lock(&self.latest_frame) = Some(frame);
    }

    fn take_frame(&self) -> Option<SimFrameV1> {
        lock(&self.latest_frame).take()
    }

    fn push_event(&self, event: SimEventV1) {
        let mut events = lock(&self.events);
        if events.len() >= MAX_BUFFERED_EVENTS {
            events.pop_front();
        }
        events.push_back(event);
    }

    fn drain_events(&self) -> Vec<SimEventV1> {
        lock(&self.events).drain(..).collect()
    }
}

enum HostMessage {
    Request {
        request: Box<SimRequestV1>,
        reply: SyncSender<SimReplyV1>,
    },
    RequestV2 {
        request: Box<SimV2Request>,
        trusted_ui: Option<host_v2::TrustedUiContext>,
        reply: SyncSender<SimV2Reply>,
    },
    RequestV2Query {
        request: Box<SimV2QueryRequest>,
        reply: SyncSender<SimV2QueryReply>,
    },
    Admin {
        call: host_v2::HostAdminCall,
    },
    Shutdown,
}

/// Shared host identity updated atomically when Restore/Fork changes epoch or
/// branch.
#[derive(Debug, Clone, Copy)]
struct HostIdentity {
    world_id: WorldId,
    branch_id: BranchId,
    world_epoch: u64,
}

struct PendingSave {
    job_id: u64,
    snapshot: WorldSnapshotV2,
    branch_id: BranchId,
    reason: CheckpointReason,
    pinned: bool,
    label: Option<String>,
    capture_tick: u64,
    metrics: GenerationMetricsV1,
    journal_cursor: JournalCursorV1,
}

struct HostPersistence {
    repo: WorldRepository,
    jobs: BTreeMap<u64, JobStatusV1>,
    next_job_id: u64,
    labels: BTreeMap<CheckpointId, String>,
    pending_saves: VecDeque<PendingSave>,
}

impl HostPersistence {
    fn new(repo: WorldRepository) -> Self {
        Self {
            repo,
            jobs: BTreeMap::new(),
            next_job_id: 1,
            labels: BTreeMap::new(),
            pending_saves: VecDeque::new(),
        }
    }

    fn record_job(&mut self, status: JobStatusV1) {
        let id = status.job_id.as_u64();
        self.jobs.insert(id, status);
        while self.jobs.len() > MAX_HOST_JOBS {
            if let Some((&oldest, _)) = self.jobs.iter().next()
                && oldest < id
            {
                self.jobs.remove(&oldest);
            } else {
                break;
            }
        }
    }

    fn record_label(&mut self, id: CheckpointId, label: Option<String>) {
        if let Some(label) = label {
            if self.labels.len() >= MAX_HOST_LABELS
                && let Some((&oldest, _)) = self.labels.iter().next()
            {
                self.labels.remove(&oldest);
            }
            self.labels.insert(id, label);
        }
    }
}

/// Worker-thread handle to a protocol v1 scheduler host.
///
/// The worker owns the [`Simulation`]; callers only exchange protocol DTOs.
/// Requests block the calling thread until the host replies (use from a
/// background/bridge thread, never from the UI thread directly), while
/// [`SimHost::take_latest_frame`] and [`SimHost::drain_events`] never block.
pub struct SimHost {
    tx: Option<Sender<HostMessage>>,
    worker: Option<JoinHandle<()>>,
    shared: Arc<HostShared>,
    identity: Arc<Mutex<HostIdentity>>,
    trusted_ui_token: u64,
}

impl SimHost {
    /// Spawns the default real G0 phototroph world on a worker thread.
    pub fn spawn_default() -> Result<Self, SimErrorV1> {
        let sim = default_genesis_simulation().map_err(|error| {
            internal_error(format!(
                "failed to build default Genesis simulation: {error}"
            ))
        })?;
        Self::spawn(sim)
    }

    /// Spawns the default host with a persistent checkpoint repository.
    pub fn spawn_default_with_repository(repository: WorldRepository) -> Result<Self, SimErrorV1> {
        let sim = default_genesis_simulation().map_err(|error| {
            internal_error(format!(
                "failed to build default Genesis simulation: {error}"
            ))
        })?;
        Self::spawn_with_repository(
            sim,
            HOST_WORLD_ID,
            HOST_BRANCH_ID,
            HOST_WORLD_EPOCH,
            repository,
        )
    }

    /// Spawns a host with default IDs/epoch around an existing simulation.
    pub fn spawn(sim: Simulation) -> Result<Self, SimErrorV1> {
        Self::spawn_with(sim, HOST_WORLD_ID, HOST_BRANCH_ID, HOST_WORLD_EPOCH)
    }

    /// Spawns a host with explicit protocol world/branch/epoch identity.
    pub fn spawn_with(
        sim: Simulation,
        world_id: WorldId,
        branch_id: BranchId,
        world_epoch: u64,
    ) -> Result<Self, SimErrorV1> {
        Self::spawn_inner(sim, world_id, branch_id, world_epoch, None)
    }

    /// Spawns a host backed by a checkpoint repository (Save/Restore/Fork).
    pub fn spawn_with_repository(
        sim: Simulation,
        world_id: WorldId,
        branch_id: BranchId,
        world_epoch: u64,
        repository: WorldRepository,
    ) -> Result<Self, SimErrorV1> {
        Self::spawn_inner(
            sim,
            world_id,
            branch_id,
            world_epoch,
            Some(HostPersistence::new(repository)),
        )
    }

    fn spawn_inner(
        sim: Simulation,
        world_id: WorldId,
        branch_id: BranchId,
        world_epoch: u64,
        persistence: Option<HostPersistence>,
    ) -> Result<Self, SimErrorV1> {
        let shared = Arc::new(HostShared::new());
        let identity = Arc::new(Mutex::new(HostIdentity {
            world_id,
            branch_id,
            world_epoch,
        }));
        static NEXT_TRUSTED_UI_TOKEN: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(1);
        let trusted_ui_token = NEXT_TRUSTED_UI_TOKEN
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .wrapping_add((std::process::id() as u64) << 32);
        let core = HostCore::new(
            sim,
            Arc::clone(&shared),
            Arc::clone(&identity),
            world_id,
            branch_id,
            world_epoch,
            persistence,
            trusted_ui_token,
        );
        let (tx, rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("vitagene-simhost".to_owned())
            .spawn(move || host_worker(core, rx))
            .map_err(|error| {
                internal_error(format!("failed to spawn scheduler host worker: {error}"))
            })?;
        Ok(Self {
            tx: Some(tx),
            worker: Some(worker),
            shared,
            identity,
            trusted_ui_token,
        })
    }

    /// Protocol world ID served by this host.
    pub fn world_id(&self) -> WorldId {
        lock(&self.identity).world_id
    }

    /// Protocol branch ID served by this host.
    pub fn branch_id(&self) -> BranchId {
        lock(&self.identity).branch_id
    }

    /// Current protocol world epoch of this host.
    pub fn world_epoch(&self) -> u64 {
        lock(&self.identity).world_epoch
    }

    /// Sends one protocol request and waits for its correlated reply.
    pub fn request(&self, request: SimRequestV1) -> Result<SimReplyV1, SimErrorV1> {
        let Some(tx) = self.tx.as_ref() else {
            return Err(internal_error("scheduler host is shut down"));
        };
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        tx.send(HostMessage::Request {
            request: Box::new(request),
            reply: reply_tx,
        })
        .map_err(|_| internal_error("scheduler host worker is not running"))?;
        reply_rx
            .recv()
            .map_err(|_| internal_error("scheduler host worker stopped before replying"))
    }

    /// Takes the latest coalesced Full frame, if one was published since the
    /// previous call.
    pub fn take_latest_frame(&self) -> Option<SimFrameV1> {
        self.shared.take_frame()
    }

    /// Drains buffered observational events (`StateChanged`, `SimulationError`,
    /// `BreakpointHit`, `TraceDropped`).
    pub fn drain_events(&self) -> Vec<SimEventV1> {
        self.shared.drain_events()
    }
}

impl Drop for SimHost {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(HostMessage::Shutdown);
            drop(tx);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct PendingStep {
    request: SimRequestV1,
    reply: SyncSender<SimReplyV1>,
    requested: u32,
    completed: u32,
    accepted_tick: u64,
}

/// Per-subscription in-memory trace ring (session-scoped, not persisted).
struct TraceSubscriptionState {
    id: SubscriptionId,
    filter: TraceFilterV1,
    capacity: u32,
    ring: VecDeque<TraceEntryV1>,
    /// v2.1 typed view of the same subscription ring (same sequence/capacity;
    /// kept independently from v1 so v1 bytes/semantics stay untouched).
    v2_ring: VecDeque<TraceEntryV2>,
    hit_counts: BTreeMap<(u64, u16, u32), u32>,
    next_sequence: u64,
    dropped_count: u64,
}

impl TraceSubscriptionState {
    fn new(id: SubscriptionId, filter: TraceFilterV1, capacity: u32) -> Self {
        Self {
            id,
            filter,
            capacity,
            ring: VecDeque::new(),
            v2_ring: VecDeque::new(),
            hit_counts: BTreeMap::new(),
            next_sequence: 1,
            dropped_count: 0,
        }
    }

    fn matches(&self, entry: &CapturedTraceEntry) -> bool {
        // Empty `cell_ids` subscribes to no cells (keeps the 16-cell cap
        // explicit); empty `gene_ids` and `opcode_mask = None` mean all.
        if self.filter.cell_ids.binary_search(&entry.cell_id).is_err() {
            return false;
        }
        if !self.filter.gene_ids.is_empty()
            && self
                .filter
                .gene_ids
                .binary_search(&entry.gene_index)
                .is_err()
        {
            return false;
        }
        if let Some(mask) = self.filter.opcode_mask {
            let bit = entry.opcode;
            if bit >= 64 || (mask & (1u64 << bit)) == 0 {
                return false;
            }
        }
        !self.filter.only_faults || entry.fault.is_some()
    }

    fn push(&mut self, entry: TraceEntryV1) {
        if self.ring.len() >= self.capacity as usize {
            self.ring.pop_front();
            self.dropped_count = self.dropped_count.saturating_add(1);
        }
        self.ring.push_back(entry);
    }

    fn push_v2(&mut self, entry: TraceEntryV2) {
        if self.v2_ring.len() >= self.capacity as usize {
            self.v2_ring.pop_front();
        }
        self.v2_ring.push_back(entry);
    }

    fn next_hit_count(&mut self, entry: &CapturedTraceEntry) -> u32 {
        let key = (entry.cell_id, entry.gene_index, entry.ip_before);
        let count = self.hit_counts.entry(key).or_insert(0);
        *count = count.saturating_add(1);
        *count
    }

    fn oldest_available_sequence(&self) -> u64 {
        self.ring
            .front()
            .map(|entry| entry.sequence)
            .unwrap_or(self.next_sequence)
    }
}

#[derive(Debug, Clone, Copy)]
struct BreakpointEntry {
    id: BreakpointId,
    spec: BreakpointSpecV1,
    enabled: bool,
}

struct HostCore {
    sim: Simulation,
    shared: Arc<HostShared>,
    identity: Arc<Mutex<HostIdentity>>,
    world_id: WorldId,
    branch_id: BranchId,
    world_epoch: u64,
    revision: u64,
    state: SimState,
    speed_numerator: u32,
    speed_denominator: u32,
    next_frame_id: u64,
    next_subscription_id: u64,
    subscription: Option<FrameSubscriptionV1>,
    trace_subscriptions: BTreeMap<u64, TraceSubscriptionState>,
    next_breakpoint_id: u64,
    breakpoints: BTreeMap<u64, BreakpointEntry>,
    cache: BTreeMap<(u128, u128), (SimRequestV1, SimReplyV1)>,
    cache_order: VecDeque<(u128, u128)>,
    v2_cache: BTreeMap<(u128, u128), (SimV2Request, SimV2Reply)>,
    v2_cache_order: VecDeque<(u128, u128)>,
    v2_query_cache: BTreeMap<(u128, u128), (SimV2QueryRequest, SimV2QueryReply)>,
    v2_query_cache_order: VecDeque<(u128, u128)>,
    observed_lineage_events: Vec<host_v2_queries::ObservedLineageEvent>,
    sidecar_command_seq: u64,
    trusted_ui_token: u64,
    next_event_seq: u64,
    pending_step: Option<PendingStep>,
    persistence: Option<HostPersistence>,
}

impl HostCore {
    #[allow(clippy::too_many_arguments)]
    fn new(
        sim: Simulation,
        shared: Arc<HostShared>,
        identity: Arc<Mutex<HostIdentity>>,
        world_id: WorldId,
        branch_id: BranchId,
        world_epoch: u64,
        persistence: Option<HostPersistence>,
        trusted_ui_token: u64,
    ) -> Self {
        Self {
            sim,
            shared,
            identity,
            world_id,
            branch_id,
            world_epoch,
            revision: 0,
            state: SimState::Paused,
            speed_numerator: 1,
            speed_denominator: 1,
            next_frame_id: 1,
            next_subscription_id: 1,
            subscription: None,
            trace_subscriptions: BTreeMap::new(),
            next_breakpoint_id: 1,
            breakpoints: BTreeMap::new(),
            cache: BTreeMap::new(),
            cache_order: VecDeque::new(),
            v2_cache: BTreeMap::new(),
            v2_cache_order: VecDeque::new(),
            v2_query_cache: BTreeMap::new(),
            v2_query_cache_order: VecDeque::new(),
            observed_lineage_events: Vec::new(),
            sidecar_command_seq: 1,
            trusted_ui_token,
            next_event_seq: 1,
            pending_step: None,
            persistence,
        }
    }

    fn sync_identity(&self) {
        let mut identity = lock(&self.identity);
        identity.world_id = self.world_id;
        identity.branch_id = self.branch_id;
        identity.world_epoch = self.world_epoch;
    }

    fn clear_session_state(&mut self) {
        self.subscription = None;
        self.trace_subscriptions.clear();
        self.breakpoints.clear();
        self.pending_step = None;
        self.v2_query_cache.clear();
        self.v2_query_cache_order.clear();
        self.observed_lineage_events.clear();
        self.sim.set_capture_plan(TickCapturePlan::default());
    }

    fn push_checkpoint_failed(&mut self, job_id: JobId, error: &SimErrorV1) {
        self.push_event(SimEventPayloadV1::CheckpointFailed(
            CheckpointFailedEventV1 {
                job_id,
                error: error.clone(),
            },
        ));
    }

    fn tick_u64(&self) -> u64 {
        self.sim.tick().get()
    }

    fn current_snapshot(&self) -> SnapshotRefV1 {
        SnapshotRefV1 {
            world_epoch: self.world_epoch,
            branch_id: self.branch_id,
            tick: self.tick_u64(),
            revision: self.revision,
            snapshot_token: None,
        }
    }

    fn base_reply(&self, request: &SimRequestV1, status: SimStatus) -> SimReplyV1 {
        SimReplyV1 {
            request_id: request.request_id,
            message_type: request.message_type(),
            world_epoch: self.world_epoch,
            branch_id: self.branch_id,
            revision: self.revision,
            status,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: SimReplyBodyV1::Empty,
        }
    }

    fn error_reply(
        &self,
        request: &SimRequestV1,
        status: SimStatus,
        code: SimErrorCode,
        retryable: bool,
        detail: impl Into<String>,
    ) -> SimReplyV1 {
        let mut reply = self.base_reply(request, status);
        reply.accepted_at_tick = Some(self.tick_u64());
        reply.body = SimReplyBodyV1::Error(protocol_error(code, retryable, detail));
        reply
    }

    fn result_reply(
        &self,
        request: &SimRequestV1,
        status: SimStatus,
        result: SimReplyResultV1,
    ) -> SimReplyV1 {
        let mut reply = self.base_reply(request, status);
        reply.accepted_at_tick = Some(self.tick_u64());
        reply.body = SimReplyBodyV1::Result(result);
        reply
    }

    fn cache_insert(&mut self, request: &SimRequestV1, reply: &SimReplyV1) {
        let key = (request.session_id, request.request_id);
        if self.cache.contains_key(&key) {
            return;
        }
        while self.cache.len() >= MAX_REQUEST_CACHE {
            if let Some(oldest) = self.cache_order.pop_front() {
                self.cache.remove(&oldest);
            } else {
                break;
            }
        }
        self.cache_order.push_back(key);
        self.cache.insert(key, (request.clone(), reply.clone()));
    }

    fn respond_now(
        &mut self,
        request: &SimRequestV1,
        reply_tx: SyncSender<SimReplyV1>,
        reply: SimReplyV1,
    ) {
        debug_assert!(reply.validate().is_ok());
        self.cache_insert(request, &reply);
        let _ = reply_tx.try_send(reply);
    }

    fn push_event(&mut self, payload: SimEventPayloadV1) {
        let sequence = self.next_event_seq;
        self.next_event_seq = self.next_event_seq.saturating_add(1);
        self.shared.push_event(SimEventV1 {
            world_id: self.world_id,
            branch_id: self.branch_id,
            world_epoch: self.world_epoch,
            tick: self.tick_u64(),
            sequence,
            payload,
        });
    }

    fn push_state_event(&mut self, state: SimState) {
        let revision = self.revision;
        self.push_event(SimEventPayloadV1::StateChanged(StateChangedEventV1 {
            state,
            revision,
        }));
    }

    fn push_simulation_error(&mut self, error: &SimErrorV1) {
        self.push_event(SimEventPayloadV1::SimulationError(SimulationErrorEventV1 {
            code: error.code,
            recoverable: false,
            detail: truncate_utf8(&error.detail, SIM_MAX_DETAIL_BYTES),
        }));
    }

    fn tick_period(&self) -> Duration {
        let base_hz = u128::from(self.sim.config().cadence.base_hz.max(1));
        let numerator = u128::from(self.speed_numerator.max(1));
        let denominator = u128::from(self.speed_denominator.max(1));
        let nanos = (1_000_000_000u128)
            .saturating_mul(denominator)
            .checked_div(base_hz.saturating_mul(numerator))
            .unwrap_or(1_000_000_000)
            .clamp(1, u128::from(u64::MAX));
        Duration::from_nanos(nanos as u64)
    }

    fn frame_period(&self) -> Option<Duration> {
        let subscription = self.subscription?;
        let rate = u128::from(subscription.max_rate_hz.max(1));
        let nanos = (1_000_000_000u128 / rate).max(1).min(u128::from(u64::MAX));
        Some(Duration::from_nanos(nanos as u64))
    }

    fn publish_frame(&mut self, state: SimState) {
        let frame_id = self.next_frame_id;
        self.next_frame_id = self.next_frame_id.saturating_add(1);
        let mut frame =
            match self
                .sim
                .snapshot_frame(frame_id, self.world_id, self.branch_id, self.revision)
            {
                Ok(frame) => frame,
                Err(error) => {
                    let err = internal_error(format!("failed to build SimFrameV1: {error}"));
                    self.push_simulation_error(&err);
                    return;
                }
            };
        frame.world_epoch = self.world_epoch;
        frame.summary.state = state;
        frame.summary.speed_numerator = self.speed_numerator;
        frame.summary.speed_denominator = self.speed_denominator;
        if frame.validate().is_ok() {
            self.shared.publish_frame(frame);
        }
    }

    fn ensure_debug_state(&self) -> Result<(), (SimStatus, SimErrorCode, bool, &'static str)> {
        match self.state {
            SimState::Paused | SimState::Running | SimState::Stepping => Ok(()),
            SimState::Restoring => Err((
                SimStatus::Rejected,
                SimErrorCode::Busy,
                true,
                "debugger state cannot change while restoring",
            )),
            SimState::Error => Err((
                SimStatus::Rejected,
                SimErrorCode::InvalidState,
                false,
                "debugger state cannot change in error state",
            )),
        }
    }

    fn empty_reply(&self, request: &SimRequestV1, status: SimStatus) -> SimReplyV1 {
        let mut reply = self.base_reply(request, status);
        reply.accepted_at_tick = Some(self.tick_u64());
        reply.body = SimReplyBodyV1::Empty;
        reply
    }

    fn sync_capture_plan(&mut self) {
        let mut instruction_cells = BTreeSet::new();
        for subscription in self.trace_subscriptions.values() {
            for raw in &subscription.filter.cell_ids {
                instruction_cells.insert(CellId::new(*raw));
            }
        }
        for breakpoint in self.breakpoints.values() {
            if breakpoint.enabled
                && !matches!(breakpoint.spec, BreakpointSpecV1::DivisionOrDeath { .. })
            {
                instruction_cells.insert(CellId::new(breakpoint.spec.cell_id()));
            }
        }
        self.sim
            .set_capture_plan(TickCapturePlan { instruction_cells });
    }

    fn build_trace_entry(
        filter: &TraceFilterV1,
        entry: &CapturedTraceEntry,
        genome: GenomeRefV1,
        sequence: u64,
    ) -> TraceEntryV1 {
        let register_deltas = if filter.include_registers {
            entry
                .register_deltas
                .iter()
                .map(|delta| TraceRegisterDeltaV1 {
                    register_index: delta.register_index,
                    before_q16_16: delta.before_q16_16,
                    after_q16_16: delta.after_q16_16,
                })
                .collect()
        } else {
            Vec::new()
        };
        let memory_deltas = if filter.include_memory_writes {
            entry
                .memory_deltas
                .iter()
                .map(|delta| TraceMemoryDeltaV1 {
                    address: delta.address,
                    before_raw: delta.before_raw,
                    after_raw: delta.after_raw,
                })
                .collect()
        } else {
            Vec::new()
        };
        TraceEntryV1 {
            sequence,
            tick: entry.tick,
            cell_id: entry.cell_id,
            genome,
            gene_index: entry.gene_index,
            ip_before: entry.ip_before,
            instruction_word: entry.instruction_word,
            flags_before: entry.flags_before,
            flags_after: entry.flags_after,
            fuel_before: entry.fuel_before,
            fuel_after: entry.fuel_after,
            energy_before_q16_16: entry.energy_before_q16_16,
            energy_after_q16_16: entry.energy_after_q16_16,
            register_deltas,
            memory_deltas,
            intent: if filter.include_intents {
                entry.intent
            } else {
                None
            },
            fault: entry.fault,
        }
    }

    /// Commits one completed tick's debugger capture: append trace entries to
    /// subscription rings (emitting `TraceDropped` on overflow) and evaluate
    /// enabled breakpoints at the tick boundary (emitting `BreakpointHit`).
    /// Returns true when at least one breakpoint matched in this tick.
    fn commit_completed_tick(&mut self) -> bool {
        let capture = self.sim.take_tick_capture();
        let tick = self.tick_u64();
        for division in &capture.divisions {
            self.observed_lineage_events
                .push(host_v2_queries::ObservedLineageEvent::Division {
                    tick: division.tick,
                    parent_cell_id: division.parent_cell_id,
                    child_cell_id: division.child_cell_id,
                    parent_genome_id: division.parent_genome_id.raw(),
                    child_genome_id: division.child_genome_id.raw(),
                });
        }
        for death in &capture.deaths {
            self.observed_lineage_events
                .push(host_v2_queries::ObservedLineageEvent::Death {
                    tick: death.tick,
                    cell_id: death.cell_id,
                    genome_id: death.genome_id.raw(),
                });
        }
        let excess = self
            .observed_lineage_events
            .len()
            .saturating_sub(host_v2_queries::MAX_OBSERVED_LINEAGE_EVENTS);
        if excess > 0 {
            self.observed_lineage_events.drain(..excess);
        }
        let needed_genomes: BTreeSet<GenomeId> = capture
            .entries
            .iter()
            .map(|entry| entry.genome_id)
            .collect();
        let mut genome_refs: BTreeMap<GenomeId, GenomeRefV1> = BTreeMap::new();
        for genome_id in needed_genomes {
            if let Some(reference) = self.genome_ref(genome_id) {
                genome_refs.insert(genome_id, reference);
            }
        }
        let mut dropped_events = Vec::new();
        for subscription in self.trace_subscriptions.values_mut() {
            let dropped_before = subscription.dropped_count;
            for entry in &capture.entries {
                if !subscription.matches(entry) {
                    continue;
                }
                let Some(genome) = genome_refs.get(&entry.genome_id) else {
                    continue;
                };
                let sequence = subscription.next_sequence;
                subscription.next_sequence = subscription.next_sequence.saturating_add(1);
                let protocol_entry =
                    Self::build_trace_entry(&subscription.filter, entry, genome.clone(), sequence);
                subscription.push(protocol_entry);
                let hit_count = subscription.next_hit_count(entry);
                let v2_entry = host_v2_queries::build_trace_entry_v2(
                    &subscription.filter,
                    entry,
                    genome.clone(),
                    sequence,
                    hit_count,
                );
                subscription.push_v2(v2_entry);
            }
            if subscription.dropped_count > dropped_before {
                dropped_events.push(TraceDroppedEventV1 {
                    subscription_id: subscription.id,
                    dropped_count: subscription.dropped_count,
                    oldest_available_sequence: subscription.oldest_available_sequence(),
                });
            }
        }
        for event in dropped_events {
            self.push_event(SimEventPayloadV1::TraceDropped(event));
        }
        let mut hits = Vec::new();
        for breakpoint in self.breakpoints.values() {
            if !breakpoint.enabled {
                continue;
            }
            if let Some((gene_index, ip)) = capture.match_breakpoint(&breakpoint.spec) {
                hits.push(BreakpointHitEventV1 {
                    breakpoint_id: breakpoint.id,
                    cell_id: breakpoint.spec.cell_id(),
                    gene_index,
                    ip,
                    hit_tick: tick,
                });
            }
        }
        let hit = !hits.is_empty();
        for hit in hits {
            self.push_event(SimEventPayloadV1::BreakpointHit(hit));
        }
        hit
    }

    fn handle_request(&mut self, request: SimRequestV1, reply_tx: SyncSender<SimReplyV1>) {
        if request.protocol_major != SIM_PROTOCOL_MAJOR_V1
            || request.protocol_minor != SIM_PROTOCOL_MINOR_V1
        {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::UnsupportedVersion,
                false,
                format!(
                    "unsupported protocol version {}.{}",
                    request.protocol_major, request.protocol_minor
                ),
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }

        let key = (request.session_id, request.request_id);
        if let Some((cached_request, cached_reply)) = self.cache.get(&key) {
            if cached_request == &request {
                let _ = reply_tx.try_send(cached_reply.clone());
            } else {
                let reply = self.error_reply(
                    &request,
                    SimStatus::Rejected,
                    SimErrorCode::RequestIdConflict,
                    false,
                    "request_id was already used with a different payload or envelope",
                );
                let _ = reply_tx.try_send(reply);
            }
            return;
        }

        if request.world_id != self.world_id {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::NotFound,
                false,
                "unknown world_id",
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        if request.branch_id != self.branch_id || request.world_epoch != self.world_epoch {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::StaleEpoch,
                true,
                format!(
                    "stale branch/epoch (expected branch {}, epoch {})",
                    self.branch_id, self.world_epoch
                ),
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        if let Some(expected_revision) = request.expected_revision
            && expected_revision != self.revision
        {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::RevisionConflict,
                true,
                format!(
                    "expected_revision {expected_revision} does not match current revision {}",
                    self.revision
                ),
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        if let Some(expected_tick) = request.expected_tick
            && expected_tick != self.tick_u64()
        {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::StaleSnapshot,
                true,
                format!(
                    "expected_tick {expected_tick} does not match current tick {}",
                    self.tick_u64()
                ),
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }

        match request.message.clone() {
            SimRequestMessageV1::Command(command) => {
                self.handle_command(request, reply_tx, command);
            }
            SimRequestMessageV1::Query(query) => {
                let reply = match self.handle_query(query) {
                    Ok(result) => {
                        let mut reply = self.result_reply(&request, SimStatus::Completed, result);
                        reply.applied_at_tick = None;
                        reply
                    }
                    Err(error) => self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        error.code,
                        error.retryable,
                        error.detail,
                    ),
                };
                self.respond_now(&request, reply_tx, reply);
            }
        }
    }

    fn validate_speed_command(cmd: &SetSpeedCommandV1) -> Result<(), SimErrorV1> {
        cmd.validate()
            .map_err(|err| invalid_payload(format!("invalid SetSpeed payload: {err}")))
    }

    fn handle_command(
        &mut self,
        request: SimRequestV1,
        reply_tx: SyncSender<SimReplyV1>,
        command: SimCommandV1,
    ) {
        match command {
            SimCommandV1::Play => match self.state {
                SimState::Paused => {
                    let tick = self.tick_u64();
                    self.state = SimState::Running;
                    self.push_state_event(SimState::Running);
                    if self.subscription.is_some() {
                        self.publish_frame(SimState::Running);
                    }
                    let mut reply = self.result_reply(
                        &request,
                        SimStatus::Applied,
                        SimReplyResultV1::Control(self.control_state()),
                    );
                    reply.accepted_at_tick = Some(tick);
                    reply.applied_at_tick = Some(tick);
                    reply.effective_from_tick = Some(tick.saturating_add(1));
                    self.respond_now(&request, reply_tx, reply);
                }
                SimState::Running => {
                    let tick = self.tick_u64();
                    let mut reply = self.result_reply(
                        &request,
                        SimStatus::Completed,
                        SimReplyResultV1::Control(self.control_state()),
                    );
                    reply.accepted_at_tick = Some(tick);
                    self.respond_now(&request, reply_tx, reply);
                }
                SimState::Stepping | SimState::Restoring => {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::Busy,
                        true,
                        "cannot play while a transition is in progress",
                    );
                    self.respond_now(&request, reply_tx, reply);
                }
                SimState::Error => {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::RecoveryRequired,
                        false,
                        "play requires restoring a valid world first",
                    );
                    self.respond_now(&request, reply_tx, reply);
                }
            },
            SimCommandV1::Pause => match self.state {
                SimState::Running => {
                    let tick = self.tick_u64();
                    self.state = SimState::Paused;
                    self.push_state_event(SimState::Paused);
                    if self.subscription.is_some() {
                        self.publish_frame(SimState::Paused);
                    }
                    let mut reply = self.result_reply(
                        &request,
                        SimStatus::Applied,
                        SimReplyResultV1::Control(self.control_state()),
                    );
                    reply.accepted_at_tick = Some(tick);
                    reply.applied_at_tick = Some(tick);
                    reply.effective_from_tick = Some(tick);
                    self.respond_now(&request, reply_tx, reply);
                }
                SimState::Paused => {
                    let tick = self.tick_u64();
                    let mut reply = self.result_reply(
                        &request,
                        SimStatus::Completed,
                        SimReplyResultV1::Control(self.control_state()),
                    );
                    reply.accepted_at_tick = Some(tick);
                    self.respond_now(&request, reply_tx, reply);
                }
                SimState::Stepping | SimState::Restoring => {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::Busy,
                        true,
                        "cannot pause while a transition is in progress",
                    );
                    self.respond_now(&request, reply_tx, reply);
                }
                SimState::Error => {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidState,
                        false,
                        "cannot pause in error state",
                    );
                    self.respond_now(&request, reply_tx, reply);
                }
            },
            SimCommandV1::Step(cmd) => {
                if let Err(error) = cmd.validate() {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidPayload,
                        false,
                        format!("invalid Step payload: {error}"),
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                match self.state {
                    SimState::Paused => {
                        let accepted_tick = self.tick_u64();
                        self.state = SimState::Stepping;
                        self.pending_step = Some(PendingStep {
                            request,
                            reply: reply_tx,
                            requested: cmd.count,
                            completed: 0,
                            accepted_tick,
                        });
                        self.push_state_event(SimState::Stepping);
                    }
                    SimState::Stepping | SimState::Restoring => {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::Busy,
                            true,
                            "cannot step while a transition is in progress",
                        );
                        self.respond_now(&request, reply_tx, reply);
                    }
                    SimState::Running | SimState::Error => {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::InvalidState,
                            false,
                            "step is only valid while paused",
                        );
                        self.respond_now(&request, reply_tx, reply);
                    }
                }
            }
            SimCommandV1::CancelStep => match self.state {
                SimState::Stepping => {
                    let Some(pending) = self.pending_step.take() else {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::Internal,
                            false,
                            "stepping state has no pending Step request",
                        );
                        self.respond_now(&request, reply_tx, reply);
                        return;
                    };
                    let tick = self.tick_u64();
                    self.state = SimState::Paused;
                    self.push_state_event(SimState::Paused);
                    let (stop_reason, step_status) = if pending.completed < pending.requested {
                        (StepStopReasonV1::Cancelled, SimStatus::Cancelled)
                    } else {
                        (StepStopReasonV1::Completed, SimStatus::Completed)
                    };
                    let step_reply = self.build_step_reply(&pending, stop_reason, step_status);
                    self.cache_insert(&pending.request, &step_reply);
                    let _ = pending.reply.try_send(step_reply);
                    self.publish_frame(SimState::Paused);
                    let mut reply = self.result_reply(
                        &request,
                        SimStatus::Applied,
                        SimReplyResultV1::Control(self.control_state()),
                    );
                    reply.accepted_at_tick = Some(tick);
                    reply.applied_at_tick = Some(tick);
                    reply.effective_from_tick = Some(tick);
                    self.respond_now(&request, reply_tx, reply);
                }
                _ => {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidState,
                        false,
                        "cancel step requires the stepping state",
                    );
                    self.respond_now(&request, reply_tx, reply);
                }
            },
            SimCommandV1::SetSpeed(cmd) => {
                if let Err(error) = Self::validate_speed_command(&cmd) {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidPayload,
                        false,
                        error.detail,
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                match self.state {
                    SimState::Paused | SimState::Running | SimState::Stepping => {
                        let tick = self.tick_u64();
                        self.speed_numerator = cmd.numerator;
                        self.speed_denominator = cmd.denominator;
                        let mut reply = self.result_reply(
                            &request,
                            SimStatus::Applied,
                            SimReplyResultV1::Speed(SpeedResultV1 {
                                numerator: cmd.numerator,
                                denominator: cmd.denominator,
                            }),
                        );
                        reply.accepted_at_tick = Some(tick);
                        reply.applied_at_tick = Some(tick);
                        reply.effective_from_tick = Some(tick.saturating_add(1));
                        self.respond_now(&request, reply_tx, reply);
                    }
                    SimState::Restoring => {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::Busy,
                            true,
                            "cannot change speed while restoring",
                        );
                        self.respond_now(&request, reply_tx, reply);
                    }
                    SimState::Error => {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::InvalidState,
                            false,
                            "cannot change speed in error state",
                        );
                        self.respond_now(&request, reply_tx, reply);
                    }
                }
            }
            SimCommandV1::SubscribeFrames(cmd) => {
                if let Err(error) = cmd.validate() {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidPayload,
                        false,
                        format!("invalid SubscribeFrames payload: {error}"),
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                if cmd.frame_kind != FrameKindV1::Full {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidPayload,
                        false,
                        "v1 supports Full frame subscriptions only",
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                match self.state {
                    SimState::Paused | SimState::Running | SimState::Stepping => {
                        let tick = self.tick_u64();
                        let subscription = FrameSubscriptionV1 {
                            subscription_id: SubscriptionId(self.next_subscription_id),
                            frame_kind: cmd.frame_kind,
                            max_rate_hz: cmd.max_rate_hz,
                        };
                        self.next_subscription_id = self.next_subscription_id.saturating_add(1);
                        self.subscription = Some(subscription);
                        self.publish_frame(self.state);
                        let mut reply = self.result_reply(
                            &request,
                            SimStatus::Applied,
                            SimReplyResultV1::FrameSubscription(subscription),
                        );
                        reply.accepted_at_tick = Some(tick);
                        reply.applied_at_tick = Some(tick);
                        reply.effective_from_tick = Some(tick);
                        self.respond_now(&request, reply_tx, reply);
                    }
                    SimState::Restoring => {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::Busy,
                            true,
                            "cannot subscribe frames while restoring",
                        );
                        self.respond_now(&request, reply_tx, reply);
                    }
                    SimState::Error => {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::InvalidState,
                            false,
                            "cannot subscribe frames in error state",
                        );
                        self.respond_now(&request, reply_tx, reply);
                    }
                }
            }
            SimCommandV1::RequestKeyframe(cmd) => match self.state {
                SimState::Restoring => {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::Busy,
                        true,
                        "cannot request a keyframe while restoring",
                    );
                    self.respond_now(&request, reply_tx, reply);
                }
                SimState::Error => {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidState,
                        false,
                        "cannot request a keyframe in error state",
                    );
                    self.respond_now(&request, reply_tx, reply);
                }
                _ => match self.subscription {
                    Some(subscription) if subscription.subscription_id == cmd.subscription_id => {
                        let tick = self.tick_u64();
                        self.publish_frame(self.state);
                        let mut reply = self.result_reply(
                            &request,
                            SimStatus::Applied,
                            SimReplyResultV1::Keyframe(KeyframeResultV1 {
                                subscription_id: cmd.subscription_id,
                            }),
                        );
                        reply.accepted_at_tick = Some(tick);
                        reply.applied_at_tick = Some(tick);
                        reply.effective_from_tick = Some(tick);
                        self.respond_now(&request, reply_tx, reply);
                    }
                    _ => {
                        let reply = self.error_reply(
                            &request,
                            SimStatus::Rejected,
                            SimErrorCode::NotFound,
                            false,
                            "unknown frame subscription",
                        );
                        self.respond_now(&request, reply_tx, reply);
                    }
                },
            },
            SimCommandV1::Save(cmd) => self.handle_save_command(request, reply_tx, cmd),
            SimCommandV1::Restore(cmd) => self.handle_restore_command(request, reply_tx, cmd),
            SimCommandV1::Fork(cmd) => self.handle_fork_command(request, reply_tx, cmd),
            SimCommandV1::SubscribeTrace(cmd) => {
                if let Err(error) = cmd.validate() {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::InvalidPayload,
                        false,
                        format!("invalid SubscribeTrace payload: {error}"),
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                if let Err((status, code, retryable, detail)) = self.ensure_debug_state() {
                    let reply = self.error_reply(&request, status, code, retryable, detail);
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                let tick = self.tick_u64();
                let subscription_id = SubscriptionId(self.next_subscription_id);
                self.next_subscription_id = self.next_subscription_id.saturating_add(1);
                let capacity = cmd.capacity;
                self.trace_subscriptions.insert(
                    subscription_id.as_u64(),
                    TraceSubscriptionState::new(subscription_id, cmd.filter, capacity),
                );
                self.sync_capture_plan();
                let mut reply = self.result_reply(
                    &request,
                    SimStatus::Applied,
                    SimReplyResultV1::TraceSubscription(TraceSubscriptionV1 {
                        subscription_id,
                        capacity,
                    }),
                );
                reply.accepted_at_tick = Some(tick);
                reply.applied_at_tick = Some(tick);
                reply.effective_from_tick = Some(tick.saturating_add(1));
                self.respond_now(&request, reply_tx, reply);
            }
            SimCommandV1::UnsubscribeTrace(cmd) => {
                if let Err((status, code, retryable, detail)) = self.ensure_debug_state() {
                    let reply = self.error_reply(&request, status, code, retryable, detail);
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                let tick = self.tick_u64();
                if self
                    .trace_subscriptions
                    .remove(&cmd.subscription_id.as_u64())
                    .is_none()
                {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::NotFound,
                        false,
                        "unknown trace subscription",
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                self.sync_capture_plan();
                let mut reply = self.empty_reply(&request, SimStatus::Completed);
                reply.accepted_at_tick = Some(tick);
                reply.applied_at_tick = Some(tick);
                reply.effective_from_tick = Some(tick);
                self.respond_now(&request, reply_tx, reply);
            }
            SimCommandV1::SetBreakpoint(cmd) => {
                if let Err((status, code, retryable, detail)) = self.ensure_debug_state() {
                    let reply = self.error_reply(&request, status, code, retryable, detail);
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                let tick = self.tick_u64();
                let breakpoint_id = BreakpointId(self.next_breakpoint_id);
                self.next_breakpoint_id = self.next_breakpoint_id.saturating_add(1);
                self.breakpoints.insert(
                    breakpoint_id.as_u64(),
                    BreakpointEntry {
                        id: breakpoint_id,
                        spec: cmd.spec,
                        enabled: cmd.enabled,
                    },
                );
                self.sync_capture_plan();
                let mut reply = self.result_reply(
                    &request,
                    SimStatus::Applied,
                    SimReplyResultV1::Breakpoint(BreakpointResultV1 { breakpoint_id }),
                );
                reply.accepted_at_tick = Some(tick);
                reply.applied_at_tick = Some(tick);
                reply.effective_from_tick = Some(tick.saturating_add(1));
                self.respond_now(&request, reply_tx, reply);
            }
            SimCommandV1::RemoveBreakpoint(cmd) => {
                if let Err((status, code, retryable, detail)) = self.ensure_debug_state() {
                    let reply = self.error_reply(&request, status, code, retryable, detail);
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                let tick = self.tick_u64();
                if self
                    .breakpoints
                    .remove(&cmd.breakpoint_id.as_u64())
                    .is_none()
                {
                    let reply = self.error_reply(
                        &request,
                        SimStatus::Rejected,
                        SimErrorCode::NotFound,
                        false,
                        "unknown breakpoint id",
                    );
                    self.respond_now(&request, reply_tx, reply);
                    return;
                }
                self.sync_capture_plan();
                let mut reply = self.empty_reply(&request, SimStatus::Completed);
                reply.accepted_at_tick = Some(tick);
                reply.applied_at_tick = Some(tick);
                reply.effective_from_tick = Some(tick);
                self.respond_now(&request, reply_tx, reply);
            }
        }
    }

    fn generation_metrics_v1(&self) -> GenerationMetricsV1 {
        let mut depths: Vec<u32> = self
            .sim
            .cells()
            .iter()
            .map(|cell| cell.birth_depth)
            .collect();
        depths.sort_unstable();
        let population = depths.len() as u64;
        let median_birth_depth_q16_16 = if depths.is_empty() {
            None
        } else if depths.len() % 2 == 1 {
            Some(i64::from(depths[depths.len() / 2]) * 65_536)
        } else {
            let left = i64::from(depths[depths.len() / 2 - 1]);
            let right = i64::from(depths[depths.len() / 2]);
            Some((left + right) * 32_768)
        };
        let p95_birth_depth = if depths.is_empty() {
            0
        } else {
            let rank = (depths.len() * 95).div_ceil(100).max(1);
            depths[rank.saturating_sub(1).min(depths.len() - 1)]
        };
        let max_birth_depth = depths.last().copied().unwrap_or(0);
        GenerationMetricsV1 {
            population,
            median_birth_depth_q16_16,
            p95_birth_depth,
            max_birth_depth,
            median_depth_high_water_q16_16: median_birth_depth_q16_16,
            max_depth_high_water: max_birth_depth,
        }
    }

    fn journal_cursor_v1(&self) -> JournalCursorV1 {
        let metadata = self.sim.replay_log().metadata();
        JournalCursorV1 {
            segment_index: metadata.sealed_segment_count,
            record_offset: metadata.active_record_count,
            sequence: metadata.last_seq.unwrap_or(0),
        }
    }

    fn handle_save_command(
        &mut self,
        request: SimRequestV1,
        reply_tx: SyncSender<SimReplyV1>,
        cmd: SaveCommandV1,
    ) {
        if let Err(error) = cmd.validate() {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::InvalidPayload,
                false,
                format!("invalid Save payload: {error}"),
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        match self.state {
            SimState::Restoring => {
                let reply = self.error_reply(
                    &request,
                    SimStatus::Rejected,
                    SimErrorCode::Busy,
                    true,
                    "cannot save while restoring",
                );
                self.respond_now(&request, reply_tx, reply);
                return;
            }
            SimState::Error => {
                let reply = self.error_reply(
                    &request,
                    SimStatus::Rejected,
                    SimErrorCode::InvalidState,
                    false,
                    "cannot save in error state",
                );
                self.respond_now(&request, reply_tx, reply);
                return;
            }
            _ => {}
        }
        if self.persistence.is_none() {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::InvalidState,
                false,
                "Save/checkpoint persistence is not implemented by the stage-3 scheduler host",
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        let capture_tick = self.tick_u64();
        let job_id = {
            let persistence = self.persistence.as_mut().expect("checked above");
            let job_id = persistence.next_job_id;
            persistence.next_job_id = persistence.next_job_id.saturating_add(1);
            job_id
        };
        self.push_event(SimEventPayloadV1::CheckpointStarted(
            CheckpointStartedEventV1 {
                job_id: JobId(job_id),
                capture_tick,
            },
        ));
        let snapshot = match self.sim.to_snapshot_v2(self.world_id) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                let error = protocol_error(
                    SimErrorCode::PersistenceFailure,
                    false,
                    format!("snapshot capture failed: {error}"),
                );
                let status = JobStatusV1 {
                    job_id: JobId(job_id),
                    state: JobStateV1::Failed,
                    capture_tick: Some(capture_tick),
                    checkpoint_id: None,
                    error: Some(error.clone()),
                };
                if let Some(persistence) = self.persistence.as_mut() {
                    persistence.record_job(status);
                }
                self.push_checkpoint_failed(JobId(job_id), &error);
                let mut reply = self.base_reply(&request, SimStatus::Failed);
                reply.accepted_at_tick = Some(capture_tick);
                reply.applied_at_tick = Some(capture_tick);
                reply.body = SimReplyBodyV1::Error(error);
                self.respond_now(&request, reply_tx, reply);
                return;
            }
        };
        let metrics = self.generation_metrics_v1();
        let journal_cursor = self.journal_cursor_v1();
        let queued = JobStatusV1 {
            job_id: JobId(job_id),
            state: JobStateV1::Queued,
            capture_tick: Some(capture_tick),
            checkpoint_id: None,
            error: None,
        };
        {
            let persistence = self.persistence.as_mut().expect("checked above");
            persistence.record_job(queued.clone());
            persistence.pending_saves.push_back(PendingSave {
                job_id,
                snapshot,
                branch_id: self.branch_id,
                reason: cmd.reason,
                pinned: cmd.pin,
                label: cmd.label,
                capture_tick,
                metrics,
                journal_cursor,
            });
        }
        let mut reply =
            self.result_reply(&request, SimStatus::Accepted, SimReplyResultV1::Job(queued));
        reply.accepted_at_tick = Some(capture_tick);
        reply.applied_at_tick = None;
        reply.effective_from_tick = Some(capture_tick);
        self.respond_now(&request, reply_tx, reply);
    }

    /// Commits queued Save jobs at a committed tick boundary. Called by the
    /// host worker between request handling/ticks; a failed commit records a
    /// Failed job and leaves the previous world and repository head intact.
    fn pump_pending_saves(&mut self) {
        while let Some(save) = self
            .persistence
            .as_mut()
            .and_then(|persistence| persistence.pending_saves.pop_front())
        {
            if let Some(persistence) = self.persistence.as_mut()
                && let Some(job) = persistence.jobs.get_mut(&save.job_id)
            {
                job.state = JobStateV1::Writing;
            }
            let result: Result<CheckpointId, PersistenceError> = (|| {
                let persistence = self
                    .persistence
                    .as_mut()
                    .expect("pending save requires repo");
                let (expected_head, branch_name) =
                    match persistence.repo.branch_head(save.branch_id) {
                        Ok(head) => (head, None),
                        Err(PersistenceError::BranchNotFound { .. }) => {
                            (None, Some(format!("branch-{}", save.branch_id.to_hex())))
                        }
                        Err(error) => return Err(error),
                    };
                let mut request =
                    CommitRequest::manual(save.branch_id, expected_head, HOST_ENGINE_BUILD_ID)
                        .with_reasons(vec![save.reason])
                        .with_pinned(save.pinned)
                        .with_generation_metrics(save.metrics.clone())
                        .with_journal_cursor(save.journal_cursor);
                if let Some(name) = branch_name {
                    request = request.with_branch_name(name);
                }
                persistence.repo.commit_snapshot_v2(&save.snapshot, request)
            })();
            match result {
                Ok(checkpoint_id) => {
                    let status = JobStatusV1 {
                        job_id: JobId(save.job_id),
                        state: JobStateV1::Committed,
                        capture_tick: Some(save.capture_tick),
                        checkpoint_id: Some(checkpoint_id),
                        error: None,
                    };
                    if let Some(persistence) = self.persistence.as_mut() {
                        persistence.record_job(status);
                        persistence.record_label(checkpoint_id, save.label);
                    }
                    self.push_event(SimEventPayloadV1::CheckpointCompleted(
                        CheckpointCompletedEventV1 {
                            job_id: JobId(save.job_id),
                            checkpoint_id,
                            captured_tick: save.capture_tick,
                        },
                    ));
                }
                Err(error) => {
                    let sim_error =
                        persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable);
                    let status = JobStatusV1 {
                        job_id: JobId(save.job_id),
                        state: JobStateV1::Failed,
                        capture_tick: Some(save.capture_tick),
                        checkpoint_id: None,
                        error: Some(sim_error.clone()),
                    };
                    if let Some(persistence) = self.persistence.as_mut() {
                        persistence.record_job(status);
                    }
                    self.push_checkpoint_failed(JobId(save.job_id), &sim_error);
                }
            }
        }
    }

    fn handle_restore_command(
        &mut self,
        request: SimRequestV1,
        reply_tx: SyncSender<SimReplyV1>,
        cmd: RestoreCommandV1,
    ) {
        match self.state {
            SimState::Running | SimState::Stepping => {
                let reply = self.error_reply(
                    &request,
                    SimStatus::Rejected,
                    SimErrorCode::InvalidState,
                    false,
                    "restore/fork requires the paused state",
                );
                self.respond_now(&request, reply_tx, reply);
                return;
            }
            SimState::Restoring => {
                let reply = self.error_reply(
                    &request,
                    SimStatus::Rejected,
                    SimErrorCode::Busy,
                    true,
                    "cannot restore/fork while restoring",
                );
                self.respond_now(&request, reply_tx, reply);
                return;
            }
            _ => {}
        }
        if self.persistence.is_none() {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::CheckpointUnavailable,
                false,
                "checkpoint persistence is not implemented by the stage-3 scheduler host",
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        let old_state = self.state;
        let old_tick = self.tick_u64();
        self.state = SimState::Restoring;
        let loaded: Result<Simulation, SimErrorV1> = (|| {
            let persistence = self.persistence.as_ref().expect("checked above");
            let manifest = persistence
                .repo
                .load_manifest(cmd.checkpoint_id)
                .map_err(|error| {
                    persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable)
                })?;
            if manifest.world_id != self.world_id {
                return Err(protocol_error(
                    SimErrorCode::CheckpointUnavailable,
                    false,
                    "checkpoint belongs to a different world",
                ));
            }
            if manifest.branch_id != self.branch_id {
                let branch = persistence
                    .repo
                    .list_branches()
                    .map_err(|error| {
                        persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable)
                    })?
                    .into_iter()
                    .find(|branch| branch.id == self.branch_id);
                let is_branch_root = branch.is_some_and(|branch| {
                    branch.head_checkpoint == Some(cmd.checkpoint_id)
                        || branch.fork_checkpoint == Some(cmd.checkpoint_id)
                });
                if !is_branch_root {
                    return Err(protocol_error(
                        SimErrorCode::CheckpointUnavailable,
                        false,
                        "restore requires a checkpoint of the active branch; use Fork",
                    ));
                }
            }
            if manifest.snapshot_schema_version != vitagene_protocol::V2_SCHEMA_VERSION {
                return Err(protocol_error(
                    SimErrorCode::PersistenceFailure,
                    false,
                    format!(
                        "live restore requires a v2 snapshot (checkpoint schema v{})",
                        manifest.snapshot_schema_version
                    ),
                ));
            }
            let snapshot = persistence
                .repo
                .load_checkpoint_v2(cmd.checkpoint_id)
                .map_err(|error| {
                    persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable)
                })?;
            Simulation::from_snapshot_v2(&snapshot).map_err(|error| {
                protocol_error(
                    SimErrorCode::PersistenceFailure,
                    false,
                    format!("restore failed: {error}"),
                )
            })
        })();
        match loaded {
            Ok(restored) => {
                self.sim = restored;
                self.state = SimState::Paused;
                self.world_epoch = self.world_epoch.saturating_add(1);
                self.revision = self.revision.saturating_add(1);
                self.clear_session_state();
                self.sync_identity();
                self.push_state_event(SimState::Paused);
                let tick = self.tick_u64();
                let mut reply = self.result_reply(
                    &request,
                    SimStatus::Completed,
                    SimReplyResultV1::Restore(RestoreResultV1 {
                        checkpoint_id: cmd.checkpoint_id,
                        branch_id: self.branch_id,
                        world_epoch: self.world_epoch,
                        tick,
                        revision: self.revision,
                    }),
                );
                reply.accepted_at_tick = Some(old_tick);
                reply.applied_at_tick = Some(tick);
                reply.effective_from_tick = Some(tick);
                self.respond_now(&request, reply_tx, reply);
            }
            Err(error) => {
                self.state = old_state;
                let ticket = self.tick_u64();
                let mut reply = self.base_reply(&request, SimStatus::Failed);
                reply.accepted_at_tick = Some(old_tick);
                reply.applied_at_tick = Some(ticket);
                reply.body = SimReplyBodyV1::Error(error);
                self.respond_now(&request, reply_tx, reply);
            }
        }
    }

    fn handle_fork_command(
        &mut self,
        request: SimRequestV1,
        reply_tx: SyncSender<SimReplyV1>,
        cmd: ForkCommandV1,
    ) {
        if let Err(error) = cmd.validate() {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::InvalidPayload,
                false,
                format!("invalid Fork payload: {error}"),
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        if cmd.branch_name.len() > 128 {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::InvalidPayload,
                false,
                "branch_name exceeds the persistence catalog limit of 128 bytes",
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        match self.state {
            SimState::Running | SimState::Stepping => {
                let reply = self.error_reply(
                    &request,
                    SimStatus::Rejected,
                    SimErrorCode::InvalidState,
                    false,
                    "restore/fork requires the paused state",
                );
                self.respond_now(&request, reply_tx, reply);
                return;
            }
            SimState::Restoring => {
                let reply = self.error_reply(
                    &request,
                    SimStatus::Rejected,
                    SimErrorCode::Busy,
                    true,
                    "cannot restore/fork while restoring",
                );
                self.respond_now(&request, reply_tx, reply);
                return;
            }
            _ => {}
        }
        if self.persistence.is_none() {
            let reply = self.error_reply(
                &request,
                SimStatus::Rejected,
                SimErrorCode::CheckpointUnavailable,
                false,
                "checkpoint persistence is not implemented by the stage-3 scheduler host",
            );
            self.respond_now(&request, reply_tx, reply);
            return;
        }
        let old_state = self.state;
        let old_tick = self.tick_u64();
        self.state = SimState::Restoring;
        let loaded: Result<(Simulation, BranchId), SimErrorV1> = (|| {
            let persistence = self.persistence.as_ref().expect("checked above");
            let manifest = persistence
                .repo
                .load_manifest(cmd.checkpoint_id)
                .map_err(|error| {
                    persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable)
                })?;
            if manifest.world_id != self.world_id {
                return Err(protocol_error(
                    SimErrorCode::CheckpointUnavailable,
                    false,
                    "checkpoint belongs to a different world",
                ));
            }
            if manifest.snapshot_schema_version != vitagene_protocol::V2_SCHEMA_VERSION {
                return Err(protocol_error(
                    SimErrorCode::PersistenceFailure,
                    false,
                    format!(
                        "fork requires a v2 snapshot (checkpoint schema v{})",
                        manifest.snapshot_schema_version
                    ),
                ));
            }
            let snapshot = persistence
                .repo
                .load_checkpoint_v2(cmd.checkpoint_id)
                .map_err(|error| {
                    persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable)
                })?;
            let restored = Simulation::from_snapshot_v2(&snapshot).map_err(|error| {
                protocol_error(
                    SimErrorCode::PersistenceFailure,
                    false,
                    format!("fork restore failed: {error}"),
                )
            })?;
            let existing: BTreeSet<BranchId> = persistence
                .repo
                .list_branches()
                .map_err(|error| {
                    persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable)
                })?
                .into_iter()
                .map(|branch| branch.id)
                .collect();
            let new_branch_id = derive_fork_branch_id(
                self.world_id,
                self.branch_id,
                cmd.checkpoint_id,
                &cmd.branch_name,
                &existing,
            );
            persistence
                .repo
                .create_branch(new_branch_id, &cmd.branch_name, Some(cmd.checkpoint_id))
                .map_err(|error| {
                    persistence_error_to_sim(&error, SimErrorCode::CheckpointUnavailable)
                })?;
            Ok((restored, new_branch_id))
        })();
        match loaded {
            Ok((restored, new_branch_id)) => {
                self.sim = restored;
                self.branch_id = new_branch_id;
                self.state = SimState::Paused;
                self.world_epoch = self.world_epoch.saturating_add(1);
                self.revision = self.revision.saturating_add(1);
                self.clear_session_state();
                self.sync_identity();
                self.push_state_event(SimState::Paused);
                let tick = self.tick_u64();
                let mut reply = self.result_reply(
                    &request,
                    SimStatus::Completed,
                    SimReplyResultV1::Fork(ForkResultV1 {
                        checkpoint_id: cmd.checkpoint_id,
                        branch_id: self.branch_id,
                        world_epoch: self.world_epoch,
                        tick,
                        revision: self.revision,
                    }),
                );
                reply.accepted_at_tick = Some(old_tick);
                reply.applied_at_tick = Some(tick);
                reply.effective_from_tick = Some(tick);
                self.respond_now(&request, reply_tx, reply);
            }
            Err(error) => {
                self.state = old_state;
                let ticket = self.tick_u64();
                let mut reply = self.base_reply(&request, SimStatus::Failed);
                reply.accepted_at_tick = Some(old_tick);
                reply.applied_at_tick = Some(ticket);
                reply.body = SimReplyBodyV1::Error(error);
                self.respond_now(&request, reply_tx, reply);
            }
        }
    }

    fn encode_checkpoint_cursor(
        &self,
        branch_id: BranchId,
        tick: u64,
        checkpoint_id: CheckpointId,
    ) -> Vec<u8> {
        let mut out = Vec::with_capacity(CHECKPOINT_CURSOR_LEN);
        out.extend_from_slice(CHECKPOINT_CURSOR_MAGIC);
        out.extend_from_slice(branch_id.as_bytes());
        out.extend_from_slice(&self.world_epoch.to_le_bytes());
        out.extend_from_slice(&tick.to_le_bytes());
        out.extend_from_slice(checkpoint_id.as_digest().as_bytes());
        out
    }

    fn parse_checkpoint_cursor(
        &self,
        cursor: &[u8],
        branch_id: BranchId,
    ) -> Result<(u64, CheckpointId), SimErrorV1> {
        if cursor.len() != CHECKPOINT_CURSOR_LEN || &cursor[0..4] != CHECKPOINT_CURSOR_MAGIC {
            return Err(invalid_payload("invalid GetCheckpoints cursor"));
        }
        if &cursor[4..20] != branch_id.as_bytes().as_slice() {
            return Err(protocol_error(
                SimErrorCode::StaleSnapshot,
                true,
                "GetCheckpoints cursor does not match the branch",
            ));
        }
        let epoch = read_u64_le(cursor, 20)?;
        if epoch != self.world_epoch {
            return Err(protocol_error(
                SimErrorCode::StaleSnapshot,
                true,
                "GetCheckpoints cursor does not match the world epoch",
            ));
        }
        let tick = read_u64_le(cursor, 28)?;
        let id_bytes: [u8; 32] = cursor[36..68]
            .try_into()
            .map_err(|_| invalid_payload("invalid GetCheckpoints cursor id"))?;
        Ok((tick, CheckpointId::from_bytes(id_bytes)))
    }

    fn query_checkpoints(
        &self,
        query: &vitagene_protocol::sim::GetCheckpointsQueryV1,
    ) -> Result<SimReplyResultV1, SimErrorV1> {
        query
            .page
            .validate()
            .map_err(|error| invalid_payload(format!("invalid page: {error}")))?;
        let Some(persistence) = self.persistence.as_ref() else {
            return Err(not_found(
                "checkpoint catalog is not implemented by the stage-3 scheduler host",
            ));
        };
        let filter = CheckpointFilter {
            branch_id: Some(query.branch_id),
            ..CheckpointFilter::default()
        };
        let rows = persistence
            .repo
            .list_checkpoints(&filter)
            .map_err(|error| persistence_error_to_sim(&error, SimErrorCode::NotFound))?;
        let mut summaries = Vec::with_capacity(rows.len());
        for row in rows {
            let manifest = persistence
                .repo
                .load_manifest(row.id)
                .map_err(|error| persistence_error_to_sim(&error, SimErrorCode::NotFound))?;
            let label = persistence.labels.get(&row.id).cloned();
            let summary = CheckpointSummaryV1::from_manifest(&manifest, label, row.pinned)
                .map_err(|error| {
                    protocol_error(
                        SimErrorCode::PersistenceFailure,
                        false,
                        format!("invalid checkpoint summary: {error}"),
                    )
                })?;
            summaries.push(summary);
        }
        summaries.sort_by_key(|summary| (summary.tick, summary.checkpoint_id));
        let after = match &query.page.cursor {
            Some(cursor) => Some(self.parse_checkpoint_cursor(cursor, query.branch_id)?),
            None => None,
        };
        if let Some((after_tick, after_id)) = after {
            summaries
                .retain(|summary| (summary.tick, summary.checkpoint_id) > (after_tick, after_id));
        }
        let limit = query.page.limit as usize;
        let has_more = summaries.len() > limit;
        if has_more {
            summaries.truncate(limit);
        }
        let next_cursor = if has_more {
            summaries.last().map(|last| {
                self.encode_checkpoint_cursor(query.branch_id, last.tick, last.checkpoint_id)
            })
        } else {
            None
        };
        let list = CheckpointListV1 {
            branch_id: query.branch_id,
            checkpoints: summaries,
            next_cursor,
        };
        list.validate()
            .map_err(|error| invalid_payload(format!("invalid CheckpointListV1: {error}")))?;
        Ok(SimReplyResultV1::Checkpoints(list))
    }

    fn query_checkpoint(
        &self,
        checkpoint_id: CheckpointId,
    ) -> Result<SimReplyResultV1, SimErrorV1> {
        let Some(persistence) = self.persistence.as_ref() else {
            return Err(protocol_error(
                SimErrorCode::CheckpointUnavailable,
                false,
                "checkpoint persistence is not implemented by the stage-3 scheduler host",
            ));
        };
        let row = persistence
            .repo
            .catalog()
            .checkpoint_row(checkpoint_id)
            .map_err(|error| persistence_error_to_sim(&error, SimErrorCode::NotFound))?
            .ok_or_else(|| not_found(format!("checkpoint {checkpoint_id} not found")))?;
        if row.status != CheckpointStatus::Committed {
            return Err(protocol_error(
                SimErrorCode::CheckpointUnavailable,
                false,
                format!("checkpoint {checkpoint_id} is pruned"),
            ));
        }
        let manifest = persistence
            .repo
            .load_manifest(checkpoint_id)
            .map_err(|error| persistence_error_to_sim(&error, SimErrorCode::NotFound))?;
        let label = persistence.labels.get(&checkpoint_id).cloned();
        let summary =
            CheckpointSummaryV1::from_manifest(&manifest, label, row.pinned).map_err(|error| {
                protocol_error(
                    SimErrorCode::PersistenceFailure,
                    false,
                    format!("invalid checkpoint summary: {error}"),
                )
            })?;
        Ok(SimReplyResultV1::Checkpoint(Box::new(summary)))
    }

    fn query_job(&self, job_id: JobId) -> Result<SimReplyResultV1, SimErrorV1> {
        let Some(persistence) = self.persistence.as_ref() else {
            return Err(not_found(
                "checkpoint jobs are not implemented by the stage-3 scheduler host",
            ));
        };
        let status = persistence
            .jobs
            .get(&job_id.as_u64())
            .cloned()
            .ok_or_else(|| not_found(format!("job {} not found", job_id.as_u64())))?;
        Ok(SimReplyResultV1::Job(status))
    }

    fn control_state(&self) -> ControlStateV1 {
        ControlStateV1 {
            state: self.state,
            tick: self.tick_u64(),
            speed_numerator: self.speed_numerator,
            speed_denominator: self.speed_denominator,
        }
    }

    fn build_step_reply(
        &self,
        pending: &PendingStep,
        stop_reason: StepStopReasonV1,
        status: SimStatus,
    ) -> SimReplyV1 {
        let tick = self.tick_u64();
        let mut reply = self.result_reply(
            &pending.request,
            status,
            SimReplyResultV1::Step(StepResultV1 {
                requested_count: pending.requested,
                completed_count: pending.completed,
                stop_reason,
                tick,
                state: self.state,
            }),
        );
        reply.accepted_at_tick = Some(pending.accepted_tick);
        reply.applied_at_tick = Some(tick);
        reply.effective_from_tick = Some(tick);
        reply
    }

    fn check_snapshot(&self, snapshot: &SnapshotRefV1) -> Result<(), SimErrorV1> {
        snapshot
            .validate()
            .map_err(|error| invalid_payload(format!("invalid SnapshotRefV1: {error}")))?;
        let tick = self.tick_u64();
        if snapshot.world_epoch != self.world_epoch
            || snapshot.branch_id != self.branch_id
            || snapshot.tick != tick
            || snapshot.revision != self.revision
            || snapshot.snapshot_token.is_some()
        {
            return Err(protocol_error(
                SimErrorCode::StaleSnapshot,
                true,
                format!(
                    "snapshot does not match committed state (tick {tick}, revision {})",
                    self.revision
                ),
            ));
        }
        Ok(())
    }

    fn handle_query(&mut self, query: SimQueryV1) -> Result<SimReplyResultV1, SimErrorV1> {
        match query {
            SimQueryV1::GetCapabilities => Ok(SimReplyResultV1::Capabilities(CapabilitiesV1::v1())),
            SimQueryV1::GetWorldSummary(q) => {
                self.check_snapshot(&q.snapshot)?;
                let (median_birth_depth_q16_16, max_birth_depth) = self.birth_depth_stats();
                Ok(SimReplyResultV1::WorldSummary(WorldSummaryV1 {
                    snapshot: self.current_snapshot(),
                    world_id: self.world_id,
                    state: self.state,
                    cell_count: self.sim.cells().len() as u64,
                    bond_count: self.sim.bonds().len() as u64,
                    genome_count: self.sim.genomes().len() as u64,
                    median_birth_depth_q16_16,
                    max_birth_depth,
                }))
            }
            SimQueryV1::GetCell(q) => {
                self.check_snapshot(&q.snapshot)?;
                let cell = self
                    .sim
                    .cells()
                    .get(CellId::new(q.cell_id))
                    .ok_or_else(|| not_found(format!("cell {} not found", q.cell_id)))?;
                let genome = self
                    .genome_ref(cell.genome)
                    .ok_or_else(|| internal_error("cell references a missing genome"))?;
                let bond_ids: Vec<u64> = self
                    .sim
                    .bonds()
                    .iter()
                    .filter(|(_, bond)| bond.contains(cell.id))
                    .map(|(bond_id, _)| bond_id.raw())
                    .take(SIM_MAX_CELL_BONDS)
                    .collect();
                let details = CellDetailsV1 {
                    snapshot: self.current_snapshot(),
                    cell_id: cell.id.raw(),
                    genome,
                    x_q16_16: cell.position.x.raw(),
                    y_q16_16: cell.position.y.raw(),
                    vx_q16_16: cell.velocity.x.raw(),
                    vy_q16_16: cell.velocity.y.raw(),
                    // The v1 vertical slice has no cell orientation state;
                    // the DTO field is emitted as canonical zero.
                    orientation_q16_16: 0,
                    radius_q16_16: cell.radius.raw(),
                    energy_q16_16: cell.energy_raw,
                    integrity_q16_16: cell.membrane_integrity_raw,
                    // No phenotype expression scalar exists in the v1 cell
                    // model; the DTO field is emitted as canonical zero.
                    phenotype_q16_16: 0,
                    age_ticks: cell.age_at(self.sim.tick()),
                    birth_depth: cell.birth_depth,
                    bond_ids,
                };
                details
                    .validate()
                    .map_err(|error| invalid_payload(format!("invalid CellDetailsV1: {error}")))?;
                Ok(SimReplyResultV1::Cell(details))
            }
            SimQueryV1::GetCells(q) => {
                q.page
                    .validate()
                    .map_err(|error| invalid_payload(format!("invalid page: {error}")))?;
                if let Some(bounds) = q.bounds {
                    bounds
                        .validate()
                        .map_err(|error| invalid_payload(format!("invalid bounds: {error}")))?;
                }
                self.check_snapshot(&q.snapshot)?;
                let after_cell_id = match &q.page.cursor {
                    Some(cursor) => self.parse_cells_cursor(cursor, q.bounds)?,
                    None => 0,
                };
                let limit = q.page.limit as usize;
                let mut cells: Vec<CellSummaryV1> = Vec::new();
                let mut has_more = false;
                for cell in self.sim.cells().iter() {
                    if cell.id.raw() <= after_cell_id {
                        continue;
                    }
                    if let Some(bounds) = q.bounds {
                        let x = cell.position.x.raw();
                        let y = cell.position.y.raw();
                        if x < bounds.min_x_q16_16
                            || x > bounds.max_x_q16_16
                            || y < bounds.min_y_q16_16
                            || y > bounds.max_y_q16_16
                        {
                            continue;
                        }
                    }
                    if cells.len() >= limit {
                        has_more = true;
                        break;
                    }
                    let genome = self
                        .genome_ref(cell.genome)
                        .ok_or_else(|| internal_error("cell references a missing genome"))?;
                    cells.push(CellSummaryV1 {
                        cell_id: cell.id.raw(),
                        genome,
                        x_q16_16: cell.position.x.raw(),
                        y_q16_16: cell.position.y.raw(),
                        radius_q16_16: cell.radius.raw(),
                        energy_q16_16: cell.energy_raw,
                        kind: 0,
                        visual_flags: 0,
                        birth_depth: cell.birth_depth,
                    });
                }
                let next_cursor = if has_more {
                    cells
                        .last()
                        .map(|cell| self.encode_cells_cursor(cell.cell_id, q.bounds))
                } else {
                    None
                };
                let page = CellPageResultV1 {
                    snapshot: self.current_snapshot(),
                    cells,
                    next_cursor,
                };
                page.validate().map_err(|error| {
                    invalid_payload(format!("invalid CellPageResultV1: {error}"))
                })?;
                Ok(SimReplyResultV1::Cells(page))
            }
            SimQueryV1::GetGenome(q) => {
                let genome_bytes = self
                    .find_genome_bytes(&q.genome)
                    .ok_or_else(|| not_found("genome not found in interned store"))?;
                let result = GenomeResultV1 {
                    genome: q.genome.clone(),
                    genome_bytes,
                };
                result
                    .validate()
                    .map_err(|error| invalid_payload(format!("invalid GenomeResultV1: {error}")))?;
                Ok(SimReplyResultV1::Genome(result))
            }
            SimQueryV1::DisassembleGenome(q) => {
                let genome_bytes = self
                    .find_genome_bytes(&q.genome)
                    .ok_or_else(|| not_found("genome not found in interned store"))?;
                let genome = Genome::decode(&genome_bytes).map_err(|error| {
                    protocol_error(
                        SimErrorCode::InvalidGenome,
                        false,
                        format!("stored genome failed to decode: {error}"),
                    )
                })?;
                let flattened: Vec<_> = genome
                    .genes
                    .iter()
                    .flat_map(|gene| gene.instructions.iter().copied())
                    .collect();
                let text = vitagene_genome::disassemble(&genome);
                let parsed = parse_disassembly_lines(&text);
                let mut instructions = Vec::with_capacity(flattened.len());
                for (index, instruction) in flattened.iter().enumerate() {
                    let (mnemonic, operands) = match parsed.get(index) {
                        Some((mnemonic, operands)) => (
                            truncate_utf8(mnemonic, SIM_MAX_MNEMONIC_BYTES),
                            truncate_utf8(operands, SIM_MAX_OPERANDS_BYTES),
                        ),
                        None => (
                            instruction
                                .opcode()
                                .map(|opcode| opcode.mnemonic().to_owned())
                                .unwrap_or_else(|| ".word".to_owned()),
                            String::new(),
                        ),
                    };
                    let mnemonic = if mnemonic.is_empty() {
                        ".word".to_owned()
                    } else {
                        mnemonic
                    };
                    let address = u32::try_from(index.saturating_mul(4)).unwrap_or(u32::MAX);
                    instructions.push(DisassemblyInstructionV1 {
                        address,
                        raw_word: instruction.word(),
                        mnemonic,
                        operands,
                    });
                }
                let result = DisassemblyResultV1 {
                    genome: q.genome,
                    instructions,
                };
                result.validate().map_err(|error| {
                    invalid_payload(format!("invalid DisassemblyResultV1: {error}"))
                })?;
                Ok(SimReplyResultV1::Disassembly(result))
            }
            SimQueryV1::GetCheckpoints(q) => self.query_checkpoints(&q),
            SimQueryV1::GetCheckpoint(q) => self.query_checkpoint(q.checkpoint_id),
            SimQueryV1::GetJob(q) => self.query_job(q.job_id),
            SimQueryV1::GetTrace(q) => {
                q.page
                    .validate()
                    .map_err(|error| invalid_payload(format!("invalid page: {error}")))?;
                let Some(subscription) = self.trace_subscriptions.get(&q.subscription_id.as_u64())
                else {
                    return Err(not_found("unknown trace subscription"));
                };
                let after_sequence = match &q.page.cursor {
                    Some(cursor) => self.parse_trace_cursor(cursor, q.subscription_id)?,
                    None => 0,
                };
                let limit = q.page.limit as usize;
                let mut entries: Vec<TraceEntryV1> = Vec::new();
                let mut iter = subscription
                    .ring
                    .iter()
                    .filter(|entry| entry.sequence > after_sequence);
                for entry in iter.by_ref().take(limit) {
                    entries.push(entry.clone());
                }
                let has_more = iter.next().is_some();
                let next_cursor = if has_more {
                    entries
                        .last()
                        .map(|entry| self.encode_trace_cursor(q.subscription_id, entry.sequence))
                } else {
                    None
                };
                let page = TracePageV1 {
                    subscription_id: q.subscription_id,
                    world_epoch: self.world_epoch,
                    branch_id: self.branch_id,
                    capacity: subscription.capacity,
                    dropped_count: subscription.dropped_count,
                    entries,
                    next_cursor,
                };
                page.validate()
                    .map_err(|error| invalid_payload(format!("invalid TracePageV1: {error}")))?;
                Ok(SimReplyResultV1::TracePage(page))
            }
        }
    }

    fn encode_trace_cursor(&self, subscription_id: SubscriptionId, after_sequence: u64) -> Vec<u8> {
        let mut out = Vec::with_capacity(44);
        out.extend_from_slice(b"VGT1");
        out.extend_from_slice(&subscription_id.as_u64().to_le_bytes());
        out.extend_from_slice(&self.world_epoch.to_le_bytes());
        out.extend_from_slice(self.branch_id.as_bytes());
        out.extend_from_slice(&after_sequence.to_le_bytes());
        out
    }

    fn parse_trace_cursor(
        &self,
        cursor: &[u8],
        subscription_id: SubscriptionId,
    ) -> Result<u64, SimErrorV1> {
        if cursor.len() != 44 || &cursor[0..4] != b"VGT1" {
            return Err(invalid_payload("invalid GetTrace cursor"));
        }
        let stored_subscription = read_u64_le(cursor, 4)?;
        let stored_epoch = read_u64_le(cursor, 12)?;
        let stored_branch = &cursor[20..36];
        let after_sequence = read_u64_le(cursor, 36)?;
        if stored_subscription != subscription_id.as_u64()
            || stored_epoch != self.world_epoch
            || stored_branch != self.branch_id.as_bytes().as_slice()
        {
            return Err(protocol_error(
                SimErrorCode::StaleSnapshot,
                true,
                "GetTrace cursor does not match the subscription, epoch or branch",
            ));
        }
        Ok(after_sequence)
    }

    fn birth_depth_stats(&self) -> (Option<i64>, u32) {
        let mut depths: Vec<u32> = self
            .sim
            .cells()
            .iter()
            .map(|cell| cell.birth_depth)
            .collect();
        depths.sort_unstable();
        let median = if depths.is_empty() {
            None
        } else if depths.len() % 2 == 1 {
            Some(i64::from(depths[depths.len() / 2]) * 65_536)
        } else {
            let left = i64::from(depths[depths.len() / 2 - 1]);
            let right = i64::from(depths[depths.len() / 2]);
            Some((left + right) * 32_768)
        };
        let max = depths.last().copied().unwrap_or(0);
        (median, max)
    }

    fn genome_ref(&self, genome_id: GenomeId) -> Option<GenomeRefV1> {
        let bytes = self.sim.genomes().get_bytes(genome_id)?;
        let isa_version = u32::from(ISA_VERSION);
        let digest = ProtocolGenomeV1::compute_genome_hash(isa_version, bytes);
        Some(GenomeRefV1::new(isa_version, digest))
    }

    fn find_genome_bytes(&self, genome: &GenomeRefV1) -> Option<Vec<u8>> {
        let isa_version = u32::from(ISA_VERSION);
        if genome.isa_version != isa_version {
            return None;
        }
        for (_, bytes) in self.sim.genomes().iter_bytes() {
            let digest = ProtocolGenomeV1::compute_genome_hash(isa_version, bytes);
            if digest == genome.digest {
                return Some(bytes.to_vec());
            }
        }
        None
    }

    fn encode_cells_cursor(&self, last_cell_id: u64, bounds: Option<CellBoundsV1>) -> Vec<u8> {
        let mut out = Vec::with_capacity(53);
        out.extend_from_slice(b"VGC1");
        out.extend_from_slice(&last_cell_id.to_le_bytes());
        out.extend_from_slice(&self.tick_u64().to_le_bytes());
        out.extend_from_slice(&self.revision.to_le_bytes());
        out.extend_from_slice(&self.world_epoch.to_le_bytes());
        match bounds {
            Some(bounds) => {
                out.push(1);
                for value in [
                    bounds.min_x_q16_16,
                    bounds.min_y_q16_16,
                    bounds.max_x_q16_16,
                    bounds.max_y_q16_16,
                ] {
                    out.extend_from_slice(&value.to_le_bytes());
                }
            }
            None => out.push(0),
        }
        out
    }

    fn parse_cells_cursor(
        &self,
        cursor: &[u8],
        request_bounds: Option<CellBoundsV1>,
    ) -> Result<u64, SimErrorV1> {
        if cursor.len() < 37 || &cursor[0..4] != b"VGC1" {
            return Err(invalid_payload("invalid GetCells cursor"));
        }
        let last_cell_id = read_u64_le(cursor, 4)?;
        let tick = read_u64_le(cursor, 12)?;
        let revision = read_u64_le(cursor, 20)?;
        let world_epoch = read_u64_le(cursor, 28)?;
        let bounds_tag = cursor[36];
        let (stored_bounds, expected_len) = match bounds_tag {
            0 => (None, 37),
            1 => {
                let min_x = read_i32_le(cursor, 37)?;
                let min_y = read_i32_le(cursor, 41)?;
                let max_x = read_i32_le(cursor, 45)?;
                let max_y = read_i32_le(cursor, 49)?;
                (
                    Some(CellBoundsV1 {
                        min_x_q16_16: min_x,
                        min_y_q16_16: min_y,
                        max_x_q16_16: max_x,
                        max_y_q16_16: max_y,
                    }),
                    53,
                )
            }
            _ => return Err(invalid_payload("invalid GetCells cursor bounds tag")),
        };
        if cursor.len() != expected_len {
            return Err(invalid_payload("invalid GetCells cursor length"));
        }
        if world_epoch != self.world_epoch
            || tick != self.tick_u64()
            || revision != self.revision
            || stored_bounds != request_bounds
        {
            return Err(protocol_error(
                SimErrorCode::StaleSnapshot,
                true,
                "GetCells cursor does not match the current snapshot or filter",
            ));
        }
        Ok(last_cell_id)
    }

    fn running_tick(&mut self) {
        if let Err(error) = self.sim.step() {
            let error = internal_error(format!("simulation step failed: {error}"));
            self.state = SimState::Error;
            self.push_state_event(SimState::Error);
            self.push_simulation_error(&error);
            if self.subscription.is_some() {
                self.publish_frame(SimState::Error);
            }
            return;
        }
        self.revision = self.revision.saturating_add(1);
        let breakpoint_hit = self.commit_completed_tick();
        if breakpoint_hit {
            // Breakpoints stop the world only on the boundary of a completed
            // base tick; the tick itself always ran to completion above.
            self.state = SimState::Paused;
            self.push_state_event(SimState::Paused);
            if self.subscription.is_some() {
                self.publish_frame(SimState::Paused);
            }
        }
    }

    fn step_pending_once(&mut self) {
        if self.pending_step.is_none() {
            self.state = SimState::Paused;
            return;
        }
        if let Err(error) = self.sim.step() {
            let error = internal_error(format!("simulation step failed: {error}"));
            self.fail_pending_step(error);
            return;
        }
        self.revision = self.revision.saturating_add(1);
        let breakpoint_hit = self.commit_completed_tick();
        let (done, stop_reason) = match self.pending_step.as_mut() {
            Some(pending) => {
                pending.completed = pending.completed.saturating_add(1);
                if pending.completed >= pending.requested {
                    (true, StepStopReasonV1::Completed)
                } else if breakpoint_hit {
                    (true, StepStopReasonV1::Breakpoint)
                } else {
                    (false, StepStopReasonV1::Completed)
                }
            }
            None => (true, StepStopReasonV1::Completed),
        };
        if done {
            self.finish_pending_step(stop_reason, SimStatus::Completed);
        }
    }

    fn finish_pending_step(&mut self, stop_reason: StepStopReasonV1, status: SimStatus) {
        let Some(pending) = self.pending_step.take() else {
            return;
        };
        self.state = SimState::Paused;
        self.push_state_event(SimState::Paused);
        self.publish_frame(SimState::Paused);
        let reply = self.build_step_reply(&pending, stop_reason, status);
        self.cache_insert(&pending.request, &reply);
        let _ = pending.reply.try_send(reply);
    }

    fn fail_pending_step(&mut self, error: SimErrorV1) {
        let Some(pending) = self.pending_step.take() else {
            return;
        };
        self.state = SimState::Error;
        self.push_state_event(SimState::Error);
        self.push_simulation_error(&error);
        let tick = self.tick_u64();
        let mut reply = self.error_reply(
            &pending.request,
            SimStatus::Failed,
            error.code,
            error.retryable,
            error.detail,
        );
        reply.accepted_at_tick = Some(pending.accepted_tick);
        reply.applied_at_tick = Some(tick);
        self.cache_insert(&pending.request, &reply);
        let _ = pending.reply.try_send(reply);
        if self.subscription.is_some() {
            self.publish_frame(SimState::Error);
        }
    }
}

fn persistence_error_to_sim(error: &PersistenceError, missing_code: SimErrorCode) -> SimErrorV1 {
    match error {
        PersistenceError::CheckpointNotFound { .. } | PersistenceError::BranchNotFound { .. } => {
            protocol_error(missing_code, false, error.to_string())
        }
        PersistenceError::CheckpointPruned { id } => protocol_error(
            SimErrorCode::CheckpointUnavailable,
            false,
            format!("checkpoint {id} is pruned"),
        ),
        PersistenceError::QuotaExceeded { .. } => {
            protocol_error(SimErrorCode::QuotaExceeded, false, error.to_string())
        }
        PersistenceError::SizeLimitExceeded { .. } => {
            protocol_error(SimErrorCode::NoSpace, false, error.to_string())
        }
        PersistenceError::StaleHead { .. } => {
            protocol_error(SimErrorCode::PersistenceFailure, true, error.to_string())
        }
        PersistenceError::InvalidRequest(_) => {
            protocol_error(SimErrorCode::InvalidArgument, false, error.to_string())
        }
        _ => protocol_error(SimErrorCode::PersistenceFailure, false, error.to_string()),
    }
}

fn derive_fork_branch_id(
    world_id: WorldId,
    source_branch_id: BranchId,
    checkpoint_id: CheckpointId,
    branch_name: &str,
    existing: &BTreeSet<BranchId>,
) -> BranchId {
    let mut nonce = 0u64;
    loop {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"vitagene-fork-branch-v1");
        hasher.update(world_id.as_bytes());
        hasher.update(source_branch_id.as_bytes());
        hasher.update(checkpoint_id.as_digest().as_bytes());
        hasher.update(branch_name.as_bytes());
        hasher.update(&nonce.to_le_bytes());
        let hash = hasher.finalize();
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&hash.as_bytes()[..16]);
        let candidate = BranchId::from_bytes(bytes);
        if candidate != source_branch_id && !existing.contains(&candidate) {
            return candidate;
        }
        nonce = nonce.saturating_add(1);
    }
}

fn read_u64_le(bytes: &[u8], offset: usize) -> Result<u64, SimErrorV1> {
    let slice = bytes
        .get(offset..offset + 8)
        .ok_or_else(|| invalid_payload("truncated cursor"))?;
    let array: [u8; 8] = slice
        .try_into()
        .map_err(|_| invalid_payload("truncated cursor"))?;
    Ok(u64::from_le_bytes(array))
}

fn read_i32_le(bytes: &[u8], offset: usize) -> Result<i32, SimErrorV1> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| invalid_payload("truncated cursor"))?;
    let array: [u8; 4] = slice
        .try_into()
        .map_err(|_| invalid_payload("truncated cursor"))?;
    Ok(i32::from_le_bytes(array))
}

fn parse_disassembly_lines(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.ends_with(':')
            || trimmed == "END"
            || trimmed.starts_with("CONST ")
            || trimmed.starts_with("NONCODING ")
            || trimmed.starts_with("GENE ")
        {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let mnemonic = parts.next().unwrap_or_default().to_owned();
        let operands = parts.next().unwrap_or_default().trim().to_owned();
        out.push((mnemonic, operands));
    }
    out
}

fn is_speed_command(request: &SimRequestV1) -> bool {
    matches!(
        request.message,
        SimRequestMessageV1::Command(SimCommandV1::SetSpeed(_))
    )
}

fn is_subscribe_frames_command(request: &SimRequestV1) -> bool {
    matches!(
        request.message,
        SimRequestMessageV1::Command(SimCommandV1::SubscribeFrames(_))
    )
}

mod host_v2;
mod host_v2_queries;
pub use host_v2::{
    CAP_ALL, CAP_INTERVENTION, CAP_INTERVENTION_EXECUTE, CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT,
    CAP_INTERVENTION_EXECUTE_INJECT_GENOME, CAP_INTERVENTION_EXECUTE_REPLACE_GENOME,
    CAP_INTERVENTION_PROPOSE, CAP_INTERVENTION_WILDCARD, QUOTA_SCOPE_ACTOR_PREFIX,
    QUOTA_UNIT_REQUEST_COUNT, TrustedUiContext,
};

#[cfg(test)]
#[path = "host_persistence_tests.rs"]
mod persistence_tests;
#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "host/host_v2_queries_tests.rs"]
mod v2_query_tests;
#[cfg(test)]
#[path = "host_v2_tests.rs"]
mod v2_tests;

fn host_worker(mut core: HostCore, rx: Receiver<HostMessage>) {
    let mut next_tick_at: Option<Instant> = None;
    let mut next_frame_at: Option<Instant> = None;

    loop {
        match core.state {
            SimState::Paused | SimState::Error | SimState::Restoring => {
                next_tick_at = None;
                next_frame_at = None;
                match rx.recv() {
                    Ok(HostMessage::Request { request, reply }) => {
                        core.handle_request(*request, reply);
                        core.pump_pending_saves();
                        if core.state == SimState::Running {
                            let now = Instant::now();
                            next_tick_at = Some(now + core.tick_period());
                            next_frame_at = core.frame_period().map(|period| now + period);
                        }
                    }
                    Ok(HostMessage::RequestV2 {
                        request,
                        trusted_ui,
                        reply,
                    }) => {
                        core.handle_request_v2(*request, trusted_ui, reply);
                        core.pump_pending_saves();
                        if core.state == SimState::Running {
                            let now = Instant::now();
                            next_tick_at = Some(now + core.tick_period());
                            next_frame_at = core.frame_period().map(|period| now + period);
                        }
                    }
                    Ok(HostMessage::RequestV2Query { request, reply }) => {
                        core.handle_request_v2_query(*request, reply);
                        core.pump_pending_saves();
                    }
                    Ok(HostMessage::Admin { call }) => {
                        core.handle_admin(call);
                        core.pump_pending_saves();
                    }
                    Ok(HostMessage::Shutdown) | Err(_) => break,
                }
            }
            SimState::Stepping => {
                next_tick_at = None;
                next_frame_at = None;
                match rx.try_recv() {
                    Ok(HostMessage::Request { request, reply }) => {
                        core.handle_request(*request, reply);
                        core.pump_pending_saves();
                        if core.state == SimState::Running {
                            let now = Instant::now();
                            next_tick_at = Some(now + core.tick_period());
                            next_frame_at = core.frame_period().map(|period| now + period);
                        }
                    }
                    Ok(HostMessage::RequestV2 {
                        request,
                        trusted_ui,
                        reply,
                    }) => {
                        core.handle_request_v2(*request, trusted_ui, reply);
                        core.pump_pending_saves();
                        if core.state == SimState::Running {
                            let now = Instant::now();
                            next_tick_at = Some(now + core.tick_period());
                            next_frame_at = core.frame_period().map(|period| now + period);
                        }
                    }
                    Ok(HostMessage::RequestV2Query { request, reply }) => {
                        core.handle_request_v2_query(*request, reply);
                        core.pump_pending_saves();
                    }
                    Ok(HostMessage::Admin { call }) => {
                        core.handle_admin(call);
                        core.pump_pending_saves();
                    }
                    Ok(HostMessage::Shutdown) | Err(TryRecvError::Disconnected) => break,
                    Err(TryRecvError::Empty) => core.step_pending_once(),
                }
            }
            SimState::Running => {
                let now = Instant::now();
                let mut wake = next_tick_at.unwrap_or(now);
                if let Some(frame_at) = next_frame_at
                    && frame_at < wake
                {
                    wake = frame_at;
                }
                if wake > now {
                    match rx.recv_timeout(wake.saturating_duration_since(now)) {
                        Ok(HostMessage::Request { request, reply }) => {
                            let speed = is_speed_command(&request);
                            let subscribe = is_subscribe_frames_command(&request);
                            core.handle_request(*request, reply);
                            core.pump_pending_saves();
                            if core.state != SimState::Running {
                                next_tick_at = None;
                                next_frame_at = None;
                            } else {
                                let now = Instant::now();
                                if speed {
                                    next_tick_at = Some(now + core.tick_period());
                                }
                                if subscribe {
                                    next_frame_at = core.frame_period().map(|period| now + period);
                                }
                            }
                            continue;
                        }
                        Ok(HostMessage::RequestV2 {
                            request,
                            trusted_ui,
                            reply,
                        }) => {
                            core.handle_request_v2(*request, trusted_ui, reply);
                            core.pump_pending_saves();
                            if core.state != SimState::Running {
                                next_tick_at = None;
                                next_frame_at = None;
                            }
                            continue;
                        }
                        Ok(HostMessage::RequestV2Query { request, reply }) => {
                            core.handle_request_v2_query(*request, reply);
                            core.pump_pending_saves();
                            if core.state != SimState::Running {
                                next_tick_at = None;
                                next_frame_at = None;
                            }
                            continue;
                        }
                        Ok(HostMessage::Admin { call }) => {
                            core.handle_admin(call);
                            core.pump_pending_saves();
                            continue;
                        }
                        Ok(HostMessage::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                } else {
                    match rx.try_recv() {
                        Ok(HostMessage::Request { request, reply }) => {
                            let speed = is_speed_command(&request);
                            let subscribe = is_subscribe_frames_command(&request);
                            core.handle_request(*request, reply);
                            core.pump_pending_saves();
                            if core.state != SimState::Running {
                                next_tick_at = None;
                                next_frame_at = None;
                            } else {
                                let now = Instant::now();
                                if speed {
                                    next_tick_at = Some(now + core.tick_period());
                                }
                                if subscribe {
                                    next_frame_at = core.frame_period().map(|period| now + period);
                                }
                            }
                            continue;
                        }
                        Ok(HostMessage::RequestV2 {
                            request,
                            trusted_ui,
                            reply,
                        }) => {
                            core.handle_request_v2(*request, trusted_ui, reply);
                            core.pump_pending_saves();
                            if core.state != SimState::Running {
                                next_tick_at = None;
                                next_frame_at = None;
                            }
                            continue;
                        }
                        Ok(HostMessage::RequestV2Query { request, reply }) => {
                            core.handle_request_v2_query(*request, reply);
                            core.pump_pending_saves();
                            if core.state != SimState::Running {
                                next_tick_at = None;
                                next_frame_at = None;
                            }
                            continue;
                        }
                        Ok(HostMessage::Admin { call }) => {
                            core.handle_admin(call);
                            core.pump_pending_saves();
                            continue;
                        }
                        Ok(HostMessage::Shutdown) | Err(TryRecvError::Disconnected) => break,
                        Err(TryRecvError::Empty) => {}
                    }
                }
                if core.state != SimState::Running {
                    next_tick_at = None;
                    next_frame_at = None;
                    continue;
                }
                let now = Instant::now();
                if let Some(tick_at) = next_tick_at
                    && now >= tick_at
                {
                    core.running_tick();
                    if core.state != SimState::Running {
                        next_tick_at = None;
                        next_frame_at = None;
                        continue;
                    }
                    let period = core.tick_period();
                    next_tick_at = Some(
                        if now.saturating_duration_since(tick_at) > period.saturating_mul(2) {
                            now + period
                        } else {
                            tick_at + period
                        },
                    );
                }
                if core.state == SimState::Running {
                    let now = Instant::now();
                    if let Some(frame_at) = next_frame_at
                        && now >= frame_at
                    {
                        if core.subscription.is_some() {
                            core.publish_frame(SimState::Running);
                        }
                        let period = core
                            .frame_period()
                            .unwrap_or_else(|| Duration::from_millis(33));
                        next_frame_at = Some(
                            if now.saturating_duration_since(frame_at) > period.saturating_mul(2) {
                                now + period
                            } else {
                                frame_at + period
                            },
                        );
                    }
                }
            }
        }
    }
}
