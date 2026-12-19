//! Desktop Genome Lab integration tests (VIT-136): editor viewport input and
//! draft sync, live diagnostics/Problems/quick fixes, Find/Replace/go-to-line/
//! outline/power tools, formatter guards, palette entries and overlay <->
//! detached window synchronization.

use super::*;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{EntityInputHandler, TestApp, TestAppWindow};
use vitagene_genome_editor::Selection;
use vitagene_genome_editor::navigation::goto;
use vitagene_ui_editor::{POWER_TOOLS_COMMANDS, command_by_id};

use crate::command_palette::{
    PaletteAction, PaletteContext, build_palette_entries, editor_command_action,
};
use crate::i18n::{Language, tr};
use vitagene_protocol::sim::{GenomeRefV1, SimState};

const VALID_ASM: &str = "GENE Main\n    SENSE NUTRIENTS -> R0\n    THRUST R0\n    HALT\nEND\n";
const BRACKET_ASM: &str = "GENE Main\n    LOAD R0, [R1]\n    HALT\n    HALT\nEND\n";
const TYPO_ASM: &str = "GENE Main\n    HALX\nEND\n";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "vitagene_editor_integration_{label}_{}_{}",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn genome_ref(asm: &str) -> (GenomeRefV1, Vec<u8>) {
    let assembled = vitagene_genome_lab::assemble(asm).expect("test assembly");
    (
        GenomeRefV1::new(
            assembled.isa_version,
            vitagene_protocol::Digest::from_bytes(assembled.digest),
        ),
        assembled.bytes,
    )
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

fn load_draft(window: &mut TestAppWindow<DesktopRuntime>, asm: &str) {
    let (reference, bytes) = genome_ref(asm);
    window.update(|view, _, cx| {
        view.genome_lab
            .load_genome(Some(reference), &bytes)
            .expect("draft loads")
            .expect("new draft");
        view.ui.open_overlay(Overlay::GenomeLab);
        view.sync_lab_editor(cx);
        cx.notify();
    });
    window.draw();
}

fn load_source(window: &mut TestAppWindow<DesktopRuntime>, source: &str) {
    window.update(|view, _, cx| {
        view.genome_lab
            .load_assembly_source(source, true)
            .expect("source loads as a draft");
        view.ui.open_overlay(Overlay::GenomeLab);
        view.sync_lab_editor(cx);
        cx.notify();
    });
    window.draw();
}

fn focus_lab_editor(window: &mut TestAppWindow<DesktopRuntime>) {
    let viewport = window.read(|view, _| view.lab_editor.viewport.clone());
    window.update(|_, window, cx| {
        viewport.update(cx, |vp, cx| vp.focus_self(window, cx));
    });
    window.draw();
}

fn set_editor_selection(window: &mut TestAppWindow<DesktopRuntime>, selection: Selection) {
    let viewport = window.read(|view, _| view.lab_editor.viewport.clone());
    window.update(|_, _, cx| {
        viewport.update(cx, |vp, cx| {
            vp.model_mut().set_selection(selection);
            cx.notify();
        });
    });
}

fn editor_source(window: &TestAppWindow<DesktopRuntime>) -> String {
    window.read(|view, app| {
        view.lab_editor
            .viewport
            .read_with(app, |vp, _| vp.model().source().to_string())
    })
}

fn editor_selection(window: &TestAppWindow<DesktopRuntime>) -> Selection {
    window.read(|view, app| {
        view.lab_editor
            .viewport
            .read_with(app, |vp, _| vp.model().selection())
    })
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
fn viewport_editing_syncs_draft_commits_on_save_and_guards_stale_validation() {
    let (mut app, mut window) = open_main();
    load_source(&mut window, VALID_ASM);
    focus_lab_editor(&mut window);

    let end = VALID_ASM.len();
    set_editor_selection(&mut window, Selection::caret(end));
    window.simulate_input("; note");
    window.draw();

    window.update(|view, _, cx| {
        let viewport_source = view
            .lab_editor
            .viewport
            .read_with(cx, |vp, _| vp.model().source().to_string());
        assert!(view.genome_lab.is_dirty());
        assert!(view.genome_lab.edit_buffer().contains("; note"));
        assert_eq!(view.genome_lab.revision().unwrap().raw(), 1);
        assert_eq!(view.genome_lab.editor_document().source(), viewport_source);
        assert_eq!(view.bridge.status().state, SimState::Paused);
    });

    // Ctrl+S from the focused viewport emits the host shortcut; save commits a
    // new draft revision (format-on-save may canonicalize whitespace).
    window.simulate_keystroke("ctrl-s");
    window.draw();
    window.update(|view, _, _| {
        assert_eq!(view.genome_lab.revision().unwrap().raw(), 2);
        assert!(!view.genome_lab.is_dirty());
        assert_eq!(view.bridge.status().state, SimState::Paused);
    });

    // Stale validation response is rejected without rolling back the buffer.
    let old_validation = window.update(|view, _, _| view.genome_lab.validate().unwrap());
    let before_stale = editor_source(&window);
    focus_lab_editor(&mut window);
    set_editor_selection(&mut window, Selection::caret(before_stale.len()));
    window.simulate_input("x");
    window.draw();
    let edited = editor_source(&window);
    assert_ne!(edited, before_stale);
    window.update(|view, _, _| {
        let result = view.genome_lab.accept_editor_validation(&old_validation);
        assert!(result.is_err());
        assert_eq!(view.genome_lab.edit_buffer(), edited);
        assert_eq!(view.genome_lab.editor_document().source(), edited);
    });

    // Undo/redo keep the draft mirror synchronized.
    focus_lab_editor(&mut window);
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(editor_source(&window), before_stale);
    window.update(|view, _, _| {
        assert_eq!(view.genome_lab.edit_buffer(), before_stale);
    });
    window.simulate_keystroke("ctrl-y");
    window.draw();
    assert_eq!(editor_source(&window), edited);

    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn viewport_ime_clipboard_and_main_shortcuts_stay_in_editor() {
    let (mut app, mut window) = open_main();
    load_source(&mut window, VALID_ASM);
    focus_lab_editor(&mut window);

    let end = VALID_ASM.len();
    set_editor_selection(&mut window, Selection::caret(end));
    let viewport = window.read(|view, _| view.lab_editor.viewport.clone());
    window.update(|_, window, cx| {
        viewport.update(cx, |vp, cx| {
            vp.replace_and_mark_text_in_range(None, "pre", None, window, cx);
            assert!(vp.model().document().buffer().is_composing());
            vp.replace_text_in_range(None, "日本", window, cx);
            assert!(!vp.model().document().buffer().is_composing());
        });
    });
    window.draw();
    assert_eq!(editor_source(&window), format!("{VALID_ASM}日本"));
    window.update(|view, _, _| {
        assert_eq!(view.genome_lab.edit_buffer(), format!("{VALID_ASM}日本"));
    });
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(editor_source(&window), VALID_ASM);

    // Clipboard copy/paste through GPUI clipboard.
    let halt_start = VALID_ASM.find("    HALT").unwrap();
    let halt_end = halt_start + "    HALT".len();
    set_editor_selection(&mut window, Selection::new(halt_start, halt_end));
    window.simulate_keystroke("ctrl-c");
    window.update(|_, _, cx| {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        assert_eq!(text, "    HALT");
    });
    set_editor_selection(&mut window, Selection::caret(VALID_ASM.len()));
    window.simulate_keystroke("ctrl-v");
    window.draw();
    assert_eq!(editor_source(&window), format!("{VALID_ASM}    HALT"));
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(editor_source(&window), VALID_ASM);

    // Data-level auto-pairs: `[` inserts `[]`, `]` skips over, Backspace
    // removes the empty pair.
    focus_lab_editor(&mut window);
    set_editor_selection(&mut window, Selection::caret(VALID_ASM.len()));
    window.simulate_input("[");
    window.draw();
    assert_eq!(editor_source(&window), format!("{VALID_ASM}[]"));
    assert_eq!(editor_selection(&window).head(), VALID_ASM.len() + 1);
    window.simulate_input("]");
    window.draw();
    assert_eq!(editor_source(&window), format!("{VALID_ASM}[]"));
    assert_eq!(editor_selection(&window).head(), VALID_ASM.len() + 2);
    set_editor_selection(&mut window, Selection::caret(VALID_ASM.len() + 1));
    window.simulate_keystroke("backspace");
    window.draw();
    assert_eq!(editor_source(&window), VALID_ASM);

    // Main window Space/F/Home/0/Esc shortcuts are not triggered while the
    // editor viewport is focused; typed characters reach the document.
    focus_lab_editor(&mut window);
    set_editor_selection(&mut window, Selection::caret(VALID_ASM.len()));
    window.simulate_input(" f0");
    window.draw();
    assert_eq!(editor_source(&window), format!("{VALID_ASM} f0"));
    window.update(|view, _, _| {
        assert_eq!(view.bridge.status().state, SimState::Paused);
    });
    window.simulate_keystroke("home");
    window.draw();
    let line_start = editor_source(&window)
        .rfind('\n')
        .map(|index| index + 1)
        .unwrap_or(0);
    assert_eq!(editor_selection(&window).head(), line_start);
    window.simulate_keystroke("escape");
    window.draw();
    window.update(|view, _, _| {
        assert_eq!(view.ui.overlay, Overlay::GenomeLab);
        assert_eq!(view.bridge.status().state, SimState::Paused);
    });

    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn live_diagnostics_problems_and_quick_fix_apply_undo() {
    let (mut app, mut window) = open_main();
    load_source(&mut window, TYPO_ASM);
    window.update(|view, _, cx| {
        view.sync_lab_editor(cx);
        cx.notify();
    });
    window.draw();

    window.update(|view, _, cx| {
        let counts = view.lab_editor.problems.counts();
        assert!(counts.structural >= 1, "typo must be a structural error");
        let entry = view
            .lab_editor
            .problems
            .visible_entries()
            .iter()
            .find(|entry| entry.quick_fix_available)
            .cloned()
            .expect("typo quick fix available");
        assert!(entry.quick_fix_count >= 1);
        let index = view
            .lab_editor
            .problems
            .visible_entries()
            .iter()
            .position(|candidate| candidate == &entry)
            .unwrap();
        assert!(view.lab_editor.problems.select(index));
        assert!(view.lab_editor.problems.open_quick_fix_picker());
        assert!(!view.lab_editor.problems.picker().fixes().is_empty());
        view.lab_editor_apply_quick_fix_index(0, cx);
        let source = view.genome_lab.edit_buffer().to_string();
        assert!(source.contains("HALT"), "source after fix: {source}");
        assert!(!source.contains("HALX"));
        assert!(view.genome_lab.validation().is_some_and(|v| v.is_valid()));
        assert_eq!(view.lab_editor.problems.counts().structural, 0);
    });
    window.draw();
    let fixed = editor_source(&window);

    // Quick fix is one undo transaction; undo restores the typo and live
    // diagnostics refresh through the debounced engine.
    focus_lab_editor(&mut window);
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(editor_source(&window), TYPO_ASM);
    window.update(|view, _, cx| {
        assert!(view.lab_editor.diagnostics.is_pending());
        view.lab_editor_flush_diagnostics(cx);
        assert!(!view.lab_editor.diagnostics.is_pending());
        assert!(view.lab_editor.problems.counts().structural >= 1);
    });
    window.draw();
    assert_ne!(editor_source(&window), fixed);

    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn find_replace_goto_outline_power_tools_and_folding() {
    let (mut app, mut window) = open_main();
    load_source(&mut window, BRACKET_ASM);
    focus_lab_editor(&mut window);

    // Ctrl+F opens the find prompt, Enter finds the next match and selects it.
    window.simulate_keystroke("ctrl-f");
    window.draw();
    window.update(|view, _, _| {
        assert!(view.lab_editor.find_open);
    });
    window.simulate_input("HALT");
    window.simulate_keystroke("enter");
    window.draw();
    let selection = editor_selection(&window);
    assert_eq!(
        &editor_source(&window)[selection.start()..selection.end()],
        "HALT"
    );

    // F3 / Shift+F3 step through matches from the focused viewport.
    focus_lab_editor(&mut window);
    window.simulate_keystroke("f3");
    window.draw();
    let second = editor_selection(&window);
    assert_eq!(
        &editor_source(&window)[second.start()..second.end()],
        "HALT"
    );
    assert!(second.start() > selection.start());
    window.simulate_keystroke("shift-f3");
    window.draw();
    assert_eq!(editor_selection(&window).start(), selection.start());

    // Replace all via Ctrl+Alt+Enter as one undo transaction.
    window.update(|view, _, _| {
        view.lab_editor.find.set_query("HALT");
        view.lab_editor.find.set_replace_text("NOP");
    });
    focus_lab_editor(&mut window);
    window.simulate_keystroke("ctrl-alt-enter");
    window.draw();
    window.update(|view, _, _| {
        assert_eq!(view.genome_lab.edit_buffer().matches("NOP").count(), 2);
    });
    focus_lab_editor(&mut window);
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(editor_source(&window), BRACKET_ASM);

    // Go to line through the prompt.
    window.simulate_keystroke("ctrl-g");
    window.draw();
    window.simulate_input("2:5");
    window.simulate_keystroke("enter");
    window.draw();
    let expected =
        goto::resolve_goto_target(BRACKET_ASM, goto::try_parse_goto_input("2:5").unwrap());
    assert_eq!(editor_selection(&window).head(), expected.offset);

    // Outline panel opens via Ctrl+Shift+O and navigation jumps to the gene.
    focus_lab_editor(&mut window);
    window.simulate_keystroke("ctrl-shift-o");
    window.draw();
    window.update(|view, _, cx| {
        assert!(view.lab_editor.outline_open);
        assert!(view.lab_editor.outline.visible_row_count() >= 1);
        view.lab_editor_navigate_outline_row(0, cx);
    });
    assert_eq!(editor_selection(&window).head(), 0);

    // Power tools: duplicate line via the real Shift+Alt+Down keybinding.
    let halt_line = BRACKET_ASM.find("    HALT").unwrap();
    set_editor_selection(&mut window, Selection::caret(halt_line + 2));
    focus_lab_editor(&mut window);
    window.simulate_keystroke("shift-alt-down");
    window.draw();
    assert_eq!(
        editor_source(&window).matches("    HALT").count(),
        BRACKET_ASM.matches("    HALT").count() + 1
    );
    window.draw();
    focus_lab_editor(&mut window);
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(editor_source(&window), BRACKET_ASM);

    focus_lab_editor(&mut window);
    window.simulate_keystroke("ctrl-/");
    window.draw();
    window.update(|view, _, _| {
        let source = view.genome_lab.edit_buffer().to_string();
        assert!(source.contains("; "), "comment toggle: {source}");
    });
    focus_lab_editor(&mut window);
    window.simulate_keystroke("ctrl-/");
    window.draw();
    assert_eq!(editor_source(&window), BRACKET_ASM);

    // Ctrl+Shift+K deletes the current line (not the main checkpoints panel).
    focus_lab_editor(&mut window);
    set_editor_selection(
        &mut window,
        Selection::caret(BRACKET_ASM.find("    HALT").unwrap() + 2),
    );
    window.simulate_keystroke("ctrl-shift-k");
    window.draw();
    assert_eq!(
        editor_source(&window).matches("    HALT").count(),
        BRACKET_ASM.matches("    HALT").count() - 1
    );
    window.update(|view, _, _| {
        assert_eq!(view.ui.overlay, Overlay::GenomeLab);
    });
    focus_lab_editor(&mut window);
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(editor_source(&window), BRACKET_ASM);

    let open_bracket = BRACKET_ASM.find('[').unwrap();
    set_editor_selection(&mut window, Selection::caret(open_bracket));
    window.update(|view, _, cx| {
        view.handle_lab_editor_shortcut(vitagene_ui_editor::EditorShortcut::MatchBracket, cx);
    });
    assert_eq!(
        editor_selection(&window).head(),
        BRACKET_ASM.find(']').unwrap()
    );

    // Folding model is wired (rendering of folded ranges stays integration B).
    window.update(|view, _, cx| {
        view.handle_lab_editor_shortcut(vitagene_ui_editor::EditorShortcut::FoldAll, cx);
        assert!(view.lab_editor.folding.folded_count() >= 1);
        view.handle_lab_editor_shortcut(vitagene_ui_editor::EditorShortcut::UnfoldAll, cx);
        assert_eq!(view.lab_editor.folding.folded_count(), 0);
    });

    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn formatter_document_and_format_on_save_guards() {
    let directory = temp_dir("format");
    let (mut app, mut window) = open_main();
    let non_canonical = "GENE Main\n  HALT\nEND\n";
    let canonical = "GENE Main\n    HALT\nEND\n";
    load_source(&mut window, non_canonical);

    focus_lab_editor(&mut window);
    window.simulate_keystroke("shift-alt-f");
    window.draw();
    window.update(|view, _, _| {
        assert_eq!(view.genome_lab.edit_buffer(), canonical);
    });
    assert_eq!(editor_source(&window), canonical);
    focus_lab_editor(&mut window);
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(editor_source(&window), non_canonical);

    // Save As formats before writing and preserves valid assembly bytes.
    window.update(|view, _, cx| {
        view.genome_lab.set_edit_buffer(non_canonical.to_string());
        view.sync_lab_editor(cx);
        cx.notify();
    });
    window.draw();
    let path = directory.join("formatted.asm");
    let saved = window.update(|view, _, cx| view.genome_lab_save_active_to_path(&path, true, cx));
    assert!(saved);
    assert_eq!(fs::read_to_string(&path).unwrap(), canonical);
    assert_eq!(
        vitagene_genome::assemble_to_bytes(non_canonical).unwrap(),
        vitagene_genome::assemble_to_bytes(canonical).unwrap()
    );

    // Invalid source is never rewritten by the formatter; honest notice.
    window.update(|view, _, cx| {
        view.genome_lab
            .set_edit_buffer("GENE Broken\n    NOPE\nEND\n".to_string());
        view.sync_lab_editor(cx);
        view.lab_editor_format_document(cx);
        assert_eq!(
            view.genome_lab.edit_buffer(),
            "GENE Broken\n    NOPE\nEND\n"
        );
        assert_eq!(
            view.lab_editor.notice_key,
            Some("lab.editor.format.invalid")
        );
    });

    // Export .vgen keeps byte equivalence after format-on-save.
    let vgen_path = directory.join("formatted.vgen");
    window.update(|view, _, cx| {
        view.genome_lab.set_edit_buffer(non_canonical.to_string());
        view.sync_lab_editor(cx);
        cx.notify();
    });
    window.draw();
    let exported = window.update(|view, _, cx| view.genome_lab_export_to_path(&vgen_path, cx));
    assert!(exported);
    assert_eq!(
        fs::read(&vgen_path).unwrap(),
        vitagene_genome::assemble_to_bytes(non_canonical).unwrap()
    );

    drop(window);
    app.update(|cx| cx.shutdown());
    let _ = fs::remove_dir_all(directory);
}

#[test]
fn palette_and_overlay_detached_editor_sync() {
    for language in Language::ALL {
        let entries = build_palette_entries(
            PaletteContext::new(SimState::Paused, true, false, false, false),
            &crate::ui_session::PanelLayout::default(),
            language,
        );
        for descriptor in POWER_TOOLS_COMMANDS {
            let entry = entries
                .iter()
                .find(|entry| entry.id == descriptor.id)
                .unwrap_or_else(|| panic!("missing palette entry {}", descriptor.id));
            assert_eq!(entry.action, editor_command_action(descriptor.id));
            assert!(entry.is_executable());
            assert!(!entry.label.contains("⟦missing:"));
            assert!(!entry.label.contains("⟦EN fallback:"));
        }
        let format_entry = entries
            .iter()
            .find(|entry| entry.id == "editor.formatDocument")
            .expect("format palette entry");
        assert_eq!(
            format_entry.action,
            Some(PaletteAction::EditorFormatDocument)
        );
        assert!(format_entry.is_executable());
        assert!(!tr(language, "command.editor.find").is_empty());
        assert!(command_by_id("editor.formatDocument").is_none());
    }

    let (mut app, mut window) = open_main();
    load_draft(&mut window, VALID_ASM);
    window.update(|view, _, cx| view.open_detached_genome_editor(cx));
    window.draw();
    assert_eq!(app.windows().len(), 2);
    let editor_handle = app
        .windows()
        .into_iter()
        .find(|handle| handle.downcast::<GenomeEditorWindow>().is_some())
        .expect("detached editor window");
    let editor_window = editor_handle.downcast::<GenomeEditorWindow>().unwrap();
    draw_any_window(&mut app, editor_handle);

    // Edit through the shared editor viewport entity; the detached render
    // synchronizes both the shared draft and the detached tabs.
    let viewport = window.read(|view, _| view.lab_editor.viewport.clone());
    window.update(|_, _, cx| {
        viewport.update(cx, |vp, cx| {
            vp.model_mut()
                .edit_document(|document| document.insert_text("\n; sync"));
            cx.notify();
        });
    });
    draw_any_window(&mut app, editor_handle);
    window.draw();
    window.update(|view, _, _| {
        assert!(view.genome_lab.is_dirty());
        assert!(view.genome_lab.edit_buffer().ends_with("; sync"));
    });

    // Save through the shared runtime from the detached window.
    let revision_before = window.read(|view, _| view.genome_lab.revision().unwrap().raw());
    app.update(|cx| {
        editor_window
            .update(cx, |editor, _window, cx| {
                let runtime = editor.runtime();
                runtime.update(cx, |rt, cx| rt.genome_lab_file_save_action(cx));
            })
            .unwrap();
    });
    draw_any_window(&mut app, editor_handle);
    window.update(|view, _, _| {
        assert_eq!(
            view.genome_lab.revision().unwrap().raw(),
            revision_before + 1
        );
        assert!(!view.genome_lab.is_dirty());
    });

    drop(window);
    app.update(|cx| cx.shutdown());
}
