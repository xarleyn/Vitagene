//! Power editing operations: duplicate/move lines, comment toggle and
//! data-level auto-closing bracket pairs.
//!
//! All mutating operations go through public [`EditorDocument`]/`TextBuffer`
//! APIs as a single undo transaction and keep the selection valid. Auto-pair
//! helpers never mutate the document: they return [`TextEdit`] values and the
//! resulting selection for the caller to apply.

use crate::buffer::{Selection, TextBuffer, TransactionKind};
use crate::document::EditorDocument;
use crate::language::TextEdit;
use crate::syntax::{Lexer, SourceSpan, TokenKind};

use super::brackets::{CLOSE_BRACKET, OPEN_BRACKET};

/// Prefix inserted when commenting a line (after its indentation).
pub const LINE_COMMENT_PREFIX: &str = "; ";
/// Marker used to detect an already commented line.
pub const LINE_COMMENT_MARKER: char = ';';
/// Alternate comment syntax `//`; lines starting with it are never modified
/// by [`toggle_line_comment`].
pub const ALTERNATE_COMMENT_PREFIX: &str = "//";

/// One data-level auto-closing pair from the assembly grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AutoPair {
    /// Opening character.
    pub open: char,
    /// Closing character.
    pub close: char,
}

/// Auto-closing pairs supported by ISA v1 assembly syntax.
///
/// Only square brackets occur in the grammar (`POOL[idx]`, `[Rbase + off]`);
/// parentheses and braces are not part of the syntax and are not paired.
pub const AUTO_PAIRS: [AutoPair; 1] = [AutoPair {
    open: OPEN_BRACKET,
    close: CLOSE_BRACKET,
}];

/// Closing character for an opening auto-pair character.
pub fn auto_pair_for_open(open: char) -> Option<char> {
    AUTO_PAIRS
        .iter()
        .find(|pair| pair.open == open)
        .map(|pair| pair.close)
}

/// Opening character for a closing auto-pair character.
pub fn auto_pair_for_close(close: char) -> Option<char> {
    AUTO_PAIRS
        .iter()
        .find(|pair| pair.close == close)
        .map(|pair| pair.open)
}

/// True when `ch` is an auto-pair opening character.
pub fn is_auto_pair_open(ch: char) -> bool {
    auto_pair_for_open(ch).is_some()
}

/// True when `ch` is an auto-pair closing character.
pub fn is_auto_pair_close(ch: char) -> bool {
    auto_pair_for_close(ch).is_some()
}

/// Result of typing or backspacing with auto-pair support.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoPairResult {
    /// Edits in original source coordinates (caller applies descending).
    pub edits: Vec<TextEdit>,
    /// Selection after the edits are applied.
    pub selection: Selection,
    /// True when typing a closing bracket skipped over an existing one.
    pub skipped_over: bool,
    /// True when an open bracket wrapped a non-empty selection.
    pub wrapped_selection: bool,
}

fn selected_line_range(buffer: &TextBuffer) -> (usize, usize) {
    let selection = buffer.selection();
    let span = selection.span();
    let start_line = buffer.line_index(span.start);
    let mut end_line = buffer.line_index(span.end);
    if !selection.is_caret() && end_line > start_line && span.end == buffer.line_start(span.end) {
        end_line -= 1;
    }
    (start_line, end_line)
}

fn line_block_text(buffer: &TextBuffer, start_line: usize, end_line: usize) -> String {
    let mut text = String::new();
    for line in start_line..=end_line {
        if line > start_line {
            text.push('\n');
        }
        text.push_str(buffer.line_text(line).unwrap_or(""));
    }
    text
}

fn apply_region_edit(
    document: &mut EditorDocument,
    span: SourceSpan,
    replacement: &str,
    selection: Selection,
) -> bool {
    let original = document.source().to_string();
    let mut candidate = document.clone();
    candidate
        .buffer_mut()
        .begin_transaction(TransactionKind::Other);
    let result = candidate.buffer_mut().replace(span, replacement);
    if result.is_err() {
        candidate.buffer_mut().end_transaction();
        return false;
    }
    if candidate.source() == original {
        candidate.buffer_mut().end_transaction();
        return false;
    }
    candidate.set_selection(selection);
    candidate.buffer_mut().end_transaction();
    *document = candidate;
    true
}

fn apply_edits(
    document: &mut EditorDocument,
    edits: &[(SourceSpan, String)],
    selection: Selection,
) -> bool {
    let original = document.source().to_string();
    let mut candidate = document.clone();
    candidate
        .buffer_mut()
        .begin_transaction(TransactionKind::Other);
    for (span, replacement) in edits.iter().rev() {
        if candidate.buffer_mut().replace(*span, replacement).is_err() {
            candidate.buffer_mut().end_transaction();
            return false;
        }
    }
    if candidate.source() == original {
        candidate.buffer_mut().end_transaction();
        return false;
    }
    candidate.set_selection(selection);
    candidate.buffer_mut().end_transaction();
    *document = candidate;
    true
}

/// Duplicate the current line, or every line touched by the selection.
///
/// The duplicate is inserted immediately below the selected block and the
/// caret/selection moves to the duplicate preserving relative offsets.
pub fn duplicate_line(document: &mut EditorDocument) -> bool {
    let source = document.source().to_string();
    let buffer = document.buffer();
    let selection = buffer.selection();
    let (start_line, end_line) = selected_line_range(buffer);
    let Some(end_range) = buffer.line_range(end_line) else {
        return false;
    };
    let Some(end_with_newline) = buffer.line_range_with_newline(end_line) else {
        return false;
    };
    let block_text = line_block_text(buffer, start_line, end_line);
    let has_trailing_newline = end_with_newline.end > end_range.end;
    let (insertion_offset, inserted_text) = if has_trailing_newline {
        (end_with_newline.end, format!("{block_text}\n"))
    } else {
        (end_range.end, format!("\n{block_text}"))
    };
    if insertion_offset > source.len() {
        return false;
    }
    let shift = inserted_text.len();
    let mapped = Selection::new(selection.anchor() + shift, selection.head() + shift);
    apply_region_edit(
        document,
        SourceSpan::empty(insertion_offset),
        &inserted_text,
        mapped,
    )
}

/// Duplicate the selected text immediately after itself and select the copy.
///
/// With a caret selection this behaves like [`duplicate_line`].
pub fn duplicate_selection(document: &mut EditorDocument) -> bool {
    let selection = document.selection();
    if selection.is_caret() {
        return duplicate_line(document);
    }
    let span = selection.span();
    let Some(selected) = document
        .source()
        .get(span.start..span.end)
        .map(str::to_string)
    else {
        return false;
    };
    let insert_at = span.end;
    let copy_len = selected.len();
    let new_selection = Selection::new(insert_at, insert_at + copy_len);
    apply_region_edit(
        document,
        SourceSpan::empty(insert_at),
        &selected,
        new_selection,
    )
}

fn shifted_selection(selection: Selection, delta: isize) -> Selection {
    let map = |offset: usize| -> usize {
        let shifted = offset as isize + delta;
        shifted.max(0) as usize
    };
    Selection::new(map(selection.anchor()), map(selection.head()))
}

fn move_lines(document: &mut EditorDocument, up: bool) -> bool {
    let source = document.source().to_string();
    let buffer = document.buffer();
    let selection = buffer.selection();
    let (start_line, end_line) = selected_line_range(buffer);
    let line_count = buffer.line_count();
    let trailing_empty_line =
        |line: usize| line + 1 == line_count && buffer.line_text(line).is_some_and(str::is_empty);
    if trailing_empty_line(start_line) && trailing_empty_line(end_line) {
        return false;
    }
    if up {
        if start_line == 0 {
            return false;
        }
        let previous_line = start_line - 1;
        let Some(region_start) = buffer.line_range(previous_line).map(|span| span.start) else {
            return false;
        };
        let Some(region_end) = buffer
            .line_range_with_newline(end_line)
            .map(|span| span.end)
        else {
            return false;
        };
        let Some(block_start) = buffer.line_range(start_line).map(|span| span.start) else {
            return false;
        };
        let previous_content = buffer.line_text(previous_line).unwrap_or("");
        let block_lines: Vec<&str> = (start_line..=end_line)
            .map(|line| buffer.line_text(line).unwrap_or(""))
            .collect();
        let trailing_newline = source[region_start..region_end].ends_with('\n');
        let mut replacement = block_lines.join("\n");
        replacement.push('\n');
        replacement.push_str(previous_content);
        if trailing_newline {
            replacement.push('\n');
        }
        let delta = region_start as isize - block_start as isize;
        let mapped = shifted_selection(selection, delta);
        apply_region_edit(
            document,
            SourceSpan::new(region_start, region_end),
            &replacement,
            mapped,
        )
    } else {
        let next_line = end_line + 1;
        if next_line >= line_count || trailing_empty_line(next_line) {
            return false;
        }
        let Some(region_start) = buffer.line_range(start_line).map(|span| span.start) else {
            return false;
        };
        let Some(region_end) = buffer
            .line_range_with_newline(next_line)
            .map(|span| span.end)
        else {
            return false;
        };
        let next_content = buffer.line_text(next_line).unwrap_or("");
        let block_lines: Vec<&str> = (start_line..=end_line)
            .map(|line| buffer.line_text(line).unwrap_or(""))
            .collect();
        let trailing_newline = source[region_start..region_end].ends_with('\n');
        let mut replacement = next_content.to_string();
        replacement.push('\n');
        replacement.push_str(&block_lines.join("\n"));
        if trailing_newline {
            replacement.push('\n');
        }
        let delta = (next_content.len() + 1) as isize;
        let mapped = shifted_selection(selection, delta);
        apply_region_edit(
            document,
            SourceSpan::new(region_start, region_end),
            &replacement,
            mapped,
        )
    }
}

/// Move the current line, or all selected lines, one line up.
pub fn move_lines_up(document: &mut EditorDocument) -> bool {
    move_lines(document, true)
}

/// Move the current line, or all selected lines, one line down.
pub fn move_lines_down(document: &mut EditorDocument) -> bool {
    move_lines(document, false)
}

/// Move the current selection's lines up (alias of [`move_lines_up`]).
pub fn move_selection_up(document: &mut EditorDocument) -> bool {
    move_lines_up(document)
}

/// Move the current selection's lines down (alias of [`move_lines_down`]).
pub fn move_selection_down(document: &mut EditorDocument) -> bool {
    move_lines_down(document)
}

/// Delete the selected lines (or the current line) via editor-core buffer
/// behavior.
pub fn delete_current_line(document: &mut EditorDocument) -> bool {
    document.buffer_mut().delete_line()
}

fn map_offset_through_edits(offset: usize, edits: &[(SourceSpan, String)]) -> usize {
    let mut mapped = offset as isize;
    for (span, replacement) in edits {
        if span.start > offset {
            break;
        }
        if span.is_empty() {
            if span.start <= offset {
                mapped += replacement.len() as isize;
            }
        } else if offset >= span.end {
            mapped += replacement.len() as isize - span.len() as isize;
        } else if offset > span.start {
            mapped -= (offset - span.start) as isize;
        }
    }
    mapped.max(0) as usize
}

fn map_selection_through_edits(selection: Selection, edits: &[(SourceSpan, String)]) -> Selection {
    Selection::new(
        map_offset_through_edits(selection.anchor(), edits),
        map_offset_through_edits(selection.head(), edits),
    )
}

/// Toggle `; ` line comments for the current line or all selected lines.
///
/// - Commenting inserts `; ` after the line's leading indentation.
/// - When every eligible selected line is already commented with `;`, one
///   `; ` (or `;`) is removed from each.
/// - Blank/whitespace-only lines and `//` comment lines are left untouched.
/// - Partially selected multi-line ranges behave on complete lines.
/// - The operation is one undo transaction and maps the selection through
///   inserted/removed markers.
pub fn toggle_line_comment(document: &mut EditorDocument) -> bool {
    let source = document.source().to_string();
    let buffer = document.buffer();
    let selection = buffer.selection();
    let (start_line, end_line) = selected_line_range(buffer);

    struct LineCommentInfo {
        line_start: usize,
        indent: usize,
        eligible: bool,
        semicolon: bool,
    }

    let mut infos = Vec::new();
    for line in start_line..=end_line {
        let Some(range) = buffer.line_range(line) else {
            continue;
        };
        let line_text = source.get(range.start..range.end).unwrap_or("");
        let indent = line_text
            .bytes()
            .take_while(|byte| *byte == b' ' || *byte == b'\t')
            .count();
        let rest = line_text.get(indent..).unwrap_or("");
        let is_empty = line_text.trim().is_empty();
        let is_slash = rest.starts_with(ALTERNATE_COMMENT_PREFIX);
        let is_semicolon = rest.starts_with(LINE_COMMENT_MARKER);
        infos.push(LineCommentInfo {
            line_start: range.start,
            indent,
            eligible: !is_empty && !is_slash,
            semicolon: is_semicolon,
        });
    }
    if !infos.iter().any(|info| info.eligible) {
        return false;
    }
    let all_commented = infos
        .iter()
        .filter(|info| info.eligible)
        .all(|info| info.semicolon);
    let mut edits: Vec<(SourceSpan, String)> = Vec::new();
    for info in &infos {
        if !info.eligible {
            continue;
        }
        let position = info.line_start + info.indent;
        if all_commented {
            if info.semicolon {
                let rest = source.get(position..).unwrap_or("");
                let remove_len = if rest.starts_with("; ") {
                    2
                } else if rest.starts_with(';') {
                    1
                } else {
                    0
                };
                if remove_len > 0 {
                    edits.push((
                        SourceSpan::new(position, position + remove_len),
                        String::new(),
                    ));
                }
            }
        } else if !info.semicolon {
            edits.push((SourceSpan::empty(position), LINE_COMMENT_PREFIX.to_string()));
        }
    }
    if edits.is_empty() {
        return false;
    }
    edits.sort_by_key(|(span, _)| (span.start, span.end));
    let mapped = map_selection_through_edits(selection, &edits);
    apply_edits(document, &edits, mapped)
}

/// True when `offset` is strictly inside (or at the end of) a `;`/`//` comment
/// token. The start offset before the comment marker is not considered inside
/// the comment.
pub fn is_offset_in_comment(source: &str, offset: usize) -> bool {
    Lexer::new(source).tokenize().iter().any(|token| {
        token.kind == TokenKind::Comment && token.span.start < offset && offset <= token.span.end
    })
}

/// Data-level auto-pair handling for a typed character.
///
/// - Typing `[` inserts `[]` and places the caret between them; with a
///   non-empty selection it wraps the selection in `[` and `]`.
/// - Typing `]` immediately before an existing `]` skips over it (empty edits,
///   caret advances by one).
/// - Inside comments the helper returns `None` so the caller inserts the
///   character normally.
/// - Returns `None` when the character has no special behavior.
pub fn handle_auto_pair(source: &str, selection: Selection, typed: char) -> Option<AutoPairResult> {
    if is_offset_in_comment(source, selection.start())
        || is_offset_in_comment(source, selection.end())
    {
        return None;
    }
    if let Some(close) = auto_pair_for_open(typed) {
        if selection.is_caret() {
            let offset = selection.head().min(source.len());
            if !source.is_char_boundary(offset) {
                return None;
            }
            let mut text = String::new();
            text.push(typed);
            text.push(close);
            return Some(AutoPairResult {
                edits: vec![TextEdit::new(SourceSpan::empty(offset), text)],
                selection: Selection::caret(offset + typed.len_utf8()),
                skipped_over: false,
                wrapped_selection: false,
            });
        }
        let span = selection.span();
        if !source.is_char_boundary(span.start) || !source.is_char_boundary(span.end) {
            return None;
        }
        let mut open_text = String::new();
        open_text.push(typed);
        let mut close_text = String::new();
        close_text.push(close);
        let edits = vec![
            TextEdit::new(SourceSpan::empty(span.start), open_text),
            TextEdit::new(SourceSpan::empty(span.end), close_text),
        ];
        let open_len = typed.len_utf8();
        let selection = Selection::new(span.start + open_len, span.end + open_len);
        return Some(AutoPairResult {
            edits,
            selection,
            skipped_over: false,
            wrapped_selection: true,
        });
    }
    if auto_pair_for_close(typed).is_some() && selection.is_caret() {
        let offset = selection.head().min(source.len());
        if !source.is_char_boundary(offset) {
            return None;
        }
        if source[offset..].starts_with(typed) {
            return Some(AutoPairResult {
                edits: Vec::new(),
                selection: Selection::caret(offset + typed.len_utf8()),
                skipped_over: true,
                wrapped_selection: false,
            });
        }
    }
    None
}

/// Data-level auto-pair backspace: when the caret sits between an opening and
/// its closing auto-pair character, delete both in one edit.
pub fn handle_auto_backspace(source: &str, selection: Selection) -> Option<AutoPairResult> {
    if !selection.is_caret() {
        return None;
    }
    let offset = selection.head().min(source.len());
    if offset == 0 || offset > source.len() || !source.is_char_boundary(offset) {
        return None;
    }
    let previous = source[..offset].chars().next_back()?;
    let close = auto_pair_for_open(previous)?;
    if !source[offset..].starts_with(close) {
        return None;
    }
    if is_offset_in_comment(source, offset - previous.len_utf8())
        || is_offset_in_comment(source, offset)
    {
        return None;
    }
    let span = SourceSpan::new(offset - previous.len_utf8(), offset + close.len_utf8());
    Some(AutoPairResult {
        edits: vec![TextEdit::new(span, String::new())],
        selection: Selection::caret(span.start),
        skipped_over: false,
        wrapped_selection: false,
    })
}
