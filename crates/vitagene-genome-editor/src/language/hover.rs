//! Hover provider scaffold (VIT-124).

use crate::document::EditorDocument;
use crate::syntax::SourceSpan;

/// Hover information for a source range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hover {
    /// Source range covered by the hover.
    pub span: SourceSpan,
    /// Markdown/plain-text explanation.
    pub markdown: String,
}

impl Hover {
    /// Construct hover information.
    pub fn new(span: SourceSpan, markdown: impl Into<String>) -> Self {
        Self {
            span,
            markdown: markdown.into(),
        }
    }
}

/// Hover provider placeholder.
///
/// VIT-124 resolves instructions/operands through shared descriptors.
#[derive(Debug, Clone, Copy, Default)]
pub struct HoverProvider;

impl HoverProvider {
    /// Create a provider.
    pub const fn new() -> Self {
        Self
    }

    /// Resolve hover information at a byte offset in `document`.
    ///
    /// Scaffold: returns no hover.
    pub fn hover(&self, _document: &EditorDocument, _offset: usize) -> Option<Hover> {
        None
    }
}
