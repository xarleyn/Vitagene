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
            body = body.child(
                Self::lab_section(tr(lang, "lab.editor"), CYAN)
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(AMBER))
                            .child(tr(lang, "lab.no_draft")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tr(lang, "lab.load_hint")),
                    )
                    .child(Self::lab_compact_button(
                        "lab-reload",
                        tr(lang, "lab.reload_selected"),
                        true,
                        CYAN,
                        cx,
                        |this, _w, cx| {
                            this.try_load_selected_genome_into_lab();
                            cx.notify();
                        },
                    )),
            );
            if let Some(error) = self.genome_lab.last_error() {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(format!("⚠ {error}")),
                );
            }
            return body;
        }

        let dirty = self.genome_lab.is_dirty();
        let action_bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(Self::lab_compact_button(
                "lab-save",
                tr(lang, "lab.save_draft"),
                dirty,
                CYAN,
                cx,
                |this, _w, cx| this.genome_lab_save_draft(cx),
            ))
            .child(Self::lab_compact_button(
                "lab-validate",
                tr(lang, "lab.validate"),
                false,
                CYAN,
                cx,
                |this, _w, cx| this.genome_lab_validate_action(cx),
            ))
            .child(Self::lab_compact_button(
                "lab-revert",
                tr(lang, "lab.revert"),
                false,
                AMBER,
                cx,
                |this, _w, cx| {
                    this.genome_lab.revert_edit_buffer();
                    this.sync_lab_editor(cx);
                    cx.notify();
                },
            ))
            .child(Self::lab_compact_button(
                "lab-editor-find",
                tr(lang, "lab.find.action"),
                false,
                CYAN,
                cx,
                |this, _w, cx| this.lab_editor_open_find(false, cx),
            ))
            .child(Self::lab_compact_button(
                "lab-editor-format",
                tr(lang, "lab.editor.format_button"),
                false,
                CYAN,
                cx,
                |this, _w, cx| this.lab_editor_format_document(cx),
            ))
            .child(Self::lab_compact_button(
                "lab-editor-outline",
                tr(lang, "lab.outline.action"),
                self.lab_editor.outline_open,
                CYAN,
                cx,
                |this, _w, cx| this.lab_editor_toggle_outline(cx),
            ))
            .child(Self::lab_compact_button(
                "lab-reload",
                tr(lang, "lab.reload_selected"),
                false,
                CYAN,
                cx,
                |this, _w, cx| {
                    this.try_load_selected_genome_into_lab();
                    this.sync_lab_editor(cx);
                    cx.notify();
                },
            ));
        body = body.child(
            Self::lab_section(tr(lang, "lab.editor"), CYAN)
                .flex_none()
                .child(action_bar),
        );

        if let Some(key) = self.genome_lab.last_message_key() {
            let mut line = tr(lang, key);
            if let Some(error) = self.genome_lab.last_error() {
                line = format!("{line} · {error}");
            }
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(if self.genome_lab.last_error().is_some() {
                        AMBER
                    } else {
                        TEAL
                    }))
                    .child(line),
            );
        }
        if let Some(key) = self.lab_editor.notice_key {
            let mut line = tr(lang, key);
            if let Some(detail) = self.lab_editor.notice_detail.as_ref() {
                line = format!("{line} · {detail}");
            }
            let color = if key.contains(".format.") || key.ends_with(".failed") {
                AMBER
            } else {
                TEAL
            };
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(color))
                    .child(format!("◇ {line}")),
            );
        }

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

        // Source editor viewport + folding model status. The viewport frame
        // grows with the center pane (`flex_1`); the 420 px token is only the
        // minimal fallback height, not the normal fixed mode.
        let viewport = self.lab_editor.viewport.clone();
        let mut editor = Self::lab_section(tr(lang, "lab.editor"), CYAN)
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.editor_help")),
            )
            .child(
                div()
                    .id("lab-editor-viewport-frame")
                    .debug_selector(|| "lab-editor-viewport-frame".into())
                    .w_full()
                    .flex_1()
                    .min_h(px(LAB_EDITOR_VIEWPORT_HEIGHT_PX))
                    .min_w(px(0.0))
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(LINE))
                    .overflow_hidden()
                    .child(viewport),
            );
        if dirty {
            editor = editor.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("⚠ {}", tr(lang, "lab.editor_map_stale"))),
            );
        }
        let folded = self.lab_editor.folding.folded_count();
        if let Some(key) = self.lab_editor.fold_notice_key {
            editor = editor.child(div().text_xs().text_color(rgb(AMBER)).child(tr_fmt(
                lang,
                key,
                &[&folded.to_string()],
            )));
        }
        if folded > 0 {
            editor = editor.child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                lang,
                "lab.editor.fold_pending",
                &[&folded.to_string()],
            )));
        }
        body = body.child(editor);
        body
    }

    pub(super) fn lab_inspector_details(&self, lang: Language) -> Div {
        let draft_id = self
            .genome_lab
            .draft_id()
            .map(|id| id.to_string())
            .unwrap_or_else(|| "—".to_string());
        let revision = self
            .genome_lab
            .revision()
            .map(|rev| rev.to_string())
            .unwrap_or_else(|| "—".to_string());
        let (state_glyph, state_text, state_color, state_dashed) =
            match self.genome_lab.draft_state() {
                Some(vitagene_genome_lab::DraftState::Editing) => {
                    ("✎", tr(lang, "lab.state.editing"), AMBER, true)
                }
                Some(vitagene_genome_lab::DraftState::Valid) => {
                    ("✓", tr(lang, "lab.state.valid"), TEAL, false)
                }
                Some(vitagene_genome_lab::DraftState::Invalid) => {
                    ("⚠", tr(lang, "lab.state.invalid"), AMBER, true)
                }
                None => ("—", "—".to_string(), MUTED, false),
            };
        let state_badge = (
            format!("{state_glyph} {state_text}"),
            state_color,
            state_dashed,
        );
        let state_name = match self.genome_lab.draft_state() {
            Some(vitagene_genome_lab::DraftState::Editing) => tr(lang, "lab.state.editing"),
            Some(vitagene_genome_lab::DraftState::Valid) => tr(lang, "lab.state.valid"),
            Some(vitagene_genome_lab::DraftState::Invalid) => tr(lang, "lab.state.invalid"),
            None => "—".to_string(),
        };
        let source_line = match (self.genome_lab.base(), self.genome_lab.draft()) {
            (Some(base), Some(draft)) => tr_fmt(
                lang,
                "lab.source_line",
                &[
                    &base
                        .genome_ref
                        .as_ref()
                        .map(|genome| short_hex(&genome.digest.to_hex(), 16))
                        .unwrap_or_else(|| short_hex(&format!("{:02X?}", &base.digest[..4]), 16)),
                    &tr(lang, "lab.digest"),
                    &draft
                        .compile()
                        .map(|c| c.instruction_count())
                        .unwrap_or(0)
                        .to_string(),
                ],
            ),
            _ => tr(lang, "lab.load_hint"),
        };
        let mut section = Self::lab_section(tr(lang, "lab.workspace.details"), CYAN)
            .child(Self::metric_row(tr(lang, "lab.source"), source_line))
            .child(Self::metric_row(
                tr(lang, "lab.draft"),
                format!("{draft_id} · {revision}"),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Self::metric_row(
                        tr(lang, "lab.state"),
                        format!("{} {}", state_badge.0, state_name),
                    ))
                    .child(Self::lab_badge(state_badge.0, state_badge.1, state_badge.2)),
            );
        if let Some(view) = self.genome_lab.validation_view() {
            section = section.child(Self::metric_row(
                tr(lang, "lab.digest"),
                view.digest
                    .map(|digest| {
                        short_hex(
                            &digest
                                .iter()
                                .map(|b| format!("{b:02X}"))
                                .collect::<String>(),
                            24,
                        )
                    })
                    .unwrap_or_else(|| tr(lang, "lab.validation_not_run")),
            ));
        }
        let dirty = self.genome_lab.is_dirty();
        section.child(
            div()
                .text_xs()
                .text_color(rgb(if dirty { AMBER } else { TEAL }))
                .child(if dirty {
                    format!("⚠ {}", tr(lang, "lab.dirty"))
                } else {
                    format!("✓ {}", tr(lang, "lab.clean"))
                }),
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
