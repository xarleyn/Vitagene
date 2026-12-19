//! Vitagene cell subsystem: deterministic cell state, lifecycle, replication,
//! division, maintenance, damage/repair, and death resource return.
//!
//! All authoritative energy/matter values are raw Q16.16 integers:
//! `1u = 256 raw`, `1E = 65_536 raw`, `1q = 65_536 raw matter`. See
//! [`units`] for shared conventions. The crate is headless, deterministic,
//! forbids unsafe code, and stores no floating-point values.

#![forbid(unsafe_code)]

pub mod cell;
pub mod config;
pub mod envelope;
pub mod error;
pub mod lifecycle;
pub mod store;
pub mod units;

pub use cell::Cell;
pub use config::{BOND_SLOTS, CellConfig};
pub use envelope::{
    DEFAULT_ENVELOPE_BUILD_ENERGY_PER_FULL_RAW, DEFAULT_ENVELOPE_BUILD_RATE_Q16,
    DEFAULT_ENVELOPE_DECAY_RATE_Q16, DEFAULT_ENVELOPE_DIFFUSION_PENALTY_K_Q16,
    DEFAULT_ENVELOPE_FULL_MASS_Q_RAW, DEFAULT_ENVELOPE_MAINT_LINEAR_RAW,
    DEFAULT_ENVELOPE_MAINT_QUADRATIC_RAW, DEFAULT_ENVELOPE_PROTECT_K_Q16,
    DEFAULT_PHOTO_DAMAGE_PER_EXCESS_RAW, DEFAULT_PHOTO_SAFE_THRESHOLD_Q16,
    DEFAULT_PIGMENT_COOL_MAINT_RAW, DEFAULT_PIGMENT_COOL_PROTECT_K_Q16,
    DEFAULT_PIGMENT_DARK_MAINT_RAW, DEFAULT_PIGMENT_DARK_PROTECT_K_Q16,
    DEFAULT_PIGMENT_DARK_SHADE_Q16, DEFAULT_PIGMENT_WARM_ANTENNA_GAIN_Q16,
    DEFAULT_PIGMENT_WARM_MAINT_RAW, PHENOTYPE_MECHANICS_CONFIG_VERSION, PhenotypeMechanicsConfig,
    Q16_ONE_RAW, effective_thickness_q16, mul_q16_floor_i128,
};
pub use error::CellError;
pub use lifecycle::{
    DeathCause, DeathOutcome, EnvelopeRepairOutcome, LifecycleState, MaintenanceOutcome,
    RepairOutcome, ReplicationAdvance, ReplicationCancellation, ReplicationStart,
};
pub use store::{
    CellStore, CellStoreSnapshot, DIVISION_SHARE_HALF_Q16, DIVISION_SHARE_ONE_Q16, DivisionOutcome,
    DivisionSplitPolicy,
};

#[cfg(test)]
#[path = "../tests/unit/tests.rs"]
mod tests;
