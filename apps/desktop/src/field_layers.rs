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
#[path = "../tests/unit/field_layers_inline_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/field_layers_support.rs"]
mod test_support;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use test_support::field_range_tile_count;
