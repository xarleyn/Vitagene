//! Observational and service events for the Simulation Gateway protocol v1.
//!
//! Event wire layout (strict positional, little-endian):
//! ```text
//! event_type: u16                 // EventType permanent registry
//! event_schema_version: u16       // SIM_EVENT_SCHEMA_VERSION_V1 = 1
//! world_id: 16 bytes
//! branch_id: 16 bytes
//! world_epoch: u64
//! tick: u64
//! sequence: u64
//! payload                         // typed by event_type
//! ```
//! Event identity is `(world_epoch, branch_id, tick, sequence)` with `u64`
//! `sequence` (consistent with `SchedulerStateV1.next_event_seq`). Events are
//! an observational session stream: they are not persisted as a durable log of
//! cell actions, and losses are signalled explicitly (`FrameGap`,
//! `TraceDropped`) with resynchronization via a full frame/snapshot.
//!
//! `EventType::Mutation` (`0x2003`) is registered in v1 but its payload
//! requires the additive `event_schema_version = 2` ([`MutationEventV2`]).
//! Decoding `Mutation` with the legacy schema version `1` still returns
//! `ProtocolError::UnsupportedMessageType`, preserving v1 bytes/semantics;
//! every other event keeps schema version `1` and byte-identical encoding.

use crate::canonical::{Decoder, Encoder, validate_strictly_sorted_by};
use crate::error::ProtocolError;
use crate::ids::{BranchId, CheckpointId, WorldId};
use crate::sim::registry::{
    EventType, SIM_EVENT_SCHEMA_VERSION_V1, SIM_EVENT_SCHEMA_VERSION_V2, SIM_MAX_DETAIL_BYTES,
    SIM_MAX_EVENT_BATCH, SIM_MAX_MUTATION_EVENT_PARENTS, SimErrorCode, SimState,
};
use crate::sim::reply::SimErrorV1;
use crate::sim::request::{BreakpointId, GenomeRefV1, JobId, SubscriptionId};
use crate::sim::{
    read_branch_id, read_checkpoint_id, read_option_u64, read_world_id, write_option_u64,
};

/// `StateChanged`: gateway lifecycle state transition (not a world mutation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateChangedEventV1 {
    pub state: SimState,
    pub revision: u64,
}

impl StateChangedEventV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u16(self.state.as_u16());
        enc.write_u64(self.revision);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            state: SimState::from_u16(dec.read_u16()?)?,
            revision: dec.read_u64()?,
        })
    }
}

/// `CellBorn`: a committed birth at a tick boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellBornEventV1 {
    pub cell_id: u64,
    pub parent_cell_id: Option<u64>,
    pub genome: GenomeRefV1,
    pub birth_depth: u32,
    pub x_q16_16: i32,
    pub y_q16_16: i32,
}

impl CellBornEventV1 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.parent_cell_id == Some(self.cell_id) {
            return Err(ProtocolError::InvalidPayload(
                "cell cannot be its own parent".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.cell_id);
        write_option_u64(enc, self.parent_cell_id);
        self.genome.encode_into(enc);
        enc.write_u32(self.birth_depth);
        enc.write_i32(self.x_q16_16);
        enc.write_i32(self.y_q16_16);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_id: dec.read_u64()?,
            parent_cell_id: read_option_u64(dec)?,
            genome: GenomeRefV1::decode_from(dec)?,
            birth_depth: dec.read_u32()?,
            x_q16_16: dec.read_i32()?,
            y_q16_16: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `CellDied`: a committed death; `cause_code` is a simulation-defined code
/// (`0` = unspecified), `returned_matter_raw` is raw Q16.16 matter units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellDiedEventV1 {
    pub cell_id: u64,
    pub cause_code: u16,
    pub age_ticks: u64,
    pub returned_matter_raw: u64,
}

impl CellDiedEventV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.cell_id);
        enc.write_u16(self.cause_code);
        enc.write_u64(self.age_ticks);
        enc.write_u64(self.returned_matter_raw);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            cell_id: dec.read_u64()?,
            cause_code: dec.read_u16()?,
            age_ticks: dec.read_u64()?,
            returned_matter_raw: dec.read_u64()?,
        })
    }
}

/// `BreakpointHit`: a breakpoint matched during a tick; reported at the next
/// completed tick boundary (`hit_tick` is the tick in which it matched).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BreakpointHitEventV1 {
    pub breakpoint_id: BreakpointId,
    pub cell_id: u64,
    pub gene_index: u16,
    pub ip: u32,
    pub hit_tick: u64,
}

impl BreakpointHitEventV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.breakpoint_id.as_u64());
        enc.write_u64(self.cell_id);
        enc.write_u16(self.gene_index);
        enc.write_u32(self.ip);
        enc.write_u64(self.hit_tick);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            breakpoint_id: BreakpointId(dec.read_u64()?),
            cell_id: dec.read_u64()?,
            gene_index: dec.read_u16()?,
            ip: dec.read_u32()?,
            hit_tick: dec.read_u64()?,
        })
    }
}

/// `CheckpointStarted`: asynchronous save job began writing/capturing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckpointStartedEventV1 {
    pub job_id: JobId,
    pub capture_tick: u64,
}

impl CheckpointStartedEventV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.job_id.as_u64());
        enc.write_u64(self.capture_tick);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            job_id: JobId(dec.read_u64()?),
            capture_tick: dec.read_u64()?,
        })
    }
}

/// `CheckpointCompleted`: save job committed; `captured_tick` is the tick of
/// the immutable captured state (may predate the event tick).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckpointCompletedEventV1 {
    pub job_id: JobId,
    pub checkpoint_id: CheckpointId,
    pub captured_tick: u64,
}

impl CheckpointCompletedEventV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.job_id.as_u64());
        enc.write_digest(self.checkpoint_id.as_digest());
        enc.write_u64(self.captured_tick);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            job_id: JobId(dec.read_u64()?),
            checkpoint_id: read_checkpoint_id(dec)?,
            captured_tick: dec.read_u64()?,
        })
    }
}

/// `CheckpointFailed`: save job failed; the previous world/head is unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointFailedEventV1 {
    pub job_id: JobId,
    pub error: SimErrorV1,
}

impl CheckpointFailedEventV1 {
    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        enc.write_u64(self.job_id.as_u64());
        self.error.encode_into(enc)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            job_id: JobId(dec.read_u64()?),
            error: SimErrorV1::decode_from(dec)?,
        })
    }
}

/// `TraceDropped`: a trace ring lost old entries (overflow);
/// `capacity` is reported by `SubscribeTrace`/`TracePageV1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceDroppedEventV1 {
    pub subscription_id: SubscriptionId,
    pub dropped_count: u64,
    pub oldest_available_sequence: u64,
}

impl TraceDroppedEventV1 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.dropped_count == 0 {
            return Err(ProtocolError::InvalidPayload(
                "TraceDropped requires dropped_count > 0".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.subscription_id.as_u64());
        enc.write_u64(self.dropped_count);
        enc.write_u64(self.oldest_available_sequence);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            subscription_id: SubscriptionId(dec.read_u64()?),
            dropped_count: dec.read_u64()?,
            oldest_available_sequence: dec.read_u64()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `SimulationError`: fatal or recoverable simulation error notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimulationErrorEventV1 {
    pub code: SimErrorCode,
    pub recoverable: bool,
    pub detail: String,
}

impl SimulationErrorEventV1 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.detail.len() > SIM_MAX_DETAIL_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "event.detail",
                actual: self.detail.len() as u64,
                limit: SIM_MAX_DETAIL_BYTES as u64,
            });
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.code.as_u16());
        enc.write_bool(self.recoverable);
        enc.write_str_u32(&self.detail, SIM_MAX_DETAIL_BYTES, "event.detail")
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            code: SimErrorCode::from_u16(dec.read_u16()?)?,
            recoverable: dec.read_bool()?,
            detail: dec.read_string_u32(SIM_MAX_DETAIL_BYTES, "event.detail")?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `FrameGap`: coalesced/dropped frames on a subscription; the next Full
/// frame restores visual state. `next_available_frame_id` must be greater
/// than `last_frame_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameGapEventV1 {
    pub subscription_id: SubscriptionId,
    pub last_frame_id: u64,
    pub next_available_frame_id: u64,
}

impl FrameGapEventV1 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.next_available_frame_id <= self.last_frame_id {
            return Err(ProtocolError::InvalidPayload(
                "FrameGap requires next_available_frame_id > last_frame_id".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.subscription_id.as_u64());
        enc.write_u64(self.last_frame_id);
        enc.write_u64(self.next_available_frame_id);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            subscription_id: SubscriptionId(dec.read_u64()?),
            last_frame_id: dec.read_u64()?,
            next_available_frame_id: dec.read_u64()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Kind of a mutation event (`MutationEventV2`, tags mirror the stable
/// declaration order of `vitagene_lineage::MutationKind::ALL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MutationKindV2 {
    Founder = 1,
    Root = 2,
    Point = 3,
    Substitution = 4,
    Insertion = 5,
    Deletion = 6,
    DuplicationGene = 7,
    DuplicationSegment = 8,
    Inversion = 9,
    Translocation = 10,
    Crossover = 11,
    Regulatory = 12,
    HorizontalTransfer = 13,
    GenomeDuplication = 14,
    UserInjection = 15,
}

impl MutationKindV2 {
    /// All mutation kinds in numeric tag order.
    pub const ALL: [Self; 15] = [
        Self::Founder,
        Self::Root,
        Self::Point,
        Self::Substitution,
        Self::Insertion,
        Self::Deletion,
        Self::DuplicationGene,
        Self::DuplicationSegment,
        Self::Inversion,
        Self::Translocation,
        Self::Crossover,
        Self::Regulatory,
        Self::HorizontalTransfer,
        Self::GenomeDuplication,
        Self::UserInjection,
    ];

    /// Numeric wire tag (permanent, never reused).
    pub const fn as_u16(self) -> u16 {
        self as u16
    }

    /// Stable name for diagnostics/spec tables.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Founder => "Founder",
            Self::Root => "Root",
            Self::Point => "Point",
            Self::Substitution => "Substitution",
            Self::Insertion => "Insertion",
            Self::Deletion => "Deletion",
            Self::DuplicationGene => "DuplicationGene",
            Self::DuplicationSegment => "DuplicationSegment",
            Self::Inversion => "Inversion",
            Self::Translocation => "Translocation",
            Self::Crossover => "Crossover",
            Self::Regulatory => "Regulatory",
            Self::HorizontalTransfer => "HorizontalTransfer",
            Self::GenomeDuplication => "GenomeDuplication",
            Self::UserInjection => "UserInjection",
        }
    }

    /// True for origin kinds that must not carry parent genomes.
    pub const fn is_origin(self) -> bool {
        matches!(self, Self::Founder | Self::Root | Self::UserInjection)
    }

    /// Resolve a numeric tag; unknown tags are a typed error.
    pub fn from_u16(value: u16) -> Result<Self, ProtocolError> {
        match value {
            1 => Ok(Self::Founder),
            2 => Ok(Self::Root),
            3 => Ok(Self::Point),
            4 => Ok(Self::Substitution),
            5 => Ok(Self::Insertion),
            6 => Ok(Self::Deletion),
            7 => Ok(Self::DuplicationGene),
            8 => Ok(Self::DuplicationSegment),
            9 => Ok(Self::Inversion),
            10 => Ok(Self::Translocation),
            11 => Ok(Self::Crossover),
            12 => Ok(Self::Regulatory),
            13 => Ok(Self::HorizontalTransfer),
            14 => Ok(Self::GenomeDuplication),
            15 => Ok(Self::UserInjection),
            other => Err(ProtocolError::InvalidEnumValue {
                name: "MutationKindV2",
                value: u64::from(other),
            }),
        }
    }
}

impl std::fmt::Display for MutationKindV2 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Additive mutation event payload (`event_schema_version = 2`, `event_type =
/// 0x2003`). Carries mutation kind, produced genome, vertical/provenance
/// parent genome references and cell/lineage identity. Observational only:
/// never persisted, not part of `state_hash`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutationEventV2 {
    /// Lineage event id of the committed mutation record.
    pub lineage_event_id: u64,
    /// Kind of mutation/provenance event.
    pub mutation_kind: MutationKindV2,
    /// Cell in which the change occurred (or that received the genome).
    pub cell_id: u64,
    /// Parent cell id when known (for example a division mutation); `None`
    /// when the lineage record does not identify it.
    pub parent_cell_id: Option<u64>,
    /// Produced/interned genome reference.
    pub genome: GenomeRefV1,
    /// Parent genome references (canonical strictly ascending, at most
    /// [`SIM_MAX_MUTATION_EVENT_PARENTS`]).
    pub parent_genomes: Vec<GenomeRefV1>,
    /// Lineage identifier supplied by the lineage graph.
    pub lineage_id: u64,
    /// Vertical birth depth of the produced genome.
    pub birth_depth: u32,
}

impl MutationEventV2 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.parent_cell_id == Some(self.cell_id) {
            return Err(ProtocolError::InvalidPayload(
                "mutation cell cannot be its own parent cell".to_owned(),
            ));
        }
        if self.genome.isa_version == 0 {
            return Err(ProtocolError::InvalidPayload(
                "mutation genome isa_version must be non-zero".to_owned(),
            ));
        }
        if self.parent_genomes.len() > SIM_MAX_MUTATION_EVENT_PARENTS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "mutation.parent_genomes",
                actual: self.parent_genomes.len() as u64,
                limit: SIM_MAX_MUTATION_EVENT_PARENTS as u64,
            });
        }
        if self.parent_genomes.iter().any(|g| g.isa_version == 0) {
            return Err(ProtocolError::InvalidPayload(
                "mutation parent genome isa_version must be non-zero".to_owned(),
            ));
        }
        if self.mutation_kind.is_origin() && !self.parent_genomes.is_empty() {
            return Err(ProtocolError::InvalidPayload(
                "origin mutation kind must not carry parent genomes".to_owned(),
            ));
        }
        validate_strictly_sorted_by(
            &self.parent_genomes,
            |genome| genome.clone(),
            "mutation.parent_genomes",
        )?;
        Ok(())
    }

    fn encode_payload(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.lineage_event_id);
        enc.write_u16(self.mutation_kind.as_u16());
        enc.write_u64(self.cell_id);
        write_option_u64(enc, self.parent_cell_id);
        self.genome.encode_into(enc);
        enc.write_count_u32(
            self.parent_genomes.len(),
            SIM_MAX_MUTATION_EVENT_PARENTS,
            "mutation.parent_genomes",
        )?;
        for parent in &self.parent_genomes {
            parent.encode_into(enc);
        }
        enc.write_u64(self.lineage_id);
        enc.write_u32(self.birth_depth);
        Ok(())
    }

    fn decode_payload(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let lineage_event_id = dec.read_u64()?;
        let mutation_kind = MutationKindV2::from_u16(dec.read_u16()?)?;
        let cell_id = dec.read_u64()?;
        let parent_cell_id = read_option_u64(dec)?;
        let genome = GenomeRefV1::decode_from(dec)?;
        let parent_count =
            dec.read_count_u32(SIM_MAX_MUTATION_EVENT_PARENTS, "mutation.parent_genomes")?;
        let mut parent_genomes = Vec::with_capacity(parent_count);
        for _ in 0..parent_count {
            parent_genomes.push(GenomeRefV1::decode_from(dec)?);
        }
        let lineage_id = dec.read_u64()?;
        let birth_depth = dec.read_u32()?;
        let value = Self {
            lineage_event_id,
            mutation_kind,
            cell_id,
            parent_cell_id,
            genome,
            parent_genomes,
            lineage_id,
            birth_depth,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Typed event payload; the variant determines `event_type`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimEventPayloadV1 {
    CellBorn(CellBornEventV1),
    CellDied(CellDiedEventV1),
    Mutation(MutationEventV2),
    BreakpointHit(BreakpointHitEventV1),
    CheckpointStarted(CheckpointStartedEventV1),
    CheckpointCompleted(CheckpointCompletedEventV1),
    CheckpointFailed(CheckpointFailedEventV1),
    TraceDropped(TraceDroppedEventV1),
    SimulationError(SimulationErrorEventV1),
    FrameGap(FrameGapEventV1),
    StateChanged(StateChangedEventV1),
}

impl SimEventPayloadV1 {
    pub const fn event_type(&self) -> EventType {
        match self {
            Self::CellBorn(_) => EventType::CellBorn,
            Self::CellDied(_) => EventType::CellDied,
            Self::Mutation(_) => EventType::Mutation,
            Self::BreakpointHit(_) => EventType::BreakpointHit,
            Self::CheckpointStarted(_) => EventType::CheckpointStarted,
            Self::CheckpointCompleted(_) => EventType::CheckpointCompleted,
            Self::CheckpointFailed(_) => EventType::CheckpointFailed,
            Self::TraceDropped(_) => EventType::TraceDropped,
            Self::SimulationError(_) => EventType::SimulationError,
            Self::FrameGap(_) => EventType::FrameGap,
            Self::StateChanged(_) => EventType::StateChanged,
        }
    }

    fn encode_payload(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        match self {
            Self::CellBorn(event) => event.encode_into(enc),
            Self::CellDied(event) => {
                event.encode_into(enc);
                Ok(())
            }
            Self::Mutation(event) => event.encode_payload(enc),
            Self::BreakpointHit(event) => {
                event.encode_into(enc);
                Ok(())
            }
            Self::CheckpointStarted(event) => {
                event.encode_into(enc);
                Ok(())
            }
            Self::CheckpointCompleted(event) => {
                event.encode_into(enc);
                Ok(())
            }
            Self::CheckpointFailed(event) => event.encode_into(enc),
            Self::TraceDropped(event) => event.encode_into(enc),
            Self::SimulationError(event) => event.encode_into(enc),
            Self::FrameGap(event) => event.encode_into(enc),
            Self::StateChanged(event) => {
                event.encode_into(enc);
                Ok(())
            }
        }
    }

    fn decode_payload(dec: &mut Decoder<'_>, event_type: EventType) -> Result<Self, ProtocolError> {
        Ok(match event_type {
            EventType::CellBorn => Self::CellBorn(CellBornEventV1::decode_from(dec)?),
            EventType::CellDied => Self::CellDied(CellDiedEventV1::decode_from(dec)?),
            EventType::Mutation => Self::Mutation(MutationEventV2::decode_payload(dec)?),
            EventType::BreakpointHit => {
                Self::BreakpointHit(BreakpointHitEventV1::decode_from(dec)?)
            }
            EventType::CheckpointStarted => {
                Self::CheckpointStarted(CheckpointStartedEventV1::decode_from(dec)?)
            }
            EventType::CheckpointCompleted => {
                Self::CheckpointCompleted(CheckpointCompletedEventV1::decode_from(dec)?)
            }
            EventType::CheckpointFailed => {
                Self::CheckpointFailed(CheckpointFailedEventV1::decode_from(dec)?)
            }
            EventType::TraceDropped => Self::TraceDropped(TraceDroppedEventV1::decode_from(dec)?),
            EventType::SimulationError => {
                Self::SimulationError(SimulationErrorEventV1::decode_from(dec)?)
            }
            EventType::FrameGap => Self::FrameGap(FrameGapEventV1::decode_from(dec)?),
            EventType::StateChanged => Self::StateChanged(StateChangedEventV1::decode_from(dec)?),
        })
    }
}

/// Canonical event identity: `(world_epoch, branch_id, tick, sequence)` with
/// `u64` sequence. `world_id` is context carried by [`SimEventV1`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SimEventIdentityV1 {
    pub world_epoch: u64,
    pub branch_id: BranchId,
    pub tick: u64,
    pub sequence: u64,
}

/// One simulation gateway event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimEventV1 {
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub tick: u64,
    pub sequence: u64,
    pub payload: SimEventPayloadV1,
}

impl SimEventV1 {
    pub const fn event_type(&self) -> EventType {
        self.payload.event_type()
    }

    pub const fn identity(&self) -> SimEventIdentityV1 {
        SimEventIdentityV1 {
            world_epoch: self.world_epoch,
            branch_id: self.branch_id,
            tick: self.tick,
            sequence: self.sequence,
        }
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        let schema_version = match &self.payload {
            SimEventPayloadV1::Mutation(_) => SIM_EVENT_SCHEMA_VERSION_V2,
            _ => SIM_EVENT_SCHEMA_VERSION_V1,
        };
        enc.write_u16(self.event_type().as_u16());
        enc.write_u16(schema_version);
        enc.write_raw(self.world_id.as_bytes());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.world_epoch);
        enc.write_u64(self.tick);
        enc.write_u64(self.sequence);
        self.payload.encode_payload(enc)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let event_type_raw = dec.read_u16()?;
        let schema_version = dec.read_u16()?;
        let event_type = EventType::from_u16(event_type_raw)
            .map_err(|_| ProtocolError::UnknownMessageType(event_type_raw))?;
        if event_type == EventType::Mutation {
            if schema_version == SIM_EVENT_SCHEMA_VERSION_V1 {
                return Err(ProtocolError::UnsupportedMessageType(event_type_raw));
            }
            if schema_version != SIM_EVENT_SCHEMA_VERSION_V2 {
                return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                    message: "sim.event",
                    version: schema_version,
                });
            }
        } else if schema_version != SIM_EVENT_SCHEMA_VERSION_V1 {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim.event",
                version: schema_version,
            });
        }
        let world_id = read_world_id(dec)?;
        let branch_id = read_branch_id(dec)?;
        let world_epoch = dec.read_u64()?;
        let tick = dec.read_u64()?;
        let sequence = dec.read_u64()?;
        let payload = SimEventPayloadV1::decode_payload(dec, event_type)?;
        Ok(Self {
            world_id,
            branch_id,
            world_epoch,
            tick,
            sequence,
            payload,
        })
    }
}

/// Ordered batch of events (strictly increasing by `(world_id, world_epoch,
/// branch_id, tick, sequence)`; max 1024 events).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimEventBatchV1 {
    pub events: Vec<SimEventV1>,
}

impl SimEventBatchV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.events.len() > SIM_MAX_EVENT_BATCH {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "events",
                actual: self.events.len() as u64,
                limit: SIM_MAX_EVENT_BATCH as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.events,
            |e| (e.world_id, e.world_epoch, e.branch_id, e.tick, e.sequence),
            "event batch",
        )
    }

    /// Canonical batch body bytes (without top-level `SimMessageV1` framing).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(64 + self.events.len() * 64);
        self.encode_into(&mut enc)?;
        Ok(enc.into_bytes())
    }

    /// Decode standalone batch body bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_count_u32(self.events.len(), SIM_MAX_EVENT_BATCH, "events")?;
        for event in &self.events {
            event.encode_into(enc)?;
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let count = dec.read_count_u32(SIM_MAX_EVENT_BATCH, "events")?;
        let min_bytes = count
            .checked_mul(60)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(min_bytes)?;
        let mut events = Vec::with_capacity(count);
        for _ in 0..count {
            events.push(SimEventV1::decode_from(dec)?);
        }
        let value = Self { events };
        value.validate()?;
        Ok(value)
    }
}
