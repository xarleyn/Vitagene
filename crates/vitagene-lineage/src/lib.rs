//! Vitagene lineage subsystem: mutation records and a deterministic origin DAG.
//!
//! The crate is pure data and algorithms: it depends only on `vitagene-core`
//! identifiers/fixed-point primitives, never on simulation, persistence, UI or
//! protocol crates. All iteration and export order is deterministic (BTreeMap/
//! sorted vectors); no floating point is used for stored statistics.

#![forbid(unsafe_code)]

mod graph;
mod mutation;
mod stats;

pub use graph::{LineageError, LineageGraph, MAX_NON_VERTICAL_PARENTS, MAX_PARENTS};
pub use mutation::{
    EdgeKind, GenomeDigest, LineageEdge, LineageEventId, LineageFate, LineageId, MutationKind,
    MutationRecord,
};
pub use stats::GenerationStats;
