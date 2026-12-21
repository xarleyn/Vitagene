//! VIT-129 tests: debounced live diagnostics, structural/runtime separation,
//! guarded quick fixes, atomic apply/undo/rollback, determinism and 4096-scale.

use std::time::{Duration, Instant};

use vitagene_genome::assemble_to_bytes;
use vitagene_genome_editor::language::diagnostics::all_diagnostics;
use vitagene_genome_editor::language::quick_fixes::{
    DiagnosticCategory, DiagnosticsEngine, LiveDiagnostics, QuickFix, QuickFixError, QuickFixKind,
    QuickFixSafety, QuickFixTarget, TextEdit, apply_quick_fix, diagnostic_category, quick_fixes,
    quick_fixes_at, quick_fixes_for_diagnostic, quick_fixes_for_document, quick_fixes_for_source,
};
use vitagene_genome_editor::{Diagnostic, DiagnosticSeverity, EditorDocument, SourceSpan};

const VALID: &str = "GENE Idle\n    HALT\nEND\n";
const TYPO: &str = "GENE Idle\n    HAALT\nEND\n";

#[test]
fn debounce_is_deterministic_and_bound_to_revision() {
    let mut engine = DiagnosticsEngine::with_debounce(Duration::from_millis(100));
    assert_eq!(engine.debounce(), Duration::from_millis(100));
    assert!(engine.observe(VALID, 1));
    assert!(engine.is_pending());
    assert!(engine.snapshot().pending);
    assert!(engine.snapshot().is_stale);
    assert!(engine.snapshot().is_dirty);

    assert!(!engine.tick(Duration::from_millis(40)));
    assert!(engine.snapshot().pending);
    assert!(engine.tick(Duration::from_millis(60)));
    assert!(!engine.is_pending());
    assert_eq!(engine.snapshot().revision, 1);
    assert!(!engine.snapshot().is_stale);
    assert!(!engine.snapshot().is_dirty);
    assert!(!engine.snapshot().pending);
    assert_eq!(engine.snapshot().structural_count(), 0);
    assert_eq!(engine.snapshot().runtime_warning_count(), 0);

    // Repeated observation of the same state is a no-op.
    assert!(!engine.observe(VALID, 1));
    assert!(!engine.is_pending());

    // New edits restart the debounce from the latest observation.
    assert!(engine.observe(TYPO, 2));
    assert!(!engine.advance_to(Duration::from_millis(130)));
    assert!(engine.observe(TYPO, 3));
    assert!(!engine.advance_to(Duration::from_millis(180)));
    assert!(engine.advance_to(Duration::from_millis(230)));
    assert_eq!(engine.snapshot().revision, 3);
    assert!(engine.snapshot().has_errors());

    // Cancel leaves the last validated snapshot marked stale.
    assert!(engine.observe(VALID, 4));
    assert!(engine.cancel());
    assert!(!engine.is_pending());
    assert!(engine.snapshot().is_stale);
    assert_eq!(engine.snapshot().revision, 3);
    assert!(engine.snapshot().has_errors());

    // Flush validates immediately and clears pending/stale flags.
    let snapshot = engine.flush().clone();
    assert_eq!(snapshot.revision, 4);
    assert!(!snapshot.is_stale);
    assert!(!snapshot.pending);
    assert!(snapshot.is_valid());
}

#[test]
fn live_diagnostics_alias_and_document_observation_work() {
    let mut engine = LiveDiagnostics::new();
    let document = EditorDocument::new(TYPO);
    assert!(engine.observe_document(&document));
    let snapshot = engine.flush().clone();
    assert_eq!(snapshot.revision, document.revision());
    assert!(snapshot.structural_count() > 0);
    assert_eq!(snapshot.runtime_warning_count(), 0);

    let fixed = EditorDocument::new(VALID);
    let snapshot = engine.validate_document(&fixed);
    assert_eq!(snapshot.revision, fixed.revision());
    assert_eq!(snapshot.structural_count(), 0);
    assert!(snapshot.is_valid());
    assert!(engine.structural_errors().is_empty());
    assert!(engine.runtime_warnings().is_empty());
}

#[test]
fn structural_errors_and_runtime_warnings_are_never_mixed() {
    // EXPRESS with an out-of-range gene index is structurally valid but has a
    // deterministic runtime-risk warning from ValidationReport.
    let warning_source = "GENE Idle\n    EXPRESS 5\n    HALT\nEND\n";
    assert!(assemble_to_bytes(warning_source).is_ok());
    let mut engine = DiagnosticsEngine::new();
    let snapshot = engine.validate_now(warning_source, 1).clone();
    assert!(snapshot.is_valid());
    assert_eq!(snapshot.structural_count(), 0);
    assert_eq!(snapshot.runtime_warning_count(), 1);
    assert!(snapshot.has_runtime_warnings());
    let warning = &snapshot.runtime_warnings[0];
    assert_eq!(warning.severity, DiagnosticSeverity::Warning);
    assert_eq!(diagnostic_category(warning), DiagnosticCategory::Runtime);
    assert_eq!(warning.code_str(), Some("validation.operands"));

    let invalid = engine.validate_now(TYPO, 2).clone();
    assert!(invalid.has_errors());
    assert!(invalid.structural_count() > 0);
    assert_eq!(invalid.runtime_warning_count(), 0);
    assert!(
        invalid
            .structural_errors
            .iter()
            .all(|diagnostic| diagnostic_category(diagnostic) == DiagnosticCategory::Structural)
    );
    assert!(invalid.runtime_warnings.is_empty());

    // Runtime warnings do not produce quick fixes.
    let runtime_fixes = quick_fixes_for_diagnostic(warning_source, warning);
    assert!(runtime_fixes.is_empty());
    assert!(quick_fixes_for_source(warning_source).is_empty());
}

#[test]
fn mnemonic_typo_fix_is_unique_guarded_and_applicable() {
    let document_original = TYPO;
    let original_error_count = all_diagnostics(TYPO)
        .iter()
        .filter(|diagnostic| diagnostic.severity == DiagnosticSeverity::Error)
        .count();
    assert!(original_error_count > 0);
    assert!(assemble_to_bytes(TYPO).is_err());

    let mut document = EditorDocument::new(TYPO);
    let fixes = quick_fixes_for_document(&document);
    let typo_fix = fixes
        .iter()
        .find(|fix| fix.kind == QuickFixKind::MnemonicTypo)
        .expect("HAALT should have a unique typo fix");
    assert_eq!(typo_fix.title, "Change mnemonic `HAALT` to `HALT`");
    assert_eq!(typo_fix.safety, QuickFixSafety::Safe);
    assert_eq!(typo_fix.edits.len(), 1);
    assert_eq!(typo_fix.edits[0].replacement, "HALT");
    let sliced = &TYPO[typo_fix.edits[0].range.start..typo_fix.edits[0].range.end];
    assert_eq!(sliced, "HAALT");
    assert!(document_original.contains(sliced));

    let changed = apply_quick_fix(&mut document, typo_fix).expect("apply typo fix");
    assert!(changed);
    assert!(assemble_to_bytes(document.source()).is_ok());
    assert!(
        all_diagnostics(document.source())
            .iter()
            .all(|diagnostic| diagnostic.severity != DiagnosticSeverity::Error)
    );
    assert_eq!(document.source(), "GENE Idle\n    HALT\nEND\n");

    // One undo transaction restores the original source.
    assert!(document.can_undo());
    assert!(document.undo());
    assert_eq!(document.source(), TYPO);
    assert!(assemble_to_bytes(document.source()).is_err());
    assert!(document.redo());
    assert_eq!(document.source(), "GENE Idle\n    HALT\nEND\n");
}

#[test]
fn mnemonic_typo_rejects_ambiguity_and_far_candidates() {
    let ambiguous = "GENE Idle\n    AD\nEND\n";
    let fixes = quick_fixes_for_source(ambiguous);
    assert!(
        fixes
            .iter()
            .all(|fix| fix.kind != QuickFixKind::MnemonicTypo),
        "AD is one edit away from both ADD and AND: {fixes:?}"
    );

    let far = "GENE Idle\n    ZZZZZ\nEND\n";
    let fixes = quick_fixes_for_source(far);
    assert!(
        fixes
            .iter()
            .all(|fix| fix.kind != QuickFixKind::MnemonicTypo),
        "ZZZZZ is too far from every mnemonic: {fixes:?}"
    );
}

#[test]
fn case_fixes_preserve_assembly_bytes_and_guard_invalid_sources() {
    let source = "gene Demo\n    add r0, r1, r2\nend\n";
    let original_bytes = assemble_to_bytes(source).expect("lowercase assembly is valid");
    let fixes = quick_fixes_for_source(source);
    assert!(
        fixes
            .iter()
            .all(|fix| fix.kind != QuickFixKind::MnemonicTypo)
    );
    for expected in [
        QuickFixKind::KeywordCase,
        QuickFixKind::MnemonicCase,
        QuickFixKind::RegisterCase,
    ] {
        assert!(
            fixes.iter().any(|fix| fix.kind == expected),
            "missing {expected:?} in {fixes:?}"
        );
    }
    for fix in &fixes {
        let mut document = EditorDocument::new(source);
        apply_quick_fix(&mut document, fix).expect("apply case fix");
        assert_eq!(
            assemble_to_bytes(document.source()).expect("candidate assembles"),
            original_bytes,
            "cosmetic fix must preserve assembly bytes: {}",
            fix.title
        );
        assert!(document.undo());
        assert_eq!(document.source(), source);
    }

    // Guard rejects a cosmetic fix on invalid source when it does not reduce
    // structural errors.
    let invalid_with_lowercase = "GENE Idle\n    ZZZZZ\n    halt\nEND\n";
    let fixes = quick_fixes_for_source(invalid_with_lowercase);
    assert!(
        fixes
            .iter()
            .all(|fix| fix.kind != QuickFixKind::MnemonicCase),
        "case fix does not reduce errors and must be rejected: {fixes:?}"
    );

    // `.WORD` normalizes to canonical `.word` without changing bytes.
    let dot_source = "GENE Idle\n    .WORD 0x1234\nEND\n";
    let fixes = quick_fixes_for_source(dot_source);
    let dot_fix = fixes
        .iter()
        .find(|fix| fix.kind == QuickFixKind::DirectiveCase)
        .expect("directive case fix");
    assert_eq!(dot_fix.edits[0].replacement, ".word");
    let mut doc = EditorDocument::new(dot_source);
    apply_quick_fix(&mut doc, dot_fix).expect("apply directive fix");
    assert!(doc.source().contains(".word"));
    assert_eq!(
        assemble_to_bytes(doc.source()).unwrap(),
        assemble_to_bytes(dot_source).unwrap()
    );
}

#[test]
fn comma_fixes_are_cst_based_and_byte_preserving() {
    let missing = "GENE Demo\n    ADD R0 R1 R2\nEND\n";
    let original_bytes = assemble_to_bytes(missing).expect("assembler ignores commas");
    let fixes = quick_fixes_for_source(missing);
    let comma_fix = fixes
        .iter()
        .find(|fix| fix.kind == QuickFixKind::MissingComma)
        .expect("missing comma fix");
    assert_eq!(comma_fix.edits.len(), 2);
    let mut doc = EditorDocument::new(missing);
    apply_quick_fix(&mut doc, comma_fix).expect("apply missing comma fix");
    assert_eq!(doc.source(), "GENE Demo\n    ADD R0, R1, R2\nEND\n");
    assert_eq!(assemble_to_bytes(doc.source()).unwrap(), original_bytes);
    assert!(doc.undo());
    assert_eq!(doc.source(), missing);

    let extra = "GENE Demo\n    ADD R0,, R1, R2\nEND\n";
    let extra_bytes = assemble_to_bytes(extra).expect("extra comma ignored by assembler");
    let fixes = quick_fixes_for_source(extra);
    let extra_fix = fixes
        .iter()
        .find(|fix| fix.kind == QuickFixKind::ExtraComma)
        .expect("extra comma fix");
    assert_eq!(extra_fix.edits.len(), 1);
    let mut doc = EditorDocument::new(extra);
    apply_quick_fix(&mut doc, extra_fix).expect("apply extra comma fix");
    assert_eq!(doc.source(), "GENE Demo\n    ADD R0, R1, R2\nEND\n");
    assert_eq!(assemble_to_bytes(doc.source()).unwrap(), extra_bytes);
}

#[test]
fn missing_end_extra_end_and_unknown_directive_are_guarded() {
    let missing_end = "GENE Idle\n    HALT\n";
    assert!(assemble_to_bytes(missing_end).is_err());
    let fixes = quick_fixes_for_source(missing_end);
    let fix = fixes
        .iter()
        .find(|fix| fix.kind == QuickFixKind::InsertMissingEnd)
        .expect("missing END fix");
    let mut doc = EditorDocument::new(missing_end);
    apply_quick_fix(&mut doc, fix).expect("insert missing END");
    assert_eq!(doc.source(), "GENE Idle\n    HALT\nEND\n");
    assert!(assemble_to_bytes(doc.source()).is_ok());
    assert!(doc.undo());
    assert_eq!(doc.source(), missing_end);

    let extra_end = "GENE Idle\n    HALT\nEND\nEND\n";
    assert!(assemble_to_bytes(extra_end).is_err());
    let fixes = quick_fixes_for_source(extra_end);
    let fix = fixes
        .iter()
        .find(|fix| fix.kind == QuickFixKind::RemoveExtraEnd)
        .expect("extra END fix");
    let mut doc = EditorDocument::new(extra_end);
    apply_quick_fix(&mut doc, fix).expect("remove extra END");
    assert_eq!(doc.source(), "GENE Idle\n    HALT\nEND\n");
    assert!(assemble_to_bytes(doc.source()).is_ok());

    let unknown_directive = "GENE Idle\n    .foo\n    HALT\nEND\n";
    let fixes = quick_fixes_for_source(unknown_directive);
    let fix = fixes
        .iter()
        .find(|fix| fix.kind == QuickFixKind::RemoveUnknownDirective)
        .expect("unknown directive removal");
    assert_eq!(fix.safety, QuickFixSafety::RequiresReview);
    let mut doc = EditorDocument::new(unknown_directive);
    apply_quick_fix(&mut doc, fix).expect("remove unknown directive");
    assert_eq!(doc.source(), "GENE Idle\n    HALT\nEND\n");
    assert!(assemble_to_bytes(doc.source()).is_ok());
}

#[test]
fn active_gene_reference_rewrites_by_unique_gene_name_or_index_case() {
    let by_name = "GENE Init\n    HALT\nEND\nGENE Main WHEN ACTIVE:Init >= 1\n    HALT\nEND\n";
    assert!(assemble_to_bytes(by_name).is_err());
    let fixes = quick_fixes_for_source(by_name);
    let active_fix = fixes
        .iter()
        .find(|fix| fix.kind == QuickFixKind::ActiveGeneReference)
        .expect("ACTIVE gene-name fix");
    assert_eq!(active_fix.edits[0].replacement, "ACTIVE:0");
    let mut doc = EditorDocument::new(by_name);
    apply_quick_fix(&mut doc, active_fix).expect("apply ACTIVE fix");
    assert!(doc.source().contains("WHEN ACTIVE:0 >= 1"));
    assert!(assemble_to_bytes(doc.source()).is_ok());

    let active_case = "GENE Init\n    HALT\nEND\nGENE Main WHEN active:0 >= 1\n    HALT\nEND\n";
    let fixes = quick_fixes_for_source(active_case);
    let case_fix = fixes
        .iter()
        .find(|fix| fix.edits.iter().any(|edit| edit.replacement == "ACTIVE:0"))
        .expect("ACTIVE case fix");
    let mut doc = EditorDocument::new(active_case);
    apply_quick_fix(&mut doc, case_fix).expect("apply ACTIVE case fix");
    assert!(doc.source().contains("WHEN ACTIVE:0 >= 1"));
    assert_eq!(
        assemble_to_bytes(doc.source()).unwrap(),
        assemble_to_bytes(active_case).unwrap()
    );
}

#[test]
fn provider_filters_by_diagnostic_range_offset_and_document() {
    let document = EditorDocument::new(TYPO);
    let fixes = quick_fixes_for_document(&document);
    let typo_fix = fixes
        .iter()
        .find(|fix| fix.kind == QuickFixKind::MnemonicTypo)
        .expect("typo fix");
    let offset = typo_fix.edits[0].range.start + 1;
    let at_offset = quick_fixes_at(TYPO, offset);
    assert!(
        at_offset
            .iter()
            .any(|fix| fix.kind == QuickFixKind::MnemonicTypo)
    );
    let range = SourceSpan::new(typo_fix.target_span.start, typo_fix.target_span.end);
    let in_range = vitagene_genome_editor::language::quick_fixes::quick_fixes_in_range(TYPO, range);
    assert!(
        in_range
            .iter()
            .any(|fix| fix.kind == QuickFixKind::MnemonicTypo)
    );

    let diagnostics = all_diagnostics(TYPO);
    let unknown = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.severity == DiagnosticSeverity::Error)
        .expect("structural diagnostic");
    let by_diagnostic = quick_fixes_for_diagnostic(TYPO, unknown);
    assert!(
        by_diagnostic
            .iter()
            .any(|fix| fix.kind == QuickFixKind::MnemonicTypo)
    );
    let by_target = quick_fixes(&document, QuickFixTarget::Offset(offset));
    assert!(
        by_target
            .iter()
            .any(|fix| fix.kind == QuickFixKind::MnemonicTypo)
    );

    // Determinism: repeated calls produce identical sorted fixes.
    assert_eq!(quick_fixes_for_source(TYPO), fixes);
}

#[test]
fn apply_is_atomic_and_rejects_invalid_or_overlapping_edits() {
    let original = EditorDocument::new(TYPO);
    let mut document = original.clone();
    let bad = QuickFix {
        title: "out of bounds".to_string(),
        kind: QuickFixKind::MnemonicTypo,
        safety: QuickFixSafety::Safe,
        confidence: vitagene_genome_editor::QuickFixConfidence::High,
        target_codes: Vec::new(),
        target_span: SourceSpan::empty(0),
        edits: vec![TextEdit::new(SourceSpan::new(0, TYPO.len() + 5), "oops")],
    };
    assert!(matches!(
        apply_quick_fix(&mut document, &bad),
        Err(QuickFixError::OutOfBounds { .. })
    ));
    assert_eq!(document, original);
    assert!(!document.can_undo());

    let overlapping = QuickFix {
        title: "overlap".to_string(),
        kind: QuickFixKind::MissingComma,
        safety: QuickFixSafety::Safe,
        confidence: vitagene_genome_editor::QuickFixConfidence::High,
        target_codes: Vec::new(),
        target_span: SourceSpan::new(0, 10),
        edits: vec![
            TextEdit::new(SourceSpan::new(0, 5), "x"),
            TextEdit::new(SourceSpan::new(4, 8), "y"),
        ],
    };
    assert!(matches!(
        apply_quick_fix(&mut document, &overlapping),
        Err(QuickFixError::OverlappingEdits { .. })
    ));
    assert_eq!(document, original);

    let empty = QuickFix {
        title: "empty".to_string(),
        kind: QuickFixKind::MissingComma,
        safety: QuickFixSafety::Safe,
        confidence: vitagene_genome_editor::QuickFixConfidence::High,
        target_codes: Vec::new(),
        target_span: SourceSpan::empty(0),
        edits: Vec::new(),
    };
    assert!(matches!(
        apply_quick_fix(&mut document, &empty),
        Err(QuickFixError::EmptyFix)
    ));
    assert_eq!(document, original);

    let no_change = QuickFix {
        title: "no change".to_string(),
        kind: QuickFixKind::MissingComma,
        safety: QuickFixSafety::Safe,
        confidence: vitagene_genome_editor::QuickFixConfidence::High,
        target_codes: Vec::new(),
        target_span: SourceSpan::empty(0),
        edits: vec![TextEdit::new(SourceSpan::new(0, 4), "GENE")],
    };
    assert!(matches!(
        apply_quick_fix(&mut document, &no_change),
        Err(QuickFixError::NoChange)
    ));
    assert_eq!(document, original);
}

#[test]
fn quick_fixes_are_deterministic_and_scale_to_4096_instructions() {
    let mut lines = Vec::with_capacity(4098);
    lines.push("GENE Big".to_string());
    for _ in 0..4096 {
        lines.push("    HALT".to_string());
    }
    lines.push("END".to_string());
    let source = lines.join("\n");
    let started = Instant::now();
    let first = quick_fixes_for_source(&source);
    let elapsed = started.elapsed();
    let second = quick_fixes_for_source(&source);
    assert_eq!(first, second);
    assert!(first.is_empty(), "canonical source has no quick fixes");
    assert!(
        elapsed < Duration::from_secs(5),
        "4096-instruction quick-fix scan took {elapsed:?}"
    );
}

#[test]
fn structural_diagnostic_categories_are_exposed() {
    let diagnostic = Diagnostic::new(
        DiagnosticSeverity::Warning,
        SourceSpan::new(0, 1),
        "runtime risk",
    );
    assert_eq!(
        diagnostic_category(&diagnostic),
        DiagnosticCategory::Runtime
    );
    let error = Diagnostic::new(
        DiagnosticSeverity::Error,
        SourceSpan::new(0, 1),
        "structural",
    );
    assert_eq!(diagnostic_category(&error), DiagnosticCategory::Structural);
    let info = Diagnostic::new(DiagnosticSeverity::Info, SourceSpan::new(0, 1), "info");
    assert_eq!(
        diagnostic_category(&info),
        DiagnosticCategory::Informational
    );
}
