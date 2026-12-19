#[allow(unused_imports)]
use super::*;

impl VitageneDesktop {
    // ------------------------------------------------------------------
    // Overlay rendering
    // ------------------------------------------------------------------

    pub(super) fn int_section(title: impl Into<SharedString>, focused: bool, color: u32) -> Div {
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
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(color))
                            .child(if focused { "▸" } else { "·" }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(color))
                            .child(title.into()),
                    ),
            )
    }
}
