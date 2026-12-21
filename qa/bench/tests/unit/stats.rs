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
