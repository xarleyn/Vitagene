//! Undo/redo history scaffold for text edits.

use crate::syntax::SourceSpan;

/// One reversible text change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextChange {
    /// Inserted text at a byte offset, kept for undo.
    Insert {
        /// Insertion offset in bytes.
        offset: usize,
        /// Inserted text.
        text: String,
    },
    /// Deleted byte range, kept for undo.
    Delete {
        /// Range removed from the buffer.
        span: SourceSpan,
        /// Removed text.
        text: String,
    },
}

/// Bounded intent history for a text buffer.
///
/// Scaffold: VIT-125 wires these stacks to actual edit operations and
/// transaction grouping.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditHistory {
    undo_stack: Vec<TextChange>,
    redo_stack: Vec<TextChange>,
}

impl EditHistory {
    /// Empty history.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a new change and invalidate redo history.
    pub fn record(&mut self, change: TextChange) {
        self.undo_stack.push(change);
        self.redo_stack.clear();
    }

    /// Number of undoable changes.
    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    /// Number of redoable changes.
    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    /// True when both stacks are empty.
    pub fn is_empty(&self) -> bool {
        self.undo_stack.is_empty() && self.redo_stack.is_empty()
    }

    /// Drop all undo/redo entries.
    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    /// Pop the latest undo change and move it to the redo stack.
    pub fn pop_undo(&mut self) -> Option<TextChange> {
        let change = self.undo_stack.pop()?;
        self.redo_stack.push(change.clone());
        Some(change)
    }

    /// Pop the latest redo change and move it back to the undo stack.
    pub fn pop_redo(&mut self) -> Option<TextChange> {
        let change = self.redo_stack.pop()?;
        self.undo_stack.push(change.clone());
        Some(change)
    }
}
