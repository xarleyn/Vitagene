use super::*;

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

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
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

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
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

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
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

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.lineage_id);
        enc.write_i32(self.high_water_q16_16);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.lineage_id);
        enc.write_u32(self.threshold);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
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

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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
