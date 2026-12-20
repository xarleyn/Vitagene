//! Vitagene genome subsystem.
//!
//! This crate owns the immutable genetic representation of cells:
//!
//! * [`isa`]: ISA v1 32-bit instruction encoding (45 opcodes, registers
//!   `R0..R15`, signed/unsigned 14-bit immediate, relative jumps).
//! * [`descriptor`]: shared machine-readable descriptors for all 45 opcodes
//!   (source of truth stays `isa.rs`).
//! * [`genome`]: genes, promoter conditions, and the canonical versioned
//!   binary genome format (`VGEN`, formats 1 and 2, ISA v1).
//! * [`mutator`]: VGEN v2 genome-encoded mutator locus, mutation spectrum and
//!   copy fidelity.
//! * [`store`]: immutable content-addressed [`GenomeStore`] (BLAKE3 digest,
//!   deduplicating interning, snapshot export/import preserving `GenomeId`).
//! * [`asm`]: text assembler/disassembler with pseudo-instruction expansion
//!   and line-level diagnostics.
//! * [`mutate`]: safe deterministic mutation primitives for every mutation
//!   type from `docs/04-cell-and-genevm.md` (point, substitution, insertion,
//!   deletion, duplication, inversion, translocation, regulatory, crossover,
//!   fragment exchange / HGT, genome duplication) plus opt-in `PHN1`
//!   phenotype-cassette mutations.
//! * [`phenotype`]: deterministic [`PhenotypeV1`] decoder/digest for the
//!   23-byte `PHN1` cassette at the start of `noncoding` (visual derived data,
//!   not part of `state_hash`).
//! * [`kin`]: heritable neutral `KIN1` cassette (8 x `u16` alleles) with
//!   deterministic Q16.16 similarity and identity digest; coexists with a
//!   leading `PHN1` cassette.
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
pub mod kin;
pub mod mutate;
pub mod mutator;
pub mod phenotype;
pub mod store;

pub use asm::{AsmError, assemble, assemble_to_bytes, disassemble, disassemble_bytes};
pub use descriptor::{
    ControlFlowKind, FlagEffect, GenomeFormatDescriptor, InstructionDescriptor,
    MUTATION_KIND_NAMES, MemoryAccessKind, OPCODE_DESCRIPTORS, genome_format_descriptor,
    mutation_choice_name, mutation_kind_name, opcode_descriptors,
};
pub use fixed::{FixedParseError, format_q16, parse_q16};
pub use genome::{
    CompareOp, Condition, ConditionSource, FORMAT_VERSION_V1, FORMAT_VERSION_V2, Gene, Genome,
    GenomeError, Promoter, PromoterLogic, validate_gene_name,
};
pub use isa::{
    Channel, FOUNDER_MAX_INSTRUCTIONS, FOUNDER_MIN_INSTRUCTIONS, IMM14_MAX, IMM14_MIN, ISA_VERSION,
    Instruction, MAX_CONSTANTS, MAX_GENE_NAME_LEN, MAX_GENES, MAX_GENOME_BYTES, MAX_INSTRUCTIONS,
    MAX_NONCODING_BYTES, MAX_PROMOTER_CONDITIONS, MEMORY_BYTES, MEMORY_WORDS, OPCODE_COUNT, Opcode,
    OpcodeCategory, Q16_FRACTIONAL_BITS, Q16_ONE, REGISTER_COUNT, ScanChannel,
};
pub use kin::{
    KIN1_CASSETTE_LEN, KIN1_DEFAULT_LOCI, KIN1_FLAGS_V1, KIN1_IDENTITY_HASH_DOMAIN, KIN1_LOCI,
    KIN1_MAGIC, KIN1_MUTATION_PPM_SCALE, KIN1_VERSION, Kin1Cassette, decode_from_noncoding,
    with_kin1_cassette,
};
pub use mutate::{
    FnRng, MutationKind, MutationRng, SplitMix64, integrate_donor_gene, remap_donor_gene_at,
};
pub use mutator::{
    DEFAULT_CROSSOVER_WEIGHT, DEFAULT_FIDELITY_Q16, DEFAULT_MUTATION_WEIGHT, FIDELITY_SCALE,
    LOCUS_BLOCK_MAGIC, LOCUS_BLOCK_VERSION, MUTATION_KIND_COUNT, MutationChoice, MutatorLocus,
    MutatorLocusError,
};
pub use phenotype::{
    PHENOTYPE_DECODED_FIELDS_LEN, PHENOTYPE_DIGEST_DOMAIN, PHENOTYPE_MUTATION_PPM_SCALE,
    PHENOTYPE_PALETTE_VERSION, PHN1_CASSETTE_LEN, PHN1_FLAGS_V1, PHN1_MAGIC, PHN1_RESERVED_V1,
    PHN1_VERSION, PhenotypeMutationConfig, PhenotypeMutationKind, PhenotypeV1, SHAPE_CLASS_MAX,
    SHAPE_CLASS_NAMES, phenotype_digest, q0_16_to_q16,
};
pub use store::{
    Digest, GenomeStore, GenomeStoreEntry, GenomeStoreSnapshot, SensorReads, StoreError,
    digest_bytes,
};
