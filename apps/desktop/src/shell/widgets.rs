#[allow(unused_imports)]
use crate::*;

impl VitageneDesktop {
    // ----------------------------------------------------------------------
    // Reusable UI pieces
    // ----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn pill_button(
        id: &'static str,
        label: impl Into<SharedString>,
        active: bool,
        accent: u32,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut VitageneDesktop, &mut Window, &mut Context<VitageneDesktop>) + 'static,
    ) -> Stateful<Div> {
        div()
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
                window.focus(&this.focus_handle, cx);
                on_click(this, window, cx);
            }))
            .child(label.into())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compact_button(
        id: &'static str,
        label: impl Into<SharedString>,
        active: bool,
        accent: u32,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut VitageneDesktop, &mut Window, &mut Context<VitageneDesktop>) + 'static,
    ) -> Stateful<Div> {
        div()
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
                window.focus(&this.focus_handle, cx);
                on_click(this, window, cx);
            }))
            .child(label.into())
    }

    pub(crate) fn metric_row(
        label: impl Into<SharedString>,
        value: impl Into<SharedString>,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .py(scaled_rem(BASE_METRIC_ROW_PADDING_Y_PX))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(label.into()),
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

    /// Energy row with explicit raw / `u` / `E` units (`1u = 256 raw`,
    /// `1E = 65536 raw`). The bar is the normalized `E` value for display only.
    pub(crate) fn energy_row(lang: Language, raw: i32) -> impl IntoElement {
        let e_value = raw as f32 / 65536.0;
        let u_value = raw as f32 / 256.0;
        let bar_fraction = e_value.clamp(0.0, 1.0);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .py(scaled_rem(BASE_METRIC_ROW_PADDING_Y_PX))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "inspector.energy")),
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
                            .child(format!("E {e_value:.4} · u {u_value:.2} · raw {raw}")),
                    ),
            )
            .child(
                div()
                    .h(scaled_rem(BASE_ENERGY_BAR_PX))
                    .w_full()
                    .rounded_full()
                    .bg(rgb(0x0E1F2C))
                    .child(
                        div()
                            .h(scaled_rem(BASE_ENERGY_BAR_PX))
                            .w(relative(bar_fraction.max(0.02)))
                            .rounded_full()
                            .bg(rgb(AMBER)),
                    ),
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

    /// Visual status cue duplicated by glyph, text and border style so state is
    /// never communicated by color alone (docs/06 §6.6, T17).
    pub(crate) fn state_visual(status: &BridgeStatus) -> StateVisual {
        let label = status.state_label();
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
    pub(crate) fn source_visual(status: &BridgeStatus) -> SourceVisual {
        if Self::is_synthetic_source(status) {
            SourceVisual {
                glyph: "◇",
                text: "SYNTHETIC DEMO · NOT SIM CORE".to_string(),
                color: AMBER,
                border: 0x4A3A1A,
                bg: 0x1A1408,
                dashed: true,
            }
        } else {
            SourceVisual {
                glyph: "◆",
                text: format!("{} · LIVE", status.source_label),
                color: TEAL,
                border: 0x1C4A3A,
                bg: 0x0A1A16,
                dashed: false,
            }
        }
    }

    pub(crate) fn selection_visual(current_present: bool, stale: bool) -> SelectionVisual {
        if !current_present {
            SelectionVisual {
                glyph: "✖",
                label: "DEAD / NOT IN CURRENT FRAME",
                color: AMBER,
                dashed: true,
            }
        } else if stale {
            SelectionVisual {
                glyph: "◐",
                label: "STALE SNAPSHOT · showing selection data",
                color: AMBER,
                dashed: true,
            }
        } else {
            SelectionVisual {
                glyph: "✓",
                label: "LIVE · current frame",
                color: TEAL,
                dashed: false,
            }
        }
    }

    pub(crate) fn bridge_error_notice(status: &BridgeStatus) -> Option<String> {
        if let Some(error) = &status.last_error {
            let retry = if error.retryable {
                "retryable"
            } else {
                "non-retryable"
            };
            return Some(format!(
                "⚠ ERROR · {} · {} · {retry}",
                error.code.name(),
                i18n::sanitize_display(&error.detail)
            ));
        }
        if status.worker_stopped {
            return Some(
                "⚠ NO CONNECTION · SimBridge worker stopped · last valid frame stays visible"
                    .to_string(),
            );
        }
        if status.state == SimState::Error {
            return Some(
                "⚠ ERROR · simulation entered error state · last valid frame stays visible"
                    .to_string(),
            );
        }
        None
    }
}
