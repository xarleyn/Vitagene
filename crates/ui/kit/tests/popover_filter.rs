//! GPUI test-support contract tests for `Popover` and `FilterDropdown` (VIT-185).

use gpui::prelude::*;
use gpui::private::serde_json::{self, Value};
use gpui::{
    Context, Entity, Modifiers, Render, Role, TestAppContext, VisualTestContext, Window, div, px,
};
use vitagene_ui_kit::widgets::filter_dropdown::FilterDropdown;
use vitagene_ui_kit::widgets::popover::Popover;

// ---------------------------------------------------------------------------
// Harnesses
// ---------------------------------------------------------------------------

struct PopoverHarness {
    open: bool,
    toggles: usize,
    dismissals: usize,
    content_clicks: usize,
}

impl PopoverHarness {
    fn new() -> Self {
        Self {
            open: false,
            toggles: 0,
            dismissals: 0,
            content_clicks: 0,
        }
    }
}

impl Render for PopoverHarness {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let toggle_view = view.clone();
        let dismiss_view = view.clone();
        let content_view = view.clone();
        div().size_full().p(px(24.0)).child(
            Popover::new("popover-test", "Open filters")
                .open(self.open)
                .content(
                    div()
                        .id("popover-test-content")
                        .debug_selector(|| "popover-test-content".to_string())
                        .role(Role::Button)
                        .aria_label("Filter options")
                        .px(px(12.0))
                        .py(px(8.0))
                        .child("Filter options")
                        .on_click(move |_event, _window, cx| {
                            content_view.update(cx, |this, cx| {
                                this.content_clicks += 1;
                                cx.notify();
                            });
                        }),
                )
                .on_toggle(move |_window, cx| {
                    toggle_view.update(cx, |this, cx| {
                        this.toggles += 1;
                        this.open = !this.open;
                        cx.notify();
                    });
                })
                .on_dismiss(move |_window, cx| {
                    dismiss_view.update(cx, |this, cx| {
                        this.dismissals += 1;
                        this.open = false;
                        cx.notify();
                    });
                }),
        )
    }
}

struct FilterHarness {
    open: bool,
    active_count: usize,
    toggles: usize,
    dismissals: usize,
    resets: usize,
}

impl FilterHarness {
    fn new(active_count: usize) -> Self {
        Self {
            open: false,
            active_count,
            toggles: 0,
            dismissals: 0,
            resets: 0,
        }
    }
}

impl Render for FilterHarness {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let toggle_view = view.clone();
        let dismiss_view = view.clone();
        let reset_view = view.clone();
        div().size_full().p(px(24.0)).child(
            FilterDropdown::new("filters", "Filters")
                .active_count(self.active_count)
                .open(self.open)
                .content(
                    div()
                        .id("filters-content")
                        .debug_selector(|| "filters-content".to_string())
                        .role(Role::Group)
                        .aria_label("Filter options")
                        .child("Life: Any"),
                )
                .on_toggle(move |_window, cx| {
                    toggle_view.update(cx, |this, cx| {
                        this.toggles += 1;
                        this.open = !this.open;
                        cx.notify();
                    });
                })
                .on_dismiss(move |_window, cx| {
                    dismiss_view.update(cx, |this, cx| {
                        this.dismissals += 1;
                        this.open = false;
                        cx.notify();
                    });
                })
                .on_reset(move |_window, cx| {
                    reset_view.update(cx, |this, cx| {
                        this.resets += 1;
                        this.active_count = 0;
                        cx.notify();
                    });
                }),
        )
    }
}

// ---------------------------------------------------------------------------
// GPUI test helpers
// ---------------------------------------------------------------------------

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, app| {
        window.draw(app).clear(app);
    });
    cx.run_until_parked();
}

fn draw_tree(cx: &mut VisualTestContext) -> Value {
    draw(cx);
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

fn normalize_element_id(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("Name(\"")
        && let Some(inner) = rest.strip_suffix("\")")
    {
        return inner.replace("\\\"", "\"");
    }
    if let Some(rest) = raw.strip_prefix("NamedInteger(\"")
        && let Some(inner) = rest.strip_suffix(")")
        && let Some((name, number)) = inner.rsplit_once("\", ")
    {
        return format!("{name}-{number}");
    }
    raw.to_string()
}

fn find_by_id<'a>(tree: &'a Value, needle: &str) -> Option<&'a Value> {
    nodes(tree).values().find(|node| {
        node["element_id"]
            .as_str()
            .map(normalize_element_id)
            .as_deref()
            == Some(needle)
    })
}

fn node_role(node: &Value) -> &str {
    node["aria"]["role"].as_str().unwrap_or("")
}

fn node_label(node: &Value) -> &str {
    node["aria"]["label"].as_str().unwrap_or("")
}

fn node_expanded(node: &Value) -> Option<bool> {
    node["aria"]["expanded"].as_bool()
}

fn assert_focused(tree: &Value, expected_id: &str) {
    let focus = tree["gpui_focus"].as_str().expect("gpui focus present");
    let node = nodes(tree).get(focus).expect("focused node present");
    let element_id = node["element_id"].as_str().map(normalize_element_id);
    assert_eq!(
        element_id.as_deref(),
        Some(expected_id),
        "focused node: {node}"
    );
}

fn click_selector(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug bounds for {selector}"));
    cx.simulate_click(bounds.center(), Modifiers::none());
}

fn click_outside(cx: &mut VisualTestContext) {
    let viewport = cx.update(|window, _| window.viewport_size());
    let point = gpui::point(viewport.width - px(16.0), viewport.height - px(16.0));
    cx.simulate_click(point, Modifiers::none());
}

fn popover_state(
    view: &Entity<PopoverHarness>,
    cx: &mut VisualTestContext,
) -> (bool, usize, usize, usize) {
    cx.update(|_, app| {
        let harness = view.read(app);
        (
            harness.open,
            harness.toggles,
            harness.dismissals,
            harness.content_clicks,
        )
    })
}

fn with_popover_harness(test: impl FnOnce(Entity<PopoverHarness>, &mut VisualTestContext)) {
    let mut app = TestAppContext::single();
    app.update(vitagene_ui_kit::init);
    {
        let (view, cx) = app.add_window_view(|_window, _cx| PopoverHarness::new());
        cx.simulate_accessibility_activation();
        test(view, cx);
    }
    app.update(|cx| cx.shutdown());
}

fn with_filter_harness(
    active_count: usize,
    test: impl FnOnce(Entity<FilterHarness>, &mut VisualTestContext),
) {
    let mut app = TestAppContext::single();
    app.update(vitagene_ui_kit::init);
    {
        let (view, cx) = app.add_window_view(move |_window, _cx| FilterHarness::new(active_count));
        cx.simulate_accessibility_activation();
        test(view, cx);
    }
    app.update(|cx| cx.shutdown());
}

// ---------------------------------------------------------------------------
// Popover tests
// ---------------------------------------------------------------------------

#[test]
fn popover_opens_from_trigger_inside_clicks_do_not_dismiss_and_outside_click_closes() {
    with_popover_harness(|view, cx| {
        let tree = draw_tree(cx);
        let trigger = find_by_id(&tree, "popover-test-trigger").expect("trigger node");
        assert_eq!(node_role(trigger), "Button");
        assert_eq!(node_label(trigger), "Open filters");
        assert_eq!(node_expanded(trigger), Some(false));
        assert!(find_by_id(&tree, "popover-test-panel").is_none());
        assert!(find_by_id(&tree, "popover-test-content").is_none());

        // Initially closed -> click the trigger to open.
        click_selector(cx, "popover-test-trigger");
        assert_eq!(popover_state(&view, cx), (true, 1, 0, 0));

        let tree = draw_tree(cx);
        let trigger = find_by_id(&tree, "popover-test-trigger").expect("trigger node");
        assert_eq!(node_expanded(trigger), Some(true));
        let panel = find_by_id(&tree, "popover-test-panel").expect("panel visible");
        assert_eq!(node_role(panel), "Group");
        assert_eq!(node_label(panel), "Open filters");
        assert!(find_by_id(&tree, "popover-test-content").is_some());
        assert_focused(&tree, "popover-test-panel");

        // Clicking inside the panel invokes content handlers and does not
        // close or dismiss the popover.
        click_selector(cx, "popover-test-content");
        assert_eq!(popover_state(&view, cx), (true, 1, 0, 1));
        let tree = draw_tree(cx);
        assert!(find_by_id(&tree, "popover-test-panel").is_some());
        assert_eq!(
            node_expanded(find_by_id(&tree, "popover-test-trigger").unwrap()),
            Some(true)
        );

        // Clicking outside closes via on_dismiss and returns focus to the trigger.
        click_outside(cx);
        assert_eq!(popover_state(&view, cx), (false, 1, 1, 1));
        let tree = draw_tree(cx);
        let trigger = find_by_id(&tree, "popover-test-trigger").expect("trigger node");
        assert_eq!(node_expanded(trigger), Some(false));
        assert!(find_by_id(&tree, "popover-test-panel").is_none());
        assert!(find_by_id(&tree, "popover-test-content").is_none());
        assert_focused(&tree, "popover-test-trigger");

        // Reopen via the trigger.
        click_selector(cx, "popover-test-trigger");
        assert_eq!(popover_state(&view, cx), (true, 2, 1, 1));
        draw(cx);

        // Clicking the trigger while open dismisses once and the synthesized
        // trigger click is suppressed instead of reopening the popover.
        click_selector(cx, "popover-test-trigger");
        assert_eq!(popover_state(&view, cx), (false, 2, 2, 1));
        let tree = draw_tree(cx);
        let trigger = find_by_id(&tree, "popover-test-trigger").expect("trigger node");
        assert_eq!(node_expanded(trigger), Some(false));
        assert!(find_by_id(&tree, "popover-test-panel").is_none());
    });
}

#[test]
fn popover_escape_closes_and_returns_focus_to_trigger() {
    with_popover_harness(|view, cx| {
        draw(cx);
        click_selector(cx, "popover-test-trigger");
        draw(cx);
        assert_eq!(popover_state(&view, cx), (true, 1, 0, 0));

        // Focus is inside the panel after opening; Escape is dispatched to it.
        cx.simulate_keystrokes("escape");
        assert_eq!(popover_state(&view, cx), (false, 1, 1, 0));

        let tree = draw_tree(cx);
        let trigger = find_by_id(&tree, "popover-test-trigger").expect("trigger node");
        assert_eq!(node_expanded(trigger), Some(false));
        assert!(find_by_id(&tree, "popover-test-panel").is_none());
        assert_focused(&tree, "popover-test-trigger");

        // Escape while closed is ignored.
        cx.simulate_keystrokes("escape");
        assert_eq!(popover_state(&view, cx), (false, 1, 1, 0));
    });
}

// ---------------------------------------------------------------------------
// FilterDropdown tests
// ---------------------------------------------------------------------------

#[test]
fn filter_dropdown_shows_active_count_resets_and_closes_via_popover() {
    with_filter_harness(0, |view, cx| {
        let tree = draw_tree(cx);
        let trigger = find_by_id(&tree, "filters-trigger").expect("trigger node");
        assert_eq!(node_role(trigger), "Button");
        assert_eq!(node_label(trigger), "Filters (0)");
        assert_eq!(node_expanded(trigger), Some(false));
        assert!(find_by_id(&tree, "filters-reset").is_none());

        // Active count is reflected in the accessible/visible trigger label.
        cx.update(|_, app| {
            view.update(app, |this, cx| {
                this.active_count = 2;
                cx.notify();
            });
        });
        let tree = draw_tree(cx);
        let trigger = find_by_id(&tree, "filters-trigger").expect("trigger node");
        assert_eq!(node_label(trigger), "Filters (2)");
        assert_eq!(node_role(trigger), "Button");
        assert_eq!(node_expanded(trigger), Some(false));

        // Open the dropdown through the trigger.
        click_selector(cx, "filters-trigger");
        let state = cx.update(|_, app| {
            let harness = view.read(app);
            (
                harness.open,
                harness.toggles,
                harness.dismissals,
                harness.resets,
            )
        });
        assert_eq!(state, (true, 1, 0, 0));

        let tree = draw_tree(cx);
        let trigger = find_by_id(&tree, "filters-trigger").expect("trigger node");
        assert_eq!(node_label(trigger), "Filters (2)");
        assert_eq!(node_expanded(trigger), Some(true));
        assert!(find_by_id(&tree, "filters-panel").is_some());
        assert!(find_by_id(&tree, "filters-content").is_some());
        let reset = find_by_id(&tree, "filters-reset").expect("reset button visible");
        assert_eq!(node_role(reset), "Button");
        assert_eq!(node_label(reset), "Reset");

        // Reset invokes the callback; the host updates the active count to zero.
        click_selector(cx, "filters-reset");
        let state = cx.update(|_, app| {
            let harness = view.read(app);
            (harness.open, harness.resets, harness.active_count)
        });
        assert_eq!(state, (true, 1, 0));

        let tree = draw_tree(cx);
        let trigger = find_by_id(&tree, "filters-trigger").expect("trigger node");
        assert_eq!(node_label(trigger), "Filters (0)");
        assert_eq!(node_expanded(trigger), Some(true));
        assert!(find_by_id(&tree, "filters-reset").is_some());

        // Focus is on the reset button inside the panel; Escape bubbles to the
        // popover, closes it, and restores focus to the trigger.
        cx.simulate_keystrokes("escape");
        let state = cx.update(|_, app| {
            let harness = view.read(app);
            (harness.open, harness.dismissals, harness.resets)
        });
        assert_eq!(state, (false, 1, 1));

        let tree = draw_tree(cx);
        let trigger = find_by_id(&tree, "filters-trigger").expect("trigger node");
        assert_eq!(node_label(trigger), "Filters (0)");
        assert_eq!(node_expanded(trigger), Some(false));
        assert!(find_by_id(&tree, "filters-panel").is_none());
        assert!(find_by_id(&tree, "filters-reset").is_none());
        assert_focused(&tree, "filters-trigger");
    });
}
