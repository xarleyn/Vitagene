//! Exact finite-volume updates for vertical strips of a field grid.
//! The scheduler owns transport. This module owns only geometry and arithmetic.

use vitagene_core::{Fx, Vec2};
use vitagene_signaling::SignalChannelRate;
use vitagene_world::{Boundary, FieldChannel, World, WorldConfig};

use super::passes::{
    add_raw_sat, advection_flux, apply_flux, decay_channel, diffusion_flux, down_neighbor,
};
use crate::{ChannelAudit, Chemistry, ChemistryError, SignalChannelAudit, StepReport};

/// Rates and immutable input for one active field, in world row-major order.
pub struct Layer<'a> {
    pub rates: SignalChannelRate,
    pub current: &'a [Fx],
    slot: usize,
}

/// One signed transfer per pass, shared by both owners without re-rounding.
#[derive(Clone, Copy, Default)]
pub struct Flux {
    pub diffusion: i32,
    pub advection: i32,
}

/// A full-height strip. No global field buffers are allocated by the worker.
pub struct Strip<'a> {
    pub world_width: u32,
    pub height: u32,
    pub chunk_size: u32,
    pub boundary: Boundary,
    pub x: u32,
    pub width: u32,
    pub strength: Fx,
    pub flow: &'a [Vec2],
}

/// Flattened row-major values returned by a worker and its decay sink.
pub struct Output {
    pub values: Vec<Fx>,
    pub sink: i64,
}

/// Enumerate all base and additional signal fields which can change this step.
pub fn layers<'a>(
    chemistry: &Chemistry,
    world: &'a World,
) -> Result<Vec<Layer<'a>>, ChemistryError> {
    world.signaling().validate()?;
    let config = chemistry.config();
    let mut layers = Vec::new();
    let mut add = |slot, current, rates: SignalChannelRate| {
        if rates != SignalChannelRate::ZERO || config.advection_strength.is_positive() {
            layers.push(Layer {
                slot,
                current,
                rates,
            });
        }
    };
    for channel in FieldChannel::ALL {
        if channel != FieldChannel::Signal {
            add(
                channel.index(),
                world.fields().current(channel),
                SignalChannelRate::new(config.diffusion_rate(channel), config.decay_rate(channel)),
            );
        }
    }
    for species in 0..world.signal_channel_count() {
        let rates = world
            .signaling()
            .effective_channel_rate(species as u8, config.legacy_signal_rate())
            .unwrap_or(SignalChannelRate::ZERO);
        add(
            FieldChannel::Signal.index() + species,
            world.fields().current_signal(species as u8),
            rates,
        );
    }
    Ok(layers)
}

impl Layer<'_> {
    /// Transfer from column x-1 to x. At x=0 both the last and first
    /// strip use this same value. Walls and one-column worlds have no seam.
    pub fn seam(&self, x: u32, world: &World, strength: Fx) -> Vec<Flux> {
        let width = world.width_cells() as usize;
        let height = world.height_cells() as usize;
        if width == 1 || (x == 0 && world.config().boundary == Boundary::Walled) {
            return vec![Flux::default(); height];
        }
        let x = x as usize;
        (0..height)
            .map(|row| {
                let a = row * width + (x + width - 1) % width;
                let b = row * width + x;
                // Each transfer fits i32: diffusion is bounded by (max - min) / 4,
                // advection by the positive donor amount.
                Flux {
                    diffusion: diffusion_flux(
                        self.current[a],
                        self.current[b],
                        self.rates.diffusion_rate,
                    ) as i32,
                    advection: advection_flux(
                        self.current[a],
                        self.current[b],
                        world.flow().data()[a].x,
                        strength,
                    ) as i32,
                }
            })
            .collect()
    }
}

impl Strip<'_> {
    /// Apply both passes to the same immutable input, then decay owned cells.
    pub fn solve(
        &self,
        current: &[Fx],
        rates: SignalChannelRate,
        left: &[Flux],
        right: &[Flux],
    ) -> Result<Output, &'static str> {
        let size = (self.width as usize)
            .checked_mul(self.height as usize)
            .ok_or("strip size overflow")?;
        if self.width == 0
            || self.height == 0
            || self.chunk_size == 0
            || self
                .x
                .checked_add(self.width)
                .is_none_or(|end| end > self.world_width)
            || current.len() != size
            || left.len() != self.height as usize
            || right.len() != left.len()
            || self.strength.is_positive() && self.flow.len() != size
            || [self.strength, rates.diffusion_rate, rates.decay_rate]
                .iter()
                .any(|r| !(Fx::ZERO..=Fx::ONE).contains(r))
        {
            return Err("invalid field strip");
        }
        let mut values = current.to_vec();
        if rates.diffusion_rate.is_positive() {
            self.visit(
                &mut values,
                left,
                right,
                |f| f.diffusion,
                |a, b, _| diffusion_flux(current[a], current[b], rates.diffusion_rate),
            );
        }
        if self.strength.is_positive() {
            self.visit(
                &mut values,
                left,
                right,
                |f| f.advection,
                |a, b, horizontal| {
                    let v = if horizontal {
                        self.flow[a].x
                    } else {
                        self.flow[a].y
                    };
                    advection_flux(current[a], current[b], v, self.strength)
                },
            );
        }
        let sink = if rates.decay_rate.is_positive() {
            let local =
                WorldConfig::new(self.width, self.height, Fx::ONE).with_chunk_size(self.chunk_size);
            decay_channel(&mut values, &local, rates.decay_rate)
        } else {
            0
        };
        Ok(Output { values, sink })
    }

    /// Keep reference chunk -> row -> column -> right/down edge order,
    /// including the incoming seam even if it belongs to a different chunk.
    /// This preserves intermediate saturation at either fixed-point limit.
    fn visit(
        &self,
        next: &mut [Fx],
        left: &[Flux],
        right: &[Flux],
        select: impl Fn(Flux) -> i32,
        edge: impl Fn(usize, usize, bool) -> i64,
    ) {
        let width = self.width as usize;
        let chunk = self.chunk_size;
        let end = self.x + self.width;
        let incoming = |next: &mut [Fx], y: u32| {
            add_raw_sat(
                &mut next[y as usize * width],
                i64::from(select(left[y as usize])),
            );
        };
        let before_chunk = self.x > 0 && self.x.is_multiple_of(chunk);
        let after_chunk = self.x == 0 && self.world_width > chunk;
        for top in (0..self.height).step_by(chunk as usize) {
            let bottom = top.saturating_add(chunk).min(self.height);
            if before_chunk {
                for y in top..bottom {
                    incoming(next, y);
                }
            }
            let mut start = self.x;
            while start < end {
                let stop = start.saturating_add(chunk - start % chunk).min(end);
                for y in top..bottom {
                    let row = y as usize * width;
                    if start == self.x && self.x != 0 && !before_chunk {
                        incoming(next, y);
                    }
                    let down = down_neighbor(y, self.height, self.boundary);
                    for gx in start..stop {
                        let x = (gx - self.x) as usize;
                        let a = row + x;
                        if x + 1 == width {
                            add_raw_sat(&mut next[a], -i64::from(select(right[y as usize])));
                        } else {
                            apply_flux(next, a, a + 1, edge(a, a + 1, true));
                        }
                        if let Some(ny) = down {
                            let b = ny as usize * width + x;
                            apply_flux(next, a, b, edge(a, b, false));
                        }
                    }
                    if stop == end && self.x == 0 && !after_chunk {
                        incoming(next, y);
                    }
                }
                start = stop;
            }
            if after_chunk {
                for y in top..bottom {
                    incoming(next, y);
                }
            }
        }
    }
}

/// Validate coverage and per-channel conservation before changing either
/// world buffer or any cumulative sink. Inactive channels still swap buffers.
pub fn commit(
    chemistry: &mut Chemistry,
    world: &mut World,
    outputs: &[Output],
) -> Result<StepReport, ChemistryError> {
    let layers = layers(chemistry, world)?;
    if layers.len() != outputs.len() {
        return Err(ChemistryError::InvalidSinkState("missing field output"));
    }
    let before = world.field_totals_raw();
    let extra_before = world.extra_signal_totals_raw();
    let extra_count = world.signal_channel_count() - 1;
    let mut report = StepReport {
        audits: std::array::from_fn(|i| ChannelAudit {
            channel: FieldChannel::ALL[i],
            before_raw: before[i],
            after_raw: before[i],
            sink_raw: 0,
            imbalance_raw: 0,
        }),
        signal_audits: std::array::from_fn(|i| {
            if i < extra_count {
                SignalChannelAudit {
                    signal_channel: (i + 1) as u8,
                    before_raw: extra_before[i],
                    after_raw: extra_before[i],
                    ..Default::default()
                }
            } else {
                SignalChannelAudit::default()
            }
        }),
        signal_audit_count: extra_count as u8,
        diffusion_applied: layers.iter().any(|l| l.rates.diffusion_rate.is_positive()),
        advection_applied: chemistry.config().advection_strength.is_positive(),
        decay_applied: layers.iter().any(|l| l.rates.decay_rate.is_positive()),
    };
    let mut sinks = *chemistry.cumulative_sinks_raw();
    let mut extra_sinks = *chemistry.extra_signal_sinks_raw();
    let mut slots = Vec::with_capacity(layers.len());
    for (layer, output) in layers.iter().zip(outputs) {
        if output.sink < 0
            || output.values.len() != layer.current.len()
            || (layer.rates.decay_rate == Fx::ZERO && output.sink != 0)
        {
            return Err(ChemistryError::InvalidSinkState("invalid field output"));
        }
        let after = output
            .values
            .iter()
            .map(|value| i64::from(value.raw()))
            .sum::<i64>();
        let slot = layer.slot;
        slots.push(slot);
        let (before, sink) = if slot < FieldChannel::COUNT {
            let audit = &mut report.audits[slot];
            audit.sink_raw = output.sink;
            audit.after_raw = after;
            (audit.before_raw, &mut sinks[slot])
        } else {
            let i = slot - FieldChannel::COUNT;
            let audit = &mut report.signal_audits[i];
            audit.sink_raw = output.sink;
            audit.after_raw = after;
            (audit.before_raw, &mut extra_sinks[i])
        };
        if before.checked_sub(after) != Some(output.sink) {
            return Err(ChemistryError::InvalidSinkState("field mass imbalance"));
        }
        *sink = sink
            .checked_add(output.sink)
            .ok_or(ChemistryError::InvalidSinkState("cumulative sink overflow"))?;
    }
    *chemistry = Chemistry::restore_sinks(*chemistry.config(), &sinks, &extra_sinks)?;
    let fields = world.fields_mut();
    fields.copy_current_to_next();
    for (slot, output) in slots.into_iter().zip(outputs) {
        let next = if let Some(channel) = FieldChannel::from_index(slot) {
            fields.next_mut(channel)
        } else {
            fields.next_signal_mut((slot - FieldChannel::COUNT + 1) as u8)
        };
        next.copy_from_slice(&output.values);
    }
    fields.swap_buffers();
    Ok(report)
}
