//! Outline panel model and minimal GPUI panel over the editor-core outline.
//!
//! Filtering, symbol extraction and navigation targets come from
//! `vitagene_genome_editor::navigation::outline`. This module owns panel-local
//! selection state, filter convenience methods, view-model reveal and a
//! render-only GPUI list.

use gpui::prelude::*;
use gpui::{
    App, Context, FocusHandle, Focusable, FontWeight, IntoElement, Render, Window, div, px,
};
use vitagene_genome_editor::EditorDocument;
use vitagene_genome_editor::navigation::outline::{
    OutlineFilter, OutlineModel, OutlineRow, OutlineSymbol, OutlineSymbolKind, OutlineTarget,
};

use crate::model::EditorViewModel;
use crate::theme::{DEFAULT_FONT_SIZE_PX, EditorLanguage, EditorTheme};

/// Maximum number of outline rows painted by the minimal panel.
pub const MAX_OUTLINE_PANEL_ROWS: usize = 64;
/// Height of the outline panel header in logical pixels.
pub const OUTLINE_HEADER_HEIGHT_PX: f32 = 28.0;
/// Height of one outline row in logical pixels.
pub const OUTLINE_ROW_HEIGHT_PX: f32 = 20.0;
/// Non-color marker for the selected outline row.
pub const OUTLINE_SELECTED_MARKER: &str = "›";

/// Localized outline panel labels (EN/RU).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutlineStrings {
    /// Panel title.
    pub title: &'static str,
    /// Empty state when no symbols match.
    pub empty: &'static str,
    /// Gene symbol tag.
    pub gene: &'static str,
    /// Label symbol tag.
    pub label: &'static str,
    /// Directive symbol tag.
    pub directive: &'static str,
    /// `.word` symbol tag.
    pub word: &'static str,
}

impl OutlineStrings {
    /// Return labels for `language`.
    pub const fn for_language(language: EditorLanguage) -> Self {
        match language {
            EditorLanguage::En => Self {
                title: "Outline",
                empty: "No symbols",
                gene: "gene",
                label: "label",
                directive: "directive",
                word: ".word",
            },
            EditorLanguage::Ru => Self {
                title: "Структура",
                empty: "Символов нет",
                gene: "ген",
                label: "метка",
                directive: "директива",
                word: ".word",
            },
        }
    }
}

/// One visible `GENE` block with parsed header metadata for navigation UIs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineGeneEntry {
    /// Zero-based row index in the filtered gene list.
    pub row_index: usize,
    /// Index into [`OutlineModel::symbols`].
    pub symbol_index: usize,
    /// Zero-based gene index.
    pub gene_index: Option<usize>,
    /// Gene name.
    pub name: String,
    /// Parsed `PRIORITY` attribute.
    pub priority: Option<i16>,
    /// Raw `COST` literal text.
    pub cost: Option<String>,
    /// Number of source instructions in the gene.
    pub instruction_count: usize,
    /// Expected compiled words for the gene.
    pub expected_words: usize,
    /// 1-based source line of the gene block.
    pub line: usize,
    /// Navigation target for the gene header.
    pub target: OutlineTarget,
}

/// Headless Outline panel state (filter + selection).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OutlinePanelModel {
    outline: OutlineModel,
    filter: OutlineFilter,
    selected_symbol: Option<usize>,
}

impl OutlinePanelModel {
    /// Build the model from source.
    pub fn new(source: &str) -> Self {
        let mut model = Self {
            outline: OutlineModel::from_source(source),
            filter: OutlineFilter::new(),
            selected_symbol: None,
        };
        model.normalize_selection();
        model
    }

    /// Build the model from a document.
    pub fn from_document(document: &EditorDocument) -> Self {
        Self::new(document.source())
    }

    /// Build the model from an existing outline.
    pub fn from_outline(outline: OutlineModel) -> Self {
        let mut model = Self {
            outline,
            filter: OutlineFilter::new(),
            selected_symbol: None,
        };
        model.normalize_selection();
        model
    }

    /// Rebuild the outline from new source, preserving selection when the
    /// selected symbol index still satisfies the filter.
    pub fn refresh(&mut self, source: &str) {
        self.outline = OutlineModel::from_source(source);
        self.normalize_selection();
    }

    /// Underlying outline model.
    pub fn outline(&self) -> &OutlineModel {
        &self.outline
    }

    /// Current filter.
    pub fn filter(&self) -> &OutlineFilter {
        &self.filter
    }

    /// Replace the filter and normalize selection.
    pub fn set_filter(&mut self, filter: OutlineFilter) {
        self.filter = filter;
        self.normalize_selection();
    }

    /// Set the filter query.
    pub fn set_query(&mut self, query: impl Into<String>) {
        self.filter.query = query.into();
        self.normalize_selection();
    }

    /// Set or clear the filter kind.
    pub fn set_kind(&mut self, kind: Option<OutlineSymbolKind>) {
        self.filter.kind = kind;
        self.normalize_selection();
    }

    /// Clear the filter.
    pub fn clear_filter(&mut self) {
        self.filter = OutlineFilter::new();
        self.normalize_selection();
    }

    /// Visible rows (depth + symbol index into `outline().symbols()`).
    pub fn visible_rows(&self) -> Vec<OutlineRow> {
        self.outline.rows(&self.filter)
    }

    /// Number of visible rows.
    pub fn visible_row_count(&self) -> usize {
        self.visible_rows().len()
    }

    /// Visible symbols in source order.
    pub fn visible_symbols(&self) -> Vec<&OutlineSymbol> {
        let symbols = self.outline.symbols();
        self.visible_rows()
            .into_iter()
            .filter_map(|row| symbols.get(row.symbol_index))
            .collect()
    }

    /// Selected symbol index (into `outline().symbols()`).
    pub fn selected_symbol_index(&self) -> Option<usize> {
        self.selected_symbol
    }

    /// Selected row index (into `visible_rows()`).
    pub fn selected_row_index(&self) -> Option<usize> {
        let selected = self.selected_symbol?;
        self.visible_rows()
            .iter()
            .position(|row| row.symbol_index == selected)
    }

    /// Selected symbol.
    pub fn selected_symbol(&self) -> Option<&OutlineSymbol> {
        self.outline.symbols().get(self.selected_symbol?)
    }

    /// Visible `GENE` entries matching the current query, ignoring non-gene
    /// kind filters. Each entry carries parsed `PRIORITY`/`COST` metadata and
    /// instruction/word counts from the outline AST.
    pub fn visible_gene_entries(&self) -> Vec<OutlineGeneEntry> {
        let query = self.filter.query.trim().to_lowercase();
        self.outline
            .symbols()
            .iter()
            .enumerate()
            .filter(|(_, symbol)| symbol.kind == OutlineSymbolKind::Gene)
            .filter(|(_, symbol)| {
                query.is_empty()
                    || symbol.name.to_lowercase().contains(&query)
                    || symbol.detail.to_lowercase().contains(&query)
            })
            .enumerate()
            .filter_map(|(row_index, (symbol_index, symbol))| {
                Some(OutlineGeneEntry {
                    row_index,
                    symbol_index,
                    gene_index: symbol.gene_index,
                    name: symbol.name.clone(),
                    priority: symbol.priority,
                    cost: symbol.cost.clone(),
                    instruction_count: symbol.instruction_count.unwrap_or(0),
                    expected_words: symbol.expected_words.unwrap_or(0),
                    line: symbol.line,
                    target: self.outline.navigate(symbol_index)?,
                })
            })
            .collect()
    }

    /// Select a symbol directly by its index in [`OutlineModel::symbols`].
    pub fn select_symbol(&mut self, symbol_index: usize) -> Option<OutlineTarget> {
        let target = self.outline.navigate(symbol_index)?;
        self.selected_symbol = Some(symbol_index);
        Some(target)
    }

    /// Select a visible row by row index; returns its navigation target.
    pub fn select_row(&mut self, row: usize) -> Option<OutlineTarget> {
        let visible = self.visible_rows();
        let entry = visible.get(row)?;
        self.selected_symbol = Some(entry.symbol_index);
        self.outline.navigate(entry.symbol_index)
    }

    /// Selection target for a visible row without changing selection.
    pub fn activate_row(&self, row: usize) -> Option<OutlineTarget> {
        let visible = self.visible_rows();
        let entry = visible.get(row)?;
        self.outline.navigate(entry.symbol_index)
    }

    /// Navigation target for the currently selected symbol.
    pub fn navigate_selected(&self) -> Option<OutlineTarget> {
        self.outline.navigate(self.selected_symbol?)
    }

    /// Navigation target for an arbitrary symbol index.
    pub fn navigate_symbol(&self, symbol_index: usize) -> Option<OutlineTarget> {
        self.outline.navigate(symbol_index)
    }

    /// Move selection through visible rows by `delta`, clamped to bounds.
    pub fn move_selection(&mut self, delta: isize) -> Option<OutlineTarget> {
        let visible = self.visible_rows();
        if visible.is_empty() {
            self.selected_symbol = None;
            return None;
        }
        let current = self.selected_row_index().unwrap_or(0) as isize;
        let target = (current + delta).clamp(0, visible.len() as isize - 1) as usize;
        let symbol_index = visible[target].symbol_index;
        self.selected_symbol = Some(symbol_index);
        self.outline.navigate(symbol_index)
    }

    fn normalize_selection(&mut self) {
        let visible = self.visible_rows();
        if let Some(selected) = self.selected_symbol
            && visible.iter().any(|row| row.symbol_index == selected)
        {
            return;
        }
        self.selected_symbol = visible.first().map(|row| row.symbol_index);
    }
}

/// Apply an outline target to an [`EditorViewModel`] without touching world
/// state or the simulation.
pub fn reveal_outline_target_in_view_model(
    target: &OutlineTarget,
    model: &mut EditorViewModel,
) -> bool {
    let len = model.source().len();
    let offset = target.offset.min(len);
    model.set_selection(vitagene_genome_editor::Selection::caret(offset));
    model.scroll_into_view(offset);
    true
}

/// Minimal GPUI outline panel entity over [`OutlinePanelModel`].
pub struct OutlinePanel {
    model: OutlinePanelModel,
    theme: EditorTheme,
    language: EditorLanguage,
    focus_handle: FocusHandle,
}

impl OutlinePanel {
    /// Create a panel over an existing model.
    pub fn new(model: OutlinePanelModel, cx: &App) -> Self {
        Self {
            model,
            theme: EditorTheme::default(),
            language: EditorLanguage::default(),
            focus_handle: cx.focus_handle(),
        }
    }

    /// Read access to the panel model.
    pub fn model(&self) -> &OutlinePanelModel {
        &self.model
    }

    /// Mutable access to the panel model.
    pub fn model_mut(&mut self) -> &mut OutlinePanelModel {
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

    /// Rebuild the outline from source.
    pub fn refresh(&mut self, source: &str) {
        self.model.refresh(source);
    }

    /// Replace the filter.
    pub fn set_filter(&mut self, filter: OutlineFilter) {
        self.model.set_filter(filter);
    }

    /// Select a visible row and return its navigation target.
    pub fn select_row(&mut self, row: usize) -> Option<OutlineTarget> {
        self.model.select_row(row)
    }

    /// Navigate the selected symbol and reveal it in `view_model`.
    pub fn reveal_selected(&mut self, view_model: &mut EditorViewModel) -> bool {
        let Some(target) = self.model.navigate_selected() else {
            return false;
        };
        reveal_outline_target_in_view_model(&target, view_model)
    }
}

impl Focusable for OutlinePanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for OutlinePanel {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let strings = OutlineStrings::for_language(self.language);
        let theme = self.theme.clone();
        let rows = self.model.visible_rows();
        let selected = self.model.selected_symbol_index();
        let symbols = self.model.outline().symbols();

        let mut list = div().flex().flex_col().overflow_hidden().flex_grow(1.0);
        if rows.is_empty() {
            list = list.child(div().px_2().child(strings.empty));
        } else {
            for row in rows.iter().take(MAX_OUTLINE_PANEL_ROWS) {
                let Some(symbol) = symbols.get(row.symbol_index) else {
                    continue;
                };
                let marker = if Some(row.symbol_index) == selected {
                    OUTLINE_SELECTED_MARKER
                } else {
                    " "
                };
                let indent = if row.depth == 0 { "  " } else { "    " };
                let kind_label = match symbol.kind {
                    OutlineSymbolKind::Gene => strings.gene,
                    OutlineSymbolKind::Label => strings.label,
                    OutlineSymbolKind::DirectiveConst
                    | OutlineSymbolKind::DirectiveNoncoding
                    | OutlineSymbolKind::DirectiveMutator => strings.directive,
                    OutlineSymbolKind::Word => strings.word,
                };
                let metadata = if symbol.kind == OutlineSymbolKind::Gene {
                    let mut parts = Vec::new();
                    if let Some(priority) = symbol.priority {
                        parts.push(format!("PRIORITY {priority}"));
                    }
                    if let Some(cost) = &symbol.cost {
                        parts.push(format!("COST {cost}"));
                    }
                    if let Some(count) = symbol.instruction_count {
                        parts.push(format!("{count} insn"));
                    }
                    if parts.is_empty() {
                        String::new()
                    } else {
                        format!("  {}", parts.join(" · "))
                    }
                } else {
                    String::new()
                };
                list = list.child(
                    div()
                        .h(px(OUTLINE_ROW_HEIGHT_PX))
                        .px_2()
                        .flex()
                        .flex_row()
                        .items_center()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .child(format!(
                            "{marker} {indent}{}  {kind_label}{metadata}",
                            symbol.name
                        )),
                );
            }
        }

        div()
            .id("vitagene-outline-panel")
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme.background)
            .font_family(theme.font_family.clone())
            .text_size(px(DEFAULT_FONT_SIZE_PX))
            .text_color(theme.foreground)
            .track_focus(&self.focus_handle)
            .child(
                div()
                    .h(px(OUTLINE_HEADER_HEIGHT_PX))
                    .px_2()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(theme.gutter_border)
                    .bg(theme.gutter_background)
                    .child(div().font_weight(FontWeight::BOLD).child(strings.title))
                    .child(format!("{}", rows.len())),
            )
            .child(list)
    }
}
