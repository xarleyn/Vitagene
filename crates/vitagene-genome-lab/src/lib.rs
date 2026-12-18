//! Vitagene Genome Lab core: deterministic drafts, official genome
//! assemble/validate/compare API, and an isolated VM-only sandbox.
//!
//! The crate is headless and independent from the simulation world, UI and
//! persistence layers: it depends only on `vitagene-genome`,
//! `vitagene-genevm` and `blake3`. Nothing here mutates world state, RNG
//! streams or cell populations; editing a draft or stepping the sandbox is
//! never an intervention.
//!
//! * [`draft`]: deterministic [`GenomeLab`] session with an immutable-revision
//!   draft FSM (`DraftId`, monotonic `DraftRevision`, validation states).
//! * [`assemble`]: canonical assembly/disassembly wrappers and the v1
//!   domain-separated genome digest `BLAKE3("VGEG1" || isa_version || bytes)`.
//! * [`validate`]: structural/limit/semantic diagnostics that keep structural
//!   errors separate from non-fatal runtime-fault warnings.
//! * [`compare`]: deterministic positional genome/revision delta, feature
//!   distance and summary with an explicit assumed-alignment marker.
//! * [`sandbox`]: VM-only runner around [`vitagene_genevm::GeneVm`] with
//!   deterministic fuel/budget/step limits and state snapshots.
//!
//! Values that are not exposed by the public VM API are represented by
//! [`Unavailable`] instead of being guessed or reconstructed.
//!
//! This crate uses only integer/fixed-point deterministic values, has no
//! `f32`/`f64` arithmetic, no `unsafe`, and no filesystem/network access.
#![forbid(unsafe_code)]

pub mod assemble;
pub mod compare;
pub mod draft;
pub mod error;
pub mod sandbox;
pub mod unavailable;
pub mod validate;

pub use assemble::{
    AssembledGenome, GENOME_DIGEST_DOMAIN, assemble, assemble_to_bytes, canonical_bytes,
    decode_genome, disassemble, disassemble_bytes, genome_digest, genome_digest_v1,
};
pub use compare::{
    AlignmentBasis, CompareReport, CompareSummary, ConstantDiff, ConstantDiffKind, FeatureDistance,
    GeneDiff, GeneDiffKind, GenomeSummary, InstructionChangeKind, NoncodingDiff, WordDiff, compare,
    compare_bytes,
};
pub use draft::{
    ApplyGate, Draft, DraftId, DraftRevision, DraftSnapshot, DraftSource, DraftState,
    DraftValidation, GenomeLab, compile_draft_source,
};
pub use error::LabError;
pub use sandbox::{
    DEFAULT_SANDBOX_FUEL_E, DEFAULT_SANDBOX_FUEL_RAW, DEFAULT_SANDBOX_MAX_STEPS,
    DEFAULT_SANDBOX_TICKS, RAW_PER_ENERGY, Sandbox, SandboxConfig, SandboxError, SandboxSnapshot,
    SandboxStep, SandboxStopReason, SandboxUnavailable,
};
pub use unavailable::Unavailable;
pub use validate::{
    GenomeStats, ValidationCategory, ValidationIssue, ValidationIssueKind, ValidationReport,
    ValidationSeverity, validate_bytes, validate_draft_source, validate_genome, validate_source,
};
