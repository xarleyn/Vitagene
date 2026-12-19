//! Live diagnostics, quick fixes and structural/runtime problem separation
//! (VIT-129).
//!
//! - [`DiagnosticsEngine`] / [`LiveDiagnostics`] debounce validation against
//!   caller-driven time and document revisions using the incremental parser.
//! - [`DiagnosticsSnapshot`] keeps structural errors and runtime warnings in
//!   separate buckets with explicit counts and stale/pending flags.
//! - [`QuickFix`] / [`QuickFixProvider`] generate guard-verified, typed edits
//!   for structural/syntax problems only; [`apply_quick_fix`] applies them as
//!   one atomic undo transaction.
//!
//! The module is headless and deterministic: no filesystem, network, GPUI,
//! `unsafe`, floating point, RNG or system clock access.

#[path = "quickfix/engine.rs"]
mod engine;
#[path = "quickfix/fixes.rs"]
mod fixes;

pub use engine::{
    DEFAULT_DIAGNOSTICS_DEBOUNCE, DiagnosticCategory, DiagnosticsConfig, DiagnosticsEngine,
    DiagnosticsSnapshot, LiveDiagnostics, diagnostic_category,
};
pub use fixes::{
    MAX_MNEMONIC_EDIT_DISTANCE, QuickFix, QuickFixConfidence, QuickFixError, QuickFixKind,
    QuickFixProvider, QuickFixSafety, QuickFixTarget, TextEdit, apply_quick_fix, quick_fixes,
    quick_fixes_at, quick_fixes_for_diagnostic, quick_fixes_for_document, quick_fixes_for_source,
    quick_fixes_in_range,
};
