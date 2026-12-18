//! Small deterministic statistics helpers (no external RNG dependency).

/// Number of bootstrap resamples used for the median 95% confidence interval.
pub const BOOTSTRAP_RESAMPLES: usize = 2_000;

/// Fixed SplitMix64 seed for the deterministic bootstrap.
pub const BOOTSTRAP_SEED: u64 = 0x5649_5441_4745_4e45;

const SPLITMIX_GAMMA: u64 = 0x9e37_79b9_7f4a_7c15;

/// Nearest-rank percentile on an ascending-sorted slice.
///
/// Returns `None` for an empty slice. `p` is clamped to `0.0..=1.0`.
pub fn percentile_sorted(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let clamp = if p.is_nan() { 0.0 } else { p.clamp(0.0, 1.0) };
    let n = sorted.len();
    let rank = (clamp * n as f64).ceil() as usize;
    let index = rank.saturating_sub(1).min(n - 1);
    Some(sorted[index])
}

/// Nearest-rank percentile on an unsorted slice (sorts a copy).
pub fn percentile(values: &[f64], p: f64) -> Option<f64> {
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    percentile_sorted(&sorted, p)
}

/// Arithmetic mean; `None` for an empty slice.
pub fn mean(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    Some(values.iter().sum::<f64>() / values.len() as f64)
}

/// Sample standard deviation (denominator `n - 1`); `0.0` for one sample.
pub fn sample_stddev(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    if values.len() == 1 {
        return Some(0.0);
    }
    let m = mean(values)?;
    let variance = values
        .iter()
        .map(|v| {
            let d = v - m;
            d * d
        })
        .sum::<f64>()
        / (values.len() - 1) as f64;
    Some(variance.sqrt())
}

/// Coefficient of variation in percent (`sample_stddev / mean * 100`).
pub fn cv_percent(values: &[f64]) -> Option<f64> {
    let m = mean(values)?;
    let sd = sample_stddev(values)?;
    if m == 0.0 {
        return Some(0.0);
    }
    Some(sd / m * 100.0)
}

/// Deterministic percentile bootstrap 95% CI for the median.
///
/// Resamples `BOOTSTRAP_RESAMPLES` samples with replacement using SplitMix64
/// seeded with `BOOTSTRAP_SEED`, takes the 2.5% and 97.5% nearest-rank
/// percentiles of the resampled medians. Returns `None` for an empty input.
pub fn bootstrap_median_ci95(values: &[f64]) -> Option<(f64, f64)> {
    if values.is_empty() {
        return None;
    }
    let mut state = BOOTSTRAP_SEED;
    let n = values.len();
    let mut medians = Vec::with_capacity(BOOTSTRAP_RESAMPLES);
    let mut sample = Vec::with_capacity(n);
    for _ in 0..BOOTSTRAP_RESAMPLES {
        sample.clear();
        for _ in 0..n {
            state = state.wrapping_add(SPLITMIX_GAMMA);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^= z >> 31;
            let index = (z % n as u64) as usize;
            sample.push(values[index]);
        }
        sample.sort_by(|a, b| a.total_cmp(b));
        medians.push(median_sorted(&sample));
    }
    medians.sort_by(|a, b| a.total_cmp(b));
    Some((
        percentile_sorted(&medians, 0.025)?,
        percentile_sorted(&medians, 0.975)?,
    ))
}

/// Median of an ascending-sorted slice.
pub fn median_sorted(sorted: &[f64]) -> f64 {
    let n = sorted.len();
    if n == 0 {
        return 0.0;
    }
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    }
}

/// Median of an unsorted slice.
pub fn median(values: &[f64]) -> Option<f64> {
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    if sorted.is_empty() {
        None
    } else {
        Some(median_sorted(&sorted))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_percentiles_match_definition() {
        let values: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(percentile(&values, 0.50), Some(50.0));
        assert_eq!(percentile(&values, 0.95), Some(95.0));
        assert_eq!(percentile(&values, 0.99), Some(99.0));
        assert_eq!(percentile(&values, 1.0), Some(100.0));
        assert_eq!(percentile(&[], 0.5), None);
    }

    #[test]
    fn stats_are_finite_and_reproducible() {
        let values = [10.0, 12.0, 11.0, 13.0, 12.0];
        assert_eq!(mean(&values), Some(11.6));
        let cv = cv_percent(&values).unwrap();
        assert!(cv > 0.0 && cv < 20.0);
        let a = bootstrap_median_ci95(&values).unwrap();
        let b = bootstrap_median_ci95(&values).unwrap();
        assert_eq!(a, b, "fixed-seed bootstrap must be deterministic");
        assert!(a.0 <= median(&values).unwrap());
        assert!(a.1 >= median(&values).unwrap());
    }
}
