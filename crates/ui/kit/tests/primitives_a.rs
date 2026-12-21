//! GPUI headless test-support tests for primitives A (VIT-182):
//! Button, IconButton, Glyph/Icon, Tooltip, Badge/Status/StatusDot.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::private::serde_json::{self, Value};
use gpui::{
    Context, Modifiers, Render, Role, SharedString, TestAppContext, VisualTestContext, Window, div,
    point, prelude::*, px,
};
use vitagene_ui_kit::primitives::button::{Button, ButtonVariant, IconButton};
use vitagene_ui_kit::primitives::glyph::{Glyph, Icon};
use vitagene_ui_kit::primitives::status::{Badge, Status, StatusDot};
use vitagene_ui_kit::primitives::tooltip::{Tooltip, attach_tooltip};
use vitagene_ui_kit::theme::StatusTone;
use vitagene_ui_kit::{ControlSize, Disableable, Selectable, Sizable};

fn init_app(app: &mut TestAppContext) {
    app.update(vitagene_ui_kit::init);
}

fn draw_tree(cx: &mut VisualTestContext) -> Value {
    cx.update(|window, app| {
        window.draw(app).clear(app);
    });
    cx.run_until_parked();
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

fn find_by_element_id<'a>(tree: &'a Value, needle: &str) -> Option<&'a Value> {
    nodes(tree).values().find(|node| {
        node["element_id"]
            .as_str()
            .map(normalize_element_id)
            .as_deref()
            == Some(needle)
    })
}

fn nodes_with_role<'a>(tree: &'a Value, role: &str) -> Vec<&'a Value> {
    nodes(tree)
        .values()
        .filter(|node| node_role(node) == role)
        .collect()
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

fn node_actions(node: &Value) -> Vec<&str> {
    node["aria"]["on_action"]
        .as_array()
        .map(|actions| actions.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

fn focused_node(tree: &Value) -> Option<&Value> {
    let focus = tree["gpui_focus"].as_str()?;
    nodes(tree).get(focus)
}

struct ButtonFixture {
    clicks: Rc<Cell<usize>>,
    disabled: bool,
}

impl Render for ButtonFixture {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let clicks = self.clicks.clone();
        div()
            .size_full()
            .flex()
            .flex_row()
            .items_start()
            .justify_start()
            .child(
                Button::new("run-button", "Run")
                    .variant(ButtonVariant::Primary)
                    .icon("▶")
                    .tooltip("Run the simulation")
                    .on_click(move |_event, _window, _cx| {
                        clicks.set(clicks.get() + 1);
                    })
                    .disabled(self.disabled),
            )
    }
}

#[test]
fn button_renders_a11y_clicks_and_keeps_focus() {
    let mut app = TestAppContext::single();
    init_app(&mut app);
    let clicks = Rc::new(Cell::new(0usize));
    {
        let (_view, cx) = app.add_window_view(|_window, _cx| ButtonFixture {
            clicks: clicks.clone(),
            disabled: false,
        });
        cx.simulate_accessibility_activation();
        let tree = draw_tree(cx);
        let node = find_by_element_id(&tree, "run-button").expect("button a11y node");
        assert_eq!(node_role(node), "Button");
        assert_eq!(node_label(node), "Run");
        assert_eq!(node_description(node), "Run the simulation");
        assert!(node_actions(node).contains(&"Click"));

        cx.simulate_click(point(px(8.0), px(8.0)), Modifiers::none());
        assert_eq!(clicks.get(), 1, "enabled button must invoke on_click");

        let tree = draw_tree(cx);
        let focused = focused_node(&tree).expect("button focused after click");
        assert_eq!(
            focused["element_id"]
                .as_str()
                .map(normalize_element_id)
                .as_deref(),
            Some("run-button"),
            "clicking focuses the button and the focus handle persists across re-renders"
        );
    }
    app.update(|cx| cx.shutdown());
}

#[test]
fn disabled_button_does_not_invoke_on_click() {
    let mut app = TestAppContext::single();
    init_app(&mut app);
    let clicks = Rc::new(Cell::new(0usize));
    {
        let (_view, cx) = app.add_window_view(|_window, _cx| ButtonFixture {
            clicks: clicks.clone(),
            disabled: true,
        });
        cx.simulate_accessibility_activation();
        let tree = draw_tree(cx);
        let node = find_by_element_id(&tree, "run-button").expect("button a11y node");
        assert_eq!(node_role(node), "Button");
        assert_eq!(node_label(node), "Run");
        assert!(
            !node_actions(node).contains(&"Click"),
            "disabled button must not expose a click action"
        );

        cx.simulate_click(point(px(8.0), px(8.0)), Modifiers::none());
        assert_eq!(clicks.get(), 0, "disabled button must not invoke on_click");
        let _ = draw_tree(cx);
        assert_eq!(clicks.get(), 0);
    }
    app.update(|cx| cx.shutdown());
}

struct AllPrimitivesView;

impl Render for AllPrimitivesView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_row()
            .items_start()
            .justify_start()
            .gap(px(8.0))
            .child(Button::new("btn-primary", "Primary").variant(ButtonVariant::Primary))
            .child(Sizable::size(
                Button::new("btn-secondary", "Secondary"),
                ControlSize::Sm,
            ))
            .child(Button::new("btn-ghost", "Ghost").variant(ButtonVariant::Ghost))
            .child(Button::new("btn-outline", "Outline").variant(ButtonVariant::Outline))
            .child(Button::new("btn-selected", "Selected").selected(true))
            .child(Button::new("btn-disabled", "Disabled").disabled(true))
            .child(Sizable::size(
                IconButton::new("icon-settings", "⚙", "Settings")
                    .variant(ButtonVariant::Secondary)
                    .tooltip("Open settings"),
                ControlSize::Sm,
            ))
            .child(Glyph::new("◆").size(px(16.0)))
            .child(Icon::new("◇"))
    }
}

#[test]
fn all_primitives_render_with_registered_theme() {
    let mut app = TestAppContext::single();
    init_app(&mut app);
    {
        let (_view, cx) = app.add_window_view(|_window, _cx| AllPrimitivesView);
        cx.simulate_accessibility_activation();
        let tree = draw_tree(cx);
        for (id, label) in [
            ("btn-primary", "Primary"),
            ("btn-secondary", "Secondary"),
            ("btn-ghost", "Ghost"),
            ("btn-outline", "Outline"),
            ("btn-selected", "Selected"),
            ("btn-disabled", "Disabled"),
            ("icon-settings", "Settings"),
        ] {
            let node = find_by_element_id(&tree, id).unwrap_or_else(|| panic!("node {id}"));
            assert_eq!(node_role(node), "Button");
            assert_eq!(node_label(node), label);
        }
    }
    app.update(|cx| cx.shutdown());
}

struct IconButtonFixture {
    clicks: Rc<Cell<usize>>,
}

impl Render for IconButtonFixture {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let clicks = self.clicks.clone();
        div()
            .size_full()
            .flex()
            .flex_row()
            .items_start()
            .justify_start()
            .child(
                IconButton::new("settings-button", "⚙", "Settings")
                    .tooltip("Open settings")
                    .on_click(move |_event, _window, _cx| {
                        clicks.set(clicks.get() + 1);
                    }),
            )
    }
}

#[test]
fn icon_button_exposes_mandatory_aria_label_and_clicks() {
    let mut app = TestAppContext::single();
    init_app(&mut app);
    let clicks = Rc::new(Cell::new(0usize));
    {
        let (_view, cx) = app.add_window_view(|_window, _cx| IconButtonFixture {
            clicks: clicks.clone(),
        });
        cx.simulate_accessibility_activation();
        let tree = draw_tree(cx);
        let node = find_by_element_id(&tree, "settings-button").expect("icon button a11y node");
        assert_eq!(node_role(node), "Button");
        assert_eq!(node_label(node), "Settings");
        assert_eq!(node_description(node), "Open settings");
        assert!(node_actions(node).contains(&"Click"));

        cx.simulate_click(point(px(8.0), px(8.0)), Modifiers::none());
        assert_eq!(clicks.get(), 1, "icon button must invoke on_click");

        let tree = draw_tree(cx);
        let focused = focused_node(&tree).expect("icon button focused after click");
        assert_eq!(
            focused["element_id"]
                .as_str()
                .map(normalize_element_id)
                .as_deref(),
            Some("settings-button")
        );
    }
    app.update(|cx| cx.shutdown());
}

struct StatusFixture;

impl Render for StatusFixture {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(Badge::new("Beta").tone(StatusTone::Info).glyph("★"))
            .child(Status::new("Nominal").tone(StatusTone::Positive))
            .child(Status::new("Custom").tone(StatusTone::Warning).glyph("!"))
            .child(StatusDot::new("Degraded").tone(StatusTone::Critical))
            .child(Status::new("Neutral"))
    }
}

#[test]
fn badge_status_and_status_dot_render_glyph_label_and_role_status() {
    let mut app = TestAppContext::single();
    init_app(&mut app);
    {
        let (_view, cx) = app.add_window_view(|_window, _cx| StatusFixture);
        cx.simulate_accessibility_activation();
        let tree = draw_tree(cx);
        let statuses = nodes_with_role(&tree, "Status");
        let labels: Vec<&str> = statuses.iter().map(|node| node_label(node)).collect();
        assert!(
            labels
                .iter()
                .any(|label| label.contains("★") && label.contains("Beta")),
            "badge renders glyph + label, got {labels:?}"
        );
        assert!(
            labels
                .iter()
                .any(|label| label.contains('✓') && label.contains("Nominal")),
            "status uses tone default glyph + label, got {labels:?}"
        );
        assert!(
            labels
                .iter()
                .any(|label| label.contains('!') && label.contains("Custom")),
            "status glyph override + label, got {labels:?}"
        );
        assert!(
            labels
                .iter()
                .any(|label| label.contains('●') && label.contains("Degraded")),
            "status dot renders dot + required label, got {labels:?}"
        );
        assert!(
            labels
                .iter()
                .any(|label| label.contains('•') && label.contains("Neutral")),
            "neutral status uses default glyph + label, got {labels:?}"
        );
        assert_eq!(
            statuses.len(),
            5,
            "each status primitive exposes Role::Status"
        );
    }
    app.update(|cx| cx.shutdown());
}

struct TooltipFixture;

impl Render for TooltipFixture {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let target = div()
            .id("tooltip-target")
            .role(Role::Button)
            .aria_label("Tooltip target")
            .w(px(80.0))
            .h(px(32.0))
            .child("hover");
        let target = attach_tooltip(target, "Short hint");
        div()
            .size_full()
            .flex()
            .flex_row()
            .items_start()
            .justify_start()
            .child(target)
    }
}

#[test]
fn tooltip_view_renders_standalone() {
    let mut app = TestAppContext::single();
    init_app(&mut app);
    {
        let (_view, cx) = app.add_window_view(|_window, _cx| Tooltip::new("Standalone hint"));
        cx.simulate_accessibility_activation();
        let tree = draw_tree(cx);
        let tooltip = nodes_with_role(&tree, "Tooltip")
            .into_iter()
            .next()
            .expect("tooltip view a11y node");
        assert_eq!(node_label(tooltip), "Standalone hint");
    }
    app.update(|cx| cx.shutdown());
}

#[test]
fn attach_tooltip_wires_hover_tooltip() {
    let mut app = TestAppContext::single();
    init_app(&mut app);
    {
        let (_view, cx) = app.add_window_view(|_window, _cx| TooltipFixture);
        cx.simulate_accessibility_activation();
        let tree = draw_tree(cx);
        let target = find_by_element_id(&tree, "tooltip-target").expect("tooltip target node");
        assert_eq!(node_role(target), "Button");
        assert_eq!(node_label(target), "Tooltip target");

        cx.simulate_mouse_move(point(px(16.0), px(16.0)), None, Modifiers::none());
        let _ = draw_tree(cx);
        cx.dispatcher.advance_clock(Duration::from_millis(600));
        cx.run_until_parked();
        let tree = draw_tree(cx);
        let tooltip = nodes_with_role(&tree, "Tooltip")
            .into_iter()
            .find(|node| node_label(node) == "Short hint")
            .expect("hovered tooltip view rendered with its text");
        assert_eq!(node_role(tooltip), "Tooltip");
        assert_eq!(node_label(tooltip), "Short hint");
    }
    app.update(|cx| cx.shutdown());
}

#[test]
fn glyph_alias_and_shared_string_builders_compile() {
    let app = TestAppContext::single();
    app.update(|cx| {
        vitagene_ui_kit::init(cx);
        let label: SharedString = SharedString::from("Run");
        let _ = Sizable::size(
            Button::new("id", label)
                .variant(ButtonVariant::Outline)
                .icon("+")
                .tooltip("Hint")
                .aria_label("Accessible")
                .aria_description("Description")
                .selected(true)
                .disabled(false),
            ControlSize::Sm,
        );
        let _ = Sizable::size(
            IconButton::new("icon", "⚙", "Settings")
                .variant(ButtonVariant::Primary)
                .tooltip("Settings")
                .selected(false)
                .disabled(false),
            ControlSize::Md,
        );
        let _: Icon = Glyph::new("◆").size(px(12.0));
        let _ = Badge::new("Tag").tone(StatusTone::Positive).glyph("★");
        let _ = Status::new("Ok").tone(StatusTone::Positive).glyph("✓");
        let _ = StatusDot::new("Down").tone(StatusTone::Critical);
    });
    app.update(|cx| cx.shutdown());
}
