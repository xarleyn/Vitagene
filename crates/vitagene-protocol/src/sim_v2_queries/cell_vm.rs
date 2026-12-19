use super::*;

// ---------------------------------------------------------------------------
// Result DTOs: GetCellVm
// ---------------------------------------------------------------------------

/// Derived GeneVM state snapshot for one cell (`GetCellVm` result).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellVmViewV1 {
    pub snapshot: SnapshotRefV1,
    pub cell_id: u64,
    pub vm_tick: u64,
    pub ip: u32,
    pub active_gene: Option<u16>,
    pub halted: bool,
    pub stop_reason: Option<SimV2StopReason>,
    pub flags: u8,
    pub registers: Vec<i32>,
    pub memory: Vec<u8>,
    pub fuel_q16_16: u32,
    pub faults: u32,
    pub last_fault: Option<SimV2VmFault>,
    pub gene_count: u16,
    pub gene_states: Vec<SimV2GeneState>,
    pub promoter_reasons: Vec<SimV2PromoterReason>,
    pub epigenome: Vec<u8>,
}

impl CellVmViewV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.flags & !SIM_V2_QUERY_FLAG_MASK != 0 {
            return Err(ProtocolError::InvalidPayload(format!(
                "cell vm flags contain reserved bits: 0x{:02x}",
                self.flags
            )));
        }
        check_fixed_slice_len(
            &self.registers,
            SIM_V2_QUERY_REGISTER_COUNT,
            "cell_vm.registers",
        )?;
        check_fixed_slice_len(&self.memory, SIM_V2_QUERY_MEMORY_BYTES, "cell_vm.memory")?;
        let gene_count = usize::from(self.gene_count);
        if gene_count > SIM_V2_QUERY_MAX_GENES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "cell_vm.gene_count",
                actual: gene_count as u64,
                limit: SIM_V2_QUERY_MAX_GENES as u64,
            });
        }
        if let Some(gene) = self.active_gene
            && usize::from(gene) >= gene_count
        {
            return Err(ProtocolError::InvalidPayload(format!(
                "active_gene {gene} out of range for gene_count {gene_count}"
            )));
        }
        check_fixed_slice_len(&self.gene_states, gene_count, "cell_vm.gene_states")?;
        check_fixed_slice_len(
            &self.promoter_reasons,
            gene_count,
            "cell_vm.promoter_reasons",
        )?;
        let expected_epigenome = gene_count.div_ceil(8);
        check_fixed_slice_len(&self.epigenome, expected_epigenome, "cell_vm.epigenome")?;
        if let Some(&last) = self.epigenome.last() {
            let used_bits = gene_count % 8;
            if used_bits != 0 {
                let unused_mask = 0xFFu8 << used_bits;
                if last & unused_mask != 0 {
                    return Err(ProtocolError::InvalidPayload(
                        "cell_vm.epigenome has non-zero unused trailing bits".to_owned(),
                    ));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u64(self.cell_id);
        enc.write_u64(self.vm_tick);
        enc.write_u32(self.ip);
        write_option_u16_enum(enc, self.active_gene);
        enc.write_bool(self.halted);
        write_option_u16_enum(enc, self.stop_reason);
        enc.write_u8(self.flags);
        check_fixed_slice_len(
            &self.registers,
            SIM_V2_QUERY_REGISTER_COUNT,
            "cell_vm.registers",
        )?;
        for &value in &self.registers {
            enc.write_i32(value);
        }
        enc.write_len_bytes_u32(&self.memory, SIM_V2_QUERY_MEMORY_BYTES, "cell_vm.memory")?;
        enc.write_u32(self.fuel_q16_16);
        enc.write_u32(self.faults);
        write_option_u16_enum(enc, self.last_fault);
        enc.write_u16(self.gene_count);
        enc.write_count_u32(
            self.gene_states.len(),
            SIM_V2_QUERY_MAX_GENES,
            "cell_vm.gene_states",
        )?;
        for state in &self.gene_states {
            enc.write_u16(state.as_u16());
        }
        enc.write_count_u32(
            self.promoter_reasons.len(),
            SIM_V2_QUERY_MAX_GENES,
            "cell_vm.promoter_reasons",
        )?;
        for reason in &self.promoter_reasons {
            enc.write_u16(reason.as_u16());
        }
        enc.write_len_bytes_u32(
            &self.epigenome,
            SIM_V2_QUERY_MAX_EPIGENOME_BYTES,
            "cell_vm.epigenome",
        )
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let cell_id = dec.read_u64()?;
        let vm_tick = dec.read_u64()?;
        let ip = dec.read_u32()?;
        let active_gene = read_option_u16(dec)?;
        let halted = dec.read_bool()?;
        let stop_reason = read_option_u16(dec)?
            .map(SimV2StopReason::from_u16)
            .transpose()?;
        let flags = dec.read_u8()?;
        checked_ensure_remaining(dec, SIM_V2_QUERY_REGISTER_COUNT, 4)?;
        let mut registers = Vec::with_capacity(SIM_V2_QUERY_REGISTER_COUNT);
        for _ in 0..SIM_V2_QUERY_REGISTER_COUNT {
            registers.push(dec.read_i32()?);
        }
        let memory = dec
            .read_len_bytes_u32(SIM_V2_QUERY_MEMORY_BYTES, "cell_vm.memory")?
            .to_vec();
        let fuel_q16_16 = dec.read_u32()?;
        let faults = dec.read_u32()?;
        let last_fault = read_option_u16(dec)?
            .map(SimV2VmFault::from_u16)
            .transpose()?;
        let gene_count = dec.read_u16()?;
        let state_count = dec.read_count_u32(SIM_V2_QUERY_MAX_GENES, "cell_vm.gene_states")?;
        checked_ensure_remaining(dec, state_count, 2)?;
        let mut gene_states = Vec::with_capacity(state_count);
        for _ in 0..state_count {
            gene_states.push(SimV2GeneState::from_u16(dec.read_u16()?)?);
        }
        let reason_count =
            dec.read_count_u32(SIM_V2_QUERY_MAX_GENES, "cell_vm.promoter_reasons")?;
        checked_ensure_remaining(dec, reason_count, 2)?;
        let mut promoter_reasons = Vec::with_capacity(reason_count);
        for _ in 0..reason_count {
            promoter_reasons.push(SimV2PromoterReason::from_u16(dec.read_u16()?)?);
        }
        let epigenome = dec
            .read_len_bytes_u32(SIM_V2_QUERY_MAX_EPIGENOME_BYTES, "cell_vm.epigenome")?
            .to_vec();
        let value = Self {
            snapshot,
            cell_id,
            vm_tick,
            ip,
            active_gene,
            halted,
            stop_reason,
            flags,
            registers,
            memory,
            fuel_q16_16,
            faults,
            last_fault,
            gene_count,
            gene_states,
            promoter_reasons,
            epigenome,
        };
        value.validate()?;
        Ok(value)
    }
}
