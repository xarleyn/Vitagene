//! VIT-124 language service tests: lossless lexing, CST, spans/UTF-16,
//! diagnostics mapping, source↔word mapping, incremental parsing and scale.

use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use vitagene_genome::assemble;
use vitagene_genome_editor::language::DiagnosticSeverity;
use vitagene_genome_editor::language::diagnostics::{
    DiagnosticCode, DiagnosticSource, all_diagnostics, diagnostic_at, diagnostics_at, position_at,
    syntax_diagnostics, validate_assembly, validate_assembly_report,
};
use vitagene_genome_editor::syntax::{
    CstNodeKind, EditError, IncrementalParser, Lexer, LineIndex, Parser, SourceMap,
    SyntaxErrorCode, TokenKind,
};

const TEST_GENOME: &str = "GENE Idle\n    HALT\nEND\n";

fn reference_genomes() -> Vec<(String, String)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join("assets/genomes")
        .join("reference");
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
        .expect("reference genomes directory")
        .filter_map(|entry| entry.ok().map(|value| value.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "asm"))
        .collect();
    paths.sort();
    assert!(paths.len() >= 15, "expected reference genomes in {dir:?}");
    paths
        .into_iter()
        .map(|path| {
            let text = fs::read_to_string(&path).expect("read reference genome");
            (
                path.file_name().unwrap().to_string_lossy().into_owned(),
                text,
            )
        })
        .collect()
}

#[test]
fn reference_genomes_are_lossless_and_parse_cleanly() {
    for (name, source) in reference_genomes() {
        let lexer = Lexer::new(&source);
        let tokens = lexer.tokenize();
        assert!(!tokens.is_empty(), "{name}: token stream must not be empty");
        let last = tokens.last().unwrap();
        assert_eq!(last.kind, TokenKind::Eof, "{name}: trailing EOF token");
        assert_eq!(last.span.start, source.len());
        assert_eq!(last.span.end, source.len());
        let joined: String = tokens.iter().map(|token| token.text(&source)).collect();
        assert_eq!(joined, source, "{name}: token concatenation is lossless");

        let cst = Parser::new().parse(&source);
        assert!(
            cst.errors().is_empty(),
            "{name}: unexpected parser errors: {:?}",
            cst.errors()
        );
        assert!(cst.is_lossless(), "{name}: CST token cover is lossless");
        assert_eq!(cst.lossless_text(), source, "{name}: CST lossless text");
        assert_eq!(
            cst.tokens(),
            tokens.as_slice(),
            "{name}: CST token stream matches lexer"
        );
        let root = cst.root().expect("root node");
        assert_eq!(root.kind, CstNodeKind::Root);
        assert_eq!(root.span.start, 0);
        assert_eq!(root.span.end, source.len());
        assert!(cst.node_at(0).is_some());
        assert!(
            !cst.nodes_of_kind(CstNodeKind::Gene)
                .collect::<Vec<_>>()
                .is_empty(),
            "{name}: genes parsed"
        );

        let genome = assemble(&source).unwrap_or_else(|error| panic!("{name}: {error}"));
        let map = SourceMap::build(&cst, Some(&genome));
        assert!(map.is_verified(), "{name}: source map must verify");
        let compiled_genes = genome.genes.len();
        assert_eq!(map.genes().len(), compiled_genes);
        let instruction_nodes: Vec<(usize, _)> =
            cst.nodes_of_kind(CstNodeKind::Instruction).collect();
        assert_eq!(map.entries().len(), instruction_nodes.len());
        for (index, entry) in map.entries().iter().enumerate() {
            let genome_gene = &genome.genes[entry.gene_index];
            let range = entry
                .pc_range()
                .unwrap_or_else(|| panic!("{name}: entry {index} has no verified pc range"));
            assert!(range.end <= genome_gene.instructions.len());
            assert!(!entry.source_span.is_empty());
            for pc in range.clone() {
                assert_eq!(
                    map.source_span_for_word(entry.gene_index, pc),
                    Some(entry.source_span)
                );
            }
            let slice = &source[entry.source_span.start..entry.source_span.end];
            assert!(!slice.trim().is_empty());
        }
    }
}

#[test]
fn lexer_classifies_all_token_categories_and_is_lossless() {
    let source = concat!(
        "; semicolon comment\r\n",
        "// slash comment\n",
        "CONST 0.5\n",
        "NONCODING DEADBEEF\r",
        "MUTATOR FIDELITY 0.25 CROSSOVER 1 WEIGHTS 1 1 1 1 1 1 1 1 1\n",
        "GENE Demo PRIORITY 3 COST 0.5 WHEN ALL ACTIVE:2 >= 0.5 AND ENERGY < 10\n",
        "Loop:\n",
        "    SENSE LIGHT -> R1\n",
        "    SCAN NEAREST_DIST -> R2\n",
        "    ADD R3, R1, 2.5\n",
        "    .word 0xDEADBEEF\n",
        "    LOAD R4, POOL[1]\n",
        "    @\n",
        "END\n",
    );
    let tokens = Lexer::new(source).tokenize();
    let joined: String = tokens.iter().map(|token| token.text(source)).collect();
    assert_eq!(joined, source);
    let kinds: std::collections::HashSet<_> = tokens.iter().map(|token| token.kind).collect();
    for expected in [
        TokenKind::Whitespace,
        TokenKind::Newline,
        TokenKind::Comment,
        TokenKind::Keyword,
        TokenKind::Directive,
        TokenKind::Mnemonic,
        TokenKind::Channel,
        TokenKind::ScanChannel,
        TokenKind::Register,
        TokenKind::Label,
        TokenKind::Number,
        TokenKind::Comparator,
        TokenKind::GeneActive,
        TokenKind::Punctuation,
        TokenKind::Unknown,
        TokenKind::Eof,
    ] {
        assert!(kinds.contains(&expected), "missing token kind {expected:?}");
    }
    let comment_texts: Vec<&str> = tokens
        .iter()
        .filter(|token| token.kind == TokenKind::Comment)
        .map(|token| token.text(source))
        .collect();
    assert_eq!(
        comment_texts,
        vec!["; semicolon comment", "// slash comment"]
    );
    let active: Vec<&str> = tokens
        .iter()
        .filter(|token| token.kind == TokenKind::GeneActive)
        .map(|token| token.text(source))
        .collect();
    assert_eq!(active, vec!["ACTIVE:2"]);
    let word: Vec<&str> = tokens
        .iter()
        .filter(|token| token.kind == TokenKind::Directive)
        .map(|token| token.text(source))
        .collect();
    assert_eq!(word, vec![".word"]);

    // Parser recovers without losing text on the invalid `@` line.
    let cst = Parser::new().parse(source);
    assert!(cst.is_lossless());
    assert_eq!(cst.lossless_text(), source);
    assert!(
        cst.errors()
            .iter()
            .any(|error| error.code == SyntaxErrorCode::UnknownMnemonic)
    );
}

#[test]
fn spans_line_columns_utf16_and_crlf_cr_lf() {
    let source = "; \u{1F600} ]\r\nGENE X\nEND\rHALT \u{00E9}\r\n";
    let line_index = LineIndex::new(source);
    assert_eq!(line_index.line_count(), 5);
    // Lines: 1 `; 😀 ]`, 2 `GENE X`, 3 `END`, 4 `HALT é`, 5 empty.
    assert_eq!(line_index.line_text(source, 1), Some("; \u{1F600} ]"));
    assert_eq!(line_index.line_text(source, 2), Some("GENE X"));
    assert_eq!(line_index.line_text(source, 3), Some("END"));
    assert_eq!(line_index.line_text(source, 4), Some("HALT \u{00E9}"));
    assert_eq!(line_index.line_text(source, 5), Some(""));
    assert_eq!(line_index.line_newline_len(1), Some(2));
    assert_eq!(line_index.line_newline_len(2), Some(1));
    assert_eq!(line_index.line_newline_len(3), Some(1));
    assert_eq!(line_index.line_newline_len(4), Some(2));
    assert_eq!(line_index.line_newline_len(5), Some(0));

    let emoji = source.find('\u{1F600}').unwrap();
    let emoji_pos = line_index.position(source, emoji);
    assert_eq!(emoji_pos.line, 1);
    assert_eq!(emoji_pos.column, 3);
    assert_eq!(emoji_pos.utf16_column, 3);
    assert_eq!(emoji_pos.utf16_offset, 2);
    let after_emoji = line_index.position(source, emoji + '\u{1F600}'.len_utf8());
    assert_eq!(after_emoji.column, 4);
    assert_eq!(after_emoji.utf16_column, 5);
    assert_eq!(after_emoji.utf16_offset, 4);
    assert_eq!(
        line_index.byte_offset_from_utf16(source, 4),
        Some(emoji + '\u{1F600}'.len_utf8())
    );
    // Offset inside the surrogate pair has no UTF-8 byte boundary.
    assert_eq!(line_index.byte_offset_from_utf16(source, 3), None);
    assert_eq!(
        line_index.utf16_offset(source, source.len()),
        source.encode_utf16().count()
    );
    assert_eq!(position_at(source, emoji).line, 1);

    let cst = Parser::new().parse(source);
    assert!(cst.is_lossless());
    // CRLF is one Newline token of length 2; lone CR/LF are length 1.
    let newlines: Vec<(usize, usize)> = cst
        .tokens()
        .iter()
        .filter(|token| token.kind == TokenKind::Newline)
        .map(|token| (token.span.start, token.span.end))
        .collect();
    assert_eq!(newlines.len(), 4);
    assert_eq!(newlines[0].1 - newlines[0].0, 2);
    assert_eq!(newlines[1].1 - newlines[1].0, 1);
    assert_eq!(newlines[2].1 - newlines[2].0, 1);
    assert_eq!(newlines[3].1 - newlines[3].0, 2);

    // token_at boundaries: half-open spans pick the token starting at offset.
    let tokens = cst.tokens();
    for pair in tokens.windows(2) {
        let current = &pair[0];
        let next = &pair[1];
        assert_eq!(current.span.end, next.span.start);
        if current.kind != TokenKind::Eof {
            assert_eq!(cst.token_at(current.span.start), Some(current));
            assert_eq!(cst.token_at(next.span.start), Some(next));
        }
    }
    assert_eq!(
        cst.token_at(source.len()).map(|token| token.kind),
        Some(TokenKind::Eof)
    );
    assert!(cst.token_at(source.len() + 1).is_none());
    assert_eq!(
        cst.token_at(0).map(|token| token.kind),
        Some(TokenKind::Comment)
    );
}

#[test]
fn error_recovery_creates_error_nodes_and_continues() {
    let source = concat!(
        "GENE Broken\n",
        "    HALT\n",
        "    ADD R0,\n",
        "    FROBNICATE R1\n",
        "    .word 0x12345678\n",
        "END\n",
        "JUNK OUTSIDE\n",
        "GENE Second\n",
        "    HALT\n",
        "END\n",
        "END\n",
    );
    let cst = Parser::new().parse(source);
    assert!(cst.is_lossless());
    assert_eq!(cst.nodes_of_kind(CstNodeKind::Gene).count(), 2);
    assert!(
        !cst.nodes_of_kind(CstNodeKind::Error)
            .collect::<Vec<_>>()
            .is_empty()
    );
    assert!(
        cst.errors()
            .iter()
            .any(|error| error.code == SyntaxErrorCode::InvalidOperand)
    );
    assert!(
        cst.errors()
            .iter()
            .any(|error| error.code == SyntaxErrorCode::UnknownMnemonic)
    );
    assert!(
        cst.errors()
            .iter()
            .any(|error| error.code == SyntaxErrorCode::UnexpectedToken)
    );
    assert!(
        cst.errors()
            .iter()
            .any(|error| error.code == SyntaxErrorCode::EndWithoutGene)
    );
    // Parser recovered and parsed the Second gene body.
    let genes: Vec<usize> = cst
        .nodes_of_kind(CstNodeKind::Gene)
        .map(|(index, _)| index)
        .collect();
    let second_instructions: Vec<_> = cst
        .children(genes[1])
        .iter()
        .filter_map(|&child| cst.node(child).map(|node| (child, node)))
        .filter(|(_, node)| node.kind == CstNodeKind::Instruction)
        .collect();
    assert_eq!(second_instructions.len(), 1);
    assert_eq!(
        &source[second_instructions[0].1.span.start..second_instructions[0].1.span.end],
        "HALT"
    );
    assert_eq!(
        cst.instruction_info(second_instructions[0].0)
            .and_then(|info| info.opcode),
        Some(vitagene_genome::Opcode::Halt)
    );

    // Nested GENE closes the previous gene and starts a new one.
    let nested = Parser::new().parse("GENE A\nHALT\nGENE B\nHALT\nEND\n");
    assert_eq!(nested.nodes_of_kind(CstNodeKind::Gene).count(), 2);
    assert!(
        nested
            .errors()
            .iter()
            .any(|error| error.code == SyntaxErrorCode::NestedGene)
    );

    // Missing END at EOF is reported with an empty error node at EOF.
    let unterminated = Parser::new().parse("GENE Only\nHALT\n");
    assert!(
        unterminated
            .errors()
            .iter()
            .any(|error| error.code == SyntaxErrorCode::MissingEnd)
    );
    let error_node = unterminated
        .nodes_of_kind(CstNodeKind::Error)
        .next()
        .expect("missing END error node");
    assert!(error_node.1.span.is_empty());
    assert_eq!(error_node.1.span.start, "GENE Only\nHALT\n".len());

    // Directive inside a gene is recovered as an error node.
    let directive = Parser::new().parse("GENE A\nCONST 1\nHALT\nEND\n");
    assert!(
        directive
            .errors()
            .iter()
            .any(|error| error.code == SyntaxErrorCode::DirectiveInsideGene)
    );
    assert_eq!(directive.nodes_of_kind(CstNodeKind::Gene).count(), 1);
}

#[test]
fn diagnostics_map_asm_errors_to_exact_spans() {
    let valid = validate_assembly(TEST_GENOME);
    assert!(valid.is_valid());
    assert!(valid.digest.is_some());
    assert_eq!(valid.report, validate_assembly_report(TEST_GENOME));
    assert!(valid.diagnostics.is_empty());

    let bad_register = "GENE Bad\n    LOAD R99, #1\nEND\n";
    let tokens = Lexer::new(bad_register).tokenize();
    let expected_span = tokens
        .iter()
        .find(|token| token.text(bad_register) == "R99")
        .unwrap()
        .span;
    let validation = validate_assembly(bad_register);
    assert!(!validation.is_valid());
    assert!(validation.digest.is_none());
    assert_eq!(validation.diagnostics.len(), 1);
    let diagnostic = &validation.diagnostics[0];
    assert_eq!(diagnostic.severity, DiagnosticSeverity::Error);
    assert_eq!(diagnostic.source, DiagnosticSource::Assembler);
    assert_eq!(
        diagnostic.code,
        Some(DiagnosticCode::AssemblyInvalidRegister)
    );
    assert_eq!(diagnostic.span, expected_span);
    assert_eq!(diagnostic.code_str(), Some("asm.invalid-register"));
    assert!(diagnostic.message.contains("invalid register"));
    assert_eq!(
        diagnostic_at(&validation.diagnostics, expected_span.start),
        Some(diagnostic)
    );
    assert_eq!(
        diagnostics_at(&validation.diagnostics, expected_span.start).count(),
        1
    );
    assert!(diagnostic_at(&validation.diagnostics, 0).is_none());

    let unknown_mnemonic = "GENE Bad\n    FROBNICATE R1\nEND\n";
    let validation = validate_assembly(unknown_mnemonic);
    let diagnostic = &validation.diagnostics[0];
    assert_eq!(
        diagnostic.code,
        Some(DiagnosticCode::AssemblyUnknownMnemonic)
    );
    assert_eq!(
        &unknown_mnemonic[diagnostic.span.start..diagnostic.span.end],
        "FROBNICATE"
    );

    let undefined_label = "GENE Bad\n    JMP Nowhere\nEND\n";
    let validation = validate_assembly(undefined_label);
    let diagnostic = &validation.diagnostics[0];
    assert_eq!(
        diagnostic.code,
        Some(DiagnosticCode::AssemblyUndefinedLabel)
    );
    assert_eq!(
        &undefined_label[diagnostic.span.start..diagnostic.span.end],
        "Nowhere"
    );

    let bad_literal = "CONST nope\nGENE A\nHALT\nEND\n";
    let validation = validate_assembly(bad_literal);
    let diagnostic = &validation.diagnostics[0];
    assert_eq!(
        diagnostic.code,
        Some(DiagnosticCode::AssemblyInvalidLiteral)
    );
    assert_eq!(
        &bad_literal[diagnostic.span.start..diagnostic.span.end],
        "nope"
    );
}

#[test]
fn diagnostics_map_validation_warnings_without_mixing_severity() {
    // Unknown opcode words are accepted structurally and reported as runtime
    // warnings by vitagene-genome-lab.
    let unknown_opcode = "GENE Risk\n    .word 0xFC000000\nEND\n";
    let report = validate_assembly_report(unknown_opcode);
    assert!(report.is_valid());
    assert!(report.has_warnings());
    let validation = validate_assembly(unknown_opcode);
    assert!(validation.is_valid());
    assert!(validation.diagnostics.iter().all(|diagnostic| {
        diagnostic.severity == DiagnosticSeverity::Warning
            && diagnostic.source == DiagnosticSource::Validation
    }));
    let warning = validation
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == Some(DiagnosticCode::ValidationOpcodes))
        .expect("unknown opcode warning mapped");
    assert_eq!(warning.severity, DiagnosticSeverity::Warning);
    let slice = &unknown_opcode[warning.span.start..warning.span.end];
    assert!(
        slice.starts_with(".word"),
        "warning span is the .word instruction: {slice:?}"
    );

    // Promoter ACTIVE reference mapping uses the parse-tree condition span.
    let active = "GENE A WHEN ACTIVE:5 >= 0\n    HALT\nEND\n";
    let validation = validate_assembly(active);
    assert!(validation.is_valid());
    let promoter_warning = validation
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == Some(DiagnosticCode::ValidationPromoter))
        .expect("promoter target warning mapped");
    assert_eq!(promoter_warning.severity, DiagnosticSeverity::Warning);
    assert_eq!(
        &active[promoter_warning.span.start..promoter_warning.span.end],
        "ACTIVE:5"
    );

    // Parser recovery diagnostics are separate syntax errors.
    let broken = "GENE A\n    NOPE\nEND\n";
    let cst = Parser::new().parse(broken);
    let syntax = syntax_diagnostics(&cst);
    assert!(!syntax.is_empty());
    assert!(syntax.iter().all(|diagnostic| {
        diagnostic.severity == DiagnosticSeverity::Error
            && diagnostic.source == DiagnosticSource::Syntax
            && matches!(diagnostic.code, Some(DiagnosticCode::Syntax(_)))
    }));
    let combined = all_diagnostics(broken);
    assert!(combined.len() > 1);
    assert!(
        combined
            .iter()
            .any(|diagnostic| diagnostic.source == DiagnosticSource::Syntax)
    );
    assert!(
        combined
            .iter()
            .any(|diagnostic| diagnostic.source == DiagnosticSource::Assembler)
    );
    // No runtime warnings are invented for an invalid draft.
    assert!(
        combined
            .iter()
            .all(|diagnostic| diagnostic.severity == DiagnosticSeverity::Error)
    );
}

#[test]
fn source_map_handles_pseudo_instruction_expansion_and_words() {
    let source =
        "GENE Calc\n    ADD R3, 1, 2\n    LOAD R4, 0.5\n    .word 0x00000010\n    HALT\nEND\n";
    let cst = Parser::new().parse(source);
    let genome = assemble(source).expect("valid genome");
    assert_eq!(genome.genes[0].instructions.len(), 6);
    let map = SourceMap::build(&cst, Some(&genome));
    assert!(map.is_verified());
    let entries = map.entries();
    assert_eq!(entries.len(), 4);
    assert_eq!(
        (entries[0].pc, entries[0].expected_word_count),
        (Some(0), 3)
    );
    assert_eq!(
        (entries[1].pc, entries[1].expected_word_count),
        (Some(3), 1)
    );
    assert!(entries[2].is_word);
    assert_eq!(entries[2].opcode, None);
    assert_eq!(
        (entries[2].pc, entries[2].expected_word_count),
        (Some(4), 1)
    );
    assert_eq!(
        (entries[3].pc, entries[3].expected_word_count),
        (Some(5), 1)
    );
    assert_eq!(entries[3].opcode, Some(vitagene_genome::Opcode::Halt));

    let add_span = entries[0].source_span;
    for pc in 0..3 {
        assert_eq!(map.source_span_for_word(0, pc), Some(add_span));
    }
    assert_eq!(map.source_span_for_word(0, 5), Some(entries[3].source_span));
    let add_start = source.find("ADD").unwrap();
    assert_eq!(
        map.entry_at_offset(add_start).map(|entry| entry.pc),
        Some(Some(0))
    );
    assert_eq!(map.word_for_offset(add_start), Some((0, 0)));
    assert_eq!(genome.genes[0].instructions[4].word(), 0x10);

    // Without a compiled genome mapping remains source-only and unverified.
    let unverified = SourceMap::build(&cst, None);
    assert!(!unverified.is_verified());
    assert_eq!(unverified.entries().len(), 4);
    assert_eq!(unverified.source_span_for_word(0, 0), None);
}

#[test]
fn incremental_parser_matches_full_parse_after_edits() {
    let initial = "GENE Init PRIORITY 20\n    LOAD R0, #1\n    HALT\nEND\n";
    let mut incremental = IncrementalParser::new(initial);
    assert_eq!(incremental.revision(), 0);
    assert_eq!(incremental.cst(), &Parser::new().parse(initial));
    assert_eq!(incremental.line_index(), &LineIndex::new(initial));

    let check = |incremental: &IncrementalParser| {
        let full = Parser::new().parse(incremental.source());
        assert_eq!(incremental.cst(), &full);
        assert_eq!(
            incremental.line_index(),
            &LineIndex::new(incremental.source())
        );
        assert_eq!(incremental.cst().revision(), incremental.revision());
        assert!(incremental.cst().is_lossless());
    };

    // 1. Insert a UTF-8 comment line after the gene header.
    let header_end = initial.find('\n').unwrap() + 1;
    let revision = incremental
        .apply_insert(header_end, "; комментарий 🙂\n")
        .unwrap();
    assert_eq!(revision, 1);
    check(&incremental);

    // 2. Replace the immediate literal.
    let source = incremental.source().to_string();
    let literal = source.find("#1").unwrap();
    incremental.apply_edit(literal, literal + 2, "#2").unwrap();
    check(&incremental);

    // 3. Insert a pseudo-instruction line before HALT.
    let halt = incremental.source().find("HALT").unwrap();
    incremental
        .apply_insert(halt, "    ADD R1, 2.5, 3\n")
        .unwrap();
    check(&incremental);

    // 4. Delete the added line (range ends at the line start).
    let source = incremental.source().to_string();
    let added_start = source.find("    ADD").unwrap();
    let added_end = source[added_start..].find('\n').unwrap() + added_start + 1;
    incremental.apply_delete(added_start, added_end).unwrap();
    check(&incremental);

    // 5. Append a second gene across an insertion containing CRLF lines.
    let end = incremental.source().len();
    incremental
        .apply_edit(
            end,
            end,
            "\r\nGENE Second WHEN ACTIVE:0 >= 0\r\n    SENSE LIGHT -> R1\r\n    HALT\r\nEND\r\n",
        )
        .unwrap();
    check(&incremental);
    assert_eq!(
        incremental.cst().nodes_of_kind(CstNodeKind::Gene).count(),
        2
    );

    // 6. Replace a newline with a space to merge two code lines into an invalid one.
    let source = incremental.source().to_string();
    let newline = source.find("\n    HALT").unwrap();
    incremental.apply_edit(newline, newline + 1, " ").unwrap();
    check(&incremental);
    // Merged header line is now invalid; parser recovery still keeps both genes.
    assert!(!incremental.cst().errors().is_empty());

    // 7. Replace the whole range with a clean repaired genome.
    let source = incremental.source().to_string();
    incremental
        .apply_edit(0, source.len(), "GENE Init\n    HALT\nEND\n")
        .unwrap();
    check(&incremental);
    assert!(incremental.cst().errors().is_empty());
    assert_eq!(
        incremental.cst().nodes_of_kind(CstNodeKind::Gene).count(),
        1
    );

    // Invalid edits are rejected without mutating state.
    let before_source = incremental.source().to_string();
    let before_revision = incremental.revision();
    let before_cst = incremental.cst().clone();
    assert!(matches!(
        incremental.apply_edit(0, before_source.len() + 1, "x"),
        Err(EditError::OutOfBounds { .. })
    ));
    assert_eq!(incremental.source(), before_source);
    assert_eq!(incremental.revision(), before_revision);
    assert_eq!(incremental.cst(), &before_cst);

    // Non-char-boundary edits on UTF-8 text are rejected.
    let utf8 = "GENE A\n; 😀\nHALT\nEND\n";
    let mut incremental_utf8 = IncrementalParser::new(utf8);
    let emoji = utf8.find('\u{1F600}').unwrap();
    assert!(matches!(
        incremental_utf8.apply_edit(emoji + 1, emoji + 1, "x"),
        Err(EditError::NotCharBoundary { .. })
    ));
}

#[test]
fn parses_4096_instructions_linearly_and_completely() {
    fn build_source(gene_count: usize, instructions_per_gene: usize) -> String {
        let mut source = String::new();
        for gene in 0..gene_count {
            source.push_str(&format!("GENE G{gene} PRIORITY {}\n", gene % 20));
            for _ in 0..instructions_per_gene {
                source.push_str("    HALT\n");
            }
            source.push_str("END\n");
        }
        source
    }

    let small = build_source(16, 64); // 1024 instructions
    let large = build_source(64, 64); // 4096 instructions
    let large_tokens = Lexer::new(&large).tokenize();
    assert_eq!(large_tokens.last().unwrap().kind, TokenKind::Eof);
    let joined: String = large_tokens
        .iter()
        .map(|token| token.text(&large))
        .collect();
    assert_eq!(joined, large);

    let parser = Parser::new();
    let small_start = Instant::now();
    let small_cst = parser.parse(&small);
    let small_elapsed = small_start.elapsed();
    assert!(small_cst.errors().is_empty());
    assert_eq!(
        small_cst.nodes_of_kind(CstNodeKind::Instruction).count(),
        1024
    );

    let large_start = Instant::now();
    let large_cst = parser.parse(&large);
    let large_elapsed = large_start.elapsed();
    assert!(large_cst.errors().is_empty());
    assert!(large_cst.is_lossless());
    assert_eq!(
        large_cst.nodes_of_kind(CstNodeKind::Instruction).count(),
        4096
    );
    assert_eq!(large_cst.nodes_of_kind(CstNodeKind::Gene).count(), 64);

    // Generous bound: debug builds are slower, but parsing must stay far from
    // quadratic behavior on the reference instruction limit.
    assert!(
        large_elapsed.as_secs_f64() < 5.0,
        "4096-instruction parse took {large_elapsed:?} (1024 took {small_elapsed:?})"
    );
    let per_instruction_ns = large_elapsed.as_nanos() / 4096;
    assert!(
        per_instruction_ns < 2_000_000,
        "per-instruction parse budget exceeded: {per_instruction_ns} ns"
    );
}
