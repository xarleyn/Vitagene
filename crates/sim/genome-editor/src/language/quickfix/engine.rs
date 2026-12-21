//! Debounced live diagnostics engine bound to document revisions.
//!
//! Time is caller-driven (`Duration` deltas, no system clock), so validation
//! scheduling is deterministic and headless-testable. The engine never mutates
//! the editor document or the simulation world.

use std::time::Duration;

use crate::document::EditorDocument;
use crate::language::diagnostics::{
    Diagnostic, DiagnosticSeverity, syntax_diagnostics, validate_assembly,
};
use crate::syntax::IncrementalParser;

/// Default debounce interval before a pending edit is validated.
pub const DEFAULT_DIAGNOSTICS_DEBOUNCE: Duration = Duration::from_millis(150);

/// Category used to keep structural errors and runtime warnings separate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DiagnosticCategory {
    /// Syntax / assembler / structural validation error (document is invalid).
    Structural,
    /// Validation report runtime-risk warning (document stays structurally valid).
    Runtime,
    /// Informational editor diagnostic (not produced by validation).
    Informational,
}

impl DiagnosticCategory {
    /// Stable machine-readable category name.
    pub const fn as_str(self) -> &'static str {
        match self {
            DiagnosticCategory::Structural => "structural",
            DiagnosticCategory::Runtime => "runtime",
            DiagnosticCategory::Informational => "informational",
        }
    }
}

/// Classify a diagnostic into the structural/runtime/informational split.
pub fn diagnostic_category(diagnostic: &Diagnostic) -> DiagnosticCategory {
    match diagnostic.severity {
        DiagnosticSeverity::Error => DiagnosticCategory::Structural,
        DiagnosticSeverity::Warning => DiagnosticCategory::Runtime,
        DiagnosticSeverity::Info => DiagnosticCategory::Informational,
    }
}

/// Configuration for [`DiagnosticsEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagnosticsConfig {
    /// Debounce interval after the latest observed change.
    pub debounce: Duration,
}

impl Default for DiagnosticsConfig {
    fn default() -> Self {
        Self {
            debounce: DEFAULT_DIAGNOSTICS_DEBOUNCE,
        }
    }
}

/// Immutable validation snapshot with separated structural and runtime buckets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticsSnapshot {
    /// Document revision this snapshot was validated against.
    pub revision: u64,
    /// Structural syntax/assembler/validation errors (never mixed with runtime).
    pub structural_errors: Vec<Diagnostic>,
    /// Runtime-risk warnings from `ValidationReport` (document may still be valid).
    pub runtime_warnings: Vec<Diagnostic>,
    /// Informational diagnostics.
    pub informational: Vec<Diagnostic>,
    /// True when the observed document changed after this snapshot was produced.
    pub is_stale: bool,
    /// Alias of [`DiagnosticsSnapshot::is_stale`] for dirty-state callers.
    pub is_dirty: bool,
    /// True while a debounced validation is scheduled and not yet flushed.
    pub pending: bool,
}

impl Default for DiagnosticsSnapshot {
    fn default() -> Self {
        Self::empty()
    }
}

impl DiagnosticsSnapshot {
    /// Empty snapshot at revision `0`.
    pub fn empty() -> Self {
        Self {
            revision: 0,
            structural_errors: Vec::new(),
            runtime_warnings: Vec::new(),
            informational: Vec::new(),
            is_stale: false,
            is_dirty: false,
            pending: false,
        }
    }

    /// Number of structural errors.
    pub fn structural_count(&self) -> usize {
        self.structural_errors.len()
    }

    /// Number of runtime warnings.
    pub fn runtime_warning_count(&self) -> usize {
        self.runtime_warnings.len()
    }

    /// Number of informational diagnostics.
    pub fn informational_count(&self) -> usize {
        self.informational.len()
    }

    /// Total number of diagnostics across all categories.
    pub fn total_count(&self) -> usize {
        self.structural_errors.len() + self.runtime_warnings.len() + self.informational.len()
    }

    /// True when the structural part is valid (no structural errors).
    pub fn is_valid(&self) -> bool {
        self.structural_errors.is_empty()
    }

    /// True when at least one structural error exists.
    pub fn has_errors(&self) -> bool {
        !self.structural_errors.is_empty()
    }

    /// True when at least one runtime warning exists.
    pub fn has_runtime_warnings(&self) -> bool {
        !self.runtime_warnings.is_empty()
    }

    /// Structural errors, then runtime warnings, then informational entries.
    pub fn all_diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.structural_errors
            .iter()
            .chain(self.runtime_warnings.iter())
            .chain(self.informational.iter())
    }

    /// All diagnostics carrying their explicit category.
    pub fn categorized(&self) -> Vec<(DiagnosticCategory, &Diagnostic)> {
        self.structural_errors
            .iter()
            .map(|diagnostic| (DiagnosticCategory::Structural, diagnostic))
            .chain(
                self.runtime_warnings
                    .iter()
                    .map(|diagnostic| (DiagnosticCategory::Runtime, diagnostic)),
            )
            .chain(
                self.informational
                    .iter()
                    .map(|diagnostic| (DiagnosticCategory::Informational, diagnostic)),
            )
            .collect()
    }
}

/// Debounced validation engine that revalidates observed document revisions.
#[derive(Debug, Clone)]
pub struct DiagnosticsEngine {
    debounce: Duration,
    now: Duration,
    parser: IncrementalParser,
    observed_source: String,
    observed_revision: u64,
    validated_revision: u64,
    pending: bool,
    due_at: Option<Duration>,
    snapshot: DiagnosticsSnapshot,
}

impl Default for DiagnosticsEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagnosticsEngine {
    /// Create an engine with the default debounce interval and empty snapshot.
    pub fn new() -> Self {
        Self::with_config(DiagnosticsConfig::default())
    }

    /// Create an engine with an explicit debounce interval.
    pub fn with_debounce(debounce: Duration) -> Self {
        Self::with_config(DiagnosticsConfig { debounce })
    }

    /// Create an engine from a configuration.
    pub fn with_config(config: DiagnosticsConfig) -> Self {
        Self {
            debounce: config.debounce,
            now: Duration::ZERO,
            parser: IncrementalParser::new(""),
            observed_source: String::new(),
            observed_revision: 0,
            validated_revision: 0,
            pending: false,
            due_at: None,
            snapshot: DiagnosticsSnapshot::empty(),
        }
    }

    /// Current debounce interval.
    pub fn debounce(&self) -> Duration {
        self.debounce
    }

    /// Update the debounce interval; a pending deadline is restarted from now.
    pub fn set_debounce(&mut self, debounce: Duration) {
        self.debounce = debounce;
        if self.pending {
            self.due_at = Some(self.now.saturating_add(debounce));
        }
    }

    /// Current engine clock (caller-driven, starts at zero).
    pub fn now(&self) -> Duration {
        self.now
    }

    /// True while a debounced validation is scheduled.
    pub fn is_pending(&self) -> bool {
        self.pending
    }

    /// True when the observed state is newer than the last snapshot.
    pub fn is_stale(&self) -> bool {
        self.observed_revision != self.validated_revision
            || self.parser.source() != self.observed_source
    }

    /// Latest snapshot with up-to-date stale/dirty/pending flags.
    pub fn snapshot(&self) -> &DiagnosticsSnapshot {
        &self.snapshot
    }

    /// Structural errors from the latest snapshot.
    pub fn structural_errors(&self) -> &[Diagnostic] {
        &self.snapshot.structural_errors
    }

    /// Runtime warnings from the latest snapshot.
    pub fn runtime_warnings(&self) -> &[Diagnostic] {
        &self.snapshot.runtime_warnings
    }

    /// Informational diagnostics from the latest snapshot.
    pub fn informational(&self) -> &[Diagnostic] {
        &self.snapshot.informational
    }

    /// Observe document source and revision; changes restart the debounce.
    ///
    /// Returns `true` when the observed state changed and a validation became
    /// pending. The document and world are not touched.
    pub fn observe(&mut self, source: &str, revision: u64) -> bool {
        if revision == self.observed_revision && source == self.observed_source {
            return false;
        }
        self.observed_source.clear();
        self.observed_source.push_str(source);
        self.observed_revision = revision;
        self.pending = true;
        self.due_at = Some(self.now.saturating_add(self.debounce));
        self.refresh_flags();
        true
    }

    /// Observe an [`EditorDocument`] source and revision.
    pub fn observe_document(&mut self, document: &EditorDocument) -> bool {
        self.observe(document.source(), document.revision())
    }

    /// Advance the engine clock by `elapsed` and validate when the deadline is
    /// reached. Returns `true` when a validation ran.
    pub fn tick(&mut self, elapsed: Duration) -> bool {
        self.advance_to(self.now.saturating_add(elapsed))
    }

    /// Advance to an absolute caller clock value; validates when due.
    pub fn advance_to(&mut self, now: Duration) -> bool {
        if now > self.now {
            self.now = now;
        }
        let due = self.pending && self.due_at.is_some_and(|due| self.now >= due);
        if due {
            self.pending = false;
            self.due_at = None;
            self.validate_observed();
            true
        } else {
            false
        }
    }

    /// Cancel a scheduled debounce without discarding the last snapshot.
    ///
    /// The snapshot remains marked stale if the observed state is newer.
    pub fn cancel(&mut self) -> bool {
        let was_pending = self.pending;
        self.pending = false;
        self.due_at = None;
        self.refresh_flags();
        was_pending
    }

    /// Validate the observed state immediately, cancelling any debounce.
    pub fn flush(&mut self) -> &DiagnosticsSnapshot {
        self.pending = false;
        self.due_at = None;
        self.validate_observed();
        &self.snapshot
    }

    /// Replace the observed state and validate immediately.
    pub fn validate_now(&mut self, source: &str, revision: u64) -> &DiagnosticsSnapshot {
        self.observed_source.clear();
        self.observed_source.push_str(source);
        self.observed_revision = revision;
        self.pending = false;
        self.due_at = None;
        self.validate_observed();
        &self.snapshot
    }

    /// Validate an [`EditorDocument`] immediately.
    pub fn validate_document(&mut self, document: &EditorDocument) -> &DiagnosticsSnapshot {
        self.validate_now(document.source(), document.revision())
    }

    fn validate_observed(&mut self) {
        self.sync_parser();
        let syntax = syntax_diagnostics(self.parser.cst());
        let validation = validate_assembly(&self.observed_source);
        let mut structural_errors = Vec::new();
        let mut runtime_warnings = Vec::new();
        let mut informational = Vec::new();
        for diagnostic in syntax.into_iter().chain(validation.diagnostics) {
            match diagnostic_category(&diagnostic) {
                DiagnosticCategory::Structural => structural_errors.push(diagnostic),
                DiagnosticCategory::Runtime => runtime_warnings.push(diagnostic),
                DiagnosticCategory::Informational => informational.push(diagnostic),
            }
        }
        self.validated_revision = self.observed_revision;
        self.snapshot = DiagnosticsSnapshot {
            revision: self.validated_revision,
            structural_errors,
            runtime_warnings,
            informational,
            is_stale: false,
            is_dirty: false,
            pending: false,
        };
        self.refresh_flags();
    }

    fn refresh_flags(&mut self) {
        let stale = self.is_stale();
        self.snapshot.is_stale = stale;
        self.snapshot.is_dirty = stale;
        self.snapshot.pending = self.pending;
    }

    fn sync_parser(&mut self) {
        let target = self.observed_source.clone();
        if self.parser.source() == target {
            return;
        }
        let old = self.parser.source().to_string();
        let (start, old_end, new_end) = diff_bounds(&old, &target);
        let replacement = &target[start..new_end];
        if self.parser.apply_edit(start, old_end, replacement).is_err() {
            self.parser = IncrementalParser::new(target);
        }
    }
}

/// Alias describing the live (debounced) diagnostics role of the engine.
pub type LiveDiagnostics = DiagnosticsEngine;

/// Compute a minimal single edit converting `old` into `new`.
fn diff_bounds(old: &str, new: &str) -> (usize, usize, usize) {
    let old_bytes = old.as_bytes();
    let new_bytes = new.as_bytes();
    let max_prefix = old_bytes.len().min(new_bytes.len());
    let mut prefix = 0usize;
    while prefix < max_prefix && old_bytes[prefix] == new_bytes[prefix] {
        prefix += 1;
    }
    while prefix > 0 && (!old.is_char_boundary(prefix) || !new.is_char_boundary(prefix)) {
        prefix -= 1;
    }
    let max_suffix = (old_bytes.len() - prefix).min(new_bytes.len() - prefix);
    let mut suffix = 0usize;
    while suffix < max_suffix
        && old_bytes[old_bytes.len() - 1 - suffix] == new_bytes[new_bytes.len() - 1 - suffix]
    {
        suffix += 1;
    }
    while suffix > 0
        && (!old.is_char_boundary(old_bytes.len() - suffix)
            || !new.is_char_boundary(new_bytes.len() - suffix))
    {
        suffix -= 1;
    }
    (prefix, old_bytes.len() - suffix, new_bytes.len() - suffix)
}
