//! Reusable, presentation-only modal shell (`ModalWindow`, VIT-184).
//!
//! [`ModalWindow`] renders a full-screen dimmed backdrop and a centered card
//! with header, optional tabs/actions slots and a content slot. It owns no
//! routing, focus-trap or dismiss state: the host decides whether to render the
//! modal and owns the `on_dismiss` callback. For keyboard focus trapping and
//! the AccessKit `modal` flag, the host must keep its own focus handles and
//! AccessKit extras (this crate intentionally does not depend on the desktop
//! AccessKit state machine or i18n).
//!
//! The inner card shields pointer, wheel and pinch events from the world
//! viewport behind it; clicking the dimmed backdrop outside the card invokes
//! `on_dismiss`.
//!
//! Pass a stable [`FocusHandle`] with [`ModalWindow::close_focus`] when the
//! close button should participate in the host's persistent tab order. If no
//! handle is supplied, a transient handle is used for the current frame only.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, FocusHandle, FontWeight, IntoElement, MouseButton, PinchEvent,
    Pixels, RenderOnce, Role, ScrollEvent, SharedString, StyleRefinement, Styled, Window, div, px,
    relative,
};
use gpui::{Div, Stateful};

use crate::theme::ActiveTheme;

/// Opacity of the dimmed backdrop overlay using the `viewport_bg` token.
///
/// Mirrors the desktop `modal_backdrop` (`rgba(0x03070DE6)` ≈ 0.90 alpha)
/// without hardcoding the color itself.
pub const MODAL_BACKDROP_OPACITY: f32 = 0.9;

/// Default maximum card width in logical pixels.
///
/// Design tokens v0 do not define a modal width token; this matches the
/// desktop's medium-dialog proportions and can be overridden with
/// [`ModalWindow::width`].
pub const DEFAULT_MODAL_MAX_WIDTH_PX: f32 = 720.0;

type DismissHandler = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

/// Presentation-only modal shell with backdrop, shield, header and slots.
///
/// The root element is the full-screen backdrop. External [`Styled`] methods
/// refine the backdrop; the card width is controlled by [`ModalWindow::width`].
#[derive(IntoElement)]
pub struct ModalWindow {
    id: SharedString,
    aria_label: SharedString,
    title: Option<SharedString>,
    subtitle: Option<SharedString>,
    tabs: Option<AnyElement>,
    actions: Option<AnyElement>,
    body: Option<AnyElement>,
    on_dismiss: Option<DismissHandler>,
    close_label: SharedString,
    close_focus: Option<FocusHandle>,
    width: Option<Pixels>,
    style: StyleRefinement,
}

impl ModalWindow {
    /// Wrap a host-owned dialog card without adding a second dialog or a
    /// sizing parent. The host can attach its persistent focus handle and
    /// accessibility metadata to the returned backdrop.
    pub fn backdrop(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        card: Stateful<Div>,
        cx: &App,
        dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let card = card
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_scroll(|_: &ScrollEvent, _, cx| cx.stop_propagation())
            .on_pinch(|_: &PinchEvent, _, cx| cx.stop_propagation());
        div()
            .id(id.into())
            .debug_selector(|| "vitagene-modal-backdrop".to_string())
            .occlude()
            .role(Role::Group)
            .aria_label(label.into())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .justify_center()
            .items_center()
            .bg(cx
                .theme()
                .colors
                .viewport_bg
                .opacity(MODAL_BACKDROP_OPACITY))
            .on_click(dismiss)
            .on_scroll(|_: &ScrollEvent, _, cx| cx.stop_propagation())
            .on_pinch(|_: &PinchEvent, _, cx| cx.stop_propagation())
            .child(card)
    }

    /// Create a modal shell with a stable element id and accessible dialog
    /// label.
    pub fn new(id: impl Into<SharedString>, aria_label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            aria_label: aria_label.into(),
            title: None,
            subtitle: None,
            tabs: None,
            actions: None,
            body: None,
            on_dismiss: None,
            close_label: "Close".into(),
            close_focus: None,
            width: None,
            style: StyleRefinement::default(),
        }
    }

    /// Set the visible header title.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Set an optional secondary header line (also exposed as the dialog's
    /// accessible description).
    pub fn subtitle(mut self, subtitle: impl Into<SharedString>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Slot rendered below the header row (typically a tab strip).
    pub fn tabs(mut self, tabs: impl IntoElement) -> Self {
        self.tabs = Some(tabs.into_any_element());
        self
    }

    /// Slot rendered in the header before the close button (typically action
    /// buttons).
    pub fn actions(mut self, actions: impl IntoElement) -> Self {
        self.actions = Some(actions.into_any_element());
        self
    }

    /// Main content slot.
    pub fn body(mut self, body: impl IntoElement) -> Self {
        self.body = Some(body.into_any_element());
        self
    }

    /// Alias for [`ModalWindow::body`].
    pub fn content(self, content: impl IntoElement) -> Self {
        self.body(content)
    }

    /// Callback invoked when the backdrop outside the card is clicked or when
    /// the header close button is activated.
    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }

    /// Accessible label for the close button (defaults to `"Close"`). The
    /// button always displays the `✕` glyph.
    pub fn close_label(mut self, label: impl Into<SharedString>) -> Self {
        self.close_label = label.into();
        self
    }

    /// Stable focus handle for the close button. The host should pass a
    /// handle owned by its focus-trap state so keyboard focus survives frames;
    /// otherwise a transient handle is created for the current frame.
    pub fn close_focus(mut self, focus: FocusHandle) -> Self {
        self.close_focus = Some(focus);
        self
    }

    /// Preferred card width in logical pixels. The card never exceeds 92% of
    /// the viewport width.
    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }
}

impl Styled for ModalWindow {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for ModalWindow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let close_focus = self
            .close_focus
            .clone()
            .unwrap_or_else(|| cx.focus_handle().tab_stop(true));

        // Close button needs the resolved focus handle.
        let close_handler = self.on_dismiss.clone();
        let focus_for_click = close_focus.clone();
        let close_id: SharedString = format!("{}-close", self.id).into();
        let close_button = div()
            .id(close_id)
            .debug_selector(|| "vitagene-modal-close".to_string())
            .role(Role::Button)
            .aria_label(self.close_label.clone())
            .size(theme.min_hit_area)
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme.radii.sm)
            .border_1()
            .border_color(theme.colors.line)
            .bg(theme.colors.panel_alt)
            .text_size(theme.typography.ui_sm)
            .text_color(theme.colors.muted)
            .cursor_pointer()
            .track_focus(&close_focus)
            .hover(|style| {
                style
                    .bg(theme.colors.selection)
                    .border_color(theme.colors.cyan)
                    .text_color(theme.colors.text)
            })
            .active(|style| style.bg(theme.colors.selection))
            .focus(|style| {
                style
                    .border(theme.focus_ring.width)
                    .border_color(theme.focus_ring.color)
                    .text_color(theme.colors.text)
            })
            .on_click(
                move |_event: &ClickEvent, window: &mut Window, cx: &mut App| {
                    focus_for_click.focus(window, cx);
                    if let Some(handler) = close_handler.as_ref() {
                        handler(window, cx);
                    }
                },
            )
            .child("✕");

        // Header row: heading on the left, actions + close on the right.
        let mut heading = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .gap(theme.spacing.xs);
        if let Some(title) = self.title.as_ref() {
            let title_id: SharedString = format!("{}-title", self.id).into();
            heading = heading.child(
                div()
                    .id(title_id)
                    .role(Role::Heading)
                    .aria_label(title.clone())
                    .text_size(theme.typography.ui_lg)
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.colors.text)
                    .child(title.clone()),
            );
        }
        if let Some(subtitle) = self.subtitle.as_ref() {
            heading = heading.child(
                div()
                    .text_size(theme.typography.ui_sm)
                    .text_color(theme.colors.muted)
                    .child(subtitle.clone()),
            );
        }

        let mut trailing = div()
            .flex()
            .items_center()
            .flex_none()
            .gap(theme.spacing.sm);
        if let Some(actions) = self.actions {
            trailing = trailing.child(actions);
        }
        trailing = trailing.child(close_button);

        let mut header = div()
            .flex()
            .flex_col()
            .gap(theme.spacing.sm)
            .px(theme.spacing.md)
            .pt(theme.spacing.md)
            .pb(theme.spacing.sm)
            .border_b_1()
            .border_color(theme.colors.line)
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(theme.spacing.md)
                    .child(heading)
                    .child(trailing),
            );
        if let Some(tabs) = self.tabs {
            header = header.child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme.spacing.sm)
                    .child(tabs),
            );
        }

        // Card: dialog surface, centered by the backdrop and shielded from
        // pointer/wheel/pinch propagation.
        let mut card = div()
            .id(self.id.clone())
            .debug_selector(|| "vitagene-modal-card".to_string())
            .accessibility_id(self.id.clone())
            .role(Role::Dialog)
            .aria_label(self.aria_label.clone())
            .flex()
            .flex_col()
            .max_h(relative(0.92))
            .overflow_hidden()
            .rounded(theme.radii.md)
            .border_1()
            .border_color(theme.colors.line)
            .bg(theme.colors.panel)
            .child(header);
        if let Some(width) = self.width {
            card = card.w(width).max_w(relative(0.92));
        } else {
            card = card.w(relative(0.92)).max_w(px(DEFAULT_MODAL_MAX_WIDTH_PX));
        }

        if let Some(subtitle) = self.subtitle.as_ref() {
            card = card.aria_description(subtitle.clone());
        }
        if let Some(body) = self.body {
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .p(theme.spacing.md)
                    .child(body),
            );
        }

        // Backdrop: full-screen dim overlay, centered card. Clicking outside
        // the card dismisses; wheel/pinch propagation always stops here.
        let backdrop_id: SharedString = format!("{}-backdrop", self.id).into();
        let dismiss_backdrop = self.on_dismiss.clone();
        let mut backdrop = Self::backdrop(
            backdrop_id,
            self.aria_label,
            card,
            cx,
            move |_, window, cx| {
                if let Some(handler) = dismiss_backdrop.as_ref() {
                    handler(window, cx);
                }
            },
        );
        backdrop.style().refine(&self.style);
        backdrop
    }
}
