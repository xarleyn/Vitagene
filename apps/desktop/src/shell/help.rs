#[allow(unused_imports)]
use crate::*;

impl DesktopRuntime {
    pub(crate) fn open_help(&mut self, cx: &mut Context<Self>) {
        self.viewport_controls_open = false;
        self.ui.help.clear();
        self.ui.open_overlay(Overlay::Help);
        cx.notify();
    }

    pub(crate) fn toggle_help(&mut self, cx: &mut Context<Self>) {
        self.viewport_controls_open = false;
        if self.ui.overlay == Overlay::Help {
            self.ui.close_overlay();
        } else {
            self.ui.help.clear();
            self.ui.open_overlay(Overlay::Help);
        }
        cx.notify();
    }

    /// Help → Genome Viewer jump: UI-only focus/expand, no bridge command.
    pub(crate) fn help_jump_to_genome_viewer(&mut self, cx: &mut Context<Self>) {
        self.ui.close_overlay();
        if self.ui.layout.is_collapsed(PanelId::Inspector) {
            self.ui.layout.set_collapsed(PanelId::Inspector, false);
        }
        self.ui
            .set_inspector_section_collapsed(InspectorSection::GenomeViewer, false);
        self.ui.focus.set(FocusRegion::Inspector);
        self.ui.inspector_section_focus = InspectorSection::GenomeViewer;
        self.poll_requested = true;
        self.sync_ui_session_file();
        cx.notify();
    }

    fn help_section_header(lang: Language, key: &str) -> Div {
        div()
            .text_xs()
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(CYAN))
            .child(tr(lang, key))
    }

    pub(crate) fn help_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let mut body = div().flex().flex_col().gap_3();

        // Keyboard/mouse shortcut reference.
        let shortcut_rows = help::HELP_SHORTCUTS
            .iter()
            .map(|shortcut| {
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
                            .text_color(rgb(CYAN))
                            .child(shortcut.keys),
                    )
                    .child(
                        div()
                            .min_w(px(0.0))
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .text_right()
                            .child(tr(lang, shortcut.description_key)),
                    )
            })
            .collect::<Vec<_>>();
        let shortcuts_section = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(Self::help_section_header(lang, "help.section.shortcuts"))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "help.section.mouse")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "viewport.controls_mouse")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "viewport.controls_keys")),
            )
            .child(div().flex().flex_col().children(shortcut_rows));

        // Units / Q16.16 explanation.
        let unit_keys = [
            "help.units.q16_16",
            "help.units.u",
            "help.units.e",
            "help.units.raw",
            "help.units.hz",
        ];
        let units_section = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(Self::help_section_header(lang, "help.section.units"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(unit_keys.into_iter().map(|key| {
                        div()
                            .text_xs()
                            .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                            .text_color(rgb(TEXT))
                            .child(tr(lang, key))
                    })),
            );

        // Unavailable / Intervention / Replay semantics with non-color glyphs.
        let semantics_section = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(Self::help_section_header(lang, "help.section.semantics"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(
                        help::HELP_SEMANTIC_ROWS
                            .iter()
                            .map(|(id, glyph, body_key)| {
                                div()
                                    .flex()
                                    .items_start()
                                    .gap_2()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(rgb(LINE))
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(AMBER))
                                            .child(*glyph),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .text_xs()
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(TEXT))
                                                    .child(tr(lang, help::semantic_title_key(id))),
                                            )
                                            .child(
                                                div()
                                                    .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                                                    .text_color(rgb(MUTED))
                                                    .child(tr(lang, body_key)),
                                            ),
                                    )
                            }),
                    ),
            );

        // ISA v1 table generated from OPCODE_DESCRIPTORS (45 rows).
        let descriptors = help::isa_descriptors();
        let column_header = div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(LINE))
            .text_xs()
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(MUTED))
            .child(div().w(px(86.0)).child(tr(lang, "help.isa.col.mnemonic")))
            .child(div().w(px(170.0)).child(tr(lang, "help.isa.col.operands")))
            .child(div().w(px(120.0)).child(tr(lang, "help.isa.col.encoding")))
            .child(div().w(px(76.0)).child(tr(lang, "help.isa.col.flags")))
            .child(div().w(px(116.0)).child(tr(lang, "help.isa.col.memory")))
            .child(div().w(px(116.0)).child(tr(lang, "help.isa.col.control")))
            .child(div().w(px(120.0)).child(tr(lang, "help.isa.col.category")))
            .child(div().flex_1().child(tr(lang, "help.isa.col.description")));
        let focused = self.ui.help.focused_index();
        let rows = descriptors
            .iter()
            .enumerate()
            .map(|(index, descriptor)| {
                let selected = focused == Some(index);
                let row_key = format!("help-opcode-{}", descriptor.mnemonic.to_ascii_lowercase());
                let row_handle =
                    a11y_ui::a11y_focus_handle(cx, row_key.clone(), a11y_ui::ControlKind::Row);
                let focus_for_click = row_handle.clone();
                let row_label = format!("{} · {}", descriptor.mnemonic, descriptor.operands);
                let row = div()
                    .id(SharedString::from(row_key.clone()))
                    .flex()
                    .items_start()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(rgb(if selected { CYAN } else { LINE }))
                    .bg(rgb(if selected { 0x0E2635 } else { PANEL_ALT }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        _window.focus(&focus_for_click, cx);
                        this.ui.help.select(index);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w(px(86.0))
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(if selected { CYAN } else { TEXT }))
                            .child(format!(
                                "{} {}",
                                if selected { "▸" } else { "·" },
                                descriptor.mnemonic
                            )),
                    )
                    .child(
                        div()
                            .w(px(170.0))
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(descriptor.operands),
                    )
                    .child(
                        div()
                            .w(px(120.0))
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(descriptor.encoding),
                    )
                    .child(
                        div()
                            .w(px(76.0))
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(tr(lang, help::flag_effect_key(descriptor.flags))),
                    )
                    .child(
                        div()
                            .w(px(116.0))
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(tr(lang, help::memory_access_key(descriptor.memory))),
                    )
                    .child(
                        div()
                            .w(px(116.0))
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(tr(lang, help::control_flow_key(descriptor.control_flow))),
                    )
                    .child(
                        div()
                            .w(px(120.0))
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, help::category_key(descriptor.category))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .line_height(scaled_rem(BASE_LINE_HEIGHT_XS_PX))
                            .text_color(rgb(TEXT))
                            .child(help::opcode_description(lang, descriptor)),
                    );
                let row = a11y_ui::a11y_style_control(
                    row,
                    &row_handle,
                    &row_key,
                    gpui::Role::Row,
                    row_label,
                )
                .aria_selected(selected);
                attach_tooltip(row, tooltips::opcode_tooltip(lang, index))
            })
            .collect::<Vec<_>>();
        let selected_detail = match focused {
            Some(index) => tooltips::focused_opcode_detail(lang, index),
            None => tr(lang, "help.isa.no_selection_hint"),
        };
        let isa_section = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(Self::help_section_header(lang, "help.section.isa"))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                        lang,
                        "help.isa.count",
                        &[&descriptors.len().to_string()],
                    ))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "help.isa.keyboard_hint")),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(LINE))
                    .child(column_header)
                    .children(rows),
            )
            .child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if focused.is_some() { CYAN } else { LINE }))
                    .bg(rgb(PANEL_ALT))
                    .text_xs()
                    .text_color(rgb(if focused.is_some() { TEXT } else { MUTED }))
                    .child(selected_detail),
            );

        let about_section = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(Self::help_section_header(lang, "help.section.about"))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(tr(lang, "help.about.gpui")),
            );

        body = body
            .child(shortcuts_section)
            .child(units_section)
            .child(semantics_section)
            .child(isa_section)
            .child(about_section);

        let card = div()
            .id("help-overlay")
            .role(gpui::Role::Dialog)
            .aria_label(tr(lang, "help.title"))
            .w(relative(0.94))
            .max_w(px(self.metrics().scaled(1480.0)))
            .max_h(px(self.metrics().scaled(940.0)))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .overflow_y_scroll()
            .rounded_md()
            .border_2()
            .border_color(rgb(CYAN))
            .bg(rgb(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(CYAN))
                                    .child(tr(lang, "help.title")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(tr(lang, "help.subtitle")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Self::compact_button_with_hint(
                                "help-open-genome-viewer",
                                tr(lang, "help.open_genome_viewer"),
                                tooltips::button_tooltip(lang, "help-open-genome-viewer"),
                                false,
                                CYAN,
                                cx,
                                |this, _w, cx| this.help_jump_to_genome_viewer(cx),
                            ))
                            .child(Self::compact_button_with_hint(
                                "help-close",
                                tr(lang, "common.close"),
                                tooltips::button_tooltip(lang, "help-close"),
                                false,
                                AMBER,
                                cx,
                                |this, _w, cx| this.close_overlay(cx),
                            )),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(help::help_keyboard_hint(lang)),
            )
            .child(body);
        self.modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/help_overlay_tests.rs"]
mod help_overlay_tests;
