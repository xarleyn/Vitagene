use super::*;
use vitagene_protocol::sim_v2_queries::SIM_V2_QUERY_MAX_FIELD_TILES;

#[test]
fn uniform_tiles_need_no_value_arrays_even_at_the_protocol_limit() {
    let tile = FieldTileDataV1 {
        chunk_x: 0,
        chunk_y: 1,
        values_q16_16: vec![i32::MIN; FIELD_TILE_VALUES],
    };
    let page: Box<[_]> = (0..SIM_V2_QUERY_MAX_FIELD_TILES)
        .map(|_| CachedTile::pack(&tile))
        .collect();
    assert!(page.iter().all(|cached| {
        matches!(cached.values, TileValues::Constant(i32::MIN)) && cached.unpack() == tile
    }));
    // Even the largest uniform page takes less tile storage than one raw tile.
    assert!(size_of_val(&*page) < size_of_val(&*tile.values_q16_16));
}

#[test]
fn mixed_tiles_preserve_signs_and_fall_back_before_runs_exceed_raw_size() {
    let mut values = vec![0; FIELD_TILE_VALUES];
    values[0] = i32::MAX;
    values[1] = -1;
    values[FIELD_TILE_VALUES - 1] = i32::MIN;
    let packed = TileValues::pack(&values);
    let TileValues::Runs(runs) = &packed else {
        panic!("expected sparse runs");
    };
    assert_eq!(runs.len(), 4);
    assert_eq!(packed.unpack(), values);

    // One extra run crosses the exact break-even point.
    let threshold = size_of_val(&*values) / size_of::<Run>();
    for (i, value) in values.iter_mut().enumerate() {
        *value = i.min(threshold - 2) as i32;
    }
    let packed = TileValues::pack(&values);
    assert!(matches!(packed, TileValues::Runs(_)));
    assert_eq!(packed.unpack(), values);
    values[FIELD_TILE_VALUES - 1] = -1;
    let raw = TileValues::pack(&values);
    assert!(matches!(raw, TileValues::Raw(_)));
    assert_eq!(raw.unpack(), values);
}
