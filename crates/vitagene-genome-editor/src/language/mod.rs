//! Language-service layer (VIT-124): diagnostics, completion, hover and
//! formatting.

pub mod completion;
pub mod diagnostics;
pub mod formatter;
pub mod hover;
pub mod quick_fixes;

pub use completion::{CompletionItem, CompletionProvider, opcode_instruction_template};
pub use diagnostics::{Diagnostic, DiagnosticSeverity, validate_assembly};
pub use formatter::{FormatError, Formatter};
pub use hover::{Hover, HoverProvider};
pub use quick_fixes::{
    DEFAULT_DIAGNOSTICS_DEBOUNCE, DiagnosticCategory, DiagnosticsConfig, DiagnosticsEngine,
    DiagnosticsSnapshot, LiveDiagnostics, MAX_MNEMONIC_EDIT_DISTANCE, QuickFix, QuickFixConfidence,
    QuickFixError, QuickFixKind, QuickFixProvider, QuickFixSafety, QuickFixTarget, TextEdit,
    apply_quick_fix, diagnostic_category, quick_fixes, quick_fixes_at, quick_fixes_for_diagnostic,
    quick_fixes_for_document, quick_fixes_for_source, quick_fixes_in_range,
};
