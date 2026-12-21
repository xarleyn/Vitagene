//! Typed quick fixes with a semantic/structure guard.
//!
//! Quick fixes are offered only for structural/syntax problems. Every candidate
//! is verified on a copy of the source: cosmetic fixes on valid sources must
//! preserve canonical assembly bytes, and fixes on invalid sources must reduce
//! the structural error count. Runtime warnings are never mixed into fixes.

use vitagene_genome::{Channel, Opcode, ScanChannel, assemble_to_bytes, opcode_descriptors};

use crate::buffer::TransactionKind;
use crate::document::EditorDocument;
use crate::language::diagnostics::{
    Diagnostic, DiagnosticCode, DiagnosticSeverity, syntax_diagnostics, validate_assembly,
};
use crate::syntax::{Cst, CstNodeKind, Parser, SourceSpan, SyntaxErrorCode, TokenKind};

/// Maximum Levenshtein distance for mnemonic typo candidates.
pub const MAX_MNEMONIC_EDIT_DISTANCE: usize = 2;

/// Typed kind of a quick fix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum QuickFixKind {
    /// Replace an unknown mnemonic with the unique nearest ISA opcode.
    MnemonicTypo,
    /// Normalize a keyword (`GENE`, `END`, `WHEN`, ...) to canonical case.
    KeywordCase,
    /// Normalize a dot directive (`.word`) to canonical case.
    DirectiveCase,
    /// Normalize a mnemonic to canonical upper case.
    MnemonicCase,
    /// Normalize a register (`r1` -> `R1`) to canonical upper case.
    RegisterCase,
    /// Normalize a channel / scan channel name to canonical case.
    ChannelCase,
    /// Insert a missing top-level operand comma.
    MissingComma,
    /// Remove an extra top-level operand comma.
    ExtraComma,
    /// Append a missing `END` at the end of the source.
    InsertMissingEnd,
    /// Remove an `END` outside of a `GENE` block.
    RemoveExtraEnd,
    /// Remove an unknown directive line.
    RemoveUnknownDirective,
    /// Rewrite an `ACTIVE:<gene>` promoter source to `ACTIVE:<index>`.
    ActiveGeneReference,
}

/// How safe a fix is to apply automatically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum QuickFixSafety {
    /// Cosmetic or unambiguous structural fix that preserves or restores validity.
    Safe,
    /// Verified fix that removes source text; user review is recommended.
    RequiresReview,
}

/// Confidence level of a quick fix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum QuickFixConfidence {
    /// Unique candidate verified by the guard.
    High,
    /// Verified candidate with a small amount of interpretation.
    Medium,
    /// Heuristic candidate verified only by the guard.
    Low,
}

/// Replacement of one source byte range.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TextEdit {
    /// Byte range in the original source.
    pub range: SourceSpan,
    /// Replacement text.
    pub replacement: String,
}

impl TextEdit {
    /// Construct a text edit.
    pub fn new(range: SourceSpan, replacement: impl Into<String>) -> Self {
        Self {
            range,
            replacement: replacement.into(),
        }
    }
}

/// One typed quick fix with deterministic edits and guard-verified safety.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickFix {
    /// Human-readable deterministic title.
    pub title: String,
    /// Typed fix kind.
    pub kind: QuickFixKind,
    /// Safety classification.
    pub safety: QuickFixSafety,
    /// Confidence classification.
    pub confidence: QuickFixConfidence,
    /// Structural diagnostic codes this fix targets, if any.
    pub target_codes: Vec<DiagnosticCode>,
    /// Primary target span (diagnostic span or token/instruction span).
    pub target_span: SourceSpan,
    /// Non-overlapping edits in original source coordinates.
    pub edits: Vec<TextEdit>,
}

impl QuickFix {
    /// True when the fix is classified as safe.
    pub fn is_safe(&self) -> bool {
        self.safety == QuickFixSafety::Safe
    }

    /// True when the fix addresses at least one structural diagnostic.
    pub fn targets_diagnostic(&self) -> bool {
        !self.target_codes.is_empty()
    }
}

/// Error returned by [`apply_quick_fix`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickFixError {
    /// The fix has no edits or edits no source text.
    EmptyFix,
    /// An edit range is out of bounds or inverted.
    OutOfBounds {
        /// Edit start offset.
        start: usize,
        /// Edit end offset.
        end: usize,
        /// Current source length.
        len: usize,
    },
    /// An edit offset does not fall on a UTF-8 character boundary.
    NotCharBoundary {
        /// Invalid byte offset.
        offset: usize,
    },
    /// Two edits overlap in the original source.
    OverlappingEdits {
        /// First edit range.
        first: SourceSpan,
        /// Second edit range.
        second: SourceSpan,
    },
    /// The document buffer rejected an edit.
    BufferRejected {
        /// Index of the rejected edit in ascending source order.
        index: usize,
    },
    /// Applying the edits did not change the source text.
    NoChange,
}

impl std::fmt::Display for QuickFixError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            QuickFixError::EmptyFix => f.write_str("quick fix contains no edits"),
            QuickFixError::OutOfBounds { start, end, len } => {
                write!(
                    f,
                    "edit range {start}..{end} is out of bounds for length {len}"
                )
            }
            QuickFixError::NotCharBoundary { offset } => {
                write!(f, "edit offset {offset} is not a UTF-8 character boundary")
            }
            QuickFixError::OverlappingEdits { first, second } => write!(
                f,
                "edits overlap: {}..{} and {}..{}",
                first.start, first.end, second.start, second.end
            ),
            QuickFixError::BufferRejected { index } => {
                write!(f, "document buffer rejected edit {index}")
            }
            QuickFixError::NoChange => f.write_str("quick fix does not change the source"),
        }
    }
}

impl std::error::Error for QuickFixError {}

/// Target selector for [`quick_fixes`].
#[derive(Debug, Clone, Copy)]
pub enum QuickFixTarget<'a> {
    /// Fixes addressing a specific diagnostic.
    Diagnostic(&'a Diagnostic),
    /// Fixes whose target or edits intersect a source range.
    Range(SourceSpan),
    /// Fixes whose target or edits contain a byte offset.
    Offset(usize),
}

/// Deterministic quick-fix provider.
#[derive(Debug, Clone, Copy, Default)]
pub struct QuickFixProvider;

impl QuickFixProvider {
    /// Create a provider.
    pub const fn new() -> Self {
        Self
    }

    /// All guard-verified quick fixes for assembly source.
    pub fn for_source(&self, source: &str) -> Vec<QuickFix> {
        quick_fixes_for_source(source)
    }

    /// All guard-verified quick fixes for an editor document.
    pub fn for_document(&self, document: &EditorDocument) -> Vec<QuickFix> {
        quick_fixes_for_document(document)
    }

    /// Quick fixes addressing one structural diagnostic.
    pub fn for_diagnostic(&self, source: &str, diagnostic: &Diagnostic) -> Vec<QuickFix> {
        quick_fixes_for_diagnostic(source, diagnostic)
    }

    /// Quick fixes available at a byte offset.
    pub fn at(&self, source: &str, offset: usize) -> Vec<QuickFix> {
        quick_fixes_at(source, offset)
    }

    /// Quick fixes intersecting a source range.
    pub fn in_range(&self, source: &str, range: SourceSpan) -> Vec<QuickFix> {
        quick_fixes_in_range(source, range)
    }
}

/// All guard-verified quick fixes for assembly source, deterministically sorted.
pub fn quick_fixes_for_source(source: &str) -> Vec<QuickFix> {
    let cst = Parser::new().parse(source);
    let mut diagnostics = syntax_diagnostics(&cst);
    diagnostics.extend(validate_assembly(source).diagnostics);
    let guard = GuardContext::new(source, &diagnostics);
    let candidates = collect_candidates(source, &cst, &diagnostics);
    let mut fixes = Vec::new();
    for candidate in candidates {
        let mut fix = candidate.into_fix(&diagnostics);
        if fix.edits.is_empty() {
            continue;
        }
        let edits = normalized_edits(&fix.edits);
        match edits {
            Ok(edits) => {
                fix.edits = edits;
            }
            Err(_) => continue,
        }
        if !guard.verify(source, &fix.edits) {
            continue;
        }
        fixes.push(fix);
    }
    finalize(fixes)
}

/// All guard-verified quick fixes for an editor document.
pub fn quick_fixes_for_document(document: &EditorDocument) -> Vec<QuickFix> {
    quick_fixes_for_source(document.source())
}

/// Quick fixes addressing a specific diagnostic. Runtime warnings yield none.
pub fn quick_fixes_for_diagnostic(source: &str, diagnostic: &Diagnostic) -> Vec<QuickFix> {
    if diagnostic.severity != DiagnosticSeverity::Error {
        return Vec::new();
    }
    quick_fixes_for_source(source)
        .into_iter()
        .filter(|fix| fix_targets_diagnostic(fix, diagnostic))
        .collect()
}

/// Quick fixes whose target or edits contain `offset`.
pub fn quick_fixes_at(source: &str, offset: usize) -> Vec<QuickFix> {
    quick_fixes_for_source(source)
        .into_iter()
        .filter(|fix| {
            fix.target_span.contains_inclusive(offset)
                || fix
                    .edits
                    .iter()
                    .any(|edit| edit.range.contains_inclusive(offset))
        })
        .collect()
}

/// Quick fixes whose target or edits intersect `range`.
pub fn quick_fixes_in_range(source: &str, range: SourceSpan) -> Vec<QuickFix> {
    quick_fixes_for_source(source)
        .into_iter()
        .filter(|fix| {
            spans_overlap(fix.target_span, range)
                || fix
                    .edits
                    .iter()
                    .any(|edit| spans_overlap(edit.range, range))
        })
        .collect()
}

/// Provider entry point matching `quick_fixes(document, diagnostic/range/offset)`.
pub fn quick_fixes(document: &EditorDocument, target: QuickFixTarget<'_>) -> Vec<QuickFix> {
    let source = document.source();
    match target {
        QuickFixTarget::Diagnostic(diagnostic) => quick_fixes_for_diagnostic(source, diagnostic),
        QuickFixTarget::Range(range) => quick_fixes_in_range(source, range),
        QuickFixTarget::Offset(offset) => quick_fixes_at(source, offset),
    }
}

/// Apply a quick fix to a document as one atomic undo transaction.
///
/// All edits are validated before the document is touched; on any failure the
/// original document, revision and history remain unchanged. Applying the fix
/// records one transaction so a single undo restores the original source.
pub fn apply_quick_fix(
    document: &mut EditorDocument,
    fix: &QuickFix,
) -> Result<bool, QuickFixError> {
    if fix.edits.is_empty() {
        return Err(QuickFixError::EmptyFix);
    }
    let source = document.source().to_string();
    let edits = normalized_edits(&fix.edits)?;
    let candidate_source = apply_edits_to_source(&source, &edits)?;
    if candidate_source == source {
        return Err(QuickFixError::NoChange);
    }

    let mut candidate = document.clone();
    candidate
        .buffer_mut()
        .begin_transaction(TransactionKind::Other);
    let mut failed = None;
    for (index, edit) in edits.iter().enumerate().rev() {
        if candidate
            .buffer_mut()
            .replace(edit.range, &edit.replacement)
            .is_err()
        {
            failed = Some(index);
            break;
        }
    }
    if let Some(index) = failed {
        return Err(QuickFixError::BufferRejected { index });
    }
    candidate.buffer_mut().end_transaction();
    if candidate.source() != candidate_source {
        return Err(QuickFixError::NoChange);
    }
    let changed = candidate.source() != source;
    if changed {
        *document = candidate;
    }
    Ok(changed)
}

fn fix_targets_diagnostic(fix: &QuickFix, diagnostic: &Diagnostic) -> bool {
    spans_overlap(fix.target_span, diagnostic.span)
        || fix
            .edits
            .iter()
            .any(|edit| spans_overlap(edit.range, diagnostic.span))
}

struct GuardContext {
    original_bytes: Option<Vec<u8>>,
    original_structural_errors: usize,
}

impl GuardContext {
    fn new(source: &str, diagnostics: &[Diagnostic]) -> Self {
        let original_bytes = assemble_to_bytes(source).ok();
        let original_structural_errors = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == DiagnosticSeverity::Error)
            .count();
        Self {
            original_bytes,
            original_structural_errors,
        }
    }

    fn verify(&self, source: &str, edits: &[TextEdit]) -> bool {
        let Ok(candidate) = apply_edits_to_source(source, edits) else {
            return false;
        };
        if candidate == source {
            return false;
        }
        if let Some(original_bytes) = &self.original_bytes {
            // Cosmetic fixes on valid sources must preserve assembly bytes.
            return assemble_to_bytes(&candidate).ok().as_ref() == Some(original_bytes);
        }
        let new_errors = structural_error_count(&candidate);
        new_errors < self.original_structural_errors
    }
}

fn structural_error_count(source: &str) -> usize {
    let cst = Parser::new().parse(source);
    let mut count = syntax_diagnostics(&cst)
        .iter()
        .filter(|diagnostic| diagnostic.severity == DiagnosticSeverity::Error)
        .count();
    count += validate_assembly(source)
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == DiagnosticSeverity::Error)
        .count();
    count
}

struct Candidate {
    title: String,
    kind: QuickFixKind,
    safety: QuickFixSafety,
    confidence: QuickFixConfidence,
    target_span: SourceSpan,
    target_codes: Vec<DiagnosticCode>,
    edits: Vec<TextEdit>,
}

impl Candidate {
    fn into_fix(self, diagnostics: &[Diagnostic]) -> QuickFix {
        let mut target_codes = self.target_codes;
        for diagnostic in diagnostics {
            if diagnostic.severity == DiagnosticSeverity::Error
                && spans_overlap(self.target_span, diagnostic.span)
                && let Some(code) = diagnostic.code
                && !target_codes.contains(&code)
            {
                target_codes.push(code);
            }
        }
        QuickFix {
            title: self.title,
            kind: self.kind,
            safety: self.safety,
            confidence: self.confidence,
            target_codes,
            target_span: self.target_span,
            edits: self.edits,
        }
    }
}

fn collect_candidates(source: &str, cst: &Cst, diagnostics: &[Diagnostic]) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    collect_diagnostic_fixes(source, diagnostics, &mut candidates);
    collect_case_fixes(source, cst, &mut candidates);
    collect_comma_fixes(source, cst, &mut candidates);
    collect_active_fixes(source, cst, &mut candidates);
    candidates
}

fn collect_diagnostic_fixes(source: &str, diagnostics: &[Diagnostic], out: &mut Vec<Candidate>) {
    for diagnostic in diagnostics {
        if diagnostic.severity != DiagnosticSeverity::Error {
            continue;
        }
        match diagnostic.code {
            Some(DiagnosticCode::Syntax(SyntaxErrorCode::MissingEnd)) => {
                let replacement = if source.is_empty() || source.ends_with('\n') {
                    "END\n"
                } else {
                    "\nEND\n"
                };
                out.push(Candidate {
                    title: "Insert missing END".to_string(),
                    kind: QuickFixKind::InsertMissingEnd,
                    safety: QuickFixSafety::Safe,
                    confidence: QuickFixConfidence::High,
                    target_span: diagnostic.span,
                    target_codes: diagnostic.code.into_iter().collect(),
                    edits: vec![TextEdit::new(SourceSpan::empty(source.len()), replacement)],
                });
            }
            Some(DiagnosticCode::Syntax(SyntaxErrorCode::EndWithoutGene)) => {
                if let Some(edit) = remove_line_edit(source, diagnostic.span) {
                    out.push(Candidate {
                        title: "Remove extra END".to_string(),
                        kind: QuickFixKind::RemoveExtraEnd,
                        safety: QuickFixSafety::Safe,
                        confidence: QuickFixConfidence::High,
                        target_span: diagnostic.span,
                        target_codes: diagnostic.code.into_iter().collect(),
                        edits: vec![edit],
                    });
                }
            }
            Some(DiagnosticCode::Syntax(SyntaxErrorCode::UnknownDirective)) => {
                if let Some(edit) = remove_line_edit(source, diagnostic.span)
                    && line_prefix_is_whitespace(source, diagnostic.span)
                {
                    out.push(Candidate {
                        title: "Remove unknown directive".to_string(),
                        kind: QuickFixKind::RemoveUnknownDirective,
                        safety: QuickFixSafety::RequiresReview,
                        confidence: QuickFixConfidence::Low,
                        target_span: diagnostic.span,
                        target_codes: diagnostic.code.into_iter().collect(),
                        edits: vec![edit],
                    });
                }
            }
            Some(DiagnosticCode::Syntax(SyntaxErrorCode::UnknownMnemonic))
            | Some(DiagnosticCode::AssemblyUnknownMnemonic) => {
                if let Some(candidate) = mnemonic_typo_candidate(source, diagnostic) {
                    out.push(candidate);
                }
            }
            _ => {}
        }
    }
}

fn mnemonic_typo_candidate(source: &str, diagnostic: &Diagnostic) -> Option<Candidate> {
    let slice = source.get(diagnostic.span.start..diagnostic.span.end)?;
    let trimmed_start = slice.len() - slice.trim_start().len();
    let trimmed = slice.trim();
    if trimmed.is_empty() {
        return None;
    }
    let token_text = trimmed.split_whitespace().next()?;
    if token_text.starts_with('.') || !token_text.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let token_span = SourceSpan::new(
        diagnostic.span.start + trimmed_start,
        diagnostic.span.start + trimmed_start + token_text.len(),
    );
    let upper = token_text.to_ascii_uppercase();
    let mut best_distance = usize::MAX;
    let mut best: Option<&'static str> = None;
    let mut ambiguous = false;
    for descriptor in opcode_descriptors() {
        let candidate = descriptor.mnemonic;
        let distance = levenshtein(&upper, candidate);
        if distance == 0 || distance > MAX_MNEMONIC_EDIT_DISTANCE {
            continue;
        }
        if distance < best_distance {
            best_distance = distance;
            best = Some(candidate);
            ambiguous = false;
        } else if distance == best_distance {
            ambiguous = true;
        }
    }
    let replacement = best?;
    if ambiguous {
        return None;
    }
    Some(Candidate {
        title: format!("Change mnemonic `{token_text}` to `{replacement}`"),
        kind: QuickFixKind::MnemonicTypo,
        safety: QuickFixSafety::Safe,
        confidence: QuickFixConfidence::High,
        target_span: diagnostic.span,
        target_codes: diagnostic.code.into_iter().collect(),
        edits: vec![TextEdit::new(token_span, replacement)],
    })
}

fn collect_case_fixes(source: &str, cst: &Cst, out: &mut Vec<Candidate>) {
    for token in cst.tokens() {
        if !token.kind.is_significant() {
            continue;
        }
        let text = token.text(source);
        let (kind, canonical) = match token.kind {
            TokenKind::Keyword => (QuickFixKind::KeywordCase, text.to_ascii_uppercase()),
            TokenKind::Directive => {
                if text.eq_ignore_ascii_case(".word") {
                    (QuickFixKind::DirectiveCase, ".word".to_string())
                } else {
                    continue;
                }
            }
            TokenKind::Mnemonic => {
                if let Some(opcode) = Opcode::from_mnemonic(text) {
                    (QuickFixKind::MnemonicCase, opcode.mnemonic().to_string())
                } else {
                    continue;
                }
            }
            TokenKind::Register => (QuickFixKind::RegisterCase, text.to_ascii_uppercase()),
            TokenKind::Channel => {
                if let Some(channel) = Channel::from_name(text) {
                    (QuickFixKind::ChannelCase, channel.name().to_string())
                } else {
                    continue;
                }
            }
            TokenKind::ScanChannel => {
                if let Some(channel) = ScanChannel::from_name(text) {
                    (QuickFixKind::ChannelCase, channel.name().to_string())
                } else {
                    continue;
                }
            }
            TokenKind::GeneActive => {
                if text
                    .get(..7)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("ACTIVE:"))
                {
                    (QuickFixKind::KeywordCase, format!("ACTIVE:{}", &text[7..]))
                } else {
                    continue;
                }
            }
            _ => continue,
        };
        if canonical.as_str() == text {
            continue;
        }
        out.push(Candidate {
            title: format!("Change `{text}` to `{canonical}`"),
            kind,
            safety: QuickFixSafety::Safe,
            confidence: QuickFixConfidence::High,
            target_span: token.span,
            target_codes: Vec::new(),
            edits: vec![TextEdit::new(token.span, canonical)],
        });
    }
}

fn collect_comma_fixes(source: &str, cst: &Cst, out: &mut Vec<Candidate>) {
    for (node_index, node) in cst.nodes_of_kind(CstNodeKind::Instruction) {
        let Some(info) = cst.instruction_info(node_index) else {
            continue;
        };
        let Some(opcode) = info.opcode else {
            continue;
        };
        let descriptor = opcode.descriptor();
        let expected_commas = comma_count_spec(descriptor.operands, opcode);
        let tokens: Vec<_> = cst
            .tokens_in(node.span)
            .filter(|token| token.kind.is_significant())
            .collect();
        if tokens.len() < 2 {
            continue;
        }
        let (atoms, commas) = split_operands(source, &tokens[1..]);
        let expected = match expected_commas {
            ExpectedCommas::Fixed(count) => count,
            ExpectedCommas::OptionalOneOrTwo => match atoms.len() {
                1 => 0,
                2 => 1,
                _ => continue,
            },
            ExpectedCommas::None => continue,
        };
        if expected == 0 || atoms.len() != expected + 1 {
            continue;
        }

        if commas.len() < expected {
            let mut edits = Vec::new();
            for pair in atoms.windows(2) {
                let left = pair[0];
                let right = pair[1];
                let has_comma = commas
                    .iter()
                    .any(|comma| comma.start >= left.end && comma.end <= right.start);
                if !has_comma {
                    edits.push(TextEdit::new(SourceSpan::empty(left.end), ","));
                }
            }
            if !edits.is_empty() {
                out.push(Candidate {
                    title: "Insert missing comma".to_string(),
                    kind: QuickFixKind::MissingComma,
                    safety: QuickFixSafety::Safe,
                    confidence: QuickFixConfidence::High,
                    target_span: node.span,
                    target_codes: Vec::new(),
                    edits,
                });
            }
        }

        if commas.len() > expected {
            let mut extra = Vec::new();
            for (index, comma) in commas.iter().enumerate() {
                let has_before = atoms.iter().any(|atom| atom.end <= comma.start);
                let has_after = atoms.iter().any(|atom| atom.start >= comma.end);
                let consecutive = index > 0
                    && source
                        .get(commas[index - 1].end..comma.start)
                        .is_some_and(|between| between.trim().is_empty());
                if !has_before || !has_after || consecutive {
                    extra.push(*comma);
                }
            }
            let needed = commas.len() - expected;
            extra.truncate(needed);
            if extra.len() == needed {
                out.push(Candidate {
                    title: "Remove extra comma".to_string(),
                    kind: QuickFixKind::ExtraComma,
                    safety: QuickFixSafety::Safe,
                    confidence: QuickFixConfidence::High,
                    target_span: node.span,
                    target_codes: Vec::new(),
                    edits: extra
                        .into_iter()
                        .map(|span| TextEdit::new(span, ""))
                        .collect(),
                });
            }
        }
    }
}

enum ExpectedCommas {
    Fixed(usize),
    OptionalOneOrTwo,
    None,
}

fn comma_count_spec(operands: &str, opcode: Opcode) -> ExpectedCommas {
    if matches!(opcode, Opcode::Inc | Opcode::Dec) {
        return ExpectedCommas::OptionalOneOrTwo;
    }
    if matches!(
        opcode,
        Opcode::Sense | Opcode::Scan | Opcode::Gradient | Opcode::Receive
    ) {
        return ExpectedCommas::None;
    }
    let count = operands.chars().filter(|ch| *ch == ',').count();
    if count == 0 {
        ExpectedCommas::None
    } else {
        ExpectedCommas::Fixed(count)
    }
}

/// Split instruction operand tokens (after the mnemonic) into top-level atoms
/// and top-level comma spans. Bracket groups stay part of one atom.
fn split_operands(
    source: &str,
    tokens: &[&crate::syntax::Token],
) -> (Vec<SourceSpan>, Vec<SourceSpan>) {
    let mut atoms: Vec<SourceSpan> = Vec::new();
    let mut commas: Vec<SourceSpan> = Vec::new();
    let mut current: Option<SourceSpan> = None;
    let mut depth = 0usize;
    for token in tokens {
        let text = token.text(source);
        if depth == 0 && token.kind == TokenKind::Punctuation && text == "," {
            if let Some(atom) = current.take() {
                atoms.push(atom);
            }
            commas.push(token.span);
            continue;
        }
        if depth == 0 && token.kind == TokenKind::Punctuation && text == "]" {
            // Stray closing bracket; keep it inside the current atom if present.
            if let Some(atom) = current.as_mut() {
                atom.end = atom.end.max(token.span.end);
            }
            continue;
        }
        if token.kind == TokenKind::Punctuation && text == "[" {
            depth += 1;
        } else if token.kind == TokenKind::Punctuation && text == "]" && depth > 0 {
            depth -= 1;
        }
        if let Some(atom) = current.as_mut() {
            let adjacent = token.span.start == atom.end;
            let inside = depth > 0 || text == "[" || text == "]";
            if adjacent || inside {
                atom.end = atom.end.max(token.span.end);
            } else {
                atoms.push(*atom);
                current = Some(token.span);
            }
        } else {
            current = Some(token.span);
        }
    }
    if let Some(atom) = current {
        atoms.push(atom);
    }
    (atoms, commas)
}

fn collect_active_fixes(source: &str, cst: &Cst, out: &mut Vec<Candidate>) {
    let gene_names = gene_names(cst);
    for (node_index, _) in cst.nodes_of_kind(CstNodeKind::Promoter) {
        for span in cst.promoter_condition_spans(node_index) {
            let Some(text) = source.get(span.start..span.end) else {
                continue;
            };
            if !text
                .get(..7)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("ACTIVE:"))
            {
                continue;
            }
            let remainder = &text[7..];
            if remainder.is_empty() {
                continue;
            }
            if let Ok(index) = remainder.parse::<u16>() {
                if index > u8::MAX as u16 {
                    continue;
                }
                let canonical = format!("ACTIVE:{index}");
                if canonical != text {
                    out.push(Candidate {
                        title: format!("Change `{text}` to `{canonical}`"),
                        kind: QuickFixKind::KeywordCase,
                        safety: QuickFixSafety::Safe,
                        confidence: QuickFixConfidence::High,
                        target_span: *span,
                        target_codes: Vec::new(),
                        edits: vec![TextEdit::new(*span, canonical)],
                    });
                }
                continue;
            }
            let mut matches = gene_names
                .iter()
                .enumerate()
                .filter(|(_, name)| name.as_str() == remainder)
                .map(|(index, _)| index);
            let Some(index) = matches.next() else {
                continue;
            };
            if matches.next().is_some() {
                // Duplicate gene names are ambiguous.
                continue;
            }
            let replacement = format!("ACTIVE:{index}");
            out.push(Candidate {
                title: format!("Replace `{text}` with `{replacement}`"),
                kind: QuickFixKind::ActiveGeneReference,
                safety: QuickFixSafety::Safe,
                confidence: QuickFixConfidence::High,
                target_span: *span,
                target_codes: Vec::new(),
                edits: vec![TextEdit::new(*span, replacement)],
            });
        }
    }
}

fn gene_names(cst: &Cst) -> Vec<String> {
    let mut names = Vec::new();
    for (index, _) in cst.nodes_of_kind(CstNodeKind::GeneHeader) {
        let mut significant = cst
            .tokens_in(cst.node(index).map(|node| node.span).unwrap_or_default())
            .filter(|token| token.kind.is_significant());
        let _gene = significant.next();
        if let Some(name) = significant.next() {
            names.push(name.text(cst.source()).to_string());
        }
    }
    names
}

fn remove_line_edit(source: &str, span: SourceSpan) -> Option<TextEdit> {
    let line_index = crate::syntax::LineIndex::new(source);
    let line = line_index.line_index_of_offset(span.start.min(source.len())) + 1;
    let line_span = line_index.line_span(line)?;
    Some(TextEdit::new(line_span, ""))
}

fn line_prefix_is_whitespace(source: &str, span: SourceSpan) -> bool {
    let line_index = crate::syntax::LineIndex::new(source);
    let line = line_index.line_index_of_offset(span.start.min(source.len())) + 1;
    let Some(content) = line_index.line_content_span(line) else {
        return false;
    };
    let prefix_end = span.start.min(content.end);
    source
        .get(content.start..prefix_end)
        .is_some_and(|prefix| prefix.trim().is_empty())
}

fn normalized_edits(edits: &[TextEdit]) -> Result<Vec<TextEdit>, QuickFixError> {
    let mut sorted = edits.to_vec();
    sorted.sort_by(|left, right| {
        left.range
            .start
            .cmp(&right.range.start)
            .then(left.range.end.cmp(&right.range.end))
            .then(left.replacement.cmp(&right.replacement))
    });
    for pair in sorted.windows(2) {
        if pair[1].range.start < pair[0].range.end {
            return Err(QuickFixError::OverlappingEdits {
                first: pair[0].range,
                second: pair[1].range,
            });
        }
    }
    Ok(sorted)
}

fn validate_edits(source: &str, edits: &[TextEdit]) -> Result<(), QuickFixError> {
    let len = source.len();
    for edit in edits {
        if edit.range.start > edit.range.end || edit.range.end > len {
            return Err(QuickFixError::OutOfBounds {
                start: edit.range.start,
                end: edit.range.end,
                len,
            });
        }
        if !source.is_char_boundary(edit.range.start) {
            return Err(QuickFixError::NotCharBoundary {
                offset: edit.range.start,
            });
        }
        if !source.is_char_boundary(edit.range.end) {
            return Err(QuickFixError::NotCharBoundary {
                offset: edit.range.end,
            });
        }
    }
    Ok(())
}

fn apply_edits_to_source(source: &str, edits: &[TextEdit]) -> Result<String, QuickFixError> {
    validate_edits(source, edits)?;
    let mut sorted = edits.to_vec();
    sorted.sort_by(|left, right| {
        left.range
            .start
            .cmp(&right.range.start)
            .then(left.range.end.cmp(&right.range.end))
    });
    for pair in sorted.windows(2) {
        if pair[1].range.start < pair[0].range.end {
            return Err(QuickFixError::OverlappingEdits {
                first: pair[0].range,
                second: pair[1].range,
            });
        }
    }
    let mut out = String::with_capacity(source.len() + 32);
    let mut cursor = 0usize;
    for edit in &sorted {
        if edit.range.start > cursor {
            out.push_str(&source[cursor..edit.range.start]);
        }
        out.push_str(&edit.replacement);
        cursor = edit.range.end;
    }
    if cursor < source.len() {
        out.push_str(&source[cursor..]);
    }
    Ok(out)
}

fn spans_overlap(left: SourceSpan, right: SourceSpan) -> bool {
    left.start <= right.end && right.start <= left.end
}

fn levenshtein(left: &str, right: &str) -> usize {
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0usize; right.len() + 1];
    for (i, left_ch) in left.iter().enumerate() {
        current[0] = i + 1;
        for (j, right_ch) in right.iter().enumerate() {
            let substitution = previous[j] + usize::from(left_ch != right_ch);
            let insertion = current[j] + 1;
            let deletion = previous[j + 1] + 1;
            current[j + 1] = substitution.min(insertion).min(deletion);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

fn finalize(mut fixes: Vec<QuickFix>) -> Vec<QuickFix> {
    fixes.sort_by(compare_fixes);
    let mut merged: Vec<QuickFix> = Vec::new();
    for fix in fixes {
        if let Some(last) = merged.last_mut()
            && last.kind == fix.kind
            && last.edits == fix.edits
        {
            for code in fix.target_codes {
                if !last.target_codes.contains(&code) {
                    last.target_codes.push(code);
                }
            }
            last.target_span = last.target_span.cover(fix.target_span);
            continue;
        }
        merged.push(fix);
    }
    for fix in &mut merged {
        fix.target_codes.sort_by_key(|code| code.as_str());
        fix.target_codes.dedup();
    }
    merged
}

fn compare_fixes(left: &QuickFix, right: &QuickFix) -> std::cmp::Ordering {
    let left_edit = left.edits.first();
    let right_edit = right.edits.first();
    left_edit
        .map(|edit| (edit.range.start, edit.range.end))
        .cmp(&right_edit.map(|edit| (edit.range.start, edit.range.end)))
        .then(left.kind.cmp(&right.kind))
        .then(left.title.cmp(&right.title))
        .then_with(|| compare_edits(&left.edits, &right.edits))
        .then_with(|| {
            (left.target_span.start, left.target_span.end)
                .cmp(&(right.target_span.start, right.target_span.end))
        })
}

fn compare_edits(left: &[TextEdit], right: &[TextEdit]) -> std::cmp::Ordering {
    left.len().cmp(&right.len()).then_with(|| {
        left.iter()
            .zip(right.iter())
            .map(|(a, b)| {
                (a.range.start, a.range.end)
                    .cmp(&(b.range.start, b.range.end))
                    .then_with(|| a.replacement.cmp(&b.replacement))
            })
            .find(|ordering| !ordering.is_eq())
            .unwrap_or(std::cmp::Ordering::Equal)
    })
}
