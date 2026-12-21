//! Controlled `InspectorSection` accordion primitive (VIT-199).
//!
//! The section is a stateless [`RenderOnce`] builder: the caller owns the
//! expanded state and receives `on_toggle(next_expanded)` when the header is
//! activated. Optional body content is rendered only while expanded.
//!
//! # Accessibility and keyboard
//!
//! The header renders as `Role::Button` with `aria_expanded` and the title as
//! its accessible label. An optional section description adds a 24×24 px `(i)`
//! info glyph with its own accessible label and hover tooltip. The header is a
//! tab stop with a 2 px cyan focus ring from the active
//! [`Theme`](crate::theme::Theme); focused clickable elements receive GPUI's
//! built-in Enter/Space keyboard activation.
//!
//! When no [`FocusHandle`] is supplied, GPUI allocates a persistent handle
//! keyed by the element id. Supply [`InspectorSection::focus_handle`] to move
//! focus programmatically or to integrate with a host focus registry.

use std::rc::Rc;

use crate::primitives::glyph::Glyph;
use crate::primitives::tooltip::attach_tooltip;
use crate::theme::ActiveTheme;
use crate::traits::Selectable;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, FocusHandle, IntoElement, RenderOnce, Role, SharedString, StyleRefinement,
    Styled, Window, div, px,
};

type ToggleHandler = Rc<dyn Fn(bool, &mut Window, &mut App) + 'static>;

fn persistent_focus_handle(
    key_prefix: &str,
    id: &SharedString,
    window: &mut Window,
    cx: &mut App,
) -> FocusHandle {
    let state_key = format!("{key_prefix}:{id}");
    let state = window.use_keyed_state(state_key, cx, |_window, cx| cx.focus_handle());
    state.read(cx).clone()
}

/// Controlled collapsible section header with an optional summary and body.
///
/// The expanded state is passed in on every render; the optional `on_toggle`
/// callback reports the requested next state. Pass `content` for an accordion
/// body that is only rendered while expanded.
#[derive(IntoElement)]
pub struct InspectorSection {
    id: SharedString,
    title: SharedString,
    summary: Option<SharedString>,
    description: Option<SharedString>,
    expanded: bool,
    on_toggle: Option<ToggleHandler>,
    focus_handle: Option<FocusHandle>,
    compact: bool,
    selected: bool,
    state_labels: Option<(SharedString, SharedString)>,
    aria_label: Option<SharedString>,
    aria_description: Option<SharedString>,
    tooltip: Option<SharedString>,
    content: Option<AnyElement>,
    accessory: Option<AnyElement>,
    style: StyleRefinement,
}

impl InspectorSection {
    /// Create a controlled section with a stable id, title and expanded state.
    pub fn new(
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        expanded: bool,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            summary: None,
            description: None,
            expanded,
            on_toggle: None,
            focus_handle: None,
            compact: false,
            selected: false,
            state_labels: None,
            aria_label: None,
            aria_description: None,
            tooltip: None,
            content: None,
            accessory: None,
            style: StyleRefinement::default(),
        }
    }

    /// Set the compact variant (smaller type and padding, still >= 24 px).
    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    /// Show a compact/muted summary line under the title.
    pub fn summary(mut self, summary: impl Into<SharedString>) -> Self {
        self.summary = Some(summary.into());
        self
    }

    /// Add an `(i)` info glyph with a hover tooltip and accessible description.
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Bind the toggle callback. It receives the requested next expanded state.
    pub fn on_toggle(mut self, callback: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(callback));
        self
    }

    /// Supply the focus handle that tracks the section header.
    pub fn focus_handle(mut self, focus_handle: FocusHandle) -> Self {
        self.focus_handle = Some(focus_handle);
        self
    }

    /// Override the accessible name of the header (defaults to the title).
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    /// Set an explicit accessible description (defaults to the description).
    pub fn aria_description(mut self, description: impl Into<SharedString>) -> Self {
        self.aria_description = Some(description.into());
        self
    }

    /// Attach a hover tooltip to the whole header.
    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    /// Show localized right-aligned expanded/collapsed state labels.
    pub fn state_labels(
        mut self,
        expanded: impl Into<SharedString>,
        collapsed: impl Into<SharedString>,
    ) -> Self {
        self.state_labels = Some((expanded.into(), collapsed.into()));
        self
    }

    /// Render `content` below the header only while the section is expanded.
    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_any_element());
        self
    }

    /// Optional trailing control in the title row, e.g. a drag handle.
    pub fn accessory(mut self, element: impl IntoElement) -> Self {
        self.accessory = Some(element.into_any_element());
        self
    }
}

impl Styled for InspectorSection {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl Selectable for InspectorSection {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }
}

impl RenderOnce for InspectorSection {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let compact = self.compact;
        let expanded = self.expanded;
        let selected = self.selected;
        let id = self.id;
        let title = self.title;
        let summary = self.summary;
        let description = self.description;
        let state_labels = self.state_labels;
        let content = self.content;
        let tooltip = self.tooltip;

        let focus_handle = match self.focus_handle {
            Some(handle) => handle,
            None => persistent_focus_handle("vitagene-ui-inspector-section-focus", &id, window, cx)
                .tab_stop(true),
        };

        let font_size = if compact {
            theme.typography.ui_sm
        } else {
            theme.typography.ui_base
        };
        let line_height = font_size * theme.typography.line_height_ratio;
        let small_line_height = theme.typography.ui_sm * theme.typography.line_height_ratio;
        let horizontal_padding = if compact {
            theme.spacing.xs
        } else {
            theme.spacing.sm
        };
        let vertical_padding = if compact {
            theme.spacing.xs
        } else {
            theme.spacing.sm
        };
        let inner_gap = if compact {
            theme.spacing.xs
        } else {
            theme.spacing.sm
        };

        let aria_label = self.aria_label.unwrap_or_else(|| title.clone());
        let aria_description = self.aria_description.or_else(|| description.clone());

        let header_debug_id = id.clone();
        let mut header = div()
            .id(id.clone())
            .accessibility_id(id.clone())
            .role(Role::Button)
            .aria_label(aria_label)
            .aria_expanded(expanded)
            .debug_selector(move || format!("{header_debug_id}:header"))
            .flex()
            .flex_col()
            .gap(theme.spacing.xs)
            .w_full()
            .min_h(theme.min_hit_area)
            .px(horizontal_padding)
            .py(vertical_padding)
            .rounded(theme.radii.sm)
            .border_1()
            .border_color(if selected {
                theme.colors.cyan
            } else {
                theme.colors.line
            })
            .bg(if selected {
                theme.colors.selection
            } else {
                theme.colors.panel_alt
            })
            .text_size(font_size)
            .line_height(line_height)
            .text_color(theme.colors.text)
            .cursor_pointer()
            .track_focus(&focus_handle)
            .focus(move |style| {
                style
                    .border(theme.focus_ring.width)
                    .border_color(theme.focus_ring.color)
            })
            .hover(move |style| {
                style
                    .bg(theme.colors.selection)
                    .border_color(theme.colors.cyan)
            });
        if selected {
            header = header.border(theme.focus_ring.width);
        }
        if let Some(description) = aria_description {
            header = header.aria_description(description);
        }

        let chevron = if expanded { "▾" } else { "▸" };
        let mut title_row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(inner_gap)
            .min_w(px(0.0))
            .child(Glyph::new(chevron).size(font_size).color(theme.colors.cyan))
            .child(div().min_w(px(0.0)).truncate().child(title.clone()));

        if let Some(description) = description {
            let info_id = format!("{id}-info");
            let info_debug_id = id.clone();
            let mut info = div()
                .id(info_id.clone())
                .accessibility_id(info_id)
                .role(Role::Note)
                .aria_label(description.clone())
                .debug_selector(move || format!("{info_debug_id}:info"))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(theme.min_hit_area)
                .h(theme.min_hit_area)
                .text_size(theme.typography.ui_sm)
                .line_height(small_line_height)
                .text_color(theme.colors.muted)
                .cursor_pointer()
                .on_click(|_event, _window, cx| {
                    cx.stop_propagation();
                })
                .child(
                    Glyph::new("ⓘ")
                        .size(theme.typography.ui_sm)
                        .color(theme.colors.muted),
                );
            info = attach_tooltip(info, description);
            title_row = title_row.child(info);
        }

        let mut top_row = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(theme.spacing.sm)
            .min_w(px(0.0))
            .child(title_row);
        if let Some((expanded_label, collapsed_label)) = state_labels {
            let state_label = if expanded {
                expanded_label
            } else {
                collapsed_label
            };
            top_row = top_row.child(
                div()
                    .flex_none()
                    .text_size(theme.typography.ui_sm)
                    .line_height(small_line_height)
                    .text_color(theme.colors.muted)
                    .child(state_label),
            );
        }
        header = header.child(top_row.children(self.accessory));

        if let Some(summary) = summary {
            let summary_debug_id = id.clone();
            let summary_id = format!("{id}:summary");
            header = header.child(
                div()
                    .id(summary_id)
                    .debug_selector(move || format!("{summary_debug_id}:summary"))
                    .w_full()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(theme.typography.ui_sm)
                    .line_height(small_line_height)
                    .text_color(theme.colors.muted)
                    .child(summary),
            );
        }

        if let Some(on_toggle) = self.on_toggle {
            let focus_for_click = focus_handle.clone();
            header = header.on_click(move |_event, window, cx| {
                window.focus(&focus_for_click, cx);
                on_toggle(!expanded, window, cx);
            });
        }

        if let Some(tooltip) = tooltip {
            header = attach_tooltip(header, tooltip);
        }

        let mut root = div()
            .id(format!("{id}:root"))
            .flex()
            .flex_col()
            .gap(theme.spacing.sm)
            .min_w(px(0.0))
            .child(header);
        if expanded && let Some(content) = content {
            root = root.child(content);
        }
        root.style().refine(&self.style);
        root
    }
}
