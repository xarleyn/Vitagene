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
//!
//! Additive ephemeral VFX events (`0x200C..=0x2012`, ADR-0025) require
//! `event_schema_version = 3` (4 for direct energy transfers, ADR-0053).
//! Decoding them with another schema version is a
//! typed `UnsupportedMessageSchemaVersion`. Legacy events keep schema `1`,
//! `Mutation` keeps schema `2`, and all old byte encodings are unchanged.

use std::fmt;

use crate::canonical::{Decoder, Encoder, validate_strictly_sorted_by};
use crate::error::ProtocolError;
use crate::ids::{BranchId, CheckpointId, WorldId};
use crate::sim::registry::{
    EventType, SIM_EVENT_SCHEMA_VERSION_V1, SIM_EVENT_SCHEMA_VERSION_V2,
    SIM_EVENT_SCHEMA_VERSION_V3, SIM_EVENT_SCHEMA_VERSION_V4, SIM_MAX_DETAIL_BYTES,
    SIM_MAX_EVENT_BATCH, SIM_MAX_EVENT_SIGNAL_CHANNEL, SIM_MAX_EVENT_TRANSFER_SUBSTANCE,
    SIM_MAX_MUTATION_EVENT_PARENTS, SIM_TRANSFER_ENERGY, SimErrorCode, SimState,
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

/// Stable wire tag of a contact attack kind (`CellAttackEventV1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AttackKindV1 {
    Puncture = 1,
    Digest = 2,
}

impl AttackKindV1 {
    /// All attack kinds in numeric tag order.
    pub const ALL: [Self; 2] = [Self::Puncture, Self::Digest];

    /// Numeric wire tag (permanent, never reused).
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Stable name for diagnostics/spec tables.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Puncture => "Puncture",
            Self::Digest => "Digest",
        }
    }

    /// Resolve a numeric tag; unknown tags are a typed decode error.
    pub fn from_u8(value: u8) -> Result<Self, ProtocolError> {
        match value {
            1 => Ok(Self::Puncture),
            2 => Ok(Self::Digest),
            other => Err(ProtocolError::InvalidEnumValue {
                name: "AttackKindV1",
                value: u64::from(other),
            }),
        }
    }
}

impl fmt::Display for AttackKindV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Stable wire tag of a damage source kind (`CellDamageEventV1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DamageKindV1 {
    Contact = 1,
    Toxin = 2,
    Photo = 3,
    Thermal = 4,
    Other = 5,
}

impl DamageKindV1 {
    /// All damage kinds in numeric tag order.
    pub const ALL: [Self; 5] = [
        Self::Contact,
        Self::Toxin,
        Self::Photo,
        Self::Thermal,
        Self::Other,
    ];

    /// Numeric wire tag (permanent, never reused).
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Stable name for diagnostics/spec tables.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Contact => "Contact",
            Self::Toxin => "Toxin",
            Self::Photo => "Photo",
            Self::Thermal => "Thermal",
            Self::Other => "Other",
        }
    }

    /// Resolve a numeric tag; unknown tags are a typed decode error.
    pub fn from_u8(value: u8) -> Result<Self, ProtocolError> {
        match value {
            1 => Ok(Self::Contact),
            2 => Ok(Self::Toxin),
            3 => Ok(Self::Photo),
            4 => Ok(Self::Thermal),
            5 => Ok(Self::Other),
            other => Err(ProtocolError::InvalidEnumValue {
                name: "DamageKindV1",
                value: u64::from(other),
            }),
        }
    }
}

impl fmt::Display for DamageKindV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

fn validate_cell_id(value: u64, field: &'static str) -> Result<(), ProtocolError> {
    if value == 0 {
        return Err(ProtocolError::InvalidPayload(format!(
            "{field} must be non-zero"
        )));
    }
    Ok(())
}

fn validate_distinct_cells(
    source_cell: u64,
    target_cell: u64,
    source_field: &'static str,
    target_field: &'static str,
) -> Result<(), ProtocolError> {
    validate_cell_id(source_cell, source_field)?;
    validate_cell_id(target_cell, target_field)?;
    if source_cell == target_cell {
        return Err(ProtocolError::InvalidPayload(
            "source_cell and target_cell must differ".to_owned(),
        ));
    }
    Ok(())
}

fn validate_nonzero_bond(bond_id: u64) -> Result<(), ProtocolError> {
    if bond_id == 0 {
        return Err(ProtocolError::InvalidPayload(
            "bond_id must be non-zero".to_owned(),
        ));
    }
    Ok(())
}

fn validate_nonnegative(value: i32, field: &'static str) -> Result<(), ProtocolError> {
    if value < 0 {
        return Err(ProtocolError::InvalidPayload(format!(
            "{field} must be non-negative"
        )));
    }
    Ok(())
}

/// `CellAttack` (`0x200C`, event schema version 3): a committed contact
/// attack (`PUNCTURE` or `DIGEST`) with raw damage/transfer amounts and
/// rupture flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellAttackEventV1 {
    pub source_cell: u64,
    pub target_cell: u64,
    pub attack_kind: AttackKindV1,
    pub damage_applied_raw: i32,
    pub damage_mitigated_raw: i32,
    pub energy_received_raw: i32,
    pub biomass_raw: i32,
    pub membrane_raw: i32,
    pub ruptured: bool,
}

impl CellAttackEventV1 {
    fn validate(&self) -> Result<(), ProtocolError> {
        validate_distinct_cells(
            self.source_cell,
            self.target_cell,
            "cell_attack.source_cell",
            "cell_attack.target_cell",
        )?;
        validate_nonnegative(self.damage_applied_raw, "cell_attack.damage_applied_raw")?;
        validate_nonnegative(
            self.damage_mitigated_raw,
            "cell_attack.damage_mitigated_raw",
        )?;
        validate_nonnegative(self.energy_received_raw, "cell_attack.energy_received_raw")?;
        validate_nonnegative(self.biomass_raw, "cell_attack.biomass_raw")?;
        validate_nonnegative(self.membrane_raw, "cell_attack.membrane_raw")?;
        if self.attack_kind == AttackKindV1::Puncture
            && (self.energy_received_raw != 0 || self.biomass_raw != 0 || self.membrane_raw != 0)
        {
            return Err(ProtocolError::InvalidPayload(
                "puncture attack must not carry transferred matter/energy".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.source_cell);
        enc.write_u64(self.target_cell);
        enc.write_u8(self.attack_kind.as_u8());
        enc.write_i32(self.damage_applied_raw);
        enc.write_i32(self.damage_mitigated_raw);
        enc.write_i32(self.energy_received_raw);
        enc.write_i32(self.biomass_raw);
        enc.write_i32(self.membrane_raw);
        enc.write_bool(self.ruptured);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            source_cell: dec.read_u64()?,
            target_cell: dec.read_u64()?,
            attack_kind: AttackKindV1::from_u8(dec.read_u8()?)?,
            damage_applied_raw: dec.read_i32()?,
            damage_mitigated_raw: dec.read_i32()?,
            energy_received_raw: dec.read_i32()?,
            biomass_raw: dec.read_i32()?,
            membrane_raw: dec.read_i32()?,
            ruptured: dec.read_bool()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `CellDamage` (`0x200D`, event schema version 3): one damage-chain
/// observation with per-layer mitigation breakdown. Contact damage stays in
/// `CellAttack`; this payload covers non-contact sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellDamageEventV1 {
    pub target_cell: u64,
    pub damage_kind: DamageKindV1,
    pub requested_raw: i32,
    pub envelope_mitigated_raw: i32,
    pub pigment_mitigated_raw: i32,
    pub reinforcement_mitigated_raw: i32,
    pub applied_raw: i32,
}

impl CellDamageEventV1 {
    fn validate(&self) -> Result<(), ProtocolError> {
        validate_cell_id(self.target_cell, "cell_damage.target_cell")?;
        if self.requested_raw <= 0 {
            return Err(ProtocolError::InvalidPayload(
                "cell_damage.requested_raw must be positive".to_owned(),
            ));
        }
        validate_nonnegative(self.requested_raw, "cell_damage.requested_raw")?;
        validate_nonnegative(
            self.envelope_mitigated_raw,
            "cell_damage.envelope_mitigated_raw",
        )?;
        validate_nonnegative(
            self.pigment_mitigated_raw,
            "cell_damage.pigment_mitigated_raw",
        )?;
        validate_nonnegative(
            self.reinforcement_mitigated_raw,
            "cell_damage.reinforcement_mitigated_raw",
        )?;
        validate_nonnegative(self.applied_raw, "cell_damage.applied_raw")?;
        // `applied_raw` is clamped by remaining membrane integrity, so the
        // partition may leave an unapplied remainder after lethal damage; it
        // must never exceed the requested amount.
        let total = i64::from(self.envelope_mitigated_raw)
            + i64::from(self.pigment_mitigated_raw)
            + i64::from(self.reinforcement_mitigated_raw)
            + i64::from(self.applied_raw);
        if total > i64::from(self.requested_raw) {
            return Err(ProtocolError::InvalidPayload(
                "cell_damage mitigation + applied exceeds requested_raw".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.target_cell);
        enc.write_u8(self.damage_kind.as_u8());
        enc.write_i32(self.requested_raw);
        enc.write_i32(self.envelope_mitigated_raw);
        enc.write_i32(self.pigment_mitigated_raw);
        enc.write_i32(self.reinforcement_mitigated_raw);
        enc.write_i32(self.applied_raw);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            target_cell: dec.read_u64()?,
            damage_kind: DamageKindV1::from_u8(dec.read_u8()?)?,
            requested_raw: dec.read_i32()?,
            envelope_mitigated_raw: dec.read_i32()?,
            pigment_mitigated_raw: dec.read_i32()?,
            reinforcement_mitigated_raw: dec.read_i32()?,
            applied_raw: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One bonded transfer. V3 carries matter (channels 0..=5, q/65536),
/// v4 carries usable energy (channel 6, u/256).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellTransferEventV1 {
    pub source_cell: u64,
    pub target_cell: u64,
    pub bond_id: Option<u64>,
    pub substance: u8,
    pub amount_raw: u64,
}

impl CellTransferEventV1 {
    fn validate(&self) -> Result<(), ProtocolError> {
        validate_distinct_cells(
            self.source_cell,
            self.target_cell,
            "cell_transfer.source_cell",
            "cell_transfer.target_cell",
        )?;
        if let Some(bond_id) = self.bond_id {
            validate_nonzero_bond(bond_id)?;
        }
        if self.substance > SIM_MAX_EVENT_TRANSFER_SUBSTANCE {
            return Err(ProtocolError::InvalidPayload(
                "unknown cell_transfer.substance".to_owned(),
            ));
        }
        if self.amount_raw == 0 {
            return Err(ProtocolError::InvalidPayload(
                "cell_transfer.amount_raw must be positive".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.source_cell);
        enc.write_u64(self.target_cell);
        write_option_u64(enc, self.bond_id);
        enc.write_u8(self.substance);
        enc.write_u64(self.amount_raw);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            source_cell: dec.read_u64()?,
            target_cell: dec.read_u64()?,
            bond_id: read_option_u64(dec)?,
            substance: dec.read_u8()?,
            amount_raw: dec.read_u64()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `TransmissionImpulse` (`0x200F`, event schema version 3): a neural-like
/// impulse enqueued on a bond with real delivery tick and signed amplitude.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransmissionImpulseEventV1 {
    pub source_cell: u64,
    pub target_cell: u64,
    pub bond_id: u64,
    pub due_tick: u64,
    pub amplitude_raw: i64,
}

impl TransmissionImpulseEventV1 {
    fn validate(&self) -> Result<(), ProtocolError> {
        validate_distinct_cells(
            self.source_cell,
            self.target_cell,
            "transmission_impulse.source_cell",
            "transmission_impulse.target_cell",
        )?;
        validate_nonzero_bond(self.bond_id)?;
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.source_cell);
        enc.write_u64(self.target_cell);
        enc.write_u64(self.bond_id);
        enc.write_u64(self.due_tick);
        enc.write_i64(self.amplitude_raw);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            source_cell: dec.read_u64()?,
            target_cell: dec.read_u64()?,
            bond_id: dec.read_u64()?,
            due_tick: dec.read_u64()?,
            amplitude_raw: dec.read_i64()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `TransmissionFire` (`0x2010`, event schema version 3): postsynaptic
/// threshold firing of a junction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransmissionFireEventV1 {
    pub cell_id: u64,
    pub bond_id: u64,
    pub potential_before_raw: i32,
    pub threshold_raw: i32,
    pub potential_after_raw: i32,
}

impl TransmissionFireEventV1 {
    fn validate(&self) -> Result<(), ProtocolError> {
        validate_cell_id(self.cell_id, "transmission_fire.cell_id")?;
        validate_nonzero_bond(self.bond_id)?;
        if self.threshold_raw <= 0 {
            return Err(ProtocolError::InvalidPayload(
                "transmission_fire.threshold_raw must be positive".to_owned(),
            ));
        }
        if self.potential_before_raw < self.threshold_raw {
            return Err(ProtocolError::InvalidPayload(
                "transmission_fire.potential_before_raw must reach threshold".to_owned(),
            ));
        }
        if self.potential_after_raw < 0
            || i64::from(self.potential_after_raw)
                > i64::from(self.potential_before_raw) - i64::from(self.threshold_raw)
        {
            return Err(ProtocolError::InvalidPayload(
                "transmission_fire.potential_after_raw out of range".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.cell_id);
        enc.write_u64(self.bond_id);
        enc.write_i32(self.potential_before_raw);
        enc.write_i32(self.threshold_raw);
        enc.write_i32(self.potential_after_raw);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_id: dec.read_u64()?,
            bond_id: dec.read_u64()?,
            potential_before_raw: dec.read_i32()?,
            threshold_raw: dec.read_i32()?,
            potential_after_raw: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `TransmissionPlasticity` (`0x2011`, event schema version 3): one
/// activity-dependent junction weight update and charged energy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransmissionPlasticityEventV1 {
    pub cell_id: u64,
    pub bond_id: u64,
    pub old_weight_raw: i32,
    pub new_weight_raw: i32,
    pub strengthened: bool,
    pub energy_spent_raw: i64,
}

impl TransmissionPlasticityEventV1 {
    fn validate(&self) -> Result<(), ProtocolError> {
        validate_cell_id(self.cell_id, "transmission_plasticity.cell_id")?;
        validate_nonzero_bond(self.bond_id)?;
        if self.energy_spent_raw < 0 {
            return Err(ProtocolError::InvalidPayload(
                "transmission_plasticity.energy_spent_raw must be non-negative".to_owned(),
            ));
        }
        if self.new_weight_raw == self.old_weight_raw {
            return Err(ProtocolError::InvalidPayload(
                "transmission_plasticity weight must change".to_owned(),
            ));
        }
        if self.strengthened != (self.new_weight_raw > self.old_weight_raw) {
            return Err(ProtocolError::InvalidPayload(
                "transmission_plasticity.strengthened does not match weight delta".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.cell_id);
        enc.write_u64(self.bond_id);
        enc.write_i32(self.old_weight_raw);
        enc.write_i32(self.new_weight_raw);
        enc.write_bool(self.strengthened);
        enc.write_i64(self.energy_spent_raw);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_id: dec.read_u64()?,
            bond_id: dec.read_u64()?,
            old_weight_raw: dec.read_i32()?,
            new_weight_raw: dec.read_i32()?,
            strengthened: dec.read_bool()?,
            energy_spent_raw: dec.read_i64()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `SignalEmit` (`0x2012`, event schema version 3): broadcast signal written
/// to the signal field (`EMIT`), separate from bond-mediated neural impulses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignalEmitEventV1 {
    pub cell_id: u64,
    pub channel: u8,
    pub strength_raw: i32,
}

impl SignalEmitEventV1 {
    fn validate(&self) -> Result<(), ProtocolError> {
        validate_cell_id(self.cell_id, "signal_emit.cell_id")?;
        if self.channel > SIM_MAX_EVENT_SIGNAL_CHANNEL {
            return Err(ProtocolError::InvalidPayload(
                "signal_emit.channel is outside 0..=15".to_owned(),
            ));
        }
        if self.strength_raw <= 0 {
            return Err(ProtocolError::InvalidPayload(
                "signal_emit.strength_raw must be positive".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.cell_id);
        enc.write_u8(self.channel);
        enc.write_i32(self.strength_raw);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_id: dec.read_u64()?,
            channel: dec.read_u8()?,
            strength_raw: dec.read_i32()?,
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
    CellAttack(CellAttackEventV1),
    CellDamage(CellDamageEventV1),
    CellTransfer(CellTransferEventV1),
    TransmissionImpulse(TransmissionImpulseEventV1),
    TransmissionFire(TransmissionFireEventV1),
    TransmissionPlasticity(TransmissionPlasticityEventV1),
    SignalEmit(SignalEmitEventV1),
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
            Self::CellAttack(_) => EventType::CellAttack,
            Self::CellDamage(_) => EventType::CellDamage,
            Self::CellTransfer(_) => EventType::CellTransfer,
            Self::TransmissionImpulse(_) => EventType::TransmissionImpulse,
            Self::TransmissionFire(_) => EventType::TransmissionFire,
            Self::TransmissionPlasticity(_) => EventType::TransmissionPlasticity,
            Self::SignalEmit(_) => EventType::SignalEmit,
        }
    }

    const fn schema_version(&self) -> u16 {
        match self {
            Self::Mutation(_) => SIM_EVENT_SCHEMA_VERSION_V2,
            Self::CellTransfer(t) if t.substance == SIM_TRANSFER_ENERGY => {
                SIM_EVENT_SCHEMA_VERSION_V4
            }
            Self::CellAttack(_)
            | Self::CellDamage(_)
            | Self::CellTransfer(_)
            | Self::TransmissionImpulse(_)
            | Self::TransmissionFire(_)
            | Self::TransmissionPlasticity(_)
            | Self::SignalEmit(_) => SIM_EVENT_SCHEMA_VERSION_V3,
            _ => SIM_EVENT_SCHEMA_VERSION_V1,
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
            Self::CellAttack(event) => event.encode_into(enc),
            Self::CellDamage(event) => event.encode_into(enc),
            Self::CellTransfer(event) => event.encode_into(enc),
            Self::TransmissionImpulse(event) => event.encode_into(enc),
            Self::TransmissionFire(event) => event.encode_into(enc),
            Self::TransmissionPlasticity(event) => event.encode_into(enc),
            Self::SignalEmit(event) => event.encode_into(enc),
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
            EventType::CellAttack => Self::CellAttack(CellAttackEventV1::decode_from(dec)?),
            EventType::CellDamage => Self::CellDamage(CellDamageEventV1::decode_from(dec)?),
            EventType::CellTransfer => Self::CellTransfer(CellTransferEventV1::decode_from(dec)?),
            EventType::TransmissionImpulse => {
                Self::TransmissionImpulse(TransmissionImpulseEventV1::decode_from(dec)?)
            }
            EventType::TransmissionFire => {
                Self::TransmissionFire(TransmissionFireEventV1::decode_from(dec)?)
            }
            EventType::TransmissionPlasticity => {
                Self::TransmissionPlasticity(TransmissionPlasticityEventV1::decode_from(dec)?)
            }
            EventType::SignalEmit => Self::SignalEmit(SignalEmitEventV1::decode_from(dec)?),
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
        enc.write_u16(self.event_type().as_u16());
        enc.write_u16(self.payload.schema_version());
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
        let v3_event = matches!(
            event_type,
            EventType::CellAttack
                | EventType::CellDamage
                | EventType::CellTransfer
                | EventType::TransmissionImpulse
                | EventType::TransmissionFire
                | EventType::TransmissionPlasticity
                | EventType::SignalEmit
        );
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
        } else if v3_event {
            if schema_version != SIM_EVENT_SCHEMA_VERSION_V3
                && !(event_type == EventType::CellTransfer
                    && schema_version == SIM_EVENT_SCHEMA_VERSION_V4)
            {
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
        if payload.schema_version() != schema_version {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim.event",
                version: schema_version,
            });
        }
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
