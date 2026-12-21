//! Append-only replay journal with sealed immutable segments, cursors,
//! canonical exports and snapshot restoration.

use std::collections::BTreeMap;
use std::fmt;

use vitagene_core::Tick;

use crate::error::ReplayError;
use crate::input::{ExternalInputKind, InputRecord, Phase};

/// Recommended lower bound for a segment target capacity (1 MiB).
pub const RECOMMENDED_SEGMENT_TARGET_MIN_BYTES: usize = 1024 * 1024;
/// Recommended upper bound for a segment target capacity (4 MiB).
pub const RECOMMENDED_SEGMENT_TARGET_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Default segment seal threshold (2 MiB raw uncompressed estimate).
pub const DEFAULT_SEGMENT_TARGET_BYTES: usize = 2 * 1024 * 1024;
/// Default hard cap for a segment (4 MiB raw uncompressed estimate).
pub const DEFAULT_SEGMENT_MAX_BYTES: usize = 4 * 1024 * 1024;

/// Segment capacity configuration: seal when `target_bytes` is reached, and
/// never allow a segment to exceed `max_bytes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentLimits {
    target_bytes: usize,
    max_bytes: usize,
}

impl Default for SegmentLimits {
    fn default() -> Self {
        Self {
            target_bytes: DEFAULT_SEGMENT_TARGET_BYTES,
            max_bytes: DEFAULT_SEGMENT_MAX_BYTES,
        }
    }
}

impl SegmentLimits {
    /// Creates validated limits (`target_bytes > 0`, `max_bytes >= target_bytes`).
    pub fn new(target_bytes: usize, max_bytes: usize) -> Result<Self, ReplayError> {
        if target_bytes == 0 || max_bytes == 0 || target_bytes > max_bytes {
            return Err(ReplayError::InvalidSegmentLimits {
                target_bytes,
                max_bytes,
            });
        }
        Ok(Self {
            target_bytes,
            max_bytes,
        })
    }

    /// Seal threshold in raw bytes.
    pub const fn target_bytes(self) -> usize {
        self.target_bytes
    }

    /// Hard cap in raw bytes.
    pub const fn max_bytes(self) -> usize {
        self.max_bytes
    }
}

/// Sealed immutable journal segment.
///
/// A segment can only be constructed from validated records or exported by a
/// [`ReplayLog`]; there is no mutation API after sealing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalSegment {
    index: u64,
    records: Vec<InputRecord>,
    raw_bytes: usize,
}

impl JournalSegment {
    /// Builds a sealed segment from records, validating strict sequence
    /// monotonicity and non-decreasing ticks.
    pub fn from_records(index: u64, records: Vec<InputRecord>) -> Result<Self, ReplayError> {
        if records.is_empty() {
            return Err(ReplayError::EmptySegment);
        }
        let raw_bytes = validate_segment_records(&records)?;
        Ok(Self {
            index,
            records,
            raw_bytes,
        })
    }

    /// Stable segment index (consecutive starting at zero in a canonical log).
    pub const fn index(&self) -> u64 {
        self.index
    }

    /// Immutable records in append order.
    pub fn records(&self) -> &[InputRecord] {
        &self.records
    }

    /// Number of records in the segment.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Returns `true` if the segment has no records (always false for sealed
    /// segments created through the public API).
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Raw uncompressed footprint estimate in bytes.
    pub const fn raw_bytes(&self) -> usize {
        self.raw_bytes
    }

    /// First sequence number, if any.
    pub fn first_seq(&self) -> Option<u64> {
        self.records.first().map(|record| record.seq)
    }

    /// Last sequence number, if any.
    pub fn last_seq(&self) -> Option<u64> {
        self.records.last().map(|record| record.seq)
    }

    /// First tick, if any.
    pub fn first_tick(&self) -> Option<Tick> {
        self.records.first().map(|record| record.tick)
    }

    /// Last tick, if any.
    pub fn last_tick(&self) -> Option<Tick> {
        self.records.last().map(|record| record.tick)
    }

    /// Exports a cloned record vector for persistence.
    pub fn export_records(&self) -> Vec<InputRecord> {
        self.records.clone()
    }

    fn validate(&self) -> Result<(), ReplayError> {
        if self.records.is_empty() {
            return Err(ReplayError::EmptySegment);
        }
        let computed = validate_segment_records(&self.records)?;
        if computed != self.raw_bytes {
            return Err(ReplayError::InvalidSnapshot {
                reason: "segment raw byte count does not match its records",
            });
        }
        Ok(())
    }
}

/// Snapshot of an entire replay log (sealed segments, active records, cursor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayLogSnapshot {
    /// Segment capacity limits.
    pub limits: SegmentLimits,
    /// Sealed immutable segments in index order.
    pub sealed_segments: Vec<JournalSegment>,
    /// Records still in the active (unsealed) segment.
    pub active_records: Vec<InputRecord>,
    /// Replay cursor: number of records already consumed.
    pub cursor: u64,
}

/// Snapshot-friendly log metadata (counts, cursor, last seq/tick).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayLogMetadata {
    /// Segment capacity limits.
    pub limits: SegmentLimits,
    /// Number of sealed segments.
    pub sealed_segment_count: u64,
    /// Number of active records.
    pub active_record_count: u64,
    /// Total records across sealed and active parts.
    pub total_records: u64,
    /// Total raw bytes in sealed segments.
    pub sealed_bytes: u64,
    /// Raw bytes in the active segment.
    pub active_bytes: u64,
    /// Replay cursor: number of records consumed.
    pub cursor: u64,
    /// Index that will be assigned to the next sealed segment.
    pub next_segment_index: u64,
    /// Last appended sequence number.
    pub last_seq: Option<u64>,
    /// Last appended tick.
    pub last_tick: Option<Tick>,
}

/// Deterministic summary of a journal, including per-kind and per-phase counts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JournalSummary {
    /// Number of sealed segments.
    pub sealed_segments: u64,
    /// Number of active (unsealed) records.
    pub active_records: u64,
    /// Total records across sealed and active parts.
    pub total_records: u64,
    /// Raw bytes in sealed segments.
    pub sealed_bytes: u64,
    /// Raw bytes in the active segment.
    pub active_bytes: u64,
    /// First sequence number, if any.
    pub first_seq: Option<u64>,
    /// Last sequence number, if any.
    pub last_seq: Option<u64>,
    /// First tick, if any.
    pub first_tick: Option<Tick>,
    /// Last tick, if any.
    pub last_tick: Option<Tick>,
    /// Replay cursor position.
    pub cursor: u64,
    /// Record counts by input kind (BTreeMap: deterministic order).
    pub counts_by_kind: BTreeMap<ExternalInputKind, u64>,
    /// Record counts by phase (BTreeMap: deterministic order).
    pub counts_by_phase: BTreeMap<Phase, u64>,
}

impl fmt::Display for JournalSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "segments={} active_records={} total_records={} sealed_bytes={} active_bytes={} cursor={} first_seq={:?} last_seq={:?} first_tick={:?} last_tick={:?} kinds=[",
            self.sealed_segments,
            self.active_records,
            self.total_records,
            self.sealed_bytes,
            self.active_bytes,
            self.cursor,
            self.first_seq,
            self.last_seq,
            self.first_tick,
            self.last_tick,
        )?;
        for (index, (kind, count)) in self.counts_by_kind.iter().enumerate() {
            if index > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{kind}={count}")?;
        }
        write!(f, "] phases=[")?;
        for (index, (phase, count)) in self.counts_by_phase.iter().enumerate() {
            if index > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{phase}={count}")?;
        }
        write!(f, "]")
    }
}

mod log;
mod validate;

pub use log::ReplayLog;
use validate::validate_segment_records;

#[cfg(test)]
#[path = "../tests/unit/journal.rs"]
mod tests;
