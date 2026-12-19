use super::*;

#[test]
fn stats_delta_since_subtracts_saturating() {
    let before = PreviewCacheStats {
        hits: 2,
        misses: 3,
        inserts: 3,
        evictions: 1,
    };
    let after = PreviewCacheStats {
        hits: 7,
        misses: 5,
        inserts: 6,
        evictions: 4,
    };
    let delta = after.delta_since(before);
    assert_eq!(
        delta,
        PreviewCacheStats {
            hits: 5,
            misses: 2,
            inserts: 3,
            evictions: 3,
        }
    );
}

#[test]
fn empty_cache_defaults_to_positive_capacity() {
    let cache = PreviewCache::new(0);
    assert_eq!(cache.capacity(), 1);
    assert!(cache.is_empty());
    assert_eq!(cache.stats(), PreviewCacheStats::default());
}
