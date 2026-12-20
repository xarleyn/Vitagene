//! Detached Genome Editor window tests (VIT-134): pop-out, single instance,
//! live shared runtime sync, reattach state preservation, UiSession persistence
//! and close prompt/lifecycle behavior via GPUI test-support.

use super::*;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    Bounds, Entity, Keystroke, Modifiers, Pixels, TestApp, TestAppContext, TestAppWindow,
    VisualTestContext,
};

use crate::genome_lab::GenomeLabTab;
use crate::genome_lab_ui::{
    LAB_EDITOR_VIEWPORT_HEIGHT_PX, LAB_WORKSPACE_INSPECTOR_WIDTH_PX, LAB_WORKSPACE_NAV_WIDTH_PX,
    LAB_WORKSPACE_STATUS_SLOT_HEIGHT_PX, LabWorkspaceLayout,
};
use crate::runtime_windows::GENOME_EDITOR_WINDOW_TITLE;
use crate::ui_session::UiMetrics;
use crate::ui_session::{
    GenomeEditorBounds, GenomeEditorWindowState, UiSession, load_session_file,
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const VALID_ASM: &str = "GENE Main\n    SENSE NUTRIENTS -> R0\n    THRUST R0\n    HALT\nEND\n";

fn genome_ref(asm: &str) -> (vitagene_protocol::sim::GenomeRefV1, Vec<u8>) {
    let assembled = vitagene_genome_lab::assemble(asm).expect("test assembly must compile");
    (
        vitagene_protocol::sim::GenomeRefV1::new(
            assembled.isa_version,
            vitagene_protocol::Digest::from_bytes(assembled.digest),
        ),
        assembled.bytes,
    )
}

fn temp_session_path(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "vitagene_editor_window_{label}_{}_{}",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir.join("ui_session.txt")
}

fn open_main() -> (TestApp, TestAppWindow<DesktopRuntime>) {
    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| {
        DesktopRuntime::new_for_test(window, cx, SimBridge::spawn_demo(4))
    });
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();
    (app, window)
}

fn open_main_with_session_path(path: PathBuf) -> (TestApp, TestAppWindow<DesktopRuntime>) {
    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| {
        DesktopRuntime::new_for_test_with_session_path(window, cx, SimBridge::spawn_demo(4), path)
    });
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();
    (app, window)
}

fn editor_handle(app: &TestApp) -> Option<gpui::AnyWindowHandle> {
    app.windows()
        .into_iter()
        .find(|handle| handle.downcast::<GenomeEditorWindow>().is_some())
}

fn main_handles(app: &TestApp) -> usize {
    app.windows()
        .into_iter()
        .filter(|handle| handle.downcast::<DesktopRuntime>().is_some())
        .count()
}

fn load_valid_draft(window: &mut TestAppWindow<DesktopRuntime>) {
    let (reference, bytes) = genome_ref(VALID_ASM);
    window.update(|view, _, cx| {
        view.genome_lab
            .load_genome(Some(reference), &bytes)
            .expect("draft loads")
            .expect("new draft");
        view.ui.open_overlay(Overlay::GenomeLab);
        cx.notify();
    });
    window.draw();
}

fn key_event(key: &str, modifiers: Modifiers, key_char: Option<&str>) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke {
            modifiers,
            key: key.to_owned(),
            key_char: key_char.map(str::to_owned),
        },
        is_held: false,
        prefer_character_input: false,
    }
}

fn draw_any_window(app: &mut TestApp, handle: gpui::AnyWindowHandle) {
    app.update(|cx| {
        handle
            .update(cx, |_, window, cx| {
                window.draw(cx).clear(cx);
            })
            .unwrap();
    });
}

fn draw_visual(cx: &mut VisualTestContext) {
    cx.update(|window, app| {
        window.draw(app).clear(app);
    });
    cx.run_until_parked();
}

fn debug_rect(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug bounds for {selector}"))
}

fn load_valid_draft_visual(view: &Entity<DesktopRuntime>, cx: &mut VisualTestContext) {
    let (reference, bytes) = genome_ref(VALID_ASM);
    view.update(cx, |view, cx| {
        view.genome_lab
            .load_genome(Some(reference), &bytes)
            .expect("draft loads")
            .expect("new draft");
        view.ui.open_overlay(Overlay::GenomeLab);
        view.sync_lab_editor(cx);
        cx.notify();
    });
    cx.run_until_parked();
}

fn left(bounds: &Bounds<Pixels>) -> f32 {
    bounds.origin.x.as_f32()
}

fn top(bounds: &Bounds<Pixels>) -> f32 {
    bounds.origin.y.as_f32()
}

fn right(bounds: &Bounds<Pixels>) -> f32 {
    bounds.origin.x.as_f32() + bounds.size.width.as_f32()
}

fn bottom(bounds: &Bounds<Pixels>) -> f32 {
    bounds.origin.y.as_f32() + bounds.size.height.as_f32()
}

fn width(bounds: &Bounds<Pixels>) -> f32 {
    bounds.size.width.as_f32()
}

fn height(bounds: &Bounds<Pixels>) -> f32 {
    bounds.size.height.as_f32()
}

fn assert_same_three_pane(
    cx: &mut VisualTestContext,
) -> (
    Bounds<Pixels>,
    Bounds<Pixels>,
    Bounds<Pixels>,
    Bounds<Pixels>,
) {
    let root = debug_rect(cx, "lab-workspace-root");
    let nav = debug_rect(cx, "lab-workspace-nav");
    let center = debug_rect(cx, "lab-workspace-center");
    let inspector = debug_rect(cx, "lab-workspace-inspector");
    let viewport = debug_rect(cx, "lab-editor-viewport-frame");
    let status = debug_rect(cx, "lab-workspace-status-slot");
    let g0 = debug_rect(cx, "lab-library-g0_phototroph");

    assert!(
        (width(&nav) - LAB_WORKSPACE_NAV_WIDTH_PX).abs() <= 2.5,
        "nav width was {}",
        width(&nav)
    );
    assert!(
        (width(&inspector) - LAB_WORKSPACE_INSPECTOR_WIDTH_PX).abs() <= 2.5,
        "inspector width was {}",
        width(&inspector)
    );
    assert!(left(&nav) >= left(&root) - 0.5);
    assert!(right(&nav) <= left(&center) + 0.5);
    assert!(right(&center) <= left(&inspector) + 0.5);
    assert!(right(&inspector) <= right(&root) + 0.5);
    assert!(
        (height(&nav) - height(&center)).abs() <= 1.0,
        "pane heights differ: nav={} center={} inspector={} root={}",
        height(&nav),
        height(&center),
        height(&inspector),
        height(&root)
    );
    assert!((height(&inspector) - height(&center)).abs() <= 1.0);
    assert!(bottom(&nav) <= top(&status) + 0.5);
    assert!(top(&center) >= top(&root) - 0.5);
    assert!(bottom(&center) <= top(&status) + 0.5);
    assert!(
        (height(&status) - LAB_WORKSPACE_STATUS_SLOT_HEIGHT_PX).abs() <= 1.0,
        "status slot height was {}",
        height(&status)
    );
    assert!(left(&status) >= left(&root) - 0.5);
    assert!(right(&status) <= right(&root) + 0.5);
    assert!(bottom(&status) <= bottom(&root) + 0.5);
    assert!(left(&g0) >= left(&nav) - 0.5);
    assert!(right(&g0) <= right(&nav) + 0.5);
    assert!(
        height(&viewport) > LAB_EDITOR_VIEWPORT_HEIGHT_PX,
        "editor viewport should grow beyond the 420 px fallback, got viewport={} center={} root={} card={:?}",
        height(&viewport),
        height(&center),
        height(&root),
        cx.debug_bounds("genome-lab-overlay")
            .map(|b| (left(&b), top(&b), width(&b), height(&b)))
    );
    assert!(top(&viewport) >= top(&center) - 0.5);
    assert!(bottom(&viewport) <= bottom(&center) + 0.5);
    assert!(width(&viewport) <= width(&center) + 0.5);
    (nav, center, inspector, viewport)
}

fn assert_narrow_collapsed(cx: &mut VisualTestContext) {
    let root = debug_rect(cx, "lab-workspace-root");
    let center = debug_rect(cx, "lab-workspace-center");
    let nav_toggle = debug_rect(cx, "lab-workspace-toggle-nav");
    let inspector_toggle = debug_rect(cx, "lab-workspace-toggle-inspector");
    assert!(cx.debug_bounds("lab-workspace-nav").is_none());
    assert!(cx.debug_bounds("lab-workspace-inspector").is_none());
    assert!(cx.debug_bounds("lab-library-g0_phototroph").is_none());
    assert!(height(&nav_toggle) >= 23.5);
    assert!(height(&inspector_toggle) >= 23.5);
    assert!(left(&center) >= left(&root) - 0.5);
    assert!(right(&center) <= right(&root) + 0.5);
    assert!(right(&nav_toggle) <= right(&root) + 0.5);
    assert!(right(&inspector_toggle) <= right(&root) + 0.5);
}

fn assert_drawer_within_root(cx: &mut VisualTestContext, selector: &'static str) {
    let root = debug_rect(cx, "lab-workspace-root");
    let center = debug_rect(cx, "lab-workspace-center");
    let drawer = debug_rect(cx, selector);
    assert!(left(&drawer) >= left(&root) - 0.5);
    assert!(right(&drawer) <= right(&root) + 0.5);
    assert!(bottom(&drawer) <= top(&center) + 0.5);
    assert!(right(&center) <= right(&root) + 0.5);
}

#[gpui::test]
async fn sandbox_controls_inspector_and_source_fit_wide_and_narrow(cx: &mut TestAppContext) {
    let (view, window_cx) = cx.add_window_view(|window, cx| {
        let mut runtime = DesktopRuntime::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        runtime
    });
    load_valid_draft_visual(&view, window_cx);
    view.update(window_cx, |view, cx| {
        view.catalogue_genome_lab_tab(GenomeLabTab::Sandbox, cx);
    });
    window_cx.simulate_resize(size(px(1400.0), px(900.0)));
    draw_visual(window_cx);
    let step = debug_rect(window_cx, "lab-sbx-step");
    window_cx.simulate_click(step.center(), Modifiers::none());
    draw_visual(window_cx);
    let inspector = debug_rect(window_cx, "lab-workspace-inspector");
    let center = debug_rect(window_cx, "lab-workspace-center");
    let source = debug_rect(window_cx, "lab-sbx-source");
    let marker = debug_rect(window_cx, "lab-sbx-active-gene");
    let nav = debug_rect(window_cx, "lab-workspace-nav");
    assert!(left(&marker) >= left(&nav) && right(&marker) <= right(&nav));
    assert!(height(&source) > height(&center) / 2.0);
    assert!(bottom(&source) <= bottom(&center) + 0.5);
    assert!(right(&source) <= right(&center) + 0.5);
    for id in [
        "lab-sbx-inspection",
        "lab-sbx-registers",
        "lab-sbx-memory",
        "lab-sbx-trace",
    ] {
        let section = debug_rect(window_cx, id);
        assert!(left(&section) >= left(&inspector) - 0.5);
        assert!(right(&section) <= right(&inspector) + 0.5);
        assert!(height(&section) > 0.0);
    }
    for (a, b) in [("lab-sbx-R0", "lab-sbx-R1"), ("lab-sbx-M0", "lab-sbx-M1")] {
        let first = debug_rect(window_cx, a);
        let second = debug_rect(window_cx, b);
        assert!((top(&first) - top(&second)).abs() <= 0.5);
        assert!(left(&first) >= left(&inspector));
        assert!(right(&first) <= left(&second));
        assert!(right(&second) <= right(&inspector));
    }
    view.update(window_cx, |view, _| {
        assert_eq!(view.lab_sandbox_active_gene(), Some(0));
    });
    window_cx.simulate_resize(size(px(920.0), px(820.0)));
    draw_visual(window_cx);
    assert!(window_cx.debug_bounds("lab-sbx-registers").is_none());
    let toggle = debug_rect(window_cx, "lab-workspace-toggle-inspector");
    window_cx.simulate_click(toggle.center(), Modifiers::none());
    draw_visual(window_cx);
    assert_drawer_within_root(window_cx, "lab-workspace-inspector-drawer");
    let source = debug_rect(window_cx, "lab-sbx-source");
    assert!(height(&source) > 0.0);
    let registers = debug_rect(window_cx, "lab-sbx-registers");
    let drawer = debug_rect(window_cx, "lab-workspace-inspector-drawer");
    assert!(right(&registers) <= right(&drawer) + 0.5);
    window_cx.simulate_resize(size(px(1024.), px(576.)));
    view.update(window_cx, |runtime, cx| {
        runtime.ui.visual.set_scale_percent(150);
        cx.notify();
    });
    draw_visual(window_cx);
    let small_source = debug_rect(window_cx, "lab-sbx-source");
    assert!(
        height(&small_source) >= 54.,
        "source collapsed with open inspector: {small_source:?}"
    );
    assert_drawer_within_root(window_cx, "lab-workspace-inspector-drawer");
    view.update(window_cx, |runtime, cx| {
        runtime.ui.visual.set_scale_percent(100);
        cx.notify();
    });
    window_cx.simulate_resize(size(px(920.), px(820.)));
    draw_visual(window_cx);
    let run = debug_rect(window_cx, "lab-sbx-run");
    window_cx.simulate_click(run.center(), Modifiers::none());
    draw_visual(window_cx);
    view.update(window_cx, |view, _| {
        let snapshot = view
            .genome_lab
            .sandbox_state()
            .last_snapshot
            .as_ref()
            .unwrap();
        assert!(snapshot.stop_reason.is_some());
        assert!(snapshot.steps_taken > 1);
    });
    let restart = debug_rect(window_cx, "lab-sbx-step");
    window_cx.simulate_click(restart.center(), Modifiers::none());
    draw_visual(window_cx);
    view.update(window_cx, |view, _| {
        let snapshot = view
            .genome_lab
            .sandbox_state()
            .last_snapshot
            .as_ref()
            .unwrap();
        assert_eq!(snapshot.steps_taken, 1);
        assert!(snapshot.stop_reason.is_none());
    });
    let reset = debug_rect(window_cx, "lab-sbx-start");
    window_cx.simulate_click(reset.center(), Modifiers::none());
    draw_visual(window_cx);
    view.update(window_cx, |view, _| {
        assert_eq!(view.lab_sandbox_active_gene(), None)
    });
}

#[gpui::test]
async fn overlay_workspace_shared_three_pane_fills_height_and_collapses_narrow(
    cx: &mut TestAppContext,
) {
    let (view, window_cx) = cx.add_window_view(|window, cx| {
        let mut runtime = DesktopRuntime::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        runtime
    });
    load_valid_draft_visual(&view, window_cx);

    window_cx.simulate_resize(size(px(1400.0), px(900.0)));
    window_cx.run_until_parked();
    draw_visual(window_cx);
    let (nav, _center, inspector, viewport_short) = assert_same_three_pane(window_cx);
    let root_short = debug_rect(window_cx, "lab-workspace-root");
    let card = debug_rect(window_cx, "genome-lab-overlay");
    let window_height = window_cx.update(|window, _| window.viewport_size().height.as_f32());
    assert!(bottom(&root_short) <= bottom(&card) + 0.5);
    assert!(bottom(&card) <= window_height + 0.5);

    window_cx.simulate_resize(size(px(1400.0), px(1040.0)));
    window_cx.run_until_parked();
    draw_visual(window_cx);
    let (nav_tall, _center_tall, inspector_tall, viewport_tall) = assert_same_three_pane(window_cx);
    assert!((nav_tall.size.width.as_f32() - nav.size.width.as_f32()).abs() <= 0.5);
    assert!((inspector_tall.size.width.as_f32() - inspector.size.width.as_f32()).abs() <= 0.5);
    assert!(
        viewport_tall.size.height.as_f32() > viewport_short.size.height.as_f32() + 40.0,
        "editor did not fill extra height: short={} tall={}",
        viewport_short.size.height.as_f32(),
        viewport_tall.size.height.as_f32()
    );

    window_cx.simulate_resize(size(px(920.0), px(900.0)));
    window_cx.run_until_parked();
    draw_visual(window_cx);
    assert_narrow_collapsed(window_cx);
    let toggle = debug_rect(window_cx, "lab-workspace-toggle-nav");
    window_cx.simulate_click(toggle.center(), Modifiers::none());
    draw_visual(window_cx);
    assert_drawer_within_root(window_cx, "lab-workspace-nav-drawer");
    let drawer = debug_rect(window_cx, "lab-workspace-nav-drawer");
    let g0 = debug_rect(window_cx, "lab-library-g0_phototroph");
    assert!(left(&g0) >= left(&drawer) - 0.5);
    assert!(right(&g0) <= right(&drawer) + 0.5);
    view.update(window_cx, |view, _| {
        assert_eq!(
            view.lab_editor.workspace_drawer,
            crate::genome_lab_ui::LabWorkspaceDrawer::Navigation
        );
    });
    let toggle = debug_rect(window_cx, "lab-workspace-toggle-nav");
    window_cx.simulate_click(toggle.center(), Modifiers::none());
    draw_visual(window_cx);
    assert!(window_cx.debug_bounds("lab-workspace-nav-drawer").is_none());
}

fn exercise_lab_chrome(view: &Entity<DesktopRuntime>, cx: &mut VisualTestContext) {
    for (w, h) in [(1680.0, 1000.0), (1024.0, 576.0)] {
        cx.simulate_resize(size(px(w), px(h)));
        for scale in [100, 125, 150] {
            view.update(cx, |rt, cx| {
                rt.ui.visual.set_scale_percent(scale);
                rt.set_language(
                    if scale == 100 {
                        Language::En
                    } else {
                        Language::Ru
                    },
                    cx,
                );
                cx.notify();
            });
            draw_visual(cx);
            let header = debug_rect(cx, "lab-header");
            let status = debug_rect(cx, "lab-workspace-status-slot");
            let editor = debug_rect(cx, "lab-editor-viewport-frame");
            assert!((height(&header) - 36.0).abs() <= 1.0, "{header:?}");
            assert!(
                bottom(&status) <= h && height(&status) >= 24.0,
                "{status:?}"
            );
            assert!(
                top(&editor) >= bottom(&header) && bottom(&editor) <= top(&status),
                "{editor:?}"
            );
            assert!(height(&editor) > h * 0.45, "{editor:?}");
            let mut last = left(&header);
            let slots = debug_rect(cx, "lab-document-tabs");
            assert!(
                width(&slots) >= 100.0,
                "no readable document title at {w} {scale}%: {slots:?}"
            );
            for name in [
                "lab-file",
                "lab-doc-new",
                "lab-doc-open",
                "lab-doc-save",
                "lab-doc-save-as",
                "lab-tab-editor",
                "lab-tab-explorer",
                "lab-tab-compare",
                "lab-tab-sandbox",
                "lab-tab-apply",
            ] {
                let control = debug_rect(cx, name);
                assert!(
                    left(&control) >= last - 1.0
                        && right(&control) <= right(&header)
                        && top(&control) >= top(&header)
                        && bottom(&control) <= bottom(&header)
                        && height(&control) >= 24.0
                        && width(&control) >= 24.0,
                    "{name} {control:?} in {header:?}"
                );
                last = right(&control);
            }
        }
    }
    let before = view.read_with(cx, |rt, _| rt.genome_lab.edit_buffer().to_owned());
    let code = debug_rect(cx, "lab-editor-viewport-frame");
    cx.simulate_click(code.center(), Modifiers::none());
    cx.simulate_keystrokes("alt-f");
    draw_visual(cx);
    let menu = debug_rect(cx, "lab-file-menu");
    let last = debug_rect(cx, "lab-file-item-9");
    assert!(
        bottom(&last) <= bottom(&menu) && bottom(&menu) <= 576.0,
        "{last:?} in {menu:?}"
    );
    for key in ["end", "up", "up", "enter"] {
        cx.simulate_keystrokes(key);
    }
    draw_visual(cx);
    assert_eq!(
        view.read_with(cx, |rt, _| rt.lab_popup),
        crate::genome_lab_ui::LabPopup::Templates(0)
    );
    cx.simulate_keystrokes("escape escape");
    draw_visual(cx);
    assert!(cx.debug_bounds("lab-file-menu").is_none());
    cx.simulate_keystrokes("alt-i");
    draw_visual(cx);
    let panel = debug_rect(cx, "lab-status-details");
    assert!(
        top(&panel) >= 0.0 && bottom(&panel) <= 576.0 && height(&panel) > 40.0,
        "{panel:?}"
    );
    cx.simulate_keystrokes("escape");
    draw_visual(cx);
    assert!(cx.debug_bounds("lab-status-details").is_none());
    assert_eq!(
        view.read_with(cx, |rt, _| rt.genome_lab.edit_buffer().to_owned()),
        before
    );
    let bar = debug_rect(cx, "lab-workspace-status-slot");
    cx.simulate_click(bar.center(), Modifiers::none());
    draw_visual(cx);
    assert!(cx.debug_bounds("lab-status-details").is_some());
    cx.simulate_click(bar.center(), Modifiers::none());
    draw_visual(cx);
    assert!(cx.debug_bounds("lab-status-details").is_none());
}

#[gpui::test]
async fn genome_lab_empty_state_opens_templates_and_reveals_new_tabs(cx: &mut TestAppContext) {
    let (view, main) = cx.add_window_view(|window, cx| {
        let mut rt = DesktopRuntime::new_for_test(window, cx, SimBridge::spawn_demo(4));
        rt.poll_requested = false;
        rt.ui.open_overlay(Overlay::GenomeLab);
        rt.ui.visual.set_scale_percent(150);
        rt
    });
    main.simulate_resize(size(px(1024.0), px(576.0)));
    draw_visual(main);
    let templates = debug_rect(main, "lab-start-templates");
    main.simulate_click(templates.center(), Modifiers::none());
    draw_visual(main);
    let item = debug_rect(main, "lab-file-item-0");
    main.simulate_click(item.center(), Modifiers::none());
    draw_visual(main);
    assert!(main.debug_bounds("lab-file-menu").is_none());
    assert!(main.debug_bounds("lab-editor-viewport-frame").is_some());
    let initial = view.read_with(main, |rt, _| rt.genome_lab.tab_count());
    for index in 1..=5 {
        main.simulate_keystrokes("ctrl-n");
        draw_visual(main);
        assert_eq!(
            view.read_with(main, |rt, _| rt.genome_lab.tab_count()),
            initial + index
        );
    }
    let slots = debug_rect(main, "lab-document-tabs");
    let current = debug_rect(main, "lab-active-document");
    assert!(
        left(&current) >= left(&slots) - 1.0 && right(&current) <= right(&slots) + 1.0,
        "active tab {current:?} outside {slots:?}"
    );
}

#[gpui::test]
async fn file_menu_and_single_status_bar_work_from_focused_editor_on_both_surfaces(
    cx: &mut TestAppContext,
) {
    let (view, main) = cx.add_window_view(|window, cx| {
        let mut rt = DesktopRuntime::new_for_test(window, cx, SimBridge::spawn_demo(4));
        rt.poll_requested = false;
        rt
    });
    load_valid_draft_visual(&view, main);
    exercise_lab_chrome(&view, main);
    view.update(main, |rt, cx| rt.open_detached_genome_editor(cx));
    main.run_until_parked();
    main.cx.run_until_parked();
    let editor = main
        .cx
        .windows()
        .into_iter()
        .find(|window| window.downcast::<GenomeEditorWindow>().is_some())
        .unwrap();
    let mut detached = VisualTestContext::from_window(editor, &main.cx.clone());
    exercise_lab_chrome(&view, &mut detached);
}

#[gpui::test]
async fn detached_workspace_shared_three_pane_fills_height_and_collapses_narrow(
    cx: &mut TestAppContext,
) {
    let (view, window_cx) = cx.add_window_view(|window, cx| {
        let mut runtime = DesktopRuntime::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        runtime
    });
    load_valid_draft_visual(&view, window_cx);
    view.update(window_cx, |view, cx| {
        view.open_detached_genome_editor(cx);
    });
    window_cx.run_until_parked();
    window_cx.cx.run_until_parked();
    assert_eq!(window_cx.cx.windows().len(), 2);
    let editor = window_cx
        .cx
        .windows()
        .into_iter()
        .find(|handle| handle.downcast::<GenomeEditorWindow>().is_some())
        .expect("detached editor window");
    let app_cx = window_cx.cx.clone();
    let mut editor_cx = VisualTestContext::from_window(editor, &app_cx);

    editor_cx.simulate_resize(size(px(1280.0), px(900.0)));
    editor_cx.run_until_parked();
    draw_visual(&mut editor_cx);
    let (_, _center, _inspector, viewport_short) = assert_same_three_pane(&mut editor_cx);
    let window_root = debug_rect(&mut editor_cx, "genome-editor-window-root");
    let workspace_root = debug_rect(&mut editor_cx, "lab-workspace-root");
    let window_height = editor_cx.update(|window, _| window.viewport_size().height.as_f32());
    assert!((window_root.size.height.as_f32() - window_height).abs() <= 1.0);
    assert!(bottom(&workspace_root) <= bottom(&window_root) + 0.5);

    editor_cx.simulate_resize(size(px(1280.0), px(1040.0)));
    editor_cx.run_until_parked();
    draw_visual(&mut editor_cx);
    let (_, _center_tall, _inspector_tall, viewport_tall) = assert_same_three_pane(&mut editor_cx);
    assert!(
        viewport_tall.size.height.as_f32() > viewport_short.size.height.as_f32() + 40.0,
        "detached editor did not fill extra height: short={} tall={}",
        viewport_short.size.height.as_f32(),
        viewport_tall.size.height.as_f32()
    );

    editor_cx.simulate_resize(size(px(900.0), px(700.0)));
    editor_cx.run_until_parked();
    draw_visual(&mut editor_cx);
    assert_narrow_collapsed(&mut editor_cx);
    let toggle = debug_rect(&mut editor_cx, "lab-workspace-toggle-inspector");
    editor_cx.simulate_click(toggle.center(), Modifiers::none());
    draw_visual(&mut editor_cx);
    assert_drawer_within_root(&mut editor_cx, "lab-workspace-inspector-drawer");
    let window_root = debug_rect(&mut editor_cx, "genome-editor-window-root");
    let drawer = debug_rect(&mut editor_cx, "lab-workspace-inspector-drawer");
    assert!(right(&drawer) <= right(&window_root) + 0.5);
}

#[gpui::test]
async fn nav_genes_outline_and_opcode_palette_render_filter_and_insert(cx: &mut TestAppContext) {
    let source = "GENE Alpha PRIORITY 5 COST 0.25\n    HALT\nEND\nGENE Beta PRIORITY 1 COST 0.5\n    HALT\nEND\n";
    let (view, window_cx) = cx.add_window_view(|window, cx| {
        let mut runtime = DesktopRuntime::new_for_test(window, cx, SimBridge::spawn_demo(4));
        runtime.poll_requested = false;
        runtime
    });
    view.update(window_cx, |view, cx| {
        view.genome_lab
            .load_assembly_source(source, true)
            .expect("test source loads");
        view.ui.open_overlay(Overlay::GenomeLab);
        view.sync_lab_editor(cx);
        cx.notify();
    });
    window_cx.run_until_parked();
    window_cx.simulate_resize(size(px(1400.0), px(1000.0)));
    window_cx.run_until_parked();
    draw_visual(window_cx);

    let nav = debug_rect(window_cx, "lab-workspace-nav");
    let genes = debug_rect(window_cx, "lab-genes-section");
    let opcodes = debug_rect(window_cx, "lab-opcodes-section");
    assert!(left(&genes) >= left(&nav) - 0.5);
    assert!(right(&genes) <= right(&nav) + 0.5);
    assert!(left(&opcodes) >= left(&nav) - 0.5);
    assert!(right(&opcodes) <= right(&nav) + 0.5);
    let alpha = debug_rect(window_cx, "lab-gene-row-0");
    let beta = debug_rect(window_cx, "lab-gene-row-1");
    assert!(height(&alpha) >= 23.5);
    assert!(height(&beta) >= 23.5);

    // Clicking a gene row navigates the editor to that GENE line.
    window_cx.simulate_click(beta.center(), Modifiers::none());
    draw_visual(window_cx);
    let selection = view.update(window_cx, |view, cx| {
        view.lab_editor
            .viewport
            .read_with(cx, |vp, _| vp.model().selection().head())
    });
    assert_eq!(selection, source.find("GENE Beta").unwrap());

    // Filter the ISA palette and activate an opcode row with the pointer.
    view.update(window_cx, |view, cx| {
        view.lab_editor.opcode_palette.set_query("halt");
        cx.notify();
    });
    let insert_at = source.rfind("    HALT").unwrap();
    view.update(window_cx, |view, cx| {
        view.set_lab_selection(
            vitagene_genome_editor::Selection::caret(insert_at),
            None,
            cx,
        );
    });
    draw_visual(window_cx);
    assert!(window_cx.debug_bounds("lab-opcode-row-ADD").is_none());
    let halt_row = debug_rect(window_cx, "lab-opcode-row-HALT");
    window_cx.simulate_click(halt_row.center(), Modifiers::none());
    draw_visual(window_cx);
    let expected = format!("{}HALT{}", &source[..insert_at], &source[insert_at..]);
    view.update(window_cx, |view, cx| {
        assert_eq!(view.genome_lab.edit_buffer(), expected);
        let head = view
            .lab_editor
            .viewport
            .read_with(cx, |vp, _| vp.model().selection().head());
        assert_eq!(head, insert_at + "HALT".len());
    });

    // Narrow layout keeps the same navigation sections in the nav drawer.
    window_cx.simulate_resize(size(px(900.0), px(820.0)));
    window_cx.run_until_parked();
    draw_visual(window_cx);
    assert_narrow_collapsed(window_cx);
    let toggle = debug_rect(window_cx, "lab-workspace-toggle-nav");
    window_cx.simulate_click(toggle.center(), Modifiers::none());
    draw_visual(window_cx);
    assert_drawer_within_root(window_cx, "lab-workspace-nav-drawer");
    assert!(window_cx.debug_bounds("lab-genes-section").is_some());
    assert!(window_cx.debug_bounds("lab-opcodes-section").is_some());
}

#[test]
fn workspace_layout_is_shared_and_adaptive() {
    let metrics = UiMetrics::from_percent(100);
    let wide = LabWorkspaceLayout::for_width(1200.0, metrics);
    assert!(!wide.narrow);
    assert_eq!(wide.nav_width_px, Some(LAB_WORKSPACE_NAV_WIDTH_PX));
    assert_eq!(
        wide.inspector_width_px,
        Some(LAB_WORKSPACE_INSPECTOR_WIDTH_PX)
    );
    assert_eq!(
        wide.status_slot_height_px,
        LAB_WORKSPACE_STATUS_SLOT_HEIGHT_PX
    );
    assert_eq!(
        wide.center_min_width_px,
        1200.0 - LAB_WORKSPACE_NAV_WIDTH_PX - LAB_WORKSPACE_INSPECTOR_WIDTH_PX
    );
    let narrow = LabWorkspaceLayout::for_width(999.0, metrics);
    assert!(narrow.narrow);
    assert_eq!(narrow.nav_width_px, None);
    assert_eq!(narrow.inspector_width_px, None);
    assert_eq!(narrow.center_min_width_px, 999.0);
    let scaled = UiMetrics::from_percent(200);
    assert!(LabWorkspaceLayout::for_width(1500.0, scaled).narrow);
    let wide_scaled = LabWorkspaceLayout::for_width(2100.0, scaled);
    assert!(!wide_scaled.narrow);
    assert_eq!(wide_scaled.nav_width_px, Some(480.0));
    assert_eq!(wide_scaled.inspector_width_px, Some(620.0));
    assert_eq!(wide_scaled.status_slot_height_px, 48.0);
}

#[test]
fn pop_out_hides_overlay_and_enforces_single_instance() {
    let (mut app, mut window) = open_main();
    load_valid_draft(&mut window);
    let status_before = window.update(|view, _, _| view.bridge.status());
    window.update(|view, _, cx| {
        view.open_detached_genome_editor(cx);
    });
    window.draw();

    assert_eq!(app.windows().len(), 2);
    assert_eq!(main_handles(&app), 1);
    let editor = editor_handle(&app).expect("detached editor window exists");
    window.update(|view, _, _| {
        assert_eq!(view.ui.overlay, Overlay::None);
        assert!(view.ui.genome_editor_detached);
        assert!(view.detached_genome_editor_active());
        assert_eq!(view.bridge.status().state, status_before.state);
        assert!(view.genome_lab.draft().is_some());
    });

    // A second detach focuses the existing window, never opens another one.
    window.update(|view, _, cx| {
        view.open_detached_genome_editor(cx);
    });
    window.draw();
    assert_eq!(app.windows().len(), 2);
    assert_eq!(editor_handle(&app), Some(editor));

    drop(window);
    app.update(|cx| cx.shutdown());
}

#[gpui::test]
fn visible_window_pumps_once_across_minimize_and_restore(cx: &mut TestAppContext) {
    use gpui::WindowVisibility::{Hidden, Visible};

    let (runtime, main) = cx.add_window_view(|window, cx| {
        DesktopRuntime::new_for_test(window, cx, SimBridge::spawn_demo(4))
    });
    runtime.update(main, |rt, cx| rt.open_detached_genome_editor(cx));
    main.cx.run_until_parked();
    let handle = runtime.read_with(main, |rt, _| rt.detached.genome_editor.handle.unwrap());
    let mut editor = VisualTestContext::from_window(handle, &main.cx);
    let deliver = |window: &mut VisualTestContext| {
        window.update(|window, cx| window.simulate_next_frame(cx));
    };
    let request = |window: &mut VisualTestContext| {
        runtime.update(window, |rt, cx| {
            rt.poll_requested = true;
            cx.notify();
        });
        draw_visual(window);
    };
    let frames = |cx: &VisualTestContext| runtime.read_with(cx, |rt, _| rt.stats.frames);
    let before = frames(main);

    // The editor must not take the viewport's poll, even when both are visible.
    request(main);
    draw_visual(&mut editor);
    deliver(&mut editor);
    assert_eq!(frames(main), before);
    editor.simulate_visibility_change(Hidden);
    deliver(main);
    assert_eq!(frames(main), before + 1);

    // Both windows have stopped presenting. A late callback is harmless,
    // and the first window to return takes the outstanding one-shot poll.
    request(main);
    main.simulate_visibility_change(Hidden);
    deliver(main);
    draw_visual(&mut editor);
    deliver(&mut editor);
    assert_eq!(frames(main), before + 1);
    editor.simulate_visibility_change(Visible);
    draw_visual(&mut editor);
    deliver(&mut editor);
    assert_eq!(frames(main), before + 2);

    // Return ownership before the editor's queued callback fires.
    request(&mut editor);
    main.simulate_visibility_change(Visible);
    draw_visual(main);
    deliver(&mut editor);
    assert_eq!(frames(main), before + 2);
    deliver(main);
    assert_eq!(frames(main), before + 3);
}

#[gpui::test]
fn detaching_again_does_not_inherit_a_closed_editors_callback(cx: &mut TestAppContext) {
    use gpui::WindowVisibility::Hidden;

    let (runtime, main) = cx.add_window_view(|window, cx| {
        DesktopRuntime::new_for_test(window, cx, SimBridge::spawn_demo(4))
    });
    main.simulate_visibility_change(Hidden);
    let detach = |main: &mut VisualTestContext| {
        runtime.update(main, |rt, cx| {
            rt.poll_requested = true;
            rt.open_detached_genome_editor(cx);
        });
        main.cx.run_until_parked();
        let handle = runtime.read_with(main, |rt, _| rt.detached.genome_editor.handle.unwrap());
        let mut editor = VisualTestContext::from_window(handle, &main.cx);
        draw_visual(&mut editor);
        assert_eq!(
            runtime.read_with(main, |rt, _| rt.pending_editor_frame),
            Some(handle.window_id())
        );
        editor
    };
    let first = detach(main);
    runtime.update(main, |rt, cx| rt.reattach_genome_editor(cx));
    main.cx.run_until_parked();
    drop(first);
    let mut second = detach(main);
    let before = runtime.read_with(main, |rt, _| rt.stats.frames);
    second.update(|window, cx| window.simulate_next_frame(cx));
    assert_eq!(runtime.read_with(main, |rt, _| rt.stats.frames), before + 1);
}

#[test]
fn detached_bounds_options_follow_adr_and_clamp_to_display() {
    let (mut app, mut window) = open_main();
    let options_before = window.update(|view, _, cx| {
        view.ui.genome_editor_bounds = Some(GenomeEditorBounds {
            x: 50_000.0,
            y: 50_000.0,
            width: 1400.0,
            height: 800.0,
            state: GenomeEditorWindowState::Windowed,
        });
        view.genome_editor_window_options(cx)
    });
    let display = app
        .read(|cx| cx.primary_display())
        .expect("test display")
        .visible_bounds();
    assert_eq!(
        options_before
            .titlebar
            .as_ref()
            .and_then(|titlebar| titlebar.title.as_deref()),
        Some(GENOME_EDITOR_WINDOW_TITLE)
    );
    assert_eq!(options_before.app_id.as_deref(), Some("vitagene"));
    assert!(options_before.is_resizable);
    assert!(options_before.focus);
    assert!(options_before.show);
    assert_eq!(
        options_before.window_min_size,
        Some(size(
            px(ui_session::GENOME_EDITOR_MIN_WIDTH_PX),
            px(ui_session::GENOME_EDITOR_MIN_HEIGHT_PX)
        ))
    );
    let bounds = options_before.window_bounds.expect("bounds").get_bounds();
    assert!(bounds.origin.x >= display.origin.x);
    assert!(bounds.origin.y >= display.origin.y);
    assert!(bounds.origin.x + bounds.size.width <= display.origin.x + display.size.width + px(0.1));
    assert!(
        bounds.origin.y + bounds.size.height <= display.origin.y + display.size.height + px(0.1)
    );

    // Resizing the detached window updates the in-memory bounds snapshot.
    load_valid_draft(&mut window);
    window.update(|view, _, cx| view.open_detached_genome_editor(cx));
    window.draw();
    let editor = editor_handle(&app).expect("editor window");
    app.update(|cx| {
        editor
            .update(cx, |_, window, _| {
                window.resize(size(px(1024.0), px(700.0)));
            })
            .unwrap();
        cx.refresh_windows();
    });
    app.advance_clock(std::time::Duration::from_millis(16));
    draw_any_window(&mut app, editor);
    window.update(|view, _, _| {
        let snapshot = view
            .ui
            .genome_editor_bounds
            .expect("bounds snapshot updated by observe_window_bounds");
        assert!(snapshot.width >= ui_session::GENOME_EDITOR_MIN_WIDTH_PX);
        assert!(snapshot.height >= ui_session::GENOME_EDITOR_MIN_HEIGHT_PX);
    });
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn reattach_restores_overlay_with_tab_cursor_and_scroll() {
    let (mut app, mut window) = open_main();
    load_valid_draft(&mut window);
    window.update(|view, _, cx| {
        view.genome_lab.set_cursor(5);
        view.genome_lab_scroll_offset = 42.0;
        view.genome_lab_selection = Some((1, 5));
        view.genome_lab.set_tab(GenomeLabTab::Compare);
        view.ui.genome_editor_tab = GenomeLabTab::Compare;
        view.open_detached_genome_editor(cx);
    });
    window.draw();
    assert_eq!(app.windows().len(), 2);
    let editor = editor_handle(&app).expect("editor window");
    let handle = editor.downcast::<GenomeEditorWindow>().unwrap();
    app.update(|cx| {
        handle
            .update(cx, |editor, _window, cx| {
                assert_eq!(editor.view_state().tab, GenomeLabTab::Compare);
                assert_eq!(editor.view_state().cursor, 5);
                assert_eq!(editor.view_state().scroll_offset, 42.0);
                assert_eq!(editor.view_state().selection, Some((1, 5)));
                // Switch tab inside the detached window.
                editor.select_tab(GenomeLabTab::Sandbox, cx);
            })
            .ok();
    });
    draw_any_window(&mut app, editor);
    window.draw();
    window.update(|view, _, cx| {
        view.reattach_genome_editor(cx);
    });
    window.draw();

    assert_eq!(app.windows().len(), 1);
    assert_eq!(main_handles(&app), 1);
    assert!(editor_handle(&app).is_none());
    window.update(|view, _, _| {
        assert_eq!(view.ui.overlay, Overlay::GenomeLab);
        assert!(!view.ui.genome_editor_detached);
        assert_eq!(view.genome_lab.tab(), GenomeLabTab::Sandbox);
        assert_eq!(view.genome_lab.cursor(), 5);
        assert_eq!(view.genome_lab_scroll_offset, 42.0);
        assert_eq!(view.genome_lab_selection, Some((1, 5)));
        assert!(view.genome_lab.draft().is_some());
    });

    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn live_sync_between_windows_and_local_ops_stay_bridge_safe() {
    let (mut app, mut window) = open_main();
    load_valid_draft(&mut window);
    window.update(|view, _, cx| {
        view.open_detached_genome_editor(cx);
    });
    window.draw();
    assert_eq!(app.windows().len(), 2);
    let editor = editor_handle(&app).expect("editor window");
    let handle = editor.downcast::<GenomeEditorWindow>().unwrap();
    let status_before = window.update(|view, _, _| view.bridge.status());
    let revision_before = window.update(|view, _, _| view.genome_lab.revision().unwrap().raw());

    // Type and commit from the detached window; main window observes the same
    // shared draft/revision/validation state.
    app.update(|cx| {
        handle
            .update(cx, |editor, window, cx| {
                let type_x = key_event("x", Modifiers::none(), Some("x"));
                editor.handle_key(&type_x, window, cx);
            })
            .unwrap();
    });
    window.update(|view, _, cx| {
        assert!(view.genome_lab.is_dirty());
        assert_eq!(view.genome_lab.revision().unwrap().raw(), revision_before);
        cx.notify();
    });
    app.update(|cx| {
        handle
            .update(cx, |editor, window, cx| {
                let save = key_event(
                    "s",
                    Modifiers {
                        control: true,
                        ..Modifiers::none()
                    },
                    None,
                );
                editor.handle_key(&save, window, cx);
            })
            .unwrap();
    });
    draw_any_window(&mut app, editor);
    window.draw();
    window.update(|view, _, _| {
        assert_eq!(
            view.genome_lab.revision().unwrap().raw(),
            revision_before + 1
        );
        assert!(!view.genome_lab.is_dirty());
        // Restore valid canonical source and commit a valid revision; local
        // validate/compare/sandbox operations do not touch the bridge.
        view.genome_lab.set_edit_buffer(VALID_ASM);
        let rev = view.genome_lab.revision().unwrap();
        view.genome_lab.commit_buffer(rev).unwrap();
        let validation = view.genome_lab.validate().unwrap();
        assert!(validation.is_valid());
        assert!(view.genome_lab.compare_current_to_base().is_ok());
        let _ = view.genome_lab.sandbox_step();
        let status_after = view.bridge.status();
        assert_eq!(status_after.state, status_before.state);
        assert_eq!(status_after.tick, status_before.tick);
        assert_eq!(status_after.revision, status_before.revision);
    });

    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn ui_session_roundtrip_detached_tab_bounds_and_startup_restore() {
    let path = temp_session_path("session");
    let mut session = UiSession::new(Language::Ru);
    session.genome_editor_detached = true;
    session.genome_editor_tab = GenomeLabTab::Sandbox;
    session.genome_editor_bounds = Some(GenomeEditorBounds {
        x: 40.0,
        y: 30.0,
        width: 1100.0,
        height: 720.0,
        state: GenomeEditorWindowState::Maximized,
    });
    session.save_to_path(&path).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("genome_editor_detached=true\n"));
    assert!(text.contains("genome_editor_tab=sandbox\n"));
    assert!(text.contains("genome_editor_bounds=40.0,30.0,1100.0,720.0\n"));
    assert!(text.contains("genome_editor_bounds_state=maximized\n"));
    let loaded = load_session_file(&path).unwrap();
    assert!(loaded.genome_editor_detached);
    assert_eq!(loaded.genome_editor_tab, GenomeLabTab::Sandbox);
    assert_eq!(loaded.genome_editor_bounds, session.genome_editor_bounds);

    // Unknown keys stay ignored and malformed bounds are rejected tolerantly.
    let mut tolerant = UiSession::new(Language::En);
    let ignored = tolerant
        .restore_local_tolerant(
            "version=1\nunknown_future=1\ngenome_editor_detached=yes\ngenome_editor_tab=bogus\ngenome_editor_bounds=NaN,1,2,3\n",
        )
        .unwrap();
    assert!(ignored >= 3);
    assert!(!tolerant.genome_editor_detached);
    assert_eq!(tolerant.genome_editor_tab, GenomeLabTab::Editor);
    assert!(tolerant.genome_editor_bounds.is_none());

    // Clamping keeps restored bounds inside the display rectangle.
    let clamped = GenomeEditorBounds {
        x: 50_000.0,
        y: -50_000.0,
        width: 1400.0,
        height: 800.0,
        state: GenomeEditorWindowState::Windowed,
    }
    .clamped_to(0.0, 0.0, 1920.0, 1080.0);
    assert_eq!(clamped.x, 520.0);
    assert_eq!(clamped.y, 0.0);
    assert_eq!(clamped.width, 1400.0);
    assert_eq!(clamped.height, 800.0);

    // Startup restoration opens the detached window with the saved tab and an
    // honest empty draft (drafts are not persisted in UiSession).
    let restore_path = temp_session_path("restore");
    let mut startup = UiSession::new(Language::En);
    startup.genome_editor_detached = true;
    startup.genome_editor_tab = GenomeLabTab::Sandbox;
    startup.genome_editor_bounds = Some(GenomeEditorBounds {
        x: 100.0,
        y: 80.0,
        width: 1000.0,
        height: 700.0,
        state: GenomeEditorWindowState::Windowed,
    });
    startup.save_to_path(&restore_path).unwrap();
    let (mut app, mut window) = open_main_with_session_path(restore_path);
    assert_eq!(app.windows().len(), 2);
    let editor = editor_handle(&app).expect("restored detached window");
    let handle = editor.downcast::<GenomeEditorWindow>().unwrap();
    app.update(|cx| {
        handle
            .read_with(cx, |editor, _| {
                assert_eq!(editor.view_state().tab, GenomeLabTab::Sandbox);
                assert_eq!(editor.view_state().cursor, 0);
                assert_eq!(editor.view_state().scroll_offset, 0.0);
            })
            .unwrap();
    });
    window.update(|view, _, _| {
        assert!(view.ui.genome_editor_detached);
        assert_eq!(view.bridge.status().state, SimState::Paused);
        assert_eq!(view.ui.genome_editor_tab, GenomeLabTab::Sandbox);
        assert_eq!(view.genome_lab.draft(), None);
    });
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn main_close_with_detached_editor_keeps_runtime_alive_and_reopens() {
    let (mut app, mut window) = open_main();
    load_valid_draft(&mut window);
    window.update(|view, _, cx| {
        view.poll_requested = true;
        view.open_detached_genome_editor(cx);
    });
    window.draw();
    assert_eq!(app.windows().len(), 2);
    let editor = editor_handle(&app).expect("editor window");
    let main: gpui::AnyWindowHandle = window.handle().into();
    window.update(|rt, _, _| assert_eq!(rt.pending_main_frame, Some(main.window_id())));
    app.update(|cx| {
        main.update(cx, |_, window, _| window.remove_window())
            .unwrap();
    });
    assert_eq!(app.windows().len(), 1);
    assert_eq!(main_handles(&app), 0);

    // Runtime/bridge/draft stay alive and the editor pumps directly.
    let runtime = app.read_global::<DesktopRuntimeGlobal, _>(|global, _| global.0.clone());
    app.update(|cx| {
        assert!(!runtime.read(cx).bridge.status().worker_stopped);
        assert!(runtime.read(cx).genome_lab.draft().is_some());
        assert!(!runtime.read(cx).main_window_open);
        runtime.update(cx, |rt, cx| {
            rt.open_main_window(cx);
            rt.open_main_window(cx);
        });
    });
    assert_eq!(app.windows().len(), 2);
    assert_eq!(main_handles(&app), 1);
    let new_main = app
        .windows()
        .into_iter()
        .find(|handle| handle.downcast::<DesktopRuntime>().is_some())
        .expect("reopened main window");
    draw_any_window(&mut app, editor);
    draw_any_window(&mut app, new_main);
    app.update(|cx| {
        let before = runtime.read(cx).stats.frames;
        new_main
            .update(cx, |_, window, cx| window.simulate_next_frame(cx))
            .unwrap();
        assert_eq!(runtime.read(cx).stats.frames, before + 1);
        assert!(!runtime.read(cx).bridge.status().worker_stopped);
        assert!(runtime.read(cx).main_window_open);
        assert!(runtime.read(cx).genome_lab.draft().is_some());
        assert_eq!(runtime.read(cx).ui.overlay, Overlay::None);
    });

    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn close_prompt_dirty_clean_and_inflight_apply() {
    let (mut app, mut window) = open_main();
    load_valid_draft(&mut window);
    let main_id = window.handle().window_id();

    // Dirty draft blocks a native close and shows an in-window prompt.
    window.update(|view, _, cx| {
        view.genome_lab.set_edit_buffer("unsaved edit");
        assert!(view.genome_lab_has_unsaved_changes());
        assert!(!view.main_window_should_close(main_id, cx));
        assert_eq!(
            view.pending_close_prompt,
            Some(ClosePromptKind::UnsavedDraft)
        );
        // Busy apply also blocks with an explicit prompt kind.
        view.genome_lab_apply_pending = Some(PendingLabApply {
            request_id: 7,
            operation: LabApplyOperation::Propose,
        });
        assert!(!view.main_window_should_close(main_id, cx));
        assert_eq!(
            view.pending_close_prompt,
            Some(ClosePromptKind::ApplyInFlight)
        );
        view.genome_lab_apply_pending = None;
        view.pending_close_prompt = None;
        // Discard path sets allow_close, after which close is accepted.
        view.close_allow = true;
        assert!(view.main_window_should_close(main_id, cx));
        view.close_allow = false;
    });
    window.draw();

    // Clean window closes without a prompt.
    window.update(|view, _, _| {
        view.genome_lab
            .set_edit_buffer(view.genome_lab.committed_source().to_owned());
    });
    window.update(|_, window, _| window.remove_window());
    assert!(app.windows().is_empty());
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn editor_close_reattaches_when_main_open_and_prompts_when_last_window() {
    let (mut app, mut window) = open_main();
    load_valid_draft(&mut window);
    window.update(|view, _, cx| view.open_detached_genome_editor(cx));
    window.draw();
    let editor_window = editor_handle(&app).expect("editor window");
    let editor = editor_window.downcast::<GenomeEditorWindow>().unwrap();

    // Closing the editor while the main window is open is a reattach.
    app.update(|cx| {
        let should_close = editor
            .update(cx, |editor, _window, cx| editor.handle_should_close(cx))
            .unwrap();
        assert!(should_close);
    });
    window.update(|view, _, _| {
        assert!(!view.ui.genome_editor_detached);
        assert_eq!(view.ui.overlay, Overlay::GenomeLab);
    });
    app.update(|cx| {
        editor_window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    });
    assert_eq!(app.windows().len(), 1);

    // Detach again, close main, then a dirty editor as the last window blocks.
    window.update(|view, _, cx| view.open_detached_genome_editor(cx));
    window.draw();
    let editor_window = editor_handle(&app).expect("editor window again");
    let editor = editor_window.downcast::<GenomeEditorWindow>().unwrap();
    let main: gpui::AnyWindowHandle = window.handle().into();
    window.update(|view, _, _| {
        view.genome_lab.set_edit_buffer("unsaved edit");
    });
    app.update(|cx| {
        main.update(cx, |_, window, _| window.remove_window())
            .unwrap();
    });
    assert_eq!(app.windows().len(), 1);
    app.update(|cx| {
        let should_close = editor
            .update(cx, |editor, _window, cx| editor.handle_should_close(cx))
            .unwrap();
        assert!(!should_close);
        let prompt = editor
            .read_with(cx, |editor, _| editor.pending_close_prompt())
            .unwrap();
        assert_eq!(prompt, Some(ClosePromptKind::UnsavedDraft));
        let runtime = editor.read_with(cx, |editor, _| editor.runtime()).unwrap();
        // In-flight apply blocks the last window with a busy prompt.
        runtime.update(cx, |rt, _| {
            rt.genome_lab_apply_pending = Some(PendingLabApply {
                request_id: 9,
                operation: LabApplyOperation::Execute,
            });
        });
        let should_close_busy = editor
            .update(cx, |editor, _window, cx| editor.handle_should_close(cx))
            .unwrap();
        assert!(!should_close_busy);
        let prompt = editor
            .read_with(cx, |editor, _| editor.pending_close_prompt())
            .unwrap();
        assert_eq!(prompt, Some(ClosePromptKind::ApplyInFlight));
        runtime.update(cx, |rt, _| {
            rt.genome_lab_apply_pending = None;
            rt.genome_lab
                .set_edit_buffer(rt.genome_lab.committed_source().to_owned());
        });
        let should_close_clean = editor
            .update(cx, |editor, _window, cx| editor.handle_should_close(cx))
            .unwrap();
        assert!(should_close_clean);
    });

    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn native_should_close_handler_prompts_for_dirty_and_allows_clean() {
    use gpui::TestAppContext;
    let mut app_cx = TestAppContext::single();
    let (view, cx) = app_cx.add_window_view(|window, cx| {
        DesktopRuntime::new_for_test(window, cx, SimBridge::spawn_demo(4))
    });
    view.update(cx, |view, _cx| {
        view.poll_requested = false;
    });
    assert!(cx.simulate_close());

    view.update(cx, |view, cx| {
        view.genome_lab.set_edit_buffer("unsaved edit");
        cx.notify();
    });
    assert!(!cx.simulate_close());
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.pending_close_prompt,
            Some(ClosePromptKind::UnsavedDraft)
        );
    });
    view.update(cx, |view, _cx| {
        view.close_allow = true;
    });
    assert!(cx.simulate_close());
}

#[test]
fn editor_reattach_with_closed_main_reopens_main_and_closes_editor() {
    let (mut app, mut window) = open_main();
    load_valid_draft(&mut window);
    window.update(|view, _, cx| view.open_detached_genome_editor(cx));
    window.draw();
    let editor_window = editor_handle(&app).expect("editor window");
    let editor = editor_window.downcast::<GenomeEditorWindow>().unwrap();
    let main: gpui::AnyWindowHandle = window.handle().into();
    app.update(|cx| {
        main.update(cx, |_, window, _| window.remove_window())
            .unwrap();
    });
    assert_eq!(app.windows().len(), 1);
    app.update(|cx| {
        editor
            .update(cx, |editor, window, cx| editor.on_reattach(window, cx))
            .unwrap();
    });
    assert_eq!(app.windows().len(), 1);
    assert_eq!(main_handles(&app), 1);
    assert!(editor_handle(&app).is_none());
    let reopened = app
        .windows()
        .into_iter()
        .find(|handle| handle.downcast::<DesktopRuntime>().is_some())
        .expect("main window reopened");
    draw_any_window(&mut app, reopened);
    let runtime = app.read_global::<DesktopRuntimeGlobal, _>(|global, _| global.0.clone());
    app.update(|cx| {
        assert_eq!(runtime.read(cx).ui.overlay, Overlay::GenomeLab);
        assert!(!runtime.read(cx).ui.genome_editor_detached);
        assert!(runtime.read(cx).genome_lab.draft().is_some());
        assert!(runtime.read(cx).main_window_open);
    });
    drop(window);
    app.update(|cx| cx.shutdown());
}
