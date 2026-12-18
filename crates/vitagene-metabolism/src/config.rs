//! Live-tunable metabolism capacities and starting values.
//!
//! All capacities are raw Q16.16: energy fields use `1u = 256 raw`, matter
//! fields use `1q = 65_536 raw`. Defaults follow ADR-0009 (v1 tuning defaults).

use vitagene_cell::units::{q_to_raw, u_to_raw};

use crate::resource::ResourceKind;

/// Maximum amount one reaction may consume/produce per metabolic tick: one
/// full quantum (`1q = 65_536 raw matter`).
pub const REACTION_QUANTUM_RAW: i64 = vitagene_cell::units::Q_RAW;

/// Metabolism capacities and start values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetabolismConfig {
    /// Maximum cell free energy (`4096u`).
    pub max_energy_raw: i64,
    /// Maximum cell `N` storage (`16q`).
    pub max_nutrients_raw: i64,
    /// Maximum cell `F` storage (`16q`).
    pub max_fuel_raw: i64,
    /// Maximum cell `B` storage (`16q`).
    pub max_biomass_raw: i64,
    /// Maximum cell `M` storage (`8q`).
    pub max_membrane_raw: i64,
    /// Maximum cell `D` storage (`16q`; v1 resolution of the big_research gap).
    pub max_detritus_raw: i64,
    /// Maximum cell `X` storage (`8q`).
    pub max_toxin_raw: i64,
    /// Starting cell energy (`512u`).
    pub start_energy_raw: i64,
    /// Starting cell `N` (`0`).
    pub start_nutrients_raw: i64,
    /// Starting cell `F` (`0`).
    pub start_fuel_raw: i64,
    /// Starting cell `B` (`8q`).
    pub start_biomass_raw: i64,
    /// Starting cell `M` (`4q`).
    pub start_membrane_raw: i64,
    /// Starting cell `D` (`0`).
    pub start_detritus_raw: i64,
    /// Starting cell `X` (`0`).
    pub start_toxin_raw: i64,
}

impl Default for MetabolismConfig {
    fn default() -> Self {
        Self {
            max_energy_raw: u_to_raw(4096),
            max_nutrients_raw: q_to_raw(16),
            max_fuel_raw: q_to_raw(16),
            max_biomass_raw: q_to_raw(16),
            max_membrane_raw: q_to_raw(8),
            max_detritus_raw: q_to_raw(16),
            max_toxin_raw: q_to_raw(8),
            start_energy_raw: u_to_raw(512),
            start_nutrients_raw: 0,
            start_fuel_raw: 0,
            start_biomass_raw: q_to_raw(8),
            start_membrane_raw: q_to_raw(4),
            start_detritus_raw: 0,
            start_toxin_raw: 0,
        }
    }
}

/// Invalid metabolism configuration.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MetabolismConfigError {
    /// A capacity or start value was negative.
    #[error("metabolism field {field} must be non-negative, got {value_raw}")]
    Negative { field: &'static str, value_raw: i64 },
    /// A starting resource exceeds its capacity.
    #[error("start value for {resource} ({start_raw} raw) exceeds capacity {capacity_raw} raw")]
    StartExceedsCapacity {
        resource: ResourceKind,
        start_raw: i64,
        capacity_raw: i64,
    },
    /// Starting energy exceeds energy capacity.
    #[error("start energy {start_raw} raw exceeds capacity {capacity_raw} raw")]
    EnergyStartExceedsCapacity { start_raw: i64, capacity_raw: i64 },
}

impl MetabolismConfig {
    /// Capacity for a matter resource in raw Q16.16 `q`.
    pub const fn capacity_raw(&self, resource: ResourceKind) -> i64 {
        match resource {
            ResourceKind::Nutrients => self.max_nutrients_raw,
            ResourceKind::Fuel => self.max_fuel_raw,
            ResourceKind::Biomass => self.max_biomass_raw,
            ResourceKind::Membrane => self.max_membrane_raw,
            ResourceKind::Detritus => self.max_detritus_raw,
            ResourceKind::Toxin => self.max_toxin_raw,
        }
    }

    /// Starting amount for a matter resource in raw Q16.16 `q`.
    pub const fn start_raw(&self, resource: ResourceKind) -> i64 {
        match resource {
            ResourceKind::Nutrients => self.start_nutrients_raw,
            ResourceKind::Fuel => self.start_fuel_raw,
            ResourceKind::Biomass => self.start_biomass_raw,
            ResourceKind::Membrane => self.start_membrane_raw,
            ResourceKind::Detritus => self.start_detritus_raw,
            ResourceKind::Toxin => self.start_toxin_raw,
        }
    }

    /// Validates non-negativity and `start <= capacity` constraints.
    pub fn validate(&self) -> Result<(), MetabolismConfigError> {
        let capacities = [
            ("max_energy_raw", self.max_energy_raw),
            ("max_nutrients_raw", self.max_nutrients_raw),
            ("max_fuel_raw", self.max_fuel_raw),
            ("max_biomass_raw", self.max_biomass_raw),
            ("max_membrane_raw", self.max_membrane_raw),
            ("max_detritus_raw", self.max_detritus_raw),
            ("max_toxin_raw", self.max_toxin_raw),
        ];
        for (field, value) in capacities {
            if value < 0 {
                return Err(MetabolismConfigError::Negative {
                    field,
                    value_raw: value,
                });
            }
        }
        let starts = [
            ("start_energy_raw", self.start_energy_raw),
            ("start_nutrients_raw", self.start_nutrients_raw),
            ("start_fuel_raw", self.start_fuel_raw),
            ("start_biomass_raw", self.start_biomass_raw),
            ("start_membrane_raw", self.start_membrane_raw),
            ("start_detritus_raw", self.start_detritus_raw),
            ("start_toxin_raw", self.start_toxin_raw),
        ];
        for (field, value) in starts {
            if value < 0 {
                return Err(MetabolismConfigError::Negative {
                    field,
                    value_raw: value,
                });
            }
        }
        if self.start_energy_raw > self.max_energy_raw {
            return Err(MetabolismConfigError::EnergyStartExceedsCapacity {
                start_raw: self.start_energy_raw,
                capacity_raw: self.max_energy_raw,
            });
        }
        for resource in ResourceKind::ALL {
            let capacity = self.capacity_raw(resource);
            let start = self.start_raw(resource);
            if start > capacity {
                return Err(MetabolismConfigError::StartExceedsCapacity {
                    resource,
                    start_raw: start,
                    capacity_raw: capacity,
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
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
}
