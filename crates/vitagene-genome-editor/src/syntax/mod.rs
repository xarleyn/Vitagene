//! Assembly syntax layer: tokens, source spans, CST and parser boundary.
//!
//! The layer is intentionally a scaffold in VIT-123. VIT-124 replaces the
//! placeholder lexer/parser with a real span-preserving implementation built
//! on the public `vitagene-genome` assembly API.

pub mod cst;
pub mod lexer;
pub mod parser;
pub mod token;

pub use cst::{Cst, CstNode, CstNodeKind};
pub use lexer::Lexer;
pub use parser::Parser;
pub use token::{SourceSpan, Token, TokenKind};
