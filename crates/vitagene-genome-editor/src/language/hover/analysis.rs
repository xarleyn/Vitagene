//! Read-only document analysis helpers shared by hover, signature help and
//! navigation.
//!
//! The analysis is rebuilt from the source on demand through the lossless
//! parser. It never mutates the document and never guesses compiled addresses
//! when a [`crate::syntax::SourceMap`] is unverified.

use vitagene_genome::{MUTATION_KIND_NAMES, Opcode, parse_q16};

use crate::syntax::{Cst, CstNodeKind, Parser, Position, SourceMap, SourceSpan, Token};

/// Maximum label name length accepted by the assembly grammar.
pub(crate) const MAX_LABEL_NAME_LEN: usize = 64;

/// One parsed promoter condition from a `WHEN` clause.
#[derive(Debug, Clone)]
pub(crate) struct ConditionInfo {
    pub(crate) source_text: String,
    pub(crate) operator_text: String,
    pub(crate) threshold_text: String,
    pub(crate) threshold_raw: Option<i32>,
    pub(crate) span: SourceSpan,
}

/// Parsed promoter metadata for a gene header.
#[derive(Debug, Clone)]
pub(crate) struct PromoterInfo {
    pub(crate) logic: &'static str,
    pub(crate) conditions: Vec<ConditionInfo>,
}

impl PromoterInfo {
    pub(crate) fn summary(&self) -> String {
        if self.conditions.is_empty() {
            return "always true (constitutive; no WHEN conditions)".to_string();
        }
        let joiner = match self.logic {
            "ANY" => " OR ",
            _ => " AND ",
        };
        let body = self
            .conditions
            .iter()
            .map(|condition| {
                let threshold = condition
                    .threshold_raw
                    .map(vitagene_genome::format_q16)
                    .unwrap_or_else(|| condition.threshold_text.clone());
                format!(
                    "{} {} {}",
                    condition.source_text, condition.operator_text, threshold
                )
            })
            .collect::<Vec<_>>()
            .join(joiner);
        format!("{} ({})", self.logic, body)
    }
}

/// One label definition inside a gene.
#[derive(Debug, Clone)]
pub(crate) struct LabelInfo {
    pub(crate) name: String,
    /// Full label token span including the trailing `:`.
    pub(crate) span: SourceSpan,
    /// Label name span without the trailing `:`.
    pub(crate) name_span: SourceSpan,
}

/// Parsed metadata for one `GENE ... END` block.
#[derive(Debug, Clone)]
pub(crate) struct GeneInfo {
    /// 0-based gene index in source / compiled genome order.
    pub(crate) index: usize,
    pub(crate) node_index: usize,
    pub(crate) name: String,
    pub(crate) name_span: SourceSpan,
    pub(crate) priority: i16,
    pub(crate) cost_raw: i32,
    pub(crate) promoter: PromoterInfo,
    pub(crate) instruction_nodes: Vec<usize>,
    pub(crate) expected_word_count: usize,
    pub(crate) labels: Vec<LabelInfo>,
}

impl GeneInfo {
    pub(crate) fn instruction_count(&self) -> usize {
        self.instruction_nodes.len()
    }

    pub(crate) fn instruction_index_for_node(&self, node_index: usize) -> Option<usize> {
        self.instruction_nodes
            .iter()
            .position(|candidate| *candidate == node_index)
    }

    /// Number of instruction nodes starting before `offset`.
    pub(crate) fn instruction_index_before(&self, cst: &Cst, offset: usize) -> usize {
        self.instruction_nodes
            .iter()
            .filter(|&&node_index| {
                cst.node(node_index)
                    .is_some_and(|node| node.span.start < offset)
            })
            .count()
    }

    /// Sum of expected compiled words for instructions starting before
    /// `offset`.
    pub(crate) fn expected_words_before(&self, cst: &Cst, offset: usize) -> usize {
        self.instruction_nodes
            .iter()
            .filter_map(|&node_index| {
                let node = cst.node(node_index)?;
                if node.span.start >= offset {
                    return None;
                }
                cst.instruction_info(node_index)
                    .map(|info| info.expected_word_count)
            })
            .sum()
    }
}

/// Kind of a top-level directive recognized by the assembly grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DirectiveKind {
    Const,
    Noncoding,
    Mutator,
    Unknown,
}

/// Parsed top-level directive (`CONST`, `NONCODING`, `MUTATOR`).
#[derive(Debug, Clone)]
pub(crate) struct DirectiveInfo {
    pub(crate) node_index: usize,
    pub(crate) kind: DirectiveKind,
    pub(crate) span: SourceSpan,
    pub(crate) keyword_span: SourceSpan,
    pub(crate) keyword_text: String,
    pub(crate) constant_index: Option<usize>,
    pub(crate) value_raw: Option<i32>,
}

/// Parsed document snapshot used by all language features in this module.
pub(crate) struct Analysis {
    pub(crate) cst: Cst,
    pub(crate) genes: Vec<GeneInfo>,
    pub(crate) directives: Vec<DirectiveInfo>,
}

impl Analysis {
    pub(crate) fn new(source: &str) -> Self {
        let cst = Parser::new().parse(source);
        let mut genes = Vec::new();
        for (gene_index, (gene_node, gene_node_data)) in
            cst.nodes_of_kind(CstNodeKind::Gene).enumerate()
        {
            let header_node = cst
                .children(gene_node)
                .iter()
                .copied()
                .find(|&child| {
                    cst.node(child)
                        .is_some_and(|node| node.kind == CstNodeKind::GeneHeader)
                })
                .unwrap_or(gene_node);
            let header_span = cst
                .node(header_node)
                .map(|node| node.span)
                .unwrap_or(gene_node_data.span);
            let header_tokens = significant_tokens_in_span(&cst, header_span);
            let mut name = String::new();
            let mut name_span = SourceSpan::new(header_span.start, header_span.start);
            if let Some(token) = header_tokens.get(1) {
                name = token.text(cst.source()).to_string();
                name_span = token.span;
            }
            let (priority, cost_raw, promoter) = parse_gene_header(&cst, &header_tokens);

            let mut instruction_nodes = Vec::new();
            let mut expected_word_count = 0usize;
            let mut labels = Vec::new();
            for &child in cst.children(gene_node) {
                let Some(node) = cst.node(child) else {
                    continue;
                };
                match node.kind {
                    CstNodeKind::Instruction => {
                        instruction_nodes.push(child);
                        if let Some(info) = cst.instruction_info(child) {
                            expected_word_count =
                                expected_word_count.saturating_add(info.expected_word_count);
                        }
                    }
                    CstNodeKind::Label => {
                        let text = cst.node_text(child).unwrap_or("");
                        let (name, name_end) = match text.strip_suffix(':') {
                            Some(stripped) => (stripped, node.span.end.saturating_sub(1)),
                            None => (text, node.span.end),
                        };
                        labels.push(LabelInfo {
                            name: name.to_string(),
                            span: node.span,
                            name_span: SourceSpan::new(node.span.start, name_end),
                        });
                    }
                    _ => {}
                }
            }
            genes.push(GeneInfo {
                index: gene_index,
                node_index: gene_node,
                name,
                name_span,
                priority,
                cost_raw,
                promoter,
                instruction_nodes,
                expected_word_count,
                labels,
            });
        }

        let mut directives = Vec::new();
        let mut constant_count = 0usize;
        for (node_index, node) in cst.nodes_of_kind(CstNodeKind::Directive) {
            let tokens = significant_tokens_in_span(&cst, node.span);
            let Some(keyword) = tokens.first().copied() else {
                continue;
            };
            let keyword_text = keyword.text(cst.source()).to_string();
            let kind = match keyword_text.to_ascii_uppercase().as_str() {
                "CONST" => DirectiveKind::Const,
                "NONCODING" => DirectiveKind::Noncoding,
                "MUTATOR" => DirectiveKind::Mutator,
                _ => DirectiveKind::Unknown,
            };
            let constant_index = if kind == DirectiveKind::Const {
                let index = constant_count;
                constant_count += 1;
                Some(index)
            } else {
                None
            };
            let value_raw = if kind == DirectiveKind::Const {
                tokens
                    .get(1)
                    .and_then(|token| parse_q16(token.text(cst.source())).ok())
            } else {
                None
            };
            directives.push(DirectiveInfo {
                node_index,
                kind,
                span: node.span,
                keyword_span: keyword.span,
                keyword_text,
                constant_index,
                value_raw,
            });
        }

        Self {
            cst,
            genes,
            directives,
        }
    }

    pub(crate) fn source(&self) -> &str {
        self.cst.source()
    }

    pub(crate) fn gene_for_offset(&self, offset: usize) -> Option<&GeneInfo> {
        let node_index = enclosing_node_of_kind(&self.cst, offset, CstNodeKind::Gene)?;
        self.genes.iter().find(|gene| gene.node_index == node_index)
    }

    pub(crate) fn gene_for_node(&self, node_index: usize) -> Option<&GeneInfo> {
        let mut current = Some(node_index);
        while let Some(index) = current {
            let node = self.cst.node(index)?;
            if node.kind == CstNodeKind::Gene {
                return self.genes.iter().find(|gene| gene.node_index == index);
            }
            current = self.cst.parent(index);
        }
        None
    }

    pub(crate) fn genes_named(&self, name: &str) -> Vec<&GeneInfo> {
        self.genes.iter().filter(|gene| gene.name == name).collect()
    }

    pub(crate) fn gene_by_index(&self, index: usize) -> Option<&GeneInfo> {
        self.genes.get(index)
    }

    pub(crate) fn directive_for_node(&self, node_index: usize) -> Option<&DirectiveInfo> {
        self.directives
            .iter()
            .find(|directive| directive.node_index == node_index)
    }

    pub(crate) fn position(&self, offset: usize) -> Position {
        self.cst.position(offset)
    }

    /// Build a source map, verifying compiled word addresses when the source
    /// currently assembles. Unverified mappings keep `pc` unset.
    pub(crate) fn build_source_map(&self) -> SourceMap {
        let genome = vitagene_genome::assemble(self.source()).ok();
        SourceMap::build(&self.cst, genome.as_ref())
    }
}

fn parse_gene_header(cst: &Cst, tokens: &[&Token]) -> (i16, i32, PromoterInfo) {
    let mut priority = 0i16;
    let mut cost_raw = 0i32;
    let mut logic: Option<&'static str> = None;
    let mut join_logic: Option<&'static str> = None;
    let mut conditions = Vec::new();
    let mut index = 2usize;

    while index < tokens.len() {
        let token = tokens[index];
        let text = token.text(cst.source());
        match text.to_ascii_uppercase().as_str() {
            "PRIORITY" => {
                if let Some(value) = tokens.get(index + 1)
                    && let Ok(parsed) = value.text(cst.source()).parse::<i16>()
                {
                    priority = parsed;
                }
                index += 2;
            }
            "COST" => {
                if let Some(value) = tokens.get(index + 1)
                    && let Ok(parsed) = parse_q16(value.text(cst.source()))
                {
                    cost_raw = parsed;
                }
                index += 2;
            }
            "WHEN" => {
                index += 1;
                if let Some(next) = tokens.get(index) {
                    let keyword = next.text(cst.source()).to_ascii_uppercase();
                    if keyword == "ALL" {
                        logic = Some("ALL");
                        index += 1;
                    } else if keyword == "ANY" {
                        logic = Some("ANY");
                        index += 1;
                    }
                }
                loop {
                    if index + 2 >= tokens.len() {
                        break;
                    }
                    let source_token = tokens[index];
                    let op_token = tokens[index + 1];
                    let threshold_token = tokens[index + 2];
                    let source_text = source_token.text(cst.source()).to_string();
                    conditions.push(ConditionInfo {
                        source_text,
                        operator_text: op_token.text(cst.source()).to_string(),
                        threshold_text: threshold_token.text(cst.source()).to_string(),
                        threshold_raw: parse_q16(threshold_token.text(cst.source())).ok(),
                        span: SourceSpan::new(source_token.span.start, threshold_token.span.end),
                    });
                    index += 3;
                    if index >= tokens.len() {
                        break;
                    }
                    let join = tokens[index].text(cst.source()).to_ascii_uppercase();
                    if join == "AND" {
                        join_logic = Some("ALL");
                        index += 1;
                    } else if join == "OR" {
                        join_logic = Some("ANY");
                        index += 1;
                    } else {
                        break;
                    }
                }
            }
            _ => index += 1,
        }
    }

    let resolved_logic = logic.or(join_logic).unwrap_or("ALL");
    (
        priority,
        cost_raw,
        PromoterInfo {
            logic: resolved_logic,
            conditions,
        },
    )
}

/// Tokens whose spans lie inside `span`, using binary search over the
/// contiguous token stream.
pub(crate) fn tokens_in_span(cst: &Cst, span: SourceSpan) -> &[Token] {
    let tokens = cst.tokens();
    if tokens.is_empty() || span.start > span.end {
        return &[];
    }
    let start = tokens.partition_point(|token| token.span.start < span.start);
    let end = tokens.partition_point(|token| token.span.end <= span.end);
    if start <= end && end <= tokens.len() {
        &tokens[start..end]
    } else {
        &[]
    }
}

pub(crate) fn significant_tokens_in_span(cst: &Cst, span: SourceSpan) -> Vec<&Token> {
    tokens_in_span(cst, span)
        .iter()
        .filter(|token| token.kind.is_significant())
        .collect()
}

/// Walk from the deepest node containing `offset` to the root, returning the
/// first ancestor of `kind`.
pub(crate) fn enclosing_node_of_kind(cst: &Cst, offset: usize, kind: CstNodeKind) -> Option<usize> {
    let mut current = cst.node_at(offset)?;
    loop {
        if cst.node(current).is_some_and(|node| node.kind == kind) {
            return Some(current);
        }
        current = cst.parent(current)?;
    }
}

/// Parse a case-insensitive register token into its index.
pub(crate) fn parse_register_index(text: &str) -> Option<u8> {
    let bytes = text.as_bytes();
    if bytes.len() < 2 || (bytes[0] != b'R' && bytes[0] != b'r') {
        return None;
    }
    if !bytes[1..].iter().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.get(1..)?.parse::<u8>().ok()
}

/// Parse `ACTIVE:<digits>` case-insensitively.
pub(crate) fn parse_active_index(text: &str) -> Option<u32> {
    if text.len() < 7 || !text[..7].eq_ignore_ascii_case("ACTIVE:") {
        return None;
    }
    text.get(7..)?.parse::<u32>().ok()
}

/// Parse an instruction-like token into an opcode.
pub(crate) fn parse_opcode(text: &str) -> Option<Opcode> {
    Opcode::from_mnemonic(text)
}

/// True when `token` is the first significant token of `instruction_node`.
pub(crate) fn is_instruction_mnemonic(cst: &Cst, instruction_node: usize, token: &Token) -> bool {
    let Some(node) = cst.node(instruction_node) else {
        return false;
    };
    tokens_in_span(cst, node.span)
        .iter()
        .find(|candidate| candidate.kind.is_significant())
        .is_some_and(|first| first.span == token.span)
}

/// Significant tokens of one instruction node.
pub(crate) fn instruction_tokens(cst: &Cst, instruction_node: usize) -> Vec<&Token> {
    let Some(node) = cst.node(instruction_node) else {
        return Vec::new();
    };
    significant_tokens_in_span(cst, node.span)
}

/// Significant tokens of one instruction node with comma separators removed,
/// matching the assembler's operand tokenization.
pub(crate) fn instruction_operand_tokens(cst: &Cst, instruction_node: usize) -> Vec<&Token> {
    instruction_tokens(cst, instruction_node)
        .into_iter()
        .filter(|token| {
            !(token.kind == crate::syntax::TokenKind::Punctuation
                && token.text(cst.source()) == ",")
        })
        .collect()
}

/// Return the directive keywords/types documentation used by hover.
pub(crate) fn mutation_kind_names() -> &'static [&'static str] {
    &MUTATION_KIND_NAMES
}
