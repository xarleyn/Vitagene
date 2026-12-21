//! GPUI test-support tests for the shared DataTable widget (VIT-186).
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::private::serde_json::{self, Value};
use gpui::{
    App, Context, Entity, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, Pixels, PlatformInput,
    Render, Role, SharedString, TestAppContext, VisualTestContext, Window, div, px,
};
use vitagene_ui_kit::theme::Theme;
use vitagene_ui_kit::widgets::data_table::{
    ColumnAlignment, ColumnDef, DEFAULT_HEADER_HEIGHT_PX, DEFAULT_ROW_HEIGHT_PX, DataTable,
    DataTableCell, DataTableRow, RowTone, SortDirection, SortState, cell_text_style, row_visual,
};

#[derive(Default)]
struct HostState {
    row_count: usize,
    sort: Option<SortState>,
    selected_row: Option<usize>,
    highlight_top: bool,
    built_rows: Vec<usize>,
    built_ranges: Vec<Range<usize>>,
    sort_events: Vec<(usize, SortDirection)>,
    row_clicks: Vec<usize>,
    action_clicks: Vec<usize>,
}

struct TableHost {
    id: SharedString,
    columns: Vec<ColumnDef>,
    state: Rc<RefCell<HostState>>,
    table_height: Pixels,
    show_actions: bool,
}

impl Render for TableHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let (row_count, sort, selected_row, highlight_top) = {
            let state = self.state.borrow();
            (
                state.row_count,
                state.sort,
                state.selected_row,
                state.highlight_top,
            )
        };
        let built_rows_state = self.state.clone();
        let row_builder =
            move |index: usize, _window: &mut Window, _cx: &mut App| -> DataTableRow {
                built_rows_state.borrow_mut().built_rows.push(index);
                DataTableRow::new([
                    DataTableCell::text(format!("row-{index}")),
                    DataTableCell::text(format!("{}", index * 10)),
                    DataTableCell::text("note"),
                ])
            };
        let range_state = self.state.clone();
        let sort_state = self.state.clone();
        let click_state = self.state.clone();
        let mut table = DataTable::new(
            self.id.clone(),
            self.columns.clone(),
            row_count,
            row_builder,
        )
        .row_height(px(DEFAULT_ROW_HEIGHT_PX))
        .sort(sort)
        .selected_row(selected_row)
        .aria_label("Orders")
        .on_sort(move |column, direction, _window, _cx| {
            sort_state
                .borrow_mut()
                .sort_events
                .push((column, direction));
        })
        .on_range_built(move |range| {
            range_state.borrow_mut().built_ranges.push(range);
        })
        .highlight_row(move |index| {
            if highlight_top && index == 0 {
                Some(RowTone::Warning)
            } else {
                None
            }
        })
        .on_row_click(move |index, _window, _cx| {
            click_state.borrow_mut().row_clicks.push(index);
        });
        if self.show_actions {
            let action_state = self.state.clone();
            table = table.row_actions(move |index, _window, _cx| {
                let action_state = action_state.clone();
                div()
                    .id(("orders-action", index))
                    .debug_selector(move || format!("orders-action-{index}"))
                    .role(Role::Button)
                    .aria_label(format!("Action {index}"))
                    .size(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(move |_event, _window, _cx| {
                        action_state.borrow_mut().action_clicks.push(index);
                    })
                    .child("+")
            });
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(table.h(self.table_height))
    }
}

fn with_host(
    columns: Vec<ColumnDef>,
    configure: impl FnOnce(&Rc<RefCell<HostState>>),
    show_actions: bool,
    test: impl FnOnce(Entity<TableHost>, &mut VisualTestContext, Rc<RefCell<HostState>>),
) {
    let mut app = TestAppContext::single();
    app.update(vitagene_ui_kit::init);
    let state = Rc::new(RefCell::new(HostState::default()));
    configure(&state);
    let state_for_view = state.clone();
    {
        let (view, cx) = app.add_window_view(move |_window, _cx| TableHost {
            id: "orders".into(),
            columns,
            state: state_for_view,
            table_height: px(240.0),
            show_actions,
        });
        cx.simulate_accessibility_activation();
        test(view, cx, state);
    }
    app.update(|cx| cx.shutdown());
}

fn draw_tree(view: &Entity<TableHost>, cx: &mut VisualTestContext) -> Value {
    cx.update(|window, app| {
        view.update(app, |_, cx| cx.notify());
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

fn focused_node(tree: &Value) -> Option<&Value> {
    let focus = tree["gpui_focus"].as_str()?;
    nodes(tree).get(focus)
}

fn static_key(value: String) -> &'static str {
    Box::leak(value.into_boxed_str())
}

fn bounds_for(cx: &mut VisualTestContext, selector: &str) -> gpui::Bounds<Pixels> {
    let key = static_key(selector.to_string());
    cx.debug_bounds(key)
        .unwrap_or_else(|| panic!("missing debug bounds for selector {selector}"))
}

fn click_selector(cx: &mut VisualTestContext, selector: &str) {
    let bounds = bounds_for(cx, selector);
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

fn dispatch_key(cx: &mut VisualTestContext, key: &str) {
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

fn sample_columns() -> Vec<ColumnDef> {
    vec![
        ColumnDef::new("Name").width(px(140.0)).sortable(true),
        ColumnDef::new("Score")
            .right_aligned()
            .width(px(96.0))
            .sortable(true),
        ColumnDef::new("Notes").width(px(160.0)),
    ]
}

#[test]
fn data_table_right_columns_use_mono_theme_font_and_left_columns_do_not() {
    let theme = Theme::dark();
    let name = ColumnDef::new("Name").width(px(140.0));
    let score = ColumnDef::new("Score").right_aligned().width(px(96.0));
    let name_style = cell_text_style(&name, &theme);
    let score_style = cell_text_style(&score, &theme);
    assert_eq!(name_style.alignment, ColumnAlignment::Left);
    assert!(!name_style.mono);
    assert_eq!(name_style.font_family, None);
    assert_eq!(score_style.alignment, ColumnAlignment::Right);
    assert!(score_style.mono);
    assert_eq!(score_style.font_family, Some(theme.typography.mono_family));
    assert_eq!(score.text_style(&theme), score_style);
    const {
        assert!(DEFAULT_ROW_HEIGHT_PX >= 24.0);
        assert!(DEFAULT_HEADER_HEIGHT_PX >= 24.0);
    }
}

#[test]
fn data_table_renders_headers_rows_and_accessible_roles() {
    with_host(
        sample_columns(),
        |state| {
            let mut state = state.borrow_mut();
            state.row_count = 3;
            state.selected_row = Some(1);
        },
        false,
        |view, cx, _state| {
            let tree = draw_tree(&view, cx);
            let tables = nodes_with_role(&tree, "Table");
            assert_eq!(tables.len(), 1);
            assert_eq!(node_label(tables[0]), "Orders");
            assert!(
                node_description(tables[0]).contains("3 rows"),
                "table description: {}",
                node_description(tables[0])
            );

            let headers = nodes_with_role(&tree, "ColumnHeader");
            assert_eq!(headers.len(), 3);
            assert!(
                headers
                    .iter()
                    .any(|node| node_label(node) == "Sort by Name")
            );
            assert!(
                headers
                    .iter()
                    .any(|node| node_label(node) == "Sort by Score")
            );
            assert!(headers.iter().any(|node| node_label(node) == "Notes"));
            assert!(headers.iter().any(|node| {
                node_label(node).starts_with("Sort by")
                    && node_description(node) == "Activate to sort"
            }));

            let rows = nodes_with_role(&tree, "Row");
            assert_eq!(rows.len(), 3);
            assert!(rows.iter().any(|node| {
                node_label(node).contains("row-0") && node_label(node).contains("note")
            }));
            let selected = rows
                .iter()
                .find(|node| node_label(node).contains("row-1"))
                .expect("row 1");
            assert_eq!(selected["aria"]["selected"].as_bool(), Some(true));
            assert_eq!(selected["aria"]["row_index"].as_u64(), Some(1));
            let other = rows
                .iter()
                .find(|node| node_label(node).contains("row-2"))
                .expect("row 2");
            assert_eq!(other["aria"]["selected"].as_bool(), Some(false));
        },
    );
}

#[test]
fn data_table_click_sort_emits_column_and_next_direction() {
    with_host(
        sample_columns(),
        |state| {
            let mut state = state.borrow_mut();
            state.row_count = 5;
            state.sort = Some(SortState::new(1, SortDirection::Descending));
        },
        false,
        |view, cx, state| {
            let _ = draw_tree(&view, cx);
            // Clicking the active column toggles its controlled direction.
            click_selector(cx, "orders-header-1");
            assert_eq!(
                state.borrow().sort_events,
                vec![(1, SortDirection::Ascending)]
            );
            // Clicking a different sortable column uses the default direction.
            click_selector(cx, "orders-header-0");
            assert_eq!(
                state.borrow().sort_events.last().copied(),
                Some((0, SortDirection::Ascending))
            );
            // Clicking a non-sortable header emits nothing.
            click_selector(cx, "orders-header-2");
            assert_eq!(state.borrow().sort_events.len(), 2);
            // Controlled state drives the next toggle direction.
            state.borrow_mut().sort = Some(SortState::new(1, SortDirection::Ascending));
            let _ = draw_tree(&view, cx);
            click_selector(cx, "orders-header-1");
            assert_eq!(
                state.borrow().sort_events.last().copied(),
                Some((1, SortDirection::Descending))
            );
        },
    );
}

#[test]
fn data_table_keyboard_activation_focuses_header_and_sorts() {
    with_host(
        sample_columns(),
        |state| {
            let mut state = state.borrow_mut();
            state.row_count = 2;
            state.sort = Some(SortState::new(0, SortDirection::Ascending));
        },
        false,
        |view, cx, state| {
            let _ = draw_tree(&view, cx);
            click_selector(cx, "orders-header-1");
            assert_eq!(
                state.borrow().sort_events,
                vec![(1, SortDirection::Ascending)]
            );

            let tree = draw_tree(&view, cx);
            let focused = focused_node(&tree).expect("focused header");
            assert_eq!(node_role(focused), "ColumnHeader");
            assert!(node_label(focused).contains("Sort by Score"));
            assert_eq!(node_description(focused), "Activate to sort");

            dispatch_key(cx, "enter");
            assert_eq!(state.borrow().sort_events.len(), 2);
            assert_eq!(
                state.borrow().sort_events.last().copied(),
                Some((1, SortDirection::Ascending))
            );

            dispatch_key(cx, "space");
            assert_eq!(state.borrow().sort_events.len(), 3);
            assert_eq!(
                state.borrow().sort_events.last().copied(),
                Some((1, SortDirection::Ascending))
            );

            dispatch_key(cx, "a");
            assert_eq!(state.borrow().sort_events.len(), 3);
        },
    );
}

#[test]
fn data_table_row_states_and_tones_use_theme_tokens() {
    let theme = Theme::dark();
    let even = row_visual(&theme, 0, false, None);
    let odd = row_visual(&theme, 1, false, None);
    assert_eq!(even.background, theme.colors.panel);
    assert_eq!(odd.background, theme.colors.panel_alt);
    assert_ne!(even.background, odd.background);
    assert_eq!(even.accent, theme.colors.line);
    assert_ne!(even.hover_background, even.background);

    let selected = row_visual(&theme, 0, true, None);
    assert_eq!(selected.background, theme.colors.selection);
    assert_eq!(selected.accent, theme.colors.cyan);
    assert_ne!(selected.background, even.background);

    for (tone, expected) in [
        (RowTone::Info, theme.colors.cyan),
        (RowTone::Positive, theme.colors.teal),
        (RowTone::Warning, theme.colors.amber),
        (RowTone::Critical, theme.colors.magenta),
    ] {
        assert_eq!(tone.color(&theme), expected);
        let highlighted = row_visual(&theme, 0, false, Some(tone));
        assert_eq!(highlighted.accent, expected);
        assert_ne!(highlighted.background, even.background);
    }

    with_host(
        sample_columns(),
        |state| {
            let mut state = state.borrow_mut();
            state.row_count = 3;
            state.selected_row = Some(1);
            state.highlight_top = true;
        },
        false,
        |view, cx, _state| {
            let tree = draw_tree(&view, cx);
            let rows = nodes_with_role(&tree, "Row");
            assert_eq!(rows.len(), 3);
            let row_zero = rows
                .iter()
                .find(|node| node_label(node).contains("row-0"))
                .expect("row 0");
            let row_one = rows
                .iter()
                .find(|node| node_label(node).contains("row-1"))
                .expect("row 1");
            assert_eq!(row_zero["aria"]["selected"].as_bool(), Some(false));
            assert_eq!(row_one["aria"]["selected"].as_bool(), Some(true));
        },
    );
}

#[test]
fn data_table_ten_thousand_rows_virtualizes_to_visible_range() {
    with_host(
        sample_columns(),
        |state| state.borrow_mut().row_count = 10_000,
        false,
        |view, cx, state| {
            let tree = draw_tree(&view, cx);
            let built_rows = state.borrow().built_rows.clone();
            let built_ranges = state.borrow().built_ranges.clone();
            assert!(
                !built_rows.is_empty(),
                "row builder must run for visible rows"
            );
            assert!(
                built_rows.len() < 100,
                "expected bounded built rows for 10k rows, got {}",
                built_rows.len()
            );
            assert!(built_rows.iter().all(|index| *index < 10_000));
            assert!(!built_rows.contains(&9_999));
            let last_range = built_ranges.last().cloned().expect("range callback ran");
            assert!(!last_range.is_empty());
            assert!(
                last_range.len() < 100,
                "expected bounded visible range for 10k rows, got {last_range:?}"
            );

            let rows = nodes_with_role(&tree, "Row");
            assert_eq!(rows.len(), last_range.len());
            assert!(rows.len() < 100, "rendered rows: {}", rows.len());
            assert!(
                nodes(&tree).len() < 500,
                "a11y tree should stay bounded, got {} nodes",
                nodes(&tree).len()
            );
            let table = nodes_with_role(&tree, "Table");
            assert_eq!(table.len(), 1);
            assert_eq!(node_label(table[0]), "Orders");
        },
    );
}

#[test]
fn data_table_row_actions_and_row_clicks_are_independent() {
    with_host(
        sample_columns(),
        |state| state.borrow_mut().row_count = 2,
        true,
        |view, cx, state| {
            let tree = draw_tree(&view, cx);
            let buttons = nodes_with_role(&tree, "Button");
            assert!(buttons.iter().any(|node| node_label(node) == "Action 0"));
            assert!(buttons.iter().any(|node| node_label(node) == "Action 1"));

            let row_bounds = bounds_for(cx, "orders-row-1");
            cx.simulate_click(row_bounds.center(), Modifiers::none());
            cx.run_until_parked();
            assert_eq!(state.borrow().row_clicks, vec![1]);

            click_selector(cx, "orders-action-0");
            assert_eq!(state.borrow().action_clicks, vec![0]);
            assert_eq!(state.borrow().row_clicks, vec![1]);
        },
    );
}
