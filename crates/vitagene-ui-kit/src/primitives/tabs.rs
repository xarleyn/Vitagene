//! Controlled `Tabs` and `SegmentedControl` primitives (VIT-183).
//!
//! Both components are stateless [`RenderOnce`] builders. Selection is owned
//! by the caller: pass the selected index to [`Tabs::new`] /
//! [`SegmentedControl::new`] and update it from the `on_select` callback.
//!
//! # Accessibility and keyboard
//!
//! The root renders as `Role::TabList` and each label as `Role::Tab` with
//! `aria_selected`. The whole control is one tab stop with a visible 2 px cyan
//! focus ring from the active [`Theme`](crate::theme::Theme). Keyboard support:
//!
//! - `Left` / `Right` select the previous / next tab (wrapping around).
//! - `Home` / `End` select the first / last tab.
//! - `Enter` / `Space` activate the selected (focused) tab.
//!
//! Handled keys invoke the `on_select` callback with the target index and stop
//! propagation. Modified keystrokes are ignored.
//!
//! # Focus handles
//!
//! When no [`FocusHandle`] is supplied, GPUI allocates a persistent handle for
//! the control keyed by its element id (`tab_index(0)`), so callers need no
//! extra state. Supply [`Tabs::focus_handle`] /
//! [`SegmentedControl::focus_handle`] to move focus programmatically; the
//! supplied handle is marked as a tab stop.

use std::rc::Rc;

use gpui::{
    App, FocusHandle, FontWeight, InteractiveElement, IntoElement, Orientation, ParentElement,
    Refineable, RenderOnce, Role, SharedString, StatefulInteractiveElement, StyleRefinement,
    Styled, Window, div,
};

use crate::theme::ActiveTheme;
use crate::traits::{ControlSize, Sizable};

type SelectCallback = Rc<dyn Fn(usize, &mut Window, &mut App) + 'static>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Variant {
    Tabs,
    Segmented,
}

struct ControlConfig {
    id: SharedString,
    labels: Vec<SharedString>,
    selected: usize,
    on_select: Option<SelectCallback>,
    focus_handle: Option<FocusHandle>,
    aria_label: Option<SharedString>,
    size: ControlSize,
    style: StyleRefinement,
}

/// Controlled horizontal tab row (for example Leaderboard Cells/Genomes/Lineages).
///
/// The selected index is passed in on every render; the optional `on_select`
/// callback reports the requested index. See the module docs for keyboard and
/// focus behaviour.
#[derive(IntoElement)]
pub struct Tabs {
    id: SharedString,
    labels: Vec<SharedString>,
    selected: usize,
    on_select: Option<SelectCallback>,
    focus_handle: Option<FocusHandle>,
    aria_label: Option<SharedString>,
    size: ControlSize,
    style: StyleRefinement,
}

impl Tabs {
    /// Create a controlled tab row.
    ///
    /// `id` is used for the container element/accessibility id and as the
    /// default accessible label. `selected` is clamped to the label range for
    /// display and keyboard navigation.
    pub fn new(
        id: impl Into<SharedString>,
        labels: impl IntoIterator<Item = impl Into<SharedString>>,
        selected: usize,
    ) -> Self {
        Self {
            id: id.into(),
            labels: labels.into_iter().map(Into::into).collect(),
            selected,
            on_select: None,
            focus_handle: None,
            aria_label: None,
            size: ControlSize::Md,
            style: StyleRefinement::default(),
        }
    }

    /// Set the callback invoked with the requested tab index.
    pub fn on_select(mut self, callback: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(callback));
        self
    }

    /// Supply the focus handle that tracks this control.
    ///
    /// The handle is marked as a tab stop. Without it GPUI allocates and
    /// persists a handle for the element id.
    pub fn focus_handle(mut self, focus_handle: FocusHandle) -> Self {
        self.focus_handle = Some(focus_handle);
        self
    }

    /// Override the accessible name of the tab list container.
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    /// Set the control size (mirrors [`Sizable::size`] without clashing with
    /// GPUI's `Styled::size(width, height)` when both traits are in scope).
    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }
}

impl Styled for Tabs {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl Sizable for Tabs {
    fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for Tabs {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        render_control(
            ControlConfig {
                id: self.id,
                labels: self.labels,
                selected: self.selected,
                on_select: self.on_select,
                focus_handle: self.focus_handle,
                aria_label: self.aria_label,
                size: self.size,
                style: self.style,
            },
            Variant::Tabs,
            cx,
        )
    }
}

/// Controlled compact segmented control (for example All/Alive/Dead filters).
///
/// Shares the controlled API and keyboard/accessibility semantics of
/// [`Tabs`] with a compact pill visual style. Defaults to [`ControlSize::Sm`].
#[derive(IntoElement)]
pub struct SegmentedControl {
    id: SharedString,
    labels: Vec<SharedString>,
    selected: usize,
    on_select: Option<SelectCallback>,
    focus_handle: Option<FocusHandle>,
    aria_label: Option<SharedString>,
    size: ControlSize,
    style: StyleRefinement,
}

impl SegmentedControl {
    /// Create a controlled segmented control.
    ///
    /// `id` is used for the container element/accessibility id and as the
    /// default accessible label. `selected` is clamped to the label range for
    /// display and keyboard navigation.
    pub fn new(
        id: impl Into<SharedString>,
        labels: impl IntoIterator<Item = impl Into<SharedString>>,
        selected: usize,
    ) -> Self {
        Self {
            id: id.into(),
            labels: labels.into_iter().map(Into::into).collect(),
            selected,
            on_select: None,
            focus_handle: None,
            aria_label: None,
            size: ControlSize::Sm,
            style: StyleRefinement::default(),
        }
    }

    /// Set the callback invoked with the requested segment index.
    pub fn on_select(mut self, callback: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(callback));
        self
    }

    /// Supply the focus handle that tracks this control.
    ///
    /// The handle is marked as a tab stop. Without it GPUI allocates and
    /// persists a handle for the element id.
    pub fn focus_handle(mut self, focus_handle: FocusHandle) -> Self {
        self.focus_handle = Some(focus_handle);
        self
    }

    /// Override the accessible name of the tab list container.
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    /// Set the control size (mirrors [`Sizable::size`] without clashing with
    /// GPUI's `Styled::size(width, height)` when both traits are in scope).
    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }
}

impl Styled for SegmentedControl {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl Sizable for SegmentedControl {
    fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for SegmentedControl {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        render_control(
            ControlConfig {
                id: self.id,
                labels: self.labels,
                selected: self.selected,
                on_select: self.on_select,
                focus_handle: self.focus_handle,
                aria_label: self.aria_label,
                size: self.size,
                style: self.style,
            },
            Variant::Segmented,
            cx,
        )
    }
}

fn render_control(config: ControlConfig, variant: Variant, cx: &mut App) -> impl IntoElement {
    let ControlConfig {
        id,
        labels,
        selected,
        on_select,
        focus_handle,
        aria_label,
        size,
        style,
    } = config;

    let theme = *cx.theme();
    let len = labels.len();
    let active = if len == 0 { 0 } else { selected.min(len - 1) };
    let font_size = match size {
        ControlSize::Sm => theme.typography.ui_sm,
        ControlSize::Md => theme.typography.ui_base,
    };
    let horizontal_padding = match size {
        ControlSize::Sm => theme.spacing.sm,
        ControlSize::Md => theme.spacing.md,
    };

    let container_label = aria_label.unwrap_or_else(|| id.clone());
    let root_debug_id = id.clone();
    let mut root = div()
        .id(id.clone())
        .accessibility_id(id.clone())
        .role(Role::TabList)
        .aria_label(container_label)
        .aria_orientation(Orientation::Horizontal)
        .debug_selector(move || format!("{root_debug_id}:root"))
        .flex()
        .flex_row()
        .items_center()
        .gap(theme.spacing.xs)
        .min_h(theme.min_hit_area);

    root = match variant {
        Variant::Tabs => root
            .bg(theme.colors.panel)
            .border_b_1()
            .border_color(theme.colors.line),
        Variant::Segmented => root
            .bg(theme.colors.panel)
            .border_1()
            .border_color(theme.colors.line)
            .rounded_md()
            .p(theme.spacing.xs),
    };

    root = match focus_handle {
        Some(handle) => {
            let handle = handle.tab_stop(true);
            root.track_focus(&handle).tab_index(0)
        }
        None => root.tab_index(0),
    };

    root = root.focus(move |style| {
        style
            .border(theme.focus_ring.width)
            .border_color(theme.focus_ring.color)
    });

    for (index, label) in labels.into_iter().enumerate() {
        let is_selected = len > 0 && index == active;
        let on_select_item = on_select.clone();
        let item_debug_id = id.clone();
        let tab_accessibility_id = SharedString::from(format!("{id}-tab-{index}"));

        let mut item = div()
            .id((id.clone(), index))
            .accessibility_id(tab_accessibility_id)
            .role(Role::Tab)
            .aria_label(label.clone())
            .aria_selected(is_selected)
            .aria_position_in_set(index + 1)
            .aria_size_of_set(len)
            .debug_selector(move || format!("{item_debug_id}:item:{index}"))
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .min_h(theme.min_hit_area)
            .min_w(theme.min_hit_area)
            .px(horizontal_padding)
            .py(theme.spacing.xs)
            .rounded_sm()
            .text_size(font_size)
            .font_weight(if is_selected {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            })
            .cursor_pointer()
            .on_click(move |_event, window, cx| {
                if let Some(callback) = on_select_item.as_ref() {
                    (callback)(index, window, cx);
                }
            })
            .child(label);

        item = match variant {
            Variant::Tabs => item
                .border_b_2()
                .border_color(if is_selected {
                    theme.colors.cyan
                } else {
                    theme.colors.line
                })
                .text_color(if is_selected {
                    theme.colors.cyan
                } else {
                    theme.colors.text
                })
                .bg(if is_selected {
                    theme.colors.selection
                } else {
                    theme.colors.panel_alt
                })
                .hover(move |style| style.bg(theme.colors.selection)),
            Variant::Segmented => item
                .border_1()
                .border_color(if is_selected {
                    theme.colors.cyan
                } else {
                    theme.colors.line
                })
                .text_color(if is_selected {
                    theme.colors.cyan
                } else {
                    theme.colors.text
                })
                .bg(if is_selected {
                    theme.colors.selection
                } else {
                    theme.colors.panel_alt
                })
                .hover(move |style| {
                    style
                        .bg(theme.colors.selection)
                        .border_color(theme.colors.cyan)
                }),
        };

        root = root.child(item);
    }

    let on_select_keys = on_select;
    root = root.on_key_down(move |event, window, cx| {
        if len == 0 || event.keystroke.modifiers.modified() {
            return;
        }
        let target = match event.keystroke.key.as_str() {
            "left" => Some((active + len - 1) % len),
            "right" => Some((active + 1) % len),
            "home" => Some(0),
            "end" => Some(len - 1),
            "enter" | "space" => Some(active),
            _ => None,
        };
        let Some(target) = target else {
            return;
        };
        if let Some(callback) = on_select_keys.as_ref() {
            (callback)(target, window, cx);
        }
        cx.stop_propagation();
    });

    root.style().refine(&style);
    root
}
