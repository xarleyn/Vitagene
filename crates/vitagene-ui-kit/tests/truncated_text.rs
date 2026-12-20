//! VIT-200: TruncatedText keeps the full text accessible and in its tooltip.

use std::time::Duration;

use gpui::private::serde_json::{self, Value};
use gpui::{
    Modifiers, Render, TestAppContext, VisualTestContext, Window, div, point, prelude::*, px,
};
use vitagene_ui_kit::primitives::truncated_text::TruncatedText;

const LONG_TEXT: &str =
    "Apply genome draft via Genome Lab with a very long descriptive label that must truncate";

struct Fixture;

impl Render for Fixture {
    fn render(&mut self, _window: &mut Window, _cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .w(px(180.0))
            .child(TruncatedText::new("truncated-row", LONG_TEXT).w_full())
    }
}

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

fn node_role(node: &Value) -> &str {
    node["aria"]["role"].as_str().unwrap_or("")
}

fn node_label(node: &Value) -> &str {
    node["aria"]["label"].as_str().unwrap_or("")
}

#[test]
fn truncated_text_has_full_accessible_label_and_tooltip() {
    let mut app = TestAppContext::single();
    init_app(&mut app);
    {
        let (_view, cx) = app.add_window_view(|_window, _cx| Fixture);
        cx.simulate_accessibility_activation();
        let tree = draw_tree(cx);
        let node = find_by_element_id(&tree, "truncated-row").expect("truncated text a11y node");
        assert_eq!(node_role(node), "Label");
        assert_eq!(node_label(node), LONG_TEXT);

        cx.simulate_mouse_move(point(px(16.0), px(16.0)), None, Modifiers::none());
        let _ = draw_tree(cx);
        cx.dispatcher.advance_clock(Duration::from_millis(600));
        cx.run_until_parked();
        let tree = draw_tree(cx);
        let tooltip = nodes(&tree)
            .values()
            .find(|node| node_role(node) == "Tooltip" && node_label(node) == LONG_TEXT)
            .expect("full text rendered in hover tooltip");
        assert_eq!(node_role(tooltip), "Tooltip");
    }
    app.update(|cx| cx.shutdown());
}

#[test]
fn truncated_text_supports_mono_and_custom_tooltip_text() {
    let mut app = TestAppContext::single();
    init_app(&mut app);
    {
        struct Custom;
        impl Render for Custom {
            fn render(
                &mut self,
                _window: &mut Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                div().w(px(120.0)).child(
                    TruncatedText::new("short", "truncated value")
                        .mono(true)
                        .tooltip_text("full value in tooltip")
                        .w_full(),
                )
            }
        }
        let (_view, cx) = app.add_window_view(|_window, _cx| Custom);
        cx.simulate_accessibility_activation();
        let tree = draw_tree(cx);
        let node = find_by_element_id(&tree, "short").expect("custom truncated text node");
        assert_eq!(node_role(node), "Label");
        assert_eq!(node_label(node), "truncated value");
        assert_eq!(node["aria"]["description"], "full value in tooltip");
    }
    app.update(|cx| cx.shutdown());
}
