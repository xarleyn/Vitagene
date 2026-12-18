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

/// Append-only replay journal with an active segment and sealed segments.
///
/// Records must have strictly increasing sequence numbers and non-decreasing
/// ticks. The active segment seals automatically when it reaches the target
/// size (or before an append that would exceed the target); a single record
/// larger than the hard cap is rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayLog {
    limits: SegmentLimits,
    sealed: Vec<JournalSegment>,
    active: Vec<InputRecord>,
    active_bytes: usize,
    next_segment_index: u64,
    last_seq: Option<u64>,
    last_tick: Option<Tick>,
    cursor: u64,
}

impl Default for ReplayLog {
    fn default() -> Self {
        Self::with_default_limits()
    }
}

impl ReplayLog {
    /// Creates an empty log with validated segment limits.
    pub fn new(limits: SegmentLimits) -> Self {
        Self {
            limits,
            sealed: Vec::new(),
            active: Vec::new(),
            active_bytes: 0,
            next_segment_index: 0,
            last_seq: None,
            last_tick: None,
            cursor: 0,
        }
    }

    /// Creates an empty log with default 2 MiB target / 4 MiB max limits.
    pub fn with_default_limits() -> Self {
        Self::new(SegmentLimits::default())
    }

    /// Restores a complete log from a snapshot, validating every invariant.
    pub fn restore(snapshot: &ReplayLogSnapshot) -> Result<Self, ReplayError> {
        let limits = snapshot.limits;
        let mut log = Self::from_sealed_segments(limits, snapshot.sealed_segments.clone())?;
        let mut last_seq = log.last_seq;
        let mut last_tick = log.last_tick;
        let mut active_bytes = 0usize;
        for record in &snapshot.active_records {
            let (next_seq, next_tick) = validate_sequence(last_seq, last_tick, record)?;
            last_seq = next_seq;
            last_tick = next_tick;
            let size = record.raw_size();
            if size > limits.max_bytes {
                return Err(ReplayError::RecordTooLarge {
                    size,
                    max: limits.max_bytes,
                });
            }
            active_bytes = active_bytes.saturating_add(size);
        }
        if !snapshot.active_records.is_empty() && active_bytes >= limits.target_bytes {
            return Err(ReplayError::InvalidSnapshot {
                reason: "active segment reached the seal threshold",
            });
        }
        log.active = snapshot.active_records.clone();
        log.active_bytes = active_bytes;
        log.last_seq = last_seq;
        log.last_tick = last_tick;
        let total = log.total_records();
        if snapshot.cursor > total {
            return Err(ReplayError::InvalidCursor {
                position: snapshot.cursor,
                total,
            });
        }
        log.cursor = snapshot.cursor;
        Ok(log)
    }

    /// Builds a log from already-sealed segments, validating indices,
    /// capacities, internal ordering and monotonicity across segment borders.
    pub fn from_sealed_segments(
        limits: SegmentLimits,
        segments: Vec<JournalSegment>,
    ) -> Result<Self, ReplayError> {
        let mut last_seq: Option<u64> = None;
        let mut last_tick: Option<Tick> = None;
        let mut expected_index: u64 = 0;
        for segment in &segments {
            segment.validate()?;
            if segment.index != expected_index {
                return Err(ReplayError::InvalidSegmentOrder {
                    expected: expected_index,
                    actual: segment.index,
                });
            }
            if segment.raw_bytes > limits.max_bytes {
                return Err(ReplayError::SegmentTooLarge {
                    index: segment.index,
                    size: segment.raw_bytes,
                    max: limits.max_bytes,
                });
            }
            for record in &segment.records {
                let (next_seq, next_tick) = validate_sequence(last_seq, last_tick, record)?;
                last_seq = next_seq;
                last_tick = next_tick;
            }
            expected_index = expected_index.saturating_add(1);
        }
        Ok(Self {
            limits,
            sealed: segments,
            active: Vec::new(),
            active_bytes: 0,
            next_segment_index: expected_index,
            last_seq,
            last_tick,
            cursor: 0,
        })
    }

    /// Configured segment limits.
    pub const fn limits(&self) -> SegmentLimits {
        self.limits
    }

    /// Sealed immutable segments in index order.
    pub fn sealed_segments(&self) -> &[JournalSegment] {
        &self.sealed
    }

    /// Number of sealed segments.
    pub fn sealed_segment_count(&self) -> usize {
        self.sealed.len()
    }

    /// Records currently in the active segment.
    pub fn active_records(&self) -> &[InputRecord] {
        &self.active
    }

    /// Raw bytes currently used by the active segment.
    pub const fn active_bytes(&self) -> usize {
        self.active_bytes
    }

    /// Total number of records across sealed and active segments.
    pub fn total_records(&self) -> u64 {
        let mut total: u64 = 0;
        for segment in &self.sealed {
            total = total.saturating_add(usize_to_u64(segment.records.len()));
        }
        total.saturating_add(usize_to_u64(self.active.len()))
    }

    /// Last appended sequence number.
    pub const fn last_seq(&self) -> Option<u64> {
        self.last_seq
    }

    /// Last appended tick.
    pub const fn last_tick(&self) -> Option<Tick> {
        self.last_tick
    }

    /// Suggested next sequence number (`0` for an empty log).
    pub fn next_seq(&self) -> u64 {
        self.last_seq.map_or(0, |seq| seq.saturating_add(1))
    }

    /// Appends a record to the active log, validating order and segment caps.
    pub fn append(&mut self, record: InputRecord) -> Result<(), ReplayError> {
        let (next_seq, next_tick) = validate_sequence(self.last_seq, self.last_tick, &record)?;
        let size = record.raw_size();
        let max = self.limits.max_bytes;
        if size > max {
            return Err(ReplayError::RecordTooLarge { size, max });
        }
        let target = self.limits.target_bytes;
        if !self.active.is_empty() && self.active_bytes.saturating_add(size) > target {
            self.seal_active_internal()?;
        }
        self.active.push(record);
        self.active_bytes = self.active_bytes.saturating_add(size);
        self.last_seq = next_seq;
        self.last_tick = next_tick;
        if self.active_bytes >= target {
            self.seal_active_internal()?;
        }
        Ok(())
    }

    /// Explicitly seals the active segment, returning its assigned index.
    ///
    /// Returns [`ReplayError::NoActiveSegment`] if there are no active records
    /// (e.g. sealing twice without appending in between).
    pub fn seal_active_segment(&mut self) -> Result<u64, ReplayError> {
        self.seal_active_internal()
    }

    fn seal_active_internal(&mut self) -> Result<u64, ReplayError> {
        if self.active.is_empty() {
            return Err(ReplayError::NoActiveSegment);
        }
        let index = self.next_segment_index;
        let records = std::mem::take(&mut self.active);
        let raw_bytes = self.active_bytes;
        self.active_bytes = 0;
        self.next_segment_index = index.saturating_add(1);
        self.sealed.push(JournalSegment {
            index,
            records,
            raw_bytes,
        });
        Ok(index)
    }

    /// Current cursor: number of records already consumed.
    pub const fn cursor(&self) -> u64 {
        self.cursor
    }

    /// Moves the cursor to an absolute consumed-record position.
    pub fn set_cursor(&mut self, position: u64) -> Result<(), ReplayError> {
        let total = self.total_records();
        if position > total {
            return Err(ReplayError::InvalidCursor { position, total });
        }
        self.cursor = position;
        Ok(())
    }

    /// Alias for [`ReplayLog::set_cursor`] used when restoring from a snapshot.
    pub fn restore_cursor(&mut self, position: u64) -> Result<(), ReplayError> {
        self.set_cursor(position)
    }

    /// Returns `true` when the cursor has consumed all current records.
    pub fn is_at_end(&self) -> bool {
        self.cursor >= self.total_records()
    }

    /// Number of records remaining after the cursor.
    pub fn remaining(&self) -> u64 {
        self.total_records().saturating_sub(self.cursor)
    }

    /// Returns the record at an absolute zero-based log position.
    pub fn record_at(&self, position: u64) -> Option<&InputRecord> {
        let mut offset = position;
        for segment in &self.sealed {
            let len = usize_to_u64(segment.records.len());
            if offset < len {
                return segment.records.get(usize::try_from(offset).ok()?);
            }
            offset -= len;
        }
        self.active.get(usize::try_from(offset).ok()?)
    }

    /// Peeks the next record at the current cursor.
    pub fn peek_next(&self) -> Option<&InputRecord> {
        self.record_at(self.cursor)
    }

    /// Advances the cursor by one record if not at the end; returns whether it moved.
    pub fn advance_cursor(&mut self) -> bool {
        if self.cursor < self.total_records() {
            self.cursor += 1;
            true
        } else {
            false
        }
    }

    /// Clones and returns the next record, advancing the cursor; `None` at the end.
    pub fn consume_next(&mut self) -> Option<InputRecord> {
        let record = self.peek_next()?.clone();
        self.cursor += 1;
        Some(record)
    }

    /// Iterates all records (sealed then active) in append order.
    pub fn records(&self) -> impl Iterator<Item = &InputRecord> {
        self.sealed
            .iter()
            .flat_map(|segment| segment.records.iter())
            .chain(self.active.iter())
    }

    /// Exports sealed segments in canonical index order.
    pub fn export_sealed_segments(&self) -> Vec<JournalSegment> {
        self.sealed.clone()
    }

    /// Exports sealed record lists in canonical segment order.
    pub fn export_sealed_records(&self) -> Vec<Vec<InputRecord>> {
        self.sealed
            .iter()
            .map(|segment| segment.records.clone())
            .collect()
    }

    /// Exports every record (sealed and active) in append order.
    pub fn export_all_records(&self) -> Vec<InputRecord> {
        self.records().cloned().collect()
    }

    /// Captures a complete snapshot (sealed segments, active records, cursor).
    pub fn snapshot(&self) -> ReplayLogSnapshot {
        ReplayLogSnapshot {
            limits: self.limits,
            sealed_segments: self.sealed.clone(),
            active_records: self.active.clone(),
            cursor: self.cursor,
        }
    }

    /// Snapshot-friendly metadata summary.
    pub fn metadata(&self) -> ReplayLogMetadata {
        let sealed_bytes = self.sealed.iter().fold(0u64, |sum, segment| {
            sum.saturating_add(usize_to_u64(segment.raw_bytes))
        });
        ReplayLogMetadata {
            limits: self.limits,
            sealed_segment_count: usize_to_u64(self.sealed.len()),
            active_record_count: usize_to_u64(self.active.len()),
            total_records: self.total_records(),
            sealed_bytes,
            active_bytes: usize_to_u64(self.active_bytes),
            cursor: self.cursor,
            next_segment_index: self.next_segment_index,
            last_seq: self.last_seq,
            last_tick: self.last_tick,
        }
    }

    /// Deterministic summary including per-kind and per-phase counts.
    pub fn summary(&self) -> JournalSummary {
        let sealed_bytes = self.sealed.iter().fold(0u64, |sum, segment| {
            sum.saturating_add(usize_to_u64(segment.raw_bytes))
        });
        let mut counts_by_kind: BTreeMap<ExternalInputKind, u64> = BTreeMap::new();
        let mut counts_by_phase: BTreeMap<Phase, u64> = BTreeMap::new();
        let mut first_seq = None;
        let mut first_tick = None;
        let mut last_seq = None;
        let mut last_tick = None;
        let mut total_records: u64 = 0;
        for record in self.records() {
            if first_seq.is_none() {
                first_seq = Some(record.seq);
                first_tick = Some(record.tick);
            }
            last_seq = Some(record.seq);
            last_tick = Some(record.tick);
            total_records = total_records.saturating_add(1);
            *counts_by_kind.entry(record.kind).or_insert(0) += 1;
            *counts_by_phase.entry(record.phase).or_insert(0) += 1;
        }
        JournalSummary {
            sealed_segments: usize_to_u64(self.sealed.len()),
            active_records: usize_to_u64(self.active.len()),
            total_records,
            sealed_bytes,
            active_bytes: usize_to_u64(self.active_bytes),
            first_seq,
            last_seq,
            first_tick,
            last_tick,
            cursor: self.cursor,
            counts_by_kind,
            counts_by_phase,
        }
    }

    /// Deterministic single-line debug summary.
    pub fn debug_summary(&self) -> String {
        self.summary().to_string()
    }
}

fn validate_sequence(
    last_seq: Option<u64>,
    last_tick: Option<Tick>,
    record: &InputRecord,
) -> Result<(Option<u64>, Option<Tick>), ReplayError> {
    if let Some(previous) = last_seq
        && record.seq <= previous
    {
        return Err(ReplayError::NonMonotonicSeq {
            previous,
            next: record.seq,
        });
    }
    if let Some(previous) = last_tick
        && record.tick < previous
    {
        return Err(ReplayError::TickRegressed {
            previous,
            next: record.tick,
        });
    }
    Ok((Some(record.seq), Some(record.tick)))
}

fn validate_segment_records(records: &[InputRecord]) -> Result<usize, ReplayError> {
    let mut last_seq = None;
    let mut last_tick = None;
    let mut raw_bytes = 0usize;
    for record in records {
        let (next_seq, next_tick) = validate_sequence(last_seq, last_tick, record)?;
        last_seq = next_seq;
        last_tick = next_tick;
        raw_bytes = raw_bytes.saturating_add(record.raw_size());
    }
    Ok(raw_bytes)
}

fn usize_to_u64(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::RECORD_HEADER_BYTES;

    fn record(seq: u64, tick: u64, kind: ExternalInputKind, payload_len: usize) -> InputRecord {
        InputRecord::new(
            seq,
            Tick(tick),
            Phase::INTAKE,
            kind,
            vec![seq as u8; payload_len],
        )
    }

    #[test]
    fn append_order_cursor_and_handle_queries() {
        let mut log = ReplayLog::with_default_limits();
        assert_eq!(log.limits(), SegmentLimits::default());
        assert_eq!(log.total_records(), 0);
        assert!(log.is_at_end());
        assert_eq!(log.peek_next(), None);
        assert_eq!(log.consume_next(), None);
        assert!(!log.advance_cursor());

        log.append(record(0, 0, ExternalInputKind::Command, 2))
            .unwrap();
        log.append(record(1, 5, ExternalInputKind::EnvironmentEdit, 0))
            .unwrap();
        // Same tick is allowed; seq remains strictly increasing.
        log.append(record(2, 5, ExternalInputKind::GenomeInject, 4))
            .unwrap();
        assert_eq!(log.total_records(), 3);
        assert_eq!(log.last_seq(), Some(2));
        assert_eq!(log.last_tick(), Some(Tick(5)));
        assert_eq!(log.next_seq(), 3);
        assert_eq!(log.sealed_segment_count(), 0);
        assert_eq!(log.active_records().len(), 3);

        let seqs: Vec<u64> = log.records().map(|r| r.seq).collect();
        assert_eq!(seqs, vec![0, 1, 2]);
        assert_eq!(log.record_at(1).map(|r| r.seq), Some(1));
        assert_eq!(log.record_at(3), None);

        assert_eq!(log.cursor(), 0);
        assert_eq!(log.remaining(), 3);
        assert_eq!(log.peek_next().map(|r| r.seq), Some(0));
        let first = log.consume_next().expect("first record");
        assert_eq!(first.seq, 0);
        assert_eq!(log.cursor(), 1);
        assert!(log.advance_cursor());
        assert_eq!(log.cursor(), 2);
        assert_eq!(log.peek_next().map(|r| r.seq), Some(2));
        assert!(log.advance_cursor());
        assert_eq!(log.cursor(), 3);
        assert!(log.is_at_end());
        assert!(!log.advance_cursor());
        assert_eq!(log.consume_next(), None);

        log.set_cursor(1).unwrap();
        assert_eq!(log.peek_next().map(|r| r.seq), Some(1));
        log.restore_cursor(0).unwrap();
        assert_eq!(log.peek_next().map(|r| r.seq), Some(0));
        assert_eq!(
            log.set_cursor(4),
            Err(ReplayError::InvalidCursor {
                position: 4,
                total: 3
            })
        );
        assert_eq!(log.cursor(), 0);
    }

    #[test]
    fn rejects_non_monotonic_sequences_and_regressed_ticks() {
        let mut log = ReplayLog::with_default_limits();
        log.append(record(5, 10, ExternalInputKind::Command, 1))
            .unwrap();
        assert_eq!(
            log.append(record(5, 11, ExternalInputKind::Command, 1)),
            Err(ReplayError::NonMonotonicSeq {
                previous: 5,
                next: 5
            })
        );
        assert_eq!(
            log.append(record(4, 11, ExternalInputKind::Command, 1)),
            Err(ReplayError::NonMonotonicSeq {
                previous: 5,
                next: 4
            })
        );
        assert_eq!(
            log.append(record(6, 9, ExternalInputKind::Command, 1)),
            Err(ReplayError::TickRegressed {
                previous: Tick(10),
                next: Tick(9)
            })
        );
        // Rejected records leave the log untouched.
        assert_eq!(log.total_records(), 1);
        assert_eq!(log.last_seq(), Some(5));
        assert_eq!(log.last_tick(), Some(Tick(10)));
        log.append(record(6, 10, ExternalInputKind::Command, 1))
            .unwrap();
        assert_eq!(log.total_records(), 2);

        // Segment construction validates monotonicity and non-empty records.
        assert_eq!(
            JournalSegment::from_records(0, Vec::new()),
            Err(ReplayError::EmptySegment)
        );
        assert_eq!(
            JournalSegment::from_records(
                0,
                vec![
                    record(1, 1, ExternalInputKind::Command, 0),
                    record(1, 2, ExternalInputKind::Command, 0),
                ],
            ),
            Err(ReplayError::NonMonotonicSeq {
                previous: 1,
                next: 1
            })
        );
        assert_eq!(
            JournalSegment::from_records(
                0,
                vec![
                    record(1, 5, ExternalInputKind::Command, 0),
                    record(2, 4, ExternalInputKind::Command, 0),
                ],
            ),
            Err(ReplayError::TickRegressed {
                previous: Tick(5),
                next: Tick(4)
            })
        );
    }

    #[test]
    fn sealing_threshold_caps_and_export_import() {
        // Header is 32 bytes; payload 10 => 42 bytes per record.
        let record_size = RECORD_HEADER_BYTES + 10;
        let limits = SegmentLimits::new(64, 128).unwrap();
        assert_eq!(limits.target_bytes(), 64);
        assert_eq!(limits.max_bytes(), 128);
        assert!(SegmentLimits::new(0, 10).is_err());
        assert!(SegmentLimits::new(10, 0).is_err());
        assert!(SegmentLimits::new(20, 10).is_err());
        assert_eq!(RECOMMENDED_SEGMENT_TARGET_MIN_BYTES, 1024 * 1024);
        assert_eq!(RECOMMENDED_SEGMENT_TARGET_MAX_BYTES, 4 * 1024 * 1024);

        let mut log = ReplayLog::new(limits);
        log.append(record(0, 0, ExternalInputKind::Command, 10))
            .unwrap();
        assert_eq!(log.sealed_segment_count(), 0);
        assert_eq!(log.active_bytes(), record_size);
        // Second record would make 84 > target 64: seal first, then start new.
        log.append(record(1, 1, ExternalInputKind::Command, 10))
            .unwrap();
        assert_eq!(log.sealed_segment_count(), 1);
        assert_eq!(log.active_records().len(), 1);
        assert_eq!(log.sealed_segments()[0].index(), 0);
        assert_eq!(log.sealed_segments()[0].raw_bytes(), record_size);
        assert_eq!(log.sealed_segments()[0].len(), 1);
        assert_eq!(log.sealed_segments()[0].first_seq(), Some(0));
        assert_eq!(log.sealed_segments()[0].last_seq(), Some(0));
        assert_eq!(log.sealed_segments()[0].first_tick(), Some(Tick(0)));
        assert_eq!(log.sealed_segments()[0].last_tick(), Some(Tick(0)));
        assert!(!log.sealed_segments()[0].is_empty());

        // Third record seals the second active record.
        log.append(record(2, 2, ExternalInputKind::Command, 10))
            .unwrap();
        assert_eq!(log.sealed_segment_count(), 2);

        // Explicit seal assigns index 2; sealing twice is rejected.
        assert_eq!(log.seal_active_segment(), Ok(2));
        assert_eq!(log.sealed_segment_count(), 3);
        assert_eq!(log.active_records().len(), 0);
        assert_eq!(log.seal_active_segment(), Err(ReplayError::NoActiveSegment));

        // A small active record followed by a larger (<= max) record seals
        // before exceeding target and then immediately seals the oversized
        // segment because it is >= target.
        log.append(record(3, 3, ExternalInputKind::Command, 0))
            .unwrap();
        assert_eq!(log.active_bytes(), RECORD_HEADER_BYTES);
        log.append(record(4, 4, ExternalInputKind::Command, 40))
            .unwrap();
        assert_eq!(log.sealed_segment_count(), 5);
        assert_eq!(log.active_records().len(), 0);
        for segment in log.sealed_segments() {
            assert!(segment.raw_bytes() <= 128);
        }
        assert_eq!(log.sealed_segments()[3].raw_bytes(), RECORD_HEADER_BYTES);
        assert_eq!(log.sealed_segments()[4].raw_bytes(), 72);
        assert_eq!(log.total_records(), 5);

        // Record larger than hard cap is rejected.
        assert_eq!(
            log.append(record(5, 5, ExternalInputKind::Command, 100)),
            Err(ReplayError::RecordTooLarge {
                size: 132,
                max: 128
            })
        );
        assert_eq!(log.total_records(), 5);

        // Export/import sealed segments roundtrip.
        let exported = log.export_sealed_segments();
        assert_eq!(exported, log.sealed_segments());
        let exported_records = log.export_sealed_records();
        assert_eq!(exported_records.len(), 5);
        let imported = ReplayLog::from_sealed_segments(limits, exported.clone()).unwrap();
        assert_eq!(imported.sealed_segments(), exported.as_slice());
        assert_eq!(imported.active_records().len(), 0);
        assert_eq!(imported.total_records(), 5);
        assert_eq!(imported.last_seq(), Some(4));
        assert_eq!(imported.next_seq(), 5);
        assert_eq!(imported.export_all_records(), log.export_all_records());

        // Import rejects segments that exceed the configured cap or bad order.
        let small_limits = SegmentLimits::new(16, 16).unwrap();
        assert_eq!(
            ReplayLog::from_sealed_segments(small_limits, exported.clone()),
            Err(ReplayError::SegmentTooLarge {
                index: 0,
                size: 42,
                max: 16
            })
        );
        let mut bad_order = exported.clone();
        bad_order.swap(0, 1);
        assert_eq!(
            ReplayLog::from_sealed_segments(limits, bad_order),
            Err(ReplayError::InvalidSegmentOrder {
                expected: 0,
                actual: 1
            })
        );
        let mut duplicate_index = exported;
        duplicate_index[1] =
            JournalSegment::from_records(0, duplicate_index[1].records().to_vec()).unwrap();
        assert_eq!(
            ReplayLog::from_sealed_segments(limits, duplicate_index),
            Err(ReplayError::InvalidSegmentOrder {
                expected: 1,
                actual: 0
            })
        );
    }

    #[test]
    fn snapshot_restore_preserves_cursor_metadata_and_continuation() {
        let limits = SegmentLimits::new(70, 140).unwrap();
        let mut log = ReplayLog::new(limits);
        log.append(InputRecord::new(
            10,
            Tick(0),
            Phase::INTAKE,
            ExternalInputKind::Command,
            vec![1; 10],
        ))
        .unwrap();
        log.append(InputRecord::new(
            11,
            Tick(2),
            Phase::PRE_TICK,
            ExternalInputKind::EnvironmentEdit,
            vec![2; 10],
        ))
        .unwrap();
        log.append(InputRecord::new(
            12,
            Tick(2),
            Phase::TICK,
            ExternalInputKind::Other(3),
            vec![3; 4],
        ))
        .unwrap();
        log.set_cursor(1).unwrap();
        assert!(log.sealed_segment_count() >= 1);

        let metadata_before = log.metadata();
        let snapshot = log.snapshot();
        assert_eq!(snapshot.cursor, 1);
        assert_eq!(snapshot.limits, limits);

        let mut restored = ReplayLog::restore(&snapshot).expect("snapshot valid");
        assert_eq!(restored, log);
        assert_eq!(restored.metadata(), metadata_before);
        assert_eq!(restored.cursor(), 1);
        assert_eq!(restored.peek_next().map(|r| r.seq), Some(11));
        assert_eq!(restored.total_records(), 3);
        assert_eq!(restored.sealed_segments(), log.sealed_segments());
        assert_eq!(restored.active_records(), log.active_records());

        // Appending after restore continues seq/tick and segment indices.
        restored
            .append(InputRecord::new(
                13,
                Tick(3),
                Phase::COMMIT_BARRIER,
                ExternalInputKind::GenomeInject,
                vec![],
            ))
            .unwrap();
        assert_eq!(restored.last_seq(), Some(13));
        assert_eq!(restored.last_tick(), Some(Tick(3)));
        assert_eq!(restored.cursor(), 1);
        let imported =
            ReplayLog::from_sealed_segments(restored.limits(), restored.export_sealed_segments())
                .unwrap();
        let expected_last_sealed = restored
            .sealed_segments()
            .last()
            .map(|segment| segment.last_seq())
            .unwrap_or(None);
        assert_eq!(imported.last_seq(), expected_last_sealed);

        // Invalid snapshots are rejected.
        let mut bad_cursor = snapshot.clone();
        bad_cursor.cursor = 99;
        assert_eq!(
            ReplayLog::restore(&bad_cursor),
            Err(ReplayError::InvalidCursor {
                position: 99,
                total: 3
            })
        );

        let mut bad_active_seq = snapshot.clone();
        bad_active_seq.sealed_segments = log.export_sealed_segments();
        bad_active_seq.active_records = vec![InputRecord::new(
            10,
            Tick(3),
            Phase::INTAKE,
            ExternalInputKind::Command,
            vec![],
        )];
        assert!(matches!(
            ReplayLog::restore(&bad_active_seq),
            Err(ReplayError::NonMonotonicSeq { .. })
        ));

        // Active records that should already have been sealed are invalid.
        let mut unsealed_at_threshold = snapshot.clone();
        unsealed_at_threshold.sealed_segments = Vec::new();
        unsealed_at_threshold.active_records = vec![InputRecord::new(
            1,
            Tick(0),
            Phase::INTAKE,
            ExternalInputKind::Command,
            vec![0; 40],
        )];
        assert_eq!(
            ReplayLog::restore(&unsealed_at_threshold),
            Err(ReplayError::InvalidSnapshot {
                reason: "active segment reached the seal threshold"
            })
        );

        // Sealed segment larger than snapshot limits is rejected.
        let mut too_large_limits = snapshot.clone();
        too_large_limits.limits = SegmentLimits::new(8, 8).unwrap();
        assert!(matches!(
            ReplayLog::restore(&too_large_limits),
            Err(ReplayError::SegmentTooLarge { .. })
        ));
    }

    #[test]
    fn summary_is_deterministic_and_counts_kinds_and_phases() {
        let limits = SegmentLimits::new(70, 140).unwrap();
        let mut log = ReplayLog::new(limits);
        let records = [
            InputRecord::new(
                0,
                Tick(0),
                Phase::INTAKE,
                ExternalInputKind::Command,
                vec![1; 10],
            ),
            InputRecord::new(
                1,
                Tick(1),
                Phase::PRE_TICK,
                ExternalInputKind::EnvironmentEdit,
                vec![2; 10],
            ),
            InputRecord::new(
                2,
                Tick(1),
                Phase::PRE_TICK,
                ExternalInputKind::Command,
                vec![3; 2],
            ),
            InputRecord::new(
                3,
                Tick(4),
                Phase::COMMIT_BARRIER,
                ExternalInputKind::Other(7),
                vec![],
            ),
        ];
        for record in &records {
            log.append(record.clone()).unwrap();
        }
        log.set_cursor(2).unwrap();

        let summary = log.summary();
        assert_eq!(summary.total_records, 4);
        assert_eq!(summary.first_seq, Some(0));
        assert_eq!(summary.last_seq, Some(3));
        assert_eq!(summary.first_tick, Some(Tick(0)));
        assert_eq!(summary.last_tick, Some(Tick(4)));
        assert_eq!(summary.cursor, 2);
        assert_eq!(
            summary.counts_by_kind.get(&ExternalInputKind::Command),
            Some(&2)
        );
        assert_eq!(
            summary
                .counts_by_kind
                .get(&ExternalInputKind::EnvironmentEdit),
            Some(&1)
        );
        assert_eq!(
            summary.counts_by_kind.get(&ExternalInputKind::Other(7)),
            Some(&1)
        );
        assert_eq!(summary.counts_by_phase.get(&Phase::PRE_TICK), Some(&2));
        assert_eq!(summary.counts_by_phase.get(&Phase::INTAKE), Some(&1));
        assert_eq!(
            summary.counts_by_phase.get(&Phase::COMMIT_BARRIER),
            Some(&1)
        );

        let text = log.debug_summary();
        assert_eq!(text, summary.to_string());
        assert_eq!(text, log.summary().to_string());
        // Deterministic BTreeMap ordering inside the display string.
        assert!(text.contains("kinds=[command=2, environment_edit=1, other(7)=1]"));
        assert!(text.contains("phases=[phase(0)=1, phase(1)=2, phase(3)=1]"));

        // Empty log summary is deterministic too.
        let empty = ReplayLog::with_default_limits();
        let empty_summary = empty.summary();
        assert_eq!(empty_summary.total_records, 0);
        assert_eq!(empty_summary.first_seq, None);
        assert_eq!(empty_summary.counts_by_kind.len(), 0);
        assert_eq!(empty.debug_summary(), empty_summary.to_string());
    }
}
