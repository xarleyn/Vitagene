//! Deterministic, mass-conserving field update system.
//!
//! One update step combines three double-buffered passes over the chunked
//! world grid:
//!
//! 1. **Diffusion** — pairwise flux exchange across right/down cell edges
//!    (`rate * (a - b) / 4` per edge). Every flux is subtracted from one cell
//!    and added to the other, so the total is conserved exactly.
//! 2. **Advection** (optional) — upwind pairwise flux across the same edges
//!    driven by the world flow field and scaled by `advection_strength`. Every
//!    flux is again applied symmetrically, so mass is conserved exactly.
//! 3. **Decay** — removes a fixed-point fraction of positive cell values and
//!    records the removed amount in the sink ledger.
//!
//! Diffusion and advection deltas are accumulated into the next buffer from
//! the immutable current buffer (Jacobi style); decay is applied to the next
//! buffer before the buffers are swapped.

use vitagene_core::{Fx, Vec2};
use vitagene_signaling::SignalChannelRate;
use vitagene_world::{Boundary, FieldChannel, World, WorldConfig};

use crate::config::{ChemistryConfig, ChemistryError};
use crate::report::{ChannelAudit, MAX_EXTRA_SIGNAL_CHANNELS, SignalChannelAudit, StepReport};

const ONE_RAW: i64 = 1 << 16;

/// Stateful chemistry driver that holds configuration and cumulative sinks.
///
/// [`Chemistry::step`] applies one update to a [`World`] and returns a
/// per-channel conservation report. [`update_fields`] is the equivalent
/// stateless entry point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chemistry {
    config: ChemistryConfig,
    cumulative_sinks_raw: [i64; FieldChannel::COUNT],
    /// Cumulative decay sinks for extra chemical signal species `1..`
    /// (index `species - 1`); species `0` is the legacy `Signal` sink above.
    extra_signal_sinks_raw: [i64; MAX_EXTRA_SIGNAL_CHANNELS],
}

impl Default for Chemistry {
    fn default() -> Self {
        Self::new(ChemistryConfig::default()).expect("default chemistry config is valid")
    }
}

impl Chemistry {
    /// Creates a chemistry driver from a validated configuration.
    pub fn new(config: ChemistryConfig) -> Result<Self, ChemistryError> {
        config.validate()?;
        Ok(Self {
            config,
            cumulative_sinks_raw: [0; FieldChannel::COUNT],
            extra_signal_sinks_raw: [0; MAX_EXTRA_SIGNAL_CHANNELS],
        })
    }

    /// Reconstructs a chemistry driver with exact cumulative sinks (used by
    /// checkpoint restore). Rejects negative sinks or over-long extra arrays.
    pub fn restore_sinks(
        config: ChemistryConfig,
        cumulative_sinks_raw: &[i64],
        extra_signal_sinks_raw: &[i64],
    ) -> Result<Self, ChemistryError> {
        config.validate()?;
        if cumulative_sinks_raw.len() != FieldChannel::COUNT {
            return Err(ChemistryError::InvalidSinkState(
                "base cumulative sink count must be 7",
            ));
        }
        if extra_signal_sinks_raw.len() > MAX_EXTRA_SIGNAL_CHANNELS {
            return Err(ChemistryError::InvalidSinkState(
                "extra signal sink count exceeds maximum",
            ));
        }
        if cumulative_sinks_raw.iter().any(|v| *v < 0)
            || extra_signal_sinks_raw.iter().any(|v| *v < 0)
        {
            return Err(ChemistryError::InvalidSinkState(
                "cumulative sinks must be non-negative",
            ));
        }
        let mut base = [0i64; FieldChannel::COUNT];
        base.copy_from_slice(cumulative_sinks_raw);
        let mut extra = [0i64; MAX_EXTRA_SIGNAL_CHANNELS];
        extra[..extra_signal_sinks_raw.len()].copy_from_slice(extra_signal_sinks_raw);
        Ok(Self {
            config,
            cumulative_sinks_raw: base,
            extra_signal_sinks_raw: extra,
        })
    }

    /// Current configuration.
    pub fn config(&self) -> &ChemistryConfig {
        &self.config
    }

    /// Replaces the configuration after validating it.
    pub fn set_config(&mut self, config: ChemistryConfig) -> Result<(), ChemistryError> {
        config.validate()?;
        self.config = config;
        Ok(())
    }

    /// Validates the configuration against `world`'s current flow field and
    /// signaling configuration, including the combined diffusion + advection
    /// CFL bound for base and extra signal channels.
    ///
    /// Callers should run this after setting or changing flow fields or the
    /// chemistry/signaling configuration. [`Chemistry::new`] and
    /// [`Chemistry::set_config`] only validate coefficient ranges because no
    /// world is available there.
    pub fn validate_for_world(&self, world: &World) -> Result<(), ChemistryError> {
        self.config
            .validate_with_flow_and_signaling(world.max_abs_flow_component(), world.signaling())
    }

    /// Cumulative decay sink per channel in raw Q16.16 units since the last reset.
    pub fn cumulative_sinks_raw(&self) -> &[i64; FieldChannel::COUNT] {
        &self.cumulative_sinks_raw
    }

    /// Cumulative decay sink for one channel in raw Q16.16 units.
    pub fn cumulative_sink_raw(&self, channel: FieldChannel) -> i64 {
        self.cumulative_sinks_raw[channel.index()]
    }

    /// Cumulative decay sink for one chemical signal species (`0` is legacy
    /// `Signal`, extra species `1..` are stored separately).
    pub fn cumulative_signal_sink_raw(&self, species: u8) -> i64 {
        if species == 0 {
            self.cumulative_sinks_raw[FieldChannel::Signal.index()]
        } else {
            self.extra_signal_sinks_raw
                .get(species as usize - 1)
                .copied()
                .unwrap_or(0)
        }
    }

    /// Cumulative decay sinks for extra signal species `1..` in order.
    pub fn extra_signal_sinks_raw(&self) -> &[i64; MAX_EXTRA_SIGNAL_CHANNELS] {
        &self.extra_signal_sinks_raw
    }

    /// Resets all cumulative sink counters to zero.
    pub fn reset_sinks(&mut self) {
        self.cumulative_sinks_raw = [0; FieldChannel::COUNT];
        self.extra_signal_sinks_raw = [0; MAX_EXTRA_SIGNAL_CHANNELS];
    }

    /// Applies one deterministic field update to the world.
    ///
    /// This validates coefficient ranges (already guaranteed by construction)
    /// but does not re-check the combined CFL bound against the world flow;
    /// use [`Chemistry::validate_for_world`] or [`Chemistry::step_checked`]
    /// when non-negativity under strong flow must be enforced.
    pub fn step(&mut self, world: &mut World) -> Result<StepReport, ChemistryError> {
        world.signaling().validate()?;
        let report = update_world(world, &self.config);
        for channel in FieldChannel::ALL {
            let index = channel.index();
            self.cumulative_sinks_raw[index] += report.audits[index].sink_raw;
        }
        for audit in report.signal_audits() {
            let index = audit.signal_channel as usize - 1;
            self.extra_signal_sinks_raw[index] += audit.sink_raw;
        }
        Ok(report)
    }

    /// Validates the combined CFL bound against `world`'s flow field and then
    /// applies one deterministic update.
    ///
    /// Returns an error without mutating `world` or cumulative sinks when
    /// validation fails.
    pub fn step_checked(&mut self, world: &mut World) -> Result<StepReport, ChemistryError> {
        self.validate_for_world(world)?;
        self.step(world)
    }
}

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

fn update_world(world: &mut World, config: &ChemistryConfig) -> StepReport {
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

fn add_raw_sat(target: &mut Fx, delta: i64) {
    let sum = target.raw() as i64 + delta;
    *target = Fx::from_raw(sum.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
}

/// Applies `flux` from cell `a` to cell `b` (`a -= flux`, `b += flux`).
fn apply_flux(next: &mut [Fx], a: usize, b: usize, flux: i64) {
    add_raw_sat(&mut next[a], -flux);
    add_raw_sat(&mut next[b], flux);
}

fn right_neighbor(x: u32, width: u32, boundary: Boundary) -> Option<u32> {
    if x + 1 < width {
        Some(x + 1)
    } else if boundary == Boundary::Toroidal && width > 1 {
        Some(0)
    } else {
        None
    }
}

fn down_neighbor(y: u32, height: u32, boundary: Boundary) -> Option<u32> {
    if y + 1 < height {
        Some(y + 1)
    } else if boundary == Boundary::Toroidal && height > 1 {
        Some(0)
    } else {
        None
    }
}

fn diffuse_channel(current: &[Fx], next: &mut [Fx], world_config: &WorldConfig, alpha: Fx) {
    let width_cells = world_config.width_cells;
    let height_cells = world_config.height_cells;
    let width = width_cells as usize;
    let boundary = world_config.boundary;
    let alpha_raw = alpha.raw() as i128;
    let divisor = 4 * ONE_RAW as i128;

    for rect in world_config.iter_chunks() {
        for y in rect.y0..rect.y1() {
            let row = y as usize * width;
            for x in rect.x0..rect.x1() {
                let i = row + x as usize;
                let a_raw = current[i].raw() as i64;

                if let Some(nx) = right_neighbor(x, width_cells, boundary) {
                    let j = row + nx as usize;
                    let diff = a_raw - current[j].raw() as i64;
                    if diff != 0 {
                        let flux = ((diff as i128 * alpha_raw) / divisor) as i64;
                        if flux != 0 {
                            apply_flux(next, i, j, flux);
                        }
                    }
                }

                if let Some(ny) = down_neighbor(y, height_cells, boundary) {
                    let j = ny as usize * width + x as usize;
                    let diff = a_raw - current[j].raw() as i64;
                    if diff != 0 {
                        let flux = ((diff as i128 * alpha_raw) / divisor) as i64;
                        if flux != 0 {
                            apply_flux(next, i, j, flux);
                        }
                    }
                }
            }
        }
    }
}

fn advect_coeff_raw(velocity: Fx, strength_raw: i64) -> i64 {
    ((velocity.raw() as i128 * strength_raw as i128) / ONE_RAW as i128) as i64
}

fn transfer_amount(coeff_raw: i64, donor_raw: i64) -> i64 {
    if coeff_raw <= 0 || donor_raw <= 0 {
        return 0;
    }
    let amount = ((coeff_raw as i128 * donor_raw as i128) / ONE_RAW as i128) as i64;
    amount.clamp(0, donor_raw)
}

fn advect_channel(
    current: &[Fx],
    next: &mut [Fx],
    flow: &[Vec2],
    world_config: &WorldConfig,
    strength: Fx,
) {
    let width_cells = world_config.width_cells;
    let height_cells = world_config.height_cells;
    let width = width_cells as usize;
    let boundary = world_config.boundary;
    let strength_raw = strength.raw() as i64;

    for rect in world_config.iter_chunks() {
        for y in rect.y0..rect.y1() {
            let row = y as usize * width;
            for x in rect.x0..rect.x1() {
                let i = row + x as usize;

                if let Some(nx) = right_neighbor(x, width_cells, boundary) {
                    let j = row + nx as usize;
                    let coeff = advect_coeff_raw(flow[i].x, strength_raw);
                    if coeff > 0 {
                        let amount = transfer_amount(coeff, current[i].raw() as i64);
                        if amount > 0 {
                            apply_flux(next, i, j, amount);
                        }
                    } else if coeff < 0 {
                        let amount = transfer_amount(-coeff, current[j].raw() as i64);
                        if amount > 0 {
                            apply_flux(next, j, i, amount);
                        }
                    }
                }

                if let Some(ny) = down_neighbor(y, height_cells, boundary) {
                    let j = ny as usize * width + x as usize;
                    let coeff = advect_coeff_raw(flow[i].y, strength_raw);
                    if coeff > 0 {
                        let amount = transfer_amount(coeff, current[i].raw() as i64);
                        if amount > 0 {
                            apply_flux(next, i, j, amount);
                        }
                    } else if coeff < 0 {
                        let amount = transfer_amount(-coeff, current[j].raw() as i64);
                        if amount > 0 {
                            apply_flux(next, j, i, amount);
                        }
                    }
                }
            }
        }
    }
}

fn decay_channel(next: &mut [Fx], world_config: &WorldConfig, decay: Fx) -> i64 {
    let width = world_config.width_cells as usize;
    let decay_raw = decay.raw() as i128;
    let mut sink = 0i64;
    for rect in world_config.iter_chunks() {
        for y in rect.y0..rect.y1() {
            let row = y as usize * width;
            for x in rect.x0..rect.x1() {
                let i = row + x as usize;
                let value = next[i];
                if value.is_positive() {
                    let value_raw = value.raw() as i64;
                    let removed = ((value_raw as i128 * decay_raw) / ONE_RAW as i128) as i64;
                    let removed = removed.clamp(0, value_raw);
                    if removed > 0 {
                        next[i] = Fx::from_raw((value_raw - removed) as i32);
                        sink += removed;
                    }
                }
            }
        }
    }
    sink
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use vitagene_core::Pcg32;
    use vitagene_signaling::{SignalChannelRate, SignalingConfig, SignalingError};
    use vitagene_world::WorldConfig;

    const S: i64 = 65536;

    fn make_world(width: u32, height: u32, boundary: Boundary) -> World {
        World::new(
            WorldConfig::new(width, height, Fx::ONE)
                .with_chunk_size(4)
                .with_boundary(boundary),
        )
        .unwrap()
    }

    #[test]
    fn diffusion_conserves_mass_and_keeps_fields_nonnegative() {
        for boundary in [Boundary::Toroidal, Boundary::Walled] {
            let mut world = make_world(9, 7, boundary);
            let mut rng = Pcg32::from_parts(123, 0, 0, 0);
            for channel in FieldChannel::ALL {
                for y in 0..7 {
                    for x in 0..9 {
                        let raw = rng.next_bounded_u32(20 * 65536) as i32;
                        world.set_field(channel, x, y, Fx::from_raw(raw));
                    }
                }
            }
            let config = ChemistryConfig::default()
                .with_diffusion_rate(FieldChannel::Light, Fx::from_ratio(1, 8))
                .with_diffusion_rate(FieldChannel::Nutrients, Fx::HALF)
                .with_diffusion_rate(FieldChannel::Temperature, Fx::ONE)
                .with_diffusion_rate(FieldChannel::Signal, Fx::from_ratio(3, 4))
                .with_decay_rate(FieldChannel::Oxygen, Fx::from_ratio(1, 10));
            let initial = world.field_totals_raw();
            let mut previous = initial;
            let mut cumulative_sink = [0i64; FieldChannel::COUNT];
            for _ in 0..5 {
                let report = update_fields(&mut world, &config).unwrap();
                assert!(report.is_conserved(), "report: {report:?}");
                assert_eq!(report.max_abs_imbalance_raw(), 0);
                assert!(report.diffusion_applied);
                assert!(report.decay_applied);
                assert!(!report.advection_applied);
                let after = world.field_totals_raw();
                for channel in FieldChannel::ALL {
                    let idx = channel.index();
                    let audit = report.audit(channel);
                    assert_eq!(audit.channel, channel);
                    assert_eq!(audit.before_raw, previous[idx]);
                    assert_eq!(audit.after_raw, after[idx]);
                    assert_eq!(audit.imbalance_raw, 0);
                    assert!(audit.sink_raw >= 0);
                    assert_eq!(audit.before_raw - audit.after_raw, audit.sink_raw);
                    cumulative_sink[idx] += audit.sink_raw;
                    // Once decayed, mass never returns: after <= previous.
                    assert!(after[idx] <= previous[idx]);
                }
                for channel in FieldChannel::ALL {
                    for y in 0..7 {
                        for x in 0..9 {
                            assert!(world.get_field(channel, x, y) >= Fx::ZERO);
                        }
                    }
                }
                previous = after;
            }
            for channel in FieldChannel::ALL {
                let idx = channel.index();
                assert_eq!(initial[idx] - previous[idx], cumulative_sink[idx]);
            }
            assert_eq!(cumulative_sink[FieldChannel::Light.index()], 0);
            assert!(cumulative_sink[FieldChannel::Oxygen.index()] > 0);
        }
    }

    #[test]
    fn uniform_field_stays_uniform() {
        for boundary in [Boundary::Toroidal, Boundary::Walled] {
            for decay in [Fx::ZERO, Fx::from_ratio(1, 4)] {
                let mut world = make_world(8, 6, boundary);
                for (index, channel) in FieldChannel::ALL.into_iter().enumerate() {
                    world.fill_field(channel, Fx::from_int(4 + index as i32));
                }
                let config = ChemistryConfig::uniform(Fx::from_ratio(2, 5), decay);
                let report = update_fields(&mut world, &config).unwrap();
                assert!(report.is_conserved());
                for (index, channel) in FieldChannel::ALL.into_iter().enumerate() {
                    let initial = Fx::from_int(4 + index as i32);
                    let removed_raw = if initial.is_positive() {
                        ((initial.raw() as i128 * decay.raw() as i128) / S as i128) as i32
                    } else {
                        0
                    };
                    let expected = Fx::from_raw(initial.raw() - removed_raw);
                    for y in 0..6 {
                        for x in 0..8 {
                            assert_eq!(world.get_field(channel, x, y), expected);
                        }
                    }
                    let cells = 48i64;
                    let audit = report.audit(channel);
                    assert_eq!(audit.before_raw, initial.raw() as i64 * cells);
                    assert_eq!(audit.sink_raw, removed_raw as i64 * cells);
                    assert_eq!(audit.after_raw, expected.raw() as i64 * cells);
                    assert_eq!(audit.imbalance_raw, 0);
                }
            }
        }
    }

    #[test]
    fn gradient_spreads_monotonically() {
        let mut world =
            World::new(WorldConfig::new(9, 1, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
        for x in 0..9u32 {
            let value = if x < 4 {
                Fx::from_int(10)
            } else if x == 4 {
                Fx::from_int(5)
            } else {
                Fx::ZERO
            };
            world.set_field(FieldChannel::Nutrients, x, 0, value);
        }
        let config = ChemistryConfig::default()
            .with_diffusion_rate(FieldChannel::Nutrients, Fx::from_ratio(1, 2));
        let gradient_energy = |world: &World| -> i128 {
            (0..8u32)
                .map(|x| {
                    let diff = (world.get_field(FieldChannel::Nutrients, x + 1, 0).raw()
                        - world.get_field(FieldChannel::Nutrients, x, 0).raw())
                        as i128;
                    diff * diff
                })
                .sum()
        };
        let initial_total = world.field_total_raw(FieldChannel::Nutrients);
        assert_eq!(initial_total, 45 * S);
        let mut prev_energy = gradient_energy(&world);
        let initial_high_edge = world.get_field(FieldChannel::Nutrients, 3, 0);
        let mut prev_high_edge = initial_high_edge;
        let mut prev_low_edge = world.get_field(FieldChannel::Nutrients, 4, 0);
        assert_eq!(prev_high_edge, Fx::from_int(10));
        assert_eq!(prev_low_edge, Fx::from_int(5));

        for _ in 0..4 {
            let report = update_fields(&mut world, &config).unwrap();
            assert!(report.is_conserved());
            let high_edge = world.get_field(FieldChannel::Nutrients, 3, 0);
            let low_edge = world.get_field(FieldChannel::Nutrients, 4, 0);
            assert!(high_edge <= prev_high_edge);
            assert!(low_edge >= prev_low_edge);
            prev_high_edge = high_edge;
            prev_low_edge = low_edge;

            let energy = gradient_energy(&world);
            assert!(
                energy < prev_energy,
                "gradient energy {prev_energy} -> {energy}"
            );
            prev_energy = energy;
            assert_eq!(
                world.field_total_raw(FieldChannel::Nutrients),
                initial_total
            );
        }
        // The peak-side edge lost mass and the low side gained mass further out.
        assert!(prev_high_edge < initial_high_edge);
        assert!(world.get_field(FieldChannel::Nutrients, 5, 0) > Fx::ZERO);
        assert!(world.get_field(FieldChannel::Nutrients, 6, 0) > Fx::ZERO);
    }

    #[test]
    fn torus_and_walled_boundaries_diffuse_differently() {
        for boundary in [Boundary::Toroidal, Boundary::Walled] {
            let mut world = make_world(5, 5, boundary);
            world.set_field(FieldChannel::Light, 0, 0, Fx::ONE);
            let config =
                ChemistryConfig::default().with_diffusion_rate(FieldChannel::Light, Fx::ONE);
            let report = update_fields(&mut world, &config).unwrap();
            assert!(report.is_conserved());
            let quarter = Fx::from_ratio(1, 4);
            assert_eq!(world.get_field(FieldChannel::Light, 1, 0), quarter);
            assert_eq!(world.get_field(FieldChannel::Light, 0, 1), quarter);
            assert_eq!(world.get_field(FieldChannel::Light, 2, 0), Fx::ZERO);
            if boundary == Boundary::Toroidal {
                assert_eq!(world.get_field(FieldChannel::Light, 0, 0), Fx::ZERO);
                assert_eq!(world.get_field(FieldChannel::Light, 4, 0), quarter);
                assert_eq!(world.get_field(FieldChannel::Light, 0, 4), quarter);
            } else {
                assert_eq!(world.get_field(FieldChannel::Light, 0, 0), Fx::HALF);
                assert_eq!(world.get_field(FieldChannel::Light, 4, 0), Fx::ZERO);
                assert_eq!(world.get_field(FieldChannel::Light, 0, 4), Fx::ZERO);
            }
            assert_eq!(world.field_total_raw(FieldChannel::Light), S);
        }
    }

    fn build_repeatable_world(boundary: Boundary) -> (World, ChemistryConfig) {
        let mut world = make_world(11, 9, boundary);
        let mut rng = Pcg32::from_parts(0xC0FFEE, 0, 0, 0);
        for channel in FieldChannel::ALL {
            for y in 0..9 {
                for x in 0..11 {
                    let raw = rng.next_bounded_u32(10 * 65536) as i32;
                    world.set_field(channel, x, y, Fx::from_raw(raw));
                }
            }
        }
        for y in 0..9 {
            for x in 0..11 {
                let fx = Fx::from_raw(rng.next_bounded_u32(8192) as i32 - 4096);
                let fy = Fx::from_raw(rng.next_bounded_u32(8192) as i32 - 4096);
                world.set_flow(x, y, Vec2::new(fx, fy));
            }
        }
        let config = ChemistryConfig::uniform(Fx::from_ratio(1, 8), Fx::from_ratio(1, 20))
            .with_diffusion_rate(FieldChannel::Light, Fx::from_ratio(1, 2))
            .with_decay_rate(FieldChannel::Signal, Fx::from_ratio(1, 4))
            .with_advection_strength(Fx::from_ratio(1, 4));
        (world, config)
    }

    #[test]
    fn repeated_runs_are_identical() {
        for boundary in [Boundary::Toroidal, Boundary::Walled] {
            let (mut a, config) = build_repeatable_world(boundary);
            let (mut b, _) = build_repeatable_world(boundary);
            for _ in 0..8 {
                let report_a = update_fields(&mut a, &config).unwrap();
                let report_b = update_fields(&mut b, &config).unwrap();
                assert_eq!(report_a, report_b);
                assert!(report_a.is_conserved());
                assert_eq!(a.fields(), b.fields());
                assert_eq!(a.flow(), b.flow());
                assert_eq!(a.field_totals_raw(), b.field_totals_raw());
            }
            assert_eq!(a, b);

            let mut chem_a = Chemistry::new(config).unwrap();
            let mut chem_b = Chemistry::default();
            chem_b.set_config(config).unwrap();
            let (mut c, _) = build_repeatable_world(boundary);
            let (mut d, _) = build_repeatable_world(boundary);
            let report_c = chem_a.step(&mut c).unwrap();
            let report_d = chem_b.step(&mut d).unwrap();
            assert_eq!(report_c, report_d);
            assert_eq!(chem_a.cumulative_sinks_raw(), chem_b.cumulative_sinks_raw());
            assert_eq!(c, d);
        }
    }

    #[test]
    fn decay_removes_expected_amount_into_sink() {
        let mut world = make_world(4, 3, Boundary::Toroidal);
        world.fill_field(FieldChannel::Nutrients, Fx::ONE);
        let config = ChemistryConfig::default()
            .with_decay_rate(FieldChannel::Nutrients, Fx::from_ratio(1, 4));
        let report = update_fields(&mut world, &config).unwrap();
        assert!(report.is_conserved());
        assert!(report.decay_applied);
        assert!(!report.diffusion_applied);
        assert!(!report.advection_applied);
        let audit = report.audit(FieldChannel::Nutrients);
        assert_eq!(audit.before_raw, 12 * S);
        assert_eq!(audit.sink_raw, 12 * S / 4);
        assert_eq!(audit.after_raw, 12 * 3 * S / 4);
        assert_eq!(audit.imbalance_raw, 0);
        for y in 0..3 {
            for x in 0..4 {
                assert_eq!(
                    world.get_field(FieldChannel::Nutrients, x, y),
                    Fx::from_raw((3 * S / 4) as i32)
                );
            }
        }
        // Undecayed channels are untouched (zero stays zero).
        for channel in FieldChannel::ALL {
            if channel != FieldChannel::Nutrients {
                assert_eq!(world.field_total_raw(channel), 0);
            }
        }

        // Negative and tiny values are not decayed into mass creation.
        let mut world = make_world(2, 1, Boundary::Walled);
        world.set_field(FieldChannel::Nutrients, 0, 0, Fx::NEG_ONE);
        world.set_field(FieldChannel::Nutrients, 1, 0, Fx::from_raw(1));
        let report = update_fields(
            &mut world,
            &ChemistryConfig::default()
                .with_decay_rate(FieldChannel::Nutrients, Fx::from_ratio(1, 2)),
        )
        .unwrap();
        assert!(report.is_conserved());
        assert_eq!(report.audit(FieldChannel::Nutrients).sink_raw, 0);
        assert_eq!(world.get_field(FieldChannel::Nutrients, 0, 0), Fx::NEG_ONE);
        assert_eq!(
            world.get_field(FieldChannel::Nutrients, 1, 0),
            Fx::from_raw(1)
        );
    }

    #[test]
    fn advection_moves_mass_upwind_and_conserves() {
        let config = ChemistryConfig::default().with_advection_strength(Fx::from_ratio(1, 4));

        // Rightward flow from cell (1,1).
        let mut world =
            World::new(WorldConfig::new(5, 5, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
        world.set_field(FieldChannel::Nutrients, 1, 1, Fx::ONE);
        world.set_flow(1, 1, Vec2::from_ints(1, 0));
        let report = update_fields(&mut world, &config).unwrap();
        assert!(report.is_conserved());
        assert!(report.advection_applied);
        assert_eq!(
            world.get_field(FieldChannel::Nutrients, 1, 1),
            Fx::from_raw((3 * S / 4) as i32)
        );
        assert_eq!(
            world.get_field(FieldChannel::Nutrients, 2, 1),
            Fx::from_raw((S / 4) as i32)
        );
        assert_eq!(world.get_field(FieldChannel::Nutrients, 0, 1), Fx::ZERO);

        // Leftward flow is driven by negative velocity.
        let mut world =
            World::new(WorldConfig::new(5, 5, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
        world.set_field(FieldChannel::Nutrients, 2, 1, Fx::ONE);
        world.set_flow(1, 1, Vec2::from_ints(-1, 0));
        let report = update_fields(&mut world, &config).unwrap();
        assert!(report.is_conserved());
        assert_eq!(
            world.get_field(FieldChannel::Nutrients, 2, 1),
            Fx::from_raw((3 * S / 4) as i32)
        );
        assert_eq!(
            world.get_field(FieldChannel::Nutrients, 1, 1),
            Fx::from_raw((S / 4) as i32)
        );

        // Downward flow (positive Y direction in grid rows).
        let mut world =
            World::new(WorldConfig::new(5, 5, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
        world.set_field(FieldChannel::Nutrients, 1, 1, Fx::ONE);
        world.set_flow(1, 1, Vec2::from_ints(0, 1));
        let report = update_fields(&mut world, &config).unwrap();
        assert!(report.is_conserved());
        assert_eq!(
            world.get_field(FieldChannel::Nutrients, 1, 1),
            Fx::from_raw((3 * S / 4) as i32)
        );
        assert_eq!(
            world.get_field(FieldChannel::Nutrients, 1, 2),
            Fx::from_raw((S / 4) as i32)
        );
    }

    #[test]
    fn advection_wraps_on_torus_and_stops_at_walls() {
        for boundary in [Boundary::Toroidal, Boundary::Walled] {
            let mut world = make_world(5, 3, boundary);
            world.set_field(FieldChannel::Nutrients, 4, 1, Fx::ONE);
            world.set_flow(4, 1, Vec2::from_ints(1, 0));
            let config = ChemistryConfig::default().with_advection_strength(Fx::from_ratio(1, 4));
            let report = update_fields(&mut world, &config).unwrap();
            assert!(report.is_conserved());
            if boundary == Boundary::Toroidal {
                assert_eq!(
                    world.get_field(FieldChannel::Nutrients, 4, 1),
                    Fx::from_raw((3 * S / 4) as i32)
                );
                assert_eq!(
                    world.get_field(FieldChannel::Nutrients, 0, 1),
                    Fx::from_raw((S / 4) as i32)
                );
            } else {
                assert_eq!(world.get_field(FieldChannel::Nutrients, 4, 1), Fx::ONE);
                assert_eq!(world.get_field(FieldChannel::Nutrients, 0, 1), Fx::ZERO);
            }
            assert_eq!(world.field_total_raw(FieldChannel::Nutrients), S);
        }

        // Uniform field with uniform flow on a torus stays uniform.
        let mut world = make_world(6, 4, Boundary::Toroidal);
        world.fill_field(FieldChannel::Nutrients, Fx::from_int(2));
        world.fill_flow(Vec2::from_ints(1, 0));
        let config = ChemistryConfig::default().with_advection_strength(Fx::from_ratio(1, 4));
        let report = update_fields(&mut world, &config).unwrap();
        assert!(report.is_conserved());
        for y in 0..4 {
            for x in 0..6 {
                assert_eq!(
                    world.get_field(FieldChannel::Nutrients, x, y),
                    Fx::from_int(2)
                );
            }
        }
    }

    #[test]
    fn invalid_config_does_not_mutate_world() {
        let mut world = make_world(4, 4, Boundary::Toroidal);
        world.set_field(FieldChannel::Light, 0, 0, Fx::ONE);
        let before = world.fields().clone();
        let bad = ChemistryConfig::default().with_global_diffusion_rate(Fx::from_int(2));
        assert!(update_fields(&mut world, &bad).is_err());
        assert_eq!(world.fields(), &before);
        assert!(Chemistry::new(bad).is_err());
    }

    fn balanced_report() -> StepReport {
        let audits = std::array::from_fn(|index| {
            let channel = FieldChannel::ALL[index];
            ChannelAudit {
                channel,
                before_raw: 100,
                after_raw: 90,
                sink_raw: 10,
                imbalance_raw: 0,
            }
        });
        StepReport {
            audits,
            signal_audits: [SignalChannelAudit::default(); MAX_EXTRA_SIGNAL_CHANNELS],
            signal_audit_count: 0,
            diffusion_applied: true,
            advection_applied: true,
            decay_applied: true,
        }
    }

    #[test]
    fn matter_audit_view_filters_non_matter_channels() {
        let report = balanced_report();
        assert!(report.is_conserved());
        assert!(report.matter_is_conserved());
        assert_eq!(report.max_abs_imbalance_raw(), 0);
        assert_eq!(report.max_abs_matter_imbalance_raw(), 0);

        let matter = report.matter_audits();
        assert_eq!(matter.len(), FieldChannel::MATTER_CHANNELS.len());
        assert_eq!(
            matter.map(|audit| audit.channel),
            FieldChannel::MATTER_CHANNELS
        );
        assert!(matter.iter().all(|audit| audit.channel.is_matter()));
        for (index, audit) in report.audits.iter().enumerate() {
            assert_eq!(audit.channel, FieldChannel::ALL[index]);
        }

        // Non-matter imbalances do not fail the v1 matter audit.
        for channel in FieldChannel::NON_MATTER_CHANNELS {
            let mut report = balanced_report();
            report.audits[channel.index()].imbalance_raw = 7;
            assert!(!report.is_conserved());
            assert!(report.matter_is_conserved());
            assert_eq!(report.max_abs_imbalance_raw(), 7);
            assert_eq!(report.max_abs_matter_imbalance_raw(), 0);
            assert!(report.matter_audits().iter().all(ChannelAudit::is_balanced));
        }

        // Any matter imbalance is surfaced by the matter view.
        for channel in FieldChannel::MATTER_CHANNELS {
            let mut report = balanced_report();
            report.audits[channel.index()].imbalance_raw = -5;
            assert!(!report.is_conserved());
            assert!(!report.matter_is_conserved());
            assert_eq!(report.max_abs_matter_imbalance_raw(), 5);
            assert!(
                report
                    .matter_audits()
                    .iter()
                    .any(|audit| audit.channel == channel)
            );
        }
    }

    #[test]
    fn matter_channels_conserve_under_diffusion_decay_and_advection() {
        for boundary in [Boundary::Toroidal, Boundary::Walled] {
            let mut world = make_world(7, 5, boundary);
            for (i, channel) in FieldChannel::ALL.into_iter().enumerate() {
                for y in 0..5u32 {
                    for x in 0..7u32 {
                        let value = if channel == FieldChannel::Light {
                            Fx::from_int(10 + x as i32)
                        } else {
                            Fx::from_int(1 + ((x + y + i as u32) % 5) as i32)
                        };
                        world.set_field(channel, x, y, value);
                    }
                }
            }
            world.fill_flow(Vec2::new(Fx::from_ratio(1, 16), Fx::from_ratio(-1, 16)));
            let config = ChemistryConfig::default()
                .with_global_diffusion_rate(Fx::from_ratio(1, 4))
                .with_decay_rate(FieldChannel::Light, Fx::from_ratio(1, 2))
                .with_decay_rate(FieldChannel::Signal, Fx::from_ratio(1, 2))
                .with_decay_rate(FieldChannel::Toxins, Fx::from_ratio(1, 8))
                .with_advection_strength(Fx::from_ratio(1, 4));
            assert_eq!(
                config.validate_with_flow(world.max_abs_flow_component()),
                Ok(())
            );
            let initial_matter = world.field_total_matter_raw();
            let mut matter_sink = 0i64;
            for _ in 0..4 {
                let report = update_fields_checked(&mut world, &config).unwrap();
                assert!(report.is_conserved(), "report: {report:?}");
                assert!(report.matter_is_conserved(), "report: {report:?}");
                assert_eq!(report.max_abs_matter_imbalance_raw(), 0);
                let matter = report.matter_audits();
                assert_eq!(matter.len(), 4);
                assert!(matter.iter().all(|audit| audit.channel.is_matter()));
                for non_matter in FieldChannel::NON_MATTER_CHANNELS {
                    assert!(!matter.iter().any(|audit| audit.channel == non_matter));
                }
                let light = report.audit(FieldChannel::Light);
                assert!(light.sink_raw > 0);
                assert_eq!(light.before_raw - light.after_raw, light.sink_raw);
                let signal = report.audit(FieldChannel::Signal);
                assert!(signal.sink_raw > 0);
                let toxins = report.audit(FieldChannel::Toxins);
                assert!(toxins.sink_raw > 0);
                for channel in FieldChannel::ALL {
                    for y in 0..5 {
                        for x in 0..7 {
                            assert!(world.get_field(channel, x, y) >= Fx::ZERO);
                        }
                    }
                }
                for channel in FieldChannel::MATTER_CHANNELS {
                    matter_sink += report.audit(channel).sink_raw;
                }
            }
            // Only Toxins decays among matter channels, so its sink equals the field loss.
            assert!(matter_sink > 0);
            assert_eq!(initial_matter - world.field_total_matter_raw(), matter_sink);
        }
    }

    #[test]
    fn validate_for_world_uses_flow_field_max() {
        let mut world = make_world(4, 3, Boundary::Toroidal);
        let config = ChemistryConfig::default()
            .with_diffusion_rate(FieldChannel::Nutrients, Fx::from_ratio(1, 4))
            .with_advection_strength(Fx::from_ratio(3, 4));
        let chemistry = Chemistry::new(config).unwrap();
        assert_eq!(chemistry.validate_for_world(&world), Ok(()));
        // Exact boundary: 0.25 + 4 * 0.75 * 0.25 = 1.0.
        world.set_flow(2, 1, Vec2::new(Fx::from_ratio(1, 4), Fx::from_ratio(-1, 8)));
        assert_eq!(world.max_abs_flow_component(), Fx::from_ratio(1, 4));
        assert_eq!(chemistry.validate_for_world(&world), Ok(()));
        // One raw unit beyond the boundary violates CFL for Nutrients.
        let over = Fx::from_raw(Fx::from_ratio(1, 4).raw() + 1);
        world.set_flow(0, 0, Vec2::new(Fx::ZERO, -over));
        assert_eq!(world.max_abs_flow_component(), over);
        assert_eq!(
            chemistry.validate_for_world(&world),
            Err(ChemistryError::CflViolation {
                channel: FieldChannel::Nutrients,
                diffusion_rate: Fx::from_ratio(1, 4),
                advection_strength: Fx::from_ratio(3, 4),
                max_abs_flow_component: over,
            })
        );
    }

    #[test]
    fn checked_step_rejects_cfl_violation_without_mutating_world_or_sinks() {
        let mut world = make_world(4, 4, Boundary::Walled);
        world.set_field(FieldChannel::Nutrients, 1, 1, Fx::ONE);
        world.set_flow(1, 1, Vec2::new(Fx::from_ratio(1, 4), Fx::ZERO));
        let config = ChemistryConfig::default()
            .with_diffusion_rate(FieldChannel::Nutrients, Fx::from_ratio(9, 10))
            .with_advection_strength(Fx::from_ratio(1, 4));
        let mut chemistry = Chemistry::new(config).unwrap();
        let before_world = world.clone();
        let before_sinks = *chemistry.cumulative_sinks_raw();

        assert!(matches!(
            chemistry.validate_for_world(&world),
            Err(ChemistryError::CflViolation {
                channel: FieldChannel::Nutrients,
                ..
            })
        ));
        assert!(matches!(
            chemistry.step_checked(&mut world),
            Err(ChemistryError::CflViolation { .. })
        ));
        assert_eq!(world, before_world);
        assert_eq!(*chemistry.cumulative_sinks_raw(), before_sinks);
        assert!(matches!(
            update_fields_checked(&mut world, &config),
            Err(ChemistryError::CflViolation { .. })
        ));
        assert_eq!(world, before_world);

        // Removing the flow satisfies the bound: the checked step succeeds.
        let before_fields = world.fields().clone();
        world.set_flow(1, 1, Vec2::ZERO);
        let report = chemistry.step_checked(&mut world).unwrap();
        assert!(report.matter_is_conserved());
        assert_ne!(world.fields(), &before_fields);
    }

    #[test]
    fn checked_step_at_exact_bound_never_goes_negative() {
        let mut world =
            World::new(WorldConfig::new(3, 3, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
        world.set_field(FieldChannel::Nutrients, 1, 1, Fx::ONE);
        let quarter = Fx::from_ratio(1, 4);
        let neg_quarter = Fx::from_ratio(-1, 4).raw();
        // Four outflow edges from the center cell (1, 1).
        world.set_flow(1, 1, Vec2::new(quarter, quarter));
        world.set_flow(0, 1, Vec2::new(Fx::from_raw(neg_quarter), Fx::ZERO));
        world.set_flow(1, 0, Vec2::new(Fx::ZERO, Fx::from_raw(neg_quarter)));
        assert_eq!(world.max_abs_flow_component(), quarter);
        let config = ChemistryConfig::default()
            .with_diffusion_rate(FieldChannel::Nutrients, quarter)
            .with_advection_strength(Fx::from_ratio(3, 4));
        // 0.25 + 4 * 0.75 * 0.25 = 1.0 exactly.
        assert_eq!(config.validate_with_flow(quarter), Ok(()));
        let report = update_fields_checked(&mut world, &config).unwrap();
        assert!(report.is_conserved());
        assert!(report.matter_is_conserved());
        assert_eq!(world.get_field(FieldChannel::Nutrients, 1, 1), Fx::ZERO);
        for (x, y) in [(0, 1), (2, 1), (1, 0), (1, 2)] {
            assert_eq!(
                world.get_field(FieldChannel::Nutrients, x, y),
                Fx::from_ratio(1, 4),
                "cell ({x}, {y})"
            );
        }
        for channel in FieldChannel::ALL {
            for y in 0..3 {
                for x in 0..3 {
                    assert!(world.get_field(channel, x, y) >= Fx::ZERO);
                }
            }
        }
        let audit = report.audit(FieldChannel::Nutrients);
        assert_eq!(audit.before_raw, Fx::ONE_RAW as i64);
        assert_eq!(audit.after_raw, Fx::ONE_RAW as i64);
        assert_eq!(audit.sink_raw, 0);
        assert_eq!(audit.imbalance_raw, 0);
    }

    #[test]
    fn chunk_boundary_crosses_are_processed() {
        let mut world = World::new(
            WorldConfig::new(10, 1, Fx::ONE)
                .with_chunk_size(4)
                .with_boundary(Boundary::Walled),
        )
        .unwrap();
        // Cell (3,0) is the last cell of chunk 0; its right neighbour is in chunk 1.
        world.set_field(FieldChannel::Light, 3, 0, Fx::ONE);
        let config = ChemistryConfig::default().with_diffusion_rate(FieldChannel::Light, Fx::ONE);
        let report = update_fields(&mut world, &config).unwrap();
        assert!(report.is_conserved());
        assert_eq!(world.get_field(FieldChannel::Light, 3, 0), Fx::HALF);
        assert_eq!(
            world.get_field(FieldChannel::Light, 2, 0),
            Fx::from_raw((S / 4) as i32)
        );
        assert_eq!(
            world.get_field(FieldChannel::Light, 4, 0),
            Fx::from_raw((S / 4) as i32)
        );
        assert_eq!(world.get_field(FieldChannel::Light, 5, 0), Fx::ZERO);
        assert_eq!(world.field_total_raw(FieldChannel::Light), S);
    }

    #[test]
    fn chemistry_tracks_cumulative_sinks_and_reset() {
        let mut chemistry =
            Chemistry::new(ChemistryConfig::default().with_global_decay_rate(Fx::from_ratio(1, 4)))
                .unwrap();
        let mut world =
            World::new(WorldConfig::new(4, 1, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
        world.fill_field(FieldChannel::Nutrients, Fx::ONE);
        let r1 = chemistry.step(&mut world).unwrap();
        assert!(r1.is_conserved());
        let first_sink = 4 * S / 4;
        assert_eq!(r1.audit(FieldChannel::Nutrients).sink_raw, first_sink);
        assert_eq!(
            chemistry.cumulative_sink_raw(FieldChannel::Nutrients),
            first_sink
        );
        let r2 = chemistry.step(&mut world).unwrap();
        assert!(r2.is_conserved());
        let second_sink = 4 * (3 * S / 4) / 4;
        assert_eq!(r2.audit(FieldChannel::Nutrients).sink_raw, second_sink);
        assert_eq!(
            chemistry.cumulative_sink_raw(FieldChannel::Nutrients),
            first_sink + second_sink
        );
        assert_eq!(chemistry.cumulative_sink_raw(FieldChannel::Signal), 0);
        chemistry.reset_sinks();
        assert_eq!(chemistry.cumulative_sink_raw(FieldChannel::Nutrients), 0);
    }

    #[test]
    fn inert_default_chemistry_leaves_fields_unchanged() {
        let mut world = make_world(4, 4, Boundary::Toroidal);
        let mut rng = Pcg32::from_parts(7, 0, 0, 0);
        for x in 0..4 {
            for y in 0..4 {
                world.set_field(
                    FieldChannel::Light,
                    x,
                    y,
                    Fx::from_raw(rng.next_bounded_u32(100) as i32),
                );
            }
        }
        let before: Vec<Vec<Fx>> = FieldChannel::ALL
            .into_iter()
            .map(|channel| world.fields().current(channel).to_vec())
            .collect();
        let report = update_fields(&mut world, &ChemistryConfig::default()).unwrap();
        assert!(report.is_conserved());
        assert!(!report.diffusion_applied);
        assert!(!report.advection_applied);
        assert!(!report.decay_applied);
        for (index, channel) in FieldChannel::ALL.into_iter().enumerate() {
            assert_eq!(world.fields().current(channel), before[index].as_slice());
        }
    }

    #[test]
    fn extra_signal_channels_diffuse_and_decay_independently_with_exact_audit() {
        let signaling = SignalingConfig::new(2)
            .with_channel_rate(1, SignalChannelRate::new(Fx::HALF, Fx::from_ratio(1, 2)));
        let world_config = WorldConfig::new(5, 1, Fx::ONE).with_boundary(Boundary::Walled);
        let mut world = World::with_signaling(world_config, signaling).unwrap();
        // Species 0 (legacy Signal) stays fixed: its legacy chemistry rate is zero.
        let species0_before = Fx::from_int(3);
        world.set_signal_field(0, 0, 0, species0_before);
        world.set_signal_field(0, 4, 0, species0_before);
        // Species 1 starts concentrated in one cell and diffuses/decays.
        world.set_signal_field(1, 2, 0, Fx::ONE);
        let before1 = world.signal_total_raw(1);
        let config = ChemistryConfig::default();
        let report = update_fields(&mut world, &config).unwrap();
        assert!(report.is_conserved());
        assert!(report.diffusion_applied);
        assert!(report.decay_applied);
        assert_eq!(report.signal_audit_count, 1);
        let audit = report.signal_audit(1).expect("species 1 audit");
        assert_eq!(audit.signal_channel, 1);
        assert_eq!(audit.before_raw, before1);
        assert!(audit.sink_raw > 0);
        assert_eq!(audit.before_raw - audit.after_raw, audit.sink_raw);
        assert_eq!(audit.imbalance_raw, 0);
        assert_eq!(world.signal_total_raw(1), audit.after_raw);
        // Species 0 is untouched by species 1 chemistry.
        assert_eq!(world.get_signal_field(0, 0, 0), species0_before);
        assert_eq!(world.get_signal_field(0, 4, 0), species0_before);
        assert_eq!(
            world.signal_total_raw(0),
            2 * i64::from(species0_before.raw())
        );
        // Diffusion spread species 1 to its direct neighbours before decay.
        assert!(world.get_signal_field(1, 1, 0) > Fx::ZERO);
        assert!(world.get_signal_field(1, 3, 0) > Fx::ZERO);
        assert_eq!(world.get_signal_field(1, 0, 0), Fx::ZERO);

        // Chemistry driver accumulates the extra species sink exactly.
        let mut chemistry = Chemistry::new(config).unwrap();
        let mut world2 = World::with_signaling(world_config, signaling).unwrap();
        world2.set_signal_field(1, 0, 0, Fx::from_int(2));
        chemistry.step(&mut world2).unwrap();
        let first_sink = chemistry.cumulative_signal_sink_raw(1);
        assert!(first_sink > 0);
        let second = chemistry.step(&mut world2).unwrap();
        let second_sink = second
            .signal_audit(1)
            .expect("second species audit")
            .sink_raw;
        assert_eq!(
            chemistry.cumulative_signal_sink_raw(1),
            first_sink + second_sink
        );
    }

    #[test]
    fn signaling_cfl_violation_is_rejected_without_mutating_world() {
        let signaling = SignalingConfig::new(2)
            .with_channel_rate(1, SignalChannelRate::new(Fx::from_ratio(9, 10), Fx::ZERO));
        let world_config = WorldConfig::new(3, 3, Fx::ONE).with_boundary(Boundary::Walled);
        let mut world = World::with_signaling(world_config, signaling).unwrap();
        world.fill_flow(Vec2::new(Fx::from_ratio(1, 4), Fx::ZERO));
        world.set_signal_field(1, 1, 1, Fx::ONE);
        let config = ChemistryConfig::default().with_advection_strength(Fx::from_ratio(1, 4));
        // Species 0 legacy diffusion 0 passes (4*0.25*0.25 = 0.25); species 1
        // 0.9 + 0.25 = 1.15 violates the bound.
        let mut chemistry = Chemistry::new(config).unwrap();
        assert_eq!(
            chemistry.validate_for_world(&world),
            Err(ChemistryError::Signaling(SignalingError::CflViolation {
                channel: 1,
                diffusion_rate: Fx::from_ratio(9, 10),
                advection_strength: Fx::from_ratio(1, 4),
                max_abs_flow_component: Fx::from_ratio(1, 4),
            }))
        );
        let before = world.fields().clone();
        assert_eq!(
            update_fields_checked(&mut world, &config),
            Err(ChemistryError::Signaling(SignalingError::CflViolation {
                channel: 1,
                diffusion_rate: Fx::from_ratio(9, 10),
                advection_strength: Fx::from_ratio(1, 4),
                max_abs_flow_component: Fx::from_ratio(1, 4),
            }))
        );
        assert_eq!(world.fields(), &before);
        assert_eq!(
            chemistry.step_checked(&mut world),
            Err(ChemistryError::Signaling(SignalingError::CflViolation {
                channel: 1,
                diffusion_rate: Fx::from_ratio(9, 10),
                advection_strength: Fx::from_ratio(1, 4),
                max_abs_flow_component: Fx::from_ratio(1, 4),
            }))
        );
        assert_eq!(world.fields(), &before);
    }

    #[test]
    fn legacy_default_signaling_has_no_extra_signal_audits() {
        let mut world = make_world(3, 3, Boundary::Walled);
        world.set_field(FieldChannel::Signal, 1, 1, Fx::ONE);
        let config =
            ChemistryConfig::default().with_decay_rate(FieldChannel::Signal, Fx::from_ratio(1, 4));
        let report = update_fields(&mut world, &config).unwrap();
        assert!(report.is_conserved());
        assert_eq!(report.signal_audit_count, 0);
        assert!(report.signal_audits().is_empty());
        assert_eq!(report.audit(FieldChannel::Signal).sink_raw, 65_536 / 4);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn proptest_diffusion_conserves_and_stays_nonnegative(
            width in 1u32..=8,
            height in 1u32..=8,
            toroidal in any::<bool>(),
            alpha_raw in 0i32..=65536,
            decay_raw in 0i32..=65536,
            values in prop::collection::vec(0i32..=20 * 65536, 0..=64),
        ) {
            let boundary = if toroidal { Boundary::Toroidal } else { Boundary::Walled };
            let mut world = World::new(
                WorldConfig::new(width, height, Fx::ONE)
                    .with_chunk_size(3)
                    .with_boundary(boundary),
            ).unwrap();
            for (i, value) in values.iter().enumerate() {
                let x = i as u32 % width;
                let y = i as u32 / width;
                if y >= height {
                    break;
                }
                world.set_field(FieldChannel::Nutrients, x, y, Fx::from_raw(*value));
            }
            let config = ChemistryConfig::uniform(
                Fx::from_raw(alpha_raw),
                Fx::from_raw(decay_raw),
            );
            let mut previous = world.field_totals_raw();
            for _ in 0..3 {
                let report = update_fields(&mut world, &config).unwrap();
                prop_assert!(report.is_conserved(), "report: {:?}", report);
                let after = world.field_totals_raw();
                for channel in FieldChannel::ALL {
                    let idx = channel.index();
                    let audit = report.audit(channel);
                    prop_assert_eq!(audit.before_raw, previous[idx]);
                    prop_assert_eq!(audit.after_raw, after[idx]);
                    prop_assert_eq!(audit.before_raw - audit.after_raw, audit.sink_raw);
                    prop_assert_eq!(audit.imbalance_raw, 0);
                    previous[idx] = after[idx];
                }
                for channel in FieldChannel::ALL {
                    for y in 0..height {
                        for x in 0..width {
                            prop_assert!(world.get_field(channel, x, y) >= Fx::ZERO);
                        }
                    }
                }
            }
        }

        #[test]
        fn proptest_combined_chemistry_conserves_mass(
            width in 1u32..=6,
            height in 1u32..=6,
            toroidal in any::<bool>(),
            diff_raw in 0i32..=32768,
            decay_raw in 0i32..=65536,
            strength_raw in 0i32..=8192,
            values in prop::collection::vec(0i32..=3 * 65536, 0..=36),
            flows in prop::collection::vec((-65536i32..=65536, -65536i32..=65536), 0..=36),
        ) {
            let boundary = if toroidal { Boundary::Toroidal } else { Boundary::Walled };
            let mut world = World::new(
                WorldConfig::new(width, height, Fx::ONE)
                    .with_chunk_size(2)
                    .with_boundary(boundary),
            ).unwrap();
            for (i, value) in values.iter().enumerate() {
                let x = i as u32 % width;
                let y = i as u32 / width;
                if y >= height {
                    break;
                }
                world.set_field(FieldChannel::Nutrients, x, y, Fx::from_raw(*value));
            }
            for (i, &(fx, fy)) in flows.iter().enumerate() {
                let x = i as u32 % width;
                let y = i as u32 / width;
                if y >= height {
                    break;
                }
                world.set_flow(x, y, Vec2::new(Fx::from_raw(fx), Fx::from_raw(fy)));
            }
            let config = ChemistryConfig::uniform(
                Fx::from_raw(diff_raw),
                Fx::from_raw(decay_raw),
            ).with_advection_strength(Fx::from_raw(strength_raw));
            let initial_total = world.field_total_raw(FieldChannel::Nutrients);
            let mut sink_sum = 0i64;
            for _ in 0..3 {
                let report = update_fields(&mut world, &config).unwrap();
                prop_assert!(report.is_conserved(), "report: {:?}", report);
                let audit = report.audit(FieldChannel::Nutrients);
                prop_assert_eq!(audit.before_raw - audit.after_raw, audit.sink_raw);
                prop_assert_eq!(audit.imbalance_raw, 0);
                sink_sum += audit.sink_raw;
                for y in 0..height {
                    for x in 0..width {
                        prop_assert!(world.get_field(FieldChannel::Nutrients, x, y) >= Fx::ZERO);
                    }
                }
            }
            prop_assert_eq!(
                world.field_total_raw(FieldChannel::Nutrients),
                initial_total - sink_sum
            );
        }

        #[test]
        fn proptest_advection_conserves_mass_for_any_strength(
            width in 1u32..=6,
            height in 1u32..=6,
            toroidal in any::<bool>(),
            strength_raw in 0i32..=65536,
            values in prop::collection::vec(0i32..=3 * 65536, 0..=36),
            flows in prop::collection::vec((-65536i32..=65536, -65536i32..=65536), 0..=36),
        ) {
            let boundary = if toroidal { Boundary::Toroidal } else { Boundary::Walled };
            let mut world = World::new(
                WorldConfig::new(width, height, Fx::ONE)
                    .with_chunk_size(2)
                    .with_boundary(boundary),
            ).unwrap();
            for (i, value) in values.iter().enumerate() {
                let x = i as u32 % width;
                let y = i as u32 / width;
                if y >= height {
                    break;
                }
                world.set_field(FieldChannel::Signal, x, y, Fx::from_raw(*value));
            }
            for (i, &(fx, fy)) in flows.iter().enumerate() {
                let x = i as u32 % width;
                let y = i as u32 / width;
                if y >= height {
                    break;
                }
                world.set_flow(x, y, Vec2::new(Fx::from_raw(fx), Fx::from_raw(fy)));
            }
            let config = ChemistryConfig::default()
                .with_advection_strength(Fx::from_raw(strength_raw));
            let initial = world.field_total_raw(FieldChannel::Signal);
            let report = update_fields(&mut world, &config).unwrap();
            prop_assert!(report.is_conserved(), "report: {:?}", report);
            prop_assert_eq!(report.audit(FieldChannel::Signal).sink_raw, 0);
            prop_assert_eq!(world.field_total_raw(FieldChannel::Signal), initial);
        }

        #[test]
        fn proptest_uniform_field_stationary_under_diffusion(
            width in 1u32..=8,
            height in 1u32..=8,
            toroidal in any::<bool>(),
            alpha_raw in 0i32..=65536,
            value_raw in 0i32..=100 * 65536,
        ) {
            let boundary = if toroidal { Boundary::Toroidal } else { Boundary::Walled };
            let mut world = World::new(
                WorldConfig::new(width, height, Fx::ONE)
                    .with_chunk_size(3)
                    .with_boundary(boundary),
            ).unwrap();
            let value = Fx::from_raw(value_raw);
            world.fill_field(FieldChannel::Temperature, value);
            let config = ChemistryConfig::default()
                .with_diffusion_rate(FieldChannel::Temperature, Fx::from_raw(alpha_raw));
            let report = update_fields(&mut world, &config).unwrap();
            prop_assert!(report.is_conserved());
            for y in 0..height {
                for x in 0..width {
                    prop_assert_eq!(world.get_field(FieldChannel::Temperature, x, y), value);
                }
            }
        }

        #[test]
        fn proptest_checked_advection_at_bound_stays_nonnegative(
            width in 1u32..=6,
            height in 1u32..=6,
            toroidal in any::<bool>(),
            values in prop::collection::vec(0i32..=5 * 65536, 0..=36),
            flows in prop::collection::vec((-16384i32..=16384, -16384i32..=16384), 0..=36),
        ) {
            let boundary = if toroidal { Boundary::Toroidal } else { Boundary::Walled };
            let mut world = World::new(
                WorldConfig::new(width, height, Fx::ONE)
                    .with_chunk_size(2)
                    .with_boundary(boundary),
            ).unwrap();
            for (i, value) in values.iter().enumerate() {
                let x = i as u32 % width;
                let y = i as u32 / width;
                if y >= height {
                    break;
                }
                world.set_field(FieldChannel::Oxygen, x, y, Fx::from_raw(*value));
            }
            for (i, &(fx, fy)) in flows.iter().enumerate() {
                let x = i as u32 % width;
                let y = i as u32 / width;
                if y >= height {
                    break;
                }
                world.set_flow(x, y, Vec2::new(Fx::from_raw(fx), Fx::from_raw(fy)));
            }
            // strength 1, diffusion 0, max |flow| <= 0.25 => 4 * 1 * 0.25 = 1.
            let config = ChemistryConfig::default().with_advection_strength(Fx::ONE);
            let mut previous_total = world.field_total_raw(FieldChannel::Oxygen);
            for _ in 0..2 {
                let report = update_fields_checked(&mut world, &config).unwrap();
                prop_assert!(report.is_conserved());
                prop_assert!(report.matter_is_conserved());
                prop_assert_eq!(world.field_total_raw(FieldChannel::Oxygen), previous_total);
                for y in 0..height {
                    for x in 0..width {
                        prop_assert!(world.get_field(FieldChannel::Oxygen, x, y) >= Fx::ZERO);
                    }
                }
                previous_total = world.field_total_raw(FieldChannel::Oxygen);
            }
        }
    }
}
