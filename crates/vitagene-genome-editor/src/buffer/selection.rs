//! Selection state for a text buffer.

use crate::syntax::SourceSpan;

/// Selection in UTF-8 byte offsets.
///
/// `anchor` is the fixed side and `head` moves with the caret. A caret is a
/// selection with `anchor == head`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Selection {
    anchor: usize,
    head: usize,
}

impl Selection {
    /// Caret selection at `offset`.
    pub const fn caret(offset: usize) -> Self {
        Self {
            anchor: offset,
            head: offset,
        }
    }

    /// Selection from a fixed anchor to a moving head.
    pub const fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head }
    }

    /// Fixed side of the selection.
    pub const fn anchor(self) -> usize {
        self.anchor
    }

    /// Moving side (caret) of the selection.
    pub const fn head(self) -> usize {
        self.head
    }

    /// True when the selection is a caret with no selected bytes.
    pub const fn is_caret(self) -> bool {
        self.anchor == self.head
    }

    /// Normalized selected byte range.
    pub fn span(self) -> SourceSpan {
        SourceSpan::new(self.anchor.min(self.head), self.anchor.max(self.head))
    }
}
