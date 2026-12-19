//! Button and icon-button primitives.
//!
//! Both are stateless `RenderOnce` components: all data and callbacks arrive via
//! builder methods on every render, and colors/radii/spacing come exclusively
//! from the active [`Theme`](crate::theme::Theme).

use gpui::prelude::*;
use gpui::{
    App, ClickEvent, FocusHandle, Hsla, IntoElement, Pixels, RenderOnce, SharedString,
    StyleRefinement, Styled, Window, div,
};

use crate::primitives::glyph::Glyph;
use crate::primitives::tooltip::attach_tooltip;
use crate::theme::{ActiveTheme, Theme};
use crate::traits::{ControlSize, Disableable, Selectable, Sizable};

/// Visual treatment of a [`Button`] or [`IconButton`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonVariant {
    /// Filled accent action.
    Primary,
    /// Default surface action.
    #[default]
    Secondary,
    /// Quiet borderless action.
    Ghost,
    /// Accent-outlined action.
    Outline,
}

#[derive(Debug, Clone, Copy)]
struct Palette {
    background: Option<Hsla>,
    border: Hsla,
    foreground: Hsla,
    hover_background: Option<Hsla>,
    hover_border: Hsla,
}

fn resolve_palette(
    theme: &Theme,
    variant: ButtonVariant,
    selected: bool,
    disabled: bool,
) -> Palette {
    if disabled {
        let background = match variant {
            ButtonVariant::Ghost => None,
            _ => Some(theme.colors.panel),
        };
        return Palette {
            background,
            border: theme.colors.line,
            foreground: theme.colors.muted,
            hover_background: None,
            hover_border: theme.colors.line,
        };
    }

    if selected {
        return Palette {
            background: Some(theme.colors.selection),
            border: theme.colors.cyan,
            foreground: theme.colors.cyan,
            hover_background: Some(theme.colors.selection),
            hover_border: theme.colors.cyan,
        };
    }

    match variant {
        ButtonVariant::Primary => Palette {
            background: Some(theme.colors.cyan),
            border: theme.colors.cyan,
            foreground: theme.colors.bg,
            hover_background: Some(theme.colors.cyan),
            hover_border: theme.colors.text,
        },
        ButtonVariant::Secondary => Palette {
            background: Some(theme.colors.panel_alt),
            border: theme.colors.line,
            foreground: theme.colors.text,
            hover_background: Some(theme.colors.selection),
            hover_border: theme.colors.cyan,
        },
        ButtonVariant::Ghost => Palette {
            background: None,
            border: theme.colors.line.opacity(0.0),
            foreground: theme.colors.muted,
            hover_background: Some(theme.colors.panel_alt),
            hover_border: theme.colors.line,
        },
        ButtonVariant::Outline => Palette {
            background: None,
            border: theme.colors.cyan,
            foreground: theme.colors.cyan,
            hover_background: Some(theme.colors.selection),
            hover_border: theme.colors.cyan,
        },
    }
}

fn control_metrics(theme: &Theme, size: ControlSize) -> (Pixels, Pixels, Pixels) {
    match size {
        ControlSize::Sm => (
            theme.min_hit_area,
            theme.typography.ui_sm,
            theme.typography.ui_sm,
        ),
        ControlSize::Md => (
            theme.min_hit_area + theme.spacing.sm,
            theme.typography.ui_base,
            theme.typography.ui_base,
        ),
    }
}

/// Return a focus handle that persists across re-renders for the control `id`.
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

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Text button with optional leading glyph and hover tooltip.
#[derive(IntoElement)]
pub struct Button {
    id: SharedString,
    label: SharedString,
    aria_label: Option<SharedString>,
    aria_description: Option<SharedString>,
    variant: ButtonVariant,
    icon: Option<SharedString>,
    tooltip: Option<SharedString>,
    on_click: Option<ClickHandler>,
    disabled: bool,
    selected: bool,
    selectable: bool,
    size: ControlSize,
    style: StyleRefinement,
}

impl Button {
    /// Create a button with a stable element id and visible label.
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            aria_label: None,
            aria_description: None,
            variant: ButtonVariant::default(),
            icon: None,
            tooltip: None,
            on_click: None,
            disabled: false,
            selected: false,
            selectable: false,
            size: ControlSize::default(),
            style: StyleRefinement::default(),
        }
    }

    /// Set the visual variant (defaults to [`ButtonVariant::Secondary`]).
    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Add a leading text/Unicode glyph.
    pub fn icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Attach a hover tooltip (also used as the accessible description).
    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    /// Bind a click callback. Disabled buttons never invoke it.
    pub fn on_click(
        mut self,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(on_click));
        self
    }

    /// Override the accessible label (defaults to the visible label).
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    /// Set an explicit accessible description (defaults to the tooltip text).
    pub fn aria_description(mut self, description: impl Into<SharedString>) -> Self {
        self.aria_description = Some(description.into());
        self
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl Disableable for Button {
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Selectable for Button {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self.selectable = true;
        self
    }
}

impl Sizable for Button {
    fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let palette = resolve_palette(&theme, self.variant, self.selected, self.disabled);
        let (height, font_size, icon_size) = control_metrics(&theme, self.size);
        let focus_handle =
            persistent_focus_handle("vitagene-ui-button-focus", &self.id, window, cx);
        let id = self.id;
        let label = self.label;
        let tooltip = self.tooltip;
        let aria_label = self.aria_label.unwrap_or_else(|| label.clone());
        let aria_description = self.aria_description.or_else(|| tooltip.clone());

        let mut element = div()
            .id(id.clone())
            .accessibility_id(id)
            .role(gpui::Role::Button)
            .aria_label(aria_label)
            .flex()
            .items_center()
            .justify_center()
            .gap(theme.spacing.xs)
            .h(height)
            .min_w(theme.min_hit_area)
            .min_h(theme.min_hit_area)
            .px(theme.spacing.sm)
            .rounded(theme.radii.sm)
            .border_1()
            .border_color(palette.border)
            .text_size(font_size)
            .line_height(font_size * theme.typography.line_height_ratio)
            .text_color(palette.foreground);

        if let Some(background) = palette.background {
            element = element.bg(background);
        }
        if let Some(description) = aria_description {
            element = element.aria_description(description);
        }
        if let Some(icon) = self.icon {
            element = element.child(Glyph::new(icon).size(icon_size).color(palette.foreground));
        }
        element = element.child(label);

        if self.disabled {
            element = element.cursor_not_allowed();
        } else {
            element = element
                .cursor_pointer()
                .track_focus(&focus_handle)
                .focus(move |style| {
                    style
                        .border(theme.focus_ring.width)
                        .border_color(theme.focus_ring.color)
                })
                .hover(move |style| {
                    let mut style = style.border_color(palette.hover_border);
                    if let Some(hover_background) = palette.hover_background {
                        style = style.bg(hover_background);
                    }
                    style
                });
            if self.selectable {
                element = element.aria_toggled(if self.selected {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                });
            }
            if let Some(on_click) = self.on_click {
                let focus_for_click = focus_handle.clone();
                element = element.on_click(move |event, window, cx| {
                    window.focus(&focus_for_click, cx);
                    on_click(event, window, cx);
                });
            }
        }

        element.style().refine(&self.style);

        if let Some(tooltip) = tooltip {
            element = attach_tooltip(element, tooltip);
        }

        element
    }
}

/// Square icon-only button with a mandatory accessible label.
#[derive(IntoElement)]
pub struct IconButton {
    id: SharedString,
    glyph: SharedString,
    aria_label: SharedString,
    aria_description: Option<SharedString>,
    variant: ButtonVariant,
    tooltip: Option<SharedString>,
    on_click: Option<ClickHandler>,
    disabled: bool,
    selected: bool,
    selectable: bool,
    size: ControlSize,
    style: StyleRefinement,
}

impl IconButton {
    /// Create an icon button. `aria_label` is mandatory because the glyph alone
    /// is not a reliable accessible name.
    pub fn new(
        id: impl Into<SharedString>,
        glyph: impl Into<SharedString>,
        aria_label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            glyph: glyph.into(),
            aria_label: aria_label.into(),
            aria_description: None,
            variant: ButtonVariant::Ghost,
            tooltip: None,
            on_click: None,
            disabled: false,
            selected: false,
            selectable: false,
            size: ControlSize::default(),
            style: StyleRefinement::default(),
        }
    }

    /// Set the visual variant (defaults to [`ButtonVariant::Ghost`]).
    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Attach a hover tooltip (also used as the accessible description).
    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    /// Bind a click callback. Disabled buttons never invoke it.
    pub fn on_click(
        mut self,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(on_click));
        self
    }

    /// Set an explicit accessible description (defaults to the tooltip text).
    pub fn aria_description(mut self, description: impl Into<SharedString>) -> Self {
        self.aria_description = Some(description.into());
        self
    }
}

impl Styled for IconButton {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl Disableable for IconButton {
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Selectable for IconButton {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self.selectable = true;
        self
    }
}

impl Sizable for IconButton {
    fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let palette = resolve_palette(&theme, self.variant, self.selected, self.disabled);
        let (side, _font_size, icon_size) = control_metrics(&theme, self.size);
        let focus_handle =
            persistent_focus_handle("vitagene-ui-icon-button-focus", &self.id, window, cx);
        let id = self.id;
        let glyph = self.glyph;
        let tooltip = self.tooltip;
        let aria_description = self.aria_description.or_else(|| tooltip.clone());

        let mut element = div()
            .id(id.clone())
            .accessibility_id(id)
            .role(gpui::Role::Button)
            .aria_label(self.aria_label)
            .flex()
            .items_center()
            .justify_center()
            .w(side)
            .h(side)
            .min_w(theme.min_hit_area)
            .min_h(theme.min_hit_area)
            .rounded(theme.radii.sm)
            .border_1()
            .border_color(palette.border)
            .text_size(icon_size)
            .line_height(icon_size * theme.typography.line_height_ratio)
            .text_color(palette.foreground);

        if let Some(background) = palette.background {
            element = element.bg(background);
        }
        if let Some(description) = aria_description {
            element = element.aria_description(description);
        }
        element = element.child(Glyph::new(glyph).size(icon_size).color(palette.foreground));

        if self.disabled {
            element = element.cursor_not_allowed();
        } else {
            element = element
                .cursor_pointer()
                .track_focus(&focus_handle)
                .focus(move |style| {
                    style
                        .border(theme.focus_ring.width)
                        .border_color(theme.focus_ring.color)
                })
                .hover(move |style| {
                    let mut style = style.border_color(palette.hover_border);
                    if let Some(hover_background) = palette.hover_background {
                        style = style.bg(hover_background);
                    }
                    style
                });
            if self.selectable {
                element = element.aria_toggled(if self.selected {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                });
            }
            if let Some(on_click) = self.on_click {
                let focus_for_click = focus_handle.clone();
                element = element.on_click(move |event, window, cx| {
                    window.focus(&focus_for_click, cx);
                    on_click(event, window, cx);
                });
            }
        }

        element.style().refine(&self.style);

        if let Some(tooltip) = tooltip {
            element = attach_tooltip(element, tooltip);
        }

        element
    }
}
