//! Assembly parser boundary.

use super::cst::Cst;

/// Assembly parser placeholder.
///
/// VIT-124 implements span-preserving parsing and error recovery while keeping
/// [`Parser::parse`] as the entry point.
#[derive(Debug, Clone, Copy, Default)]
pub struct Parser;

impl Parser {
    /// Create a parser.
    pub const fn new() -> Self {
        Self
    }

    /// Parse assembly source into a CST.
    ///
    /// Scaffold: returns an empty tree until VIT-124 introduces spans and
    /// concrete syntax nodes.
    pub fn parse(&self, _source: &str) -> Cst {
        Cst::empty()
    }
}
