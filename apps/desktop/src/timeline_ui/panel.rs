#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    pub(super) fn timeline_timeline_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.timeline;
        let status = self.bridge.status();
        let mut body = div().flex().flex_col().gap_2();
        if state.waiting_for_snapshot {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "timeline.waiting_snapshot")),
            );
        }
        body = body.child(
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
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(CYAN))
                        .child(tr(lang, "timeline.timeline.title")),
                )
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.host_state",
                    format!(
                        "{} · {}",
                        status.state_label(),
                        tr(lang, "timeline.timeline.preview_note")
                    ),
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.timeline.last_action",
                    self.timeline_checkpoint_action_line(lang),
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(if state.is_available() { TEAL } else { AMBER }))
                        .child(match &status.checkpoint_support {
                            crate::sim_bridge::CheckpointSupport::Available { directory } => {
                                format!(
                                    "● {} · {}: {}",
                                    tr(lang, "checkpoint.available"),
                                    tr(lang, "checkpoint.repo"),
                                    sanitize_display(directory)
                                )
                            }
                            crate::sim_bridge::CheckpointSupport::Unavailable(reason) => format!(
                                "◇ {}: {}",
                                tr(lang, "checkpoint.unavailable"),
                                sanitize_display(reason)
                            ),
                        }),
                ),
        );

        // World metadata / branches from GetBranches.
        body = body.child(self.timeline_state_line(lang, state.branches_state));
        if let Some(error) = &state.branches_error {
            body = body.child(self.timeline_error_box(
                lang,
                TimelineQueryKind::Branches.label_key(),
                error,
                cx,
            ));
        }
        if let Some(view) = &state.branches_view {
            let world = &view.world;
            let world_box = div()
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
                        .child(tr(lang, "timeline.timeline.world_title")),
                )
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.field.source",
                    "GetBranches (0x4007) -> BranchesViewV1",
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.timeline.scenario",
                    sanitize_display(&world.scenario_id),
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.timeline.world_seed",
                    world.seed.to_string(),
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.timeline.tick_rate",
                    format!("{} Hz", world.tick_rate_hz),
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.timeline.chunk_size",
                    world.chunk_size.to_string(),
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.timeline.dimensions",
                    tr_fmt(
                        lang,
                        "timeline.chunks",
                        &[
                            &world.width_chunks.to_string(),
                            &world.height_chunks.to_string(),
                        ],
                    ),
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.timeline.topology",
                    format!("{:?}", world.topology),
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.timeline.isa_version",
                    world.isa_version.to_string(),
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.timeline.ruleset_version",
                    world.ruleset_version.to_string(),
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.timeline.ruleset_hash",
                    format!("{}…", short_hex(&world.ruleset_hash.to_hex(), 16)),
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.timeline.determinism_profile",
                    sanitize_display(&world.determinism_profile),
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.timeline.current_branch",
                    format!("{}…", short_hex(&view.current_branch_id.to_hex(), 16)),
                ));
            let branch_rows = state
                .earlier_branches
                .iter()
                .chain(&view.branches)
                .map(|branch| {
                    let selected = self.checkpoints.browse_branch == Some(branch.branch_id);
                    let id = branch.branch_id;
                    let forked = if branch.parent_branch_id.is_some()
                        || branch.fork_checkpoint_id.is_some()
                    {
                        format!(" · {}", tr(lang, "checkpoint.branch_forked"))
                    } else {
                        String::new()
                    };
                    let current = if branch.is_current {
                        format!(" [{}]", tr(lang, "checkpoint.branch_active_tag"))
                    } else {
                        String::new()
                    };
                    let key = format!("timeline-branch-{}", branch.branch_id.to_hex());
                    let handle =
                        a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Row);
                    let focus_for_click = handle.clone();
                    let branch_label = format!(
                        "{}{}{}",
                        sanitize_display(&branch.branch_name),
                        current,
                        forked
                    );
                    let row = div()
                        .id(SharedString::from(key.clone()))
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
                            this.timeline_select_branch_action(id, cx);
                        }))
                        .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                            "{} {}{}{}",
                            if selected { "▸" } else { "·" },
                            sanitize_display(&branch.branch_name),
                            current,
                            forked
                        )))
                        .child(
                            div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                                lang,
                                "timeline.branch_meta",
                                &[
                                    &format!("{}…", short_hex(&branch.branch_id.to_hex(), 12)),
                                    &branch
                                        .parent_branch_id
                                        .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                                        .unwrap_or_else(|| tr(lang, "timeline.none")),
                                    &branch
                                        .fork_checkpoint_id
                                        .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                                        .unwrap_or_else(|| tr(lang, "timeline.none")),
                                    &branch
                                        .head_checkpoint_id
                                        .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                                        .unwrap_or_else(|| tr(lang, "timeline.none")),
                                ],
                            )),
                        );
                    a11y_ui::a11y_style_control(
                        row,
                        &handle,
                        &key,
                        gpui::Role::ListBoxOption,
                        branch_label,
                    )
                    .aria_selected(selected)
                })
                .collect::<Vec<_>>();
            let mut branches_box =
                world_box.child(div().text_xs().text_color(rgb(CYAN)).child(format!(
                    "{} ({})",
                    tr(lang, "timeline.timeline.branches_title"),
                    branch_rows.len()
                )));
            if branch_rows.is_empty() {
                branches_box = branches_box.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "timeline.timeline.branches_empty")),
                );
            } else {
                branches_box =
                    branches_box.child(div().flex().flex_col().gap_1().children(branch_rows));
            }
            body = body.child(branches_box);
        }

        // Checkpoints list from VIT-80 state (GetCheckpoints/GetCheckpoint).
        let mut cp_box = div()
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
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "timeline.timeline.checkpoints_title")),
                    )
                    .child(Self::compact_button(
                        "timeline-checkpoints-refresh",
                        tr(lang, "checkpoint.refresh"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.timeline_refresh_action(cx),
                    )),
            );
        if let Some(reason) = self.checkpoints.unavailable_reason() {
            cp_box = cp_box.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "◇ {}: {}",
                tr(lang, "checkpoint.unavailable"),
                sanitize_display(reason)
            )));
        } else if self.checkpoints.list_loading {
            cp_box = cp_box.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "timeline.timeline.checkpoints_loading")),
            );
        } else if self.checkpoints.checkpoints.is_empty() {
            cp_box = cp_box.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "timeline.timeline.checkpoints_empty")),
            );
        }
        let cp_rows = self
            .checkpoints
            .checkpoints
            .iter()
            .map(|summary| {
                let selected = self.checkpoints.selected_checkpoint == Some(summary.checkpoint_id);
                let inspect_selected = self
                    .checkpoints
                    .inspected_checkpoint
                    .as_ref()
                    .is_some_and(|inspected| inspected.checkpoint_id == summary.checkpoint_id);
                let label = summary
                    .label
                    .as_deref()
                    .map(sanitize_display)
                    .unwrap_or_else(|| {
                        format!("{}…", short_hex(&summary.checkpoint_id.to_hex(), 16))
                    });
                let glyph = if selected { "▸" } else { "·" };
                let inspect_mark = if inspect_selected {
                    tr(lang, "timeline.preview_mark")
                } else {
                    String::new()
                };
                let id = summary.checkpoint_id;
                let key = format!("timeline-checkpoint-{}", summary.checkpoint_id.to_hex());
                let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Row);
                let focus_for_click = handle.clone();
                let row_label = format!("{} · {}", label, summary.tick);
                let row = div()
                    .id(SharedString::from(key.clone()))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if selected { CYAN } else { LINE }))
                    .bg(rgb(if selected { 0x0E2635 } else { PANEL_ALT }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        window.focus(&focus_for_click, cx);
                        this.timeline_select_checkpoint_action(id, cx);
                    }))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(tr_fmt(
                        lang,
                        "timeline.checkpoint_row",
                        &[glyph, &summary.tick.to_string(), &label, &inspect_mark],
                    )))
                    .child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                        "{} · {}",
                        if summary.pinned {
                            tr(lang, "checkpoint.pinned_yes")
                        } else {
                            tr(lang, "checkpoint.pinned_no")
                        },
                        short_hex(&summary.state_hash.to_hex(), 10)
                    )));
                a11y_ui::a11y_style_control(
                    row,
                    &handle,
                    &key,
                    gpui::Role::ListBoxOption,
                    row_label,
                )
                .aria_selected(selected)
            })
            .collect::<Vec<_>>();
        if !cp_rows.is_empty() {
            cp_box = cp_box.child(
                div()
                    .id("timeline-checkpoint-scroll")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .max_h(scaled_rem(180.0))
                    .overflow_y_scroll()
                    .children(cp_rows),
            );
        }
        if self.checkpoints.next_cursor.is_some() {
            cp_box = cp_box.child(Self::compact_button(
                "timeline-checkpoints-load-more",
                tr(lang, "checkpoint.load_more"),
                false,
                CYAN,
                cx,
                |this, _window, cx| this.checkpoints_load_more_action(cx),
            ));
        }
        body = body.child(cp_box);

        // Preview pane: preview != Restore.
        let mut preview = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(if self.timeline.focus == TimelineFocus::Checkpoints {
                CYAN
            } else {
                LINE
            }))
            .bg(rgb(PANEL_ALT))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "timeline.timeline.preview_title")),
                    )
                    .child(Self::compact_button(
                        "timeline-preview-button",
                        tr(lang, "timeline.timeline.preview_button"),
                        false,
                        CYAN,
                        cx,
                        |this, _window, cx| this.timeline_preview_action(cx),
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "timeline.timeline.preview_note")),
            );
        let preview_lines = self.timeline_preview_lines(lang);
        if preview_lines.is_empty() {
            preview = preview.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "timeline.timeline.preview_empty")),
            );
        } else {
            for (label, value) in preview_lines {
                preview = preview.child(Self::metric_row(label, value));
            }
        }
        body = body.child(preview);

        // Replay is explicitly Unavailable; metadata compatibility shown only.
        let world = state.branches_view.as_ref().map(|view| &view.world);
        let replay =
            replay_availability(self.checkpoints.inspected_checkpoint.as_ref(), world, lang);
        let mut replay_box = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(0x4A3A1A))
            .bg(rgb(0x1A1408))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "timeline.timeline.replay_title")),
            )
            .child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "◇ {}: {}",
                tr(
                    lang,
                    if replay.available {
                        "common.available"
                    } else {
                        "common.unavailable"
                    }
                ),
                replay.reason
            )));
        for line in &replay.compatibility_lines {
            replay_box = replay_box.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(sanitize_display(line)),
            );
        }
        body = body.child(replay_box);

        // Fork name input + restore/fork actions.
        if let Some(hint) = self.checkpoint_action_hint(lang) {
            body = body.child(hint);
        }
        let ready =
            self.checkpoints.is_available() && self.checkpoints.command_pending_hint().is_none();
        let branch_text = if self.checkpoints.branch_name_input.is_empty() {
            tr(lang, "timeline.timeline.fork_placeholder")
        } else {
            sanitize_display(&self.checkpoints.branch_name_input)
        };
        let fork_handle = a11y_ui::a11y_focus_handle(
            cx,
            "timeline-fork-name-input",
            a11y_ui::ControlKind::TextInput,
        );
        let fork_focus_for_click = fork_handle.clone();
        let fork_accessible = tr(lang, "checkpoint.branch_name");
        let fork_value = branch_text.to_string();
        let fork_input = div()
            .id("timeline-fork-name-input")
            .flex_1()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(self.timeline_focus_border(TimelineFocus::ForkName)))
            .bg(rgb(PANEL))
            .text_xs()
            .text_color(rgb(if self.checkpoints.branch_name_input.is_empty() {
                MUTED
            } else {
                TEXT
            }))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&fork_focus_for_click, cx);
                this.timeline_focus_action(TimelineFocus::ForkName, cx);
            }))
            .child(format!(
                "{} {}",
                if self.timeline.focus == TimelineFocus::ForkName {
                    "▸"
                } else {
                    "·"
                },
                branch_text
            ));
        let fork_input = a11y_ui::a11y_style_control(
            fork_input,
            &fork_handle,
            "timeline-fork-name-input",
            gpui::Role::TextInput,
            fork_accessible,
        )
        .aria_value(fork_value);
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(Self::compact_button(
                    "timeline-restore-button",
                    tr(lang, "timeline.timeline.restore_button"),
                    ready && !self.checkpoints.browsing_other_branch(),
                    CYAN,
                    cx,
                    |this, _window, cx| this.timeline_restore_action(cx),
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "checkpoint.branch_name")),
                )
                .child(fork_input)
                .child(Self::compact_button(
                    "timeline-fork-button",
                    tr(lang, "timeline.timeline.fork_button"),
                    ready,
                    AMBER,
                    cx,
                    |this, _window, cx| this.timeline_fork_action(cx),
                )),
        );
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
                    .child(error.display(lang)),
            );
        }
        body
    }

    pub(crate) fn timeline_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let state = &self.timeline;
        let status = self.bridge.status();
        let context_line = tr_fmt(
            lang,
            "timeline.context_line",
            &[
                &state
                    .active_world
                    .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                    .unwrap_or_else(|| "—".to_owned()),
                &state
                    .active_branch
                    .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                    .unwrap_or_else(|| "—".to_owned()),
                &state
                    .active_epoch
                    .map(|epoch| epoch.to_string())
                    .unwrap_or_else(|| "—".to_owned()),
                &status.tick.to_string(),
                &status.revision.to_string(),
                &Self::status_state_label(lang, &status),
            ],
        );
        let tabs = TimelineTab::ALL
            .into_iter()
            .map(|tab| {
                let active = state.tab == tab;
                Self::compact_button(
                    match tab {
                        TimelineTab::Analytics => "timeline-tab-analytics",
                        TimelineTab::Milestones => "timeline-tab-milestones",
                        TimelineTab::EventLog => "timeline-tab-event-log",
                        TimelineTab::Timeline => "timeline-tab-timeline",
                        TimelineTab::Chronicle => "timeline-tab-chronicle",
                    },
                    format!(
                        "{} {} · {}",
                        if active { "▸" } else { "·" },
                        tr(lang, tab.label_key()),
                        tab.index() + 1
                    ),
                    active,
                    CYAN,
                    cx,
                    move |this, _window, cx| this.timeline_select_tab_action(tab, cx),
                )
            })
            .collect::<Vec<_>>();
        let content = match state.tab {
            TimelineTab::Analytics => self.timeline_analytics_section(lang, cx),
            TimelineTab::Milestones => self.timeline_milestones_section(lang, cx),
            TimelineTab::EventLog => self.timeline_event_log_section(lang, cx),
            TimelineTab::Timeline => self.timeline_timeline_section(lang, cx),
            TimelineTab::Chronicle => self.timeline_chronicle_section(lang, cx),
        };
        let card = div()
            .id("timeline-overlay")
            .role(gpui::Role::Dialog)
            .aria_label(tr(lang, "timeline.title"))
            .w(relative(0.92))
            .max_w(scaled_rem(1420.0))
            .max_h(relative(0.92))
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
                    .gap_2()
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
                                    .child(tr(lang, "timeline.title")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(tr(lang, "timeline.subtitle")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Self::compact_button(
                                "timeline-refresh",
                                tr(lang, "timeline.refresh"),
                                false,
                                CYAN,
                                cx,
                                |this, _window, cx| this.timeline_refresh_action(cx),
                            ))
                            .child(Self::compact_button(
                                "timeline-close",
                                tr(lang, "common.close"),
                                false,
                                AMBER,
                                cx,
                                |this, _window, cx| this.close_overlay(cx),
                            )),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(sanitize_display(&context_line)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "timeline.protocol_badge")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(tabs),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "◎ {} · {}",
                tr(lang, state.focus.label_key()),
                tr(lang, "timeline.hint")
            )))
            .child(content);
        self.modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }
}
