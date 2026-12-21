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
#[path = "../tests/unit/config.rs"]
mod tests;
