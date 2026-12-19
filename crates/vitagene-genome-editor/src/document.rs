//! Editor document boundary.
//!
//! The document owns editor-local text state only: a [`TextBuffer`] (with its
//! selection and undo/redo history), a saved baseline for dirty/rollback and a
//! bind to the authoritative draft identity/revision in
//! `vitagene_genome_lab`. Authoritative draft identity, revision allocation,
//! validation and apply gate remain in `vitagene_genome_lab::GenomeLab`.

use std::fmt;

use vitagene_genome_lab::{DraftId, DraftRevision, DraftValidation};

use crate::buffer::{EditError, EditHistory, Selection, TextBuffer, TransactionKind};
use crate::syntax::SourceSpan;

/// Editor-local binding to a Genome Lab draft revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraftBinding {
    /// Stable draft identifier in the Genome Lab session.
    pub draft_id: DraftId,
    /// Draft revision this document content was bound to.
    pub revision: DraftRevision,
    /// Buffer content revision at bind time.
    pub document_revision: u64,
}

/// Why a validation response was rejected by the editor document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocumentError {
    /// The document is not bound to any draft revision.
    NoDraftBound,
    /// Validation response belongs to another draft.
    DraftMismatch {
        /// Draft bound to the document.
        expected: DraftId,
        /// Draft that produced the validation response.
        response: DraftId,
    },
    /// Validation response was produced for an older draft revision.
    StaleDraftRevision {
        /// Draft revision currently bound to the document.
        current: DraftRevision,
        /// Revision stamped on the rejected response.
        response: DraftRevision,
    },
    /// The buffer changed locally after the bound draft revision was captured.
    StaleDocumentRevision {
        /// Current buffer content revision.
        current: u64,
        /// Buffer revision captured when the draft revision was bound.
        validated: u64,
    },
    /// The buffer has uncommitted local edits relative to the saved source.
    DirtyBuffer,
}

impl fmt::Display for DocumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DocumentError::NoDraftBound => f.write_str("document is not bound to a draft"),
            DocumentError::DraftMismatch { expected, response } => write!(
                f,
                "validation response belongs to {response}, expected {expected}"
            ),
            DocumentError::StaleDraftRevision { current, response } => write!(
                f,
                "stale validation revision {response}, current draft revision is {current}"
            ),
            DocumentError::StaleDocumentRevision { current, validated } => write!(
                f,
                "stale validation for buffer revision {validated}, current is {current}"
            ),
            DocumentError::DirtyBuffer => f.write_str("buffer has uncommitted local edits"),
        }
    }
}

impl std::error::Error for DocumentError {}

/// Editor document: source buffer, selection/history and revision tracking.
///
/// The document tracks a monotonic content revision (via the buffer), a saved
/// baseline for [`EditorDocument::is_dirty`] / [`EditorDocument::rollback`],
/// and an optional draft binding. Validation responses are accepted only when
/// their `draft_id`, `DraftRevision` and buffer revision all match the current
/// state; a rejected response never mutates or rolls back the buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorDocument {
    buffer: TextBuffer,
    saved_source: String,
    saved_selection: Selection,
    draft: Option<DraftBinding>,
    validation: Option<DraftValidation>,
    validation_revision: Option<u64>,
}

impl Default for EditorDocument {
    fn default() -> Self {
        Self::new("")
    }
}

impl EditorDocument {
    /// Create a document from initial assembly source (normalized to LF).
    pub fn new(source: impl Into<String>) -> Self {
        let buffer = TextBuffer::new(source);
        let saved_source = buffer.as_str().to_string();
        let saved_selection = buffer.selection();
        Self {
            buffer,
            saved_source,
            saved_selection,
            draft: None,
            validation: None,
            validation_revision: None,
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
    ///
    /// Edits made through this accessor still bump the buffer revision and
    /// invalidate accepted validation responses.
    pub fn buffer_mut(&mut self) -> &mut TextBuffer {
        &mut self.buffer
    }

    /// Current selection.
    pub fn selection(&self) -> Selection {
        self.buffer.selection()
    }

    /// Replace the current selection (clamped by the buffer).
    pub fn set_selection(&mut self, selection: Selection) {
        self.buffer.set_selection(selection);
    }

    /// Current buffer content revision (monotonic, starts at 1).
    pub fn revision(&self) -> u64 {
        self.buffer.revision()
    }

    /// Alias for [`Self::revision`] emphasizing document-revision semantics.
    pub fn document_revision(&self) -> u64 {
        self.buffer.revision()
    }

    /// Saved source baseline (last committed/loaded/bound content).
    pub fn saved_source(&self) -> &str {
        &self.saved_source
    }

    /// True when the buffer differs from the saved baseline.
    pub fn is_dirty(&self) -> bool {
        self.buffer.as_str() != self.saved_source
    }

    /// Read-only edit history.
    pub fn history(&self) -> &EditHistory {
        self.buffer.history()
    }

    /// True when undo is available.
    pub fn can_undo(&self) -> bool {
        self.buffer.can_undo()
    }

    /// True when redo is available.
    pub fn can_redo(&self) -> bool {
        self.buffer.can_redo()
    }

    // -- common editing wrappers ------------------------------------------

    /// Replace the selection (or insert at caret) as one undo transaction.
    pub fn insert_text(&mut self, text: &str) -> bool {
        self.buffer.insert_text(text)
    }

    /// Insert one character at the selection.
    pub fn insert_char(&mut self, ch: char) -> bool {
        self.buffer.insert_char(ch)
    }

    /// Low-level replace of a source span (byte offsets).
    pub fn replace(&mut self, span: SourceSpan, text: &str) -> Result<bool, EditError> {
        self.buffer.replace(span, text)
    }

    /// Low-level delete of a source span (byte offsets).
    pub fn delete(&mut self, span: SourceSpan) -> Result<bool, EditError> {
        self.buffer.delete(span)
    }

    /// Backspace key behavior.
    pub fn backspace(&mut self) -> bool {
        self.buffer.backspace()
    }

    /// Delete key behavior.
    pub fn delete_forward(&mut self) -> bool {
        self.buffer.delete_forward()
    }

    /// Enter key behavior with auto-indent.
    pub fn insert_newline(&mut self) -> bool {
        self.buffer.insert_newline()
    }

    /// Tab indent.
    pub fn indent(&mut self) -> bool {
        self.buffer.indent()
    }

    /// Shift+Tab dedent.
    pub fn dedent(&mut self) -> bool {
        self.buffer.dedent()
    }

    /// Paste clipboard text as one undo transaction.
    pub fn paste(&mut self, text: &str) -> bool {
        self.buffer.paste(text)
    }

    /// Copy selected text.
    pub fn copy(&self) -> Option<String> {
        self.buffer.copy()
    }

    /// Cut selected text.
    pub fn cut(&mut self) -> Option<String> {
        self.buffer.cut()
    }

    /// Select the whole buffer.
    pub fn select_all(&mut self) -> Selection {
        self.buffer.select_all()
    }

    /// Undo the latest transaction.
    pub fn undo(&mut self) -> bool {
        self.buffer.undo()
    }

    /// Redo the latest undone transaction.
    pub fn redo(&mut self) -> bool {
        self.buffer.redo()
    }

    // -- saved baseline ----------------------------------------------------

    /// Mark the current content and selection as the saved baseline.
    ///
    /// This is an editor-local save point; it does not create a draft revision
    /// in `vitagene_genome_lab`. Returns the saved document revision.
    pub fn commit(&mut self) -> u64 {
        self.saved_source = self.buffer.as_str().to_string();
        self.saved_selection = self.buffer.selection();
        self.buffer.revision()
    }

    /// Explicit rollback to the saved baseline content and selection.
    ///
    /// Returns `true` when content was restored. The rollback is recorded as
    /// one undo transaction and clears any accepted validation. It is never
    /// invoked implicitly on stale validation or stale draft revisions.
    pub fn rollback(&mut self) -> bool {
        self.buffer.cancel_composition();
        if self.buffer.as_str() == self.saved_source {
            self.buffer.set_selection(self.saved_selection);
            return false;
        }
        let saved_source = self.saved_source.clone();
        let saved_selection = self.saved_selection;
        let changed = self
            .buffer
            .replace_all(&saved_source, TransactionKind::Other);
        self.buffer.set_selection(saved_selection);
        self.clear_validation();
        changed
    }

    /// Alias for [`Self::rollback`].
    pub fn revert(&mut self) -> bool {
        self.rollback()
    }

    // -- draft and validation integration ---------------------------------

    /// Bind this document to a Genome Lab draft revision.
    ///
    /// Binding treats the current content and selection as the saved baseline
    /// for that draft revision and clears any previously accepted validation.
    /// Callers bind the new revision after committing content through
    /// `vitagene_genome_lab::GenomeLab::edit_draft`.
    pub fn bind_draft(&mut self, draft_id: DraftId, revision: DraftRevision) {
        self.draft = Some(DraftBinding {
            draft_id,
            revision,
            document_revision: self.buffer.revision(),
        });
        self.saved_source = self.buffer.as_str().to_string();
        self.saved_selection = self.buffer.selection();
        self.clear_validation();
    }

    /// Currently bound draft identifier, if any.
    pub fn draft_id(&self) -> Option<DraftId> {
        self.draft.as_ref().map(|binding| binding.draft_id)
    }

    /// Currently bound draft revision, if any.
    pub fn draft_revision(&self) -> Option<DraftRevision> {
        self.draft.as_ref().map(|binding| binding.revision)
    }

    /// Full draft binding record, if any.
    pub fn draft_binding(&self) -> Option<DraftBinding> {
        self.draft
    }

    /// Check whether a validation response belongs to the current draft
    /// revision and unchanged buffer, without storing it.
    pub fn check_validation_revision(
        &self,
        validation: &DraftValidation,
    ) -> Result<(), DocumentError> {
        let Some(binding) = self.draft else {
            return Err(DocumentError::NoDraftBound);
        };
        if validation.draft_id != binding.draft_id {
            return Err(DocumentError::DraftMismatch {
                expected: binding.draft_id,
                response: validation.draft_id,
            });
        }
        if validation.revision != binding.revision {
            return Err(DocumentError::StaleDraftRevision {
                current: binding.revision,
                response: validation.revision,
            });
        }
        if self.buffer.revision() != binding.document_revision {
            return Err(DocumentError::StaleDocumentRevision {
                current: self.buffer.revision(),
                validated: binding.document_revision,
            });
        }
        if self.is_dirty() {
            return Err(DocumentError::DirtyBuffer);
        }
        Ok(())
    }

    /// Accept a validation response for the bound draft revision.
    ///
    /// The response is rejected as stale unless its draft id, `DraftRevision`
    /// and the buffer content revision match the current bound state. A
    /// rejected response leaves the buffer and any previously accepted
    /// validation untouched; the buffer is never rolled back automatically.
    pub fn accept_validation_revision(
        &mut self,
        validation: &DraftValidation,
    ) -> Result<(), DocumentError> {
        self.check_validation_revision(validation)?;
        self.validation = Some(validation.clone());
        self.validation_revision = Some(self.buffer.revision());
        Ok(())
    }

    /// Accepted validation for the current revision, if it is still current.
    pub fn validation(&self) -> Option<&DraftValidation> {
        let validation = self.validation.as_ref()?;
        let binding = self.draft.as_ref()?;
        if self.validation_revision != Some(self.buffer.revision()) {
            return None;
        }
        if self.is_dirty() {
            return None;
        }
        if validation.draft_id != binding.draft_id || validation.revision != binding.revision {
            return None;
        }
        Some(validation)
    }

    /// Alias for [`Self::validation`].
    pub fn accepted_validation(&self) -> Option<&DraftValidation> {
        self.validation()
    }

    /// Drop any stored validation response.
    pub fn clear_validation(&mut self) {
        self.validation = None;
        self.validation_revision = None;
    }
}
