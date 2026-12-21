//! Text/Unicode glyph (icon) primitive.
//!
//! The UI kit deliberately has no SVG/asset pipeline (see ADR-0027): icons are
//! rendered as text glyphs with theme typography defaults.

use gpui::prelude::*;
use gpui::{
    App, Hsla, IntoElement, Pixels, RenderOnce, SharedString, StyleRefinement, Styled, Window, div,
};

use crate::theme::ActiveTheme;

/// Alias for [`Glyph`] matching the component name used by callers.
pub type Icon = Glyph;

/// A single text/Unicode glyph rendered with theme typography.
#[derive(IntoElement)]
pub struct Glyph {
    glyph: SharedString,
    size: Option<Pixels>,
    color: Option<Hsla>,
    style: StyleRefinement,
}

impl Glyph {
    /// Create a glyph from a Unicode string.
    pub fn new(glyph: impl Into<SharedString>) -> Self {
        Self {
            glyph: glyph.into(),
            size: None,
            color: None,
            style: StyleRefinement::default(),
        }
    }

    /// Set the glyph font size. Defaults to `theme.typography.ui_base`.
    pub fn size(mut self, size: Pixels) -> Self {
        self.size = Some(size);
        self
    }

    /// Set the glyph color. Defaults to `theme.colors.text`.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

impl Styled for Glyph {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Glyph {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let size = self.size.unwrap_or(theme.typography.ui_base);
        let color = self.color.unwrap_or(theme.colors.text);
        let mut element = div()
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .text_size(size)
            .line_height(size * theme.typography.line_height_ratio)
            .text_color(color)
            .child(self.glyph);
        element.style().refine(&self.style);
        element
    }
}
