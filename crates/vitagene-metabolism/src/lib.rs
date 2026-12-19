//! Vitagene metabolism subsystem: data-driven reaction catalog, light
//! accumulator, capacities, typed intent resolution (`ABSORB`/`SYNTHESIZE`/
//! `CONVERT`), ledgers, and conservation audits.
//!
//! # Units and resource mapping (ADR-0009)
//!
//! * `1 E = 65_536 raw Q16.16`; `1 u = 1/256 E = 256 raw`; `1 q = 65_536 raw`.
//! * Resources: `N` nutrients, `F` fuel/organic, `B` biomass, `M` membrane,
//!   `D` detritus, `X` toxin (see [`resource`]).
//! * Potentials per q: `N=0u`, `F=64u`, `B/M/D=48u`, `X=32u`.
//! * Catalytic reactions are data (`ReactionDef` in [`catalog`]); the engine
//!   in [`engine`] enforces canonical order `0,2,1,3,4,5,6,8`, one full `1q`
//!   quantum per reaction kind per 10 Hz metabolic tick, atomic rejection, and
//!   a per-cell light accumulator `a = min(1, a + I)` (overflow above 1 is
//!   discarded).
//! * The crate is headless, deterministic, forbids unsafe code, and stores no
//!   floating-point values in authoritative state.

#![forbid(unsafe_code)]

pub mod catalog;
pub mod config;
pub mod engine;
pub mod env;
pub mod error;
pub mod ledger;
pub mod resource;

pub use vitagene_cell::units;

pub use catalog::{
    CatalogError, DEFAULT_V1_EXECUTION_ORDER, FlowSite, REACTION_BIOMASS_CATABOLISM,
    REACTION_BIOMASS_SYNTHESIS, REACTION_DECOMPOSITION, REACTION_DETOXIFICATION,
    REACTION_DIGESTION, REACTION_MEMBRANE_SYNTHESIS, REACTION_PHOTOSYNTHESIS, REACTION_RESPIRATION,
    REACTION_TOXIN_SYNTHESIS, ReactionCatalog, ReactionDef, ReactionValidationError, StoichTerm,
    default_v1_defs,
};
pub use config::{MetabolismConfig, MetabolismConfigError, REACTION_QUANTUM_RAW};
pub use engine::{
    IntentSummary, LIGHT_ACCUMULATOR_FULL_RAW, MetabolicEffect, MetabolicTickReport,
    ReactionEffect, ReactionOutcome, accumulate_light, apply_intent, apply_intent_compact,
    execute_reaction_quantum, step_metabolism,
};
pub use env::{EnvironmentExchange, TestEnvironment};
pub use error::{MetabolicError, StorageKind};
pub use ledger::{
    AuditReport, ChannelAudit, EnergyAudit, EnergyLedger, MatterLedger, PotentialLedger,
    raw_to_q_floor,
};
pub use resource::{
    CHANNEL_BIOMASS, CHANNEL_DETRITUS, CHANNEL_FUEL, CHANNEL_MEMBRANE, CHANNEL_NUTRIENTS,
    CHANNEL_TOXIN, ResourceKind,
};
pub use vitagene_cell::units::{
    E_RAW, Q_RAW, U_RAW, potential_raw, q_to_raw, raw_to_u_floor, u_to_raw,
};

#[cfg(test)]
#[path = "../tests/unit/tests.rs"]
mod tests;
