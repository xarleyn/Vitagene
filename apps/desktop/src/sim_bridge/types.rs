#[allow(unused_imports)]
use super::*;

/// Bridge worker configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeConfig {
    /// Subscription frame rate cap (`1..=240`, default 30).
    pub frame_rate_hz: u16,
    /// Bounded UI -> worker command queue capacity (minimum 1).
    pub command_queue_capacity: usize,
    /// Checkpoint repository directory. `None` uses the per-user default
    /// ([`default_repository_dir`]); `Some(path)` is used by tests/custom
    /// launches. The directory is opened as a `WorldRepository`.
    pub repository_path: Option<PathBuf>,
}

impl Default for BridgeConfig {
    fn default() -> Self {
        Self {
            frame_rate_hz: DEFAULT_FRAME_RATE_HZ,
            command_queue_capacity: DEFAULT_COMMAND_QUEUE_CAPACITY,
            repository_path: None,
        }
    }
}

/// Envelope context carried by every frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameContext {
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub tick: u64,
    pub revision: u64,
}

impl FrameContext {
    pub fn from_frame(frame: &SimFrameV1) -> Self {
        Self {
            world_id: frame.world_id,
            branch_id: frame.branch_id,
            world_epoch: frame.world_epoch,
            tick: frame.tick,
            revision: frame.revision,
        }
    }
}

/// Why a syntactically valid frame was rejected as stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleReason {
    WorldIdMismatch,
    BranchIdMismatch,
    EpochMismatch,
    FrameIdNotAdvancing,
    RevisionRegressed,
    TickRegressed,
    TickRevisionMismatch,
}

impl StaleReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::WorldIdMismatch => "world_id mismatch",
            Self::BranchIdMismatch => "branch_id mismatch",
            Self::EpochMismatch => "world_epoch mismatch",
            Self::FrameIdNotAdvancing => "frame_id did not advance",
            Self::RevisionRegressed => "revision regressed",
            Self::TickRegressed => "tick regressed",
            Self::TickRevisionMismatch => "tick/revision mismatch",
        }
    }
}

/// Reason a frame was not latched into the latest-frame slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameRejection {
    Invalid(String),
    Stale {
        reason: StaleReason,
        frame_id: u64,
        tick: u64,
        revision: u64,
    },
}

/// Explicit bridge notices for banners/debugging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeNotice {
    /// A frame gap reported by the source or detected by the bridge.
    FrameGap(FrameGapEventV1),
    /// A frame with wrong world/branch/epoch or non-monotonic sequence.
    StaleFrame {
        reason: StaleReason,
        frame_id: u64,
        tick: u64,
        revision: u64,
    },
    /// A frame that failed protocol validation.
    InvalidFrame { frame_id: u64, detail: String },
    /// The bridge requested a fresh full keyframe to resynchronize.
    Resync { reason: String, count: u64 },
    /// A command was rejected by the state machine or the source.
    CommandError(SimErrorV1),
    /// An asynchronous source failure (fatal; last valid frame stays visible).
    SourceError(SimErrorV1),
}

/// Point-in-time projection of bridge/worker state for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeStatus {
    pub source_label: &'static str,
    pub checkpoint_support: CheckpointSupport,
    pub state: SimState,
    pub pending: PendingFlags,
    pub speed_numerator: u32,
    pub speed_denominator: u32,
    pub tick: u64,
    pub revision: u64,
    pub world_id: Option<WorldId>,
    pub branch_id: Option<BranchId>,
    pub world_epoch: Option<u64>,
    pub subscription: Option<FrameSubscriptionV1>,
    pub last_frame_id: Option<u64>,
    pub frames_published: u64,
    pub frames_delivered: u64,
    pub coalesced_frames: u64,
    pub frame_gap_count: u64,
    pub host_publication: FramePublicationStats,
    pub stale_frames: u64,
    pub invalid_frames: u64,
    pub resync_requests: u64,
    pub command_errors: u64,
    pub last_error: Option<SimErrorV1>,
    pub worker_stopped: bool,
}

impl BridgeStatus {
    pub fn pending_any(&self) -> bool {
        self.pending.any()
    }

    /// `Play` is available from `Paused` (or is a no-op in `Running`).
    pub fn can_play(&self) -> bool {
        self.state == SimState::Paused && !self.pending_any()
    }

    /// `Pause` is available from `Running`.
    pub fn can_pause(&self) -> bool {
        self.state == SimState::Running && !self.pending_any()
    }

    /// `Step` is available only from `Paused` with no pending transition.
    pub fn can_step(&self) -> bool {
        self.state == SimState::Paused && !self.pending_any()
    }

    /// `SetSpeed` is allowed in `Paused`/`Running`/`Stepping` (not `Restoring`/`Error`).
    pub fn can_set_speed(&self) -> bool {
        matches!(
            self.state,
            SimState::Paused | SimState::Running | SimState::Stepping
        )
    }

    /// Short state label including pending confirmations.
    pub fn state_label(&self) -> &'static str {
        if let Some(pending) = self.pending.label() {
            return pending;
        }
        match self.state {
            SimState::Paused => "PAUSED",
            SimState::Running => "RUNNING",
            SimState::Stepping => "STEPPING",
            SimState::Restoring => "RESTORING",
            SimState::Error => "ERROR",
        }
    }
}

/// One delivered latest full frame plus any gap relative to the previously
/// delivered frame of the same world/branch/epoch.
#[derive(Debug, Clone)]
pub struct FrameDelivery {
    pub frame: Arc<SimFrameV1>,
    pub gap: Option<FrameGapEventV1>,
}

/// Bounded batch of ephemeral VFX observation events drained by the UI.
///
/// `lost_events` counts events dropped since the previous drain because the
/// queue overflowed; `reset_generation` increments whenever the bridge clears
/// the stream (frame gap, restore/fork, epoch context change) so the UI can
/// reset active effects instead of stitching across a break.
#[derive(Debug, Clone, Default)]
pub struct VfxEventBatch {
    pub events: Vec<SimEventV1>,
    pub lost_events: u64,
    pub reset_generation: u64,
}

/// Correlated reply to a queued read-only protocol query.
#[derive(Debug, Clone)]
pub struct QueryReply {
    pub request_id: u128,
    pub result: Result<SimReplyResultV1, SimErrorV1>,
}

/// Correlated reply to a queued debugger command (`None` = empty success
/// body, used by `UnsubscribeTrace` / `RemoveBreakpoint`).
#[derive(Debug, Clone)]
pub struct DebugReply {
    pub request_id: u128,
    pub result: Result<Option<SimReplyResultV1>, SimErrorV1>,
}

/// Correlated reply to a queued checkpoint command (`Save`/`Restore`/`Fork`).
/// `None` represents a protocol `Empty` success body and is surfaced to the
/// caller instead of being guessed into a success payload.
#[derive(Debug, Clone)]
pub struct CheckpointReply {
    pub request_id: u128,
    pub result: Result<Option<SimReplyResultV1>, SimErrorV1>,
}

/// Outputs emitted by a frame source into the bridge worker.
#[allow(dead_code)] // Full protocol-complete seam; non-demo variants are for the future scheduler adapter.
#[derive(Debug, Clone)]
pub enum SourceOutput {
    /// Cumulative losses in the scheduler, before the bridge sees a frame.
    HostPublicationStats(FramePublicationStats),
    /// A derived full frame. Validation/sequencing happen in the bridge.
    Frame(SimFrameV1),
    /// Local observation published under the same lock as its full frame.
    FrameWithObservations(SimFrameV1, Arc<LocalObservations>),
    /// Asynchronous control state change (e.g. breakpoint pause).
    Control(ControlStateV1),
    /// Explicit frame-gap report from the source.
    FrameGap(FrameGapEventV1),
    /// Observational scheduler event (`BreakpointHit`, `TraceDropped`, ...).
    Event(SimEventV1),
    /// Asynchronous source error (fatal: bridge enters `Error`, last frame stays).
    Error(SimErrorV1),
}

/// Backend seam: owns frame production and protocol command handling behind
/// [`SimBridge`].
///
/// The bridge worker already performs frame validation, latest-slot
/// coalescing, FrameGap accounting and state projection. A future scheduler
/// adapter should implement this trait by forwarding [`FrameSource::apply_command`]
/// to the real scheduler worker (as protocol requests) and emitting the
/// `SimFrameV1` frames it receives from that worker through `emit`; it must
/// not fabricate frames or duplicate bridge sequencing logic.
pub trait FrameSource: Send {
    fn expand_territory(&mut self, _side: u8, _epoch: u64) -> Result<(u64, u64), SimErrorV1> {
        Err(sim_error(
            SimErrorCode::InvalidState,
            false,
            "Расширение доступно только в живом мире",
        ))
    }

    /// Optional immutable protocol configuration for this subscription.
    fn world_configuration(
        &self,
    ) -> Option<(
        BranchId,
        u64,
        Arc<vitagene_protocol::snapshot_v2::WorldConfigV2>,
    )> {
        None
    }

    /// Short honest label shown in the UI (e.g. `"SYNTHETIC DEMO"`).
    fn label(&self) -> &'static str;

    /// Applies one control command. Immediate resulting frames (keyframe,
    /// step result) may be emitted through `emit`.
    fn apply_command(
        &mut self,
        command: SimCommandV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<SimReplyResultV1, SimErrorV1>;

    /// Advances the source by `elapsed` wall time since the last poll and
    /// emits at most one coalesced full frame per poll while running.
    fn poll(&mut self, elapsed: Duration, emit: &mut dyn FnMut(SourceOutput));

    /// Cadence at which the bridge worker drains this source while running.
    ///
    /// Sources that publish frames on their own wall-clock timer (for example
    /// the scheduler host) can ask to be polled faster than the requested
    /// subscription rate so the bridge drains every published frame instead
    /// of racing the producer's timer and reporting spurious `FrameGap`s.
    fn poll_rate_hz(&self, requested_hz: u16) -> u16 {
        requested_hz
    }

    /// Executes one read-only protocol query against committed state.
    fn apply_query(&mut self, query: SimQueryV1) -> Result<SimReplyResultV1, SimErrorV1> {
        let _ = query;
        Err(sim_error(
            SimErrorCode::InvalidState,
            false,
            "this frame source does not support protocol queries",
        ))
    }

    /// Called once with the subscription returned by `SubscribeFrames`.
    fn attach_subscription(&mut self, subscription: FrameSubscriptionV1) {
        let _ = subscription;
    }

    /// Executes a debugger command; `Ok(None)` represents a protocol `Empty`
    /// success body (`UnsubscribeTrace` / `RemoveBreakpoint`).
    fn apply_debug_command(
        &mut self,
        command: SimCommandV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<Option<SimReplyResultV1>, SimErrorV1> {
        self.apply_command(command, emit).map(Some)
    }
    /// Honest checkpoint repository availability for this source.
    fn checkpoint_support(&self) -> CheckpointSupport {
        CheckpointSupport::Unavailable(
            "checkpoint persistence is not attached to this frame source".to_owned(),
        )
    }

    /// Untrusted protocol-v2 request path (`SimHost::request_v2`). Sources
    /// without a repository-backed v2 host report `CheckpointUnavailable`.
    fn apply_v2_request(
        &mut self,
        request_id: u128,
        claimed_actor: ActorId,
        skill: Option<SkillRefV1>,
        payload: SimV2RequestPayloadV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let _ = (request_id, claimed_actor, skill, payload, emit);
        Err(v2_unavailable())
    }

    /// Dedicated trusted local-UI approval path (`SimHost::request_v2_trusted_ui`).
    fn apply_v2_trusted_approve(
        &mut self,
        request_id: u128,
        request: ApproveProposalV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let _ = (request_id, request, emit);
        Err(v2_unavailable())
    }

    /// Local read-only/admin sidecar operations.
    fn apply_v2_admin(
        &mut self,
        op: V2AdminOp,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let _ = (op, emit);
        Err(v2_unavailable())
    }

    /// Read-only protocol v2.1 query with an explicit local snapshot policy.
    /// Sources without host query execution report `CheckpointUnavailable`.
    fn apply_v2_query(
        &mut self,
        request_id: u128,
        payload: SimV2QueryPayloadV1,
        mode: V2QueryMode,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let _ = (request_id, payload, mode, emit);
        Err(v2_query_unavailable())
    }
}
