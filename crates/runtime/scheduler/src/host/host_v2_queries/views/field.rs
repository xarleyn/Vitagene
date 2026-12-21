use super::*;

impl HostCore {
    /// Executes `GetField`.
    ///
    /// DTO tiles are always 64×64 values (`FIELD_TILE_WIDTH/HEIGHT`); a tile
    /// `(chunk_x, chunk_y)` maps to field cells
    /// `[chunk_x*64, chunk_x*64+64) × [chunk_y*64, chunk_y*64+64)` in row-major
    /// `(y, x)` order. Tiles outside the configured field grid are skipped
    /// (non-existent), and cells outside the grid inside a partial edge tile
    /// are encoded as zero padding. `field_id` is the stable `FieldChannel`
    /// index (`0..=6`); `layer` is `0` for base channels and `0..signal_channel_count`
    /// for the `Signal` channel (extra signal species). The full catalog is
    /// attached.
    pub(crate) fn query_field(
        &self,
        query: &GetFieldQueryV1,
    ) -> Result<FieldTilesResultV1, SimV2ErrorV1> {
        let field_id = query.range.field_id;
        let layer = query.range.layer;
        let is_signal = field_id == FieldChannel::Signal.index() as u16
            && usize::from(layer) < self.sim.world().signal_channel_count();
        let channel = if is_signal {
            FieldChannel::Signal
        } else {
            FieldChannel::ALL
                .into_iter()
                .find(|channel| channel.index() as u16 == field_id)
                .filter(|_| layer == 0)
                .ok_or_else(|| {
                    qerr(
                        SimErrorCode::NotFound,
                        false,
                        format!("field_id {field_id} layer {layer} not found"),
                    )
                })?
        };
        let catalog = build_field_catalog(&self.sim);
        let selected = catalog
            .iter()
            .find(|entry| entry.field_id == field_id && entry.layer == layer)
            .cloned()
            .ok_or_else(|| {
                qerr(
                    SimErrorCode::NotFound,
                    false,
                    format!("field_id {field_id} layer {layer} not found"),
                )
            })?;
        let after: Option<(i32, i32)> = match &query.page.cursor {
            Some(cursor) => {
                self.parse_cursor_header(cursor, FIELD_CURSOR_MAGIC, FIELD_CURSOR_LEN, "field")?;
                let stored_field_id = read_cursor_u16(cursor, 44)?;
                let stored_layer = read_cursor_u16(cursor, 46)?;
                let min_x = read_cursor_i32(cursor, 48)?;
                let min_y = read_cursor_i32(cursor, 52)?;
                let max_x = read_cursor_i32(cursor, 56)?;
                let max_y = read_cursor_i32(cursor, 60)?;
                if stored_field_id != field_id
                    || stored_layer != layer
                    || min_x != query.range.min_chunk_x
                    || min_y != query.range.min_chunk_y
                    || max_x != query.range.max_chunk_x
                    || max_y != query.range.max_chunk_y
                {
                    return Err(qerr(
                        SimErrorCode::InvalidPayload,
                        false,
                        "field cursor does not match the requested field range",
                    ));
                }
                let last_x = read_cursor_i32(cursor, 64)?;
                let last_y = read_cursor_i32(cursor, 68)?;
                Some((last_x, last_y))
            }
            None => None,
        };
        let width = i64::from(self.sim.world().width_cells());
        let height = i64::from(self.sim.world().height_cells());
        let tile_side = i64::from(vitagene_protocol::dto::FIELD_TILE_WIDTH as u32);
        let mut keys: Vec<(i32, i32)> = Vec::new();
        for chunk_x in i64::from(query.range.min_chunk_x)..=i64::from(query.range.max_chunk_x) {
            for chunk_y in i64::from(query.range.min_chunk_y)..=i64::from(query.range.max_chunk_y) {
                self.charge_query_work_v2(1)?;
                if chunk_x < 0 || chunk_y < 0 {
                    continue;
                }
                if chunk_x.saturating_mul(tile_side) >= width
                    || chunk_y.saturating_mul(tile_side) >= height
                {
                    continue;
                }
                let key = (chunk_x as i32, chunk_y as i32);
                if after.is_none_or(|last| key > last) {
                    keys.push(key);
                }
            }
        }
        if after.is_some() && keys.is_empty() {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                true,
                "field cursor does not reference a remaining tile",
            ));
        }
        let limit = (query.page.limit as usize).min(SIM_V2_QUERY_MAX_FIELD_TILES);
        let has_more = keys.len() > limit;
        if has_more {
            keys.truncate(limit);
        }
        let field_values = if channel == FieldChannel::Signal && layer > 0 {
            self.sim.world().fields().current_signal(layer as u8)
        } else {
            self.sim.world().fields().current(channel)
        };
        let width_usize = width as usize;
        let mut tiles = Vec::with_capacity(keys.len());
        for &(chunk_x, chunk_y) in &keys {
            self.charge_query_work_v2(64)?;
            let mut values = vec![0i32; vitagene_protocol::dto::FIELD_TILE_VALUES];
            let base_x = i64::from(chunk_x) * tile_side;
            let base_y = i64::from(chunk_y) * tile_side;
            for local_y in 0..vitagene_protocol::dto::FIELD_TILE_HEIGHT {
                let gy = base_y + local_y as i64;
                if gy < 0 || gy >= height {
                    continue;
                }
                for local_x in 0..vitagene_protocol::dto::FIELD_TILE_WIDTH {
                    let gx = base_x + local_x as i64;
                    if gx < 0 || gx >= width {
                        continue;
                    }
                    let source_index = gy as usize * width_usize + gx as usize;
                    if let Some(value) = field_values.get(source_index) {
                        values[local_y * vitagene_protocol::dto::FIELD_TILE_WIDTH + local_x] =
                            value.raw();
                    }
                }
            }
            tiles.push(FieldTileDataV1 {
                chunk_x,
                chunk_y,
                values_q16_16: values,
            });
        }
        let next_cursor = if has_more {
            let Some(last) = tiles.last() else {
                return Err(qerr(
                    SimErrorCode::Internal,
                    false,
                    "field page has more tiles but no last tile",
                ));
            };
            let mut cursor = self.cursor_prefix(FIELD_CURSOR_MAGIC);
            cursor.extend_from_slice(&field_id.to_le_bytes());
            cursor.extend_from_slice(&layer.to_le_bytes());
            cursor.extend_from_slice(&query.range.min_chunk_x.to_le_bytes());
            cursor.extend_from_slice(&query.range.min_chunk_y.to_le_bytes());
            cursor.extend_from_slice(&query.range.max_chunk_x.to_le_bytes());
            cursor.extend_from_slice(&query.range.max_chunk_y.to_le_bytes());
            cursor.extend_from_slice(&last.chunk_x.to_le_bytes());
            cursor.extend_from_slice(&last.chunk_y.to_le_bytes());
            Some(cursor)
        } else {
            None
        };
        let result = FieldTilesResultV1 {
            snapshot: self.current_snapshot(),
            field_id,
            layer,
            channel: selected.channel,
            units: selected.units.clone(),
            scale: selected.scale,
            derived: selected.derived,
            opacity_q16_16: selected.opacity_q16_16,
            range_min_q16_16: selected.range_min_q16_16,
            range_max_q16_16: selected.range_max_q16_16,
            tile_width: vitagene_protocol::dto::FIELD_TILE_WIDTH as u16,
            tile_height: vitagene_protocol::dto::FIELD_TILE_HEIGHT as u16,
            tiles,
            catalog,
            next_cursor,
        };
        result.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid FieldTilesResultV1: {error}"),
            )
        })?;
        Ok(result)
    }
}
