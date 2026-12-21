//! Tests for VIT-128: hover, signature help, go-to-definition and references.

use std::time::Instant;

use vitagene_genome::Opcode;
use vitagene_genome_editor::EditorDocument;
use vitagene_genome_editor::language::hover::{
    HoverProvider, ReferenceKind, SymbolKind, default_opcode_cost_u,
};

fn provider() -> HoverProvider {
    HoverProvider::new()
}

fn offset_of(source: &str, needle: &str) -> usize {
    source
        .find(needle)
        .unwrap_or_else(|| panic!("`{needle}` not found in source"))
}

fn offset_from(source: &str, start: usize, needle: &str) -> usize {
    start
        + source[start..]
            .find(needle)
            .unwrap_or_else(|| panic!("`{needle}` not found after byte {start}"))
}

#[test]
fn hover_opcodes_come_from_shared_descriptors_for_every_isa_opcode() {
    let provider = provider();
    for opcode in Opcode::ALL {
        let source = format!("GENE G\n    {}\nEND\n", opcode.mnemonic());
        let document = EditorDocument::new(source.clone());
        let offset = offset_of(&source, opcode.mnemonic());
        let info = provider
            .hover_info(&document, offset)
            .unwrap_or_else(|| panic!("missing hover for {}", opcode.mnemonic()));
        assert_eq!(info.kind, SymbolKind::Opcode);
        let descriptor = opcode.descriptor();
        let markdown = &info.hover.markdown;
        assert!(markdown.contains(descriptor.mnemonic), "{markdown}");
        assert!(markdown.contains(descriptor.description), "{markdown}");
        assert!(markdown.contains(descriptor.operands), "{markdown}");
        assert!(markdown.contains(descriptor.encoding), "{markdown}");
        assert!(
            markdown.contains(&format!("{:?}", descriptor.category)),
            "{markdown}"
        );
        assert!(markdown.contains(descriptor.flags.name()), "{markdown}");
        assert!(markdown.contains(descriptor.memory.name()), "{markdown}");
        assert!(
            markdown.contains(descriptor.control_flow.name()),
            "{markdown}"
        );
        assert!(
            markdown.contains(&format!("ISA v1 opcode {}", opcode.as_u8())),
            "{markdown}"
        );
        assert!(
            markdown.contains(&format!("{} u", default_opcode_cost_u(opcode))),
            "{markdown}"
        );
        assert!(
            markdown.contains(&format!(
                "Can fault:** {}",
                if descriptor.can_fault() { "yes" } else { "no" }
            )),
            "{markdown}"
        );
        assert_eq!(info.hover.span.start, offset);
        assert_eq!(
            info.hover.span.len(),
            opcode.mnemonic().len(),
            "hover span covers the mnemonic token"
        );
    }

    assert_eq!(default_opcode_cost_u(Opcode::Add), 1);
    assert_eq!(default_opcode_cost_u(Opcode::Load), 2);
    assert_eq!(default_opcode_cost_u(Opcode::Div), 3);
    assert_eq!(default_opcode_cost_u(Opcode::Scan), 4);
}

#[test]
fn hover_covers_representative_opcodes_across_all_categories() {
    let provider = provider();
    let cases = [
        (
            "ADD",
            Opcode::Add,
            "Arithmetic",
            "Saturating Q16.16 addition",
        ),
        ("CMP", Opcode::Cmp, "Logic", "writes flags eq, lt and gt"),
        ("JMP", Opcode::Jmp, "Control", "Unconditional relative jump"),
        ("LOAD", Opcode::Load, "Memory", "Load rd by rb mode"),
        ("SENSE", Opcode::Sense, "Perception", "sensory channel"),
        ("MOVE", Opcode::Move, "Movement", "action intent"),
        ("ABSORB", Opcode::Absorb, "Metabolism", "action intent"),
        ("EMIT", Opcode::Emit, "Signal", "action intent"),
        ("ATTACH", Opcode::Attach, "Cooperation", "action intent"),
        ("DIVIDE", Opcode::Divide, "Reproduction", "action intent"),
        (
            "EXPRESS",
            Opcode::Express,
            "Regulation",
            "epigenome active bit",
        ),
        ("REPAIR", Opcode::Repair, "Defense", "action intent"),
        ("DIGEST", Opcode::Digest, "Attack", "action intent"),
        ("INTEGRATE", Opcode::Integrate, "Genetics", "action intent"),
    ];
    for (mnemonic, opcode, category, fragment) in cases {
        let source = format!("GENE G\n    {mnemonic}\nEND\n");
        let document = EditorDocument::new(source.clone());
        let hover = provider
            .hover(&document, offset_of(&source, mnemonic))
            .unwrap_or_else(|| panic!("missing hover for {mnemonic}"));
        assert!(hover.markdown.contains(category), "{}", hover.markdown);
        assert!(
            hover.markdown.contains(fragment),
            "{mnemonic}: {}",
            hover.markdown
        );
        assert!(hover.markdown.contains(opcode.descriptor().description));
    }
}

#[test]
fn hover_register_channel_scan_and_gene_elements() {
    let provider = provider();
    let source = "\
GENE Sensor PRIORITY 5 COST 1.5 WHEN ALL ENERGY >= 150 AND ACTIVE:1 >= 0.5
    SENSE NUTRIENTS -> R0
    SCAN NEAREST_DIST -> R1
Loop:
    CMP R1, 20
    JLT Loop
END
GENE Other
    HALT
END
";
    let document = EditorDocument::new(source);

    let register = provider
        .hover_info(&document, offset_of(source, "R0"))
        .expect("register hover");
    assert_eq!(register.kind, SymbolKind::Register);
    assert!(register.markdown().contains("Register `R0`"));
    assert!(register.markdown().contains("Index:** 0 of 16"));
    assert!(register.markdown().contains("Q16.16"));
    assert!(register.markdown().contains("not inherited on division"));

    let r15_source = "GENE G\n    INC R15\n    HALT\nEND\n";
    let r15_doc = EditorDocument::new(r15_source);
    assert!(
        provider
            .hover(&r15_doc, offset_of(r15_source, "R15"))
            .unwrap()
            .markdown
            .contains("Register `R15`")
    );
    let invalid_r = "GENE G\n    ADD R16, R0, R1\nEND\n";
    let invalid_doc = EditorDocument::new(invalid_r);
    assert!(
        provider
            .hover(&invalid_doc, offset_of(invalid_r, "R16"))
            .is_none()
    );

    let channel = provider
        .hover_info(&document, offset_of(source, "NUTRIENTS"))
        .expect("channel hover");
    assert_eq!(channel.kind, SymbolKind::Channel);
    assert!(channel.markdown().contains("Channel `NUTRIENTS`"));
    assert!(channel.markdown().contains("Id:** 0 (0..15)"));
    assert!(channel.markdown().contains("nutrient"));

    let scan = provider
        .hover_info(&document, offset_of(source, "NEAREST_DIST"))
        .expect("scan hover");
    assert_eq!(scan.kind, SymbolKind::ScanChannel);
    assert!(scan.markdown().contains("Scan channel `NEAREST_DIST`"));
    assert!(scan.markdown().contains("Id:** 2"));
    assert!(scan.markdown().contains("distance"));

    let gene = provider
        .hover_info(&document, offset_of(source, "Sensor"))
        .expect("gene hover");
    assert_eq!(gene.kind, SymbolKind::Gene);
    assert!(gene.markdown().contains("Gene `Sensor` (definition)"));
    assert!(gene.markdown().contains("Gene index:** 0"));
    assert!(gene.markdown().contains("PRIORITY:** 5"));
    assert!(gene.markdown().contains("raw `98304` = `1.5`"));
    assert!(
        gene.markdown()
            .contains("Instructions:** 4 source instruction(s)")
    );
    assert!(gene.markdown().contains("ALL"));
    assert!(gene.markdown().contains("ENERGY >= 150"));
    assert!(gene.markdown().contains("ACTIVE:1"));

    let active = provider
        .hover_info(&document, offset_of(source, "ACTIVE:1"))
        .expect("active hover");
    assert_eq!(active.kind, SymbolKind::GeneActive);
    assert!(active.markdown().contains("ACTIVE:1"));
    assert!(active.markdown().contains("GeneActive"));
    assert!(
        active
            .markdown()
            .contains("Target gene:** `Other` (index 1)")
    );

    let label_definition = provider
        .hover_info(&document, offset_of(source, "Loop:"))
        .expect("label definition hover");
    assert_eq!(label_definition.kind, SymbolKind::Label);
    assert!(label_definition.markdown().contains("Label `Loop`"));
    assert!(label_definition.markdown().contains("Definition:**"));
    assert!(
        label_definition
            .markdown()
            .contains("gene `Sensor` (index 0)")
    );
    assert!(
        label_definition
            .markdown()
            .contains("Uses in this gene:** 1")
    );

    let jump_offset = offset_from(source, offset_of(source, "JLT "), "Loop");
    let label_use = provider
        .hover_info(&document, jump_offset)
        .expect("label use hover");
    assert_eq!(label_use.kind, SymbolKind::Label);
    assert!(label_use.markdown().contains("Usage:**"));
    assert!(label_use.markdown().contains("Defined at:**"));
    assert!(label_use.markdown().contains("same gene"));
}

#[test]
fn hover_numbers_directives_keywords_and_gene_references() {
    let provider = provider();
    let source = "\
CONST 10
NONCODING 0AFF
MUTATOR FIDELITY 0.99 CROSSOVER 3 WEIGHTS 1 2 3 4 5 6 7 8 9
GENE G PRIORITY 2 COST 0.5 WHEN ANY ENERGY >= 10 OR OXYGEN < 0.25
    .word 0xDEADBEEF
    WORD 7
    CMP R0, 20
    HALT
END
";
    let document = EditorDocument::new(source);

    let const_hover = provider
        .hover_info(&document, offset_of(source, "CONST"))
        .expect("CONST hover");
    assert_eq!(const_hover.kind, SymbolKind::Directive);
    assert!(const_hover.markdown().contains("Directive `CONST`"));
    assert!(const_hover.markdown().contains("Constant pool index:** 0"));
    assert!(const_hover.markdown().contains("raw `655360`"));

    let const_value = provider
        .hover_info(&document, offset_of(source, "10"))
        .expect("CONST value hover");
    assert_eq!(const_value.kind, SymbolKind::Number);
    assert!(const_value.markdown().contains("Q16.16 decimal:** `10`"));
    assert!(const_value.markdown().contains("raw `655360`"));
    assert!(const_value.markdown().contains("0x000A0000"));
    assert!(const_value.markdown().contains("`10` E"));
    assert!(const_value.markdown().contains("`2560` u"));
    assert!(const_value.markdown().contains("constant pool index 0"));

    let noncoding = provider
        .hover_info(&document, offset_of(source, "NONCODING"))
        .expect("NONCODING hover");
    assert_eq!(noncoding.kind, SymbolKind::Directive);
    assert!(noncoding.markdown().contains("Directive `NONCODING`"));
    assert!(noncoding.markdown().contains("This directive:** 2 byte(s)"));
    assert!(noncoding.markdown().contains("0A FF"));

    let noncoding_value = provider
        .hover_info(&document, offset_of(source, "0AFF"))
        .expect("NONCODING operand hover");
    assert_eq!(noncoding_value.kind, SymbolKind::Directive);
    assert!(noncoding_value.markdown().contains("NONCODING hex operand"));
    assert!(noncoding_value.markdown().contains("2 byte(s): `0A FF`"));

    let mutator = provider
        .hover_info(&document, offset_of(source, "MUTATOR"))
        .expect("MUTATOR hover");
    assert_eq!(mutator.kind, SymbolKind::Directive);
    assert!(mutator.markdown().contains("Directive `MUTATOR`"));
    assert!(mutator.markdown().contains("point, substitution"));
    assert!(mutator.markdown().contains("FIDELITY `0.99`"));

    let fidelity = provider
        .hover_info(&document, offset_of(source, "FIDELITY"))
        .expect("MUTATOR FIDELITY hover");
    assert_eq!(fidelity.kind, SymbolKind::Keyword);
    assert!(fidelity.markdown().contains("FIDELITY"));
    assert!(fidelity.markdown().contains("Q16.16"));

    let mutator_value = provider
        .hover_info(&document, offset_of(source, "0.99"))
        .expect("MUTATOR value hover");
    assert_eq!(mutator_value.kind, SymbolKind::Number);
    assert!(mutator_value.markdown().contains("MUTATOR FIDELITY"));

    let word = provider
        .hover_info(&document, offset_of(source, ".word"))
        .expect(".word hover");
    assert_eq!(word.kind, SymbolKind::Directive);
    assert!(word.markdown().contains("Directive `.word <u32>`"));
    assert!(word.markdown().contains("raw 32-bit instruction word"));

    let word_alias = provider
        .hover_info(&document, offset_of(source, "WORD"))
        .expect("WORD alias hover");
    assert_eq!(word_alias.kind, SymbolKind::Directive);
    assert!(word_alias.markdown().contains(".word <u32>"));

    let word_operand = provider
        .hover_info(&document, offset_of(source, "0xDEADBEEF"))
        .expect(".word operand hover");
    assert_eq!(word_operand.kind, SymbolKind::Number);
    assert!(word_operand.markdown().contains("Decimal:** `3735928559`"));
    assert!(
        word_operand
            .markdown()
            .contains("Hex (32-bit):** `0xDEADBEEF`")
    );
    assert!(word_operand.markdown().contains(".word operand"));

    let decimal = provider
        .hover_info(&document, offset_of(source, "20"))
        .expect("integer literal hover");
    assert_eq!(decimal.kind, SymbolKind::Number);
    assert!(decimal.markdown().contains("Q16.16 decimal:** `20`"));
    assert!(decimal.markdown().contains("raw `1310720`"));
    assert!(decimal.markdown().contains("0x00140000"));
    assert!(decimal.markdown().contains("`20` E"));
    assert!(decimal.markdown().contains("`5120` u"));

    let fraction = provider
        .hover_info(&document, offset_of(source, "0.25"))
        .expect("fraction hover");
    assert_eq!(fraction.kind, SymbolKind::Number);
    assert!(fraction.markdown().contains("Q16.16 decimal:** `0.25`"));
    assert!(fraction.markdown().contains("raw `16384`"));
    assert!(fraction.markdown().contains("Promoter condition threshold"));

    let priority = provider
        .hover_info(&document, offset_of(source, "PRIORITY"))
        .expect("PRIORITY keyword hover");
    assert_eq!(priority.kind, SymbolKind::Keyword);
    assert!(priority.markdown().contains("PRIORITY"));
    assert!(priority.markdown().contains("descending priority"));

    let when = provider
        .hover_info(&document, offset_of(source, "WHEN"))
        .expect("WHEN keyword hover");
    assert_eq!(when.kind, SymbolKind::Keyword);
    assert!(when.markdown().contains("WHEN"));
    assert!(when.markdown().contains("Promoter clause"));

    let any = provider
        .hover_info(&document, offset_of(source, "ANY"))
        .expect("ANY keyword hover");
    assert_eq!(any.kind, SymbolKind::Keyword);
    assert!(any.markdown().contains("disjunction"));

    let gene_keyword = provider
        .hover_info(&document, offset_of(source, "GENE"))
        .expect("GENE keyword hover");
    assert_eq!(gene_keyword.kind, SymbolKind::Keyword);
    assert!(gene_keyword.markdown().contains("Starts a gene block"));

    let end_keyword = provider
        .hover_info(&document, offset_of(source, "END"))
        .expect("END keyword hover");
    assert_eq!(end_keyword.kind, SymbolKind::Keyword);
    assert!(end_keyword.markdown().contains("Closes the current"));

    let comparator = provider
        .hover_info(&document, offset_of(source, ">="))
        .expect("comparator hover");
    assert_eq!(comparator.kind, SymbolKind::Keyword);
    assert!(comparator.markdown().contains("greater than or equal"));

    let reference_source = "\
GENE Alpha
    EXPRESS Beta
    SILENCE 1
    HALT
END
GENE Beta
    HALT
END
";
    let reference_doc = EditorDocument::new(reference_source);
    let by_name = provider
        .hover_info(
            &reference_doc,
            offset_of(reference_source, "EXPRESS Beta") + 8,
        )
        .expect("EXPRESS name hover");
    assert_eq!(by_name.kind, SymbolKind::Gene);
    assert!(
        by_name
            .markdown()
            .contains("Resolves to gene `Beta` at index 1")
    );

    let by_index = provider
        .hover_info(&reference_doc, offset_of(reference_source, "SILENCE 1") + 8)
        .expect("SILENCE index hover");
    assert_eq!(by_index.kind, SymbolKind::Gene);
    assert!(by_index.markdown().contains("Gene reference index `1`"));
    assert!(
        by_index
            .markdown()
            .contains("Resolves to gene `Beta` at index 1")
    );
}

#[test]
fn hover_returns_none_for_trivia_comments_unknown_and_invalid() {
    let provider = provider();
    let source = "GENE G\n    ; comment here\n    FOO\n    HALT\nEND\n";
    let document = EditorDocument::new(source);
    assert!(
        provider
            .hover(&document, offset_of(source, "comment"))
            .is_none()
    );
    let whitespace = offset_of(source, "    HALT") + 1;
    assert!(provider.hover(&document, whitespace).is_none());
    assert!(
        provider
            .hover(&document, offset_of(source, "FOO"))
            .is_none()
    );
    assert!(provider.hover(&document, source.len()).is_none());
    assert!(provider.hover(&document, source.len() + 10).is_none());
    assert!(
        provider
            .hover(&document, offset_of(source, "; comment"))
            .is_none()
    );

    let unknown_directive = "GENE G\n    BROKEN\n    HALT\nEND\n";
    let doc = EditorDocument::new(unknown_directive);
    assert!(
        provider
            .hover(&doc, offset_of(unknown_directive, "BROKEN"))
            .is_none()
    );
}

#[test]
fn signature_help_tracks_operands_commas_spaces_case_and_partial_lines() {
    let provider = provider();
    let source = "GENE G\n    ADD R1, R2, R3 \n    Loop: add r1, r2\n    SENSE NUTRIENTS -> R1\n    LOAD R1, POOL[3]\n    INC R5, R6\n    HALT\nEND\n";
    let document = EditorDocument::new(source);

    let line_add = offset_of(source, "ADD R1, R2, R3");
    let at_end_mnemonic = line_add + "ADD".len();
    let help = provider
        .signature_help(&document, at_end_mnemonic)
        .expect("signature for ADD");
    assert_eq!(help.mnemonic, "ADD");
    assert_eq!(help.label, Opcode::Add.descriptor().operands);
    assert_eq!(help.parameters.len(), 3);
    assert_eq!(help.parameters[0].name, "Rd");
    assert_eq!(help.parameters[1].name, "Ra");
    assert_eq!(help.parameters[2].name, "Rb");
    assert!(help.parameters[0].required);
    assert!(help.active_parameter.is_none());
    assert_eq!(help.mnemonic_span.start, line_add);
    assert_eq!(help.mnemonic_span.len(), 3);

    let after_space = line_add + "ADD ".len();
    let help = provider
        .signature_help(&document, after_space)
        .expect("signature after ADD space");
    assert_eq!(help.active_parameter, Some(0));
    assert_eq!(help.active_parameter_name(), Some("Rd"));
    assert_eq!(help.active_parameter_required(), Some(true));
    assert!(
        help.active_hint
            .as_deref()
            .unwrap()
            .contains("destination register")
    );

    let r1_end = offset_of(source, "R1, R2") + 2;
    let help = provider
        .signature_help(&document, r1_end)
        .expect("signature at R1");
    assert_eq!(help.active_parameter, Some(0));
    assert_eq!(
        help.active_span,
        Some(vitagene_genome_editor::SourceSpan::new(
            offset_of(source, "R1, R2"),
            offset_of(source, "R1, R2") + 2
        ))
    );

    let after_comma = offset_of(source, "R1, R2") + 4;
    let help = provider
        .signature_help(&document, after_comma)
        .expect("signature after comma");
    assert_eq!(help.active_parameter, Some(1));
    assert_eq!(help.active_parameter_name(), Some("Ra"));

    let r2_end = offset_of(source, "R2, R3") + 2;
    let help = provider
        .signature_help(&document, r2_end)
        .expect("signature at R2");
    assert_eq!(help.active_parameter, Some(1));

    let after_comma2 = offset_of(source, "R2, R3") + 4;
    let help = provider
        .signature_help(&document, after_comma2)
        .expect("signature before R3");
    assert_eq!(help.active_parameter, Some(2));

    let r3_end = offset_of(source, "R3 ") + 2;
    let help = provider
        .signature_help(&document, r3_end)
        .expect("signature at R3");
    assert_eq!(help.active_parameter, Some(2));
    assert_eq!(help.active_parameter_name(), Some("Rb"));

    let after_all = r3_end + 1;
    let help = provider
        .signature_help(&document, after_all)
        .expect("signature trailing space");
    assert_eq!(help.active_parameter, None);
    assert!(help.active_hint.is_none());

    // Lowercase mnemonic, label prefix and space-separated operands.
    let lower_start = offset_of(source, "add r1, r2");
    let help = provider
        .signature_help(&document, lower_start + "add r1, ".len())
        .expect("lowercase signature with label prefix");
    assert_eq!(help.mnemonic, "ADD");
    assert_eq!(help.label, "ADD Rd, Ra, Rb");
    assert_eq!(help.active_parameter, Some(1));

    let space_only = "GENE G\n    CMP R1 R2\nEND\n";
    let space_doc = EditorDocument::new(space_only);
    let space_offset = offset_of(space_only, "R1 R2") + "R1 ".len();
    let help = provider
        .signature_help(&space_doc, space_offset)
        .expect("space-separated signature");
    assert_eq!(help.mnemonic, "CMP");
    assert_eq!(help.label, "CMP Ra, Rb");
    assert_eq!(help.active_parameter, Some(1));

    // Arrow-separated syntax.
    let sense_start = offset_of(source, "SENSE NUTRIENTS -> R1");
    let help = provider
        .signature_help(&document, sense_start + "SENSE ".len())
        .expect("SENSE first operand");
    assert_eq!(help.label, Opcode::Sense.descriptor().operands);
    assert_eq!(help.parameters.len(), 2);
    assert_eq!(help.parameters[0].name, "CHANNEL");
    assert_eq!(help.parameters[1].name, "Rd");
    assert_eq!(help.active_parameter, Some(0));
    let after_arrow = sense_start + "SENSE NUTRIENTS -> ".len();
    let help = provider
        .signature_help(&document, after_arrow)
        .expect("SENSE after arrow");
    assert_eq!(help.active_parameter, Some(1));
    assert_eq!(help.active_parameter_name(), Some("Rd"));
    let partial_dest = sense_start + "SENSE NUTRIENTS -> R".len();
    let help = provider
        .signature_help(&document, partial_dest)
        .expect("SENSE incomplete destination");
    assert_eq!(help.active_parameter, Some(1));
    assert_eq!(help.active_span.unwrap().len(), 1);

    // LOAD with bracketed constant-pool operand and incomplete bracket.
    let load_start = offset_of(source, "LOAD R1, POOL[3]");
    let help = provider
        .signature_help(&document, load_start + "LOAD R1, ".len())
        .expect("LOAD second operand");
    assert_eq!(help.parameters.len(), 2);
    assert_eq!(help.active_parameter, Some(1));
    let help = provider
        .signature_help(&document, load_start + "LOAD R1, POOL[3".len())
        .expect("LOAD incomplete bracket");
    assert_eq!(help.active_parameter, Some(1));
    let help = provider
        .signature_help(&document, load_start + "LOAD R1, POOL[3]".len())
        .expect("LOAD complete");
    assert_eq!(help.active_parameter, Some(1));

    // Optional second operand of INC/DEC.
    let inc_start = offset_of(source, "INC R5, R6");
    let help = provider
        .signature_help(&document, inc_start + "INC ".len())
        .expect("INC signature");
    assert_eq!(help.label, "INC Rd[, Ra]");
    assert_eq!(help.parameters.len(), 2);
    assert!(!help.parameters[1].required);
    let help = provider
        .signature_help(&document, inc_start + "INC R5, ".len())
        .expect("INC optional operand");
    assert_eq!(help.active_parameter, Some(1));
    assert_eq!(help.active_parameter_required(), Some(false));

    // Zero-arity instruction.
    let halt_start = offset_of(source, "HALT");
    let help = provider
        .signature_help(&document, halt_start + "HALT".len())
        .expect("HALT signature");
    assert_eq!(help.label, "HALT");
    assert!(help.parameters.is_empty());
    assert!(help.active_parameter.is_none());

    // Comments: cursor inside comment returns None, cursor before comment works.
    let comment_source = "GENE G\n    ADD R1, R2 ; comment\nEND\n";
    let comment_doc = EditorDocument::new(comment_source);
    let comment_offset = offset_of(comment_source, "; comment");
    let inside_comment = comment_offset + 4;
    assert!(
        provider
            .signature_help(&comment_doc, inside_comment)
            .is_none()
    );
    let before_comment = offset_of(comment_source, "R2 ;") + 2;
    let help = provider
        .signature_help(&comment_doc, before_comment)
        .expect("signature before comment");
    assert_eq!(help.active_parameter, Some(1));
}

#[test]
fn signature_help_directives_and_unknown_mnemonics() {
    let provider = provider();
    let source = "CONST 10\nNONCODING 0AFF\nMUTATOR FIDELITY 0.5 CROSSOVER 2 WEIGHTS 1 2 3 4 5 6 7 8 9\nGENE G\n    .word 0x10\n    WORD 7\n    UNKNOWN R1\nEND\n";
    let document = EditorDocument::new(source);

    let const_start = offset_of(source, "CONST");
    let help = provider
        .signature_help(&document, const_start + "CONST ".len())
        .expect("CONST signature");
    assert_eq!(help.mnemonic, "CONST");
    assert_eq!(help.parameters.len(), 1);
    assert_eq!(help.active_parameter, Some(0));
    assert_eq!(help.active_parameter_required(), Some(true));

    let noncoding_start = offset_of(source, "NONCODING");
    let help = provider
        .signature_help(&document, noncoding_start + "NONCODING ".len())
        .expect("NONCODING signature");
    assert_eq!(help.parameters.len(), 1);
    assert_eq!(help.active_parameter, Some(0));
    assert_eq!(help.active_parameter_required(), Some(false));
    assert!(
        provider
            .signature_help(&document, noncoding_start + "NONCODING".len())
            .unwrap()
            .active_parameter
            .is_none()
    );

    let mutator_start = offset_of(source, "MUTATOR");
    let help = provider
        .signature_help(&document, mutator_start + "MUTATOR FIDELITY ".len())
        .expect("MUTATOR fidelity signature");
    assert_eq!(help.mnemonic, "MUTATOR");
    assert_eq!(help.parameters.len(), 14);
    assert_eq!(help.active_parameter, Some(1));
    assert_eq!(help.active_parameter_name(), Some("fidelity"));
    let weights_offset = offset_of(source, "WEIGHTS 1") + "WEIGHTS ".len();
    let help = provider
        .signature_help(&document, weights_offset)
        .expect("MUTATOR weights signature");
    assert_eq!(help.active_parameter, Some(5));
    assert_eq!(help.active_parameter_name(), Some("point"));

    let word_start = offset_of(source, ".word");
    let help = provider
        .signature_help(&document, word_start + ".word ".len())
        .expect(".word signature");
    assert_eq!(help.mnemonic, ".word");
    assert_eq!(help.label, ".word <u32>");
    assert_eq!(help.parameters.len(), 1);
    assert_eq!(help.active_parameter, Some(0));

    let word_alias_start = offset_of(source, "WORD");
    let help = provider
        .signature_help(&document, word_alias_start + "WORD ".len())
        .expect("WORD signature");
    assert_eq!(help.mnemonic, "WORD");
    assert_eq!(help.parameters.len(), 1);

    let unknown = offset_of(source, "UNKNOWN");
    assert!(
        provider
            .signature_help(&document, unknown + "UNKNOWN ".len())
            .is_none()
    );
    assert!(
        provider
            .signature_help(&document, offset_of(source, "R1") + 2)
            .is_none()
    );
}

#[test]
fn go_to_definition_and_references_for_scoped_labels() {
    let provider = provider();
    let source = "\
GENE A
    JMP Target
Loop:
    ADD R0, R1, 1
    JEQ Loop
Target:
    HALT
END
GENE B
Loop:
    JMP Loop
    HALT
END
";
    let document = EditorDocument::new(source);

    // Forward jump target in gene A.
    let target_use = offset_of(source, "JMP Target") + 4;
    let definition = provider
        .definition(&document, target_use)
        .expect("Target definition");
    assert_eq!(definition.name, "Target");
    assert_eq!(definition.kind, SymbolKind::Label);
    assert_eq!(definition.gene_index, Some(0));
    assert_eq!(definition.instruction_index, Some(3));
    assert_eq!(definition.pc, Some(4));
    assert_eq!(definition.line, 6);
    assert_eq!(definition.column, 1);
    assert!(!definition.ambiguous);
    assert_eq!(definition.span.start, offset_of(source, "Target:"));
    assert_eq!(definition.span.len(), "Target:".len());

    // Label definitions are scoped to the containing gene; same name in B
    // resolves to B's label, not A's.
    let b_use = offset_from(source, offset_of(source, "GENE B"), "JMP Loop") + 4;
    let definition = provider
        .definition(&document, b_use)
        .expect("Loop definition in B");
    assert_eq!(definition.name, "Loop");
    assert_eq!(definition.gene_index, Some(1));
    assert_eq!(definition.instruction_index, Some(0));
    assert_eq!(definition.pc, Some(0));
    assert_eq!(definition.line, 10);
    assert_eq!(definition.column, 1);

    let a_loop_def = offset_of(source, "Loop:");
    let definition = provider
        .definition(&document, a_loop_def)
        .expect("self definition");
    assert_eq!(definition.gene_index, Some(0));
    assert_eq!(definition.instruction_index, Some(1));
    assert_eq!(definition.pc, Some(1));

    let references = provider.references(&document, a_loop_def);
    assert_eq!(references.len(), 1);
    assert_eq!(references[0].name, "Loop");
    assert_eq!(references[0].kind, ReferenceKind::Label);
    assert_eq!(references[0].gene_index, Some(0));
    assert_eq!(references[0].instruction_index, Some(2));
    assert_eq!(references[0].pc, Some(3));
    assert_eq!(references[0].line, 5);
    assert_eq!(references[0].column, 9);
    assert!(!references[0].ambiguous);

    let filtered = provider.references_filtered(&document, target_use, ReferenceKind::Label);
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].line, 2);
    assert_eq!(filtered[0].column, 9);
    assert_eq!(filtered[0].instruction_index, Some(0));
    assert_eq!(filtered[0].pc, Some(0));
    assert!(
        provider
            .references_filtered(&document, target_use, ReferenceKind::GeneActive)
            .is_empty()
    );

    // The B-loop only references B's label.
    let b_references = provider.references(&document, b_use);
    assert_eq!(b_references.len(), 1);
    assert_eq!(b_references[0].gene_index, Some(1));
    assert_eq!(b_references[0].line, 11);
    assert_eq!(b_references[0].pc, Some(0));
}

#[test]
fn unresolved_labels_and_unverified_source_map_are_honest() {
    let provider = provider();
    let source = "\
GENE U
    JMP Missing
Known:
    HALT
END
";
    let document = EditorDocument::new(source);
    let missing = offset_of(source, "Missing");
    let hover = provider
        .hover_info(&document, missing)
        .expect("label hover");
    assert_eq!(hover.kind, SymbolKind::Label);
    assert!(hover.markdown().contains("Resolved:** no definition"));
    assert!(provider.definitions(&document, missing).is_empty());
    assert!(provider.references(&document, missing).is_empty());

    // Assembly fails because `Missing` is undefined, so the source map is
    // unverified and compiled pc addresses must stay None.
    let known = offset_of(source, "Known:");
    let definition = provider
        .definition(&document, known)
        .expect("Known definition");
    assert_eq!(definition.gene_index, Some(0));
    assert_eq!(definition.instruction_index, Some(1));
    assert_eq!(definition.pc, None);
    let hover = provider.hover_info(&document, known).expect("Known hover");
    assert!(hover.markdown().contains("Expected word offset"));
}

#[test]
fn go_to_definition_and_references_for_genes_active_express_silence() {
    let provider = provider();
    let source = "\
GENE Alpha WHEN ACTIVE:2 >= 0.5
    EXPRESS Beta
    SILENCE 2
    HALT
END
GENE Beta WHEN ANY ENERGY >= 10 OR ACTIVE:1 >= 0.5
    HALT
END
GENE Gamma
    SILENCE Beta
    HALT
END
";
    let document = EditorDocument::new(source);

    let beta_def = offset_of(source, "GENE Beta") + "GENE ".len();
    let definition = provider
        .definition(&document, beta_def)
        .expect("Beta definition");
    assert_eq!(definition.name, "Beta");
    assert_eq!(definition.kind, SymbolKind::Gene);
    assert_eq!(definition.gene_index, Some(1));
    assert_eq!(definition.line, 6);
    assert_eq!(definition.column, 6);
    assert_eq!(definition.pc, None);
    assert!(!definition.ambiguous);

    let express_beta = offset_of(source, "EXPRESS Beta") + "EXPRESS ".len();
    let definition = provider
        .definition(&document, express_beta)
        .expect("EXPRESS Beta definition");
    assert_eq!(definition.gene_index, Some(1));
    assert_eq!(
        definition.span,
        provider.definition(&document, beta_def).unwrap().span
    );

    let silence_index = offset_of(source, "SILENCE 2") + "SILENCE ".len();
    let definition = provider
        .definition(&document, silence_index)
        .expect("SILENCE 2 definition");
    assert_eq!(definition.name, "Gamma");
    assert_eq!(definition.gene_index, Some(2));
    assert_eq!(definition.line, 9);

    let active_two = offset_of(source, "ACTIVE:2");
    let definition = provider
        .definition(&document, active_two)
        .expect("ACTIVE:2 definition");
    assert_eq!(definition.name, "Gamma");
    assert_eq!(definition.gene_index, Some(2));

    let active_one = offset_of(source, "ACTIVE:1");
    let definition = provider
        .definition(&document, active_one)
        .expect("ACTIVE:1 definition");
    assert_eq!(definition.name, "Beta");
    assert_eq!(definition.gene_index, Some(1));

    // References for Beta: EXPRESS Beta, SILENCE Beta, ACTIVE:1.
    let references = provider.references(&document, beta_def);
    assert_eq!(references.len(), 3);
    let kinds: Vec<ReferenceKind> = references.iter().map(|reference| reference.kind).collect();
    assert_eq!(
        kinds,
        vec![
            ReferenceKind::GeneName,
            ReferenceKind::GeneActive,
            ReferenceKind::GeneName
        ]
    );
    assert_eq!(references[0].span.start, express_beta);
    assert_eq!(references[0].gene_index, Some(0));
    assert_eq!(references[0].instruction_index, Some(0));
    assert_eq!(references[0].pc, Some(0));
    assert_eq!(references[1].span.start, active_one);
    assert_eq!(references[1].gene_index, Some(1));
    assert_eq!(references[1].instruction_index, None);
    assert_eq!(references[1].pc, None);
    assert_eq!(
        references[2].span.start,
        offset_of(source, "SILENCE Beta") + "SILENCE ".len()
    );
    assert_eq!(references[2].gene_index, Some(2));
    assert_eq!(references[2].pc, Some(0));

    let names = provider.references_filtered(&document, beta_def, ReferenceKind::GeneName);
    assert_eq!(names.len(), 2);
    let active = provider.references_filtered(&document, beta_def, ReferenceKind::GeneActive);
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].name, "ACTIVE:1");
    let indices = provider.references_filtered(&document, beta_def, ReferenceKind::GeneIndex);
    assert!(indices.is_empty());

    // References for Gamma from its numeric index operand.
    let gamma_references = provider.references(&document, silence_index);
    assert_eq!(gamma_references.len(), 2);
    assert_eq!(gamma_references[0].kind, ReferenceKind::GeneActive);
    assert_eq!(gamma_references[0].span.start, active_two);
    assert_eq!(gamma_references[1].kind, ReferenceKind::GeneIndex);
    assert_eq!(gamma_references[1].span.start, silence_index);
    let gamma_index =
        provider.references_filtered(&document, silence_index, ReferenceKind::GeneIndex);
    assert_eq!(gamma_index.len(), 1);
    let gamma_active =
        provider.references_filtered(&document, active_two, ReferenceKind::GeneActive);
    assert_eq!(gamma_active.len(), 1);
}

#[test]
fn gene_reference_ambiguity_duplicates_and_unresolved_targets() {
    let provider = provider();
    let source = "\
GENE Only
    EXPRESS Missing
    SILENCE 99
    HALT
END
";
    let document = EditorDocument::new(source);
    let missing = offset_of(source, "Missing");
    let hover = provider
        .hover_info(&document, missing)
        .expect("unresolved name hover");
    assert_eq!(hover.kind, SymbolKind::Gene);
    assert!(hover.markdown().contains("Resolved:** none"));
    assert!(provider.definitions(&document, missing).is_empty());
    assert!(provider.references(&document, missing).is_empty());

    let out_of_range = offset_of(source, "SILENCE 99") + "SILENCE ".len();
    let hover = provider
        .hover_info(&document, out_of_range)
        .expect("unresolved index hover");
    assert!(hover.markdown().contains("no gene at index 99"));
    assert!(provider.definitions(&document, out_of_range).is_empty());
    assert!(provider.references(&document, out_of_range).is_empty());

    let duplicate_source = "\
GENE Dup
    HALT
END
GENE Dup
    EXPRESS Dup
    SILENCE 0
    HALT
END
GENE Other WHEN ACTIVE:1 >= 0.5
    HALT
END
";
    let duplicate_doc = EditorDocument::new(duplicate_source);
    let second_dup = offset_from(
        duplicate_source,
        offset_of(duplicate_source, "GENE Dup") + 1,
        "Dup",
    );
    let definitions = provider.definitions(&duplicate_doc, second_dup);
    assert_eq!(definitions.len(), 2);
    assert_eq!(definitions[0].gene_index, Some(0));
    assert_eq!(definitions[1].gene_index, Some(1));
    assert!(definitions.iter().all(|definition| definition.ambiguous));
    assert_eq!(
        provider
            .definition(&duplicate_doc, second_dup)
            .unwrap()
            .gene_index,
        Some(0)
    );

    let express_dup = offset_of(duplicate_source, "EXPRESS Dup") + "EXPRESS ".len();
    let hover = provider
        .hover_info(&duplicate_doc, express_dup)
        .expect("ambiguous hover");
    assert_eq!(hover.kind, SymbolKind::Gene);
    assert!(hover.markdown().contains("ambiguous"));
    assert!(hover.markdown().contains("2 genes"));
    assert_eq!(provider.definitions(&duplicate_doc, express_dup).len(), 2);

    // Assembly rejects ambiguous name references, so compiled pcs stay None.
    let references = provider.references(&duplicate_doc, express_dup);
    assert_eq!(references.len(), 3);
    assert_eq!(references[0].kind, ReferenceKind::GeneName);
    assert!(references[0].ambiguous);
    assert_eq!(references[0].pc, None);
    assert_eq!(references[1].kind, ReferenceKind::GeneIndex);
    assert!(!references[1].ambiguous);
    assert_eq!(references[1].pc, None);
    assert_eq!(references[2].kind, ReferenceKind::GeneActive);
    assert_eq!(
        references[2].span.start,
        offset_of(duplicate_source, "ACTIVE:1")
    );

    let active_one = offset_of(duplicate_source, "ACTIVE:1");
    let definition = provider
        .definition(&duplicate_doc, active_one)
        .expect("duplicate by index definition");
    assert_eq!(definition.gene_index, Some(1));
    assert!(definition.ambiguous);
    let active_references = provider.references(&duplicate_doc, active_one);
    assert_eq!(active_references.len(), 2);
    assert_eq!(active_references[0].kind, ReferenceKind::GeneName);
    assert!(active_references[0].ambiguous);
    assert_eq!(active_references[1].kind, ReferenceKind::GeneActive);
    assert!(!active_references[1].ambiguous);

    let silence_zero = offset_of(duplicate_source, "SILENCE 0") + "SILENCE ".len();
    let definition = provider
        .definition(&duplicate_doc, silence_zero)
        .expect("SILENCE 0 definition");
    assert_eq!(definition.gene_index, Some(0));
    assert!(definition.ambiguous);
}

#[test]
fn utf8_and_crlf_offsets_are_preserved() {
    let provider = provider();
    let source = "; комментарий — тест\r\nGENE G\r\n    ; ещё\r\n    HALT\r\nEND\r\n";
    let document = EditorDocument::new(source);
    // EditorDocument normalizes CRLF to LF; all public offsets address
    // `document.source()`.
    let text = document.source();
    assert!(!text.contains('\r'));
    let comment_offset = offset_of(text, "комментарий");
    assert!(provider.hover(&document, comment_offset).is_none());
    // Offset inside a multi-byte character is rejected.
    assert!(
        provider
            .signature_help(&document, comment_offset + 1)
            .is_none()
    );
    let halt = offset_of(text, "HALT");
    let hover = provider
        .hover_info(&document, halt)
        .expect("HALT after UTF-8 CRLF lines");
    assert_eq!(hover.kind, SymbolKind::Opcode);
    assert_eq!(hover.span().start, halt);
    assert_eq!(hover.span().len(), 4);
    assert!(hover.markdown().contains("ISA v1 opcode 16"));

    let signature_source = "; привет\r\nGENE G\r\n    ADD R1, R2\r\nEND\r\n";
    let signature_doc = EditorDocument::new(signature_source);
    let signature_text = signature_doc.source();
    let add = offset_of(signature_text, "ADD");
    let r2_end = offset_of(signature_text, "R2") + 2;
    let help = provider
        .signature_help(&signature_doc, r2_end)
        .expect("signature with UTF-8/CRLF lines");
    assert_eq!(help.mnemonic, "ADD");
    assert_eq!(help.active_parameter, Some(1));
    assert_eq!(help.mnemonic_span.start, add);
    assert_eq!(help.signature_span.start, add);
    assert_eq!(help.signature_span.end, r2_end);

    let nav_source = "; привет\r\nGENE G\r\nLoop:\r\n    JMP Loop\r\n    HALT\r\nEND\r\n";
    let nav_doc = EditorDocument::new(nav_source);
    let nav_text = nav_doc.source();
    let use_offset = offset_of(nav_text, "JMP Loop") + 4;
    let definition = provider
        .definition(&nav_doc, use_offset)
        .expect("label definition with CRLF/UTF-8");
    assert_eq!(definition.line, 3);
    assert_eq!(definition.column, 1);
    assert_eq!(definition.utf16_column, 1);
    let reference = provider
        .references(&nav_doc, use_offset)
        .into_iter()
        .next()
        .expect("label reference");
    assert_eq!(reference.line, 4);
    assert_eq!(reference.column, 9);
    assert_eq!(reference.utf16_column, 9);
}

#[test]
fn hover_and_navigation_are_deterministic_and_scale_to_4096_instructions() {
    let provider = provider();
    let mut source = String::from("GENE Big\n    JMP Target\nTarget:\n");
    for _ in 0..4095 {
        source.push_str("    HALT\n");
    }
    source.push_str("END\n");
    let document = EditorDocument::new(source.clone());

    let started = Instant::now();
    let last_halt = source.rfind("HALT").expect("last HALT");
    let first_hover = provider.hover_info(&document, last_halt);
    let second_hover = provider.hover_info(&document, last_halt);
    assert_eq!(first_hover, second_hover);
    let hover = first_hover.as_ref().expect("hover in large document");
    assert_eq!(hover.kind, SymbolKind::Opcode);

    let jump = offset_of(&source, "JMP Target") + 4;
    let definition = provider
        .definition(&document, jump)
        .expect("label definition in large document");
    assert_eq!(definition.name, "Target");
    assert_eq!(definition.gene_index, Some(0));
    assert_eq!(definition.instruction_index, Some(1));
    assert_eq!(definition.pc, Some(1));

    let references = provider.references(&document, jump);
    assert_eq!(references.len(), 1);
    assert_eq!(references[0].span.start, jump);

    let signature_offset = offset_of(&source, "JMP Target") + "JMP ".len();
    let help = provider
        .signature_help(&document, signature_offset)
        .expect("signature in large document");
    assert_eq!(help.mnemonic, "JMP");
    assert_eq!(help.active_parameter, Some(0));

    let elapsed = started.elapsed();
    assert!(
        elapsed.as_secs() < 15,
        "4096-instruction hover/signature/navigation took {elapsed:?}"
    );

    assert_eq!(
        provider.hover_info(&document, last_halt),
        first_hover,
        "repeated calls are deterministic"
    );
}
