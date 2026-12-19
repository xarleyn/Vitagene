//! Genome Lab left navigation (VIT-175): vertical GENES outline with
//! PRIORITY/COST metadata and a filterable ISA opcode palette with
//! insert-at-cursor. Models are headless and deterministic; the GPUI rows use
//! the existing a11y focus registry, Theme v0 tokens and the single editor
//! undo/document path. Nothing here touches the world, RNG or `state_hash`.

#[allow(unused_imports)]
use super::*;

use vitagene_genome::{InstructionDescriptor, Opcode, opcode_descriptors};
use vitagene_genome_editor::opcode_instruction_template;

/// Maximum rendered opcode rows in the left palette before scrolling.
pub(crate) const MAX_LAB_OPCODE_ROWS: usize = 45;

/// Headless filter/selection model for the ISA opcode palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpcodePaletteModel {
    query: String,
    selected: usize,
}

impl Default for OpcodePaletteModel {
    fn default() -> Self {
        Self {
            query: String::new(),
            selected: 0,
        }
    }
}

impl OpcodePaletteModel {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn query(&self) -> &str {
        &self.query
    }

    /// Replace the search/filter query and reset selection to the first match.
    pub(crate) fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
        self.query.truncate(MAX_LAB_INPUT_CHARS);
        self.selected = 0;
    }

    pub(crate) fn clear(&mut self) {
        self.query.clear();
        self.selected = 0;
    }

    /// Descriptors matching the query in numeric opcode order. Matching is
    /// case-insensitive over number, mnemonic, operands, description and both
    /// EN/RU category labels; every whitespace-separated term must match.
    pub(crate) fn filtered_descriptors(
        &self,
        lang: Language,
    ) -> Vec<&'static InstructionDescriptor> {
        let terms: Vec<String> = self
            .query
            .split_whitespace()
            .map(|term| term.to_lowercase())
            .collect();
        opcode_descriptors()
            .iter()
            .filter(|descriptor| {
                if terms.is_empty() {
                    return true;
                }
                let haystack = opcode_search_haystack(lang, descriptor);
                terms.iter().all(|term| haystack.contains(term))
            })
            .collect()
    }

    pub(crate) fn selected_index(&self) -> usize {
        self.selected
    }

    pub(crate) fn selected_descriptor(
        &self,
        lang: Language,
    ) -> Option<&'static InstructionDescriptor> {
        let descriptors = self.filtered_descriptors(lang);
        let index = self.selected.min(descriptors.len().saturating_sub(1));
        descriptors.get(index).copied()
    }

    pub(crate) fn select_index(&mut self, index: usize, lang: Language) {
        let len = self.filtered_descriptors(lang).len();
        self.selected = index.min(len.saturating_sub(1));
    }

    pub(crate) fn move_selection(&mut self, delta: isize, lang: Language) {
        let len = self.filtered_descriptors(lang).len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        let current = self.selected.min(len - 1) as isize;
        self.selected = (current + delta).clamp(0, len as isize - 1) as usize;
    }
}

/// Localized category label for one descriptor.
pub(crate) fn opcode_category_label(lang: Language, descriptor: &InstructionDescriptor) -> String {
    tr(lang, crate::help::category_key(descriptor.category))
}

/// Searchable text for one descriptor (number, mnemonic, operands,
/// description and EN/RU category labels).
fn opcode_search_haystack(lang: Language, descriptor: &InstructionDescriptor) -> String {
    let key = crate::help::category_key(descriptor.category);
    format!(
        "{:02} {} {} {} {} {} {}",
        descriptor.opcode.as_u8(),
        descriptor.mnemonic,
        descriptor.operands,
        descriptor.description,
        descriptor.encoding,
        tr(Language::En, key),
        tr(lang, key),
    )
    .to_lowercase()
}

/// Localized hover/focus tooltip with operands, encoding, category and
/// description (mnemonics/operand schema/encoding remain technical tokens).
pub(crate) fn opcode_tooltip(lang: Language, descriptor: &InstructionDescriptor) -> String {
    let category = opcode_category_label(lang, descriptor);
    let operands_key = tr(lang, "lab.opcodes.operands");
    let encoding_key = tr(lang, "lab.opcodes.encoding");
    let category_key = tr(lang, "lab.opcodes.category");
    let description = crate::help::opcode_description(lang, descriptor);
    format!(
        "{}: {}\n{}: {}\n{}: {}\n{}: {}\n{}",
        operands_key,
        descriptor.operands,
        encoding_key,
        descriptor.encoding,
        category_key,
        category,
        tr(lang, "lab.opcodes.insert_hint"),
        descriptor.mnemonic,
        description,
    )
}

impl LabEditorState {
    /// Refresh the dedicated gene outline model (query filter preserved) and
    /// normalize the selected gene symbol to the first visible entry.
    pub(crate) fn refresh_gene_outline(&mut self, source: &str) {
        self.gene_outline.refresh(source);
        self.normalize_gene_selection();
    }

    pub(crate) fn normalize_gene_selection(&mut self) {
        let entries = self.gene_outline.visible_gene_entries();
        if self.selected_gene_symbol.is_none_or(|symbol_index| {
            !entries
                .iter()
                .any(|entry| entry.symbol_index == symbol_index)
        }) {
            self.selected_gene_symbol = entries.first().map(|entry| entry.symbol_index);
        }
    }

    pub(crate) fn set_gene_filter_query(&mut self, query: impl Into<String>) {
        self.gene_outline.set_query(query);
        self.normalize_gene_selection();
    }
}

impl DesktopRuntime {
    /// Gene index executed by the most recent honest sandbox step/trace event,
    /// or `None` when no current sandbox result exists. Never invents a live
    /// highlight from the world or a stale sandbox result.
    pub(crate) fn lab_sandbox_active_gene(&self) -> Option<u16> {
        if !self.genome_lab.sandbox_is_current() {
            return None;
        }
        let sandbox = self.genome_lab.sandbox_state();
        if let Some(step) = &sandbox.last_step {
            return step.outcome.executed.then_some(step.outcome.gene);
        }
        sandbox
            .last_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.trace.last())
            .map(|event| event.gene)
    }

    pub(crate) fn lab_editor_can_insert_opcode(&self) -> bool {
        self.genome_lab.draft().is_some()
            && !self.genome_lab.apply_state().open
            && !self.genome_lab_apply_busy()
    }

    pub(crate) fn lab_editor_select_gene_symbol(
        &mut self,
        symbol_index: usize,
        cx: &mut Context<Self>,
    ) {
        self.lab_editor.selected_gene_symbol = Some(symbol_index);
        cx.notify();
    }

    pub(crate) fn lab_editor_navigate_gene_symbol(
        &mut self,
        symbol_index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.lab_editor.gene_outline.select_symbol(symbol_index) else {
            return;
        };
        self.lab_editor.selected_gene_symbol = Some(symbol_index);
        self.set_lab_selection(target.selection, Some(target.line_index), cx);
        self.lab_editor.pending_focus = Some(LabFocusTarget::Editor);
        cx.notify();
    }

    pub(crate) fn lab_editor_genes_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let entries = self.lab_editor.gene_outline.visible_gene_entries();
        match key {
            "up" | "down" => {
                if entries.is_empty() {
                    return;
                }
                let current = self
                    .lab_editor
                    .selected_gene_symbol
                    .and_then(|selected| {
                        entries
                            .iter()
                            .position(|entry| entry.symbol_index == selected)
                    })
                    .unwrap_or(0) as isize;
                let delta = if key == "up" { -1 } else { 1 };
                let next = (current + delta).clamp(0, entries.len() as isize - 1) as usize;
                self.lab_editor.selected_gene_symbol = Some(entries[next].symbol_index);
            }
            "home" => {
                self.lab_editor.selected_gene_symbol =
                    entries.first().map(|entry| entry.symbol_index);
            }
            "end" => {
                self.lab_editor.selected_gene_symbol =
                    entries.last().map(|entry| entry.symbol_index);
            }
            "enter" => {
                if let Some(symbol_index) = self.lab_editor.selected_gene_symbol
                    && entries
                        .iter()
                        .any(|entry| entry.symbol_index == symbol_index)
                {
                    self.lab_editor_navigate_gene_symbol(symbol_index, cx);
                }
            }
            "escape" | "esc" => {
                self.lab_editor.pending_focus = Some(LabFocusTarget::Editor);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn lab_editor_select_opcode_index(&mut self, index: usize, cx: &mut Context<Self>) {
        let lang = self.ui.language;
        self.lab_editor.opcode_palette.select_index(index, lang);
        cx.notify();
    }

    pub(crate) fn lab_editor_insert_selected_opcode(&mut self, cx: &mut Context<Self>) {
        let lang = self.ui.language;
        let Some(descriptor) = self.lab_editor.opcode_palette.selected_descriptor(lang) else {
            return;
        };
        self.lab_editor_insert_opcode(descriptor.opcode, cx);
    }

    /// Insert the descriptor-derived instruction template at the editor cursor
    /// as one undo transaction. Replaces any active selection, advances the
    /// caret and mirrors the edit into the active draft edit buffer/diagnostics.
    /// Disabled when no draft exists or apply/apply-in-flight owns the surface.
    pub(crate) fn lab_editor_insert_opcode(
        &mut self,
        opcode: Opcode,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.lab_editor_can_insert_opcode() {
            self.lab_editor.notice_key = Some("lab.opcodes.unavailable");
            self.lab_editor.notice_detail = None;
            cx.notify();
            return false;
        }
        self.sync_lab_editor(cx);
        let template = opcode_instruction_template(opcode.descriptor());
        let changed = self.mutate_lab_document(|document| document.insert_text(&template), cx);
        if changed {
            self.lab_editor.notice_key = Some("lab.opcodes.inserted");
            self.lab_editor.notice_detail = Some(template);
            self.lab_editor_flush_diagnostics(cx);
            self.lab_editor.pending_focus = Some(LabFocusTarget::Editor);
        }
        cx.notify();
        changed
    }

    pub(crate) fn lab_editor_opcodes_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let lang = self.ui.language;
        match key {
            "up" => self.lab_editor.opcode_palette.move_selection(-1, lang),
            "down" => self.lab_editor.opcode_palette.move_selection(1, lang),
            "home" => self.lab_editor.opcode_palette.select_index(0, lang),
            "end" => self
                .lab_editor
                .opcode_palette
                .move_selection(MAX_LAB_OPCODE_ROWS as isize, lang),
            "enter" => self.lab_editor_insert_selected_opcode(cx),
            "escape" | "esc" => {
                self.lab_editor.pending_focus = Some(LabFocusTarget::Editor);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn lab_workspace_genes_section(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let entries = self.lab_editor.gene_outline.visible_gene_entries();
        let active_gene = self.lab_sandbox_active_gene();
        let selected_symbol = self.lab_editor.selected_gene_symbol;
        let title = format!("{} ({})", tr(lang, "lab.genes.title"), entries.len());
        let filter = self.lab_editor.gene_filter_input.clone();
        let section = Self::lab_section(title, CYAN)
            .debug_selector(|| "lab-genes-section".into())
            .track_focus(&self.lab_editor.gene_list_focus)
            .on_key_down(cx.listener(|this, event, _w, cx| {
                this.lab_editor_genes_key(event, cx);
            }))
            .child(filter);
        if self.genome_lab.draft().is_none() {
            return section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.no_draft")),
            );
        }
        if entries.is_empty() {
            let key = if self
                .lab_editor
                .gene_outline
                .filter()
                .query
                .trim()
                .is_empty()
            {
                "lab.genes.empty"
            } else {
                "lab.genes.no_matches"
            };
            return section.child(div().text_xs().text_color(rgb(MUTED)).child(tr(lang, key)));
        }
        let mut rows = Vec::with_capacity(entries.len());
        for entry in entries {
            let selected = selected_symbol == Some(entry.symbol_index);
            let sandbox_active =
                active_gene.is_some_and(|gene| entry.gene_index == Some(gene as usize));
            let gene_label = entry
                .gene_index
                .map(|index| format!("G{index}"))
                .unwrap_or_else(|| "G?".to_string());
            let priority = entry
                .priority
                .map(|value| value.to_string())
                .unwrap_or_else(|| "—".to_string());
            let cost = entry.cost.clone().unwrap_or_else(|| "—".to_string());
            let instruction_count = tr_fmt(
                lang,
                "lab.genes.instruction_count",
                &[&entry.instruction_count.to_string()],
            );
            let accessible = format!(
                "{} {gene_label} {} · {} {priority} · {} {cost} · {instruction_count}{}",
                if selected { "›" } else { "·" },
                entry.name,
                tr(lang, "lab.genes.priority"),
                tr(lang, "lab.genes.cost"),
                if sandbox_active {
                    format!(" · ▶ {}", tr(lang, "lab.genes.sandbox_active"))
                } else {
                    String::new()
                },
            );
            let tooltip = format!(
                "{gene_label} {} · {} {priority} · {} {cost} · {instruction_count} · L{}\n{}",
                entry.name,
                tr(lang, "lab.genes.priority"),
                tr(lang, "lab.genes.cost"),
                entry.line,
                tr_fmt(
                    lang,
                    "lab.genes.words",
                    &[&entry.expected_words.to_string()]
                ),
            );
            let key = format!("lab-gene-row-{}", entry.symbol_index);
            let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Row);
            let focus_for_click = handle.clone();
            let accessible_label = a11y_ui::accessible_label(&accessible);
            let symbol_index = entry.symbol_index;
            let debug_selector = format!("lab-gene-row-{symbol_index}");
            let row = div()
                .id(("lab-gene-row", symbol_index))
                .debug_selector(move || debug_selector.clone())
                .flex()
                .flex_col()
                .gap_1()
                .w_full()
                .min_w(px(0.0))
                .min_h(scaled_rem(crate::accessibility::MIN_HIT_AREA_PX))
                .px_1()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(if sandbox_active {
                    AMBER
                } else if selected {
                    CYAN
                } else {
                    LINE
                }))
                .bg(rgb(if selected { 0x0E2635 } else { PANEL_ALT }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    window.focus(&focus_for_click, cx);
                    this.lab_editor_select_gene_symbol(symbol_index, cx);
                    this.lab_editor_navigate_gene_symbol(symbol_index, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .w_full()
                        .min_w(px(0.0))
                        .text_xs()
                        .text_color(rgb(if selected { CYAN } else { TEXT }))
                        .child(div().min_w(px(0.0)).truncate().child(format!(
                            "{} {gene_label} {}",
                            if selected { "›" } else { "·" },
                            entry.name
                        )))
                        .child(
                            div()
                                .flex_none()
                                .text_color(rgb(MUTED))
                                .child(instruction_count),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.0))
                        .truncate()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "{} {priority} · {} {cost}",
                            tr(lang, "lab.genes.priority"),
                            tr(lang, "lab.genes.cost"),
                        )),
                );
            let row = if sandbox_active {
                row.child(
                    div()
                        .text_xs()
                        .text_color(rgb(AMBER))
                        .child(format!("▶ {}", tr(lang, "lab.genes.sandbox_active"))),
                )
            } else {
                row
            };
            let row = a11y_ui::a11y_style_control(
                row,
                &handle,
                &key,
                gpui::Role::ListBoxOption,
                accessible_label,
            )
            .aria_selected(selected)
            .aria_description(tooltip.clone());
            rows.push(crate::shell::attach_tooltip(row, tooltip).into_any_element());
        }
        section.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .w_full()
                .min_w(px(0.0))
                .children(rows),
        )
    }

    pub(super) fn lab_workspace_opcodes_section(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.ui.language;
        let descriptors = self.lab_editor.opcode_palette.filtered_descriptors(lang);
        let total = opcode_descriptors().len();
        let can_insert = self.lab_editor_can_insert_opcode();
        let selected_index = self
            .lab_editor
            .opcode_palette
            .selected_index()
            .min(descriptors.len().saturating_sub(1));
        let title = format!(
            "{} ({}/{total})",
            tr(lang, "lab.opcodes.title"),
            descriptors.len()
        );
        let filter = self.lab_editor.opcode_filter_input.clone();
        let mut section = Self::lab_section(title, TEAL)
            .debug_selector(|| "lab-opcodes-section".into())
            .track_focus(&self.lab_editor.opcode_list_focus)
            .on_key_down(cx.listener(|this, event, _w, cx| {
                this.lab_editor_opcodes_key(event, cx);
            }))
            .child(filter);
        if !can_insert {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(tr(lang, "lab.opcodes.unavailable")),
            );
        }
        if descriptors.is_empty() {
            let key = if self.lab_editor.opcode_palette.query().trim().is_empty() {
                "lab.opcodes.empty"
            } else {
                "lab.opcodes.no_matches"
            };
            return section.child(div().text_xs().text_color(rgb(MUTED)).child(tr(lang, key)));
        }
        let mut rows = Vec::with_capacity(descriptors.len().min(MAX_LAB_OPCODE_ROWS));
        for (index, descriptor) in descriptors.iter().take(MAX_LAB_OPCODE_ROWS).enumerate() {
            let selected = index == selected_index;
            let number = format!("{:02}: {}", descriptor.opcode.as_u8(), descriptor.mnemonic);
            let category = opcode_category_label(lang, descriptor);
            let accessible = format!(
                "{} {} · {} · {}",
                if selected { "›" } else { "·" },
                number,
                category,
                descriptor.operands,
            );
            let tooltip = opcode_tooltip(lang, descriptor);
            let key = format!("lab-opcode-row-{}", descriptor.mnemonic.to_lowercase());
            let handle = a11y_ui::a11y_focus_handle(cx, key.clone(), a11y_ui::ControlKind::Row);
            let focus_for_click = handle.clone();
            let accessible_label = a11y_ui::accessible_label(&accessible);
            let opcode = descriptor.opcode;
            let debug_selector = format!("lab-opcode-row-{}", descriptor.mnemonic);
            let mut row = div()
                .id(("lab-opcode-row", opcode.as_u8() as usize))
                .debug_selector(move || debug_selector.clone())
                .flex()
                .flex_col()
                .gap_1()
                .w_full()
                .min_w(px(0.0))
                .min_h(scaled_rem(crate::accessibility::MIN_HIT_AREA_PX))
                .px_1()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(if selected { CYAN } else { LINE }))
                .bg(rgb(if selected { 0x0E2635 } else { PANEL_ALT }))
                .text_xs()
                .text_color(rgb(if can_insert {
                    if selected { CYAN } else { TEXT }
                } else {
                    MUTED
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .w_full()
                        .min_w(px(0.0))
                        .child(
                            div()
                                .min_w(px(0.0))
                                .truncate()
                                .child(format!("{} {number}", if selected { "›" } else { "·" })),
                        )
                        .child(div().flex_none().text_color(rgb(MUTED)).child(category)),
                )
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.0))
                        .truncate()
                        .text_color(rgb(MUTED))
                        .child(descriptor.operands.to_string()),
                );
            if can_insert {
                row = row.cursor_pointer().on_click(cx.listener(
                    move |this, _: &ClickEvent, window, cx| {
                        window.focus(&focus_for_click, cx);
                        this.lab_editor_select_opcode_index(index, cx);
                        this.lab_editor_insert_opcode(opcode, cx);
                    },
                ));
            }
            let row = a11y_ui::a11y_style_control(
                row,
                &handle,
                &key,
                gpui::Role::ListBoxOption,
                accessible_label,
            )
            .aria_selected(selected)
            .aria_description(tooltip.clone());
            let row = crate::shell::attach_tooltip(row, tooltip);
            let row = if can_insert {
                row.into_any_element()
            } else {
                a11y_ui::with_a11y_extra(
                    row,
                    a11y_ui::A11yExtra {
                        disabled: true,
                        ..Default::default()
                    },
                )
                .into_any_element()
            };
            rows.push(row);
        }
        section.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .w_full()
                .min_w(px(0.0))
                .children(rows),
        )
    }
}
