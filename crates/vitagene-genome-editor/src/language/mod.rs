//! Language-service layer (VIT-124): diagnostics, completion, hover and
//! formatting.

pub mod completion;
pub mod diagnostics;
pub mod formatter;
pub mod hover;

pub use completion::{CompletionItem, CompletionProvider};
pub use diagnostics::{Diagnostic, DiagnosticSeverity, validate_assembly};
pub use formatter::{FormatError, Formatter};
pub use hover::{Hover, HoverProvider};
