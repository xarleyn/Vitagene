//! Stateless field update entry points and world-level orchestration.

use vitagene_core::Fx;
use vitagene_signaling::SignalChannelRate;
use vitagene_world::{FieldChannel, World};

use crate::config::{ChemistryConfig, ChemistryError};
use crate::report::{ChannelAudit, MAX_EXTRA_SIGNAL_CHANNELS, SignalChannelAudit, StepReport};

use super::passes::{advect_channel, decay_channel, diffuse_channel};

/// Applies one deterministic field update to the world using `config`.
///
/// Returns a [`StepReport`] with per-channel before/after totals and sink
/// accounting. Coefficient ranges are validated before any mutation happens;
/// the combined CFL bound against the world flow field is not checked here.
/// Use [`update_fields_checked`] or
/// [`ChemistryConfig::validate_with_flow`] when stability under flow must be
/// enforced.
pub fn update_fields(
    world: &mut World,
    config: &ChemistryConfig,
) -> Result<StepReport, ChemistryError> {
    config.validate()?;
    world.signaling().validate()?;
    Ok(update_world(world, config))
}

/// Validates coefficient ranges and the combined diffusion + advection CFL
/// bound against `world`'s current flow field, then applies one deterministic
/// update.
///
/// Returns an error without mutating `world` when validation fails.
pub fn update_fields_checked(
    world: &mut World,
    config: &ChemistryConfig,
) -> Result<StepReport, ChemistryError> {
    config.validate_with_flow_and_signaling(world.max_abs_flow_component(), world.signaling())?;
    Ok(update_world(world, config))
}

pub(super) fn update_world(world: &mut World, config: &ChemistryConfig) -> StepReport {
    let world_config = *world.config();
    let signaling = *world.signaling();
    let legacy_signal = config.legacy_signal_rate();
    let signal_species0_rate = signaling
        .effective_channel_rate(0, legacy_signal)
        .unwrap_or(legacy_signal);
    let extra_species = world.signal_channel_count().saturating_sub(1);
    let extra_rates: [SignalChannelRate; MAX_EXTRA_SIGNAL_CHANNELS] =
        std::array::from_fn(|index| {
            let species = (index + 1) as u8;
            signaling
                .effective_channel_rate(species, legacy_signal)
                .unwrap_or(SignalChannelRate::ZERO)
        });
    let base_diffusion: [Fx; FieldChannel::COUNT] = std::array::from_fn(|index| {
        if index == FieldChannel::Signal.index() {
            signal_species0_rate.diffusion_rate
        } else {
            config.diffusion_rates[index]
        }
    });
    let base_decay: [Fx; FieldChannel::COUNT] = std::array::from_fn(|index| {
        if index == FieldChannel::Signal.index() {
            signal_species0_rate.decay_rate
        } else {
            config.decay_rates[index]
        }
    });
    let before = world.field_totals_raw();
    let extra_before = world.extra_signal_totals_raw();
    let diffusion_applied = base_diffusion.iter().any(|rate| rate.is_positive())
        || extra_rates[..extra_species]
            .iter()
            .any(|rate| rate.diffusion_rate.is_positive());
    let decay_applied = base_decay.iter().any(|rate| rate.is_positive())
        || extra_rates[..extra_species]
            .iter()
            .any(|rate| rate.decay_rate.is_positive());
    let advection_applied = config.advection_strength.is_positive();
    let mut sinks = [0i64; FieldChannel::COUNT];
    let mut extra_sinks = [0i64; MAX_EXTRA_SIGNAL_CHANNELS];

    {
        let (fields, flow) = world.fields_and_flow_mut();
        let flow_data = flow.data();
        for channel in FieldChannel::ALL {
            let index = channel.index();
            let alpha = base_diffusion[index];
            let decay = base_decay[index];
            let (current, next) = fields.current_and_next_mut(channel);
            next.copy_from_slice(current);
            if alpha.is_positive() {
                diffuse_channel(current, next, &world_config, alpha);
            }
            if advection_applied {
                advect_channel(
                    current,
                    next,
                    flow_data,
                    &world_config,
                    config.advection_strength,
                );
            }
            if decay.is_positive() {
                sinks[index] = decay_channel(next, &world_config, decay);
            }
        }
        for index in 0..extra_species {
            let species = (index + 1) as u8;
            let rate = extra_rates[index];
            let (current, next) = fields.current_and_next_signal_mut(species);
            next.copy_from_slice(current);
            if rate.diffusion_rate.is_positive() {
                diffuse_channel(current, next, &world_config, rate.diffusion_rate);
            }
            if advection_applied {
                advect_channel(
                    current,
                    next,
                    flow_data,
                    &world_config,
                    config.advection_strength,
                );
            }
            if rate.decay_rate.is_positive() {
                extra_sinks[index] = decay_channel(next, &world_config, rate.decay_rate);
            }
        }
        fields.swap_buffers();
    }

    let after = world.field_totals_raw();
    let extra_after = world.extra_signal_totals_raw();
    let audits: [ChannelAudit; FieldChannel::COUNT] = std::array::from_fn(|index| {
        let channel = FieldChannel::ALL[index];
        let imbalance = before[index] - after[index] - sinks[index];
        ChannelAudit {
            channel,
            before_raw: before[index],
            after_raw: after[index],
            sink_raw: sinks[index],
            imbalance_raw: imbalance,
        }
    });
    let signal_audits: [SignalChannelAudit; MAX_EXTRA_SIGNAL_CHANNELS] =
        std::array::from_fn(|index| {
            if index < extra_species {
                let before_raw = extra_before[index];
                let after_raw = extra_after[index];
                let sink_raw = extra_sinks[index];
                SignalChannelAudit {
                    signal_channel: (index + 1) as u8,
                    before_raw,
                    after_raw,
                    sink_raw,
                    imbalance_raw: before_raw - after_raw - sink_raw,
                }
            } else {
                SignalChannelAudit::default()
            }
        });
    StepReport {
        audits,
        signal_audits,
        signal_audit_count: extra_species as u8,
        diffusion_applied,
        advection_applied,
        decay_applied,
    }
}
