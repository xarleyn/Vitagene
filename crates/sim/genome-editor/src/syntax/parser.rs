//! Span-preserving assembly parser with line-level error recovery.
//!
//! The parser mirrors the line-oriented grammar of `vitagene-genome`'s
//! assembler but never fails as a whole: malformed lines become [`Error`] CST
//! nodes and [`ParseError`] recovery diagnostics while parsing continues with
//! the next line or section.

use vitagene_genome::{
    Channel, CompareOp, IMM14_MAX, IMM14_MIN, MUTATION_KIND_COUNT, Opcode, REGISTER_COUNT,
    ScanChannel, parse_q16, validate_gene_name,
};

use super::cst::{
    Cst, CstNode, CstNodeKind, InstructionInfo, NodeExtra, ParseError, SyntaxErrorCode,
};
use super::lexer::lex_range;
use super::line_index::LineIndex;
use super::token::{SourceSpan, Token, TokenKind};

/// Context in which a line is parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LineContext {
    Top,
    Gene,
}

impl LineContext {
    pub(crate) const fn slot(self) -> usize {
        match self {
            LineContext::Top => 0,
            LineContext::Gene => 1,
        }
    }
}

/// Token with offsets relative to its line start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RelToken {
    pub(crate) kind: TokenKind,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RelExtra {
    None,
    Instruction {
        opcode: Option<Opcode>,
        is_word: bool,
        expected_word_count: usize,
    },
    Promoter {
        condition_spans: Vec<(usize, usize)>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RelNode {
    pub(crate) kind: CstNodeKind,
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) parent: Option<usize>,
    pub(crate) extra: RelExtra,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RelParseError {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) code: SyntaxErrorCode,
    pub(crate) message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LineParse {
    pub(crate) context_after: LineContext,
    pub(crate) nodes: Vec<RelNode>,
    pub(crate) errors: Vec<RelParseError>,
}

/// Cached lexing and per-context parsing result for one line.
#[derive(Debug, Clone)]
pub(crate) struct CachedLine {
    pub(crate) rel_tokens: Vec<RelToken>,
    pub(crate) content_len: usize,
    pub(crate) newline_len: u8,
    parses: [Option<LineParse>; 2],
}

impl CachedLine {
    pub(crate) fn new(line_content: &str, newline_len: u8) -> Self {
        let rel_tokens = lex_line_tokens(line_content);
        Self {
            rel_tokens,
            content_len: line_content.len(),
            newline_len,
            parses: [None, None],
        }
    }

    pub(crate) fn ensure_parse(&mut self, line_content: &str, context: LineContext) -> &LineParse {
        let slot = context.slot();
        if self.parses[slot].is_none() {
            let parsed = parse_line(line_content, &self.rel_tokens, context);
            self.parses[slot] = Some(parsed);
        }
        self.parses[slot].as_ref().expect("parse slot filled")
    }
}

/// Assembly parser.
#[derive(Debug, Clone, Copy, Default)]
pub struct Parser;

impl Parser {
    /// Create a parser.
    pub const fn new() -> Self {
        Self
    }

    /// Parse assembly source into a lossless CST with recovery diagnostics.
    pub fn parse(&self, source: &str) -> Cst {
        let line_index = LineIndex::new(source);
        let mut caches = build_line_caches(source, &line_index);
        build_cst(source, line_index, &mut caches, 0)
    }
}

pub(crate) fn build_line_caches(source: &str, line_index: &LineIndex) -> Vec<CachedLine> {
    let mut caches = Vec::with_capacity(line_index.line_count());
    for line in 1..=line_index.line_count() {
        let content = line_index.line_text(source, line).unwrap_or("");
        let newline_len = line_index.line_newline_len(line).unwrap_or(0);
        caches.push(CachedLine::new(content, newline_len));
    }
    caches
}

pub(crate) fn lex_line_tokens(line_content: &str) -> Vec<RelToken> {
    let mut tokens = Vec::new();
    lex_range(line_content, 0, &mut tokens);
    tokens
        .into_iter()
        .map(|token| RelToken {
            kind: token.kind,
            start: token.span.start,
            end: token.span.end,
        })
        .collect()
}

/// Build a CST from prepared per-line caches.
pub(crate) fn build_cst(
    source: &str,
    line_index: LineIndex,
    caches: &mut [CachedLine],
    revision: u64,
) -> Cst {
    let mut tokens = Vec::new();
    for line in 1..=line_index.line_count() {
        let line_start = line_index.line_start(line).unwrap_or(source.len());
        let cache = &caches[line - 1];
        for token in &cache.rel_tokens {
            tokens.push(Token::new(
                token.kind,
                SourceSpan::new(line_start + token.start, line_start + token.end),
            ));
        }
        if cache.newline_len > 0 {
            let start = line_start + cache.content_len;
            tokens.push(Token::new(
                TokenKind::Newline,
                SourceSpan::new(start, start + usize::from(cache.newline_len)),
            ));
        }
    }
    tokens.push(Token::new(TokenKind::Eof, SourceSpan::empty(source.len())));

    let root = 0usize;
    let mut nodes = vec![CstNode::new(
        CstNodeKind::Root,
        SourceSpan::new(0, source.len()),
    )];
    let mut children: Vec<Vec<usize>> = vec![Vec::new()];
    let mut parents: Vec<Option<usize>> = vec![None];
    let mut extras: Vec<NodeExtra> = vec![NodeExtra::default()];
    let mut errors: Vec<ParseError> = Vec::new();
    let mut open_gene: Option<usize> = None;
    let mut open_gene_header_span: Option<SourceSpan> = None;

    for line in 1..=line_index.line_count() {
        let line_start = line_index.line_start(line).unwrap_or(source.len());
        let line_text = line_index.line_text(source, line).unwrap_or("");
        let context = if open_gene.is_some() {
            LineContext::Gene
        } else {
            LineContext::Top
        };
        let cache = &mut caches[line - 1];
        let parsed = cache.ensure_parse(line_text, context);
        for error in &parsed.errors {
            errors.push(ParseError::new(
                SourceSpan::new(line_start + error.start, line_start + error.end),
                error.code,
                error.message.clone(),
            ));
        }

        let mut local_global: Vec<Option<usize>> = vec![None; parsed.nodes.len()];
        let mut line_has_end = false;
        let mut line_root_extent: Option<usize> = None;
        for (local_index, local) in parsed.nodes.iter().enumerate() {
            let abs_start = line_start + local.start;
            let abs_end = line_start + local.end;
            let abs_span = SourceSpan::new(abs_start, abs_end);
            match local.parent {
                Some(local_parent) => {
                    let global_parent = local_global[local_parent].expect("parent node exists");
                    let extra = convert_extra(&local.extra, line_start);
                    let global = nodes.len();
                    nodes.push(CstNode::new(local.kind, abs_span));
                    children.push(Vec::new());
                    parents.push(Some(global_parent));
                    extras.push(extra);
                    children[global_parent].push(global);
                    local_global[local_index] = Some(global);
                }
                None => {
                    line_root_extent = Some(line_root_extent.unwrap_or(abs_end).max(abs_end));
                    if local.kind == CstNodeKind::GeneHeader {
                        if let Some(old_gene) = open_gene.take() {
                            nodes[old_gene].span.end = abs_start;
                        }
                        let gene = nodes.len();
                        let extra = convert_extra(&local.extra, line_start);
                        nodes.push(CstNode::new(
                            CstNodeKind::Gene,
                            SourceSpan::new(abs_start, source.len()),
                        ));
                        children.push(Vec::new());
                        parents.push(Some(root));
                        extras.push(extra);
                        children[root].push(gene);
                        open_gene = Some(gene);
                        open_gene_header_span = Some(abs_span);
                        let header = nodes.len();
                        nodes.push(CstNode::new(local.kind, abs_span));
                        children.push(Vec::new());
                        parents.push(Some(gene));
                        extras.push(NodeExtra::default());
                        children[gene].push(header);
                        local_global[local_index] = Some(header);
                    } else {
                        let parent = open_gene.unwrap_or(root);
                        let extra = convert_extra(&local.extra, line_start);
                        let global = nodes.len();
                        nodes.push(CstNode::new(local.kind, abs_span));
                        children.push(Vec::new());
                        parents.push(Some(parent));
                        extras.push(extra);
                        children[parent].push(global);
                        local_global[local_index] = Some(global);
                        if local.kind == CstNodeKind::End {
                            line_has_end = true;
                        }
                    }
                }
            }
        }
        if line_has_end {
            if let Some(gene) = open_gene.take() {
                let end = line_root_extent.unwrap_or(nodes[gene].span.end);
                nodes[gene].span.end = end.max(nodes[gene].span.start);
            }
            open_gene_header_span = None;
        }
    }

    if let Some(gene) = open_gene {
        let error_span = open_gene_header_span.unwrap_or(SourceSpan::new(
            nodes[gene].span.start,
            nodes[gene].span.start,
        ));
        let error_node = nodes.len();
        nodes.push(CstNode::new(
            CstNodeKind::Error,
            SourceSpan::empty(source.len()),
        ));
        children.push(Vec::new());
        parents.push(Some(gene));
        extras.push(NodeExtra::default());
        children[gene].push(error_node);
        errors.push(ParseError::new(
            error_span,
            SyntaxErrorCode::MissingEnd,
            "unterminated GENE block (missing END)",
        ));
    }

    Cst::from_parts(
        nodes,
        children,
        parents,
        extras,
        tokens,
        source.to_string(),
        line_index,
        errors,
        revision,
    )
}

fn convert_extra(extra: &RelExtra, line_start: usize) -> NodeExtra {
    match extra {
        RelExtra::None => NodeExtra::default(),
        RelExtra::Instruction {
            opcode,
            is_word,
            expected_word_count,
        } => NodeExtra {
            instruction: Some(InstructionInfo {
                opcode: *opcode,
                is_word: *is_word,
                expected_word_count: *expected_word_count,
            }),
            promoter_condition_spans: Vec::new(),
        },
        RelExtra::Promoter { condition_spans } => NodeExtra {
            instruction: None,
            promoter_condition_spans: condition_spans
                .iter()
                .map(|(start, end)| SourceSpan::new(line_start + start, line_start + end))
                .collect(),
        },
    }
}

struct AsmTok<'a> {
    start: usize,
    end: usize,
    text: &'a str,
    kind_hint: TokenKind,
}

fn build_asm_tokens<'a>(line: &'a str, tokens: &[RelToken]) -> Vec<AsmTok<'a>> {
    let significant: Vec<&RelToken> = tokens
        .iter()
        .filter(|token| token.kind.is_significant())
        .collect();
    let mut out: Vec<AsmTok<'a>> = Vec::new();
    let mut index = 0usize;
    while index < significant.len() {
        let token = significant[index];
        let text = slice(line, token.start, token.end);
        if token.kind == TokenKind::Punctuation && text == "," {
            index += 1;
            continue;
        }
        if token.kind == TokenKind::Punctuation && matches!(text, "[" | "]" | "->") {
            out.push(AsmTok {
                start: token.start,
                end: token.end,
                text,
                kind_hint: token.kind,
            });
            index += 1;
            continue;
        }
        let start = token.start;
        let mut end = token.end;
        let mut next = index + 1;
        while next < significant.len() {
            let previous = significant[next - 1];
            let candidate = significant[next];
            if candidate.start != previous.end {
                break;
            }
            let candidate_text = slice(line, candidate.start, candidate.end);
            if is_asm_separator(candidate.kind, candidate_text)
                || is_asm_separator(previous.kind, slice(line, previous.start, previous.end))
            {
                break;
            }
            end = candidate.end;
            next += 1;
        }
        out.push(AsmTok {
            start,
            end,
            text: slice(line, start, end),
            kind_hint: token.kind,
        });
        index = next;
    }
    out
}

fn is_asm_separator(kind: TokenKind, text: &str) -> bool {
    kind == TokenKind::Punctuation && matches!(text, "," | "[" | "]" | "->")
}

fn slice(line: &str, start: usize, end: usize) -> &str {
    line.get(start..end).unwrap_or("")
}

fn keyword_is(text: &str, keyword: &str) -> bool {
    text.eq_ignore_ascii_case(keyword)
}

fn parse_line(line: &str, tokens: &[RelToken], context: LineContext) -> LineParse {
    let asm = build_asm_tokens(line, tokens);
    let mut nodes: Vec<RelNode> = Vec::new();
    let mut errors: Vec<RelParseError> = Vec::new();
    let context_after = if asm.is_empty() {
        context
    } else {
        match context {
            LineContext::Top => parse_top_line(&asm, &mut nodes, &mut errors),
            LineContext::Gene => parse_gene_line(&asm, &mut nodes, &mut errors),
        }
    };
    for token in tokens
        .iter()
        .filter(|token| token.kind == TokenKind::Comment)
    {
        nodes.push(RelNode {
            kind: CstNodeKind::Comment,
            start: token.start,
            end: token.end,
            parent: None,
            extra: RelExtra::None,
        });
    }
    LineParse {
        context_after,
        nodes,
        errors,
    }
}

fn push_node(
    nodes: &mut Vec<RelNode>,
    kind: CstNodeKind,
    start: usize,
    end: usize,
    parent: Option<usize>,
    extra: RelExtra,
) -> usize {
    let index = nodes.len();
    nodes.push(RelNode {
        kind,
        start,
        end,
        parent,
        extra,
    });
    index
}

fn push_error_node(
    nodes: &mut Vec<RelNode>,
    errors: &mut Vec<RelParseError>,
    start: usize,
    end: usize,
    parent: Option<usize>,
    code: SyntaxErrorCode,
    message: impl Into<String>,
) {
    let end = end.max(start);
    push_node(
        nodes,
        CstNodeKind::Error,
        start,
        end,
        parent,
        RelExtra::None,
    );
    errors.push(RelParseError {
        start,
        end,
        code,
        message: message.into(),
    });
}

fn span_all(asm: &[AsmTok<'_>]) -> (usize, usize) {
    match (asm.first(), asm.last()) {
        (Some(first), Some(last)) => (first.start, last.end),
        _ => (0, 0),
    }
}

fn parse_top_line(
    asm: &[AsmTok<'_>],
    nodes: &mut Vec<RelNode>,
    errors: &mut Vec<RelParseError>,
) -> LineContext {
    let head = &asm[0];
    if keyword_is(head.text, "GENE") {
        parse_gene_header(asm, nodes, errors, false);
        LineContext::Gene
    } else if keyword_is(head.text, "END") {
        push_error_node(
            nodes,
            errors,
            head.start,
            head.end,
            None,
            SyntaxErrorCode::EndWithoutGene,
            "END without matching GENE block",
        );
        LineContext::Top
    } else if keyword_is(head.text, "CONST") {
        parse_const_directive(asm, nodes, errors);
        LineContext::Top
    } else if keyword_is(head.text, "NONCODING") {
        parse_noncoding_directive(asm, nodes, errors);
        LineContext::Top
    } else if keyword_is(head.text, "MUTATOR") {
        parse_mutator_directive(asm, nodes, errors);
        LineContext::Top
    } else if head.kind_hint == TokenKind::Directive
        || keyword_is(head.text, ".word")
        || keyword_is(head.text, "WORD")
    {
        let (start, end) = span_all(asm);
        if head.kind_hint == TokenKind::Directive && !keyword_is(head.text, ".word") {
            push_error_node(
                nodes,
                errors,
                start,
                end,
                None,
                SyntaxErrorCode::UnknownDirective,
                format!("unknown directive `{}`", head.text),
            );
        } else {
            push_error_node(
                nodes,
                errors,
                start,
                end,
                None,
                SyntaxErrorCode::UnexpectedToken,
                format!("unexpected token `{}` outside GENE block", head.text),
            );
        }
        LineContext::Top
    } else {
        let (start, end) = span_all(asm);
        push_error_node(
            nodes,
            errors,
            start,
            end,
            None,
            SyntaxErrorCode::UnexpectedToken,
            format!("unexpected token `{}` outside GENE block", head.text),
        );
        LineContext::Top
    }
}

fn parse_const_directive(
    asm: &[AsmTok<'_>],
    nodes: &mut Vec<RelNode>,
    errors: &mut Vec<RelParseError>,
) {
    let (start, end) = span_all(asm);
    let directive = push_node(
        nodes,
        CstNodeKind::Directive,
        start,
        end,
        None,
        RelExtra::None,
    );
    if asm.len() != 2 {
        let error_start = asm.get(1).map(|tok| tok.start).unwrap_or(asm[0].start);
        let error_end = asm.last().map(|tok| tok.end).unwrap_or(asm[0].end);
        push_error_node(
            nodes,
            errors,
            error_start,
            error_end,
            Some(directive),
            SyntaxErrorCode::InvalidDirective,
            "CONST expects one literal",
        );
    } else if parse_q16(asm[1].text).is_err() {
        push_error_node(
            nodes,
            errors,
            asm[1].start,
            asm[1].end,
            Some(directive),
            SyntaxErrorCode::InvalidDirective,
            format!("invalid literal `{}`", asm[1].text),
        );
    }
}

fn parse_noncoding_directive(
    asm: &[AsmTok<'_>],
    nodes: &mut Vec<RelNode>,
    errors: &mut Vec<RelParseError>,
) {
    let (start, end) = span_all(asm);
    let directive = push_node(
        nodes,
        CstNodeKind::Directive,
        start,
        end,
        None,
        RelExtra::None,
    );
    if asm.len() >= 2 && asm[1].text.eq_ignore_ascii_case("PHN1") {
        // `NONCODING PHN1 <field value>...` (VIT-85): the assembler owns
        // field/range validation; the parser only checks pair structure so
        // lossless CST/SourceMap mapping works for reference genomes.
        if !(asm.len() - 2).is_multiple_of(2) {
            let error_start = asm.last().map(|tok| tok.start).unwrap_or(asm[0].start);
            let error_end = asm.last().map(|tok| tok.end).unwrap_or(error_start);
            push_error_node(
                nodes,
                errors,
                error_start,
                error_end,
                Some(directive),
                SyntaxErrorCode::InvalidDirective,
                "NONCODING PHN1 expects field value pairs",
            );
        }
    } else if asm.len() > 2 {
        let error_start = asm[2].start;
        let error_end = asm.last().map(|tok| tok.end).unwrap_or(error_start);
        push_error_node(
            nodes,
            errors,
            error_start,
            error_end,
            Some(directive),
            SyntaxErrorCode::InvalidDirective,
            "NONCODING expects one hex string",
        );
    } else if asm.len() == 2 {
        let hex = asm[1].text;
        let valid_hex =
            hex.len().is_multiple_of(2) && hex.bytes().all(|byte| byte.is_ascii_hexdigit());
        if !valid_hex {
            let message = if !hex.len().is_multiple_of(2) {
                "hex string must have an even length".to_string()
            } else {
                "invalid hex digit in NONCODING directive".to_string()
            };
            push_error_node(
                nodes,
                errors,
                asm[1].start,
                asm[1].end,
                Some(directive),
                SyntaxErrorCode::InvalidDirective,
                message,
            );
        }
    }
}

fn parse_mutator_directive(
    asm: &[AsmTok<'_>],
    nodes: &mut Vec<RelNode>,
    errors: &mut Vec<RelParseError>,
) {
    let (start, end) = span_all(asm);
    let directive = push_node(
        nodes,
        CstNodeKind::Directive,
        start,
        end,
        None,
        RelExtra::None,
    );
    let expected_len = 6 + MUTATION_KIND_COUNT;
    if asm.len() != expected_len {
        let error_start = asm[0].start;
        let error_end = asm.last().map(|tok| tok.end).unwrap_or(asm[0].end);
        push_error_node(
            nodes,
            errors,
            error_start,
            error_end,
            Some(directive),
            SyntaxErrorCode::InvalidDirective,
            format!("MUTATOR expects {expected_len} tokens, found {}", asm.len()),
        );
        return;
    }
    if !keyword_is(asm[1].text, "FIDELITY")
        || !keyword_is(asm[3].text, "CROSSOVER")
        || !keyword_is(asm[5].text, "WEIGHTS")
    {
        push_error_node(
            nodes,
            errors,
            asm[1].start,
            asm[5].end,
            Some(directive),
            SyntaxErrorCode::InvalidDirective,
            "MUTATOR clause order must be FIDELITY <q16.16> CROSSOVER <u16> WEIGHTS <9 weights>",
        );
    }
}

fn parse_gene_header(
    asm: &[AsmTok<'_>],
    nodes: &mut Vec<RelNode>,
    errors: &mut Vec<RelParseError>,
    nested: bool,
) {
    let (start, end) = span_all(asm);
    let header = push_node(
        nodes,
        CstNodeKind::GeneHeader,
        start,
        end,
        None,
        RelExtra::None,
    );
    if nested {
        push_error_node(
            nodes,
            errors,
            asm[0].start,
            asm[0].end,
            Some(header),
            SyntaxErrorCode::NestedGene,
            "nested GENE block: missing END for previous gene",
        );
    }
    let mut index = 2usize;
    if asm.len() < 2 {
        push_error_node(
            nodes,
            errors,
            asm[0].start,
            asm[0].end,
            Some(header),
            SyntaxErrorCode::InvalidGeneHeader,
            "GENE expects a name",
        );
        return;
    }
    if let Err(reason) = validate_gene_name(asm[1].text) {
        push_error_node(
            nodes,
            errors,
            asm[1].start,
            asm[1].end,
            Some(header),
            SyntaxErrorCode::InvalidGeneHeader,
            format!("invalid gene name `{}`: {reason}", asm[1].text),
        );
    }
    while index < asm.len() {
        let attribute = &asm[index];
        if keyword_is(attribute.text, "PRIORITY") || keyword_is(attribute.text, "COST") {
            if let Some(value) = asm.get(index + 1) {
                push_node(
                    nodes,
                    CstNodeKind::Attribute,
                    attribute.start,
                    value.end,
                    Some(header),
                    RelExtra::None,
                );
                let valid = if keyword_is(attribute.text, "PRIORITY") {
                    value.text.parse::<i16>().is_ok()
                } else {
                    parse_q16(value.text).is_ok_and(|cost| cost >= 0)
                };
                if !valid {
                    push_error_node(
                        nodes,
                        errors,
                        value.start,
                        value.end,
                        Some(header),
                        SyntaxErrorCode::InvalidAttribute,
                        if keyword_is(attribute.text, "PRIORITY") {
                            format!("invalid priority `{}` (expected i16)", value.text)
                        } else {
                            format!(
                                "invalid COST `{}` (expected non-negative Q16.16)",
                                value.text
                            )
                        },
                    );
                }
                index += 2;
            } else {
                push_error_node(
                    nodes,
                    errors,
                    attribute.start,
                    attribute.end,
                    Some(header),
                    SyntaxErrorCode::InvalidAttribute,
                    format!(
                        "{} expects an argument",
                        attribute.text.to_ascii_uppercase()
                    ),
                );
                index += 1;
            }
        } else if keyword_is(attribute.text, "WHEN") {
            let next = parse_when_clause(asm, index, header, nodes, errors);
            index = next;
        } else {
            push_error_node(
                nodes,
                errors,
                attribute.start,
                attribute.end,
                Some(header),
                SyntaxErrorCode::InvalidAttribute,
                format!(
                    "unknown GENE attribute `{}`",
                    attribute.text.to_ascii_uppercase()
                ),
            );
            index += 1;
        }
    }
}

fn parse_when_clause(
    asm: &[AsmTok<'_>],
    when_index: usize,
    header: usize,
    nodes: &mut Vec<RelNode>,
    errors: &mut Vec<RelParseError>,
) -> usize {
    let promoter = push_node(
        nodes,
        CstNodeKind::Promoter,
        asm[when_index].start,
        asm[when_index].end,
        Some(header),
        RelExtra::Promoter {
            condition_spans: Vec::new(),
        },
    );
    let mut condition_spans = Vec::new();
    let mut index = when_index + 1;
    if let Some(token) = asm.get(index)
        && (keyword_is(token.text, "ALL") || keyword_is(token.text, "ANY"))
    {
        index += 1;
    }
    let when_span = (asm[when_index].start, asm[when_index].end);
    if index >= asm.len() {
        let (start, end) = span_all(&asm[when_index..]);
        push_error_node(
            nodes,
            errors,
            start,
            end.max(when_span.1),
            Some(header),
            SyntaxErrorCode::InvalidPromoter,
            "WHEN requires a condition",
        );
        nodes[promoter].end = end.max(when_span.1);
        return asm.len();
    }
    loop {
        if index + 2 >= asm.len() {
            let error_start = asm.get(index).map(|tok| tok.start).unwrap_or(when_span.0);
            let error_end = asm.last().map(|tok| tok.end).unwrap_or(when_span.1);
            push_error_node(
                nodes,
                errors,
                error_start,
                error_end,
                Some(header),
                SyntaxErrorCode::InvalidPromoter,
                "condition must be `<source> <op> <threshold>`",
            );
            nodes[promoter].end = error_end.max(nodes[promoter].end);
            index = asm.len();
            break;
        }
        let source = &asm[index];
        let op = &asm[index + 1];
        let threshold = &asm[index + 2];
        condition_spans.push((source.start, source.end));
        if CompareOp::from_symbol(op.text).is_none() {
            push_error_node(
                nodes,
                errors,
                op.start,
                op.end,
                Some(header),
                SyntaxErrorCode::InvalidPromoter,
                format!("unknown comparator `{}`", op.text),
            );
        }
        if parse_q16(threshold.text).is_err() {
            push_error_node(
                nodes,
                errors,
                threshold.start,
                threshold.end,
                Some(header),
                SyntaxErrorCode::InvalidPromoter,
                format!("invalid threshold `{}`", threshold.text),
            );
        }
        index += 3;
        if index >= asm.len() {
            nodes[promoter].end = asm
                .last()
                .map(|tok| tok.end)
                .unwrap_or(nodes[promoter].end)
                .max(nodes[promoter].end);
            break;
        }
        let join = &asm[index];
        if !keyword_is(join.text, "AND") && !keyword_is(join.text, "OR") {
            push_error_node(
                nodes,
                errors,
                join.start,
                join.end,
                Some(header),
                SyntaxErrorCode::InvalidPromoter,
                format!(
                    "expected AND or OR between conditions, found `{}`",
                    join.text
                ),
            );
            nodes[promoter].end = asm
                .last()
                .map(|tok| tok.end)
                .unwrap_or(nodes[promoter].end)
                .max(nodes[promoter].end);
            index = asm.len();
            break;
        }
        index += 1;
        if index >= asm.len() {
            push_error_node(
                nodes,
                errors,
                join.start,
                join.end,
                Some(header),
                SyntaxErrorCode::InvalidPromoter,
                "trailing AND/OR without a condition",
            );
            nodes[promoter].end = join.end.max(nodes[promoter].end);
            break;
        }
    }
    nodes[promoter].extra = RelExtra::Promoter { condition_spans };
    index
}

fn parse_gene_line(
    asm: &[AsmTok<'_>],
    nodes: &mut Vec<RelNode>,
    errors: &mut Vec<RelParseError>,
) -> LineContext {
    let head = &asm[0];
    if keyword_is(head.text, "END") {
        push_node(
            nodes,
            CstNodeKind::End,
            head.start,
            head.end,
            None,
            RelExtra::None,
        );
        if asm.len() > 1 {
            let error_start = asm[1].start;
            let error_end = asm.last().map(|tok| tok.end).unwrap_or(error_start);
            push_error_node(
                nodes,
                errors,
                error_start,
                error_end,
                None,
                SyntaxErrorCode::UnexpectedToken,
                "unexpected tokens after END",
            );
        }
        return LineContext::Top;
    }
    if keyword_is(head.text, "GENE") {
        parse_gene_header(asm, nodes, errors, true);
        return LineContext::Gene;
    }
    if keyword_is(head.text, "CONST")
        || keyword_is(head.text, "NONCODING")
        || keyword_is(head.text, "MUTATOR")
    {
        let (start, end) = span_all(asm);
        push_error_node(
            nodes,
            errors,
            start,
            end,
            None,
            SyntaxErrorCode::DirectiveInsideGene,
            format!(
                "{} directive is only allowed outside GENE blocks",
                head.text.to_ascii_uppercase()
            ),
        );
        return LineContext::Gene;
    }

    let mut index = 0usize;
    if head.text.ends_with(':') {
        let name = &head.text[..head.text.len() - 1];
        if is_valid_label(name) {
            push_node(
                nodes,
                CstNodeKind::Label,
                head.start,
                head.end,
                None,
                RelExtra::None,
            );
        } else {
            push_error_node(
                nodes,
                errors,
                head.start,
                head.end,
                None,
                SyntaxErrorCode::InvalidLabel,
                format!("invalid label `{name}`"),
            );
        }
        index = 1;
        if index >= asm.len() {
            return LineContext::Gene;
        }
    }
    let rest = &asm[index..];
    let op_token = &rest[0];
    if keyword_is(op_token.text, ".word") || keyword_is(op_token.text, "WORD") {
        let (start, end) = span_all(rest);
        let instruction = push_node(
            nodes,
            CstNodeKind::Instruction,
            start,
            end,
            None,
            RelExtra::Instruction {
                opcode: None,
                is_word: true,
                expected_word_count: 1,
            },
        );
        if rest.len() != 2 {
            push_error_node(
                nodes,
                errors,
                op_token.start,
                end,
                Some(instruction),
                SyntaxErrorCode::InvalidWord,
                ".word expects one u32 value",
            );
        } else if !is_valid_u32_text(rest[1].text) {
            push_error_node(
                nodes,
                errors,
                rest[1].start,
                rest[1].end,
                Some(instruction),
                SyntaxErrorCode::InvalidWord,
                format!("invalid 32-bit word `{}`", rest[1].text),
            );
        }
        return LineContext::Gene;
    }
    if let Some(opcode) = Opcode::from_mnemonic(op_token.text) {
        let args = &rest[1..];
        let (start, end) = span_all(rest);
        let expected_word_count = 1 + pseudo_literal_count(opcode, args);
        let instruction = push_node(
            nodes,
            CstNodeKind::Instruction,
            start,
            end,
            None,
            RelExtra::Instruction {
                opcode: Some(opcode),
                is_word: false,
                expected_word_count,
            },
        );
        if let Err(issue) = validate_operands(opcode, op_token, args) {
            push_error_node(
                nodes,
                errors,
                issue.start,
                issue.end,
                Some(instruction),
                SyntaxErrorCode::InvalidOperand,
                issue.message,
            );
        }
        return LineContext::Gene;
    }
    if op_token.kind_hint == TokenKind::Directive && !keyword_is(op_token.text, ".word") {
        push_error_node(
            nodes,
            errors,
            op_token.start,
            span_all(rest).1,
            None,
            SyntaxErrorCode::UnknownDirective,
            format!("unknown directive `{}`", op_token.text),
        );
    } else {
        push_error_node(
            nodes,
            errors,
            op_token.start,
            span_all(rest).1,
            None,
            SyntaxErrorCode::UnknownMnemonic,
            format!("unknown mnemonic `{}`", op_token.text),
        );
    }
    LineContext::Gene
}

fn is_valid_label(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn is_valid_u32_text(text: &str) -> bool {
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        !hex.is_empty() && u32::from_str_radix(hex, 16).is_ok()
    } else {
        !text.is_empty() && text.parse::<u32>().is_ok()
    }
}

struct OperandIssue {
    start: usize,
    end: usize,
    message: String,
}

fn issue(tok: &AsmTok<'_>, message: impl Into<String>) -> OperandIssue {
    OperandIssue {
        start: tok.start,
        end: tok.end,
        message: message.into(),
    }
}

fn parse_register_text(text: &str) -> Option<u8> {
    let bytes = text.as_bytes();
    if bytes.len() < 2 || (bytes[0] != b'R' && bytes[0] != b'r') {
        return None;
    }
    let rest = &text[1..];
    if !rest.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value = rest.parse::<u8>().ok()?;
    if usize::from(value) < REGISTER_COUNT {
        Some(value)
    } else {
        None
    }
}

fn require_register(
    token: Option<&AsmTok<'_>>,
    fallback: &AsmTok<'_>,
    what: &str,
) -> Result<(), OperandIssue> {
    match token {
        None => Err(issue(fallback, format!("missing {what}"))),
        Some(tok) if parse_register_text(tok.text).is_none() => {
            Err(issue(tok, format!("invalid register `{}`", tok.text)))
        }
        Some(_) => Ok(()),
    }
}

fn require_value(token: Option<&AsmTok<'_>>, fallback: &AsmTok<'_>) -> Result<(), OperandIssue> {
    match token {
        None => Err(issue(fallback, "missing operand")),
        Some(tok) if parse_register_text(tok.text).is_some() => Ok(()),
        Some(tok) if parse_q16(tok.text).is_ok() => Ok(()),
        Some(tok) => Err(issue(tok, format!("invalid operand `{}`", tok.text))),
    }
}

fn require_channel(token: Option<&AsmTok<'_>>, fallback: &AsmTok<'_>) -> Result<(), OperandIssue> {
    match token {
        None => Err(issue(fallback, "missing channel operand")),
        Some(tok) if is_channel_token(tok.text) => Ok(()),
        Some(tok) => Err(issue(tok, format!("unknown channel `{}`", tok.text))),
    }
}

fn is_channel_token(text: &str) -> bool {
    if Channel::from_name(text).is_some() {
        return true;
    }
    text.parse::<u8>().is_ok_and(|value| value < 16)
}

fn is_scan_token(text: &str) -> bool {
    if ScanChannel::from_name(text).is_some() {
        return true;
    }
    text.parse::<u8>().is_ok_and(|value| value < 16)
}

fn expect_arg_count(
    opcode: Opcode,
    args: &[AsmTok<'_>],
    expected: usize,
    fallback: &AsmTok<'_>,
) -> Result<(), OperandIssue> {
    if args.len() == expected {
        Ok(())
    } else {
        Err(issue(
            fallback,
            format!(
                "{} expects {expected} operand(s), found {}",
                opcode.mnemonic(),
                args.len()
            ),
        ))
    }
}

fn validate_mem_operand(rest: &[AsmTok<'_>], fallback: &AsmTok<'_>) -> Result<(), OperandIssue> {
    if rest.first().map(|tok| tok.text) != Some("[") {
        return Err(issue(fallback, "expected `[`"));
    }
    if rest.last().map(|tok| tok.text) != Some("]") {
        return Err(issue(fallback, "expected `]`"));
    }
    if rest.len() < 2 {
        return Err(issue(fallback, "empty memory operand"));
    }
    let inner = &rest[1..rest.len() - 1];
    if inner.is_empty() {
        return Err(issue(fallback, "empty memory operand"));
    }
    if parse_register_text(inner[0].text).is_none() {
        return Err(issue(
            &inner[0],
            format!("invalid register `{}`", inner[0].text),
        ));
    }
    match inner.len() {
        1 => Ok(()),
        3 => {
            let sign = match inner[1].text {
                "+" => 1i32,
                "-" => -1i32,
                other => {
                    return Err(issue(
                        &inner[1],
                        format!("expected + or - in memory operand, found `{other}`"),
                    ));
                }
            };
            let value = inner[2].text.parse::<i32>().map_err(|_| {
                issue(
                    &inner[2],
                    format!("invalid memory offset `{}`", inner[2].text),
                )
            })?;
            let offset = value
                .checked_mul(sign)
                .ok_or_else(|| issue(&inner[2], "memory offset overflow"))?;
            if !(IMM14_MIN..=IMM14_MAX).contains(&offset) {
                return Err(issue(
                    &inner[2],
                    format!("memory offset {offset} does not fit in 14 bits"),
                ));
            }
            Ok(())
        }
        _ => Err(issue(
            fallback,
            "memory operand must be [Rbase] or [Rbase + offset]",
        )),
    }
}

fn validate_operands(
    opcode: Opcode,
    op_token: &AsmTok<'_>,
    args: &[AsmTok<'_>],
) -> Result<(), OperandIssue> {
    match opcode {
        Opcode::Add
        | Opcode::Sub
        | Opcode::Mul
        | Opcode::Div
        | Opcode::Min
        | Opcode::Max
        | Opcode::And
        | Opcode::Or => {
            expect_arg_count(opcode, args, 3, op_token)?;
            require_register(args.first(), op_token, "destination register")?;
            require_value(args.get(1), op_token)?;
            require_value(args.get(2), op_token)
        }
        Opcode::Cmp => {
            expect_arg_count(opcode, args, 2, op_token)?;
            require_value(args.first(), op_token)?;
            require_value(args.get(1), op_token)
        }
        Opcode::Not => {
            expect_arg_count(opcode, args, 2, op_token)?;
            require_register(args.first(), op_token, "destination register")?;
            require_value(args.get(1), op_token)
        }
        Opcode::Jmp | Opcode::Jeq | Opcode::Jne | Opcode::Jlt | Opcode::Jge => {
            expect_arg_count(opcode, args, 1, op_token)?;
            let token = &args[0];
            if token.text.parse::<usize>().is_ok() || is_valid_label(token.text) {
                Ok(())
            } else {
                Err(issue(
                    token,
                    format!("invalid jump target `{}`", token.text),
                ))
            }
        }
        Opcode::Skip | Opcode::Halt | Opcode::Replicate | Opcode::Divide => {
            expect_arg_count(opcode, args, 0, op_token)
        }
        Opcode::Load => {
            if args.len() < 2 {
                return Err(issue(
                    op_token,
                    "LOAD expects a destination register and an operand",
                ));
            }
            require_register(args.first(), op_token, "destination register")?;
            let rest = &args[1..];
            if keyword_is(rest[0].text, "POOL") {
                if rest.len() != 4
                    || rest[1].text != "["
                    || rest[3].text != "]"
                    || rest[2].text.parse::<u16>().is_err()
                {
                    return Err(issue(&rest[0], "expected POOL[index]"));
                }
                Ok(())
            } else if let Some(imm) = rest[0].text.strip_prefix('#') {
                if rest.len() != 1 {
                    return Err(issue(&rest[1], "unexpected tokens after LOAD immediate"));
                }
                let value = imm
                    .parse::<i32>()
                    .map_err(|_| issue(&rest[0], format!("invalid immediate `{imm}`")))?;
                if !(IMM14_MIN..=IMM14_MAX).contains(&value) {
                    return Err(issue(
                        &rest[0],
                        format!("immediate {value} does not fit in signed 14 bits"),
                    ));
                }
                Ok(())
            } else if rest[0].text == "[" {
                validate_mem_operand(rest, &rest[0])
            } else if rest.len() == 1 {
                if parse_q16(rest[0].text).is_ok() {
                    Ok(())
                } else {
                    Err(issue(
                        &rest[0],
                        format!("invalid literal `{}`", rest[0].text),
                    ))
                }
            } else {
                Err(issue(&rest[0], "malformed LOAD operand"))
            }
        }
        Opcode::Store => {
            if args.len() < 3 {
                return Err(issue(
                    op_token,
                    "STORE expects a source register and [base + offset]",
                ));
            }
            require_register(args.first(), op_token, "source register")?;
            let rest = &args[1..];
            if rest[0].text != "[" {
                return Err(issue(&rest[0], "STORE expects [base + offset]"));
            }
            validate_mem_operand(rest, &rest[0])
        }
        Opcode::Inc | Opcode::Dec => match args.len() {
            1 => require_register(args.first(), op_token, "register"),
            2 => {
                require_register(args.first(), op_token, "destination register")?;
                require_register(args.get(1), op_token, "source register")
            }
            _ => Err(issue(
                op_token,
                format!("{} expects 1 or 2 register operands", opcode.mnemonic()),
            )),
        },
        Opcode::Sense | Opcode::Gradient => {
            expect_arg_count(opcode, args, 3, op_token)?;
            if args[1].text != "->" {
                let mnemonic = opcode.mnemonic();
                return Err(issue(
                    &args[1],
                    format!("{mnemonic} syntax is `{mnemonic} CHANNEL -> Rd`"),
                ));
            }
            require_channel(args.first(), op_token)?;
            require_register(args.get(2), op_token, "destination register")
        }
        Opcode::Scan => {
            expect_arg_count(opcode, args, 3, op_token)?;
            if args[1].text != "->" {
                return Err(issue(&args[1], "SCAN syntax is `SCAN KIND -> Rd`"));
            }
            if !is_scan_token(args[0].text) {
                return Err(issue(
                    &args[0],
                    format!("unknown scan kind `{}`", args[0].text),
                ));
            }
            require_register(args.get(2), op_token, "destination register")
        }
        Opcode::Move => {
            expect_arg_count(opcode, args, 2, op_token)?;
            require_value(args.first(), op_token)?;
            require_value(args.get(1), op_token)
        }
        Opcode::Rotate
        | Opcode::Thrust
        | Opcode::Attach
        | Opcode::Detach
        | Opcode::Repair
        | Opcode::Reinforce
        | Opcode::Puncture
        | Opcode::Exchange => {
            expect_arg_count(opcode, args, 1, op_token)?;
            require_value(args.first(), op_token)
        }
        Opcode::Absorb | Opcode::Synthesize | Opcode::Emit => {
            expect_arg_count(opcode, args, 2, op_token)?;
            require_channel(args.first(), op_token)?;
            require_value(args.get(1), op_token)
        }
        Opcode::Convert => {
            expect_arg_count(opcode, args, 3, op_token)?;
            require_value(args.first(), op_token)?;
            require_channel(args.get(1), op_token)?;
            require_channel(args.get(2), op_token)
        }
        Opcode::Receive => {
            expect_arg_count(opcode, args, 3, op_token)?;
            if args[1].text != "->" {
                return Err(issue(&args[1], "RECEIVE syntax is `RECEIVE SLOT -> Rd`"));
            }
            let slot = args[0]
                .text
                .parse::<u8>()
                .map_err(|_| issue(&args[0], format!("invalid 4-bit index `{}`", args[0].text)))?;
            if slot > 15 {
                return Err(issue(
                    &args[0],
                    format!("index {slot} is out of range 0..15"),
                ));
            }
            require_register(args.get(2), op_token, "destination register")
        }
        Opcode::Transfer => {
            expect_arg_count(opcode, args, 3, op_token)?;
            require_value(args.first(), op_token)?;
            require_value(args.get(1), op_token)?;
            require_channel(args.get(2), op_token)
        }
        Opcode::Digest => {
            expect_arg_count(opcode, args, 2, op_token)?;
            require_value(args.first(), op_token)?;
            require_value(args.get(1), op_token)
        }
        Opcode::Express | Opcode::Silence => {
            expect_arg_count(opcode, args, 1, op_token)?;
            let token = &args[0];
            if let Ok(index) = token.text.parse::<u16>() {
                if index > 0x3FFF {
                    return Err(issue(
                        token,
                        format!("gene index {index} does not fit in 14 bits"),
                    ));
                }
                Ok(())
            } else {
                validate_gene_name(token.text).map_err(|reason| {
                    issue(
                        token,
                        format!("invalid gene name `{}`: {reason}", token.text),
                    )
                })
            }
        }
        Opcode::Integrate => {
            expect_arg_count(opcode, args, 1, op_token)?;
            let token = &args[0];
            let value = token.text.parse::<u16>().map_err(|_| {
                issue(
                    token,
                    format!("invalid unsigned immediate `{}`", token.text),
                )
            })?;
            if value > 0x3FFF {
                return Err(issue(
                    token,
                    format!("immediate {value} does not fit in 14 bits"),
                ));
            }
            Ok(())
        }
    }
}

fn value_literal_count(token: Option<&AsmTok<'_>>) -> usize {
    match token {
        Some(tok) if parse_register_text(tok.text).is_some() => 0,
        Some(_) => 1,
        None => 0,
    }
}

fn pseudo_literal_count(opcode: Opcode, args: &[AsmTok<'_>]) -> usize {
    match opcode {
        Opcode::Add
        | Opcode::Sub
        | Opcode::Mul
        | Opcode::Div
        | Opcode::Min
        | Opcode::Max
        | Opcode::And
        | Opcode::Or => value_literal_count(args.get(1)) + value_literal_count(args.get(2)),
        Opcode::Cmp => value_literal_count(args.first()) + value_literal_count(args.get(1)),
        Opcode::Not => value_literal_count(args.get(1)),
        Opcode::Move => value_literal_count(args.first()) + value_literal_count(args.get(1)),
        Opcode::Rotate
        | Opcode::Thrust
        | Opcode::Attach
        | Opcode::Detach
        | Opcode::Repair
        | Opcode::Reinforce
        | Opcode::Puncture
        | Opcode::Exchange => value_literal_count(args.first()),
        Opcode::Absorb | Opcode::Synthesize | Opcode::Emit => value_literal_count(args.get(1)),
        Opcode::Convert => value_literal_count(args.first()),
        Opcode::Transfer | Opcode::Digest => {
            value_literal_count(args.first()) + value_literal_count(args.get(1))
        }
        _ => 0,
    }
}
