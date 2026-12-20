//! Deterministic morphogenesis for Vitagene: `ATTACH`/`DETACH` resolution,
//! bond costs/upkeep, minimal division placement, and stable connected
//! components (`OrganismId` history, snapshot/restore).
//!
//! The crate is headless (`#![forbid(unsafe_code)]`), uses fixed-point
//! arithmetic only, and keeps all iteration order deterministic via
//! `BTreeMap`/`BTreeSet` and sorted `Vec`s. Transport/signal queues are
//! deferred to later stages; division accepts a deterministic preferred
//! direction from cell polarity (`CellPolarity`).

#![forbid(unsafe_code)]

mod attach;
mod components;
mod config;
mod division;

pub use attach::{
    AttachBatchReport, AttachRejectReason, AttachRejection, AttachRequest, CellBalance,
    MorphogenesisError, UpkeepReport, bond_upkeep_due, break_bond, charge_bond_upkeep, detach_bond,
    detach_pair, resolve_attach_requests,
};
pub use components::{
    ComponentEvent, ComponentFragment, ComponentTracker, ComponentTrackerSnapshot,
    OrganismComponent,
};
pub use config::{
    DEFAULT_ATTACH_INTENT_WINDOW_TICKS, DEFAULT_ATTACH_MAX_DISTANCE_FACTOR,
    DEFAULT_DIVISION_SPAWN_GAP, MORPHOGENESIS_CONFIG_VERSION, MorphogenesisConfig,
    MorphogenesisConfigError,
};
pub use division::{
    CellPolarity, DIVISION_DIRECTION_COUNT, DIVISION_DIRECTIONS, DivisionPlacement, DivisionSearch,
    HEADING_FULL_TURN_RAW, default_replication_direction, direction_from_vector,
    division_direction, heading_direction_index, heading_for_direction_index, plan_division_spawn,
    spawn_daughter_body,
};
