//! Diagnostics types and the validation adapter boundary.

use crate::syntax::SourceSpan;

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

/// One editor diagnostic with a source span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Error, warning or informational severity.
    pub severity: DiagnosticSeverity,
    /// Source byte range the diagnostic refers to.
    pub span: SourceSpan,
    /// Deterministic human-readable message.
    pub message: String,
}

impl Diagnostic {
    /// Construct a diagnostic.
    pub fn new(severity: DiagnosticSeverity, span: SourceSpan, message: impl Into<String>) -> Self {
        Self {
            severity,
            span,
            message: message.into(),
        }
    }
}

/// Validate assembly source through the public `vitagene-genome-lab` API.
///
/// This minimal adapter keeps structural errors and runtime-risk warnings
/// distinct; VIT-124 maps [`vitagene_genome_lab::ValidationIssue`] kinds to
/// source spans and [`Diagnostic`] values.
pub fn validate_assembly(source: &str) -> vitagene_genome_lab::ValidationReport {
    vitagene_genome_lab::validate_source(source)
}
