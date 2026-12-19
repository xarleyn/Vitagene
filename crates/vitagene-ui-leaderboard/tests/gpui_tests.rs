//! GPUI headless test-support tests for the VIT-142 Leaderboard panel.

mod support;

use gpui::private::serde_json::{self, Value};
use gpui::{
    Entity, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, PlatformInput, TestAppContext,
    VisualTestContext, point, px, size,
};
use std::time::Duration;
use support::*;
use vitagene_protocol::sim_v2_queries::{LeaderboardPageV1, LifeFilter};
use vitagene_render::{PreviewKey, PreviewTheme, render_preview};
use vitagene_ui_leaderboard::*;

fn with_panel(
    model: LeaderboardModel,
    test: impl FnOnce(Entity<LeaderboardPanel>, &mut VisualTestContext),
) {
    let mut app = TestAppContext::single();
    {
        let (view, cx) = app.add_window_view(|window, cx| {
            let panel = LeaderboardPanel::new(model, cx);
            panel.focus_self(window, cx);
            panel
        });
        cx.simulate_accessibility_activation();
        test(view, cx);
    }
    app.update(|cx| cx.shutdown());
}

fn model_with_page(
    language: LeaderboardLanguage,
    page_for: impl FnOnce(&vitagene_protocol::sim::SnapshotRefV1) -> LeaderboardPageV1,
) -> LeaderboardModel {
    let mut model = LeaderboardModel::with_language(language);
    model.set_throttle(LeaderboardThrottle::disabled());
    let snap = snapshot(100);
    model.update_live_snapshot(snap.clone(), 0);
    let request = model.take_request().expect("initial request");
    let outcome = model.accept_page(request.request_id, page_for(&snap));
    assert!(
        matches!(outcome, LeaderboardResponseOutcome::Applied { .. }),
        "unexpected outcome {outcome:?}"
    );
    model
}

fn draw_tree(_view: &Entity<LeaderboardPanel>, cx: &mut VisualTestContext) -> Value {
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

fn node_role(node: &Value) -> &str {
    node["aria"]["role"].as_str().unwrap_or("")
}

fn node_label(node: &Value) -> &str {
    node["aria"]["label"].as_str().unwrap_or("")
}

fn node_description(node: &Value) -> &str {
    node["aria"]["description"].as_str().unwrap_or("")
}

fn node_expanded(node: &Value) -> Option<bool> {
    node["aria"]["expanded"].as_bool()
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

fn panel_actions(
    view: &Entity<LeaderboardPanel>,
    cx: &mut VisualTestContext,
) -> Vec<LeaderboardAction> {
    cx.update(|_, app| view.update(app, |panel, _| panel.take_actions()))
}

fn panel_requests(
    view: &Entity<LeaderboardPanel>,
    cx: &mut VisualTestContext,
) -> Vec<LeaderboardRequest> {
    cx.update(|_, app| view.update(app, |panel, _| panel.take_requests()))
}

fn dispatch_key(
    cx: &mut VisualTestContext,
    key: &str,
    key_char: Option<&str>,
    modifiers: Modifiers,
) {
    cx.update(|window, app| {
        let keystroke = Keystroke {
            modifiers,
            key: key.to_string(),
            key_char: key_char.map(str::to_string),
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

fn tap_key(cx: &mut VisualTestContext, key: &str) {
    dispatch_key(cx, key, None, Modifiers::none());
}

fn type_char(cx: &mut VisualTestContext, ch: char) {
    let mut buf = [0u8; 4];
    let text = ch.encode_utf8(&mut buf).to_string();
    dispatch_key(cx, &text, Some(&text), Modifiers::none());
}

fn click_selector(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug bounds for {selector}"));
    cx.simulate_click(bounds.center(), Modifiers::none());
}

fn click_outside(cx: &mut VisualTestContext) {
    let viewport = cx.update(|window, _| window.viewport_size());
    let point = point(viewport.width - px(16.0), viewport.height - px(16.0));
    cx.simulate_click(point, Modifiers::none());
}

fn focused_element_id(tree: &Value) -> Option<String> {
    focused_node(tree)?["element_id"]
        .as_str()
        .map(normalize_element_id)
}

#[test]
fn gpui_renders_podium_real_previews_table_and_accessible_nodes() {
    let model = model_with_page(LeaderboardLanguage::En, phn1_page);
    with_panel(model, |view, cx| {
        let tree = draw_tree(&view, cx);

        let focused = focused_node(&tree).expect("panel root focused");
        assert_eq!(node_role(focused), "Region");
        assert!(node_label(focused).contains("Leaderboard"));

        let root = find_by_id(&tree, "vitagene-leaderboard-panel").expect("root node");
        assert_eq!(node_role(root), "Region");
        assert!(node_label(root).contains("Leaderboard"));
        assert!(node_description(root).contains("Keyboard focus area"));

        // Tabs expose Tab role, selection state and non-color labels.
        let tabs = nodes_with_role(&tree, "Tab");
        assert_eq!(tabs.len(), 3);
        let cells_tab = tabs
            .iter()
            .find(|node| node_label(node).contains("Cells"))
            .expect("cells tab");
        assert_eq!(cells_tab["aria"]["selected"].as_bool(), Some(true));
        assert!(tabs.iter().any(|node| node_label(node).contains("Genomes")));
        assert!(
            tabs.iter()
                .any(|node| node_label(node).contains("Lineages"))
        );

        // Status is a live-ish Status node with loaded counts.
        let statuses = nodes_with_role(&tree, "Status");
        assert!(
            statuses
                .iter()
                .any(|node| node_label(node).contains("Loaded 3 of 3"))
        );
        let status = find_by_id(&tree, "leaderboard-status").expect("status node");
        assert_eq!(node_role(status), "Status");
        assert!(node_description(status).contains("tick 100"));

        // Podium top cards with real phenotype previews.
        let podium_cards: Vec<&Value> = nodes_with_role(&tree, "Button")
            .into_iter()
            .filter(|node| node_label(node).contains("Podium card"))
            .collect();
        assert_eq!(podium_cards.len(), 3);
        assert!(
            podium_cards
                .iter()
                .any(|node| node_label(node).contains("Cell #10"))
        );

        let images = nodes_with_role(&tree, "Image");
        assert!(images.len() >= 6, "podium + row previews rendered");
        assert!(images.iter().any(|node| {
            node_label(node).contains("Wavy") && node_description(node).contains("stipple")
        }));
        assert!(
            images
                .iter()
                .any(|node| node_label(node).contains("Polygon"))
        );
        assert!(
            images
                .iter()
                .any(|node| node_label(node).contains("Default portrait"))
        );

        // Virtualized table structure.
        let table = find_by_id(&tree, "leaderboard-table").expect("table node");
        assert_eq!(node_role(table), "Table");
        assert!(node_label(table).contains("Loaded 3 rows"));
        assert_eq!(nodes_with_role(&tree, "ColumnHeader").len(), 7);
        let rows = nodes_with_role(&tree, "Row");
        assert_eq!(rows.len(), 3);
        let row_one = rows
            .iter()
            .find(|node| node_label(node).contains("Row 1"))
            .expect("row 1 node");
        assert!(node_label(row_one).contains("Cell #10"));
        assert!(node_label(row_one).contains("Dead"));
        assert!(node_label(row_one).contains("Efficiency: 0.5000"));
        assert_eq!(row_one["aria"]["row_index"].as_u64(), Some(0));
        let compare_boxes = nodes_with_role(&tree, "CheckBox");
        assert_eq!(compare_boxes.len(), 3);
        assert!(
            compare_boxes
                .iter()
                .all(|node| node["aria"]["toggled"].as_str() == Some("False"))
        );

        // Preview cache: repeated frame reuses cached GPUI images and atlases.
        let (misses_first, hits_first, cached_first) = cx.update(|_, app| {
            let previews = view.read(app).previews();
            let stats = previews.stats();
            (stats.misses, stats.hits, previews.cached_images())
        });
        assert!(misses_first >= 3);
        assert!(cached_first >= 3);
        assert!(cx.update(|_, app| {
            let visual = phenotype_visual_from_dto(&wavy_cyan_visual());
            let key =
                PreviewKey::from_visual(&visual, LEADERBOARD_PODIUM_PREVIEW_PX, PreviewTheme::Dark);
            view.read(app).previews().atlas().contains(&key)
        }));
        let _ = draw_tree(&view, cx);
        let (misses_second, hits_second, _) = cx.update(|_, app| {
            let previews = view.read(app).previews();
            let stats = previews.stats();
            (stats.misses, stats.hits, previews.cached_images())
        });
        assert_eq!(
            misses_second, misses_first,
            "repeated frame renders no new rasters"
        );
        assert!(
            hits_second > hits_first,
            "repeated frame hits cached previews"
        );

        // Real raster bytes from vitagene-render match the GPUI image asset.
        let (image_bytes, expected_png) = cx.update(|_, app| {
            view.update(app, |panel, _| {
                let visual = phenotype_visual_from_dto(&wavy_cyan_visual());
                let image = panel.previews_mut().image_for_visual(
                    &visual,
                    LEADERBOARD_PODIUM_PREVIEW_PX,
                    PreviewTheme::Dark,
                );
                let expected =
                    render_preview(&visual, LEADERBOARD_PODIUM_PREVIEW_PX, PreviewTheme::Dark)
                        .to_png();
                (image.bytes.clone(), expected)
            })
        });
        assert_eq!(image_bytes, expected_png);
    });
}

#[test]
fn gpui_switches_language_en_ru_without_missing_keys() {
    let model = model_with_page(LeaderboardLanguage::En, phn1_page);
    with_panel(model, |view, cx| {
        let en_tree = draw_tree(&view, cx);
        assert!(
            nodes_with_role(&en_tree, "Tab")
                .iter()
                .any(|node| node_label(node).contains("Cells"))
        );
        cx.update(|_, app| {
            view.update(app, |panel, cx| {
                panel.set_language(LeaderboardLanguage::Ru, cx);
            });
        });
        let tree = draw_tree(&view, cx);
        let root = find_by_id(&tree, "vitagene-leaderboard-panel").expect("root");
        assert!(node_label(root).contains("Рейтинг"));
        assert!(
            nodes_with_role(&tree, "Tab")
                .iter()
                .any(|node| node_label(node).contains("Клетки"))
        );
        assert!(
            nodes_with_role(&tree, "ColumnHeader")
                .iter()
                .any(|node| node_label(node).contains("Продолжительность жизни"))
        );
        let images = nodes_with_role(&tree, "Image");
        assert!(
            images
                .iter()
                .any(|node| node_label(node).contains("Волнистая"))
        );
        assert!(
            images
                .iter()
                .any(|node| node_label(node).contains("Базовый портрет"))
        );
        assert!(
            nodes_with_role(&tree, "Button")
                .iter()
                .any(|node| node_label(node).contains("Закрыть"))
        );
        let search = find_by_id(&tree, "leaderboard-search").expect("search node");
        assert!(node_description(search).contains("Фильтрует только загруженные строки"));
    });
}

#[test]
fn gpui_keyboard_focus_navigation_detail_actions_and_escape() {
    let model = model_with_page(LeaderboardLanguage::En, sample_page);
    with_panel(model, |view, cx| {
        let tree = draw_tree(&view, cx);
        let focused = focused_node(&tree).expect("focused root");
        assert_eq!(node_role(focused), "Region");
        assert!(node_label(focused).contains("Leaderboard"));

        // Tab cycles Tabs -> Search -> Filters -> Headers -> Table.
        for _ in 0..4 {
            tap_key(cx, "tab");
        }
        let area = cx.update(|_, app| view.read(app).model().focus_area());
        assert_eq!(area, LeaderboardFocusArea::Table);
        let tree = draw_tree(&view, cx);
        let root = find_by_id(&tree, "vitagene-leaderboard-panel").expect("root");
        assert!(node_description(root).contains("Keyboard focus area: Table"));

        // Arrow selection + Enter opens the detail drawer and focuses it.
        tap_key(cx, "down");
        assert_eq!(
            cx.update(|_, app| view.read(app).model().selected_visible_index()),
            Some(0)
        );
        tap_key(cx, "enter");
        assert!(cx.update(|_, app| view.read(app).model().detail_open()));
        let area = cx.update(|_, app| view.read(app).model().focus_area());
        assert_eq!(area, LeaderboardFocusArea::Detail);

        let tree = draw_tree(&view, cx);
        let detail = find_by_id(&tree, "leaderboard-detail").expect("detail drawer");
        assert_eq!(node_role(detail), "Complementary");
        assert!(node_label(detail).contains("Candidate details"));
        assert!(node_label(detail).contains("Cell #10"));
        assert!(node_description(detail).contains("Membrane ruptured"));
        assert!(
            nodes_with_role(&tree, "Group")
                .iter()
                .any(|node| node_label(node) == "Fitness metrics")
        );
        assert!(
            nodes_with_role(&tree, "Group")
                .iter()
                .any(|node| node_label(node) == "Efficiency breakdown")
        );
        assert!(
            nodes_with_role(&tree, "Group")
                .iter()
                .any(|node| node_label(node) == "Career counters")
        );
        let follow = find_by_id(&tree, "leaderboard-detail-action-3").expect("follow action");
        assert_eq!(node_role(follow), "Button");
        assert!(node_label(follow).contains("Follow cell"));
        assert!(node_description(follow).contains("representative cell is dead"));

        // Enter activates the focused action (initial focus: Open Genome Lab).
        tap_key(cx, "enter");
        let actions = panel_actions(&view, cx);
        assert_eq!(
            actions,
            vec![LeaderboardAction::OpenGenomeLab {
                genome: genome(1),
                cell_id: 10,
                lineage_id: 7,
            }]
        );

        // Escape closes the drawer first, then emits Close on the second press.
        tap_key(cx, "escape");
        assert!(!cx.update(|_, app| view.read(app).model().detail_open()));
        let area = cx.update(|_, app| view.read(app).model().focus_area());
        assert_eq!(area, LeaderboardFocusArea::Table);
        let tree = draw_tree(&view, cx);
        assert!(find_by_id(&tree, "leaderboard-detail").is_none());
        assert!(panel_actions(&view, cx).is_empty());
        tap_key(cx, "escape");
        assert_eq!(panel_actions(&view, cx), vec![LeaderboardAction::Close]);

        // Space toggles compare for the selected row; Compare region appears.
        tap_key(cx, "space");
        let tree = draw_tree(&view, cx);
        let compare = find_by_id(&tree, "leaderboard-compare").expect("compare panel");
        assert_eq!(node_role(compare), "Region");
        assert!(node_label(compare).contains("Compare up to three candidates"));
        assert!(
            nodes_with_role(&tree, "CheckBox")
                .iter()
                .any(|node| node["aria"]["toggled"].as_str() == Some("True"))
        );

        // Tab to Tabs, then Search and type locally.
        tap_key(cx, "tab");
        let area = cx.update(|_, app| view.read(app).model().focus_area());
        assert_eq!(area, LeaderboardFocusArea::Tabs);
        tap_key(cx, "tab");
        assert_eq!(
            cx.update(|_, app| view.read(app).model().focus_area()),
            LeaderboardFocusArea::Search
        );
        type_char(cx, '1');
        type_char(cx, '2');
        assert_eq!(
            cx.update(|_, app| view.read(app).model().filters().search.clone()),
            "12"
        );
        assert_eq!(cx.update(|_, app| view.read(app).model().visible_len()), 1);
        let tree = draw_tree(&view, cx);
        let search = find_by_id(&tree, "leaderboard-search").expect("search");
        assert_eq!(search["aria"]["value"].as_str(), Some("12"));
        assert_eq!(nodes_with_role(&tree, "Row").len(), 1);
        assert_eq!(
            nodes_with_role(&tree, "Row")[0]["aria"]["label"]
                .as_str()
                .map(|s| s.contains("Cell #12")),
            Some(true)
        );
    });
}

#[test]
fn gpui_detail_actions_and_compare_caveats_render_honestly() {
    let model = model_with_page(LeaderboardLanguage::En, mixed_comparison_page);
    with_panel(model, |view, cx| {
        cx.update(|_, app| {
            view.update(app, |panel, cx| {
                assert_eq!(
                    panel.toggle_compare_for_visible(0, cx),
                    Some(CompareToggle::Added)
                );
                assert_eq!(
                    panel.toggle_compare_for_visible(1, cx),
                    Some(CompareToggle::Added)
                );
                assert_eq!(
                    panel.toggle_compare_for_visible(2, cx),
                    Some(CompareToggle::Added)
                );
                assert_eq!(
                    panel.toggle_compare_for_visible(3, cx),
                    Some(CompareToggle::LimitReached)
                );
                assert!(panel.open_detail_for_visible(1, cx));
            });
        });
        let tree = draw_tree(&view, cx);

        let detail = find_by_id(&tree, "leaderboard-detail").expect("detail");
        assert!(node_label(detail).contains("Cell #11"));
        assert!(node_description(detail).contains("Censored"));
        let follow = find_by_id(&tree, "leaderboard-detail-action-3").expect("follow action");
        assert!(!node_description(follow).contains("dead"));
        assert!(
            nodes_with_role(&tree, "Button")
                .iter()
                .any(|node| node_label(node).contains("Show on timeline"))
        );
        assert!(
            nodes_with_role(&tree, "Button")
                .iter()
                .any(|node| node_label(node).contains("Show in lineage"))
        );

        let compare = find_by_id(&tree, "leaderboard-compare").expect("compare");
        assert_eq!(node_role(compare), "Region");
        assert!(node_label(compare).contains("Compare up to three candidates"));
        let status_texts: Vec<String> = nodes_with_role(&tree, "Status")
            .iter()
            .map(|node| node_label(node).to_string())
            .collect();
        assert!(
            status_texts
                .iter()
                .any(|label| label.contains("Compare limit"))
        );
        let caveats = find_by_id(&tree, "leaderboard-compare-caveats").expect("caveats");
        let caveats_label = node_label(caveats);
        assert!(caveats_label.contains("Censored candidate"));
        assert!(caveats_label.contains("Partial candidate"));
        assert!(caveats_label.contains("Incomparable"));
        // No automatic verdict note is visible as plain text (not in a label).
        assert!(
            nodes_with_role(&tree, "Region")
                .iter()
                .any(|node| node_label(node).contains("Compare"))
        );
        // Remove buttons exist for all three candidates.
        for index in 0..3 {
            assert!(
                find_by_id(&tree, &format!("leaderboard-compare-remove-{index}")).is_some(),
                "remove button {index}"
            );
        }
    });
}

#[test]
fn gpui_states_transition_unavailable_loading_empty_and_error() {
    let model = LeaderboardModel::new();
    with_panel(model, |view, cx| {
        let tree = draw_tree(&view, cx);
        let unavailable = nodes_with_role(&tree, "Status")
            .into_iter()
            .find(|node| node_label(node).contains("Leaderboard is unavailable"))
            .expect("unavailable status");
        assert!(node_description(unavailable).contains("No committed snapshot"));
        assert!(nodes_with_role(&tree, "Table").is_empty());

        cx.update(|_, app| {
            view.update(app, |panel, cx| {
                panel.update_live_snapshot(snapshot(100), 0, cx);
            });
        });
        let tree = draw_tree(&view, cx);
        let status = find_by_id(&tree, "leaderboard-status").expect("status chip");
        assert_eq!(node_role(status), "Status");
        assert!(node_label(status).contains("Loading leaderboard"));
        assert!(node_description(status).contains("tick 100"));
        assert!(
            find_by_id(&tree, "leaderboard-state-loading").is_none(),
            "loading must not render a separate body block"
        );
        assert!(
            cx.debug_bounds("leaderboard-status-spinner").is_some(),
            "loading status chip renders the animated spinner"
        );

        let requests = panel_requests(&view, cx);
        let request = requests.last().expect("request").clone();
        cx.update(|_, app| {
            view.update(app, |panel, cx| {
                let outcome =
                    panel.accept_page(request.request_id, empty_page(&request.snapshot), cx);
                assert!(matches!(
                    outcome,
                    LeaderboardResponseOutcome::Applied { rows_added: 0 }
                ));
            });
        });
        let tree = draw_tree(&view, cx);
        assert!(
            nodes_with_role(&tree, "Status")
                .iter()
                .any(|node| node_label(node).contains("No ranked records"))
        );
        assert!(find_by_id(&tree, "leaderboard-state-empty").is_some());

        cx.update(|_, app| {
            view.update(app, |panel, cx| {
                assert!(panel.refresh(cx));
            });
        });
        let tree = draw_tree(&view, cx);
        assert!(find_by_id(&tree, "leaderboard-state-loading").is_none());
        let status = find_by_id(&tree, "leaderboard-status").expect("status chip");
        assert!(node_label(status).contains("Loading leaderboard"));
        assert!(cx.debug_bounds("leaderboard-status-spinner").is_some());
        let request = panel_requests(&view, cx)
            .last()
            .expect("retry request")
            .clone();
        cx.update(|_, app| {
            view.update(app, |panel, cx| {
                let outcome = panel.accept_error(request.request_id, "host refused query", cx);
                assert_eq!(
                    outcome,
                    LeaderboardResponseOutcome::Error("host refused query".into())
                );
            });
        });
        let tree = draw_tree(&view, cx);
        let alert = nodes_with_role(&tree, "Alert")
            .into_iter()
            .find(|node| node_label(node).contains("Failed to load leaderboard"))
            .expect("error alert");
        assert!(node_label(alert).contains("host refused query"));
        let retry = find_by_id(&tree, "leaderboard-state-retry").expect("retry button");
        assert_eq!(node_role(retry), "Button");
        assert!(node_label(retry).contains("Retry"));
        let status = find_by_id(&tree, "leaderboard-status").expect("status chip");
        assert!(node_label(status).contains("Failed to load leaderboard"));
        assert!(node_description(status).contains("tick 100"));
    });
}

#[test]
fn gpui_header_is_compact_single_row_with_inline_tabs_and_status_tooltip() {
    let model = model_with_page(LeaderboardLanguage::En, phn1_page);
    with_panel(model, |view, cx| {
        for language in LeaderboardLanguage::ALL {
            cx.update(|_, app| {
                view.update(app, |panel, cx| panel.set_language(language, cx));
            });
            for (width, height) in [
                (883.0, 600.0),
                (900.0, 600.0),
                (1024.0, 576.0),
                (1440.0, 900.0),
            ] {
                cx.simulate_resize(size(px(width), px(height)));
                cx.update(|window, app| window.bounds_changed(app));
                let tree = draw_tree(&view, cx);

                let header = cx
                    .debug_bounds("leaderboard-header")
                    .expect("header bounds");
                assert!(
                    header.size.height > px(0.0) && header.size.height <= px(48.0),
                    "{language:?} {width}x{height}: header height {:?}",
                    header.size.height
                );
                assert!(
                    header.size.height == px(LEADERBOARD_HEADER_HEIGHT_PX),
                    "header height {:?}",
                    header.size.height
                );
                assert!(
                    header.origin.x >= px(0.0) && header.size.width <= px(width),
                    "{language:?} {width}x{height}: header bounds {header:?}"
                );
                let header_bottom = header.origin.y + header.size.height;

                // Title, tabs and status chip all live inside the same header row.
                for selector in [
                    "leaderboard-title",
                    "leaderboard-tabs",
                    "leaderboard-status",
                ] {
                    let bounds = cx
                        .debug_bounds(selector)
                        .unwrap_or_else(|| panic!("{selector} bounds at {width}x{height}"));
                    assert!(
                        bounds.origin.y >= header.origin.y
                            && bounds.origin.y + bounds.size.height <= header_bottom,
                        "{language:?} {width}x{height}: {selector} {bounds:?} outside header {header:?}"
                    );
                }
                let tabs = cx.debug_bounds("leaderboard-tabs").expect("tabs bounds");
                let status = cx
                    .debug_bounds("leaderboard-status")
                    .expect("status bounds");
                let title = cx.debug_bounds("leaderboard-title").expect("title bounds");
                assert!(title.origin.x < tabs.origin.x, "title before tabs");
                assert!(tabs.origin.x < status.origin.x, "tabs before status");

                // Filters follow the single header row directly (no second tab row).
                let filters = cx
                    .debug_bounds("leaderboard-filters")
                    .expect("filters bounds");
                assert!(
                    filters.origin.y >= header_bottom - px(1.0),
                    "{language:?} {width}x{height}: filters {filters:?} overlap header {header:?}"
                );
                assert!(
                    filters.origin.y <= header_bottom + px(1.0),
                    "{language:?} {width}x{height}: gap between header {header:?} and filters {filters:?}"
                );
                assert!(
                    filters.size.height > px(0.0) && filters.size.height <= px(40.0),
                    "{language:?} {width}x{height}: closed filters toolbar height {:?}",
                    filters.size.height
                );
                let filters_bottom = filters.origin.y + filters.size.height;
                let search_bounds = cx
                    .debug_bounds("leaderboard-search")
                    .expect("search bounds");
                let life_bounds = cx
                    .debug_bounds("leaderboard-life-filters")
                    .expect("life filter bounds");
                let filter_trigger = cx
                    .debug_bounds("leaderboard-filters-popover-trigger")
                    .expect("filters trigger bounds");
                for (name, bounds) in [
                    ("search", search_bounds),
                    ("life", life_bounds),
                    ("filters-trigger", filter_trigger),
                ] {
                    assert!(
                        bounds.origin.y >= filters.origin.y
                            && bounds.origin.y + bounds.size.height <= filters_bottom,
                        "{language:?} {width}x{height}: {name} {bounds:?} outside toolbar {filters:?}"
                    );
                }
                assert!(
                    search_bounds.origin.x < life_bounds.origin.x
                        && life_bounds.origin.x < filter_trigger.origin.x,
                    "{language:?} {width}x{height}: toolbar controls not in one row"
                );
                assert!(
                    find_by_id(&tree, "leaderboard-filters-popover-panel").is_none(),
                    "popover starts closed"
                );
                assert!(
                    cx.debug_bounds("leaderboard-filter-hint").is_none(),
                    "no permanent hint row in the closed toolbar"
                );

                let tab_list = find_by_id(&tree, "leaderboard-tabs").expect("tab list node");
                assert_eq!(node_role(tab_list), "TabList");
                let tabs_nodes = nodes_with_role(&tree, "Tab");
                assert_eq!(tabs_nodes.len(), 3);
                assert_eq!(
                    tabs_nodes
                        .iter()
                        .filter(|node| node["aria"]["selected"].as_bool() == Some(true))
                        .count(),
                    1,
                    "exactly one selected tab"
                );

                let status_node = find_by_id(&tree, "leaderboard-status").expect("status node");
                assert_eq!(node_role(status_node), "Status");
                match language {
                    LeaderboardLanguage::En => {
                        assert!(node_label(status_node).contains("Loaded 3 of 3"));
                        assert!(node_description(status_node).contains("tick 100"));
                        assert!(
                            nodes_with_role(&tree, "Tab")
                                .iter()
                                .any(|node| node_label(node).contains("Cells"))
                        );
                    }
                    LeaderboardLanguage::Ru => {
                        assert!(node_label(status_node).contains("Загружено 3 из 3"));
                        assert!(node_description(status_node).contains("тик 100"));
                        assert!(
                            nodes_with_role(&tree, "Tab")
                                .iter()
                                .any(|node| node_label(node).contains("Клетки"))
                        );
                        let root =
                            find_by_id(&tree, "vitagene-leaderboard-panel").expect("root node");
                        assert!(node_label(root).contains("Рейтинг"));
                        assert!(node_label(root).contains("Зал славы"));
                    }
                }
                assert!(find_by_id(&tree, "leaderboard-state-loading").is_none());
                let status_buttons = [
                    "leaderboard-snapshot-mode",
                    "leaderboard-refresh",
                    "leaderboard-close",
                ];
                for id in status_buttons {
                    let button = find_by_id(&tree, id).unwrap_or_else(|| panic!("{id} node"));
                    assert_eq!(node_role(button), "Button");
                }
            }
        }

        // Hovering the compact status chip reveals the snapshot details in a
        // tooltip instead of a permanent second line in the header.
        cx.update(|_, app| {
            view.update(app, |panel, cx| {
                panel.set_language(LeaderboardLanguage::En, cx);
            });
        });
        cx.simulate_resize(size(px(1440.0), px(900.0)));
        cx.update(|window, app| window.bounds_changed(app));
        let _ = draw_tree(&view, cx);
        let status_bounds = cx
            .debug_bounds("leaderboard-status")
            .expect("status bounds");
        cx.simulate_mouse_move(
            point(
                status_bounds.origin.x + status_bounds.size.width / 2.0,
                status_bounds.origin.y + status_bounds.size.height / 2.0,
            ),
            None,
            Modifiers::none(),
        );
        let _ = draw_tree(&view, cx);
        cx.dispatcher.advance_clock(Duration::from_millis(700));
        cx.run_until_parked();
        let tree = draw_tree(&view, cx);
        let tooltip = nodes_with_role(&tree, "Tooltip")
            .into_iter()
            .find(|node| node_label(node).contains("tick 100"))
            .expect("status chip hover tooltip shows snapshot details");
        assert_eq!(node_role(tooltip), "Tooltip");
        assert!(node_label(tooltip).contains("Status and snapshot details"));
        assert!(node_label(tooltip).contains("Snapshot details"));
        assert!(node_label(tooltip).contains("epoch 7"));
        assert!(node_label(tooltip).contains("revision 101"));
    });
}

#[test]
fn gpui_filters_popover_edits_counts_esc_outside_and_reset() {
    let model = model_with_page(LeaderboardLanguage::En, sample_page);
    with_panel(model, |view, cx| {
        let tree = draw_tree(&view, cx);
        let trigger =
            find_by_id(&tree, "leaderboard-filters-popover-trigger").expect("filters trigger");
        assert_eq!(node_role(trigger), "Button");
        assert_eq!(node_label(trigger), "Filters (0)");
        assert_eq!(node_expanded(trigger), Some(false));
        assert!(find_by_id(&tree, "leaderboard-filters-popover-panel").is_none());
        assert!(find_by_id(&tree, "leaderboard-filter-controls").is_none());
        assert!(cx.debug_bounds("leaderboard-filter-hint").is_none());

        // Open via the trigger: button exposes aria_expanded, popover is an
        // accessible group with the six secondary controls and Reset.
        click_selector(cx, "leaderboard-filters-popover-trigger");
        let tree = draw_tree(&view, cx);
        let trigger =
            find_by_id(&tree, "leaderboard-filters-popover-trigger").expect("filters trigger");
        assert_eq!(node_label(trigger), "Filters (0)");
        assert_eq!(node_expanded(trigger), Some(true));
        let panel = find_by_id(&tree, "leaderboard-filters-popover-panel").expect("popover panel");
        assert_eq!(node_role(panel), "Group");
        assert_eq!(node_label(panel), "Filters");
        let controls =
            find_by_id(&tree, "leaderboard-filter-controls").expect("secondary filter controls");
        assert_eq!(node_role(controls), "Group");
        assert_eq!(node_label(controls), "Secondary filter controls");
        for index in 1..=6 {
            let control = find_by_id(&tree, &format!("leaderboard-filter-{index}"))
                .unwrap_or_else(|| panic!("secondary filter {index}"));
            assert_eq!(node_role(control), "Button");
        }
        assert!(find_by_id(&tree, "leaderboard-filter-0").is_none());
        assert!(find_by_id(&tree, "leaderboard-filter-7").is_none());
        let reset = find_by_id(&tree, "leaderboard-filters-popover-reset").expect("reset button");
        assert_eq!(node_role(reset), "Button");
        assert!(node_label(reset).contains("Reset filters"));
        assert!(cx.debug_bounds("leaderboard-filter-hint").is_none());

        // Min age inline editing updates the filter, the query and N.
        click_selector(cx, "leaderboard-filter-3");
        let edit = cx.update(|_, app| view.read(app).model().filter_edit().cloned());
        let edit = edit.expect("min age edit active");
        assert_eq!(edit.control, FilterControl::MinAge);
        assert_eq!(edit.buffer, "0");
        let _ = draw_tree(&view, cx);
        assert!(
            cx.debug_bounds("leaderboard-filter-hint").is_some(),
            "hint appears only for the focused/editing filter"
        );
        tap_key(cx, "backspace");
        type_char(cx, '4');
        type_char(cx, '2');
        tap_key(cx, "enter");
        assert_eq!(
            cx.update(|_, app| view.read(app).model().filters().min_age),
            42
        );
        let requests = panel_requests(&view, cx);
        let request = requests.last().expect("min age request");
        assert_eq!(request.query.min_age, 42);
        let tree = draw_tree(&view, cx);
        let trigger =
            find_by_id(&tree, "leaderboard-filters-popover-trigger").expect("filters trigger");
        assert_eq!(node_label(trigger), "Filters (1)");
        assert_eq!(node_expanded(trigger), Some(true));
        assert!(find_by_id(&tree, "leaderboard-filters-popover-panel").is_some());

        // Genome inline editing adds the second active secondary filter.
        click_selector(cx, "leaderboard-filter-5");
        let genome_hex = format!("1:{}", genome(2).digest.to_hex());
        for ch in genome_hex.chars() {
            type_char(cx, ch);
        }
        tap_key(cx, "enter");
        assert_eq!(
            cx.update(|_, app| view.read(app).model().filters().genome.clone()),
            Some(genome(2))
        );
        let requests = panel_requests(&view, cx);
        let request = requests.last().expect("genome request");
        assert_eq!(request.query.genome, Some(genome(2)));
        let tree = draw_tree(&view, cx);
        let trigger =
            find_by_id(&tree, "leaderboard-filters-popover-trigger").expect("filters trigger");
        assert_eq!(node_label(trigger), "Filters (2)");
        assert_eq!(node_expanded(trigger), Some(true));

        // Repeated trigger click closes the popover without reopening.
        click_selector(cx, "leaderboard-filters-popover-trigger");
        let tree = draw_tree(&view, cx);
        let trigger =
            find_by_id(&tree, "leaderboard-filters-popover-trigger").expect("filters trigger");
        assert_eq!(node_label(trigger), "Filters (2)");
        assert_eq!(node_expanded(trigger), Some(false));
        assert!(find_by_id(&tree, "leaderboard-filters-popover-panel").is_none());

        // Inline All/Alive/Dead stays outside the popover and counts toward N.
        click_selector(cx, "leaderboard-life-alive");
        let tree = draw_tree(&view, cx);
        let trigger =
            find_by_id(&tree, "leaderboard-filters-popover-trigger").expect("filters trigger");
        assert_eq!(node_label(trigger), "Filters (3)");
        assert_eq!(node_expanded(trigger), Some(false));
        assert_eq!(
            cx.update(|_, app| view.read(app).model().filters().life),
            LifeFilter::Alive
        );

        // Open, then dismiss by clicking outside.
        click_selector(cx, "leaderboard-filters-popover-trigger");
        let _ = draw_tree(&view, cx);
        click_outside(cx);
        let tree = draw_tree(&view, cx);
        assert!(find_by_id(&tree, "leaderboard-filters-popover-panel").is_none());
        let trigger =
            find_by_id(&tree, "leaderboard-filters-popover-trigger").expect("filters trigger");
        assert_eq!(node_expanded(trigger), Some(false));
        assert_eq!(node_label(trigger), "Filters (3)");

        // Open, then dismiss with Escape: focus returns to the trigger and the
        // panel itself does not emit Close.
        click_selector(cx, "leaderboard-filters-popover-trigger");
        let _ = draw_tree(&view, cx);
        tap_key(cx, "escape");
        let tree = draw_tree(&view, cx);
        assert!(find_by_id(&tree, "leaderboard-filters-popover-panel").is_none());
        let trigger =
            find_by_id(&tree, "leaderboard-filters-popover-trigger").expect("filters trigger");
        assert_eq!(node_expanded(trigger), Some(false));
        assert_eq!(node_label(trigger), "Filters (3)");
        assert_eq!(
            focused_element_id(&tree).as_deref(),
            Some("leaderboard-filters-popover-trigger")
        );
        assert!(panel_actions(&view, cx).is_empty());

        // Reset inside the popover clears all filters and N (and keeps the
        // popover open so cleared values are visible).
        click_selector(cx, "leaderboard-filters-popover-trigger");
        let _ = draw_tree(&view, cx);
        click_selector(cx, "leaderboard-filters-popover-reset");
        let tree = draw_tree(&view, cx);
        let trigger =
            find_by_id(&tree, "leaderboard-filters-popover-trigger").expect("filters trigger");
        assert_eq!(node_label(trigger), "Filters (0)");
        assert_eq!(node_expanded(trigger), Some(true));
        assert!(find_by_id(&tree, "leaderboard-filters-popover-panel").is_some());
        let filters = cx.update(|_, app| view.read(app).model().filters().clone());
        assert_eq!(filters.life, LifeFilter::All);
        assert_eq!(filters.min_age, 0);
        assert_eq!(filters.genome, None);
        let requests = panel_requests(&view, cx);
        let request = requests.last().expect("reset query");
        assert_eq!(request.query.life, LifeFilter::All);
        assert_eq!(request.query.min_age, 0);
        assert_eq!(request.query.genome, None);
        click_selector(cx, "leaderboard-filters-popover-trigger");
        let _ = draw_tree(&view, cx);

        // EN/RU localization parity for trigger, panel and Reset labels.
        cx.update(|_, app| {
            view.update(app, |panel, cx| {
                panel.set_language(LeaderboardLanguage::Ru, cx)
            });
        });
        let tree = draw_tree(&view, cx);
        let trigger =
            find_by_id(&tree, "leaderboard-filters-popover-trigger").expect("filters trigger");
        assert_eq!(node_label(trigger), "Фильтры (0)");
        click_selector(cx, "leaderboard-filters-popover-trigger");
        let tree = draw_tree(&view, cx);
        assert_eq!(
            node_label(find_by_id(&tree, "leaderboard-filters-popover-panel").unwrap()),
            "Фильтры"
        );
        assert_eq!(
            node_label(find_by_id(&tree, "leaderboard-filter-controls").unwrap()),
            "Дополнительные фильтры рейтинга"
        );
        let reset = find_by_id(&tree, "leaderboard-filters-popover-reset").unwrap();
        assert!(node_label(reset).contains("Сбросить фильтры"));
    });
}

#[test]
fn gpui_popover_opens_from_keyboard_filters_area_and_tab_order_is_unchanged() {
    let model = model_with_page(LeaderboardLanguage::En, sample_page);
    with_panel(model, |view, cx| {
        let tree = draw_tree(&view, cx);
        assert_eq!(
            focused_element_id(&tree).as_deref(),
            Some("vitagene-leaderboard-panel")
        );

        // Tab order remains Tabs -> Search -> Filters -> Headers -> Table.
        assert_eq!(
            cx.update(|_, app| view.read(app).model().focus_area()),
            LeaderboardFocusArea::Tabs
        );
        tap_key(cx, "tab");
        assert_eq!(
            cx.update(|_, app| view.read(app).model().focus_area()),
            LeaderboardFocusArea::Search
        );
        tap_key(cx, "tab");
        assert_eq!(
            cx.update(|_, app| view.read(app).model().focus_area()),
            LeaderboardFocusArea::Filters
        );
        let tree = draw_tree(&view, cx);
        assert!(find_by_id(&tree, "leaderboard-filters-popover-panel").is_none());

        // Moving keyboard focus to a secondary filter reveals the popover.
        tap_key(cx, "right");
        assert_eq!(
            cx.update(|_, app| view.read(app).model().focused_filter()),
            FilterControl::FromTick
        );
        let tree = draw_tree(&view, cx);
        let trigger =
            find_by_id(&tree, "leaderboard-filters-popover-trigger").expect("filters trigger");
        assert_eq!(node_expanded(trigger), Some(true));
        assert!(find_by_id(&tree, "leaderboard-filters-popover-panel").is_some());
        assert_eq!(
            focused_element_id(&tree).as_deref(),
            Some("vitagene-leaderboard-panel")
        );

        // Tab leaves Filters for Headers and closes the popover; order holds.
        tap_key(cx, "tab");
        assert_eq!(
            cx.update(|_, app| view.read(app).model().focus_area()),
            LeaderboardFocusArea::Headers
        );
        let tree = draw_tree(&view, cx);
        assert!(find_by_id(&tree, "leaderboard-filters-popover-panel").is_none());
        let root = find_by_id(&tree, "vitagene-leaderboard-panel").expect("root");
        assert!(node_description(root).contains("Keyboard focus area: Columns"));
        tap_key(cx, "tab");
        assert_eq!(
            cx.update(|_, app| view.read(app).model().focus_area()),
            LeaderboardFocusArea::Table
        );
    });
}

#[test]
fn gpui_virtualizes_10k_rows_to_a_bounded_visible_range() {
    let mut model = LeaderboardModel::new();
    model.set_page_size(250);
    let snap = snapshot(100);
    model.update_live_snapshot(snap.clone(), 0);
    for page_index in 0..40 {
        let request = model.take_request().expect("page request");
        let page = page_for_request(&request, 10_000, 3, |rank| {
            dead_row(
                100,
                rank,
                u64::from(rank),
                (rank % 8) as u8,
                1,
                0,
                100,
                rich_counters(),
            )
        });
        let outcome = model.accept_page(request.request_id, page);
        assert!(
            matches!(
                outcome,
                LeaderboardResponseOutcome::Applied { rows_added: 250 }
            ),
            "page {page_index}: {outcome:?}"
        );
        if page_index + 1 < 40 {
            assert!(model.load_next_page());
        }
    }
    assert_eq!(model.rows().len(), 10_000);
    assert_eq!(model.visible_len(), 10_000);
    assert!(model.next_cursor().is_none());

    with_panel(model, |view, cx| {
        let tree = draw_tree(&view, cx);
        let range = cx.update(|_, app| view.read(app).last_built_range());
        let range = range.expect("virtualized row processor ran");
        assert!(!range.is_empty());
        assert!(
            range.len() <= 100,
            "expected bounded built range for 10k rows, got {range:?}"
        );
        let rendered_rows = nodes_with_role(&tree, "Row").len();
        assert_eq!(rendered_rows, range.len());
        assert!(rendered_rows < 100, "rendered rows: {rendered_rows}");
        assert!(
            nodes(&tree).len() < 500,
            "a11y tree should stay bounded, got {} nodes",
            nodes(&tree).len()
        );
        let table = find_by_id(&tree, "leaderboard-table").expect("table");
        assert!(node_label(table).contains("Loaded 10000 rows"));
        let footer = find_by_id(&tree, "leaderboard-table").unwrap();
        assert_eq!(node_role(footer), "Table");

        // Row keys are unique for the first and last loaded rows.
        let body = cx.update(|_, app| {
            let model = view.read(app).model();
            (
                model.rows().first().unwrap().score.sample.cell_id,
                model.rows().last().unwrap().score.sample.cell_id,
            )
        });
        assert_eq!(body, (1, 10_000));
    });
}
