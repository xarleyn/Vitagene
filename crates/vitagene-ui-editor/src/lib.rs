//! GPUI widget shell for the Vitagene genome editor.
//!
//! This crate is a library crate allowed to depend on `gpui` /
//! `gpui_platform` alongside `apps/desktop` (see `AGENTS.md`, ADR-0001 and
//! `docs/adr/0015-genome-editor-core-crates.md`).
//!
//! It owns only presentation: editor viewport, layout metrics, popups, focus
//! and input. Semantic text, syntax, diagnostics and document state live in
//! `vitagene-genome-editor`. The crate must not depend on the world,
//! `SimBridge`, protocol, apply or sandbox logic.
//!
//! VIT-126+ fills this scaffold with the real viewport widget and IntelliSense
//! popups; VIT-123 intentionally ships only a minimal renderable shell.
#![forbid(unsafe_code)]

use gpui::prelude::*;
use gpui::{Context, IntoElement, Render, Window, div};

use vitagene_genome_editor::EditorDocument;

/// GPUI platform launcher re-export for future standalone editor harnesses
/// and tests, without pulling `apps/desktop` into the widget crate.
pub use gpui_platform;

/// Presentation-only state for the genome editor viewport.
#[derive(Debug, Clone, Default)]
pub struct EditorViewShell {
    document: Option<EditorDocument>,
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
        }
    }

    /// Attached headless editor document, if any.
    pub fn document(&self) -> Option<&EditorDocument> {
        self.document.as_ref()
    }

    /// Replace the attached document.
    pub fn set_document(&mut self, document: Option<EditorDocument>) {
        self.document = document;
    }
}

impl Render for EditorViewShell {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let text = self
            .document
            .as_ref()
            .map(|document| document.source().to_string())
            .unwrap_or_default();
        div().id("vitagene-ui-editor-shell").child(text)
    }
}
