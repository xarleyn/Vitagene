use super::*;

// ---------------------------------------------------------------------------
// Result DTOs: GetField
// ---------------------------------------------------------------------------

/// Metadata catalog entry for one field/layer (`GetField` result).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldCatalogEntryV1 {
    pub field_id: u16,
    pub layer: u16,
    pub channel: SimV2FieldChannel,
    pub units: Option<String>,
    pub scale: SimV2FieldScale,
    pub derived: bool,
    pub opacity_q16_16: u32,
    pub range_min_q16_16: i32,
    pub range_max_q16_16: i32,
}

impl FieldCatalogEntryV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_optional_text(&self.units, SIM_V2_QUERY_MAX_UNITS_BYTES, "field.units")?;
        if self.opacity_q16_16 > 65_536 {
            return Err(ProtocolError::InvalidPayload(format!(
                "field opacity {} out of Q16.16 range 0..=65536",
                self.opacity_q16_16
            )));
        }
        if self.range_min_q16_16 > self.range_max_q16_16 {
            return Err(ProtocolError::InvalidPayload(
                "field range requires min <= max".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.field_id);
        enc.write_u16(self.layer);
        enc.write_u16(self.channel.as_u16());
        write_optional_text(
            enc,
            &self.units,
            SIM_V2_QUERY_MAX_UNITS_BYTES,
            "field.units",
        )?;
        enc.write_u16(self.scale.as_u16());
        enc.write_bool(self.derived);
        enc.write_u32(self.opacity_q16_16);
        enc.write_i32(self.range_min_q16_16);
        enc.write_i32(self.range_max_q16_16);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            field_id: dec.read_u16()?,
            layer: dec.read_u16()?,
            channel: SimV2FieldChannel::from_u16(dec.read_u16()?)?,
            units: read_optional_text(dec, SIM_V2_QUERY_MAX_UNITS_BYTES, "field.units")?,
            scale: SimV2FieldScale::from_u16(dec.read_u16()?)?,
            derived: dec.read_bool()?,
            opacity_q16_16: dec.read_u32()?,
            range_min_q16_16: dec.read_i32()?,
            range_max_q16_16: dec.read_i32()?,
        };
        value.validate()?;
        Ok(value)
    }
}

/// One 64×64 chunk tile of Q16.16 values in a `GetField` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldTileDataV1 {
    pub chunk_x: i32,
    pub chunk_y: i32,
    pub values_q16_16: Vec<i32>,
}

impl FieldTileDataV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        check_fixed_slice_len(
            &self.values_q16_16,
            FIELD_TILE_VALUES,
            "field_tile.values_q16_16",
        )
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_i32(self.chunk_x);
        enc.write_i32(self.chunk_y);
        for &value in &self.values_q16_16 {
            enc.write_i32(value);
        }
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let chunk_x = dec.read_i32()?;
        let chunk_y = dec.read_i32()?;
        checked_ensure_remaining(dec, FIELD_TILE_VALUES, 4)?;
        let mut values_q16_16 = Vec::with_capacity(FIELD_TILE_VALUES);
        for _ in 0..FIELD_TILE_VALUES {
            values_q16_16.push(dec.read_i32()?);
        }
        let value = Self {
            chunk_x,
            chunk_y,
            values_q16_16,
        };
        value.validate()?;
        Ok(value)
    }
}

/// Paginated field tiles plus layer metadata/catalog (`GetField` result).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldTilesResultV1 {
    pub snapshot: SnapshotRefV1,
    pub field_id: u16,
    pub layer: u16,
    pub channel: SimV2FieldChannel,
    pub units: Option<String>,
    pub scale: SimV2FieldScale,
    pub derived: bool,
    pub opacity_q16_16: u32,
    pub range_min_q16_16: i32,
    pub range_max_q16_16: i32,
    pub tile_width: u16,
    pub tile_height: u16,
    pub tiles: Vec<FieldTileDataV1>,
    pub catalog: Vec<FieldCatalogEntryV1>,
    pub next_cursor: Option<Vec<u8>>,
}

impl FieldTilesResultV1 {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.snapshot.validate()?;
        validate_optional_text(&self.units, SIM_V2_QUERY_MAX_UNITS_BYTES, "field.units")?;
        if self.opacity_q16_16 > 65_536 {
            return Err(ProtocolError::InvalidPayload(format!(
                "field opacity {} out of Q16.16 range 0..=65536",
                self.opacity_q16_16
            )));
        }
        if self.range_min_q16_16 > self.range_max_q16_16 {
            return Err(ProtocolError::InvalidPayload(
                "field range requires min <= max".to_owned(),
            ));
        }
        if usize::from(self.tile_width) != FIELD_TILE_WIDTH
            || usize::from(self.tile_height) != FIELD_TILE_HEIGHT
        {
            return Err(ProtocolError::InvalidPayload(format!(
                "field tile bounds {}x{} do not match {FIELD_TILE_WIDTH}x{FIELD_TILE_HEIGHT}",
                self.tile_width, self.tile_height
            )));
        }
        if self.tiles.len() > SIM_V2_QUERY_MAX_FIELD_TILES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "field.tiles",
                actual: self.tiles.len() as u64,
                limit: SIM_V2_QUERY_MAX_FIELD_TILES as u64,
            });
        }
        validate_strictly_sorted_by(&self.tiles, |t| (t.chunk_x, t.chunk_y), "field.tiles")?;
        for tile in &self.tiles {
            tile.validate()?;
        }
        if self.catalog.len() > SIM_V2_QUERY_MAX_FIELD_CATALOG {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "field.catalog",
                actual: self.catalog.len() as u64,
                limit: SIM_V2_QUERY_MAX_FIELD_CATALOG as u64,
            });
        }
        validate_strictly_sorted_by(&self.catalog, |e| (e.field_id, e.layer), "field.catalog")?;
        for entry in &self.catalog {
            entry.validate()?;
        }
        validate_optional_non_empty_bytes(&self.next_cursor, SIM_MAX_CURSOR_BYTES, "next_cursor")
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.snapshot.encode_into(enc)?;
        enc.write_u16(self.field_id);
        enc.write_u16(self.layer);
        enc.write_u16(self.channel.as_u16());
        write_optional_text(
            enc,
            &self.units,
            SIM_V2_QUERY_MAX_UNITS_BYTES,
            "field.units",
        )?;
        enc.write_u16(self.scale.as_u16());
        enc.write_bool(self.derived);
        enc.write_u32(self.opacity_q16_16);
        enc.write_i32(self.range_min_q16_16);
        enc.write_i32(self.range_max_q16_16);
        enc.write_u16(self.tile_width);
        enc.write_u16(self.tile_height);
        enc.write_count_u32(
            self.tiles.len(),
            SIM_V2_QUERY_MAX_FIELD_TILES,
            "field.tiles",
        )?;
        for tile in &self.tiles {
            tile.encode_into(enc)?;
        }
        enc.write_count_u32(
            self.catalog.len(),
            SIM_V2_QUERY_MAX_FIELD_CATALOG,
            "field.catalog",
        )?;
        for entry in &self.catalog {
            entry.encode_into(enc)?;
        }
        write_option_cursor(enc, &self.next_cursor)
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let snapshot = SnapshotRefV1::decode_from(dec)?;
        let field_id = dec.read_u16()?;
        let layer = dec.read_u16()?;
        let channel = SimV2FieldChannel::from_u16(dec.read_u16()?)?;
        let units = read_optional_text(dec, SIM_V2_QUERY_MAX_UNITS_BYTES, "field.units")?;
        let scale = SimV2FieldScale::from_u16(dec.read_u16()?)?;
        let derived = dec.read_bool()?;
        let opacity_q16_16 = dec.read_u32()?;
        let range_min_q16_16 = dec.read_i32()?;
        let range_max_q16_16 = dec.read_i32()?;
        let tile_width = dec.read_u16()?;
        let tile_height = dec.read_u16()?;
        let tile_count = dec.read_count_u32(SIM_V2_QUERY_MAX_FIELD_TILES, "field.tiles")?;
        let tile_min_bytes = FIELD_TILE_VALUES
            .checked_mul(4)
            .and_then(|n| n.checked_add(8))
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        checked_ensure_remaining(dec, tile_count, tile_min_bytes)?;
        let mut tiles = Vec::with_capacity(tile_count);
        for _ in 0..tile_count {
            tiles.push(FieldTileDataV1::decode_from(dec)?);
        }
        let catalog_count = dec.read_count_u32(SIM_V2_QUERY_MAX_FIELD_CATALOG, "field.catalog")?;
        checked_ensure_remaining(dec, catalog_count, 21)?;
        let mut catalog = Vec::with_capacity(catalog_count);
        for _ in 0..catalog_count {
            catalog.push(FieldCatalogEntryV1::decode_from(dec)?);
        }
        let next_cursor = read_option_cursor(dec)?;
        let value = Self {
            snapshot,
            field_id,
            layer,
            channel,
            units,
            scale,
            derived,
            opacity_q16_16,
            range_min_q16_16,
            range_max_q16_16,
            tile_width,
            tile_height,
            tiles,
            catalog,
            next_cursor,
        };
        value.validate()?;
        Ok(value)
    }
}
