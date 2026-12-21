//! Deterministic outline/symbol model derived from the assembly CST.
//!
//! Symbols cover `GENE` blocks (with header metadata and instruction/word
//! counts), labels, `.word` pseudo-instructions and top-level `CONST`,
//! `NONCODING` and `MUTATOR` directives. Symbols are sorted by source
//! position and carry a level/depth for tree or flat outline rendering.

use crate::buffer::Selection;
use crate::document::EditorDocument;
use crate::syntax::{Cst, CstNodeKind, Parser, SourceSpan};

/// Kind of an outline symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutlineSymbolKind {
    /// `GENE ... END` block.
    Gene,
    /// Label definition inside a gene.
    Label,
    /// Top-level `CONST` directive.
    DirectiveConst,
    /// Top-level `NONCODING` directive.
    DirectiveNoncoding,
    /// Top-level `MUTATOR` directive.
    DirectiveMutator,
    /// `.word` pseudo-instruction.
    Word,
}

impl OutlineSymbolKind {
    /// Stable machine-readable name.
    pub const fn as_str(self) -> &'static str {
        match self {
            OutlineSymbolKind::Gene => "gene",
            OutlineSymbolKind::Label => "label",
            OutlineSymbolKind::DirectiveConst => "directive.const",
            OutlineSymbolKind::DirectiveNoncoding => "directive.noncoding",
            OutlineSymbolKind::DirectiveMutator => "directive.mutator",
            OutlineSymbolKind::Word => "word",
        }
    }

    /// Deterministic sort rank for symbols starting at the same offset.
    pub const fn rank(self) -> u8 {
        match self {
            OutlineSymbolKind::DirectiveConst => 0,
            OutlineSymbolKind::DirectiveNoncoding => 1,
            OutlineSymbolKind::DirectiveMutator => 2,
            OutlineSymbolKind::Gene => 3,
            OutlineSymbolKind::Label => 4,
            OutlineSymbolKind::Word => 5,
        }
    }

    /// True for top-level directives (`CONST`/`NONCODING`/`MUTATOR`).
    pub const fn is_directive(self) -> bool {
        matches!(
            self,
            OutlineSymbolKind::DirectiveConst
                | OutlineSymbolKind::DirectiveNoncoding
                | OutlineSymbolKind::DirectiveMutator
        )
    }
}

/// One outline symbol with source location and kind-specific metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineSymbol {
    /// Symbol kind.
    pub kind: OutlineSymbolKind,
    /// Primary symbol name (gene/label name or directive keyword).
    pub name: String,
    /// Secondary text (header text, directive body, `.word` text).
    pub detail: String,
    /// Full source span of the symbol.
    pub span: SourceSpan,
    /// 1-based line of `span.start`.
    pub line: usize,
    /// 1-based column of `span.start`.
    pub column: usize,
    /// Nesting level: `0` for top-level symbols, `1` for gene members.
    pub level: usize,
    /// Zero-based gene index for genes and gene members.
    pub gene_index: Option<usize>,
    /// Zero-based instruction index for labels and `.word` symbols.
    pub instruction_index: Option<usize>,
    /// Number of source instructions in the gene (genes only).
    pub instruction_count: Option<usize>,
    /// Sum of expected compiled words for the gene (genes only).
    pub expected_words: Option<usize>,
    /// Parsed `PRIORITY` attribute (genes only).
    pub priority: Option<i16>,
    /// Raw `COST` literal text (genes only; Q16.16 is kept as source text).
    pub cost: Option<String>,
    /// Promoter clause text (`WHEN ...`, genes only).
    pub promoter: Option<String>,
}

impl OutlineSymbol {
    /// True when `offset` lies within the symbol span.
    pub const fn contains_offset(&self, offset: usize) -> bool {
        self.span.start <= offset && offset < self.span.end
    }
}

/// Filter over outline symbols by name and kind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutlineFilter {
    /// Case-insensitive substring over name and detail.
    pub query: String,
    /// Optional kind constraint.
    pub kind: Option<OutlineSymbolKind>,
}

impl OutlineFilter {
    /// Empty filter matching every symbol.
    pub const fn new() -> Self {
        Self {
            query: String::new(),
            kind: None,
        }
    }

    /// Filter with a query string.
    pub fn with_query(mut self, query: impl Into<String>) -> Self {
        self.query = query.into();
        self
    }

    /// Filter with a kind constraint.
    pub const fn with_kind(mut self, kind: OutlineSymbolKind) -> Self {
        self.kind = Some(kind);
        self
    }

    /// True when no constraint is active.
    pub fn is_empty(&self) -> bool {
        self.query.trim().is_empty() && self.kind.is_none()
    }

    /// True when `symbol` satisfies this filter.
    pub fn matches(&self, symbol: &OutlineSymbol) -> bool {
        if let Some(kind) = self.kind
            && symbol.kind != kind
        {
            return false;
        }
        let query = self.query.trim().to_lowercase();
        if query.is_empty() {
            return true;
        }
        symbol.name.to_lowercase().contains(&query) || symbol.detail.to_lowercase().contains(&query)
    }
}

/// One row in a filtered outline with its tree depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutlineRow {
    /// Index into [`OutlineModel::symbols`].
    pub symbol_index: usize,
    /// Tree depth (`0` for genes/directives, `1` for gene members).
    pub depth: usize,
}

/// Navigation target for an outline symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutlineTarget {
    /// Index of the symbol in the model.
    pub symbol_index: usize,
    /// UTF-8 byte offset of the symbol start.
    pub offset: usize,
    /// 1-based line number.
    pub line: usize,
    /// 0-based line index.
    pub line_index: usize,
    /// 1-based column number.
    pub column: usize,
    /// Caret selection at `offset`.
    pub selection: Selection,
}

/// Source-ordered outline built from the CST.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutlineModel {
    symbols: Vec<OutlineSymbol>,
}

impl OutlineModel {
    /// Parse source and build its outline.
    pub fn from_source(source: &str) -> Self {
        let cst = Parser::new().parse(source);
        Self::from_cst(&cst)
    }

    /// Build an outline from an existing document.
    pub fn from_document(document: &EditorDocument) -> Self {
        Self::from_source(document.source())
    }

    /// Build an outline from an existing CST.
    pub fn from_cst(cst: &Cst) -> Self {
        let mut symbols = Vec::new();
        let directive_nodes: Vec<usize> = cst
            .nodes()
            .iter()
            .enumerate()
            .filter_map(|(index, node)| {
                if node.kind == CstNodeKind::Directive
                    && cst.parent(index).is_none_or(|parent| {
                        cst.node(parent)
                            .is_some_and(|node| node.kind == CstNodeKind::Root)
                    })
                {
                    Some(index)
                } else {
                    None
                }
            })
            .collect();
        for node_index in directive_nodes {
            let Some(node) = cst.node(node_index) else {
                continue;
            };
            let text = cst.node_text(node_index).unwrap_or("").trim();
            let keyword = text
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_uppercase();
            let kind = match keyword.as_str() {
                "CONST" => OutlineSymbolKind::DirectiveConst,
                "NONCODING" => OutlineSymbolKind::DirectiveNoncoding,
                "MUTATOR" => OutlineSymbolKind::DirectiveMutator,
                _ => continue,
            };
            let position = cst.position(node.span.start);
            symbols.push(OutlineSymbol {
                kind,
                name: keyword,
                detail: text.to_string(),
                span: node.span,
                line: position.line,
                column: position.column,
                level: 0,
                gene_index: None,
                instruction_index: None,
                instruction_count: None,
                expected_words: None,
                priority: None,
                cost: None,
                promoter: None,
            });
        }

        let gene_nodes: Vec<usize> = cst
            .nodes_of_kind(CstNodeKind::Gene)
            .map(|(index, _)| index)
            .collect();
        for (gene_index, gene_node) in gene_nodes.into_iter().enumerate() {
            let Some(gene) = cst.node(gene_node) else {
                continue;
            };
            let mut header_text = String::new();
            let mut name = String::from("<unnamed>");
            let mut priority = None;
            let mut cost = None;
            let mut promoter = None;
            let mut instruction_count = 0usize;
            let mut expected_words = 0usize;
            let mut children_in_order: Vec<usize> = cst.children(gene_node).to_vec();
            children_in_order.sort_by_key(|&index| {
                let node = cst.node(index);
                (
                    node.map_or(usize::MAX, |node| node.span.start),
                    node.map_or(usize::MAX, |node| node.span.end),
                    index,
                )
            });

            let header_index = children_in_order.iter().copied().find(|&index| {
                cst.node(index)
                    .is_some_and(|node| node.kind == CstNodeKind::GeneHeader)
            });
            if let Some(header_index) = header_index {
                let header = cst.node_text(header_index).unwrap_or("").trim();
                header_text = header.to_string();
                let mut words = header.split_whitespace();
                let _keyword = words.next();
                if let Some(gene_name) = words.next() {
                    name = gene_name.to_string();
                }
                for &child in cst.children(header_index) {
                    let Some(child_node) = cst.node(child) else {
                        continue;
                    };
                    let text = cst.node_text(child).unwrap_or("").trim();
                    match child_node.kind {
                        CstNodeKind::Attribute => {
                            let mut parts = text.split_whitespace();
                            if let Some(attribute) = parts.next() {
                                let value = parts.next().unwrap_or("");
                                if attribute.eq_ignore_ascii_case("PRIORITY") {
                                    priority = value.parse::<i16>().ok();
                                } else if attribute.eq_ignore_ascii_case("COST") {
                                    cost = Some(value.to_string());
                                }
                            }
                        }
                        CstNodeKind::Promoter if !text.is_empty() => {
                            promoter = Some(text.to_string());
                        }
                        _ => {}
                    }
                }
            }

            for &child in &children_in_order {
                let Some(child_node) = cst.node(child) else {
                    continue;
                };
                if let Some(info) = cst.instruction_info(child) {
                    expected_words = expected_words.saturating_add(info.expected_word_count.max(1));
                }
                if child_node.kind == CstNodeKind::Instruction {
                    let current_instruction = instruction_count;
                    instruction_count += 1;
                    if cst.instruction_info(child).is_some_and(|info| info.is_word) {
                        let position = cst.position(child_node.span.start);
                        symbols.push(OutlineSymbol {
                            kind: OutlineSymbolKind::Word,
                            name: ".word".to_string(),
                            detail: cst.node_text(child).unwrap_or("").trim().to_string(),
                            span: child_node.span,
                            line: position.line,
                            column: position.column,
                            level: 1,
                            gene_index: Some(gene_index),
                            instruction_index: Some(current_instruction),
                            instruction_count: None,
                            expected_words: None,
                            priority: None,
                            cost: None,
                            promoter: None,
                        });
                    }
                } else if child_node.kind == CstNodeKind::Label {
                    let raw = cst.node_text(child).unwrap_or("").trim();
                    let label_name = raw.strip_suffix(':').unwrap_or(raw).to_string();
                    let position = cst.position(child_node.span.start);
                    symbols.push(OutlineSymbol {
                        kind: OutlineSymbolKind::Label,
                        name: label_name,
                        detail: raw.to_string(),
                        span: child_node.span,
                        line: position.line,
                        column: position.column,
                        level: 1,
                        gene_index: Some(gene_index),
                        instruction_index: Some(instruction_count),
                        instruction_count: None,
                        expected_words: None,
                        priority: None,
                        cost: None,
                        promoter: None,
                    });
                }
            }

            let position = cst.position(gene.span.start);
            symbols.push(OutlineSymbol {
                kind: OutlineSymbolKind::Gene,
                name,
                detail: header_text,
                span: gene.span,
                line: position.line,
                column: position.column,
                level: 0,
                gene_index: Some(gene_index),
                instruction_index: None,
                instruction_count: Some(instruction_count),
                expected_words: Some(expected_words),
                priority,
                cost,
                promoter,
            });
        }

        symbols.sort_by(|left, right| {
            left.span
                .start
                .cmp(&right.span.start)
                .then_with(|| left.span.end.cmp(&right.span.end))
                .then_with(|| left.kind.rank().cmp(&right.kind.rank()))
                .then_with(|| left.name.cmp(&right.name))
        });
        Self { symbols }
    }

    /// All symbols in source order.
    pub fn symbols(&self) -> &[OutlineSymbol] {
        &self.symbols
    }

    /// Number of symbols.
    pub fn len(&self) -> usize {
        self.symbols.len()
    }

    /// True when the outline has no symbols.
    pub fn is_empty(&self) -> bool {
        self.symbols.is_empty()
    }

    /// Symbols matching `filter`, preserving source order.
    pub fn filtered(&self, filter: &OutlineFilter) -> Vec<&OutlineSymbol> {
        self.symbols
            .iter()
            .filter(|symbol| filter.matches(symbol))
            .collect()
    }

    /// Flat rows (with tree depth) matching `filter`.
    pub fn rows(&self, filter: &OutlineFilter) -> Vec<OutlineRow> {
        self.symbols
            .iter()
            .enumerate()
            .filter_map(|(symbol_index, symbol)| {
                filter.matches(symbol).then_some(OutlineRow {
                    symbol_index,
                    depth: symbol.level,
                })
            })
            .collect()
    }

    /// Navigation target for a symbol index.
    pub fn navigate(&self, symbol_index: usize) -> Option<OutlineTarget> {
        let symbol = self.symbols.get(symbol_index)?;
        let offset = symbol.span.start;
        Some(OutlineTarget {
            symbol_index,
            offset,
            line: symbol.line,
            line_index: symbol.line.saturating_sub(1),
            column: symbol.column,
            selection: Selection::caret(offset),
        })
    }

    /// Index of the symbol containing `offset`; innermost/latest symbol wins.
    pub fn symbol_at_offset(&self, offset: usize) -> Option<usize> {
        self.symbols
            .iter()
            .enumerate()
            .filter(|(_, symbol)| symbol.contains_offset(offset))
            .max_by(|(_, left), (_, right)| {
                left.span
                    .start
                    .cmp(&right.span.start)
                    .then_with(|| right.span.end.cmp(&left.span.end))
            })
            .map(|(index, _)| index)
    }

    /// Indices of symbols whose names equal `name` (optionally ignoring case).
    pub fn find_by_name(&self, name: &str, case_sensitive: bool) -> Vec<usize> {
        self.symbols
            .iter()
            .enumerate()
            .filter_map(|(index, symbol)| {
                let matched = if case_sensitive {
                    symbol.name == name
                } else {
                    symbol.name.eq_ignore_ascii_case(name)
                };
                matched.then_some(index)
            })
            .collect()
    }
}
