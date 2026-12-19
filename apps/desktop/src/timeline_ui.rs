//! GPUI rendering and desktop wiring for the Timeline / Analytics / Milestones
//! / Event Log overlay (VIT-69). Transport requests go through `SimBridge`; all
//! state transitions live in [`crate::timeline`].

use super::*;

use crate::checkpoints::LastCheckpointAction;
use crate::i18n::{Language, sanitize_display, tr};
use crate::sim_bridge::V2BridgeError;
use crate::timeline::{
    AnalyticsChart, EventLogFilter, TIMELINE_ANALYTICS_MAX_SAMPLES, TIMELINE_BRANCH_PAGE_LIMIT,
    TIMELINE_PAGE_LIMIT, TimelineFocus, TimelineLoadState, TimelineQueryKind, TimelineTab,
    ValueMode, analytics_gap_notices, build_analytics_charts, build_detector_statuses,
    build_milestone_cards, event_log_gap_notices, format_query_error, milestone_gap_notices,
    replay_availability,
};

impl VitageneDesktop {
    pub(super) fn open_timeline(&mut self, cx: &mut Context<Self>) {
        if self.ui.overlay == Overlay::Timeline {
            self.ui.close_overlay();
            cx.notify();
            return;
        }
        self.timeline.tab = self.ui.timeline_tab;
        self.timeline.value_mode = self.ui.timeline_value_mode;
        self.timeline_sync_context();
        self.ui.open_overlay(Overlay::Timeline);
        self.sync_checkpoint_ui_prefs();
        self.checkpoints_sync_context();
        if self.checkpoints.is_available() {
            self.checkpoints_request_refresh(false);
        }
        let _ = self.timeline.take_refresh_needed();
        self.timeline_request_all();
        cx.notify();
    }

    pub(super) fn timeline_sync_context(&mut self) {
        let status = self.bridge.status();
        self.timeline.observe_context(
            status.world_id,
            status.branch_id,
            status.world_epoch,
            status.tick,
            status.revision,
            status.state,
            status.checkpoint_support.clone(),
        );
    }

    fn timeline_snapshot(&self) -> Option<SnapshotRefV1> {
        if let Some(frame) = self.frames.current_frame.as_ref() {
            return Some(SnapshotRefV1 {
                world_epoch: frame.world_epoch,
                branch_id: frame.branch_id,
                tick: frame.tick,
                revision: frame.revision,
                snapshot_token: None,
            });
        }
        let status = self.bridge.status();
        Some(SnapshotRefV1 {
            world_epoch: status.world_epoch?,
            branch_id: status.branch_id?,
            tick: status.tick,
            revision: status.revision,
            snapshot_token: None,
        })
    }

    pub(super) fn timeline_has_pending_work(&self) -> bool {
        self.timeline.has_pending_requests()
            || (self.ui.overlay == Overlay::Timeline && self.timeline.needs_attention())
    }

    pub(super) fn timeline_drive(&mut self) {
        self.timeline_sync_context();
        if self.ui.overlay != Overlay::Timeline {
            return;
        }
        let waiting_snapshot =
            self.timeline.waiting_for_snapshot && self.timeline_snapshot().is_some();
        if self.timeline.take_refresh_needed() || waiting_snapshot {
            self.timeline_request_all();
        }
    }

    pub(super) fn timeline_request_all(&mut self) {
        self.timeline_sync_context();
        let _ = self.timeline.take_refresh_needed();
        let Some(snapshot) = self.timeline_snapshot() else {
            self.timeline.mark_waiting_for_snapshot();
            self.poll_requested = true;
            return;
        };
        self.timeline.clear_waiting_for_snapshot();
        let from_tick = self.timeline.analytics_from_tick.unwrap_or(0);
        let to_tick = self
            .timeline
            .analytics_to_tick
            .unwrap_or(snapshot.tick)
            .max(from_tick);
        let max_samples = self
            .timeline
            .analytics_max_samples
            .clamp(1, TIMELINE_ANALYTICS_MAX_SAMPLES);
        match self
            .bridge
            .v2_query_analytics(snapshot.clone(), from_tick, to_tick, max_samples)
        {
            Ok(request_id) => {
                self.timeline
                    .mark_request(TimelineQueryKind::Analytics, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .timeline
                .on_send_error(TimelineQueryKind::Analytics, error),
        }
        match self
            .bridge
            .v2_query_milestones(snapshot.clone(), true, TIMELINE_PAGE_LIMIT, None)
        {
            Ok(request_id) => {
                self.timeline
                    .mark_request(TimelineQueryKind::Milestones, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .timeline
                .on_send_error(TimelineQueryKind::Milestones, error),
        }
        match self
            .bridge
            .v2_query_lineage(snapshot.clone(), None, true, TIMELINE_PAGE_LIMIT, None)
        {
            Ok(request_id) => {
                self.timeline
                    .mark_request(TimelineQueryKind::Lineage, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .timeline
                .on_send_error(TimelineQueryKind::Lineage, error),
        }
        match self
            .bridge
            .v2_query_branches(snapshot, TIMELINE_BRANCH_PAGE_LIMIT, None)
        {
            Ok(request_id) => {
                self.timeline
                    .mark_request(TimelineQueryKind::Branches, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .timeline
                .on_send_error(TimelineQueryKind::Branches, error),
        }
    }

    pub(super) fn timeline_refresh_action(&mut self, cx: &mut Context<Self>) {
        self.timeline_sync_context();
        self.sync_checkpoint_ui_prefs();
        self.checkpoints_sync_context();
        if self.checkpoints.is_available() {
            self.checkpoints_request_refresh(false);
        }
        self.timeline_request_all();
        cx.notify();
    }

    pub(super) fn timeline_load_more_milestones_action(&mut self, cx: &mut Context<Self>) {
        if self.timeline.milestones_loading_more || self.timeline.milestones_request.is_some() {
            return;
        }
        let Some(snapshot) = self.timeline.milestones_snapshot.clone() else {
            return;
        };
        let Some(cursor) = self.timeline.milestones_next_cursor.clone() else {
            return;
        };
        match self
            .bridge
            .v2_query_milestones(snapshot, true, TIMELINE_PAGE_LIMIT, Some(cursor))
        {
            Ok(request_id) => {
                self.timeline
                    .mark_request(TimelineQueryKind::MilestonesMore, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .timeline
                .on_send_error(TimelineQueryKind::MilestonesMore, error),
        }
        cx.notify();
    }

    pub(super) fn timeline_load_more_events_action(&mut self, cx: &mut Context<Self>) {
        if self.timeline.lineage_loading_more || self.timeline.lineage_request.is_some() {
            return;
        }
        let Some(snapshot) = self.timeline.lineage_snapshot.clone() else {
            return;
        };
        let Some(cursor) = self.timeline.lineage_next_cursor.clone() else {
            return;
        };
        match self
            .bridge
            .v2_query_lineage(snapshot, None, true, TIMELINE_PAGE_LIMIT, Some(cursor))
        {
            Ok(request_id) => {
                self.timeline
                    .mark_request(TimelineQueryKind::LineageMore, request_id);
                self.poll_requested = true;
            }
            Err(error) => self
                .timeline
                .on_send_error(TimelineQueryKind::LineageMore, error),
        }
        cx.notify();
    }

    pub(super) fn timeline_select_tab_action(&mut self, tab: TimelineTab, cx: &mut Context<Self>) {
        self.timeline.tab = tab;
        self.ui.timeline_tab = tab;
        cx.notify();
    }

    pub(super) fn timeline_toggle_value_mode_action(&mut self, cx: &mut Context<Self>) {
        let next = self.timeline.value_mode.toggle();
        self.timeline.value_mode = next;
        self.ui.timeline_value_mode = next;
        cx.notify();
    }

    pub(super) fn timeline_set_event_filter_action(
        &mut self,
        filter: EventLogFilter,
        cx: &mut Context<Self>,
    ) {
        self.timeline.event_filter = filter;
        cx.notify();
    }

    fn timeline_cycle_event_filter(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.timeline.event_filter = if forward {
            self.timeline.event_filter.next()
        } else {
            self.timeline.event_filter.prev()
        };
        cx.notify();
    }

    pub(super) fn timeline_select_checkpoint_action(
        &mut self,
        checkpoint_id: vitagene_protocol::CheckpointId,
        cx: &mut Context<Self>,
    ) {
        self.checkpoints.select_checkpoint(checkpoint_id);
        cx.notify();
    }

    pub(super) fn timeline_preview_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_inspect_action(cx);
    }

    pub(super) fn timeline_restore_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_restore_action(cx);
    }

    pub(super) fn timeline_fork_action(&mut self, cx: &mut Context<Self>) {
        self.checkpoints_fork_action(cx);
    }

    pub(super) fn timeline_select_branch_action(
        &mut self,
        branch_id: vitagene_protocol::BranchId,
        cx: &mut Context<Self>,
    ) {
        if self.checkpoints.select_browse_branch(branch_id) {
            self.checkpoints_request_refresh(false);
        }
        cx.notify();
    }

    pub(super) fn timeline_focus_action(&mut self, focus: TimelineFocus, cx: &mut Context<Self>) {
        self.timeline.focus = focus;
        cx.notify();
    }

    // ------------------------------------------------------------------
    // Keyboard handling inside the overlay
    // ------------------------------------------------------------------
    pub(super) fn timeline_handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            self.close_overlay(cx);
            return;
        }
        if key == "tab" {
            self.timeline.focus = self.timeline.focus.cycle(!modifiers.shift);
            cx.notify();
            return;
        }
        if key == "f5" {
            self.timeline_refresh_action(cx);
            return;
        }
        if self.timeline.focus == TimelineFocus::ForkName {
            match key {
                "enter" => self.timeline_fork_action(cx),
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
            }
            return;
        }
        if matches!(key, "1" | "2" | "3" | "4") && self.timeline.focus != TimelineFocus::ForkName {
            let index = key.parse::<usize>().unwrap_or(1).saturating_sub(1);
            if let Some(tab) = TimelineTab::ALL.get(index).copied() {
                self.timeline_select_tab_action(tab, cx);
            }
            return;
        }
        match self.timeline.focus {
            TimelineFocus::Tabs => match key {
                "left" | "up" => {
                    let next = self.timeline.tab.prev();
                    self.timeline_select_tab_action(next, cx);
                }
                "right" | "down" => {
                    let next = self.timeline.tab.next();
                    self.timeline_select_tab_action(next, cx);
                }
                _ => {}
            },
            TimelineFocus::Metrics => {
                if key == "r" || key == "enter" {
                    self.timeline_toggle_value_mode_action(cx);
                }
            }
            TimelineFocus::Milestones => {
                if key == "enter" && self.timeline.milestones_next_cursor.is_some() {
                    self.timeline_load_more_milestones_action(cx);
                }
            }
            TimelineFocus::Events => match key {
                "left" | "up" => self.timeline_cycle_event_filter(false, cx),
                "right" | "down" => self.timeline_cycle_event_filter(true, cx),
                "enter" if self.timeline.lineage_next_cursor.is_some() => {
                    self.timeline_load_more_events_action(cx);
                }
                _ => {}
            },
            TimelineFocus::Checkpoints => match key {
                "up" => {
                    self.checkpoints.select_relative_checkpoint(-1);
                    cx.notify();
                }
                "down" => {
                    self.checkpoints.select_relative_checkpoint(1);
                    cx.notify();
                }
                "enter" => self.timeline_preview_action(cx),
                _ => {}
            },
            TimelineFocus::ForkName => {}
        }
    }

    // ------------------------------------------------------------------
    // Rendering helpers
    // ------------------------------------------------------------------
    fn timeline_focus_border(&self, focus: TimelineFocus) -> u32 {
        if self.timeline.focus == focus {
            CYAN
        } else {
            LINE
        }
    }

    fn timeline_state_line(&self, lang: Language, state: TimelineLoadState) -> Div {
        div().text_xs().text_color(rgb(MUTED)).child(format!(
            "{} {}",
            state.glyph(),
            tr(lang, state.label_key())
        ))
    }

    fn timeline_error_box(
        &self,
        lang: Language,
        operation_key: &str,
        error: &V2BridgeError,
        cx: &mut Context<Self>,
    ) -> Div {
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
            .child(format_query_error(lang, operation_key, error))
            .child(Self::compact_button(
                "timeline-error-refresh",
                tr(lang, "timeline.refresh"),
                false,
                AMBER,
                cx,
                |this, _window, cx| this.timeline_refresh_action(cx),
            ))
    }

    fn timeline_gap_box(notices: &[String]) -> Div {
        let mut boxed = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(0x4A3A1A))
            .bg(rgb(0x1A1408))
            .text_xs()
            .text_color(rgb(AMBER));
        for notice in notices {
            boxed = boxed.child(format!("▲ {}", sanitize_display(notice)));
        }
        boxed
    }

    pub(super) fn timeline_metadata_row(
        lang: Language,
        label_key: &str,
        value: impl Into<SharedString>,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .py(scaled_rem(2.0))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, label_key)),
            )
            .child(
                div()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .text_right()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(value.into()),
            )
    }

    fn timeline_chart_card(&self, lang: Language, chart: &AnalyticsChart) -> Div {
        let mut card = div()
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
                            .child(chart.label.clone()),
                    )
                    .child(div().text_xs().text_color(rgb(TEXT)).child(
                        match &chart.latest_display {
                            Some(value) => format!("= {value}"),
                            None => format!("= {}", tr(lang, "timeline.value.unavailable")),
                        },
                    )),
            )
            .child(div().text_xs().text_color(rgb(TEAL)).child(format!(
                "{} {}: {}",
                tr(lang, "timeline.field.sparkline"),
                chart.sparkline,
                tr(lang, "timeline.analytics.sparkline_note")
            )));
        for line in chart.metadata_lines(lang) {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(sanitize_display(&line)),
            );
        }
        card
    }

    fn timeline_analytics_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.timeline;
        let mut body = div().flex().flex_col().gap_2();
        if state.waiting_for_snapshot {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "timeline.waiting_snapshot")),
            );
        }
        body = body.child(self.timeline_state_line(lang, state.analytics_state));
        if let Some(error) = &state.analytics_error {
            body = body.child(self.timeline_error_box(
                lang,
                TimelineQueryKind::Analytics.label_key(),
                error,
                cx,
            ));
        }
        if let Some(view) = &state.analytics_view {
            let charts = build_analytics_charts(view, lang, state.value_mode);
            let mode_label = tr(lang, state.value_mode.label_key());
            let trunc_badge = if view.truncated {
                format!("▲ {}", tr(lang, "timeline.truncated"))
            } else {
                format!("● {}", tr(lang, "timeline.complete"))
            };
            let meta = div()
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
                                .child(tr(lang, "timeline.analytics.metadata_title")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(Self::compact_button(
                                    "timeline-value-mode",
                                    format!("◉ {}", mode_label),
                                    state.value_mode == ValueMode::Displayed,
                                    CYAN,
                                    cx,
                                    |this, _window, cx| this.timeline_toggle_value_mode_action(cx),
                                ))
                                .child(Self::compact_button(
                                    "timeline-analytics-refresh",
                                    tr(lang, "timeline.refresh"),
                                    false,
                                    CYAN,
                                    cx,
                                    |this, _window, cx| this.timeline_refresh_action(cx),
                                )),
                        ),
                )
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.field.source",
                    "GetAnalytics (0x4005) -> AnalyticsViewV1",
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.field.window",
                    format!("{}..={}", view.from_tick, view.to_tick),
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.field.snapshot",
                    format!(
                        "tick {} · rev {} · epoch {}",
                        view.snapshot.tick, view.snapshot.revision, view.snapshot.world_epoch
                    ),
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.field.samples",
                    format!("{} · {} · {}", view.samples.len(), trunc_badge, mode_label),
                ));
            body = body.child(meta);
            body = body.child(Self::timeline_gap_box(&analytics_gap_notices(view, lang)));
            if view.samples.is_empty() {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "timeline.analytics.empty")),
                );
            } else {
                let cards: Vec<Div> = charts
                    .iter()
                    .map(|chart| self.timeline_chart_card(lang, chart))
                    .collect();
                body = body.child(div().flex().flex_wrap().gap_2().children(cards));
            }
            // Exact field totals attached to the latest sample only.
            let latest_totals = view.samples.last().map(|sample| &sample.field_totals);
            let mut totals = div()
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
                        .child(tr(lang, "timeline.analytics.field_totals")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "timeline.analytics.field_totals_note")),
                );
            match latest_totals {
                Some(totals_vec) if !totals_vec.is_empty() => {
                    for total in totals_vec {
                        totals = totals.child(Self::metric_row(
                            format!(
                                "{} field_id={}",
                                tr(lang, "timeline.analytics.field_total"),
                                total.field_id
                            ),
                            format!(
                                "raw {} Q16.16 · displayed {}",
                                total.total_q16_16,
                                crate::timeline::format_q16_16(i64::from(total.total_q16_16), 3)
                            ),
                        ));
                    }
                }
                _ => {
                    totals = totals.child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "timeline.analytics.field_totals_empty")),
                    );
                }
            }
            body = body.child(totals);
        } else if state.analytics_state == TimelineLoadState::Loading {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "timeline.loading")),
            );
        }
        body
    }

    fn timeline_milestones_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.timeline;
        let mut body = div().flex().flex_col().gap_2();
        if state.waiting_for_snapshot {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "timeline.waiting_snapshot")),
            );
        }
        body = body.child(self.timeline_state_line(lang, state.milestones_state));
        if let Some(error) = &state.milestones_error {
            body = body.child(self.timeline_error_box(
                lang,
                TimelineQueryKind::Milestones.label_key(),
                error,
                cx,
            ));
        }
        if state.milestones_loading_more {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "timeline.loading_more")),
            );
        }
        if state.milestones_loaded || state.milestones_detector.is_some() {
            body = body.child(Self::timeline_gap_box(&milestone_gap_notices(lang)));
            if let Some(detector) = &state.milestones_detector {
                let mut detectors = div()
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
                            .child(tr(lang, "timeline.milestones.detectors_title")),
                    );
                for status in build_detector_statuses(detector, lang) {
                    let mut card = div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_1()
                        .border_t_1()
                        .border_color(rgb(LINE))
                        .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                                    "● {} · {}: {} · {}: {}",
                                    status.label,
                                    tr(lang, "timeline.milestones.emitted_count"),
                                    status.emitted_count,
                                    tr(lang, "timeline.milestones.cooldown"),
                                    status
                                        .cooldown_last_tick
                                        .map_or_else(|| "—".to_owned(), |tick| tick.to_string())
                                )))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(sanitize_display(&status.status_line)),
                        );
                    for detail in &status.detail_lines {
                        card = card.child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(sanitize_display(detail)),
                        );
                    }
                    card = card
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(AMBER))
                                .child(status.selection_origin),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(AMBER))
                                .child(status.provisional_note),
                        );
                    detectors = detectors.child(card);
                }
                body = body.child(detectors);
            } else {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(tr(lang, "timeline.milestones.detector_unavailable")),
                );
            }
            if state.milestones_events.is_empty() {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "timeline.milestones.empty")),
                );
            } else {
                let cards = build_milestone_cards(&state.milestones_events, lang);
                let mut list = div().flex().flex_col().gap_2();
                for card in cards {
                    let mut card_div = div()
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
                                .child(format!(
                                    "◆ {} · tick {} · seq {}",
                                    card.categories.join(" + "),
                                    card.tick,
                                    card.sequence
                                )),
                        );
                    for reason in &card.reasons {
                        card_div =
                            card_div.child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                                "{} · {}",
                                reason.category_label,
                                sanitize_display(&reason.summary)
                            )));
                    }
                    card_div = card_div.child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "timeline.milestones.evidence")),
                    );
                    for row in &card.evidence {
                        card_div = card_div.child(Self::metric_row(
                            row.label.clone(),
                            sanitize_display(&row.value),
                        ));
                    }
                    card_div = card_div
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(AMBER))
                                .child(card.selection_origin),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(AMBER))
                                .child(card.provenance),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(card.provisional_note),
                        )
                        .child(div().text_xs().text_color(rgb(MUTED)).child(card.source));
                    list = list.child(card_div);
                }
                body = body.child(list);
            }
            if state.milestones_next_cursor.is_some() {
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Self::compact_button(
                            "timeline-milestones-load-more",
                            tr(lang, "timeline.load_more"),
                            false,
                            CYAN,
                            cx,
                            |this, _window, cx| this.timeline_load_more_milestones_action(cx),
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(AMBER))
                                .child(tr(lang, "timeline.more_available")),
                        ),
                );
            }
        } else if state.milestones_state == TimelineLoadState::Loading {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "timeline.loading")),
            );
        }
        body
    }

    fn timeline_event_log_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.timeline;
        let mut body = div().flex().flex_col().gap_2();
        if state.waiting_for_snapshot {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "timeline.waiting_snapshot")),
            );
        }
        body = body.child(self.timeline_state_line(lang, state.lineage_state));
        if let Some(error) = &state.lineage_error {
            body = body.child(self.timeline_error_box(
                lang,
                TimelineQueryKind::Lineage.label_key(),
                error,
                cx,
            ));
        }
        if state.lineage_loading_more {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "timeline.loading_more")),
            );
        }
        let mut header = div()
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
                    .child(tr(lang, "timeline.events.title")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "timeline.events.source_note")),
            );
        if let Some(snapshot) = &state.lineage_snapshot {
            header = header
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.events.identity",
                    format!(
                        "world_epoch={} · branch_id={} · tick={} · rev={}",
                        snapshot.world_epoch,
                        snapshot.branch_id.to_hex(),
                        snapshot.tick,
                        snapshot.revision
                    ),
                ))
                .child(Self::timeline_metadata_row(
                    lang,
                    "timeline.events.count",
                    format!(
                        "{} · {}: {}",
                        state.lineage_events.len(),
                        tr(lang, "timeline.events.nodes_count"),
                        state.lineage_nodes.len()
                    ),
                ));
        }
        body = body.child(header);
        body = body.child(Self::timeline_gap_box(&event_log_gap_notices(lang)));
        let filter_buttons = EventLogFilter::ALL
            .into_iter()
            .map(|filter| {
                let active = state.event_filter == filter;
                Self::compact_button(
                    match filter {
                        EventLogFilter::All => "timeline-event-filter-all",
                        EventLogFilter::Birth => "timeline-event-filter-birth",
                        EventLogFilter::Division => "timeline-event-filter-division",
                        EventLogFilter::Death => "timeline-event-filter-death",
                        EventLogFilter::Mutation => "timeline-event-filter-mutation",
                        EventLogFilter::HorizontalTransfer => "timeline-event-filter-hgt",
                    },
                    format!(
                        "{} {}",
                        if active { "◉" } else { "○" },
                        tr(lang, filter.label_key())
                    ),
                    active,
                    CYAN,
                    cx,
                    move |this, _window, cx| this.timeline_set_event_filter_action(filter, cx),
                )
            })
            .collect::<Vec<_>>();
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "timeline.events.filter")),
                )
                .children(filter_buttons),
        );
        if state.lineage_loaded {
            let entries = state.lineage_event_entries(lang);
            if entries.is_empty() {
                let key = if state.lineage_events.is_empty() {
                    "timeline.events.empty"
                } else {
                    "timeline.events.empty_filter"
                };
                body = body.child(div().text_xs().text_color(rgb(MUTED)).child(tr(lang, key)));
            } else {
                let mut rows = div().flex().flex_col().gap_1();
                for entry in entries {
                    rows = rows.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(LINE))
                            .bg(rgb(PANEL_ALT))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(CYAN))
                                    .child(format!("{} {}", entry.glyph, entry.kind_label)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT))
                                    .child(entry.identity_line()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(sanitize_display(&entry.detail)),
                            ),
                    );
                }
                body = body.child(rows);
            }
            if state.lineage_next_cursor.is_some() {
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Self::compact_button(
                            "timeline-events-load-more",
                            tr(lang, "timeline.load_more"),
                            false,
                            CYAN,
                            cx,
                            |this, _window, cx| this.timeline_load_more_events_action(cx),
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(AMBER))
                                .child(tr(lang, "timeline.more_available")),
                        ),
                );
            }
        } else if state.lineage_state == TimelineLoadState::Loading {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "timeline.loading")),
            );
        }
        body
    }

    fn timeline_checkpoint_action_line(&self, lang: Language) -> String {
        match &self.checkpoints.last_action {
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
                world_epoch,
                tick,
                revision,
                branch_name,
                ..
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
        }
    }

    fn timeline_preview_lines(&self, lang: Language) -> Vec<(String, String)> {
        let Some(summary) = &self.checkpoints.inspected_checkpoint else {
            return Vec::new();
        };
        let reasons = summary
            .reasons
            .iter()
            .map(|reason| crate::checkpoints::checkpoint_reason_label(lang, *reason))
            .collect::<Vec<_>>()
            .join(", ");
        vec![
            (
                tr(lang, "timeline.timeline.checkpoint_id"),
                format!("{}…", short_hex(&summary.checkpoint_id.to_hex(), 24)),
            ),
            (
                tr(lang, "timeline.timeline.label"),
                summary
                    .label
                    .as_deref()
                    .map(sanitize_display)
                    .unwrap_or_else(|| "—".to_owned()),
            ),
            (tr(lang, "timeline.timeline.tick"), summary.tick.to_string()),
            (
                tr(lang, "timeline.timeline.branch_id"),
                format!("{}…", short_hex(&summary.branch_id.to_hex(), 16)),
            ),
            (
                tr(lang, "timeline.timeline.state_hash"),
                format!("{}…", short_hex(&summary.state_hash.to_hex(), 24)),
            ),
            (
                tr(lang, "timeline.timeline.reasons"),
                if reasons.is_empty() {
                    "—".to_owned()
                } else {
                    reasons
                },
            ),
            (
                tr(lang, "timeline.timeline.pinned"),
                if summary.pinned {
                    tr(lang, "timeline.yes")
                } else {
                    tr(lang, "timeline.no")
                },
            ),
            (
                tr(lang, "timeline.timeline.parent"),
                summary
                    .parent_checkpoint_id
                    .map(|id| format!("{}…", short_hex(&id.to_hex(), 16)))
                    .unwrap_or_else(|| tr(lang, "timeline.none")),
            ),
            (
                tr(lang, "timeline.timeline.engine_build"),
                sanitize_display(&summary.engine_build_id),
            ),
            (
                tr(lang, "timeline.timeline.ruleset_hash"),
                format!("{}…", short_hex(&summary.ruleset_hash.to_hex(), 16)),
            ),
            (
                tr(lang, "timeline.timeline.isa_version"),
                summary.isa_version.to_string(),
            ),
            (
                tr(lang, "timeline.timeline.schema_version"),
                summary.snapshot_schema_version.to_string(),
            ),
            (
                tr(lang, "timeline.timeline.determinism_profile"),
                sanitize_display(&summary.determinism_profile),
            ),
            (
                tr(lang, "timeline.timeline.section_count"),
                summary.section_count.to_string(),
            ),
        ]
    }

    fn timeline_timeline_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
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
                    format!("{}x{} chunks", world.width_chunks, world.height_chunks),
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
            let branch_rows = view
                .branches
                .iter()
                .map(|branch| {
                    let selected = self.checkpoints.browse_branch == Some(branch.branch_id)
                        || self.checkpoints.active_branch == Some(branch.branch_id);
                    let id = branch.branch_id;
                    let forked = if branch.parent_branch_id.is_some() {
                        format!(" · {}", tr(lang, "checkpoint.branch_forked"))
                    } else {
                        String::new()
                    };
                    let current = if branch.is_current {
                        format!(" [{}]", tr(lang, "checkpoint.branch_active_tag"))
                    } else {
                        String::new()
                    };
                    div()
                        .id(SharedString::from(format!(
                            "timeline-branch-{}",
                            branch.branch_id.to_hex()
                        )))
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
                            window.focus(&this.focus_handle, cx);
                            this.timeline_select_branch_action(id, cx);
                        }))
                        .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                            "{} {}{}{}",
                            if selected { "▸" } else { "·" },
                            sanitize_display(&branch.branch_name),
                            current,
                            forked
                        )))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                            "branch_id={}… · parent={} · fork_checkpoint={} · head_checkpoint={}",
                            short_hex(&branch.branch_id.to_hex(), 12),
                            branch
                                .parent_branch_id
                                .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                                .unwrap_or_else(|| tr(lang, "timeline.none")),
                            branch
                                .fork_checkpoint_id
                                .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                                .unwrap_or_else(|| tr(lang, "timeline.none")),
                            branch
                                .head_checkpoint_id
                                .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                                .unwrap_or_else(|| tr(lang, "timeline.none")),
                        )))
                })
                .collect::<Vec<_>>();
            let mut branches_box =
                world_box.child(div().text_xs().text_color(rgb(CYAN)).child(format!(
                    "{} ({})",
                    tr(lang, "timeline.timeline.branches_title"),
                    view.branches.len()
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
                let inspect_mark = if inspect_selected { " ◉ PREVIEW" } else { "" };
                let id = summary.checkpoint_id;
                div()
                    .id(SharedString::from(format!(
                        "timeline-checkpoint-{}",
                        summary.checkpoint_id.to_hex()
                    )))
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
                        window.focus(&this.focus_handle, cx);
                        this.timeline_select_checkpoint_action(id, cx);
                    }))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                        "{glyph} tick {} · {}{}",
                        summary.tick, label, inspect_mark
                    )))
                    .child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                        "{} · {}",
                        if summary.pinned {
                            tr(lang, "checkpoint.pinned_yes")
                        } else {
                            tr(lang, "checkpoint.pinned_no")
                        },
                        short_hex(&summary.state_hash.to_hex(), 10)
                    )))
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
        let branch_text = if self.checkpoints.branch_name_input.is_empty() {
            tr(lang, "timeline.timeline.fork_placeholder")
        } else {
            sanitize_display(&self.checkpoints.branch_name_input)
        };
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
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                window.focus(&this.focus_handle, cx);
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
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(Self::compact_button(
                    "timeline-restore-button",
                    tr(lang, "timeline.timeline.restore_button"),
                    self.checkpoints.is_available(),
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
                    self.checkpoints.is_available(),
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

    pub(super) fn timeline_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let state = &self.timeline;
        let status = self.bridge.status();
        let context_line = format!(
            "world={} · branch={} · epoch={} · tick {} · rev {} · state={}",
            state
                .active_world
                .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                .unwrap_or_else(|| "—".to_owned()),
            state
                .active_branch
                .map(|id| format!("{}…", short_hex(&id.to_hex(), 12)))
                .unwrap_or_else(|| "—".to_owned()),
            state
                .active_epoch
                .map(|epoch| epoch.to_string())
                .unwrap_or_else(|| "—".to_owned()),
            status.tick,
            status.revision,
            status.state_label(),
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
        };
        let card = div()
            .id("timeline-overlay")
            .w(relative(0.92))
            .max_w(scaled_rem(1420.0))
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
        Self::modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }
}
