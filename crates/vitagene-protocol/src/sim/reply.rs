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

// ---------------------------------------------------------------------------
// Gateway error and status results
// ---------------------------------------------------------------------------

/// Typed domain/gateway error carried by `Rejected`/`Failed` replies, job
/// failures, events and `SimulationError`. Codec failures use
/// [`ProtocolError`] instead; this type never carries codec errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimErrorV1 {
    pub code: SimErrorCode,
    pub retryable: bool,
    pub detail: String,
}

impl SimErrorV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.detail.len() > SIM_MAX_DETAIL_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "error.detail",
                actual: self.detail.len() as u64,
                limit: SIM_MAX_DETAIL_BYTES as u64,
            });
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.code.as_u16());
        enc.write_bool(self.retryable);
        enc.write_str_u32(&self.detail, SIM_MAX_DETAIL_BYTES, "error.detail")
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let code = SimErrorCode::from_u16(dec.read_u16()?)?;
        let retryable = dec.read_bool()?;
        let detail = dec.read_string_u32(SIM_MAX_DETAIL_BYTES, "error.detail")?;
        Ok(Self {
            code,
            retryable,
            detail,
        })
    }
}

/// Current simulation control state returned by `Play`/`Pause`/`CancelStep`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlStateV1 {
    pub state: SimState,
    pub tick: u64,
    pub speed_numerator: u32,
    pub speed_denominator: u32,
}

impl ControlStateV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.speed_numerator == 0 || self.speed_denominator == 0 {
            return Err(ProtocolError::InvalidPayload(
                "control state speed must be non-zero".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.state.as_u16());
        enc.write_u64(self.tick);
        enc.write_u32(self.speed_numerator);
        enc.write_u32(self.speed_denominator);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            state: SimState::from_u16(dec.read_u16()?)?,
            tick: dec.read_u64()?,
            speed_numerator: dec.read_u32()?,
            speed_denominator: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of `Step`: completed count, stop reason and state after stepping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepResultV1 {
    pub requested_count: u32,
    pub completed_count: u32,
    pub stop_reason: StepStopReasonV1,
    pub tick: u64,
    pub state: SimState,
}

impl StepResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_STEP_COUNT).contains(&self.requested_count) {
            return Err(ProtocolError::InvalidPayload(format!(
                "step requested_count {} out of range 1..={SIM_MAX_STEP_COUNT}",
                self.requested_count
            )));
        }
        if self.completed_count > self.requested_count {
            return Err(ProtocolError::InvalidPayload(
                "step completed_count exceeds requested_count".to_owned(),
            ));
        }
        match self.stop_reason {
            StepStopReasonV1::Completed => {
                if self.completed_count != self.requested_count {
                    return Err(ProtocolError::InvalidPayload(
                        "completed step must report completed_count == requested_count".to_owned(),
                    ));
                }
            }
            StepStopReasonV1::Breakpoint | StepStopReasonV1::Cancelled => {
                if self.completed_count >= self.requested_count {
                    return Err(ProtocolError::InvalidPayload(
                        "early-stopped step must report completed_count < requested_count"
                            .to_owned(),
                    ));
                }
            }
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u32(self.requested_count);
        enc.write_u32(self.completed_count);
        enc.write_u16(self.stop_reason.as_u16());
        enc.write_u64(self.tick);
        enc.write_u16(self.state.as_u16());
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            requested_count: dec.read_u32()?,
            completed_count: dec.read_u32()?,
            stop_reason: StepStopReasonV1::from_u16(dec.read_u16()?)?,
            tick: dec.read_u64()?,
            state: SimState::from_u16(dec.read_u16()?)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of `SetSpeed`: the new real-time scheduling fraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeedResultV1 {
    pub numerator: u32,
    pub denominator: u32,
}

impl SpeedResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.numerator == 0 || self.denominator == 0 {
            return Err(ProtocolError::InvalidPayload(
                "speed numerator and denominator must be non-zero".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u32(self.numerator);
        enc.write_u32(self.denominator);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            numerator: dec.read_u32()?,
            denominator: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of a successful `Restore`: new `branch_id` and incremented
/// `world_epoch`, plus the restored tick/revision and source checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreResultV1 {
    pub checkpoint_id: CheckpointId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub tick: u64,
    pub revision: u64,
}

impl RestoreResultV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_digest(self.checkpoint_id.as_digest());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.world_epoch);
        enc.write_u64(self.tick);
        enc.write_u64(self.revision);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            checkpoint_id: read_checkpoint_id(dec)?,
            branch_id: read_branch_id(dec)?,
            world_epoch: dec.read_u64()?,
            tick: dec.read_u64()?,
            revision: dec.read_u64()?,
        })
    }
}

/// Result of a successful `Fork`: newly created/activated branch, source
/// checkpoint and the new `world_epoch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForkResultV1 {
    pub checkpoint_id: CheckpointId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub tick: u64,
    pub revision: u64,
}

impl ForkResultV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_digest(self.checkpoint_id.as_digest());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.world_epoch);
        enc.write_u64(self.tick);
        enc.write_u64(self.revision);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            checkpoint_id: read_checkpoint_id(dec)?,
            branch_id: read_branch_id(dec)?,
            world_epoch: dec.read_u64()?,
            tick: dec.read_u64()?,
            revision: dec.read_u64()?,
        })
    }
}

/// Result of `SubscribeFrames`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSubscriptionV1 {
    pub subscription_id: SubscriptionId,
    pub frame_kind: FrameKindV1,
    pub max_rate_hz: u16,
}

impl FrameSubscriptionV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_FRAME_RATE_HZ).contains(&self.max_rate_hz) {
            return Err(ProtocolError::InvalidPayload(format!(
                "frame rate {} out of range 1..={SIM_MAX_FRAME_RATE_HZ}",
                self.max_rate_hz
            )));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.subscription_id.as_u64());
        enc.write_u16(self.frame_kind.as_u16());
        enc.write_u16(self.max_rate_hz);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            subscription_id: SubscriptionId(dec.read_u64()?),
            frame_kind: FrameKindV1::from_u16(dec.read_u16()?)?,
            max_rate_hz: dec.read_u16()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of `RequestKeyframe`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyframeResultV1 {
    pub subscription_id: SubscriptionId,
}

impl KeyframeResultV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.subscription_id.as_u64());
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            subscription_id: SubscriptionId(dec.read_u64()?),
        })
    }
}

/// Result of `SubscribeTrace`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceSubscriptionV1 {
    pub subscription_id: SubscriptionId,
    pub capacity: u32,
}

impl TraceSubscriptionV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_TRACE_RING_CAPACITY).contains(&self.capacity) {
            return Err(ProtocolError::InvalidPayload(format!(
                "trace capacity {} out of range 1..={SIM_MAX_TRACE_RING_CAPACITY}",
                self.capacity
            )));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.subscription_id.as_u64());
        enc.write_u32(self.capacity);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            subscription_id: SubscriptionId(dec.read_u64()?),
            capacity: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of `SetBreakpoint`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BreakpointResultV1 {
    pub breakpoint_id: BreakpointId,
}

impl BreakpointResultV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.breakpoint_id.as_u64());
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            breakpoint_id: BreakpointId(dec.read_u64()?),
        })
    }
}

/// Unified asynchronous save job status (`queued`/`writing`/`committed`/
/// `failed`), returned by `Save` and `GetJob` and reflected in checkpoint
/// events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobStatusV1 {
    pub job_id: JobId,
    pub state: JobStateV1,
    pub capture_tick: Option<u64>,
    pub checkpoint_id: Option<CheckpointId>,
    pub error: Option<SimErrorV1>,
}

impl JobStatusV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self.state {
            JobStateV1::Committed => {
                if self.checkpoint_id.is_none() {
                    return Err(ProtocolError::InvalidPayload(
                        "committed job requires checkpoint_id".to_owned(),
                    ));
                }
                if self.error.is_some() {
                    return Err(ProtocolError::InvalidPayload(
                        "committed job must not carry error".to_owned(),
                    ));
                }
            }
            JobStateV1::Failed => {
                if self.error.is_none() {
                    return Err(ProtocolError::InvalidPayload(
                        "failed job requires error".to_owned(),
                    ));
                }
                if self.checkpoint_id.is_some() {
                    return Err(ProtocolError::InvalidPayload(
                        "failed job must not carry checkpoint_id".to_owned(),
                    ));
                }
            }
            JobStateV1::Queued | JobStateV1::Writing => {
                if self.checkpoint_id.is_some() {
                    return Err(ProtocolError::InvalidPayload(
                        "in-progress job must not carry checkpoint_id".to_owned(),
                    ));
                }
                if self.error.is_some() {
                    return Err(ProtocolError::InvalidPayload(
                        "in-progress job must not carry error".to_owned(),
                    ));
                }
            }
        }
        if let Some(error) = &self.error {
            error.validate()?;
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.job_id.as_u64());
        enc.write_u16(self.state.as_u16());
        write_option_u64(enc, self.capture_tick);
        write_option_checkpoint(enc, self.checkpoint_id);
        match &self.error {
            Some(error) => {
                enc.write_option_tag(true);
                error.encode_into(enc)?;
            }
            None => enc.write_option_tag(false),
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let job_id = JobId(dec.read_u64()?);
        let state = JobStateV1::from_u16(dec.read_u16()?)?;
        let capture_tick = read_option_u64(dec)?;
        let checkpoint_id = read_option_checkpoint(dec)?;
        let error = if dec.read_option_tag()? {
            Some(SimErrorV1::decode_from(dec)?)
        } else {
            None
        };
        let value = Self {
            job_id,
            state,
            capture_tick,
            checkpoint_id,
            error,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `GetWorldSummary` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldSummaryV1 {
    pub snapshot: SnapshotRefV1,
    pub world_id: WorldId,
    pub state: SimState,
    pub cell_count: u64,
    pub bond_count: u64,
    pub genome_count: u64,
    pub median_birth_depth_q16_16: Option<i64>,
    pub max_birth_depth: u32,
}

impl WorldSummaryV1 {
    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.snapshot.encode_into(enc)?;
        enc.write_raw(self.world_id.as_bytes());
        enc.write_u16(self.state.as_u16());
        enc.write_u64(self.cell_count);
        enc.write_u64(self.bond_count);
        enc.write_u64(self.genome_count);
        write_option_i64(enc, self.median_birth_depth_q16_16);
        enc.write_u32(self.max_birth_depth);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            world_id: read_world_id(dec)?,
            state: SimState::from_u16(dec.read_u16()?)?,
            cell_count: dec.read_u64()?,
            bond_count: dec.read_u64()?,
            genome_count: dec.read_u64()?,
            median_birth_depth_q16_16: read_option_i64(dec)?,
            max_birth_depth: dec.read_u32()?,
        })
    }
}

/// `GetCell` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellDetailsV1 {
    pub snapshot: SnapshotRefV1,
    pub cell_id: u64,
    pub genome: GenomeRefV1,
    pub x_q16_16: i32,
    pub y_q16_16: i32,
    pub vx_q16_16: i32,
    pub vy_q16_16: i32,
    pub orientation_q16_16: i32,
    pub radius_q16_16: i32,
    pub energy_q16_16: i32,
    pub integrity_q16_16: i32,
    pub phenotype_q16_16: i32,
    pub age_ticks: u64,
    pub birth_depth: u32,
    pub bond_ids: Vec<u64>,
}

impl CellDetailsV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.radius_q16_16 < 0 {
            return Err(ProtocolError::InvalidPayload(
                "cell radius must be non-negative".to_owned(),
            ));
        }
        if self.bond_ids.len() > SIM_MAX_CELL_BONDS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "cell.bond_ids",
                actual: self.bond_ids.len() as u64,
                limit: SIM_MAX_CELL_BONDS as u64,
            });
        }
        validate_strictly_sorted_by(&self.bond_ids, |id| *id, "cell.bond_ids")?;
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u64(self.cell_id);
        self.genome.encode_into(enc);
        enc.write_i32(self.x_q16_16);
        enc.write_i32(self.y_q16_16);
        enc.write_i32(self.vx_q16_16);
        enc.write_i32(self.vy_q16_16);
        enc.write_i32(self.orientation_q16_16);
        enc.write_i32(self.radius_q16_16);
        enc.write_i32(self.energy_q16_16);
        enc.write_i32(self.integrity_q16_16);
        enc.write_i32(self.phenotype_q16_16);
        enc.write_u64(self.age_ticks);
        enc.write_u32(self.birth_depth);
        enc.write_count_u32(self.bond_ids.len(), SIM_MAX_CELL_BONDS, "cell.bond_ids")?;
        for id in &self.bond_ids {
            enc.write_u64(*id);
        }
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let cell_id = dec.read_u64()?;
        let genome = GenomeRefV1::decode_from(dec)?;
        let x_q16_16 = dec.read_i32()?;
        let y_q16_16 = dec.read_i32()?;
        let vx_q16_16 = dec.read_i32()?;
        let vy_q16_16 = dec.read_i32()?;
        let orientation_q16_16 = dec.read_i32()?;
        let radius_q16_16 = dec.read_i32()?;
        let energy_q16_16 = dec.read_i32()?;
        let integrity_q16_16 = dec.read_i32()?;
        let phenotype_q16_16 = dec.read_i32()?;
        let age_ticks = dec.read_u64()?;
        let birth_depth = dec.read_u32()?;
        let count = dec.read_count_u32(SIM_MAX_CELL_BONDS, "cell.bond_ids")?;
        dec.ensure_remaining(count.saturating_mul(8))?;
        let mut bond_ids = Vec::with_capacity(count);
        for _ in 0..count {
            bond_ids.push(dec.read_u64()?);
        }
        let value = Self {
            snapshot,
            cell_id,
            genome,
            x_q16_16,
            y_q16_16,
            vx_q16_16,
            vy_q16_16,
            orientation_q16_16,
            radius_q16_16,
            energy_q16_16,
            integrity_q16_16,
            phenotype_q16_16,
            age_ticks,
            birth_depth,
            bond_ids,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One cell entry in a `GetCells` page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellSummaryV1 {
    pub cell_id: u64,
    pub genome: GenomeRefV1,
    pub x_q16_16: i32,
    pub y_q16_16: i32,
    pub radius_q16_16: i32,
    pub energy_q16_16: i32,
    pub kind: u16,
    pub visual_flags: u16,
    pub birth_depth: u32,
}

impl CellSummaryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.radius_q16_16 < 0 {
            return Err(ProtocolError::InvalidPayload(
                "cell radius must be non-negative".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.cell_id);
        self.genome.encode_into(enc);
        enc.write_i32(self.x_q16_16);
        enc.write_i32(self.y_q16_16);
        enc.write_i32(self.radius_q16_16);
        enc.write_i32(self.energy_q16_16);
        enc.write_u16(self.kind);
        enc.write_u16(self.visual_flags);
        enc.write_u32(self.birth_depth);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_id: dec.read_u64()?,
            genome: GenomeRefV1::decode_from(dec)?,
            x_q16_16: dec.read_i32()?,
            y_q16_16: dec.read_i32()?,
            radius_q16_16: dec.read_i32()?,
            energy_q16_16: dec.read_i32()?,
            kind: dec.read_u16()?,
            visual_flags: dec.read_u16()?,
            birth_depth: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `GetCells` result page (`cells` sorted strictly by `cell_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellPageResultV1 {
    pub snapshot: SnapshotRefV1,
    pub cells: Vec<CellSummaryV1>,
    pub next_cursor: Option<Vec<u8>>,
}

impl CellPageResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.cells.len() > SIM_MAX_PAGE_LIMIT as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "cells",
                actual: self.cells.len() as u64,
                limit: SIM_MAX_PAGE_LIMIT as u64,
            });
        }
        validate_strictly_sorted_by(&self.cells, |c| c.cell_id, "cells")?;
        for cell in &self.cells {
            cell.validate()?;
        }
        validate_optional_cursor(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_count_u32(self.cells.len(), SIM_MAX_PAGE_LIMIT as usize, "cells")?;
        for cell in &self.cells {
            cell.encode_into(enc)?;
        }
        write_option_bytes(
            enc,
            self.next_cursor.as_deref(),
            SIM_MAX_CURSOR_BYTES,
            "next_cursor",
        )
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let count = dec.read_count_u32(SIM_MAX_PAGE_LIMIT as usize, "cells")?;
        let min_bytes = count
            .checked_mul(68)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(min_bytes)?;
        let mut cells = Vec::with_capacity(count);
        for _ in 0..count {
            cells.push(CellSummaryV1::decode_from(dec)?);
        }
        let next_cursor = read_option_bytes(dec, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
        let value = Self {
            snapshot,
            cells,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `GetGenome` result: canonical genome bytes plus their content-addressed
/// reference (`digest` must equal `GenomeV1::compute_genome_hash`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenomeResultV1 {
    pub genome: GenomeRefV1,
    pub genome_bytes: Vec<u8>,
}

impl GenomeResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.genome_bytes.len() > MAX_GENOME_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "genome_bytes",
                actual: self.genome_bytes.len() as u64,
                limit: MAX_GENOME_BYTES as u64,
            });
        }
        let computed = GenomeV1::compute_genome_hash(self.genome.isa_version, &self.genome_bytes);
        if computed != self.genome.digest {
            return Err(ProtocolError::DigestMismatch {
                expected: self.genome.digest,
                actual: computed,
            });
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.genome.encode_into(enc);
        enc.write_len_bytes_u32(&self.genome_bytes, MAX_GENOME_BYTES, "genome_bytes")
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let genome = GenomeRefV1::decode_from(dec)?;
        let genome_bytes = dec
            .read_len_bytes_u32(MAX_GENOME_BYTES, "genome_bytes")?
            .to_vec();
        let value = Self {
            genome,
            genome_bytes,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One disassembled instruction line produced by `DisassembleGenome`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisassemblyInstructionV1 {
    pub address: u32,
    pub raw_word: u32,
    pub mnemonic: String,
    pub operands: String,
}

impl DisassemblyInstructionV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_non_empty_str(&self.mnemonic, SIM_MAX_MNEMONIC_BYTES, "mnemonic")?;
        if self.operands.len() > SIM_MAX_OPERANDS_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "operands",
                actual: self.operands.len() as u64,
                limit: SIM_MAX_OPERANDS_BYTES as u64,
            });
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u32(self.address);
        enc.write_u32(self.raw_word);
        enc.write_str_u32(&self.mnemonic, SIM_MAX_MNEMONIC_BYTES, "mnemonic")?;
        enc.write_str_u32(&self.operands, SIM_MAX_OPERANDS_BYTES, "operands")
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            address: dec.read_u32()?,
            raw_word: dec.read_u32()?,
            mnemonic: dec.read_string_u32(SIM_MAX_MNEMONIC_BYTES, "mnemonic")?,
            operands: dec.read_string_u32(SIM_MAX_OPERANDS_BYTES, "operands")?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `DisassembleGenome` result (`instructions` sorted strictly by `address`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisassemblyResultV1 {
    pub genome: GenomeRefV1,
    pub instructions: Vec<DisassemblyInstructionV1>,
}

impl DisassemblyResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.instructions.len() > SIM_MAX_DISASSEMBLY_INSTRUCTIONS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "instructions",
                actual: self.instructions.len() as u64,
                limit: SIM_MAX_DISASSEMBLY_INSTRUCTIONS as u64,
            });
        }
        validate_strictly_sorted_by(&self.instructions, |i| i.address, "instructions")?;
        for instruction in &self.instructions {
            instruction.validate()?;
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.genome.encode_into(enc);
        enc.write_count_u32(
            self.instructions.len(),
            SIM_MAX_DISASSEMBLY_INSTRUCTIONS,
            "instructions",
        )?;
        for instruction in &self.instructions {
            instruction.encode_into(enc)?;
        }
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let genome = GenomeRefV1::decode_from(dec)?;
        let count = dec.read_count_u32(SIM_MAX_DISASSEMBLY_INSTRUCTIONS, "instructions")?;
        let min_bytes = count
            .checked_mul(16)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(min_bytes)?;
        let mut instructions = Vec::with_capacity(count);
        for _ in 0..count {
            instructions.push(DisassemblyInstructionV1::decode_from(dec)?);
        }
        let value = Self {
            genome,
            instructions,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Checkpoint summary from the catalog/manifest (`label` and `pinned` are
/// catalog metadata and are not part of the manifest or state hash).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointSummaryV1 {
    pub checkpoint_id: CheckpointId,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub tick: u64,
    pub sim_time_q32_32: i64,
    pub reasons: Vec<CheckpointReason>,
    pub parent_checkpoint_id: Option<CheckpointId>,
    pub engine_build_id: String,
    pub ruleset_hash: Digest,
    pub isa_version: u32,
    pub snapshot_schema_version: u16,
    pub determinism_profile: String,
    pub state_hash: Digest,
    pub section_count: u32,
    pub label: Option<String>,
    pub pinned: bool,
}

impl CheckpointSummaryV1 {
    /// Build a canonical summary from a manifest plus catalog metadata.
    pub fn from_manifest(
        manifest: &ManifestV1,
        label: Option<String>,
        pinned: bool,
    ) -> Result<Self, ProtocolError> {
        let mut reasons = manifest.reasons.clone();
        reasons.sort_by_key(|r| r.as_u16());
        reasons.dedup();
        let value = Self {
            checkpoint_id: manifest.checkpoint_id()?,
            world_id: manifest.world_id,
            branch_id: manifest.branch_id,
            tick: manifest.tick,
            sim_time_q32_32: manifest.sim_time_q32_32,
            reasons,
            parent_checkpoint_id: manifest.parent_checkpoint_id,
            engine_build_id: manifest.engine_build_id.clone(),
            ruleset_hash: manifest.ruleset_hash,
            isa_version: manifest.isa_version,
            snapshot_schema_version: manifest.snapshot_schema_version,
            determinism_profile: manifest.determinism_profile.clone(),
            state_hash: manifest.state_hash,
            section_count: u32::try_from(manifest.sections.len()).map_err(|_| {
                ProtocolError::LengthOverflow {
                    field: "section_count",
                }
            })?,
            label,
            pinned,
        };
        value.validate()?;
        Ok(value)
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.snapshot_schema_version != V1_SCHEMA_VERSION
            && self.snapshot_schema_version != crate::registry::V2_SCHEMA_VERSION
        {
            return Err(ProtocolError::UnsupportedSnapshotSchemaVersion(
                self.snapshot_schema_version,
            ));
        }
        if self.reasons.len() > MAX_MANIFEST_REASONS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "checkpoint.reasons",
                actual: self.reasons.len() as u64,
                limit: MAX_MANIFEST_REASONS as u64,
            });
        }
        validate_strictly_sorted_by(&self.reasons, |r| r.as_u16(), "checkpoint.reasons")?;
        if self.engine_build_id.len() > MAX_ENGINE_BUILD_ID_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "engine_build_id",
                actual: self.engine_build_id.len() as u64,
                limit: MAX_ENGINE_BUILD_ID_BYTES as u64,
            });
        }
        if self.determinism_profile.len() > MAX_DETERMINISM_PROFILE_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "determinism_profile",
                actual: self.determinism_profile.len() as u64,
                limit: MAX_DETERMINISM_PROFILE_BYTES as u64,
            });
        }
        if self.section_count > MAX_MANIFEST_SECTIONS as u32 {
            return Err(ProtocolError::InvalidPayload(format!(
                "section_count {} exceeds manifest limit {MAX_MANIFEST_SECTIONS}",
                self.section_count
            )));
        }
        validate_optional_non_empty_str(&self.label, SIM_MAX_LABEL_BYTES, "label")
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_digest(self.checkpoint_id.as_digest());
        enc.write_raw(self.world_id.as_bytes());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.tick);
        enc.write_i64(self.sim_time_q32_32);
        enc.write_count_u32(
            self.reasons.len(),
            MAX_MANIFEST_REASONS,
            "checkpoint.reasons",
        )?;
        for reason in &self.reasons {
            enc.write_u16(reason.as_u16());
        }
        write_option_checkpoint(enc, self.parent_checkpoint_id);
        enc.write_str_u32(
            &self.engine_build_id,
            MAX_ENGINE_BUILD_ID_BYTES,
            "engine_build_id",
        )?;
        enc.write_digest(&self.ruleset_hash);
        enc.write_u32(self.isa_version);
        enc.write_u16(self.snapshot_schema_version);
        enc.write_str_u32(
            &self.determinism_profile,
            MAX_DETERMINISM_PROFILE_BYTES,
            "determinism_profile",
        )?;
        enc.write_digest(&self.state_hash);
        enc.write_u32(self.section_count);
        write_option_string(enc, self.label.as_deref(), SIM_MAX_LABEL_BYTES, "label")?;
        enc.write_bool(self.pinned);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let checkpoint_id = read_checkpoint_id(dec)?;
        let world_id = read_world_id(dec)?;
        let branch_id = read_branch_id(dec)?;
        let tick = dec.read_u64()?;
        let sim_time_q32_32 = dec.read_i64()?;
        let reason_count = dec.read_count_u32(MAX_MANIFEST_REASONS, "checkpoint.reasons")?;
        dec.ensure_remaining(reason_count.saturating_mul(2))?;
        let mut reasons = Vec::with_capacity(reason_count);
        for _ in 0..reason_count {
            reasons.push(CheckpointReason::from_u16(dec.read_u16()?)?);
        }
        let parent_checkpoint_id = read_option_checkpoint(dec)?;
        let engine_build_id = dec.read_string_u32(MAX_ENGINE_BUILD_ID_BYTES, "engine_build_id")?;
        let ruleset_hash = dec.read_digest()?;
        let isa_version = dec.read_u32()?;
        let snapshot_schema_version = dec.read_u16()?;
        let determinism_profile =
            dec.read_string_u32(MAX_DETERMINISM_PROFILE_BYTES, "determinism_profile")?;
        let state_hash = dec.read_digest()?;
        let section_count = dec.read_u32()?;
        let label = read_option_string(dec, SIM_MAX_LABEL_BYTES, "label")?;
        let pinned = dec.read_bool()?;
        let value = Self {
            checkpoint_id,
            world_id,
            branch_id,
            tick,
            sim_time_q32_32,
            reasons,
            parent_checkpoint_id,
            engine_build_id,
            ruleset_hash,
            isa_version,
            snapshot_schema_version,
            determinism_profile,
            state_hash,
            section_count,
            label,
            pinned,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `GetCheckpoints` result page (`checkpoints` sorted strictly by
/// `(tick, checkpoint_id)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointListV1 {
    pub branch_id: BranchId,
    pub checkpoints: Vec<CheckpointSummaryV1>,
    pub next_cursor: Option<Vec<u8>>,
}

impl CheckpointListV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.checkpoints.len() > SIM_MAX_PAGE_LIMIT as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "checkpoints",
                actual: self.checkpoints.len() as u64,
                limit: SIM_MAX_PAGE_LIMIT as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.checkpoints,
            |c| (c.tick, c.checkpoint_id),
            "checkpoints",
        )?;
        for checkpoint in &self.checkpoints {
            checkpoint.validate()?;
        }
        validate_optional_cursor(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_count_u32(
            self.checkpoints.len(),
            SIM_MAX_PAGE_LIMIT as usize,
            "checkpoints",
        )?;
        for checkpoint in &self.checkpoints {
            checkpoint.encode_into(enc)?;
        }
        write_option_bytes(
            enc,
            self.next_cursor.as_deref(),
            SIM_MAX_CURSOR_BYTES,
            "next_cursor",
        )
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let branch_id = read_branch_id(dec)?;
        let count = dec.read_count_u32(SIM_MAX_PAGE_LIMIT as usize, "checkpoints")?;
        let min_bytes = count
            .checked_mul(169)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(min_bytes)?;
        let mut checkpoints = Vec::with_capacity(count);
        for _ in 0..count {
            checkpoints.push(CheckpointSummaryV1::decode_from(dec)?);
        }
        let next_cursor = read_option_bytes(dec, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
        let value = Self {
            branch_id,
            checkpoints,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `GetCapabilities` result: protocol/schema versions and explicit v1 limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilitiesV1 {
    pub protocol_major: u16,
    pub protocol_minor: u16,
    pub message_schema_version: u16,
    pub frame_schema_version: u16,
    pub event_schema_version: u16,
    pub max_step_count: u32,
    pub default_page_limit: u32,
    pub max_page_limit: u32,
    pub max_trace_cells: u16,
    pub default_trace_ring_capacity: u32,
    pub max_trace_ring_capacity: u32,
    pub max_frame_cells: u32,
    pub max_frame_bytes: u64,
    pub supports_delta_frames: bool,
    pub supports_intra_instruction_step: bool,
    pub supports_breakpoints: bool,
    pub supports_trace: bool,
}

impl CapabilitiesV1 {
    /// Capabilities matching this v1 codec's constants.
    pub const fn v1() -> Self {
        Self {
            protocol_major: SIM_PROTOCOL_MAJOR_V1,
            protocol_minor: SIM_PROTOCOL_MINOR_V1,
            message_schema_version: SIM_MESSAGE_SCHEMA_VERSION_V1,
            frame_schema_version: SIM_FRAME_SCHEMA_VERSION_V1,
            event_schema_version: SIM_EVENT_SCHEMA_VERSION_V1,
            max_step_count: SIM_MAX_STEP_COUNT,
            default_page_limit: SIM_DEFAULT_PAGE_LIMIT,
            max_page_limit: SIM_MAX_PAGE_LIMIT,
            max_trace_cells: SIM_MAX_TRACE_CELLS as u16,
            default_trace_ring_capacity: SIM_DEFAULT_TRACE_RING_CAPACITY,
            max_trace_ring_capacity: SIM_MAX_TRACE_RING_CAPACITY,
            max_frame_cells: SIM_MAX_FRAME_CELLS as u32,
            max_frame_bytes: SIM_MAX_FRAME_BYTES as u64,
            supports_delta_frames: false,
            supports_intra_instruction_step: false,
            supports_breakpoints: true,
            supports_trace: true,
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.protocol_major != SIM_PROTOCOL_MAJOR_V1
            || self.protocol_minor != SIM_PROTOCOL_MINOR_V1
            || self.message_schema_version != SIM_MESSAGE_SCHEMA_VERSION_V1
            || self.frame_schema_version != SIM_FRAME_SCHEMA_VERSION_V1
            || self.event_schema_version != SIM_EVENT_SCHEMA_VERSION_V1
        {
            return Err(ProtocolError::InvalidPayload(
                "capabilities must declare the v1 protocol/schema versions".to_owned(),
            ));
        }
        if self.max_step_count == 0
            || self.default_page_limit == 0
            || self.max_page_limit == 0
            || self.default_page_limit > self.max_page_limit
            || self.max_page_limit > SIM_MAX_PAGE_LIMIT
            || self.max_trace_cells == 0
            || u32::from(self.max_trace_cells) > SIM_MAX_TRACE_CELLS as u32
            || self.default_trace_ring_capacity == 0
            || self.max_trace_ring_capacity < self.default_trace_ring_capacity
            || self.max_trace_ring_capacity > SIM_MAX_TRACE_RING_CAPACITY
            || self.max_frame_cells == 0
            || self.max_frame_cells > SIM_MAX_FRAME_CELLS as u32
            || self.max_frame_bytes == 0
            || self.max_frame_bytes > SIM_MAX_FRAME_BYTES as u64
        {
            return Err(ProtocolError::InvalidPayload(
                "capabilities limits are inconsistent".to_owned(),
            ));
        }
        if self.supports_delta_frames || self.supports_intra_instruction_step {
            return Err(ProtocolError::InvalidPayload(
                "v1 does not support delta frames or intra-instruction stepping".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.protocol_major);
        enc.write_u16(self.protocol_minor);
        enc.write_u16(self.message_schema_version);
        enc.write_u16(self.frame_schema_version);
        enc.write_u16(self.event_schema_version);
        enc.write_u32(self.max_step_count);
        enc.write_u32(self.default_page_limit);
        enc.write_u32(self.max_page_limit);
        enc.write_u16(self.max_trace_cells);
        enc.write_u32(self.default_trace_ring_capacity);
        enc.write_u32(self.max_trace_ring_capacity);
        enc.write_u32(self.max_frame_cells);
        enc.write_u64(self.max_frame_bytes);
        enc.write_bool(self.supports_delta_frames);
        enc.write_bool(self.supports_intra_instruction_step);
        enc.write_bool(self.supports_breakpoints);
        enc.write_bool(self.supports_trace);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            protocol_major: dec.read_u16()?,
            protocol_minor: dec.read_u16()?,
            message_schema_version: dec.read_u16()?,
            frame_schema_version: dec.read_u16()?,
            event_schema_version: dec.read_u16()?,
            max_step_count: dec.read_u32()?,
            default_page_limit: dec.read_u32()?,
            max_page_limit: dec.read_u32()?,
            max_trace_cells: dec.read_u16()?,
            default_trace_ring_capacity: dec.read_u32()?,
            max_trace_ring_capacity: dec.read_u32()?,
            max_frame_cells: dec.read_u32()?,
            max_frame_bytes: dec.read_u64()?,
            supports_delta_frames: dec.read_bool()?,
            supports_intra_instruction_step: dec.read_bool()?,
            supports_breakpoints: dec.read_bool()?,
            supports_trace: dec.read_bool()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One VM register delta inside a trace entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceRegisterDeltaV1 {
    pub register_index: u8,
    pub before_q16_16: i32,
    pub after_q16_16: i32,
}

/// One VM memory write delta inside a trace entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceMemoryDeltaV1 {
    pub address: u32,
    pub before_raw: u32,
    pub after_raw: u32,
}

/// One traced GeneVM instruction execution record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceEntryV1 {
    pub sequence: u64,
    pub tick: u64,
    pub cell_id: u64,
    pub genome: GenomeRefV1,
    pub gene_index: u16,
    pub ip_before: u32,
    pub instruction_word: u32,
    pub flags_before: u8,
    pub flags_after: u8,
    pub fuel_before: u32,
    pub fuel_after: u32,
    pub energy_before_q16_16: i32,
    pub energy_after_q16_16: i32,
    pub register_deltas: Vec<TraceRegisterDeltaV1>,
    pub memory_deltas: Vec<TraceMemoryDeltaV1>,
    pub intent: Option<u16>,
    pub fault: Option<u16>,
}

impl TraceEntryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.register_deltas.len() > SIM_MAX_TRACE_REGISTER_DELTAS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace.register_deltas",
                actual: self.register_deltas.len() as u64,
                limit: SIM_MAX_TRACE_REGISTER_DELTAS as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.register_deltas,
            |d| d.register_index,
            "trace.register_deltas",
        )?;
        if self.memory_deltas.len() > SIM_MAX_TRACE_MEMORY_DELTAS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace.memory_deltas",
                actual: self.memory_deltas.len() as u64,
                limit: SIM_MAX_TRACE_MEMORY_DELTAS as u64,
            });
        }
        validate_strictly_sorted_by(&self.memory_deltas, |d| d.address, "trace.memory_deltas")?;
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.sequence);
        enc.write_u64(self.tick);
        enc.write_u64(self.cell_id);
        self.genome.encode_into(enc);
        enc.write_u16(self.gene_index);
        enc.write_u32(self.ip_before);
        enc.write_u32(self.instruction_word);
        enc.write_u8(self.flags_before);
        enc.write_u8(self.flags_after);
        enc.write_u32(self.fuel_before);
        enc.write_u32(self.fuel_after);
        enc.write_i32(self.energy_before_q16_16);
        enc.write_i32(self.energy_after_q16_16);
        enc.write_count_u32(
            self.register_deltas.len(),
            SIM_MAX_TRACE_REGISTER_DELTAS,
            "trace.register_deltas",
        )?;
        for delta in &self.register_deltas {
            enc.write_u8(delta.register_index);
            enc.write_i32(delta.before_q16_16);
            enc.write_i32(delta.after_q16_16);
        }
        enc.write_count_u32(
            self.memory_deltas.len(),
            SIM_MAX_TRACE_MEMORY_DELTAS,
            "trace.memory_deltas",
        )?;
        for delta in &self.memory_deltas {
            enc.write_u32(delta.address);
            enc.write_u32(delta.before_raw);
            enc.write_u32(delta.after_raw);
        }
        write_option_u16(enc, self.intent);
        write_option_u16(enc, self.fault);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let sequence = dec.read_u64()?;
        let tick = dec.read_u64()?;
        let cell_id = dec.read_u64()?;
        let genome = GenomeRefV1::decode_from(dec)?;
        let gene_index = dec.read_u16()?;
        let ip_before = dec.read_u32()?;
        let instruction_word = dec.read_u32()?;
        let flags_before = dec.read_u8()?;
        let flags_after = dec.read_u8()?;
        let fuel_before = dec.read_u32()?;
        let fuel_after = dec.read_u32()?;
        let energy_before_q16_16 = dec.read_i32()?;
        let energy_after_q16_16 = dec.read_i32()?;
        let register_count =
            dec.read_count_u32(SIM_MAX_TRACE_REGISTER_DELTAS, "trace.register_deltas")?;
        dec.ensure_remaining(register_count.saturating_mul(9))?;
        let mut register_deltas = Vec::with_capacity(register_count);
        for _ in 0..register_count {
            register_deltas.push(TraceRegisterDeltaV1 {
                register_index: dec.read_u8()?,
                before_q16_16: dec.read_i32()?,
                after_q16_16: dec.read_i32()?,
            });
        }
        let memory_count =
            dec.read_count_u32(SIM_MAX_TRACE_MEMORY_DELTAS, "trace.memory_deltas")?;
        dec.ensure_remaining(memory_count.saturating_mul(12))?;
        let mut memory_deltas = Vec::with_capacity(memory_count);
        for _ in 0..memory_count {
            memory_deltas.push(TraceMemoryDeltaV1 {
                address: dec.read_u32()?,
                before_raw: dec.read_u32()?,
                after_raw: dec.read_u32()?,
            });
        }
        let intent = read_option_u16(dec)?;
        let fault = read_option_u16(dec)?;
        let value = Self {
            sequence,
            tick,
            cell_id,
            genome,
            gene_index,
            ip_before,
            instruction_word,
            flags_before,
            flags_after,
            fuel_before,
            fuel_after,
            energy_before_q16_16,
            energy_after_q16_16,
            register_deltas,
            memory_deltas,
            intent,
            fault,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `GetTrace` result page bound to a subscription and gateway epoch/branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TracePageV1 {
    pub subscription_id: SubscriptionId,
    pub world_epoch: u64,
    pub branch_id: BranchId,
    pub capacity: u32,
    pub dropped_count: u64,
    pub entries: Vec<TraceEntryV1>,
    pub next_cursor: Option<Vec<u8>>,
}

impl TracePageV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_TRACE_RING_CAPACITY).contains(&self.capacity) {
            return Err(ProtocolError::InvalidPayload(format!(
                "trace capacity {} out of range 1..={SIM_MAX_TRACE_RING_CAPACITY}",
                self.capacity
            )));
        }
        if self.entries.len() > SIM_MAX_PAGE_LIMIT as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace.entries",
                actual: self.entries.len() as u64,
                limit: SIM_MAX_PAGE_LIMIT as u64,
            });
        }
        validate_strictly_sorted_by(&self.entries, |e| e.sequence, "trace.entries")?;
        for entry in &self.entries {
            entry.validate()?;
        }
        validate_optional_cursor(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.subscription_id.as_u64());
        enc.write_u64(self.world_epoch);
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u32(self.capacity);
        enc.write_u64(self.dropped_count);
        enc.write_count_u32(
            self.entries.len(),
            SIM_MAX_PAGE_LIMIT as usize,
            "trace.entries",
        )?;
        for entry in &self.entries {
            entry.encode_into(enc)?;
        }
        write_option_bytes(
            enc,
            self.next_cursor.as_deref(),
            SIM_MAX_CURSOR_BYTES,
            "next_cursor",
        )
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let subscription_id = SubscriptionId(dec.read_u64()?);
        let world_epoch = dec.read_u64()?;
        let branch_id = read_branch_id(dec)?;
        let capacity = dec.read_u32()?;
        let dropped_count = dec.read_u64()?;
        let count = dec.read_count_u32(SIM_MAX_PAGE_LIMIT as usize, "trace.entries")?;
        let min_bytes = count
            .checked_mul(98)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(min_bytes)?;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            entries.push(TraceEntryV1::decode_from(dec)?);
        }
        let next_cursor = read_option_bytes(dec, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
        let value = Self {
            subscription_id,
            world_epoch,
            branch_id,
            capacity,
            dropped_count,
            entries,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// Typed reply result
// ---------------------------------------------------------------------------

/// Typed successful result payload. The variant must be compatible with the
/// reply `message_type` (see [`SimReplyResultV1::is_compatible_with`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimReplyResultV1 {
    Control(ControlStateV1),
    Step(StepResultV1),
    Speed(SpeedResultV1),
    Job(JobStatusV1),
    Restore(RestoreResultV1),
    Fork(ForkResultV1),
    FrameSubscription(FrameSubscriptionV1),
    Keyframe(KeyframeResultV1),
    TraceSubscription(TraceSubscriptionV1),
    Breakpoint(BreakpointResultV1),
    WorldSummary(WorldSummaryV1),
    Cell(CellDetailsV1),
    Cells(CellPageResultV1),
    Genome(GenomeResultV1),
    Disassembly(DisassemblyResultV1),
    Checkpoints(CheckpointListV1),
    Checkpoint(Box<CheckpointSummaryV1>),
    Capabilities(CapabilitiesV1),
    TracePage(TracePageV1),
}

impl SimReplyResultV1 {
    /// Whether this result variant may answer a request with `message_type`.
    pub fn is_compatible_with(&self, message_type: u16) -> bool {
        match self {
            Self::Control(_) => matches!(
                CommandId::from_u16(message_type),
                Ok(CommandId::Play | CommandId::Pause | CommandId::CancelStep)
            ),
            Self::Step(_) => message_type == CommandId::Step.as_u16(),
            Self::Speed(_) => message_type == CommandId::SetSpeed.as_u16(),
            Self::Job(_) => {
                message_type == CommandId::Save.as_u16() || message_type == QueryId::GetJob.as_u16()
            }
            Self::Restore(_) => message_type == CommandId::Restore.as_u16(),
            Self::Fork(_) => message_type == CommandId::Fork.as_u16(),
            Self::FrameSubscription(_) => message_type == CommandId::SubscribeFrames.as_u16(),
            Self::Keyframe(_) => message_type == CommandId::RequestKeyframe.as_u16(),
            Self::TraceSubscription(_) => message_type == CommandId::SubscribeTrace.as_u16(),
            Self::Breakpoint(_) => message_type == CommandId::SetBreakpoint.as_u16(),
            Self::WorldSummary(_) => message_type == QueryId::GetWorldSummary.as_u16(),
            Self::Cell(_) => message_type == QueryId::GetCell.as_u16(),
            Self::Cells(_) => message_type == QueryId::GetCells.as_u16(),
            Self::Genome(_) => message_type == QueryId::GetGenome.as_u16(),
            Self::Disassembly(_) => message_type == QueryId::DisassembleGenome.as_u16(),
            Self::Checkpoints(_) => message_type == QueryId::GetCheckpoints.as_u16(),
            Self::Checkpoint(_) => message_type == QueryId::GetCheckpoint.as_u16(),
            Self::Capabilities(_) => message_type == QueryId::GetCapabilities.as_u16(),
            Self::TracePage(_) => message_type == QueryId::GetTrace.as_u16(),
        }
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        match self {
            Self::Control(v) => v.encode_into(enc),
            Self::Step(v) => v.encode_into(enc),
            Self::Speed(v) => v.encode_into(enc),
            Self::Job(v) => v.encode_into(enc),
            Self::Restore(v) => {
                v.encode_into(enc);
                Ok(())
            }
            Self::Fork(v) => {
                v.encode_into(enc);
                Ok(())
            }
            Self::FrameSubscription(v) => v.encode_into(enc),
            Self::Keyframe(v) => {
                v.encode_into(enc);
                Ok(())
            }
            Self::TraceSubscription(v) => v.encode_into(enc),
            Self::Breakpoint(v) => {
                v.encode_into(enc);
                Ok(())
            }
            Self::WorldSummary(v) => v.encode_into(enc),
            Self::Cell(v) => v.encode_into(enc),
            Self::Cells(v) => v.encode_into(enc),
            Self::Genome(v) => v.encode_into(enc),
            Self::Disassembly(v) => v.encode_into(enc),
            Self::Checkpoints(v) => v.encode_into(enc),
            Self::Checkpoint(v) => v.encode_into(enc),
            Self::Capabilities(v) => v.encode_into(enc),
            Self::TracePage(v) => v.encode_into(enc),
        }
    }

    fn decode_for(dec: &mut Decoder<'_>, message_type: u16) -> Result<Self, ProtocolError> {
        if let Ok(id) = CommandId::from_u16(message_type) {
            return match id {
                CommandId::Play | CommandId::Pause | CommandId::CancelStep => {
                    Ok(Self::Control(ControlStateV1::decode_from(dec)?))
                }
                CommandId::Step => Ok(Self::Step(StepResultV1::decode_from(dec)?)),
                CommandId::SetSpeed => Ok(Self::Speed(SpeedResultV1::decode_from(dec)?)),
                CommandId::Save => Ok(Self::Job(JobStatusV1::decode_from(dec)?)),
                CommandId::Restore => Ok(Self::Restore(RestoreResultV1::decode_from(dec)?)),
                CommandId::Fork => Ok(Self::Fork(ForkResultV1::decode_from(dec)?)),
                CommandId::SubscribeFrames => Ok(Self::FrameSubscription(
                    FrameSubscriptionV1::decode_from(dec)?,
                )),
                CommandId::RequestKeyframe => {
                    Ok(Self::Keyframe(KeyframeResultV1::decode_from(dec)?))
                }
                CommandId::SubscribeTrace => Ok(Self::TraceSubscription(
                    TraceSubscriptionV1::decode_from(dec)?,
                )),
                CommandId::SetBreakpoint => {
                    Ok(Self::Breakpoint(BreakpointResultV1::decode_from(dec)?))
                }
                CommandId::UnsubscribeTrace | CommandId::RemoveBreakpoint => {
                    Err(ProtocolError::InvalidPayload(format!(
                        "no result payload defined for message_type 0x{message_type:04x}"
                    )))
                }
            };
        }
        if let Ok(id) = QueryId::from_u16(message_type) {
            return match id {
                QueryId::GetWorldSummary => {
                    Ok(Self::WorldSummary(WorldSummaryV1::decode_from(dec)?))
                }
                QueryId::GetCell => Ok(Self::Cell(CellDetailsV1::decode_from(dec)?)),
                QueryId::GetCells => Ok(Self::Cells(CellPageResultV1::decode_from(dec)?)),
                QueryId::GetGenome => Ok(Self::Genome(GenomeResultV1::decode_from(dec)?)),
                QueryId::DisassembleGenome => {
                    Ok(Self::Disassembly(DisassemblyResultV1::decode_from(dec)?))
                }
                QueryId::GetCheckpoints => {
                    Ok(Self::Checkpoints(CheckpointListV1::decode_from(dec)?))
                }
                QueryId::GetCheckpoint => Ok(Self::Checkpoint(Box::new(
                    CheckpointSummaryV1::decode_from(dec)?,
                ))),
                QueryId::GetJob => Ok(Self::Job(JobStatusV1::decode_from(dec)?)),
                QueryId::GetCapabilities => {
                    Ok(Self::Capabilities(CapabilitiesV1::decode_from(dec)?))
                }
                QueryId::GetTrace => Ok(Self::TracePage(TracePageV1::decode_from(dec)?)),
            };
        }
        Err(ProtocolError::UnknownMessageType(message_type))
    }
}

/// Reply body: empty success, typed result or typed error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimReplyBodyV1 {
    Empty,
    Result(SimReplyResultV1),
    Error(SimErrorV1),
}

/// Simulation Gateway reply envelope v1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimReplyV1 {
    pub request_id: u128,
    pub message_type: u16,
    pub world_epoch: u64,
    pub branch_id: BranchId,
    pub revision: u64,
    pub status: SimStatus,
    pub accepted_at_tick: Option<u64>,
    pub applied_at_tick: Option<u64>,
    pub effective_from_tick: Option<u64>,
    pub body: SimReplyBodyV1,
}

impl SimReplyV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !is_known_message_type(self.message_type) {
            return Err(ProtocolError::UnknownMessageType(self.message_type));
        }
        match (&self.status, &self.body) {
            (SimStatus::Rejected | SimStatus::Failed, SimReplyBodyV1::Error(error)) => {
                error.validate()?;
            }
            (SimStatus::Rejected | SimStatus::Failed, _) => {
                return Err(ProtocolError::InvalidPayload(
                    "Rejected/Failed reply must carry an error body".to_owned(),
                ));
            }
            (_, SimReplyBodyV1::Error(_)) => {
                return Err(ProtocolError::InvalidPayload(
                    "error body requires Rejected or Failed status".to_owned(),
                ));
            }
            (_, SimReplyBodyV1::Result(result)) => {
                if !result.is_compatible_with(self.message_type) {
                    return Err(ProtocolError::InvalidPayload(format!(
                        "reply result is not compatible with message_type 0x{:04x}",
                        self.message_type
                    )));
                }
            }
            (_, SimReplyBodyV1::Empty) => {}
        }
        Ok(())
    }

    /// Canonical reply body bytes (without top-level `SimMessageV1` framing).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(128);
        self.encode_into(&mut enc)?;
        Ok(enc.into_bytes())
    }

    /// Decode standalone reply body bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u128(self.request_id);
        enc.write_u16(self.message_type);
        enc.write_u64(self.world_epoch);
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.revision);
        enc.write_u16(self.status.as_u16());
        write_option_u64(enc, self.accepted_at_tick);
        write_option_u64(enc, self.applied_at_tick);
        write_option_u64(enc, self.effective_from_tick);
        match &self.body {
            SimReplyBodyV1::Empty => enc.write_u8(0),
            SimReplyBodyV1::Result(result) => {
                enc.write_u8(1);
                result.encode_into(enc)?;
            }
            SimReplyBodyV1::Error(error) => {
                enc.write_u8(2);
                error.encode_into(enc)?;
            }
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let request_id = dec.read_u128()?;
        let message_type = dec.read_u16()?;
        if !is_known_message_type(message_type) {
            return Err(ProtocolError::UnknownMessageType(message_type));
        }
        let world_epoch = dec.read_u64()?;
        let branch_id = read_branch_id(dec)?;
        let revision = dec.read_u64()?;
        let status = SimStatus::from_u16(dec.read_u16()?)?;
        let accepted_at_tick = read_option_u64(dec)?;
        let applied_at_tick = read_option_u64(dec)?;
        let effective_from_tick = read_option_u64(dec)?;
        let body_tag = dec.read_u8()?;
        let body = match body_tag {
            0 => SimReplyBodyV1::Empty,
            1 => SimReplyBodyV1::Result(SimReplyResultV1::decode_for(dec, message_type)?),
            2 => SimReplyBodyV1::Error(SimErrorV1::decode_from(dec)?),
            other => {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "SimReplyBodyTag",
                    value: other as u64,
                });
            }
        };
        let value = Self {
            request_id,
            message_type,
            world_epoch,
            branch_id,
            revision,
            status,
            accepted_at_tick,
            applied_at_tick,
            effective_from_tick,
            body,
        };
        value.validate()?;
        Ok(value)
    }
}
