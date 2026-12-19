use super::*;

// ---------------------------------------------------------------------------
// Result DTOs: GetTraceV2
// ---------------------------------------------------------------------------

/// Full typed `ActionIntent` payload carried by [`TraceEntryV2`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionIntentPayloadV1 {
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

fn validate_channel_index(value: u8, field: &'static str) -> Result<(), ProtocolError> {
    if value >= 16 {
        return Err(ProtocolError::InvalidPayload(format!(
            "{field} index {value} out of range 0..16"
        )));
    }
    Ok(())
}

fn validate_gene_index(value: u16, field: &'static str) -> Result<(), ProtocolError> {
    if usize::from(value) >= SIM_V2_QUERY_MAX_GENES {
        return Err(ProtocolError::InvalidPayload(format!(
            "{field} index {value} out of range 0..{SIM_V2_QUERY_MAX_GENES}"
        )));
    }
    Ok(())
}

impl ActionIntentPayloadV1 {
    pub const fn kind(&self) -> SimV2IntentKind {
        match self {
            Self::Move { .. } => SimV2IntentKind::Move,
            Self::Rotate { .. } => SimV2IntentKind::Rotate,
            Self::Thrust { .. } => SimV2IntentKind::Thrust,
            Self::Absorb { .. } => SimV2IntentKind::Absorb,
            Self::Synthesize { .. } => SimV2IntentKind::Synthesize,
            Self::Convert { .. } => SimV2IntentKind::Convert,
            Self::Emit { .. } => SimV2IntentKind::Emit,
            Self::Receive { .. } => SimV2IntentKind::Receive,
            Self::Attach { .. } => SimV2IntentKind::Attach,
            Self::Detach { .. } => SimV2IntentKind::Detach,
            Self::Transfer { .. } => SimV2IntentKind::Transfer,
            Self::Replicate => SimV2IntentKind::Replicate,
            Self::Divide => SimV2IntentKind::Divide,
            Self::Express { .. } => SimV2IntentKind::Express,
            Self::Silence { .. } => SimV2IntentKind::Silence,
            Self::Repair { .. } => SimV2IntentKind::Repair,
            Self::Reinforce { .. } => SimV2IntentKind::Reinforce,
            Self::Digest { .. } => SimV2IntentKind::Digest,
            Self::Puncture { .. } => SimV2IntentKind::Puncture,
            Self::Exchange { .. } => SimV2IntentKind::Exchange,
            Self::Integrate { .. } => SimV2IntentKind::Integrate,
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::Absorb { channel, .. } => validate_channel_index(*channel, "intent.channel"),
            Self::Synthesize { product, .. } => validate_channel_index(*product, "intent.product"),
            Self::Convert { from, to, .. } => {
                validate_channel_index(*from, "intent.from")?;
                validate_channel_index(*to, "intent.to")
            }
            Self::Emit { channel, .. } => validate_channel_index(*channel, "intent.channel"),
            Self::Receive { slot } => validate_channel_index(*slot, "intent.slot"),
            Self::Transfer { substance, .. } => {
                validate_channel_index(*substance, "intent.substance")
            }
            Self::Express { gene } => validate_gene_index(*gene, "intent.gene"),
            Self::Silence { gene } => validate_gene_index(*gene, "intent.gene"),
            Self::Integrate { locus } => validate_gene_index(*locus, "intent.locus"),
            _ => Ok(()),
        }
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.kind().as_u16());
        match self {
            Self::Move { heading, distance } => {
                enc.write_i32(*heading);
                enc.write_i32(*distance);
            }
            Self::Rotate { delta } => enc.write_i32(*delta),
            Self::Thrust { force } => enc.write_i32(*force),
            Self::Absorb { channel, amount } => {
                enc.write_u8(*channel);
                enc.write_i32(*amount);
            }
            Self::Synthesize { product, amount } => {
                enc.write_u8(*product);
                enc.write_i32(*amount);
            }
            Self::Convert { from, to, amount } => {
                enc.write_u8(*from);
                enc.write_u8(*to);
                enc.write_i32(*amount);
            }
            Self::Emit { channel, strength } => {
                enc.write_u8(*channel);
                enc.write_i32(*strength);
            }
            Self::Receive { slot } => enc.write_u8(*slot),
            Self::Attach { target } => enc.write_i32(*target),
            Self::Detach { target } => enc.write_i32(*target),
            Self::Transfer {
                substance,
                amount,
                target,
            } => {
                enc.write_u8(*substance);
                enc.write_i32(*amount);
                enc.write_i32(*target);
            }
            Self::Replicate | Self::Divide => {}
            Self::Express { gene } => enc.write_u16(*gene),
            Self::Silence { gene } => enc.write_u16(*gene),
            Self::Repair { amount } => enc.write_i32(*amount),
            Self::Reinforce { amount } => enc.write_i32(*amount),
            Self::Digest { target, amount } => {
                enc.write_i32(*target);
                enc.write_i32(*amount);
            }
            Self::Puncture { target } => enc.write_i32(*target),
            Self::Exchange { partner } => enc.write_i32(*partner),
            Self::Integrate { locus } => enc.write_u16(*locus),
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let kind = SimV2IntentKind::from_u16(dec.read_u16()?)?;
        let intent = match kind {
            SimV2IntentKind::Move => Self::Move {
                heading: dec.read_i32()?,
                distance: dec.read_i32()?,
            },
            SimV2IntentKind::Rotate => Self::Rotate {
                delta: dec.read_i32()?,
            },
            SimV2IntentKind::Thrust => Self::Thrust {
                force: dec.read_i32()?,
            },
            SimV2IntentKind::Absorb => Self::Absorb {
                channel: dec.read_u8()?,
                amount: dec.read_i32()?,
            },
            SimV2IntentKind::Synthesize => Self::Synthesize {
                product: dec.read_u8()?,
                amount: dec.read_i32()?,
            },
            SimV2IntentKind::Convert => Self::Convert {
                from: dec.read_u8()?,
                to: dec.read_u8()?,
                amount: dec.read_i32()?,
            },
            SimV2IntentKind::Emit => Self::Emit {
                channel: dec.read_u8()?,
                strength: dec.read_i32()?,
            },
            SimV2IntentKind::Receive => Self::Receive {
                slot: dec.read_u8()?,
            },
            SimV2IntentKind::Attach => Self::Attach {
                target: dec.read_i32()?,
            },
            SimV2IntentKind::Detach => Self::Detach {
                target: dec.read_i32()?,
            },
            SimV2IntentKind::Transfer => Self::Transfer {
                substance: dec.read_u8()?,
                amount: dec.read_i32()?,
                target: dec.read_i32()?,
            },
            SimV2IntentKind::Replicate => Self::Replicate,
            SimV2IntentKind::Divide => Self::Divide,
            SimV2IntentKind::Express => Self::Express {
                gene: dec.read_u16()?,
            },
            SimV2IntentKind::Silence => Self::Silence {
                gene: dec.read_u16()?,
            },
            SimV2IntentKind::Repair => Self::Repair {
                amount: dec.read_i32()?,
            },
            SimV2IntentKind::Reinforce => Self::Reinforce {
                amount: dec.read_i32()?,
            },
            SimV2IntentKind::Digest => Self::Digest {
                target: dec.read_i32()?,
                amount: dec.read_i32()?,
            },
            SimV2IntentKind::Puncture => Self::Puncture {
                target: dec.read_i32()?,
            },
            SimV2IntentKind::Exchange => Self::Exchange {
                partner: dec.read_i32()?,
            },
            SimV2IntentKind::Integrate => Self::Integrate {
                locus: dec.read_u16()?,
            },
        };
        intent.validate()?;
        Ok(intent)
    }
}

/// One traced GeneVM instruction execution record with v1 gaps filled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceEntryV2 {
    pub sequence: u64,
    pub tick: u64,
    pub cell_id: u64,
    pub genome: GenomeRefV1,
    pub gene_index: u16,
    pub ip_before: u32,
    pub ip_after: u32,
    pub instruction_word: u32,
    pub flags_before: u8,
    pub flags_after: u8,
    pub fuel_before: u32,
    pub fuel_after: u32,
    pub budget_before: u32,
    pub budget_after: u32,
    pub energy_before_q16_16: i32,
    pub energy_after_q16_16: i32,
    pub register_deltas: Vec<TraceRegisterDeltaV1>,
    pub memory_deltas: Vec<TraceMemoryDeltaV1>,
    pub intent: Option<ActionIntentPayloadV1>,
    pub fault: Option<SimV2VmFault>,
    pub promoter_reason: SimV2PromoterReason,
    pub hit_count: u32,
}

impl TraceEntryV2 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.flags_before & !SIM_V2_QUERY_FLAG_MASK != 0
            || self.flags_after & !SIM_V2_QUERY_FLAG_MASK != 0
        {
            return Err(ProtocolError::InvalidPayload(
                "trace flags contain reserved bits".to_owned(),
            ));
        }
        if self.register_deltas.len() > SIM_MAX_TRACE_REGISTER_DELTAS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace.register_deltas",
                actual: self.register_deltas.len() as u64,
                limit: SIM_MAX_TRACE_REGISTER_DELTAS as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.register_deltas,
            |delta| delta.register_index,
            "trace.register_deltas",
        )?;
        for delta in &self.register_deltas {
            if usize::from(delta.register_index) >= SIM_V2_QUERY_REGISTER_COUNT {
                return Err(ProtocolError::InvalidPayload(format!(
                    "trace register index {} out of range 0..16",
                    delta.register_index
                )));
            }
        }
        if self.memory_deltas.len() > SIM_MAX_TRACE_MEMORY_DELTAS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace.memory_deltas",
                actual: self.memory_deltas.len() as u64,
                limit: SIM_MAX_TRACE_MEMORY_DELTAS as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.memory_deltas,
            |delta| delta.address,
            "trace.memory_deltas",
        )?;
        if let Some(intent) = &self.intent {
            intent.validate()?;
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.sequence);
        enc.write_u64(self.tick);
        enc.write_u64(self.cell_id);
        self.genome.encode_into(enc);
        enc.write_u16(self.gene_index);
        enc.write_u32(self.ip_before);
        enc.write_u32(self.ip_after);
        enc.write_u32(self.instruction_word);
        enc.write_u8(self.flags_before);
        enc.write_u8(self.flags_after);
        enc.write_u32(self.fuel_before);
        enc.write_u32(self.fuel_after);
        enc.write_u32(self.budget_before);
        enc.write_u32(self.budget_after);
        enc.write_i32(self.energy_before_q16_16);
        enc.write_i32(self.energy_after_q16_16);
        enc.write_count_u32(
            self.register_deltas.len(),
            SIM_MAX_TRACE_REGISTER_DELTAS,
            "trace.register_deltas",
        )?;
        for delta in &self.register_deltas {
            enc.write_u8(delta.register_index);
            enc.write_i32(delta.before_q16_16);
            enc.write_i32(delta.after_q16_16);
        }
        enc.write_count_u32(
            self.memory_deltas.len(),
            SIM_MAX_TRACE_MEMORY_DELTAS,
            "trace.memory_deltas",
        )?;
        for delta in &self.memory_deltas {
            enc.write_u32(delta.address);
            enc.write_u32(delta.before_raw);
            enc.write_u32(delta.after_raw);
        }
        match &self.intent {
            Some(intent) => {
                enc.write_option_tag(true);
                intent.encode_into(enc)?;
            }
            None => enc.write_option_tag(false),
        }
        write_option_u16_enum(enc, self.fault);
        enc.write_u16(self.promoter_reason.as_u16());
        enc.write_u32(self.hit_count);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let sequence = dec.read_u64()?;
        let tick = dec.read_u64()?;
        let cell_id = dec.read_u64()?;
        let genome = GenomeRefV1::decode_from(dec)?;
        let gene_index = dec.read_u16()?;
        let ip_before = dec.read_u32()?;
        let ip_after = dec.read_u32()?;
        let instruction_word = dec.read_u32()?;
        let flags_before = dec.read_u8()?;
        let flags_after = dec.read_u8()?;
        let fuel_before = dec.read_u32()?;
        let fuel_after = dec.read_u32()?;
        let budget_before = dec.read_u32()?;
        let budget_after = dec.read_u32()?;
        let energy_before_q16_16 = dec.read_i32()?;
        let energy_after_q16_16 = dec.read_i32()?;
        let register_count =
            dec.read_count_u32(SIM_MAX_TRACE_REGISTER_DELTAS, "trace.register_deltas")?;
        dec.ensure_remaining(register_count.saturating_mul(9))?;
        let mut register_deltas = Vec::with_capacity(register_count);
        for _ in 0..register_count {
            register_deltas.push(TraceRegisterDeltaV1 {
                register_index: dec.read_u8()?,
                before_q16_16: dec.read_i32()?,
                after_q16_16: dec.read_i32()?,
            });
        }
        let memory_count =
            dec.read_count_u32(SIM_MAX_TRACE_MEMORY_DELTAS, "trace.memory_deltas")?;
        dec.ensure_remaining(memory_count.saturating_mul(12))?;
        let mut memory_deltas = Vec::with_capacity(memory_count);
        for _ in 0..memory_count {
            memory_deltas.push(TraceMemoryDeltaV1 {
                address: dec.read_u32()?,
                before_raw: dec.read_u32()?,
                after_raw: dec.read_u32()?,
            });
        }
        let intent = if dec.read_option_tag()? {
            Some(ActionIntentPayloadV1::decode_from(dec)?)
        } else {
            None
        };
        let fault = read_option_u16(dec)?
            .map(SimV2VmFault::from_u16)
            .transpose()?;
        let promoter_reason = SimV2PromoterReason::from_u16(dec.read_u16()?)?;
        let hit_count = dec.read_u32()?;
        let value = Self {
            sequence,
            tick,
            cell_id,
            genome,
            gene_index,
            ip_before,
            ip_after,
            instruction_word,
            flags_before,
            flags_after,
            fuel_before,
            fuel_after,
            budget_before,
            budget_after,
            energy_before_q16_16,
            energy_after_q16_16,
            register_deltas,
            memory_deltas,
            intent,
            fault,
            promoter_reason,
            hit_count,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `GetTraceV2` result page bound to a subscription and gateway epoch/branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TracePageV2 {
    pub subscription_id: SubscriptionId,
    pub world_epoch: u64,
    pub branch_id: BranchId,
    pub capacity: u32,
    pub dropped_count: u64,
    pub entries: Vec<TraceEntryV2>,
    pub next_cursor: Option<Vec<u8>>,
}

impl TracePageV2 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_TRACE_RING_CAPACITY).contains(&self.capacity) {
            return Err(ProtocolError::InvalidPayload(format!(
                "trace capacity {} out of range 1..={SIM_MAX_TRACE_RING_CAPACITY}",
                self.capacity
            )));
        }
        if self.entries.len() > crate::sim::SIM_MAX_PAGE_LIMIT as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace.entries",
                actual: self.entries.len() as u64,
                limit: crate::sim::SIM_MAX_PAGE_LIMIT as u64,
            });
        }
        validate_strictly_sorted_by(&self.entries, |entry| entry.sequence, "trace.entries")?;
        for entry in &self.entries {
            entry.validate()?;
        }
        validate_optional_non_empty_bytes(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.subscription_id.as_u64());
        enc.write_u64(self.world_epoch);
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u32(self.capacity);
        enc.write_u64(self.dropped_count);
        enc.write_count_u32(
            self.entries.len(),
            crate::sim::SIM_MAX_PAGE_LIMIT as usize,
            "trace.entries",
        )?;
        for entry in &self.entries {
            entry.encode_into(enc)?;
        }
        write_option_cursor(enc, &self.next_cursor)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let subscription_id = SubscriptionId(dec.read_u64()?);
        let world_epoch = dec.read_u64()?;
        let branch_id = read_branch_id(dec)?;
        let capacity = dec.read_u32()?;
        let dropped_count = dec.read_u64()?;
        let count = dec.read_count_u32(crate::sim::SIM_MAX_PAGE_LIMIT as usize, "trace.entries")?;
        checked_ensure_remaining(dec, count, 116)?;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            entries.push(TraceEntryV2::decode_from(dec)?);
        }
        let next_cursor = read_option_cursor(dec)?;
        let value = Self {
            subscription_id,
            world_epoch,
            branch_id,
            capacity,
            dropped_count,
            entries,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}
