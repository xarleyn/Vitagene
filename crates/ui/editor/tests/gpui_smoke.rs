use std::time::Duration;

use gpui::{MouseButton, TestApp, TestAppWindow, point, px, size};
use vitagene_genome_editor::buffer::SelectionSet;
use vitagene_genome_editor::{EditorDocument, Selection};
use vitagene_ui_editor::{
    EditorViewModel, EditorViewShell, EditorViewport, EditorViewportGeometry, GpuiTextMeasurer,
};

fn open_viewport(app: &mut TestApp, source: &str) -> TestAppWindow<EditorViewport> {
    let model = EditorViewModel::from_source(source);
    app.open_window(move |_, cx| EditorViewport::new(model, cx))
}

fn redraw_with_notify(window: &mut TestAppWindow<EditorViewport>) {
    window.update(|_, _, cx| cx.notify());
    window.draw();
}

#[test]
fn viewport_renders_scrolls_hit_tests_and_tracks_scale() {
    let mut app = TestApp::new();
    let source = format!("GENE Demo\n{}END\n", "    ADD R0, R1, R2\n".repeat(60));
    let mut window = open_viewport(&mut app, &source);
    window.draw();
    redraw_with_notify(&mut window);

    let bounds = window.read(|view, _| view.viewport_bounds());
    assert!(bounds.size.width > px(0.0));
    assert!(bounds.size.height > px(0.0));
    let geometry = window.read(|view, _| view.model().geometry());
    assert_eq!(geometry.width, bounds.size.width);
    assert_eq!(geometry.height, bounds.size.height);

    // Click on the first line using real GPUI shaped-text metrics.
    let click_position = window.update(|view, window, _cx| {
        let measurer = GpuiTextMeasurer::new(
            window.text_system(),
            view.model().theme().font_family.clone(),
        );
        let geometry = view.model().geometry();
        let editor_point = view.model().offset_to_point(5, geometry, &measurer);
        let bounds = view.viewport_bounds();
        point(
            bounds.origin.x + editor_point.x,
            bounds.origin.y + editor_point.y + view.model().line_height() / 2.0,
        )
    });
    window.simulate_click(click_position, MouseButton::Left);
    let selection = window.read(|view, _| view.model().selection());
    assert_eq!(selection.head(), 5);

    // Mouse wheel down increases scroll_top and changes the visible window.
    let before_range =
        window.read(|view, _| view.model().visible_line_range(view.model().geometry()));
    let scroll_position = point(
        bounds.origin.x + bounds.size.width / 2.0,
        bounds.origin.y + bounds.size.height / 2.0,
    );
    window.simulate_scroll(scroll_position, point(px(0.0), px(-90.0)));
    let scroll_top = window.read(|view, _| view.model().scroll_top());
    assert!(scroll_top > px(0.0));
    let after_range =
        window.read(|view, _| view.model().visible_line_range(view.model().geometry()));
    assert_ne!(before_range, after_range);
    redraw_with_notify(&mut window);

    // Resize is picked up during layout/prepaint; a redraw keeps rendering.
    let old_height = bounds.size.height;
    window.simulate_resize(size(px(640.0), px(240.0)));
    // In GPUI 0.3.0 `TestAppWindow::simulate_resize` holds the app borrow while
    // invoking the platform callback, so the async bounds_changed callback is
    // skipped; notify the window explicitly after the test resize.
    window.update(|_, window, cx| window.bounds_changed(cx));
    redraw_with_notify(&mut window);
    let resized = window.read(|view, _| view.viewport_bounds());
    let window_viewport = window.update(|_, window, _| window.viewport_size());
    assert!(
        resized.size.width > px(0.0) && resized.size.width <= px(640.0),
        "resized bounds: {resized:?}, window viewport: {window_viewport:?}, old height: {old_height:?}"
    );
    assert!(resized.size.height > px(0.0));
    assert!(resized.size.height <= old_height.max(px(240.0)));

    // UI scale changes model metrics deterministically.
    window.update(|view, _window, cx| {
        let mut theme = view.model().theme().clone();
        theme.ui_scale = 2.0;
        view.model_mut().set_theme(theme);
        cx.notify();
    });
    let scaled = window.read(|view, _| (view.model().line_height(), view.model().font_size()));
    assert_eq!(scaled, (px(36.0), px(24.0)));
    redraw_with_notify(&mut window);

    // DPR change is reflected by the window and stored on the model.
    window.simulate_scale_factor_change(1.5);
    redraw_with_notify(&mut window);
    let scale_factor = window.read(|view, _| view.model().scale_factor());
    assert!((scale_factor - 1.5).abs() < 1.0e-6);

    // Multi-range selection can be rendered without panics.
    window.update(|view, _window, cx| {
        let mut set = SelectionSet::new(Selection::new(0, 4));
        set.add(Selection::new(5, 9));
        view.model_mut().set_selection_set(set);
        cx.notify();
    });
    redraw_with_notify(&mut window);
    assert_eq!(window.read(|view, _| view.model().selection_set().len()), 2);
}

#[test]
fn viewport_paints_tokens_markers_and_underlines() {
    let mut app = TestApp::new();
    let source = "GENE Broken\n    ADD R0, R1 @\nEND\n";
    let mut window = open_viewport(&mut app, source);
    window.draw();
    let (quads, underlines) = window.update(|_, window, _| {
        (
            window.painted_quads().len(),
            window.painted_underlines().len(),
        )
    });
    assert!(
        quads > 0,
        "viewport should paint background/gutter/selection quads"
    );
    assert!(
        underlines > 0,
        "error diagnostics should paint at least one wavy underline"
    );
}

#[test]
fn reduced_motion_keeps_cursor_visible_and_blink_toggles_otherwise() {
    let mut app = TestApp::new();
    app.update(|cx| cx.set_reduce_motion(true));
    let source = "GENE Demo\n    HALT\nEND\n";
    let mut window = open_viewport(&mut app, source);
    window.draw();
    assert!(window.read(|view, _| view.cursor_blink_visible()));

    app.advance_clock(Duration::from_millis(600));
    app.run_until_parked();
    window.update(|_, _, cx| cx.notify());
    assert!(
        window.read(|view, _| view.cursor_blink_visible()),
        "reduced motion must not hide the caret"
    );

    app.update(|cx| cx.set_reduce_motion(false));
    app.advance_clock(Duration::from_millis(600));
    app.run_until_parked();
    window.update(|_, _, cx| cx.notify());
    assert!(
        !window.read(|view, _| view.cursor_blink_visible()),
        "blink task should toggle once the clock advances"
    );

    app.advance_clock(Duration::from_millis(600));
    app.run_until_parked();
    window.update(|_, _, cx| cx.notify());
    assert!(window.read(|view, _| view.cursor_blink_visible()));
}

#[test]
fn view_shell_compatibility_wrapper_renders() {
    let mut app = TestApp::new();
    let mut window = app.open_window(|_, _| {
        EditorViewShell::with_document(EditorDocument::new("GENE Compat\n    HALT\nEND\n"))
    });
    window.draw();
    window.update(|_, _, cx| cx.notify());
    window.draw();
    let document = window.read(|shell, _| shell.document().map(|doc| doc.source().to_string()));
    assert_eq!(document.as_deref(), Some("GENE Compat\n    HALT\nEND\n"));
}

#[test]
fn viewport_paints_only_visible_rows_for_4096_lines() {
    let mut app = TestApp::new();
    let mut lines = Vec::with_capacity(4096);
    lines.push("GENE Big".to_string());
    for _ in 0..4094 {
        lines.push("    ADD R0, R1, R2".to_string());
    }
    lines.push("END".to_string());
    let source = lines.join("\n");
    let mut window = open_viewport(&mut app, &source);
    window.draw();
    redraw_with_notify(&mut window);
    let (line_count, range, paint_quads) = window.update(|view, window, _| {
        (
            view.model().line_count(),
            view.model().visible_line_range(view.model().geometry()),
            window.painted_quads().len(),
        )
    });
    assert_eq!(line_count, 4096);
    let rows = (window.read(|view, _| view.viewport_bounds().size.height)
        / window.read(|view, _| view.model().line_height()))
    .ceil() as usize
        + 1;
    assert!(range.len() <= rows);
    assert!(
        paint_quads < 200,
        "only visible rows should be painted, got {paint_quads} quads"
    );
}

#[test]
fn viewport_exposes_geometry_for_desktop_integration() {
    // Pure geometry value can be constructed by desktop/tests without a window.
    let geometry = EditorViewportGeometry::new(px(900.0), px(600.0)).with_scroll_top(px(36.0));
    assert_eq!(geometry.height, px(600.0));
    assert_eq!(geometry.scroll_top, px(36.0));
    let model = EditorViewModel::default();
    assert_eq!(model.line_count(), 1);
    assert_eq!(model.visible_line_range(geometry), 0..1);
}
