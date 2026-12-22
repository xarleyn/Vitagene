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

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError};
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
    KeyframeResultV1, MutationEventV2, MutationKindV2, RestoreCommandV1, RestoreResultV1,
    SIM_MAX_CELL_BONDS, SIM_MAX_DETAIL_BYTES, SIM_MAX_MNEMONIC_BYTES,
    SIM_MAX_MUTATION_EVENT_PARENTS, SIM_MAX_OPERANDS_BYTES, SIM_PROTOCOL_MAJOR_V1,
    SIM_PROTOCOL_MINOR_V1, SaveCommandV1, SetSpeedCommandV1, SimCommandV1, SimErrorCode,
    SimErrorV1, SimEventPayloadV1, SimEventV1, SimFrameV1, SimQueryV1, SimReplyBodyV1,
    SimReplyResultV1, SimReplyV1, SimRequestMessageV1, SimRequestV1, SimState, SimStatus,
    SimulationErrorEventV1, SnapshotRefV1, SpeedResultV1, StateChangedEventV1, StepResultV1,
    StepStopReasonV1, SubscriptionId, TraceDroppedEventV1, TraceEntryV1, TraceFilterV1,
    TraceMemoryDeltaV1, TracePageV1, TraceRegisterDeltaV1, TraceSubscriptionV1, WorldSummaryV1,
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
pub use limits::{CancelToken, HostLimits};
use query_cache::CachedQueryReply;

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
pub const G0_PHOTOTROPH_ASM: &str =
    include_str!("../../../../assets/genomes/reference/g0_phototroph.asm");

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
        &[$(($name, include_str!(concat!("../../../../assets/genomes/reference/", $name, ".asm")))),+]
    };
}

/// Ordered by G-number. Append new entries to preserve both built-in rosters.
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
    "g16_family_hunter",
    "g17_swarm",
    "g18_mimic",
    "g19_needle",
    "g20_ember",
    "g21_sail",
    "g22_skimmer",
    "g23_meadow",
    "g24_bough",
    "g25_grazer",
    "g26_corona",
    "g27_mantle",
    "g28_suture",
    "g29_pulse",
];

/// Repeated slots set founder abundance only. No genome index is consulted after genesis.
pub const LIVING_ROSTER: &[usize] = &[
    13, 13, 6, 3, 4, 8, 5, 9, 13, 13, 7, 1, 0, 10, 3, 11, 3, 14, 8, 5, 6, 7, 6, 15, 9, 12, 0, 3, 7,
    6, 7, 5,
];

/// One full cycle per shoal in the 128-founder scenario.
pub const OPEN_LAGOON_ROSTER: &[usize] = &[
    21, 13, 6, 3, 4, 22, 21, 9, 21, 13, 21, 1, 0, 19, 3, 4, 3, 21, 8, 5, 6, 7, 6, 20, 9, 21, 0, 3,
    7, 6, 7, 5,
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

/// Cumulative host-side losses since spawn. Independent of coalescing in
/// the desktop bridge and excluded from protocol frames, saves and hashes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FramePublicationStats {
    /// Valid frames replaced in the host slot before the reader took them.
    pub overwritten: u64,
    /// Frame IDs allocated but never published due to a build/validation error.
    pub failed: u64,
}

/// Local read-only observations published atomically with a full frame.
#[derive(Debug, Default)]
pub struct LocalObservations {
    pub tick: u64,
    pub gas: Option<Arc<crate::GasReport>>,
    pub chronicle: crate::EvolutionChronicle,
    pub extinction: Option<Arc<crate::ExtinctionReport>>,
    pub seasonal_phase: Option<crate::SeasonalPhase>,
    pub seasonal_toxin_raw: i64,
}

#[derive(Default)]
struct FrameSlot {
    latest: Option<SimFrameV1>,
    observations: Option<Arc<LocalObservations>>,
    stats: FramePublicationStats,
}

struct HostShared {
    watch_extinction: AtomicBool,
    #[cfg(feature = "virtual-cluster")]
    regions: Mutex<Option<Arc<dyn crate::regions::RegionSource>>>,
    frames: Mutex<FrameSlot>,
    events: Mutex<VecDeque<SimEventV1>>,
    /// Deterministic count of observational events dropped because the
    /// bounded buffer was full or a capture record could not be mapped
    /// consistently (monotonic since spawn; never part of simulation state).
    lost_events: AtomicU64,
}

impl HostShared {
    fn new() -> Self {
        Self {
            watch_extinction: AtomicBool::new(false),
            #[cfg(feature = "virtual-cluster")]
            regions: Mutex::new(None),
            frames: Mutex::new(FrameSlot::default()),
            events: Mutex::new(VecDeque::new()),
            lost_events: AtomicU64::new(0),
        }
    }

    fn publish_frame(&self, frame: SimFrameV1, observations: Arc<LocalObservations>) {
        let mut slot = lock(&self.frames);
        let previous_observations = slot.observations.replace(observations);
        let previous = slot.latest.replace(frame);
        if previous.is_some() {
            slot.stats.overwritten = slot.stats.overwritten.saturating_add(1);
        }
        // Release the slot before deallocating the replaced frame.
        drop(slot);
        drop(previous_observations);
    }

    fn record_frame_failure(&self) {
        let mut slot = lock(&self.frames);
        slot.stats.failed = slot.stats.failed.saturating_add(1);
    }

    fn take_frame(&self) -> (Option<SimFrameV1>, FramePublicationStats) {
        let (frame, stats, _) = self.take_frame_with_gas();
        (frame, stats)
    }

    fn take_frame_with_gas(
        &self,
    ) -> (
        Option<SimFrameV1>,
        FramePublicationStats,
        Option<Arc<crate::GasReport>>,
    ) {
        let (frame, stats, reports) = self.take_frame_with_observations();
        (frame, stats, reports.and_then(|r| r.gas.clone()))
    }

    fn take_frame_with_observations(
        &self,
    ) -> (
        Option<SimFrameV1>,
        FramePublicationStats,
        Option<Arc<LocalObservations>>,
    ) {
        let mut slot = lock(&self.frames);
        (slot.latest.take(), slot.stats, slot.observations.take())
    }

    fn push_event(&self, event: SimEventV1) {
        let mut events = lock(&self.events);
        if events.len() >= MAX_BUFFERED_EVENTS {
            events.pop_front();
            self.record_lost_events(1);
        }
        events.push_back(event);
    }

    fn record_lost_events(&self, count: u64) {
        if count != 0 {
            self.lost_events.fetch_add(count, Ordering::Relaxed);
        }
    }

    fn lost_event_count(&self) -> u64 {
        self.lost_events.load(Ordering::Relaxed)
    }

    fn drain_events(&self) -> Vec<SimEventV1> {
        lock(&self.events).drain(..).collect()
    }
}

enum HostMessage {
    Request {
        request: Box<SimRequestV1>,
        reply: SyncSender<SimReplyV1>,
        cancel: CancelToken,
    },
    RequestV2 {
        request: Box<SimV2Request>,
        trusted_ui: Option<host_v2::TrustedUiContext>,
        reply: SyncSender<SimV2Reply>,
        cancel: CancelToken,
    },
    RequestV2Query {
        request: Box<SimV2QueryRequest>,
        follow_visual: bool,
        reply: SyncSender<SimV2QueryReply>,
        cancel: CancelToken,
    },
    Admin {
        call: host_v2::HostAdminCall,
    },
    Shutdown,
}

/// Shared host identity updated atomically when Restore/Fork changes epoch or
/// branch.
#[derive(Debug, Clone)]
struct HostIdentity {
    world_id: WorldId,
    branch_id: BranchId,
    world_epoch: u64,
    config: Option<Arc<vitagene_protocol::snapshot_v2::WorldConfigV2>>,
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
    cancel: CancelToken,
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
    tx: Option<SyncSender<HostMessage>>,
    worker: Option<JoinHandle<()>>,
    shared: Arc<HostShared>,
    identity: Arc<Mutex<HostIdentity>>,
    trusted_ui_token: u64,
    limits: HostLimits,
}

impl SimHost {
    /// Opt in before starting an interactive run. Batch stepping is unchanged by default.
    pub fn enable_extinction_watch(&self) {
        self.shared.watch_extinction.store(true, Ordering::Release);
    }

    /// Attach an optional execution policy, never a new world or a remote controller.
    #[cfg(feature = "virtual-cluster")]
    pub fn set_region_source(&self, source: Option<Arc<dyn crate::regions::RegionSource>>) {
        if let Some(source) = &source {
            source.set_territory(
                self.world_configuration()
                    .map_or(1, |(_, _, c)| c.territory_side),
            );
        }
        *lock(&self.shared.regions) = source;
    }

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
        Self::spawn_inner(
            sim,
            world_id,
            branch_id,
            world_epoch,
            None,
            HostLimits::default(),
        )
    }

    /// Spawns a host with explicit identity and validated resource limits.
    pub fn spawn_with_limits(
        sim: Simulation,
        world_id: WorldId,
        branch_id: BranchId,
        world_epoch: u64,
        limits: HostLimits,
    ) -> Result<Self, SimErrorV1> {
        Self::spawn_inner(sim, world_id, branch_id, world_epoch, None, limits)
    }

    /// Spawns a default-identity host with explicit validated resource limits.
    pub fn spawn_default_with_limits(limits: HostLimits) -> Result<Self, SimErrorV1> {
        let sim = default_genesis_simulation().map_err(|error| {
            internal_error(format!(
                "failed to build default Genesis simulation: {error}"
            ))
        })?;
        Self::spawn_with_limits(sim, HOST_WORLD_ID, HOST_BRANCH_ID, HOST_WORLD_EPOCH, limits)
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
            HostLimits::default(),
        )
    }

    /// Spawns a repository-backed host with explicit validated resource limits.
    pub fn spawn_with_repository_and_limits(
        sim: Simulation,
        world_id: WorldId,
        branch_id: BranchId,
        world_epoch: u64,
        repository: WorldRepository,
        limits: HostLimits,
    ) -> Result<Self, SimErrorV1> {
        Self::spawn_inner(
            sim,
            world_id,
            branch_id,
            world_epoch,
            Some(HostPersistence::new(repository)),
            limits,
        )
    }

    fn spawn_inner(
        sim: Simulation,
        world_id: WorldId,
        branch_id: BranchId,
        world_epoch: u64,
        persistence: Option<HostPersistence>,
        limits: HostLimits,
    ) -> Result<Self, SimErrorV1> {
        limits.validate()?;
        let shared = Arc::new(HostShared::new());
        let identity = Arc::new(Mutex::new(HostIdentity {
            world_id,
            branch_id,
            world_epoch,
            config: crate::snapshot_v2::world_config_to_v2(sim.config(), world_id)
                .ok()
                .map(Arc::new),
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
            limits.clone(),
        );
        let (tx, rx) = mpsc::sync_channel(limits.max_pending_requests);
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
            limits,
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

    /// Immutable protocol configuration bound to the current branch and epoch.
    /// Unlike a frame subscription rate, the cadence belongs to the world.
    pub fn world_configuration(
        &self,
    ) -> Option<(
        BranchId,
        u64,
        Arc<vitagene_protocol::snapshot_v2::WorldConfigV2>,
    )> {
        let identity = lock(&self.identity);
        Some((
            identity.branch_id,
            identity.world_epoch,
            Arc::clone(identity.config.as_ref()?),
        ))
    }

    /// Effective resource limits configured for this host.
    pub fn limits(&self) -> &HostLimits {
        &self.limits
    }

    fn enqueue_message(&self, message: HostMessage) -> Result<(), SimErrorV1> {
        let Some(tx) = self.tx.as_ref() else {
            return Err(internal_error("scheduler host is shut down"));
        };
        match tx.try_send(message) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(protocol_error(
                SimErrorCode::Busy,
                true,
                format!(
                    "host request queue is full (max pending {})",
                    self.limits.max_pending_requests
                ),
            )),
            Err(TrySendError::Disconnected(_)) => {
                Err(internal_error("scheduler host worker is not running"))
            }
        }
    }

    /// Sends one protocol request and waits for its correlated reply.
    pub fn request(&self, request: SimRequestV1) -> Result<SimReplyV1, SimErrorV1> {
        self.request_cancellable(request, CancelToken::new())
    }

    /// Sends one protocol request with cooperative cancellation. Cancelling the
    /// token stops Step/query work at the next safe boundary and returns a
    /// typed `Busy`/`Cancelled` result without mutating world state.
    pub fn request_cancellable(
        &self,
        request: SimRequestV1,
        cancel: CancelToken,
    ) -> Result<SimReplyV1, SimErrorV1> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.enqueue_message(HostMessage::Request {
            request: Box::new(request),
            reply: reply_tx,
            cancel,
        })?;
        reply_rx
            .recv()
            .map_err(|_| internal_error("scheduler host worker stopped before replying"))
    }

    /// Takes the latest coalesced Full frame, if one was published since the
    /// previous call.
    pub fn take_latest_frame(&self) -> Option<SimFrameV1> {
        self.take_latest_frame_with_stats().0
    }

    /// Takes the latest frame and reads the loss counters under the same
    /// lock. Empty polls also report the counters and never reset them.
    pub fn take_latest_frame_with_stats(&self) -> (Option<SimFrameV1>, FramePublicationStats) {
        self.shared.take_frame()
    }

    /// Atomically take the frame and the matching read-only local gas report.
    pub fn take_latest_frame_with_gas(
        &self,
    ) -> (
        Option<SimFrameV1>,
        FramePublicationStats,
        Option<Arc<crate::GasReport>>,
    ) {
        self.shared.take_frame_with_gas()
    }

    /// Drain the latest frame and its matching local observations together.
    pub fn take_latest_frame_with_observations(
        &self,
    ) -> (
        Option<SimFrameV1>,
        FramePublicationStats,
        Option<Arc<LocalObservations>>,
    ) {
        self.shared.take_frame_with_observations()
    }

    /// Drains buffered observational events (`StateChanged`, `SimulationError`,
    /// `BreakpointHit`, `TraceDropped`, `CellBorn`/`CellDied`, `Mutation`, and
    /// the ephemeral VFX events `0x200C..=0x2012`).
    pub fn drain_events(&self) -> Vec<SimEventV1> {
        self.shared.drain_events()
    }

    /// Monotonic count of observational events dropped since spawn: either
    /// because the bounded event buffer overflowed (the oldest event was
    /// evicted; the surviving sequence jump makes the gap visible) or because
    /// a capture record could not be mapped consistently without inventing
    /// data. This is an observation-only host counter and never affects the
    /// simulation, RNG, audit, snapshots or `state_hash`.
    pub fn lost_event_count(&self) -> u64 {
        self.shared.lost_event_count()
    }
}

impl Drop for SimHost {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.try_send(HostMessage::Shutdown);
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
    cancel: CancelToken,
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
    extinction_watch: Option<crate::extinction::ExtinctionWatch>,
    extinction_report: Option<Arc<crate::ExtinctionReport>>,
    chronicle: crate::chronicle::Chronicle,
    gas_monitor: Option<crate::GasMonitor>,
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
    v2_query_cache: BTreeMap<(u128, u128), (SimV2QueryRequest, CachedQueryReply)>,
    v2_query_cache_order: VecDeque<(u128, u128)>,
    observed_lineage_events: Vec<host_v2_queries::ObservedLineageEvent>,
    lineage_observations: host_v2_queries::LineageObservations,
    lineage_index_cache: RefCell<Option<host_v2_queries::LineageIndexCache>>,
    mutation_event_cursor: u64,
    sidecar_command_seq: u64,
    trusted_ui_token: u64,
    next_event_seq: u64,
    pending_step: Option<PendingStep>,
    persistence: Option<HostPersistence>,
    limits: HostLimits,
    rate_window_start: Instant,
    rate_window_count: u32,
    active_cancel: CancelToken,
    query_work_remaining: Cell<u64>,
}

mod core;
mod extinction;
mod limits;
mod persistence;
#[cfg(feature = "virtual-cluster")]
mod territory;
#[cfg(feature = "virtual-cluster")]
pub(crate) use persistence::field_tile_v2_bytes;
mod queries;
mod requests;
mod stepping;
mod vfx_events;
mod worker;
use worker::host_worker;
impl HostCore {}

pub use limits::{
    DEFAULT_MAX_BREAKPOINTS, DEFAULT_MAX_PENDING_JOBS, DEFAULT_MAX_PENDING_REQUESTS,
    DEFAULT_MAX_REQUESTS_PER_WINDOW, DEFAULT_MAX_TRACE_RING_BYTES, DEFAULT_MAX_TRACE_SUBSCRIPTIONS,
    DEFAULT_QUERY_WORK_BUDGET, DEFAULT_RATE_LIMIT_WINDOW_MS, DEFAULT_SAVE_RESTORE_WORK_BUDGET,
    DEFAULT_STEP_TICK_BUDGET,
};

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
mod query_cache;
pub use host_v2::{
    CAP_ALL, CAP_INTERVENTION, CAP_INTERVENTION_EXECUTE, CAP_INTERVENTION_EXECUTE_EDIT_ENVIRONMENT,
    CAP_INTERVENTION_EXECUTE_INJECT_GENOME, CAP_INTERVENTION_EXECUTE_REPLACE_GENOME,
    CAP_INTERVENTION_PROPOSE, CAP_INTERVENTION_WILDCARD, QUOTA_SCOPE_ACTOR_PREFIX,
    QUOTA_UNIT_REQUEST_COUNT, TrustedUiContext,
};

#[cfg(test)]
#[path = "../tests/unit/host_limits_tests.rs"]
mod limits_tests;
#[cfg(test)]
#[path = "../tests/unit/host_persistence_tests.rs"]
mod persistence_tests;
#[cfg(test)]
#[path = "../tests/unit/host_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "../tests/unit/host_v2_queries_tests.rs"]
mod v2_query_tests;
#[cfg(test)]
#[path = "../tests/unit/host_v2_tests.rs"]
mod v2_tests;
