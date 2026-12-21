//! VIT-88/VIT-89 pigment maintenance, protection, photodamage and light
//! capture formulas from ADR-0013 (pure configuration helpers).

use vitagene_cell::{
    DEFAULT_PHOTO_DAMAGE_PER_EXCESS_RAW, DEFAULT_PHOTO_SAFE_THRESHOLD_Q16,
    DEFAULT_PIGMENT_COOL_MAINT_RAW, DEFAULT_PIGMENT_COOL_PROTECT_K_Q16,
    DEFAULT_PIGMENT_DARK_MAINT_RAW, DEFAULT_PIGMENT_DARK_PROTECT_K_Q16,
    DEFAULT_PIGMENT_DARK_SHADE_Q16, DEFAULT_PIGMENT_WARM_ANTENNA_GAIN_Q16,
    DEFAULT_PIGMENT_WARM_MAINT_RAW, PhenotypeMechanicsConfig, Q16_ONE_RAW,
};

#[test]
fn pigment_config_defaults_and_validation() {
    let config = PhenotypeMechanicsConfig::default();
    assert!(config.pigment_controls_are_default());
    assert_eq!(
        config.pigment_warm_maint_raw,
        DEFAULT_PIGMENT_WARM_MAINT_RAW
    );
    assert_eq!(
        config.pigment_cool_maint_raw,
        DEFAULT_PIGMENT_COOL_MAINT_RAW
    );
    assert_eq!(
        config.pigment_dark_maint_raw,
        DEFAULT_PIGMENT_DARK_MAINT_RAW
    );
    assert_eq!(
        config.pigment_warm_antenna_gain_q16,
        DEFAULT_PIGMENT_WARM_ANTENNA_GAIN_Q16
    );
    assert_eq!(
        config.pigment_dark_shade_q16,
        DEFAULT_PIGMENT_DARK_SHADE_Q16
    );
    assert_eq!(
        config.pigment_dark_protect_k_q16,
        DEFAULT_PIGMENT_DARK_PROTECT_K_Q16
    );
    assert_eq!(
        config.pigment_cool_protect_k_q16,
        DEFAULT_PIGMENT_COOL_PROTECT_K_Q16
    );
    assert_eq!(
        config.photo_safe_threshold_q16,
        DEFAULT_PHOTO_SAFE_THRESHOLD_Q16
    );
    assert_eq!(
        config.photo_damage_per_excess_raw,
        DEFAULT_PHOTO_DAMAGE_PER_EXCESS_RAW
    );
    config.validate().unwrap();

    let mut bad = config;
    bad.pigment_warm_maint_raw = -1;
    assert!(bad.validate().is_err());
    let mut bad = config;
    bad.pigment_cool_maint_raw = -1;
    assert!(bad.validate().is_err());
    let mut bad = config;
    bad.pigment_dark_maint_raw = -1;
    assert!(bad.validate().is_err());
    let mut bad = config;
    bad.pigment_dark_protect_k_q16 = 0;
    assert!(bad.validate().is_err());
    let mut bad = config;
    bad.pigment_cool_protect_k_q16 = 0;
    assert!(bad.validate().is_err());
    let mut bad = config;
    bad.pigment_warm_antenna_gain_q16 = -1;
    assert!(bad.validate().is_err());
    let mut bad = config;
    bad.pigment_dark_shade_q16 = -1;
    assert!(bad.validate().is_err());
    let mut bad = config;
    bad.photo_safe_threshold_q16 = Q16_ONE_RAW + 1;
    assert!(bad.validate().is_err());
    let mut bad = config;
    bad.photo_safe_threshold_q16 = -1;
    assert!(bad.validate().is_err());
    let mut bad = config;
    bad.photo_damage_per_excess_raw = -1;
    assert!(bad.validate().is_err());

    let mut changed = config;
    changed.photo_safe_threshold_q16 = Q16_ONE_RAW / 2;
    assert!(!changed.pigment_controls_are_default());
    assert_ne!(changed, PhenotypeMechanicsConfig::default());
}

#[test]
fn pigment_maintenance_cost_matches_adr_formula() {
    let config = PhenotypeMechanicsConfig::default();
    assert_eq!(config.pigment_maintenance_cost_raw(0, 0, 0), 0);
    // Full warm + cool = 2u raw (512), rounded up.
    assert_eq!(
        config.pigment_maintenance_cost_raw(Q16_ONE_RAW, Q16_ONE_RAW, 0),
        512
    );
    // Half warm (0.5u = 128) + quarter dark (64) = 192 raw.
    assert_eq!(
        config.pigment_maintenance_cost_raw(Q16_ONE_RAW / 2, 0, Q16_ONE_RAW / 4),
        192
    );
    // Any positive cost rounds up to at least 1 raw.
    assert_eq!(config.pigment_maintenance_cost_raw(1, 0, 0), 1);
}

#[test]
fn pigment_protection_is_saturating_and_bounded() {
    let config = PhenotypeMechanicsConfig::default();
    let damage = 10_000i64;
    assert_eq!(config.dark_protection_residual_raw(damage, 0), damage);
    assert_eq!(config.cool_protection_residual_raw(damage, 0), damage);
    assert_eq!(config.dark_protection_residual_raw(0, Q16_ONE_RAW), 0);
    assert_eq!(config.cool_protection_residual_raw(0, Q16_ONE_RAW), 0);

    let dark_full = config.dark_protection_residual_raw(damage, Q16_ONE_RAW);
    let k = i128::from(config.pigment_dark_protect_k_q16);
    let expected = ((i128::from(damage) * k + i128::from(Q16_ONE_RAW) + k - 1)
        / (i128::from(Q16_ONE_RAW) + k)) as i64;
    assert_eq!(dark_full, expected);
    assert!(dark_full >= 1 && dark_full < damage);
    // Monotone decrease with increasing pigment locus.
    let mut previous = damage;
    for p in (0..=Q16_ONE_RAW).step_by(4096) {
        let residual = config.dark_protection_residual_raw(damage, p);
        assert!(residual <= previous);
        assert!(residual >= 1);
        previous = residual;
    }
    // Positive damage never drops to zero at finite p/K.
    assert!(config.cool_protection_residual_raw(1, Q16_ONE_RAW) >= 1);
}

#[test]
fn photodamage_default_threshold_is_neutral_and_stress_is_protected() {
    let neutral = PhenotypeMechanicsConfig::default();
    assert_eq!(neutral.photo_base_damage_raw(Q16_ONE_RAW), 0);
    assert_eq!(neutral.photodamage_raw(Q16_ONE_RAW, 0, 0), 0);

    let mut stress = neutral;
    stress.photo_safe_threshold_q16 = Q16_ONE_RAW / 2;
    // Excess = 0.5, damage per excess = 0.25 -> base = 0.125 Q16 = 8192.
    let base = stress.photo_base_damage_raw(Q16_ONE_RAW);
    assert_eq!(base, 8_192);
    assert_eq!(stress.photo_base_damage_raw(Q16_ONE_RAW / 2), 0);

    let dark_only = stress.dark_protection_residual_raw(base, Q16_ONE_RAW);
    let cool_only = stress.cool_protection_residual_raw(base, Q16_ONE_RAW);
    let both = stress.photodamage_raw(Q16_ONE_RAW, Q16_ONE_RAW, Q16_ONE_RAW);
    assert!(dark_only < base);
    assert!(cool_only < base);
    assert_eq!(
        both,
        stress.cool_protection_residual_raw(dark_only, Q16_ONE_RAW)
    );
    assert!(both < dark_only && both < cool_only && both >= 1);
}

#[test]
fn warm_antenna_and_dark_shading_follow_adr_formula() {
    let config = PhenotypeMechanicsConfig::default();
    assert_eq!(config.adjusted_light_q16(12_345, 0, 0), 12_345);
    // Warm pigment boosts weak light and saturates at full light.
    let boosted = config.adjusted_light_q16(16_384, Q16_ONE_RAW, 0);
    let expected = 16_384 + 16_384 / 2;
    assert_eq!(boosted, expected);
    assert_eq!(
        config.adjusted_light_q16(Q16_ONE_RAW, Q16_ONE_RAW, 0),
        Q16_ONE_RAW
    );
    // At zero light there is no effect.
    assert_eq!(config.adjusted_light_q16(0, Q16_ONE_RAW, Q16_ONE_RAW), 0);
    // Dark shading reduces weak light but disappears at full light.
    let shaded = config.adjusted_light_q16(32_768, 0, Q16_ONE_RAW);
    assert!(shaded < 32_768);
    let mut dark_full = config;
    dark_full.pigment_dark_shade_q16 = Q16_ONE_RAW;
    assert!(dark_full.adjusted_light_q16(32_768, 0, Q16_ONE_RAW) < shaded);
    assert_eq!(
        config.adjusted_light_q16(Q16_ONE_RAW, 0, Q16_ONE_RAW),
        Q16_ONE_RAW
    );
}
