//! ADR-0050. Lossless pages for histories that no longer fit the v2 layout.
//! The host measures borrowed component lists before capturing any snapshot.

use super::*;

pub(super) const COMPACT_HISTORY_VERSION: u16 = 4;
const BITMAP: u32 = 1 << 31;
const COUNT: u64 = size_of::<u32>() as u64;
const ID: u64 = size_of::<u64>() as u64;
const BITMAP_HEADER: u64 = ID + COUNT;
const SECTION_HEADER: u64 = size_of::<u16>() as u64 + ID + 2 * COUNT;
const COMPONENT_HEADER: u64 = 2 * ID + 2 * COUNT;
const HISTORY: &str = "organism_predecessors";

/// Per-component count, independent of the number of living organisms.
pub const MAX_COMPONENT_PREDECESSORS: usize = 8 * 1024 * 1024;
/// Bound the decoded u64 arrays across all components to 2 GiB.
pub const MAX_TOTAL_PREDECESSORS: u64 = 256 * 1024 * 1024;

#[cfg(test)]
#[path = "../../tests/unit/organism_history.rs"]
mod tests;

fn invalid(message: &str) -> ProtocolError {
    ProtocolError::InvalidPayload(format!("organism history: {message}"))
}

fn check_count(count: usize, total: &mut u64) -> Result<(), ProtocolError> {
    if count > MAX_COMPONENT_PREDECESSORS {
        return Err(ProtocolError::LengthLimitExceeded {
            field: HISTORY,
            actual: count as u64,
            limit: MAX_COMPONENT_PREDECESSORS as u64,
        });
    }
    *total = total.saturating_add(count as u64);
    if *total > MAX_TOTAL_PREDECESSORS {
        return Err(ProtocolError::LengthLimitExceeded {
            field: "total organism predecessors",
            actual: *total,
            limit: MAX_TOTAL_PREDECESSORS,
        });
    }
    Ok(())
}

// Lists are sorted and unique. Do not allocate based on the largest ID.
// The bound on count implies that any winning bitmap fits in a u32.
fn bitmap_bytes<T>(ids: &[T], raw: impl Fn(&T) -> u64) -> Option<usize> {
    let span = raw(ids.last()?).checked_sub(raw(ids.first()?))?;
    let bytes = 1 + span / u64::from(u8::BITS);
    (BITMAP_HEADER + bytes < ids.len() as u64 * ID).then_some(bytes as usize)
}

/// Physical sizes and logical charge for one canonical EvolutionState.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EvolutionLayout {
    pub payload_bytes: u64,
    pub largest_object_bytes: u64,
    pub predecessors: u64,
    pub(super) compact: bool,
}

impl EvolutionLayout {
    /// Takes sorted, unique lists. Only inspect their lengths and endpoints.
    pub fn measure<'a, T: 'a>(
        cells: usize,
        edges: usize,
        lists: impl Iterator<Item = &'a [T]>,
        raw: impl Fn(&T) -> u64,
    ) -> Result<Self, ProtocolError> {
        let mut fixed = SECTION_HEADER
            .saturating_add(ID.saturating_mul(cells as u64))
            .saturating_add((2 * ID).saturating_mul(edges as u64));
        let mut compact_bytes = 0;
        let mut predecessors = 0;
        let mut extended = false;
        for ids in lists {
            check_count(ids.len(), &mut predecessors)?;
            fixed = fixed.saturating_add(COMPONENT_HEADER);
            extended |= ids.len() > V2_MAX_ORGANISM_COMPONENTS;
            compact_bytes += bitmap_bytes(ids, &raw)
                .map_or(ID * ids.len() as u64, |len| BITMAP_HEADER + len as u64);
        }
        let legacy = fixed.saturating_add(ID * predecessors);
        let compact = extended || legacy > MAX_PAGED_SECTION_BYTES;
        let payload_bytes = if compact {
            fixed.saturating_add(compact_bytes)
        } else {
            legacy
        };
        let largest_object_bytes = pages::largest_stored_object(payload_bytes, compact)?;
        Ok(Self {
            payload_bytes,
            largest_object_bytes,
            predecessors,
            compact,
        })
    }
}

pub(super) fn check_range(ids: &[u64], owner: u64, next: u64) -> Result<(), ProtocolError> {
    if owner == 0
        || ids.first() == Some(&0)
        || ids.last().is_some_and(|id| *id >= next)
        || ids.binary_search(&owner).is_ok()
    {
        return Err(invalid("invalid predecessor id"));
    }
    Ok(())
}

pub(super) fn write(enc: &mut Encoder, ids: &[u64]) -> Result<(), ProtocolError> {
    // Ordering and counts are checked by validate() and measure().
    if let Some(len) = bitmap_bytes(ids, |id| *id) {
        let first = ids[0];
        enc.write_u32(BITMAP | ids.len() as u32);
        enc.write_u64(first);
        enc.write_u32(len as u32);
        let mut bits = vec![0u8; len];
        for id in ids {
            let offset = (*id - first) as usize;
            bits[offset / 8] |= 1 << (offset % 8);
        }
        enc.write_raw(&bits);
    } else {
        enc.write_count_u32(ids.len(), MAX_COMPONENT_PREDECESSORS, HISTORY)?;
        for id in ids {
            enc.write_u64(*id);
        }
    }
    Ok(())
}

pub(super) fn read(
    dec: &mut Decoder<'_>,
    owner: u64,
    next: u64,
    total: &mut u64,
) -> Result<Vec<u64>, ProtocolError> {
    let tag = dec.read_u32()?;
    let count = (tag & !BITMAP) as usize;
    check_count(count, total)?;
    if tag & BITMAP == 0 {
        dec.ensure_remaining(count * size_of::<u64>())?;
        let mut ids = Vec::with_capacity(count);
        for _ in 0..count {
            ids.push(dec.read_u64()?);
        }
        ensure_strictly_sorted_by(&ids, |id| *id, HISTORY)?;
        check_range(&ids, owner, next)?;
        if bitmap_bytes(&ids, |id| *id).is_some() {
            return Err(invalid("noncanonical list"));
        }
        return Ok(ids);
    }

    let first = dec.read_u64()?;
    let len = dec.read_u32()? as usize;
    if len == 0 || BITMAP_HEADER + len as u64 >= ID * count as u64 {
        return Err(invalid("noncanonical bitmap size"));
    }
    let bits = dec.read_bytes(len)?;
    let last = bits[len - 1];
    if first == 0 || bits[0] & 1 == 0 || last == 0 {
        return Err(invalid("noncanonical bitmap endpoints"));
    }
    let top = len as u64 * 8 - 1 - u64::from(last.leading_zeros());
    if first.checked_add(top).is_none_or(|id| id >= next) {
        return Err(invalid("predecessor outside allocator range"));
    }
    if let Some(offset) = owner.checked_sub(first).filter(|off| *off <= top)
        && bits[offset as usize / 8] & (1 << (offset % 8)) != 0
    {
        return Err(invalid("component is its own predecessor"));
    }
    if bits.iter().map(|b| b.count_ones() as usize).sum::<usize>() != count {
        return Err(invalid("bitmap cardinality"));
    }
    let mut ids = Vec::with_capacity(count);
    for (i, &byte) in bits.iter().enumerate() {
        let mut flags = byte;
        while flags != 0 {
            ids.push(first + i as u64 * 8 + u64::from(flags.trailing_zeros()));
            flags &= flags - 1;
        }
    }
    Ok(ids)
}
