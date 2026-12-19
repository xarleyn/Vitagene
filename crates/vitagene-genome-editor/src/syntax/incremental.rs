//! Incremental assembly parsing.
//!
//! [`IncrementalParser`] owns the source text, a [`LineIndex`], per-line lexed
//! tokens and cached top-level/gene-body parse results. Applying an edit
//! rescans only the affected line range of the line index, re-lexes only the
//! changed lines and re-parses only lines whose cached result for the current
//! line context is missing. The rebuilt CST is guaranteed to equal a fresh
//! full parse of the edited source.

use std::fmt;

use super::cst::Cst;
use super::line_index::LineIndex;
use super::parser::{CachedLine, build_cst, build_line_caches};

/// Typed error for an invalid incremental edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EditError {
    /// `start > end` or `end` lies past the end of the source.
    OutOfBounds {
        /// Edit start byte offset.
        start: usize,
        /// Edit end byte offset.
        end: usize,
        /// Current source length in bytes.
        len: usize,
    },
    /// An edit boundary does not fall on a UTF-8 character boundary.
    NotCharBoundary {
        /// Invalid byte offset.
        offset: usize,
    },
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::OutOfBounds { start, end, len } => {
                write!(
                    f,
                    "edit range {start}..{end} is out of bounds for length {len}"
                )
            }
            EditError::NotCharBoundary { offset } => {
                write!(f, "edit offset {offset} is not a UTF-8 character boundary")
            }
        }
    }
}

impl std::error::Error for EditError {}

/// Incremental parser state with revision, line index and cached line parses.
#[derive(Debug, Clone)]
pub struct IncrementalParser {
    source: String,
    line_index: LineIndex,
    caches: Vec<CachedLine>,
    cst: Cst,
    revision: u64,
}

impl IncrementalParser {
    /// Parse initial source at revision `0`.
    pub fn new(source: impl Into<String>) -> Self {
        let source = source.into();
        let line_index = LineIndex::new(&source);
        let mut caches = build_line_caches(&source, &line_index);
        let cst = build_cst(&source, line_index.clone(), &mut caches, 0);
        Self {
            source,
            line_index,
            caches,
            cst,
            revision: 0,
        }
    }

    /// Current source text.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Current CST (revision matches [`IncrementalParser::revision`]).
    pub fn cst(&self) -> &Cst {
        &self.cst
    }

    /// Current line index.
    pub fn line_index(&self) -> &LineIndex {
        &self.line_index
    }

    /// Current revision counter (incremented after each applied edit).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Apply an edit replacing the byte range `start..old_end` with
    /// `replacement` and return the new revision.
    ///
    /// The API is independent of editor buffer change enums: callers pass a
    /// byte range and the replacement text (whose length is `replacement.len()`).
    pub fn apply_edit(
        &mut self,
        start: usize,
        old_end: usize,
        replacement: &str,
    ) -> Result<u64, EditError> {
        let len = self.source.len();
        if start > old_end || old_end > len {
            return Err(EditError::OutOfBounds {
                start,
                end: old_end,
                len,
            });
        }
        if !self.source.is_char_boundary(start) {
            return Err(EditError::NotCharBoundary { offset: start });
        }
        if !self.source.is_char_boundary(old_end) {
            return Err(EditError::NotCharBoundary { offset: old_end });
        }

        let old_line_count = self.line_index.line_count();
        let first_line = self.line_index.line_index_of_offset(start);
        let last_line = self.line_index.line_index_of_offset(old_end);
        let suffix_count = old_line_count.saturating_sub(last_line + 1);

        let mut new_source =
            String::with_capacity(len.saturating_sub(old_end - start) + replacement.len());
        new_source.push_str(&self.source[..start]);
        new_source.push_str(replacement);
        new_source.push_str(&self.source[old_end..]);

        self.line_index
            .splice(&self.source, start, old_end, replacement, &new_source);
        self.source = new_source;
        self.revision += 1;

        let new_line_count = self.line_index.line_count();
        let new_affected_count = new_line_count.saturating_sub(first_line + suffix_count);
        let mut new_caches = Vec::with_capacity(new_affected_count);
        for line_index in first_line..first_line + new_affected_count {
            let line = line_index + 1;
            let content = self.line_index.line_text(&self.source, line).unwrap_or("");
            let newline_len = self.line_index.line_newline_len(line).unwrap_or(0);
            new_caches.push(CachedLine::new(content, newline_len));
        }
        let old_suffix: Vec<CachedLine> = self.caches.drain(last_line + 1..).collect();
        self.caches.truncate(first_line);
        self.caches.extend(new_caches);
        self.caches.extend(old_suffix);
        debug_assert_eq!(self.caches.len(), self.line_index.line_count());

        self.cst = build_cst(
            &self.source,
            self.line_index.clone(),
            &mut self.caches,
            self.revision,
        );
        Ok(self.revision)
    }

    /// Alias for [`IncrementalParser::apply_edit`] matching edit-delta
    /// terminology in editor buffers.
    pub fn apply_change(
        &mut self,
        start: usize,
        old_end: usize,
        replacement: &str,
    ) -> Result<u64, EditError> {
        self.apply_edit(start, old_end, replacement)
    }

    /// Insert text at a byte offset.
    pub fn apply_insert(&mut self, offset: usize, text: &str) -> Result<u64, EditError> {
        self.apply_edit(offset, offset, text)
    }

    /// Delete a byte range.
    pub fn apply_delete(&mut self, start: usize, end: usize) -> Result<u64, EditError> {
        self.apply_edit(start, end, "")
    }
}
