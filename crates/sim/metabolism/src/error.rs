//! Typed metabolic errors.

use vitagene_core::CellId;

use crate::resource::ResourceKind;

/// Storage domain for capacity errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StorageKind {
    /// Cell free energy (`energy_raw`).
    Energy,
    /// Material pool at the reaction's output site (cell or environment).
    Resource(ResourceKind),
}

/// Typed errors from reaction execution and typed intent resolution.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MetabolicError {
    /// Reaction id does not exist in the catalog.
    #[error("unknown reaction id {0}")]
    UnknownReaction(u8),
    /// Reaction exists but is not cell-executable (e.g. environmental reaction 7).
    #[error("reaction {0} is not cell-executable")]
    UnsupportedReaction(u8),
    /// Action channel id does not map to a v1 resource channel (`0..=5`).
    #[error("unsupported resource channel {0}")]
    UnsupportedChannel(u8),
    /// Resource cannot be absorbed through the membrane in v1.
    #[error("resource {0} cannot be absorbed")]
    UnsupportedAbsorb(ResourceKind),
    /// Non-metabolic action intent passed to `apply_intent`.
    #[error("action intent {action} is not a metabolic intent")]
    UnsupportedIntent {
        /// Stable action variant name.
        action: &'static str,
    },
    /// Amount was non-positive.
    #[error("invalid amount {0}: must be positive")]
    InvalidAmount(i32),
    /// Reaction requests must specify at least one full quantum (`1q`).
    #[error("amount {amount_raw} raw is below one reaction quantum")]
    AmountBelowQuantum {
        /// Requested raw amount.
        amount_raw: i32,
    },
    /// No cell reaction converts `from` into `to`.
    #[error("no conversion from {from} to {to}")]
    UnknownConversion {
        /// Source resource.
        from: ResourceKind,
        /// Destination resource.
        to: ResourceKind,
    },
    /// No cell reaction produces `product`.
    #[error("no synthesis reaction produces {product}")]
    UnknownSynthesis {
        /// Requested product.
        product: ResourceKind,
    },
    /// More than one cell reaction matches the lookup.
    #[error("ambiguous reaction lookup (from={from:?}, to={to:?}, product={product:?})")]
    AmbiguousReaction {
        /// Conversion source, if any.
        from: Option<ResourceKind>,
        /// Conversion destination, if any.
        to: Option<ResourceKind>,
        /// Synthesis product, if any.
        product: Option<ResourceKind>,
    },
    /// A required reactant is missing (in cell and/or local environment).
    #[error(
        "missing reactant {resource}: required {required_raw} raw, available {available_raw} raw"
    )]
    MissingReactant {
        /// Missing resource.
        resource: ResourceKind,
        /// Required raw amount.
        required_raw: i64,
        /// Available raw amount (cell free + local).
        available_raw: i64,
    },
    /// Cell energy does not cover an energy-consuming reaction.
    #[error("missing energy: required {required_raw} raw, available {available_raw} raw")]
    MissingEnergy {
        /// Required raw energy.
        required_raw: i64,
        /// Available raw energy.
        available_raw: i64,
    },
    /// Light accumulator is below one full unit for a light-driven reaction.
    #[error("insufficient light accumulator: {accumulator_raw} raw, required {required_raw} raw")]
    InsufficientLight {
        /// Current accumulator in raw Q16.16.
        accumulator_raw: i32,
        /// Required accumulator (one full `1.0`).
        required_raw: i32,
    },
    /// Output storage capacity would overflow; inputs were not consumed.
    #[error("storage full for {storage:?}: stored {stored_raw} raw, capacity {capacity_raw} raw")]
    StorageFull {
        /// Storage domain that is full.
        storage: StorageKind,
        /// Configured capacity in raw units.
        capacity_raw: i64,
        /// Currently stored amount in raw units (or projected amount when
        /// checking a positive energy delta).
        stored_raw: i64,
    },
    /// Environment refused a withdrawal after preflight (inconsistent adapter).
    #[error("environment rejected withdrawal of {amount_raw} raw {resource}")]
    EnvironmentRejected {
        /// Resource requested.
        resource: ResourceKind,
        /// Amount requested.
        amount_raw: i64,
    },
    /// Cell is dead and cannot metabolize.
    #[error("cell {0} is dead")]
    CellDead(CellId),
}
