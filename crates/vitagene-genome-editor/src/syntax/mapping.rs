//! Mapping between CST source instructions and compiled genome words.
//!
//! The mapping is derived from the parsed CST: each [`CstNodeKind::Instruction`]
//! node knows its opcode and how many compiled words its operands expand to
//! under the assembler's documented pseudo-instruction rules. The per-gene
//! total is verified against the compiled [`Genome`]; if it does not match,
//! reverse mapping is marked unverified instead of guessing.

use vitagene_genome::{Genome, Opcode};

use super::cst::{Cst, CstNodeKind};
use super::token::SourceSpan;

/// Source-to-compiled mapping for one instruction or `.word` directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstructionMapEntry {
    /// CST node index of the instruction.
    pub node_index: usize,
    /// Source byte span of the instruction (without trailing comment).
    pub source_span: SourceSpan,
    /// 0-based gene index in the CST/compiled genome.
    pub gene_index: usize,
    /// Opcode for mnemonic instructions; `None` for `.word`.
    pub opcode: Option<Opcode>,
    /// True for `.word <u32>` pseudo-instructions.
    pub is_word: bool,
    /// Number of compiled words emitted by this source instruction.
    pub expected_word_count: usize,
    /// First compiled pc inside the gene, present only when the gene mapping
    /// was verified against the compiled genome.
    pub pc: Option<usize>,
}

impl InstructionMapEntry {
    /// True when this entry covers compiled word `pc` inside its gene.
    pub fn covers_word(&self, pc: usize) -> bool {
        self.pc
            .is_some_and(|start| pc >= start && pc < start.saturating_add(self.expected_word_count))
    }

    /// Inclusive-exclusive compiled pc range when verified.
    pub fn pc_range(&self) -> Option<std::ops::Range<usize>> {
        let start = self.pc?;
        Some(start..start.saturating_add(self.expected_word_count))
    }
}

/// Per-gene mapping metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneMapInfo {
    /// CST node index of the gene.
    pub node_index: usize,
    /// Source span of the gene block.
    pub span: SourceSpan,
    /// Number of source instructions in the gene.
    pub source_instruction_count: usize,
    /// Number of compiled words in the gene when verified.
    pub compiled_word_count: Option<usize>,
    /// True when source expansion matched compiled gene length.
    pub verified: bool,
}

/// Mapping between source spans and compiled instruction words.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SourceMap {
    entries: Vec<InstructionMapEntry>,
    genes: Vec<GeneMapInfo>,
    verified: bool,
}

impl SourceMap {
    /// Build a mapping from a parsed CST and an optional compiled genome.
    ///
    /// Pass `Some(&genome)` from `vitagene_genome::assemble` to verify and
    /// populate compiled pc ranges. Without a genome the mapping still
    /// records source instruction spans and expected word counts, but reverse
    /// word lookup is unavailable.
    pub fn build(cst: &Cst, genome: Option<&Genome>) -> Self {
        let gene_nodes: Vec<(usize, SourceSpan)> = cst
            .nodes_of_kind(CstNodeKind::Gene)
            .map(|(index, node)| (index, node.span))
            .collect();
        let mut entries = Vec::new();
        let mut genes = Vec::with_capacity(gene_nodes.len());
        let mut all_verified = genome.is_some();
        if let Some(genome) = genome
            && genome.genes.len() != gene_nodes.len()
        {
            all_verified = false;
        }
        for (gene_index, (gene_node, gene_span)) in gene_nodes.iter().copied().enumerate() {
            let mut instruction_nodes = Vec::new();
            for &child in cst.children(gene_node) {
                if cst
                    .node(child)
                    .is_some_and(|node| node.kind == CstNodeKind::Instruction)
                {
                    instruction_nodes.push(child);
                }
            }
            let mut expected_total = 0usize;
            for &node_index in &instruction_nodes {
                let node = cst.node(node_index).expect("child node exists");
                let info = cst.instruction_info(node_index);
                let opcode = info.and_then(|value| value.opcode);
                let is_word = info.is_some_and(|value| value.is_word);
                let expected_word_count = info
                    .map(|value| value.expected_word_count.max(1))
                    .unwrap_or(1);
                expected_total = expected_total.saturating_add(expected_word_count);
                entries.push(InstructionMapEntry {
                    node_index,
                    source_span: node.span,
                    gene_index,
                    opcode,
                    is_word,
                    expected_word_count,
                    pc: None,
                });
            }
            let compiled_len = genome
                .and_then(|genome| genome.genes.get(gene_index))
                .map(|gene| gene.instructions.len());
            let gene_verified = compiled_len == Some(expected_total);
            if !gene_verified {
                all_verified = false;
            }
            genes.push(GeneMapInfo {
                node_index: gene_node,
                span: gene_span,
                source_instruction_count: instruction_nodes.len(),
                compiled_word_count: if gene_verified { compiled_len } else { None },
                verified: gene_verified,
            });
        }

        if all_verified {
            let mut current_gene = usize::MAX;
            let mut pc = 0usize;
            for entry in &mut entries {
                if entry.gene_index != current_gene {
                    current_gene = entry.gene_index;
                    pc = 0;
                }
                entry.pc = Some(pc);
                pc = pc.saturating_add(entry.expected_word_count);
            }
        }

        Self {
            entries,
            genes,
            verified: all_verified,
        }
    }

    /// All instruction mapping entries in source order.
    pub fn entries(&self) -> &[InstructionMapEntry] {
        &self.entries
    }

    /// Per-gene mapping metadata in gene order.
    pub fn genes(&self) -> &[GeneMapInfo] {
        &self.genes
    }

    /// True when every gene's expected expansion matched the compiled genome.
    pub fn is_verified(&self) -> bool {
        self.verified
    }

    /// Mapping entry for a CST node index.
    pub fn entry_for_node(&self, node_index: usize) -> Option<&InstructionMapEntry> {
        self.entries
            .iter()
            .find(|entry| entry.node_index == node_index)
    }

    /// Mapping entry whose source span contains `offset`.
    pub fn entry_at_offset(&self, offset: usize) -> Option<&InstructionMapEntry> {
        if self.entries.is_empty() {
            return None;
        }
        let probe = self
            .entries
            .partition_point(|entry| entry.source_span.start <= offset);
        let index = probe.checked_sub(1)?;
        let entry = &self.entries[index];
        entry.source_span.contains(offset).then_some(entry)
    }

    /// Mapping entry directly containing compiled word `(gene, pc)`.
    pub fn entry_for_word(&self, gene: usize, pc: usize) -> Option<&InstructionMapEntry> {
        if !self.verified {
            return None;
        }
        self.entries
            .iter()
            .find(|entry| entry.gene_index == gene && entry.covers_word(pc))
    }

    /// Source span for compiled word `(gene, pc)`.
    pub fn source_span_for_word(&self, gene: usize, pc: usize) -> Option<SourceSpan> {
        self.entry_for_word(gene, pc).map(|entry| entry.source_span)
    }

    /// Compiled `(gene, pc)` for a source byte offset.
    pub fn word_for_offset(&self, offset: usize) -> Option<(usize, usize)> {
        let entry = self.entry_at_offset(offset)?;
        let pc = entry.pc?;
        Some((entry.gene_index, pc))
    }

    /// Source span of a gene block.
    pub fn gene_span(&self, gene: usize) -> Option<SourceSpan> {
        self.genes.get(gene).map(|info| info.span)
    }
}
