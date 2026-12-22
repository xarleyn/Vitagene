#[allow(unused_imports)]
use crate::*;
use vitagene_ui_kit::{KeyValueRow, ProgressBar, StatusTone};

pub(crate) use vitagene_ui_kit::attach_tooltip;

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
            .min_w_0()
            .min_h(px(24.0))
            .overflow_hidden()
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
            .child(div().min_w_0().truncate().child(label));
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
        let tooltip = if has_hint && !hint.is_empty() {
            SharedString::from(format!("{label} · {hint}"))
        } else {
            label.clone()
        };
        let debug_key = key.clone();
        let button = div()
            .id(id)
            .debug_selector(move || debug_key.clone())
            .min_w_0()
            .min_h(px(24.0))
            .overflow_hidden()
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
            .child(div().min_w_0().truncate().child(label));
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
        attach_tooltip(button, tooltip)
    }

    pub(crate) fn metric_row(
        label: impl Into<SharedString>,
        value: impl Into<SharedString>,
    ) -> impl IntoElement {
        div()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .py(scaled_rem(BASE_METRIC_ROW_PADDING_Y_PX))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(KeyValueRow::new(label, value))
    }

    /// Only normalize against the capacity of the frame's own world.
    pub(crate) fn energy_fraction(raw: i32, capacity: Option<i64>) -> Option<f32> {
        capacity
            .filter(|&value| value > 0)
            .map(|value| (f64::from(raw) / value as f64).clamp(0.0, 1.0) as f32)
    }

    pub(crate) fn energy_row(
        lang: Language,
        raw: i32,
        capacity: Option<i64>,
        dev_mode: bool,
    ) -> impl IntoElement {
        const RAW_PER_E: f64 = 65_536.0;
        const RAW_PER_U: f64 = 256.0;
        let energy = f64::from(raw) / RAW_PER_E;
        let fraction = Self::energy_fraction(raw, capacity);
        let label = tr(lang, "inspector.energy");
        let value = match capacity.filter(|&value| value > 0) {
            Some(max_raw) => {
                let max = max_raw as f64 / RAW_PER_E;
                format!("{energy:.4} / {max} E")
            }
            None => format!("{energy:.4} E"),
        };
        let mut row = div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .w_full()
            .py(scaled_rem(BASE_METRIC_ROW_PADDING_Y_PX))
            .child(KeyValueRow::new(label.clone(), value.clone()));
        if let Some(fraction) = fraction {
            row = row.child(
                ProgressBar::new("inspector-energy-bar", fraction)
                    .aria_label(label)
                    .aria_value(format!("{value} · {:.1}%", f64::from(fraction) * 100.0))
                    .tone(StatusTone::Warning)
                    .w_full(),
            );
        }
        if dev_mode {
            row = row.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(format!("{:.2} u · raw {raw}", f64::from(raw) / RAW_PER_U)),
            );
        }
        row
    }

    pub(crate) fn overlay_chip() -> Div {
        div()
            // A readout can cover a cell. Never pick or zoom through it.
            .occlude()
            .cursor(CursorStyle::Arrow)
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
