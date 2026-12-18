//! Vitagene benchmark harness: reproducible Criterion micro-benchmarks and an
//! end-to-end runner emitting `vitagene.bench-report` v1 JSON.
//!
//! The crate is a measurement tool. It never changes simulation semantics,
//! formats, RNG streams or `state_hash`; timings are kept separate from the
//! deterministic report projection (`Report::deterministic_json`).
// Only the Windows process-memory probe uses a small OS FFI call; all
// simulation and benchmark logic is safe code.

pub mod config;
pub mod env;
pub mod memory;
pub mod report;
pub mod runner;
pub mod stats;
pub mod suite;
