//! Vitagene genome subsystem.
//!
//! This crate owns the immutable genetic representation of cells:
//!
//! * [`isa`]: ISA v1 32-bit instruction encoding (45 opcodes, registers
//!   `R0..R15`, signed/unsigned 14-bit immediate, relative jumps).
//! * [`descriptor`]: shared machine-readable descriptors for all 45 opcodes
//!   (source of truth stays `isa.rs`).
//! * [`genome`]: genes, promoter conditions, and the canonical versioned
//!   binary genome format (`VGEN`, format 1, ISA v1).
//! * [`store`]: immutable content-addressed [`GenomeStore`] (BLAKE3 digest,
//!   deduplicating interning, snapshot export/import preserving `GenomeId`).
//! * [`asm`]: text assembler/disassembler with pseudo-instruction expansion
//!   and line-level diagnostics.
//! * [`mutate`]: safe deterministic mutation primitives for every mutation
//!   type from `docs/04-cell-and-genevm.md` (point, substitution, insertion,
//!   deletion, duplication, inversion, translocation, regulatory, crossover,
//!   fragment exchange / HGT, genome duplication).
//! * [`fixed`]: deterministic Q16.16 literal parsing and formatting.
//!
//! Nothing in this crate uses floating point, `unsafe`, filesystem or network
//! access.
#![forbid(unsafe_code)]

pub mod asm;
pub mod descriptor;
pub mod fixed;
pub mod genome;
pub mod isa;
pub mod mutate;
pub mod store;

pub use asm::{AsmError, assemble, assemble_to_bytes, disassemble, disassemble_bytes};
pub use descriptor::{
    ControlFlowKind, FlagEffect, InstructionDescriptor, MemoryAccessKind, OPCODE_DESCRIPTORS,
    opcode_descriptors,
};
pub use fixed::{FixedParseError, format_q16, parse_q16};
pub use genome::{
    CompareOp, Condition, ConditionSource, Gene, Genome, GenomeError, Promoter, PromoterLogic,
    validate_gene_name,
};
pub use isa::{
    Channel, FOUNDER_MAX_INSTRUCTIONS, FOUNDER_MIN_INSTRUCTIONS, IMM14_MAX, IMM14_MIN, ISA_VERSION,
    Instruction, MAX_CONSTANTS, MAX_GENE_NAME_LEN, MAX_GENES, MAX_GENOME_BYTES, MAX_INSTRUCTIONS,
    MAX_NONCODING_BYTES, MAX_PROMOTER_CONDITIONS, MEMORY_BYTES, MEMORY_WORDS, OPCODE_COUNT, Opcode,
    OpcodeCategory, Q16_FRACTIONAL_BITS, Q16_ONE, REGISTER_COUNT, ScanChannel,
};
pub use mutate::{FnRng, MutationKind, MutationRng, SplitMix64};
pub use store::{
    Digest, GenomeStore, GenomeStoreEntry, GenomeStoreSnapshot, StoreError, digest_bytes,
};
