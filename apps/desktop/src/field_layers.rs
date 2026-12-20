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
use std::time::{Duration, Instant};

use vitagene_protocol::BranchId;
use vitagene_protocol::dto::{FIELD_TILE_HEIGHT, FIELD_TILE_WIDTH};
use vitagene_protocol::sim::{SimFrameV1, SimState, SnapshotRefV1};
use vitagene_protocol::sim_v2_queries::{
    FieldTileRangeV1, FieldTilesResultV1, SIM_V2_QUERY_MAX_FIELD_TILES, SimV2FieldScale,
};
use vitagene_render::{FieldRange, FieldScale, RenderFieldLayer, WorldRect, normalize_absolute};

pub const TOXIN_LAYER_ID: u16 = 3;

/// Stable `FieldChannel::index()` ids and i18n label keys, in protocol order.
pub const FIELD_LAYER_CHANNELS: [(u16, &str); 7] = [
    (0, "field_layers.light"),
    (1, "field_layers.nutrients"),
    (2, "field_layers.temperature"),
    (TOXIN_LAYER_ID, "field_layers.toxins"),
    (4, "field_layers.oxygen"),
    (5, "field_layers.carbon_dioxide"),
    (6, "field_layers.signal"),
];

/// Never request more layers than the renderer can display.
pub const FIELD_LAYER_SELECTION_LIMIT: usize = vitagene_render::MAX_FIELD_OVERLAY_LAYERS;
/// Field query page limit (protocol max tiles per page).
pub const FIELD_QUERY_PAGE_LIMIT: u32 = SIM_V2_QUERY_MAX_FIELD_TILES as u32;
/// Protocol tile side in field cells (64×64 values per tile).
pub const FIELD_TILE_SIDE: u32 = FIELD_TILE_WIDTH as u32;
const _: () = assert!(FIELD_TILE_WIDTH == FIELD_TILE_HEIGHT);
const _: () = assert!(FIELD_QUERY_PAGE_LIMIT <= vitagene_protocol::sim::SIM_MAX_PAGE_LIMIT);
/// Protocol max tiles per `GetField` range/page (`SIM_V2_QUERY_MAX_FIELD_TILES`).
pub const FIELD_MAX_TILES_PER_REQUEST: usize = SIM_V2_QUERY_MAX_FIELD_TILES;
/// While running, refresh field layers at most once per this many base ticks
/// (~0.5 s at 60 Hz). Paused/step/keyframe fetches are immediate.
pub const FIELD_LAYER_REFRESH_TICKS_RUNNING: u64 = 30;

/// Two delayed retries for a busy paused snapshot, matching GetCell backoff.
const FIELD_BUSY_DELAYS_MS: [u64; 2] = [120, 240];
pub const FIELD_BUSY_MAX_ATTEMPTS: usize = 1 + FIELD_BUSY_DELAYS_MS.len();

#[derive(Debug, Clone, Copy)]
struct BusyField {
    attempts: usize,
    /// None once the last attempt failed. Keep that failure visible.
    retry_at: Option<Instant>,
}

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

impl FieldRequestKey {
    /// Only an ordinary run of ticks can move an unpinned overlay read.
    /// A same-tick intervention advances the revision without advancing time.
    pub fn accepts_observation(self, reply: &SnapshotRefV1) -> bool {
        self.world_epoch == reply.world_epoch
            && self.branch_id == reply.branch_id
            && reply.snapshot_token.is_none()
            && reply
                .tick
                .checked_sub(self.tick)
                .is_some_and(|elapsed| self.revision.checked_add(elapsed) == Some(reply.revision))
    }

    pub fn matches_frame(reply: &SnapshotRefV1, frame: &SimFrameV1) -> bool {
        // While running, a result can either lag or precede a coalesced frame.
        // On pause or step, show only a result from this exact revision.
        reply.world_epoch == frame.world_epoch
            && reply.branch_id == frame.branch_id
            && (frame.summary.state == SimState::Running || reply.tick == frame.tick)
            && i128::from(reply.tick) - i128::from(frame.tick)
                == i128::from(reply.revision) - i128::from(frame.revision)
    }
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
    /// Grid that exceeds the renderer's pixel budget in the current context.
    pub oversized_grid: Option<FieldGrid>,
    /// True after a toggle was rejected by the 2-layer limit.
    pub limit_notice: bool,
    /// Scoped to the corresponding field's last_requested key.
    busy: BTreeMap<u16, BusyField>,
}

impl Default for FieldLayerState {
    fn default() -> Self {
        Self {
            selected: DEFAULT_FIELD_LAYERS.to_vec(),
            layers: BTreeMap::new(),
            pending: HashMap::new(),
            last_requested: HashMap::new(),
            last_error: None,
            oversized_grid: None,
            limit_notice: false,
            busy: BTreeMap::new(),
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
            self.busy.remove(&field_id);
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
        self.busy.clear();
        true
    }

    pub fn has_pending(&self, request_id: u128) -> bool {
        self.pending.contains_key(&request_id)
    }

    pub fn mark_pending(&mut self, request_id: u128, field_id: u16) {
        self.pending.insert(request_id, field_id);
    }

    pub fn take_pending(&mut self, request_id: u128) -> Option<u16> {
        self.pending.remove(&request_id)
    }

    pub fn loading(&self) -> bool {
        !self.pending.is_empty() || self.busy.values().any(|entry| entry.retry_at.is_some())
    }

    pub fn record_busy(&mut self, field_id: u16, now: Instant) {
        let entry = self.busy.entry(field_id).or_insert(BusyField {
            attempts: 0,
            retry_at: None,
        });
        entry.retry_at = FIELD_BUSY_DELAYS_MS
            .get(entry.attempts)
            .map(|ms| now + Duration::from_millis(*ms));
        entry.attempts += 1;
    }

    pub fn clear_busy(&mut self, field_id: u16) {
        self.busy.remove(&field_id);
    }

    pub fn cancel_busy_retries(&mut self) {
        self.busy.clear();
    }

    pub fn busy_exhausted(&self, field_id: u16) -> bool {
        self.busy
            .get(&field_id)
            .is_some_and(|entry| entry.retry_at.is_none())
    }

    /// Records a successful layer result. Returns `true` when the field is
    /// still selected (late replies for deselected fields are dropped).
    pub fn apply_layer(&mut self, observed: FieldRequestKey, layer: RenderFieldLayer) -> bool {
        let field_id = observed.field_id;
        if !self.is_selected(field_id) || layer.field_id != field_id || layer.tick != observed.tick
        {
            return false;
        }
        self.mark_requested(field_id, observed);
        self.clear_busy(field_id);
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
        self.oversized_grid = None;
        self.busy.clear();
        self.limit_notice = false;
    }

    /// Return fields missing from this snapshot. A revision change without a
    /// matching tick advance can change field values even on the same tick.
    pub fn fields_to_request(
        &mut self,
        world_epoch: u64,
        branch_id: BranchId,
        tick: u64,
        revision: u64,
        running: bool,
        now: Instant,
    ) -> Vec<u16> {
        if self.oversized_grid.is_some() || !self.pending.is_empty() {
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
                if !running
                    && self
                        .busy
                        .get(field_id)
                        .and_then(|entry| entry.retry_at)
                        .is_some_and(|deadline| now >= deadline)
                {
                    out.push(*field_id);
                }
                continue;
            }
            self.busy.remove(field_id);
            if running
                && let Some(prev) = self.last_requested.get(field_id)
                && prev.world_epoch == world_epoch
                && prev.branch_id == branch_id
                && i128::from(tick) - i128::from(prev.tick)
                    == i128::from(revision) - i128::from(prev.revision)
                && tick.saturating_sub(prev.tick) < FIELD_LAYER_REFRESH_TICKS_RUNNING
            {
                continue;
            }
            out.push(*field_id);
        }
        out
    }

    pub fn mark_requested(&mut self, field_id: u16, key: FieldRequestKey) {
        if self.last_requested.insert(field_id, key) != Some(key) {
            self.clear_busy(field_id);
        }
    }
}

use vitagene_protocol::snapshot_v2::{V2_Q16_ONE_RAW, WorldGeometryV2};

/// Field resolution in cells and the physical side of one cell in Q16.16.
/// The wire tile size is independent of the world's simulation chunk size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldGrid {
    pub width: u32,
    pub height: u32,
    pub cell_size_raw: i32,
}

impl FieldGrid {
    /// The CPU overlay has a tighter pixel budget than the wire protocol.
    pub fn exceeds_pixel_limit(self) -> bool {
        u64::from(self.width) * u64::from(self.height)
            > vitagene_render::MAX_FIELD_HEATMAP_PIXELS as u64
    }

    pub fn from_geometry(geometry: &WorldGeometryV2) -> Self {
        Self {
            width: geometry.width_cells,
            height: geometry.height_cells,
            cell_size_raw: geometry.cell_size_raw,
        }
    }

    /// Validate both the single-page protocol limit and Q16.16 world extents
    /// before requesting tiles or reserving any per-cell storage.
    pub fn tile_range(self, field_id: u16, layer: u16) -> Result<FieldTileRangeV1, String> {
        let Self {
            width,
            height,
            cell_size_raw,
        } = self;
        if width == 0 || height == 0 || cell_size_raw <= 0 {
            return Err(format!(
                "invalid field grid {width}×{height} @ {cell_size_raw}"
            ));
        }
        let columns = width.div_ceil(FIELD_TILE_SIDE);
        let rows = height.div_ceil(FIELD_TILE_SIDE);
        let tile_count = u64::from(columns) * u64::from(rows);
        if tile_count > FIELD_MAX_TILES_PER_REQUEST as u64 {
            return Err(format!(
                "{width}×{height} field grid needs {tile_count} tiles; protocol limit is {FIELD_MAX_TILES_PER_REQUEST} tiles per GetField range"
            ));
        }
        if i64::from(width.max(height)) * i64::from(cell_size_raw) > i64::from(i32::MAX) {
            return Err("field grid exceeds Q16.16 world bounds".to_owned());
        }
        let range = FieldTileRangeV1 {
            field_id,
            layer,
            min_chunk_x: 0,
            min_chunk_y: 0,
            max_chunk_x: columns as i32 - 1,
            max_chunk_y: rows as i32 - 1,
        };
        range
            .validate()
            .map_err(|error| format!("GetField range rejected by protocol: {error}"))?;
        Ok(range)
    }

    /// Accept exactly one complete grid in protocol order (chunk_x, chunk_y).
    /// Never display missing cells as measured zeroes.
    pub fn render_layer(self, result: &FieldTilesResultV1) -> Option<RenderFieldLayer> {
        if self.exceeds_pixel_limit() {
            return None;
        }
        let requested = self.tile_range(result.field_id, result.layer).ok()?;
        result.validate().ok()?;
        let expected = (0..=requested.max_chunk_x)
            .flat_map(|x| (0..=requested.max_chunk_y).map(move |y| (x, y)));
        if result.next_cursor.is_some()
            || !result
                .tiles
                .iter()
                .map(|tile| (tile.chunk_x, tile.chunk_y))
                .eq(expected)
        {
            return None;
        }

        let width = u16::try_from(self.width).ok()?;
        let height = u16::try_from(self.height).ok()?;
        let stride = usize::from(width);
        let side = FIELD_TILE_SIDE as usize;
        let range = FieldRange::new(result.range_min_q16_16, result.range_max_q16_16);
        let intensity = |raw| Some((normalize_absolute(raw, range)? * 255.0).round() as u8);
        let mut values = vec![0u8; stride * usize::from(height)];
        for tile in &result.tiles {
            let x = tile.chunk_x as usize * side;
            let y = tile.chunk_y as usize * side;
            let columns = side.min(stride - x);
            let rows = side.min(usize::from(height) - y);
            for (dy, row) in tile.values_q16_16.chunks_exact(side).take(rows).enumerate() {
                let start = (y + dy) * stride + x;
                let output = &mut values[start..start + columns];
                let samples = &row[..columns];
                // Daylight and untouched regions often span a whole row.
                // Ignore padded samples at the edge, even in this fast path.
                if samples.iter().all(|&sample| sample == samples[0]) {
                    output.fill(intensity(samples[0])?);
                } else {
                    for (value, &raw) in output.iter_mut().zip(samples) {
                        *value = intensity(raw)?;
                    }
                }
            }
        }
        let scale = match result.scale {
            SimV2FieldScale::Absolute => FieldScale::Absolute,
            SimV2FieldScale::Relative => FieldScale::Relative,
            SimV2FieldScale::Log => FieldScale::Log,
        };
        let extent =
            |cells: u16| (i32::from(cells) * self.cell_size_raw) as f32 / V2_Q16_ONE_RAW as f32;
        Some(RenderFieldLayer {
            id: u32::from(result.field_id),
            bounds: WorldRect::new(0.0, 0.0, extent(width), extent(height)),
            width,
            height,
            values,
            opacity: result.opacity_q16_16 as f32 / V2_Q16_ONE_RAW as f32,
            field_id: result.field_id,
            layer: result.layer,
            channel: result.channel.as_u16(),
            units: result.units.clone().unwrap_or_default(),
            range,
            scale,
            derived: result.derived,
            tick: result.snapshot.tick,
        })
    }

    #[cfg(test)]
    fn square(side: u32) -> Self {
        Self {
            width: side,
            height: side,
            cell_size_raw: V2_Q16_ONE_RAW,
        }
    }
}

#[cfg(test)]
pub fn field_tile_range_for_world(
    world_cells: u32,
    field_id: u16,
    layer: u16,
) -> Result<FieldTileRangeV1, String> {
    FieldGrid::square(world_cells).tile_range(field_id, layer)
}

#[cfg(test)]
pub fn render_field_layer_from_tiles(
    result: &FieldTilesResultV1,
    world_cells: u32,
) -> Option<RenderFieldLayer> {
    FieldGrid::square(world_cells).render_layer(result)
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
