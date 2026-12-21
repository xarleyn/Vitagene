//! VIT-117 tests: UI-session file persistence (atomic save, tolerant load,
//! reset), centralized UI scale, adaptive effective layout and panel drag /
//! keyboard resize wiring in the desktop shell.

use super::*;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Keystroke, Modifiers, TestApp, TestAppWindow, WindowBounds, point, px, size};
use vitagene_protocol::CheckpointReason;
use vitagene_protocol::sim::SimState;

use crate::accessibility::MIN_HIT_AREA_PX as SESSION_MIN_HIT_AREA_PX;
use crate::command_palette::{
    PaletteAction, PaletteContext, build_palette_entries, filter_entries,
};
use crate::game_modes::{GameMode, ScenarioId};
use crate::i18n::{Language, tr};
use crate::ui_session::{
    BASE_DRAG_HANDLE_PX, BASE_FONT_BASE_PX, BASE_FONT_LG_PX, BASE_FONT_SM_PX, BASE_FONT_XS_PX,
    BASE_LEFT_RAIL_WIDTH_PX, BASE_LINE_HEIGHT_XS_PX, BASE_METRIC_ROW_PADDING_Y_PX,
    BASE_RAIL_BUTTON_SIZE_PX, BASE_REM_PX, BASE_STATUS_BAR_HEIGHT_PX, BASE_SWATCH_PX,
    BASE_TOP_BAR_HEIGHT_PX, BASE_VIEWPORT_INSET_PX, COMPACT_WORKSPACE_HEIGHT,
    COMPACT_WORKSPACE_WIDTH, DEFAULT_INSPECTOR_WIDTH, DEFAULT_TIMELINE_HEIGHT,
    InspectorSectionState, MAX_INSPECTOR_WIDTH, MAX_TIMELINE_HEIGHT, MAX_UI_SCALE_PERCENT,
    MIN_INSPECTOR_WIDTH, MIN_TIMELINE_HEIGHT, MIN_UI_SCALE_PERCENT, PanelLayout, SessionLoadError,
    UiMetrics, default_session_path, load_session_file, save_session_file, session_path_for,
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempSessionDir {
    path: PathBuf,
}

impl TempSessionDir {
    fn new(label: &str) -> Self {
        let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "vitagene-vit117-{label}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp session dir");
        Self { path }
    }

    fn session_path(&self) -> PathBuf {
        self.path.join("ui_session.txt")
    }
}

impl Drop for TempSessionDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn workspace_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("read temp dir")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn assert_close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 0.001,
        "expected {expected}, got {actual}"
    );
}

fn open_desktop_with_session_path(
    path: Option<PathBuf>,
) -> (TestApp, TestAppWindow<VitageneDesktop>) {
    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| match path.clone() {
        Some(path) => VitageneDesktop::new_for_test_with_session_path(
            window,
            cx,
            SimBridge::spawn_demo(4),
            path,
        ),
        None => VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4)),
    });
    window.update(|view, _, _| {
        view.poll_requested = false;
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
            key: key.to_string(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    }
}

#[test]
fn session_sync_skips_unchanged_serialization_and_retries_failed_writes() {
    let temp = TempSessionDir::new("session-sync");
    let path = temp.session_path();
    let (mut app, mut window) = open_desktop_with_session_path(Some(path.clone()));
    window.update(|view, _, _| {
        view.sync_ui_session_file();
        let before = UiSession::serialization_count();
        for _ in 0..240 {
            view.sync_ui_session_file();
        }
        assert_eq!(UiSession::serialization_count(), before);

        // This change is below the file's one-decimal precision.
        let canonical = view.ui.persist_local();
        let before = UiSession::serialization_count();
        view.ui.layout.inspector_width += 0.001;
        view.sync_ui_session_file();
        view.sync_ui_session_file();
        assert_eq!(UiSession::serialization_count(), before + 1);
        assert_eq!(view.ui.persist_local(), canonical);

        // A failed save must not acknowledge this change.
        view.session_path = Some(temp.path.clone());
        view.ui.toggle_language();
        view.sync_ui_session_file();
        view.session_path = Some(path.clone());
        view.sync_ui_session_file();
        assert_eq!(fs::read_to_string(&path).unwrap(), view.ui.persist_local());

        // Equivalent Path components and signed zero can still format differently.
        view.ui.genome_editor_recent_files = vec![PathBuf::from("folder//one.asm")];
        view.ui.genome_editor_bounds = Some(ui_session::GenomeEditorBounds::default());
        view.sync_ui_session_file();
        view.ui.genome_editor_recent_files[0] = PathBuf::from("folder/one.asm");
        view.sync_ui_session_file();
        assert_eq!(fs::read_to_string(&path).unwrap(), view.ui.persist_local());
        view.ui.genome_editor_bounds.as_mut().unwrap().x = -0.0;
        view.sync_ui_session_file();
        assert_eq!(fs::read_to_string(&path).unwrap(), view.ui.persist_local());
    });
    close_desktop(&mut app, window);
}

#[test]
fn ui_metrics_scale_math_and_clamps() {
    // Clamps outside 75..=200 and exact factor math.
    let below = UiMetrics::from_percent(10);
    assert_eq!(below.percent(), MIN_UI_SCALE_PERCENT);
    assert_close(below.factor(), 0.75);
    let above = UiMetrics::from_percent(999);
    assert_eq!(above.percent(), MAX_UI_SCALE_PERCENT);
    assert_close(above.factor(), 2.0);

    let base = UiMetrics::from_percent(100);
    assert_eq!(base.percent(), 100);
    assert_close(base.factor(), 1.0);
    assert_close(base.rem_size_px(), BASE_REM_PX);
    assert_close(base.top_bar_height(), BASE_TOP_BAR_HEIGHT_PX);
    assert_close(base.status_bar_height(), BASE_STATUS_BAR_HEIGHT_PX);
    assert_close(base.left_rail_width(), BASE_LEFT_RAIL_WIDTH_PX);
    assert_close(base.rail_button_size(), BASE_RAIL_BUTTON_SIZE_PX);
    assert_close(base.drag_handle_thickness(), BASE_DRAG_HANDLE_PX);
    assert_close(base.line_height_xs(), BASE_LINE_HEIGHT_XS_PX);
    assert_close(base.metric_row_padding_y(), BASE_METRIC_ROW_PADDING_Y_PX);
    assert_close(base.viewport_inset(), BASE_VIEWPORT_INSET_PX);
    assert_close(base.state_dot_size(), 6.0);
    assert_close(base.swatch_size(), BASE_SWATCH_PX);
    assert_close(base.energy_bar_height(), 5.0);
    assert_close(base.font_xs(), BASE_FONT_XS_PX);
    assert_close(base.font_sm(), BASE_FONT_SM_PX);
    assert_close(base.font_base(), BASE_FONT_BASE_PX);
    assert_close(base.font_lg(), BASE_FONT_LG_PX);
    assert_close(base.min_hit_area(), SESSION_MIN_HIT_AREA_PX);
    assert_close(
        base.resize_step_logical(),
        ui_session::RESIZE_STEP_LOGICAL_PX,
    );
    assert_close(UiMetrics::rem_units(BASE_REM_PX), 1.0);

    // 150% scales every design token/metric consistently and once.
    let scaled = UiMetrics::from_percent(150);
    assert_close(scaled.rem_size_px(), 24.0);
    assert_close(scaled.top_bar_height(), 69.0);
    assert_close(scaled.status_bar_height(), 39.0);
    assert_close(scaled.left_rail_width(), 78.0);
    assert_close(scaled.rail_button_size(), 45.0);
    assert_close(scaled.drag_handle_thickness(), 12.0);
    assert_close(scaled.line_height_xs(), 24.0);
    assert_close(scaled.metric_row_padding_y(), 7.5);
    assert_close(scaled.viewport_inset(), 18.0);
    assert_close(scaled.state_dot_size(), 9.0);
    assert_close(scaled.swatch_size(), 15.0);
    assert_close(scaled.energy_bar_height(), 7.5);
    assert_close(scaled.font_xs(), 18.0);
    assert_close(scaled.font_sm(), 21.0);
    assert_close(scaled.font_base(), 24.0);
    assert_close(scaled.font_lg(), 27.0);
    assert_close(scaled.min_hit_area(), 36.0);
    assert_close(scaled.resize_step_logical(), 16.0);

    // Minimum 75% never shrinks primary controls below accessibility tokens.
    let min = UiMetrics::from_percent(MIN_UI_SCALE_PERCENT);
    assert_close(min.rem_size_px(), 12.0);
    assert_close(min.font_xs(), 9.0);
    assert_close(min.drag_handle_thickness(), 6.0);
    assert_close(min.min_hit_area(), SESSION_MIN_HIT_AREA_PX);
    assert!(min.drag_handle_thickness() > 0.0);

    let max = UiMetrics::from_percent(MAX_UI_SCALE_PERCENT);
    assert_close(max.rem_size_px(), 32.0);
    assert_close(max.font_lg(), 36.0);
    assert_close(max.min_hit_area(), 48.0);

    let mut session = UiSession::new(Language::En);
    session.visual.set_scale_percent(125);
    assert_eq!(
        UiMetrics::from_session(&session),
        UiMetrics::from_percent(125),
    );
}

#[test]
fn effective_layout_scales_thresholds_and_panel_clamps() {
    // 100% keeps the original VIT-72 contract exactly.
    let wide = PanelLayout::default().effective(1320.0, 820.0);
    assert!(!wide.compact);
    assert_eq!(wide.inspector_width, Some(DEFAULT_INSPECTOR_WIDTH));
    assert_eq!(wide.timeline_height, Some(DEFAULT_TIMELINE_HEIGHT));
    let narrow = PanelLayout::default().effective(COMPACT_WORKSPACE_WIDTH - 1.0, 820.0);
    assert!(narrow.compact);
    assert!(narrow.inspector_width.is_some());
    let tiny = PanelLayout::default().effective(600.0, 460.0);
    assert!(tiny.compact);
    assert_eq!(tiny.inspector_width, None);
    assert_eq!(tiny.timeline_height, None);

    // 150%: thresholds, panel widths and timeline height scale together.
    let mut session = UiSession::new(Language::En);
    session.visual.set_scale_percent(150);
    let wide = session.effective_layout(2000.0, 1200.0);
    assert!(!wide.compact);
    assert_eq!(wide.inspector_width, Some(540.0));
    assert_eq!(wide.timeline_height, Some(144.0));

    let compact = session.effective_layout(COMPACT_WORKSPACE_WIDTH * 1.5 - 1.0, 1200.0);
    assert!(compact.compact);
    assert_eq!(compact.inspector_width, Some(540.0));

    // Auto-hide thresholds scale with the UI (720*1.5, 480*1.5).
    let no_inspector = session.effective_layout(720.0 * 1.5 - 1.0, 1200.0);
    assert_eq!(no_inspector.inspector_width, None);
    assert!(no_inspector.timeline_height.is_some());
    let no_timeline = session.effective_layout(2000.0, 480.0 * 1.5 - 1.0);
    assert_eq!(no_timeline.timeline_height, None);
    assert!(no_timeline.inspector_width.is_some());

    // Window cap of 45% applies to the scaled width.
    session.layout.set_inspector_width(MAX_INSPECTOR_WIDTH);
    let capped = session.effective_layout(1200.0, 1200.0);
    assert_eq!(capped.inspector_width, Some(1200.0 * 0.45));
    // 75% scales bounds: min 180, max 420, timeline max 240.
    session.visual.set_scale_percent(75);
    session.layout.set_inspector_width(MIN_INSPECTOR_WIDTH);
    let min_scaled = session.effective_layout(4000.0, 2000.0);
    assert_eq!(min_scaled.inspector_width, Some(MIN_INSPECTOR_WIDTH * 0.75));
    session.layout.set_inspector_width(MAX_INSPECTOR_WIDTH);
    session.layout.set_timeline_height(MAX_TIMELINE_HEIGHT);
    let max_scaled = session.effective_layout(4000.0, 2000.0);
    assert_eq!(max_scaled.inspector_width, Some(MAX_INSPECTOR_WIDTH * 0.75));
    assert_eq!(max_scaled.timeline_height, Some(MAX_TIMELINE_HEIGHT * 0.75));
    let min_timeline = {
        session.layout.set_timeline_height(MIN_TIMELINE_HEIGHT);
        session.effective_layout(4000.0, 2000.0).timeline_height
    };
    assert_eq!(min_timeline, Some(MIN_TIMELINE_HEIGHT * 0.75));

    // User collapse choices dominate automatically computed visibility.
    let mut layout = PanelLayout::default();
    layout.set_collapsed(PanelId::Inspector, true);
    layout.set_collapsed(PanelId::Timeline, true);
    let collapsed = layout.effective_with_metrics(4000.0, 2000.0, UiMetrics::from_percent(150));
    assert_eq!(collapsed.inspector_width, None);
    assert_eq!(collapsed.timeline_height, None);
    assert!(!collapsed.compact);
}

#[test]
fn session_file_roundtrip_paths_and_ui_only_keys() {
    let temp = TempSessionDir::new("roundtrip");
    let path = temp.session_path();
    let mut session = UiSession::new(Language::En);
    session.set_language(Language::Ru);
    session.layout.resize_inspector(50.0);
    session.layout.resize_timeline(20.0);
    session.layout.set_collapsed(PanelId::GenomeViewer, true);
    session.set_inspector_section_collapsed(InspectorSection::Selection, true);
    session.inspector_section_focus = InspectorSection::Camera;
    session
        .inspector_sections
        .move_to(InspectorSection::GasCycle, InspectorSection::Camera);
    session.visual.set_scale_percent(150);
    session.visual.color_mode = CellColorMode::EnergyRawEmax;
    session.set_reduced_motion(true);
    session.set_dev_mode(true);
    session.checkpoint_reason = CheckpointReason::Autosave;
    session.checkpoint_pin = false;
    session.autosave_minutes = 15;
    session.autosave_by_tick = false;
    session.timeline_tab = crate::timeline::TimelineTab::EventLog;
    session.timeline_value_mode = crate::timeline::ValueMode::Raw;
    session.ai_activity_tab = crate::ai_activity::AiActivityTab::Approvals;
    session.ai_activity_focus = crate::ai_activity::AiActivityFocus::List;
    session.ai_activity_actor_filter = "human".to_string();
    session.ai_activity_kind_filter = crate::ai_activity::ActivityKindFilter::Research;
    session.ai_activity_branch_scoped = false;
    session.ai_activity_tick_window = crate::ai_activity::TickWindow::All;
    session.onboarding.goto(3);
    session.onboarding.completed[0] = true;
    session.onboarding.completed[2] = true;
    session.onboarding.dismissed = true;
    session.onboarding.finished = true;
    session.wizard.set_mode(GameMode::Observer);
    session.wizard.select_scenario(ScenarioId::S3PeriodicStress);
    session.apply_wizard_intent().expect("valid wizard intent");

    session.save_to_path(&path).expect("save session");
    assert_eq!(
        workspace_files(&temp.path),
        vec!["ui_session.txt".to_string()]
    );
    let text = fs::read_to_string(&path).expect("read session");
    assert!(text.starts_with("version=1\n"));
    assert!(text.contains("language=ru\n"));
    assert!(text.contains("color_mode=energy_raw_emax\n"));
    assert!(text.contains("inspector_section_focus=camera\n"));
    assert!(text.contains("ui_scale=150\n"));
    assert!(text.contains("dev_mode=true\n"));
    // Only UI-local keys; no world/simulation identity or checkpoint data.
    for line in text.lines().filter(|line| !line.is_empty()) {
        let key = line.split_once('=').map(|(key, _)| key).unwrap_or("");
        assert!(
            [
                "version",
                "language",
                "inspector_width",
                "timeline_height",
                "collapsed",
                "inspector_sections",
                "inspector_order",
                "inspector_section_focus",
                "reduced_motion",
                "dev_mode",
                "minimap_visible",
                "follow_selection",
                "ui_scale",
                "color_mode",
                "checkpoint_reason",
                "checkpoint_pin",
                "autosave_minutes",
                "autosave_tick_limit",
                "timeline_tab",
                "timeline_value_mode",
                "ai_activity_tab",
                "ai_activity_focus",
                "ai_activity_actor_filter",
                "ai_activity_kind_filter",
                "ai_activity_branch_scoped",
                "ai_activity_tick_window",
                "onboarding_current",
                "onboarding_completed",
                "onboarding_dismissed",
                "onboarding_finished",
                "genome_editor_detached",
                "genome_editor_tab",
                "genome_editor_bounds",
                "genome_editor_bounds_state",
                "intent_mode",
                "intent_scenario",
                "intent_ui_local_only",
            ]
            .contains(&key),
            "unexpected persisted key {key}"
        );
    }
    assert!(!text.contains("world_id"));
    assert!(!text.contains("state_hash"));
    assert!(!text.contains("tick="));

    let loaded = load_session_file(&path).expect("load session file");
    let mut restored = UiSession::new(Language::En);
    restored.load_from_path(&path).expect("load into session");
    for candidate in [&loaded, &restored] {
        assert_eq!(candidate.language, Language::Ru);
        assert_eq!(candidate.layout, session.layout);
        assert_eq!(candidate.visual, session.visual);
        assert_eq!(candidate.inspector_sections, session.inspector_sections);
        assert_eq!(candidate.inspector_section_focus, InspectorSection::Camera);
        assert_eq!(candidate.checkpoint_reason, CheckpointReason::Autosave);
        assert!(!candidate.checkpoint_pin);
        assert_eq!(candidate.autosave_minutes, 15);
        assert!(!candidate.autosave_by_tick);
        assert_eq!(candidate.timeline_tab, session.timeline_tab);
        assert_eq!(candidate.timeline_value_mode, session.timeline_value_mode);
        assert_eq!(candidate.ai_activity_tab, session.ai_activity_tab);
        assert_eq!(candidate.ai_activity_focus, session.ai_activity_focus);
        assert_eq!(
            candidate.ai_activity_actor_filter,
            session.ai_activity_actor_filter
        );
        assert_eq!(
            candidate.ai_activity_kind_filter,
            session.ai_activity_kind_filter
        );
        assert_eq!(
            candidate.ai_activity_branch_scoped,
            session.ai_activity_branch_scoped
        );
        assert_eq!(
            candidate.ai_activity_tick_window,
            session.ai_activity_tick_window
        );
        assert_eq!(candidate.onboarding.current, 3);
        assert_eq!(candidate.onboarding.completed, session.onboarding.completed);
        assert!(candidate.onboarding.dismissed);
        assert!(candidate.onboarding.finished);
        assert_eq!(candidate.session_intent, session.session_intent);
        assert_eq!(candidate.persist_local(), session.persist_local());
    }

    // Deterministic path rules for Windows and Linux.
    let windows = session_path_for(true, Some(r"C:\Users\alice\AppData\Local"), None, None)
        .expect("windows path");
    assert_eq!(
        windows,
        PathBuf::from(r"C:\Users\alice\AppData\Local")
            .join("Vitagene")
            .join("ui_session.txt")
    );
    assert!(session_path_for(true, None, Some("/xdg"), Some("/home/a")).is_none());
    let xdg = session_path_for(false, None, Some("/data"), Some("/home/a")).expect("xdg path");
    assert_eq!(
        xdg,
        PathBuf::from("/data")
            .join("vitagene")
            .join("ui_session.txt")
    );
    let home = session_path_for(false, None, None, Some("/home/a")).expect("home fallback");
    assert_eq!(
        home,
        PathBuf::from("/home/a")
            .join(".local")
            .join("share")
            .join("vitagene")
            .join("ui_session.txt")
    );
    assert!(session_path_for(false, None, None, None).is_none());
    // On Windows/Linux a default path is derivable when env is present; on
    // other platforms the function is allowed to return None.
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    let _ = default_session_path();
}

#[test]
fn dev_mode_defaults_false_persists_roundtrips_and_accepts_legacy_sessions() {
    let temp = TempSessionDir::new("dev-mode");
    let path = temp.session_path();

    let mut defaults = UiSession::new(Language::En);
    assert!(!defaults.visual.dev_mode, "Game View is the default");
    assert!(!UiSession::default().visual.dev_mode);

    // Legacy files without a dev_mode key load as Game View.
    defaults
        .restore_local("version=1\nlanguage=en\nreduced_motion=false\n")
        .expect("legacy session");
    assert!(!defaults.visual.dev_mode);

    assert!(defaults.toggle_dev_mode());
    assert!(defaults.visual.dev_mode);
    defaults.save_to_path(&path).expect("save dev mode");
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains("dev_mode=true\n")
    );
    let loaded = load_session_file(&path).expect("load dev mode");
    assert!(loaded.visual.dev_mode);
    assert!(loaded.persist_local().contains("dev_mode=true\n"));

    let mut restored = UiSession::new(Language::Ru);
    restored.set_dev_mode(true);
    assert!(restored.visual.dev_mode);
    restored.set_dev_mode(false);
    assert!(!restored.visual.dev_mode);
    restored.toggle_dev_mode();
    assert!(restored.visual.dev_mode);
    restored.visual.reset();
    assert!(
        !restored.visual.dev_mode,
        "VisualPrefs::reset clears dev_mode"
    );
}

#[test]
fn tolerant_load_ignores_corruption_unknown_and_truncated_input() {
    let temp = TempSessionDir::new("corrupt");
    let path = temp.session_path();
    let contents = "\
version=1
language=ru
unknown_future_key=ignored
inspector_width=not-a-number
timeline_height=NaN
collapsed=10
collapsed=001000
reduced_motion=maybe
reduced_motion=true
dev_mode=maybe
ui_scale=150
color_mode=bogus
inspector_sections=bad
inspector_section_focus=camera
checkpoint_pin=maybe
autosave_minutes=65535
onboarding_current=999
this line has no equals sign
=emptykey
timeline_height=220.0
";
    fs::write(&path, contents).expect("write corrupt session");

    let mut session = UiSession::new(Language::En);
    let ignored = session.load_from_path(&path).expect("tolerant load");
    assert!(ignored >= 8, "malformed entries counted: {ignored}");
    assert_eq!(session.language, Language::Ru);
    assert_eq!(session.layout.inspector_width, DEFAULT_INSPECTOR_WIDTH);
    assert_eq!(session.layout.timeline_height, 220.0);
    assert!(session.layout.is_collapsed(PanelId::GenomeViewer));
    assert!(!session.layout.is_collapsed(PanelId::Inspector));
    assert!(session.visual.reduced_motion);
    assert!(
        !session.visual.dev_mode,
        "malformed dev_mode keeps default false"
    );
    assert_eq!(session.visual.ui_scale_percent, 150);
    assert_eq!(session.visual.color_mode, CellColorMode::PhenotypeNatural);
    assert_eq!(session.inspector_sections, InspectorSectionState::new());
    assert_eq!(session.inspector_section_focus, InspectorSection::Camera);
    assert!(session.checkpoint_pin);
    assert_eq!(session.autosave_minutes, 5);
    assert_eq!(session.onboarding.current, 0);

    let loaded = load_session_file(&path).expect("load corrupt file");
    assert_eq!(loaded.persist_local(), session.persist_local());

    // Truncated tail: valid prefix still applies, incomplete/invalid tail ignored.
    fs::write(
        &path,
        "version=1\nlanguage=ru\nui_scale=\ninspector_width=300\ntimeline_h",
    )
    .unwrap();
    let truncated = load_session_file(&path).expect("truncated load");
    assert_eq!(truncated.language, Language::Ru);
    assert_eq!(truncated.layout.inspector_width, 300.0);
    assert_eq!(truncated.visual.ui_scale_percent, 100);
    assert!(
        !truncated.visual.dev_mode,
        "legacy session without dev_mode defaults false"
    );

    // Unsafe non-finite values are rejected by strict and tolerant parsers.
    let mut strict = UiSession::new(Language::En);
    let before = strict.persist_local();
    assert!(strict.restore_local("inspector_width=NaN\n").is_err());
    assert_eq!(strict.persist_local(), before);
    fs::write(&path, "version=1\ntimeline_height=NaN\n").unwrap();
    let nan_loaded = load_session_file(&path).expect("NaN ignored");
    assert_eq!(nan_loaded.layout.timeline_height, DEFAULT_TIMELINE_HEIGHT);

    // Unsupported versions reject the whole file atomically.
    fs::write(&path, "version=9\nlanguage=ru\n").unwrap();
    let mut target = UiSession::new(Language::En);
    let before = target.persist_local();
    match load_session_file(&path) {
        Err(SessionLoadError::UnsupportedVersion(version)) => {
            assert!(version.contains('9'), "version detail: {version}")
        }
        other => panic!("expected unsupported version, got {other:?}"),
    }
    assert!(target.load_from_path(&path).is_err());
    assert_eq!(target.persist_local(), before);

    // Empty file loads defaults without error.
    fs::write(&path, "").unwrap();
    let empty = load_session_file(&path).expect("empty file");
    assert_eq!(
        empty.persist_local(),
        UiSession::new(Language::En).persist_local()
    );

    // Missing file reports NotFound through the public error type.
    let missing = temp.path.join("missing.txt");
    let error = load_session_file(&missing).expect_err("missing file");
    assert!(error.is_not_found());
    assert!(matches!(error, SessionLoadError::Io(_)));
}

#[test]
fn atomic_save_replaces_target_and_cleans_temp_files_on_failure() {
    let temp = TempSessionDir::new("atomic");
    let target = temp.path.join("nested").join("ui_session.txt");
    let mut first = UiSession::new(Language::En);
    first.visual.set_scale_percent(125);
    first.save_to_path(&target).expect("first save");
    assert!(target.exists());
    assert_eq!(
        workspace_files(&temp.path.join("nested")),
        vec!["ui_session.txt".to_string()]
    );
    assert_eq!(
        load_session_file(&target).unwrap().visual.ui_scale_percent,
        125
    );

    first.visual.set_scale_percent(175);
    first.save_to_path(&target).expect("overwrite save");
    assert_eq!(
        workspace_files(&temp.path.join("nested")),
        vec!["ui_session.txt".to_string()]
    );
    assert_eq!(
        load_session_file(&target).unwrap().visual.ui_scale_percent,
        175
    );

    // Failure path: target is a directory, so rename fails after temp write.
    let blocked = temp.path.join("blocked.txt");
    fs::create_dir_all(&blocked).unwrap();
    let error = save_session_file(&blocked, "version=1\n").expect_err("rename onto dir fails");
    assert!(!error.to_string().is_empty());
    let names = workspace_files(&temp.path);
    assert!(names.contains(&"blocked.txt".to_string()));
    assert!(
        names.iter().all(|name| !name.contains(".tmp.")),
        "temp file must be cleaned up: {names:?}"
    );
    assert!(fs::read_dir(&blocked).unwrap().next().is_none());
}

#[test]
fn desktop_scale_persists_applies_rem_size_and_restores_on_restart() {
    let temp = TempSessionDir::new("restart");
    let path = temp.session_path();
    let (mut app, mut window) = open_desktop_with_session_path(Some(path.clone()));
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        assert_close(window.rem_size().as_f32(), BASE_REM_PX);
        view.adjust_ui_scale(25, cx); // 125%
        assert_eq!(view.ui.visual.ui_scale_percent, 125);
        assert_eq!(view.metrics().percent(), 125);
        cx.notify();
    });
    window.draw();
    window.update(|view, _window, cx| {
        let saved = load_session_file(&path).expect("scale saved after adjustment");
        assert_eq!(saved.visual.ui_scale_percent, 125);
        assert_close(view.ui.metrics().rem_size_px(), 20.0);
        view.adjust_ui_scale(500, cx); // clamps to 200
        assert_eq!(view.ui.visual.ui_scale_percent, MAX_UI_SCALE_PERCENT);
    });
    window.draw();
    window.update(|_, window, _| assert_close(window.rem_size().as_f32(), 32.0));
    window.update(|view, _window, cx| {
        view.adjust_ui_scale(-500, cx); // clamps to 75
        assert_eq!(view.ui.visual.ui_scale_percent, MIN_UI_SCALE_PERCENT);
    });
    window.draw();
    window.update(|_, window, _| assert_close(window.rem_size().as_f32(), 12.0));
    // Smoke-render settings and palette overlays at minimum and maximum scale.
    window.update(|view, _window, cx| {
        view.open_settings(cx);
    });
    window.draw();
    window.update(|view, _window, cx| {
        view.adjust_ui_scale(500, cx);
        view.ui.open_overlay(Overlay::CommandPalette);
        cx.notify();
    });
    window.draw();
    window.update(|view, window, cx| {
        assert_eq!(view.ui.visual.ui_scale_percent, MAX_UI_SCALE_PERCENT);
        view.ui.close_overlay();
        let viewport = window.viewport_size();
        assert_eq!(
            view.last_effective,
            view.ui
                .effective_layout(viewport.width.as_f32(), viewport.height.as_f32())
        );
        cx.notify();
    });
    window.draw();
    let saved_before_restart = load_session_file(&path).expect("saved before restart");
    assert_eq!(
        saved_before_restart.visual.ui_scale_percent,
        MAX_UI_SCALE_PERCENT
    );
    close_desktop(&mut app, window);

    // Restart: a fresh desktop view loading the same file restores scale and rem.
    let (mut app2, mut window2) = open_desktop_with_session_path(Some(path.clone()));
    window2.update(|view, window, _cx| {
        assert_eq!(view.ui.visual.ui_scale_percent, MAX_UI_SCALE_PERCENT);
        assert_close(view.metrics().rem_size_px(), 32.0);
        assert_close(window.rem_size().as_f32(), 32.0);
    });
    window2.draw();
    close_desktop(&mut app2, window2);
}

#[test]
fn desktop_restore_corrupted_file_starts_defaults_and_draws() {
    let temp = TempSessionDir::new("desktop-corrupt");
    let path = temp.session_path();
    fs::write(
        &path,
        "version=1\nlanguage=ru\nui_scale=not-a-number\ngarbage\nui_scale=150\n",
    )
    .unwrap();
    let (mut app, mut window) = open_desktop_with_session_path(Some(path.clone()));
    window.update(|view, _window, _cx| {
        assert_eq!(view.ui.language, Language::Ru);
        assert_eq!(view.ui.visual.ui_scale_percent, 150);
    });
    window.draw();
    close_desktop(&mut app, window);

    fs::write(&path, "version=99\nlanguage=ru\n").unwrap();
    let (mut app, mut window) = open_desktop_with_session_path(Some(path));
    window.update(|view, _window, _cx| {
        assert_eq!(view.ui.language, Language::En);
        assert_eq!(view.ui.visual.ui_scale_percent, 100);
    });
    window.draw();
    close_desktop(&mut app, window);
}

#[test]
fn desktop_drag_and_keyboard_resize_clamp_and_persist() {
    let temp = TempSessionDir::new("drag");
    let path = temp.session_path();
    let (mut app, mut window) = open_desktop_with_session_path(Some(path.clone()));
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        // Inspector drag: left widens, right narrows, clamps at bounds.
        view.on_inspector_resize_mouse_down(
            &MouseDownEvent {
                button: MouseButton::Left,
                position: point(px(1000.0), px(500.0)),
                modifiers: Modifiers::none(),
                click_count: 1,
                first_mouse: false,
            },
            window,
            cx,
        );
        assert!(view.panel_drag.is_some());
        assert_eq!(view.ui.focus.focused(), FocusRegion::Inspector);
        view.on_root_mouse_move(
            &MouseMoveEvent {
                position: point(px(900.0), px(500.0)),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::none(),
            },
            window,
            cx,
        );
        assert_close(view.ui.layout.inspector_width, 460.0);
        view.on_root_mouse_move(
            &MouseMoveEvent {
                position: point(px(-10_000.0), px(500.0)),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::none(),
            },
            window,
            cx,
        );
        assert_close(view.ui.layout.inspector_width, MAX_INSPECTOR_WIDTH);
        view.on_root_mouse_move(
            &MouseMoveEvent {
                position: point(px(20_000.0), px(500.0)),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::none(),
            },
            window,
            cx,
        );
        assert_close(view.ui.layout.inspector_width, MIN_INSPECTOR_WIDTH);
        view.on_root_mouse_up(
            &MouseUpEvent {
                button: MouseButton::Left,
                position: point(px(20_000.0), px(500.0)),
                modifiers: Modifiers::none(),
                click_count: 1,
            },
            window,
            cx,
        );
        assert!(view.panel_drag.is_none());
        let saved = load_session_file(&path).expect("drag persisted");
        assert_close(saved.layout.inspector_width, MIN_INSPECTOR_WIDTH);

        // Timeline drag: up grows, down shrinks, clamps at bounds.
        view.on_timeline_resize_mouse_down(
            &MouseDownEvent {
                button: MouseButton::Left,
                position: point(px(400.0), px(700.0)),
                modifiers: Modifiers::none(),
                click_count: 1,
                first_mouse: false,
            },
            window,
            cx,
        );
        assert_eq!(view.ui.focus.focused(), FocusRegion::Timeline);
        view.on_root_mouse_move(
            &MouseMoveEvent {
                position: point(px(400.0), px(600.0)),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::none(),
            },
            window,
            cx,
        );
        assert_close(view.ui.layout.timeline_height, 196.0);
        view.on_root_mouse_move(
            &MouseMoveEvent {
                position: point(px(400.0), px(-10_000.0)),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::none(),
            },
            window,
            cx,
        );
        assert_close(view.ui.layout.timeline_height, MAX_TIMELINE_HEIGHT);
        view.on_root_mouse_move(
            &MouseMoveEvent {
                position: point(px(400.0), px(10_000.0)),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::none(),
            },
            window,
            cx,
        );
        assert_close(view.ui.layout.timeline_height, MIN_TIMELINE_HEIGHT);
        view.on_root_mouse_up_out(
            &MouseUpEvent {
                button: MouseButton::Left,
                position: point(px(400.0), px(10_000.0)),
                modifiers: Modifiers::none(),
                click_count: 1,
            },
            window,
            cx,
        );
        assert!(view.panel_drag.is_none());
        let saved = load_session_file(&path).expect("timeline drag persisted");
        assert_close(saved.layout.timeline_height, MIN_TIMELINE_HEIGHT);

        // Scale-aware drag: at 150%, 75 physical px = 50 logical px.
        view.ui.visual.set_scale_percent(150);
        view.sync_ui_session_file();
        view.ui.layout.set_inspector_width(300.0);
        view.on_inspector_resize_mouse_down(
            &MouseDownEvent {
                button: MouseButton::Left,
                position: point(px(1000.0), px(500.0)),
                modifiers: Modifiers::none(),
                click_count: 1,
                first_mouse: false,
            },
            window,
            cx,
        );
        view.on_root_mouse_move(
            &MouseMoveEvent {
                position: point(px(925.0), px(500.0)),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::none(),
            },
            window,
            cx,
        );
        assert_close(view.ui.layout.inspector_width, 350.0);
        view.on_root_mouse_up(
            &MouseUpEvent {
                button: MouseButton::Left,
                position: point(px(925.0), px(500.0)),
                modifiers: Modifiers::none(),
                click_count: 1,
            },
            window,
            cx,
        );
        cx.notify();
    });
    window.draw();

    // Keyboard accessibility: Inspector focus Left/Right, Timeline focus Up/Down.
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        view.ui.layout.set_inspector_width(360.0);
        view.ui.layout.set_timeline_height(96.0);
        view.ui.focus.set(FocusRegion::Inspector);
        view.on_root_key_down(&key_event("left", Modifiers::none()), window, cx);
        assert_close(view.ui.layout.inspector_width, 376.0);
        view.on_root_key_down(&key_event("right", Modifiers::none()), window, cx);
        assert_close(view.ui.layout.inspector_width, 360.0);
        for _ in 0..30 {
            view.on_root_key_down(&key_event("left", Modifiers::none()), window, cx);
        }
        assert_close(view.ui.layout.inspector_width, MAX_INSPECTOR_WIDTH);
        view.ui.focus.set(FocusRegion::Timeline);
        view.on_root_key_down(&key_event("up", Modifiers::none()), window, cx);
        assert_close(view.ui.layout.timeline_height, 112.0);
        view.on_root_key_down(&key_event("down", Modifiers::none()), window, cx);
        assert_close(view.ui.layout.timeline_height, 96.0);
        for _ in 0..30 {
            view.on_root_key_down(&key_event("down", Modifiers::none()), window, cx);
        }
        assert_close(view.ui.layout.timeline_height, MIN_TIMELINE_HEIGHT);
        cx.notify();
    });
    window.draw();

    // Palette resize + reset commands mirror real layout state.
    window.update(|view, _window, cx| {
        view.ui.layout.set_inspector_width(360.0);
        view.invoke_palette_action(PaletteAction::InspectorWider, cx);
        assert_close(view.ui.layout.inspector_width, 376.0);
        view.invoke_palette_action(PaletteAction::InspectorNarrower, cx);
        assert_close(view.ui.layout.inspector_width, 360.0);
        view.ui.layout.set_timeline_height(96.0);
        view.invoke_palette_action(PaletteAction::TimelineTaller, cx);
        assert_close(view.ui.layout.timeline_height, 112.0);
        view.invoke_palette_action(PaletteAction::TimelineShorter, cx);
        assert_close(view.ui.layout.timeline_height, 96.0);
    });
    window.draw();
    let saved = load_session_file(&path).expect("keyboard/palette persisted");
    assert_close(saved.layout.inspector_width, 360.0);
    assert_close(saved.layout.timeline_height, 96.0);
    close_desktop(&mut app, window);
}

#[test]
fn desktop_reset_ui_session_restores_defaults_and_persists() {
    let temp = TempSessionDir::new("reset");
    let path = temp.session_path();
    let (mut app, mut window) = open_desktop_with_session_path(Some(path.clone()));
    window.update(|view, _window, cx| {
        view.ui.set_language(Language::Ru);
        view.ui.layout.resize_inspector(100.0);
        view.ui.layout.resize_timeline(60.0);
        view.ui.visual.set_scale_percent(175);
        view.ui.visual.reduced_motion = true;
        view.ui.visual.dev_mode = true;
        view.ui.visual.color_mode = CellColorMode::EnergyRawEmax;
        view.ui.onboarding.dismiss();
        view.ui
            .set_inspector_section_collapsed(InspectorSection::Camera, true);
        view.ui.inspector_section_focus = InspectorSection::Energy;
        view.set_color_mode(CellColorMode::EnergyRawEmax, cx);
        view.sync_ui_session_file();
        assert_eq!(
            load_session_file(&path).unwrap().visual.ui_scale_percent,
            175
        );
        view.reset_ui_session(cx);
        let defaults = UiSession::new(Language::En);
        assert_eq!(view.ui.persist_local(), defaults.persist_local());
        assert_eq!(view.ui.language, Language::En);
        assert_eq!(view.ui.overlay, Overlay::None);
        assert_close(view.ui.layout.inspector_width, DEFAULT_INSPECTOR_WIDTH);
        assert_close(view.ui.layout.timeline_height, DEFAULT_TIMELINE_HEIGHT);
        assert_eq!(view.ui.visual.ui_scale_percent, 100);
        assert!(!view.ui.visual.dev_mode, "reset restores Game View default");
        assert_eq!(view.color_mode, CellColorMode::PhenotypeNatural);
        assert_eq!(
            view.shared.borrow().color_mode,
            CellColorMode::PhenotypeNatural
        );
        let saved = load_session_file(&path).expect("reset persisted");
        assert_eq!(saved.persist_local(), defaults.persist_local());

        // Palette reset action also resets and persists.
        view.ui.set_language(Language::Ru);
        view.ui.visual.set_scale_percent(150);
        view.ui.layout.set_inspector_width(500.0);
        view.ui.open_overlay(Overlay::Settings);
        cx.notify();
        view.invoke_palette_action(PaletteAction::ResetSession, cx);
        assert_eq!(view.ui.language, Language::En);
        assert_eq!(view.ui.visual.ui_scale_percent, 100);
        assert_close(view.ui.layout.inspector_width, DEFAULT_INSPECTOR_WIDTH);
        assert_eq!(view.ui.overlay, Overlay::None);
        let saved = load_session_file(&path).expect("palette reset persisted");
        assert_eq!(saved.persist_local(), defaults.persist_local());
    });
    window.draw();
    close_desktop(&mut app, window);
}

#[test]
fn palette_lists_session_reset_and_resize_commands_in_both_languages() {
    let layout = PanelLayout::default();
    let context = PaletteContext::new(SimState::Paused, true, false, true, false);
    for language in Language::ALL {
        let entries = build_palette_entries(context, &layout, language);
        for (id, action) in [
            ("settings.reset_session", PaletteAction::ResetSession),
            (
                "settings.inspector_narrower",
                PaletteAction::InspectorNarrower,
            ),
            ("settings.inspector_wider", PaletteAction::InspectorWider),
            ("settings.timeline_shorter", PaletteAction::TimelineShorter),
            ("settings.timeline_taller", PaletteAction::TimelineTaller),
            ("settings.toggle_dev_mode", PaletteAction::ToggleDevMode),
        ] {
            let entry = entries
                .iter()
                .find(|entry| entry.id == id)
                .unwrap_or_else(|| panic!("missing {id} in {language:?}"));
            assert_eq!(entry.action, Some(action));
            assert!(entry.is_executable());
            assert!(!entry.label.contains("⟦missing:"));
            assert!(!entry.label.contains("⟦EN fallback:"));
        }
    }
    let entries = build_palette_entries(context, &layout, Language::En);
    assert!(!filter_entries(&entries, "reset ui session").is_empty());
    assert!(!filter_entries(&entries, "inspector wider").is_empty());
    for key in [
        "settings.reset_session",
        "settings.layout_hint",
        "settings.layout_state",
        "layout.resize.inspector",
        "layout.resize.timeline",
        "layout.mode.compact",
        "layout.mode.standard",
        "palette.action.reset_session",
        "palette.action.inspector_narrower",
        "palette.action.inspector_wider",
        "palette.action.timeline_shorter",
        "palette.action.timeline_taller",
        "palette.action.toggle_dev_mode",
        "settings.dev_mode",
        "settings.dev_mode_help",
    ] {
        for language in Language::ALL {
            let text = tr(language, key);
            assert!(!text.contains("⟦missing:"), "{key} missing in {language:?}");
            assert!(
                !text.contains("⟦EN fallback:"),
                "{key} untranslated in {language:?}"
            );
        }
    }
}

#[test]
fn desktop_1024x576_renders_canonical_status_bar_and_timeline_smoke() {
    let mut app = TestApp::new();
    let mut window = app.open_window_with_options(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: point(px(0.0), px(0.0)),
                size: size(px(1024.0), px(576.0)),
            })),
            ..Default::default()
        },
        |window, cx| VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4)),
    );
    window.update(|view, _, _| view.poll_requested = false);
    window.draw();
    window.update(|view, window, cx| {
        let viewport = window.viewport_size();
        assert!(
            viewport.width.as_f32() >= px(1000.0).as_f32(),
            "expected 1024-wide test window, got {viewport:?}"
        );
        assert!(!view.ui.visual.dev_mode, "Game View default");
        assert!(
            view.last_effective.timeline_height.is_some(),
            "timeline panel remains visible at 1024x576"
        );
        assert!(view.last_effective.inspector_width.is_some());
        cx.notify();
    });
    for language in [Language::Ru, Language::En] {
        window.update(|view, _, cx| {
            view.ui.set_language(language);
            view.ui.visual.dev_mode = false;
            cx.notify();
        });
        window.draw();
    }
    window.update(|view, _, cx| {
        view.ui.visual.dev_mode = true;
        cx.notify();
    });
    window.draw();
    window.update(|view, _, cx| {
        view.ui.visual.dev_mode = false;
        cx.notify();
    });
    window.draw();
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn adaptive_layout_wires_into_render_and_compact_window_smoke() {
    let (mut app, mut window) = open_desktop_with_session_path(None);
    window.update(|view, window, _cx| {
        let viewport = window.viewport_size();
        let expected = view
            .ui
            .effective_layout(viewport.width.as_f32(), viewport.height.as_f32());
        assert_eq!(view.last_effective, expected);
        assert!(view.ui.effective_layout(600.0, 460.0).compact);
        assert!(
            view.ui
                .effective_layout(
                    COMPACT_WORKSPACE_WIDTH - 1.0,
                    COMPACT_WORKSPACE_HEIGHT + 100.0
                )
                .compact
        );
    });
    // Draw at 75%, 100% and 200% with overlays; rem size and adaptive layout
    // are recomputed for the real window viewport each render.
    for percent in [75u16, 100, 200] {
        window.update(|view, _window, cx| {
            view.ui.visual.set_scale_percent(percent);
            view.ui.open_overlay(Overlay::Settings);
            cx.notify();
        });
        window.draw();
        window.update(|view, window, _cx| {
            assert_close(
                window.rem_size().as_f32(),
                UiMetrics::from_percent(percent).rem_size_px(),
            );
            let viewport = window.viewport_size();
            assert_eq!(
                view.last_effective,
                view.ui
                    .effective_layout(viewport.width.as_f32(), viewport.height.as_f32())
            );
        });
    }
    close_desktop(&mut app, window);

    // Small test window exercises the compact/auto-hidden render path.
    let mut small_app = TestApp::new();
    let mut small_window = small_app.open_window_with_options(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: point(px(0.0), px(0.0)),
                size: size(px(640.0), px(460.0)),
            })),
            ..Default::default()
        },
        |window, cx| VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4)),
    );
    small_window.update(|view, _, _| view.poll_requested = false);
    small_window.draw();
    small_window.update(|view, window, _cx| {
        let viewport = window.viewport_size();
        if viewport.width.as_f32() < 720.0 && viewport.height.as_f32() < 480.0 {
            assert!(view.last_effective.compact);
            assert_eq!(view.last_effective.inspector_width, None);
            assert_eq!(view.last_effective.timeline_height, None);
        }
        let expected = view
            .ui
            .effective_layout(viewport.width.as_f32(), viewport.height.as_f32());
        assert_eq!(view.last_effective, expected);
    });
    small_window.update(|view, _window, cx| {
        view.ui.open_overlay(Overlay::Settings);
        cx.notify();
    });
    small_window.draw();
    close_desktop(&mut small_app, small_window);
}
