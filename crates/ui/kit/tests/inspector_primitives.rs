//! GPUI headless test-support tests for inspector primitives (VIT-199):
//! `InspectorSection`, `KeyValueRow` and `ProgressBar`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::private::serde_json::{self, Value};
use gpui::{
    Context, IntoElement, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, PlatformInput, Render,
    SharedString, Styled, TestAppContext, VisualTestContext, Window, div, prelude::*, px,
};
use vitagene_ui_kit::theme::StatusTone;
use vitagene_ui_kit::{InspectorSection, KeyValueLayout, KeyValueRow, ProgressBar, Selectable};

fn init_app(app: &mut TestAppContext) {
    app.update(vitagene_ui_kit::init);
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, app| {
        window.draw(app).clear(app);
    });
    cx.run_until_parked();
}

fn draw_tree(cx: &mut VisualTestContext) -> Value {
    draw(cx);
    cx.update(|window, _| {
        window
            .debug_a11y_tree_json()
            .expect("GPUI accessibility tree captured")
    })
    .pipe(|json| serde_json::from_str(&json).expect("valid a11y tree JSON"))
}

trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> Pipe for T {}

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

fn focused_node(tree: &Value) -> Option<&Value> {
    let focus = tree["gpui_focus"].as_str()?;
    nodes(tree).get(focus)
}

struct SectionHarness {
    expanded: bool,
    compact: bool,
    events: Rc<RefCell<Vec<bool>>>,
}

impl SectionHarness {
    fn callback(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Fn(bool, &mut Window, &mut gpui::App) + 'static {
        let events = self.events.clone();
        let entity = cx.entity();
        move |next: bool, _window: &mut Window, app: &mut gpui::App| {
            events.borrow_mut().push(next);
            entity.update(app, |this, cx| {
                this.expanded = next;
                cx.notify();
            });
        }
    }
}

impl Render for SectionHarness {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().p(px(8.0)).child(
            InspectorSection::new("section", "Selection", self.expanded)
                .summary("3 rows · E 0.500")
                .description("Section details")
                .state_labels("EXPANDED", "COLLAPSED")
                .compact(self.compact)
                .selected(false)
                .content(div().child("expanded body"))
                .on_toggle(self.callback(cx)),
        )
    }
}

fn with_section(
    expanded: bool,
    compact: bool,
    test: impl FnOnce(gpui::Entity<SectionHarness>, &mut VisualTestContext),
) {
    let mut app = TestAppContext::single();
    init_app(&mut app);
    let events = Rc::new(RefCell::new(Vec::new()));
    {
        let (view, cx) = app.add_window_view(|_window, _cx| SectionHarness {
            expanded,
            compact,
            events: events.clone(),
        });
        cx.simulate_accessibility_activation();
        test(view, cx);
    }
    app.update(|cx| cx.shutdown());
}

fn section_events(view: &gpui::Entity<SectionHarness>, cx: &mut VisualTestContext) -> Vec<bool> {
    cx.update(|_, app| view.read(app).events.borrow().clone())
}

fn section_expanded(view: &gpui::Entity<SectionHarness>, cx: &mut VisualTestContext) -> bool {
    cx.update(|_, app| view.read(app).expanded)
}

/// GPUI synthesizes a keyboard click on the matching key-up, so tests must
/// dispatch the full press/release pair for Enter/Space activation.
fn tap_key(cx: &mut VisualTestContext, key: &str) {
    cx.update(|window, app| {
        let keystroke = Keystroke {
            modifiers: Modifiers::none(),
            key: key.to_string(),
            key_char: None,
        };
        window.dispatch_event(
            PlatformInput::KeyDown(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            }),
            app,
        );
        window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), app);
    });
    cx.run_until_parked();
}

#[test]
fn inspector_section_renders_expanded_state_summary_and_info_tooltip() {
    with_section(true, true, |_view, cx| {
        let tree = draw_tree(cx);
        let header = find_by_element_id(&tree, "section").expect("section header node");
        assert_eq!(node_role(header), "Button");
        assert_eq!(node_label(header), "Selection");
        assert_eq!(header["aria"]["expanded"].as_bool(), Some(true));

        let header_bounds = cx
            .debug_bounds("section:header")
            .expect("section header bounds");
        assert!(header_bounds.size.height >= px(24.0));
        assert!(header_bounds.size.width >= px(24.0));
        assert!(
            cx.debug_bounds("section:summary").is_some(),
            "summary line is rendered"
        );

        let info = find_by_element_id(&tree, "section-info").expect("(i) info node");
        assert_eq!(node_role(info), "Note");
        assert_eq!(node_label(info), "Section details");
        let info_bounds = cx.debug_bounds("section:info").expect("info bounds");
        assert!(info_bounds.size.width >= px(24.0));
        assert!(info_bounds.size.height >= px(24.0));

        cx.simulate_mouse_move(info_bounds.center(), None, Modifiers::none());
        draw(cx);
        cx.dispatcher.advance_clock(Duration::from_millis(600));
        cx.run_until_parked();
        let tree = draw_tree(cx);
        let tooltip = nodes_with_role(&tree, "Tooltip")
            .into_iter()
            .find(|node| node_label(node) == "Section details")
            .expect("(i) hover tooltip renders its description");
        assert_eq!(node_role(tooltip), "Tooltip");
    });
}

#[test]
fn inspector_section_collapsed_state_and_content_visibility() {
    with_section(false, false, |_view, cx| {
        let tree = draw_tree(cx);
        let header = find_by_element_id(&tree, "section").expect("section header node");
        assert_eq!(node_role(header), "Button");
        assert_eq!(node_label(header), "Selection");
        assert_eq!(header["aria"]["expanded"].as_bool(), Some(false));
        assert!(cx.debug_bounds("section:summary").is_some());
    });
}

#[test]
fn inspector_section_click_keyboard_toggle_focus_and_aria() {
    with_section(false, true, |view, cx| {
        draw(cx);
        // Unfocused sections ignore activation keys.
        tap_key(cx, "enter");
        draw(cx);
        assert!(section_events(&view, cx).is_empty());
        assert!(!section_expanded(&view, cx));

        // Reachable through GPUI tab order and keyboard-activatable.
        cx.update(|window, app| window.focus_next(app));
        cx.run_until_parked();
        let tree = draw_tree(cx);
        let focused = focused_node(&tree).expect("section focused via Tab");
        assert_eq!(node_role(focused), "Button");
        assert_eq!(node_label(focused), "Selection");

        tap_key(cx, "enter");
        let tree = draw_tree(cx);
        assert_eq!(section_events(&view, cx), vec![true]);
        assert!(section_expanded(&view, cx));
        assert_eq!(
            find_by_element_id(&tree, "section").unwrap()["aria"]["expanded"].as_bool(),
            Some(true)
        );

        tap_key(cx, "space");
        let tree = draw_tree(cx);
        assert_eq!(section_events(&view, cx), vec![true, false]);
        assert!(!section_expanded(&view, cx));
        assert_eq!(
            find_by_element_id(&tree, "section").unwrap()["aria"]["expanded"].as_bool(),
            Some(false)
        );

        // Pointer click toggles too, focuses the header and keeps aria in sync.
        let bounds = cx.debug_bounds("section:header").expect("header bounds");
        assert!(bounds.size.height >= px(24.0));
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
        let tree = draw_tree(cx);
        assert_eq!(section_events(&view, cx), vec![true, false, true]);
        assert!(section_expanded(&view, cx));
        assert_eq!(
            find_by_element_id(&tree, "section").unwrap()["aria"]["expanded"].as_bool(),
            Some(true)
        );
        let focused = focused_node(&tree).expect("header focused after click");
        assert_eq!(node_role(focused), "Button");
        assert_eq!(node_label(focused), "Selection");
    });
}

struct KeyValueFixture;

impl Render for KeyValueFixture {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let long_value = "VERY_LONG_VALUE_0123456789_ABCDEFGHIJKLMNOPQRSTUVWXYZ_0123456789";
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(8.0))
            .child(
                KeyValueRow::new("Long label", long_value)
                    .id("kv-long")
                    .w(px(140.0)),
            )
            .child(
                KeyValueRow::new("Short", "12345")
                    .id("kv-start")
                    .layout(KeyValueLayout::Start)
                    .key_width(px(64.0))
                    .mono(true),
            )
            .child(
                KeyValueRow::new("Min", "67890")
                    .id("kv-min")
                    .justify_start()
                    .min_key_width(px(80.0))
                    .value_align_right(true),
            )
    }
}

#[test]
fn key_value_row_truncates_long_value_and_shows_full_tooltip() {
    let mut app = TestAppContext::single();
    init_app(&mut app);
    {
        let (_view, cx) = app.add_window_view(|_window, _cx| KeyValueFixture);
        cx.simulate_accessibility_activation();
        let tree = draw_tree(cx);
        let long_value = "VERY_LONG_VALUE_0123456789_ABCDEFGHIJKLMNOPQRSTUVWXYZ_0123456789";

        let row = find_by_element_id(&tree, "kv-long").expect("kv row node");
        assert_eq!(node_role(row), "Group");
        assert_eq!(node_label(row), format!("Long label: {long_value}"));

        let root_bounds = cx.debug_bounds("kv-long:root").expect("row bounds");
        let label_bounds = cx.debug_bounds("kv-long:label").expect("label bounds");
        let value_bounds = cx.debug_bounds("kv-long:value").expect("value bounds");
        assert!(
            root_bounds.size.width <= px(140.0) + px(0.5),
            "row width {} exceeds the requested 140 px",
            root_bounds.size.width
        );
        assert!(
            value_bounds.origin.x + value_bounds.size.width
                <= root_bounds.origin.x + root_bounds.size.width + px(0.5),
            "value must be clipped inside the row: value={:?} root={:?}",
            value_bounds,
            root_bounds
        );
        assert!(
            label_bounds.origin.x + label_bounds.size.width <= value_bounds.origin.x + px(0.5),
            "label and value must not overlap"
        );

        // Full untruncated text is available in the value tooltip.
        cx.simulate_mouse_move(value_bounds.center(), None, Modifiers::none());
        draw(cx);
        cx.dispatcher.advance_clock(Duration::from_millis(600));
        cx.run_until_parked();
        let tree = draw_tree(cx);
        let tooltip = nodes_with_role(&tree, "Tooltip")
            .into_iter()
            .find(|node| node_label(node) == long_value)
            .expect("long value tooltip renders the full text");
        assert_eq!(node_role(tooltip), "Tooltip");

        // Start layout with a fixed key width places the value after the key.
        let start_label = cx
            .debug_bounds("kv-start:label")
            .expect("start label bounds");
        let start_value = cx
            .debug_bounds("kv-start:value")
            .expect("start value bounds");
        assert_eq!(start_label.size.width, px(64.0));
        assert!(start_value.origin.x >= start_label.origin.x + start_label.size.width);

        let min_label = cx.debug_bounds("kv-min:label").expect("min label bounds");
        assert!(min_label.size.width >= px(80.0));
    }
    app.update(|cx| cx.shutdown());
}

struct ProgressFixture;

impl Render for ProgressFixture {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(8.0))
            .child(ProgressBar::new("pbar-neg", -0.25))
            .child(ProgressBar::new("pbar-zero", 0.0))
            .child(
                ProgressBar::new("pbar-half", 0.5)
                    .label("Energy")
                    .value_label("50%")
                    .tone(StatusTone::Warning)
                    .mono(true),
            )
            .child(ProgressBar::new("pbar-one", 1.0))
            .child(ProgressBar::new("pbar-overflow", 2.5))
            .child(ProgressBar::new("pbar-nan", f32::NAN))
    }
}

#[test]
fn progress_bar_clamps_fraction_and_exposes_accessible_value() {
    let mut app = TestAppContext::single();
    init_app(&mut app);
    {
        let (_view, cx) = app.add_window_view(|_window, _cx| ProgressFixture);
        cx.simulate_accessibility_activation();
        let tree = draw_tree(cx);

        for (id, expected) in [
            ("pbar-neg", 0.0),
            ("pbar-zero", 0.0),
            ("pbar-half", 0.5),
            ("pbar-one", 1.0),
            ("pbar-overflow", 1.0),
            ("pbar-nan", 0.0),
        ] {
            let node = find_by_element_id(&tree, id).unwrap_or_else(|| panic!("missing {id}"));
            assert_eq!(node_role(node), "ProgressIndicator", "{id} role");
            assert_eq!(
                node["aria"]["numeric_value"].as_f64(),
                Some(expected),
                "{id} clamped numeric value"
            );
            assert_eq!(node["aria"]["min_numeric_value"].as_f64(), Some(0.0));
            assert_eq!(node["aria"]["max_numeric_value"].as_f64(), Some(1.0));
        }

        let half = find_by_element_id(&tree, "pbar-half").expect("half node");
        assert_eq!(node_label(half), "Energy");
        assert_eq!(half["aria"]["value"].as_str(), Some("50%"));

        let overflow = find_by_element_id(&tree, "pbar-overflow").expect("overflow node");
        assert_eq!(node_label(overflow), "pbar-overflow");
    }
    app.update(|cx| cx.shutdown());
}

#[test]
fn builders_compile_with_shared_strings_and_styled_adapters() {
    let app = TestAppContext::single();
    app.update(|cx| {
        vitagene_ui_kit::init(cx);
        let label: SharedString = SharedString::from("Rows");
        let value: SharedString = SharedString::from("42");
        let _ = InspectorSection::new("id", label.clone(), true)
            .summary(value.clone())
            .description("Help")
            .compact(true)
            .selected(true)
            .state_labels("EXPANDED", "COLLAPSED")
            .tooltip("Hint")
            .aria_label("Accessible")
            .aria_description("Description")
            .on_toggle(|_next, _window, _cx| {})
            .w_full();
        let _ = KeyValueLayout::Start;
        let _ = KeyValueRow::new(label, value)
            .id("kv")
            .justify_start()
            .justify_between()
            .key_width(px(60.0))
            .min_key_width(px(40.0))
            .mono(true)
            .value_align_right(false)
            .tooltip(false)
            .w_full();
        let _ = ProgressBar::new("pbar", 0.5)
            .label("Energy")
            .value_label("0.5")
            .aria_label("Energy level")
            .aria_value("0.5")
            .tone(StatusTone::Positive)
            .mono(true)
            .w_full();
        let _ = Selectable::selected(InspectorSection::new("id2", "Title", false), true);
    });
    app.update(|cx| cx.shutdown());
}
