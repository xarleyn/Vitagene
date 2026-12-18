//! Deterministic generation statistics (fixed-point quantiles, no floats).

use vitagene_core::Fx;

const P95_NUMERATOR: usize = 95;
const PERCENT_DENOMINATOR: usize = 100;

/// Deterministic distribution of birth depths for a set of living cells.
///
/// Quantiles never use floating point:
/// * `median` is the middle value, or the exact Q16.16 average of the two
///   middle values for an even count (kept for compatibility; it saturates for
///   extreme depths).
/// * `median_x2` is the exact doubled median: `2 * middle` for odd counts and
///   `lower_middle + upper_middle` for even counts. It is stored as `u64` and
///   never saturates for `u32` depths.
/// * `p95` uses the nearest-rank definition:
///   `rank = ceil(95 * n / 100)`, value at `rank - 1` in ascending order.
/// * `max` is the maximum depth.
///
/// An empty input yields `count = 0` and `None` for every statistic: an empty
/// population has no median.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GenerationStats {
    /// Number of depths included in the statistics.
    pub count: u64,
    /// Median birth depth, or `None` when empty.
    pub median: Option<Fx>,
    /// Exact doubled median (`lower + upper` / `2 * middle`), or `None` when empty.
    pub median_x2: Option<u64>,
    /// Nearest-rank 95th percentile birth depth, or `None` when empty.
    pub p95: Option<Fx>,
    /// Maximum birth depth, or `None` when empty.
    pub max: Option<u32>,
}

impl GenerationStats {
    /// Computes deterministic statistics from an iterator of birth depths.
    pub fn from_depths<I>(depths: I) -> Self
    where
        I: IntoIterator<Item = u32>,
    {
        let mut values: Vec<u32> = depths.into_iter().collect();
        if values.is_empty() {
            return Self::default();
        }
        values.sort_unstable();
        let count = values.len() as u64;
        let median = median_of_sorted(&values);
        let median_x2 = median_x2_of_sorted(&values);
        let index = p95_index(values.len());
        let p95 = values.get(index).copied().map(fx_from_u32);
        let max = values.last().copied();
        Self {
            count,
            median,
            median_x2,
            p95,
            max,
        }
    }

    /// Returns `true` when no depths were supplied.
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Median floored toward zero as an integer (exact via `median_x2`).
    pub fn median_floor(&self) -> Option<u32> {
        let x2 = self.median_x2?;
        u32::try_from(x2 / 2).ok()
    }
}

fn fx_from_u32(value: u32) -> Fx {
    // Q16.16 saturates above 32767.999; birth depths are far below that in
    // practice and saturation is deterministic across platforms. Use
    // `median_x2` for exact large values.
    Fx::from_ratio(i64::from(value), 1)
}

fn fx_average_u32(a: u32, b: u32) -> Fx {
    Fx::from_ratio(i64::from(a) + i64::from(b), 2)
}

fn median_of_sorted(sorted: &[u32]) -> Option<Fx> {
    let len = sorted.len();
    if len == 0 {
        return None;
    }
    let mid = len / 2;
    if len % 2 == 1 {
        Some(fx_from_u32(sorted[mid]))
    } else {
        Some(fx_average_u32(sorted[mid - 1], sorted[mid]))
    }
}

fn median_x2_of_sorted(sorted: &[u32]) -> Option<u64> {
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

fn p95_index(len: usize) -> usize {
    debug_assert!(len > 0);
    let numerator = P95_NUMERATOR * len;
    let rank = numerator.div_ceil(PERCENT_DENOMINATOR).max(1);
    rank.saturating_sub(1).min(len - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_stats_have_no_quantiles() {
        let stats = GenerationStats::from_depths(std::iter::empty());
        assert_eq!(stats.count, 0);
        assert_eq!(stats.median, None);
        assert_eq!(stats.median_x2, None);
        assert_eq!(stats.p95, None);
        assert_eq!(stats.max, None);
        assert!(stats.is_empty());
        assert_eq!(stats.median_floor(), None);
    }

    #[test]
    fn odd_count_median_and_p95() {
        let stats = GenerationStats::from_depths([30, 10, 20]);
        assert_eq!(stats.count, 3);
        assert_eq!(stats.median, Some(Fx::from_int(20)));
        assert_eq!(stats.median_x2, Some(40));
        // ceil(0.95 * 3) = 3 -> largest value.
        assert_eq!(stats.p95, Some(Fx::from_int(30)));
        assert_eq!(stats.max, Some(30));
        assert_eq!(stats.median_floor(), Some(20));
    }

    #[test]
    fn even_count_median_is_fixed_point_average_and_exact_x2() {
        let stats = GenerationStats::from_depths([4, 1, 3, 2]);
        assert_eq!(stats.count, 4);
        // (2 + 3) / 2 = 2.5 exactly in Q16.16; doubled median is 5.
        assert_eq!(stats.median, Some(Fx::from_ratio(5, 2)));
        assert_eq!(stats.median, Some(Fx::from_raw(2 * 65_536 + 32_768)));
        assert_eq!(stats.median_x2, Some(5));
        // ceil(0.95 * 4) = 4 -> largest value.
        assert_eq!(stats.p95, Some(Fx::from_int(4)));
        assert_eq!(stats.max, Some(4));
    }

    #[test]
    fn p95_nearest_rank_for_twenty_values() {
        let depths: Vec<u32> = (1..=20).collect();
        let stats = GenerationStats::from_depths(depths);
        // ceil(0.95 * 20) = 19 -> value 19.
        assert_eq!(stats.p95, Some(Fx::from_int(19)));
        assert_eq!(stats.max, Some(20));
    }

    #[test]
    fn median_floor_truncates_positive_values() {
        let stats = GenerationStats::from_depths([1, 2]);
        assert_eq!(stats.median, Some(Fx::from_ratio(3, 2)));
        assert_eq!(stats.median_x2, Some(3));
        assert_eq!(stats.median_floor(), Some(1));
    }

    #[test]
    fn median_x2_stays_exact_above_fx_saturation() {
        let stats = GenerationStats::from_depths([70_000, 80_001]);
        assert_eq!(stats.median_x2, Some(150_001));
        // Exact doubled median floor is 75000 even though Fx saturates.
        assert_eq!(stats.median_floor(), Some(75_000));
        assert_eq!(stats.median, Some(Fx::MAX));
    }
}
