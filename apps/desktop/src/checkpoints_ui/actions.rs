#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    pub(crate) fn open_checkpoints(&mut self, cx: &mut Context<Self>) {
        if self.ui.overlay == Overlay::Checkpoints {
            self.ui.close_overlay();
            cx.notify();
            return;
        }
        self.sync_checkpoint_ui_prefs();
        self.checkpoints_sync_context();
        self.ui.open_overlay(Overlay::Checkpoints);
        self.refresh_checkpoint_branches();
        self.checkpoints_drive(Instant::now());
        cx.notify();
    }

    pub(crate) fn sync_checkpoint_ui_prefs(&mut self) {
        self.checkpoints.save_draft.reason = self.ui.checkpoint_reason;
        self.checkpoints.save_draft.pin = self.ui.checkpoint_pin;
    }

    pub(crate) fn checkpoints_sync_context(&mut self) {
        let status = self.bridge.status();
        self.checkpoints
            .set_availability(status.checkpoint_support.clone());
        if let (Some(world), Some(branch), Some(epoch)) =
            (status.world_id, status.branch_id, status.world_epoch)
        {
            self.checkpoints
                .observe_context(world, branch, epoch, status.tick, status.revision);
        }
    }

    /// Drives pending list refreshes and bounded job polling from the UI
    /// animation loop. Never blocks and never polls faster than
    /// `JOB_POLL_INTERVAL`.
    pub(crate) fn checkpoints_drive(&mut self, now: Instant) {
        self.checkpoints_sync_context();
        if self.checkpoints.take_refresh_needed() {
            if !self.checkpoints.is_available() {
                // Persistence is unavailable; surface the honest reason when
                // the user explicitly refreshes, not as a fake empty list.
            } else {
                self.checkpoints_request_refresh(false);
            }
        }
        if let Some(job_id) = self.checkpoints.due_job_poll(now) {
            match self.bridge.get_job(job_id) {
                Ok(request_id) => {
                    self.checkpoints.mark_job_request(request_id, job_id);
                    self.poll_requested = true;
                }
                Err(error) => self.checkpoints.on_job_send_error(job_id, &error),
            }
        }
    }

    pub(crate) fn checkpoints_has_pending_work(&self) -> bool {
        self.checkpoints.has_pending_work()
    }

    pub(crate) fn checkpoints_request_refresh(&mut self, append: bool) {
        let branch = self
            .checkpoints
            .browse_branch
            .or_else(|| self.bridge.status().branch_id)
            .or(self.checkpoints.active_branch);
        let Some(branch) = branch else {
            return;
        };
        match self.checkpoints.begin_refresh(branch, append) {
            Ok(Some(intent)) => {
                match self.bridge.get_checkpoints(
                    intent.branch_id,
                    CHECKPOINT_PAGE_LIMIT,
                    intent.cursor,
                ) {
                    Ok(request_id) => {
                        self.checkpoints.mark_list_request(
                            request_id,
                            intent.branch_id,
                            intent.append,
                        );
                        self.poll_requested = true;
                    }
                    Err(error) => self.checkpoints.on_list_send_error(intent.append, &error),
                }
            }
            Ok(None) => {}
            Err(error) => self.checkpoints.last_error = Some(error),
        }
    }

    pub(crate) fn checkpoints_refresh_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_sync_context();
        self.checkpoints.begin_user_query();
        self.refresh_checkpoint_branches();
        self.checkpoints_request_refresh(false);
        cx.notify();
    }

    pub(crate) fn checkpoints_load_more_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_sync_context();
        self.checkpoints.begin_user_query();
        self.checkpoints_request_refresh(true);
        cx.notify();
    }

    pub(crate) fn checkpoints_select_branch_action(
        &mut self,
        branch_id: BranchId,
        cx: &mut Context<Self>,
    ) {
        if self.checkpoints.select_browse_branch(branch_id) {
            self.checkpoints_request_refresh(false);
        }
        cx.notify();
    }

    pub(crate) fn checkpoints_save_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_sync_context();
        let command = match self.checkpoints.build_save_command() {
            Ok(command) => command,
            Err(error) => {
                self.checkpoints.set_error(error);
                cx.notify();
                return;
            }
        };
        self.submit_world_save(command);
        cx.notify();
    }

    pub(crate) fn submit_world_save(&mut self, command: vitagene_protocol::sim::SaveCommandV1) {
        let metadata = SaveMetadata {
            reason: command.reason,
            label: command.label.clone(),
            pin: command.pin,
        };
        match self.bridge.save_checkpoint(command) {
            Ok(request_id) => {
                self.checkpoints.mark_save_sent(request_id, metadata);
                self.poll_requested = true;
            }
            Err(error) => self.checkpoints.on_save_send_error(&error),
        }
    }

    pub(crate) fn checkpoints_restore_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_sync_context();
        let state = self.bridge.status().state;
        let command = match self.checkpoints.build_restore_command(state) {
            Ok(command) => command,
            Err(error) => {
                self.checkpoints.set_error(error);
                cx.notify();
                return;
            }
        };
        match self.bridge.restore_checkpoint(command) {
            Ok(request_id) => {
                self.checkpoints
                    .mark_restore_sent(request_id, command.checkpoint_id);
                self.poll_requested = true;
            }
            Err(error) => self.checkpoints.on_restore_send_error(&error),
        }
        cx.notify();
    }

    pub(crate) fn checkpoints_fork_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_sync_context();
        let state = self.bridge.status().state;
        let command = match self.checkpoints.build_fork_command(state) {
            Ok(command) => command,
            Err(error) => {
                self.checkpoints.set_error(error);
                cx.notify();
                return;
            }
        };
        match self.bridge.fork_checkpoint(command.clone()) {
            Ok(request_id) => {
                self.checkpoints.mark_fork_sent(
                    request_id,
                    command.checkpoint_id,
                    command.branch_name,
                );
                self.poll_requested = true;
            }
            Err(error) => self.checkpoints.on_fork_send_error(&error),
        }
        cx.notify();
    }

    pub(crate) fn checkpoints_inspect_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_sync_context();
        self.checkpoints.begin_user_query();
        let checkpoint_id = match self.checkpoints.begin_inspect_selected() {
            Ok(id) => id,
            Err(error) => {
                self.checkpoints.last_error = Some(error);
                cx.notify();
                return;
            }
        };
        match self.bridge.get_checkpoint(checkpoint_id) {
            Ok(request_id) => {
                self.checkpoints
                    .mark_detail_request(request_id, checkpoint_id);
                self.poll_requested = true;
            }
            Err(error) => self.checkpoints.on_detail_send_error(&error),
        }
        cx.notify();
    }

    pub(crate) fn checkpoints_retry_job_action(&mut self, cx: &mut Context<Self>) {
        if self.checkpoints.retry_job_poll(Instant::now()) {
            self.poll_requested = true;
        }
        cx.notify();
    }

    pub(crate) fn checkpoints_set_reason(
        &mut self,
        reason: CheckpointReason,
        cx: &mut Context<Self>,
    ) {
        self.checkpoints.set_save_reason(reason);
        self.ui.checkpoint_reason = reason;
        self.checkpoints.clear_error();
        cx.notify();
    }

    pub(crate) fn checkpoints_toggle_pin(&mut self, cx: &mut Context<Self>) {
        self.checkpoints.toggle_save_pin();
        self.ui.checkpoint_pin = self.checkpoints.save_draft.pin;
        cx.notify();
    }

    pub(crate) fn checkpoints_select_action(
        &mut self,
        checkpoint_id: CheckpointId,
        cx: &mut Context<Self>,
    ) {
        self.checkpoints.select_checkpoint(checkpoint_id);
        cx.notify();
    }

    pub(crate) fn checkpoints_focus_field(
        &mut self,
        focus: CheckpointFocus,
        cx: &mut Context<Self>,
    ) {
        self.checkpoints.focus = focus;
        cx.notify();
    }

    pub(crate) fn handle_checkpoint_command_reply(
        &mut self,
        reply: crate::sim_bridge::CheckpointReply,
        now: Instant,
    ) {
        let Some(operation) = self.checkpoints.pending_command_operation(reply.request_id) else {
            return;
        };
        let lang = self.ui.language;
        match operation {
            CheckpointOperation::Save => {
                let result = match reply.result {
                    Ok(Some(SimReplyResultV1::Job(job))) => Ok(job),
                    Ok(Some(other)) => Err(unexpected_error(tr_fmt(
                        lang,
                        "checkpoint.save.unexpected_payload",
                        &[&format!("{other:?}")],
                    ))),
                    Ok(None) => Err(unexpected_error(tr(lang, "checkpoint.save.empty_reply"))),
                    Err(error) => Err(error),
                };
                self.checkpoints
                    .on_save_reply(reply.request_id, result, now);
                if matches!(
                    self.checkpoints.last_action,
                    LastCheckpointAction::Saved { .. }
                ) {
                    self.record_onboarding_event(OnboardingEvent::CheckpointCommitted);
                }
            }
            CheckpointOperation::Restore => {
                let result = match reply.result {
                    Ok(Some(SimReplyResultV1::Restore(restore))) => Ok(restore),
                    Ok(Some(SimReplyResultV1::Job(_))) => {
                        Err(unexpected_error(tr(lang, "checkpoint.restore.job_shape")))
                    }
                    Ok(Some(_)) => Err(unexpected_error(tr(lang, "checkpoint.restore.unexpected"))),
                    Ok(None) => Err(unexpected_error(tr(lang, "checkpoint.restore.empty"))),
                    Err(error) => Err(error),
                };
                self.checkpoints.on_restore_reply(reply.request_id, result);
            }
            CheckpointOperation::Fork => {
                let result = match reply.result {
                    Ok(Some(SimReplyResultV1::Fork(fork))) => Ok(fork),
                    Ok(Some(SimReplyResultV1::Job(_))) => {
                        Err(unexpected_error(tr(lang, "checkpoint.fork.job_shape")))
                    }
                    Ok(Some(_)) => Err(unexpected_error(tr(lang, "checkpoint.fork.unexpected"))),
                    Ok(None) => Err(unexpected_error(tr(lang, "checkpoint.fork.empty"))),
                    Err(error) => Err(error),
                };
                self.checkpoints.on_fork_reply(reply.request_id, result);
                if matches!(
                    self.checkpoints.last_action,
                    LastCheckpointAction::Forked { .. }
                ) {
                    self.record_onboarding_event(OnboardingEvent::Forked);
                    // A fork creates a new branch: refresh Timeline/World
                    // Browser branch + lineage views even if the frame context
                    // has not changed yet.
                    self.timeline.request_refresh();
                    self.world_browser.request_refresh();
                }
            }
            _ => {}
        }
        self.checkpoints_sync_context();
        if self.checkpoints.take_refresh_needed() {
            self.checkpoints_request_refresh(false);
        }
        self.poll_requested = true;
    }

    pub(crate) fn handle_checkpoint_query_reply(
        &mut self,
        reply: &QueryReply,
        now: Instant,
    ) -> bool {
        let lang = self.ui.language;
        if let Some(append) = self.checkpoints.list_request_append(reply.request_id) {
            let result = match &reply.result {
                Ok(SimReplyResultV1::Checkpoints(list)) => Ok(list.clone()),
                Ok(other) => Err(unexpected_error(tr_fmt(
                    lang,
                    "checkpoint.list.unexpected",
                    &[&format!("{other:?}")],
                ))),
                Err(error) => Err(error.clone()),
            };
            let _ = append;
            self.checkpoints.on_list_reply(reply.request_id, result);
            if self.checkpoints.take_refresh_needed() {
                self.checkpoints_request_refresh(false);
            }
            return true;
        }
        if self.checkpoints.detail_request_matches(reply.request_id) {
            let result = match &reply.result {
                Ok(SimReplyResultV1::Checkpoint(summary)) => Ok((**summary).clone()),
                Ok(other) => Err(unexpected_error(tr_fmt(
                    lang,
                    "checkpoint.detail.unexpected",
                    &[&format!("{other:?}")],
                ))),
                Err(error) => Err(error.clone()),
            };
            self.checkpoints
                .on_checkpoint_reply(reply.request_id, result);
            return true;
        }
        if self.checkpoints.job_request_matches(reply.request_id) {
            let result = match &reply.result {
                Ok(SimReplyResultV1::Job(job)) => Ok(job.clone()),
                Ok(other) => Err(unexpected_error(tr_fmt(
                    lang,
                    "checkpoint.job.unexpected",
                    &[&format!("{other:?}")],
                ))),
                Err(error) => Err(error.clone()),
            };
            self.checkpoints.on_job_reply(reply.request_id, result, now);
            if matches!(
                self.checkpoints.last_action,
                LastCheckpointAction::Saved { .. }
            ) {
                self.record_onboarding_event(OnboardingEvent::CheckpointCommitted);
            }
            if self.checkpoints.take_refresh_needed() {
                self.checkpoints_request_refresh(false);
            }
            return true;
        }
        false
    }

    // ------------------------------------------------------------------
    // Keyboard handling inside the overlay
    // ------------------------------------------------------------------
    pub(crate) fn checkpoints_handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            self.close_overlay(cx);
            return;
        }
        if key == "tab" {
            self.checkpoints.cycle_focus(!modifiers.shift);
            cx.notify();
            return;
        }
        if key == "f5" {
            self.checkpoints_refresh_action(cx);
            return;
        }
        match self.checkpoints.focus {
            CheckpointFocus::Label => match key {
                "enter" => self.checkpoints_save_action(cx),
                "backspace" => {
                    self.checkpoints.save_label_backspace();
                    cx.notify();
                }
                "space" => {
                    if !event.is_held {
                        self.checkpoints.save_label_push(' ');
                        cx.notify();
                    }
                }
                _ => {
                    let text = event.keystroke.key_char.as_deref().unwrap_or(key);
                    if !event.is_held
                        && text.chars().count() == 1
                        && let Some(ch) = text.chars().next()
                    {
                        self.checkpoints.save_label_push(ch);
                        cx.notify();
                    }
                }
            },
            CheckpointFocus::Branch => match key {
                "enter" => self.checkpoints_fork_action(cx),
                "backspace" => {
                    self.checkpoints.branch_name_backspace();
                    cx.notify();
                }
                "space" => {
                    if !event.is_held {
                        self.checkpoints.branch_name_push(' ');
                        cx.notify();
                    }
                }
                _ => {
                    let text = event.keystroke.key_char.as_deref().unwrap_or(key);
                    if !event.is_held
                        && text.chars().count() == 1
                        && let Some(ch) = text.chars().next()
                    {
                        self.checkpoints.branch_name_push(ch);
                        cx.notify();
                    }
                }
            },
            CheckpointFocus::List => match key {
                "up" => {
                    self.checkpoints.select_relative_checkpoint(-1);
                    cx.notify();
                }
                "down" => {
                    self.checkpoints.select_relative_checkpoint(1);
                    cx.notify();
                }
                "enter" => self.checkpoints_restore_action(cx),
                _ => {}
            },
            CheckpointFocus::Actions => {
                if key == "enter" {
                    self.checkpoints_save_action(cx);
                }
            }
        }
    }
}
