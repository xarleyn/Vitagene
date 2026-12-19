//! Tests for the VIT-132 Genome Explorer UI model and GPUI panel smoke.

use gpui::TestApp;
use vitagene_genome_editor::{
    BitFieldKind, EditorDocument, ExplorerError, ExplorerView, NumberFormat, ViewStatus,
    format_word_hex,
};
use vitagene_ui_editor::theme::EditorLanguage;
use vitagene_ui_editor::{
    EXPLORER_SELECTED_MARKER, ExplorerLayout, ExplorerModel, ExplorerPanel, ExplorerStrings,
};

const SOURCE: &str = "CONST 0.5\nGENE Demo PRIORITY 1 COST 0.0\nloop:\n    ADD R0, R1, 5\n    .word 0xFC000001\n    HALT\nEND\n";
const MINIMAL: &str = "GENE Demo\n    HALT\nEND\n";

fn offset_of(source: &str, needle: &str) -> usize {
    source.find(needle).expect("needle in source")
}

#[test]
fn model_layout_format_language_and_selection_sync() {
    let mut model = ExplorerModel::new(SOURCE);
    assert_eq!(model.layout(), ExplorerLayout::All);
    assert_eq!(model.number_format(), NumberFormat::Hex);
    assert_eq!(model.language(), EditorLanguage::En);
    for view in ExplorerView::ALL {
        assert!(ExplorerLayout::All.shows(view));
    }
    assert!(ExplorerLayout::Assembly.shows(ExplorerView::Assembly));
    assert!(!ExplorerLayout::Assembly.shows(ExplorerView::RawWords));
    assert!(!ExplorerLayout::Assembly.shows(ExplorerView::BitFields));
    assert!(ExplorerLayout::RawWords.shows(ExplorerView::RawWords));
    assert!(ExplorerLayout::BitFields.shows(ExplorerView::BitFields));
    assert_eq!(
        ExplorerLayout::ALL.map(ExplorerLayout::name),
        ["all", "assembly", "raw_words", "bit_fields"]
    );

    model.set_layout(ExplorerLayout::RawWords);
    assert_eq!(model.layout(), ExplorerLayout::RawWords);
    assert_eq!(model.cycle_number_format(), NumberFormat::Decimal);
    assert_eq!(model.cycle_number_format(), NumberFormat::Binary);
    assert_eq!(model.cycle_number_format(), NumberFormat::Hex);
    model.set_number_format(NumberFormat::Binary);
    assert_eq!(model.number_format(), NumberFormat::Binary);
    model.set_language(EditorLanguage::Ru);
    assert_eq!(model.language(), EditorLanguage::Ru);

    assert_eq!(model.assembly_rows().len(), 7);
    assert_eq!(model.words().len(), 4);
    assert_eq!(model.assembly_status(), &ViewStatus::Available);
    assert_eq!(model.raw_words_status(), &ViewStatus::Available);
    assert_eq!(model.bit_fields_status(), &ViewStatus::Available);

    // Click word -> assembly row + bitfields + related words.
    let selection = model.select_word(1).expect("select word");
    assert_eq!(selection.assembly_row, Some(3));
    assert_eq!(selection.word_index, Some(1));
    assert_eq!(model.selected_word_index(), Some(1));
    assert_eq!(model.selected_words(), vec![0, 1]);
    assert_eq!(
        model.selected_bitfields().map(|fields| fields.len()),
        Some(5)
    );
    let flags = model.selection_flags();
    assert!(flags.is_pseudo_expansion);
    assert_eq!(flags.word_count, 2);

    // Select bit field -> selected field data and synchronized word.
    model
        .select_bitfield(2, BitFieldKind::Opcode)
        .expect("select bitfield");
    assert_eq!(model.selected_word_index(), Some(2));
    assert_eq!(model.selected_bitfield(), Some(BitFieldKind::Opcode));
    let data = model.selected_bitfield_data().expect("field data");
    assert_eq!(data.raw, 63);
    assert!(model.selection_flags().is_word_directive);
    assert!(model.selection_flags().has_unknown_opcode);
    assert_eq!(
        model.selected_word().map(|word| word.is_unknown_opcode()),
        Some(true)
    );

    // Source selection clicks back to assembly row/word.
    let selection = model
        .select_source(offset_of(SOURCE, "HALT"))
        .expect("select source");
    assert_eq!(selection.assembly_row, Some(5));
    assert_eq!(selection.word_index, Some(3));
    assert_eq!(
        model.select_instruction(0, 0).and_then(|s| s.word_index),
        Some(0)
    );
    assert!(model.select_word(99).is_none());
    model.clear_selection();
    assert!(model.selection().is_empty());
}

#[test]
fn model_reports_assembly_failure_and_partial_status_honestly() {
    let mut model = ExplorerModel::new("GENE Broken\n    ADD R0, R1 @\nEND\n");
    assert_eq!(model.assembly_status(), &ViewStatus::Available);
    assert!(matches!(
        model.raw_words_status(),
        ViewStatus::Unavailable { .. }
    ));
    assert!(matches!(
        model.bit_fields_status(),
        ViewStatus::Unavailable { .. }
    ));
    assert!(model.words().is_empty());
    assert!(matches!(
        model.patch_word(0, 0x4000_0000),
        Err(ExplorerError::WordOutOfRange { .. })
    ));
    assert!(model.last_error().is_some());
    let status_en = model.status_text(EditorLanguage::En).expect("error status");
    assert!(status_en.contains("Error"));
    let status_ru = model
        .status_text(EditorLanguage::Ru)
        .expect("error status ru");
    assert!(status_ru.contains("Ошибка"));
    model.clear_error();
    assert!(model.last_error().is_none());
    assert!(model.status_text(EditorLanguage::En).is_none());
}

#[test]
fn inline_word_edit_parses_patches_and_applies_to_document() {
    let mut model = ExplorerModel::new(MINIMAL);
    let mut document = EditorDocument::new(MINIMAL);

    assert!(model.begin_word_edit(0));
    let state = model.edit_state().expect("edit state");
    assert!(state.buffer.starts_with("0x"));
    assert!(!model.edit_input('z'));
    assert!(model.edit_backspace());
    assert!(model.edit_backspace());
    assert!(model.edit_set_buffer("0x"));
    let error = model.commit_edit().unwrap_err();
    assert!(matches!(error, ExplorerError::InvalidWordLiteral { .. }));
    assert!(model.last_error().is_some());
    assert!(model.edit_state().is_some(), "invalid edit stays open");

    // Valid hex edit commits through core patch_word and stores pending patch.
    assert!(model.edit_set_buffer("0xFC000123"));
    let patch = model.commit_edit().expect("commit edit");
    assert_eq!(patch.new_word, 0xFC00_0123);
    assert!(patch.used_word_directive);
    assert!(model.edit_state().is_none());
    assert!(model.last_error().is_none());
    assert_eq!(model.pending_patch().map(|p| p.new_word), Some(0xFC00_0123));
    let status = model
        .status_text(EditorLanguage::En)
        .expect("pending status");
    assert!(status.contains("Patch ready"));
    assert!(status.contains("⚠"));
    assert!(status.contains("Unknown opcode 63"));
    let status_ru = model
        .status_text(EditorLanguage::Ru)
        .expect("pending status ru");
    assert!(status_ru.contains("Патч готов"));
    assert!(status_ru.contains("Неизвестный opcode"));

    // Host applies through the model: one document transaction + refresh.
    let applied = model
        .apply_pending_patch(&mut document)
        .expect("pending")
        .expect("apply");
    assert!(applied);
    assert_eq!(document.source(), "GENE Demo\n    .word 0xFC000123\nEND\n");
    assert!(model.pending_patch().is_none());
    assert_eq!(model.words()[0].raw_word, 0xFC00_0123);
    assert!(model.words()[0].is_unknown_opcode());
    assert_eq!(model.last_applied().map(|p| p.new_word), Some(0xFC00_0123));
    assert!(document.undo());
    assert_eq!(document.source(), MINIMAL);

    // Host may also take pending edits and apply them itself.
    model.refresh(MINIMAL);
    assert!(model.begin_word_edit(0));
    assert!(model.edit_set_buffer("0xFC000001"));
    let _ = model.commit_edit().expect("commit");
    let pending = model.take_pending_patch().expect("pending patch");
    assert_eq!(pending.edits.len(), 1);
    assert_eq!(pending.edits[0].replacement, ".word 0xFC000001");
    assert!(model.pending_patch().is_none());
    assert!(model.apply_pending_patch(&mut document).is_none());
}

#[test]
fn inline_field_edit_and_signed_imm14_patch() {
    let source = "GENE J\n    JMP 1\n    HALT\n    HALT\nEND\n";
    let mut model = ExplorerModel::new(source);
    let mut document = EditorDocument::new(source);

    assert!(model.begin_field_edit(0, BitFieldKind::Imm14));
    assert_eq!(
        model.edit_state().map(|state| state.buffer.as_str()),
        Some("0")
    );
    assert!(model.edit_set_buffer("-2"));
    let patch = model.commit_edit().expect("signed imm14 edit");
    assert_eq!(
        patch.new_word,
        BitFieldKind::Imm14.replace(model.words()[0].raw_word, 0x3FFE)
    );
    assert!(
        patch.used_word_directive,
        "target pc-1 is out of range for pc 0 -> .word"
    );
    assert!(
        patch
            .warnings
            .iter()
            .any(|warning| warning.code() == "explorer.patch.word-directive-required")
    );

    model.refresh(source);
    assert!(model.begin_field_edit(0, BitFieldKind::Imm14));
    assert!(model.edit_set_buffer("1"));
    let patch = model.commit_edit().expect("valid signed imm14");
    assert!(!patch.used_word_directive);
    assert_eq!(patch.replacement, "JMP 2");
    assert!(
        model
            .apply_pending_patch(&mut document)
            .expect("apply")
            .expect("changed")
    );
    assert_eq!(
        document.source(),
        "GENE J\n    JMP 2\n    HALT\n    HALT\nEND\n"
    );

    // Editing opcode to an unknown value goes through `.word` with warning.
    model.refresh(MINIMAL);
    assert!(model.begin_field_edit(0, BitFieldKind::Opcode));
    assert!(model.edit_set_buffer("45"));
    let patch = model.commit_edit().expect("unknown opcode field");
    assert!(patch.used_word_directive);
    assert_eq!(patch.new_word >> 26, 45);
    assert!(
        patch
            .warnings
            .iter()
            .any(|warning| warning.code() == "explorer.patch.unknown-opcode")
    );
    assert!(!patch.warnings.is_empty());
    assert_eq!(model.bitfields_for_word(0).map(|f| f.len()), Some(5));

    // Cancel clears the edit without patching.
    assert!(model.begin_word_edit(0));
    assert!(model.edit_input('f'));
    assert!(model.cancel_edit());
    assert!(model.edit_state().is_none());
    assert!(!model.cancel_edit());
}

#[test]
fn refresh_preserves_compatible_selection_and_reports_partial_map() {
    let mut model = ExplorerModel::new(SOURCE);
    model.select_word(2).expect("select .word");
    model.refresh("GENE Demo\n    HALT\n    HALT\n    .word 0xFC000001\nEND\n");
    assert_eq!(model.selected_word_index(), Some(2));
    assert!(model.selection_flags().is_word_directive);
    assert!(model.selection_flags().has_unknown_opcode);

    // Supplying a mismatched compiled genome yields honest partial raw view.
    let other = vitagene_genome::assemble("GENE Demo\n    HALT\nEND\n").expect("other genome");
    let explorer = vitagene_genome_editor::ExplorerDocument::from_source_with_genome(
        "GENE Demo\n    HALT\n    HALT\nEND\n",
        &other,
    );
    let model = ExplorerModel::from_explorer(explorer);
    assert!(matches!(
        model.raw_words_status(),
        ViewStatus::Partial { .. }
    ));
    assert_eq!(model.bit_fields_status(), &ViewStatus::Available);

    // Model works for large genomes (boxed in the virtualized UI list).
    let mut large = String::from("GENE Big\n");
    for _ in 0..1024 {
        large.push_str("    HALT\n");
    }
    large.push_str("END\n");
    let model = ExplorerModel::new(&large);
    assert_eq!(model.words().len(), 1024);
    assert_eq!(model.assembly_rows().len(), 1026);
}

#[test]
fn strings_and_layout_metadata_are_localized_and_non_color_marked() {
    let en = ExplorerStrings::for_language(EditorLanguage::En);
    let ru = ExplorerStrings::for_language(EditorLanguage::Ru);
    assert_eq!(en.title, "Genome Explorer");
    assert_eq!(ru.title, "Обозреватель генома");
    assert_eq!(en.unknown_opcode, "Unknown opcode");
    assert_eq!(ru.unknown_opcode, "Неизвестный opcode");
    assert_ne!(en.apply, ru.apply);
    assert!(!EXPLORER_SELECTED_MARKER.trim().is_empty());
    assert_eq!(format_word_hex(0xFC00_0123), "0xFC000123");
}

#[test]
fn explorer_panel_renders_and_interacts_in_gpui() {
    let mut app = TestApp::new();
    let mut window = app.open_window(|_, cx| ExplorerPanel::new(ExplorerModel::new(SOURCE), cx));
    window.draw();

    window.update(|panel, _, cx| {
        panel.set_language(EditorLanguage::Ru);
        panel.set_layout(ExplorerLayout::All);
        panel.select_word(1).expect("word selected");
        cx.notify();
    });
    window.draw();
    assert_eq!(
        window.read(|panel, _| panel.model().selected_word_index()),
        Some(1)
    );

    window.update(|panel, _, cx| {
        panel.set_layout(ExplorerLayout::RawWords);
        assert!(panel.begin_word_edit(0));
        assert!(panel.edit_set_buffer("0xFC000001"));
        let patch = panel.commit_edit().expect("patch");
        assert_eq!(patch.new_word, 0xFC00_0001);
        cx.notify();
    });
    window.draw();
    let mut document = EditorDocument::new(SOURCE);
    let applied = window.update(|panel, _, cx| {
        let outcome = panel.apply_pending_patch(&mut document).expect("pending");
        assert!(outcome.expect("apply"));
        cx.notify();
        true
    });
    assert!(applied);
    window.draw();
    assert_eq!(
        window.read(|panel, _| panel.model().words()[0].raw_word),
        0xFC00_0001
    );

    window.update(|panel, _, cx| {
        panel.set_layout(ExplorerLayout::BitFields);
        panel
            .select_bitfield(2, BitFieldKind::Imm14)
            .expect("field");
        panel.set_language(EditorLanguage::Ru);
        cx.notify();
    });
    window.draw();
    assert_eq!(
        window.read(|panel, _| panel.model().selected_bitfield()),
        Some(BitFieldKind::Imm14)
    );
}
