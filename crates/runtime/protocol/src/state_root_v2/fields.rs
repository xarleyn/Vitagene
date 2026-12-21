//! Canonical dense logical field blocks (`64×64`, fixed specification
//! constant) and field metadata extraction for `StateRootHash` v2.

use crate::canonical::Encoder;
use crate::snapshot_v2::{FieldChannelBufferV2, FieldStateV2};
use crate::state_root_v2::{
    FIELD_LAYER_FLOW, FIELD_LAYER_ORGANIC_DETRITUS, FIELD_LAYER_ORGANIC_FUEL, LogicalKeyV2,
    STATE_ROOT_V2_FIELD_BLOCK_HEIGHT, STATE_ROOT_V2_FIELD_BLOCK_WIDTH, StateRootCollectionKind,
    StateRootV2Error, field_layer_channel_current,
};

use super::snapshot::{LogicalLeaves, put};

pub(super) fn encode_field_state(fields: &FieldStateV2) -> Result<Vec<u8>, StateRootV2Error> {
    let mut enc = Encoder::with_capacity(64);
    enc.write_u32(fields.width);
    enc.write_u32(fields.height);
    let channel_count = u8::try_from(fields.channels.len())
        .map_err(|_| StateRootV2Error::LengthOverflow("field.channels"))?;
    enc.write_u8(channel_count);
    let sink_count = u32::try_from(fields.chemistry_cumulative_sinks_raw.len())
        .map_err(|_| StateRootV2Error::LengthOverflow("field.sinks"))?;
    enc.write_u32(sink_count);
    for sink in &fields.chemistry_cumulative_sinks_raw {
        enc.write_i64(*sink);
    }
    Ok(enc.into_bytes())
}

pub(super) fn collect_field_blocks(
    fields: &FieldStateV2,
    leaves: &mut LogicalLeaves,
) -> Result<(), StateRootV2Error> {
    if fields.width == 0 || fields.height == 0 {
        return Err(StateRootV2Error::InvalidLogicalState(
            "field dimensions must be non-zero".into(),
        ));
    }
    let cells = (fields.width as u64)
        .checked_mul(fields.height as u64)
        .ok_or(StateRootV2Error::LengthOverflow("field.cells"))?;
    if cells > crate::snapshot_v2::V2_MAX_CELLS as u64 {
        return Err(StateRootV2Error::LengthOverflow("field.cells"));
    }
    let blocks_x = fields.width.div_ceil(STATE_ROOT_V2_FIELD_BLOCK_WIDTH);
    let blocks_y = fields.height.div_ceil(STATE_ROOT_V2_FIELD_BLOCK_HEIGHT);

    for channel in &fields.channels {
        collect_channel_blocks(
            leaves,
            fields,
            channel,
            field_layer_channel_current(u16::from(channel.channel_index)),
            blocks_x,
            blocks_y,
        )?;
    }
    for block_y in 0..blocks_y {
        for block_x in 0..blocks_x {
            let key = LogicalKeyV2::FieldBlock {
                layer: FIELD_LAYER_FLOW,
                block_y: i64::from(block_y),
                block_x: i64::from(block_x),
            };
            let value = collect_blocks_flow(fields, fields.width, block_x, block_y);
            put(leaves, StateRootCollectionKind::FieldBlock, key, value)?;

            let key = LogicalKeyV2::FieldBlock {
                layer: FIELD_LAYER_ORGANIC_FUEL,
                block_y: i64::from(block_y),
                block_x: i64::from(block_x),
            };
            let value = collect_blocks_i64(
                &fields.organic_fuel,
                fields.width,
                fields.height,
                block_x,
                block_y,
            );
            put(leaves, StateRootCollectionKind::FieldBlock, key, value)?;

            let key = LogicalKeyV2::FieldBlock {
                layer: FIELD_LAYER_ORGANIC_DETRITUS,
                block_y: i64::from(block_y),
                block_x: i64::from(block_x),
            };
            let value = collect_blocks_i64(
                &fields.organic_detritus,
                fields.width,
                fields.height,
                block_x,
                block_y,
            );
            put(leaves, StateRootCollectionKind::FieldBlock, key, value)?;
        }
    }
    Ok(())
}

fn collect_channel_blocks(
    leaves: &mut LogicalLeaves,
    fields: &FieldStateV2,
    channel: &FieldChannelBufferV2,
    layer: u16,
    blocks_x: u32,
    blocks_y: u32,
) -> Result<(), StateRootV2Error> {
    for block_y in 0..blocks_y {
        for block_x in 0..blocks_x {
            let key = LogicalKeyV2::FieldBlock {
                layer,
                block_y: i64::from(block_y),
                block_x: i64::from(block_x),
            };
            let value = collect_blocks_i32(
                &channel.current_raw,
                fields.width,
                fields.height,
                block_x,
                block_y,
            );
            put(leaves, StateRootCollectionKind::FieldBlock, key, value)?;

            let key = LogicalKeyV2::FieldBlock {
                layer: layer + 1,
                block_y: i64::from(block_y),
                block_x: i64::from(block_x),
            };
            let value = collect_blocks_i32(
                &channel.next_raw,
                fields.width,
                fields.height,
                block_x,
                block_y,
            );
            put(leaves, StateRootCollectionKind::FieldBlock, key, value)?;
        }
    }
    Ok(())
}

fn block_bounds(width: u32, height: u32, block_x: u32, block_y: u32) -> (u32, u32, u32, u32) {
    let x0 = block_x * STATE_ROOT_V2_FIELD_BLOCK_WIDTH;
    let y0 = block_y * STATE_ROOT_V2_FIELD_BLOCK_HEIGHT;
    let x1 = (x0 + STATE_ROOT_V2_FIELD_BLOCK_WIDTH).min(width);
    let y1 = (y0 + STATE_ROOT_V2_FIELD_BLOCK_HEIGHT).min(height);
    (x0, y0, x1, y1)
}

fn collect_blocks_i32(
    values: &[i32],
    width: u32,
    height: u32,
    block_x: u32,
    block_y: u32,
) -> Vec<u8> {
    let (x0, y0, x1, y1) = block_bounds(width, height, block_x, block_y);
    let mut out = Vec::with_capacity(
        ((x1 - x0) as usize)
            .saturating_mul((y1 - y0) as usize)
            .saturating_mul(4),
    );
    for y in y0..y1 {
        let row = (y as usize) * (width as usize);
        for x in x0..x1 {
            out.extend_from_slice(&values[row + x as usize].to_le_bytes());
        }
    }
    out
}

fn collect_blocks_i64(
    values: &[i64],
    width: u32,
    height: u32,
    block_x: u32,
    block_y: u32,
) -> Vec<u8> {
    let (x0, y0, x1, y1) = block_bounds(width, height, block_x, block_y);
    let mut out = Vec::with_capacity(
        ((x1 - x0) as usize)
            .saturating_mul((y1 - y0) as usize)
            .saturating_mul(8),
    );
    for y in y0..y1 {
        let row = (y as usize) * (width as usize);
        for x in x0..x1 {
            out.extend_from_slice(&values[row + x as usize].to_le_bytes());
        }
    }
    out
}

fn collect_blocks_flow(fields: &FieldStateV2, width: u32, block_x: u32, block_y: u32) -> Vec<u8> {
    let height = fields.height;
    let (x0, y0, x1, y1) = block_bounds(width, height, block_x, block_y);
    let mut out = Vec::with_capacity(
        ((x1 - x0) as usize)
            .saturating_mul((y1 - y0) as usize)
            .saturating_mul(8),
    );
    for y in y0..y1 {
        let row = (y as usize) * (width as usize);
        for x in x0..x1 {
            let flow = fields.flow[row + x as usize];
            out.extend_from_slice(&flow.x_raw.to_le_bytes());
            out.extend_from_slice(&flow.y_raw.to_le_bytes());
        }
    }
    out
}
