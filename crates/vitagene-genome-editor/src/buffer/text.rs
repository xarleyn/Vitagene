//! Text buffer scaffold.

use super::Selection;
use crate::syntax::SourceSpan;

/// Mutable assembly text buffer with selection state.
///
/// The scaffold stores UTF-8 text and a selection. Editing operations,
/// invariants on selection bounds and history integration land in VIT-125.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TextBuffer {
    text: String,
    selection: Selection,
}

impl TextBuffer {
    /// Create a buffer with initial text and a caret at offset `0`.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            selection: Selection::default(),
        }
    }

    /// Full buffer text.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Length in UTF-8 bytes.
    pub fn byte_len(&self) -> usize {
        self.text.len()
    }

    /// True when the buffer contains no text.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Current selection.
    pub const fn selection(&self) -> Selection {
        self.selection
    }

    /// Replace the current selection (bounds are not validated in the
    /// scaffold).
    pub fn set_selection(&mut self, selection: Selection) {
        self.selection = selection;
    }

    /// Slice text for a valid UTF-8 byte range.
    pub fn slice(&self, span: SourceSpan) -> Option<&str> {
        self.text.get(span.start..span.end)
    }
}
