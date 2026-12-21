//! Versioned v1 snapshot DTOs with canonical binary codecs.
//!
//! Every DTO payload starts with an explicit `schema_version: u16` (v1 = 1)
//! and is encoded using canonical little-endian primitives with explicit
//! limits. Authoritative simulation values use integer/fixed-point types
//! (Q16.16, Q32.32), never floats.
//!
//! Logical keys (used in manifest descriptors) are derived solely from the
//! section content:
//! - `WorldConfig`: `world_id` (16 bytes)
//! - `SchedulerState`, `RngState`, `PhysicsState`, `EvolutionState`: empty
//!   (singleton sections; kind distinguishes them)
//! - `CellPage`, `VmPage`, `BondPage`: `start_id` little-endian `u64` (8 bytes)
//! - `FieldTile`: `field_id u16 || layer u16 || chunk_x i32 || chunk_y i32`
//!   little-endian (12 bytes)
//! - `Genome`: `isa_version u32 || BLAKE3("VGEG1" || isa_version || bytes)`
//!   little-endian (36 bytes)
//! - `LineageSegment`, `JournalSegment`, `AnalyticsSegment`: `segment_id`
//!   little-endian `u64` (8 bytes)

use crate::canonical::{Decoder, Encoder, sort_by_canonical_key, validate_strictly_sorted_by};
use crate::error::ProtocolError;
use crate::ids::{Digest, WorldId};
use crate::registry::{ObjectKind, V1_SCHEMA_VERSION};

/// IDs per cell/VM/bond page (initial v1 page span).
pub const PAGE_ID_SPAN: u64 = 4096;
/// Field tile width in cells.
pub const FIELD_TILE_WIDTH: usize = 64;
/// Field tile height in cells.
pub const FIELD_TILE_HEIGHT: usize = 64;
/// Number of dense values in a field tile.
pub const FIELD_TILE_VALUES: usize = FIELD_TILE_WIDTH * FIELD_TILE_HEIGHT;
/// Maximum genome byte length per object.
pub const MAX_GENOME_BYTES: usize = 4 * 1024 * 1024;
/// Maximum VM memory/epigenome blob per cell.
pub const MAX_VM_BLOB_BYTES: usize = 64 * 1024;
/// Maximum scheduled-event payload.
pub const MAX_EVENT_PAYLOAD_BYTES: usize = 64 * 1024;
/// Maximum journal record payload.
pub const MAX_JOURNAL_RECORD_BYTES: usize = 64 * 1024;
/// Maximum analytics segment payload.
pub const MAX_ANALYTICS_SEGMENT_BYTES: usize = 4 * 1024 * 1024;
/// Maximum RNG streams in one `RngState` object.
pub const MAX_RNG_STREAMS: usize = 4096;
/// Maximum phase accumulators in scheduler state.
pub const MAX_ACCUMULATORS: usize = 1024;
/// Maximum scheduled events in scheduler state.
pub const MAX_SCHEDULED_EVENTS: usize = 65_536;
/// Maximum warm-start impulses in physics state.
pub const MAX_PHYSICS_IMPULSES: usize = 65_536;
/// Maximum milestone detectors in evolution state.
pub const MAX_MILESTONE_DETECTORS: usize = 1024;
/// Maximum records per sealed segment.
pub const MAX_SEGMENT_RECORDS: usize = 65_536;
/// Maximum scenario ID length.
pub const MAX_SCENARIO_ID_BYTES: usize = 256;
/// Maximum determinism profile length.
pub const MAX_DETERMINISM_PROFILE_BYTES: usize = 256;

const GENOME_KEY_DOMAIN: &[u8] = b"VGEG1";

fn check_schema_version(version: u16, kind: ObjectKind) -> Result<(), ProtocolError> {
    if version == 0 {
        return Err(ProtocolError::InvalidSchemaVersionZero { kind });
    }
    if version != V1_SCHEMA_VERSION {
        return Err(ProtocolError::UnsupportedSchemaVersion { kind, version });
    }
    Ok(())
}

fn validate_page_ids(start_id: u64, ids: &[u64]) -> Result<(), ProtocolError> {
    if !start_id.is_multiple_of(PAGE_ID_SPAN) {
        return Err(ProtocolError::InvalidPayload(format!(
            "page start_id {start_id} is not aligned to {PAGE_ID_SPAN}"
        )));
    }
    let end = start_id
        .checked_add(PAGE_ID_SPAN)
        .ok_or(ProtocolError::ArithmeticOverflow)?;
    let mut previous: Option<u64> = None;
    for &id in ids {
        if id < start_id || id >= end {
            return Err(ProtocolError::InvalidPayload(format!(
                "id {id} out of page range [{start_id}, {end})"
            )));
        }
        if let Some(prev) = previous {
            if id == prev {
                return Err(ProtocolError::DuplicateEntry("page ids"));
            }
            if id < prev {
                return Err(ProtocolError::NonCanonicalOrdering("page ids"));
            }
        }
        previous = Some(id);
    }
    Ok(())
}

fn check_column_lengths(
    count: usize,
    columns: &[(&'static str, usize)],
) -> Result<(), ProtocolError> {
    for (name, len) in columns {
        if *len != count {
            return Err(ProtocolError::InvalidPayload(format!(
                "column {name} has length {len}, expected {count}"
            )));
        }
    }
    Ok(())
}

fn write_u16_slice(enc: &mut Encoder, values: &[u16]) {
    for &v in values {
        enc.write_u16(v);
    }
}

fn write_u32_slice(enc: &mut Encoder, values: &[u32]) {
    for &v in values {
        enc.write_u32(v);
    }
}

fn write_i32_slice(enc: &mut Encoder, values: &[i32]) {
    for &v in values {
        enc.write_i32(v);
    }
}

fn write_u64_slice(enc: &mut Encoder, values: &[u64]) {
    for &v in values {
        enc.write_u64(v);
    }
}

fn read_u16_vec(dec: &mut Decoder<'_>, count: usize) -> Result<Vec<u16>, ProtocolError> {
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        out.push(dec.read_u16()?);
    }
    Ok(out)
}

fn read_u32_vec(dec: &mut Decoder<'_>, count: usize) -> Result<Vec<u32>, ProtocolError> {
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        out.push(dec.read_u32()?);
    }
    Ok(out)
}

fn read_i32_vec(dec: &mut Decoder<'_>, count: usize) -> Result<Vec<i32>, ProtocolError> {
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        out.push(dec.read_i32()?);
    }
    Ok(out)
}

fn read_u64_vec(dec: &mut Decoder<'_>, count: usize) -> Result<Vec<u64>, ProtocolError> {
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        out.push(dec.read_u64()?);
    }
    Ok(out)
}

mod pages;
mod segments;
mod world;

pub use pages::*;
pub use segments::*;
pub use world::*;

#[cfg(test)]
#[path = "../tests/unit/dto.rs"]
mod tests;
