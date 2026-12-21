//! Mutable UTF-8 text buffer with line index, selection, editing operations,
//! undo/redo transactions and data-level IME composition.
//!
//! Line endings are normalized to LF (`\n`) on construction and on every
//! insertion/paste/undo: CRLF (`\r\n`) and lone CR (`\r`) become LF before
//! reaching the buffer. All offsets and spans are UTF-8 byte offsets into the
//! normalized text. Line numbers are zero-based; UI-facing UTF-16 columns are
//! exposed through [`TextPosition::column_utf16`].

use std::fmt;

use super::Selection;
use super::grapheme;
use super::history::{EditHistory, EditTransaction, TextChange, TransactionKind};
use crate::syntax::SourceSpan;

/// Canonical line terminator stored in the buffer.
const LINE_FEED: u8 = b'\n';
/// Default indentation width in spaces (assembly style in the repository).
pub const DEFAULT_INDENT_WIDTH: usize = 4;
/// Default number of lines moved by a page-up/page-down operation.
pub const DEFAULT_PAGE_LINES: usize = 20;
/// Initial content revision of a newly created buffer/document.
pub const INITIAL_REVISION: u64 = 1;

/// Normalize CRLF and lone CR line endings to LF.
pub fn normalize_newlines(input: &str) -> String {
    if !input.contains('\r') {
        return input.to_string();
    }
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            output.push('\n');
        } else {
            output.push(ch);
        }
    }
    output
}

fn compute_line_starts(text: &str) -> Vec<usize> {
    let mut starts = Vec::with_capacity(text.bytes().filter(|byte| *byte == LINE_FEED).count() + 1);
    starts.push(0);
    for (index, byte) in text.bytes().enumerate() {
        if byte == LINE_FEED {
            starts.push(index + 1);
        }
    }
    starts
}

/// Position in the buffer using a zero-based line and both byte and UTF-16
/// columns. `column_utf16` is the UI-facing value (UTF-16 code units).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct TextPosition {
    /// Zero-based line index.
    pub line: usize,
    /// UTF-8 byte column relative to the start of the line.
    pub column: usize,
    /// UTF-16 code-unit column relative to the start of the line.
    pub column_utf16: usize,
}

/// Error returned by low-level buffer edit operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    /// A span endpoint lies beyond the buffer length.
    OutOfBounds {
        /// Invalid offset.
        offset: usize,
        /// Current buffer byte length.
        len: usize,
    },
    /// A span has `start > end`.
    InvertedSpan {
        /// Inclusive start of the invalid span.
        start: usize,
        /// Exclusive end of the invalid span.
        end: usize,
    },
    /// An offset is not on a UTF-8 code point boundary.
    NotCharBoundary {
        /// Invalid byte offset.
        offset: usize,
    },
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::OutOfBounds { offset, len } => {
                write!(
                    f,
                    "offset {offset} is out of bounds for buffer length {len}"
                )
            }
            EditError::InvertedSpan { start, end } => {
                write!(f, "inverted span {start}..{end}")
            }
            EditError::NotCharBoundary { offset } => {
                write!(f, "offset {offset} is not a UTF-8 code point boundary")
            }
        }
    }
}

impl std::error::Error for EditError {}

/// Active IME composition stored separately from the buffer text.
///
/// The preedit text is not part of the authoritative buffer and is not
/// recorded in history until [`TextBuffer::commit_composition`] succeeds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Composition {
    start: usize,
    preedit: String,
    original_selection: Selection,
}

impl Composition {
    /// Byte offset in the underlying buffer where the composition began.
    pub const fn start(&self) -> usize {
        self.start
    }

    /// Current preedit text.
    pub fn preedit(&self) -> &str {
        &self.preedit
    }

    /// Selection that was active when composition started; commit replaces it.
    pub const fn original_selection(&self) -> Selection {
        self.original_selection
    }

    /// Preedit span in the *composed* display text.
    pub fn range(&self) -> SourceSpan {
        SourceSpan::new(self.start, self.start + self.preedit.len())
    }
}

/// Alias used by UI adapters wiring IME composition.
pub type ImeComposition = Composition;

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingTransaction {
    kind: TransactionKind,
    changes: Vec<TextChange>,
    selection_before: Selection,
}

struct RawApplied {
    changes: Vec<TextChange>,
    inserted_len: usize,
}

/// Mutable assembly text buffer with line index, selection and edit history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextBuffer {
    text: String,
    line_starts: Vec<usize>,
    selection: Selection,
    history: EditHistory,
    revision: u64,
    pending: Option<PendingTransaction>,
    transaction_depth: usize,
    composition: Option<Composition>,
    preferred_column: Option<usize>,
    indent_width: usize,
}

impl Default for TextBuffer {
    fn default() -> Self {
        Self::new("")
    }
}

impl TextBuffer {
    /// Create a buffer with initial text (normalized to LF) and a caret at 0.
    pub fn new(text: impl Into<String>) -> Self {
        let text = normalize_newlines(&text.into());
        let line_starts = compute_line_starts(&text);
        Self {
            text,
            line_starts,
            selection: Selection::caret(0),
            history: EditHistory::new(),
            revision: INITIAL_REVISION,
            pending: None,
            transaction_depth: 0,
            composition: None,
            preferred_column: None,
            indent_width: DEFAULT_INDENT_WIDTH,
        }
    }

    /// Full buffer text (LF-normalized).
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Length in UTF-8 bytes.
    pub fn byte_len(&self) -> usize {
        self.text.len()
    }

    /// Length in UTF-8 bytes (alias for [`Self::byte_len`]).
    pub fn len(&self) -> usize {
        self.text.len()
    }

    /// True when the buffer contains no text.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Monotonic content revision; increments on every content change.
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// Indentation width in spaces used by Tab/Shift+Tab.
    pub const fn indent_width(&self) -> usize {
        self.indent_width
    }

    /// Change the indentation width (clamped to at least 1).
    pub fn set_indent_width(&mut self, width: usize) {
        self.indent_width = width.max(1);
    }

    /// Read-only edit history.
    pub fn history(&self) -> &EditHistory {
        &self.history
    }

    /// Drop all undo/redo entries.
    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    // -- selection ---------------------------------------------------------

    /// Current primary selection.
    pub const fn selection(&self) -> Selection {
        self.selection
    }

    /// Replace the current selection, clamping offsets to the buffer and
    /// snapping each endpoint down to a UTF-8 code point boundary.
    pub fn set_selection(&mut self, selection: Selection) {
        self.selection = self.clamp_selection(selection);
        self.preferred_column = None;
    }

    /// True when there is a non-empty selected range.
    pub fn has_selection(&self) -> bool {
        !self.selection.is_caret()
    }

    /// Selected text, or `None` for a caret.
    pub fn selected_text(&self) -> Option<&str> {
        let span = self.selection.span();
        if span.is_empty() {
            None
        } else {
            self.text.get(span.start..span.end)
        }
    }

    // -- slicing and navigation -------------------------------------------

    /// Slice text for a valid UTF-8 byte range.
    pub fn slice(&self, span: SourceSpan) -> Option<&str> {
        if span.start > span.end {
            return None;
        }
        self.text.get(span.start..span.end)
    }

    /// Number of logical lines (an empty buffer has one line).
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    /// Zero-based line index containing `offset` (clamped into the buffer).
    pub fn line_index(&self, offset: usize) -> usize {
        let offset = self.floor_char_offset(offset);
        self.line_starts
            .partition_point(|&start| start <= offset)
            .saturating_sub(1)
    }

    /// Byte offset of the start of the line containing `offset`.
    pub fn line_start(&self, offset: usize) -> usize {
        let line = self.line_index(offset);
        self.line_starts[line]
    }

    /// Byte offset of the end of the line containing `offset`, excluding the
    /// line terminator.
    pub fn line_end(&self, offset: usize) -> usize {
        let line = self.line_index(offset);
        if let Some(&next) = self.line_starts.get(line + 1) {
            next - 1
        } else {
            self.text.len()
        }
    }

    /// Byte offset including the line terminator when present.
    pub fn line_end_including_newline(&self, offset: usize) -> usize {
        let line = self.line_index(offset);
        self.line_starts
            .get(line + 1)
            .copied()
            .unwrap_or(self.text.len())
    }

    /// Byte span of a zero-based line excluding its terminator.
    pub fn line_range(&self, line: usize) -> Option<SourceSpan> {
        let start = *self.line_starts.get(line)?;
        let end = self
            .line_starts
            .get(line + 1)
            .map_or(self.text.len(), |next| next - 1);
        Some(SourceSpan::new(start, end))
    }

    /// Byte span of a zero-based line including its terminator.
    pub fn line_range_with_newline(&self, line: usize) -> Option<SourceSpan> {
        let start = *self.line_starts.get(line)?;
        let end = self
            .line_starts
            .get(line + 1)
            .copied()
            .unwrap_or(self.text.len());
        Some(SourceSpan::new(start, end))
    }

    /// Text of a zero-based line excluding its terminator.
    pub fn line_text(&self, line: usize) -> Option<&str> {
        let span = self.line_range(line)?;
        self.text.get(span.start..span.end)
    }

    /// Convert a byte offset to a line/byte-column/UTF-16-column position.
    ///
    /// Returns `None` when the offset is beyond the buffer or not on a UTF-8
    /// code point boundary.
    pub fn offset_to_position(&self, offset: usize) -> Option<TextPosition> {
        if offset > self.text.len() || !self.text.is_char_boundary(offset) {
            return None;
        }
        let line = self
            .line_starts
            .partition_point(|&start| start <= offset)
            .saturating_sub(1);
        let start = self.line_starts[line];
        let column = offset - start;
        let column_utf16 = self.text[start..offset].chars().map(char::len_utf16).sum();
        Some(TextPosition {
            line,
            column,
            column_utf16,
        })
    }

    /// Convert a UTF-16 line/column position to a byte offset.
    ///
    /// Columns beyond the line end clamp to the line end; a column inside a
    /// surrogate pair clamps to the start of that code point.
    pub fn position_to_offset(&self, position: TextPosition) -> Option<usize> {
        self.position_to_offset_utf16(position.line, position.column_utf16)
    }

    /// Convert zero-based `line` and UTF-16 `column_utf16` to a byte offset.
    pub fn position_to_offset_utf16(&self, line: usize, column_utf16: usize) -> Option<usize> {
        let span = self.line_range(line)?;
        let line_text = self.text.get(span.start..span.end)?;
        let mut utf16 = 0usize;
        let mut offset = span.start;
        for ch in line_text.chars() {
            if utf16 >= column_utf16 {
                return Some(offset);
            }
            let next = utf16 + ch.len_utf16();
            if column_utf16 < next {
                return Some(offset);
            }
            utf16 = next;
            offset += ch.len_utf8();
        }
        Some(span.end)
    }

    /// Previous UTF-8 code point boundary (or 0).
    pub fn prev_code_point_boundary(&self, offset: usize) -> usize {
        let mut offset = self.floor_char_offset(offset);
        if offset == 0 {
            return 0;
        }
        offset -= 1;
        while offset > 0 && !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    /// Next UTF-8 code point boundary (or buffer end).
    pub fn next_code_point_boundary(&self, offset: usize) -> usize {
        let offset = self.floor_char_offset(offset);
        if offset >= self.text.len() {
            return self.text.len();
        }
        let ch = self.text[offset..].chars().next();
        offset + ch.map_or(0, char::len_utf8)
    }

    /// Previous grapheme-cluster boundary (or 0).
    pub fn prev_grapheme_boundary(&self, offset: usize) -> usize {
        grapheme::prev_grapheme_boundary(&self.text, self.clamp_offset(offset))
    }

    /// Next grapheme-cluster boundary (or buffer end).
    pub fn next_grapheme_boundary(&self, offset: usize) -> usize {
        grapheme::next_grapheme_boundary(&self.text, self.clamp_offset(offset))
    }

    /// Previous grapheme-cluster boundary (arrow-left/backspace unit).
    pub fn grapheme_left(&self, offset: usize) -> usize {
        self.prev_grapheme_boundary(offset)
    }

    /// Next grapheme-cluster boundary (arrow-right/delete unit).
    pub fn grapheme_right(&self, offset: usize) -> usize {
        self.next_grapheme_boundary(offset)
    }

    /// Previous word boundary (identifiers, numbers, comments and punctuation).
    pub fn word_left(&self, offset: usize) -> usize {
        grapheme::word_left(&self.text, self.clamp_offset(offset))
    }

    /// Next word boundary (identifiers, numbers, comments and punctuation).
    pub fn word_right(&self, offset: usize) -> usize {
        grapheme::word_right(&self.text, self.clamp_offset(offset))
    }

    /// Grapheme-aware word boundary to the left (alias of [`Self::word_left`]).
    pub fn grapheme_word_left(&self, offset: usize) -> usize {
        self.word_left(offset)
    }

    /// Grapheme-aware word boundary to the right (alias of [`Self::word_right`]).
    pub fn grapheme_word_right(&self, offset: usize) -> usize {
        self.word_right(offset)
    }

    /// Word range around `offset` for double-click selection.
    pub fn word_span_at(&self, offset: usize) -> Option<SourceSpan> {
        grapheme::word_span_at(&self.text, self.clamp_offset(offset))
            .map(|(start, end)| SourceSpan::new(start, end))
    }

    /// Vertical target offset from `offset` after `delta_lines` and using an
    /// optional preferred UTF-16 column.
    pub fn vertical_offset(
        &self,
        offset: usize,
        delta_lines: isize,
        preferred_utf16: Option<usize>,
    ) -> usize {
        let offset = self.clamp_offset(offset);
        let position = self.offset_to_position(offset).unwrap_or_default();
        let goal = preferred_utf16.unwrap_or(position.column_utf16);
        let target_line = if delta_lines < 0 {
            position.line.saturating_sub(delta_lines.unsigned_abs())
        } else {
            position
                .line
                .saturating_add(delta_lines as usize)
                .min(self.line_count().saturating_sub(1))
        };
        self.position_to_offset_utf16(target_line, goal)
            .unwrap_or_else(|| self.line_end(self.line_starts[target_line]))
    }

    // -- low-level editing -------------------------------------------------

    /// Insert `text` at byte offset `offset` as one undo transaction.
    pub fn insert(&mut self, offset: usize, text: &str) -> Result<bool, EditError> {
        self.run_edit(TransactionKind::Other, |buffer| {
            let span = SourceSpan::empty(offset);
            let before = buffer.selection;
            let applied = buffer.raw_apply(span, text)?;
            let inserted_len = applied.inserted_len;
            let changes = applied.changes;
            let changed = !changes.is_empty();
            if changed {
                buffer.selection = buffer.adjust_selection_for_edit(before, span, inserted_len);
                buffer.record_applied(changes);
                buffer.preferred_column = None;
            }
            Ok(changed)
        })
    }

    /// Replace the byte range `span` with `text` as one undo transaction.
    pub fn replace(&mut self, span: SourceSpan, text: &str) -> Result<bool, EditError> {
        self.run_edit(TransactionKind::Other, |buffer| {
            let before = buffer.selection;
            let applied = buffer.raw_apply(span, text)?;
            let inserted_len = applied.inserted_len;
            let changes = applied.changes;
            let changed = !changes.is_empty();
            if changed {
                buffer.selection = buffer.adjust_selection_for_edit(before, span, inserted_len);
                buffer.record_applied(changes);
                buffer.preferred_column = None;
            }
            Ok(changed)
        })
    }

    /// Delete the byte range `span` as one undo transaction.
    pub fn delete(&mut self, span: SourceSpan) -> Result<bool, EditError> {
        self.replace(span, "")
    }

    /// Replace the current selection with `text` as one undo transaction.
    pub fn insert_text(&mut self, text: &str) -> bool {
        self.replace_selection_with(text, TransactionKind::Paste)
    }

    /// Replace the whole buffer content as one atomic transaction.
    pub fn replace_all(&mut self, text: &str, kind: TransactionKind) -> bool {
        let span = SourceSpan::new(0, self.text.len());
        self.run_edit(kind, |buffer| {
            let applied = buffer.raw_apply(span, text)?;
            let inserted_len = applied.inserted_len;
            let changes = applied.changes;
            let changed = !changes.is_empty();
            if changed {
                buffer.selection = Selection::caret(inserted_len);
                buffer.record_applied(changes);
                buffer.preferred_column = None;
            }
            Ok(changed)
        })
        .unwrap_or(false)
    }

    /// Insert one character at the selection (replacing a selected range).
    pub fn insert_char(&mut self, ch: char) -> bool {
        let mut encoded = [0u8; 4];
        self.replace_selection_with(ch.encode_utf8(&mut encoded), TransactionKind::Typing)
    }

    /// Alias for [`Self::insert_char`] matching keyboard typing terminology.
    pub fn type_char(&mut self, ch: char) -> bool {
        self.insert_char(ch)
    }

    fn replace_selection_with(&mut self, text: &str, kind: TransactionKind) -> bool {
        self.run_edit(kind, |buffer| {
            let span = buffer.selection.span();
            let applied = buffer.raw_apply(span, text)?;
            let inserted_len = applied.inserted_len;
            let changes = applied.changes;
            let changed = !changes.is_empty();
            if changed {
                buffer.selection = Selection::caret(span.start + inserted_len);
                buffer.record_applied(changes);
                buffer.preferred_column = None;
            }
            Ok(changed)
        })
        .unwrap_or(false)
    }

    /// Enter: replace selection with a newline and copy the current line's
    /// leading indentation (spaces/tabs) onto the new line.
    pub fn insert_newline(&mut self) -> bool {
        let head = self.selection.head().min(self.text.len());
        let line_start = self.line_start(head);
        let line_end = self.line_end(head);
        let line = &self.text[line_start..line_end];
        let indent_len = line
            .bytes()
            .take_while(|byte| *byte == b' ' || *byte == b'\t')
            .count();
        let mut inserted = String::with_capacity(1 + indent_len);
        inserted.push('\n');
        inserted.push_str(&line[..indent_len]);
        self.replace_selection_with(&inserted, TransactionKind::Typing)
    }

    /// Backspace: delete the selection, or the grapheme cluster before the
    /// caret when there is no selection.
    pub fn backspace(&mut self) -> bool {
        self.run_edit(TransactionKind::Delete, |buffer| {
            let selection = buffer.selection;
            let span = if !selection.is_caret() {
                selection.span()
            } else {
                let end = selection.head();
                let start = buffer.prev_grapheme_boundary(end);
                if start == end {
                    return Ok(false);
                }
                SourceSpan::new(start, end)
            };
            let applied = buffer.raw_apply(span, "")?;
            let changes = applied.changes;
            let changed = !changes.is_empty();
            if changed {
                buffer.selection = Selection::caret(span.start);
                buffer.record_applied(changes);
                buffer.preferred_column = None;
            }
            Ok(changed)
        })
        .unwrap_or(false)
    }

    /// Delete key: delete the selection, or the grapheme cluster after the
    /// caret when there is no selection.
    pub fn delete_forward(&mut self) -> bool {
        self.run_edit(TransactionKind::Delete, |buffer| {
            let selection = buffer.selection;
            let span = if !selection.is_caret() {
                selection.span()
            } else {
                let start = selection.head();
                let end = buffer.next_grapheme_boundary(start);
                if start == end {
                    return Ok(false);
                }
                SourceSpan::new(start, end)
            };
            let applied = buffer.raw_apply(span, "")?;
            let changes = applied.changes;
            let changed = !changes.is_empty();
            if changed {
                buffer.selection = Selection::caret(span.start);
                buffer.record_applied(changes);
                buffer.preferred_column = None;
            }
            Ok(changed)
        })
        .unwrap_or(false)
    }

    /// Ctrl+Backspace: delete the selection, or the previous word.
    pub fn backspace_word(&mut self) -> bool {
        self.run_edit(TransactionKind::Delete, |buffer| {
            let selection = buffer.selection;
            let span = if !selection.is_caret() {
                selection.span()
            } else {
                let end = selection.head();
                let start = buffer.word_left(end);
                if start == end {
                    return Ok(false);
                }
                SourceSpan::new(start, end)
            };
            let applied = buffer.raw_apply(span, "")?;
            let changes = applied.changes;
            let changed = !changes.is_empty();
            if changed {
                buffer.selection = Selection::caret(span.start);
                buffer.record_applied(changes);
                buffer.preferred_column = None;
            }
            Ok(changed)
        })
        .unwrap_or(false)
    }

    /// Ctrl+Delete: delete the selection, or the next word.
    pub fn delete_word_forward(&mut self) -> bool {
        self.run_edit(TransactionKind::Delete, |buffer| {
            let selection = buffer.selection;
            let span = if !selection.is_caret() {
                selection.span()
            } else {
                let start = selection.head();
                let end = buffer.word_right(start);
                if start == end {
                    return Ok(false);
                }
                SourceSpan::new(start, end)
            };
            let applied = buffer.raw_apply(span, "")?;
            let changes = applied.changes;
            let changed = !changes.is_empty();
            if changed {
                buffer.selection = Selection::caret(span.start);
                buffer.record_applied(changes);
                buffer.preferred_column = None;
            }
            Ok(changed)
        })
        .unwrap_or(false)
    }

    /// Delete the selection, or the whole current line (including its line
    /// terminator when present).
    pub fn delete_line(&mut self) -> bool {
        self.run_edit(TransactionKind::Delete, |buffer| {
            let selection = buffer.selection;
            let span = if !selection.is_caret() {
                selection.span()
            } else {
                let head = selection.head().min(buffer.text.len());
                let start = buffer.line_start(head);
                let end = buffer.line_end_including_newline(head);
                SourceSpan::new(start, end)
            };
            let applied = buffer.raw_apply(span, "")?;
            let changes = applied.changes;
            let changed = !changes.is_empty();
            if changed {
                buffer.selection = Selection::caret(span.start);
                buffer.record_applied(changes);
                buffer.preferred_column = None;
            }
            Ok(changed)
        })
        .unwrap_or(false)
    }

    /// Delete from the start of the current line to the caret (Ctrl+U style
    /// line kill for the active line).
    pub fn delete_to_line_start(&mut self) -> bool {
        self.run_edit(TransactionKind::Delete, |buffer| {
            let selection = buffer.selection;
            let span = if !selection.is_caret() {
                selection.span()
            } else {
                let end = selection.head();
                let start = buffer.line_start(end);
                if start == end {
                    return Ok(false);
                }
                SourceSpan::new(start, end)
            };
            let applied = buffer.raw_apply(span, "")?;
            let changes = applied.changes;
            let changed = !changes.is_empty();
            if changed {
                buffer.selection = Selection::caret(span.start);
                buffer.record_applied(changes);
                buffer.preferred_column = None;
            }
            Ok(changed)
        })
        .unwrap_or(false)
    }

    /// Delete from the caret to the end of the current line.
    pub fn delete_to_line_end(&mut self) -> bool {
        self.run_edit(TransactionKind::Delete, |buffer| {
            let selection = buffer.selection;
            let span = if !selection.is_caret() {
                selection.span()
            } else {
                let start = selection.head();
                let end = buffer.line_end(start);
                if start == end {
                    return Ok(false);
                }
                SourceSpan::new(start, end)
            };
            let applied = buffer.raw_apply(span, "")?;
            let changes = applied.changes;
            let changed = !changes.is_empty();
            if changed {
                buffer.selection = Selection::caret(span.start);
                buffer.record_applied(changes);
                buffer.preferred_column = None;
            }
            Ok(changed)
        })
        .unwrap_or(false)
    }

    // -- Tab / Shift+Tab ---------------------------------------------------

    /// Tab: insert indentation to the next stop at a caret, or indent all
    /// selected lines as one undo transaction.
    pub fn indent(&mut self) -> bool {
        self.tab()
    }

    /// Tab key behavior.
    pub fn tab(&mut self) -> bool {
        if self.selection.is_caret() {
            let head = self.selection.head().min(self.text.len());
            let line_start = self.line_start(head);
            let column = self.text[line_start..head].chars().count();
            let width = self.indent_width;
            let spaces = width - (column % width);
            let indent: String = std::iter::repeat_n(' ', spaces).collect();
            return self.replace_selection_with(&indent, TransactionKind::Indent);
        }
        self.indent_selected_lines()
    }

    fn indent_selected_lines(&mut self) -> bool {
        let span = self.selection.span();
        let start_line = self.line_index(span.start);
        let mut end_line = self.line_index(span.end);
        if span.end > span.start && end_line > start_line && span.end == self.line_starts[end_line]
        {
            end_line -= 1;
        }
        let indent = " ".repeat(self.indent_width);
        let line_starts: Vec<usize> = (start_line..=end_line)
            .filter_map(|line| {
                let start = *self.line_starts.get(line)?;
                let range = self.line_range(line)?;
                if range.start == range.end {
                    None
                } else {
                    Some(start)
                }
            })
            .collect();
        if line_starts.is_empty() {
            return false;
        }
        let indent_len = indent.len();
        let before = self.selection;
        self.run_edit(TransactionKind::Indent, |buffer| {
            let mut changes = Vec::new();
            for &line_start in line_starts.iter().rev() {
                let applied = buffer.raw_apply(SourceSpan::empty(line_start), &indent)?;
                changes.extend(applied.changes);
            }
            let changed = !changes.is_empty();
            if changed {
                let map = |offset: usize| {
                    let mut shift = 0usize;
                    for &line_start in &line_starts {
                        if offset >= line_start {
                            shift += indent_len;
                        }
                    }
                    offset + shift
                };
                buffer.selection = Selection::new(map(before.anchor()), map(before.head()));
                buffer.record_applied(changes);
                buffer.preferred_column = None;
            }
            Ok(changed)
        })
        .unwrap_or(false)
    }

    /// Shift+Tab: remove one indentation level from the current line or all
    /// selected lines as one undo transaction.
    pub fn dedent(&mut self) -> bool {
        self.shift_tab()
    }

    /// Shift+Tab key behavior.
    pub fn shift_tab(&mut self) -> bool {
        let span = self.selection.span();
        let start_line = self.line_index(span.start);
        let mut end_line = self.line_index(span.end);
        if !span.is_empty() && end_line > start_line && span.end == self.line_starts[end_line] {
            end_line -= 1;
        }
        let width = self.indent_width;
        let mut removals: Vec<(usize, usize)> = Vec::new();
        for line in start_line..=end_line {
            let Some(range) = self.line_range(line) else {
                continue;
            };
            let line_text = &self.text[range.start..range.end];
            let mut remove = 0usize;
            for ch in line_text.chars() {
                if ch == '\t' {
                    if remove == 0 {
                        remove = 1;
                    }
                    break;
                }
                if ch == ' ' {
                    remove += ch.len_utf8();
                    if remove >= width {
                        break;
                    }
                } else {
                    break;
                }
            }
            if remove > 0 {
                removals.push((range.start, remove));
            }
        }
        if removals.is_empty() {
            return false;
        }
        let before = self.selection;
        self.run_edit(TransactionKind::Indent, |buffer| {
            let mut changes = Vec::new();
            for &(line_start, remove_len) in removals.iter().rev() {
                let span = SourceSpan::new(line_start, line_start + remove_len);
                let applied = buffer.raw_apply(span, "")?;
                changes.extend(applied.changes);
            }
            let changed = !changes.is_empty();
            if changed {
                let map = |offset: usize| {
                    let mut removed = 0usize;
                    for &(line_start, remove_len) in &removals {
                        if offset <= line_start {
                            break;
                        }
                        if offset >= line_start + remove_len {
                            removed += remove_len;
                        } else {
                            return line_start.saturating_sub(removed);
                        }
                    }
                    offset.saturating_sub(removed)
                };
                buffer.selection = Selection::new(map(before.anchor()), map(before.head()));
                buffer.record_applied(changes);
                buffer.preferred_column = None;
            }
            Ok(changed)
        })
        .unwrap_or(false)
    }

    // -- clipboard ---------------------------------------------------------

    /// Copy the selected text; `None` when there is no selection.
    pub fn copy(&self) -> Option<String> {
        self.selected_text().map(str::to_string)
    }

    /// Copy the selected text or return an empty string.
    pub fn copy_text(&self) -> String {
        self.selected_text().unwrap_or("").to_string()
    }

    /// Cut the selected text; `None` when there is no selection.
    pub fn cut(&mut self) -> Option<String> {
        let text = self.selected_text()?.to_string();
        if self.replace_selection_with("", TransactionKind::Delete) {
            Some(text)
        } else {
            None
        }
    }

    /// Paste clipboard text, replacing the current selection as one undo
    /// transaction. Newlines are normalized to LF.
    pub fn paste(&mut self, text: &str) -> bool {
        self.replace_selection_with(text, TransactionKind::Paste)
    }

    /// Select the whole buffer.
    pub fn select_all(&mut self) -> Selection {
        self.selection = Selection::new(0, self.text.len());
        self.preferred_column = None;
        self.selection
    }

    // -- cursor movement ---------------------------------------------------

    /// Move the caret left by one grapheme (or collapse a selection to its
    /// start when `extend` is false).
    pub fn move_left(&mut self, extend: bool) -> Selection {
        self.move_horizontal(false, extend, false)
    }

    /// Move the caret right by one grapheme.
    pub fn move_right(&mut self, extend: bool) -> Selection {
        self.move_horizontal(true, extend, false)
    }

    /// Ctrl+Left / Ctrl+Right word movement.
    pub fn move_word_left(&mut self, extend: bool) -> Selection {
        self.move_horizontal(false, extend, true)
    }

    /// Ctrl+Right word movement.
    pub fn move_word_right(&mut self, extend: bool) -> Selection {
        self.move_horizontal(true, extend, true)
    }

    fn move_horizontal(&mut self, right: bool, extend: bool, word: bool) -> Selection {
        self.preferred_column = None;
        self.cancel_composition();
        if !extend && !self.selection.is_caret() {
            let span = self.selection.span();
            self.selection = Selection::caret(if right { span.end } else { span.start });
            return self.selection;
        }
        let head = self.selection.head().min(self.text.len());
        let target = match (right, word) {
            (false, false) => self.prev_grapheme_boundary(head),
            (true, false) => self.next_grapheme_boundary(head),
            (false, true) => self.word_left(head),
            (true, true) => self.word_right(head),
        };
        if extend {
            let anchor = if self.selection.is_caret() {
                self.selection.head()
            } else {
                self.selection.anchor()
            };
            self.selection = Selection::new(anchor, target);
        } else {
            self.selection = Selection::caret(target);
        }
        self.selection
    }

    /// Home: move to the start of the line (or document with `document`).
    pub fn move_line_start(&mut self, extend: bool) -> Selection {
        self.move_line_edge(false, extend)
    }

    /// End: move to the end of the line (or document with `document`).
    pub fn move_line_end(&mut self, extend: bool) -> Selection {
        self.move_line_edge(true, extend)
    }

    fn move_line_edge(&mut self, right: bool, extend: bool) -> Selection {
        self.preferred_column = None;
        self.cancel_composition();
        if !extend && !self.selection.is_caret() {
            let span = self.selection.span();
            self.selection = Selection::caret(if right { span.end } else { span.start });
            return self.selection;
        }
        let head = self.selection.head().min(self.text.len());
        let target = if right {
            self.line_end(head)
        } else {
            self.line_start(head)
        };
        self.selection = if extend {
            let anchor = if self.selection.is_caret() {
                self.selection.head()
            } else {
                self.selection.anchor()
            };
            Selection::new(anchor, target)
        } else {
            Selection::caret(target)
        };
        self.selection
    }

    /// Ctrl+Home: move to the start of the document.
    pub fn move_document_start(&mut self, extend: bool) -> Selection {
        self.move_document_edge(0, extend)
    }

    /// Ctrl+End: move to the end of the document.
    pub fn move_document_end(&mut self, extend: bool) -> Selection {
        self.move_document_edge(self.text.len(), extend)
    }

    fn move_document_edge(&mut self, target: usize, extend: bool) -> Selection {
        self.preferred_column = None;
        self.cancel_composition();
        self.selection = if extend {
            let anchor = if self.selection.is_caret() {
                self.selection.head()
            } else {
                self.selection.anchor()
            };
            Selection::new(anchor, target)
        } else {
            Selection::caret(target)
        };
        self.selection
    }

    /// Up arrow (one line).
    pub fn move_up(&mut self, extend: bool) -> Selection {
        self.move_vertical(-1, extend)
    }

    /// Down arrow (one line).
    pub fn move_down(&mut self, extend: bool) -> Selection {
        self.move_vertical(1, extend)
    }

    /// PageUp arrow using the default page size.
    pub fn page_up(&mut self, extend: bool) -> Selection {
        self.move_page_up(DEFAULT_PAGE_LINES, extend)
    }

    /// PageDown arrow using the default page size.
    pub fn page_down(&mut self, extend: bool) -> Selection {
        self.move_page_down(DEFAULT_PAGE_LINES, extend)
    }

    /// PageUp with an explicit number of lines.
    pub fn move_page_up(&mut self, page_lines: usize, extend: bool) -> Selection {
        self.move_vertical(-(page_lines.min(isize::MAX as usize) as isize), extend)
    }

    /// PageDown with an explicit number of lines.
    pub fn move_page_down(&mut self, page_lines: usize, extend: bool) -> Selection {
        self.move_vertical(page_lines.min(isize::MAX as usize) as isize, extend)
    }

    fn move_vertical(&mut self, delta_lines: isize, extend: bool) -> Selection {
        self.cancel_composition();
        let head = self.selection.head().min(self.text.len());
        let goal = if let Some(column) = self.preferred_column {
            column
        } else {
            self.offset_to_position(head)
                .map_or(0, |position| position.column_utf16)
        };
        self.preferred_column = Some(goal);
        let target = self.vertical_offset(head, delta_lines, Some(goal));
        self.selection = if extend {
            let anchor = if self.selection.is_caret() {
                self.selection.head()
            } else {
                self.selection.anchor()
            };
            Selection::new(anchor, target)
        } else {
            Selection::caret(target)
        };
        self.selection
    }

    // -- mouse operations --------------------------------------------------

    /// Left click: collapse to a caret at the clicked offset (snapped to a
    /// grapheme boundary).
    pub fn click(&mut self, offset: usize) -> Selection {
        self.preferred_column = None;
        self.cancel_composition();
        let offset = self.snap_grapheme_floor(offset);
        self.selection = Selection::caret(offset);
        self.selection
    }

    /// Shift+click: move the selection head to the clicked offset.
    pub fn click_extend(&mut self, offset: usize) -> Selection {
        self.preferred_column = None;
        self.cancel_composition();
        let offset = self.snap_grapheme_floor(offset);
        let anchor = self.selection.anchor();
        self.selection = Selection::new(anchor, offset);
        self.selection
    }

    /// Drag selection with an explicit anchor and head.
    pub fn drag(&mut self, anchor: usize, head: usize) -> Selection {
        self.preferred_column = None;
        self.cancel_composition();
        self.selection = Selection::new(
            self.snap_grapheme_floor(anchor),
            self.snap_grapheme_floor(head),
        );
        self.selection
    }

    /// Drag the moving head while keeping the current anchor.
    pub fn drag_to(&mut self, head: usize) -> Selection {
        self.preferred_column = None;
        self.cancel_composition();
        let anchor = self.selection.anchor();
        self.selection = Selection::new(anchor, self.snap_grapheme_floor(head));
        self.selection
    }

    /// Double click: select the word at `offset`.
    pub fn double_click(&mut self, offset: usize) -> Selection {
        self.preferred_column = None;
        self.cancel_composition();
        let offset = self.snap_grapheme_floor(offset);
        self.selection = match self.word_span_at(offset) {
            Some(span) => Selection::new(span.start, span.end),
            None => Selection::caret(offset),
        };
        self.selection
    }

    /// Triple click: select the whole line at `offset` including its newline.
    pub fn triple_click(&mut self, offset: usize) -> Selection {
        self.preferred_column = None;
        self.cancel_composition();
        let offset = self.snap_grapheme_floor(offset);
        let line = self.line_index(offset);
        self.selection = match self.line_range_with_newline(line) {
            Some(span) => Selection::new(span.start, span.end),
            None => Selection::caret(offset),
        };
        self.selection
    }

    // -- undo / redo -------------------------------------------------------

    /// Begin an explicit atomic transaction. Nested calls join the outer one.
    pub fn begin_transaction(&mut self, kind: TransactionKind) {
        self.cancel_composition();
        if self.transaction_depth == 0 {
            self.pending = Some(PendingTransaction {
                kind,
                changes: Vec::new(),
                selection_before: self.selection,
            });
        }
        self.transaction_depth += 1;
    }

    /// Finish an explicit transaction. Returns `true` when a non-empty
    /// transaction was recorded on the undo stack.
    pub fn end_transaction(&mut self) -> bool {
        if self.transaction_depth == 0 {
            return false;
        }
        self.transaction_depth -= 1;
        if self.transaction_depth == 0 {
            return self.commit_pending_transaction();
        }
        false
    }

    /// True while an explicit transaction is open.
    pub fn in_transaction(&self) -> bool {
        self.transaction_depth > 0
    }

    /// Undo the latest transaction, restoring text and selection.
    pub fn undo(&mut self) -> bool {
        if self.transaction_depth > 0 {
            return false;
        }
        self.cancel_composition();
        let Some(transaction) = self.history.pop_undo_transaction() else {
            return false;
        };
        let mut changed = false;
        for change in transaction.changes.iter().rev() {
            let applied = match change {
                TextChange::Insert { offset, text } => {
                    let span = SourceSpan::new(*offset, *offset + text.len());
                    self.raw_apply(span, "")
                }
                TextChange::Delete { span, text } => {
                    self.raw_apply(SourceSpan::empty(span.start), text)
                }
            };
            if let Ok(applied) = applied
                && !applied.changes.is_empty()
            {
                changed = true;
            }
        }
        if changed {
            self.revision = self.revision.saturating_add(1);
        }
        self.selection = self.clamp_selection(transaction.selection_before);
        self.preferred_column = None;
        true
    }

    /// Redo the latest undone transaction, restoring text and selection.
    pub fn redo(&mut self) -> bool {
        if self.transaction_depth > 0 {
            return false;
        }
        self.cancel_composition();
        let Some(transaction) = self.history.pop_redo_transaction() else {
            return false;
        };
        let mut changed = false;
        for change in &transaction.changes {
            let applied = match change {
                TextChange::Insert { offset, text } => {
                    self.raw_apply(SourceSpan::empty(*offset), text)
                }
                TextChange::Delete { span, .. } => self.raw_apply(*span, ""),
            };
            if let Ok(applied) = applied
                && !applied.changes.is_empty()
            {
                changed = true;
            }
        }
        if changed {
            self.revision = self.revision.saturating_add(1);
        }
        self.selection = self.clamp_selection(transaction.selection_after);
        self.preferred_column = None;
        true
    }

    /// True when undo is available.
    pub fn can_undo(&self) -> bool {
        self.transaction_depth == 0 && self.history.can_undo()
    }

    /// True when redo is available.
    pub fn can_redo(&self) -> bool {
        self.transaction_depth == 0 && self.history.can_redo()
    }

    // -- IME composition ---------------------------------------------------

    /// Start an IME composition at the current selection. Does not modify the
    /// buffer or history; the selection is remembered for commit.
    pub fn start_composition(&mut self) -> bool {
        if self.transaction_depth > 0 {
            return false;
        }
        self.composition = Some(Composition {
            start: self.selection.span().start,
            preedit: String::new(),
            original_selection: self.selection,
        });
        true
    }

    /// Update the preedit text of an active composition.
    pub fn update_composition(&mut self, preedit: &str) -> bool {
        let Some(composition) = self.composition.as_mut() else {
            return false;
        };
        composition.preedit = normalize_newlines(preedit);
        true
    }

    /// Commit the active composition with explicit final text as one atomic
    /// undo transaction (`TransactionKind::Ime`). The remembered selection is
    /// replaced and the caret lands after the committed text.
    pub fn commit_composition(&mut self, committed: &str) -> bool {
        let Some(composition) = self.composition.clone() else {
            return false;
        };
        let result = self.run_edit_inner(TransactionKind::Ime, false, |buffer| {
            let span = composition.original_selection.span();
            let applied = buffer.raw_apply(span, committed)?;
            let inserted_len = applied.inserted_len;
            let changes = applied.changes;
            let changed = !changes.is_empty();
            if changed {
                buffer.selection = Selection::caret(span.start + inserted_len);
                buffer.record_applied(changes);
                buffer.preferred_column = None;
            }
            buffer.composition = None;
            Ok(changed)
        });
        result.unwrap_or(false)
    }

    /// Commit the active composition using the current preedit text.
    pub fn commit_preedit(&mut self) -> bool {
        let Some(preedit) = self
            .composition
            .as_ref()
            .map(|composition| composition.preedit.clone())
        else {
            return false;
        };
        self.commit_composition(&preedit)
    }

    /// Cancel the active composition without changing buffer text or history.
    pub fn cancel_composition(&mut self) -> bool {
        self.composition.take().is_some()
    }

    /// True while an IME composition is active.
    pub fn is_composing(&self) -> bool {
        self.composition.is_some()
    }

    /// Active composition, if any.
    pub fn composition(&self) -> Option<&Composition> {
        self.composition.as_ref()
    }

    /// Preedit range in the composed display text, if composing.
    pub fn preedit_range(&self) -> Option<SourceSpan> {
        self.composition.as_ref().map(Composition::range)
    }

    /// Display text with the active preedit substituted for the remembered
    /// selection. Returns the normal buffer text when not composing.
    pub fn display_text(&self) -> String {
        let Some(composition) = &self.composition else {
            return self.text.clone();
        };
        let span = composition.original_selection.span();
        let start = span.start.min(self.text.len());
        let end = span.end.min(self.text.len());
        let mut rendered =
            String::with_capacity(self.text.len() - (end - start) + composition.preedit.len());
        rendered.push_str(&self.text[..start]);
        rendered.push_str(&composition.preedit);
        rendered.push_str(&self.text[end..]);
        rendered
    }

    // -- internals ---------------------------------------------------------

    fn run_edit<F, R>(&mut self, kind: TransactionKind, operation: F) -> Result<R, EditError>
    where
        F: FnOnce(&mut Self) -> Result<R, EditError>,
    {
        self.run_edit_inner(kind, true, operation)
    }

    fn run_edit_inner<F, R>(
        &mut self,
        kind: TransactionKind,
        cancel_composition: bool,
        operation: F,
    ) -> Result<R, EditError>
    where
        F: FnOnce(&mut Self) -> Result<R, EditError>,
    {
        if cancel_composition {
            self.cancel_composition();
        }
        let started = self.transaction_depth == 0;
        if started {
            self.pending = Some(PendingTransaction {
                kind,
                changes: Vec::new(),
                selection_before: self.selection,
            });
        }
        self.transaction_depth += 1;
        let result = operation(self);
        self.transaction_depth -= 1;
        if self.transaction_depth == 0 {
            self.commit_pending_transaction();
        }
        result
    }

    fn commit_pending_transaction(&mut self) -> bool {
        let Some(pending) = self.pending.take() else {
            return false;
        };
        if pending.changes.is_empty() {
            return false;
        }
        let transaction = EditTransaction::new(
            pending.kind,
            pending.changes,
            pending.selection_before,
            self.selection,
        );
        self.history.record_transaction(transaction);
        true
    }

    fn record_applied(&mut self, changes: Vec<TextChange>) {
        if changes.is_empty() {
            return;
        }
        self.revision = self.revision.saturating_add(1);
        if let Some(pending) = &mut self.pending {
            pending.changes.extend(changes);
        }
    }

    fn raw_apply(&mut self, span: SourceSpan, inserted: &str) -> Result<RawApplied, EditError> {
        self.validate_span(span)?;
        let normalized = normalize_newlines(inserted);
        let old_len = span.end - span.start;
        let inserted_len = normalized.len();
        if old_len == 0 && inserted_len == 0 {
            return Ok(RawApplied {
                changes: Vec::new(),
                inserted_len: 0,
            });
        }
        let old_text = if old_len > 0 {
            self.text[span.start..span.end].to_string()
        } else {
            String::new()
        };
        if old_text == normalized {
            return Ok(RawApplied {
                changes: Vec::new(),
                inserted_len,
            });
        }

        // Incrementally update the line index without scanning the whole text.
        let remove_start = self
            .line_starts
            .partition_point(|&start| start <= span.start);
        let remove_end = self.line_starts.partition_point(|&start| start <= span.end);
        self.line_starts.drain(remove_start..remove_end);
        let new_starts: Vec<usize> = normalized
            .bytes()
            .enumerate()
            .filter_map(|(index, byte)| (byte == LINE_FEED).then_some(span.start + index + 1))
            .collect();
        let delta = inserted_len as isize - old_len as isize;
        for start in &mut self.line_starts[remove_start..] {
            *start = (*start as isize + delta) as usize;
        }
        self.line_starts
            .splice(remove_start..remove_start, new_starts);
        self.text.replace_range(span.start..span.end, &normalized);

        let mut changes = Vec::with_capacity(2);
        if !old_text.is_empty() {
            changes.push(TextChange::Delete {
                span,
                text: old_text,
            });
        }
        if !normalized.is_empty() {
            changes.push(TextChange::Insert {
                offset: span.start,
                text: normalized,
            });
        }
        Ok(RawApplied {
            changes,
            inserted_len,
        })
    }

    fn validate_span(&self, span: SourceSpan) -> Result<(), EditError> {
        if span.start > span.end {
            return Err(EditError::InvertedSpan {
                start: span.start,
                end: span.end,
            });
        }
        if span.end > self.text.len() {
            return Err(EditError::OutOfBounds {
                offset: span.end,
                len: self.text.len(),
            });
        }
        if !self.text.is_char_boundary(span.start) {
            return Err(EditError::NotCharBoundary { offset: span.start });
        }
        if !self.text.is_char_boundary(span.end) {
            return Err(EditError::NotCharBoundary { offset: span.end });
        }
        Ok(())
    }

    fn adjust_selection_for_edit(
        &self,
        selection: Selection,
        span: SourceSpan,
        inserted_len: usize,
    ) -> Selection {
        let old_len = span.end - span.start;
        let map = |offset: usize| {
            if old_len == 0 {
                if offset >= span.start {
                    offset + inserted_len
                } else {
                    offset
                }
            } else if offset <= span.start {
                offset
            } else if offset >= span.end {
                offset - old_len + inserted_len
            } else {
                span.start
            }
        };
        Selection::new(map(selection.anchor()), map(selection.head()))
    }

    fn floor_char_offset(&self, offset: usize) -> usize {
        grapheme::floor_char_boundary(&self.text, offset)
    }

    fn clamp_offset(&self, offset: usize) -> usize {
        self.floor_char_offset(offset.min(self.text.len()))
    }

    fn clamp_selection(&self, selection: Selection) -> Selection {
        Selection::new(
            self.clamp_offset(selection.anchor()),
            self.clamp_offset(selection.head()),
        )
    }

    fn snap_grapheme_floor(&self, offset: usize) -> usize {
        let offset = self.clamp_offset(offset);
        if offset == 0 || offset == self.text.len() {
            return offset;
        }
        let previous = grapheme::prev_grapheme_boundary(&self.text, offset);
        if grapheme::next_grapheme_boundary(&self.text, previous) == offset {
            offset
        } else {
            previous
        }
    }
}
