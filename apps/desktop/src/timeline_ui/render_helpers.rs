#[allow(unused_imports)]
use super::*;

impl VitageneDesktop {
    // ------------------------------------------------------------------
    // Rendering helpers
    // ------------------------------------------------------------------
    pub(super) fn timeline_focus_border(&self, focus: TimelineFocus) -> u32 {
        if self.timeline.focus == focus {
            CYAN
        } else {
            LINE
        }
    }

    pub(super) fn timeline_state_line(&self, lang: Language, state: TimelineLoadState) -> Div {
        div().text_xs().text_color(rgb(MUTED)).child(format!(
            "{} {}",
            state.glyph(),
            tr(lang, state.label_key())
        ))
    }

    pub(super) fn timeline_error_box(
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

    pub(super) fn timeline_gap_box(notices: &[String]) -> Div {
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

    pub(crate) fn timeline_metadata_row(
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

    pub(super) fn timeline_chart_card(&self, lang: Language, chart: &AnalyticsChart) -> Div {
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
}
