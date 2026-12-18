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
//!   detector state, branch/world metadata and [`TraceEntryV2`];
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
// Versions, namespaces and limits
// ---------------------------------------------------------------------------

/// Protocol major version carried by [`SimV2QueryRequest`].
pub const SIM_V2_QUERY_PROTOCOL_MAJOR: u16 = 2;
/// Protocol minor version carried by [`SimV2QueryRequest`] (strict: additive
/// query/DTO round on top of v2.0 intervention extension).
pub const SIM_V2_QUERY_PROTOCOL_MINOR: u16 = 1;
/// Top-level [`SimV2QueryMessage`] framing schema version.
pub const SIM_V2_QUERY_MESSAGE_SCHEMA_VERSION: u16 = 1;
/// Embedded [`DetectorStateV1`] schema version.
pub const SIM_V2_QUERY_DETECTOR_STATE_SCHEMA_VERSION: u16 = 1;

/// First query ID implemented by this codec.
pub const SIM_V2_QUERY_ID_START: u16 = 0x4001;
/// Last query ID implemented by this codec.
pub const SIM_V2_QUERY_ID_V1_END: u16 = 0x4008;
/// Last query ID in the reserved query namespace.
pub const SIM_V2_QUERY_ID_END: u16 = 0x4FFF;
/// First result type ID implemented by this codec.
pub const SIM_V2_QUERY_RESULT_ID_START: u16 = 0x5001;
/// Last result type ID implemented by this codec.
pub const SIM_V2_QUERY_RESULT_ID_V1_END: u16 = 0x5008;
/// Last result type ID in the reserved result namespace.
pub const SIM_V2_QUERY_RESULT_ID_END: u16 = 0x5FFF;

/// Number of GeneVM registers in ISA v1 (`R0..R15`).
pub const SIM_V2_QUERY_REGISTER_COUNT: usize = 16;
/// GeneVM memory size in bytes (16 little-endian 32-bit words).
pub const SIM_V2_QUERY_MEMORY_BYTES: usize = 64;
/// Maximum genes per genome (VGEN v1).
pub const SIM_V2_QUERY_MAX_GENES: usize = 256;
/// Maximum canonical epigenome bitmask bytes (`ceil(256 / 8)`).
pub const SIM_V2_QUERY_MAX_EPIGENOME_BYTES: usize = SIM_V2_QUERY_MAX_GENES.div_ceil(8);
/// Maximum field tiles in one [`FieldTilesResultV1`].
pub const SIM_V2_QUERY_MAX_FIELD_TILES: usize = 256;
/// Maximum UTF-8 byte length of optional field units metadata.
pub const SIM_V2_QUERY_MAX_UNITS_BYTES: usize = 32;
/// Maximum cells in one [`OrganismViewV1`] page.
pub const SIM_V2_QUERY_MAX_ORGANISM_CELLS: usize = 4096;
/// Maximum lineage DAG nodes in one [`LineageViewV1`] page.
pub const SIM_V2_QUERY_MAX_LINEAGE_NODES: usize = 4096;
/// Maximum typed lineage events in one [`LineageViewV1`] page.
pub const SIM_V2_QUERY_MAX_LINEAGE_EVENTS: usize = 4096;
/// Maximum analytics samples in one [`AnalyticsViewV1`].
pub const SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES: usize = 1024;
/// Maximum field totals attached to one analytics sample.
pub const SIM_V2_QUERY_MAX_ANALYTICS_FIELD_TOTALS: usize = 256;
/// Maximum milestone events in one [`MilestonesResultV1`] page.
pub const SIM_V2_QUERY_MAX_MILESTONE_EVENTS: usize = 1024;
/// Maximum coalesced reasons on one milestone event.
pub const SIM_V2_QUERY_MAX_MILESTONE_REASONS: usize = 32;
/// Maximum branches in one [`BranchesViewV1`] page.
pub const SIM_V2_QUERY_MAX_BRANCHES: usize = 1024;
/// Maximum entries in one detector state map (lineage high-water,
/// thresholds, streaks).
pub const SIM_V2_QUERY_MAX_DETECTOR_ENTRIES: usize = 4096;
/// Maximum crash detector samples.
pub const SIM_V2_QUERY_MAX_CRASH_SAMPLES: usize = 4096;
/// Maximum emitted-lineage IDs in the new-lineage detector state.
pub const SIM_V2_QUERY_MAX_EMITTED_LINEAGES: usize = 65_536;
/// Maximum canonical byte length of any query message body.
pub const SIM_V2_QUERY_MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum field catalog entries attached to [`FieldTilesResultV1`].
pub const SIM_V2_QUERY_MAX_FIELD_CATALOG: usize = 256;
/// Maximum scenario identifier bytes in world metadata.
pub const SIM_V2_QUERY_MAX_SCENARIO_ID_BYTES: usize = 128;
/// Maximum determinism profile bytes in world metadata.
pub const SIM_V2_QUERY_MAX_DETERMINISM_PROFILE_BYTES: usize = 128;
/// GeneVM CMP flag mask: bit 0 `eq`, bit 1 `lt`, bit 2 `gt`.
pub const SIM_V2_QUERY_FLAG_MASK: u8 = 0x07;
/// Flag bit for `CMP eq`.
pub const SIM_V2_QUERY_FLAG_EQ: u8 = 0x01;
/// Flag bit for `CMP lt`.
pub const SIM_V2_QUERY_FLAG_LT: u8 = 0x02;
/// Flag bit for `CMP gt`.
pub const SIM_V2_QUERY_FLAG_GT: u8 = 0x04;

// ---------------------------------------------------------------------------
// Permanent v2 query registries
// ---------------------------------------------------------------------------

macro_rules! v2_query_u16_registry {
    (
        $(#[$enum_meta:meta])*
        pub enum $name:ident {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident = $value:literal
            ),+ $(,)?
        }
    ) => {
        $(#[$enum_meta])*
        #[repr(u16)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            $(
                $(#[$variant_meta])*
                $variant = $value,
            )+
        }

        impl $name {
            /// All defined values of this registry.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// Numeric wire/registry ID.
            pub const fn as_u16(self) -> u16 {
                self as u16
            }

            /// Permanent registry name for diagnostics/spec tables.
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => stringify!($variant),)+
                }
            }

            /// Resolve a numeric ID; unknown IDs are a typed decode error.
            pub fn from_u16(value: u16) -> Result<Self, ProtocolError> {
                match value {
                    $($value => Ok(Self::$variant),)+
                    other => Err(ProtocolError::InvalidEnumValue {
                        name: stringify!($name),
                        value: other as u64,
                    }),
                }
            }
        }

        impl TryFrom<u16> for $name {
            type Error = ProtocolError;

            fn try_from(value: u16) -> Result<Self, ProtocolError> {
                Self::from_u16(value)
            }
        }

        impl From<$name> for u16 {
            fn from(value: $name) -> Self {
                value.as_u16()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.name())
            }
        }
    };
}

v2_query_u16_registry! {
    /// Top-level framed message kinds for the v2 query namespace.
    ///
    /// Permanently disjoint from v1 [`crate::sim::SimMessageKindV1`]
    /// (`1..=4`) and from v2 intervention kinds (`0x0201`, `0x0202`).
    pub enum SimV2QueryMessageKind {
        Request = 0x0203,
        Reply = 0x0204,
    }
}

v2_query_u16_registry! {
    /// Read-only observation query IDs (`0x4001..=0x4FFF`;
    /// `0x4009..=0x4FFF` reserved, never reused).
    pub enum SimV2QueryId {
        GetCellVm = 0x4001,
        GetField = 0x4002,
        GetOrganism = 0x4003,
        GetLineage = 0x4004,
        GetAnalytics = 0x4005,
        GetMilestones = 0x4006,
        GetBranches = 0x4007,
        GetTraceV2 = 0x4008,
    }
}

v2_query_u16_registry! {
    /// Typed query result IDs (`0x5001..=0x5FFF`;
    /// `0x5009..=0x5FFF` reserved, never reused).
    pub enum SimV2QueryResultType {
        CellVm = 0x5001,
        FieldTiles = 0x5002,
        Organism = 0x5003,
        Lineage = 0x5004,
        Analytics = 0x5005,
        Milestones = 0x5006,
        Branches = 0x5007,
        TraceV2 = 0x5008,
    }
}

v2_query_u16_registry! {
    /// Typed GeneVM fault reasons (mirrors `FaultKind` in `vitagene-genevm`).
    pub enum SimV2VmFault {
        DivisionByZero = 1,
        UnknownOpcode = 2,
        InvalidAddress = 3,
        InvalidJump = 4,
        InvalidOperand = 5,
    }
}

v2_query_u16_registry! {
    /// Per-gene execution state within a tick (docs/13 §13.6).
    pub enum SimV2GeneState {
        Silenced = 1,
        PromoterFalse = 2,
        NotReached = 3,
        Executing = 4,
        Halted = 5,
        CutOff = 6,
    }
}

v2_query_u16_registry! {
    /// Why a gene's promoter/epigenome gate passed or failed.
    pub enum SimV2PromoterReason {
        AllConditionsSatisfied = 1,
        AnyConditionSatisfied = 2,
        NoConditions = 3,
        ConditionsUnsatisfied = 4,
        SilencedByEpigenome = 5,
        NotEvaluated = 6,
    }
}

v2_query_u16_registry! {
    /// All 21 `ActionIntent` kinds in ISA v1 / docs order.
    pub enum SimV2IntentKind {
        Move = 1,
        Rotate = 2,
        Thrust = 3,
        Absorb = 4,
        Synthesize = 5,
        Convert = 6,
        Emit = 7,
        Receive = 8,
        Attach = 9,
        Detach = 10,
        Transfer = 11,
        Replicate = 12,
        Divide = 13,
        Express = 14,
        Silence = 15,
        Repair = 16,
        Reinforce = 17,
        Digest = 18,
        Puncture = 19,
        Exchange = 20,
        Integrate = 21,
    }
}

v2_query_u16_registry! {
    /// Scalar field channels (mirrors `FieldChannel` in `vitagene-world`).
    pub enum SimV2FieldChannel {
        Light = 1,
        Nutrients = 2,
        Temperature = 3,
        Toxins = 4,
        Oxygen = 5,
        CarbonDioxide = 6,
        Signal = 7,
    }
}

v2_query_u16_registry! {
    /// Field display scale (mirrors `FieldScale` in `vitagene-render`).
    pub enum SimV2FieldScale {
        Absolute = 1,
        Relative = 2,
        Log = 3,
    }
}

v2_query_u16_registry! {
    /// Milestone detector categories (mirrors `MilestoneCategory` in
    /// `vitagene-analytics`).
    pub enum SimV2MilestoneCategory {
        Generation = 1,
        PopulationCrash = 2,
        Extinction = 3,
        Multicellular = 4,
        NewLineage = 5,
    }
}

v2_query_u16_registry! {
    /// Structured milestone reason kinds (mirrors `MilestoneReason` in
    /// `vitagene-analytics`).
    pub enum SimV2MilestoneReasonKind {
        GenerationThreshold = 1,
        PopulationCrash = 2,
        Extinction = 3,
        FirstStableMulticellularLineage = 4,
        NewLineage = 5,
    }
}

v2_query_u16_registry! {
    /// GeneVM tick stop reasons (mirrors `StopReason` in `vitagene-genevm`).
    pub enum SimV2StopReason {
        BudgetExhausted = 1,
        OutOfFuel = 2,
        AllGenesDone = 3,
        NoActiveGenes = 4,
        Breakpoint = 5,
    }
}

v2_query_u16_registry! {
    /// Typed lineage event tags for [`LineageEventPayloadV1`].
    pub enum SimV2LineageEventKind {
        Birth = 1,
        Division = 2,
        Death = 3,
        Mutation = 4,
        HorizontalTransfer = 5,
    }
}

v2_query_u16_registry! {
    /// World topology (mirrors `TopologyV1` in `crate::dto`).
    pub enum SimV2Topology {
        Toroidal = 1,
        Bounded = 2,
    }
}

impl SimV2QueryId {
    /// Typed result kind that may answer this query.
    pub const fn expected_result_type(self) -> SimV2QueryResultType {
        match self {
            Self::GetCellVm => SimV2QueryResultType::CellVm,
            Self::GetField => SimV2QueryResultType::FieldTiles,
            Self::GetOrganism => SimV2QueryResultType::Organism,
            Self::GetLineage => SimV2QueryResultType::Lineage,
            Self::GetAnalytics => SimV2QueryResultType::Analytics,
            Self::GetMilestones => SimV2QueryResultType::Milestones,
            Self::GetBranches => SimV2QueryResultType::Branches,
            Self::GetTraceV2 => SimV2QueryResultType::TraceV2,
        }
    }
}

impl SimV2QueryResultType {
    /// Query ID this result kind answers.
    pub const fn query_id(self) -> SimV2QueryId {
        match self {
            Self::CellVm => SimV2QueryId::GetCellVm,
            Self::FieldTiles => SimV2QueryId::GetField,
            Self::Organism => SimV2QueryId::GetOrganism,
            Self::Lineage => SimV2QueryId::GetLineage,
            Self::Analytics => SimV2QueryId::GetAnalytics,
            Self::Milestones => SimV2QueryId::GetMilestones,
            Self::Branches => SimV2QueryId::GetBranches,
            Self::TraceV2 => SimV2QueryId::GetTraceV2,
        }
    }
}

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

// ---------------------------------------------------------------------------
// Query payloads
// ---------------------------------------------------------------------------

/// Request for [`SimV2QueryId::GetCellVm`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetCellVmQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub cell_id: u64,
}

impl GetCellVmQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u64(self.cell_id);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            cell_id: dec.read_u64()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Inclusive chunk-coordinate range of one field/layer for [`SimV2QueryId::GetField`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldTileRangeV1 {
    pub field_id: u16,
    pub layer: u16,
    pub min_chunk_x: i32,
    pub min_chunk_y: i32,
    pub max_chunk_x: i32,
    pub max_chunk_y: i32,
}

impl FieldTileRangeV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.min_chunk_x > self.max_chunk_x || self.min_chunk_y > self.max_chunk_y {
            return Err(ProtocolError::InvalidPayload(
                "field tile range requires min <= max on both axes".to_owned(),
            ));
        }
        let width = i64::from(self.max_chunk_x) - i64::from(self.min_chunk_x) + 1;
        let height = i64::from(self.max_chunk_y) - i64::from(self.min_chunk_y) + 1;
        let count = width
            .checked_mul(height)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        if count <= 0 || count > SIM_V2_QUERY_MAX_FIELD_TILES as i64 {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "field.tile_count",
                actual: count.max(0) as u64,
                limit: SIM_V2_QUERY_MAX_FIELD_TILES as u64,
            });
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.field_id);
        enc.write_u16(self.layer);
        enc.write_i32(self.min_chunk_x);
        enc.write_i32(self.min_chunk_y);
        enc.write_i32(self.max_chunk_x);
        enc.write_i32(self.max_chunk_y);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            field_id: dec.read_u16()?,
            layer: dec.read_u16()?,
            min_chunk_x: dec.read_i32()?,
            min_chunk_y: dec.read_i32()?,
            max_chunk_x: dec.read_i32()?,
            max_chunk_y: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetField`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetFieldQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub range: FieldTileRangeV1,
    pub page: PageRequestV1,
}

impl GetFieldQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.range.validate()?;
        self.page.validate()
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        self.range.encode_into(enc)?;
        write_page_request(enc, &self.page)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            range: FieldTileRangeV1::decode_from(dec)?,
            page: read_page_request(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetOrganism`]. The organism is the connected
/// component that contains `anchor_cell_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetOrganismQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub anchor_cell_id: u64,
    pub page: PageRequestV1,
}

impl GetOrganismQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.page.validate()
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u64(self.anchor_cell_id);
        write_page_request(enc, &self.page)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            anchor_cell_id: dec.read_u64()?,
            page: read_page_request(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetLineage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetLineageQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub start_lineage_id: Option<u64>,
    pub include_events: bool,
    pub page: PageRequestV1,
}

impl GetLineageQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.page.validate()
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        write_option_u64(enc, self.start_lineage_id);
        enc.write_bool(self.include_events);
        write_page_request(enc, &self.page)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            start_lineage_id: read_option_u64(dec)?,
            include_events: dec.read_bool()?,
            page: read_page_request(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetAnalytics`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetAnalyticsQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub from_tick: u64,
    pub to_tick: u64,
    pub max_samples: u32,
}

impl GetAnalyticsQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.from_tick > self.to_tick {
            return Err(ProtocolError::InvalidPayload(
                "analytics window requires from_tick <= to_tick".to_owned(),
            ));
        }
        if !(1..=SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES as u32).contains(&self.max_samples) {
            return Err(ProtocolError::InvalidPayload(format!(
                "analytics max_samples {} out of range 1..={}",
                self.max_samples, SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES
            )));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u64(self.from_tick);
        enc.write_u64(self.to_tick);
        enc.write_u32(self.max_samples);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            from_tick: dec.read_u64()?,
            to_tick: dec.read_u64()?,
            max_samples: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetMilestones`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetMilestonesQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub include_detector_state: bool,
    pub page: PageRequestV1,
}

impl GetMilestonesQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.page.validate()
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_bool(self.include_detector_state);
        write_page_request(enc, &self.page)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            include_detector_state: dec.read_bool()?,
            page: read_page_request(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetBranches`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetBranchesQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub page: PageRequestV1,
}

impl GetBranchesQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.page.validate()
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        write_page_request(enc, &self.page)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            page: read_page_request(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetTraceV2`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetTraceV2QueryV1 {
    pub snapshot: SnapshotRefV1,
    pub subscription_id: SubscriptionId,
    pub page: PageRequestV1,
}

impl GetTraceV2QueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.page.validate()
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u64(self.subscription_id.as_u64());
        write_page_request(enc, &self.page)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            subscription_id: SubscriptionId(dec.read_u64()?),
            page: read_page_request(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Typed v2 query payload; the variant determines the wire `query_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimV2QueryPayloadV1 {
    GetCellVm(Box<GetCellVmQueryV1>),
    GetField(Box<GetFieldQueryV1>),
    GetOrganism(Box<GetOrganismQueryV1>),
    GetLineage(Box<GetLineageQueryV1>),
    GetAnalytics(Box<GetAnalyticsQueryV1>),
    GetMilestones(Box<GetMilestonesQueryV1>),
    GetBranches(Box<GetBranchesQueryV1>),
    GetTraceV2(Box<GetTraceV2QueryV1>),
}

impl SimV2QueryPayloadV1 {
    /// Permanent query ID of this payload.
    pub const fn query_id(&self) -> SimV2QueryId {
        match self {
            Self::GetCellVm(_) => SimV2QueryId::GetCellVm,
            Self::GetField(_) => SimV2QueryId::GetField,
            Self::GetOrganism(_) => SimV2QueryId::GetOrganism,
            Self::GetLineage(_) => SimV2QueryId::GetLineage,
            Self::GetAnalytics(_) => SimV2QueryId::GetAnalytics,
            Self::GetMilestones(_) => SimV2QueryId::GetMilestones,
            Self::GetBranches(_) => SimV2QueryId::GetBranches,
            Self::GetTraceV2(_) => SimV2QueryId::GetTraceV2,
        }
    }

    /// Snapshot binding carried by every query payload.
    pub fn snapshot(&self) -> &SnapshotRefV1 {
        match self {
            Self::GetCellVm(q) => &q.snapshot,
            Self::GetField(q) => &q.snapshot,
            Self::GetOrganism(q) => &q.snapshot,
            Self::GetLineage(q) => &q.snapshot,
            Self::GetAnalytics(q) => &q.snapshot,
            Self::GetMilestones(q) => &q.snapshot,
            Self::GetBranches(q) => &q.snapshot,
            Self::GetTraceV2(q) => &q.snapshot,
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::GetCellVm(q) => q.validate(),
            Self::GetField(q) => q.validate(),
            Self::GetOrganism(q) => q.validate(),
            Self::GetLineage(q) => q.validate(),
            Self::GetAnalytics(q) => q.validate(),
            Self::GetMilestones(q) => q.validate(),
            Self::GetBranches(q) => q.validate(),
            Self::GetTraceV2(q) => q.validate(),
        }
    }

    fn encode_payload(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        match self {
            Self::GetCellVm(q) => q.encode_into(enc),
            Self::GetField(q) => q.encode_into(enc),
            Self::GetOrganism(q) => q.encode_into(enc),
            Self::GetLineage(q) => q.encode_into(enc),
            Self::GetAnalytics(q) => q.encode_into(enc),
            Self::GetMilestones(q) => q.encode_into(enc),
            Self::GetBranches(q) => q.encode_into(enc),
            Self::GetTraceV2(q) => q.encode_into(enc),
        }
    }

    fn decode_payload(
        dec: &mut Decoder<'_>,
        query_id: SimV2QueryId,
    ) -> Result<Self, ProtocolError> {
        match query_id {
            SimV2QueryId::GetCellVm => Ok(Self::GetCellVm(Box::new(
                GetCellVmQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetField => {
                Ok(Self::GetField(Box::new(GetFieldQueryV1::decode_from(dec)?)))
            }
            SimV2QueryId::GetOrganism => Ok(Self::GetOrganism(Box::new(
                GetOrganismQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetLineage => Ok(Self::GetLineage(Box::new(
                GetLineageQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetAnalytics => Ok(Self::GetAnalytics(Box::new(
                GetAnalyticsQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetMilestones => Ok(Self::GetMilestones(Box::new(
                GetMilestonesQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetBranches => Ok(Self::GetBranches(Box::new(
                GetBranchesQueryV1::decode_from(dec)?,
            ))),
            SimV2QueryId::GetTraceV2 => Ok(Self::GetTraceV2(Box::new(
                GetTraceV2QueryV1::decode_from(dec)?,
            ))),
        }
    }
}

// ---------------------------------------------------------------------------
// Result DTOs: GetCellVm
// ---------------------------------------------------------------------------

/// Derived GeneVM state snapshot for one cell (`GetCellVm` result).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellVmViewV1 {
    pub snapshot: SnapshotRefV1,
    pub cell_id: u64,
    pub vm_tick: u64,
    pub ip: u32,
    pub active_gene: Option<u16>,
    pub halted: bool,
    pub stop_reason: Option<SimV2StopReason>,
    pub flags: u8,
    pub registers: Vec<i32>,
    pub memory: Vec<u8>,
    pub fuel_q16_16: u32,
    pub faults: u32,
    pub last_fault: Option<SimV2VmFault>,
    pub gene_count: u16,
    pub gene_states: Vec<SimV2GeneState>,
    pub promoter_reasons: Vec<SimV2PromoterReason>,
    pub epigenome: Vec<u8>,
}

impl CellVmViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.flags & !SIM_V2_QUERY_FLAG_MASK != 0 {
            return Err(ProtocolError::InvalidPayload(format!(
                "cell vm flags contain reserved bits: 0x{:02x}",
                self.flags
            )));
        }
        check_fixed_slice_len(
            &self.registers,
            SIM_V2_QUERY_REGISTER_COUNT,
            "cell_vm.registers",
        )?;
        check_fixed_slice_len(&self.memory, SIM_V2_QUERY_MEMORY_BYTES, "cell_vm.memory")?;
        let gene_count = usize::from(self.gene_count);
        if gene_count > SIM_V2_QUERY_MAX_GENES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "cell_vm.gene_count",
                actual: gene_count as u64,
                limit: SIM_V2_QUERY_MAX_GENES as u64,
            });
        }
        if let Some(gene) = self.active_gene
            && usize::from(gene) >= gene_count
        {
            return Err(ProtocolError::InvalidPayload(format!(
                "active_gene {gene} out of range for gene_count {gene_count}"
            )));
        }
        check_fixed_slice_len(&self.gene_states, gene_count, "cell_vm.gene_states")?;
        check_fixed_slice_len(
            &self.promoter_reasons,
            gene_count,
            "cell_vm.promoter_reasons",
        )?;
        let expected_epigenome = gene_count.div_ceil(8);
        check_fixed_slice_len(&self.epigenome, expected_epigenome, "cell_vm.epigenome")?;
        if let Some(&last) = self.epigenome.last() {
            let used_bits = gene_count % 8;
            if used_bits != 0 {
                let unused_mask = 0xFFu8 << used_bits;
                if last & unused_mask != 0 {
                    return Err(ProtocolError::InvalidPayload(
                        "cell_vm.epigenome has non-zero unused trailing bits".to_owned(),
                    ));
                }
            }
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u64(self.cell_id);
        enc.write_u64(self.vm_tick);
        enc.write_u32(self.ip);
        write_option_u16_enum(enc, self.active_gene);
        enc.write_bool(self.halted);
        write_option_u16_enum(enc, self.stop_reason);
        enc.write_u8(self.flags);
        check_fixed_slice_len(
            &self.registers,
            SIM_V2_QUERY_REGISTER_COUNT,
            "cell_vm.registers",
        )?;
        for &value in &self.registers {
            enc.write_i32(value);
        }
        enc.write_len_bytes_u32(&self.memory, SIM_V2_QUERY_MEMORY_BYTES, "cell_vm.memory")?;
        enc.write_u32(self.fuel_q16_16);
        enc.write_u32(self.faults);
        write_option_u16_enum(enc, self.last_fault);
        enc.write_u16(self.gene_count);
        enc.write_count_u32(
            self.gene_states.len(),
            SIM_V2_QUERY_MAX_GENES,
            "cell_vm.gene_states",
        )?;
        for state in &self.gene_states {
            enc.write_u16(state.as_u16());
        }
        enc.write_count_u32(
            self.promoter_reasons.len(),
            SIM_V2_QUERY_MAX_GENES,
            "cell_vm.promoter_reasons",
        )?;
        for reason in &self.promoter_reasons {
            enc.write_u16(reason.as_u16());
        }
        enc.write_len_bytes_u32(
            &self.epigenome,
            SIM_V2_QUERY_MAX_EPIGENOME_BYTES,
            "cell_vm.epigenome",
        )
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let cell_id = dec.read_u64()?;
        let vm_tick = dec.read_u64()?;
        let ip = dec.read_u32()?;
        let active_gene = read_option_u16(dec)?;
        let halted = dec.read_bool()?;
        let stop_reason = read_option_u16(dec)?
            .map(SimV2StopReason::from_u16)
            .transpose()?;
        let flags = dec.read_u8()?;
        checked_ensure_remaining(dec, SIM_V2_QUERY_REGISTER_COUNT, 4)?;
        let mut registers = Vec::with_capacity(SIM_V2_QUERY_REGISTER_COUNT);
        for _ in 0..SIM_V2_QUERY_REGISTER_COUNT {
            registers.push(dec.read_i32()?);
        }
        let memory = dec
            .read_len_bytes_u32(SIM_V2_QUERY_MEMORY_BYTES, "cell_vm.memory")?
            .to_vec();
        let fuel_q16_16 = dec.read_u32()?;
        let faults = dec.read_u32()?;
        let last_fault = read_option_u16(dec)?
            .map(SimV2VmFault::from_u16)
            .transpose()?;
        let gene_count = dec.read_u16()?;
        let state_count = dec.read_count_u32(SIM_V2_QUERY_MAX_GENES, "cell_vm.gene_states")?;
        checked_ensure_remaining(dec, state_count, 2)?;
        let mut gene_states = Vec::with_capacity(state_count);
        for _ in 0..state_count {
            gene_states.push(SimV2GeneState::from_u16(dec.read_u16()?)?);
        }
        let reason_count =
            dec.read_count_u32(SIM_V2_QUERY_MAX_GENES, "cell_vm.promoter_reasons")?;
        checked_ensure_remaining(dec, reason_count, 2)?;
        let mut promoter_reasons = Vec::with_capacity(reason_count);
        for _ in 0..reason_count {
            promoter_reasons.push(SimV2PromoterReason::from_u16(dec.read_u16()?)?);
        }
        let epigenome = dec
            .read_len_bytes_u32(SIM_V2_QUERY_MAX_EPIGENOME_BYTES, "cell_vm.epigenome")?
            .to_vec();
        let value = Self {
            snapshot,
            cell_id,
            vm_tick,
            ip,
            active_gene,
            halted,
            stop_reason,
            flags,
            registers,
            memory,
            fuel_q16_16,
            faults,
            last_fault,
            gene_count,
            gene_states,
            promoter_reasons,
            epigenome,
        };
        value.validate()?;
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// Result DTOs: GetField
// ---------------------------------------------------------------------------

/// Metadata catalog entry for one field/layer (`GetField` result).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldCatalogEntryV1 {
    pub field_id: u16,
    pub layer: u16,
    pub channel: SimV2FieldChannel,
    pub units: Option<String>,
    pub scale: SimV2FieldScale,
    pub derived: bool,
    pub opacity_q16_16: u32,
    pub range_min_q16_16: i32,
    pub range_max_q16_16: i32,
}

impl FieldCatalogEntryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_optional_text(&self.units, SIM_V2_QUERY_MAX_UNITS_BYTES, "field.units")?;
        if self.opacity_q16_16 > 65_536 {
            return Err(ProtocolError::InvalidPayload(format!(
                "field opacity {} out of Q16.16 range 0..=65536",
                self.opacity_q16_16
            )));
        }
        if self.range_min_q16_16 > self.range_max_q16_16 {
            return Err(ProtocolError::InvalidPayload(
                "field range requires min <= max".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.field_id);
        enc.write_u16(self.layer);
        enc.write_u16(self.channel.as_u16());
        write_optional_text(
            enc,
            &self.units,
            SIM_V2_QUERY_MAX_UNITS_BYTES,
            "field.units",
        )?;
        enc.write_u16(self.scale.as_u16());
        enc.write_bool(self.derived);
        enc.write_u32(self.opacity_q16_16);
        enc.write_i32(self.range_min_q16_16);
        enc.write_i32(self.range_max_q16_16);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            field_id: dec.read_u16()?,
            layer: dec.read_u16()?,
            channel: SimV2FieldChannel::from_u16(dec.read_u16()?)?,
            units: read_optional_text(dec, SIM_V2_QUERY_MAX_UNITS_BYTES, "field.units")?,
            scale: SimV2FieldScale::from_u16(dec.read_u16()?)?,
            derived: dec.read_bool()?,
            opacity_q16_16: dec.read_u32()?,
            range_min_q16_16: dec.read_i32()?,
            range_max_q16_16: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One 64×64 chunk tile of Q16.16 values in a `GetField` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldTileDataV1 {
    pub chunk_x: i32,
    pub chunk_y: i32,
    pub values_q16_16: Vec<i32>,
}

impl FieldTileDataV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        check_fixed_slice_len(
            &self.values_q16_16,
            FIELD_TILE_VALUES,
            "field_tile.values_q16_16",
        )
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_i32(self.chunk_x);
        enc.write_i32(self.chunk_y);
        for &value in &self.values_q16_16 {
            enc.write_i32(value);
        }
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let chunk_x = dec.read_i32()?;
        let chunk_y = dec.read_i32()?;
        checked_ensure_remaining(dec, FIELD_TILE_VALUES, 4)?;
        let mut values_q16_16 = Vec::with_capacity(FIELD_TILE_VALUES);
        for _ in 0..FIELD_TILE_VALUES {
            values_q16_16.push(dec.read_i32()?);
        }
        let value = Self {
            chunk_x,
            chunk_y,
            values_q16_16,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Paginated field tiles plus layer metadata/catalog (`GetField` result).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldTilesResultV1 {
    pub snapshot: SnapshotRefV1,
    pub field_id: u16,
    pub layer: u16,
    pub channel: SimV2FieldChannel,
    pub units: Option<String>,
    pub scale: SimV2FieldScale,
    pub derived: bool,
    pub opacity_q16_16: u32,
    pub range_min_q16_16: i32,
    pub range_max_q16_16: i32,
    pub tile_width: u16,
    pub tile_height: u16,
    pub tiles: Vec<FieldTileDataV1>,
    pub catalog: Vec<FieldCatalogEntryV1>,
    pub next_cursor: Option<Vec<u8>>,
}

impl FieldTilesResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        validate_optional_text(&self.units, SIM_V2_QUERY_MAX_UNITS_BYTES, "field.units")?;
        if self.opacity_q16_16 > 65_536 {
            return Err(ProtocolError::InvalidPayload(format!(
                "field opacity {} out of Q16.16 range 0..=65536",
                self.opacity_q16_16
            )));
        }
        if self.range_min_q16_16 > self.range_max_q16_16 {
            return Err(ProtocolError::InvalidPayload(
                "field range requires min <= max".to_owned(),
            ));
        }
        if usize::from(self.tile_width) != FIELD_TILE_WIDTH
            || usize::from(self.tile_height) != FIELD_TILE_HEIGHT
        {
            return Err(ProtocolError::InvalidPayload(format!(
                "field tile bounds {}x{} do not match {FIELD_TILE_WIDTH}x{FIELD_TILE_HEIGHT}",
                self.tile_width, self.tile_height
            )));
        }
        if self.tiles.len() > SIM_V2_QUERY_MAX_FIELD_TILES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "field.tiles",
                actual: self.tiles.len() as u64,
                limit: SIM_V2_QUERY_MAX_FIELD_TILES as u64,
            });
        }
        validate_strictly_sorted_by(&self.tiles, |t| (t.chunk_x, t.chunk_y), "field.tiles")?;
        for tile in &self.tiles {
            tile.validate()?;
        }
        if self.catalog.len() > SIM_V2_QUERY_MAX_FIELD_CATALOG {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "field.catalog",
                actual: self.catalog.len() as u64,
                limit: SIM_V2_QUERY_MAX_FIELD_CATALOG as u64,
            });
        }
        validate_strictly_sorted_by(&self.catalog, |e| (e.field_id, e.layer), "field.catalog")?;
        for entry in &self.catalog {
            entry.validate()?;
        }
        validate_optional_non_empty_bytes(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u16(self.field_id);
        enc.write_u16(self.layer);
        enc.write_u16(self.channel.as_u16());
        write_optional_text(
            enc,
            &self.units,
            SIM_V2_QUERY_MAX_UNITS_BYTES,
            "field.units",
        )?;
        enc.write_u16(self.scale.as_u16());
        enc.write_bool(self.derived);
        enc.write_u32(self.opacity_q16_16);
        enc.write_i32(self.range_min_q16_16);
        enc.write_i32(self.range_max_q16_16);
        enc.write_u16(self.tile_width);
        enc.write_u16(self.tile_height);
        enc.write_count_u32(
            self.tiles.len(),
            SIM_V2_QUERY_MAX_FIELD_TILES,
            "field.tiles",
        )?;
        for tile in &self.tiles {
            tile.encode_into(enc)?;
        }
        enc.write_count_u32(
            self.catalog.len(),
            SIM_V2_QUERY_MAX_FIELD_CATALOG,
            "field.catalog",
        )?;
        for entry in &self.catalog {
            entry.encode_into(enc)?;
        }
        write_option_cursor(enc, &self.next_cursor)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let field_id = dec.read_u16()?;
        let layer = dec.read_u16()?;
        let channel = SimV2FieldChannel::from_u16(dec.read_u16()?)?;
        let units = read_optional_text(dec, SIM_V2_QUERY_MAX_UNITS_BYTES, "field.units")?;
        let scale = SimV2FieldScale::from_u16(dec.read_u16()?)?;
        let derived = dec.read_bool()?;
        let opacity_q16_16 = dec.read_u32()?;
        let range_min_q16_16 = dec.read_i32()?;
        let range_max_q16_16 = dec.read_i32()?;
        let tile_width = dec.read_u16()?;
        let tile_height = dec.read_u16()?;
        let tile_count = dec.read_count_u32(SIM_V2_QUERY_MAX_FIELD_TILES, "field.tiles")?;
        let tile_min_bytes = FIELD_TILE_VALUES
            .checked_mul(4)
            .and_then(|n| n.checked_add(8))
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        checked_ensure_remaining(dec, tile_count, tile_min_bytes)?;
        let mut tiles = Vec::with_capacity(tile_count);
        for _ in 0..tile_count {
            tiles.push(FieldTileDataV1::decode_from(dec)?);
        }
        let catalog_count = dec.read_count_u32(SIM_V2_QUERY_MAX_FIELD_CATALOG, "field.catalog")?;
        checked_ensure_remaining(dec, catalog_count, 21)?;
        let mut catalog = Vec::with_capacity(catalog_count);
        for _ in 0..catalog_count {
            catalog.push(FieldCatalogEntryV1::decode_from(dec)?);
        }
        let next_cursor = read_option_cursor(dec)?;
        let value = Self {
            snapshot,
            field_id,
            layer,
            channel,
            units,
            scale,
            derived,
            opacity_q16_16,
            range_min_q16_16,
            range_max_q16_16,
            tile_width,
            tile_height,
            tiles,
            catalog,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// Result DTOs: GetOrganism
// ---------------------------------------------------------------------------

/// Derived connected-component view of an organism (`GetOrganism` result).
///
/// `organism_id` is the minimum live `cell_id` in the component (a stable,
/// deterministic handle; organisms are never stored as objects).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganismViewV1 {
    pub snapshot: SnapshotRefV1,
    pub anchor_cell_id: u64,
    pub organism_id: u64,
    pub component_cell_count: u32,
    pub cell_ids: Vec<u64>,
    pub next_cursor: Option<Vec<u8>>,
}

impl OrganismViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.cell_ids.is_empty() {
            return Err(ProtocolError::InvalidPayload(
                "organism page must contain at least one cell".to_owned(),
            ));
        }
        if self.cell_ids.len() > SIM_V2_QUERY_MAX_ORGANISM_CELLS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "organism.cell_ids",
                actual: self.cell_ids.len() as u64,
                limit: SIM_V2_QUERY_MAX_ORGANISM_CELLS as u64,
            });
        }
        validate_strictly_sorted_by(&self.cell_ids, |id| *id, "organism.cell_ids")?;
        if self.organism_id > self.anchor_cell_id {
            return Err(ProtocolError::InvalidPayload(
                "organism_id must not exceed anchor_cell_id".to_owned(),
            ));
        }
        if self.organism_id > self.cell_ids[0] {
            return Err(ProtocolError::InvalidPayload(
                "organism_id must not exceed the first cell_id".to_owned(),
            ));
        }
        if (self.component_cell_count as usize) < self.cell_ids.len() {
            return Err(ProtocolError::InvalidPayload(
                "component_cell_count must cover the returned page".to_owned(),
            ));
        }
        validate_optional_non_empty_bytes(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u64(self.anchor_cell_id);
        enc.write_u64(self.organism_id);
        enc.write_u32(self.component_cell_count);
        enc.write_count_u32(
            self.cell_ids.len(),
            SIM_V2_QUERY_MAX_ORGANISM_CELLS,
            "organism.cell_ids",
        )?;
        for &id in &self.cell_ids {
            enc.write_u64(id);
        }
        write_option_cursor(enc, &self.next_cursor)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let anchor_cell_id = dec.read_u64()?;
        let organism_id = dec.read_u64()?;
        let component_cell_count = dec.read_u32()?;
        let count = dec.read_count_u32(SIM_V2_QUERY_MAX_ORGANISM_CELLS, "organism.cell_ids")?;
        checked_ensure_remaining(dec, count, 8)?;
        let mut cell_ids = Vec::with_capacity(count);
        for _ in 0..count {
            cell_ids.push(dec.read_u64()?);
        }
        let next_cursor = read_option_cursor(dec)?;
        let value = Self {
            snapshot,
            anchor_cell_id,
            organism_id,
            component_cell_count,
            cell_ids,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// Result DTOs: GetLineage
// ---------------------------------------------------------------------------

/// One lineage DAG node (mirrors `LineageRecordV1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageNodeV1 {
    pub lineage_id: u64,
    pub parent_lineage_id: Option<u64>,
    pub birth_tick: u64,
    pub birth_depth: u32,
    pub genome_digest: Digest,
    pub mutation_count: u32,
}

impl LineageNodeV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.parent_lineage_id == Some(self.lineage_id) {
            return Err(ProtocolError::InvalidPayload(format!(
                "lineage {} cannot be its own parent",
                self.lineage_id
            )));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.lineage_id);
        write_option_u64(enc, self.parent_lineage_id);
        enc.write_u64(self.birth_tick);
        enc.write_u32(self.birth_depth);
        enc.write_digest(&self.genome_digest);
        enc.write_u32(self.mutation_count);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            lineage_id: dec.read_u64()?,
            parent_lineage_id: read_option_u64(dec)?,
            birth_tick: dec.read_u64()?,
            birth_depth: dec.read_u32()?,
            genome_digest: dec.read_digest()?,
            mutation_count: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Typed lineage DAG/event payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineageEventPayloadV1 {
    Birth {
        lineage_id: u64,
        cell_id: u64,
        parent_lineage_id: Option<u64>,
        genome: GenomeRefV1,
    },
    Division {
        parent_cell_id: u64,
        child_cell_id: u64,
        parent_lineage_id: u64,
        child_lineage_id: u64,
        genome: GenomeRefV1,
    },
    Death {
        lineage_id: u64,
        cell_id: u64,
    },
    Mutation {
        lineage_id: u64,
        cell_id: u64,
        from_genome: GenomeRefV1,
        to_genome: GenomeRefV1,
    },
    HorizontalTransfer {
        donor_lineage_id: u64,
        recipient_lineage_id: u64,
        recipient_cell_id: u64,
        genome: GenomeRefV1,
    },
}

impl LineageEventPayloadV1 {
    pub const fn kind(&self) -> SimV2LineageEventKind {
        match self {
            Self::Birth { .. } => SimV2LineageEventKind::Birth,
            Self::Division { .. } => SimV2LineageEventKind::Division,
            Self::Death { .. } => SimV2LineageEventKind::Death,
            Self::Mutation { .. } => SimV2LineageEventKind::Mutation,
            Self::HorizontalTransfer { .. } => SimV2LineageEventKind::HorizontalTransfer,
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if let Self::Mutation {
            from_genome,
            to_genome,
            ..
        } = self
            && from_genome == to_genome
        {
            return Err(ProtocolError::InvalidPayload(
                "lineage mutation requires distinct from_genome and to_genome".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.kind().as_u16());
        match self {
            Self::Birth {
                lineage_id,
                cell_id,
                parent_lineage_id,
                genome,
            } => {
                enc.write_u64(*lineage_id);
                enc.write_u64(*cell_id);
                write_option_u64(enc, *parent_lineage_id);
                genome.encode_into(enc);
            }
            Self::Division {
                parent_cell_id,
                child_cell_id,
                parent_lineage_id,
                child_lineage_id,
                genome,
            } => {
                enc.write_u64(*parent_cell_id);
                enc.write_u64(*child_cell_id);
                enc.write_u64(*parent_lineage_id);
                enc.write_u64(*child_lineage_id);
                genome.encode_into(enc);
            }
            Self::Death {
                lineage_id,
                cell_id,
            } => {
                enc.write_u64(*lineage_id);
                enc.write_u64(*cell_id);
            }
            Self::Mutation {
                lineage_id,
                cell_id,
                from_genome,
                to_genome,
            } => {
                enc.write_u64(*lineage_id);
                enc.write_u64(*cell_id);
                from_genome.encode_into(enc);
                to_genome.encode_into(enc);
            }
            Self::HorizontalTransfer {
                donor_lineage_id,
                recipient_lineage_id,
                recipient_cell_id,
                genome,
            } => {
                enc.write_u64(*donor_lineage_id);
                enc.write_u64(*recipient_lineage_id);
                enc.write_u64(*recipient_cell_id);
                genome.encode_into(enc);
            }
        }
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let kind_raw = dec.read_u16()?;
        let kind = SimV2LineageEventKind::from_u16(kind_raw)?;
        let payload = match kind {
            SimV2LineageEventKind::Birth => Self::Birth {
                lineage_id: dec.read_u64()?,
                cell_id: dec.read_u64()?,
                parent_lineage_id: read_option_u64(dec)?,
                genome: GenomeRefV1::decode_from(dec)?,
            },
            SimV2LineageEventKind::Division => Self::Division {
                parent_cell_id: dec.read_u64()?,
                child_cell_id: dec.read_u64()?,
                parent_lineage_id: dec.read_u64()?,
                child_lineage_id: dec.read_u64()?,
                genome: GenomeRefV1::decode_from(dec)?,
            },
            SimV2LineageEventKind::Death => Self::Death {
                lineage_id: dec.read_u64()?,
                cell_id: dec.read_u64()?,
            },
            SimV2LineageEventKind::Mutation => Self::Mutation {
                lineage_id: dec.read_u64()?,
                cell_id: dec.read_u64()?,
                from_genome: GenomeRefV1::decode_from(dec)?,
                to_genome: GenomeRefV1::decode_from(dec)?,
            },
            SimV2LineageEventKind::HorizontalTransfer => Self::HorizontalTransfer {
                donor_lineage_id: dec.read_u64()?,
                recipient_lineage_id: dec.read_u64()?,
                recipient_cell_id: dec.read_u64()?,
                genome: GenomeRefV1::decode_from(dec)?,
            },
        };
        payload.validate()?;
        Ok(payload)
    }
}

/// One typed lineage event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageEventV1 {
    pub sequence: u64,
    pub tick: u64,
    pub payload: LineageEventPayloadV1,
}

impl LineageEventV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.payload.validate()
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.sequence);
        enc.write_u64(self.tick);
        self.payload.encode_into(enc)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            sequence: dec.read_u64()?,
            tick: dec.read_u64()?,
            payload: LineageEventPayloadV1::decode_from(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Lineage DAG page and optional typed events (`GetLineage` result).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageViewV1 {
    pub snapshot: SnapshotRefV1,
    pub start_lineage_id: Option<u64>,
    pub nodes: Vec<LineageNodeV1>,
    pub events: Vec<LineageEventV1>,
    pub next_cursor: Option<Vec<u8>>,
}

fn validate_lineage_acyclic(nodes: &[LineageNodeV1]) -> Result<(), ProtocolError> {
    let parents: BTreeMap<u64, Option<u64>> = nodes
        .iter()
        .map(|node| (node.lineage_id, node.parent_lineage_id))
        .collect();
    let mut resolved: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();
    for node in nodes {
        if resolved.contains(&node.lineage_id) {
            continue;
        }
        let mut trail: Vec<u64> = Vec::new();
        let mut current = node.lineage_id;
        loop {
            if trail.contains(&current) {
                return Err(ProtocolError::InvalidPayload(
                    "lineage DAG contains a cycle".to_owned(),
                ));
            }
            if resolved.contains(&current) {
                break;
            }
            trail.push(current);
            match parents.get(&current).copied().flatten() {
                Some(parent) if parents.contains_key(&parent) => current = parent,
                _ => break,
            }
        }
        resolved.extend(trail);
    }
    Ok(())
}

impl LineageViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.nodes.len() > SIM_V2_QUERY_MAX_LINEAGE_NODES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "lineage.nodes",
                actual: self.nodes.len() as u64,
                limit: SIM_V2_QUERY_MAX_LINEAGE_NODES as u64,
            });
        }
        validate_strictly_sorted_by(&self.nodes, |n| n.lineage_id, "lineage.nodes")?;
        for node in &self.nodes {
            node.validate()?;
        }
        validate_lineage_acyclic(&self.nodes)?;
        if self.events.len() > SIM_V2_QUERY_MAX_LINEAGE_EVENTS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "lineage.events",
                actual: self.events.len() as u64,
                limit: SIM_V2_QUERY_MAX_LINEAGE_EVENTS as u64,
            });
        }
        validate_strictly_sorted_by(&self.events, |e| (e.tick, e.sequence), "lineage.events")?;
        for event in &self.events {
            event.validate()?;
        }
        validate_optional_non_empty_bytes(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        write_option_u64(enc, self.start_lineage_id);
        enc.write_count_u32(
            self.nodes.len(),
            SIM_V2_QUERY_MAX_LINEAGE_NODES,
            "lineage.nodes",
        )?;
        for node in &self.nodes {
            node.encode_into(enc)?;
        }
        enc.write_count_u32(
            self.events.len(),
            SIM_V2_QUERY_MAX_LINEAGE_EVENTS,
            "lineage.events",
        )?;
        for event in &self.events {
            event.encode_into(enc)?;
        }
        write_option_cursor(enc, &self.next_cursor)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let start_lineage_id = read_option_u64(dec)?;
        let node_count = dec.read_count_u32(SIM_V2_QUERY_MAX_LINEAGE_NODES, "lineage.nodes")?;
        checked_ensure_remaining(dec, node_count, 55)?;
        let mut nodes = Vec::with_capacity(node_count);
        for _ in 0..node_count {
            nodes.push(LineageNodeV1::decode_from(dec)?);
        }
        let event_count = dec.read_count_u32(SIM_V2_QUERY_MAX_LINEAGE_EVENTS, "lineage.events")?;
        checked_ensure_remaining(dec, event_count, 18)?;
        let mut events = Vec::with_capacity(event_count);
        for _ in 0..event_count {
            events.push(LineageEventV1::decode_from(dec)?);
        }
        let next_cursor = read_option_cursor(dec)?;
        let value = Self {
            snapshot,
            start_lineage_id,
            nodes,
            events,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// Result DTOs: GetAnalytics
// ---------------------------------------------------------------------------

/// Field total attached to one analytics sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnalyticsFieldTotalV1 {
    pub field_id: u16,
    pub total_q16_16: i32,
}

impl AnalyticsFieldTotalV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u16(self.field_id);
        enc.write_i32(self.total_q16_16);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            field_id: dec.read_u16()?,
            total_q16_16: dec.read_i32()?,
        })
    }
}

/// One derived population metrics sample (mirrors `MetricRow` in
/// `vitagene-analytics` plus field totals).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyticsSampleV1 {
    pub tick: u64,
    pub cell_count: u32,
    pub organism_count: u32,
    pub unique_genomes: u32,
    pub median_birth_depth_q16_16: Option<i32>,
    pub median_birth_depth_x2: Option<u64>,
    pub p95_birth_depth_q16_16: Option<i32>,
    pub max_birth_depth: Option<u32>,
    pub mean_energy_q16_16: Option<i32>,
    pub median_energy_q16_16: Option<i32>,
    pub mean_age_ticks: Option<u64>,
    pub diversity_q16_16: Option<i32>,
    pub gini_simpson_q16_16: Option<i32>,
    pub shannon_entropy_q16_16: Option<i32>,
    pub effective_genomes_q16_16: Option<i32>,
    pub largest_organism_size: Option<u32>,
    pub mean_organism_size_q16_16: Option<i32>,
    pub field_totals: Vec<AnalyticsFieldTotalV1>,
}

impl AnalyticsSampleV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.field_totals.len() > SIM_V2_QUERY_MAX_ANALYTICS_FIELD_TOTALS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "analytics.field_totals",
                actual: self.field_totals.len() as u64,
                limit: SIM_V2_QUERY_MAX_ANALYTICS_FIELD_TOTALS as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.field_totals,
            |total| total.field_id,
            "analytics.field_totals",
        )
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.tick);
        enc.write_u32(self.cell_count);
        enc.write_u32(self.organism_count);
        enc.write_u32(self.unique_genomes);
        write_option_i32(enc, self.median_birth_depth_q16_16);
        write_option_u64(enc, self.median_birth_depth_x2);
        write_option_i32(enc, self.p95_birth_depth_q16_16);
        write_option_u32(enc, self.max_birth_depth);
        write_option_i32(enc, self.mean_energy_q16_16);
        write_option_i32(enc, self.median_energy_q16_16);
        write_option_u64(enc, self.mean_age_ticks);
        write_option_i32(enc, self.diversity_q16_16);
        write_option_i32(enc, self.gini_simpson_q16_16);
        write_option_i32(enc, self.shannon_entropy_q16_16);
        write_option_i32(enc, self.effective_genomes_q16_16);
        write_option_u32(enc, self.largest_organism_size);
        write_option_i32(enc, self.mean_organism_size_q16_16);
        enc.write_count_u32(
            self.field_totals.len(),
            SIM_V2_QUERY_MAX_ANALYTICS_FIELD_TOTALS,
            "analytics.field_totals",
        )?;
        for total in &self.field_totals {
            total.encode_into(enc);
        }
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let tick = dec.read_u64()?;
        let cell_count = dec.read_u32()?;
        let organism_count = dec.read_u32()?;
        let unique_genomes = dec.read_u32()?;
        let median_birth_depth_q16_16 = read_option_i32(dec)?;
        let median_birth_depth_x2 = read_option_u64(dec)?;
        let p95_birth_depth_q16_16 = read_option_i32(dec)?;
        let max_birth_depth = read_option_u32(dec)?;
        let mean_energy_q16_16 = read_option_i32(dec)?;
        let median_energy_q16_16 = read_option_i32(dec)?;
        let mean_age_ticks = read_option_u64(dec)?;
        let diversity_q16_16 = read_option_i32(dec)?;
        let gini_simpson_q16_16 = read_option_i32(dec)?;
        let shannon_entropy_q16_16 = read_option_i32(dec)?;
        let effective_genomes_q16_16 = read_option_i32(dec)?;
        let largest_organism_size = read_option_u32(dec)?;
        let mean_organism_size_q16_16 = read_option_i32(dec)?;
        let total_count = dec.read_count_u32(
            SIM_V2_QUERY_MAX_ANALYTICS_FIELD_TOTALS,
            "analytics.field_totals",
        )?;
        checked_ensure_remaining(dec, total_count, 6)?;
        let mut field_totals = Vec::with_capacity(total_count);
        for _ in 0..total_count {
            field_totals.push(AnalyticsFieldTotalV1::decode_from(dec)?);
        }
        let value = Self {
            tick,
            cell_count,
            organism_count,
            unique_genomes,
            median_birth_depth_q16_16,
            median_birth_depth_x2,
            p95_birth_depth_q16_16,
            max_birth_depth,
            mean_energy_q16_16,
            median_energy_q16_16,
            mean_age_ticks,
            diversity_q16_16,
            gini_simpson_q16_16,
            shannon_entropy_q16_16,
            effective_genomes_q16_16,
            largest_organism_size,
            mean_organism_size_q16_16,
            field_totals,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Analytics time-series window (`GetAnalytics` result).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyticsViewV1 {
    pub snapshot: SnapshotRefV1,
    pub from_tick: u64,
    pub to_tick: u64,
    pub samples: Vec<AnalyticsSampleV1>,
    pub truncated: bool,
}

impl AnalyticsViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.from_tick > self.to_tick {
            return Err(ProtocolError::InvalidPayload(
                "analytics window requires from_tick <= to_tick".to_owned(),
            ));
        }
        if self.samples.len() > SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "analytics.samples",
                actual: self.samples.len() as u64,
                limit: SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES as u64,
            });
        }
        validate_strictly_sorted_by(&self.samples, |s| s.tick, "analytics.samples")?;
        for sample in &self.samples {
            if sample.tick < self.from_tick || sample.tick > self.to_tick {
                return Err(ProtocolError::InvalidPayload(format!(
                    "analytics sample tick {} outside window {}..={}",
                    sample.tick, self.from_tick, self.to_tick
                )));
            }
            if sample.tick > self.snapshot.tick {
                return Err(ProtocolError::InvalidPayload(format!(
                    "analytics sample tick {} exceeds snapshot tick {}",
                    sample.tick, self.snapshot.tick
                )));
            }
            sample.validate()?;
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u64(self.from_tick);
        enc.write_u64(self.to_tick);
        enc.write_count_u32(
            self.samples.len(),
            SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES,
            "analytics.samples",
        )?;
        for sample in &self.samples {
            sample.encode_into(enc)?;
        }
        enc.write_bool(self.truncated);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let from_tick = dec.read_u64()?;
        let to_tick = dec.read_u64()?;
        let count = dec.read_count_u32(SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES, "analytics.samples")?;
        checked_ensure_remaining(dec, count, 37)?;
        let mut samples = Vec::with_capacity(count);
        for _ in 0..count {
            samples.push(AnalyticsSampleV1::decode_from(dec)?);
        }
        let truncated = dec.read_bool()?;
        let value = Self {
            snapshot,
            from_tick,
            to_tick,
            samples,
            truncated,
        };
        value.validate()?;
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// Result DTOs: GetMilestones and canonical DetectorState
// ---------------------------------------------------------------------------

/// Typed milestone reason (mirrors `MilestoneReason` in `vitagene-analytics`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MilestoneReasonV1 {
    GenerationThreshold {
        threshold: u32,
        median_birth_depth_q16_16: i32,
        lineage_id: Option<u64>,
    },
    PopulationCrash {
        baseline: u32,
        population: u32,
        drop_percent: u32,
    },
    Extinction {
        last_population: u32,
    },
    FirstStableMulticellularLineage {
        organism_id: u64,
        cell_count: u32,
        sustained_ticks: u64,
        reproduced: bool,
    },
    NewLineage {
        lineage_id: u64,
        novelty_q16_16: i32,
        sustained_ticks: u64,
    },
}

impl MilestoneReasonV1 {
    pub const fn kind(&self) -> SimV2MilestoneReasonKind {
        match self {
            Self::GenerationThreshold { .. } => SimV2MilestoneReasonKind::GenerationThreshold,
            Self::PopulationCrash { .. } => SimV2MilestoneReasonKind::PopulationCrash,
            Self::Extinction { .. } => SimV2MilestoneReasonKind::Extinction,
            Self::FirstStableMulticellularLineage { .. } => {
                SimV2MilestoneReasonKind::FirstStableMulticellularLineage
            }
            Self::NewLineage { .. } => SimV2MilestoneReasonKind::NewLineage,
        }
    }

    pub const fn category(&self) -> SimV2MilestoneCategory {
        match self {
            Self::GenerationThreshold { .. } => SimV2MilestoneCategory::Generation,
            Self::PopulationCrash { .. } => SimV2MilestoneCategory::PopulationCrash,
            Self::Extinction { .. } => SimV2MilestoneCategory::Extinction,
            Self::FirstStableMulticellularLineage { .. } => SimV2MilestoneCategory::Multicellular,
            Self::NewLineage { .. } => SimV2MilestoneCategory::NewLineage,
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if let Self::PopulationCrash { drop_percent, .. } = self
            && *drop_percent > 100
        {
            return Err(ProtocolError::InvalidPayload(format!(
                "population crash drop_percent {drop_percent} exceeds 100"
            )));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.kind().as_u16());
        match self {
            Self::GenerationThreshold {
                threshold,
                median_birth_depth_q16_16,
                lineage_id,
            } => {
                enc.write_u32(*threshold);
                enc.write_i32(*median_birth_depth_q16_16);
                write_option_u64(enc, *lineage_id);
            }
            Self::PopulationCrash {
                baseline,
                population,
                drop_percent,
            } => {
                enc.write_u32(*baseline);
                enc.write_u32(*population);
                enc.write_u32(*drop_percent);
            }
            Self::Extinction { last_population } => {
                enc.write_u32(*last_population);
            }
            Self::FirstStableMulticellularLineage {
                organism_id,
                cell_count,
                sustained_ticks,
                reproduced,
            } => {
                enc.write_u64(*organism_id);
                enc.write_u32(*cell_count);
                enc.write_u64(*sustained_ticks);
                enc.write_bool(*reproduced);
            }
            Self::NewLineage {
                lineage_id,
                novelty_q16_16,
                sustained_ticks,
            } => {
                enc.write_u64(*lineage_id);
                enc.write_i32(*novelty_q16_16);
                enc.write_u64(*sustained_ticks);
            }
        }
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let kind = SimV2MilestoneReasonKind::from_u16(dec.read_u16()?)?;
        let reason = match kind {
            SimV2MilestoneReasonKind::GenerationThreshold => Self::GenerationThreshold {
                threshold: dec.read_u32()?,
                median_birth_depth_q16_16: dec.read_i32()?,
                lineage_id: read_option_u64(dec)?,
            },
            SimV2MilestoneReasonKind::PopulationCrash => Self::PopulationCrash {
                baseline: dec.read_u32()?,
                population: dec.read_u32()?,
                drop_percent: dec.read_u32()?,
            },
            SimV2MilestoneReasonKind::Extinction => Self::Extinction {
                last_population: dec.read_u32()?,
            },
            SimV2MilestoneReasonKind::FirstStableMulticellularLineage => {
                Self::FirstStableMulticellularLineage {
                    organism_id: dec.read_u64()?,
                    cell_count: dec.read_u32()?,
                    sustained_ticks: dec.read_u64()?,
                    reproduced: dec.read_bool()?,
                }
            }
            SimV2MilestoneReasonKind::NewLineage => Self::NewLineage {
                lineage_id: dec.read_u64()?,
                novelty_q16_16: dec.read_i32()?,
                sustained_ticks: dec.read_u64()?,
            },
        };
        reason.validate()?;
        Ok(reason)
    }
}

/// Metric context attached to a milestone event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MilestoneMetricsV1 {
    pub population: u32,
    pub baseline_population: Option<u32>,
    pub median_birth_depth_q16_16: Option<i32>,
    pub median_birth_depth_x2: Option<u64>,
    pub max_birth_depth: Option<u32>,
    pub generation_threshold: Option<u32>,
    pub organism_id: Option<u64>,
    pub organism_cell_count: Option<u32>,
    pub lineage_id: Option<u64>,
    pub lineage_distance_q16_16: Option<i32>,
    pub living_descendants: Option<u32>,
    pub vertical_transmissions: Option<u32>,
}

impl MilestoneMetricsV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u32(self.population);
        write_option_u32(enc, self.baseline_population);
        write_option_i32(enc, self.median_birth_depth_q16_16);
        write_option_u64(enc, self.median_birth_depth_x2);
        write_option_u32(enc, self.max_birth_depth);
        write_option_u32(enc, self.generation_threshold);
        write_option_u64(enc, self.organism_id);
        write_option_u32(enc, self.organism_cell_count);
        write_option_u64(enc, self.lineage_id);
        write_option_i32(enc, self.lineage_distance_q16_16);
        write_option_u32(enc, self.living_descendants);
        write_option_u32(enc, self.vertical_transmissions);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            population: dec.read_u32()?,
            baseline_population: read_option_u32(dec)?,
            median_birth_depth_q16_16: read_option_i32(dec)?,
            median_birth_depth_x2: read_option_u64(dec)?,
            max_birth_depth: read_option_u32(dec)?,
            generation_threshold: read_option_u32(dec)?,
            organism_id: read_option_u64(dec)?,
            organism_cell_count: read_option_u32(dec)?,
            lineage_id: read_option_u64(dec)?,
            lineage_distance_q16_16: read_option_i32(dec)?,
            living_descendants: read_option_u32(dec)?,
            vertical_transmissions: read_option_u32(dec)?,
        })
    }
}

/// One emitted milestone event with coalesced typed reasons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneEventV1 {
    pub sequence: u64,
    pub tick: u64,
    pub reasons: Vec<MilestoneReasonV1>,
    pub metrics: MilestoneMetricsV1,
}

impl MilestoneEventV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.reasons.is_empty() {
            return Err(ProtocolError::InvalidPayload(
                "milestone event must carry at least one reason".to_owned(),
            ));
        }
        if self.reasons.len() > SIM_V2_QUERY_MAX_MILESTONE_REASONS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "milestone.reasons",
                actual: self.reasons.len() as u64,
                limit: SIM_V2_QUERY_MAX_MILESTONE_REASONS as u64,
            });
        }
        for reason in &self.reasons {
            reason.validate()?;
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.sequence);
        enc.write_u64(self.tick);
        enc.write_count_u32(
            self.reasons.len(),
            SIM_V2_QUERY_MAX_MILESTONE_REASONS,
            "milestone.reasons",
        )?;
        for reason in &self.reasons {
            reason.encode_into(enc)?;
        }
        self.metrics.encode_into(enc);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let sequence = dec.read_u64()?;
        let tick = dec.read_u64()?;
        let count = dec.read_count_u32(SIM_V2_QUERY_MAX_MILESTONE_REASONS, "milestone.reasons")?;
        checked_ensure_remaining(dec, count, 6)?;
        let mut reasons = Vec::with_capacity(count);
        for _ in 0..count {
            reasons.push(MilestoneReasonV1::decode_from(dec)?);
        }
        checked_ensure_remaining(dec, 1, 15)?;
        let metrics = MilestoneMetricsV1::decode_from(dec)?;
        let value = Self {
            sequence,
            tick,
            reasons,
            metrics,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Lineage birth-depth high-water entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineageHighWaterV1 {
    pub lineage_id: u64,
    pub high_water_q16_16: i32,
}

impl LineageHighWaterV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.lineage_id);
        enc.write_i32(self.high_water_q16_16);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            lineage_id: dec.read_u64()?,
            high_water_q16_16: dec.read_i32()?,
        })
    }
}

/// Lineage threshold entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineageThresholdV1 {
    pub lineage_id: u64,
    pub threshold: u32,
}

impl LineageThresholdV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.lineage_id);
        enc.write_u32(self.threshold);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            lineage_id: dec.read_u64()?,
            threshold: dec.read_u32()?,
        })
    }
}

/// Canonical generation-detector state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationDetectorStateV1 {
    pub overall_high_water_q16_16: Option<i32>,
    pub overall_high_water_x2: Option<u64>,
    pub per_lineage_high_water: Vec<LineageHighWaterV1>,
    pub next_generation_threshold: u32,
    pub highest_threshold_emitted: u32,
    pub per_lineage_next_threshold: Vec<LineageThresholdV1>,
    pub per_lineage_highest_threshold_emitted: Vec<LineageThresholdV1>,
}

impl GenerationDetectorStateV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_detector_entries(
            &self.per_lineage_high_water,
            |entry| entry.lineage_id,
            "detector.generation.per_lineage_high_water",
        )?;
        validate_detector_entries(
            &self.per_lineage_next_threshold,
            |entry| entry.lineage_id,
            "detector.generation.per_lineage_next_threshold",
        )?;
        validate_detector_entries(
            &self.per_lineage_highest_threshold_emitted,
            |entry| entry.lineage_id,
            "detector.generation.per_lineage_highest_threshold_emitted",
        )
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        write_option_i32(enc, self.overall_high_water_q16_16);
        write_option_u64(enc, self.overall_high_water_x2);
        encode_detector_entries(
            enc,
            &self.per_lineage_high_water,
            "detector.generation.per_lineage_high_water",
            |entry, enc| {
                entry.encode_into(enc);
                Ok(())
            },
        )?;
        enc.write_u32(self.next_generation_threshold);
        enc.write_u32(self.highest_threshold_emitted);
        encode_detector_entries(
            enc,
            &self.per_lineage_next_threshold,
            "detector.generation.per_lineage_next_threshold",
            |entry, enc| {
                entry.encode_into(enc);
                Ok(())
            },
        )?;
        encode_detector_entries(
            enc,
            &self.per_lineage_highest_threshold_emitted,
            "detector.generation.per_lineage_highest_threshold_emitted",
            |entry, enc| {
                entry.encode_into(enc);
                Ok(())
            },
        )
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let overall_high_water_q16_16 = read_option_i32(dec)?;
        let overall_high_water_x2 = read_option_u64(dec)?;
        let per_lineage_high_water = decode_detector_entries(
            dec,
            "detector.generation.per_lineage_high_water",
            LineageHighWaterV1::decode_from,
        )?;
        let next_generation_threshold = dec.read_u32()?;
        let highest_threshold_emitted = dec.read_u32()?;
        let per_lineage_next_threshold = decode_detector_entries(
            dec,
            "detector.generation.per_lineage_next_threshold",
            LineageThresholdV1::decode_from,
        )?;
        let per_lineage_highest_threshold_emitted = decode_detector_entries(
            dec,
            "detector.generation.per_lineage_highest_threshold_emitted",
            LineageThresholdV1::decode_from,
        )?;
        let value = Self {
            overall_high_water_q16_16,
            overall_high_water_x2,
            per_lineage_high_water,
            next_generation_threshold,
            highest_threshold_emitted,
            per_lineage_next_threshold,
            per_lineage_highest_threshold_emitted,
        };
        value.validate()?;
        Ok(value)
    }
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

/// One crash-detector sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrashSampleV1 {
    pub tick: u64,
    pub population: u32,
}

impl CrashSampleV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.tick);
        enc.write_u32(self.population);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            tick: dec.read_u64()?,
            population: dec.read_u32()?,
        })
    }
}

/// Canonical crash-detector state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashDetectorStateV1 {
    pub samples: Vec<CrashSampleV1>,
    pub armed: bool,
    pub saved_baseline: Option<u32>,
    pub rearm_streak: u32,
    pub cooldown_until_tick: Option<u64>,
    pub last_trigger_tick: Option<u64>,
    pub last_sample_tick: Option<u64>,
    pub highest_population: u32,
}

impl CrashDetectorStateV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.samples.len() > SIM_V2_QUERY_MAX_CRASH_SAMPLES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "detector.crash.samples",
                actual: self.samples.len() as u64,
                limit: SIM_V2_QUERY_MAX_CRASH_SAMPLES as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.samples,
            |sample| sample.tick,
            "detector.crash.samples",
        )
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_count_u32(
            self.samples.len(),
            SIM_V2_QUERY_MAX_CRASH_SAMPLES,
            "detector.crash.samples",
        )?;
        for sample in &self.samples {
            sample.encode_into(enc);
        }
        enc.write_bool(self.armed);
        write_option_u32(enc, self.saved_baseline);
        enc.write_u32(self.rearm_streak);
        write_option_u64(enc, self.cooldown_until_tick);
        write_option_u64(enc, self.last_trigger_tick);
        write_option_u64(enc, self.last_sample_tick);
        enc.write_u32(self.highest_population);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let count = dec.read_count_u32(SIM_V2_QUERY_MAX_CRASH_SAMPLES, "detector.crash.samples")?;
        checked_ensure_remaining(dec, count, 12)?;
        let mut samples = Vec::with_capacity(count);
        for _ in 0..count {
            samples.push(CrashSampleV1::decode_from(dec)?);
        }
        let value = Self {
            samples,
            armed: dec.read_bool()?,
            saved_baseline: read_option_u32(dec)?,
            rearm_streak: dec.read_u32()?,
            cooldown_until_tick: read_option_u64(dec)?,
            last_trigger_tick: read_option_u64(dec)?,
            last_sample_tick: read_option_u64(dec)?,
            highest_population: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Canonical extinction-detector state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtinctionDetectorStateV1 {
    pub seen_life: bool,
    pub emitted: bool,
    pub last_nonzero_population: u32,
    pub previous_positive: bool,
}

impl ExtinctionDetectorStateV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_bool(self.seen_life);
        enc.write_bool(self.emitted);
        enc.write_u32(self.last_nonzero_population);
        enc.write_bool(self.previous_positive);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            seen_life: dec.read_bool()?,
            emitted: dec.read_bool()?,
            last_nonzero_population: dec.read_u32()?,
            previous_positive: dec.read_bool()?,
        })
    }
}

/// In-progress multicellular stability streak entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MulticellularStreakV1 {
    pub organism_id: u64,
    pub start_tick: u64,
    pub last_tick: u64,
    pub reproduced: bool,
    pub max_cell_count: u32,
}

impl MulticellularStreakV1 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.last_tick < self.start_tick {
            return Err(ProtocolError::InvalidPayload(
                "multicellular streak last_tick precedes start_tick".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.organism_id);
        enc.write_u64(self.start_tick);
        enc.write_u64(self.last_tick);
        enc.write_bool(self.reproduced);
        enc.write_u32(self.max_cell_count);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            organism_id: dec.read_u64()?,
            start_tick: dec.read_u64()?,
            last_tick: dec.read_u64()?,
            reproduced: dec.read_bool()?,
            max_cell_count: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Canonical multicellular-detector state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MulticellularDetectorStateV1 {
    pub emitted: bool,
    pub streaks: Vec<MulticellularStreakV1>,
}

impl MulticellularDetectorStateV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_detector_entries(
            &self.streaks,
            |entry| entry.organism_id,
            "detector.multicellular.streaks",
        )?;
        for streak in &self.streaks {
            streak.validate()?;
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_bool(self.emitted);
        encode_detector_entries(
            enc,
            &self.streaks,
            "detector.multicellular.streaks",
            MulticellularStreakV1::encode_into,
        )
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let emitted = dec.read_bool()?;
        let streaks = decode_detector_entries(
            dec,
            "detector.multicellular.streaks",
            MulticellularStreakV1::decode_from,
        )?;
        let value = Self { emitted, streaks };
        value.validate()?;
        Ok(value)
    }
}

/// In-progress novelty streak entry for one lineage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineageNoveltyStreakV1 {
    pub lineage_id: u64,
    pub start_tick: u64,
    pub last_tick: u64,
    pub novelty_q16_16: i32,
}

impl LineageNoveltyStreakV1 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.last_tick < self.start_tick {
            return Err(ProtocolError::InvalidPayload(
                "lineage novelty streak last_tick precedes start_tick".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.lineage_id);
        enc.write_u64(self.start_tick);
        enc.write_u64(self.last_tick);
        enc.write_i32(self.novelty_q16_16);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            lineage_id: dec.read_u64()?,
            start_tick: dec.read_u64()?,
            last_tick: dec.read_u64()?,
            novelty_q16_16: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Canonical new-lineage detector state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLineageDetectorStateV1 {
    pub emitted_lineages: Vec<u64>,
    pub streaks: Vec<LineageNoveltyStreakV1>,
}

impl NewLineageDetectorStateV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.emitted_lineages.len() > SIM_V2_QUERY_MAX_EMITTED_LINEAGES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "detector.new_lineage.emitted_lineages",
                actual: self.emitted_lineages.len() as u64,
                limit: SIM_V2_QUERY_MAX_EMITTED_LINEAGES as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.emitted_lineages,
            |id| *id,
            "detector.new_lineage.emitted_lineages",
        )?;
        validate_detector_entries(
            &self.streaks,
            |entry| entry.lineage_id,
            "detector.new_lineage.streaks",
        )?;
        for streak in &self.streaks {
            streak.validate()?;
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_count_u32(
            self.emitted_lineages.len(),
            SIM_V2_QUERY_MAX_EMITTED_LINEAGES,
            "detector.new_lineage.emitted_lineages",
        )?;
        for &id in &self.emitted_lineages {
            enc.write_u64(id);
        }
        encode_detector_entries(
            enc,
            &self.streaks,
            "detector.new_lineage.streaks",
            LineageNoveltyStreakV1::encode_into,
        )
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let emitted_count = dec.read_count_u32(
            SIM_V2_QUERY_MAX_EMITTED_LINEAGES,
            "detector.new_lineage.emitted_lineages",
        )?;
        checked_ensure_remaining(dec, emitted_count, 8)?;
        let mut emitted_lineages = Vec::with_capacity(emitted_count);
        for _ in 0..emitted_count {
            emitted_lineages.push(dec.read_u64()?);
        }
        let streaks = decode_detector_entries(
            dec,
            "detector.new_lineage.streaks",
            LineageNoveltyStreakV1::decode_from,
        )?;
        let value = Self {
            emitted_lineages,
            streaks,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Cooldown timestamp entry per milestone category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CooldownEntryV1 {
    pub category: SimV2MilestoneCategory,
    pub last_emitted_tick: u64,
}

impl CooldownEntryV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u16(self.category.as_u16());
        enc.write_u64(self.last_emitted_tick);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            category: SimV2MilestoneCategory::from_u16(dec.read_u16()?)?,
            last_emitted_tick: dec.read_u64()?,
        })
    }
}

/// Emitted event count entry per milestone category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmittedCountEntryV1 {
    pub category: SimV2MilestoneCategory,
    pub count: u32,
}

impl EmittedCountEntryV1 {
    fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u16(self.category.as_u16());
        enc.write_u32(self.count);
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            category: SimV2MilestoneCategory::from_u16(dec.read_u16()?)?,
            count: dec.read_u32()?,
        })
    }
}

/// Canonical typed milestone detector state (`DetectorState` mirror).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectorStateV1 {
    pub schema_version: u16,
    pub generation: GenerationDetectorStateV1,
    pub crash: CrashDetectorStateV1,
    pub extinction: ExtinctionDetectorStateV1,
    pub multicellular: MulticellularDetectorStateV1,
    pub new_lineage: NewLineageDetectorStateV1,
    pub cooldowns: Vec<CooldownEntryV1>,
    pub emitted_counts: Vec<EmittedCountEntryV1>,
}

impl DetectorStateV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.schema_version != SIM_V2_QUERY_DETECTOR_STATE_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim_v2_queries.detector_state",
                version: self.schema_version,
            });
        }
        self.generation.validate()?;
        self.crash.validate()?;
        self.multicellular.validate()?;
        self.new_lineage.validate()?;
        if self.cooldowns.len() > SimV2MilestoneCategory::ALL.len() {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "detector.cooldowns",
                actual: self.cooldowns.len() as u64,
                limit: SimV2MilestoneCategory::ALL.len() as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.cooldowns,
            |entry| entry.category.as_u16(),
            "detector.cooldowns",
        )?;
        if self.emitted_counts.len() > SimV2MilestoneCategory::ALL.len() {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "detector.emitted_counts",
                actual: self.emitted_counts.len() as u64,
                limit: SimV2MilestoneCategory::ALL.len() as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.emitted_counts,
            |entry| entry.category.as_u16(),
            "detector.emitted_counts",
        )
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.schema_version);
        self.generation.encode_into(enc)?;
        self.crash.encode_into(enc)?;
        self.extinction.encode_into(enc);
        self.multicellular.encode_into(enc)?;
        self.new_lineage.encode_into(enc)?;
        enc.write_count_u32(
            self.cooldowns.len(),
            SimV2MilestoneCategory::ALL.len(),
            "detector.cooldowns",
        )?;
        for entry in &self.cooldowns {
            entry.encode_into(enc);
        }
        enc.write_count_u32(
            self.emitted_counts.len(),
            SimV2MilestoneCategory::ALL.len(),
            "detector.emitted_counts",
        )?;
        for entry in &self.emitted_counts {
            entry.encode_into(enc);
        }
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let schema_version = dec.read_u16()?;
        if schema_version != SIM_V2_QUERY_DETECTOR_STATE_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim_v2_queries.detector_state",
                version: schema_version,
            });
        }
        let generation = GenerationDetectorStateV1::decode_from(dec)?;
        let crash = CrashDetectorStateV1::decode_from(dec)?;
        let extinction = ExtinctionDetectorStateV1::decode_from(dec)?;
        let multicellular = MulticellularDetectorStateV1::decode_from(dec)?;
        let new_lineage = NewLineageDetectorStateV1::decode_from(dec)?;
        let cooldown_count =
            dec.read_count_u32(SimV2MilestoneCategory::ALL.len(), "detector.cooldowns")?;
        checked_ensure_remaining(dec, cooldown_count, 10)?;
        let mut cooldowns = Vec::with_capacity(cooldown_count);
        for _ in 0..cooldown_count {
            cooldowns.push(CooldownEntryV1::decode_from(dec)?);
        }
        let emitted_count =
            dec.read_count_u32(SimV2MilestoneCategory::ALL.len(), "detector.emitted_counts")?;
        checked_ensure_remaining(dec, emitted_count, 6)?;
        let mut emitted_counts = Vec::with_capacity(emitted_count);
        for _ in 0..emitted_count {
            emitted_counts.push(EmittedCountEntryV1::decode_from(dec)?);
        }
        let value = Self {
            schema_version,
            generation,
            crash,
            extinction,
            multicellular,
            new_lineage,
            cooldowns,
            emitted_counts,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Milestones page plus optional detector state (`GetMilestones` result).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestonesResultV1 {
    pub snapshot: SnapshotRefV1,
    pub events: Vec<MilestoneEventV1>,
    pub detector_state: Option<DetectorStateV1>,
    pub next_cursor: Option<Vec<u8>>,
}

impl MilestonesResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.events.len() > SIM_V2_QUERY_MAX_MILESTONE_EVENTS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "milestones.events",
                actual: self.events.len() as u64,
                limit: SIM_V2_QUERY_MAX_MILESTONE_EVENTS as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.events,
            |event| (event.tick, event.sequence),
            "milestones.events",
        )?;
        for event in &self.events {
            event.validate()?;
        }
        if let Some(state) = &self.detector_state {
            state.validate()?;
        }
        validate_optional_non_empty_bytes(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_count_u32(
            self.events.len(),
            SIM_V2_QUERY_MAX_MILESTONE_EVENTS,
            "milestones.events",
        )?;
        for event in &self.events {
            event.encode_into(enc)?;
        }
        match &self.detector_state {
            Some(state) => {
                enc.write_option_tag(true);
                state.encode_into(enc)?;
            }
            None => enc.write_option_tag(false),
        }
        write_option_cursor(enc, &self.next_cursor)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let count = dec.read_count_u32(SIM_V2_QUERY_MAX_MILESTONE_EVENTS, "milestones.events")?;
        checked_ensure_remaining(dec, count, 20)?;
        let mut events = Vec::with_capacity(count);
        for _ in 0..count {
            events.push(MilestoneEventV1::decode_from(dec)?);
        }
        let detector_state = if dec.read_option_tag()? {
            Some(DetectorStateV1::decode_from(dec)?)
        } else {
            None
        };
        let next_cursor = read_option_cursor(dec)?;
        let value = Self {
            snapshot,
            events,
            detector_state,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// Result DTOs: GetBranches / world metadata
// ---------------------------------------------------------------------------

/// Observational world metadata (mirrors `WorldConfigV1` without persistence
/// identity; bound to the same snapshot as the query).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldMetadataViewV1 {
    pub world_id: WorldId,
    pub seed: u64,
    pub tick_rate_hz: u16,
    pub chunk_size: u16,
    pub width_chunks: u32,
    pub height_chunks: u32,
    pub topology: SimV2Topology,
    pub scenario_id: String,
    pub isa_version: u32,
    pub ruleset_version: u32,
    pub ruleset_hash: Digest,
    pub determinism_profile: String,
}

impl WorldMetadataViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.tick_rate_hz == 0 || self.chunk_size == 0 {
            return Err(ProtocolError::InvalidPayload(
                "world metadata tick_rate_hz and chunk_size must be non-zero".to_owned(),
            ));
        }
        if self.width_chunks == 0 || self.height_chunks == 0 {
            return Err(ProtocolError::InvalidPayload(
                "world metadata dimensions must be non-zero".to_owned(),
            ));
        }
        validate_bounded_text(
            &self.scenario_id,
            SIM_V2_QUERY_MAX_SCENARIO_ID_BYTES,
            "world.scenario_id",
        )?;
        validate_bounded_text(
            &self.determinism_profile,
            SIM_V2_QUERY_MAX_DETERMINISM_PROFILE_BYTES,
            "world.determinism_profile",
        )
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.world_id.as_bytes());
        enc.write_u64(self.seed);
        enc.write_u16(self.tick_rate_hz);
        enc.write_u16(self.chunk_size);
        enc.write_u32(self.width_chunks);
        enc.write_u32(self.height_chunks);
        enc.write_u16(self.topology.as_u16());
        enc.write_str_u32(
            &self.scenario_id,
            SIM_V2_QUERY_MAX_SCENARIO_ID_BYTES,
            "world.scenario_id",
        )?;
        enc.write_u32(self.isa_version);
        enc.write_u32(self.ruleset_version);
        enc.write_digest(&self.ruleset_hash);
        enc.write_str_u32(
            &self.determinism_profile,
            SIM_V2_QUERY_MAX_DETERMINISM_PROFILE_BYTES,
            "world.determinism_profile",
        )
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            world_id: read_world_id(dec)?,
            seed: dec.read_u64()?,
            tick_rate_hz: dec.read_u16()?,
            chunk_size: dec.read_u16()?,
            width_chunks: dec.read_u32()?,
            height_chunks: dec.read_u32()?,
            topology: SimV2Topology::from_u16(dec.read_u16()?)?,
            scenario_id: read_bounded_text(
                dec,
                SIM_V2_QUERY_MAX_SCENARIO_ID_BYTES,
                "world.scenario_id",
            )?,
            isa_version: dec.read_u32()?,
            ruleset_version: dec.read_u32()?,
            ruleset_hash: dec.read_digest()?,
            determinism_profile: read_bounded_text(
                dec,
                SIM_V2_QUERY_MAX_DETERMINISM_PROFILE_BYTES,
                "world.determinism_profile",
            )?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Branch metadata entry (catalog/sidecar view; not persisted state).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchSummaryV1 {
    pub branch_id: BranchId,
    pub branch_name: String,
    pub parent_branch_id: Option<BranchId>,
    pub fork_checkpoint_id: Option<CheckpointId>,
    pub head_checkpoint_id: Option<CheckpointId>,
    pub is_current: bool,
}

impl BranchSummaryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_bounded_text(&self.branch_name, SIM_MAX_BRANCH_NAME_BYTES, "branch.name")?;
        if self.parent_branch_id == Some(self.branch_id) {
            return Err(ProtocolError::InvalidPayload(
                "branch cannot be its own parent".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_str_u32(&self.branch_name, SIM_MAX_BRANCH_NAME_BYTES, "branch.name")?;
        match self.parent_branch_id {
            Some(id) => {
                enc.write_option_tag(true);
                enc.write_raw(id.as_bytes());
            }
            None => enc.write_option_tag(false),
        }
        write_optional_checkpoint(enc, self.fork_checkpoint_id);
        write_optional_checkpoint(enc, self.head_checkpoint_id);
        enc.write_bool(self.is_current);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let branch_id = read_branch_id(dec)?;
        let branch_name = read_bounded_text(dec, SIM_MAX_BRANCH_NAME_BYTES, "branch.name")?;
        let parent_branch_id = if dec.read_option_tag()? {
            Some(read_branch_id(dec)?)
        } else {
            None
        };
        let fork_checkpoint_id = read_optional_checkpoint(dec)?;
        let head_checkpoint_id = read_optional_checkpoint(dec)?;
        let is_current = dec.read_bool()?;
        let value = Self {
            branch_id,
            branch_name,
            parent_branch_id,
            fork_checkpoint_id,
            head_checkpoint_id,
            is_current,
        };
        value.validate()?;
        Ok(value)
    }
}

/// World metadata and branches page (`GetBranches` result).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchesViewV1 {
    pub snapshot: SnapshotRefV1,
    pub world: WorldMetadataViewV1,
    pub current_branch_id: BranchId,
    pub branches: Vec<BranchSummaryV1>,
    pub next_cursor: Option<Vec<u8>>,
}

impl BranchesViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.world.validate()?;
        if self.branches.len() > SIM_V2_QUERY_MAX_BRANCHES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "branches.entries",
                actual: self.branches.len() as u64,
                limit: SIM_V2_QUERY_MAX_BRANCHES as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.branches,
            |branch| *branch.branch_id.as_bytes(),
            "branches.entries",
        )?;
        for branch in &self.branches {
            branch.validate()?;
            if branch.is_current && branch.branch_id != self.current_branch_id {
                return Err(ProtocolError::InvalidPayload(
                    "branch marked current does not match current_branch_id".to_owned(),
                ));
            }
            if !branch.is_current && branch.branch_id == self.current_branch_id {
                return Err(ProtocolError::InvalidPayload(
                    "current_branch_id entry must be marked current".to_owned(),
                ));
            }
        }
        validate_optional_non_empty_bytes(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        self.world.encode_into(enc)?;
        enc.write_raw(self.current_branch_id.as_bytes());
        enc.write_count_u32(
            self.branches.len(),
            SIM_V2_QUERY_MAX_BRANCHES,
            "branches.entries",
        )?;
        for branch in &self.branches {
            branch.encode_into(enc)?;
        }
        write_option_cursor(enc, &self.next_cursor)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let world = WorldMetadataViewV1::decode_from(dec)?;
        let current_branch_id = read_branch_id(dec)?;
        let count = dec.read_count_u32(SIM_V2_QUERY_MAX_BRANCHES, "branches.entries")?;
        checked_ensure_remaining(dec, count, 20)?;
        let mut branches = Vec::with_capacity(count);
        for _ in 0..count {
            branches.push(BranchSummaryV1::decode_from(dec)?);
        }
        let next_cursor = read_option_cursor(dec)?;
        let value = Self {
            snapshot,
            world,
            current_branch_id,
            branches,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// Result DTOs: GetTraceV2
// ---------------------------------------------------------------------------

/// Full typed `ActionIntent` payload carried by [`TraceEntryV2`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionIntentPayloadV1 {
    Move {
        heading: i32,
        distance: i32,
    },
    Rotate {
        delta: i32,
    },
    Thrust {
        force: i32,
    },
    Absorb {
        channel: u8,
        amount: i32,
    },
    Synthesize {
        product: u8,
        amount: i32,
    },
    Convert {
        from: u8,
        to: u8,
        amount: i32,
    },
    Emit {
        channel: u8,
        strength: i32,
    },
    Receive {
        slot: u8,
    },
    Attach {
        target: i32,
    },
    Detach {
        target: i32,
    },
    Transfer {
        substance: u8,
        amount: i32,
        target: i32,
    },
    Replicate,
    Divide,
    Express {
        gene: u16,
    },
    Silence {
        gene: u16,
    },
    Repair {
        amount: i32,
    },
    Reinforce {
        amount: i32,
    },
    Digest {
        target: i32,
        amount: i32,
    },
    Puncture {
        target: i32,
    },
    Exchange {
        partner: i32,
    },
    Integrate {
        locus: u16,
    },
}

fn validate_channel_index(value: u8, field: &'static str) -> Result<(), ProtocolError> {
    if value >= 16 {
        return Err(ProtocolError::InvalidPayload(format!(
            "{field} index {value} out of range 0..16"
        )));
    }
    Ok(())
}

fn validate_gene_index(value: u16, field: &'static str) -> Result<(), ProtocolError> {
    if usize::from(value) >= SIM_V2_QUERY_MAX_GENES {
        return Err(ProtocolError::InvalidPayload(format!(
            "{field} index {value} out of range 0..{SIM_V2_QUERY_MAX_GENES}"
        )));
    }
    Ok(())
}

impl ActionIntentPayloadV1 {
    pub const fn kind(&self) -> SimV2IntentKind {
        match self {
            Self::Move { .. } => SimV2IntentKind::Move,
            Self::Rotate { .. } => SimV2IntentKind::Rotate,
            Self::Thrust { .. } => SimV2IntentKind::Thrust,
            Self::Absorb { .. } => SimV2IntentKind::Absorb,
            Self::Synthesize { .. } => SimV2IntentKind::Synthesize,
            Self::Convert { .. } => SimV2IntentKind::Convert,
            Self::Emit { .. } => SimV2IntentKind::Emit,
            Self::Receive { .. } => SimV2IntentKind::Receive,
            Self::Attach { .. } => SimV2IntentKind::Attach,
            Self::Detach { .. } => SimV2IntentKind::Detach,
            Self::Transfer { .. } => SimV2IntentKind::Transfer,
            Self::Replicate => SimV2IntentKind::Replicate,
            Self::Divide => SimV2IntentKind::Divide,
            Self::Express { .. } => SimV2IntentKind::Express,
            Self::Silence { .. } => SimV2IntentKind::Silence,
            Self::Repair { .. } => SimV2IntentKind::Repair,
            Self::Reinforce { .. } => SimV2IntentKind::Reinforce,
            Self::Digest { .. } => SimV2IntentKind::Digest,
            Self::Puncture { .. } => SimV2IntentKind::Puncture,
            Self::Exchange { .. } => SimV2IntentKind::Exchange,
            Self::Integrate { .. } => SimV2IntentKind::Integrate,
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::Absorb { channel, .. } => validate_channel_index(*channel, "intent.channel"),
            Self::Synthesize { product, .. } => validate_channel_index(*product, "intent.product"),
            Self::Convert { from, to, .. } => {
                validate_channel_index(*from, "intent.from")?;
                validate_channel_index(*to, "intent.to")
            }
            Self::Emit { channel, .. } => validate_channel_index(*channel, "intent.channel"),
            Self::Receive { slot } => validate_channel_index(*slot, "intent.slot"),
            Self::Transfer { substance, .. } => {
                validate_channel_index(*substance, "intent.substance")
            }
            Self::Express { gene } => validate_gene_index(*gene, "intent.gene"),
            Self::Silence { gene } => validate_gene_index(*gene, "intent.gene"),
            Self::Integrate { locus } => validate_gene_index(*locus, "intent.locus"),
            _ => Ok(()),
        }
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.kind().as_u16());
        match self {
            Self::Move { heading, distance } => {
                enc.write_i32(*heading);
                enc.write_i32(*distance);
            }
            Self::Rotate { delta } => enc.write_i32(*delta),
            Self::Thrust { force } => enc.write_i32(*force),
            Self::Absorb { channel, amount } => {
                enc.write_u8(*channel);
                enc.write_i32(*amount);
            }
            Self::Synthesize { product, amount } => {
                enc.write_u8(*product);
                enc.write_i32(*amount);
            }
            Self::Convert { from, to, amount } => {
                enc.write_u8(*from);
                enc.write_u8(*to);
                enc.write_i32(*amount);
            }
            Self::Emit { channel, strength } => {
                enc.write_u8(*channel);
                enc.write_i32(*strength);
            }
            Self::Receive { slot } => enc.write_u8(*slot),
            Self::Attach { target } => enc.write_i32(*target),
            Self::Detach { target } => enc.write_i32(*target),
            Self::Transfer {
                substance,
                amount,
                target,
            } => {
                enc.write_u8(*substance);
                enc.write_i32(*amount);
                enc.write_i32(*target);
            }
            Self::Replicate | Self::Divide => {}
            Self::Express { gene } => enc.write_u16(*gene),
            Self::Silence { gene } => enc.write_u16(*gene),
            Self::Repair { amount } => enc.write_i32(*amount),
            Self::Reinforce { amount } => enc.write_i32(*amount),
            Self::Digest { target, amount } => {
                enc.write_i32(*target);
                enc.write_i32(*amount);
            }
            Self::Puncture { target } => enc.write_i32(*target),
            Self::Exchange { partner } => enc.write_i32(*partner),
            Self::Integrate { locus } => enc.write_u16(*locus),
        }
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let kind = SimV2IntentKind::from_u16(dec.read_u16()?)?;
        let intent = match kind {
            SimV2IntentKind::Move => Self::Move {
                heading: dec.read_i32()?,
                distance: dec.read_i32()?,
            },
            SimV2IntentKind::Rotate => Self::Rotate {
                delta: dec.read_i32()?,
            },
            SimV2IntentKind::Thrust => Self::Thrust {
                force: dec.read_i32()?,
            },
            SimV2IntentKind::Absorb => Self::Absorb {
                channel: dec.read_u8()?,
                amount: dec.read_i32()?,
            },
            SimV2IntentKind::Synthesize => Self::Synthesize {
                product: dec.read_u8()?,
                amount: dec.read_i32()?,
            },
            SimV2IntentKind::Convert => Self::Convert {
                from: dec.read_u8()?,
                to: dec.read_u8()?,
                amount: dec.read_i32()?,
            },
            SimV2IntentKind::Emit => Self::Emit {
                channel: dec.read_u8()?,
                strength: dec.read_i32()?,
            },
            SimV2IntentKind::Receive => Self::Receive {
                slot: dec.read_u8()?,
            },
            SimV2IntentKind::Attach => Self::Attach {
                target: dec.read_i32()?,
            },
            SimV2IntentKind::Detach => Self::Detach {
                target: dec.read_i32()?,
            },
            SimV2IntentKind::Transfer => Self::Transfer {
                substance: dec.read_u8()?,
                amount: dec.read_i32()?,
                target: dec.read_i32()?,
            },
            SimV2IntentKind::Replicate => Self::Replicate,
            SimV2IntentKind::Divide => Self::Divide,
            SimV2IntentKind::Express => Self::Express {
                gene: dec.read_u16()?,
            },
            SimV2IntentKind::Silence => Self::Silence {
                gene: dec.read_u16()?,
            },
            SimV2IntentKind::Repair => Self::Repair {
                amount: dec.read_i32()?,
            },
            SimV2IntentKind::Reinforce => Self::Reinforce {
                amount: dec.read_i32()?,
            },
            SimV2IntentKind::Digest => Self::Digest {
                target: dec.read_i32()?,
                amount: dec.read_i32()?,
            },
            SimV2IntentKind::Puncture => Self::Puncture {
                target: dec.read_i32()?,
            },
            SimV2IntentKind::Exchange => Self::Exchange {
                partner: dec.read_i32()?,
            },
            SimV2IntentKind::Integrate => Self::Integrate {
                locus: dec.read_u16()?,
            },
        };
        intent.validate()?;
        Ok(intent)
    }
}

/// One traced GeneVM instruction execution record with v1 gaps filled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceEntryV2 {
    pub sequence: u64,
    pub tick: u64,
    pub cell_id: u64,
    pub genome: GenomeRefV1,
    pub gene_index: u16,
    pub ip_before: u32,
    pub ip_after: u32,
    pub instruction_word: u32,
    pub flags_before: u8,
    pub flags_after: u8,
    pub fuel_before: u32,
    pub fuel_after: u32,
    pub budget_before: u32,
    pub budget_after: u32,
    pub energy_before_q16_16: i32,
    pub energy_after_q16_16: i32,
    pub register_deltas: Vec<TraceRegisterDeltaV1>,
    pub memory_deltas: Vec<TraceMemoryDeltaV1>,
    pub intent: Option<ActionIntentPayloadV1>,
    pub fault: Option<SimV2VmFault>,
    pub promoter_reason: SimV2PromoterReason,
    pub hit_count: u32,
}

impl TraceEntryV2 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.flags_before & !SIM_V2_QUERY_FLAG_MASK != 0
            || self.flags_after & !SIM_V2_QUERY_FLAG_MASK != 0
        {
            return Err(ProtocolError::InvalidPayload(
                "trace flags contain reserved bits".to_owned(),
            ));
        }
        if self.register_deltas.len() > SIM_MAX_TRACE_REGISTER_DELTAS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace.register_deltas",
                actual: self.register_deltas.len() as u64,
                limit: SIM_MAX_TRACE_REGISTER_DELTAS as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.register_deltas,
            |delta| delta.register_index,
            "trace.register_deltas",
        )?;
        for delta in &self.register_deltas {
            if usize::from(delta.register_index) >= SIM_V2_QUERY_REGISTER_COUNT {
                return Err(ProtocolError::InvalidPayload(format!(
                    "trace register index {} out of range 0..16",
                    delta.register_index
                )));
            }
        }
        if self.memory_deltas.len() > SIM_MAX_TRACE_MEMORY_DELTAS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace.memory_deltas",
                actual: self.memory_deltas.len() as u64,
                limit: SIM_MAX_TRACE_MEMORY_DELTAS as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.memory_deltas,
            |delta| delta.address,
            "trace.memory_deltas",
        )?;
        if let Some(intent) = &self.intent {
            intent.validate()?;
        }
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
        enc.write_u32(self.ip_after);
        enc.write_u32(self.instruction_word);
        enc.write_u8(self.flags_before);
        enc.write_u8(self.flags_after);
        enc.write_u32(self.fuel_before);
        enc.write_u32(self.fuel_after);
        enc.write_u32(self.budget_before);
        enc.write_u32(self.budget_after);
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
        match &self.intent {
            Some(intent) => {
                enc.write_option_tag(true);
                intent.encode_into(enc)?;
            }
            None => enc.write_option_tag(false),
        }
        write_option_u16_enum(enc, self.fault);
        enc.write_u16(self.promoter_reason.as_u16());
        enc.write_u32(self.hit_count);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let sequence = dec.read_u64()?;
        let tick = dec.read_u64()?;
        let cell_id = dec.read_u64()?;
        let genome = GenomeRefV1::decode_from(dec)?;
        let gene_index = dec.read_u16()?;
        let ip_before = dec.read_u32()?;
        let ip_after = dec.read_u32()?;
        let instruction_word = dec.read_u32()?;
        let flags_before = dec.read_u8()?;
        let flags_after = dec.read_u8()?;
        let fuel_before = dec.read_u32()?;
        let fuel_after = dec.read_u32()?;
        let budget_before = dec.read_u32()?;
        let budget_after = dec.read_u32()?;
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
        let intent = if dec.read_option_tag()? {
            Some(ActionIntentPayloadV1::decode_from(dec)?)
        } else {
            None
        };
        let fault = read_option_u16(dec)?
            .map(SimV2VmFault::from_u16)
            .transpose()?;
        let promoter_reason = SimV2PromoterReason::from_u16(dec.read_u16()?)?;
        let hit_count = dec.read_u32()?;
        let value = Self {
            sequence,
            tick,
            cell_id,
            genome,
            gene_index,
            ip_before,
            ip_after,
            instruction_word,
            flags_before,
            flags_after,
            fuel_before,
            fuel_after,
            budget_before,
            budget_after,
            energy_before_q16_16,
            energy_after_q16_16,
            register_deltas,
            memory_deltas,
            intent,
            fault,
            promoter_reason,
            hit_count,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `GetTraceV2` result page bound to a subscription and gateway epoch/branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TracePageV2 {
    pub subscription_id: SubscriptionId,
    pub world_epoch: u64,
    pub branch_id: BranchId,
    pub capacity: u32,
    pub dropped_count: u64,
    pub entries: Vec<TraceEntryV2>,
    pub next_cursor: Option<Vec<u8>>,
}

impl TracePageV2 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_TRACE_RING_CAPACITY).contains(&self.capacity) {
            return Err(ProtocolError::InvalidPayload(format!(
                "trace capacity {} out of range 1..={SIM_MAX_TRACE_RING_CAPACITY}",
                self.capacity
            )));
        }
        if self.entries.len() > crate::sim::SIM_MAX_PAGE_LIMIT as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace.entries",
                actual: self.entries.len() as u64,
                limit: crate::sim::SIM_MAX_PAGE_LIMIT as u64,
            });
        }
        validate_strictly_sorted_by(&self.entries, |entry| entry.sequence, "trace.entries")?;
        for entry in &self.entries {
            entry.validate()?;
        }
        validate_optional_non_empty_bytes(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")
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
            crate::sim::SIM_MAX_PAGE_LIMIT as usize,
            "trace.entries",
        )?;
        for entry in &self.entries {
            entry.encode_into(enc)?;
        }
        write_option_cursor(enc, &self.next_cursor)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let subscription_id = SubscriptionId(dec.read_u64()?);
        let world_epoch = dec.read_u64()?;
        let branch_id = read_branch_id(dec)?;
        let capacity = dec.read_u32()?;
        let dropped_count = dec.read_u64()?;
        let count = dec.read_count_u32(crate::sim::SIM_MAX_PAGE_LIMIT as usize, "trace.entries")?;
        checked_ensure_remaining(dec, count, 116)?;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            entries.push(TraceEntryV2::decode_from(dec)?);
        }
        let next_cursor = read_option_cursor(dec)?;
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
// Typed result enum
// ---------------------------------------------------------------------------

/// Typed result payload of a v2 query reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimV2QueryResultV1 {
    CellVm(Box<CellVmViewV1>),
    FieldTiles(Box<FieldTilesResultV1>),
    Organism(Box<OrganismViewV1>),
    Lineage(Box<LineageViewV1>),
    Analytics(Box<AnalyticsViewV1>),
    Milestones(Box<MilestonesResultV1>),
    Branches(Box<BranchesViewV1>),
    TraceV2(Box<TracePageV2>),
}

impl SimV2QueryResultV1 {
    /// Permanent typed result ID.
    pub const fn result_type(&self) -> SimV2QueryResultType {
        match self {
            Self::CellVm(_) => SimV2QueryResultType::CellVm,
            Self::FieldTiles(_) => SimV2QueryResultType::FieldTiles,
            Self::Organism(_) => SimV2QueryResultType::Organism,
            Self::Lineage(_) => SimV2QueryResultType::Lineage,
            Self::Analytics(_) => SimV2QueryResultType::Analytics,
            Self::Milestones(_) => SimV2QueryResultType::Milestones,
            Self::Branches(_) => SimV2QueryResultType::Branches,
            Self::TraceV2(_) => SimV2QueryResultType::TraceV2,
        }
    }

    /// Whether this result may answer the supplied query ID.
    pub fn is_compatible_with(&self, query_id: SimV2QueryId) -> bool {
        self.result_type() == query_id.expected_result_type()
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::CellVm(v) => v.validate(),
            Self::FieldTiles(v) => v.validate(),
            Self::Organism(v) => v.validate(),
            Self::Lineage(v) => v.validate(),
            Self::Analytics(v) => v.validate(),
            Self::Milestones(v) => v.validate(),
            Self::Branches(v) => v.validate(),
            Self::TraceV2(v) => v.validate(),
        }
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.result_type().as_u16());
        match self {
            Self::CellVm(v) => v.encode_into(enc),
            Self::FieldTiles(v) => v.encode_into(enc),
            Self::Organism(v) => v.encode_into(enc),
            Self::Lineage(v) => v.encode_into(enc),
            Self::Analytics(v) => v.encode_into(enc),
            Self::Milestones(v) => v.encode_into(enc),
            Self::Branches(v) => v.encode_into(enc),
            Self::TraceV2(v) => v.encode_into(enc),
        }
    }

    fn decode_for(
        dec: &mut Decoder<'_>,
        result_type: SimV2QueryResultType,
    ) -> Result<Self, ProtocolError> {
        match result_type {
            SimV2QueryResultType::CellVm => {
                Ok(Self::CellVm(Box::new(CellVmViewV1::decode_from(dec)?)))
            }
            SimV2QueryResultType::FieldTiles => Ok(Self::FieldTiles(Box::new(
                FieldTilesResultV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::Organism => {
                Ok(Self::Organism(Box::new(OrganismViewV1::decode_from(dec)?)))
            }
            SimV2QueryResultType::Lineage => {
                Ok(Self::Lineage(Box::new(LineageViewV1::decode_from(dec)?)))
            }
            SimV2QueryResultType::Analytics => Ok(Self::Analytics(Box::new(
                AnalyticsViewV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::Milestones => Ok(Self::Milestones(Box::new(
                MilestonesResultV1::decode_from(dec)?,
            ))),
            SimV2QueryResultType::Branches => {
                Ok(Self::Branches(Box::new(BranchesViewV1::decode_from(dec)?)))
            }
            SimV2QueryResultType::TraceV2 => {
                Ok(Self::TraceV2(Box::new(TracePageV2::decode_from(dec)?)))
            }
        }
    }

    /// Canonical standalone result bytes (`result_type: u16` + payload).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(256);
        self.encode_into(&mut enc)?;
        check_message_size(enc.len(), "sim_v2_queries.result")?;
        Ok(enc.into_bytes())
    }

    /// Decode canonical standalone result bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        check_message_size(bytes.len(), "sim_v2_queries.result")?;
        let mut dec = Decoder::new(bytes);
        let result_type_raw = dec.read_u16()?;
        let result_type = SimV2QueryResultType::from_u16(result_type_raw)?;
        let result = Self::decode_for(&mut dec, result_type)?;
        dec.finish()?;
        result.validate()?;
        Ok(result)
    }
}

// ---------------------------------------------------------------------------
// Request / reply envelopes and top-level framing
// ---------------------------------------------------------------------------

/// v2 query request envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimV2QueryRequest {
    pub protocol_major: u16,
    pub protocol_minor: u16,
    pub request_id: u128,
    pub session_id: u128,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub revision: u64,
    pub payload: SimV2QueryPayloadV1,
}

impl SimV2QueryRequest {
    /// Wire `query_id` derived from the typed payload.
    pub const fn message_type(&self) -> u16 {
        self.payload.query_id().as_u16()
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.protocol_major != SIM_V2_QUERY_PROTOCOL_MAJOR
            || self.protocol_minor != SIM_V2_QUERY_PROTOCOL_MINOR
        {
            return Err(ProtocolError::UnsupportedProtocolVersion {
                major: self.protocol_major,
                minor: self.protocol_minor,
            });
        }
        self.payload.validate()?;
        let snapshot = self.payload.snapshot();
        if snapshot.world_epoch != self.world_epoch || snapshot.branch_id != self.branch_id {
            return Err(ProtocolError::InvalidPayload(
                "request envelope world_epoch/branch_id must match SnapshotRefV1".to_owned(),
            ));
        }
        Ok(())
    }

    /// Canonical request body bytes (without top-level framing).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(192);
        self.encode_into(&mut enc)?;
        check_message_size(enc.len(), "sim_v2_queries.request")?;
        Ok(enc.into_bytes())
    }

    /// Decode standalone request body bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        check_message_size(bytes.len(), "sim_v2_queries.request")?;
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.protocol_major);
        enc.write_u16(self.protocol_minor);
        enc.write_u128(self.request_id);
        enc.write_u128(self.session_id);
        enc.write_raw(self.world_id.as_bytes());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.world_epoch);
        enc.write_u64(self.revision);
        enc.write_u16(self.payload.query_id().as_u16());
        self.payload.encode_payload(enc)
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let protocol_major = dec.read_u16()?;
        let protocol_minor = dec.read_u16()?;
        if protocol_major != SIM_V2_QUERY_PROTOCOL_MAJOR
            || protocol_minor != SIM_V2_QUERY_PROTOCOL_MINOR
        {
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
        let query_type_raw = dec.read_u16()?;
        let query_id = SimV2QueryId::from_u16(query_type_raw)
            .map_err(|_| ProtocolError::UnknownMessageType(query_type_raw))?;
        let payload = SimV2QueryPayloadV1::decode_payload(dec, query_id)?;
        let value = Self {
            protocol_major,
            protocol_minor,
            request_id,
            session_id,
            world_id,
            branch_id,
            world_epoch,
            revision,
            payload,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Reply body: empty success, typed result or typed error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimV2QueryReplyBodyV1 {
    Empty,
    Result(SimV2QueryResultV1),
    Error(SimV2ErrorV1),
}

/// v2 query reply envelope (mirrors v1/v2 status/tick correlation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimV2QueryReply {
    pub request_id: u128,
    pub message_type: u16,
    pub world_epoch: u64,
    pub branch_id: BranchId,
    pub revision: u64,
    pub status: SimStatus,
    pub accepted_at_tick: Option<u64>,
    pub applied_at_tick: Option<u64>,
    pub effective_from_tick: Option<u64>,
    pub body: SimV2QueryReplyBodyV1,
}

impl SimV2QueryReply {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        let query_id = SimV2QueryId::from_u16(self.message_type)
            .map_err(|_| ProtocolError::UnknownMessageType(self.message_type))?;
        match (&self.status, &self.body) {
            (SimStatus::Rejected | SimStatus::Failed, SimV2QueryReplyBodyV1::Error(error)) => {
                error.validate()?;
            }
            (SimStatus::Rejected | SimStatus::Failed, _) => {
                return Err(ProtocolError::InvalidPayload(
                    "Rejected/Failed reply must carry an error body".to_owned(),
                ));
            }
            (_, SimV2QueryReplyBodyV1::Error(_)) => {
                return Err(ProtocolError::InvalidPayload(
                    "error body requires Rejected or Failed status".to_owned(),
                ));
            }
            (_, SimV2QueryReplyBodyV1::Result(result)) => {
                if !result.is_compatible_with(query_id) {
                    return Err(ProtocolError::InvalidPayload(format!(
                        "reply result type 0x{:04x} is not compatible with query 0x{:04x}",
                        result.result_type().as_u16(),
                        self.message_type
                    )));
                }
                result.validate()?;
            }
            (_, SimV2QueryReplyBodyV1::Empty) => {}
        }
        Ok(())
    }

    /// Canonical reply body bytes (without top-level framing).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(192);
        self.encode_into(&mut enc)?;
        check_message_size(enc.len(), "sim_v2_queries.reply")?;
        Ok(enc.into_bytes())
    }

    /// Decode standalone reply body bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        check_message_size(bytes.len(), "sim_v2_queries.reply")?;
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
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
            SimV2QueryReplyBodyV1::Empty => enc.write_u8(0),
            SimV2QueryReplyBodyV1::Result(result) => {
                enc.write_u8(1);
                result.encode_into(enc)?;
            }
            SimV2QueryReplyBodyV1::Error(error) => {
                enc.write_u8(2);
                encode_sim_v2_error(enc, error)?;
            }
        }
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let request_id = dec.read_u128()?;
        let message_type = dec.read_u16()?;
        if SimV2QueryId::from_u16(message_type).is_err() {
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
            0 => SimV2QueryReplyBodyV1::Empty,
            1 => {
                let result_type_raw = dec.read_u16()?;
                let result_type = SimV2QueryResultType::from_u16(result_type_raw)?;
                let result = SimV2QueryResultV1::decode_for(dec, result_type)?;
                SimV2QueryReplyBodyV1::Result(result)
            }
            2 => SimV2QueryReplyBodyV1::Error(decode_sim_v2_error(dec)?),
            other => {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "SimV2QueryReplyBodyTag",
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

/// Top-level framed v2 query message. Framing header:
/// `kind: u16` ([`SimV2QueryMessageKind`]), `schema_version: u16 = 1`, `body`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimV2QueryMessage {
    Request(Box<SimV2QueryRequest>),
    Reply(Box<SimV2QueryReply>),
}

impl From<SimV2QueryRequest> for SimV2QueryMessage {
    fn from(value: SimV2QueryRequest) -> Self {
        Self::Request(Box::new(value))
    }
}

impl From<SimV2QueryReply> for SimV2QueryMessage {
    fn from(value: SimV2QueryReply) -> Self {
        Self::Reply(Box::new(value))
    }
}

impl SimV2QueryMessage {
    pub const fn kind(&self) -> SimV2QueryMessageKind {
        match self {
            Self::Request(_) => SimV2QueryMessageKind::Request,
            Self::Reply(_) => SimV2QueryMessageKind::Reply,
        }
    }

    /// Canonical framed bytes for the wire.
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(256);
        enc.write_u16(self.kind().as_u16());
        enc.write_u16(SIM_V2_QUERY_MESSAGE_SCHEMA_VERSION);
        match self {
            Self::Request(request) => request.encode_into(&mut enc)?,
            Self::Reply(reply) => reply.encode_into(&mut enc)?,
        }
        check_message_size(enc.len(), "sim_v2_queries.message")?;
        Ok(enc.into_bytes())
    }

    /// Decode framed bytes; unknown kinds/schema versions and trailing bytes
    /// are typed errors.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        check_message_size(bytes.len(), "sim_v2_queries.message")?;
        let mut dec = Decoder::new(bytes);
        let kind_raw = dec.read_u16()?;
        let kind = SimV2QueryMessageKind::from_u16(kind_raw)
            .map_err(|_| ProtocolError::UnknownMessageKind(kind_raw))?;
        let schema_version = dec.read_u16()?;
        if schema_version != SIM_V2_QUERY_MESSAGE_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim_v2_queries.message",
                version: schema_version,
            });
        }
        let message = match kind {
            SimV2QueryMessageKind::Request => {
                Self::Request(Box::new(SimV2QueryRequest::decode_from(&mut dec)?))
            }
            SimV2QueryMessageKind::Reply => {
                Self::Reply(Box::new(SimV2QueryReply::decode_from(&mut dec)?))
            }
        };
        dec.finish()?;
        Ok(message)
    }
}
