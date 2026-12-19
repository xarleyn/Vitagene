use super::*;

/// One crash-detector sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrashSampleV1 {
    pub tick: u64,
    pub population: u32,
}

impl CrashSampleV1 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.tick);
        enc.write_u32(self.population);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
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

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_bool(self.seen_life);
        enc.write_bool(self.emitted);
        enc.write_u32(self.last_nonzero_population);
        enc.write_bool(self.previous_positive);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.organism_id);
        enc.write_u64(self.start_tick);
        enc.write_u64(self.last_tick);
        enc.write_bool(self.reproduced);
        enc.write_u32(self.max_cell_count);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_bool(self.emitted);
        encode_detector_entries(
            enc,
            &self.streaks,
            "detector.multicellular.streaks",
            MulticellularStreakV1::encode_into,
        )
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.lineage_id);
        enc.write_u64(self.start_tick);
        enc.write_u64(self.last_tick);
        enc.write_i32(self.novelty_q16_16);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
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

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u16(self.category.as_u16());
        enc.write_u64(self.last_emitted_tick);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u16(self.category.as_u16());
        enc.write_u32(self.count);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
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

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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
