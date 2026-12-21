//! Derived, non-authoritative simulation frames (`SimFrameV1`, Full only in
//! v1).
//!
//! `SimFrameV1` is **not** a persistence object: it is not listed in
//! `ObjectKind`, is never stored in a `WorldSnapshot`, is not part of
//! `state_hash`, and is camera-independent. Camera, selection, LOD, culling
//! and picking belong to UI/`vitagene-render` (`ViewFrame`). All cell values
//! are Q16.16/raw integers or explicit integer tags — no floats.
//!
//! Wire layout of the frame body (after top-level `SimMessageV1` framing):
//! ```text
//! schema_version: u16              // SIM_FRAME_SCHEMA_VERSION_V1 = 1
//! frame_id: u64                    // non-zero
//! frame_kind: u16                  // FrameKindV1::Full = 1 (Delta reserved)
//! base_frame_id: option<u64>       // must be absent for Full in v1
//! world_id: 16 bytes
//! branch_id: 16 bytes
//! world_epoch: u64
//! revision: u64
//! tick: u64
//! summary: FrameSummaryV1
//! cells: u32 count + sorted FrameCellV1[]      (max 131072, by cell_id)
//! bonds: u32 count + sorted FrameBondV1[]      (max 262144, by bond_id)
//! field_tiles: u32 count + sorted FieldTileV1[] (max 256)
//! ```
//! Explicit limits: `SIM_MAX_FRAME_CELLS`, `SIM_MAX_FRAME_BONDS`,
//! `SIM_MAX_FRAME_FIELD_TILES`, `SIM_MAX_FRAME_BYTES` (32 MiB canonical frame
//! body). Delta frames are reserved and rejected in v1.

use crate::canonical::{Decoder, Encoder, validate_strictly_sorted_by};
use crate::dto::{FIELD_TILE_VALUES, FieldTileV1};
use crate::error::ProtocolError;
use crate::ids::{BranchId, WorldId};
use crate::registry::{ObjectKind, V1_SCHEMA_VERSION};
use crate::sim::registry::{
    FrameKindV1, SIM_FRAME_SCHEMA_VERSION_V1, SIM_MAX_FRAME_BONDS, SIM_MAX_FRAME_BYTES,
    SIM_MAX_FRAME_CELLS, SIM_MAX_FRAME_FIELD_TILES, SimState,
};
use crate::sim::{read_branch_id, read_world_id, write_option_u64};

const FRAME_CELL_WIRE_BYTES: usize = 46;
const FRAME_BOND_WIRE_BYTES: usize = 36;

fn write_option_i64(enc: &mut Encoder, value: Option<i64>) {
    match value {
        Some(v) => {
            enc.write_option_tag(true);
            enc.write_i64(v);
        }
        None => enc.write_option_tag(false),
    }
}

fn read_option_i64(dec: &mut Decoder<'_>) -> Result<Option<i64>, ProtocolError> {
    if dec.read_option_tag()? {
        Ok(Some(dec.read_i64()?))
    } else {
        Ok(None)
    }
}

/// Summary counters and envelope-level derived values attached to a frame.
/// `cell_count`, `bond_count` and `field_tile_count` must equal the lengths
/// of the corresponding arrays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSummaryV1 {
    pub cell_count: u32,
    pub bond_count: u32,
    pub field_tile_count: u32,
    pub state: SimState,
    pub speed_numerator: u32,
    pub speed_denominator: u32,
    pub sim_time_q32_32: i64,
    pub median_birth_depth_q16_16: Option<i64>,
    pub max_birth_depth: u32,
}

impl FrameSummaryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.speed_numerator == 0 || self.speed_denominator == 0 {
            return Err(ProtocolError::InvalidPayload(
                "frame summary speed must be non-zero".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn validate_against(
        &self,
        cells_len: usize,
        bonds_len: usize,
        field_tiles_len: usize,
    ) -> Result<(), ProtocolError> {
        self.validate()?;
        let cell_count = u32::try_from(cells_len).map_err(|_| ProtocolError::LengthOverflow {
            field: "frame.cell_count",
        })?;
        if self.cell_count != cell_count {
            return Err(ProtocolError::InvalidPayload(format!(
                "frame summary cell_count {} does not match cells length {}",
                self.cell_count, cell_count
            )));
        }
        let bond_count = u32::try_from(bonds_len).map_err(|_| ProtocolError::LengthOverflow {
            field: "frame.bond_count",
        })?;
        if self.bond_count != bond_count {
            return Err(ProtocolError::InvalidPayload(format!(
                "frame summary bond_count {} does not match bonds length {}",
                self.bond_count, bond_count
            )));
        }
        let field_tile_count =
            u32::try_from(field_tiles_len).map_err(|_| ProtocolError::LengthOverflow {
                field: "frame.field_tile_count",
            })?;
        if self.field_tile_count != field_tile_count {
            return Err(ProtocolError::InvalidPayload(format!(
                "frame summary field_tile_count {} does not match field_tiles length {}",
                self.field_tile_count, field_tile_count
            )));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u32(self.cell_count);
        enc.write_u32(self.bond_count);
        enc.write_u32(self.field_tile_count);
        enc.write_u16(self.state.as_u16());
        enc.write_u32(self.speed_numerator);
        enc.write_u32(self.speed_denominator);
        enc.write_i64(self.sim_time_q32_32);
        write_option_i64(enc, self.median_birth_depth_q16_16);
        enc.write_u32(self.max_birth_depth);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_count: dec.read_u32()?,
            bond_count: dec.read_u32()?,
            field_tile_count: dec.read_u32()?,
            state: SimState::from_u16(dec.read_u16()?)?,
            speed_numerator: dec.read_u32()?,
            speed_denominator: dec.read_u32()?,
            sim_time_q32_32: dec.read_i64()?,
            median_birth_depth_q16_16: read_option_i64(dec)?,
            max_birth_depth: dec.read_u32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Derived per-cell visual record. Q16.16/raw integers only; `kind` and
/// `visual_flags` are integer presentation tags (no species classes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameCellV1 {
    pub cell_id: u64,
    pub render_id: u64,
    pub x_q16_16: i32,
    pub y_q16_16: i32,
    pub vx_q16_16: i32,
    pub vy_q16_16: i32,
    pub radius_q16_16: i32,
    pub energy_q16_16: i32,
    pub kind: u16,
    pub visual_flags: u16,
    pub phenotype_color_index: u16,
}

impl FrameCellV1 {
    /// Successful actions over the last half-second of simulation time.
    /// No bit denotes genetic potential or an assigned species.
    pub const LIGHT_CAPTURE: u16 = 1 << 0;
    pub const CONTACT_FEED: u16 = 1 << 1;
    pub const STRIKE: u16 = 1 << 2;
    pub const TRANSFER: u16 = 1 << 3;
    pub const RECYCLE: u16 = 1 << 4;
    pub const NEWBORN: u16 = 1 << 5;
    /// Energy was spent on membrane reinforcement in the activity window.
    pub const REINFORCED: u16 = 1 << 8;
    /// The cell actively released X into the field. Passive leakage is excluded.
    pub const TOXIN_RELEASE: u16 = 1 << 9;
    /// A positive amount of X moved from the local field into this cell.
    pub const TOXIN_UPTAKE: u16 = 1 << 10;
    /// The cell completed the X to N reaction, regardless of the source of X.
    pub const DETOXIFICATION: u16 = 1 << 11;
    /// Paid chemical emission in response to a recent contact.
    pub const ALARM: u16 = 1 << 12;
    /// The cell still senses the vacant site of a lost bond.
    pub const OPEN_GAP: u16 = 1 << 13;
    /// This daughter was placed over a lost bond site.
    pub const REGROWN: u16 = 1 << 14;
    /// Current properties, independent of the recent activity window.
    pub const LINKED: u16 = 1 << 6;
    pub const DAMAGED: u16 = 1 << 7;
    pub const ACTIVITY_AVAILABLE: u16 = 1 << 15;

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.radius_q16_16 < 0 {
            return Err(ProtocolError::InvalidPayload(
                "frame cell radius must be non-negative".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.cell_id);
        enc.write_u64(self.render_id);
        enc.write_i32(self.x_q16_16);
        enc.write_i32(self.y_q16_16);
        enc.write_i32(self.vx_q16_16);
        enc.write_i32(self.vy_q16_16);
        enc.write_i32(self.radius_q16_16);
        enc.write_i32(self.energy_q16_16);
        enc.write_u16(self.kind);
        enc.write_u16(self.visual_flags);
        enc.write_u16(self.phenotype_color_index);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            cell_id: dec.read_u64()?,
            render_id: dec.read_u64()?,
            x_q16_16: dec.read_i32()?,
            y_q16_16: dec.read_i32()?,
            vx_q16_16: dec.read_i32()?,
            vy_q16_16: dec.read_i32()?,
            radius_q16_16: dec.read_i32()?,
            energy_q16_16: dec.read_i32()?,
            kind: dec.read_u16()?,
            visual_flags: dec.read_u16()?,
            phenotype_color_index: dec.read_u16()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Derived bond record. Endpoints are canonically ordered `cell_a_id <
/// cell_b_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameBondV1 {
    pub bond_id: u64,
    pub cell_a_id: u64,
    pub cell_b_id: u64,
    pub rest_length_q16_16: i32,
    pub strain_q16_16: i32,
    pub kind: u16,
    pub visual_flags: u16,
}

impl FrameBondV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.cell_a_id >= self.cell_b_id {
            return Err(ProtocolError::InvalidPayload(
                "frame bond endpoints must satisfy cell_a_id < cell_b_id".to_owned(),
            ));
        }
        if self.rest_length_q16_16 < 0 {
            return Err(ProtocolError::InvalidPayload(
                "frame bond rest_length must be non-negative".to_owned(),
            ));
        }
        Ok(())
    }

    fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u64(self.bond_id);
        enc.write_u64(self.cell_a_id);
        enc.write_u64(self.cell_b_id);
        enc.write_i32(self.rest_length_q16_16);
        enc.write_i32(self.strain_q16_16);
        enc.write_u16(self.kind);
        enc.write_u16(self.visual_flags);
        Ok(())
    }

    fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            bond_id: dec.read_u64()?,
            cell_a_id: dec.read_u64()?,
            cell_b_id: dec.read_u64()?,
            rest_length_q16_16: dec.read_i32()?,
            strain_q16_16: dec.read_i32()?,
            kind: dec.read_u16()?,
            visual_flags: dec.read_u16()?,
        };
        value.validate()?;
        Ok(value)
    }
}

fn validate_field_tile(tile: &FieldTileV1) -> Result<(), ProtocolError> {
    if tile.schema_version != V1_SCHEMA_VERSION {
        return Err(ProtocolError::UnsupportedSchemaVersion {
            kind: ObjectKind::FieldTile,
            version: tile.schema_version,
        });
    }
    if tile.values_q16_16.len() != FIELD_TILE_VALUES {
        return Err(ProtocolError::InvalidPayload(format!(
            "frame field tile has {} values, expected {FIELD_TILE_VALUES}",
            tile.values_q16_16.len()
        )));
    }
    Ok(())
}

fn encode_field_tile(enc: &mut Encoder, tile: &FieldTileV1) -> Result<(), ProtocolError> {
    validate_field_tile(tile)?;
    enc.write_u16(tile.schema_version);
    enc.write_u16(tile.field_id);
    enc.write_u16(tile.layer);
    enc.write_i32(tile.chunk_x);
    enc.write_i32(tile.chunk_y);
    for value in &tile.values_q16_16 {
        enc.write_i32(*value);
    }
    Ok(())
}

fn decode_field_tile(dec: &mut Decoder<'_>) -> Result<FieldTileV1, ProtocolError> {
    let schema_version = dec.read_u16()?;
    let field_id = dec.read_u16()?;
    let layer = dec.read_u16()?;
    let chunk_x = dec.read_i32()?;
    let chunk_y = dec.read_i32()?;
    let needed = FIELD_TILE_VALUES
        .checked_mul(4)
        .ok_or(ProtocolError::ArithmeticOverflow)?;
    dec.ensure_remaining(needed)?;
    let mut values_q16_16 = Vec::with_capacity(FIELD_TILE_VALUES);
    for _ in 0..FIELD_TILE_VALUES {
        values_q16_16.push(dec.read_i32()?);
    }
    let tile = FieldTileV1 {
        schema_version,
        field_id,
        layer,
        chunk_x,
        chunk_y,
        values_q16_16,
    };
    validate_field_tile(&tile)?;
    Ok(tile)
}

/// Derived full simulation frame (v1: Full only). Not persisted, not part of
/// `state_hash` or `ObjectKind`; see module docs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimFrameV1 {
    pub schema_version: u16,
    pub frame_id: u64,
    pub frame_kind: FrameKindV1,
    pub base_frame_id: Option<u64>,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub world_epoch: u64,
    pub revision: u64,
    pub tick: u64,
    pub summary: FrameSummaryV1,
    pub cells: Vec<FrameCellV1>,
    pub bonds: Vec<FrameBondV1>,
    pub field_tiles: Vec<FieldTileV1>,
}

impl SimFrameV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.schema_version != SIM_FRAME_SCHEMA_VERSION_V1 {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim.frame",
                version: self.schema_version,
            });
        }
        if self.frame_id == 0 {
            return Err(ProtocolError::InvalidPayload(
                "frame_id must be non-zero".to_owned(),
            ));
        }
        if self.base_frame_id.is_some() {
            return Err(ProtocolError::InvalidPayload(
                "v1 SimFrameV1 supports Full frames only; base_frame_id must be absent".to_owned(),
            ));
        }
        if self.cells.len() > SIM_MAX_FRAME_CELLS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "frame.cells",
                actual: self.cells.len() as u64,
                limit: SIM_MAX_FRAME_CELLS as u64,
            });
        }
        validate_strictly_sorted_by(&self.cells, |c| c.cell_id, "frame.cells")?;
        for cell in &self.cells {
            cell.validate()?;
        }
        if self.bonds.len() > SIM_MAX_FRAME_BONDS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "frame.bonds",
                actual: self.bonds.len() as u64,
                limit: SIM_MAX_FRAME_BONDS as u64,
            });
        }
        validate_strictly_sorted_by(&self.bonds, |b| b.bond_id, "frame.bonds")?;
        for bond in &self.bonds {
            bond.validate()?;
        }
        if self.field_tiles.len() > SIM_MAX_FRAME_FIELD_TILES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "frame.field_tiles",
                actual: self.field_tiles.len() as u64,
                limit: SIM_MAX_FRAME_FIELD_TILES as u64,
            });
        }
        for tile in &self.field_tiles {
            validate_field_tile(tile)?;
        }
        validate_strictly_sorted_by(
            &self.field_tiles,
            |t| (t.field_id, t.layer, t.chunk_x, t.chunk_y),
            "frame.field_tiles",
        )?;
        self.summary
            .validate_against(self.cells.len(), self.bonds.len(), self.field_tiles.len())
    }

    /// Canonical frame body bytes (without top-level `SimMessageV1` framing).
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(128 + self.cells.len() * 46);
        self.encode_into(&mut enc)?;
        let bytes = enc.into_bytes();
        if bytes.len() > SIM_MAX_FRAME_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "sim_frame",
                actual: bytes.len() as u64,
                limit: SIM_MAX_FRAME_BYTES as u64,
            });
        }
        Ok(bytes)
    }

    /// Decode standalone frame body bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() > SIM_MAX_FRAME_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "sim_frame",
                actual: bytes.len() as u64,
                limit: SIM_MAX_FRAME_BYTES as u64,
            });
        }
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.schema_version);
        enc.write_u64(self.frame_id);
        enc.write_u16(self.frame_kind.as_u16());
        write_option_u64(enc, self.base_frame_id);
        enc.write_raw(self.world_id.as_bytes());
        enc.write_raw(self.branch_id.as_bytes());
        enc.write_u64(self.world_epoch);
        enc.write_u64(self.revision);
        enc.write_u64(self.tick);
        self.summary.encode_into(enc)?;
        enc.write_count_u32(self.cells.len(), SIM_MAX_FRAME_CELLS, "frame.cells")?;
        for cell in &self.cells {
            cell.encode_into(enc)?;
        }
        enc.write_count_u32(self.bonds.len(), SIM_MAX_FRAME_BONDS, "frame.bonds")?;
        for bond in &self.bonds {
            bond.encode_into(enc)?;
        }
        enc.write_count_u32(
            self.field_tiles.len(),
            SIM_MAX_FRAME_FIELD_TILES,
            "frame.field_tiles",
        )?;
        for tile in &self.field_tiles {
            encode_field_tile(enc, tile)?;
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        if dec.remaining() > SIM_MAX_FRAME_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "sim_frame",
                actual: dec.remaining() as u64,
                limit: SIM_MAX_FRAME_BYTES as u64,
            });
        }
        let schema_version = dec.read_u16()?;
        if schema_version != SIM_FRAME_SCHEMA_VERSION_V1 {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim.frame",
                version: schema_version,
            });
        }
        let frame_id = dec.read_u64()?;
        let frame_kind_raw = dec.read_u16()?;
        let frame_kind = FrameKindV1::from_u16(frame_kind_raw)?;
        let base_frame_id = if dec.read_option_tag()? {
            Some(dec.read_u64()?)
        } else {
            None
        };
        let world_id = read_world_id(dec)?;
        let branch_id = read_branch_id(dec)?;
        let world_epoch = dec.read_u64()?;
        let revision = dec.read_u64()?;
        let tick = dec.read_u64()?;
        let summary = FrameSummaryV1::decode_from(dec)?;

        let cell_count = dec.read_count_u32(SIM_MAX_FRAME_CELLS, "frame.cells")?;
        let cell_bytes = cell_count
            .checked_mul(FRAME_CELL_WIRE_BYTES)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(cell_bytes)?;
        let mut cells = Vec::with_capacity(cell_count);
        for _ in 0..cell_count {
            cells.push(FrameCellV1::decode_from(dec)?);
        }

        let bond_count = dec.read_count_u32(SIM_MAX_FRAME_BONDS, "frame.bonds")?;
        let bond_bytes = bond_count
            .checked_mul(FRAME_BOND_WIRE_BYTES)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        dec.ensure_remaining(bond_bytes)?;
        let mut bonds = Vec::with_capacity(bond_count);
        for _ in 0..bond_count {
            bonds.push(FrameBondV1::decode_from(dec)?);
        }

        let tile_count = dec.read_count_u32(SIM_MAX_FRAME_FIELD_TILES, "frame.field_tiles")?;
        let mut field_tiles = Vec::with_capacity(tile_count);
        for _ in 0..tile_count {
            field_tiles.push(decode_field_tile(dec)?);
        }

        let frame = Self {
            schema_version,
            frame_id,
            frame_kind,
            base_frame_id,
            world_id,
            branch_id,
            world_epoch,
            revision,
            tick,
            summary,
            cells,
            bonds,
            field_tiles,
        };
        frame.validate()?;
        Ok(frame)
    }
}
