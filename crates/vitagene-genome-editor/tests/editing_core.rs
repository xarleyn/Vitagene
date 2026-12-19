//! Tests for the VIT-125 editing core: text buffer, selection, history,
//! keyboard/mouse data operations, IME composition and document revisions.

use std::time::{Duration, Instant};

use vitagene_genome_editor::buffer::{
    DEFAULT_INDENT_WIDTH, EditError, EditHistory, EditTransaction, Selection, SelectionDirection,
    SelectionSet, TextBuffer, TextChange, TextPosition, TransactionKind,
};
use vitagene_genome_editor::syntax::SourceSpan;
use vitagene_genome_editor::{EditorDocument, document::DocumentError};
use vitagene_genome_lab::GenomeLab;

const MINIMAL_GENOME: &str = "GENE Idle\n    HALT\nEND\n";

#[test]
fn newline_normalization_and_line_index() {
    let buffer = TextBuffer::new("GENE Idle\r\n    HALT\rEND\r\n");
    assert_eq!(buffer.as_str(), "GENE Idle\n    HALT\nEND\n");
    assert_eq!(buffer.byte_len(), 23);
    assert_eq!(buffer.line_count(), 4);
    assert_eq!(buffer.line_text(0), Some("GENE Idle"));
    assert_eq!(buffer.line_text(1), Some("    HALT"));
    assert_eq!(buffer.line_text(2), Some("END"));
    assert_eq!(buffer.line_text(3), Some(""));
    assert_eq!(buffer.line_start(0), 0);
    assert_eq!(buffer.line_end(0), 9);
    assert_eq!(buffer.line_end_including_newline(0), 10);
    assert_eq!(buffer.line_start(19), 19);
    assert_eq!(buffer.line_end(19), 22);
    assert_eq!(buffer.slice(SourceSpan::new(0, 4)), Some("GENE"));
    assert_eq!(buffer.slice(SourceSpan::new(2, 1)), None);
    assert_eq!(
        buffer.line_range_with_newline(1),
        Some(SourceSpan::new(10, 19))
    );
}

#[test]
fn utf8_offsets_utf16_columns_and_graphemes() {
    let text = "a\u{1F600}e\u{301}b";
    let buffer = TextBuffer::new(text);
    // a=1, emoji=4, e=1, combining acute=2, b=1.
    assert_eq!(buffer.byte_len(), 9);

    let after_a = buffer.offset_to_position(1).unwrap();
    assert_eq!(
        after_a,
        TextPosition {
            line: 0,
            column: 1,
            column_utf16: 1
        }
    );
    let after_emoji = buffer.offset_to_position(5).unwrap();
    assert_eq!(after_emoji.column, 5);
    assert_eq!(after_emoji.column_utf16, 3);
    assert_eq!(
        buffer.position_to_offset(TextPosition {
            line: 0,
            column: 5,
            column_utf16: 3
        }),
        Some(5)
    );
    // A UTF-16 column inside a surrogate pair clamps to the code point start.
    assert_eq!(buffer.position_to_offset_utf16(0, 2), Some(1));
    assert_eq!(
        buffer.offset_to_position(6),
        Some(TextPosition {
            line: 0,
            column: 6,
            column_utf16: 4,
        })
    );
    assert!(buffer.offset_to_position(2).is_none());
    assert!(buffer.offset_to_position(99).is_none());

    assert_eq!(buffer.next_grapheme_boundary(0), 1); // a
    assert_eq!(buffer.next_grapheme_boundary(1), 5); // emoji
    assert_eq!(buffer.next_grapheme_boundary(5), 8); // e + combining mark
    assert_eq!(buffer.next_grapheme_boundary(8), 9); // b
    assert_eq!(buffer.prev_grapheme_boundary(9), 8);
    assert_eq!(buffer.prev_grapheme_boundary(8), 5);
    assert_eq!(buffer.prev_grapheme_boundary(5), 1);
    assert_eq!(buffer.prev_grapheme_boundary(1), 0);

    let mut edit = TextBuffer::new("e\u{301}\u{1F600}");
    edit.set_selection(Selection::caret(edit.byte_len()));
    assert!(edit.backspace());
    assert_eq!(edit.as_str(), "e\u{301}");
    assert_eq!(edit.selection(), Selection::caret(3));
    assert!(edit.backspace());
    assert_eq!(edit.as_str(), "");
    assert_eq!(edit.selection(), Selection::caret(0));

    let mut forward = TextBuffer::new("e\u{301}\u{1F600}x");
    forward.set_selection(Selection::caret(0));
    assert!(forward.delete_forward());
    assert_eq!(forward.as_str(), "\u{1F600}x");
    assert!(forward.delete_forward());
    assert_eq!(forward.as_str(), "x");
}

#[test]
fn zwj_flags_and_hangul_grapheme_boundaries() {
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    let buffer = TextBuffer::new(format!("{family}x"));
    assert_eq!(buffer.next_grapheme_boundary(0), family.len());
    assert_eq!(
        buffer.prev_grapheme_boundary(family.len() + 1),
        family.len()
    );

    let flag_us = "\u{1F1FA}\u{1F1F8}";
    let flag_gb = "\u{1F1EC}\u{1F1E7}";
    let flags = format!("{flag_us}{flag_gb}");
    let buffer = TextBuffer::new(&flags);
    assert_eq!(buffer.next_grapheme_boundary(0), flag_us.len());
    assert_eq!(buffer.next_grapheme_boundary(flag_us.len()), flags.len());
    assert_eq!(buffer.prev_grapheme_boundary(flags.len()), flag_us.len());
    assert_eq!(buffer.prev_grapheme_boundary(flag_us.len()), 0);

    let mut hangul = TextBuffer::new("\u{1100}\u{1161}\u{11A8}");
    hangul.set_selection(Selection::caret(hangul.byte_len()));
    assert!(hangul.backspace());
    assert_eq!(hangul.as_str(), "");
}

#[test]
fn word_boundaries_for_identifiers_numbers_and_comments() {
    let buffer = TextBuffer::new("GENE Idle_2 ; comment 0x1F\n    HALT\n");
    let gene_end = buffer.as_str().find(' ').unwrap();
    assert_eq!(buffer.word_right(0), gene_end);
    let idle_start = buffer.as_str().find("Idle_2").unwrap();
    let idle_end = idle_start + "Idle_2".len();
    assert_eq!(buffer.word_left(idle_end), idle_start);
    assert_eq!(buffer.word_right(idle_start), idle_end);
    assert_eq!(buffer.grapheme_word_left(idle_end), idle_start);
    assert_eq!(buffer.grapheme_word_right(idle_start), idle_end);

    let comment_start = buffer.as_str().find("comment").unwrap();
    let comment_end = comment_start + "comment".len();
    assert_eq!(buffer.word_right(comment_start), comment_end);
    assert_eq!(buffer.word_left(comment_end), comment_start);
    let hex_start = buffer.as_str().find("0x1F").unwrap();
    let hex_end = hex_start + "0x1F".len();
    assert_eq!(buffer.word_right(hex_start), hex_end);
    assert_eq!(buffer.word_left(hex_end), hex_start);

    let word = buffer.word_span_at(idle_start + 1).unwrap();
    assert_eq!(buffer.slice(word), Some("Idle_2"));
}

#[test]
fn selection_direction_normalization_and_set() {
    let backward = Selection::new(5, 2);
    assert!(backward.is_backward());
    assert_eq!(backward.direction(), SelectionDirection::Backward);
    assert_eq!(backward.span(), SourceSpan::new(2, 5));
    assert_eq!(backward.start(), 2);
    assert_eq!(backward.end(), 5);
    assert_eq!(backward.normalized(), Selection::new(2, 5));
    assert_eq!(backward.collapse(), Selection::caret(2));
    assert_eq!(backward.extend_to(7), Selection::new(5, 7));
    assert_eq!(backward.collapse_to(4), Selection::caret(4));

    let forward = Selection::new(2, 5);
    assert!(forward.is_forward());
    assert_eq!(forward.direction(), SelectionDirection::Forward);
    assert!(Selection::caret(3).is_caret());

    let mut set = SelectionSet::new(Selection::new(5, 2));
    set.add(Selection::new(3, 6));
    set.add(Selection::caret(8));
    assert_eq!(set.len(), 3);
    let normalized = set.normalized();
    assert_eq!(normalized.len(), 2);
    assert_eq!(normalized.primary(), Selection::new(2, 6));
    assert_eq!(normalized.secondary(), &[Selection::caret(8)]);
}

#[test]
fn low_level_edit_validation_and_crlf_paste() {
    let mut buffer = TextBuffer::new("abc");
    assert_eq!(
        buffer.replace(SourceSpan::new(0, 9), "x"),
        Err(EditError::OutOfBounds { offset: 9, len: 3 })
    );
    assert_eq!(
        buffer.replace(SourceSpan::new(2, 1), "x"),
        Err(EditError::InvertedSpan { start: 2, end: 1 })
    );
    let mut unicode = TextBuffer::new("\u{00E9}");
    assert_eq!(
        unicode.replace(SourceSpan::new(0, 1), "x"),
        Err(EditError::NotCharBoundary { offset: 1 })
    );
    assert_eq!(unicode.as_str(), "\u{00E9}");
    assert_eq!(buffer.as_str(), "abc");

    assert_eq!(buffer.insert(1, "X"), Ok(true));
    assert_eq!(buffer.as_str(), "aXbc");
    assert_eq!(buffer.delete(SourceSpan::new(1, 2)), Ok(true));
    assert_eq!(buffer.as_str(), "abc");

    let mut pasted = TextBuffer::new("a");
    pasted.set_selection(Selection::caret(1));
    assert!(pasted.paste("b\r\nc\rd"));
    assert_eq!(pasted.as_str(), "ab\nc\nd");
    assert_eq!(pasted.line_count(), 3);
    assert_eq!(pasted.selection(), Selection::caret(pasted.byte_len()));
    assert!(pasted.undo());
    assert_eq!(pasted.as_str(), "a");
    assert_eq!(pasted.selection(), Selection::caret(1));
}

#[test]
fn clipboard_cut_paste_and_single_transaction_undo_redo() {
    let mut buffer = TextBuffer::new(MINIMAL_GENOME);
    buffer.set_selection(Selection::new(0, 4));
    assert_eq!(buffer.copy().as_deref(), Some("GENE"));
    assert_eq!(buffer.slice(buffer.selection().span()), Some("GENE"));

    assert!(buffer.paste("GENOME"));
    assert_eq!(buffer.as_str(), "GENOME Idle\n    HALT\nEND\n");
    assert_eq!(buffer.selection(), Selection::caret(6));
    assert_eq!(buffer.history().undo_len(), 1);

    assert!(buffer.undo());
    assert_eq!(buffer.as_str(), MINIMAL_GENOME);
    assert_eq!(buffer.selection(), Selection::new(0, 4));
    assert_eq!(buffer.history().redo_len(), 1);

    assert!(buffer.redo());
    assert_eq!(buffer.as_str(), "GENOME Idle\n    HALT\nEND\n");
    assert_eq!(buffer.selection(), Selection::caret(6));

    buffer.set_selection(Selection::new(0, 6));
    assert_eq!(buffer.cut().as_deref(), Some("GENOME"));
    assert_eq!(buffer.as_str(), " Idle\n    HALT\nEND\n");
    assert_eq!(buffer.selection(), Selection::caret(0));
    assert!(buffer.undo());
    assert_eq!(buffer.as_str(), "GENOME Idle\n    HALT\nEND\n");
}

#[test]
fn explicit_transactions_group_and_redo_is_cleared() {
    let mut buffer = TextBuffer::new("abc");
    buffer.set_selection(Selection::caret(1));

    buffer.begin_transaction(TransactionKind::Format);
    assert_eq!(buffer.replace(SourceSpan::new(0, 3), "xyz"), Ok(true));
    assert_eq!(buffer.insert(0, "!"), Ok(true));
    assert!(!buffer.can_undo());
    assert!(buffer.end_transaction());
    assert_eq!(buffer.as_str(), "!xyz");
    assert_eq!(buffer.history().undo_len(), 1);
    assert_eq!(buffer.revision(), 3);

    assert!(buffer.undo());
    assert_eq!(buffer.as_str(), "abc");
    assert_eq!(buffer.history().redo_len(), 1);

    assert!(buffer.insert_char('z'));
    assert_eq!(buffer.history().redo_len(), 0);
    assert!(!buffer.redo());
    assert_eq!(buffer.as_str(), "azbc");
}

#[test]
fn typing_creates_separate_undo_steps_and_limits_evict_old() {
    let mut buffer = TextBuffer::new("");
    assert!(buffer.insert_char('a'));
    assert!(buffer.insert_char('b'));
    assert_eq!(buffer.as_str(), "ab");
    assert_eq!(buffer.history().undo_len(), 2);
    assert!(buffer.undo());
    assert_eq!(buffer.as_str(), "a");
    assert_eq!(buffer.selection(), Selection::caret(1));
    assert!(buffer.undo());
    assert_eq!(buffer.as_str(), "");
    assert_eq!(buffer.selection(), Selection::caret(0));

    let mut history = EditHistory::with_limits(10, 3);
    for ch in ['a', 'b', 'c', 'd', 'e'] {
        history.record_transaction(EditTransaction::new(
            TransactionKind::Typing,
            vec![TextChange::Insert {
                offset: 0,
                text: ch.to_string(),
            }],
            Selection::caret(0),
            Selection::caret(1),
        ));
    }
    assert_eq!(history.undo_len(), 3);
    assert!(history.bytes_used() <= 3);
    let latest = history.pop_undo_transaction().unwrap();
    assert_eq!(
        latest.changes,
        vec![TextChange::Insert {
            offset: 0,
            text: "e".to_string()
        }]
    );

    let mut count_limited = EditHistory::with_limits(2, 1024);
    for ch in ['a', 'b', 'c'] {
        count_limited.record(TextChange::Insert {
            offset: 0,
            text: ch.to_string(),
        });
    }
    assert_eq!(count_limited.undo_len(), 2);
    assert_eq!(count_limited.bytes_used(), 2);
}

#[test]
fn backspace_delete_word_line_and_comments() {
    let source = "GENE Idle ; note\n    HALT\nEND\n";
    let mut buffer = TextBuffer::new(source);
    let halt_end = buffer.as_str().find("HALT").unwrap() + 4;
    buffer.set_selection(Selection::caret(halt_end));
    assert!(buffer.backspace_word());
    assert_eq!(buffer.as_str(), "GENE Idle ; note\n    \nEND\n");
    assert_eq!(
        buffer.selection(),
        Selection::caret(buffer.line_range(1).unwrap().start + DEFAULT_INDENT_WIDTH)
    );

    assert!(buffer.delete_line());
    assert_eq!(buffer.as_str(), "GENE Idle ; note\nEND\n");

    let mut forward = TextBuffer::new("one two three");
    forward.set_selection(Selection::caret(0));
    assert!(forward.delete_word_forward());
    assert_eq!(forward.as_str(), " two three");
    assert!(forward.delete_to_line_end());
    assert_eq!(forward.as_str(), "");
}

#[test]
fn enter_auto_indent_preserves_leading_whitespace_and_comments() {
    let mut buffer = TextBuffer::new("GENE Idle\n    HALT ; keep\nEND\n");
    let end_of_halt = buffer.as_str().find(" ; keep").unwrap();
    buffer.set_selection(Selection::caret(end_of_halt));
    assert!(buffer.insert_newline());
    assert_eq!(buffer.as_str(), "GENE Idle\n    HALT\n     ; keep\nEND\n");
    assert_eq!(
        buffer.selection(),
        Selection::caret(end_of_halt + 1 + DEFAULT_INDENT_WIDTH)
    );

    let mut tabbed = TextBuffer::new("GENE Idle\n\tHALT\nEND\n");
    let line_end = tabbed.as_str().find("\nEND").unwrap();
    tabbed.set_selection(Selection::caret(line_end));
    assert!(tabbed.insert_newline());
    assert_eq!(tabbed.as_str(), "GENE Idle\n\tHALT\n\t\nEND\n");
}

#[test]
fn tab_and_shift_tab_indent_dedent_selection_and_caret() {
    let original = "GENE\nHALT\nEND\n";
    let mut buffer = TextBuffer::new(original);
    buffer.set_selection(Selection::new(0, buffer.byte_len()));
    assert!(buffer.tab());
    assert_eq!(buffer.as_str(), "    GENE\n    HALT\n    END\n");
    assert_eq!(buffer.history().undo_len(), 1);
    assert!(buffer.undo());
    assert_eq!(buffer.as_str(), original);
    assert_eq!(buffer.selection(), Selection::new(0, original.len()));

    buffer.set_selection(Selection::new(0, buffer.byte_len()));
    assert!(buffer.tab());
    assert_eq!(buffer.as_str(), "    GENE\n    HALT\n    END\n");
    buffer.set_selection(Selection::new(0, buffer.byte_len()));
    assert!(buffer.shift_tab());
    assert_eq!(buffer.as_str(), original);

    let mut partial = TextBuffer::new("  HALT\n    END\n");
    partial.set_selection(Selection::new(0, partial.byte_len()));
    assert!(partial.shift_tab());
    assert_eq!(partial.as_str(), "HALT\nEND\n");

    let mut caret = TextBuffer::new("ab");
    caret.set_selection(Selection::caret(1));
    assert!(caret.tab());
    assert_eq!(caret.as_str(), "a   b");
    assert_eq!(caret.selection(), Selection::caret(4));
    assert!(caret.undo());
    assert_eq!(caret.as_str(), "ab");
}

#[test]
fn arrow_word_line_document_and_page_navigation_with_extension() {
    let mut buffer = TextBuffer::new("one two\nthree\nfour");
    buffer.set_selection(Selection::caret(0));
    assert_eq!(buffer.move_right(false), Selection::caret(1));
    assert_eq!(buffer.move_right(true), Selection::new(1, 2));
    assert_eq!(buffer.move_left(false), Selection::caret(1));
    assert_eq!(buffer.move_word_right(false), Selection::caret(3));
    assert_eq!(buffer.move_word_left(false), Selection::caret(0));
    assert_eq!(buffer.move_line_end(false), Selection::caret(7));
    assert_eq!(buffer.move_down(false), Selection::caret(13));
    assert_eq!(buffer.move_up(false), Selection::caret(7));
    assert_eq!(buffer.move_document_end(true), Selection::new(7, 18));
    assert_eq!(buffer.move_document_start(false), Selection::caret(0));

    buffer.set_selection(Selection::caret(10));
    assert_eq!(buffer.move_line_start(false), Selection::caret(8));
    assert_eq!(buffer.move_line_end(true), Selection::new(8, 13));
    assert_eq!(buffer.move_line_start(false), Selection::caret(8));
    assert_eq!(buffer.move_page_down(1, false), Selection::caret(14));
    assert_eq!(buffer.page_up(false), Selection::caret(0));
    assert_eq!(buffer.page_down(false), Selection::caret(14));
}

#[test]
fn mouse_click_drag_double_and_triple_click() {
    let source = "GENE Idle_2 ; note\n    HALT\nEND\n";
    let mut buffer = TextBuffer::new(source);
    assert_eq!(buffer.click(2), Selection::caret(2));
    assert_eq!(buffer.click_extend(7), Selection::new(2, 7));
    assert_eq!(buffer.drag_to(5), Selection::new(2, 5));
    assert_eq!(buffer.drag(1, 4), Selection::new(1, 4));

    let word = buffer.double_click(1);
    assert_eq!(buffer.slice(word.span()), Some("GENE"));
    assert_eq!(word, Selection::new(0, 4));

    let idle = buffer.as_str().find("Idle_2").unwrap();
    let idle_word = buffer.double_click(idle + 2);
    assert_eq!(buffer.slice(idle_word.span()), Some("Idle_2"));

    let halt = buffer.as_str().find("HALT").unwrap();
    let line = buffer.triple_click(halt);
    assert_eq!(buffer.slice(line.span()), Some("    HALT\n"));

    let mut cluster = TextBuffer::new("e\u{301}x");
    assert_eq!(cluster.click(1), Selection::caret(0));
}

#[test]
fn ime_composition_preedit_commit_cancel_and_undo() {
    let mut buffer = TextBuffer::new("GENE Idle");
    buffer.set_selection(Selection::new(5, 9));
    assert!(buffer.start_composition());
    assert!(buffer.is_composing());
    assert!(buffer.update_composition("\u{306B}\u{307B}"));
    let preedit = buffer.composition().unwrap();
    assert_eq!(preedit.start(), 5);
    assert_eq!(preedit.preedit(), "\u{306B}\u{307B}");
    assert_eq!(
        buffer.preedit_range(),
        Some(SourceSpan::new(5, 5 + "\u{306B}\u{307B}".len()))
    );
    assert_eq!(buffer.display_text(), "GENE \u{306B}\u{307B}");
    assert_eq!(buffer.as_str(), "GENE Idle");
    assert_eq!(buffer.history().undo_len(), 0);

    assert!(buffer.commit_composition("\u{65E5}\u{672C}"));
    assert_eq!(buffer.as_str(), "GENE \u{65E5}\u{672C}");
    assert_eq!(
        buffer.selection(),
        Selection::caret(5 + "\u{65E5}\u{672C}".len())
    );
    assert!(!buffer.is_composing());
    assert_eq!(buffer.history().undo_len(), 1);

    assert!(buffer.undo());
    assert_eq!(buffer.as_str(), "GENE Idle");
    assert_eq!(buffer.selection(), Selection::new(5, 9));

    let mut cancelled = TextBuffer::new("abc");
    cancelled.set_selection(Selection::caret(1));
    assert!(cancelled.start_composition());
    assert!(cancelled.update_composition("xyz"));
    assert!(cancelled.cancel_composition());
    assert!(!cancelled.is_composing());
    assert_eq!(cancelled.as_str(), "abc");
    assert_eq!(cancelled.selection(), Selection::caret(1));
    assert_eq!(cancelled.history().undo_len(), 0);

    assert!(cancelled.start_composition());
    assert!(cancelled.update_composition("ab"));
    assert!(cancelled.commit_preedit());
    assert_eq!(cancelled.as_str(), "aabbc");
}

#[test]
fn document_dirty_revision_commit_and_explicit_rollback() {
    let mut document = EditorDocument::new("GENE Idle\n    HALT\nEND\n");
    assert_eq!(document.revision(), 1);
    assert!(!document.is_dirty());
    assert_eq!(document.commit(), 1);

    assert!(document.insert_text("; header\n"));
    assert!(document.is_dirty());
    assert_eq!(document.revision(), 2);
    assert_eq!(document.source(), "; header\nGENE Idle\n    HALT\nEND\n");
    assert!(document.undo());
    assert_eq!(document.source(), "GENE Idle\n    HALT\nEND\n");
    assert!(!document.is_dirty());
    assert!(document.redo());
    assert!(document.is_dirty());

    assert!(document.revert());
    assert!(!document.is_dirty());
    assert_eq!(document.source(), "GENE Idle\n    HALT\nEND\n");

    assert!(document.insert_text("; again\n"));
    let revision = document.commit();
    assert!(!document.is_dirty());
    assert_eq!(revision, document.revision());
    assert_eq!(document.saved_source(), document.source());
    assert!(!document.rollback());
    assert!(!document.is_dirty());
}

#[test]
fn document_draft_validation_stale_guard_and_no_implicit_rollback() {
    let mut lab = GenomeLab::new();
    let draft = lab.create_draft(MINIMAL_GENOME).unwrap();
    let draft_id = draft.id();
    let revision_1 = draft.revision();

    let mut document = EditorDocument::new(MINIMAL_GENOME);
    document.bind_draft(draft_id, revision_1);
    assert_eq!(document.draft_id(), Some(draft_id));
    assert_eq!(document.draft_revision(), Some(revision_1));

    let validation_1 = lab.validate_draft(draft_id).unwrap();
    assert!(validation_1.is_valid());
    assert!(document.accept_validation_revision(&validation_1).is_ok());
    assert_eq!(document.validation(), Some(&validation_1));
    assert_eq!(document.accepted_validation(), Some(&validation_1));

    // Editing invalidates the accepted validation but never rolls back by itself.
    assert!(document.insert_text("; edited\n"));
    assert!(document.is_dirty());
    assert!(document.validation().is_none());
    let edited_source = document.source().to_string();
    assert_eq!(
        document.accept_validation_revision(&validation_1),
        Err(DocumentError::StaleDocumentRevision {
            current: document.revision(),
            validated: 1,
        })
    );
    assert_eq!(document.source(), edited_source);
    assert!(document.is_dirty());

    // Commit the edit through the authoritative Genome Lab draft FSM.
    let draft_2 = lab
        .edit_draft(draft_id, revision_1, document.source().to_string())
        .unwrap();
    let revision_2 = draft_2.revision();
    assert_eq!(revision_2.raw(), revision_1.raw() + 1);
    let validation_2 = lab.validate_draft(draft_id).unwrap();

    // Old response is stale against the new draft revision.
    assert_eq!(
        document.accept_validation_revision(&validation_2),
        Err(DocumentError::StaleDraftRevision {
            current: revision_1,
            response: revision_2,
        })
    );
    assert_eq!(document.source(), edited_source);

    document.bind_draft(draft_id, revision_2);
    assert!(!document.is_dirty());
    assert_eq!(
        document.accept_validation_revision(&validation_1),
        Err(DocumentError::StaleDraftRevision {
            current: revision_2,
            response: revision_1,
        })
    );
    assert_eq!(document.source(), edited_source);
    assert!(document.accept_validation_revision(&validation_2).is_ok());
    assert_eq!(document.validation(), Some(&validation_2));

    // Explicit rollback restores the bound baseline and clears validation.
    assert!(document.backspace());
    assert!(document.is_dirty());
    assert!(document.rollback());
    assert_eq!(document.source(), edited_source);
    assert!(!document.is_dirty());
    assert!(document.validation().is_none());
}

#[test]
fn document_rejects_validation_for_another_draft() {
    let mut lab = GenomeLab::new();
    let draft_a = lab.create_draft(MINIMAL_GENOME).unwrap();
    let draft_b = lab.create_draft(MINIMAL_GENOME).unwrap();
    let validation_b = lab.validate_draft(draft_b.id()).unwrap();

    let mut document = EditorDocument::new(MINIMAL_GENOME);
    assert_eq!(
        document.accept_validation_revision(&validation_b),
        Err(DocumentError::NoDraftBound)
    );
    document.bind_draft(draft_a.id(), draft_a.revision());
    assert_eq!(
        document.accept_validation_revision(&validation_b),
        Err(DocumentError::DraftMismatch {
            expected: draft_a.id(),
            response: draft_b.id(),
        })
    );
    assert!(document.validation().is_none());
    assert_eq!(document.source(), MINIMAL_GENOME);
}

#[test]
fn randomized_operations_match_reference_text_index_and_undo_redo() {
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            self.0
        }
        fn pick(&mut self, len: usize) -> usize {
            (self.next() as usize) % len
        }
    }

    fn boundaries(text: &str) -> Vec<usize> {
        let mut offsets: Vec<usize> = text.char_indices().map(|(index, _)| index).collect();
        offsets.push(text.len());
        offsets
    }

    fn assert_index_matches(buffer: &TextBuffer) {
        let lines: Vec<&str> = buffer.as_str().split('\n').collect();
        assert_eq!(lines.len(), buffer.line_count());
        for (index, line) in lines.iter().enumerate() {
            let span = buffer.line_range(index).unwrap();
            assert_eq!(buffer.slice(span), Some(*line));
        }
        for offset in boundaries(buffer.as_str()) {
            let position = buffer.offset_to_position(offset).unwrap();
            assert_eq!(
                position.column,
                offset - buffer.line_range(position.line).unwrap().start
            );
            assert_eq!(buffer.position_to_offset(position), Some(offset));
        }
    }

    let inserted_samples = [
        "a",
        "XY",
        "\r\n",
        "\u{1F600}",
        "e\u{301}",
        "; comment\n",
        "    HALT\n",
    ];
    let mut rng = Lcg(0x12_34_56_78_9A_BC_DE_F0);
    let mut model = String::from("GENE Idle\n    HALT\nEND\n");
    let mut buffer = TextBuffer::new(&model);
    let mut before_states: Vec<String> = Vec::new();
    let mut after_states: Vec<String> = Vec::new();

    for _ in 0..240 {
        let before = model.clone();
        let choice = rng.next() % 4;
        let inserted = inserted_samples[rng.pick(inserted_samples.len())];
        let normalized = vitagene_genome_editor::buffer::normalize_newlines(inserted);
        match choice {
            0 => {
                let offsets = boundaries(&model);
                let offset = offsets[rng.pick(offsets.len())];
                let _ = buffer.insert(offset, inserted).unwrap();
                model.insert_str(offset, &normalized);
            }
            1 => {
                let offsets = boundaries(&model);
                let a = offsets[rng.pick(offsets.len())];
                let b = offsets[rng.pick(offsets.len())];
                let (start, end) = if a <= b { (a, b) } else { (b, a) };
                let _ = buffer
                    .replace(SourceSpan::new(start, end), inserted)
                    .unwrap();
                model.replace_range(start..end, &normalized);
            }
            2 => {
                let offsets = boundaries(&model);
                let a = offsets[rng.pick(offsets.len())];
                let b = offsets[rng.pick(offsets.len())];
                let (start, end) = if a <= b { (a, b) } else { (b, a) };
                let _ = buffer.delete(SourceSpan::new(start, end)).unwrap();
                model.replace_range(start..end, "");
            }
            _ => {
                let offsets = boundaries(&model);
                let a = offsets[rng.pick(offsets.len())];
                let b = offsets[rng.pick(offsets.len())];
                let span = if a <= b { a..b } else { b..a };
                buffer.set_selection(Selection::new(span.start, span.end));
                let _ = buffer.paste(inserted);
                model.replace_range(span, &normalized);
            }
        }
        assert_eq!(buffer.as_str(), model);
        assert_index_matches(&buffer);
        if model != before {
            before_states.push(before);
            after_states.push(model.clone());
        }
    }

    assert!(before_states.len() <= 256);
    let mut undone = 0usize;
    while buffer.undo() {
        undone += 1;
        assert_eq!(buffer.as_str(), before_states[before_states.len() - undone]);
        assert_index_matches(&buffer);
    }
    assert_eq!(undone, before_states.len());
    assert_eq!(buffer.as_str(), "GENE Idle\n    HALT\nEND\n");

    let mut redone = 0usize;
    while buffer.redo() {
        assert_eq!(buffer.as_str(), after_states[redone]);
        assert_index_matches(&buffer);
        redone += 1;
    }
    assert_eq!(redone, after_states.len());
    assert_eq!(buffer.as_str(), model);
}

#[test]
fn performance_smoke_4096_lines_without_quadratic_index_rebuild() {
    let mut source = String::new();
    for index in 0..4096 {
        source.push_str("GENE_G");
        source.push_str(&index.to_string());
        source.push_str(" ; instruction ");
        source.push_str(&index.to_string());
        source.push('\n');
    }
    let started = Instant::now();
    let mut buffer = TextBuffer::new(source);
    assert_eq!(buffer.line_count(), 4097);

    // Offset/position lookups use the binary-searched line index.
    let end = buffer.byte_len();
    for _ in 0..4096 {
        let position = buffer.offset_to_position(end).unwrap();
        assert_eq!(position.line, 4096);
        assert_eq!(buffer.position_to_offset(position), Some(end));
    }

    // Appending at the end stays linear in the appended bytes.
    buffer.set_selection(Selection::caret(buffer.byte_len()));
    for _ in 0..1024 {
        assert!(buffer.insert_char('x'));
    }

    // Spread edits over the line table and verify the index stays consistent.
    for step in 0..256usize {
        let line = (step * 17) % buffer.line_count();
        let offset = buffer.line_range(line).unwrap().start;
        buffer.set_selection(Selection::caret(offset));
        assert!(buffer.insert_char(';'));
    }
    let actual_lines: Vec<&str> = buffer.as_str().split('\n').collect();
    assert_eq!(actual_lines.len(), buffer.line_count());
    for (index, line) in actual_lines.iter().enumerate() {
        assert_eq!(buffer.line_text(index), Some(*line));
    }

    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(10),
        "editing 4096-line buffer took {elapsed:?}"
    );
}
