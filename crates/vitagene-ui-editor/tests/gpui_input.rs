//! GPUI input tests for the editor viewport (VIT-136): typing, auto-indent,
//! auto-pairs, undo/redo, clipboard, IME composition and shortcuts via the
//! real GPUI event dispatch.

use gpui::{ClipboardItem, EntityInputHandler, TestApp, TestAppWindow};
use vitagene_genome_editor::Selection;
use vitagene_ui_editor::{EditorViewModel, EditorViewport};

fn open_viewport(app: &mut TestApp, source: &str) -> TestAppWindow<EditorViewport> {
    let model = EditorViewModel::from_source(source);
    app.open_window(move |_, cx| EditorViewport::new(model, cx))
}

fn set_caret(window: &mut TestAppWindow<EditorViewport>, offset: usize) {
    window.update(|view, _, cx| {
        view.model_mut().set_selection(Selection::caret(offset));
        cx.notify();
    });
}

#[test]
fn viewport_typing_auto_indent_pairs_undo_redo_and_clipboard() {
    let mut app = TestApp::new();
    let source = "GENE Main\n    HALT\nEND\n";
    let mut window = open_viewport(&mut app, source);
    window.draw();
    window.update(|view, window, cx| view.focus_self(window, cx));
    window.draw();

    // Plain typing replaces at the caret as one typing transaction.
    set_caret(&mut window, 0);
    window.simulate_input(";x");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        format!(";x{source}")
    );

    // Undo/redo via Ctrl+Z / Ctrl+Shift+Z.
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        format!(";{source}")
    );
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        source
    );
    window.simulate_keystroke("ctrl-shift-z");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        format!(";{source}")
    );
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        source
    );

    // Enter copies the current line indentation (auto-indent).
    let halt_end = source.find("    HALT").unwrap() + "    HALT".len();
    set_caret(&mut window, halt_end);
    window.simulate_keystroke("enter");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        "GENE Main\n    HALT\n    \nEND\n"
    );
    window.simulate_keystroke("ctrl-z");
    window.draw();

    // Tab inserts indentation at caret; Shift+Tab removes it.
    set_caret(&mut window, 0);
    window.simulate_keystrokes("tab");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        format!("    {source}")
    );
    window.simulate_keystrokes("shift-tab");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        source
    );

    // Auto-pairs: `[` inserts `[]` with caret inside; `]` skips over; pair
    // backspace deletes both brackets as one edit.
    let end = source.len();
    set_caret(&mut window, end);
    window.simulate_input("[");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        format!("{source}[]")
    );
    assert_eq!(
        window.read(|view, _| view.model().selection().head()),
        end + 1
    );
    window.simulate_input("]");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        format!("{source}[]")
    );
    assert_eq!(
        window.read(|view, _| view.model().selection().head()),
        end + 2
    );
    // Move caret between brackets and press Backspace: removes the pair.
    set_caret(&mut window, end + 1);
    window.simulate_keystroke("backspace");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        source
    );

    // Clipboard copy / cut / paste including multi-line paste.
    let halt_start = source.find("    HALT").unwrap();
    let halt_end = halt_start + "    HALT".len();
    window.update(|view, _, cx| {
        view.model_mut()
            .set_selection(Selection::new(halt_start, halt_end));
        cx.notify();
    });
    window.simulate_keystroke("ctrl-c");
    window.update(|_, _, cx| {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        assert_eq!(text, "    HALT");
    });

    set_caret(&mut window, source.len());
    window.simulate_keystroke("ctrl-v");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        format!("{source}    HALT")
    );
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        source
    );

    // Multi-line paste normalizes CRLF and stays one undo transaction.
    window.update(|_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("A\r\nB".to_string()));
    });
    set_caret(&mut window, 0);
    window.simulate_keystroke("ctrl-v");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        format!("A\nB{source}")
    );
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        source
    );

    // Cut removes the selection and writes it to the clipboard.
    window.update(|view, _, cx| {
        view.model_mut()
            .set_selection(Selection::new(halt_start, halt_end));
        cx.notify();
    });
    window.simulate_keystroke("ctrl-x");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        "GENE Main\n\nEND\n"
    );
    window.update(|_, _, cx| {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        assert_eq!(text, "    HALT");
    });
}

#[test]
fn viewport_ime_preedit_commit_and_cancel_use_core_composition() {
    let mut app = TestApp::new();
    let source = "GENE Main\n    HALT\nEND\n";
    let mut window = open_viewport(&mut app, source);
    window.draw();
    window.update(|view, window, cx| view.focus_self(window, cx));
    window.draw();

    // Start a preedit at the end of the source.
    let end = source.len();
    set_caret(&mut window, end);
    window.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(None, "に", None, window, cx);
        let buffer = view.model().document().buffer();
        assert!(buffer.is_composing());
        assert_eq!(buffer.composition().unwrap().preedit(), "に");
        assert_eq!(view.model().source(), source);
        assert_eq!(view.marked_text_range(window, cx), Some(end..end + 1));
    });

    // Update the preedit, then commit final text as one IME transaction.
    window.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(None, "日本", None, window, cx);
        view.replace_text_in_range(None, "日本", window, cx);
        assert!(!view.model().document().buffer().is_composing());
    });
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        format!("{source}日本")
    );

    // Undo reverts the committed IME text.
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        source
    );

    // Cancel preedit leaves the buffer untouched.
    set_caret(&mut window, end);
    window.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(None, "abc", None, window, cx);
        assert!(view.model().document().buffer().is_composing());
        view.replace_and_mark_text_in_range(None, "", None, window, cx);
        assert!(!view.model().document().buffer().is_composing());
    });
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        source
    );

    // Platform paste through the input handler inserts normalized text.
    window.update(|view, window, cx| {
        view.paste(ClipboardItem::new_string("X\r\nY".to_string()), window, cx);
    });
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        format!("{source}X\nY")
    );
    assert_eq!(window.read(|view, _| view.model().document().revision()), 4);
}
