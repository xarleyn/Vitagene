#[allow(unused_imports)]
use super::*;

impl CheckpointsState {
    pub fn build_restore_command(
        &self,
        current_state: SimState,
    ) -> Result<RestoreCommandV1, CheckpointError> {
        self.require_idle(CheckpointOperation::Restore)?;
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
        let Some(summary) = self.selected_summary() else {
            return Err(CheckpointError::local(
                CheckpointOperation::Restore,
                SimErrorCode::CheckpointUnavailable,
                false,
                "checkpoint.err.unknown_checkpoint",
            ));
        };
        if Some(summary.branch_id) != self.active_branch {
            return Err(CheckpointError::local(
                CheckpointOperation::Restore,
                SimErrorCode::InvalidState,
                false,
                "checkpoint.err.fork_required",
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

    pub(super) fn apply_activation(&mut self, branch_id: BranchId, world_epoch: u64) {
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
        self.require_idle(CheckpointOperation::Fork)?;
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
            source_branch: self.selected_summary().map(|summary| summary.branch_id),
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
                self.ensure_known_branch(
                    fork.branch_id,
                    Some(&pending.branch_name),
                    pending.source_branch,
                );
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
                if self.branch_name_input.trim() == pending.branch_name {
                    self.branch_name_input.clear();
                }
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
                if self.active_world != Some(summary.world_id)
                    || self.browse_branch != Some(summary.branch_id)
                {
                    self.set_error(CheckpointError::unexpected(
                        CheckpointOperation::GetCheckpoint,
                        "checkpoint detail belongs to a different world or branch",
                    ));
                    return true;
                }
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
                self.clear_resolved_error(CheckpointOperation::GetCheckpoint);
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
    pub(super) fn with_detail(mut self, detail: String) -> Self {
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
