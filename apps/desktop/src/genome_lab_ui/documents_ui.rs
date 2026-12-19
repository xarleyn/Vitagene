#[allow(unused_imports)]
use super::*;

use crate::genome_lab::{GenomeTemplateId, LabGuardKind, file_name_lossy};

fn sanitized_text(value: &str) -> String {
    crate::i18n::sanitize_display(value)
}

impl DesktopRuntime {
    fn lab_doc_button(
        id: SharedString,
        label: impl Into<SharedString>,
        tooltip: impl Into<SharedString>,
        active: bool,
        accent: u32,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut DesktopRuntime, &mut Window, &mut Context<DesktopRuntime>) + 'static,
    ) -> Stateful<Div> {
        let label: SharedString = label.into();
        let tooltip: SharedString = tooltip.into();
        let key = id.to_string();
        let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Button);
        let accessible = a11y_ui::accessible_label(label.as_ref());
        let focus_for_click = handle.clone();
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
        let button =
            a11y_ui::a11y_style_control(button, &handle, &key, gpui::Role::Button, accessible)
                .aria_toggled(a11y_ui::toggled(active));
        attach_tooltip(button, tooltip)
    }

    /// Shared document tab bar, file toolbar, templates picker, recent list and
    /// non-color status/notice line. Rendered by both the overlay and the
    /// detached Genome Editor window from the same runtime state.
    pub(crate) fn genome_lab_documents_bar(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let lang = self.ui.language;
        let active_id = self.genome_lab.active_tab_id();
        let tabs = self.genome_lab.tabs();
        let mut tab_buttons = Vec::new();
        for tab in tabs.iter() {
            let active = tab.id == active_id;
            let dirty = tab.is_dirty();
            let state_glyph = if dirty { "●" } else { "○" };
            let state_text = if dirty {
                tr(lang, "lab.doc.tab_dirty")
            } else {
                tr(lang, "lab.doc.tab_clean")
            };
            let label = format!(
                "{} {} {state_glyph} {state_text}",
                if active { "▸" } else { "·" },
                sanitized_text(&tab.title)
            );
            let tooltip = match tab.path.as_ref() {
                Some(path) => format!(
                    "{}\n{}: {}",
                    sanitized_text(&tab.title),
                    tr(lang, "lab.doc.path_label"),
                    sanitized_text(&path.to_string_lossy())
                ),
                None => sanitized_text(&tab.title),
            };
            let tab_id = tab.id;
            let tab_button = Self::lab_doc_button(
                SharedString::from(format!("lab-doc-tab-{}", tab_id.raw())),
                label,
                tooltip,
                active,
                CYAN,
                cx,
                move |this, _window, cx| {
                    this.genome_lab_switch_tab_id(tab_id, cx);
                },
            );
            let close_label = format!("✕ {}", tr(lang, "lab.doc.close_tab"));
            let close_button = Self::lab_doc_button(
                SharedString::from(format!("lab-doc-tab-close-{}", tab_id.raw())),
                "✕",
                close_label,
                false,
                AMBER,
                cx,
                move |this, _window, cx| {
                    this.genome_lab_request_close_tab(tab_id, cx);
                },
            );
            tab_buttons.push(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(tab_button)
                    .child(close_button),
            );
        }

        let active_tab = self.genome_lab.active_tab();
        let title_line = sanitized_text(&active_tab.title);
        let path_text = active_tab
            .path
            .as_ref()
            .map(|path| sanitized_text(&path.to_string_lossy()))
            .unwrap_or_else(|| tr(lang, "lab.doc.path_none"));
        let dirty = active_tab.is_dirty();
        let status_glyph = if dirty { "●" } else { "✓" };
        let status_text = if dirty {
            tr(lang, "lab.doc.status_unsaved")
        } else {
            tr(lang, "lab.doc.status_saved")
        };
        let dirty_count = self.genome_lab.dirty_tab_count();

        let toolbar = div()
            .id("lab-doc-toolbar")
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .w_full()
            .min_w(px(0.0))
            .overflow_x_scroll()
            .child(Self::lab_compact_button(
                "lab-doc-new",
                tr(lang, "lab.doc.new"),
                false,
                CYAN,
                cx,
                |this, _w, cx| this.genome_lab_new_empty_tab(cx),
            ))
            .child(Self::lab_compact_button(
                "lab-doc-open",
                tr(lang, "lab.doc.open"),
                false,
                CYAN,
                cx,
                |this, _w, cx| this.genome_lab_open_prompt(cx),
            ))
            .child(Self::lab_compact_button(
                "lab-doc-save",
                tr(lang, "lab.doc.save"),
                false,
                CYAN,
                cx,
                |this, _w, cx| this.genome_lab_file_save_action(cx),
            ))
            .child(Self::lab_compact_button(
                "lab-doc-save-as",
                tr(lang, "lab.doc.save_as"),
                false,
                CYAN,
                cx,
                |this, _w, cx| this.genome_lab_save_as_action(cx),
            ))
            .child(Self::lab_compact_button(
                "lab-doc-import-vgen",
                tr(lang, "lab.doc.import_vgen"),
                false,
                TEAL,
                cx,
                |this, _w, cx| this.genome_lab_import_vgen_prompt(cx),
            ))
            .child(Self::lab_compact_button(
                "lab-doc-export-vgen",
                tr(lang, "lab.doc.export_vgen"),
                false,
                TEAL,
                cx,
                |this, _w, cx| this.genome_lab_export_prompt(cx),
            ))
            .child(Self::lab_compact_button(
                "lab-doc-import-cell",
                tr(lang, "lab.doc.import_cell"),
                false,
                TEAL,
                cx,
                |this, _w, cx| this.genome_lab_import_selected_cell_action(cx),
            ))
            .child(Self::lab_compact_button(
                "lab-doc-templates",
                tr(lang, "lab.doc.templates"),
                self.lab_template_picker_open,
                CYAN,
                cx,
                |this, _w, cx| this.genome_lab_toggle_template_picker(cx),
            ));

        let mut bar = div()
            .id("lab-documents-bar")
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .py_1()
            .w_full()
            .min_w(px(0.0))
            .rounded_sm()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL_ALT))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(CYAN))
                            .child(tr(lang, "lab.doc.workspace_title")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(format!("{title_line} · {path_text}")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if dirty { AMBER } else { TEAL }))
                            .child(format!("{status_glyph} {status_text}")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(tab_buttons),
            )
            .child(toolbar);

        if self.lab_template_picker_open {
            let picker = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_sm()
                .border_1()
                .border_color(rgb(TEAL))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(TEAL))
                        .child(tr(lang, "lab.doc.picker.title")),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .children(GenomeTemplateId::ALL.into_iter().map(|template| {
                            let label = tr(lang, template.label_key());
                            let id = match template {
                                GenomeTemplateId::Minimal => "lab-template-minimal",
                                GenomeTemplateId::Phototroph => "lab-template-phototroph",
                            };
                            Self::lab_compact_button(
                                id,
                                format!("+ {label} · {}", template.suggested_file_name()),
                                false,
                                TEAL,
                                cx,
                                move |this, _w, cx| this.genome_lab_new_from_template(template, cx),
                            )
                        }))
                        .child(Self::lab_compact_button(
                            "lab-template-cancel",
                            tr(lang, "lab.doc.picker.cancel"),
                            false,
                            AMBER,
                            cx,
                            |this, _w, cx| this.genome_lab_toggle_template_picker(cx),
                        )),
                );
            bar = bar.child(picker);
        }

        if !self.ui.genome_editor_recent_files.is_empty() {
            let mut recent = div().flex().flex_wrap().items_center().gap_1().child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.doc.recent")),
            );
            for (index, path) in self
                .ui
                .genome_editor_recent_files
                .iter()
                .take(crate::genome_lab::MAX_RECENT_FILES)
                .enumerate()
            {
                let label = sanitized_text(&file_name_lossy(path));
                let tooltip = sanitized_text(&path.to_string_lossy());
                recent = recent.child(Self::lab_doc_button(
                    SharedString::from(format!("lab-recent-{index}")),
                    format!("↺ {label}"),
                    tooltip,
                    false,
                    CYAN,
                    cx,
                    move |this, _window, cx| this.genome_lab_open_recent(index, cx),
                ));
            }
            bar = bar.child(recent);
        }

        if let Some(notice) = &self.lab_notice {
            let is_error = notice.error.is_some();
            let glyph = if is_error { "⚠" } else { "✓" };
            let color = if is_error { AMBER } else { TEAL };
            let mut line = tr(lang, notice.message_key);
            if let Some(detail) = &notice.detail
                && !detail.is_empty()
            {
                line = format!("{line} · {}", sanitized_text(detail));
            }
            if let Some(error) = &notice.error {
                let error_label = tr(lang, error.label_key());
                let error_detail = sanitized_text(&error.detail());
                if error_detail.is_empty() {
                    line = format!("{line} · {error_label}");
                } else {
                    line = format!("{line} · {error_label}: {error_detail}");
                }
            }
            bar = bar.child(
                div()
                    .text_xs()
                    .text_color(rgb(color))
                    .child(format!("{glyph} {line}")),
            );
        }

        if dirty_count > 1 {
            bar = bar.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                "● {}: {dirty_count}",
                tr(lang, "lab.doc.status_unsaved")
            )));
        }

        bar
    }

    pub(crate) fn genome_lab_guard_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.ui.language;
        let title = tr(lang, "lab.doc.guard.title");
        let detail = tr(lang, "lab.doc.guard.unsaved");
        let tab_label = match self.lab_guard {
            Some(guard) => match guard.kind {
                LabGuardKind::CloseTab(id) => self
                    .genome_lab
                    .tab_by_id(id)
                    .map(|tab| sanitized_text(&tab.title))
                    .unwrap_or_else(|| "—".to_string()),
            },
            None => "—".to_string(),
        };
        let card = div()
            .id("lab-guard-card")
            .role(gpui::Role::Dialog)
            .aria_label(title.clone())
            .max_w(scaled_rem(560.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .rounded_md()
            .border_2()
            .border_color(rgb(AMBER))
            .bg(rgb(PANEL))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(AMBER))
                    .child(format!("⚠ {title}")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(format!("{tab_label} · {detail}")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(Self::lab_compact_button(
                        "lab-guard-cancel",
                        tr(lang, "lab.doc.guard.cancel"),
                        false,
                        CYAN,
                        cx,
                        |this, _w, cx| this.genome_lab_guard_cancel(cx),
                    ))
                    .child(Self::lab_compact_button(
                        "lab-guard-discard",
                        tr(lang, "lab.doc.guard.discard"),
                        true,
                        AMBER,
                        cx,
                        |this, _w, cx| this.genome_lab_guard_discard(cx),
                    ))
                    .child(Self::lab_compact_button(
                        "lab-guard-save",
                        tr(lang, "lab.doc.guard.save"),
                        false,
                        TEAL,
                        cx,
                        |this, _w, cx| this.genome_lab_guard_save(cx),
                    )),
            );
        self.modal_backdrop(cx, card, |this, cx| this.genome_lab_guard_cancel(cx))
    }
}
