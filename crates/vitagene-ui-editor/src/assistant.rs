//! Headless state and localized labels for editor IntelliSense popups.
//!
//! This module owns only UI-local presentation state for completion, hover,
//! signature help and definition/reference navigation. Semantic answers come
//! from `vitagene-genome-editor` (`CompletionSession`, `HoverProvider`); the
//! viewport never mutates the world, `SimBridge`, RNG or `state_hash`.

use std::ops::Range;

use vitagene_genome_editor::SourceSpan;
use vitagene_genome_editor::language::completion::{
    CompletionAcceptance, CompletionItem, CompletionItemKind, CompletionSession, CompletionTrigger,
    SelectionMove,
};
use vitagene_genome_editor::language::hover::{
    DefinitionLocation, HoverInfo, ReferenceKind, ReferenceLocation, SignatureHelp, SymbolKind,
};

use crate::theme::{EditorLanguage, GLYPH_WARNING};

/// Maximum visible rows in the completion popup before scrolling.
pub const COMPLETION_POPUP_MAX_ROWS: usize = 8;
/// Width of the completion/navigation popup in logical pixels.
pub const ASSISTANT_POPUP_WIDTH_PX: f32 = 380.0;
/// Height of one popup row in logical pixels.
pub const ASSISTANT_ROW_HEIGHT_PX: f32 = 18.0;
/// Gap between viewport edges and popups in logical pixels.
pub const ASSISTANT_POPUP_MARGIN_PX: f32 = 4.0;
/// Maximum rows rendered in the definition/reference picker.
pub const NAVIGATION_PICKER_MAX_ROWS: usize = 8;
/// Non-color selection marker used in popups.
pub const ASSISTANT_SELECTED_MARKER: &str = "›";
/// Non-color scroll indicators for list windows.
pub const ASSISTANT_MORE_ABOVE: &str = "▲";
pub const ASSISTANT_MORE_BELOW: &str = "▼";
/// Number of hover tooltip lines rendered before truncation.
pub const HOVER_MAX_LINES: usize = 12;

/// Localized labels rendered by the in-viewport assistant popups (EN/RU).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditorAssistantStrings {
    pub completion_title: &'static str,
    pub details: &'static str,
    pub kind_directive: &'static str,
    pub kind_keyword: &'static str,
    pub kind_gene: &'static str,
    pub kind_label: &'static str,
    pub kind_opcode: &'static str,
    pub kind_register: &'static str,
    pub kind_channel: &'static str,
    pub kind_scan_channel: &'static str,
    pub kind_value: &'static str,
    pub kind_constant: &'static str,
    pub kind_comparator: &'static str,
    pub kind_snippet: &'static str,
    pub signature_active: &'static str,
    pub signature_required: &'static str,
    pub signature_optional: &'static str,
    pub definitions_title: &'static str,
    pub references_title: &'static str,
    pub picker_hint: &'static str,
    pub no_definition: &'static str,
    pub no_references: &'static str,
    pub ambiguous_marker: &'static str,
    pub reference_label: &'static str,
    pub reference_gene_name: &'static str,
    pub reference_gene_index: &'static str,
    pub reference_gene_active: &'static str,
    pub reference_constant: &'static str,
}

impl EditorAssistantStrings {
    /// Labels for `language`.
    pub const fn for_language(language: EditorLanguage) -> Self {
        match language {
            EditorLanguage::En => Self {
                completion_title: "Completions",
                details: "Documentation",
                kind_directive: "directive",
                kind_keyword: "keyword",
                kind_gene: "gene",
                kind_label: "label",
                kind_opcode: "opcode",
                kind_register: "register",
                kind_channel: "channel",
                kind_scan_channel: "scan",
                kind_value: "value",
                kind_constant: "constant",
                kind_comparator: "comparator",
                kind_snippet: "snippet",
                signature_active: "active",
                signature_required: "required",
                signature_optional: "optional",
                definitions_title: "Definitions",
                references_title: "References",
                picker_hint: "Enter — go, Esc — close",
                no_definition: "No definition found at the caret.",
                no_references: "No references found at the caret.",
                ambiguous_marker: "ambiguous",
                reference_label: "label",
                reference_gene_name: "gene",
                reference_gene_index: "gene index",
                reference_gene_active: "gene active",
                reference_constant: "constant",
            },
            EditorLanguage::Ru => Self {
                completion_title: "Автодополнение",
                details: "Документация",
                kind_directive: "директива",
                kind_keyword: "ключевое слово",
                kind_gene: "ген",
                kind_label: "метка",
                kind_opcode: "опкод",
                kind_register: "регистр",
                kind_channel: "канал",
                kind_scan_channel: "скан",
                kind_value: "значение",
                kind_constant: "константа",
                kind_comparator: "компаратор",
                kind_snippet: "сниппет",
                signature_active: "активный",
                signature_required: "обязательный",
                signature_optional: "необязательный",
                definitions_title: "Определения",
                references_title: "Ссылки",
                picker_hint: "Enter — перейти, Esc — закрыть",
                no_definition: "В позиции курсора определение не найдено.",
                no_references: "В позиции курсора ссылки не найдены.",
                ambiguous_marker: "неоднозначно",
                reference_label: "метка",
                reference_gene_name: "ген",
                reference_gene_index: "индекс гена",
                reference_gene_active: "активный ген",
                reference_constant: "константа",
            },
        }
    }

    /// Localized label for a completion item kind.
    pub const fn completion_kind_label(self, kind: CompletionItemKind) -> &'static str {
        match kind {
            CompletionItemKind::Directive => self.kind_directive,
            CompletionItemKind::Keyword => self.kind_keyword,
            CompletionItemKind::Gene => self.kind_gene,
            CompletionItemKind::Label => self.kind_label,
            CompletionItemKind::Opcode => self.kind_opcode,
            CompletionItemKind::Register => self.kind_register,
            CompletionItemKind::Channel => self.kind_channel,
            CompletionItemKind::ScanChannel => self.kind_scan_channel,
            CompletionItemKind::Value => self.kind_value,
            CompletionItemKind::Constant => self.kind_constant,
            CompletionItemKind::Comparator => self.kind_comparator,
            CompletionItemKind::Snippet => self.kind_snippet,
        }
    }

    /// Localized label for a hovered/navigated symbol kind.
    pub const fn symbol_kind_label(self, kind: SymbolKind) -> &'static str {
        match kind {
            SymbolKind::Opcode => self.kind_opcode,
            SymbolKind::Register => self.kind_register,
            SymbolKind::Channel => self.kind_channel,
            SymbolKind::ScanChannel => self.kind_scan_channel,
            SymbolKind::Gene => self.kind_gene,
            SymbolKind::Label => self.kind_label,
            SymbolKind::GeneActive => self.reference_gene_active,
            SymbolKind::Number => self.kind_value,
            SymbolKind::Directive => self.kind_directive,
            SymbolKind::Keyword => self.kind_keyword,
            SymbolKind::Constant => self.kind_constant,
            SymbolKind::Unknown => self.kind_value,
        }
    }

    /// Localized label for a reference occurrence kind.
    pub const fn reference_kind_label(self, kind: ReferenceKind) -> &'static str {
        match kind {
            ReferenceKind::Label => self.reference_label,
            ReferenceKind::GeneName => self.reference_gene_name,
            ReferenceKind::GeneIndex => self.reference_gene_index,
            ReferenceKind::GeneActive => self.reference_gene_active,
            ReferenceKind::Constant => self.reference_constant,
        }
    }
}

/// Non-color glyph for a completion item kind.
pub const fn completion_kind_glyph(kind: CompletionItemKind) -> &'static str {
    match kind {
        CompletionItemKind::Directive => "§",
        CompletionItemKind::Keyword => "◇",
        CompletionItemKind::Gene => "G",
        CompletionItemKind::Label => "L",
        CompletionItemKind::Opcode => "»",
        CompletionItemKind::Register => "R",
        CompletionItemKind::Channel => "C",
        CompletionItemKind::ScanChannel => "S",
        CompletionItemKind::Value => "#",
        CompletionItemKind::Constant => "K",
        CompletionItemKind::Comparator => "~",
        CompletionItemKind::Snippet => "✎",
    }
}

/// Non-color glyph for a symbol kind.
pub const fn symbol_kind_glyph(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::Opcode => "»",
        SymbolKind::Register => "R",
        SymbolKind::Channel => "C",
        SymbolKind::ScanChannel => "S",
        SymbolKind::Gene => "G",
        SymbolKind::Label => "L",
        SymbolKind::GeneActive => "A",
        SymbolKind::Number => "#",
        SymbolKind::Directive => "§",
        SymbolKind::Keyword => "◇",
        SymbolKind::Constant => "K",
        SymbolKind::Unknown => "?",
    }
}

/// Active completion popup state anchored in the viewport.
#[derive(Debug, Clone)]
pub struct CompletionPopupState {
    pub session: CompletionSession,
    pub trigger: CompletionTrigger,
    pub window_start: usize,
}

impl CompletionPopupState {
    /// Create popup state around a session.
    pub fn new(mut session: CompletionSession, trigger: CompletionTrigger) -> Self {
        session.set_page_size(COMPLETION_POPUP_MAX_ROWS);
        let mut state = Self {
            session,
            trigger,
            window_start: 0,
        };
        state.sync_window();
        state
    }

    /// True while the session has visible candidates.
    pub fn is_active(&self) -> bool {
        self.session.is_active() && !self.session.items().is_empty()
    }

    /// Visible candidate slice.
    pub fn items(&self) -> &[CompletionItem] {
        self.session.items()
    }

    /// Selected item index.
    pub fn selected_index(&self) -> usize {
        self.session.selected_index()
    }

    /// Selected item.
    pub fn selected_item(&self) -> Option<&CompletionItem> {
        self.session.selected_item()
    }

    /// Move selection and keep the window scrolled to the selected row.
    pub fn move_selection(&mut self, motion: SelectionMove) {
        self.session.move_selection(motion);
        self.sync_window();
    }

    /// Select an explicit item index and keep it inside the scroll window.
    pub fn select_index(&mut self, index: usize) {
        self.session.select(index);
        self.sync_window();
    }

    /// Update filter text and reset window start.
    pub fn update_filter(&mut self, filter: impl Into<String>) {
        self.session.update_filter(filter);
        self.window_start = 0;
        self.sync_window();
    }

    /// Accept the selected item.
    pub fn accept(&self) -> Option<CompletionAcceptance> {
        if !self.is_active() {
            return None;
        }
        self.session.accept()
    }

    /// Cancel the session.
    pub fn cancel(&mut self) {
        self.session.cancel();
        self.window_start = 0;
    }

    /// Visible row range within `items()` for the current scroll window.
    pub fn visible_range(&self) -> Range<usize> {
        let len = self.session.items().len();
        let rows = COMPLETION_POPUP_MAX_ROWS.min(len);
        let start = self.window_start.min(len.saturating_sub(rows));
        start..(start + rows).min(len)
    }

    /// Scroll indicators `(more_above, more_below)` for the visible window.
    pub fn more_flags(&self) -> (bool, bool) {
        let range = self.visible_range();
        (range.start > 0, range.end < self.session.items().len())
    }

    fn sync_window(&mut self) {
        let len = self.session.items().len();
        if len == 0 {
            self.window_start = 0;
            return;
        }
        let rows = COMPLETION_POPUP_MAX_ROWS.min(len);
        let selected = self.session.selected_index().min(len - 1);
        if selected < self.window_start {
            self.window_start = selected;
        } else if selected >= self.window_start + rows {
            self.window_start = selected + 1 - rows;
        }
        self.window_start = self.window_start.min(len.saturating_sub(rows));
    }
}

/// Active hover tooltip state.
#[derive(Debug, Clone)]
pub struct HoverState {
    pub info: HoverInfo,
}

/// One line of simplified markdown/plain hover text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverTextLine {
    pub text: String,
    pub heading: bool,
}

/// Split hover markdown into deterministic plain lines (headings marked,
/// inline `**`/backticks stripped; no HTML or nested layout).
pub fn hover_markdown_lines(markdown: &str) -> Vec<HoverTextLine> {
    let mut lines = Vec::new();
    for raw in markdown.lines() {
        let trimmed = raw.trim_end();
        if trimmed.is_empty() {
            continue;
        }
        let (heading, content) = if let Some(rest) = trimmed.strip_prefix('#') {
            (true, rest.trim_start_matches('#').trim())
        } else {
            (false, trimmed)
        };
        let text = content.replace("**", "").replace('`', "");
        if text.is_empty() {
            continue;
        }
        lines.push(HoverTextLine { text, heading });
        if lines.len() >= HOVER_MAX_LINES {
            break;
        }
    }
    lines
}

/// Kind badge carried by a navigation picker row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavigationEntryKind {
    Symbol(SymbolKind),
    Reference(ReferenceKind),
}

/// One row of the definition/reference picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavigationEntry {
    pub span: SourceSpan,
    pub line: usize,
    pub column: usize,
    pub name: String,
    pub preview: String,
    pub kind: NavigationEntryKind,
    pub ambiguous: bool,
}

/// What the navigation picker lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavigationPickerKind {
    Definitions,
    References,
}

/// Definition/reference picker state anchored in the viewport.
#[derive(Debug, Clone)]
pub struct NavigationPickerState {
    pub kind: NavigationPickerKind,
    pub entries: Vec<NavigationEntry>,
    pub selected: usize,
    pub window_start: usize,
}

impl NavigationPickerState {
    /// Build a picker from definitions.
    pub fn from_definitions(definitions: Vec<DefinitionLocation>, source: &str) -> Self {
        let entries = definitions
            .into_iter()
            .map(|location| NavigationEntry {
                span: location.span,
                line: location.line,
                column: location.column,
                preview: preview_for_span(source, location.span),
                name: location.name,
                kind: NavigationEntryKind::Symbol(location.kind),
                ambiguous: location.ambiguous,
            })
            .collect();
        Self {
            kind: NavigationPickerKind::Definitions,
            entries,
            selected: 0,
            window_start: 0,
        }
    }

    /// Build a picker from reference occurrences.
    pub fn from_references(references: Vec<ReferenceLocation>, source: &str) -> Self {
        let entries = references
            .into_iter()
            .map(|location| NavigationEntry {
                span: location.span,
                line: location.line,
                column: location.column,
                preview: preview_for_span(source, location.span),
                name: location.name,
                kind: NavigationEntryKind::Reference(location.kind),
                ambiguous: location.ambiguous,
            })
            .collect();
        Self {
            kind: NavigationPickerKind::References,
            entries,
            selected: 0,
            window_start: 0,
        }
    }

    /// Selected entry.
    pub fn selected_entry(&self) -> Option<&NavigationEntry> {
        self.entries.get(self.selected)
    }

    /// Move selection with wrapping and keep the visible window scrolled.
    pub fn move_selection(&mut self, delta: isize) {
        let len = self.entries.len();
        if len == 0 {
            self.selected = 0;
            self.window_start = 0;
            return;
        }
        let current = self.selected.min(len - 1) as isize;
        let next = (current + delta).rem_euclid(len as isize) as usize;
        self.selected = next;
        let rows = NAVIGATION_PICKER_MAX_ROWS.min(len);
        if next < self.window_start {
            self.window_start = next;
        } else if next >= self.window_start + rows {
            self.window_start = next + 1 - rows;
        }
        self.window_start = self.window_start.min(len.saturating_sub(rows));
    }

    /// Visible row range for the current scroll window.
    pub fn visible_range(&self) -> Range<usize> {
        let len = self.entries.len();
        let rows = NAVIGATION_PICKER_MAX_ROWS.min(len);
        let start = self.window_start.min(len.saturating_sub(rows));
        start..(start + rows).min(len)
    }

    /// Scroll indicators `(more_above, more_below)`.
    pub fn more_flags(&self) -> (bool, bool) {
        let range = self.visible_range();
        (range.start > 0, range.end < self.entries.len())
    }
}

fn preview_for_span(source: &str, span: SourceSpan) -> String {
    let start = span.start.min(source.len());
    let line_start = source[..start].rfind('\n').map_or(0, |index| index + 1);
    let line_end = source[start..]
        .find('\n')
        .map_or(source.len(), |index| start + index);
    let mut preview = source[line_start..line_end].trim().to_string();
    const MAX_PREVIEW_CHARS: usize = 72;
    if preview.chars().count() > MAX_PREVIEW_CHARS {
        preview = preview.chars().take(MAX_PREVIEW_CHARS).collect::<String>() + "…";
    }
    preview
}

/// Honest non-color assistant notice (EN/RU via strings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssistantNotice {
    NoDefinition,
    NoReferences,
}

impl AssistantNotice {
    /// Localized notice text with a non-color warning glyph.
    pub fn message(self, strings: EditorAssistantStrings) -> String {
        let text = match self {
            AssistantNotice::NoDefinition => strings.no_definition,
            AssistantNotice::NoReferences => strings.no_references,
        };
        format!("{GLYPH_WARNING} {text}")
    }
}

/// Signature help state kept in sync with the caret.
#[derive(Debug, Clone)]
pub struct SignatureState {
    pub help: SignatureHelp,
}
