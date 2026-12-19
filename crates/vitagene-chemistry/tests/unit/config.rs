use super::*;

#[test]
fn default_is_inert_and_valid() {
    let config = ChemistryConfig::default();
    assert_eq!(config.validate(), Ok(()));
    assert!(config.diffusion_rates.iter().all(|rate| *rate == Fx::ZERO));
    assert!(config.decay_rates.iter().all(|rate| *rate == Fx::ZERO));
    assert_eq!(config.advection_strength, Fx::ZERO);
}

#[test]
fn builders_set_rates() {
    let config = ChemistryConfig::uniform(Fx::HALF, Fx::from_ratio(1, 4))
        .with_diffusion_rate(FieldChannel::Light, Fx::ZERO)
        .with_decay_rate(FieldChannel::Signal, Fx::ONE)
        .with_advection_strength(Fx::from_ratio(1, 8));
    assert_eq!(config.diffusion_rate(FieldChannel::Light), Fx::ZERO);
    assert_eq!(config.diffusion_rate(FieldChannel::Nutrients), Fx::HALF);
    assert_eq!(config.decay_rate(FieldChannel::Signal), Fx::ONE);
    assert_eq!(
        config.decay_rate(FieldChannel::Oxygen),
        Fx::from_ratio(1, 4)
    );
    assert_eq!(config.advection_strength, Fx::from_ratio(1, 8));
    assert_eq!(config.validate(), Ok(()));
    let global = config.with_global_decay_rate(Fx::HALF);
    assert_eq!(global.decay_rate(FieldChannel::Signal), Fx::HALF);
    assert_eq!(global.decay_rate(FieldChannel::Light), Fx::HALF);
}

#[test]
fn invalid_rates_are_rejected() {
    let mut config = ChemistryConfig::default();
    config.diffusion_rates[FieldChannel::Light.index()] = Fx::NEG_ONE;
    assert_eq!(
        config.validate(),
        Err(ChemistryError::InvalidDiffusionRate {
            channel: FieldChannel::Light,
            value: Fx::NEG_ONE
        })
    );
    let mut config = ChemistryConfig::default();
    config.diffusion_rates[FieldChannel::Oxygen.index()] = Fx::from_int(2);
    assert!(matches!(
        config.validate(),
        Err(ChemistryError::InvalidDiffusionRate {
            channel: FieldChannel::Oxygen,
            ..
        })
    ));
    let mut config = ChemistryConfig::default();
    config.decay_rates[FieldChannel::Signal.index()] = Fx::from_raw(-1);
    assert!(matches!(
        config.validate(),
        Err(ChemistryError::InvalidDecayRate {
            channel: FieldChannel::Signal,
            ..
        })
    ));
    let mut config = ChemistryConfig::default();
    config.decay_rates[FieldChannel::Signal.index()] = Fx::from_int(3);
    assert!(matches!(
        config.validate(),
        Err(ChemistryError::InvalidDecayRate {
            channel: FieldChannel::Signal,
            ..
        })
    ));
    let config = ChemistryConfig::default().with_advection_strength(Fx::from_int(2));
    assert_eq!(
        config.validate(),
        Err(ChemistryError::InvalidAdvectionStrength {
            value: Fx::from_int(2)
        })
    );
    let config = ChemistryConfig::default().with_advection_strength(Fx::NEG_ONE);
    assert!(matches!(
        config.validate(),
        Err(ChemistryError::InvalidAdvectionStrength { .. })
    ));
}

#[test]
fn cfl_bound_accepts_within_and_exact_boundary() {
    // No advection: any diffusion in [0, 1] is stable regardless of flow.
    let config = ChemistryConfig::uniform(Fx::ONE, Fx::from_ratio(1, 2));
    assert_eq!(config.validate_with_flow(Fx::from_int(100)), Ok(()));

    // Combined 0.5 + 4 * 0.25 * 0.5 = 1.0 exactly.
    let config = ChemistryConfig::default()
        .with_diffusion_rate(FieldChannel::Nutrients, Fx::HALF)
        .with_advection_strength(Fx::from_ratio(1, 4));
    assert_eq!(config.validate_with_flow(Fx::HALF), Ok(()));

    // Advection-only exact boundary 4 * 1 * 0.25 = 1.0.
    let config = ChemistryConfig::default().with_advection_strength(Fx::ONE);
    assert_eq!(config.validate_with_flow(Fx::from_ratio(1, 4)), Ok(()));

    // Within the bound.
    let config = ChemistryConfig::default()
        .with_diffusion_rate(FieldChannel::Oxygen, Fx::from_ratio(1, 8))
        .with_advection_strength(Fx::from_ratio(1, 8));
    assert_eq!(config.validate_with_flow(Fx::from_ratio(1, 2)), Ok(()));
}

#[test]
fn cfl_bound_rejects_violation_with_typed_error() {
    let diffusion = Fx::from_ratio(9, 10);
    let strength = Fx::from_ratio(1, 4);
    let flow = Fx::from_ratio(1, 4);
    let config = ChemistryConfig::default()
        .with_diffusion_rate(FieldChannel::Nutrients, diffusion)
        .with_advection_strength(strength);
    assert_eq!(
        config.validate_with_flow(flow),
        Err(ChemistryError::CflViolation {
            channel: FieldChannel::Nutrients,
            diffusion_rate: diffusion,
            advection_strength: strength,
            max_abs_flow_component: flow,
        })
    );

    // One raw unit past the exact boundary is rejected.
    let config = ChemistryConfig::default()
        .with_diffusion_rate(FieldChannel::Nutrients, Fx::HALF)
        .with_advection_strength(Fx::from_ratio(1, 4));
    let over = Fx::from_raw(Fx::HALF.raw() + 1);
    assert!(matches!(
        config.validate_with_flow(over),
        Err(ChemistryError::CflViolation {
            channel: FieldChannel::Nutrients,
            ..
        })
    ));

    let config = ChemistryConfig::default().with_advection_strength(Fx::ONE);
    let over = Fx::from_raw(Fx::from_ratio(1, 4).raw() + 1);
    assert_eq!(
        config.validate_with_flow(over),
        Err(ChemistryError::CflViolation {
            channel: FieldChannel::Light,
            diffusion_rate: Fx::ZERO,
            advection_strength: Fx::ONE,
            max_abs_flow_component: over,
        })
    );

    // Uniform high diffusion reports the first channel in stable order.
    let config = ChemistryConfig::uniform(Fx::from_ratio(9, 10), Fx::ZERO)
        .with_advection_strength(Fx::from_ratio(1, 4));
    assert!(matches!(
        config.validate_with_flow(Fx::from_ratio(1, 4)),
        Err(ChemistryError::CflViolation {
            channel: FieldChannel::Light,
            ..
        })
    ));
}

#[test]
fn cfl_validation_checks_ranges_and_flow_magnitude_first() {
    let config = ChemistryConfig::default();
    assert_eq!(
        config.validate_with_flow(Fx::NEG_ONE),
        Err(ChemistryError::InvalidFlowMagnitude { value: Fx::NEG_ONE })
    );
    let bad = ChemistryConfig::default().with_global_diffusion_rate(Fx::from_int(2));
    assert!(matches!(
        bad.validate_with_flow(Fx::from_ratio(1, 4)),
        Err(ChemistryError::InvalidDiffusionRate { .. })
    ));
    // A zero-diffusion channel still obeys the advection bound.
    let config = ChemistryConfig::default().with_advection_strength(Fx::HALF);
    assert!(matches!(
        config.validate_with_flow(Fx::from_ratio(3, 4)),
        Err(ChemistryError::CflViolation {
            channel: FieldChannel::Light,
            ..
        })
    ));
}
