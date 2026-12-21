//! Assembly syntax layer: tokens, source spans, lossless lexer, CST, parser
//! boundary, incremental reparsing and source↔compiled word mapping.
//!
//! The layer is headless and deterministic. All spans are UTF-8 byte ranges;
//! [`LineIndex`] derives 1-based line/column positions and UTF-16 offsets.

pub mod cst;
pub mod incremental;
pub mod lexer;
pub mod line_index;
pub mod mapping;
pub mod parser;
pub mod token;

pub use cst::{Cst, CstNode, CstNodeKind, InstructionInfo, ParseError, SyntaxErrorCode};
pub use incremental::{EditError, IncrementalParser};
pub use lexer::Lexer;
pub use line_index::{LineIndex, Position};
pub use mapping::{GeneMapInfo, InstructionMapEntry, SourceMap};
pub use parser::Parser;
pub use token::{SourceSpan, Token, TokenKind};
