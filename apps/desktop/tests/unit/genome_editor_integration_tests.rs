//! Desktop Genome Lab integration tests (VIT-136): editor viewport input and
//! draft sync, live diagnostics/Problems/quick fixes, Find/Replace/go-to-line/
//! outline/power tools, formatter guards, palette entries and overlay <->
//! detached window synchronization.

use super::*;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{EntityInputHandler, Keystroke, TestApp, TestAppWindow};
use vitagene_genome::Opcode;
use vitagene_genome_editor::Selection;
use vitagene_genome_editor::navigation::goto;
use vitagene_ui_editor::{
    AssistantNotice, ExplorerLayout, ExplorerPanelEvent, NumberFormat, POWER_TOOLS_COMMANDS,
    command_by_id,
};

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

#[test]
fn folding_render_bracket_highlight_and_fold_shortcuts_in_desktop() {
    let (mut app, mut window) = open_main();
    let source = "GENE Main\n    LOAD R0, [R1]\n    HALT\n    HALT\nEND\n";
    load_source(&mut window, source);
    focus_lab_editor(&mut window);

    // Bracket highlight spans pair around the caret in the shared viewport.
    let open = source.find('[').unwrap();
    set_editor_selection(&mut window, Selection::caret(open));
    window.draw();
    window.update(|view, _, cx| {
        let spans = view
            .lab_editor
            .viewport
            .read_with(cx, |vp, _| vp.model().bracket_highlight_spans());
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].start, open);
        assert_eq!(spans[1].start, source.find(']').unwrap());
    });

    // Ctrl+Shift+[ folds the block at the caret and actually hides rows.
    let line_two = source.find("    LOAD").unwrap() + 5;
    set_editor_selection(&mut window, Selection::caret(line_two));
    focus_lab_editor(&mut window);
    window.simulate_keystroke("ctrl-shift-[");
    window.draw();
    window.update(|view, _, cx| {
        assert_eq!(view.lab_editor.folding.folded_count(), 1);
        let (viewport_folded, visible_rows, line_count) =
            view.lab_editor.viewport.read_with(cx, |vp, _| {
                let model = vp.model();
                (
                    model.folding().folded_count(),
                    model.visible_display_rows(model.geometry()).len(),
                    model.line_count(),
                )
            });
        assert_eq!(viewport_folded, 1);
        assert_eq!(view.lab_editor.folding.folded_count(), viewport_folded);
        assert!(visible_rows < line_count);
    });

    // Ctrl+K Ctrl+J (unfold all) restores visible rows; Ctrl+K Ctrl+0 folds all.
    window.simulate_keystroke("ctrl-k");
    window.simulate_keystroke("ctrl-j");
    window.draw();
    window.update(|view, _, _| {
        assert_eq!(view.lab_editor.folding.folded_count(), 0);
    });
    focus_lab_editor(&mut window);
    window.simulate_keystroke("ctrl-k");
    window.simulate_keystroke("ctrl-0");
    window.draw();
    window.update(|view, _, _| {
        assert!(view.lab_editor.folding.folded_count() >= 1);
    });

    // Goto a line hidden by folding: navigation unfolds it and selects it.
    window.update(|view, _, cx| {
        view.lab_editor_open_goto(cx);
    });
    window.draw();
    window.simulate_input("3");
    window.simulate_keystroke("enter");
    window.draw();
    window.update(|view, _, _| {
        assert_eq!(view.lab_editor.folding.folded_count(), 0);
    });
    let selection = editor_selection(&window);
    let line = editor_source(&window)[..selection.head()]
        .matches('\n')
        .count();
    assert_eq!(line, 2);

    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn intellisense_completion_hover_signature_and_navigation_overlay_and_detached() {
    let (mut app, mut window) = open_main();
    let source = "GENE Main\n    \nloop:\n    LOAD R0, [R1]\n    JMP loop\nEND\n";
    load_source(&mut window, source);
    focus_lab_editor(&mut window);

    // Completion auto-trigger opens while typing, accepts and keeps draft sync.
    let blank = source.find("\n    \n").unwrap() + 5;
    set_editor_selection(&mut window, Selection::caret(blank));
    focus_lab_editor(&mut window);
    window.simulate_input("HA");
    window.draw();
    window.update(|view, _, cx| {
        assert!(
            view.lab_editor
                .viewport
                .read_with(cx, |vp, _| vp.completion().is_some_and(|c| c.is_active()))
        );
    });
    window.simulate_keystroke("enter");
    window.draw();
    assert!(editor_source(&window).contains("    HALT"));
    window.update(|view, _, _| {
        assert!(view.genome_lab.edit_buffer().contains("    HALT"));
    });
    focus_lab_editor(&mut window);
    for _ in 0..3 {
        window.simulate_keystroke("ctrl-z");
    }
    window.draw();
    assert_eq!(editor_source(&window), source);

    // Hover tooltip and signature help are computed from the shared document.
    let viewport = window.read(|view, _| view.lab_editor.viewport.clone());
    let jmp = source.find("JMP").unwrap();
    window.update(|_, _, cx| {
        viewport.update(cx, |vp, cx| vp.probe_hover_at_offset(jmp + 1, cx));
    });
    window.draw();
    window.update(|_, _, cx| {
        let info = viewport.read_with(cx, |vp, _| vp.hover_info().cloned());
        assert!(info.is_some(), "hover info should appear over JMP");
        let operand = source.find("LOAD R0").unwrap() + "LOAD R0".len();
        viewport.update(cx, |vp, vcx| {
            vp.clear_hover(vcx);
            vp.model_mut().set_selection(Selection::caret(operand));
            vp.refresh_signature_help();
            vcx.notify();
        });
    });
    window.draw();
    window.update(|_, _, cx| {
        let signature = viewport
            .read_with(cx, |vp, _| vp.signature_help().cloned())
            .expect("signature help");
        assert!(signature.label.contains("LOAD"));
        assert!(!signature.parameters.is_empty());
    });

    // F12 jumps to the label; Shift+F12 opens references; both work in the
    // overlay first.
    let reference = source.rfind("loop").unwrap();
    set_editor_selection(&mut window, Selection::caret(reference));
    focus_lab_editor(&mut window);
    window.simulate_keystroke("f12");
    window.draw();
    assert_eq!(
        editor_selection(&window).start(),
        source.find("loop:").unwrap()
    );
    window.simulate_keystroke("shift-f12");
    window.draw();
    window.update(|_, _, cx| {
        let picker = viewport
            .read_with(cx, |vp, _| vp.navigation_picker().cloned())
            .expect("references picker");
        assert!(!picker.entries.is_empty());
    });
    window.simulate_keystroke("escape");
    window.draw();
    window.update(|_, _, cx| {
        assert!(viewport.read_with(cx, |vp, _| vp.navigation_picker().is_none()));
    });

    // Honest notice for a symbol without definition/references.
    let end = editor_source(&window).find("END").unwrap();
    set_editor_selection(&mut window, Selection::caret(end));
    focus_lab_editor(&mut window);
    window.simulate_keystroke("f12");
    window.draw();
    window.update(|_, _, cx| {
        assert_eq!(
            viewport.read_with(cx, |vp, _| vp.navigation_notice()),
            Some(AssistantNotice::NoDefinition)
        );
    });

    // Detached window renders the same shared viewport/assistant state.
    window.update(|view, _, cx| view.open_detached_genome_editor(cx));
    window.draw();
    let editor_handle = app
        .windows()
        .into_iter()
        .find(|handle| handle.downcast::<GenomeEditorWindow>().is_some())
        .expect("detached editor window");
    draw_any_window(&mut app, editor_handle);

    window.update(|_, _, cx| {
        viewport.update(cx, |vp, cx| {
            vp.model_mut().set_selection(Selection::caret(blank));
            vp.open_completion_explicit(cx);
        });
    });
    draw_any_window(&mut app, editor_handle);
    window.update(|_, _, cx| {
        assert!(viewport.read_with(cx, |vp, _| vp.completion().is_some()));
    });
    // Dispatch a keystroke to the detached window with the viewport focused:
    // Esc cancels completion through the same viewport entity.
    app.update(|cx| {
        editor_handle
            .update(cx, |_, detached_window, cx| {
                viewport.update(cx, |vp, vcx| vp.focus_self(detached_window, vcx));
                let _ = detached_window.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx);
            })
            .unwrap();
    });
    draw_any_window(&mut app, editor_handle);
    window.update(|_, _, cx| {
        assert!(viewport.read_with(cx, |vp, _| vp.completion().is_none()));
    });

    // Detached F12 navigation works through the focused shared viewport.
    app.update(|cx| {
        editor_handle
            .update(cx, |_, detached_window, cx| {
                viewport.update(cx, |vp, vcx| {
                    vp.model_mut().set_selection(Selection::caret(reference));
                    vp.focus_self(detached_window, vcx);
                });
                let _ = detached_window.dispatch_keystroke(Keystroke::parse("f12").unwrap(), cx);
            })
            .unwrap();
    });
    window.update(|_, _, cx| {
        assert_eq!(
            viewport.read_with(cx, |vp, _| vp.model().selection().start()),
            source.find("loop:").unwrap()
        );
    });

    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn explorer_tab_views_selection_sync_unknown_opcode_patch_undo_and_guards() {
    let (mut app, mut window) = open_main();
    load_draft(&mut window, "GENE Main\n    HALT\n    HALT\nEND\n");
    let source = editor_source(&window);
    window.update(|view, _, cx| {
        view.catalogue_genome_lab_tab(GenomeLabTab::Explorer, cx);
        view.sync_lab_editor(cx);
        cx.notify();
    });
    window.draw();

    // Views are built from the current draft edit buffer.
    window.update(|view, _, cx| {
        let panel = view.lab_editor.explorer_panel.clone();
        panel.update(cx, |panel, pcx| {
            let model = panel.model();
            assert_eq!(model.source(), source.as_str());
            assert_eq!(model.assembly_rows().len(), 4);
            assert_eq!(model.words().len(), 2);
            assert!(!model.words()[0].is_unknown_opcode());
            assert!(model.bitfields_for_word(0).is_some_and(|f| f.len() >= 5));
            assert_eq!(model.number_format(), NumberFormat::Hex);
            assert_eq!(panel.cycle_number_format(), NumberFormat::Decimal);
            panel.cycle_number_format();
            panel.set_layout(ExplorerLayout::RawWords);
            pcx.notify();
        });
        let _ = view.genome_lab.compare_current_to_base();
        cx.notify();
    });
    window.draw();

    // Explorer row/word selection syncs to editor caret and back without loops.
    let expected_start = window.update(|view, _, cx| {
        let panel = view.lab_editor.explorer_panel.clone();
        let selection = panel.update(cx, |panel, pcx| {
            let selection = panel.model_mut().select_word(1).expect("word selected");
            pcx.notify();
            selection
        });
        let start = selection.source_span.expect("word has source span").start;
        view.on_lab_explorer_event(&ExplorerPanelEvent::SelectionChanged(selection), cx);
        start
    });
    window.draw();
    assert_eq!(editor_selection(&window).head(), expected_start);
    window.update(|view, _, cx| {
        let panel = view.lab_editor.explorer_panel.clone();
        panel.update(cx, |panel, _| {
            assert!(panel.model().explorer().selected_assembly_row().is_some());
            assert_eq!(panel.model().selected_word_index(), Some(1));
        });
        // Cursor move in the editor updates the Explorer selection.
        view.set_lab_selection(Selection::caret(source.find("HALT").unwrap()), None, cx);
    });
    window.draw();
    window.update(|view, _, cx| {
        let panel = view.lab_editor.explorer_panel.clone();
        panel.update(cx, |panel, _| {
            assert_eq!(panel.model().selection().source_line, Some(2));
            assert_eq!(panel.model().selected_word_index(), Some(0));
        });
    });

    // Patch word 0 to an unknown opcode through the Explorer panel event flow.
    let old_revision = window.read(|view, _| view.genome_lab.revision().unwrap());
    window.update(|view, _, cx| {
        let panel = view.lab_editor.explorer_panel.clone();
        panel.update(cx, |panel, pcx| {
            assert!(panel.begin_word_edit(0));
            assert!(panel.edit_set_buffer("0xFFFFFFFF"));
            let result = panel.commit_edit();
            pcx.emit(ExplorerPanelEvent::EditCommitted(result));
            pcx.notify();
        });
        view.sync_lab_editor(cx);
    });
    window.draw();
    window.update(|view, _, cx| {
        let edited = view.genome_lab.edit_buffer().to_string();
        assert!(
            edited.contains(".word 0xFFFFFFFF"),
            "patched source: {edited}"
        );
        assert!(edited.contains("    HALT"));
        assert_eq!(view.genome_lab.revision().unwrap(), old_revision);
        assert_eq!(
            view.lab_editor.notice_key,
            Some("lab.explorer.patch_applied")
        );
        assert!(
            view.lab_editor
                .notice_detail
                .as_deref()
                .is_some_and(|detail| detail.contains("unknown opcode"))
        );
        assert!(view.genome_lab.validation().is_none());
        assert!(view.genome_lab.compare_state().report.is_none());
        let panel = view.lab_editor.explorer_panel.clone();
        panel.update(cx, |panel, _| {
            assert_eq!(panel.model().source(), edited.as_str());
            assert!(panel.model().words()[0].is_unknown_opcode());
            assert!(panel.model().selection().word_index.is_some());
        });
    });

    // Undo restores the source, draft mirror and Explorer views.
    window.update(|view, _, cx| {
        view.catalogue_genome_lab_tab(GenomeLabTab::Editor, cx);
        view.sync_lab_editor(cx);
    });
    window.draw();
    focus_lab_editor(&mut window);
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(editor_source(&window), source);
    window.update(|view, _, cx| {
        assert_eq!(view.genome_lab.edit_buffer(), source.as_str());
        view.catalogue_genome_lab_tab(GenomeLabTab::Explorer, cx);
        view.sync_lab_editor(cx);
        let panel = view.lab_editor.explorer_panel.clone();
        panel.update(cx, |panel, _| {
            assert_eq!(panel.model().source(), source.as_str());
            assert!(!panel.model().words()[0].is_unknown_opcode());
        });
    });
    window.draw();

    // Detached window renders the same shared Explorer tab and model state.
    window.update(|view, _, cx| {
        view.open_detached_genome_editor(cx);
    });
    window.draw();
    let editor_handle = app
        .windows()
        .into_iter()
        .find(|handle| handle.downcast::<GenomeEditorWindow>().is_some())
        .expect("detached editor window");
    draw_any_window(&mut app, editor_handle);
    window.update(|view, _, cx| {
        assert_eq!(view.ui.genome_editor_tab, GenomeLabTab::Explorer);
        assert_eq!(
            view.detached.genome_editor.active_tab,
            GenomeLabTab::Explorer
        );
        let panel = view.lab_editor.explorer_panel.clone();
        panel.update(cx, |panel, pcx| {
            assert_eq!(panel.model().source(), source.as_str());
            panel.set_layout(ExplorerLayout::All);
            pcx.notify();
        });
    });
    draw_any_window(&mut app, editor_handle);

    // GenomeLabState::patch_word revision/word guards and stale errors.
    window.update(|view, _, cx| {
        let revision = view.genome_lab.revision().unwrap();
        let panel = view.lab_editor.explorer_panel.clone();
        let (gene, pc, old_word) = panel.read_with(cx, |panel, _| {
            let word = &panel.model().words()[0];
            (word.gene_index as u16, word.pc as u32, word.raw_word)
        });
        let patched = view
            .genome_lab
            .patch_word(revision, gene, pc, old_word, 0xFFFFFFFF)
            .expect("guarded patch succeeds");
        assert_eq!(patched.raw(), revision.raw() + 1);
        assert!(
            view.genome_lab
                .committed_source()
                .contains(".word 0xFFFFFFFF")
        );
        let stale = view
            .genome_lab
            .patch_word(revision, gene, pc, old_word, 0xFFFFFFFF)
            .unwrap_err();
        assert!(matches!(
            stale,
            crate::genome_lab::DraftEditError::StaleRevision { .. }
        ));
        let stale_word = view
            .genome_lab
            .patch_word(patched, gene, pc, old_word, 0x00000000)
            .unwrap_err();
        assert!(matches!(
            stale_word,
            crate::genome_lab::DraftEditError::StaleWord { .. }
        ));
        cx.notify();
    });

    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn genes_outline_navigates_and_opcode_palette_inserts_at_cursor_with_undo() {
    let (mut app, mut window) = open_main();
    let source = "GENE Alpha PRIORITY 5 COST 0.25\n    HALT\nEND\nGENE Beta PRIORITY 1 COST 0.5\n    HALT\nEND\n";
    load_source(&mut window, source);

    let beta_offset = source.find("GENE Beta").unwrap();
    window.update(|view, _, cx| {
        let entries = view.lab_editor.gene_outline.visible_gene_entries();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "Alpha");
        assert_eq!(entries[0].gene_index, Some(0));
        assert_eq!(entries[0].priority, Some(5));
        assert_eq!(entries[0].cost.as_deref(), Some("0.25"));
        assert_eq!(entries[0].instruction_count, 1);
        assert_eq!(entries[1].name, "Beta");
        assert_eq!(entries[1].priority, Some(1));
        assert_eq!(entries[1].cost.as_deref(), Some("0.5"));
        let beta_symbol = entries[1].symbol_index;
        view.lab_editor.set_gene_filter_query("beta");
        let filtered = view.lab_editor.gene_outline.visible_gene_entries();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "Beta");
        view.lab_editor_navigate_gene_symbol(beta_symbol, cx);
    });
    window.draw();
    assert_eq!(editor_selection(&window).head(), beta_offset);
    window.update(|view, _, cx| {
        assert_eq!(view.lab_editor.selected_gene_symbol, Some(1));
        view.lab_editor.set_gene_filter_query("");
        assert_eq!(view.lab_editor.gene_outline.visible_gene_entries().len(), 2);
        cx.notify();
    });

    // Opcode palette filters by mnemonic and inserts the descriptor template at
    // the caret as one undo transaction, preserving cursor/selection.
    let first_halt = source.find("    HALT").unwrap();
    window.update(|view, _, cx| {
        view.lab_editor.opcode_palette.set_query("add");
        let selected = view
            .lab_editor
            .opcode_palette
            .selected_descriptor(view.ui.language)
            .expect("ADD descriptor");
        assert_eq!(selected.opcode, Opcode::Add);
        view.set_lab_selection(Selection::caret(first_halt), None, cx);
        assert!(view.lab_editor_insert_opcode(Opcode::Add, cx));
    });
    window.draw();
    let expected = format!(
        "{}ADD R0, R0, R0{}",
        &source[..first_halt],
        &source[first_halt..]
    );
    assert_eq!(editor_source(&window), expected);
    let caret_after_add = first_halt + "ADD R0, R0, R0".len();
    assert_eq!(editor_selection(&window).head(), caret_after_add);
    window.update(|view, _, _| {
        assert_eq!(view.genome_lab.edit_buffer(), expected);
        assert_eq!(
            view.lab_editor.notice_detail.as_deref(),
            Some("ADD R0, R0, R0")
        );
    });

    focus_lab_editor(&mut window);
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(editor_source(&window), source);
    window.simulate_keystroke("ctrl-y");
    window.draw();
    assert_eq!(editor_source(&window), expected);

    // Selection replacement: insert HALT over a selected range in one undo.
    window.update(|view, _, cx| {
        view.set_lab_selection(Selection::new(first_halt, first_halt + 8), None, cx);
        assert!(view.lab_editor_insert_opcode(Opcode::Halt, cx));
    });
    window.draw();
    let replaced = format!(
        "{}HALT{}",
        &expected[..first_halt],
        &expected[first_halt + 8..]
    );
    assert_eq!(editor_source(&window), replaced);
    window.update(|view, _, cx| {
        view.lab_editor.viewport.update(cx, |vp, cx| {
            assert!(vp.model_mut().undo());
            cx.notify();
        });
    });
    window.draw();
    assert_eq!(editor_source(&window), expected);

    // Keyboard activation of the filtered palette inserts the selected template.
    let enter = KeyDownEvent {
        keystroke: Keystroke {
            modifiers: gpui::Modifiers::none(),
            key: "enter".to_string(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    };
    let keyboard_target = expected.rfind("    HALT").unwrap();
    window.update(|view, _, cx| {
        view.lab_editor.opcode_palette.set_query("halt");
        view.set_lab_selection(Selection::caret(keyboard_target), None, cx);
        view.lab_editor_opcodes_key(&enter, cx);
    });
    window.draw();
    let expected_keyboard = format!(
        "{}HALT{}",
        &expected[..keyboard_target],
        &expected[keyboard_target..]
    );
    assert_eq!(editor_source(&window), expected_keyboard);

    // Honest sandbox gene highlight: only current sandbox data, never stale.
    window.update(|view, _, cx| {
        assert_eq!(view.lab_sandbox_active_gene(), None);
        view.genome_lab.set_edit_buffer(source);
        view.sync_lab_editor(cx);
        view.genome_lab.sandbox_start().expect("sandbox start");
        let step = view.genome_lab.sandbox_step().expect("sandbox step");
        let expected_gene = step.outcome.executed.then_some(step.outcome.gene);
        assert_eq!(view.lab_sandbox_active_gene(), None);
        view.catalogue_genome_lab_tab(crate::genome_lab::GenomeLabTab::Sandbox, cx);
        view.sync_lab_editor(cx);
        assert_eq!(view.lab_sandbox_active_gene(), expected_gene);
        view.genome_lab
            .set_edit_buffer("GENE Main\n    HALT\nEND\n");
        assert_eq!(view.lab_sandbox_active_gene(), None);
    });

    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn sandbox_source_follows_step_and_run_without_editing_the_draft() {
    use crate::genome_lab::GenomeLabTab;
    use crate::scenario_launch_tests::bridge_state_hash;
    use crate::sim_bridge::{BridgeConfig, SchedulerBackend};

    let backend = SchedulerBackend::connect().unwrap();
    let bridge = SimBridge::spawn(Box::new(backend), BridgeConfig::default());
    let hash = bridge_state_hash(&bridge);
    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| {
        let mut runtime = DesktopRuntime::new_for_test(window, cx, bridge);
        runtime.poll_requested = false;
        runtime
    });
    load_source(&mut window, VALID_ASM);
    set_editor_selection(&mut window, Selection::new(1, 4));
    let before = editor_selection(&window);
    let marker = |window: &TestAppWindow<DesktopRuntime>| {
        window.read(|view, cx| {
            view.lab_editor.sandbox_viewport.read_with(cx, |vp, _| {
                let span = vp.model().selection().span();
                vp.model().source()[span.start..span.end].trim().to_string()
            })
        })
    };
    window.update(|view, _, cx| {
        view.catalogue_genome_lab_tab(GenomeLabTab::Sandbox, cx);
        view.genome_lab.sandbox_start().unwrap();
    });
    window.draw();
    assert_eq!(marker(&window), "");
    window.update(|view, _, cx| {
        view.genome_lab.sandbox_step().unwrap();
        assert_eq!(view.lab_sandbox_active_gene(), Some(0));
        assert!(!view.lab_editor_can_insert_opcode());
        cx.notify();
    });
    window.draw();
    assert_eq!(marker(&window), "SENSE NUTRIENTS -> R0");
    window.update(|view, _, cx| {
        let first = view.lab_editor.gene_outline.visible_gene_entries()[0].symbol_index;
        view.lab_editor_navigate_gene_symbol(first, cx);
    });
    window.draw();
    window.simulate_keystroke("down");
    window.simulate_keystroke("backspace");
    window.simulate_keystroke("a");
    window.draw();
    assert_eq!(marker(&window), "SENSE NUTRIENTS -> R0");
    window.update(|view, _, cx| {
        view.genome_lab.sandbox_run(None).unwrap();
        cx.notify();
    });
    window.draw();
    assert_eq!(marker(&window), "HALT");
    assert_eq!(editor_selection(&window), before);
    assert_eq!(editor_source(&window), VALID_ASM);
    window.update(|view, _, cx| {
        assert_eq!(view.genome_lab.edit_buffer(), VALID_ASM);
        assert!(!view.genome_lab.is_dirty());
        assert_eq!(bridge_state_hash(&view.bridge), hash);
        view.genome_lab.set_edit_buffer(BRACKET_ASM);
        assert_eq!(view.lab_sandbox_active_gene(), None);
        cx.notify();
    });
    window.draw();
    assert_eq!(marker(&window), "");
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn opcode_filter_input_accepts_keyboard_typing_and_enter() {
    let (mut app, mut window) = open_main();
    load_source(&mut window, VALID_ASM);
    let insert_at = VALID_ASM.find("    HALT").unwrap();
    window.update(|view, window, cx| {
        view.set_lab_selection(Selection::caret(insert_at), None, cx);
        let input = view.lab_editor.opcode_filter_input.clone();
        input.update(cx, |input, cx| input.focus_self(window, cx));
    });
    window.draw();
    window.simulate_input("halt");
    window.draw();
    window.update(|view, _, _| {
        assert_eq!(view.lab_editor.opcode_palette.query(), "halt");
        assert_eq!(
            view.lab_editor
                .opcode_palette
                .selected_descriptor(view.ui.language)
                .expect("filtered HALT")
                .mnemonic,
            "HALT"
        );
    });
    window.simulate_keystroke("enter");
    window.draw();
    let expected = format!("{}HALT{}", &VALID_ASM[..insert_at], &VALID_ASM[insert_at..]);
    assert_eq!(editor_source(&window), expected);
    window.update(|view, _, _| {
        assert_eq!(view.genome_lab.edit_buffer(), expected);
    });
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn opcode_palette_is_disabled_without_a_draft() {
    let (mut app, mut window) = open_main();
    window.update(|view, _, cx| {
        assert!(!view.lab_editor_can_insert_opcode());
        assert!(!view.lab_editor_insert_opcode(Opcode::Halt, cx));
        assert_eq!(view.lab_editor.notice_key, Some("lab.opcodes.unavailable"));
        assert!(view.genome_lab.draft().is_none());
        assert!(!view.genome_lab.is_dirty());
    });
    window.draw();
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn palette_covers_new_intellisense_and_explorer_commands() {
    for language in Language::ALL {
        let entries = build_palette_entries(
            PaletteContext::new(SimState::Paused, true, false, false, false),
            &crate::ui_session::PanelLayout::default(),
            language,
        );
        for id in [
            "editor.completion",
            "editor.gotoDefinition",
            "editor.findReferences",
        ] {
            let entry = entries
                .iter()
                .find(|entry| entry.id == id)
                .unwrap_or_else(|| panic!("missing palette entry {id}"));
            assert!(entry.is_executable());
            assert!(!entry.label.contains("missing:"));
            assert!(!entry.label.contains("EN fallback"));
        }
        let explorer = entries
            .iter()
            .find(|entry| entry.id == "settings.genome_explorer_tab")
            .expect("explorer palette entry");
        assert_eq!(explorer.action, Some(PaletteAction::GenomeExplorerTab));
        assert!(explorer.is_executable());
        assert!(!explorer.label.contains("missing:"));
        assert!(!explorer.label.contains("EN fallback"));
        assert!(command_by_id("editor.completion").is_some());
        assert!(command_by_id("editor.gotoDefinition").is_some());
        assert!(command_by_id("editor.findReferences").is_some());
    }
}
