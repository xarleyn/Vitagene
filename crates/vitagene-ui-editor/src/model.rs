//! Virtualized editor view model: semantics from editor core, viewport geometry
//! and display-coordinate mapping.
//!
//! Everything in this module is deterministic and headless-testable: it never
//! touches a GPUI window, world state, `SimBridge`, RNG or `state_hash`. The
//! GPUI widget supplies real shaped-text metrics through
//! [`EditorTextMeasurer`](crate::measure::EditorTextMeasurer).

use std::ops::Range;
use std::rc::Rc;

use gpui::{Pixels, Point, Size};
use vitagene_genome_editor::buffer::{SelectionSet, TextPosition, TransactionKind};
use vitagene_genome_editor::language::diagnostics::syntax_diagnostics;
use vitagene_genome_editor::navigation::folding::{FoldKind, FoldVisibleLine, FoldingModel};
use vitagene_genome_editor::syntax::LineIndex;
use vitagene_genome_editor::{
    Cst, Diagnostic, DiagnosticSeverity, EditorDocument, Parser, Selection, SourceSpan, TextEdit,
    validate_assembly,
};

use crate::folding::{FOLD_COLLAPSED_GLYPH, FOLD_EXPANDED_GLYPH};
use crate::highlight::{StyledSpan, classify_token};
use crate::measure::{EditorTextMeasurer, ceil_char_boundary, floor_char_boundary};
use crate::power_tools::bracket_highlight_for_offset;
use crate::theme::{DEFAULT_TAB_WIDTH, EditorTheme, MAX_TAB_WIDTH, MIN_TAB_WIDTH};

/// Zero-based line cursor motion supported by keyboard navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CursorMotion {
    /// One grapheme left.
    Left,
    /// One grapheme right.
    Right,
    /// One word left.
    WordLeft,
    /// One word right.
    WordRight,
    /// Start of the current line.
    LineStart,
    /// End of the current line.
    LineEnd,
    /// Start of the document.
    DocumentStart,
    /// End of the document.
    DocumentEnd,
    /// One line up.
    Up,
    /// One line down.
    Down,
    /// One page up.
    PageUp,
    /// One page down.
    PageDown,
}

/// Viewport geometry in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorViewportGeometry {
    /// Viewport width in logical pixels.
    pub width: Pixels,
    /// Viewport height in logical pixels.
    pub height: Pixels,
    /// Vertical scroll offset from the top of the document in logical pixels.
    pub scroll_top: Pixels,
    /// Device pixel ratio reported by the window (used for DPR-aware strokes).
    pub scale_factor: f32,
}

impl Default for EditorViewportGeometry {
    fn default() -> Self {
        Self {
            width: Pixels::ZERO,
            height: Pixels::ZERO,
            scroll_top: Pixels::ZERO,
            scale_factor: 1.0,
        }
    }
}

impl EditorViewportGeometry {
    /// Geometry with zero scroll and scale factor 1.0.
    pub fn new(width: Pixels, height: Pixels) -> Self {
        Self {
            width,
            height,
            scroll_top: Pixels::ZERO,
            scale_factor: 1.0,
        }
    }

    /// Copy with a different vertical scroll offset.
    pub fn with_scroll_top(mut self, scroll_top: Pixels) -> Self {
        self.scroll_top = scroll_top;
        self
    }

    /// Copy with a different device pixel ratio.
    pub fn with_scale_factor(mut self, scale_factor: f32) -> Self {
        self.scale_factor = scale_factor;
        self
    }
}

/// Result of mapping a viewport-local mouse position to source text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditorHit {
    /// Zero-based line index.
    pub line: usize,
    /// Absolute UTF-8 byte offset in the normalized source.
    pub byte_offset: usize,
    /// UTF-8 byte column within the line (editor-core `TextPosition::column`).
    pub byte_column: usize,
    /// Zero-based Unicode scalar column within the line.
    pub char_column: usize,
    /// Zero-based UTF-16 code-unit column within the line.
    pub utf16_column: usize,
    /// Editor-core buffer position (zero-based line, byte and UTF-16 columns).
    pub position: TextPosition,
}

/// Result of mapping a source offset back to viewport-local geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorPoint {
    /// Zero-based line index.
    pub line: usize,
    /// Absolute UTF-8 byte offset in the normalized source.
    pub byte_offset: usize,
    /// UTF-8 byte column within the line.
    pub byte_column: usize,
    /// Zero-based Unicode scalar column within the line.
    pub char_column: usize,
    /// Zero-based UTF-16 code-unit column within the line.
    pub utf16_column: usize,
    /// Editor-core buffer position.
    pub position: TextPosition,
    /// Viewport-local x coordinate (includes gutter and text padding).
    pub x: Pixels,
    /// Viewport-local y coordinate of the row top (includes scroll offset).
    pub y: Pixels,
}

/// One visible line with its expanded display text and styled spans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleLine {
    /// Zero-based line index.
    pub line: usize,
    /// Line text with tabs expanded to spaces.
    pub display_text: String,
    /// Highlighted spans in expanded display byte coordinates.
    pub spans: Vec<StyledSpan>,
}

/// Non-color diagnostic marker shown in the gutter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GutterMarker {
    /// Zero-based line index.
    pub line: usize,
    /// Highest diagnostic severity touching the line.
    pub severity: DiagnosticSeverity,
    /// Non-color glyph for the severity.
    pub glyph: &'static str,
    /// True for informational/quick-fix markers.
    pub quick_fix: bool,
}

/// Selection span in expanded display byte coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SelectionDisplayRange {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) includes_newline: bool,
}

/// Diagnostic span in expanded display byte coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DiagnosticDisplayRange {
    pub(crate) severity: DiagnosticSeverity,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

/// Line boundaries in normalized source bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LineBounds {
    pub(crate) start: usize,
    pub(crate) content_end: usize,
    pub(crate) full_end: usize,
}

/// Expanded display line with byte-offset mapping to the source line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExpandedLine {
    pub(crate) text: String,
    source_to_display: Vec<usize>,
    display_to_source: Vec<usize>,
}

impl ExpandedLine {
    pub(crate) fn display_offset_for_source(
        &self,
        line_text: &str,
        line_start: usize,
        offset: usize,
    ) -> usize {
        let relative = floor_char_boundary(
            line_text,
            offset.saturating_sub(line_start).min(line_text.len()),
        );
        self.source_to_display[relative.min(self.source_to_display.len() - 1)]
    }

    pub(crate) fn source_offset_for_display(&self, display_offset: usize) -> usize {
        let index = display_offset.min(self.display_to_source.len() - 1);
        self.display_to_source[index]
    }

    pub(crate) fn display_range(
        &self,
        line_text: &str,
        line_start: usize,
        span: SourceSpan,
    ) -> Range<usize> {
        let start = floor_char_boundary(
            line_text,
            span.start.saturating_sub(line_start).min(line_text.len()),
        );
        let end = ceil_char_boundary(
            line_text,
            span.end.saturating_sub(line_start).min(line_text.len()),
        )
        .max(start);
        let display_start = self.source_to_display[start];
        let display_end = self.source_to_display[end];
        display_start..display_end
    }
}

fn expand_line(line: &str, tab_width: usize) -> ExpandedLine {
    let tab_width = tab_width.clamp(MIN_TAB_WIDTH, MAX_TAB_WIDTH);
    let mut text = String::with_capacity(line.len());
    let mut source_to_display = vec![0usize; line.len() + 1];
    let mut display_to_source = Vec::with_capacity(line.len() + 1);
    display_to_source.push(0);
    let mut column = 0usize;

    for (byte_index, ch) in line.char_indices() {
        let src_start = byte_index;
        let src_end = byte_index + ch.len_utf8();
        let disp_start = text.len();
        source_to_display[src_start] = disp_start;
        if ch == '\t' {
            let spaces = tab_width - (column % tab_width);
            for k in 0..spaces {
                text.push(' ');
                let boundary = k + 1;
                let source = if boundary * 2 >= spaces {
                    src_end
                } else {
                    src_start
                };
                display_to_source.push(source);
            }
            let disp_end = text.len();
            for entry in &mut source_to_display[src_start + 1..=src_end] {
                *entry = disp_end;
            }
            column += spaces;
        } else {
            text.push(ch);
            let disp_end = text.len();
            for k in 1..=ch.len_utf8() {
                let source = if k == ch.len_utf8() {
                    src_end
                } else {
                    src_start
                };
                display_to_source.push(source);
            }
            for entry in &mut source_to_display[src_start + 1..=src_end] {
                *entry = disp_end;
            }
            column += 1;
        }
    }
    ExpandedLine {
        text,
        source_to_display,
        display_to_source,
    }
}

fn severity_priority(severity: DiagnosticSeverity) -> u8 {
    match severity {
        DiagnosticSeverity::Info => 0,
        DiagnosticSeverity::Warning => 1,
        DiagnosticSeverity::Error => 2,
    }
}

fn decimal_digits(mut value: usize) -> usize {
    if value == 0 {
        return 1;
    }
    let mut digits = 0;
    while value > 0 {
        digits += 1;
        value /= 10;
    }
    digits
}

/// Geometry of the gutter and source-text origin for a given measurement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GutterLayout {
    pub(crate) width: Pixels,
    pub(crate) fold_x: Pixels,
    pub(crate) fold_glyph_width: Pixels,
    pub(crate) marker_x: Pixels,
    pub(crate) number_right: Pixels,
    pub(crate) text_x: Pixels,
    pub(crate) digit_width: Pixels,
    pub(crate) glyph_width: Pixels,
}

pub(crate) fn compute_gutter_layout(
    theme: &EditorTheme,
    line_count: usize,
    font_size: Pixels,
    measurer: &dyn EditorTextMeasurer,
) -> GutterLayout {
    let digit_width = measurer.measure_width("0", font_size);
    let glyph_width = [
        theme.marker_glyph(DiagnosticSeverity::Error),
        theme.marker_glyph(DiagnosticSeverity::Warning),
        theme.marker_glyph(DiagnosticSeverity::Info),
    ]
    .into_iter()
    .map(|glyph| measurer.measure_width(glyph, font_size))
    .fold(
        Pixels::ZERO,
        |max, width| if width > max { width } else { max },
    );
    let fold_glyph_width = [FOLD_COLLAPSED_GLYPH, FOLD_EXPANDED_GLYPH]
        .into_iter()
        .map(|glyph| measurer.measure_width(glyph, font_size))
        .fold(
            Pixels::ZERO,
            |max, width| if width > max { width } else { max },
        );
    let digits = decimal_digits(line_count.max(1));
    let digits_width = digit_width * digits as f32;
    let fold_x = theme.gutter_padding_x;
    let marker_x = fold_x + fold_glyph_width + theme.gutter_glyph_gap;
    let width = theme.gutter_padding_x
        + fold_glyph_width
        + theme.gutter_glyph_gap
        + glyph_width
        + theme.gutter_glyph_gap
        + digits_width
        + theme.gutter_padding_x;
    GutterLayout {
        width,
        fold_x,
        fold_glyph_width,
        marker_x,
        number_right: width - theme.gutter_padding_x,
        text_x: width + theme.text_padding_left,
        digit_width,
        glyph_width,
    }
}

pub(crate) struct SemanticData {
    cst: Cst,
    diagnostics: Vec<Diagnostic>,
    diagnostic_line_ranges: Vec<(usize, usize)>,
    line_markers: Vec<Option<DiagnosticSeverity>>,
}

impl SemanticData {
    fn new(source: &str) -> Self {
        let cst = Parser::new().parse(source);
        let mut diagnostics = syntax_diagnostics(&cst);
        diagnostics.extend(validate_assembly(source).diagnostics);
        let line_count = cst.line_index().line_count();
        let line_index = cst.line_index();
        let mut diagnostic_line_ranges = Vec::with_capacity(diagnostics.len());
        let mut line_markers = vec![None; line_count];
        for diagnostic in &diagnostics {
            let start = diagnostic.span.start.min(source.len());
            let end = diagnostic.span.end.min(source.len()).max(start);
            let start_line = line_index.line_index_of_offset(start);
            let end_line = if diagnostic.span.is_empty() {
                start_line
            } else {
                line_index
                    .line_index_of_offset(end.saturating_sub(1))
                    .max(start_line)
            };
            diagnostic_line_ranges.push((start_line, end_line));
            let marked_end = end_line.min(line_count.saturating_sub(1));
            if let Some(slice) = line_markers.get_mut(start_line..=marked_end) {
                for slot in slice {
                    *slot = Some(match *slot {
                        Some(existing)
                            if severity_priority(existing)
                                >= severity_priority(diagnostic.severity) =>
                        {
                            existing
                        }
                        _ => diagnostic.severity,
                    });
                }
            }
        }
        Self {
            cst,
            diagnostics,
            diagnostic_line_ranges,
            line_markers,
        }
    }

    fn source(&self) -> &str {
        self.cst.source()
    }

    fn line_index(&self) -> &LineIndex {
        self.cst.line_index()
    }

    fn line_count(&self) -> usize {
        self.line_index().line_count()
    }

    fn line_bounds(&self, line: usize) -> Option<LineBounds> {
        let line_index = self.line_index();
        let number = line + 1;
        let content = line_index.line_content_span(number)?;
        let with_newline = line_index.line_span(number)?;
        Some(LineBounds {
            start: content.start,
            content_end: content.end,
            full_end: with_newline.end,
        })
    }

    fn line_text(&self, line: usize) -> Option<&str> {
        self.line_index().line_text(self.source(), line + 1)
    }

    fn line_of_offset(&self, offset: usize) -> usize {
        self.line_index()
            .line_index_of_offset(offset.min(self.source().len()))
    }

    fn expanded_line(&self, line: usize, tab_width: usize) -> Option<ExpandedLine> {
        self.line_text(line)
            .map(|text| expand_line(text, tab_width))
    }

    fn styled_spans_for_line(&self, line: usize, expanded: &ExpandedLine) -> Vec<StyledSpan> {
        let Some(bounds) = self.line_bounds(line) else {
            return Vec::new();
        };
        let Some(line_text) = self.source().get(bounds.start..bounds.content_end) else {
            return Vec::new();
        };
        let source = self.source();
        let tokens = self.cst.tokens();
        let mut index = tokens.partition_point(|token| token.span.end <= bounds.start);
        let mut spans = Vec::new();
        while let Some(token) = tokens.get(index) {
            if token.span.start >= bounds.content_end {
                break;
            }
            if let Some(kind) = classify_token(token.kind, token.text(source)) {
                let range = expanded.display_range(line_text, bounds.start, token.span);
                if !range.is_empty() {
                    spans.push(StyledSpan {
                        line,
                        range,
                        source_range: token.span,
                        kind,
                    });
                }
            }
            index += 1;
        }
        spans
    }

    fn diagnostics_for_line(&self, line: usize) -> Vec<&Diagnostic> {
        self.diagnostics
            .iter()
            .zip(self.diagnostic_line_ranges.iter())
            .filter_map(|(diagnostic, &(start, end))| {
                (line >= start && line <= end).then_some(diagnostic)
            })
            .collect()
    }

    fn visible_diagnostics(&self, visible: &Range<usize>) -> Vec<&Diagnostic> {
        if visible.is_empty() {
            return Vec::new();
        }
        self.diagnostics
            .iter()
            .zip(self.diagnostic_line_ranges.iter())
            .filter_map(|(diagnostic, &(start, end))| {
                (start < visible.end && end >= visible.start).then_some(diagnostic)
            })
            .collect()
    }

    fn line_marker(&self, line: usize) -> Option<DiagnosticSeverity> {
        self.line_markers.get(line).copied().flatten()
    }
}

/// Cloneable pure view/state core captured by the GPUI paint closure.
#[derive(Clone)]
pub(crate) struct EditorStateCore {
    pub(crate) semantics: Rc<SemanticData>,
    pub(crate) selection_set: SelectionSet,
    pub(crate) theme: Rc<EditorTheme>,
    pub(crate) tab_width: usize,
    pub(crate) scroll_top: Pixels,
    pub(crate) viewport_size: Size<Pixels>,
    pub(crate) scale_factor: f32,
    pub(crate) folding: FoldingModel,
    pub(crate) bracket_spans: Vec<SourceSpan>,
}

impl EditorStateCore {
    pub(crate) fn source(&self) -> &str {
        self.semantics.source()
    }

    pub(crate) fn line_count(&self) -> usize {
        self.semantics.line_count()
    }

    pub(crate) fn line_height(&self) -> Pixels {
        self.theme.line_height()
    }

    pub(crate) fn visible_row_count(&self) -> usize {
        self.folding.visible_row_count().max(1)
    }

    pub(crate) fn max_scroll_top_for(&self, viewport_height: Pixels) -> Pixels {
        let content_height = self.line_height() * self.visible_row_count() as f32;
        (content_height - viewport_height).max(Pixels::ZERO)
    }

    pub(crate) fn clamped_scroll_top(&self, viewport: EditorViewportGeometry) -> Pixels {
        viewport
            .scroll_top
            .clamp(Pixels::ZERO, self.max_scroll_top_for(viewport.height))
    }

    pub(crate) fn visible_row_range(&self, viewport: EditorViewportGeometry) -> Range<usize> {
        let count = self.folding.visible_lines().len();
        let line_height = self.line_height();
        if viewport.height <= Pixels::ZERO || line_height <= Pixels::ZERO || count == 0 {
            return 0..0;
        }
        let scroll = self.clamped_scroll_top(viewport);
        let lh = line_height.as_f32();
        let first = ((scroll.as_f32() / lh).floor() as usize).min(count);
        let end = (((scroll.as_f32() + viewport.height.as_f32()) / lh).ceil() as usize)
            .clamp(first, count);
        first..end
    }

    /// Display row for a source line. Hidden lines map to the row of the
    /// folded header hiding them, then clamp to the last visible row.
    pub(crate) fn display_row_for_line(&self, line: usize) -> usize {
        if let Some(row) = self.folding.row_for_line(line) {
            return row;
        }
        let folded = self
            .folding
            .folded_indices()
            .into_iter()
            .filter_map(|index| {
                let range = self.folding.ranges().get(index)?;
                range.hides_line(line).then_some(range)
            })
            .min_by_key(|range| range.end_line.saturating_sub(range.start_line));
        if let Some(range) = folded
            && let Some(row) = self.folding.row_for_line(range.start_line)
        {
            return row;
        }
        let visible = self.folding.visible_lines();
        match visible.last() {
            Some(last) if line >= last.line => visible.len().saturating_sub(1),
            _ => 0,
        }
    }

    pub(crate) fn visible_rows(&self) -> Vec<FoldVisibleLine> {
        self.folding.visible_lines()
    }

    pub(crate) fn visible_lines(&self, viewport: EditorViewportGeometry) -> Vec<VisibleLine> {
        let rows = self.visible_rows();
        let window = self.visible_row_range(viewport);
        let mut lines = Vec::with_capacity(window.len());
        for row in window {
            let Some(fold_row) = rows.get(row) else {
                continue;
            };
            let line = fold_row.line;
            let Some(expanded) = self.semantics.expanded_line(line, self.tab_width) else {
                continue;
            };
            let spans = self.semantics.styled_spans_for_line(line, &expanded);
            lines.push(VisibleLine {
                line,
                display_text: expanded.text,
                spans,
            });
        }
        lines
    }

    pub(crate) fn visible_source_range(&self, viewport: EditorViewportGeometry) -> Range<usize> {
        let rows = self.visible_rows();
        let window = self.visible_row_range(viewport);
        let mut iter = window.filter_map(|row| rows.get(row)).map(|row| row.line);
        let Some(first) = iter.next() else {
            return 0..0;
        };
        let mut end = first + 1;
        for line in iter {
            end = end.max(line + 1);
        }
        first..end
    }

    pub(crate) fn line_bounds(&self, line: usize) -> Option<LineBounds> {
        self.semantics.line_bounds(line)
    }

    pub(crate) fn line_text(&self, line: usize) -> Option<&str> {
        self.semantics.line_text(line)
    }

    pub(crate) fn expanded_line(&self, line: usize) -> Option<ExpandedLine> {
        self.semantics.expanded_line(line, self.tab_width)
    }

    pub(crate) fn styled_spans_for_line(
        &self,
        line: usize,
        expanded: &ExpandedLine,
    ) -> Vec<StyledSpan> {
        self.semantics.styled_spans_for_line(line, expanded)
    }

    pub(crate) fn line_marker(&self, line: usize) -> Option<DiagnosticSeverity> {
        self.semantics.line_marker(line)
    }

    pub(crate) fn line_of_offset(&self, offset: usize) -> usize {
        self.semantics.line_of_offset(offset)
    }

    pub(crate) fn line_y(&self, line: usize, viewport: EditorViewportGeometry) -> Pixels {
        let scroll = self.clamped_scroll_top(viewport);
        let row = self.display_row_for_line(line);
        self.line_height() * row as f32 - scroll
    }

    /// Fold indicator for a source line: `(folded, range_index)` when a range
    /// starts on this line.
    pub(crate) fn fold_indicator_for_line(&self, line: usize) -> Option<(bool, usize)> {
        let index = self
            .folding
            .ranges()
            .iter()
            .position(|range| range.start_line == line)?;
        Some((self.folding.is_folded(index), index))
    }

    /// Source line whose gutter fold indicator contains `point`, if any.
    pub(crate) fn fold_toggle_line_at(
        &self,
        point: Point<Pixels>,
        viewport: EditorViewportGeometry,
        measurer: &dyn EditorTextMeasurer,
    ) -> Option<usize> {
        if point.y < Pixels::ZERO || point.y >= viewport.height {
            return None;
        }
        let rows = self.visible_rows();
        if rows.is_empty() {
            return None;
        }
        let scroll = self.clamped_scroll_top(viewport);
        let content_y = point.y + scroll;
        let line_height = self.line_height();
        if line_height <= Pixels::ZERO {
            return None;
        }
        let row = ((content_y.as_f32() / line_height.as_f32()).floor() as usize)
            .min(rows.len().saturating_sub(1));
        let line = rows[row].line;
        self.fold_indicator_for_line(line)?;
        let font_size = self.theme.font_size();
        let gutter = compute_gutter_layout(&self.theme, self.line_count(), font_size, measurer);
        let hit_right = gutter.fold_x + gutter.fold_glyph_width + self.theme.gutter_glyph_gap;
        (point.x >= gutter.fold_x && point.x <= hit_right).then_some(line)
    }

    pub(crate) fn bracket_spans_for_line(
        &self,
        line: usize,
        expanded: &ExpandedLine,
    ) -> Vec<Range<usize>> {
        if self.bracket_spans.is_empty() {
            return Vec::new();
        }
        let Some(bounds) = self.semantics.line_bounds(line) else {
            return Vec::new();
        };
        let Some(line_text) = self.semantics.line_text(line) else {
            return Vec::new();
        };
        let mut ranges = Vec::new();
        for span in &self.bracket_spans {
            if span.end <= bounds.start || span.start >= bounds.content_end {
                continue;
            }
            let start = span.start.max(bounds.start).min(bounds.content_end);
            let end = span.end.min(bounds.content_end).max(start);
            if start >= end {
                continue;
            }
            let display =
                expanded.display_range(line_text, bounds.start, SourceSpan::new(start, end));
            if !display.is_empty() {
                ranges.push(display);
            }
        }
        ranges
    }

    pub(crate) fn hit_test_line(
        &self,
        point: Point<Pixels>,
        viewport: EditorViewportGeometry,
        measurer: &dyn EditorTextMeasurer,
    ) -> (usize, usize) {
        let rows = self.visible_rows();
        let line_height = self.line_height();
        let scroll = self.clamped_scroll_top(viewport);
        let content_y = point.y + scroll;
        let row = if content_y <= Pixels::ZERO || line_height <= Pixels::ZERO {
            0
        } else {
            ((content_y.as_f32() / line_height.as_f32()).floor() as usize)
                .min(rows.len().saturating_sub(1))
        };
        let line = rows.get(row).map_or(0, |fold_row| fold_row.line);
        let Some(bounds) = self.semantics.line_bounds(line) else {
            return (line, 0);
        };
        let line_text = self.semantics.line_text(line).unwrap_or("");
        let expanded = expand_line(line_text, self.tab_width);
        let font_size = self.theme.font_size();
        let gutter = compute_gutter_layout(&self.theme, self.line_count(), font_size, measurer);
        let text_x = (point.x - gutter.text_x).max(Pixels::ZERO);
        let display_offset = measurer.display_offset_for_x(&expanded.text, text_x, font_size);
        let source_relative = expanded
            .source_offset_for_display(display_offset)
            .min(line_text.len());
        let source_relative = floor_char_boundary(line_text, source_relative);
        (line, bounds.start + source_relative)
    }

    pub(crate) fn x_for_offset(
        &self,
        line: usize,
        offset: usize,
        _viewport: EditorViewportGeometry,
        measurer: &dyn EditorTextMeasurer,
    ) -> Option<Pixels> {
        let bounds = self.semantics.line_bounds(line)?;
        let line_text = self.semantics.line_text(line)?;
        let expanded = expand_line(line_text, self.tab_width);
        let clamped = offset.clamp(bounds.start, bounds.content_end);
        let display_offset = expanded.display_offset_for_source(line_text, bounds.start, clamped);
        let font_size = self.theme.font_size();
        let gutter = compute_gutter_layout(&self.theme, self.line_count(), font_size, measurer);
        let x = measurer.x_for_display_offset(&expanded.text, display_offset, font_size);
        Some(gutter.text_x + x)
    }

    pub(crate) fn selection_spans_for_line(
        &self,
        line: usize,
        expanded: &ExpandedLine,
    ) -> Vec<SelectionDisplayRange> {
        let Some(bounds) = self.semantics.line_bounds(line) else {
            return Vec::new();
        };
        let Some(line_text) = self.semantics.line_text(line) else {
            return Vec::new();
        };
        let mut ranges = Vec::new();
        for selection in self.selection_set.iter() {
            if selection.is_caret() {
                continue;
            }
            let span = selection.span();
            if span.end <= bounds.start || span.start >= bounds.full_end {
                continue;
            }
            let clipped_start = span.start.max(bounds.start);
            let clipped_end = span.end.min(bounds.content_end);
            let includes_newline =
                span.end > bounds.content_end && bounds.full_end > bounds.content_end;
            let display = if clipped_start < clipped_end {
                expanded.display_range(
                    line_text,
                    bounds.start,
                    SourceSpan::new(clipped_start, clipped_end),
                )
            } else if includes_newline || span.start <= bounds.content_end {
                let position = expanded.display_offset_for_source(
                    line_text,
                    bounds.start,
                    clipped_start.min(bounds.content_end),
                );
                position..position
            } else {
                continue;
            };
            ranges.push(SelectionDisplayRange {
                start: display.start,
                end: display.end,
                includes_newline,
            });
        }
        ranges
    }

    pub(crate) fn diagnostic_spans_for_line(
        &self,
        line: usize,
        expanded: &ExpandedLine,
    ) -> Vec<DiagnosticDisplayRange> {
        let Some(bounds) = self.semantics.line_bounds(line) else {
            return Vec::new();
        };
        let line_text = self.semantics.line_text(line).unwrap_or("");
        let mut ranges = Vec::new();
        for diagnostic in self.semantics.diagnostics_for_line(line) {
            if diagnostic.span.is_empty() {
                if self.semantics.line_of_offset(diagnostic.span.start) != line {
                    continue;
                }
                let position = expanded.display_offset_for_source(
                    line_text,
                    bounds.start,
                    diagnostic.span.start,
                );
                ranges.push(DiagnosticDisplayRange {
                    severity: diagnostic.severity,
                    start: position,
                    end: position,
                });
                continue;
            }
            let start = diagnostic.span.start.max(bounds.start);
            let end = diagnostic.span.end.min(bounds.content_end);
            if start < end {
                let display =
                    expanded.display_range(line_text, bounds.start, SourceSpan::new(start, end));
                ranges.push(DiagnosticDisplayRange {
                    severity: diagnostic.severity,
                    start: display.start,
                    end: display.end,
                });
            } else if diagnostic.span.start <= bounds.start
                && diagnostic.span.end >= bounds.content_end
            {
                ranges.push(DiagnosticDisplayRange {
                    severity: diagnostic.severity,
                    start: 0,
                    end: 0,
                });
            }
        }
        ranges
    }
}

/// Rebuild folding ranges for new source while preserving folds for ranges
/// that still match (gene index/name, or identical comment-block bounds).
fn rebuilt_folding(previous: &FoldingModel, source: &str) -> FoldingModel {
    let mut next = FoldingModel::from_source(source);
    let folded: Vec<_> = previous
        .folded_indices()
        .into_iter()
        .filter_map(|index| previous.ranges().get(index))
        .collect();
    for old_range in folded {
        let matched = next.ranges().iter().find(|range| {
            if range.kind != old_range.kind || range.name != old_range.name {
                return false;
            }
            match range.kind {
                FoldKind::Gene => range.id.gene_index == old_range.id.gene_index,
                FoldKind::CommentBlock => {
                    range.start_line == old_range.start_line && range.end_line == old_range.end_line
                }
            }
        });
        if let Some(range) = matched {
            next.fold_at_line(range.start_line);
        }
    }
    next
}

fn unfold_lines_hiding(folding: &mut FoldingModel, line: usize) -> bool {
    let mut changed = false;
    for _ in 0..=folding.folded_count() {
        if !folding.is_line_hidden(line) {
            break;
        }
        let before = folding.folded_count();
        if !folding.unfold_at_line(line) || folding.folded_count() == before {
            break;
        }
        changed = true;
    }
    changed
}

/// Headless view model for the virtualized genome editor viewport.
///
/// The model owns the editor-core [`EditorDocument`] and a parsed snapshot
/// ([`Cst`] + diagnostics), but computes display expansion, highlighting,
/// selection/diagnostic geometry and tab expansion lazily for visible lines
/// only.
#[derive(Clone)]
pub struct EditorViewModel {
    document: EditorDocument,
    state: EditorStateCore,
}

impl Default for EditorViewModel {
    fn default() -> Self {
        Self::from_source("")
    }
}

impl EditorViewModel {
    pub(crate) fn core_state(&self) -> EditorStateCore {
        let mut state = self.state.clone();
        state.bracket_spans =
            bracket_highlight_for_offset(state.source(), state.selection_set.primary().head());
        state
    }

    /// Create a model over an editor document.
    pub fn new(document: EditorDocument) -> Self {
        let semantics = Rc::new(SemanticData::new(document.source()));
        let selection_set = SelectionSet::new(document.selection());
        let folding = FoldingModel::from_source(document.source());
        Self {
            document,
            state: EditorStateCore {
                semantics,
                selection_set,
                theme: Rc::new(EditorTheme::default()),
                tab_width: DEFAULT_TAB_WIDTH,
                scroll_top: Pixels::ZERO,
                viewport_size: Size::default(),
                scale_factor: 1.0,
                folding,
                bracket_spans: Vec::new(),
            },
        }
    }

    /// Create a model from assembly source.
    pub fn from_source(source: impl Into<String>) -> Self {
        Self::new(EditorDocument::new(source))
    }

    /// Attached editor-core document.
    pub fn document(&self) -> &EditorDocument {
        &self.document
    }

    /// Replace the document and rebuild syntax/diagnostics semantics.
    pub fn set_document(&mut self, document: EditorDocument) {
        let semantics = Rc::new(SemanticData::new(document.source()));
        let folding = rebuilt_folding(&self.state.folding, document.source());
        self.document = document;
        self.state.semantics = semantics;
        self.state.selection_set = SelectionSet::new(self.document.selection());
        self.state.folding = folding;
        self.state.scroll_top = Pixels::ZERO;
    }

    /// Replace the document from assembly source.
    pub fn set_source(&mut self, source: impl Into<String>) {
        self.set_document(EditorDocument::new(source));
    }

    /// Replace the document while keeping the current vertical scroll offset.
    pub fn set_document_keep_scroll(&mut self, document: EditorDocument) {
        let scroll = self.state.scroll_top;
        self.set_document(document);
        self.state.scroll_top = scroll;
    }

    /// Rebuild cached syntax/diagnostics when the source changed and sync the
    /// primary selection from the attached document.
    fn refresh_after_edit(&mut self) {
        if self.state.semantics.source() != self.document.source() {
            self.state.semantics = Rc::new(SemanticData::new(self.document.source()));
            self.state.folding = rebuilt_folding(&self.state.folding, self.document.source());
        }
        self.state
            .selection_set
            .set_primary(self.document.selection());
        let max_scroll = self
            .state
            .max_scroll_top_for(self.state.viewport_size.height);
        self.state.scroll_top = self.state.scroll_top.clamp(Pixels::ZERO, max_scroll);
    }

    /// Mutate the attached document through editor-core APIs and refresh cached
    /// syntax/diagnostics and selection.
    pub fn edit_document<R>(&mut self, edit: impl FnOnce(&mut EditorDocument) -> R) -> R {
        let result = edit(&mut self.document);
        self.refresh_after_edit();
        result
    }

    /// Replace a source span with `text` as one undo transaction.
    pub fn replace_range(&mut self, span: SourceSpan, text: &str) -> bool {
        self.edit_document(|document| document.replace(span, text).unwrap_or(false))
    }

    /// Insert text at the primary selection.
    pub fn insert_text(&mut self, text: &str) -> bool {
        self.edit_document(|document| document.insert_text(text))
    }

    /// Insert one character at the primary selection.
    pub fn insert_char(&mut self, ch: char) -> bool {
        self.edit_document(|document| document.insert_char(ch))
    }

    /// Delete one grapheme before the caret or the current selection.
    pub fn backspace(&mut self) -> bool {
        self.edit_document(|document| document.backspace())
    }

    /// Delete one grapheme after the caret or the current selection.
    pub fn delete_forward(&mut self) -> bool {
        self.edit_document(|document| document.delete_forward())
    }

    /// Insert a newline with auto-indent.
    pub fn insert_newline(&mut self) -> bool {
        self.edit_document(|document| document.insert_newline())
    }

    /// Insert indentation at the caret or indent selected lines.
    pub fn indent(&mut self) -> bool {
        self.edit_document(|document| document.indent())
    }

    /// Remove one indentation level from the current/selected lines.
    pub fn dedent(&mut self) -> bool {
        self.edit_document(|document| document.dedent())
    }

    /// Paste text at the primary selection as one undo transaction.
    pub fn paste(&mut self, text: &str) -> bool {
        self.edit_document(|document| document.paste(text))
    }

    /// Cut the selected text.
    pub fn cut(&mut self) -> Option<String> {
        self.edit_document(|document| document.cut())
    }

    /// Undo the latest transaction.
    pub fn undo(&mut self) -> bool {
        self.edit_document(|document| document.undo())
    }

    /// Redo the latest undone transaction.
    pub fn redo(&mut self) -> bool {
        self.edit_document(|document| document.redo())
    }

    /// Apply core text edits (in original source coordinates) as one undo
    /// transaction and set `selection`. Returns false when nothing changed or
    /// an edit failed (the document is left untouched).
    pub fn apply_text_edits(&mut self, edits: &[TextEdit], selection: Selection) -> bool {
        let original = self.document.source().to_string();
        let mut candidate = self.document.clone();
        candidate
            .buffer_mut()
            .begin_transaction(TransactionKind::Other);
        for edit in edits.iter().rev() {
            if candidate
                .buffer_mut()
                .replace(edit.range, &edit.replacement)
                .is_err()
            {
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
        self.document = candidate;
        self.refresh_after_edit();
        true
    }

    /// Normalized source text.
    pub fn source(&self) -> &str {
        self.state.source()
    }

    /// Parsed CST used for highlighting and diagnostics.
    pub fn cst(&self) -> &Cst {
        &self.state.semantics.cst
    }

    /// Structured diagnostics from the editor language service.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.state.semantics.diagnostics
    }

    /// Current theme.
    pub fn theme(&self) -> &EditorTheme {
        &self.state.theme
    }

    /// Replace the theme (invalidates cached token styles naturally).
    pub fn set_theme(&mut self, theme: EditorTheme) {
        self.state.theme = Rc::new(theme);
        let viewport = self.geometry();
        let max_scroll = self.state.max_scroll_top_for(viewport.height);
        self.state.scroll_top = self.state.scroll_top.clamp(Pixels::ZERO, max_scroll);
    }

    /// Configured tab expansion width in columns.
    pub fn tab_width(&self) -> usize {
        self.state.tab_width
    }

    /// Set tab expansion width (clamped to `MIN_TAB_WIDTH..=MAX_TAB_WIDTH`).
    pub fn set_tab_width(&mut self, width: usize) {
        self.state.tab_width = width.clamp(MIN_TAB_WIDTH, MAX_TAB_WIDTH);
    }

    /// Effective font size in logical pixels.
    pub fn font_size(&self) -> Pixels {
        self.state.theme.font_size()
    }

    /// Effective row height in logical pixels.
    pub fn line_height(&self) -> Pixels {
        self.state.line_height()
    }

    /// Number of lines (at least one).
    pub fn line_count(&self) -> usize {
        self.state.line_count()
    }

    /// Current folding model (ranges + folded state).
    pub fn folding(&self) -> &FoldingModel {
        &self.state.folding
    }

    /// Replace the folding model and clamp the scroll offset.
    pub fn set_folding(&mut self, folding: FoldingModel) {
        self.state.folding = folding;
        let max_scroll = self
            .state
            .max_scroll_top_for(self.state.viewport_size.height);
        self.state.scroll_top = self.state.scroll_top.clamp(Pixels::ZERO, max_scroll);
    }

    /// Mutable folding model. Callers must clamp scroll via
    /// [`Self::set_folding`] or mirror the model afterwards.
    pub fn folding_mut(&mut self) -> &mut FoldingModel {
        &mut self.state.folding
    }

    /// Fold every foldable range.
    pub fn fold_all(&mut self) -> bool {
        let before = self.state.folding.folded_count();
        self.state.folding.fold_all();
        self.clamp_scroll_after_folding();
        self.state.folding.folded_count() != before
    }

    /// Unfold every range.
    pub fn unfold_all(&mut self) -> bool {
        let before = self.state.folding.folded_count();
        self.state.folding.unfold_all();
        self.clamp_scroll_after_folding();
        self.state.folding.folded_count() != before
    }

    /// Toggle the fold range at a source line.
    pub fn toggle_fold_at_line(&mut self, line: usize) -> bool {
        let changed = self.state.folding.toggle_at_line(line);
        if changed {
            self.clamp_scroll_after_folding();
        }
        changed
    }

    /// Toggle the fold range at a source byte offset.
    pub fn toggle_fold_at_offset(&mut self, offset: usize) -> bool {
        let changed = self.state.folding.toggle_at_offset(offset);
        if changed {
            self.clamp_scroll_after_folding();
        }
        changed
    }

    fn clamp_scroll_after_folding(&mut self) {
        let max_scroll = self
            .state
            .max_scroll_top_for(self.state.viewport_size.height);
        self.state.scroll_top = self.state.scroll_top.clamp(Pixels::ZERO, max_scroll);
    }

    /// Current folded display rows (source line, placeholder, hidden count).
    pub fn visible_display_rows(&self, viewport: EditorViewportGeometry) -> Vec<FoldVisibleLine> {
        let rows = self.state.visible_rows();
        let window = self.state.visible_row_range(viewport);
        window.filter_map(|row| rows.get(row).cloned()).collect()
    }

    /// Source line whose gutter fold indicator contains `point`, if any.
    pub fn fold_toggle_line_at(
        &self,
        point: Point<Pixels>,
        viewport: EditorViewportGeometry,
        measurer: &dyn EditorTextMeasurer,
    ) -> Option<usize> {
        self.state.fold_toggle_line_at(point, viewport, measurer)
    }

    /// Highlight spans of the bracket pair at the primary caret.
    pub fn bracket_highlight_spans(&self) -> Vec<SourceSpan> {
        bracket_highlight_for_offset(self.source(), self.selection().head())
    }

    /// Viewport size tracked by the model (updated by the widget during layout).
    pub fn viewport_size(&self) -> Size<Pixels> {
        self.state.viewport_size
    }

    /// Update viewport size and clamp the scroll offset.
    pub fn set_viewport_size(&mut self, new_size: Size<Pixels>) {
        self.state.viewport_size = Size::new(
            new_size.width.max(Pixels::ZERO),
            new_size.height.max(Pixels::ZERO),
        );
        let max_scroll = self
            .state
            .max_scroll_top_for(self.state.viewport_size.height);
        self.state.scroll_top = self.state.scroll_top.clamp(Pixels::ZERO, max_scroll);
    }

    /// Device pixel ratio tracked from the window.
    pub fn scale_factor(&self) -> f32 {
        self.state.scale_factor
    }

    /// Update the device pixel ratio (non-positive values fall back to 1.0).
    pub fn set_scale_factor(&mut self, scale_factor: f32) {
        self.state.scale_factor = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
    }

    /// Current geometry snapshot.
    pub fn geometry(&self) -> EditorViewportGeometry {
        EditorViewportGeometry {
            width: self.state.viewport_size.width,
            height: self.state.viewport_size.height,
            scroll_top: self.state.scroll_top,
            scale_factor: self.state.scale_factor,
        }
    }

    /// Current vertical scroll offset.
    pub fn scroll_top(&self) -> Pixels {
        self.state.scroll_top
    }

    /// Maximum scroll offset for the tracked viewport height.
    pub fn max_scroll_top(&self) -> Pixels {
        self.state
            .max_scroll_top_for(self.state.viewport_size.height)
    }

    /// Set vertical scroll offset (clamped to valid range).
    pub fn set_scroll_top(&mut self, scroll_top: Pixels) {
        let max_scroll = self
            .state
            .max_scroll_top_for(self.state.viewport_size.height);
        self.state.scroll_top = scroll_top.clamp(Pixels::ZERO, max_scroll);
    }

    /// Scroll by a pixel delta (positive scrolls down).
    pub fn scroll_by(&mut self, delta: Pixels) {
        self.set_scroll_top(self.state.scroll_top + delta);
    }

    /// Scroll so that `line` is at the top of the viewport. A hidden line is
    /// unfolded first so navigation never lands inside a collapsed block.
    pub fn scroll_to_line(&mut self, line: usize) {
        let max_line = self.line_count().saturating_sub(1);
        let line = line.min(max_line);
        if unfold_lines_hiding(&mut self.state.folding, line) {
            self.clamp_scroll_after_folding();
        }
        let row = self.state.display_row_for_line(line);
        let target = self.line_height() * row as f32;
        self.set_scroll_top(target);
    }

    /// Ensure `line` is fully visible, clamping scroll minimal distance.
    /// Hidden lines are unfolded so the cursor/transition target stays visible.
    pub fn ensure_line_visible(&mut self, line: usize) {
        let max_line = self.line_count().saturating_sub(1);
        let line = line.min(max_line);
        if unfold_lines_hiding(&mut self.state.folding, line) {
            self.clamp_scroll_after_folding();
        }
        let height = self.state.viewport_size.height;
        if height <= Pixels::ZERO {
            return;
        }
        let row = self.state.display_row_for_line(line);
        let line_height = self.line_height();
        let top = line_height * row as f32;
        let bottom = top + line_height;
        let scroll = self.state.scroll_top;
        if top < scroll {
            self.set_scroll_top(top);
        } else if bottom > scroll + height {
            self.set_scroll_top(bottom - height);
        }
    }

    /// Ensure the line containing `offset` is fully visible.
    pub fn scroll_into_view(&mut self, offset: usize) {
        let line = self.state.line_of_offset(offset);
        self.ensure_line_visible(line);
    }

    /// Scroll the diagnostic at `index` into view; returns false if out of range.
    pub fn scroll_to_diagnostic(&mut self, index: usize) -> bool {
        let Some(diagnostic) = self.state.semantics.diagnostics.get(index) else {
            return false;
        };
        let line = self.state.line_of_offset(diagnostic.span.start);
        self.ensure_line_visible(line);
        true
    }

    /// Current selection set (primary plus optional secondary ranges).
    pub fn selection_set(&self) -> &SelectionSet {
        &self.state.selection_set
    }

    /// Primary selection.
    pub fn selection(&self) -> Selection {
        self.state.selection_set.primary()
    }

    /// Replace the selection set and sync its primary selection to the document.
    pub fn set_selection_set(&mut self, selection_set: SelectionSet) {
        self.document.set_selection(selection_set.primary());
        self.state.selection_set = selection_set;
    }

    /// Replace the primary selection.
    pub fn set_selection(&mut self, selection: Selection) {
        self.document.set_selection(selection);
        self.state.selection_set.set_primary(selection);
    }

    /// Collapse/place the primary caret at `offset` (grapheme-snapped).
    pub fn click_at(&mut self, offset: usize) -> Selection {
        let selection = self.document.buffer_mut().click(offset);
        self.state.selection_set.set_primary(selection);
        selection
    }

    /// Shift-click: extend the primary selection to `offset`.
    pub fn click_extend_at(&mut self, offset: usize) -> Selection {
        let selection = self.document.buffer_mut().click_extend(offset);
        self.state.selection_set.set_primary(selection);
        selection
    }

    /// Double-click: select the word around `offset`.
    pub fn double_click_at(&mut self, offset: usize) -> Selection {
        let selection = self.document.buffer_mut().double_click(offset);
        self.state.selection_set.set_primary(selection);
        selection
    }

    /// Triple-click: select the line around `offset` including its newline.
    pub fn triple_click_at(&mut self, offset: usize) -> Selection {
        let selection = self.document.buffer_mut().triple_click(offset);
        self.state.selection_set.set_primary(selection);
        selection
    }

    /// Drag-select from `anchor` to `head`.
    pub fn drag_selection(&mut self, anchor: usize, head: usize) -> Selection {
        let selection = self.document.buffer_mut().drag(anchor, head);
        self.state.selection_set.set_primary(selection);
        selection
    }

    /// Select all document text.
    pub fn select_all(&mut self) -> Selection {
        let selection = self.document.buffer_mut().select_all();
        self.state.selection_set.set_primary(selection);
        selection
    }

    /// Move the primary caret/selection using editor-core semantics.
    pub fn move_cursor(
        &mut self,
        motion: CursorMotion,
        extend: bool,
        page_lines: usize,
    ) -> Selection {
        let selection = {
            let buffer = self.document.buffer_mut();
            match motion {
                CursorMotion::Left => buffer.move_left(extend),
                CursorMotion::Right => buffer.move_right(extend),
                CursorMotion::WordLeft => buffer.move_word_left(extend),
                CursorMotion::WordRight => buffer.move_word_right(extend),
                CursorMotion::LineStart => buffer.move_line_start(extend),
                CursorMotion::LineEnd => buffer.move_line_end(extend),
                CursorMotion::DocumentStart => buffer.move_document_start(extend),
                CursorMotion::DocumentEnd => buffer.move_document_end(extend),
                CursorMotion::Up => buffer.move_up(extend),
                CursorMotion::Down => buffer.move_down(extend),
                CursorMotion::PageUp => buffer.move_page_up(page_lines.max(1), extend),
                CursorMotion::PageDown => buffer.move_page_down(page_lines.max(1), extend),
            }
        };
        self.state.selection_set.set_primary(selection);
        selection
    }

    /// Width of the gutter in logical pixels using real shaped metrics.
    pub fn gutter_width(&self, measurer: &dyn EditorTextMeasurer) -> Pixels {
        compute_gutter_layout(
            &self.state.theme,
            self.line_count(),
            self.font_size(),
            measurer,
        )
        .width
    }

    /// X origin of source text inside the viewport.
    pub fn text_origin_x(&self, measurer: &dyn EditorTextMeasurer) -> Pixels {
        compute_gutter_layout(
            &self.state.theme,
            self.line_count(),
            self.font_size(),
            measurer,
        )
        .text_x
    }

    /// Visible zero-based line range for a viewport geometry.
    ///
    /// For a 4096-line document and a viewport showing ~20 rows this returns
    /// only ~20 entries; hidden lines are neither expanded nor shaped.
    pub fn visible_line_range(&self, viewport: EditorViewportGeometry) -> Range<usize> {
        self.state.visible_source_range(viewport)
    }

    /// Visible lines with expanded text and highlighted spans.
    pub fn visible_lines(&self, viewport: EditorViewportGeometry) -> Vec<VisibleLine> {
        self.state.visible_lines(viewport)
    }

    /// Flattened highlighted spans for visible lines only.
    pub fn visible_styled_spans(&self, viewport: EditorViewportGeometry) -> Vec<StyledSpan> {
        self.state
            .visible_lines(viewport)
            .into_iter()
            .flat_map(|line| line.spans)
            .collect()
    }

    /// Diagnostics intersecting the visible line range, in deterministic order.
    pub fn visible_diagnostics(&self, viewport: EditorViewportGeometry) -> Vec<&Diagnostic> {
        let range = self.visible_line_range(viewport);
        self.state.semantics.visible_diagnostics(&range)
    }

    /// Non-color gutter markers for visible lines with diagnostics.
    pub fn gutter_markers(&self, viewport: EditorViewportGeometry) -> Vec<GutterMarker> {
        let mut markers = Vec::new();
        for row in self.visible_display_rows(viewport) {
            let line = row.line;
            if let Some(severity) = self.state.line_marker(line) {
                markers.push(GutterMarker {
                    line,
                    severity,
                    glyph: self.state.theme.marker_glyph(severity),
                    quick_fix: severity == DiagnosticSeverity::Info,
                });
            }
        }
        markers
    }

    /// Map a viewport-local mouse point to a source location.
    ///
    /// The point is relative to the viewport's top-left corner. Scroll offset,
    /// gutter, tab expansion and shaped text metrics are all accounted for.
    pub fn hit_test(
        &self,
        point: Point<Pixels>,
        viewport: EditorViewportGeometry,
        measurer: &dyn EditorTextMeasurer,
    ) -> EditorHit {
        let (line, byte_offset) = self.state.hit_test_line(point, viewport, measurer);
        let buffer = self.document.buffer();
        let byte_offset = floor_char_boundary(buffer.as_str(), byte_offset.min(buffer.len()));
        let position = buffer
            .offset_to_position(byte_offset)
            .unwrap_or(TextPosition {
                line,
                column: 0,
                column_utf16: 0,
            });
        let char_column = self.state.semantics.line_text(line).map_or(0, |line_text| {
            let bounds = self.state.semantics.line_bounds(line);
            let relative = bounds
                .map(|bounds| {
                    byte_offset
                        .saturating_sub(bounds.start)
                        .min(line_text.len())
                })
                .unwrap_or(0);
            line_text
                .get(..floor_char_boundary(line_text, relative))
                .map_or(0, |prefix| prefix.chars().count())
        });
        EditorHit {
            line,
            byte_offset,
            byte_column: position.column,
            char_column,
            utf16_column: position.column_utf16,
            position,
        }
    }

    /// Map a source byte offset back to viewport-local geometry.
    pub fn offset_to_point(
        &self,
        offset: usize,
        viewport: EditorViewportGeometry,
        measurer: &dyn EditorTextMeasurer,
    ) -> EditorPoint {
        let buffer = self.document.buffer();
        let byte_offset = floor_char_boundary(buffer.as_str(), offset.min(buffer.len()));
        let position = buffer.offset_to_position(byte_offset).unwrap_or_default();
        let line = position.line;
        let fallback_x = compute_gutter_layout(
            &self.state.theme,
            self.line_count(),
            self.font_size(),
            measurer,
        )
        .text_x;
        let x = self
            .state
            .x_for_offset(line, byte_offset, viewport, measurer)
            .unwrap_or(fallback_x);
        let y = self.state.line_y(line, viewport);
        let char_column = self.state.line_text(line).map_or(0, |line_text| {
            let relative = self
                .state
                .semantics
                .line_bounds(line)
                .map(|bounds| {
                    byte_offset
                        .saturating_sub(bounds.start)
                        .min(line_text.len())
                })
                .unwrap_or(0);
            line_text
                .get(..floor_char_boundary(line_text, relative))
                .map_or(0, |prefix| prefix.chars().count())
        });
        EditorPoint {
            line,
            byte_offset,
            byte_column: position.column,
            char_column,
            utf16_column: position.column_utf16,
            position,
            x,
            y,
        }
    }
}
