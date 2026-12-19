//! Lossless assembly lexer.
//!
//! Tokenization is linear in the source length. Every byte of the input is
//! covered by exactly one token; the only zero-length token is the trailing
//! [`TokenKind::Eof`] sentinel.

use vitagene_genome::{Channel, CompareOp, Opcode, ScanChannel};

use super::token::{SourceSpan, Token, TokenKind};

const LINE_COMMENT_SEMICOLON: u8 = b';';
const LINE_COMMENT_SLASH: u8 = b'/';
const ARROW: &str = "->";

/// Assembly lexer.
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

    /// Tokenize the source into a lossless token stream ending with an
    /// [`TokenKind::Eof`] sentinel of zero length.
    pub fn tokenize(&self) -> Vec<Token> {
        let mut tokens = Vec::new();
        self.tokenize_into(&mut tokens);
        tokens
    }

    /// Tokenize into an existing buffer.
    pub fn tokenize_into(&self, out: &mut Vec<Token>) {
        lex_range(self.source, 0, out);
        out.push(Token::new(
            TokenKind::Eof,
            SourceSpan::empty(self.source.len()),
        ));
    }
}

/// Lex a source fragment with `base` added to every byte offset.
///
/// The fragment may contain line terminators. It does not append an EOF
/// sentinel; callers that lex complete files use [`Lexer::tokenize`].
pub(crate) fn lex_range(source: &str, base: usize, out: &mut Vec<Token>) {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len {
        let byte = bytes[i];
        // Newlines first: CRLF is a single Newline token.
        if byte == b'\r' || byte == b'\n' {
            let width = if byte == b'\r' && i + 1 < len && bytes[i + 1] == b'\n' {
                2
            } else {
                1
            };
            out.push(Token::new(
                TokenKind::Newline,
                SourceSpan::new(base + i, base + i + width),
            ));
            i += width;
            continue;
        }
        let (ch, ch_len) = match source[i..].chars().next() {
            Some(ch) => (ch, ch.len_utf8()),
            None => break,
        };
        if ch.is_whitespace() {
            let start = i;
            i += ch_len;
            while i < len {
                let (next, next_len) = match source[i..].chars().next() {
                    Some(next) => (next, next.len_utf8()),
                    None => break,
                };
                if next == '\r' || next == '\n' || !next.is_whitespace() {
                    break;
                }
                i += next_len;
            }
            out.push(Token::new(
                TokenKind::Whitespace,
                SourceSpan::new(base + start, base + i),
            ));
            continue;
        }
        // Comments: `;` or `//` to end of line.
        if byte == LINE_COMMENT_SEMICOLON
            || (byte == LINE_COMMENT_SLASH && i + 1 < len && bytes[i + 1] == LINE_COMMENT_SLASH)
        {
            let start = i;
            i += if byte == LINE_COMMENT_SEMICOLON { 1 } else { 2 };
            while i < len && bytes[i] != b'\r' && bytes[i] != b'\n' {
                let (_, step) = match source[i..].chars().next() {
                    Some(next) => (next, next.len_utf8()),
                    None => break,
                };
                i += step;
            }
            out.push(Token::new(
                TokenKind::Comment,
                SourceSpan::new(base + start, base + i),
            ));
            continue;
        }
        // Arrow punctuation.
        if byte == b'-' && i + 1 < len && bytes[i + 1] == b'>' {
            out.push(Token::new(
                TokenKind::Punctuation,
                SourceSpan::new(base + i, base + i + ARROW.len()),
            ));
            i += ARROW.len();
            continue;
        }
        // Comparator symbols.
        if byte == b'<' || byte == b'>' || byte == b'=' || byte == b'!' {
            let start = i;
            let mut end = i + 1;
            if end < len && bytes[end] == b'=' {
                end += 1;
            }
            let candidate = &source[start..end];
            let kind = if CompareOp::from_symbol(candidate).is_some() {
                TokenKind::Comparator
            } else {
                TokenKind::Unknown
            };
            // Lone `=`/`!` borrow the next byte only when it forms a comparator.
            if kind == TokenKind::Unknown && end > start + 1 {
                end = start + 1;
            }
            out.push(Token::new(kind, SourceSpan::new(base + start, base + end)));
            i = end;
            continue;
        }
        if matches!(byte, b',' | b'[' | b']' | b'#' | b':' | b'+' | b'-' | b'.') {
            // Handle signed literals before treating `+`/`-`/`.` as punctuation.
            let sign_starts_number = matches!(byte, b'+' | b'-') && number_follows(bytes, i + 1);
            let dot_starts_number = byte == b'.' && number_follows(bytes, i + 1);
            let dot_starts_directive = byte == b'.'
                && i + 1 < len
                && source[i + 1..].chars().next().is_some_and(is_word_start);
            if sign_starts_number || dot_starts_number {
                let start = i;
                let end = scan_number_end(source, i);
                let text = &source[start..end];
                let kind = if is_valid_number_text(text) {
                    TokenKind::Number
                } else {
                    TokenKind::Unknown
                };
                out.push(Token::new(kind, SourceSpan::new(base + start, base + end)));
                i = end;
                continue;
            }
            if dot_starts_directive {
                let start = i;
                let mut end = i + 1;
                while end < len {
                    let (next, next_len) = match source[end..].chars().next() {
                        Some(next) => (next, next.len_utf8()),
                        None => break,
                    };
                    if !is_word_continue(next) {
                        break;
                    }
                    end += next_len;
                }
                out.push(Token::new(
                    TokenKind::Directive,
                    SourceSpan::new(base + start, base + end),
                ));
                i = end;
                continue;
            }
            // Plain punctuation token.
            let width = if matches!(byte, b',' | b'[' | b']' | b'#' | b':' | b'+' | b'-' | b'.') {
                1
            } else {
                ch_len
            };
            out.push(Token::new(
                TokenKind::Punctuation,
                SourceSpan::new(base + i, base + i + width),
            ));
            i += width;
            continue;
        }
        if byte.is_ascii_digit() {
            let start = i;
            let end = scan_number_end(source, i);
            let text = &source[start..end];
            let kind = if is_valid_number_text(text) {
                TokenKind::Number
            } else {
                TokenKind::Unknown
            };
            out.push(Token::new(kind, SourceSpan::new(base + start, base + end)));
            i = end;
            continue;
        }
        if is_word_start(ch) {
            let start = i;
            let mut end = i + ch_len;
            while end < len {
                let (next, next_len) = match source[end..].chars().next() {
                    Some(next) => (next, next.len_utf8()),
                    None => break,
                };
                if !is_word_continue(next) {
                    break;
                }
                end += next_len;
            }
            let word = &source[start..end];
            if end < len && bytes[end] == b':' {
                if word.eq_ignore_ascii_case("ACTIVE") {
                    let mut token_end = end + 1;
                    while token_end < len && bytes[token_end].is_ascii_digit() {
                        token_end += 1;
                    }
                    let digits_valid = token_end > end + 1;
                    let mut invalid_tail = false;
                    if token_end < len
                        && let Some(next) = source[token_end..].chars().next()
                        && is_word_continue(next)
                    {
                        invalid_tail = true;
                        let mut tail_end = token_end + next.len_utf8();
                        while tail_end < len {
                            let tail_ch = match source[tail_end..].chars().next() {
                                Some(value) => value,
                                None => break,
                            };
                            if !is_word_continue(tail_ch) {
                                break;
                            }
                            tail_end += tail_ch.len_utf8();
                        }
                        token_end = tail_end;
                    }
                    let kind = if digits_valid && !invalid_tail {
                        TokenKind::GeneActive
                    } else {
                        TokenKind::Unknown
                    };
                    out.push(Token::new(
                        kind,
                        SourceSpan::new(base + start, base + token_end),
                    ));
                    i = token_end;
                    continue;
                }
                let token_end = end + 1;
                out.push(Token::new(
                    TokenKind::Label,
                    SourceSpan::new(base + start, base + token_end),
                ));
                i = token_end;
                continue;
            }
            let kind = classify_word(word);
            out.push(Token::new(kind, SourceSpan::new(base + start, base + end)));
            i = end;
            continue;
        }
        // Everything else is an unknown single character.
        out.push(Token::new(
            TokenKind::Unknown,
            SourceSpan::new(base + i, base + i + ch_len),
        ));
        i += ch_len;
    }
}

fn number_follows(bytes: &[u8], index: usize) -> bool {
    if index >= bytes.len() {
        return false;
    }
    if bytes[index].is_ascii_digit() {
        return true;
    }
    bytes[index] == b'.' && index + 1 < bytes.len() && bytes[index + 1].is_ascii_digit()
}

fn scan_number_end(source: &str, start: usize) -> usize {
    let bytes = source.as_bytes();
    let mut end = start;
    if end < bytes.len() && matches!(bytes[end], b'+' | b'-') {
        end += 1;
    }
    while end < bytes.len() {
        let byte = bytes[end];
        if byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.' {
            end += 1;
        } else {
            break;
        }
    }
    end
}

fn is_valid_number_text(text: &str) -> bool {
    let s = text
        .strip_prefix('+')
        .or_else(|| text.strip_prefix('-'))
        .unwrap_or(text);
    if s.is_empty() {
        return false;
    }
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    let mut parts = s.split('.');
    let int_part = parts.next().unwrap_or("");
    let frac_part = parts.next();
    if parts.next().is_some() {
        return false;
    }
    if int_part.is_empty() && frac_part.is_none() {
        return false;
    }
    if !int_part.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    match frac_part {
        Some(frac) => !frac.is_empty() && frac.bytes().all(|b| b.is_ascii_digit()),
        None => true,
    }
}

fn is_word_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_' || (!ch.is_ascii() && ch.is_alphabetic())
}

fn is_word_continue(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || (!ch.is_ascii() && ch.is_alphanumeric())
}

fn classify_word(word: &str) -> TokenKind {
    if is_keyword(word) {
        return TokenKind::Keyword;
    }
    if is_register_word(word) {
        return TokenKind::Register;
    }
    if Channel::from_name(word).is_some() {
        return TokenKind::Channel;
    }
    if ScanChannel::from_name(word).is_some() {
        return TokenKind::ScanChannel;
    }
    if Opcode::from_mnemonic(word).is_some() {
        return TokenKind::Mnemonic;
    }
    TokenKind::Identifier
}

fn is_register_word(word: &str) -> bool {
    let bytes = word.as_bytes();
    if bytes.len() < 2 || (bytes[0] != b'R' && bytes[0] != b'r') {
        return false;
    }
    bytes[1..].iter().all(|byte| byte.is_ascii_digit())
}

fn is_keyword(word: &str) -> bool {
    const KEYWORDS: [&str; 17] = [
        "CONST",
        "NONCODING",
        "GENE",
        "END",
        "PRIORITY",
        "COST",
        "WHEN",
        "ALL",
        "ANY",
        "AND",
        "OR",
        "MUTATOR",
        "FIDELITY",
        "CROSSOVER",
        "WEIGHTS",
        "WORD",
        "ACTIVE",
    ];
    KEYWORDS.iter().any(|kw| word.eq_ignore_ascii_case(kw))
}
