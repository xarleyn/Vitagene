//! Selection state for a text buffer.

use crate::syntax::SourceSpan;

/// Direction of a non-empty selection relative to the moving caret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SelectionDirection {
    /// `head >= anchor` (the caret is at the end of the selection).
    #[default]
    Forward,
    /// `head < anchor` (the caret is at the start of the selection).
    Backward,
}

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

    /// Start of the normalized range.
    pub const fn start(self) -> usize {
        if self.anchor < self.head {
            self.anchor
        } else {
            self.head
        }
    }

    /// End of the normalized range.
    pub const fn end(self) -> usize {
        if self.anchor > self.head {
            self.anchor
        } else {
            self.head
        }
    }

    /// True when the moving caret is left of the fixed anchor.
    pub const fn is_backward(self) -> bool {
        self.head < self.anchor
    }

    /// True when the moving caret is right of (or at) the fixed anchor.
    pub const fn is_forward(self) -> bool {
        self.head >= self.anchor
    }

    /// Selection direction. A caret reports [`SelectionDirection::Forward`].
    pub const fn direction(self) -> SelectionDirection {
        if self.is_backward() {
            SelectionDirection::Backward
        } else {
            SelectionDirection::Forward
        }
    }

    /// Reorder the endpoints into a forward selection (`anchor <= head`).
    pub const fn normalized(self) -> Self {
        if self.anchor <= self.head {
            self
        } else {
            Self::new(self.head, self.anchor)
        }
    }

    /// Collapse the selection to a caret at its moving head.
    pub const fn collapse(self) -> Self {
        Self::caret(self.head)
    }

    /// Collapse the selection to a caret at `offset`.
    pub const fn collapse_to(self, offset: usize) -> Self {
        Self::caret(offset)
    }

    /// Move the head while keeping the anchor fixed.
    pub const fn extend_to(self, head: usize) -> Self {
        Self::new(self.anchor, head)
    }

    /// Replace the fixed anchor.
    pub const fn with_anchor(self, anchor: usize) -> Self {
        Self::new(anchor, self.head)
    }

    /// Replace the moving head.
    pub const fn with_head(self, head: usize) -> Self {
        Self::new(self.anchor, head)
    }
}

/// One primary selection plus optional secondary selections for multi-cursor
/// editing. The editing operations in [`super::TextBuffer`] operate on the
/// primary selection; this container is the data model for future multi-cursor
/// UI and command wiring.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SelectionSet {
    primary: Selection,
    secondary: Vec<Selection>,
}

impl Default for SelectionSet {
    fn default() -> Self {
        Self::new(Selection::default())
    }
}

impl SelectionSet {
    /// Create a set with one primary selection.
    pub fn new(primary: Selection) -> Self {
        Self {
            primary,
            secondary: Vec::new(),
        }
    }

    /// Create a set from a single selection.
    pub fn single(selection: Selection) -> Self {
        Self::new(selection)
    }

    /// Primary selection (used by single-cursor editing operations).
    pub const fn primary(&self) -> Selection {
        self.primary
    }

    /// Secondary selections in insertion order.
    pub fn secondary(&self) -> &[Selection] {
        &self.secondary
    }

    /// Replace the primary selection.
    pub fn set_primary(&mut self, selection: Selection) {
        self.primary = selection;
    }

    /// Number of selections including the primary.
    pub fn len(&self) -> usize {
        1 + self.secondary.len()
    }

    /// A selection set is never empty because it always contains a primary.
    pub fn is_empty(&self) -> bool {
        false
    }

    /// Add a secondary selection. It is stored as-is; call [`Self::normalized`]
    /// to sort and merge overlapping ranges.
    pub fn add(&mut self, selection: Selection) {
        self.secondary.push(selection);
    }

    /// Replace all secondary selections.
    pub fn set_secondary(&mut self, selections: Vec<Selection>) {
        self.secondary = selections;
    }

    /// Remove a secondary selection by index.
    pub fn remove(&mut self, index: usize) -> Option<Selection> {
        if index < self.secondary.len() {
            Some(self.secondary.remove(index))
        } else {
            None
        }
    }

    /// Drop all secondary selections, keeping only the primary.
    pub fn clear_secondary(&mut self) {
        self.secondary.clear();
    }

    /// Iterate over the primary selection followed by the secondary ones.
    pub fn iter(&self) -> impl Iterator<Item = Selection> + '_ {
        std::iter::once(self.primary).chain(self.secondary.iter().copied())
    }

    /// Return a normalized set: selections are converted to forward ranges,
    /// sorted by start offset and overlapping or touching ranges are merged.
    ///
    /// The merged range containing the current primary stays primary; when the
    /// primary was merged into a larger range, that range becomes primary.
    pub fn normalized(&self) -> Self {
        let mut ranges: Vec<SourceSpan> = self.iter().map(|selection| selection.span()).collect();
        ranges.sort_by_key(|span| (span.start, span.end));
        let mut merged: Vec<SourceSpan> = Vec::with_capacity(ranges.len());
        for range in ranges {
            if let Some(last) = merged.last_mut()
                && range.start <= last.end
            {
                if range.end > last.end {
                    last.end = range.end;
                }
                continue;
            }
            merged.push(range);
        }
        let primary_span = self.primary.span();
        let primary_index = merged
            .iter()
            .position(|span| span.start <= primary_span.start && primary_span.end <= span.end)
            .unwrap_or(0);
        let mut forward: Vec<Selection> = merged
            .into_iter()
            .map(|span| Selection::new(span.start, span.end))
            .collect();
        if forward.is_empty() {
            return Self::new(Selection::default());
        }
        let primary = forward.remove(primary_index.min(forward.len() - 1));
        Self {
            primary,
            secondary: forward,
        }
    }
}
