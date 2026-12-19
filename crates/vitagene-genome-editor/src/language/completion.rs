//! Completion provider scaffold (VIT-124).

use crate::document::EditorDocument;

/// One completion candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    /// Display label.
    pub label: String,
    /// Optional detail text (for example an operand shape).
    pub detail: Option<String>,
    /// Snippet inserted into the document.
    pub insert_text: String,
}

impl CompletionItem {
    /// Construct a completion item without detail text.
    pub fn new(label: impl Into<String>, insert_text: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            detail: None,
            insert_text: insert_text.into(),
        }
    }

    /// Attach detail text.
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}

/// Completion provider placeholder.
///
/// VIT-124 populates this from shared `InstructionDescriptor` and syntax
/// context.
#[derive(Debug, Clone, Copy, Default)]
pub struct CompletionProvider;

impl CompletionProvider {
    /// Create a provider.
    pub const fn new() -> Self {
        Self
    }

    /// Compute completions at a byte offset in `document`.
    ///
    /// Scaffold: returns no candidates.
    pub fn complete(&self, _document: &EditorDocument, _offset: usize) -> Vec<CompletionItem> {
        Vec::new()
    }
}
