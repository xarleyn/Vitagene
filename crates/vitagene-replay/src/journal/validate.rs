use vitagene_core::Tick;

use crate::error::ReplayError;
use crate::input::InputRecord;

pub(super) fn validate_sequence(
    last_seq: Option<u64>,
    last_tick: Option<Tick>,
    record: &InputRecord,
) -> Result<(Option<u64>, Option<Tick>), ReplayError> {
    if let Some(previous) = last_seq {
        if record.seq <= previous {
            return Err(ReplayError::NonMonotonicSeq {
                previous,
                next: record.seq,
            });
        }
        let expected = previous.saturating_add(1);
        if record.seq != expected {
            return Err(ReplayError::SequenceGap {
                expected,
                actual: record.seq,
            });
        }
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

pub(super) fn validate_segment_records(records: &[InputRecord]) -> Result<usize, ReplayError> {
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

pub(super) fn usize_to_u64(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}
