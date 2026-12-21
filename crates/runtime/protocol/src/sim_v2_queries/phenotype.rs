//! Visual phenotype query/result DTOs (VIT-83, additive v2.1 extension).
//!
//! These types are read-only derived observation views of the `PHN1`
//! non-coding cassette. They are never persisted, never listed in
//! `ObjectKind`, never included in `ManifestV1`/`state_hash`, and never change
//! the v1 wire formats. The visual RGB and digest are derived by the host
//! (`vitagene-scheduler`) from `vitagene_genome::PhenotypeV1`.
//!
//! Wire layouts (strict positional, little-endian):
//!
//! [`VisualPhenotypeV1`]:
//! ```text
//! schema_version: u16              // 1
//! palette_version: u16             // non-zero (1 for the current palette)
//! rgb8: 3 bytes                    // [r, g, b]
//! wall_thickness_q16: i32          // Q16.16 in 0..=65_536
//! wall_waviness_q16: i32           // Q16.16 in 0..=65_536
//! shape_class: u8                  // 0..=4 (Round..=Polygon)
//! shape_param_q16: i32             // Q16.16 in 0..=65_536
//! phenotype_digest: 32 bytes       // blake3("VPHN1" || palette_le || fields)
//! ```
//!
//! [`PhenotypeTargetV1`] is `tag: u8` (`0` Genome + [`GenomeRefV1`], `1` Cell +
//! `cell_id: u64`). [`GetPhenotypeQueryV1`] is `snapshot: SnapshotRefV1` +
//! `target`. [`GetPhenotypeTableQueryV1`] is `snapshot` only.
//!
//! [`PhenotypeResultV1`] is `snapshot`, `genome: GenomeRefV1`,
//! `cell_id: option<u64>`, `cassette_present: bool`, `phenotype`.
//!
//! [`PhenotypeTableV1`] is `snapshot`, `schema_version: u16`,
//! `palette_version: u16`, then three dense tables:
//! - `palette`: `u32 count` + entries `{ slot: u16, color_index: u16, phenotype }`
//!   (`slot == index`; strictly ascending `phenotype_digest`);
//! - `genomes`: `u32 count` + entries `{ slot: u16, genome: GenomeRefV1 }`
//!   (`slot == index`; strictly ascending `(isa_version, digest)`);
//! - `cells`: `u32 count` + entries `{ cell_id: u64, genome_slot: u16,
//!   phenotype_slot: u16 }` (strictly ascending `cell_id`; covers every live
//!   cell).
//!
//! `color_index` is the deterministic compact RGB555 index of `rgb8`:
//! `((r >> 3) << 10) | ((g >> 3) << 5) | (b >> 3)`, matching
//! `SimFrameV1::cells[].phenotype_color_index` without changing the v1 frame
//! layout.

use super::*;

/// Schema version of [`VisualPhenotypeV1`] and [`PhenotypeTableV1`].
pub const VISUAL_PHENOTYPE_SCHEMA_VERSION: u16 = 1;
/// Palette version emitted for the current visual phenotype palette.
pub const VISUAL_PHENOTYPE_PALETTE_VERSION: u16 = 1;
/// Maximum valid `shape_class` value (`0` Round ..= `4` Polygon).
pub const VISUAL_PHENOTYPE_SHAPE_CLASS_MAX: u8 = 4;
/// Maximum valid Q16.16 value for the converted Q0.16 phenotype loci.
pub const VISUAL_PHENOTYPE_Q16_MAX: i32 = 65_536;
/// Maximum cells in one [`PhenotypeTableV1`].
pub const SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_CELLS: usize = 32_768;
/// Maximum palette/genome slots in one [`PhenotypeTableV1`].
pub const SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_SLOTS: usize = 32_768;

/// Deterministic RGB555 compact palette index for a visual phenotype colour.
///
/// Fits the v1 `FrameCellV1.phenotype_color_index` (`u16`) with 5 bits per
/// channel; full 8-bit RGB is carried by [`VisualPhenotypeV1::rgb8`].
pub const fn visual_phenotype_color_index(rgb8: [u8; 3]) -> u16 {
    (((rgb8[0] >> 3) as u16) << 10) | (((rgb8[1] >> 3) as u16) << 5) | ((rgb8[2] >> 3) as u16)
}

/// Canonical derived visual phenotype of one genome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VisualPhenotypeV1 {
    pub schema_version: u16,
    pub palette_version: u16,
    pub rgb8: [u8; 3],
    pub wall_thickness_q16: i32,
    pub wall_waviness_q16: i32,
    pub shape_class: u8,
    pub shape_param_q16: i32,
    pub phenotype_digest: [u8; 32],
}

impl VisualPhenotypeV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.schema_version != VISUAL_PHENOTYPE_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim_v2_queries.visual_phenotype",
                version: self.schema_version,
            });
        }
        if self.palette_version == 0 {
            return Err(ProtocolError::InvalidPayload(
                "visual phenotype palette_version must be non-zero".to_owned(),
            ));
        }
        if self.shape_class > VISUAL_PHENOTYPE_SHAPE_CLASS_MAX {
            return Err(ProtocolError::InvalidPayload(format!(
                "visual phenotype shape_class {} out of range 0..={VISUAL_PHENOTYPE_SHAPE_CLASS_MAX}",
                self.shape_class
            )));
        }
        for (field, value) in [
            ("wall_thickness_q16", self.wall_thickness_q16),
            ("wall_waviness_q16", self.wall_waviness_q16),
            ("shape_param_q16", self.shape_param_q16),
        ] {
            if !(0..=VISUAL_PHENOTYPE_Q16_MAX).contains(&value) {
                return Err(ProtocolError::InvalidPayload(format!(
                    "visual phenotype {field} {value} out of range 0..={VISUAL_PHENOTYPE_Q16_MAX}"
                )));
            }
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.schema_version);
        enc.write_u16(self.palette_version);
        enc.write_raw(&self.rgb8);
        enc.write_i32(self.wall_thickness_q16);
        enc.write_i32(self.wall_waviness_q16);
        enc.write_u8(self.shape_class);
        enc.write_i32(self.shape_param_q16);
        enc.write_raw(&self.phenotype_digest);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let schema_version = dec.read_u16()?;
        if schema_version != VISUAL_PHENOTYPE_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim_v2_queries.visual_phenotype",
                version: schema_version,
            });
        }
        let palette_version = dec.read_u16()?;
        let rgb_bytes = dec.read_bytes(3)?;
        let mut rgb8 = [0u8; 3];
        rgb8.copy_from_slice(rgb_bytes);
        let wall_thickness_q16 = dec.read_i32()?;
        let wall_waviness_q16 = dec.read_i32()?;
        let shape_class = dec.read_u8()?;
        let shape_param_q16 = dec.read_i32()?;
        let phenotype_digest = dec.read_digest()?.0;
        let value = Self {
            schema_version,
            palette_version,
            rgb8,
            wall_thickness_q16,
            wall_waviness_q16,
            shape_class,
            shape_param_q16,
            phenotype_digest,
        };
        value.validate()?;
        Ok(value)
    }

    /// Compact RGB555 palette index matching `phenotype_color_index`.
    pub const fn color_index(&self) -> u16 {
        visual_phenotype_color_index(self.rgb8)
    }

    /// Canonical standalone bytes for this phenotype DTO.
    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        let mut enc = Encoder::with_capacity(52);
        self.encode_into(&mut enc)?;
        check_message_size(enc.len(), "sim_v2_queries.visual_phenotype")?;
        Ok(enc.into_bytes())
    }

    /// Decode canonical standalone phenotype bytes; trailing bytes are rejected.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        check_message_size(bytes.len(), "sim_v2_queries.visual_phenotype")?;
        let mut dec = Decoder::new(bytes);
        let value = Self::decode_from(&mut dec)?;
        dec.finish()?;
        Ok(value)
    }
}

/// Target of a [`GetPhenotypeQueryV1`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhenotypeTargetV1 {
    /// Look up an interned genome by its content-addressed reference.
    Genome(GenomeRefV1),
    /// Resolve the genome of a live cell in the bound snapshot.
    Cell { cell_id: u64 },
}

impl PhenotypeTargetV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        match self {
            Self::Genome(genome) => {
                enc.write_u8(0);
                genome.encode_into(enc);
            }
            Self::Cell { cell_id } => {
                enc.write_u8(1);
                enc.write_u64(*cell_id);
            }
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let tag = dec.read_u8()?;
        let value = match tag {
            0 => Self::Genome(GenomeRefV1::decode_from(dec)?),
            1 => Self::Cell {
                cell_id: dec.read_u64()?,
            },
            other => {
                return Err(ProtocolError::InvalidEnumValue {
                    name: "PhenotypeTargetTag",
                    value: other as u64,
                });
            }
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetPhenotype`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetPhenotypeQueryV1 {
    pub snapshot: SnapshotRefV1,
    pub target: PhenotypeTargetV1,
}

impl GetPhenotypeQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.target.validate()
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        self.target.encode_into(enc)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            target: PhenotypeTargetV1::decode_from(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Request for [`SimV2QueryId::GetPhenotypeTable`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetPhenotypeTableQueryV1 {
    pub snapshot: SnapshotRefV1,
}

impl GetPhenotypeTableQueryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Result of [`SimV2QueryId::GetPhenotype`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhenotypeResultV1 {
    pub snapshot: SnapshotRefV1,
    pub genome: GenomeRefV1,
    pub cell_id: Option<u64>,
    /// True when the genome carries a structurally valid `PHN1` cassette;
    /// false means the neutral default phenotype was returned.
    pub cassette_present: bool,
    pub phenotype: VisualPhenotypeV1,
}

impl PhenotypeResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        self.phenotype.validate()
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        self.genome.encode_into(enc);
        write_option_u64(enc, self.cell_id);
        enc.write_bool(self.cassette_present);
        self.phenotype.encode_into(enc)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            snapshot: SnapshotRefV1::decode_from(dec)?,
            genome: GenomeRefV1::decode_from(dec)?,
            cell_id: read_option_u64(dec)?,
            cassette_present: dec.read_bool()?,
            phenotype: VisualPhenotypeV1::decode_from(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One phenotype palette slot in [`PhenotypeTableV1`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhenotypeSlotV1 {
    pub slot: u16,
    pub color_index: u16,
    pub phenotype: VisualPhenotypeV1,
}

impl PhenotypeSlotV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.phenotype.validate()?;
        let expected = visual_phenotype_color_index(self.phenotype.rgb8);
        if self.color_index != expected {
            return Err(ProtocolError::InvalidPayload(format!(
                "phenotype slot {} color_index {} does not match rgb8 index {expected}",
                self.slot, self.color_index
            )));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.slot);
        enc.write_u16(self.color_index);
        self.phenotype.encode_into(enc)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            slot: dec.read_u16()?,
            color_index: dec.read_u16()?,
            phenotype: VisualPhenotypeV1::decode_from(dec)?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One genome identity slot in [`PhenotypeTableV1`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenomeSlotV1 {
    pub slot: u16,
    pub genome: GenomeRefV1,
}

impl GenomeSlotV1 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        enc.write_u16(self.slot);
        self.genome.encode_into(enc);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            slot: dec.read_u16()?,
            genome: GenomeRefV1::decode_from(dec)?,
        })
    }
}

/// Compact per-cell slot mapping in [`PhenotypeTableV1`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellPhenotypeSlotV1 {
    pub cell_id: u64,
    pub genome_slot: u16,
    pub phenotype_slot: u16,
}

impl CellPhenotypeSlotV1 {
    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        enc.write_u64(self.cell_id);
        enc.write_u16(self.genome_slot);
        enc.write_u16(self.phenotype_slot);
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        Ok(Self {
            cell_id: dec.read_u64()?,
            genome_slot: dec.read_u16()?,
            phenotype_slot: dec.read_u16()?,
        })
    }
}

/// Compact phenotype/genome slot table covering every live cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhenotypeTableV1 {
    pub snapshot: SnapshotRefV1,
    pub schema_version: u16,
    pub palette_version: u16,
    pub palette: Vec<PhenotypeSlotV1>,
    pub genomes: Vec<GenomeSlotV1>,
    pub cells: Vec<CellPhenotypeSlotV1>,
}

impl PhenotypeTableV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        if self.schema_version != VISUAL_PHENOTYPE_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim_v2_queries.phenotype_table",
                version: self.schema_version,
            });
        }
        if self.palette_version == 0 {
            return Err(ProtocolError::InvalidPayload(
                "phenotype table palette_version must be non-zero".to_owned(),
            ));
        }
        if self.palette.len() > SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_SLOTS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "phenotype_table.palette",
                actual: self.palette.len() as u64,
                limit: SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_SLOTS as u64,
            });
        }
        if self.genomes.len() > SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_SLOTS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "phenotype_table.genomes",
                actual: self.genomes.len() as u64,
                limit: SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_SLOTS as u64,
            });
        }
        if self.cells.len() > SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_CELLS {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "phenotype_table.cells",
                actual: self.cells.len() as u64,
                limit: SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_CELLS as u64,
            });
        }
        validate_strictly_sorted_by(
            &self.palette,
            |entry| entry.phenotype.phenotype_digest,
            "phenotype_table.palette",
        )?;
        for (index, entry) in self.palette.iter().enumerate() {
            entry.validate()?;
            if entry.phenotype.palette_version != self.palette_version {
                return Err(ProtocolError::InvalidPayload(format!(
                    "phenotype slot {index} palette_version {} does not match table palette_version {}",
                    entry.phenotype.palette_version, self.palette_version
                )));
            }
            if usize::from(entry.slot) != index {
                return Err(ProtocolError::InvalidPayload(format!(
                    "phenotype table slot {index} must be dense (found {})",
                    entry.slot
                )));
            }
        }
        validate_strictly_sorted_by(
            &self.genomes,
            |entry| (entry.genome.isa_version, entry.genome.digest),
            "phenotype_table.genomes",
        )?;
        for (index, entry) in self.genomes.iter().enumerate() {
            if usize::from(entry.slot) != index {
                return Err(ProtocolError::InvalidPayload(format!(
                    "phenotype table genome slot {index} must be dense (found {})",
                    entry.slot
                )));
            }
        }
        validate_strictly_sorted_by(&self.cells, |entry| entry.cell_id, "phenotype_table.cells")?;
        for entry in &self.cells {
            if usize::from(entry.genome_slot) >= self.genomes.len() {
                return Err(ProtocolError::InvalidPayload(format!(
                    "cell {} genome_slot {} out of range for {} genomes",
                    entry.cell_id,
                    entry.genome_slot,
                    self.genomes.len()
                )));
            }
            if usize::from(entry.phenotype_slot) >= self.palette.len() {
                return Err(ProtocolError::InvalidPayload(format!(
                    "cell {} phenotype_slot {} out of range for {} palette entries",
                    entry.cell_id,
                    entry.phenotype_slot,
                    self.palette.len()
                )));
            }
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u16(self.schema_version);
        enc.write_u16(self.palette_version);
        enc.write_count_u32(
            self.palette.len(),
            SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_SLOTS,
            "phenotype_table.palette",
        )?;
        for entry in &self.palette {
            entry.encode_into(enc)?;
        }
        enc.write_count_u32(
            self.genomes.len(),
            SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_SLOTS,
            "phenotype_table.genomes",
        )?;
        for entry in &self.genomes {
            entry.encode_into(enc)?;
        }
        enc.write_count_u32(
            self.cells.len(),
            SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_CELLS,
            "phenotype_table.cells",
        )?;
        for entry in &self.cells {
            entry.encode_into(enc);
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let schema_version = dec.read_u16()?;
        if schema_version != VISUAL_PHENOTYPE_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "sim_v2_queries.phenotype_table",
                version: schema_version,
            });
        }
        let palette_version = dec.read_u16()?;
        let palette_count = dec.read_count_u32(
            SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_SLOTS,
            "phenotype_table.palette",
        )?;
        checked_ensure_remaining(dec, palette_count, 56)?;
        let mut palette = Vec::with_capacity(palette_count);
        for _ in 0..palette_count {
            palette.push(PhenotypeSlotV1::decode_from(dec)?);
        }
        let genome_count = dec.read_count_u32(
            SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_SLOTS,
            "phenotype_table.genomes",
        )?;
        checked_ensure_remaining(dec, genome_count, 38)?;
        let mut genomes = Vec::with_capacity(genome_count);
        for _ in 0..genome_count {
            genomes.push(GenomeSlotV1::decode_from(dec)?);
        }
        let cell_count = dec.read_count_u32(
            SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_CELLS,
            "phenotype_table.cells",
        )?;
        checked_ensure_remaining(dec, cell_count, 12)?;
        let mut cells = Vec::with_capacity(cell_count);
        for _ in 0..cell_count {
            cells.push(CellPhenotypeSlotV1::decode_from(dec)?);
        }
        let value = Self {
            snapshot,
            schema_version,
            palette_version,
            palette,
            genomes,
            cells,
        };
        value.validate()?;
        Ok(value)
    }
}
