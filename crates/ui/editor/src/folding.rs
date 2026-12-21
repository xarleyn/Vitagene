//! Viewport projection for folded source lines.
//!
//! [`FoldingModel`] lives in the headless editor core; this UI-local helper
//! maps folded source lines to display rows, computes visible windows for an
//! [`EditorViewportGeometry`] and clamps scroll offsets. It does not alter
//! [`EditorViewModel`](crate::model::EditorViewModel) or the existing viewport
//! rendering, so desktop integration can opt in without breaking existing
//! APIs.

use gpui::Pixels;
use vitagene_genome_editor::EditorDocument;
use vitagene_genome_editor::navigation::folding::{FoldVisibleLine, FoldingModel};

use crate::model::EditorViewportGeometry;

/// Non-color gutter glyph for an expandable unfolded range.
pub const FOLD_EXPANDED_GLYPH: &str = "▾";
/// Non-color gutter glyph for a folded range.
pub const FOLD_COLLAPSED_GLYPH: &str = "▸";

/// Projection of a [`FoldingModel`] into display rows and viewport geometry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FoldingProjection {
    model: FoldingModel,
}

impl FoldingProjection {
    /// Wrap an existing folding model.
    pub fn new(model: FoldingModel) -> Self {
        Self { model }
    }

    /// Build a projection from assembly source.
    pub fn from_source(source: &str) -> Self {
        Self::new(FoldingModel::from_source(source))
    }

    /// Build a projection from a document.
    pub fn from_document(document: &EditorDocument) -> Self {
        Self::new(FoldingModel::from_document(document))
    }

    /// Underlying folding model.
    pub fn model(&self) -> &FoldingModel {
        &self.model
    }

    /// Mutable folding model.
    pub fn model_mut(&mut self) -> &mut FoldingModel {
        &mut self.model
    }

    /// Visible source lines with folded placeholders.
    pub fn visible_lines(&self) -> Vec<FoldVisibleLine> {
        self.model.visible_lines()
    }

    /// Number of display rows after folding.
    pub fn visible_row_count(&self) -> usize {
        self.model.visible_row_count()
    }

    /// Display row for a visible source line.
    pub fn row_for_source_line(&self, line: usize) -> Option<usize> {
        self.model.row_for_line(line)
    }

    /// Source line for a display row.
    pub fn source_line_for_row(&self, row: usize) -> Option<usize> {
        self.model.source_line_for_row(row)
    }

    /// Maximum scroll offset for the folded display row count.
    pub fn max_scroll_top(&self, line_height: Pixels, viewport_height: Pixels) -> Pixels {
        let row_count = self.visible_row_count();
        let content_height = line_height * row_count as f32;
        (content_height - viewport_height).max(Pixels::ZERO)
    }

    fn clamp_scroll(&self, scroll: Pixels, line_height: Pixels, viewport_height: Pixels) -> Pixels {
        scroll
            .max(Pixels::ZERO)
            .min(self.max_scroll_top(line_height, viewport_height))
    }

    /// Visible rows intersecting the viewport window.
    pub fn visible_window(
        &self,
        viewport: EditorViewportGeometry,
        line_height: Pixels,
    ) -> Vec<FoldVisibleLine> {
        if viewport.height <= Pixels::ZERO || line_height <= Pixels::ZERO {
            return Vec::new();
        }
        let lines = self.visible_lines();
        let total = lines.len();
        if total == 0 {
            return Vec::new();
        }
        let lh = line_height.as_f32();
        let scroll = viewport
            .scroll_top
            .max(Pixels::ZERO)
            .min(self.max_scroll_top(line_height, viewport.height))
            .as_f32();
        let first = ((scroll / lh).floor() as usize).min(total);
        let end = (((scroll + viewport.height.as_f32()) / lh).ceil() as usize).clamp(first, total);
        lines[first..end].to_vec()
    }

    /// Scroll offset that puts a visible source line at the top, clamped.
    ///
    /// Returns `None` when `source_line` is hidden by a folded range.
    pub fn scroll_top_for_source_line(
        &self,
        source_line: usize,
        line_height: Pixels,
        viewport_height: Pixels,
    ) -> Option<Pixels> {
        let row = self.row_for_source_line(source_line)?;
        let top = line_height * row as f32;
        Some(self.clamp_scroll(top, line_height, viewport_height))
    }

    /// Minimal scroll adjustment that makes a visible source line fully
    /// visible; hidden lines keep the current scroll (clamped).
    pub fn ensure_source_line_visible(
        &self,
        source_line: usize,
        current_scroll: Pixels,
        line_height: Pixels,
        viewport_height: Pixels,
    ) -> Pixels {
        let Some(row) = self.row_for_source_line(source_line) else {
            return self.clamp_scroll(current_scroll, line_height, viewport_height);
        };
        if line_height <= Pixels::ZERO || viewport_height <= Pixels::ZERO {
            return self.clamp_scroll(current_scroll, line_height, viewport_height);
        }
        let scroll = self.clamp_scroll(current_scroll, line_height, viewport_height);
        let top = line_height * row as f32;
        let bottom = top + line_height;
        let next = if top < scroll {
            top
        } else if bottom > scroll + viewport_height {
            bottom - viewport_height
        } else {
            scroll
        };
        self.clamp_scroll(next, line_height, viewport_height)
    }
}
