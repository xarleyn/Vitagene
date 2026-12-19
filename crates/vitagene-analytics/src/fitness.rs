//! Fixed-point career fitness scorecards and two-axis Pareto fronts.
//!
//! This module is a pure, deterministic calculation layer over protocol career
//! records. It never touches simulation state and uses no floating point.
//!
//! # Public API for host/query code
//!
//! - [`metrics_for_career`] computes [`FitnessMetricsV1`] for one
//!   [`CellCareerSummary`].
//! - [`metrics_for_group`] aggregates metrics over a slice of careers (for
//!   example all recorded cells carrying one genome or lineage). The host is
//!   responsible for selecting/filtering the slice.
//! - [`career_age_ticks`] and [`career_observed_ticks`] expose age and observed
//!   exposure separately from completed lifespan.
//! - [`ParetoAxes`] selects two [`RankingMetric`] axes; [`ParetoAxes::default`]
//!   is `(Efficiency, Reproduction)`.
//! - [`pareto_keys`] / [`scorecard_pareto_keys`] map a row to its two axis
//!   keys; [`pareto_flags`] / [`pareto_flags_metrics`] /
//!   [`pareto_flags_from_keys`] build the boolean front mask.
//!
//! # Observation rules
//!
//! A record is **complete** when observation started at birth
//! (`observed_from == birth_tick`, i.e. [`CellCareerSummary::partial`] is
//! `false`). Partial records are excluded from every metric and from the
//! completed-lifespan aggregate; the host separately reports their count via
//! `ScorecardV1.partial`. A complete living cell is right-censored: it
//! contributes counters and observed exposure to ratios/rates, but never to
//! completed lifespan. Completed lifespan is aggregated only over complete
//! records with an observed death.
//!
//! `metrics_for_group` combines sums first and divides once (a ratio of
//! totals), not an average of per-career ratios. This is deterministic and
//! independent of input order. All missing/undefined observations produce
//! `None`, never a fabricated zero. Valid denominators with a zero numerator
//! produce `Some(0)`.
//!
//! # Metric formulas (raw counters unless noted)
//!
//! - `lifespan_ticks`: floor mean of `death_tick - birth_tick` over complete
//!   dead records; `None` when no completed life exists.
//! - `seconds_q16`: `lifespan_ticks / base_hz` in Q16.16 for a single career;
//!   for a group, `sum(completed ticks) / (dead_count * base_hz)` in Q16.16.
//!   `None` without completed deaths or when `base_hz == 0`.
//! - `efficiency_q16`: `useful_raw / (external_raw + chemical_raw)` in Q16.16,
//!   matching the documented energy efficiency `eta`; `None` when the
//!   denominator is zero.
//! - `matter_efficiency_q16`: `built_raw / converted_raw` in Q16.16 — share of
//!   reaction-input matter built into cell biomass/membrane; `None` when no
//!   matter was converted.
//! - `energy_per_child_raw`: `spent_raw() / offspring` (floor integer raw
//!   energy per child); `None` when `offspring == 0`.
//! - `matter_per_child_raw`: `converted_raw / offspring` (floor integer raw
//!   converted matter per child); `None` when `offspring == 0`.
//! - `energy_rate_q16`: `(useful_raw + prey_energy_raw) / observed_seconds` in
//!   unsigned Q48.16; `None` when observed ticks or `base_hz` is zero.
//! - `matter_rate_q16`: `built_raw / observed_seconds` in unsigned Q48.16; `None` when
//!   observed ticks or `base_hz` is zero.
//! - `reproduction_q16`: `offspring / observed_seconds` in Q16.16; `None` when
//!   observed ticks or `base_hz` is zero (zero offspring with positive
//!   exposure is `Some(0)`).
//! - `foraging_q16`: `(useful_raw + prey_energy_raw) /
//!   (external_raw + chemical_raw + spent_raw())` in Q16.16 — total acquired
//!   energy per total measured energy invested; `None` when the denominator is
//!   zero.
//! - `defense_q16`: `mitigated_raw / (mitigated_raw + damage_taken_raw)` in
//!   Q16.16 — share of incoming damage prevented; `None` when no damage was
//!   observed.
//! - `innovation_q16`: `(mutations + hgt_integrations) / observed_seconds` in
//!   Q16.16 — heritable novelty events (mutated offspring plus successful HGT
//!   integrations) per second; `None` when observed ticks or `base_hz` is
//!   zero.
//! - `absorption_success_q16`: `absorptions / absorb_attempts`.
//! - `attack_success_q16`: `attacks / attack_attempts`.
//! - `repair_success_q16`: `repairs / repair_attempts`.
//! - `transfer_success_q16`: `transfers / transfer_attempts`.
//!   Each success ratio is in Q16.16 and `None` when its attempt count is zero.
//!
//! `observed_ticks` for a complete record is `end_tick - birth_tick`, where
//! `end_tick` is the observed death tick or `now_tick` for a living cell.
//! Q16.16 values truncate toward zero and saturate at `Fx::MAX` raw
//! (`i32::MAX`); raw per-child values and unsigned Q48.16 flows saturate at
//! `u64::MAX`. Flow ranking uses the original ratios before quantization.
//!
//! # Pareto dominance
//!
//! Both axes are maximized. A valid point `A` dominates `B` when
//! `A.x >= B.x && A.y >= B.y && (A.x > B.x || A.y > B.y)`. Equal points are
//! mutually non-dominating and both stay on the front. A point with `None` on
//! either axis is never on the front and never dominates anything (missing
//! data is not treated as zero). The two-dimensional front is computed in
//! `O(n log n)` by sorting, independent of input order.

use vitagene_core::Fx;
use vitagene_protocol::career::CellCareerSummary;
use vitagene_protocol::sim_v2_queries::{FitnessMetricsV1, RankingMetric, ScorecardV1};

/// Largest representable non-negative Q16.16 raw value (`Fx::MAX`).
const MAX_Q16_RAW: u64 = i32::MAX as u64;

/// The two leaderboard axes used for Pareto dominance (both maximized).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParetoAxes {
    /// Horizontal axis.
    pub x: RankingMetric,
    /// Vertical axis.
    pub y: RankingMetric,
}

impl ParetoAxes {
    /// Builds an axis pair. Axes may be equal; the front then reduces to the
    /// maximum-value ties on that single ordered metric.
    pub const fn new(x: RankingMetric, y: RankingMetric) -> Self {
        Self { x, y }
    }
}

impl Default for ParetoAxes {
    /// Default Pareto view: Efficiency vs Reproduction.
    fn default() -> Self {
        Self {
            x: RankingMetric::Efficiency,
            y: RankingMetric::Reproduction,
        }
    }
}

/// Default axes constant for callers that prefer a `const`.
pub const DEFAULT_PARETO_AXES: ParetoAxes = ParetoAxes {
    x: RankingMetric::Efficiency,
    y: RankingMetric::Reproduction,
};

/// Age at the end of the record (`death_tick` or `now_tick`) minus
/// `birth_tick`, saturating at zero.
///
/// This includes living and partial records and is intentionally kept
/// separate from completed lifespan metrics.
pub fn career_age_ticks(career: &CellCareerSummary, now_tick: u64) -> u64 {
    let end = career.death.map_or(now_tick, |(death_tick, _)| death_tick);
    end.saturating_sub(career.birth_tick)
}

/// Observation exposure in ticks (`end_tick - observed_from`), saturating at
/// zero. For complete records this equals the age from birth; for partial
/// records it covers only the observed part.
pub fn career_observed_ticks(career: &CellCareerSummary, now_tick: u64) -> u64 {
    let end = career.death.map_or(now_tick, |(death_tick, _)| death_tick);
    end.saturating_sub(career.observed_from)
}

/// Exact floor of `numerator * 65536 / denominator` in Q16.16 raw units,
/// saturating at `Fx::MAX` raw. Returns `None` for a zero denominator.
fn q16_ratio(numerator: u128, denominator: u128) -> Option<u64> {
    wide_q16_ratio(numerator, denominator).map(|value| value.min(MAX_Q16_RAW))
}

/// Keep all 64 bits of the existing protocol field for flows in raw units/s.
fn wide_q16_ratio(numerator: u128, denominator: u128) -> Option<u64> {
    if denominator == 0 {
        return None;
    }
    let integer = numerator / denominator;
    let mut remainder = numerator % denominator;
    let mut fraction: u128 = 0;
    for _ in 0..Fx::FRAC_BITS {
        fraction <<= 1;
        // Compare 2 * remainder >= denominator without overflowing `u128`.
        if remainder >= denominator - remainder {
            remainder -= denominator - remainder;
            fraction |= 1;
        } else {
            remainder += remainder;
        }
    }
    let scale = 1u128 << Fx::FRAC_BITS;
    Some(clamp_u64(
        integer.saturating_mul(scale).saturating_add(fraction),
    ))
}

/// An exact nonnegative ordering key. Flow keys are in raw units per tick.
/// All rows in the same query share the same positive clock frequency.
#[derive(Clone, Copy, Debug)]
pub struct RankingKey(u128, u128);

impl Ord for RankingKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let (mut a, mut b) = (self.0, self.1);
        let (mut c, mut d) = (other.0, other.1);
        // Most products fit. For larger group totals, compare continued
        // fractions, swapping sides on inversion to preserve ordering.
        loop {
            if let (Some(left), Some(right)) = (a.checked_mul(d), c.checked_mul(b)) {
                return left.cmp(&right);
            }
            let order = (a / b).cmp(&(c / d));
            if !order.is_eq() {
                return order;
            }
            let (r, s) = (a % b, c % d);
            if r == 0 || s == 0 {
                return r.cmp(&s);
            }
            (a, b, c, d) = (d, s, b, r);
        }
    }
}

impl PartialOrd for RankingKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for RankingKey {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for RankingKey {}

/// Query-local flow totals. Excludes partial careers exactly as the metrics do.
#[derive(Clone, Copy, Debug)]
pub struct GroupFlows {
    energy: u128,
    matter: u128,
    ticks: u128,
}

impl GroupFlows {
    /// Compare only keys for the same metric within one snapshot.
    pub fn key(&self, score: &ScorecardV1, metric: RankingMetric) -> Option<RankingKey> {
        let value = score.key(metric)?;
        match metric {
            RankingMetric::EnergyRate if self.ticks > 0 => {
                Some(RankingKey(self.energy, self.ticks))
            }
            RankingMetric::MatterRate if self.ticks > 0 => {
                Some(RankingKey(self.matter, self.ticks))
            }
            _ => Some(RankingKey(u128::from(value), 1)),
        }
    }
}

fn clamp_u64(value: u128) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

fn sat_add(target: &mut u128, value: u128) {
    *target = target.saturating_add(value);
}

#[derive(Default)]
struct GroupAccumulator {
    complete_dead: u128,
    lifespan_ticks_sum: u128,
    observed_ticks_sum: u128,
    useful: u128,
    prey_energy: u128,
    external: u128,
    chemical: u128,
    built: u128,
    converted: u128,
    spent: u128,
    offspring: u128,
    mitigated: u128,
    damage_taken: u128,
    innovations: u128,
    absorb_attempts: u128,
    absorptions: u128,
    attack_attempts: u128,
    attacks: u128,
    repair_attempts: u128,
    repairs: u128,
    transfer_attempts: u128,
    transfers: u128,
}

impl GroupAccumulator {
    fn add(&mut self, career: &CellCareerSummary, now_tick: u64) {
        // Partial records miss early-life counters; never mix them into
        // completed-lifespan or lifetime-ratio aggregates.
        if career.partial() {
            return;
        }
        sat_add(
            &mut self.observed_ticks_sum,
            u128::from(career_observed_ticks(career, now_tick)),
        );
        if let Some((death_tick, _)) = career.death {
            self.complete_dead = self.complete_dead.saturating_add(1);
            sat_add(
                &mut self.lifespan_ticks_sum,
                u128::from(death_tick.saturating_sub(career.birth_tick)),
            );
        }
        let counts = &career.counts;
        sat_add(&mut self.useful, u128::from(counts.useful_raw));
        sat_add(&mut self.prey_energy, u128::from(counts.prey_energy_raw));
        sat_add(&mut self.external, u128::from(counts.external_raw));
        sat_add(&mut self.chemical, u128::from(counts.chemical_raw));
        sat_add(&mut self.built, u128::from(counts.built_raw));
        sat_add(&mut self.converted, u128::from(counts.converted_raw));
        sat_add(&mut self.spent, u128::from(counts.spent_raw()));
        sat_add(&mut self.offspring, u128::from(counts.offspring));
        sat_add(&mut self.mitigated, u128::from(counts.mitigated_raw));
        sat_add(&mut self.damage_taken, u128::from(counts.damage_taken_raw));
        sat_add(
            &mut self.innovations,
            u128::from(counts.mutations).saturating_add(u128::from(counts.hgt_integrations)),
        );
        sat_add(
            &mut self.absorb_attempts,
            u128::from(counts.absorb_attempts),
        );
        sat_add(&mut self.absorptions, u128::from(counts.absorptions));
        sat_add(
            &mut self.attack_attempts,
            u128::from(counts.attack_attempts),
        );
        sat_add(&mut self.attacks, u128::from(counts.attacks));
        sat_add(
            &mut self.repair_attempts,
            u128::from(counts.repair_attempts),
        );
        sat_add(&mut self.repairs, u128::from(counts.repairs));
        sat_add(
            &mut self.transfer_attempts,
            u128::from(counts.transfer_attempts),
        );
        sat_add(&mut self.transfers, u128::from(counts.transfers));
    }

    fn metrics(&self, base_hz: u32) -> FitnessMetricsV1 {
        let hz = u128::from(base_hz);
        let gain = self.useful.saturating_add(self.prey_energy);
        let consumed = self.external.saturating_add(self.chemical);
        let invested = consumed.saturating_add(self.spent);
        let time_ok = self.observed_ticks_sum > 0 && base_hz > 0;
        let flow = |numerator: u128| -> Option<u64> {
            if time_ok {
                wide_q16_ratio(numerator.saturating_mul(hz), self.observed_ticks_sum)
            } else {
                None
            }
        };

        let lifespan_ticks = self
            .lifespan_ticks_sum
            .checked_div(self.complete_dead)
            .map(clamp_u64);
        let seconds_q16 = if self.complete_dead > 0 && base_hz > 0 {
            q16_ratio(
                self.lifespan_ticks_sum,
                self.complete_dead.saturating_mul(hz),
            )
        } else {
            None
        };
        let energy_per_child_raw = self.spent.checked_div(self.offspring).map(clamp_u64);
        let matter_per_child_raw = self.converted.checked_div(self.offspring).map(clamp_u64);

        FitnessMetricsV1 {
            lifespan_ticks,
            seconds_q16,
            efficiency_q16: q16_ratio(self.useful, consumed),
            matter_efficiency_q16: q16_ratio(self.built, self.converted),
            energy_per_child_raw,
            matter_per_child_raw,
            energy_rate_q16: flow(gain),
            matter_rate_q16: flow(self.built),
            reproduction_q16: flow(self.offspring).map(|value| value.min(MAX_Q16_RAW)),
            foraging_q16: q16_ratio(gain, invested),
            defense_q16: q16_ratio(
                self.mitigated,
                self.mitigated.saturating_add(self.damage_taken),
            ),
            innovation_q16: flow(self.innovations).map(|value| value.min(MAX_Q16_RAW)),
            absorption_success_q16: q16_ratio(self.absorptions, self.absorb_attempts),
            attack_success_q16: q16_ratio(self.attacks, self.attack_attempts),
            repair_success_q16: q16_ratio(self.repairs, self.repair_attempts),
            transfer_success_q16: q16_ratio(self.transfers, self.transfer_attempts),
        }
    }
}

/// Computes scorecard metrics for one career record.
///
/// `now_tick` is the observation time used as the end of a living cell;
/// `base_hz` converts ticks to seconds and must be non-zero for time-based
/// metrics. Partial records return all-`None` metrics; see the module docs for
/// formulas and censoring rules.
pub fn metrics_for_career(
    career: &CellCareerSummary,
    now_tick: u64,
    base_hz: u32,
) -> FitnessMetricsV1 {
    metrics_for_group(std::slice::from_ref(career), now_tick, base_hz)
}

/// Aggregates scorecard metrics over a group of careers.
///
/// The host chooses the group/filter. Partial records are ignored; complete
/// living (right-censored) records contribute counters and observed exposure
/// to ratios/rates, while completed lifespan uses only complete dead records.
/// Group ratios divide sums (not averaged per-career ratios) and all output is
/// order-independent.
pub fn metrics_for_group(
    careers: &[CellCareerSummary],
    now_tick: u64,
    base_hz: u32,
) -> FitnessMetricsV1 {
    metrics_and_flows_for_group(careers, now_tick, base_hz).0
}

/// Collect presentation metrics and comparison inputs in a single pass.
pub fn metrics_and_flows_for_group(
    careers: &[CellCareerSummary],
    now_tick: u64,
    base_hz: u32,
) -> (FitnessMetricsV1, GroupFlows) {
    let mut accumulator = GroupAccumulator::default();
    for career in careers {
        accumulator.add(career, now_tick);
    }
    let flows = GroupFlows {
        energy: accumulator.useful.saturating_add(accumulator.prey_energy),
        matter: accumulator.built,
        ticks: accumulator.observed_ticks_sum,
    };
    (accumulator.metrics(base_hz), flows)
}

/// Returns the leaderboard key for one [`RankingMetric`] from fitness metrics.
///
/// `Age`, `Offspring`, `Actions` and `Mutations` are scorecard-level values
/// (max age / raw totals) rather than members of [`FitnessMetricsV1`], so this
/// function returns `None` for them; use [`scorecard_pareto_keys`] with a
/// [`ScorecardV1`] when those axes are needed.
pub fn metric_key(metrics: &FitnessMetricsV1, metric: RankingMetric) -> Option<u64> {
    use RankingMetric::*;
    match metric {
        Longevity => metrics.lifespan_ticks,
        Efficiency => metrics.efficiency_q16,
        Reproduction => metrics.reproduction_q16,
        Foraging => metrics.foraging_q16,
        Defense => metrics.defense_q16,
        Innovation => metrics.innovation_q16,
        EnergyRate => metrics.energy_rate_q16,
        MatterRate => metrics.matter_rate_q16,
        MatterEfficiency => metrics.matter_efficiency_q16,
        Age | Offspring | Actions | Mutations => None,
    }
}

/// Returns the `(x, y)` keys for a metrics row under the configured axes.
pub fn pareto_keys(metrics: &FitnessMetricsV1, axes: ParetoAxes) -> (Option<u64>, Option<u64>) {
    (metric_key(metrics, axes.x), metric_key(metrics, axes.y))
}

/// Returns the `(x, y)` keys for a scorecard row under the configured axes.
///
/// Uses [`ScorecardV1::key`] so `Age` (`max_age`) and raw totals
/// (`Offspring`, `Actions`, `Mutations`) are supported with the protocol's
/// partial-record policy.
pub fn scorecard_pareto_keys(
    scorecard: &ScorecardV1,
    axes: ParetoAxes,
) -> (Option<u64>, Option<u64>) {
    (scorecard.key(axes.x), scorecard.key(axes.y))
}

/// Computes Pareto-front flags for a slice of scorecard rows.
///
/// The result is aligned with `rows`; both axes are maximized. See the module
/// docs for dominance, tie and `None` handling.
pub fn pareto_flags(rows: &[ScorecardV1], axes: ParetoAxes) -> Vec<bool> {
    let keys: Vec<_> = rows
        .iter()
        .map(|row| scorecard_pareto_keys(row, axes))
        .collect();
    pareto_flags_from_keys(&keys)
}

/// Computes Pareto-front flags for a slice of fitness-metrics rows.
///
/// Metrics not present in [`FitnessMetricsV1`] yield `None` and are not on the
/// front; use [`pareto_flags`] for scorecard rows when those axes matter.
pub fn pareto_flags_metrics(rows: &[FitnessMetricsV1], axes: ParetoAxes) -> Vec<bool> {
    let keys: Vec<_> = rows.iter().map(|row| pareto_keys(row, axes)).collect();
    pareto_flags_from_keys(&keys)
}

/// Computes Pareto-front flags from precomputed two-axis keys.
///
/// A point with `None` on either axis is flagged `false` and does not dominate
/// other points. Equal points are all flagged `true`. Runtime is `O(n log n)`
/// and deterministic, independent of input order.
pub fn pareto_flags_from_keys(keys: &[(Option<u64>, Option<u64>)]) -> Vec<bool> {
    pareto_flags_ordered(keys)
}

/// Compute a front without first rounding exact query keys to wire values.
pub fn pareto_flags_ordered<T: Ord + Copy>(keys: &[(Option<T>, Option<T>)]) -> Vec<bool> {
    let mut flags = vec![false; keys.len()];
    let mut points: Vec<(T, T, usize)> = Vec::new();
    for (index, &(x, y)) in keys.iter().enumerate() {
        if let (Some(x), Some(y)) = (x, y) {
            points.push((x, y, index));
        }
    }
    // Descending x, then descending y, then original index for a stable order.
    points.sort_unstable_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    let mut max_y_higher_x: Option<T> = None;
    let mut start = 0usize;
    while start < points.len() {
        let x = points[start].0;
        let group_max_y = points[start].1;
        let mut cursor = start;
        while cursor < points.len() && points[cursor].0 == x {
            let (_, y, original) = points[cursor];
            let undominated_by_higher_x = match max_y_higher_x {
                Some(max_y) => y > max_y,
                None => true,
            };
            if y == group_max_y && undominated_by_higher_x {
                flags[original] = true;
            }
            cursor += 1;
        }
        max_y_higher_x = Some(match max_y_higher_x {
            Some(current) => current.max(group_max_y),
            None => group_max_y,
        });
        start = cursor;
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_flow_keys_compare_even_when_cross_products_overflow() {
        let m = u128::MAX;
        assert!(RankingKey(m - 1, m) > RankingKey(m - 2, m - 1));
        assert!(RankingKey(m, m - 1) < RankingKey(m - 1, m - 2));
        assert_eq!(RankingKey(m, m), RankingKey(m - 2, m - 2));
        assert_eq!(RankingKey(2, 6), RankingKey(1, 3));
        assert_eq!(wide_q16_ratio(m, 1), Some(u64::MAX));
    }

    #[test]
    fn q16_ratio_is_overflow_safe_for_u128_extremes() {
        assert_eq!(q16_ratio(0, 0), None);
        assert_eq!(q16_ratio(0, 5), Some(0));
        assert_eq!(q16_ratio(1, 2), Some(32_768));
        assert_eq!(q16_ratio(1, 3), Some(21_845));
        assert_eq!(q16_ratio(u128::MAX, 1), Some(MAX_Q16_RAW));
        assert_eq!(q16_ratio(u128::MAX, 2), Some(MAX_Q16_RAW));
        assert_eq!(q16_ratio(u128::MAX, u128::MAX), Some(65_536));
        assert_eq!(q16_ratio(u128::MAX, u128::MAX / 2), Some(131_072));
    }
}
