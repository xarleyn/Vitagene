#[allow(unused_imports)]
use super::*;

impl DesktopRuntime {
    pub(crate) fn genome_lab_editor_tab(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.reference_library(cx));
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

        // Header metrics and action bar.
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
        let mut header = div()
            .flex()
            .flex_col()
            .gap_1()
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
            header = header.child(Self::metric_row(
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
        header = header.child(
            div()
                .text_xs()
                .text_color(rgb(if dirty { AMBER } else { TEAL }))
                .child(if dirty {
                    format!("⚠ {}", tr(lang, "lab.dirty"))
                } else {
                    format!("✓ {}", tr(lang, "lab.clean"))
                }),
        );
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
                    cx.notify();
                },
            ))
            .child(Self::lab_compact_button(
                "lab-reload",
                tr(lang, "lab.reload_selected"),
                false,
                CYAN,
                cx,
                |this, _w, cx| {
                    this.try_load_selected_genome_into_lab();
                    cx.notify();
                },
            ));
        body = body.child(
            Self::lab_section(tr(lang, "lab.editor"), CYAN)
                .child(header)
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

        // Source buffer + line ↔ instruction mapping.
        let mut editor = Self::lab_section(tr(lang, "lab.editor"), CYAN).child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(tr(lang, "lab.editor_help")),
        );
        if dirty {
            editor = editor.child(
                div()
                    .text_xs()
                    .text_color(rgb(AMBER))
                    .child(format!("⚠ {}", tr(lang, "lab.editor_map_stale"))),
            );
        }
        let map = self.genome_lab.line_map();
        let active_line = self.genome_lab.cursor_line();
        let buffer_lines: Vec<&str> = self.genome_lab.edit_buffer().split('\n').collect();
        let rows = buffer_lines
            .iter()
            .enumerate()
            .take(MAX_LAB_EDITOR_LINES)
            .map(|(index, text)| {
                let number = index + 1;
                let mapped = if !dirty {
                    map.get(index).and_then(|line| line.instruction)
                } else {
                    None
                };
                let mapping_text = match mapped {
                    Some(instruction) => {
                        let mnemonic = instruction
                            .opcode
                            .map(|op| op.mnemonic().to_string())
                            .unwrap_or_else(|| tr(lang, "lab.raw_unknown"));
                        format!(
                            "G{}:PC{} · 0x{:08X} · {mnemonic}",
                            instruction.gene, instruction.pc, instruction.word,
                        )
                    }
                    None => tr(lang, "lab.no_instruction"),
                };
                let active = number == active_line;
                let color = if active { CYAN } else { TEXT };
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(color))
                    .child(format!(
                        "{} {:>4} │ {:<44} │ {}",
                        if active { "▸" } else { " " },
                        number,
                        text,
                        mapping_text
                    ))
            })
            .collect::<Vec<_>>();
        editor = editor.child(div().flex().flex_col().gap_1().children(rows));
        if buffer_lines.len() > MAX_LAB_EDITOR_LINES {
            editor = editor.child(div().text_xs().text_color(rgb(MUTED)).child(tr_fmt(
                lang,
                "lab.showing_lines",
                &[
                    &MAX_LAB_EDITOR_LINES.to_string(),
                    &buffer_lines.len().to_string(),
                ],
            )));
        }
        body = body.child(editor);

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
        body = body.child(validation);
        body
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
