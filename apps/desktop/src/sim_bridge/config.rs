#[allow(unused_imports)]
use super::*;

/// Default target frame rate for the frame subscription (protocol default 30 Hz).
pub const DEFAULT_FRAME_RATE_HZ: u16 = SIM_DEFAULT_FRAME_RATE_HZ;

/// Default capacity of the UI -> worker command queue.
pub const DEFAULT_COMMAND_QUEUE_CAPACITY: usize = 64;

/// Maximum commands the demo backend advances in one poll (catch-up bound).
pub const MAX_DEMO_TICKS_PER_POLL: u64 = 64;

/// Rational speed presets documented for v1 (`1/8` .. `32/1`; no `Max`).
pub const SPEED_PRESETS: &[(u32, u32, &str)] = &[
    (1, 8, "1/8×"),
    (1, 4, "1/4×"),
    (1, 2, "1/2×"),
    (1, 1, "1×"),
    (2, 1, "2×"),
    (4, 1, "4×"),
    (8, 1, "8×"),
    (16, 1, "16×"),
    (32, 1, "32×"),
];

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(super) fn sim_error(
    code: SimErrorCode,
    retryable: bool,
    detail: impl Into<String>,
) -> SimErrorV1 {
    SimErrorV1 {
        code,
        retryable,
        detail: detail.into(),
    }
}

/// Formats a rational speed for compact UI labels.
pub fn format_speed(numerator: u32, denominator: u32) -> String {
    if denominator == 1 {
        format!("{numerator}×")
    } else if numerator == 1 {
        format!("1/{denominator}×")
    } else {
        format!("{numerator}/{denominator}×")
    }
}

/// Pending confirmation flags shown by the UI while a command is in flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PendingFlags {
    pub starting: bool,
    pub pausing: bool,
    pub stepping: bool,
    pub resyncing: bool,
}

impl PendingFlags {
    pub fn any(self) -> bool {
        self.starting || self.pausing || self.stepping || self.resyncing
    }

    /// Short label for the active pending confirmation, if any.
    pub fn label(self) -> Option<&'static str> {
        if self.pausing {
            Some("PAUSING…")
        } else if self.starting {
            Some("STARTING…")
        } else if self.stepping {
            Some("STEPPING…")
        } else if self.resyncing {
            Some("RESYNCING…")
        } else {
            None
        }
    }
}

/// Result of submitting a command to the bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandOutcome {
    /// Command entered the bounded worker queue.
    Queued,
    /// Ignored because a transition is already awaiting confirmation.
    IgnoredPending,
    /// Protocol no-op in the current state (e.g. `Play` while `Running`).
    IgnoredNoOp,
}

/// Whether the attached frame source has a checkpoint repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckpointSupport {
    /// Real `WorldRepository` opened for Save/Restore/Fork/checkpoint queries.
    Available { directory: String },
    /// No repository attached (synthetic demo, host-without-repo, or catalog
    /// open failure). The detail is an honest reason shown in the UI.
    Unavailable(String),
}

impl CheckpointSupport {
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available { .. })
    }

    pub fn unavailable_reason(&self) -> Option<&str> {
        match self {
            Self::Available { .. } => None,
            Self::Unavailable(reason) => Some(reason),
        }
    }
}

/// Local dispatch policy only. The host checks which visual reads may advance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V2QueryMode {
    Exact,
    LatestVisual,
}

/// Protocol-typed control commands/queries accepted by [`SimBridge`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeCommand {
    ExpandWorld {
        side: u8,
        epoch: u64,
    },
    Play,
    Pause,
    Step(StepCommandV1),
    SetSpeed(SetSpeedCommandV1),
    RequestKeyframe,
    /// Read-only protocol query correlated by the UI-side `request_id`.
    Query {
        request_id: u128,
        query: SimQueryV1,
    },
    /// Debugger session command (trace subscribe/unsubscribe, breakpoints)
    /// correlated by the UI-side `request_id`.
    DebugCommand {
        request_id: u128,
        command: SimCommandV1,
    },
    /// Checkpoint command (`Save`/`Restore`/`Fork`) correlated by `request_id`.
    CheckpointCommand {
        request_id: u128,
        command: SimCommandV1,
    },
    /// Untrusted protocol-v2 request (`ProposeIntervention`/`ExecuteIntervention`
    /// or an untrusted `ApproveProposal` which the host rejects). Correlated by
    /// `request_id`.
    V2Request {
        request_id: u128,
        claimed_actor: ActorId,
        skill: Option<SkillRefV1>,
        payload: SimV2RequestPayloadV1,
    },
    /// Read-only protocol v2.1 query (`SimV2QueryPayloadV1`) correlated by the
    /// client-generated `request_id`. The source builds the canonical
    /// `SimV2QueryRequest` envelope around the payload snapshot.
    V2Query {
        request_id: u128,
        payload: SimV2QueryPayloadV1,
        mode: V2QueryMode,
    },
    /// Dedicated local trusted-UI approval path. Only
    /// [`SimBridge::v2_trusted_approve`] may enqueue this variant; the generic
    /// [`SimBridge::command`] path rejects it.
    V2TrustedApprove {
        request_id: u128,
        request: Box<ApproveProposalV1>,
    },
    /// Local review/admin sidecar operation (policy, proposals, approvals,
    /// provenance, quotas, idempotency). Correlated by `request_id`.
    V2Admin {
        request_id: u128,
        op: V2AdminOp,
    },
    Shutdown,
}
