use super::*;

// ---------------------------------------------------------------------------
// Scheduler / runtime queue DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SimCountersV2 {
    pub ticks_stepped: u64,
    pub births: u64,
    pub deaths: u64,
    pub replication_starts: u64,
    pub replication_rejections: u64,
    pub division_attempts: u64,
    pub division_rejections: u64,
    pub mutation_events: u64,
    pub last_birth_tick: Option<u64>,
    pub last_death_tick: Option<u64>,
    pub vm_ticks: u64,
    pub vm_instructions: u64,
    pub vm_faults: u64,
    pub vm_energy_spent_raw: i64,
    pub action_envelopes: u64,
    pub action_rejected: u64,
    pub replication_energy_spent_raw: i64,
    pub division_energy_spent_raw: i64,
    pub maintenance_paid_raw: i64,
    pub metabolic_applied: u64,
    pub metabolic_rejected: u64,
    pub metabolic_deduplicated: u64,
    pub unsupported_actions: u64,
    pub moves: u64,
    pub rotates: u64,
    pub thrusts: u64,
    pub attach_requests: u64,
    pub attaches: u64,
    pub attach_rejections: u64,
    pub detaches: u64,
    pub transfers: u64,
    pub emits: u64,
    pub receives: u64,
    pub repairs: u64,
    pub hgt_exchanges: u64,
    pub hgt_integrations: u64,
    pub hgt_rejections: u64,
    pub bond_upkeep_charged: u64,
    pub bond_upkeep_ruptures: u64,
    pub move_energy_spent_raw: i64,
    pub rotate_energy_spent_raw: i64,
    pub thrust_energy_spent_raw: i64,
    pub attach_energy_spent_raw: i64,
    pub transfer_energy_spent_raw: i64,
    pub emit_energy_spent_raw: i64,
    pub repair_energy_spent_raw: i64,
    pub hgt_energy_spent_raw: i64,
    pub bond_upkeep_energy_spent_raw: i64,
    pub chemistry_steps: u64,
    pub metabolism_steps: u64,
    pub evolution_steps: u64,
    pub physics_steps: u64,
    pub stats_samples: u64,
    pub physics_heat_raw: i64,
}

impl SimCountersV2 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.ticks_stepped);
        enc.write_u64(self.births);
        enc.write_u64(self.deaths);
        enc.write_u64(self.replication_starts);
        enc.write_u64(self.replication_rejections);
        enc.write_u64(self.division_attempts);
        enc.write_u64(self.division_rejections);
        enc.write_u64(self.mutation_events);
        write_opt_u64(enc, self.last_birth_tick);
        write_opt_u64(enc, self.last_death_tick);
        enc.write_u64(self.vm_ticks);
        enc.write_u64(self.vm_instructions);
        enc.write_u64(self.vm_faults);
        enc.write_i64(self.vm_energy_spent_raw);
        enc.write_u64(self.action_envelopes);
        enc.write_u64(self.action_rejected);
        enc.write_i64(self.replication_energy_spent_raw);
        enc.write_i64(self.division_energy_spent_raw);
        enc.write_i64(self.maintenance_paid_raw);
        enc.write_u64(self.metabolic_applied);
        enc.write_u64(self.metabolic_rejected);
        enc.write_u64(self.metabolic_deduplicated);
        enc.write_u64(self.unsupported_actions);
        enc.write_u64(self.moves);
        enc.write_u64(self.rotates);
        enc.write_u64(self.thrusts);
        enc.write_u64(self.attach_requests);
        enc.write_u64(self.attaches);
        enc.write_u64(self.attach_rejections);
        enc.write_u64(self.detaches);
        enc.write_u64(self.transfers);
        enc.write_u64(self.emits);
        enc.write_u64(self.receives);
        enc.write_u64(self.repairs);
        enc.write_u64(self.hgt_exchanges);
        enc.write_u64(self.hgt_integrations);
        enc.write_u64(self.hgt_rejections);
        enc.write_u64(self.bond_upkeep_charged);
        enc.write_u64(self.bond_upkeep_ruptures);
        enc.write_i64(self.move_energy_spent_raw);
        enc.write_i64(self.rotate_energy_spent_raw);
        enc.write_i64(self.thrust_energy_spent_raw);
        enc.write_i64(self.attach_energy_spent_raw);
        enc.write_i64(self.transfer_energy_spent_raw);
        enc.write_i64(self.emit_energy_spent_raw);
        enc.write_i64(self.repair_energy_spent_raw);
        enc.write_i64(self.hgt_energy_spent_raw);
        enc.write_i64(self.bond_upkeep_energy_spent_raw);
        enc.write_u64(self.chemistry_steps);
        enc.write_u64(self.metabolism_steps);
        enc.write_u64(self.evolution_steps);
        enc.write_u64(self.physics_steps);
        enc.write_u64(self.stats_samples);
        enc.write_i64(self.physics_heat_raw);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            ticks_stepped: dec.read_u64()?,
            births: dec.read_u64()?,
            deaths: dec.read_u64()?,
            replication_starts: dec.read_u64()?,
            replication_rejections: dec.read_u64()?,
            division_attempts: dec.read_u64()?,
            division_rejections: dec.read_u64()?,
            mutation_events: dec.read_u64()?,
            last_birth_tick: read_opt_u64(dec)?,
            last_death_tick: read_opt_u64(dec)?,
            vm_ticks: dec.read_u64()?,
            vm_instructions: dec.read_u64()?,
            vm_faults: dec.read_u64()?,
            vm_energy_spent_raw: dec.read_i64()?,
            action_envelopes: dec.read_u64()?,
            action_rejected: dec.read_u64()?,
            replication_energy_spent_raw: dec.read_i64()?,
            division_energy_spent_raw: dec.read_i64()?,
            maintenance_paid_raw: dec.read_i64()?,
            metabolic_applied: dec.read_u64()?,
            metabolic_rejected: dec.read_u64()?,
            metabolic_deduplicated: dec.read_u64()?,
            unsupported_actions: dec.read_u64()?,
            moves: dec.read_u64()?,
            rotates: dec.read_u64()?,
            thrusts: dec.read_u64()?,
            attach_requests: dec.read_u64()?,
            attaches: dec.read_u64()?,
            attach_rejections: dec.read_u64()?,
            detaches: dec.read_u64()?,
            transfers: dec.read_u64()?,
            emits: dec.read_u64()?,
            receives: dec.read_u64()?,
            repairs: dec.read_u64()?,
            hgt_exchanges: dec.read_u64()?,
            hgt_integrations: dec.read_u64()?,
            hgt_rejections: dec.read_u64()?,
            bond_upkeep_charged: dec.read_u64()?,
            bond_upkeep_ruptures: dec.read_u64()?,
            move_energy_spent_raw: dec.read_i64()?,
            rotate_energy_spent_raw: dec.read_i64()?,
            thrust_energy_spent_raw: dec.read_i64()?,
            attach_energy_spent_raw: dec.read_i64()?,
            transfer_energy_spent_raw: dec.read_i64()?,
            emit_energy_spent_raw: dec.read_i64()?,
            repair_energy_spent_raw: dec.read_i64()?,
            hgt_energy_spent_raw: dec.read_i64()?,
            bond_upkeep_energy_spent_raw: dec.read_i64()?,
            chemistry_steps: dec.read_u64()?,
            metabolism_steps: dec.read_u64()?,
            evolution_steps: dec.read_u64()?,
            physics_steps: dec.read_u64()?,
            stats_samples: dec.read_u64()?,
            physics_heat_raw: dec.read_i64()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionIntentV2 {
    Move {
        heading: i32,
        distance: i32,
    },
    Rotate {
        delta: i32,
    },
    Thrust {
        force: i32,
    },
    Absorb {
        channel: u8,
        amount: i32,
    },
    Synthesize {
        product: u8,
        amount: i32,
    },
    Convert {
        from: u8,
        to: u8,
        amount: i32,
    },
    Emit {
        channel: u8,
        strength: i32,
    },
    Receive {
        slot: u8,
    },
    Attach {
        target: i32,
    },
    Detach {
        target: i32,
    },
    Transfer {
        substance: u8,
        amount: i32,
        target: i32,
    },
    Replicate,
    Divide,
    Express {
        gene: u16,
    },
    Silence {
        gene: u16,
    },
    Repair {
        amount: i32,
    },
    Reinforce {
        amount: i32,
    },
    Digest {
        target: i32,
        amount: i32,
    },
    Puncture {
        target: i32,
    },
    Exchange {
        partner: i32,
    },
    Integrate {
        locus: u16,
    },
}

impl ActionIntentV2 {
    /// Append the canonical intent used by checkpoints and VM worker replies.
    pub fn encode_into(&self, enc: &mut Encoder) {
        match *self {
            Self::Move { heading, distance } => {
                enc.write_u8(0);
                enc.write_i32(heading);
                enc.write_i32(distance);
            }
            Self::Rotate { delta } => {
                enc.write_u8(1);
                enc.write_i32(delta);
            }
            Self::Thrust { force } => {
                enc.write_u8(2);
                enc.write_i32(force);
            }
            Self::Absorb { channel, amount } => {
                enc.write_u8(3);
                enc.write_u8(channel);
                enc.write_i32(amount);
            }
            Self::Synthesize { product, amount } => {
                enc.write_u8(4);
                enc.write_u8(product);
                enc.write_i32(amount);
            }
            Self::Convert { from, to, amount } => {
                enc.write_u8(5);
                enc.write_u8(from);
                enc.write_u8(to);
                enc.write_i32(amount);
            }
            Self::Emit { channel, strength } => {
                enc.write_u8(6);
                enc.write_u8(channel);
                enc.write_i32(strength);
            }
            Self::Receive { slot } => {
                enc.write_u8(7);
                enc.write_u8(slot);
            }
            Self::Attach { target } => {
                enc.write_u8(8);
                enc.write_i32(target);
            }
            Self::Detach { target } => {
                enc.write_u8(9);
                enc.write_i32(target);
            }
            Self::Transfer {
                substance,
                amount,
                target,
            } => {
                enc.write_u8(10);
                enc.write_u8(substance);
                enc.write_i32(amount);
                enc.write_i32(target);
            }
            Self::Replicate => enc.write_u8(11),
            Self::Divide => enc.write_u8(12),
            Self::Express { gene } => {
                enc.write_u8(13);
                enc.write_u16(gene);
            }
            Self::Silence { gene } => {
                enc.write_u8(14);
                enc.write_u16(gene);
            }
            Self::Repair { amount } => {
                enc.write_u8(15);
                enc.write_i32(amount);
            }
            Self::Reinforce { amount } => {
                enc.write_u8(16);
                enc.write_i32(amount);
            }
            Self::Digest { target, amount } => {
                enc.write_u8(17);
                enc.write_i32(target);
                enc.write_i32(amount);
            }
            Self::Puncture { target } => {
                enc.write_u8(18);
                enc.write_i32(target);
            }
            Self::Exchange { partner } => {
                enc.write_u8(19);
                enc.write_i32(partner);
            }
            Self::Integrate { locus } => {
                enc.write_u8(20);
                enc.write_u16(locus);
            }
        }
    }

    /// Read one intent, rejecting unknown tags and truncated operands.
    pub fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(match dec.read_u8()? {
            0 => Self::Move {
                heading: dec.read_i32()?,
                distance: dec.read_i32()?,
            },
            1 => Self::Rotate {
                delta: dec.read_i32()?,
            },
            2 => Self::Thrust {
                force: dec.read_i32()?,
            },
            3 => Self::Absorb {
                channel: dec.read_u8()?,
                amount: dec.read_i32()?,
            },
            4 => Self::Synthesize {
                product: dec.read_u8()?,
                amount: dec.read_i32()?,
            },
            5 => Self::Convert {
                from: dec.read_u8()?,
                to: dec.read_u8()?,
                amount: dec.read_i32()?,
            },
            6 => Self::Emit {
                channel: dec.read_u8()?,
                strength: dec.read_i32()?,
            },
            7 => Self::Receive {
                slot: dec.read_u8()?,
            },
            8 => Self::Attach {
                target: dec.read_i32()?,
            },
            9 => Self::Detach {
                target: dec.read_i32()?,
            },
            10 => Self::Transfer {
                substance: dec.read_u8()?,
                amount: dec.read_i32()?,
                target: dec.read_i32()?,
            },
            11 => Self::Replicate,
            12 => Self::Divide,
            13 => Self::Express {
                gene: dec.read_u16()?,
            },
            14 => Self::Silence {
                gene: dec.read_u16()?,
            },
            15 => Self::Repair {
                amount: dec.read_i32()?,
            },
            16 => Self::Reinforce {
                amount: dec.read_i32()?,
            },
            17 => Self::Digest {
                target: dec.read_i32()?,
                amount: dec.read_i32()?,
            },
            18 => Self::Puncture {
                target: dec.read_i32()?,
            },
            19 => Self::Exchange {
                partner: dec.read_i32()?,
            },
            20 => Self::Integrate {
                locus: dec.read_u16()?,
            },
            other => {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "ActionIntentV2",
                    value: other as u64,
                });
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionEnvelopeV2 {
    pub tick: u64,
    pub phase: u8,
    pub source_cell: u64,
    pub source_gene_reference: Option<u16>,
    pub source_instruction_address: Option<u16>,
    pub action_ordinal: u16,
    pub intent: ActionIntentV2,
    pub reservation_ref: Option<u64>,
}

impl ActionEnvelopeV2 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.tick);
        enc.write_u8(self.phase);
        enc.write_u64(self.source_cell);
        write_opt_u16(enc, self.source_gene_reference);
        write_opt_u16(enc, self.source_instruction_address);
        enc.write_u16(self.action_ordinal);
        self.intent.encode_into(enc);
        write_opt_u64(enc, self.reservation_ref);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            tick: dec.read_u64()?,
            phase: dec.read_u8()?,
            source_cell: dec.read_u64()?,
            source_gene_reference: read_opt_u16(dec)?,
            source_instruction_address: read_opt_u16(dec)?,
            action_ordinal: dec.read_u16()?,
            intent: ActionIntentV2::decode_from(dec)?,
            reservation_ref: read_opt_u64(dec)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingActionsV2 {
    pub cell_id: u64,
    pub envelopes: Vec<ActionEnvelopeV2>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingAttachV2 {
    pub cell_id: u64,
    pub partner_cell_id: u64,
    pub tick: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingHgtV2 {
    pub cell_id: u64,
    pub donor_genome_id: u64,
    pub donor_cell_id: u64,
    pub tick: u64,
}
fn write_opt_u8(enc: &mut Encoder, value: Option<u8>) {
    match value {
        Some(v) => {
            enc.write_option_tag(true);
            enc.write_u8(v);
        }
        None => enc.write_option_tag(false),
    }
}
fn read_opt_u8(dec: &mut Decoder<'_>) -> Result<Option<u8>, ProtocolError> {
    if dec.read_option_tag()? {
        Ok(Some(dec.read_u8()?))
    } else {
        Ok(None)
    }
}
/// One active scheduler reservation with stable provenance (ADR-0010).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReservationV2 {
    pub id: u64,
    pub tick: u64,
    pub phase: u8,
    pub source_cell: u64,
    pub action_ordinal: u16,
    pub kind: u8,
    pub target_cell: Option<u64>,
    pub channel: Option<u8>,
    pub amount_raw: i64,
}
/// Additive scheduler action-state extension: commit phase, next tick,
/// reservation ledger counters and active reservations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerActionStateV2 {
    pub phase: u16,
    pub next_tick: u64,
    pub next_reservation_id: u64,
    pub settled_reservations: u64,
    pub released_reservations: u64,
    pub reservations: Vec<ReservationV2>,
}
impl SchedulerActionStateV2 {
    fn validate(&self, tick: u64) -> Result<(), ProtocolError> {
        if self.phase > 3 {
            return Err(ProtocolError::InvalidPayload(format!(
                "scheduler action phase {} is not a known phase",
                self.phase
            )));
        }
        let expected_next = tick
            .checked_add(1)
            .ok_or_else(|| ProtocolError::InvalidPayload("scheduler tick overflow".to_owned()))?;
        if self.next_tick != expected_next {
            return Err(ProtocolError::InvalidPayload(format!(
                "scheduler action next_tick {} does not equal tick+1 {}",
                self.next_tick, expected_next
            )));
        }
        if self.next_reservation_id == 0 {
            return Err(ProtocolError::InvalidPayload(
                "scheduler next_reservation_id must be positive".to_owned(),
            ));
        }
        ensure_strictly_sorted_by(&self.reservations, |r| r.id, "reservations")?;
        if self.reservations.len() > V2_MAX_PENDING_ENTRIES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "reservations",
                actual: self.reservations.len() as u64,
                limit: V2_MAX_PENDING_ENTRIES as u64,
            });
        }
        for reservation in &self.reservations {
            if reservation.id == 0 || reservation.id >= self.next_reservation_id {
                return Err(ProtocolError::InvalidPayload(format!(
                    "reservation id {} must be in 1..{}",
                    reservation.id, self.next_reservation_id
                )));
            }
            if reservation.phase > 3 {
                return Err(ProtocolError::InvalidPayload(format!(
                    "reservation {} phase {} is not a known phase",
                    reservation.id, reservation.phase
                )));
            }
            if reservation.amount_raw < 0 {
                return Err(ProtocolError::InvalidPayload(format!(
                    "reservation {} amount must be non-negative",
                    reservation.id
                )));
            }
            let channel_ok = matches!(reservation.channel, Some(0..=5));
            let valid = match reservation.kind {
                0 => {
                    reservation.target_cell.is_none()
                        && reservation.channel.is_none()
                        && reservation.amount_raw >= 0
                }
                1 => reservation.target_cell.is_none() && channel_ok && reservation.amount_raw >= 0,
                2 => reservation.target_cell.is_some() && channel_ok && reservation.amount_raw >= 0,
                3 => {
                    reservation.target_cell.is_none()
                        && reservation.channel.is_none()
                        && reservation.amount_raw > 0
                }
                4 => {
                    reservation.target_cell.is_some()
                        && reservation.channel.is_none()
                        && reservation.amount_raw > 0
                }
                5 => {
                    reservation.target_cell.is_none()
                        && reservation.channel.is_none()
                        && reservation.amount_raw > 0
                }
                6 => {
                    reservation.target_cell.is_some()
                        && reservation.channel.is_none()
                        && reservation.amount_raw >= 0
                }
                7 => {
                    reservation.target_cell.is_none()
                        && reservation.channel.is_none()
                        && reservation.amount_raw >= 0
                }
                _ => false,
            };
            if !valid {
                return Err(ProtocolError::InvalidPayload(format!(
                    "reservation {} has invalid fields for kind {}",
                    reservation.id, reservation.kind
                )));
            }
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        enc.write_u16(self.phase);
        enc.write_u64(self.next_tick);
        enc.write_u64(self.next_reservation_id);
        enc.write_u64(self.settled_reservations);
        enc.write_u64(self.released_reservations);
        enc.write_count_u32(
            self.reservations.len(),
            V2_MAX_PENDING_ENTRIES,
            "reservations",
        )?;
        for reservation in &self.reservations {
            enc.write_u64(reservation.id);
            enc.write_u64(reservation.tick);
            enc.write_u8(reservation.phase);
            enc.write_u64(reservation.source_cell);
            enc.write_u16(reservation.action_ordinal);
            enc.write_u8(reservation.kind);
            write_opt_u64(enc, reservation.target_cell);
            write_opt_u8(enc, reservation.channel);
            enc.write_i64(reservation.amount_raw);
        }
        Ok(())
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let phase = dec.read_u16()?;
        let next_tick = dec.read_u64()?;
        let next_reservation_id = dec.read_u64()?;
        let settled_reservations = dec.read_u64()?;
        let released_reservations = dec.read_u64()?;
        let count = dec.read_count_u32(V2_MAX_PENDING_ENTRIES, "reservations")?;
        dec.ensure_remaining(count.saturating_mul(38))?;
        let mut reservations = Vec::with_capacity(count);
        for _ in 0..count {
            reservations.push(ReservationV2 {
                id: dec.read_u64()?,
                tick: dec.read_u64()?,
                phase: dec.read_u8()?,
                source_cell: dec.read_u64()?,
                action_ordinal: dec.read_u16()?,
                kind: dec.read_u8()?,
                target_cell: read_opt_u64(dec)?,
                channel: read_opt_u8(dec)?,
                amount_raw: dec.read_i64()?,
            });
        }
        Ok(Self {
            phase,
            next_tick,
            next_reservation_id,
            settled_reservations,
            released_reservations,
            reservations,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadingV2 {
    pub cell_id: u64,
    pub heading_raw: i32,
}

/// Directions blocked since the last VM phase, walls in the low nibble
/// and reefs in the high nibble (ADR-0052).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObstructionV2 {
    pub cell_id: u64,
    pub mask: u8,
}

// Outside every valid heading count. Legacy readers reject this extension.
const OBSTRUCTIONS_V1: u32 = u32::from_le_bytes(*b"BUM1");

/// Active reinforcement protection on one live cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReinforcementV2 {
    pub cell_id: u64,
    pub amount_raw: i32,
    pub expires_tick: u64,
}

/// Last contact and lost bond site perceived by one surviving cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TissueTraceV2 {
    pub cell_id: u64,
    pub impact_until: u64,
    pub gap_until: u64,
    pub x_raw: i32,
    pub y_raw: i32,
    pub pending: Vec<WoundSiteV2>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WoundSiteV2 {
    pub until: u64,
    pub x_raw: i32,
    pub y_raw: i32,
}

/// One active site and up to seven further local sites (ADR-0051).
pub const MAX_PENDING_WOUNDS: usize = 7;

// Outside every valid reinforcement count. Older readers fail closed.
const TISSUE_V1: u32 = u32::from_le_bytes(*b"TIS1");
const TISSUE_V2: u32 = u32::from_le_bytes(*b"TIS2");

/// Additive scheduler combat extension: defensive/attack/toxin counters and
/// active reinforcement entries (encoded only when non-default).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerCombatV2 {
    pub punctures: u64,
    pub digests: u64,
    pub reinforces: u64,
    pub toxin_excretions: u64,
    pub toxin_excreted_raw: i64,
    pub toxin_damage_raw: i64,
    pub damage_mitigated_raw: i64,
    pub puncture_energy_spent_raw: i64,
    pub digest_energy_spent_raw: i64,
    pub reinforce_energy_spent_raw: i64,
    pub toxin_excretion_energy_spent_raw: i64,
    pub reinforcements: Vec<ReinforcementV2>,
    pub tissue: Vec<TissueTraceV2>,
}

impl SchedulerCombatV2 {
    /// Also used when restoring a DTO built without going through the decoder.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        ensure_strictly_sorted_by(&self.reinforcements, |r| r.cell_id, "reinforcements")?;
        ensure_strictly_sorted_by(&self.tissue, |t| t.cell_id, "tissue")?;
        if self.tissue.len() > V2_MAX_PENDING_ENTRIES
            || self.tissue.iter().any(|t| {
                t.cell_id == 0
                    || (t.gap_until == 0
                        && (t.impact_until == 0
                            || t.x_raw != 0
                            || t.y_raw != 0
                            || !t.pending.is_empty()))
                    || t.pending.len() > MAX_PENDING_WOUNDS
                    || t.pending.iter().enumerate().any(|(i, s)| {
                        s.until == 0
                            || (s.x_raw, s.y_raw) == (t.x_raw, t.y_raw)
                            || t.pending[..i]
                                .iter()
                                .any(|p| (p.x_raw, p.y_raw) == (s.x_raw, s.y_raw))
                    })
            })
        {
            return Err(ProtocolError::InvalidPayload("invalid tissue trace".into()));
        }
        if self.reinforcements.len() > V2_MAX_PENDING_ENTRIES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "reinforcements",
                actual: self.reinforcements.len() as u64,
                limit: V2_MAX_PENDING_ENTRIES as u64,
            });
        }
        for reinforcement in &self.reinforcements {
            if reinforcement.amount_raw <= 0 {
                return Err(ProtocolError::InvalidPayload(
                    "v2 reinforcement amount must be positive".to_owned(),
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.punctures);
        enc.write_u64(self.digests);
        enc.write_u64(self.reinforces);
        enc.write_u64(self.toxin_excretions);
        enc.write_i64(self.toxin_excreted_raw);
        enc.write_i64(self.toxin_damage_raw);
        enc.write_i64(self.damage_mitigated_raw);
        enc.write_i64(self.puncture_energy_spent_raw);
        enc.write_i64(self.digest_energy_spent_raw);
        enc.write_i64(self.reinforce_energy_spent_raw);
        enc.write_i64(self.toxin_excretion_energy_spent_raw);
        if !self.tissue.is_empty() {
            let queued = self.tissue.iter().any(|t| !t.pending.is_empty());
            enc.write_u32(if queued { TISSUE_V2 } else { TISSUE_V1 });
            enc.write_count_u32(self.tissue.len(), V2_MAX_PENDING_ENTRIES, "tissue")?;
            for trace in &self.tissue {
                enc.write_u64(trace.cell_id);
                enc.write_u64(trace.impact_until);
                enc.write_u64(trace.gap_until);
                enc.write_i32(trace.x_raw);
                enc.write_i32(trace.y_raw);
                if queued {
                    enc.write_count_u32(trace.pending.len(), MAX_PENDING_WOUNDS, "pending wounds")?;
                    for site in &trace.pending {
                        enc.write_u64(site.until);
                        enc.write_i32(site.x_raw);
                        enc.write_i32(site.y_raw);
                    }
                }
            }
        }
        enc.write_count_u32(
            self.reinforcements.len(),
            V2_MAX_PENDING_ENTRIES,
            "reinforcements",
        )?;
        for reinforcement in &self.reinforcements {
            enc.write_u64(reinforcement.cell_id);
            enc.write_i32(reinforcement.amount_raw);
            enc.write_u64(reinforcement.expires_tick);
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let punctures = dec.read_u64()?;
        let digests = dec.read_u64()?;
        let reinforces = dec.read_u64()?;
        let toxin_excretions = dec.read_u64()?;
        let toxin_excreted_raw = dec.read_i64()?;
        let toxin_damage_raw = dec.read_i64()?;
        let damage_mitigated_raw = dec.read_i64()?;
        let puncture_energy_spent_raw = dec.read_i64()?;
        let digest_energy_spent_raw = dec.read_i64()?;
        let reinforce_energy_spent_raw = dec.read_i64()?;
        let toxin_excretion_energy_spent_raw = dec.read_i64()?;
        let tag = dec.read_u32()?;
        let mut tissue = Vec::new();
        let count = if tag == TISSUE_V1 || tag == TISSUE_V2 {
            let n = dec.read_count_u32(V2_MAX_PENDING_ENTRIES, "tissue")?;
            if n == 0 {
                return Err(ProtocolError::InvalidPayload(
                    "empty tissue extension".into(),
                ));
            }
            dec.ensure_remaining(n.saturating_mul(32))?;
            tissue.reserve(n);
            for _ in 0..n {
                let mut trace = TissueTraceV2 {
                    cell_id: dec.read_u64()?,
                    impact_until: dec.read_u64()?,
                    gap_until: dec.read_u64()?,
                    x_raw: dec.read_i32()?,
                    y_raw: dec.read_i32()?,
                    pending: Vec::new(),
                };
                if tag == TISSUE_V2 {
                    let len = dec.read_count_u32(MAX_PENDING_WOUNDS, "pending wounds")?;
                    dec.ensure_remaining(len * 16)?;
                    for _ in 0..len {
                        trace.pending.push(WoundSiteV2 {
                            until: dec.read_u64()?,
                            x_raw: dec.read_i32()?,
                            y_raw: dec.read_i32()?,
                        });
                    }
                }
                tissue.push(trace);
            }
            if tag == TISSUE_V2 && tissue.iter().all(|t| t.pending.is_empty()) {
                return Err(ProtocolError::InvalidPayload("empty wound queues".into()));
            }
            dec.read_count_u32(V2_MAX_PENDING_ENTRIES, "reinforcements")?
        } else if tag as usize <= V2_MAX_PENDING_ENTRIES {
            tag as usize
        } else {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "reinforcements",
                actual: u64::from(tag),
                limit: V2_MAX_PENDING_ENTRIES as u64,
            });
        };
        dec.ensure_remaining(count.saturating_mul(20))?;
        let mut reinforcements = Vec::with_capacity(count);
        for _ in 0..count {
            reinforcements.push(ReinforcementV2 {
                cell_id: dec.read_u64()?,
                amount_raw: dec.read_i32()?,
                expires_tick: dec.read_u64()?,
            });
        }
        let value = Self {
            punctures,
            digests,
            reinforces,
            toxin_excretions,
            toxin_excreted_raw,
            toxin_damage_raw,
            damage_mitigated_raw,
            puncture_energy_spent_raw,
            digest_energy_spent_raw,
            reinforce_energy_spent_raw,
            toxin_excretion_energy_spent_raw,
            reinforcements,
            tissue,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Per-cell surface identity digest stored in the additive scheduler surface
/// extension (derived from genome + epigenome; validated on restore).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceMarkerV2 {
    pub cell_id: u64,
    pub identity_hash: Digest,
}
/// Additive scheduler surface/compatibility extension: marker-compatibility
/// counters and derived per-cell surface identity digests (encoded only when
/// non-default so legacy payloads stay byte-identical).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerSurfaceV2 {
    pub surface_compatibility_rejections: u64,
    pub attach_surface_rejections: u64,
    pub exchange_surface_rejections: u64,
    pub immune_rejections: u64,
    pub markers: Vec<SurfaceMarkerV2>,
}
impl SchedulerSurfaceV2 {
    fn validate(&self) -> Result<(), ProtocolError> {
        ensure_strictly_sorted_by(&self.markers, |marker| marker.cell_id, "surface.markers")?;
        if self.markers.len() > V2_MAX_CELLS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "surface.markers",
                actual: self.markers.len() as u64,
                limit: V2_MAX_CELLS as u64,
            });
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.surface_compatibility_rejections);
        enc.write_u64(self.attach_surface_rejections);
        enc.write_u64(self.exchange_surface_rejections);
        enc.write_u64(self.immune_rejections);
        enc.write_count_u32(self.markers.len(), V2_MAX_CELLS, "surface.markers")?;
        for marker in &self.markers {
            enc.write_u64(marker.cell_id);
            enc.write_digest(&marker.identity_hash);
        }
        Ok(())
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let surface_compatibility_rejections = dec.read_u64()?;
        let attach_surface_rejections = dec.read_u64()?;
        let exchange_surface_rejections = dec.read_u64()?;
        let immune_rejections = dec.read_u64()?;
        let count = dec.read_count_u32(V2_MAX_CELLS, "surface.markers")?;
        dec.ensure_remaining(count.saturating_mul(40))?;
        let mut markers = Vec::with_capacity(count);
        for _ in 0..count {
            markers.push(SurfaceMarkerV2 {
                cell_id: dec.read_u64()?,
                identity_hash: dec.read_digest()?,
            });
        }
        let value = Self {
            surface_compatibility_rejections,
            attach_surface_rejections,
            exchange_surface_rejections,
            immune_rejections,
            markers,
        };
        value.validate()?;
        Ok(value)
    }
}
/// Additive scheduler abiotic/ecology extension (VIT-113): exact cumulative
/// decomposition/thermal ledgers not present in the frozen v1 counter block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedulerAbioticV2 {
    pub decomposition_processed_raw: i64,
    pub thermal_damage_raw: i64,
    pub metabolic_temperature_deferred: u64,
}

impl SchedulerAbioticV2 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.decomposition_processed_raw < 0 || self.thermal_damage_raw < 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 abiotic cumulative ledgers must be non-negative".to_owned(),
            ));
        }
        Ok(())
    }
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_i64(self.decomposition_processed_raw);
        enc.write_i64(self.thermal_damage_raw);
        enc.write_u64(self.metabolic_temperature_deferred);
        Ok(())
    }
    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            decomposition_processed_raw: dec.read_i64()?,
            thermal_damage_raw: dec.read_i64()?,
            metabolic_temperature_deferred: dec.read_u64()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Additive scheduler VGEN v2 mutation extension (VIT-111): per-kind
/// mutation counters and copy-fidelity energy ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerMutationV2 {
    pub mutation_kind_counts: [u64; V2_MUTATION_KIND_COUNT],
    pub crossover_mutations: u64,
    pub fidelity_energy_spent_raw: i64,
}

impl SchedulerMutationV2 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.fidelity_energy_spent_raw < 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 fidelity energy ledger must be non-negative".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        for count in self.mutation_kind_counts {
            enc.write_u64(count);
        }
        enc.write_u64(self.crossover_mutations);
        enc.write_i64(self.fidelity_energy_spent_raw);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let mut mutation_kind_counts = [0u64; V2_MUTATION_KIND_COUNT];
        for count in &mut mutation_kind_counts {
            *count = dec.read_u64()?;
        }
        let value = Self {
            mutation_kind_counts,
            crossover_mutations: dec.read_u64()?,
            fidelity_energy_spent_raw: dec.read_i64()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Additive scheduler conjugation/crossover extension (VIT-112, ADR-0017).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedulerConjugationV2 {
    pub conjugation_crossovers: u64,
    pub conjugation_energy_spent_raw: i64,
}

impl SchedulerConjugationV2 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.conjugation_energy_spent_raw < 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 conjugation energy ledger must be non-negative".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.conjugation_crossovers);
        enc.write_i64(self.conjugation_energy_spent_raw);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            conjugation_crossovers: dec.read_u64()?,
            conjugation_energy_spent_raw: dec.read_i64()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Additive scheduler differentiation/epigenome-inheritance ledger extension
/// (VIT-110, ADR-0019).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedulerDifferentiationV2 {
    pub epigenome_inheritance_events: u64,
    pub epigenome_inheritance_marks: u64,
    pub epigenome_inheritance_energy_spent_raw: i64,
    pub oriented_divisions: u64,
}

impl SchedulerDifferentiationV2 {
    fn validate(&self) -> Result<(), ProtocolError> {
        if self.epigenome_inheritance_energy_spent_raw < 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 epigenome inheritance energy ledger must be non-negative".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.epigenome_inheritance_events);
        enc.write_u64(self.epigenome_inheritance_marks);
        enc.write_i64(self.epigenome_inheritance_energy_spent_raw);
        enc.write_u64(self.oriented_divisions);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            epigenome_inheritance_events: dec.read_u64()?,
            epigenome_inheritance_marks: dec.read_u64()?,
            epigenome_inheritance_energy_spent_raw: dec.read_i64()?,
            oriented_divisions: dec.read_u64()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Per-cell authoritative envelope state stored by the additive VIT-87
/// scheduler phenotype extension (cells at neutral default `(0, Q, false)`
/// may be omitted; restore fills defaults).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellEnvelopeStateV2 {
    pub cell_id: u64,
    pub envelope_q16: i32,
    pub envelope_integrity_q16: i32,
    pub phenotype_maintained: bool,
}

/// Additive scheduler phenotype/envelope extension (VIT-87/VIT-89,
/// ADR-0013): wall maintenance/build/degradation/repair counters, VIT-89
/// pigment/photo/combat counters and per-cell envelope state. Encoded as
/// extension version 9/10 when the VIT-89 counters are zero, version 11 when
/// any of them is active, so legacy payloads stay byte-identical.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerPhenotypeV2 {
    pub envelope_build_energy_spent_raw: i64,
    pub envelope_maint_paid_raw: i64,
    pub envelope_maint_unpaid_ticks: u64,
    pub envelope_thickness_degraded_q16: u64,
    pub envelope_repair_energy_spent_raw: i64,
    pub cells: Vec<CellEnvelopeStateV2>,
    pub pigment_maint_paid_raw: i64,
    pub pigment_maint_unpaid_ticks: u64,
    pub photodamage_applied_raw: i64,
    pub toxin_damage_applied_raw: i64,
    pub puncture_attempts: u64,
    pub puncture_damage_applied_raw: i64,
    pub digest_damage_applied_raw: i64,
}

impl SchedulerPhenotypeV2 {
    /// True when any VIT-89 phenotype counter is non-zero.
    pub fn has_extended_counters(&self) -> bool {
        self.pigment_maint_paid_raw != 0
            || self.pigment_maint_unpaid_ticks != 0
            || self.photodamage_applied_raw != 0
            || self.toxin_damage_applied_raw != 0
            || self.puncture_attempts != 0
            || self.puncture_damage_applied_raw != 0
            || self.digest_damage_applied_raw != 0
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.envelope_build_energy_spent_raw < 0
            || self.envelope_maint_paid_raw < 0
            || self.envelope_repair_energy_spent_raw < 0
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 phenotype energy ledgers must be non-negative".to_owned(),
            ));
        }
        if self.pigment_maint_paid_raw < 0
            || self.photodamage_applied_raw < 0
            || self.toxin_damage_applied_raw < 0
            || self.puncture_damage_applied_raw < 0
            || self.digest_damage_applied_raw < 0
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 phenotype VIT-89 counters must be non-negative".to_owned(),
            ));
        }
        ensure_strictly_sorted_by(&self.cells, |cell| cell.cell_id, "phenotype.cells")?;
        if self.cells.len() > V2_MAX_CELLS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "phenotype.cells",
                actual: self.cells.len() as u64,
                limit: V2_MAX_CELLS as u64,
            });
        }
        for cell in &self.cells {
            if !(0..=V2_Q16_ONE_RAW).contains(&cell.envelope_q16)
                || !(0..=V2_Q16_ONE_RAW).contains(&cell.envelope_integrity_q16)
            {
                return Err(ProtocolError::InvalidPayload(
                    "v2 phenotype envelope state must be within Q16.16 [0, 1]".to_owned(),
                ));
            }
        }
        Ok(())
    }

    /// Legacy VIT-87 layout (wall counters + per-cell envelope state).
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_i64(self.envelope_build_energy_spent_raw);
        enc.write_i64(self.envelope_maint_paid_raw);
        enc.write_u64(self.envelope_maint_unpaid_ticks);
        enc.write_u64(self.envelope_thickness_degraded_q16);
        enc.write_i64(self.envelope_repair_energy_spent_raw);
        enc.write_count_u32(self.cells.len(), V2_MAX_CELLS, "phenotype.cells")?;
        for cell in &self.cells {
            enc.write_u64(cell.cell_id);
            enc.write_i32(cell.envelope_q16);
            enc.write_i32(cell.envelope_integrity_q16);
            enc.write_bool(cell.phenotype_maintained);
        }
        Ok(())
    }

    /// Extended VIT-89 layout (legacy layout + pigment/photo/combat counters).
    pub(crate) fn encode_into_extended(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.encode_into(enc)?;
        enc.write_i64(self.pigment_maint_paid_raw);
        enc.write_u64(self.pigment_maint_unpaid_ticks);
        enc.write_i64(self.photodamage_applied_raw);
        enc.write_i64(self.toxin_damage_applied_raw);
        enc.write_u64(self.puncture_attempts);
        enc.write_i64(self.puncture_damage_applied_raw);
        enc.write_i64(self.digest_damage_applied_raw);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let envelope_build_energy_spent_raw = dec.read_i64()?;
        let envelope_maint_paid_raw = dec.read_i64()?;
        let envelope_maint_unpaid_ticks = dec.read_u64()?;
        let envelope_thickness_degraded_q16 = dec.read_u64()?;
        let envelope_repair_energy_spent_raw = dec.read_i64()?;
        let count = dec.read_count_u32(V2_MAX_CELLS, "phenotype.cells")?;
        dec.ensure_remaining(count.saturating_mul(17))?;
        let mut cells = Vec::with_capacity(count);
        for _ in 0..count {
            cells.push(CellEnvelopeStateV2 {
                cell_id: dec.read_u64()?,
                envelope_q16: dec.read_i32()?,
                envelope_integrity_q16: dec.read_i32()?,
                phenotype_maintained: dec.read_bool()?,
            });
        }
        let value = Self {
            envelope_build_energy_spent_raw,
            envelope_maint_paid_raw,
            envelope_maint_unpaid_ticks,
            envelope_thickness_degraded_q16,
            envelope_repair_energy_spent_raw,
            cells,
            pigment_maint_paid_raw: 0,
            pigment_maint_unpaid_ticks: 0,
            photodamage_applied_raw: 0,
            toxin_damage_applied_raw: 0,
            puncture_attempts: 0,
            puncture_damage_applied_raw: 0,
            digest_damage_applied_raw: 0,
        };
        value.validate()?;
        Ok(value)
    }

    pub(crate) fn decode_from_extended(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let mut value = Self::decode_from(dec)?;
        value.pigment_maint_paid_raw = dec.read_i64()?;
        value.pigment_maint_unpaid_ticks = dec.read_u64()?;
        value.photodamage_applied_raw = dec.read_i64()?;
        value.toxin_damage_applied_raw = dec.read_i64()?;
        value.puncture_attempts = dec.read_u64()?;
        value.puncture_damage_applied_raw = dec.read_i64()?;
        value.digest_damage_applied_raw = dec.read_i64()?;
        value.validate()?;
        Ok(value)
    }
}

/// Per-cell scoped instruction counter in the additive long-state extension
/// (VIT-34 / ADR-0022).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellInstructionCounterV2 {
    pub cell_id: u64,
    pub instructions: u128,
}

/// Additive scheduler long-state extension v12 (VIT-34 / ADR-0022):
/// explicit audit-ledger external matter input and `u128` global/scoped
/// instruction counters for long universes. Encoded only when non-default so
/// existing v1..v11 extension payloads stay byte-identical.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerLongStateV2 {
    pub external_matter_input_raw: i64,
    pub vm_instructions_u128: u128,
    pub cell_instructions: Vec<CellInstructionCounterV2>,
}

impl SchedulerLongStateV2 {
    /// Validate logical history, including dead IDs. Extension 12 keeps its
    /// narrower wire bound, even when called by a page-capable reader.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        ensure_strictly_sorted_by(
            &self.cell_instructions,
            |entry| entry.cell_id,
            "long_state.cell_instructions",
        )?;
        check_instruction_history_count(self.cell_instructions.len())
    }

    fn encode_into(&self, enc: &mut Encoder, limit: usize) -> Result<(), ProtocolError> {
        enc.write_i64(self.external_matter_input_raw);
        enc.write_u128(self.vm_instructions_u128);
        enc.write_count_u32(
            self.cell_instructions.len(),
            limit,
            "long_state.cell_instructions",
        )?;
        for entry in &self.cell_instructions {
            enc.write_u64(entry.cell_id);
            enc.write_u128(entry.instructions);
        }
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>, limit: usize) -> Result<Self, ProtocolError> {
        let external_matter_input_raw = dec.read_i64()?;
        let vm_instructions_u128 = dec.read_u128()?;
        let count = dec.read_count_u32(limit, "long_state.cell_instructions")?;
        dec.ensure_remaining(count.saturating_mul(24))?;
        let mut cell_instructions = Vec::with_capacity(count);
        for _ in 0..count {
            cell_instructions.push(CellInstructionCounterV2 {
                cell_id: dec.read_u64()?,
                instructions: dec.read_u128()?,
            });
        }
        let value = Self {
            external_matter_input_raw,
            vm_instructions_u128,
            cell_instructions,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Scheduler/runtime queues, counters, RNG, audit ledger and pending state
/// (kind `SchedulerState`, v2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerStateV2 {
    pub tick: u64,
    pub sim_time_q32_32: i64,
    pub sim_state_hash: Digest,
    pub counters: SimCountersV2,
    pub initial_matter_raw: i64,
    pub initial_energy_pool_raw: i64,
    pub heat_raw: i64,
    pub external_energy_input_raw: i64,
    pub matter_decay_sink_raw: i64,
    pub pending_metabolic: Vec<PendingActionsV2>,
    pub divide_requests: Vec<u64>,
    pub obstructions: Vec<ObstructionV2>,
    pub headings: Vec<HeadingV2>,
    pub pending_attach: Vec<PendingAttachV2>,
    pub pending_hgt: Vec<PendingHgtV2>,
    /// Optional additive combat extension; `None` omits trailing bytes.
    pub combat: Option<SchedulerCombatV2>,
    /// Optional additive surface/compatibility extension; `None` omits it.
    pub surface: Option<SchedulerSurfaceV2>,
    /// Optional additive transmission/junction extension; `None` omits it.
    pub transmission: Option<SchedulerTransmissionV2>,
    /// Optional additive abiotic/ecology ledger extension; `None` omits it.
    pub abiotic: Option<SchedulerAbioticV2>,
    /// Optional additive VIT-111 mutation/fidelity ledger extension.
    pub mutation: Option<SchedulerMutationV2>,
    /// Optional additive VIT-112 conjugation/crossover ledger extension.
    pub conjugation: Option<SchedulerConjugationV2>,
    /// Optional additive VIT-110 differentiation/epigenome-inheritance
    /// ledger extension.
    pub differentiation: Option<SchedulerDifferentiationV2>,
    /// Optional additive VIT-33 action-state extension: commit phase,
    /// next-tick marker and active reservation ledger.
    pub action_state: Option<SchedulerActionStateV2>,
    /// Optional additive VIT-87 phenotype/envelope extension: wall state and
    /// maintenance/build/degradation/repair counters.
    pub phenotype: Option<SchedulerPhenotypeV2>,
    pub careers: Option<crate::career::CareerSnapshotV1>,
    /// Optional additive VIT-34 long-state extension (explicit external matter
    /// ledger and `u128` global/scoped instruction counters).
    pub long_state: Option<SchedulerLongStateV2>,
}

impl SchedulerStateV2 {
    /// Also used when restoring a snapshot directly from typed DTOs.
    pub fn validate_obstructions(&self) -> Result<(), ProtocolError> {
        ensure_strictly_sorted_by(&self.obstructions, |e| e.cell_id, "obstructions")?;
        if self.obstructions.len() > V2_MAX_CELLS
            || self
                .obstructions
                .iter()
                .any(|e| e.cell_id == 0 || e.mask == 0)
        {
            return Err(ProtocolError::InvalidPayload(
                "invalid obstacle contact".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_obstructions(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        if !self.obstructions.is_empty() {
            enc.write_u32(OBSTRUCTIONS_V1);
            enc.write_count_u32(self.obstructions.len(), V2_MAX_CELLS, "obstructions")?;
            for entry in &self.obstructions {
                enc.write_u64(entry.cell_id);
                enc.write_u8(entry.mask);
            }
        }
        Ok(())
    }

    pub const fn kind() -> ObjectKind {
        ObjectKind::SchedulerState
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        ensure_strictly_sorted_by(&self.pending_metabolic, |p| p.cell_id, "pending_metabolic")?;
        for pending in &self.pending_metabolic {
            if pending.envelopes.len() > V2_MAX_ACTIONS_PER_CELL {
                return Err(ProtocolError::LengthLimitExceeded {
                    field: "pending_metabolic.envelopes",
                    actual: pending.envelopes.len() as u64,
                    limit: V2_MAX_ACTIONS_PER_CELL as u64,
                });
            }
        }
        ensure_strictly_sorted_by(&self.divide_requests, |id| *id, "divide_requests")?;
        self.validate_obstructions()?;
        ensure_strictly_sorted_by(&self.headings, |h| h.cell_id, "headings")?;
        ensure_strictly_sorted_by(&self.pending_attach, |p| p.cell_id, "pending_attach")?;
        ensure_strictly_sorted_by(&self.pending_hgt, |p| p.cell_id, "pending_hgt")?;
        if let Some(combat) = &self.combat {
            combat.validate()?;
        }
        if let Some(surface) = &self.surface {
            surface.validate()?;
        }
        if let Some(transmission) = &self.transmission {
            transmission.validate()?;
        }
        if let Some(abiotic) = &self.abiotic {
            abiotic.validate()?;
        }
        if let Some(mutation) = &self.mutation {
            mutation.validate()?;
        }
        if let Some(conjugation) = &self.conjugation {
            conjugation.validate()?;
        }
        if let Some(differentiation) = &self.differentiation {
            differentiation.validate()?;
        }
        if let Some(action_state) = &self.action_state {
            action_state.validate(self.tick)?;
        }
        if let Some(phenotype) = &self.phenotype {
            phenotype.validate()?;
        }
        if let Some(careers) = &self.careers {
            careers.validate(self.tick)?;
        }
        if let Some(long_state) = &self.long_state {
            long_state.validate()?;
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.encode_for_storage(false)
    }

    pub(super) fn needs_paged_history(&self) -> bool {
        self.long_state
            .as_ref()
            .is_some_and(|s| s.cell_instructions.len() > V2_MAX_CELLS)
    }

    pub(super) fn encode_for_storage(&self, paging: bool) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(512);
        write_version(&mut enc);
        enc.write_u64(self.tick);
        enc.write_i64(self.sim_time_q32_32);
        enc.write_digest(&self.sim_state_hash);
        self.counters.encode_into(&mut enc);
        enc.write_i64(self.initial_matter_raw);
        enc.write_i64(self.initial_energy_pool_raw);
        enc.write_i64(self.heat_raw);
        enc.write_i64(self.external_energy_input_raw);
        enc.write_i64(self.matter_decay_sink_raw);
        enc.write_count_u32(
            self.pending_metabolic.len(),
            V2_MAX_PENDING_CELLS,
            "pending_metabolic",
        )?;
        for pending in &self.pending_metabolic {
            enc.write_u64(pending.cell_id);
            enc.write_count_u32(
                pending.envelopes.len(),
                V2_MAX_ACTIONS_PER_CELL,
                "pending_metabolic.envelopes",
            )?;
            for envelope in &pending.envelopes {
                envelope.encode_into(&mut enc);
            }
        }
        write_u64_vec(&mut enc, &self.divide_requests, "divide_requests")?;
        self.encode_obstructions(&mut enc)?;
        enc.write_count_u32(self.headings.len(), V2_MAX_PENDING_ENTRIES, "headings")?;
        for heading in &self.headings {
            enc.write_u64(heading.cell_id);
            enc.write_i32(heading.heading_raw);
        }
        enc.write_count_u32(
            self.pending_attach.len(),
            V2_MAX_PENDING_ENTRIES,
            "pending_attach",
        )?;
        for attach in &self.pending_attach {
            enc.write_u64(attach.cell_id);
            enc.write_u64(attach.partner_cell_id);
            enc.write_u64(attach.tick);
        }
        enc.write_count_u32(
            self.pending_hgt.len(),
            V2_MAX_PENDING_ENTRIES,
            "pending_hgt",
        )?;
        for hgt in &self.pending_hgt {
            enc.write_u64(hgt.cell_id);
            enc.write_u64(hgt.donor_genome_id);
            enc.write_u64(hgt.donor_cell_id);
            enc.write_u64(hgt.tick);
        }
        if let Some(long_state) = &self.long_state {
            // Additive extension v12 (VIT-34): all existing optional sections
            // plus long-state ledger/counters. Flags are interleaved with
            // payloads like v11; phenotype carries an explicit extended flag.
            let extended = paging && self.needs_paged_history();
            enc.write_u8(if extended { 13 } else { 12 });
            enc.write_bool(self.combat.is_some());
            if let Some(combat) = &self.combat {
                combat.encode_into(&mut enc)?;
            }
            enc.write_bool(self.surface.is_some());
            if let Some(surface) = &self.surface {
                surface.encode_into(&mut enc)?;
            }
            enc.write_bool(self.transmission.is_some());
            if let Some(transmission) = &self.transmission {
                transmission.encode_into(&mut enc)?;
            }
            enc.write_bool(self.abiotic.is_some());
            if let Some(abiotic) = &self.abiotic {
                abiotic.encode_into(&mut enc)?;
            }
            enc.write_bool(self.mutation.is_some());
            if let Some(mutation) = &self.mutation {
                mutation.encode_into(&mut enc)?;
            }
            enc.write_bool(self.conjugation.is_some());
            if let Some(conjugation) = &self.conjugation {
                conjugation.encode_into(&mut enc)?;
            }
            enc.write_bool(self.differentiation.is_some());
            if let Some(differentiation) = &self.differentiation {
                differentiation.encode_into(&mut enc)?;
            }
            enc.write_bool(self.action_state.is_some());
            if let Some(action_state) = &self.action_state {
                action_state.encode_into(&mut enc)?;
            }
            enc.write_bool(self.phenotype.is_some());
            if let Some(phenotype) = &self.phenotype {
                let extended = phenotype.has_extended_counters();
                enc.write_bool(extended);
                if extended {
                    phenotype.encode_into_extended(&mut enc)?;
                } else {
                    phenotype.encode_into(&mut enc)?;
                }
            }
            enc.write_bool(self.careers.is_some());
            if let Some(careers) = &self.careers {
                careers.encode_into(&mut enc)?;
            }
            long_state.encode_into(
                &mut enc,
                if extended {
                    MAX_INSTRUCTION_HISTORY
                } else {
                    V2_MAX_CELLS
                },
            )?;
        } else if self
            .phenotype
            .as_ref()
            .is_some_and(SchedulerPhenotypeV2::has_extended_counters)
        {
            // Additive extension v11: VIT-89 phenotype counters + optional
            // careers; flags and sections are interleaved exactly like v10.
            enc.write_u8(11);
            enc.write_bool(self.combat.is_some());
            if let Some(combat) = &self.combat {
                combat.encode_into(&mut enc)?;
            }
            enc.write_bool(self.surface.is_some());
            if let Some(surface) = &self.surface {
                surface.encode_into(&mut enc)?;
            }
            enc.write_bool(self.transmission.is_some());
            if let Some(transmission) = &self.transmission {
                transmission.encode_into(&mut enc)?;
            }
            enc.write_bool(self.abiotic.is_some());
            if let Some(abiotic) = &self.abiotic {
                abiotic.encode_into(&mut enc)?;
            }
            enc.write_bool(self.mutation.is_some());
            if let Some(mutation) = &self.mutation {
                mutation.encode_into(&mut enc)?;
            }
            enc.write_bool(self.conjugation.is_some());
            if let Some(conjugation) = &self.conjugation {
                conjugation.encode_into(&mut enc)?;
            }
            enc.write_bool(self.differentiation.is_some());
            if let Some(differentiation) = &self.differentiation {
                differentiation.encode_into(&mut enc)?;
            }
            enc.write_bool(self.action_state.is_some());
            if let Some(action_state) = &self.action_state {
                action_state.encode_into(&mut enc)?;
            }
            enc.write_bool(self.phenotype.is_some());
            if let Some(phenotype) = &self.phenotype {
                phenotype.encode_into_extended(&mut enc)?;
            }
            enc.write_bool(self.careers.is_some());
            if let Some(careers) = &self.careers {
                careers.encode_into(&mut enc)?;
            }
        } else if let Some(careers) = &self.careers {
            enc.write_u8(10);
            macro_rules! optional {
                ($($section:ident),+) => {$(
                    enc.write_bool(self.$section.is_some());
                    if let Some(section)=&self.$section { section.encode_into(&mut enc)?; }
                )+};
            }
            optional!(
                combat,
                surface,
                transmission,
                abiotic,
                mutation,
                conjugation,
                differentiation,
                action_state,
                phenotype
            );
            careers.encode_into(&mut enc)?;
        } else if let Some(phenotype) = &self.phenotype {
            // Additive extension v9: all existing optional sections + VIT-87
            // phenotype/envelope state and counters.
            enc.write_u8(9);
            for option in [
                self.combat.is_some(),
                self.surface.is_some(),
                self.transmission.is_some(),
                self.abiotic.is_some(),
                self.mutation.is_some(),
                self.conjugation.is_some(),
                self.differentiation.is_some(),
                self.action_state.is_some(),
            ] {
                enc.write_u8(u8::from(option));
            }
            if let Some(combat) = &self.combat {
                combat.encode_into(&mut enc)?;
            }
            if let Some(surface) = &self.surface {
                surface.encode_into(&mut enc)?;
            }
            if let Some(transmission) = &self.transmission {
                transmission.encode_into(&mut enc)?;
            }
            if let Some(abiotic) = &self.abiotic {
                abiotic.encode_into(&mut enc)?;
            }
            if let Some(mutation) = &self.mutation {
                mutation.encode_into(&mut enc)?;
            }
            if let Some(conjugation) = &self.conjugation {
                conjugation.encode_into(&mut enc)?;
            }
            if let Some(differentiation) = &self.differentiation {
                differentiation.encode_into(&mut enc)?;
            }
            if let Some(action_state) = &self.action_state {
                action_state.encode_into(&mut enc)?;
            }
            phenotype.encode_into(&mut enc)?;
        } else if let Some(action_state) = &self.action_state {
            // Additive extension v8: all existing optional sections + VIT-33
            // action-state/reservation ledger extension. Flags and sections
            // are interleaved exactly like extensions v1..v7.
            enc.write_u8(8);
            match &self.combat {
                Some(combat) => {
                    enc.write_u8(1);
                    combat.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.surface {
                Some(surface) => {
                    enc.write_u8(1);
                    surface.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.transmission {
                Some(transmission) => {
                    enc.write_u8(1);
                    transmission.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.abiotic {
                Some(abiotic) => {
                    enc.write_u8(1);
                    abiotic.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.mutation {
                Some(mutation) => {
                    enc.write_u8(1);
                    mutation.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.conjugation {
                Some(conjugation) => {
                    enc.write_u8(1);
                    conjugation.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.differentiation {
                Some(differentiation) => {
                    enc.write_u8(1);
                    differentiation.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            action_state.encode_into(&mut enc)?;
        } else if let Some(differentiation) = &self.differentiation {
            // Additive extension v7: all existing optional sections + VIT-110
            // differentiation/epigenome-inheritance ledger.
            enc.write_u8(7);
            for option in [
                self.combat.is_some(),
                self.surface.is_some(),
                self.transmission.is_some(),
                self.abiotic.is_some(),
                self.mutation.is_some(),
                self.conjugation.is_some(),
            ] {
                enc.write_u8(u8::from(option));
            }
            if let Some(combat) = &self.combat {
                combat.encode_into(&mut enc)?;
            }
            if let Some(surface) = &self.surface {
                surface.encode_into(&mut enc)?;
            }
            if let Some(transmission) = &self.transmission {
                transmission.encode_into(&mut enc)?;
            }
            if let Some(abiotic) = &self.abiotic {
                abiotic.encode_into(&mut enc)?;
            }
            if let Some(mutation) = &self.mutation {
                mutation.encode_into(&mut enc)?;
            }
            if let Some(conjugation) = &self.conjugation {
                conjugation.encode_into(&mut enc)?;
            }
            differentiation.encode_into(&mut enc)?;
        } else if let Some(conjugation) = &self.conjugation {
            // Additive extension v6: all existing optional sections + VGEN v2
            // mutation/fidelity ledger + VIT-112 conjugation ledger.
            enc.write_u8(6);
            for option in [
                self.combat.is_some(),
                self.surface.is_some(),
                self.transmission.is_some(),
                self.abiotic.is_some(),
                self.mutation.is_some(),
            ] {
                enc.write_u8(u8::from(option));
            }
            if let Some(combat) = &self.combat {
                combat.encode_into(&mut enc)?;
            }
            if let Some(surface) = &self.surface {
                surface.encode_into(&mut enc)?;
            }
            if let Some(transmission) = &self.transmission {
                transmission.encode_into(&mut enc)?;
            }
            if let Some(abiotic) = &self.abiotic {
                abiotic.encode_into(&mut enc)?;
            }
            if let Some(mutation) = &self.mutation {
                mutation.encode_into(&mut enc)?;
            }
            conjugation.encode_into(&mut enc)?;
        } else if let Some(mutation) = &self.mutation {
            // Additive extension v5: all existing optional sections + VGEN v2
            // mutation counters and fidelity energy ledger.
            enc.write_u8(5);
            match &self.combat {
                Some(combat) => {
                    enc.write_u8(1);
                    combat.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.surface {
                Some(surface) => {
                    enc.write_u8(1);
                    surface.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.transmission {
                Some(transmission) => {
                    enc.write_u8(1);
                    transmission.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.abiotic {
                Some(abiotic) => {
                    enc.write_u8(1);
                    abiotic.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            mutation.encode_into(&mut enc)?;
        } else if let Some(abiotic) = &self.abiotic {
            enc.write_u8(4);
            match &self.combat {
                Some(combat) => {
                    enc.write_u8(1);
                    combat.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.surface {
                Some(surface) => {
                    enc.write_u8(1);
                    surface.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            match &self.transmission {
                Some(transmission) => {
                    enc.write_u8(1);
                    transmission.encode_into(&mut enc)?;
                }
                None => enc.write_u8(0),
            }
            abiotic.encode_into(&mut enc)?;
        } else {
            match (&self.combat, &self.surface, &self.transmission) {
                (combat, surface, Some(transmission)) => {
                    enc.write_u8(3);
                    match combat {
                        Some(combat) => {
                            enc.write_u8(1);
                            combat.encode_into(&mut enc)?;
                        }
                        None => enc.write_u8(0),
                    }
                    match surface {
                        Some(surface) => {
                            enc.write_u8(1);
                            surface.encode_into(&mut enc)?;
                        }
                        None => enc.write_u8(0),
                    }
                    transmission.encode_into(&mut enc)?;
                }
                (Some(combat), None, None) => {
                    enc.write_u8(1);
                    combat.encode_into(&mut enc)?;
                }
                (combat, Some(surface), None) => {
                    enc.write_u8(2);
                    match combat {
                        Some(combat) => {
                            enc.write_u8(1);
                            combat.encode_into(&mut enc)?;
                        }
                        None => enc.write_u8(0),
                    }
                    surface.encode_into(&mut enc)?;
                }
                (None, None, None) => {}
            }
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        Self::decode_from_storage(bytes, false)
    }

    pub(super) fn decode_from_storage(bytes: &[u8], paged: bool) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let tick = dec.read_u64()?;
        let sim_time_q32_32 = dec.read_i64()?;
        let sim_state_hash = dec.read_digest()?;
        let counters = SimCountersV2::decode_from(&mut dec)?;
        let initial_matter_raw = dec.read_i64()?;
        let initial_energy_pool_raw = dec.read_i64()?;
        let heat_raw = dec.read_i64()?;
        let external_energy_input_raw = dec.read_i64()?;
        let matter_decay_sink_raw = dec.read_i64()?;
        let pending_count = dec.read_count_u32(V2_MAX_PENDING_CELLS, "pending_metabolic")?;
        dec.ensure_remaining(pending_count.saturating_mul(8))?;
        let mut pending_metabolic = Vec::with_capacity(pending_count);
        for _ in 0..pending_count {
            let cell_id = dec.read_u64()?;
            let env_count = dec.read_count_u32(V2_MAX_ACTIONS_PER_CELL, "pending_envelopes")?;
            dec.ensure_remaining(env_count.saturating_mul(8))?;
            let mut envelopes = Vec::with_capacity(env_count);
            for _ in 0..env_count {
                envelopes.push(ActionEnvelopeV2::decode_from(&mut dec)?);
            }
            pending_metabolic.push(PendingActionsV2 { cell_id, envelopes });
        }
        let divide_requests = read_u64_vec(&mut dec, V2_MAX_PENDING_ENTRIES, "divide_requests")?;
        let mut obstructions = Vec::new();
        if dec.clone().read_u32()? == OBSTRUCTIONS_V1 {
            dec.read_u32()?;
            let count = dec.read_count_u32(V2_MAX_CELLS, "obstructions")?;
            if count == 0 {
                return Err(ProtocolError::InvalidPayload(
                    "empty obstacle extension".into(),
                ));
            }
            dec.ensure_remaining(count.saturating_mul(9))?;
            obstructions.reserve(count);
            for _ in 0..count {
                obstructions.push(ObstructionV2 {
                    cell_id: dec.read_u64()?,
                    mask: dec.read_u8()?,
                });
            }
        }
        let heading_count = dec.read_count_u32(V2_MAX_PENDING_ENTRIES, "headings")?;
        dec.ensure_remaining(heading_count.saturating_mul(12))?;
        let mut headings = Vec::with_capacity(heading_count);
        for _ in 0..heading_count {
            headings.push(HeadingV2 {
                cell_id: dec.read_u64()?,
                heading_raw: dec.read_i32()?,
            });
        }
        let attach_count = dec.read_count_u32(V2_MAX_PENDING_ENTRIES, "pending_attach")?;
        dec.ensure_remaining(attach_count.saturating_mul(24))?;
        let mut pending_attach = Vec::with_capacity(attach_count);
        for _ in 0..attach_count {
            pending_attach.push(PendingAttachV2 {
                cell_id: dec.read_u64()?,
                partner_cell_id: dec.read_u64()?,
                tick: dec.read_u64()?,
            });
        }
        let hgt_count = dec.read_count_u32(V2_MAX_PENDING_ENTRIES, "pending_hgt")?;
        dec.ensure_remaining(hgt_count.saturating_mul(32))?;
        let mut pending_hgt = Vec::with_capacity(hgt_count);
        for _ in 0..hgt_count {
            pending_hgt.push(PendingHgtV2 {
                cell_id: dec.read_u64()?,
                donor_genome_id: dec.read_u64()?,
                donor_cell_id: dec.read_u64()?,
                tick: dec.read_u64()?,
            });
        }
        let mut combat = None;
        let mut surface = None;
        let mut transmission = None;
        let mut abiotic = None;
        let mut mutation = None;
        let mut conjugation = None;
        let mut differentiation = None;
        let mut action_state = None;
        let mut phenotype = None;
        let mut careers = None;
        let mut long_state = None;
        if dec.remaining() > 0 {
            let version = dec.read_u8()?;
            if version == 0 {
                // Preserve strict trailing-byte rejection for unknown padding.
                return Err(ProtocolError::TrailingBytes(dec.remaining() + 1));
            }
            match version {
                1 => combat = Some(SchedulerCombatV2::decode_from(&mut dec)?),
                2 => {
                    let has_combat = match dec.read_u8()? {
                        0 => false,
                        1 => true,
                        _ => {
                            return Err(ProtocolError::InvalidPayload(
                                "v2 scheduler extension 2 combat flag must be 0 or 1".to_owned(),
                            ));
                        }
                    };
                    if has_combat {
                        combat = Some(SchedulerCombatV2::decode_from(&mut dec)?);
                    }
                    surface = Some(SchedulerSurfaceV2::decode_from(&mut dec)?);
                }
                3 => {
                    let read_flag =
                        |dec: &mut Decoder<'_>, label: &str| -> Result<bool, ProtocolError> {
                            match dec.read_u8()? {
                                0 => Ok(false),
                                1 => Ok(true),
                                _ => Err(ProtocolError::InvalidPayload(format!(
                                    "v2 scheduler extension 3 {label} flag must be 0 or 1"
                                ))),
                            }
                        };
                    if read_flag(&mut dec, "combat")? {
                        combat = Some(SchedulerCombatV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "surface")? {
                        surface = Some(SchedulerSurfaceV2::decode_from(&mut dec)?);
                    }
                    transmission = Some(SchedulerTransmissionV2::decode_from(&mut dec)?);
                }
                4 => {
                    let read_flag =
                        |dec: &mut Decoder<'_>, label: &str| -> Result<bool, ProtocolError> {
                            match dec.read_u8()? {
                                0 => Ok(false),
                                1 => Ok(true),
                                _ => Err(ProtocolError::InvalidPayload(format!(
                                    "v2 scheduler extension 4 {label} flag must be 0 or 1"
                                ))),
                            }
                        };
                    if read_flag(&mut dec, "combat")? {
                        combat = Some(SchedulerCombatV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "surface")? {
                        surface = Some(SchedulerSurfaceV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "transmission")? {
                        transmission = Some(SchedulerTransmissionV2::decode_from(&mut dec)?);
                    }
                    abiotic = Some(SchedulerAbioticV2::decode_from(&mut dec)?);
                }
                5 => {
                    let read_flag =
                        |dec: &mut Decoder<'_>, label: &str| -> Result<bool, ProtocolError> {
                            match dec.read_u8()? {
                                0 => Ok(false),
                                1 => Ok(true),
                                _ => Err(ProtocolError::InvalidPayload(format!(
                                    "v2 scheduler extension 5 {label} flag must be 0 or 1"
                                ))),
                            }
                        };
                    if read_flag(&mut dec, "combat")? {
                        combat = Some(SchedulerCombatV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "surface")? {
                        surface = Some(SchedulerSurfaceV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "transmission")? {
                        transmission = Some(SchedulerTransmissionV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "abiotic")? {
                        abiotic = Some(SchedulerAbioticV2::decode_from(&mut dec)?);
                    }
                    mutation = Some(SchedulerMutationV2::decode_from(&mut dec)?);
                }
                6 => {
                    let read_flag =
                        |dec: &mut Decoder<'_>, label: &str| -> Result<bool, ProtocolError> {
                            match dec.read_u8()? {
                                0 => Ok(false),
                                1 => Ok(true),
                                _ => Err(ProtocolError::InvalidPayload(format!(
                                    "v2 scheduler extension 6 {label} flag must be 0 or 1"
                                ))),
                            }
                        };
                    if read_flag(&mut dec, "combat")? {
                        combat = Some(SchedulerCombatV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "surface")? {
                        surface = Some(SchedulerSurfaceV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "transmission")? {
                        transmission = Some(SchedulerTransmissionV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "abiotic")? {
                        abiotic = Some(SchedulerAbioticV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "mutation")? {
                        mutation = Some(SchedulerMutationV2::decode_from(&mut dec)?);
                    }
                    conjugation = Some(SchedulerConjugationV2::decode_from(&mut dec)?);
                }
                7 => {
                    let read_flag =
                        |dec: &mut Decoder<'_>, label: &str| -> Result<bool, ProtocolError> {
                            match dec.read_u8()? {
                                0 => Ok(false),
                                1 => Ok(true),
                                _ => Err(ProtocolError::InvalidPayload(format!(
                                    "v2 scheduler extension 7 {label} flag must be 0 or 1"
                                ))),
                            }
                        };
                    if read_flag(&mut dec, "combat")? {
                        combat = Some(SchedulerCombatV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "surface")? {
                        surface = Some(SchedulerSurfaceV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "transmission")? {
                        transmission = Some(SchedulerTransmissionV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "abiotic")? {
                        abiotic = Some(SchedulerAbioticV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "mutation")? {
                        mutation = Some(SchedulerMutationV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "conjugation")? {
                        conjugation = Some(SchedulerConjugationV2::decode_from(&mut dec)?);
                    }
                    differentiation = Some(SchedulerDifferentiationV2::decode_from(&mut dec)?);
                }
                8 => {
                    let read_flag =
                        |dec: &mut Decoder<'_>, label: &str| -> Result<bool, ProtocolError> {
                            match dec.read_u8()? {
                                0 => Ok(false),
                                1 => Ok(true),
                                _ => Err(ProtocolError::InvalidPayload(format!(
                                    "v2 scheduler extension 8 {label} flag must be 0 or 1"
                                ))),
                            }
                        };
                    if read_flag(&mut dec, "combat")? {
                        combat = Some(SchedulerCombatV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "surface")? {
                        surface = Some(SchedulerSurfaceV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "transmission")? {
                        transmission = Some(SchedulerTransmissionV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "abiotic")? {
                        abiotic = Some(SchedulerAbioticV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "mutation")? {
                        mutation = Some(SchedulerMutationV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "conjugation")? {
                        conjugation = Some(SchedulerConjugationV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "differentiation")? {
                        differentiation = Some(SchedulerDifferentiationV2::decode_from(&mut dec)?);
                    }
                    action_state = Some(SchedulerActionStateV2::decode_from(&mut dec)?);
                }
                11 => {
                    let read_flag =
                        |dec: &mut Decoder<'_>, label: &str| -> Result<bool, ProtocolError> {
                            match dec.read_u8()? {
                                0 => Ok(false),
                                1 => Ok(true),
                                _ => Err(ProtocolError::InvalidPayload(format!(
                                    "v2 scheduler extension 11 {label} flag must be 0 or 1"
                                ))),
                            }
                        };
                    if read_flag(&mut dec, "combat")? {
                        combat = Some(SchedulerCombatV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "surface")? {
                        surface = Some(SchedulerSurfaceV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "transmission")? {
                        transmission = Some(SchedulerTransmissionV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "abiotic")? {
                        abiotic = Some(SchedulerAbioticV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "mutation")? {
                        mutation = Some(SchedulerMutationV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "conjugation")? {
                        conjugation = Some(SchedulerConjugationV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "differentiation")? {
                        differentiation = Some(SchedulerDifferentiationV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "action_state")? {
                        action_state = Some(SchedulerActionStateV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "phenotype")? {
                        phenotype = Some(SchedulerPhenotypeV2::decode_from_extended(&mut dec)?);
                    }
                    if dec.read_bool()? {
                        careers = Some(crate::career::CareerSnapshotV1::decode_from(&mut dec)?);
                    }
                }
                12 | 13 if version == 12 || paged => {
                    let read_flag =
                        |dec: &mut Decoder<'_>, label: &str| -> Result<bool, ProtocolError> {
                            match dec.read_u8()? {
                                0 => Ok(false),
                                1 => Ok(true),
                                _ => Err(ProtocolError::InvalidPayload(format!(
                                    "v2 scheduler extension {version} {label} flag must be 0 or 1"
                                ))),
                            }
                        };
                    if read_flag(&mut dec, "combat")? {
                        combat = Some(SchedulerCombatV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "surface")? {
                        surface = Some(SchedulerSurfaceV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "transmission")? {
                        transmission = Some(SchedulerTransmissionV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "abiotic")? {
                        abiotic = Some(SchedulerAbioticV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "mutation")? {
                        mutation = Some(SchedulerMutationV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "conjugation")? {
                        conjugation = Some(SchedulerConjugationV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "differentiation")? {
                        differentiation = Some(SchedulerDifferentiationV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "action_state")? {
                        action_state = Some(SchedulerActionStateV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "phenotype")? {
                        let extended = dec.read_bool()?;
                        phenotype = Some(if extended {
                            SchedulerPhenotypeV2::decode_from_extended(&mut dec)?
                        } else {
                            SchedulerPhenotypeV2::decode_from(&mut dec)?
                        });
                    }
                    if dec.read_bool()? {
                        careers = Some(crate::career::CareerSnapshotV1::decode_from(&mut dec)?);
                    }
                    let limit = if version == 13 {
                        MAX_INSTRUCTION_HISTORY
                    } else {
                        V2_MAX_CELLS
                    };
                    let state = SchedulerLongStateV2::decode_from(&mut dec, limit)?;
                    if version == 13 && state.cell_instructions.len() <= V2_MAX_CELLS {
                        return Err(ProtocolError::InvalidPayload(
                            "short history in scheduler extension 13".into(),
                        ));
                    }
                    long_state = Some(state);
                }
                version @ (9 | 10) => {
                    let read_flag =
                        |dec: &mut Decoder<'_>, label: &str| -> Result<bool, ProtocolError> {
                            match dec.read_u8()? {
                                0 => Ok(false),
                                1 => Ok(true),
                                _ => Err(ProtocolError::InvalidPayload(format!(
                                    "v2 scheduler extension 9 {label} flag must be 0 or 1"
                                ))),
                            }
                        };
                    if read_flag(&mut dec, "combat")? {
                        combat = Some(SchedulerCombatV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "surface")? {
                        surface = Some(SchedulerSurfaceV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "transmission")? {
                        transmission = Some(SchedulerTransmissionV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "abiotic")? {
                        abiotic = Some(SchedulerAbioticV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "mutation")? {
                        mutation = Some(SchedulerMutationV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "conjugation")? {
                        conjugation = Some(SchedulerConjugationV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "differentiation")? {
                        differentiation = Some(SchedulerDifferentiationV2::decode_from(&mut dec)?);
                    }
                    if read_flag(&mut dec, "action_state")? {
                        action_state = Some(SchedulerActionStateV2::decode_from(&mut dec)?);
                    }
                    if version == 9 || dec.read_bool()? {
                        phenotype = Some(SchedulerPhenotypeV2::decode_from(&mut dec)?);
                    }
                    if version == 10 {
                        careers = Some(crate::career::CareerSnapshotV1::decode_from(&mut dec)?);
                    }
                }
                other => {
                    return Err(ProtocolError::InvalidPayload(format!(
                        "unsupported v2 scheduler extension version {other}"
                    )));
                }
            }
        }
        dec.finish()?;
        let value = Self {
            tick,
            sim_time_q32_32,
            sim_state_hash,
            counters,
            initial_matter_raw,
            initial_energy_pool_raw,
            heat_raw,
            external_energy_input_raw,
            matter_decay_sink_raw,
            pending_metabolic,
            divide_requests,
            obstructions,
            headings,
            pending_attach,
            pending_hgt,
            combat,
            surface,
            transmission,
            abiotic,
            mutation,
            conjugation,
            differentiation,
            action_state,
            phenotype,
            careers,
            long_state,
        };
        value.validate()?;
        Ok(value)
    }
}
