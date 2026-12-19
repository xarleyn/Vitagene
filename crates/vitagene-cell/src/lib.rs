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
pub mod error;
pub mod lifecycle;
pub mod store;
pub mod units;

pub use cell::Cell;
pub use config::{BOND_SLOTS, CellConfig};
pub use error::CellError;
pub use lifecycle::{
    DeathCause, DeathOutcome, LifecycleState, MaintenanceOutcome, RepairOutcome,
    ReplicationAdvance, ReplicationCancellation, ReplicationStart,
};
pub use store::{
    CellStore, CellStoreSnapshot, DIVISION_SHARE_HALF_Q16, DIVISION_SHARE_ONE_Q16, DivisionOutcome,
    DivisionSplitPolicy,
};

#[cfg(test)]
#[path = "../tests/unit/tests.rs"]
mod tests;
