//! Vitagene core primitives: stable IDs, ticks, fixed-point arithmetic,
//! deterministic vectors, and explicit PRNG streams.
//!
//! This crate is the L0 foundation. It has no engine, UI, OS, or GPU
//! dependencies, forbids unsafe code, and never stores authoritative state in
//! floating point.

#![forbid(unsafe_code)]

mod fx;
mod ids;
mod rng;
mod vec2;

pub use fx::{FRAC_BITS, Fx, SCALE};
pub use ids::{BondId, CellId, ChunkPos, GenomeId, OrganismId, Tick};
pub use rng::{Pcg32, mix64};
pub use vec2::Vec2;

/// Base simulation tick rate (Hz). All subsystems run on multiples of this.
pub const BASE_TICK_HZ: u32 = 60;
/// Default environment/chemistry field update rate (Hz), every 3rd base tick.
pub const ENVIRONMENT_TICK_HZ: u32 = 20;
/// Default perception/action resolution rate (Hz), every 2nd base tick.
pub const PERCEPTION_TICK_HZ: u32 = 30;
/// Default GeneVM execution rate (Hz), every 2nd base tick.
pub const GENEVM_TICK_HZ: u32 = 30;
/// Default metabolism and signaling rate (Hz), every 6th base tick.
pub const METABOLISM_TICK_HZ: u32 = 10;
/// Default physics rate (Hz), every base tick.
pub const PHYSICS_TICK_HZ: u32 = 60;
/// Default statistics/analytics rate (Hz), once per second.
pub const STATISTICS_TICK_HZ: u32 = 1;

/// Default PRNG stream identifier reserved for generic simulation use.
pub const STREAM_SIMULATION: u32 = 0;
/// Default PRNG stream identifier for GeneVM execution.
pub const STREAM_GENEVM: u32 = 1;
/// Default PRNG stream identifier for action resolution.
pub const STREAM_ACTIONS: u32 = 2;
/// Default PRNG stream identifier for mutation/replication.
pub const STREAM_MUTATION: u32 = 3;
