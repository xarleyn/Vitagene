//! Reply envelope, gateway error DTO, typed results and query result payloads
//! for the Simulation Gateway protocol v1.
//!
//! Wire layout of a reply envelope (strict positional, little-endian):
//! ```text
//! request_id: u128
//! message_type: u16              // echo of the request CommandId/QueryId
//! world_epoch: u64
//! branch_id: 16 bytes
//! revision: u64
//! status: u16                    // SimStatus
//! accepted_at_tick: option<u64>
//! applied_at_tick: option<u64>
//! effective_from_tick: option<u64>
//! body_tag: u8                   // 0 = Empty, 1 = Result, 2 = Error
//! body
//! ```
//! `Rejected`/`Failed` replies must carry an `Error` body; all other statuses
//! must not. A `Result` body is decoded according to `message_type` and must
//! be compatible with it.

use crate::canonical::{Decoder, Encoder, validate_strictly_sorted_by};
use crate::dto::{GenomeV1, MAX_GENOME_BYTES};
use crate::error::ProtocolError;
use crate::ids::{BranchId, CheckpointId, Digest, WorldId};
use crate::manifest::{
    CheckpointReason, MAX_DETERMINISM_PROFILE_BYTES, MAX_ENGINE_BUILD_ID_BYTES,
    MAX_MANIFEST_REASONS, MAX_MANIFEST_SECTIONS, ManifestV1,
};
use crate::registry::V1_SCHEMA_VERSION;
use crate::sim::registry::{
    CommandId, FrameKindV1, JobStateV1, QueryId, SIM_DEFAULT_PAGE_LIMIT,
    SIM_DEFAULT_TRACE_RING_CAPACITY, SIM_EVENT_SCHEMA_VERSION_V1, SIM_FRAME_SCHEMA_VERSION_V1,
    SIM_MAX_CELL_BONDS, SIM_MAX_CURSOR_BYTES, SIM_MAX_DETAIL_BYTES,
    SIM_MAX_DISASSEMBLY_INSTRUCTIONS, SIM_MAX_FRAME_BYTES, SIM_MAX_FRAME_CELLS,
    SIM_MAX_FRAME_RATE_HZ, SIM_MAX_LABEL_BYTES, SIM_MAX_MNEMONIC_BYTES, SIM_MAX_OPERANDS_BYTES,
    SIM_MAX_PAGE_LIMIT, SIM_MAX_STEP_COUNT, SIM_MAX_TRACE_CELLS, SIM_MAX_TRACE_MEMORY_DELTAS,
    SIM_MAX_TRACE_REGISTER_DELTAS, SIM_MAX_TRACE_RING_CAPACITY, SIM_MESSAGE_SCHEMA_VERSION_V1,
    SIM_PROTOCOL_MAJOR_V1, SIM_PROTOCOL_MINOR_V1, SimErrorCode, SimState, SimStatus,
    StepStopReasonV1,
};
use crate::sim::request::{BreakpointId, GenomeRefV1, JobId, SnapshotRefV1, SubscriptionId};
use crate::sim::{
    is_known_message_type, read_branch_id, read_checkpoint_id, read_option_bytes,
    read_option_string, read_option_u64, read_world_id, validate_non_empty_str,
    validate_optional_cursor, validate_optional_non_empty_str, write_option_bytes,
    write_option_string, write_option_u64,
};

fn write_option_i64(enc: &mut Encoder, value: Option<i64>) {
    match value {
        Some(v) => {
            enc.write_option_tag(true);
            enc.write_i64(v);
        }
        None => enc.write_option_tag(false),
    }
}

fn read_option_i64(dec: &mut Decoder<'_>) -> Result<Option<i64>, ProtocolError> {
    if dec.read_option_tag()? {
        Ok(Some(dec.read_i64()?))
    } else {
        Ok(None)
    }
}

fn write_option_u16(enc: &mut Encoder, value: Option<u16>) {
    match value {
        Some(v) => {
            enc.write_option_tag(true);
            enc.write_u16(v);
        }
        None => enc.write_option_tag(false),
    }
}

fn read_option_u16(dec: &mut Decoder<'_>) -> Result<Option<u16>, ProtocolError> {
    if dec.read_option_tag()? {
        Ok(Some(dec.read_u16()?))
    } else {
        Ok(None)
    }
}

fn write_option_checkpoint(enc: &mut Encoder, value: Option<CheckpointId>) {
    match value {
        Some(id) => {
            enc.write_option_tag(true);
            enc.write_digest(id.as_digest());
        }
        None => enc.write_option_tag(false),
    }
}

fn read_option_checkpoint(dec: &mut Decoder<'_>) -> Result<Option<CheckpointId>, ProtocolError> {
    if dec.read_option_tag()? {
        Ok(Some(read_checkpoint_id(dec)?))
    } else {
        Ok(None)
    }
}

mod capabilities;
mod checkpoints;
mod control;
mod inspect;
mod result;
mod trace;

pub use capabilities::*;
pub use checkpoints::*;
pub use control::*;
pub use inspect::*;
pub use result::*;
pub use trace::*;
