//! Deterministic line index with 1-based line/column and UTF-16 offsets.
//!
//! The index is built from byte offsets and understands all three common line
//! terminators (`\n`, `\r\n` and lone `\r`). It never allocates per-character
//! data; positions and UTF-16 offsets are computed from line start metadata.

use super::token::SourceSpan;

/// Position of a byte offset in a source string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Position {
    /// UTF-8 byte offset in the source.
    pub byte_offset: usize,
    /// 1-based line number.
    pub line: usize,
    /// 1-based column counted in Unicode scalar values.
    pub column: usize,
    /// UTF-16 code-unit offset from the start of the file (0-based).
    pub utf16_offset: usize,
    /// 1-based column counted in UTF-16 code units.
    pub utf16_column: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LineMeta {
    /// Byte offset of the first byte of the line.
    start: usize,
    /// Byte offset just after the line content (before the terminator).
    content_end: usize,
    /// Line terminator length in bytes: `0`, `1` or `2` (`\r\n`).
    newline_len: u8,
    /// UTF-16 offset of the line start.
    utf16_start: usize,
    /// UTF-16 length of content plus terminator.
    utf16_len: usize,
}

impl LineMeta {
    fn line_end(self) -> usize {
        self.content_end + usize::from(self.newline_len)
    }
}

/// Index of line starts in a source string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineIndex {
    lines: Vec<LineMeta>,
}

impl Default for LineIndex {
    fn default() -> Self {
        Self {
            lines: vec![LineMeta {
                start: 0,
                content_end: 0,
                newline_len: 0,
                utf16_start: 0,
                utf16_len: 0,
            }],
        }
    }
}

impl LineIndex {
    /// Build a line index for `source`.
    pub fn new(source: &str) -> Self {
        let lines = scan_lines(source, 0, source.len(), 0, true);
        Self { lines }
    }

    /// Number of lines. A non-empty trailing newline creates a final empty
    /// line; an empty source still has one (empty) line.
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// 0-based index of the line containing byte `offset` (clamped).
    pub fn line_index_of_offset(&self, offset: usize) -> usize {
        let probe = self.lines.partition_point(|line| line.start <= offset);
        probe.saturating_sub(1).min(self.lines.len() - 1)
    }

    /// 1-based line number containing byte `offset` (clamped).
    pub fn line_of_offset(&self, offset: usize) -> usize {
        self.line_index_of_offset(offset) + 1
    }

    /// Byte offset of the start of a 1-based line.
    pub fn line_start(&self, line: usize) -> Option<usize> {
        Some(self.meta(line)?.start)
    }

    /// Byte span of a 1-based line including its terminator.
    pub fn line_span(&self, line: usize) -> Option<SourceSpan> {
        let meta = self.meta(line)?;
        Some(SourceSpan::new(meta.start, meta.line_end()))
    }

    /// Byte span of a 1-based line excluding its terminator.
    pub fn line_content_span(&self, line: usize) -> Option<SourceSpan> {
        let meta = self.meta(line)?;
        Some(SourceSpan::new(meta.start, meta.content_end))
    }

    /// Line text excluding its terminator.
    pub fn line_text<'a>(&self, source: &'a str, line: usize) -> Option<&'a str> {
        let meta = self.meta(line)?;
        source.get(meta.start..meta.content_end)
    }

    /// Line terminator length in bytes: `0`, `1` (`\n`/`\r`) or `2` (`\r\n`).
    pub fn line_newline_len(&self, line: usize) -> Option<u8> {
        self.meta(line).map(|meta| meta.newline_len)
    }

    /// Position of a byte offset, including 1-based line/column and UTF-16
    /// offsets. Offsets past the end are clamped to `source.len()`.
    pub fn position(&self, source: &str, byte_offset: usize) -> Position {
        let offset = byte_offset.min(source.len());
        let index = self.line_index_of_offset(offset);
        let meta = self.lines[index];
        let prefix = if offset >= meta.start {
            source.get(meta.start..offset).unwrap_or("")
        } else {
            ""
        };
        let column = prefix.chars().count() + 1;
        let utf16_column = prefix.encode_utf16().count() + 1;
        Position {
            byte_offset: offset,
            line: index + 1,
            column,
            utf16_offset: meta.utf16_start + utf16_column - 1,
            utf16_column,
        }
    }

    /// UTF-16 code-unit offset for a byte offset (0-based, clamped).
    pub fn utf16_offset(&self, source: &str, byte_offset: usize) -> usize {
        self.position(source, byte_offset).utf16_offset
    }

    /// Byte offset for a UTF-16 code-unit offset.
    ///
    /// Returns `None` when the offset is past the end of the file or points
    /// inside a surrogate pair (no UTF-8 byte boundary exists there).
    pub fn byte_offset_from_utf16(&self, source: &str, utf16_offset: usize) -> Option<usize> {
        let last = *self.lines.last()?;
        let total_utf16 = last.utf16_start + last.utf16_len;
        if utf16_offset > total_utf16 {
            return None;
        }
        let probe = self
            .lines
            .partition_point(|line| line.utf16_start <= utf16_offset);
        let index = probe.saturating_sub(1).min(self.lines.len() - 1);
        let meta = self.lines[index];
        let mut remaining = utf16_offset - meta.utf16_start;
        if remaining == 0 {
            return Some(meta.start);
        }
        let slice = source.get(meta.start..meta.line_end())?;
        for (byte_index, ch) in slice.char_indices() {
            if remaining == 0 {
                return Some(meta.start + byte_index);
            }
            let units = ch.len_utf16();
            if remaining < units {
                return None;
            }
            remaining -= units;
        }
        if remaining == 0 {
            Some(meta.start + slice.len())
        } else {
            None
        }
    }

    fn meta(&self, line: usize) -> Option<LineMeta> {
        let index = line.checked_sub(1)?;
        self.lines.get(index).copied()
    }

    /// Incrementally update line metadata after replacing `old_source[start..end]`
    /// with `new_text`, where `new_source` is the resulting full text.
    ///
    /// Only the affected line range is rescanned; untouched suffix lines are
    /// shifted by the byte/UTF-16 deltas.
    pub(crate) fn splice(
        &mut self,
        old_source: &str,
        start: usize,
        end: usize,
        new_text: &str,
        new_source: &str,
    ) {
        let removed_len = end - start;
        let delta_byte = new_text.len() as isize - removed_len as isize;
        let removed_utf16 = old_source
            .get(start..end)
            .map(|text| text.encode_utf16().count())
            .unwrap_or(0);
        let added_utf16 = new_text.encode_utf16().count();
        let delta_utf16 = added_utf16 as isize - removed_utf16 as isize;

        let first = self.line_index_of_offset(start);
        let last = self.line_index_of_offset(end);
        let affected_start = self.lines[first].start;
        let utf16_start = self.lines[first].utf16_start;
        let suffix_old_start = self.lines.get(last + 1).map(|meta| meta.start);
        let suffix_new_start = suffix_old_start.map(|value| shift(value, delta_byte));
        let affected_end = suffix_new_start.unwrap_or(new_source.len());
        let segment = new_source.get(affected_start..affected_end).unwrap_or("");
        let new_metas = scan_lines(
            segment,
            affected_start,
            affected_end,
            utf16_start,
            suffix_new_start.is_none(),
        );

        let old_suffix: Vec<LineMeta> = self.lines.drain(last + 1..).collect();
        self.lines.truncate(first);
        self.lines.extend(new_metas);
        for mut meta in old_suffix {
            meta.start = shift(meta.start, delta_byte);
            meta.content_end = shift(meta.content_end, delta_byte);
            meta.utf16_start = shift(meta.utf16_start, delta_utf16);
            self.lines.push(meta);
        }
        debug_assert_eq!(
            self.line_index_of_offset(new_source.len()),
            self.lines.len() - 1
        );
    }
}

fn shift(value: usize, delta: isize) -> usize {
    (value as isize + delta) as usize
}

/// Scan `segment`, which corresponds to `source[base..base + segment.len())`,
/// and produce line metadata starting at UTF-16 offset `utf16_start`.
fn scan_lines(
    segment: &str,
    base: usize,
    segment_end: usize,
    utf16_start: usize,
    include_trailing_empty: bool,
) -> Vec<LineMeta> {
    let bytes = segment.as_bytes();
    let mut lines = Vec::new();
    let mut line_start_local = 0usize;
    let mut utf16_cursor = utf16_start;
    let mut i = 0usize;
    while i < bytes.len() {
        let newline_len = match bytes[i] {
            b'\r' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    2usize
                } else {
                    1usize
                }
            }
            b'\n' => 1usize,
            _ => {
                i += 1;
                continue;
            }
        };
        let content = &segment[line_start_local..i];
        let utf16_content = content.encode_utf16().count();
        let utf16_len = utf16_content + newline_len;
        lines.push(LineMeta {
            start: base + line_start_local,
            content_end: base + i,
            newline_len: newline_len as u8,
            utf16_start: utf16_cursor,
            utf16_len,
        });
        utf16_cursor += utf16_len;
        i += newline_len;
        line_start_local = i;
    }
    if include_trailing_empty || line_start_local < bytes.len() || lines.is_empty() {
        let content = &segment[line_start_local..];
        let utf16_len = content.encode_utf16().count();
        lines.push(LineMeta {
            start: base + line_start_local,
            content_end: segment_end,
            newline_len: 0,
            utf16_start: utf16_cursor,
            utf16_len,
        });
    }
    lines
}
