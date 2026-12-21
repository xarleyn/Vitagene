use std::collections::BTreeMap;

use vitagene_core::Tick;

use super::validate::{usize_to_u64, validate_sequence};
use super::{JournalSegment, JournalSummary, ReplayLogMetadata, ReplayLogSnapshot, SegmentLimits};
use crate::compat::ReplayCompatibility;
use crate::error::ReplayError;
use crate::input::{ExternalInputKind, InputRecord, Phase};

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
    compatibility: Option<ReplayCompatibility>,
    genesis_binding_v1: Option<[u8; 32]>,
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
            compatibility: None,
            genesis_binding_v1: None,
        }
    }

    /// Creates an empty log with default 2 MiB target / 4 MiB max limits.
    pub fn with_default_limits() -> Self {
        Self::new(SegmentLimits::default())
    }

    /// Restores journal segments and cursor, validating their invariants.
    /// A bare snapshot cannot supply JSONL header metadata. The scheduler
    /// recomputes the genesis binding when restoring a complete world.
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
            compatibility: None,
            genesis_binding_v1: None,
        })
    }

    /// Optional identity of the initial configuration and founder roster.
    /// Like compatibility metadata, this travels in JSONL, not binary segments.
    pub fn genesis_binding_v1(&self) -> Option<[u8; 32]> {
        self.genesis_binding_v1
    }

    /// Hex representation used by the JSONL header and run manifests.
    pub fn genesis_binding_v1_hex(&self) -> Option<String> {
        self.genesis_binding_v1()
            .map(|digest| crate::hash_report::hash_hex(&digest))
    }

    /// Set by the scheduler at genesis and when restoring the genome store.
    pub fn set_genesis_binding_v1(&mut self, value: Option<[u8; 32]>) {
        self.genesis_binding_v1 = value;
    }

    /// Optional compatibility metadata carried by canonical JSONL headers.
    pub fn compatibility(&self) -> Option<&ReplayCompatibility> {
        self.compatibility.as_ref()
    }

    /// Attaches or clears compatibility metadata (not part of sealed segments).
    pub fn set_compatibility(&mut self, compatibility: Option<ReplayCompatibility>) {
        self.compatibility = compatibility;
    }

    /// Builder-style variant of [`ReplayLog::set_compatibility`].
    pub fn with_compatibility(mut self, compatibility: Option<ReplayCompatibility>) -> Self {
        self.compatibility = compatibility;
        self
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

    /// Alias for [`ReplayLog::peek_next`]: the next unconsumed record.
    pub fn next_record(&self) -> Option<&InputRecord> {
        self.peek_next()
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

    /// Captures the binary journal (sealed segments, active records, cursor).
    /// Compatibility and genesis identity belong to the external header.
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
