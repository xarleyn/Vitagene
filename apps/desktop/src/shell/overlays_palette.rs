#[allow(unused_imports)]
use crate::*;

fn palette_shortcut_label(lang: Language, shortcut: Option<&str>) -> String {
    match shortcut {
        Some("Inspector focus · Right") => tr(lang, "palette.shortcut.inspector_right"),
        Some("Inspector focus · Left") => tr(lang, "palette.shortcut.inspector_left"),
        Some("Timeline focus · Down") => tr(lang, "palette.shortcut.timeline_down"),
        Some("Timeline focus · Up") => tr(lang, "palette.shortcut.timeline_up"),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

impl DesktopRuntime {
    /// Full-screen modal backdrop. Clicking the dimmed area outside the card
    /// dismisses the modal via `on_dismiss`; clicks inside the card are
    /// shielded (propagation stops at the card boundary) so controls keep
    /// working and never accidentally close the dialog.
    pub(crate) fn modal_backdrop(
        &self,
        cx: &mut Context<Self>,
        content: Stateful<Div>,
        on_dismiss: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let lang = self.ui.language;
        let overlay_root = a11y_ui::a11y_focus_handle(
            cx,
            a11y_ui::OVERLAY_ROOT_KEY,
            a11y_ui::ControlKind::Container,
        );
        let backdrop = vitagene_ui_kit::ModalWindow::backdrop(
            "modal-backdrop",
            tr(lang, "a11y.region.overlay"),
            content,
            cx,
            cx.listener(move |this, _: &ClickEvent, _window, cx| {
                on_dismiss(this, cx);
            }),
        )
        .track_focus(&overlay_root);
        a11y_ui::with_a11y_extra(
            backdrop,
            a11y_ui::A11yExtra {
                modal: true,
                ..Default::default()
            },
        )
        .into_any_element()
    }

    pub(crate) fn command_palette_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let go_to_cell = self.ui.palette.mode == command_palette::PaletteMode::GoToCell;
        let entries = self.filtered_palette_entries();
        let count = entries.len();
        let selected = if count == 0 {
            0
        } else {
            self.ui.palette.selected.min(count - 1)
        };
        let query_line = if go_to_cell {
            format!(
                "{} {}",
                tr(lang, "palette.goto_cell_prompt"),
                self.ui.palette.query
            )
        } else if self.ui.palette.query.is_empty() {
            tr(lang, "palette.placeholder")
        } else {
            format!("> {}", self.ui.palette.query)
        };
        let rows = entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                let active = index == selected;
                let (glyph, status_color) = match entry.availability {
                    command_palette::PaletteAvailability::Available => ("▸", CYAN),
                    command_palette::PaletteAvailability::Unavailable(_) => ("◇", AMBER),
                    command_palette::PaletteAvailability::Reference(_) => ("≡", MUTED),
                };
                let action = entry.action;
                let executable = entry.is_executable();
                let row_tooltip = tooltips::palette_entry_tooltip(lang, &entry);
                let row_key = format!("palette-row-{index}");
                let row_handle =
                    a11y_ui::a11y_focus_handle(cx, row_key.clone(), a11y_ui::ControlKind::Row);
                let focus_for_click = row_handle.clone();
                let row_label = entry.label.clone();
                let row_detail = entry.detail.clone();
                let group_label = tr(lang, entry.group.label_key());
                let shortcut = palette_shortcut_label(lang, entry.shortcut);
                let row_tooltip = if shortcut.is_empty() {
                    format!("{row_tooltip} · {group_label}")
                } else {
                    format!("{row_tooltip} · {group_label} · {shortcut}")
                };
                let mut row = div()
                    .id(SharedString::from(row_key.clone()))
                    .debug_selector(move || {
                        if active {
                            "palette-selected".into()
                        } else {
                            format!("palette-row-{index}")
                        }
                    })
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .w_full()
                    .min_w(px(0.0))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if active { CYAN } else { LINE }))
                    .bg(rgb(if active { 0x0E2635 } else { 0x070E17 }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        window.focus(&focus_for_click, cx);
                        if executable && let Some(action) = action {
                            this.invoke_palette_action(action, cx);
                        } else {
                            this.ui.palette.selected = index;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .w_full()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(status_color))
                                            .child(glyph),
                                    )
                                    .child(
                                        div()
                                            .min_w(px(0.0))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_xs()
                                            .text_color(rgb(if executable { TEXT } else { MUTED }))
                                            .child(entry.label.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(relative(0.52))
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap_2()
                                    .pl_2()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .child(group_label),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .min_w(px(0.0))
                                            .text_xs()
                                            .text_color(rgb(CYAN))
                                            .child(shortcut),
                                    ),
                            ),
                    );
                if active {
                    let reason = entry.availability.reason_key().map(|key| tr(lang, key));
                    let has_visible_detail =
                        !row_detail.trim().is_empty() && row_detail.trim() != row_label.trim();
                    if has_visible_detail || reason.is_some() {
                        let detail = match reason {
                            Some(reason) if has_visible_detail => {
                                format!("{} · {reason}", row_detail)
                            }
                            Some(reason) => reason.to_string(),
                            None => row_detail,
                        };
                        row = row.child(
                            div()
                                .w_full()
                                .min_w(px(0.0))
                                .truncate()
                                .text_xs()
                                .text_color(rgb(if executable { MUTED } else { AMBER }))
                                .child(detail),
                        );
                    }
                }
                let row = a11y_ui::a11y_style_control(
                    row,
                    &row_handle,
                    &row_key,
                    gpui::Role::ListBoxOption,
                    row_label,
                )
                .aria_selected(active)
                .aria_description(row_tooltip.clone());
                let row = attach_tooltip(row, row_tooltip);
                if !executable {
                    a11y_ui::with_a11y_extra(
                        row,
                        a11y_ui::A11yExtra {
                            disabled: true,
                            ..Default::default()
                        },
                    )
                    .into_any_element()
                } else {
                    row.into_any_element()
                }
            })
            .collect::<Vec<_>>();
        let list = if go_to_cell {
            let mut column = div()
                .flex()
                .flex_col()
                .gap_1()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "palette.goto_cell_hint"));
            if let Some(notice) = &self.navigation.notice {
                column = column.child(
                    div()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(format!("⚠ {}", notice.text)),
                );
            }
            column.id("palette-prompt")
        } else if count == 0 {
            div()
                .id("palette-empty")
                .text_xs()
                .text_color(rgb(AMBER))
                .child(tr(lang, "palette.no_matches"))
        } else {
            div()
                .id("palette-results")
                .debug_selector(|| "palette-results".into())
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.palette_scroll)
                .flex()
                .flex_col()
                .gap_1()
                .children(rows)
        };
        let card = div()
            .id("palette-overlay")
            .debug_selector(|| "palette-overlay".into())
            .role(gpui::Role::Dialog)
            .aria_label(tr(lang, "palette.title"))
            .w(relative(0.72))
            .max_w(px(self.metrics().scaled(620.0)))
            .max_h(relative(0.92))
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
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
                            .child(if go_to_cell {
                                tr(lang, "palette.goto_cell_title")
                            } else {
                                tr(lang, "palette.title")
                            }),
                    )
                    .child(Self::compact_button(
                        "palette-close",
                        tr(lang, "common.close"),
                        false,
                        AMBER,
                        cx,
                        |this, _w, cx| this.close_overlay(cx),
                    )),
            )
            .child(attach_tooltip(
                div()
                    .id("palette-query")
                    .flex_none()
                    .min_w_0()
                    .truncate()
                    .aria_label(query_line.clone())
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(PANEL_ALT))
                    .border_1()
                    .border_color(rgb(LINE))
                    .text_xs()
                    .text_color(rgb(if self.ui.palette.query.is_empty() {
                        MUTED
                    } else {
                        TEXT
                    }))
                    .child(query_line.clone()),
                query_line,
            ))
            .child(list)
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "palette.hint")),
            );
        self.modal_backdrop(cx, card, |this, cx| this.close_overlay(cx))
    }
}
