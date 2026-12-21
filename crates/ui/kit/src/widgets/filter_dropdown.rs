//! Composite filter dropdown widget (VIT-185).
//!
//! [`FilterDropdown`] is a controlled, presentation-only wrapper around
//! [`Popover`]: it renders a trigger button showing `"<label> (<active_count>)"`
//! (with an accent count badge when filters are active), a content slot, and a
//! `Reset` action button in the popover panel. Labels are caller-supplied so
//! consumers can localize them; no leaderboard, protocol, or i18n dependency is
//! introduced here.
//!
//! The host owns the `open` state, the active filter count and all callbacks
//! ([`FilterDropdown::on_toggle`], [`FilterDropdown::on_dismiss`],
//! [`FilterDropdown::on_reset`]). Clicking `Reset` invokes the callback and
//! leaves the open state to the host (it does not implicitly close the panel).
//! Outside click, trigger click while open, `Escape`, and focus return follow
//! the [`Popover`] contract.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, IntoElement, RenderOnce, Role, SharedString, Window, div};

use crate::theme::ActiveTheme;
use crate::widgets::popover::Popover;

/// Default accessible/visible label for the reset action button.
pub const DEFAULT_RESET_LABEL: &str = "Reset";

type FilterCallback = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

/// Controlled filter dropdown composed from [`Popover`].
#[derive(IntoElement)]
pub struct FilterDropdown {
    id: SharedString,
    label: SharedString,
    active_count: usize,
    reset_label: SharedString,
    content: Option<AnyElement>,
    open: bool,
    on_toggle: Option<FilterCallback>,
    on_dismiss: Option<FilterCallback>,
    on_reset: Option<FilterCallback>,
}

impl FilterDropdown {
    /// Create a filter dropdown with a stable id and localized base label.
    ///
    /// The trigger text and accessible label are rendered as
    /// `"{label} ({active_count})"`; the active count starts at zero.
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            active_count: 0,
            reset_label: DEFAULT_RESET_LABEL.into(),
            content: None,
            open: false,
            on_toggle: None,
            on_dismiss: None,
            on_reset: None,
        }
    }

    /// Set the localized base label (for example `"Filters"`).
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self
    }

    /// Set the number of active filters shown in the trigger count badge.
    pub fn active_count(mut self, count: usize) -> Self {
        self.active_count = count;
        self
    }

    /// Set the localized label of the reset action (defaults to `"Reset"`).
    pub fn reset_label(mut self, label: impl Into<SharedString>) -> Self {
        self.reset_label = label.into();
        self
    }

    /// Set the content slot rendered above the reset action.
    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_any_element());
        self
    }

    /// Set whether the dropdown panel is open.
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// Callback invoked when the trigger is activated.
    pub fn on_toggle(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }

    /// Callback invoked when the dropdown requests dismissal (outside click,
    /// trigger click while open, or `Escape`). Falls back to `on_toggle` in
    /// [`Popover`] when omitted.
    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }

    /// Callback invoked when the `Reset` action button is activated.
    pub fn on_reset(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_reset = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for FilterDropdown {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let FilterDropdown {
            id,
            label,
            active_count,
            reset_label,
            content,
            open,
            on_toggle,
            on_dismiss,
            on_reset,
        } = self;

        let trigger_label: SharedString = format!("{label} ({active_count})").into();

        // Stable focus handle for the reset action while the panel is open.
        let reset_focus = window.use_keyed_state(
            SharedString::from(format!("{id}-reset-focus")),
            cx,
            |_window, cx| cx.focus_handle().tab_stop(true),
        );
        let reset_focus = reset_focus.read(cx).clone();

        let count_badge = div()
            .flex()
            .items_center()
            .justify_center()
            .px(theme.spacing.xs)
            .rounded(theme.radii.sm)
            .text_size(theme.typography.ui_sm)
            .when(active_count > 0, move |this| {
                this.bg(theme.colors.selection)
                    .border_1()
                    .border_color(theme.colors.cyan)
                    .text_color(theme.colors.cyan)
            })
            .when(active_count == 0, move |this| {
                this.text_color(theme.colors.muted)
            })
            .child(format!("({active_count})"));

        let trigger_content = div()
            .flex()
            .items_center()
            .gap(theme.spacing.xs)
            .child(label.clone())
            .child(count_badge);

        let reset_id: SharedString = format!("{id}-reset").into();
        let reset_debug = format!("{id}-reset");
        let reset_handler = on_reset.clone();
        let reset_focus_for_click = reset_focus.clone();
        let reset_button = div()
            .id(reset_id.clone())
            .debug_selector(move || reset_debug)
            .accessibility_id(reset_id)
            .role(Role::Button)
            .aria_label(reset_label.clone())
            .h(theme.min_hit_area)
            .px(theme.spacing.sm)
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme.radii.sm)
            .border_1()
            .border_color(theme.colors.line)
            .bg(theme.colors.panel)
            .text_size(theme.typography.ui_sm)
            .text_color(theme.colors.text)
            .cursor_pointer()
            .track_focus(&reset_focus)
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
            .on_click(
                move |_event: &ClickEvent, window: &mut Window, cx: &mut App| {
                    reset_focus_for_click.focus(window, cx);
                    if let Some(handler) = reset_handler.as_ref() {
                        handler(window, cx);
                    }
                },
            )
            .child(reset_label);

        let mut body = div().flex().flex_col().gap(theme.spacing.sm);
        if let Some(content) = content {
            body = body.child(content);
        }
        body = body.child(div().flex().justify_end().child(reset_button));

        let mut popover = Popover::new(id, trigger_label)
            .trigger_content(trigger_content)
            .panel_label(label)
            .content(body)
            .open(open);
        if let Some(handler) = on_toggle {
            popover = popover.on_toggle(move |window, cx| handler(window, cx));
        }
        if let Some(handler) = on_dismiss {
            popover = popover.on_dismiss(move |window, cx| handler(window, cx));
        }
        popover
    }
}
