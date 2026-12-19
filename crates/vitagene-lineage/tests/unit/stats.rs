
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
