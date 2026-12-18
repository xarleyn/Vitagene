//! Vitagene replay subsystem: journal of external nondeterministic inputs,
//! sealed immutable segments, cursors, compatibility metadata and periodic
//! state-hash checks.
//!
//! The crate depends only on `vitagene-core` ticks and keeps persistence
//! integration out of scope: it offers canonical export/import of segments and
//! snapshot-friendly in-memory structures for later protocol DTO wiring. No
//! I/O and no floating point are used.

#![forbid(unsafe_code)]

mod compat;
mod error;
mod input;
mod journal;

pub use compat::{
    CompatibilityField, CompatibilityMismatch, CompatibilityReport,
    DEFAULT_HASH_CHECK_INTERVAL_TICKS, DeterminismProfile, FirstDivergence, HashCheckCadence,
    ReplayCompatibility, ReplayMode, StateHashCheck, StateHashComparison, compare_state_hashes,
    find_first_divergence,
};
pub use error::ReplayError;
pub use input::{ExternalInputKind, InputRecord, Phase, RECORD_HEADER_BYTES};
pub use journal::{
    DEFAULT_SEGMENT_MAX_BYTES, DEFAULT_SEGMENT_TARGET_BYTES, JournalSegment, JournalSummary,
    RECOMMENDED_SEGMENT_TARGET_MAX_BYTES, RECOMMENDED_SEGMENT_TARGET_MIN_BYTES, ReplayLog,
    ReplayLogMetadata, ReplayLogSnapshot, SegmentLimits,
};
