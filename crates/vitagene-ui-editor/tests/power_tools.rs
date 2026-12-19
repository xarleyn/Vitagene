//! VIT-131 UI-model tests: Find/Replace bar, Outline panel model, folding
//! viewport projection, command descriptors and minimal GPUI panel smoke.

use std::collections::BTreeSet;

use gpui::{TestApp, px, size};
use vitagene_genome_editor::navigation::find::FindOptions;
use vitagene_genome_editor::navigation::{OutlineFilter, OutlineSymbolKind};
use vitagene_genome_editor::{EditorDocument, Selection};
use vitagene_ui_editor::{
    CommandKind, EditorLanguage, EditorViewModel, EditorViewportGeometry, FIND_BAR_HEIGHT_PX,
    FindBar, FindReplaceModel, FindStatus, FoldingProjection, OutlinePanel, OutlinePanelModel,
    POWER_TOOLS_COMMANDS, bracket_highlight_for_offset, bracket_match_for_offset, command_by_id,
    commands_of_kind, power_tools_commands, reveal_outline_target_in_view_model,
};

const FIND_SOURCE: &str = "GENE Demo\n    HALT\n    HALT\nEND\n";

fn offset_of(source: &str, needle: &str) -> usize {
    source.find(needle).expect("needle in source")
}

#[test]
fn find_replace_model_options_status_and_navigation() {
    let mut model = FindReplaceModel::new();
    assert_eq!(model.status(), FindStatus::Idle);
    assert!(model.status_text(EditorLanguage::En).is_empty());
    assert!(model.status_text(EditorLanguage::Ru).is_empty());
    assert_eq!(model.refresh(FIND_SOURCE, 0), 0);

    model.set_query("HALT");
    let count = model.refresh(FIND_SOURCE, 0);
    assert_eq!(count, 2);
    assert_eq!(model.match_count(), 2);
    assert_eq!(model.current_index(), Some(0));
    assert_eq!(model.status(), FindStatus::Match { index: 0, count: 2 });
    assert_eq!(model.status_text(EditorLanguage::En), "1 of 2 matches");
    assert_eq!(model.status_text(EditorLanguage::Ru), "1 из 2 совпадений");
    let first = model.current_match().expect("first match");
    assert_eq!(&FIND_SOURCE[first.span.start..first.span.end], "HALT");
    assert_eq!(
        model.current_selection(),
        Some(Selection::new(first.span.start, first.span.end))
    );

    // Next/previous with wrap and cached stepping.
    let next = model.next(FIND_SOURCE, first.span.end).expect("next match");
    assert!(next.span.start > first.span.start);
    assert_eq!(model.current_index(), Some(1));
    assert_eq!(model.status_text(EditorLanguage::En), "2 of 2 matches");
    let previous = model
        .previous(FIND_SOURCE, next.span.start)
        .expect("previous match");
    assert_eq!(previous.span, first.span);
    assert_eq!(
        model.previous(FIND_SOURCE, 0).map(|found| found.span),
        Some(next.span)
    );
    let wrapped_next = model.step_next().expect("step next wraps");
    assert_eq!(wrapped_next.span, first.span);
    let wrapped_previous = model.step_previous().expect("step previous wraps");
    assert_eq!(wrapped_previous.span, next.span);

    // No matches status is localized.
    model.set_query("ZZZ");
    assert_eq!(model.match_count(), 0);
    assert_eq!(model.refresh(FIND_SOURCE, 0), 0);
    assert_eq!(model.status(), FindStatus::NoMatches);
    assert_eq!(model.status_text(EditorLanguage::En), "No matches");
    assert_eq!(model.status_text(EditorLanguage::Ru), "Нет совпадений");

    // Case and whole-word options invalidate and recompute.
    model.set_query("halt");
    assert_eq!(model.refresh(FIND_SOURCE, 0), 2);
    model.set_case_sensitive(true);
    assert_eq!(model.match_count(), 0);
    assert_eq!(model.refresh(FIND_SOURCE, 0), 0);
    model.set_case_sensitive(false);
    assert_eq!(model.refresh(FIND_SOURCE, 0), 2);
    let word_source = "HALT HALTED\n";
    model.set_query("HALT");
    model.set_whole_word(true);
    assert_eq!(model.refresh(word_source, 0), 1);
    model.toggle_whole_word();
    assert_eq!(model.refresh(word_source, 0), 2);

    // Replace mode flag.
    assert!(!model.replace_mode());
    assert!(model.toggle_replace_mode());
    assert!(model.replace_mode());
    model.set_replace_mode(false);
    assert!(!model.replace_mode());

    // Determinism.
    let mut other = FindReplaceModel::new();
    other.set_query("HALT");
    let a = model.refresh(FIND_SOURCE, 0);
    let b = other.refresh(FIND_SOURCE, 0);
    assert_eq!(a, b);
    assert_eq!(model.matches(), other.matches());
}

#[test]
fn find_replace_model_applies_one_transaction_replacement() {
    let mut document = EditorDocument::new(FIND_SOURCE);
    let mut model = FindReplaceModel::new();
    model.set_query("HALT");
    model.set_replace_text("NOP");
    model.set_options(FindOptions::default().with_case_sensitive(true));

    let selection = model
        .select_current_in_document(&mut document, 0)
        .expect("select first match");
    assert_eq!(&FIND_SOURCE[selection.start()..selection.end()], "HALT");
    assert_eq!(document.selection(), selection);

    let first = model.replace_current(&mut document);
    assert!(first.changed);
    assert_eq!(first.replaced, 1);
    assert_eq!(document.source(), "GENE Demo\n    NOP\n    HALT\nEND\n");
    let second = model.replace_current(&mut document);
    assert!(second.changed);
    assert_eq!(second.replaced, 1);
    assert_eq!(document.source(), "GENE Demo\n    NOP\n    NOP\nEND\n");
    assert!(document.undo());
    assert_eq!(document.source(), "GENE Demo\n    NOP\n    HALT\nEND\n");
    assert!(document.undo());
    assert_eq!(document.source(), FIND_SOURCE);
    assert!(document.redo());
    assert_eq!(document.source(), "GENE Demo\n    NOP\n    HALT\nEND\n");

    // Replace all is one undo transaction.
    let mut all_document = EditorDocument::new(FIND_SOURCE);
    let mut all_model = FindReplaceModel::new();
    all_model.set_query("HALT");
    all_model.set_replace_text("X");
    all_model.refresh(FIND_SOURCE, 0);
    let result = all_model.replace_all(&mut all_document);
    assert!(result.changed);
    assert_eq!(result.replaced, 2);
    assert_eq!(all_document.source(), "GENE Demo\n    X\n    X\nEND\n");
    assert_eq!(all_document.history().undo_len(), 1);
    assert!(all_document.undo());
    assert_eq!(all_document.source(), FIND_SOURCE);
}

const OUTLINE_SOURCE: &str = "\
; header
CONST 1.5
GENE First
loop:
    HALT
END
GENE Second PRIORITY 2
    .word 0x1
END
";

#[test]
fn outline_panel_model_filters_selects_and_reveals() {
    let mut model = OutlinePanelModel::new(OUTLINE_SOURCE);
    assert_eq!(model.visible_row_count(), 5);
    assert_eq!(model.selected_row_index(), Some(0));
    let first_symbol = model.selected_symbol().expect("default selection");
    assert_eq!(first_symbol.kind, OutlineSymbolKind::DirectiveConst);

    // Select label row and navigate.
    let rows = model.visible_rows();
    let label_row = rows
        .iter()
        .position(|row| {
            model
                .outline()
                .symbols()
                .get(row.symbol_index)
                .is_some_and(|symbol| symbol.kind == OutlineSymbolKind::Label)
        })
        .expect("label row");
    let target = model.select_row(label_row).expect("target");
    assert_eq!(target.offset, offset_of(OUTLINE_SOURCE, "loop:"));
    assert_eq!(target.line_index, 3);
    assert_eq!(model.navigate_selected(), Some(target));
    assert_eq!(model.activate_row(label_row), Some(target));
    assert!(model.select_row(99).is_none());

    // Filter by query and kind; selection normalizes to a visible symbol.
    model.set_query("second");
    assert_eq!(model.visible_row_count(), 1);
    let selected = model.selected_symbol().expect("normalized selection");
    assert_eq!(selected.name, "Second");
    assert_eq!(selected.priority, Some(2));
    assert!(model.selected_row_index().is_some());

    model.set_query("");
    model.set_kind(Some(OutlineSymbolKind::Label));
    assert_eq!(model.visible_row_count(), 1);
    assert_eq!(
        model.selected_symbol().map(|symbol| symbol.name.as_str()),
        Some("loop")
    );
    model.set_kind(Some(OutlineSymbolKind::Word));
    assert_eq!(model.visible_row_count(), 1);
    assert_eq!(
        model.selected_symbol().map(|symbol| symbol.name.as_str()),
        Some(".word")
    );
    model.set_kind(Some(OutlineSymbolKind::DirectiveMutator));
    assert_eq!(model.visible_row_count(), 0);
    assert!(model.selected_symbol().is_none());
    assert!(model.move_selection(1).is_none());

    model.clear_filter();
    assert_eq!(model.visible_row_count(), 5);
    model.select_row(0);
    let moved = model.move_selection(-5).expect("clamped move");
    assert_eq!(moved.symbol_index, model.visible_rows()[0].symbol_index);
    let moved_down = model.move_selection(100).expect("clamped move down");
    assert_eq!(
        moved_down.symbol_index,
        model.visible_rows()[4].symbol_index
    );

    // Refresh rebuilds symbols from new source.
    model.refresh("GENE Only\nEND\n");
    assert_eq!(model.visible_row_count(), 1);
    assert_eq!(
        model.selected_symbol().map(|symbol| symbol.name.as_str()),
        Some("Only")
    );

    // Apply filter through set_filter and reveal in view model.
    let mut long_source = String::from("GENE Demo\n");
    for _ in 0..40 {
        long_source.push_str("    HALT\n");
    }
    long_source.push_str("far:\n    HALT\nEND\n");
    let mut panel = OutlinePanelModel::new(&long_source);
    panel.set_filter(OutlineFilter::new().with_kind(OutlineSymbolKind::Label));
    let label_target = panel.select_row(0).expect("far label target");
    assert_eq!(label_target.offset, offset_of(&long_source, "far:"));
    let mut view_model = EditorViewModel::from_source(&long_source);
    view_model.set_viewport_size(size(px(800.0), px(90.0)));
    assert!(reveal_outline_target_in_view_model(
        &label_target,
        &mut view_model
    ));
    assert_eq!(view_model.selection().head(), label_target.offset);
    assert!(view_model.scroll_top() > px(0.0));
}

#[test]
fn outline_panel_gene_entries_expose_priority_cost_and_filtering() {
    let source = "\
GENE Alpha PRIORITY 7 COST 0.25
    HALT
    REPAIR R0
END
GENE Beta COST 1.5
    .word 0x1
END
";
    let mut model = OutlinePanelModel::new(source);
    let genes = model.visible_gene_entries();
    assert_eq!(genes.len(), 2);
    assert_eq!(genes[0].row_index, 0);
    assert_eq!(genes[0].gene_index, Some(0));
    assert_eq!(genes[0].name, "Alpha");
    assert_eq!(genes[0].priority, Some(7));
    assert_eq!(genes[0].cost.as_deref(), Some("0.25"));
    assert_eq!(genes[0].instruction_count, 2);
    assert_eq!(genes[0].expected_words, 2);
    assert_eq!(genes[0].target.offset, offset_of(source, "GENE Alpha"));
    assert_eq!(genes[1].name, "Beta");
    assert_eq!(genes[1].priority, None);
    assert_eq!(genes[1].cost.as_deref(), Some("1.5"));
    assert_eq!(genes[1].instruction_count, 1);

    // Query filter applies to gene name and header metadata.
    model.set_query("beta");
    let filtered = model.visible_gene_entries();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].name, "Beta");
    model.set_query("PRIORITY 7");
    let filtered = model.visible_gene_entries();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].name, "Alpha");
    model.set_query("no-such-gene");
    assert!(model.visible_gene_entries().is_empty());

    // Direct symbol selection works even if the generic kind filter differs.
    model.clear_filter();
    model.set_kind(Some(OutlineSymbolKind::Label));
    let target = model.select_symbol(0).expect("gene symbol target");
    assert_eq!(target.offset, offset_of(source, "GENE Alpha"));
    assert_eq!(model.selected_symbol_index(), Some(0));
}

#[test]
fn folding_projection_maps_visible_rows_and_scroll() {
    let mut source = String::from("GENE Alpha\n");
    for _ in 0..30 {
        source.push_str("    HALT\n");
    }
    source.push_str("END\nGENE Beta\n    HALT\nEND\n");
    let mut projection = FoldingProjection::from_source(&source);
    assert_eq!(projection.visible_row_count(), 36);
    assert_eq!(projection.row_for_source_line(20), Some(20));
    assert_eq!(projection.source_line_for_row(20), Some(20));

    let line_height = px(18.0);
    let viewport_height = px(36.0);
    let geometry = EditorViewportGeometry::new(px(800.0), viewport_height);
    let window = projection.visible_window(geometry, line_height);
    assert_eq!(window.len(), 2);
    assert_eq!(window[0].line, 0);
    assert_eq!(window[1].line, 1);

    let scrolled = geometry.with_scroll_top(px(18.0));
    let window = projection.visible_window(scrolled, line_height);
    assert_eq!(window[0].line, 1);
    assert_eq!(window[1].line, 2);

    assert!(projection.max_scroll_top(line_height, viewport_height) > px(0.0));
    let bottom = geometry.with_scroll_top(px(100_000.0));
    let window = projection.visible_window(bottom, line_height);
    assert_eq!(window.len(), 2);
    assert_eq!(window[0].line, 34);
    assert_eq!(window[1].line, 35);

    let top = projection
        .scroll_top_for_source_line(20, line_height, viewport_height)
        .expect("visible line");
    assert_eq!(top, px(360.0));
    let adjusted = projection.ensure_source_line_visible(20, px(0.0), line_height, viewport_height);
    assert_eq!(adjusted, px(342.0));
    let clamped = projection.ensure_source_line_visible(35, px(0.0), line_height, viewport_height);
    assert_eq!(
        clamped,
        projection.max_scroll_top(line_height, viewport_height)
    );

    // Folding hides body/END lines and shows a placeholder row.
    assert!(projection.model_mut().fold_at_line(0));
    assert_eq!(projection.visible_row_count(), 5);
    let visible = projection.visible_lines();
    assert_eq!(visible[0].line, 0);
    assert!(
        visible[0]
            .placeholder
            .as_deref()
            .is_some_and(|placeholder| placeholder.contains("GENE Alpha"))
    );
    assert_eq!(visible[1].line, 32);
    assert_eq!(projection.row_for_source_line(1), None);
    assert_eq!(projection.row_for_source_line(32), Some(1));
    assert_eq!(projection.source_line_for_row(1), Some(32));
    assert!(
        projection
            .scroll_top_for_source_line(1, line_height, viewport_height)
            .is_none()
    );
    let max_after = projection.max_scroll_top(line_height, viewport_height);
    assert_eq!(max_after, px(54.0));
    let ensure_last =
        projection.ensure_source_line_visible(34, px(0.0), line_height, viewport_height);
    assert_eq!(ensure_last, px(36.0));
    let hidden_scroll =
        projection.ensure_source_line_visible(1, px(10_000.0), line_height, viewport_height);
    assert_eq!(hidden_scroll, max_after);
}

#[test]
fn command_descriptors_are_unique_localized_and_cover_power_tools() {
    assert_eq!(power_tools_commands(), POWER_TOOLS_COMMANDS);
    assert!(!POWER_TOOLS_COMMANDS.is_empty());
    let mut ids = BTreeSet::new();
    let mut keys = BTreeSet::new();
    for command in POWER_TOOLS_COMMANDS {
        assert!(
            ids.insert(command.id),
            "duplicate command id {}",
            command.id
        );
        assert!(
            keys.insert(command.title_key),
            "duplicate title key {}",
            command.title_key
        );
        assert!(!command.title_en.is_empty());
        assert!(!command.title_ru.is_empty());
        assert_ne!(command.title_en, command.title_ru);
        assert!(!command.shortcut.is_empty());
        assert_eq!(command.title(EditorLanguage::En), command.title_en);
        assert_eq!(command.title(EditorLanguage::Ru), command.title_ru);
        assert!(!command.kind.as_str().is_empty());
    }

    let total_by_kind: usize = [
        CommandKind::Find,
        CommandKind::Navigation,
        CommandKind::Edit,
        CommandKind::View,
    ]
    .into_iter()
    .map(|kind| commands_of_kind(kind).len())
    .sum();
    assert_eq!(total_by_kind, POWER_TOOLS_COMMANDS.len());

    let find = command_by_id("editor.find").expect("find command");
    assert_eq!(find.shortcut, "Ctrl+F");
    assert_eq!(find.kind, CommandKind::Find);
    assert_eq!(
        command_by_id("editor.gotoLine").map(|c| c.shortcut),
        Some("Ctrl+G")
    );
    assert_eq!(
        command_by_id("editor.outline").map(|c| c.kind),
        Some(CommandKind::View)
    );
    assert!(command_by_id("editor.toggleFold").is_some());
    assert!(command_by_id("editor.foldAll").is_some());
    assert!(command_by_id("editor.unfoldAll").is_some());
    assert_eq!(
        command_by_id("editor.toggleLineComment").map(|c| c.shortcut),
        Some("Ctrl+/")
    );
    assert!(command_by_id("editor.duplicateLine").is_some());
    assert!(command_by_id("editor.duplicateSelection").is_some());
    assert!(command_by_id("editor.moveLineUp").is_some());
    assert!(command_by_id("editor.moveLineDown").is_some());
    assert!(command_by_id("editor.matchBracket").is_some());
    assert!(command_by_id("editor.missing").is_none());

    // Bracket helpers expose core matching ranges.
    let source = "    LOAD R0, POOL[2]";
    let open = offset_of(source, "[");
    let matched = bracket_match_for_offset(source, open + 1).expect("bracket match");
    assert_eq!(matched.open.start, open);
    assert_eq!(matched.close.start, open + 2);
    assert_eq!(
        bracket_highlight_for_offset(source, open),
        matched.highlight_spans().to_vec()
    );
    assert!(bracket_highlight_for_offset(source, 2).is_empty());
}

#[test]
fn find_bar_renders_and_updates_in_gpui() {
    let mut app = TestApp::new();
    let mut window = app.open_window(|_, cx| {
        let mut model = FindReplaceModel::new();
        model.set_query("HALT");
        model.set_replace_text("NOP");
        model.set_replace_mode(true);
        FindBar::with_model(model, cx)
    });
    window.draw();
    let size_check = window.read(|bar, _| {
        (
            bar.model().query().to_string(),
            bar.model().replace_mode(),
            FIND_BAR_HEIGHT_PX > 0.0,
        )
    });
    assert_eq!(size_check, ("HALT".to_string(), true, true));

    window.update(|bar, _, cx| {
        let count = bar.refresh(FIND_SOURCE, 0);
        assert_eq!(count, 2);
        bar.set_language(EditorLanguage::Ru);
        cx.notify();
    });
    window.draw();
    let status = window.read(|bar, _| bar.model().status_text(bar.language()));
    assert_eq!(status, "1 из 2 совпадений");

    let replacement_count = window.update(|bar, _, cx| {
        let mut document = EditorDocument::new(FIND_SOURCE);
        let result = bar.replace_all(&mut document);
        assert_eq!(result.replaced, 2);
        assert_eq!(document.source(), "GENE Demo\n    NOP\n    NOP\nEND\n");
        cx.notify();
        result.replaced
    });
    assert_eq!(replacement_count, 2);
    window.draw();
}

#[test]
fn outline_panel_renders_and_selects_in_gpui() {
    let mut app = TestApp::new();
    let mut window =
        app.open_window(|_, cx| OutlinePanel::new(OutlinePanelModel::new(OUTLINE_SOURCE), cx));
    window.draw();
    assert!(window.read(|panel, _| panel.model().visible_row_count()) >= 5);

    let target = window.update(|panel, _, cx| {
        panel.set_language(EditorLanguage::Ru);
        let target = panel.select_row(2).expect("row target");
        cx.notify();
        target
    });
    assert_eq!(target.offset, offset_of(OUTLINE_SOURCE, "loop:"));
    window.draw();
    let selected = window.read(|panel, _| {
        panel
            .model()
            .selected_symbol()
            .map(|symbol| symbol.name.clone())
    });
    assert_eq!(selected.as_deref(), Some("loop"));
}
