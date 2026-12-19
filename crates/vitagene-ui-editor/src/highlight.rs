//! Token classification and display-oriented styled spans.

use std::ops::Range;

use vitagene_genome::{Opcode, OpcodeCategory, REGISTER_COUNT};
use vitagene_genome_editor::{SourceSpan, TokenKind};

/// Semantic highlighting category of a syntax token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HighlightKind {
    /// Line or trailing comment (`;` or `//`).
    Comment,
    /// Assembly keyword (`GENE`, `END`, `WHEN`, `AND`, ...).
    Keyword,
    /// Top-level directive (`CONST`, `NONCODING`, `MUTATOR`, `.word`).
    Directive,
    /// ISA v1 mnemonic colored by its [`OpcodeCategory`].
    Mnemonic(OpcodeCategory),
    /// Register `R0..R15`.
    Register,
    /// Named input/output channel.
    Channel,
    /// Named scan channel.
    ScanChannel,
    /// Numeric or Q16.16 literal.
    Number,
    /// Label definition including `:`.
    Label,
    /// Promoter gene reference `ACTIVE:<index>`.
    GeneActive,
    /// Generic identifier (gene name, label reference, ...).
    Identifier,
    /// Punctuation and delimiters.
    Punctuation,
    /// Promoter comparator.
    Comparator,
    /// Unknown or invalid token.
    Unknown,
}

/// One highlighted span in expanded display text coordinates.
///
/// `line` is zero-based. `range` is a UTF-8 byte range inside the tab-expanded
/// line text (the text the viewport shapes and paints). `source_range` is the
/// original byte range in the normalized source, allowing diagnostics and
/// selection mapping to stay in editor-core byte offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyledSpan {
    /// Zero-based logical line index.
    pub line: usize,
    /// Byte range in the tab-expanded display line.
    pub range: Range<usize>,
    /// Original source byte range of the token.
    pub source_range: SourceSpan,
    /// Highlight kind resolved for the token.
    pub kind: HighlightKind,
}

/// Classify a lexer token as a [`HighlightKind`].
///
/// Whitespace, newline and EOF tokens return `None`; they are painted with
/// the theme's default foreground. Mnemonics are resolved through the public
/// `vitagene-genome` ISA API, never through a local opcode table.
pub fn classify_token(kind: TokenKind, text: &str) -> Option<HighlightKind> {
    match kind {
        TokenKind::Whitespace | TokenKind::Newline | TokenKind::Eof => None,
        TokenKind::Comment => Some(HighlightKind::Comment),
        TokenKind::Directive => Some(HighlightKind::Directive),
        TokenKind::Keyword => {
            if is_directive_keyword(text) {
                Some(HighlightKind::Directive)
            } else {
                Some(HighlightKind::Keyword)
            }
        }
        TokenKind::Mnemonic => Some(
            Opcode::from_mnemonic(text)
                .map(|opcode| HighlightKind::Mnemonic(opcode.descriptor().category))
                .unwrap_or(HighlightKind::Unknown),
        ),
        TokenKind::Register => {
            if is_valid_register(text) {
                Some(HighlightKind::Register)
            } else {
                Some(HighlightKind::Unknown)
            }
        }
        TokenKind::Channel => Some(HighlightKind::Channel),
        TokenKind::ScanChannel => Some(HighlightKind::ScanChannel),
        TokenKind::Number => Some(HighlightKind::Number),
        TokenKind::Label => Some(HighlightKind::Label),
        TokenKind::GeneActive => Some(HighlightKind::GeneActive),
        TokenKind::Identifier => Some(HighlightKind::Identifier),
        TokenKind::Punctuation => Some(HighlightKind::Punctuation),
        TokenKind::Comparator => Some(HighlightKind::Comparator),
        TokenKind::Unknown => Some(HighlightKind::Unknown),
    }
}

fn is_directive_keyword(text: &str) -> bool {
    matches!(
        text.to_ascii_uppercase().as_str(),
        "CONST" | "NONCODING" | "MUTATOR" | "WORD"
    )
}

fn is_valid_register(text: &str) -> bool {
    let mut chars = text.chars();
    let Some('R' | 'r') = chars.next() else {
        return false;
    };
    let digits = chars.as_str();
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    digits
        .parse::<u32>()
        .is_ok_and(|index| index < REGISTER_COUNT as u32)
}
