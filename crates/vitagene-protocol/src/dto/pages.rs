use super::*;

// ---------------------------------------------------------------------------
// CellPageV1
// ---------------------------------------------------------------------------

/// Sparse sorted cell IDs in one 4096-ID page plus dense columns (kind `CellPage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellPageV1 {
    pub schema_version: u16,
    pub start_id: u64,
    pub ids: Vec<u64>,
    pub pos_x_q16_16: Vec<i32>,
    pub pos_y_q16_16: Vec<i32>,
    pub vel_x_q16_16: Vec<i32>,
    pub vel_y_q16_16: Vec<i32>,
    pub orientation_q16_16: Vec<i32>,
    pub age_ticks: Vec<u32>,
    pub integrity_q16_16: Vec<i32>,
    pub energy_q16_16: Vec<i32>,
    pub resources_q16_16: Vec<i32>,
    pub phenotype_q16_16: Vec<i32>,
    pub genome_digests: Vec<Digest>,
}

impl CellPageV1 {
    pub fn empty(start_id: u64) -> Self {
        Self {
            schema_version: V1_SCHEMA_VERSION,
            start_id,
            ids: Vec::new(),
            pos_x_q16_16: Vec::new(),
            pos_y_q16_16: Vec::new(),
            vel_x_q16_16: Vec::new(),
            vel_y_q16_16: Vec::new(),
            orientation_q16_16: Vec::new(),
            age_ticks: Vec::new(),
            integrity_q16_16: Vec::new(),
            energy_q16_16: Vec::new(),
            resources_q16_16: Vec::new(),
            phenotype_q16_16: Vec::new(),
            genome_digests: Vec::new(),
        }
    }

    fn validate_columns(&self) -> Result<(), ProtocolError> {
        let count = self.ids.len();
        if count > PAGE_ID_SPAN as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "cell_page.ids",
                actual: count as u64,
                limit: PAGE_ID_SPAN,
            });
        }
        validate_page_ids(self.start_id, &self.ids)?;
        check_column_lengths(
            count,
            &[
                ("pos_x_q16_16", self.pos_x_q16_16.len()),
                ("pos_y_q16_16", self.pos_y_q16_16.len()),
                ("vel_x_q16_16", self.vel_x_q16_16.len()),
                ("vel_y_q16_16", self.vel_y_q16_16.len()),
                ("orientation_q16_16", self.orientation_q16_16.len()),
                ("age_ticks", self.age_ticks.len()),
                ("integrity_q16_16", self.integrity_q16_16.len()),
                ("energy_q16_16", self.energy_q16_16.len()),
                ("resources_q16_16", self.resources_q16_16.len()),
                ("phenotype_q16_16", self.phenotype_q16_16.len()),
                ("genome_digests", self.genome_digests.len()),
            ],
        )
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::CellPage)?;
        self.validate_columns()?;
        let count = self.ids.len();
        let mut enc = Encoder::with_capacity(16 + count * 80);
        enc.write_u16(self.schema_version);
        enc.write_u64(self.start_id);
        enc.write_count_u32(count, PAGE_ID_SPAN as usize, "cell_page.ids")?;
        write_u64_slice(&mut enc, &self.ids);
        write_i32_slice(&mut enc, &self.pos_x_q16_16);
        write_i32_slice(&mut enc, &self.pos_y_q16_16);
        write_i32_slice(&mut enc, &self.vel_x_q16_16);
        write_i32_slice(&mut enc, &self.vel_y_q16_16);
        write_i32_slice(&mut enc, &self.orientation_q16_16);
        write_u32_slice(&mut enc, &self.age_ticks);
        write_i32_slice(&mut enc, &self.integrity_q16_16);
        write_i32_slice(&mut enc, &self.energy_q16_16);
        write_i32_slice(&mut enc, &self.resources_q16_16);
        write_i32_slice(&mut enc, &self.phenotype_q16_16);
        for digest in &self.genome_digests {
            enc.write_digest(digest);
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::CellPage)?;
        let start_id = dec.read_u64()?;
        if !start_id.is_multiple_of(PAGE_ID_SPAN) {
            return Err(ProtocolError::InvalidPayload(format!(
                "cell page start_id {start_id} is not aligned to {PAGE_ID_SPAN}"
            )));
        }
        let count = dec.read_count_u32(PAGE_ID_SPAN as usize, "cell_page.ids")?;
        let min_bytes = count
            .checked_mul(80)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(min_bytes)?;
        let ids = read_u64_vec(&mut dec, count)?;
        validate_page_ids(start_id, &ids)?;
        let pos_x_q16_16 = read_i32_vec(&mut dec, count)?;
        let pos_y_q16_16 = read_i32_vec(&mut dec, count)?;
        let vel_x_q16_16 = read_i32_vec(&mut dec, count)?;
        let vel_y_q16_16 = read_i32_vec(&mut dec, count)?;
        let orientation_q16_16 = read_i32_vec(&mut dec, count)?;
        let age_ticks = read_u32_vec(&mut dec, count)?;
        let integrity_q16_16 = read_i32_vec(&mut dec, count)?;
        let energy_q16_16 = read_i32_vec(&mut dec, count)?;
        let resources_q16_16 = read_i32_vec(&mut dec, count)?;
        let phenotype_q16_16 = read_i32_vec(&mut dec, count)?;
        let mut genome_digests = Vec::with_capacity(count);
        for _ in 0..count {
            genome_digests.push(dec.read_digest()?);
        }
        dec.finish()?;
        Ok(Self {
            schema_version,
            start_id,
            ids,
            pos_x_q16_16,
            pos_y_q16_16,
            vel_x_q16_16,
            vel_y_q16_16,
            orientation_q16_16,
            age_ticks,
            integrity_q16_16,
            energy_q16_16,
            resources_q16_16,
            phenotype_q16_16,
            genome_digests,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        self.start_id.to_le_bytes().to_vec()
    }
}

// ---------------------------------------------------------------------------
// VmPageV1
// ---------------------------------------------------------------------------

/// Sparse sorted VM states in one 4096-ID page plus dense columns (kind `VmPage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmPageV1 {
    pub schema_version: u16,
    pub start_id: u64,
    pub ids: Vec<u64>,
    pub ip: Vec<u32>,
    pub active_gene: Vec<u32>,
    pub exec_state: Vec<u32>,
    pub fuel_q16_16: Vec<i32>,
    pub timers: Vec<u32>,
    pub memory: Vec<Vec<u8>>,
    pub epigenome: Vec<Vec<u8>>,
}

impl VmPageV1 {
    pub fn empty(start_id: u64) -> Self {
        Self {
            schema_version: V1_SCHEMA_VERSION,
            start_id,
            ids: Vec::new(),
            ip: Vec::new(),
            active_gene: Vec::new(),
            exec_state: Vec::new(),
            fuel_q16_16: Vec::new(),
            timers: Vec::new(),
            memory: Vec::new(),
            epigenome: Vec::new(),
        }
    }

    fn validate_columns(&self) -> Result<(), ProtocolError> {
        let count = self.ids.len();
        if count > PAGE_ID_SPAN as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "vm_page.ids",
                actual: count as u64,
                limit: PAGE_ID_SPAN,
            });
        }
        validate_page_ids(self.start_id, &self.ids)?;
        check_column_lengths(
            count,
            &[
                ("ip", self.ip.len()),
                ("active_gene", self.active_gene.len()),
                ("exec_state", self.exec_state.len()),
                ("fuel_q16_16", self.fuel_q16_16.len()),
                ("timers", self.timers.len()),
                ("memory", self.memory.len()),
                ("epigenome", self.epigenome.len()),
            ],
        )?;
        for blob in self.memory.iter().chain(self.epigenome.iter()) {
            if blob.len() > MAX_VM_BLOB_BYTES {
                return Err(ProtocolError::LengthLimitExceeded {
                    field: "vm_page.blob",
                    actual: blob.len() as u64,
                    limit: MAX_VM_BLOB_BYTES as u64,
                });
            }
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::VmPage)?;
        self.validate_columns()?;
        let count = self.ids.len();
        let mut enc = Encoder::with_capacity(64 + count * 32);
        enc.write_u16(self.schema_version);
        enc.write_u64(self.start_id);
        enc.write_count_u32(count, PAGE_ID_SPAN as usize, "vm_page.ids")?;
        write_u64_slice(&mut enc, &self.ids);
        write_u32_slice(&mut enc, &self.ip);
        write_u32_slice(&mut enc, &self.active_gene);
        write_u32_slice(&mut enc, &self.exec_state);
        write_i32_slice(&mut enc, &self.fuel_q16_16);
        write_u32_slice(&mut enc, &self.timers);
        for i in 0..count {
            enc.write_len_bytes_u32(&self.memory[i], MAX_VM_BLOB_BYTES, "vm.memory")?;
            enc.write_len_bytes_u32(&self.epigenome[i], MAX_VM_BLOB_BYTES, "vm.epigenome")?;
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::VmPage)?;
        let start_id = dec.read_u64()?;
        if !start_id.is_multiple_of(PAGE_ID_SPAN) {
            return Err(ProtocolError::InvalidPayload(format!(
                "vm page start_id {start_id} is not aligned to {PAGE_ID_SPAN}"
            )));
        }
        let count = dec.read_count_u32(PAGE_ID_SPAN as usize, "vm_page.ids")?;
        let min_bytes = count
            .checked_mul(36)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(min_bytes)?;
        let ids = read_u64_vec(&mut dec, count)?;
        validate_page_ids(start_id, &ids)?;
        let ip = read_u32_vec(&mut dec, count)?;
        let active_gene = read_u32_vec(&mut dec, count)?;
        let exec_state = read_u32_vec(&mut dec, count)?;
        let fuel_q16_16 = read_i32_vec(&mut dec, count)?;
        let timers = read_u32_vec(&mut dec, count)?;
        let mut memory = Vec::with_capacity(count);
        let mut epigenome = Vec::with_capacity(count);
        for _ in 0..count {
            let mem = dec
                .read_len_bytes_u32(MAX_VM_BLOB_BYTES, "vm.memory")?
                .to_vec();
            let epi = dec
                .read_len_bytes_u32(MAX_VM_BLOB_BYTES, "vm.epigenome")?
                .to_vec();
            memory.push(mem);
            epigenome.push(epi);
        }
        dec.finish()?;
        Ok(Self {
            schema_version,
            start_id,
            ids,
            ip,
            active_gene,
            exec_state,
            fuel_q16_16,
            timers,
            memory,
            epigenome,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        self.start_id.to_le_bytes().to_vec()
    }
}

// ---------------------------------------------------------------------------
// BondPageV1
// ---------------------------------------------------------------------------

/// Sparse sorted bonds in one 4096-ID page plus dense columns (kind `BondPage`).
/// Bonds are keyed by stable `BondId` range; endpoints are canonicalized so
/// `cell_a < cell_b`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BondPageV1 {
    pub schema_version: u16,
    pub start_id: u64,
    pub ids: Vec<u64>,
    pub cell_a: Vec<u64>,
    pub cell_b: Vec<u64>,
    pub rest_length_q16_16: Vec<i32>,
    pub stiffness_q16_16: Vec<i32>,
    pub transport_state: Vec<u16>,
    pub pending_signals: Vec<u32>,
    pub flags: Vec<u16>,
}

impl BondPageV1 {
    pub fn empty(start_id: u64) -> Self {
        Self {
            schema_version: V1_SCHEMA_VERSION,
            start_id,
            ids: Vec::new(),
            cell_a: Vec::new(),
            cell_b: Vec::new(),
            rest_length_q16_16: Vec::new(),
            stiffness_q16_16: Vec::new(),
            transport_state: Vec::new(),
            pending_signals: Vec::new(),
            flags: Vec::new(),
        }
    }

    fn validate_columns(&self) -> Result<(), ProtocolError> {
        let count = self.ids.len();
        if count > PAGE_ID_SPAN as usize {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "bond_page.ids",
                actual: count as u64,
                limit: PAGE_ID_SPAN,
            });
        }
        validate_page_ids(self.start_id, &self.ids)?;
        check_column_lengths(
            count,
            &[
                ("cell_a", self.cell_a.len()),
                ("cell_b", self.cell_b.len()),
                ("rest_length_q16_16", self.rest_length_q16_16.len()),
                ("stiffness_q16_16", self.stiffness_q16_16.len()),
                ("transport_state", self.transport_state.len()),
                ("pending_signals", self.pending_signals.len()),
                ("flags", self.flags.len()),
            ],
        )?;
        for (a, b) in self.cell_a.iter().zip(self.cell_b.iter()) {
            if a >= b {
                return Err(ProtocolError::InvalidPayload(format!(
                    "bond endpoints must be canonical with cell_a < cell_b, got {a} and {b}"
                )));
            }
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        check_schema_version(self.schema_version, ObjectKind::BondPage)?;
        self.validate_columns()?;
        let count = self.ids.len();
        let mut enc = Encoder::with_capacity(64 + count * 40);
        enc.write_u16(self.schema_version);
        enc.write_u64(self.start_id);
        enc.write_count_u32(count, PAGE_ID_SPAN as usize, "bond_page.ids")?;
        write_u64_slice(&mut enc, &self.ids);
        write_u64_slice(&mut enc, &self.cell_a);
        write_u64_slice(&mut enc, &self.cell_b);
        write_i32_slice(&mut enc, &self.rest_length_q16_16);
        write_i32_slice(&mut enc, &self.stiffness_q16_16);
        write_u16_slice(&mut enc, &self.transport_state);
        write_u32_slice(&mut enc, &self.pending_signals);
        write_u16_slice(&mut enc, &self.flags);
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        let schema_version = dec.read_u16()?;
        check_schema_version(schema_version, ObjectKind::BondPage)?;
        let start_id = dec.read_u64()?;
        if !start_id.is_multiple_of(PAGE_ID_SPAN) {
            return Err(ProtocolError::InvalidPayload(format!(
                "bond page start_id {start_id} is not aligned to {PAGE_ID_SPAN}"
            )));
        }
        let count = dec.read_count_u32(PAGE_ID_SPAN as usize, "bond_page.ids")?;
        let min_bytes = count
            .checked_mul(40)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(min_bytes)?;
        let ids = read_u64_vec(&mut dec, count)?;
        validate_page_ids(start_id, &ids)?;
        let cell_a = read_u64_vec(&mut dec, count)?;
        let cell_b = read_u64_vec(&mut dec, count)?;
        for (a, b) in cell_a.iter().zip(cell_b.iter()) {
            if a >= b {
                return Err(ProtocolError::InvalidPayload(format!(
                    "bond endpoints must be canonical with cell_a < cell_b, got {a} and {b}"
                )));
            }
        }
        let rest_length_q16_16 = read_i32_vec(&mut dec, count)?;
        let stiffness_q16_16 = read_i32_vec(&mut dec, count)?;
        let transport_state = read_u16_vec(&mut dec, count)?;
        let pending_signals = read_u32_vec(&mut dec, count)?;
        let flags = read_u16_vec(&mut dec, count)?;
        dec.finish()?;
        Ok(Self {
            schema_version,
            start_id,
            ids,
            cell_a,
            cell_b,
            rest_length_q16_16,
            stiffness_q16_16,
            transport_state,
            pending_signals,
            flags,
        })
    }

    pub fn logical_key(&self) -> Vec<u8> {
        self.start_id.to_le_bytes().to_vec()
    }
}
