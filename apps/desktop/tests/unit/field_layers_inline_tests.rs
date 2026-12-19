use super::*;
use vitagene_protocol::sim::SnapshotRefV1;
use vitagene_protocol::sim_v2_queries::{FieldTileDataV1, SimV2FieldChannel};

const TEST_BRANCH: BranchId = BranchId::from_bytes(*b"field-test-br001");

fn test_tiles(tick: u64) -> FieldTilesResultV1 {
    let mut values = vec![0i32; 64 * 64];
    for y in 0..64 {
        for x in 0..64 {
            values[y * 64 + x] = if (x + y) % 2 == 0 { 0 } else { 65_536 };
        }
    }
    FieldTilesResultV1 {
        snapshot: SnapshotRefV1 {
            world_epoch: 0,
            branch_id: TEST_BRANCH,
            tick,
            revision: 3,
            snapshot_token: None,
        },
        field_id: 0,
        layer: 0,
        channel: SimV2FieldChannel::Light,
        units: Some("Q16.16 fraction".to_owned()),
        scale: SimV2FieldScale::Absolute,
        derived: false,
        opacity_q16_16: 0x6000,
        range_min_q16_16: 0,
        range_max_q16_16: 65_536,
        tile_width: 64,
        tile_height: 64,
        tiles: vec![FieldTileDataV1 {
            chunk_x: 0,
            chunk_y: 0,
            values_q16_16: values,
        }],
        catalog: Vec::new(),
        next_cursor: None,
    }
}

#[test]
fn default_layers_toggle_limit_and_clear() {
    let mut state = FieldLayerState::default();
    assert_eq!(state.selected, vec![0, 1]);
    assert!(state.is_selected(0) && state.is_selected(1));
    // Third layer is refused with an explicit notice, never silently evicts.
    assert!(!state.toggle(2));
    assert!(state.limit_notice);
    assert_eq!(state.selected, vec![0, 1]);
    // Deselect + select another works in deterministic sorted order.
    assert!(state.toggle(0));
    assert!(!state.limit_notice);
    assert!(state.toggle(3));
    assert_eq!(state.selected, vec![1, 3]);
    assert!(state.clear());
    assert!(state.selected.is_empty());
    assert!(!state.clear());
}

#[test]
fn render_layer_from_tiles_stitches_and_clips_to_world_cells() {
    let result = test_tiles(7);
    let layer = render_field_layer_from_tiles(&result, 32).expect("layer converts");
    assert_eq!(layer.width, 32);
    assert_eq!(layer.height, 32);
    assert_eq!(layer.values.len(), 32 * 32);
    assert_eq!(layer.values[0], 0);
    assert_eq!(layer.values[1], 255);
    assert_eq!(layer.field_id, 0);
    assert_eq!(layer.channel, SimV2FieldChannel::Light.as_u16());
    assert_eq!(layer.tick, 7);
    assert_eq!(layer.units, "Q16.16 fraction");
    assert_eq!(layer.range, FieldRange::new(0, 65_536));
    assert_eq!(layer.bounds, WorldRect::new(0.0, 0.0, 32.0, 32.0));
    assert!((layer.opacity - 0.375).abs() < 1e-4);
    // Empty tiles are honestly unavailable rather than zero-filled.
    let mut empty = result;
    empty.tiles.clear();
    assert!(render_field_layer_from_tiles(&empty, 32).is_none());
}

#[test]
fn field_tile_range_is_clipped_to_protocol_limit() {
    let range = field_tile_range_for_world(256, 0, 0).expect("256x256 range");
    assert_eq!(range.max_chunk_x, 3);
    assert_eq!(range.max_chunk_y, 3);
    assert_eq!(field_range_tile_count(&range), 16);
    assert!(range.validate().is_ok());

    let max = field_tile_range_for_world(1024, 6, 0).expect("1024x1024 range");
    assert_eq!(max.max_chunk_x, 15);
    assert_eq!(field_range_tile_count(&max), 256);
    assert!(max.validate().is_ok());

    // Beyond 16x16 chunks the protocol range limit (>256 tiles) is hit:
    // report an explicit error instead of sending an invalid range.
    let too_big = field_tile_range_for_world(1088, 0, 0).unwrap_err();
    assert!(too_big.contains("256"), "{too_big}");
    assert!(field_tile_range_for_world(0, 0, 0).is_err());
}

#[test]
fn request_scheduling_throttles_running_and_refetches_on_pause_or_toggle() {
    let mut state = FieldLayerState::default();
    let key = |field_id, tick| FieldRequestKey {
        world_epoch: 0,
        branch_id: TEST_BRANCH,
        tick,
        revision: 0,
        field_id,
    };
    // First tick: both default layers requested.
    assert_eq!(
        state.fields_to_request(0, TEST_BRANCH, 10, 0, true, 10),
        vec![0, 1]
    );
    state.mark_requested(0, key(0, 10));
    state.mark_requested(1, key(1, 10));
    // Same/next ticks inside the 30-tick running window: no new requests.
    assert!(
        state
            .fields_to_request(0, TEST_BRANCH, 11, 0, true, 11)
            .is_empty()
    );
    assert!(
        state
            .fields_to_request(0, TEST_BRANCH, 39, 0, true, 39)
            .is_empty()
    );
    // After the throttle window a refresh is requested again.
    assert_eq!(
        state.fields_to_request(0, TEST_BRANCH, 40, 0, true, 40),
        vec![0, 1]
    );
    // Paused/step fetches immediately on a new tick.
    assert_eq!(
        state.fields_to_request(0, TEST_BRANCH, 11, 0, false, 11),
        vec![0, 1]
    );
    // While a request is in flight no duplicate queries are issued.
    state.mark_pending(99, 0);
    assert!(
        state
            .fields_to_request(0, TEST_BRANCH, 41, 0, false, 41)
            .is_empty()
    );
    assert_eq!(state.take_pending(99), Some(0));
    // Layer result satisfies fresh request at the same frame tick.
    let layer = render_field_layer_from_tiles(&test_tiles(41), 32).unwrap();
    assert!(state.apply_layer(0, layer));
    let fields = state.fields_to_request(0, TEST_BRANCH, 41, 0, false, 41);
    assert_eq!(fields, vec![1]);
}
