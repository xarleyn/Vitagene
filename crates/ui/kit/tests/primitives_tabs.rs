//! GPUI test-support tests for the controlled `Tabs` and `SegmentedControl`
//! primitives (VIT-183).

use std::cell::RefCell;
use std::rc::Rc;

use gpui::private::serde_json::{self, Value};
use gpui::{
    App, Context, Entity, FocusHandle, IntoElement, Modifiers, ParentElement, Render, SharedString,
    Styled, TestAppContext, VisualTestContext, Window, div, px,
};
use vitagene_ui_kit::primitives::tabs::{SegmentedControl, Tabs};
use vitagene_ui_kit::{ControlSize, Sizable};

#[derive(Clone, Copy)]
enum Kind {
    Tabs,
    Segmented,
}

struct Harness {
    kind: Kind,
    selected: usize,
    events: Rc<RefCell<Vec<usize>>>,
    explicit_focus: bool,
    focus_handle: FocusHandle,
}

impl Harness {
    fn callback(&self, cx: &mut Context<Self>) -> impl Fn(usize, &mut Window, &mut App) + 'static {
        let events = self.events.clone();
        let entity = cx.entity();
        move |index: usize, _window: &mut Window, app: &mut App| {
            events.borrow_mut().push(index);
            entity.update(app, |this, cx| {
                this.selected = index;
                cx.notify();
            });
        }
    }
}

impl Render for Harness {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div().size_full();
        match self.kind {
            Kind::Tabs => {
                let mut tabs =
                    Tabs::new("tabs-test", ["Cells", "Genomes", "Lineages"], self.selected)
                        .aria_label("Sections")
                        .size(ControlSize::Md)
                        .on_select(self.callback(cx));
                if self.explicit_focus {
                    tabs = tabs.focus_handle(self.focus_handle.clone());
                }
                root = root.child(tabs);
            }
            Kind::Segmented => {
                let mut control = SegmentedControl::new(
                    "segmented-test",
                    ["All", "Alive", "Dead"],
                    self.selected,
                )
                .aria_label("Life filter")
                .size(ControlSize::Sm)
                .on_select(self.callback(cx));
                if self.explicit_focus {
                    control = control.focus_handle(self.focus_handle.clone());
                }
                root = root.child(control);
            }
        }
        root
    }
}

fn with_harness(
    kind: Kind,
    selected: usize,
    explicit_focus: bool,
    test: impl FnOnce(Entity<Harness>, &mut VisualTestContext),
) {
    let mut app = TestAppContext::single();
    app.update(vitagene_ui_kit::init);
    let events = Rc::new(RefCell::new(Vec::new()));
    {
        let (view, cx) = app.add_window_view(|_window, cx| Harness {
            kind,
            selected,
            events: events.clone(),
            explicit_focus,
            focus_handle: cx.focus_handle(),
        });
        cx.simulate_accessibility_activation();
        test(view, cx);
    }
    app.update(|cx| cx.shutdown());
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, app| {
        window.draw(app).clear(app);
    });
    cx.run_until_parked();
}

fn draw_tree(cx: &mut VisualTestContext) -> Value {
    draw(cx);
    a11y_tree(cx)
}

fn a11y_tree(cx: &mut VisualTestContext) -> Value {
    let json = cx.update(|window, _| {
        window
            .debug_a11y_tree_json()
            .expect("GPUI accessibility tree captured")
    });
    serde_json::from_str(&json).expect("valid a11y tree JSON")
}

fn events(view: &Entity<Harness>, cx: &mut VisualTestContext) -> Vec<usize> {
    cx.update(|_, app| view.read(app).events.borrow().clone())
}

fn selected(view: &Entity<Harness>, cx: &mut VisualTestContext) -> usize {
    cx.update(|_, app| view.read(app).selected)
}

fn focus_handle(view: &Entity<Harness>, cx: &mut VisualTestContext) -> FocusHandle {
    cx.update(|_, app| view.read(app).focus_handle.clone())
}

fn focus_via_tab_order(cx: &mut VisualTestContext) {
    cx.update(|window, app| window.focus_next(app));
    cx.run_until_parked();
    draw(cx);
}

fn focus_explicit(cx: &mut VisualTestContext, handle: &FocusHandle) {
    cx.update(|window, app| window.focus(handle, app));
    cx.run_until_parked();
    draw(cx);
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

fn node_selected(node: &Value) -> Option<bool> {
    node["aria"]["selected"].as_bool()
}

fn nodes_with_role<'a>(tree: &'a Value, role: &str) -> Vec<&'a Value> {
    nodes(tree)
        .values()
        .filter(|node| node_role(node) == role)
        .collect()
}

fn focused_node(tree: &Value) -> Option<&Value> {
    let focus = tree["gpui_focus"].as_str()?;
    nodes(tree).get(focus)
}

fn assert_role_tabs(tree: &Value, container_label: &str, labels: &[&str], selected_index: usize) {
    let tab_lists = nodes_with_role(tree, "TabList");
    assert_eq!(tab_lists.len(), 1, "expected exactly one TabList");
    assert_eq!(node_label(tab_lists[0]), container_label);

    let tabs = nodes_with_role(tree, "Tab");
    assert_eq!(tabs.len(), labels.len());
    for (index, label) in labels.iter().enumerate() {
        let tab = tabs
            .iter()
            .find(|node| node_label(node) == *label)
            .unwrap_or_else(|| panic!("missing tab node for {label:?}"));
        assert_eq!(
            node_selected(tab),
            Some(index == selected_index),
            "unexpected aria_selected for {label:?} at index {index}"
        );
    }
}

#[test]
fn tabs_render_labels_roles_and_selected_state() {
    with_harness(Kind::Tabs, 1, false, |_view, cx| {
        let tree = draw_tree(cx);
        assert_role_tabs(&tree, "Sections", &["Cells", "Genomes", "Lineages"], 1);
    });
}

#[test]
fn segmented_control_renders_labels_roles_and_selected_state() {
    with_harness(Kind::Segmented, 2, false, |_view, cx| {
        let tree = draw_tree(cx);
        assert_role_tabs(&tree, "Life filter", &["All", "Alive", "Dead"], 2);
    });
}

#[test]
fn tabs_click_invokes_on_select_focuses_control_and_respects_min_hit_area() {
    with_harness(Kind::Tabs, 1, false, |view, cx| {
        draw(cx);
        let bounds = cx
            .debug_bounds("tabs-test:item:2")
            .expect("tab item bounds recorded");
        assert!(
            bounds.size.width >= px(24.0),
            "tab width {} is below 24 px",
            bounds.size.width
        );
        assert!(
            bounds.size.height >= px(24.0),
            "tab height {} is below 24 px",
            bounds.size.height
        );
        let root_bounds = cx
            .debug_bounds("tabs-test:root")
            .expect("tabs root bounds recorded");
        assert!(root_bounds.size.height >= px(24.0));

        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
        let tree = draw_tree(cx);

        assert_eq!(selected(&view, cx), 2);
        assert_eq!(events(&view, cx), vec![2]);
        assert_role_tabs(&tree, "Sections", &["Cells", "Genomes", "Lineages"], 2);

        let focused = focused_node(&tree).expect("control focused after click");
        assert_eq!(node_role(focused), "TabList");
        assert_eq!(node_label(focused), "Sections");
    });
}

#[test]
fn segmented_control_click_invokes_on_select_and_focuses_control() {
    with_harness(Kind::Segmented, 0, false, |view, cx| {
        draw(cx);
        let bounds = cx
            .debug_bounds("segmented-test:item:1")
            .expect("segment bounds recorded");
        assert!(bounds.size.width >= px(24.0));
        assert!(bounds.size.height >= px(24.0));

        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
        let tree = draw_tree(cx);

        assert_eq!(selected(&view, cx), 1);
        assert_eq!(events(&view, cx), vec![1]);
        assert_role_tabs(&tree, "Life filter", &["All", "Alive", "Dead"], 1);

        let focused = focused_node(&tree).expect("control focused after click");
        assert_eq!(node_role(focused), "TabList");
        assert_eq!(node_label(focused), "Life filter");
    });
}

#[test]
fn tabs_keyboard_navigation_uses_fallback_focus_and_tab_order() {
    with_harness(Kind::Tabs, 1, false, |view, cx| {
        let tree = draw_tree(cx);
        assert_role_tabs(&tree, "Sections", &["Cells", "Genomes", "Lineages"], 1);

        // Unfocused controls ignore keys.
        cx.simulate_keystrokes("right");
        draw(cx);
        assert!(events(&view, cx).is_empty());
        assert_eq!(selected(&view, cx), 1);

        // No explicit FocusHandle was supplied: the control is a single tab
        // stop reachable through GPUI tab navigation.
        focus_via_tab_order(cx);
        let tree = draw_tree(cx);
        let focused = focused_node(&tree).expect("control focused via Tab order");
        assert_eq!(node_role(focused), "TabList");
        assert_eq!(node_label(focused), "Sections");

        // Modified keystrokes are ignored.
        cx.simulate_keystrokes("ctrl-right");
        draw(cx);
        assert!(events(&view, cx).is_empty());

        // Right wraps 1 -> 2 -> 0.
        cx.simulate_keystrokes("right");
        draw(cx);
        assert_eq!(selected(&view, cx), 2);
        assert_eq!(events(&view, cx), vec![2]);

        cx.simulate_keystrokes("right");
        draw(cx);
        assert_eq!(selected(&view, cx), 0);
        assert_eq!(events(&view, cx), vec![2, 0]);

        // Left wraps 0 -> 2.
        cx.simulate_keystrokes("left");
        draw(cx);
        assert_eq!(selected(&view, cx), 2);
        assert_eq!(events(&view, cx), vec![2, 0, 2]);

        // Home / End select first / last.
        cx.simulate_keystrokes("home");
        draw(cx);
        assert_eq!(selected(&view, cx), 0);
        assert_eq!(events(&view, cx), vec![2, 0, 2, 0]);

        cx.simulate_keystrokes("end");
        draw(cx);
        assert_eq!(selected(&view, cx), 2);
        assert_eq!(events(&view, cx), vec![2, 0, 2, 0, 2]);

        // Enter / Space activate the selected tab.
        cx.simulate_keystrokes("enter");
        draw(cx);
        assert_eq!(events(&view, cx), vec![2, 0, 2, 0, 2, 2]);

        cx.simulate_keystrokes("space");
        let tree = draw_tree(cx);
        assert_eq!(events(&view, cx), vec![2, 0, 2, 0, 2, 2, 2]);
        assert_eq!(selected(&view, cx), 2);
        assert_role_tabs(&tree, "Sections", &["Cells", "Genomes", "Lineages"], 2);

        let focused = focused_node(&tree).expect("control keeps focus after keys");
        assert_eq!(node_role(focused), "TabList");
        assert_eq!(node_label(focused), "Sections");
    });
}

#[test]
fn segmented_control_keyboard_navigation_uses_explicit_focus_handle() {
    with_harness(Kind::Segmented, 1, true, |view, cx| {
        draw(cx);
        let handle = focus_handle(&view, cx);
        focus_explicit(cx, &handle);

        let tree = draw_tree(cx);
        let focused = focused_node(&tree).expect("explicit focus handle focused");
        assert_eq!(node_role(focused), "TabList");
        assert_eq!(node_label(focused), "Life filter");

        cx.simulate_keystrokes("right");
        draw(cx);
        assert_eq!(selected(&view, cx), 2);
        assert_eq!(events(&view, cx), vec![2]);

        cx.simulate_keystrokes("right");
        draw(cx);
        assert_eq!(selected(&view, cx), 0);
        assert_eq!(events(&view, cx), vec![2, 0]);

        cx.simulate_keystrokes("left");
        draw(cx);
        assert_eq!(selected(&view, cx), 2);
        assert_eq!(events(&view, cx), vec![2, 0, 2]);

        cx.simulate_keystrokes("home");
        draw(cx);
        assert_eq!(selected(&view, cx), 0);
        assert_eq!(events(&view, cx), vec![2, 0, 2, 0]);

        cx.simulate_keystrokes("end");
        draw(cx);
        assert_eq!(selected(&view, cx), 2);
        assert_eq!(events(&view, cx), vec![2, 0, 2, 0, 2]);

        cx.simulate_keystrokes("enter");
        draw(cx);
        assert_eq!(events(&view, cx), vec![2, 0, 2, 0, 2, 2]);

        cx.simulate_keystrokes("space");
        let tree = draw_tree(cx);
        assert_eq!(events(&view, cx), vec![2, 0, 2, 0, 2, 2, 2]);
        assert_eq!(selected(&view, cx), 2);
        assert_role_tabs(&tree, "Life filter", &["All", "Alive", "Dead"], 2);

        let focused = focused_node(&tree).expect("explicit focus persists");
        assert_eq!(node_role(focused), "TabList");
    });
}

#[test]
fn builders_support_styled_and_sizable_adapters() {
    struct BuilderView;

    impl Render for BuilderView {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let labels = vec![SharedString::from("All"), SharedString::from("Alive")];
            let tabs = Sizable::size(
                Tabs::new("styled-tabs", ["Cells", "Genomes"], 0)
                    .on_select(|_index, _window, _app| {}),
                ControlSize::Sm,
            );
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(tabs.w_full().mt_2())
                .child(
                    SegmentedControl::new("styled-segmented", labels, 1)
                        .on_select(|_index, _window, _app| {})
                        .size(ControlSize::Md)
                        .w_full(),
                )
        }
    }

    let mut app = TestAppContext::single();
    app.update(vitagene_ui_kit::init);
    {
        let (view, cx) = app.add_window_view(|_window, _cx| BuilderView);
        let _ = view;
        cx.simulate_accessibility_activation();
        let tree = draw_tree(cx);
        let tab_lists = nodes_with_role(&tree, "TabList");
        assert_eq!(tab_lists.len(), 2);
        assert_eq!(nodes_with_role(&tree, "Tab").len(), 4);
    }
    app.update(|cx| cx.shutdown());
}
