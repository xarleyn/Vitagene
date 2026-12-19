//! Tunable fixed-point configuration for field chemistry updates.

use vitagene_core::Fx;
use vitagene_signaling::{SignalChannelRate, SignalingConfig, SignalingError};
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
///   update step. Mass is conserved by advection for any strength because
///   every flux is applied pairwise.
/// * For guaranteed non-negativity of the combined diffusion + advection pass
///   (on non-negative fields) the explicit-update CFL-like bound is
///   `diffusion_rate(channel) + 4 * advection_strength *
///   max_abs_flow_component <= 1` for every channel. [`ChemistryConfig::validate`]
///   only checks coefficient ranges; [`ChemistryConfig::validate_with_flow`]
///   checks this bound against a flow magnitude, and
///   [`crate::Chemistry::validate_for_world`] extracts that magnitude from a
///   [`vitagene_world::World`].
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

    /// Legacy `Signal` (`FieldChannel::Signal`, species `0`) rate pair used as
    /// the fallback for `SignalingConfig` species `0` when it has no override.
    pub const fn legacy_signal_rate(&self) -> SignalChannelRate {
        SignalChannelRate::new(
            self.diffusion_rates[FieldChannel::Signal.index()],
            self.decay_rates[FieldChannel::Signal.index()],
        )
    }

    /// Validates that all rates and the advection strength lie in `[0, 1]`.
    ///
    /// This checks coefficient ranges only. To verify the combined
    /// diffusion + advection non-negativity bound against a flow field, use
    /// [`ChemistryConfig::validate_with_flow`] or
    /// [`crate::Chemistry::validate_for_world`].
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

    /// Validates coefficient ranges and the combined explicit-update CFL bound
    /// against `max_abs_flow_component` (the maximum absolute flow component
    /// in fixed-point flow units, typically from
    /// [`vitagene_world::World::max_abs_flow_component`]).
    ///
    /// For every channel the bound is:
    ///
    /// ```text
    /// diffusion_rate(channel) + 4 * advection_strength * max_abs_flow_component <= 1
    /// ```
    ///
    /// Equality is allowed (a worst-case cell can be drained to exactly zero
    /// without underflow). The check uses widened integer arithmetic in raw
    /// Q16.16 units and reports the first violating channel in stable index
    /// order. Negative magnitudes are rejected with
    /// [`ChemistryError::InvalidFlowMagnitude`].
    pub fn validate_with_flow(&self, max_abs_flow_component: Fx) -> Result<(), ChemistryError> {
        self.validate()?;
        if max_abs_flow_component.is_negative() {
            return Err(ChemistryError::InvalidFlowMagnitude {
                value: max_abs_flow_component,
            });
        }
        let one = Fx::ONE_RAW as i128;
        let flow_term =
            4i128 * self.advection_strength.raw() as i128 * max_abs_flow_component.raw() as i128;
        let limit = one * one;
        for channel in FieldChannel::ALL {
            let diffusion = self.diffusion_rates[channel.index()];
            let lhs = diffusion.raw() as i128 * one + flow_term;
            if lhs > limit {
                return Err(ChemistryError::CflViolation {
                    channel,
                    diffusion_rate: diffusion,
                    advection_strength: self.advection_strength,
                    max_abs_flow_component,
                });
            }
        }
        Ok(())
    }

    /// Validates coefficient ranges and the combined explicit-update CFL bound
    /// for all base channels and all configured chemical signal species.
    ///
    /// Signal species `0` uses `signaling`'s explicit override when present,
    /// otherwise the legacy `FieldChannel::Signal` rate pair; extra species use
    /// their signaling rates (zero when unset).
    pub fn validate_with_flow_and_signaling(
        &self,
        max_abs_flow_component: Fx,
        signaling: &SignalingConfig,
    ) -> Result<(), ChemistryError> {
        signaling.validate()?;
        self.validate()?;
        if max_abs_flow_component.is_negative() {
            return Err(ChemistryError::InvalidFlowMagnitude {
                value: max_abs_flow_component,
            });
        }
        let legacy_signal = self.legacy_signal_rate();
        let one = Fx::ONE_RAW as i128;
        let flow_term =
            4i128 * self.advection_strength.raw() as i128 * max_abs_flow_component.raw() as i128;
        let limit = one * one;
        for channel in FieldChannel::ALL {
            let diffusion = if channel == FieldChannel::Signal {
                signaling
                    .effective_channel_rate(0, legacy_signal)
                    .map(|rate| rate.diffusion_rate)
                    .unwrap_or(legacy_signal.diffusion_rate)
            } else {
                self.diffusion_rates[channel.index()]
            };
            let lhs = diffusion.raw() as i128 * one + flow_term;
            if lhs > limit {
                return Err(ChemistryError::CflViolation {
                    channel,
                    diffusion_rate: diffusion,
                    advection_strength: self.advection_strength,
                    max_abs_flow_component,
                });
            }
        }
        signaling.validate_with_flow(
            self.advection_strength,
            max_abs_flow_component,
            legacy_signal,
        )?;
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
    #[error("max absolute flow component must be non-negative, got {value}")]
    InvalidFlowMagnitude { value: Fx },
    #[error(
        "CFL bound exceeded for {channel}: diffusion {diffusion_rate} + 4 * advection_strength {advection_strength} * max_abs_flow_component {max_abs_flow_component} must be <= 1"
    )]
    CflViolation {
        channel: FieldChannel,
        diffusion_rate: Fx,
        advection_strength: Fx,
        max_abs_flow_component: Fx,
    },
    /// Invalid signaling configuration or signal-channel CFL violation.
    #[error(transparent)]
    Signaling(#[from] SignalingError),
    /// Invalid cumulative sink state supplied to [`crate::Chemistry::restore_sinks`].
    #[error("invalid chemistry sink state: {0}")]
    InvalidSinkState(&'static str),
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
}
