//! Find/Replace bar model and minimal GPUI panel over the editor core.
//!
//! All matching and mutation semantics live in
//! `vitagene_genome_editor::navigation::find`; this module owns UI-local state
//! (query/replacement strings, current match, replace-mode visibility),
//! EN/RU status text and a render-only GPUI bar. The bar never mutates the
//! document on its own: replace calls accept `&mut EditorDocument` explicitly.

use gpui::prelude::*;
use gpui::{
    App, Context, FocusHandle, Focusable, FontWeight, IntoElement, Render, Window, div, px,
};
use vitagene_genome_editor::navigation::find::{
    FindMatch, FindOptions, ReplaceResult, find_matches, match_at_offset, next_match,
    previous_match, replace_all as core_replace_all, replace_current as core_replace_current,
    selection_for_match,
};
use vitagene_genome_editor::{EditorDocument, Selection};

use crate::theme::{DEFAULT_FONT_SIZE_PX, EditorLanguage, EditorTheme};

/// Height of the find/replace bar in logical pixels.
pub const FIND_BAR_HEIGHT_PX: f32 = 28.0;

/// Localized Find/Replace bar labels (EN/RU).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FindStrings {
    /// Panel title.
    pub title: &'static str,
    /// Query placeholder.
    pub find_placeholder: &'static str,
    /// Replacement placeholder.
    pub replace_placeholder: &'static str,
    /// Status when a non-empty query has no matches.
    pub no_matches: &'static str,
    /// Status suffix naming matches (e.g. "1 of 3 matches").
    pub matches: &'static str,
    /// Status connector between current index and count.
    pub of: &'static str,
    /// Previous match action label.
    pub previous: &'static str,
    /// Next match action label.
    pub next: &'static str,
    /// Replace action label.
    pub replace: &'static str,
    /// Replace-all action label.
    pub replace_all: &'static str,
    /// Close action label.
    pub close: &'static str,
    /// Match-case option label.
    pub case_sensitive: &'static str,
    /// Whole-word option label.
    pub whole_word: &'static str,
}

impl FindStrings {
    /// Return labels for `language`.
    pub const fn for_language(language: EditorLanguage) -> Self {
        match language {
            EditorLanguage::En => Self {
                title: "Find",
                find_placeholder: "Find...",
                replace_placeholder: "Replace...",
                no_matches: "No matches",
                matches: "matches",
                of: "of",
                previous: "Previous",
                next: "Next",
                replace: "Replace",
                replace_all: "Replace all",
                close: "Close",
                case_sensitive: "Match case",
                whole_word: "Whole word",
            },
            EditorLanguage::Ru => Self {
                title: "Поиск",
                find_placeholder: "Найти...",
                replace_placeholder: "Заменить...",
                no_matches: "Нет совпадений",
                matches: "совпадений",
                of: "из",
                previous: "Назад",
                next: "Вперёд",
                replace: "Заменить",
                replace_all: "Заменить всё",
                close: "Закрыть",
                case_sensitive: "Учитывать регистр",
                whole_word: "Слово целиком",
            },
        }
    }
}

/// Status of the find model derived from the last refresh/query change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindStatus {
    /// Empty query (idle).
    Idle,
    /// Non-empty query without matches.
    NoMatches,
    /// Matches exist; `index` is zero-based and `count` is total.
    Match {
        /// Zero-based current match index.
        index: usize,
        /// Total match count.
        count: usize,
    },
}

/// Headless Find/Replace bar state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindReplaceModel {
    query: String,
    replacement: String,
    options: FindOptions,
    matches: Vec<FindMatch>,
    current: Option<usize>,
    replace_mode: bool,
}

impl Default for FindReplaceModel {
    fn default() -> Self {
        Self::new()
    }
}

impl FindReplaceModel {
    /// Empty closed model with default find options.
    pub fn new() -> Self {
        Self {
            query: String::new(),
            replacement: String::new(),
            options: FindOptions::default(),
            matches: Vec::new(),
            current: None,
            replace_mode: false,
        }
    }

    /// Current query text.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Replace the query text and invalidate cached matches.
    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
        self.invalidate();
    }

    /// Replacement text.
    pub fn replace_text(&self) -> &str {
        &self.replacement
    }

    /// Replace the replacement text.
    pub fn set_replace_text(&mut self, replacement: impl Into<String>) {
        self.replacement = replacement.into();
    }

    /// Find options currently in effect.
    pub fn options(&self) -> FindOptions {
        self.options
    }

    /// Replace find options and invalidate cached matches.
    pub fn set_options(&mut self, options: FindOptions) {
        self.options = options;
        self.invalidate();
    }

    /// Set case sensitivity (invalidates cached matches).
    pub fn set_case_sensitive(&mut self, case_sensitive: bool) {
        self.options.case_sensitive = case_sensitive;
        self.invalidate();
    }

    /// Set whole-word matching (invalidates cached matches).
    pub fn set_whole_word(&mut self, whole_word: bool) {
        self.options.whole_word = whole_word;
        self.invalidate();
    }

    /// Toggle case sensitivity (invalidates cached matches).
    pub fn toggle_case_sensitive(&mut self) -> bool {
        self.set_case_sensitive(!self.options.case_sensitive);
        self.options.case_sensitive
    }

    /// Toggle whole-word matching (invalidates cached matches).
    pub fn toggle_whole_word(&mut self) -> bool {
        self.set_whole_word(!self.options.whole_word);
        self.options.whole_word
    }

    /// True when replace controls are visible.
    pub fn replace_mode(&self) -> bool {
        self.replace_mode
    }

    /// Show or hide replace controls.
    pub fn set_replace_mode(&mut self, replace_mode: bool) {
        self.replace_mode = replace_mode;
    }

    /// Toggle replace controls.
    pub fn toggle_replace_mode(&mut self) -> bool {
        self.replace_mode = !self.replace_mode;
        self.replace_mode
    }

    fn invalidate(&mut self) {
        self.matches.clear();
        self.current = None;
    }

    /// Recompute matches for `source` and select the match at/after `caret`
    /// (wrapping). Returns the match count.
    pub fn refresh(&mut self, source: &str, caret: usize) -> usize {
        self.matches = find_matches(source, &self.query, self.options);
        if self.matches.is_empty() {
            self.current = None;
            return 0;
        }
        let index = match_at_offset(&self.matches, caret)
            .or_else(|| next_match(&self.matches, caret))
            .unwrap_or(0);
        self.current = Some(index);
        self.matches.len()
    }

    /// Matches from the last refresh/step.
    pub fn matches(&self) -> &[FindMatch] {
        &self.matches
    }

    /// Number of matches from the last refresh/step.
    pub fn match_count(&self) -> usize {
        self.matches.len()
    }

    /// Zero-based current match index.
    pub fn current_index(&self) -> Option<usize> {
        self.current
    }

    /// Current match.
    pub fn current_match(&self) -> Option<FindMatch> {
        self.current
            .and_then(|index| self.matches.get(index))
            .copied()
    }

    /// Selection covering the current match.
    pub fn current_selection(&self) -> Option<Selection> {
        self.current_match().map(selection_for_match)
    }

    /// Current status.
    pub fn status(&self) -> FindStatus {
        if self.query.is_empty() {
            FindStatus::Idle
        } else if self.matches.is_empty() {
            FindStatus::NoMatches
        } else {
            FindStatus::Match {
                index: self.current.unwrap_or(0),
                count: self.matches.len(),
            }
        }
    }

    /// Localized status text (`""`, `"No matches"`/`"Нет совпадений"` or
    /// `"1 of 3 matches"`/`"1 из 3 совпадений"`).
    pub fn status_text(&self, language: EditorLanguage) -> String {
        let strings = FindStrings::for_language(language);
        match self.status() {
            FindStatus::Idle => String::new(),
            FindStatus::NoMatches => strings.no_matches.to_string(),
            FindStatus::Match { index, count } => {
                format!("{} {} {} {}", index + 1, strings.of, count, strings.matches)
            }
        }
    }

    /// Recompute matches and move to the next match from `caret` (wrapping).
    pub fn next(&mut self, source: &str, caret: usize) -> Option<FindMatch> {
        self.matches = find_matches(source, &self.query, self.options);
        if self.matches.is_empty() {
            self.current = None;
            return None;
        }
        let index = next_match(&self.matches, caret)?;
        self.current = Some(index);
        self.matches.get(index).copied()
    }

    /// Recompute matches and move to the previous match before `caret`
    /// (wrapping).
    pub fn previous(&mut self, source: &str, caret: usize) -> Option<FindMatch> {
        self.matches = find_matches(source, &self.query, self.options);
        if self.matches.is_empty() {
            self.current = None;
            return None;
        }
        let index = previous_match(&self.matches, caret)?;
        self.current = Some(index);
        self.matches.get(index).copied()
    }

    /// Cycle to the next cached match without re-reading source.
    pub fn step_next(&mut self) -> Option<FindMatch> {
        if self.matches.is_empty() {
            self.current = None;
            return None;
        }
        let index = match self.current {
            Some(current) => (current + 1) % self.matches.len(),
            None => 0,
        };
        self.current = Some(index);
        self.matches.get(index).copied()
    }

    /// Cycle to the previous cached match without re-reading source.
    pub fn step_previous(&mut self) -> Option<FindMatch> {
        if self.matches.is_empty() {
            self.current = None;
            return None;
        }
        let index = match self.current {
            Some(0) | None => self.matches.len() - 1,
            Some(current) => current - 1,
        };
        self.current = Some(index);
        self.matches.get(index).copied()
    }

    /// Refresh and select the current match in `document`.
    pub fn select_current_in_document(
        &mut self,
        document: &mut EditorDocument,
        caret: usize,
    ) -> Option<Selection> {
        self.refresh(document.source(), caret);
        let selection = self.current_selection()?;
        document.set_selection(selection);
        Some(selection)
    }

    /// Replace the current/next match as one undo transaction.
    pub fn replace_current(&mut self, document: &mut EditorDocument) -> ReplaceResult {
        let query = self.query.clone();
        let replacement = self.replacement.clone();
        let result = core_replace_current(document, &query, &replacement, self.options);
        if result.changed {
            self.refresh(document.source(), document.selection().head());
        }
        result
    }

    /// Replace all matches as one undo transaction.
    pub fn replace_all(&mut self, document: &mut EditorDocument) -> ReplaceResult {
        let query = self.query.clone();
        let replacement = self.replacement.clone();
        let result = core_replace_all(document, &query, &replacement, self.options);
        if result.changed {
            self.refresh(document.source(), document.selection().head());
        }
        result
    }
}

/// Minimal GPUI Find/Replace bar rendering a [`FindReplaceModel`].
///
/// The desktop host owns keyboard focus/input and applies returned selections
/// or replace results to its document/view model; this widget is a thin,
/// deterministic presentation layer.
pub struct FindBar {
    model: FindReplaceModel,
    theme: EditorTheme,
    language: EditorLanguage,
    focus_handle: FocusHandle,
}

impl FindBar {
    /// Create an empty Find bar.
    pub fn new(cx: &App) -> Self {
        Self::with_model(FindReplaceModel::new(), cx)
    }

    /// Create a Find bar over an existing model.
    pub fn with_model(model: FindReplaceModel, cx: &App) -> Self {
        Self {
            model,
            theme: EditorTheme::default(),
            language: EditorLanguage::default(),
            focus_handle: cx.focus_handle(),
        }
    }

    /// Read access to the model.
    pub fn model(&self) -> &FindReplaceModel {
        &self.model
    }

    /// Mutable access to the model.
    pub fn model_mut(&mut self) -> &mut FindReplaceModel {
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
        self.language
    }

    /// Replace the UI language.
    pub fn set_language(&mut self, language: EditorLanguage) {
        self.language = language;
    }

    /// Refresh match data from `source` and `caret`.
    pub fn refresh(&mut self, source: &str, caret: usize) -> usize {
        self.model.refresh(source, caret)
    }

    /// Replace the current match in `document`.
    pub fn replace_current(&mut self, document: &mut EditorDocument) -> ReplaceResult {
        self.model.replace_current(document)
    }

    /// Replace all matches in `document`.
    pub fn replace_all(&mut self, document: &mut EditorDocument) -> ReplaceResult {
        self.model.replace_all(document)
    }
}

impl Focusable for FindBar {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for FindBar {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let strings = FindStrings::for_language(self.language);
        let theme = self.theme.clone();
        let status = self.model.status_text(self.language);
        let query_display = if self.model.query().is_empty() {
            strings.find_placeholder.to_string()
        } else {
            self.model.query().to_string()
        };
        let replace_display = if self.model.replace_text().is_empty() {
            strings.replace_placeholder.to_string()
        } else {
            self.model.replace_text().to_string()
        };

        div()
            .id("vitagene-find-bar")
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .w_full()
            .h(px(FIND_BAR_HEIGHT_PX))
            .px_2()
            .border_b_1()
            .border_color(theme.gutter_border)
            .bg(theme.gutter_background)
            .font_family(theme.font_family.clone())
            .text_size(px(DEFAULT_FONT_SIZE_PX))
            .text_color(theme.foreground)
            .track_focus(&self.focus_handle)
            .child(div().font_weight(FontWeight::BOLD).child(strings.title))
            .child(div().child(query_display))
            .when(self.model.replace_mode(), |row| {
                row.child(div().child(replace_display))
                    .child(div().child(strings.replace))
                    .child(div().child(strings.replace_all))
            })
            .child(div().child(status))
            .child(div().child(strings.previous))
            .child(div().child(strings.next))
            .child(div().child(strings.close))
    }
}
