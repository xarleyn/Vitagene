//! Desktop field-overlay layer selection and `GetField` v2.1 result
//! conversion (sun/light, nutrients, temperature, toxins, oxygen, CO2, signal).
//!
//! Pure state: the UI can select at most two field/layer entries (the renderer
//! limit), the bridge queries `GetField` for each selected field at a committed
//! snapshot, and the returned 64×64 raw tiles are stitched into a normalized
//! [`RenderFieldLayer`] consumed by the existing CPU `RenderImage` heatmap
//! path. No fabricated values: missing tiles/fields keep the legend
//! `Unavailable`.

use std::collections::{BTreeMap, HashMap};

use vitagene_protocol::BranchId;
use vitagene_protocol::sim_v2_queries::{
    FieldTileRangeV1, FieldTilesResultV1, SIM_V2_QUERY_MAX_FIELD_TILES, SimV2FieldScale,
};
use vitagene_render::{FieldRange, FieldScale, RenderFieldLayer, WorldRect, normalize_absolute};

/// Stable `FieldChannel::index()` ids and i18n label keys, in protocol order.
pub const FIELD_LAYER_CHANNELS: [(u16, &str); 7] = [
    (0, "field_layers.light"),
    (1, "field_layers.nutrients"),
    (2, "field_layers.temperature"),
    (3, "field_layers.toxins"),
    (4, "field_layers.oxygen"),
    (5, "field_layers.carbon_dioxide"),
    (6, "field_layers.signal"),
];

/// Renderer/UI layer limit (mirrors `MAX_FIELD_OVERLAY_LAYERS` = 2).
pub const FIELD_LAYER_SELECTION_LIMIT: usize = 2;
/// Field query page limit (protocol max tiles per page).
pub const FIELD_QUERY_PAGE_LIMIT: u32 = 256;
/// Protocol tile side in field cells (64×64 values per tile).
pub const FIELD_TILE_SIDE: u32 = 64;
/// Protocol max tiles per `GetField` range/page (`SIM_V2_QUERY_MAX_FIELD_TILES`).
pub const FIELD_MAX_TILES_PER_REQUEST: usize = SIM_V2_QUERY_MAX_FIELD_TILES;
/// While running, refresh field layers at most once per this many base ticks
/// (~0.5 s at 60 Hz). Paused/step/keyframe fetches are immediate.
pub const FIELD_LAYER_REFRESH_TICKS_RUNNING: u64 = 30;

/// Default visible layers: sun/light + nutrients (two-layer limit).
pub const DEFAULT_FIELD_LAYERS: [u16; 2] = [0, 1];

/// Snapshot/context key for throttling field refreshes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldRequestKey {
    pub world_epoch: u64,
    pub branch_id: BranchId,
    pub tick: u64,
    pub revision: u64,
    pub field_id: u16,
}

/// Pure UI state for live `GetField` overlays.
#[derive(Debug, Clone)]
pub struct FieldLayerState {
    /// Selected field ids (`0..=6`), deterministic order, max 2.
    pub selected: Vec<u16>,
    /// Latest converted layer per field id.
    pub layers: BTreeMap<u16, RenderFieldLayer>,
    /// In-flight requests: request_id -> field_id.
    pub pending: HashMap<u128, u16>,
    /// Last requested snapshot key per field id (throttle/dedupe).
    pub last_requested: HashMap<u16, FieldRequestKey>,
    /// Honest last query error (unsupported/stale/other).
    pub last_error: Option<String>,
    /// True after a toggle was rejected by the 2-layer limit.
    pub limit_notice: bool,
    /// True while at least one field query is in flight.
    pub loading: bool,
}

impl Default for FieldLayerState {
    fn default() -> Self {
        Self {
            selected: DEFAULT_FIELD_LAYERS.to_vec(),
            layers: BTreeMap::new(),
            pending: HashMap::new(),
            last_requested: HashMap::new(),
            last_error: None,
            limit_notice: false,
            loading: false,
        }
    }
}

impl FieldLayerState {
    pub fn is_selected(&self, field_id: u16) -> bool {
        self.selected.contains(&field_id)
    }

    /// Toggles one field layer. Returns `true` when selection changed. A third
    /// layer is refused and sets `limit_notice` (never silently evicts a layer).
    pub fn toggle(&mut self, field_id: u16) -> bool {
        if !FIELD_LAYER_CHANNELS.iter().any(|(id, _)| *id == field_id) {
            return false;
        }
        self.limit_notice = false;
        if let Some(pos) = self.selected.iter().position(|id| *id == field_id) {
            self.selected.remove(pos);
            // Drop cached layer and pending marker display; a late reply is
            // ignored because it is no longer selected.
            self.layers.remove(&field_id);
            self.last_requested.remove(&field_id);
            return true;
        }
        if self.selected.len() >= FIELD_LAYER_SELECTION_LIMIT {
            self.limit_notice = true;
            return false;
        }
        self.selected.push(field_id);
        self.selected.sort_unstable();
        self.last_requested.remove(&field_id);
        true
    }

    /// Clears all selected layers (renderer shows no field heatmap).
    pub fn clear(&mut self) -> bool {
        self.limit_notice = false;
        if self.selected.is_empty() {
            return false;
        }
        self.selected.clear();
        self.layers.clear();
        self.last_requested.clear();
        true
    }

    pub fn has_pending(&self, request_id: u128) -> bool {
        self.pending.contains_key(&request_id)
    }

    pub fn mark_pending(&mut self, request_id: u128, field_id: u16) {
        self.pending.insert(request_id, field_id);
        self.loading = true;
    }

    pub fn take_pending(&mut self, request_id: u128) -> Option<u16> {
        let field_id = self.pending.remove(&request_id);
        self.loading = !self.pending.is_empty();
        field_id
    }

    /// Records a successful layer result. Returns `true` when the field is
    /// still selected (late replies for deselected fields are dropped).
    pub fn apply_layer(&mut self, field_id: u16, layer: RenderFieldLayer) -> bool {
        if !self.is_selected(field_id) {
            return false;
        }
        self.layers.insert(field_id, layer);
        self.last_error = None;
        true
    }

    /// Layers for currently selected fields in deterministic order. Layers
    /// whose tick differs from the current frame are still passed through so
    /// the legend can mark them `STALE` honestly.
    pub fn selected_layers(&self) -> Vec<RenderFieldLayer> {
        self.selected
            .iter()
            .filter_map(|field_id| self.layers.get(field_id).cloned())
            .collect()
    }

    /// Clears cached layers and throttling keys on world/branch/epoch change.
    pub fn reset_context(&mut self) {
        self.layers.clear();
        self.pending.clear();
        self.last_requested.clear();
        self.last_error = None;
        self.loading = false;
        self.limit_notice = false;
    }

    /// Returns the fields that should be requested for the given frame key, or
    /// `None` when a query for the same field+snapshot is already in flight or
    /// was already issued.
    pub fn fields_to_request(
        &self,
        world_epoch: u64,
        branch_id: BranchId,
        tick: u64,
        revision: u64,
        running: bool,
        frame_tick: u64,
    ) -> Vec<u16> {
        if !self.pending.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for field_id in &self.selected {
            let key = FieldRequestKey {
                world_epoch,
                branch_id,
                tick,
                revision,
                field_id: *field_id,
            };
            if self.last_requested.get(field_id) == Some(&key) {
                continue;
            }
            let have_fresh = self
                .layers
                .get(field_id)
                .is_some_and(|layer| layer.tick == frame_tick);
            if have_fresh {
                continue;
            }
            if running
                && let Some(prev) = self.last_requested.get(field_id)
                && prev.world_epoch == world_epoch
                && prev.branch_id == branch_id
                && tick.saturating_sub(prev.tick) < FIELD_LAYER_REFRESH_TICKS_RUNNING
            {
                continue;
            }
            out.push(*field_id);
        }
        out
    }

    pub fn mark_requested(&mut self, field_id: u16, key: FieldRequestKey) {
        self.last_requested.insert(field_id, key);
    }
}

/// Builds and protocol-validates the `GetField` tile range covering a square
/// `world_cells × world_cells` field grid. Returns an explicit error when the
/// required tile count exceeds the protocol limit (256 tiles); callers show
/// that honestly instead of requesting an invalid range or zero-filling tiles.
pub fn field_tile_range_for_world(
    world_cells: u32,
    field_id: u16,
    layer: u16,
) -> Result<FieldTileRangeV1, String> {
    if world_cells == 0 {
        return Err("world has no field cells (0×0)".to_owned());
    }
    let chunks = world_cells.div_ceil(FIELD_TILE_SIDE);
    let tile_count = u64::from(chunks) * u64::from(chunks);
    if tile_count > FIELD_MAX_TILES_PER_REQUEST as u64 {
        return Err(format!(
            "{world_cells}×{world_cells} field grid needs {tile_count} tiles; protocol limit is {FIELD_MAX_TILES_PER_REQUEST} tiles per GetField range"
        ));
    }
    let max_chunk = chunks as i32 - 1;
    let range = FieldTileRangeV1 {
        field_id,
        layer,
        min_chunk_x: 0,
        min_chunk_y: 0,
        max_chunk_x: max_chunk,
        max_chunk_y: max_chunk,
    };
    range
        .validate()
        .map_err(|error| format!("GetField range rejected by protocol: {error}"))?;
    Ok(range)
}

/// Number of tiles covered by an inclusive chunk range (for UI validation/tests).
#[cfg(test)]
pub fn field_range_tile_count(range: &FieldTileRangeV1) -> u64 {
    let width = i64::from(range.max_chunk_x) - i64::from(range.min_chunk_x) + 1;
    let height = i64::from(range.max_chunk_y) - i64::from(range.min_chunk_y) + 1;
    if width <= 0 || height <= 0 {
        return 0;
    }
    (width as u64).saturating_mul(height as u64)
}

/// Stitches `GetField` 64×64 raw Q16.16 tiles into a normalized
/// [`RenderFieldLayer`] covering the square `world_cells` × `world_cells`
/// field grid. Returns `None` when the result has no tiles, mismatched tile
/// sizes, or dimensions that do not fit `u16`.
pub fn render_field_layer_from_tiles(
    result: &FieldTilesResultV1,
    world_cells: u32,
) -> Option<RenderFieldLayer> {
    if result.tiles.is_empty() || world_cells == 0 || world_cells > u32::from(u16::MAX) {
        return None;
    }
    if usize::from(result.tile_width) * usize::from(result.tile_height) == 0 {
        return None;
    }
    let width = world_cells as usize;
    let height = world_cells as usize;
    let tile_side_x = usize::from(result.tile_width);
    let tile_side_y = usize::from(result.tile_height);
    if tile_side_x != 64 || tile_side_y != 64 {
        return None;
    }
    let range = FieldRange::new(result.range_min_q16_16, result.range_max_q16_16);
    let mut values = vec![0u8; width * height];
    let mut any_tile = false;
    for tile in &result.tiles {
        if tile.values_q16_16.len() != tile_side_x * tile_side_y {
            return None;
        }
        let Some(base_x) = tile.chunk_x.checked_mul(64) else {
            continue;
        };
        let Some(base_y) = tile.chunk_y.checked_mul(64) else {
            continue;
        };
        if base_x < 0 || base_y < 0 {
            continue;
        }
        let base_x = base_x as usize;
        let base_y = base_y as usize;
        if base_x >= width || base_y >= height {
            continue;
        }
        any_tile = true;
        for local_y in 0..tile_side_y {
            let gy = base_y + local_y;
            if gy >= height {
                break;
            }
            for local_x in 0..tile_side_x {
                let gx = base_x + local_x;
                if gx >= width {
                    break;
                }
                let raw = tile.values_q16_16[local_y * tile_side_x + local_x];
                let normalized = normalize_absolute(raw, range).unwrap_or(0.0);
                values[gy * width + gx] = (normalized * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    if !any_tile {
        return None;
    }
    let scale = match result.scale {
        SimV2FieldScale::Absolute => FieldScale::Absolute,
        SimV2FieldScale::Relative => FieldScale::Relative,
        SimV2FieldScale::Log => FieldScale::Log,
    };
    let channel = result.channel.as_u16();
    let opacity = result.opacity_q16_16.min(65_536) as f32 / 65_536.0;
    Some(RenderFieldLayer {
        id: u32::from(result.field_id),
        bounds: WorldRect::new(0.0, 0.0, width as f32, height as f32),
        width: world_cells as u16,
        height: world_cells as u16,
        values,
        opacity,
        field_id: result.field_id,
        layer: result.layer,
        channel,
        units: result.units.clone().unwrap_or_default(),
        range,
        scale,
        derived: result.derived,
        tick: result.snapshot.tick,
    })
}

#[cfg(test)]
mod tests {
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
}
