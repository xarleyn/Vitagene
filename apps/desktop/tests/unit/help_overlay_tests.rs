use super::*;
#[allow(unused_imports)]
use crate::*;

use gpui::{Keystroke, Modifiers, TestApp, TestAppWindow};

use crate::command_palette::PaletteAction;
use crate::ui_session::{FocusRegion, InspectorSection, Overlay};

fn open_help_desktop() -> (TestApp, TestAppWindow<VitageneDesktop>) {
    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| {
        VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4))
    });
    window.update(|view, _, _| {
        view.poll_requested = false;
    });
    window.draw();
    (app, window)
}

fn close_help_desktop(app: &mut TestApp, window: TestAppWindow<VitageneDesktop>) {
    drop(window);
    app.update(|cx| cx.shutdown());
}

fn help_key_event(key: &str) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke {
            modifiers: Modifiers::none(),
            key: key.to_string(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    }
}

fn send_help_key(
    view: &mut VitageneDesktop,
    window: &mut Window,
    cx: &mut Context<VitageneDesktop>,
    key: &str,
) {
    view.on_root_key_down(&help_key_event(key), window, cx);
}

#[test]
fn help_overlay_f1_keyboard_focus_genome_viewer_jump_and_palette_are_ui_only() {
    let (mut app, mut window) = open_help_desktop();
    window.update(|view, window, cx| {
        window.focus(&view.focus_handle, cx);
        let before = view.bridge.status();

        // F1 opens Help and focuses the overlay.
        send_help_key(view, window, cx, "f1");
        assert_eq!(view.ui.overlay, Overlay::Help);
        assert_eq!(view.ui.focus.focused(), FocusRegion::Overlay);
        assert_eq!(view.ui.help.focused_index(), None);

        // Keyboard navigation focuses ISA rows deterministically.
        send_help_key(view, window, cx, "down");
        assert_eq!(view.ui.help.focused_index(), Some(0));
        send_help_key(view, window, cx, "down");
        assert_eq!(view.ui.help.focused_index(), Some(1));
        send_help_key(view, window, cx, "up");
        assert_eq!(view.ui.help.focused_index(), Some(0));
        send_help_key(view, window, cx, "end");
        assert_eq!(view.ui.help.focused_index(), Some(44));
        send_help_key(view, window, cx, "home");
        assert_eq!(view.ui.help.focused_index(), Some(0));

        // F1 closes Help; Esc closes too.
        send_help_key(view, window, cx, "f1");
        assert_eq!(view.ui.overlay, Overlay::None);
        send_help_key(view, window, cx, "f1");
        assert_eq!(view.ui.overlay, Overlay::Help);
        send_help_key(view, window, cx, "escape");
        assert_eq!(view.ui.overlay, Overlay::None);
        assert_eq!(view.bridge.status(), before);

        // g jumps from Help to the read-only Genome Viewer section.
        send_help_key(view, window, cx, "f1");
        send_help_key(view, window, cx, "g");
        assert_eq!(view.ui.overlay, Overlay::None);
        assert_eq!(view.ui.focus.focused(), FocusRegion::Inspector);
        assert_eq!(
            view.ui.inspector_section_focus,
            InspectorSection::GenomeViewer
        );
        assert!(
            !view
                .ui
                .is_inspector_section_collapsed(InspectorSection::GenomeViewer)
        );
        assert_eq!(view.bridge.status(), before);

        // Palette action opens the same Help overlay without bridge commands.
        view.invoke_palette_action(PaletteAction::OpenHelp, cx);
        assert_eq!(view.ui.overlay, Overlay::Help);
        assert_eq!(view.ui.focus.focused(), FocusRegion::Overlay);
        assert_eq!(view.bridge.status(), before);
    });

    // Rendering the overlay in both languages must not panic and stays
    // keyboard-dismissable.
    window.update(|view, _window, cx| {
        view.set_language(Language::Ru, cx);
    });
    window.draw();
    window.update(|view, window, cx| {
        send_help_key(view, window, cx, "escape");
        assert_eq!(view.ui.overlay, Overlay::None);
        view.set_language(Language::En, cx);
        view.invoke_palette_action(PaletteAction::OpenHelp, cx);
    });
    window.draw();
    close_help_desktop(&mut app, window);
}
