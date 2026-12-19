//! Canonical assembly formatter for the genome editor (VIT-135).
//!
//! # Canonical style
//!
//! - Line endings are normalized to LF and the result ends with one `\n`.
//! - `GENE`, top-level directives (`CONST`, `NONCODING`, `MUTATOR`), `END`
//!   and labels start at column 0; instructions and `.word` lines inside a
//!   gene are indented by [`DEFAULT_INDENT_WIDTH`] spaces.
//! - Full-line comments are re-indented to the current block (0 outside a
//!   gene, [`DEFAULT_INDENT_WIDTH`] inside) while their exact comment text
//!   (marker, spacing and content) is preserved.
//! - Trailing comments keep their line and are aligned within a consecutive
//!   run of same-indent code lines when the target column stays reasonable;
//!   long lines fall back to a single separating space.
//! - Blank lines are collapsed to at most one and leading/trailing blank lines
//!   are removed. Existing section separation is preserved.
//! - Tabs and repeated spaces in code become single spaces; commas, brackets,
//!   `#` immediates and `->` follow one canonical spacing rule.
//! - Case-insensitive keywords, mnemonics, registers, channel/scan names and
//!   the `ACTIVE:` prefix are normalized to canonical upper case. Gene names,
//!   label names, `EXPRESS`/`SILENCE` targets and jump targets preserve their
//!   exact spelling. Numeric literals, `.word` values and `NONCODING` hex
//!   strings are preserved verbatim.
//! - A label sharing a source line with an instruction is split onto its own
//!   canonical line (labels start at column 0, instructions stay indented).
//!
//! # Safety
//!
//! Formatting is guarded by semantic equivalence through the public
//! `vitagene-genome` assembler. Source that does not assemble is rejected
//! with an [`FormatError`] classified by [`FormatError::is_invalid_source`]
//! and is never rewritten. The formatted text is assembled again and its
//! canonical genome bytes must match the input bytes;
//! [`FormatError::is_semantic_mismatch`] is returned otherwise and callers
//! (including [`Formatter::apply_to_document`]) keep the original text. The
//! guard makes the formatter idempotent on valid assembly and safe for
//! Format on Save.

use std::fmt;

use vitagene_genome::{Channel, Opcode, ScanChannel, assemble_to_bytes};

use crate::buffer::{DEFAULT_INDENT_WIDTH, TransactionKind, normalize_newlines};
use crate::document::EditorDocument;
use crate::syntax::{Lexer, SourceSpan, TokenKind};

/// Minimum spaces between formatted code and a trailing comment.
const COMMENT_GAP: usize = 1;
/// Maximum code column (including indentation) that trailing comments are
/// aligned to; longer lines fall back to a single separating space.
const MAX_COMMENT_ALIGN_COLUMN: usize = 80;
/// Maximum number of consecutive blank lines kept in formatted output.
const MAX_CONSECUTIVE_BLANK_LINES: usize = 1;

/// Error returned by the formatter.
///
/// The struct keeps its scaffold-compatible `message` field; callers can use
/// [`FormatError::is_invalid_source`] and
/// [`FormatError::is_semantic_mismatch`] to distinguish the guarded failure
/// classes without parsing the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatError {
    /// Deterministic human-readable message.
    pub message: String,
}

impl FormatError {
    /// Prefix used for sources that do not assemble.
    pub const INVALID_SOURCE_PREFIX: &'static str = "invalid source: ";
    /// Prefix used when the formatted candidate encodes different bytes.
    pub const SEMANTIC_MISMATCH_PREFIX: &'static str = "semantic equivalence check failed: ";
    /// Prefix used for unexpected internal failures.
    pub const INTERNAL_PREFIX: &'static str = "internal formatting error: ";

    fn invalid_source(error: impl fmt::Display) -> Self {
        Self {
            message: format!("{}{error}", Self::INVALID_SOURCE_PREFIX),
        }
    }

    fn semantic_mismatch() -> Self {
        Self {
            message: format!(
                "{}formatted assembly does not encode to the same canonical genome bytes",
                Self::SEMANTIC_MISMATCH_PREFIX
            ),
        }
    }

    fn internal(message: impl fmt::Display) -> Self {
        Self {
            message: format!("{}{message}", Self::INTERNAL_PREFIX),
        }
    }

    /// True when the input source failed to assemble and was left untouched.
    pub fn is_invalid_source(&self) -> bool {
        self.message.starts_with(Self::INVALID_SOURCE_PREFIX)
    }

    /// True when the formatted candidate failed the semantic-equivalence
    /// guard and was rejected.
    pub fn is_semantic_mismatch(&self) -> bool {
        self.message.starts_with(Self::SEMANTIC_MISMATCH_PREFIX)
    }

    /// True when an unexpected internal formatter failure occurred.
    pub fn is_internal(&self) -> bool {
        self.message.starts_with(Self::INTERNAL_PREFIX)
    }
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FormatError {}

/// Result of a successful, equivalence-checked formatting pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatResult {
    /// Canonical formatted text.
    pub formatted: String,
    /// True when the formatted text differs from the input source.
    pub changed: bool,
    /// Source span replaced by formatting (the whole input document).
    pub source_span: SourceSpan,
}

/// Canonical assembly formatter with a semantic-equivalence guard.
#[derive(Debug, Clone, Copy, Default)]
pub struct Formatter;

impl Formatter {
    /// Create a formatter.
    pub const fn new() -> Self {
        Self
    }

    /// Format assembly source.
    ///
    /// Returns [`FormatError`] without modifying anything when the source is
    /// invalid assembly or when the formatted candidate fails the
    /// semantic-equivalence guard.
    pub fn format(&self, source: &str) -> Result<String, FormatError> {
        self.format_with_report(source)
            .map(|result| result.formatted)
    }

    /// Format assembly source and report whether it changed and which source
    /// span was replaced.
    pub fn format_with_report(&self, source: &str) -> Result<FormatResult, FormatError> {
        let (formatted, _) = format_checked(source)?;
        Ok(FormatResult {
            changed: formatted != source,
            formatted,
            source_span: SourceSpan::new(0, source.len()),
        })
    }

    /// Format the document in place as one undoable
    /// [`TransactionKind::Format`] transaction.
    ///
    /// Invalid sources and non-equivalent candidates return an error and
    /// leave the document text, revision and history untouched. When the
    /// document is already canonical, no transaction is recorded and the
    /// result has `changed == false`.
    pub fn apply_to_document(
        &self,
        document: &mut EditorDocument,
    ) -> Result<FormatResult, FormatError> {
        let source = document.source().to_string();
        let original_bytes = assemble_to_bytes(&source).map_err(FormatError::invalid_source)?;
        let formatted = format_source(&source);
        let changed = apply_verified_candidate(document, &original_bytes, &formatted)?;
        Ok(FormatResult {
            formatted,
            changed,
            source_span: SourceSpan::new(0, source.len()),
        })
    }
}

/// Format `source`, rejecting invalid input and non-equivalent output.
///
/// Returns the formatted text together with the original canonical genome
/// bytes so callers that need to re-check a candidate can reuse them.
fn format_checked(source: &str) -> Result<(String, Vec<u8>), FormatError> {
    let original_bytes = assemble_to_bytes(source).map_err(FormatError::invalid_source)?;
    let formatted = format_source(source);
    verify_semantic_equivalence(&original_bytes, &formatted)?;
    Ok((formatted, original_bytes))
}

/// Assemble `candidate` and require byte-identical canonical genome output.
fn verify_semantic_equivalence(
    original_bytes: &[u8],
    candidate: &str,
) -> Result<Vec<u8>, FormatError> {
    let candidate_bytes = assemble_to_bytes(candidate).map_err(|error| {
        FormatError::internal(format!("formatted source failed to assemble: {error}"))
    })?;
    if candidate_bytes != original_bytes {
        return Err(FormatError::semantic_mismatch());
    }
    Ok(candidate_bytes)
}

/// Apply `candidate` to `document` only after the equivalence guard succeeds.
fn apply_verified_candidate(
    document: &mut EditorDocument,
    original_bytes: &[u8],
    candidate: &str,
) -> Result<bool, FormatError> {
    verify_semantic_equivalence(original_bytes, candidate)?;
    if document.source() == candidate {
        return Ok(false);
    }
    if !document
        .buffer_mut()
        .replace_all(candidate, TransactionKind::Format)
    {
        return Err(FormatError::internal(
            "document buffer rejected formatter replacement",
        ));
    }
    Ok(true)
}

#[derive(Debug, Clone, Copy)]
struct SigToken<'a> {
    kind: TokenKind,
    text: &'a str,
}

enum FormattedLine {
    Blank,
    Comment {
        indent: usize,
        text: String,
    },
    Code {
        indent: usize,
        code: String,
        comment: Option<String>,
        barrier: bool,
    },
}

/// Pure canonicalization pass over LF-normalized valid assembly.
fn format_source(source: &str) -> String {
    let normalized = normalize_newlines(source);
    let mut in_gene = false;
    let mut raw_lines: Vec<FormattedLine> = Vec::new();

    for raw_line in normalized.split('\n') {
        let (code_tokens, comment) = split_line(raw_line);
        if code_tokens.is_empty() {
            match comment {
                Some(comment) => raw_lines.push(FormattedLine::Comment {
                    indent: if in_gene { DEFAULT_INDENT_WIDTH } else { 0 },
                    text: comment.to_string(),
                }),
                None => raw_lines.push(FormattedLine::Blank),
            }
            continue;
        }

        let head = code_tokens[0].text;
        let is_gene_head = head.eq_ignore_ascii_case("GENE");
        let is_end_head = head.eq_ignore_ascii_case("END");
        let line_comment = comment.map(str::to_string);

        if is_gene_head {
            raw_lines.push(FormattedLine::Code {
                indent: 0,
                code: format_gene_header(&code_tokens),
                comment: line_comment,
                barrier: true,
            });
            in_gene = true;
            continue;
        }
        if is_end_head {
            raw_lines.push(FormattedLine::Code {
                indent: 0,
                code: "END".to_string(),
                comment: line_comment,
                barrier: true,
            });
            in_gene = false;
            continue;
        }
        if !in_gene {
            raw_lines.push(FormattedLine::Code {
                indent: 0,
                code: format_top_level_directive(&code_tokens),
                comment: line_comment,
                barrier: false,
            });
            continue;
        }

        // Gene body: optional label followed by an instruction or `.word`.
        let (label, body_tokens) = if code_tokens[0].kind == TokenKind::Label {
            let label_name = code_tokens[0]
                .text
                .strip_suffix(':')
                .unwrap_or(code_tokens[0].text);
            (Some(label_name), &code_tokens[1..])
        } else {
            (None, &code_tokens[..])
        };

        if let Some(label_name) = label {
            let label_comment = if body_tokens.is_empty() {
                line_comment.clone()
            } else {
                None
            };
            raw_lines.push(FormattedLine::Code {
                indent: 0,
                code: format!("{label_name}:"),
                comment: label_comment,
                barrier: true,
            });
        }
        if body_tokens.is_empty() {
            continue;
        }

        let code = if is_word_head(body_tokens[0].text) {
            format_word_line(body_tokens)
        } else {
            format_instruction(body_tokens)
        };
        raw_lines.push(FormattedLine::Code {
            indent: DEFAULT_INDENT_WIDTH,
            code,
            comment: line_comment,
            barrier: false,
        });
    }

    let lines = normalize_blank_lines(raw_lines);
    render_lines(&lines)
}

/// Split one LF-free line into significant code tokens and an optional exact
/// comment token (`;` or `//` through end of line).
fn split_line(line: &str) -> (Vec<SigToken<'_>>, Option<&str>) {
    let mut code = Vec::new();
    let mut comment = None;
    for token in Lexer::new(line).tokenize() {
        if token.kind == TokenKind::Eof {
            break;
        }
        match token.kind {
            TokenKind::Whitespace | TokenKind::Newline => {}
            TokenKind::Comment => comment = Some(token.text(line)),
            kind => code.push(SigToken {
                kind,
                text: token.text(line),
            }),
        }
    }
    (code, comment)
}

fn is_word_head(text: &str) -> bool {
    text.eq_ignore_ascii_case(".word") || text.eq_ignore_ascii_case("WORD")
}

fn format_top_level_directive(tokens: &[SigToken<'_>]) -> String {
    let head = tokens[0].text;
    if head.eq_ignore_ascii_case("CONST") {
        return format_directive_with_argument("CONST", &tokens[1..]);
    }
    if head.eq_ignore_ascii_case("NONCODING") {
        return format_directive_with_argument("NONCODING", &tokens[1..]);
    }
    if head.eq_ignore_ascii_case("MUTATOR") {
        let rendered: Vec<String> = tokens
            .iter()
            .map(|token| {
                if token.kind == TokenKind::Keyword {
                    token.text.to_ascii_uppercase()
                } else {
                    token.text.to_string()
                }
            })
            .collect();
        return rendered.join(" ");
    }
    // Source is pre-validated by the assembler; keep an unexpected head
    // deterministic instead of guessing.
    tokens
        .iter()
        .map(|token| token.text.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_directive_with_argument(keyword: &str, arguments: &[SigToken<'_>]) -> String {
    if arguments.is_empty() {
        keyword.to_string()
    } else {
        // Literal/hex payloads are preserved verbatim (including hex case).
        let payload = arguments
            .iter()
            .map(|token| token.text)
            .collect::<Vec<_>>()
            .join(" ");
        format!("{keyword} {payload}")
    }
}

fn format_gene_header(tokens: &[SigToken<'_>]) -> String {
    let mut rendered = Vec::with_capacity(tokens.len());
    for (index, token) in tokens.iter().enumerate() {
        let text = match index {
            0 => "GENE".to_string(),
            // Gene names are case-sensitive and preserved verbatim.
            1 => token.text.to_string(),
            _ => format_header_token(token),
        };
        rendered.push(text);
    }
    rendered.join(" ")
}

fn format_header_token(token: &SigToken<'_>) -> String {
    match token.kind {
        TokenKind::Keyword => token.text.to_ascii_uppercase(),
        TokenKind::Channel => Channel::from_name(token.text).map_or_else(
            || token.text.to_string(),
            |channel| channel.name().to_string(),
        ),
        TokenKind::GeneActive => canonical_gene_active(token.text),
        _ => token.text.to_string(),
    }
}

fn canonical_gene_active(text: &str) -> String {
    let prefix = "ACTIVE:";
    if text.len() >= prefix.len() && text[..prefix.len()].eq_ignore_ascii_case(prefix) {
        format!("{prefix}{}", &text[prefix.len()..])
    } else {
        text.to_ascii_uppercase()
    }
}

fn format_word_line(tokens: &[SigToken<'_>]) -> String {
    let mut rendered = vec![".word".to_string()];
    for token in &tokens[1..] {
        // `.word` payload (hex or decimal) is preserved verbatim.
        rendered.push(token.text.to_string());
    }
    render_sequence(&rendered)
}

fn format_instruction(tokens: &[SigToken<'_>]) -> String {
    let head = tokens[0].text;
    let opcode = Opcode::from_mnemonic(head);
    let mnemonic = opcode.map_or_else(|| head.to_ascii_uppercase(), |op| op.mnemonic().to_string());
    let mut rendered = Vec::with_capacity(tokens.len());
    rendered.push(mnemonic);

    let preserve_operand =
        opcode.is_some_and(|op| op.is_jump() || matches!(op, Opcode::Express | Opcode::Silence));
    for (index, token) in tokens[1..].iter().enumerate() {
        if index == 0 && preserve_operand {
            // Jump targets and EXPRESS/SILENCE gene references are
            // case-sensitive names or numeric indexes: keep them verbatim.
            rendered.push(token.text.to_string());
            continue;
        }
        let next_text = tokens.get(index + 2).map(|next| next.text);
        rendered.push(format_operand_token(token, next_text));
    }
    render_sequence(&rendered)
}

fn format_operand_token(token: &SigToken<'_>, next_text: Option<&str>) -> String {
    match token.kind {
        TokenKind::Register => token.text.to_ascii_uppercase(),
        TokenKind::Channel => Channel::from_name(token.text).map_or_else(
            || token.text.to_string(),
            |channel| channel.name().to_string(),
        ),
        TokenKind::ScanChannel => ScanChannel::from_name(token.text)
            .map_or_else(|| token.text.to_string(), |kind| kind.name().to_string()),
        TokenKind::Identifier
            if token.text.eq_ignore_ascii_case("POOL") && next_text == Some("[") =>
        {
            "POOL".to_string()
        }
        _ => token.text.to_string(),
    }
}

/// Join canonical tokens with the assembly spacing rules: no space before
/// `,`/`]`, no space after `#`/`[`, and `POOL[` stays attached.
fn render_sequence(tokens: &[String]) -> String {
    let mut out = String::new();
    for (index, token) in tokens.iter().enumerate() {
        if index > 0 && needs_space(&tokens[index - 1], token) {
            out.push(' ');
        }
        out.push_str(token);
    }
    out
}

fn needs_space(previous: &str, current: &str) -> bool {
    if matches!(current, "," | "]" | ":") {
        return false;
    }
    if matches!(previous, "#" | "[") {
        return false;
    }
    if current == "[" && previous.eq_ignore_ascii_case("POOL") {
        return false;
    }
    true
}

fn normalize_blank_lines(lines: Vec<FormattedLine>) -> Vec<FormattedLine> {
    let mut normalized = Vec::with_capacity(lines.len());
    let mut blank_run = 0usize;
    for line in lines {
        if matches!(line, FormattedLine::Blank) {
            if normalized.is_empty() {
                continue;
            }
            blank_run += 1;
            if blank_run > MAX_CONSECUTIVE_BLANK_LINES {
                continue;
            }
        } else {
            blank_run = 0;
        }
        normalized.push(line);
    }
    while matches!(normalized.last(), Some(FormattedLine::Blank)) {
        normalized.pop();
    }
    normalized
}

fn render_lines(lines: &[FormattedLine]) -> String {
    let mut output = String::new();
    let mut index = 0usize;
    while index < lines.len() {
        match &lines[index] {
            FormattedLine::Blank => {
                output.push('\n');
                index += 1;
            }
            FormattedLine::Comment { indent, text } => {
                push_spaces(&mut output, *indent);
                output.push_str(text);
                output.push('\n');
                index += 1;
            }
            FormattedLine::Code {
                indent,
                code,
                comment,
                barrier,
            } => {
                if *barrier {
                    render_code_line(&mut output, *indent, code, comment.as_deref(), None);
                    index += 1;
                    continue;
                }

                let group_indent = *indent;
                let start = index;
                while index < lines.len() {
                    match &lines[index] {
                        FormattedLine::Code {
                            indent,
                            barrier: false,
                            ..
                        } if *indent == group_indent => index += 1,
                        _ => break,
                    }
                }
                let group = &lines[start..index];
                let max_width = group
                    .iter()
                    .filter_map(|line| match line {
                        FormattedLine::Code {
                            indent,
                            code,
                            comment: Some(_),
                            ..
                        } => Some(*indent + code.chars().count()),
                        _ => None,
                    })
                    .max();
                let align_target = max_width.and_then(|width| {
                    (width <= MAX_COMMENT_ALIGN_COLUMN).then_some(width + COMMENT_GAP)
                });
                for line in group {
                    if let FormattedLine::Code {
                        indent,
                        code,
                        comment,
                        ..
                    } = line
                    {
                        render_code_line(
                            &mut output,
                            *indent,
                            code,
                            comment.as_deref(),
                            align_target,
                        );
                    }
                }
            }
        }
    }
    output
}

fn render_code_line(
    output: &mut String,
    indent: usize,
    code: &str,
    comment: Option<&str>,
    align_target: Option<usize>,
) {
    push_spaces(output, indent);
    output.push_str(code);
    if let Some(comment) = comment {
        let width = indent + code.chars().count();
        let padding = align_target.map_or(COMMENT_GAP, |target| {
            target.saturating_sub(width).max(COMMENT_GAP)
        });
        push_spaces(output, padding);
        output.push_str(comment);
    }
    output.push('\n');
}

fn push_spaces(output: &mut String, count: usize) {
    for _ in 0..count {
        output.push(' ');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_SOURCE: &str = "GENE Idle\n    HALT\nEND\n";

    #[test]
    fn guard_accepts_equivalent_candidate() {
        let original = assemble_to_bytes(VALID_SOURCE).expect("valid source");
        assert!(verify_semantic_equivalence(&original, VALID_SOURCE).is_ok());
    }

    #[test]
    fn guard_rejects_non_equivalent_candidate() {
        let original = assemble_to_bytes(VALID_SOURCE).expect("valid source");
        let changed = "GENE Idle\n    HALT\n    HALT\nEND\n";
        let error = verify_semantic_equivalence(&original, changed)
            .expect_err("different genome bytes must be rejected");
        assert!(error.is_semantic_mismatch());
    }

    #[test]
    fn guard_rejects_candidate_that_does_not_assemble() {
        let original = assemble_to_bytes(VALID_SOURCE).expect("valid source");
        let broken = "GENE Idle\n    HALT\n";
        let error = verify_semantic_equivalence(&original, broken)
            .expect_err("unassemblable candidate must be rejected");
        assert!(error.is_internal());
    }

    #[test]
    fn non_equivalent_candidate_leaves_document_untouched() {
        let mut document = EditorDocument::new(VALID_SOURCE);
        let before_revision = document.revision();
        let original = assemble_to_bytes(document.source()).expect("valid source");
        let bad_candidate = "GENE Idle\n    HALT\n    HALT\nEND\n";

        let error = apply_verified_candidate(&mut document, &original, bad_candidate)
            .expect_err("non-equivalent candidate must be rejected");
        assert!(error.is_semantic_mismatch());
        assert_eq!(document.source(), VALID_SOURCE);
        assert_eq!(document.revision(), before_revision);
        assert_eq!(document.history().undo_len(), 0);
    }

    #[test]
    fn equivalent_candidate_is_applied_as_one_format_transaction() {
        let mut document = EditorDocument::new("gene Idle\n\thalt\nend");
        let original = assemble_to_bytes(document.source()).expect("valid source");
        let candidate = "GENE Idle\n    HALT\nEND\n";
        let before_revision = document.revision();

        let changed = apply_verified_candidate(&mut document, &original, candidate)
            .expect("equivalent candidate applies");
        assert!(changed);
        assert_eq!(document.source(), candidate);
        assert_eq!(document.revision(), before_revision + 1);
        assert_eq!(document.history().undo_len(), 1);
    }
}
