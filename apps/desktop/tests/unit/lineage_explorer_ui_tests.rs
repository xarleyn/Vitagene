//! GPUI widget/input tests for the lineage explorer overlay (VIT-258…262):
//! map & journal rendering in EN/RU, adaptive width, real overlay bounds,
//! keyboard/mouse interaction, entry/return without world commands, and the
//! slider with both sides swapped. Fixture data is test-only.

use super::*;

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::private::serde_json::{self, Value};
use gpui::{
    Entity, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, MouseDownEvent, PlatformInput, Point,
    ScrollDelta, ScrollEvent, ScrollSource, TestAppContext, TouchPhase, VisualTestContext, size,
};
use vitagene_protocol::sim_v2_queries::*;

use crate::i18n::{Language, tr};
use crate::lineage_explorer::*;
use crate::sim_bridge::SimBridge;
use crate::ui_session::{FocusRegion, Overlay};
use vitagene_protocol::WorldId;

fn key_event(key: &str, modifiers: Modifiers) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke {
            modifiers,
            key: key.to_owned(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    }
}

fn draw_tree(_view: &Entity<VitageneDesktop>, cx: &mut VisualTestContext) -> Value {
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

fn normalize_element_id(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("Name(\"")
        && let Some(inner) = rest.strip_suffix("\")")
    {
        return inner.replace("\\\"", "\"");
    }
    raw.to_owned()
}

fn has_dialog(tree: &Value, title: &str) -> bool {
    nodes(tree)
        .values()
        .any(|node| node_role(node) == "Dialog" && node_label(node) == title)
}

fn has_selector(tree: &Value, selector: &str) -> bool {
    nodes(tree).values().any(|node| {
        node["element_id"]
            .as_str()
            .map(normalize_element_id)
            .as_deref()
            == Some(selector)
    })
}

fn has_label_containing(tree: &Value, needle: &str) -> bool {
    nodes(tree)
        .values()
        .any(|node| node_label(node).contains(needle))
}

fn fixture() -> SharedLineageFixtureV1 {
    shared_lineage_fixture_v1()
}

fn test_key(fixture: &SharedLineageFixtureV1) -> LineageWorldKey {
    LineageWorldKey {
        world_id: Some(WorldId::from_bytes(*b"vitagene-lineage")),
        branch_id: Some(fixture.snapshot.branch_id),
        world_epoch: Some(fixture.snapshot.world_epoch),
    }
}

fn return_point() -> LineageReturnPoint {
    LineageReturnPoint {
        origin: LineageEntryOrigin::Inspector,
        overlay: Overlay::None,
        focus_region: FocusRegion::Inspector,
        was_paused: true,
    }
}

/// Installs a fully loaded fixture screen (map + passport comparison) into
/// the runtime without touching the world or issuing bridge traffic.
fn install_map_fixture(runtime: &mut DesktopRuntime, fixture: &SharedLineageFixtureV1) {
    // Let the synthetic source publish its first identity before binding a
    // fixture. Otherwise its first frame can look like a world replacement.
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while runtime.bridge.status().world_id.is_none() {
        assert!(std::time::Instant::now() < deadline, "demo frame missing");
        std::thread::sleep(Duration::from_millis(1));
    }
    runtime.ui.overlay = Overlay::LineageExplorer;
    runtime.lineage = LineageScreenState::default();
    runtime.lineage.open(
        test_key(fixture),
        fixture.expected_focus_cell_id,
        return_point(),
    );
    let snapshot = fixture.snapshot.clone();
    runtime.lineage.begin_map_request(
        900,
        snapshot.clone(),
        fixture.expected_focus_cell_id,
        None,
        MapMergeKind::Fresh,
    );
    assert!(runtime.lineage.apply_map_reply(900, fixture.map.clone()));
    runtime.lineage.update_layout_cache();
    let CompareSpec::Ready {
        left,
        right,
        context,
        ..
    } = runtime.lineage.passport_compare_spec(snapshot.clone())
    else {
        panic!("passport compare spec");
    };
    runtime.lineage.begin_compare_request(
        901,
        snapshot,
        CompareSource::Passport,
        left,
        right,
        context,
        None,
    );
    assert!(
        runtime
            .lineage
            .apply_compare_reply(901, fixture.compare_parent_child.clone())
    );
    let layout = runtime.lineage.layout();
    runtime.lineage.fit_map_to_viewport(820.0, 430.0, &layout);
    runtime.lineage.update_layout_cache();
    runtime.lineage.map_request_needed = false;
    runtime.lineage.passport_compare_request_needed = false;
    runtime.lineage.journal_request_needed = false;
    runtime.lineage.journal_compare_request_needed = false;
    runtime.lineage.relationship_request_needed = false;
    runtime.lineage.promoter_request_needed = false;
    runtime.lineage.pending_map = None;
    runtime.lineage.pending_journal = None;
    runtime.lineage.pending_passport_compare = None;
    runtime.lineage.pending_journal_compare = None;
    runtime.lineage.pending_relationship = None;
    runtime.lineage.pending_promoter = None;
    runtime.lineage.key = runtime.lineage_current_key();
}

/// Extends `install_map_fixture` with journal, A=#3/B=#4 comparison,
/// relationship (#2) and the 41 u promoter evaluation.
fn install_journal_fixture(runtime: &mut DesktopRuntime, fixture: &SharedLineageFixtureV1) {
    install_map_fixture(runtime, fixture);
    runtime.lineage.key = test_key(fixture);
    let snapshot = fixture.snapshot.clone();
    runtime.lineage.set_mode(LineageMode::Journal);
    runtime.lineage.begin_journal_request(
        902,
        snapshot.clone(),
        fixture.expected_focus_cell_id,
        false,
    );
    assert!(
        runtime
            .lineage
            .apply_journal_reply(902, fixture.journal.clone())
    );
    runtime.lineage.anchor_a = Some(3);
    runtime.lineage.anchor_b = Some(4);
    runtime.lineage.invalidate_journal_compare();
    runtime.lineage.journal_compare_request_needed = false;
    let CompareSpec::Ready { left, right, .. } =
        runtime.lineage.journal_compare_spec(snapshot.clone())
    else {
        panic!("journal compare spec");
    };
    runtime.lineage.begin_compare_request(
        903,
        snapshot.clone(),
        CompareSource::Journal,
        left,
        right,
        None,
        None,
    );
    assert!(
        runtime
            .lineage
            .apply_compare_reply(903, fixture.compare_thresholds.clone())
    );
    runtime.lineage.relationship_request_needed = false;
    runtime
        .lineage
        .begin_relationship_request(904, snapshot.clone(), 3, 4);
    assert!(
        runtime
            .lineage
            .apply_relationship_reply(904, fixture.relationship_siblings.clone())
    );
    runtime.lineage.promoter_request_needed = true;
    runtime.lineage.ensure_promoter_energy();
    let PromoterSpec::Ready { query, left, right } =
        runtime.lineage.promoter_spec(snapshot.clone())
    else {
        panic!("promoter spec");
    };
    runtime
        .lineage
        .begin_promoter_request(905, snapshot, query.energy_q16_16, left, right);
    assert!(
        runtime
            .lineage
            .apply_promoter_reply(905, fixture.promoter_evaluation.clone())
    );
    runtime.lineage.selected_event_id = Some(4);
    runtime.lineage.selected_gene = Some(2);
    runtime.lineage.journal_scroll = 0.0;
    runtime.lineage.map_request_needed = false;
    runtime.lineage.journal_request_needed = false;
    runtime.lineage.passport_compare_request_needed = false;
    runtime.lineage.journal_compare_request_needed = false;
    runtime.lineage.relationship_request_needed = false;
    runtime.lineage.promoter_request_needed = false;
    runtime.lineage.pending_map = None;
    runtime.lineage.pending_journal = None;
    runtime.lineage.pending_passport_compare = None;
    runtime.lineage.pending_journal_compare = None;
    runtime.lineage.pending_relationship = None;
    runtime.lineage.pending_promoter = None;
    runtime.lineage.journal_append_requested = false;
    runtime.lineage.key = runtime.lineage_current_key();
}

#[test]
fn lineage_map_overlay_renders_in_en_ru_and_adapts_to_narrow_and_wide_windows() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_map_fixture(&mut runtime, &fixture());
        runtime
    });
    cx.simulate_accessibility_activation();
    cx.simulate_resize(size(px(1440.0), px(900.0)));
    cx.update(|window, app| window.bounds_changed(app));
    let tree = draw_tree(&view, cx);

    assert!(
        has_dialog(&tree, &tr(Language::En, "lineage.title")),
        "lineage dialog missing: {tree}"
    );
    assert!(has_selector(&tree, "lineage-explorer-overlay"));
    assert!(has_selector(&tree, "lineage-node-4"));
    assert!(has_selector(&tree, "lineage-node-1"));
    assert!(has_label_containing(&tree, "#4"));
    assert!(has_label_containing(&tree, "Alive"));
    // The passport is rendered with real Q16.16 values and units.
    assert!(has_label_containing(&tree, "Cell #4"));
    assert!(has_label_containing(&tree, "41 u"));
    // A11y: overlay stays within the window and node cards are distinct.
    let card = cx
        .debug_bounds("lineage-explorer-overlay")
        .expect("overlay card");
    assert!(card.origin.x >= px(0.0) && card.origin.y >= px(0.0));
    assert!(card.origin.x + card.size.width <= px(1440.0) + px(1.0));
    assert!(card.origin.y + card.size.height <= px(900.0) + px(1.0));
    let node4 = cx.debug_bounds("lineage-node-4").expect("node #4 bounds");
    let node1 = cx.debug_bounds("lineage-node-1").expect("node #1 bounds");
    assert!(
        node4.origin.x > node1.origin.x,
        "root is left of generation 2: {node1:?} vs {node4:?}"
    );

    // Narrow window: overlay switches to stacked layout without panic/overflow.
    cx.simulate_resize(size(px(720.0), px(640.0)));
    cx.update(|window, app| window.bounds_changed(app));
    let tree = draw_tree(&view, cx);
    assert!(has_dialog(&tree, &tr(Language::En, "lineage.title")));
    let card = cx
        .debug_bounds("lineage-explorer-overlay")
        .expect("compact card");
    assert!(card.origin.x >= px(0.0) && card.origin.y >= px(0.0));
    assert!(card.origin.x + card.size.width <= px(720.0) + px(1.0));
    assert!(card.origin.y + card.size.height <= px(640.0) + px(1.0));

    // Russian localization updates the whole overlay.
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.set_language(Language::Ru, cx);
        });
    });
    let tree = draw_tree(&view, cx);
    assert!(has_dialog(&tree, &tr(Language::Ru, "lineage.title")));
    assert!(has_label_containing(&tree, "Жива"));
    assert!(has_label_containing(&tree, "41 u"));
}

#[test]
fn lineage_journal_and_promoter_widgets_render_and_keyboard_drives_slider() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_journal_fixture(&mut runtime, &fixture());
        runtime
    });
    cx.simulate_accessibility_activation();
    cx.simulate_resize(size(px(1440.0), px(900.0)));
    cx.update(|window, app| window.bounds_changed(app));
    let tree = draw_tree(&view, cx);
    assert!(has_dialog(&tree, &tr(Language::En, "lineage.title")));
    // Journal rows, comparison rows, relationship ancestor and slider exist.
    assert!(has_selector(&tree, "lineage-journal-row-4"));
    assert!(has_selector(&tree, "lineage-gene-row-2"));
    assert!(has_selector(&tree, "lineage-promoter-slider"));
    assert!(has_label_containing(&tree, "#2"));
    assert!(has_label_containing(
        &tree,
        "Energy input for promoter check"
    ));
    assert!(has_label_containing(&tree, "Nearest common ancestor"));
    assert!(
        cx.debug_bounds("lineage-promoter-slider").is_some(),
        "slider track has bounds"
    );

    // Keyboard: Tab moves focus to the slider; Right/Left step by 1 u in Q16.16.
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.lineage.focus_area = LineageFocusArea::JournalList;
            runtime.lineage_handle_key(&key_event("tab", Modifiers::none()), cx);
            assert_eq!(runtime.lineage.focus_area, LineageFocusArea::PromoterSlider);
            runtime.lineage_handle_key(&key_event("right", Modifiers::none()), cx);
            assert_eq!(runtime.lineage.promoter_energy_q16_16, 42 * LINEAGE_Q16_ONE);
            runtime.lineage_handle_key(&key_event("left", Modifiers::none()), cx);
            assert_eq!(runtime.lineage.promoter_energy_q16_16, 41 * LINEAGE_Q16_ONE);
        });
    });
    // Changing energy drops the old evaluation (latest request wins).
    assert!(cx.update(|_, app| { view.read(app).lineage.promoter_evaluation.is_none() }));
    let tree = draw_tree(&view, cx);
    assert!(has_selector(&tree, "lineage-promoter-slider"));

    // Clicking a gene row switches to gene 1 (REPAIR, identical) — no promoter.
    cx.update(|_window, app| {
        view.update(app, |runtime, cx| {
            runtime.lineage_select_gene(1, cx);
            runtime.lineage_drive(cx);
            assert_eq!(runtime.lineage.selected_gene, Some(1));
        });
    });
    let tree = draw_tree(&view, cx);
    assert!(has_selector(&tree, "lineage-gene-row-1"));

    // Swap A/B flips anchors and invalidates the stale direction.
    cx.update(|_window, app| {
        view.update(app, |runtime, cx| {
            runtime.lineage_swap_anchors(cx);
            assert_eq!(runtime.lineage.anchor_a, Some(4));
            assert_eq!(runtime.lineage.anchor_b, Some(3));
        });
    });
    assert!(cx.update(|_, app| {
        let lineage = view.read(app).lineage.clone();
        lineage.anchor_a == Some(4) && lineage.anchor_b == Some(3)
    }));
}

#[test]
fn lineage_entry_from_inspector_and_chronicle_restores_focus_and_pause_without_world_step() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        runtime
    });
    cx.simulate_accessibility_activation();
    // Wait for the initial demo frame so a cell can be selected.
    let deadline = Instant::now() + Duration::from_secs(10);
    let cell_id;
    loop {
        let ready = cx.update(|_, app| {
            view.update(app, |runtime, _cx| {
                runtime.poll_bridge(Instant::now());
                runtime
                    .frames
                    .current_frame
                    .as_ref()
                    .and_then(|frame| frame.cells.first().map(|cell| cell.cell_id))
            })
        });
        if let Some(id) = ready {
            cell_id = id;
            break;
        }
        assert!(Instant::now() < deadline, "no demo frame delivered");
        std::thread::sleep(Duration::from_millis(5));
    }
    cx.update(|window, app| {
        view.update(app, |runtime, cx| {
            runtime.select_cell(cell_id);
            let tick_before = runtime.frames.current_frame.as_ref().unwrap().tick;
            let frame_count_before = runtime.frames.current_frame.as_ref().unwrap().frame_id;
            let state_before = runtime.bridge.status().state;
            assert_eq!(state_before, SimState::Paused);
            runtime.lineage_open_from_inspector(cx);
            assert_eq!(runtime.ui.overlay, Overlay::LineageExplorer);
            assert_eq!(runtime.lineage.focus_cell_id, Some(cell_id));
            let return_point = runtime.lineage.return_point.clone().expect("return point");
            assert_eq!(return_point.origin, LineageEntryOrigin::Inspector);
            assert_eq!(return_point.overlay, Overlay::None);
            let saved_focus = return_point.focus_region;
            assert!(return_point.was_paused);
            // No Play/Pause/Step command was sent: tick/pause state unchanged.
            let status = runtime.bridge.status();
            assert_eq!(status.state, SimState::Paused);
            assert_eq!(
                runtime.frames.current_frame.as_ref().unwrap().tick,
                tick_before
            );
            assert_eq!(
                runtime.frames.current_frame.as_ref().unwrap().frame_id,
                frame_count_before
            );

            // Esc closes the screen and returns to the entry point.
            runtime.lineage_handle_key(&key_event("escape", Modifiers::none()), cx);
            assert_eq!(runtime.ui.overlay, Overlay::None);
            assert_eq!(runtime.ui.focus.focused(), saved_focus);
            assert_eq!(runtime.bridge.status().state, SimState::Paused);
            assert_eq!(
                runtime.frames.current_frame.as_ref().unwrap().tick,
                tick_before
            );
            assert!(runtime.lineage.return_point.is_none());
            window.prevent_default();
        });
    });

    // Entry from the chronicle overlay returns to Timeline/Chronicle.
    cx.update(|window, app| {
        view.update(app, |runtime, cx| {
            runtime.ui.overlay = Overlay::Timeline;
            runtime.ui.timeline_tab = crate::timeline::TimelineTab::Chronicle;
            runtime.ui.focus.set(FocusRegion::Overlay);
            runtime.lineage_open_from_chronicle(42, cx);
            assert_eq!(runtime.ui.overlay, Overlay::LineageExplorer);
            assert_eq!(runtime.lineage.focus_cell_id, Some(42));
            let rp = runtime.lineage.return_point.clone().expect("return point");
            assert_eq!(rp.origin, LineageEntryOrigin::Chronicle);
            assert_eq!(rp.overlay, Overlay::Timeline);
            runtime.lineage_handle_key(&key_event("escape", Modifiers::none()), cx);
            assert_eq!(runtime.ui.overlay, Overlay::Timeline);
            assert_eq!(
                runtime.ui.timeline_tab,
                crate::timeline::TimelineTab::Chronicle
            );
            assert_eq!(runtime.ui.focus.focused(), FocusRegion::Overlay);
            assert_eq!(runtime.bridge.status().state, SimState::Paused);
            window.prevent_default();
        });
    });

    // The inspector entry button exists for a selected cell.
    cx.update(|window, app| {
        view.update(app, |runtime, cx| {
            runtime.lineage_handle_key(&key_event("escape", Modifiers::none()), cx);
            runtime.ui.overlay = Overlay::None;
            window.prevent_default();
        });
    });
    let drawing = draw_tree(&view, cx);
    assert!(!has_dialog(&drawing, &tr(Language::En, "lineage.title")));
    assert!(
        has_label_containing(&drawing, &tr(Language::En, "lineage.open_button")),
        "inspector entry button must be rendered for a selected cell"
    );
}

#[test]
fn lineage_overlay_escape_dispatches_through_gpui_keyboard_and_closes() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_map_fixture(&mut runtime, &fixture());
        runtime
    });
    cx.simulate_accessibility_activation();
    cx.simulate_resize(size(px(1280.0), px(800.0)));
    cx.update(|window, app| window.bounds_changed(app));
    let tree = draw_tree(&view, cx);
    assert!(has_dialog(&tree, &tr(Language::En, "lineage.title")));
    cx.update(|window, app| {
        let keystroke = Keystroke {
            modifiers: Modifiers::none(),
            key: "escape".to_owned(),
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
    assert_eq!(
        cx.update(|_, app| view.read(app).ui.overlay),
        Overlay::None,
        "Esc routed through the GPUI window closes the lineage screen"
    );
}

#[test]
fn lineage_mouse_hit_testing_selects_node_and_slider_click_maps_energy() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_map_fixture(&mut runtime, &fixture());
        runtime
    });
    cx.simulate_accessibility_activation();
    cx.simulate_resize(size(px(1440.0), px(900.0)));
    cx.update(|window, app| window.bounds_changed(app));
    let _ = draw_tree(&view, cx);

    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            // Click another node using the same screen transform as the canvas.
            let layout = runtime.lineage.layout();
            let node2 = layout.node(2).expect("node #2").clone();
            let (sx, sy) = runtime.lineage.world_to_screen(node2.x, node2.y);
            let hit = runtime.lineage_click_map_at(sx, sy, cx);
            assert_eq!(hit, Some(2));
            assert_eq!(runtime.lineage.focus_cell_id, Some(2));
            // The previous passport (#4) is cleared immediately under #2.
            assert!(runtime.lineage.map.is_none());
            assert!(runtime.lineage.passport_compare.is_none());
            assert!(
                runtime.lineage.map_request_needed || runtime.lineage.pending_map.is_some(),
                "a fresh map request must be queued for the new focus"
            );
            // Outgoing/stale replies from the old focus are not applied.
            assert!(!runtime.lineage.apply_map_reply(900, fixture().map.clone()));
        });
    });

    // Slider pointer mapping: midpoint of captured track maps to the midpoint
    // of the real computed range (no hard-coded mock numbers).
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            install_journal_fixture(runtime, &fixture());
            *runtime.lineage_slider_bounds.borrow_mut() = Some((100.0, 10.0, 400.0, 20.0));
            let slider = runtime.lineage.promoter_slider();
            let expected = slider.value_for_fraction(0.5);
            let event = MouseDownEvent {
                button: MouseButton::Left,
                position: Point {
                    x: px(300.0),
                    y: px(20.0),
                },
                modifiers: Modifiers::none(),
                click_count: 1,
                first_mouse: true,
            };
            runtime.lineage_slider_mouse_down(&event, cx);
            assert_eq!(runtime.lineage.promoter_energy_q16_16, expected);
            assert_eq!(runtime.lineage.focus_area, LineageFocusArea::PromoterSlider);
            assert!(runtime.lineage_slider_drag);
            runtime.lineage_slider_drag = false;
        });
    });
}

// ---------------------------------------------------------------------------
// VIT-252 iter 2 UI acceptance coverage (review items 01–11)
// ---------------------------------------------------------------------------

fn dispatch_key(cx: &mut VisualTestContext, key: &str, modifiers: Modifiers) {
    cx.update(|window, app| {
        let keystroke = Keystroke {
            modifiers,
            key: key.to_owned(),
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

fn dispatch_scroll(cx: &mut VisualTestContext, x: f32, y: f32, lines: f32) {
    cx.update(|window, app| {
        window.dispatch_event(
            PlatformInput::Scroll(ScrollEvent {
                position: gpui::point(px(x), px(y)),
                delta: ScrollDelta::Lines(gpui::point(0.0, lines)),
                modifiers: Modifiers::none(),
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::Pointer,
            }),
            app,
        );
    });
    cx.run_until_parked();
}

fn redraw(view: &Entity<VitageneDesktop>, cx: &mut VisualTestContext) -> Value {
    cx.simulate_accessibility_activation();
    draw_tree(view, cx)
}

#[test]
fn lineage_focus_ring_and_temporary_resizes_preserve_automatic_overview() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        runtime.ui.close_overlay();
        runtime
    });
    cx.simulate_resize(size(px(1440.0), px(900.0)));
    cx.update(|window, app| window.bounds_changed(app));
    let _ = redraw(&view, cx);
    cx.update(|window, app| {
        view.update(app, |runtime, cx| {
            let handle = a11y_ui::a11y_focus_handle(cx, "viewport", a11y_ui::ControlKind::Viewport);
            window.focus(&handle, cx);
            let mut shared = runtime.shared.borrow_mut();
            assert!(shared.fit_bounds(vitagene_render::WorldRect::new(0.0, 0.0, 80.0, 80.0), 0.1));
            cx.notify();
        });
    });
    let _ = redraw(&view, cx);
    let _ = redraw(&view, cx);
    let before = cx.update(|window, app| {
        view.update(app, |runtime, cx| {
            let before = runtime.shared.borrow().camera;
            runtime
                .shared
                .borrow_mut()
                .update_overview_bounds(vitagene_render::WorldRect::new(0.0, 0.0, 120.0, 120.0));
            install_map_fixture(runtime, &fixture());
            window.focus(&runtime.focus_handle, cx);
            cx.notify();
            before
        })
    });
    for (width, height) in [(960.0, 640.0), (1440.0, 900.0)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.update(|window, app| window.bounds_changed(app));
        let _ = redraw(&view, cx);
        let _ = redraw(&view, cx);
        assert_eq!(
            cx.update(|_, app| view.read(app).shared.borrow().camera),
            before
        );
    }
    dispatch_key(cx, "escape", Modifiers::none());
    let _ = redraw(&view, cx);
    let _ = redraw(&view, cx);
    cx.update(|_, app| {
        assert_eq!(view.read(app).ui.overlay, Overlay::None);
        assert_eq!(view.read(app).shared.borrow().camera, before);
    });
}

#[test]
fn review_04_adaptive_layout_keeps_tree_visible_passport_separate_and_chart_reachable() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_map_fixture(&mut runtime, &fixture());
        runtime
    });
    for (w, h) in [
        (960.0f32, 640.0f32),
        (1280.0, 720.0),
        (1440.0, 900.0),
        (1920.0, 1080.0),
    ] {
        cx.simulate_resize(size(px(w), px(h)));
        cx.update(|window, app| window.bounds_changed(app));
        let _ = redraw(&view, cx);
        // Simulate the poll boundary that re-fits once the actual viewport is known.
        cx.update(|_window, app| {
            view.update(app, |runtime, cx| {
                runtime.lineage_drive(cx);
            });
        });
        let _ = redraw(&view, cx);
        // Auto-fit must use the actual viewport of this resize, not a stale
        // previous size (which made the tree tiny until Fit all was pressed).
        let (actual_zoom, expected_zoom, viewport_size) = cx.update(|_, app| {
            let runtime = view.read(app);
            let state = &runtime.lineage;
            let viewport = *runtime.lineage_map_viewport.borrow();
            let mut expected = state.clone();
            let layout = state.layout();
            expected.fit_map_to_viewport(viewport.0, viewport.1, &layout);
            (state.zoom, expected.zoom, viewport)
        });
        assert!(viewport_size.0 > 100.0 && viewport_size.1 > 100.0);
        assert!(
            (actual_zoom - expected_zoom).abs() < 0.005,
            "auto-fit at {w}x{h} must equal fit-all on the real viewport: {actual_zoom} vs {expected_zoom}"
        );
        assert_eq!(
            cx.update(|_, app| view.read(app).lineage.map_fitted_viewport),
            Some(viewport_size),
            "fitted viewport is tracked at {w}x{h}"
        );
        // Fit all and Fit focus controls work after every resize.
        let fit_all = cx
            .debug_bounds("lineage-fit-all")
            .unwrap_or_else(|| panic!("fit-all at {w}x{h}"));
        cx.simulate_click(fit_all.center(), Modifiers::none());
        let _ = redraw(&view, cx);
        let after_fit_all = cx.update(|_, app| view.read(app).lineage.zoom);
        assert!((after_fit_all - expected_zoom).abs() < 0.005);
        let fit_focus = cx
            .debug_bounds("lineage-fit-focus")
            .unwrap_or_else(|| panic!("fit-focus at {w}x{h}"));
        cx.simulate_click(fit_focus.center(), Modifiers::none());
        let tree = redraw(&view, cx);
        let map_after_focus = cx
            .debug_bounds("lineage-map-canvas")
            .unwrap_or_else(|| panic!("map canvas after fit focus at {w}x{h}"));
        let (focus_local, zoom_after_focus) = cx.update(|_, app| {
            let runtime = view.read(app);
            let state = &runtime.lineage;
            let layout = state.layout();
            let focus = layout.node(4).expect("focus node #4");
            let local = state.world_to_screen(focus.x, focus.y);
            (local, state.zoom)
        });
        assert!((zoom_after_focus - expected_zoom).abs() < 0.005);
        let focus_window_x = map_after_focus.origin.x.as_f32() + focus_local.0;
        let focus_window_y = map_after_focus.origin.y.as_f32() + focus_local.1;
        let map_center_x =
            map_after_focus.origin.x.as_f32() + map_after_focus.size.width.as_f32() * 0.5;
        let map_center_y =
            map_after_focus.origin.y.as_f32() + map_after_focus.size.height.as_f32() * 0.5;
        assert!(
            (focus_window_x - map_center_x).abs() <= 6.0
                && (focus_window_y - map_center_y).abs() <= 6.0,
            "Fit focus centers #4 at {w}x{h}: ({focus_window_x},{focus_window_y}) vs ({map_center_x},{map_center_y})"
        );
        assert!(has_dialog(&tree, &tr(Language::En, "lineage.title")));
        let card = cx.debug_bounds("lineage-explorer-overlay").unwrap();
        assert!(card.origin.x >= px(0.0) && card.origin.y >= px(0.0));
        assert!(card.origin.x + card.size.width <= px(w) + px(1.0));
        assert!(card.origin.y + card.size.height <= px(h) + px(1.0));
        let map = cx
            .debug_bounds("lineage-map-canvas")
            .unwrap_or_else(|| panic!("map canvas at {w}x{h}"));
        assert!(
            map.size.width > px(200.0) && map.size.height >= px(250.0),
            "map must have its own visible area at {w}x{h}: {map:?}"
        );
        let passport = cx
            .debug_bounds("lineage-passport-panel")
            .unwrap_or_else(|| panic!("passport at {w}x{h}"));
        let overlaps = map.origin.x < passport.origin.x + passport.size.width
            && map.origin.x + map.size.width > passport.origin.x
            && map.origin.y < passport.origin.y + passport.size.height
            && map.origin.y + map.size.height > passport.origin.y;
        assert!(!overlaps, "passport must never cover the tree at {w}x{h}");
        if w <= 960.0 {
            assert!(
                passport.origin.y >= map.origin.y + map.size.height - px(1.0),
                "compact layout keeps passport below the tree"
            );
            assert!(cx.debug_bounds("lineage-map-compact-scroll").is_some());
        } else {
            assert!(
                passport.origin.x >= map.origin.x + map.size.width - px(1.0),
                "wide layout keeps passport in its own column"
            );
            assert!(cx.debug_bounds("lineage-map-left-scroll").is_some());
        }
        assert!(cx.debug_bounds("lineage-energy-panel").is_some());
        let chart = cx
            .debug_bounds("lineage-energy-chart")
            .unwrap_or_else(|| panic!("chart at {w}x{h}"));
        assert!(chart.size.height > px(100.0));
        assert!(has_selector(&tree, "lineage-division-6000-5"));
        // All eight nodes of the control family remain actually painted.
        for id in 1..=8u64 {
            assert!(
                has_selector(&tree, &format!("lineage-node-{id}")),
                "node #{id} missing from the fitted map at {w}x{h}"
            );
        }
        // No duplicate retry button in the header; one help toggle exists.
        assert!(!has_selector(&tree, "lineage-refresh"));
        assert!(has_selector(&tree, "lineage-help-toggle"));
    }

    // Wheel over the energy panel scrolls the chart column (not the world),
    // bringing division buttons fully into the 1280x720 viewport.
    cx.simulate_resize(size(px(1280.0), px(720.0)));
    cx.update(|window, app| window.bounds_changed(app));
    let _ = redraw(&view, cx);
    cx.update(|_window, app| {
        view.update(app, |runtime, cx| runtime.lineage_drive(cx));
    });
    let _ = redraw(&view, cx);
    let before = cx
        .debug_bounds("lineage-division-6000-5")
        .expect("division button bounds before scroll");
    let scroll_area = cx.debug_bounds("lineage-map-left-scroll").unwrap();
    let energy = cx.debug_bounds("lineage-energy-panel").unwrap();
    let scroll_x = energy.origin.x.as_f32() + energy.size.width.as_f32() * 0.5;
    let scroll_y = (energy.origin.y.as_f32() + 30.0)
        .min(scroll_area.origin.y.as_f32() + scroll_area.size.height.as_f32() - 20.0)
        .max(scroll_area.origin.y.as_f32() + 10.0);
    dispatch_scroll(cx, scroll_x, scroll_y, -6.0);
    let _ = redraw(&view, cx);
    let after = cx
        .debug_bounds("lineage-division-6000-5")
        .expect("division button bounds after scroll");
    assert!(
        after.origin.y < before.origin.y,
        "wheel over energy panel scrolls hidden chart content: {before:?} -> {after:?}"
    );
    // Fit shortcut still frames the tree after the scroll viewport moved.
    dispatch_key(cx, "0", Modifiers::none());
    let _ = redraw(&view, cx);
    let zoom_after_scroll_fit = cx.update(|_, app| view.read(app).lineage.zoom);
    let expected_after_scroll_fit = cx.update(|_, app| {
        let runtime = view.read(app);
        let state = &runtime.lineage;
        let viewport = *runtime.lineage_map_viewport.borrow();
        let mut expected = state.clone();
        let layout = state.layout();
        expected.fit_map_to_viewport(viewport.0, viewport.1, &layout);
        expected.zoom
    });
    assert!((zoom_after_scroll_fit - expected_after_scroll_fit).abs() < 0.005);

    // Russian localization and collapsed help work in the compact size.
    cx.simulate_resize(size(px(960.0), px(640.0)));
    cx.update(|window, app| window.bounds_changed(app));
    cx.update(|_, app| {
        view.update(app, |runtime, cx| runtime.set_language(Language::Ru, cx));
    });
    let tree = redraw(&view, cx);
    assert!(has_dialog(&tree, &tr(Language::Ru, "lineage.title")));
    assert!(has_label_containing(&tree, "Вписать в окно"));
    assert!(!has_label_containing(&tree, "Стрелки — переход"));
    let help = cx.debug_bounds("lineage-help-toggle").unwrap();
    cx.simulate_click(help.center(), Modifiers::none());
    let tree = redraw(&view, cx);
    assert!(has_label_containing(&tree, "Стрелки"));
}

#[test]
fn review_04_overlay_wheel_never_zooms_world_and_manual_zoom_survives_resize() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_map_fixture(&mut runtime, &fixture());
        let mut shared = runtime.shared.borrow_mut();
        shared.has_bounds = true;
        shared.bounds = gpui::Bounds {
            origin: gpui::point(px(0.0), px(0.0)),
            size: size(px(1440.0), px(900.0)),
        };
        shared.view_size = vitagene_render::ViewSize::new(1440.0, 900.0);
        shared.camera.set_zoom(8.46);
        drop(shared);
        runtime
    });
    cx.simulate_resize(size(px(1440.0), px(900.0)));
    cx.update(|window, app| window.bounds_changed(app));
    let _ = redraw(&view, cx);
    cx.update(|_window, app| {
        view.update(app, |runtime, cx| runtime.lineage_drive(cx));
    });
    let _ = redraw(&view, cx);
    let camera_state = |cx: &mut VisualTestContext| {
        cx.update(|_, app| {
            let shared = view.read(app).shared.borrow();
            (
                shared.camera.zoom(),
                shared.camera.center_x(),
                shared.camera.center_y(),
            )
        })
    };
    let before = camera_state(cx);
    let card = cx.debug_bounds("lineage-explorer-overlay").unwrap();
    let chart = cx.debug_bounds("lineage-energy-chart").unwrap();
    let passport = cx.debug_bounds("lineage-passport-panel").unwrap();
    let map = cx.debug_bounds("lineage-map-canvas").unwrap();
    let scroll_points = [
        (
            "header",
            card.origin.x.as_f32() + card.size.width.as_f32() * 0.5,
            card.origin.y.as_f32() + 18.0,
        ),
        (
            "chart",
            chart.origin.x.as_f32() + chart.size.width.as_f32() * 0.5,
            chart.origin.y.as_f32() + chart.size.height.as_f32() * 0.5,
        ),
        (
            "passport",
            passport.origin.x.as_f32() + passport.size.width.as_f32() * 0.5,
            passport.origin.y.as_f32() + 80.0,
        ),
        (
            "map",
            map.origin.x.as_f32() + map.size.width.as_f32() * 0.5,
            map.origin.y.as_f32() + map.size.height.as_f32() * 0.5,
        ),
        ("backdrop", 4.0, 4.0),
    ];
    let mut map_zoom_changed = false;
    let map_zoom_before = cx.update(|_, app| view.read(app).lineage.zoom);
    for (name, x, y) in scroll_points {
        dispatch_scroll(cx, x, y, -10.0);
        let _ = redraw(&view, cx);
        let after = camera_state(cx);
        assert_eq!(
            after, before,
            "wheel over overlay {name} must not change the world camera"
        );
        if name == "map" {
            let map_zoom_after = cx.update(|_, app| view.read(app).lineage.zoom);
            map_zoom_changed = (map_zoom_after - map_zoom_before).abs() > 1e-3;
        }
    }
    assert!(
        map_zoom_changed,
        "wheel over the map canvas still zooms the map itself"
    );
    // A manual map zoom is kept across resize; Fit all then uses the new viewport.
    let manual_zoom = cx.update(|_, app| view.read(app).lineage.zoom);
    cx.simulate_resize(size(px(1280.0), px(720.0)));
    cx.update(|window, app| window.bounds_changed(app));
    let _ = redraw(&view, cx);
    cx.update(|_window, app| {
        view.update(app, |runtime, cx| runtime.lineage_drive(cx));
    });
    let _ = redraw(&view, cx);
    assert!(
        (cx.update(|_, app| view.read(app).lineage.zoom) - manual_zoom).abs() < 0.001,
        "manual map zoom must survive resize"
    );
    let fit_all = cx
        .debug_bounds("lineage-fit-all")
        .expect("fit all after resize");
    cx.simulate_click(fit_all.center(), Modifiers::none());
    let _ = redraw(&view, cx);
    let (fitted_zoom, expected_zoom) = cx.update(|_, app| {
        let runtime = view.read(app);
        let state = &runtime.lineage;
        let viewport = *runtime.lineage_map_viewport.borrow();
        let mut expected = state.clone();
        let layout = state.layout();
        expected.fit_map_to_viewport(viewport.0, viewport.1, &layout);
        (state.zoom, expected.zoom)
    });
    assert!((fitted_zoom - expected_zoom).abs() < 0.005);
    assert_eq!(camera_state(cx), before);

    // Journal right panel wheel scrolls the panel without touching the world,
    // and the camera remains untouched after Esc; closing restores live scroll.
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_journal_fixture(&mut runtime, &fixture());
        let mut shared = runtime.shared.borrow_mut();
        shared.has_bounds = true;
        shared.bounds = gpui::Bounds {
            origin: gpui::point(px(0.0), px(0.0)),
            size: size(px(1440.0), px(900.0)),
        };
        shared.view_size = vitagene_render::ViewSize::new(1440.0, 900.0);
        shared.camera.set_zoom(8.46);
        drop(shared);
        runtime
    });
    cx.simulate_resize(size(px(1440.0), px(900.0)));
    cx.update(|window, app| window.bounds_changed(app));
    let _ = redraw(&view, cx);
    let before_journal = cx.update(|_, app| {
        let shared = view.read(app).shared.borrow();
        (
            shared.camera.zoom(),
            shared.camera.center_x(),
            shared.camera.center_y(),
        )
    });
    let right = cx
        .debug_bounds("lineage-compare-scroll")
        .expect("journal right panel");
    dispatch_scroll(
        cx,
        right.origin.x.as_f32() + right.size.width.as_f32() * 0.6,
        right.origin.y.as_f32() + right.size.height.as_f32() * 0.7,
        -10.0,
    );
    let _ = redraw(&view, cx);
    let after_journal = cx.update(|_, app| {
        let shared = view.read(app).shared.borrow();
        (
            shared.camera.zoom(),
            shared.camera.center_x(),
            shared.camera.center_y(),
        )
    });
    assert_eq!(after_journal, before_journal);
    dispatch_key(cx, "escape", Modifiers::none());
    assert_eq!(
        cx.update(|_, app| view.read(app).ui.overlay),
        Overlay::None,
        "Esc closes the lineage overlay"
    );
    let after_escape = cx.update(|_, app| {
        let shared = view.read(app).shared.borrow();
        (
            shared.camera.zoom(),
            shared.camera.center_x(),
            shared.camera.center_y(),
        )
    });
    assert_eq!(after_escape, before_journal);
    // With the overlay closed the world viewport scroll path is live again.
    dispatch_scroll(cx, 260.0, 360.0, -4.0);
    let opened = cx.update(|_, app| {
        let shared = view.read(app).shared.borrow();
        (
            shared.camera.zoom(),
            shared.camera.center_x(),
            shared.camera.center_y(),
        )
    });
    assert!(
        (opened.0 - before_journal.0).abs() > 1e-4,
        "world zoom must work again after closing the overlay"
    );
}

#[test]
fn review_09_journal_fills_available_height_and_ab_buttons_are_large_and_localized() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_journal_fixture(&mut runtime, &fixture());
        runtime
    });
    cx.simulate_accessibility_activation();
    cx.simulate_resize(size(px(1440.0), px(900.0)));
    cx.update(|window, app| window.bounds_changed(app));
    cx.update(|_, app| {
        view.update(app, |runtime, cx| runtime.set_language(Language::Ru, cx));
    });
    let tree = redraw(&view, cx);
    let list = cx
        .debug_bounds("lineage-journal-list")
        .expect("journal list");
    assert!(
        list.size.height >= px(300.0),
        "journal list should use the full column height at 1440x900: {list:?}"
    );
    assert!(has_selector(&tree, "lineage-journal-row-1"));
    assert!(has_selector(&tree, "lineage-journal-row-12"));
    let pin_a = cx
        .debug_bounds("lineage-journal-pin-a-1")
        .expect("pin A bound");
    let pin_b = cx
        .debug_bounds("lineage-journal-pin-b-1")
        .expect("pin B bound");
    assert!(pin_a.size.width >= px(24.0) && pin_a.size.height >= px(24.0));
    assert!(pin_b.size.width >= px(24.0) && pin_b.size.height >= px(24.0));
    assert!(has_label_containing(&tree, "как А"));
    assert!(has_label_containing(&tree, "как Б"));
    assert!(has_label_containing(&tree, "А ·"));
    assert!(has_label_containing(&tree, "Б ·"));
    // Pinning A from a row keeps the journal open and updates the anchor.
    cx.simulate_click(pin_a.center(), Modifiers::none());
    let _ = redraw(&view, cx);
    assert_eq!(cx.update(|_, app| view.read(app).lineage.anchor_a), Some(1));
    assert_eq!(
        cx.update(|_, app| view.read(app).lineage.mode),
        LineageMode::Journal
    );
}

#[test]
fn review_08_mutation_essence_first_plane_and_details_disclosure() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_journal_fixture(&mut runtime, &fixture());
        runtime
    });
    cx.simulate_accessibility_activation();
    cx.simulate_resize(size(px(1440.0), px(1200.0)));
    cx.update(|window, app| window.bounds_changed(app));
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.set_language(Language::Ru, cx);
            let state = &mut runtime.lineage;
            state.anchor_a = Some(24);
            state.anchor_b = Some(66);
            state.selected_gene = Some(3);
            let mut view = fixture().compare_thresholds.clone();
            let shared = LineagePromoterV1 {
                logic: LineagePromoterLogicV1::Any,
                conditions: vec![
                    LineagePromoterConditionV1 {
                        source_kind: LineageConditionSourceKindV1::Channel,
                        source_index: 2,
                        op: LineageCompareOpV1::Lt,
                        threshold_q16_16: LINEAGE_Q16_ONE / 10,
                    },
                    LineagePromoterConditionV1 {
                        source_kind: LineageConditionSourceKindV1::Channel,
                        source_index: 1,
                        op: LineageCompareOpV1::Ge,
                        threshold_q16_16: 2400 * LINEAGE_Q16_ONE,
                    },
                ],
            };
            let mut breathe = view.genes[0].clone();
            breathe.index = 3;
            breathe.kind = LineageGeneDiffKindV1::Modified;
            breathe.name_left = Some("Breathe".to_owned());
            breathe.name_right = Some("Breathe".to_owned());
            breathe.promoter_changed = false;
            breathe.promoter_left = Some(shared.clone());
            breathe.promoter_right = Some(shared);
            breathe.instruction_diff_count = 1;
            breathe.instruction_count_left = Some(1);
            breathe.instruction_count_right = Some(1);
            view.genes = vec![breathe];
            view.summary = vitagene_protocol::sim_v2_queries::LineageGenomeChangeSummaryV1 {
                identical: false,
                gene_diffs: 1,
                instruction_diffs: 1,
                genes_modified: 1,
                instructions_replaced: 1,
                ..Default::default()
            };
            view.instructions = vec![LineageInstructionDiffV1 {
                gene_index: 3,
                gene_name_left: Some("Breathe".to_owned()),
                gene_name_right: Some("Breathe".to_owned()),
                pc: 0,
                kind: LineageWordDiffKindV1::Replaced,
                left_word: Some(1),
                right_word: Some(2),
                left_text: Some("CONVERT R0, ENERGY, NUTRIENTS".to_owned()),
                right_text: Some("CMP R15, R6".to_owned()),
                left_line: Some(2),
                right_line: Some(2),
                left_context: vec!["GENE Breathe".to_owned()],
                right_context: vec!["GENE Breathe".to_owned()],
            }];
            view.provenance = LineageCompareProvenanceV1 {
                event_id: Some(388),
                event_kind: Some(LineageEventKindV1::Mutation),
                event_tick: Some(388),
                confirmed: true,
            };
            view.left = state.journal_compare.as_ref().unwrap().left.clone();
            view.right = state.journal_compare.as_ref().unwrap().right.clone();
            state.journal_compare = Some(view);
            state.journal_compare_state = LineageLoadState::Loaded;
            state.journal_compare_blocker = None;
            state.details_open = false;
            state.promoter_evaluation = None;
            state.promoter_blocker = None;
            state.ensure_promoter_energy();
            cx.notify();
        });
    });
    let tree = redraw(&view, cx);
    assert!(has_label_containing(&tree, "#24 → #66 · тик 388 · Breathe"));
    assert!(has_label_containing(&tree, "CONVERT R0, ENERGY, NUTRIENTS"));
    assert!(has_label_containing(&tree, "CMP R15, R6"));
    assert!(has_label_containing(&tree, "Условие включения сохранилось"));
    assert!(has_label_containing(&tree, "CONVERT → CMP"));
    assert!(
        !has_label_containing(&tree, "GENE Breathe"),
        "context stays in disclosed technical details"
    );
    assert!(!has_label_containing(&tree, "Этот ген не изменился"));
    assert!(
        !has_label_containing(&tree, "изменено: 1")
            && !has_label_containing(&tree, "отличий команд: 1"),
        "technical counters stay out of the first plane"
    );
    assert!(has_label_containing(&tree, "1 из 1 генов отличается"));
    let toggle = cx
        .debug_bounds("lineage-details-toggle")
        .expect("details toggle");
    cx.simulate_click(toggle.center(), Modifiers::none());
    let tree = redraw(&view, cx);
    assert!(has_label_containing(&tree, "GENE Breathe"));
    assert!(has_label_containing(&tree, "Условия сторон совпадают"));
    assert!(has_label_containing(&tree, "изменено: 1"));
    assert!(has_label_containing(&tree, "отличий команд: 1"));
}

#[test]
fn review_01_ui_passport_and_journal_never_mix_pair_results() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_journal_fixture(&mut runtime, &fixture());
        runtime
    });
    cx.simulate_accessibility_activation();
    cx.simulate_resize(size(px(1440.0), px(1200.0)));
    cx.update(|window, app| window.bounds_changed(app));
    // Selected gene 0 differs in journal pair (#3/#4 => FEED modified), while
    // the passport pair (parent/founder) row for gene 0 is identical.
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.set_language(Language::Ru, cx);
            runtime.lineage.selected_gene = Some(0);
            cx.notify();
        });
    });
    let journal_tree = redraw(&view, cx);
    assert!(has_label_containing(&journal_tree, "MOVE 1"));
    assert!(has_label_containing(&journal_tree, "MOVE 4"));
    assert!(has_label_containing(&journal_tree, "Изменилось команд: 3"));
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.lineage_switch_mode(LineageMode::Map, cx);
        });
    });
    let map_tree = redraw(&view, cx);
    let passport = cx.debug_bounds("lineage-passport-panel").unwrap();
    let _ = passport;
    assert!(
        has_label_containing(&map_tree, "совпадает в обеих версиях"),
        "passport reads ONLY passport_compare for the same gene index"
    );
    assert!(!has_label_containing(&map_tree, "MOVE 4"));
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.lineage_switch_mode(LineageMode::Journal, cx);
        });
    });
    let journal_tree = redraw(&view, cx);
    assert!(has_label_containing(&journal_tree, "MOVE 4"));
}

#[test]
fn review_02_promoter_real_slider_click_focus_keyboard_and_equal_conditions() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_journal_fixture(&mut runtime, &fixture());
        runtime
    });
    cx.simulate_accessibility_activation();
    cx.simulate_resize(size(px(1440.0), px(2400.0)));
    cx.update(|window, app| window.bounds_changed(app));
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.set_language(Language::Ru, cx);
            // Keep the comparison panel short enough to bring the real slider
            // into the visible scroll viewport without scrolling tricks.
            let state = &mut runtime.lineage;
            if let Some(view) = state.journal_compare.as_mut() {
                let divide = view.genes.iter().find(|g| g.index == 2).cloned();
                if let Some(divide) = divide {
                    view.genes = vec![divide];
                }
                view.instructions.clear();
                view.constants.clear();
            }
            state.selected_gene = Some(2);
            state.promoter_energy_user_set = false;
            state.promoter_energy_initialized = false;
            state.ensure_promoter_energy();
            cx.notify();
        });
    });
    let tree = redraw(&view, cx);
    assert!(has_label_containing(&tree, "Условие стороны А"));
    assert!(has_label_containing(&tree, "Условие стороны Б"));
    let slider_bounds = cx
        .debug_bounds("lineage-promoter-slider")
        .expect("slider bounds");
    let model = cx.update(|_, app| view.read(app).lineage.promoter_slider());
    let fraction = model.fraction();
    let click_x = slider_bounds.origin.x.as_f32() + slider_bounds.size.width.as_f32() * fraction;
    let click_y = slider_bounds.origin.y.as_f32() + slider_bounds.size.height.as_f32() * 0.5;
    cx.simulate_click(gpui::point(px(click_x), px(click_y)), Modifiers::none());
    let _ = redraw(&view, cx);
    assert_eq!(
        cx.update(|_, app| view.read(app).lineage.focus_area),
        LineageFocusArea::PromoterSlider
    );
    let clicked_energy = cx.update(|_, app| view.read(app).lineage.promoter_energy_q16_16);
    assert_eq!(clicked_energy, model.value_q16_16);
    // Real keyboard events dispatched through the GPUI window (1u/4u/Home/End).
    dispatch_key(cx, "right", Modifiers::none());
    assert_eq!(
        cx.update(|_, app| view.read(app).lineage.promoter_energy_q16_16),
        clicked_energy + LINEAGE_Q16_ONE
    );
    dispatch_key(cx, "pageup", Modifiers::none());
    assert_eq!(
        cx.update(|_, app| view.read(app).lineage.promoter_energy_q16_16),
        clicked_energy + 5 * LINEAGE_Q16_ONE
    );
    dispatch_key(cx, "home", Modifiers::none());
    assert_eq!(
        cx.update(|_, app| view.read(app).lineage.promoter_energy_q16_16),
        model.min_q16_16
    );
    dispatch_key(cx, "end", Modifiers::none());
    assert_eq!(
        cx.update(|_, app| view.read(app).lineage.promoter_energy_q16_16),
        model.max_q16_16
    );
    assert!(cx.update(|_, app| view.read(app).lineage.promoter_evaluation.is_none()));

    // Equal Breathe-like promoters on both sides: both conditions rendered,
    // slider active, 41 u reaches both targets.
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            let state = &mut runtime.lineage;
            let shared = LineagePromoterV1 {
                logic: LineagePromoterLogicV1::Any,
                conditions: vec![
                    LineagePromoterConditionV1 {
                        source_kind: LineageConditionSourceKindV1::Channel,
                        source_index: 2,
                        op: LineageCompareOpV1::Lt,
                        threshold_q16_16: LINEAGE_Q16_ONE / 10,
                    },
                    LineagePromoterConditionV1 {
                        source_kind: LineageConditionSourceKindV1::Channel,
                        source_index: 1,
                        op: LineageCompareOpV1::Ge,
                        threshold_q16_16: 2400 * LINEAGE_Q16_ONE,
                    },
                ],
            };
            let mut view = state.journal_compare.as_ref().unwrap().clone();
            let mut gene = view.genes.iter().find(|g| g.index == 2).unwrap().clone();
            gene.name_left = Some("Breathe".to_owned());
            gene.name_right = Some("Breathe".to_owned());
            gene.promoter_left = Some(shared.clone());
            gene.promoter_right = Some(shared);
            gene.promoter_changed = false;
            view.genes = vec![gene];
            view.instructions.clear();
            state.journal_compare = Some(view);
            state.selected_gene = Some(2);
            state.promoter_evaluation = None;
            state.promoter_energy_user_set = false;
            state.promoter_energy_initialized = false;
            state.ensure_promoter_energy();
            state.set_promoter_energy(41 * LINEAGE_Q16_ONE);
            cx.notify();
        });
    });
    let tree = redraw(&view, cx);
    assert!(has_label_containing(&tree, "Условия сторон совпадают"));
    assert!(has_label_containing(&tree, "LIGHT < 0,1"));
    assert!(!has_label_containing(&tree, "0.1"));
    assert!(has_label_containing(&tree, "ENERGY ≥ 2400 u"));
    assert!(has_label_containing(&tree, "41 u"));
    assert!(has_selector(&tree, "lineage-promoter-slider"));
    let state = cx.update(|_, app| view.read(app).lineage.clone());
    assert_eq!(state.promoter_blocker, None);
    assert_eq!(state.promoter_energy_q16_16, 41 * LINEAGE_Q16_ONE);
    let PromoterSpec::Ready { query, .. } = state.promoter_spec(fixture().snapshot.clone()) else {
        panic!("equal promoters must evaluate both sides at 41 u");
    };
    assert_eq!(query.targets.len(), 2);
    assert_eq!(query.energy_q16_16, 41 * LINEAGE_Q16_ONE);
}

#[test]
fn review_06_ui_death_vs_branch_extinction_unknown_and_last_known_energy() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_map_fixture(&mut runtime, &fixture());
        runtime
    });
    cx.simulate_accessibility_activation();
    cx.simulate_resize(size(px(1440.0), px(1200.0)));
    cx.update(|window, app| window.bounds_changed(app));
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.set_language(Language::Ru, cx);
            let state = &mut runtime.lineage;
            let branch_alive = 100u64;
            let branch_extinct = 200u64;
            let branch_unknown = 300u64;
            for node in state.map_nodes.values_mut() {
                match node.cell_id {
                    4 => {
                        node.status = LineageLifeStatusV1::Dead;
                        node.death_tick = Some(1118);
                        node.branch_id = Some(branch_alive);
                        node.origin = LineageOriginKindV1::Division;
                        node.latest_change = Some(LineageProgramChangeV1 {
                            kind: LineageProgramChangeKindV1::InstructionChanged,
                            gene_index: Some(2),
                            gene_name: Some("Breathe".to_owned()),
                            genes_added: 0,
                            genes_removed: 0,
                            genes_modified: 1,
                            promoter_changes: 0,
                            priority_changes: 0,
                            cost_changes: 0,
                            instruction_changes: 1,
                            constant_changes: 0,
                            noncoding_changed: false,
                            mutator_changed: false,
                            alignment_assumed: true,
                            energy_threshold_before_q16_16: None,
                            energy_threshold_after_q16_16: None,
                            unavailable: false,
                        });
                    }
                    5 => {
                        node.status = LineageLifeStatusV1::Dead;
                        node.death_tick = Some(810);
                        node.branch_id = Some(branch_extinct);
                    }
                    3 => node.branch_id = Some(branch_unknown),
                    8 => node.branch_id = Some(branch_alive),
                    _ => {}
                }
            }
            let branches = vec![
                LineageBranchV1 {
                    branch_id: branch_alive,
                    lane: 1,
                    root_cell_id: Some(4),
                    fate: LineageBranchFateV1::Alive,
                    fate_confirmed: true,
                    cells_known: 2,
                    living_cells: LineageCountV1::exact(1),
                },
                LineageBranchV1 {
                    branch_id: branch_extinct,
                    lane: 2,
                    root_cell_id: Some(5),
                    fate: LineageBranchFateV1::Extinct,
                    fate_confirmed: true,
                    cells_known: 1,
                    living_cells: LineageCountV1::exact(0),
                },
                LineageBranchV1 {
                    branch_id: branch_unknown,
                    lane: 3,
                    root_cell_id: Some(3),
                    fate: LineageBranchFateV1::Unknown,
                    fate_confirmed: false,
                    cells_known: 2,
                    living_cells: LineageCountV1::unknown(),
                },
            ];
            if let Some(map) = state.map.as_mut() {
                map.branches = branches;
                map.passport.status = LineageLifeStatusV1::Dead;
                map.passport.death_tick = Some(1118);
                map.passport.death_cause = Some(LineageDeathCauseV1::MaintenanceUnpaid);
                map.passport.branch_fate = LineageBranchFateV1::Alive;
                map.passport.branch_fate_confirmed = true;
                map.passport.measured_at_tick = Some(1080);
                map.passport.energy_q16_16 = Some(229 * LINEAGE_Q16_ONE + 25_559);
                map.energy.samples.clear();
            }
            state.update_layout_cache();
            cx.notify();
        });
    });
    let tree = redraw(&view, cx);
    assert!(has_label_containing(&tree, "† 1118"));
    assert!(has_label_containing(&tree, "† 810"));
    assert!(has_label_containing(&tree, "✕ ветвь угасла"));
    assert!(has_label_containing(&tree, "? судьба ветви неизвестна"));
    assert!(
        !nodes(&tree)
            .values()
            .any(|node| node_label(node) == "Угасание"),
        "dead cell must not be labelled with branch extinction"
    );
    assert!(has_label_containing(&tree, "Погибла"));
    assert!(
        has_label_containing(&tree, "† Погибла · тик 1118"),
        "dead passport status carries one dagger and the real death tick"
    );
    assert!(
        !has_label_containing(&tree, "✕ Погибла"),
        "cell death must never use the branch-extinction cross"
    );
    assert!(
        has_label_containing(&tree, "† гибель клетки"),
        "legend shows one dagger for cell death"
    );
    assert!(
        !has_label_containing(&tree, "††"),
        "legend must not duplicate the death dagger"
    );
    assert!(
        has_label_containing(&tree, "✕ угасание ветви"),
        "confirmed branch extinction uses the cross"
    );
    assert!(
        !has_label_containing(&tree, "✕✕"),
        "legend must not duplicate the branch-extinction cross"
    );
    assert!(
        has_label_containing(&tree, "Breathe · замена команды"),
        "map caption describes the replacement essence"
    );
    assert!(
        !has_label_containing(&tree, "Команды Breathe ×1")
            && !has_label_containing(&tree, "Breathe ×1"),
        "map caption must not repeat raw change counters"
    );
    assert!(has_label_containing(
        &tree,
        "последний известный замер · тик 1080"
    ));
    assert!(has_label_containing(&tree, "229,39 u") || has_label_containing(&tree, "229,4 u"));
    // Mutation marker is in its own layer, not on the A/B badge corners.
    assert!(cx.debug_bounds("lineage-mutation-4").is_some());
    assert!(cx.debug_bounds("lineage-node-4").is_some());
}

#[test]
fn review_10_ui_energy_chart_keyboard_tooltip_ticks_division_child() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_map_fixture(&mut runtime, &fixture());
        runtime
    });
    cx.simulate_accessibility_activation();
    cx.simulate_resize(size(px(1440.0), px(900.0)));
    cx.update(|window, app| window.bounds_changed(app));
    cx.update(|_, app| {
        view.update(app, |runtime, cx| runtime.set_language(Language::Ru, cx));
        view.update(app, |runtime, cx| {
            if let Some(map) = runtime.lineage.map.as_mut() {
                map.energy.samples = vec![LineageEnergySampleV1 {
                    tick: 1860,
                    energy_q16_16: 1224 * LINEAGE_Q16_ONE + 18_350,
                    biomass_q16_16: Some(16 * LINEAGE_Q16_ONE),
                    segment: 0,
                }];
                map.passport.measured_at_tick = Some(1862);
                map.passport.energy_q16_16 = Some(1212 * LINEAGE_Q16_ONE + 17_700);
            }
            cx.notify();
        });
    });
    let tree = redraw(&view, cx);
    assert!(has_label_containing(&tree, "1224,28 u · тик 1860"));
    assert!(has_label_containing(&tree, "1212,27 u · тик 1862"));
    assert!(
        !has_label_containing(&tree, "1224.28") && !has_label_containing(&tree, "1212.27"),
        "RU decimals use a comma separator"
    );
    assert!(has_selector(&tree, "lineage-energy-chart"));
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            // Put the original multi-point series back for keyboard selection.
            install_map_fixture(runtime, &fixture());
            runtime.lineage.focus_area = LineageFocusArea::Map;
            cx.notify();
        });
    });
    let _ = redraw(&view, cx);
    dispatch_key(cx, "tab", Modifiers::none());
    assert_eq!(
        cx.update(|_, app| view.read(app).lineage.focus_area),
        LineageFocusArea::EnergyChart
    );
    dispatch_key(cx, "home", Modifiers::none());
    let tree = redraw(&view, cx);
    assert!(has_label_containing(&tree, "Выбранная точка"));
    assert!(has_label_containing(&tree, "тик 240"));
    assert!(has_label_containing(&tree, "биомасса"));
    dispatch_key(cx, "right", Modifiers::none());
    dispatch_key(cx, "right", Modifiers::none());
    let tree = redraw(&view, cx);
    assert!(has_label_containing(&tree, "тик 6240"));
    assert!(has_label_containing(&tree, "Ребёнок #5"));
    assert!(has_selector(&tree, "lineage-division-6000-5"));
    // Mouse hover selects the nearest sample and shows its tooltip.
    let chart_bounds = cx.debug_bounds("lineage-energy-chart").unwrap();
    let hover_x = chart_bounds.origin.x.as_f32() + chart_bounds.size.width.as_f32() * 0.15;
    let hover_y = chart_bounds.origin.y.as_f32() + chart_bounds.size.height.as_f32() * 0.5;
    cx.simulate_mouse_move(
        gpui::point(px(hover_x), px(hover_y)),
        None,
        Modifiers::none(),
    );
    let _ = redraw(&view, cx);
    assert!(cx.update(|_, app| view.read(app).lineage.energy_hover_index.is_some()));
    // Keyboard selection moves back to the point near division tick 6000;
    // Enter opens child #5.
    dispatch_key(cx, "home", Modifiers::none());
    dispatch_key(cx, "right", Modifiers::none());
    dispatch_key(cx, "right", Modifiers::none());
    dispatch_key(cx, "enter", Modifiers::none());
    assert_eq!(
        cx.update(|_, app| view.read(app).lineage.focus_cell_id),
        Some(5)
    );
    assert_eq!(
        cx.update(|_, app| view.read(app).lineage.mode),
        LineageMode::Map
    );
    // Return to the parent cell keeps the screen and selection path usable.
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.lineage_select_node(4, cx);
        });
    });
    assert_eq!(
        cx.update(|_, app| view.read(app).lineage.focus_cell_id),
        Some(4)
    );
}

#[test]
fn review_03_ui_stale_error_is_localized_with_single_pause_and_open_action() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_map_fixture(&mut runtime, &fixture());
        runtime
    });
    cx.simulate_accessibility_activation();
    cx.simulate_resize(size(px(1280.0), px(720.0)));
    cx.update(|window, app| window.bounds_changed(app));
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.set_language(Language::Ru, cx);
            let state = &mut runtime.lineage;
            state.anchor_a = Some(3);
            state.anchor_b = Some(4);
            state.clear_generation_data();
            state.anchor_a = Some(3);
            state.anchor_b = Some(4);
            state.head_attempts = LINEAGE_HEAD_MAX_ATTEMPTS;
            state.head_exhausted = true;
            state.head_error =
                Some("core:StaleSnapshot: snapshot does not match committed state".to_owned());
            state.map_state = LineageLoadState::Error;
            state.details_open = false;
            cx.notify();
        });
    });
    let tree = redraw(&view, cx);
    assert!(has_label_containing(
        &tree,
        "Не удалось получить согласованный снимок"
    ));
    assert!(!has_label_containing(&tree, "core:StaleSnapshot"));
    assert!(has_selector(&tree, "lineage-pause-and-open"));
    assert!(!has_selector(&tree, "lineage-pin-a"));
    assert!(!has_selector(&tree, "lineage-pin-b"));
    assert!(!has_selector(&tree, "lineage-expand-focus"));
    assert!(!has_selector(&tree, "lineage-energy-panel"));
    assert!(!has_selector(&tree, "lineage-mode-journal"));
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.lineage.mode = LineageMode::Journal;
            runtime.lineage.help_open = true;
            for key in ["1", "a", "b", "tab"] {
                runtime.lineage_handle_key(&key_event(key, Modifiers::none()), cx);
            }
            assert_eq!(runtime.lineage.mode, LineageMode::Journal);
            assert_eq!(runtime.lineage.anchor_a, Some(3));
            assert_eq!(runtime.lineage.anchor_b, Some(4));
            cx.notify();
        });
    });
    let tree = redraw(&view, cx);
    assert!(!has_selector(&tree, "lineage-help-panel"));
    assert!(!has_selector(&tree, "lineage-swap-ab"));
    assert!(!has_selector(&tree, "lineage-journal-list"));
    assert!(has_selector(&tree, "lineage-pause-and-open"));
    let details = cx.debug_bounds("lineage-generation-details").unwrap();
    cx.simulate_click(details.center(), Modifiers::none());
    let tree = redraw(&view, cx);
    assert!(has_label_containing(&tree, "core:StaleSnapshot"));
    assert_eq!(
        cx.update(|_, app| view.read(app).bridge.status().state),
        SimState::Paused,
        "showing/opening the error never changes pause/speed"
    );
    let pause_button = cx.debug_bounds("lineage-pause-and-open").unwrap();
    cx.simulate_click(pause_button.center(), Modifiers::none());
    let state = cx.update(|_, app| view.read(app).lineage.clone());
    assert!(!state.head_exhausted);
    assert_eq!(state.head_attempts, 0);
    assert_eq!(state.focus_cell_id, Some(4));
    assert_eq!(state.anchor_a, Some(3));
    assert_eq!(state.anchor_b, Some(4));
    assert!(state.head_request_needed || state.head_request_id.is_some());
    assert_eq!(
        cx.update(|_, app| view.read(app).bridge.status().state),
        SimState::Paused
    );
}

#[test]
fn review_11_ui_founder_original_genome_and_header_plural_without_loading() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_map_fixture(&mut runtime, &fixture());
        runtime
    });
    cx.simulate_accessibility_activation();
    cx.simulate_resize(size(px(960.0), px(640.0)));
    cx.update(|window, app| window.bounds_changed(app));
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.set_language(Language::Ru, cx);
            let state = &mut runtime.lineage;
            if let Some(map) = state.map.as_mut() {
                map.passport.origin = LineageOriginKindV1::Founder;
                map.passport.parent_cell_id = None;
                map.passport.parent_genome_at_division = None;
                map.passport.genome = Some(fixture().genomes.founder.clone());
                map.passport.birth_depth = Some(0);
            }
            state.passport_target = PassportCompareTarget::FounderGenome;
            state.passport_compare = None;
            state.passport_compare_state = LineageLoadState::Idle;
            state.passport_compare_error = None;
            state.passport_compare_blocker = Some(LineageCompareBlocker::FounderBaseGenome);
            state.passport_compare_request_needed = false;
            state.selected_gene = None;
            cx.notify();
        });
    });
    let tree = redraw(&view, cx);
    assert!(has_label_containing(&tree, "Исходный геном"));
    assert!(has_label_containing(&tree, "Сравнить с…"));
    assert!(!has_label_containing(&tree, "загрузка…"));
    assert!(has_selector(&tree, "lineage-compare-picker"));
    assert!(!has_selector(&tree, "lineage-compare-cell-2"));
    // At 960 px the passport is below the chart, outside the visible area.
    cx.simulate_resize(size(px(1440.0), px(900.0)));
    cx.update(|window, app| window.bounds_changed(app));
    let _ = redraw(&view, cx);
    let picker = cx.debug_bounds("lineage-compare-picker").unwrap();
    cx.simulate_click(picker.center(), Modifiers::none());
    assert!(has_selector(&redraw(&view, cx), "lineage-compare-cell-2"));
    // Compact header shows family, cell and snapshot tick; plural forms fixed.
    assert!(has_label_containing(&tree, "8 клеток"));
    assert!(has_label_containing(&tree, "тик снимка"));
    assert!(!has_label_containing(&tree, "1 ветвей"));
    assert!(!has_label_containing(&tree, "2 ветвей"));
    // Passport child/descendant rows separate children from all descendants.
    assert!(has_label_containing(&tree, "Дети · 1, жив 1"));
    assert!(has_label_containing(&tree, "Все потомки · 1, жив 1"));
    assert!(!has_label_containing(&tree, "Делений"));
}

// ---------------------------------------------------------------------------
// Scripted bridge source for live-generation/head/stale acceptance tests
// ---------------------------------------------------------------------------

use crate::sim_bridge::{
    BridgeConfig, FrameSource, SourceOutput, V2BridgeError, V2BridgeResult, V2QueryMode,
};
use std::sync::{Arc, Mutex};
use vitagene_protocol::sim::{
    ControlStateV1, FrameKindV1, FrameSubscriptionV1, FrameSummaryV1, SIM_FRAME_SCHEMA_VERSION_V1,
    SimCommandV1, SimErrorCode, SimErrorV1, SimFrameV1, SimReplyResultV1, SubscribeFramesCommandV1,
    SubscriptionId,
};

#[derive(Default)]
struct LivePlan {
    running: bool,
    allow_head: bool,
    stale_map_calls: u32,
    head: Option<SnapshotRefV1>,
    tick: u64,
    revision: u64,
    stale_generation: u32,
    /// Reject every non-head query whose snapshot is not the current tick.
    strict_snapshots: bool,
    /// GetLineageHead resolves the current plan tick/revision as the head.
    head_follows_tick: bool,
    /// Ticks advanced on every source poll while allowed.
    poll_ticks: u64,
    allow_poll_advance: bool,
}

#[derive(Default)]
struct LiveRecord {
    queries: Vec<String>,
    controls: Vec<String>,
}

struct LiveLineageSource {
    fixture: SharedLineageFixtureV1,
    plan: Arc<Mutex<LivePlan>>,
    record: Arc<Mutex<LiveRecord>>,
    frame_id: u64,
}

impl LiveLineageSource {
    fn frame(&mut self, state: SimState) -> SimFrameV1 {
        let plan = self.plan.lock().unwrap();
        let tick = plan.tick;
        let revision = plan.revision;
        drop(plan);
        self.frame_id += 1;
        SimFrameV1 {
            schema_version: SIM_FRAME_SCHEMA_VERSION_V1,
            frame_id: self.frame_id,
            frame_kind: FrameKindV1::Full,
            base_frame_id: None,
            world_id: WorldId::from_bytes(*b"vitagene-lineage"),
            branch_id: self.fixture.snapshot.branch_id,
            world_epoch: self.fixture.snapshot.world_epoch,
            revision,
            tick,
            summary: FrameSummaryV1 {
                cell_count: 0,
                bond_count: 0,
                field_tile_count: 0,
                state,
                speed_numerator: 1,
                speed_denominator: 1,
                sim_time_q32_32: 0,
                median_birth_depth_q16_16: None,
                max_birth_depth: 1,
            },
            cells: Vec::new(),
            bonds: Vec::new(),
            field_tiles: Vec::new(),
        }
    }

    fn stale_error(detail: &str) -> V2BridgeError {
        V2BridgeError::Sim(SimErrorV1 {
            code: SimErrorCode::StaleSnapshot,
            retryable: true,
            detail: detail.to_owned(),
        })
    }

    fn check_strict_snapshot(
        plan: &LivePlan,
        snapshot: &SnapshotRefV1,
    ) -> Result<(), V2BridgeError> {
        if plan.strict_snapshots
            && (snapshot.tick != plan.tick || snapshot.revision != plan.revision)
        {
            return Err(Self::stale_error(
                "core:StaleSnapshot: snapshot does not match committed state",
            ));
        }
        Ok(())
    }
}

impl FrameSource for LiveLineageSource {
    fn label(&self) -> &'static str {
        "LIVE LINEAGE SCRIPTED TEST SOURCE"
    }

    fn apply_command(
        &mut self,
        command: SimCommandV1,
        emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<SimReplyResultV1, SimErrorV1> {
        match command {
            SimCommandV1::SubscribeFrames(SubscribeFramesCommandV1 { .. }) => {
                let running = self.plan.lock().unwrap().running;
                let state = if running {
                    SimState::Running
                } else {
                    SimState::Paused
                };
                emit(SourceOutput::Frame(self.frame(state)));
                Ok(SimReplyResultV1::FrameSubscription(FrameSubscriptionV1 {
                    subscription_id: SubscriptionId(1),
                    frame_kind: FrameKindV1::Full,
                    max_rate_hz: 30,
                }))
            }
            SimCommandV1::Pause => {
                self.record
                    .lock()
                    .unwrap()
                    .controls
                    .push("Pause".to_owned());
                {
                    let mut plan = self.plan.lock().unwrap();
                    plan.running = false;
                    plan.allow_head = true;
                }
                let tick = self.plan.lock().unwrap().tick;
                emit(SourceOutput::Frame(self.frame(SimState::Paused)));
                Ok(SimReplyResultV1::Control(ControlStateV1 {
                    state: SimState::Paused,
                    tick,
                    speed_numerator: 1,
                    speed_denominator: 1,
                }))
            }
            SimCommandV1::Play => {
                self.record.lock().unwrap().controls.push("Play".to_owned());
                Err(SimErrorV1 {
                    code: SimErrorCode::InvalidState,
                    retryable: false,
                    detail: "play not expected in lineage test".to_owned(),
                })
            }
            SimCommandV1::SetSpeed(speed) => {
                self.record.lock().unwrap().controls.push(format!(
                    "SetSpeed {}:{}",
                    speed.numerator, speed.denominator
                ));
                Err(SimErrorV1 {
                    code: SimErrorCode::InvalidState,
                    retryable: false,
                    detail: "speed change not expected in lineage test".to_owned(),
                })
            }
            SimCommandV1::Step(step) => {
                self.record
                    .lock()
                    .unwrap()
                    .controls
                    .push(format!("Step {}", step.count));
                Err(SimErrorV1 {
                    code: SimErrorCode::InvalidState,
                    retryable: false,
                    detail: "step not expected in lineage test".to_owned(),
                })
            }
            other => {
                self.record
                    .lock()
                    .unwrap()
                    .controls
                    .push(format!("{other:?}"));
                Err(SimErrorV1 {
                    code: SimErrorCode::InvalidState,
                    retryable: false,
                    detail: "unexpected control command".to_owned(),
                })
            }
        }
    }

    fn poll(&mut self, _elapsed: std::time::Duration, _emit: &mut dyn FnMut(SourceOutput)) {
        let mut plan = self.plan.lock().unwrap();
        if plan.running && plan.allow_poll_advance && plan.poll_ticks > 0 {
            plan.tick = plan.tick.saturating_add(plan.poll_ticks);
            plan.revision = plan.revision.saturating_add(plan.poll_ticks);
        }
    }

    fn apply_v2_query(
        &mut self,
        _request_id: u128,
        payload: SimV2QueryPayloadV1,
        _mode: V2QueryMode,
        _emit: &mut dyn FnMut(SourceOutput),
    ) -> Result<V2BridgeResult, V2BridgeError> {
        let mut record = self.record.lock().unwrap();
        match payload {
            SimV2QueryPayloadV1::GetLineageHead(query) => {
                record.queries.push(format!(
                    "GetLineageHead ref={}:{} token={}",
                    query.snapshot.tick,
                    query.snapshot.revision,
                    query.snapshot.snapshot_token.is_some()
                ));
                let mut plan = self.plan.lock().unwrap();
                if !plan.allow_head {
                    plan.stale_generation = plan.stale_generation.saturating_add(1);
                    return Err(Self::stale_error("core:StaleSnapshot: head unavailable"));
                }
                let head = if plan.head_follows_tick {
                    let head = SnapshotRefV1 {
                        world_epoch: self.fixture.snapshot.world_epoch,
                        branch_id: self.fixture.snapshot.branch_id,
                        tick: plan.tick,
                        revision: plan.revision,
                        snapshot_token: None,
                    };
                    plan.head = Some(head.clone());
                    head
                } else {
                    plan.head.clone().expect("configured live head snapshot")
                };
                Ok(V2BridgeResult::LineageHead(Box::new(LineageHeadViewV1 {
                    snapshot: head,
                })))
            }
            SimV2QueryPayloadV1::GetLineageMap(query) => {
                record.queries.push(format!(
                    "GetLineageMap cell={} tick={} rev={}",
                    query.cell_id, query.snapshot.tick, query.snapshot.revision
                ));
                let mut plan = self.plan.lock().unwrap();
                Self::check_strict_snapshot(&plan, &query.snapshot)?;
                if plan.stale_map_calls > 0 {
                    plan.stale_map_calls -= 1;
                    plan.tick += 5;
                    plan.revision += 5;
                    let tick = plan.tick;
                    let revision = plan.revision;
                    if let Some(head) = plan.head.as_mut() {
                        head.tick = tick;
                        head.revision = revision;
                    }
                    return Err(Self::stale_error(
                        "core:StaleSnapshot: snapshot does not match committed state",
                    ));
                }
                drop(plan);
                let mut view = self.fixture.map.clone();
                view.snapshot = query.snapshot.clone();
                view.focus_cell_id = query.cell_id;
                view.passport.cell_id = query.cell_id;
                view.energy.cell_id = query.cell_id;
                Ok(V2BridgeResult::LineageMap(Box::new(view)))
            }
            SimV2QueryPayloadV1::GetLineageJournal(query) => {
                record.queries.push(format!(
                    "GetLineageJournal focus={} tick={} rev={}",
                    query.focus_cell_id, query.snapshot.tick, query.snapshot.revision
                ));
                Self::check_strict_snapshot(&self.plan.lock().unwrap(), &query.snapshot)?;
                let mut view = self.fixture.journal.clone();
                view.snapshot = query.snapshot.clone();
                view.focus_cell_id = query.focus_cell_id;
                Ok(V2BridgeResult::LineageJournal(Box::new(view)))
            }
            SimV2QueryPayloadV1::CompareGenomes(query) => {
                record.queries.push(format!(
                    "CompareGenomes tick={} rev={}",
                    query.snapshot.tick, query.snapshot.revision
                ));
                Self::check_strict_snapshot(&self.plan.lock().unwrap(), &query.snapshot)?;
                let mut view = if query.context.is_some() {
                    self.fixture.compare_parent_child.clone()
                } else {
                    self.fixture.compare_thresholds.clone()
                };
                view.snapshot = query.snapshot.clone();
                view.left = query.left.clone();
                view.right = query.right.clone();
                Ok(V2BridgeResult::GenomeComparison(Box::new(view)))
            }
            SimV2QueryPayloadV1::EvaluatePromoters(query) => {
                record.queries.push(format!(
                    "EvaluatePromoters tick={} rev={} targets={}",
                    query.snapshot.tick,
                    query.snapshot.revision,
                    query.targets.len()
                ));
                Self::check_strict_snapshot(&self.plan.lock().unwrap(), &query.snapshot)?;
                let mut view = self.fixture.promoter_evaluation.clone();
                view.snapshot = query.snapshot.clone();
                view.energy_q16_16 = query.energy_q16_16;
                if view.targets.len() >= query.targets.len() {
                    for (target, requested) in view.targets.iter_mut().zip(query.targets.iter()) {
                        target.genome = requested.genome.clone();
                        target.cell_id = requested.cell_id;
                        target.gene_index = requested.gene_index;
                        for condition in &mut target.conditions {
                            condition.value_q16_16 = Some(query.energy_q16_16);
                        }
                        for input in &mut target.inputs {
                            input.value_q16_16 = Some(query.energy_q16_16);
                        }
                    }
                }
                Ok(V2BridgeResult::PromoterEvaluation(Box::new(view)))
            }
            SimV2QueryPayloadV1::GetLineageRelationship(query) => {
                record.queries.push(format!(
                    "GetLineageRelationship tick={} rev={}",
                    query.snapshot.tick, query.snapshot.revision
                ));
                Self::check_strict_snapshot(&self.plan.lock().unwrap(), &query.snapshot)?;
                let mut view = self.fixture.relationship_siblings.clone();
                view.snapshot = query.snapshot.clone();
                view.left_cell_id = query.left_cell_id;
                view.right_cell_id = query.right_cell_id;
                Ok(V2BridgeResult::LineageRelationship(Box::new(view)))
            }
            _ => Err(V2BridgeError::Sim(SimErrorV1 {
                code: SimErrorCode::InvalidPayload,
                retryable: false,
                detail: "unsupported live lineage test query".to_owned(),
            })),
        }
    }
}

fn live_source(
    fixture: &SharedLineageFixtureV1,
    plan: Arc<Mutex<LivePlan>>,
    record: Arc<Mutex<LiveRecord>>,
) -> SimBridge {
    SimBridge::spawn(
        Box::new(LiveLineageSource {
            fixture: fixture.clone(),
            plan,
            record,
            frame_id: 0,
        }),
        BridgeConfig {
            frame_rate_hz: 30,
            command_queue_capacity: 128,
            repository_path: None,
        },
    )
}

fn wait_ui<F>(view: &Entity<VitageneDesktop>, cx: &mut VisualTestContext, mut ready: F)
where
    F: FnMut(&VitageneDesktop) -> bool,
{
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut ticks = 0u32;
    loop {
        let ok = cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.poll_bridge(Instant::now());
                runtime.lineage_drive(cx);
                ready(runtime)
            })
        });
        if ok {
            return;
        }
        ticks += 1;
        let _ = ticks;
        assert!(
            Instant::now() < deadline,
            "timed out waiting for live lineage UI state"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn review_03_live_open_uses_head_snapshot_retries_stale_and_pause_and_open_is_explicit() {
    let fixture = fixture();
    let world_key = test_key(&fixture);
    let plan = Arc::new(Mutex::new(LivePlan {
        running: true,
        allow_head: true,
        stale_map_calls: 1,
        head: Some(SnapshotRefV1 {
            world_epoch: fixture.snapshot.world_epoch,
            branch_id: fixture.snapshot.branch_id,
            tick: 700,
            revision: 70,
            snapshot_token: None,
        }),
        tick: 700,
        revision: 70,
        stale_generation: 0,
        ..Default::default()
    }));
    let record = Arc::new(Mutex::new(LiveRecord::default()));
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(
            window,
            cx,
            live_source(&fixture, plan.clone(), record.clone()),
        );
        runtime.poll_requested = false;
        runtime
    });
    cx.simulate_accessibility_activation();
    cx.simulate_resize(size(px(1280.0), px(720.0)));
    cx.update(|window, app| window.bounds_changed(app));
    wait_ui(&view, cx, |runtime| {
        runtime.bridge.status().world_id == Some(WorldId::from_bytes(*b"vitagene-lineage"))
    });
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.lineage_open_for(4, LineageEntryOrigin::Inspector, cx);
        });
    });
    // First map reply is stale: one automatic retry requests a new head and
    // finishes on tick 705 without any Pause/Play/Step/SetSpeed command.
    wait_ui(&view, cx, |runtime| {
        runtime.lineage.map.is_some()
            && runtime.lineage.head_attempts == 1
            && !runtime.lineage.head_exhausted
    });
    let state = cx.update(|_, app| view.read(app).lineage.clone());
    assert_eq!(
        state.generation_snapshot.as_ref().map(|s| s.tick),
        Some(705)
    );
    assert_eq!(state.focus_cell_id, Some(4));
    assert_eq!(
        cx.update(|_, app| view.read(app).bridge.status().state),
        SimState::Running,
        "automatic stale retry never pauses the world"
    );
    {
        let rec = record.lock().unwrap();
        assert!(
            rec.controls.is_empty(),
            "no control command during open/retry: {:?}",
            rec.controls
        );
        let heads: Vec<&String> = rec
            .queries
            .iter()
            .filter(|q| q.starts_with("GetLineageHead"))
            .collect();
        assert_eq!(heads.len(), 2, "two bounded head attempts: {heads:?}");
        let first_map_pos = rec
            .queries
            .iter()
            .position(|q| q.starts_with("GetLineageMap"))
            .expect("map query");
        let first_head_pos = rec
            .queries
            .iter()
            .position(|q| q.starts_with("GetLineageHead"))
            .expect("head query");
        assert!(first_head_pos < first_map_pos, "head must precede map");
        let maps: Vec<&String> = rec
            .queries
            .iter()
            .filter(|q| q.starts_with("GetLineageMap"))
            .collect();
        assert!(maps.iter().any(|q| q.contains("tick=700 rev=70")));
        assert!(
            maps.iter().any(|q| q.contains("tick=705 rev=75")),
            "retry uses fresh head snapshot: {maps:?}"
        );
    }

    // Switch to Journal: every part of this generation uses tick 705/rev 75.
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.lineage_switch_mode(LineageMode::Journal, cx);
        });
    });
    wait_ui(&view, cx, |runtime| {
        runtime.lineage.journal.is_some()
            && runtime.lineage.journal_compare.is_some()
            && runtime.lineage.relationship.is_some()
    });
    {
        let rec = record.lock().unwrap();
        for prefix in [
            "GetLineageJournal",
            "CompareGenomes",
            "GetLineageRelationship",
        ] {
            assert!(
                rec.queries
                    .iter()
                    .any(|q| q.starts_with(prefix) && q.contains("tick=705 rev=75")),
                "{prefix} must use the same generation snapshot: {:?}",
                rec.queries
            );
        }
        let first_head_pos = rec
            .queries
            .iter()
            .rposition(|q| q.starts_with("GetLineageHead"))
            .unwrap();
        let journal_pos = rec
            .queries
            .iter()
            .position(|q| q.starts_with("GetLineageJournal"))
            .unwrap();
        assert!(first_head_pos < journal_pos);
        assert!(rec.controls.is_empty());
    }
    assert_eq!(
        *world_key.branch_id.as_ref().unwrap(),
        fixture.snapshot.branch_id
    );

    // Exhausted stale generation: localized message + single explicit action.
    plan.lock().unwrap().allow_head = false;
    cx.update(|_, app| {
        view.update(app, |runtime, _cx| {
            runtime.lineage.retry_generation();
        });
    });
    wait_ui(&view, cx, |runtime| runtime.lineage.head_exhausted);
    assert_eq!(
        cx.update(|_, app| view.read(app).bridge.status().state),
        SimState::Running,
        "exhaustion does not auto-pause"
    );
    assert!(record.lock().unwrap().controls.is_empty());
    cx.update(|_, app| {
        view.update(app, |runtime, cx| runtime.set_language(Language::Ru, cx));
    });
    let tree = redraw(&view, cx);
    assert!(has_selector(&tree, "lineage-banner-exhausted"));
    assert!(has_selector(&tree, "lineage-pause-and-open"));
    assert!(!has_label_containing(&tree, "core:StaleSnapshot"));
    let pause_bounds = cx
        .debug_bounds("lineage-pause-and-open")
        .expect("pause-and-open button bounds");
    cx.simulate_click(pause_bounds.center(), Modifiers::none());
    wait_ui(&view, cx, |runtime| runtime.lineage.map.is_some());
    let rec = record.lock().unwrap();
    assert_eq!(
        rec.controls,
        vec!["Pause".to_owned()],
        "only explicit Pause, never Play/Step/SetSpeed"
    );
    drop(rec);
    assert_eq!(
        cx.update(|_, app| view.read(app).bridge.status().state),
        SimState::Paused
    );
    let state = cx.update(|_, app| view.read(app).lineage.clone());
    assert_eq!(state.focus_cell_id, Some(4));
    assert_eq!(
        state.return_point.as_ref().map(|rp| rp.origin),
        Some(LineageEntryOrigin::Inspector)
    );
    assert!(!state.head_exhausted);
    let _ = redraw(&view, cx);
    dispatch_key(cx, "escape", Modifiers::none());
    assert_eq!(cx.update(|_, app| view.read(app).ui.overlay), Overlay::None);
}

#[test]
fn review_03_live_open_dispatches_generation_immediately_without_frame_delay() {
    let fixture = fixture();
    let plan = Arc::new(Mutex::new(LivePlan {
        running: true,
        allow_head: true,
        strict_snapshots: true,
        head_follows_tick: true,
        poll_ticks: 2,
        allow_poll_advance: true,
        tick: 700,
        revision: 70,
        ..Default::default()
    }));
    let record = Arc::new(Mutex::new(LiveRecord::default()));
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(
            window,
            cx,
            live_source(&fixture, plan.clone(), record.clone()),
        );
        runtime.poll_requested = false;
        runtime
    });
    cx.simulate_accessibility_activation();
    cx.simulate_resize(size(px(1280.0), px(720.0)));
    cx.update(|window, app| window.bounds_changed(app));
    wait_ui(&view, cx, |runtime| {
        runtime.bridge.status().world_id == Some(WorldId::from_bytes(*b"vitagene-lineage"))
            && runtime.bridge.status().state == SimState::Running
    });

    // The world advances two ticks on every 30 Hz source poll. The bounded
    // synchronous generation must still deliver head -> map -> compare on one
    // pinned tick before returning from the open action (no next-frame wait).
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.lineage_open_for(4, LineageEntryOrigin::Inspector, cx);
            assert!(
                runtime.lineage.map.is_some(),
                "map must load immediately on open at 1x"
            );
            assert!(!runtime.lineage.head_exhausted);
        });
    });
    let state = cx.update(|_, app| view.read(app).lineage.clone());
    let generation = state
        .generation_snapshot
        .clone()
        .expect("pinned generation");
    let map = state.map.clone().expect("map");
    assert_eq!(map.snapshot, generation);
    assert_eq!(map.passport.cell_id, 4);
    assert_eq!(map.energy.cell_id, 4);
    assert_eq!(
        state.passport_compare.as_ref().map(|view| &view.snapshot),
        Some(&generation),
        "passport compare uses the same generation snapshot"
    );
    assert_eq!(
        cx.update(|_, app| view.read(app).bridge.status().state),
        SimState::Running,
        "opening never pauses the world"
    );
    {
        let rec = record.lock().unwrap();
        assert!(
            rec.controls.is_empty(),
            "no Pause/Play/Step/SetSpeed controls during open: {:?}",
            rec.controls
        );
        for prefix in ["GetLineageMap", "CompareGenomes"] {
            assert!(
                rec.queries.iter().any(|q| q.starts_with(prefix)
                    && q.contains(&format!(
                        "tick={} rev={}",
                        generation.tick, generation.revision
                    ))),
                "{prefix} must use the head snapshot immediately: {:?}",
                rec.queries
            );
        }
        let head_pos = rec
            .queries
            .iter()
            .rposition(|q| q.starts_with("GetLineageHead"))
            .expect("head query");
        let map_pos = rec
            .queries
            .iter()
            .rposition(|q| q.starts_with("GetLineageMap"))
            .expect("map query");
        let compare_pos = rec
            .queries
            .iter()
            .rposition(|q| q.starts_with("CompareGenomes"))
            .expect("compare query");
        assert!(head_pos < map_pos && map_pos < compare_pos);
    }

    // More than one tick passes between UI frames: the already delivered
    // generation stays consistent on its own tick and the world keeps moving.
    std::thread::sleep(Duration::from_millis(120));
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.poll_bridge(Instant::now());
            runtime.lineage_drive(cx);
        });
    });
    let state = cx.update(|_, app| view.read(app).lineage.clone());
    assert_eq!(state.generation_snapshot.as_ref(), Some(&generation));
    assert_eq!(
        state.map.as_ref().map(|map| &map.snapshot),
        Some(&generation)
    );
    assert_eq!(
        cx.update(|_, app| view.read(app).bridge.status().state),
        SimState::Running
    );
    assert!(record.lock().unwrap().controls.is_empty());

    // Explicit retry after ticks moved starts a fresh generation and loads the
    // map synchronously on the new tick as well.
    let tick_after = plan.lock().unwrap().tick;
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            runtime.lineage.retry_generation();
            runtime.lineage_drive(cx);
        });
    });
    let state = cx.update(|_, app| view.read(app).lineage.clone());
    let refreshed = state.map.clone().expect("map after retry");
    assert!(refreshed.snapshot.tick >= tick_after);
    assert_eq!(
        state.generation_snapshot.as_ref(),
        Some(&refreshed.snapshot)
    );
    assert!(!state.head_exhausted);
    assert!(record.lock().unwrap().controls.is_empty());
}

/// Stand-alone counter to keep test names unique in debug logs.
#[allow(dead_code)]
static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

#[allow(dead_code)]
fn next_id() -> u64 {
    TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
}

#[test]
fn journal_promoter_input_units_and_decimal_entry() {
    use vitagene_genome::Channel;
    for channel in Channel::ALL {
        let value = format_promoter_value(
            Language::Ru,
            LineageConditionSourceKindV1::Channel,
            channel as u8,
            16 * LINEAGE_Q16_ONE,
        );
        assert_eq!(
            value,
            match channel {
                Channel::Energy => "16 u",
                Channel::Biomass | Channel::Nutrients | Channel::Toxins | Channel::Waste => "16 q",
                Channel::Age => "16 тиков",
                _ => "16",
            },
            "{channel:?}"
        );
    }
    let slider = PromoterSliderModel {
        value_q16_16: 0,
        min_q16_16: 0,
        max_q16_16: 2408 * LINEAGE_Q16_ONE,
        step_q16_16: LINEAGE_Q16_ONE,
    };
    for value in [0, 41, 2399, 2400, 2408] {
        assert_eq!(
            slider.parse_input(&value.to_string()),
            Some(value * LINEAGE_Q16_ONE)
        );
    }
    assert_eq!(slider.parse_input("41,5"), Some(83 * LINEAGE_Q16_ONE / 2));
    assert_eq!(slider.parse_input("41.50"), slider.parse_input("41,5"));
    for invalid in ["", "-1", "1.5.0", "24,001", "2408,01", "32768", "1e2"] {
        assert_eq!(slider.parse_input(invalid), None);
    }
}

#[test]
fn journal_compact_compare_keyboard_and_stable_pending_slider() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_journal_fixture(&mut runtime, &fixture());
        runtime
    });
    cx.simulate_resize(size(px(1440.0), px(900.0)));
    cx.update(|window, app| {
        window.bounds_changed(app);
        view.update(app, |runtime, cx| runtime.set_language(Language::Ru, cx));
    });
    let tree = redraw(&view, cx);
    assert!(has_label_containing(&tree, "#4 · тик 18240"));
    assert!(!has_label_containing(&tree, "задано игроком"));
    assert!(has_selector(&tree, "lineage-anchor-a"));
    assert!(!has_selector(&tree, "lineage-anchor-a-3"));
    for result in ["lineage-promoter-result-a", "lineage-promoter-result-b"] {
        let bounds = cx.debug_bounds(result).expect("visible result");
        assert!(bounds.origin.y + bounds.size.height <= px(900.0));
    }
    let slider = cx.debug_bounds("lineage-promoter-slider").unwrap();
    let input = cx.debug_bounds("lineage-promoter-input").unwrap();
    cx.simulate_click(input.center(), Modifiers::none());
    for key in ["1", "2", "backspace", "escape"] {
        dispatch_key(cx, key, Modifiers::none());
    }
    let _ = redraw(&view, cx);
    cx.update(|_, app| {
        let runtime = view.read(app);
        assert_eq!(runtime.ui.overlay, Overlay::LineageExplorer);
        assert_eq!(runtime.lineage.mode, LineageMode::Journal);
        assert_eq!(runtime.lineage.promoter_input, None);
        assert!(!runtime.lineage.promoter_energy_user_set);
    });
    for key in ["enter", "4", "2", "enter"] {
        dispatch_key(cx, key, Modifiers::none());
    }
    let tree = redraw(&view, cx);
    assert!(has_label_containing(
        &tree,
        "Вручную · исходно 41 u · #4 · тик 18240"
    ));
    cx.update(|_, app| {
        let state = &view.read(app).lineage;
        assert_eq!(state.promoter_energy_q16_16, 42 * LINEAGE_Q16_ONE);
        assert!(state.promoter_energy_user_set);
        assert!(state.promoter_evaluation.is_none());
    });
    assert_eq!(cx.debug_bounds("lineage-promoter-slider"), Some(slider));
    let dest = gpui::point(
        slider.origin.x + slider.size.width * 0.75,
        slider.center().y,
    );
    cx.simulate_mouse_down(slider.center(), MouseButton::Left, Modifiers::none());
    let _ = redraw(&view, cx);
    let mid = cx.update(|_, app| {
        assert!(view.read(app).lineage_slider_drag);
        view.read(app).lineage.promoter_energy_q16_16
    });
    cx.simulate_mouse_move(dest, Some(MouseButton::Left), Modifiers::none());
    let _ = redraw(&view, cx);
    cx.simulate_mouse_up(dest, MouseButton::Left, Modifiers::none());
    let _ = redraw(&view, cx);
    cx.update(|_, app| {
        let runtime = view.read(app);
        assert!(runtime.lineage.promoter_energy_q16_16 > mid);
        assert!(!runtime.lineage_slider_drag);
    });
    assert_eq!(cx.debug_bounds("lineage-promoter-slider"), Some(slider));
    let anchor = cx.debug_bounds("lineage-anchor-a").unwrap();
    cx.simulate_click(anchor.center(), Modifiers::none());
    let tree = redraw(&view, cx);
    assert!(has_selector(&tree, "lineage-anchor-a-3"));
    assert!(!has_selector(&tree, "lineage-anchor-b-4"));
}

#[test]
fn journal_energy_source_tracks_focus_and_last_measurement() {
    let mut app = TestAppContext::single();
    let (view, cx) = app.add_window_view(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        install_journal_fixture(&mut runtime, &fixture());
        runtime.lineage.promoter_details_open = true;
        runtime
    });
    cx.simulate_resize(size(px(1440.0), px(900.0)));
    cx.update(|window, app| {
        window.bounds_changed(app);
        view.update(app, |runtime, cx| runtime.set_language(Language::Ru, cx));
    });
    let tree = redraw(&view, cx);
    // Both sides use the focused cell's energy, even though A is cell #3.
    assert!(has_label_containing(
        &tree,
        "ENERGY ≥ 56 u · нет · 41 u · #4 · тик 18240"
    ));
    assert!(has_label_containing(
        &tree,
        "ENERGY ≥ 32 u · да · 41 u · #4 · тик 18240"
    ));
    assert!(!has_label_containing(&tree, "задано игроком"));
    cx.update(|_, app| {
        view.update(app, |runtime, cx| {
            let state = &mut runtime.lineage;
            assert!(state.set_promoter_energy(42 * LINEAGE_Q16_ONE));
            let mut map = state.map.clone().unwrap();
            state.set_mode(LineageMode::Map);
            state.select_cell(2);
            assert!(state.promoter_measurement().is_none());
            map.passport.cell_id = 2;
            map.focus_cell_id = 2;
            map.passport.status = LineageLifeStatusV1::Dead;
            map.passport.energy_q16_16 = Some(21 * LINEAGE_Q16_ONE);
            map.passport.measured_at_tick = Some(780);
            state.map = Some(map);
            state.set_mode(LineageMode::Journal);
            assert_eq!(state.anchor_a, Some(3));
            assert_eq!(state.anchor_b, Some(4));
            assert!(!state.promoter_energy_user_set);
            assert_eq!(state.promoter_slider().value_q16_16, 21 * LINEAGE_Q16_ONE);
            cx.notify();
        });
    });
    let tree = redraw(&view, cx);
    assert!(has_label_containing(
        &tree,
        "#2 · последний замер на тике 780"
    ));
    assert!(!has_label_containing(&tree, "Вручную"));
}
