use super::*;

#[test]
fn defaults_match_adr_0009() {
    let config = MetabolismConfig::default();
    config.validate().unwrap();
    assert_eq!(config.max_energy_raw, u_to_raw(4096));
    assert_eq!(config.capacity_raw(ResourceKind::Biomass), q_to_raw(16));
    assert_eq!(config.capacity_raw(ResourceKind::Membrane), q_to_raw(8));
    assert_eq!(config.capacity_raw(ResourceKind::Fuel), q_to_raw(16));
    assert_eq!(config.capacity_raw(ResourceKind::Nutrients), q_to_raw(16));
    assert_eq!(config.capacity_raw(ResourceKind::Toxin), q_to_raw(8));
    assert_eq!(config.start_energy_raw, u_to_raw(512));
    assert_eq!(config.start_raw(ResourceKind::Biomass), q_to_raw(8));
    assert_eq!(config.start_raw(ResourceKind::Membrane), q_to_raw(4));
    assert_eq!(config.start_raw(ResourceKind::Fuel), 0);
}

#[test]
fn validation_rejects_bad_capacities() {
    let config = MetabolismConfig {
        max_toxin_raw: -1,
        ..MetabolismConfig::default()
    };
    assert!(matches!(
        config.validate(),
        Err(MetabolismConfigError::Negative { .. })
    ));
    let max_biomass_raw = q_to_raw(16);
    let config = MetabolismConfig {
        start_biomass_raw: max_biomass_raw + 1,
        max_biomass_raw,
        ..MetabolismConfig::default()
    };
    assert_eq!(
        config.validate(),
        Err(MetabolismConfigError::StartExceedsCapacity {
            resource: ResourceKind::Biomass,
            start_raw: max_biomass_raw + 1,
            capacity_raw: max_biomass_raw,
        })
    );
    let max_energy_raw = u_to_raw(4096);
    let config = MetabolismConfig {
        start_energy_raw: max_energy_raw + 1,
        max_energy_raw,
        ..MetabolismConfig::default()
    };
    assert!(matches!(
        config.validate(),
        Err(MetabolismConfigError::EnergyStartExceedsCapacity { .. })
    ));
}
