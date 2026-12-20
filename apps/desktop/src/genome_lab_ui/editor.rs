#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    pub(crate) fn genome_lab_editor_tab(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .gap_2();
        if self.genome_lab.draft().is_none() {
            return body
                .items_center()
                .justify_center()
                .gap(px(16.0))
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(16.0))
                        .text_color(rgb(TEXT))
                        .child(tr(lang, "lab.chrome.start")),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_center()
                        .gap(px(8.0))
                        .child(Self::lab_doc_button(
                            "lab-start-open".into(),
                            tr(lang, "lab.chrome.open"),
                            tr(lang, "lab.doc.open"),
                            false,
                            cx,
                            |rt, _, cx| rt.genome_lab_open_prompt(cx),
                        ))
                        .child(Self::lab_doc_button(
                            "lab-start-templates".into(),
                            tr(lang, "lab.chrome.template"),
                            tr(lang, "lab.doc.templates"),
                            false,
                            cx,
                            |rt, _, cx| {
                                rt.lab_popup = LabPopup::Templates(0);
                                cx.notify();
                            },
                        ))
                        .child(Self::lab_doc_button(
                            "lab-reload".into(),
                            tr(lang, "lab.chrome.selected"),
                            tr(lang, "lab.reload_selected"),
                            false,
                            cx,
                            |rt, _, cx| rt.genome_lab_import_selected_cell_action(cx),
                        )),
                );
        }

        let action_bar = div()
            .id("lab-editor-actions")
            .debug_selector(|| "lab-editor-actions".into())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.0))
            .min_w(px(0.0))
            .overflow_x_scroll()
            .child(Self::lab_doc_button(
                "lab-save".into(),
                tr(lang, "lab.chrome.draft"),
                tr(lang, "lab.chrome.draft"),
                self.genome_lab.is_dirty(),
                cx,
                |rt, _, cx| rt.genome_lab_save_draft(cx),
            ))
            .child(Self::lab_doc_button(
                "lab-validate".into(),
                tr(lang, "lab.chrome.validate"),
                tr(lang, "lab.validate"),
                false,
                cx,
                |rt, _, cx| rt.genome_lab_validate_action(cx),
            ))
            .child(Self::lab_doc_button(
                "lab-revert".into(),
                tr(lang, "lab.chrome.revert"),
                tr(lang, "lab.revert"),
                false,
                cx,
                |rt, _, cx| {
                    rt.genome_lab.revert_edit_buffer();
                    rt.sync_lab_editor(cx);
                    cx.notify();
                },
            ))
            .child(Self::lab_doc_button(
                "lab-editor-find".into(),
                tr(lang, "lab.chrome.find"),
                tr(lang, "lab.find.action"),
                false,
                cx,
                |rt, _, cx| rt.lab_editor_open_find(false, cx),
            ))
            .child(Self::lab_doc_button(
                "lab-editor-format".into(),
                tr(lang, "lab.chrome.format"),
                tr(lang, "lab.editor.format_button"),
                false,
                cx,
                |rt, _, cx| rt.lab_editor_format_document(cx),
            ))
            .child(Self::lab_doc_button(
                "lab-editor-outline".into(),
                tr(lang, "lab.chrome.outline"),
                tr(lang, "lab.outline.action"),
                self.lab_editor.outline_open,
                cx,
                |rt, _, cx| rt.lab_editor_toggle_outline(cx),
            ));
        body = body.child(action_bar);

        // Find / Replace bar.
        if self.lab_editor.find_open {
            let replace_mode = self.lab_editor.find.replace_mode();
            let mut bar = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lab.find.title")),
                )
                .child(self.lab_editor.find_query_input.clone());
            if replace_mode {
                bar = bar.child(self.lab_editor.find_replace_input.clone());
            }
            bar = bar
                .child(Self::lab_compact_button(
                    "lab-find-prev",
                    tr(lang, "lab.find.previous"),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| this.lab_editor_find_step(false, cx),
                ))
                .child(Self::lab_compact_button(
                    "lab-find-next",
                    tr(lang, "lab.find.next"),
                    false,
                    CYAN,
                    cx,
                    |this, _w, cx| this.lab_editor_find_step(true, cx),
                ));
            if replace_mode {
                bar = bar
                    .child(Self::lab_compact_button(
                        "lab-replace-one",
                        tr(lang, "lab.find.replace"),
                        false,
                        CYAN,
                        cx,
                        |this, _w, cx| this.lab_editor_replace_current(cx),
                    ))
                    .child(Self::lab_compact_button(
                        "lab-replace-all",
                        tr(lang, "lab.find.replace_all"),
                        false,
                        CYAN,
                        cx,
                        |this, _w, cx| this.lab_editor_replace_all(cx),
                    ));
            }
            bar = bar
                .child(Self::lab_compact_button(
                    "lab-find-close",
                    tr(lang, "lab.find.close"),
                    false,
                    AMBER,
                    cx,
                    |this, _w, cx| this.lab_editor_close_find(cx),
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(self.lab_editor.find.status_text(editor_language(lang))),
                );
            body = body.child(Self::lab_section(tr(lang, "lab.find.title"), CYAN).child(bar));
        }

        // Go-to-line bar.
        if self.lab_editor.goto_open {
            let mut bar = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(tr(lang, "lab.editor.goto_title")),
                )
                .child(self.lab_editor.goto_input.clone())
                .child(Self::lab_compact_button(
                    "lab-goto-cancel",
                    tr(lang, "lab.find.close"),
                    false,
                    AMBER,
                    cx,
                    |this, _w, cx| this.lab_editor_close_goto(cx),
                ));
            if let Some(key) = self.lab_editor.goto_error {
                bar = bar.child(div().text_xs().text_color(rgb(AMBER)).child(tr(lang, key)));
            }
            body =
                body.child(Self::lab_section(tr(lang, "lab.editor.goto_title"), CYAN).child(bar));
        }

        body.child(
            div()
                .id("lab-editor-viewport-frame")
                .debug_selector(|| "lab-editor-viewport-frame".into())
                .aria_description(tr(lang, "lab.chrome.edit_help"))
                .w_full()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .overflow_hidden()
                .child(self.lab_editor.viewport.clone()),
        )
    }

    pub(super) fn lab_inspector_details(&self, lang: Language) -> Div {
        let tab = self.genome_lab.active_tab();
        let source = tab
            .path
            .as_ref()
            .map(|path| crate::i18n::sanitize_display(&path.to_string_lossy()))
            .unwrap_or_else(|| crate::i18n::sanitize_display(&tab.title));
        let draft_id = self
            .genome_lab
            .draft_id()
            .map(|id| id.to_string())
            .unwrap_or_else(|| "—".to_owned());
        let revision = self
            .genome_lab
            .revision()
            .map(|rev| rev.to_string())
            .unwrap_or_else(|| "—".to_owned());
        Self::lab_section(tr(lang, "lab.workspace.details"), CYAN)
            .child(Self::metric_row(tr(lang, "lab.source"), source))
            .child(Self::metric_row(tr(lang, "lab.draft"), draft_id))
            .child(Self::metric_row(tr(lang, "lab.revision"), revision))
            .when_some(
                self.genome_lab
                    .compiled()
                    .filter(|_| !self.genome_lab.is_dirty()),
                |panel, genome| {
                    let digest = genome
                        .digest
                        .iter()
                        .map(|byte| format!("{byte:02X}"))
                        .collect::<String>();
                    panel.child(
                        div()
                            .font_family(vitagene_ui_kit::theme::system_mono_family())
                            .text_size(px(11.0))
                            .child(format!("{} · {digest}", tr(lang, "lab.digest"))),
                    )
                },
            )
    }

    pub(super) fn lab_editor_outline_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.lab_editor.outline_open {
            return None;
        }
        let lang = self.ui.language;
        let rows = self.lab_editor.outline.visible_rows();
        let selected_row = self.lab_editor.outline.selected_row_index();
        let symbols = self.lab_editor.outline.outline().symbols();
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_1()
            .track_focus(&self.lab_editor.outline_focus)
            .on_key_down(cx.listener(|this, event, _w, cx| {
                this.lab_editor_outline_key(event, cx);
            }));
        if rows.is_empty() {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.outline.empty")),
            );
        } else {
            for (row_index, row) in rows.iter().take(MAX_LAB_OUTLINE_ROWS).enumerate() {
                let Some(symbol) = symbols.get(row.symbol_index) else {
                    continue;
                };
                let kind_key = match symbol.kind.as_str() {
                    "gene" => "lab.outline.kind.gene",
                    "label" => "lab.outline.kind.label",
                    "directive" => "lab.outline.kind.directive",
                    _ => "lab.outline.kind.word",
                };
                let selected = selected_row == Some(row_index);
                let kind_label = tr(lang, kind_key);
                let label = format!(
                    "{} {kind_label} · {}:{}",
                    if selected { "›" } else { "·" },
                    symbol.name,
                    symbol.line,
                );
                let key = format!("lab-outline-row-{row_index}");
                let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Row);
                let focus_for_click = handle.clone();
                let accessible = a11y_ui::accessible_label(&label);
                let row = div()
                    .id(("lab-outline-row", row_index))
                    .px_1()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(if selected { 0x0E2635 } else { PANEL_ALT }))
                    .text_xs()
                    .text_color(rgb(if selected { CYAN } else { TEXT }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        window.focus(&focus_for_click, cx);
                        this.lab_editor_navigate_outline_row(row_index, cx);
                    }))
                    .child(label);
                let row = a11y_ui::a11y_style_control(
                    row,
                    &handle,
                    &key,
                    gpui::Role::ListBoxOption,
                    accessible,
                )
                .aria_selected(selected);
                panel = panel.child(row);
            }
        }
        Some(Self::lab_section(tr(lang, "lab.outline.title"), CYAN).child(panel))
    }

    pub(super) fn lab_editor_problems_panel(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let counts = self.lab_editor.problems.counts();
        let visible_problems: Vec<_> = self
            .lab_editor
            .problems
            .visible_entries()
            .iter()
            .take(MAX_LAB_PROBLEM_ROWS)
            .cloned()
            .collect();
        let selected_problem = self.lab_editor.problems.selected_index();
        let picker_open = self.lab_editor.problems.picker().is_open();
        let picker_fixes: Vec<_> = self.lab_editor.problems.picker().fixes().to_vec();
        let picker_selected = self.lab_editor.problems.picker().selected_index();
        let mut problems = div()
            .flex()
            .flex_col()
            .gap_1()
            .track_focus(&self.lab_editor.problems_focus)
            .on_key_down(cx.listener(|this, event, _w, cx| {
                this.lab_editor_problems_key(event, cx);
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(format!(
                        "✕ {}  ⚠ {}  ✎ {}",
                        counts.errors, counts.warnings, counts.informational
                    ))
                    .child(div().text_color(rgb(MUTED)).child(tr_fmt(
                        lang,
                        "lab.problems.category_counts",
                        &[&counts.structural.to_string(), &counts.runtime.to_string()],
                    ))),
            );
        if self.lab_editor.diagnostics.is_pending() {
            problems = problems.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(tr(lang, "lab.problems.pending")),
            );
        }
        if picker_open && !picker_fixes.is_empty() {
            let mut picker_box = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(CYAN))
                .bg(rgb(PANEL_ALT))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(CYAN))
                        .child(tr(lang, "lab.problems.quick_fixes")),
                );
            for (fix_index, fix) in picker_fixes.iter().enumerate() {
                let marker = if fix_index == picker_selected {
                    "›"
                } else {
                    "·"
                };
                let review = if fix.safety == vitagene_genome_editor::QuickFixSafety::Safe {
                    String::new()
                } else {
                    format!(" [{}]", tr(lang, "lab.problems.review"))
                };
                let label = format!("{marker} {}{review}", fix.title);
                let key = format!("lab-quick-fix-{fix_index}");
                let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Row);
                let focus_for_click = handle.clone();
                let accessible = a11y_ui::accessible_label(&label);
                let row = div()
                    .id(("lab-quick-fix", fix_index))
                    .px_1()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        window.focus(&focus_for_click, cx);
                        this.lab_editor_apply_quick_fix_index(fix_index, cx);
                    }))
                    .child(label);
                let row = a11y_ui::a11y_style_control(
                    row,
                    &handle,
                    &key,
                    gpui::Role::ListBoxOption,
                    accessible,
                )
                .aria_selected(fix_index == picker_selected);
                picker_box = picker_box.child(row);
            }
            problems = problems.child(picker_box);
        }
        if visible_problems.is_empty() {
            let empty_key = if self.lab_editor.problems.entries().is_empty() {
                "lab.problems.empty"
            } else {
                "lab.problems.no_matches"
            };
            problems = problems.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, empty_key)),
            );
        } else {
            for (row_index, entry) in visible_problems.iter().enumerate() {
                let selected = selected_problem == Some(row_index);
                let severity_label = match entry.severity {
                    vitagene_genome_editor::DiagnosticSeverity::Error => {
                        tr(lang, "lab.problems.severity.error")
                    }
                    vitagene_genome_editor::DiagnosticSeverity::Warning => {
                        tr(lang, "lab.problems.severity.warning")
                    }
                    vitagene_genome_editor::DiagnosticSeverity::Info => {
                        tr(lang, "lab.problems.severity.info")
                    }
                };
                let category_label = match entry.category.as_str() {
                    "structural" => tr(lang, "lab.problems.category.structural"),
                    "runtime" => tr(lang, "lab.problems.category.runtime"),
                    _ => tr(lang, "lab.problems.category.info"),
                };
                let quick_fix = if entry.quick_fix_available {
                    format!(" ✎ {}", tr(lang, "lab.problems.quick_fix_available"))
                } else {
                    String::new()
                };
                let code = entry
                    .code
                    .map_or_else(String::new, |code| format!(" [{code}]"));
                let label = format!(
                    "{} {} {} · {}:{} · {} {}{code}{quick_fix}",
                    if selected { "›" } else { "·" },
                    entry.glyph,
                    severity_label,
                    entry.line,
                    entry.column,
                    category_label,
                    entry.message,
                );
                let color = match entry.severity {
                    vitagene_genome_editor::DiagnosticSeverity::Error => AMBER,
                    vitagene_genome_editor::DiagnosticSeverity::Warning => AMBER,
                    vitagene_genome_editor::DiagnosticSeverity::Info => CYAN,
                };
                let key = format!("lab-problem-row-{row_index}");
                let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Row);
                let focus_for_click = handle.clone();
                let accessible = a11y_ui::accessible_label(&label);
                let row = div()
                    .id(("lab-problem-row", row_index))
                    .px_1()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(if selected { 0x0E2635 } else { PANEL_ALT }))
                    .text_xs()
                    .text_color(rgb(color))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        window.focus(&focus_for_click, cx);
                        this.lab_editor_click_problem(row_index, cx);
                    }))
                    .child(label);
                let row = a11y_ui::a11y_style_control(
                    row,
                    &handle,
                    &key,
                    gpui::Role::ListBoxOption,
                    accessible,
                )
                .aria_selected(selected);
                problems = problems.child(row);
            }
        }
        if let Some(entry) = self.lab_editor.problems.selected_entry()
            && entry.quick_fix_available
            && !picker_open
        {
            problems = problems.child(Self::lab_compact_button(
                "lab-problems-quick-fix",
                tr(lang, "lab.problems.open_quick_fixes"),
                false,
                CYAN,
                cx,
                |this, _w, cx| this.lab_editor_open_quick_fix_picker(cx),
            ));
        }
        Self::lab_section(tr(lang, "lab.problems.title"), CYAN).child(problems)
    }

    pub(super) fn lab_validation_panel(&self, _cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        // Validation report (structural errors/warnings separated from runtime faults).
        let mut validation = Self::lab_section(tr(lang, "lab.validation"), CYAN);
        if let Some(error) = self.genome_lab.validation_error() {
            validation = validation.child(div().text_xs().text_color(rgb(AMBER)).child(tr_fmt(
                lang,
                "lab.validation_error",
                &[error],
            )));
        }
        if let Some(view) = self.genome_lab.validation_view() {
            validation = validation.child(self.validation_section_body(&view));
        } else {
            validation = validation.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.validation_not_run")),
            );
        }
        let faults = self.genome_lab.sandbox_faults();
        let fault_count = self
            .genome_lab
            .sandbox_state()
            .last_snapshot
            .as_ref()
            .map(|snapshot| snapshot.state.faults)
            .unwrap_or(0);
        validation = validation.child(
            div()
                .text_xs()
                .text_color(rgb(if faults.is_empty() && fault_count == 0 {
                    MUTED
                } else {
                    AMBER
                }))
                .child(tr_fmt(
                    lang,
                    "lab.runtime_faults",
                    &[&faults.len().max(fault_count as usize).to_string()],
                )),
        );
        validation = validation.child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "lab.runtime_faults_note")),
        );
        if faults.is_empty() {
            validation = validation.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.no_runtime_faults")),
            );
        } else {
            let rows = faults
                .iter()
                .take(MAX_LAB_DIFF_ROWS)
                .map(|fault| {
                    div()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(fault_line(lang, fault))
                })
                .collect::<Vec<_>>();
            validation = validation.child(div().flex().flex_col().gap_1().children(rows));
        }
        validation
    }

    pub(super) fn validation_section_body(&self, view: &ValidationView) -> Div {
        let lang = self.ui.language;
        let (glyph, label, color) = if view.valid {
            ("✓", tr(lang, "lab.validation_valid"), TEAL)
        } else {
            ("⚠", tr(lang, "lab.validation_invalid"), AMBER)
        };
        let mut section = div().flex().flex_col().gap_1().child(Self::lab_badge(
            format!("{glyph} {label}"),
            color,
            !view.valid,
        ));
        if let Some(stats) = &view.stats {
            section = section.child(div().text_xs().text_color(rgb(MUTED)).child(stats.clone()));
        }
        section = section.child(
            div()
                .text_xs()
                .text_color(rgb(if view.errors.is_empty() { MUTED } else { AMBER }))
                .child(tr_fmt(
                    lang,
                    "lab.structural_errors",
                    &[&view.errors.len().to_string()],
                )),
        );
        if view.errors.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.no_structural_errors")),
            );
        } else {
            for error in &view.errors {
                section = section.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                    "⚠ [{} · {}] {}",
                    error.category,
                    error.position_label(),
                    error.message
                )));
            }
        }
        section = section.child(
            div()
                .text_xs()
                .text_color(rgb(if view.warnings.is_empty() {
                    MUTED
                } else {
                    AMBER
                }))
                .child(tr_fmt(
                    lang,
                    "lab.runtime_warnings",
                    &[&view.warnings.len().to_string()],
                )),
        );
        if view.warnings.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.no_warnings")),
            );
        } else {
            for warning in &view.warnings {
                section = section.child(div().text_xs().text_color(rgb(AMBER)).child(format!(
                    "◇ [{} · {}] {}",
                    warning.category,
                    warning.position_label(),
                    warning.message
                )));
            }
        }
        section
    }
}
