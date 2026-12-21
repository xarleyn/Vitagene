use super::*;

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
