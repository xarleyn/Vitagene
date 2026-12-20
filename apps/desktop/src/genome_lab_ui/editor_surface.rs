//! Desktop integration of the editor viewport, live diagnostics, Problems,
//! Find/Replace, outline, folding model, power tools and formatter (VIT-136).
//!
//! Authoritative draft revisions, validation, compare, sandbox and apply
//! remain in `GenomeLabState` / `vitagene-genome-lab`. The viewport owns only
//! editor-local buffer/history/selection; every edit is mirrored into the
//! active draft's `edit_buffer` (and committed only through the existing
//! revision/validation/save/apply flow). Nothing here mutates the world,
//! `SimBridge`, RNG or `state_hash`.

#[allow(unused_imports)]
use super::*;

use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, Render, SharedString, Subscription, Window, div, px, rgb,
};
use vitagene_genome_editor::navigation::brackets::matching_bracket;
use vitagene_genome_editor::navigation::find::{
    replace_all as core_replace_all, replace_current as core_replace_current,
};
use vitagene_genome_editor::navigation::folding::FoldingModel;
use vitagene_genome_editor::navigation::goto;
use vitagene_genome_editor::navigation::power_tools::{
    delete_current_line, duplicate_line, duplicate_selection, move_lines_down, move_lines_up,
    toggle_line_comment,
};
use vitagene_genome_editor::{
    Diagnostic, EditorDocument, FormatError, Formatter, QuickFix, Selection, apply_quick_fix,
};
use vitagene_ui_editor::viewport::ReadOnlyEditorViewport;
use vitagene_ui_editor::{
    DiagnosticsEngine, EditorLanguage, EditorShortcut, EditorViewModel, EditorViewport,
    EditorViewportEvent, ExplorerModel, ExplorerPanel, ExplorerPanelEvent, FindReplaceModel,
    OutlinePanelModel, ProblemsAction, ProblemsKey, ProblemsModel, reveal_in_view_model,
};

/// Maximum characters accepted by an inline prompt field.
pub(super) const MAX_LAB_INPUT_CHARS: usize = 512;

/// Match keyboard input and paste limits without splitting a UTF-8 scalar.
pub(super) fn limit_lab_input(text: &mut String) {
    if let Some((end, _)) = text.char_indices().nth(MAX_LAB_INPUT_CHARS) {
        text.truncate(end);
    }
}

/// Former fixed height, retained as a regression baseline for large windows.
#[cfg(test)]
pub(crate) const LAB_EDITOR_VIEWPORT_HEIGHT_PX: f32 = 420.0;
/// Maximum outline rows rendered in the desktop panel.
pub(crate) const MAX_LAB_OUTLINE_ROWS: usize = 64;
/// Maximum Problems rows rendered in the desktop panel.
pub(crate) const MAX_LAB_PROBLEM_ROWS: usize = 96;
/// Numeric pixel size for inline prompt fields.
const LAB_INPUT_MIN_WIDTH_PX: f32 = 200.0;

/// Convert the desktop UI language into the editor widget language.
pub(crate) fn editor_language(language: Language) -> EditorLanguage {
    match language {
        Language::En => EditorLanguage::En,
        Language::Ru => EditorLanguage::Ru,
    }
}

pub(crate) fn char_to_byte(source: &str, char_index: usize) -> usize {
    source
        .char_indices()
        .nth(char_index)
        .map(|(byte, _)| byte)
        .unwrap_or(source.len())
}

pub(crate) fn byte_to_char(source: &str, byte: usize) -> usize {
    let mut boundary = byte.min(source.len());
    while boundary > 0 && !source.is_char_boundary(boundary) {
        boundary -= 1;
    }
    source[..boundary].chars().count()
}

pub(crate) fn format_error_key(error: &FormatError) -> &'static str {
    if error.is_invalid_source() {
        "lab.editor.format.invalid"
    } else if error.is_semantic_mismatch() {
        "lab.editor.format.mismatch"
    } else {
        "lab.editor.format.error"
    }
}

/// Inline prompt field role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LabInputId {
    FindQuery,
    FindReplace,
    GoToLine,
    GeneFilter,
    OpcodeFilter,
}

impl LabInputId {
    const fn index(self) -> u8 {
        match self {
            LabInputId::FindQuery => 0,
            LabInputId::FindReplace => 1,
            LabInputId::GoToLine => 2,
            LabInputId::GeneFilter => 3,
            LabInputId::OpcodeFilter => 4,
        }
    }
}

/// Events emitted by [`LabInput`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LabInputEvent {
    Changed { id: LabInputId, text: String },
    Submitted { id: LabInputId, text: String },
    Cancelled { id: LabInputId },
}

/// Minimal single-line inline text input for find/replace/goto prompts.
pub(crate) struct LabInput {
    id: LabInputId,
    text: String,
    placeholder: SharedString,
    focus_handle: FocusHandle,
}

impl EventEmitter<LabInputEvent> for LabInput {}

impl LabInput {
    pub(crate) fn new(id: LabInputId, placeholder: impl Into<SharedString>, cx: &App) -> Self {
        Self {
            id,
            text: String::new(),
            placeholder: placeholder.into(),
            focus_handle: cx.focus_handle(),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.text = text.into();
        limit_lab_input(&mut self.text);
        cx.notify();
    }

    pub(crate) fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    pub(crate) fn focus_self(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
    }

    fn push_text(&mut self, text: &str, cx: &mut Context<Self>) {
        for ch in text.chars() {
            if ch.is_control() {
                continue;
            }
            if self.text.chars().count() >= MAX_LAB_INPUT_CHARS {
                break;
            }
            self.text.push(ch);
        }
        cx.emit(LabInputEvent::Changed {
            id: self.id,
            text: self.text.clone(),
        });
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let lower = key.to_ascii_lowercase();
        let modifiers = event.keystroke.modifiers;
        if modifiers.secondary(cx) && !modifiers.alt && !modifiers.platform {
            if lower == "a" {
                cx.stop_propagation();
                return;
            }
            if lower == "v" {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let normalized = text.replace(['\r', '\n'], " ");
                    self.push_text(&normalized, cx);
                }
                cx.stop_propagation();
                return;
            }
        }
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        match lower.as_str() {
            "backspace" => {
                self.text.pop();
                cx.emit(LabInputEvent::Changed {
                    id: self.id,
                    text: self.text.clone(),
                });
                cx.notify();
                cx.stop_propagation();
            }
            "enter" => {
                cx.emit(LabInputEvent::Submitted {
                    id: self.id,
                    text: self.text.clone(),
                });
                cx.stop_propagation();
            }
            "escape" | "esc" => {
                cx.emit(LabInputEvent::Cancelled { id: self.id });
                cx.stop_propagation();
            }
            "space" => {
                self.push_text(" ", cx);
                cx.stop_propagation();
            }
            _ => {
                let text = event
                    .keystroke
                    .key_char
                    .as_deref()
                    .filter(|value| !value.is_empty())
                    .or_else(|| (key.chars().count() == 1).then_some(key));
                if let Some(text) = text {
                    self.push_text(text, cx);
                    cx.stop_propagation();
                }
            }
        }
        let _ = window;
    }
}

impl Focusable for LabInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for LabInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        let placeholder = self.placeholder.clone();
        let display = if self.text.is_empty() {
            if focused {
                SharedString::from(format!("▏{placeholder}"))
            } else {
                placeholder
            }
        } else if focused {
            SharedString::from(format!("{}▏", self.text))
        } else {
            SharedString::from(self.text.clone())
        };
        let text_color = if self.text.is_empty() { MUTED } else { TEXT };
        div()
            .id(("lab-inline-input", usize::from(self.id.index())))
            .flex()
            .items_center()
            .min_w(px(LAB_INPUT_MIN_WIDTH_PX))
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(if focused { CYAN } else { LINE }))
            .bg(rgb(PANEL_ALT))
            .text_xs()
            .text_color(rgb(text_color))
            .track_focus(&self.focus_handle)
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    cx.stop_propagation();
                }),
            )
            .on_key_down(cx.listener(Self::on_key_down))
            .child(display)
    }
}

/// Focus target requested by a lab editor action; applied on the next render
/// because focus is per-window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LabFocusTarget {
    Editor,
    FindQuery,
    GoToLine,
    Problems,
    Outline,
    Explorer,
}

/// Shared desktop editor integration state (one instance per `DesktopRuntime`).
pub(crate) struct LabEditorState {
    pub(crate) viewport: Entity<EditorViewport>,
    pub(crate) sandbox_viewport: Entity<ReadOnlyEditorViewport>,
    pub(crate) find_query_input: Entity<LabInput>,
    pub(crate) find_replace_input: Entity<LabInput>,
    pub(crate) goto_input: Entity<LabInput>,
    pub(crate) gene_filter_input: Entity<LabInput>,
    pub(crate) opcode_filter_input: Entity<LabInput>,
    pub(crate) problems_focus: FocusHandle,
    pub(crate) outline_focus: FocusHandle,
    pub(crate) gene_list_focus: FocusHandle,
    pub(crate) opcode_list_focus: FocusHandle,
    pub(crate) explorer_panel: Entity<ExplorerPanel>,
    pub(crate) suppress_explorer_sync: bool,
    pub(crate) explorer_event_active: bool,
    pub(crate) pending_explorer_source: Option<String>,
    pub(crate) pending_explorer_clear_patch: bool,
    pub(crate) diagnostics: DiagnosticsEngine,
    pub(crate) problems: ProblemsModel,
    pub(crate) find: FindReplaceModel,
    pub(crate) find_open: bool,
    pub(crate) goto_open: bool,
    pub(crate) goto_error: Option<&'static str>,
    pub(crate) outline: OutlinePanelModel,
    pub(crate) outline_open: bool,
    pub(crate) gene_outline: OutlinePanelModel,
    pub(crate) selected_gene_symbol: Option<usize>,
    pub(crate) opcode_palette: OpcodePaletteModel,
    pub(crate) phenotype_details_open: bool,
    pub(crate) phenotype_digest_copied: Option<[u8; 32]>,
    pub(crate) workspace_drawer: LabWorkspaceDrawer,
    pub(crate) folding: FoldingModel,
    pub(crate) fold_notice_key: Option<&'static str>,
    pub(crate) notice_key: Option<&'static str>,
    pub(crate) notice_detail: Option<String>,
    pub(crate) pending_focus: Option<LabFocusTarget>,
    pub(crate) sync_tab_id: Option<DocumentTabId>,
    pub(crate) last_synced_viewport_revision: u64,
    pub(crate) diagnostics_tick_at: Option<Instant>,
    pub(crate) language: Language,
    pub(crate) format_on_save: bool,
    pub(crate) _subscriptions: Vec<Subscription>,
}

impl LabEditorState {
    pub(crate) fn new(cx: &mut Context<DesktopRuntime>, language: Language) -> Self {
        let viewport = cx.new(|cx| EditorViewport::new(EditorViewModel::from_source(""), cx));
        let sandbox_viewport = cx.new(|cx| ReadOnlyEditorViewport::new(cx));
        let viewport_revision = viewport.read_with(cx, |vp, _| vp.model().document().revision());
        let find_query_input = cx.new(|cx| {
            LabInput::new(
                LabInputId::FindQuery,
                tr(language, "lab.find.query_placeholder"),
                cx,
            )
        });
        let find_replace_input = cx.new(|cx| {
            LabInput::new(
                LabInputId::FindReplace,
                tr(language, "lab.find.replace_placeholder"),
                cx,
            )
        });
        let goto_input = cx.new(|cx| {
            LabInput::new(
                LabInputId::GoToLine,
                tr(language, "lab.editor.goto_placeholder"),
                cx,
            )
        });
        let gene_filter_input = cx.new(|cx| {
            LabInput::new(
                LabInputId::GeneFilter,
                tr(language, "lab.genes.filter_placeholder"),
                cx,
            )
        });
        let opcode_filter_input = cx.new(|cx| {
            LabInput::new(
                LabInputId::OpcodeFilter,
                tr(language, "lab.opcodes.filter_placeholder"),
                cx,
            )
        });
        let explorer_panel = cx.new(|cx| {
            let mut panel = ExplorerPanel::new(ExplorerModel::new(""), cx);
            panel.set_language(editor_language(language));
            panel
        });
        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe(
            &viewport,
            |this: &mut DesktopRuntime, _viewport, event: &EditorViewportEvent, cx| {
                this.on_lab_editor_event(event, cx);
            },
        ));
        subscriptions.push(cx.subscribe(
            &explorer_panel,
            |this: &mut DesktopRuntime, _panel, event: &ExplorerPanelEvent, cx| {
                this.on_lab_explorer_event(event, cx);
            },
        ));
        for input in [
            find_query_input.clone(),
            find_replace_input.clone(),
            goto_input.clone(),
            gene_filter_input.clone(),
            opcode_filter_input.clone(),
        ] {
            subscriptions.push(cx.subscribe(
                &input,
                |this: &mut DesktopRuntime, _input, event: &LabInputEvent, cx| {
                    this.on_lab_input_event(event, cx);
                },
            ));
        }
        let mut problems = ProblemsModel::new("", &[]);
        problems.set_language(editor_language(language));
        Self {
            viewport,
            sandbox_viewport,
            find_query_input,
            find_replace_input,
            goto_input,
            gene_filter_input,
            opcode_filter_input,
            problems_focus: cx.focus_handle(),
            outline_focus: cx.focus_handle(),
            gene_list_focus: cx.focus_handle(),
            opcode_list_focus: cx.focus_handle(),
            explorer_panel,
            suppress_explorer_sync: false,
            explorer_event_active: false,
            pending_explorer_source: None,
            pending_explorer_clear_patch: false,
            diagnostics: DiagnosticsEngine::new(),
            problems,
            find: FindReplaceModel::new(),
            find_open: false,
            goto_open: false,
            goto_error: None,
            outline: OutlinePanelModel::new(""),
            outline_open: false,
            gene_outline: OutlinePanelModel::new(""),
            selected_gene_symbol: None,
            opcode_palette: OpcodePaletteModel::new(),
            phenotype_details_open: false,
            phenotype_digest_copied: None,
            workspace_drawer: LabWorkspaceDrawer::Closed,
            folding: FoldingModel::default(),
            fold_notice_key: None,
            notice_key: None,
            notice_detail: None,
            pending_focus: None,
            sync_tab_id: None,
            last_synced_viewport_revision: viewport_revision,
            diagnostics_tick_at: None,
            language,
            format_on_save: true,
            _subscriptions: subscriptions,
        }
    }
}

impl DesktopRuntime {
    // ------------------------------------------------------------------
    // Synchronization and derived models
    // ------------------------------------------------------------------

    /// Apply a pending per-window focus request (overlay or detached render).
    pub(crate) fn apply_lab_pending_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.lab_editor.pending_focus.take() else {
            return;
        };
        match target {
            LabFocusTarget::Editor if self.genome_lab.tab() == GenomeLabTab::Sandbox => {
                let handle = self.lab_editor.sandbox_viewport.focus_handle(cx);
                window.focus(&handle, cx);
            }
            LabFocusTarget::Editor => {
                let viewport = self.lab_editor.viewport.clone();
                viewport.update(cx, |vp, cx| vp.focus_self(window, cx));
            }
            LabFocusTarget::FindQuery => {
                let input = self.lab_editor.find_query_input.clone();
                input.update(cx, |input, cx| input.focus_self(window, cx));
            }
            LabFocusTarget::GoToLine => {
                let input = self.lab_editor.goto_input.clone();
                input.update(cx, |input, cx| input.focus_self(window, cx));
            }
            LabFocusTarget::Problems => {
                window.focus(&self.lab_editor.problems_focus, cx);
            }
            LabFocusTarget::Outline => {
                window.focus(&self.lab_editor.outline_focus, cx);
            }
            LabFocusTarget::Explorer => {
                let handle = self
                    .lab_editor
                    .explorer_panel
                    .read_with(cx, |panel, app| panel.focus_handle(app));
                window.focus(&handle, cx);
            }
        }
    }

    pub(crate) fn lab_editor_focused(&self, window: &Window, cx: &App) -> bool {
        self.lab_editor
            .viewport
            .read_with(cx, |vp, _| vp.focus_handle_ref().is_focused(window))
    }

    fn sync_lab_editor_language(&mut self, cx: &mut Context<Self>) {
        let lang = self.ui.language;
        if self.lab_editor.language == lang {
            return;
        }
        self.lab_editor.language = lang;
        self.lab_editor.problems.set_language(editor_language(lang));
        let editor_lang = editor_language(lang);
        let viewport = self.lab_editor.viewport.clone();
        viewport.update(cx, |vp, vcx| {
            if vp.language() != editor_lang {
                vp.set_language(editor_lang);
                vcx.notify();
            }
        });
        let query = tr(lang, "lab.find.query_placeholder");
        let replace = tr(lang, "lab.find.replace_placeholder");
        let goto = tr(lang, "lab.editor.goto_placeholder");
        let gene_filter = tr(lang, "lab.genes.filter_placeholder");
        let opcode_filter = tr(lang, "lab.opcodes.filter_placeholder");
        let find_query = self.lab_editor.find_query_input.clone();
        find_query.update(cx, |input, cx| input.set_placeholder(query, cx));
        let find_replace = self.lab_editor.find_replace_input.clone();
        find_replace.update(cx, |input, cx| input.set_placeholder(replace, cx));
        let goto_input = self.lab_editor.goto_input.clone();
        goto_input.update(cx, |input, cx| input.set_placeholder(goto, cx));
        let gene_filter_input = self.lab_editor.gene_filter_input.clone();
        gene_filter_input.update(cx, |input, cx| input.set_placeholder(gene_filter, cx));
        let opcode_filter_input = self.lab_editor.opcode_filter_input.clone();
        opcode_filter_input.update(cx, |input, cx| input.set_placeholder(opcode_filter, cx));
        let panel = self.lab_editor.explorer_panel.clone();
        panel.update(cx, |panel, pcx| {
            if panel.language() != editor_lang {
                panel.set_language(editor_lang);
                pcx.notify();
            }
        });
    }

    pub(crate) fn sync_lab_explorer_source(&mut self, source: &str, cx: &mut Context<Self>) {
        if self.lab_editor.explorer_event_active {
            self.lab_editor.pending_explorer_source = Some(source.to_string());
            return;
        }
        self.lab_editor.pending_explorer_source = None;
        let clear_patch = std::mem::take(&mut self.lab_editor.pending_explorer_clear_patch);
        let lang = editor_language(self.ui.language);
        let panel = self.lab_editor.explorer_panel.clone();
        let needs_update = clear_patch
            || panel.read_with(cx, |panel, _| {
                panel.model().source() != source || panel.language() != lang
            });
        if !needs_update {
            return;
        }
        panel.update(cx, |panel, pcx| {
            if clear_patch {
                panel.model_mut().take_pending_patch();
            }
            if panel.model().source() != source {
                panel.refresh(source);
            }
            if panel.language() != lang {
                panel.set_language(lang);
            }
            pcx.notify();
        });
    }

    pub(crate) fn on_lab_explorer_event(
        &mut self,
        event: &ExplorerPanelEvent,
        cx: &mut Context<Self>,
    ) {
        self.lab_editor.explorer_event_active = true;
        match event {
            ExplorerPanelEvent::SelectionChanged(selection) => {
                if let Some(span) = selection.source_span {
                    self.lab_editor.suppress_explorer_sync = true;
                    let line = selection.source_line.map(|line| line.saturating_sub(1));
                    self.set_lab_selection(Selection::caret(span.start), line, cx);
                    self.lab_editor.suppress_explorer_sync = false;
                }
            }
            ExplorerPanelEvent::EditCommitted(result) => {
                self.apply_lab_explorer_patch_result(result, cx);
            }
        }
        self.lab_editor.explorer_event_active = false;
        cx.notify();
    }

    pub(crate) fn apply_lab_explorer_patch_result(
        &mut self,
        result: &Result<vitagene_genome_editor::PatchResult, vitagene_genome_editor::ExplorerError>,
        cx: &mut Context<Self>,
    ) {
        let patch = match result {
            Ok(patch) => patch.clone(),
            Err(error) => {
                self.lab_editor.notice_key = Some("lab.explorer.patch_failed");
                self.lab_editor.notice_detail = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        let viewport = self.lab_editor.viewport.clone();
        let requested = patch.clone();
        let outcome = viewport.update(cx, |vp, vcx| {
            let result = vp
                .model_mut()
                .edit_document(|document| requested.apply_to_document(document));
            vcx.notify();
            result
        });
        match outcome {
            Ok(changed) => {
                self.lab_editor.notice_key = Some("lab.explorer.patch_applied");
                self.lab_editor.notice_detail = Some(if patch.warnings.is_empty() {
                    format!("0x{:08X}", patch.new_word)
                } else {
                    patch
                        .warnings
                        .iter()
                        .map(|warning| warning.message())
                        .collect::<Vec<_>>()
                        .join("; ")
                });
                let source = if changed {
                    self.pull_lab_editor_document(cx);
                    self.genome_lab.invalidate_derived_after_buffer_patch();
                    let source = self.genome_lab.edit_buffer().to_string();
                    self.lab_editor_flush_diagnostics(cx);
                    source
                } else {
                    self.lab_editor
                        .viewport
                        .read_with(cx, |vp, _| vp.model().source().to_string())
                };
                self.lab_editor.pending_explorer_source = Some(source);
                self.lab_editor.pending_explorer_clear_patch = true;
            }
            Err(error) => {
                self.lab_editor.notice_key = Some("lab.explorer.patch_failed");
                self.lab_editor.notice_detail = Some(error.to_string());
                self.lab_editor.pending_explorer_source =
                    Some(self.genome_lab.edit_buffer().to_string());
                self.lab_editor.pending_explorer_clear_patch = true;
            }
        }
        cx.notify();
    }

    /// Synchronize the editor viewport with the active draft and the active
    /// draft with any unpulled viewport edits. Safe to call on every render
    /// and before draft commits.
    pub(crate) fn sync_lab_editor(&mut self, cx: &mut Context<Self>) {
        self.sync_lab_editor_language(cx);
        let active_tab_id = self.genome_lab.active_tab_id();
        let state_source = self.genome_lab.edit_buffer().to_string();
        let state_cursor = self.genome_lab.cursor();
        let state_document = self.genome_lab.editor_document().clone();
        let (viewport_revision, viewport_source, viewport_dirty, viewport_binding) =
            self.lab_editor.viewport.read_with(cx, |vp, _| {
                let document = vp.model().document();
                (
                    document.revision(),
                    vp.model().source().to_string(),
                    document.is_dirty(),
                    document.draft_binding(),
                )
            });
        let state_dirty = state_document.is_dirty();
        let state_binding = state_document.draft_binding();
        let tab_changed = self.lab_editor.sync_tab_id != Some(active_tab_id);
        let viewport_changed = viewport_revision != self.lab_editor.last_synced_viewport_revision;
        let metadata_changed = viewport_dirty != state_dirty || viewport_binding != state_binding;
        if tab_changed || viewport_source != state_source || metadata_changed {
            if !tab_changed && viewport_changed {
                self.pull_lab_editor_document(cx);
            } else {
                let preserve_view = !tab_changed && viewport_source == state_source;
                let mut document = if state_document.source() == state_source {
                    state_document
                } else {
                    EditorDocument::new(state_source.clone())
                };
                let byte_cursor = char_to_byte(&state_source, state_cursor);
                if !preserve_view {
                    document.set_selection(Selection::caret(byte_cursor));
                }
                let scroll = px(self.genome_lab_scroll_offset.max(0.0));
                let viewport = self.lab_editor.viewport.clone();
                let revision = document.revision();
                viewport.update(cx, |vp, vcx| {
                    if preserve_view {
                        let selection = vp.model().selection();
                        let current_scroll = vp.model().scroll_top();
                        vp.model_mut().set_document_keep_scroll(document);
                        vp.model_mut().set_selection(selection);
                        vp.model_mut().set_scroll_top(current_scroll);
                    } else {
                        vp.model_mut().set_document(document);
                        vp.model_mut().set_scroll_top(scroll);
                        vp.dismiss_assistants(vcx);
                        vp.reset_cursor_blink(vcx);
                    }
                });
                self.lab_editor.sync_tab_id = Some(active_tab_id);
                self.lab_editor.last_synced_viewport_revision = revision;
                self.lab_editor.folding = self
                    .lab_editor
                    .viewport
                    .read_with(cx, |vp, _| vp.model().folding().clone());
                self.refresh_lab_editor_derived(&state_source);
                if self.lab_editor.find_open {
                    self.lab_editor.find.refresh(&state_source, byte_cursor);
                }
                self.rebuild_lab_problems_now(&state_source);
            }
        }
        if self.lab_editor.sync_tab_id != Some(active_tab_id) {
            self.lab_editor.sync_tab_id = Some(active_tab_id);
        }
        let explorer_source = self.genome_lab.edit_buffer().to_string();
        self.sync_lab_explorer_source(&explorer_source, cx);
        if self.genome_lab.tab() == GenomeLabTab::Sandbox {
            self.sync_lab_sandbox_viewport(cx);
        }
    }

    fn refresh_lab_editor_derived(&mut self, source: &str) {
        self.lab_editor.outline.refresh(source);
        self.lab_editor.refresh_gene_outline(source);
        if self.lab_editor.find_open {
            let query = self.lab_editor.find.query().to_string();
            let replacement = self.lab_editor.find.replace_text().to_string();
            let replace_mode = self.lab_editor.find.replace_mode();
            let options = self.lab_editor.find.options();
            self.lab_editor.find = FindReplaceModel::new();
            self.lab_editor.find.set_query(query);
            self.lab_editor.find.set_replace_text(replacement);
            self.lab_editor.find.set_replace_mode(replace_mode);
            self.lab_editor.find.set_options(options);
        }
    }

    fn rebuild_lab_problems_now(&mut self, source: &str) {
        self.lab_editor.diagnostics = DiagnosticsEngine::new();
        let revision = self.genome_lab.editor_document().revision();
        self.lab_editor.diagnostics.observe(source, revision);
        let debounce = self.lab_editor.diagnostics.debounce();
        let _ = self.lab_editor.diagnostics.tick(debounce);
        self.flush_lab_problems_from_engine(source);
        self.lab_editor.diagnostics_tick_at = None;
    }

    fn flush_lab_problems_from_engine(&mut self, source: &str) {
        let snapshot = self.lab_editor.diagnostics.snapshot();
        let diagnostics: Vec<Diagnostic> = snapshot.all_diagnostics().cloned().collect();
        self.lab_editor.problems.update(source, &diagnostics);
    }

    pub(crate) fn lab_editor_observe_diagnostics(&mut self, source: &str, revision: u64) {
        if self.lab_editor.diagnostics.observe(source, revision) {
            self.lab_editor.diagnostics_tick_at = Some(Instant::now());
        }
    }

    /// Advance the debounced diagnostics engine and update Problems when due.
    pub(crate) fn lab_editor_tick_diagnostics(
        &mut self,
        elapsed: Duration,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.lab_editor.diagnostics.is_pending() {
            return false;
        }
        if !self.lab_editor.diagnostics.tick(elapsed) {
            return false;
        }
        let source = self
            .lab_editor
            .viewport
            .read_with(cx, |vp, _| vp.model().source().to_string());
        self.flush_lab_problems_from_engine(&source);
        self.lab_editor.diagnostics_tick_at = None;
        cx.notify();
        true
    }

    /// Force the pending debounced validation to run immediately (used by
    /// tests and explicit repair actions such as quick fixes).
    pub(crate) fn lab_editor_flush_diagnostics(&mut self, cx: &mut Context<Self>) {
        let debounce = self.lab_editor.diagnostics.debounce();
        let _ = self.lab_editor_tick_diagnostics(debounce, cx);
    }

    pub(crate) fn lab_editor_on_frame(&mut self, now: Instant, cx: &mut Context<Self>) {
        if !self.lab_editor.diagnostics.is_pending() {
            return;
        }
        let Some(last) = self.lab_editor.diagnostics_tick_at else {
            self.lab_editor.diagnostics_tick_at = Some(now);
            return;
        };
        let elapsed = now.saturating_duration_since(last);
        if elapsed.is_zero() {
            return;
        }
        self.lab_editor.diagnostics_tick_at = Some(now);
        let _ = self.lab_editor_tick_diagnostics(elapsed, cx);
    }

    fn update_detached_editor_mirror(
        &mut self,
        cursor: usize,
        selection: Option<(usize, usize)>,
        scroll_offset: f32,
    ) {
        if !self.ui.genome_editor_detached {
            return;
        }
        let tab_id = self.genome_lab.active_tab_id();
        let slot = &mut self.detached.genome_editor;
        slot.view_state.document_tab_id = Some(tab_id);
        slot.view_state.cursor = cursor;
        slot.view_state.selection = selection;
        slot.view_state.scroll_offset = scroll_offset;
    }

    fn pull_lab_editor_document(&mut self, cx: &mut Context<Self>) {
        let (document, source, selection, scroll_top) =
            self.lab_editor.viewport.read_with(cx, |vp, _| {
                let model = vp.model();
                (
                    model.document().clone(),
                    model.source().to_string(),
                    model.selection(),
                    model.scroll_top().as_f32(),
                )
            });
        let revision = document.revision();
        let cursor = byte_to_char(&source, selection.head());
        let selection_chars = if selection.is_caret() {
            None
        } else {
            Some((
                byte_to_char(&source, selection.start()),
                byte_to_char(&source, selection.end()),
            ))
        };
        if source != self.genome_lab.edit_buffer() {
            self.lab_notice = None;
        }
        self.genome_lab.sync_from_editor_document(document, cursor);
        self.genome_lab_selection = selection_chars;
        self.genome_lab_scroll_offset = scroll_top.max(0.0);
        {
            let tab = self.genome_lab.active_tab_mut();
            tab.selection = selection_chars;
            tab.scroll_offset = self.genome_lab_scroll_offset;
        }
        self.update_detached_editor_mirror(cursor, selection_chars, self.genome_lab_scroll_offset);
        self.lab_editor.sync_tab_id = Some(self.genome_lab.active_tab_id());
        self.lab_editor.last_synced_viewport_revision = revision;
        self.lab_editor.outline.refresh(&source);
        self.lab_editor.refresh_gene_outline(&source);
        self.lab_editor.folding = self
            .lab_editor
            .viewport
            .read_with(cx, |vp, _| vp.model().folding().clone());
        self.lab_editor_observe_diagnostics(&source, revision);
        if self.lab_editor.find_open {
            let caret = selection.head();
            self.lab_editor.find.refresh(&source, caret);
        }
        self.sync_lab_explorer_source(&source, cx);
        cx.notify();
    }

    fn pull_lab_editor_selection(&mut self, cx: &mut Context<Self>) {
        let (selector, scroll_top) = self.lab_editor.viewport.read_with(cx, |vp, _| {
            (vp.model().selection(), vp.model().scroll_top().as_f32())
        });
        let source = self.genome_lab.edit_buffer().to_string();
        let cursor = byte_to_char(&source, selector.head());
        let selection_chars = if selector.is_caret() {
            None
        } else {
            Some((
                byte_to_char(&source, selector.start()),
                byte_to_char(&source, selector.end()),
            ))
        };
        self.genome_lab.set_cursor(cursor);
        self.genome_lab_selection = selection_chars;
        self.genome_lab_scroll_offset = scroll_top.max(0.0);
        {
            let tab = self.genome_lab.active_tab_mut();
            tab.selection = selection_chars;
            tab.scroll_offset = self.genome_lab_scroll_offset;
        }
        self.update_detached_editor_mirror(cursor, selection_chars, self.genome_lab_scroll_offset);
        self.lab_editor.folding = self
            .lab_editor
            .viewport
            .read_with(cx, |vp, _| vp.model().folding().clone());
        if !self.lab_editor.suppress_explorer_sync {
            let offset = selector.head();
            let panel = self.lab_editor.explorer_panel.clone();
            panel.update(cx, |panel, pcx| {
                let selection = panel.model().selection().clone();
                let stays_in_selected = selection
                    .source_span
                    .is_some_and(|span| span.contains_inclusive(offset))
                    && selection.assembly_row.is_some();
                if !stays_in_selected && panel.model_mut().select_source(offset).is_some() {
                    pcx.notify();
                }
            });
        }
        cx.notify();
    }

    pub(crate) fn on_lab_editor_event(
        &mut self,
        event: &EditorViewportEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            EditorViewportEvent::DocumentChanged { .. } => self.pull_lab_editor_document(cx),
            EditorViewportEvent::SelectionChanged { .. } => self.pull_lab_editor_selection(cx),
            EditorViewportEvent::Shortcut(shortcut) => {
                self.handle_lab_editor_shortcut(*shortcut, cx);
            }
            EditorViewportEvent::FoldingChanged { folded_count } => {
                self.lab_editor.folding = self
                    .lab_editor
                    .viewport
                    .read_with(cx, |vp, _| vp.model().folding().clone());
                if self.lab_editor.fold_notice_key.is_none() {
                    self.lab_editor.fold_notice_key = Some(if *folded_count == 0 {
                        "lab.editor.unfolded"
                    } else {
                        "lab.editor.folded"
                    });
                }
                cx.notify();
            }
        }
    }

    pub(super) fn mutate_lab_document<R>(
        &mut self,
        edit: impl FnOnce(&mut EditorDocument) -> R,
        cx: &mut Context<Self>,
    ) -> R {
        let viewport = self.lab_editor.viewport.clone();
        let result = viewport.update(cx, |vp, vcx| {
            let result = vp.model_mut().edit_document(edit);
            vcx.notify();
            result
        });
        self.pull_lab_editor_document(cx);
        result
    }

    pub(crate) fn set_lab_selection(
        &mut self,
        selection: Selection,
        line_index: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let viewport = self.lab_editor.viewport.clone();
        viewport.update(cx, |vp, vcx| {
            {
                let model = vp.model_mut();
                model.set_selection(selection);
                if let Some(line) = line_index {
                    model.scroll_to_line(line);
                    model.ensure_line_visible(line);
                } else {
                    model.scroll_into_view(selection.head());
                }
            }
            vp.refresh_signature_help();
            vcx.notify();
        });
        self.pull_lab_editor_selection(cx);
    }

    // ------------------------------------------------------------------
    // Input events
    // ------------------------------------------------------------------

    pub(crate) fn on_lab_input_event(&mut self, event: &LabInputEvent, cx: &mut Context<Self>) {
        match event {
            LabInputEvent::Changed { id, text } => match id {
                LabInputId::FindQuery => {
                    self.lab_editor.find.set_query(text.clone());
                    self.refresh_find_matches(cx);
                }
                LabInputId::FindReplace => {
                    self.lab_editor.find.set_replace_text(text.clone());
                }
                LabInputId::GoToLine => {
                    self.lab_editor.goto_error = None;
                }
                LabInputId::GeneFilter => {
                    self.lab_editor.set_gene_filter_query(text.clone());
                }
                LabInputId::OpcodeFilter => {
                    let lang = self.ui.language;
                    self.lab_editor.opcode_palette.set_query(text.clone());
                    self.lab_editor.opcode_palette.select_index(0, lang);
                }
            },
            LabInputEvent::Submitted { id, text } => match id {
                LabInputId::FindQuery => {
                    self.lab_editor.find.set_query(text.clone());
                    self.refresh_find_matches(cx);
                    self.lab_editor_find_step(true, cx);
                    self.lab_editor.pending_focus = Some(LabFocusTarget::FindQuery);
                }
                LabInputId::FindReplace => {
                    self.lab_editor.find.set_replace_text(text.clone());
                    self.lab_editor_replace_current(cx);
                    self.lab_editor.pending_focus = Some(LabFocusTarget::FindQuery);
                }
                LabInputId::GoToLine => {
                    self.lab_editor_apply_goto(text, cx);
                }
                LabInputId::GeneFilter => {
                    if let Some(symbol_index) = self.lab_editor.selected_gene_symbol {
                        self.lab_editor_navigate_gene_symbol(symbol_index, cx);
                    }
                }
                LabInputId::OpcodeFilter => {
                    let lang = self.ui.language;
                    self.lab_editor.opcode_palette.set_query(text.clone());
                    self.lab_editor.opcode_palette.select_index(0, lang);
                    self.lab_editor_insert_selected_opcode(cx);
                }
            },
            LabInputEvent::Cancelled { id } => match id {
                LabInputId::FindQuery | LabInputId::FindReplace => {
                    self.lab_editor_close_find(cx);
                }
                LabInputId::GoToLine => {
                    self.lab_editor_close_goto(cx);
                }
                LabInputId::GeneFilter => {
                    self.lab_editor.set_gene_filter_query(String::new());
                    let input = self.lab_editor.gene_filter_input.clone();
                    input.update(cx, |input, cx| input.set_text(String::new(), cx));
                    self.lab_editor.pending_focus = Some(LabFocusTarget::Editor);
                }
                LabInputId::OpcodeFilter => {
                    self.lab_editor.opcode_palette.clear();
                    let input = self.lab_editor.opcode_filter_input.clone();
                    input.update(cx, |input, cx| input.set_text(String::new(), cx));
                    self.lab_editor.pending_focus = Some(LabFocusTarget::Editor);
                }
            },
        }
        cx.notify();
    }

    fn refresh_find_matches(&mut self, cx: &mut Context<Self>) {
        let (source, caret) = self.lab_editor.viewport.read_with(cx, |vp, _| {
            let model = vp.model();
            (model.source().to_string(), model.selection().head())
        });
        self.lab_editor.find.refresh(&source, caret);
    }

    // ------------------------------------------------------------------
    // Shortcut dispatch and editor commands
    // ------------------------------------------------------------------

    pub(crate) fn handle_lab_editor_shortcut(
        &mut self,
        shortcut: EditorShortcut,
        cx: &mut Context<Self>,
    ) {
        match shortcut {
            EditorShortcut::Find => self.lab_editor_open_find(false, cx),
            EditorShortcut::Replace => self.lab_editor_open_find(true, cx),
            EditorShortcut::FindNext => {
                if self.lab_editor.find.query().is_empty() {
                    self.lab_editor_open_find(false, cx);
                } else {
                    self.lab_editor_find_step(true, cx);
                }
            }
            EditorShortcut::FindPrevious => {
                if self.lab_editor.find.query().is_empty() {
                    self.lab_editor_open_find(false, cx);
                } else {
                    self.lab_editor_find_step(false, cx);
                }
            }
            EditorShortcut::ReplaceAll => {
                if self.lab_editor.find.query().is_empty() {
                    self.lab_editor_open_find(true, cx);
                } else {
                    self.lab_editor_replace_all(cx);
                }
            }
            EditorShortcut::GoToLine => self.lab_editor_open_goto(cx),
            EditorShortcut::Outline => self.lab_editor_toggle_outline(cx),
            EditorShortcut::ToggleFold => self.lab_editor_toggle_fold(cx),
            EditorShortcut::FoldAll => {
                let viewport = self.lab_editor.viewport.clone();
                viewport.update(cx, |vp, vcx| {
                    vp.model_mut().fold_all();
                    vcx.notify();
                });
                self.lab_editor.folding = self
                    .lab_editor
                    .viewport
                    .read_with(cx, |vp, _| vp.model().folding().clone());
                self.lab_editor.fold_notice_key = Some("lab.editor.folded");
                cx.notify();
            }
            EditorShortcut::UnfoldAll => {
                let viewport = self.lab_editor.viewport.clone();
                viewport.update(cx, |vp, vcx| {
                    vp.model_mut().unfold_all();
                    vcx.notify();
                });
                self.lab_editor.folding = self
                    .lab_editor
                    .viewport
                    .read_with(cx, |vp, _| vp.model().folding().clone());
                self.lab_editor.fold_notice_key = Some("lab.editor.unfolded");
                cx.notify();
            }
            EditorShortcut::Completion => {
                let viewport = self.lab_editor.viewport.clone();
                viewport.update(cx, |vp, vcx| {
                    vp.open_completion_explicit(vcx);
                });
            }
            EditorShortcut::GoToDefinition => {
                let viewport = self.lab_editor.viewport.clone();
                viewport.update(cx, |vp, vcx| {
                    vp.go_to_definition_at_caret(vcx);
                });
            }
            EditorShortcut::FindReferences => {
                let viewport = self.lab_editor.viewport.clone();
                viewport.update(cx, |vp, vcx| {
                    vp.find_references_at_caret(vcx);
                });
            }
            EditorShortcut::DuplicateLine => {
                self.lab_editor_power_op(duplicate_line, cx);
            }
            EditorShortcut::DuplicateSelection => {
                self.lab_editor_power_op(duplicate_selection, cx);
            }
            EditorShortcut::MoveLineUp => {
                self.lab_editor_power_op(move_lines_up, cx);
            }
            EditorShortcut::MoveLineDown => {
                self.lab_editor_power_op(move_lines_down, cx);
            }
            EditorShortcut::DeleteLine => {
                self.lab_editor_power_op(delete_current_line, cx);
            }
            EditorShortcut::ToggleLineComment => {
                self.lab_editor_power_op(toggle_line_comment, cx);
            }
            EditorShortcut::MatchBracket => self.lab_editor_match_bracket(cx),
            EditorShortcut::FormatDocument => self.lab_editor_format_document(cx),
            EditorShortcut::Save => {
                self.genome_lab_file_save_action(cx);
            }
            EditorShortcut::SaveAs => {
                self.genome_lab_save_as_action(cx);
            }
            EditorShortcut::Open => {
                self.genome_lab_open_prompt(cx);
            }
            EditorShortcut::NewTab => {
                self.genome_lab_new_empty_tab(cx);
            }
            EditorShortcut::CloseTab => {
                self.genome_lab_request_close_active_tab(cx);
            }
            EditorShortcut::NextTab => {
                self.genome_lab_cycle_tab(true, cx);
            }
            EditorShortcut::PreviousTab => {
                self.genome_lab_cycle_tab(false, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn lab_editor_open_find(&mut self, replace_mode: bool, cx: &mut Context<Self>) {
        self.sync_lab_editor(cx);
        if self.genome_lab.draft().is_none() && self.genome_lab.edit_buffer().is_empty() {
            self.lab_editor.notice_key = Some("lab.editor.no_draft");
            cx.notify();
            return;
        }
        let (source, selection) = self.lab_editor.viewport.read_with(cx, |vp, _| {
            (vp.model().source().to_string(), vp.model().selection())
        });
        let prefill = if !selection.is_caret() {
            source
                .get(selection.start()..selection.end())
                .filter(|text| !text.contains('\n'))
                .unwrap_or("")
                .to_string()
        } else {
            self.lab_editor.find.query().to_string()
        };
        self.lab_editor.find_open = true;
        self.lab_editor.find.set_replace_mode(replace_mode);
        if !prefill.is_empty() {
            self.lab_editor.find.set_query(prefill.clone());
            let input = self.lab_editor.find_query_input.clone();
            input.update(cx, |input, cx| input.set_text(prefill, cx));
        }
        let caret = selection.head();
        self.lab_editor.find.refresh(&source, caret);
        self.lab_editor.pending_focus = Some(LabFocusTarget::FindQuery);
        cx.notify();
    }

    pub(crate) fn lab_editor_close_find(&mut self, cx: &mut Context<Self>) {
        self.lab_editor.find_open = false;
        self.lab_editor.find.set_replace_mode(false);
        self.lab_editor.pending_focus = Some(LabFocusTarget::Editor);
        cx.notify();
    }

    pub(crate) fn lab_editor_find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let (source, caret) = self.lab_editor.viewport.read_with(cx, |vp, _| {
            let model = vp.model();
            let selection = model.selection();
            let caret = if forward {
                selection.end()
            } else {
                selection.start()
            };
            (model.source().to_string(), caret)
        });
        let found = if forward {
            self.lab_editor.find.next(&source, caret)
        } else {
            self.lab_editor.find.previous(&source, caret)
        };
        if let Some(found) = found {
            self.set_lab_selection(
                Selection::new(found.span.start, found.span.end),
                Some(found.line.saturating_sub(1)),
                cx,
            );
        }
        cx.notify();
    }

    pub(crate) fn lab_editor_replace_current(&mut self, cx: &mut Context<Self>) {
        let query = self.lab_editor.find.query().to_string();
        if query.is_empty() {
            return;
        }
        let replacement = self.lab_editor.find.replace_text().to_string();
        let options = self.lab_editor.find.options();
        let result = self.mutate_lab_document(
            |document| core_replace_current(document, &query, &replacement, options),
            cx,
        );
        if result.changed {
            self.lab_editor.notice_key = Some("lab.editor.replaced_one");
            self.lab_editor.notice_detail = Some(result.replaced.to_string());
            self.refresh_find_matches(cx);
            self.lab_editor_flush_diagnostics(cx);
        }
        cx.notify();
    }

    pub(crate) fn lab_editor_replace_all(&mut self, cx: &mut Context<Self>) {
        self.sync_lab_editor(cx);
        let query = self.lab_editor.find.query().to_string();
        if query.is_empty() {
            return;
        }
        let replacement = self.lab_editor.find.replace_text().to_string();
        let options = self.lab_editor.find.options();
        let result = self.mutate_lab_document(
            |document| core_replace_all(document, &query, &replacement, options),
            cx,
        );
        if result.changed {
            self.lab_editor.notice_key = Some("lab.editor.replaced");
            self.lab_editor.notice_detail = Some(result.replaced.to_string());
            self.refresh_find_matches(cx);
            self.lab_editor_flush_diagnostics(cx);
        }
        cx.notify();
    }

    pub(crate) fn lab_editor_open_goto(&mut self, cx: &mut Context<Self>) {
        self.lab_editor.goto_open = true;
        self.lab_editor.goto_error = None;
        let input = self.lab_editor.goto_input.clone();
        input.update(cx, |input, cx| input.set_text(String::new(), cx));
        self.lab_editor.pending_focus = Some(LabFocusTarget::GoToLine);
        cx.notify();
    }

    pub(crate) fn lab_editor_close_goto(&mut self, cx: &mut Context<Self>) {
        self.lab_editor.goto_open = false;
        self.lab_editor.goto_error = None;
        self.lab_editor.pending_focus = Some(LabFocusTarget::Editor);
        cx.notify();
    }

    pub(crate) fn lab_editor_apply_goto(&mut self, input: &str, cx: &mut Context<Self>) {
        match goto::try_parse_goto_input(input) {
            Err(error) => {
                self.lab_editor.goto_error = Some(match error {
                    goto::GoToError::Empty => "lab.editor.goto.err.empty",
                    goto::GoToError::InvalidSyntax => "lab.editor.goto.err.syntax",
                    goto::GoToError::InvalidNumber => "lab.editor.goto.err.number",
                });
                self.lab_editor.pending_focus = Some(LabFocusTarget::GoToLine);
            }
            Ok(target) => {
                let source = self
                    .lab_editor
                    .viewport
                    .read_with(cx, |vp, _| vp.model().source().to_string());
                let resolved = goto::resolve_goto_target(&source, target);
                self.lab_editor.goto_open = false;
                self.lab_editor.goto_error = None;
                self.set_lab_selection(resolved.selection, Some(resolved.line_index), cx);
                self.lab_editor.pending_focus = Some(LabFocusTarget::Editor);
            }
        }
        cx.notify();
    }

    pub(crate) fn lab_editor_toggle_outline(&mut self, cx: &mut Context<Self>) {
        self.sync_lab_editor(cx);
        self.lab_editor.outline_open = !self.lab_editor.outline_open;
        if self.lab_editor.outline_open {
            let source = self
                .lab_editor
                .viewport
                .read_with(cx, |vp, _| vp.model().source().to_string());
            self.lab_editor.outline.refresh(&source);
            self.lab_editor.pending_focus = Some(LabFocusTarget::Outline);
        } else if self.lab_editor.pending_focus == Some(LabFocusTarget::Outline) {
            self.lab_editor.pending_focus = Some(LabFocusTarget::Editor);
        }
        cx.notify();
    }

    pub(crate) fn lab_editor_navigate_outline_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(target) = self.lab_editor.outline.select_row(row) else {
            return;
        };
        self.set_lab_selection(target.selection, Some(target.line_index), cx);
        self.lab_editor.pending_focus = Some(LabFocusTarget::Editor);
        cx.notify();
    }

    pub(crate) fn lab_editor_outline_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        match key {
            "up" => {
                let _ = self.lab_editor.outline.move_selection(-1);
            }
            "down" => {
                let _ = self.lab_editor.outline.move_selection(1);
            }
            "home" => {
                let _ = self.lab_editor.outline.select_row(0);
            }
            "end" => {
                let count = self.lab_editor.outline.visible_row_count();
                if count > 0 {
                    let _ = self.lab_editor.outline.select_row(count - 1);
                }
            }
            "enter" => {
                if let Some(target) = self.lab_editor.outline.navigate_selected() {
                    self.set_lab_selection(target.selection, Some(target.line_index), cx);
                    self.lab_editor.pending_focus = Some(LabFocusTarget::Editor);
                }
            }
            "escape" | "esc" => {
                self.lab_editor.outline_open = false;
                self.lab_editor.pending_focus = Some(LabFocusTarget::Editor);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn lab_editor_toggle_fold(&mut self, cx: &mut Context<Self>) {
        let viewport = self.lab_editor.viewport.clone();
        let changed = viewport.update(cx, |vp, vcx| {
            let offset = vp.model().selection().head();
            let changed = vp.model_mut().toggle_fold_at_offset(offset);
            vcx.notify();
            changed
        });
        self.lab_editor.folding = self
            .lab_editor
            .viewport
            .read_with(cx, |vp, _| vp.model().folding().clone());
        self.lab_editor.fold_notice_key = Some(if changed {
            "lab.editor.folded"
        } else {
            "lab.editor.no_fold"
        });
        cx.notify();
    }

    fn lab_editor_power_op(
        &mut self,
        operation: fn(&mut EditorDocument) -> bool,
        cx: &mut Context<Self>,
    ) {
        let changed = self.mutate_lab_document(operation, cx);
        if changed {
            self.lab_editor_flush_diagnostics(cx);
        }
        cx.notify();
    }

    fn lab_editor_match_bracket(&mut self, cx: &mut Context<Self>) {
        let (source, selection) = self.lab_editor.viewport.read_with(cx, |vp, _| {
            (vp.model().source().to_string(), vp.model().selection())
        });
        if let Some(matched) = matching_bracket(&source, selection.head()) {
            let head = selection.head();
            let target = if head == matched.open.start {
                matched.close.start
            } else if head == matched.close.start || head == matched.close.end {
                matched.open.start
            } else {
                matched.close.start
            };
            self.set_lab_selection(Selection::caret(target), None, cx);
            self.lab_editor.notice_key = None;
        } else {
            self.lab_editor.notice_key = Some("lab.editor.no_bracket");
            cx.notify();
        }
    }

    pub(crate) fn lab_editor_format_document(&mut self, cx: &mut Context<Self>) {
        self.sync_lab_editor(cx);
        let formatter = Formatter::new();
        let result = self.mutate_lab_document(|document| formatter.apply_to_document(document), cx);
        match result {
            Ok(report) => {
                self.lab_editor.notice_key = Some(if report.changed {
                    "lab.editor.format.done"
                } else {
                    "lab.editor.format.unchanged"
                });
                self.lab_editor.notice_detail = None;
                if report.changed {
                    self.lab_editor_flush_diagnostics(cx);
                }
            }
            Err(error) => {
                self.lab_editor.notice_key = Some(format_error_key(&error));
                self.lab_editor.notice_detail = Some(error.to_string());
            }
        }
        cx.notify();
    }

    /// Format-on-save policy hook: tries to format the active document before
    /// committing `.asm` or exporting `.vgen`. Invalid/non-equivalent sources
    /// are left untouched and reported honestly; save proceeds with the
    /// original text.
    pub(crate) fn lab_editor_format_on_save(&mut self, cx: &mut Context<Self>) {
        if !self.lab_editor.format_on_save || self.genome_lab.draft().is_none() {
            return;
        }
        self.sync_lab_editor(cx);
        let formatter = Formatter::new();
        let result = self.mutate_lab_document(|document| formatter.apply_to_document(document), cx);
        match result {
            Ok(report) => {
                if report.changed {
                    self.lab_editor.notice_key = Some("lab.editor.format_on_save");
                    self.lab_editor.notice_detail = None;
                }
            }
            Err(error) => {
                self.lab_editor.notice_key = Some(format_error_key(&error));
                self.lab_editor.notice_detail = Some(error.to_string());
            }
        }
    }

    // ------------------------------------------------------------------
    // Problems / quick fixes
    // ------------------------------------------------------------------

    pub(crate) fn lab_editor_click_problem(&mut self, row: usize, cx: &mut Context<Self>) {
        let selection = self.lab_editor.problems.click_entry(row);
        if let Some(selection) = selection {
            self.reveal_lab_problem(&selection, cx);
        }
        self.lab_editor.pending_focus = Some(LabFocusTarget::Problems);
        cx.notify();
    }

    fn reveal_lab_problem(
        &mut self,
        selection: &vitagene_ui_editor::ProblemSelection,
        cx: &mut Context<Self>,
    ) {
        let viewport = self.lab_editor.viewport.clone();
        viewport.update(cx, |vp, vcx| {
            let _ = reveal_in_view_model(selection, vp.model_mut());
            vcx.notify();
        });
        self.pull_lab_editor_selection(cx);
    }

    pub(crate) fn lab_editor_open_quick_fix_picker(&mut self, cx: &mut Context<Self>) {
        if !self.lab_editor.problems.picker().is_open() {
            self.lab_editor.problems.open_quick_fix_picker();
        }
        cx.notify();
    }

    pub(crate) fn lab_editor_apply_quick_fix_index(
        &mut self,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let fix: Option<QuickFix> = self
            .lab_editor
            .problems
            .picker()
            .fixes()
            .get(index)
            .cloned();
        let Some(fix) = fix else {
            return;
        };
        self.lab_editor.problems.picker_cancel();
        let result = self.mutate_lab_document(|document| apply_quick_fix(document, &fix), cx);
        match result {
            Ok(true) => {
                self.lab_editor.notice_key = Some("lab.editor.quick_fix.applied");
                self.lab_editor.notice_detail = Some(fix.title.clone());
                self.lab_editor_flush_diagnostics(cx);
                self.genome_lab_validate_action(cx);
                self.lab_editor_flush_diagnostics(cx);
            }
            Ok(false) => {
                self.lab_editor.notice_key = Some("lab.editor.quick_fix.unchanged");
            }
            Err(error) => {
                self.lab_editor.notice_key = Some("lab.editor.quick_fix.failed");
                self.lab_editor.notice_detail = Some(error.to_string());
            }
        }
        cx.notify();
    }

    pub(crate) fn lab_editor_problems_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = match event.keystroke.key.as_str() {
            "up" => Some(ProblemsKey::Up),
            "down" => Some(ProblemsKey::Down),
            "home" => Some(ProblemsKey::Home),
            "end" => Some(ProblemsKey::End),
            "enter" => Some(ProblemsKey::Enter),
            "escape" | "esc" => Some(ProblemsKey::Escape),
            _ => None,
        };
        let Some(key) = key else {
            return;
        };
        let action = self.lab_editor.problems.handle_key(key);
        match action {
            ProblemsAction::Activate(selection) => {
                self.reveal_lab_problem(&selection, cx);
            }
            ProblemsAction::AcceptQuickFix(fix) => {
                let result =
                    self.mutate_lab_document(|document| apply_quick_fix(document, &fix), cx);
                if matches!(result, Ok(true)) {
                    self.lab_editor.notice_key = Some("lab.editor.quick_fix.applied");
                    self.lab_editor.notice_detail = Some(fix.title);
                    self.lab_editor_flush_diagnostics(cx);
                    self.genome_lab_validate_action(cx);
                    self.lab_editor_flush_diagnostics(cx);
                }
            }
            ProblemsAction::Dismissed
            | ProblemsAction::SelectionChanged
            | ProblemsAction::QuickFixSelectionChanged
            | ProblemsAction::None => {}
        }
        cx.stop_propagation();
        cx.notify();
    }
}
