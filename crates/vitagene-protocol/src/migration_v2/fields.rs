use super::*;

pub(super) fn build_fields(
    snapshot: &WorldSnapshot,
    width_cells_u32: u32,
    height_cells_u32: u32,
    push: &mut impl FnMut(&str, String),
) -> FieldStateV2 {
    let cells_count_u64 = u64::from(width_cells_u32).checked_mul(u64::from(height_cells_u32));
    let cells_count = match cells_count_u64 {
        Some(n) if n <= V2_MAX_CELLS as u64 => n as usize,
        _ => {
            push(
                "field_state",
                "world field grid cell count overflows v2 limits".to_owned(),
            );
            0
        }
    };
    let mut channels: Vec<FieldChannelBufferV2> = (0..V2_FIELD_CHANNEL_COUNT as u8)
        .map(|channel_index| FieldChannelBufferV2 {
            channel_index,
            current_raw: vec![0i32; cells_count],
            next_raw: vec![0i32; cells_count],
        })
        .collect();
    let mut seen_tiles: BTreeSet<(u16, i32, i32)> = BTreeSet::new();
    let mut any_field_id = false;
    for tile in &snapshot.field_tiles {
        if tile.field_id != 0 {
            any_field_id = true;
        }
        let layer = usize::from(tile.layer);
        if layer >= V2_FIELD_CHANNEL_COUNT {
            push(
                "FieldTileV1.layer",
                format!("tile layer {} exceeds v2 channel count", tile.layer),
            );
            continue;
        }
        if tile.values_q16_16.len() != FIELD_TILE_VALUES {
            push(
                "FieldTileV1.values_q16_16",
                format!(
                    "tile has {} values, expected {FIELD_TILE_VALUES}",
                    tile.values_q16_16.len()
                ),
            );
            continue;
        }
        if !seen_tiles.insert((tile.layer, tile.chunk_x, tile.chunk_y)) {
            push(
                "FieldTileV1",
                format!(
                    "duplicate tile layer {} at ({}, {})",
                    tile.layer, tile.chunk_x, tile.chunk_y
                ),
            );
            continue;
        }
        let x0 = i64::from(tile.chunk_x) * FIELD_TILE_WIDTH as i64;
        let y0 = i64::from(tile.chunk_y) * FIELD_TILE_HEIGHT as i64;
        if x0 < 0
            || y0 < 0
            || x0 + FIELD_TILE_WIDTH as i64 > i64::from(width_cells_u32)
            || y0 + FIELD_TILE_HEIGHT as i64 > i64::from(height_cells_u32)
        {
            push(
                "FieldTileV1.chunk_x/chunk_y",
                format!(
                    "tile ({}, {}) at ({x0}, {y0}) lies outside v2 field {width_cells_u32}x{height_cells_u32}",
                    tile.chunk_x, tile.chunk_y
                ),
            );
            continue;
        }
        let x0 = x0 as usize;
        let y0 = y0 as usize;
        let width = width_cells_u32 as usize;
        for ty in 0..FIELD_TILE_HEIGHT {
            for tx in 0..FIELD_TILE_WIDTH {
                let dst = (y0 + ty) * width + (x0 + tx);
                let value = tile.values_q16_16[ty * FIELD_TILE_WIDTH + tx];
                if let Some(ch) = channels.get_mut(layer) {
                    ch.current_raw[dst] = value;
                    ch.next_raw[dst] = value;
                }
            }
        }
    }
    if any_field_id {
        push(
            "FieldTileV1.field_id",
            "non-zero field_id has no lossless v2 field representation".to_owned(),
        );
    }
    FieldStateV2 {
        width: width_cells_u32,
        height: height_cells_u32,
        channels,
        flow: vec![Vec2RawV2 { x_raw: 0, y_raw: 0 }; cells_count],
        organic_fuel: vec![0; cells_count],
        organic_detritus: vec![0; cells_count],
        chemistry_cumulative_sinks_raw: vec![0; V2_FIELD_CHANNEL_COUNT],
    }
}
