//! Single-line truncated text with an accessible full-text tooltip (VIT-200).
//!
//! Use this primitive for list rows, table cells, labels and any single-line
//! text that may exceed its container: the visible text is clipped with an
//! ellipsis (`min_w(0)` + `overflow_hidden` + `text_ellipsis`), while the full
//! text remains available in the hover tooltip and the AccessKit label.

use gpui::prelude::*;
use gpui::{
    App, IntoElement, RenderOnce, Role, SharedString, StyleRefinement, Styled, Window, div, px,
};

use crate::primitives::tooltip::attach_tooltip;
use crate::theme::ActiveTheme;

/// Single-line text that truncates with an ellipsis and keeps the full text in
/// its tooltip and accessible name.
#[derive(IntoElement)]
pub struct TruncatedText {
    id: SharedString,
    text: SharedString,
    tooltip: Option<SharedString>,
    mono: bool,
    style: StyleRefinement,
}

impl TruncatedText {
    /// Create truncated text with a stable element id and full text.
    pub fn new(id: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            tooltip: None,
            mono: false,
            style: StyleRefinement::default(),
        }
    }

    /// Keep the visible name and expose extra detail in both the tooltip and
    /// the accessible description. The default tooltip is the full label.
    pub fn tooltip_text(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    /// Render in the theme monospace font (numbers, IDs, hashes).
    pub fn mono(mut self, mono: bool) -> Self {
        self.mono = mono;
        self
    }
}

impl Styled for TruncatedText {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for TruncatedText {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let full_text = self.text;
        let tooltip_text = self.tooltip.clone().unwrap_or_else(|| full_text.clone());
        let mut element = div()
            .id(self.id.clone())
            .debug_selector(move || self.id.to_string())
            .role(Role::Label)
            .aria_label(full_text.clone())
            .min_w(px(0.0))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_size(theme.typography.ui_sm)
            .line_height(theme.typography.ui_sm * theme.typography.line_height_ratio)
            .text_color(theme.colors.text);
        if tooltip_text != full_text {
            element = element.aria_description(tooltip_text.clone());
        }
        if self.mono {
            element = element.font_family(theme.typography.mono_family);
        }
        element = element.child(full_text);
        element.style().refine(&self.style);
        attach_tooltip(element, tooltip_text)
    }
}
