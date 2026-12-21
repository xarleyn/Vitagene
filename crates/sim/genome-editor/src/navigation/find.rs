//! Deterministic literal find/replace engine over normalized editor source.
//!
//! Matches are non-overlapping and sorted by byte offset. Offsets are UTF-8
//! byte offsets into the normalized (LF) source; lines and columns are 1-based
//! for user-facing status and navigation. Empty queries never match.
//!
//! Replacements apply as one undo transaction on [`EditorDocument`] via its
//! public buffer API; an empty replacement deletes the matched span.

use crate::buffer::{EditError, Selection, normalize_newlines};
use crate::document::EditorDocument;
use crate::syntax::SourceSpan;
use crate::syntax::line_index::LineIndex;

/// Default maximum number of matches returned by a find operation.
pub const DEFAULT_MAX_MATCHES: usize = 10_000;

/// Options for literal search and replacement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FindOptions {
    /// Compare case-sensitively when `true`, otherwise use Unicode lowercase
    /// folding per scalar value.
    pub case_sensitive: bool,
    /// Require match boundaries to be non-word characters (or start/end of
    /// source). Word characters are alphanumerics and `_`.
    pub whole_word: bool,
    /// Maximum number of matches to collect. `0` selects
    /// [`DEFAULT_MAX_MATCHES`].
    pub max_matches: usize,
}

impl Default for FindOptions {
    fn default() -> Self {
        Self {
            case_sensitive: false,
            whole_word: false,
            max_matches: DEFAULT_MAX_MATCHES,
        }
    }
}

impl FindOptions {
    /// Default options: case-insensitive, no whole-word constraint, default
    /// match limit.
    pub const fn new() -> Self {
        Self {
            case_sensitive: false,
            whole_word: false,
            max_matches: DEFAULT_MAX_MATCHES,
        }
    }

    /// Case-sensitive search options.
    pub const fn case_sensitive() -> Self {
        Self {
            case_sensitive: true,
            whole_word: false,
            max_matches: DEFAULT_MAX_MATCHES,
        }
    }

    /// Return options with case sensitivity changed.
    pub const fn with_case_sensitive(mut self, case_sensitive: bool) -> Self {
        self.case_sensitive = case_sensitive;
        self
    }

    /// Return options with whole-word matching changed.
    pub const fn with_whole_word(mut self, whole_word: bool) -> Self {
        self.whole_word = whole_word;
        self
    }

    /// Return options with the match limit changed.
    pub const fn with_max_matches(mut self, max_matches: usize) -> Self {
        self.max_matches = max_matches;
        self
    }

    /// Effective match limit (never zero).
    pub const fn effective_limit(self) -> usize {
        if self.max_matches == 0 {
            DEFAULT_MAX_MATCHES
        } else {
            self.max_matches
        }
    }
}

/// One literal match with source span and 1-based line/column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FindMatch {
    /// Byte span in the normalized source.
    pub span: SourceSpan,
    /// 1-based line number.
    pub line: usize,
    /// 1-based column counted in Unicode scalar values.
    pub column: usize,
}

/// Result of a replace operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReplaceResult {
    /// Number of matches actually replaced.
    pub replaced: usize,
    /// True when the document source changed.
    pub changed: bool,
    /// Selection after the operation (clamped in the document).
    pub selection: Selection,
}

/// Find literal matches of `query` in `source`.
///
/// An empty query returns an empty vector. Matches are non-overlapping and
/// scan forward at UTF-8 character boundaries.
pub fn find_matches(source: &str, query: &str, options: FindOptions) -> Vec<FindMatch> {
    find_matches_in_range(source, query, options, SourceSpan::new(0, source.len()))
}

/// Find literal matches restricted to matches fully contained in `range`.
pub fn find_matches_in_range(
    source: &str,
    query: &str,
    options: FindOptions,
    range: SourceSpan,
) -> Vec<FindMatch> {
    if query.is_empty() {
        return Vec::new();
    }
    let end = range.end.min(source.len());
    let start = range.start.min(end);
    if !source.is_char_boundary(start) || !source.is_char_boundary(end) {
        return Vec::new();
    }
    let limit = options.effective_limit();
    let line_index = LineIndex::new(source);
    let mut matches = Vec::new();
    let mut cursor = start;
    while cursor < end && matches.len() < limit {
        let Some(matched) = match_pattern_at(source, cursor, query, options.case_sensitive) else {
            let Some(ch) = source[cursor..].chars().next() else {
                break;
            };
            cursor += ch.len_utf8();
            continue;
        };
        if matched.end <= end
            && (!options.whole_word || whole_word_boundaries(source, cursor, matched.end))
        {
            let position = line_index.position(source, cursor);
            matches.push(FindMatch {
                span: SourceSpan::new(cursor, matched.end),
                line: position.line,
                column: position.column,
            });
            cursor = matched.end;
        } else {
            let Some(ch) = source[cursor..].chars().next() else {
                break;
            };
            cursor += ch.len_utf8();
        }
    }
    matches
}

fn match_pattern_at(
    source: &str,
    start: usize,
    pattern: &str,
    case_sensitive: bool,
) -> Option<std::ops::Range<usize>> {
    let rest = source.get(start..)?;
    if case_sensitive {
        return rest
            .starts_with(pattern)
            .then_some(start..start + pattern.len());
    }
    let mut source_chars = rest.chars();
    let mut matched_bytes = 0usize;
    for pattern_char in pattern.chars() {
        let source_char = source_chars.next()?;
        if !chars_fold_equal(source_char, pattern_char) {
            return None;
        }
        matched_bytes += source_char.len_utf8();
    }
    Some(start..start + matched_bytes)
}

fn chars_fold_equal(left: char, right: char) -> bool {
    left == right || left.to_lowercase().eq(right.to_lowercase())
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn whole_word_boundaries(source: &str, start: usize, end: usize) -> bool {
    let before = source[..start].chars().next_back();
    let after = source[end..].chars().next();
    !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char)
}

/// Next match index at or after `offset`, wrapping to the first match.
///
/// Returns `None` only when `matches` is empty.
pub fn next_match(matches: &[FindMatch], offset: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let index = matches.partition_point(|found| found.span.start < offset);
    if index < matches.len() {
        Some(index)
    } else {
        Some(0)
    }
}

/// Previous match index starting strictly before `offset`, wrapping to the
/// last match.
///
/// Returns `None` only when `matches` is empty.
pub fn previous_match(matches: &[FindMatch], offset: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let index = matches.partition_point(|found| found.span.start < offset);
    if index > 0 {
        Some(index - 1)
    } else {
        Some(matches.len() - 1)
    }
}

/// Index of the match whose span contains `offset` (`start <= offset < end`).
pub fn match_at_offset(matches: &[FindMatch], offset: usize) -> Option<usize> {
    matches
        .iter()
        .position(|found| found.span.start <= offset && offset < found.span.end)
}

/// Index of the match nearest to `offset`; ties prefer the earlier match.
pub fn nearest_match(matches: &[FindMatch], offset: usize) -> Option<usize> {
    let mut best: Option<(usize, usize)> = None;
    for (index, found) in matches.iter().enumerate() {
        let distance = if offset < found.span.start {
            found.span.start - offset
        } else {
            offset.saturating_sub(found.span.end)
        };
        if best.is_none_or(|(best_distance, _)| distance < best_distance) {
            best = Some((distance, index));
        }
    }
    best.map(|(_, index)| index)
}

/// Selection covering a match span.
pub const fn selection_for_match(found: FindMatch) -> Selection {
    Selection::new(found.span.start, found.span.end)
}

fn unchanged(document: &EditorDocument) -> ReplaceResult {
    ReplaceResult {
        replaced: 0,
        changed: false,
        selection: document.selection(),
    }
}

/// Replace one matched span as one undo transaction and select the
/// replacement.
pub fn replace_match_span(
    document: &mut EditorDocument,
    span: SourceSpan,
    replacement: &str,
) -> ReplaceResult {
    let original_source = document.source().to_string();
    if span.end > original_source.len()
        || span.start > span.end
        || !original_source.is_char_boundary(span.start)
        || !original_source.is_char_boundary(span.end)
    {
        return unchanged(document);
    }
    let mut candidate = document.clone();
    let replaced_source_ok = apply_single_edit(&mut candidate, span, replacement);
    if !replaced_source_ok || candidate.source() == original_source {
        return unchanged(document);
    }
    *document = candidate;
    ReplaceResult {
        replaced: 1,
        changed: true,
        selection: document.selection(),
    }
}

fn apply_single_edit(document: &mut EditorDocument, span: SourceSpan, replacement: &str) -> bool {
    let inserted_len = normalize_newlines(replacement).len();
    document
        .buffer_mut()
        .begin_transaction(crate::buffer::TransactionKind::Other);
    let applied = match document.buffer_mut().replace(span, replacement) {
        Ok(changed) => changed,
        Err(_) => {
            document.buffer_mut().end_transaction();
            return false;
        }
    };
    let selection = Selection::new(span.start, span.start + inserted_len);
    document.set_selection(selection);
    document.buffer_mut().end_transaction();
    applied
}

/// Replace the match that is currently selected, or the next match at/after
/// the selection start (wrapping), as one undo transaction.
pub fn replace_current(
    document: &mut EditorDocument,
    query: &str,
    replacement: &str,
    options: FindOptions,
) -> ReplaceResult {
    let source = document.source().to_string();
    let matches = find_matches(&source, query, options);
    if matches.is_empty() {
        return unchanged(document);
    }
    let selection = document.selection();
    let span = selection.span();
    let target = if !selection.is_caret()
        && let Some(found) = matches.iter().find(|found| found.span == span)
    {
        found.span
    } else if let Some(index) = next_match(&matches, span.start) {
        matches[index].span
    } else {
        return unchanged(document);
    };
    replace_match_span(document, target, replacement)
}

/// Replace a specific match identified by its exact span, as one undo
/// transaction.
///
/// The span must be one of the matches produced by `find_matches` for the
/// current document source and options; otherwise the document is unchanged.
pub fn replace_in_match(
    document: &mut EditorDocument,
    query: &str,
    replacement: &str,
    options: FindOptions,
    span: SourceSpan,
) -> ReplaceResult {
    let source = document.source().to_string();
    let matches = find_matches(&source, query, options);
    if !matches.iter().any(|found| found.span == span) {
        return unchanged(document);
    }
    replace_match_span(document, span, replacement)
}

/// Replace every match in the document as one undo transaction.
///
/// The previous selection is preserved through buffer edit adjustment (unless
/// it was inside a replaced span, where it collapses to the replacement
/// start).
pub fn replace_all(
    document: &mut EditorDocument,
    query: &str,
    replacement: &str,
    options: FindOptions,
) -> ReplaceResult {
    let original_source = document.source().to_string();
    let matches = find_matches(&original_source, query, options);
    if matches.is_empty() {
        return unchanged(document);
    }
    let mut candidate = document.clone();
    candidate
        .buffer_mut()
        .begin_transaction(crate::buffer::TransactionKind::Other);
    let mut failed: Option<EditError> = None;
    for found in matches.iter().rev() {
        if let Err(error) = candidate.buffer_mut().replace(found.span, replacement) {
            failed = Some(error);
            break;
        }
    }
    candidate.buffer_mut().end_transaction();
    if failed.is_some() || candidate.source() == original_source {
        return unchanged(document);
    }
    let selection = candidate.selection();
    let replaced = matches.len();
    *document = candidate;
    ReplaceResult {
        replaced,
        changed: true,
        selection,
    }
}
