//! VIT-142 desktop integration tests: Leaderboard / Hall of Fame overlay,
//! palette/hotkey/i18n, real SimBridge/SimHost v2.2 leaderboard queries,
//! frozen/live toggling, stale/unavailable handling, detail/compare/action
//! routing and a11y/focus smoke.

use super::*;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use gpui::private::serde_json::{self, Value};
use gpui::{
    KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, PlatformInput, TestApp, TestAppContext,
    TestAppWindow, VisualTestContext,
};
use vitagene_protocol::sim::{GenomeRefV1, SimState};
use vitagene_protocol::sim_v2_queries::{
    LeaderboardPageV1, LifeFilter, RankingGroup, RankingMetric, VISUAL_PHENOTYPE_PALETTE_VERSION,
    VISUAL_PHENOTYPE_SCHEMA_VERSION, VisualPhenotypeV1,
};
use vitagene_render::{PhenotypeVisual, PreviewKey, PreviewTheme};
use vitagene_ui_leaderboard::{
    CompareToggle, LEADERBOARD_COMMAND_ID, LEADERBOARD_OPEN_COMMAND, LEADERBOARD_SHORTCUT,
    LeaderboardAction, LeaderboardDetailAction, LeaderboardLanguage, LeaderboardSnapshotMode,
    LeaderboardStatus,
};

use crate::command_palette::{
    PaletteAction, PaletteAvailability, PaletteContext, PaletteGroup, build_palette_entries,
    filter_entries,
};
use crate::demo_world::DemoWorld;
use crate::help::HELP_SHORTCUTS;
use crate::i18n::{Language, catalog_parity_report, tr};
use crate::sim_bridge::BridgeConfig;
use crate::world_browser::WorldBrowserTab;

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "vitagene-leaderboard-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp dir");
        Self { path }
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn open_desktop_with_bridge(bridge: SimBridge) -> (TestApp, TestAppWindow<VitageneDesktop>) {
    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| {
        let mut runtime = VitageneDesktop::new_for_test(window, cx, bridge);
        runtime.poll_requested = false;
        runtime
    });
    window.draw();
    (app, window)
}

fn close_desktop(app: &mut TestApp, window: TestAppWindow<VitageneDesktop>) {
    drop(window);
    app.update(|cx| cx.shutdown());
}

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

fn ctrl_shift_key(key: &str) -> KeyDownEvent {
    key_event(
        key,
        Modifiers {
            control: true,
            shift: true,
            ..Modifiers::none()
        },
    )
}

/// Pump the bridge and the leaderboard controller until `done` holds.
fn pump_leaderboard(
    window: &mut TestAppWindow<VitageneDesktop>,
    what: &str,
    mut done: impl FnMut(&VitageneDesktop, &App) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let mut finished = false;
        window.update(|view, _window, cx| {
            view.poll_bridge(Instant::now());
            view.leaderboard_drive(cx);
            let app: &App = cx;
            finished = done(view, app);
            cx.notify();
        });
        if finished {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(4));
    }
}

fn panel_status(view: &VitageneDesktop, app: &App) -> LeaderboardStatus {
    view.leaderboard.panel.read(app).model().status()
}

fn panel_row_count(view: &VitageneDesktop, app: &App) -> usize {
    view.leaderboard.panel.read(app).model().rows().len()
}

fn normalize_element_id(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("Name(\"")
        && let Some(inner) = rest.strip_suffix("\")")
    {
        return inner.replace("\\\"", "\"");
    }
    raw.to_string()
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

fn focused_node(tree: &Value) -> Option<&Value> {
    let focus = tree["gpui_focus"].as_str()?;
    nodes(tree).get(focus)
}

fn focused_id(tree: &Value) -> Option<String> {
    focused_node(tree)
        .and_then(|node| node["element_id"].as_str())
        .map(normalize_element_id)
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

#[test]
fn palette_shortcut_help_and_catalog_localize_leaderboard() {
    catalog_parity_report().expect("EN/RU catalog parity");
    for key in [
        "leaderboard.title",
        "leaderboard.subtitle",
        "leaderboard.hint",
        "leaderboard.unexpected_reply",
        "leaderboard.query_error",
        "leaderboard.notice.follow_unavailable",
        "leaderboard.notice.timeline_cell_missing",
        "leaderboard.notice.lineage_missing",
        "palette.action.open_leaderboard",
        "palette.action.open_leaderboard_detail",
        "help.shortcut.leaderboard",
    ] {
        let en = tr(Language::En, key);
        let ru = tr(Language::Ru, key);
        assert!(!en.contains("⟦missing:"), "{key}");
        assert!(!ru.contains("⟦missing:"), "{key}");
        assert!(!ru.contains("⟦EN fallback:"), "{key}");
        assert_ne!(en, ru, "{key} must be localized");
    }
    assert_eq!(LEADERBOARD_COMMAND_ID, "leaderboard.open");
    assert_eq!(LEADERBOARD_SHORTCUT, "ctrl-shift-h");
    assert_eq!(LEADERBOARD_OPEN_COMMAND.shortcut, LEADERBOARD_SHORTCUT);
    assert_eq!(
        LEADERBOARD_OPEN_COMMAND.title(LeaderboardLanguage::En),
        tr(Language::En, "palette.action.open_leaderboard")
    );
    assert_eq!(
        LEADERBOARD_OPEN_COMMAND.title(LeaderboardLanguage::Ru),
        tr(Language::Ru, "palette.action.open_leaderboard")
    );
    assert!(vitagene_ui_leaderboard::matches_shortcut(
        "h", true, true, false, false
    ));
    assert!(
        HELP_SHORTCUTS
            .iter()
            .any(|shortcut| shortcut.keys == "Ctrl+Shift+H"
                && shortcut.description_key == "help.shortcut.leaderboard")
    );

    let ctx = PaletteContext::new(SimState::Paused, true, false, true, false);
    let layout = crate::ui_session::PanelLayout::default();
    for lang in Language::ALL {
        let entries = build_palette_entries(ctx, &layout, lang);
        let entry = entries
            .iter()
            .find(|entry| entry.id == LEADERBOARD_COMMAND_ID)
            .expect("leaderboard palette entry");
        assert_eq!(entry.group, PaletteGroup::Action);
        assert_eq!(entry.action, Some(PaletteAction::OpenLeaderboard));
        assert_eq!(entry.shortcut, Some("Ctrl+Shift+H"));
        assert_eq!(entry.availability, PaletteAvailability::Available);
        assert!(entry.is_executable());
        assert_eq!(entry.label, tr(lang, "palette.action.open_leaderboard"));
        assert_eq!(
            entry.detail,
            tr(lang, "palette.action.open_leaderboard_detail")
        );
        // Searchable by both English and Russian keywords regardless of locale.
        assert!(
            filter_entries(&entries, "leaderboard")
                .iter()
                .any(|found| found.id == LEADERBOARD_COMMAND_ID)
        );
        assert!(
            filter_entries(&entries, "рейтинг")
                .iter()
                .any(|found| found.id == LEADERBOARD_COMMAND_ID)
        );
        assert!(
            filter_entries(&entries, "зал славы")
                .iter()
                .any(|found| found.id == LEADERBOARD_COMMAND_ID)
        );
    }
}

#[test]
fn leaderboard_overlay_hotkey_palette_keyboard_focus_and_i18n() {
    let mut app = TestAppContext::single();
    {
        let (view, cx) = app.add_window_view(|window, cx| {
            let mut runtime = VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4));
            runtime.poll_requested = false;
            runtime
        });
        cx.simulate_accessibility_activation();
        let _ = draw_tree(&view, cx);

        // Global Ctrl+Shift+H opens the Leaderboard overlay.
        cx.update(|window, app| {
            let modifiers = Modifiers {
                control: true,
                shift: true,
                ..Modifiers::none()
            };
            let keystroke = Keystroke {
                modifiers,
                key: "h".to_string(),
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
            Overlay::Leaderboard
        );
        let tree = draw_tree(&view, cx);
        let dialog = nodes(&tree)
            .values()
            .find(|node| {
                node_role(node) == "Dialog"
                    && node_label(node) == tr(Language::En, "leaderboard.title")
            })
            .unwrap_or_else(|| panic!("missing leaderboard Dialog: {tree}"));
        assert_eq!(node_role(dialog), "Dialog");
        let extra = cx
            .update(|_, app| {
                view.read(app)
                    .a11y_focus
                    .borrow()
                    .extra_for("modal-backdrop")
            })
            .expect("modal backdrop extra");
        assert!(extra.modal, "leaderboard backdrop must be modal");
        assert_eq!(
            focused_id(&tree).as_deref(),
            Some("vitagene-leaderboard-panel"),
            "initial focus lands on the leaderboard panel"
        );

        // Tab is handled inside the panel (Tabs -> Search) and focus stays
        // trapped on the panel rather than escaping to the background shell.
        dispatch_key(cx, "tab");
        assert_eq!(
            cx.update(|_, app| {
                view.read(app)
                    .leaderboard
                    .panel
                    .read(app)
                    .model()
                    .focus_area()
            }),
            vitagene_ui_leaderboard::LeaderboardFocusArea::Search
        );
        let tree = draw_tree(&view, cx);
        assert_eq!(
            focused_id(&tree).as_deref(),
            Some("vitagene-leaderboard-panel")
        );

        // Escape with an empty search emits Close and restores root focus.
        dispatch_key(cx, "escape");
        assert_eq!(cx.update(|_, app| view.read(app).ui.overlay), Overlay::None);
        let tree = draw_tree(&view, cx);
        assert_eq!(focused_id(&tree).as_deref(), Some("vitagene-root"));

        // Palette action opens it again; EN/RU switch localizes both the
        // desktop shell title and the embedded panel content.
        cx.update(|_, app| {
            view.update(app, |runtime, cx| {
                runtime.invoke_palette_action(PaletteAction::OpenLeaderboard, cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, app| view.read(app).ui.overlay),
            Overlay::Leaderboard
        );
        cx.update(|_, app| {
            view.update(app, |runtime, cx| runtime.set_language(Language::Ru, cx));
        });
        let tree = draw_tree(&view, cx);
        assert!(nodes(&tree).values().any(|node| {
            node_role(node) == "Dialog" && node_label(node) == tr(Language::Ru, "leaderboard.title")
        }));
        assert!(nodes(&tree).values().any(|node| {
            node_role(node) == "Region"
                && node_label(node).contains("Рейтинг")
                && node["element_id"]
                    .as_str()
                    .map(normalize_element_id)
                    .as_deref()
                    == Some("vitagene-leaderboard-panel")
        }));
        // Test the actual modal shield too. Percentage sizing against its
        // content used to place the header beyond the viewport at 125%.
        cx.update(|_, app| view.update(app, |view, cx| view.adjust_ui_scale(25, cx)));
        for (width, height) in [(883.0, 600.0), (1680.0, 1000.0)] {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            cx.update(|window, app| window.bounds_changed(app));
            let _ = draw_tree(&view, cx);
            let card = cx.debug_bounds("leaderboard-overlay").expect("card");
            let close = cx.debug_bounds("leaderboard-close").expect("close");
            assert!(
                card.origin.x >= px(0.0)
                    && card.origin.y >= px(0.0)
                    && card.origin.x + card.size.width <= px(width)
                    && card.origin.y + card.size.height <= px(height),
                "{card:?} outside {width}×{height}"
            );
            assert!(
                close.origin.x >= card.origin.x
                    && close.origin.y >= card.origin.y
                    && close.origin.x + close.size.width <= card.origin.x + card.size.width
                    && close.origin.y + close.size.height <= card.origin.y + card.size.height,
                "{close:?} outside {card:?}"
            );
        }
        cx.update(|_, app| {
            view.update(app, |runtime, cx| runtime.close_overlay(cx));
        });
        assert_eq!(cx.update(|_, app| view.read(app).ui.overlay), Overlay::None);
    }
    app.update(|cx| cx.shutdown());
}

#[test]
fn leaderboard_preserves_unsaved_file_across_selection_and_explicit_genome_import() {
    let dir = TestDir::new("preserve-file");
    let path = dir.path.join("local.asm");
    let original = "GENE Local\n    HALT\nEND\n";
    let edited = "GENE UnsavedLocal\n    HALT\nEND\n";
    std::fs::write(&path, original).unwrap();
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.join("world")),
        ..BridgeConfig::default()
    })
    .unwrap();
    let (mut app, mut window) = open_desktop_with_bridge(bridge);
    pump_leaderboard(&mut window, "initial", |v, _| {
        v.frames.current_frame.is_some()
    });
    let (id, count) = window.update(|view, _, cx| {
        view.ui.open_overlay(Overlay::GenomeLab);
        view.genome_lab_open_file_path(&path, cx);
        view.genome_lab.set_edit_buffer(edited.to_owned());
        view.sync_lab_editor(cx);
        assert!(view.genome_lab.active_tab().is_dirty());
        view.close_overlay(cx);
        view.select_cell(view.frames.current_frame.as_ref().unwrap().cells[0].cell_id);
        (view.genome_lab.active_tab_id(), view.genome_lab.tab_count())
    });
    pump_leaderboard(&mut window, "background preview", |view, _| {
        view.genome_view.raw_bytes.is_some()
    });
    window.draw();
    window.update(|view, _, cx| {
        assert_eq!(view.genome_lab.active_tab_id(), id);
        assert_eq!(view.genome_lab.tab_count(), count);
        assert_eq!(view.genome_lab.edit_buffer(), edited);
        view.lab_editor
            .viewport
            .read_with(cx, |vp, _| assert_eq!(vp.model().source(), edited));
        view.open_leaderboard(cx);
    });
    pump_leaderboard(&mut window, "ranking", |v, app| {
        panel_status(v, app) == LeaderboardStatus::Ready
    });
    let sample = window.update(|view, _, cx| {
        let panel = view.leaderboard.panel.clone();
        panel.update(cx, |panel, cx| {
            let sample = panel.model().rows()[0].score.sample.clone();
            assert!(panel.open_detail_for_visible(0, cx));
            assert!(panel.activate_detail_action(LeaderboardDetailAction::OpenGenomeLab, cx));
            sample
        })
    });
    pump_leaderboard(&mut window, "candidate draft", |view, _| {
        view.genome_lab.tab_count() == count + 1
    });
    window.draw();
    window.update(|view, _, cx| {
        assert_ne!(view.genome_lab.active_tab_id(), id);
        assert!(view.genome_lab.active_tab().path.is_none());
        assert_eq!(
            view.genome_lab.base().unwrap().genome_ref.as_ref(),
            Some(&sample.genome)
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        view.genome_lab_switch_tab_id(id, cx);
    });
    window.draw();
    window.update(|view, _, cx| {
        assert_eq!(view.genome_lab.active_tab().path.as_ref(), Some(&path));
        assert!(view.genome_lab.active_tab().is_dirty());
        assert_eq!(view.genome_lab.edit_buffer(), edited);
        view.lab_editor
            .viewport
            .read_with(cx, |vp, _| assert_eq!(vp.model().source(), edited));
        view.genome_lab_file_save_action(cx);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
    });
    close_desktop(&mut app, window);
}

#[test]
fn leaderboard_frozen_navigation_cannot_follow_reused_cell_after_world_launch() {
    let dir = TestDir::new("frozen-world");
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .unwrap();
    let (mut app, mut window) = open_desktop_with_bridge(bridge);
    pump_leaderboard(&mut window, "initial", |v, _| {
        v.frames.current_frame.is_some()
    });
    window.update(|v, _, cx| v.open_leaderboard(cx));
    pump_leaderboard(&mut window, "ranking", |v, app| {
        panel_status(v, app) == LeaderboardStatus::Ready
    });
    let (sample, stale_action) = window.update(|v, _, cx| {
        let panel = v.leaderboard.panel.clone();
        let action = panel.update(cx, |p, cx| {
            p.toggle_snapshot_mode(cx);
            let m = p.model_mut();
            assert!(m.open_detail_for_visible(0));
            assert!(m.trigger_detail_action(LeaderboardDetailAction::FollowCell));
            (
                m.rows()[0].score.sample.clone(),
                m.take_actions().pop().unwrap(),
            )
        });
        v.close_overlay(cx);
        v.open_world_wizard_with_catalog(cx);
        v.ui.wizard.set_mode(GameMode::Genesis);
        v.select_wizard_scenario(ScenarioId::S1LightGradientG1, cx);
        assert!(v.ui.wizard.goto_step(WizardStep::Review));
        v.launch_wizard_world(cx);
        action
    });
    let next_epoch = stale_action.snapshot().unwrap().world_epoch + 1;
    pump_leaderboard(&mut window, "S1 host", |v, _| {
        assert!(v.world_launch_error.is_none(), "{:?}", v.world_launch_error);
        v.frames
            .current_frame
            .as_ref()
            .is_some_and(|f| f.world_epoch == next_epoch)
    });
    window.update(|v, _, cx| v.open_leaderboard(cx));
    pump_leaderboard(&mut window, "fresh ranking", |v, app| {
        panel_status(v, app) == LeaderboardStatus::Ready
    });
    window.update(|v, _, cx| {
        let model = v.leaderboard.panel.read(cx).model();
        assert_eq!(model.snapshot_mode(), LeaderboardSnapshotMode::Live);
        assert_eq!(model.data_snapshot().unwrap().world_epoch, next_epoch);
        assert!(!model.detail_open());
        let reused = model
            .rows()
            .iter()
            .find(|row| row.score.sample.cell_id == sample.cell_id)
            .unwrap();
        assert_ne!(reused.score.sample.genome, sample.genome);
        v.handle_leaderboard_action(stale_action, cx);
        assert!(!v.ui.follow_selection);
        assert!(v.selected_cell_id().is_none());
        assert_eq!(v.ui.overlay, Overlay::Leaderboard);
    });
    close_desktop(&mut app, window);
}

#[test]
fn leaderboard_real_host_queries_frozen_live_pagination_and_actions() {
    let dir = TestDir::new("real-host");
    let bridge = SimBridge::spawn_scheduler_with_config(BridgeConfig {
        repository_path: Some(dir.path.clone()),
        ..BridgeConfig::default()
    })
    .expect("scheduler bridge spawns");
    let (mut app, mut window) = open_desktop_with_bridge(bridge);

    pump_leaderboard(&mut window, "initial scheduler frame", |view, _app| {
        view.frames.current_frame.is_some()
    });

    // Open through the shortcut handler and wait for the real host leaderboard.
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        view.on_root_key_down(&ctrl_shift_key("h"), window, cx);
        assert_eq!(view.ui.overlay, Overlay::Leaderboard);
        view.leaderboard_drive(cx);
    });
    pump_leaderboard(&mut window, "real host leaderboard ready", |view, app| {
        panel_status(view, app) == LeaderboardStatus::Ready && panel_row_count(view, app) > 0
    });

    let (initial_tick, initial_rows, total_rows, sample) = window.update(|view, _window, cx| {
        let panel = view.leaderboard.panel.clone();
        let model = panel.read_with(cx, |panel, _| panel.model().clone());
        let tick = model.data_snapshot().expect("data snapshot").tick;
        let sample = model.rows()[0].score.sample.clone();
        assert_eq!(model.filters().group, RankingGroup::Cells);
        assert!(model.total() >= model.rows().len() as u32);
        assert_eq!(model.effective_snapshot().map(|s| s.tick), Some(tick));
        (tick, model.rows().len(), model.total(), sample)
    });
    assert!(initial_rows > 0);
    assert_eq!(initial_tick, 0);
    assert_eq!(total_rows as usize, initial_rows);

    // Freeze: stepping the real host commits tick 2 but does not refresh the
    // frozen leaderboard; returning to live re-binds and refreshes to tick 2.
    window.update(|view, _window, cx| {
        let panel = view.leaderboard.panel.clone();
        panel.update(cx, |panel, cx| panel.toggle_snapshot_mode(cx));
        assert_eq!(
            panel.read_with(cx, |panel, _| panel.model().snapshot_mode()),
            LeaderboardSnapshotMode::Frozen
        );
        view.bridge.step(2).expect("host step queued");
        cx.notify();
    });
    pump_leaderboard(
        &mut window,
        "host tick 2 delivered while frozen",
        |view, app| {
            view.frames
                .current_frame
                .as_ref()
                .is_some_and(|frame| frame.tick == 2)
                && view.bridge.status().state == SimState::Paused
                && panel_status(view, app) == LeaderboardStatus::Ready
                && view
                    .leaderboard
                    .panel
                    .read(app)
                    .model()
                    .data_snapshot()
                    .map(|snapshot| snapshot.tick)
                    == Some(0)
        },
    );
    window.update(|view, _window, cx| {
        let panel = view.leaderboard.panel.clone();
        panel.update(cx, |panel, cx| panel.toggle_snapshot_mode(cx));
        view.leaderboard_drive(cx);
    });
    pump_leaderboard(&mut window, "live refresh to tick 2", |view, app| {
        let model = &view.leaderboard.panel.read(app).model();
        model.snapshot_mode() == LeaderboardSnapshotMode::Live
            && model.data_snapshot().map(|snapshot| snapshot.tick) == Some(2)
            && model.status() == LeaderboardStatus::Ready
    });

    // Pagination/cursors: page size 2 -> two pages accumulated via next_cursor.
    window.update(|view, _window, cx| {
        let panel = view.leaderboard.panel.clone();
        panel.update(cx, |panel, _| {
            panel.model_mut().set_page_size(2);
        });
        view.leaderboard_drive(cx);
    });
    pump_leaderboard(&mut window, "page 1 (limit 2)", |view, app| {
        let model = &view.leaderboard.panel.read(app).model();
        model.data_snapshot().map(|s| s.tick) == Some(2)
            && model.rows().len() == 2
            && model.next_cursor().is_some()
            && model.status() == LeaderboardStatus::Ready
    });
    window.update(|view, _window, cx| {
        let panel = view.leaderboard.panel.clone();
        assert!(panel.update(cx, |panel, cx| panel.load_next_page(cx)));
        view.leaderboard_drive(cx);
    });
    pump_leaderboard(&mut window, "page 2 appended (limit 2)", |view, app| {
        let model = &view.leaderboard.panel.read(app).model();
        model.rows().len() == 4
            && model.loaded_pages() == 2
            && model.status() == LeaderboardStatus::Ready
    });

    // Sort + filter through protocol queries; local search never emits a query.
    window.update(|view, _window, cx| {
        let panel = view.leaderboard.panel.clone();
        panel.update(cx, |panel, cx| {
            panel.sort_by_column(vitagene_ui_leaderboard::LeaderboardColumn::Offspring, cx);
            assert_eq!(panel.model().sort().metric, RankingMetric::Offspring);
        });
        view.leaderboard_drive(cx);
    });
    pump_leaderboard(&mut window, "offspring sort applied", |view, app| {
        let model = &view.leaderboard.panel.read(app).model();
        model.sort().metric == RankingMetric::Offspring
            && model.rows().len() == 2
            && model.status() == LeaderboardStatus::Ready
    });
    window.update(|view, _window, cx| {
        let panel = view.leaderboard.panel.clone();
        panel.update(cx, |panel, cx| {
            let mut filters = panel.model().filters().clone();
            filters.life = LifeFilter::Alive;
            filters.min_age = 0;
            panel.set_filters(filters, cx);
            assert_eq!(panel.model().filters().life, LifeFilter::Alive);
            panel.set_search("1", cx);
        });
        view.leaderboard_drive(cx);
    });
    pump_leaderboard(&mut window, "alive filter applied", |view, app| {
        let model = &view.leaderboard.panel.read(app).model();
        model.filters().life == LifeFilter::Alive
            && model.status() == LeaderboardStatus::Ready
            && model.rows().iter().all(|row| row.score.sample.censored())
    });

    // Reset filters/page size and load the full first page for compare/detail.
    window.update(|view, _window, cx| {
        let panel = view.leaderboard.panel.clone();
        panel.update(cx, |panel, cx| {
            panel.set_search("", cx);
            let mut filters = panel.model().filters().clone();
            filters.life = LifeFilter::All;
            panel.set_filters(filters, cx);
            panel.model_mut().set_page_size(64);
        });
        view.leaderboard_drive(cx);
    });
    pump_leaderboard(&mut window, "full page ready", |view, app| {
        let model = &view.leaderboard.panel.read(app).model();
        model.filters().life == LifeFilter::All
            && model.status() == LeaderboardStatus::Ready
            && model.rows().len() == initial_rows
    });

    // Synthetic PHN1 preview page bound to the same snapshot rendered through
    // the desktop panel path; checks default + real phenotyping rasters.
    let page_ready = window.update(|view, _window, cx| {
        let panel = view.leaderboard.panel.clone();
        let model = panel.read_with(cx, |panel, _| panel.model().clone());
        let rows = model.rows().to_vec();
        let ticks_ok = model.total() as usize == rows.len()
            && rows
                .iter()
                .enumerate()
                .all(|(index, row)| row.score.rank == index as u32 + 1);
        if !ticks_ok || rows.is_empty() {
            return None;
        }
        let mut genomes: Vec<GenomeRefV1> = rows
            .iter()
            .map(|row| row.score.sample.genome.clone())
            .collect();
        genomes.sort();
        genomes.dedup();
        let mut previews: Vec<(GenomeRefV1, VisualPhenotypeV1)> = genomes
            .iter()
            .map(|genome| {
                (
                    genome.clone(),
                    VisualPhenotypeV1 {
                        schema_version: VISUAL_PHENOTYPE_SCHEMA_VERSION,
                        palette_version: VISUAL_PHENOTYPE_PALETTE_VERSION,
                        rgb8: [181, 255, 255],
                        wall_thickness_q16: 26_000,
                        wall_waviness_q16: 40_000,
                        shape_class: 1,
                        shape_param_q16: 10_000,
                        phenotype_digest: *genome.digest.as_bytes(),
                    },
                )
            })
            .collect();
        previews.sort_by(|left, right| left.0.cmp(&right.0));
        let mut score_rows: Vec<_> = rows.iter().map(|row| row.score.clone()).collect();
        for (index, row) in score_rows.iter_mut().enumerate() {
            // Leave the last row without a preview to exercise the honest
            // neutral default portrait.
            row.preview = if index + 1 == rows.len() {
                None
            } else {
                previews
                    .iter()
                    .position(|(genome, _)| genome == &row.sample.genome)
                    .map(|slot| slot as u16)
            };
        }
        let snapshot = model.data_snapshot()?.clone();
        let page = LeaderboardPageV1 {
            snapshot,
            base_hz: model.base_hz(),
            total: score_rows.len() as u32,
            evicted: model.evicted(),
            next_cursor: None,
            rows: score_rows,
            previews,
        };
        page.validate().expect("synthetic PHN1 page valid");
        panel.update(cx, |panel, cx| {
            panel.refresh(cx);
        });
        let request = panel
            .update(cx, |panel, _| panel.take_requests())
            .into_iter()
            .next()
            .expect("refresh request");
        panel.update(cx, |panel, cx| {
            let _ = panel.accept_page(request.request_id, page, cx);
        });
        Some(())
    });
    assert_eq!(page_ready, Some(()));
    window.draw();
    let (wavy_cached, default_cached, preview_images) = window.update(|view, _window, cx| {
        let panel = view.leaderboard.panel.clone();
        panel.read_with(cx, |panel, _| {
            let rgb = [181u8, 255, 255];
            let visual = PhenotypeVisual::from_parts(
                1,
                rgb,
                26_000,
                40_000,
                1,
                10_000,
                Some(*sample.genome.digest.as_bytes()),
            );
            let wavy_key = PreviewKey::from_visual(
                &visual,
                vitagene_ui_leaderboard::LEADERBOARD_PODIUM_PREVIEW_PX,
                PreviewTheme::Dark,
            );
            let default_visual = PhenotypeVisual::default();
            let default_key = PreviewKey::from_visual(
                &default_visual,
                vitagene_ui_leaderboard::LEADERBOARD_ROW_PREVIEW_PX,
                PreviewTheme::Dark,
            );
            (
                panel.previews().atlas().contains(&wavy_key),
                panel.previews().atlas().contains(&default_key),
                panel.previews().cached_images(),
            )
        })
    });
    assert!(preview_images > 0);
    assert!(wavy_cached, "PHN1 wavy podium preview rendered");
    assert!(default_cached, "default row preview rendered");

    // Compare limit + honest caveats on real living candidates.
    window.update(|view, _window, cx| {
        let panel = view.leaderboard.panel.clone();
        panel.update(cx, |panel, cx| {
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
            assert!(panel.open_detail_for_visible(0, cx));
            let detail = panel.model().selected_detail().expect("detail");
            assert_eq!(detail.identity.cell_id, sample.cell_id);
        });
    });
    window.draw();
    window.update(|view, _window, cx| {
        let panel = view.leaderboard.panel.clone();
        let compare = panel.read_with(cx, |panel, _| panel.model().compare_model());
        assert_eq!(compare.candidates.len(), 3);
        assert!(compare.has_caveat(vitagene_ui_leaderboard::CompareCaveat::Censored));
        assert!(compare.incomparable);
        let outcomes = panel.read_with(cx, |panel, _| {
            (
                panel.model().compare_limit_reached(),
                panel.model().detail_open(),
                panel
                    .model()
                    .selected_detail()
                    .map(|detail| detail.life.sample_censored),
            )
        });
        assert!(outcomes.0);
        assert!(outcomes.1);
        assert_eq!(outcomes.2, Some(sample.censored()));
    });

    // Panel detail action -> typed event -> desktop routing (live cell follow).
    window.update(|view, _window, cx| {
        let panel = view.leaderboard.panel.clone();
        panel.update(cx, |panel, cx| {
            assert!(panel.model().selected_detail().is_some());
            assert!(panel.activate_detail_action(LeaderboardDetailAction::FollowCell, cx));
        });
    });
    // GPUI flushes the typed action event to the runtime subscriber.
    window.update(|_view, _window, cx| cx.notify());
    let (overlay, following, follow_target) = window.update(|view, _window, _| {
        (
            view.ui.overlay,
            view.ui.follow_selection,
            view.navigation
                .follow_target
                .as_ref()
                .map(|target| target.cell_id),
        )
    });
    assert_eq!(overlay, Overlay::None);
    assert!(following);
    assert_eq!(follow_target, Some(sample.cell_id));
    window.update(|view, _window, cx| view.toggle_follow_selection(cx));

    // Route the remaining typed actions directly into existing surfaces.
    let origin = window.update(|view, _, cx| {
        view.leaderboard
            .panel
            .read(cx)
            .model()
            .data_snapshot()
            .unwrap()
            .clone()
    });
    window.update(|view, _window, cx| {
        view.handle_leaderboard_action(
            LeaderboardAction::ShowOnTimeline {
                snapshot: origin.clone(),
                cell_id: sample.cell_id,
                lineage_id: sample.lineage_id,
                genome: sample.genome.clone(),
            },
            cx,
        );
        assert_eq!(view.ui.overlay, Overlay::Timeline);
        assert_eq!(view.selected_cell_id(), Some(sample.cell_id));
    });
    window.update(|view, _window, cx| {
        view.ui.close_overlay();
        view.handle_leaderboard_action(
            LeaderboardAction::ShowInLineage {
                snapshot: origin.clone(),
                cell_id: sample.cell_id,
                lineage_id: sample.lineage_id,
                genome: sample.genome.clone(),
            },
            cx,
        );
        assert_eq!(view.ui.overlay, Overlay::WorldBrowser);
        assert_eq!(view.world_browser.tab, WorldBrowserTab::Lineage);
        assert_eq!(view.world_browser.selected_node, Some(sample.lineage_id));
    });
    window.update(|view, _window, cx| {
        view.ui.close_overlay();
        view.handle_leaderboard_action(
            LeaderboardAction::OpenGenomeLab {
                snapshot: origin.clone(),
                genome: sample.genome.clone(),
                cell_id: sample.cell_id,
                lineage_id: sample.lineage_id,
            },
            cx,
        );
        assert_eq!(view.ui.overlay, Overlay::GenomeLab);
        assert_eq!(view.genome_view.genome.as_ref(), Some(&sample.genome));
    });
    pump_leaderboard(&mut window, "genome bytes for Genome Lab", |view, _app| {
        view.genome_view.genome.as_ref() == Some(&sample.genome)
            && view.genome_view.raw_bytes.is_some()
    });
    window.update(|view, _window, cx| {
        view.handle_leaderboard_action(LeaderboardAction::Close, cx);
        assert_eq!(view.ui.overlay, Overlay::None);
        // Dead/missing representative cannot start follow: honest notice.
        view.handle_leaderboard_action(
            LeaderboardAction::FollowCell {
                snapshot: origin,
                cell_id: u64::MAX,
                lineage_id: 0,
            },
            cx,
        );
        assert!(!view.ui.follow_selection);
        assert!(view.navigation.notice.is_some());
    });

    close_desktop(&mut app, window);
}

#[test]
fn leaderboard_demo_bridge_maps_unavailable_and_palette_opens() {
    let world = DemoWorld::new(4);
    let (mut app, mut window) = open_desktop_with_bridge(SimBridge::spawn_demo(4));
    let frame = Arc::new(world.build_frame(1, 0, 0, SimState::Paused, 1, 1));
    window.update(|view, _window, cx| {
        view.accept_delivery(
            FrameDelivery {
                frame: Arc::clone(&frame),
                gap: None,
            },
            false,
            Instant::now(),
        );
        view.invoke_palette_action(PaletteAction::OpenLeaderboard, cx);
        assert_eq!(view.ui.overlay, Overlay::Leaderboard);
        view.leaderboard_drive(cx);
    });
    pump_leaderboard(&mut window, "demo backend unavailable", |view, app| {
        let panel = view.leaderboard.panel.read(app);
        panel.model().status() == LeaderboardStatus::Unavailable
            && panel.model().unavailable_reason().is_some()
    });
    window.update(|view, _window, cx| {
        let panel = view.leaderboard.panel.clone();
        let (status, reason) = panel.read_with(cx, |panel, _| {
            (
                panel.model().status(),
                panel.model().unavailable_reason().map(str::to_string),
            )
        });
        assert_eq!(status, LeaderboardStatus::Unavailable);
        let reason = reason.expect("unavailable reason");
        assert!(reason.contains("CheckpointUnavailable"), "{reason}");
        // No fabricated rows on a v2-query-unavailable source.
        assert_eq!(
            panel.read_with(cx, |panel, _| panel.model().rows().len()),
            0
        );
        view.handle_leaderboard_action(LeaderboardAction::Close, cx);
        assert_eq!(view.ui.overlay, Overlay::None);
    });
    window.draw();
    close_desktop(&mut app, window);
}
