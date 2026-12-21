//! Headless core of the Vitagene genome editor.
//!
//! The crate is the single source of truth for editor-side assembly syntax,
//! CST, text buffer/selection/history, language features and document/edit
//! APIs (see `docs/adr/0015-genome-editor-core-crates.md`).
//!
//! Boundaries:
//! - depends only on public APIs of `vitagene-genome` and
//!   `vitagene-genome-lab`;
//! - no `gpui`/UI/GPU, filesystem, network, `unsafe`, `f32`/`f64`;
//! - no world state, RNG, protocol, persistence or scheduler access;
//! - deterministic integer-only data structures.
//!
//! This is a compile-ready scaffold for VIT-124 (language service),
//! VIT-125 (editing core) and VIT-126+ (UI/IntelliSense wiring). The existing
//! desktop editor is not replaced until those migrations land.
#![forbid(unsafe_code)]

pub mod buffer;
pub mod document;
pub mod explorer;
pub mod language;
pub mod navigation;
pub mod syntax;

pub use buffer::{EditHistory, Selection, TextBuffer, TextChange};
pub use document::EditorDocument;
pub use explorer::{
    AssemblyRow, AssemblyRowKind, BitField, BitFieldKind, DecodedWord, ExplorerDocument,
    ExplorerError, ExplorerGene, ExplorerSelection, ExplorerView, InstructionId, NumberFormat,
    PatchResult, PatchWarning, RawWordRow, SelectionFlags, ViewStatus, WordSource, WordWarning,
    apply_patch_result, decode_word, decode_word_at, format_field_binary, format_field_hex,
    format_word_hex, parse_field_literal, parse_word_literal,
};
pub use language::{
    CompletionItem, CompletionProvider, DEFAULT_DIAGNOSTICS_DEBOUNCE, Diagnostic,
    DiagnosticCategory, DiagnosticSeverity, DiagnosticsConfig, DiagnosticsEngine,
    DiagnosticsSnapshot, FormatError, Formatter, Hover, HoverProvider, LiveDiagnostics,
    MAX_MNEMONIC_EDIT_DISTANCE, QuickFix, QuickFixConfidence, QuickFixError, QuickFixKind,
    QuickFixProvider, QuickFixSafety, QuickFixTarget, TextEdit, apply_quick_fix,
    diagnostic_category, opcode_instruction_template, quick_fixes, quick_fixes_at,
    quick_fixes_for_diagnostic, quick_fixes_for_document, quick_fixes_for_source,
    quick_fixes_in_range, validate_assembly,
};
pub use navigation::{
    BracketMatch, FindMatch, FindOptions, FoldId, FoldKind, FoldRange, FoldVisibleLine,
    FoldingModel, GoToError, GoToTarget, OutlineFilter, OutlineModel, OutlineRow, OutlineSymbol,
    OutlineSymbolKind, OutlineTarget, ReplaceResult, ResolvedGoTo, find_matches, goto_line,
    matching_bracket, parse_goto_input, replace_all, replace_current,
};
pub use syntax::{Cst, CstNode, CstNodeKind, Lexer, Parser, SourceSpan, Token, TokenKind};

/// ISA version whose assembly syntax the editor targets.
pub const fn isa_version() -> u16 {
    vitagene_genome::ISA_VERSION
}
