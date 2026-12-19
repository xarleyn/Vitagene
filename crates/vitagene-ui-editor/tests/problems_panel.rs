//! VIT-129 problems panel tests: deterministic sorting/filtering, navigation,
//! quick-fix picker, empty states, EN/RU strings, EditorViewModel integration
//! and GPUI rendering smoke.

use vitagene_genome_editor::language::diagnostics::{
    DiagnosticCode, DiagnosticSource, all_diagnostics,
};
use vitagene_genome_editor::{
    Diagnostic, DiagnosticSeverity, EditorDocument, QuickFixKind, SourceSpan,
};
use vitagene_ui_editor::{
    EditorLanguage, EditorViewModel, ProblemCounts, ProblemEntry, ProblemsAction, ProblemsFilter,
    ProblemsKey, ProblemsModel, ProblemsPanel, ProblemsStrings, QuickFixPicker,
    reveal_in_view_model,
};

const MULTI: &str = "GENE Demo\n    HAALT\n    HALT\n    ZZZZZ\nEND\n";

fn offset_of(source: &str, needle: &str) -> usize {
    source.find(needle).expect("needle in source")
}

fn multi_diagnostics() -> Vec<Diagnostic> {
    let mut diagnostics = all_diagnostics(MULTI);
    let warning_span = SourceSpan::new(offset_of(MULTI, "HALT"), offset_of(MULTI, "HALT") + 4);
    diagnostics.push(
        Diagnostic::new(
            DiagnosticSeverity::Warning,
            warning_span,
            "runtime risk in HALT region",
        )
        .with_code(DiagnosticCode::ValidationOperands)
        .with_source(DiagnosticSource::Validation),
    );
    // Deliberately scramble input order to prove deterministic sorting.
    diagnostics.reverse();
    diagnostics
}

#[test]
fn model_sorts_separates_categories_and_exposes_non_color_markers() {
    let diagnostics = multi_diagnostics();
    let model = ProblemsModel::new(MULTI, &diagnostics);
    let entries = model.entries();
    assert!(entries.len() >= 3);

    let ranks: Vec<u8> = entries
        .iter()
        .map(|entry| match entry.severity {
            DiagnosticSeverity::Error => 0,
            DiagnosticSeverity::Warning => 1,
            DiagnosticSeverity::Info => 2,
        })
        .collect();
    assert!(
        ranks.windows(2).all(|pair| pair[0] <= pair[1]),
        "errors must sort before warnings: {ranks:?}"
    );
    let error_entries: Vec<&ProblemEntry> = entries
        .iter()
        .filter(|entry| entry.severity == DiagnosticSeverity::Error)
        .collect();
    assert!(
        error_entries
            .windows(2)
            .all(|pair| (pair[0].line, pair[0].column) <= (pair[1].line, pair[1].column))
    );

    let warning = entries
        .iter()
        .find(|entry| entry.severity == DiagnosticSeverity::Warning)
        .expect("warning entry");
    assert_eq!(
        warning.category,
        vitagene_genome_editor::DiagnosticCategory::Runtime
    );
    assert_eq!(warning.line, 3);
    assert_eq!(warning.glyph, "⚠");
    assert_eq!(warning.severity_label(EditorLanguage::En), "Warning");
    assert_eq!(warning.severity_label(EditorLanguage::Ru), "Предупреждение");
    assert_eq!(warning.category_label(EditorLanguage::En), "Runtime");
    assert!(warning.code.is_some());
    assert!(warning.message.contains("HALT"));

    let error = entries
        .iter()
        .find(|entry| entry.severity == DiagnosticSeverity::Error)
        .expect("error entry");
    assert_eq!(
        error.category,
        vitagene_genome_editor::DiagnosticCategory::Structural
    );
    assert_eq!(error.glyph, "✕");
    assert_ne!(error.glyph, warning.glyph);
    assert_eq!(error.severity_label(EditorLanguage::En), "Error");
    assert_eq!(error.severity_label(EditorLanguage::Ru), "Ошибка");
    assert_eq!(error.category_label(EditorLanguage::En), "Structural");
    assert_eq!(error.category_label(EditorLanguage::Ru), "Структурная");
    assert_eq!(
        error.location_label(),
        format!("{}:{}", error.line, error.column)
    );

    let counts = model.counts();
    assert_eq!(counts.errors, error_entries.len());
    assert_eq!(counts.warnings, 1);
    assert_eq!(counts.structural, counts.errors);
    assert_eq!(counts.runtime, counts.warnings);
    assert_eq!(counts.total(), entries.len());

    let quick_fix_entry = entries
        .iter()
        .find(|entry| entry.quick_fix_available)
        .expect("HAALT should offer a quick fix");
    assert!(quick_fix_entry.quick_fix_count > 0);
    assert_eq!(quick_fix_entry.glyph, "✕");
    let without_fix = entries
        .iter()
        .find(|entry| entry.severity == DiagnosticSeverity::Error && !entry.quick_fix_available);
    assert!(without_fix.is_some(), "ZZZZZ has no typo fix");
    assert!(warning.quick_fix_count == 0);
}

#[test]
fn filter_by_severity_category_and_text_preserves_deterministic_order() {
    let diagnostics = multi_diagnostics();
    let mut model = ProblemsModel::new(MULTI, &diagnostics);
    let all_order: Vec<(usize, usize, String)> = model
        .visible_entries()
        .iter()
        .map(|entry| (entry.line, entry.column, entry.message.clone()))
        .collect();

    model.set_filter(ProblemsFilter {
        severity: Some(DiagnosticSeverity::Warning),
        ..ProblemsFilter::default()
    });
    assert_eq!(model.visible_entries().len(), 1);
    assert_eq!(
        model.visible_entries()[0].severity,
        DiagnosticSeverity::Warning
    );

    model.set_filter(ProblemsFilter {
        category: Some(vitagene_genome_editor::DiagnosticCategory::Structural),
        ..ProblemsFilter::default()
    });
    assert!(
        model
            .visible_entries()
            .iter()
            .all(|entry| entry.category == vitagene_genome_editor::DiagnosticCategory::Structural)
    );
    assert_eq!(
        model
            .visible_entries()
            .iter()
            .filter(|entry| entry.severity == DiagnosticSeverity::Error)
            .count(),
        model.counts().errors
    );

    model.set_filter(ProblemsFilter {
        query: "haalt".to_string(),
        ..ProblemsFilter::default()
    });
    assert!(!model.visible_entries().is_empty());
    assert!(
        model
            .visible_entries()
            .iter()
            .all(|entry| entry.message.to_lowercase().contains("haalt"))
    );

    model.set_filter(ProblemsFilter {
        query: "validation.operands".to_string(),
        ..ProblemsFilter::default()
    });
    assert_eq!(model.visible_entries().len(), 1);
    assert_eq!(
        model.visible_entries()[0].severity,
        DiagnosticSeverity::Warning
    );

    model.set_filter(ProblemsFilter {
        severity: Some(DiagnosticSeverity::Info),
        ..ProblemsFilter::default()
    });
    assert!(model.visible_entries().is_empty());
    assert!(model.is_filter_empty());
    assert_eq!(model.selected_index(), None);
    let strings = ProblemsStrings::for_language(EditorLanguage::En);
    assert_eq!(model.empty_message(strings), strings.no_matches);

    model.clear_filter();
    let restored: Vec<(usize, usize, String)> = model
        .visible_entries()
        .iter()
        .map(|entry| (entry.line, entry.column, entry.message.clone()))
        .collect();
    assert_eq!(restored, all_order);
    assert_eq!(model.selected_index(), Some(0));
}

#[test]
fn keyboard_navigation_click_and_jump_target_work() {
    let diagnostics = multi_diagnostics();
    let mut model = ProblemsModel::new(MULTI, &diagnostics);
    let len = model.visible_entries().len();
    assert!(len >= 3);
    assert_eq!(model.selected_index(), Some(0));

    assert_eq!(
        model.handle_key(ProblemsKey::Down),
        ProblemsAction::SelectionChanged
    );
    assert_eq!(model.selected_index(), Some(1));
    assert_eq!(
        model.handle_key(ProblemsKey::Up),
        ProblemsAction::SelectionChanged
    );
    assert_eq!(model.selected_index(), Some(0));
    assert_eq!(model.handle_key(ProblemsKey::Up), ProblemsAction::None);
    assert_eq!(
        model.handle_key(ProblemsKey::End),
        ProblemsAction::SelectionChanged
    );
    assert_eq!(model.selected_index(), Some(len - 1));
    assert_eq!(
        model.handle_key(ProblemsKey::Home),
        ProblemsAction::SelectionChanged
    );
    assert_eq!(model.selected_index(), Some(0));

    let entry = model.visible_entries()[1].clone();
    let click = model.click_entry(1).expect("click selects and jumps");
    assert_eq!(click.line, entry.line);
    assert_eq!(click.column, entry.column);
    assert_eq!(click.span, entry.diagnostic.span);
    assert_eq!(model.take_pending_jump(), Some(click));
    assert!(model.click_entry(len + 10).is_none());
    assert_eq!(model.selected_index(), Some(1));
}

#[test]
fn quick_fix_picker_opens_accepts_and_cancels() {
    let diagnostics = multi_diagnostics();
    let mut model = ProblemsModel::new(MULTI, &diagnostics);
    let fix_index = model
        .visible_entries()
        .iter()
        .position(|entry| entry.quick_fix_available)
        .expect("quick fix entry");
    assert!(model.select(fix_index));
    let fixes = model.quick_fixes_for_selected();
    assert!(!fixes.is_empty());

    let action = model.handle_key(ProblemsKey::Enter);
    let ProblemsAction::Activate(selection) = action else {
        panic!("expected Activate, got {action:?}");
    };
    assert_eq!(
        selection.diagnostic_index,
        model.visible_entries()[fix_index].diagnostic_index
    );
    assert!(model.picker().is_open());
    assert_eq!(model.picker().fixes(), fixes.as_slice());
    assert_eq!(model.take_pending_jump(), Some(selection));

    assert_eq!(
        model.handle_key(ProblemsKey::Escape),
        ProblemsAction::Dismissed
    );
    assert!(!model.picker().is_open());

    assert!(model.open_quick_fix_picker());
    assert_eq!(
        model.handle_key(ProblemsKey::Down),
        ProblemsAction::QuickFixSelectionChanged
    );
    let accepted = model.handle_key(ProblemsKey::Enter);
    let ProblemsAction::AcceptQuickFix(fix) = accepted else {
        panic!("expected quick fix acceptance, got {accepted:?}");
    };
    assert_eq!(fix.kind, QuickFixKind::MnemonicTypo);
    assert!(!model.picker().is_open());

    // Runtime warning entries never open a quick-fix picker.
    let warning_index = model
        .visible_entries()
        .iter()
        .position(|entry| entry.severity == DiagnosticSeverity::Warning)
        .expect("warning entry");
    assert!(model.select(warning_index));
    assert!(model.quick_fixes_for_selected().is_empty());
    assert!(!model.open_quick_fix_picker());
    let action = model.handle_key(ProblemsKey::Enter);
    assert!(matches!(action, ProblemsAction::Activate(_)));
    assert!(!model.picker().is_open());

    // Standalone picker data model.
    let mut picker = QuickFixPicker::new();
    assert!(!picker.is_open());
    assert!(!picker.open(0, Vec::new()));
    assert!(picker.open(7, fixes.clone()));
    assert_eq!(picker.diagnostic_index(), Some(7));
    assert_eq!(picker.selected_fix(), fixes.first());
    assert!(!picker.select_next());
    assert!(picker.select(0));
    let accepted = picker.accept().expect("accepted fix");
    assert_eq!(accepted, fixes[0]);
    assert!(!picker.is_open());
    assert!(picker.selected_fix().is_none());
}

#[test]
fn empty_state_and_ru_strings_are_available() {
    let source = "GENE Idle\n    HALT\nEND\n";
    let mut model = ProblemsModel::new(source, &[]);
    assert!(model.entries().is_empty());
    assert!(model.visible_entries().is_empty());
    assert_eq!(model.selected_index(), None);
    assert_eq!(model.counts(), ProblemCounts::default());
    let en = ProblemsStrings::for_language(EditorLanguage::En);
    let ru = ProblemsStrings::for_language(EditorLanguage::Ru);
    assert_eq!(model.empty_message(en), en.no_problems);
    assert_eq!(model.empty_message(en), "No problems");
    assert_eq!(model.empty_message(ru), ru.no_problems);
    assert_eq!(model.empty_message(ru), "Проблем нет");
    assert_ne!(en.title, ru.title);
    assert_ne!(en.no_problems, ru.no_problems);
    assert_eq!(
        ProblemsStrings::editor_strings(EditorLanguage::Ru),
        vitagene_ui_editor::EditorStrings::for_language(EditorLanguage::Ru)
    );

    model.set_language(EditorLanguage::Ru);
    assert_eq!(model.language(), EditorLanguage::Ru);
    assert_eq!(model.handle_key(ProblemsKey::Enter), ProblemsAction::None);
    assert_eq!(model.handle_key(ProblemsKey::Down), ProblemsAction::None);
}

#[test]
fn view_model_integration_selects_and_scrolls_to_problem() {
    let diagnostics = all_diagnostics("GENE Idle\n    HAALT\nEND\n");
    let mut view_model = EditorViewModel::from_source("GENE Idle\n    HAALT\nEND\n");
    view_model.set_viewport_size(gpui::size(gpui::px(600.0), gpui::px(120.0)));
    let mut problems = ProblemsModel::from_view_model(&view_model);
    let index = problems
        .visible_entries()
        .iter()
        .position(|entry| entry.quick_fix_available)
        .expect("quick fix entry");
    assert!(problems.select(index));
    let selection = problems.jump_for_selected().expect("selection");
    assert_eq!(selection.line, 2);
    assert_eq!(
        selection.span.start,
        offset_of(view_model.source(), "HAALT")
    );
    assert!(selection.span.end - selection.span.start >= 5);
    assert_eq!(
        selection.diagnostic_index,
        problems.visible_entries()[index].diagnostic_index
    );
    assert!(reveal_in_view_model(&selection, &mut view_model));
    assert_eq!(view_model.selection().span(), selection.span);
    assert_eq!(diagnostics.len(), view_model.diagnostics().len());

    // Refresh from the updated model is deterministic.
    let mut refreshed = ProblemsModel::default();
    let mut second_view = EditorViewModel::from_source(view_model.source());
    second_view.set_viewport_size(gpui::size(gpui::px(600.0), gpui::px(120.0)));
    refreshed.update_from_view_model(&second_view);
    assert_eq!(refreshed.entries(), problems.entries());
}

#[test]
fn model_is_deterministic_across_rebuilds() {
    let source = "GENE Idle\n    HAALT\nEND\n";
    let diagnostics = all_diagnostics(source);
    let first = ProblemsModel::new(source, &diagnostics);
    let second = ProblemsModel::new(source, &diagnostics);
    assert_eq!(first, second);

    let mut updated = ProblemsModel::new("GENE Empty\nEND\n", &[]);
    assert!(updated.entries().is_empty());
    updated.update(source, &diagnostics);
    assert_eq!(updated, first);

    // Applying a quick fix through the core document model clears the problem.
    let mut document = EditorDocument::new(source);
    let fix = first.quick_fixes_for_selected();
    assert!(!fix.is_empty());
    let mut fix_model = ProblemsModel::new(source, &diagnostics);
    let fix_index = fix_model
        .visible_entries()
        .iter()
        .position(|entry| entry.quick_fix_available)
        .unwrap();
    fix_model.select(fix_index);
    let fixes = fix_model.quick_fixes_for_selected();
    assert!(vitagene_genome_editor::apply_quick_fix(&mut document, &fixes[0]).unwrap());
    let after = ProblemsModel::new(document.source(), &all_diagnostics(document.source()));
    assert_eq!(after.counts().errors, 0);
    assert!(
        after
            .entries()
            .iter()
            .all(|entry| entry.severity != DiagnosticSeverity::Error)
    );
}

#[test]
fn gpui_problems_panel_renders_lists_and_empty_state() {
    use gpui::TestApp;

    let diagnostics = multi_diagnostics();
    let model = ProblemsModel::new(MULTI, &diagnostics);
    let mut app = TestApp::new();
    let mut window = app.open_window(|_, cx| ProblemsPanel::new(model, cx));
    window.draw();
    let quads = window.update(|_, window, _| window.painted_quads().len());
    assert!(
        quads > 0,
        "problems panel should paint background/header rows"
    );
    let (entries_len, selected_before) = window.read(|panel, _| {
        (
            panel.model().visible_entries().len(),
            panel.model().selected_index(),
        )
    });
    assert!(entries_len >= 3);
    assert_eq!(selected_before, Some(0));
    window.update(|panel, _window, cx| {
        panel.handle_key(ProblemsKey::Down, cx);
    });
    assert_eq!(
        window.read(|panel, _| panel.model().selected_index()),
        Some(1)
    );
    window.update(|_, _, cx| cx.notify());
    window.draw();
    assert!(window.update(|_, window, _| window.painted_quads().len()) > 0);

    // Empty model renders the honest empty state without panicking.
    let empty_model = ProblemsModel::new("GENE Idle\n    HALT\nEND\n", &[]);
    let mut empty_window = app.open_window(|_, cx| ProblemsPanel::new(empty_model, cx));
    empty_window.draw();
    assert!(empty_window.update(|_, window, _| window.painted_quads().len()) > 0);
    let empty_text = empty_window.read(|panel, _| {
        panel
            .model()
            .empty_message(ProblemsStrings::for_language(panel.model().language()))
    });
    assert_eq!(empty_text, "No problems");
}
