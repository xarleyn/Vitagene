use gpui::{Pixels, Point, px, size};
use vitagene_genome::OpcodeCategory;
use vitagene_genome_editor::Selection;
use vitagene_genome_editor::buffer::SelectionSet;
use vitagene_ui_editor::{
    EditorHit, EditorLanguage, EditorStrings, EditorTheme, EditorViewModel, EditorViewportGeometry,
    FixedAdvanceMeasurer, HighlightKind, StyledSpan, TokenKind,
};

fn fixed_measurer() -> FixedAdvanceMeasurer {
    FixedAdvanceMeasurer::new(px(10.0))
}

fn geometry(width: f32, height: f32) -> EditorViewportGeometry {
    EditorViewportGeometry::new(px(width), px(height))
}

fn span_kinds(spans: &[StyledSpan]) -> Vec<HighlightKind> {
    spans.iter().map(|span| span.kind).collect()
}

fn all_lines_geometry(model: &EditorViewModel) -> EditorViewportGeometry {
    let height = model.line_height() * model.line_count() as f32 + px(100.0);
    geometry(1200.0, height.as_f32())
}

const FULL_SOURCE: &str = "\
; top comment
CONST 1.5
NONCODING DEADBEEF
MUTATOR FIDELITY 0.5 CROSSOVER 1 WEIGHTS 1 1 1 1 1 1 1 1 1
GENE Demo PRIORITY 3 COST 0.25 WHEN ALL NUTRIENTS > 10 AND ACTIVE:0 == 1
loop:
    ADD R0, R1, R2
    CMP R0, R1
    JMP loop
    LOAD R0, [R1 + 2]
    SENSE NUTRIENTS -> R0
    SCAN NEAREST_DIST -> R0
    MOVE 1
    ABSORB NUTRIENTS, 5
    EMIT SIGNAL, R0
    ATTACH R1
    DIVIDE
    EXPRESS Demo
    REPAIR
    DIGEST R1
    INTEGRATE 0
    .word 0x1234
END
";

#[test]
fn golden_token_highlight_sequence() {
    let source = "GENE Demo\n    ADD R0, R1\nEND\n";
    let model = EditorViewModel::from_source(source);
    let geo = all_lines_geometry(&model);
    let spans = model.visible_styled_spans(geo);
    let kinds = span_kinds(&spans);
    assert_eq!(
        kinds,
        vec![
            HighlightKind::Keyword,
            HighlightKind::Identifier,
            HighlightKind::Mnemonic(OpcodeCategory::Arithmetic),
            HighlightKind::Register,
            HighlightKind::Punctuation,
            HighlightKind::Register,
            HighlightKind::Keyword,
        ]
    );
    let lines = model.visible_lines(geo);
    let line1 = lines.iter().find(|line| line.line == 1).unwrap();
    assert_eq!(line1.display_text.trim(), "ADD R0, R1");
    let texts: Vec<&str> = spans
        .iter()
        .filter(|span| span.line == 1)
        .map(|span| &line1.display_text[span.range.clone()])
        .collect();
    assert_eq!(texts, vec!["ADD", "R0", ",", "R1"]);
    assert_eq!(model.tab_width(), 4);
}

#[test]
fn highlights_every_token_kind_and_opcode_category() {
    let model = EditorViewModel::from_source(FULL_SOURCE);
    let geo = all_lines_geometry(&model);
    let spans = model.visible_styled_spans(geo);
    let kinds = span_kinds(&spans);

    for expected in [
        HighlightKind::Comment,
        HighlightKind::Keyword,
        HighlightKind::Directive,
        HighlightKind::Register,
        HighlightKind::Channel,
        HighlightKind::ScanChannel,
        HighlightKind::Number,
        HighlightKind::Label,
        HighlightKind::GeneActive,
        HighlightKind::Identifier,
        HighlightKind::Punctuation,
        HighlightKind::Comparator,
    ] {
        assert!(
            kinds.contains(&expected),
            "missing highlight kind {expected:?}"
        );
    }

    for category in [
        OpcodeCategory::Arithmetic,
        OpcodeCategory::Logic,
        OpcodeCategory::Control,
        OpcodeCategory::Memory,
        OpcodeCategory::Perception,
        OpcodeCategory::Movement,
        OpcodeCategory::Metabolism,
        OpcodeCategory::Signal,
        OpcodeCategory::Cooperation,
        OpcodeCategory::Reproduction,
        OpcodeCategory::Regulation,
        OpcodeCategory::Defense,
        OpcodeCategory::Attack,
        OpcodeCategory::Genetics,
    ] {
        assert!(
            kinds.contains(&HighlightKind::Mnemonic(category)),
            "missing mnemonic category {category:?}"
        );
    }

    // Directives: CONST/NONCODING/MUTATOR and .word map to Directive.
    let first_line_spans: Vec<StyledSpan> = spans
        .iter()
        .filter(|span| span.line == 1)
        .cloned()
        .collect();
    assert_eq!(
        first_line_spans
            .iter()
            .map(|span| span.kind)
            .collect::<Vec<_>>(),
        vec![HighlightKind::Directive, HighlightKind::Number]
    );

    // THEME: every kind resolves to a distinct palette style for its class.
    let theme = EditorTheme::default();
    assert_eq!(
        theme.token_style(HighlightKind::Comment),
        theme.tokens.comment
    );
    assert_eq!(
        theme.token_style(HighlightKind::Keyword),
        theme.tokens.keyword
    );
    assert_eq!(
        theme.token_style(HighlightKind::Directive),
        theme.tokens.directive
    );
    assert_eq!(
        theme.token_style(HighlightKind::Mnemonic(OpcodeCategory::Arithmetic)),
        theme.tokens.mnemonics.arithmetic
    );
    assert_eq!(
        theme.token_style(HighlightKind::Mnemonic(OpcodeCategory::Attack)),
        theme.tokens.mnemonics.attack
    );
    assert_eq!(
        theme.token_style(HighlightKind::Unknown),
        theme.tokens.unknown
    );
    assert_eq!(theme.tokens.comment.font_style, gpui::FontStyle::Italic);
    assert_eq!(theme.tokens.keyword.weight, gpui::FontWeight::BOLD);
    assert_ne!(
        theme.tokens.mnemonics.arithmetic.color,
        theme.tokens.mnemonics.genetics.color
    );

    // Raw lexer classification never invents a local opcode table.
    assert_eq!(
        vitagene_ui_editor::classify_token(TokenKind::Mnemonic, "ADD"),
        Some(HighlightKind::Mnemonic(OpcodeCategory::Arithmetic))
    );
    assert_eq!(
        vitagene_ui_editor::classify_token(TokenKind::Register, "R15"),
        Some(HighlightKind::Register)
    );
    assert_eq!(
        vitagene_ui_editor::classify_token(TokenKind::Register, "R16"),
        Some(HighlightKind::Unknown)
    );
    assert_eq!(
        vitagene_ui_editor::classify_token(TokenKind::Keyword, "CONST"),
        Some(HighlightKind::Directive)
    );
    assert_eq!(
        vitagene_ui_editor::classify_token(TokenKind::Keyword, "GENE"),
        Some(HighlightKind::Keyword)
    );
    assert_eq!(
        vitagene_ui_editor::classify_token(TokenKind::Whitespace, " "),
        None
    );
    assert_eq!(vitagene_ui_editor::classify_token(TokenKind::Eof, ""), None);
}

#[test]
fn unknown_and_invalid_tokens_are_highlighted_as_unknown() {
    let model = EditorViewModel::from_source("GENE G\n    ADD R99, @\nEND\n");
    let geo = all_lines_geometry(&model);
    let spans = model.visible_styled_spans(geo);
    let unknown: Vec<&StyledSpan> = spans
        .iter()
        .filter(|span| span.kind == HighlightKind::Unknown)
        .collect();
    assert_eq!(unknown.len(), 2);
    let lines = model.visible_lines(geo);
    let line = lines.iter().find(|line| line.line == 1).unwrap();
    let texts: Vec<&str> = unknown
        .iter()
        .map(|span| &line.display_text[span.range.clone()])
        .collect();
    assert_eq!(texts, vec!["R99", "@"]);
    assert!(!model.diagnostics().is_empty());
}

#[test]
fn en_ru_strings_and_cyrillic_source_do_not_break_highlighting() {
    let en = EditorStrings::for_language(EditorLanguage::En);
    let ru = EditorStrings::for_language(EditorLanguage::Ru);
    assert!(!en.legend_title.is_empty());
    assert!(!ru.legend_title.is_empty());
    assert_ne!(en.error, ru.error);
    assert_ne!(en.warning, ru.warning);
    assert_ne!(en.quick_fix, ru.quick_fix);

    let source = "GENE Тест\nметка:\n    ADD R0, R1, R2 ; привет 😀\nEND\n";
    let model = EditorViewModel::from_source(source);
    let geo = all_lines_geometry(&model);
    let spans = model.visible_styled_spans(geo);
    let lines = model.visible_lines(geo);

    let label_span = spans
        .iter()
        .find(|span| span.kind == HighlightKind::Label)
        .expect("cyrillic label highlighted");
    assert_eq!(
        &lines
            .iter()
            .find(|line| line.line == label_span.line)
            .unwrap()
            .display_text[label_span.range.clone()],
        "метка:"
    );
    let comment_span = spans
        .iter()
        .find(|span| span.kind == HighlightKind::Comment)
        .expect("cyrillic comment highlighted");
    let comment_line = lines
        .iter()
        .find(|line| line.line == comment_span.line)
        .unwrap();
    assert!(comment_line.display_text[comment_span.range.clone()].contains("привет 😀"));
}

#[test]
fn diagnostics_map_to_gutter_markers_and_underlines() {
    let warning_source = "GENE Risk\n    .word 0xFC000000\nEND\n";
    let warning_model = EditorViewModel::from_source(warning_source);
    let geo = all_lines_geometry(&warning_model);
    let markers = warning_model.gutter_markers(geo);
    assert_eq!(markers.len(), 1);
    assert_eq!(markers[0].line, 1);
    assert_eq!(
        markers[0].severity,
        vitagene_ui_editor::DiagnosticSeverity::Warning
    );
    assert_eq!(markers[0].glyph, "⚠");
    assert!(!markers[0].quick_fix);
    assert!(!warning_model.visible_diagnostics(geo).is_empty());

    let error_source = "GENE Broken\n    ADD R0, R1\nEND\n";
    let error_model = EditorViewModel::from_source(error_source);
    let geo = all_lines_geometry(&error_model);
    let markers = error_model.gutter_markers(geo);
    assert!(!markers.is_empty());
    assert!(markers.iter().any(|marker| {
        marker.severity == vitagene_ui_editor::DiagnosticSeverity::Error
            && marker.glyph == "✕"
            && !marker.glyph.is_empty()
    }));
    assert!(!error_model.visible_diagnostics(geo).is_empty());

    let theme = EditorTheme::default();
    assert_eq!(
        theme.marker_glyph(vitagene_ui_editor::DiagnosticSeverity::Error),
        "✕"
    );
    assert_eq!(
        theme.marker_glyph(vitagene_ui_editor::DiagnosticSeverity::Warning),
        "⚠"
    );
    assert_eq!(
        theme.marker_glyph(vitagene_ui_editor::DiagnosticSeverity::Info),
        "✎"
    );
    assert_eq!(
        theme.diagnostic_underline(vitagene_ui_editor::DiagnosticSeverity::Error),
        vitagene_ui_editor::DiagnosticUnderline::Wavy
    );
    assert_eq!(
        theme.diagnostic_underline(vitagene_ui_editor::DiagnosticSeverity::Warning),
        vitagene_ui_editor::DiagnosticUnderline::Dashed
    );
    assert_eq!(
        theme.diagnostic_underline(vitagene_ui_editor::DiagnosticSeverity::Info),
        vitagene_ui_editor::DiagnosticUnderline::Solid
    );

    // Scroll-to-diagnostic brings its line into view.
    let broken = format!("{}\nGENE Bad\n    ADD R0, R1\nEND\n", "HALT\n".repeat(100));
    let mut model = EditorViewModel::from_source(broken);
    model.set_viewport_size(size(px(800.0), px(180.0)));
    let index = model
        .diagnostics()
        .iter()
        .position(|diagnostic| diagnostic.span.start > 400)
        .expect("later diagnostic");
    assert!(model.scroll_to_diagnostic(index));
    let visible = model.visible_line_range(model.geometry());
    let diagnostic_line = model
        .cst()
        .line_index()
        .line_index_of_offset(model.diagnostics()[index].span.start);
    assert!(visible.contains(&diagnostic_line));
    assert!(!model.scroll_to_diagnostic(usize::MAX));
}

#[test]
fn virtualization_only_expands_visible_lines_for_4096_lines() {
    let mut lines = Vec::with_capacity(4096);
    lines.push("GENE Big".to_string());
    for _ in 0..4094 {
        lines.push("    ADD R0, R1, R2".to_string());
    }
    lines.push("END".to_string());
    let source = lines.join("\n");
    let mut model = EditorViewModel::from_source(source);
    assert_eq!(model.line_count(), 4096);
    assert!(model.line_count() > 160);

    model.set_viewport_size(size(px(800.0), px(20.0 * 18.0)));
    let geo = model.geometry();
    let range = model.visible_line_range(geo);
    assert!(range.len() <= 20, "visible window too large: {range:?}");
    assert!(range.contains(&0));

    let lines = model.visible_lines(geo);
    assert_eq!(lines.len(), range.len());
    assert!(lines.iter().all(|line| range.contains(&line.line)));
    let spans = model.visible_styled_spans(geo);
    assert!(!spans.is_empty());
    assert!(
        spans.iter().all(|span| range.contains(&span.line)),
        "hidden lines must not be highlighted"
    );
    assert_eq!(model.visible_diagnostics(geo).len(), 0);

    // Scroll to the far end: window changes and hidden lines stay hidden.
    model.scroll_to_line(3500);
    let range = model.visible_line_range(model.geometry());
    assert!(range.contains(&3500));
    assert!(!range.contains(&0));
    assert!(range.len() <= 20);
    let spans = model.visible_styled_spans(model.geometry());
    assert!(spans.iter().all(|span| range.contains(&span.line)));
    assert!(spans.iter().any(|span| span.line == 3500));

    // Pure geometry scroll offset changes the window too.
    let scrolled = model.geometry().with_scroll_top(px(20.0 * 18.0) + px(1.0));
    let range_from_geometry = model.visible_line_range(scrolled);
    assert!(range_from_geometry.contains(&20));

    // More than 160 lines are available without any 160-line cap.
    let many = (0..200)
        .map(|index| format!("line_{index}: HALT"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut model = EditorViewModel::from_source(many);
    assert_eq!(model.line_count(), 200);
    model.set_viewport_size(size(px(800.0), px(180.0)));
    let range = model.visible_line_range(model.geometry());
    assert_eq!(range, 0..10);
    model.scroll_to_line(190);
    let range = model.visible_line_range(model.geometry());
    assert!(range.contains(&190));
    assert_eq!(range.len(), 10);
}

#[test]
fn hit_testing_accounts_for_tabs_unicode_scroll_and_gutter() {
    let measurer = fixed_measurer();
    let source = "A\tB\nЖ😀 тест\nplain\n";
    let mut model = EditorViewModel::from_source(source);
    model.set_viewport_size(size(px(600.0), px(54.0)));
    let geo = model.geometry();
    let text_x = model.text_origin_x(&measurer);
    let line_height = model.line_height();
    assert_eq!(line_height, px(18.0));

    // Line 0 display text expands the tab to 3 spaces (width 4 from column 1).
    let lines = model.visible_lines(geo);
    assert_eq!(lines[0].display_text, "A   B");

    let hit_at =
        |model: &EditorViewModel, geo: EditorViewportGeometry, x: Pixels, y: Pixels| -> EditorHit {
            model.hit_test(Point { x, y }, geo, &measurer)
        };

    // Click after A (before tab) maps to source offset 1.
    let hit = hit_at(&model, geo, text_x + px(10.0), px(1.0));
    assert_eq!(hit.line, 0);
    assert_eq!(hit.byte_offset, 1);
    assert_eq!(hit.byte_column, 1);
    assert_eq!(hit.utf16_column, 1);

    // Click at the end of the expanded tab maps after the tab (source byte 2).
    let hit = hit_at(&model, geo, text_x + px(40.0), px(1.0));
    assert_eq!(hit.byte_offset, 2);
    assert_eq!(hit.char_column, 2);

    // Click in the gutter clamps to line start.
    let hit = hit_at(&model, geo, px(0.0), px(1.0));
    assert_eq!(hit.line, 0);
    assert_eq!(hit.byte_offset, 0);

    // Unicode line: emoji is 2 UTF-16 units, 4 UTF-8 bytes, one scalar column.
    let line1_y = line_height + px(1.0);
    let hit = hit_at(&model, geo, text_x + px(20.0), line1_y);
    assert_eq!(hit.line, 1);
    // Line 1 starts at byte 4 ("A\tB\n"); "Ж😀" is 6 bytes.
    assert_eq!(hit.byte_offset, 10);
    assert_eq!(hit.byte_column, 6);
    assert_eq!(hit.char_column, 2);
    assert_eq!(hit.utf16_column, 3);
    let prefix = &source[4..hit.byte_offset];
    assert_eq!(prefix, "Ж😀");

    // Scroll down one row: same local y now hits line 1.
    let scrolled = geo.with_scroll_top(px(18.0));
    let hit = hit_at(&model, scrolled, text_x, px(1.0));
    assert_eq!(hit.line, 1);
    assert_eq!(hit.byte_offset, 4);

    // Offset -> point -> hit round-trip for every char boundary.
    for line in 0..model.line_count() {
        let bounds = model
            .cst()
            .line_index()
            .line_content_span(line + 1)
            .unwrap();
        let mut offset = bounds.start;
        loop {
            let point = model.offset_to_point(offset, geo, &measurer);
            assert_eq!(point.byte_offset, offset);
            let hit = hit_at(&model, geo, point.x, point.y + line_height / 2.0);
            assert_eq!(
                hit.byte_offset, offset,
                "round-trip failed for line {line} offset {offset}"
            );
            if offset >= bounds.end {
                break;
            }
            offset = model.document().buffer().next_code_point_boundary(offset);
        }
    }
}

#[test]
fn scroll_into_view_keeps_cursor_visible() {
    let mut model = EditorViewModel::from_source(
        (0..100)
            .map(|index| format!("line_{index}: HALT"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    model.set_viewport_size(size(px(500.0), px(180.0)));
    assert_eq!(model.visible_line_range(model.geometry()), 0..10);

    // Cursor far down: scrolling down minimally.
    let last_line_start = model.document().buffer().line_range(99).unwrap().start;
    model.set_selection(Selection::caret(last_line_start));
    model.scroll_into_view(last_line_start);
    assert!(model.visible_line_range(model.geometry()).contains(&99));
    assert!(model.scroll_top() > px(0.0));

    // Cursor back at the top: scroll up minimally.
    model.set_selection(Selection::caret(0));
    model.scroll_into_view(0);
    assert_eq!(model.visible_line_range(model.geometry()), 0..10);
    assert_eq!(model.scroll_top(), px(0.0));

    // Scroll clamping at both ends.
    model.set_scroll_top(px(1_000_000.0));
    assert_eq!(model.scroll_top(), model.max_scroll_top());
    model.set_scroll_top(px(-100.0));
    assert_eq!(model.scroll_top(), px(0.0));
}

#[test]
fn ui_scale_changes_metrics_and_visible_window() {
    let mut model = EditorViewModel::from_source("HALT\nHALT\nHALT\nHALT\n");
    model.set_viewport_size(size(px(400.0), px(36.0)));
    assert_eq!(model.line_height(), px(18.0));
    assert_eq!(model.font_size(), px(12.0));
    assert_eq!(model.visible_line_range(model.geometry()), 0..2);

    let theme = EditorTheme {
        ui_scale: 2.0,
        ..EditorTheme::default()
    };
    model.set_theme(theme);
    assert_eq!(model.line_height(), px(36.0));
    assert_eq!(model.font_size(), px(24.0));
    assert_eq!(model.visible_line_range(model.geometry()), 0..1);
    let measurer = FixedAdvanceMeasurer::new(px(10.0));
    let hit = model.hit_test(
        Point {
            x: model.text_origin_x(&measurer),
            y: px(37.0),
        },
        model.geometry(),
        &measurer,
    );
    assert_eq!(hit.line, 1);

    // Out-of-range scale factors are clamped and still deterministic.
    let theme = EditorTheme {
        ui_scale: 100.0,
        ..EditorTheme::default()
    };
    model.set_theme(theme);
    assert_eq!(model.line_height(), px(18.0 * 3.0));
}

#[test]
fn selection_operations_sync_with_editor_core() {
    let mut model = EditorViewModel::from_source("GENE G\n    ADD R0, R1\nEND\n");
    let selection = model.click_at(6);
    assert_eq!(selection.head(), 6);
    assert_eq!(model.selection().head(), 6);
    assert_eq!(model.document().selection().head(), 6);

    let primary = Selection::new(0, 4);
    let mut set = SelectionSet::new(primary);
    set.add(Selection::new(5, 9));
    model.set_selection_set(set.clone());
    assert_eq!(model.selection_set().primary(), primary);
    assert_eq!(model.selection_set().secondary().len(), 1);
    assert_eq!(model.document().selection(), primary);

    model.set_selection(Selection::caret(0));
    let selection = model.move_cursor(vitagene_ui_editor::CursorMotion::LineEnd, false, 1);
    assert_eq!(selection.head(), model.document().buffer().line_end(0));

    let word = model.double_click_at(12);
    assert!(!word.span().is_empty());
    let before = model
        .document()
        .buffer()
        .offset_to_position(model.selection().head())
        .unwrap();
    let moved = model.move_cursor(vitagene_ui_editor::CursorMotion::Down, false, 1);
    let after = model
        .document()
        .buffer()
        .offset_to_position(moved.head())
        .unwrap();
    assert_eq!(after.line, before.line + 1);
    // Preferred UTF-16 column is clamped to the shorter target line ("END").
    assert_eq!(after.column_utf16, 3);
}

#[test]
fn model_is_deterministic() {
    let geo = geometry(900.0, 500.0);
    let measurer = fixed_measurer();
    let mut a = EditorViewModel::from_source(FULL_SOURCE);
    let mut b = EditorViewModel::from_source(FULL_SOURCE);
    a.set_tab_width(2);
    b.set_tab_width(2);
    assert_eq!(a.visible_lines(geo), b.visible_lines(geo));
    assert_eq!(a.visible_styled_spans(geo), b.visible_styled_spans(geo));
    assert_eq!(a.diagnostics(), b.diagnostics());
    assert_eq!(a.gutter_markers(geo), b.gutter_markers(geo));
    let point = a.offset_to_point(15, geo, &measurer);
    assert_eq!(point, b.offset_to_point(15, geo, &measurer));
    assert_eq!(
        a.hit_test(
            Point {
                x: point.x,
                y: point.y + px(2.0)
            },
            geo,
            &measurer
        ),
        b.hit_test(
            Point {
                x: point.x,
                y: point.y + px(2.0)
            },
            geo,
            &measurer
        )
    );

    // Tab width is configurable and affects display text.
    a.set_tab_width(2);
    let lines = a.visible_lines(all_lines_geometry(&a));
    let tabbed = EditorViewModel::from_source("A\tB\n");
    let tabbed_geo = all_lines_geometry(&tabbed);
    assert!(lines.iter().all(|line| !line.display_text.contains('\t')));
    assert!(!tabbed.visible_lines(tabbed_geo).is_empty());
    let mut tabbed = tabbed;
    assert_eq!(tabbed.visible_lines(tabbed_geo)[0].display_text, "A   B");
    tabbed.set_tab_width(2);
    assert_eq!(tabbed.visible_lines(tabbed_geo)[0].display_text, "A B");
    tabbed.set_tab_width(8);
    assert_eq!(
        tabbed.visible_lines(tabbed_geo)[0].display_text,
        "A       B"
    );
}
