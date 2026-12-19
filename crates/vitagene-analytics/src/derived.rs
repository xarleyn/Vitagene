//! Derived diversity, complexity, energetics and lifecycle formulas from
//! `docs/07-evolution-analytics.md` §7.4.
//!
//! Every value is computed deterministically from integers or Q16.16 fixed
//! point. Intermediate logarithms and exponentiations use 40 fractional bits
//! and are rounded once to Q16.16 at the public boundary. Nothing here feeds
//! back into the simulation.

use vitagene_core::{BASE_TICK_HZ, Fx, Tick};

use crate::metrics::{clamp_fx_raw, fx_ratio};

/// Fractional bits used by internal `log2` / `2^x` calculations.
const MATH_FRAC_BITS: u32 = 40;
/// `1.0` in the internal Q40 fixed-point representation.
const MATH_ONE: u128 = 1u128 << MATH_FRAC_BITS;
/// Largest exponent representable without saturating Q16.16: `2^15 = 32768`
/// already exceeds [`Fx::MAX`].
const MAX_FX_EXPONENT: i32 = 15;

/// Computes `log2(value)` for a positive integer in internal Q40 fixed point.
///
/// The mantissa is normalized to `[1, 2)` and its fractional bits are
/// extracted with repeated squaring using pure `u128` arithmetic.
fn log2_q40(value: u64) -> i128 {
    debug_assert!(value > 0);
    let integer_part = 63 - value.leading_zeros();
    let mut mantissa = (u128::from(value) << MATH_FRAC_BITS) >> integer_part;
    let mut fraction = 0u64;
    for _ in 0..MATH_FRAC_BITS {
        fraction <<= 1;
        mantissa = (mantissa * mantissa) >> MATH_FRAC_BITS;
        if mantissa >= (2u128 << MATH_FRAC_BITS) {
            fraction |= 1;
            mantissa >>= 1;
        }
    }
    (i128::from(integer_part) << MATH_FRAC_BITS) | i128::from(fraction)
}

/// Rounds a Q40 value to Q16.16 (half away from zero) with saturation.
fn q40_to_fx(value: i128) -> Fx {
    let shift = MATH_FRAC_BITS - Fx::FRAC_BITS;
    let half = 1i128 << (shift - 1);
    let rounded = if value >= 0 {
        (value + half) >> shift
    } else {
        -((-value + half) >> shift)
    };
    Fx::from_raw(clamp_fx_raw(rounded))
}

/// Floor integer square root of an unsigned 128-bit value.
fn isqrt_u128(value: u128) -> u128 {
    if value < 2 {
        return value;
    }
    let bits = 128 - value.leading_zeros();
    let mut estimate = 1u128 << bits.div_ceil(2);
    loop {
        let next = (estimate + value / estimate) / 2;
        if next >= estimate {
            return estimate;
        }
        estimate = next;
    }
}

/// Shannon entropy `H = -sum p_i log2 p_i` in bits, Q16.16.
///
/// `counts` are non-negative type counts (for genomes, counts of cells per
/// `GenomeId`). Zero entries are ignored. Returns `None` when the total count
/// is zero (empty population). The total saturates at `u64::MAX`; realistic
/// cell populations stay far below that.
///
/// The weighted sum is accumulated in Q40 and rounded once to Q16.16, so the
/// result is deterministic and within the Q16.16 step (`1/65536` bit).
pub fn shannon_entropy_bits(counts: &[u64]) -> Option<Fx> {
    let mut total: u64 = 0;
    for &count in counts {
        total = total.saturating_add(count);
    }
    if total == 0 {
        return None;
    }
    let log_total = log2_q40(total);
    let mut weighted: i128 = 0;
    for &count in counts {
        if count == 0 {
            continue;
        }
        let log_count = log2_q40(count);
        let diff = log_total - log_count;
        weighted = weighted.saturating_add(i128::from(count).saturating_mul(diff));
    }
    let total_i128 = i128::from(total);
    let entropy_q40 = (weighted + total_i128 / 2) / total_i128;
    Some(q40_to_fx(entropy_q40))
}

/// Effective type count `G_eff = 2^H` in Q16.16.
///
/// `entropy_bits` is a Shannon entropy in bits (normally from
/// [`shannon_entropy_bits`]). Non-positive entropy is clamped to `0` (returns
/// `1.0`). Entropy at or above `15` bits saturates to [`Fx::MAX`], because
/// `2^15 = 32768` is the first power of two that does not fit in Q16.16.
///
/// The fractional power is computed from binary square-root factors in Q40
/// (`2^f = prod 2^(bit_i * 2^-i)`) and rounded once to Q16.16.
pub fn effective_type_count(entropy_bits: Fx) -> Fx {
    if entropy_bits <= Fx::ZERO {
        return Fx::ONE;
    }
    if entropy_bits >= Fx::from_int(MAX_FX_EXPONENT) {
        return Fx::MAX;
    }
    let exponent_int = entropy_bits.floor();
    let frac_raw = u64::try_from(entropy_bits.to_raw() & 0xFFFF).unwrap_or(0);
    let mut result = MATH_ONE;
    // Factor for fractional bit 2^-1 is 2^(1/2).
    let mut factor = isqrt_u128(2u128 << (2 * MATH_FRAC_BITS));
    for bit_index in (0..Fx::FRAC_BITS).rev() {
        if frac_raw & (1u64 << bit_index) != 0 {
            result = (result * factor) >> MATH_FRAC_BITS;
        }
        if bit_index > 0 {
            factor = isqrt_u128(factor << MATH_FRAC_BITS);
        }
    }
    let exponent_shift = u32::try_from(exponent_int).unwrap_or(0);
    let scaled = result << exponent_shift;
    let shift = MATH_FRAC_BITS - Fx::FRAC_BITS;
    let rounded = (scaled + (1u128 << (shift - 1))) >> shift;
    let raw = if rounded > i32::MAX as u128 {
        i32::MAX
    } else {
        rounded as i32
    };
    Fx::from_raw(raw)
}

/// Per-organism complexity input and decompositions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrganismComplexity {
    /// `V` — number of cells in the connected component.
    pub cells: u32,
    /// `E_b` — number of active bonds in the component.
    pub active_bonds: u32,
    /// `mu = max(0, E_b - V + 1)` — cycle rank of the component.
    pub cycle_rank: u32,
    /// `U` — number of specializations present in the component.
    pub specializations: u32,
    /// `C = log2(1 + V) + log2(1 + mu) + log2(U)` in Q16.16.
    pub complexity: Fx,
}

/// Organism complexity `C = log2(1 + V) + log2(1 + mu) + log2(U)`.
///
/// `mu = E_b - V + 1` is the cycle rank of a connected component. Inputs where
/// `E_b + 1 < V` (disconnected or stale bond data) clamp `mu` to `0` instead
/// of producing an undefined logarithm. An organism without cells (`V == 0`)
/// or without specializations (`U == 0`) has no defined complexity and yields
/// `None`.
///
/// The three logarithms are summed in Q40 and rounded once to Q16.16.
pub fn organism_complexity(
    cells: u32,
    active_bonds: u32,
    specializations: u32,
) -> Option<OrganismComplexity> {
    if cells == 0 || specializations == 0 {
        return None;
    }
    let cycle_rank_u64 = (u64::from(active_bonds) + 1).saturating_sub(u64::from(cells));
    let cycle_rank = u32::try_from(cycle_rank_u64).unwrap_or(u32::MAX);
    let log_cells = log2_q40(u64::from(cells) + 1);
    let log_cycles = log2_q40(cycle_rank_u64 + 1);
    let log_specs = log2_q40(u64::from(specializations));
    Some(OrganismComplexity {
        cells,
        active_bonds,
        cycle_rank,
        specializations,
        complexity: q40_to_fx(log_cells + log_cycles + log_specs),
    })
}

/// Energy efficiency `eta = E_useful / (E_external + E_chemical_consumed)`.
///
/// All inputs are Q16.16 raw quantities. The denominator is summed in `i128`
/// before dividing so it cannot saturate prematurely. Returns `None` when the
/// denominator is zero or negative (no consumed energy -> undefined ratio).
/// The ratio is truncated toward zero to Q16.16 and saturates to the `Fx`
/// range.
pub fn energy_efficiency(useful: Fx, external: Fx, chemical_consumed: Fx) -> Option<Fx> {
    let denominator = i128::from(external.to_raw()) + i128::from(chemical_consumed.to_raw());
    if denominator <= 0 {
        return None;
    }
    Some(fx_ratio(i128::from(useful.to_raw()), denominator))
}

/// Reproduction rate `R = births / (sum(population_t) / BASE_TICK_HZ)`.
///
/// `population_tick_sum` is `sum(population_t)` over the sampling window in
/// cell-ticks (the sum of the living population at each observed tick).
/// Dividing by `BASE_TICK_HZ` (60) converts cell-ticks to cell-seconds, so `R`
/// is births per cell-second. Returns `None` when `population_tick_sum == 0`.
/// With a positive time integral and zero births the result is `0`.
pub fn reproduction_rate(births: u64, population_tick_sum: u128) -> Option<Fx> {
    if population_tick_sum == 0 {
        return None;
    }
    let denominator = i128::try_from(population_tick_sum).unwrap_or(i128::MAX);
    let numerator = i128::from(births).saturating_mul(i128::from(BASE_TICK_HZ));
    Some(fx_ratio(numerator, denominator))
}

/// One right-censored or observed lifespan record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LifespanObservation {
    /// Tick at which the cell was born.
    pub birth_tick: Tick,
    /// Death tick for an observed death, or the snapshot tick for a living
    /// (censored) cell.
    pub end_tick: Tick,
    /// `true` when the cell was still alive at `end_tick` (right-censored).
    pub censored: bool,
}

impl LifespanObservation {
    /// Creates an uncensored lifespan record for a dead cell.
    pub const fn dead(birth_tick: Tick, death_tick: Tick) -> Self {
        Self {
            birth_tick,
            end_tick: death_tick,
            censored: false,
        }
    }

    /// Creates a right-censored lifespan record for a living cell observed at
    /// `observed_at`.
    pub const fn censored(birth_tick: Tick, observed_at: Tick) -> Self {
        Self {
            birth_tick,
            end_tick: observed_at,
            censored: true,
        }
    }

    /// Observed lifetime in ticks (`end_tick - birth_tick`), clamped to `0` for
    /// malformed records where `end_tick < birth_tick`.
    pub const fn duration_ticks(&self) -> u64 {
        self.end_tick.get().saturating_sub(self.birth_tick.get())
    }

    /// Observed lifetime in seconds (`duration_ticks / 60`) in Q16.16.
    pub fn duration_seconds(&self) -> Fx {
        fx_ratio(i128::from(self.duration_ticks()), i128::from(BASE_TICK_HZ))
    }
}

/// Summary of a set of lifespan observations with right-censoring.
///
/// Censored (living) cells are never counted as deaths. `mean_death_seconds`
/// averages only uncensored deaths (complete lifetimes); it is `None` when no
/// death was observed. `mean_observed_seconds` averages all recorded durations
/// including censored ones and is therefore biased downward; it is provided
/// for completeness and explicitly labelled. No survival curve (Kaplan-Meier)
/// estimator is implemented in v1.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LifespanStats {
    /// Total number of records.
    pub observed: u32,
    /// Number of uncensored death records.
    pub deaths: u32,
    /// Number of right-censored (still living) records.
    pub censored: u32,
    /// Mean complete lifetime over uncensored deaths, in seconds (Q16.16).
    pub mean_death_seconds: Option<Fx>,
    /// Mean observed duration over all records (including censored), seconds.
    pub mean_observed_seconds: Option<Fx>,
    /// Largest observed duration in ticks over all records.
    pub max_observed_ticks: Option<u64>,
    /// Fraction `censored / observed` of right-censored records, Q16.16.
    pub censored_fraction: Option<Fx>,
}

fn mean_ticks_per_second(tick_sum: u128, count: u32) -> Fx {
    // Keep the numerator small enough that `fx_ratio` cannot overflow while
    // scaling by `Fx::ONE_RAW`.
    let max_numerator = i128::MAX / i128::from(Fx::ONE_RAW);
    let numerator = i128::try_from(tick_sum)
        .unwrap_or(max_numerator)
        .min(max_numerator);
    let denominator = i128::from(BASE_TICK_HZ) * i128::from(count);
    fx_ratio(numerator, denominator)
}

/// Aggregates lifespan records with right-censoring into deterministic stats.
///
/// Empty input yields all-zero counts and `None` for every statistic. Clock
/// sums saturate rather than overflow. Malformed records (`end_tick <
/// birth_tick`) contribute zero duration instead of panicking.
pub fn lifespan_stats(observations: &[LifespanObservation]) -> LifespanStats {
    if observations.is_empty() {
        return LifespanStats::default();
    }
    let observed = u32::try_from(observations.len()).unwrap_or(u32::MAX);
    let mut deaths = 0u32;
    let mut censored = 0u32;
    let mut death_tick_sum: u128 = 0;
    let mut all_tick_sum: u128 = 0;
    let mut max_ticks: u64 = 0;
    for observation in observations {
        let ticks = observation.duration_ticks();
        all_tick_sum = all_tick_sum.saturating_add(u128::from(ticks));
        max_ticks = max_ticks.max(ticks);
        if observation.censored {
            censored = censored.saturating_add(1);
        } else {
            deaths = deaths.saturating_add(1);
            death_tick_sum = death_tick_sum.saturating_add(u128::from(ticks));
        }
    }
    LifespanStats {
        observed,
        deaths,
        censored,
        mean_death_seconds: (deaths > 0).then(|| mean_ticks_per_second(death_tick_sum, deaths)),
        mean_observed_seconds: Some(mean_ticks_per_second(all_tick_sum, observed)),
        max_observed_ticks: Some(max_ticks),
        censored_fraction: Some(fx_ratio(i128::from(censored), i128::from(observed))),
    }
}

#[cfg(test)]
#[path = "../tests/unit/derived.rs"]
mod tests;
