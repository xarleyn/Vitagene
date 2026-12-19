//! GPUI test-support contract tests for `ModalWindow` (VIT-184).

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::private::serde_json::{self, Value};
use gpui::{
    Bounds, Context, Entity, FocusHandle, Modifiers, PinchEvent, Pixels, Point, Render,
    ScrollDelta, ScrollEvent, ScrollSource, TestAppContext, TouchPhase, VisualTestContext, Window,
    div, point, px,
};
use vitagene_ui_kit::layout::modal::ModalWindow;

#[derive(Clone, Default)]
struct Counters {
    dismissals: Rc<Cell<usize>>,
    scrolls: Rc<Cell<usize>>,
    pinches: Rc<Cell<usize>>,
}

struct TestHarness {
    counters: Counters,
    close_focus: FocusHandle,
    modal_open: bool,
}

impl Render for TestHarness {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let scrolls = self.counters.scrolls.clone();
        let pinches = self.counters.pinches.clone();
        let mut root = div()
            .id("world-viewport")
            .relative()
            .size_full()
            .on_scroll(move |_event: &ScrollEvent, _window, _cx| {
                scrolls.set(scrolls.get() + 1);
            })
            .on_pinch(move |_event: &PinchEvent, _window, _cx| {
                pinches.set(pinches.get() + 1);
            });
        if self.modal_open {
            let dismissals = self.counters.dismissals.clone();
            root = root.child(
                ModalWindow::new("vitagene-test-modal", "Test modal dialog")
                    .title("Modal Title")
                    .subtitle("Modal subtitle")
                    .tabs(
                        div()
                            .id("modal-tabs-slot")
                            .role(gpui::Role::Group)
                            .aria_label("Tabs slot content")
                            .child("Tabs slot content"),
                    )
                    .actions(
                        div()
                            .id("modal-actions-slot")
                            .role(gpui::Role::Group)
                            .aria_label("Actions slot content")
                            .child("Actions slot content"),
                    )
                    .body(
                        div()
                            .id("modal-body-slot")
                            .role(gpui::Role::Group)
                            .aria_label("Body slot content")
                            .child("Body slot content"),
                    )
                    .close_focus(self.close_focus.clone())
                    .on_dismiss(move |_window, _app| {
                        dismissals.set(dismissals.get() + 1);
                    }),
            );
        }
        root
    }
}

fn with_harness(test: impl FnOnce(Entity<TestHarness>, Counters, &mut VisualTestContext)) {
    let mut app = TestAppContext::single();
    let counters = Counters::default();
    let view_counters = counters.clone();
    {
        let (view, cx) = app.add_window_view(move |_window, cx| {
            vitagene_ui_kit::init(cx);
            let close_focus = cx.focus_handle();
            TestHarness {
                counters: view_counters,
                close_focus,
                modal_open: true,
            }
        });
        cx.simulate_accessibility_activation();
        test(view, counters, cx);
    }
    app.update(|cx| cx.shutdown());
}

fn draw_view(cx: &mut VisualTestContext) {
    cx.update(|window, app| {
        window.draw(app).clear(app);
    });
    cx.run_until_parked();
}

fn a11y_tree(cx: &mut VisualTestContext) -> Value {
    draw_view(cx);
    let json = cx.update(|window, _| {
        window
            .debug_a11y_tree_json()
            .expect("GPUI accessibility tree captured")
    });
    serde_json::from_str(&json).expect("valid a11y tree JSON")
}

fn nodes(tree: &Value) -> &serde_json::Map<String, Value> {
    tree["nodes"].as_object().expect("nodes object")
}

fn node_role(node: &Value) -> &str {
    node["aria"]["role"].as_str().unwrap_or("")
}

fn node_label(node: &Value) -> &str {
    node["aria"]["label"].as_str().unwrap_or("")
}

fn node_description(node: &Value) -> &str {
    node["aria"]["description"].as_str().unwrap_or("")
}

fn nodes_with_role<'a>(tree: &'a Value, role: &str) -> Vec<&'a Value> {
    nodes(tree)
        .values()
        .filter(|node| node_role(node) == role)
        .collect()
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug bounds for {selector}"))
}

fn backdrop_click_point(cx: &mut VisualTestContext) -> Point<Pixels> {
    let backdrop = bounds(cx, "vitagene-modal-backdrop");
    point(backdrop.origin.x + px(2.0), backdrop.center().y)
}

fn scroll_event(position: Point<Pixels>) -> ScrollEvent {
    ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-24.0))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    }
}

fn pinch_event(position: Point<Pixels>) -> PinchEvent {
    PinchEvent {
        position,
        delta: 0.1,
        modifiers: Modifiers::none(),
        phase: TouchPhase::Moved,
    }
}

#[test]
fn modal_renders_dialog_role_header_slots_and_close_button() {
    with_harness(|_view, _counters, cx| {
        let tree = a11y_tree(cx);

        let dialogs: Vec<&Value> = nodes_with_role(&tree, "Dialog")
            .into_iter()
            .filter(|node| node_label(node) == "Test modal dialog")
            .collect();
        assert_eq!(dialogs.len(), 1, "one labeled Dialog node");
        assert_eq!(
            node_description(dialogs[0]),
            "Modal subtitle",
            "subtitle is exposed as dialog description"
        );

        let close_buttons: Vec<&Value> = nodes_with_role(&tree, "Button")
            .into_iter()
            .filter(|node| node_label(node) == "Close")
            .collect();
        assert_eq!(close_buttons.len(), 1, "one labeled close Button");

        let labels: Vec<&str> = nodes(&tree).values().map(node_label).collect();
        for expected in [
            "Modal Title",
            "Tabs slot content",
            "Actions slot content",
            "Body slot content",
        ] {
            assert!(
                labels.iter().any(|label| label.contains(expected)),
                "a11y tree must expose {expected:?}"
            );
        }

        draw_view(cx);
        let close = bounds(cx, "vitagene-modal-close");
        assert!(
            close.size.width >= px(24.0) && close.size.height >= px(24.0),
            "close button hit area must be at least 24x24, got {:?}",
            close.size
        );
        let card = bounds(cx, "vitagene-modal-card");
        assert!(card.size.width > px(0.0));
        assert!(card.size.height > px(0.0));
    });
}

#[test]
fn clicking_inside_card_does_not_dismiss() {
    with_harness(|_view, counters, cx| {
        draw_view(cx);
        let card = bounds(cx, "vitagene-modal-card");
        cx.simulate_click(card.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            counters.dismissals.get(),
            0,
            "clicks inside the card are shielded from the backdrop"
        );
    });
}

#[test]
fn clicking_backdrop_dismisses() {
    with_harness(|_view, counters, cx| {
        draw_view(cx);
        let point = backdrop_click_point(cx);
        cx.simulate_click(point, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(counters.dismissals.get(), 1, "backdrop click dismisses");
    });
}

#[test]
fn clicking_close_button_invokes_dismiss() {
    with_harness(|_view, counters, cx| {
        draw_view(cx);
        let close = bounds(cx, "vitagene-modal-close");
        cx.simulate_click(close.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            counters.dismissals.get(),
            1,
            "close button invokes on_dismiss exactly once"
        );
    });
}

#[test]
fn scroll_and_pinch_inside_card_do_not_propagate_to_world() {
    with_harness(|view, counters, cx| {
        draw_view(cx);
        let card = bounds(cx, "vitagene-modal-card");
        let card_center = card.center();
        cx.simulate_mouse_move(card_center, None, Modifiers::none());

        cx.simulate_event(scroll_event(card_center));
        cx.simulate_event(pinch_event(card_center));
        assert_eq!(
            counters.scrolls.get(),
            0,
            "scroll inside card must not reach the world viewport"
        );
        assert_eq!(
            counters.pinches.get(),
            0,
            "pinch inside card must not reach the world viewport"
        );

        // The backdrop itself also traps wheel/pinch.
        let outside = backdrop_click_point(cx);
        cx.simulate_mouse_move(outside, None, Modifiers::none());
        cx.simulate_event(scroll_event(outside));
        cx.simulate_event(pinch_event(outside));
        assert_eq!(counters.scrolls.get(), 0);
        assert_eq!(counters.pinches.get(), 0);

        // Sanity check: with the modal closed, the same world viewport does
        // receive scroll/pinch events, so the assertions above are meaningful.
        cx.update(|_window, app| {
            view.update(app, |harness, cx| {
                harness.modal_open = false;
                cx.notify();
            });
        });
        cx.run_until_parked();
        draw_view(cx);
        cx.simulate_mouse_move(card_center, None, Modifiers::none());
        cx.simulate_event(scroll_event(card_center));
        cx.simulate_event(pinch_event(card_center));
        assert_eq!(counters.scrolls.get(), 1);
        assert_eq!(counters.pinches.get(), 1);
    });
}
