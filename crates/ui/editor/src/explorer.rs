//! Genome Explorer panel: synchronized Assembly, Raw words and Bit-fields
//! views over `vitagene_genome_editor::ExplorerDocument`.
//!
//! The model is headless and deterministic; the GPUI panel only renders the
//! model with virtualized `uniform_list` rows, exposes focus/keyboard editing
//! and reports patch edits back to the host. The panel never mutates the
//! simulation world, Genome Lab drafts, RNG or `state_hash`.

use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, EventEmitter, FocusHandle, Focusable, FontWeight, IntoElement,
    KeyDownEvent, Render, Window, div, px, uniform_list,
};
use vitagene_genome_editor::{
    AssemblyRow, BitField, BitFieldKind, EditorDocument, ExplorerDocument, ExplorerError,
    ExplorerSelection, ExplorerView, NumberFormat, PatchResult, PatchWarning, RawWordRow,
    SelectionFlags, ViewStatus, format_word_hex, parse_field_literal, parse_word_literal,
};

use crate::theme::{DEFAULT_FONT_SIZE_PX, EditorLanguage, EditorTheme, GLYPH_ERROR, GLYPH_WARNING};

/// Height of the explorer header in logical pixels.
pub const EXPLORER_HEADER_HEIGHT_PX: f32 = 28.0;
/// Height of one explorer section header in logical pixels.
pub const EXPLORER_SECTION_HEADER_HEIGHT_PX: f32 = 24.0;
/// Height of one explorer row in logical pixels.
pub const EXPLORER_ROW_HEIGHT_PX: f32 = 20.0;
/// Height of the edit/status bar in logical pixels.
pub const EXPLORER_FOOTER_HEIGHT_PX: f32 = 24.0;
/// Non-color marker for selected explorer rows/fields.
pub const EXPLORER_SELECTED_MARKER: &str = "›";
/// Non-color glyph for the inline edit action.
pub const EXPLORER_EDIT_GLYPH: &str = "✎";
/// Maximum number of characters accepted in the inline edit buffer.
pub const EXPLORER_MAX_EDIT_INPUT_LEN: usize = 12;

/// Which explorer presentations are visible at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ExplorerLayout {
    /// Show Assembly, Raw words and Bit-fields together.
    #[default]
    All,
    /// Show only the Assembly view.
    Assembly,
    /// Show only the Raw words view.
    RawWords,
    /// Show only the Bit-fields view.
    BitFields,
}

impl ExplorerLayout {
    /// All layout modes in display order.
    pub const ALL: [ExplorerLayout; 4] = [
        ExplorerLayout::All,
        ExplorerLayout::Assembly,
        ExplorerLayout::RawWords,
        ExplorerLayout::BitFields,
    ];

    /// Stable lowercase identifier.
    pub const fn name(self) -> &'static str {
        match self {
            ExplorerLayout::All => "all",
            ExplorerLayout::Assembly => "assembly",
            ExplorerLayout::RawWords => "raw_words",
            ExplorerLayout::BitFields => "bit_fields",
        }
    }

    /// True when `view` is visible in this layout.
    pub const fn shows(self, view: ExplorerView) -> bool {
        match self {
            ExplorerLayout::All => true,
            ExplorerLayout::Assembly => matches!(view, ExplorerView::Assembly),
            ExplorerLayout::RawWords => matches!(view, ExplorerView::RawWords),
            ExplorerLayout::BitFields => matches!(view, ExplorerView::BitFields),
        }
    }
}

/// Target of an active inline explorer edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WordEditTarget {
    /// Raw 32-bit word text (`0x...`, `0b...` or decimal).
    RawWord,
    /// One bit field of the selected word.
    BitField(BitFieldKind),
}

/// Active inline edit state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordEditState {
    /// Global word index being edited.
    pub word_index: usize,
    /// Edited target.
    pub target: WordEditTarget,
    /// Current input buffer.
    pub buffer: String,
}

/// Localized explorer labels (EN/RU).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExplorerStrings {
    /// Panel title.
    pub title: &'static str,
    /// Layout label "All".
    pub all: &'static str,
    /// Assembly view title.
    pub assembly: &'static str,
    /// Raw words view title.
    pub raw_words: &'static str,
    /// Bit-fields view title.
    pub bit_fields: &'static str,
    /// Empty assembly state.
    pub empty_assembly: &'static str,
    /// Empty raw words state.
    pub empty_words: &'static str,
    /// Empty bit-fields hint.
    pub empty_bitfields: &'static str,
    /// Unavailable status label.
    pub unavailable: &'static str,
    /// Partial mapping status label.
    pub partial: &'static str,
    /// Unknown opcode warning text (shown with a non-color glyph).
    pub unknown_opcode: &'static str,
    /// Warnings plural label.
    pub warnings: &'static str,
    /// Error label.
    pub error: &'static str,
    /// Hex format label.
    pub hex: &'static str,
    /// Decimal format label.
    pub dec: &'static str,
    /// Binary format label.
    pub bin: &'static str,
    /// Inline edit action label.
    pub edit: &'static str,
    /// Apply action label.
    pub apply: &'static str,
    /// Cancel action label.
    pub cancel: &'static str,
    /// Edit-word label.
    pub editing_word: &'static str,
    /// Edit-field label.
    pub editing_field: &'static str,
    /// Edit hint label.
    pub edit_hint: &'static str,
    /// Pending patch label.
    pub patch_ready: &'static str,
    /// Warning label for words that require a `.word` directive.
    pub word_directive_required: &'static str,
    /// Warning label for rewritten pseudo-instructions.
    pub pseudo_rewritten: &'static str,
}

impl ExplorerStrings {
    /// Return labels for `language`.
    pub const fn for_language(language: EditorLanguage) -> Self {
        match language {
            EditorLanguage::En => Self {
                title: "Genome Explorer",
                all: "All",
                assembly: "Assembly",
                raw_words: "Raw words",
                bit_fields: "Bit fields",
                empty_assembly: "No assembly lines",
                empty_words: "No raw words available",
                empty_bitfields: "Select a word to inspect its fields",
                unavailable: "Unavailable",
                partial: "Partial",
                unknown_opcode: "Unknown opcode",
                warnings: "warnings",
                error: "Error",
                hex: "Hex",
                dec: "Dec",
                bin: "Bin",
                edit: "Edit",
                apply: "Apply",
                cancel: "Cancel",
                editing_word: "Edit word",
                editing_field: "Edit field",
                edit_hint: "Enter — apply, Esc — cancel; accepts 0x/0b/decimal",
                patch_ready: "Patch ready",
                word_directive_required: "requires .word",
                pseudo_rewritten: "pseudo-instruction rewritten as .word",
            },
            EditorLanguage::Ru => Self {
                title: "Обозреватель генома",
                all: "Все",
                assembly: "Ассемблер",
                raw_words: "Сырые слова",
                bit_fields: "Битовые поля",
                empty_assembly: "Нет строк ассемблера",
                empty_words: "Сырые слова недоступны",
                empty_bitfields: "Выберите слово, чтобы увидеть поля",
                unavailable: "Недоступно",
                partial: "Частично",
                unknown_opcode: "Неизвестный opcode",
                warnings: "предупреждений",
                error: "Ошибка",
                hex: "Шестн.",
                dec: "Десят.",
                bin: "Двоичн.",
                edit: "Изменить",
                apply: "Применить",
                cancel: "Отмена",
                editing_word: "Правка слова",
                editing_field: "Правка поля",
                edit_hint: "Enter — применить, Esc — отмена; 0x/0b/десятичное",
                patch_ready: "Патч готов",
                word_directive_required: "требуется .word",
                pseudo_rewritten: "псевдоинструкция переписана в .word",
            },
        }
    }
}

/// Headless explorer panel model over one [`ExplorerDocument`].
#[derive(Debug, Clone)]
pub struct ExplorerModel {
    explorer: ExplorerDocument,
    layout: ExplorerLayout,
    number_format: NumberFormat,
    language: EditorLanguage,
    edit_state: Option<WordEditState>,
    pending_patch: Option<PatchResult>,
    last_error: Option<ExplorerError>,
    last_applied: Option<PatchResult>,
}

impl ExplorerModel {
    /// Build the model from assembly source.
    pub fn new(source: impl Into<String>) -> Self {
        Self::from_explorer(ExplorerDocument::from_source(source))
    }

    /// Build the model from an existing explorer snapshot.
    pub fn from_explorer(explorer: ExplorerDocument) -> Self {
        Self {
            explorer,
            layout: ExplorerLayout::All,
            number_format: NumberFormat::Hex,
            language: EditorLanguage::En,
            edit_state: None,
            pending_patch: None,
            last_error: None,
            last_applied: None,
        }
    }

    /// Build the model from an editor document.
    pub fn from_document(document: &EditorDocument) -> Self {
        Self::from_explorer(ExplorerDocument::from_document(document))
    }

    /// Rebuild from new source, preserving a compatible selection where
    /// possible and clearing pending edit/patch state.
    pub fn refresh(&mut self, source: &str) {
        let previous = self.explorer.selection().clone();
        self.explorer = ExplorerDocument::from_source(source);
        self.edit_state = None;
        self.pending_patch = None;
        self.last_error = None;
        self.last_applied = None;
        self.restore_selection(&previous);
    }

    /// Rebuild from an editor document's current source.
    pub fn refresh_from_document(&mut self, document: &EditorDocument) {
        self.refresh(document.source());
    }

    fn restore_selection(&mut self, previous: &ExplorerSelection) {
        if let Some(word_index) = previous.word_index
            && self.explorer.select_word(word_index).is_some()
        {
            if let Some(field) = previous.bit_field {
                let _ = self.explorer.select_bitfield(word_index, field);
            }
            return;
        }
        if let Some(instruction) = previous.instruction()
            && self
                .explorer
                .select_instruction(instruction.gene_index, instruction.pc)
                .is_some()
        {
            return;
        }
        if let Some(offset) = previous.source_span.map(|span| span.start) {
            let _ = self.explorer.select_source(offset);
        }
    }

    /// Underlying explorer snapshot.
    pub fn explorer(&self) -> &ExplorerDocument {
        &self.explorer
    }

    /// Current source text.
    pub fn source(&self) -> &str {
        self.explorer.source()
    }

    /// Current layout mode.
    pub fn layout(&self) -> ExplorerLayout {
        self.layout
    }

    /// Replace layout mode.
    pub fn set_layout(&mut self, layout: ExplorerLayout) {
        self.layout = layout;
    }

    /// Current UI language.
    pub fn language(&self) -> EditorLanguage {
        self.language
    }

    /// Replace UI language.
    pub fn set_language(&mut self, language: EditorLanguage) {
        self.language = language;
    }

    /// Current number format for raw-word display.
    pub fn number_format(&self) -> NumberFormat {
        self.number_format
    }

    /// Replace number format.
    pub fn set_number_format(&mut self, format: NumberFormat) {
        self.number_format = format;
    }

    /// Cycle Hex -> Decimal -> Binary -> Hex and return the new format.
    pub fn cycle_number_format(&mut self) -> NumberFormat {
        self.number_format = match self.number_format {
            NumberFormat::Hex => NumberFormat::Decimal,
            NumberFormat::Decimal => NumberFormat::Binary,
            NumberFormat::Binary => NumberFormat::Hex,
        };
        self.number_format
    }

    /// Assembly rows in source order.
    pub fn assembly_rows(&self) -> &[AssemblyRow] {
        self.explorer.assembly_rows()
    }

    /// Raw word rows in global order.
    pub fn words(&self) -> &[RawWordRow] {
        self.explorer.words()
    }

    /// Raw word row by global index.
    pub fn word(&self, word_index: usize) -> Option<&RawWordRow> {
        self.explorer.word(word_index)
    }

    /// Assembly view status.
    pub fn assembly_status(&self) -> &ViewStatus {
        self.explorer.assembly_status()
    }

    /// Raw words view status.
    pub fn raw_words_status(&self) -> &ViewStatus {
        self.explorer.raw_words_status()
    }

    /// Bit-fields view status.
    pub fn bit_fields_status(&self) -> &ViewStatus {
        self.explorer.bit_fields_status()
    }

    /// Bit fields of a global word index.
    pub fn bitfields_for_word(&self, word_index: usize) -> Option<&[BitField]> {
        self.explorer.bitfields_for_word(word_index)
    }

    /// Current synchronized selection.
    pub fn selection(&self) -> &ExplorerSelection {
        self.explorer.selection()
    }

    /// Selected raw word.
    pub fn selected_word(&self) -> Option<&RawWordRow> {
        self.explorer.selected_word()
    }

    /// Selected global word index.
    pub fn selected_word_index(&self) -> Option<usize> {
        self.explorer.selected_word_index()
    }

    /// Selected bit-field kind.
    pub fn selected_bitfield(&self) -> Option<BitFieldKind> {
        self.explorer.selected_bitfield()
    }

    /// Selected bit-field data.
    pub fn selected_bitfield_data(&self) -> Option<&BitField> {
        self.explorer.selected_bitfield_data()
    }

    /// Selected bit fields (all fields of the selected word).
    pub fn selected_bitfields(&self) -> Option<&[BitField]> {
        let word_index = self.explorer.selected_word_index()?;
        self.explorer.bitfields_for_word(word_index)
    }

    /// Highlighted word indexes for the current selection.
    pub fn selected_words(&self) -> Vec<usize> {
        self.explorer.selected_words()
    }

    /// Selection flags.
    pub fn selection_flags(&self) -> SelectionFlags {
        self.explorer.selection_flags()
    }

    /// Select an assembly row.
    pub fn select_assembly_row(&mut self, row_index: usize) -> Option<ExplorerSelection> {
        self.explorer.select_assembly_row(row_index)
    }

    /// Select a raw word by global index.
    pub fn select_word(&mut self, word_index: usize) -> Option<ExplorerSelection> {
        self.explorer.select_word(word_index)
    }

    /// Select a compiled instruction by `(gene, pc)`.
    pub fn select_instruction(
        &mut self,
        gene_index: usize,
        pc: usize,
    ) -> Option<ExplorerSelection> {
        self.explorer.select_instruction(gene_index, pc)
    }

    /// Select the assembly row at a source byte offset.
    pub fn select_source(&mut self, offset: usize) -> Option<ExplorerSelection> {
        self.explorer.select_source(offset)
    }

    /// Select a bit field of a raw word.
    pub fn select_bitfield(
        &mut self,
        word_index: usize,
        field: BitFieldKind,
    ) -> Option<ExplorerSelection> {
        self.explorer.select_bitfield(word_index, field)
    }

    /// Clear the selection.
    pub fn clear_selection(&mut self) {
        self.explorer.clear_selection();
    }

    // -- inline edit state -------------------------------------------------

    /// Active inline edit state.
    pub fn edit_state(&self) -> Option<&WordEditState> {
        self.edit_state.as_ref()
    }

    /// Begin editing a raw word as hex/dec/bin text.
    pub fn begin_word_edit(&mut self, word_index: usize) -> bool {
        let Some(row) = self.explorer.word(word_index) else {
            return false;
        };
        let buffer = format_word_hex(row.raw_word);
        let _ = self.explorer.select_word(word_index);
        self.edit_state = Some(WordEditState {
            word_index,
            target: WordEditTarget::RawWord,
            buffer,
        });
        self.last_error = None;
        true
    }

    /// Begin editing one bit field of a raw word.
    pub fn begin_field_edit(&mut self, word_index: usize, field: BitFieldKind) -> bool {
        let Some(data) = self
            .explorer
            .bitfields_for_word(word_index)
            .and_then(|fields| fields.iter().find(|item| item.kind == field))
        else {
            return false;
        };
        let buffer = if field == BitFieldKind::Imm14 {
            data.signed_decimal
                .clone()
                .unwrap_or_else(|| data.decimal.clone())
        } else {
            data.decimal.clone()
        };
        let _ = self.explorer.select_bitfield(word_index, field);
        self.edit_state = Some(WordEditState {
            word_index,
            target: WordEditTarget::BitField(field),
            buffer,
        });
        self.last_error = None;
        true
    }

    /// Replace the inline edit buffer (clamped to the input cap).
    pub fn edit_set_buffer(&mut self, text: impl Into<String>) -> bool {
        let Some(state) = self.edit_state.as_mut() else {
            return false;
        };
        state.buffer = text
            .into()
            .chars()
            .take(EXPLORER_MAX_EDIT_INPUT_LEN)
            .collect();
        true
    }

    /// Append one allowed character to the inline edit buffer.
    pub fn edit_input(&mut self, ch: char) -> bool {
        let Some(state) = self.edit_state.as_mut() else {
            return false;
        };
        if !edit_char_allowed(state.target, ch) {
            return false;
        }
        if state.buffer.chars().count() >= EXPLORER_MAX_EDIT_INPUT_LEN {
            return false;
        }
        state.buffer.push(ch);
        true
    }

    /// Remove the last character from the inline edit buffer.
    pub fn edit_backspace(&mut self) -> bool {
        let Some(state) = self.edit_state.as_mut() else {
            return false;
        };
        state.buffer.pop().is_some()
    }

    /// Cancel the inline edit without touching source or pending patches.
    pub fn cancel_edit(&mut self) -> bool {
        self.edit_state.take().is_some()
    }

    /// Commit the inline edit buffer through the core patch API.
    ///
    /// On success the edit closes and the resulting [`PatchResult`] is stored
    /// as pending for the host. On error the edit stays open and `last_error`
    /// records the typed error.
    pub fn commit_edit(&mut self) -> Result<PatchResult, ExplorerError> {
        let state = self
            .edit_state
            .clone()
            .ok_or_else(|| ExplorerError::EditRejected {
                reason: "no active explorer edit".to_string(),
            })?;
        let outcome = match state.target {
            WordEditTarget::RawWord => parse_word_literal(&state.buffer)
                .and_then(|word| self.patch_word(state.word_index, word)),
            WordEditTarget::BitField(field) => parse_field_literal(field, &state.buffer)
                .and_then(|raw| self.patch_bitfield(state.word_index, field, raw)),
        };
        match &outcome {
            Ok(_) => {
                self.edit_state = None;
            }
            Err(error) => {
                self.last_error = Some(error.clone());
            }
        }
        outcome
    }

    // -- patching ----------------------------------------------------------

    /// Patch a raw word by global index through the core guard.
    pub fn patch_word(
        &mut self,
        word_index: usize,
        new_word: u32,
    ) -> Result<PatchResult, ExplorerError> {
        let result = self.explorer.patch_word(word_index, new_word);
        self.finish_patch(result)
    }

    /// Patch a raw word from text (`0x...`, `0b...` or decimal).
    pub fn patch_word_hex(
        &mut self,
        word_index: usize,
        text: &str,
    ) -> Result<PatchResult, ExplorerError> {
        let outcome = parse_word_literal(text).and_then(|word| self.patch_word(word_index, word));
        if let Err(error) = &outcome {
            self.last_error = Some(error.clone());
        }
        outcome
    }

    /// Patch one bit field of a raw word through the core guard.
    pub fn patch_bitfield(
        &mut self,
        word_index: usize,
        field: BitFieldKind,
        raw_value: u32,
    ) -> Result<PatchResult, ExplorerError> {
        let result = self.explorer.patch_word_field(word_index, field, raw_value);
        self.finish_patch(result)
    }

    fn finish_patch(
        &mut self,
        result: Result<PatchResult, ExplorerError>,
    ) -> Result<PatchResult, ExplorerError> {
        match result {
            Ok(patch) => {
                self.last_error = None;
                self.last_applied = None;
                self.pending_patch = Some(patch.clone());
                Ok(patch)
            }
            Err(error) => {
                self.last_error = Some(error.clone());
                Err(error)
            }
        }
    }

    /// Pending patch produced by the last successful edit.
    pub fn pending_patch(&self) -> Option<&PatchResult> {
        self.pending_patch.as_ref()
    }

    /// Take the pending patch without applying it.
    pub fn take_pending_patch(&mut self) -> Option<PatchResult> {
        self.pending_patch.take()
    }

    /// Last patch successfully applied through the model.
    pub fn last_applied(&self) -> Option<&PatchResult> {
        self.last_applied.as_ref()
    }

    /// Last typed explorer/patch error.
    pub fn last_error(&self) -> Option<&ExplorerError> {
        self.last_error.as_ref()
    }

    /// Clear the recorded error.
    pub fn clear_error(&mut self) {
        self.last_error = None;
    }

    /// Apply the pending patch to `document` as one undo transaction and
    /// refresh the explorer from the resulting source.
    pub fn apply_pending_patch(
        &mut self,
        document: &mut EditorDocument,
    ) -> Option<Result<bool, ExplorerError>> {
        let patch = self.pending_patch.clone()?;
        match patch.apply_to_document(document) {
            Ok(changed) => {
                self.edit_state = None;
                self.refresh_from_document(document);
                self.pending_patch = None;
                self.last_error = None;
                self.last_applied = Some(patch);
                Some(Ok(changed))
            }
            Err(error) => {
                self.last_error = Some(error.clone());
                Some(Err(error))
            }
        }
    }

    /// Status line text for the panel footer, localized.
    pub fn status_text(&self, language: EditorLanguage) -> Option<String> {
        let strings = ExplorerStrings::for_language(language);
        if let Some(error) = &self.last_error {
            return Some(format!("{} {}: {error}", GLYPH_ERROR, strings.error));
        }
        let patch = self.pending_patch.as_ref()?;
        let form = if patch.used_word_directive {
            ".word"
        } else {
            "assembly"
        };
        let mut text = format!(
            "{} {} #{} → {} [{form}]",
            EXPLORER_EDIT_GLYPH,
            strings.patch_ready,
            patch.word_index,
            format_word_hex(patch.new_word)
        );
        if !patch.warnings.is_empty() {
            text.push_str(&format!(
                "  {} {} {}:",
                GLYPH_WARNING,
                patch.warnings.len(),
                strings.warnings
            ));
            for warning in &patch.warnings {
                text.push(' ');
                match warning {
                    PatchWarning::UnknownOpcode { opcode, raw_word } => {
                        text.push_str(&format!(
                            "{} {} ({})",
                            strings.unknown_opcode,
                            opcode,
                            format_word_hex(*raw_word)
                        ));
                    }
                    PatchWarning::WordDirectiveRequired { raw_word } => {
                        text.push_str(&format!(
                            "{} ({})",
                            strings.word_directive_required,
                            format_word_hex(*raw_word)
                        ));
                    }
                    PatchWarning::PseudoExpansionRewritten { word_count, .. } => {
                        text.push_str(&format!("{} ({word_count})", strings.pseudo_rewritten));
                    }
                }
                text.push(';');
            }
        }
        Some(text)
    }
}

fn edit_char_allowed(target: WordEditTarget, ch: char) -> bool {
    let lower = ch.to_ascii_lowercase();
    match target {
        WordEditTarget::RawWord => lower.is_ascii_hexdigit() || lower == 'x' || lower == 'b',
        WordEditTarget::BitField(BitFieldKind::Imm14) => {
            lower.is_ascii_hexdigit() || lower == 'x' || lower == 'b' || lower == '-'
        }
        WordEditTarget::BitField(_) => lower.is_ascii_hexdigit() || lower == 'x',
    }
}

fn layout_label(layout: ExplorerLayout, strings: ExplorerStrings) -> &'static str {
    match layout {
        ExplorerLayout::All => strings.all,
        ExplorerLayout::Assembly => strings.assembly,
        ExplorerLayout::RawWords => strings.raw_words,
        ExplorerLayout::BitFields => strings.bit_fields,
    }
}

fn format_label(format: NumberFormat, strings: ExplorerStrings) -> &'static str {
    match format {
        NumberFormat::Hex => strings.hex,
        NumberFormat::Decimal => strings.dec,
        NumberFormat::Binary => strings.bin,
    }
}

fn explorer_section_header(
    title: impl Into<String>,
    subtitle: impl Into<String>,
    theme: &EditorTheme,
) -> Div {
    div()
        .h(px(EXPLORER_SECTION_HEADER_HEIGHT_PX))
        .px_2()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(theme.gutter_border)
        .bg(theme.gutter_background)
        .font_weight(FontWeight::BOLD)
        .child(title.into())
        .child(subtitle.into())
}

/// Host-facing events emitted by [`ExplorerPanel`] on user interaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExplorerPanelEvent {
    /// User selected an assembly row, word or bit field.
    SelectionChanged(ExplorerSelection),
    /// Inline edit was committed; the host may apply a pending patch.
    EditCommitted(Result<PatchResult, ExplorerError>),
}

/// GPUI panel entity for the Genome Explorer.
pub struct ExplorerPanel {
    model: ExplorerModel,
    theme: EditorTheme,
    focus_handle: FocusHandle,
}

impl EventEmitter<ExplorerPanelEvent> for ExplorerPanel {}

impl ExplorerPanel {
    /// Create a panel entity from a model.
    pub fn new(model: ExplorerModel, cx: &App) -> Self {
        Self {
            model,
            theme: EditorTheme::default(),
            focus_handle: cx.focus_handle(),
        }
    }

    /// Panel model.
    pub fn model(&self) -> &ExplorerModel {
        &self.model
    }

    /// Mutable panel model for data-level host integration.
    pub fn model_mut(&mut self) -> &mut ExplorerModel {
        &mut self.model
    }

    /// Current theme.
    pub fn theme(&self) -> &EditorTheme {
        &self.theme
    }

    /// Replace the theme.
    pub fn set_theme(&mut self, theme: EditorTheme) {
        self.theme = theme;
    }

    /// Current UI language.
    pub fn language(&self) -> EditorLanguage {
        self.model.language()
    }

    /// Set UI language.
    pub fn set_language(&mut self, language: EditorLanguage) {
        self.model.set_language(language);
    }

    /// Current layout mode.
    pub fn layout(&self) -> ExplorerLayout {
        self.model.layout()
    }

    /// Set layout mode.
    pub fn set_layout(&mut self, layout: ExplorerLayout) {
        self.model.set_layout(layout);
    }

    /// Cycle the raw-word number format.
    pub fn cycle_number_format(&mut self) -> NumberFormat {
        self.model.cycle_number_format()
    }

    /// Refresh from new source.
    pub fn refresh(&mut self, source: &str) {
        self.model.refresh(source);
    }

    /// Select an assembly row.
    pub fn select_assembly_row(&mut self, row_index: usize) -> Option<ExplorerSelection> {
        self.model.select_assembly_row(row_index)
    }

    /// Select a raw word.
    pub fn select_word(&mut self, word_index: usize) -> Option<ExplorerSelection> {
        self.model.select_word(word_index)
    }

    /// Select a compiled instruction.
    pub fn select_instruction(
        &mut self,
        gene_index: usize,
        pc: usize,
    ) -> Option<ExplorerSelection> {
        self.model.select_instruction(gene_index, pc)
    }

    /// Select a bit field.
    pub fn select_bitfield(
        &mut self,
        word_index: usize,
        field: BitFieldKind,
    ) -> Option<ExplorerSelection> {
        self.model.select_bitfield(word_index, field)
    }

    /// Select the assembly row at a source offset.
    pub fn select_source(&mut self, offset: usize) -> Option<ExplorerSelection> {
        self.model.select_source(offset)
    }

    /// Begin editing a raw word.
    pub fn begin_word_edit(&mut self, word_index: usize) -> bool {
        self.model.begin_word_edit(word_index)
    }

    /// Begin editing a bit field.
    pub fn begin_field_edit(&mut self, word_index: usize, field: BitFieldKind) -> bool {
        self.model.begin_field_edit(word_index, field)
    }

    /// Replace the inline edit buffer.
    pub fn edit_set_buffer(&mut self, text: impl Into<String>) -> bool {
        self.model.edit_set_buffer(text)
    }

    /// Commit the inline edit.
    pub fn commit_edit(&mut self) -> Result<PatchResult, ExplorerError> {
        self.model.commit_edit()
    }

    /// Cancel the inline edit.
    pub fn cancel_edit(&mut self) -> bool {
        self.model.cancel_edit()
    }

    /// Apply a pending patch to a document as one undo transaction.
    pub fn apply_pending_patch(
        &mut self,
        document: &mut EditorDocument,
    ) -> Option<Result<bool, ExplorerError>> {
        self.model.apply_pending_patch(document)
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.model.edit_state().is_none() {
            return;
        }
        let key = event.keystroke.key.as_str();
        match key {
            "escape" | "esc" => {
                self.model.cancel_edit();
                cx.notify();
                cx.stop_propagation();
            }
            "enter" => {
                let result = self.model.commit_edit();
                cx.emit(ExplorerPanelEvent::EditCommitted(result));
                cx.notify();
                cx.stop_propagation();
            }
            "backspace" => {
                if self.model.edit_backspace() {
                    cx.notify();
                }
                cx.stop_propagation();
            }
            _ => {
                let text = event
                    .keystroke
                    .key_char
                    .clone()
                    .unwrap_or_else(|| key.to_string());
                if text.chars().count() == 1 {
                    let ch = text.chars().next().unwrap_or_default();
                    if self.model.edit_input(ch) {
                        cx.notify();
                    }
                    cx.stop_propagation();
                }
            }
        }
    }

    fn render_assembly_section(
        &self,
        strings: ExplorerStrings,
        theme: EditorTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row_count = self.model.assembly_rows().len();
        let header = div()
            .h(px(EXPLORER_SECTION_HEADER_HEIGHT_PX))
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(theme.gutter_border)
            .bg(theme.gutter_background)
            .font_weight(FontWeight::BOLD)
            .child(strings.assembly)
            .child(format!("{row_count}"));

        let body: AnyElement = if row_count == 0 {
            div()
                .px_2()
                .py_1()
                .text_color(theme.gutter_foreground)
                .child(strings.empty_assembly)
                .into_any_element()
        } else {
            uniform_list(
                "vitagene-explorer-assembly-list",
                row_count,
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    let theme = this.theme.clone();
                    let selected = this.model.explorer().selected_assembly_row();
                    let mut rows_out = Vec::with_capacity(range.len());
                    for index in range {
                        let Some(row) = this.model.assembly_rows().get(index) else {
                            continue;
                        };
                        let row = row.clone();
                        let is_selected = selected == Some(index);
                        let marker = if is_selected {
                            EXPLORER_SELECTED_MARKER
                        } else {
                            " "
                        };
                        let gene = row.gene_name.clone().unwrap_or_default();
                        let pc = row.pc.map(|pc| format!(":{pc}")).unwrap_or_default();
                        let tag = if row.is_pseudo {
                            " [pseudo]"
                        } else if row.is_word_directive {
                            " [.word]"
                        } else {
                            ""
                        };
                        let text =
                            format!("{marker} {:>4}  {gene}{pc}  {}{tag}", row.line, row.text);
                        let line = div()
                            .id(("vitagene-explorer-assembly-row", index))
                            .h(px(EXPLORER_ROW_HEIGHT_PX))
                            .w_full()
                            .px_2()
                            .flex()
                            .flex_row()
                            .items_center()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .cursor_pointer()
                            .when(is_selected, |line| line.bg(theme.selection_background))
                            .on_click(cx.listener(move |this, _event, window, cx| {
                                window.focus(&this.focus_handle, cx);
                                if let Some(selection) = this.model.select_assembly_row(index) {
                                    cx.emit(ExplorerPanelEvent::SelectionChanged(selection));
                                }
                                cx.notify();
                            }))
                            .child(text);
                        rows_out.push(line);
                    }
                    rows_out
                }),
            )
            .flex_1()
            .w_full()
            .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .overflow_hidden()
            .border_r_1()
            .border_color(theme.gutter_border)
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn render_raw_words_section(
        &self,
        strings: ExplorerStrings,
        theme: EditorTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let status = self.model.raw_words_status().clone();
        let word_count = self.model.words().len();
        let status_label = match &status {
            ViewStatus::Available => format!("{word_count}"),
            ViewStatus::Partial { .. } => format!("{word_count} ({})", strings.partial),
            ViewStatus::Unavailable { .. } => strings.unavailable.to_string(),
        };
        let header = div()
            .h(px(EXPLORER_SECTION_HEADER_HEIGHT_PX))
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(theme.gutter_border)
            .bg(theme.gutter_background)
            .font_weight(FontWeight::BOLD)
            .child(strings.raw_words)
            .child(status_label);

        let body: AnyElement = match &status {
            ViewStatus::Unavailable { reason } => div()
                .px_2()
                .py_1()
                .flex()
                .flex_col()
                .gap_1()
                .text_color(theme.gutter_foreground)
                .child(format!("{}: {reason}", strings.unavailable))
                .into_any_element(),
            ViewStatus::Partial { .. } if word_count == 0 => div()
                .px_2()
                .py_1()
                .text_color(theme.gutter_foreground)
                .child(strings.empty_words)
                .into_any_element(),
            _ if word_count == 0 => div()
                .px_2()
                .py_1()
                .text_color(theme.gutter_foreground)
                .child(strings.empty_words)
                .into_any_element(),
            _ => uniform_list(
                "vitagene-explorer-word-list",
                word_count,
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    let theme = this.theme.clone();
                    let strings = ExplorerStrings::for_language(this.model.language());
                    let format = this.model.number_format();
                    let selected_words = this.model.selected_words();
                    let edit_state = this.model.edit_state().cloned();
                    let mut rows_out = Vec::with_capacity(range.len());
                    for index in range {
                        let Some(row) = this.model.word(index).cloned() else {
                            continue;
                        };
                        let is_selected = selected_words.contains(&index);
                        let marker = if is_selected {
                            EXPLORER_SELECTED_MARKER
                        } else {
                            " "
                        };
                        let is_editing = edit_state.as_ref().is_some_and(|state| {
                            state.word_index == index && state.target == WordEditTarget::RawWord
                        });
                        let word_text = if is_editing {
                            format!(
                                "{}_",
                                edit_state
                                    .as_ref()
                                    .map(|state| state.buffer.as_str())
                                    .unwrap_or("")
                            )
                        } else {
                            row.format_word(format)
                        };
                        let source_line = row
                            .source
                            .as_ref()
                            .map(|source| format!("L{}", source.line))
                            .unwrap_or_else(|| "--".to_string());
                        let origin = if row.is_pseudo_expansion() {
                            row.source
                                .as_ref()
                                .map(|source| {
                                    format!(
                                        "pseudo {}/{}",
                                        source.source_word_index + 1,
                                        source.source_word_count
                                    )
                                })
                                .unwrap_or_default()
                        } else if row.is_word_directive() {
                            ".word".to_string()
                        } else {
                            String::new()
                        };
                        let mut line = div()
                            .id(("vitagene-explorer-word-row", index))
                            .h(px(EXPLORER_ROW_HEIGHT_PX))
                            .w_full()
                            .px_2()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .cursor_pointer()
                            .when(is_selected, |line| line.bg(theme.selection_background))
                            .on_click(cx.listener(move |this, _event, window, cx| {
                                window.focus(&this.focus_handle, cx);
                                if let Some(selection) = this.model.select_word(index) {
                                    cx.emit(ExplorerPanelEvent::SelectionChanged(selection));
                                }
                                cx.notify();
                            }))
                            .child(format!(
                                "{marker} #{index} {}:{} {source_line}  {word_text}",
                                row.gene_name, row.pc
                            ));
                        if row.is_unknown_opcode() {
                            line =
                                line.child(div().text_color(theme.warning_color).child(format!(
                                    "{} {} {}",
                                    GLYPH_WARNING, strings.unknown_opcode, row.decoded.opcode_raw
                                )));
                        } else {
                            let mnemonic = row.mnemonic().unwrap_or("");
                            let category = row
                                .decoded
                                .category
                                .map(|category| format!("{category:?}"))
                                .unwrap_or_default();
                            line = line.child(format!("{mnemonic} {category}"));
                        }
                        if !origin.is_empty() {
                            line =
                                line.child(div().text_color(theme.gutter_foreground).child(origin));
                        }
                        line = line.child(
                            div()
                                .id(("vitagene-explorer-word-edit", index))
                                .px_1()
                                .cursor_pointer()
                                .text_color(theme.info_color)
                                .child(EXPLORER_EDIT_GLYPH)
                                .on_click(cx.listener(move |this, _event, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    this.model.begin_word_edit(index);
                                    cx.stop_propagation();
                                    cx.notify();
                                })),
                        );
                        rows_out.push(line);
                    }
                    rows_out
                }),
            )
            .flex_1()
            .w_full()
            .into_any_element(),
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .overflow_hidden()
            .border_r_1()
            .border_color(theme.gutter_border)
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn render_bitfields_section(
        &self,
        strings: ExplorerStrings,
        theme: EditorTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let status = self.model.bit_fields_status().clone();
        let header = div()
            .h(px(EXPLORER_SECTION_HEADER_HEIGHT_PX))
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(theme.gutter_border)
            .bg(theme.gutter_background)
            .font_weight(FontWeight::BOLD)
            .child(strings.bit_fields)
            .child(strings.bit_fields);

        let body: AnyElement = match &status {
            ViewStatus::Unavailable { reason } => div()
                .px_2()
                .py_1()
                .text_color(theme.gutter_foreground)
                .child(format!("{}: {reason}", strings.unavailable))
                .into_any_element(),
            _ => {
                let Some(word_index) = self.model.selected_word_index() else {
                    return div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .overflow_hidden()
                        .border_r_1()
                        .border_color(theme.gutter_border)
                        .child(explorer_section_header(
                            strings.bit_fields,
                            strings.bit_fields,
                            &theme,
                        ))
                        .child(
                            div()
                                .px_2()
                                .py_1()
                                .text_color(theme.gutter_foreground)
                                .child(strings.empty_bitfields),
                        )
                        .into_any_element();
                };
                let Some(word) = self.model.word(word_index).cloned() else {
                    return div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .overflow_hidden()
                        .border_r_1()
                        .border_color(theme.gutter_border)
                        .child(explorer_section_header(
                            strings.bit_fields,
                            strings.bit_fields,
                            &theme,
                        ))
                        .child(
                            div()
                                .px_2()
                                .py_1()
                                .text_color(theme.gutter_foreground)
                                .child(strings.empty_bitfields),
                        )
                        .into_any_element();
                };
                let fields: Vec<BitField> = self
                    .model
                    .bitfields_for_word(word_index)
                    .map(<[BitField]>::to_vec)
                    .unwrap_or_default();
                let format = self.model.number_format();
                let descriptor_summary = word
                    .decoded
                    .descriptor
                    .map(|descriptor| {
                        format!(
                            "{:?}  flags {}  mem {}  flow {}",
                            descriptor.category,
                            descriptor.flags.name(),
                            descriptor.memory.name(),
                            descriptor.control_flow.name()
                        )
                    })
                    .unwrap_or_default();
                let word_line = div()
                    .px_2()
                    .py_1()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .border_b_1()
                    .border_color(theme.gutter_border)
                    .child(format!(
                        "#{word_index} {}:{} {}",
                        word.gene_name,
                        word.pc,
                        word.format_word(format)
                    ))
                    .when(word.is_unknown_opcode(), |line| {
                        line.child(div().text_color(theme.warning_color).child(format!(
                            "{} {} {}",
                            GLYPH_WARNING, strings.unknown_opcode, word.decoded.opcode_raw
                        )))
                    })
                    .when(!word.is_unknown_opcode(), |line| {
                        line.child(word.mnemonic().unwrap_or(""))
                    })
                    .when(!descriptor_summary.is_empty(), move |line| {
                        line.child(
                            div()
                                .text_color(theme.gutter_foreground)
                                .child(descriptor_summary),
                        )
                    });
                let fields_len = fields.len();
                let list = uniform_list(
                    "vitagene-explorer-bitfield-list",
                    fields_len,
                    cx.processor(move |this, range: Range<usize>, _window, cx| {
                        let theme = this.theme.clone();
                        let format = this.model.number_format();
                        let selected_field = this.model.explorer().selected_bitfield();
                        let selected_word = this.model.selected_word_index();
                        let edit_state = this.model.edit_state().cloned();
                        let fields = fields.clone();
                        let mut rows_out = Vec::with_capacity(range.len());
                        for index in range {
                            let Some(field) = fields.get(index).cloned() else {
                                continue;
                            };
                            let is_selected = selected_word == Some(word_index)
                                && selected_field == Some(field.kind);
                            let marker = if is_selected {
                                EXPLORER_SELECTED_MARKER
                            } else {
                                " "
                            };
                            let is_editing = edit_state.as_ref().is_some_and(|state| {
                                state.word_index == word_index
                                    && state.target == WordEditTarget::BitField(field.kind)
                            });
                            let values = if is_editing {
                                format!(
                                    "{}_",
                                    edit_state
                                        .as_ref()
                                        .map(|state| state.buffer.as_str())
                                        .unwrap_or("")
                                )
                            } else {
                                format!(
                                    "{}  {}  dec {}  {}",
                                    field.value_for_format(format),
                                    field.hex,
                                    field.decimal,
                                    field.binary
                                )
                            };
                            let range_label = {
                                let (low, high) = field.bit_range();
                                format!("[{}:{}]", high.saturating_sub(1), low)
                            };
                            let signed = field
                                .signed_decimal
                                .as_ref()
                                .map(|signed| format!(" signed {signed}"))
                                .unwrap_or_default();
                            let field_kind = field.kind;
                            let row = div()
                                .id(("vitagene-explorer-bitfield-row", index))
                                .h(px(EXPLORER_ROW_HEIGHT_PX))
                                .w_full()
                                .px_2()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .cursor_pointer()
                                .when(is_selected, |row| row.bg(theme.selection_background))
                                .on_click(cx.listener(move |this, _event, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    if let Some(selection) =
                                        this.model.select_bitfield(word_index, field_kind)
                                    {
                                        cx.emit(ExplorerPanelEvent::SelectionChanged(selection));
                                    }
                                    cx.notify();
                                }))
                                .child(format!(
                                    "{marker} {} {range_label} {values}{signed}  {}",
                                    field.name, field.meaning
                                ))
                                .child(
                                    div()
                                        .id(("vitagene-explorer-field-edit", index))
                                        .px_1()
                                        .cursor_pointer()
                                        .text_color(theme.info_color)
                                        .child(EXPLORER_EDIT_GLYPH)
                                        .on_click(cx.listener(move |this, _event, window, cx| {
                                            window.focus(&this.focus_handle, cx);
                                            this.model.begin_field_edit(word_index, field_kind);
                                            cx.stop_propagation();
                                            cx.notify();
                                        })),
                                );
                            rows_out.push(row);
                        }
                        rows_out
                    }),
                )
                .flex_1()
                .w_full();

                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .overflow_hidden()
                    .child(explorer_section_header(
                        strings.bit_fields,
                        strings.bit_fields,
                        &theme,
                    ))
                    .child(word_line)
                    .child(list)
                    .into_any_element()
            }
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .overflow_hidden()
            .child(header)
            .child(body)
            .into_any_element()
    }
}

impl Focusable for ExplorerPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ExplorerPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let strings = ExplorerStrings::for_language(self.model.language());
        let theme = self.theme.clone();
        let focused = self.focus_handle.is_focused(window);
        let layout = self.model.layout();
        let language = self.model.language();

        let mut controls = div().flex().flex_row().items_center().gap_1();
        controls = controls.child(
            div()
                .id("vitagene-explorer-format")
                .px_1()
                .cursor_pointer()
                .child(format!(
                    "[{}]",
                    format_label(self.model.number_format(), strings)
                ))
                .on_click(cx.listener(|this, _event, _window, cx| {
                    this.model.cycle_number_format();
                    cx.notify();
                })),
        );
        for mode in ExplorerLayout::ALL {
            let active = layout == mode;
            controls = controls.child(
                div()
                    .id(("vitagene-explorer-layout", mode as usize))
                    .px_1()
                    .cursor_pointer()
                    .when(active, |item| {
                        item.bg(theme.selection_background)
                            .font_weight(FontWeight::BOLD)
                    })
                    .child(format!(
                        "{}{}",
                        if active {
                            EXPLORER_SELECTED_MARKER
                        } else {
                            " "
                        },
                        layout_label(mode, strings)
                    ))
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.model.set_layout(mode);
                        cx.notify();
                    })),
            );
        }

        let header = div()
            .h(px(EXPLORER_HEADER_HEIGHT_PX))
            .w_full()
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(theme.gutter_border)
            .bg(theme.gutter_background)
            .child(div().font_weight(FontWeight::BOLD).child(strings.title))
            .child(controls);

        let mut content = div().flex().flex_row().flex_1().w_full().overflow_hidden();
        if layout.shows(ExplorerView::Assembly) {
            content = content.child(self.render_assembly_section(strings, theme.clone(), cx));
        }
        if layout.shows(ExplorerView::RawWords) {
            content = content.child(self.render_raw_words_section(strings, theme.clone(), cx));
        }
        if layout.shows(ExplorerView::BitFields) {
            content = content.child(self.render_bitfields_section(strings, theme.clone(), cx));
        }

        let mut root = div()
            .id("vitagene-explorer-panel")
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme.background)
            .font_family(theme.font_family.clone())
            .text_size(px(DEFAULT_FONT_SIZE_PX))
            .text_color(theme.foreground)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .when(focused, |root| {
                root.border_1().border_color(theme.focus_ring_color)
            })
            .child(header)
            .child(content);

        if let Some(edit) = self.model.edit_state().cloned() {
            let target_label = match edit.target {
                WordEditTarget::RawWord => strings.editing_word.to_string(),
                WordEditTarget::BitField(field) => {
                    format!("{} {}", strings.editing_field, field.name())
                }
            };
            let edit_bar = div()
                .h(px(EXPLORER_FOOTER_HEIGHT_PX))
                .w_full()
                .px_2()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .border_t_1()
                .border_color(theme.gutter_border)
                .bg(theme.gutter_background)
                .child(format!(
                    "{} #{}: {}_",
                    target_label, edit.word_index, edit.buffer
                ))
                .child(
                    div()
                        .id("vitagene-explorer-edit-apply")
                        .px_1()
                        .cursor_pointer()
                        .text_color(theme.info_color)
                        .child(strings.apply)
                        .on_click(cx.listener(|this, _event, window, cx| {
                            window.focus(&this.focus_handle, cx);
                            let result = this.model.commit_edit();
                            cx.emit(ExplorerPanelEvent::EditCommitted(result));
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id("vitagene-explorer-edit-cancel")
                        .px_1()
                        .cursor_pointer()
                        .text_color(theme.info_color)
                        .child(strings.cancel)
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.model.cancel_edit();
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .text_color(theme.gutter_foreground)
                        .child(strings.edit_hint),
                );
            root = root.child(edit_bar);
        }

        if let Some(status) = self.model.status_text(language) {
            let is_error = self.model.last_error().is_some();
            root = root.child(
                div()
                    .h(px(EXPLORER_FOOTER_HEIGHT_PX))
                    .w_full()
                    .px_2()
                    .flex()
                    .flex_row()
                    .items_center()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .border_t_1()
                    .border_color(theme.gutter_border)
                    .bg(theme.gutter_background)
                    .when(is_error, |bar| bar.text_color(theme.error_color))
                    .child(status),
            );
        }

        root
    }
}
