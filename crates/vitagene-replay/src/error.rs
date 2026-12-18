//! Replay error types.

use vitagene_core::Tick;

/// Errors returned by journal, segment, snapshot and cadence operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReplayError {
    /// Sequence numbers must be strictly increasing.
    #[error("sequence number {next} is not greater than previous sequence number {previous}")]
    NonMonotonicSeq {
        /// Previous sequence number.
        previous: u64,
        /// Rejected sequence number.
        next: u64,
    },
    /// Ticks must be non-decreasing.
    #[error("tick {next} regressed below previous tick {previous}")]
    TickRegressed {
        /// Previous tick.
        previous: Tick,
        /// Rejected tick.
        next: Tick,
    },
    /// A single record exceeds the segment max capacity.
    #[error("record of {size} raw bytes exceeds segment max capacity {max}")]
    RecordTooLarge {
        /// Record raw size in bytes.
        size: usize,
        /// Segment max capacity in bytes.
        max: usize,
    },
    /// Segment limits are invalid (zero or target greater than max).
    #[error("invalid segment limits: target {target_bytes}, max {max_bytes}")]
    InvalidSegmentLimits {
        /// Requested target bytes.
        target_bytes: usize,
        /// Requested max bytes.
        max_bytes: usize,
    },
    /// Sealing was requested with no active records.
    #[error("no active segment to seal")]
    NoActiveSegment,
    /// A sealed segment must contain at least one record.
    #[error("sealed segment must contain at least one record")]
    EmptySegment,
    /// A sealed segment exceeds the configured max capacity.
    #[error("sealed segment {index} is {size} bytes, exceeding max capacity {max}")]
    SegmentTooLarge {
        /// Segment index.
        index: u64,
        /// Segment raw size.
        size: usize,
        /// Maximum allowed size.
        max: usize,
    },
    /// Sealed segment indices must be consecutive starting at zero.
    #[error("sealed segment index {actual} does not match expected index {expected}")]
    InvalidSegmentOrder {
        /// Expected index.
        expected: u64,
        /// Actual index.
        actual: u64,
    },
    /// Cursor position exceeds the total number of records.
    #[error("cursor position {position} exceeds total record count {total}")]
    InvalidCursor {
        /// Requested cursor position.
        position: u64,
        /// Total available records.
        total: u64,
    },
    /// Hash-check cadence interval must be non-zero.
    #[error("hash check interval must be greater than zero")]
    InvalidHashInterval,
    /// A restored snapshot failed validation.
    #[error("replay snapshot is invalid: {reason}")]
    InvalidSnapshot {
        /// Static description of the violated invariant.
        reason: &'static str,
    },
}
