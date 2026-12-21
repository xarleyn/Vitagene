use super::*;

// ---------------------------------------------------------------------------
// Fields / chemistry / organic grids
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vec2RawV2 {
    pub x_raw: i32,
    pub y_raw: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldChannelBufferV2 {
    pub channel_index: u8,
    pub current_raw: Vec<i32>,
    pub next_raw: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldStateV2 {
    pub width: u32,
    pub height: u32,
    pub channels: Vec<FieldChannelBufferV2>,
    pub flow: Vec<Vec2RawV2>,
    pub organic_fuel: Vec<i64>,
    pub organic_detritus: Vec<i64>,
    pub chemistry_cumulative_sinks_raw: Vec<i64>,
}

impl FieldStateV2 {
    pub const fn kind() -> ObjectKind {
        ObjectKind::FieldTile
    }

    pub fn logical_key(&self) -> Vec<u8> {
        Vec::new()
    }

    fn validate(&self) -> Result<(), ProtocolError> {
        if self.width == 0 || self.height == 0 {
            return Err(ProtocolError::InvalidPayload(
                "v2 field state dimensions must be non-zero".to_owned(),
            ));
        }
        let cells = (self.width as u64)
            .checked_mul(self.height as u64)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        if cells > V2_MAX_FIELD_CELLS as u64 {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "field_cells",
                actual: cells,
                limit: V2_MAX_FIELD_CELLS as u64,
            });
        }
        let cells = cells as usize;
        if self.channels.len() < V2_FIELD_CHANNEL_COUNT
            || self.channels.len() > V2_MAX_FIELD_CHANNELS
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 field channel count mismatch".to_owned(),
            ));
        }
        for (index, channel) in self.channels.iter().enumerate() {
            if channel.channel_index as usize != index {
                return Err(ProtocolError::NonCanonicalOrdering("field_channels"));
            }
            if channel.current_raw.len() != cells || channel.next_raw.len() != cells {
                return Err(ProtocolError::InvalidPayload(
                    "v2 field channel length mismatch".to_owned(),
                ));
            }
        }
        if self.flow.len() != cells
            || self.organic_fuel.len() != cells
            || self.organic_detritus.len() != cells
        {
            return Err(ProtocolError::InvalidPayload(
                "v2 field flow/organic grid length mismatch".to_owned(),
            ));
        }
        if self.chemistry_cumulative_sinks_raw.len() != self.channels.len() {
            return Err(ProtocolError::InvalidPayload(
                "v2 chemistry sink count mismatch".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn encode_payload(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut enc = Encoder::with_capacity(1024);
        write_version(&mut enc);
        enc.write_u32(self.width);
        enc.write_u32(self.height);
        enc.write_u8(self.channels.len() as u8);
        for channel in &self.channels {
            enc.write_u8(channel.channel_index);
            write_i32_vec(&mut enc, &channel.current_raw, "field.current")?;
            write_i32_vec(&mut enc, &channel.next_raw, "field.next")?;
        }
        enc.write_count_u32(self.flow.len(), V2_MAX_FIELD_CELLS, "field.flow")?;
        for value in &self.flow {
            enc.write_i32(value.x_raw);
            enc.write_i32(value.y_raw);
        }
        write_i64_vec(&mut enc, &self.organic_fuel, "organic_fuel")?;
        write_i64_vec(&mut enc, &self.organic_detritus, "organic_detritus")?;
        write_i64_vec(
            &mut enc,
            &self.chemistry_cumulative_sinks_raw,
            "chemistry_sinks",
        )?;
        Ok(enc.into_bytes())
    }

    pub fn decode_payload(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut dec = Decoder::new(bytes);
        read_version(&mut dec)?;
        let width = dec.read_u32()?;
        let height = dec.read_u32()?;
        let cell_count = (width as u64)
            .checked_mul(height as u64)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        if cell_count > V2_MAX_FIELD_CELLS as u64 {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "field_cells",
                actual: cell_count,
                limit: V2_MAX_FIELD_CELLS as u64,
            });
        }
        let cells = cell_count as usize;
        let channel_count = usize::from(dec.read_u8()?);
        if !(V2_FIELD_CHANNEL_COUNT..=V2_MAX_FIELD_CHANNELS).contains(&channel_count) {
            return Err(ProtocolError::InvalidPayload(
                "v2 field channel count mismatch".to_owned(),
            ));
        }
        let mut channels = Vec::with_capacity(channel_count);
        for _ in 0..channel_count {
            let channel_index = dec.read_u8()?;
            let current_raw = read_i32_vec(&mut dec, V2_MAX_FIELD_CELLS, "field.current")?;
            let next_raw = read_i32_vec(&mut dec, V2_MAX_FIELD_CELLS, "field.next")?;
            if current_raw.len() != cells || next_raw.len() != cells {
                return Err(ProtocolError::InvalidPayload(
                    "v2 field channel length mismatch".to_owned(),
                ));
            }
            channels.push(FieldChannelBufferV2 {
                channel_index,
                current_raw,
                next_raw,
            });
        }
        let flow_count = dec.read_count_u32(V2_MAX_FIELD_CELLS, "field.flow")?;
        if flow_count != cells {
            return Err(ProtocolError::InvalidPayload(
                "v2 field flow length mismatch".to_owned(),
            ));
        }
        dec.ensure_remaining(flow_count.saturating_mul(8))?;
        let mut flow = Vec::with_capacity(flow_count);
        for _ in 0..flow_count {
            flow.push(Vec2RawV2 {
                x_raw: dec.read_i32()?,
                y_raw: dec.read_i32()?,
            });
        }
        let organic_fuel = read_i64_vec(&mut dec, V2_MAX_FIELD_CELLS, "organic_fuel")?;
        let organic_detritus = read_i64_vec(&mut dec, V2_MAX_FIELD_CELLS, "organic_detritus")?;
        let chemistry_cumulative_sinks_raw =
            read_i64_vec(&mut dec, V2_MAX_FIELD_CHANNELS, "chemistry_sinks")?;
        dec.finish()?;
        let value = Self {
            width,
            height,
            channels,
            flow,
            organic_fuel,
            organic_detritus,
            chemistry_cumulative_sinks_raw,
        };
        value.validate()?;
        Ok(value)
    }
}
