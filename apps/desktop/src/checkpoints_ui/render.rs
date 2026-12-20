#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    pub(crate) fn checkpoint_action_hint(&self, lang: Language) -> Option<Div> {
        let key = self.checkpoints.command_pending_hint().or_else(|| {
            self.checkpoints
                .browsing_other_branch()
                .then_some("checkpoint.err.fork_required")
        })?;
        if self
            .checkpoints
            .last_error
            .as_ref()
            .and_then(|error| error.message_key)
            == Some(key)
        {
            return None;
        }
        Some(
            div()
                .flex_none()
                .text_xs()
                .text_color(rgb(AMBER))
                .child(tr(lang, key)),
        )
    }

    // ------------------------------------------------------------------
    // Rendering
    // ------------------------------------------------------------------
    pub(super) fn checkpoint_focus_border(&self, focus: CheckpointFocus) -> u32 {
        if self.checkpoints.focus == focus {
            CYAN
        } else {
            LINE
        }
    }

    pub(super) fn checkpoint_identity_line(&self, lang: Language) -> Div {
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

    pub(super) fn checkpoint_save_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let draft = &self.checkpoints.save_draft;
        let label_text = if draft.label.is_empty() {
            tr(lang, "checkpoint.label_placeholder")
        } else {
            sanitize_display(&draft.label)
        };
        let label_color = if draft.label.is_empty() { MUTED } else { TEXT };
        let label_handle = a11y_ui::a11y_focus_handle(
            cx,
            "checkpoint-label-input",
            a11y_ui::ControlKind::TextInput,
        );
        let label_focus_for_click = label_handle.clone();
        let label_accessible = tr(lang, "checkpoint.label");
        let label_value = label_text.to_string();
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
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&label_focus_for_click, cx);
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
        let label_input = a11y_ui::a11y_style_control(
            label_input,
            &label_handle,
            "checkpoint-label-input",
            gpui::Role::TextInput,
            label_accessible,
        )
        .aria_value(label_value);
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
                        self.checkpoints.is_available()
                            && self.checkpoints.command_pending_hint().is_none(),
                        CYAN,
                        cx,
                        |this, _window, cx| this.checkpoints_save_action(cx),
                    )),
            )
    }

    pub(super) fn checkpoint_job_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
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
                let error =
                    crate::checkpoints::CheckpointError::from_sim(CheckpointOperation::Save, error);
                if self.checkpoints.last_error.as_ref() != Some(&error) {
                    body = body.child(
                        div()
                            .text_xs()
                            .text_color(rgb(AMBER))
                            .child(error.display(lang)),
                    );
                }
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

    pub(super) fn checkpoint_row(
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
        let row_key = format!("checkpoint-row-{index}");
        let row_handle = a11y_ui::a11y_focus_handle(cx, row_key.clone(), a11y_ui::ControlKind::Row);
        let focus_for_click = row_handle.clone();
        let row_label = format!(
            "{} {} · {}",
            tr(lang, "checkpoint.tick"),
            summary.tick,
            label
        );
        let row = div()
            .id(SharedString::from(row_key.clone()))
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
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&focus_for_click, cx);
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
                "{} {} · {}",
                tr(lang, "checkpoint.reasons"),
                if reasons.is_empty() {
                    "—".to_string()
                } else {
                    reasons
                },
                tr(lang, "checkpoint.epoch_unavailable"),
            )));
        a11y_ui::a11y_style_control(
            row,
            &row_handle,
            &row_key,
            gpui::Role::ListBoxOption,
            row_label,
        )
        .aria_selected(selected)
    }

    pub(super) fn checkpoint_list_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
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
                        self.checkpoints.is_available()
                            && self.checkpoints.command_pending_hint().is_none()
                            && !self.checkpoints.browsing_other_branch(),
                        CYAN,
                        cx,
                        |this, _window, cx| this.checkpoints_restore_action(cx),
                    )),
            );
        body
    }

    pub(super) fn checkpoint_fork_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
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
                    .child({
                        let branch_handle = a11y_ui::a11y_focus_handle(
                            cx,
                            "checkpoint-branch-input",
                            a11y_ui::ControlKind::TextInput,
                        );
                        let focus_for_click = branch_handle.clone();
                        let branch_accessible = tr(lang, "checkpoint.branch_name");
                        let branch_value = branch_text.to_string();
                        let input = div()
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
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                window.focus(&focus_for_click, cx);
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
                            ));
                        a11y_ui::a11y_style_control(
                            input,
                            &branch_handle,
                            "checkpoint-branch-input",
                            gpui::Role::TextInput,
                            branch_accessible,
                        )
                        .aria_value(branch_value)
                    })
                    .child(Self::compact_button(
                        "checkpoint-fork",
                        tr(lang, "checkpoint.fork"),
                        self.checkpoints.is_available()
                            && self.checkpoints.command_pending_hint().is_none(),
                        AMBER,
                        cx,
                        |this, _window, cx| this.checkpoints_fork_action(cx),
                    )),
            )
    }

    pub(super) fn checkpoint_last_action_section(&self, lang: Language) -> Div {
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

    pub(super) fn checkpoint_inspected_section(&self, lang: Language) -> Option<Div> {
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
}
