//! Muted-key / value row primitive (VIT-199).
//!
//! `KeyValueRow` lays out a muted label next to a value that truncates with an
//! ellipsis instead of overflowing; the full value is attached as a hover
//! tooltip by default. Use [`KeyValueLayout::Between`] for classic
//! `justify_between` rows, or [`KeyValueLayout::Start`] with optional key width
//! constraints for compact inline rows that do not stretch across the parent.

use gpui::prelude::*;
use gpui::{
    App, IntoElement, Pixels, RenderOnce, Role, SharedString, StyleRefinement, Styled, Window, div,
    px,
};

use crate::primitives::tooltip::attach_tooltip;
use crate::theme::ActiveTheme;

/// Horizontal layout of a [`KeyValueRow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyValueLayout {
    /// Classic row: key at the start, right-aligned value at the end, full width.
    #[default]
    Between,
    /// Inline row: key then value beside it, without stretching to full width.
    Start,
}

/// Muted label plus value row with truncation and a full-value tooltip.
#[derive(IntoElement)]
pub struct KeyValueRow {
    id: SharedString,
    label: SharedString,
    value: SharedString,
    layout: KeyValueLayout,
    key_width: Option<Pixels>,
    min_key_width: Option<Pixels>,
    value_align_right: Option<bool>,
    mono: bool,
    tooltip: bool,
    style: StyleRefinement,
}

impl KeyValueRow {
    /// Create a key-value row with a muted label and a value.
    pub fn new(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        let label = label.into();
        let value = value.into();
        let id = SharedString::from(format!("vitagene-ui-key-value:{label}"));
        Self {
            id,
            label,
            value,
            layout: KeyValueLayout::Between,
            key_width: None,
            min_key_width: None,
            value_align_right: None,
            mono: false,
            tooltip: true,
            style: StyleRefinement::default(),
        }
    }

    /// Override the default element id (recommended when labels may repeat).
    pub fn id(mut self, id: impl Into<SharedString>) -> Self {
        self.id = id.into();
        self
    }

    /// Choose the row layout (defaults to [`KeyValueLayout::Between`]).
    pub fn layout(mut self, layout: KeyValueLayout) -> Self {
        self.layout = layout;
        self
    }

    /// Shortcut for [`KeyValueLayout::Between`].
    pub fn justify_between(mut self) -> Self {
        self.layout = KeyValueLayout::Between;
        self
    }

    /// Shortcut for [`KeyValueLayout::Start`].
    pub fn justify_start(mut self) -> Self {
        self.layout = KeyValueLayout::Start;
        self
    }

    /// Give the key a fixed width (useful for aligned inline rows).
    pub fn key_width(mut self, width: Pixels) -> Self {
        self.key_width = Some(width);
        self
    }

    /// Give the key a minimum width (useful for aligned inline rows).
    pub fn min_key_width(mut self, width: Pixels) -> Self {
        self.min_key_width = Some(width);
        self
    }

    /// Use the theme's monospace font for numbers, hashes and IDs.
    pub fn mono(mut self, mono: bool) -> Self {
        self.mono = mono;
        self
    }

    /// Explicitly set right alignment of the value (defaults to right in
    /// [`KeyValueLayout::Between`] and left in [`KeyValueLayout::Start`]).
    pub fn value_align_right(mut self, right: bool) -> Self {
        self.value_align_right = Some(right);
        self
    }

    /// Enable or disable the full-value hover tooltip (enabled by default).
    pub fn tooltip(mut self, tooltip: bool) -> Self {
        self.tooltip = tooltip;
        self
    }
}

impl Styled for KeyValueRow {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for KeyValueRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let id = self.id;
        let label = self.label;
        let value = self.value;
        let layout = self.layout;
        let mono = self.mono;
        let value_align_right = self
            .value_align_right
            .unwrap_or(layout == KeyValueLayout::Between);

        let root_debug_id = id.clone();
        let label_debug_id = id.clone();
        let value_debug_id = id.clone();
        let label_element_id = SharedString::from(format!("{id}:label"));
        let value_element_id = SharedString::from(format!("{id}:value"));

        let font_size = theme.typography.ui_sm;
        let line_height = font_size * theme.typography.line_height_ratio;
        let value_size = if mono {
            theme.typography.mono_base
        } else {
            font_size
        };
        let value_line_height = value_size * theme.typography.line_height_ratio;

        let mut root = div()
            .id(id.clone())
            .accessibility_id(id)
            .role(Role::Group)
            .aria_label(format!("{label}: {value}"))
            .debug_selector(move || format!("{root_debug_id}:root"))
            .flex()
            .flex_row()
            .items_center()
            .gap(theme.spacing.sm)
            .min_w(px(0.0));
        root = match layout {
            KeyValueLayout::Between => root.justify_between().w_full(),
            KeyValueLayout::Start => root.justify_start(),
        };

        let mut label_element = div()
            .id(label_element_id)
            .debug_selector(move || format!("{label_debug_id}:label"))
            .flex_none()
            .text_size(font_size)
            .line_height(line_height)
            .text_color(theme.colors.muted)
            .child(label);
        if let Some(width) = self.key_width {
            label_element = label_element.w(width).min_w(px(0.0)).truncate();
        }
        if let Some(width) = self.min_key_width {
            label_element = label_element.min_w(width).truncate();
        }

        let mut value_element = div()
            .id(value_element_id)
            .debug_selector(move || format!("{value_debug_id}:value"))
            .min_w(px(0.0))
            .truncate()
            .text_size(value_size)
            .line_height(value_line_height)
            .text_color(theme.colors.text)
            .child(value.clone());
        if mono {
            value_element = value_element.font_family(theme.typography.mono_family);
        }
        if value_align_right {
            value_element = value_element.text_right();
        }
        if self.tooltip {
            value_element = attach_tooltip(value_element, value);
        }

        let mut element = root.child(label_element).child(value_element);
        element.style().refine(&self.style);
        element
    }
}
