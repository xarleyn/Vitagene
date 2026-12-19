//! Detached Genome Editor window tests (VIT-134): pop-out, single instance,
//! live shared runtime sync, reattach state preservation, UiSession persistence
//! and close prompt/lifecycle behavior via GPUI test-support.

use super::*;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Keystroke, Modifiers, TestApp, TestAppWindow};

use crate::genome_lab::GenomeLabTab;
use crate::runtime_windows::GENOME_EDITOR_WINDOW_TITLE;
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
    window.update(|view, _, cx| view.open_detached_genome_editor(cx));
    window.draw();
    assert_eq!(app.windows().len(), 2);
    let editor = editor_handle(&app).expect("editor window");
    let main: gpui::AnyWindowHandle = window.handle().into();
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
