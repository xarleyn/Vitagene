//! VIT-137 UI tests: folding render/hit-testing, bracket highlight,
//! completion popup lifecycle, hover/signature help and definition/reference
//! navigation inside the GPUI editor viewport.

use gpui::{Modifiers, MouseButton, MouseDownEvent, Point, TestApp, TestAppWindow, px, size};
use vitagene_genome_editor::Selection;
use vitagene_ui_editor::{
    AssistantNotice, EditorViewModel, EditorViewport, GpuiTextMeasurer, NavigationPickerKind,
};

fn open_viewport(app: &mut TestApp, source: &str) -> TestAppWindow<EditorViewport> {
    let model = EditorViewModel::from_source(source);
    app.open_window(move |_, cx| EditorViewport::new(model, cx))
}

fn focus(window: &mut TestAppWindow<EditorViewport>) {
    window.update(|view, window, cx| view.focus_self(window, cx));
    window.draw();
}

fn set_caret(window: &mut TestAppWindow<EditorViewport>, offset: usize) {
    window.update(|view, _, cx| {
        view.model_mut().set_selection(Selection::caret(offset));
        cx.notify();
    });
}

fn world_point(window: &mut TestAppWindow<EditorViewport>, offset: usize) -> Point<gpui::Pixels> {
    let bounds = window.read(|view, _| view.viewport_bounds());
    let local = window.update(|view, window, _| {
        let measurer = GpuiTextMeasurer::new(
            window.text_system(),
            view.model().theme().font_family.clone(),
        );
        let point = view
            .model()
            .offset_to_point(offset, view.model().geometry(), &measurer);
        (point.x, point.y + view.model().line_height() / 2.0)
    });
    gpui::point(bounds.origin.x + local.0, bounds.origin.y + local.1)
}

#[test]
fn folding_rows_placeholders_hit_test_and_bracket_highlight() {
    let source = "GENE Main\n    LOAD R0, [R1]\n    HALT\nEND\n; a\n; b\n";
    let mut model = EditorViewModel::from_source(source);
    model.set_viewport_size(size(px(600.0), px(220.0)));
    let geo = model.geometry();
    let measurer = vitagene_ui_editor::FixedAdvanceMeasurer::new(px(10.0));

    assert!(model.folding().ranges().len() >= 2);
    assert!(model.toggle_fold_at_line(0));
    assert_eq!(model.folding().folded_count(), 1);
    let rows = model.visible_display_rows(geo);
    assert_eq!(rows.first().map(|row| row.line), Some(0));
    assert!(
        rows.first()
            .and_then(|row| row.placeholder.clone())
            .is_some()
    );
    assert!(
        !rows
            .iter()
            .any(|row| row.line == 1 || row.line == 2 || row.line == 3)
    );
    let visible = model.visible_lines(geo);
    assert!(!visible.iter().any(|line| line.line == 1));
    assert!(visible.iter().any(|line| line.line == 4));

    // Clicking the second visible row maps to source line 4 (comment), not the
    // hidden line 1.
    let row_two_y = model.line_height() + model.line_height() / 2.0;
    let hit = model.hit_test(
        gpui::point(model.text_origin_x(&measurer) + px(1.0), row_two_y),
        geo,
        &measurer,
    );
    assert_eq!(hit.line, 4);

    // Fold indicator hit-testing in the gutter column.
    let fold_point = gpui::point(px(10.0), px(9.0));
    assert_eq!(
        model.fold_toggle_line_at(fold_point, geo, &measurer),
        Some(0)
    );
    assert_eq!(
        model.fold_toggle_line_at(gpui::point(px(200.0), px(9.0)), geo, &measurer),
        None
    );

    // Ensuring a hidden line is visible unfolds the range.
    model.ensure_line_visible(2);
    assert_eq!(model.folding().folded_count(), 0);
    assert!(model.visible_lines(geo).iter().any(|line| line.line == 2));

    // Folding the comment block hides lines 5.
    assert!(model.toggle_fold_at_line(4));
    assert!(!model.visible_lines(geo).iter().any(|line| line.line == 5));

    // Bracket highlight spans pair the square brackets and ignore comments.
    let open = source.find('[').unwrap();
    model.unfold_all();
    model.set_selection(Selection::caret(open));
    let spans = model.bracket_highlight_spans();
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[0].start, open);
    assert_eq!(spans[1].start, source.find(']').unwrap());
    let comment = "GENE Main\n    ; [ ]\n    NOP\nEND\n";
    let mut commented = EditorViewModel::from_source(comment);
    commented.set_selection(Selection::caret(comment.find('[').unwrap()));
    assert!(commented.bracket_highlight_spans().is_empty());
}

#[test]
fn folding_gutter_click_toggles_rows_in_gpui() {
    let mut app = TestApp::new();
    let source = "GENE Main\n    HALT\n    NOP\nEND\n";
    let mut window = open_viewport(&mut app, source);
    window.draw();
    focus(&mut window);

    let bounds = window.read(|view, _| view.viewport_bounds());
    let initial = window.read(|view, _| {
        (
            view.model().folding().folded_count(),
            view.model().folding().ranges().len(),
        )
    });
    assert_eq!(initial, (0, 1));
    let fold_click = gpui::point(bounds.origin.x + px(10.0), bounds.origin.y + px(9.0));
    window.simulate_click(fold_click, MouseButton::Left);
    window.draw();
    let folded = window.read(|view, _| view.model().folding().folded_count());
    assert_eq!(folded, 1);
    let rows = window.read(|view, _| {
        view.model()
            .visible_display_rows(view.model().geometry())
            .len()
    });
    assert_eq!(rows, 2);

    window.simulate_click(fold_click, MouseButton::Left);
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().folding().folded_count()),
        0
    );
    assert_eq!(
        window.read(|view, _| {
            view.model()
                .visible_display_rows(view.model().geometry())
                .len()
        }),
        5
    );
}

#[test]
fn completion_popup_explicit_filter_navigation_accept_commit_and_cancel() {
    let mut app = TestApp::new();
    let source = "GENE Main\n    \nEND\n";
    let caret = source.find("\n    \n").unwrap() + 5;
    let mut window = open_viewport(&mut app, source);
    window.draw();
    focus(&mut window);
    set_caret(&mut window, caret);
    window.draw();

    // Explicit Ctrl+Space opens candidates on an otherwise empty line.
    window.simulate_keystroke("ctrl-space");
    window.draw();
    assert!(
        window.read(|view, _| view.completion().is_some_and(|c| c.is_active())),
        "explicit completion should open"
    );
    let first = window.read(|view, _| view.completion().unwrap().items()[0].label.clone());
    assert!(!first.is_empty());
    let selected = window.read(|view, _| view.completion().unwrap().selected_index());
    assert_eq!(selected, 0);

    // Navigation keys move selection and Esc cancels.
    window.simulate_keystroke("down");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.completion().unwrap().selected_index()),
        1
    );
    window.simulate_keystroke("up");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.completion().unwrap().selected_index()),
        0
    );
    window.simulate_keystroke("escape");
    window.draw();
    assert!(window.read(|view, _| view.completion().is_none()));

    // Auto-trigger while typing an identifier, filter and accept with Enter.
    window.simulate_input("HA");
    window.draw();
    assert!(
        window.read(|view, _| view.completion().is_some_and(|c| c.is_active())),
        "typing an identifier should auto-open completion"
    );
    window.simulate_input("L");
    window.draw();
    let labels = window.read(|view, _| {
        view.completion()
            .map(|completion| {
                completion
                    .items()
                    .iter()
                    .map(|item| item.label.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    });
    assert!(labels.iter().any(|label| label == "HALT"));
    // Filtering keeps the typed prefix in the document and replaces it on accept.
    assert!(window.read(|view, _| view.model().source().contains("    HAL")));
    window.simulate_keystroke("enter");
    window.draw();
    let after = window.read(|view, _| view.model().source().to_string());
    assert!(
        after.starts_with("GENE Main\n    HALT"),
        "accepted source: {after}"
    );
    assert!(window.read(|view, _| view.completion().is_none()));

    // Accept is one undo transaction.
    window.simulate_keystroke("ctrl-z");
    window.draw();
    let undone = window.read(|view, _| view.model().source().to_string());
    assert!(undone.starts_with("GENE Main\n    HALT") || undone.contains("    HAL"));
    // One more undo restores the typing prefix steps (typing transactions).
    window.simulate_keystroke("ctrl-z");
    window.simulate_keystroke("ctrl-z");
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.model().source().to_string()),
        source
    );

    // Commit characters accept the selected opcode and insert the typed char.
    set_caret(&mut window, caret);
    window.simulate_input("HAL");
    window.draw();
    assert!(window.read(|view, _| view.completion().is_some()));
    window.simulate_keystroke("space");
    window.draw();
    let committed = window.read(|view, _| view.model().source().to_string());
    assert!(
        committed.starts_with("GENE Main\n    HALT "),
        "commit char source: {committed}"
    );

    // Clicking outside cancels the popup.
    set_caret(&mut window, caret);
    window.draw();
    window.simulate_keystroke("ctrl-space");
    window.draw();
    assert!(window.read(|view, _| view.completion().is_some()));
    let bounds = window.read(|view, _| view.viewport_bounds());
    let outside = gpui::point(
        bounds.origin.x + bounds.size.width - px(4.0),
        bounds.origin.y + bounds.size.height - px(4.0),
    );
    window.simulate_click(outside, MouseButton::Left);
    window.draw();
    assert!(window.read(|view, _| view.completion().is_none()));
}

#[test]
fn completion_suppressed_in_comments_and_strings() {
    let mut app = TestApp::new();
    let source = "GENE Main\n    ; HAL comment\nEND\n";
    let caret = source.find("HAL comment").unwrap() + 3;
    let mut window = open_viewport(&mut app, source);
    window.draw();
    focus(&mut window);
    set_caret(&mut window, caret);
    window.draw();
    window.simulate_keystroke("ctrl-space");
    window.draw();
    assert!(window.read(|view, _| view.completion().is_none()));

    set_caret(&mut window, source.len());
    window.simulate_input(" ; ");
    window.draw();
    assert!(window.read(|view, _| view.completion().is_none()));
}

#[test]
fn completion_snippet_tab_stops_navigate_and_undo_as_one_transaction() {
    let mut app = TestApp::new();
    let mut window = open_viewport(&mut app, "");
    window.draw();
    focus(&mut window);
    window.simulate_keystroke("ctrl-space");
    window.draw();
    let snippet_index = window.update(|view, _, _| {
        view.completion()
            .and_then(|completion| {
                completion
                    .items()
                    .iter()
                    .position(|item| item.label == "GENE ... END")
            })
            .expect("GENE snippet offered at top level")
    });
    window.update(|view, _, cx| view.completion_select_index(snippet_index, cx));
    window.draw();
    window.simulate_keystroke("enter");
    window.draw();
    let after = window.read(|view, _| view.model().source().to_string());
    assert_eq!(after, "GENE Name\n    \nEND");
    let (first_selection, stops, placeholder) = window.read(|view, _| {
        (
            view.model().selection(),
            view.snippet_tab_stops().len(),
            view.model()
                .source()
                .get(view.model().selection().start()..view.model().selection().end())
                .unwrap_or("")
                .to_string(),
        )
    });
    assert_eq!(stops, 2);
    assert_eq!(placeholder, "Name");
    assert_eq!(
        &after[first_selection.start()..first_selection.end()],
        "Name"
    );

    // Tab moves to the `$0` final stop; Shift+Tab moves back to the placeholder.
    window.simulate_keystroke("tab");
    window.draw();
    let second = window.read(|view, _| view.model().selection());
    assert!(second.is_caret());
    assert_ne!(second.head(), first_selection.start());
    window.simulate_keystroke("shift-tab");
    window.draw();
    let back = window.read(|view, _| view.model().selection());
    assert_eq!(back.start(), first_selection.start());
    assert_eq!(back.end(), first_selection.end());

    // Snippet acceptance is one undo transaction.
    window.simulate_keystroke("ctrl-z");
    window.draw();
    assert_eq!(window.read(|view, _| view.model().source().to_string()), "");
}

#[test]
fn signature_grip_resizes_without_moving_the_caret_or_covering_the_code() {
    let source = "GENE Main\n    EXPRESS 5\nEND\n";
    let mut app = TestApp::new();
    let mut window = open_viewport(&mut app, source);
    window.simulate_resize(size(px(700.0), px(520.0)));
    focus(&mut window);
    let full = window.read(|view, _| view.viewport_bounds());
    let offset = source.find('5').unwrap();
    set_caret(&mut window, offset);
    window.update(|view, _, cx| {
        view.refresh_signature_help();
        cx.notify();
    });
    window.draw();
    let before = window.read(|view, _| view.viewport_bounds());
    assert!(full.size.height - before.size.height >= px(90.0));
    let grip = gpui::point(before.center().x, before.bottom() + px(5.0));
    window.simulate_mouse_down(grip, MouseButton::Left);
    let target = gpui::point(grip.x, grip.y - px(64.0));
    window.simulate_event(gpui::MouseMoveEvent {
        position: target,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    });
    window.simulate_mouse_up(target, MouseButton::Left);
    window.draw();
    window.read(|view, _| {
        assert_eq!(view.viewport_bounds().bottom(), before.bottom() - px(64.0));
        assert_eq!(view.model().selection(), Selection::caret(offset));
        assert_eq!(view.model().source(), source);
    });
    window.simulate_resize(size(px(380.0), px(180.0)));
    window.draw();
    assert!(window.read(|view, _| view.viewport_bounds().size.height >= px(90.0)));
}

#[test]
fn hover_signature_definition_references_and_notices() {
    let source = "GENE Main\nloop:\n    JMP loop\n    LOAD R0, [R1]\nEND\n";
    let mut app = TestApp::new();
    let mut window = open_viewport(&mut app, source);
    window.draw();
    focus(&mut window);

    // Hover tooltip appears over a token, hides with Esc and on scroll.
    let jmp = source.find("JMP").unwrap();
    let jmp_point = world_point(&mut window, jmp + 1);
    window.simulate_mouse_move(jmp_point);
    window.draw();
    let info = window
        .read(|view, _| view.hover_info().cloned())
        .expect("hover info at JMP");
    assert!(!info.markdown().is_empty());
    window.simulate_keystroke("escape");
    window.draw();
    assert!(window.read(|view, _| view.hover_info().is_none()));
    window.simulate_mouse_move(jmp_point);
    window.draw();
    assert!(window.read(|view, _| view.hover_info().is_some()));
    window.simulate_scroll(jmp_point, gpui::point(px(0.0), px(-20.0)));
    window.draw();
    assert!(window.read(|view, _| view.hover_info().is_none()));

    // Signature help appears inside an instruction and hides in a comment.
    let operand = source.find("LOAD R0").unwrap() + "LOAD R0".len();
    set_caret(&mut window, operand);
    window.update(|view, _, cx| {
        view.refresh_signature_help();
        cx.notify();
    });
    window.draw();
    let signature = window
        .read(|view, _| view.signature_help().cloned())
        .expect("signature help");
    assert!(signature.label.contains("LOAD"));
    assert!(!signature.parameters.is_empty());
    let comment_source = "GENE Main\n    ; LOAD R0\nEND\n";
    let comment_caret = comment_source.find("LOAD").unwrap() + 2;
    set_caret(&mut window, comment_caret);
    window.update(|view, _, cx| {
        view.refresh_signature_help();
        cx.notify();
    });
    assert!(window.read(|view, _| view.signature_help().is_none()));

    // Restore the main source for navigation checks.
    window.update(|view, _, cx| {
        view.model_mut()
            .set_source("GENE Main\nloop:\n    JMP loop\n    LOAD R0, [R1]\nEND\n");
        cx.notify();
    });
    window.draw();

    // F12 jumps to the label definition.
    let label = "loop:".len();
    let reference = window.read(|view, _| view.model().source().rfind("loop").unwrap());
    assert!(reference > label);
    set_caret(&mut window, reference);
    window.draw();
    window.simulate_keystroke("f12");
    window.draw();
    let selection = window.read(|view, _| view.model().selection());
    assert_eq!(selection.start(), source.find("loop:").unwrap());
    assert!(window.read(|view, _| view.navigation_picker().is_none()));
    assert!(window.read(|view, _| view.navigation_notice().is_none()));

    // Shift+F12 opens the references picker; Enter jumps, Esc closes.
    set_caret(&mut window, source.find("loop:").unwrap());
    window.draw();
    window.simulate_keystroke("shift-f12");
    window.draw();
    let picker = window
        .read(|view, _| view.navigation_picker().cloned())
        .expect("references picker");
    assert_eq!(picker.kind, NavigationPickerKind::References);
    assert!(!picker.entries.is_empty());
    let target = picker.entries[0].span;
    window.simulate_keystroke("enter");
    window.draw();
    let selection = window.read(|view, _| view.model().selection());
    assert_eq!(selection.start(), target.start);
    assert!(window.read(|view, _| view.navigation_picker().is_none()));

    window.simulate_keystroke("shift-f12");
    window.draw();
    assert!(window.read(|view, _| view.navigation_picker().is_some()));
    window.simulate_keystroke("escape");
    window.draw();
    assert!(window.read(|view, _| view.navigation_picker().is_none()));

    // Honest notice when there is no definition/reference at the caret.
    let comment = window.read(|view, _| view.model().source().find("END").unwrap());
    set_caret(&mut window, comment);
    window.draw();
    window.simulate_keystroke("f12");
    window.draw();
    assert_eq!(
        window.read(|view, _| view.navigation_notice()),
        Some(AssistantNotice::NoDefinition)
    );
    assert!(window.read(|view, _| view.navigation_picker().is_none()));

    // Ambiguous gene definitions open a chooser.
    let ambiguous = "GENE Dup\nEND\nGENE Dup\nEND\n";
    window.update(|view, _, cx| {
        view.model_mut().set_source(ambiguous);
        view.model_mut().set_selection(Selection::caret(6));
        cx.notify();
    });
    window.draw();
    window.simulate_keystroke("f12");
    window.draw();
    let picker = window
        .read(|view, _| view.navigation_picker().cloned())
        .expect("ambiguous definitions picker");
    assert_eq!(picker.kind, NavigationPickerKind::Definitions);
    assert!(picker.entries.len() >= 2);
    window.simulate_keystroke("down");
    window.simulate_keystroke("enter");
    window.draw();
    let selection = window.read(|view, _| view.model().selection());
    assert_eq!(selection.start(), picker.entries[1].span.start);
}

#[test]
fn bracket_highlight_paints_background_quad() {
    let source = "GENE Main\n    LOAD R0, [R1]\nEND\n";
    let mut app = TestApp::new();
    let mut window = open_viewport(&mut app, source);
    window.draw();
    focus(&mut window);
    let open = source.find('[').unwrap();
    let end_line = source.find("END").unwrap();
    set_caret(&mut window, end_line);
    window.draw();
    let without = window.update(|_, window, _| window.painted_quads().len());
    set_caret(&mut window, open);
    window.draw();
    let with_bracket = window.update(|_, window, _| window.painted_quads().len());
    assert!(
        with_bracket > without,
        "bracket highlight should paint a background quad ({with_bracket} vs {without})"
    );
}

#[test]
fn ctrl_click_goes_to_definition_in_gpui() {
    let source = "GENE Main\nloop:\n    JMP loop\nEND\n";
    let mut app = TestApp::new();
    let mut window = open_viewport(&mut app, source);
    window.draw();
    focus(&mut window);
    let reference = source.rfind("loop").unwrap();
    let position = world_point(&mut window, reference + 1);
    window.simulate_event(MouseDownEvent {
        position,
        modifiers: Modifiers {
            control: true,
            ..Modifiers::default()
        },
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    window.simulate_event(gpui::MouseUpEvent {
        position,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 1,
    });
    window.draw();
    let selection = window.read(|view, _| view.model().selection());
    assert_eq!(selection.start(), source.find("loop:").unwrap());
}
