//! Undo/redo history for text edits.
//!
//! Edits are grouped into atomic [`EditTransaction`] values. Every public text
//! editing operation creates one transaction (or joins an explicitly opened
//! one via [`super::TextBuffer::begin_transaction`]); transactions store the
//! selection before and after the edit so undo/redo restores the caret and
//! selection direction as well as the text.
//!
//! Coalescing rule: there is no implicit time-based merging. Callers group
//! multi-step operations (paste, IME commit, formatter replacement, indent)
//! into one transaction explicitly; separate calls create separate undo steps.

use super::Selection;
use crate::syntax::SourceSpan;

/// Default maximum number of undo transactions kept in memory.
pub const DEFAULT_MAX_TRANSACTIONS: usize = 256;
/// Default maximum total edited-text bytes kept in undo/redo stacks.
pub const DEFAULT_MAX_HISTORY_BYTES: usize = 4 * 1024 * 1024;

/// Logical intent of one undo transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TransactionKind {
    /// Typing a character or newline.
    Typing,
    /// Deleting text.
    Delete,
    /// Pasting clipboard text.
    Paste,
    /// Committing an IME composition.
    Ime,
    /// Replacing text with formatter output.
    Format,
    /// Indent/dedent or tab insertion.
    Indent,
    /// Any other edit or legacy single-change record.
    #[default]
    Other,
}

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

impl TextChange {
    /// Number of text bytes stored by this change.
    pub fn byte_len(&self) -> usize {
        match self {
            TextChange::Insert { text, .. } | TextChange::Delete { text, .. } => text.len(),
        }
    }
}

/// Atomic undo/redo step with selection restoration data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditTransaction {
    /// Logical intent of the transaction.
    pub kind: TransactionKind,
    /// Changes in forward application order.
    pub changes: Vec<TextChange>,
    /// Selection when the transaction started.
    pub selection_before: Selection,
    /// Selection when the transaction finished.
    pub selection_after: Selection,
}

impl EditTransaction {
    /// Create a transaction from its parts.
    pub fn new(
        kind: TransactionKind,
        changes: Vec<TextChange>,
        selection_before: Selection,
        selection_after: Selection,
    ) -> Self {
        Self {
            kind,
            changes,
            selection_before,
            selection_after,
        }
    }

    /// True when the transaction has no text changes.
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Total text bytes retained by the transaction.
    pub fn byte_len(&self) -> usize {
        self.changes.iter().map(TextChange::byte_len).sum()
    }
}

/// Bounded intent history for a text buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditHistory {
    undo_stack: Vec<EditTransaction>,
    redo_stack: Vec<EditTransaction>,
    undo_bytes: usize,
    redo_bytes: usize,
    max_transactions: usize,
    max_bytes: usize,
}

impl Default for EditHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl EditHistory {
    /// Empty history with default limits.
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_MAX_TRANSACTIONS, DEFAULT_MAX_HISTORY_BYTES)
    }

    /// Empty history with explicit transaction-count and byte limits.
    pub fn with_limits(max_transactions: usize, max_bytes: usize) -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            undo_bytes: 0,
            redo_bytes: 0,
            max_transactions,
            max_bytes,
        }
    }

    /// Maximum number of undo transactions.
    pub const fn max_transactions(&self) -> usize {
        self.max_transactions
    }

    /// Maximum total edited-text bytes retained in undo/redo stacks.
    pub const fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Total retained edited-text bytes across undo and redo stacks.
    pub const fn bytes_used(&self) -> usize {
        self.undo_bytes + self.redo_bytes
    }

    /// Record a new single-change transaction and invalidate redo history.
    ///
    /// Kept for backwards compatibility with the VIT-123 scaffold; higher
    /// level editing uses [`Self::record_transaction`].
    pub fn record(&mut self, change: TextChange) {
        self.record_transaction(EditTransaction::new(
            TransactionKind::Other,
            vec![change],
            Selection::default(),
            Selection::default(),
        ));
    }

    /// Record a transaction and invalidate redo history.
    pub fn record_transaction(&mut self, transaction: EditTransaction) {
        if transaction.is_empty() {
            return;
        }
        self.redo_stack.clear();
        self.redo_bytes = 0;
        let byte_len = transaction.byte_len();
        self.undo_stack.push(transaction);
        self.undo_bytes += byte_len;
        self.enforce_limits();
    }

    fn enforce_limits(&mut self) {
        while self.undo_stack.len() > self.max_transactions {
            let removed = self.undo_stack.remove(0);
            self.undo_bytes = self.undo_bytes.saturating_sub(removed.byte_len());
        }
        while self.undo_bytes > self.max_bytes && !self.undo_stack.is_empty() {
            let removed = self.undo_stack.remove(0);
            self.undo_bytes = self.undo_bytes.saturating_sub(removed.byte_len());
        }
    }

    /// Number of undoable transactions.
    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    /// Number of redoable transactions.
    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    /// True when both stacks are empty.
    pub fn is_empty(&self) -> bool {
        self.undo_stack.is_empty() && self.redo_stack.is_empty()
    }

    /// True when there is a transaction to undo.
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    /// True when there is a transaction to redo.
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Drop all undo/redo entries.
    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.undo_bytes = 0;
        self.redo_bytes = 0;
    }

    /// Pop the latest undo transaction and move it to the redo stack.
    pub fn pop_undo_transaction(&mut self) -> Option<EditTransaction> {
        let transaction = self.undo_stack.pop()?;
        self.undo_bytes = self.undo_bytes.saturating_sub(transaction.byte_len());
        self.redo_bytes += transaction.byte_len();
        self.redo_stack.push(transaction.clone());
        Some(transaction)
    }

    /// Pop the latest redo transaction and move it back to the undo stack.
    pub fn pop_redo_transaction(&mut self) -> Option<EditTransaction> {
        let transaction = self.redo_stack.pop()?;
        self.redo_bytes = self.redo_bytes.saturating_sub(transaction.byte_len());
        let byte_len = transaction.byte_len();
        self.undo_stack.push(transaction.clone());
        self.undo_bytes += byte_len;
        self.enforce_limits();
        Some(transaction)
    }

    /// Pop the latest undo change and move its transaction to the redo stack.
    ///
    /// Compatibility helper for single-change transactions; for multi-change
    /// transactions the last change is returned while the whole transaction is
    /// moved. Use [`Self::pop_undo_transaction`] for full transaction control.
    pub fn pop_undo(&mut self) -> Option<TextChange> {
        let transaction = self.pop_undo_transaction()?;
        transaction.changes.into_iter().last()
    }

    /// Pop the latest redo change and move its transaction back to the undo
    /// stack.
    ///
    /// Compatibility helper for single-change transactions; see
    /// [`Self::pop_redo_transaction`].
    pub fn pop_redo(&mut self) -> Option<TextChange> {
        let transaction = self.pop_redo_transaction()?;
        transaction.changes.into_iter().last()
    }
}
