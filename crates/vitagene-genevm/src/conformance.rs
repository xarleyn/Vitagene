//! Deterministic ISA v1 conformance harness.
//!
//! Each case is an independent normative fixture that exercises the public
//! `vitagene-genome` decoder/assembler and `vitagene-genevm` VM against
//! hard-coded expected values. Expected values are taken from the ISA/VM
//! contract (ADR-0006, ADR-0007, ADR-0009, docs/04), not from running the
//! implementation. A case whose expected behavior is not pinned down by the
//! normative documents returns [`ConformanceStatus::SpecGap`] with a concrete
//! question instead of asserting a guess.

#[macro_use]
mod harness;
mod cases_arithmetic;
mod cases_control;
mod cases_encoding;
mod cases_faults;
mod cases_lifecycle;
mod cases_memory;
mod cases_runtime;
mod cases_spec;
mod registry;
mod types;

pub use registry::{conformance_cases, run_case, run_conformance};
pub use types::{
    ConformanceCase, ConformanceReport, ConformanceRow, ConformanceStatus, ConformanceSummary,
};

#[cfg(test)]
#[path = "../tests/unit/conformance.rs"]
mod tests;
