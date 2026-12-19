//! Deterministic Problems panel model and GPUI widget (VIT-129).
//!
//! The model turns editor-core diagnostics into sorted, filterable entries
//! with explicit structural/runtime categories, non-color severity glyphs and
//! labels, keyboard navigation, jump targets and a quick-fix picker. The GPUI
//! widget renders the same model with a virtualized `uniform_list` and exposes
//! keyboard navigation and row clicks. Nothing here mutates the document or
//! the simulation world.

use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    App, Context, FocusHandle, Focusable, FontWeight, IntoElement, KeyDownEvent, Render, Window,
    div, px, uniform_list,
};
use vitagene_genome_editor::language::diagnostics::DiagnosticSource;
use vitagene_genome_editor::syntax::LineIndex;
use vitagene_genome_editor::{
    Diagnostic, DiagnosticCategory, DiagnosticSeverity, QuickFix, Selection, SourceSpan,
    diagnostic_category, quick_fixes_for_diagnostic, quick_fixes_for_source,
};

use crate::model::EditorViewModel;
use crate::theme::{
    DEFAULT_FONT_SIZE_PX, EditorLanguage, EditorStrings, EditorTheme, GLYPH_ERROR, GLYPH_QUICK_FIX,
    GLYPH_WARNING,
};

/// Height of one problem row in logical pixels.
pub const PROBLEM_ROW_HEIGHT_PX: f32 = 22.0;
/// Panel header height in logical pixels.
pub const PROBLEMS_HEADER_HEIGHT_PX: f32 = 28.0;

/// Localized Problems panel labels (EN/RU), compatible with [`EditorLanguage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProblemsStrings {
    /// Panel title.
    pub title: &'static str,
    /// Empty state when there are no diagnostics.
    pub no_problems: &'static str,
    /// Empty state when a filter hides every diagnostic.
    pub no_matches: &'static str,
    /// Errors count label.
    pub errors: &'static str,
    /// Warnings count label.
    pub warnings: &'static str,
    /// Informational count label.
    pub info: &'static str,
    /// Structural category label.
    pub structural: &'static str,
    /// Runtime category label.
    pub runtime: &'static str,
    /// Informational category label.
    pub informational: &'static str,
    /// Quick-fix availability marker text.
    pub quick_fix_available: &'static str,
    /// Quick-fix picker heading.
    pub quick_fixes: &'static str,
    /// Requires-review safety marker.
    pub review: &'static str,
}

impl ProblemsStrings {
    /// Return EN/RU labels for `language`.
    pub const fn for_language(language: EditorLanguage) -> Self {
        match language {
            EditorLanguage::En => Self {
                title: "Problems",
                no_problems: "No problems",
                no_matches: "No matching problems",
                errors: "Errors",
                warnings: "Warnings",
                info: "Info",
                structural: "Structural",
                runtime: "Runtime",
                informational: "Info",
                quick_fix_available: "quick fix",
                quick_fixes: "Quick fixes",
                review: "review",
            },
            EditorLanguage::Ru => Self {
                title: "Проблемы",
                no_problems: "Проблем нет",
                no_matches: "Нет подходящих проблем",
                errors: "Ошибки",
                warnings: "Предупреждения",
                info: "Инфо",
                structural: "Структурная",
                runtime: "Runtime",
                informational: "Инфо",
                quick_fix_available: "есть исправление",
                quick_fixes: "Быстрые исправления",
                review: "проверить",
            },
        }
    }

    /// EditorStrings-compatible severity labels for shared host legends.
    pub const fn editor_strings(language: EditorLanguage) -> EditorStrings {
        EditorStrings::for_language(language)
    }
}

/// Filter applied to Problems entries.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProblemsFilter {
    /// Only show this severity, or all when `None`.
    pub severity: Option<DiagnosticSeverity>,
    /// Only show this category, or all when `None`.
    pub category: Option<DiagnosticCategory>,
    /// Case-insensitive substring over message/code/source.
    pub query: String,
}

impl ProblemsFilter {
    /// Empty filter (all entries visible).
    pub fn new() -> Self {
        Self::default()
    }

    /// True when no filter constraint is active.
    pub fn is_empty(&self) -> bool {
        self.severity.is_none() && self.category.is_none() && self.query.trim().is_empty()
    }

    /// True when `entry` matches the active constraints.
    pub fn matches(&self, entry: &ProblemEntry) -> bool {
        if let Some(severity) = self.severity
            && entry.severity != severity
        {
            return false;
        }
        if let Some(category) = self.category
            && entry.category != category
        {
            return false;
        }
        let query = self.query.trim().to_lowercase();
        if query.is_empty() {
            return true;
        }
        if entry.message.to_lowercase().contains(&query) {
            return true;
        }
        if entry
            .code
            .is_some_and(|code| code.to_lowercase().contains(&query))
        {
            return true;
        }
        if entry
            .severity_label(EditorLanguage::En)
            .to_lowercase()
            .contains(&query)
            || entry
                .severity_label(EditorLanguage::Ru)
                .to_lowercase()
                .contains(&query)
        {
            return true;
        }
        if entry.category.as_str().contains(&query) {
            return true;
        }
        match entry.source {
            DiagnosticSource::Editor => "editor".contains(&query),
            DiagnosticSource::Syntax => "syntax".contains(&query),
            DiagnosticSource::Assembler => "assembler".contains(&query),
            DiagnosticSource::Validation => "validation".contains(&query),
        }
    }
}

/// Counts in the Problems panel (always over all diagnostics, not filtered).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProblemCounts {
    /// Error diagnostics.
    pub errors: usize,
    /// Warning diagnostics.
    pub warnings: usize,
    /// Informational diagnostics.
    pub informational: usize,
    /// Structural errors.
    pub structural: usize,
    /// Runtime warnings.
    pub runtime: usize,
}

impl ProblemCounts {
    /// Total number of diagnostics.
    pub const fn total(self) -> usize {
        self.errors + self.warnings + self.informational
    }
}

/// One Problems entry derived from a [`Diagnostic`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemEntry {
    /// Index of the diagnostic in the slice used to build the model.
    pub diagnostic_index: usize,
    /// Original diagnostic (span/code/source/message).
    pub diagnostic: Diagnostic,
    /// Structural/runtime category.
    pub category: DiagnosticCategory,
    /// Severity.
    pub severity: DiagnosticSeverity,
    /// Diagnostic origin.
    pub source: DiagnosticSource,
    /// Stable code string, if known.
    pub code: Option<&'static str>,
    /// Message text.
    pub message: String,
    /// 1-based line of the diagnostic start.
    pub line: usize,
    /// 1-based column of the diagnostic start.
    pub column: usize,
    /// 1-based end line.
    pub end_line: usize,
    /// 1-based end column.
    pub end_column: usize,
    /// Non-color severity glyph.
    pub glyph: &'static str,
    /// True when a guard-verified quick fix is available.
    pub quick_fix_available: bool,
    /// Number of guard-verified quick fixes for this diagnostic.
    pub quick_fix_count: usize,
}

impl ProblemEntry {
    /// Non-color severity glyph (mirrors the viewport gutter glyphs).
    pub const fn severity_glyph(&self) -> &'static str {
        self.glyph
    }

    /// Localized severity label (text duplicate of glyph/color).
    pub const fn severity_label(&self, language: EditorLanguage) -> &'static str {
        match (self.severity, language) {
            (DiagnosticSeverity::Error, EditorLanguage::En) => "Error",
            (DiagnosticSeverity::Warning, EditorLanguage::En) => "Warning",
            (DiagnosticSeverity::Info, EditorLanguage::En) => "Info",
            (DiagnosticSeverity::Error, EditorLanguage::Ru) => "Ошибка",
            (DiagnosticSeverity::Warning, EditorLanguage::Ru) => "Предупреждение",
            (DiagnosticSeverity::Info, EditorLanguage::Ru) => "Инфо",
        }
    }

    /// Localized category label (structural vs runtime).
    pub const fn category_label(&self, language: EditorLanguage) -> &'static str {
        let strings = ProblemsStrings::for_language(language);
        match self.category {
            DiagnosticCategory::Structural => strings.structural,
            DiagnosticCategory::Runtime => strings.runtime,
            DiagnosticCategory::Informational => strings.informational,
        }
    }

    /// `line:column` location label.
    pub fn location_label(&self) -> String {
        format!("{}:{}", self.line, self.column)
    }
}

/// Selection/jump target exposed to the host editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemSelection {
    /// Diagnostic index in the model's input diagnostics slice.
    pub diagnostic_index: usize,
    /// Selected diagnostic.
    pub diagnostic: Diagnostic,
    /// Target source span.
    pub span: SourceSpan,
    /// 1-based start line.
    pub line: usize,
    /// 1-based start column.
    pub column: usize,
    /// Structural/runtime category.
    pub category: DiagnosticCategory,
    /// Severity.
    pub severity: DiagnosticSeverity,
}

/// Keyboard keys handled by the Problems panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProblemsKey {
    /// Move selection up.
    Up,
    /// Move selection down.
    Down,
    /// Select first entry / first fix.
    Home,
    /// Select last entry / last fix.
    End,
    /// Activate selected entry or accept selected quick fix.
    Enter,
    /// Dismiss quick-fix picker / pending action.
    Escape,
}

/// Result of a Problems panel keyboard action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProblemsAction {
    /// Nothing handled.
    None,
    /// Selection index changed.
    SelectionChanged,
    /// Selected problem was activated (jump target + optional picker).
    Activate(ProblemSelection),
    /// Quick-fix picker selection changed.
    QuickFixSelectionChanged,
    /// Selected quick fix was accepted.
    AcceptQuickFix(QuickFix),
    /// Picker or pending action was dismissed.
    Dismissed,
}

/// Data-level quick-fix picker for the selected diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QuickFixPicker {
    open: bool,
    fixes: Vec<QuickFix>,
    selected: usize,
    diagnostic_index: Option<usize>,
}

impl QuickFixPicker {
    /// Closed, empty picker.
    pub fn new() -> Self {
        Self::default()
    }

    /// True while the picker is open.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Available fixes.
    pub fn fixes(&self) -> &[QuickFix] {
        &self.fixes
    }

    /// Selected fix index.
    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// Selected fix, if any.
    pub fn selected_fix(&self) -> Option<&QuickFix> {
        self.fixes.get(self.selected)
    }

    /// Diagnostic index the picker belongs to.
    pub fn diagnostic_index(&self) -> Option<usize> {
        self.diagnostic_index
    }

    /// Open the picker for a diagnostic; rejects an empty fix list.
    pub fn open(&mut self, diagnostic_index: usize, fixes: Vec<QuickFix>) -> bool {
        if fixes.is_empty() {
            self.close();
            return false;
        }
        self.open = true;
        self.fixes = fixes;
        self.selected = 0;
        self.diagnostic_index = Some(diagnostic_index);
        true
    }

    /// Close the picker and clear its list.
    pub fn close(&mut self) -> bool {
        let was_open = self.open;
        self.open = false;
        self.fixes.clear();
        self.selected = 0;
        self.diagnostic_index = None;
        was_open
    }

    /// Select a fix by index.
    pub fn select(&mut self, index: usize) -> bool {
        if index < self.fixes.len() {
            self.selected = index;
            true
        } else {
            false
        }
    }

    /// Move to the next fix (clamped).
    pub fn select_next(&mut self) -> bool {
        if !self.open || self.fixes.is_empty() {
            return false;
        }
        let next = (self.selected + 1).min(self.fixes.len() - 1);
        let changed = next != self.selected;
        self.selected = next;
        changed
    }

    /// Move to the previous fix (clamped).
    pub fn select_previous(&mut self) -> bool {
        if !self.open || self.fixes.is_empty() {
            return false;
        }
        let next = self.selected.saturating_sub(1);
        let changed = next != self.selected;
        self.selected = next;
        changed
    }

    /// Accept the selected fix and close the picker.
    pub fn accept(&mut self) -> Option<QuickFix> {
        let fix = self.selected_fix().cloned()?;
        self.close();
        Some(fix)
    }
}

/// Deterministic Problems panel model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemsModel {
    source: String,
    entries: Vec<ProblemEntry>,
    visible: Vec<ProblemEntry>,
    filter: ProblemsFilter,
    selected: Option<usize>,
    picker: QuickFixPicker,
    language: EditorLanguage,
    pending_jump: Option<ProblemSelection>,
    counts: ProblemCounts,
}

impl Default for ProblemsModel {
    fn default() -> Self {
        Self::new("", &[])
    }
}

impl ProblemsModel {
    /// Build a model from assembly source and diagnostics.
    pub fn new(source: impl Into<String>, diagnostics: &[Diagnostic]) -> Self {
        let source = source.into();
        let mut model = Self {
            source,
            entries: Vec::new(),
            visible: Vec::new(),
            filter: ProblemsFilter::default(),
            selected: None,
            picker: QuickFixPicker::new(),
            language: EditorLanguage::default(),
            pending_jump: None,
            counts: ProblemCounts::default(),
        };
        model.rebuild(diagnostics);
        model
    }

    /// Alias of [`ProblemsModel::new`].
    pub fn from_diagnostics(source: &str, diagnostics: &[Diagnostic]) -> Self {
        Self::new(source, diagnostics)
    }

    /// Build a model from an [`EditorViewModel`].
    pub fn from_view_model(model: &EditorViewModel) -> Self {
        Self::new(model.source(), model.diagnostics())
    }

    /// Replace source and diagnostics, preserving filter/language.
    pub fn update(&mut self, source: &str, diagnostics: &[Diagnostic]) {
        self.source.clear();
        self.source.push_str(source);
        self.rebuild(diagnostics);
    }

    /// Refresh from an [`EditorViewModel`].
    pub fn update_from_view_model(&mut self, model: &EditorViewModel) {
        self.update(model.source(), model.diagnostics());
    }

    /// Source text the entries were built against.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// All entries in deterministic sorted order.
    pub fn entries(&self) -> &[ProblemEntry] {
        &self.entries
    }

    /// Entries passing the active filter, preserving sorted order.
    pub fn visible_entries(&self) -> &[ProblemEntry] {
        &self.visible
    }

    /// Current filter.
    pub fn filter(&self) -> &ProblemsFilter {
        &self.filter
    }

    /// Replace the filter and reset selection to the first visible entry.
    pub fn set_filter(&mut self, filter: ProblemsFilter) {
        self.filter = filter;
        self.selected = if self.visible.is_empty() {
            None
        } else {
            Some(0)
        };
        self.picker.close();
        self.rebuild_visible();
    }

    /// Clear the filter.
    pub fn clear_filter(&mut self) {
        self.set_filter(ProblemsFilter::default());
    }

    /// Counts over all entries.
    pub fn counts(&self) -> ProblemCounts {
        self.counts
    }

    /// UI language.
    pub fn language(&self) -> EditorLanguage {
        self.language
    }

    /// Change UI language.
    pub fn set_language(&mut self, language: EditorLanguage) {
        self.language = language;
    }

    /// Selected index in the visible list.
    pub fn selected_index(&self) -> Option<usize> {
        self.selected
    }

    /// Selected entry.
    pub fn selected_entry(&self) -> Option<&ProblemEntry> {
        self.selected.and_then(|index| self.visible.get(index))
    }

    /// Select a visible index.
    pub fn select(&mut self, index: usize) -> bool {
        if index < self.visible.len() {
            self.selected = Some(index);
            true
        } else {
            false
        }
    }

    /// Select the first visible entry.
    pub fn select_first(&mut self) -> bool {
        if self.visible.is_empty() {
            false
        } else {
            self.selected = Some(0);
            true
        }
    }

    /// Select the last visible entry.
    pub fn select_last(&mut self) -> bool {
        if self.visible.is_empty() {
            false
        } else {
            self.selected = Some(self.visible.len() - 1);
            true
        }
    }

    /// Move selection down (clamped).
    pub fn select_next(&mut self) -> bool {
        let Some(current) = self.selected else {
            return self.select_first();
        };
        if self.visible.is_empty() {
            return false;
        }
        let next = (current + 1).min(self.visible.len() - 1);
        let changed = next != current;
        self.selected = Some(next);
        changed
    }

    /// Move selection up (clamped).
    pub fn select_previous(&mut self) -> bool {
        let Some(current) = self.selected else {
            return false;
        };
        let next = current.saturating_sub(1);
        let changed = next != current;
        self.selected = Some(next);
        changed
    }

    /// Click/select an entry and return its jump target.
    pub fn click_entry(&mut self, index: usize) -> Option<ProblemSelection> {
        if !self.select(index) {
            return None;
        }
        let selection = self.jump_for_selected()?;
        self.pending_jump = Some(selection.clone());
        Some(selection)
    }

    /// Jump target for the selected entry.
    pub fn jump_for_selected(&self) -> Option<ProblemSelection> {
        let entry = self.selected_entry()?;
        Some(ProblemSelection {
            diagnostic_index: entry.diagnostic_index,
            diagnostic: entry.diagnostic.clone(),
            span: entry.diagnostic.span,
            line: entry.line,
            column: entry.column,
            category: entry.category,
            severity: entry.severity,
        })
    }

    /// Take and clear the pending jump target.
    pub fn take_pending_jump(&mut self) -> Option<ProblemSelection> {
        self.pending_jump.take()
    }

    /// Quick fixes available for the selected diagnostic.
    pub fn quick_fixes_for_selected(&self) -> Vec<QuickFix> {
        let Some(entry) = self.selected_entry() else {
            return Vec::new();
        };
        if entry.severity != DiagnosticSeverity::Error {
            return Vec::new();
        }
        quick_fixes_for_diagnostic(&self.source, &entry.diagnostic)
    }

    /// Open the quick-fix picker for the selected diagnostic.
    pub fn open_quick_fix_picker(&mut self) -> bool {
        let Some(entry) = self.selected_entry() else {
            return false;
        };
        let fixes = self.quick_fixes_for_selected();
        self.picker.open(entry.diagnostic_index, fixes)
    }

    /// Quick-fix picker state.
    pub fn picker(&self) -> &QuickFixPicker {
        &self.picker
    }

    /// Accept the picker's selected fix and close the picker.
    pub fn picker_accept(&mut self) -> Option<QuickFix> {
        self.picker.accept()
    }

    /// Cancel/close the quick-fix picker.
    pub fn picker_cancel(&mut self) -> bool {
        self.picker.close()
    }

    /// Empty-state message for the current model.
    pub fn empty_message(&self, strings: ProblemsStrings) -> &'static str {
        if self.entries.is_empty() {
            strings.no_problems
        } else {
            strings.no_matches
        }
    }

    /// True when all entries are hidden by a filter.
    pub fn is_filter_empty(&self) -> bool {
        self.entries.is_empty() || self.visible.is_empty()
    }

    /// Handle one Problems keyboard key.
    pub fn handle_key(&mut self, key: ProblemsKey) -> ProblemsAction {
        if self.picker.is_open() {
            return match key {
                ProblemsKey::Up => {
                    self.picker.select_previous();
                    ProblemsAction::QuickFixSelectionChanged
                }
                ProblemsKey::Down => {
                    self.picker.select_next();
                    ProblemsAction::QuickFixSelectionChanged
                }
                ProblemsKey::Home => {
                    self.picker.select(0);
                    ProblemsAction::QuickFixSelectionChanged
                }
                ProblemsKey::End => {
                    let last = self.picker.fixes.len().saturating_sub(1);
                    self.picker.select(last);
                    ProblemsAction::QuickFixSelectionChanged
                }
                ProblemsKey::Enter => match self.picker.accept() {
                    Some(fix) => ProblemsAction::AcceptQuickFix(fix),
                    None => ProblemsAction::Dismissed,
                },
                ProblemsKey::Escape => {
                    self.picker.close();
                    ProblemsAction::Dismissed
                }
            };
        }
        match key {
            ProblemsKey::Up => {
                if self.select_previous() {
                    ProblemsAction::SelectionChanged
                } else {
                    ProblemsAction::None
                }
            }
            ProblemsKey::Down => {
                if self.select_next() {
                    ProblemsAction::SelectionChanged
                } else {
                    ProblemsAction::None
                }
            }
            ProblemsKey::Home => {
                if self.select_first() {
                    ProblemsAction::SelectionChanged
                } else {
                    ProblemsAction::None
                }
            }
            ProblemsKey::End => {
                if self.select_last() {
                    ProblemsAction::SelectionChanged
                } else {
                    ProblemsAction::None
                }
            }
            ProblemsKey::Enter => {
                let Some(selection) = self.jump_for_selected() else {
                    return ProblemsAction::None;
                };
                self.pending_jump = Some(selection.clone());
                if !self.quick_fixes_for_selected().is_empty() {
                    self.open_quick_fix_picker();
                }
                ProblemsAction::Activate(selection)
            }
            ProblemsKey::Escape => {
                if self.pending_jump.take().is_some() {
                    ProblemsAction::Dismissed
                } else {
                    ProblemsAction::None
                }
            }
        }
    }

    fn rebuild(&mut self, diagnostics: &[Diagnostic]) {
        let line_index = LineIndex::new(&self.source);
        let all_fixes = if diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == DiagnosticSeverity::Error)
        {
            quick_fixes_for_source(&self.source)
        } else {
            Vec::new()
        };
        let mut entries = Vec::with_capacity(diagnostics.len());
        let mut counts = ProblemCounts::default();
        for (diagnostic_index, diagnostic) in diagnostics.iter().enumerate() {
            let start = line_index.position(&self.source, diagnostic.span.start);
            let end = line_index.position(&self.source, diagnostic.span.end);
            let category = diagnostic_category(diagnostic);
            let (quick_fix_count, quick_fix_available) =
                if diagnostic.severity == DiagnosticSeverity::Error {
                    let matching = all_fixes
                        .iter()
                        .filter(|fix| fix_matches_diagnostic(fix, diagnostic))
                        .count();
                    (matching, matching > 0)
                } else {
                    (0, false)
                };
            let entry = ProblemEntry {
                diagnostic_index,
                diagnostic: diagnostic.clone(),
                category,
                severity: diagnostic.severity,
                source: diagnostic.source,
                code: diagnostic.code_str(),
                message: diagnostic.message.clone(),
                line: start.line,
                column: start.column,
                end_line: end.line,
                end_column: end.column,
                glyph: glyph_for_severity(diagnostic.severity),
                quick_fix_available,
                quick_fix_count,
            };
            match diagnostic.severity {
                DiagnosticSeverity::Error => counts.errors += 1,
                DiagnosticSeverity::Warning => counts.warnings += 1,
                DiagnosticSeverity::Info => counts.informational += 1,
            }
            match category {
                DiagnosticCategory::Structural => counts.structural += 1,
                DiagnosticCategory::Runtime => counts.runtime += 1,
                DiagnosticCategory::Informational => {}
            }
            entries.push(entry);
        }
        entries.sort_by(compare_entries);
        self.entries = entries;
        self.counts = counts;
        self.picker.close();
        self.pending_jump = None;
        self.rebuild_visible();
    }

    fn rebuild_visible(&mut self) {
        self.visible = self
            .entries
            .iter()
            .filter(|entry| self.filter.matches(entry))
            .cloned()
            .collect();
        if self.visible.is_empty() {
            self.selected = None;
            self.picker.close();
        } else {
            self.selected = Some(
                self.selected
                    .map_or(0, |selected| selected.min(self.visible.len() - 1)),
            );
        }
    }
}

fn fix_matches_diagnostic(fix: &QuickFix, diagnostic: &Diagnostic) -> bool {
    spans_overlap(fix.target_span, diagnostic.span)
        || fix
            .edits
            .iter()
            .any(|edit| spans_overlap(edit.range, diagnostic.span))
}

fn spans_overlap(left: SourceSpan, right: SourceSpan) -> bool {
    left.start <= right.end && right.start <= left.end
}

fn glyph_for_severity(severity: DiagnosticSeverity) -> &'static str {
    match severity {
        DiagnosticSeverity::Error => GLYPH_ERROR,
        DiagnosticSeverity::Warning => GLYPH_WARNING,
        DiagnosticSeverity::Info => GLYPH_QUICK_FIX,
    }
}

fn severity_rank(severity: DiagnosticSeverity) -> u8 {
    match severity {
        DiagnosticSeverity::Error => 0,
        DiagnosticSeverity::Warning => 1,
        DiagnosticSeverity::Info => 2,
    }
}

fn compare_entries(left: &ProblemEntry, right: &ProblemEntry) -> std::cmp::Ordering {
    severity_rank(left.severity)
        .cmp(&severity_rank(right.severity))
        .then(left.line.cmp(&right.line))
        .then(left.column.cmp(&right.column))
        .then(left.diagnostic.span.start.cmp(&right.diagnostic.span.start))
        .then(left.diagnostic.span.end.cmp(&right.diagnostic.span.end))
        .then(left.code.unwrap_or("").cmp(right.code.unwrap_or("")))
        .then(left.message.cmp(&right.message))
        .then(left.diagnostic_index.cmp(&right.diagnostic_index))
}

/// Reveal a Problems selection in an [`EditorViewModel`] (selection + scroll).
///
/// Returns `true` when the diagnostic index was scrolled into view.
pub fn reveal_in_view_model(selection: &ProblemSelection, model: &mut EditorViewModel) -> bool {
    let len = model.source().len();
    let start = selection.span.start.min(len);
    let end = selection.span.end.min(len);
    let target = if start == end {
        Selection::caret(start)
    } else {
        Selection::new(start, end)
    };
    model.set_selection(target);
    if model.scroll_to_diagnostic(selection.diagnostic_index) {
        true
    } else {
        model.scroll_into_view(start);
        false
    }
}

/// GPUI Problems panel entity over a [`ProblemsModel`].
pub struct ProblemsPanel {
    model: ProblemsModel,
    theme: EditorTheme,
    focus_handle: FocusHandle,
}

impl ProblemsPanel {
    /// Create a panel entity.
    pub fn new(model: ProblemsModel, cx: &App) -> Self {
        Self {
            model,
            theme: EditorTheme::default(),
            focus_handle: cx.focus_handle(),
        }
    }

    /// Panel model.
    pub fn model(&self) -> &ProblemsModel {
        &self.model
    }

    /// Mutable panel model for data-level integration.
    pub fn model_mut(&mut self) -> &mut ProblemsModel {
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

    /// Handle a typed Problems key and notify the window.
    pub fn handle_key(&mut self, key: ProblemsKey, cx: &mut Context<Self>) -> ProblemsAction {
        let action = self.model.handle_key(key);
        cx.notify();
        action
    }

    /// Handle a row click and notify the window.
    pub fn click_entry(
        &mut self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Option<ProblemSelection> {
        let selection = self.model.click_entry(index);
        cx.notify();
        selection
    }

    /// Take and clear the pending jump target.
    pub fn take_pending_jump(&mut self) -> Option<ProblemSelection> {
        self.model.take_pending_jump()
    }

    /// Apply the currently accepted quick fix to a document (caller owns the
    /// document; the panel itself never mutates it).
    pub fn accept_quick_fix_into_document(
        &mut self,
        document: &mut vitagene_genome_editor::EditorDocument,
    ) -> Option<Result<bool, vitagene_genome_editor::QuickFixError>> {
        let fix = self.model.picker_accept()?;
        Some(vitagene_genome_editor::apply_quick_fix(document, &fix))
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let key = match event.keystroke.key.as_str() {
            "up" => Some(ProblemsKey::Up),
            "down" => Some(ProblemsKey::Down),
            "home" => Some(ProblemsKey::Home),
            "end" => Some(ProblemsKey::End),
            "enter" => Some(ProblemsKey::Enter),
            "escape" | "esc" => Some(ProblemsKey::Escape),
            _ => None,
        };
        if let Some(key) = key {
            self.handle_key(key, cx);
            cx.stop_propagation();
        }
    }
}

impl Focusable for ProblemsPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ProblemsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let strings = ProblemsStrings::for_language(self.model.language());
        let theme = self.theme.clone();
        let counts = self.model.counts();
        let focused = self.focus_handle.is_focused(window);
        let visible_len = self.model.visible_entries().len();
        let language = self.model.language();

        let empty_text = self.model.empty_message(strings);
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .w_full()
            .h(px(PROBLEMS_HEADER_HEIGHT_PX))
            .px_2()
            .border_b_1()
            .border_color(theme.gutter_border)
            .bg(theme.gutter_background)
            .text_size(px(DEFAULT_FONT_SIZE_PX))
            .font_family(theme.font_family.clone())
            .text_color(theme.foreground)
            .child(div().font_weight(FontWeight::BOLD).child(strings.title))
            .child(format!(
                "{} {} {}  {} {} {}",
                GLYPH_ERROR,
                counts.errors,
                strings.errors,
                GLYPH_WARNING,
                counts.warnings,
                strings.warnings
            ));

        let mut root = div()
            .id("vitagene-problems-panel")
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .when(focused, |root| {
                root.border_1().border_color(theme.focus_ring_color)
            })
            .child(header);

        if self.model.picker().is_open() {
            let picker_lines: Vec<String> = self
                .model
                .picker()
                .fixes()
                .iter()
                .enumerate()
                .map(|(index, fix)| {
                    let marker = if index == self.model.picker().selected_index() {
                        ">"
                    } else {
                        " "
                    };
                    let review = if fix.safety == vitagene_genome_editor::QuickFixSafety::Safe {
                        ""
                    } else {
                        strings.review
                    };
                    format!(
                        "{marker} {}{}",
                        fix.title,
                        if review.is_empty() {
                            String::new()
                        } else {
                            format!(" [{review}]")
                        }
                    )
                })
                .collect();
            let mut picker_box = div()
                .flex()
                .flex_col()
                .w_full()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(theme.gutter_border)
                .bg(theme.gutter_background)
                .text_size(px(DEFAULT_FONT_SIZE_PX))
                .text_color(theme.foreground)
                .child(format!("{} ({})", strings.quick_fixes, picker_lines.len()));
            for line in picker_lines {
                picker_box = picker_box.child(line);
            }
            root = root.child(picker_box);
        }

        if visible_len == 0 {
            root = root.child(
                div()
                    .px_2()
                    .py_1()
                    .text_size(px(DEFAULT_FONT_SIZE_PX))
                    .text_color(theme.gutter_foreground)
                    .child(empty_text),
            );
            return root;
        }

        let list = uniform_list(
            "vitagene-problems-list",
            visible_len,
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                let theme = this.theme.clone();
                let strings = ProblemsStrings::for_language(this.model.language());
                let selected = this.model.selected_index();
                let mut rows = Vec::with_capacity(range.len());
                for index in range {
                    let Some(entry) = this.model.visible_entries().get(index).cloned() else {
                        continue;
                    };
                    let is_selected = selected == Some(index);
                    let severity_label = entry.severity_label(language);
                    let category_label = entry.category_label(language);
                    let code = entry
                        .code
                        .map_or_else(String::new, |code| format!(" [{code}]"));
                    let quick_fix = if entry.quick_fix_available {
                        format!("  {} {}", GLYPH_QUICK_FIX, strings.quick_fix_available)
                    } else {
                        String::new()
                    };
                    let summary = format!(
                        "{}  {}:{}  {}  {}{}",
                        category_label, entry.line, entry.column, entry.message, code, quick_fix
                    );
                    let severity_color = theme.diagnostic_color(entry.severity);
                    let row = div()
                        .id(("vitagene-problem-row", index))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .w_full()
                        .h(px(PROBLEM_ROW_HEIGHT_PX))
                        .px_2()
                        .overflow_hidden()
                        .text_size(px(DEFAULT_FONT_SIZE_PX))
                        .font_family(theme.font_family.clone())
                        .text_color(theme.foreground)
                        .cursor_pointer()
                        .when(is_selected, |row| row.bg(theme.selection_background))
                        .on_click(cx.listener(move |this, _event, _window, cx| {
                            let _ = this.model.click_entry(index);
                            cx.notify();
                        }))
                        .child(if is_selected {
                            ">".to_string()
                        } else {
                            " ".to_string()
                        })
                        .child(
                            div()
                                .font_weight(FontWeight::BOLD)
                                .text_color(severity_color)
                                .child(format!("{} {}", entry.glyph, severity_label)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(summary),
                        );
                    rows.push(row);
                }
                rows
            }),
        )
        .flex_1()
        .w_full();

        root.child(list)
    }
}
