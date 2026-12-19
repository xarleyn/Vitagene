//! VIT-131 core tests: find/replace, go-to-line, outline, folding, bracket
//! matching, line operations, comment toggle, auto-closing pairs, determinism
//! and 4096-instruction scale.

use std::time::{Duration, Instant};

use vitagene_genome_editor::language::TextEdit;
use vitagene_genome_editor::navigation::brackets::{
    OPEN_BRACKET, bracket_at_offset, bracket_highlight_spans, bracket_pairs, matching_bracket,
    unmatched_brackets,
};
use vitagene_genome_editor::navigation::find::{
    FindOptions, find_matches, find_matches_in_range, match_at_offset, nearest_match, next_match,
    previous_match, replace_all, replace_current, replace_in_match, selection_for_match,
};
use vitagene_genome_editor::navigation::folding::{FoldKind, FoldingModel};
use vitagene_genome_editor::navigation::goto::{
    GoToError, apply_goto_line, goto_line, parse_goto_input, resolve_goto_target,
    try_parse_goto_input,
};
use vitagene_genome_editor::navigation::outline::{OutlineFilter, OutlineModel, OutlineSymbolKind};
use vitagene_genome_editor::navigation::power_tools::{
    AUTO_PAIRS, auto_pair_for_close, auto_pair_for_open, delete_current_line, duplicate_line,
    duplicate_selection, handle_auto_backspace, handle_auto_pair, is_offset_in_comment,
    move_lines_down, move_lines_up, move_selection_down, move_selection_up, toggle_line_comment,
};
use vitagene_genome_editor::{EditorDocument, Selection, SourceSpan};

fn offset_of(source: &str, needle: &str) -> usize {
    source.find(needle).expect("needle in source")
}

fn apply_text_edits(source: &str, edits: &[TextEdit]) -> String {
    let mut sorted = edits.to_vec();
    sorted.sort_by_key(|edit| (edit.range.start, edit.range.end));
    let mut out = String::with_capacity(source.len() + 16);
    let mut cursor = 0usize;
    for edit in &sorted {
        out.push_str(&source[cursor..edit.range.start]);
        out.push_str(&edit.replacement);
        cursor = edit.range.end;
    }
    out.push_str(&source[cursor..]);
    out
}

#[test]
fn find_literal_options_unicode_crlf_and_limits() {
    let source = "GENE Demo\n    ADD R0, R1, R2\nEND\n";
    let all = find_matches(source, "R0", FindOptions::default());
    assert_eq!(all.len(), 1);
    assert_eq!(
        all[0].span,
        SourceSpan::new(offset_of(source, "R0"), offset_of(source, "R0") + 2)
    );
    assert_eq!(all[0].line, 2);
    assert_eq!(all[0].column, 9);

    assert_eq!(
        find_matches(
            source,
            "demo",
            FindOptions::default().with_case_sensitive(false)
        )
        .len(),
        1
    );
    assert!(
        find_matches(
            source,
            "demo",
            FindOptions::default().with_case_sensitive(true)
        )
        .is_empty()
    );
    assert!(find_matches(source, "", FindOptions::default()).is_empty());

    let words = "R0 R10 R0x XR0 R0";
    let whole = find_matches(words, "R0", FindOptions::default().with_whole_word(true));
    assert_eq!(whole.len(), 2);
    assert_eq!(whole[0].span.start, 0);
    assert_eq!(whole[1].span.start, 15);
    let partial = find_matches(words, "R0", FindOptions::default().with_whole_word(false));
    assert_eq!(partial.len(), 4);

    // Non-overlapping literal matches.
    let repeated = find_matches("aaaa", "aa", FindOptions::default());
    assert_eq!(
        repeated.iter().map(|found| found.span).collect::<Vec<_>>(),
        vec![SourceSpan::new(0, 2), SourceSpan::new(2, 4)]
    );

    // Unicode case folding keeps byte offsets and 1-based columns.
    let unicode = "GENE U\n; привет мир ПРИВЕТ\nEND\n";
    let matches = find_matches(unicode, "привет", FindOptions::default());
    assert_eq!(matches.len(), 2);
    assert_eq!(matches[0].line, 2);
    assert_eq!(matches[0].column, 3);
    assert_eq!(
        &unicode[matches[0].span.start..matches[0].span.end],
        "привет"
    );
    assert_eq!(
        &unicode[matches[1].span.start..matches[1].span.end],
        "ПРИВЕТ"
    );

    // Document normalization turns CRLF into LF; spans index normalized text.
    let document = EditorDocument::new("GENE A\r\n    HALT\r\nEND\r\n");
    assert!(!document.source().contains('\r'));
    let normalized = find_matches(document.source(), "HALT", FindOptions::default());
    assert_eq!(normalized.len(), 1);
    assert_eq!(normalized[0].line, 2);
    assert_eq!(
        normalized[0].span,
        SourceSpan::new(
            offset_of(document.source(), "HALT"),
            offset_of(document.source(), "HALT") + 4
        )
    );

    // Range restriction requires whole matches inside the range.
    let span = SourceSpan::new(offset_of(source, "ADD"), offset_of(source, "ADD") + 3);
    assert!(find_matches_in_range(source, "R0", FindOptions::default(), span).is_empty());
    assert_eq!(
        find_matches_in_range(source, "ADD", FindOptions::default(), span).len(),
        1
    );

    // Match limit caps results deterministically.
    let many = "x x x x x";
    let limited = find_matches(many, "x", FindOptions::default().with_max_matches(2));
    assert_eq!(limited.len(), 2);
    assert_eq!(limited[1].span.start, 2);
}

#[test]
fn next_previous_wrap_and_nearest() {
    let source = "a a a a";
    let matches = find_matches(source, "a", FindOptions::default());
    assert_eq!(matches.len(), 4);
    assert_eq!(next_match(&matches, 0), Some(0));
    assert_eq!(next_match(&matches, 1), Some(1));
    assert_eq!(next_match(&matches, 99), Some(0));
    assert_eq!(previous_match(&matches, 0), Some(3));
    assert_eq!(previous_match(&matches, 5), Some(2));
    assert_eq!(previous_match(&matches, 1), Some(0));
    assert_eq!(match_at_offset(&matches, 0), Some(0));
    assert_eq!(match_at_offset(&matches, 2), Some(1));
    assert_eq!(match_at_offset(&matches, 3), None);
    assert_eq!(nearest_match(&matches, 0), Some(0));
    assert_eq!(nearest_match(&matches, 100), Some(3));
    assert_eq!(nearest_match(&[], 0), None);
    assert_eq!(selection_for_match(matches[1]), Selection::new(2, 3));
    assert_eq!(next_match(&[], 0), None);
}

#[test]
fn replace_current_and_all_are_one_transaction_and_preserve_selection() {
    let source = "foo bar foo bar foo\n";
    let mut document = EditorDocument::new(source);
    let options = FindOptions::default().with_case_sensitive(true);

    // Selection after all matches survives replace_all adjustment.
    let end = source.len();
    document.set_selection(Selection::caret(end));
    let result = replace_all(&mut document, "foo", "baz", options);
    assert!(result.changed);
    assert_eq!(result.replaced, 3);
    assert_eq!(document.source(), "baz bar baz bar baz\n");
    assert_eq!(document.selection().head(), document.source().len());
    assert_eq!(document.history().undo_len(), 1);
    assert!(document.undo());
    assert_eq!(document.source(), source);
    assert!(document.redo());
    assert_eq!(document.source(), "baz bar baz bar baz\n");

    // Empty replacement deletes matches.
    let mut deleted = EditorDocument::new("foo bar foo\n");
    let result = replace_all(&mut deleted, "foo", "", options);
    assert_eq!(result.replaced, 2);
    assert_eq!(deleted.source(), " bar \n");

    // replace_current replaces selection or next match and selects replacement.
    let mut current = EditorDocument::new("foo foo foo\n");
    current.set_selection(Selection::caret(0));
    let result = replace_current(&mut current, "foo", "longer", options);
    assert!(result.changed);
    assert_eq!(result.replaced, 1);
    assert_eq!(current.source(), "longer foo foo\n");
    assert_eq!(current.selection(), Selection::new(0, 6));
    assert_eq!(current.history().undo_len(), 1);
    assert!(current.undo());
    assert_eq!(current.source(), "foo foo foo\n");
    assert!(current.redo());
    assert_eq!(current.source(), "longer foo foo\n");
    assert_eq!(current.selection(), Selection::new(0, 6));

    // Replacing an exact selected match.
    current.set_selection(Selection::new(7, 10));
    let result = replace_current(&mut current, "foo", "Z", options);
    assert!(result.changed);
    assert_eq!(result.replaced, 1);
    assert_eq!(current.source(), "longer Z foo\n");
    assert_eq!(current.selection(), Selection::new(7, 8));

    // Replacing a specific match span validates membership.
    let mut specific = EditorDocument::new("foo foo\n");
    let wrong = replace_in_match(&mut specific, "foo", "x", options, SourceSpan::new(0, 2));
    assert!(!wrong.changed);
    let match_span = find_matches(specific.source(), "foo", options)[1].span;
    let result = replace_in_match(&mut specific, "foo", "x", options, match_span);
    assert!(result.changed);
    assert_eq!(specific.source(), "foo x\n");

    // Replacement newlines normalize to LF.
    let mut newline = EditorDocument::new("A B\n");
    replace_current(&mut newline, "B", "X\r\nY", FindOptions::default());
    assert_eq!(newline.source(), "A X\nY\n");
}

#[test]
fn goto_line_parses_clamps_and_applies() {
    assert_eq!(
        parse_goto_input("12"),
        Some(vitagene_genome_editor::navigation::goto::GoToTarget {
            line: 12,
            column: 1
        })
    );
    assert_eq!(
        parse_goto_input(" 3 : 2 "),
        Some(vitagene_genome_editor::navigation::goto::GoToTarget { line: 3, column: 2 })
    );
    assert_eq!(
        parse_goto_input("4 5"),
        Some(vitagene_genome_editor::navigation::goto::GoToTarget { line: 4, column: 5 })
    );
    assert_eq!(try_parse_goto_input("   "), Err(GoToError::Empty));
    assert_eq!(try_parse_goto_input("abc"), Err(GoToError::InvalidNumber));
    assert_eq!(try_parse_goto_input("-1"), Err(GoToError::InvalidNumber));
    assert_eq!(try_parse_goto_input("1:2:3"), Err(GoToError::InvalidSyntax));
    assert_eq!(try_parse_goto_input("12:"), Err(GoToError::InvalidSyntax));

    let source = "GENE A\n    ÄÖX\nEND\n";
    let target = resolve_goto_target(
        source,
        vitagene_genome_editor::navigation::goto::GoToTarget {
            line: 99,
            column: 99,
        },
    );
    assert_eq!(target.line, 4);
    assert_eq!(target.offset, source.len());
    assert_eq!(target.selection, Selection::caret(source.len()));

    let unicode = goto_line(source, "2:6").expect("valid go-to-line");
    assert_eq!(unicode.line_index, 1);
    assert_eq!(unicode.column, 6);
    assert_eq!(&source[unicode.offset..], "ÖX\nEND\n");

    let clamped = goto_line(source, "0:0").expect("zero clamps to start");
    assert_eq!(clamped.line, 1);
    assert_eq!(clamped.column, 1);
    assert_eq!(clamped.offset, 0);

    let mut document = EditorDocument::new(source);
    let applied = apply_goto_line(&mut document, "3:2").expect("apply");
    assert!(applied.offset > 0);
    assert_eq!(document.selection(), Selection::caret(applied.offset));
    assert!(apply_goto_line(&mut document, "nope").is_none());
    assert_eq!(document.selection(), Selection::caret(applied.offset));
}

const OUTLINE_SOURCE: &str = "\
CONST 1.5
NONCODING DEADBEEF
; comment line
MUTATOR FIDELITY 0.5 CROSSOVER 1 WEIGHTS 1 1 1 1 1 1 1 1 1
GENE Demo PRIORITY 3 COST 0.25 WHEN ALL NUTRIENTS > 10 AND ACTIVE:0 == 1
loop:
    ADD R0, R1, R2
    JMP loop
    .word 0x1234
END
GENE Empty
    HALT
END
";

#[test]
fn outline_exposes_genes_labels_directives_metadata_filter_and_navigation() {
    let model = OutlineModel::from_source(OUTLINE_SOURCE);
    assert_eq!(model.len(), 7);
    let symbols = model.symbols();
    assert!(
        symbols
            .windows(2)
            .all(|pair| pair[0].span.start <= pair[1].span.start)
    );

    let gene = symbols
        .iter()
        .find(|symbol| symbol.kind == OutlineSymbolKind::Gene && symbol.name == "Demo")
        .expect("Demo gene");
    assert_eq!(gene.line, 5);
    assert_eq!(gene.level, 0);
    assert_eq!(gene.gene_index, Some(0));
    assert_eq!(gene.instruction_count, Some(3));
    assert_eq!(gene.expected_words, Some(3));
    assert_eq!(gene.priority, Some(3));
    assert_eq!(gene.cost.as_deref(), Some("0.25"));
    assert!(
        gene.promoter
            .as_deref()
            .is_some_and(|promoter| promoter.starts_with("WHEN"))
    );
    assert!(gene.detail.contains("GENE Demo"));

    let label = symbols
        .iter()
        .find(|symbol| symbol.kind == OutlineSymbolKind::Label)
        .expect("loop label");
    assert_eq!(label.name, "loop");
    assert_eq!(label.gene_index, Some(0));
    assert_eq!(label.instruction_index, Some(0));
    assert_eq!(label.level, 1);
    assert_eq!(label.line, 6);

    let word = symbols
        .iter()
        .find(|symbol| symbol.kind == OutlineSymbolKind::Word)
        .expect(".word symbol");
    assert_eq!(word.instruction_index, Some(2));
    assert_eq!(word.name, ".word");

    for (kind, name) in [
        (OutlineSymbolKind::DirectiveConst, "CONST"),
        (OutlineSymbolKind::DirectiveNoncoding, "NONCODING"),
        (OutlineSymbolKind::DirectiveMutator, "MUTATOR"),
    ] {
        let directive = symbols
            .iter()
            .find(|symbol| symbol.kind == kind)
            .unwrap_or_else(|| panic!("missing {name} directive"));
        assert_eq!(directive.name, name);
        assert_eq!(directive.level, 0);
        assert!(kind.is_directive());
    }

    let empty_gene = symbols
        .iter()
        .find(|symbol| symbol.kind == OutlineSymbolKind::Gene && symbol.name == "Empty")
        .expect("Empty gene");
    assert_eq!(empty_gene.gene_index, Some(1));
    assert_eq!(empty_gene.instruction_count, Some(1));

    let filtered = model.filtered(&OutlineFilter::new().with_query("demo"));
    assert!(
        filtered
            .iter()
            .any(|symbol| symbol.kind == OutlineSymbolKind::Gene && symbol.name == "Demo")
    );
    let labels = model.filtered(&OutlineFilter::new().with_kind(OutlineSymbolKind::Label));
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].name, "loop");

    let rows = model.rows(&OutlineFilter::new().with_kind(OutlineSymbolKind::Label));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].depth, 1);
    let target = model
        .navigate(rows[0].symbol_index)
        .expect("navigate label");
    assert_eq!(target.offset, offset_of(OUTLINE_SOURCE, "loop:"));
    assert_eq!(target.line, 6);
    assert_eq!(target.line_index, 5);
    assert_eq!(target.selection, Selection::caret(target.offset));

    let gene_index = symbols
        .iter()
        .position(|symbol| symbol.kind == OutlineSymbolKind::Gene && symbol.name == "Demo")
        .unwrap();
    assert_eq!(model.find_by_name("Demo", true), vec![gene_index]);
    assert_eq!(
        model.symbol_at_offset(offset_of(OUTLINE_SOURCE, "loop:")),
        symbols
            .iter()
            .position(|symbol| symbol.kind == OutlineSymbolKind::Label)
    );

    // Deterministic rebuild.
    assert_eq!(OutlineModel::from_source(OUTLINE_SOURCE), model);
}

const FOLD_SOURCE: &str = "\
; header comment 1
; header comment 2
GENE Alpha
    HALT
    HALT
END
GENE Beta
    ; inner 1
    ; inner 2
    HALT
END
";

#[test]
fn folding_ranges_state_visible_lines_and_stable_ids() {
    let model = FoldingModel::from_source(FOLD_SOURCE);
    let genes: Vec<&vitagene_genome_editor::navigation::folding::FoldRange> = model
        .ranges()
        .iter()
        .filter(|range| range.kind == FoldKind::Gene)
        .collect();
    assert_eq!(genes.len(), 2);
    let alpha = &genes[0];
    assert_eq!(alpha.name, "Alpha");
    assert_eq!(alpha.id.gene_index, Some(0));
    assert_eq!(alpha.start_line, 2);
    assert_eq!(alpha.end_line, 5);
    assert_eq!(alpha.hidden_lines, 3);
    assert_eq!(alpha.summary, "… 3 lines · GENE Alpha …");
    assert_eq!(alpha.id.start_line, 2);
    assert_eq!(alpha.id.end_line, 5);
    assert_eq!(alpha.id.span, alpha.span);
    assert_eq!(genes[1].start_line, 6);
    assert_eq!(genes[1].end_line, 10);

    let comments: Vec<_> = model
        .ranges()
        .iter()
        .filter(|range| range.kind == FoldKind::CommentBlock)
        .collect();
    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0].start_line, 0);
    assert_eq!(comments[0].end_line, 1);
    assert_eq!(comments[0].summary, "… 1 lines · comment …");
    assert_eq!(comments[1].start_line, 7);
    assert_eq!(comments[1].end_line, 8);

    // Stable IDs across rebuilds.
    let other = FoldingModel::from_source(FOLD_SOURCE);
    assert_eq!(
        model
            .ranges()
            .iter()
            .map(|range| &range.id)
            .collect::<Vec<_>>(),
        other
            .ranges()
            .iter()
            .map(|range| &range.id)
            .collect::<Vec<_>>()
    );

    let mut folding = model.clone();
    let initial_lines = folding.visible_line_indices();
    assert_eq!(initial_lines, (0..12).collect::<Vec<_>>());
    assert!(folding.fold_at_line(3));
    assert!(folding.is_line_hidden(4));
    assert!(folding.is_line_hidden(5));
    assert!(!folding.is_line_hidden(2));
    assert!(!folding.is_line_hidden(6));
    let visible = folding.visible_lines();
    let alpha_row = visible.iter().find(|row| row.line == 2).unwrap();
    assert_eq!(
        alpha_row.placeholder.as_deref(),
        Some("… 3 lines · GENE Alpha …")
    );
    assert_eq!(alpha_row.folded_range, Some(alpha_index(&folding, "Alpha")));
    assert_eq!(alpha_row.hidden_count, 3);
    assert!(!visible.iter().any(|row| row.line == 3 || row.line == 5));
    assert_eq!(
        folding.placeholder_at_line(2),
        Some("… 3 lines · GENE Alpha …")
    );
    assert_eq!(folding.row_for_line(6), Some(3));
    assert_eq!(folding.source_line_for_row(3), Some(6));

    assert!(folding.toggle_at_line(2));
    assert!(!folding.is_line_hidden(4));
    assert!(!folding.has_folded());

    // Offset-based folding and fold_all/unfold_all.
    assert!(folding.fold_at_offset(offset_of(FOLD_SOURCE, "HALT")));
    assert!(folding.has_folded());
    folding.unfold_all();
    assert!(!folding.has_folded());
    folding.fold_all();
    assert_eq!(folding.folded_count(), folding.ranges().len());
    let all_folded = folding.visible_lines();
    assert!(!all_folded.iter().any(|row| row.line == 3));
    // Comment block inside folded Beta is hidden by the outer gene.
    assert!(folding.is_line_hidden(7) && folding.is_line_hidden(8));
    assert!(folding.is_id_folded(&model.ranges()[0].id));
    assert!(folding.is_id_folded(&model.ranges().last().unwrap().id));
}

fn alpha_index(folding: &FoldingModel, name: &str) -> usize {
    folding
        .ranges()
        .iter()
        .position(|range| range.kind == FoldKind::Gene && range.name == name)
        .expect("gene range")
}

#[test]
fn bracket_matching_nested_unbalanced_and_comments() {
    assert_eq!(auto_pair_for_open(OPEN_BRACKET), Some(']'));
    assert_eq!(
        bracket_at_offset("LOAD R0, POOL[2]", 14),
        Some(('[', SourceSpan::new(13, 14)))
    );
    let source =
        "GENE D\n    LOAD R0, POOL[2]\n    LOAD R1, [R2 + 3]\n    STORE R0, [R1 + [R2]]\nEND\n";
    let pool_open = offset_of(source, "POOL[") + 4;
    let matched = matching_bracket(source, pool_open).expect("POOL bracket pair");
    assert_eq!(matched.open, SourceSpan::new(pool_open, pool_open + 1));
    assert_eq!(
        matched.close,
        SourceSpan::new(
            offset_of(source, "POOL[2]") + 6,
            offset_of(source, "POOL[2]") + 7
        )
    );
    assert_eq!(
        bracket_highlight_spans(source, matched.close.end),
        matched.highlight_spans().to_vec()
    );

    // Nested brackets match innermost pairs outward.
    let nested = "a[b[c]d]";
    let outer_open = offset_of(nested, "[");
    let inner_open = offset_of(nested, "[c");
    let outer_match = matching_bracket(nested, outer_open).unwrap();
    assert_eq!(outer_match.close.start, offset_of(nested, "d]") + 1);
    let inner_match = matching_bracket(nested, inner_open).unwrap();
    assert_eq!(inner_match.close.start, offset_of(nested, "c]") + 1);
    assert_eq!(
        matching_bracket(nested, outer_match.close.start),
        Some(outer_match)
    );
    assert_eq!(bracket_pairs(nested).len(), 2);

    // Unbalanced brackets return None and are reported.
    let unbalanced = "[a[b]";
    assert!(matching_bracket(unbalanced, 0).is_none());
    assert!(matching_bracket(unbalanced, offset_of(unbalanced, "]")).is_some());
    assert_eq!(unmatched_brackets(unbalanced).len(), 1);
    assert!(matching_bracket("]", 0).is_none());
    assert_eq!(unmatched_brackets("]").len(), 1);

    // Brackets inside comments are ignored.
    let commented = "LOAD R0, POOL[1] ; [ not a bracket ]\n; ]\n";
    let comment_bracket = offset_of(commented, "[ not");
    assert!(bracket_at_offset(commented, comment_bracket).is_none());
    assert!(matching_bracket(commented, comment_bracket).is_none());
    assert!(bracket_highlight_spans(commented, comment_bracket).is_empty());
    let pool = offset_of(commented, "POOL[") + 4;
    let pair = matching_bracket(commented, pool).unwrap();
    assert_eq!(pair.close.start, offset_of(commented, "[1]") + 2);
    assert_eq!(bracket_pairs(commented).len(), 1);
    assert!(unmatched_brackets(commented).is_empty());

    // Parentheses/braces are not part of the grammar.
    assert!(auto_pair_for_open('(').is_none());
    assert!(auto_pair_for_close(')').is_none());
    assert!(matching_bracket("(x)", 0).is_none());
    assert!(matching_bracket("{x}", 0).is_none());
}

#[test]
fn line_duplicate_and_move_operations_preserve_selection_and_undo() {
    let mut document = EditorDocument::new("A\nB\nC\n");
    document.set_selection(Selection::caret(2));
    assert!(duplicate_line(&mut document));
    assert_eq!(document.source(), "A\nB\nB\nC\n");
    assert_eq!(document.selection(), Selection::caret(4));
    assert_eq!(document.history().undo_len(), 1);
    assert!(document.undo());
    assert_eq!(document.source(), "A\nB\nC\n");
    assert_eq!(document.selection(), Selection::caret(2));
    assert!(document.redo());

    // Multi-line selection duplicates the whole block and moves selection.
    let mut block = EditorDocument::new("A\nB\nC\n");
    block.set_selection(Selection::new(0, 4));
    assert!(duplicate_line(&mut block));
    assert_eq!(block.source(), "A\nB\nA\nB\nC\n");
    assert_eq!(block.selection(), Selection::new(4, 8));
    assert!(block.undo());
    assert_eq!(block.source(), "A\nB\nC\n");
    assert_eq!(block.selection(), Selection::new(0, 4));

    // Last line without newline.
    let mut last = EditorDocument::new("A\nB");
    last.set_selection(Selection::caret(3));
    assert!(duplicate_line(&mut last));
    assert_eq!(last.source(), "A\nB\nB");
    assert_eq!(last.selection(), Selection::caret(5));

    // Duplicate selection inserts a copy and selects it.
    let mut selection = EditorDocument::new("A\nB\nC\n");
    selection.set_selection(Selection::new(2, 3));
    assert!(duplicate_selection(&mut selection));
    assert_eq!(selection.source(), "A\nBB\nC\n");
    assert_eq!(selection.selection(), Selection::new(3, 4));

    // Move line up/down with caret and selection preservation.
    let mut moving = EditorDocument::new("A\nB\nC\n");
    moving.set_selection(Selection::new(2, 3));
    assert!(move_lines_up(&mut moving));
    assert_eq!(moving.source(), "B\nA\nC\n");
    assert_eq!(moving.selection(), Selection::new(0, 1));
    assert_eq!(moving.history().undo_len(), 1);
    assert!(moving.undo());
    assert_eq!(moving.source(), "A\nB\nC\n");
    assert_eq!(moving.selection(), Selection::new(2, 3));
    assert!(move_lines_down(&mut moving));
    assert_eq!(moving.source(), "A\nC\nB\n");
    assert_eq!(moving.selection(), Selection::new(4, 5));

    // No-op at document bounds creates no transaction.
    moving.set_selection(Selection::caret(0));
    let undo_len = moving.history().undo_len();
    assert!(!move_lines_up(&mut moving));
    assert_eq!(moving.history().undo_len(), undo_len);
    moving.set_selection(Selection::caret(4));
    assert!(!move_lines_down(&mut moving));
    assert_eq!(moving.history().undo_len(), undo_len);

    // Multi-line selection moves as a block (aliases preserve direction).
    let mut blocks = EditorDocument::new("A\nB\nC\n");
    blocks.set_selection(Selection::new(0, 4));
    assert!(move_selection_down(&mut blocks));
    assert_eq!(blocks.source(), "C\nA\nB\n");
    assert_eq!(blocks.selection(), Selection::new(2, 6));
    blocks.set_selection(Selection::new(2, 6));
    assert!(move_selection_up(&mut blocks));
    assert_eq!(blocks.source(), "A\nB\nC\n");
    assert_eq!(blocks.selection(), Selection::new(0, 4));

    // Last line without trailing newline moves correctly.
    let mut tail = EditorDocument::new("A\nB\nC");
    tail.set_selection(Selection::caret(4));
    assert!(move_lines_up(&mut tail));
    assert_eq!(tail.source(), "A\nC\nB");
    assert!(move_lines_up(&mut tail));
    assert_eq!(tail.source(), "C\nA\nB");
    tail.set_selection(Selection::caret(3));
    assert_eq!(tail.source(), "C\nA\nB");
    // bottom no-op
    let mut at_bottom = EditorDocument::new("A\nB\nC");
    at_bottom.set_selection(Selection::caret(4));
    assert!(!move_lines_down(&mut at_bottom));

    // Delete line wrapper stays one transaction.
    let mut deleting = EditorDocument::new("A\nB\nC\n");
    deleting.set_selection(Selection::caret(2));
    assert!(delete_current_line(&mut deleting));
    assert_eq!(deleting.source(), "A\nC\n");
    assert_eq!(deleting.history().undo_len(), 1);
}

#[test]
fn comment_toggle_handles_indent_blank_slash_and_multi_line() {
    let source = "GENE Demo\n    HALT\nEND\n";
    let mut document = EditorDocument::new(source);
    let halt = offset_of(source, "HALT");
    document.set_selection(Selection::caret(halt + 1));
    assert!(toggle_line_comment(&mut document));
    assert_eq!(document.source(), "GENE Demo\n    ; HALT\nEND\n");
    assert_eq!(document.selection().head(), halt + 1 + 2);
    assert_eq!(document.history().undo_len(), 1);
    assert!(toggle_line_comment(&mut document));
    assert_eq!(document.source(), source);
    assert_eq!(document.selection().head(), halt + 1);
    assert!(document.undo());
    assert_eq!(document.source(), "GENE Demo\n    ; HALT\nEND\n");
    assert!(document.redo());
    assert_eq!(document.source(), source);

    // Empty lines and // comments are untouched; all eligible lines toggle.
    let mixed = "    ADD\n\n    // keep\n    SUB\n";
    let mut document = EditorDocument::new(mixed);
    document.select_all();
    assert!(toggle_line_comment(&mut document));
    assert_eq!(document.source(), "    ; ADD\n\n    // keep\n    ; SUB\n");
    assert!(toggle_line_comment(&mut document));
    assert_eq!(document.source(), mixed);

    // Only // comments or blank lines -> no-op.
    let mut slash_only = EditorDocument::new("  // comment\n\n");
    slash_only.select_all();
    assert!(!toggle_line_comment(&mut slash_only));
    assert_eq!(slash_only.source(), "  // comment\n\n");

    // Multi-line selection with partial endpoints comments full lines.
    let mut partial = EditorDocument::new("    ADD\n    SUB\n");
    let start = offset_of(partial.source(), "ADD") + 1;
    partial.set_selection(Selection::new(start, start + 6));
    assert!(toggle_line_comment(&mut partial));
    assert_eq!(partial.source(), "    ; ADD\n    ; SUB\n");
    assert!(partial.undo());
    assert_eq!(partial.source(), "    ADD\n    SUB\n");
}

#[test]
fn auto_pairs_data_level_edits_skip_over_backspace_and_comments() {
    assert_eq!(AUTO_PAIRS.len(), 1);
    assert_eq!(AUTO_PAIRS[0].open, '[');
    assert_eq!(AUTO_PAIRS[0].close, ']');
    assert_eq!(auto_pair_for_close(']'), Some('['));
    assert!(auto_pair_for_open('{').is_none());
    assert!(auto_pair_for_open('(').is_none());

    let source = "LOAD R0, ";
    let result = handle_auto_pair(source, Selection::caret(source.len()), '[').expect("open");
    assert!(!result.wrapped_selection);
    assert!(!result.skipped_over);
    assert_eq!(result.edits.len(), 1);
    assert_eq!(apply_text_edits(source, &result.edits), "LOAD R0, []");
    assert_eq!(result.selection, Selection::caret(source.len() + 1));
    // Data-level only: source is untouched.
    assert_eq!(source, "LOAD R0, ");

    // Wrap selection.
    let wrap_source = "R1 + 2";
    let result = handle_auto_pair(wrap_source, Selection::new(0, 6), '[').expect("wrap");
    assert!(result.wrapped_selection);
    assert_eq!(result.edits.len(), 2);
    assert_eq!(apply_text_edits(wrap_source, &result.edits), "[R1 + 2]");
    assert_eq!(result.selection, Selection::new(1, 7));

    // Skip over existing closing bracket.
    let skip_source = "[]";
    let result = handle_auto_pair(skip_source, Selection::caret(1), ']').expect("skip");
    assert!(result.edits.is_empty());
    assert!(result.skipped_over);
    assert_eq!(result.selection, Selection::caret(2));
    assert!(handle_auto_pair("x", Selection::caret(1), ']').is_none());
    assert!(handle_auto_pair("[", Selection::caret(0), ']').is_none());

    // Backspace removes an empty pair.
    let result = handle_auto_backspace("[]", Selection::caret(1)).expect("delete pair");
    assert_eq!(result.edits.len(), 1);
    assert_eq!(apply_text_edits("[]", &result.edits), "");
    assert_eq!(result.selection, Selection::caret(0));
    assert!(handle_auto_backspace("[]", Selection::caret(2)).is_none());
    assert!(handle_auto_backspace("[]", Selection::new(0, 2)).is_none());

    // Inside comments auto-pairing is ignored.
    let comment = "; []\nHALT\n";
    assert!(is_offset_in_comment(comment, 3));
    assert!(!is_offset_in_comment(comment, 0));
    let inside = offset_of(comment, "[");
    assert!(handle_auto_pair(comment, Selection::caret(inside), '[').is_none());
    assert!(handle_auto_pair(comment, Selection::caret(inside + 1), ']').is_none());
    assert!(handle_auto_backspace(comment, Selection::caret(inside + 1)).is_none());
    let code_offset = offset_of(comment, "HALT");
    assert!(handle_auto_pair(comment, Selection::caret(code_offset), '[').is_some());
}

#[test]
fn power_tools_deterministic_and_scale_to_4096_instructions() {
    let mut lines = Vec::with_capacity(4098);
    lines.push("GENE Big".to_string());
    for _ in 0..4096 {
        lines.push("    ADD R0, R1, R2".to_string());
    }
    lines.push("END".to_string());
    let source = lines.join("\n");
    let options = FindOptions::default().with_case_sensitive(true);
    let started = Instant::now();

    let matches = find_matches(&source, "ADD", options);
    assert_eq!(matches.len(), 4096);
    assert_eq!(matches.last().unwrap().line, 4097);

    let outline = OutlineModel::from_source(&source);
    let gene = outline
        .symbols()
        .iter()
        .find(|symbol| symbol.kind == OutlineSymbolKind::Gene)
        .expect("gene symbol");
    assert_eq!(gene.instruction_count, Some(4096));

    let mut folding = FoldingModel::from_source(&source);
    assert_eq!(folding.ranges().len(), 1);
    folding.fold_all();
    let visible = folding.visible_lines();
    assert_eq!(visible.len(), 1);
    assert!(visible[0].placeholder.is_some());

    let pair_source = "    LOAD R0, [R1 + 2]";
    let open = offset_of(pair_source, "[");
    assert!(matching_bracket(pair_source, open).is_some());

    let mut document = EditorDocument::new(&source);
    document.set_selection(Selection::caret(0));
    assert!(toggle_line_comment(&mut document));
    assert!(document.undo());
    assert_eq!(document.source(), source);

    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(5),
        "4096-instruction navigation/power tools took {elapsed:?}"
    );

    // Repeated runs produce identical data.
    let a = find_matches(&source, "ADD", options);
    let b = find_matches(&source, "ADD", options);
    assert_eq!(a, b);
    let model_a = OutlineModel::from_source(&source);
    let model_b = OutlineModel::from_source(&source);
    assert_eq!(model_a, model_b);
}
