//! Structural and semantic validation for Genome Lab drafts.
//!
//! Structural problems (format, decoding, limits, promoter encoding) are
//! errors and make a draft invalid. Patterns that the ISA explicitly treats as
//! non-fatal runtime faults (unknown opcodes, out-of-range static jump targets,
//! bad `LOAD`/`STORE` operands, out-of-range constant/gene targets) are
//! reported as deterministic warnings so the draft remains structurally valid
//! while the user sees the runtime risk. Runtime [`vitagene_genevm::FaultKind`]
//! values are never invented during validation.

use std::fmt;

use vitagene_genome::{AsmError, ConditionSource, Genome, GenomeError, Opcode};

use crate::assemble::genome_digest_v1;
use crate::draft::DraftSource;

/// Severity of a validation diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ValidationSeverity {
    /// Structural problem; the draft is invalid and cannot be applied.
    Error,
    /// Semantic/runtime-risk diagnostic; the draft stays valid.
    Warning,
}

/// Diagnostic category, aligned with `docs/13-debugger-contract.md` §13.10.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ValidationCategory {
    /// Assembly text syntax/format problem.
    Format,
    /// Canonical binary decoding problem.
    Decode,
    /// VGEN v1 structural limit violation (genes/instructions/constants/etc.).
    Limits,
    /// Statically invalid operand encoding (`LOAD` mode, `STORE` rb, pool index).
    Operands,
    /// Static jump target outside the current gene.
    Jumps,
    /// Promoter source/target problem.
    Promoter,
    /// Unknown opcode word (allowed, faulting NOP at runtime).
    Opcodes,
    /// Genome bytes decoded successfully but are not canonical.
    Canonical,
}

/// Typed validation diagnostic payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidationIssueKind {
    /// Assembly parse/assemble failure.
    Assembly(AsmError),
    /// Structural genome validation/decoding failure.
    Genome(GenomeError),
    /// Canonical encoding mismatch for supplied bytes.
    NonCanonicalEncoding {
        /// Length of re-encoded canonical bytes.
        canonical_len: usize,
        /// Length of supplied bytes.
        supplied_len: usize,
    },
    /// Opcode field is outside ISA v1 `0..=44`; the word is preserved.
    UnknownOpcode {
        /// Gene index.
        gene: u16,
        /// Instruction pointer inside the gene.
        pc: u32,
        /// Raw 32-bit instruction word.
        word: u32,
        /// Raw 6-bit opcode field.
        raw_opcode: u8,
    },
    /// Static jump target lies outside the current gene (runtime `InvalidJump`
    /// if the instruction is taken; unconditional `JMP` always faults).
    InvalidJumpTarget {
        /// Gene index.
        gene: u16,
        /// Instruction pointer inside the gene.
        pc: u32,
        /// Computed target index (may be negative or beyond `gene_len`).
        target: i64,
        /// Length of the current gene body in instructions.
        gene_len: u32,
        /// True for conditional jumps (`JEQ`/`JNE`/`JLT`/`JGE`).
        conditional: bool,
    },
    /// `LOAD` mode other than 0/1/2 (runtime `InvalidOperand`).
    InvalidLoadMode {
        /// Gene index.
        gene: u16,
        /// Instruction pointer inside the gene.
        pc: u32,
        /// `rb` field used as the load mode.
        mode: u8,
    },
    /// `STORE` with `rb != 0` (runtime `InvalidOperand`).
    StoreNonZeroRb {
        /// Gene index.
        gene: u16,
        /// Instruction pointer inside the gene.
        pc: u32,
        /// `rb` field.
        rb: u8,
    },
    /// `LOAD POOL[idx]` index outside the genome constant pool (runtime
    /// `InvalidAddress`).
    ConstantIndexOutOfRange {
        /// Gene index.
        gene: u16,
        /// Instruction pointer inside the gene.
        pc: u32,
        /// Unsigned 14-bit pool index.
        index: u16,
        /// Length of the constant pool.
        pool_len: u32,
    },
    /// `EXPRESS`/`SILENCE` target gene index outside the genome (runtime
    /// `InvalidOperand`).
    GeneTargetOutOfRange {
        /// Gene index containing the instruction.
        gene: u16,
        /// Instruction pointer inside the gene.
        pc: u32,
        /// Opcode holding the unsigned gene target.
        opcode: Opcode,
        /// Unsigned target gene index.
        target: u16,
        /// Number of genes in the genome.
        gene_count: u16,
    },
    /// Promoter `ACTIVE:<gene>` condition references a non-existent gene.
    PromoterGeneTargetOutOfRange {
        /// Gene index owning the promoter.
        gene: u16,
        /// Condition index (`0..=3`).
        condition: u8,
        /// Referenced gene index.
        target: u16,
        /// Number of genes in the genome.
        gene_count: u16,
    },
}

/// One deterministic validation diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationIssue {
    /// Error or warning.
    pub severity: ValidationSeverity,
    /// Diagnostic category.
    pub category: ValidationCategory,
    /// Structured typed payload.
    pub kind: ValidationIssueKind,
    /// Human-readable deterministic message.
    pub message: String,
}

impl fmt::Display for ValidationIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let level = match self.severity {
            ValidationSeverity::Error => "error",
            ValidationSeverity::Warning => "warning",
        };
        write!(f, "{level}: {}", self.message)
    }
}

/// Deterministic structural statistics of a parsed genome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GenomeStats {
    /// Number of genes.
    pub gene_count: u32,
    /// Total instructions across all genes.
    pub instruction_count: u32,
    /// Constant pool length.
    pub constant_count: u32,
    /// Non-coding region length in bytes.
    pub noncoding_bytes: u32,
    /// True when total instruction count is in the founder range 64..=256.
    pub founder_sized: bool,
}

impl GenomeStats {
    fn from_genome(genome: &Genome) -> Self {
        Self {
            gene_count: genome.genes.len() as u32,
            instruction_count: genome.instruction_count() as u32,
            constant_count: genome.constants.len() as u32,
            noncoding_bytes: genome.noncoding.len() as u32,
            founder_sized: genome.is_founder_sized(),
        }
    }
}

/// Result of validating a draft source, genome or canonical bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationReport {
    /// Domain-separated digest when the source compiled to a valid genome.
    pub digest: Option<[u8; 32]>,
    /// Structural statistics when a genome was parsed.
    pub stats: Option<GenomeStats>,
    /// Structural errors (empty means valid).
    pub errors: Vec<ValidationIssue>,
    /// Semantic/runtime-risk warnings (do not invalidate the draft).
    pub warnings: Vec<ValidationIssue>,
}

impl ValidationReport {
    /// True when there are no structural errors.
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }

    /// True when at least one structural error exists.
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    /// True when at least one warning exists.
    pub fn has_warnings(&self) -> bool {
        !self.warnings.is_empty()
    }

    /// Iterate errors first, then warnings (both in deterministic order).
    pub fn all_issues(&self) -> impl Iterator<Item = &ValidationIssue> {
        self.errors.iter().chain(self.warnings.iter())
    }
}

fn category_for_genome_error(error: &GenomeError) -> ValidationCategory {
    match error {
        GenomeError::TooLarge { .. }
        | GenomeError::TooManyGenes { .. }
        | GenomeError::TooManyInstructions { .. }
        | GenomeError::TooManyConstants { .. }
        | GenomeError::NoncodingTooLarge { .. }
        | GenomeError::NegativeExpressionCost(_)
        | GenomeError::GeneNameTooLong { .. }
        | GenomeError::EmptyGene { .. }
        | GenomeError::NoGenes => ValidationCategory::Limits,
        GenomeError::TooManyPromoterConditions { .. } | GenomeError::InvalidChannel(_) => {
            ValidationCategory::Promoter
        }
        GenomeError::UnexpectedEof { .. }
        | GenomeError::InvalidMagic
        | GenomeError::UnsupportedFormatVersion(_)
        | GenomeError::NotV1Genome { .. }
        | GenomeError::InvalidMutatorBlockMagic
        | GenomeError::UnsupportedMutatorBlockVersion(_)
        | GenomeError::InvalidMutatorLocus(_)
        | GenomeError::UnsupportedIsaVersion(_)
        | GenomeError::TrailingBytes(_)
        | GenomeError::InvalidUtf8(_)
        | GenomeError::InvalidGeneName { .. }
        | GenomeError::InvalidPromoterLogic(_)
        | GenomeError::InvalidConditionSource(_)
        | GenomeError::InvalidCompareOp(_) => ValidationCategory::Decode,
    }
}

fn category_for_asm_error(error: &AsmError) -> ValidationCategory {
    match error {
        AsmError::Genome(inner) => category_for_genome_error(inner),
        AsmError::Limit { .. } => ValidationCategory::Limits,
        AsmError::Syntax { .. }
        | AsmError::UnknownMnemonic { .. }
        | AsmError::InvalidRegister { .. }
        | AsmError::InvalidLiteral { .. }
        | AsmError::UnknownChannel { .. }
        | AsmError::UndefinedLabel { .. }
        | AsmError::DuplicateLabel { .. }
        | AsmError::UnknownGene { .. } => ValidationCategory::Format,
    }
}

fn error_issue(
    category: ValidationCategory,
    kind: ValidationIssueKind,
    message: String,
) -> ValidationIssue {
    ValidationIssue {
        severity: ValidationSeverity::Error,
        category,
        kind,
        message,
    }
}

fn warning_issue(
    category: ValidationCategory,
    kind: ValidationIssueKind,
    message: String,
) -> ValidationIssue {
    ValidationIssue {
        severity: ValidationSeverity::Warning,
        category,
        kind,
        message,
    }
}

fn report_from_asm_error(error: AsmError) -> ValidationReport {
    let category = category_for_asm_error(&error);
    let message = error.to_string();
    ValidationReport {
        digest: None,
        stats: None,
        errors: vec![error_issue(
            category,
            ValidationIssueKind::Assembly(error),
            message,
        )],
        warnings: Vec::new(),
    }
}

fn report_from_genome_error(error: GenomeError) -> ValidationReport {
    let category = category_for_genome_error(&error);
    let message = error.to_string();
    ValidationReport {
        digest: None,
        stats: None,
        errors: vec![error_issue(
            category,
            ValidationIssueKind::Genome(error),
            message,
        )],
        warnings: Vec::new(),
    }
}

/// Validate assembly source text.
pub fn validate_source(source: &str) -> ValidationReport {
    match vitagene_genome::assemble(source) {
        Ok(genome) => validate_genome(&genome),
        Err(error) => report_from_asm_error(error),
    }
}

/// Validate canonical genome bytes.
pub fn validate_bytes(bytes: &[u8]) -> ValidationReport {
    match Genome::decode(bytes) {
        Ok(genome) => {
            let mut report = validate_genome(&genome);
            if report.is_valid()
                && let Ok(canonical) = genome.encode()
                && canonical.as_slice() != bytes
            {
                let issue = error_issue(
                    ValidationCategory::Canonical,
                    ValidationIssueKind::NonCanonicalEncoding {
                        canonical_len: canonical.len(),
                        supplied_len: bytes.len(),
                    },
                    format!(
                        "genome bytes are not canonical: supplied {} bytes, canonical {} bytes",
                        bytes.len(),
                        canonical.len()
                    ),
                );
                report.digest = None;
                report.errors.insert(0, issue);
            }
            report
        }
        Err(error) => report_from_genome_error(error),
    }
}

/// Validate a parsed genome: structural limits first, then deterministic
/// semantic/runtime-risk warnings.
pub fn validate_genome(genome: &Genome) -> ValidationReport {
    let stats = GenomeStats::from_genome(genome);
    if let Err(error) = genome.validate() {
        let category = category_for_genome_error(&error);
        let message = error.to_string();
        return ValidationReport {
            digest: None,
            stats: Some(stats),
            errors: vec![error_issue(
                category,
                ValidationIssueKind::Genome(error),
                message,
            )],
            warnings: Vec::new(),
        };
    }

    let digest = genome.encode().ok().map(|bytes| genome_digest_v1(&bytes));
    let mut warnings = Vec::new();
    let gene_count = genome.genes.len() as u16;

    for (gene_index, gene) in genome.genes.iter().enumerate() {
        let gene_id = gene_index as u16;
        let gene_len = gene.instructions.len();
        for (pc_index, instruction) in gene.instructions.iter().enumerate() {
            let pc = pc_index as u32;
            let insn = *instruction;
            let word = insn.word();
            let Some(opcode) = insn.opcode() else {
                warnings.push(warning_issue(
                    ValidationCategory::Opcodes,
                    ValidationIssueKind::UnknownOpcode {
                        gene: gene_id,
                        pc,
                        word,
                        raw_opcode: insn.raw_opcode(),
                    },
                    format!(
                        "gene {gene_id} pc {pc}: unknown opcode {} (word 0x{word:08X}); executes as faulting NOP",
                        insn.raw_opcode()
                    ),
                ));
                continue;
            };

            if opcode.is_jump() {
                let target = i64::from(pc) + 1 + i64::from(insn.imm14());
                if target < 0 || target >= gene_len as i64 {
                    let conditional = opcode.is_conditional_jump();
                    warnings.push(warning_issue(
                        ValidationCategory::Jumps,
                        ValidationIssueKind::InvalidJumpTarget {
                            gene: gene_id,
                            pc,
                            target,
                            gene_len: gene_len as u32,
                            conditional,
                        },
                        format!(
                            "gene {gene_id} pc {pc}: {} target {target} is outside 0..{gene_len}{}",
                            opcode.mnemonic(),
                            if conditional {
                                " (faults if the jump is taken)"
                            } else {
                                ""
                            }
                        ),
                    ));
                }
            }

            match opcode {
                Opcode::Load => match insn.rb() {
                    0 | 2 => {}
                    1 => {
                        let index = insn.imm14_raw();
                        let pool_len = genome.constants.len();
                        if index as usize >= pool_len {
                            warnings.push(warning_issue(
                                ValidationCategory::Operands,
                                ValidationIssueKind::ConstantIndexOutOfRange {
                                    gene: gene_id,
                                    pc,
                                    index,
                                    pool_len: pool_len as u32,
                                },
                                format!(
                                    "gene {gene_id} pc {pc}: LOAD POOL[{index}] is outside constant pool of {pool_len} entries"
                                ),
                            ));
                        }
                    }
                    mode => {
                        warnings.push(warning_issue(
                            ValidationCategory::Operands,
                            ValidationIssueKind::InvalidLoadMode {
                                gene: gene_id,
                                pc,
                                mode,
                            },
                            format!(
                                "gene {gene_id} pc {pc}: LOAD mode {mode} is invalid (expected 0, 1 or 2)"
                            ),
                        ));
                    }
                },
                Opcode::Store => {
                    let rb = insn.rb();
                    if rb != 0 {
                        warnings.push(warning_issue(
                            ValidationCategory::Operands,
                            ValidationIssueKind::StoreNonZeroRb {
                                gene: gene_id,
                                pc,
                                rb,
                            },
                            format!("gene {gene_id} pc {pc}: STORE requires rb = 0, found {rb}"),
                        ));
                    }
                }
                Opcode::Express | Opcode::Silence => {
                    let target = insn.imm14_raw();
                    if target >= gene_count {
                        warnings.push(warning_issue(
                            ValidationCategory::Operands,
                            ValidationIssueKind::GeneTargetOutOfRange {
                                gene: gene_id,
                                pc,
                                opcode,
                                target,
                                gene_count,
                            },
                            format!(
                                "gene {gene_id} pc {pc}: {} targets gene {target} outside genome of {gene_count} genes",
                                opcode.mnemonic()
                            ),
                        ));
                    }
                }
                _ => {}
            }
        }

        for (condition_index, condition) in gene.promoter.conditions.iter().enumerate() {
            if let ConditionSource::GeneActive(raw_target) = condition.source
                && u16::from(raw_target) >= gene_count
            {
                warnings.push(warning_issue(
                    ValidationCategory::Promoter,
                    ValidationIssueKind::PromoterGeneTargetOutOfRange {
                        gene: gene_id,
                        condition: condition_index as u8,
                        target: u16::from(raw_target),
                        gene_count,
                    },
                    format!(
                        "gene {gene_id} promoter condition {condition_index}: ACTIVE:{raw_target} references a gene outside genome of {gene_count} genes"
                    ),
                ));
            }
        }
    }

    ValidationReport {
        digest,
        stats: Some(stats),
        errors: Vec::new(),
        warnings,
    }
}

/// Validate any draft source variant.
pub fn validate_draft_source(source: &DraftSource) -> ValidationReport {
    match source {
        DraftSource::Assembly(text) => validate_source(text),
        DraftSource::Genome(genome) => validate_genome(genome),
        DraftSource::Bytes(bytes) => validate_bytes(bytes),
    }
}
