#[allow(unused_imports)]
use crate::*;

fn a11y_pattern_key(pattern: &str) -> &'static str {
    match pattern {
        "solid" => "a11y.pattern.solid",
        "dashed" => "a11y.pattern.dashed",
        "double" => "a11y.pattern.double",
        "dotted" => "a11y.pattern.dotted",
        _ => "a11y.pattern.solid",
    }
}

impl DesktopRuntime {
    pub(crate) fn settings_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let language_buttons = Language::ALL
            .into_iter()
            .map(|language| {
                let active = self.ui.language == language;
                let label = format!(
                    "{} {} · {}",
                    if active { "●" } else { "○" },
                    language.code().to_ascii_uppercase(),
                    language.endonym()
                );
                let id = match language {
                    Language::En => "settings-lang-en",
                    Language::Ru => "settings-lang-ru",
                };
                Self::compact_button(id, label, active, CYAN, cx, move |this, _w, cx| {
                    this.set_language(language, cx);
                })
            })
            .collect::<Vec<_>>();
        let status_legend = STATUS_CUES
            .iter()
            .map(|cue| {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(cue.color))
                    .text_xs()
                    .text_color(rgb(cue.color))
                    .child(format!(
                        "{} {} ({})",
                        cue.glyph,
                        tr(lang, cue.label_key),
                        tr(lang, a11y_pattern_key(cue.pattern))
                    ))
            })
            .collect::<Vec<_>>();
        let onboarding_label = if self.ui.onboarding.dismissed {
            tr(lang, "onboarding.reopen")
        } else {
            tr(lang, "onboarding.dismiss")
        };
        let scale = self.ui.visual.ui_scale_percent;
        let effective = self.last_effective;
        let inspector_text = match effective.inspector_width {
            Some(width) => format!("{width:.0}px"),
            None if self.ui.layout.is_collapsed(PanelId::Inspector) => {
                tr(lang, "settings.panel_hidden").to_string()
            }
            None => tr(lang, "settings.panel_auto_hidden").to_string(),
        };
        let timeline_text = match effective.timeline_height {
            Some(height) => format!("{height:.0}px"),
            None if self.ui.layout.is_collapsed(PanelId::Timeline) => {
                tr(lang, "settings.panel_hidden").to_string()
            }
            None => tr(lang, "settings.panel_auto_hidden").to_string(),
        };
        let layout_mode = tr(
            lang,
            if effective.compact {
                "layout.mode.compact"
            } else {
                "layout.mode.standard"
            },
        );
        let card = div()
            .id("settings-overlay")
            .debug_selector(|| "settings-overlay".into())
            .role(gpui::Role::Dialog)
            .aria_label(tr(lang, "settings.title"))
            .w(relative(0.76))
            .max_w(px(self.metrics().scaled(1040.0)))
            .max_h(relative(0.92))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .overflow_hidden()
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "settings.title")),
                    )
                    .child(Self::compact_button(
                        "settings-close",
                        tr(lang, "settings.close"),
                        false,
                        AMBER,
                        cx,
                        |this, _w, cx| this.close_overlay(cx),
                    )),
            );
        let body = div()
            .id("settings-content")
            .debug_selector(|| "settings-content".into())
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "settings.world_untouched")),
            )
            .child(self.autosave_settings(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "settings.language")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.language_help")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .children(language_buttons),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "settings.onboarding")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.onboarding_help")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Self::compact_button(
                                "settings-onboarding-toggle",
                                onboarding_label,
                                false,
                                CYAN,
                                cx,
                                |this, _w, cx| {
                                    this.ui.onboarding.toggle();
                                    this.sync_ui_session_file();
                                    cx.notify();
                                },
                            ))
                            .child(Self::compact_button(
                                "settings-onboarding-reset",
                                tr(lang, "settings.onboarding_reset"),
                                false,
                                AMBER,
                                cx,
                                |this, _w, cx| this.reset_onboarding(cx),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "settings.layout")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.layout_help")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Self::compact_button(
                                    "settings-layout-reset",
                                    tr(lang, "settings.layout_reset"),
                                    false,
                                    CYAN,
                                    cx,
                                    |this, _w, cx| this.reset_layout(cx),
                                )
                                .debug_selector(|| "settings-layout-reset".into())
                                .flex_none(),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(format!(
                                        "{}: {} · {} {} · {} {}",
                                        tr(lang, "layout.mode.label"),
                                        layout_mode,
                                        tr(lang, "settings.effective_inspector"),
                                        inspector_text,
                                        tr(lang, "settings.effective_timeline"),
                                        timeline_text,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.layout_hint")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "settings.visual")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(Self::compact_button(
                                "settings-reduced-motion",
                                format!(
                                    "{} {}",
                                    if self.ui.visual.reduced_motion {
                                        "●"
                                    } else {
                                        "○"
                                    },
                                    tr(lang, "settings.reduced_motion")
                                ),
                                self.ui.visual.reduced_motion,
                                CYAN,
                                cx,
                                |this, _w, cx| this.toggle_reduced_motion(cx),
                            ))
                            .child(Self::compact_button(
                                "settings-dev-mode",
                                format!(
                                    "{} {}",
                                    if self.ui.visual.dev_mode {
                                        "●"
                                    } else {
                                        "○"
                                    },
                                    tr(lang, "settings.dev_mode")
                                ),
                                self.ui.visual.dev_mode,
                                CYAN,
                                cx,
                                |this, _w, cx| this.toggle_dev_mode(cx),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Self::compact_button(
                                "settings-scale-down",
                                "− 25%",
                                false,
                                CYAN,
                                cx,
                                |this, _w, cx| this.adjust_ui_scale(-25, cx),
                            ))
                            .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                                "{} {}%",
                                tr(lang, "settings.scale"),
                                scale
                            )))
                            .child(Self::compact_button(
                                "settings-scale-up",
                                "+ 25%",
                                false,
                                CYAN,
                                cx,
                                |this, _w, cx| this.adjust_ui_scale(25, cx),
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.reduced_motion_help")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.dev_mode_help")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.scale_help")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(AMBER))
                            .child(tr(lang, "settings.reset_session")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.session_untouched")),
                    )
                    .child(Self::compact_button(
                        "settings-session-reset",
                        tr(lang, "settings.reset_session"),
                        false,
                        AMBER,
                        cx,
                        |this, _w, cx| this.reset_ui_session(cx),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "settings.a11y")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "settings.a11y_help")),
                    )
                    .child(div().text_xs().text_color(rgb(AMBER)).child(
                        if self.ui.visual.dev_mode {
                            tr(lang, ACCESSIBILITY_SPIKE.note_key)
                        } else {
                            tr(lang, "a11y.platform_tree_game")
                        },
                    ))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(
                        if self.ui.visual.dev_mode {
                            format!(
                                "{} · {}",
                                tr(lang, "a11y.focus_ring"),
                                tr(lang, "a11y.accesskit.platform_tree")
                            )
                        } else {
                            tr(lang, "a11y.focus_ring")
                        },
                    ))
                    .child(div().flex().flex_wrap().gap_1().children(status_legend)),
            );
        self.modal_backdrop(cx, card.child(body), |this, cx| this.close_overlay(cx))
    }
}
