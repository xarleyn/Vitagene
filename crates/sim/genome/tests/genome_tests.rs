use proptest::prelude::*;
use vitagene_core::GenomeId;
use vitagene_genome::*;

const DOC_PROGRAM: &str = r#"
; Example from docs/04-cell-and-genevm.md
GENE FindFood
    SENSE NUTRIENTS -> R0
    GRADIENT NUTRIENTS -> R1
    CMP R0, 20
    JGE Consume
    ROTATE R1
    THRUST 0.8
    HALT

Consume:
    ABSORB NUTRIENTS, 5
    HALT
END

GENE Reproduction
    SENSE ENERGY -> R0
    CMP R0, 150
    JLT Exit
    REPLICATE
    DIVIDE
Exit:
    HALT
END
"#;

#[test]
fn opcode_table_has_all_documented_instructions() {
    assert_eq!(Opcode::ALL.len(), 45);
    assert_eq!(OPCODE_COUNT, 45);
    let names: Vec<&str> = Opcode::ALL.iter().map(|o| o.mnemonic()).collect();
    for expected in [
        "ADD",
        "SUB",
        "MUL",
        "DIV",
        "MIN",
        "MAX",
        "CMP",
        "AND",
        "OR",
        "NOT",
        "JMP",
        "JEQ",
        "JNE",
        "JLT",
        "JGE",
        "SKIP",
        "HALT",
        "LOAD",
        "STORE",
        "INC",
        "DEC",
        "SENSE",
        "SCAN",
        "GRADIENT",
        "MOVE",
        "ROTATE",
        "THRUST",
        "ABSORB",
        "SYNTHESIZE",
        "CONVERT",
        "EMIT",
        "RECEIVE",
        "ATTACH",
        "DETACH",
        "TRANSFER",
        "REPLICATE",
        "DIVIDE",
        "EXPRESS",
        "SILENCE",
        "REPAIR",
        "REINFORCE",
        "DIGEST",
        "PUNCTURE",
        "EXCHANGE",
        "INTEGRATE",
    ] {
        assert!(names.contains(&expected), "missing opcode {expected}");
        assert!(Opcode::from_mnemonic(expected).is_some());
    }
    for (index, op) in Opcode::ALL.iter().enumerate() {
        assert_eq!(op.as_u8() as usize, index);
        assert_eq!(Opcode::from_u8(index as u8), Some(*op));
        assert_eq!(Opcode::from_mnemonic(op.mnemonic()), Some(*op));
        assert_eq!(
            op.mnemonic().to_ascii_lowercase().as_str(),
            op.mnemonic().to_ascii_lowercase()
        );
    }
    assert_eq!(Opcode::from_u8(45), None);
    assert_eq!(Opcode::from_mnemonic("NOPE"), None);
}

#[test]
fn instruction_bit_layout_roundtrip() {
    let insn = Instruction::encode(Opcode::Add, 15, 3, 7, -1234);
    assert_eq!(insn.raw_opcode(), 0);
    assert_eq!(insn.rd(), 15);
    assert_eq!(insn.ra(), 3);
    assert_eq!(insn.rb(), 7);
    assert_eq!(insn.imm14(), -1234);
    assert_eq!(Instruction::from_word(insn.word()), insn);
    let unsigned = Instruction::encode_unsigned(Opcode::Express, 0, 0, 0, 0x3FFF);
    assert_eq!(unsigned.imm14_raw(), 0x3FFF);
    assert_eq!(unsigned.imm14(), -1);
    assert_eq!(unsigned.opcode(), Some(Opcode::Express));
    // Unknown opcode word is preserved.
    let raw = Instruction::from_word(0xFFFF_FFFF);
    assert_eq!(raw.raw_opcode(), 0x3F);
    assert_eq!(raw.opcode(), None);
    assert_eq!(raw.word(), 0xFFFF_FFFF);
}

#[test]
fn fixed_point_literals_are_deterministic_and_roundtrip() {
    assert_eq!(parse_q16("20").unwrap(), 20 * Q16_ONE);
    assert_eq!(parse_q16("-5").unwrap(), -5 * Q16_ONE);
    assert_eq!(parse_q16("0.5").unwrap(), 32768);
    assert_eq!(parse_q16("0.8").unwrap(), 52429);
    assert_eq!(parse_q16("0.8000030517578125").unwrap(), 52429);
    assert!(parse_q16("abc").is_err());
    assert!(parse_q16("1.2.3").is_err());
    assert!(parse_q16("999999").is_err());
    assert!(parse_q16("0.12345678901234567").is_err());
    for raw in [
        0,
        1,
        -1,
        32768,
        52429,
        -52429,
        20 * Q16_ONE,
        i32::MAX,
        i32::MIN + 1,
        123_456_789,
        -987_654_321,
    ] {
        let text = format_q16(raw);
        assert_eq!(parse_q16(&text).unwrap(), raw, "raw {raw} text {text}");
    }
    assert_eq!(format_q16(20 * Q16_ONE), "20");
    assert_eq!(format_q16((20 * Q16_ONE) / 2), "10");
}

#[test]
fn assemble_docs_example_and_check_structure() {
    let genome = assemble(DOC_PROGRAM).unwrap();
    assert_eq!(genome.genes.len(), 2);
    assert_eq!(genome.genes[0].name, "FindFood");
    assert_eq!(genome.genes[1].name, "Reproduction");
    assert_eq!(genome.constants, vec![52429]);
    // Pseudo-instructions expanded to LOAD + register form.
    let find = &genome.genes[0];
    let ops: Vec<Opcode> = find
        .instructions
        .iter()
        .map(|i| i.opcode().unwrap())
        .collect();
    assert_eq!(
        ops,
        vec![
            Opcode::Sense,
            Opcode::Gradient,
            Opcode::Load,
            Opcode::Cmp,
            Opcode::Jge,
            Opcode::Rotate,
            Opcode::Load,
            Opcode::Thrust,
            Opcode::Halt,
            Opcode::Load,
            Opcode::Absorb,
            Opcode::Halt,
        ]
    );
    // CMP R0, 20 uses small-integer LOAD immediate mode.
    let load20 = find.instructions[2];
    assert_eq!(load20.rb(), 2);
    assert_eq!(load20.imm14(), 20);
    // JGE Consume resolves to index 9.
    let jge = find.instructions[4];
    assert_eq!(jge.jump_target(4, find.instructions.len()), Some(9));
    // THRUST 0.8 loads pool constant 0.
    let load_thrust = find.instructions[6];
    assert_eq!(load_thrust.rb(), 1);
    assert_eq!(load_thrust.imm14_raw(), 0);
    // ABSORB NUTRIENTS, 5 uses small integer 5.
    let load5 = find.instructions[9];
    assert_eq!(load5.rb(), 2);
    assert_eq!(load5.imm14(), 5);
    let absorb = find.instructions[10];
    assert_eq!(absorb.opcode(), Some(Opcode::Absorb));
    assert_eq!(absorb.ra(), Channel::Nutrients as u8);
    assert_eq!(absorb.rb(), load5.rd());

    let reproduction = &genome.genes[1];
    let jlt = reproduction.instructions[3];
    assert_eq!(jlt.opcode(), Some(Opcode::Jlt));
    assert_eq!(jlt.jump_target(3, reproduction.instructions.len()), Some(6));

    // Binary roundtrip.
    let bytes = genome.encode().unwrap();
    let decoded = Genome::decode(&bytes).unwrap();
    assert_eq!(decoded, genome);
    assert_eq!(decoded.encode().unwrap(), bytes);

    // Text disassemble -> assemble roundtrip.
    let text = disassemble(&genome);
    assert!(text.contains("GENE FindFood"));
    assert!(text.contains("CONST 0.8"));
    assert!(text.contains("JGE L9"));
    assert!(text.contains("ABSORB NUTRIENTS, R2"));
    let text = disassemble(&decoded);
    let reassembled = assemble(&text).unwrap();
    assert_eq!(reassembled, genome);
    assert_eq!(reassembled.encode().unwrap(), bytes);
    assert_eq!(disassemble_bytes(&bytes).unwrap(), text);
}

#[test]
fn asm_supports_all_opcodes_channels_and_promoters() {
    let src = r#"
CONST 3.25
NONCODING 00FF10

GENE Everything PRIORITY 12 COST 2.5 WHEN ALL NUTRIENTS >= 1 AND ENERGY < 100
    ADD R1, R2, R3
    SUB R1, R2, R3
    MUL R1, R2, R3
    DIV R1, R2, R3
    MIN R1, R2, R3
    MAX R1, R2, R3
    CMP R2, R3
    AND R1, R2, R3
    OR R1, R2, R3
    NOT R1, R2
    JMP Target
    JEQ Target
    JNE Target
    JLT Target
    JGE Target
    SKIP
    HALT
    LOAD R1, [R2 + 3]
    LOAD R1, [R2 + -2]
    LOAD R1, [R2]
    LOAD R1, POOL[0]
    LOAD R1, #-7
    LOAD R1, 1.5
    STORE R1, [R2 + 4]
    INC R1, R2
    DEC R3
    SENSE NUTRIENTS -> R0
    SENSE ENERGY -> R1
    SENSE LIGHT -> R2
    SENSE TEMPERATURE -> R3
    SENSE OXYGEN -> R4
    SENSE TOXINS -> R5
    SENSE BIOMASS -> R6
    SENSE WATER -> R7
    SENSE INTEGRITY -> R8
    SENSE AGE -> R9
    SENSE NEIGHBORS -> R10
    SENSE SIGNAL -> R11
    SENSE PHEROMONE -> R12
    SENSE DAMAGE -> R13
    SENSE WASTE -> R14
    SENSE KIN -> R15
    SCAN NEIGHBORS -> R0
    SCAN KIN -> R0
    SCAN NEAREST_DIST -> R0
    SCAN NEAREST_DIR -> R0
    SCAN SIGNAL -> R0
    SCAN DANGER -> R0
    SCAN FOOD -> R0
    SCAN EMPTY -> R0
    SCAN 9 -> R0
    GRADIENT NUTRIENTS -> R1
    MOVE R1, R2
    ROTATE R1
    THRUST R2
    ABSORB NUTRIENTS, R2
    SYNTHESIZE BIOMASS, R3
    CONVERT R2, NUTRIENTS, BIOMASS
    EMIT SIGNAL, R2
    RECEIVE 0 -> R4
    ATTACH R5
    DETACH R5
    TRANSFER R2, R3, NUTRIENTS
    REPLICATE
    DIVIDE
    EXPRESS Everything
    SILENCE 0
    REPAIR R2
    REINFORCE R2
    DIGEST R2, R3
    PUNCTURE R2
    EXCHANGE R2
    INTEGRATE 0
Target:
    HALT
END

GENE Second PRIORITY -5 COST 0 WHEN ANY LIGHT > 50 OR ACTIVE:0 == 1
    THRUST 0.8
    EXPRESS Everything
    SILENCE Second
    HALT
END
"#;
    let genome = assemble(src).unwrap();
    assert_eq!(genome.genes.len(), 2);
    assert_eq!(genome.constants, vec![212_992, 98_304, 52_429]);
    assert_eq!(genome.noncoding, vec![0x00, 0xFF, 0x10]);
    let g0 = &genome.genes[0];
    assert_eq!(g0.priority, 12);
    assert_eq!(g0.expression_cost, 163_840);
    assert_eq!(g0.promoter.logic, PromoterLogic::All);
    assert_eq!(g0.promoter.conditions.len(), 2);
    assert_eq!(
        g0.promoter.conditions[0].source,
        ConditionSource::Channel(0)
    );
    assert_eq!(g0.promoter.conditions[0].op, CompareOp::Ge);
    assert_eq!(g0.promoter.conditions[0].threshold, Q16_ONE);
    assert_eq!(g0.promoter.conditions[1].op, CompareOp::Lt);
    assert_eq!(g0.promoter.conditions[1].threshold, 100 * Q16_ONE);

    let g1 = &genome.genes[1];
    assert_eq!(g1.priority, -5);
    assert_eq!(g1.promoter.logic, PromoterLogic::Any);
    assert_eq!(g1.promoter.conditions.len(), 2);
    assert_eq!(
        g1.promoter.conditions[1].source,
        ConditionSource::GeneActive(0)
    );
    // EXPRESS Everything resolved by gene name to index 0.
    assert_eq!(g1.instructions[0].opcode(), Some(Opcode::Load));
    assert_eq!(g1.instructions[1].opcode(), Some(Opcode::Thrust));
    let first = g1.instructions[2];
    assert_eq!(first.opcode(), Some(Opcode::Express));
    assert_eq!(first.imm14_raw(), 0);
    let silence = g1.instructions[3];
    assert_eq!(silence.opcode(), Some(Opcode::Silence));
    assert_eq!(silence.imm14_raw(), 1);

    // Every generated opcode is a known valid opcode.
    for gene in &genome.genes {
        for insn in &gene.instructions {
            assert!(insn.opcode().is_some(), "raw {:#x}", insn.word());
        }
    }
    let bytes = genome.encode().unwrap();
    let decoded = Genome::decode(&bytes).unwrap();
    assert_eq!(decoded, genome);
    let text = disassemble(&decoded);
    let again = assemble(&text).unwrap();
    assert_eq!(again, genome);
    assert_eq!(again.encode().unwrap(), bytes);
}

#[test]
fn raw_word_and_noncanonical_instructions_roundtrip() {
    let src = r#"
GENE Raw
    .word 0xFFFFFFFF
    ADD R1, R2, R3
    .word 0x00000000
    HALT
END
"#;
    let genome = assemble(src).unwrap();
    assert_eq!(genome.genes[0].instructions[0].word(), 0xFFFF_FFFF);
    let text = disassemble(&genome);
    assert!(text.contains(".word 0xFFFFFFFF"));
    let reassembled = assemble(&text).unwrap();
    assert_eq!(reassembled, genome);
    let bytes = genome.encode().unwrap();
    assert_eq!(Genome::decode(&bytes).unwrap(), genome);
}

#[test]
fn promoter_evaluation_all_any_and_gene_activity() {
    let mut channels = [0i32; 16];
    channels[Channel::Nutrients as usize] = 25 * Q16_ONE;
    channels[Channel::Energy as usize] = 10 * Q16_ONE;
    let all = Promoter {
        logic: PromoterLogic::All,
        conditions: vec![
            Condition::channel(Channel::Nutrients, CompareOp::Ge, 20 * Q16_ONE),
            Condition::channel(Channel::Energy, CompareOp::Gt, 50 * Q16_ONE),
        ],
    };
    assert!(!all.is_satisfied(&channels, &|_| false));
    let any = Promoter {
        logic: PromoterLogic::Any,
        conditions: all.conditions.clone(),
    };
    assert!(any.is_satisfied(&channels, &|_| false));
    assert!(Promoter::always().is_satisfied(&channels, &|_| false));
    let active_cond = Promoter {
        logic: PromoterLogic::All,
        conditions: vec![Condition {
            source: ConditionSource::GeneActive(2),
            op: CompareOp::Eq,
            threshold: Q16_ONE,
        }],
    };
    assert!(!active_cond.is_satisfied(&channels, &|idx| idx == 0));
    assert!(active_cond.is_satisfied(&channels, &|idx| idx == 2));
}

#[test]
fn asm_errors_have_useful_diagnostics() {
    let cases = [
        ("GENE A\nFROB R0\nEND", "unknown mnemonic"),
        ("GENE A\nADD R16, R1, R2\nEND", "invalid register"),
        ("GENE A\nJMP Missing\nEND", "undefined label"),
        ("GENE A\nX:\nX:\nHALT\nEND", "duplicate label"),
        ("GENE A\nLOAD R0, 1.2.3\nEND", "invalid literal"),
        ("GENE A\nSENSE NOPE -> R0\nEND", "unknown channel"),
        ("GENE A\nEXPRESS Missing\nEND", "unknown gene"),
        (
            "GENE A WHEN NUTRIENTS > 1 OR ENERGY > 1 AND LIGHT > 1\nHALT\nEND",
            "mixed AND/OR",
        ),
        (
            "GENE A\nWHEN NUTRIENTS > 1 AND ENERGY > 1\nHALT\nEND\nGENE B\nHALT",
            "unterminated GENE",
        ),
        ("GENE bad-name\nHALT\nEND", "invalid gene name"),
        ("GENE A\nHALT\nEND\nHALT", "outside GENE"),
        ("GENE A\nEND", "no instructions"),
        ("CONST 1\n", "no GENE"),
        ("GENE A\nADD R0, R1\nEND", "expects 3 operand"),
    ];
    for (src, expected) in cases {
        let err = assemble(src).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains(expected),
            "source:\n{src}\nerror: {msg}\nexpected substring: {expected}"
        );
        assert!(msg.contains("line"), "error lacks line number: {msg}");
    }
    // No free scratch register when all 16 registers are explicitly referenced.
    let reg_src = "GENE AllRegs\n    ADD R0, R1, R2\n    ADD R3, R4, R5\n    ADD R6, R7, R8\n    ADD R9, R10, R11\n    ADD R12, R13, R14\n    ADD R0, R15, R1\n    THRUST 0.5\n    HALT\nEND\n";
    let err = assemble(reg_src).unwrap_err();
    assert!(err.to_string().contains("scratch register"));
}

#[test]
fn limits_are_enforced_in_assembly_and_decode() {
    // 4096 instructions allowed, 4097 rejected.
    let mut src = String::from("GENE Big\n");
    for _ in 0..4096 {
        src.push_str("    HALT\n");
    }
    src.push_str("END\n");
    let ok = assemble(&src).unwrap();
    assert_eq!(ok.instruction_count(), 4096);
    let bytes = ok.encode().unwrap();
    assert_eq!(Genome::decode(&bytes).unwrap(), ok);
    src.insert_str(src.len() - 4, "    HALT\n");
    let err = assemble(&src).unwrap_err();
    assert!(err.to_string().contains("4096"));

    // Too many genes.
    let mut many = String::new();
    for i in 0..257 {
        many.push_str(&format!("GENE G{i}\n    HALT\nEND\n"));
    }
    let err = assemble(&many).unwrap_err();
    assert!(err.to_string().contains("too many genes"));

    // Too many promoter conditions.
    let conds = "GENE P WHEN ALL NUTRIENTS > 0 AND NUTRIENTS > 1 AND NUTRIENTS > 2 AND NUTRIENTS > 3 AND NUTRIENTS > 4\n    HALT\nEND\n";
    let err = assemble(conds).unwrap_err();
    assert!(err.to_string().contains("too many promoter conditions"));
    let _ = many;
}

#[test]
fn malformed_binary_is_rejected_without_panic() {
    let genome = assemble(DOC_PROGRAM).unwrap();
    let valid = genome.encode().unwrap();

    let mut bad_magic = valid.clone();
    bad_magic[0] = b'X';
    assert!(matches!(
        Genome::decode(&bad_magic),
        Err(GenomeError::InvalidMagic)
    ));

    let mut bad_fmt = valid.clone();
    bad_fmt[4] = 3;
    assert!(matches!(
        Genome::decode(&bad_fmt),
        Err(GenomeError::UnsupportedFormatVersion(3))
    ));
    // Version 2 without its required mutator locus block is rejected.
    let mut missing_locus = valid.clone();
    missing_locus[4] = 2;
    assert!(matches!(
        Genome::decode(&missing_locus),
        Err(GenomeError::UnexpectedEof { .. })
    ));

    let mut bad_isa = valid.clone();
    bad_isa[6] = 9;
    assert!(matches!(
        Genome::decode(&bad_isa),
        Err(GenomeError::UnsupportedIsaVersion(9))
    ));

    let mut trailing = valid.clone();
    trailing.push(0);
    assert!(matches!(
        Genome::decode(&trailing),
        Err(GenomeError::TrailingBytes(_))
    ));

    // Every truncation must fail gracefully.
    for cut in 0..valid.len() {
        assert!(Genome::decode(&valid[..cut]).is_err());
    }
    // Oversized buffer rejected by size check.
    let huge = vec![0u8; MAX_GENOME_BYTES + 1];
    assert!(matches!(
        Genome::decode(&huge),
        Err(GenomeError::TooLarge { .. })
    ));
    // Declared huge counts rejected before allocation.
    let mut huge_counts = valid.clone();
    huge_counts[8..10].copy_from_slice(&u16::MAX.to_le_bytes());
    assert!(Genome::decode(&huge_counts).is_err());
    let mut huge_genes = valid.clone();
    huge_genes[10..12].copy_from_slice(&u16::MAX.to_le_bytes());
    assert!(Genome::decode(&huge_genes).is_err());
    let mut huge_noncoding = valid.clone();
    huge_noncoding[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Genome::decode(&huge_noncoding).is_err());

    // Invalid UTF-8 in name.
    let mut bad_utf8 = Vec::new();
    bad_utf8.extend_from_slice(b"VGEN");
    bad_utf8.extend_from_slice(&1u16.to_le_bytes());
    bad_utf8.extend_from_slice(&1u16.to_le_bytes());
    bad_utf8.extend_from_slice(&0u16.to_le_bytes());
    bad_utf8.extend_from_slice(&1u16.to_le_bytes());
    bad_utf8.extend_from_slice(&0u32.to_le_bytes());
    bad_utf8.push(1);
    bad_utf8.push(0xFF);
    // Enough trailing bytes to satisfy the minimum-payload pre-check.
    bad_utf8.extend_from_slice(&[0u8; 32]);
    assert!(matches!(
        Genome::decode(&bad_utf8),
        Err(GenomeError::InvalidUtf8(0)) | Err(GenomeError::InvalidGeneName { .. })
    ));

    // Invalid instruction opcode is preserved (VM faults safely later).
    let mut with_unknown = genome.clone();
    with_unknown.genes[0].instructions[0] = vitagene_genome::Instruction::from_word(0xFC00_0000);
    let bytes = with_unknown.encode().unwrap();
    let decoded = Genome::decode(&bytes).unwrap();
    assert_eq!(decoded.genes[0].instructions[0].opcode(), None);
    assert_eq!(decoded, with_unknown);
}

#[test]
fn negative_expression_cost_rejected() {
    let mut genome = assemble("GENE A\n    HALT\nEND\n").unwrap();
    genome.genes[0].expression_cost = -1;
    assert!(matches!(
        genome.validate(),
        Err(GenomeError::NegativeExpressionCost(-1))
    ));
    assert!(genome.encode().is_err());
    let mut bytes = assemble("GENE A\n    HALT\nEND\n")
        .unwrap()
        .encode()
        .unwrap();
    // Locate expression cost field: header 16 bytes, gene: name_len(1)+name(1)+logic(1)+cond_count(1)
    // + priority(2) => expression cost at 16+6=22.
    bytes[22..26].copy_from_slice(&(-5i32).to_le_bytes());
    assert!(matches!(
        Genome::decode(&bytes),
        Err(GenomeError::NegativeExpressionCost(-5))
    ));
}

proptest! {
    #[test]
    fn proptest_decode_never_panics_and_roundtrips(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
        if let Ok(genome) = Genome::decode(&bytes) {
            let encoded = genome.encode().unwrap();
            prop_assert_eq!(encoded, bytes);
            let text = disassemble(&genome);
            let reassembled = assemble(&text).unwrap();
            prop_assert_eq!(&reassembled, &genome);
        }
    }

    #[test]
    fn proptest_valid_header_random_body_never_panics(
        constant_count in 0u16..8,
        gene_count in any::<u16>(),
        noncoding_len in any::<u32>(),
        body in prop::collection::vec(any::<u8>(), 0..256)
    ) {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"VGEN");
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&constant_count.to_le_bytes());
        bytes.extend_from_slice(&gene_count.to_le_bytes());
        bytes.extend_from_slice(&noncoding_len.to_le_bytes());
        bytes.extend_from_slice(&body);
        if let Ok(genome) = Genome::decode(&bytes) {
            prop_assert!(genome.validate().is_ok());
        }
    }

    #[test]
    fn proptest_assembler_never_panics_on_arbitrary_text(
        text in prop::collection::vec(any::<char>(), 0..300)
            .prop_map(|chars| chars.into_iter().collect::<String>())
    ) {
        if let Ok(genome) = assemble(&text) {
            prop_assert!(genome.validate().is_ok());
            prop_assert_eq!(Genome::decode(&genome.encode().unwrap()).unwrap(), genome);
        }
    }
}

#[test]
fn default_store_never_issues_the_reserved_zero_id() {
    let genome = assemble(DOC_PROGRAM).unwrap();
    for via_bytes in [false, true] {
        let mut store = GenomeStore::default();
        let id = if via_bytes {
            store.intern(&genome.encode().unwrap()).unwrap()
        } else {
            store.intern_genome(&genome).unwrap()
        };
        assert_eq!(id, GenomeId(1));
        let restored = GenomeStore::from_snapshot(store.export_snapshot()).unwrap();
        assert_eq!(restored.get(id), Some(&genome));
    }
}

#[test]
fn store_intern_dedups_and_snapshots_preserve_ids() {
    let genome_a = assemble(DOC_PROGRAM).unwrap();
    let genome_b = assemble("GENE Other\n    HALT\nEND\n").unwrap();
    let bytes_a = genome_a.encode().unwrap();
    let bytes_b = genome_b.encode().unwrap();
    assert_ne!(bytes_a, bytes_b);

    let mut store = GenomeStore::new();
    assert!(store.is_empty());
    let id_a1 = store.intern(&bytes_a).unwrap();
    let id_a2 = store.intern_genome(&genome_a).unwrap();
    assert_eq!(id_a1, id_a2);
    assert_eq!(store.len(), 1);
    let id_b = store.intern(&bytes_b).unwrap();
    assert_ne!(id_a1, id_b);
    assert_eq!(store.len(), 2);
    assert_eq!(store.get(id_a1), Some(&genome_a));
    assert_eq!(store.get_bytes(id_b), Some(bytes_b.as_slice()));
    assert_eq!(store.get_digest(id_a1), Some(digest_bytes(&bytes_a)));
    assert_eq!(store.get_digest(id_b), Some(digest_bytes(&bytes_b)));
    assert_eq!(store.lookup_digest(&digest_bytes(&bytes_a)), Some(id_a1));
    assert!(store.get(GenomeId(999)).is_none());
    assert_eq!(id_a1, GenomeId(1));
    assert_eq!(id_b, GenomeId(2));

    // Malformed input does not mutate the store.
    assert!(store.intern(b"not a genome").is_err());
    assert_eq!(store.len(), 2);

    let snapshot = store.export_snapshot();
    assert_eq!(snapshot.entries.len(), 2);
    assert_eq!(snapshot.entries[0].id, id_a1);
    assert_eq!(snapshot.entries[1].id, id_b);
    let restored = GenomeStore::from_snapshot(snapshot.clone()).unwrap();
    assert_eq!(restored.len(), 2);
    assert_eq!(restored.get(id_a1), Some(&genome_a));
    assert_eq!(restored.get(id_b), Some(&genome_b));
    assert_eq!(restored.get_digest(id_b), Some(digest_bytes(&bytes_b)));
    // New genome after restore gets a fresh id.
    let mut restored = restored;
    let genome_c = assemble("GENE Third\n    HALT\nEND\n").unwrap();
    let id_c = restored.intern_genome(&genome_c).unwrap();
    assert!(id_c != id_a1 && id_c != id_b);

    // Corrupted snapshot rejected.
    let mut corrupted = snapshot.clone();
    corrupted.entries[0].digest[0] ^= 0xFF;
    assert!(matches!(
        GenomeStore::from_snapshot(corrupted),
        Err(StoreError::DigestMismatch { .. })
    ));
    let mut duplicate_id = snapshot.clone();
    duplicate_id.entries[1].id = duplicate_id.entries[0].id;
    assert!(matches!(
        GenomeStore::from_snapshot(duplicate_id),
        Err(StoreError::DuplicateId(_))
    ));
    let mut duplicate_digest = snapshot.clone();
    duplicate_digest.entries[1].digest = duplicate_digest.entries[0].digest;
    assert!(matches!(
        GenomeStore::from_snapshot(duplicate_digest),
        Err(StoreError::DigestMismatch { .. })
    ));
    let mut bad_bytes = snapshot.clone();
    bad_bytes.entries[0].bytes[0] = b'X';
    bad_bytes.entries[0].digest = digest_bytes(&bad_bytes.entries[0].bytes);
    assert!(GenomeStore::from_snapshot(bad_bytes).is_err());
}

#[test]
fn mutation_primitives_are_safe_and_produce_valid_genomes() {
    let base = assemble(DOC_PROGRAM).unwrap();
    let other = assemble(
        "GENE Donor WHEN NUTRIENTS > 1\n    SENSE NUTRIENTS -> R0\n    ABSORB NUTRIENTS, R0\n    HALT\nEND\n",
    )
    .unwrap();

    let mut rng = SplitMix64::new(42);
    for kind in MutationKind::ALL {
        let mutated = base.mutate(kind, &mut rng);
        let bytes = mutated.encode().expect("mutation must encode");
        let decoded = Genome::decode(&bytes).unwrap();
        assert_eq!(decoded, mutated);
        assert!(decoded.instruction_count() <= MAX_INSTRUCTIONS);
        assert!(decoded.genes.len() <= MAX_GENES);
        let text = disassemble(&decoded);
        assert_eq!(assemble(&text).unwrap(), decoded);
    }
    for _ in 0..20 {
        let crossed = base.mutate_crossover(&other, &mut rng);
        assert!(crossed.validate().is_ok());
        assert_eq!(Genome::decode(&crossed.encode().unwrap()).unwrap(), crossed);
        let hybrid = base.mutate_fragment_exchange(&other, &mut rng);
        assert!(hybrid.validate().is_ok());
        assert_eq!(Genome::decode(&hybrid.encode().unwrap()).unwrap(), hybrid);
        let doubled = base.mutate_genome_duplication();
        assert!(doubled.validate().is_ok());
        assert_eq!(doubled.instruction_count(), base.instruction_count() * 2);
        let random = base.mutate_random(&mut rng);
        assert!(random.validate().is_ok());
    }

    // Determinism: same seed -> identical result.
    let a = base.mutate(MutationKind::Substitution, &mut SplitMix64::new(7));
    let b = base.mutate(MutationKind::Substitution, &mut SplitMix64::new(7));
    assert_eq!(a, b);

    // Closure adapter works.
    let mut counter = 0u64;
    let mut closure_rng = FnRng(|| {
        counter = counter.wrapping_add(0x1234_5678);
        counter
    });
    let mutated = base.mutate_point(&mut closure_rng);
    assert!(mutated.validate().is_ok());
}

#[test]
fn mutations_handle_minimal_genomes_and_limits() {
    // Empty genome (manually constructed invalid) never panics and yields a valid genome.
    let empty = Genome {
        genes: vec![],
        constants: vec![],
        noncoding: vec![],
        mutator: None,
    };
    let mut rng = SplitMix64::new(1);
    for kind in MutationKind::ALL {
        let out = empty.mutate(kind, &mut rng);
        assert!(out.validate().is_ok(), "kind {kind:?}");
        assert!(Genome::decode(&out.encode().unwrap()).is_ok());
    }
    let cross = empty.mutate_crossover(&empty, &mut rng);
    assert!(cross.validate().is_ok());
    let exchange = empty.mutate_fragment_exchange(&empty, &mut rng);
    assert!(exchange.validate().is_ok());

    // One-instruction genome.
    let one = assemble("GENE One\n    HALT\nEND\n").unwrap();
    for kind in MutationKind::ALL {
        let out = one.mutate(kind, &mut rng);
        assert!(out.validate().is_ok(), "kind {kind:?}");
        assert!(Genome::decode(&out.encode().unwrap()).is_ok());
        assert!(!out.genes.is_empty());
        assert!(out.genes.iter().all(|g| !g.instructions.is_empty()));
    }

    // Gene at maximum instruction count: insert/duplicate/genome-duplication saturate safely.
    let mut big_src = String::from("GENE Big\n");
    for _ in 0..MAX_INSTRUCTIONS {
        big_src.push_str("    HALT\n");
    }
    big_src.push_str("END\n");
    let big = assemble(&big_src).unwrap();
    for kind in [
        MutationKind::Insertion,
        MutationKind::Duplication,
        MutationKind::GenomeDuplication,
    ] {
        let out = big.mutate(kind, &mut rng);
        assert!(out.validate().is_ok());
        assert!(out.instruction_count() <= MAX_INSTRUCTIONS);
        assert!(Genome::decode(&out.encode().unwrap()).is_ok());
    }

    // Maximum genes + one instruction each.
    let mut many_src = String::new();
    for i in 0..MAX_GENES {
        many_src.push_str(&format!("GENE G{i}\n    HALT\nEND\n"));
    }
    let many = assemble(&many_src).unwrap();
    assert_eq!(many.genes.len(), MAX_GENES);
    let out = many.mutate(MutationKind::Duplication, &mut rng);
    assert!(out.validate().is_ok());
    assert!(out.genes.len() <= MAX_GENES);
    let out = many.mutate_genome_duplication();
    assert!(out.validate().is_ok());
    // Transitional regulatory mutation on a gene with full conditions.
    let reg = assemble(
        "GENE R WHEN ALL NUTRIENTS > 1 AND ENERGY > 2 AND LIGHT > 3 AND OXYGEN > 4\n    HALT\nEND\n",
    )
    .unwrap();
    for seed in 0..30 {
        let out = reg.mutate_regulatory(&mut SplitMix64::new(seed));
        assert!(out.validate().is_ok());
        assert!(out.genes[0].promoter.conditions.len() <= MAX_PROMOTER_CONDITIONS);
    }
}

#[test]
fn mutated_programs_do_not_panic_disassembly_or_validation_chain() {
    let base = assemble(DOC_PROGRAM).unwrap();
    let other = assemble(
        "GENE X PRIORITY 3 COST 1 WHEN ANY ENERGY < 5 OR ACTIVE:0 == 1\n    SENSE ENERGY -> R0\n    CMP R0, 10\n    JLT X\n    EXPRESS X\n    EXCHANGE R0\n    INTEGRATE 0\nX:\n    HALT\nEND\n",
    )
    .unwrap();
    let mut rng = SplitMix64::new(0xDEAD_BEEF);
    let mut current = base;
    for step in 0..200 {
        let kind = MutationKind::ALL[step % MutationKind::ALL.len()];
        current = current.mutate(kind, &mut rng);
        if step % 5 == 0 {
            current = current.mutate_crossover(&other, &mut rng);
        }
        if step % 7 == 0 {
            current = current.mutate_fragment_exchange(&other, &mut rng);
        }
        let bytes = current.encode().unwrap();
        let decoded = Genome::decode(&bytes).unwrap();
        assert_eq!(decoded, current);
        let text = disassemble(&decoded);
        let reassembled = assemble(&text).unwrap();
        assert_eq!(reassembled, decoded);
        assert!(decoded.instruction_count() <= MAX_INSTRUCTIONS);
        assert!(decoded.genes.len() <= MAX_GENES);
    }
}

proptest! {
    #[test]
    fn proptest_random_mutations_stay_valid(seed in any::<u64>(), steps in 1usize..25) {
        let base = assemble(DOC_PROGRAM).unwrap();
        let donor = assemble(
            "GENE D1 PRIORITY 2\n    SENSE NUTRIENTS -> R0\n    ABSORB NUTRIENTS, 3\n    HALT\nEND\nGENE D2\n    EXCHANGE R0\n    HALT\nEND\n",
        )
        .unwrap();
        let mut rng = SplitMix64::new(seed);
        let mut genome = base;
        for _ in 0..steps {
            let choice = rng.next_u64() % 12;
            genome = match choice {
                0..=8 => genome.mutate(MutationKind::ALL[choice as usize], &mut rng),
                9 => genome.mutate_crossover(&donor, &mut rng),
                10 => genome.mutate_fragment_exchange(&donor, &mut rng),
                _ => genome.mutate_random(&mut rng),
            };
            prop_assert!(genome.validate().is_ok());
            prop_assert!(genome.instruction_count() <= MAX_INSTRUCTIONS);
            prop_assert!(genome.genes.len() <= MAX_GENES);
            let bytes = genome.encode().unwrap();
            let decoded = Genome::decode(&bytes).unwrap();
            prop_assert!(decoded == genome);
        }
    }
}
