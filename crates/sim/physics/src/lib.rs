//! Deterministic fixed-point physics for Vitagene: soft-disc contacts,
//! elastic intercellular bonds, rupture rules and serializable 60 Hz
//! integration remainders.
//!
//! The crate is headless (`#![forbid(unsafe_code)]`) and uses only integer /
//! Q16.16 arithmetic. Neighbor contacts are found via a uniform spatial grid
//! (no O(N^2) scanning); pairs are processed once in canonical
//! `(min CellId, max CellId)` order; bonded pairs do not also receive contact
//! forces. Transport and signal queues on bonds are deferred to signaling.

#![forbid(unsafe_code)]

mod body;
mod bond;
mod config;
mod contact_grid;
mod math;
#[cfg(feature = "virtual-cluster")]
pub mod regional;
mod step;

pub use body::{PhysicsBody, PhysicsRemainders};
pub use bond::{Bond, BondBreakCause, BondRuptureEvent, BondStore, BondStoreError, canonical_pair};
pub use config::{
    BOND_CREATION_ENERGY_PER_SIDE, BOND_UPKEEP_ENERGY_PER_SIDE, BOND_UPKEEP_INTERVAL_TICKS,
    DEFAULT_MAX_BONDS_PER_CELL, ENERGY_U_RAW, MAX_BOND_SLOTS, PHYSICS_CONFIG_VERSION,
    PHYSICS_SOLVER_VERSION, PHYSICS_SOLVER_VERSION_V2, PhysicsConfig, PhysicsConfigError,
    mass_for_components, radius_from_components, radius_from_mass, radius_from_structural_mass,
};
pub use math::deterministic_normal;
pub use step::{PhysicsError, PhysicsStepReport, step_physics, step_physics_with_flow};
