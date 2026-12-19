//! Source spans and token types for assembly text.

/// Half-open byte range within an assembly source string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SourceSpan {
    /// Inclusive start byte offset.
    pub start: usize,
    /// Exclusive end byte offset.
    pub end: usize,
}

impl SourceSpan {
    /// Construct a span from raw byte offsets.
    ///
    /// Inverted ranges are tolerated by the value type and rejected by edit
    /// operations once those are implemented in VIT-125.
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// Empty span at a byte offset.
    pub const fn empty(offset: usize) -> Self {
        Self {
            start: offset,
            end: offset,
        }
    }

    /// Length in bytes (`0` for an empty or inverted range).
    pub const fn len(self) -> usize {
        self.end.saturating_sub(self.start)
    }

    /// True when the span has no bytes.
    pub const fn is_empty(self) -> bool {
        self.start >= self.end
    }

    /// True when `offset` lies in `[start, end)`.
    pub const fn contains(self, offset: usize) -> bool {
        self.start <= offset && offset < self.end
    }

    /// True when `offset` lies in `[start, end]`.
    ///
    /// Useful for empty spans (carets, missing-END diagnostics), where
    /// [`SourceSpan::contains`] is always false.
    pub const fn contains_inclusive(self, offset: usize) -> bool {
        self.start <= offset && offset <= self.end
    }

    /// Smallest span covering both `self` and `other`.
    pub const fn cover(self, other: Self) -> Self {
        let start = if self.start <= other.start {
            self.start
        } else {
            other.start
        };
        let end = if self.end >= other.end {
            self.end
        } else {
            other.end
        };
        Self { start, end }
    }

    /// True when `other` is fully contained in `self`.
    pub const fn contains_span(self, other: Self) -> bool {
        self.start <= other.start && other.end <= self.end
    }
}

impl From<SourceSpan> for std::ops::Range<usize> {
    fn from(span: SourceSpan) -> Self {
        span.start..span.end
    }
}

/// Lexical category of one assembly source token.
///
/// The lexer is lossless: every byte of the source belongs to exactly one
/// token (the only empty token is the final [`TokenKind::Eof`]). Token kinds
/// are lexical hints; the grammar additionally resolves contextual aliases
/// such as `AND`/`OR` (both ISA mnemonics and promoter joiners) through the
/// public `vitagene-genome` API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    /// Spaces and tabs.
    Whitespace,
    /// Line terminator (`\n`, `\r\n` or `\r`).
    Newline,
    /// `;` or `//` comment, excluding the line terminator.
    Comment,
    /// Gene name, label name (without colon) or generic identifier.
    Identifier,
    /// Register token `R0..R15` (out-of-range `Rn` is still classified here
    /// so the grammar can report it as an invalid register).
    Register,
    /// Numeric or Q16.16 literal.
    Number,
    /// Punctuation and delimiters (`,`, `[`, `]`, `->`, `:`, `#`, `+`, `-`).
    Punctuation,
    /// Unrecognized input that must be preserved verbatim.
    Unknown,
    /// Reserved assembly keyword (`GENE`, `END`, `CONST`, `WHEN`, ...).
    Keyword,
    /// Dot-prefixed directive such as `.word`.
    Directive,
    /// ISA v1 mnemonic (for example `HALT`, `ADD`, `SCAN`).
    Mnemonic,
    /// Named channel (`NUTRIENTS`, `ENERGY`, ...).
    Channel,
    /// Named scan channel (`NEAREST_DIST`, `DANGER`, ...).
    ScanChannel,
    /// Label definition including its trailing `:` (for example `Loop:`).
    Label,
    /// Promoter comparator (`<`, `<=`, `>`, `>=`, `==`, `!=`).
    Comparator,
    /// Promoter gene reference `ACTIVE:<index>`.
    GeneActive,
    /// Zero-width end-of-file sentinel at `source.len()`.
    Eof,
}

impl TokenKind {
    /// True for whitespace/newline/comment trivia.
    pub const fn is_trivia(self) -> bool {
        matches!(
            self,
            TokenKind::Whitespace | TokenKind::Newline | TokenKind::Comment
        )
    }

    /// True for tokens that can participate in grammar (excluding trivia and
    /// the EOF sentinel).
    pub const fn is_significant(self) -> bool {
        !self.is_trivia() && !matches!(self, TokenKind::Eof)
    }
}

/// Token produced by the assembly lexer.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Token {
    /// Lexical category.
    pub kind: TokenKind,
    /// Byte range in the source string.
    pub span: SourceSpan,
}

impl Token {
    /// Construct a token from its kind and source span.
    pub const fn new(kind: TokenKind, span: SourceSpan) -> Self {
        Self { kind, span }
    }

    /// Source text covered by the token.
    pub fn text<'a>(&self, source: &'a str) -> &'a str {
        source.get(self.span.start..self.span.end).unwrap_or("")
    }
}
