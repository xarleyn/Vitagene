//! Thin `ProgressBar` primitive (VIT-199).
//!
//! The fraction is clamped to `0..=1` (non-finite values: `+inf -> 1`, `-inf`
//! and `NaN -> 0`) and rendered deterministically with theme tokens only. The
//! optional visible label/value row keeps meaning non-color-dependent next to
//! the track and fill. AccessKit gets `Role::ProgressIndicator` plus
//! `aria_label`, numeric value (`0.5` for half full), min `0` and max `1`.
//! GPUI 0.3 names the AccessKit numeric-value setter `aria_numeric_value`
//! (there is no separate `aria_valuenow` method); it is the equivalent of
//! `aria-valuenow` for a `0..=1` range.

use gpui::prelude::*;
use gpui::{
    App, IntoElement, RenderOnce, Role, SharedString, StyleRefinement, Styled, Window, div, px,
    relative,
};

use crate::theme::{ActiveTheme, StatusTone};

fn clamp_fraction(fraction: f32) -> f32 {
    if fraction.is_nan() {
        0.0
    } else {
        fraction.clamp(0.0, 1.0)
    }
}

/// Thin progress bar with clamped 0..1 fraction and optional label/value text.
#[derive(IntoElement)]
pub struct ProgressBar {
    id: SharedString,
    fraction: f32,
    label: Option<SharedString>,
    value_label: Option<SharedString>,
    aria_label: Option<SharedString>,
    aria_value: Option<SharedString>,
    tone: StatusTone,
    mono: bool,
    style: StyleRefinement,
}

impl ProgressBar {
    /// Create a progress bar with a stable id and fraction in `0..=1`.
    ///
    /// Out-of-range values are clamped for both rendering and accessibility.
    pub fn new(id: impl Into<SharedString>, fraction: f32) -> Self {
        Self {
            id: id.into(),
            fraction,
            label: None,
            value_label: None,
            aria_label: None,
            aria_value: None,
            tone: StatusTone::Info,
            mono: false,
            style: StyleRefinement::default(),
        }
    }

    /// Show a muted visible label above the bar.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Show a visible value text above the bar (so meaning is not color-only).
    pub fn value_label(mut self, value: impl Into<SharedString>) -> Self {
        self.value_label = Some(value.into());
        self
    }

    /// Override the accessible label (defaults to the visible label or id).
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    /// Override the accessible string value (defaults to the visible value).
    pub fn aria_value(mut self, value: impl Into<SharedString>) -> Self {
        self.aria_value = Some(value.into());
        self
    }

    /// Set the semantic accent tone for the fill (defaults to `Info`/cyan).
    pub fn tone(mut self, tone: StatusTone) -> Self {
        self.tone = tone;
        self
    }

    /// Use the theme's monospace font for the visible value text.
    pub fn mono(mut self, mono: bool) -> Self {
        self.mono = mono;
        self
    }
}

impl Styled for ProgressBar {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for ProgressBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let fraction = clamp_fraction(self.fraction);
        let fill_color = theme.colors.status(self.tone);
        let label_font = theme.typography.ui_sm;
        let label_line_height = label_font * theme.typography.line_height_ratio;
        let value_font = if self.mono {
            theme.typography.mono_sm
        } else {
            theme.typography.ui_sm
        };
        let value_line_height = value_font * theme.typography.line_height_ratio;

        let aria_label = self
            .aria_label
            .or_else(|| self.label.clone())
            .unwrap_or_else(|| self.id.clone());
        let aria_value = self.aria_value.or_else(|| self.value_label.clone());

        let mut root = div()
            .id(self.id.clone())
            .accessibility_id(self.id.clone())
            .role(Role::ProgressIndicator)
            .aria_label(aria_label)
            .aria_numeric_value(f64::from(fraction))
            .aria_min_numeric_value(0.0)
            .aria_max_numeric_value(1.0)
            .flex()
            .flex_col()
            .gap(theme.spacing.xs)
            .min_w(px(0.0));

        if let Some(aria_value) = aria_value {
            root = root.aria_value(aria_value);
        }

        if self.label.is_some() || self.value_label.is_some() {
            let mut row = div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(theme.spacing.sm)
                .min_w(px(0.0));
            if let Some(label) = self.label {
                row = row.child(
                    div()
                        .flex_none()
                        .text_size(label_font)
                        .line_height(label_line_height)
                        .text_color(theme.colors.muted)
                        .child(label),
                );
            }
            if let Some(value_label) = self.value_label {
                let mut value = div()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(value_font)
                    .line_height(value_line_height)
                    .text_color(theme.colors.text)
                    .text_right()
                    .child(value_label);
                if self.mono {
                    value = value.font_family(theme.typography.mono_family);
                }
                row = row.child(value);
            }
            root = root.child(row);
        }

        let bar_height = theme.spacing.xs;
        let track = div()
            .w_full()
            .h(bar_height)
            .rounded_full()
            .overflow_hidden()
            .bg(theme.colors.line)
            .child(
                div()
                    .h(bar_height)
                    .w(relative(fraction))
                    .rounded_full()
                    .bg(fill_color),
            );
        root = root.child(track);
        root.style().refine(&self.style);
        root
    }
}
