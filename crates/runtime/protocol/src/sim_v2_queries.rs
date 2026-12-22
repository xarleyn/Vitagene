//! Simulation Gateway protocol v2 query/DTO extension round.
//!
//! This module is an **additive, versioned extension** layered next to the
//! untouched v1 protocol ([`crate::sim`]) and the v2 intervention extension
//! ([`crate::sim_v2`]). It defines:
//! - a separate framed message envelope [`SimV2QueryMessage`] with permanent
//!   kinds `0x0203` (request) and `0x0204` (reply);
//! - a permanent query registry [`SimV2QueryId`] in `0x4001..=0x4FFF` and a
//!   permanent result registry [`SimV2QueryResultType`] in `0x5001..=0x5FFF`;
//! - read-only derived views: cell VM state, field tiles/metadata, organism
//!   components, lineage DAG/events, analytics time series, milestone
//!   detector state, branch/world metadata, [`TraceEntryV2`] and the additive
//!   visual phenotype views [`VisualPhenotypeV1`]/[`PhenotypeTableV1`];
//! - explicit limits, strict canonical validation and typed errors.
//!
//! No v1 wire layout, registry ID or fixture is changed. No `sim_v2`
//! intervention ID is changed. None of these DTOs are persisted, listed in
//! `ObjectKind`, or included in `ManifestV1`/`state_hash`; they are derived
//! observation views. Host execution of these queries is deferred to the next
//! wave (see `docs/protocol/sim-protocol-v2-queries.md`).
//!
//! Wire layout of [`SimV2QueryRequest`] (strict positional, little-endian):
//! ```text
//! protocol_major: u16 = 2
//! protocol_minor: u16 = 1
//! request_id: u128
//! session_id: u128
//! world_id: 16 bytes
//! branch_id: 16 bytes
//! world_epoch: u64
//! revision: u64
//! query_id: u16                 // SimV2QueryId (0x4001..=0x4FFF)
//! payload                       // typed by query_id
//! ```
//! The envelope `world_epoch`/`branch_id` must match the [`SnapshotRefV1`]
//! carried by every query payload.

use std::collections::BTreeMap;
use std::fmt;

use crate::canonical::{Decoder, Encoder, validate_strictly_sorted_by};
use crate::dto::{FIELD_TILE_HEIGHT, FIELD_TILE_VALUES, FIELD_TILE_WIDTH};
use crate::error::ProtocolError;
use crate::ids::{BranchId, CheckpointId, Digest, WorldId};
use crate::sim::{
    GenomeRefV1, PageRequestV1, SIM_DEFAULT_PAGE_LIMIT, SIM_MAX_BRANCH_NAME_BYTES,
    SIM_MAX_CURSOR_BYTES, SIM_MAX_DETAIL_BYTES, SIM_MAX_TRACE_MEMORY_DELTAS,
    SIM_MAX_TRACE_REGISTER_DELTAS, SIM_MAX_TRACE_RING_CAPACITY, SimErrorCode, SimStatus,
    SnapshotRefV1, SubscriptionId, TraceMemoryDeltaV1, TraceRegisterDeltaV1, read_branch_id,
    read_checkpoint_id, read_option_bytes, read_option_string, read_option_u64, read_world_id,
    write_option_bytes, write_option_string, write_option_u64,
};
use crate::sim_v2::{SimV2ErrorCode, SimV2ErrorV1, SimV2ExtensionCode};

// ---------------------------------------------------------------------------
// Shared validation and wire helpers
// ---------------------------------------------------------------------------

fn validate_bounded_text(
    value: &str,
    max_len: usize,
    field: &'static str,
) -> Result<(), ProtocolError> {
    if value.is_empty() {
        return Err(ProtocolError::InvalidPayload(format!(
            "{field} must not be empty"
        )));
    }
    if value.len() > max_len {
        return Err(ProtocolError::LengthLimitExceeded {
            field,
            actual: value.len() as u64,
            limit: max_len as u64,
        });
    }
    if value.chars().any(char::is_control) {
        return Err(ProtocolError::InvalidPayload(format!(
            "{field} must not contain control characters"
        )));
    }
    Ok(())
}

fn read_bounded_text(
    dec: &mut Decoder<'_>,
    max_len: usize,
    field: &'static str,
) -> Result<String, ProtocolError> {
    let value = dec.read_string_u32(max_len, field)?;
    validate_bounded_text(&value, max_len, field)?;
    Ok(value)
}

fn validate_optional_non_empty_bytes(
    value: &Option<Vec<u8>>,
    max_len: usize,
    field: &'static str,
) -> Result<(), ProtocolError> {
    if let Some(bytes) = value {
        if bytes.is_empty() {
            return Err(ProtocolError::InvalidPayload(format!(
                "{field} must not be empty"
            )));
        }
        if bytes.len() > max_len {
            return Err(ProtocolError::LengthLimitExceeded {
                field,
                actual: bytes.len() as u64,
                limit: max_len as u64,
            });
        }
    }
    Ok(())
}

fn check_message_size(len: usize, field: &'static str) -> Result<(), ProtocolError> {
    if len > SIM_V2_QUERY_MAX_MESSAGE_BYTES {
        return Err(ProtocolError::LengthLimitExceeded {
            field,
            actual: len as u64,
            limit: SIM_V2_QUERY_MAX_MESSAGE_BYTES as u64,
        });
    }
    Ok(())
}

fn read_option_u16(dec: &mut Decoder<'_>) -> Result<Option<u16>, ProtocolError> {
    if dec.read_option_tag()? {
        Ok(Some(dec.read_u16()?))
    } else {
        Ok(None)
    }
}

fn write_option_u32(enc: &mut Encoder, value: Option<u32>) {
    match value {
        Some(v) => {
            enc.write_option_tag(true);
            enc.write_u32(v);
        }
        None => enc.write_option_tag(false),
    }
}

fn read_option_u32(dec: &mut Decoder<'_>) -> Result<Option<u32>, ProtocolError> {
    if dec.read_option_tag()? {
        Ok(Some(dec.read_u32()?))
    } else {
        Ok(None)
    }
}

fn write_option_i32(enc: &mut Encoder, value: Option<i32>) {
    match value {
        Some(v) => {
            enc.write_option_tag(true);
            enc.write_i32(v);
        }
        None => enc.write_option_tag(false),
    }
}

fn read_option_i32(dec: &mut Decoder<'_>) -> Result<Option<i32>, ProtocolError> {
    if dec.read_option_tag()? {
        Ok(Some(dec.read_i32()?))
    } else {
        Ok(None)
    }
}

fn write_optional_checkpoint(enc: &mut Encoder, value: Option<CheckpointId>) {
    match value {
        Some(id) => {
            enc.write_option_tag(true);
            enc.write_digest(id.as_digest());
        }
        None => enc.write_option_tag(false),
    }
}

fn read_optional_checkpoint(dec: &mut Decoder<'_>) -> Result<Option<CheckpointId>, ProtocolError> {
    if dec.read_option_tag()? {
        Ok(Some(read_checkpoint_id(dec)?))
    } else {
        Ok(None)
    }
}

fn write_page_request(enc: &mut Encoder, page: &PageRequestV1) -> Result<(), ProtocolError> {
    page.validate()?;
    enc.write_u32(page.limit);
    write_option_bytes(
        enc,
        page.cursor.as_deref(),
        SIM_MAX_CURSOR_BYTES,
        "page.cursor",
    )
}

fn read_page_request(dec: &mut Decoder<'_>) -> Result<PageRequestV1, ProtocolError> {
    let limit = dec.read_u32()?;
    let cursor = read_option_bytes(dec, SIM_MAX_CURSOR_BYTES, "page.cursor")?;
    let page = PageRequestV1 { limit, cursor };
    page.validate()?;
    Ok(page)
}

/// Default page size for query helpers.
pub const fn default_query_page() -> PageRequestV1 {
    PageRequestV1 {
        limit: SIM_DEFAULT_PAGE_LIMIT,
        cursor: None,
    }
}

fn write_option_cursor(enc: &mut Encoder, value: &Option<Vec<u8>>) -> Result<(), ProtocolError> {
    validate_optional_non_empty_bytes(value, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
    write_option_bytes(enc, value.as_deref(), SIM_MAX_CURSOR_BYTES, "next_cursor")
}

fn read_option_cursor(dec: &mut Decoder<'_>) -> Result<Option<Vec<u8>>, ProtocolError> {
    let value = read_option_bytes(dec, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
    validate_optional_non_empty_bytes(&value, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
    Ok(value)
}

fn encode_sim_v2_error(enc: &mut Encoder, error: &SimV2ErrorV1) -> Result<(), ProtocolError> {
    error.validate()?;
    match error.code {
        SimV2ErrorCode::Core(code) => {
            enc.write_u8(0);
            enc.write_u16(code.as_u16());
        }
        SimV2ErrorCode::Extension(code) => {
            enc.write_u8(1);
            enc.write_u16(code.as_u16());
        }
    }
    enc.write_bool(error.retryable);
    enc.write_str_u32(&error.detail, SIM_MAX_DETAIL_BYTES, "error.detail")
}

fn decode_sim_v2_error(dec: &mut Decoder<'_>) -> Result<SimV2ErrorV1, ProtocolError> {
    let space = dec.read_u8()?;
    let code = match space {
        0 => SimV2ErrorCode::Core(SimErrorCode::from_u16(dec.read_u16()?)?),
        1 => SimV2ErrorCode::Extension(SimV2ExtensionCode::from_u16(dec.read_u16()?)?),
        other => {
            return Err(ProtocolError::InvalidEnumValue {
                name: "SimV2ErrorCodeSpace",
                value: other as u64,
            });
        }
    };
    let retryable = dec.read_bool()?;
    let detail = dec.read_string_u32(SIM_MAX_DETAIL_BYTES, "error.detail")?;
    let value = SimV2ErrorV1 {
        code,
        retryable,
        detail,
    };
    value.validate()?;
    Ok(value)
}

fn validate_optional_text(
    value: &Option<String>,
    max_len: usize,
    field: &'static str,
) -> Result<(), ProtocolError> {
    if let Some(text) = value {
        validate_bounded_text(text, max_len, field)?;
    }
    Ok(())
}

fn write_optional_text(
    enc: &mut Encoder,
    value: &Option<String>,
    max_len: usize,
    field: &'static str,
) -> Result<(), ProtocolError> {
    validate_optional_text(value, max_len, field)?;
    write_option_string(enc, value.as_deref(), max_len, field)
}

fn read_optional_text(
    dec: &mut Decoder<'_>,
    max_len: usize,
    field: &'static str,
) -> Result<Option<String>, ProtocolError> {
    let value = read_option_string(dec, max_len, field)?;
    validate_optional_text(&value, max_len, field)?;
    Ok(value)
}

fn write_option_u16_enum<T: Copy + Into<u16>>(enc: &mut Encoder, value: Option<T>) {
    match value {
        Some(v) => {
            enc.write_option_tag(true);
            enc.write_u16(v.into());
        }
        None => enc.write_option_tag(false),
    }
}

fn check_fixed_slice_len<T>(
    items: &[T],
    expected: usize,
    field: &'static str,
) -> Result<(), ProtocolError> {
    if items.len() != expected {
        return Err(ProtocolError::InvalidPayload(format!(
            "{field} has {} entries, expected {expected}",
            items.len()
        )));
    }
    Ok(())
}

fn checked_ensure_remaining(
    dec: &Decoder<'_>,
    count: usize,
    min_elem_bytes: usize,
) -> Result<(), ProtocolError> {
    let needed = count
        .checked_mul(min_elem_bytes)
        .ok_or(ProtocolError::ArithmeticOverflow)?;
    dec.ensure_remaining(needed)
}

fn validate_detector_entries<T, K, F>(
    entries: &[T],
    key: F,
    what: &'static str,
) -> Result<(), ProtocolError>
where
    K: Ord,
    F: Fn(&T) -> K,
{
    if entries.len() > SIM_V2_QUERY_MAX_DETECTOR_ENTRIES {
        return Err(ProtocolError::LengthLimitExceeded {
            field: what,
            actual: entries.len() as u64,
            limit: SIM_V2_QUERY_MAX_DETECTOR_ENTRIES as u64,
        });
    }
    validate_strictly_sorted_by(entries, key, what)
}

fn encode_detector_entries<T, F>(
    enc: &mut Encoder,
    entries: &[T],
    what: &'static str,
    mut write: F,
) -> Result<(), ProtocolError>
where
    F: FnMut(&T, &mut Encoder) -> Result<(), ProtocolError>,
{
    enc.write_count_u32(entries.len(), SIM_V2_QUERY_MAX_DETECTOR_ENTRIES, what)?;
    for entry in entries {
        write(entry, enc)?;
    }
    Ok(())
}

fn decode_detector_entries<T, F>(
    dec: &mut Decoder<'_>,
    what: &'static str,
    mut read: F,
) -> Result<Vec<T>, ProtocolError>
where
    F: FnMut(&mut Decoder<'_>) -> Result<T, ProtocolError>,
{
    let count = dec.read_count_u32(SIM_V2_QUERY_MAX_DETECTOR_ENTRIES, what)?;
    checked_ensure_remaining(dec, count, 12)?;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        entries.push(read(dec)?);
    }
    Ok(entries)
}

mod analytics;
mod branches;
mod cell_vm;
mod detectors;
mod energy_ledger;
mod field;
mod leaderboard;
mod limits;
mod lineage;
mod lineage_explorer;
#[cfg(feature = "lineage-fixtures")]
mod lineage_fixture;
mod message;
mod milestones;
mod milestones_result;
mod organism;
mod phenotype;
mod query;
mod registry;
mod result;
mod trace;

pub use analytics::*;
pub use branches::*;
pub use cell_vm::*;
pub use detectors::*;
pub use energy_ledger::*;
pub use field::*;
pub use leaderboard::*;
pub use limits::*;
pub use lineage::*;
pub use lineage_explorer::*;
#[cfg(feature = "lineage-fixtures")]
pub use lineage_fixture::*;
pub use message::*;
pub use milestones::*;
pub use milestones_result::*;
pub use organism::*;
pub use phenotype::*;
pub use query::*;
pub use registry::*;
pub use result::*;
pub use trace::*;
