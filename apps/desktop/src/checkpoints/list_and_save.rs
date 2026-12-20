#[allow(unused_imports)]
use super::*;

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

    pub fn begin_user_query(&mut self) {
        if self
            .last_error
            .as_ref()
            .is_some_and(|error| error.operation.is_command())
        {
            self.clear_error();
        }
    }

    pub fn set_error(&mut self, error: CheckpointError) {
        // Both views already show the pending operation. A blocked second
        // click must not hide a poll failure or survive a successful commit.
        if error.message_key.is_some() && error.message_key == self.command_pending_hint() {
            return;
        }
        // A late list, detail or poll reply must not replace the cause of
        // a rejected command. A new user action clears the old error.
        if !error.operation.is_command()
            && self
                .last_error
                .as_ref()
                .is_some_and(|prior| prior.operation.is_command())
        {
            return;
        }
        if error.operation.is_command() {
            self.last_action = LastCheckpointAction::None;
        }
        if error.operation == CheckpointOperation::Save {
            self.clear_committed_job();
        }
        self.last_error = Some(error);
    }

    pub(super) fn clear_resolved_error(&mut self, operation: CheckpointOperation) {
        if self.last_error.as_ref().is_some_and(|error| {
            error.operation == operation
                || (operation == CheckpointOperation::Refresh
                    && error.operation == CheckpointOperation::LoadMore)
        }) {
            self.last_error = None;
        }
    }

    pub(super) fn ensure_known_branch(
        &mut self,
        branch_id: BranchId,
        name: Option<&str>,
        from: Option<BranchId>,
    ) {
        match self.branches.binary_search_by_key(&branch_id, |b| b.id) {
            Ok(index) => {
                let existing = &mut self.branches[index];
                if let Some(name) = name {
                    existing.name = Some(name.to_owned());
                }
                existing.forked_from = from.or(existing.forked_from);
            }
            Err(index) => self.branches.insert(
                index,
                KnownBranch {
                    id: branch_id,
                    name: name.map(str::to_owned),
                    forked_from: from,
                },
            ),
        }
    }

    pub fn observe_branch_page(
        &mut self,
        page: &vitagene_protocol::sim_v2_queries::BranchesViewV1,
    ) {
        if self.active_world != Some(page.world.world_id)
            || self.active_branch != Some(page.current_branch_id)
            || self.active_epoch != Some(page.snapshot.world_epoch)
        {
            return;
        }
        for row in &page.branches {
            self.ensure_known_branch(row.branch_id, Some(&row.branch_name), row.parent_branch_id);
        }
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
        if old_world.is_some_and(|old| old != world_id) {
            // Branch IDs and request numbers can be reused in another world.
            // Drop repository state but keep the user's unsent text.
            let mut fresh = Self::new(self.availability.clone());
            fresh.save_draft = self.save_draft.clone();
            fresh.branch_name_input = std::mem::take(&mut self.branch_name_input);
            *self = fresh;
        }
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

    pub(super) fn clear_list_for_branch_switch(&mut self) {
        self.checkpoints.clear();
        self.selected_checkpoint = None;
        self.inspected_checkpoint = None;
        self.detail_request = None;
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
                // Validate the entire page before showing any part of it.
                if list.checkpoints.iter().any(|row| {
                    row.branch_id != list.branch_id || self.active_world != Some(row.world_id)
                }) {
                    self.set_error(CheckpointError::unexpected(
                        operation,
                        "checkpoint summary belongs to a different world or branch",
                    ));
                    return true;
                }
                if pending.append {
                    let mut known: std::collections::BTreeSet<_> = self
                        .checkpoints
                        .iter()
                        .map(|row| row.checkpoint_id)
                        .collect();
                    for summary in list.checkpoints {
                        if known.insert(summary.checkpoint_id) {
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
                self.clear_resolved_error(operation);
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

    pub fn command_pending_hint(&self) -> Option<&'static str> {
        if self.save_request.is_some()
            || self.job.as_ref().is_some_and(|job| {
                matches!(job.status.state, JobStateV1::Queued | JobStateV1::Writing)
            })
        {
            Some("checkpoint.err.save_pending")
        } else if self.restore_request.is_some() || self.fork_request.is_some() {
            Some("checkpoint.err.activation_pending")
        } else {
            None
        }
    }

    pub(super) fn require_idle(
        &self,
        operation: CheckpointOperation,
    ) -> Result<(), CheckpointError> {
        if let Some(hint) = self.command_pending_hint() {
            return Err(CheckpointError::local(
                operation,
                SimErrorCode::Busy,
                true,
                hint,
            ));
        }
        Ok(())
    }

    pub fn browsing_other_branch(&self) -> bool {
        self.browse_branch.is_some() && self.browse_branch != self.active_branch
    }

    pub fn build_save_command(&self) -> Result<SaveCommandV1, CheckpointError> {
        self.require_idle(CheckpointOperation::Save)?;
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

    fn clear_committed_job(&mut self) {
        if self
            .job
            .as_ref()
            .is_some_and(|job| job.status.state == JobStateV1::Committed)
        {
            self.job = None;
        }
    }

    pub fn mark_save_sent(&mut self, request_id: u128, metadata: SaveMetadata) {
        // Never show a previous success as the result of a preflight refusal.
        self.clear_committed_job();
        if self
            .job
            .as_ref()
            .is_some_and(|job| job.status.state == JobStateV1::Failed)
        {
            self.job = None;
        }
        self.last_action = LastCheckpointAction::None;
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
}
