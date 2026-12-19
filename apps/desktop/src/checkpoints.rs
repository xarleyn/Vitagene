//! Desktop checkpoint/branch browser state (VIT-80).
//!
//! Pure, deterministic UI state over the protocol `Save`/`Restore`/`Fork` +
//! `GetJob`/`GetCheckpoints`/`GetCheckpoint` surface. Nothing here talks to the
//! simulation directly: correlated requests are issued through `SimBridge` and
//! replies are fed back into these handlers. The state never fabricates a
//! checkpoint, a `Saved` confirmation (only after a `Committed` job) or a
//! `Paused`/`Running` transition (the desktop derives that from host frames and
//! bridge status).
use crate::i18n::{Language, sanitize_display, tr};
use crate::sim_bridge::CheckpointSupport;
use std::time::{Duration, Instant};
use vitagene_protocol::sim::{
    CheckpointListV1, CheckpointSummaryV1, ForkCommandV1, ForkResultV1, JobId, JobStateV1,
    JobStatusV1, RestoreCommandV1, RestoreResultV1, SIM_MAX_LABEL_BYTES, SaveCommandV1,
    SimErrorCode, SimErrorV1, SimState,
};
use vitagene_protocol::{BranchId, CheckpointId, CheckpointReason, WorldId};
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
struct PendingListRequest {
    request_id: u128,
    branch_id: BranchId,
    append: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingFork {
    request_id: u128,
    checkpoint_id: CheckpointId,
    branch_name: String,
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
    list_request: Option<PendingListRequest>,
    save_request: Option<u128>,
    pending_save: Option<SaveMetadata>,
    job_metadata: Option<SaveMetadata>,
    restore_request: Option<(u128, CheckpointId)>,
    fork_request: Option<PendingFork>,
    job_request: Option<(u128, JobId)>,
    detail_request: Option<(u128, CheckpointId)>,
}
impl CheckpointsState {
    pub fn new(availability: CheckpointSupport) -> Self {
        Self {
            focus: CheckpointFocus::Label,
            availability,
            active_world: None,
            active_branch: None,
            active_epoch: None,
            active_tick: 0,
            active_revision: 0,
            branches: Vec::new(),
            browse_branch: None,
            checkpoints: Vec::new(),
            selected_checkpoint: None,
            inspected_checkpoint: None,
            next_cursor: None,
            list_loaded: false,
            list_loading: false,
            load_more_loading: false,
            refresh_needed: false,
            save_draft: SaveDraft::default(),
            branch_name_input: String::new(),
            job: None,
            last_action: LastCheckpointAction::None,
            last_error: None,
            list_request: None,
            save_request: None,
            pending_save: None,
            job_metadata: None,
            restore_request: None,
            fork_request: None,
            job_request: None,
            detail_request: None,
        }
    }
    pub fn set_availability(&mut self, availability: CheckpointSupport) {
        self.availability = availability;
    }
    pub fn is_available(&self) -> bool {
        self.availability.is_available()
    }
    pub fn unavailable_reason(&self) -> Option<&str> {
        self.availability.unavailable_reason()
    }
    pub fn clear_error(&mut self) {
        self.last_error = None;
    }
    pub fn pending_command_operation(&self, request_id: u128) -> Option<CheckpointOperation> {
        if self.save_request == Some(request_id) {
            Some(CheckpointOperation::Save)
        } else if self.restore_request.is_some_and(|(id, _)| id == request_id) {
            Some(CheckpointOperation::Restore)
        } else if self
            .fork_request
            .as_ref()
            .is_some_and(|pending| pending.request_id == request_id)
        {
            Some(CheckpointOperation::Fork)
        } else {
            None
        }
    }
    pub fn list_request_append(&self, request_id: u128) -> Option<bool> {
        self.list_request
            .as_ref()
            .filter(|pending| pending.request_id == request_id)
            .map(|pending| pending.append)
    }
    pub fn detail_request_matches(&self, request_id: u128) -> bool {
        self.detail_request.is_some_and(|(id, _)| id == request_id)
    }
    pub fn job_request_matches(&self, request_id: u128) -> bool {
        self.job_request.is_some_and(|(id, _)| id == request_id)
    }
    fn set_error(&mut self, error: CheckpointError) {
        self.last_error = Some(error);
    }
    fn ensure_known_branch(
        &mut self,
        branch_id: BranchId,
        fork_name: Option<&str>,
        from: Option<BranchId>,
    ) {
        if let Some(existing) = self.branches.iter_mut().find(|b| b.id == branch_id) {
            if existing.name.is_none()
                && let Some(name) = fork_name
            {
                existing.name = Some(name.to_owned());
            }
            if existing.forked_from.is_none() {
                existing.forked_from = from;
            }
            return;
        }
        self.branches.push(KnownBranch {
            id: branch_id,
            name: fork_name.map(str::to_owned),
            forked_from: from,
        });
    }
    /// Observe authoritative world/branch/epoch identity from host frames or
    /// bridge status. Never called with fabricated values.
    pub fn observe_context(
        &mut self,
        world_id: WorldId,
        branch_id: BranchId,
        world_epoch: u64,
        tick: u64,
        revision: u64,
    ) -> bool {
        let old_world = self.active_world;
        let old_branch = self.active_branch;
        let old_epoch = self.active_epoch;
        let branch_changed = old_branch != Some(branch_id);
        let epoch_changed = old_epoch != Some(world_epoch);
        let changed = old_world != Some(world_id) || branch_changed || epoch_changed;
        self.active_world = Some(world_id);
        self.active_branch = Some(branch_id);
        self.active_epoch = Some(world_epoch);
        self.active_tick = tick;
        self.active_revision = revision;
        self.ensure_known_branch(branch_id, None, None);
        if changed {
            if branch_changed {
                // Follow the active branch unless the user explicitly browses
                // another known branch.
                let following = self.browse_branch.is_none() || self.browse_branch == old_branch;
                if following && self.browse_branch != Some(branch_id) {
                    self.browse_branch = Some(branch_id);
                    self.clear_list_for_branch_switch();
                    self.refresh_needed = true;
                } else if self.browse_branch.is_none() {
                    self.browse_branch = Some(branch_id);
                    self.refresh_needed = true;
                }
            }
            if epoch_changed {
                // Cursors are bound to world_epoch by the gateway; drop any
                // cursor from the previous epoch and refresh.
                self.next_cursor = None;
                self.refresh_needed = true;
            }
            // Ignore late replies from the previous epoch/branch.
            if branch_changed || epoch_changed {
                // Any in-flight list reply belongs to the previous identity
                // (or will be ignored by request_id); allow a fresh refresh.
                self.list_request = None;
                self.list_loading = false;
                self.load_more_loading = false;
            }
        }
        changed
    }
    fn clear_list_for_branch_switch(&mut self) {
        self.checkpoints.clear();
        self.selected_checkpoint = None;
        self.inspected_checkpoint = None;
        self.next_cursor = None;
        self.list_loaded = false;
        self.list_loading = false;
        self.load_more_loading = false;
        self.list_request = None;
    }
    pub fn select_browse_branch(&mut self, branch_id: BranchId) -> bool {
        if !self.branches.iter().any(|branch| branch.id == branch_id) {
            return false;
        }
        if self.browse_branch == Some(branch_id) {
            return false;
        }
        self.browse_branch = Some(branch_id);
        self.clear_list_for_branch_switch();
        self.refresh_needed = true;
        self.last_error = None;
        true
    }
    pub fn select_checkpoint(&mut self, checkpoint_id: CheckpointId) -> bool {
        if self
            .checkpoints
            .iter()
            .any(|summary| summary.checkpoint_id == checkpoint_id)
        {
            self.selected_checkpoint = Some(checkpoint_id);
            self.last_error = None;
            true
        } else {
            false
        }
    }
    pub fn cycle_focus(&mut self, forward: bool) {
        self.focus = self.focus.cycle(forward);
    }
    pub fn select_relative_checkpoint(&mut self, delta: i32) -> bool {
        if self.checkpoints.is_empty() {
            return false;
        }
        let current = self
            .selected_checkpoint
            .and_then(|id| {
                self.checkpoints
                    .iter()
                    .position(|summary| summary.checkpoint_id == id)
            })
            .map(|index| index as i64)
            .unwrap_or(if delta >= 0 {
                -1
            } else {
                self.checkpoints.len() as i64
            });
        let len = self.checkpoints.len() as i64;
        let next = (current + i64::from(delta)).clamp(0, len - 1) as usize;
        self.selected_checkpoint = Some(self.checkpoints[next].checkpoint_id);
        self.last_error = None;
        true
    }
    pub fn selected_summary(&self) -> Option<&CheckpointSummaryV1> {
        let selected = self.selected_checkpoint?;
        self.checkpoints
            .iter()
            .find(|summary| summary.checkpoint_id == selected)
    }
    /// Latest cursor-aware refresh intent. Returns `None` when unavailable or
    /// a list request is already in flight.
    pub fn begin_refresh(
        &mut self,
        branch_id: BranchId,
        append: bool,
    ) -> Result<Option<RefreshIntent>, CheckpointError> {
        if !self.is_available() {
            let reason = self
                .unavailable_reason()
                .unwrap_or("no checkpoint repository");
            return Err(CheckpointError {
                operation: if append {
                    CheckpointOperation::LoadMore
                } else {
                    CheckpointOperation::Refresh
                },
                code: Some(SimErrorCode::CheckpointUnavailable),
                retryable: false,
                message_key: None,
                detail: reason.to_owned(),
            });
        }
        if self.list_request.is_some() || self.list_loading || self.load_more_loading {
            return Ok(None);
        }
        let cursor = if append {
            match self.next_cursor.clone() {
                Some(cursor) => Some(cursor),
                None => return Ok(None),
            }
        } else {
            None
        };
        Ok(Some(RefreshIntent {
            branch_id,
            cursor,
            append,
        }))
    }
    pub fn mark_list_request(&mut self, request_id: u128, branch_id: BranchId, append: bool) {
        self.list_request = Some(PendingListRequest {
            request_id,
            branch_id,
            append,
        });
        if append {
            self.load_more_loading = true;
        } else {
            self.list_loading = true;
        }
        self.refresh_needed = false;
    }
    pub fn on_list_send_error(&mut self, append: bool, error: &SimErrorV1) {
        self.list_loading = false;
        self.load_more_loading = false;
        self.set_error(CheckpointError::from_sim(
            if append {
                CheckpointOperation::LoadMore
            } else {
                CheckpointOperation::Refresh
            },
            error,
        ));
    }
    /// Handle a `GetCheckpoints` reply. Returns true when it matched the
    /// in-flight request.
    pub fn on_list_reply(
        &mut self,
        request_id: u128,
        result: Result<CheckpointListV1, SimErrorV1>,
    ) -> bool {
        let Some(pending) = self.list_request.clone() else {
            return false;
        };
        if pending.request_id != request_id {
            return false;
        }
        self.list_request = None;
        self.list_loading = false;
        self.load_more_loading = false;
        let operation = if pending.append {
            CheckpointOperation::LoadMore
        } else {
            CheckpointOperation::Refresh
        };
        match result {
            Ok(list) => {
                if list.branch_id != pending.branch_id {
                    self.set_error(CheckpointError::unexpected(
                        operation,
                        format!(
                            "GetCheckpoints returned branch {} while the request asked for {}",
                            list.branch_id, pending.branch_id
                        ),
                    ));
                    return true;
                }
                if pending.append {
                    for summary in list.checkpoints {
                        if summary.branch_id != list.branch_id {
                            self.set_error(CheckpointError::unexpected(
                                operation,
                                "checkpoint summary belongs to a different branch than the list",
                            ));
                            return true;
                        }
                        if !self
                            .checkpoints
                            .iter()
                            .any(|existing| existing.checkpoint_id == summary.checkpoint_id)
                        {
                            self.checkpoints.push(summary);
                        }
                    }
                    self.checkpoints
                        .sort_by_key(|summary| (summary.tick, summary.checkpoint_id));
                    self.next_cursor = list.next_cursor;
                } else {
                    self.checkpoints = list.checkpoints;
                    self.next_cursor = list.next_cursor;
                    self.list_loaded = true;
                    if let Some(selected) = self.selected_checkpoint
                        && !self
                            .checkpoints
                            .iter()
                            .any(|summary| summary.checkpoint_id == selected)
                    {
                        self.selected_checkpoint = None;
                    }
                    if let Some(inspected) = &self.inspected_checkpoint
                        && !self
                            .checkpoints
                            .iter()
                            .any(|summary| summary.checkpoint_id == inspected.checkpoint_id)
                    {
                        self.inspected_checkpoint = None;
                    }
                }
                self.last_error = None;
            }
            Err(error) => {
                let mut typed = CheckpointError::from_sim(operation, &error);
                if typed.is_stale_cursor() {
                    // Stale cursor cannot be reused; a fresh refresh is the
                    // only valid retry path.
                    self.next_cursor = None;
                    typed.retryable = true;
                }
                self.set_error(typed);
            }
        }
        true
    }
    pub fn set_save_reason(&mut self, reason: CheckpointReason) {
        self.save_draft.reason = reason;
    }
    pub fn save_label_push(&mut self, ch: char) {
        if ch.is_control() || self.save_draft.label.len() >= SIM_MAX_LABEL_BYTES {
            return;
        }
        self.save_draft.label.push(ch);
    }
    pub fn save_label_backspace(&mut self) {
        self.save_draft.label.pop();
    }
    pub fn toggle_save_pin(&mut self) {
        self.save_draft.pin = !self.save_draft.pin;
    }
    pub fn branch_name_push(&mut self, ch: char) {
        if ch.is_control() || self.branch_name_input.len() >= MAX_BRANCH_NAME_BYTES {
            return;
        }
        self.branch_name_input.push(ch);
    }
    pub fn branch_name_backspace(&mut self) {
        self.branch_name_input.pop();
    }
    pub fn build_save_command(&self) -> Result<SaveCommandV1, CheckpointError> {
        if !self.is_available() {
            let reason = self
                .unavailable_reason()
                .unwrap_or("no checkpoint repository");
            return Err(CheckpointError {
                operation: CheckpointOperation::Save,
                code: Some(SimErrorCode::CheckpointUnavailable),
                retryable: false,
                message_key: None,
                detail: reason.to_owned(),
            });
        }
        let trimmed = self.save_draft.label.trim();
        if trimmed.len() > SIM_MAX_LABEL_BYTES {
            return Err(CheckpointError::local(
                CheckpointOperation::Save,
                SimErrorCode::InvalidPayload,
                false,
                "checkpoint.err.label_too_long",
            ));
        }
        let label = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        };
        let command = SaveCommandV1 {
            reason: self.save_draft.reason,
            label,
            pin: self.save_draft.pin,
        };
        command.validate().map_err(|error| {
            CheckpointError::local(
                CheckpointOperation::Save,
                SimErrorCode::InvalidPayload,
                false,
                "checkpoint.err.invalid_label",
            )
            .with_detail(error.to_string())
        })?;
        Ok(command)
    }
    pub fn mark_save_sent(&mut self, request_id: u128, metadata: SaveMetadata) {
        self.save_request = Some(request_id);
        self.job_metadata = Some(metadata.clone());
        self.pending_save = Some(metadata);
        self.last_error = None;
    }
    pub fn on_save_send_error(&mut self, error: &SimErrorV1) {
        self.save_request = None;
        self.pending_save = None;
        self.set_error(CheckpointError::from_sim(CheckpointOperation::Save, error));
    }
    pub fn on_save_reply(
        &mut self,
        request_id: u128,
        result: Result<JobStatusV1, SimErrorV1>,
        now: Instant,
    ) -> bool {
        if self.save_request != Some(request_id) {
            return false;
        }
        self.save_request = None;
        let metadata = self.pending_save.take();
        match result {
            Ok(status) => {
                if let Err(error) = status.validate() {
                    self.set_error(CheckpointError::unexpected(
                        CheckpointOperation::Save,
                        format!("host returned an invalid JobStatusV1: {error}"),
                    ));
                    return true;
                }
                self.apply_job_status(status, metadata, false, now);
            }
            Err(error) => {
                self.set_error(CheckpointError::from_sim(CheckpointOperation::Save, &error));
            }
        }
        true
    }
    fn apply_job_status(
        &mut self,
        status: JobStatusV1,
        metadata: Option<SaveMetadata>,
        from_poll: bool,
        now: Instant,
    ) {
        let previous_polls = self.job.as_ref().map(|job| job.polls).unwrap_or(0);
        match status.state {
            JobStateV1::Committed => {
                let checkpoint_id = status.checkpoint_id.expect("validated Committed");
                self.job = Some(SaveJobView {
                    job_id: status.job_id,
                    status: status.clone(),
                    polls: previous_polls,
                    next_poll_at: None,
                    exhausted: false,
                });
                let metadata =
                    metadata
                        .or_else(|| self.job_metadata.clone())
                        .unwrap_or(SaveMetadata {
                            reason: self.save_draft.reason,
                            label: None,
                            pin: self.save_draft.pin,
                        });
                self.last_action = LastCheckpointAction::Saved {
                    job_id: status.job_id,
                    checkpoint_id,
                    tick: status.capture_tick,
                    label: metadata.label.clone(),
                    reason: metadata.reason,
                    pin: metadata.pin,
                };
                self.last_error = None;
                self.refresh_needed = true;
            }
            JobStateV1::Failed => {
                let error = status.error.clone().unwrap_or(SimErrorV1 {
                    code: SimErrorCode::PersistenceFailure,
                    retryable: false,
                    detail: "save job failed without an error detail".to_owned(),
                });
                self.job = Some(SaveJobView {
                    job_id: status.job_id,
                    status,
                    polls: previous_polls,
                    next_poll_at: None,
                    exhausted: false,
                });
                self.last_action = LastCheckpointAction::None;
                self.set_error(CheckpointError::from_sim(CheckpointOperation::Save, &error));
            }
            JobStateV1::Queued | JobStateV1::Writing => {
                let polls = if from_poll {
                    previous_polls.saturating_add(1)
                } else {
                    0
                };
                let exhausted = polls >= MAX_JOB_POLL_ATTEMPTS;
                let next_poll_at = if exhausted {
                    None
                } else {
                    Some(now + JOB_POLL_INTERVAL)
                };
                self.job = Some(SaveJobView {
                    job_id: status.job_id,
                    status,
                    polls,
                    next_poll_at,
                    exhausted,
                });
                if exhausted {
                    self.set_error(CheckpointError::local(
                        CheckpointOperation::GetJob,
                        SimErrorCode::PersistenceFailure,
                        true,
                        "checkpoint.err.job_timeout",
                    ));
                } else if from_poll {
                    self.last_error = None;
                }
            }
        }
    }
    pub fn due_job_poll(&self, now: Instant) -> Option<JobId> {
        if self.job_request.is_some() {
            return None;
        }
        let job = self.job.as_ref()?;
        if job.exhausted {
            return None;
        }
        if !matches!(job.status.state, JobStateV1::Queued | JobStateV1::Writing) {
            return None;
        }
        let next = job.next_poll_at?;
        (now >= next).then_some(job.job_id)
    }
    pub fn mark_job_request(&mut self, request_id: u128, job_id: JobId) {
        self.job_request = Some((request_id, job_id));
    }
    pub fn on_job_send_error(&mut self, job_id: JobId, error: &SimErrorV1) {
        self.handle_job_poll_error(job_id, error);
    }
    pub fn on_job_reply(
        &mut self,
        request_id: u128,
        result: Result<JobStatusV1, SimErrorV1>,
        now: Instant,
    ) -> bool {
        let Some((pending_request, job_id)) = self.job_request else {
            return false;
        };
        if pending_request != request_id {
            return false;
        }
        self.job_request = None;
        match result {
            Ok(status) => {
                if status.job_id != job_id {
                    self.set_error(CheckpointError::unexpected(
                        CheckpointOperation::GetJob,
                        format!(
                            "GetJob returned job {} while polling job {}",
                            status.job_id.as_u64(),
                            job_id.as_u64()
                        ),
                    ));
                    return true;
                }
                if let Err(error) = status.validate() {
                    self.set_error(CheckpointError::unexpected(
                        CheckpointOperation::GetJob,
                        format!("host returned an invalid JobStatusV1: {error}"),
                    ));
                    return true;
                }
                self.apply_job_status(status, None, true, now);
            }
            Err(error) => self.handle_job_poll_error(job_id, &error),
        }
        true
    }
    fn handle_job_poll_error(&mut self, job_id: JobId, error: &SimErrorV1) {
        let Some(job) = self.job.as_mut() else {
            self.set_error(CheckpointError::from_sim(
                CheckpointOperation::GetJob,
                error,
            ));
            return;
        };
        if job.job_id != job_id {
            return;
        }
        job.polls = job.polls.saturating_add(1);
        let exhausted = job.polls >= MAX_JOB_POLL_ATTEMPTS;
        job.exhausted = exhausted;
        job.next_poll_at = if exhausted || !error.retryable {
            None
        } else {
            Some(Instant::now() + JOB_POLL_INTERVAL)
        };
        // A retryable poll error still remains visible to the user.
        self.set_error(CheckpointError::from_sim(
            CheckpointOperation::GetJob,
            error,
        ));
    }
    pub fn retry_job_poll(&mut self, now: Instant) -> bool {
        let Some(job) = self.job.as_mut() else {
            return false;
        };
        if !matches!(job.status.state, JobStateV1::Queued | JobStateV1::Writing) {
            return false;
        }
        if !job.exhausted
            && !matches!(
                self.last_error,
                Some(CheckpointError {
                    operation: CheckpointOperation::GetJob,
                    ..
                })
            )
        {
            return false;
        }
        job.exhausted = false;
        job.polls = 0;
        job.next_poll_at = Some(now);
        if matches!(
            self.last_error,
            Some(CheckpointError {
                operation: CheckpointOperation::GetJob,
                ..
            })
        ) {
            self.last_error = None;
        }
        true
    }
    pub fn build_restore_command(
        &self,
        current_state: SimState,
    ) -> Result<RestoreCommandV1, CheckpointError> {
        if !self.is_available() {
            let reason = self
                .unavailable_reason()
                .unwrap_or("no checkpoint repository");
            return Err(CheckpointError {
                operation: CheckpointOperation::Restore,
                code: Some(SimErrorCode::CheckpointUnavailable),
                retryable: false,
                message_key: None,
                detail: reason.to_owned(),
            });
        }
        if !matches!(current_state, SimState::Paused | SimState::Error) {
            return Err(CheckpointError::local(
                CheckpointOperation::Restore,
                SimErrorCode::InvalidState,
                false,
                "checkpoint.err.pause_required",
            ));
        }
        let Some(checkpoint_id) = self.selected_checkpoint else {
            return Err(CheckpointError::local(
                CheckpointOperation::Restore,
                SimErrorCode::InvalidArgument,
                false,
                "checkpoint.err.select_checkpoint",
            ));
        };
        if self.selected_summary().is_none() {
            return Err(CheckpointError::local(
                CheckpointOperation::Restore,
                SimErrorCode::CheckpointUnavailable,
                false,
                "checkpoint.err.unknown_checkpoint",
            ));
        }
        Ok(RestoreCommandV1 { checkpoint_id })
    }
    pub fn mark_restore_sent(&mut self, request_id: u128, checkpoint_id: CheckpointId) {
        self.restore_request = Some((request_id, checkpoint_id));
        self.last_error = None;
    }
    pub fn on_restore_send_error(&mut self, error: &SimErrorV1) {
        self.restore_request = None;
        self.set_error(CheckpointError::from_sim(
            CheckpointOperation::Restore,
            error,
        ));
    }
    pub fn on_restore_reply(
        &mut self,
        request_id: u128,
        result: Result<RestoreResultV1, SimErrorV1>,
    ) -> bool {
        let Some((pending_request, _checkpoint_id)) = self.restore_request else {
            return false;
        };
        if pending_request != request_id {
            return false;
        }
        self.restore_request = None;
        match result {
            Ok(restore) => {
                self.apply_activation(restore.branch_id, restore.world_epoch);
                self.last_action = LastCheckpointAction::Restored {
                    checkpoint_id: restore.checkpoint_id,
                    branch_id: restore.branch_id,
                    world_epoch: restore.world_epoch,
                    tick: restore.tick,
                    revision: restore.revision,
                };
                self.last_error = None;
            }
            Err(error) => {
                let error = CheckpointError::from_sim(CheckpointOperation::Restore, &error);
                self.set_error(error);
            }
        }
        true
    }
    fn apply_activation(&mut self, branch_id: BranchId, world_epoch: u64) {
        let old_branch = self.active_branch;
        let branch_changed = old_branch != Some(branch_id);
        self.active_branch = Some(branch_id);
        self.active_epoch = Some(world_epoch);
        self.ensure_known_branch(branch_id, None, None);
        if branch_changed {
            let following = self.browse_branch.is_none() || self.browse_branch == old_branch;
            if following {
                self.browse_branch = Some(branch_id);
                self.clear_list_for_branch_switch();
            }
        }
        self.next_cursor = None;
        self.refresh_needed = true;
    }
    pub fn build_fork_command(
        &self,
        current_state: SimState,
    ) -> Result<ForkCommandV1, CheckpointError> {
        if !self.is_available() {
            let reason = self
                .unavailable_reason()
                .unwrap_or("no checkpoint repository");
            return Err(CheckpointError {
                operation: CheckpointOperation::Fork,
                code: Some(SimErrorCode::CheckpointUnavailable),
                retryable: false,
                message_key: None,
                detail: reason.to_owned(),
            });
        }
        if !matches!(current_state, SimState::Paused | SimState::Error) {
            return Err(CheckpointError::local(
                CheckpointOperation::Fork,
                SimErrorCode::InvalidState,
                false,
                "checkpoint.err.pause_required",
            ));
        }
        let Some(checkpoint_id) = self.selected_checkpoint else {
            return Err(CheckpointError::local(
                CheckpointOperation::Fork,
                SimErrorCode::InvalidArgument,
                false,
                "checkpoint.err.select_checkpoint",
            ));
        };
        if self.selected_summary().is_none() {
            return Err(CheckpointError::local(
                CheckpointOperation::Fork,
                SimErrorCode::CheckpointUnavailable,
                false,
                "checkpoint.err.unknown_checkpoint",
            ));
        }
        let name = self.branch_name_input.trim();
        if name.is_empty() {
            return Err(CheckpointError::local(
                CheckpointOperation::Fork,
                SimErrorCode::InvalidPayload,
                false,
                "checkpoint.err.branch_empty",
            ));
        }
        if name.len() > MAX_BRANCH_NAME_BYTES {
            return Err(CheckpointError::local(
                CheckpointOperation::Fork,
                SimErrorCode::InvalidPayload,
                false,
                "checkpoint.err.branch_too_long",
            ));
        }
        if name.chars().any(char::is_control) {
            return Err(CheckpointError::local(
                CheckpointOperation::Fork,
                SimErrorCode::InvalidPayload,
                false,
                "checkpoint.err.branch_control",
            ));
        }
        let command = ForkCommandV1 {
            checkpoint_id,
            branch_name: name.to_owned(),
        };
        command.validate().map_err(|error| {
            CheckpointError::local(
                CheckpointOperation::Fork,
                SimErrorCode::InvalidPayload,
                false,
                "checkpoint.err.branch_too_long",
            )
            .with_detail(error.to_string())
        })?;
        Ok(command)
    }
    pub fn mark_fork_sent(
        &mut self,
        request_id: u128,
        checkpoint_id: CheckpointId,
        branch_name: String,
    ) {
        self.fork_request = Some(PendingFork {
            request_id,
            checkpoint_id,
            branch_name,
        });
        self.last_error = None;
    }
    pub fn on_fork_send_error(&mut self, error: &SimErrorV1) {
        self.fork_request = None;
        self.set_error(CheckpointError::from_sim(CheckpointOperation::Fork, error));
    }
    pub fn on_fork_reply(
        &mut self,
        request_id: u128,
        result: Result<ForkResultV1, SimErrorV1>,
    ) -> bool {
        let Some(pending) = self.fork_request.clone() else {
            return false;
        };
        if pending.request_id != request_id {
            return false;
        }
        self.fork_request = None;
        match result {
            Ok(fork) => {
                let source_branch = self.active_branch;
                self.ensure_known_branch(fork.branch_id, Some(&pending.branch_name), source_branch);
                self.active_branch = Some(fork.branch_id);
                self.active_epoch = Some(fork.world_epoch);
                // Fork activates the new branch; the source branch list is
                // untouched and remains selectable in the branch browser.
                self.browse_branch = Some(fork.branch_id);
                self.clear_list_for_branch_switch();
                self.refresh_needed = true;
                self.last_action = LastCheckpointAction::Forked {
                    checkpoint_id: fork.checkpoint_id,
                    branch_id: fork.branch_id,
                    world_epoch: fork.world_epoch,
                    tick: fork.tick,
                    revision: fork.revision,
                    branch_name: pending.branch_name.clone(),
                };
                self.branch_name_input.clear();
                self.job = None;
                self.last_error = None;
            }
            Err(error) => {
                self.set_error(CheckpointError::from_sim(CheckpointOperation::Fork, &error));
            }
        }
        true
    }
    pub fn begin_inspect_selected(&mut self) -> Result<CheckpointId, CheckpointError> {
        if !self.is_available() {
            let reason = self
                .unavailable_reason()
                .unwrap_or("no checkpoint repository");
            return Err(CheckpointError {
                operation: CheckpointOperation::GetCheckpoint,
                code: Some(SimErrorCode::CheckpointUnavailable),
                retryable: false,
                message_key: None,
                detail: reason.to_owned(),
            });
        }
        let Some(checkpoint_id) = self.selected_checkpoint else {
            return Err(CheckpointError::local(
                CheckpointOperation::GetCheckpoint,
                SimErrorCode::InvalidArgument,
                false,
                "checkpoint.err.select_checkpoint",
            ));
        };
        if self.detail_request.is_some() {
            return Err(CheckpointError::local(
                CheckpointOperation::GetCheckpoint,
                SimErrorCode::Busy,
                true,
                "checkpoint.err.in_flight",
            ));
        }
        Ok(checkpoint_id)
    }
    pub fn mark_detail_request(&mut self, request_id: u128, checkpoint_id: CheckpointId) {
        self.detail_request = Some((request_id, checkpoint_id));
        self.last_error = None;
    }
    pub fn on_detail_send_error(&mut self, error: &SimErrorV1) {
        self.detail_request = None;
        self.set_error(CheckpointError::from_sim(
            CheckpointOperation::GetCheckpoint,
            error,
        ));
    }
    pub fn on_checkpoint_reply(
        &mut self,
        request_id: u128,
        result: Result<CheckpointSummaryV1, SimErrorV1>,
    ) -> bool {
        let Some((pending_request, checkpoint_id)) = self.detail_request else {
            return false;
        };
        if pending_request != request_id {
            return false;
        }
        self.detail_request = None;
        match result {
            Ok(summary) => {
                if summary.checkpoint_id != checkpoint_id {
                    self.set_error(CheckpointError::unexpected(
                        CheckpointOperation::GetCheckpoint,
                        format!(
                            "GetCheckpoint returned {} while asked for {}",
                            summary.checkpoint_id, checkpoint_id
                        ),
                    ));
                    return true;
                }
                if let Some(existing) = self
                    .checkpoints
                    .iter_mut()
                    .find(|item| item.checkpoint_id == checkpoint_id)
                {
                    *existing = summary.clone();
                }
                self.inspected_checkpoint = Some(summary);
                self.last_error = None;
            }
            Err(error) => {
                self.set_error(CheckpointError::from_sim(
                    CheckpointOperation::GetCheckpoint,
                    &error,
                ));
            }
        }
        true
    }
    /// True while any checkpoint request/job poll is outstanding or a refresh
    /// is pending; drives bounded repaint scheduling in the UI.
    pub fn has_pending_work(&self) -> bool {
        self.list_request.is_some()
            || self.save_request.is_some()
            || self.restore_request.is_some()
            || self.fork_request.is_some()
            || self.job_request.is_some()
            || self.detail_request.is_some()
            || self.refresh_needed
            || self.job.as_ref().is_some_and(|job| {
                !job.exhausted
                    && matches!(job.status.state, JobStateV1::Queued | JobStateV1::Writing)
            })
    }
    pub fn take_refresh_needed(&mut self) -> bool {
        let needed = self.refresh_needed;
        self.refresh_needed = false;
        needed
    }
}
impl CheckpointError {
    fn with_detail(mut self, detail: String) -> Self {
        if self.detail.is_empty() {
            self.detail = detail;
        }
        self
    }
}
/// Localized reason label for the save dialog selector.
pub fn checkpoint_reason_label(lang: Language, reason: CheckpointReason) -> String {
    let key = match reason {
        CheckpointReason::Manual => "checkpoint.reason.manual",
        CheckpointReason::Autosave => "checkpoint.reason.autosave",
        CheckpointReason::Generation => "checkpoint.reason.generation",
        CheckpointReason::Milestone => "checkpoint.reason.milestone",
        CheckpointReason::Fork => "checkpoint.reason.fork",
        CheckpointReason::PopulationCrash => "checkpoint.reason.population_crash",
        CheckpointReason::Extinction => "checkpoint.reason.extinction",
        CheckpointReason::UserIntervention => "checkpoint.reason.user_intervention",
        CheckpointReason::BranchFork => "checkpoint.reason.branch_fork",
    };
    tr(lang, key)
}
/// Localized job state label (glyph + text; never color-only).
pub fn job_state_label(lang: Language, state: JobStateV1) -> String {
    match state {
        JobStateV1::Queued => format!("◷ {}", tr(lang, "checkpoint.job.queued")),
        JobStateV1::Writing => format!("✎ {}", tr(lang, "checkpoint.job.writing")),
        JobStateV1::Committed => format!("✓ {}", tr(lang, "checkpoint.job.committed")),
        JobStateV1::Failed => format!("⚠ {}", tr(lang, "checkpoint.job.failed")),
    }
}
