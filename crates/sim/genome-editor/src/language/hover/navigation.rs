//! Go-to-definition and go-to-references over the assembly CST.

use super::analysis::{
    Analysis, GeneInfo, LabelInfo, MAX_LABEL_NAME_LEN, enclosing_node_of_kind,
    instruction_operand_tokens, parse_active_index, significant_tokens_in_span,
};
use super::{DefinitionLocation, ReferenceKind, ReferenceLocation, SymbolKind};
use crate::syntax::{CstNodeKind, SourceMap, SourceSpan, TokenKind};
use vitagene_genome::{MAX_GENE_NAME_LEN, Opcode};

#[derive(Debug, Clone)]
enum Target {
    Label { gene_index: usize, name: String },
    GeneByName { name: String },
    GeneByIndex { index: usize },
    Active { index: usize },
}

pub(super) fn definitions(source: &str, offset: usize) -> Vec<DefinitionLocation> {
    if offset > source.len() || !source.is_char_boundary(offset) {
        return Vec::new();
    }
    let analysis = Analysis::new(source);
    let Some(target) = resolve_target(&analysis, offset) else {
        return Vec::new();
    };
    let map = analysis.build_source_map();
    match target {
        Target::Label { gene_index, name } => {
            let Some(gene) = analysis.gene_by_index(gene_index) else {
                return Vec::new();
            };
            let matches: Vec<&LabelInfo> = gene
                .labels
                .iter()
                .filter(|label| label.name == name)
                .collect();
            let ambiguous = matches.len() > 1;
            matches
                .into_iter()
                .map(|label| label_definition(&analysis, gene, label, &map, ambiguous))
                .collect()
        }
        Target::GeneByName { name } => {
            let matches = analysis.genes_named(&name);
            let ambiguous = matches.len() > 1;
            matches
                .into_iter()
                .map(|gene| gene_definition(&analysis, gene, ambiguous))
                .collect()
        }
        Target::GeneByIndex { index } | Target::Active { index } => {
            let Some(gene) = analysis.gene_by_index(index) else {
                return Vec::new();
            };
            let ambiguous = analysis.genes_named(&gene.name).len() > 1;
            vec![gene_definition(&analysis, gene, ambiguous)]
        }
    }
}

pub(super) fn references(
    source: &str,
    offset: usize,
    filter: Option<ReferenceKind>,
) -> Vec<ReferenceLocation> {
    if offset > source.len() || !source.is_char_boundary(offset) {
        return Vec::new();
    }
    let analysis = Analysis::new(source);
    let Some(target) = resolve_target(&analysis, offset) else {
        return Vec::new();
    };
    let map = analysis.build_source_map();
    let mut found = match target {
        Target::Label { gene_index, name } => label_references(&analysis, gene_index, &name, &map),
        Target::GeneByName { name } => {
            let indices: Vec<usize> = analysis
                .genes_named(&name)
                .into_iter()
                .map(|gene| gene.index)
                .collect();
            if indices.is_empty() {
                return Vec::new();
            }
            gene_references(&analysis, &indices, &[name], None, &map)
        }
        Target::GeneByIndex { index } | Target::Active { index } => {
            let Some(gene) = analysis.gene_by_index(index) else {
                return Vec::new();
            };
            let indices = [gene.index];
            let names = [gene.name.clone()];
            gene_references(&analysis, &indices, &names, Some(index), &map)
        }
    };
    if let Some(filter) = filter {
        found.retain(|reference| reference.kind == filter);
    }
    found.sort_by_key(|reference| (reference.span.start, reference.span.end));
    found
}

fn label_references(
    analysis: &Analysis,
    gene_index: usize,
    name: &str,
    map: &SourceMap,
) -> Vec<ReferenceLocation> {
    let Some(gene) = analysis.gene_by_index(gene_index) else {
        return Vec::new();
    };
    let cst = &analysis.cst;
    let source = analysis.source();
    let definition_count = gene
        .labels
        .iter()
        .filter(|label| label.name == name)
        .count();
    if definition_count == 0 {
        return Vec::new();
    }
    let ambiguous = definition_count > 1;
    let mut out = Vec::new();
    for &node_index in &gene.instruction_nodes {
        let Some(info) = cst.instruction_info(node_index) else {
            continue;
        };
        let Some(opcode) = info.opcode else {
            continue;
        };
        if !opcode.is_jump() {
            continue;
        }
        let tokens = instruction_operand_tokens(cst, node_index);
        let Some(operand) = tokens.get(1) else {
            continue;
        };
        if operand.kind == TokenKind::Punctuation {
            continue;
        }
        let raw = operand.text(source);
        if raw.parse::<usize>().is_ok() || raw != name {
            continue;
        }
        let pos = analysis.position(operand.span.start);
        out.push(ReferenceLocation {
            span: operand.span,
            name: raw.to_string(),
            kind: ReferenceKind::Label,
            line: pos.line,
            column: pos.column,
            utf16_column: pos.utf16_column,
            utf16_offset: pos.utf16_offset,
            gene_index: Some(gene.index),
            instruction_index: gene.instruction_index_for_node(node_index),
            pc: pc_for_instruction(map, node_index),
            ambiguous,
        });
    }
    out
}

/// Gene name/index/ACTIVE references.
///
/// `names` are the exact gene names addressed by the target.
fn gene_references(
    analysis: &Analysis,
    target_indices: &[usize],
    names: &[String],
    queried_index: Option<usize>,
    map: &SourceMap,
) -> Vec<ReferenceLocation> {
    let cst = &analysis.cst;
    let source = analysis.source();
    if target_indices.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();

    // EXPRESS / SILENCE operands.
    for gene in &analysis.genes {
        for &node_index in &gene.instruction_nodes {
            let Some(info) = cst.instruction_info(node_index) else {
                continue;
            };
            let Some(opcode) = info.opcode else {
                continue;
            };
            if !matches!(opcode, Opcode::Express | Opcode::Silence) {
                continue;
            }
            let tokens = instruction_operand_tokens(cst, node_index);
            let Some(operand) = tokens.get(1) else {
                continue;
            };
            if operand.kind == TokenKind::Punctuation {
                continue;
            }
            let raw = operand.text(source);
            let (kind, include, ambiguous) = if let Ok(index) = raw.parse::<u16>() {
                let index_usize = usize::from(index);
                let include =
                    target_indices.contains(&index_usize) || queried_index == Some(index_usize);
                (ReferenceKind::GeneIndex, include, false)
            } else {
                let matches = analysis.genes_named(raw);
                let include = names.iter().any(|name| name == raw)
                    || matches
                        .iter()
                        .any(|gene| target_indices.contains(&gene.index));
                let ambiguous = matches.len() > 1;
                (ReferenceKind::GeneName, include, ambiguous)
            };
            if !include {
                continue;
            }
            let pos = analysis.position(operand.span.start);
            out.push(ReferenceLocation {
                span: operand.span,
                name: raw.to_string(),
                kind,
                line: pos.line,
                column: pos.column,
                utf16_column: pos.utf16_column,
                utf16_offset: pos.utf16_offset,
                gene_index: Some(gene.index),
                instruction_index: gene.instruction_index_for_node(node_index),
                pc: pc_for_instruction(map, node_index),
                ambiguous,
            });
        }
    }

    // Promoter ACTIVE:<index> condition sources.
    for token in cst.tokens() {
        if token.kind != TokenKind::GeneActive {
            continue;
        }
        let raw = token.text(source);
        let Some(index) = parse_active_index(raw) else {
            continue;
        };
        if !target_indices.contains(&(index as usize)) {
            continue;
        }
        let pos = analysis.position(token.span.start);
        out.push(ReferenceLocation {
            span: token.span,
            name: raw.to_string(),
            kind: ReferenceKind::GeneActive,
            line: pos.line,
            column: pos.column,
            utf16_column: pos.utf16_column,
            utf16_offset: pos.utf16_offset,
            gene_index: analysis
                .gene_for_offset(token.span.start)
                .map(|gene| gene.index),
            instruction_index: None,
            pc: None,
            ambiguous: false,
        });
    }

    out
}

fn resolve_target(analysis: &Analysis, offset: usize) -> Option<Target> {
    let cst = &analysis.cst;
    let source = analysis.source();
    let token = cst.token_at(offset)?;
    if token.kind.is_trivia() || token.kind == TokenKind::Eof {
        return None;
    }
    let raw = token.text(source);

    // Instruction operand: jump labels and EXPRESS/SILENCE gene references.
    if let Some(node_index) = enclosing_node_of_kind(cst, offset, CstNodeKind::Instruction)
        && let Some(info) = cst.instruction_info(node_index)
    {
        let tokens = instruction_operand_tokens(cst, node_index);
        if let Some(position) = tokens
            .iter()
            .position(|candidate| candidate.span == token.span)
            && position > 0
            && token.kind != TokenKind::Punctuation
            && !info.is_word
            && let Some(opcode) = info.opcode
        {
            if opcode.is_jump() && raw.parse::<usize>().is_err() && is_valid_label(raw) {
                let gene = analysis.gene_for_node(node_index)?;
                return Some(Target::Label {
                    gene_index: gene.index,
                    name: raw.to_string(),
                });
            }
            if matches!(opcode, Opcode::Express | Opcode::Silence) && position == 1 {
                if let Ok(index) = raw.parse::<u16>() {
                    return Some(Target::GeneByIndex {
                        index: usize::from(index),
                    });
                }
                if is_valid_gene_name(raw) {
                    return Some(Target::GeneByName {
                        name: raw.to_string(),
                    });
                }
                return None;
            }
        }
    }

    // Gene definition name in a `GENE <Name> ...` header.
    if let Some(header_node) = enclosing_node_of_kind(cst, offset, CstNodeKind::GeneHeader)
        && let Some(header) = cst.node(header_node)
    {
        let tokens = significant_tokens_in_span(cst, header.span);
        if tokens.get(1).is_some_and(|name| name.span == token.span) {
            return Some(Target::GeneByName {
                name: raw.to_string(),
            });
        }
    }

    // Label definition token (includes trailing `:`).
    if token.kind == TokenKind::Label {
        for gene in &analysis.genes {
            for label in &gene.labels {
                if label.span.contains(offset) || label.span.contains_span(token.span) {
                    return Some(Target::Label {
                        gene_index: gene.index,
                        name: label.name.clone(),
                    });
                }
            }
        }
    }

    // Promoter `ACTIVE:<index>` token.
    if token.kind == TokenKind::GeneActive
        && let Some(index) = parse_active_index(raw)
    {
        return Some(Target::Active {
            index: index as usize,
        });
    }

    None
}

fn gene_definition(analysis: &Analysis, gene: &GeneInfo, ambiguous: bool) -> DefinitionLocation {
    location(
        analysis,
        gene.name_span,
        gene.name.clone(),
        SymbolKind::Gene,
        Some(gene.index),
        None,
        None,
        ambiguous,
    )
}

fn label_definition(
    analysis: &Analysis,
    gene: &GeneInfo,
    label: &LabelInfo,
    map: &SourceMap,
    ambiguous: bool,
) -> DefinitionLocation {
    let instruction_index = gene.instruction_index_before(&analysis.cst, label.span.start);
    let pc = if map.is_verified() {
        Some(gene.expected_words_before(&analysis.cst, label.span.start))
    } else {
        None
    };
    location(
        analysis,
        label.span,
        label.name.clone(),
        SymbolKind::Label,
        Some(gene.index),
        Some(instruction_index),
        pc,
        ambiguous,
    )
}

#[allow(clippy::too_many_arguments)]
fn location(
    analysis: &Analysis,
    span: SourceSpan,
    name: String,
    kind: SymbolKind,
    gene_index: Option<usize>,
    instruction_index: Option<usize>,
    pc: Option<usize>,
    ambiguous: bool,
) -> DefinitionLocation {
    let pos = analysis.position(span.start);
    DefinitionLocation {
        span,
        name,
        kind,
        line: pos.line,
        column: pos.column,
        utf16_column: pos.utf16_column,
        utf16_offset: pos.utf16_offset,
        gene_index,
        instruction_index,
        pc,
        ambiguous,
    }
}

fn pc_for_instruction(map: &SourceMap, node_index: usize) -> Option<usize> {
    if !map.is_verified() {
        return None;
    }
    map.entry_for_node(node_index).and_then(|entry| entry.pc)
}

fn is_valid_label(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_LABEL_NAME_LEN {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn is_valid_gene_name(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_GENE_NAME_LEN {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}
