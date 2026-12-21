//! Go-to-line parser and resolver.
//!
//! Accepted user input forms are `N`, `N:M`, `N : M` and `N M` with optional
//! surrounding whitespace. Line and column are 1-based; out-of-range values
//! clamp to the document bounds. Non-numeric input is rejected.

use std::fmt;

use crate::buffer::Selection;
use crate::document::EditorDocument;
use crate::syntax::line_index::LineIndex;

/// Parsed 1-based line/column request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GoToTarget {
    /// Requested 1-based line (clamped only when resolved).
    pub line: usize,
    /// Requested 1-based column (defaults to `1`).
    pub column: usize,
}

/// Why go-to-line input could not be parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GoToError {
    /// Input is empty or whitespace only.
    Empty,
    /// Input has the wrong shape (too many separators or missing parts).
    InvalidSyntax,
    /// A part is not a decimal number.
    InvalidNumber,
}

impl fmt::Display for GoToError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GoToError::Empty => formatter.write_str("go-to-line input is empty"),
            GoToError::InvalidSyntax => formatter.write_str("go-to-line input has invalid syntax"),
            GoToError::InvalidNumber => formatter.write_str("go-to-line input is not numeric"),
        }
    }
}

impl std::error::Error for GoToError {}

/// Resolved go-to-line destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ResolvedGoTo {
    /// 1-based clamped line number.
    pub line: usize,
    /// 0-based clamped line index.
    pub line_index: usize,
    /// 1-based clamped column counted in Unicode scalar values.
    pub column: usize,
    /// UTF-8 byte offset in the normalized source.
    pub offset: usize,
    /// Caret selection at `offset`.
    pub selection: Selection,
}

/// Parse go-to-line input, returning a typed error on invalid input.
pub fn try_parse_goto_input(input: &str) -> Result<GoToTarget, GoToError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(GoToError::Empty);
    }
    let mut parts: Vec<&str> = trimmed.split(':').collect();
    if parts.len() > 2 {
        return Err(GoToError::InvalidSyntax);
    }
    if parts.len() == 1 {
        let whitespace_parts: Vec<&str> = trimmed.split_whitespace().collect();
        if whitespace_parts.len() > 2 {
            return Err(GoToError::InvalidSyntax);
        }
        parts = whitespace_parts;
    }
    let mut numbers = Vec::with_capacity(parts.len());
    for part in parts {
        let value = part.trim();
        if value.is_empty() {
            return Err(GoToError::InvalidSyntax);
        }
        if !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(GoToError::InvalidNumber);
        }
        let parsed = value
            .parse::<usize>()
            .map_err(|_| GoToError::InvalidNumber)?;
        numbers.push(parsed);
    }
    match numbers.as_slice() {
        [line] => Ok(GoToTarget {
            line: *line,
            column: 1,
        }),
        [line, column] => Ok(GoToTarget {
            line: *line,
            column: *column,
        }),
        _ => Err(GoToError::InvalidSyntax),
    }
}

/// Parse go-to-line input, returning `None` for invalid input.
pub fn parse_goto_input(input: &str) -> Option<GoToTarget> {
    try_parse_goto_input(input).ok()
}

/// Resolve a parsed target against `source`, clamping line and column.
pub fn resolve_goto_target(source: &str, target: GoToTarget) -> ResolvedGoTo {
    let line_index = LineIndex::new(source);
    let line = target.line.clamp(1, line_index.line_count());
    let line_index_zero = line - 1;
    let line_start = line_index.line_start(line).unwrap_or(0);
    let line_text = line_index.line_text(source, line).unwrap_or("");
    let char_count = line_text.chars().count();
    let column = target.column.clamp(1, char_count + 1);
    let byte_in_line: usize = line_text.chars().take(column - 1).map(char::len_utf8).sum();
    let offset = line_start + byte_in_line;
    ResolvedGoTo {
        line,
        line_index: line_index_zero,
        column,
        offset,
        selection: Selection::caret(offset),
    }
}

/// Parse and resolve go-to-line input; returns `None` on invalid input.
pub fn goto_line(source: &str, input: &str) -> Option<ResolvedGoTo> {
    let target = parse_goto_input(input)?;
    Some(resolve_goto_target(source, target))
}

/// Parse and resolve go-to-line input for a document.
pub fn goto_line_in_document(document: &EditorDocument, input: &str) -> Option<ResolvedGoTo> {
    goto_line(document.source(), input)
}

/// Parse, resolve and apply go-to-line input as the document selection.
///
/// Returns the resolved target when input was valid; invalid input leaves the
/// document unchanged.
pub fn apply_goto_line(document: &mut EditorDocument, input: &str) -> Option<ResolvedGoTo> {
    let target = goto_line(document.source(), input)?;
    document.set_selection(target.selection);
    Some(target)
}
