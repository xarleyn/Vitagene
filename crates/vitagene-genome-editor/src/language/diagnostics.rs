//! Diagnostics types and validation adapters.
//!
//! Structural assembly errors (`AsmError`), runtime-risk warnings and
//! non-fatal validation issues (`ValidationReport`) are mapped to
//! [`Diagnostic`] values with precise source spans, stable codes and explicit
//! sources. Structural errors and runtime warnings are never mixed.

use std::ops::Deref;

use vitagene_genome::{AsmError, GenomeError, assemble as assemble_genome};
use vitagene_genome_lab::{
    ValidationCategory, ValidationIssue, ValidationIssueKind, ValidationReport, ValidationSeverity,
    validate_source,
};

use crate::syntax::{
    Cst, CstNodeKind, LineIndex, Parser, Position, SourceMap, SourceSpan, SyntaxErrorCode,
    TokenKind,
};

/// Severity of an editor diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagnosticSeverity {
    /// Structural syntax/validation error.
    Error,
    /// Semantic or runtime-risk warning.
    Warning,
    /// Informational hint.
    Info,
}

/// Origin of a diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagnosticSource {
    /// Generic editor diagnostic constructed without a pipeline source.
    Editor,
    /// Lossless parser recovery (CST [`crate::syntax::ParseError`]).
    Syntax,
    /// `vitagene-genome` assembler (`AsmError`).
    Assembler,
    /// `vitagene-genome-lab` validation report issue.
    Validation,
}

/// Stable machine-readable diagnostic code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagnosticCode {
    /// Parser recovery error code.
    Syntax(SyntaxErrorCode),
    /// Assembler generic syntax error.
    AssemblySyntax,
    /// Assembler unknown mnemonic.
    AssemblyUnknownMnemonic,
    /// Assembler invalid register.
    AssemblyInvalidRegister,
    /// Assembler invalid literal.
    AssemblyInvalidLiteral,
    /// Assembler unknown channel.
    AssemblyUnknownChannel,
    /// Assembler undefined label.
    AssemblyUndefinedLabel,
    /// Assembler duplicate label.
    AssemblyDuplicateLabel,
    /// Assembler unknown gene reference.
    AssemblyUnknownGene,
    /// Assembler limit violation.
    AssemblyLimit,
    /// Assembler final genome validation failure.
    AssemblyGenome,
    /// Validation format category.
    ValidationFormat,
    /// Validation decode category.
    ValidationDecode,
    /// Validation limits category.
    ValidationLimits,
    /// Validation operands category.
    ValidationOperands,
    /// Validation jumps category.
    ValidationJumps,
    /// Validation promoter category.
    ValidationPromoter,
    /// Validation opcodes category.
    ValidationOpcodes,
    /// Validation canonical category.
    ValidationCanonical,
}

impl DiagnosticCode {
    /// Stable string form used by UI and serialization.
    pub const fn as_str(self) -> &'static str {
        match self {
            DiagnosticCode::Syntax(code) => code.as_str(),
            DiagnosticCode::AssemblySyntax => "asm.syntax",
            DiagnosticCode::AssemblyUnknownMnemonic => "asm.unknown-mnemonic",
            DiagnosticCode::AssemblyInvalidRegister => "asm.invalid-register",
            DiagnosticCode::AssemblyInvalidLiteral => "asm.invalid-literal",
            DiagnosticCode::AssemblyUnknownChannel => "asm.unknown-channel",
            DiagnosticCode::AssemblyUndefinedLabel => "asm.undefined-label",
            DiagnosticCode::AssemblyDuplicateLabel => "asm.duplicate-label",
            DiagnosticCode::AssemblyUnknownGene => "asm.unknown-gene",
            DiagnosticCode::AssemblyLimit => "asm.limit",
            DiagnosticCode::AssemblyGenome => "asm.genome",
            DiagnosticCode::ValidationFormat => "validation.format",
            DiagnosticCode::ValidationDecode => "validation.decode",
            DiagnosticCode::ValidationLimits => "validation.limits",
            DiagnosticCode::ValidationOperands => "validation.operands",
            DiagnosticCode::ValidationJumps => "validation.jumps",
            DiagnosticCode::ValidationPromoter => "validation.promoter",
            DiagnosticCode::ValidationOpcodes => "validation.opcodes",
            DiagnosticCode::ValidationCanonical => "validation.canonical",
        }
    }
}

/// One editor diagnostic with a source span, code and source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Error, warning or informational severity.
    pub severity: DiagnosticSeverity,
    /// Source byte range the diagnostic refers to.
    pub span: SourceSpan,
    /// Deterministic human-readable message.
    pub message: String,
    /// Stable machine-readable code, when known.
    pub code: Option<DiagnosticCode>,
    /// Pipeline stage that produced the diagnostic.
    pub source: DiagnosticSource,
}

impl Diagnostic {
    /// Construct a diagnostic (backward-compatible generic constructor).
    pub fn new(severity: DiagnosticSeverity, span: SourceSpan, message: impl Into<String>) -> Self {
        Self {
            severity,
            span,
            message: message.into(),
            code: None,
            source: DiagnosticSource::Editor,
        }
    }

    /// Attach a stable diagnostic code.
    pub fn with_code(mut self, code: DiagnosticCode) -> Self {
        self.code = Some(code);
        self
    }

    /// Set the diagnostic source.
    pub fn with_source(mut self, source: DiagnosticSource) -> Self {
        self.source = source;
        self
    }

    /// Stable code string, if present.
    pub fn code_str(&self) -> Option<&'static str> {
        self.code.map(DiagnosticCode::as_str)
    }

    /// True when the diagnostic applies to byte `offset`.
    pub fn contains_offset(&self, offset: usize) -> bool {
        self.span.contains(offset) || (self.span.is_empty() && self.span.start == offset)
    }
}

/// Validation report plus mapped editor diagnostics.
///
/// Dereferences to [`ValidationReport`] so existing callers can keep using
/// `is_valid()`, `digest`, `errors`, `warnings`, etc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssemblyValidation {
    /// Authoritative `vitagene-genome-lab` validation report.
    pub report: ValidationReport,
    /// Mapped structured diagnostics in deterministic order (errors then
    /// warnings, each in report order).
    pub diagnostics: Vec<Diagnostic>,
}

impl Deref for AssemblyValidation {
    type Target = ValidationReport;

    fn deref(&self) -> &Self::Target {
        &self.report
    }
}

impl AssemblyValidation {
    /// Authoritative validation report.
    pub fn report(&self) -> &ValidationReport {
        &self.report
    }

    /// Mapped structured diagnostics.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// Consume into the underlying validation report.
    pub fn into_report(self) -> ValidationReport {
        self.report
    }
}

/// Validate assembly source through the public `vitagene-genome-lab` API and
/// map `AsmError` / `ValidationReport` issues to structured [`Diagnostic`]s.
pub fn validate_assembly(source: &str) -> AssemblyValidation {
    let report = validate_source(source);
    let cst = Parser::new().parse(source);
    let genome = if report.errors.is_empty() {
        assemble_genome(source).ok()
    } else {
        None
    };
    let map = SourceMap::build(&cst, genome.as_ref());
    let diagnostics = report
        .all_issues()
        .map(|issue| diagnostic_from_issue(issue, &cst, &map))
        .collect();
    AssemblyValidation {
        report,
        diagnostics,
    }
}

/// Backward-compatible helper returning the raw validation report.
pub fn validate_assembly_report(source: &str) -> ValidationReport {
    validate_source(source)
}

/// Validate assembly source and return only mapped diagnostics.
pub fn validate_assembly_diagnostics(source: &str) -> Vec<Diagnostic> {
    validate_assembly(source).diagnostics
}

/// Convert parser-recovery errors stored on a CST into editor diagnostics.
pub fn syntax_diagnostics(cst: &Cst) -> Vec<Diagnostic> {
    cst.errors()
        .iter()
        .map(|error| Diagnostic {
            severity: DiagnosticSeverity::Error,
            span: error.span,
            message: error.message.clone(),
            code: Some(DiagnosticCode::Syntax(error.code)),
            source: DiagnosticSource::Syntax,
        })
        .collect()
}

/// Parser recovery diagnostics followed by authoritative assembly validation
/// diagnostics.
pub fn all_diagnostics(source: &str) -> Vec<Diagnostic> {
    let cst = Parser::new().parse(source);
    let mut diagnostics = syntax_diagnostics(&cst);
    diagnostics.extend(validate_assembly(source).diagnostics);
    diagnostics
}

/// First diagnostic applying to byte `offset`.
pub fn diagnostic_at(diagnostics: &[Diagnostic], offset: usize) -> Option<&Diagnostic> {
    diagnostics
        .iter()
        .find(|diagnostic| diagnostic.contains_offset(offset))
}

/// All diagnostics applying to byte `offset`.
pub fn diagnostics_at<'a>(
    diagnostics: &'a [Diagnostic],
    offset: usize,
) -> impl Iterator<Item = &'a Diagnostic> + 'a {
    diagnostics
        .iter()
        .filter(move |diagnostic| diagnostic.contains_offset(offset))
}

/// Position (1-based line/column + UTF-16 offsets) of a byte offset.
pub fn position_at(source: &str, byte_offset: usize) -> Position {
    LineIndex::new(source).position(source, byte_offset)
}

fn diagnostic_from_issue(issue: &ValidationIssue, cst: &Cst, map: &SourceMap) -> Diagnostic {
    let severity = match issue.severity {
        ValidationSeverity::Error => DiagnosticSeverity::Error,
        ValidationSeverity::Warning => DiagnosticSeverity::Warning,
    };
    let (source, code, span) = match &issue.kind {
        ValidationIssueKind::Assembly(error) => (
            DiagnosticSource::Assembler,
            asm_error_code(error),
            asm_error_span(cst, map, error),
        ),
        ValidationIssueKind::Genome(error) => (
            DiagnosticSource::Validation,
            category_code(issue.category),
            genome_error_span(cst, map, error),
        ),
        ValidationIssueKind::NonCanonicalEncoding { .. } => (
            DiagnosticSource::Validation,
            category_code(issue.category),
            whole_span(cst),
        ),
        ValidationIssueKind::UnknownOpcode { gene, pc, .. }
        | ValidationIssueKind::InvalidJumpTarget { gene, pc, .. }
        | ValidationIssueKind::InvalidLoadMode { gene, pc, .. }
        | ValidationIssueKind::StoreNonZeroRb { gene, pc, .. }
        | ValidationIssueKind::ConstantIndexOutOfRange { gene, pc, .. }
        | ValidationIssueKind::GeneTargetOutOfRange { gene, pc, .. } => (
            DiagnosticSource::Validation,
            category_code(issue.category),
            map.source_span_for_word(usize::from(*gene), *pc as usize)
                .or_else(|| map.gene_span(usize::from(*gene)))
                .unwrap_or_else(|| whole_span(cst)),
        ),
        ValidationIssueKind::PromoterGeneTargetOutOfRange {
            gene, condition, ..
        } => (
            DiagnosticSource::Validation,
            category_code(issue.category),
            promoter_condition_span(cst, map, usize::from(*gene), usize::from(*condition))
                .or_else(|| map.gene_span(usize::from(*gene)))
                .unwrap_or_else(|| whole_span(cst)),
        ),
        #[allow(unreachable_patterns)]
        _ => (
            DiagnosticSource::Validation,
            category_code(issue.category),
            whole_span(cst),
        ),
    };
    Diagnostic {
        severity,
        span,
        message: issue.message.clone(),
        code: Some(code),
        source,
    }
}

fn category_code(category: ValidationCategory) -> DiagnosticCode {
    match category {
        ValidationCategory::Format => DiagnosticCode::ValidationFormat,
        ValidationCategory::Decode => DiagnosticCode::ValidationDecode,
        ValidationCategory::Limits => DiagnosticCode::ValidationLimits,
        ValidationCategory::Operands => DiagnosticCode::ValidationOperands,
        ValidationCategory::Jumps => DiagnosticCode::ValidationJumps,
        ValidationCategory::Promoter => DiagnosticCode::ValidationPromoter,
        ValidationCategory::Opcodes => DiagnosticCode::ValidationOpcodes,
        ValidationCategory::Canonical => DiagnosticCode::ValidationCanonical,
    }
}

fn asm_error_code(error: &AsmError) -> DiagnosticCode {
    match error {
        AsmError::Syntax { .. } => DiagnosticCode::AssemblySyntax,
        AsmError::UnknownMnemonic { .. } => DiagnosticCode::AssemblyUnknownMnemonic,
        AsmError::InvalidRegister { .. } => DiagnosticCode::AssemblyInvalidRegister,
        AsmError::InvalidLiteral { .. } => DiagnosticCode::AssemblyInvalidLiteral,
        AsmError::UnknownChannel { .. } => DiagnosticCode::AssemblyUnknownChannel,
        AsmError::UndefinedLabel { .. } => DiagnosticCode::AssemblyUndefinedLabel,
        AsmError::DuplicateLabel { .. } => DiagnosticCode::AssemblyDuplicateLabel,
        AsmError::UnknownGene { .. } => DiagnosticCode::AssemblyUnknownGene,
        AsmError::Limit { .. } => DiagnosticCode::AssemblyLimit,
        AsmError::Genome(_) => DiagnosticCode::AssemblyGenome,
    }
}

fn asm_error_line(error: &AsmError) -> Option<usize> {
    match error {
        AsmError::Syntax { line, .. }
        | AsmError::UnknownMnemonic { line, .. }
        | AsmError::InvalidRegister { line, .. }
        | AsmError::InvalidLiteral { line, .. }
        | AsmError::UnknownChannel { line, .. }
        | AsmError::UndefinedLabel { line, .. }
        | AsmError::DuplicateLabel { line, .. }
        | AsmError::UnknownGene { line, .. }
        | AsmError::Limit { line, .. } => Some(*line),
        AsmError::Genome(_) => None,
    }
}

fn whole_span(cst: &Cst) -> SourceSpan {
    cst.root()
        .map(|node| node.span)
        .unwrap_or_else(|| SourceSpan::new(0, cst.source().len()))
}

fn asm_error_span(cst: &Cst, map: &SourceMap, error: &AsmError) -> SourceSpan {
    if let AsmError::Genome(inner) = error {
        return genome_error_span(cst, map, inner);
    }
    let Some(line) = asm_error_line(error) else {
        return whole_span(cst);
    };
    let line_index = cst.line_index();
    let line_count = line_index.line_count();
    if line == 0 || line > line_count {
        return SourceSpan::empty(cst.source().len());
    }
    let target = match error {
        AsmError::UnknownMnemonic { mnemonic, .. } => Some((mnemonic.as_str(), true)),
        AsmError::InvalidRegister { text, .. } => Some((text.as_str(), true)),
        AsmError::InvalidLiteral { text, .. } => Some((text.as_str(), true)),
        AsmError::UnknownChannel { text, .. } => Some((text.as_str(), true)),
        AsmError::UndefinedLabel { label, .. } => Some((label.as_str(), false)),
        AsmError::DuplicateLabel { label, .. } => Some((label.as_str(), false)),
        AsmError::UnknownGene { name, .. } => Some((name.as_str(), false)),
        AsmError::Syntax { message, .. } | AsmError::Limit { message, .. } => {
            extract_backticked(message).map(|text| (text, true))
        }
        AsmError::Genome(_) => None,
    };
    if let Some((needle, ignore_case)) = target
        && let Some(span) = find_token_in_line(cst, line, needle, ignore_case)
    {
        return span;
    }
    line_significant_span(cst, line)
}

fn extract_backticked(message: &str) -> Option<&str> {
    let start = message.find('`')? + 1;
    let rest = &message[start..];
    let end = rest.find('`')?;
    Some(&rest[..end])
}

fn find_token_in_line(
    cst: &Cst,
    line: usize,
    needle: &str,
    ignore_case: bool,
) -> Option<SourceSpan> {
    let span = cst.line_index().line_content_span(line)?;
    let source = cst.source();
    for token in cst.tokens_in(span) {
        if !token.kind.is_significant() {
            continue;
        }
        let text = token.text(source);
        let matched = if ignore_case {
            text.eq_ignore_ascii_case(needle)
        } else {
            text == needle
        };
        if matched {
            return Some(token.span);
        }
        if token.kind == TokenKind::Label {
            let without_colon = text.strip_suffix(':').unwrap_or(text);
            let matched_label = if ignore_case {
                without_colon.eq_ignore_ascii_case(needle)
            } else {
                without_colon == needle
            };
            if matched_label {
                return Some(token.span);
            }
        }
    }
    None
}

fn line_significant_span(cst: &Cst, line: usize) -> SourceSpan {
    let line_span = cst
        .line_index()
        .line_content_span(line)
        .unwrap_or_else(|| SourceSpan::empty(cst.source().len()));
    let mut first: Option<usize> = None;
    let mut last: Option<usize> = None;
    for token in cst.tokens_in(line_span) {
        if token.kind.is_significant() {
            first = Some(first.map_or(token.span.start, |value| value.min(token.span.start)));
            last = Some(last.map_or(token.span.end, |value| value.max(token.span.end)));
        }
    }
    match (first, last) {
        (Some(start), Some(end)) => SourceSpan::new(start, end),
        _ => line_span,
    }
}

fn promoter_condition_span(
    cst: &Cst,
    map: &SourceMap,
    gene: usize,
    condition: usize,
) -> Option<SourceSpan> {
    let gene_info = map.genes().get(gene)?;
    for descendant in cst.descendants(gene_info.node_index) {
        let node = cst.node(descendant)?;
        if node.kind == CstNodeKind::Promoter {
            let spans = cst.promoter_condition_spans(descendant);
            if let Some(span) = spans.get(condition) {
                return Some(*span);
            }
        }
    }
    None
}

fn node_head_is(cst: &Cst, index: usize, keyword: &str) -> bool {
    cst.node_text(index)
        .and_then(|text| text.split_whitespace().next())
        .is_some_and(|head| head.eq_ignore_ascii_case(keyword))
}

fn find_node_with_head(cst: &Cst, kind: CstNodeKind, keyword: &str) -> Option<SourceSpan> {
    cst.nodes_of_kind(kind)
        .find(|(index, _)| node_head_is(cst, *index, keyword))
        .map(|(_, node)| node.span)
}

fn genome_error_span(cst: &Cst, map: &SourceMap, error: &GenomeError) -> SourceSpan {
    match error {
        GenomeError::EmptyGene { gene } => map.gene_span(*gene).unwrap_or_else(|| whole_span(cst)),
        GenomeError::InvalidGeneName { gene, .. } => {
            gene_header_name_span(cst, map, *gene).unwrap_or_else(|| whole_span(cst))
        }
        GenomeError::NegativeExpressionCost(_) => {
            find_node_with_head(cst, CstNodeKind::Attribute, "COST")
                .unwrap_or_else(|| whole_span(cst))
        }
        GenomeError::NoncodingTooLarge { .. } => {
            find_node_with_head(cst, CstNodeKind::Directive, "NONCODING")
                .unwrap_or_else(|| whole_span(cst))
        }
        GenomeError::TooManyPromoterConditions { .. } => cst
            .nodes_of_kind(CstNodeKind::Promoter)
            .next()
            .map(|(_, node)| node.span)
            .unwrap_or_else(|| whole_span(cst)),
        #[allow(unreachable_patterns)]
        _ => whole_span(cst),
    }
}

fn gene_header_name_span(cst: &Cst, map: &SourceMap, gene: usize) -> Option<SourceSpan> {
    let gene_span = map.gene_span(gene)?;
    let header = cst
        .nodes_of_kind(CstNodeKind::GeneHeader)
        .find(|(_, node)| node.span.start == gene_span.start)?
        .1;
    let mut significant = cst
        .tokens_in(header.span)
        .filter(|token| token.kind.is_significant());
    let _gene_keyword = significant.next()?;
    let name = significant.next()?;
    Some(name.span)
}
