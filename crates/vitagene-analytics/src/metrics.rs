//! Deterministic population metrics and a bounded time series. All stored
//! values are integers or Q16.16 fixed point; no floating point is used.

use std::collections::{BTreeMap, VecDeque};

use vitagene_core::{BASE_TICK_HZ, Fx, OrganismId, STATISTICS_TICK_HZ, Tick};

use crate::derived::{effective_type_count, shannon_entropy_bits};
use crate::observation::{
    CellObservation, FieldTotal, PopulationSample, WorldObservation, canonicalize_field_totals,
};

/// Default analytics sampling interval in base ticks (1 Hz at 60 Hz base).
pub const DEFAULT_SAMPLE_INTERVAL_TICKS: u64 = BASE_TICK_HZ as u64 / STATISTICS_TICK_HZ as u64;

const P95_NUMERATOR: usize = 95;
const PERCENT_DENOMINATOR: usize = 100;

/// Per-organism size statistics computed from organism cell counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrganismSizeStats {
    /// Number of organisms (distinct organism identifiers).
    pub count: u32,
    /// Mean organism size in cells.
    pub mean: Fx,
    /// Median organism size in cells (fixed-point average for even counts).
    pub median: Fx,
    /// Largest organism size in cells.
    pub max: u32,
}

/// Derived population metrics for one observation sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopulationMetrics {
    /// Tick of the observation.
    pub tick: Tick,
    /// Number of living cells.
    pub cell_count: u32,
    /// Number of distinct organism identifiers (computed connected components).
    pub organism_count: u32,
    /// Number of distinct interned genome identifiers.
    pub unique_genomes: u32,
    /// Median birth depth of living cells, or `None` when empty.
    pub median_birth_depth: Option<Fx>,
    /// Exact doubled median birth depth (`lower + upper` for even counts),
    /// or `None` when empty.
    pub median_birth_depth_x2: Option<u64>,
    /// Nearest-rank 95th percentile birth depth, or `None` when empty.
    pub p95_birth_depth: Option<Fx>,
    /// Maximum birth depth of living cells, or `None` when empty.
    pub max_birth_depth: Option<u32>,
    /// Mean cell energy, or `None` when empty.
    pub mean_energy: Option<Fx>,
    /// Median cell energy, or `None` when empty.
    pub median_energy: Option<Fx>,
    /// Mean cell age in ticks (integer division), or `None` when empty.
    pub mean_age: Option<u64>,
    /// Simple diversity ratio: unique genomes per living cell, or `None` when empty.
    pub diversity: Option<Fx>,
    /// Gini-Simpson diversity `1 - sum(count_i^2) / N^2` in Q16.16, or `None`
    /// when empty.
    pub gini_simpson: Option<Fx>,
    /// Shannon entropy `H = -sum p_i log2 p_i` over genome counts in bits
    /// (Q16.16), or `None` when empty.
    pub shannon_entropy: Option<Fx>,
    /// Effective genome count `G_eff = 2^H` in Q16.16, or `None` when empty.
    pub effective_genomes: Option<Fx>,
    /// Optional per-organism size statistics, `None` when empty.
    pub organism_sizes: Option<OrganismSizeStats>,
    /// Canonical field totals (sorted by field identifier, duplicates merged).
    pub field_totals: Vec<FieldTotal>,
}

impl PopulationMetrics {
    /// Computes metrics from a borrowed world observation.
    pub fn from_observation(observation: &WorldObservation<'_>) -> Self {
        Self::from_parts(
            observation.tick,
            observation.cells,
            canonicalize_field_totals(observation.field_totals),
        )
    }

    /// Computes metrics from an owned sample.
    pub fn from_sample(sample: &PopulationSample) -> Self {
        Self::from_parts(
            sample.tick,
            &sample.cells,
            canonicalize_field_totals(&sample.field_totals),
        )
    }

    /// Computes metrics directly from cells without field totals.
    pub fn from_cells(tick: Tick, cells: &[CellObservation]) -> Self {
        Self::from_parts(tick, cells, Vec::new())
    }

    /// Creates empty metrics for a tick (no living cells, no median/quantiles).
    pub fn empty(tick: Tick) -> Self {
        Self::from_parts(tick, &[], Vec::new())
    }

    fn from_parts(tick: Tick, cells: &[CellObservation], field_totals: Vec<FieldTotal>) -> Self {
        if cells.is_empty() {
            return Self {
                tick,
                cell_count: 0,
                organism_count: 0,
                unique_genomes: 0,
                median_birth_depth: None,
                median_birth_depth_x2: None,
                p95_birth_depth: None,
                max_birth_depth: None,
                mean_energy: None,
                median_energy: None,
                mean_age: None,
                diversity: None,
                gini_simpson: None,
                shannon_entropy: None,
                effective_genomes: None,
                organism_sizes: None,
                field_totals,
            };
        }

        let cell_count_usize = cells.len();
        let cell_count = u32::try_from(cell_count_usize).unwrap_or(u32::MAX);

        let mut genome_counts: BTreeMap<vitagene_core::GenomeId, u64> = BTreeMap::new();
        let mut organisms: BTreeMap<OrganismId, u32> = BTreeMap::new();
        let mut depths: Vec<u32> = Vec::with_capacity(cell_count_usize);
        let mut energies: Vec<Fx> = Vec::with_capacity(cell_count_usize);
        let mut age_sum: u128 = 0;

        for cell in cells {
            *genome_counts.entry(cell.genome_id).or_insert(0) += 1;
            let size = organisms.entry(cell.organism_id).or_insert(0);
            *size = size.saturating_add(1);
            depths.push(cell.birth_depth);
            energies.push(cell.energy);
            age_sum += u128::from(cell.age);
        }

        depths.sort_unstable();
        energies.sort_unstable();

        let unique_genomes = u32::try_from(genome_counts.len()).unwrap_or(u32::MAX);
        let organism_count = u32::try_from(organisms.len()).unwrap_or(u32::MAX);

        let median_birth_depth = median_sorted_u32(&depths);
        let median_birth_depth_x2 = median_sorted_u32_x2(&depths);
        let p95_birth_depth = p95_sorted_u32(&depths);
        let max_birth_depth = depths.last().copied();

        let total_cells = i128::try_from(cell_count_usize).unwrap_or(i128::MAX);
        let total_sq = total_cells.saturating_mul(total_cells);
        let sum_squares: i128 = genome_counts
            .values()
            .map(|count| {
                let count = i128::from(*count);
                count.saturating_mul(count)
            })
            .sum();
        let gini_simpson =
            (total_sq > 0).then(|| fx_ratio(total_sq.saturating_sub(sum_squares), total_sq));

        let genome_count_values: Vec<u64> = genome_counts.values().copied().collect();
        let shannon_entropy = shannon_entropy_bits(&genome_count_values);
        let effective_genomes = shannon_entropy.map(effective_type_count);

        let mean_energy = fx_from_raw_mean(
            energies
                .iter()
                .map(|value| i128::from(value.to_raw()))
                .sum(),
            cell_count_usize,
        );
        let median_energy = median_sorted_fx(&energies);

        let mean_age_usize = age_sum / cell_count_usize as u128;
        let mean_age = Some(u64::try_from(mean_age_usize).unwrap_or(u64::MAX));

        let diversity = Some(fx_ratio(i128::from(unique_genomes), i128::from(cell_count)));

        let mut sizes: Vec<u32> = organisms.into_values().collect();
        sizes.sort_unstable();
        let size_sum: i128 = sizes.iter().map(|value| i128::from(*value)).sum();
        let organism_sizes = Some(OrganismSizeStats {
            count: organism_count,
            mean: fx_ratio(size_sum, i128::from(organism_count)),
            median: median_sorted_u32(&sizes).unwrap_or(Fx::ZERO),
            max: sizes.last().copied().unwrap_or(0),
        });

        Self {
            tick,
            cell_count,
            organism_count,
            unique_genomes,
            median_birth_depth,
            median_birth_depth_x2,
            p95_birth_depth,
            max_birth_depth,
            mean_energy,
            median_energy,
            mean_age,
            diversity,
            gini_simpson,
            shannon_entropy,
            effective_genomes,
            organism_sizes,
            field_totals,
        }
    }

    /// Converts metrics into a compact time-series row.
    pub fn to_row(&self) -> MetricRow {
        MetricRow::from_metrics(self)
    }
}

/// Compact fixed-size row stored by [`MetricsTimeSeries`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MetricRow {
    /// Tick of the sample.
    pub tick: Tick,
    /// Number of living cells.
    pub cell_count: u32,
    /// Number of distinct organism identifiers.
    pub organism_count: u32,
    /// Number of distinct genomes.
    pub unique_genomes: u32,
    /// Median birth depth (none when empty).
    pub median_birth_depth: Option<Fx>,
    /// Exact doubled median birth depth (none when empty).
    pub median_birth_depth_x2: Option<u64>,
    /// Nearest-rank p95 birth depth (none when empty).
    pub p95_birth_depth: Option<Fx>,
    /// Maximum birth depth (none when empty).
    pub max_birth_depth: Option<u32>,
    /// Mean cell energy (none when empty).
    pub mean_energy: Option<Fx>,
    /// Median cell energy (none when empty).
    pub median_energy: Option<Fx>,
    /// Mean cell age in ticks (none when empty).
    pub mean_age: Option<u64>,
    /// Simple diversity ratio (none when empty).
    pub diversity: Option<Fx>,
    /// Gini-Simpson diversity in Q16.16 (none when empty).
    pub gini_simpson: Option<Fx>,
    /// Shannon entropy of genome counts in bits, Q16.16 (none when empty).
    pub shannon_entropy: Option<Fx>,
    /// Effective genome count `2^H`, Q16.16 (none when empty).
    pub effective_genomes: Option<Fx>,
    /// Largest organism size in cells (none when empty).
    pub largest_organism_size: Option<u32>,
    /// Mean organism size in cells (none when empty).
    pub mean_organism_size: Option<Fx>,
}

impl MetricRow {
    /// Projects full metrics into a compact row.
    pub fn from_metrics(metrics: &PopulationMetrics) -> Self {
        Self {
            tick: metrics.tick,
            cell_count: metrics.cell_count,
            organism_count: metrics.organism_count,
            unique_genomes: metrics.unique_genomes,
            median_birth_depth: metrics.median_birth_depth,
            median_birth_depth_x2: metrics.median_birth_depth_x2,
            p95_birth_depth: metrics.p95_birth_depth,
            max_birth_depth: metrics.max_birth_depth,
            mean_energy: metrics.mean_energy,
            median_energy: metrics.median_energy,
            mean_age: metrics.mean_age,
            diversity: metrics.diversity,
            gini_simpson: metrics.gini_simpson,
            shannon_entropy: metrics.shannon_entropy,
            effective_genomes: metrics.effective_genomes,
            largest_organism_size: metrics.organism_sizes.map(|sizes| sizes.max),
            mean_organism_size: metrics.organism_sizes.map(|sizes| sizes.mean),
        }
    }
}

/// Append-only time series of compact metric rows.
///
/// Sampling cadence is configurable; [`MetricsTimeSeries::at_1hz`] uses the
/// 1 Hz analytics rate from the core specification. An optional row limit makes
/// the series a bounded ring buffer that drops the oldest row on overflow.
/// Rows are never reordered; iteration and export are chronological.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetricsTimeSeries {
    sample_interval_ticks: u64,
    max_rows: Option<usize>,
    rows: VecDeque<MetricRow>,
}

impl Default for MetricsTimeSeries {
    fn default() -> Self {
        Self::at_1hz()
    }
}

impl MetricsTimeSeries {
    /// Creates an unbounded series sampled on multiples of `sample_interval_ticks`.
    pub fn new(sample_interval_ticks: u64) -> Self {
        Self {
            sample_interval_ticks,
            max_rows: None,
            rows: VecDeque::new(),
        }
    }

    /// Creates an unbounded series sampled at the default 1 Hz cadence.
    pub fn at_1hz() -> Self {
        Self::new(DEFAULT_SAMPLE_INTERVAL_TICKS)
    }

    /// Creates a series bounded to at most `max_rows` rows (oldest dropped first).
    pub fn bounded(sample_interval_ticks: u64, max_rows: usize) -> Self {
        Self {
            sample_interval_ticks,
            max_rows: Some(max_rows),
            rows: VecDeque::new(),
        }
    }

    /// Sampling interval in ticks (zero means never auto-sample).
    pub const fn sample_interval_ticks(&self) -> u64 {
        self.sample_interval_ticks
    }

    /// Configured row limit, if bounded.
    pub const fn max_rows(&self) -> Option<usize> {
        self.max_rows
    }

    /// Number of stored rows.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Returns `true` when no rows are stored.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Chronological row iteration.
    pub fn iter(&self) -> impl Iterator<Item = &MetricRow> {
        self.rows.iter()
    }

    /// Last stored row, if any.
    pub fn last(&self) -> Option<&MetricRow> {
        self.rows.back()
    }

    /// Exports stored rows in chronological order.
    pub fn rows(&self) -> Vec<MetricRow> {
        self.rows.iter().copied().collect()
    }

    /// Removes all stored rows.
    pub fn clear(&mut self) {
        self.rows.clear();
    }

    /// Updates or clears the row limit, dropping oldest rows if needed.
    pub fn set_max_rows(&mut self, max_rows: Option<usize>) {
        self.max_rows = max_rows;
        if let Some(max) = max_rows {
            while self.rows.len() > max {
                self.rows.pop_front();
            }
        }
    }

    /// Returns `true` when a sample at `tick` should be taken now.
    ///
    /// Requires a non-zero interval, a tick that is a multiple of the interval,
    /// and a tick strictly after the last stored row (tick 0 is allowed as the
    /// first sample).
    pub fn should_sample(&self, tick: Tick) -> bool {
        if self.sample_interval_ticks == 0 || !tick.is_multiple_of(self.sample_interval_ticks) {
            return false;
        }
        self.last().is_none_or(|last| tick > last.tick)
    }

    /// Samples the observation when the cadence is due, returning the stored row.
    pub fn maybe_sample(&mut self, observation: &WorldObservation<'_>) -> Option<MetricRow> {
        if !self.should_sample(observation.tick) {
            return None;
        }
        let metrics = PopulationMetrics::from_observation(observation);
        Some(self.record_metrics(&metrics))
    }

    /// Pushes a row, enforcing the optional bound; returns the stored row.
    pub fn push_row(&mut self, row: MetricRow) -> MetricRow {
        if let Some(max) = self.max_rows {
            if max == 0 {
                return row;
            }
            while self.rows.len() >= max {
                self.rows.pop_front();
            }
        }
        self.rows.push_back(row);
        row
    }

    /// Converts metrics to a row, pushes it, and returns the stored row.
    pub fn record_metrics(&mut self, metrics: &PopulationMetrics) -> MetricRow {
        let row = MetricRow::from_metrics(metrics);
        self.push_row(row);
        row
    }
}

// --- Deterministic fixed-point quantile/mean helpers (shared with milestones) ---

pub(crate) fn clamp_fx_raw(value: i128) -> i32 {
    value.clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32
}

/// Computes `num / den` as a Q16.16 fixed-point value (real ratio).
pub(crate) fn fx_ratio(num: i128, den: i128) -> Fx {
    if den == 0 {
        return Fx::ZERO;
    }
    let scaled = (num * i128::from(Fx::ONE_RAW)) / den;
    Fx::from_raw(clamp_fx_raw(scaled))
}

/// Computes the mean of already-scaled Q16.16 raw values.
pub(crate) fn fx_from_raw_mean(sum_raw: i128, count: usize) -> Option<Fx> {
    if count == 0 {
        return None;
    }
    let raw = sum_raw / count as i128;
    Some(Fx::from_raw(clamp_fx_raw(raw)))
}

pub(crate) fn median_sorted_u32(sorted: &[u32]) -> Option<Fx> {
    if sorted.is_empty() {
        return None;
    }
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        Some(fx_ratio(i128::from(sorted[mid]), 1))
    } else {
        Some(fx_ratio(
            i128::from(sorted[mid - 1]) + i128::from(sorted[mid]),
            2,
        ))
    }
}

pub(crate) fn median_sorted_u32_x2(sorted: &[u32]) -> Option<u64> {
    let len = sorted.len();
    if len == 0 {
        return None;
    }
    let mid = len / 2;
    if len % 2 == 1 {
        Some(u64::from(sorted[mid]) * 2)
    } else {
        Some(u64::from(sorted[mid - 1]) + u64::from(sorted[mid]))
    }
}

pub(crate) fn p95_sorted_u32(sorted: &[u32]) -> Option<Fx> {
    if sorted.is_empty() {
        return None;
    }
    let index = p95_index(sorted.len());
    Some(fx_ratio(i128::from(sorted[index]), 1))
}

fn p95_index(len: usize) -> usize {
    debug_assert!(len > 0);
    let numerator = P95_NUMERATOR * len;
    let rank = numerator.div_ceil(PERCENT_DENOMINATOR).max(1);
    rank.saturating_sub(1).min(len - 1)
}

pub(crate) fn median_sorted_fx(sorted: &[Fx]) -> Option<Fx> {
    if sorted.is_empty() {
        return None;
    }
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        Some(sorted[mid])
    } else {
        let sum = i128::from(sorted[mid - 1].to_raw()) + i128::from(sorted[mid].to_raw());
        Some(Fx::from_raw(clamp_fx_raw(sum / 2)))
    }
}

/// Median of a slice of Q16.16 values; sorts a copy deterministically.
pub(crate) fn median_fx_values(values: &[Fx]) -> Option<Fx> {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    median_sorted_fx(&sorted)
}

/// Returns `(median, median_x2, max)` for a slice of birth depths.
pub(crate) fn depth_summary_x2(depths: &[u32]) -> (Option<Fx>, Option<u64>, Option<u32>) {
    if depths.is_empty() {
        return (None, None, None);
    }
    let mut sorted = depths.to_vec();
    sorted.sort_unstable();
    (
        median_sorted_u32(&sorted),
        median_sorted_u32_x2(&sorted),
        sorted.last().copied(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use vitagene_core::{CellId, GenomeId};

    fn cell(
        id: u64,
        genome: u64,
        organism: u64,
        depth: u32,
        energy: Fx,
        age: u64,
    ) -> CellObservation {
        CellObservation {
            cell_id: CellId(id),
            genome_id: GenomeId(genome),
            organism_id: OrganismId(organism),
            birth_depth: depth,
            energy,
            age,
            kind: 0,
        }
    }

    #[test]
    fn empty_metrics_have_no_median_or_quantiles() {
        let metrics = PopulationMetrics::empty(Tick(5));
        assert_eq!(metrics.tick, Tick(5));
        assert_eq!(metrics.cell_count, 0);
        assert_eq!(metrics.organism_count, 0);
        assert_eq!(metrics.unique_genomes, 0);
        assert_eq!(metrics.median_birth_depth, None);
        assert_eq!(metrics.median_birth_depth_x2, None);
        assert_eq!(metrics.p95_birth_depth, None);
        assert_eq!(metrics.max_birth_depth, None);
        assert_eq!(metrics.mean_energy, None);
        assert_eq!(metrics.median_energy, None);
        assert_eq!(metrics.mean_age, None);
        assert_eq!(metrics.diversity, None);
        assert_eq!(metrics.gini_simpson, None);
        assert_eq!(metrics.shannon_entropy, None);
        assert_eq!(metrics.effective_genomes, None);
        assert_eq!(metrics.organism_sizes, None);
        assert!(metrics.field_totals.is_empty());
    }

    #[test]
    fn metrics_cover_population_energy_age_diversity_and_organisms() {
        let cells = vec![
            cell(1, 10, 100, 1, Fx::from_int(2), 10),
            cell(2, 10, 100, 1, Fx::from_int(4), 20),
            cell(3, 20, 200, 3, Fx::from_int(3), 40),
            cell(4, 30, 200, 5, Fx::from_int(5), 50),
        ];
        let totals = [
            FieldTotal {
                field_id: 2,
                total: Fx::from_int(7),
            },
            FieldTotal {
                field_id: 1,
                total: Fx::from_int(3),
            },
        ];
        let obs = WorldObservation::new(Tick(60), &cells).with_field_totals(&totals);
        let metrics = PopulationMetrics::from_observation(&obs);

        assert_eq!(metrics.cell_count, 4);
        assert_eq!(metrics.organism_count, 2);
        assert_eq!(metrics.unique_genomes, 3);
        // Birth depths [1, 1, 3, 5]: median (1+3)/2 = 2 (exact x2 = 4), p95 rank 4 -> 5.
        assert_eq!(metrics.median_birth_depth, Some(Fx::from_int(2)));
        assert_eq!(metrics.median_birth_depth_x2, Some(4));
        assert_eq!(metrics.p95_birth_depth, Some(Fx::from_int(5)));
        assert_eq!(metrics.max_birth_depth, Some(5));
        // Mean energy (2+4+3+5)/4 = 3.5, median (3+4)/2 = 3.5.
        assert_eq!(metrics.mean_energy, Some(Fx::from_ratio(7, 2)));
        assert_eq!(metrics.median_energy, Some(Fx::from_ratio(7, 2)));
        // Mean age (10+20+40+50)/4 = 30.
        assert_eq!(metrics.mean_age, Some(30));
        // Diversity 3 / 4 = 0.75.
        assert_eq!(metrics.diversity, Some(Fx::from_ratio(3, 4)));
        // Genome counts are [2, 1, 1] over N=4: 1 - (4+1+1)/16 = 10/16 = 0.625.
        assert_eq!(metrics.gini_simpson, Some(Fx::from_ratio(5, 8)));
        // H = 0.5*1 + 2*0.25*2 = 1.5 bits; G_eff = 2^1.5 ~= 2.828427.
        assert_eq!(metrics.shannon_entropy, Some(Fx::from_ratio(3, 2)));
        let g_eff = metrics.effective_genomes.expect("effective genomes");
        assert!((i64::from(g_eff.to_raw()) - 185_364).abs() <= 8);
        let sizes = metrics.organism_sizes.expect("sizes");
        assert_eq!(sizes.count, 2);
        assert_eq!(sizes.mean, Fx::from_int(2));
        assert_eq!(sizes.median, Fx::from_int(2));
        assert_eq!(sizes.max, 2);
        assert_eq!(metrics.field_totals.len(), 2);
        assert_eq!(metrics.field_totals[0].field_id, 1);
        assert_eq!(metrics.field_totals[1].field_id, 2);

        let row = metrics.to_row();
        assert_eq!(row.tick, Tick(60));
        assert_eq!(row.cell_count, 4);
        assert_eq!(row.organism_count, 2);
        assert_eq!(row.unique_genomes, 3);
        assert_eq!(row.median_birth_depth, Some(Fx::from_int(2)));
        assert_eq!(row.median_birth_depth_x2, Some(4));
        assert_eq!(row.p95_birth_depth, Some(Fx::from_int(5)));
        assert_eq!(row.max_birth_depth, Some(5));
        assert_eq!(row.mean_energy, Some(Fx::from_ratio(7, 2)));
        assert_eq!(row.median_energy, Some(Fx::from_ratio(7, 2)));
        assert_eq!(row.mean_age, Some(30));
        assert_eq!(row.diversity, Some(Fx::from_ratio(3, 4)));
        assert_eq!(row.gini_simpson, Some(Fx::from_ratio(5, 8)));
        assert_eq!(row.shannon_entropy, Some(Fx::from_ratio(3, 2)));
        assert_eq!(row.effective_genomes, metrics.effective_genomes);
        assert_eq!(row.largest_organism_size, Some(2));
        assert_eq!(row.mean_organism_size, Some(Fx::from_int(2)));

        let sample = PopulationSample::from_observation(&obs);
        assert_eq!(PopulationMetrics::from_sample(&sample), metrics);
    }

    #[test]
    fn organism_size_mean_is_fixed_point_and_handles_uneven_groups() {
        let cells = vec![
            cell(1, 1, 10, 0, Fx::ONE, 1),
            cell(2, 1, 10, 0, Fx::ONE, 1),
            cell(3, 1, 10, 0, Fx::ONE, 1),
            cell(4, 2, 20, 0, Fx::ONE, 1),
        ];
        let metrics = PopulationMetrics::from_cells(Tick(0), &cells);
        let sizes = metrics.organism_sizes.expect("sizes");
        assert_eq!(sizes.count, 2);
        // sizes [1, 3]: mean 2, median 2, max 3.
        assert_eq!(sizes.mean, Fx::from_int(2));
        assert_eq!(sizes.median, Fx::from_int(2));
        assert_eq!(sizes.max, 3);
    }

    #[test]
    fn time_series_samples_at_1hz_and_respects_bound() {
        let mut series = MetricsTimeSeries::at_1hz();
        assert_eq!(series.sample_interval_ticks(), 60);
        assert!(series.is_empty());
        assert_eq!(
            series.maybe_sample(&WorldObservation::new(Tick(30), &[])),
            None
        );
        let row0 = series
            .maybe_sample(&WorldObservation::new(Tick(0), &[]))
            .expect("tick 0 sampled");
        assert_eq!(row0.tick, Tick(0));
        assert_eq!(row0.median_birth_depth, None);
        // Repeating the same tick does not duplicate the sample.
        assert_eq!(
            series.maybe_sample(&WorldObservation::new(Tick(0), &[])),
            None
        );
        assert!(
            series
                .maybe_sample(&WorldObservation::new(Tick(60), &[]))
                .is_some()
        );
        assert_eq!(series.len(), 2);
        assert_eq!(series.rows()[0].tick, Tick(0));
        assert_eq!(series.rows()[1].tick, Tick(60));

        let mut bounded = MetricsTimeSeries::bounded(10, 2);
        for tick in [0, 10, 20, 30] {
            assert!(
                bounded
                    .maybe_sample(&WorldObservation::new(Tick(tick), &[]))
                    .is_some()
            );
        }
        assert_eq!(bounded.len(), 2);
        let ticks: Vec<u64> = bounded.iter().map(|row| row.tick.get()).collect();
        assert_eq!(ticks, vec![20, 30]);
        bounded.set_max_rows(Some(1));
        assert_eq!(bounded.len(), 1);
        assert_eq!(bounded.last().unwrap().tick, Tick(30));
        bounded.set_max_rows(None);
        assert_eq!(bounded.max_rows(), None);
        bounded.clear();
        assert!(bounded.is_empty());

        let never = MetricsTimeSeries::new(0);
        assert!(!never.should_sample(Tick(0)));
        assert_eq!(
            never
                .clone()
                .maybe_sample(&WorldObservation::new(Tick(0), &[])),
            None
        );
    }

    #[test]
    fn even_energy_median_truncates_deterministically() {
        let cells = vec![
            cell(1, 1, 1, 0, Fx::from_raw(1), 0),
            cell(2, 2, 2, 0, Fx::from_raw(2), 0),
        ];
        let metrics = PopulationMetrics::from_cells(Tick(0), &cells);
        // (1 + 2) / 2 = 1.5 raw, truncated toward zero to 1 raw.
        assert_eq!(metrics.median_energy, Some(Fx::from_raw(1)));
        assert_eq!(metrics.mean_energy, Some(Fx::from_raw(1)));
        // Depth median (0+0)/2 = 0, Gini 1 - (1+1)/4 = 0.5 for two unique genomes.
        assert_eq!(metrics.median_birth_depth_x2, Some(0));
        assert_eq!(metrics.gini_simpson, Some(Fx::from_ratio(1, 2)));
    }

    #[test]
    fn toy_twenty_cell_population_metrics_formulas() {
        // Counts A=10, B=6, C=2, D=2 with depths 2..6 as in docs toy example.
        let mut cells = Vec::new();
        let mut id = 1u64;
        let mut push = |genome: u64, depth: u32, count: usize| {
            for _ in 0..count {
                cells.push(cell(id, genome, id, depth, Fx::ONE, 0));
                id += 1;
            }
        };
        push(1, 2, 4);
        push(1, 3, 4);
        push(1, 4, 2);
        push(2, 4, 4);
        push(2, 5, 2);
        push(3, 5, 2);
        push(4, 6, 2);
        let metrics = PopulationMetrics::from_cells(Tick(0), &cells);
        assert_eq!(metrics.cell_count, 20);
        assert_eq!(metrics.unique_genomes, 4);
        assert_eq!(metrics.median_birth_depth, Some(Fx::from_int(4)));
        assert_eq!(metrics.median_birth_depth_x2, Some(8));
        // 1 - (100 + 36 + 4 + 4) / 400 = 256/400 = 0.64.
        assert_eq!(metrics.gini_simpson, Some(Fx::from_ratio(16, 25)));
        assert_eq!(metrics.gini_simpson, Some(Fx::from_ratio(64, 100)));
        // Shannon H for counts 10, 6, 2, 2 is ~1.685475 bits; 2^H ~= 3.217137.
        let h = metrics.shannon_entropy.expect("shannon entropy");
        assert!((i64::from(h.to_raw()) - 110_459).abs() <= 2);
        let g_eff = metrics.effective_genomes.expect("effective genomes");
        assert!((i64::from(g_eff.to_raw()) - 210_794).abs() <= 8);
    }

    #[test]
    fn single_genome_population_has_zero_entropy_and_one_effective_genome() {
        let cells = vec![cell(1, 7, 1, 0, Fx::ONE, 0), cell(2, 7, 1, 0, Fx::ONE, 0)];
        let metrics = PopulationMetrics::from_cells(Tick(0), &cells);
        assert_eq!(metrics.shannon_entropy, Some(Fx::ZERO));
        assert_eq!(metrics.effective_genomes, Some(Fx::ONE));
        assert_eq!(metrics.to_row().effective_genomes, Some(Fx::ONE));
        // Deterministic repeat.
        assert_eq!(PopulationMetrics::from_cells(Tick(0), &cells), metrics);
    }

    #[test]
    fn large_birth_depths_keep_exact_doubled_median() {
        let cells = vec![
            cell(1, 1, 1, 40_000, Fx::ONE, 0),
            cell(2, 1, 1, 50_000, Fx::ONE, 0),
        ];
        let metrics = PopulationMetrics::from_cells(Tick(0), &cells);
        assert_eq!(metrics.median_birth_depth_x2, Some(90_000));
        assert_eq!(metrics.median_birth_depth, Some(Fx::MAX));
        assert_eq!(metrics.to_row().median_birth_depth_x2, Some(90_000));
    }
}
