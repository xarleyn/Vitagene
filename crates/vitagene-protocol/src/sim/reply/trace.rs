use super::*;

/// One VM register delta inside a trace entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceRegisterDeltaV1 {
    pub register_index: u8,
    pub before_q16_16: i32,
    pub after_q16_16: i32,
}

/// One VM memory write delta inside a trace entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceMemoryDeltaV1 {
    pub address: u32,
    pub before_raw: u32,
    pub after_raw: u32,
}

/// One traced GeneVM instruction execution record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceEntryV1 {
    pub sequence: u64,
    pub tick: u64,
    pub cell_id: u64,
    pub genome: GenomeRefV1,
    pub gene_index: u16,
    pub ip_before: u32,
    pub instruction_word: u32,
    pub flags_before: u8,
    pub flags_after: u8,
    pub fuel_before: u32,
    pub fuel_after: u32,
    pub energy_before_q16_16: i32,
    pub energy_after_q16_16: i32,
    pub register_deltas: Vec<TraceRegisterDeltaV1>,
    pub memory_deltas: Vec<TraceMemoryDeltaV1>,
    pub intent: Option<u16>,
    pub fault: Option<u16>,
}

impl TraceEntryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.register_deltas.len() > SIM_MAX_TRACE_REGISTER_DELTAS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace.register_deltas",
                actual: self.register_deltas.len() as u64,
                limit: SIM_MAX_TRACE_REGISTER_DELTAS as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.register_deltas,
            |d| d.register_index,
            "trace.register_deltas",
        )?;
        if self.memory_deltas.len() > SIM_MAX_TRACE_MEMORY_DELTAS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace.memory_deltas",
                actual: self.memory_deltas.len() as u64,
                limit: SIM_MAX_TRACE_MEMORY_DELTAS as u64,
            });
        }
        validate_strictly_sorted_by(&self.memory_deltas, |d| d.address, "trace.memory_deltas")?;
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
        enc.write_u32(self.instruction_word);
        enc.write_u8(self.flags_before);
        enc.write_u8(self.flags_after);
        enc.write_u32(self.fuel_before);
        enc.write_u32(self.fuel_after);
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
        write_option_u16(enc, self.intent);
        write_option_u16(enc, self.fault);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let sequence = dec.read_u64()?;
        let tick = dec.read_u64()?;
        let cell_id = dec.read_u64()?;
        let genome = GenomeRefV1::decode_from(dec)?;
        let gene_index = dec.read_u16()?;
        let ip_before = dec.read_u32()?;
        let instruction_word = dec.read_u32()?;
        let flags_before = dec.read_u8()?;
        let flags_after = dec.read_u8()?;
        let fuel_before = dec.read_u32()?;
        let fuel_after = dec.read_u32()?;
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
        let intent = read_option_u16(dec)?;
        let fault = read_option_u16(dec)?;
        let value = Self {
            sequence,
            tick,
            cell_id,
            genome,
            gene_index,
            ip_before,
            instruction_word,
            flags_before,
            flags_after,
            fuel_before,
            fuel_after,
            energy_before_q16_16,
            energy_after_q16_16,
            register_deltas,
            memory_deltas,
            intent,
            fault,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `GetTrace` result page bound to a subscription and gateway epoch/branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TracePageV1 {
    pub subscription_id: SubscriptionId,
    pub world_epoch: u64,
    pub branch_id: BranchId,
    pub capacity: u32,
    pub dropped_count: u64,
    pub entries: Vec<TraceEntryV1>,
    pub next_cursor: Option<Vec<u8>>,
}

impl TracePageV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_TRACE_RING_CAPACITY).contains(&self.capacity) {
            return Err(ProtocolError::InvalidPayload(format!(
                "trace capacity {} out of range 1..={SIM_MAX_TRACE_RING_CAPACITY}",
                self.capacity
            )));
        }
        if self.entries.len() > SIM_MAX_PAGE_LIMIT as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace.entries",
                actual: self.entries.len() as u64,
                limit: SIM_MAX_PAGE_LIMIT as u64,
            });
        }
        validate_strictly_sorted_by(&self.entries, |e| e.sequence, "trace.entries")?;
        for entry in &self.entries {
            entry.validate()?;
        }
        validate_optional_cursor(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
        Ok(())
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
            SIM_MAX_PAGE_LIMIT as usize,
            "trace.entries",
        )?;
        for entry in &self.entries {
            entry.encode_into(enc)?;
        }
        write_option_bytes(
            enc,
            self.next_cursor.as_deref(),
            SIM_MAX_CURSOR_BYTES,
            "next_cursor",
        )
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let subscription_id = SubscriptionId(dec.read_u64()?);
        let world_epoch = dec.read_u64()?;
        let branch_id = read_branch_id(dec)?;
        let capacity = dec.read_u32()?;
        let dropped_count = dec.read_u64()?;
        let count = dec.read_count_u32(SIM_MAX_PAGE_LIMIT as usize, "trace.entries")?;
        let min_bytes = count
            .checked_mul(98)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(min_bytes)?;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            entries.push(TraceEntryV1::decode_from(dec)?);
        }
        let next_cursor = read_option_bytes(dec, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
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
