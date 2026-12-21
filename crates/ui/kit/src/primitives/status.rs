//! Badge/status primitives.
//!
//! A status tone is never the only carrier of meaning: `Status` always renders
//! a non-color glyph plus text, `Badge` renders its text label (with an
//! optional glyph), and `StatusDot` is implemented as a compact status whose
//! constructor requires a text label next to the dot.

use gpui::prelude::*;
use gpui::{App, IntoElement, RenderOnce, SharedString, StyleRefinement, Styled, Window, div};

use crate::primitives::glyph::Glyph;
use crate::theme::{ActiveTheme, StatusTone};

const STATUS_DOT_GLYPH: &str = "●";

/// Compact tag/pill label with an optional leading glyph and semantic tone.
#[derive(IntoElement)]
pub struct Badge {
    label: SharedString,
    tone: StatusTone,
    glyph: Option<SharedString>,
    style: StyleRefinement,
}

impl Badge {
    /// Create a badge with the given text label.
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            tone: StatusTone::Neutral,
            glyph: None,
            style: StyleRefinement::default(),
        }
    }

    /// Set the semantic status tone (defaults to [`StatusTone::Neutral`]).
    pub fn tone(mut self, tone: StatusTone) -> Self {
        self.tone = tone;
        self
    }

    /// Add an optional leading non-color glyph.
    pub fn glyph(mut self, glyph: impl Into<SharedString>) -> Self {
        self.glyph = Some(glyph.into());
        self
    }
}

impl Styled for Badge {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Badge {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let tone_color = theme.colors.status(self.tone);
        let aria_label = match &self.glyph {
            Some(glyph) => format!("{glyph} {}", self.label),
            None => self.label.to_string(),
        };
        let glyph = self.glyph;
        let label = self.label;

        let mut element = div()
            .id(format!("vitagene-ui-badge:{label}"))
            .role(gpui::Role::Status)
            .aria_label(aria_label)
            .flex()
            .items_center()
            .gap(theme.spacing.xs)
            .px(theme.spacing.sm)
            .py(theme.spacing.xs)
            .rounded(theme.radii.sm)
            .border_1()
            .border_color(theme.colors.line)
            .bg(theme.colors.panel_alt)
            .text_size(theme.typography.ui_sm)
            .line_height(theme.typography.ui_sm * theme.typography.line_height_ratio)
            .text_color(tone_color);

        if let Some(glyph) = glyph {
            element = element.child(
                Glyph::new(glyph)
                    .size(theme.typography.ui_sm)
                    .color(tone_color),
            );
        }

        element = element.child(label);
        element.style().refine(&self.style);
        element
    }
}

/// Status indicator that always renders a non-color glyph plus text.
#[derive(IntoElement)]
pub struct Status {
    label: SharedString,
    tone: StatusTone,
    glyph: Option<SharedString>,
    style: StyleRefinement,
}

impl Status {
    /// Create a status with the given text label.
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            tone: StatusTone::Neutral,
            glyph: None,
            style: StyleRefinement::default(),
        }
    }

    /// Set the semantic status tone (defaults to [`StatusTone::Neutral`]).
    pub fn tone(mut self, tone: StatusTone) -> Self {
        self.tone = tone;
        self
    }

    /// Override the tone's default non-color glyph.
    pub fn glyph(mut self, glyph: impl Into<SharedString>) -> Self {
        self.glyph = Some(glyph.into());
        self
    }
}

impl Styled for Status {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Status {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let tone_color = theme.colors.status(self.tone);
        let glyph: SharedString = self
            .glyph
            .unwrap_or_else(|| SharedString::from(self.tone.default_glyph()));
        let aria_label = format!("{glyph} {}", self.label);
        let label = self.label;

        let mut element = div()
            .id(format!("vitagene-ui-status:{label}"))
            .role(gpui::Role::Status)
            .aria_label(aria_label)
            .flex()
            .items_center()
            .gap(theme.spacing.xs)
            .text_size(theme.typography.ui_sm)
            .line_height(theme.typography.ui_sm * theme.typography.line_height_ratio)
            .text_color(theme.colors.text)
            .child(
                Glyph::new(glyph)
                    .size(theme.typography.ui_sm)
                    .color(tone_color),
            )
            .child(label);

        element.style().refine(&self.style);
        element
    }
}

/// Decorative status dot that always carries an adjacent, required text label.
///
/// Implemented as a compact status: the constructor requires a label, so a
/// tone/dot color is never the only carrier of meaning.
#[derive(IntoElement)]
pub struct StatusDot {
    label: SharedString,
    tone: StatusTone,
    style: StyleRefinement,
}

impl StatusDot {
    /// Create a status dot with the required adjacent text label.
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            tone: StatusTone::Neutral,
            style: StyleRefinement::default(),
        }
    }

    /// Set the semantic status tone (defaults to [`StatusTone::Neutral`]).
    pub fn tone(mut self, tone: StatusTone) -> Self {
        self.tone = tone;
        self
    }
}

impl Styled for StatusDot {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for StatusDot {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let tone_color = theme.colors.status(self.tone);
        let aria_label = format!("{STATUS_DOT_GLYPH} {}", self.label);
        let label = self.label;

        let mut element = div()
            .id(format!("vitagene-ui-status-dot:{label}"))
            .role(gpui::Role::Status)
            .aria_label(aria_label)
            .flex()
            .items_center()
            .gap(theme.spacing.xs)
            .text_size(theme.typography.ui_sm)
            .line_height(theme.typography.ui_sm * theme.typography.line_height_ratio)
            .text_color(theme.colors.text)
            .child(
                Glyph::new(STATUS_DOT_GLYPH)
                    .size(theme.typography.ui_sm)
                    .color(tone_color),
            )
            .child(label);

        element.style().refine(&self.style);
        element
    }
}
