#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    pub(crate) fn timeline(
        &self,
        hud: &Hud,
        effective: EffectiveLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let metrics = self.metrics();
        let timeline_height = effective.timeline_height.unwrap_or_default();
        let status = &hud.status;
        let running = status.state == SimState::Running;
        let play_label = if running {
            tr(self.ui.language, "timeline.pause")
        } else {
            tr(self.ui.language, "timeline.play")
        };
        let speed_label = format_speed(status.speed_numerator, status.speed_denominator);
        let summary = self.summary_history.back();
        let lang = self.ui.language;
        let state_label = Self::status_state_label(lang, status);
        let dev_mode = self.ui.visual.dev_mode;
        let summary_text = summary
            .map(|sample| {
                if dev_mode {
                    tr_fmt(
                        lang,
                        "timeline.summary",
                        &[
                            &sample.tick.to_string(),
                            &fmt_count(sample.cell_count as usize),
                            &fmt_count(sample.bond_count as usize),
                            &sample.field_tile_count.to_string(),
                            &format!("{:.2}", hud.alpha),
                            &speed_label,
                            &state_label,
                        ],
                    )
                } else {
                    tr_fmt(
                        lang,
                        "timeline.summary_game",
                        &[
                            &sample.tick.to_string(),
                            &fmt_count(sample.cell_count as usize),
                            &fmt_count(sample.bond_count as usize),
                            &speed_label,
                            &state_label,
                        ],
                    )
                }
            })
            .unwrap_or_else(|| {
                tr_fmt(
                    lang,
                    "timeline.summary_no_frame",
                    &[&status.tick.to_string(), &speed_label, &state_label],
                )
            });

        let speed_buttons: Vec<Stateful<Div>> = SPEED_PRESETS
            .iter()
            .enumerate()
            .map(|(index, &(numerator, denominator, label))| {
                let active =
                    status.speed_numerator == numerator && status.speed_denominator == denominator;
                let id: &'static str = match index {
                    0 => "speed-0",
                    1 => "speed-1",
                    2 => "speed-2",
                    3 => "speed-3",
                    4 => "speed-4",
                    5 => "speed-5",
                    6 => "speed-6",
                    7 => "speed-7",
                    _ => "speed-8",
                };
                Self::compact_button(id, label, active, CYAN, cx, move |this, _window, cx| {
                    this.set_speed(numerator, denominator, cx);
                })
            })
            .collect();

        div()
            .id("timeline-panel")
            .role(gpui::Role::Region)
            .aria_label(tr(lang, "a11y.region.timeline"))
            .h(px(timeline_height))
            .flex_none()
            .flex()
            .flex_col()
            .child(self.timeline_resize_handle(cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .bg(rgb(PANEL))
                    .border_t_1()
                    .border_color(rgb(if self.ui.focus.focused() == FocusRegion::Timeline {
                        CYAN
                    } else {
                        LINE
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .flex_none()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .min_w(px(0.0))
                                            .truncate()
                                            .text_xs()
                                            .text_color(rgb(CYAN))
                                            .child(tr(lang, "panel.timeline")),
                                    )
                                    .child(if dev_mode {
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(rgb(AMBER))
                                            .child(tr(lang, "timeline.no_analytics"))
                                    } else {
                                        div()
                                    }),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Self::pill_button(
                                            "play-toggle",
                                            play_label,
                                            running,
                                            if running { TEAL } else { AMBER },
                                            cx,
                                            |this, _window, cx| this.toggle_play_inner(cx),
                                        )
                                        .child(
                                            div()
                                                .size(px(metrics.state_dot_size()))
                                                .rounded_full()
                                                .bg(rgb(if running { TEAL } else { AMBER })),
                                        ),
                                    )
                                    .child(Self::compact_button(
                                        "step-one",
                                        tr(lang, "timeline.step"),
                                        false,
                                        CYAN,
                                        cx,
                                        |this, _window, cx| this.step_ticks(1, cx),
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_none()
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(tr(lang, "timeline.speed")),
                            )
                            .children(speed_buttons),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w_full()
                            .min_w(px(0.0))
                            .truncate()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(summary_text),
                    ),
            )
    }

    pub(crate) fn onboarding_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let collapsed = self.ui.layout.is_collapsed(PanelId::Onboarding);
        if !self.ui.onboarding.is_visible(collapsed) {
            return None;
        }
        let lang = self.ui.language;
        let state = &self.ui.onboarding;
        let step = state.step();
        let (index, total) = state.progress();
        let mut panel = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .bg(rgb(0x081520))
            .border_b_1()
            .border_color(rgb(CYAN))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(format!(
                                "{} · {} {}/{}",
                                tr(lang, "onboarding.title"),
                                tr(lang, "onboarding.progress"),
                                index,
                                total
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(Self::compact_button_with_hint(
                                "onboarding-prev",
                                tr(lang, "onboarding.prev"),
                                tooltips::button_tooltip(lang, "onboarding-prev"),
                                false,
                                CYAN,
                                cx,
                                |this, _window, cx| {
                                    this.ui.onboarding.back();
                                    this.sync_ui_session_file();
                                    cx.notify();
                                },
                            ))
                            .child(Self::compact_button_with_hint(
                                "onboarding-show-me",
                                tr(lang, "onboarding.show_me"),
                                tooltips::button_tooltip(lang, "onboarding-show-me"),
                                false,
                                CYAN,
                                cx,
                                move |this, _window, cx| {
                                    this.show_onboarding_step(step, cx);
                                },
                            ))
                            .child(Self::compact_button_with_hint(
                                "onboarding-next",
                                tr(lang, "onboarding.next"),
                                tooltips::button_tooltip(lang, "onboarding-next"),
                                false,
                                CYAN,
                                cx,
                                |this, _window, cx| {
                                    this.ui.onboarding.advance();
                                    this.sync_ui_session_file();
                                    cx.notify();
                                },
                            ))
                            .child(Self::compact_button_with_hint(
                                "onboarding-dismiss",
                                tr(lang, "onboarding.dismiss"),
                                tooltips::button_tooltip(lang, "onboarding-dismiss"),
                                false,
                                AMBER,
                                cx,
                                |this, _window, cx| {
                                    this.ui.onboarding.dismiss();
                                    this.sync_ui_session_file();
                                    cx.notify();
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(TEXT))
                    .child(tr(
                        lang,
                        if self.ui.visual.dev_mode {
                            step.title_key()
                        } else {
                            step.game_title_key()
                        },
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                    .text_color(rgb(TEXT))
                    .child(tr(
                        lang,
                        if self.ui.visual.dev_mode {
                            step.body_key()
                        } else {
                            step.game_body_key()
                        },
                    )),
            );
        let (status_glyph, status_text, status_color) = if state.is_completed(step) {
            ("✓", tr(lang, "onboarding.status.completed"), TEAL)
        } else if let Some(block_text) = self.onboarding_block_text(step) {
            (
                "◇",
                tr_fmt(lang, "onboarding.status.blocked", &[&block_text]),
                AMBER,
            )
        } else {
            let (done, total) = state.requirement_progress(step);
            (
                "○",
                format!(
                    "{} · {}",
                    tr(lang, "onboarding.status.in_progress"),
                    tr_fmt(
                        lang,
                        "onboarding.requirements",
                        &[&done.to_string(), &total.to_string()],
                    )
                ),
                MUTED,
            )
        };
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(status_color))
                        .child(status_glyph),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(status_color))
                        .child(status_text),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "onboarding.note")),
                ),
        );
        if state.finished {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(TEAL))
                    .child(format!("✓ {}", tr(lang, "onboarding.done"))),
            );
        }
        Some(panel)
    }

    pub(crate) fn center_column(
        &self,
        hud: &Hud,
        effective: EffectiveLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut column = div()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.viewport_area(hud, cx));
        if let Some(banner) = self.onboarding_banner(cx) {
            column = column.child(banner);
        }
        if effective.timeline_height.is_some() {
            column = column.child(self.timeline(hud, effective, cx));
        }
        column
    }
}
