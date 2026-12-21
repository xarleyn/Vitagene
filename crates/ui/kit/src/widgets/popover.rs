//! Reusable anchored popover widget (VIT-185).
//!
//! [`Popover`] is a controlled, presentation-only `RenderOnce` component: the
//! host owns the `open` flag and passes [`Popover::open`], [`Popover::on_toggle`]
//! and [`Popover::on_dismiss`] callbacks. It renders a trigger button
//! (`Role::Button`, `aria_expanded`, accessible label) and, while open, a
//! floating panel in a deferred `anchored()` layer above siblings.
//!
//! Interaction contract:
//! - Clicking the trigger invokes `on_toggle` (or `on_dismiss` fallback when
//!   only one callback is supplied). Opening moves focus into the panel so
//!   keyboard users land on the popover content.
//! - Clicking outside the panel invokes `on_dismiss` through
//!   `on_mouse_down_out`; clicks inside the panel do not dismiss it. A click on
//!   the trigger while open is treated as an outside dismissal and the
//!   synthesized trigger click is suppressed so the popup does not reopen.
//! - Pressing `Escape` while focus is on the trigger or inside the panel
//!   dismisses the popover and returns focus to the trigger. As with any GPUI
//!   element listener, there is no window-global shortcut: if the host opens
//!   the popover programmatically while focus is elsewhere, the host should
//!   focus the trigger or the panel for `Escape` to apply.
//! - Focus handles for the trigger and panel are created lazily in keyed
//!   element state derived from the popover id, so they survive frames as long
//!   as the widget is rendered. The trigger participates in the tab order.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    Anchor, AnchoredPositionMode, AnyElement, App, ClickEvent, FocusHandle, IntoElement,
    KeyDownEvent, MouseDownEvent, Pixels, Point, RenderOnce, Role, SharedString, Window, anchored,
    deferred, div, point, px,
};

use crate::theme::ActiveTheme;

/// Deferred paint priority for popovers.
///
/// Higher values draw above regular content and lower-priority floating
/// layers. Consumers that stack their own deferred overlays can compare
/// against this constant.
pub const POPOVER_LAYER_PRIORITY: usize = 100;

/// Fallback minimum panel width in logical pixels.
///
/// Design tokens v0 do not define a popover width token; this keeps narrow
/// content from collapsing into an unreadable strip.
pub const DEFAULT_POPOVER_MIN_WIDTH_PX: f32 = 200.0;

type PopoverCallback = Rc<dyn Fn(&mut Window, &mut App) + 'static>;
type PopoverKeyCallback = Rc<dyn Fn(&KeyDownEvent, &mut Window, &mut App) + 'static>;

struct PopoverState {
    trigger_focus: FocusHandle,
    panel_focus: FocusHandle,
    /// Mouse-down position of the outside click that requested dismissal.
    /// If the trigger click that follows belongs to the same gesture, it is
    /// suppressed instead of toggling the popover back open.
    dismissed_click_down: Option<Point<Pixels>>,
}

fn click_down_position(event: &ClickEvent) -> Option<Point<Pixels>> {
    match event {
        ClickEvent::Mouse(mouse) => Some(mouse.down.position),
        ClickEvent::Keyboard(_) | ClickEvent::Touch(_) => None,
    }
}

/// Controlled anchored popover with an accessible trigger button and a
/// floating panel slot.
///
/// The root is a small relative wrapper around the trigger; the panel is
/// rendered as a deferred local anchor directly below the trigger and snaps
/// to the window with a margin. External [`Styled`] methods are intentionally
/// not forwarded: style the passed content instead.
#[derive(IntoElement)]
pub struct Popover {
    id: SharedString,
    trigger_label: SharedString,
    trigger_content: Option<AnyElement>,
    panel_label: Option<SharedString>,
    content: Option<AnyElement>,
    open: bool,
    focus_handle: Option<FocusHandle>,
    on_toggle: Option<PopoverCallback>,
    on_dismiss: Option<PopoverCallback>,
}

impl Popover {
    /// Create a popover with a stable element id and accessible trigger label.
    ///
    /// By default the trigger shows `trigger_label`; use
    /// [`Popover::trigger_content`] to supply richer trigger contents while
    /// keeping the accessible label explicit.
    pub fn new(id: impl Into<SharedString>, trigger_label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            trigger_label: trigger_label.into(),
            trigger_content: None,
            panel_label: None,
            content: None,
            open: false,
            focus_handle: None,
            on_toggle: None,
            on_dismiss: None,
        }
    }

    /// Supply the focus handle tracked by the trigger button.
    ///
    /// Use this when integrating with a host focus registry or deterministic
    /// tab order. Without it GPUI allocates and persists a handle derived from
    /// the element id; a supplied handle keeps its tab-stop/tab-index state.
    pub fn focus_handle(mut self, focus_handle: FocusHandle) -> Self {
        self.focus_handle = Some(focus_handle);
        self
    }

    /// Override the trigger's visible contents (for example label + badge).
    pub fn trigger_content(mut self, content: impl IntoElement) -> Self {
        self.trigger_content = Some(content.into_any_element());
        self
    }

    /// Set the accessible label of the floating panel group. Defaults to the
    /// trigger label.
    pub fn panel_label(mut self, label: impl Into<SharedString>) -> Self {
        self.panel_label = Some(label.into());
        self
    }

    /// Set the floating panel content.
    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_any_element());
        self
    }

    /// Set whether the panel is currently open.
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// Callback invoked when the trigger is activated.
    pub fn on_toggle(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }

    /// Callback invoked when the popover requests dismissal (outside click or
    /// `Escape`). When omitted, dismissal falls back to [`Popover::on_toggle`].
    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let Popover {
            id,
            trigger_label,
            trigger_content,
            panel_label,
            content,
            open,
            focus_handle,
            on_toggle,
            on_dismiss,
        } = self;

        let state = window.use_keyed_state(
            SharedString::from(format!("{id}-popover-state")),
            cx,
            |_window, cx| PopoverState {
                trigger_focus: cx.focus_handle().tab_stop(true),
                panel_focus: cx.focus_handle(),
                dismissed_click_down: None,
            },
        );
        let (trigger_focus, panel_focus) = {
            let state_ref = state.read(cx);
            (
                focus_handle.unwrap_or_else(|| state_ref.trigger_focus.clone()),
                state_ref.panel_focus.clone(),
            )
        };

        let trigger_id: SharedString = format!("{id}-trigger").into();
        let panel_id: SharedString = format!("{id}-panel").into();
        let trigger_debug = format!("{id}-trigger");
        let panel_debug = format!("{id}-panel");

        // Escape closes only while open and returns focus to the trigger. The
        // same handler is attached to the trigger and the panel so both
        // keyboard paths work (trigger retained focus or focus inside panel).
        let key_handler: PopoverKeyCallback = Rc::new({
            let state = state.clone();
            let trigger_focus = trigger_focus.clone();
            let on_dismiss = on_dismiss.clone();
            let on_toggle = on_toggle.clone();
            move |event: &KeyDownEvent, window: &mut Window, cx: &mut App| {
                if !open || event.keystroke.key != "escape" {
                    return;
                }
                state.update(cx, |state, _| {
                    state.dismissed_click_down = None;
                });
                trigger_focus.focus(window, cx);
                if let Some(handler) = on_dismiss.as_ref() {
                    handler(window, cx);
                } else if let Some(handler) = on_toggle.as_ref() {
                    handler(window, cx);
                }
                cx.stop_propagation();
            }
        });

        let trigger_click = {
            let state = state.clone();
            let trigger_focus = trigger_focus.clone();
            let panel_focus = panel_focus.clone();
            let on_toggle = on_toggle.clone();
            move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
                let suppressed = state.update(cx, |state, _| {
                    match (
                        state.dismissed_click_down.take(),
                        click_down_position(event),
                    ) {
                        (Some(dismissed), Some(down)) => dismissed == down,
                        _ => false,
                    }
                });
                trigger_focus.focus(window, cx);
                if suppressed {
                    return;
                }
                if let Some(handler) = on_toggle.as_ref() {
                    handler(window, cx);
                }
                if open {
                    // Closing from the trigger keeps focus on the trigger.
                    trigger_focus.focus(window, cx);
                } else {
                    // Opening moves focus into the panel so Esc and content
                    // interaction work from the popover layer.
                    panel_focus.focus(window, cx);
                }
            }
        };

        let trigger_key = key_handler.clone();
        let trigger = div()
            .id(trigger_id.clone())
            .debug_selector(move || trigger_debug)
            .accessibility_id(trigger_id)
            .role(Role::Button)
            .aria_label(trigger_label.clone())
            .aria_expanded(open)
            .h(theme.min_hit_area)
            .min_w(theme.min_hit_area)
            .px(theme.spacing.sm)
            .flex()
            .items_center()
            .justify_center()
            .gap(theme.spacing.xs)
            .rounded(theme.radii.sm)
            .border_1()
            .border_color(if open {
                theme.colors.cyan
            } else {
                theme.colors.line
            })
            .bg(theme.colors.panel_alt)
            .text_size(theme.typography.ui_base)
            .text_color(theme.colors.text)
            .cursor_pointer()
            .track_focus(&trigger_focus)
            .hover(move |style| {
                style
                    .bg(theme.colors.selection)
                    .border_color(theme.colors.cyan)
            })
            .active(move |style| style.bg(theme.colors.selection))
            .focus(move |style| {
                style
                    .border(theme.focus_ring.width)
                    .border_color(theme.focus_ring.color)
            })
            .on_click(trigger_click)
            .on_key_down(move |event, window, cx| {
                trigger_key(event, window, cx);
            });

        let trigger = if let Some(trigger_content) = trigger_content {
            trigger.child(trigger_content)
        } else {
            trigger.child(trigger_label.clone())
        };

        let mut root = div().relative().child(trigger);
        if open {
            let dismiss_handler = {
                let state = state.clone();
                let trigger_focus = trigger_focus.clone();
                let on_dismiss = on_dismiss.clone();
                let on_toggle = on_toggle.clone();
                move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                    state.update(cx, |state, _| {
                        state.dismissed_click_down = Some(event.position);
                    });
                    trigger_focus.focus(window, cx);
                    if let Some(handler) = on_dismiss.as_ref() {
                        handler(window, cx);
                    } else if let Some(handler) = on_toggle.as_ref() {
                        handler(window, cx);
                    }
                }
            };
            let panel_key = key_handler.clone();

            let mut panel = div()
                .id(panel_id.clone())
                .debug_selector(move || panel_debug)
                .accessibility_id(panel_id)
                .role(Role::Group)
                .aria_label(panel_label.unwrap_or_else(|| trigger_label.clone()))
                .flex()
                .flex_col()
                .gap(theme.spacing.xs)
                .min_w(px(DEFAULT_POPOVER_MIN_WIDTH_PX))
                .p(theme.spacing.sm)
                .rounded(theme.radii.md)
                .border_1()
                .border_color(theme.colors.line)
                .bg(theme.colors.panel_alt)
                .text_size(theme.typography.ui_base)
                .text_color(theme.colors.text)
                .shadow_lg()
                .occlude()
                .track_focus(&panel_focus)
                .focus(move |style| style.border_color(theme.focus_ring.color))
                .on_key_down(move |event, window, cx| {
                    panel_key(event, window, cx);
                })
                .on_mouse_down_out(dismiss_handler);
            if let Some(content) = content {
                panel = panel.child(content);
            }

            let panel_offset = theme.min_hit_area + theme.spacing.xs;
            root = root.child(
                deferred(
                    anchored()
                        .position_mode(AnchoredPositionMode::Local)
                        .position(point(px(0.0), panel_offset))
                        .anchor(Anchor::TopLeft)
                        .snap_to_window_with_margin(theme.spacing.sm)
                        .child(panel),
                )
                .priority(POPOVER_LAYER_PRIORITY),
            );
        }

        root
    }
}
