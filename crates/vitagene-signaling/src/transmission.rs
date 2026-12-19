//! Bond-mediated neural-like transmission v1 (VIT-114).
//!
//! This module is pure, fixed-point configuration and state for impulse
//! transmission over existing intercellular bonds. It deliberately models a
//! per-bond junction (weight/sign, threshold, delay ring, decay, directional
//! potential/queues) rather than a central "brain" object:
//!
//! * a signed `weight_raw` is excitatory when positive and inhibitory when
//!   negative; zero weight is inert;
//! * every junction has an activation `threshold_raw`, a transmission delay in
//!   base ticks backed by a bounded deterministic FIFO ring buffer, and a
//!   per-tick leak `decay_rate_raw`;
//! * each bond direction (`cell_a -> cell_b`, `cell_b -> cell_a`) accumulates
//!   its own postsynaptic potential; a delivery crossing the threshold fires
//!   and resets the potential by subtracting the threshold (the remainder is
//!   retained);
//! * activity-dependent plasticity updates the junction weight by
//!   `+plasticity_rate` on a firing delivery and `-plasticity_rate` on a
//!   subthreshold delivery, clamped to `[min_weight, max_weight]`; the caller
//!   charges `plasticity_cost_raw` to the postsynaptic cell;
//! * maintenance (`maintenance_cost_per_side_raw` per endpoint per base tick)
//!   and emission (`transmit_cost_raw` per incident bond) are explicit energy
//!   costs charged by the scheduler and credited to heat.
//!
//! `TransmissionConfig::default()` is disabled and is deliberately the legacy
//! configuration: when disabled the scheduler performs no transmission work,
//! no counters change, and legacy state hashes/snapshot bytes stay identical.
//!
//! Receptor routing reuses the VIT-108 signaling tables: when enabled,
//! `emit_channel` and `receive_slot` must resolve through
//! [`SignalingConfig::emit_target`] / [`SignalingConfig::receive_target`] to
//! the same configured signal species. No species/channel is hardcoded here.

use vitagene_core::{BondId, Fx};

use crate::SignalingConfig;

/// Largest delay (in base ticks) accepted by v1 configuration and snapshot DTOs.
pub const MAX_TRANSMISSION_DELAY_TICKS: u32 = 1_024;
/// Largest per-direction pending impulse queue capacity.
pub const MAX_TRANSMISSION_QUEUE_CAPACITY: u32 = 64;

/// Default transmission delay in base ticks.
pub const DEFAULT_TRANSMISSION_DELAY_TICKS: u32 = 1;
/// Default upper bound for a junction delay in base ticks.
pub const DEFAULT_TRANSMISSION_MAX_DELAY_TICKS: u32 = 64;
/// Default signed weight (`+1.0`, excitatory).
pub const DEFAULT_TRANSMISSION_WEIGHT_RAW: i32 = Fx::ONE_RAW;
/// Default lower weight bound (`-2.0`, inhibitory).
pub const DEFAULT_TRANSMISSION_MIN_WEIGHT_RAW: i32 = -2 * Fx::ONE_RAW;
/// Default upper weight bound (`+2.0`).
pub const DEFAULT_TRANSMISSION_MAX_WEIGHT_RAW: i32 = 2 * Fx::ONE_RAW;
/// Default activation threshold (`1.0`).
pub const DEFAULT_TRANSMISSION_THRESHOLD_RAW: i32 = Fx::ONE_RAW;
/// Default per-tick decay/leak fraction (`1/8`).
pub const DEFAULT_TRANSMISSION_DECAY_RATE_RAW: i32 = Fx::ONE_RAW / 8;
/// Default potential clamp magnitude (`4.0`).
pub const DEFAULT_TRANSMISSION_POTENTIAL_CAP_RAW: i32 = 4 * Fx::ONE_RAW;
/// Default maximum impulse strength per emission (`4.0`).
pub const DEFAULT_TRANSMISSION_MAX_STRENGTH_RAW: i32 = 4 * Fx::ONE_RAW;
/// Default energy cost per bonded junction side per base tick.
pub const DEFAULT_TRANSMISSION_MAINTENANCE_COST_PER_SIDE_RAW: i64 = 8;
/// Default energy cost per incident junction on a successful neural `EMIT`.
pub const DEFAULT_TRANSMISSION_TRANSMIT_COST_RAW: i64 = 64;
/// Default absolute weight delta per delivered impulse (`1/16`).
pub const DEFAULT_TRANSMISSION_PLASTICITY_RATE_RAW: i32 = Fx::ONE_RAW / 16;
/// Default energy cost per applied plasticity update.
pub const DEFAULT_TRANSMISSION_PLASTICITY_COST_RAW: i64 = 32;
/// Default per-direction pending impulse queue capacity.
pub const DEFAULT_TRANSMISSION_MAX_PENDING_IMPULSES: u32 = 8;

/// Errors from neural-like transmission configuration/state validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TransmissionError {
    /// A scalar field is outside its valid bound.
    #[error("invalid transmission config field `{field}`")]
    InvalidField {
        /// Field name.
        field: &'static str,
    },
    /// Enabled transmission requires `emit_channel` and `receive_slot` to
    /// resolve through `SignalingConfig` to the same configured species.
    #[error(
        "transmission emit channel {emit_channel} (species {emit_species:?}) and receive slot {receive_slot} (species {receive_species:?}) must map to the same configured signal species"
    )]
    RouteMismatch {
        /// Configured `EMIT` channel.
        emit_channel: u8,
        /// Configured `RECEIVE` slot.
        receive_slot: u8,
        /// Resolved emit species, if mapped.
        emit_species: Option<u8>,
        /// Resolved receive species, if mapped.
        receive_species: Option<u8>,
    },
}

/// Deterministic configuration of bond-mediated neural-like transmission v1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransmissionConfig {
    /// Opt-in switch. `false` preserves legacy behavior/hashes/snapshots.
    pub enabled: bool,
    /// `EMIT` channel (`0..16`) that injects junction impulses.
    pub emit_channel: u8,
    /// `RECEIVE` slot (`0..16`) that exposes aggregated junction potential.
    pub receive_slot: u8,
    /// Initial signed junction weight (`>0` excitatory, `<0` inhibitory).
    pub default_weight: Fx,
    /// Inclusive lower weight bound (`<= max_weight`).
    pub min_weight: Fx,
    /// Inclusive upper weight bound (`>= min_weight`).
    pub max_weight: Fx,
    /// Positive postsynaptic activation/firing threshold.
    pub threshold: Fx,
    /// Default transmission delay in base ticks for new junctions.
    pub delay_ticks: u32,
    /// Largest allowed per-junction delay in base ticks.
    pub max_delay_ticks: u32,
    /// Per-base-tick leak fraction in `[0, 1]`.
    pub decay_rate: Fx,
    /// Maximum absolute accumulated potential per junction direction.
    pub potential_cap: Fx,
    /// Maximum impulse strength per neural `EMIT`.
    pub max_impulse_strength: Fx,
    /// Energy charged to each endpoint per junction per base tick.
    pub maintenance_cost_per_side_raw: i64,
    /// Energy charged to the emitter per incident junction per neural `EMIT`.
    pub transmit_cost_raw: i64,
    /// Signed weight delta per delivered impulse (`>= 0`).
    pub plasticity_rate: Fx,
    /// Energy charged to the postsynaptic cell per applied weight update.
    pub plasticity_cost_raw: i64,
    /// Bounded pending impulse ring capacity per junction direction.
    pub max_pending_impulses: u32,
}

impl Default for TransmissionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            emit_channel: 0,
            receive_slot: 0,
            default_weight: Fx::from_raw(DEFAULT_TRANSMISSION_WEIGHT_RAW),
            min_weight: Fx::from_raw(DEFAULT_TRANSMISSION_MIN_WEIGHT_RAW),
            max_weight: Fx::from_raw(DEFAULT_TRANSMISSION_MAX_WEIGHT_RAW),
            threshold: Fx::from_raw(DEFAULT_TRANSMISSION_THRESHOLD_RAW),
            delay_ticks: DEFAULT_TRANSMISSION_DELAY_TICKS,
            max_delay_ticks: DEFAULT_TRANSMISSION_MAX_DELAY_TICKS,
            decay_rate: Fx::from_raw(DEFAULT_TRANSMISSION_DECAY_RATE_RAW),
            potential_cap: Fx::from_raw(DEFAULT_TRANSMISSION_POTENTIAL_CAP_RAW),
            max_impulse_strength: Fx::from_raw(DEFAULT_TRANSMISSION_MAX_STRENGTH_RAW),
            maintenance_cost_per_side_raw: DEFAULT_TRANSMISSION_MAINTENANCE_COST_PER_SIDE_RAW,
            transmit_cost_raw: DEFAULT_TRANSMISSION_TRANSMIT_COST_RAW,
            plasticity_rate: Fx::from_raw(DEFAULT_TRANSMISSION_PLASTICITY_RATE_RAW),
            plasticity_cost_raw: DEFAULT_TRANSMISSION_PLASTICITY_COST_RAW,
            max_pending_impulses: DEFAULT_TRANSMISSION_MAX_PENDING_IMPULSES,
        }
    }
}

impl TransmissionConfig {
    /// True when every field equals the disabled legacy default.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Builder: enables/disables transmission.
    pub const fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Builder: sets the neural `EMIT` channel and `RECEIVE` slot.
    pub const fn with_channels(mut self, emit_channel: u8, receive_slot: u8) -> Self {
        self.emit_channel = emit_channel;
        self.receive_slot = receive_slot;
        self
    }

    /// Builder: sets the junction delay fields.
    pub const fn with_delay(mut self, delay_ticks: u32, max_delay_ticks: u32) -> Self {
        self.delay_ticks = delay_ticks;
        self.max_delay_ticks = max_delay_ticks;
        self
    }

    /// Builder: sets signed weight bounds and the initial default weight.
    pub const fn with_weight_range(
        mut self,
        default_weight: Fx,
        min_weight: Fx,
        max_weight: Fx,
    ) -> Self {
        self.default_weight = default_weight;
        self.min_weight = min_weight;
        self.max_weight = max_weight;
        self
    }

    /// Validates field bounds and (when enabled) the VIT-108 receptor route.
    pub fn validate(&self, signaling: &SignalingConfig) -> Result<(), TransmissionError> {
        if usize::from(self.emit_channel) >= crate::SIGNAL_ID_COUNT
            || usize::from(self.receive_slot) >= crate::SIGNAL_ID_COUNT
        {
            return Err(TransmissionError::InvalidField { field: "channels" });
        }
        if self.min_weight > self.max_weight {
            return Err(TransmissionError::InvalidField {
                field: "weight_range",
            });
        }
        if self.default_weight < self.min_weight || self.default_weight > self.max_weight {
            return Err(TransmissionError::InvalidField {
                field: "default_weight",
            });
        }
        if self.threshold <= Fx::ZERO {
            return Err(TransmissionError::InvalidField { field: "threshold" });
        }
        if self.potential_cap < self.threshold {
            return Err(TransmissionError::InvalidField {
                field: "potential_cap",
            });
        }
        if self.delay_ticks > self.max_delay_ticks
            || self.max_delay_ticks > MAX_TRANSMISSION_DELAY_TICKS
        {
            return Err(TransmissionError::InvalidField { field: "delay" });
        }
        if self.decay_rate < Fx::ZERO || self.decay_rate > Fx::ONE {
            return Err(TransmissionError::InvalidField {
                field: "decay_rate",
            });
        }
        if self.max_impulse_strength <= Fx::ZERO {
            return Err(TransmissionError::InvalidField {
                field: "max_impulse_strength",
            });
        }
        if self.maintenance_cost_per_side_raw < 0
            || self.transmit_cost_raw < 0
            || self.plasticity_cost_raw < 0
        {
            return Err(TransmissionError::InvalidField { field: "costs" });
        }
        if self.plasticity_rate < Fx::ZERO {
            return Err(TransmissionError::InvalidField {
                field: "plasticity_rate",
            });
        }
        if self.max_pending_impulses == 0
            || self.max_pending_impulses > MAX_TRANSMISSION_QUEUE_CAPACITY
        {
            return Err(TransmissionError::InvalidField {
                field: "max_pending_impulses",
            });
        }
        if self.enabled {
            let emit_species = signaling.emit_target(self.emit_channel);
            let receive_species = signaling.receive_target(self.receive_slot);
            if emit_species.is_none() || emit_species != receive_species {
                return Err(TransmissionError::RouteMismatch {
                    emit_channel: self.emit_channel,
                    receive_slot: self.receive_slot,
                    emit_species,
                    receive_species,
                });
            }
        }
        Ok(())
    }
}

/// One scheduled impulse delivery. `due_tick` is the base tick at which the
/// impulse becomes eligible for delivery (emission tick + junction delay).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Impulse {
    /// Delivery tick (inclusive).
    pub due_tick: u64,
    /// Signed Q16.16 amplitude (strength * junction weight).
    pub amplitude_raw: i32,
}

/// Bounded deterministic FIFO ring buffer of pending impulses.
///
/// Entries are appended at the tail and popped from the head in FIFO order.
/// Pushing into a full ring returns `false` (the impulse is dropped and
/// counted by the scheduler); the ring never grows beyond its configured
/// capacity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpulseQueue {
    slots: Vec<Option<Impulse>>,
    head: usize,
    len: usize,
}

impl ImpulseQueue {
    /// Creates an empty ring with `capacity` slots (`>= 1`).
    pub fn new(capacity: u32) -> Self {
        let capacity = capacity.max(1) as usize;
        Self {
            slots: vec![None; capacity],
            head: 0,
            len: 0,
        }
    }

    /// Ring capacity in slots.
    pub fn capacity(&self) -> u32 {
        self.slots.len() as u32
    }

    /// Number of queued impulses.
    pub fn len(&self) -> usize {
        self.len
    }

    /// True when no impulse is queued.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Oldest queued impulse without removing it.
    pub fn front(&self) -> Option<Impulse> {
        if self.len == 0 {
            None
        } else {
            self.slots[self.head]
        }
    }

    /// Appends an impulse at the tail; returns `false` when full.
    pub fn push(&mut self, impulse: Impulse) -> bool {
        if self.len == self.slots.len() {
            return false;
        }
        let index = (self.head + self.len) % self.slots.len();
        self.slots[index] = Some(impulse);
        self.len += 1;
        true
    }

    /// Removes and returns the oldest queued impulse.
    pub fn pop_front(&mut self) -> Option<Impulse> {
        if self.len == 0 {
            return None;
        }
        let impulse = self.slots[self.head].take();
        self.head = (self.head + 1) % self.slots.len();
        self.len -= 1;
        impulse
    }

    /// Iterates queued impulses in FIFO order.
    pub fn iter(&self) -> impl Iterator<Item = Impulse> + '_ {
        (0..self.len).filter_map(move |offset| {
            let index = (self.head + offset) % self.slots.len();
            self.slots[index]
        })
    }

    /// Restores a ring in FIFO order from `entries`; returns `None` when the
    /// entry count exceeds `capacity`.
    pub fn from_fifo(capacity: u32, entries: &[Impulse]) -> Option<Self> {
        if capacity == 0 || entries.len() > capacity as usize {
            return None;
        }
        let mut queue = Self::new(capacity);
        for impulse in entries {
            if !queue.push(*impulse) {
                return None;
            }
        }
        Some(queue)
    }
}

/// Directional postsynaptic state of one junction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectionState {
    /// Signed accumulated potential (clamped to +/- `potential_cap`).
    pub potential_raw: i32,
    /// Pending impulses travelling in this direction.
    pub pending: ImpulseQueue,
}

impl DirectionState {
    /// Creates zero potential and an empty queue sized from `config`.
    pub fn new(config: &TransmissionConfig) -> Self {
        Self {
            potential_raw: 0,
            pending: ImpulseQueue::new(config.max_pending_impulses),
        }
    }

    /// Validates capacity, potential bound and pending entries.
    pub fn validate(&self, config: &TransmissionConfig) -> Result<(), TransmissionError> {
        if self.pending.capacity() != config.max_pending_impulses {
            return Err(TransmissionError::InvalidField {
                field: "pending_capacity",
            });
        }
        if i64::from(self.potential_raw).abs() > i64::from(config.potential_cap.raw()) {
            return Err(TransmissionError::InvalidField {
                field: "potential_raw",
            });
        }
        Ok(())
    }
}

/// Per-bond deterministic junction state (one bidirectional synapse model).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JunctionState {
    /// Owning bond identifier.
    pub bond_id: BondId,
    /// Signed weight (`>0` excitatory, `<0` inhibitory).
    pub weight_raw: i32,
    /// Positive firing threshold in Q16.16 raw.
    pub threshold_raw: i32,
    /// Fixed transmission delay in base ticks.
    pub delay_ticks: u32,
    /// Per-base-tick leak fraction in Q16.16 raw `[0, ONE]`.
    pub decay_rate_raw: i32,
    /// Deliveries travelling `cell_a -> cell_b` (potential lives at cell_b).
    pub a_to_b: DirectionState,
    /// Deliveries travelling `cell_b -> cell_a` (potential lives at cell_a).
    pub b_to_a: DirectionState,
}

impl JunctionState {
    /// Creates a junction initialized from `config` defaults.
    pub fn new(bond_id: BondId, config: &TransmissionConfig) -> Self {
        Self {
            bond_id,
            weight_raw: config.default_weight.raw(),
            threshold_raw: config.threshold.raw(),
            delay_ticks: config.delay_ticks,
            decay_rate_raw: config.decay_rate.raw(),
            a_to_b: DirectionState::new(config),
            b_to_a: DirectionState::new(config),
        }
    }

    /// Mutable state for impulses emitted by the endpoint `cell_is_a`.
    pub fn outgoing_from(&mut self, cell_is_a: bool) -> &mut DirectionState {
        if cell_is_a {
            &mut self.a_to_b
        } else {
            &mut self.b_to_a
        }
    }

    /// Read-only state for impulses emitted by the endpoint `cell_is_a`.
    pub fn outgoing(&self, cell_is_a: bool) -> &DirectionState {
        if cell_is_a {
            &self.a_to_b
        } else {
            &self.b_to_a
        }
    }

    /// Potential accumulated at the receiving endpoint `cell_is_a`.
    pub fn incoming_potential_raw(&self, cell_is_a: bool) -> i32 {
        if cell_is_a {
            self.b_to_a.potential_raw
        } else {
            self.a_to_b.potential_raw
        }
    }

    /// Validates state against `config` bounds.
    pub fn validate(&self, config: &TransmissionConfig) -> Result<(), TransmissionError> {
        if self.weight_raw < config.min_weight.raw() || self.weight_raw > config.max_weight.raw() {
            return Err(TransmissionError::InvalidField {
                field: "weight_raw",
            });
        }
        if self.threshold_raw <= 0 {
            return Err(TransmissionError::InvalidField {
                field: "threshold_raw",
            });
        }
        if self.delay_ticks > config.max_delay_ticks
            || self.delay_ticks > MAX_TRANSMISSION_DELAY_TICKS
        {
            return Err(TransmissionError::InvalidField {
                field: "delay_ticks",
            });
        }
        if !(0..=Fx::ONE_RAW).contains(&self.decay_rate_raw) {
            return Err(TransmissionError::InvalidField {
                field: "decay_rate_raw",
            });
        }
        self.a_to_b.validate(config)?;
        self.b_to_a.validate(config)?;
        Ok(())
    }

    /// Applies the activity-dependent weight rule for one delivered impulse.
    ///
    /// `fired` selects `+plasticity_rate` (strengthen) versus
    /// `-plasticity_rate` (weaken), clamped to `[min_weight, max_weight]`.
    /// Returns `None` when the clamped weight is unchanged.
    pub fn plastic_weight(&self, fired: bool, config: &TransmissionConfig) -> Option<(i32, bool)> {
        let delta = i64::from(config.plasticity_rate.raw());
        let raw = i64::from(self.weight_raw) + if fired { delta } else { -delta };
        let clamped = raw.clamp(
            i64::from(config.min_weight.raw()),
            i64::from(config.max_weight.raw()),
        ) as i32;
        if clamped == self.weight_raw {
            None
        } else {
            Some((clamped, clamped > self.weight_raw))
        }
    }
}

/// Truncating Q16.16 product of two raw values (deterministic integer math).
pub fn q16_mul_raw(a_raw: i32, b_raw: i32) -> i32 {
    let product = i64::from(a_raw) * i64::from(b_raw);
    let scaled = product / i64::from(Fx::ONE_RAW);
    scaled.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Applies one per-tick leak: `value - trunc(value * decay_rate)`.
pub fn q16_decay_raw(value_raw: i32, decay_rate_raw: i32) -> i32 {
    let leak = q16_mul_raw(value_raw, decay_rate_raw);
    value_raw.saturating_sub(leak)
}

#[cfg(test)]
#[path = "../tests/unit/transmission.rs"]
mod tests;
