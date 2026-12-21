//! Smoke test for the VIT-123 editor-core scaffold.

use vitagene_genome_editor::buffer::{Selection, TextBuffer};
use vitagene_genome_editor::language::{
    CompletionProvider, DiagnosticSeverity, Formatter, validate_assembly,
};
use vitagene_genome_editor::syntax::{Lexer, Parser, SourceSpan};
use vitagene_genome_editor::{EditorDocument, isa_version};

const MINIMAL_GENOME: &str = "GENE Idle\n    HALT\nEND\n";

#[test]
fn scaffold_document_and_language_adapters_smoke() {
    assert_eq!(isa_version(), vitagene_genome::ISA_VERSION);

    let mut document = EditorDocument::new(MINIMAL_GENOME);
    assert_eq!(document.source(), MINIMAL_GENOME);
    assert!(document.selection().is_caret());

    let caret = Selection::caret(4);
    document.set_selection(caret);
    assert_eq!(document.selection(), caret);
    assert_eq!(caret.span(), SourceSpan::empty(4));

    let mut buffer = TextBuffer::new(MINIMAL_GENOME);
    assert_eq!(buffer.byte_len(), MINIMAL_GENOME.len());
    buffer.set_selection(Selection::new(0, 4));
    assert_eq!(buffer.slice(buffer.selection().span()), Some("GENE"));

    let report = validate_assembly(MINIMAL_GENOME);
    assert!(report.is_valid());
    assert!(report.digest.is_some());

    let formatter = Formatter::new();
    assert_eq!(
        formatter
            .format(MINIMAL_GENOME)
            .expect("formatter scaffold is identity"),
        MINIMAL_GENOME
    );
    let cst = Parser::new().parse(MINIMAL_GENOME);
    assert!(!cst.is_empty());
    assert!(cst.is_lossless());
    assert_eq!(cst.lossless_text(), MINIMAL_GENOME);
    let tokens = Lexer::new(MINIMAL_GENOME).tokenize();
    assert!(!tokens.is_empty());
    assert_eq!(
        tokens
            .iter()
            .map(|token| token.text(MINIMAL_GENOME))
            .collect::<String>(),
        MINIMAL_GENOME
    );
    assert!(CompletionProvider::new().complete(&document, 0).is_empty());
    let diagnostic = vitagene_genome_editor::Diagnostic::new(
        DiagnosticSeverity::Warning,
        SourceSpan::new(0, 4),
        "scaffold",
    );
    assert_eq!(diagnostic.severity, DiagnosticSeverity::Warning);
}
