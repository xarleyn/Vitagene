//! Deterministic genome compare: structural delta, feature distance and summary.
//!
//! VGEN v1 has no stable gene identifiers and gene names are not unique, so
//! alignment here is positional and explicitly marked as
//! [`AlignmentBasis::AssumedByPosition`]. No mutation provenance exists in the
//! core v1 format; when a caller has such provenance in the future it can use
//! [`AlignmentBasis::ConfirmedByProvenance`]. This module never claims that one
//! genome is fitter, better or worse than another.

use vitagene_genome::{Genome, Instruction, Opcode, Promoter};

use crate::assemble::genome_digest_v1;
use crate::error::LabError;

/// Basis of the gene/instruction alignment used by a comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlignmentBasis {
    /// Genes are aligned by table position only; this is a UI assumption, not
    /// evidence of common ancestry or mutation history.
    AssumedByPosition,
    /// Alignment confirmed by an explicit mutation/provenance record.
    ConfirmedByProvenance,
}

impl AlignmentBasis {
    /// True when alignment is not backed by mutation provenance.
    pub const fn is_assumed(self) -> bool {
        matches!(self, AlignmentBasis::AssumedByPosition)
    }

    /// True when alignment is backed by explicit provenance.
    pub const fn is_confirmed(self) -> bool {
        matches!(self, AlignmentBasis::ConfirmedByProvenance)
    }

    /// Short stable explanation for UI/log output.
    pub const fn note(self) -> &'static str {
        match self {
            AlignmentBasis::AssumedByPosition => {
                "alignment assumed by gene position; VGEN v1 has no stable gene IDs"
            }
            AlignmentBasis::ConfirmedByProvenance => "alignment confirmed by mutation provenance",
        }
    }
}

/// Deterministic structural summary of one genome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GenomeSummary {
    /// Domain-separated v1 genome digest of canonical bytes.
    pub digest: [u8; 32],
    /// Number of genes.
    pub gene_count: u32,
    /// Total number of instructions across all genes.
    pub instruction_count: u32,
    /// Number of constant-pool entries.
    pub constant_count: u32,
    /// Non-coding region length in bytes.
    pub noncoding_bytes: u32,
    /// True when total instruction count is in the founder range 64..=256.
    pub founder_sized: bool,
}

impl GenomeSummary {
    /// Build a summary from a validated genome.
    pub fn from_genome(genome: &Genome) -> Result<Self, LabError> {
        let bytes = genome.encode()?;
        let digest = genome_digest_v1(&bytes);
        Ok(Self {
            digest,
            gene_count: genome.genes.len() as u32,
            instruction_count: genome.instruction_count() as u32,
            constant_count: genome.constants.len() as u32,
            noncoding_bytes: genome.noncoding.len() as u32,
            founder_sized: genome.is_founder_sized(),
        })
    }
}

/// Kind of an instruction-word difference under positional alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InstructionChangeKind {
    /// Both genes have a word at this position and the raw words differ.
    Replaced,
    /// The right gene has an additional word at this position.
    Inserted,
    /// The left gene has a word that is absent at this position on the right.
    Removed,
}

/// One instruction-word difference inside a gene.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordDiff {
    /// Instruction index within the gene (positional alignment).
    pub pc: u32,
    /// Kind of change.
    pub kind: InstructionChangeKind,
    /// Left raw 32-bit word, if present.
    pub left: Option<u32>,
    /// Right raw 32-bit word, if present.
    pub right: Option<u32>,
    /// Decoded left opcode, or `None` for absent/unknown words.
    pub left_opcode: Option<Opcode>,
    /// Decoded right opcode, or `None` for absent/unknown words.
    pub right_opcode: Option<Opcode>,
}

/// Kind of a gene-level difference under positional alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeneDiffKind {
    /// A gene exists only on the right at this index.
    Added,
    /// A gene exists only on the left at this index.
    Removed,
    /// Both genomes have a gene at this index and at least one field differs.
    Modified,
}

/// Gene-level difference under assumed positional alignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneDiff {
    /// Gene index (positional alignment).
    pub index: u32,
    /// Kind of gene change.
    pub kind: GeneDiffKind,
    /// True when both genes exist and their names differ.
    pub name_changed: bool,
    /// Left gene name, if present.
    pub name_left: Option<String>,
    /// Right gene name, if present.
    pub name_right: Option<String>,
    /// True when both genes exist and their promoters differ.
    pub promoter_changed: bool,
    /// Left promoter, if present.
    pub promoter_left: Option<Promoter>,
    /// Right promoter, if present.
    pub promoter_right: Option<Promoter>,
    /// True when both genes exist and their activation priorities differ.
    pub priority_changed: bool,
    /// Left priority, if present.
    pub priority_left: Option<i16>,
    /// Right priority, if present.
    pub priority_right: Option<i16>,
    /// True when both genes exist and their expression costs differ.
    pub expression_cost_changed: bool,
    /// Left expression cost, if present.
    pub expression_cost_left: Option<i32>,
    /// Right expression cost, if present.
    pub expression_cost_right: Option<i32>,
    /// Left instruction count, if present.
    pub instruction_count_left: Option<u32>,
    /// Right instruction count, if present.
    pub instruction_count_right: Option<u32>,
    /// Instruction-word differences in ascending `pc` order.
    pub instruction_diffs: Vec<WordDiff>,
}

/// Kind of a constant-pool difference at one index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConstantDiffKind {
    /// Both pools have an entry at this index and the values differ.
    Changed,
    /// The right pool has an additional entry at this index.
    Inserted,
    /// The left pool has an entry that is absent at this index on the right.
    Removed,
}

/// One constant-pool difference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstantDiff {
    /// Constant-pool index.
    pub index: u32,
    /// Kind of change.
    pub kind: ConstantDiffKind,
    /// Left constant value, if present.
    pub left: Option<i32>,
    /// Right constant value, if present.
    pub right: Option<i32>,
}

/// Non-coding region delta.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NoncodingDiff {
    /// True when bytes or lengths differ.
    pub changed: bool,
    /// Left length in bytes.
    pub left_len: u32,
    /// Right length in bytes.
    pub right_len: u32,
    /// Bytes over the shared prefix length that differ.
    pub differing_bytes: u32,
    /// Additional bytes present at the tail on the right.
    pub bytes_added: u32,
    /// Bytes absent from the tail on the right.
    pub bytes_removed: u32,
}

/// Integer feature-distance counts between two genomes.
///
/// These are structural edit counts, not a fitness score or a claim that one
/// genome is better than another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FeatureDistance {
    /// Genes present only on the right.
    pub genes_added: u32,
    /// Genes present only on the left.
    pub genes_removed: u32,
    /// Genes present on both sides with at least one changed field or word.
    pub genes_modified: u32,
    /// Instruction words replaced at the same position.
    pub instructions_replaced: u32,
    /// Instruction words inserted on the right.
    pub instructions_inserted: u32,
    /// Instruction words removed from the left.
    pub instructions_removed: u32,
    /// Promoter changes in modified genes.
    pub promoter_changes: u32,
    /// Priority changes in modified genes.
    pub priority_changes: u32,
    /// Expression-cost changes in modified genes.
    pub expression_cost_changes: u32,
    /// Gene-name changes in modified genes.
    pub name_changes: u32,
    /// Changed, inserted or removed constant-pool entries.
    pub constant_pool_changes: u32,
    /// Differing non-coding bytes over the shared prefix length.
    pub noncoding_differing_bytes: u32,
    /// Additional non-coding bytes on the right.
    pub noncoding_bytes_added: u32,
    /// Missing non-coding bytes on the right.
    pub noncoding_bytes_removed: u32,
}

impl FeatureDistance {
    /// Sum of all structural change counters (saturating at `u32::MAX`).
    pub fn total_feature_changes(&self) -> u32 {
        [
            self.genes_added,
            self.genes_removed,
            self.genes_modified,
            self.instructions_replaced,
            self.instructions_inserted,
            self.instructions_removed,
            self.promoter_changes,
            self.priority_changes,
            self.expression_cost_changes,
            self.name_changes,
            self.constant_pool_changes,
            self.noncoding_differing_bytes,
            self.noncoding_bytes_added,
            self.noncoding_bytes_removed,
        ]
        .into_iter()
        .fold(0u32, |acc, value| acc.saturating_add(value))
    }

    /// True when every counter is zero.
    pub fn is_zero(&self) -> bool {
        self.total_feature_changes() == 0
    }
}

/// Summary derived from a full [`CompareReport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CompareSummary {
    /// True when canonical bytes/digests are equal.
    pub identical: bool,
    /// Number of reported gene diffs (added + removed + modified).
    pub gene_diffs: u32,
    /// Total instruction-word differences across all genes.
    pub instruction_diffs: u32,
    /// Total metadata changes (name/promoter/priority/expression cost) in
    /// modified genes.
    pub metadata_changes: u32,
    /// Number of constant-pool diffs.
    pub constant_diffs: u32,
    /// True when the non-coding region differs.
    pub noncoding_changed: bool,
    /// Structural feature-distance counters.
    pub distance: FeatureDistance,
}

/// Deterministic comparison report between two genomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareReport {
    /// Alignment basis; always [`AlignmentBasis::AssumedByPosition`] unless
    /// explicit provenance existed.
    pub alignment: AlignmentBasis,
    /// Left genome summary.
    pub left: GenomeSummary,
    /// Right genome summary.
    pub right: GenomeSummary,
    /// Changed/added/removed genes in ascending index order.
    pub genes: Vec<GeneDiff>,
    /// Constant-pool differences in ascending index order.
    pub constants: Vec<ConstantDiff>,
    /// Non-coding region delta.
    pub noncoding: NoncodingDiff,
    /// Aggregate summary and feature distance.
    pub summary: CompareSummary,
}

impl CompareReport {
    /// True when canonical genome bytes (and therefore digests) are equal.
    pub fn is_identical(&self) -> bool {
        self.summary.identical
    }

    /// True when the gene alignment is assumed rather than proven.
    pub fn alignment_is_assumed(&self) -> bool {
        self.alignment.is_assumed()
    }
}

fn word_diff(
    pc: usize,
    kind: InstructionChangeKind,
    left: Option<Instruction>,
    right: Option<Instruction>,
) -> WordDiff {
    WordDiff {
        pc: pc as u32,
        kind,
        left: left.map(Instruction::word),
        right: right.map(Instruction::word),
        left_opcode: left.and_then(Instruction::opcode),
        right_opcode: right.and_then(Instruction::opcode),
    }
}

fn instruction_diffs(left: Option<&[Instruction]>, right: Option<&[Instruction]>) -> Vec<WordDiff> {
    let empty: &[Instruction] = &[];
    let left = left.unwrap_or(empty);
    let right = right.unwrap_or(empty);
    let mut diffs = Vec::new();
    for index in 0..left.len().max(right.len()) {
        let l = left.get(index).copied();
        let r = right.get(index).copied();
        match (l, r) {
            (Some(l), Some(r)) if l.word() != r.word() => {
                diffs.push(word_diff(
                    index,
                    InstructionChangeKind::Replaced,
                    Some(l),
                    Some(r),
                ));
            }
            (Some(l), None) => {
                diffs.push(word_diff(
                    index,
                    InstructionChangeKind::Removed,
                    Some(l),
                    None,
                ));
            }
            (None, Some(r)) => {
                diffs.push(word_diff(
                    index,
                    InstructionChangeKind::Inserted,
                    None,
                    Some(r),
                ));
            }
            _ => {}
        }
    }
    diffs
}

fn gene_diff(
    left: Option<&vitagene_genome::Gene>,
    right: Option<&vitagene_genome::Gene>,
    index: usize,
) -> Option<GeneDiff> {
    match (left, right) {
        (None, None) => None,
        (Some(l), None) => Some(GeneDiff {
            index: index as u32,
            kind: GeneDiffKind::Removed,
            name_changed: false,
            name_left: Some(l.name.clone()),
            name_right: None,
            promoter_changed: false,
            promoter_left: Some(l.promoter.clone()),
            promoter_right: None,
            priority_changed: false,
            priority_left: Some(l.priority),
            priority_right: None,
            expression_cost_changed: false,
            expression_cost_left: Some(l.expression_cost),
            expression_cost_right: None,
            instruction_count_left: Some(l.instructions.len() as u32),
            instruction_count_right: None,
            instruction_diffs: instruction_diffs(Some(&l.instructions), None),
        }),
        (None, Some(r)) => Some(GeneDiff {
            index: index as u32,
            kind: GeneDiffKind::Added,
            name_changed: false,
            name_left: None,
            name_right: Some(r.name.clone()),
            promoter_changed: false,
            promoter_left: None,
            promoter_right: Some(r.promoter.clone()),
            priority_changed: false,
            priority_left: None,
            priority_right: Some(r.priority),
            expression_cost_changed: false,
            expression_cost_left: None,
            expression_cost_right: Some(r.expression_cost),
            instruction_count_left: None,
            instruction_count_right: Some(r.instructions.len() as u32),
            instruction_diffs: instruction_diffs(None, Some(&r.instructions)),
        }),
        (Some(l), Some(r)) => {
            let name_changed = l.name != r.name;
            let promoter_changed = l.promoter != r.promoter;
            let priority_changed = l.priority != r.priority;
            let expression_cost_changed = l.expression_cost != r.expression_cost;
            let diffs = instruction_diffs(Some(&l.instructions), Some(&r.instructions));
            if !(name_changed
                || promoter_changed
                || priority_changed
                || expression_cost_changed
                || !diffs.is_empty())
            {
                return None;
            }
            Some(GeneDiff {
                index: index as u32,
                kind: GeneDiffKind::Modified,
                name_changed,
                name_left: Some(l.name.clone()),
                name_right: Some(r.name.clone()),
                promoter_changed,
                promoter_left: Some(l.promoter.clone()),
                promoter_right: Some(r.promoter.clone()),
                priority_changed,
                priority_left: Some(l.priority),
                priority_right: Some(r.priority),
                expression_cost_changed,
                expression_cost_left: Some(l.expression_cost),
                expression_cost_right: Some(r.expression_cost),
                instruction_count_left: Some(l.instructions.len() as u32),
                instruction_count_right: Some(r.instructions.len() as u32),
                instruction_diffs: diffs,
            })
        }
    }
}

fn constant_diffs(left: &[i32], right: &[i32]) -> Vec<ConstantDiff> {
    let mut diffs = Vec::new();
    for index in 0..left.len().max(right.len()) {
        let l = left.get(index).copied();
        let r = right.get(index).copied();
        match (l, r) {
            (Some(l), Some(r)) if l != r => diffs.push(ConstantDiff {
                index: index as u32,
                kind: ConstantDiffKind::Changed,
                left: Some(l),
                right: Some(r),
            }),
            (Some(l), None) => diffs.push(ConstantDiff {
                index: index as u32,
                kind: ConstantDiffKind::Removed,
                left: Some(l),
                right: None,
            }),
            (None, Some(r)) => diffs.push(ConstantDiff {
                index: index as u32,
                kind: ConstantDiffKind::Inserted,
                left: None,
                right: Some(r),
            }),
            _ => {}
        }
    }
    diffs
}

fn noncoding_diff(left: &[u8], right: &[u8]) -> NoncodingDiff {
    let shared = left.len().min(right.len());
    let differing_bytes = (0..shared)
        .filter(|&index| left[index] != right[index])
        .count() as u32;
    let bytes_added = right.len().saturating_sub(left.len()) as u32;
    let bytes_removed = left.len().saturating_sub(right.len()) as u32;
    NoncodingDiff {
        changed: left != right,
        left_len: left.len() as u32,
        right_len: right.len() as u32,
        differing_bytes,
        bytes_added,
        bytes_removed,
    }
}

/// Compare two genomes by position and produce a deterministic report.
pub fn compare(left: &Genome, right: &Genome) -> Result<CompareReport, LabError> {
    let left_summary = GenomeSummary::from_genome(left)?;
    let right_summary = GenomeSummary::from_genome(right)?;
    let identical = left_summary.digest == right_summary.digest;

    let mut genes = Vec::new();
    for index in 0..left.genes.len().max(right.genes.len()) {
        if let Some(diff) = gene_diff(left.genes.get(index), right.genes.get(index), index) {
            genes.push(diff);
        }
    }
    let constants = constant_diffs(&left.constants, &right.constants);
    let noncoding = noncoding_diff(&left.noncoding, &right.noncoding);

    let mut distance = FeatureDistance::default();
    let mut instruction_diffs = 0u32;
    let mut metadata_changes = 0u32;
    for diff in &genes {
        match diff.kind {
            GeneDiffKind::Added => distance.genes_added += 1,
            GeneDiffKind::Removed => distance.genes_removed += 1,
            GeneDiffKind::Modified => distance.genes_modified += 1,
        }
        for word in &diff.instruction_diffs {
            instruction_diffs = instruction_diffs.saturating_add(1);
            match word.kind {
                InstructionChangeKind::Replaced => distance.instructions_replaced += 1,
                InstructionChangeKind::Inserted => distance.instructions_inserted += 1,
                InstructionChangeKind::Removed => distance.instructions_removed += 1,
            }
        }
        if diff.name_changed {
            distance.name_changes += 1;
            metadata_changes = metadata_changes.saturating_add(1);
        }
        if diff.promoter_changed {
            distance.promoter_changes += 1;
            metadata_changes = metadata_changes.saturating_add(1);
        }
        if diff.priority_changed {
            distance.priority_changes += 1;
            metadata_changes = metadata_changes.saturating_add(1);
        }
        if diff.expression_cost_changed {
            distance.expression_cost_changes += 1;
            metadata_changes = metadata_changes.saturating_add(1);
        }
    }
    distance.constant_pool_changes = constants.len() as u32;
    distance.noncoding_differing_bytes = noncoding.differing_bytes;
    distance.noncoding_bytes_added = noncoding.bytes_added;
    distance.noncoding_bytes_removed = noncoding.bytes_removed;

    let summary = CompareSummary {
        identical,
        gene_diffs: genes.len() as u32,
        instruction_diffs,
        metadata_changes,
        constant_diffs: constants.len() as u32,
        noncoding_changed: noncoding.changed,
        distance,
    };

    Ok(CompareReport {
        alignment: AlignmentBasis::AssumedByPosition,
        left: left_summary,
        right: right_summary,
        genes,
        constants,
        noncoding,
        summary,
    })
}

/// Decode two canonical genome byte strings and compare them.
pub fn compare_bytes(left: &[u8], right: &[u8]) -> Result<CompareReport, LabError> {
    let left = Genome::decode(left).map_err(LabError::Genome)?;
    let right = Genome::decode(right).map_err(LabError::Genome)?;
    compare(&left, &right)
}
