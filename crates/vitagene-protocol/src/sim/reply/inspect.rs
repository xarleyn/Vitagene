use super::*;

/// `GetWorldSummary` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldSummaryV1 {
    pub snapshot: SnapshotRefV1,
    pub world_id: WorldId,
    pub state: SimState,
    pub cell_count: u64,
    pub bond_count: u64,
    pub genome_count: u64,
    pub median_birth_depth_q16_16: Option<i64>,
    pub max_birth_depth: u32,
}

impl WorldSummaryV1 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.snapshot.encode_into(enc)?;
        enc.write_raw(self.world_id.as_bytes());
        enc.write_u16(self.state.as_u16());
        enc.write_u64(self.cell_count);
        enc.write_u64(self.bond_count);
        enc.write_u64(self.genome_count);
        write_option_i64(enc, self.median_birth_depth_q16_16);
        enc.write_u32(self.max_birth_depth);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            world_id: read_world_id(dec)?,
            state: SimState::from_u16(dec.read_u16()?)?,
            cell_count: dec.read_u64()?,
            bond_count: dec.read_u64()?,
            genome_count: dec.read_u64()?,
            median_birth_depth_q16_16: read_option_i64(dec)?,
            max_birth_depth: dec.read_u32()?,
        })
    }
}

/// `GetCell` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellDetailsV1 {
    pub snapshot: SnapshotRefV1,
    pub cell_id: u64,
    pub genome: GenomeRefV1,
    pub x_q16_16: i32,
    pub y_q16_16: i32,
    pub vx_q16_16: i32,
    pub vy_q16_16: i32,
    pub orientation_q16_16: i32,
    pub radius_q16_16: i32,
    pub energy_q16_16: i32,
    pub integrity_q16_16: i32,
    pub phenotype_q16_16: i32,
    pub age_ticks: u64,
    pub birth_depth: u32,
    pub bond_ids: Vec<u64>,
}

impl CellDetailsV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.radius_q16_16 < 0 {
            return Err(ProtocolError::InvalidPayload(
                "cell radius must be non-negative".to_owned(),
            ));
        }
        if self.bond_ids.len() > SIM_MAX_CELL_BONDS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "cell.bond_ids",
                actual: self.bond_ids.len() as u64,
                limit: SIM_MAX_CELL_BONDS as u64,
            });
        }
        validate_strictly_sorted_by(&self.bond_ids, |id| *id, "cell.bond_ids")?;
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u64(self.cell_id);
        self.genome.encode_into(enc);
        enc.write_i32(self.x_q16_16);
        enc.write_i32(self.y_q16_16);
        enc.write_i32(self.vx_q16_16);
        enc.write_i32(self.vy_q16_16);
        enc.write_i32(self.orientation_q16_16);
        enc.write_i32(self.radius_q16_16);
        enc.write_i32(self.energy_q16_16);
        enc.write_i32(self.integrity_q16_16);
        enc.write_i32(self.phenotype_q16_16);
        enc.write_u64(self.age_ticks);
        enc.write_u32(self.birth_depth);
        enc.write_count_u32(self.bond_ids.len(), SIM_MAX_CELL_BONDS, "cell.bond_ids")?;
        for id in &self.bond_ids {
            enc.write_u64(*id);
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let cell_id = dec.read_u64()?;
        let genome = GenomeRefV1::decode_from(dec)?;
        let x_q16_16 = dec.read_i32()?;
        let y_q16_16 = dec.read_i32()?;
        let vx_q16_16 = dec.read_i32()?;
        let vy_q16_16 = dec.read_i32()?;
        let orientation_q16_16 = dec.read_i32()?;
        let radius_q16_16 = dec.read_i32()?;
        let energy_q16_16 = dec.read_i32()?;
        let integrity_q16_16 = dec.read_i32()?;
        let phenotype_q16_16 = dec.read_i32()?;
        let age_ticks = dec.read_u64()?;
        let birth_depth = dec.read_u32()?;
        let count = dec.read_count_u32(SIM_MAX_CELL_BONDS, "cell.bond_ids")?;
        dec.ensure_remaining(count.saturating_mul(8))?;
        let mut bond_ids = Vec::with_capacity(count);
        for _ in 0..count {
            bond_ids.push(dec.read_u64()?);
        }
        let value = Self {
            snapshot,
            cell_id,
            genome,
            x_q16_16,
            y_q16_16,
            vx_q16_16,
            vy_q16_16,
            orientation_q16_16,
            radius_q16_16,
            energy_q16_16,
            integrity_q16_16,
            phenotype_q16_16,
            age_ticks,
            birth_depth,
            bond_ids,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One cell entry in a `GetCells` page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellSummaryV1 {
    pub cell_id: u64,
    pub genome: GenomeRefV1,
    pub x_q16_16: i32,
    pub y_q16_16: i32,
    pub radius_q16_16: i32,
    pub energy_q16_16: i32,
    pub kind: u16,
    pub visual_flags: u16,
    pub birth_depth: u32,
}

impl CellSummaryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.radius_q16_16 < 0 {
            return Err(ProtocolError::InvalidPayload(
                "cell radius must be non-negative".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.cell_id);
        self.genome.encode_into(enc);
        enc.write_i32(self.x_q16_16);
        enc.write_i32(self.y_q16_16);
        enc.write_i32(self.radius_q16_16);
        enc.write_i32(self.energy_q16_16);
        enc.write_u16(self.kind);
        enc.write_u16(self.visual_flags);
        enc.write_u32(self.birth_depth);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_id: dec.read_u64()?,
            genome: GenomeRefV1::decode_from(dec)?,
            x_q16_16: dec.read_i32()?,
            y_q16_16: dec.read_i32()?,
            radius_q16_16: dec.read_i32()?,
            energy_q16_16: dec.read_i32()?,
            kind: dec.read_u16()?,
            visual_flags: dec.read_u16()?,
            birth_depth: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `GetCells` result page (`cells` sorted strictly by `cell_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellPageResultV1 {
    pub snapshot: SnapshotRefV1,
    pub cells: Vec<CellSummaryV1>,
    pub next_cursor: Option<Vec<u8>>,
}

impl CellPageResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.cells.len() > SIM_MAX_PAGE_LIMIT as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "cells",
                actual: self.cells.len() as u64,
                limit: SIM_MAX_PAGE_LIMIT as u64,
            });
        }
        validate_strictly_sorted_by(&self.cells, |c| c.cell_id, "cells")?;
        for cell in &self.cells {
            cell.validate()?;
        }
        validate_optional_cursor(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_count_u32(self.cells.len(), SIM_MAX_PAGE_LIMIT as usize, "cells")?;
        for cell in &self.cells {
            cell.encode_into(enc)?;
        }
        write_option_bytes(
            enc,
            self.next_cursor.as_deref(),
            SIM_MAX_CURSOR_BYTES,
            "next_cursor",
        )
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let count = dec.read_count_u32(SIM_MAX_PAGE_LIMIT as usize, "cells")?;
        let min_bytes = count
            .checked_mul(68)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(min_bytes)?;
        let mut cells = Vec::with_capacity(count);
        for _ in 0..count {
            cells.push(CellSummaryV1::decode_from(dec)?);
        }
        let next_cursor = read_option_bytes(dec, SIM_MAX_CURSOR_BYTES, "next_cursor")?;
        let value = Self {
            snapshot,
            cells,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `GetGenome` result: canonical genome bytes plus their content-addressed
/// reference (`digest` must equal `GenomeV1::compute_genome_hash`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenomeResultV1 {
    pub genome: GenomeRefV1,
    pub genome_bytes: Vec<u8>,
}

impl GenomeResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.genome_bytes.len() > MAX_GENOME_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "genome_bytes",
                actual: self.genome_bytes.len() as u64,
                limit: MAX_GENOME_BYTES as u64,
            });
        }
        let computed = GenomeV1::compute_genome_hash(self.genome.isa_version, &self.genome_bytes);
        if computed != self.genome.digest {
            return Err(ProtocolError::DigestMismatch {
                expected: self.genome.digest,
                actual: computed,
            });
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.genome.encode_into(enc);
        enc.write_len_bytes_u32(&self.genome_bytes, MAX_GENOME_BYTES, "genome_bytes")
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let genome = GenomeRefV1::decode_from(dec)?;
        let genome_bytes = dec
            .read_len_bytes_u32(MAX_GENOME_BYTES, "genome_bytes")?
            .to_vec();
        let value = Self {
            genome,
            genome_bytes,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One disassembled instruction line produced by `DisassembleGenome`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisassemblyInstructionV1 {
    pub address: u32,
    pub raw_word: u32,
    pub mnemonic: String,
    pub operands: String,
}

impl DisassemblyInstructionV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_non_empty_str(&self.mnemonic, SIM_MAX_MNEMONIC_BYTES, "mnemonic")?;
        if self.operands.len() > SIM_MAX_OPERANDS_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "operands",
                actual: self.operands.len() as u64,
                limit: SIM_MAX_OPERANDS_BYTES as u64,
            });
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u32(self.address);
        enc.write_u32(self.raw_word);
        enc.write_str_u32(&self.mnemonic, SIM_MAX_MNEMONIC_BYTES, "mnemonic")?;
        enc.write_str_u32(&self.operands, SIM_MAX_OPERANDS_BYTES, "operands")
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            address: dec.read_u32()?,
            raw_word: dec.read_u32()?,
            mnemonic: dec.read_string_u32(SIM_MAX_MNEMONIC_BYTES, "mnemonic")?,
            operands: dec.read_string_u32(SIM_MAX_OPERANDS_BYTES, "operands")?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// `DisassembleGenome` result (`instructions` sorted strictly by `address`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisassemblyResultV1 {
    pub genome: GenomeRefV1,
    pub instructions: Vec<DisassemblyInstructionV1>,
}

impl DisassemblyResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.instructions.len() > SIM_MAX_DISASSEMBLY_INSTRUCTIONS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "instructions",
                actual: self.instructions.len() as u64,
                limit: SIM_MAX_DISASSEMBLY_INSTRUCTIONS as u64,
            });
        }
        validate_strictly_sorted_by(&self.instructions, |i| i.address, "instructions")?;
        for instruction in &self.instructions {
            instruction.validate()?;
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.genome.encode_into(enc);
        enc.write_count_u32(
            self.instructions.len(),
            SIM_MAX_DISASSEMBLY_INSTRUCTIONS,
            "instructions",
        )?;
        for instruction in &self.instructions {
            instruction.encode_into(enc)?;
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let genome = GenomeRefV1::decode_from(dec)?;
        let count = dec.read_count_u32(SIM_MAX_DISASSEMBLY_INSTRUCTIONS, "instructions")?;
        let min_bytes = count
            .checked_mul(16)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(min_bytes)?;
        let mut instructions = Vec::with_capacity(count);
        for _ in 0..count {
            instructions.push(DisassemblyInstructionV1::decode_from(dec)?);
        }
        let value = Self {
            genome,
            instructions,
        };
        value.validate()?;
        Ok(value)
    }
}
