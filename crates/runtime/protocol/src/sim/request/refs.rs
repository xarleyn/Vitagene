use super::*;

use serde::{Deserialize, Serialize};

/// Address of an immutable genome by ISA version and domain-separated genome
/// digest (`GenomeV1::genome_hash()`, domain `VGEG1`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenomeRefV1 {
    pub isa_version: u32,
    pub digest: Digest,
}

impl GenomeRefV1 {
    pub const fn new(isa_version: u32, digest: Digest) -> Self {
        Self {
            isa_version,
            digest,
        }
    }

    /// Build a reference from a canonical [`GenomeV1`] payload.
    pub fn from_genome(genome: &GenomeV1) -> Self {
        Self {
            isa_version: genome.isa_version,
            digest: genome.genome_hash(),
        }
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u32(self.isa_version);
        enc.write_digest(&self.digest);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            isa_version: dec.read_u32()?,
            digest: dec.read_digest()?,
        })
    }
}

/// Binding of a query/reply to a committed snapshot (`epoch`/`revision` are
/// ephemeral gateway state, not persisted snapshot fields).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotRefV1 {
    pub world_epoch: u64,
    pub branch_id: BranchId,
    pub tick: u64,
    pub revision: u64,
    pub snapshot_token: Option<Vec<u8>>,
}

impl SnapshotRefV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_optional_non_empty_bytes(
            &self.snapshot_token,
            SIM_MAX_SNAPSHOT_TOKEN_BYTES,
            "snapshot_token",
        )
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.world_epoch);
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.tick);
        enc.write_u64(self.revision);
        write_option_bytes(
            enc,
            self.snapshot_token.as_deref(),
            SIM_MAX_SNAPSHOT_TOKEN_BYTES,
            "snapshot_token",
        )
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let world_epoch = dec.read_u64()?;
        let branch_id = read_branch_id(dec)?;
        let tick = dec.read_u64()?;
        let revision = dec.read_u64()?;
        let snapshot_token =
            read_option_bytes(dec, SIM_MAX_SNAPSHOT_TOKEN_BYTES, "snapshot_token")?;
        let value = Self {
            world_epoch,
            branch_id,
            tick,
            revision,
            snapshot_token,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Pagination request for list/range queries (`limit` in `1..=4096`, default
/// `256`; opaque cursor bound by the gateway to snapshot, sort, filters and
/// epoch).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageRequestV1 {
    pub limit: u32,
    pub cursor: Option<Vec<u8>>,
}

impl Default for PageRequestV1 {
    fn default() -> Self {
        Self {
            limit: crate::sim::registry::SIM_DEFAULT_PAGE_LIMIT,
            cursor: None,
        }
    }
}

impl PageRequestV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=SIM_MAX_PAGE_LIMIT).contains(&self.limit) {
            return Err(ProtocolError::InvalidPayload(format!(
                "page limit {} out of range 1..={SIM_MAX_PAGE_LIMIT}",
                self.limit
            )));
        }
        validate_optional_non_empty_bytes(&self.cursor, SIM_MAX_CURSOR_BYTES, "cursor")
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u32(self.limit);
        write_option_bytes(enc, self.cursor.as_deref(), SIM_MAX_CURSOR_BYTES, "cursor")
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let limit = dec.read_u32()?;
        let cursor = read_option_bytes(dec, SIM_MAX_CURSOR_BYTES, "cursor")?;
        let value = Self { limit, cursor };
        value.validate()?;
        Ok(value)
    }
}

/// Inclusive Q16.16 world-space bounds for `GetCells` (min <= max per axis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellBoundsV1 {
    pub min_x_q16_16: i32,
    pub min_y_q16_16: i32,
    pub max_x_q16_16: i32,
    pub max_y_q16_16: i32,
}

impl CellBoundsV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.min_x_q16_16 > self.max_x_q16_16 || self.min_y_q16_16 > self.max_y_q16_16 {
            return Err(ProtocolError::InvalidPayload(
                "cell bounds require min <= max on both axes".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_i32(self.min_x_q16_16);
        enc.write_i32(self.min_y_q16_16);
        enc.write_i32(self.max_x_q16_16);
        enc.write_i32(self.max_y_q16_16);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            min_x_q16_16: dec.read_i32()?,
            min_y_q16_16: dec.read_i32()?,
            max_x_q16_16: dec.read_i32()?,
            max_y_q16_16: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Trace subscription filter. `cell_ids` has at most 16 entries and both ID
/// lists must be strictly ascending (canonical, duplicate-free).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceFilterV1 {
    pub cell_ids: Vec<u64>,
    pub gene_ids: Vec<u16>,
    pub opcode_mask: Option<u64>,
    pub only_faults: bool,
    pub include_registers: bool,
    pub include_memory_writes: bool,
    pub include_intents: bool,
}

impl TraceFilterV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.cell_ids.len() > SIM_MAX_TRACE_CELLS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace_filter.cell_ids",
                actual: self.cell_ids.len() as u64,
                limit: SIM_MAX_TRACE_CELLS as u64,
            });
        }
        validate_strictly_sorted_by(&self.cell_ids, |id| *id, "trace_filter.cell_ids")?;
        if self.gene_ids.len() > SIM_MAX_TRACE_GENES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "trace_filter.gene_ids",
                actual: self.gene_ids.len() as u64,
                limit: SIM_MAX_TRACE_GENES as u64,
            });
        }
        validate_strictly_sorted_by(&self.gene_ids, |id| *id, "trace_filter.gene_ids")?;
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_count_u32(
            self.cell_ids.len(),
            SIM_MAX_TRACE_CELLS,
            "trace_filter.cell_ids",
        )?;
        for id in &self.cell_ids {
            enc.write_u64(*id);
        }
        enc.write_count_u32(
            self.gene_ids.len(),
            SIM_MAX_TRACE_GENES,
            "trace_filter.gene_ids",
        )?;
        for id in &self.gene_ids {
            enc.write_u16(*id);
        }
        write_option_u64(enc, self.opcode_mask);
        enc.write_bool(self.only_faults);
        enc.write_bool(self.include_registers);
        enc.write_bool(self.include_memory_writes);
        enc.write_bool(self.include_intents);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let cell_count = dec.read_count_u32(SIM_MAX_TRACE_CELLS, "trace_filter.cell_ids")?;
        dec.ensure_remaining(cell_count.saturating_mul(8))?;
        let mut cell_ids = Vec::with_capacity(cell_count);
        for _ in 0..cell_count {
            cell_ids.push(dec.read_u64()?);
        }
        let gene_count = dec.read_count_u32(SIM_MAX_TRACE_GENES, "trace_filter.gene_ids")?;
        dec.ensure_remaining(gene_count.saturating_mul(2))?;
        let mut gene_ids = Vec::with_capacity(gene_count);
        for _ in 0..gene_count {
            gene_ids.push(dec.read_u16()?);
        }
        let opcode_mask = read_option_u64(dec)?;
        let only_faults = dec.read_bool()?;
        let include_registers = dec.read_bool()?;
        let include_memory_writes = dec.read_bool()?;
        let include_intents = dec.read_bool()?;
        let value = Self {
            cell_ids,
            gene_ids,
            opcode_mask,
            only_faults,
            include_registers,
            include_memory_writes,
            include_intents,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Typed breakpoint condition; stops the world only at a completed tick
/// boundary (no intra-instruction stepping in v1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakpointSpecV1 {
    GeneEntry {
        cell_id: u64,
        gene_index: u16,
    },
    Ip {
        cell_id: u64,
        ip: u32,
    },
    Opcode {
        cell_id: u64,
        opcode: u8,
    },
    RegisterChange {
        cell_id: u64,
        register_index: u8,
    },
    Fault {
        cell_id: u64,
    },
    IntentFormed {
        cell_id: u64,
    },
    DivisionOrDeath {
        cell_id: u64,
    },
    /// Additive memory watchpoint: matches when a completed-tick VM
    /// instruction writes the `address` word (`0..=15`). Out-of-range
    /// addresses never match.
    MemoryWrite {
        cell_id: u64,
        address: u8,
    },
}

impl BreakpointSpecV1 {
    pub const fn kind(&self) -> crate::sim::registry::BreakpointSpecKindV1 {
        use crate::sim::registry::BreakpointSpecKindV1 as Kind;
        match self {
            Self::GeneEntry { .. } => Kind::GeneEntry,
            Self::Ip { .. } => Kind::Ip,
            Self::Opcode { .. } => Kind::Opcode,
            Self::RegisterChange { .. } => Kind::RegisterChange,
            Self::Fault { .. } => Kind::Fault,
            Self::IntentFormed { .. } => Kind::IntentFormed,
            Self::DivisionOrDeath { .. } => Kind::DivisionOrDeath,
            Self::MemoryWrite { .. } => Kind::MemoryWrite,
        }
    }

    pub const fn cell_id(&self) -> u64 {
        match self {
            Self::GeneEntry { cell_id, .. }
            | Self::Ip { cell_id, .. }
            | Self::Opcode { cell_id, .. }
            | Self::RegisterChange { cell_id, .. }
            | Self::Fault { cell_id }
            | Self::IntentFormed { cell_id }
            | Self::DivisionOrDeath { cell_id }
            | Self::MemoryWrite { cell_id, .. } => *cell_id,
        }
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u16(self.kind().as_u16());
        enc.write_u64(self.cell_id());
        match self {
            Self::GeneEntry { gene_index, .. } => enc.write_u16(*gene_index),
            Self::Ip { ip, .. } => enc.write_u32(*ip),
            Self::Opcode { opcode, .. } => enc.write_u8(*opcode),
            Self::RegisterChange { register_index, .. } => enc.write_u8(*register_index),
            Self::MemoryWrite { address, .. } => enc.write_u8(*address),
            Self::Fault { .. } | Self::IntentFormed { .. } | Self::DivisionOrDeath { .. } => {}
        }
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        use crate::sim::registry::BreakpointSpecKindV1 as Kind;
        let kind = Kind::from_u16(dec.read_u16()?)?;
        let cell_id = dec.read_u64()?;
        Ok(match kind {
            Kind::GeneEntry => Self::GeneEntry {
                cell_id,
                gene_index: dec.read_u16()?,
            },
            Kind::Ip => Self::Ip {
                cell_id,
                ip: dec.read_u32()?,
            },
            Kind::Opcode => Self::Opcode {
                cell_id,
                opcode: dec.read_u8()?,
            },
            Kind::RegisterChange => Self::RegisterChange {
                cell_id,
                register_index: dec.read_u8()?,
            },
            Kind::Fault => Self::Fault { cell_id },
            Kind::IntentFormed => Self::IntentFormed { cell_id },
            Kind::DivisionOrDeath => Self::DivisionOrDeath { cell_id },
            Kind::MemoryWrite => Self::MemoryWrite {
                cell_id,
                address: dec.read_u8()?,
            },
        })
    }
}
