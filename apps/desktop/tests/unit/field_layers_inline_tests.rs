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
fn paused_busy_uses_two_delayed_retries_and_keeps_each_failure_visible() {
    use crate::sim_bridge::{SimBridge, V2BridgeError, V2Reply};
    use vitagene_protocol::sim::SimErrorCode;
    use vitagene_protocol::sim_v2::SimV2ErrorV1;

    let mut app = gpui::TestApp::new();
    let mut window = app.open_window(|window, cx| {
        crate::DesktopRuntime::new_for_test(window, cx, SimBridge::spawn_demo(1))
    });
    window.update(|rt, _, _| {
        let key = |field_id| FieldRequestKey {
            world_epoch: 0,
            branch_id: TEST_BRANCH,
            tick: 7,
            revision: 3,
            field_id,
        };
        let due = |state: &mut FieldLayerState, now, running| {
            state.fields_to_request(0, TEST_BRANCH, 7, 3, running, now)
        };
        let mut now = Instant::now();
        rt.field_layers.mark_requested(0, key(0));
        for (request_id, delay) in [(31, 120), (32, 240), (33, 0)] {
            rt.field_layers.mark_requested(1, key(1));
            rt.field_layers.mark_pending(request_id, 1);
            assert!(due(&mut rt.field_layers, now, false).is_empty());
            rt.handle_v2_reply(
                V2Reply {
                    request_id,
                    result: Err(V2BridgeError::V2(SimV2ErrorV1::core(
                        SimErrorCode::Busy,
                        true,
                        "worker busy",
                    ))),
                },
                now,
            );
            if delay > 0 {
                assert!(rt.field_layers.loading());
                assert!(!rt.field_layers.busy_exhausted(1));
                now += Duration::from_millis(delay);
                let early = now - Duration::from_millis(1);
                assert!(due(&mut rt.field_layers, early, false).is_empty());
                assert!(due(&mut rt.field_layers, now, true).is_empty());
                assert_eq!(due(&mut rt.field_layers, now, false), [1]);
            }
        }
        // Success on the other layer cannot hide the terminal Busy message.
        let layer = render_field_layer_from_tiles(&test_tiles(7), 32).unwrap();
        assert!(rt.field_layers.apply_layer(key(0), layer));
        assert!(rt.field_layers.busy_exhausted(1));
        assert!(!rt.field_layers.loading());
        now += Duration::from_secs(60);
        assert!(due(&mut rt.field_layers, now, false).is_empty());
        assert!(rt.field_layers.toggle(1));
        assert!(rt.field_layers.toggle(1));
        assert!(!rt.field_layers.busy_exhausted(1));
        assert_eq!(due(&mut rt.field_layers, now, false), [1]);
    });
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn busy_backoff_ends_on_success_or_snapshot_change() {
    let mut state = FieldLayerState::default();
    let key = FieldRequestKey {
        world_epoch: 0,
        branch_id: TEST_BRANCH,
        tick: 7,
        revision: 3,
        field_id: 0,
    };
    let now = Instant::now();
    state.mark_requested(0, key);
    state.record_busy(0, now);
    let layer = render_field_layer_from_tiles(&test_tiles(7), 32).unwrap();
    assert!(state.apply_layer(key, layer));
    assert!(!state.loading());
    let later = now + Duration::from_secs(1);
    assert_eq!(
        state.fields_to_request(0, TEST_BRANCH, 7, 3, false, later),
        [1]
    );

    state.record_busy(0, later);
    assert_eq!(
        state.fields_to_request(0, TEST_BRANCH, 7, 4, false, later),
        [0, 1]
    );
    assert!(!state.loading());
    state.mark_requested(0, FieldRequestKey { revision: 4, ..key });
    state.record_busy(0, later);
    state.reset_context();
    assert!(!state.loading());
}

#[test]
fn request_scheduling_throttles_running_and_refetches_on_pause_or_toggle() {
    let mut state = FieldLayerState::default();
    let now = Instant::now();
    let key = |field_id, tick| FieldRequestKey {
        world_epoch: 0,
        branch_id: TEST_BRANCH,
        tick,
        revision: tick,
        field_id,
    };
    // First tick: both default layers requested.
    assert_eq!(
        state.fields_to_request(0, TEST_BRANCH, 10, 10, true, now),
        vec![0, 1]
    );
    state.mark_requested(0, key(0, 10));
    state.mark_requested(1, key(1, 10));
    // Same/next ticks inside the 30-tick running window: no new requests.
    assert!(
        state
            .fields_to_request(0, TEST_BRANCH, 11, 11, true, now)
            .is_empty()
    );
    assert!(
        state
            .fields_to_request(0, TEST_BRANCH, 39, 39, true, now)
            .is_empty()
    );
    // After the throttle window a refresh is requested again.
    assert_eq!(
        state.fields_to_request(0, TEST_BRANCH, 40, 40, true, now),
        vec![0, 1]
    );
    // Paused/step fetches immediately on a new tick.
    assert_eq!(
        state.fields_to_request(0, TEST_BRANCH, 11, 11, false, now),
        vec![0, 1]
    );
    // While a request is in flight no duplicate queries are issued.
    state.mark_pending(99, 0);
    assert!(
        state
            .fields_to_request(0, TEST_BRANCH, 41, 41, false, now)
            .is_empty()
    );
    assert_eq!(state.take_pending(99), Some(0));
    // Layer result satisfies fresh request at the same frame tick.
    let layer = render_field_layer_from_tiles(&test_tiles(41), 32).unwrap();
    assert!(state.apply_layer(key(0, 41), layer));
    let fields = state.fields_to_request(0, TEST_BRANCH, 41, 41, false, now);
    assert_eq!(fields, vec![1]);
    for running in [true, false] {
        assert_eq!(
            state.fields_to_request(0, TEST_BRANCH, 41, 42, running, now),
            vec![0, 1]
        );
    }
}

#[test]
fn rectangular_grid_clips_both_axes_and_scales_world_bounds() {
    let grid = FieldGrid::from_geometry(&WorldGeometryV2 {
        width_cells: 131,
        height_cells: 66,
        cell_size_raw: V2_Q16_ONE_RAW * 3 / 2,
        chunk_size: 16,
        boundary_toroidal: true,
        spatial_cell_size_raw: V2_Q16_ONE_RAW / 2,
    });
    let range = grid.tile_range(6, 2).unwrap();
    assert_eq!((range.field_id, range.layer), (6, 2));
    assert_eq!((range.min_chunk_x, range.min_chunk_y), (0, 0));
    assert_eq!((range.max_chunk_x, range.max_chunk_y), (2, 1));

    // Use a unique pattern across each seam. The host pads both edge tiles.
    let mut result = test_tiles(91);
    result.tiles.clear();
    result.range_max_q16_16 = 255;
    for chunk_x in 0..=2 {
        for chunk_y in 0..=1 {
            let mut values = vec![0; 64 * 64];
            for y in 0..64 {
                for x in 0..64 {
                    let gx = chunk_x * 64 + x;
                    let gy = chunk_y * 64 + y;
                    if gx < 131 && gy < 66 {
                        values[y * 64 + x] = ((gy * 131 + gx) % 251) as i32;
                    }
                }
            }
            result.tiles.push(FieldTileDataV1 {
                chunk_x: chunk_x as i32,
                chunk_y: chunk_y as i32,
                values_q16_16: values,
            });
        }
    }
    let layer = grid.render_layer(&result).unwrap();
    assert_eq!((layer.width, layer.height, layer.tick), (131, 66, 91));
    assert_eq!(layer.bounds, WorldRect::new(0.0, 0.0, 196.5, 99.0));
    assert_eq!(layer.values.len(), 131 * 66);
    for (index, &value) in layer.values.iter().enumerate() {
        assert_eq!(value, (index % 251) as u8, "field cell {index}");
    }
}

#[test]
fn rejects_missing_duplicate_out_of_grid_and_partial_tiles() {
    let grid = FieldGrid {
        width: 3,
        height: 65,
        cell_size_raw: V2_Q16_ONE_RAW / 2,
    };
    let mut result = test_tiles(7);
    assert!(grid.render_layer(&result).is_none());
    result.tiles.push(result.tiles[0].clone());
    assert!(grid.render_layer(&result).is_none());
    for (x, y) in [(0, 2), (1, 0), (i32::MAX, 1), (-1, 0), (0, -1)] {
        result.tiles[1].chunk_x = x;
        result.tiles[1].chunk_y = y;
        assert!(grid.render_layer(&result).is_none(), "tile ({x}, {y})");
    }
    result.tiles[1].chunk_x = 0;
    result.tiles[1].chunk_y = 1;
    let layer = grid.render_layer(&result).unwrap();
    assert_eq!(layer.bounds, WorldRect::new(0.0, 0.0, 1.5, 32.5));
    result.next_cursor = Some(vec![1]);
    assert!(grid.render_layer(&result).is_none());
    result.next_cursor = None;
    result.tile_width = 32;
    assert!(grid.render_layer(&result).is_none());
    result.tile_width = 64;
    result.tiles[1].values_q16_16.pop();
    assert!(grid.render_layer(&result).is_none());
}

#[test]
fn validates_rectangular_protocol_and_world_limits_before_allocating() {
    let grid = |width, height, cell_size_raw| FieldGrid {
        width,
        height,
        cell_size_raw,
    };
    let one = V2_Q16_ONE_RAW;
    for (w, h) in [(16_384, 64), (64, 16_384), (2_048, 512)] {
        let range = grid(w, h, one).tile_range(1, 0).unwrap();
        assert_eq!(field_range_tile_count(&range), 256);
    }
    let result = test_tiles(1);
    for invalid in [
        grid(0, 1, one),
        grid(1, 0, one),
        grid(3, 5, 0),
        grid(3, 5, -one),
        grid(2, 1, i32::MAX),
        grid(1, 2, i32::MAX),
        grid(16_385, 1, one),
        grid(64, 16_385, one),
        grid(2_048, 513, one),
        grid(u32::MAX, u32::MAX, one),
    ] {
        assert!(invalid.tile_range(0, 0).is_err(), "{invalid:?}");
        assert!(invalid.render_layer(&result).is_none(), "{invalid:?}");
    }
}

#[test]
fn field_pixel_limit_counts_area_and_resets_with_world_context() {
    let grid = FieldGrid {
        width: 512,
        height: 512,
        cell_size_raw: V2_Q16_ONE_RAW,
    };
    assert!(!grid.exceeds_pixel_limit());
    let rectangular = FieldGrid {
        width: 1024,
        height: 256,
        ..grid
    };
    assert!(!rectangular.exceeds_pixel_limit());
    let previously_oversized = FieldGrid {
        width: 513,
        height: 128,
        ..grid
    };
    assert!(!previously_oversized.exceeds_pixel_limit());
    let oversized = FieldGrid { width: 513, ..grid };
    assert!(oversized.tile_range(0, 0).is_ok());
    assert!(oversized.exceeds_pixel_limit());
    let mut state = FieldLayerState {
        oversized_grid: Some(oversized),
        ..Default::default()
    };
    assert!(
        state
            .fields_to_request(0, TEST_BRANCH, 8, 8, true, Instant::now())
            .is_empty()
    );
    state.reset_context();
    assert_eq!(
        state.fields_to_request(1, TEST_BRANCH, 0, 0, false, Instant::now()),
        [0, 1]
    );
}

#[test]
fn full_512_grid_fits_one_protocol_page_and_preserves_every_tile_seam() {
    use vitagene_protocol::dto::FIELD_TILE_VALUES;
    use vitagene_protocol::sim_v2_queries::{SIM_V2_QUERY_MAX_MESSAGE_BYTES, SimV2QueryResultV1};

    let grid = FieldGrid::square(512);
    let range = grid.tile_range(0, 0).unwrap();
    assert_eq!(field_range_tile_count(&range), 64);
    assert!(field_range_tile_count(&range) * 4 <= u64::from(FIELD_QUERY_PAGE_LIMIT));
    let mut result = test_tiles(7);
    result.range_max_q16_16 = 255;
    result.tiles.clear();
    for chunk_x in 0..=range.max_chunk_x {
        for chunk_y in 0..=range.max_chunk_y {
            result.tiles.push(FieldTileDataV1 {
                chunk_x,
                chunk_y,
                values_q16_16: vec![chunk_y * 8 + chunk_x; FIELD_TILE_VALUES],
            });
        }
    }
    let layer = grid.render_layer(&result).unwrap();
    assert_eq!(layer.values.len(), 512 * 512);
    for (index, &pixel) in layer.values.iter().enumerate() {
        let (x, y) = (index % 512, index / 512);
        assert_eq!(usize::from(pixel), (y / 64) * 8 + x / 64);
    }
    let encoded = SimV2QueryResultV1::FieldTiles(Box::new(result))
        .encode()
        .unwrap();
    assert!(encoded.len() < SIM_V2_QUERY_MAX_MESSAGE_BYTES / 4);
}
