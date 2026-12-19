//! Assembly lexer boundary.

use super::token::Token;

/// Assembly lexer placeholder.
///
/// VIT-124 replaces the empty [`Lexer::tokenize`] result with a real lexer
/// while keeping the source-borrowing constructor contract stable.
#[derive(Debug, Clone, Copy)]
pub struct Lexer<'a> {
    source: &'a str,
}

impl<'a> Lexer<'a> {
    /// Create a lexer over `source`.
    pub const fn new(source: &'a str) -> Self {
        Self { source }
    }

    /// Source text passed to the lexer.
    pub const fn source(&self) -> &'a str {
        self.source
    }

    /// Tokenize the source.
    ///
    /// Scaffold: returns no tokens until the VIT-124 language service lands.
    pub fn tokenize(&self) -> Vec<Token> {
        Vec::new()
    }
}
