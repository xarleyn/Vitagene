//! Request envelope, commands, queries and command/query payload DTOs for the
//! Simulation Gateway protocol v1.
//!
//! Wire layout of a request envelope (strict positional, little-endian):
//! ```text
//! protocol_major: u16
//! protocol_minor: u16
//! request_id: u128
//! session_id: u128
//! world_id: 16 bytes
//! branch_id: 16 bytes
//! world_epoch: u64
//! revision: u64
//! expected_tick: option<u64>
//! expected_revision: option<u64>
//! message_type: u16            // CommandId or QueryId (permanent registry)
//! payload                      // typed by message_type
//! ```
//! `message_type` is derived from the typed command/query enum on encode and
//! dispatched to the matching payload decoder on decode. Unknown command or
//! query IDs are rejected with `ProtocolError::UnknownMessageType`; unknown
//! protocol major/minor versions with `ProtocolError::UnsupportedProtocolVersion`.

use crate::canonical::{Decoder, Encoder, validate_strictly_sorted_by};
use crate::dto::GenomeV1;
use crate::error::ProtocolError;
use crate::ids::{BranchId, CheckpointId, Digest, WorldId};
use crate::manifest::CheckpointReason;
use crate::sim::registry::{
    CommandId, FrameKindV1, QueryId, SIM_COMMAND_ID_END, SIM_COMMAND_ID_START,
    SIM_MAX_BRANCH_NAME_BYTES, SIM_MAX_CURSOR_BYTES, SIM_MAX_FRAME_RATE_HZ, SIM_MAX_LABEL_BYTES,
    SIM_MAX_PAGE_LIMIT, SIM_MAX_SNAPSHOT_TOKEN_BYTES, SIM_MAX_STEP_COUNT, SIM_MAX_TRACE_CELLS,
    SIM_MAX_TRACE_GENES, SIM_MAX_TRACE_RING_CAPACITY, SIM_PROTOCOL_MAJOR_V1, SIM_PROTOCOL_MINOR_V1,
    SIM_QUERY_ID_END, SIM_QUERY_ID_START,
};
use crate::sim::{
    read_branch_id, read_checkpoint_id, read_option_bytes, read_option_string, read_option_u64,
    read_world_id, validate_non_empty_str, validate_optional_non_empty_bytes,
    validate_optional_non_empty_str, write_option_bytes, write_option_string, write_option_u64,
};

macro_rules! u64_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
        pub struct $name(pub u64);

        impl $name {
            pub const fn new(value: u64) -> Self {
                Self(value)
            }

            pub const fn from_u64(value: u64) -> Self {
                Self(value)
            }

            pub const fn as_u64(self) -> u64 {
                self.0
            }
        }
    };
}

u64_id!(
    /// Stable identifier of an asynchronous gateway/persistence job.
    JobId
);
u64_id!(
    /// Identifier of a frame or trace subscription within a session.
    SubscriptionId
);
u64_id!(
    /// Identifier of a debugger breakpoint within a session.
    BreakpointId
);

/// Address of an immutable genome by ISA version and domain-separated genome
/// digest (`GenomeV1::genome_hash()`, domain `VGEG1`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GenomeRefV1 {
    pub isa_version: u32,
    pub digest: Digest,
}

impl GenomeRefV1 {
    pub const fn new(isa_version: u32, digest: Digest) -> Self {
        Self {
            isa_version,
            digest,
        }
    }

    /// Build a reference from a canonical [`GenomeV1`] payload.
    pub fn from_genome(genome: &GenomeV1) -> Self {
        Self {
            isa_version: genome.isa_version,
            digest: genome.genome_hash(),
        }
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u32(self.isa_version);
        enc.write_digest(&self.digest);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            isa_version: dec.read_u32()?,
            digest: dec.read_digest()?,
        })
    }
}

/// Binding of a query/reply to a committed snapshot (`epoch`/`revision` are
/// ephemeral gateway state, not persisted snapshot fields).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotRefV1 {
    pub world_epoch: u64,
    pub branch_id: BranchId,
    pub tick: u64,
    pub revision: u64,
    pub snapshot_token: Option<Vec<u8>>,
}

impl SnapshotRefV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_optional_non_empty_bytes(
            &self.snapshot_token,
            SIM_MAX_SNAPSHOT_TOKEN_BYTES,
            "snapshot_token",
        )
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.world_epoch);
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.tick);
        enc.write_u64(self.revision);
        write_option_bytes(
            enc,
            self.snapshot_token.as_deref(),
            SIM_MAX_SNAPSHOT_TOKEN_BYTES,
            "snapshot_token",
        )
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let world_epoch = dec.read_u64()?;
        let branch_id = read_branch_id(dec)?;
        let tick = dec.read_u64()?;
        let revision = dec.read_u64()?;
        let snapshot_token =
            read_option_bytes(dec, SIM_MAX_SNAPSHOT_TOKEN_BYTES, "snapshot_token")?;
        let value = Self {
            world_epoch,
            branch_id,
            tick,
            revision,
            snapshot_token,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Pagination request for list/range queries (`limit` in `1..=4096`, default
/// `256`; opaque cursor bound by the gateway to snapshot, sort, filters and
/// epoch).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRequestV1 {
    pub limit: u32,
    pub cursor: Option<Vec<u8>>,
}

impl Default for PageRequestV1 {
    fn default() -> Self {
        Self {
            limit: crate::sim::registry::SIM_DEFAULT_PAGE_LIMIT,
            cursor: None,
        }
    }
}

impl PageRequestV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_PAGE_LIMIT).contains(&self.limit) {
            return Err(ProtocolError::InvalidPayload(format!(
                "page limit {} out of range 1..={SIM_MAX_PAGE_LIMIT}",
                self.limit
            )));
        }
        validate_optional_non_empty_bytes(&self.cursor, SIM_MAX_CURSOR_BYTES, "cursor")
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u32(self.limit);
        write_option_bytes(enc, self.cursor.as_deref(), SIM_MAX_CURSOR_BYTES, "cursor")
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let limit = dec.read_u32()?;
        let cursor = read_option_bytes(dec, SIM_MAX_CURSOR_BYTES, "cursor")?;
        let value = Self { limit, cursor };
        value.validate()?;
        Ok(value)
    }
}

/// Inclusive Q16.16 world-space bounds for `GetCells` (min <= max per axis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellBoundsV1 {
    pub min_x_q16_16: i32,
    pub min_y_q16_16: i32,
    pub max_x_q16_16: i32,
    pub max_y_q16_16: i32,
}

impl CellBoundsV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.min_x_q16_16 > self.max_x_q16_16 || self.min_y_q16_16 > self.max_y_q16_16 {
            return Err(ProtocolError::InvalidPayload(
                "cell bounds require min <= max on both axes".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_i32(self.min_x_q16_16);
        enc.write_i32(self.min_y_q16_16);
        enc.write_i32(self.max_x_q16_16);
        enc.write_i32(self.max_y_q16_16);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            min_x_q16_16: dec.read_i32()?,
            min_y_q16_16: dec.read_i32()?,
            max_x_q16_16: dec.read_i32()?,
            max_y_q16_16: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Trace subscription filter. `cell_ids` has at most 16 entries and both ID
/// lists must be strictly ascending (canonical, duplicate-free).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceFilterV1 {
    pub cell_ids: Vec<u64>,
    pub gene_ids: Vec<u16>,
    pub opcode_mask: Option<u64>,
    pub only_faults: bool,
    pub include_registers: bool,
    pub include_memory_writes: bool,
    pub include_intents: bool,
}

impl TraceFilterV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.cell_ids.len() > SIM_MAX_TRACE_CELLS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace_filter.cell_ids",
                actual: self.cell_ids.len() as u64,
                limit: SIM_MAX_TRACE_CELLS as u64,
            });
        }
        validate_strictly_sorted_by(&self.cell_ids, |id| *id, "trace_filter.cell_ids")?;
        if self.gene_ids.len() > SIM_MAX_TRACE_GENES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace_filter.gene_ids",
                actual: self.gene_ids.len() as u64,
                limit: SIM_MAX_TRACE_GENES as u64,
            });
        }
        validate_strictly_sorted_by(&self.gene_ids, |id| *id, "trace_filter.gene_ids")?;
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_count_u32(
            self.cell_ids.len(),
            SIM_MAX_TRACE_CELLS,
            "trace_filter.cell_ids",
        )?;
        for id in &self.cell_ids {
            enc.write_u64(*id);
        }
        enc.write_count_u32(
            self.gene_ids.len(),
            SIM_MAX_TRACE_GENES,
            "trace_filter.gene_ids",
        )?;
        for id in &self.gene_ids {
            enc.write_u16(*id);
        }
        write_option_u64(enc, self.opcode_mask);
        enc.write_bool(self.only_faults);
        enc.write_bool(self.include_registers);
        enc.write_bool(self.include_memory_writes);
        enc.write_bool(self.include_intents);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let cell_count = dec.read_count_u32(SIM_MAX_TRACE_CELLS, "trace_filter.cell_ids")?;
        dec.ensure_remaining(cell_count.saturating_mul(8))?;
        let mut cell_ids = Vec::with_capacity(cell_count);
        for _ in 0..cell_count {
            cell_ids.push(dec.read_u64()?);
        }
        let gene_count = dec.read_count_u32(SIM_MAX_TRACE_GENES, "trace_filter.gene_ids")?;
        dec.ensure_remaining(gene_count.saturating_mul(2))?;
        let mut gene_ids = Vec::with_capacity(gene_count);
        for _ in 0..gene_count {
            gene_ids.push(dec.read_u16()?);
        }
        let opcode_mask = read_option_u64(dec)?;
        let only_faults = dec.read_bool()?;
        let include_registers = dec.read_bool()?;
        let include_memory_writes = dec.read_bool()?;
        let include_intents = dec.read_bool()?;
        let value = Self {
            cell_ids,
            gene_ids,
            opcode_mask,
            only_faults,
            include_registers,
            include_memory_writes,
            include_intents,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Typed breakpoint condition; stops the world only at a completed tick
/// boundary (no intra-instruction stepping in v1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakpointSpecV1 {
    GeneEntry { cell_id: u64, gene_index: u16 },
    Ip { cell_id: u64, ip: u32 },
    Opcode { cell_id: u64, opcode: u8 },
    RegisterChange { cell_id: u64, register_index: u8 },
    Fault { cell_id: u64 },
    IntentFormed { cell_id: u64 },
    DivisionOrDeath { cell_id: u64 },
}

impl BreakpointSpecV1 {
    pub const fn kind(&self) -> crate::sim::registry::BreakpointSpecKindV1 {
        use crate::sim::registry::BreakpointSpecKindV1 as Kind;
        match self {
            Self::GeneEntry { .. } => Kind::GeneEntry,
            Self::Ip { .. } => Kind::Ip,
            Self::Opcode { .. } => Kind::Opcode,
            Self::RegisterChange { .. } => Kind::RegisterChange,
            Self::Fault { .. } => Kind::Fault,
            Self::IntentFormed { .. } => Kind::IntentFormed,
            Self::DivisionOrDeath { .. } => Kind::DivisionOrDeath,
        }
    }

    pub const fn cell_id(&self) -> u64 {
        match self {
            Self::GeneEntry { cell_id, .. }
            | Self::Ip { cell_id, .. }
            | Self::Opcode { cell_id, .. }
            | Self::RegisterChange { cell_id, .. }
            | Self::Fault { cell_id }
            | Self::IntentFormed { cell_id }
            | Self::DivisionOrDeath { cell_id } => *cell_id,
        }
    }

    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u16(self.kind().as_u16());
        enc.write_u64(self.cell_id());
        match self {
            Self::GeneEntry { gene_index, .. } => enc.write_u16(*gene_index),
            Self::Ip { ip, .. } => enc.write_u32(*ip),
            Self::Opcode { opcode, .. } => enc.write_u8(*opcode),
            Self::RegisterChange { register_index, .. } => enc.write_u8(*register_index),
            Self::Fault { .. } | Self::IntentFormed { .. } | Self::DivisionOrDeath { .. } => {}
        }
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        use crate::sim::registry::BreakpointSpecKindV1 as Kind;
        let kind = Kind::from_u16(dec.read_u16()?)?;
        let cell_id = dec.read_u64()?;
        Ok(match kind {
            Kind::GeneEntry => Self::GeneEntry {
                cell_id,
                gene_index: dec.read_u16()?,
            },
            Kind::Ip => Self::Ip {
                cell_id,
                ip: dec.read_u32()?,
            },
            Kind::Opcode => Self::Opcode {
                cell_id,
                opcode: dec.read_u8()?,
            },
            Kind::RegisterChange => Self::RegisterChange {
                cell_id,
                register_index: dec.read_u8()?,
            },
            Kind::Fault => Self::Fault { cell_id },
            Kind::IntentFormed => Self::IntentFormed { cell_id },
            Kind::DivisionOrDeath => Self::DivisionOrDeath { cell_id },
        })
    }
}

// ---------------------------------------------------------------------------
// Command payloads
// ---------------------------------------------------------------------------

/// `Step { count }`: executes exactly `count` base ticks from `Paused` unless
/// stopped by breakpoint/cancel/error (`count` in `1..=1_000_000`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepCommandV1 {
    pub count: u32,
}

impl StepCommandV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_STEP_COUNT).contains(&self.count) {
            return Err(ProtocolError::InvalidPayload(format!(
                "step count {} out of range 1..={SIM_MAX_STEP_COUNT}",
                self.count
            )));
        }
        Ok(())
    }
}

/// `SetSpeed { numerator, denominator }`: changes only real-time scheduling,
/// never tick dt, phase order, budgets or RNG. Both fields must be non-zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetSpeedCommandV1 {
    pub numerator: u32,
    pub denominator: u32,
}

impl SetSpeedCommandV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.numerator == 0 || self.denominator == 0 {
            return Err(ProtocolError::InvalidPayload(
                "speed numerator and denominator must be non-zero".to_owned(),
            ));
        }
        Ok(())
    }
}

/// `Save { reason, label, pin }`: requests a checkpoint of the committed state
/// at the next tick boundary. `label`/`pin` are catalog metadata, not part of
/// the manifest or state hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveCommandV1 {
    pub reason: CheckpointReason,
    pub label: Option<String>,
    pub pin: bool,
}

impl SaveCommandV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_optional_non_empty_str(&self.label, SIM_MAX_LABEL_BYTES, "label")
    }
}

/// `Restore { checkpoint_id }`: atomically loads a checkpoint of the active
/// branch, bumps `world_epoch`, advances the monotonic session `revision` by
/// one for activation (never resetting it), and starts `Paused`.
/// A failed restore leaves the previous world valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreCommandV1 {
    pub checkpoint_id: CheckpointId,
}

/// `Fork { checkpoint_id, branch_name }`: creates a new branch at the given
/// checkpoint and activates it (branch switch bumps `world_epoch`, starts
/// `Paused`). The source branch is not modified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkCommandV1 {
    pub checkpoint_id: CheckpointId,
    pub branch_name: String,
}

impl ForkCommandV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_non_empty_str(&self.branch_name, SIM_MAX_BRANCH_NAME_BYTES, "branch_name")
    }
}

/// `SubscribeFrames { max_rate_hz, frame_kind }`: subscribes the session to
/// derived Full frames (`frame_kind` must be `Full`; rate in `1..=240`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubscribeFramesCommandV1 {
    pub max_rate_hz: u16,
    pub frame_kind: FrameKindV1,
}

impl SubscribeFramesCommandV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_FRAME_RATE_HZ).contains(&self.max_rate_hz) {
            return Err(ProtocolError::InvalidPayload(format!(
                "frame rate {} out of range 1..={SIM_MAX_FRAME_RATE_HZ}",
                self.max_rate_hz
            )));
        }
        Ok(())
    }
}

/// `RequestKeyframe { subscription_id }`: requests that the next frame
/// delivered on the subscription is a Full frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestKeyframeCommandV1 {
    pub subscription_id: SubscriptionId,
}

/// `SubscribeTrace { filter, capacity }`: trace filter with a per-subscription
/// ring buffer (`capacity` in `1..=262144`, default 16384).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscribeTraceCommandV1 {
    pub filter: TraceFilterV1,
    pub capacity: u32,
}

impl SubscribeTraceCommandV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.filter.validate()?;
        if !(1..=SIM_MAX_TRACE_RING_CAPACITY).contains(&self.capacity) {
            return Err(ProtocolError::InvalidPayload(format!(
                "trace capacity {} out of range 1..={SIM_MAX_TRACE_RING_CAPACITY}",
                self.capacity
            )));
        }
        Ok(())
    }
}

/// `UnsubscribeTrace { subscription_id }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnsubscribeTraceCommandV1 {
    pub subscription_id: SubscriptionId,
}

/// `SetBreakpoint { spec, enabled }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetBreakpointCommandV1 {
    pub spec: BreakpointSpecV1,
    pub enabled: bool,
}

/// `RemoveBreakpoint { breakpoint_id }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoveBreakpointCommandV1 {
    pub breakpoint_id: BreakpointId,
}

/// Typed command payload; the variant determines the wire `message_type`
/// ([`CommandId`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimCommandV1 {
    Play,
    Pause,
    Step(StepCommandV1),
    SetSpeed(SetSpeedCommandV1),
    CancelStep,
    Save(SaveCommandV1),
    Restore(RestoreCommandV1),
    Fork(ForkCommandV1),
    SubscribeFrames(SubscribeFramesCommandV1),
    RequestKeyframe(RequestKeyframeCommandV1),
    SubscribeTrace(SubscribeTraceCommandV1),
    UnsubscribeTrace(UnsubscribeTraceCommandV1),
    SetBreakpoint(SetBreakpointCommandV1),
    RemoveBreakpoint(RemoveBreakpointCommandV1),
}

impl SimCommandV1 {
    pub const fn id(&self) -> CommandId {
        match self {
            Self::Play => CommandId::Play,
            Self::Pause => CommandId::Pause,
            Self::Step(_) => CommandId::Step,
            Self::SetSpeed(_) => CommandId::SetSpeed,
            Self::CancelStep => CommandId::CancelStep,
            Self::Save(_) => CommandId::Save,
            Self::Restore(_) => CommandId::Restore,
            Self::Fork(_) => CommandId::Fork,
            Self::SubscribeFrames(_) => CommandId::SubscribeFrames,
            Self::RequestKeyframe(_) => CommandId::RequestKeyframe,
            Self::SubscribeTrace(_) => CommandId::SubscribeTrace,
            Self::UnsubscribeTrace(_) => CommandId::UnsubscribeTrace,
            Self::SetBreakpoint(_) => CommandId::SetBreakpoint,
            Self::RemoveBreakpoint(_) => CommandId::RemoveBreakpoint,
        }
    }

    fn encode_payload(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        match self {
            Self::Play | Self::Pause | Self::CancelStep => {}
            Self::Step(cmd) => {
                cmd.validate()?;
                enc.write_u32(cmd.count);
            }
            Self::SetSpeed(cmd) => {
                cmd.validate()?;
                enc.write_u32(cmd.numerator);
                enc.write_u32(cmd.denominator);
            }
            Self::Save(cmd) => {
                cmd.validate()?;
                enc.write_u16(cmd.reason.as_u16());
                write_option_string(enc, cmd.label.as_deref(), SIM_MAX_LABEL_BYTES, "label")?;
                enc.write_bool(cmd.pin);
            }
            Self::Restore(cmd) => {
                enc.write_digest(cmd.checkpoint_id.as_digest());
            }
            Self::Fork(cmd) => {
                cmd.validate()?;
                enc.write_digest(cmd.checkpoint_id.as_digest());
                enc.write_str_u32(&cmd.branch_name, SIM_MAX_BRANCH_NAME_BYTES, "branch_name")?;
            }
            Self::SubscribeFrames(cmd) => {
                cmd.validate()?;
                enc.write_u16(cmd.max_rate_hz);
                enc.write_u16(cmd.frame_kind.as_u16());
            }
            Self::RequestKeyframe(cmd) => {
                enc.write_u64(cmd.subscription_id.as_u64());
            }
            Self::SubscribeTrace(cmd) => {
                cmd.validate()?;
                cmd.filter.encode_into(enc)?;
                enc.write_u32(cmd.capacity);
            }
            Self::UnsubscribeTrace(cmd) => {
                enc.write_u64(cmd.subscription_id.as_u64());
            }
            Self::SetBreakpoint(cmd) => {
                cmd.spec.encode_into(enc);
                enc.write_bool(cmd.enabled);
            }
            Self::RemoveBreakpoint(cmd) => {
                enc.write_u64(cmd.breakpoint_id.as_u64());
            }
        }
        Ok(())
    }
}

fn decode_command_payload(
    dec: &mut Decoder<'_>,
    id: CommandId,
) -> Result<SimCommandV1, ProtocolError> {
    Ok(match id {
        CommandId::Play => SimCommandV1::Play,
        CommandId::Pause => SimCommandV1::Pause,
        CommandId::Step => {
            let cmd = StepCommandV1 {
                count: dec.read_u32()?,
            };
            cmd.validate()?;
            SimCommandV1::Step(cmd)
        }
        CommandId::SetSpeed => {
            let cmd = SetSpeedCommandV1 {
                numerator: dec.read_u32()?,
                denominator: dec.read_u32()?,
            };
            cmd.validate()?;
            SimCommandV1::SetSpeed(cmd)
        }
        CommandId::CancelStep => SimCommandV1::CancelStep,
        CommandId::Save => {
            let reason = CheckpointReason::from_u16(dec.read_u16()?)?;
            let label = read_option_string(dec, SIM_MAX_LABEL_BYTES, "label")?;
            let pin = dec.read_bool()?;
            let cmd = SaveCommandV1 { reason, label, pin };
            cmd.validate()?;
            SimCommandV1::Save(cmd)
        }
        CommandId::Restore => SimCommandV1::Restore(RestoreCommandV1 {
            checkpoint_id: read_checkpoint_id(dec)?,
        }),
        CommandId::Fork => {
            let checkpoint_id = read_checkpoint_id(dec)?;
            let branch_name = dec.read_string_u32(SIM_MAX_BRANCH_NAME_BYTES, "branch_name")?;
            let cmd = ForkCommandV1 {
                checkpoint_id,
                branch_name,
            };
            cmd.validate()?;
            SimCommandV1::Fork(cmd)
        }
        CommandId::SubscribeFrames => {
            let max_rate_hz = dec.read_u16()?;
            let frame_kind = FrameKindV1::from_u16(dec.read_u16()?)?;
            let cmd = SubscribeFramesCommandV1 {
                max_rate_hz,
                frame_kind,
            };
            cmd.validate()?;
            SimCommandV1::SubscribeFrames(cmd)
        }
        CommandId::RequestKeyframe => SimCommandV1::RequestKeyframe(RequestKeyframeCommandV1 {
            subscription_id: SubscriptionId(dec.read_u64()?),
        }),
        CommandId::SubscribeTrace => {
            let filter = TraceFilterV1::decode_from(dec)?;
            let capacity = dec.read_u32()?;
            let cmd = SubscribeTraceCommandV1 { filter, capacity };
            cmd.validate()?;
            SimCommandV1::SubscribeTrace(cmd)
        }
        CommandId::UnsubscribeTrace => SimCommandV1::UnsubscribeTrace(UnsubscribeTraceCommandV1 {
            subscription_id: SubscriptionId(dec.read_u64()?),
        }),
        CommandId::SetBreakpoint => {
            let spec = BreakpointSpecV1::decode_from(dec)?;
            let enabled = dec.read_bool()?;
            SimCommandV1::SetBreakpoint(SetBreakpointCommandV1 { spec, enabled })
        }
        CommandId::RemoveBreakpoint => SimCommandV1::RemoveBreakpoint(RemoveBreakpointCommandV1 {
            breakpoint_id: BreakpointId(dec.read_u64()?),
        }),
    })
}

// ---------------------------------------------------------------------------
// Query payloads
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetWorldSummaryQueryV1 {
    pub snapshot: SnapshotRefV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetCellQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub cell_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetCellsQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub bounds: Option<CellBoundsV1>,
    pub page: PageRequestV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetGenomeQueryV1 {
    pub genome: GenomeRefV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisassembleGenomeQueryV1 {
    pub genome: GenomeRefV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetCheckpointsQueryV1 {
    pub branch_id: BranchId,
    pub page: PageRequestV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetCheckpointQueryV1 {
    pub checkpoint_id: CheckpointId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GetJobQueryV1 {
    pub job_id: JobId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetTraceQueryV1 {
    pub subscription_id: SubscriptionId,
    pub page: PageRequestV1,
}

/// Typed query payload; the variant determines the wire `message_type`
/// ([`QueryId`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimQueryV1 {
    GetWorldSummary(GetWorldSummaryQueryV1),
    GetCell(GetCellQueryV1),
    GetCells(GetCellsQueryV1),
    GetGenome(GetGenomeQueryV1),
    DisassembleGenome(DisassembleGenomeQueryV1),
    GetCheckpoints(GetCheckpointsQueryV1),
    GetCheckpoint(GetCheckpointQueryV1),
    GetJob(GetJobQueryV1),
    GetCapabilities,
    GetTrace(GetTraceQueryV1),
}

impl SimQueryV1 {
    pub const fn id(&self) -> QueryId {
        match self {
            Self::GetWorldSummary(_) => QueryId::GetWorldSummary,
            Self::GetCell(_) => QueryId::GetCell,
            Self::GetCells(_) => QueryId::GetCells,
            Self::GetGenome(_) => QueryId::GetGenome,
            Self::DisassembleGenome(_) => QueryId::DisassembleGenome,
            Self::GetCheckpoints(_) => QueryId::GetCheckpoints,
            Self::GetCheckpoint(_) => QueryId::GetCheckpoint,
            Self::GetJob(_) => QueryId::GetJob,
            Self::GetCapabilities => QueryId::GetCapabilities,
            Self::GetTrace(_) => QueryId::GetTrace,
        }
    }

    fn encode_payload(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        match self {
            Self::GetWorldSummary(q) => q.snapshot.encode_into(enc)?,
            Self::GetCell(q) => {
                q.snapshot.encode_into(enc)?;
                enc.write_u64(q.cell_id);
            }
            Self::GetCells(q) => {
                q.snapshot.encode_into(enc)?;
                match q.bounds {
                    Some(bounds) => {
                        enc.write_option_tag(true);
                        bounds.encode_into(enc)?;
                    }
                    None => enc.write_option_tag(false),
                }
                q.page.encode_into(enc)?;
            }
            Self::GetGenome(q) => q.genome.encode_into(enc),
            Self::DisassembleGenome(q) => q.genome.encode_into(enc),
            Self::GetCheckpoints(q) => {
                enc.write_raw(q.branch_id.as_bytes());
                q.page.encode_into(enc)?;
            }
            Self::GetCheckpoint(q) => {
                enc.write_digest(q.checkpoint_id.as_digest());
            }
            Self::GetJob(q) => {
                enc.write_u64(q.job_id.as_u64());
            }
            Self::GetCapabilities => {}
            Self::GetTrace(q) => {
                enc.write_u64(q.subscription_id.as_u64());
                q.page.encode_into(enc)?;
            }
        }
        Ok(())
    }
}

fn decode_query_payload(dec: &mut Decoder<'_>, id: QueryId) -> Result<SimQueryV1, ProtocolError> {
    Ok(match id {
        QueryId::GetWorldSummary => SimQueryV1::GetWorldSummary(GetWorldSummaryQueryV1 {
            snapshot: SnapshotRefV1::decode_from(dec)?,
        }),
        QueryId::GetCell => {
            let snapshot = SnapshotRefV1::decode_from(dec)?;
            let cell_id = dec.read_u64()?;
            SimQueryV1::GetCell(GetCellQueryV1 { snapshot, cell_id })
        }
        QueryId::GetCells => {
            let snapshot = SnapshotRefV1::decode_from(dec)?;
            let bounds = if dec.read_option_tag()? {
                Some(CellBoundsV1::decode_from(dec)?)
            } else {
                None
            };
            let page = PageRequestV1::decode_from(dec)?;
            SimQueryV1::GetCells(GetCellsQueryV1 {
                snapshot,
                bounds,
                page,
            })
        }
        QueryId::GetGenome => SimQueryV1::GetGenome(GetGenomeQueryV1 {
            genome: GenomeRefV1::decode_from(dec)?,
        }),
        QueryId::DisassembleGenome => SimQueryV1::DisassembleGenome(DisassembleGenomeQueryV1 {
            genome: GenomeRefV1::decode_from(dec)?,
        }),
        QueryId::GetCheckpoints => {
            let branch_id = read_branch_id(dec)?;
            let page = PageRequestV1::decode_from(dec)?;
            SimQueryV1::GetCheckpoints(GetCheckpointsQueryV1 { branch_id, page })
        }
        QueryId::GetCheckpoint => SimQueryV1::GetCheckpoint(GetCheckpointQueryV1 {
            checkpoint_id: read_checkpoint_id(dec)?,
        }),
        QueryId::GetJob => SimQueryV1::GetJob(GetJobQueryV1 {
            job_id: JobId(dec.read_u64()?),
        }),
        QueryId::GetCapabilities => SimQueryV1::GetCapabilities,
        QueryId::GetTrace => {
            let subscription_id = SubscriptionId(dec.read_u64()?);
            let page = PageRequestV1::decode_from(dec)?;
            SimQueryV1::GetTrace(GetTraceQueryV1 {
                subscription_id,
                page,
            })
        }
    })
}

// ---------------------------------------------------------------------------
// Request envelope
// ---------------------------------------------------------------------------

/// Typed request message: either a command or a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimRequestMessageV1 {
    Command(SimCommandV1),
    Query(SimQueryV1),
}

impl SimRequestMessageV1 {
    /// Wire `message_type` (a [`CommandId`] or [`QueryId`] numeric code).
    pub const fn message_type(&self) -> u16 {
        match self {
            Self::Command(cmd) => cmd.id().as_u16(),
            Self::Query(query) => query.id().as_u16(),
        }
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        enc.write_u16(self.message_type());
        match self {
            Self::Command(cmd) => cmd.encode_payload(enc),
            Self::Query(query) => query.encode_payload(enc),
        }
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let message_type = dec.read_u16()?;
        if (SIM_COMMAND_ID_START..=SIM_COMMAND_ID_END).contains(&message_type) {
            let id = CommandId::from_u16(message_type)
                .map_err(|_| ProtocolError::UnknownMessageType(message_type))?;
            Ok(Self::Command(decode_command_payload(dec, id)?))
        } else if (SIM_QUERY_ID_START..=SIM_QUERY_ID_END).contains(&message_type) {
            let id = QueryId::from_u16(message_type)
                .map_err(|_| ProtocolError::UnknownMessageType(message_type))?;
            Ok(Self::Query(decode_query_payload(dec, id)?))
        } else {
            Err(ProtocolError::UnknownMessageType(message_type))
        }
    }
}

/// Simulation Gateway request envelope v1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimRequestV1 {
    pub protocol_major: u16,
    pub protocol_minor: u16,
    pub request_id: u128,
    pub session_id: u128,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub revision: u64,
    pub expected_tick: Option<u64>,
    pub expected_revision: Option<u64>,
    pub message: SimRequestMessageV1,
}

impl SimRequestV1 {
    /// Convenience constructor for a v1 command request.
    pub fn command(
        request_id: u128,
        session_id: u128,
        world_id: WorldId,
        branch_id: BranchId,
        world_epoch: u64,
        revision: u64,
        command: SimCommandV1,
    ) -> Self {
        Self {
            protocol_major: SIM_PROTOCOL_MAJOR_V1,
            protocol_minor: SIM_PROTOCOL_MINOR_V1,
            request_id,
            session_id,
            world_id,
            branch_id,
            world_epoch,
            revision,
            expected_tick: None,
            expected_revision: None,
            message: SimRequestMessageV1::Command(command),
        }
    }

    /// Convenience constructor for a v1 query request.
    pub fn query(
        request_id: u128,
        session_id: u128,
        world_id: WorldId,
        branch_id: BranchId,
        world_epoch: u64,
        revision: u64,
        query: SimQueryV1,
    ) -> Self {
        Self {
            protocol_major: SIM_PROTOCOL_MAJOR_V1,
            protocol_minor: SIM_PROTOCOL_MINOR_V1,
            request_id,
            session_id,
            world_id,
            branch_id,
            world_epoch,
            revision,
            expected_tick: None,
            expected_revision: None,
            message: SimRequestMessageV1::Query(query),
        }
    }

    /// Wire `message_type` of this request.
    pub const fn message_type(&self) -> u16 {
        self.message.message_type()
    }

    /// Canonical request body bytes (without the top-level `SimMessageV1`
    /// kind/schema framing).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(128);
        self.encode_into(&mut enc)?;
        Ok(enc.into_bytes())
    }

    /// Decode standalone request body bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        if self.protocol_major != SIM_PROTOCOL_MAJOR_V1
            || self.protocol_minor != SIM_PROTOCOL_MINOR_V1
        {
            return Err(ProtocolError::UnsupportedProtocolVersion {
                major: self.protocol_major,
                minor: self.protocol_minor,
            });
        }
        enc.write_u16(self.protocol_major);
        enc.write_u16(self.protocol_minor);
        enc.write_u128(self.request_id);
        enc.write_u128(self.session_id);
        enc.write_raw(self.world_id.as_bytes());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.world_epoch);
        enc.write_u64(self.revision);
        write_option_u64(enc, self.expected_tick);
        write_option_u64(enc, self.expected_revision);
        self.message.encode_into(enc)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let protocol_major = dec.read_u16()?;
        let protocol_minor = dec.read_u16()?;
        if protocol_major != SIM_PROTOCOL_MAJOR_V1 || protocol_minor != SIM_PROTOCOL_MINOR_V1 {
            return Err(ProtocolError::UnsupportedProtocolVersion {
                major: protocol_major,
                minor: protocol_minor,
            });
        }
        let request_id = dec.read_u128()?;
        let session_id = dec.read_u128()?;
        let world_id = read_world_id(dec)?;
        let branch_id = read_branch_id(dec)?;
        let world_epoch = dec.read_u64()?;
        let revision = dec.read_u64()?;
        let expected_tick = read_option_u64(dec)?;
        let expected_revision = read_option_u64(dec)?;
        let message = SimRequestMessageV1::decode_from(dec)?;
        Ok(Self {
            protocol_major,
            protocol_minor,
            request_id,
            session_id,
            world_id,
            branch_id,
            world_epoch,
            revision,
            expected_tick,
            expected_revision,
            message,
        })
    }
}
