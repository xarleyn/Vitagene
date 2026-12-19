//! Concrete syntax tree for assembly source.
//!
//! The tree keeps a flat node table with parent/child links, the lossless
//! token stream, the line index and recovery diagnostics. Spans are UTF-8
//! byte ranges; line/column and UTF-16 offsets are derived through
//! [`LineIndex`].

use vitagene_genome::Opcode;

use super::line_index::{LineIndex, Position};
use super::token::{SourceSpan, Token, TokenKind};

/// Kind of a concrete syntax tree node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CstNodeKind {
    /// Document root covering the entire source.
    Root,
    /// `GENE ... END` block.
    Gene,
    /// A single `GENE <Name> ...` header line.
    GeneHeader,
    /// `WHEN ...` promoter clause.
    Promoter,
    /// Gene header attribute (`PRIORITY`, `COST`).
    Attribute,
    /// One instruction or `.word` pseudo-instruction.
    Instruction,
    /// Label definition.
    Label,
    /// Top-level directive (`CONST`, `NONCODING`, `MUTATOR`).
    Directive,
    /// `END` line closing a gene.
    End,
    /// Comment line or trailing comment.
    Comment,
    /// Syntax error node preserving invalid source text.
    Error,
}

/// Deterministic parser-recovery error code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SyntaxErrorCode {
    /// Token does not fit the current grammar position.
    UnexpectedToken,
    /// Instruction mnemonic is not an ISA v1 opcode.
    UnknownMnemonic,
    /// `GENE` appeared while a previous gene was still open.
    NestedGene,
    /// A `GENE` block reached EOF without `END`.
    MissingEnd,
    /// `END` appeared outside a `GENE` block.
    EndWithoutGene,
    /// Top-level directive appeared inside a `GENE` block.
    DirectiveInsideGene,
    /// Directive or top-level statement has malformed operands.
    InvalidDirective,
    /// `.word` directive has malformed operands.
    InvalidWord,
    /// `GENE` header is missing a name or has malformed attributes.
    InvalidGeneHeader,
    /// Unknown or malformed gene header attribute.
    InvalidAttribute,
    /// Malformed `WHEN` promoter clause.
    InvalidPromoter,
    /// Label or line prefix is malformed.
    InvalidLabel,
    /// Dot directive is not supported by ISA v1 assembly.
    UnknownDirective,
    /// Instruction operands do not match the opcode's operand grammar.
    InvalidOperand,
}

impl SyntaxErrorCode {
    /// Stable machine-readable code string.
    pub const fn as_str(self) -> &'static str {
        match self {
            SyntaxErrorCode::UnexpectedToken => "syntax.unexpected-token",
            SyntaxErrorCode::UnknownMnemonic => "syntax.unknown-mnemonic",
            SyntaxErrorCode::NestedGene => "syntax.nested-gene",
            SyntaxErrorCode::MissingEnd => "syntax.missing-end",
            SyntaxErrorCode::EndWithoutGene => "syntax.end-without-gene",
            SyntaxErrorCode::DirectiveInsideGene => "syntax.directive-inside-gene",
            SyntaxErrorCode::InvalidDirective => "syntax.invalid-directive",
            SyntaxErrorCode::InvalidWord => "syntax.invalid-word",
            SyntaxErrorCode::InvalidGeneHeader => "syntax.invalid-gene-header",
            SyntaxErrorCode::InvalidAttribute => "syntax.invalid-attribute",
            SyntaxErrorCode::InvalidPromoter => "syntax.invalid-promoter",
            SyntaxErrorCode::InvalidLabel => "syntax.invalid-label",
            SyntaxErrorCode::UnknownDirective => "syntax.unknown-directive",
            SyntaxErrorCode::InvalidOperand => "syntax.invalid-operand",
        }
    }
}

/// One parser-recovery error with a source span and stable code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// Source byte range attributed to the error.
    pub span: SourceSpan,
    /// Stable error code.
    pub code: SyntaxErrorCode,
    /// Deterministic human-readable message.
    pub message: String,
}

impl ParseError {
    /// Construct a parse error.
    pub fn new(span: SourceSpan, code: SyntaxErrorCode, message: impl Into<String>) -> Self {
        Self {
            span,
            code,
            message: message.into(),
        }
    }
}

/// Kind of an instruction CST node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstructionInfo {
    /// Decoded ISA v1 opcode, or `None` for `.word` pseudo-instructions.
    pub opcode: Option<Opcode>,
    /// True for `.word <u32>` instead of a mnemonic instruction.
    pub is_word: bool,
    /// Number of compiled words this source instruction is expected to emit.
    ///
    /// This is derived from the parsed operands and the assembler's documented
    /// pseudo-instruction expansion rules; [`crate::syntax::mapping::SourceMap`]
    /// verifies it against the compiled gene length.
    pub expected_word_count: usize,
}

/// One concrete syntax tree node with its source extent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CstNode {
    /// Node kind.
    pub kind: CstNodeKind,
    /// Source byte range covered by the node.
    pub span: SourceSpan,
}

impl CstNode {
    /// Construct a CST node.
    pub const fn new(kind: CstNodeKind, span: SourceSpan) -> Self {
        Self { kind, span }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct NodeExtra {
    pub(crate) instruction: Option<InstructionInfo>,
    pub(crate) promoter_condition_spans: Vec<SourceSpan>,
}

/// Concrete syntax tree with lossless tokens and parent/child links.
#[derive(Debug, Clone, Default)]
pub struct Cst {
    nodes: Vec<CstNode>,
    children: Vec<Vec<usize>>,
    parents: Vec<Option<usize>>,
    extras: Vec<NodeExtra>,
    tokens: Vec<Token>,
    source: String,
    line_index: LineIndex,
    errors: Vec<ParseError>,
    revision: u64,
}

impl PartialEq for Cst {
    fn eq(&self, other: &Self) -> bool {
        self.nodes == other.nodes
            && self.children == other.children
            && self.parents == other.parents
            && self.extras == other.extras
            && self.tokens == other.tokens
            && self.source == other.source
            && self.line_index == other.line_index
            && self.errors == other.errors
    }
}

impl Eq for Cst {}

impl Cst {
    /// Construct a flat tree from semantic nodes (backward-compatible
    /// constructor).
    pub fn new(nodes: Vec<CstNode>) -> Self {
        let count = nodes.len();
        Self {
            nodes,
            children: vec![Vec::new(); count],
            parents: vec![None; count],
            extras: vec![NodeExtra::default(); count],
            tokens: Vec::new(),
            source: String::new(),
            line_index: LineIndex::default(),
            errors: Vec::new(),
            revision: 0,
        }
    }

    /// Empty tree.
    pub fn empty() -> Self {
        Self::default()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_parts(
        nodes: Vec<CstNode>,
        children: Vec<Vec<usize>>,
        parents: Vec<Option<usize>>,
        extras: Vec<NodeExtra>,
        tokens: Vec<Token>,
        source: String,
        line_index: LineIndex,
        errors: Vec<ParseError>,
        revision: u64,
    ) -> Self {
        Self {
            nodes,
            children,
            parents,
            extras,
            tokens,
            source,
            line_index,
            errors,
            revision,
        }
    }

    /// Nodes in creation/source order.
    pub fn nodes(&self) -> &[CstNode] {
        &self.nodes
    }

    /// Number of nodes.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// True when the tree has no nodes.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Full source text this tree was parsed from.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Revision counter (0 for a fresh parse, monotonic for incremental edits).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Lossless token stream including the trailing [`TokenKind::Eof`].
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }

    /// Line index for this tree's source.
    pub fn line_index(&self) -> &LineIndex {
        &self.line_index
    }

    /// Parser-recovery diagnostics in deterministic source order.
    pub fn errors(&self) -> &[ParseError] {
        &self.errors
    }

    /// Alias for [`Cst::errors`].
    pub fn parse_errors(&self) -> &[ParseError] {
        &self.errors
    }

    /// Root node (index 0 for parsed trees).
    pub fn root(&self) -> Option<&CstNode> {
        self.root_index().and_then(|index| self.nodes.get(index))
    }

    /// Index of the root node.
    pub fn root_index(&self) -> Option<usize> {
        self.nodes
            .iter()
            .position(|node| node.kind == CstNodeKind::Root)
    }

    /// Node at `index`.
    pub fn node(&self, index: usize) -> Option<&CstNode> {
        self.nodes.get(index)
    }

    /// Direct child node indices.
    pub fn children(&self, index: usize) -> &[usize] {
        self.children.get(index).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Parent node index.
    pub fn parent(&self, index: usize) -> Option<usize> {
        self.parents.get(index).copied().flatten()
    }

    /// All descendant node indices in deterministic depth-first order.
    pub fn descendants(&self, index: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut stack: Vec<usize> = self.children(index).iter().rev().copied().collect();
        while let Some(child) = stack.pop() {
            out.push(child);
            for &next in self.children(child).iter().rev() {
                stack.push(next);
            }
        }
        out
    }

    /// Iterate over all nodes of a given kind in node-table order.
    pub fn nodes_of_kind(&self, kind: CstNodeKind) -> impl Iterator<Item = (usize, &CstNode)> + '_ {
        self.nodes
            .iter()
            .enumerate()
            .filter(move |(_, node)| node.kind == kind)
    }

    /// First node of a given kind.
    pub fn find_first(&self, kind: CstNodeKind) -> Option<(usize, &CstNode)> {
        self.nodes_of_kind(kind).next()
    }

    /// Source text covered by a node.
    pub fn node_text(&self, index: usize) -> Option<&str> {
        let node = self.nodes.get(index)?;
        self.source.get(node.span.start..node.span.end)
    }

    /// Instruction metadata for an [`CstNodeKind::Instruction`] node.
    pub fn instruction_info(&self, index: usize) -> Option<&InstructionInfo> {
        self.extras.get(index)?.instruction.as_ref()
    }

    /// Source spans of the individual promoter condition sources (for
    /// example `ACTIVE:3`) on a [`CstNodeKind::Promoter`] node.
    pub fn promoter_condition_spans(&self, index: usize) -> &[SourceSpan] {
        self.extras
            .get(index)
            .map(|extra| extra.promoter_condition_spans.as_slice())
            .unwrap_or(&[])
    }

    /// Deepest non-empty node containing `offset`.
    pub fn node_at(&self, offset: usize) -> Option<usize> {
        let mut best: Option<(usize, usize)> = None; // (index, span len)
        for (index, node) in self.nodes.iter().enumerate() {
            if node.span.is_empty() || !node.span.contains(offset) {
                continue;
            }
            let len = node.span.len();
            let replace = match best {
                None => true,
                Some((_, best_len)) => len <= best_len,
            };
            if replace {
                best = Some((index, len));
            }
        }
        best.map(|(index, _)| index).or_else(|| {
            if offset == self.source.len() {
                self.root_index()
            } else {
                None
            }
        })
    }

    /// Token covering `offset`.
    ///
    /// Half-open spans mean a boundary offset belongs to the token starting
    /// at that offset. `offset == source.len()` returns the zero-width EOF
    /// token; offsets past EOF return `None`.
    pub fn token_at(&self, offset: usize) -> Option<&Token> {
        if offset > self.source.len() || self.tokens.is_empty() {
            return None;
        }
        let probe = self
            .tokens
            .partition_point(|token| token.span.start <= offset);
        let index = probe.checked_sub(1)?;
        let token = &self.tokens[index];
        if token.span.contains(offset)
            || (token.kind == TokenKind::Eof && token.span.start == offset)
        {
            Some(token)
        } else {
            None
        }
    }

    /// Index into [`Cst::tokens`] of the token covering `offset`.
    pub fn token_index_at(&self, offset: usize) -> Option<usize> {
        if offset > self.source.len() || self.tokens.is_empty() {
            return None;
        }
        let probe = self
            .tokens
            .partition_point(|token| token.span.start <= offset);
        let index = probe.checked_sub(1)?;
        let token = &self.tokens[index];
        if token.span.contains(offset)
            || (token.kind == TokenKind::Eof && token.span.start == offset)
        {
            Some(index)
        } else {
            None
        }
    }

    /// Tokens whose spans lie inside `span`.
    pub fn tokens_in(&self, span: SourceSpan) -> impl Iterator<Item = &Token> + '_ {
        self.tokens
            .iter()
            .filter(move |token| token.kind != TokenKind::Eof && span.contains_span(token.span))
    }

    /// Position (line/column/UTF-16) for a byte offset.
    pub fn position(&self, byte_offset: usize) -> Position {
        self.line_index.position(&self.source, byte_offset)
    }

    /// UTF-16 code-unit offset for a byte offset.
    pub fn utf16_offset(&self, byte_offset: usize) -> usize {
        self.line_index.utf16_offset(&self.source, byte_offset)
    }

    /// Reconstruct the source text by concatenating the token stream.
    pub fn lossless_text(&self) -> String {
        let mut out = String::with_capacity(self.source.len());
        for token in &self.tokens {
            out.push_str(token.text(&self.source));
        }
        out
    }

    /// Verify that the token stream is a contiguous, lossless cover of the
    /// source. Useful for tests and diagnostics.
    pub fn is_lossless(&self) -> bool {
        if self.tokens.is_empty() {
            return self.source.is_empty();
        }
        let mut cursor = 0usize;
        let last = self.tokens.len() - 1;
        for (index, token) in self.tokens.iter().enumerate() {
            if token.span.start != cursor || token.span.end < token.span.start {
                return false;
            }
            if index == last {
                if token.kind != TokenKind::Eof
                    || token.span.start != self.source.len()
                    || token.span.end != self.source.len()
                    || token.span.start != cursor
                {
                    return false;
                }
            } else {
                if token.kind == TokenKind::Eof || token.span.start == token.span.end {
                    return false;
                }
                cursor = token.span.end;
            }
        }
        cursor == self.source.len()
    }
}
