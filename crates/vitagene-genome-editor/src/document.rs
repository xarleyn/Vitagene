//! Editor document boundary.

use crate::buffer::{Selection, TextBuffer};

/// Editor document: source buffer plus selection for one assembly draft.
///
/// The document owns editor-local text state only. Authoritative draft
/// identity, revision, validation and apply gate remain in
/// `vitagene_genome_lab::GenomeLab`; VIT-125 adds document edit operations and
/// revision tracking.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditorDocument {
    buffer: TextBuffer,
}

impl EditorDocument {
    /// Create a document from initial assembly source.
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            buffer: TextBuffer::new(source),
        }
    }

    /// Full assembly source text.
    pub fn source(&self) -> &str {
        self.buffer.as_str()
    }

    /// Underlying text buffer.
    pub fn buffer(&self) -> &TextBuffer {
        &self.buffer
    }

    /// Mutable access to the text buffer for editor-core operations.
    pub fn buffer_mut(&mut self) -> &mut TextBuffer {
        &mut self.buffer
    }

    /// Current selection.
    pub fn selection(&self) -> Selection {
        self.buffer.selection()
    }

    /// Replace the current selection.
    pub fn set_selection(&mut self, selection: Selection) {
        self.buffer.set_selection(selection);
    }
}
