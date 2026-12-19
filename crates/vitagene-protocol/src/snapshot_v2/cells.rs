use super::*;

// ---------------------------------------------------------------------------
// Cells / VM / bonds / physics
// ---------------------------------------------------------------------------

/// Cell lifecycle state with stable variant tags and full reservation/timer data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellLifecycleV2 {
    Active,
    Replicating {
        started_tick: u64,
        genome_len_instructions: u32,
        duration_ticks: u32,
        elapsed_ticks: u32,
        reserved_b_raw: i32,
        reserved_m_raw: i32,
    },
    ReadyToDivide {
        started_tick: u64,
        ready_tick: u64,
        expires_tick: u64,
        genome_len_instructions: u32,
        duration_ticks: u32,
        reserved_b_raw: i32,
        reserved_m_raw: i32,
    },
    Dead {
        cause: u8,
    },
}

impl CellLifecycleV2 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        match *self {
            Self::Active => enc.write_u8(0),
            Self::Replicating {
                started_tick,
                genome_len_instructions,
                duration_ticks,
                elapsed_ticks,
                reserved_b_raw,
                reserved_m_raw,
            } => {
                enc.write_u8(1);
                enc.write_u64(started_tick);
                enc.write_u32(genome_len_instructions);
                enc.write_u32(duration_ticks);
                enc.write_u32(elapsed_ticks);
                enc.write_i32(reserved_b_raw);
                enc.write_i32(reserved_m_raw);
            }
            Self::ReadyToDivide {
                started_tick,
                ready_tick,
                expires_tick,
                genome_len_instructions,
                duration_ticks,
                reserved_b_raw,
                reserved_m_raw,
            } => {
                enc.write_u8(2);
                enc.write_u64(started_tick);
                enc.write_u64(ready_tick);
                enc.write_u64(expires_tick);
                enc.write_u32(genome_len_instructions);
                enc.write_u32(duration_ticks);
                enc.write_i32(reserved_b_raw);
                enc.write_i32(reserved_m_raw);
            }
            Self::Dead { cause } => {
                enc.write_u8(3);
                enc.write_u8(cause);
            }
        }
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(match dec.read_u8()? {
            0 => Self::Active,
            1 => Self::Replicating {
                started_tick: dec.read_u64()?,
                genome_len_instructions: dec.read_u32()?,
                duration_ticks: dec.read_u32()?,
                elapsed_ticks: dec.read_u32()?,
                reserved_b_raw: dec.read_i32()?,
                reserved_m_raw: dec.read_i32()?,
            },
            2 => Self::ReadyToDivide {
                started_tick: dec.read_u64()?,
                ready_tick: dec.read_u64()?,
                expires_tick: dec.read_u64()?,
                genome_len_instructions: dec.read_u32()?,
                duration_ticks: dec.read_u32()?,
                reserved_b_raw: dec.read_i32()?,
                reserved_m_raw: dec.read_i32()?,
            },
            3 => Self::Dead {
                cause: dec.read_u8()?,
            },
            other => {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "CellLifecycleV2",
                    value: other as u64,
                });
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellStateV2 {
    pub id: u64,
    pub genome: u64,
    pub position_x_raw: i32,
    pub position_y_raw: i32,
    pub velocity_x_raw: i32,
    pub velocity_y_raw: i32,
    pub radius_raw: i32,
    pub energy_raw: i32,
    pub n_raw: i32,
    pub f_raw: i32,
    pub b_raw: i32,
    pub m_raw: i32,
    pub d_raw: i32,
    pub x_raw: i32,
    pub age_ticks: u64,
    pub birth_tick: u64,
    pub birth_depth: u32,
    pub membrane_integrity_raw: i32,
    pub damage_raw: i32,
    pub light_accumulator_raw: i32,
    pub alive: bool,
    pub lifecycle: CellLifecycleV2,
    pub bond_slots: Vec<Option<u64>>,
}

impl CellStateV2 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        enc.write_u64(self.id);
        enc.write_u64(self.genome);
        enc.write_i32(self.position_x_raw);
        enc.write_i32(self.position_y_raw);
        enc.write_i32(self.velocity_x_raw);
        enc.write_i32(self.velocity_y_raw);
        enc.write_i32(self.radius_raw);
        enc.write_i32(self.energy_raw);
        enc.write_i32(self.n_raw);
        enc.write_i32(self.f_raw);
        enc.write_i32(self.b_raw);
        enc.write_i32(self.m_raw);
        enc.write_i32(self.d_raw);
        enc.write_i32(self.x_raw);
        enc.write_u64(self.age_ticks);
        enc.write_u64(self.birth_tick);
        enc.write_u32(self.birth_depth);
        enc.write_i32(self.membrane_integrity_raw);
        enc.write_i32(self.damage_raw);
        enc.write_i32(self.light_accumulator_raw);
        enc.write_bool(self.alive);
        self.lifecycle.encode_into(enc);
        enc.write_count_u32(self.bond_slots.len(), V2_CELL_BOND_SLOTS, "bond_slots")?;
        for slot in &self.bond_slots {
            write_opt_u64(enc, *slot);
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let id = dec.read_u64()?;
        let genome = dec.read_u64()?;
        let position_x_raw = dec.read_i32()?;
        let position_y_raw = dec.read_i32()?;
        let velocity_x_raw = dec.read_i32()?;
        let velocity_y_raw = dec.read_i32()?;
        let radius_raw = dec.read_i32()?;
        let energy_raw = dec.read_i32()?;
        let n_raw = dec.read_i32()?;
        let f_raw = dec.read_i32()?;
        let b_raw = dec.read_i32()?;
        let m_raw = dec.read_i32()?;
        let d_raw = dec.read_i32()?;
        let x_raw = dec.read_i32()?;
        let age_ticks = dec.read_u64()?;
        let birth_tick = dec.read_u64()?;
        let birth_depth = dec.read_u32()?;
        let membrane_integrity_raw = dec.read_i32()?;
        let damage_raw = dec.read_i32()?;
        let light_accumulator_raw = dec.read_i32()?;
        let alive = dec.read_bool()?;
        let lifecycle = CellLifecycleV2::decode_from(dec)?;
        let slot_count = dec.read_count_u32(V2_CELL_BOND_SLOTS, "bond_slots")?;
        if slot_count != V2_CELL_BOND_SLOTS {
            return Err(ProtocolError::InvalidPayload(format!(
                "v2 cell bond_slots length {slot_count} != {V2_CELL_BOND_SLOTS}"
            )));
        }
        dec.ensure_remaining(slot_count.saturating_mul(1))?;
        let mut bond_slots = Vec::with_capacity(slot_count);
        for _ in 0..slot_count {
            bond_slots.push(read_opt_u64(dec)?);
        }
        Ok(Self {
            id,
            genome,
            position_x_raw,
            position_y_raw,
            velocity_x_raw,
            velocity_y_raw,
            radius_raw,
            energy_raw,
            n_raw,
            f_raw,
            b_raw,
            m_raw,
            d_raw,
            x_raw,
            age_ticks,
            birth_tick,
            birth_depth,
            membrane_integrity_raw,
            damage_raw,
            light_accumulator_raw,
            alive,
            lifecycle,
            bond_slots,
        })
    }
}

/// Cell page v2: all cells sorted by `CellId` plus the allocator (kind `CellPage`, v2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellPageV2 {
    pub next_cell_id: u64,
    pub cells: Vec<CellStateV2>,
}

impl CellPageV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::CellPage
    }

    pub fn logical_key(&self) -> Vec<u8> {
        0u64.to_le_bytes().to_vec()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        ensure_strictly_sorted_by(&self.cells, |c| c.id, "cells")?;
        if self.cells.len() > V2_MAX_CELLS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "cells",
                actual: self.cells.len() as u64,
                limit: V2_MAX_CELLS as u64,
            });
        }
        let max_id = self.cells.last().map(|c| c.id).unwrap_or(0);
        if self.next_cell_id == 0 || self.next_cell_id <= max_id {
            return Err(ProtocolError::InvalidPayload(
                "v2 cell page next_cell_id must exceed all cell ids".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(256);
        write_version(&mut enc);
        enc.write_u64(self.next_cell_id);
        enc.write_count_u32(self.cells.len(), V2_MAX_CELLS, "cells")?;
        for cell in &self.cells {
            cell.encode_into(&mut enc)?;
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let next_cell_id = dec.read_u64()?;
        let count = dec.read_count_u32(V2_MAX_CELLS, "cells")?;
        dec.ensure_remaining(count.saturating_mul(100))?;
        let mut cells = Vec::with_capacity(count);
        for _ in 0..count {
            cells.push(CellStateV2::decode_from(&mut dec)?);
        }
        dec.finish()?;
        let value = Self {
            next_cell_id,
            cells,
        };
        value.validate()?;
        Ok(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CmpFlagsV2 {
    pub eq: bool,
    pub lt: bool,
    pub gt: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmStateV2 {
    pub cell_id: u64,
    pub registers: Vec<i32>,
    pub memory: Vec<u8>,
    pub ip: u32,
    pub active_gene: u16,
    pub fuel: i32,
    pub flags: CmpFlagsV2,
    pub faults: u32,
    pub last_fault: Option<u8>,
    pub halted: bool,
    pub epigenome: Vec<bool>,
    pub tick: u64,
}

impl VmStateV2 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        enc.write_u64(self.cell_id);
        write_i32_vec(enc, &self.registers, "vm.registers")?;
        enc.write_len_bytes_u32(&self.memory, V2_VM_MEMORY_BYTES, "vm.memory")?;
        enc.write_u32(self.ip);
        enc.write_u16(self.active_gene);
        enc.write_i32(self.fuel);
        enc.write_bool(self.flags.eq);
        enc.write_bool(self.flags.lt);
        enc.write_bool(self.flags.gt);
        enc.write_u32(self.faults);
        match self.last_fault {
            Some(code) => {
                enc.write_option_tag(true);
                enc.write_u8(code);
            }
            None => enc.write_option_tag(false),
        }
        enc.write_bool(self.halted);
        write_bool_vec(enc, &self.epigenome, "vm.epigenome")?;
        enc.write_u64(self.tick);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let cell_id = dec.read_u64()?;
        let registers = read_i32_vec(dec, V2_VM_REGISTER_COUNT, "vm.registers")?;
        if registers.len() != V2_VM_REGISTER_COUNT {
            return Err(ProtocolError::InvalidPayload(
                "v2 vm register count mismatch".to_owned(),
            ));
        }
        let memory = dec
            .read_len_bytes_u32(V2_VM_MEMORY_BYTES, "vm.memory")?
            .to_vec();
        if memory.len() != V2_VM_MEMORY_BYTES {
            return Err(ProtocolError::InvalidPayload(
                "v2 vm memory length mismatch".to_owned(),
            ));
        }
        let ip = dec.read_u32()?;
        let active_gene = dec.read_u16()?;
        let fuel = dec.read_i32()?;
        let flags = CmpFlagsV2 {
            eq: dec.read_bool()?,
            lt: dec.read_bool()?,
            gt: dec.read_bool()?,
        };
        let faults = dec.read_u32()?;
        let last_fault = if dec.read_option_tag()? {
            let code = dec.read_u8()?;
            if code > 4 {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "FaultKind",
                    value: code as u64,
                });
            }
            Some(code)
        } else {
            None
        };
        let halted = dec.read_bool()?;
        let epigenome = read_bool_vec(dec, V2_MAX_GENOME_BYTES, "vm.epigenome")?;
        let tick = dec.read_u64()?;
        Ok(Self {
            cell_id,
            registers,
            memory,
            ip,
            active_gene,
            fuel,
            flags,
            faults,
            last_fault,
            halted,
            epigenome,
            tick,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmPageV2 {
    pub states: Vec<VmStateV2>,
}

impl VmPageV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::VmPage
    }

    pub fn logical_key(&self) -> Vec<u8> {
        0u64.to_le_bytes().to_vec()
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        ensure_strictly_sorted_by(&self.states, |s| s.cell_id, "vm_states")?;
        let mut enc = Encoder::with_capacity(256);
        write_version(&mut enc);
        enc.write_count_u32(self.states.len(), V2_MAX_CELLS, "vm_states")?;
        for state in &self.states {
            state.encode_into(&mut enc)?;
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let count = dec.read_count_u32(V2_MAX_CELLS, "vm_states")?;
        dec.ensure_remaining(count.saturating_mul(64))?;
        let mut states = Vec::with_capacity(count);
        for _ in 0..count {
            states.push(VmStateV2::decode_from(&mut dec)?);
        }
        dec.finish()?;
        ensure_strictly_sorted_by(&states, |s| s.cell_id, "vm_states")?;
        Ok(Self { states })
    }
}

/// Canonical encoded size of one [`BondStateV2`] record:
/// 3×`u64` + 2×`u8` + 3×`i32` + `u32` = 42 bytes.
const BOND_STATE_V2_ENCODED_BYTES: usize = 42;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BondStateV2 {
    pub bond_id: u64,
    pub cell_a: u64,
    pub cell_b: u64,
    pub slot_a: u8,
    pub slot_b: u8,
    pub rest_length_raw: i32,
    pub stiffness_raw: i32,
    pub damping_raw: i32,
    pub strain_ticks: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BondPageV2 {
    pub next_bond_id: u64,
    pub bonds: Vec<BondStateV2>,
}

impl BondPageV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::BondPage
    }

    pub fn logical_key(&self) -> Vec<u8> {
        0u64.to_le_bytes().to_vec()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        ensure_strictly_sorted_by(&self.bonds, |b| b.bond_id, "bonds")?;
        if self.bonds.len() > V2_MAX_BONDS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "bonds",
                actual: self.bonds.len() as u64,
                limit: V2_MAX_BONDS as u64,
            });
        }
        for bond in &self.bonds {
            if bond.cell_a >= bond.cell_b {
                return Err(ProtocolError::InvalidPayload(
                    "v2 bond endpoints must be canonical cell_a < cell_b".to_owned(),
                ));
            }
        }
        let max_id = self.bonds.last().map(|b| b.bond_id).unwrap_or(0);
        if self.next_bond_id == 0 || self.next_bond_id <= max_id {
            return Err(ProtocolError::InvalidPayload(
                "v2 bond page next_bond_id must exceed all bond ids".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(128);
        write_version(&mut enc);
        enc.write_u64(self.next_bond_id);
        enc.write_count_u32(self.bonds.len(), V2_MAX_BONDS, "bonds")?;
        for bond in &self.bonds {
            enc.write_u64(bond.bond_id);
            enc.write_u64(bond.cell_a);
            enc.write_u64(bond.cell_b);
            enc.write_u8(bond.slot_a);
            enc.write_u8(bond.slot_b);
            enc.write_i32(bond.rest_length_raw);
            enc.write_i32(bond.stiffness_raw);
            enc.write_i32(bond.damping_raw);
            enc.write_u32(bond.strain_ticks);
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let next_bond_id = dec.read_u64()?;
        let count = dec.read_count_u32(V2_MAX_BONDS, "bonds")?;
        dec.ensure_remaining(count.saturating_mul(BOND_STATE_V2_ENCODED_BYTES))?;
        let mut bonds = Vec::with_capacity(count);
        for _ in 0..count {
            bonds.push(BondStateV2 {
                bond_id: dec.read_u64()?,
                cell_a: dec.read_u64()?,
                cell_b: dec.read_u64()?,
                slot_a: dec.read_u8()?,
                slot_b: dec.read_u8()?,
                rest_length_raw: dec.read_i32()?,
                stiffness_raw: dec.read_i32()?,
                damping_raw: dec.read_i32()?,
                strain_ticks: dec.read_u32()?,
            });
        }
        dec.finish()?;
        let value = Self {
            next_bond_id,
            bonds,
        };
        value.validate()?;
        Ok(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicsRemaindersV2 {
    pub pos_x: u32,
    pub pos_y: u32,
    pub vel_x: u32,
    pub vel_y: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicsBodyV2 {
    pub id: u64,
    pub pos_x_raw: i32,
    pub pos_y_raw: i32,
    pub vel_x_raw: i32,
    pub vel_y_raw: i32,
    pub radius_raw: i32,
    pub mass_raw: i32,
    pub alive: bool,
    pub remainders: PhysicsRemaindersV2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysicsStateV2 {
    pub solver_version: u16,
    pub bodies: Vec<PhysicsBodyV2>,
}

impl PhysicsStateV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::PhysicsState
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        ensure_strictly_sorted_by(&self.bodies, |b| b.id, "physics_bodies")?;
        let mut enc = Encoder::with_capacity(128);
        write_version(&mut enc);
        enc.write_u16(self.solver_version);
        enc.write_count_u32(self.bodies.len(), V2_MAX_PHYSICS_BODIES, "physics_bodies")?;
        for body in &self.bodies {
            enc.write_u64(body.id);
            enc.write_i32(body.pos_x_raw);
            enc.write_i32(body.pos_y_raw);
            enc.write_i32(body.vel_x_raw);
            enc.write_i32(body.vel_y_raw);
            enc.write_i32(body.radius_raw);
            enc.write_i32(body.mass_raw);
            enc.write_bool(body.alive);
            enc.write_u32(body.remainders.pos_x);
            enc.write_u32(body.remainders.pos_y);
            enc.write_u32(body.remainders.vel_x);
            enc.write_u32(body.remainders.vel_y);
        }
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let solver_version = dec.read_u16()?;
        let count = dec.read_count_u32(V2_MAX_PHYSICS_BODIES, "physics_bodies")?;
        dec.ensure_remaining(count.saturating_mul(45))?;
        let mut bodies = Vec::with_capacity(count);
        for _ in 0..count {
            bodies.push(PhysicsBodyV2 {
                id: dec.read_u64()?,
                pos_x_raw: dec.read_i32()?,
                pos_y_raw: dec.read_i32()?,
                vel_x_raw: dec.read_i32()?,
                vel_y_raw: dec.read_i32()?,
                radius_raw: dec.read_i32()?,
                mass_raw: dec.read_i32()?,
                alive: dec.read_bool()?,
                remainders: PhysicsRemaindersV2 {
                    pos_x: dec.read_u32()?,
                    pos_y: dec.read_u32()?,
                    vel_x: dec.read_u32()?,
                    vel_y: dec.read_u32()?,
                },
            });
        }
        dec.finish()?;
        ensure_strictly_sorted_by(&bodies, |b| b.id, "physics_bodies")?;
        Ok(Self {
            solver_version,
            bodies,
        })
    }
}
