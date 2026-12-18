//! Vitagene scheduler subsystem: deterministic fixed-step headless simulation.
//!
//! # Overview
//! * [`SimConfig`] collects world, field, cadence, cell, metabolism, VM,
//!   physics, offspring and sampling configuration with validation and a small
//!   Genesis-like [`SimConfig::default`].
//! * [`Simulation`] owns the world, cell/genome stores, physics bodies and
//!   bonds, morphogenesis component tracker, chemistry fields, per-cell
//!   GeneVM state, RNG streams, lineage graph, analytics metrics, replay log,
//!   and conservation ledger. Tick 0 is the fully materialized initial state;
//!   the first processed tick is 1.
//! * [`Simulation::state_hash`] / [`Simulation::state_hash_hex`] produce a
//!   canonical BLAKE3-256 digest of authoritative state.
//! * [`Simulation::snapshot_frame`] builds a validated protocol v1
//!   [`vitagene_protocol::SimFrameV1`].
//! * [`Simulation::audit`] and [`Simulation::summary`] expose exact matter and
//!   energy conservation accounting plus birth/death/population counters.
//!
//! The crate is headless, deterministic (integer/Q16.16 only, no floats in
//! state, no `HashMap` iteration in state/output), and forbids unsafe code.
//!
//! # Cadences (defaults)
//! Base tick 60 Hz; environment/chemistry 20 Hz (every 3rd tick); perception,
//! GeneVM, action resolution and evolution 30 Hz (every 2nd tick); metabolism
//! and light accumulator 10 Hz (every 6th tick); physics 60 Hz; statistics
//! 1 Hz (every 60th tick). Basal maintenance is charged every base tick.
#![forbid(unsafe_code)]

mod actions;
mod audit;
mod capture;
mod config;
mod env;
mod error;
mod frame;
mod hash;
pub mod host;
pub mod lod;
mod sim;

#[cfg(test)]
mod tests;

pub use actions::{
    ActionEnvelope, MetabolicKey, PRIORITY_ABSORB, PRIORITY_CONVERT, PRIORITY_DIVIDE,
    PRIORITY_REPAIR, PRIORITY_REPLICATE, PRIORITY_SYNTHESIZE, encode_envelope, encode_intent,
    intent_priority, is_metabolic_intent, metabolic_key, order_action_envelopes,
};
pub use audit::{BalanceAudit, MATTER_RESOURCE_COUNT, SimCounters, SimSummary, WorldBounds};
pub use capture::{
    CapturedActivation, CapturedMemoryDelta, CapturedRegisterDelta, CapturedTraceEntry,
    TickCapture, TickCapturePlan,
};
pub use config::{
    CadenceConfig, DEFAULT_INITIAL_CELLS, DEFAULT_LIGHT_RAW, DEFAULT_MAX_CELLS,
    DEFAULT_NUTRIENTS_RAW, DEFAULT_SPACING_RAW, DEFAULT_WORLD_CELLS, EVOLUTION_TICK_HZ,
    LIGHT_FULL_RAW, LightAxis, LightCycle, LightGradient, NUTRIENT_PATCH_STREAM,
    NutrientPatchPattern, SimConfig, SimConfigError, light_gradient_raw_at, nutrient_patch_centers,
};
pub use env::{WorldEnv, field_cell_coords, sample_local_light_raw};
pub use error::SimError;
pub use host::{
    G0_PHOTOTROPH_ASM, HOST_BRANCH_ID, HOST_WORLD_EPOCH, HOST_WORLD_ID, SimHost,
    default_genesis_simulation,
};
pub use sim::{
    FOUNDER_LINEAGE_ID, PENDING_METABOLIC_LIMIT, Simulation, build_sense_inputs, cell_mass,
    cell_radius, founder_positions,
};
