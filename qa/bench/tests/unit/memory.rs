use super::*;

#[test]
fn sample_is_consistent_when_available() {
    if let Some(sample) = sample() {
        assert!(sample.available);
        assert!(sample.peak_bytes >= sample.steady_bytes);
        assert!(!sample.method.is_empty());
    }
}
