//! Vitagene signaling subsystem v1: configurable chemical signal channels and
//! receptor routing.
//!
//! The legacy world exposes one physical `Signal` field channel. `SignalingConfig`
//! generalizes that channel into `1..=MAX_SIGNAL_CHANNELS` independently
//! diffusing/decaying chemical signal layers:
//!
//! * species `0` is the legacy `Signal` field channel; unless explicitly
//!   overridden its diffusion/decay rates come from the legacy
//!   `ChemistryConfig` signal entry, preserving legacy configurations byte for
//!   byte;
//! * species `1..channel_count` are extra signal layers allocated only when
//!   configured;
//! * `EMIT` channels (`0..16`) route through [`SignalingConfig::emit_target`]
//!   to a signal species (unmapped channels are rejected);
//! * `RECEIVE` slots (`0..16`) route through [`SignalingConfig::receive_target`]
//!   to a receptor's signal species (unmapped slots read zero).
//!
//! No species, cell type or signal name is hardcoded here: every route and
//! rate is explicit configuration data. Validation and CFL checks are pure
//! fixed-point functions so they can be tested and reused by the scheduler,
//! world and chemistry crates without hidden global state.

#![forbid(unsafe_code)]

use vitagene_core::Fx;

/// Maximum number of chemical signal species/layers.
///
/// This matches the 4-bit GeneVM `EMIT`/`RECEIVE` id space (`0..16`).
pub const MAX_SIGNAL_CHANNELS: usize = 16;

/// Number of 4-bit `EMIT` channels / `RECEIVE` slots in GeneVM v1.
pub const SIGNAL_ID_COUNT: usize = 16;

/// Marker for an unmapped `EMIT` channel or `RECEIVE` slot.
pub const UNMAPPED_SIGNAL_ID: u8 = u8::MAX;

/// Signal species index of the legacy single `Signal` field channel.
pub const LEGACY_SIGNAL_SPECIES: u8 = 0;

/// Diffusion and decay configuration for one chemical signal species.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SignalChannelRate {
    /// Explicit diffusion coefficient in `[0, 1]`.
    pub diffusion_rate: Fx,
    /// Decay fraction in `[0, 1]` removed per chemistry update.
    pub decay_rate: Fx,
}

impl SignalChannelRate {
    /// Creates a rate pair.
    pub const fn new(diffusion_rate: Fx, decay_rate: Fx) -> Self {
        Self {
            diffusion_rate,
            decay_rate,
        }
    }

    /// The zero rate pair (no diffusion, no decay).
    pub const ZERO: Self = Self {
        diffusion_rate: Fx::ZERO,
        decay_rate: Fx::ZERO,
    };
}

/// Errors from signaling configuration and CFL validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SignalingError {
    /// Channel count must be in `1..=MAX_SIGNAL_CHANNELS`.
    #[error("signal channel count {0} must be in 1..={max}", max = MAX_SIGNAL_CHANNELS)]
    InvalidChannelCount(u8),
    /// Diffusion/decay rate outside `[0, 1]`.
    #[error("signal channel {channel} {kind} rate {value} must be in [0, 1]")]
    InvalidSignalRate {
        channel: u8,
        kind: &'static str,
        value: Fx,
    },
    /// `EMIT` channel route points outside the configured species range.
    #[error(
        "emit channel {channel} route target {target} is outside 0..{channel_count} (or unmapped)"
    )]
    InvalidEmitRoute {
        channel: u8,
        target: u8,
        channel_count: u8,
    },
    /// `RECEIVE` slot route points outside the configured species range.
    #[error(
        "receive slot {slot} route target {target} is outside 0..{channel_count} (or unmapped)"
    )]
    InvalidReceiveSlot {
        slot: u8,
        target: u8,
        channel_count: u8,
    },
    /// Negative flow magnitude supplied to CFL validation.
    #[error("max absolute flow component must be non-negative, got {0}")]
    InvalidFlowMagnitude(Fx),
    /// Combined explicit diffusion/advection CFL bound exceeded.
    #[error(
        "CFL bound exceeded for signal channel {channel}: diffusion {diffusion_rate} + 4 * advection_strength {advection_strength} * max_abs_flow_component {max_abs_flow_component} must be <= 1"
    )]
    CflViolation {
        channel: u8,
        diffusion_rate: Fx,
        advection_strength: Fx,
        max_abs_flow_component: Fx,
    },
}

/// Deterministic configuration of chemical signal channels and receptors.
///
/// The default is the legacy single-channel configuration: one species
/// (index `0`, the existing `Signal` field), legacy `ChemistryConfig` rates
/// inherited for species `0`, every `EMIT` channel `0..16` routed to species
/// `0`, and every `RECEIVE` slot `0..16` reading species `0`. This reproduces
/// pre-signaling v1 behavior without changing any legacy state hash or
/// snapshot bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignalingConfig {
    channel_count: u8,
    rates: [Option<SignalChannelRate>; MAX_SIGNAL_CHANNELS],
    emit_routes: [u8; SIGNAL_ID_COUNT],
    receive_slots: [u8; SIGNAL_ID_COUNT],
}

impl Default for SignalingConfig {
    fn default() -> Self {
        Self {
            channel_count: 1,
            rates: [None; MAX_SIGNAL_CHANNELS],
            emit_routes: [LEGACY_SIGNAL_SPECIES; SIGNAL_ID_COUNT],
            receive_slots: [LEGACY_SIGNAL_SPECIES; SIGNAL_ID_COUNT],
        }
    }
}

impl SignalingConfig {
    /// Creates a configuration with `channel_count` species and the legacy
    /// identity routes (all `EMIT`/`RECEIVE` ids route to species `0`).
    /// Callers that want per-channel routing use the `with_*` builders.
    pub const fn new(channel_count: u8) -> Self {
        Self {
            channel_count,
            rates: [None; MAX_SIGNAL_CHANNELS],
            emit_routes: [LEGACY_SIGNAL_SPECIES; SIGNAL_ID_COUNT],
            receive_slots: [LEGACY_SIGNAL_SPECIES; SIGNAL_ID_COUNT],
        }
    }

    /// Returns the legacy single-channel configuration.
    pub const fn legacy() -> Self {
        Self::new(1)
    }

    /// True when this configuration is byte-for-byte equivalent to the legacy
    /// single-channel configuration (used to preserve legacy hashes/snapshots).
    pub fn is_legacy(&self) -> bool {
        self.channel_count == 1
            && self.rates.iter().all(Option::is_none)
            && self.emit_routes.iter().all(|r| *r == 0)
            && self.receive_slots.iter().all(|r| *r == 0)
    }

    /// Number of configured signal species (`1..=MAX_SIGNAL_CHANNELS`).
    pub const fn channel_count(&self) -> u8 {
        self.channel_count
    }

    /// Sets the number of signal species. Invalid counts are rejected by
    /// [`SignalingConfig::validate`].
    pub const fn with_channel_count(mut self, channel_count: u8) -> Self {
        self.channel_count = channel_count;
        self
    }

    /// Sets an explicit diffusion/decay rate override for one species.
    ///
    /// Species `0` without an override inherits the legacy `ChemistryConfig`
    /// `Signal` rates; species `>= 1` without an override have zero rates.
    pub fn with_channel_rate(mut self, species: u8, rate: SignalChannelRate) -> Self {
        if (species as usize) < MAX_SIGNAL_CHANNELS {
            self.rates[species as usize] = Some(rate);
        }
        self
    }

    /// Removes an explicit rate override for one species.
    pub fn without_channel_rate(mut self, species: u8) -> Self {
        if (species as usize) < MAX_SIGNAL_CHANNELS {
            self.rates[species as usize] = None;
        }
        self
    }

    /// Maps one `EMIT` channel (`0..16`) to a configured species.
    pub fn with_emit_route(mut self, channel: u8, target: u8) -> Self {
        if (channel as usize) < SIGNAL_ID_COUNT {
            self.emit_routes[channel as usize] = target;
        }
        self
    }

    /// Marks one `EMIT` channel (`0..16`) as unmapped (emission rejected).
    pub fn without_emit_route(mut self, channel: u8) -> Self {
        if (channel as usize) < SIGNAL_ID_COUNT {
            self.emit_routes[channel as usize] = UNMAPPED_SIGNAL_ID;
        }
        self
    }

    /// Maps one `RECEIVE` slot (`0..16`) to a configured species (receptor).
    pub fn with_receive_slot(mut self, slot: u8, target: u8) -> Self {
        if (slot as usize) < SIGNAL_ID_COUNT {
            self.receive_slots[slot as usize] = target;
        }
        self
    }

    /// Marks one `RECEIVE` slot (`0..16`) as having no receptor (reads zero).
    pub fn without_receive_slot(mut self, slot: u8) -> Self {
        if (slot as usize) < SIGNAL_ID_COUNT {
            self.receive_slots[slot as usize] = UNMAPPED_SIGNAL_ID;
        }
        self
    }

    /// Raw per-species rate overrides in `0..channel_count` order.
    pub fn rate_overrides(&self) -> &[Option<SignalChannelRate>; MAX_SIGNAL_CHANNELS] {
        &self.rates
    }

    /// Raw `EMIT` route table (`0..16`, [`UNMAPPED_SIGNAL_ID`] = unmapped).
    pub fn emit_routes(&self) -> &[u8; SIGNAL_ID_COUNT] {
        &self.emit_routes
    }

    /// Raw `RECEIVE` slot table (`0..16`, [`UNMAPPED_SIGNAL_ID`] = unmapped).
    pub fn receive_slots(&self) -> &[u8; SIGNAL_ID_COUNT] {
        &self.receive_slots
    }

    /// Constructs a configuration from raw parts and validates it.
    pub fn from_parts(
        channel_count: u8,
        rates: &[Option<SignalChannelRate>; MAX_SIGNAL_CHANNELS],
        emit_routes: &[u8; SIGNAL_ID_COUNT],
        receive_slots: &[u8; SIGNAL_ID_COUNT],
    ) -> Result<Self, SignalingError> {
        let config = Self {
            channel_count,
            rates: *rates,
            emit_routes: *emit_routes,
            receive_slots: *receive_slots,
        };
        config.validate()?;
        Ok(config)
    }

    /// Validates channel count, rate ranges and route targets.
    pub fn validate(&self) -> Result<(), SignalingError> {
        if self.channel_count == 0 || self.channel_count as usize > MAX_SIGNAL_CHANNELS {
            return Err(SignalingError::InvalidChannelCount(self.channel_count));
        }
        for (species, rate) in self
            .rates
            .iter()
            .enumerate()
            .take(self.channel_count as usize)
        {
            if let Some(rate) = rate {
                if rate.diffusion_rate < Fx::ZERO || rate.diffusion_rate > Fx::ONE {
                    return Err(SignalingError::InvalidSignalRate {
                        channel: species as u8,
                        kind: "diffusion",
                        value: rate.diffusion_rate,
                    });
                }
                if rate.decay_rate < Fx::ZERO || rate.decay_rate > Fx::ONE {
                    return Err(SignalingError::InvalidSignalRate {
                        channel: species as u8,
                        kind: "decay",
                        value: rate.decay_rate,
                    });
                }
            }
        }
        // Reject overrides for inactive species as well: stale config data
        // would make snapshot roundtrips ambiguous.
        for species in self.channel_count as usize..MAX_SIGNAL_CHANNELS {
            if self.rates[species].is_some() {
                return Err(SignalingError::InvalidChannelCount(self.channel_count));
            }
        }
        for (channel, &target) in self.emit_routes.iter().enumerate() {
            if target != UNMAPPED_SIGNAL_ID && target >= self.channel_count {
                return Err(SignalingError::InvalidEmitRoute {
                    channel: channel as u8,
                    target,
                    channel_count: self.channel_count,
                });
            }
        }
        for (slot, &target) in self.receive_slots.iter().enumerate() {
            if target != UNMAPPED_SIGNAL_ID && target >= self.channel_count {
                return Err(SignalingError::InvalidReceiveSlot {
                    slot: slot as u8,
                    target,
                    channel_count: self.channel_count,
                });
            }
        }
        Ok(())
    }

    /// Effective rate for an active species.
    ///
    /// * species `0` falls back to `legacy_channel_zero` when no override is
    ///   configured, preserving legacy `ChemistryConfig::Signal` behavior;
    /// * other species without an override have [`SignalChannelRate::ZERO`].
    ///
    /// Returns `None` when `species >= channel_count`.
    pub fn effective_channel_rate(
        &self,
        species: u8,
        legacy_channel_zero: SignalChannelRate,
    ) -> Option<SignalChannelRate> {
        if species >= self.channel_count {
            return None;
        }
        if let Some(rate) = self.rates[species as usize] {
            Some(rate)
        } else if species == LEGACY_SIGNAL_SPECIES {
            Some(legacy_channel_zero)
        } else {
            Some(SignalChannelRate::ZERO)
        }
    }

    /// Resolves a GeneVM `EMIT` channel to a signal species, or `None` when
    /// the channel is out of range or configured as unmapped.
    pub fn emit_target(&self, channel: u8) -> Option<u8> {
        let target = *self.emit_routes.get(channel as usize)?;
        if target == UNMAPPED_SIGNAL_ID || target >= self.channel_count {
            None
        } else {
            Some(target)
        }
    }

    /// Resolves a GeneVM `RECEIVE` slot (receptor) to a signal species, or
    /// `None` when the slot is out of range or has no receptor configured.
    pub fn receive_target(&self, slot: u8) -> Option<u8> {
        let target = *self.receive_slots.get(slot as usize)?;
        if target == UNMAPPED_SIGNAL_ID || target >= self.channel_count {
            None
        } else {
            Some(target)
        }
    }

    /// Validates coefficient ranges, routes and the combined explicit
    /// diffusion + advection CFL bound for every active signal species.
    ///
    /// The bound is the same as the world chemistry CFL:
    /// `diffusion_rate + 4 * advection_strength * max_abs_flow_component <= 1`.
    pub fn validate_with_flow(
        &self,
        advection_strength: Fx,
        max_abs_flow_component: Fx,
        legacy_channel_zero: SignalChannelRate,
    ) -> Result<(), SignalingError> {
        self.validate()?;
        if max_abs_flow_component.is_negative() {
            return Err(SignalingError::InvalidFlowMagnitude(max_abs_flow_component));
        }
        if advection_strength < Fx::ZERO || advection_strength > Fx::ONE {
            return Err(SignalingError::InvalidSignalRate {
                channel: 0,
                kind: "advection",
                value: advection_strength,
            });
        }
        let one = Fx::ONE_RAW as i128;
        let flow_term =
            4i128 * advection_strength.raw() as i128 * max_abs_flow_component.raw() as i128;
        let limit = one * one;
        for species in 0..self.channel_count {
            let Some(rate) = self.effective_channel_rate(species, legacy_channel_zero) else {
                continue;
            };
            let lhs = rate.diffusion_rate.raw() as i128 * one + flow_term;
            if lhs > limit {
                return Err(SignalingError::CflViolation {
                    channel: species,
                    diffusion_rate: rate.diffusion_rate,
                    advection_strength,
                    max_abs_flow_component,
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
    fn default_is_legacy_and_valid() {
        let config = SignalingConfig::default();
        assert!(config.is_legacy());
        assert_eq!(config.validate(), Ok(()));
        assert_eq!(config.channel_count(), 1);
        for channel in 0..16u8 {
            assert_eq!(config.emit_target(channel), Some(0));
            assert_eq!(config.receive_target(channel), Some(0));
        }
        assert_eq!(config.emit_target(16), None);
        assert_eq!(config.receive_target(16), None);
        let legacy = SignalChannelRate::new(Fx::from_ratio(1, 4), Fx::from_ratio(1, 4));
        assert_eq!(config.effective_channel_rate(0, legacy), Some(legacy));
        assert_eq!(config.effective_channel_rate(1, legacy), None);
    }

    #[test]
    fn multichannel_routes_are_independent_config_data() {
        let config = SignalingConfig::default()
            .with_channel_count(3)
            .with_channel_rate(1, SignalChannelRate::new(Fx::HALF, Fx::from_ratio(1, 8)))
            .with_emit_route(0, 0)
            .with_emit_route(1, 2)
            .without_emit_route(2)
            .with_receive_slot(0, 2)
            .with_receive_slot(1, 1)
            .without_receive_slot(2);
        assert!(!config.is_legacy());
        assert_eq!(config.validate(), Ok(()));
        assert_eq!(config.emit_target(0), Some(0));
        assert_eq!(config.emit_target(1), Some(2));
        assert_eq!(config.emit_target(2), None);
        assert_eq!(config.receive_target(0), Some(2));
        assert_eq!(config.receive_target(1), Some(1));
        assert_eq!(config.receive_target(2), None);
        let legacy = SignalChannelRate::new(Fx::from_ratio(1, 4), Fx::from_ratio(1, 4));
        assert_eq!(config.effective_channel_rate(0, legacy), Some(legacy));
        assert_eq!(
            config.effective_channel_rate(1, legacy),
            Some(SignalChannelRate::new(Fx::HALF, Fx::from_ratio(1, 8)))
        );
        assert_eq!(
            config.effective_channel_rate(2, legacy),
            Some(SignalChannelRate::ZERO)
        );
    }

    #[test]
    fn invalid_configs_are_rejected_with_typed_errors() {
        assert_eq!(
            SignalingConfig::new(0).validate(),
            Err(SignalingError::InvalidChannelCount(0))
        );
        assert_eq!(
            SignalingConfig::new(17).validate(),
            Err(SignalingError::InvalidChannelCount(17))
        );
        let bad_rate = SignalingConfig::new(2)
            .with_channel_rate(1, SignalChannelRate::new(Fx::from_int(2), Fx::ZERO));
        assert!(matches!(
            bad_rate.validate(),
            Err(SignalingError::InvalidSignalRate {
                channel: 1,
                kind: "diffusion",
                ..
            })
        ));
        let bad_decay = SignalingConfig::new(2)
            .with_channel_rate(1, SignalChannelRate::new(Fx::ZERO, Fx::NEG_ONE));
        assert!(matches!(
            bad_decay.validate(),
            Err(SignalingError::InvalidSignalRate {
                channel: 1,
                kind: "decay",
                ..
            })
        ));
        let stale = SignalingConfig::new(2)
            .with_channel_rate(2, SignalChannelRate::new(Fx::ZERO, Fx::ZERO));
        assert_eq!(
            stale.validate(),
            Err(SignalingError::InvalidChannelCount(2))
        );
        let bad_route = SignalingConfig::new(2).with_emit_route(0, 2);
        assert_eq!(
            bad_route.validate(),
            Err(SignalingError::InvalidEmitRoute {
                channel: 0,
                target: 2,
                channel_count: 2
            })
        );
        let bad_slot = SignalingConfig::new(2).with_receive_slot(3, 2);
        assert_eq!(
            bad_slot.validate(),
            Err(SignalingError::InvalidReceiveSlot {
                slot: 3,
                target: 2,
                channel_count: 2
            })
        );
    }

    #[test]
    fn cfl_validation_covers_extra_signal_channels() {
        let legacy = SignalChannelRate::new(Fx::from_ratio(1, 4), Fx::ZERO);
        // Species 0 inherits legacy 0.25, species 1 has 0.5, advection 0.25,
        // flow 0.5: species 0 -> 0.25 + 0.5 = 0.75; species 1 -> 1.0 exact.
        let config = SignalingConfig::new(2)
            .with_channel_rate(1, SignalChannelRate::new(Fx::HALF, Fx::ZERO));
        assert_eq!(
            config.validate_with_flow(Fx::from_ratio(1, 4), Fx::HALF, legacy),
            Ok(())
        );
        // Advection alone just over the bound rejects species 0 first.
        let over_flow = Fx::from_raw(Fx::from_ratio(1, 2).raw() + 1);
        let over = SignalingConfig::new(2)
            .with_channel_rate(1, SignalChannelRate::new(Fx::from_ratio(1, 2), Fx::ZERO));
        assert!(matches!(
            over.validate_with_flow(Fx::from_ratio(1, 2), over_flow, legacy),
            Err(SignalingError::CflViolation { channel: 0, .. })
        ));
        // With species 0 forced to zero, species 1 (0.5 + 4*0.25*0.5 just
        // over 1.0) is the violating channel.
        let config_over = over.with_channel_rate(0, SignalChannelRate::new(Fx::ZERO, Fx::ZERO));
        let half_over_flow = Fx::from_raw(Fx::from_ratio(1, 2).raw() + 1);
        assert!(matches!(
            config_over.validate_with_flow(Fx::from_ratio(1, 4), half_over_flow, legacy),
            Err(SignalingError::CflViolation { channel: 1, .. })
        ));
        let exact_flow = Fx::from_ratio(1, 2);
        assert_eq!(
            config_over.validate_with_flow(Fx::from_ratio(1, 4), exact_flow, legacy),
            Ok(())
        );
        assert_eq!(
            SignalingConfig::new(2).validate_with_flow(Fx::ZERO, Fx::NEG_ONE, legacy),
            Err(SignalingError::InvalidFlowMagnitude(Fx::NEG_ONE))
        );
    }

    #[test]
    fn from_parts_roundtrips_and_validates() {
        let config = SignalingConfig::new(2)
            .with_channel_rate(1, SignalChannelRate::new(Fx::HALF, Fx::from_ratio(1, 4)))
            .with_emit_route(1, 1)
            .without_receive_slot(15);
        let rebuilt = SignalingConfig::from_parts(
            config.channel_count(),
            config.rate_overrides(),
            config.emit_routes(),
            config.receive_slots(),
        )
        .unwrap();
        assert_eq!(rebuilt, config);
    }
}
