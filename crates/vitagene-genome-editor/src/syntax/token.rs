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
}

/// Lexical category of one assembly source token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    /// Spaces and tabs.
    Whitespace,
    /// Line terminator.
    Newline,
    /// `;` or `//` comment.
    Comment,
    /// Gene name, label, identifier or directive keyword.
    Identifier,
    /// Register token `R0..R15`.
    Register,
    /// Numeric or Q16.16 literal.
    Number,
    /// Punctuation and delimiters (`,`, `[`, `]`, `->`, `:`).
    Punctuation,
    /// Unrecognized input that must be preserved verbatim.
    Unknown,
}

/// Token produced by the assembly lexer.
#[derive(Debug, Clone, PartialEq, Eq)]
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
}
