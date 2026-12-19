//! Additive v2 DTOs for bond-mediated neural-like transmission (VIT-114).
//!
//! Both extensions are encoded only when non-default/active so legacy v2
//! snapshot bytes and hashes stay unchanged.

use super::*;

/// Additive v2 bond-mediated neural-like transmission configuration extension.
/// Encoded only when non-default so legacy/default payloads stay byte-identical.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransmissionConfigV2 {
    pub enabled: bool,
    pub emit_channel: u8,
    pub receive_slot: u8,
    pub default_weight_raw: i32,
    pub min_weight_raw: i32,
    pub max_weight_raw: i32,
    pub threshold_raw: i32,
    pub delay_ticks: u32,
    pub max_delay_ticks: u32,
    pub decay_rate_raw: i32,
    pub potential_cap_raw: i32,
    pub max_impulse_strength_raw: i32,
    pub maintenance_cost_per_side_raw: i64,
    pub transmit_cost_raw: i64,
    pub plasticity_rate_raw: i32,
    pub plasticity_cost_raw: i64,
    pub max_pending_impulses: u32,
}

impl TransmissionConfigV2 {
    pub(crate) fn validate(&self) -> Result<(), ProtocolError> {
        if usize::from(self.emit_channel) >= V2_SIGNAL_ID_COUNT
            || usize::from(self.receive_slot) >= V2_SIGNAL_ID_COUNT
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 transmission channels must be in 0..16".to_owned(),
            ));
        }
        if self.min_weight_raw > self.max_weight_raw {
            return Err(ProtocolError::InvalidPayload(
                "v2 transmission weight range is inverted".to_owned(),
            ));
        }
        if self.default_weight_raw < self.min_weight_raw
            || self.default_weight_raw > self.max_weight_raw
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 transmission default weight outside range".to_owned(),
            ));
        }
        if self.threshold_raw <= 0 || self.potential_cap_raw < self.threshold_raw {
            return Err(ProtocolError::InvalidPayload(
                "v2 transmission threshold/potential cap invalid".to_owned(),
            ));
        }
        if self.delay_ticks > self.max_delay_ticks
            || self.max_delay_ticks > V2_MAX_TRANSMISSION_DELAY_TICKS
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 transmission delay out of range".to_owned(),
            ));
        }
        if !(0..=65_536).contains(&self.decay_rate_raw) {
            return Err(ProtocolError::InvalidPayload(
                "v2 transmission decay rate out of Q16.16 [0,1]".to_owned(),
            ));
        }
        if self.max_impulse_strength_raw <= 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 transmission max impulse strength must be positive".to_owned(),
            ));
        }
        if self.maintenance_cost_per_side_raw < 0
            || self.transmit_cost_raw < 0
            || self.plasticity_cost_raw < 0
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 transmission costs must be non-negative".to_owned(),
            ));
        }
        if self.plasticity_rate_raw < 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 transmission plasticity rate must be non-negative".to_owned(),
            ));
        }
        if self.max_pending_impulses == 0
            || self.max_pending_impulses > V2_MAX_TRANSMISSION_QUEUE_CAPACITY
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 transmission pending queue capacity out of range".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_bool(self.enabled);
        enc.write_u8(self.emit_channel);
        enc.write_u8(self.receive_slot);
        enc.write_i32(self.default_weight_raw);
        enc.write_i32(self.min_weight_raw);
        enc.write_i32(self.max_weight_raw);
        enc.write_i32(self.threshold_raw);
        enc.write_u32(self.delay_ticks);
        enc.write_u32(self.max_delay_ticks);
        enc.write_i32(self.decay_rate_raw);
        enc.write_i32(self.potential_cap_raw);
        enc.write_i32(self.max_impulse_strength_raw);
        enc.write_i64(self.maintenance_cost_per_side_raw);
        enc.write_i64(self.transmit_cost_raw);
        enc.write_i32(self.plasticity_rate_raw);
        enc.write_i64(self.plasticity_cost_raw);
        enc.write_u32(self.max_pending_impulses);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            enabled: dec.read_bool()?,
            emit_channel: dec.read_u8()?,
            receive_slot: dec.read_u8()?,
            default_weight_raw: dec.read_i32()?,
            min_weight_raw: dec.read_i32()?,
            max_weight_raw: dec.read_i32()?,
            threshold_raw: dec.read_i32()?,
            delay_ticks: dec.read_u32()?,
            max_delay_ticks: dec.read_u32()?,
            decay_rate_raw: dec.read_i32()?,
            potential_cap_raw: dec.read_i32()?,
            max_impulse_strength_raw: dec.read_i32()?,
            maintenance_cost_per_side_raw: dec.read_i64()?,
            transmit_cost_raw: dec.read_i64()?,
            plasticity_rate_raw: dec.read_i32()?,
            plasticity_cost_raw: dec.read_i64()?,
            max_pending_impulses: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One pending impulse inside a junction direction delay ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransmissionImpulseV2 {
    pub due_tick: u64,
    pub amplitude_raw: i32,
}

/// Directional junction state: accumulated potential and FIFO pending ring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransmissionDirectionV2 {
    pub potential_raw: i32,
    pub pending: Vec<TransmissionImpulseV2>,
}

/// Per-bond neural-like junction state stored in the additive transmission
/// extension (sorted by `bond_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JunctionStateV2 {
    pub bond_id: u64,
    pub weight_raw: i32,
    pub threshold_raw: i32,
    pub delay_ticks: u32,
    pub decay_rate_raw: i32,
    pub a_to_b: TransmissionDirectionV2,
    pub b_to_a: TransmissionDirectionV2,
}

/// Additive scheduler transmission extension: VIT-114 counters and per-bond
/// junction/receptor state (encoded only when non-default/active).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerTransmissionV2 {
    pub transmission_emits: u64,
    pub transmission_impulses_queued: u64,
    pub transmission_impulses_delivered: u64,
    pub transmission_impulses_dropped: u64,
    pub transmission_fires: u64,
    pub transmission_plasticity_updates: u64,
    pub transmission_plasticity_strengthened: u64,
    pub transmission_plasticity_weakened: u64,
    pub transmission_rejections: u64,
    pub transmission_energy_spent_raw: i64,
    pub transmission_maintenance_charged: u64,
    pub transmission_maintenance_energy_spent_raw: i64,
    pub transmission_plasticity_energy_spent_raw: i64,
    pub junctions: Vec<JunctionStateV2>,
}

impl SchedulerTransmissionV2 {
    pub(crate) fn validate(&self) -> Result<(), ProtocolError> {
        if self.transmission_energy_spent_raw < 0
            || self.transmission_maintenance_energy_spent_raw < 0
            || self.transmission_plasticity_energy_spent_raw < 0
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 transmission energy counters must be non-negative".to_owned(),
            ));
        }
        ensure_strictly_sorted_by(&self.junctions, |j| j.bond_id, "transmission.junctions")?;
        if self.junctions.len() > V2_MAX_BONDS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "transmission.junctions",
                actual: self.junctions.len() as u64,
                limit: V2_MAX_BONDS as u64,
            });
        }
        for junction in &self.junctions {
            if junction.threshold_raw <= 0 {
                return Err(ProtocolError::InvalidPayload(
                    "v2 transmission junction threshold must be positive".to_owned(),
                ));
            }
            if junction.delay_ticks > V2_MAX_TRANSMISSION_DELAY_TICKS {
                return Err(ProtocolError::InvalidPayload(
                    "v2 transmission junction delay out of range".to_owned(),
                ));
            }
            if !(0..=65_536).contains(&junction.decay_rate_raw) {
                return Err(ProtocolError::InvalidPayload(
                    "v2 transmission junction decay rate out of Q16.16 [0,1]".to_owned(),
                ));
            }
            for direction in [&junction.a_to_b, &junction.b_to_a] {
                if direction.pending.len() > V2_MAX_TRANSMISSION_QUEUE_CAPACITY as usize {
                    return Err(ProtocolError::LengthLimitExceeded {
                        field: "transmission.pending",
                        actual: direction.pending.len() as u64,
                        limit: V2_MAX_TRANSMISSION_QUEUE_CAPACITY as u64,
                    });
                }
                for pair in direction.pending.windows(2) {
                    if pair[0].due_tick > pair[1].due_tick {
                        return Err(ProtocolError::NonCanonicalOrdering("transmission.pending"));
                    }
                }
            }
        }
        Ok(())
    }

    fn encode_direction(
        enc: &mut Encoder,
        direction: &TransmissionDirectionV2,
    ) -> Result<(), ProtocolError> {
        enc.write_i32(direction.potential_raw);
        enc.write_count_u32(
            direction.pending.len(),
            V2_MAX_TRANSMISSION_QUEUE_CAPACITY as usize,
            "transmission.pending",
        )?;
        for impulse in &direction.pending {
            enc.write_u64(impulse.due_tick);
            enc.write_i32(impulse.amplitude_raw);
        }
        Ok(())
    }

    fn decode_direction(dec: &mut Decoder<'_>) -> Result<TransmissionDirectionV2, ProtocolError> {
        let potential_raw = dec.read_i32()?;
        let count = dec.read_count_u32(
            V2_MAX_TRANSMISSION_QUEUE_CAPACITY as usize,
            "transmission.pending",
        )?;
        dec.ensure_remaining(count.saturating_mul(12))?;
        let mut pending = Vec::with_capacity(count);
        for _ in 0..count {
            pending.push(TransmissionImpulseV2 {
                due_tick: dec.read_u64()?,
                amplitude_raw: dec.read_i32()?,
            });
        }
        Ok(TransmissionDirectionV2 {
            potential_raw,
            pending,
        })
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.transmission_emits);
        enc.write_u64(self.transmission_impulses_queued);
        enc.write_u64(self.transmission_impulses_delivered);
        enc.write_u64(self.transmission_impulses_dropped);
        enc.write_u64(self.transmission_fires);
        enc.write_u64(self.transmission_plasticity_updates);
        enc.write_u64(self.transmission_plasticity_strengthened);
        enc.write_u64(self.transmission_plasticity_weakened);
        enc.write_u64(self.transmission_rejections);
        enc.write_i64(self.transmission_energy_spent_raw);
        enc.write_u64(self.transmission_maintenance_charged);
        enc.write_i64(self.transmission_maintenance_energy_spent_raw);
        enc.write_i64(self.transmission_plasticity_energy_spent_raw);
        enc.write_count_u32(self.junctions.len(), V2_MAX_BONDS, "transmission.junctions")?;
        for junction in &self.junctions {
            enc.write_u64(junction.bond_id);
            enc.write_i32(junction.weight_raw);
            enc.write_i32(junction.threshold_raw);
            enc.write_u32(junction.delay_ticks);
            enc.write_i32(junction.decay_rate_raw);
            Self::encode_direction(enc, &junction.a_to_b)?;
            Self::encode_direction(enc, &junction.b_to_a)?;
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let transmission_emits = dec.read_u64()?;
        let transmission_impulses_queued = dec.read_u64()?;
        let transmission_impulses_delivered = dec.read_u64()?;
        let transmission_impulses_dropped = dec.read_u64()?;
        let transmission_fires = dec.read_u64()?;
        let transmission_plasticity_updates = dec.read_u64()?;
        let transmission_plasticity_strengthened = dec.read_u64()?;
        let transmission_plasticity_weakened = dec.read_u64()?;
        let transmission_rejections = dec.read_u64()?;
        let transmission_energy_spent_raw = dec.read_i64()?;
        let transmission_maintenance_charged = dec.read_u64()?;
        let transmission_maintenance_energy_spent_raw = dec.read_i64()?;
        let transmission_plasticity_energy_spent_raw = dec.read_i64()?;
        let count = dec.read_count_u32(V2_MAX_BONDS, "transmission.junctions")?;
        dec.ensure_remaining(count.saturating_mul(32))?;
        let mut junctions = Vec::with_capacity(count);
        for _ in 0..count {
            junctions.push(JunctionStateV2 {
                bond_id: dec.read_u64()?,
                weight_raw: dec.read_i32()?,
                threshold_raw: dec.read_i32()?,
                delay_ticks: dec.read_u32()?,
                decay_rate_raw: dec.read_i32()?,
                a_to_b: Self::decode_direction(dec)?,
                b_to_a: Self::decode_direction(dec)?,
            });
        }
        let value = Self {
            transmission_emits,
            transmission_impulses_queued,
            transmission_impulses_delivered,
            transmission_impulses_dropped,
            transmission_fires,
            transmission_plasticity_updates,
            transmission_plasticity_strengthened,
            transmission_plasticity_weakened,
            transmission_rejections,
            transmission_energy_spent_raw,
            transmission_maintenance_charged,
            transmission_maintenance_energy_spent_raw,
            transmission_plasticity_energy_spent_raw,
            junctions,
        };
        value.validate()?;
        Ok(value)
    }
}
