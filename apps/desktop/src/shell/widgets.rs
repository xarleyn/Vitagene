#[allow(unused_imports)]
use crate::*;
use vitagene_ui_kit::{KeyValueRow, ProgressBar, StatusTone};

/// Small tooltip view used by GPUI's hover tooltip builder for buttons,
/// palette rows and ISA opcode rows. Text is already localized at call time.
struct TooltipView {
    text: SharedString,
}

impl Render for TooltipView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .max_w(px(420.0))
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .text_xs()
            .text_color(rgb(TEXT))
            .child(self.text.clone())
    }
}

pub(crate) fn attach_tooltip(
    element: Stateful<Div>,
    text: impl Into<SharedString>,
) -> Stateful<Div> {
    let text = text.into();
    element.tooltip(move |_window, cx| cx.new(|_| TooltipView { text: text.clone() }).into())
}

/// Positioned tooltip bubble for the left rail (VIT-194).
///
/// Unlike GPUI's pointer-anchored tooltip, this element is placed by the host
/// through a local `anchored()` layer to the right of the rail, with full
/// localized text exposed as `Role::Tooltip` + `aria_label`.
pub(crate) fn rail_tooltip_bubble(text: impl Into<SharedString>) -> Stateful<Div> {
    let text: SharedString = text.into();
    let label = text.clone();
    div()
        .id("rail-tooltip")
        .debug_selector(|| "rail-tooltip".into())
        .role(gpui::Role::Tooltip)
        .aria_label(label)
        .px_2()
        .py_1()
        .max_w(px(420.0))
        .rounded_sm()
        .border_1()
        .border_color(rgb(LINE))
        .bg(rgb(PANEL_ALT))
        .text_xs()
        .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
        .text_color(rgb(TEXT))
        .child(text)
}

impl DesktopRuntime {
    // ----------------------------------------------------------------------
    // Reusable UI pieces
    // ----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn pill_button(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        active: bool,
        accent: u32,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut VitageneDesktop, &mut Window, &mut Context<VitageneDesktop>) + 'static,
    ) -> Stateful<Div> {
        let id: SharedString = id.into();
        let label: SharedString = label.into();
        let tooltip = label.clone();
        let key = id.to_string();
        let focus_handle =
            a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Button);
        let accessible = a11y_ui::accessible_label(label.as_ref());
        let focus_for_click = focus_handle.clone();
        let button = div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .gap_2()
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(if active { rgb(accent) } else { rgb(LINE) })
            .bg(if active { rgb(0x0E2635) } else { rgb(0x0A131D) })
            .text_xs()
            .text_color(if active { rgb(accent) } else { rgb(MUTED) })
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12283A)))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&focus_for_click, cx);
                on_click(this, window, cx);
            }))
            .child(label);
        let button = a11y_ui::a11y_style_control(
            button,
            &focus_handle,
            &key,
            gpui::Role::Button,
            accessible,
        )
        .aria_toggled(a11y_ui::toggled(active));
        attach_tooltip(button, tooltip)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compact_button(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        active: bool,
        accent: u32,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut VitageneDesktop, &mut Window, &mut Context<VitageneDesktop>) + 'static,
    ) -> Stateful<Div> {
        let label: SharedString = label.into();
        let tooltip = label.clone();
        Self::compact_button_with_hint(id, label, tooltip, active, accent, cx, on_click)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compact_button_with_hint(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        hint: impl Into<SharedString>,
        active: bool,
        accent: u32,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut VitageneDesktop, &mut Window, &mut Context<VitageneDesktop>) + 'static,
    ) -> Stateful<Div> {
        let id: SharedString = id.into();
        let label: SharedString = label.into();
        let hint: SharedString = hint.into();
        let key = id.to_string();
        let focus_handle =
            a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Button);
        let accessible = a11y_ui::accessible_label(label.as_ref());
        let focus_for_click = focus_handle.clone();
        let has_hint = hint.as_ref() != label.as_ref();
        let button = div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(if active { rgb(accent) } else { rgb(LINE) })
            .bg(if active { rgb(0x0E2635) } else { rgb(0x0A131D) })
            .text_xs()
            .text_color(if active { rgb(accent) } else { rgb(MUTED) })
            .cursor_pointer()
            .hover(|style| style.bg(rgb(0x12283A)))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&focus_for_click, cx);
                on_click(this, window, cx);
            }))
            .child(label);
        let button = a11y_ui::a11y_style_control(
            button,
            &focus_handle,
            &key,
            gpui::Role::Button,
            accessible,
        )
        .aria_toggled(a11y_ui::toggled(active));
        let button = if has_hint {
            button.aria_description(hint.clone())
        } else {
            button
        };
        attach_tooltip(button, hint)
    }

    pub(crate) fn metric_row(
        label: impl Into<SharedString>,
        value: impl Into<SharedString>,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .py(scaled_rem(BASE_METRIC_ROW_PADDING_Y_PX))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(KeyValueRow::new(label, value))
    }

    /// Energy row with explicit raw / `u` / `E` units (`1u = 256 raw`,
    /// `1E = 65536 raw`). The bar is the normalized `E` value for display only.
    pub(crate) fn energy_row(lang: Language, raw: i32, dev_mode: bool) -> impl IntoElement {
        let e_value = raw as f32 / 65536.0;
        let u_value = raw as f32 / 256.0;
        let bar_fraction = e_value.clamp(0.0, 1.0);
        let energy_label = tr(lang, "inspector.energy");
        let energy_value = if dev_mode {
            format!("E {e_value:.4} · u {u_value:.2} · raw {raw}")
        } else {
            format!("E {e_value:.4}")
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .py(scaled_rem(BASE_METRIC_ROW_PADDING_Y_PX))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(KeyValueRow::new(energy_label.clone(), energy_value))
            .child(
                ProgressBar::new("inspector-energy-bar", bar_fraction)
                    .aria_label(energy_label)
                    .tone(StatusTone::Warning)
                    .w_full(),
            )
    }

    pub(crate) fn overlay_chip() -> Div {
        div()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgba(0x060C14E6))
    }

    pub(crate) fn status_state_label(lang: Language, status: &BridgeStatus) -> String {
        if status.pending.pausing {
            tr(lang, "status.pending.pausing")
        } else if status.pending.starting {
            tr(lang, "status.pending.starting")
        } else if status.pending.stepping {
            tr(lang, "status.pending.stepping")
        } else if status.pending.resyncing {
            tr(lang, "status.pending.resyncing")
        } else {
            tr(lang, cue_for_sim_state(status.state).label_key)
        }
    }

    /// Visual status cue duplicated by glyph, text and border style so state is
    /// never communicated by color alone (docs/06 §6.6, T17). Legacy EN entry
    /// kept for existing headless tests; UI uses `state_visual_for(lang, ..)`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn state_visual(status: &BridgeStatus) -> StateVisual {
        Self::state_visual_for(Language::En, status)
    }

    pub(crate) fn state_visual_for(lang: Language, status: &BridgeStatus) -> StateVisual {
        let label = Self::status_state_label(lang, status);
        if status.pending_any() {
            return StateVisual {
                label,
                glyph: "…",
                color: CYAN,
                dashed: true,
            };
        }
        let cue = cue_for_sim_state(status.state);
        StateVisual {
            label,
            glyph: cue.glyph,
            color: cue.color,
            dashed: cue.dashed,
        }
    }

    pub(crate) fn is_synthetic_source(status: &BridgeStatus) -> bool {
        status.source_label == "SYNTHETIC DEMO"
    }

    /// Source badge with an explicit glyph and label; synthetic fallback also
    /// uses a dashed border instead of amber color alone.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn source_visual(status: &BridgeStatus) -> SourceVisual {
        Self::source_visual_for(Language::En, status)
    }

    pub(crate) fn source_visual_for(lang: Language, status: &BridgeStatus) -> SourceVisual {
        Self::source_visual_for_mode(lang, true, status)
    }

    /// Source badge for the active presentation mode: Game View shows only
    /// Live / Demo mode; Dev Mode keeps the technical source/protocol label.
    pub(crate) fn source_visual_for_mode(
        lang: Language,
        dev_mode: bool,
        status: &BridgeStatus,
    ) -> SourceVisual {
        if Self::is_synthetic_source(status) {
            SourceVisual {
                glyph: "◇",
                text: tr(
                    lang,
                    if dev_mode {
                        "status.source.synthetic"
                    } else {
                        "status.source.synthetic_game"
                    },
                ),
                color: AMBER,
                border: 0x4A3A1A,
                bg: 0x1A1408,
                dashed: true,
            }
        } else {
            SourceVisual {
                glyph: "◆",
                text: if dev_mode {
                    tr_fmt(lang, "status.source.live", &[status.source_label])
                } else {
                    tr(lang, "status.source.live_game")
                },
                color: TEAL,
                border: 0x1C4A3A,
                bg: 0x0A1A16,
                dashed: false,
            }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn selection_visual(current_present: bool, stale: bool) -> SelectionVisual {
        Self::selection_visual_for(Language::En, current_present, stale)
    }

    pub(crate) fn selection_visual_for(
        lang: Language,
        current_present: bool,
        stale: bool,
    ) -> SelectionVisual {
        if !current_present {
            SelectionVisual {
                glyph: "✖",
                label: tr(lang, "status.selection.dead"),
                color: AMBER,
                dashed: true,
            }
        } else if stale {
            SelectionVisual {
                glyph: "◐",
                label: tr(lang, "status.selection.stale"),
                color: AMBER,
                dashed: true,
            }
        } else {
            SelectionVisual {
                glyph: "✓",
                label: tr(lang, "status.selection.live"),
                color: TEAL,
                dashed: false,
            }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn bridge_error_notice(status: &BridgeStatus) -> Option<String> {
        Self::bridge_error_notice_for(Language::En, status)
    }

    pub(crate) fn bridge_error_notice_for(lang: Language, status: &BridgeStatus) -> Option<String> {
        Self::bridge_error_notice_for_mode(lang, true, status)
    }

    pub(crate) fn bridge_error_notice_for_mode(
        lang: Language,
        dev_mode: bool,
        status: &BridgeStatus,
    ) -> Option<String> {
        if let Some(error) = &status.last_error {
            let retry = if error.retryable {
                tr(lang, "status.error.retryable")
            } else {
                tr(lang, "status.error.non_retryable")
            };
            return Some(tr_fmt(
                lang,
                "status.bridge.error",
                &[
                    error.code.name(),
                    &i18n::sanitize_display(&error.detail),
                    &retry,
                ],
            ));
        }
        if status.worker_stopped {
            return Some(tr(
                lang,
                if dev_mode {
                    "status.bridge.no_connection"
                } else {
                    "status.bridge.no_connection_game"
                },
            ));
        }
        if status.state == SimState::Error {
            return Some(tr(lang, "status.bridge.error_state"));
        }
        None
    }
}
