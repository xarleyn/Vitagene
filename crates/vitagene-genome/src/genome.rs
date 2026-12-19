//! Genome model, promoter conditions and canonical binary format.
//!
//! # Canonical binary format (VGEN, ISA version 1)
//!
//! All multi-byte integers are little-endian. The format is strict: unknown
//! versions, invalid tags, out-of-range counts, trailing bytes and invalid
//! UTF-8 are rejected with a typed [`GenomeError`].
//!
//! Version 1 is the legacy format (no mutator locus). Version 2 keeps the
//! identical header/body layout and appends a canonical mutator locus block:
//!
//! ```text
//! offset  size  field
//! 0       4     magic = b"VGEN" (56 47 45 4E)
//! 4       2     format_version = 1 or 2
//! 6       2     isa_version = 1
//! 8       2     constant_count (0..=1024)
//! 10      2     gene_count (1..=256)
//! 12      4     noncoding_len (0..=4096)
//! 16      ...   constants: constant_count * i32 (Q16.16 pool)
//! ...     ...   noncoding: noncoding_len bytes
//! ...     ...   genes in order, each:
//!                 name_len: u8 (1..=32)
//!                 name: [u8; name_len] (ASCII identifier)
//!                 promoter_logic: u8 (0 = All, 1 = Any)
//!                 condition_count: u8 (0..=4)
//!                 conditions [condition_count], each 7 bytes:
//!                   source_kind: u8 (0 = Channel, 1 = GeneActive)
//!                   source_index: u8
//!                   compare_op: u8 (0 Lt, 1 Le, 2 Gt, 3 Ge, 4 Eq, 5 Ne)
//!                   threshold: i32 (Q16.16)
//!                 priority: i16
//!                 expression_cost: i32 (Q16.16, must be >= 0)
//!                 instruction_count: u16 (1..=4096 total across genes)
//!                 instructions: instruction_count * u32 (raw ISA words)
//! --- only when format_version == 2:
//! ...     4     mutator_block_magic = b"MUT1"
//! ...     2     mutator_block_version = 1
//! ...     4     fidelity_q16 (0..=65_536)
//! ...     2     crossover_weight (u16)
//! ...     18    weights[9] (u16 each, MutationKind::ALL order)
//! ```
//!
//! Canonical encoding rule: a genome without an explicit mutator locus
//! (`mutator == None`, the VGEN v1 model) encodes as version 1 and keeps its
//! legacy bytes/digest; a genome with `mutator == Some(locus)` encodes as
//! version 2. Both versions are accepted by [`Genome::decode`]; explicit
//! v1-to-v2 migration is [`Genome::migrate_v1_to_v2`].

use std::fmt;

use crate::isa::{
    Channel, ISA_VERSION, Instruction, MAX_CONSTANTS, MAX_GENE_NAME_LEN, MAX_GENES,
    MAX_GENOME_BYTES, MAX_INSTRUCTIONS, MAX_NONCODING_BYTES, MAX_PROMOTER_CONDITIONS, Q16_ONE,
};
use crate::mutator::{
    FIDELITY_SCALE, LOCUS_BLOCK_MAGIC, LOCUS_BLOCK_VERSION, MUTATION_KIND_COUNT, MutatorLocus,
    MutatorLocusError,
};

const MAGIC: [u8; 4] = *b"VGEN";

/// Legacy VGEN format version without a mutator locus block.
pub const FORMAT_VERSION_V1: u16 = 1;
/// VGEN format version with an explicit mutator locus block.
pub const FORMAT_VERSION_V2: u16 = 2;

/// Comparison operator used by promoter conditions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CompareOp {
    Lt = 0,
    Le = 1,
    Gt = 2,
    Ge = 3,
    Eq = 4,
    Ne = 5,
}

impl CompareOp {
    /// All comparison operators in encoding order.
    pub const ALL: [CompareOp; 6] = [
        CompareOp::Lt,
        CompareOp::Le,
        CompareOp::Gt,
        CompareOp::Ge,
        CompareOp::Eq,
        CompareOp::Ne,
    ];

    /// Evaluate `left <op> right` on raw Q16.16 values.
    pub const fn eval(self, left: i32, right: i32) -> bool {
        match self {
            CompareOp::Lt => left < right,
            CompareOp::Le => left <= right,
            CompareOp::Gt => left > right,
            CompareOp::Ge => left >= right,
            CompareOp::Eq => left == right,
            CompareOp::Ne => left != right,
        }
    }

    /// Encoding byte.
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decode an encoding byte.
    pub const fn from_u8(value: u8) -> Option<CompareOp> {
        match value {
            0 => Some(CompareOp::Lt),
            1 => Some(CompareOp::Le),
            2 => Some(CompareOp::Gt),
            3 => Some(CompareOp::Ge),
            4 => Some(CompareOp::Eq),
            5 => Some(CompareOp::Ne),
            _ => None,
        }
    }

    /// Canonical assembly symbol.
    pub const fn symbol(self) -> &'static str {
        match self {
            CompareOp::Lt => "<",
            CompareOp::Le => "<=",
            CompareOp::Gt => ">",
            CompareOp::Ge => ">=",
            CompareOp::Eq => "==",
            CompareOp::Ne => "!=",
        }
    }

    /// Parse an assembly comparator symbol.
    pub fn from_symbol(text: &str) -> Option<CompareOp> {
        match text.trim() {
            "<" => Some(CompareOp::Lt),
            "<=" => Some(CompareOp::Le),
            ">" => Some(CompareOp::Gt),
            ">=" => Some(CompareOp::Ge),
            "==" => Some(CompareOp::Eq),
            "!=" => Some(CompareOp::Ne),
            _ => None,
        }
    }
}

/// Source of a promoter condition value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConditionSource {
    /// External or internal channel index (`0..16`).
    Channel(u8),
    /// Effective activity of another gene (index in the genome).
    ///
    /// The VM supplies Q16.16 `1.0` when the gene is active in the epigenome
    /// and `0.0` otherwise.
    GeneActive(u8),
}

impl ConditionSource {
    /// Encoding source kind.
    pub const fn kind(self) -> u8 {
        match self {
            ConditionSource::Channel(_) => 0,
            ConditionSource::GeneActive(_) => 1,
        }
    }

    /// Encoding source index.
    pub const fn index(self) -> u8 {
        match self {
            ConditionSource::Channel(idx) | ConditionSource::GeneActive(idx) => idx,
        }
    }
}

/// A single promoter condition: `source <op> threshold`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Condition {
    /// Value source (channel or other gene's activity).
    pub source: ConditionSource,
    /// Comparison applied to source value and threshold.
    pub op: CompareOp,
    /// Q16.16 threshold.
    pub threshold: i32,
}

impl Condition {
    /// Create a channel condition.
    pub const fn channel(channel: Channel, op: CompareOp, threshold: i32) -> Self {
        Self {
            source: ConditionSource::Channel(channel.as_u8()),
            op,
            threshold,
        }
    }

    /// Evaluate the condition.
    ///
    /// `channels` holds Q16.16 channel values. `gene_active(index)` reports
    /// epigenome activity for `ConditionSource::GeneActive`.
    pub fn eval<F: Fn(u8) -> bool>(&self, channels: &[i32; 16], gene_active: &F) -> bool {
        let value = match self.source {
            ConditionSource::Channel(idx) => {
                if (idx as usize) < channels.len() {
                    channels[idx as usize]
                } else {
                    0
                }
            }
            ConditionSource::GeneActive(idx) => {
                if gene_active(idx) {
                    Q16_ONE
                } else {
                    0
                }
            }
        };
        self.op.eval(value, self.threshold)
    }
}

/// Boolean combining rule for promoter conditions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PromoterLogic {
    /// All conditions must hold (conjunction).
    All = 0,
    /// At least one condition must hold (disjunction).
    Any = 1,
}

impl PromoterLogic {
    /// Decode an encoding byte.
    pub const fn from_u8(value: u8) -> Option<PromoterLogic> {
        match value {
            0 => Some(PromoterLogic::All),
            1 => Some(PromoterLogic::Any),
            _ => None,
        }
    }

    /// Encoding byte.
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Canonical keyword.
    pub const fn keyword(self) -> &'static str {
        match self {
            PromoterLogic::All => "ALL",
            PromoterLogic::Any => "ANY",
        }
    }
}

/// Regulatory region controlling whether a gene is activated.
///
/// An empty condition list is always satisfied (constitutive promoter),
/// regardless of the logic value. The VM stores the logic bit faithfully.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Promoter {
    /// Combining rule for multiple conditions.
    pub logic: PromoterLogic,
    /// Conditions (at most [`MAX_PROMOTER_CONDITIONS`]).
    pub conditions: Vec<Condition>,
}

impl Default for Promoter {
    fn default() -> Self {
        Self::always()
    }
}

impl Promoter {
    /// Constitutive promoter: no conditions, always active.
    pub fn always() -> Self {
        Self {
            logic: PromoterLogic::All,
            conditions: Vec::new(),
        }
    }

    /// Promotion with explicit logic and conditions.
    pub fn new(logic: PromoterLogic, conditions: Vec<Condition>) -> Self {
        Self { logic, conditions }
    }

    /// Evaluate the promoter against channel values and gene activity.
    pub fn is_satisfied<F: Fn(u8) -> bool>(&self, channels: &[i32; 16], gene_active: &F) -> bool {
        if self.conditions.is_empty() {
            return true;
        }
        match self.logic {
            PromoterLogic::All => self
                .conditions
                .iter()
                .all(|cond| cond.eval(channels, gene_active)),
            PromoterLogic::Any => self
                .conditions
                .iter()
                .any(|cond| cond.eval(channels, gene_active)),
        }
    }

    /// Validate structural limits.
    pub fn validate(&self) -> Result<(), GenomeError> {
        if self.conditions.len() > MAX_PROMOTER_CONDITIONS {
            return Err(GenomeError::TooManyPromoterConditions {
                count: self.conditions.len(),
                max: MAX_PROMOTER_CONDITIONS,
            });
        }
        for cond in &self.conditions {
            if cond.source.kind() == 0 && cond.source.index() as usize >= 16 {
                return Err(GenomeError::InvalidChannel(cond.source.index()));
            }
        }
        Ok(())
    }
}

/// One gene: regulatory region, priority, expression cost and instruction body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gene {
    /// Unique-ish ASCII identifier (`[A-Za-z_][A-Za-z0-9_]*`, max 32 bytes).
    pub name: String,
    /// Regulatory conditions for activation.
    pub promoter: Promoter,
    /// Activation priority when genes compete for the per-tick budget.
    /// Higher values activate earlier; ties break by gene index.
    pub priority: i16,
    /// Additional Q16.16 fuel cost paid when the gene is activated (>= 0).
    pub expression_cost: i32,
    /// Instruction body (must contain at least one instruction).
    pub instructions: Vec<Instruction>,
}

impl Gene {
    /// Create a constitutive gene with default priority and zero extra cost.
    pub fn new(name: impl Into<String>, instructions: Vec<Instruction>) -> Self {
        Self {
            name: name.into(),
            promoter: Promoter::always(),
            priority: 0,
            expression_cost: 0,
            instructions,
        }
    }

    /// Builder helper: set promoter.
    pub fn with_promoter(mut self, promoter: Promoter) -> Self {
        self.promoter = promoter;
        self
    }

    /// Builder helper: set priority.
    pub fn with_priority(mut self, priority: i16) -> Self {
        self.priority = priority;
        self
    }

    /// Builder helper: set extra expression cost.
    pub fn with_expression_cost(mut self, cost: i32) -> Self {
        self.expression_cost = cost;
        self
    }

    /// Validate this gene.
    pub fn validate(&self, gene_index: usize) -> Result<(), GenomeError> {
        validate_gene_name(&self.name).map_err(|reason| GenomeError::InvalidGeneName {
            gene: gene_index,
            reason,
        })?;
        if self.instructions.is_empty() {
            return Err(GenomeError::EmptyGene { gene: gene_index });
        }
        if self.expression_cost < 0 {
            return Err(GenomeError::NegativeExpressionCost(self.expression_cost));
        }
        self.promoter.validate()
    }
}

/// Validate a gene name as an ASCII identifier up to [`MAX_GENE_NAME_LEN`].
pub fn validate_gene_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("name is empty".to_string());
    }
    if name.len() > MAX_GENE_NAME_LEN {
        return Err(format!(
            "name is {} bytes (max {MAX_GENE_NAME_LEN})",
            name.len()
        ));
    }
    let mut chars = name.chars();
    let first = chars.next().expect("non-empty name");
    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err(format!("invalid first character `{first}`"));
    }
    for ch in chars {
        if !(ch.is_ascii_alphanumeric() || ch == '_') {
            return Err(format!("invalid character `{ch}`"));
        }
    }
    Ok(())
}

/// An immutable canonical genome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Genome {
    /// Gene table in activation tie-break order.
    pub genes: Vec<Gene>,
    /// Shared Q16.16 constant pool addressed by `LOAD` mode 1.
    pub constants: Vec<i32>,
    /// Optional non-coding bytes preserved by the canonical format.
    pub noncoding: Vec<u8>,
    /// VGEN v2 mutator locus; `None` is the legacy VGEN v1 default locus.
    pub mutator: Option<MutatorLocus>,
}

impl Genome {
    /// Create a genome from genes with an empty constant pool and non-coding region.
    pub fn new(genes: Vec<Gene>) -> Self {
        Self {
            genes,
            constants: Vec::new(),
            noncoding: Vec::new(),
            mutator: None,
        }
    }

    /// Attach an explicit VGEN v2 mutator locus (switches canonical encoding
    /// to format version 2).
    pub fn with_mutator_locus(mut self, locus: MutatorLocus) -> Self {
        self.mutator = Some(locus);
        self
    }

    /// Attach or clear the explicit VGEN v2 mutator locus.
    pub fn with_optional_mutator_locus(mut self, locus: Option<MutatorLocus>) -> Self {
        self.mutator = locus;
        self
    }

    /// Explicit VGEN v2 mutator locus, if present.
    pub const fn mutator_locus(&self) -> Option<MutatorLocus> {
        self.mutator
    }

    /// Effective mutator locus: explicit VGEN v2 locus or the implicit legacy
    /// default (uniform weights, zero fidelity, zero crossover weight).
    pub fn effective_mutator_locus(&self) -> MutatorLocus {
        self.mutator.unwrap_or_default()
    }

    /// Format version used by [`Genome::encode`] for this genome.
    pub const fn format_version(&self) -> u16 {
        if self.mutator.is_some() {
            FORMAT_VERSION_V2
        } else {
            FORMAT_VERSION_V1
        }
    }

    /// Return an explicit VGEN v2 genome: a genome without a locus gets the
    /// explicit default locus; an existing explicit locus is preserved.
    pub fn to_v2(&self) -> Genome {
        let mut genome = self.clone();
        if genome.mutator.is_none() {
            genome.mutator = Some(MutatorLocus::default());
        }
        genome
    }

    /// Total number of instructions across all genes.
    pub fn instruction_count(&self) -> usize {
        self.genes.iter().map(|g| g.instructions.len()).sum()
    }

    /// True if the total instruction count is within the founder range 64–256.
    pub fn is_founder_sized(&self) -> bool {
        let count = self.instruction_count();
        (crate::isa::FOUNDER_MIN_INSTRUCTIONS..=crate::isa::FOUNDER_MAX_INSTRUCTIONS)
            .contains(&count)
    }

    /// Validate all structural invariants and limits.
    pub fn validate(&self) -> Result<(), GenomeError> {
        if self.genes.is_empty() {
            return Err(GenomeError::NoGenes);
        }
        if self.genes.len() > MAX_GENES {
            return Err(GenomeError::TooManyGenes {
                count: self.genes.len(),
                max: MAX_GENES,
            });
        }
        if self.constants.len() > MAX_CONSTANTS {
            return Err(GenomeError::TooManyConstants {
                count: self.constants.len(),
                max: MAX_CONSTANTS,
            });
        }
        if self.noncoding.len() > MAX_NONCODING_BYTES {
            return Err(GenomeError::NoncodingTooLarge {
                size: self.noncoding.len(),
                max: MAX_NONCODING_BYTES,
            });
        }
        let mut total_instructions = 0usize;
        for (idx, gene) in self.genes.iter().enumerate() {
            gene.validate(idx)?;
            total_instructions += gene.instructions.len();
            if total_instructions > MAX_INSTRUCTIONS {
                return Err(GenomeError::TooManyInstructions {
                    count: total_instructions,
                    max: MAX_INSTRUCTIONS,
                });
            }
        }
        if let Some(locus) = &self.mutator {
            locus.validate()?;
        }
        Ok(())
    }

    /// Encode this genome into its canonical binary representation.
    ///
    /// Genomes without an explicit mutator locus encode as VGEN version 1 to
    /// preserve legacy bytes and digests; genomes with `mutator == Some(_)`
    /// encode as VGEN version 2.
    pub fn encode(&self) -> Result<Vec<u8>, GenomeError> {
        self.validate()?;
        match self.mutator {
            Some(locus) => self.encode_with_version(FORMAT_VERSION_V2, Some(locus)),
            None => self.encode_with_version(FORMAT_VERSION_V1, None),
        }
    }

    /// Encode this genome as VGEN version 2, materializing the explicit
    /// default locus when none is attached.
    ///
    /// Decoding the result yields a genome with an explicit `Some(default)`
    /// locus (canonical VGEN v2 bytes). Use [`Genome::migrate_v1_to_v2`] for
    /// the explicit v1-bytes to v2-bytes migration path.
    pub fn encode_v2(&self) -> Result<Vec<u8>, GenomeError> {
        self.validate()?;
        self.encode_with_version(FORMAT_VERSION_V2, Some(self.mutator.unwrap_or_default()))
    }

    fn encode_with_version(
        &self,
        format_version: u16,
        locus: Option<MutatorLocus>,
    ) -> Result<Vec<u8>, GenomeError> {
        let mut out = Vec::with_capacity(64 + self.genes.len() * 16);
        out.extend_from_slice(&MAGIC);
        push_u16(&mut out, format_version);
        push_u16(&mut out, ISA_VERSION);
        push_u16(&mut out, self.constants.len() as u16);
        push_u16(&mut out, self.genes.len() as u16);
        push_u32(&mut out, self.noncoding.len() as u32);
        for constant in &self.constants {
            push_i32(&mut out, *constant);
        }
        out.extend_from_slice(&self.noncoding);
        for gene in &self.genes {
            let name_bytes = gene.name.as_bytes();
            out.push(name_bytes.len() as u8);
            out.extend_from_slice(name_bytes);
            out.push(gene.promoter.logic.as_u8());
            out.push(gene.promoter.conditions.len() as u8);
            for cond in &gene.promoter.conditions {
                out.push(cond.source.kind());
                out.push(cond.source.index());
                out.push(cond.op.as_u8());
                push_i32(&mut out, cond.threshold);
            }
            push_i16(&mut out, gene.priority);
            push_i32(&mut out, gene.expression_cost);
            push_u16(&mut out, gene.instructions.len() as u16);
            for insn in &gene.instructions {
                push_u32(&mut out, insn.word());
            }
        }
        if format_version == FORMAT_VERSION_V2 {
            let locus = locus.unwrap_or_default();
            out.extend_from_slice(&LOCUS_BLOCK_MAGIC);
            push_u16(&mut out, LOCUS_BLOCK_VERSION);
            push_u32(&mut out, locus.fidelity_q16);
            push_u16(&mut out, locus.crossover_weight);
            for weight in locus.weights {
                push_u16(&mut out, weight);
            }
        }
        if out.len() > MAX_GENOME_BYTES {
            return Err(GenomeError::TooLarge {
                size: out.len(),
                max: MAX_GENOME_BYTES,
            });
        }
        Ok(out)
    }

    /// Decode a genome from canonical binary bytes (VGEN v1 or v2).
    ///
    /// This function is total: any byte slice either decodes to a valid genome
    /// or returns a typed [`GenomeError`]; it never panics or reads out of bounds.
    pub fn decode(bytes: &[u8]) -> Result<Genome, GenomeError> {
        if bytes.len() > MAX_GENOME_BYTES {
            return Err(GenomeError::TooLarge {
                size: bytes.len(),
                max: MAX_GENOME_BYTES,
            });
        }
        let mut reader = Reader::new(bytes);
        let magic = reader.read_array::<4>()?;
        if magic != MAGIC {
            return Err(GenomeError::InvalidMagic);
        }
        let format_version = reader.read_u16()?;
        if format_version != FORMAT_VERSION_V1 && format_version != FORMAT_VERSION_V2 {
            return Err(GenomeError::UnsupportedFormatVersion(format_version));
        }
        let isa_version = reader.read_u16()?;
        if isa_version != ISA_VERSION {
            return Err(GenomeError::UnsupportedIsaVersion(isa_version));
        }
        let constant_count = reader.read_u16()? as usize;
        if constant_count > MAX_CONSTANTS {
            return Err(GenomeError::TooManyConstants {
                count: constant_count,
                max: MAX_CONSTANTS,
            });
        }
        let gene_count = reader.read_u16()? as usize;
        if gene_count == 0 {
            return Err(GenomeError::NoGenes);
        }
        if gene_count > MAX_GENES {
            return Err(GenomeError::TooManyGenes {
                count: gene_count,
                max: MAX_GENES,
            });
        }
        let noncoding_len = reader.read_u32()? as usize;
        if noncoding_len > MAX_NONCODING_BYTES {
            return Err(GenomeError::NoncodingTooLarge {
                size: noncoding_len,
                max: MAX_NONCODING_BYTES,
            });
        }
        // Quick lower-bound check so huge declared regions fail before allocation.
        let remaining_after_header = reader.remaining();
        let minimum_payload = constant_count
            .checked_mul(4)
            .and_then(|n| n.checked_add(noncoding_len))
            .and_then(|n| n.checked_add(gene_count * 14))
            .ok_or(GenomeError::UnexpectedEof {
                offset: reader.offset(),
                needed: 1,
            })?;
        if remaining_after_header < minimum_payload {
            return Err(GenomeError::UnexpectedEof {
                offset: reader.offset(),
                needed: minimum_payload - remaining_after_header,
            });
        }

        let mut constants = Vec::with_capacity(constant_count);
        for _ in 0..constant_count {
            constants.push(reader.read_i32()?);
        }
        let noncoding = reader.read_bytes(noncoding_len)?.to_vec();

        let mut genes = Vec::with_capacity(gene_count);
        let mut total_instructions = 0usize;
        for gene_index in 0..gene_count {
            let name_len = reader.read_u8()? as usize;
            if name_len == 0 || name_len > MAX_GENE_NAME_LEN {
                return Err(if name_len == 0 {
                    GenomeError::InvalidGeneName {
                        gene: gene_index,
                        reason: "name is empty".to_string(),
                    }
                } else {
                    GenomeError::GeneNameTooLong {
                        len: name_len,
                        max: MAX_GENE_NAME_LEN,
                    }
                });
            }
            let name_bytes = reader.read_bytes(name_len)?;
            let name = std::str::from_utf8(name_bytes)
                .map_err(|_| GenomeError::InvalidUtf8(gene_index))?
                .to_string();
            validate_gene_name(&name).map_err(|reason| GenomeError::InvalidGeneName {
                gene: gene_index,
                reason,
            })?;

            let logic_byte = reader.read_u8()?;
            let logic = PromoterLogic::from_u8(logic_byte)
                .ok_or(GenomeError::InvalidPromoterLogic(logic_byte))?;
            let condition_count = reader.read_u8()? as usize;
            if condition_count > MAX_PROMOTER_CONDITIONS {
                return Err(GenomeError::TooManyPromoterConditions {
                    count: condition_count,
                    max: MAX_PROMOTER_CONDITIONS,
                });
            }
            let mut conditions = Vec::with_capacity(condition_count);
            for _ in 0..condition_count {
                let kind = reader.read_u8()?;
                let index = reader.read_u8()?;
                let source = match kind {
                    0 => {
                        if index as usize >= 16 {
                            return Err(GenomeError::InvalidChannel(index));
                        }
                        ConditionSource::Channel(index)
                    }
                    1 => ConditionSource::GeneActive(index),
                    other => return Err(GenomeError::InvalidConditionSource(other)),
                };
                let op_byte = reader.read_u8()?;
                let op =
                    CompareOp::from_u8(op_byte).ok_or(GenomeError::InvalidCompareOp(op_byte))?;
                let threshold = reader.read_i32()?;
                conditions.push(Condition {
                    source,
                    op,
                    threshold,
                });
            }
            let priority = reader.read_i16()?;
            let expression_cost = reader.read_i32()?;
            if expression_cost < 0 {
                return Err(GenomeError::NegativeExpressionCost(expression_cost));
            }
            let instruction_count = reader.read_u16()? as usize;
            if instruction_count == 0 {
                return Err(GenomeError::EmptyGene { gene: gene_index });
            }
            total_instructions = total_instructions.saturating_add(instruction_count);
            if total_instructions > MAX_INSTRUCTIONS {
                return Err(GenomeError::TooManyInstructions {
                    count: total_instructions,
                    max: MAX_INSTRUCTIONS,
                });
            }
            let mut instructions = Vec::with_capacity(instruction_count);
            for _ in 0..instruction_count {
                instructions.push(Instruction::from_word(reader.read_u32()?));
            }
            genes.push(Gene {
                name,
                promoter: Promoter { logic, conditions },
                priority,
                expression_cost,
                instructions,
            });
        }
        let mutator = if format_version == FORMAT_VERSION_V2 {
            let block_magic = reader.read_array::<4>()?;
            if block_magic != LOCUS_BLOCK_MAGIC {
                return Err(GenomeError::InvalidMutatorBlockMagic);
            }
            let block_version = reader.read_u16()?;
            if block_version != LOCUS_BLOCK_VERSION {
                return Err(GenomeError::UnsupportedMutatorBlockVersion(block_version));
            }
            let fidelity_q16 = reader.read_u32()?;
            if fidelity_q16 > FIDELITY_SCALE {
                return Err(GenomeError::InvalidMutatorLocus(
                    MutatorLocusError::FidelityOutOfRange(fidelity_q16),
                ));
            }
            let crossover_weight = reader.read_u16()?;
            let mut weights = [0u16; MUTATION_KIND_COUNT];
            for weight in &mut weights {
                *weight = reader.read_u16()?;
            }
            let locus = MutatorLocus {
                fidelity_q16,
                weights,
                crossover_weight,
            };
            locus.validate()?;
            Some(locus)
        } else {
            None
        };
        if reader.remaining() != 0 {
            return Err(GenomeError::TrailingBytes(reader.offset()));
        }
        let genome = Genome {
            genes,
            constants,
            noncoding,
            mutator,
        };
        genome.validate()?;
        Ok(genome)
    }

    /// Strict VGEN v1 decoder: rejects v2 bytes with a typed error.
    pub fn decode_v1(bytes: &[u8]) -> Result<Genome, GenomeError> {
        if bytes.len() < 6 {
            return Genome::decode(bytes);
        }
        if bytes[0..4] != MAGIC {
            return Err(GenomeError::InvalidMagic);
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != FORMAT_VERSION_V1 {
            return Err(GenomeError::NotV1Genome { actual: version });
        }
        Genome::decode(bytes)
    }

    /// Explicit VGEN v1 -> VGEN v2 migration: decode v1 bytes unchanged and
    /// re-encode with an explicit default mutator locus block.
    ///
    /// This is the only implicit-to-explicit format migration rule: no legacy
    /// bytes are rewritten in place and non-default mutator parameters are
    /// never invented. Passing v2 bytes returns a typed error; decode and
    /// re-encode them normally instead.
    pub fn migrate_v1_to_v2(bytes: &[u8]) -> Result<Vec<u8>, GenomeError> {
        let genome = Genome::decode_v1(bytes)?;
        genome.to_v2().encode()
    }
}

/// Errors produced by genome validation, encoding or decoding.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GenomeError {
    /// Encoded genome exceeds the hard safety bound.
    #[error("genome is too large: {size} bytes (max {max})")]
    TooLarge {
        /// Actual size.
        size: usize,
        /// Maximum allowed size.
        max: usize,
    },
    /// Input ended before the declared field finished.
    #[error("unexpected end of genome at offset {offset} (needed {needed} more bytes)")]
    UnexpectedEof {
        /// Byte offset of the failed read.
        offset: usize,
        /// Number of missing bytes.
        needed: usize,
    },
    /// Header magic does not equal `VGEN`.
    #[error("invalid genome magic bytes")]
    InvalidMagic,
    /// Unknown genome format version.
    #[error("unsupported genome format version {0}")]
    UnsupportedFormatVersion(u16),
    /// Expected VGEN v1 bytes for explicit migration.
    #[error("expected VGEN format version 1 for migration, got {actual}")]
    NotV1Genome {
        /// Format version found in the header.
        actual: u16,
    },
    /// VGEN v2 mutator locus block has an unknown magic tag.
    #[error("invalid mutator locus block magic bytes")]
    InvalidMutatorBlockMagic,
    /// Unknown mutator locus block version.
    #[error("unsupported mutator locus block version {0}")]
    UnsupportedMutatorBlockVersion(u16),
    /// Mutator locus failed validation.
    #[error("invalid mutator locus: {0}")]
    InvalidMutatorLocus(#[from] MutatorLocusError),
    /// Unknown ISA version.
    #[error("unsupported ISA version {0} (expected {expected})", expected = ISA_VERSION)]
    UnsupportedIsaVersion(u16),
    /// Extra bytes after the last gene.
    #[error("trailing bytes after genome at offset {0}")]
    TrailingBytes(usize),
    /// Gene name was not valid UTF-8.
    #[error("gene {0} has a non-UTF-8 name")]
    InvalidUtf8(usize),
    /// Gene name failed identifier validation.
    #[error("gene {gene} has invalid name: {reason}")]
    InvalidGeneName {
        /// Gene index.
        gene: usize,
        /// Validation reason.
        reason: String,
    },
    /// Gene name exceeds the limit.
    #[error("gene name is too long: {len} bytes (max {max})")]
    GeneNameTooLong {
        /// Length in bytes.
        len: usize,
        /// Maximum allowed length.
        max: usize,
    },
    /// Invalid promoter logic tag.
    #[error("invalid promoter logic byte {0}")]
    InvalidPromoterLogic(u8),
    /// Invalid condition source tag.
    #[error("invalid promoter condition source kind {0}")]
    InvalidConditionSource(u8),
    /// Invalid comparator tag.
    #[error("invalid comparison operator byte {0}")]
    InvalidCompareOp(u8),
    /// Channel index out of range.
    #[error("channel index {0} is out of range (0..16)")]
    InvalidChannel(u8),
    /// Genome has no genes.
    #[error("genome must contain at least one gene")]
    NoGenes,
    /// Genome has too many genes.
    #[error("too many genes: {count} (max {max})")]
    TooManyGenes {
        /// Declared count.
        count: usize,
        /// Maximum allowed count.
        max: usize,
    },
    /// A gene has an empty body.
    #[error("gene {gene} has no instructions")]
    EmptyGene {
        /// Gene index.
        gene: usize,
    },
    /// Total instructions exceed the limit.
    #[error("too many instructions: {count} (max {max})")]
    TooManyInstructions {
        /// Total count.
        count: usize,
        /// Maximum allowed count.
        max: usize,
    },
    /// Constant pool exceeds the limit.
    #[error("too many constants: {count} (max {max})")]
    TooManyConstants {
        /// Count.
        count: usize,
        /// Maximum allowed count.
        max: usize,
    },
    /// Promoter has too many conditions.
    #[error("too many promoter conditions: {count} (max {max})")]
    TooManyPromoterConditions {
        /// Count.
        count: usize,
        /// Maximum allowed count.
        max: usize,
    },
    /// Non-coding region exceeds the limit.
    #[error("non-coding region is too large: {size} bytes (max {max})")]
    NoncodingTooLarge {
        /// Size in bytes.
        size: usize,
        /// Maximum allowed size.
        max: usize,
    },
    /// Expression cost must be non-negative.
    #[error("negative expression cost {0} is not allowed")]
    NegativeExpressionCost(i32),
}

impl fmt::Display for Genome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Genome({} genes, {} instructions, {} constants)",
            self.genes.len(),
            self.instruction_count(),
            self.constants.len()
        )
    }
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_i16(out: &mut Vec<u8>, value: i16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_i32(out: &mut Vec<u8>, value: i32) {
    out.extend_from_slice(&value.to_le_bytes());
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn offset(&self) -> usize {
        self.pos
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], GenomeError> {
        let offset = self.pos;
        let end = offset.checked_add(len).ok_or(GenomeError::UnexpectedEof {
            offset,
            needed: len,
        })?;
        if end > self.bytes.len() {
            return Err(GenomeError::UnexpectedEof {
                offset,
                needed: end.saturating_sub(self.bytes.len()),
            });
        }
        self.pos = end;
        Ok(&self.bytes[offset..end])
    }

    fn read_array<const N: usize>(&mut self) -> Result<[u8; N], GenomeError> {
        let slice = self.read_bytes(N)?;
        let mut arr = [0u8; N];
        arr.copy_from_slice(slice);
        Ok(arr)
    }

    fn read_u8(&mut self) -> Result<u8, GenomeError> {
        Ok(self.read_array::<1>()?[0])
    }

    fn read_u16(&mut self) -> Result<u16, GenomeError> {
        Ok(u16::from_le_bytes(self.read_array::<2>()?))
    }

    fn read_i16(&mut self) -> Result<i16, GenomeError> {
        Ok(i16::from_le_bytes(self.read_array::<2>()?))
    }

    fn read_u32(&mut self) -> Result<u32, GenomeError> {
        Ok(u32::from_le_bytes(self.read_array::<4>()?))
    }

    fn read_i32(&mut self) -> Result<i32, GenomeError> {
        Ok(i32::from_le_bytes(self.read_array::<4>()?))
    }
}
