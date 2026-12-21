//! Deterministic cell errors.

use vitagene_core::CellId;

/// Errors returned by cell lifecycle, replication, division, death, and
/// maintenance operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CellError {
    /// The requested cell id is not present in the store.
    #[error("cell {0} not found")]
    CellNotFound(CellId),
    /// A cell with the same id already exists in the store.
    #[error("duplicate cell id {0}")]
    DuplicateCellId(CellId),
    /// The cell is dead (or was marked dead) and cannot act.
    #[error("cell {0} is dead")]
    CellDead(CellId),
    /// The `CellId` allocator cannot allocate another id.
    #[error("cell id space exhausted")]
    IdExhausted,
    /// A snapshot's next id does not exceed all stored ids.
    #[error("invalid next cell id {next}: must exceed max existing id {max}")]
    InvalidNextCellId { next: u64, max: u64 },
    /// The operation is not valid in the current lifecycle state.
    #[error("invalid lifecycle state: {0}")]
    InvalidLifecycle(&'static str),
    /// Genome length is outside the configured replication bounds.
    #[error("genome length {instructions} outside allowed range [{min}, {max}]")]
    InvalidGenomeLength {
        instructions: u32,
        min: u32,
        max: u32,
    },
    /// Not enough free energy for the operation.
    #[error("insufficient energy: required {required_raw} raw, available {available_raw} raw")]
    InsufficientEnergy {
        required_raw: i64,
        available_raw: i64,
    },
    /// Not enough free biomass for the operation.
    #[error("insufficient biomass: required {required_raw} raw, available {available_raw} raw")]
    InsufficientBiomass {
        required_raw: i64,
        available_raw: i64,
    },
    /// Not enough free membrane material for the operation.
    #[error("insufficient membrane: required {required_raw} raw, available {available_raw} raw")]
    InsufficientMembrane {
        required_raw: i64,
        available_raw: i64,
    },
    /// Reserved pools exceed the actual stored biomass/membrane.
    #[error("reserved biomass/membrane exceeds stored pool")]
    ReservationInvariant,
    /// The caller-provided placement predicate rejected the child position.
    #[error("no space available for division")]
    NoSpace,
    /// The cell cannot pay the division cost and leave each daughter viable.
    #[error(
        "insufficient energy for division: required {required_raw} raw, available {available_raw} raw"
    )]
    DivisionEnergyTooLow {
        required_raw: i64,
        available_raw: i64,
    },
    /// The ready-to-divide reservation expired.
    #[error("replication reservation expired")]
    ReservationExpired,
    /// Cancellation was requested while no replication was active.
    #[error("no active replication to cancel or advance")]
    NotReplicating,
    /// Division was requested while replication is not `ReadyToDivide`.
    #[error("cell is not ready to divide")]
    NotReadyToDivide,
    /// A raw amount argument was not positive.
    #[error("invalid amount {0}: must be positive")]
    InvalidAmount(i32),
    /// A raw energy cost argument was negative.
    #[error("invalid energy cost {0}: must be non-negative")]
    InvalidEnergyCost(i32),
    /// A division child-share value was outside Q16.16 `[0, 1]`.
    #[error("invalid division child share {0}: must be within Q16.16 [0, 1]")]
    InvalidDivisionShare(i32),
}
