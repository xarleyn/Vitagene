//! Bracket matching for the assembly grammar.
//!
//! ISA v1 assembly uses only square brackets in operands (`LOAD Rd, POOL[idx]`
//! and `STORE Rsrc, [Rbase + off]`); parentheses and braces are not part of
//! the grammar and are therefore not paired. Brackets inside `;` or `//`
//! comments are ignored via the lossless lexer token stream.

use crate::syntax::{Lexer, SourceSpan, TokenKind};

/// Opening bracket accepted by the assembly grammar.
pub const OPEN_BRACKET: char = '[';
/// Closing bracket accepted by the assembly grammar.
pub const CLOSE_BRACKET: char = ']';

/// A matched bracket pair with one-byte spans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BracketMatch {
    /// Span of the opening bracket.
    pub open: SourceSpan,
    /// Span of the matching closing bracket.
    pub close: SourceSpan,
}

impl BracketMatch {
    /// Highlight ranges for both brackets.
    pub const fn highlight_spans(self) -> [SourceSpan; 2] {
        [self.open, self.close]
    }
}

fn bracket_positions(source: &str) -> Vec<(usize, char)> {
    let mut positions = Vec::new();
    for token in Lexer::new(source).tokenize() {
        if token.kind == TokenKind::Comment {
            continue;
        }
        for (relative, ch) in token.text(source).char_indices() {
            if ch == OPEN_BRACKET || ch == CLOSE_BRACKET {
                positions.push((token.span.start + relative, ch));
            }
        }
    }
    positions
}

fn bracket_target_index(positions: &[(usize, char)], offset: usize) -> Option<usize> {
    if let Some(index) = positions.iter().position(|(pos, _)| *pos == offset) {
        return Some(index);
    }
    if offset > 0 {
        return positions.iter().position(|(pos, _)| *pos == offset - 1);
    }
    None
}

/// Bracket character at `offset` (or immediately before it) with its span.
pub fn bracket_at_offset(source: &str, offset: usize) -> Option<(char, SourceSpan)> {
    let positions = bracket_positions(source);
    let index = bracket_target_index(&positions, offset)?;
    let (position, ch) = positions[index];
    Some((ch, SourceSpan::new(position, position + ch.len_utf8())))
}

/// Find the matching bracket for the bracket at `offset` (preferring a bracket
/// at `offset`, then at `offset - 1`). Returns `None` for non-brackets,
/// unbalanced brackets and brackets inside comments.
pub fn matching_bracket(source: &str, offset: usize) -> Option<BracketMatch> {
    let positions = bracket_positions(source);
    let target_index = bracket_target_index(&positions, offset)?;
    let (target_pos, target_char) = positions[target_index];
    if target_char == OPEN_BRACKET {
        let mut depth = 1usize;
        for &(pos, ch) in &positions[target_index + 1..] {
            match ch {
                OPEN_BRACKET => depth += 1,
                CLOSE_BRACKET => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(BracketMatch {
                            open: SourceSpan::new(target_pos, target_pos + 1),
                            close: SourceSpan::new(pos, pos + 1),
                        });
                    }
                }
                _ => {}
            }
        }
        None
    } else {
        let mut depth = 1usize;
        for &(pos, ch) in positions[..target_index].iter().rev() {
            match ch {
                CLOSE_BRACKET => depth += 1,
                OPEN_BRACKET => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(BracketMatch {
                            open: SourceSpan::new(pos, pos + 1),
                            close: SourceSpan::new(target_pos, target_pos + 1),
                        });
                    }
                }
                _ => {}
            }
        }
        None
    }
}

/// Highlight spans for a bracket match at `offset` (empty when unmatched).
pub fn bracket_highlight_spans(source: &str, offset: usize) -> Vec<SourceSpan> {
    matching_bracket(source, offset)
        .map(|matched| matched.highlight_spans().to_vec())
        .unwrap_or_default()
}

fn bracket_pairs_and_unmatched(source: &str) -> (Vec<BracketMatch>, Vec<SourceSpan>) {
    let positions = bracket_positions(source);
    let mut stack: Vec<usize> = Vec::new();
    let mut pairs = Vec::new();
    let mut unmatched = Vec::new();
    for (pos, ch) in positions {
        if ch == OPEN_BRACKET {
            stack.push(pos);
        } else if let Some(open) = stack.pop() {
            pairs.push(BracketMatch {
                open: SourceSpan::new(open, open + 1),
                close: SourceSpan::new(pos, pos + 1),
            });
        } else {
            unmatched.push(SourceSpan::new(pos, pos + 1));
        }
    }
    for open in stack {
        unmatched.push(SourceSpan::new(open, open + 1));
    }
    pairs.sort_by_key(|pair| (pair.open.start, pair.close.start));
    unmatched.sort_by_key(|span| span.start);
    (pairs, unmatched)
}

/// All matched bracket pairs in source order.
pub fn bracket_pairs(source: &str) -> Vec<BracketMatch> {
    bracket_pairs_and_unmatched(source).0
}

/// Spans of unbalanced brackets in source order.
pub fn unmatched_brackets(source: &str) -> Vec<SourceSpan> {
    bracket_pairs_and_unmatched(source).1
}
