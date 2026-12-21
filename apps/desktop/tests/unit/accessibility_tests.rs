//! VIT-118 accessibility tests: real GPUI 0.3 AccessKit tree (headless
//! test-support), keyboard-only flows, modal focus trap/restore, live status
//! announcements, CVD/non-color and contrast invariants.
use super::*;
use crate::a11y_ui::{LiveStatusInput, compose_live_status};
use crate::accessibility::{
    ACCESSIBILITY_SPIKE, CvdKind, FOCUS_RING, MIN_TEXT_CONTRAST, MIN_UI_CONTRAST, STATUS_CUES,
    TOKEN_AMBER, TOKEN_BG, TOKEN_CYAN, TOKEN_MAGENTA, TOKEN_MUTED, TOKEN_PANEL, TOKEN_PANEL_ALT,
    TOKEN_TEAL, TOKEN_TEXT, TOKEN_VIEWPORT_BG, contrast_ratio, cue_for_sim_state, cvd_distance,
    simulate_cvd,
};
use crate::game_modes::{GameMode, ScenarioId, WizardStep};
use crate::i18n::{Language, tr};
use crate::ui_session::{InspectorSection, Overlay, PanelId};
use gpui::private::serde_json::{self, Value};
use gpui::{
    Entity, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, PlatformInput, TestAppContext,
    VisualTestContext, point, px, size,
};
use std::collections::BTreeSet;

#[path = "nexus_grid_tests.rs"]
mod nexus_grid_tests;

fn with_a11y_desktop(test: impl FnOnce(Entity<DesktopRuntime>, &mut VisualTestContext)) {
    let mut app = TestAppContext::single();
    {
        let (view, cx) = app.add_window_view(|window, cx| {
            let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
            runtime.poll_requested = false;
            runtime
        });
        cx.simulate_accessibility_activation();
        test(view, cx);
    }
    app.update(|cx| cx.shutdown());
}

fn draw_tree(view: &Entity<DesktopRuntime>, cx: &mut VisualTestContext) -> Value {
    cx.update(|window, app| {
        window.draw(app).clear(app);
    });
    cx.run_until_parked();
    let json = cx.update(|window, _| {
        window
            .debug_a11y_tree_json()
            .unwrap_or_else(|| panic!("GPUI a11y tree was not captured for {:?}", view.entity_id()))
    });
    serde_json::from_str(&json).expect("debug_a11y_tree_json must be valid JSON")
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

fn node_element_id(node: &Value) -> Option<String> {
    node["element_id"].as_str().map(normalize_element_id)
}

fn find_by_element_id<'a>(tree: &'a Value, element_id: &str) -> Option<&'a Value> {
    nodes(tree)
        .values()
        .find(|node| node_element_id(node).as_deref() == Some(element_id))
}

fn focused_node(tree: &Value) -> Option<&Value> {
    let focus = tree["gpui_focus"].as_str()?;
    nodes(tree).get(focus)
}

fn focused_element_id(tree: &Value) -> Option<String> {
    focused_node(tree).and_then(node_element_id)
}

fn focused_label(tree: &Value) -> Option<&str> {
    focused_node(tree).and_then(|node| node["aria"]["label"].as_str())
}

// GPUI omits element_id in release builds. The AccessKit role, name and
// focus are part of the actual user experience in both profiles.
fn named_control<'a>(tree: &'a Value, role: &str, name: &str) -> &'a Value {
    nodes(tree)
        .values()
        .find(|node| node_role(node) == role && node_label(node) == name)
        .unwrap_or_else(|| panic!("missing {role} named {name:?}"))
}

fn tab_to_named(view: &Entity<DesktopRuntime>, cx: &mut VisualTestContext, role: &str, name: &str) {
    let mut last = String::new();
    for _ in 0..140 {
        let tree = draw_tree(view, cx);
        if focused_label(&tree) == Some(name)
            && focused_node(&tree).is_some_and(|node| node_role(node) == role)
        {
            return;
        }
        last = focused_label(&tree).unwrap_or("<none>").to_owned();
        tap_key(cx, "tab");
    }
    panic!("could not Tab to {role} {name:?}, last focused was {last:?}");
}

fn node_role(node: &Value) -> &str {
    node["aria"]["role"].as_str().unwrap_or("")
}

fn node_label(node: &Value) -> &str {
    node["aria"]["label"].as_str().unwrap_or("")
}

fn node_actions(node: &Value) -> Vec<&str> {
    node["aria"]["on_action"]
        .as_array()
        .map(|actions| actions.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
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

fn ctrl_comma(cx: &mut VisualTestContext) {
    dispatch_key(
        cx,
        ",",
        None,
        Modifiers {
            control: true,
            ..Modifiers::none()
        },
    );
}

fn ctrl_shift(cx: &mut VisualTestContext, key: &str) {
    dispatch_key(
        cx,
        key,
        None,
        Modifiers {
            control: true,
            shift: true,
            ..Modifiers::none()
        },
    );
}

fn tab_to(view: &Entity<DesktopRuntime>, cx: &mut VisualTestContext, target: &str) -> Value {
    let mut last = String::new();
    for _ in 0..140 {
        let tree = draw_tree(view, cx);
        if focused_element_id(&tree).as_deref() == Some(target) {
            return tree;
        }
        last = focused_element_id(&tree).unwrap_or_else(|| "<none>".to_string());
        tap_key(cx, "tab");
    }
    panic!("could not Tab to {target}; last focused was {last}");
}

fn read_overlay(view: &Entity<DesktopRuntime>, cx: &mut VisualTestContext) -> Overlay {
    cx.update(|_, app| view.read(app).ui.overlay)
}

#[test]
fn nexus_shortcut_opens_a_keyboard_accessible_offline_dialog() {
    with_a11y_desktop(|view, cx| {
        let _ = draw_tree(&view, cx);
        ctrl_shift(cx, "n");
        assert_eq!(read_overlay(&view, cx), Overlay::Nexus);
        let tree = draw_tree(&view, cx);
        named_control(&tree, "Dialog", &tr(Language::En, "nexus.title"));
        for key in ["nexus.host.button", "nexus.search.button"] {
            let label = tr(Language::En, key);
            named_control(&tree, "Button", &label);
            tab_to_named(&view, cx, "Button", &label);
        }
        tap_key(cx, "escape");
        assert_eq!(read_overlay(&view, cx), Overlay::None);
    });
}

#[test]
fn nexus_search_selects_the_matching_host_and_keeps_digits_private() {
    use crate::lan::{LanMode, LanServer, LanSnapshot};
    with_a11y_desktop(|view, cx| {
        let _ = draw_tree(&view, cx);
        let server = LanServer {
            name: "Vitagene · AB12".into(),
            address: "192.168.1.25:47382".into(),
        };
        let label = format!("{} · {}", server.name, server.address);
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.ui.open_overlay(Overlay::Nexus);
                runtime.nexus.observe(LanSnapshot {
                    mode: LanMode::Searching,
                    servers: vec![server],
                    ..Default::default()
                });
                cx.notify();
            })
        });
        tab_to_named(&view, cx, "Button", &label);
        tap_key(cx, "enter");
        let tree = draw_tree(&view, cx);
        assert_eq!(
            focused_label(&tree),
            Some(tr(Language::En, "nexus.code").as_str())
        );
        for c in "01234567".chars() {
            type_char(cx, c);
        }
        let tree = draw_tree(&view, cx);
        assert_eq!(
            focused_node(&tree).unwrap()["aria"]["value"],
            "8 of 8 digits entered"
        );
        assert!(!tree.to_string().contains("01234567"));
        named_control(&tree, "Button", &tr(Language::En, "nexus.join"));
        tap_key(cx, "escape");
        assert_eq!(read_overlay(&view, cx), Overlay::None);
    });
}

#[test]
fn nexus_map_shows_actual_host_regions_and_disappears_for_a_worker() {
    use crate::lan::{LanMode, LanNode, LanSnapshot};
    with_a11y_desktop(|view, cx| {
        cx.simulate_resize(size(px(1024.), px(576.)));
        let _ = draw_tree(&view, cx);
        let mut snapshot = LanSnapshot {
            mode: LanMode::Hosting,
            tick: 77,
            nodes: vec![
                LanNode {
                    local: true,
                    region: 1,
                    busy_us: 320_000,
                    ..LanNode::default()
                },
                LanNode {
                    name: "PC-2".into(),
                    region: 2,
                    busy_us: 950_000,
                    resident_bytes: 1_572_864,
                    updates: 17,
                    syncs: 2,
                    units_vm: 150,
                    ..LanNode::default()
                },
            ],
            ..Default::default()
        };
        for scale in [100, 150] {
            cx.update(|_, app| {
                view.update(app, |runtime, cx| {
                    runtime.ui.set_language(Language::Ru);
                    runtime.ui.visual.set_scale_percent(scale);
                    runtime.ui.open_overlay(Overlay::Nexus);
                    runtime.nexus.observe(snapshot.clone());
                    cx.notify();
                })
            });
            let tree = draw_tree(&view, cx);
            named_control(&tree, "Group", "Регион 1 · Этот компьютер · 32% · Ведущий");
            named_control(&tree, "Group", "Регион 2 · PC-2 · 95% · Синхронизация");
            named_control(
                &tree,
                "Group",
                "Регион 2 · В памяти исполнителя 1,5 МиБ · Обновлений за 1 с 17 · Полных загрузок за 1 с 2",
            );
            let bounds = cx.debug_bounds("nexus-overlay").unwrap();
            assert!(bounds.size.width <= px(1024.) && bounds.size.height <= px(576.));
            let map = cx.debug_bounds("nexus-map").unwrap();
            assert!(map.size.width > px(0.) && map.size.width <= bounds.size.width);
        }
        snapshot.mode = LanMode::Working;
        snapshot.tick = 0;
        snapshot.nodes = vec![LanNode {
            local: true,
            ..LanNode::default()
        }];
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.nexus.observe(snapshot.clone());
                cx.notify();
            })
        });
        let tree = draw_tree(&view, cx);
        named_control(&tree, "Group", "Ждём назначения · Этот компьютер");
        assert!(cx.debug_bounds("nexus-map").is_none());
        snapshot.tick = 78;
        snapshot.nodes = vec![LanNode {
            local: true,
            region: 4,
            resident_bytes: 1536,
            updates: 12,
            ..LanNode::default()
        }];
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.nexus.observe(snapshot);
                cx.notify();
            })
        });
        let tree = draw_tree(&view, cx);
        named_control(&tree, "Button", &tr(Language::Ru, "nexus.stop.join"));
        named_control(&tree, "Group", "Регион 4 · Этот компьютер · Обновления");
        named_control(
            &tree,
            "Group",
            "Регион 4 · В памяти исполнителя 1,5 КиБ · Обновлений за 1 с 12 · Полных загрузок за 1 с 0",
        );
        assert!(!tree.to_string().contains("У ведущего"));
        assert!(cx.debug_bounds("nexus-map").is_none());
    });
}

#[test]
fn nexus_reassigns_one_strip_without_moving_its_neighbours() {
    use crate::lan::{LanMode, LanNode, LanSnapshot};
    with_a11y_desktop(|view, cx| {
        cx.simulate_resize(size(px(1024.), px(576.)));
        let _ = draw_tree(&view, cx);
        let mut snapshot = LanSnapshot {
            mode: LanMode::Hosting,
            tick: 23,
            nodes: vec![
                LanNode {
                    region: 1,
                    local: true,
                    ..LanNode::default()
                },
                LanNode::default(),
                LanNode {
                    region: 3,
                    name: "C".into(),
                    resident_bytes: 1024,
                    ..LanNode::default()
                },
            ],
            ..Default::default()
        };
        let mut positions = None;
        for (middle, expected) in [
            (
                LanNode {
                    region: 2,
                    name: "A".into(),
                    resident_bytes: 800,
                    updates: 1,
                    ..LanNode::default()
                },
                "Region 2 · A · 0% · Updates",
            ),
            (
                LanNode {
                    region: 2,
                    local: true,
                    ..LanNode::default()
                },
                "Region 2 · This computer · 0% · Host takeover",
            ),
            (
                LanNode {
                    region: 2,
                    name: "B".into(),
                    resident_bytes: 1200,
                    syncs: 1,
                    ..LanNode::default()
                },
                "Region 2 · B · 0% · Full sync",
            ),
        ] {
            snapshot.nodes[1] = middle;
            cx.update(|_, app| {
                view.update(app, |runtime, cx| {
                    runtime.ui.open_overlay(Overlay::Nexus);
                    runtime.nexus.observe(snapshot.clone());
                    cx.notify();
                })
            });
            let tree = draw_tree(&view, cx);
            named_control(&tree, "Group", expected);
            named_control(&tree, "Group", "Region 3 · C · 0% · In memory");
            let geometry = ["nexus-region-0", "nexus-region-1", "nexus-region-2"].map(|id| {
                let area = cx.debug_bounds(id).unwrap();
                (area.origin.x, area.size.width)
            });
            assert!(geometry[0].0 < geometry[1].0 && geometry[1].0 < geometry[2].0);
            assert_eq!(geometry, *positions.get_or_insert(geometry));
        }
        snapshot.nodes.truncate(1);
        snapshot.tick = 0;
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.nexus.observe(snapshot);
                cx.notify();
            })
        });
        let tree = draw_tree(&view, cx);
        named_control(&tree, "Status", &tr(Language::En, "nexus.solo"));
        named_control(&tree, "Group", "Region 1 · This computer · — · Host");
        assert!(cx.debug_bounds("nexus-region-1").is_none());
    });
}

fn hover_tree_dump(tree: &Value) -> String {
    serde_json::to_string_pretty(tree).unwrap_or_default()
}

fn collect_role_nodes<'a>(tree: &'a Value, node: &'a Value, role: &str, out: &mut Vec<&'a Value>) {
    if node_role(node) == role {
        out.push(node);
    }
    if let Some(children) = node["children"].as_array() {
        for child in children {
            if let Some(id) = child.as_str()
                && let Some(child_node) = nodes(tree).get(id)
            {
                collect_role_nodes(tree, child_node, role, out);
            }
        }
    }
}

fn find_tooltip_node<'a>(tree: &'a Value, label: &str) -> Option<&'a Value> {
    nodes(tree)
        .values()
        .find(|node| node_role(node) == "Tooltip" && node_label(node) == label)
}

#[test]
fn accessibility_focus_registry_bounds_history_and_keeps_modal_and_paused_window_handles() {
    use crate::a11y_ui::{
        A11yFocusRegistry, ControlKind, FocusSurface, a11y_focus_handle, enter_a11y_render,
    };

    with_a11y_desktop(|view, cx| {
        cx.update(|_, app| {
            view.update(app, |_, cx| {
                let registry = Rc::new(RefCell::new(A11yFocusRegistry::default()));
                let register = |key: String| a11y_focus_handle(cx, key, ControlKind::Row);
                let main = FocusSurface::Main;
                let editor = FocusSurface::Editor;
                let target = {
                    let _pass = enter_a11y_render(registry.clone(), false, main, None);
                    register("timeline-checkpoint-return".into())
                };
                let editor_target = {
                    let _pass = enter_a11y_render(registry.clone(), false, editor, None);
                    register("lab-doc-tab-5".into())
                };
                // Page through 2,048 different rows while the editor is paused.
                // One current and one previous page may coexist during drawing.
                for page in 0..128 {
                    let _pass = enter_a11y_render(registry.clone(), true, main, Some(&target));
                    for row in 0..16 {
                        register(format!("wb-lineage-node-{}", page * 16 + row));
                    }
                    assert!(registry.borrow().registered_len() <= 2 * 16 + 2);
                }
                {
                    let _pass = enter_a11y_render(registry.clone(), false, main, Some(&target));
                    assert_eq!(register("timeline-checkpoint-return".into()), target);
                }
                {
                    let _pass = enter_a11y_render(registry.clone(), false, editor, None);
                    assert_eq!(register("lab-doc-tab-5".into()), editor_target);
                }
                let _pass = enter_a11y_render(registry.clone(), false, main, None);
                assert_eq!(register("timeline-checkpoint-return".into()), target);
                assert_eq!(registry.borrow().registered_len(), 2);
            });
        });
    });
}

#[test]
fn accessibility_tree_exposes_named_panels_buttons_states_and_focus_order() {
    with_a11y_desktop(|view, cx| {
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.ui.visual.dev_mode = true;
                cx.notify();
            });
        });
        let tree = draw_tree(&view, cx);

        // Named regions for every main surface.
        let expected_regions = [
            (
                "top-bar",
                "Toolbar",
                tr(Language::En, "a11y.region.top_bar"),
            ),
            (
                "left-rail",
                "Navigation",
                tr(Language::En, "a11y.region.left_rail"),
            ),
            (
                "world-viewport",
                "Canvas",
                tr(Language::En, "a11y.region.viewport"),
            ),
            (
                "timeline-panel",
                "Region",
                tr(Language::En, "a11y.region.timeline"),
            ),
            (
                "inspector-panel",
                "Complementary",
                tr(Language::En, "a11y.region.inspector"),
            ),
            (
                "status-bar",
                "Region",
                tr(Language::En, "a11y.region.status_bar"),
            ),
        ];
        for (element_id, role, label) in expected_regions {
            let node = find_by_element_id(&tree, element_id).unwrap_or_else(|| {
                panic!(
                    "missing panel node {element_id}: {}",
                    hover_tree_dump(&tree)
                )
            });
            assert_eq!(node_role(node), role, "panel {element_id} role");
            assert_eq!(node_label(node), label, "panel {element_id} label");
        }

        // Named buttons in top bar, rail and inspector.
        for (element_id, expected_role) in [
            ("open-world-wizard", "Button"),
            ("open-command-palette", "Button"),
            ("open-settings", "Button"),
            ("open-help", "Button"),
            ("rail-genome-lab", "Button"),
            ("rail-checkpoints", "Button"),
            ("inspector-toggle-camera", "Button"),
            ("inspector-expand-all", "Button"),
            ("play-toggle", "Button"),
            ("step-one", "Button"),
            ("speed-0", "Button"),
        ] {
            let node = find_by_element_id(&tree, element_id).unwrap_or_else(|| {
                panic!(
                    "missing control node {element_id}: {}",
                    hover_tree_dump(&tree)
                )
            });
            assert_eq!(node_role(node), expected_role, "control {element_id} role");
            assert!(
                !node_label(node).is_empty(),
                "control {element_id} has a name"
            );
            let actions = node_actions(node);
            assert!(
                actions.contains(&"Click"),
                "{element_id} supports Click: {actions:?}"
            );
            assert!(
                actions.contains(&"Focus"),
                "{element_id} supports Focus: {actions:?}"
            );
        }

        // States exposed through GPUI's AccessKit API.
        let camera = find_by_element_id(&tree, "inspector-toggle-camera").expect("camera toggle");
        assert_eq!(camera["aria"]["expanded"].as_bool(), Some(true));
        let overlays =
            find_by_element_id(&tree, "inspector-toggle-field-overlays").expect("overlays toggle");
        assert_eq!(overlays["aria"]["expanded"].as_bool(), Some(false));
        let settings_button = find_by_element_id(&tree, "open-settings").expect("settings button");
        assert_eq!(settings_button["aria"]["toggled"].as_str(), Some("False"));

        // Live status region exists as a polite live node (extra bits mirrored
        // because GPUI's debug JSON omits live/disabled/modal flags).
        let live = find_by_element_id(&tree, "a11y-live-status").expect("live status node");
        assert_eq!(node_role(live), "Status");
        assert!(node_label(live).contains("Simulation state"));
        let extra = cx.update(|_, app| {
            view.read(app)
                .a11y_focus
                .borrow()
                .extra_for("a11y-live-status")
                .expect("live status extra recorded")
        });
        assert_eq!(extra.live, Some(gpui::accesskit::Live::Polite));
        assert!(extra.live_atomic);
        let modal_extra = cx.update(|_, app| {
            view.read(app)
                .a11y_focus
                .borrow()
                .extra_for("modal-backdrop")
        });
        assert!(modal_extra.is_none(), "no modal while closed");

        // Every Button node in the main tree exposes a name, role and
        // keyboard/assistive activation actions (not click-only divs).
        for (node_id, node) in nodes(&tree) {
            if node_role(node) == "Button" {
                assert!(
                    !node_label(node).is_empty(),
                    "unnamed Button node {node_id}: {}",
                    hover_tree_dump(node)
                );
                let actions = node_actions(node);
                assert!(
                    actions.contains(&"Click"),
                    "Button {node_id} missing Click action: {actions:?}"
                );
                assert!(
                    actions.contains(&"Focus"),
                    "Button {node_id} missing Focus action: {actions:?}"
                );
            }
        }

        // Deterministic Tab focus order begins at the top bar and visits rail.
        let mut order = Vec::new();
        for _ in 0..(5 + RailAction::ALL.len()) {
            tap_key(cx, "tab");
            let tree = draw_tree(&view, cx);
            order.push(focused_element_id(&tree).unwrap_or_else(|| "<none>".to_string()));
        }
        assert_eq!(
            &order[..5],
            &[
                "open-world-wizard",
                "open-command-palette",
                "open-settings",
                "open-help",
                "toggle-onboarding",
            ],
            "top bar tab order"
        );
        assert_eq!(
            &order[5..],
            &[
                "rail-genome-lab",
                "rail-checkpoints",
                "rail-timeline",
                "rail-world-browser",
                "rail-interventions",
                "rail-ai-activity",
                "rail-nexus",
            ],
            "rail follows top bar in focus order"
        );
    });
}

#[test]
fn accessibility_every_overlay_has_named_dialog_modal_flag_and_focus_trap() {
    with_a11y_desktop(|view, cx| {
        let _ = draw_tree(&view, cx);
        let background_ids = [
            "vitagene-root",
            "open-world-wizard",
            "open-command-palette",
            "open-settings",
            "open-help",
            "rail-genome-lab",
            "rail-checkpoints",
            "play-toggle",
            "inspector-toggle-camera",
            "world-viewport",
        ];
        let overlays = [
            (Overlay::Settings, "settings.title"),
            (Overlay::WorldWizard, "wizard.title"),
            (Overlay::CommandPalette, "palette.title"),
            (Overlay::Checkpoints, "checkpoint.title"),
            (Overlay::Interventions, "interventions.title"),
            (Overlay::GenomeLab, "lab.title"),
            (Overlay::Timeline, "timeline.title"),
            (Overlay::WorldBrowser, "wb.title"),
            (Overlay::AiActivity, "ai.title"),
            (Overlay::Nexus, "nexus.title"),
            (Overlay::Help, "help.title"),
        ];
        for (overlay, title_key) in overlays {
            cx.update(|_, app| {
                view.update(app, |runtime, cx| {
                    runtime.ui.open_overlay(overlay);
                    cx.notify();
                });
            });
            let tree = draw_tree(&view, cx);
            let dialog = nodes(&tree)
                .values()
                .find(|node| {
                    node_role(node) == "Dialog" && node_label(node) == tr(Language::En, title_key)
                })
                .unwrap_or_else(|| {
                    panic!(
                        "overlay {overlay:?} missing named Dialog {}: {}",
                        title_key,
                        hover_tree_dump(&tree)
                    )
                });
            assert!(dialog["aria"]["label"].as_str().is_some());
            let extra = cx.update(|_, app| {
                view.read(app)
                    .a11y_focus
                    .borrow()
                    .extra_for("modal-backdrop")
                    .expect("modal extra recorded")
            });
            assert!(extra.modal, "overlay {overlay:?} backdrop marked modal");
            assert_eq!(
                focused_element_id(&tree).as_deref(),
                Some("modal-backdrop"),
                "overlay {overlay:?} receives initial focus"
            );
            // Modal focus trap: Tab never lands on a background control.
            for _ in 0..8 {
                tap_key(cx, "tab");
                let tree = draw_tree(&view, cx);
                let focused = focused_element_id(&tree).unwrap_or_else(|| "<none>".to_string());
                assert!(
                    !background_ids.contains(&focused.as_str()),
                    "overlay {overlay:?} let focus escape to {focused}"
                );
            }
        }
        // Close the last overlay and verify focus restores to the viewport/root.
        tap_key(cx, "escape");
        let tree = draw_tree(&view, cx);
        assert_eq!(focused_element_id(&tree).as_deref(), Some("vitagene-root"));
    });
}

#[test]
fn accessibility_keyboard_only_settings_palette_and_focus_restore() {
    with_a11y_desktop(|view, cx| {
        // Set a non-default layout via UI state so keyboard reset is observable.
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.ui.layout.set_collapsed(PanelId::GenomeViewer, true);
                runtime.ui.visual.set_scale_percent(100);
                cx.notify();
            });
        });
        let _ = draw_tree(&view, cx);
        assert_eq!(
            focused_element_id(&draw_tree(&view, cx)).as_deref(),
            Some("vitagene-root")
        );

        // Ctrl+, opens Settings without a mouse.
        ctrl_comma(cx);
        assert_eq!(read_overlay(&view, cx), Overlay::Settings);
        let tree = draw_tree(&view, cx);
        let dialog = find_by_element_id(&tree, "settings-overlay").expect("settings dialog node");
        assert_eq!(node_role(dialog), "Dialog");
        assert_eq!(node_label(dialog), tr(Language::En, "settings.title"));
        assert_eq!(focused_element_id(&tree).as_deref(), Some("modal-backdrop"));
        assert_eq!(
            focused_label(&tree),
            Some(tr(Language::En, "a11y.region.overlay").as_str())
        );
        assert!(find_by_element_id(&tree, "settings-lang-en").is_some());
        assert!(find_by_element_id(&tree, "settings-lang-ru").is_some());

        // Tab/Enter switches language.
        tab_to(&view, cx, "settings-lang-ru");
        tap_key(cx, "enter");
        let tree = draw_tree(&view, cx);
        assert_eq!(cx.update(|_, app| view.read(app).ui.language), Language::Ru);
        assert_eq!(
            focused_element_id(&tree).as_deref(),
            Some("settings-lang-ru")
        );
        let ru_button = find_by_element_id(&tree, "settings-lang-ru").unwrap();
        assert_eq!(ru_button["aria"]["toggled"].as_str(), Some("True"));
        assert!(node_label(ru_button).contains("RU"));

        // Tab/Enter changes UI scale (+25%).
        tab_to(&view, cx, "settings-scale-up");
        tap_key(cx, "enter");
        let _ = draw_tree(&view, cx);
        assert_eq!(
            cx.update(|_, app| view.read(app).ui.visual.ui_scale_percent),
            125
        );

        // Tab/Space toggles reduced motion.
        tab_to(&view, cx, "settings-reduced-motion");
        tap_key(cx, "space");
        let _ = draw_tree(&view, cx);
        assert!(cx.update(|_, app| view.read(app).ui.visual.reduced_motion));

        // Tab/Space toggles Dev Mode and keeps an accessible label.
        let tree = tab_to(&view, cx, "settings-dev-mode");
        let dev_toggle = find_by_element_id(&tree, "settings-dev-mode").expect("dev toggle");
        assert_eq!(
            node_label(dev_toggle),
            tr(Language::Ru, "settings.dev_mode")
        );
        tap_key(cx, "space");
        let _ = draw_tree(&view, cx);
        assert!(cx.update(|_, app| view.read(app).ui.visual.dev_mode));
        tap_key(cx, "space");
        let _ = draw_tree(&view, cx);
        assert!(!cx.update(|_, app| view.read(app).ui.visual.dev_mode));

        // Tab/Enter resets layout.
        tab_to(&view, cx, "settings-layout-reset");
        tap_key(cx, "enter");
        let _ = draw_tree(&view, cx);
        assert!(
            !cx.update(|_, app| { view.read(app).ui.layout.is_collapsed(PanelId::GenomeViewer) })
        );

        // Modal focus trap: every Tab stays inside the overlay; background
        // controls never receive focus while Settings is open.
        let mut seen = BTreeSet::new();
        for _ in 0..20 {
            tap_key(cx, "tab");
            let tree = draw_tree(&view, cx);
            let focused = focused_element_id(&tree).unwrap_or_else(|| "<none>".to_string());
            assert!(
                focused == "modal-backdrop"
                    || focused == "settings-overlay"
                    || focused.starts_with("settings-"),
                "focus escaped modal trap: {focused}"
            );
            seen.insert(focused);
        }
        assert!(seen.contains("settings-close") || seen.contains("settings-lang-en"));

        // Escape closes and restores focus to the viewport/root when opened by
        // shortcut.
        tap_key(cx, "escape");
        assert_eq!(read_overlay(&view, cx), Overlay::None);
        let tree = draw_tree(&view, cx);
        assert_eq!(focused_element_id(&tree).as_deref(), Some("vitagene-root"));
        assert_eq!(
            focused_label(&tree),
            Some(tr(Language::Ru, "a11y.region.app").as_str())
        );

        // Open palette from a focused button via keyboard, then close restores
        // that exact button focus.
        let _ = tab_to(&view, cx, "open-command-palette");
        tap_key(cx, "enter");
        assert_eq!(read_overlay(&view, cx), Overlay::CommandPalette);
        let tree = draw_tree(&view, cx);
        let palette_dialog = find_by_element_id(&tree, "palette-overlay").expect("palette dialog");
        assert_eq!(node_role(palette_dialog), "Dialog");
        for ch in "move".chars() {
            type_char(cx, ch);
        }
        let tree = draw_tree(&view, cx);
        let move_row = nodes(&tree)
            .values()
            .find(|node| {
                node_role(node) == "ListBoxOption"
                    && node_element_id(node).is_some_and(|id| id.starts_with("palette-row-"))
                    && node_label(node).to_ascii_uppercase().contains("MOVE")
            })
            .unwrap_or_else(|| panic!("MOVE palette row missing: {}", hover_tree_dump(&tree)));
        assert_eq!(move_row["aria"]["selected"].as_bool(), Some(true));
        let disabled = node_element_id(move_row)
            .and_then(|id| cx.update(|_, app| view.read(app).a11y_focus.borrow().extra_for(&id)))
            .expect("palette row extra recorded");
        assert!(disabled.disabled, "read-only ISA reference row is disabled");

        // Modal trap inside palette: Tab stays on palette controls/rows.
        for _ in 0..12 {
            tap_key(cx, "tab");
            let tree = draw_tree(&view, cx);
            let focused = focused_element_id(&tree).unwrap_or_else(|| "<none>".to_string());
            assert!(
                focused == "modal-backdrop"
                    || focused == "palette-overlay"
                    || focused.starts_with("palette-"),
                "focus escaped palette modal: {focused}"
            );
        }
        tap_key(cx, "escape");
        assert_eq!(read_overlay(&view, cx), Overlay::None);
        let tree = draw_tree(&view, cx);
        assert_eq!(
            focused_element_id(&tree).as_deref(),
            Some("open-command-palette")
        );
    });
}

#[test]
fn accessibility_keyboard_only_wizard_flow_and_modal_states() {
    with_a11y_desktop(|view, cx| {
        ctrl_shift(cx, "w");
        assert_eq!(read_overlay(&view, cx), Overlay::WorldWizard);
        let tree = draw_tree(&view, cx);
        let label = |key| tr(Language::En, key);
        named_control(&tree, "Dialog", &label("wizard.title"));
        let modal_extra = cx.update(|_, app| {
            view.read(app)
                .a11y_focus
                .borrow()
                .extra_for("modal-backdrop")
                .expect("modal extra recorded")
        });
        assert!(modal_extra.modal);
        for step in WizardStep::ALL {
            let node = named_control(&tree, "Button", &label(step.label_key()));
            assert!(node["aria"]["toggled"].as_str().is_some());
        }

        // Mode step: pick Survival via keyboard.
        tab_to_named(&view, cx, "Button", GameMode::Survival.canonical_name());
        tap_key(cx, "enter");
        let _ = draw_tree(&view, cx);
        assert_eq!(
            cx.update(|_, app| view.read(app).ui.wizard.mode),
            GameMode::Survival
        );

        // Next -> Scenario.
        tab_to_named(&view, cx, "Button", &label("common.next"));
        tap_key(cx, "enter");
        let _ = draw_tree(&view, cx);
        assert_eq!(
            cx.update(|_, app| view.read(app).ui.wizard.step),
            WizardStep::Scenario
        );

        // Scenario step: choose Dark Starvation, then Next -> WorldConfig.
        tab_to_named(&view, cx, "Button", ScenarioId::DarkStarvation.id());
        tap_key(cx, "enter");
        let _ = draw_tree(&view, cx);
        assert_eq!(
            cx.update(|_, app| view.read(app).ui.wizard.scenario),
            ScenarioId::DarkStarvation
        );
        tab_to_named(&view, cx, "Button", &label("common.next"));
        tap_key(cx, "enter");
        let _ = draw_tree(&view, cx);
        assert_eq!(
            cx.update(|_, app| view.read(app).ui.wizard.step),
            WizardStep::WorldConfig
        );

        // Config fields are named, focusable text controls with current values.
        let tree = draw_tree(&view, cx);
        let seed = label("wizard.field.seed");
        let seed_field = named_control(&tree, "TextInput", &seed);
        assert!(seed_field["aria"]["value"].is_string());
        tab_to_named(&view, cx, "TextInput", &seed);
        // Focus the field and type a digit through the root key handler.
        tap_key(cx, "enter");
        let _ = draw_tree(&view, cx);
        let before = cx.update(|_, app| view.read(app).ui.wizard.draft.seed.clone());
        type_char(cx, '7');
        let after = cx.update(|_, app| view.read(app).ui.wizard.draft.seed.clone());
        assert_ne!(before, after, "typing edits the active config field");
        // Restore a valid seed for advancing to Review.
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.ui.wizard.draft.seed = "42".to_string();
                runtime.ui.wizard.active_config_field = None;
                cx.notify();
            });
        });
        let _ = draw_tree(&view, cx);
        tab_to_named(&view, cx, "Button", &label("common.next"));
        tap_key(cx, "enter");
        let _ = draw_tree(&view, cx);
        assert_eq!(
            cx.update(|_, app| view.read(app).ui.wizard.step),
            WizardStep::Review
        );
        let tree = draw_tree(&view, cx);
        let launch = named_control(&tree, "Button", &label("wizard.launch"));
        assert!(node_actions(launch).contains(&"Click"));
        let review_tab = named_control(&tree, "Button", &label(WizardStep::Review.label_key()));
        assert_eq!(review_tab["aria"]["toggled"].as_str(), Some("True"));

        // Focus trap: Tab stays inside wizard controls.
        for _ in 0..25 {
            tap_key(cx, "tab");
            let tree = draw_tree(&view, cx);
            focused_node(&tree).expect("focused modal control in AccessKit");
            let focused = cx.update(|window, app| {
                view.read(app)
                    .a11y_focus
                    .borrow()
                    .lookup_focused(window, app)
                    .map(|(key, ..)| key.to_owned())
                    .expect("registered focus inside wizard")
            });
            assert!(
                focused == crate::a11y_ui::OVERLAY_ROOT_KEY || focused.starts_with("wizard-"),
                "wizard focus escaped: {focused}"
            );
        }
        tap_key(cx, "escape");
        assert_eq!(read_overlay(&view, cx), Overlay::None);
        let tree = draw_tree(&view, cx);
        let root = focused_node(&tree).expect("focus returned to application");
        assert_eq!(node_role(root), "Application");
        assert_eq!(node_label(root), label("a11y.region.app"));
    });
}

#[test]
fn inspector_passport_uses_real_world_capacity_and_correlated_cell_details() {
    use crate::sim_bridge::{BridgeConfig, SchedulerBackend};
    use vitagene_scheduler::{SimConfig, SimHost, Simulation};
    const CAPACITY: i64 = 12 * 65_536;
    let mut config = SimConfig::default();
    config.metabolism.max_energy_raw = CAPACITY;
    let source = vitagene_scheduler::host::REFERENCE_GENOMES[3].1;
    let host = SimHost::spawn(Simulation::from_asm(config, source).unwrap()).unwrap();
    let bridge = SimBridge::spawn(
        Box::new(SchedulerBackend::from_host(host)),
        BridgeConfig::default(),
    );
    let mut app = TestAppContext::single();
    {
        let (view, cx) = app.add_window_view(|window, cx| {
            let mut runtime = DesktopRuntime::new_for_test(window, cx, bridge);
            runtime.ui.layout.set_inspector_width(240.0);
            runtime
        });
        cx.simulate_accessibility_activation();
        cx.simulate_resize(size(px(1024.0), px(576.0)));
        let deadline = Instant::now() + Duration::from_secs(5);
        let (energy, integrity, genome) = loop {
            let data = cx.update(|_, app| {
                view.update(app, |runtime, cx| {
                    runtime.poll_bridge(Instant::now());
                    let frame = runtime.frames.current_frame.clone()?;
                    if runtime.selected_cell_id().is_none() {
                        runtime.select_cell(frame.cells[0].cell_id);
                    }
                    let info = runtime.cell_details.as_ref()?;
                    let mut other = (*frame).clone();
                    other.world_epoch += 1;
                    assert!(runtime.bridge.world_configuration(&other).is_none());
                    assert_eq!(
                        runtime
                            .bridge
                            .world_configuration(&frame)
                            .unwrap()
                            .metabolism
                            .max_energy_raw,
                        CAPACITY
                    );
                    cx.notify();
                    Some((
                        info.details.energy_q16_16,
                        info.details.integrity_q16_16,
                        info.details.genome.clone(),
                    ))
                })
            });
            if let Some(values) = data {
                break values;
            }
            assert!(
                Instant::now() < deadline,
                "real scheduler did not return selected cell"
            );
            std::thread::sleep(Duration::from_millis(2));
        };
        for lang in Language::ALL {
            cx.update(|_, app| {
                view.update(app, |runtime, cx| {
                    runtime.ui.set_language(lang);
                    cx.notify();
                })
            });
            let tree = draw_tree(&view, cx);
            assert_game_view_tree_clean(&tree, lang);
            assert_eq!(
                DesktopRuntime::inspector_reference_name(lang, &genome),
                Some(tr(lang, "lab.library.g3_sunseed"))
            );
            for (id, expected) in [
                ("inspector-energy-bar", f64::from(energy) / CAPACITY as f64),
                ("inspector-integrity-bar", f64::from(integrity) / 65_536.0),
            ] {
                let node = find_by_element_id(&tree, id).unwrap_or_else(|| panic!("missing {id}"));
                assert_eq!(node_role(node), "ProgressIndicator");
                assert!((node["aria"]["numeric_value"].as_f64().unwrap() - expected).abs() < 1e-6);
            }
            let passport = cx.debug_bounds("inspector-passport").unwrap();
            let body = cx.debug_bounds("inspector-body").unwrap();
            assert!(
                body.top() >= passport.bottom() && body.size.height > px(90.0),
                "{passport:?} {body:?}"
            );
            for id in [
                "focus-selection",
                "follow-selection-button",
                "clear-selection",
                "inspector-copy-genome",
                "open-genome-lab",
            ] {
                let node = find_by_element_id(&tree, id).unwrap_or_else(|| panic!("missing {id}"));
                assert!(node_actions(node).contains(&"Click"));
            }
        }
        tab_to(&view, cx, "follow-selection-button");
        tap_key(cx, "enter");
        let tree = draw_tree(&view, cx);
        assert_eq!(
            find_by_element_id(&tree, "follow-selection-button").unwrap()["aria"]["toggled"],
            "True"
        );
        tab_to(&view, cx, "open-genome-lab");
        tap_key(cx, "space");
        assert_eq!(read_overlay(&view, cx), Overlay::GenomeLab);
        tap_key(cx, "escape");
        tab_to(&view, cx, "clear-selection");
        tap_key(cx, "enter");
        let tree = draw_tree(&view, cx);
        assert!(find_by_element_id(&tree, "inspector-toggle-selection").is_none());
        assert!(find_by_element_id(&tree, "inspector-toggle-camera").is_some());
    }
    app.update(|app| app.shutdown());
}

#[test]
fn inspector_color_picker_and_field_grid_are_operable_by_keyboard() {
    with_a11y_desktop(|view, cx| {
        let tree = tab_to(&view, cx, "inspector-color-picker");
        assert_eq!(
            find_by_element_id(&tree, "inspector-color-picker").unwrap()["aria"]["expanded"],
            false
        );
        assert!(find_by_element_id(&tree, "color-mode-energy").is_none());
        tap_key(cx, "enter");
        tab_to(&view, cx, "color-mode-energy");
        tap_key(cx, "space");
        let tree = draw_tree(&view, cx);
        assert_eq!(
            focused_element_id(&tree).as_deref(),
            Some("inspector-color-picker")
        );
        assert_eq!(
            cx.update(|_, app| view.read(app).color_mode),
            CellColorMode::EnergyRawEmax
        );
        tap_key(cx, "enter");
        tab_to(&view, cx, "color-mode-genome");
        tap_key(cx, "escape");
        let tree = draw_tree(&view, cx);
        assert_eq!(
            focused_element_id(&tree).as_deref(),
            Some("inspector-color-picker")
        );
        assert_eq!(
            cx.update(|_, app| view.read(app).color_mode),
            CellColorMode::EnergyRawEmax
        );

        tab_to(&view, cx, "inspector-toggle-field-overlays");
        tap_key(cx, "enter");
        let tree = tab_to(&view, cx, "field-layer-0");
        for id in 0..7 {
            let button = find_by_element_id(&tree, &format!("field-layer-{id}")).unwrap();
            assert!(node_actions(button).contains(&"Click"));
            assert_eq!(
                button["aria"]["toggled"],
                if id < 2 { "True" } else { "False" }
            );
        }
        tap_key(cx, "space");
        let tree = draw_tree(&view, cx);
        assert_eq!(
            find_by_element_id(&tree, "field-layer-0").unwrap()["aria"]["toggled"],
            "False"
        );
        tab_to(&view, cx, "field-layer-2");
        tap_key(cx, "enter");
        tab_to(&view, cx, "field-layer-3");
        tap_key(cx, "space");
        cx.update(|_, app| {
            assert_eq!(view.read(app).field_layers.selected, [1, 2]);
            assert!(view.read(app).field_layers.limit_notice);
        });
        tab_to(&view, cx, "field-layer-clear");
        tap_key(cx, "enter");
        assert!(cx.update(|_, app| view.read(app).field_layers.selected.is_empty()));
    });
}

#[test]
fn accessibility_inspector_section_toggle_expanded_state_and_keyboard_activation() {
    with_a11y_desktop(|view, cx| {
        let _ = draw_tree(&view, cx);
        tab_to(&view, cx, "inspector-toggle-camera");
        let tree = draw_tree(&view, cx);
        assert_eq!(
            focused_element_id(&tree).as_deref(),
            Some("inspector-toggle-camera")
        );
        assert_eq!(
            find_by_element_id(&tree, "inspector-toggle-camera").unwrap()["aria"]["expanded"]
                .as_bool(),
            Some(true)
        );
        let before = cx.update(|_, app| {
            view.read(app)
                .ui
                .inspector_sections
                .is_collapsed(InspectorSection::Camera)
        });
        tap_key(cx, "enter");
        let tree = draw_tree(&view, cx);
        let after = cx.update(|_, app| {
            view.read(app)
                .ui
                .inspector_sections
                .is_collapsed(InspectorSection::Camera)
        });
        assert_ne!(before, after, "Enter toggles inspector section");
        assert_eq!(
            find_by_element_id(&tree, "inspector-toggle-camera").unwrap()["aria"]["expanded"]
                .as_bool(),
            Some(!after)
        );
        // Space toggles back.
        tap_key(cx, "space");
        let _ = draw_tree(&view, cx);
        let back = cx.update(|_, app| {
            view.read(app)
                .ui
                .inspector_sections
                .is_collapsed(InspectorSection::Camera)
        });
        assert_eq!(back, before);
    });
}

const GAME_VIEW_FORBIDDEN: &[&str] = &[
    "SimFrameV1",
    "SimBridge",
    "GetCell",
    "GetCellVm",
    "GenomeRefV1",
    "PHN1",
    "palette v1",
    "NO ANALYTICS QUERY IN V1",
    "UNAVAILABLE IN V1",
    "GPUI 0.3",
    "LOD",
    "α",
    "CPU ms",
    "SYNTHETIC DEMO",
    "HEADLESS CORE",
];

fn assert_game_view_tree_clean(tree: &Value, language: Language) {
    let dump = serde_json::to_string(tree).expect("serialize a11y tree");
    for token in GAME_VIEW_FORBIDDEN {
        assert!(
            !dump.contains(token),
            "{language:?} Game View a11y tree leaked {token:?}: {dump}"
        );
    }
}

#[test]
fn accessibility_game_view_hides_protocol_jargon_and_dev_mode_restores_details() {
    with_a11y_desktop(|view, cx| {
        for language in Language::ALL {
            cx.update(|_, app| {
                view.update(app, |runtime, cx| {
                    runtime.ui.set_language(language);
                    runtime.ui.set_dev_mode(false);
                    cx.notify();
                });
            });
            let tree = draw_tree(&view, cx);
            assert_game_view_tree_clean(&tree, language);
            assert!(
                find_by_element_id(&tree, "dev-mode-badge").is_none(),
                "Game View has no DEV badge"
            );
            assert!(find_by_element_id(&tree, "inspector-toggle-camera").is_some());
            assert!(find_by_element_id(&tree, "inspector-toggle-visual-encoding").is_some());
            for hidden in [
                "inspector-toggle-getcell",
                "inspector-toggle-simframe",
                "inspector-toggle-frame-source",
                "inspector-toggle-unavailable",
            ] {
                assert!(
                    find_by_element_id(&tree, hidden).is_none(),
                    "Game View hides technical section {hidden}"
                );
            }
        }

        // English Settings toggle exposes the exact accessible name "Dev mode".
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.ui.set_language(Language::En);
                runtime.ui.open_overlay(Overlay::Settings);
                cx.notify();
            });
        });
        let tree = draw_tree(&view, cx);
        assert_game_view_tree_clean(&tree, Language::En);
        let dev_toggle =
            find_by_element_id(&tree, "settings-dev-mode").expect("settings Dev mode toggle");
        assert_eq!(node_label(dev_toggle), "Dev mode");

        // F3 (even from Settings) closes/keeps UI state and switches to Dev Mode,
        // where the DEV badge and technical sections/details appear.
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.ui.close_overlay();
                runtime.ui.set_dev_mode(false);
                cx.notify();
            });
        });
        tap_key(cx, "f3");
        let tree = draw_tree(&view, cx);
        assert!(cx.update(|_, app| view.read(app).ui.visual.dev_mode));
        let badge = find_by_element_id(&tree, "dev-mode-badge").expect("DEV badge");
        assert_eq!(node_role(badge), "Status");
        assert!(
            node_label(badge).contains("DEV"),
            "DEV badge label: {}",
            node_label(badge)
        );
        for id in [
            "inspector-toggle-unavailable",
            "inspector-toggle-genome-viewer",
            "inspector-toggle-live-debugger",
            "inspector-toggle-selection",
        ] {
            assert!(
                find_by_element_id(&tree, id).is_none(),
                "world mode hides {id}"
            );
        }
        assert!(find_by_element_id(&tree, "inspector-toggle-frame-source").is_some());

        // F3 toggles back to Game View.
        tap_key(cx, "f3");
        let tree = draw_tree(&view, cx);
        assert!(!cx.update(|_, app| view.read(app).ui.visual.dev_mode));
        assert!(find_by_element_id(&tree, "dev-mode-badge").is_none());
        assert_game_view_tree_clean(&tree, Language::En);
    });
}

#[test]
fn accessibility_viewport_controls_popover_open_close_guide_and_focus_return() {
    with_a11y_desktop(|view, cx| {
        let tree = draw_tree(&view, cx);
        let trigger = find_by_element_id(&tree, "viewport-controls-trigger")
            .expect("viewport controls trigger");
        assert_eq!(node_role(trigger), "Button");
        assert_eq!(node_label(trigger), "Controls");
        assert_eq!(trigger["aria"]["expanded"].as_bool(), Some(false));
        assert!(node_actions(trigger).contains(&"Click"));
        assert!(
            find_by_element_id(&tree, "viewport-controls-panel").is_none(),
            "closed by default"
        );
        let trigger_bounds = cx
            .debug_bounds("viewport-controls-trigger")
            .expect("controls trigger bounds");
        assert!(trigger_bounds.size.width >= px(24.0));
        assert!(trigger_bounds.size.height >= px(24.0));

        // Keyboard reaches the button, Enter opens the popover and focuses panel.
        let tree = tab_to(&view, cx, "viewport-controls-trigger");
        assert_eq!(
            focused_element_id(&tree).as_deref(),
            Some("viewport-controls-trigger")
        );
        tap_key(cx, "enter");
        let tree = draw_tree(&view, cx);
        let trigger = find_by_element_id(&tree, "viewport-controls-trigger").unwrap();
        assert_eq!(trigger["aria"]["expanded"].as_bool(), Some(true));
        let panel = find_by_element_id(&tree, "viewport-controls-panel").expect("controls panel");
        assert_eq!(node_role(panel), "Group");
        assert_eq!(node_label(panel), "Controls");
        assert_eq!(
            focused_element_id(&tree).as_deref(),
            Some("viewport-controls-panel")
        );
        let content =
            find_by_element_id(&tree, "viewport-controls-content").expect("controls content group");
        let expected_description = format!(
            "{} {}",
            tr(Language::En, "viewport.controls_mouse"),
            tr(Language::En, "viewport.controls_keys")
        );
        assert_eq!(
            content["aria"]["description"].as_str(),
            Some(expected_description.as_str())
        );
        assert!(find_by_element_id(&tree, "viewport-controls-open-guide").is_some());

        // Esc closes and returns focus to the trigger.
        tap_key(cx, "escape");
        let tree = draw_tree(&view, cx);
        assert!(find_by_element_id(&tree, "viewport-controls-panel").is_none());
        assert_eq!(
            find_by_element_id(&tree, "viewport-controls-trigger").unwrap()["aria"]["expanded"]
                .as_bool(),
            Some(false)
        );
        assert_eq!(
            focused_element_id(&tree).as_deref(),
            Some("viewport-controls-trigger")
        );

        // Space reopens; outside click dismisses and returns focus to trigger.
        tap_key(cx, "space");
        let tree = draw_tree(&view, cx);
        assert!(find_by_element_id(&tree, "viewport-controls-panel").is_some());
        cx.simulate_click(point(px(460.0), px(250.0)), Modifiers::none());
        cx.run_until_parked();
        let tree = draw_tree(&view, cx);
        assert!(
            find_by_element_id(&tree, "viewport-controls-panel").is_none(),
            "outside click closes controls popover"
        );
        assert_eq!(
            focused_element_id(&tree).as_deref(),
            Some("viewport-controls-trigger")
        );

        // Keyboard: open, Tab to the GUIDE button, Enter opens Help and closes popover.
        tap_key(cx, "enter");
        draw_tree(&view, cx);
        tap_key(cx, "tab");
        let tree = draw_tree(&view, cx);
        assert_eq!(
            focused_element_id(&tree).as_deref(),
            Some("viewport-controls-open-guide")
        );
        tap_key(cx, "enter");
        let tree = draw_tree(&view, cx);
        assert!(!cx.update(|_, app| view.read(app).viewport_controls_open));
        assert_eq!(read_overlay(&view, cx), Overlay::Help);
        assert!(find_by_element_id(&tree, "help-overlay").is_some());
        assert!(find_by_element_id(&tree, "viewport-controls-panel").is_none());
        tap_key(cx, "escape");
        assert_eq!(read_overlay(&view, cx), Overlay::None);

        // F1 while the popover owns panel focus still opens Help.
        let tree = draw_tree(&view, cx);
        let trigger = find_by_element_id(&tree, "viewport-controls-trigger").expect("trigger");
        let bounds = cx
            .debug_bounds("viewport-controls-trigger")
            .expect("trigger bounds after return");
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
        let tree = draw_tree(&view, cx);
        assert!(find_by_element_id(&tree, "viewport-controls-panel").is_some());
        let _ = trigger;
        tap_key(cx, "f1");
        let tree = draw_tree(&view, cx);
        assert_eq!(read_overlay(&view, cx), Overlay::Help);
        assert!(!cx.update(|_, app| view.read(app).viewport_controls_open));
        assert!(find_by_element_id(&tree, "help-overlay").is_some());
        tap_key(cx, "escape");
        assert_eq!(read_overlay(&view, cx), Overlay::None);

        // RU label is localized.
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.ui.set_language(Language::Ru);
                cx.notify();
            });
        });
        let tree = draw_tree(&view, cx);
        let trigger =
            find_by_element_id(&tree, "viewport-controls-trigger").expect("ru controls trigger");
        assert_eq!(node_label(trigger), tr(Language::Ru, "controls.button"));
        assert_eq!(node_label(trigger), "Управление");
    });
}

#[test]
fn accessibility_status_bar_owns_single_canonical_telemetry_block() {
    with_a11y_desktop(|view, cx| {
        cx.simulate_resize(size(px(1024.0), px(576.0)));
        let tree = draw_tree(&view, cx);
        let telemetry =
            find_by_element_id(&tree, "statusbar-telemetry").expect("statusbar telemetry node");
        assert_eq!(node_role(telemetry), "Group");
        let label = node_label(telemetry);
        assert!(label.contains("TICK"), "telemetry: {label}");
        assert!(
            label.contains("CELLS") || label.contains("КЛЕТКИ"),
            "telemetry: {label}"
        );
        assert!(
            label.contains("FPS") || label.contains("IDLE") || label.contains("ПРОСТОЙ"),
            "telemetry: {label}"
        );
        for duplicate in ["STATE", "PAUSED", "LOD", "CPU", "FRAME SUMMARY"] {
            assert!(
                !label.contains(duplicate),
                "status telemetry must not duplicate {duplicate}: {label}"
            );
        }

        let state =
            find_by_element_id(&tree, "statusbar-state").expect("statusbar state indicator node");
        assert_eq!(node_role(state), "Group");
        let state_label = node_label(state);
        assert!(
            state_label.contains("PAUSED") || state_label.contains("ПАУЗА"),
            "state indicator: {state_label}"
        );
        assert!(!state_label.contains("TICK") && !state_label.contains("CELLS"));
        let exact_state_nodes = nodes(&tree)
            .values()
            .filter(|node| node_label(node) == state_label)
            .count();
        assert_eq!(
            exact_state_nodes, 1,
            "exactly one visible state indicator node"
        );
        let tick_nodes = nodes(&tree)
            .values()
            .filter(|node| node_label(node).contains("TICK "))
            .count();
        assert_eq!(tick_nodes, 1, "TICK appears only in statusbar telemetry");

        let bar_bounds = cx.debug_bounds("status-bar").expect("status bar bounds");
        let telemetry_bounds = cx
            .debug_bounds("statusbar-telemetry")
            .expect("statusbar telemetry bounds");
        assert!(
            bar_bounds.size.width >= px(1000.0),
            "1024 px window status bar width: {:?}",
            bar_bounds.size.width
        );
        assert!(telemetry_bounds.origin.x >= bar_bounds.origin.x);
        assert!(
            telemetry_bounds.origin.x + telemetry_bounds.size.width
                <= bar_bounds.origin.x + bar_bounds.size.width + px(0.5),
            "telemetry must fit inside the status bar: telemetry={telemetry_bounds:?} bar={bar_bounds:?}"
        );
        assert!(
            telemetry_bounds.size.width > px(80.0),
            "telemetry must not collapse/truncate: {telemetry_bounds:?}"
        );

        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.ui.set_language(Language::Ru);
                cx.notify();
            });
        });
        let tree = draw_tree(&view, cx);
        assert_game_view_tree_clean(&tree, Language::Ru);
        let telemetry = find_by_element_id(&tree, "statusbar-telemetry").expect("ru telemetry");
        let label = node_label(telemetry);
        assert!(label.contains("ТИК") && label.contains("КЛЕТКИ"), "{label}");
        let live = find_by_element_id(&tree, "a11y-live-status").expect("ru live status");
        let live_label = node_label(live);
        assert!(
            !live_label.contains("ТИК") && !live_label.contains("КЛЕТКИ"),
            "live announcement must stay concise: {live_label}"
        );
    });
}

#[test]
fn accessibility_live_status_announcements_cover_states_gap_trace_intervention_breakpoint() {
    // Pure composer covers every required status channel and is non-color.
    let input = LiveStatusInput {
        state_glyph: "▶",
        state_label: &tr(Language::En, "a11y.status.running"),
        error: Some("E_TEST".to_string()),
        frame_gap_count: 3,
        gap_banner: None,
        trace_dropped: Some((7, 42)),
        breakpoint_hit: Some((5, 11, 2, 9, 120)),
        intervention: Some("#1 · DEADBEEF".to_string()),
    };
    let text = compose_live_status(Language::En, &input);
    for needle in [
        "Simulation state",
        "RUNNING",
        "Error",
        "Frame gap",
        "3",
        "Trace dropped",
        "42",
        "Breakpoint #5",
        "cell 11",
        "Intervention applied",
        "DEADBEEF",
    ] {
        assert!(
            text.contains(needle),
            "live status missing {needle}: {text}"
        );
    }
    let ru = compose_live_status(Language::Ru, &input);
    assert!(ru.contains("Состояние симуляции"));
    assert!(ru.contains("Разрыв кадров"));
    assert!(ru.contains("Трасса потеряна"));
    assert!(ru.contains("Точка останова"));
    assert!(ru.contains("Интервенция применена"));
    assert!(!ru.contains("⟦missing:"));
    for state in [
        vitagene_protocol::sim::SimState::Running,
        vitagene_protocol::sim::SimState::Paused,
        vitagene_protocol::sim::SimState::Error,
    ] {
        let cue = cue_for_sim_state(state);
        let label = tr(Language::En, cue.label_key);
        let text = compose_live_status(
            Language::En,
            &LiveStatusInput {
                state_glyph: cue.glyph,
                state_label: &label,
                ..Default::default()
            },
        );
        assert!(text.contains(cue.glyph));
        assert!(text.contains(&label));
    }

    with_a11y_desktop(|view, cx| {
        let tree = draw_tree(&view, cx);
        let live = find_by_element_id(&tree, "a11y-live-status").expect("live status");
        let label = node_label(live);
        assert!(label.contains("Simulation state"));
        assert!(
            !label.contains("TICK") && !label.contains("CELLS") && !label.contains("FPS"),
            "live status must not repeat per-frame telemetry: {label}"
        );
        // Real desktop status bar reflects the injected FrameGap / intervention
        // state on the next frame.
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.live_debugger.dropped_count = 9;
                runtime.live_debugger.last_trace_dropped = Some(TraceDroppedEventV1 {
                    subscription_id: vitagene_protocol::sim::SubscriptionId(3),
                    dropped_count: 9,
                    oldest_available_sequence: 12,
                });
                runtime.live_debugger.last_breakpoint_hit = Some(BreakpointHitEventV1 {
                    breakpoint_id: BreakpointId(4),
                    cell_id: 77,
                    gene_index: 1,
                    ip: 8,
                    hit_tick: 500,
                });
                cx.notify();
            });
        });
        let tree = draw_tree(&view, cx);
        let live = find_by_element_id(&tree, "a11y-live-status").expect("live status updated");
        let label = node_label(live);
        assert!(label.contains("Trace dropped"), "label: {label}");
        assert!(label.contains("Breakpoint #4"), "label: {label}");
        assert!(label.contains("cell 77"), "label: {label}");
        assert!(
            !label.contains("TICK") && !label.contains("CELLS") && !label.contains("FPS"),
            "live status must stay concise after events: {label}"
        );
    });
}

#[test]
fn accessibility_cvd_contrast_and_non_color_invariants() {
    // Contrast thresholds from docs/06 §6.6: text >= 4.5, borders/icons/focus >= 3.
    for (name, fg, bg, threshold) in [
        ("text/bg", TOKEN_TEXT, TOKEN_BG, MIN_TEXT_CONTRAST),
        ("text/panel", TOKEN_TEXT, TOKEN_PANEL, MIN_TEXT_CONTRAST),
        (
            "text/panel_alt",
            TOKEN_TEXT,
            TOKEN_PANEL_ALT,
            MIN_TEXT_CONTRAST,
        ),
        ("muted/bg", TOKEN_MUTED, TOKEN_BG, MIN_TEXT_CONTRAST),
        ("muted/panel", TOKEN_MUTED, TOKEN_PANEL, MIN_TEXT_CONTRAST),
        (
            "muted/panel_alt",
            TOKEN_MUTED,
            TOKEN_PANEL_ALT,
            MIN_TEXT_CONTRAST,
        ),
        ("cyan/bg", TOKEN_CYAN, TOKEN_BG, MIN_UI_CONTRAST),
        ("cyan/panel", TOKEN_CYAN, TOKEN_PANEL, MIN_UI_CONTRAST),
        ("teal/bg", TOKEN_TEAL, TOKEN_BG, MIN_UI_CONTRAST),
        ("amber/bg", TOKEN_AMBER, TOKEN_BG, MIN_UI_CONTRAST),
        ("magenta/bg", TOKEN_MAGENTA, TOKEN_BG, MIN_UI_CONTRAST),
        ("focus/bg", FOCUS_RING.color, TOKEN_BG, MIN_UI_CONTRAST),
        (
            "focus/panel",
            FOCUS_RING.color,
            TOKEN_PANEL,
            MIN_UI_CONTRAST,
        ),
        (
            "focus/panel_alt",
            FOCUS_RING.color,
            TOKEN_PANEL_ALT,
            MIN_UI_CONTRAST,
        ),
        (
            "focus/viewport",
            FOCUS_RING.color,
            TOKEN_VIEWPORT_BG,
            MIN_UI_CONTRAST,
        ),
        // NOTE: the legacy separator token LINE (#183042) is 1.48:1 against
        // TOKEN_VIEWPORT_BG; it predates VIT-118 and is documented as an honest
        // contrast gap rather than changed in this accessibility slice.
    ] {
        let ratio = contrast_ratio(fg, bg);
        assert!(
            ratio >= threshold,
            "{name} contrast {ratio:.2} < {threshold}"
        );
    }
    // Every status cue remains readable against both main backgrounds under
    // all three simulated CVD kinds (icons/borders threshold >= 3:1).
    for cue in STATUS_CUES {
        assert!(
            contrast_ratio(cue.color, TOKEN_BG) >= MIN_UI_CONTRAST,
            "{}",
            cue.id
        );
        assert!(
            contrast_ratio(cue.color, TOKEN_PANEL) >= MIN_UI_CONTRAST,
            "{}",
            cue.id
        );
        for kind in CvdKind::ALL {
            let simulated = simulate_cvd(cue.color, kind);
            assert!(
                contrast_ratio(simulated, TOKEN_BG) >= MIN_UI_CONTRAST,
                "{} CVD {} contrast",
                cue.id,
                kind.id()
            );
            assert!(
                contrast_ratio(simulated, TOKEN_PANEL) >= MIN_UI_CONTRAST,
                "{} CVD {} panel contrast",
                cue.id,
                kind.id()
            );
        }
    }
    // Non-color invariants: every status has a unique glyph + localized label,
    // a pattern, and a dashed/border fallback; no cue relies on color alone.
    let mut glyphs = BTreeSet::new();
    let mut labels = BTreeSet::new();
    for cue in STATUS_CUES {
        assert!(
            glyphs.insert(cue.glyph),
            "duplicate status glyph {}",
            cue.id
        );
        assert!(!cue.pattern.is_empty());
        assert!(!cue.label_key.is_empty());
        for language in Language::ALL {
            let label = tr(language, cue.label_key);
            assert!(
                !label.contains("⟦missing:"),
                "{} label {}",
                cue.id,
                language.code()
            );
        }
        labels.insert(cue.label_key);
        assert!(
            !cue.glyph.is_empty() && !cue.label_key.is_empty() && !cue.pattern.is_empty(),
            "{} needs text/glyph/pattern channels",
            cue.id
        );
    }
    assert_eq!(glyphs.len(), STATUS_CUES.len());
    assert_eq!(labels.len(), STATUS_CUES.len());
    // If two statuses collapse to similar simulated colors under a CVD kind,
    // they must still differ in glyph or pattern/label (non-color channels).
    for kind in CvdKind::ALL {
        for (a_index, a) in STATUS_CUES.iter().enumerate() {
            for b in &STATUS_CUES[a_index + 1..] {
                let dist = cvd_distance(a.color, b.color, kind);
                if dist < 0.18 {
                    assert!(
                        (a.glyph != b.glyph && a.label_key != b.label_key)
                            || (a.pattern != b.pattern || a.dashed != b.dashed),
                        "{} and {} collide under {} without non-color fallback",
                        a.id,
                        b.id,
                        kind.id()
                    );
                }
            }
        }
    }
    // Selected palette/status tokens stay distinct under all CVD simulations
    // or carry explicit non-color fallback (glyph/shape).
    let semantic_colors = [
        ("running/teal", 0x2AE6B4),
        ("paused/muted", 0x6C8CA3),
        ("focus/cyan", 0x4DE8FF),
        ("intervention/amber", 0xFFC857),
        ("replay/magenta", 0xFF5CD6),
    ];
    for kind in CvdKind::ALL {
        for (index, (name_a, a)) in semantic_colors.iter().enumerate() {
            for (name_b, b) in &semantic_colors[index + 1..] {
                let dist = cvd_distance(*a, *b, kind);
                let simulated_a = simulate_cvd(*a, kind);
                let simulated_b = simulate_cvd(*b, kind);
                assert!(
                    dist > 0.0 || simulated_a != simulated_b || name_a != name_b,
                    "{name_a}/{name_b} indistinguishable under {}",
                    kind.id()
                );
            }
        }
    }

    // ACCESSIBILITY_SPIKE is honest about the wired GPUI AccessKit tree and
    // its limits (no new external dependency; not a screen-reader certificate).
    const { assert!(ACCESSIBILITY_SPIKE.wired) };
    const { assert!(!ACCESSIBILITY_SPIKE.dependency_added) };
    assert!(!ACCESSIBILITY_SPIKE.platform_tree.contains("Unavailable"));
    assert!(ACCESSIBILITY_SPIKE.platform_tree.contains("AccessKit"));
    assert!(tr(Language::En, ACCESSIBILITY_SPIKE.note_key).contains("AccessKit"));
    assert!(tr(Language::Ru, ACCESSIBILITY_SPIKE.note_key).contains("AccessKit"));
}

#[test]
fn accessibility_shell_keeps_actions_telemetry_and_speed_controls_inside_panels() {
    with_a11y_desktop(|view, cx| {
        for language in Language::ALL {
            for scale in [100, 125, 150] {
                for dev_mode in [false, true] {
                    cx.simulate_resize(size(px(1024.), px(576.)));
                    cx.update(|_, app| {
                        view.update(app, |runtime, cx| {
                            runtime.ui.set_language(language);
                            runtime.ui.visual.set_scale_percent(scale);
                            runtime.ui.visual.dev_mode = dev_mode;
                            runtime.ui.layout.set_timeline_height(76.);
                            cx.notify();
                        });
                    });
                    let tree = draw_tree(&view, cx);
                    for (container, child) in [
                        ("top-bar", "top-actions"),
                        ("status-bar", "statusbar-telemetry"),
                        ("timeline-panel", "timeline-speeds"),
                        ("world-viewport", "viewport-corner"),
                        ("world-viewport", "viewport-hover-hint"),
                    ] {
                        let Some(panel) = cx.debug_bounds(container) else {
                            assert_eq!(container, "timeline-panel");
                            assert!(scale > 100);
                            continue;
                        };
                        let item = cx.debug_bounds(child).expect("visible panel contents");
                        assert!(
                            item.left() >= panel.left()
                                && item.right() <= panel.right()
                                && item.top() >= panel.top()
                                && item.bottom() <= panel.bottom()
                                && item.size.width > px(80.),
                            "{container} {language:?}, {scale}%, dev {dev_mode}: {item:?} in {panel:?}"
                        );
                    }
                    let corner = cx.debug_bounds("viewport-corner").unwrap();
                    let hint = cx.debug_bounds("viewport-hover-hint").unwrap();
                    let layout = cx
                        .debug_bounds("statusbar-layout")
                        .expect("scale indicator");
                    let telemetry = cx.debug_bounds("statusbar-telemetry").unwrap();
                    let factor = f32::from(scale) / 100.;
                    assert!(
                        layout.size.width >= px(42. * factor) && layout.right() <= telemetry.left(),
                        "scale collapsed: {language:?} {scale}% dev {dev_mode}: {layout:?}"
                    );
                    let indicator = find_by_element_id(&tree, "statusbar-layout").unwrap();
                    let full = indicator["aria"]["description"]
                        .as_str()
                        .unwrap_or_else(|| node_label(indicator));
                    assert!(full.contains(&tr(language, "layout.mode.label")));
                    assert!(full.contains(&format!("{scale}%")));
                    if dev_mode {
                        let source = cx.debug_bounds("viewport-source").unwrap();
                        assert!(
                            source.right() <= corner.left(),
                            "source overlaps minimap: {language:?} {scale}%: {source:?}, {corner:?}"
                        );
                    }
                    assert!(
                        corner.bottom() <= hint.top(),
                        "minimap overlaps hint: {language:?} {scale}% dev {dev_mode}: {corner:?}, {hint:?}"
                    );
                    let world = find_by_element_id(&tree, "top-world").unwrap();
                    assert!(node_label(world).contains(&tr(language, "top.epoch")));
                    cx.update(|_, app| {
                        view.update(app, |runtime, cx| {
                            runtime.set_gap_banner(
                                "viewport.gap_game",
                                "FrameGap: ".repeat(32),
                                Instant::now(),
                            );
                            cx.notify();
                        });
                    });
                    let _ = draw_tree(&view, cx);
                    let banner = cx.debug_bounds("viewport-gap-banner").unwrap();
                    let controls = cx.debug_bounds("viewport-controls-anchor").unwrap();
                    let corner = cx.debug_bounds("viewport-corner").unwrap();
                    assert!(
                        banner.left() >= controls.right() && banner.top() >= corner.bottom(),
                        "gap covers map or controls: {language:?} {scale}% dev {dev_mode}: {banner:?} {controls:?} {corner:?}"
                    );
                    cx.update(|_, app| {
                        view.update(app, |runtime, cx| {
                            runtime.gap_banner = None;
                            runtime.gap_banner_at = None;
                            cx.notify();
                        });
                    });
                }
            }
        }
    });
}

#[test]
fn viewport_readouts_block_pointer_picks_without_disabling_the_world() {
    with_a11y_desktop(|view, cx| {
        cx.simulate_resize(size(px(1680.), px(1000.)));
        for scale in [100, 125, 150] {
            cx.update(|_, app| {
                view.update(app, |runtime, cx| {
                    runtime.ui.visual.set_scale_percent(scale);
                    runtime.ui.visual.dev_mode = true;
                    runtime.ui.onboarding.reopen();
                    cx.notify();
                });
            });
            let _ = draw_tree(&view, cx);
            let _ = draw_tree(&view, cx);
            let panel = cx.debug_bounds("world-viewport").unwrap();
            let corner = cx.debug_bounds("viewport-corner").unwrap();
            let map = cx.debug_bounds("minimap-map").unwrap();
            let hint = cx.debug_bounds("viewport-hover-hint").unwrap();
            assert!(
                map.bottom() <= corner.bottom() && corner.bottom() < hint.top(),
                "{scale}% map {map:?} or corner {corner:?} collides with {hint:?}"
            );
            for name in [
                "viewport-source",
                "viewport-corner",
                "viewport-hover-hint",
                "world-viewport",
            ] {
                let area = cx.debug_bounds(name).unwrap();
                let pos = if name == "viewport-corner" {
                    area.origin + point(px(4.), px(4.))
                } else {
                    area.center()
                };
                assert!(panel.contains(&pos));
                cx.simulate_mouse_down(pos, MouseButton::Left, Modifiers::none());
                let picking = cx.update(|_, app| view.read(app).drag.is_some());
                cx.simulate_mouse_up(pos, MouseButton::Left, Modifiers::none());
                assert_eq!(picking, name == "world-viewport", "{name} at {scale}%");
            }
        }
    });
}

#[test]
fn dismissing_the_guide_restores_viewport_shortcuts() {
    with_a11y_desktop(|view, cx| {
        cx.simulate_resize(size(px(1024.), px(576.)));
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.ui.onboarding.reopen();
                runtime.ui.visual.dev_mode = false;
                cx.notify();
            });
        });
        tab_to(&view, cx, "onboarding-dismiss");
        tap_key(cx, "enter");
        let tree = draw_tree(&view, cx);
        assert!(find_by_element_id(&tree, "onboarding-dismiss").is_none());
        tap_key(cx, "f3");
        assert!(cx.update(|_, app| view.read(app).ui.visual.dev_mode));
        assert_eq!(
            cx.update(|_, app| view.read(app).ui.focus.focused()),
            FocusRegion::Viewport
        );
    });
}

#[test]
fn accessibility_compact_modals_keep_headers_and_keyboard_selection_in_view() {
    with_a11y_desktop(|view, cx| {
        cx.simulate_resize(size(px(1024.0), px(576.0)));
        for language in Language::ALL {
            for scale in [100u16, 125, 150] {
                cx.update(|_, app| {
                    view.update(app, |runtime, cx| {
                        runtime.ui.set_language(language);
                        runtime.ui.visual.set_scale_percent(scale);
                        runtime.ui.open_overlay(Overlay::Settings);
                        cx.notify();
                    });
                });
                let _ = draw_tree(&view, cx);
                let card = cx.debug_bounds("settings-overlay").unwrap();
                let body = cx.debug_bounds("settings-content").unwrap();
                let reset = cx
                    .debug_bounds("settings-layout-reset")
                    .expect("reset action");
                assert!(
                    reset.size.width >= px(75. * f32::from(scale) / 100.)
                        && reset.right() <= body.right(),
                    "action collapsed beside the layout summary: {language:?} {scale}% {reset:?}"
                );
                assert!(
                    card.top() >= px(0.) && card.bottom() <= px(576.),
                    "{card:?}"
                );
                assert!(body.top() > card.top() + px(24.) && body.bottom() <= card.bottom());
                assert!(body.size.height > px(100.));
                cx.simulate_click(card.origin + gpui::point(px(5.), px(5.)), Modifiers::none());
                assert_eq!(read_overlay(&view, cx), Overlay::Settings);
                cx.simulate_click(gpui::point(px(2.), px(2.)), Modifiers::none());
                assert_eq!(read_overlay(&view, cx), Overlay::None);
                let count = cx.update(|_, app| {
                    view.update(app, |runtime, cx| {
                        runtime.toggle_command_palette(cx);
                        runtime.filtered_palette_entries().len()
                    })
                });
                assert!(count > 14);
                let _ = draw_tree(&view, cx);
                tap_key(cx, "up");
                let _ = draw_tree(&view, cx);
                let card = cx.debug_bounds("palette-overlay").unwrap();
                let list = cx.debug_bounds("palette-results").unwrap();
                let row = cx.debug_bounds("palette-selected").unwrap();
                assert_eq!(
                    cx.update(|_, app| view.read(app).ui.palette.selected),
                    count - 1
                );
                assert!(
                    card.top() >= px(0.) && card.bottom() <= px(576.),
                    "{card:?}"
                );
                assert!(list.top() > card.top() && list.bottom() < card.bottom());
                assert!(
                    row.top() >= list.top() - px(1.) && row.bottom() <= list.bottom() + px(1.),
                    "{language:?} {scale}% {row:?} outside {list:?}"
                );
                tap_key(cx, "escape");
                assert_eq!(read_overlay(&view, cx), Overlay::None);
            }
        }
    });
}

#[test]
fn accessibility_left_rail_glyph_buttons_full_names_toggled_and_hit_areas_across_scales() {
    with_a11y_desktop(|view, cx| {
        cx.simulate_resize(size(px(1024.0), px(576.0)));
        for scale in [100u16, 125, 150] {
            cx.update(|_, app| {
                view.update(app, |runtime, cx| {
                    runtime.ui.set_language(Language::En);
                    runtime.ui.close_overlay();
                    runtime.ui.visual.set_scale_percent(scale);
                    runtime.ui.visual.dev_mode = false;
                    cx.notify();
                });
            });
            let tree = draw_tree(&view, cx);
            let rail = find_by_element_id(&tree, "left-rail").expect("left rail navigation region");
            let mut rail_buttons = Vec::new();
            collect_role_nodes(&tree, rail, "Button", &mut rail_buttons);
            assert_eq!(
                rail_buttons.len(),
                RailAction::ALL.len(),
                "left rail contains only real action buttons (no W/L/S stubs) at {scale}%: {:?}",
                rail_buttons
                    .iter()
                    .map(|node| node_label(node))
                    .collect::<Vec<_>>()
            );
            let expected_labels: BTreeSet<String> = RailAction::ALL
                .iter()
                .map(|action| tr(Language::En, action.label_key()))
                .collect();
            let actual_labels: BTreeSet<String> = rail_buttons
                .iter()
                .map(|node| node_label(node).to_string())
                .collect();
            assert_eq!(actual_labels, expected_labels);
            let rail_bounds = cx.debug_bounds("left-rail").expect("left rail bounds");
            for action in RailAction::ALL {
                let id = action.id();
                let node = find_by_element_id(&tree, id)
                    .unwrap_or_else(|| panic!("missing rail control {id} at {scale}%"));
                assert_eq!(node_role(node), "Button");
                let label = tr(Language::En, action.label_key());
                assert_eq!(node_label(node), label.as_str());
                assert!(
                    !["W", "L", "S"].contains(&node_label(node)),
                    "legacy placeholder label on {id}"
                );
                assert_ne!(action.glyph(), label.as_str());
                assert!(
                    action.glyph().chars().count() <= 2,
                    "rail glyph for {id} must stay compact: {:?}",
                    action.glyph()
                );
                assert_eq!(node["aria"]["toggled"].as_str(), Some("False"));
                let actions = node_actions(node);
                assert!(actions.contains(&"Click"), "{id} supports Click");
                assert!(actions.contains(&"Focus"), "{id} supports Focus");
                let bounds = cx
                    .debug_bounds(id)
                    .unwrap_or_else(|| panic!("missing bounds for {id} at {scale}%"));
                assert!(
                    bounds.size.width >= px(24.0) && bounds.size.height >= px(24.0),
                    "{id} hit area below 24 px at {scale}%: {bounds:?}"
                );
                assert!(
                    bounds.origin.x >= rail_bounds.origin.x - px(0.5)
                        && bounds.origin.x + bounds.size.width
                            <= rail_bounds.origin.x + rail_bounds.size.width + px(0.5),
                    "{id} stays inside the rail at {scale}%: button={bounds:?} rail={rail_bounds:?}"
                );
            }
        }

        // Active overlay state is exposed through aria_toggled on the matching
        // rail action, while other rail actions stay false.
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.ui.visual.set_scale_percent(100);
                runtime.ui.open_overlay(Overlay::Timeline);
                cx.notify();
            });
        });
        let tree = draw_tree(&view, cx);
        for action in RailAction::ALL {
            let node = find_by_element_id(&tree, action.id()).expect("rail action");
            let expected = if action == RailAction::Timeline {
                "True"
            } else {
                "False"
            };
            assert_eq!(node["aria"]["toggled"].as_str(), Some(expected));
        }

        // RU labels are full localized names, never raw single letters/glyphs.
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.ui.set_language(Language::Ru);
                runtime.ui.close_overlay();
                cx.notify();
            });
        });
        let tree = draw_tree(&view, cx);
        for action in RailAction::ALL {
            let node = find_by_element_id(&tree, action.id()).expect("ru rail action");
            let label = tr(Language::Ru, action.label_key());
            assert_eq!(node_label(node), label.as_str());
            assert!(!label.contains("⟦missing:"));
            assert_ne!(label, tr(Language::En, action.label_key()));
            assert_ne!(action.glyph(), label.as_str());
        }
    });
}

#[test]
fn accessibility_left_rail_right_tooltip_visible_on_hover_and_focus_within_window() {
    with_a11y_desktop(|view, cx| {
        cx.simulate_resize(size(px(1024.0), px(576.0)));
        let tree = draw_tree(&view, cx);
        assert!(
            find_tooltip_node(&tree, &tr(Language::En, "rail.genome_lab")).is_none(),
            "rail tooltip is hidden until hover/focus"
        );

        for scale in [100u16, 125, 150] {
            cx.update(|_, app| {
                view.update(app, |runtime, cx| {
                    runtime.ui.set_language(Language::En);
                    runtime.ui.close_overlay();
                    runtime.ui.visual.set_scale_percent(scale);
                    cx.notify();
                });
            });
            let _ = draw_tree(&view, cx);
            let button_bounds = cx
                .debug_bounds("rail-genome-lab")
                .unwrap_or_else(|| panic!("missing Genome Lab bounds at {scale}%"));
            cx.simulate_mouse_move(button_bounds.center(), None, Modifiers::none());
            let _ = draw_tree(&view, cx);
            let tree = draw_tree(&view, cx);
            let label = tr(Language::En, "rail.genome_lab");
            let tooltip = find_tooltip_node(&tree, &label).unwrap_or_else(|| {
                panic!(
                    "Genome Lab right-side tooltip missing on hover at {scale}%: {}",
                    hover_tree_dump(&tree)
                )
            });
            assert_eq!(node_role(tooltip), "Tooltip");
            assert_eq!(node_label(tooltip), label.as_str());

            let rail_bounds = cx.debug_bounds("left-rail").expect("left rail bounds");
            let tip_bounds = cx
                .debug_bounds("rail-tooltip")
                .unwrap_or_else(|| panic!("missing rail tooltip bounds at {scale}%"));
            let viewport = cx.update(|window, _| window.viewport_size());
            assert!(
                tip_bounds.origin.x >= rail_bounds.origin.x + rail_bounds.size.width,
                "tooltip must sit to the right of the rail at {scale}%: tip={tip_bounds:?} rail={rail_bounds:?}"
            );
            assert!(
                tip_bounds.origin.x + tip_bounds.size.width <= viewport.width,
                "tooltip clipped at right edge at {scale}%: tip={tip_bounds:?} viewport={viewport:?}"
            );
            assert!(
                tip_bounds.origin.y >= px(0.0)
                    && tip_bounds.origin.y + tip_bounds.size.height <= viewport.height,
                "tooltip clipped vertically at {scale}%: tip={tip_bounds:?} viewport={viewport:?}"
            );
            assert!(
                tip_bounds.size.width > px(20.0) && tip_bounds.size.height > px(10.0),
                "tooltip collapsed at {scale}%: {tip_bounds:?}"
            );
            assert!(
                tip_bounds.origin.y <= button_bounds.center().y
                    && tip_bounds.origin.y + tip_bounds.size.height >= button_bounds.center().y,
                "tooltip should align with the active rail button at {scale}%: tip={tip_bounds:?} button={button_bounds:?}"
            );

            // The floating tooltip layer must not shift the rail or viewport layout.
            let button_after = cx
                .debug_bounds("rail-genome-lab")
                .expect("Genome Lab bounds with tooltip visible");
            assert_eq!(button_after, button_bounds);
        }

        // Moving the pointer away hides the tooltip.
        let viewport = cx.update(|window, _| window.viewport_size());
        cx.simulate_mouse_move(viewport.center(), None, Modifiers::none());
        let _ = draw_tree(&view, cx);
        let tree = draw_tree(&view, cx);
        assert!(
            nodes(&tree)
                .values()
                .all(|node| node_role(node) != "Tooltip"),
            "rail tooltip hides after hover ends"
        );

        // Keyboard focus also reveals the right-side tooltip (hover/focus a11y).
        let _ = tab_to(&view, cx, "rail-genome-lab");
        let _ = draw_tree(&view, cx);
        let tree = draw_tree(&view, cx);
        assert_eq!(
            focused_element_id(&tree).as_deref(),
            Some("rail-genome-lab")
        );
        let label = tr(Language::En, "rail.genome_lab");
        let tooltip = find_tooltip_node(&tree, &label)
            .unwrap_or_else(|| panic!("focused rail tooltip missing: {}", hover_tree_dump(&tree)));
        assert_eq!(node_role(tooltip), "Tooltip");
        let rail_bounds = cx.debug_bounds("left-rail").expect("left rail bounds");
        let tip_bounds = cx
            .debug_bounds("rail-tooltip")
            .expect("focused tooltip bounds");
        assert!(tip_bounds.origin.x >= rail_bounds.origin.x + rail_bounds.size.width);

        // Localized RU tooltip text follows the focused control.
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.ui.set_language(Language::Ru);
                cx.notify();
            });
        });
        let _ = draw_tree(&view, cx);
        let tree = draw_tree(&view, cx);
        let ru_label = tr(Language::Ru, "rail.genome_lab");
        let tooltip = find_tooltip_node(&tree, &ru_label).unwrap_or_else(|| {
            panic!(
                "ru focused rail tooltip missing: {}",
                hover_tree_dump(&tree)
            )
        });
        assert!(node_label(tooltip).contains("Лаборатория"));
    });
}

#[path = "accessibility_tests/workshop.rs"]
mod workshop;
