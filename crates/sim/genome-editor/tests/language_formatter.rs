//! VIT-135 formatter tests: canonical whitespace/casing, comment and blank
//! line preservation, semantic-equivalence guard, idempotency on reference
//! genomes, Format on Save integration and 4096-instruction performance.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use vitagene_genome::assemble_to_bytes;
use vitagene_genome_editor::EditorDocument;
use vitagene_genome_editor::language::Formatter;
use vitagene_genome_editor::syntax::{Lexer, TokenKind};

const MINIMAL_GENOME: &str = "GENE Idle\n    HALT\nEND\n";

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

fn comments(source: &str) -> Vec<String> {
    Lexer::new(source)
        .tokenize()
        .into_iter()
        .filter(|token| token.kind == TokenKind::Comment)
        .map(|token| token.text(source).to_string())
        .collect()
}

fn format_roundtrip(source: &str) -> String {
    let formatter = Formatter::new();
    let original_bytes = assemble_to_bytes(source).expect("input must assemble");
    let formatted = formatter.format(source).expect("format must succeed");
    assert_eq!(
        assemble_to_bytes(&formatted).expect("formatted source must assemble"),
        original_bytes,
        "formatted source must encode to the same canonical bytes"
    );
    assert_eq!(
        comments(&formatted),
        comments(source),
        "comments must be preserved in order"
    );
    assert!(!formatted.contains('\r'), "formatted output must use LF");
    assert!(
        formatted.ends_with('\n'),
        "formatted output must end with a newline"
    );
    let idempotent = formatter
        .format(&formatted)
        .expect("formatting canonical output must succeed");
    assert_eq!(
        idempotent, formatted,
        "formatting must be idempotent on valid assembly"
    );
    formatted
}

#[test]
fn minimal_genome_is_already_canonical() {
    let formatter = Formatter::new();
    assert_eq!(
        formatter.format(MINIMAL_GENOME).expect("minimal genome"),
        MINIMAL_GENOME
    );
    let report = formatter
        .format_with_report(MINIMAL_GENOME)
        .expect("minimal genome report");
    assert!(!report.changed);
    assert_eq!(report.formatted, MINIMAL_GENOME);
    assert_eq!(report.source_span.start, 0);
    assert_eq!(report.source_span.end, MINIMAL_GENOME.len());
}

#[test]
fn reference_genomes_are_safe_and_idempotent() {
    let formatter = Formatter::new();
    for (name, source) in reference_genomes() {
        let original_bytes = assemble_to_bytes(&source).unwrap_or_else(|error| {
            panic!("{name}: reference genome must assemble: {error}");
        });
        let formatted = formatter
            .format(&source)
            .unwrap_or_else(|error| panic!("{name}: format failed: {error}"));
        let formatted_bytes = assemble_to_bytes(&formatted)
            .unwrap_or_else(|error| panic!("{name}: formatted output invalid: {error}"));
        assert_eq!(formatted_bytes, original_bytes, "{name}: genome bytes");
        assert_eq!(
            comments(&formatted),
            comments(&source),
            "{name}: comments preserved"
        );
        assert_eq!(
            formatter.format(&formatted).expect("second format"),
            formatted,
            "{name}: formatter idempotent"
        );

        let report = formatter.format_with_report(&source).expect("report");
        assert_eq!(report.formatted, formatted, "{name}: report text");
        assert_eq!(report.changed, formatted != source, "{name}: changed flag");
        assert_eq!(report.source_span.start, 0);
        assert_eq!(report.source_span.end, source.len());
        assert!(!formatted.contains('\r'), "{name}: LF line endings");
        assert!(formatted.ends_with('\n'), "{name}: final newline");
    }
}

#[test]
fn normalizes_indentation_case_spacing_tabs_and_crlf() {
    let source = concat!(
        "\r\n\r\n; header note\r\n; second\r\n\r\n\r\n",
        "const 0.25\r\nconst 0.5\r\n\r\n",
        "gene Demo priority 3 cost 0.5 when all active:0 >= 0.5 and energy < 10\r\n",
        "  loop:   sense light -> r1 ; inline\r\n",
        "\tadd r2, r1, 2.5\r\n",
        "  load r3, pool[1]\r\n",
        "  store r4, [r5 + 4]   // mem\r\n",
        "  halt\r\n",
        "end\r\n\r\n",
    );
    let formatted = format_roundtrip(source);
    // Comment alignment: `STORE R4, [R5 + 4]` is the widest commented
    // instruction (width 22 incl. indent), so both comments start at column 23.
    let expected = concat!(
        "; header note\n",
        "; second\n",
        "\n",
        "CONST 0.25\n",
        "CONST 0.5\n",
        "\n",
        "GENE Demo PRIORITY 3 COST 0.5 WHEN ALL ACTIVE:0 >= 0.5 AND ENERGY < 10\n",
        "loop:\n",
        "    SENSE LIGHT -> R1  ; inline\n",
        "    ADD R2, R1, 2.5\n",
        "    LOAD R3, POOL[1]\n",
        "    STORE R4, [R5 + 4] // mem\n",
        "    HALT\n",
        "END\n",
    );
    assert_eq!(formatted, expected);
}

#[test]
fn preserves_comment_forms_attachment_and_section_blanks() {
    let source = concat!(
        "; top\n",
        "// slash\n",
        "\n\n\n",
        "GENE Commented ; gene comment\n",
        "\t; inside 1\n",
        "\t// inside 2\n",
        "\tHALT ; tail ; suffix\n",
        "\t\n",
        "END\n\n\n",
    );
    let formatted = format_roundtrip(source);
    let expected = concat!(
        "; top\n",
        "// slash\n",
        "\n",
        "GENE Commented ; gene comment\n",
        "    ; inside 1\n",
        "    // inside 2\n",
        "    HALT ; tail ; suffix\n",
        "\n",
        "END\n",
    );
    assert_eq!(formatted, expected);
    assert_eq!(
        comments(&formatted),
        vec![
            "; top",
            "// slash",
            "; gene comment",
            "; inside 1",
            "// inside 2",
            "; tail ; suffix",
        ]
    );
}

#[test]
fn preserves_noncoding_hex_mutator_and_word_spelling() {
    let source = concat!(
        "; header\n",
        "noncoding deAdBeEf00\n",
        "const 1.5\n",
        "mutator fidelity 0.25 crossover 1 weights 1 1 1 1 1 1 1 1 1\n",
        "gene Raw priority -2\n",
        "  .word 0xDEADBEEF\n",
        "  WORD 42\n",
        "  halt\n",
        "end\n",
    );
    let formatted = format_roundtrip(source);
    let expected = concat!(
        "; header\n",
        "NONCODING deAdBeEf00\n",
        "CONST 1.5\n",
        "MUTATOR FIDELITY 0.25 CROSSOVER 1 WEIGHTS 1 1 1 1 1 1 1 1 1\n",
        "GENE Raw PRIORITY -2\n",
        "    .word 0xDEADBEEF\n",
        "    .word 42\n",
        "    HALT\n",
        "END\n",
    );
    assert_eq!(formatted, expected);
}

#[test]
fn preserves_case_sensitive_gene_label_and_reference_names() {
    let source = concat!(
        "gene light\n",
        "  load r0, #1\n",
        "  halt\n",
        "end\n",
        "gene halt\n",
        "loop:\n",
        "  express light\n",
        "  silence halt\n",
        "  jmp loop\n",
        "  halt\n",
        "end\n",
    );
    let formatted = format_roundtrip(source);
    let expected = concat!(
        "GENE light\n",
        "    LOAD R0, #1\n",
        "    HALT\n",
        "END\n",
        "GENE halt\n",
        "loop:\n",
        "    EXPRESS light\n",
        "    SILENCE halt\n",
        "    JMP loop\n",
        "    HALT\n",
        "END\n",
    );
    assert_eq!(formatted, expected);
}

#[test]
fn splits_label_and_instruction_from_one_line() {
    let source = "GENE Split\n\n\tLoop:  inc r1 ; note\nEND\n";
    let formatted = format_roundtrip(source);
    let expected = "GENE Split\n\nLoop:\n    INC R1 ; note\nEND\n";
    assert_eq!(formatted, expected);
}

#[test]
fn invalid_sources_are_rejected_without_rewriting() {
    let formatter = Formatter::new();
    let invalid_sources = [
        "",
        "   \n\n",
        "; only a comment\n// another\n",
        "GENE MissingEnd\n    HALT\n",
        "GENE Bad\n    NOT_AN_OP\nEND\n",
        "GENE BadLiteral\n    LOAD R0, 1.\nEND\n",
    ];
    for source in invalid_sources {
        let error = formatter
            .format(source)
            .expect_err("invalid source must be rejected");
        assert!(
            error.is_invalid_source(),
            "expected invalid-source error for {source:?}, got: {error}"
        );
        assert!(formatter.format_with_report(source).is_err());

        let mut document = EditorDocument::new(source);
        let revision = document.revision();
        let error = formatter
            .apply_to_document(&mut document)
            .expect_err("invalid document must be rejected");
        assert!(error.is_invalid_source());
        assert_eq!(document.source(), source);
        assert_eq!(document.revision(), revision);
        assert_eq!(document.history().undo_len(), 0);
        assert!(!document.can_undo());
    }
}

#[test]
fn format_on_save_is_one_undo_transaction_and_noop_when_canonical() {
    let formatter = Formatter::new();
    let messy = "gene Idle\n\thalt\nend";
    let canonical = "GENE Idle\n    HALT\nEND\n";
    let mut document = EditorDocument::new(messy);
    let initial_revision = document.revision();

    let report = formatter
        .apply_to_document(&mut document)
        .expect("format on save");
    assert!(report.changed);
    assert_eq!(report.formatted, canonical);
    assert_eq!(document.source(), canonical);
    assert_eq!(document.revision(), initial_revision + 1);
    assert_eq!(document.history().undo_len(), 1);

    assert!(document.undo());
    assert_eq!(document.source(), messy);
    assert!(document.redo());
    assert_eq!(document.source(), canonical);

    let undo_len_after_redo = document.history().undo_len();
    let revision_before_noop = document.revision();
    let report = formatter
        .apply_to_document(&mut document)
        .expect("canonical save");
    assert!(!report.changed);
    assert_eq!(document.source(), canonical);
    assert_eq!(document.revision(), revision_before_noop);
    assert_eq!(document.history().undo_len(), undo_len_after_redo);
}

#[test]
fn formats_4096_instructions_within_budget() {
    let mut source = String::new();
    for gene in 0..64 {
        source.push_str(&format!("gene G{gene}\n"));
        for _ in 0..64 {
            source.push_str("halt\n");
        }
        source.push_str("end\n");
    }
    let original_bytes = assemble_to_bytes(&source).expect("4096-instruction source");
    let formatter = Formatter::new();

    let started = Instant::now();
    let formatted = formatter.format(&source).expect("format 4096 instructions");
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_secs(5),
        "formatting 4096 instructions took {elapsed:?}"
    );
    assert_eq!(
        assemble_to_bytes(&formatted).expect("formatted source"),
        original_bytes
    );
    assert_eq!(
        formatter.format(&formatted).expect("second format"),
        formatted
    );
    assert_eq!(
        formatted.lines().filter(|line| *line == "    HALT").count(),
        4096
    );
}
