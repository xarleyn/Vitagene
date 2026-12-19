#[allow(unused_imports)]
use super::*;

/// Checkpoint list page requested by the UI (protocol default is 256).
pub const CHECKPOINT_PAGE_LIMIT: u32 = 256;

/// Host persistence catalog rejects branch names longer than 128 bytes even
/// though the protocol envelope allows up to 256; validate the stricter real
/// host limit in the UI.
pub const MAX_BRANCH_NAME_BYTES: usize = 128;

/// Bounded job polling: at most this many `GetJob` polls before surfacing a
/// timeout/retry state (never an unbounded busy loop).
pub const MAX_JOB_POLL_ATTEMPTS: u8 = 60;

/// Delay between `GetJob` polls while a save job is `Queued`/`Writing`.
pub const JOB_POLL_INTERVAL: Duration = Duration::from_millis(35);

/// Action/context that produced a checkpoint error (localized prefix).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CheckpointOperation {
    Save,
    Restore,
    Fork,
    Refresh,
    LoadMore,
    GetJob,
    GetCheckpoint,
}

impl CheckpointOperation {
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Save => "checkpoint.op.save",
            Self::Restore => "checkpoint.op.restore",
            Self::Fork => "checkpoint.op.fork",
            Self::Refresh => "checkpoint.op.refresh",
            Self::LoadMore => "checkpoint.op.load_more",
            Self::GetJob => "checkpoint.op.get_job",
            Self::GetCheckpoint => "checkpoint.op.get_checkpoint",
        }
    }
}

/// Typed checkpoint error surfaced in the UI (never a silent failure).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointError {
    pub operation: CheckpointOperation,
    pub code: Option<SimErrorCode>,
    pub retryable: bool,
    /// Localized catalog key for UI-side validation errors.
    pub message_key: Option<&'static str>,
    /// Host error detail (sanitized on display) or local detail.
    pub detail: String,
}

impl CheckpointError {
    pub fn from_sim(operation: CheckpointOperation, error: &SimErrorV1) -> Self {
        Self {
            operation,
            code: Some(error.code),
            retryable: error.retryable,
            message_key: None,
            detail: error.detail.clone(),
        }
    }

    pub fn local(
        operation: CheckpointOperation,
        code: SimErrorCode,
        retryable: bool,
        message_key: &'static str,
    ) -> Self {
        Self {
            operation,
            code: Some(code),
            retryable,
            message_key: Some(message_key),
            detail: String::new(),
        }
    }

    pub fn unexpected(operation: CheckpointOperation, detail: impl Into<String>) -> Self {
        Self {
            operation,
            code: Some(SimErrorCode::Internal),
            retryable: false,
            message_key: None,
            detail: detail.into(),
        }
    }

    pub fn is_stale_cursor(&self) -> bool {
        matches!(
            self.code,
            Some(SimErrorCode::StaleSnapshot | SimErrorCode::StaleEpoch)
        )
    }

    /// Localized, non-color status line (`glyph operation: CODE · detail`).
    pub fn display(&self, lang: Language) -> String {
        let operation = sanitize_display(&tr(lang, self.operation.label_key()));
        let body = if let Some(key) = self.message_key {
            sanitize_display(&tr(lang, key))
        } else {
            sanitize_display(&self.detail)
        };
        let code = self.code.map(|code| code.name()).unwrap_or("ERROR");
        if self.is_stale_cursor() {
            format!(
                "⚠ {operation}: {code} · {body} · {}",
                sanitize_display(&tr(lang, "checkpoint.err.refresh_needed"))
            )
        } else {
            format!("⚠ {operation}: {code} · {body}")
        }
    }
}

/// Save form draft (UI-local; never persisted in the world).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveDraft {
    pub reason: CheckpointReason,
    pub label: String,
    pub pin: bool,
}

impl Default for SaveDraft {
    fn default() -> Self {
        Self {
            reason: CheckpointReason::Manual,
            label: String::new(),
            pin: true,
        }
    }
}

/// Metadata captured when a Save job is accepted so the `Saved` confirmation
/// can include the label/reason/pin without inventing fields in `JobStatusV1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveMetadata {
    pub reason: CheckpointReason,
    pub label: Option<String>,
    pub pin: bool,
}

/// Tracked save job (status polling is bounded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveJobView {
    pub job_id: JobId,
    pub status: JobStatusV1,
    pub polls: u8,
    pub next_poll_at: Option<Instant>,
    pub exhausted: bool,
}

/// Last confirmed action (only set after host `Committed`/`Completed`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LastCheckpointAction {
    None,
    Saved {
        job_id: JobId,
        checkpoint_id: CheckpointId,
        tick: Option<u64>,
        label: Option<String>,
        reason: CheckpointReason,
        pin: bool,
    },
    Restored {
        checkpoint_id: CheckpointId,
        branch_id: BranchId,
        world_epoch: u64,
        tick: u64,
        revision: u64,
    },
    Forked {
        checkpoint_id: CheckpointId,
        branch_id: BranchId,
        world_epoch: u64,
        tick: u64,
        revision: u64,
        branch_name: String,
    },
}

/// Prepared `GetCheckpoints` request intent (branch + opaque cursor + append).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefreshIntent {
    pub branch_id: BranchId,
    pub cursor: Option<Vec<u8>>,
    pub append: bool,
}

/// Branch known to this UI session (initial branch + forks created here).
/// Protocol v1 has no `ListBranches` query, so this is session-local and
/// explicitly not a persistence catalog enumeration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownBranch {
    pub id: BranchId,
    pub name: Option<String>,
    pub forked_from: Option<BranchId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PendingListRequest {
    pub(super) request_id: u128,
    pub(super) branch_id: BranchId,
    pub(super) append: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PendingFork {
    pub(super) request_id: u128,
    pub(super) checkpoint_id: CheckpointId,
    pub(super) branch_name: String,
}

/// Keyboard focus inside the Checkpoints overlay (visible focus ring).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CheckpointFocus {
    Label,
    Branch,
    List,
    Actions,
}

impl CheckpointFocus {
    pub const ALL: [CheckpointFocus; 4] = [
        CheckpointFocus::Label,
        CheckpointFocus::Branch,
        CheckpointFocus::List,
        CheckpointFocus::Actions,
    ];

    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Label => "checkpoint.focus_label",
            Self::Branch => "checkpoint.focus_branch",
            Self::List => "checkpoint.focus_list",
            Self::Actions => "checkpoint.focus_actions",
        }
    }

    pub fn cycle(self, forward: bool) -> Self {
        let index = Self::ALL.iter().position(|item| *item == self).unwrap_or(0);
        let next = if forward {
            (index + 1) % Self::ALL.len()
        } else {
            (index + Self::ALL.len() - 1) % Self::ALL.len()
        };
        Self::ALL[next]
    }
}

/// Checkpoint panel state machine.
#[derive(Debug, Clone)]
pub struct CheckpointsState {
    pub focus: CheckpointFocus,
    pub availability: CheckpointSupport,
    pub active_world: Option<WorldId>,
    pub active_branch: Option<BranchId>,
    pub active_epoch: Option<u64>,
    pub active_tick: u64,
    pub active_revision: u64,
    pub branches: Vec<KnownBranch>,
    pub browse_branch: Option<BranchId>,
    pub checkpoints: Vec<CheckpointSummaryV1>,
    pub selected_checkpoint: Option<CheckpointId>,
    pub inspected_checkpoint: Option<CheckpointSummaryV1>,
    pub next_cursor: Option<Vec<u8>>,
    pub list_loaded: bool,
    pub list_loading: bool,
    pub load_more_loading: bool,
    pub refresh_needed: bool,
    pub save_draft: SaveDraft,
    pub branch_name_input: String,
    pub job: Option<SaveJobView>,
    pub last_action: LastCheckpointAction,
    pub last_error: Option<CheckpointError>,
    pub(super) list_request: Option<PendingListRequest>,
    pub(super) save_request: Option<u128>,
    pub(super) pending_save: Option<SaveMetadata>,
    pub(super) job_metadata: Option<SaveMetadata>,
    pub(super) restore_request: Option<(u128, CheckpointId)>,
    pub(super) fork_request: Option<PendingFork>,
    pub(super) job_request: Option<(u128, JobId)>,
    pub(super) detail_request: Option<(u128, CheckpointId)>,
}
