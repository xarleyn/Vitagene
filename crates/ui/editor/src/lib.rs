//! GPUI viewport and editor widgets for the Vitagene genome editor.
//!
//! This crate is a library crate allowed to depend on `gpui` /
//! `gpui_platform` alongside `apps/desktop` (see `AGENTS.md`, ADR-0001 and
//! `docs/adr/0015-genome-editor-core-crates.md`).
//!
//! It owns only presentation: the virtualized editor viewport, layout metrics,
//! tab expansion, syntax colors, gutter, selection/caret rendering, focus and
//! input. Semantic text, syntax, diagnostics and document state live in
//! `vitagene-genome-editor`. The crate must not depend on the world,
//! `SimBridge`, protocol, apply or sandbox logic.
//!
//! VIT-126 ships the virtualized viewport (visible-line-only shaping and
//! painting, highlighting, gutter, selection/cursor, diagnostics, hit-testing
//! and scroll-into-view). IntelliSense popups and the desktop migration remain
//! follow-up cards.
#![forbid(unsafe_code)]

pub mod assistant;
pub mod explorer;
pub mod find;
pub mod folding;
pub mod highlight;
pub mod measure;
pub mod model;
pub mod outline;
pub mod power_tools;
pub mod problems;
pub mod theme;
pub mod viewport;

use gpui::prelude::*;
use gpui::{Context, Entity, IntoElement, Render, Window, div};

use vitagene_genome_editor::EditorDocument;

pub use crate::assistant::{
    ASSISTANT_POPUP_WIDTH_PX, AssistantNotice, COMPLETION_POPUP_MAX_ROWS, CompletionPopupState,
    EditorAssistantStrings, HoverState, NavigationEntry, NavigationEntryKind, NavigationPickerKind,
    NavigationPickerState, SignatureState,
};
pub use crate::explorer::{
    EXPLORER_EDIT_GLYPH, EXPLORER_FOOTER_HEIGHT_PX, EXPLORER_HEADER_HEIGHT_PX,
    EXPLORER_MAX_EDIT_INPUT_LEN, EXPLORER_ROW_HEIGHT_PX, EXPLORER_SECTION_HEADER_HEIGHT_PX,
    EXPLORER_SELECTED_MARKER, ExplorerLayout, ExplorerModel, ExplorerPanel, ExplorerPanelEvent,
    ExplorerStrings, WordEditState, WordEditTarget,
};
pub use crate::find::{FIND_BAR_HEIGHT_PX, FindBar, FindReplaceModel, FindStatus, FindStrings};
pub use crate::folding::FoldingProjection;
pub use crate::highlight::{HighlightKind, StyledSpan, classify_token};
pub use crate::measure::{EditorTextMeasurer, FixedAdvanceMeasurer, GpuiTextMeasurer};
pub use crate::model::{
    CursorMotion, EditorHit, EditorPoint, EditorViewModel, EditorViewportGeometry, GutterMarker,
    VisibleLine,
};
pub use crate::outline::{
    MAX_OUTLINE_PANEL_ROWS, OUTLINE_HEADER_HEIGHT_PX, OUTLINE_ROW_HEIGHT_PX,
    OUTLINE_SELECTED_MARKER, OutlineGeneEntry, OutlinePanel, OutlinePanelModel, OutlineStrings,
    reveal_outline_target_in_view_model,
};
pub use crate::power_tools::{
    CommandDescriptor, CommandKind, POWER_TOOLS_COMMANDS, bracket_highlight_for_offset,
    bracket_match_for_offset, command_by_id, commands_of_kind, power_tools_commands,
};
pub use crate::problems::{
    PROBLEM_ROW_HEIGHT_PX, PROBLEMS_HEADER_HEIGHT_PX, ProblemCounts, ProblemEntry,
    ProblemSelection, ProblemsAction, ProblemsFilter, ProblemsKey, ProblemsModel, ProblemsPanel,
    ProblemsStrings, QuickFixPicker, reveal_in_view_model,
};
pub use crate::theme::{
    DiagnosticUnderline, EditorLanguage, EditorStrings, EditorTheme, MnemonicPalette, TokenPalette,
    TokenStyle,
};
pub use crate::viewport::{EditorShortcut, EditorViewport, EditorViewportEvent};
/// GPUI platform launcher re-export for standalone editor harnesses and tests,
/// without pulling `apps/desktop` into the widget crate.
pub use gpui_platform;
pub use vitagene_genome::OpcodeCategory;
pub use vitagene_genome_editor::{
    Diagnostic, DiagnosticCategory, DiagnosticSeverity, DiagnosticsEngine, DiagnosticsSnapshot,
    ExplorerSelection, NumberFormat, QuickFix, QuickFixError, QuickFixKind, QuickFixSafety,
    Selection, SourceSpan, TextEdit, Token, TokenKind,
};

/// Compatibility wrapper for the VIT-123 presentation shell.
///
/// New code should embed [`EditorViewport`] directly as an entity. This shell
/// preserves the original constructor/document API and lazily embeds a real
/// viewport entity for its attached document.
#[derive(Default)]
pub struct EditorViewShell {
    document: Option<EditorDocument>,
    viewport: Option<Entity<EditorViewport>>,
}

impl EditorViewShell {
    /// Create an empty editor shell.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a shell with an attached headless editor document.
    pub fn with_document(document: EditorDocument) -> Self {
        Self {
            document: Some(document),
            viewport: None,
        }
    }

    /// Attached headless editor document, if any.
    pub fn document(&self) -> Option<&EditorDocument> {
        self.document.as_ref()
    }

    /// Replace the attached document.
    pub fn set_document(&mut self, document: Option<EditorDocument>) {
        self.document = document;
        self.viewport = None;
    }
}

impl Render for EditorViewShell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.document.is_none() {
            self.viewport = None;
        } else if self.viewport.is_none() {
            let model = EditorViewModel::new(self.document.clone().unwrap_or_default());
            self.viewport = Some(cx.new(|cx| EditorViewport::new(model, cx)));
        }
        let mut root = div().id("vitagene-ui-editor-shell").size_full();
        if let Some(viewport) = &self.viewport {
            root = root.child(viewport.clone());
        }
        root
    }
}
