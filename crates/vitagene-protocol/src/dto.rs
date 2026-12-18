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

// ---------------------------------------------------------------------------
// WorldConfigV1
// ---------------------------------------------------------------------------

/// World topology kind.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopologyV1 {
    Toroidal = 1,
    Bounded = 2,
}

impl TopologyV1 {
    pub fn from_u8(value: u8) -> Result<Self, ProtocolError> {
        match value {
            1 => Ok(Self::Toroidal),
            2 => Ok(Self::Bounded),
            other => Err(ProtocolError::InvalidEnumValue {
                name: "TopologyV1",
                value: other as u64,
            }),
        }
    }

    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

/// Static world configuration and ruleset/ISA versions (kind `WorldConfig`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldConfigV1 {
    pub schema_version: u16,
    pub world_id: WorldId,
    pub seed: u64,
    pub tick_rate_hz: u16,
    pub chunk_size: u16,
    pub width_chunks: u32,
    pub height_chunks: u32,
    pub topology: TopologyV1,
    pub scenario_id: String,
    pub isa_version: u32,
    pub ruleset_version: u32,
    pub ruleset_hash: Digest,
    pub determinism_profile: String,
}

impl WorldConfigV1 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::WorldConfig
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::WorldConfig)?;
        if self.tick_rate_hz == 0 || self.chunk_size == 0 {
            return Err(ProtocolError::InvalidPayload(
                "tick_rate_hz and chunk_size must be non-zero".to_owned(),
            ));
        }
        if self.width_chunks == 0 || self.height_chunks == 0 {
            return Err(ProtocolError::InvalidPayload(
                "world dimensions must be non-zero".to_owned(),
            ));
        }
        let mut enc = Encoder::with_capacity(128);
        enc.write_u16(self.schema_version);
        enc.write_raw(self.world_id.as_bytes());
        enc.write_u64(self.seed);
        enc.write_u16(self.tick_rate_hz);
        enc.write_u16(self.chunk_size);
        enc.write_u32(self.width_chunks);
        enc.write_u32(self.height_chunks);
        enc.write_u8(self.topology.as_u8());
        enc.write_str_u32(&self.scenario_id, MAX_SCENARIO_ID_BYTES, "scenario_id")?;
        enc.write_u32(self.isa_version);
        enc.write_u32(self.ruleset_version);
        enc.write_digest(&self.ruleset_hash);
        enc.write_str_u32(
            &self.determinism_profile,
            MAX_DETERMINISM_PROFILE_BYTES,
            "determinism_profile",
        )?;
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::WorldConfig)?;
        let mut world_bytes = [0u8; 16];
        world_bytes.copy_from_slice(dec.read_bytes(16)?);
        let world_id = WorldId::from_bytes(world_bytes);
        let seed = dec.read_u64()?;
        let tick_rate_hz = dec.read_u16()?;
        let chunk_size = dec.read_u16()?;
        let width_chunks = dec.read_u32()?;
        let height_chunks = dec.read_u32()?;
        let topology = TopologyV1::from_u8(dec.read_u8()?)?;
        let scenario_id = dec.read_string_u32(MAX_SCENARIO_ID_BYTES, "scenario_id")?;
        let isa_version = dec.read_u32()?;
        let ruleset_version = dec.read_u32()?;
        let ruleset_hash = dec.read_digest()?;
        let determinism_profile =
            dec.read_string_u32(MAX_DETERMINISM_PROFILE_BYTES, "determinism_profile")?;
        dec.finish()?;
        if tick_rate_hz == 0 || chunk_size == 0 || width_chunks == 0 || height_chunks == 0 {
            return Err(ProtocolError::InvalidPayload(
                "world config contains zero dimensions/rates".to_owned(),
            ));
        }
        Ok(Self {
            schema_version,
            world_id,
            seed,
            tick_rate_hz,
            chunk_size,
            width_chunks,
            height_chunks,
            topology,
            scenario_id,
            isa_version,
            ruleset_version,
            ruleset_hash,
            determinism_profile,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        self.world_id.as_bytes().to_vec()
    }
}

// ---------------------------------------------------------------------------
// SchedulerStateV1
// ---------------------------------------------------------------------------

/// One subsystem phase accumulator, keyed by subsystem ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhaseAccumulatorV1 {
    pub subsystem: u16,
    pub value: i64,
}

/// One scheduled deterministic event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledEventV1 {
    pub due_tick: u64,
    pub sequence: u64,
    pub subsystem: u16,
    pub payload: Vec<u8>,
}

/// Scheduler tick/phase/accumulator/event/counter state (kind `SchedulerState`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerStateV1 {
    pub schema_version: u16,
    pub tick: u64,
    /// Simulation time as Q32.32 fixed-point seconds.
    pub sim_time_q32_32: i64,
    pub phase: u16,
    pub accumulators: Vec<PhaseAccumulatorV1>,
    pub scheduled_events: Vec<ScheduledEventV1>,
    pub next_cell_id: u64,
    pub next_bond_id: u64,
    pub next_organism_id: u64,
    pub next_lineage_id: u64,
    pub next_event_seq: u64,
}

impl SchedulerStateV1 {
    fn canonical_accumulators(&self) -> Result<Vec<PhaseAccumulatorV1>, ProtocolError> {
        let mut items = self.accumulators.clone();
        sort_by_canonical_key(&mut items, |a| a.subsystem);
        for pair in items.windows(2) {
            if pair[0].subsystem == pair[1].subsystem {
                return Err(ProtocolError::DuplicateEntry("scheduler accumulators"));
            }
        }
        if items.len() > MAX_ACCUMULATORS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "accumulators",
                actual: items.len() as u64,
                limit: MAX_ACCUMULATORS as u64,
            });
        }
        Ok(items)
    }

    fn canonical_events(&self) -> Result<Vec<ScheduledEventV1>, ProtocolError> {
        let mut items = self.scheduled_events.clone();
        sort_by_canonical_key(&mut items, |e| (e.due_tick, e.sequence));
        for pair in items.windows(2) {
            if pair[0].due_tick == pair[1].due_tick && pair[0].sequence == pair[1].sequence {
                return Err(ProtocolError::DuplicateEntry("scheduled events"));
            }
        }
        if items.len() > MAX_SCHEDULED_EVENTS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "scheduled_events",
                actual: items.len() as u64,
                limit: MAX_SCHEDULED_EVENTS as u64,
            });
        }
        Ok(items)
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::SchedulerState)?;
        let accumulators = self.canonical_accumulators()?;
        let events = self.canonical_events()?;
        let mut enc = Encoder::with_capacity(256);
        enc.write_u16(self.schema_version);
        enc.write_u64(self.tick);
        enc.write_i64(self.sim_time_q32_32);
        enc.write_u16(self.phase);
        enc.write_count_u32(accumulators.len(), MAX_ACCUMULATORS, "accumulators")?;
        for acc in &accumulators {
            enc.write_u16(acc.subsystem);
            enc.write_i64(acc.value);
        }
        enc.write_count_u32(events.len(), MAX_SCHEDULED_EVENTS, "scheduled_events")?;
        for event in &events {
            enc.write_u64(event.due_tick);
            enc.write_u64(event.sequence);
            enc.write_u16(event.subsystem);
            enc.write_len_bytes_u32(&event.payload, MAX_EVENT_PAYLOAD_BYTES, "event.payload")?;
        }
        enc.write_u64(self.next_cell_id);
        enc.write_u64(self.next_bond_id);
        enc.write_u64(self.next_organism_id);
        enc.write_u64(self.next_lineage_id);
        enc.write_u64(self.next_event_seq);
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::SchedulerState)?;
        let tick = dec.read_u64()?;
        let sim_time_q32_32 = dec.read_i64()?;
        let phase = dec.read_u16()?;

        let acc_count = dec.read_count_u32(MAX_ACCUMULATORS, "accumulators")?;
        dec.ensure_remaining(
            acc_count
                .checked_mul(10)
                .ok_or(ProtocolError::ArithmeticOverflow)?,
        )?;
        let mut accumulators = Vec::with_capacity(acc_count);
        for _ in 0..acc_count {
            accumulators.push(PhaseAccumulatorV1 {
                subsystem: dec.read_u16()?,
                value: dec.read_i64()?,
            });
        }
        validate_strictly_sorted_by(&accumulators, |a| a.subsystem, "scheduler accumulators")?;

        let event_count = dec.read_count_u32(MAX_SCHEDULED_EVENTS, "scheduled_events")?;
        dec.ensure_remaining(
            event_count
                .checked_mul(22)
                .ok_or(ProtocolError::ArithmeticOverflow)?,
        )?;
        let mut scheduled_events = Vec::with_capacity(event_count);
        for _ in 0..event_count {
            let due_tick = dec.read_u64()?;
            let sequence = dec.read_u64()?;
            let subsystem = dec.read_u16()?;
            let payload = dec
                .read_len_bytes_u32(MAX_EVENT_PAYLOAD_BYTES, "event.payload")?
                .to_vec();
            scheduled_events.push(ScheduledEventV1 {
                due_tick,
                sequence,
                subsystem,
                payload,
            });
        }
        validate_strictly_sorted_by(
            &scheduled_events,
            |e| (e.due_tick, e.sequence),
            "scheduled events",
        )?;

        let next_cell_id = dec.read_u64()?;
        let next_bond_id = dec.read_u64()?;
        let next_organism_id = dec.read_u64()?;
        let next_lineage_id = dec.read_u64()?;
        let next_event_seq = dec.read_u64()?;
        dec.finish()?;
        Ok(Self {
            schema_version,
            tick,
            sim_time_q32_32,
            phase,
            accumulators,
            scheduled_events,
            next_cell_id,
            next_bond_id,
            next_organism_id,
            next_lineage_id,
            next_event_seq,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }
}

// ---------------------------------------------------------------------------
// RngStateV1
// ---------------------------------------------------------------------------

/// One explicit PRNG stream state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RngStreamV1 {
    pub stream_id: u64,
    pub state: [u64; 4],
    pub counter: u64,
}

/// Complete PRNG algorithm/version and explicit stream states (kind `RngState`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RngStateV1 {
    pub schema_version: u16,
    pub algorithm_id: u16,
    pub algorithm_version: u16,
    pub streams: Vec<RngStreamV1>,
}

impl RngStateV1 {
    fn canonical_streams(&self) -> Result<Vec<RngStreamV1>, ProtocolError> {
        let mut streams = self.streams.clone();
        sort_by_canonical_key(&mut streams, |s| s.stream_id);
        for pair in streams.windows(2) {
            if pair[0].stream_id == pair[1].stream_id {
                return Err(ProtocolError::DuplicateEntry("rng streams"));
            }
        }
        if streams.len() > MAX_RNG_STREAMS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "streams",
                actual: streams.len() as u64,
                limit: MAX_RNG_STREAMS as u64,
            });
        }
        Ok(streams)
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::RngState)?;
        let streams = self.canonical_streams()?;
        let mut enc = Encoder::with_capacity(64 + streams.len() * 48);
        enc.write_u16(self.schema_version);
        enc.write_u16(self.algorithm_id);
        enc.write_u16(self.algorithm_version);
        enc.write_count_u32(streams.len(), MAX_RNG_STREAMS, "streams")?;
        for stream in &streams {
            enc.write_u64(stream.stream_id);
            for word in stream.state {
                enc.write_u64(word);
            }
            enc.write_u64(stream.counter);
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::RngState)?;
        let algorithm_id = dec.read_u16()?;
        let algorithm_version = dec.read_u16()?;
        let count = dec.read_count_u32(MAX_RNG_STREAMS, "streams")?;
        dec.ensure_remaining(
            count
                .checked_mul(48)
                .ok_or(ProtocolError::ArithmeticOverflow)?,
        )?;
        let mut streams = Vec::with_capacity(count);
        for _ in 0..count {
            let stream_id = dec.read_u64()?;
            let mut state = [0u64; 4];
            for word in &mut state {
                *word = dec.read_u64()?;
            }
            let counter = dec.read_u64()?;
            streams.push(RngStreamV1 {
                stream_id,
                state,
                counter,
            });
        }
        validate_strictly_sorted_by(&streams, |s| s.stream_id, "rng streams")?;
        dec.finish()?;
        Ok(Self {
            schema_version,
            algorithm_id,
            algorithm_version,
            streams,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }
}

// ---------------------------------------------------------------------------
// PhysicsStateV1
// ---------------------------------------------------------------------------

/// Persisted warm-start impulse for one bond.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysicsImpulseV1 {
    pub bond_id: u64,
    pub normal_impulse_q16_16: i32,
    pub tangent_impulse_q16_16: i32,
}

/// Persistent physics solver state (kind `PhysicsState`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysicsStateV1 {
    pub schema_version: u16,
    pub solver_version: u16,
    pub warm_start_impulses: Vec<PhysicsImpulseV1>,
}

impl PhysicsStateV1 {
    fn canonical_impulses(&self) -> Result<Vec<PhysicsImpulseV1>, ProtocolError> {
        let mut items = self.warm_start_impulses.clone();
        sort_by_canonical_key(&mut items, |i| i.bond_id);
        for pair in items.windows(2) {
            if pair[0].bond_id == pair[1].bond_id {
                return Err(ProtocolError::DuplicateEntry("physics warm-start impulses"));
            }
        }
        if items.len() > MAX_PHYSICS_IMPULSES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "warm_start_impulses",
                actual: items.len() as u64,
                limit: MAX_PHYSICS_IMPULSES as u64,
            });
        }
        Ok(items)
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::PhysicsState)?;
        let impulses = self.canonical_impulses()?;
        let mut enc = Encoder::with_capacity(16 + impulses.len() * 16);
        enc.write_u16(self.schema_version);
        enc.write_u16(self.solver_version);
        enc.write_count_u32(impulses.len(), MAX_PHYSICS_IMPULSES, "warm_start_impulses")?;
        for impulse in &impulses {
            enc.write_u64(impulse.bond_id);
            enc.write_i32(impulse.normal_impulse_q16_16);
            enc.write_i32(impulse.tangent_impulse_q16_16);
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::PhysicsState)?;
        let solver_version = dec.read_u16()?;
        let count = dec.read_count_u32(MAX_PHYSICS_IMPULSES, "warm_start_impulses")?;
        dec.ensure_remaining(
            count
                .checked_mul(16)
                .ok_or(ProtocolError::ArithmeticOverflow)?,
        )?;
        let mut warm_start_impulses = Vec::with_capacity(count);
        for _ in 0..count {
            warm_start_impulses.push(PhysicsImpulseV1 {
                bond_id: dec.read_u64()?,
                normal_impulse_q16_16: dec.read_i32()?,
                tangent_impulse_q16_16: dec.read_i32()?,
            });
        }
        validate_strictly_sorted_by(
            &warm_start_impulses,
            |i| i.bond_id,
            "physics warm-start impulses",
        )?;
        dec.finish()?;
        Ok(Self {
            schema_version,
            solver_version,
            warm_start_impulses,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }
}

// ---------------------------------------------------------------------------
// EvolutionStateV1
// ---------------------------------------------------------------------------

/// State of one evolution milestone detector (persisted to avoid duplicates).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneDetectorV1 {
    pub detector_id: u16,
    pub armed: bool,
    pub last_fired_tick: Option<u64>,
    pub observed_peak_q16_16: Option<i64>,
    pub cooldown_until_tick: u64,
}

/// Milestone detector state and branch high-water marks (kind `EvolutionState`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvolutionStateV1 {
    pub schema_version: u16,
    pub median_depth_high_water_q16_16: Option<i64>,
    pub max_depth_high_water: u32,
    pub detectors: Vec<MilestoneDetectorV1>,
}

impl EvolutionStateV1 {
    fn canonical_detectors(&self) -> Result<Vec<MilestoneDetectorV1>, ProtocolError> {
        let mut detectors = self.detectors.clone();
        sort_by_canonical_key(&mut detectors, |d| d.detector_id);
        for pair in detectors.windows(2) {
            if pair[0].detector_id == pair[1].detector_id {
                return Err(ProtocolError::DuplicateEntry("milestone detectors"));
            }
        }
        if detectors.len() > MAX_MILESTONE_DETECTORS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "detectors",
                actual: detectors.len() as u64,
                limit: MAX_MILESTONE_DETECTORS as u64,
            });
        }
        Ok(detectors)
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::EvolutionState)?;
        let detectors = self.canonical_detectors()?;
        let mut enc = Encoder::with_capacity(64 + detectors.len() * 32);
        enc.write_u16(self.schema_version);
        match self.median_depth_high_water_q16_16 {
            Some(v) => {
                enc.write_option_tag(true);
                enc.write_i64(v);
            }
            None => enc.write_option_tag(false),
        }
        enc.write_u32(self.max_depth_high_water);
        enc.write_count_u32(detectors.len(), MAX_MILESTONE_DETECTORS, "detectors")?;
        for detector in &detectors {
            enc.write_u16(detector.detector_id);
            enc.write_bool(detector.armed);
            match detector.last_fired_tick {
                Some(tick) => {
                    enc.write_option_tag(true);
                    enc.write_u64(tick);
                }
                None => enc.write_option_tag(false),
            }
            match detector.observed_peak_q16_16 {
                Some(v) => {
                    enc.write_option_tag(true);
                    enc.write_i64(v);
                }
                None => enc.write_option_tag(false),
            }
            enc.write_u64(detector.cooldown_until_tick);
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::EvolutionState)?;
        let median_depth_high_water_q16_16 = if dec.read_option_tag()? {
            Some(dec.read_i64()?)
        } else {
            None
        };
        let max_depth_high_water = dec.read_u32()?;
        let count = dec.read_count_u32(MAX_MILESTONE_DETECTORS, "detectors")?;
        let mut detectors = Vec::with_capacity(count);
        for _ in 0..count {
            let detector_id = dec.read_u16()?;
            let armed = dec.read_bool()?;
            let last_fired_tick = if dec.read_option_tag()? {
                Some(dec.read_u64()?)
            } else {
                None
            };
            let observed_peak_q16_16 = if dec.read_option_tag()? {
                Some(dec.read_i64()?)
            } else {
                None
            };
            let cooldown_until_tick = dec.read_u64()?;
            detectors.push(MilestoneDetectorV1 {
                detector_id,
                armed,
                last_fired_tick,
                observed_peak_q16_16,
                cooldown_until_tick,
            });
        }
        validate_strictly_sorted_by(&detectors, |d| d.detector_id, "milestone detectors")?;
        dec.finish()?;
        Ok(Self {
            schema_version,
            median_depth_high_water_q16_16,
            max_depth_high_water,
            detectors,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }
}

// ---------------------------------------------------------------------------
// CellPageV1
// ---------------------------------------------------------------------------

/// Sparse sorted cell IDs in one 4096-ID page plus dense columns (kind `CellPage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellPageV1 {
    pub schema_version: u16,
    pub start_id: u64,
    pub ids: Vec<u64>,
    pub pos_x_q16_16: Vec<i32>,
    pub pos_y_q16_16: Vec<i32>,
    pub vel_x_q16_16: Vec<i32>,
    pub vel_y_q16_16: Vec<i32>,
    pub orientation_q16_16: Vec<i32>,
    pub age_ticks: Vec<u32>,
    pub integrity_q16_16: Vec<i32>,
    pub energy_q16_16: Vec<i32>,
    pub resources_q16_16: Vec<i32>,
    pub phenotype_q16_16: Vec<i32>,
    pub genome_digests: Vec<Digest>,
}

impl CellPageV1 {
    pub fn empty(start_id: u64) -> Self {
        Self {
            schema_version: V1_SCHEMA_VERSION,
            start_id,
            ids: Vec::new(),
            pos_x_q16_16: Vec::new(),
            pos_y_q16_16: Vec::new(),
            vel_x_q16_16: Vec::new(),
            vel_y_q16_16: Vec::new(),
            orientation_q16_16: Vec::new(),
            age_ticks: Vec::new(),
            integrity_q16_16: Vec::new(),
            energy_q16_16: Vec::new(),
            resources_q16_16: Vec::new(),
            phenotype_q16_16: Vec::new(),
            genome_digests: Vec::new(),
        }
    }

    fn validate_columns(&self) -> Result<(), ProtocolError> {
        let count = self.ids.len();
        if count > PAGE_ID_SPAN as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "cell_page.ids",
                actual: count as u64,
                limit: PAGE_ID_SPAN,
            });
        }
        validate_page_ids(self.start_id, &self.ids)?;
        check_column_lengths(
            count,
            &[
                ("pos_x_q16_16", self.pos_x_q16_16.len()),
                ("pos_y_q16_16", self.pos_y_q16_16.len()),
                ("vel_x_q16_16", self.vel_x_q16_16.len()),
                ("vel_y_q16_16", self.vel_y_q16_16.len()),
                ("orientation_q16_16", self.orientation_q16_16.len()),
                ("age_ticks", self.age_ticks.len()),
                ("integrity_q16_16", self.integrity_q16_16.len()),
                ("energy_q16_16", self.energy_q16_16.len()),
                ("resources_q16_16", self.resources_q16_16.len()),
                ("phenotype_q16_16", self.phenotype_q16_16.len()),
                ("genome_digests", self.genome_digests.len()),
            ],
        )
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::CellPage)?;
        self.validate_columns()?;
        let count = self.ids.len();
        let mut enc = Encoder::with_capacity(16 + count * 80);
        enc.write_u16(self.schema_version);
        enc.write_u64(self.start_id);
        enc.write_count_u32(count, PAGE_ID_SPAN as usize, "cell_page.ids")?;
        write_u64_slice(&mut enc, &self.ids);
        write_i32_slice(&mut enc, &self.pos_x_q16_16);
        write_i32_slice(&mut enc, &self.pos_y_q16_16);
        write_i32_slice(&mut enc, &self.vel_x_q16_16);
        write_i32_slice(&mut enc, &self.vel_y_q16_16);
        write_i32_slice(&mut enc, &self.orientation_q16_16);
        write_u32_slice(&mut enc, &self.age_ticks);
        write_i32_slice(&mut enc, &self.integrity_q16_16);
        write_i32_slice(&mut enc, &self.energy_q16_16);
        write_i32_slice(&mut enc, &self.resources_q16_16);
        write_i32_slice(&mut enc, &self.phenotype_q16_16);
        for digest in &self.genome_digests {
            enc.write_digest(digest);
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::CellPage)?;
        let start_id = dec.read_u64()?;
        if !start_id.is_multiple_of(PAGE_ID_SPAN) {
            return Err(ProtocolError::InvalidPayload(format!(
                "cell page start_id {start_id} is not aligned to {PAGE_ID_SPAN}"
            )));
        }
        let count = dec.read_count_u32(PAGE_ID_SPAN as usize, "cell_page.ids")?;
        let min_bytes = count
            .checked_mul(80)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(min_bytes)?;
        let ids = read_u64_vec(&mut dec, count)?;
        validate_page_ids(start_id, &ids)?;
        let pos_x_q16_16 = read_i32_vec(&mut dec, count)?;
        let pos_y_q16_16 = read_i32_vec(&mut dec, count)?;
        let vel_x_q16_16 = read_i32_vec(&mut dec, count)?;
        let vel_y_q16_16 = read_i32_vec(&mut dec, count)?;
        let orientation_q16_16 = read_i32_vec(&mut dec, count)?;
        let age_ticks = read_u32_vec(&mut dec, count)?;
        let integrity_q16_16 = read_i32_vec(&mut dec, count)?;
        let energy_q16_16 = read_i32_vec(&mut dec, count)?;
        let resources_q16_16 = read_i32_vec(&mut dec, count)?;
        let phenotype_q16_16 = read_i32_vec(&mut dec, count)?;
        let mut genome_digests = Vec::with_capacity(count);
        for _ in 0..count {
            genome_digests.push(dec.read_digest()?);
        }
        dec.finish()?;
        Ok(Self {
            schema_version,
            start_id,
            ids,
            pos_x_q16_16,
            pos_y_q16_16,
            vel_x_q16_16,
            vel_y_q16_16,
            orientation_q16_16,
            age_ticks,
            integrity_q16_16,
            energy_q16_16,
            resources_q16_16,
            phenotype_q16_16,
            genome_digests,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        self.start_id.to_le_bytes().to_vec()
    }
}

// ---------------------------------------------------------------------------
// VmPageV1
// ---------------------------------------------------------------------------

/// Sparse sorted VM states in one 4096-ID page plus dense columns (kind `VmPage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmPageV1 {
    pub schema_version: u16,
    pub start_id: u64,
    pub ids: Vec<u64>,
    pub ip: Vec<u32>,
    pub active_gene: Vec<u32>,
    pub exec_state: Vec<u32>,
    pub fuel_q16_16: Vec<i32>,
    pub timers: Vec<u32>,
    pub memory: Vec<Vec<u8>>,
    pub epigenome: Vec<Vec<u8>>,
}

impl VmPageV1 {
    pub fn empty(start_id: u64) -> Self {
        Self {
            schema_version: V1_SCHEMA_VERSION,
            start_id,
            ids: Vec::new(),
            ip: Vec::new(),
            active_gene: Vec::new(),
            exec_state: Vec::new(),
            fuel_q16_16: Vec::new(),
            timers: Vec::new(),
            memory: Vec::new(),
            epigenome: Vec::new(),
        }
    }

    fn validate_columns(&self) -> Result<(), ProtocolError> {
        let count = self.ids.len();
        if count > PAGE_ID_SPAN as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "vm_page.ids",
                actual: count as u64,
                limit: PAGE_ID_SPAN,
            });
        }
        validate_page_ids(self.start_id, &self.ids)?;
        check_column_lengths(
            count,
            &[
                ("ip", self.ip.len()),
                ("active_gene", self.active_gene.len()),
                ("exec_state", self.exec_state.len()),
                ("fuel_q16_16", self.fuel_q16_16.len()),
                ("timers", self.timers.len()),
                ("memory", self.memory.len()),
                ("epigenome", self.epigenome.len()),
            ],
        )?;
        for blob in self.memory.iter().chain(self.epigenome.iter()) {
            if blob.len() > MAX_VM_BLOB_BYTES {
                return Err(ProtocolError::LengthLimitExceeded {
                    field: "vm_page.blob",
                    actual: blob.len() as u64,
                    limit: MAX_VM_BLOB_BYTES as u64,
                });
            }
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::VmPage)?;
        self.validate_columns()?;
        let count = self.ids.len();
        let mut enc = Encoder::with_capacity(64 + count * 32);
        enc.write_u16(self.schema_version);
        enc.write_u64(self.start_id);
        enc.write_count_u32(count, PAGE_ID_SPAN as usize, "vm_page.ids")?;
        write_u64_slice(&mut enc, &self.ids);
        write_u32_slice(&mut enc, &self.ip);
        write_u32_slice(&mut enc, &self.active_gene);
        write_u32_slice(&mut enc, &self.exec_state);
        write_i32_slice(&mut enc, &self.fuel_q16_16);
        write_u32_slice(&mut enc, &self.timers);
        for i in 0..count {
            enc.write_len_bytes_u32(&self.memory[i], MAX_VM_BLOB_BYTES, "vm.memory")?;
            enc.write_len_bytes_u32(&self.epigenome[i], MAX_VM_BLOB_BYTES, "vm.epigenome")?;
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::VmPage)?;
        let start_id = dec.read_u64()?;
        if !start_id.is_multiple_of(PAGE_ID_SPAN) {
            return Err(ProtocolError::InvalidPayload(format!(
                "vm page start_id {start_id} is not aligned to {PAGE_ID_SPAN}"
            )));
        }
        let count = dec.read_count_u32(PAGE_ID_SPAN as usize, "vm_page.ids")?;
        let min_bytes = count
            .checked_mul(36)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(min_bytes)?;
        let ids = read_u64_vec(&mut dec, count)?;
        validate_page_ids(start_id, &ids)?;
        let ip = read_u32_vec(&mut dec, count)?;
        let active_gene = read_u32_vec(&mut dec, count)?;
        let exec_state = read_u32_vec(&mut dec, count)?;
        let fuel_q16_16 = read_i32_vec(&mut dec, count)?;
        let timers = read_u32_vec(&mut dec, count)?;
        let mut memory = Vec::with_capacity(count);
        let mut epigenome = Vec::with_capacity(count);
        for _ in 0..count {
            let mem = dec
                .read_len_bytes_u32(MAX_VM_BLOB_BYTES, "vm.memory")?
                .to_vec();
            let epi = dec
                .read_len_bytes_u32(MAX_VM_BLOB_BYTES, "vm.epigenome")?
                .to_vec();
            memory.push(mem);
            epigenome.push(epi);
        }
        dec.finish()?;
        Ok(Self {
            schema_version,
            start_id,
            ids,
            ip,
            active_gene,
            exec_state,
            fuel_q16_16,
            timers,
            memory,
            epigenome,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        self.start_id.to_le_bytes().to_vec()
    }
}

// ---------------------------------------------------------------------------
// BondPageV1
// ---------------------------------------------------------------------------

/// Sparse sorted bonds in one 4096-ID page plus dense columns (kind `BondPage`).
/// Bonds are keyed by stable `BondId` range; endpoints are canonicalized so
/// `cell_a < cell_b`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BondPageV1 {
    pub schema_version: u16,
    pub start_id: u64,
    pub ids: Vec<u64>,
    pub cell_a: Vec<u64>,
    pub cell_b: Vec<u64>,
    pub rest_length_q16_16: Vec<i32>,
    pub stiffness_q16_16: Vec<i32>,
    pub transport_state: Vec<u16>,
    pub pending_signals: Vec<u32>,
    pub flags: Vec<u16>,
}

impl BondPageV1 {
    pub fn empty(start_id: u64) -> Self {
        Self {
            schema_version: V1_SCHEMA_VERSION,
            start_id,
            ids: Vec::new(),
            cell_a: Vec::new(),
            cell_b: Vec::new(),
            rest_length_q16_16: Vec::new(),
            stiffness_q16_16: Vec::new(),
            transport_state: Vec::new(),
            pending_signals: Vec::new(),
            flags: Vec::new(),
        }
    }

    fn validate_columns(&self) -> Result<(), ProtocolError> {
        let count = self.ids.len();
        if count > PAGE_ID_SPAN as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "bond_page.ids",
                actual: count as u64,
                limit: PAGE_ID_SPAN,
            });
        }
        validate_page_ids(self.start_id, &self.ids)?;
        check_column_lengths(
            count,
            &[
                ("cell_a", self.cell_a.len()),
                ("cell_b", self.cell_b.len()),
                ("rest_length_q16_16", self.rest_length_q16_16.len()),
                ("stiffness_q16_16", self.stiffness_q16_16.len()),
                ("transport_state", self.transport_state.len()),
                ("pending_signals", self.pending_signals.len()),
                ("flags", self.flags.len()),
            ],
        )?;
        for (a, b) in self.cell_a.iter().zip(self.cell_b.iter()) {
            if a >= b {
                return Err(ProtocolError::InvalidPayload(format!(
                    "bond endpoints must be canonical with cell_a < cell_b, got {a} and {b}"
                )));
            }
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::BondPage)?;
        self.validate_columns()?;
        let count = self.ids.len();
        let mut enc = Encoder::with_capacity(64 + count * 40);
        enc.write_u16(self.schema_version);
        enc.write_u64(self.start_id);
        enc.write_count_u32(count, PAGE_ID_SPAN as usize, "bond_page.ids")?;
        write_u64_slice(&mut enc, &self.ids);
        write_u64_slice(&mut enc, &self.cell_a);
        write_u64_slice(&mut enc, &self.cell_b);
        write_i32_slice(&mut enc, &self.rest_length_q16_16);
        write_i32_slice(&mut enc, &self.stiffness_q16_16);
        write_u16_slice(&mut enc, &self.transport_state);
        write_u32_slice(&mut enc, &self.pending_signals);
        write_u16_slice(&mut enc, &self.flags);
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::BondPage)?;
        let start_id = dec.read_u64()?;
        if !start_id.is_multiple_of(PAGE_ID_SPAN) {
            return Err(ProtocolError::InvalidPayload(format!(
                "bond page start_id {start_id} is not aligned to {PAGE_ID_SPAN}"
            )));
        }
        let count = dec.read_count_u32(PAGE_ID_SPAN as usize, "bond_page.ids")?;
        let min_bytes = count
            .checked_mul(40)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(min_bytes)?;
        let ids = read_u64_vec(&mut dec, count)?;
        validate_page_ids(start_id, &ids)?;
        let cell_a = read_u64_vec(&mut dec, count)?;
        let cell_b = read_u64_vec(&mut dec, count)?;
        for (a, b) in cell_a.iter().zip(cell_b.iter()) {
            if a >= b {
                return Err(ProtocolError::InvalidPayload(format!(
                    "bond endpoints must be canonical with cell_a < cell_b, got {a} and {b}"
                )));
            }
        }
        let rest_length_q16_16 = read_i32_vec(&mut dec, count)?;
        let stiffness_q16_16 = read_i32_vec(&mut dec, count)?;
        let transport_state = read_u16_vec(&mut dec, count)?;
        let pending_signals = read_u32_vec(&mut dec, count)?;
        let flags = read_u16_vec(&mut dec, count)?;
        dec.finish()?;
        Ok(Self {
            schema_version,
            start_id,
            ids,
            cell_a,
            cell_b,
            rest_length_q16_16,
            stiffness_q16_16,
            transport_state,
            pending_signals,
            flags,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        self.start_id.to_le_bytes().to_vec()
    }
}

// ---------------------------------------------------------------------------
// FieldTileV1
// ---------------------------------------------------------------------------

/// One 64×64 field/layer/chunk tile of Q16.16 values (kind `FieldTile`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldTileV1 {
    pub schema_version: u16,
    pub field_id: u16,
    pub layer: u16,
    pub chunk_x: i32,
    pub chunk_y: i32,
    pub values_q16_16: Vec<i32>,
}

impl FieldTileV1 {
    pub fn zeros(field_id: u16, layer: u16, chunk_x: i32, chunk_y: i32) -> Self {
        Self {
            schema_version: V1_SCHEMA_VERSION,
            field_id,
            layer,
            chunk_x,
            chunk_y,
            values_q16_16: vec![0; FIELD_TILE_VALUES],
        }
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::FieldTile)?;
        if self.values_q16_16.len() != FIELD_TILE_VALUES {
            return Err(ProtocolError::InvalidPayload(format!(
                "field tile has {} values, expected {FIELD_TILE_VALUES}",
                self.values_q16_16.len()
            )));
        }
        let mut enc = Encoder::with_capacity(14 + FIELD_TILE_VALUES * 4);
        enc.write_u16(self.schema_version);
        enc.write_u16(self.field_id);
        enc.write_u16(self.layer);
        enc.write_i32(self.chunk_x);
        enc.write_i32(self.chunk_y);
        write_i32_slice(&mut enc, &self.values_q16_16);
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::FieldTile)?;
        let field_id = dec.read_u16()?;
        let layer = dec.read_u16()?;
        let chunk_x = dec.read_i32()?;
        let chunk_y = dec.read_i32()?;
        let needed = FIELD_TILE_VALUES
            .checked_mul(4)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(needed)?;
        let values_q16_16 = read_i32_vec(&mut dec, FIELD_TILE_VALUES)?;
        dec.finish()?;
        Ok(Self {
            schema_version,
            field_id,
            layer,
            chunk_x,
            chunk_y,
            values_q16_16,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        let mut key = Vec::with_capacity(12);
        key.extend_from_slice(&self.field_id.to_le_bytes());
        key.extend_from_slice(&self.layer.to_le_bytes());
        key.extend_from_slice(&self.chunk_x.to_le_bytes());
        key.extend_from_slice(&self.chunk_y.to_le_bytes());
        key
    }
}

// ---------------------------------------------------------------------------
// GenomeV1
// ---------------------------------------------------------------------------

/// Canonical immutable genome bytes plus ISA version (kind `Genome`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenomeV1 {
    pub schema_version: u16,
    pub isa_version: u32,
    pub genome_bytes: Vec<u8>,
}

impl GenomeV1 {
    pub fn new(isa_version: u32, genome_bytes: Vec<u8>) -> Self {
        Self {
            schema_version: V1_SCHEMA_VERSION,
            isa_version,
            genome_bytes,
        }
    }

    /// Domain-separated genome digest used in the logical key.
    pub fn compute_genome_hash(isa_version: u32, genome_bytes: &[u8]) -> Digest {
        let mut hasher = blake3::Hasher::new();
        hasher.update(GENOME_KEY_DOMAIN);
        hasher.update(&isa_version.to_le_bytes());
        hasher.update(genome_bytes);
        Digest::from_bytes(*hasher.finalize().as_bytes())
    }

    /// Domain-separated genome digest used in the logical key.
    pub fn genome_hash(&self) -> Digest {
        Self::compute_genome_hash(self.isa_version, &self.genome_bytes)
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::Genome)?;
        let mut enc = Encoder::with_capacity(8 + self.genome_bytes.len());
        enc.write_u16(self.schema_version);
        enc.write_u32(self.isa_version);
        enc.write_len_bytes_u32(&self.genome_bytes, MAX_GENOME_BYTES, "genome_bytes")?;
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::Genome)?;
        let isa_version = dec.read_u32()?;
        let genome_bytes = dec
            .read_len_bytes_u32(MAX_GENOME_BYTES, "genome_bytes")?
            .to_vec();
        dec.finish()?;
        Ok(Self {
            schema_version,
            isa_version,
            genome_bytes,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        let mut key = Vec::with_capacity(36);
        key.extend_from_slice(&self.isa_version.to_le_bytes());
        key.extend_from_slice(self.genome_hash().as_bytes());
        key
    }
}

// ---------------------------------------------------------------------------
// LineageSegmentV1
// ---------------------------------------------------------------------------

/// One sealed lineage DAG record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageRecordV1 {
    pub lineage_id: u64,
    pub parent_lineage_id: Option<u64>,
    pub birth_tick: u64,
    pub birth_depth: u32,
    pub genome_digest: Digest,
    pub mutation_count: u32,
}

/// Immutable lineage segment (kind `LineageSegment`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageSegmentV1 {
    pub schema_version: u16,
    pub segment_id: u64,
    pub sealed: bool,
    pub records: Vec<LineageRecordV1>,
}

impl LineageSegmentV1 {
    fn canonical_records(&self) -> Result<Vec<LineageRecordV1>, ProtocolError> {
        let mut records = self.records.clone();
        sort_by_canonical_key(&mut records, |r| r.lineage_id);
        for pair in records.windows(2) {
            if pair[0].lineage_id == pair[1].lineage_id {
                return Err(ProtocolError::DuplicateEntry("lineage records"));
            }
        }
        if records.len() > MAX_SEGMENT_RECORDS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "lineage.records",
                actual: records.len() as u64,
                limit: MAX_SEGMENT_RECORDS as u64,
            });
        }
        Ok(records)
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::LineageSegment)?;
        let records = self.canonical_records()?;
        let mut enc = Encoder::with_capacity(64 + records.len() * 64);
        enc.write_u16(self.schema_version);
        enc.write_u64(self.segment_id);
        enc.write_bool(self.sealed);
        enc.write_count_u32(records.len(), MAX_SEGMENT_RECORDS, "lineage.records")?;
        for record in &records {
            enc.write_u64(record.lineage_id);
            match record.parent_lineage_id {
                Some(parent) => {
                    enc.write_option_tag(true);
                    enc.write_u64(parent);
                }
                None => enc.write_option_tag(false),
            }
            enc.write_u64(record.birth_tick);
            enc.write_u32(record.birth_depth);
            enc.write_digest(&record.genome_digest);
            enc.write_u32(record.mutation_count);
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::LineageSegment)?;
        let segment_id = dec.read_u64()?;
        let sealed = dec.read_bool()?;
        let count = dec.read_count_u32(MAX_SEGMENT_RECORDS, "lineage.records")?;
        let mut records = Vec::with_capacity(count);
        for _ in 0..count {
            let lineage_id = dec.read_u64()?;
            let parent_lineage_id = if dec.read_option_tag()? {
                Some(dec.read_u64()?)
            } else {
                None
            };
            let birth_tick = dec.read_u64()?;
            let birth_depth = dec.read_u32()?;
            let genome_digest = dec.read_digest()?;
            let mutation_count = dec.read_u32()?;
            records.push(LineageRecordV1 {
                lineage_id,
                parent_lineage_id,
                birth_tick,
                birth_depth,
                genome_digest,
                mutation_count,
            });
        }
        validate_strictly_sorted_by(&records, |r| r.lineage_id, "lineage records")?;
        dec.finish()?;
        Ok(Self {
            schema_version,
            segment_id,
            sealed,
            records,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        self.segment_id.to_le_bytes().to_vec()
    }
}

// ---------------------------------------------------------------------------
// JournalSegmentV1
// ---------------------------------------------------------------------------

/// One external-input journal record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalRecordV1 {
    pub tick: u64,
    pub phase: u16,
    pub sequence: u64,
    pub kind: u16,
    pub payload: Vec<u8>,
}

/// Sealed external-input journal segment (kind `JournalSegment`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalSegmentV1 {
    pub schema_version: u16,
    pub segment_id: u64,
    pub sealed: bool,
    pub first_sequence: u64,
    pub records: Vec<JournalRecordV1>,
}

impl JournalSegmentV1 {
    fn canonical_records(&self) -> Result<Vec<JournalRecordV1>, ProtocolError> {
        let mut records = self.records.clone();
        sort_by_canonical_key(&mut records, |r| r.sequence);
        for pair in records.windows(2) {
            if pair[0].sequence == pair[1].sequence {
                return Err(ProtocolError::DuplicateEntry("journal records"));
            }
        }
        if records.len() > MAX_SEGMENT_RECORDS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "journal.records",
                actual: records.len() as u64,
                limit: MAX_SEGMENT_RECORDS as u64,
            });
        }
        Ok(records)
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::JournalSegment)?;
        let records = self.canonical_records()?;
        let mut enc = Encoder::with_capacity(64 + records.len() * 32);
        enc.write_u16(self.schema_version);
        enc.write_u64(self.segment_id);
        enc.write_bool(self.sealed);
        enc.write_u64(self.first_sequence);
        enc.write_count_u32(records.len(), MAX_SEGMENT_RECORDS, "journal.records")?;
        for record in &records {
            enc.write_u64(record.tick);
            enc.write_u16(record.phase);
            enc.write_u64(record.sequence);
            enc.write_u16(record.kind);
            enc.write_len_bytes_u32(&record.payload, MAX_JOURNAL_RECORD_BYTES, "journal.payload")?;
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::JournalSegment)?;
        let segment_id = dec.read_u64()?;
        let sealed = dec.read_bool()?;
        let first_sequence = dec.read_u64()?;
        let count = dec.read_count_u32(MAX_SEGMENT_RECORDS, "journal.records")?;
        let mut records = Vec::with_capacity(count);
        for _ in 0..count {
            let tick = dec.read_u64()?;
            let phase = dec.read_u16()?;
            let sequence = dec.read_u64()?;
            let kind = dec.read_u16()?;
            let payload = dec
                .read_len_bytes_u32(MAX_JOURNAL_RECORD_BYTES, "journal.payload")?
                .to_vec();
            records.push(JournalRecordV1 {
                tick,
                phase,
                sequence,
                kind,
                payload,
            });
        }
        validate_strictly_sorted_by(&records, |r| r.sequence, "journal records")?;
        dec.finish()?;
        Ok(Self {
            schema_version,
            segment_id,
            sealed,
            first_sequence,
            records,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        self.segment_id.to_le_bytes().to_vec()
    }
}

// ---------------------------------------------------------------------------
// AnalyticsSegmentV1
// ---------------------------------------------------------------------------

/// Derived analytics segment (kind `AnalyticsSegment`, always optional for
/// authoritative state restoration).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyticsSegmentV1 {
    pub schema_version: u16,
    pub segment_id: u64,
    pub payload: Vec<u8>,
}

impl AnalyticsSegmentV1 {
    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::AnalyticsSegment)?;
        let mut enc = Encoder::with_capacity(16 + self.payload.len());
        enc.write_u16(self.schema_version);
        enc.write_u64(self.segment_id);
        enc.write_len_bytes_u32(
            &self.payload,
            MAX_ANALYTICS_SEGMENT_BYTES,
            "analytics.payload",
        )?;
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::AnalyticsSegment)?;
        let segment_id = dec.read_u64()?;
        let payload = dec
            .read_len_bytes_u32(MAX_ANALYTICS_SEGMENT_BYTES, "analytics.payload")?
            .to_vec();
        dec.finish()?;
        Ok(Self {
            schema_version,
            segment_id,
            payload,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        self.segment_id.to_le_bytes().to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_cell_page() -> CellPageV1 {
        CellPageV1 {
            schema_version: 1,
            start_id: 0,
            ids: vec![1, 2],
            pos_x_q16_16: vec![10, 20],
            pos_y_q16_16: vec![30, 40],
            vel_x_q16_16: vec![0, 1],
            vel_y_q16_16: vec![0, -1],
            orientation_q16_16: vec![0, 65536],
            age_ticks: vec![5, 6],
            integrity_q16_16: vec![65536, 65536],
            energy_q16_16: vec![100, 200],
            resources_q16_16: vec![7, 8],
            phenotype_q16_16: vec![9, 10],
            genome_digests: vec![Digest([1; 32]), Digest([2; 32])],
        }
    }

    #[test]
    fn cell_page_roundtrip_and_rejections() {
        let page = sample_cell_page();
        let bytes = page.encode_payload().unwrap();
        assert_eq!(CellPageV1::decode_payload(&bytes).unwrap(), page);

        let mut unsorted = page.clone();
        unsorted.ids = vec![2, 1];
        assert_eq!(
            unsorted.encode_payload().unwrap_err(),
            ProtocolError::NonCanonicalOrdering("page ids")
        );

        let mut dup = page.clone();
        dup.ids = vec![1, 1];
        assert_eq!(
            dup.encode_payload().unwrap_err(),
            ProtocolError::DuplicateEntry("page ids")
        );

        let mut bad_range = page.clone();
        bad_range.start_id = 1;
        assert!(matches!(
            bad_range.encode_payload().unwrap_err(),
            ProtocolError::InvalidPayload(_)
        ));
        bad_range.start_id = 0;
        bad_range.ids = vec![1, 4096];
        assert!(matches!(
            bad_range.encode_payload().unwrap_err(),
            ProtocolError::InvalidPayload(_)
        ));

        let mut bad_col = page.clone();
        bad_col.energy_q16_16.pop();
        assert!(matches!(
            bad_col.encode_payload().unwrap_err(),
            ProtocolError::InvalidPayload(_)
        ));

        let empty = CellPageV1::empty(4096);
        let empty_bytes = empty.encode_payload().unwrap();
        assert_eq!(CellPageV1::decode_payload(&empty_bytes).unwrap(), empty);
        assert_eq!(empty.logical_key(), 4096u64.to_le_bytes());
    }

    #[test]
    fn vm_bond_field_genome_roundtrip() {
        let vm = VmPageV1 {
            schema_version: 1,
            start_id: 0,
            ids: vec![1],
            ip: vec![4],
            active_gene: vec![2],
            exec_state: vec![0],
            fuel_q16_16: vec![123],
            timers: vec![9],
            memory: vec![vec![1, 2, 3]],
            epigenome: vec![vec![4, 5]],
        };
        let bytes = vm.encode_payload().unwrap();
        assert_eq!(VmPageV1::decode_payload(&bytes).unwrap(), vm);

        let bond = BondPageV1 {
            schema_version: 1,
            start_id: 0,
            ids: vec![3],
            cell_a: vec![1],
            cell_b: vec![2],
            rest_length_q16_16: vec![65536],
            stiffness_q16_16: vec![32768],
            transport_state: vec![1],
            pending_signals: vec![2],
            flags: vec![0],
        };
        let bytes = bond.encode_payload().unwrap();
        assert_eq!(BondPageV1::decode_payload(&bytes).unwrap(), bond);

        let mut bad_bond = bond.clone();
        bad_bond.cell_a = vec![2];
        bad_bond.cell_b = vec![1];
        assert!(matches!(
            bad_bond.encode_payload().unwrap_err(),
            ProtocolError::InvalidPayload(_)
        ));

        let mut tile = FieldTileV1::zeros(1, 2, -3, 4);
        tile.values_q16_16[0] = 65536;
        tile.values_q16_16[FIELD_TILE_VALUES - 1] = -1;
        let bytes = tile.encode_payload().unwrap();
        assert_eq!(bytes.len(), 14 + FIELD_TILE_VALUES * 4);
        assert_eq!(FieldTileV1::decode_payload(&bytes).unwrap(), tile);
        assert_eq!(tile.logical_key().len(), 12);
        let mut bad_tile = tile.clone();
        bad_tile.values_q16_16.pop();
        assert!(matches!(
            bad_tile.encode_payload().unwrap_err(),
            ProtocolError::InvalidPayload(_)
        ));

        let genome = GenomeV1::new(1, vec![0xde, 0xad, 0xbe, 0xef]);
        let bytes = genome.encode_payload().unwrap();
        assert_eq!(GenomeV1::decode_payload(&bytes).unwrap(), genome);
        assert_eq!(genome.logical_key().len(), 36);
        assert_ne!(
            genome.logical_key(),
            GenomeV1::new(2, genome.genome_bytes.clone()).logical_key()
        );
    }

    #[test]
    fn rng_scheduler_physics_evolution_canonicalize_maps() {
        let rng = RngStateV1 {
            schema_version: 1,
            algorithm_id: 1,
            algorithm_version: 1,
            streams: vec![
                RngStreamV1 {
                    stream_id: 2,
                    state: [2; 4],
                    counter: 20,
                },
                RngStreamV1 {
                    stream_id: 1,
                    state: [1; 4],
                    counter: 10,
                },
            ],
        };
        let mut rng_sorted = rng.clone();
        rng_sorted.streams.reverse();
        let b1 = rng.encode_payload().unwrap();
        assert_eq!(b1, rng_sorted.encode_payload().unwrap());
        let decoded = RngStateV1::decode_payload(&b1).unwrap();
        assert_eq!(decoded.streams[0].stream_id, 1);
        assert_eq!(decoded.streams[1].stream_id, 2);

        let sched = SchedulerStateV1 {
            schema_version: 1,
            tick: 10,
            sim_time_q32_32: 10 * (1 << 32),
            phase: 0,
            accumulators: vec![
                PhaseAccumulatorV1 {
                    subsystem: 2,
                    value: 5,
                },
                PhaseAccumulatorV1 {
                    subsystem: 1,
                    value: 7,
                },
            ],
            scheduled_events: vec![
                ScheduledEventV1 {
                    due_tick: 12,
                    sequence: 2,
                    subsystem: 1,
                    payload: vec![2],
                },
                ScheduledEventV1 {
                    due_tick: 12,
                    sequence: 1,
                    subsystem: 1,
                    payload: vec![1],
                },
            ],
            next_cell_id: 100,
            next_bond_id: 200,
            next_organism_id: 300,
            next_lineage_id: 400,
            next_event_seq: 3,
        };
        let mut sched_sorted = sched.clone();
        sched_sorted.accumulators.reverse();
        sched_sorted.scheduled_events.reverse();
        let b1 = sched.encode_payload().unwrap();
        assert_eq!(b1, sched_sorted.encode_payload().unwrap());
        let decoded = SchedulerStateV1::decode_payload(&b1).unwrap();
        assert_eq!(decoded.accumulators[0].subsystem, 1);
        assert_eq!(decoded.scheduled_events[0].sequence, 1);

        let physics = PhysicsStateV1 {
            schema_version: 1,
            solver_version: 1,
            warm_start_impulses: vec![
                PhysicsImpulseV1 {
                    bond_id: 2,
                    normal_impulse_q16_16: 1,
                    tangent_impulse_q16_16: 2,
                },
                PhysicsImpulseV1 {
                    bond_id: 1,
                    normal_impulse_q16_16: 3,
                    tangent_impulse_q16_16: 4,
                },
            ],
        };
        let mut physics_sorted = physics.clone();
        physics_sorted.warm_start_impulses.reverse();
        let bytes = physics.encode_payload().unwrap();
        assert_eq!(bytes, physics_sorted.encode_payload().unwrap());
        let decoded = PhysicsStateV1::decode_payload(&bytes).unwrap();
        assert_eq!(decoded.warm_start_impulses[0].bond_id, 1);

        let evolution = EvolutionStateV1 {
            schema_version: 1,
            median_depth_high_water_q16_16: Some(4 * 65536),
            max_depth_high_water: 9,
            detectors: vec![
                MilestoneDetectorV1 {
                    detector_id: 2,
                    armed: true,
                    last_fired_tick: Some(50),
                    observed_peak_q16_16: Some(100),
                    cooldown_until_tick: 1050,
                },
                MilestoneDetectorV1 {
                    detector_id: 1,
                    armed: false,
                    last_fired_tick: None,
                    observed_peak_q16_16: None,
                    cooldown_until_tick: 0,
                },
            ],
        };
        let mut evolution_sorted = evolution.clone();
        evolution_sorted.detectors.reverse();
        let bytes = evolution.encode_payload().unwrap();
        assert_eq!(bytes, evolution_sorted.encode_payload().unwrap());
        let decoded = EvolutionStateV1::decode_payload(&bytes).unwrap();
        assert_eq!(decoded.detectors[0].detector_id, 1);

        // Duplicate map keys are rejected, not silently collapsed.
        let mut bad_rng = rng.clone();
        bad_rng.streams.push(RngStreamV1 {
            stream_id: 1,
            state: [0; 4],
            counter: 0,
        });
        assert_eq!(
            bad_rng.encode_payload().unwrap_err(),
            ProtocolError::DuplicateEntry("rng streams")
        );
    }

    #[test]
    fn segments_roundtrip() {
        let lineage = LineageSegmentV1 {
            schema_version: 1,
            segment_id: 5,
            sealed: true,
            records: vec![
                LineageRecordV1 {
                    lineage_id: 2,
                    parent_lineage_id: Some(1),
                    birth_tick: 10,
                    birth_depth: 1,
                    genome_digest: Digest([7; 32]),
                    mutation_count: 3,
                },
                LineageRecordV1 {
                    lineage_id: 1,
                    parent_lineage_id: None,
                    birth_tick: 0,
                    birth_depth: 0,
                    genome_digest: Digest([6; 32]),
                    mutation_count: 0,
                },
            ],
        };
        let bytes = lineage.encode_payload().unwrap();
        let decoded = LineageSegmentV1::decode_payload(&bytes).unwrap();
        assert_eq!(decoded.records[0].lineage_id, 1);

        let journal = JournalSegmentV1 {
            schema_version: 1,
            segment_id: 9,
            sealed: true,
            first_sequence: 1,
            records: vec![
                JournalRecordV1 {
                    tick: 10,
                    phase: 1,
                    sequence: 2,
                    kind: 3,
                    payload: vec![9, 8],
                },
                JournalRecordV1 {
                    tick: 5,
                    phase: 0,
                    sequence: 1,
                    kind: 1,
                    payload: vec![],
                },
            ],
        };
        let bytes = journal.encode_payload().unwrap();
        let decoded = JournalSegmentV1::decode_payload(&bytes).unwrap();
        assert_eq!(decoded.records[0].sequence, 1);

        let analytics = AnalyticsSegmentV1 {
            schema_version: 1,
            segment_id: 4,
            payload: vec![1, 2, 3, 4],
        };
        let bytes = analytics.encode_payload().unwrap();
        assert_eq!(
            AnalyticsSegmentV1::decode_payload(&bytes).unwrap(),
            analytics
        );
    }
}
