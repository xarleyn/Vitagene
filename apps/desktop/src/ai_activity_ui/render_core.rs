#[allow(unused_imports)]
use super::*;

impl VitageneDesktop {
    // ------------------------------------------------------------------
    // Overlay rendering
    // ------------------------------------------------------------------

    pub(super) fn ai_section(title: impl Into<SharedString>, focused: bool, color: u32) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(if focused { CYAN } else { LINE }))
            .bg(rgb(if focused { 0x0A1924 } else { PANEL_ALT }))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(color))
                    .child(format!(
                        "{} {}",
                        if focused { "▸" } else { "·" },
                        title.into()
                    )),
            )
    }

    pub(super) fn ai_state_line(lang: Language, state: AiLoadState) -> Div {
        div().text_xs().text_color(rgb(MUTED)).child(format!(
            "{} {} · {}",
            state.glyph(),
            tr(lang, state.label_key()),
            tr(lang, "ai.readonly_badge")
        ))
    }

    pub(super) fn ai_error_banner(&self, lang: Language) -> Option<Div> {
        let state = &self.ai_activity;
        let mut banner = None;
        if let Some(error) = &state.error {
            let class = if error.is_core(SimErrorCode::CheckpointUnavailable) {
                tr(lang, "error.class.unavailable")
            } else if error.retryable() {
                tr(lang, "error.class.retryable")
            } else {
                tr(lang, "error.class.terminal")
            };
            banner = Some(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "⚠ {} · {} · {} · {}",
                tr(lang, "ai.error"),
                class,
                error.code_name(),
                sanitize_display(error.detail())
            )));
        } else if let Some(reason) = &state.unavailable_reason
            && !state.repo_available
        {
            banner = Some(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "⚠ {} · {}",
                tr(lang, "ai.state.unavailable"),
                sanitize_display(reason)
            )));
        }
        if let Some(block) = &state.block {
            let block_line = div().text_xs().text_color(rgb(AMBER)).child(format!(
                "⚠ {} · {}",
                tr(lang, "ai.blocked"),
                tr(lang, block.label_key())
            ));
            banner = Some(match banner {
                Some(existing) => existing.child(block_line),
                None => block_line,
            });
        }
        banner
    }

    pub(super) fn ai_activity_section(&self, lang: Language, cx: &mut Context<Self>) -> Div {
        let state = &self.ai_activity;
        let mut section = Self::ai_section(
            tr(lang, "ai.tab.activity"),
            state.focus == AiActivityFocus::List,
            TEAL,
        )
        .child(Self::ai_state_line(lang, state.provenance_state));
        let filters = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(Self::compact_button(
                "ai-filter-actor",
                format!(
                    "{}: {}",
                    tr(lang, "ai.filter.actor"),
                    state
                        .actor_filter
                        .as_deref()
                        .map(sanitize_display)
                        .unwrap_or_else(|| tr(lang, "ai.filter.all"))
                ),
                state.actor_filter.is_some(),
                CYAN,
                cx,
                |this, _w, cx| {
                    this.ai_activity.cycle_actor_filter();
                    this.ai_activity_after_filter_change();
                    cx.notify();
                },
            ))
            .child(Self::compact_button(
                "ai-filter-kind",
                format!(
                    "{}: {}",
                    tr(lang, "ai.filter.kind"),
                    tr(lang, state.kind_filter.label_key())
                ),
                state.kind_filter != crate::ai_activity::ActivityKindFilter::All,
                CYAN,
                cx,
                |this, _w, cx| {
                    this.ai_activity.cycle_kind_filter(true);
                    this.ai_activity_after_filter_change();
                    cx.notify();
                },
            ))
            .child(Self::compact_button(
                "ai-filter-branch",
                format!(
                    "{}: {}",
                    tr(lang, "ai.filter.branch"),
                    if state.branch_scoped {
                        tr(lang, "ai.filter.current_branch")
                    } else {
                        tr(lang, "ai.filter.all_branches")
                    }
                ),
                state.branch_scoped,
                CYAN,
                cx,
                |this, _w, cx| {
                    this.ai_activity.toggle_branch_scope();
                    this.ai_activity_after_filter_change();
                    cx.notify();
                },
            ))
            .child(Self::compact_button(
                "ai-filter-window",
                format!(
                    "{}: {}",
                    tr(lang, "ai.filter.tick"),
                    tr(lang, state.tick_window.label_key())
                ),
                state.tick_window != crate::ai_activity::TickWindow::All,
                CYAN,
                cx,
                |this, _w, cx| {
                    this.ai_activity.cycle_tick_window(true);
                    this.ai_activity_after_filter_change();
                    cx.notify();
                },
            ))
            .child(Self::compact_button(
                "ai-activity-prev",
                tr(lang, "ai.page.prev"),
                false,
                CYAN,
                cx,
                |this, _w, cx| this.ai_activity_prev_page_action(cx),
            ))
            .child(Self::compact_button(
                "ai-activity-next",
                tr(lang, "ai.page.next"),
                false,
                CYAN,
                cx,
                |this, _w, cx| this.ai_activity_next_page_action(cx),
            ));
        section = section
            .child(filters)
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{} · {} {} / {} · {}",
                tr(lang, "ai.note.history_incomplete"),
                tr(lang, "ai.page.offset"),
                state.provenance_offset,
                state.provenance_total,
                tr(lang, "ai.note.session_checkpoints")
            )));
        if state.provenance_state == AiLoadState::Empty {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "ai.activity.empty")),
            );
        }
        for (index, entry) in self.ai_activity.activity_entries().into_iter().enumerate() {
            let selected = index == self.ai_activity.activity_index;
            let line = match entry.kind {
                AiActivityEntryKind::Provenance => {
                    let mut text = entry
                        .provenance
                        .as_ref()
                        .map(provenance_summary)
                        .unwrap_or_default();
                    if let Some(row) = &entry.provenance {
                        let record = &row.record;
                        if let Some((before, after)) =
                            self.ai_activity.session_checkpoints_for(record.proposal_id)
                        {
                            text.push_str(&format!(
                                " · {} before {}… after {}…",
                                tr(lang, "ai.note.session_checkpoints"),
                                short_hex(&before.to_hex(), 12),
                                short_hex(&after.to_hex(), 12)
                            ));
                        }
                    }
                    text
                }
                AiActivityEntryKind::ResearchJob => entry
                    .research_job
                    .as_ref()
                    .map(|job| {
                        format!(
                            "{} · {} · label {} · state {} · tick {} · pinned {} · expires {}",
                            tr(lang, "ai.entry.research_job"),
                            sanitize_display(&job.job_id),
                            sanitize_display(&job.label),
                            sanitize_display(&job.state),
                            job.context.tick,
                            job.pinned,
                            job.expires_at_tick
                                .map(|tick| tick.to_string())
                                .unwrap_or_else(|| "—".to_owned())
                        )
                    })
                    .unwrap_or_default(),
                AiActivityEntryKind::ResearchArtifact => entry
                    .research_artifact
                    .as_ref()
                    .map(|artifact| {
                        format!(
                            "{} · {} (job {}) · label {} · media {} · hash {}… · size {} B · pinned {} · expires {} · no bytes",
                            tr(lang, "ai.entry.research_artifact"),
                            sanitize_display(&artifact.artifact_id),
                            sanitize_display(&artifact.job_id),
                            sanitize_display(&artifact.label),
                            sanitize_display(&artifact.media_type),
                            short_hex(&artifact.content_hash.to_hex(), 16),
                            artifact.size_bytes,
                            artifact.pinned,
                            artifact
                                .expires_at_tick
                                .map(|tick| tick.to_string())
                                .unwrap_or_else(|| "—".to_owned())
                        )
                    })
                    .unwrap_or_default(),
            };
            let icon = match entry.kind {
                AiActivityEntryKind::Provenance => "◆",
                AiActivityEntryKind::ResearchJob => "▤",
                AiActivityEntryKind::ResearchArtifact => "▥",
            };
            section = section.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .py_1()
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .child(
                        div()
                            .min_w(px(0.0))
                            .text_xs()
                            .text_color(rgb(if selected { TEXT } else { MUTED }))
                            .child(format!(
                                "{} {} {}",
                                if selected { "▸" } else { "·" },
                                icon,
                                sanitize_display(&line)
                            )),
                    )
                    .child(Self::compact_button(
                        "ai-activity-select",
                        tr(lang, "ai.select"),
                        selected,
                        CYAN,
                        cx,
                        move |this, _w, cx| {
                            this.ai_activity.activity_index = index;
                            cx.notify();
                        },
                    )),
            );
        }
        section
    }

    pub(super) fn ai_review_details(&self, lang: Language, review: &ProposalReview) -> Div {
        let mut details = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(CYAN))
                    .child(tr(lang, "ai.approval.review")),
            )
            .child(Self::metric_row(
                tr(lang, "ai.proposal.id"),
                review.proposal_id.to_hex(),
            ))
            .child(Self::metric_row(
                tr(lang, "ai.proposal.hash"),
                review.content_hash.to_hex(),
            ))
            .child(Self::metric_row(
                tr(lang, "ai.review.computed_hash"),
                review
                    .computed_hash
                    .map(|hash| hash.to_hex())
                    .unwrap_or_else(|| "—".to_owned()),
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(if review.hash_matches { TEAL } else { AMBER }))
                    .child(format!(
                        "{} {}",
                        if review.hash_matches { "✓" } else { "⚠" },
                        tr(
                            lang,
                            if review.hash_matches {
                                "ai.review.hash_match"
                            } else {
                                "ai.review.hash_mismatch"
                            }
                        )
                    )),
            )
            .child(Self::metric_row(
                tr(lang, "ai.review.preconditions"),
                format!(
                    "world {}… · branch {}… · epoch {} · tick {} · rev {}",
                    short_hex(&review.preconditions.world_id.to_hex(), 8),
                    short_hex(&review.preconditions.branch_id.to_hex(), 8),
                    review.preconditions.world_epoch,
                    review.preconditions.expected_tick,
                    review.preconditions.expected_revision
                ),
            ))
            .child(Self::metric_row(
                tr(lang, "ai.review.diff"),
                sanitize_display(&review.summary()),
            ))
            .child(Self::metric_row(
                tr(lang, "ai.review.idempotency"),
                sanitize_display(review.idempotency_key.as_str()),
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "ai.review.single_use_note")),
            );
        if !review.hash_matches {
            details = details.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "ai.review.approve_blocked_hash")),
            );
        }
        details
    }
}
