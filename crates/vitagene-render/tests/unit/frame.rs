
use super::*;

fn config() -> TargetLodConfig {
    TargetLodConfig::default()
}

#[test]
fn target_lod_defaults_match_docs() {
    let cfg = config();
    assert_eq!(cfg.thresholds_px, [1.5, 4.0, 12.0, 32.0]);
    assert_eq!(cfg.hysteresis_ratio, 0.10);
    assert_eq!(LodLevel::COUNT, 5);
    assert_eq!(LodLevel::Lod0.index(), 0);
    assert_eq!(LodLevel::Lod4.index(), 4);
    assert_eq!(LodLevel::from_index(2), Some(LodLevel::Lod2));
    assert_eq!(LodLevel::from_index(5), None);
    assert_eq!(LodLevel::Lod3.label(), "LOD3");
}

#[test]
fn initial_classification_respects_threshold_boundaries() {
    let cfg = config();
    let cases = [
        (0.0, LodLevel::Lod0),
        (1.499, LodLevel::Lod0),
        (1.5, LodLevel::Lod1),
        (3.999, LodLevel::Lod1),
        (4.0, LodLevel::Lod2),
        (11.999, LodLevel::Lod2),
        (12.0, LodLevel::Lod3),
        (31.999, LodLevel::Lod3),
        (32.0, LodLevel::Lod4),
        (100.0, LodLevel::Lod4),
    ];
    for (radius, expected) in cases {
        assert_eq!(
            LodState::classify_radius(radius, None, &cfg),
            expected,
            "radius {radius}"
        );
    }
}

#[test]
fn hysteresis_requires_crossing_expanded_boundary() {
    let cfg = config();
    // Boundary 4.0 -> hysteresis band [3.6, 4.4].
    let mut state = LodState::new();
    assert_eq!(state.update(1, 5.0, &cfg), LodLevel::Lod2);
    assert_eq!(state.update(1, 4.4, &cfg), LodLevel::Lod2);
    assert_eq!(state.update(1, 4.0, &cfg), LodLevel::Lod2);
    assert_eq!(state.update(1, 3.61, &cfg), LodLevel::Lod2);
    assert_eq!(state.update(1, 3.6, &cfg), LodLevel::Lod1);
    assert_eq!(state.update(1, 4.0, &cfg), LodLevel::Lod1);
    assert_eq!(state.update(1, 4.39, &cfg), LodLevel::Lod1);
    assert_eq!(state.update(1, 4.4, &cfg), LodLevel::Lod2);
}

#[test]
fn hysteresis_applies_to_every_boundary() {
    let cfg = config();
    for (boundary, lower, upper) in [
        (1.5_f32, LodLevel::Lod0, LodLevel::Lod1),
        (4.0, LodLevel::Lod1, LodLevel::Lod2),
        (12.0, LodLevel::Lod2, LodLevel::Lod3),
        (32.0, LodLevel::Lod3, LodLevel::Lod4),
    ] {
        let upper_edge = boundary * (1.0 + cfg.hysteresis_ratio);
        let lower_edge = boundary * (1.0 - cfg.hysteresis_ratio);

        let mut state = LodState::new();
        assert_eq!(state.update(7, boundary - 0.01, &cfg), lower);
        assert_eq!(state.update(7, boundary, &cfg), lower);
        assert_eq!(state.update(7, upper_edge, &cfg), upper);

        state.clear();
        assert_eq!(state.update(7, boundary + 0.01, &cfg), upper);
        assert_eq!(state.update(7, boundary, &cfg), upper);
        assert_eq!(state.update(7, lower_edge, &cfg), lower);
    }
}

#[test]
fn hysteresis_can_cross_multiple_levels_and_prunes_state() {
    let cfg = config();
    let mut state = LodState::new();
    assert_eq!(state.update(9, 1.0, &cfg), LodLevel::Lod0);
    assert_eq!(state.update(9, 40.0, &cfg), LodLevel::Lod4);
    assert_eq!(state.update(9, 0.5, &cfg), LodLevel::Lod0);
    assert_eq!(state.update(9, 6.0, &cfg), LodLevel::Lod2);
    assert_eq!(state.level(9), Some(LodLevel::Lod2));
    assert_eq!(state.len(), 1);
    state.retain_ids([1, 2, 3]);
    assert!(state.is_empty());
}

#[test]
fn repeated_classification_is_deterministic() {
    let cfg = config();
    let radii = [0.5_f32, 1.7, 2.0, 4.5, 11.0, 15.0, 35.0, 3.7, 4.1, 30.0];
    let run = || {
        let mut state = LodState::new();
        radii
            .iter()
            .map(|&radius| state.update(42, radius, &cfg))
            .collect::<Vec<_>>()
    };
    assert_eq!(run(), run());
}

#[test]
fn invalid_target_config_falls_back_to_defaults() {
    let bad = TargetLodConfig {
        thresholds_px: [4.0, 1.5, 12.0, 32.0],
        hysteresis_ratio: f32::NAN,
    };
    assert_eq!(LodState::classify_radius(1.5, None, &bad), LodLevel::Lod1);
    assert_eq!(
        LodState::classify_radius(1.6, Some(LodLevel::Lod0), &bad),
        LodLevel::Lod0
    );
    let upper_edge = 1.5 * (1.0 + LOD_HYSTERESIS_RATIO);
    assert_eq!(
        LodState::classify_radius(upper_edge, Some(LodLevel::Lod0), &bad),
        LodLevel::Lod1
    );
}
