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
pub mod language;
pub mod syntax;

pub use buffer::{EditHistory, Selection, TextBuffer, TextChange};
pub use document::EditorDocument;
pub use language::{
    CompletionItem, CompletionProvider, Diagnostic, DiagnosticSeverity, FormatError, Formatter,
    Hover, HoverProvider, validate_assembly,
};
pub use syntax::{Cst, CstNode, CstNodeKind, Lexer, Parser, SourceSpan, Token, TokenKind};

/// ISA version whose assembly syntax the editor targets.
pub const fn isa_version() -> u16 {
    vitagene_genome::ISA_VERSION
}
