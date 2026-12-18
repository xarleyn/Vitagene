//! Vitagene desktop shell on GPUI 0.3.
//!
//! Stage 0: static laboratory layout. The simulation core is not connected yet;
//! this binary validates the visual foundation and design tokens described in
//! `docs/06-interface-gpui.md`.

use gpui::{
    App, AppContext, Bounds, Context, FontWeight, IntoElement, QuitMode, Render, SharedString,
    Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;
use vitagene_core::Tick;

const BG: u32 = 0x05090f;
const PANEL: u32 = 0x060c14;
const PANEL_ALT: u32 = 0x070e17;
const LINE: u32 = 0x183042;
const CYAN: u32 = 0x4de8ff;
const TEAL: u32 = 0x2ae6b4;
const AMBER: u32 = 0xffc857;
const TEXT: u32 = 0xd7f3ff;
const MUTED: u32 = 0x6c8ca3;

struct VitageneDesktop {
    world_name: SharedString,
    seed: u64,
    tick: Tick,
}

impl VitageneDesktop {
    fn new() -> Self {
        Self {
            world_name: "WORLD_001".into(),
            seed: 42,
            tick: Tick::default(),
        }
    }

    fn top_bar(&self) -> impl IntoElement {
        div()
            .h(px(46.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px_4()
            .bg(rgb(PANEL_ALT))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child("VITAGENE"),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child("//"))
                    .child(div().text_sm().text_color(rgb(TEXT)).child(format!(
                        "{} · SEED {} · TICK {}",
                        self.world_name, self.seed, self.tick.0
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("ARTIFICIAL LIFE SANDBOX"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .border_1()
                            .border_color(rgb(0x4a3a1a))
                            .bg(rgb(0x1a1408))
                            .child(div().size(px(6.0)).rounded_full().bg(rgb(AMBER)))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(AMBER))
                                    .child("SIM OFFLINE · STAGE 0"),
                            ),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .border_1()
                            .border_color(rgb(LINE))
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("GPUI 0.3"),
                    ),
            )
    }

    fn rail_button(label: &'static str, active: bool) -> impl IntoElement {
        let (bg, border, fg) = if active {
            (rgb(0x0e2635), rgb(CYAN), rgb(CYAN))
        } else {
            (rgb(0x0b141f), rgb(LINE), rgb(MUTED))
        };

        div()
            .size(px(30.0))
            .flex()
            .justify_center()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_xs()
            .text_color(fg)
            .child(label)
    }

    fn left_rail(&self) -> impl IntoElement {
        div()
            .w(px(52.0))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .py_4()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(LINE))
            .child(Self::rail_button("W", true))
            .child(Self::rail_button("G", false))
            .child(Self::rail_button("L", false))
            .child(Self::rail_button("A", false))
            .child(Self::rail_button("S", false))
    }

    fn viewport(&self) -> impl IntoElement {
        div()
            .flex_1()
            .min_h(px(0.0))
            .relative()
            .overflow_hidden()
            .bg(rgb(0x03070d))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("WORLD VIEWPORT · BIOLUMINESCENT MICROSCOPE"),
            )
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(TEXT))
                    .child("LIFE IS EXECUTABLE."),
            )
            .child(
                div()
                    .max_w(px(560.0))
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(
                        "Ядро симуляции ещё не подключено. Этот экран — оболочка GPUI, \
                         на которую будет выведен первый живой мир.",
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .mt_4()
                    .child(div().size(px(10.0)).rounded_full().bg(rgb(TEAL)))
                    .child(div().size(px(16.0)).rounded_full().bg(rgb(CYAN)))
                    .child(div().size(px(7.0)).rounded_full().bg(rgb(0xff5cd6)))
                    .child(div().size(px(12.0)).rounded_full().bg(rgb(AMBER))),
            )
            .child(
                div()
                    .absolute()
                    .left(px(16.0))
                    .bottom(px(14.0))
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(LINE))
                    .bg(rgb(PANEL))
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("NEXT: STAGE 01 FOUNDATION → STAGE 03 GPUI LAB"),
            )
    }

    fn timeline(&self) -> impl IntoElement {
        let bars = [
            18.0_f32, 26.0, 22.0, 34.0, 30.0, 44.0, 38.0, 52.0, 46.0, 60.0, 54.0, 68.0,
        ];
        let mut chart = div().flex_1().flex().items_end().gap_2();
        for (index, height) in bars.into_iter().enumerate() {
            let color = if index + 1 == bars.len() {
                rgb(CYAN)
            } else {
                rgb(0x12384a)
            };
            chart = chart.child(div().flex_1().h(px(height)).rounded_md().bg(color));
        }

        div()
            .h(px(148.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .bg(rgb(PANEL))
            .border_t_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("POPULATION HISTORY · PLACEHOLDER"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(AMBER))
                            .child("NO TELEMETRY YET"),
                    ),
            )
            .child(chart)
    }

    fn center_column(&self) -> impl IntoElement {
        div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.viewport())
            .child(self.timeline())
    }

    fn metric(label: &'static str, value: &'static str) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .py_2()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(div().text_sm().text_color(rgb(MUTED)).child(label))
            .child(div().text_sm().text_color(rgb(TEXT)).child(value))
    }

    fn inspector(&self) -> impl IntoElement {
        div()
            .w(px(310.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap_4()
            .p_4()
            .overflow_hidden()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(rgb(CYAN)).child("INSPECTOR"))
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(TEXT))
                            .child("No selection"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("Выберите клетку или организм во вьюпорте."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(Self::metric("Energy", "—"))
                    .child(Self::metric("Health", "—"))
                    .child(Self::metric("Nutrition", "—"))
                    .child(Self::metric("Complexity", "—")),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .pt_2()
                    .child(div().text_xs().text_color(rgb(CYAN)).child("GENOME"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child("GeneVM not attached"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("Редактор и отладчик генома появятся после этапа 02."),
                    ),
            )
    }

    fn status_bar(&self) -> impl IntoElement {
        div()
            .h(px(26.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px_4()
            .bg(rgb(PANEL_ALT))
            .border_t_1()
            .border_color(rgb(LINE))
            .text_xs()
            .text_color(rgb(MUTED))
            .child(format!(
                "SYSTEM READY · SIM 0 Hz · TICK {} · CELLS 0",
                self.tick.0
            ))
            .child("STAGE 0 · DOCS + SCAFFOLD · HEADLESS FIRST")
    }
}

impl Render for VitageneDesktop {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .child(self.top_bar())
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .overflow_hidden()
                    .child(self.left_rail())
                    .child(self.center_column())
                    .child(self.inspector()),
            )
            .child(self.status_bar())
    }
}

fn main() {
    application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            let bounds = Bounds::centered(None, size(px(1320.0), px(820.0)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |_window, cx| cx.new(|_| VitageneDesktop::new()),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
