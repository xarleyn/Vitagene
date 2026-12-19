use super::*;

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
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u16(self.field_id);
        enc.write_i32(self.total_q16_16);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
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

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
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

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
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
