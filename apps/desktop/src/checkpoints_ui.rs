//! GPUI rendering and desktop wiring for the Checkpoints / Timeline panel
//! (VIT-80). Transport requests go through `SimBridge`; state updates are
//! pure and deterministic in [`crate::checkpoints`].
use super::*;
use crate::checkpoints::{
    CHECKPOINT_PAGE_LIMIT, CheckpointFocus, CheckpointOperation, LastCheckpointAction,
    SaveMetadata, checkpoint_reason_label, job_state_label,
};
use crate::i18n::{Language, sanitize_display, tr};
use crate::sim_bridge::QueryReply;
use std::time::Instant;
use vitagene_protocol::sim::{
    CheckpointSummaryV1, JobStateV1, SimErrorCode, SimErrorV1, SimReplyResultV1,
};
use vitagene_protocol::{BranchId, CheckpointId, CheckpointReason};
impl VitageneDesktop {
    pub(super) fn open_checkpoints(&mut self, cx: &mut Context<Self>) {
        if self.ui.overlay == Overlay::Checkpoints {
            self.ui.close_overlay();
            cx.notify();
            return;
        }
        self.sync_checkpoint_ui_prefs();
        self.checkpoints_sync_context();
        self.ui.open_overlay(Overlay::Checkpoints);
        self.checkpoints_drive(Instant::now());
        cx.notify();
    }
    pub(super) fn sync_checkpoint_ui_prefs(&mut self) {
        self.checkpoints.save_draft.reason = self.ui.checkpoint_reason;
        self.checkpoints.save_draft.pin = self.ui.checkpoint_pin;
    }
    pub(super) fn checkpoints_sync_context(&mut self) {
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
    pub(super) fn checkpoints_drive(&mut self, now: Instant) {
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
    pub(super) fn checkpoints_has_pending_work(&self) -> bool {
        self.checkpoints.has_pending_work()
    }
    pub(super) fn checkpoints_request_refresh(&mut self, append: bool) {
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
    pub(super) fn checkpoints_refresh_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_sync_context();
        self.checkpoints_request_refresh(false);
        cx.notify();
    }
    pub(super) fn checkpoints_load_more_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_sync_context();
        self.checkpoints_request_refresh(true);
        cx.notify();
    }
    pub(super) fn checkpoints_select_branch_action(
        &mut self,
        branch_id: BranchId,
        cx: &mut Context<Self>,
    ) {
        if self.checkpoints.select_browse_branch(branch_id) {
            self.checkpoints_request_refresh(false);
        }
        cx.notify();
    }
    pub(super) fn checkpoints_save_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_sync_context();
        let command = match self.checkpoints.build_save_command() {
            Ok(command) => command,
            Err(error) => {
                self.checkpoints.last_error = Some(error);
                cx.notify();
                return;
            }
        };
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
        cx.notify();
    }
    pub(super) fn checkpoints_restore_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_sync_context();
        let state = self.bridge.status().state;
        let command = match self.checkpoints.build_restore_command(state) {
            Ok(command) => command,
            Err(error) => {
                self.checkpoints.last_error = Some(error);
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
    pub(super) fn checkpoints_fork_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_sync_context();
        let state = self.bridge.status().state;
        let command = match self.checkpoints.build_fork_command(state) {
            Ok(command) => command,
            Err(error) => {
                self.checkpoints.last_error = Some(error);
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
    pub(super) fn checkpoints_inspect_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_sync_context();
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
    pub(super) fn checkpoints_retry_job_action(&mut self, cx: &mut Context<Self>) {
        if self.checkpoints.retry_job_poll(Instant::now()) {
            self.poll_requested = true;
        }
        cx.notify();
    }
    pub(super) fn checkpoints_set_reason(
        &mut self,
        reason: CheckpointReason,
        cx: &mut Context<Self>,
    ) {
        self.checkpoints.set_save_reason(reason);
        self.ui.checkpoint_reason = reason;
        self.checkpoints.clear_error();
        cx.notify();
    }
    pub(super) fn checkpoints_toggle_pin(&mut self, cx: &mut Context<Self>) {
        self.checkpoints.toggle_save_pin();
        self.ui.checkpoint_pin = self.checkpoints.save_draft.pin;
        cx.notify();
    }
    pub(super) fn checkpoints_select_action(
        &mut self,
        checkpoint_id: CheckpointId,
        cx: &mut Context<Self>,
    ) {
        self.checkpoints.select_checkpoint(checkpoint_id);
        cx.notify();
    }
    pub(super) fn checkpoints_focus_field(
        &mut self,
        focus: CheckpointFocus,
        cx: &mut Context<Self>,
    ) {
        self.checkpoints.focus = focus;
        cx.notify();
    }
    pub(super) fn handle_checkpoint_command_reply(
        &mut self,
        reply: crate::sim_bridge::CheckpointReply,
        now: Instant,
    ) {
        let Some(operation) = self.checkpoints.pending_command_operation(reply.request_id) else {
            return;
        };
        match operation {
            CheckpointOperation::Save => {
                let result = match reply.result {
                    Ok(Some(SimReplyResultV1::Job(job))) => Ok(job),
                    Ok(Some(other)) => Err(unexpected_error(format!(
                        "Save returned an unexpected reply payload: {other:?}"
                    ))),
                    Ok(None) => Err(unexpected_error(
                        "Save returned an Empty reply without a JobStatusV1".to_owned(),
                    )),
                    Err(error) => Err(error),
                };
                self.checkpoints
                    .on_save_reply(reply.request_id, result, now);
            }
            CheckpointOperation::Restore => {
                let result = match reply.result {
                    Ok(Some(SimReplyResultV1::Restore(restore))) => Ok(restore),
                    Ok(Some(SimReplyResultV1::Job(_))) => Err(unexpected_error(
                        "Restore returned JobStatusV1; this host/protocol shape does not carry the restored branch/epoch/tick without a RestoreResultV1"
                            .to_owned(),
                    )),
                    Ok(Some(_)) => Err(unexpected_error(
                        "Restore returned an unexpected reply payload".to_owned(),
                    )),
                    Ok(None) => Err(unexpected_error(
                        "Restore returned an Empty reply".to_owned(),
                    )),
                    Err(error) => Err(error),
                };
                self.checkpoints.on_restore_reply(reply.request_id, result);
            }
            CheckpointOperation::Fork => {
                let result = match reply.result {
                    Ok(Some(SimReplyResultV1::Fork(fork))) => Ok(fork),
                    Ok(Some(SimReplyResultV1::Job(_))) => Err(unexpected_error(
                        "Fork returned JobStatusV1; this host/protocol shape does not carry the forked branch/epoch/tick without a ForkResultV1"
                            .to_owned(),
                    )),
                    Ok(Some(_)) => Err(unexpected_error(
                        "Fork returned an unexpected reply payload".to_owned(),
                    )),
                    Ok(None) => Err(unexpected_error(
                        "Fork returned an Empty reply".to_owned(),
                    )),
                    Err(error) => Err(error),
                };
                self.checkpoints.on_fork_reply(reply.request_id, result);
                if matches!(
                    self.checkpoints.last_action,
                    LastCheckpointAction::Forked { .. }
                ) {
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
    pub(super) fn handle_checkpoint_query_reply(
        &mut self,
        reply: &QueryReply,
        now: Instant,
    ) -> bool {
        if let Some(append) = self.checkpoints.list_request_append(reply.request_id) {
            let result = match &reply.result {
                Ok(SimReplyResultV1::Checkpoints(list)) => Ok(list.clone()),
                Ok(other) => Err(unexpected_error(format!(
                    "GetCheckpoints returned an unexpected reply payload: {other:?}"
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
                Ok(other) => Err(unexpected_error(format!(
                    "GetCheckpoint returned an unexpected reply payload: {other:?}"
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
                Ok(other) => Err(unexpected_error(format!(
                    "GetJob returned an unexpected reply payload: {other:?}"
                ))),
                Err(error) => Err(error.clone()),
            };
            self.checkpoints.on_job_reply(reply.request_id, result, now);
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
    pub(super) fn checkpoints_handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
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
    // ------------------------------------------------------------------
    // Rendering
    // ------------------------------------------------------------------
    fn checkpoint_focus_border(&self, focus: CheckpointFocus) -> u32 {
        if self.checkpoints.focus == focus {
            CYAN
        } else {
            LINE
        }
    }
    fn checkpoint_identity_line(&self, lang: Language) -> Div {
        let world = self
            .checkpoints
            .active_world
            .map(|id| short_hex(&id.to_hex(), 12))
            .unwrap_or_else(|| "—".to_string());
        let branch = self
            .checkpoints
            .active_branch
            .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
            .unwrap_or_else(|| "—".to_string());
        let epoch = self
            .checkpoints
            .active_epoch
            .map(|epoch| epoch.to_string())
            .unwrap_or_else(|| "—".to_string());
        let browse = self
            .checkpoints
            .browse_branch
            .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
            .unwrap_or_else(|| "—".to_string());
        div()
            .flex()
            .flex_col()
            .child(Self::metric_row(tr(lang, "checkpoint.active_world"), world))
            .child(Self::metric_row(
                tr(lang, "checkpoint.active_branch"),
                branch,
            ))
            .child(Self::metric_row(tr(lang, "checkpoint.active_epoch"), epoch))
            .child(Self::metric_row(
                tr(lang, "checkpoint.browse_branch"),
                browse,
            ))
    }
    fn checkpoint_save_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let draft = &self.checkpoints.save_draft;
        let label_text = if draft.label.is_empty() {
            tr(lang, "checkpoint.label_placeholder")
        } else {
            sanitize_display(&draft.label)
        };
        let label_color = if draft.label.is_empty() { MUTED } else { TEXT };
        let label_input = div()
            .id("checkpoint-label-input")
            .flex_1()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(self.checkpoint_focus_border(CheckpointFocus::Label)))
            .bg(rgb(PANEL_ALT))
            .text_xs()
            .text_color(rgb(label_color))
            .cursor_pointer()
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.checkpoints_focus_field(CheckpointFocus::Label, cx);
            }))
            .child(format!(
                "{} {}",
                if self.checkpoints.focus == CheckpointFocus::Label {
                    "▸"
                } else {
                    "·"
                },
                label_text
            ));
        let reason_buttons = CheckpointReason::ALL
            .into_iter()
            .map(|reason| {
                let active = draft.reason == reason;
                Self::compact_button(
                    match reason {
                        CheckpointReason::Manual => "checkpoint-reason-manual",
                        CheckpointReason::Autosave => "checkpoint-reason-autosave",
                        CheckpointReason::Generation => "checkpoint-reason-generation",
                        CheckpointReason::Milestone => "checkpoint-reason-milestone",
                        CheckpointReason::Fork => "checkpoint-reason-fork",
                        CheckpointReason::PopulationCrash => "checkpoint-reason-population-crash",
                        CheckpointReason::Extinction => "checkpoint-reason-extinction",
                        CheckpointReason::UserIntervention => "checkpoint-reason-user-intervention",
                        CheckpointReason::BranchFork => "checkpoint-reason-branch-fork",
                    },
                    format!(
                        "{} {}",
                        if active { "●" } else { "○" },
                        checkpoint_reason_label(lang, reason)
                    ),
                    active,
                    CYAN,
                    cx,
                    move |this, _window, cx| this.checkpoints_set_reason(reason, cx),
                )
            })
            .collect::<Vec<_>>();
        let pin_label = if draft.pin {
            tr(lang, "checkpoint.pin_on")
        } else {
            tr(lang, "checkpoint.pin_off")
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "checkpoint.save_title")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "checkpoint.label")),
                    )
                    .child(label_input),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "checkpoint.reason")),
                    )
                    .children(reason_buttons),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Self::compact_button(
                        "checkpoint-pin-toggle",
                        pin_label,
                        draft.pin,
                        AMBER,
                        cx,
                        |this, _window, cx| this.checkpoints_toggle_pin(cx),
                    ))
                    .child(Self::compact_button(
                        "checkpoint-save-button",
                        tr(lang, "checkpoint.save_button"),
                        self.checkpoints.is_available(),
                        CYAN,
                        cx,
                        |this, _window, cx| this.checkpoints_save_action(cx),
                    )),
            )
    }
    fn checkpoint_job_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "checkpoint.save_status")),
            );
        if let Some(job) = &self.checkpoints.job {
            let state_text = job_state_label(lang, job.status.state);
            let checkpoint = job
                .status
                .checkpoint_id
                .map(|id| format!("{}…", short_hex(&id.to_hex(), 16)))
                .unwrap_or_else(|| "—".to_string());
            let capture_tick = job
                .status
                .capture_tick
                .map(|tick| tick.to_string())
                .unwrap_or_else(|| "—".to_string());
            body = body
                .child(Self::metric_row(
                    tr(lang, "checkpoint.job_id"),
                    format!("#{}", job.job_id.as_u64()),
                ))
                .child(Self::metric_row(
                    tr(lang, "checkpoint.job_polls"),
                    format!("{} · {}", job.polls, state_text),
                ))
                .child(Self::metric_row(
                    tr(lang, "checkpoint.job_capture_tick"),
                    capture_tick,
                ))
                .child(Self::metric_row(
                    tr(lang, "checkpoint.job_checkpoint"),
                    checkpoint,
                ));
            if let Some(error) = &job.status.error {
                body = body.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                    "⚠ {} · {}",
                    error.code.name(),
                    sanitize_display(&error.detail)
                )));
            }
            if job.exhausted && matches!(job.status.state, JobStateV1::Queued | JobStateV1::Writing)
            {
                body = body.child(Self::compact_button(
                    "checkpoint-job-retry",
                    tr(lang, "checkpoint.job_retry"),
                    false,
                    AMBER,
                    cx,
                    |this, _window, cx| this.checkpoints_retry_job_action(cx),
                ));
            }
        } else {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "checkpoint.job_none")),
            );
        }
        body
    }
    fn checkpoint_row(
        &self,
        lang: Language,
        index: usize,
        summary: &CheckpointSummaryV1,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = self.checkpoints.selected_checkpoint == Some(summary.checkpoint_id);
        let glyph = if selected { "▸" } else { "·" };
        let label = summary
            .label
            .as_deref()
            .map(sanitize_display)
            .unwrap_or_else(|| format!("{}…", short_hex(&summary.checkpoint_id.to_hex(), 16)));
        let pin = if summary.pinned {
            tr(lang, "checkpoint.pinned_yes")
        } else {
            tr(lang, "checkpoint.pinned_no")
        };
        let reasons = summary
            .reasons
            .iter()
            .map(|reason| checkpoint_reason_label(lang, *reason))
            .collect::<Vec<_>>()
            .join(", ");
        let checkpoint_id = summary.checkpoint_id;
        div()
            .id(SharedString::from(format!("checkpoint-row-{index}")))
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(if selected { CYAN } else { LINE }))
            .bg(rgb(if selected { 0x0E2635 } else { PANEL_ALT }))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.checkpoints_select_action(checkpoint_id, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if selected { CYAN } else { TEXT }))
                            .child(format!(
                                "{glyph} {} {} · {}",
                                tr(lang, "checkpoint.tick"),
                                summary.tick,
                                label
                            )),
                    )
                    .child(div().text_xs().text_color(rgb(AMBER)).child(pin)),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{} {}… · {} {}… · {}",
                tr(lang, "checkpoint.branch_id"),
                short_hex(&summary.branch_id.to_hex(), 8),
                tr(lang, "checkpoint.state_hash"),
                short_hex(&summary.state_hash.to_hex(), 12),
                tr(lang, "checkpoint.created_unavailable")
            )))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{} {} · {}: {}",
                tr(lang, "checkpoint.reasons"),
                if reasons.is_empty() {
                    "—".to_string()
                } else {
                    reasons
                },
                tr(lang, "checkpoint.epoch_unavailable"),
                if selected {
                    tr(lang, "checkpoint.branch_active_tag")
                } else {
                    "—".to_string()
                }
            )))
    }
    fn checkpoint_list_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "checkpoint.list_title")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(Self::compact_button(
                                "checkpoint-refresh",
                                tr(lang, "checkpoint.refresh"),
                                false,
                                CYAN,
                                cx,
                                |this, _window, cx| this.checkpoints_refresh_action(cx),
                            ))
                            .child(Self::compact_button(
                                "checkpoint-load-more",
                                tr(lang, "checkpoint.load_more"),
                                false,
                                CYAN,
                                cx,
                                |this, _window, cx| this.checkpoints_load_more_action(cx),
                            )),
                    ),
            );
        if self.checkpoints.list_loading {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "checkpoint.list_loading")),
            );
        }
        if self.checkpoints.checkpoints.is_empty() && !self.checkpoints.list_loading {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "checkpoint.list_empty")),
            );
        }
        let rows = self
            .checkpoints
            .checkpoints
            .iter()
            .enumerate()
            .map(|(index, summary)| self.checkpoint_row(lang, index, summary, cx))
            .collect::<Vec<_>>();
        body = body
            .child(
                div()
                    .id("checkpoint-list-scroll")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .max_h(scaled_rem(260.0))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Self::compact_button(
                        "checkpoint-inspect",
                        tr(lang, "checkpoint.inspect"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.checkpoints_inspect_action(cx),
                    ))
                    .child(Self::compact_button(
                        "checkpoint-restore",
                        tr(lang, "checkpoint.restore"),
                        self.checkpoints.is_available(),
                        CYAN,
                        cx,
                        |this, _window, cx| this.checkpoints_restore_action(cx),
                    )),
            );
        body
    }
    fn checkpoint_fork_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let branch_text = if self.checkpoints.branch_name_input.is_empty() {
            tr(lang, "checkpoint.branch_placeholder")
        } else {
            sanitize_display(&self.checkpoints.branch_name_input)
        };
        let branch_color = if self.checkpoints.branch_name_input.is_empty() {
            MUTED
        } else {
            TEXT
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "checkpoint.fork_title")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "checkpoint.branch_name")),
                    )
                    .child(
                        div()
                            .id("checkpoint-branch-input")
                            .flex_1()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(
                                rgb(self.checkpoint_focus_border(CheckpointFocus::Branch)),
                            )
                            .bg(rgb(PANEL))
                            .text_xs()
                            .text_color(rgb(branch_color))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.checkpoints_focus_field(CheckpointFocus::Branch, cx);
                            }))
                            .child(format!(
                                "{} {}",
                                if self.checkpoints.focus == CheckpointFocus::Branch {
                                    "▸"
                                } else {
                                    "·"
                                },
                                branch_text
                            )),
                    )
                    .child(Self::compact_button(
                        "checkpoint-fork",
                        tr(lang, "checkpoint.fork"),
                        self.checkpoints.is_available(),
                        AMBER,
                        cx,
                        |this, _window, cx| this.checkpoints_fork_action(cx),
                    )),
            )
    }
    fn checkpoint_last_action_section(&self, lang: Language) -> Div {
        let text = match &self.checkpoints.last_action {
            LastCheckpointAction::None => tr(lang, "checkpoint.action.none"),
            LastCheckpointAction::Saved {
                job_id,
                checkpoint_id,
                tick,
                ..
            } => tr_fmt(
                lang,
                "checkpoint.action.saved",
                &[
                    &job_id.as_u64().to_string(),
                    &short_hex(&checkpoint_id.to_hex(), 16),
                    &tick
                        .map(|t| t.to_string())
                        .unwrap_or_else(|| "—".to_string()),
                ],
            ),
            LastCheckpointAction::Restored {
                checkpoint_id,
                branch_id,
                world_epoch,
                tick,
                revision,
            } => tr_fmt(
                lang,
                "checkpoint.action.restored",
                &[
                    &short_hex(&checkpoint_id.to_hex(), 16),
                    &short_hex(&branch_id.to_hex(), 12),
                    &world_epoch.to_string(),
                    &tick.to_string(),
                    &revision.to_string(),
                ],
            ),
            LastCheckpointAction::Forked {
                checkpoint_id,
                branch_id: _,
                world_epoch,
                tick,
                revision,
                branch_name,
            } => tr_fmt(
                lang,
                "checkpoint.action.forked",
                &[
                    &sanitize_display(branch_name),
                    &short_hex(&checkpoint_id.to_hex(), 16),
                    &world_epoch.to_string(),
                    &tick.to_string(),
                    &revision.to_string(),
                ],
            ),
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "checkpoint.last_action")),
            )
            .child(div().text_xs().text_color(rgb(TEAL)).child(text))
    }
    fn checkpoint_inspected_section(&self, lang: Language) -> Option<Div> {
        let summary = self.checkpoints.inspected_checkpoint.as_ref()?;
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_sm()
                .border_1()
                .border_color(rgb(LINE))
                .bg(rgb(PANEL_ALT))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(CYAN))
                        .child(tr(lang, "checkpoint.inspected_title")),
                )
                .child(Self::metric_row(
                    tr(lang, "checkpoint.label"),
                    summary
                        .label
                        .as_deref()
                        .map(sanitize_display)
                        .unwrap_or_else(|| "—".to_string()),
                ))
                .child(Self::metric_row(
                    tr(lang, "checkpoint.tick"),
                    summary.tick.to_string(),
                ))
                .child(Self::metric_row(
                    tr(lang, "checkpoint.state_hash"),
                    short_hex(&summary.state_hash.to_hex(), 24),
                )),
        )
    }
    pub(super) fn checkpoints_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let availability_badge = match &self.checkpoints.availability {
            crate::sim_bridge::CheckpointSupport::Available { directory } => format!(
                "● {} · {}: {}",
                tr(lang, "checkpoint.available"),
                tr(lang, "checkpoint.repo"),
                sanitize_display(directory)
            ),
            crate::sim_bridge::CheckpointSupport::Unavailable(reason) => format!(
                "◇ {}: {}",
                tr(lang, "checkpoint.unavailable"),
                sanitize_display(reason)
            ),
        };
        let availability_color = if self.checkpoints.is_available() {
            TEAL
        } else {
            AMBER
        };
        let branch_buttons = self
            .checkpoints
            .branches
            .iter()
            .map(|branch| {
                let browsing = self.checkpoints.browse_branch == Some(branch.id);
                let active = self.checkpoints.active_branch == Some(branch.id);
                let name = branch
                    .name
                    .as_deref()
                    .map(sanitize_display)
                    .unwrap_or_else(|| format!("{}…", short_hex(&branch.id.to_hex(), 10)));
                let label = format!(
                    "{} {} {}{}",
                    if browsing { "▸" } else { "·" },
                    name,
                    if active {
                        format!(" [{}]", tr(lang, "checkpoint.branch_active_tag"))
                    } else {
                        String::new()
                    },
                    if branch.forked_from.is_some() {
                        format!(" ({})", tr(lang, "checkpoint.branch_forked"))
                    } else {
                        String::new()
                    }
                );
                let id = branch.id;
                div()
                    .id(SharedString::from(format!(
                        "checkpoint-branch-select-{}",
                        branch.id.to_hex()
                    )))
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if browsing { CYAN } else { LINE }))
                    .bg(rgb(if browsing { 0x0E2635 } else { 0x0A131D }))
                    .text_xs()
                    .text_color(rgb(if browsing { CYAN } else { MUTED }))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(0x12283A)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        window.focus(&this.focus_handle, cx);
                        this.checkpoints_select_branch_action(id, cx);
                    }))
                    .child(label)
            })
            .collect::<Vec<_>>();
        let mut body = div().flex().flex_col().gap_2();
        if let Some(reason) = self.checkpoints.unavailable_reason() {
            body = body.child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(AMBER))
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!(
                        "◇ {}: {}",
                        tr(lang, "checkpoint.unavailable"),
                        sanitize_display(reason)
                    )),
            );
        }
        body = body
            .child(self.checkpoint_identity_line(lang))
            .child(div().flex().flex_wrap().gap_1().children(branch_buttons))
            .child(self.checkpoint_save_section(lang, cx))
            .child(self.checkpoint_job_section(lang, cx))
            .child(self.checkpoint_list_section(lang, cx))
            .child(self.checkpoint_fork_section(lang, cx))
            .child(self.checkpoint_last_action_section(lang));
        if let Some(inspected) = self.checkpoint_inspected_section(lang) {
            body = body.child(inspected);
        }
        if let Some(error) = &self.checkpoints.last_error {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(AMBER))
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "checkpoint.error_title"))
                    .child(error.display(lang))
                    .child(Self::compact_button(
                        "checkpoint-error-refresh",
                        tr(lang, "checkpoint.refresh"),
                        false,
                        AMBER,
                        cx,
                        |this, _window, cx| this.checkpoints_refresh_action(cx),
                    )),
            );
        }
        let card = div()
            .id("checkpoints-overlay")
            .w(relative(0.9))
            .max_w(scaled_rem(1320.0))
            .max_h(scaled_rem(920.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .overflow_y_scroll()
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(CYAN))
                                    .child(tr(lang, "checkpoint.title")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(tr(lang, "checkpoint.subtitle")),
                            ),
                    )
                    .child(Self::compact_button(
                        "checkpoints-close",
                        tr(lang, "common.close"),
                        false,
                        AMBER,
                        cx,
                        |this, _window, cx| this.close_overlay(cx),
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(availability_color))
                    .child(availability_badge),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "◎ {} · {}",
                tr(lang, self.checkpoints.focus.label_key()),
                tr(lang, "checkpoint.hint")
            )))
            .child(body);
        Self::modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }
}
fn unexpected_error(detail: String) -> SimErrorV1 {
    SimErrorV1 {
        code: SimErrorCode::Internal,
        retryable: false,
        detail,
    }
}
