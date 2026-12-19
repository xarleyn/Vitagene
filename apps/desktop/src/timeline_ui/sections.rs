#[allow(unused_imports)]
use super::*;

impl VitageneDesktop {
    pub(super) fn timeline_analytics_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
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
                    tr_fmt(
                        lang,
                        "timeline.snapshot_line",
                        &[
                            &view.snapshot.tick.to_string(),
                            &view.snapshot.revision.to_string(),
                            &view.snapshot.world_epoch.to_string(),
                        ],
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
                            tr_fmt(
                                lang,
                                "timeline.field_total_label",
                                &[
                                    &tr(lang, "timeline.analytics.field_total"),
                                    &total.field_id.to_string(),
                                ],
                            ),
                            tr_fmt(
                                lang,
                                "timeline.field_total_value",
                                &[
                                    &total.total_q16_16.to_string(),
                                    &crate::timeline::format_q16_16(
                                        i64::from(total.total_q16_16),
                                        3,
                                    ),
                                ],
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

    pub(super) fn timeline_milestones_section(
        &self,
        lang: Language,
        cx: &mut Context<Self>,
    ) -> Div {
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
                                .child(tr_fmt(
                                    lang,
                                    "timeline.milestone_row",
                                    &[
                                        &card.categories.join(" + "),
                                        &card.tick.to_string(),
                                        &card.sequence.to_string(),
                                    ],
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

    pub(super) fn timeline_event_log_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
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
                    tr_fmt(
                        lang,
                        "timeline.events.identity_value",
                        &[
                            &snapshot.world_epoch.to_string(),
                            &snapshot.branch_id.to_hex(),
                            &snapshot.tick.to_string(),
                            &snapshot.revision.to_string(),
                        ],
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

    pub(super) fn timeline_checkpoint_action_line(&self, lang: Language) -> String {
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

    pub(super) fn timeline_preview_lines(&self, lang: Language) -> Vec<(String, String)> {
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
}
