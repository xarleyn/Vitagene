//! Deterministic folding ranges and fold-state model.
//!
//! Folding ranges are derived from the CST: every `GENE ... END` block is a
//! mandatory fold range, and consecutive comment-only lines (`;` or `//`) form
//! optional comment-block ranges. A folded range keeps its header/first line
//! visible with a placeholder summary and hides the remaining lines through
//! its last line.
//!
//! Range IDs are stable for a given source: gene ranges carry the zero-based
//! gene index, name and span; comment blocks carry their line bounds and span.

use std::collections::BTreeSet;

use crate::document::EditorDocument;
use crate::syntax::{Cst, CstNodeKind, LineIndex, SourceSpan};

/// Ellipsis used in folded placeholders.
const PLACEHOLDER_ELLIPSIS: &str = "…";
/// Separator between placeholder counts and labels.
const PLACEHOLDER_SEPARATOR: &str = " · ";
/// English placeholder unit for hidden lines.
const PLACEHOLDER_LINES_UNIT: &str = "lines";
/// Placeholder label for folded genes.
const PLACEHOLDER_GENE_LABEL: &str = "GENE";
/// Placeholder label for folded comment blocks.
const PLACEHOLDER_COMMENT_LABEL: &str = "comment";
/// Name assigned to comment-block fold ranges.
const COMMENT_BLOCK_NAME: &str = "comment";
/// Minimum number of lines in a comment block before it becomes foldable.
const MIN_COMMENT_BLOCK_LINES: usize = 2;

/// Kind of a folding range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FoldKind {
    /// `GENE ... END` block.
    Gene,
    /// Consecutive comment-only lines.
    CommentBlock,
}

impl FoldKind {
    /// Stable machine-readable name.
    pub const fn as_str(self) -> &'static str {
        match self {
            FoldKind::Gene => "gene",
            FoldKind::CommentBlock => "comment_block",
        }
    }
}

/// Stable identifier of a folding range for a given source.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FoldId {
    /// Range kind.
    pub kind: FoldKind,
    /// Zero-based gene index for gene ranges.
    pub gene_index: Option<usize>,
    /// Gene name or `comment`.
    pub name: String,
    /// Zero-based first hidden/header line.
    pub start_line: usize,
    /// Zero-based inclusive last line of the range.
    pub end_line: usize,
    /// Source span covered by the range.
    pub span: SourceSpan,
}

/// One foldable range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoldRange {
    /// Stable range identifier.
    pub id: FoldId,
    /// Range kind.
    pub kind: FoldKind,
    /// Gene name or `comment`.
    pub name: String,
    /// Zero-based header/first line kept visible when folded.
    pub start_line: usize,
    /// Zero-based inclusive last line hidden when folded.
    pub end_line: usize,
    /// Source span covered by the range.
    pub span: SourceSpan,
    /// Number of lines hidden when the range is folded.
    pub hidden_lines: usize,
    /// Placeholder summary shown on `start_line` while folded.
    pub summary: String,
}

impl FoldRange {
    /// True when `line` lies inside the hidden portion (`start_line < line <=
    /// end_line`).
    pub const fn hides_line(&self, line: usize) -> bool {
        self.start_line < line && line <= self.end_line
    }

    /// True when `line` lies anywhere in this range.
    pub const fn contains_line(&self, line: usize) -> bool {
        self.start_line <= line && line <= self.end_line
    }
}

/// One visible line after folded ranges are collapsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoldVisibleLine {
    /// Zero-based source line index.
    pub line: usize,
    /// Placeholder summary when this line heads a folded range.
    pub placeholder: Option<String>,
    /// Index of the folded range starting on this line.
    pub folded_range: Option<usize>,
    /// Number of source lines hidden by that folded range.
    pub hidden_count: usize,
}

/// Folding ranges and fold state for one document snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FoldingModel {
    ranges: Vec<FoldRange>,
    folded: BTreeSet<usize>,
    line_count: usize,
    line_index: Option<LineIndex>,
}

impl FoldingModel {
    /// Build a folding model from assembly source.
    pub fn from_source(source: &str) -> Self {
        let line_index = LineIndex::new(source);
        let cst = crate::syntax::Parser::new().parse(source);
        Self::from_cst_with_index(&cst, line_index)
    }

    /// Build a folding model from a document.
    pub fn from_document(document: &EditorDocument) -> Self {
        Self::from_source(document.source())
    }

    /// Build a folding model from a CST.
    pub fn from_cst(cst: &Cst) -> Self {
        Self::from_cst_with_index(cst, cst.line_index().clone())
    }

    fn from_cst_with_index(cst: &Cst, line_index: LineIndex) -> Self {
        let source = cst.source();
        let mut ranges = Vec::new();
        for (gene_index, (gene_node, gene)) in cst.nodes_of_kind(CstNodeKind::Gene).enumerate() {
            let Some(end_node) = cst.children(gene_node).iter().copied().find_map(|child| {
                let node = cst.node(child)?;
                (node.kind == CstNodeKind::End).then_some(node)
            }) else {
                continue;
            };
            let start_line = line_index.line_index_of_offset(gene.span.start);
            let end_line = line_index.line_index_of_offset(end_node.span.start);
            if end_line <= start_line {
                continue;
            }
            let name = cst
                .children(gene_node)
                .iter()
                .copied()
                .find_map(|child| {
                    let node = cst.node(child)?;
                    (node.kind == CstNodeKind::GeneHeader).then_some(child)
                })
                .and_then(|header_index| cst.node_text(header_index))
                .and_then(|text| {
                    let mut words = text.split_whitespace();
                    let _keyword = words.next();
                    words.next().map(str::to_string)
                })
                .unwrap_or_else(|| "<unnamed>".to_string());
            let hidden_lines = end_line - start_line;
            let id = FoldId {
                kind: FoldKind::Gene,
                gene_index: Some(gene_index),
                name: name.clone(),
                start_line,
                end_line,
                span: gene.span,
            };
            let summary = gene_placeholder_summary(hidden_lines, &name);
            ranges.push(FoldRange {
                id,
                kind: FoldKind::Gene,
                name,
                start_line,
                end_line,
                span: gene.span,
                hidden_lines,
                summary,
            });
        }

        let total_lines = line_index.line_count();
        let mut line = 0usize;
        while line < total_lines {
            if is_comment_line(line_index.line_text(source, line + 1).unwrap_or("")) {
                let block_start = line;
                while line + 1 < total_lines
                    && is_comment_line(line_index.line_text(source, line + 2).unwrap_or(""))
                {
                    line += 1;
                }
                let block_end = line;
                if block_end + 1 - block_start >= MIN_COMMENT_BLOCK_LINES {
                    let start_byte = line_index
                        .line_content_span(block_start + 1)
                        .map_or(0, |span| span.start);
                    let end_byte = line_index
                        .line_content_span(block_end + 1)
                        .map_or(source.len(), |span| span.end);
                    let span = SourceSpan::new(start_byte, end_byte);
                    let hidden_lines = block_end - block_start;
                    let id = FoldId {
                        kind: FoldKind::CommentBlock,
                        gene_index: None,
                        name: COMMENT_BLOCK_NAME.to_string(),
                        start_line: block_start,
                        end_line: block_end,
                        span,
                    };
                    ranges.push(FoldRange {
                        id,
                        kind: FoldKind::CommentBlock,
                        name: COMMENT_BLOCK_NAME.to_string(),
                        start_line: block_start,
                        end_line: block_end,
                        span,
                        hidden_lines,
                        summary: comment_placeholder_summary(hidden_lines),
                    });
                }
            }
            line += 1;
        }

        ranges.sort_by(|left, right| {
            left.start_line
                .cmp(&right.start_line)
                .then_with(|| left.end_line.cmp(&right.end_line))
                .then_with(|| left.kind.cmp(&right.kind))
        });
        Self {
            ranges,
            folded: BTreeSet::new(),
            line_count: total_lines,
            line_index: Some(line_index),
        }
    }

    /// Build a model from explicit ranges and a line count.
    pub fn from_ranges(ranges: Vec<FoldRange>, line_count: usize) -> Self {
        Self {
            ranges,
            folded: BTreeSet::new(),
            line_count,
            line_index: None,
        }
    }

    /// Foldable ranges in deterministic source order.
    pub fn ranges(&self) -> &[FoldRange] {
        &self.ranges
    }

    /// Number of source lines in the model.
    pub const fn line_count(&self) -> usize {
        self.line_count
    }

    /// True when the range at `index` is folded.
    pub fn is_folded(&self, index: usize) -> bool {
        self.folded.contains(&index)
    }

    /// True when any range is folded.
    pub fn has_folded(&self) -> bool {
        !self.folded.is_empty()
    }

    /// Number of folded ranges.
    pub fn folded_count(&self) -> usize {
        self.folded.len()
    }

    /// Folded range indices in ascending order.
    pub fn folded_indices(&self) -> Vec<usize> {
        self.folded.iter().copied().collect()
    }

    /// True when a range with the given stable ID is folded.
    pub fn is_id_folded(&self, id: &FoldId) -> bool {
        self.ranges
            .iter()
            .position(|range| &range.id == id)
            .is_some_and(|index| self.folded.contains(&index))
    }

    /// Index of the innermost range containing `line`.
    pub fn range_index_at_line(&self, line: usize) -> Option<usize> {
        self.ranges
            .iter()
            .enumerate()
            .filter(|(_, range)| range.contains_line(line))
            .min_by(|(left_index, left), (right_index, right)| {
                left.end_line
                    .saturating_sub(left.start_line)
                    .cmp(&right.end_line.saturating_sub(right.start_line))
                    .then_with(|| left.start_line.cmp(&right.start_line))
                    .then_with(|| left_index.cmp(right_index))
            })
            .map(|(index, _)| index)
    }

    /// Innermost range containing `line`.
    pub fn range_at_line(&self, line: usize) -> Option<&FoldRange> {
        self.range_index_at_line(line)
            .and_then(|index| self.ranges.get(index))
    }

    /// Fold the innermost range containing `line`; returns true on change.
    pub fn fold_at_line(&mut self, line: usize) -> bool {
        let Some(index) = self.range_index_at_line(line) else {
            return false;
        };
        self.folded.insert(index)
    }

    /// Unfold the innermost range containing `line`; returns true on change.
    pub fn unfold_at_line(&mut self, line: usize) -> bool {
        let Some(index) = self.range_index_at_line(line) else {
            return false;
        };
        self.folded.remove(&index)
    }

    /// Toggle the innermost range containing `line`; returns true on change.
    pub fn toggle_at_line(&mut self, line: usize) -> bool {
        let Some(index) = self.range_index_at_line(line) else {
            return false;
        };
        if self.folded.remove(&index) {
            return true;
        }
        self.folded.insert(index)
    }

    /// Fold the innermost range containing byte `offset`.
    pub fn fold_at_offset(&mut self, offset: usize) -> bool {
        let Some(line_index) = &self.line_index else {
            return false;
        };
        let line = line_index.line_index_of_offset(offset);
        self.fold_at_line(line)
    }

    /// Unfold the innermost range containing byte `offset`.
    pub fn unfold_at_offset(&mut self, offset: usize) -> bool {
        let Some(line_index) = &self.line_index else {
            return false;
        };
        let line = line_index.line_index_of_offset(offset);
        self.unfold_at_line(line)
    }

    /// Toggle the innermost range containing byte `offset`.
    pub fn toggle_at_offset(&mut self, offset: usize) -> bool {
        let Some(line_index) = &self.line_index else {
            return false;
        };
        let line = line_index.line_index_of_offset(offset);
        self.toggle_at_line(line)
    }

    /// Fold every range.
    pub fn fold_all(&mut self) {
        for index in 0..self.ranges.len() {
            self.folded.insert(index);
        }
    }

    /// Unfold every range.
    pub fn unfold_all(&mut self) {
        self.folded.clear();
    }

    /// True when `line` is hidden by any folded range.
    pub fn is_line_hidden(&self, line: usize) -> bool {
        self.folded.iter().any(|&index| {
            self.ranges
                .get(index)
                .is_some_and(|range| range.hides_line(line))
        })
    }

    /// Fold range that starts on `line` and is currently folded.
    pub fn folded_range_starting_at(&self, line: usize) -> Option<usize> {
        self.folded.iter().copied().find(|&index| {
            self.ranges
                .get(index)
                .is_some_and(|range| range.start_line == line)
        })
    }

    /// Visible source lines with folded placeholders.
    pub fn visible_lines(&self) -> Vec<FoldVisibleLine> {
        self.visible_lines_for(self.line_count)
    }

    /// Visible source lines for an explicit total line count.
    pub fn visible_lines_for(&self, total_lines: usize) -> Vec<FoldVisibleLine> {
        let mut visible = Vec::with_capacity(total_lines);
        for line in 0..total_lines {
            let hidden = self.is_line_hidden(line);
            if hidden {
                continue;
            }
            let folded_index = self.folded_range_starting_at(line);
            let (placeholder, hidden_count) = match folded_index {
                Some(index) => self.ranges.get(index).map_or((None, 0), |range| {
                    (Some(range.summary.clone()), range.hidden_lines)
                }),
                None => (None, 0),
            };
            visible.push(FoldVisibleLine {
                line,
                placeholder,
                folded_range: folded_index,
                hidden_count,
            });
        }
        visible
    }

    /// Visible source line indices only.
    pub fn visible_line_indices(&self) -> Vec<usize> {
        self.visible_lines()
            .into_iter()
            .map(|row| row.line)
            .collect()
    }

    /// Number of visible rows after folding.
    pub fn visible_row_count(&self) -> usize {
        self.visible_lines().len()
    }

    /// Display row index (0-based) for a visible source line.
    pub fn row_for_line(&self, line: usize) -> Option<usize> {
        self.visible_lines()
            .into_iter()
            .position(|row| row.line == line)
    }

    /// Source line index for a display row.
    pub fn source_line_for_row(&self, row: usize) -> Option<usize> {
        self.visible_lines().get(row).map(|line| line.line)
    }

    /// Placeholder summary for a visible folded header line.
    pub fn placeholder_at_line(&self, line: usize) -> Option<&str> {
        let index = self.folded_range_starting_at(line)?;
        self.ranges.get(index).map(|range| range.summary.as_str())
    }
}

fn is_comment_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with(';') || trimmed.starts_with("//")
}

fn gene_placeholder_summary(hidden_lines: usize, name: &str) -> String {
    format!(
        "{PLACEHOLDER_ELLIPSIS} {hidden_lines} {PLACEHOLDER_LINES_UNIT}{PLACEHOLDER_SEPARATOR}{PLACEHOLDER_GENE_LABEL} {name} {PLACEHOLDER_ELLIPSIS}"
    )
}

fn comment_placeholder_summary(hidden_lines: usize) -> String {
    format!(
        "{PLACEHOLDER_ELLIPSIS} {hidden_lines} {PLACEHOLDER_LINES_UNIT}{PLACEHOLDER_SEPARATOR}{PLACEHOLDER_COMMENT_LABEL} {PLACEHOLDER_ELLIPSIS}"
    )
}
