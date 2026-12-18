//! Tunable fixed-point configuration for field chemistry updates.

use vitagene_core::Fx;
use vitagene_world::FieldChannel;

/// Configuration of the deterministic field update step.
///
/// * `diffusion_rates[channel]` is the explicit diffusion coefficient in
///   `[0, 1]`. Each undirected cell edge exchanges
///   `rate * (value_a - value_b) / 4` from the higher to the lower cell, which
///   keeps the update conservative and non-negative for non-negative fields.
///   A value of `1` corresponds to the full explicit 4-neighbour stencil.
/// * `decay_rates[channel]` is the fraction in `[0, 1]` removed per update step
///   from positive cell values. Removed mass is accumulated in the sink.
/// * `advection_strength` in `[0, 1]` scales the world flow field when
///   advection is enabled. Flow components are interpreted in field cells per
///   update step; for guaranteed non-negativity keep `4 * strength *
///   max_abs_flow_component <= 1` (a CFL-like condition). Mass is conserved
///   by advection for any strength because every flux is applied pairwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChemistryConfig {
    /// Diffusion rate per scalar channel, each in `[0, 1]`.
    pub diffusion_rates: [Fx; FieldChannel::COUNT],
    /// Decay rate per scalar channel, each in `[0, 1]`.
    pub decay_rates: [Fx; FieldChannel::COUNT],
    /// Advection scaling in `[0, 1]`; zero disables advection.
    pub advection_strength: Fx,
}

impl Default for ChemistryConfig {
    fn default() -> Self {
        Self {
            diffusion_rates: [Fx::ZERO; FieldChannel::COUNT],
            decay_rates: [Fx::ZERO; FieldChannel::COUNT],
            advection_strength: Fx::ZERO,
        }
    }
}

impl ChemistryConfig {
    /// Creates a configuration with the same diffusion and decay rate for all
    /// channels and advection disabled.
    pub const fn uniform(diffusion_rate: Fx, decay_rate: Fx) -> Self {
        Self {
            diffusion_rates: [diffusion_rate; FieldChannel::COUNT],
            decay_rates: [decay_rate; FieldChannel::COUNT],
            advection_strength: Fx::ZERO,
        }
    }

    /// Sets the diffusion rate for one channel.
    pub fn with_diffusion_rate(mut self, channel: FieldChannel, rate: Fx) -> Self {
        self.diffusion_rates[channel.index()] = rate;
        self
    }

    /// Sets the diffusion rate for all channels.
    pub fn with_global_diffusion_rate(mut self, rate: Fx) -> Self {
        self.diffusion_rates = [rate; FieldChannel::COUNT];
        self
    }

    /// Sets the decay rate for one channel.
    pub fn with_decay_rate(mut self, channel: FieldChannel, rate: Fx) -> Self {
        self.decay_rates[channel.index()] = rate;
        self
    }

    /// Sets the decay rate for all channels.
    pub fn with_global_decay_rate(mut self, rate: Fx) -> Self {
        self.decay_rates = [rate; FieldChannel::COUNT];
        self
    }

    /// Sets the advection strength (zero disables advection).
    pub fn with_advection_strength(mut self, strength: Fx) -> Self {
        self.advection_strength = strength;
        self
    }

    /// Effective diffusion rate of a channel.
    pub fn diffusion_rate(&self, channel: FieldChannel) -> Fx {
        self.diffusion_rates[channel.index()]
    }

    /// Effective decay rate of a channel.
    pub fn decay_rate(&self, channel: FieldChannel) -> Fx {
        self.decay_rates[channel.index()]
    }

    /// Validates that all rates and the advection strength lie in `[0, 1]`.
    pub fn validate(&self) -> Result<(), ChemistryError> {
        for channel in FieldChannel::ALL {
            let diffusion = self.diffusion_rates[channel.index()];
            if diffusion < Fx::ZERO || diffusion > Fx::ONE {
                return Err(ChemistryError::InvalidDiffusionRate {
                    channel,
                    value: diffusion,
                });
            }
            let decay = self.decay_rates[channel.index()];
            if decay < Fx::ZERO || decay > Fx::ONE {
                return Err(ChemistryError::InvalidDecayRate {
                    channel,
                    value: decay,
                });
            }
        }
        if self.advection_strength < Fx::ZERO || self.advection_strength > Fx::ONE {
            return Err(ChemistryError::InvalidAdvectionStrength {
                value: self.advection_strength,
            });
        }
        Ok(())
    }
}

/// Errors from chemistry configuration validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ChemistryError {
    #[error("diffusion rate for {channel} must be in [0, 1], got {value}")]
    InvalidDiffusionRate { channel: FieldChannel, value: Fx },
    #[error("decay rate for {channel} must be in [0, 1], got {value}")]
    InvalidDecayRate { channel: FieldChannel, value: Fx },
    #[error("advection strength must be in [0, 1], got {value}")]
    InvalidAdvectionStrength { value: Fx },
}

#[cfg(test)]
mod tests {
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
}
