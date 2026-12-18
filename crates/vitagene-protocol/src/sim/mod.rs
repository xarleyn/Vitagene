//! Simulation Gateway wire protocol v1.
//!
//! # Boundary and layering
//! - [`SimRequestV1`] / [`SimReplyV1`] / [`SimEventBatchV1`] form the gateway
//!   control and observation stream.
//! - [`SimFrameV1`] is a **derived, non-authoritative** UI frame. It is not a
//!   persistence object, is not listed in `ObjectKind`, is never stored in a
//!   `WorldSnapshot` and never contributes to `state_hash`. Camera, LOD,
//!   culling, selection and picking belong to `vitagene-render`'s `ViewFrame`
//!   layer, not to this protocol.
//! - `WorldSnapshot`/`ManifestV1` DTOs and `ObjectKind 1..=14` are unchanged;
//!   the simulation gateway uses separate permanent registries starting at
//!   `CommandId = 0x0001`, `QueryId = 0x1001`, `EventType = 0x2001`.
//!
//! # Canonical wire framing
//! Top-level [`SimMessageV1`] framing (all integers little-endian):
//! ```text
//! message_kind: u16                 // SimMessageKindV1 (1..=4)
//! message_schema_version: u16       // SIM_MESSAGE_SCHEMA_VERSION_V1 = 1
//! body:                             // Request | Reply | EventBatch | Frame
//! ```
//! All codecs are strict positional: unknown message kinds/types, unsupported
//! protocol major/minor or schema versions and trailing bytes are typed
//! errors. There is no "skip unknown minor fields" behavior in v1.
//!
//! `epoch` and `revision` are ephemeral gateway/session values, not fields of
//! `SchedulerStateV1`/`ManifestV1` and not part of `state_hash`.

mod event;
mod frame;
mod registry;
mod reply;
mod request;

use crate::canonical::{Decoder, Encoder};
use crate::error::ProtocolError;
use crate::ids::{BranchId, CheckpointId, WorldId};

pub use event::{
    BreakpointHitEventV1, CellBornEventV1, CellDiedEventV1, CheckpointCompletedEventV1,
    CheckpointFailedEventV1, CheckpointStartedEventV1, FrameGapEventV1, SimEventBatchV1,
    SimEventIdentityV1, SimEventPayloadV1, SimEventV1, SimulationErrorEventV1, StateChangedEventV1,
    TraceDroppedEventV1,
};
pub use frame::{FrameBondV1, FrameCellV1, FrameSummaryV1, SimFrameV1};
pub use registry::*;
pub use reply::{
    BreakpointResultV1, CapabilitiesV1, CellDetailsV1, CellPageResultV1, CellSummaryV1,
    CheckpointListV1, CheckpointSummaryV1, ControlStateV1, DisassemblyInstructionV1,
    DisassemblyResultV1, ForkResultV1, FrameSubscriptionV1, GenomeResultV1, JobStatusV1,
    KeyframeResultV1, RestoreResultV1, SimErrorV1, SimReplyBodyV1, SimReplyResultV1, SimReplyV1,
    SpeedResultV1, StepResultV1, TraceEntryV1, TraceMemoryDeltaV1, TracePageV1,
    TraceRegisterDeltaV1, TraceSubscriptionV1, WorldSummaryV1,
};
pub use request::{
    BreakpointId, BreakpointSpecV1, CellBoundsV1, DisassembleGenomeQueryV1, ForkCommandV1,
    GenomeRefV1, GetCellQueryV1, GetCellsQueryV1, GetCheckpointQueryV1, GetCheckpointsQueryV1,
    GetGenomeQueryV1, GetJobQueryV1, GetTraceQueryV1, GetWorldSummaryQueryV1, JobId, PageRequestV1,
    RemoveBreakpointCommandV1, RequestKeyframeCommandV1, RestoreCommandV1, SaveCommandV1,
    SetBreakpointCommandV1, SetSpeedCommandV1, SimCommandV1, SimQueryV1, SimRequestMessageV1,
    SimRequestV1, SnapshotRefV1, StepCommandV1, SubscribeFramesCommandV1, SubscribeTraceCommandV1,
    SubscriptionId, TraceFilterV1, UnsubscribeTraceCommandV1,
};

// ---------------------------------------------------------------------------
// Shared read/write helpers (crate-private)
// ---------------------------------------------------------------------------

pub(crate) fn read_world_id(dec: &mut Decoder<'_>) -> Result<WorldId, ProtocolError> {
    let bytes = dec.read_bytes(16)?;
    let mut array = [0u8; 16];
    array.copy_from_slice(bytes);
    Ok(WorldId::from_bytes(array))
}

pub(crate) fn read_branch_id(dec: &mut Decoder<'_>) -> Result<BranchId, ProtocolError> {
    let bytes = dec.read_bytes(16)?;
    let mut array = [0u8; 16];
    array.copy_from_slice(bytes);
    Ok(BranchId::from_bytes(array))
}

pub(crate) fn read_checkpoint_id(dec: &mut Decoder<'_>) -> Result<CheckpointId, ProtocolError> {
    Ok(CheckpointId::from_digest(dec.read_digest()?))
}

pub(crate) fn write_option_u64(enc: &mut Encoder, value: Option<u64>) {
    match value {
        Some(v) => {
            enc.write_option_tag(true);
            enc.write_u64(v);
        }
        None => enc.write_option_tag(false),
    }
}

pub(crate) fn read_option_u64(dec: &mut Decoder<'_>) -> Result<Option<u64>, ProtocolError> {
    if dec.read_option_tag()? {
        Ok(Some(dec.read_u64()?))
    } else {
        Ok(None)
    }
}

pub(crate) fn write_option_string(
    enc: &mut Encoder,
    value: Option<&str>,
    max_len: usize,
    field: &'static str,
) -> Result<(), ProtocolError> {
    match value {
        Some(text) => {
            enc.write_option_tag(true);
            enc.write_str_u32(text, max_len, field)
        }
        None => {
            enc.write_option_tag(false);
            Ok(())
        }
    }
}

pub(crate) fn read_option_string(
    dec: &mut Decoder<'_>,
    max_len: usize,
    field: &'static str,
) -> Result<Option<String>, ProtocolError> {
    if dec.read_option_tag()? {
        Ok(Some(dec.read_string_u32(max_len, field)?))
    } else {
        Ok(None)
    }
}

pub(crate) fn write_option_bytes(
    enc: &mut Encoder,
    value: Option<&[u8]>,
    max_len: usize,
    field: &'static str,
) -> Result<(), ProtocolError> {
    match value {
        Some(bytes) => {
            enc.write_option_tag(true);
            enc.write_len_bytes_u32(bytes, max_len, field)
        }
        None => {
            enc.write_option_tag(false);
            Ok(())
        }
    }
}

pub(crate) fn read_option_bytes(
    dec: &mut Decoder<'_>,
    max_len: usize,
    field: &'static str,
) -> Result<Option<Vec<u8>>, ProtocolError> {
    if dec.read_option_tag()? {
        Ok(Some(dec.read_len_bytes_u32(max_len, field)?.to_vec()))
    } else {
        Ok(None)
    }
}

pub(crate) fn validate_non_empty_str(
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
    Ok(())
}

pub(crate) fn validate_optional_non_empty_str(
    value: &Option<String>,
    max_len: usize,
    field: &'static str,
) -> Result<(), ProtocolError> {
    if let Some(text) = value {
        validate_non_empty_str(text, max_len, field)?;
    }
    Ok(())
}

pub(crate) fn validate_optional_non_empty_bytes(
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

pub(crate) fn validate_optional_cursor(
    cursor: &Option<Vec<u8>>,
    max_len: usize,
    field: &'static str,
) -> Result<(), ProtocolError> {
    validate_optional_non_empty_bytes(cursor, max_len, field)
}

// ---------------------------------------------------------------------------
// Top-level wire message framing
// ---------------------------------------------------------------------------

/// Top-level wire message. `encode()` writes the 4-byte framing header
/// (`message_kind: u16`, `message_schema_version: u16`) followed by the
/// variant body; `decode()` rejects unknown kinds, unsupported schema
/// versions and trailing bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimMessageV1 {
    Request(Box<SimRequestV1>),
    Reply(Box<SimReplyV1>),
    EventBatch(Box<SimEventBatchV1>),
    Frame(Box<SimFrameV1>),
}

impl From<SimRequestV1> for SimMessageV1 {
    fn from(value: SimRequestV1) -> Self {
        Self::Request(Box::new(value))
    }
}

impl From<SimReplyV1> for SimMessageV1 {
    fn from(value: SimReplyV1) -> Self {
        Self::Reply(Box::new(value))
    }
}

impl From<SimEventBatchV1> for SimMessageV1 {
    fn from(value: SimEventBatchV1) -> Self {
        Self::EventBatch(Box::new(value))
    }
}

impl From<SimFrameV1> for SimMessageV1 {
    fn from(value: SimFrameV1) -> Self {
        Self::Frame(Box::new(value))
    }
}

impl SimMessageV1 {
    pub const fn kind(&self) -> SimMessageKindV1 {
        match self {
            Self::Request(_) => SimMessageKindV1::Request,
            Self::Reply(_) => SimMessageKindV1::Reply,
            Self::EventBatch(_) => SimMessageKindV1::EventBatch,
            Self::Frame(_) => SimMessageKindV1::Frame,
        }
    }

    /// Canonical framed bytes for the wire.
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(256);
        enc.write_u16(self.kind().as_u16());
        enc.write_u16(SIM_MESSAGE_SCHEMA_VERSION_V1);
        match self {
            Self::Request(request) => request.encode_into(&mut enc)?,
            Self::Reply(reply) => reply.encode_into(&mut enc)?,
            Self::EventBatch(batch) => batch.encode_into(&mut enc)?,
            Self::Frame(frame) => frame.encode_into(&mut enc)?,
        }
        Ok(enc.into_bytes())
    }

    /// Decode framed wire bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let kind_raw = dec.read_u16()?;
        let kind = SimMessageKindV1::from_u16(kind_raw)
            .map_err(|_| ProtocolError::UnknownMessageKind(kind_raw))?;
        let schema_version = dec.read_u16()?;
        if schema_version != SIM_MESSAGE_SCHEMA_VERSION_V1 {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim.message",
                version: schema_version,
            });
        }
        let message = match kind {
            SimMessageKindV1::Request => {
                Self::Request(Box::new(SimRequestV1::decode_from(&mut dec)?))
            }
            SimMessageKindV1::Reply => Self::Reply(Box::new(SimReplyV1::decode_from(&mut dec)?)),
            SimMessageKindV1::EventBatch => {
                Self::EventBatch(Box::new(SimEventBatchV1::decode_from(&mut dec)?))
            }
            SimMessageKindV1::Frame => Self::Frame(Box::new(SimFrameV1::decode_from(&mut dec)?)),
        };
        dec.finish()?;
        Ok(message)
    }
}

/// Is `value` a known command or query `message_type` in this v1 build?
pub(crate) fn is_known_message_type(value: u16) -> bool {
    CommandId::from_u16(value).is_ok() || QueryId::from_u16(value).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_level_framing_rejects_unknown_kind_and_schema_version() {
        let req = SimRequestV1::command(
            1,
            2,
            WorldId::from_bytes([1u8; 16]),
            BranchId::from_bytes([2u8; 16]),
            3,
            4,
            SimCommandV1::Play,
        );
        let msg = SimMessageV1::from(req);
        let bytes = msg.encode().unwrap();
        assert_eq!(&bytes[0..2], &1u16.to_le_bytes());
        assert_eq!(&bytes[2..4], &1u16.to_le_bytes());
        assert_eq!(SimMessageV1::decode(&bytes).unwrap(), msg);

        let mut bad_kind = bytes.clone();
        bad_kind[0..2].copy_from_slice(&9u16.to_le_bytes());
        assert_eq!(
            SimMessageV1::decode(&bad_kind).unwrap_err(),
            ProtocolError::UnknownMessageKind(9)
        );

        let mut bad_schema = bytes.clone();
        bad_schema[2..4].copy_from_slice(&2u16.to_le_bytes());
        assert_eq!(
            SimMessageV1::decode(&bad_schema).unwrap_err(),
            ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim.message",
                version: 2
            }
        );

        let mut trailing = bytes;
        trailing.push(0);
        assert_eq!(
            SimMessageV1::decode(&trailing).unwrap_err(),
            ProtocolError::TrailingBytes(1)
        );
    }
}
