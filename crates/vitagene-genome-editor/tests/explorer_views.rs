//! Tests for the VIT-132 Genome Explorer core: Assembly/Raw words/Bit-fields
//! views, synchronized selection, cross-view queries and guarded raw-word
//! patching.

use vitagene_genome::{Instruction, Opcode};
use vitagene_genome_editor::{
    AssemblyRowKind, BitFieldKind, EditorDocument, ExplorerDocument, ExplorerError, ExplorerView,
    NumberFormat, PatchWarning, ViewStatus, WordWarning, decode_word, format_word_hex,
    parse_field_literal, parse_word_literal,
};

const SOURCE: &str = "CONST 0.5\nGENE Demo PRIORITY 1 COST 0.0\nloop:\n    ADD R0, R1, 5\n    .word 0xFC000001\n    HALT\nEND\n";
const MINIMAL: &str = "GENE Demo\n    HALT\nEND\n";

fn offset_of(source: &str, needle: &str) -> usize {
    source.find(needle).expect("needle in source")
}

#[test]
fn builds_assembly_raw_words_and_bitfields_from_valid_source() {
    let explorer = ExplorerDocument::from_source(SOURCE);
    assert_eq!(explorer.assembly_status(), &ViewStatus::Available);
    assert_eq!(explorer.raw_words_status(), &ViewStatus::Available);
    assert_eq!(explorer.bit_fields_status(), &ViewStatus::Available);
    assert!(explorer.is_source_map_verified());
    assert!(explorer.assembly_error().is_none());
    assert!(explorer.parse_errors().is_empty());
    assert_eq!(explorer.source(), SOURCE);

    assert_eq!(explorer.genes().len(), 1);
    let gene = &explorer.genes()[0];
    assert_eq!(gene.name, "Demo");
    assert_eq!(gene.source_instruction_count, 3);
    assert_eq!(gene.compiled_word_count, Some(4));
    assert_eq!(gene.first_global_word, Some(0));
    assert!(gene.verified);

    // Assembly rows: CONST directive, gene header, label, pseudo ADD, .word,
    // HALT and END.
    let rows = explorer.assembly_rows();
    assert_eq!(rows.len(), 7);
    assert_eq!(rows[0].kind, AssemblyRowKind::Directive);
    assert_eq!(rows[1].kind, AssemblyRowKind::GeneHeader);
    assert_eq!(rows[2].kind, AssemblyRowKind::Label);
    assert_eq!(rows[2].text, "loop:");
    assert_eq!(rows[2].pc, Some(0));
    assert_eq!(rows[3].kind, AssemblyRowKind::Instruction);
    assert_eq!(rows[3].line, 4);
    assert!(rows[3].is_pseudo);
    assert_eq!(rows[3].expected_words, 2);
    assert_eq!(rows[3].words, vec![0, 1]);
    assert_eq!(rows[3].pc, Some(0));
    assert!(rows[3].mapped);
    assert_eq!(rows[4].kind, AssemblyRowKind::Instruction);
    assert!(rows[4].is_word_directive);
    assert!(!rows[4].is_pseudo);
    assert_eq!(rows[4].words, vec![2]);
    assert_eq!(rows[5].kind, AssemblyRowKind::Instruction);
    assert_eq!(rows[5].words, vec![3]);
    assert_eq!(rows[6].kind, AssemblyRowKind::End);

    // Raw words: pseudo-expanded LOAD + ADD, unknown opcode preserved, HALT.
    assert_eq!(explorer.word_count(), 4);
    let words = explorer.words();
    let load = Instruction::encode(Opcode::Load, 2, 0, 2, 5);
    let add = Instruction::encode(Opcode::Add, 0, 1, 2, 0);
    let unknown = 0xFC00_0001u32;
    let halt = Instruction::encode(Opcode::Halt, 0, 0, 0, 0);
    assert_eq!(words[0].raw_word, load.word());
    assert_eq!(words[1].raw_word, add.word());
    assert_eq!(words[2].raw_word, unknown);
    assert_eq!(words[3].raw_word, halt.word());
    assert_eq!(words[2].hex, "0xFC000001");
    assert_eq!(words[0].hex, format_word_hex(load.word()));

    // Pseudo-expanded words share the source row and are marked.
    let pseudo_source = words[0].source.as_ref().expect("verified source link");
    assert_eq!(pseudo_source.source_word_count, 2);
    assert_eq!(pseudo_source.source_word_index, 0);
    assert!(pseudo_source.is_pseudo_expansion);
    assert!(words[0].is_pseudo_expansion());
    assert_eq!(
        words[1].source.as_ref().map(|s| s.source_word_index),
        Some(1)
    );
    assert_eq!(words[0].mnemonic(), Some("LOAD"));
    assert_eq!(words[1].mnemonic(), Some("ADD"));
    assert_eq!(
        words[1].category().map(|c| format!("{c:?}")).as_deref(),
        Some("Arithmetic")
    );

    // .word source link.
    let word_directive = words[2].source.as_ref().expect("word directive link");
    assert!(word_directive.is_word_directive);
    assert!(words[2].is_word_directive());
    assert_eq!(words[2].mnemonic(), None);
    assert!(words[2].is_unknown_opcode());
    assert_eq!(
        words[2].warning,
        Some(WordWarning::UnknownOpcode {
            opcode: 63,
            raw_word: unknown
        })
    );
    let warning = words[2].warning.as_ref().expect("unknown opcode warning");
    assert_eq!(warning.code(), "explorer.unknown-opcode");
    assert!(warning.message().contains("unknown opcode 63"));
    assert_eq!(words[2].decoded.opcode_raw, 63);
    assert_eq!(words[2].decoded.opcode, None);
    assert!(words[2].decoded.is_unknown_opcode());
    assert_eq!(words[2].decoded.imm14_raw, 1);
    assert_eq!(words[2].decoded.imm14_signed, 1);
    assert!(words[2].decoded.canonical_assembly(2, 4).is_none());

    // Known HALT descriptor/category.
    assert_eq!(words[3].decoded.opcode, Some(Opcode::Halt));
    assert_eq!(
        words[3]
            .decoded
            .category
            .map(|c| format!("{c:?}"))
            .as_deref(),
        Some("Control")
    );
    assert!(
        explorer
            .decoded_word(3)
            .and_then(|decoded| decoded.canonical_assembly(3, 4))
            .as_deref()
            == Some("HALT")
    );
}

#[test]
fn bitfields_follow_real_isa_layout_and_formatting() {
    let add_word = Instruction::encode(Opcode::Add, 1, 2, 3, 0).word();
    let decoded = decode_word(add_word);
    assert_eq!(decoded.opcode, Some(Opcode::Add));
    assert_eq!(decoded.rd, 1);
    assert_eq!(decoded.ra, 2);
    assert_eq!(decoded.rb, 3);
    assert_eq!(decoded.imm14_raw, 0);
    let fields = &decoded.fields;
    assert_eq!(fields.len(), 5);
    assert_eq!(fields[0].kind, BitFieldKind::Opcode);
    assert_eq!(fields[0].bit_range(), (26, 32));
    assert_eq!(fields[0].raw, 0);
    assert_eq!(fields[1].kind, BitFieldKind::Rd);
    assert_eq!(fields[1].raw, 1);
    assert_eq!(fields[1].meaning, "R1");
    assert_eq!(fields[2].raw, 2);
    assert_eq!(fields[2].meaning, "R2");
    assert_eq!(fields[3].raw, 3);
    assert_eq!(fields[3].meaning, "R3");
    assert_eq!(fields[4].kind, BitFieldKind::Imm14);
    assert_eq!(fields[4].bit_range(), (0, 14));
    assert_eq!(fields[4].raw, 0);
    assert_eq!(fields[4].hex, "0x0000");
    assert_eq!(fields[4].binary, "00000000000000");
    assert_eq!(fields[4].signed_decimal.as_deref(), Some("0"));
    assert_eq!(fields[1].hex, "0x1");
    assert_eq!(fields[1].binary, "0001");
    assert_eq!(fields[1].decimal, "1");
    assert_eq!(fields[1].value_for_format(NumberFormat::Binary), "0001");
    assert_eq!(fields[3].value_for_format(NumberFormat::Decimal), "3");
    assert_eq!(
        NumberFormat::Hex.format_word(add_word),
        format!("0x{add_word:08X}")
    );
    assert_eq!(
        NumberFormat::Decimal.format_word(add_word),
        add_word.to_string()
    );
    assert_eq!(
        NumberFormat::Binary.format_word(add_word),
        format!("0b{add_word:032b}")
    );

    // Signed jump offset uses real 14-bit two's complement. `JMP 1` at pc 2
    // targets pc 1, encoding a signed offset of -2.
    let explorer =
        ExplorerDocument::from_source("GENE J\n    HALT\n    HALT\n    JMP 1\n    HALT\nEND\n");
    let decoded_jump = explorer.decoded_word(2).expect("word 2");
    assert_eq!(decoded_jump.opcode, Some(Opcode::Jmp));
    assert_eq!(decoded_jump.imm14_raw, 0x3FFE);
    assert_eq!(decoded_jump.imm14_signed, -2);
    assert_eq!(decoded_jump.jump_target, Some(1));
    let imm_field = decoded_jump
        .field(BitFieldKind::Imm14)
        .expect("imm14 field");
    assert_eq!(imm_field.signed_decimal.as_deref(), Some("-2"));
    assert_eq!(imm_field.raw, 0x3FFE);
    assert!(imm_field.meaning.contains("-2"));
    assert_eq!(
        decoded_jump.canonical_assembly(2, 4),
        Some("JMP 1".to_string())
    );
    assert_eq!(decoded_jump.imm14_signed, -2);

    // Unsigned gene index (EXPRESS) and channel names are interpreted.
    let express = Instruction::encode_unsigned(Opcode::Express, 0, 0, 0, 7);
    let decoded = decode_word(express.word());
    assert_eq!(decoded.opcode, Some(Opcode::Express));
    assert_eq!(decoded.imm14_raw, 7);
    assert!(
        decoded
            .field(BitFieldKind::Imm14)
            .is_some_and(|field| field.meaning.contains("gene index 7"))
    );
    let sense = Instruction::encode(Opcode::Sense, 3, 0, 0, 0).word();
    let decoded = decode_word(sense);
    assert_eq!(
        decoded.field(BitFieldKind::Ra).map(|f| f.meaning.as_str()),
        Some("NUTRIENTS")
    );
    let load = Instruction::encode_unsigned(Opcode::Load, 1, 0, 1, 9).word();
    let decoded = decode_word(load);
    assert!(
        decoded
            .field(BitFieldKind::Rb)
            .is_some_and(|field| field.meaning.contains("mode 1"))
    );
    assert!(
        decoded
            .field(BitFieldKind::Imm14)
            .is_some_and(|field| field.meaning.contains("pool index 9"))
    );
    // Reserved bits in a known opcode prevent canonical mnemonic text.
    let noncanonical = Instruction::encode(Opcode::Add, 1, 2, 3, 5).word();
    let decoded = decode_word(noncanonical);
    assert_eq!(decoded.opcode, Some(Opcode::Add));
    assert!(decoded.canonical_assembly(0, 1).is_none());
}

#[test]
fn unknown_opcode_fields_show_raw_bits_and_warning_without_substitution() {
    let raw = (63u32 << 26) | (0xAu32 << 22) | (0x5u32 << 18) | (0x3u32 << 14) | 0x1234;
    let decoded = decode_word(raw);
    assert_eq!(decoded.raw_word, raw);
    assert_eq!(decoded.opcode, None);
    assert_eq!(decoded.opcode_raw, 63);
    assert_eq!(
        decoded.warning,
        Some(WordWarning::UnknownOpcode {
            opcode: 63,
            raw_word: raw
        })
    );
    assert_eq!(decoded.rd, 0xA);
    assert_eq!(decoded.ra, 0x5);
    assert_eq!(decoded.rb, 0x3);
    assert_eq!(decoded.imm14_raw, 0x1234);
    assert_eq!(decoded.imm14_signed, 0x1234);
    assert_eq!(decoded.descriptor, None);
    assert_eq!(decoded.category, None);
    assert_eq!(decoded.fields.len(), 5);
    assert_eq!(decoded.fields[0].raw, 63);
    assert!(decoded.fields[0].meaning.contains("unknown opcode 63"));
    assert_eq!(decoded.fields[1].raw, 0xA);
    assert_eq!(decoded.fields[4].raw, 0x1234);
    assert!(decoded.canonical_assembly(0, 1).is_none());
}

#[test]
fn assembly_failure_keeps_assembly_view_and_marks_word_views_unavailable() {
    let broken = "GENE Broken\n    ADD R0, R1 @\n    ZZZZZ\nEND\n";
    let explorer = ExplorerDocument::from_source(broken);
    assert_eq!(explorer.assembly_status(), &ViewStatus::Available);
    assert!(!explorer.is_source_map_verified());
    assert!(explorer.assembly_error().is_some());
    assert!(!explorer.parse_errors().is_empty());
    assert!(!explorer.assembly_rows().is_empty());
    let instruction = explorer
        .assembly_rows()
        .iter()
        .find(|row| row.kind == AssemblyRowKind::Instruction)
        .expect("instruction row");
    assert!(!instruction.mapped);
    assert_eq!(instruction.pc, None);
    assert!(instruction.words.is_empty());
    assert_eq!(instruction.gene_name.as_deref(), Some("Broken"));
    assert!(matches!(
        explorer.raw_words_status(),
        ViewStatus::Unavailable { .. }
    ));
    assert!(matches!(
        explorer.bit_fields_status(),
        ViewStatus::Unavailable { .. }
    ));
    assert_eq!(explorer.word_count(), 0);
    assert!(explorer.words().is_empty());
    assert!(explorer.bitfields_for_word(0).is_none());
    assert!(explorer.word_for_instruction(0, 0).is_none());
    assert!(explorer.source_for_word(0).is_none());
    assert!(
        explorer
            .words_for_source_span(explorer.assembly_rows()[1].source_span)
            .is_empty()
    );
    let error = explorer.patch_word(0, 0x4000_0000).unwrap_err();
    assert!(matches!(error, ExplorerError::WordOutOfRange { .. }));
}

#[test]
fn mismatched_compiled_genome_marks_mapping_unverified_without_guessing() {
    let source = "GENE Demo\n    HALT\n    HALT\nEND\n";
    let other = vitagene_genome::assemble("GENE Demo\n    HALT\nEND\n").expect("other genome");
    let explorer = ExplorerDocument::from_source_with_genome(source, &other);
    assert_eq!(
        explorer.raw_words_status(),
        &ViewStatus::Partial {
            reason: "source map is unverified; word-to-source links are unavailable".to_string()
        }
    );
    assert_eq!(explorer.bit_fields_status(), &ViewStatus::Available);
    assert!(!explorer.is_source_map_verified());
    assert_eq!(explorer.word_count(), 1);
    assert_eq!(explorer.words()[0].mnemonic(), Some("HALT"));
    assert!(explorer.words()[0].source.is_none());
    assert!(explorer.source_for_word(0).is_none());
    assert!(explorer.bitfields_for_word(0).is_some());
    assert_eq!(explorer.word_for_instruction(0, 0), Some(0));
    assert_eq!(
        explorer.instruction_for_word(0),
        Some(vitagene_genome_editor::InstructionId {
            gene_index: 0,
            pc: 0
        })
    );
    for row in explorer.assembly_rows() {
        assert!(row.words.is_empty());
        assert_eq!(row.pc, None);
    }
    let error = explorer.patch_word(0, 0x4000_0000).unwrap_err();
    assert_eq!(error, ExplorerError::WordNotMapped { word_index: 0 });
}

#[test]
fn cross_view_queries_map_between_source_words_and_instructions() {
    let explorer = ExplorerDocument::from_source(SOURCE);
    let rows = explorer.assembly_rows();
    let add_span = rows[3].source_span;
    let word_span = rows[4].source_span;

    assert_eq!(explorer.words_for_source_span(add_span), vec![0, 1]);
    assert_eq!(explorer.words_for_source_span(word_span), vec![2]);
    let line4 = vitagene_genome_editor::SourceSpan::empty(offset_of(SOURCE, "ADD"));
    assert_eq!(explorer.words_for_source_span(line4), vec![0, 1]);
    let whole = vitagene_genome_editor::SourceSpan::new(0, SOURCE.len());
    assert_eq!(explorer.words_for_source_span(whole), vec![0, 1, 2, 3]);
    assert!(
        explorer
            .words_for_source_span(vitagene_genome_editor::SourceSpan::empty(offset_of(
                SOURCE, "GENE"
            )))
            .is_empty()
    );

    assert_eq!(explorer.source_for_word(0), Some(add_span));
    assert_eq!(explorer.source_for_word(1), Some(add_span));
    assert_eq!(explorer.source_for_word(2), Some(word_span));
    assert_eq!(explorer.source_for_word(3), Some(rows[5].source_span));
    assert!(explorer.source_for_word(4).is_none());
    assert_eq!(explorer.assembly_row_for_word(1), Some(3));

    assert_eq!(explorer.word_for_instruction(0, 0), Some(0));
    assert_eq!(explorer.word_for_instruction(0, 1), Some(1));
    assert_eq!(explorer.word_for_instruction(0, 2), Some(2));
    assert_eq!(explorer.word_for_instruction(0, 3), Some(3));
    assert!(explorer.word_for_instruction(0, 4).is_none());
    assert!(explorer.word_for_instruction(1, 0).is_none());

    assert_eq!(
        explorer.instruction_for_word(2),
        Some(vitagene_genome_editor::InstructionId {
            gene_index: 0,
            pc: 2
        })
    );
    assert!(explorer.instruction_for_word(99).is_none());
    assert_eq!(explorer.words_for_instruction(0, 0), vec![0, 1]);
    assert_eq!(explorer.words_for_instruction(0, 1), vec![0, 1]);
    assert_eq!(explorer.words_for_instruction(0, 2), vec![2]);
    assert_eq!(explorer.word(2).map(|w| w.gene_name.as_str()), Some("Demo"));
    assert!(explorer.bitfields_for_word(0).is_some());
    assert_eq!(explorer.bitfields_for_word(0).map(|f| f.len()), Some(5));
    assert!(explorer.bitfields_for_word(4).is_none());
}

#[test]
fn selection_synchronizes_assembly_words_bitfields_and_flags() {
    let mut explorer = ExplorerDocument::from_source(SOURCE);
    assert!(explorer.selection().is_empty());
    assert!(explorer.selected_words().is_empty());
    assert!(explorer.select_word(99).is_none());
    assert!(explorer.selection().is_empty());

    // Select a word inside the pseudo expansion: source row + both words.
    let selection = explorer.select_word(1).expect("select word");
    assert_eq!(selection.word_index, Some(1));
    assert_eq!(selection.assembly_row, Some(3));
    assert_eq!(
        selection.assembly_node,
        explorer.assembly_rows()[3].node_index
    );
    assert_eq!(
        selection.source_span,
        Some(explorer.assembly_rows()[3].source_span)
    );
    assert_eq!(selection.source_line, Some(4));
    assert_eq!(
        selection.instruction(),
        Some(vitagene_genome_editor::InstructionId {
            gene_index: 0,
            pc: 1
        })
    );
    assert_eq!(explorer.selected_assembly_row(), Some(3));
    assert_eq!(explorer.selected_instruction().map(|id| id.pc), Some(1));
    assert_eq!(explorer.selected_words(), vec![0, 1]);
    let flags = explorer.selection_flags();
    assert!(flags.is_pseudo_expansion);
    assert!(!flags.is_word_directive);
    assert!(!flags.has_unknown_opcode);
    assert_eq!(flags.word_count, 2);
    assert!(flags.source_map_verified);

    // Select a bit field of another word: syncs word + instruction + row.
    let bitfield = explorer
        .select_bitfield(2, BitFieldKind::Imm14)
        .expect("select bitfield");
    assert_eq!(bitfield.word_index, Some(2));
    assert_eq!(bitfield.assembly_row, Some(4));
    assert_eq!(bitfield.bit_field, Some(BitFieldKind::Imm14));
    assert_eq!(explorer.selected_bitfield(), Some(BitFieldKind::Imm14));
    assert_eq!(explorer.selected_bitfield_data().map(|f| f.raw), Some(1));
    let flags = explorer.selection_flags();
    assert!(flags.is_word_directive);
    assert!(flags.has_unknown_opcode);
    assert_eq!(flags.word_count, 1);

    // Select the pseudo instruction by compiled (gene, pc); related words stay.
    let selection = explorer
        .select_instruction(0, 0)
        .expect("select instruction");
    assert_eq!(selection.word_index, Some(0));
    assert_eq!(selection.assembly_row, Some(3));
    assert_eq!(explorer.selected_words(), vec![0, 1]);

    // Select assembly row directly; syncs first word and instruction.
    let selection = explorer.select_assembly_row(5).expect("select row");
    assert_eq!(selection.word_index, Some(3));
    assert_eq!(
        explorer.selected_assembly_node(),
        Some(explorer.assembly_rows()[5].node_index.unwrap())
    );
    let selection = explorer
        .select_source(offset_of(SOURCE, "FC000001"))
        .expect("select source");
    assert_eq!(selection.assembly_row, Some(4));
    assert_eq!(selection.word_index, Some(2));
    assert_eq!(explorer.selected_word_index(), Some(2));
    assert_eq!(explorer.selected_bitfield_data(), None);

    // Selecting a non-instruction row yields no instruction/word.
    let selection = explorer
        .select_source(offset_of(SOURCE, "GENE"))
        .expect("select header");
    assert_eq!(selection.assembly_row, Some(1));
    assert_eq!(selection.word_index, None);
    assert_eq!(selection.instruction(), None);
    assert!(explorer.selected_words().is_empty());
    assert!(explorer.select_assembly_row(99).is_none());
    assert_eq!(explorer.selected_assembly_row(), Some(1));
    explorer.clear_selection();
    assert!(explorer.selection().is_empty());
}

#[test]
fn patch_known_word_to_canonical_instruction_and_apply_atomically() {
    let explorer = ExplorerDocument::from_source(MINIMAL);
    let new_word = Instruction::encode(Opcode::Add, 1, 2, 3, 0).word();
    let patch = explorer.patch_word(0, new_word).expect("patch");
    assert_eq!(patch.word_index, 0);
    assert_eq!(
        patch.old_word,
        Instruction::encode(Opcode::Halt, 0, 0, 0, 0).word()
    );
    assert_eq!(patch.new_word, new_word);
    assert_eq!(patch.result_word, new_word);
    assert!(patch.validated);
    assert!(patch.changed);
    assert!(!patch.used_word_directive);
    assert!(patch.warnings.is_empty());
    assert_eq!(patch.replacement, "ADD R1, R2, R3");
    assert_eq!(patch.line, 2);
    assert_eq!(patch.edits.len(), 1);
    assert_eq!(patch.edits[0].range, patch.source_span);
    assert_eq!(patch.edits[0].replacement, "ADD R1, R2, R3");
    assert_eq!(
        patch.line_span,
        vitagene_genome_editor::SourceSpan::new(
            offset_of(MINIMAL, "    HALT"),
            offset_of(MINIMAL, "    HALT") + 8
        )
    );
    assert_eq!(
        &MINIMAL[patch.source_span.start..patch.source_span.end],
        "HALT"
    );

    // Explorer itself was not mutated.
    assert_eq!(explorer.source(), MINIMAL);
    assert_eq!(explorer.words()[0].raw_word, patch.old_word);

    // Apply to an EditorDocument as one undo transaction.
    let mut document = EditorDocument::new(MINIMAL);
    let applied = patch.apply_to_document(&mut document).expect("apply");
    assert!(applied);
    assert_eq!(document.source(), "GENE Demo\n    ADD R1, R2, R3\nEND\n");
    let rebuilt = ExplorerDocument::from_document(&document);
    assert!(rebuilt.is_source_map_verified());
    assert_eq!(rebuilt.words()[0].raw_word, new_word);
    assert_eq!(rebuilt.words()[0].mnemonic(), Some("ADD"));
    assert!(document.undo());
    assert_eq!(document.source(), MINIMAL);

    // Applying the same patch twice is rejected by the source edits check only
    // if spans mismatch; the original document can re-apply after undo.
    let applied_again = patch.apply_to_document(&mut document).expect("re-apply");
    assert!(applied_again);
    assert_eq!(document.source(), "GENE Demo\n    ADD R1, R2, R3\nEND\n");
}

#[test]
fn patch_unknown_and_noncanonical_words_use_word_directive_with_warnings() {
    let explorer = ExplorerDocument::from_source(MINIMAL);
    let unknown = 0xFC00_0123u32;
    let patch = explorer.patch_word(0, unknown).expect("patch unknown");
    assert!(patch.used_word_directive);
    assert_eq!(patch.replacement, ".word 0xFC000123");
    assert_eq!(
        patch.warnings,
        vec![PatchWarning::UnknownOpcode {
            opcode: 63,
            raw_word: unknown
        }]
    );
    assert_eq!(patch.warnings[0].code(), "explorer.patch.unknown-opcode");
    assert!(patch.warnings[0].message().contains("unknown opcode 63"));

    let mut document = EditorDocument::new(MINIMAL);
    assert!(patch.apply_to_document(&mut document).expect("apply"));
    assert_eq!(document.source(), "GENE Demo\n    .word 0xFC000123\nEND\n");
    let rebuilt = ExplorerDocument::from_document(&document);
    assert_eq!(rebuilt.words()[0].raw_word, unknown);
    assert!(rebuilt.words()[0].is_unknown_opcode());
    assert!(rebuilt.words()[0].is_word_directive());
    assert_eq!(
        rebuilt.words()[0].warning,
        Some(WordWarning::UnknownOpcode {
            opcode: 63,
            raw_word: unknown
        })
    );

    // Known opcode with non-zero reserved bits requires `.word`.
    let noncanonical = Instruction::encode(Opcode::Add, 1, 2, 3, 5).word();
    let patch = explorer
        .patch_word(0, noncanonical)
        .expect("patch noncanonical");
    assert!(patch.used_word_directive);
    assert_eq!(
        patch.replacement,
        format!(".word {}", format_word_hex(noncanonical))
    );
    assert_eq!(
        patch.warnings,
        vec![PatchWarning::WordDirectiveRequired {
            raw_word: noncanonical
        }]
    );
    let mut document = EditorDocument::new(MINIMAL);
    assert!(patch.apply_to_document(&mut document).expect("apply"));
    let rebuilt = ExplorerDocument::from_document(&document);
    assert_eq!(rebuilt.words()[0].raw_word, noncanonical);
    assert_eq!(rebuilt.words()[0].mnemonic(), Some("ADD"));

    // Jump outside the gene needs `.word`; a valid jump uses a numeric target.
    let jump_out = Instruction::encode(Opcode::Jmp, 0, 0, 0, 5).word();
    let patch = explorer.patch_word(0, jump_out).expect("jump out");
    assert!(patch.used_word_directive);
    assert!(
        patch
            .warnings
            .contains(&PatchWarning::WordDirectiveRequired { raw_word: jump_out })
    );
    let three = ExplorerDocument::from_source("GENE Demo\n    HALT\n    HALT\n    HALT\nEND\n");
    let jump = Instruction::encode(Opcode::Jmp, 0, 0, 0, 1).word();
    let patch = three.patch_word(0, jump).expect("valid jump");
    assert!(!patch.used_word_directive);
    assert_eq!(patch.replacement, "JMP 2");
    let mut document = EditorDocument::new(three.source());
    assert!(patch.apply_to_document(&mut document).expect("apply"));
    let rebuilt = ExplorerDocument::from_document(&document);
    assert_eq!(rebuilt.words()[0].raw_word, jump);
}

#[test]
fn patch_pseudo_expansion_rewrites_whole_source_instruction() {
    let explorer = ExplorerDocument::from_source(SOURCE);
    let original_word_1 = explorer.words()[1].raw_word;
    let halt = Instruction::encode(Opcode::Halt, 0, 0, 0, 0).word();
    let patch = explorer.patch_word(0, halt).expect("patch pseudo word");
    assert!(patch.used_word_directive);
    assert!(patch.changed);
    assert!(
        patch
            .warnings
            .contains(&PatchWarning::PseudoExpansionRewritten {
                word_count: 2,
                source_word_index: 0
            })
    );
    assert!(patch.replacement.contains(".word 0x40000000"));
    assert!(
        patch
            .replacement
            .contains(&format!(".word {}", format_word_hex(original_word_1)))
    );
    assert_eq!(patch.source_span, explorer.assembly_rows()[3].source_span);

    let mut document = EditorDocument::new(SOURCE);
    assert!(patch.apply_to_document(&mut document).expect("apply"));
    let rebuilt = ExplorerDocument::from_document(&document);
    assert!(rebuilt.is_source_map_verified());
    assert_eq!(rebuilt.word_count(), 4);
    assert_eq!(rebuilt.words()[0].raw_word, halt);
    assert_eq!(rebuilt.words()[1].raw_word, original_word_1);
    assert_eq!(rebuilt.words()[2].raw_word, 0xFC00_0001);
    assert_eq!(rebuilt.words()[3].raw_word, explorer.words()[3].raw_word);
    // Both rewritten words now come from `.word` directives.
    assert!(rebuilt.words()[0].is_word_directive());
    assert!(rebuilt.words()[1].is_word_directive());
    assert_eq!(rebuilt.words()[0].decoded.opcode, Some(Opcode::Halt));

    // Patching the second word of the expansion also preserves both words.
    let add = Instruction::encode(Opcode::Sub, 0, 1, 2, 0).word();
    let patch = explorer.patch_word(1, add).expect("patch second word");
    let mut document = EditorDocument::new(SOURCE);
    assert!(patch.apply_to_document(&mut document).expect("apply"));
    let rebuilt = ExplorerDocument::from_document(&document);
    assert_eq!(rebuilt.words()[0].raw_word, explorer.words()[0].raw_word);
    assert_eq!(rebuilt.words()[1].raw_word, add);
}

#[test]
fn patch_fields_guards_and_literal_parsing() {
    let explorer = ExplorerDocument::from_source(MINIMAL);
    let halt = explorer.words()[0].raw_word;

    let patch = explorer
        .patch_word_field(0, BitFieldKind::Rd, 7)
        .expect("patch rd");
    assert_eq!(patch.new_word, BitFieldKind::Rd.replace(halt, 7));
    assert_eq!(patch.result_word, patch.new_word);
    assert_eq!(
        patch.warnings,
        vec![PatchWarning::WordDirectiveRequired {
            raw_word: patch.new_word
        }]
    );

    let error = explorer
        .patch_word_field(0, BitFieldKind::Rd, 16)
        .unwrap_err();
    assert_eq!(
        error,
        ExplorerError::FieldValueOutOfRange {
            field: BitFieldKind::Rd,
            value: 16,
            max: 15
        }
    );
    let error = explorer
        .patch_word_field(0, BitFieldKind::Opcode, 64)
        .unwrap_err();
    assert!(matches!(
        error,
        ExplorerError::FieldValueOutOfRange {
            field: BitFieldKind::Opcode,
            ..
        }
    ));

    let error = explorer
        .patch_word_checked(0, 0x1234_5678, halt)
        .unwrap_err();
    assert_eq!(
        error,
        ExplorerError::StaleWord {
            word_index: 0,
            expected_word: 0x1234_5678,
            actual_word: halt
        }
    );
    let error = explorer.patch_word(99, halt).unwrap_err();
    assert_eq!(
        error,
        ExplorerError::WordOutOfRange {
            word_index: 99,
            word_count: 1
        }
    );

    // Same word is a validated no-op with no edits.
    let noop = explorer.patch_word(0, halt).expect("noop");
    assert!(!noop.changed);
    assert!(noop.edits.is_empty());
    assert!(noop.validated);
    assert!(noop.warnings.is_empty());
    let mut document = EditorDocument::new(MINIMAL);
    assert!(!noop.apply_to_document(&mut document).expect("noop apply"));
    assert_eq!(document.source(), MINIMAL);

    // Changing opcode to an unknown value produces `.word` + warning.
    let patch = explorer
        .patch_word_field(0, BitFieldKind::Opcode, 45)
        .expect("unknown opcode field");
    assert_eq!(
        patch.warnings,
        vec![PatchWarning::UnknownOpcode {
            opcode: 45,
            raw_word: patch.new_word
        }]
    );
    assert!(patch.used_word_directive);
    assert_eq!(
        patch.new_word >> 26,
        45,
        "unknown opcode bits are preserved as-is"
    );

    // Signed imm14 patch on a jump word.
    let jump_explorer =
        ExplorerDocument::from_source("GENE J\n    JMP 1\n    HALT\n    HALT\nEND\n");
    let original = jump_explorer.words()[0].raw_word;
    let patch = jump_explorer
        .patch_imm14_signed(0, 1)
        .expect("patch signed imm14");
    assert_eq!(patch.new_word, BitFieldKind::Imm14.replace(original, 1));
    assert_eq!(patch.replacement, "JMP 2");
    assert!(!patch.used_word_directive);
    let error = jump_explorer.patch_imm14_signed(0, 9000).unwrap_err();
    assert_eq!(error, ExplorerError::Imm14OutOfRange { value: 9000 });

    // Literal parsing helpers.
    assert_eq!(parse_word_literal("0xFC000123").unwrap(), 0xFC00_0123);
    assert_eq!(parse_word_literal("0b1010_0101").unwrap(), 0xA5);
    assert_eq!(parse_word_literal("1234").unwrap(), 1234);
    assert!(parse_word_literal("0x").is_err());
    assert!(matches!(
        parse_word_literal("nope"),
        Err(ExplorerError::InvalidWordLiteral { .. })
    ));
    assert_eq!(
        parse_field_literal(BitFieldKind::Imm14, "-1").unwrap(),
        0x3FFF
    );
    assert_eq!(
        parse_field_literal(BitFieldKind::Imm14, "0x3FFE").unwrap(),
        0x3FFE
    );
    assert!(parse_field_literal(BitFieldKind::Rd, "F").is_err());
    assert_eq!(parse_field_literal(BitFieldKind::Rd, "0xF").unwrap(), 15);
    assert!(matches!(
        parse_field_literal(BitFieldKind::Rd, "16"),
        Err(ExplorerError::FieldValueOutOfRange { .. })
    ));
    assert!(matches!(
        parse_field_literal(BitFieldKind::Imm14, "-9000"),
        Err(ExplorerError::Imm14OutOfRange { .. })
    ));
}

#[test]
fn explorer_from_genome_roundtrips_and_view_names_are_stable() {
    let genome = vitagene_genome::assemble(SOURCE).expect("assemble");
    let explorer = ExplorerDocument::from_genome(&genome);
    assert!(explorer.is_source_map_verified());
    assert_eq!(explorer.word_count(), 4);
    assert_eq!(explorer.words()[2].raw_word, 0xFC00_0001);
    assert_eq!(explorer.words()[2].mnemonic(), None);
    assert_eq!(
        ExplorerView::ALL.map(ExplorerView::name),
        ["assembly", "raw_words", "bit_fields"]
    );
}
