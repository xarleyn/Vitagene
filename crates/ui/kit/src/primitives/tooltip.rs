//! Tooltip view and hover-attachment helper.
//!
//! Mirrors the desktop shell tooltip behavior (`panel_alt` surface, `line`
//! border, `text` foreground, small radius, bounded width) without depending on
//! desktop i18n or AccessKit state.

use gpui::prelude::*;
use gpui::{AnyView, Context, Div, IntoElement, Render, SharedString, Stateful, Window, div, px};

use crate::theme::ActiveTheme;

/// Maximum logical width of a tooltip before its text wraps.
const TOOLTIP_MAX_WIDTH_PX: f32 = 420.0;

/// Small text tooltip view.
pub struct Tooltip {
    text: SharedString,
}

impl Tooltip {
    /// Create a tooltip with already-localized text.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into() }
    }
}

impl Render for Tooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        div()
            .id("vitagene-ui-tooltip")
            .role(gpui::Role::Tooltip)
            .aria_label(self.text.clone())
            .px(theme.spacing.sm)
            .py(theme.spacing.xs)
            .max_w(px(TOOLTIP_MAX_WIDTH_PX))
            .rounded(theme.radii.sm)
            .border_1()
            .border_color(theme.colors.line)
            .bg(theme.colors.panel_alt)
            .text_size(theme.typography.ui_sm)
            .line_height(theme.typography.ui_sm * theme.typography.line_height_ratio)
            .text_color(theme.colors.text)
            .child(self.text.clone())
    }
}

/// Attach a hover tooltip to a stateful `Div`.
///
/// The element must already have an id (which makes it [`Stateful<Div>`]) and
/// must be rendered; the tooltip view is constructed lazily on hover.
pub fn attach_tooltip(element: Stateful<Div>, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    element.tooltip(move |_window, cx| {
        let view: AnyView = cx.new(|_| Tooltip::new(text.clone())).into();
        view
    })
}
