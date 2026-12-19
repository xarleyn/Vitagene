//! World state tying configuration, field buffers, flow field, and spatial index.

use vitagene_core::{CellId, ChunkPos, Fx, Vec2};
use vitagene_signaling::{SignalingConfig, SignalingError};

use crate::config::{
    Boundary, ChunkIter, ChunkRect, WorldConfig, WorldConfigError, min_image_delta,
};
use crate::field::{FieldChannel, FieldError, FieldStorage, FlowField};
use crate::spatial::{SpatialError, SpatialIndex};

/// Errors from world construction or structural operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WorldError {
    #[error(transparent)]
    Config(#[from] WorldConfigError),
    #[error(transparent)]
    Field(#[from] FieldError),
    #[error(transparent)]
    Spatial(#[from] SpatialError),
    #[error(transparent)]
    Signaling(#[from] SignalingError),
}

/// Complete deterministic world state.
///
/// Contains configuration/geometry, double-buffered scalar field storage, a
/// flow vector field, and the uniform spatial index of cells. It contains no
/// organism/species behavior logic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct World {
    config: WorldConfig,
    signaling: SignalingConfig,
    fields: FieldStorage,
    flow: FlowField,
    spatial: SpatialIndex,
}

impl World {
    /// Creates a world from a validated configuration with the legacy
    /// single-channel signaling configuration.
    pub fn new(config: WorldConfig) -> Result<Self, WorldError> {
        Self::with_signaling(config, SignalingConfig::default())
    }

    /// Creates a world with an explicit signaling configuration. The number
    /// of configured signal species determines how many extra signal layers
    /// are allocated (species `0` reuses the legacy `Signal` field channel).
    pub fn with_signaling(
        config: WorldConfig,
        signaling: SignalingConfig,
    ) -> Result<Self, WorldError> {
        config.validate()?;
        signaling.validate()?;
        let fields = FieldStorage::new_with_signal_channels(
            config.width_cells,
            config.height_cells,
            signaling.channel_count() as usize,
        )?;
        let flow = FlowField::new(config.width_cells, config.height_cells)?;
        let spatial = SpatialIndex::new(
            config.world_size(),
            config.spatial_cell_size,
            config.boundary,
        )?;
        Ok(Self {
            config,
            signaling,
            fields,
            flow,
            spatial,
        })
    }

    /// Signaling configuration (species count, per-species rates and routes).
    pub fn signaling(&self) -> &SignalingConfig {
        &self.signaling
    }

    /// Number of configured chemical signal species (at least one).
    pub fn signal_channel_count(&self) -> usize {
        self.fields.signal_channel_count()
    }

    /// World configuration.
    pub fn config(&self) -> &WorldConfig {
        &self.config
    }

    /// Field grid width in cells.
    pub fn width_cells(&self) -> u32 {
        self.config.width_cells
    }

    /// Field grid height in cells.
    pub fn height_cells(&self) -> u32 {
        self.config.height_cells
    }

    /// Physical size of one field cell in fixed-point world units.
    pub fn cell_size(&self) -> Fx {
        self.config.cell_size
    }

    /// Chunk side length in field cells.
    pub fn chunk_size(&self) -> u32 {
        self.config.chunk_size
    }

    /// Boundary topology.
    pub fn boundary(&self) -> Boundary {
        self.config.boundary
    }

    /// Number of chunks along X.
    pub fn chunks_x(&self) -> u32 {
        self.config.chunks_x()
    }

    /// Number of chunks along Y.
    pub fn chunks_y(&self) -> u32 {
        self.config.chunks_y()
    }

    /// Total number of chunks.
    pub fn chunk_count(&self) -> usize {
        self.config.chunk_count()
    }

    /// Continuous world size `(width, height)` in fixed-point units.
    pub fn world_size(&self) -> Vec2 {
        self.config.world_size()
    }

    /// Continuous world width in fixed-point units.
    pub fn world_width(&self) -> Fx {
        self.config.world_width()
    }

    /// Continuous world height in fixed-point units.
    pub fn world_height(&self) -> Fx {
        self.config.world_height()
    }

    /// Rectangular cell extent of a chunk, or `None` if out of range.
    pub fn chunk_rect(&self, pos: ChunkPos) -> Option<ChunkRect> {
        self.config.chunk_rect(pos)
    }

    /// Iterates all chunks in deterministic row-major order.
    pub fn iter_chunks(&self) -> ChunkIter {
        self.config.iter_chunks()
    }

    // ----- Fields -----

    /// Shared access to scalar field storage.
    pub fn fields(&self) -> &FieldStorage {
        &self.fields
    }

    /// Mutable access to scalar field storage.
    pub fn fields_mut(&mut self) -> &mut FieldStorage {
        &mut self.fields
    }

    /// Shared access to scalar fields and the flow field simultaneously.
    pub fn fields_and_flow(&self) -> (&FieldStorage, &FlowField) {
        (&self.fields, &self.flow)
    }

    /// Mutable access to scalar fields and shared access to the flow field.
    pub fn fields_and_flow_mut(&mut self) -> (&mut FieldStorage, &FlowField) {
        (&mut self.fields, &self.flow)
    }

    /// Reads a current-buffer field cell.
    ///
    /// # Panics
    ///
    /// Panics if `(x, y)` is outside the grid.
    pub fn get_field(&self, channel: FieldChannel, x: u32, y: u32) -> Fx {
        self.fields.get(channel, x, y)
    }

    /// Reads a current-buffer field cell, returning `None` if out of bounds.
    pub fn try_get_field(&self, channel: FieldChannel, x: u32, y: u32) -> Option<Fx> {
        self.fields.try_get(channel, x, y)
    }

    /// Writes a current-buffer field cell.
    ///
    /// # Panics
    ///
    /// Panics if `(x, y)` is outside the grid.
    pub fn set_field(&mut self, channel: FieldChannel, x: u32, y: u32, value: Fx) {
        self.fields.set(channel, x, y, value);
    }

    /// Writes a current-buffer field cell if in bounds.
    pub fn try_set_field(
        &mut self,
        channel: FieldChannel,
        x: u32,
        y: u32,
        value: Fx,
    ) -> Result<(), FieldError> {
        self.fields.try_set(channel, x, y, value)
    }

    /// Reads a next-buffer field cell.
    pub fn get_field_next(&self, channel: FieldChannel, x: u32, y: u32) -> Fx {
        self.fields.get_next(channel, x, y)
    }

    /// Writes a next-buffer field cell.
    pub fn set_field_next(&mut self, channel: FieldChannel, x: u32, y: u32, value: Fx) {
        self.fields.set_next(channel, x, y, value);
    }

    /// Fills both buffers of a channel with a uniform value.
    pub fn fill_field(&mut self, channel: FieldChannel, value: Fx) {
        self.fields.fill(channel, value);
    }

    /// Exact sum of all cells of a channel's current buffer in raw Q16.16 units.
    pub fn field_total_raw(&self, channel: FieldChannel) -> i64 {
        self.fields.total_raw(channel)
    }

    /// Exact sums of all channels' current buffers in raw Q16.16 units.
    pub fn field_totals_raw(&self) -> [i64; FieldChannel::COUNT] {
        self.fields.totals_raw()
    }

    /// Exact sum of all cells of the matter channels' current buffers in raw
    /// Q16.16 units.
    ///
    /// Non-matter channels (`Light`, `Temperature`, `Signal`) are excluded per
    /// ADR-0009.
    pub fn field_total_matter_raw(&self) -> i64 {
        self.fields.total_raw_matter()
    }

    /// Swaps current and next buffers for all field channels.
    pub fn swap_field_buffers(&mut self) {
        self.fields.swap_buffers();
    }

    /// Copies current buffers into next buffers for all channels.
    pub fn copy_current_fields_to_next(&mut self) {
        self.fields.copy_current_to_next();
    }

    // ----- Configurable chemical signal layers -----

    /// Reads a chemical signal species cell (`0` is legacy `Signal`).
    ///
    /// # Panics
    ///
    /// Panics if the species or `(x, y)` is out of range.
    pub fn get_signal_field(&self, species: u8, x: u32, y: u32) -> Fx {
        self.fields.get_signal(species, x, y)
    }

    /// Reads a chemical signal species cell if in bounds.
    pub fn try_get_signal_field(&self, species: u8, x: u32, y: u32) -> Option<Fx> {
        self.fields.try_get_signal(species, x, y)
    }

    /// Writes a chemical signal species cell.
    ///
    /// # Panics
    ///
    /// Panics if the species or `(x, y)` is out of range.
    pub fn set_signal_field(&mut self, species: u8, x: u32, y: u32, value: Fx) {
        self.fields.set_signal(species, x, y, value);
    }

    /// Writes a chemical signal species cell if in bounds.
    pub fn try_set_signal_field(
        &mut self,
        species: u8,
        x: u32,
        y: u32,
        value: Fx,
    ) -> Result<(), FieldError> {
        self.fields.try_set_signal(species, x, y, value)
    }

    /// Reads a next-buffer chemical signal species cell.
    pub fn get_signal_field_next(&self, species: u8, x: u32, y: u32) -> Fx {
        self.fields.get_signal_next(species, x, y)
    }

    /// Writes a next-buffer chemical signal species cell.
    pub fn set_signal_field_next(&mut self, species: u8, x: u32, y: u32, value: Fx) {
        self.fields.set_signal_next(species, x, y, value);
    }

    /// Exact sum of one signal species' current buffer in raw Q16.16 units.
    pub fn signal_total_raw(&self, species: u8) -> i64 {
        self.fields.total_signal_raw(species)
    }

    /// Exact sums of extra signal species `1..signal_channel_count()` in raw
    /// Q16.16 units, indexed by `species - 1`.
    pub fn extra_signal_totals_raw(&self) -> [i64; vitagene_signaling::MAX_SIGNAL_CHANNELS - 1] {
        self.fields.extra_signal_totals_raw()
    }

    // ----- Coordinate helpers and sampling -----

    /// Normalizes a continuous position according to the boundary topology:
    /// wraps modulo the world extent for toroidal worlds, clamps to
    /// `[0, extent]` for walled worlds.
    pub fn normalize_position(&self, pos: Vec2) -> Vec2 {
        self.spatial.normalize(pos)
    }

    /// Shortest vector from `from` to `to` under this world's boundary
    /// topology and extent.
    ///
    /// Toroidal worlds wrap each component into `(-extent/2, extent/2]`
    /// (positive half-extent on exact ties); walled worlds return the plain
    /// difference `to - from`.
    pub fn min_image_delta(&self, from: Vec2, to: Vec2) -> Vec2 {
        min_image_delta(self.config.world_size(), self.config.boundary, from, to)
    }

    /// Maps a continuous position to the field cell containing it.
    ///
    /// Toroidal worlds wrap positions. Walled worlds return `None` for
    /// positions outside `[0, width] x [0, height]`.
    pub fn world_to_cell(&self, pos: Vec2) -> Option<(u32, u32)> {
        let width = self.config.width_cells;
        let height = self.config.height_cells;
        let cell_raw = self.config.cell_size.raw() as i64;
        match self.config.boundary {
            Boundary::Toroidal => {
                let p = self.normalize_position(pos);
                let x = (p.x.raw() as i64 / cell_raw).clamp(0, width as i64 - 1) as u32;
                let y = (p.y.raw() as i64 / cell_raw).clamp(0, height as i64 - 1) as u32;
                Some((x, y))
            }
            Boundary::Walled => {
                let px = pos.x.raw() as i64;
                let py = pos.y.raw() as i64;
                let max_x = self.config.world_width().raw() as i64;
                let max_y = self.config.world_height().raw() as i64;
                if px < 0 || py < 0 || px > max_x || py > max_y {
                    return None;
                }
                let x = (px / cell_raw).clamp(0, width as i64 - 1) as u32;
                let y = (py / cell_raw).clamp(0, height as i64 - 1) as u32;
                Some((x, y))
            }
        }
    }

    /// Returns the world-space center of field cell `(x, y)`.
    pub fn cell_center(&self, x: u32, y: u32) -> Option<Vec2> {
        if x >= self.config.width_cells || y >= self.config.height_cells {
            return None;
        }
        let cell_raw = self.config.cell_size.raw() as i64;
        let cx = x as i64 * cell_raw + cell_raw / 2;
        let cy = y as i64 * cell_raw + cell_raw / 2;
        Some(Vec2::new(Fx::from_raw(cx as i32), Fx::from_raw(cy as i32)))
    }

    fn sample_coords(&self, pos: Vec2) -> SampleCoords {
        let p = self.normalize_position(pos);
        let cell_raw = self.config.cell_size.raw() as i64;
        let (i0, fx) = axis_grid_coord(p.x.raw() as i64, cell_raw);
        let (j0, fy) = axis_grid_coord(p.y.raw() as i64, cell_raw);
        let width = self.config.width_cells;
        let height = self.config.height_cells;
        let boundary = self.config.boundary;
        SampleCoords {
            x0: map_cell_index(i0, width, boundary),
            x1: map_cell_index(i0 + 1, width, boundary),
            y0: map_cell_index(j0, height, boundary),
            y1: map_cell_index(j0 + 1, height, boundary),
            tx: Fx::from_raw(fx),
            ty: Fx::from_raw(fy),
        }
    }

    /// Samples a scalar field at a continuous world position using
    /// deterministic bilinear interpolation between cell centers.
    ///
    /// Toroidal worlds interpolate across the wrapped border; walled worlds
    /// clamp out-of-range samples to the edge cells.
    pub fn sample_field(&self, channel: FieldChannel, pos: Vec2) -> Fx {
        let c = self.sample_coords(pos);
        let width = self.config.width_cells as usize;
        let grid = self.fields.current(channel);
        let v00 = grid[c.y0 as usize * width + c.x0 as usize];
        let v10 = grid[c.y0 as usize * width + c.x1 as usize];
        let v01 = grid[c.y1 as usize * width + c.x0 as usize];
        let v11 = grid[c.y1 as usize * width + c.x1 as usize];
        let top = Fx::lerp(v00, v10, c.tx);
        let bottom = Fx::lerp(v01, v11, c.tx);
        Fx::lerp(top, bottom, c.ty)
    }

    /// Samples every scalar field channel at `pos` using the same deterministic
    /// bilinear interpolation as [`World::sample_field`], writing raw Q16.16
    /// values indexed by [`FieldChannel::index`].
    ///
    /// Computes the normalized grid coordinates once instead of once per
    /// channel; arithmetic per channel is identical to `sample_field`.
    pub fn sample_fields_raw(&self, pos: Vec2, out: &mut [i32; FieldChannel::COUNT]) {
        let c = self.sample_coords(pos);
        let width = self.config.width_cells as usize;
        for channel in FieldChannel::ALL {
            let grid = self.fields.current(channel);
            let v00 = grid[c.y0 as usize * width + c.x0 as usize];
            let v10 = grid[c.y0 as usize * width + c.x1 as usize];
            let v01 = grid[c.y1 as usize * width + c.x0 as usize];
            let v11 = grid[c.y1 as usize * width + c.x1 as usize];
            let top = Fx::lerp(v00, v10, c.tx);
            let bottom = Fx::lerp(v01, v11, c.tx);
            out[channel.index()] = Fx::lerp(top, bottom, c.ty).raw();
        }
    }

    /// Samples selected scalar field channels at `pos` into `out` (one raw
    /// Q16.16 value per requested channel), using the same bilinear
    /// interpolation as [`World::sample_field`].
    pub fn sample_fields_selected_raw(
        &self,
        pos: Vec2,
        channels: &[FieldChannel],
        out: &mut [i32],
    ) {
        debug_assert_eq!(channels.len(), out.len());
        let c = self.sample_coords(pos);
        let width = self.config.width_cells as usize;
        for (slot, &channel) in channels.iter().enumerate() {
            let grid = self.fields.current(channel);
            let v00 = grid[c.y0 as usize * width + c.x0 as usize];
            let v10 = grid[c.y0 as usize * width + c.x1 as usize];
            let v01 = grid[c.y1 as usize * width + c.x0 as usize];
            let v11 = grid[c.y1 as usize * width + c.x1 as usize];
            let top = Fx::lerp(v00, v10, c.tx);
            let bottom = Fx::lerp(v01, v11, c.tx);
            out[slot] = Fx::lerp(top, bottom, c.ty).raw();
        }
    }

    /// Counts indexed cells within `radius` of `center`, excluding `exclude`.
    ///
    /// Produces the same count as filtering [`World::query_radius`] without
    /// allocating or sorting the result list.
    pub fn count_cells_within_radius_excluding(
        &self,
        center: Vec2,
        radius: Fx,
        exclude: CellId,
    ) -> usize {
        self.spatial
            .count_radius_excluding(center, radius, Some(exclude))
    }

    /// Calls `predicate` for indexed cells within `radius` of `center`
    /// (excluding `exclude`) until it returns `true`.
    ///
    /// The candidate set matches [`World::query_radius`]; iteration order is
    /// unspecified and only the boolean result is observable.
    pub fn any_cell_within_radius<F>(
        &self,
        center: Vec2,
        radius: Fx,
        exclude: Option<CellId>,
        predicate: F,
    ) -> bool
    where
        F: FnMut(CellId, i128) -> bool,
    {
        self.spatial.any_radius(center, radius, exclude, predicate)
    }

    /// Samples a chemical signal species at a continuous world position using
    /// the same deterministic bilinear interpolation as [`World::sample_field`].
    /// Species `0` is identical to `sample_field(FieldChannel::Signal, pos)`.
    ///
    /// # Panics
    ///
    /// Panics if `species >= signal_channel_count()`.
    pub fn sample_signal_field(&self, species: u8, pos: Vec2) -> Fx {
        let c = self.sample_coords(pos);
        let width = self.config.width_cells as usize;
        let grid = self.fields.current_signal(species);
        let v00 = grid[c.y0 as usize * width + c.x0 as usize];
        let v10 = grid[c.y0 as usize * width + c.x1 as usize];
        let v01 = grid[c.y1 as usize * width + c.x0 as usize];
        let v11 = grid[c.y1 as usize * width + c.x1 as usize];
        let top = Fx::lerp(v00, v10, c.tx);
        let bottom = Fx::lerp(v01, v11, c.tx);
        Fx::lerp(top, bottom, c.ty)
    }

    /// Samples a scalar field at the nearest cell center.
    ///
    /// Exact ties between two cell centers round toward the higher cell index.
    pub fn sample_field_nearest(&self, channel: FieldChannel, pos: Vec2) -> Fx {
        let p = self.normalize_position(pos);
        let cell_raw = self.config.cell_size.raw() as i64;
        let (i0, fx) = axis_grid_coord(p.x.raw() as i64, cell_raw);
        let (j0, fy) = axis_grid_coord(p.y.raw() as i64, cell_raw);
        let half = Fx::HALF.raw();
        let ix = if fx >= half { i0 + 1 } else { i0 };
        let iy = if fy >= half { j0 + 1 } else { j0 };
        let x = map_cell_index(ix, self.config.width_cells, self.config.boundary);
        let y = map_cell_index(iy, self.config.height_cells, self.config.boundary);
        self.fields.get(channel, x, y)
    }

    // ----- Flow field -----

    /// Shared access to the flow field.
    pub fn flow(&self) -> &FlowField {
        &self.flow
    }

    /// Mutable access to the flow field.
    pub fn flow_mut(&mut self) -> &mut FlowField {
        &mut self.flow
    }

    /// Maximum absolute flow component across all cells
    /// (`max(|flow.x|, |flow.y|)`) in fixed-point flow units.
    pub fn max_abs_flow_component(&self) -> Fx {
        self.flow.max_abs_component()
    }

    /// Reads the flow vector at a cell.
    pub fn get_flow(&self, x: u32, y: u32) -> Vec2 {
        self.flow.get(x, y)
    }

    /// Sets the flow vector at a cell.
    pub fn set_flow(&mut self, x: u32, y: u32, value: Vec2) {
        self.flow.set(x, y, value);
    }

    /// Fills the whole flow field with a uniform vector.
    pub fn fill_flow(&mut self, value: Vec2) {
        self.flow.fill(value);
    }

    /// Samples the flow field with deterministic bilinear interpolation.
    pub fn sample_flow(&self, pos: Vec2) -> Vec2 {
        let c = self.sample_coords(pos);
        let width = self.config.width_cells as usize;
        let grid = self.flow.data();
        let v00 = grid[c.y0 as usize * width + c.x0 as usize];
        let v10 = grid[c.y0 as usize * width + c.x1 as usize];
        let v01 = grid[c.y1 as usize * width + c.x0 as usize];
        let v11 = grid[c.y1 as usize * width + c.x1 as usize];
        let top = Vec2::lerp(v00, v10, c.tx);
        let bottom = Vec2::lerp(v01, v11, c.tx);
        Vec2::lerp(top, bottom, c.ty)
    }

    // ----- Spatial index and cells -----

    /// Shared access to the uniform spatial index.
    pub fn spatial(&self) -> &SpatialIndex {
        &self.spatial
    }

    /// Mutable access to the uniform spatial index.
    pub fn spatial_mut(&mut self) -> &mut SpatialIndex {
        &mut self.spatial
    }

    /// Inserts a cell at a position (normalized by world boundary).
    pub fn insert_cell(&mut self, id: CellId, pos: Vec2) -> Result<(), SpatialError> {
        self.spatial.insert(id, pos)
    }

    /// Moves an existing cell to a new position.
    pub fn move_cell(&mut self, id: CellId, pos: Vec2) -> Result<(), SpatialError> {
        self.spatial.update(id, pos)
    }

    /// Removes a cell, returning its previous normalized position.
    pub fn remove_cell(&mut self, id: CellId) -> Option<Vec2> {
        self.spatial.remove(id)
    }

    /// Returns the normalized position of a cell.
    pub fn cell_position(&self, id: CellId) -> Option<Vec2> {
        self.spatial.get(id)
    }

    /// Queries cells within a world-space AABB, sorted by ID.
    pub fn query_aabb(&self, min: Vec2, max: Vec2) -> Vec<CellId> {
        self.spatial.query_aabb(min, max)
    }

    /// Queries cells within a radius of a point, sorted by ID.
    pub fn query_radius(&self, center: Vec2, radius: Fx) -> Vec<CellId> {
        self.spatial.query_radius(center, radius)
    }

    /// Resizes the field grid while preserving the overlapping region and all
    /// indexed cells (re-normalized under the world boundary).
    pub fn resize(&mut self, width_cells: u32, height_cells: u32) -> Result<(), WorldError> {
        let mut new_config = self.config;
        new_config.width_cells = width_cells;
        new_config.height_cells = height_cells;
        new_config.validate()?;
        let entries: Vec<(CellId, Vec2)> = self.spatial.iter().collect();
        let mut new_spatial = SpatialIndex::new(
            new_config.world_size(),
            new_config.spatial_cell_size,
            new_config.boundary,
        )?;
        self.fields.resize(width_cells, height_cells)?;
        self.flow.resize(width_cells, height_cells)?;
        for (id, pos) in entries {
            new_spatial.insert(id, pos)?;
        }
        self.spatial = new_spatial;
        self.config = new_config;
        Ok(())
    }
}

impl Default for World {
    fn default() -> Self {
        World::new(WorldConfig::default()).expect("default world config is valid")
    }
}

#[derive(Debug, Clone, Copy)]
struct SampleCoords {
    x0: u32,
    x1: u32,
    y0: u32,
    y1: u32,
    tx: Fx,
    ty: Fx,
}

/// Grid coordinate relative to cell centers: `(floor index, fractional raw)`.
fn axis_grid_coord(pos_raw: i64, cell_raw: i64) -> (i64, i32) {
    let numerator = 2 * pos_raw - cell_raw;
    let denominator = 2 * cell_raw;
    let i0 = numerator.div_euclid(denominator);
    // For positive denominator, Euclidean remainder is numerator - i0*denominator.
    let remainder = numerator - i0 * denominator;
    // |remainder| < 2*cell_raw <= 2*2^31 and Fx::ONE_RAW = 2^16, so the
    // product fits i64 exactly; division matches the previous i128 path.
    let frac = ((remainder * i64::from(Fx::ONE_RAW)) / denominator) as i32;
    (i0, frac)
}

fn map_cell_index(index: i64, cells: u32, boundary: Boundary) -> u32 {
    match boundary {
        Boundary::Toroidal => index.rem_euclid(cells as i64) as u32,
        Boundary::Walled => index.clamp(0, cells as i64 - 1) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn new_and_geometry_accessors() {
        let config = WorldConfig::new(4, 2, Fx::from_int(2)).with_chunk_size(3);
        let world = World::new(config).unwrap();
        assert_eq!(world.width_cells(), 4);
        assert_eq!(world.height_cells(), 2);
        assert_eq!(world.cell_size(), Fx::from_int(2));
        assert_eq!(world.chunk_size(), 3);
        assert_eq!(world.chunks_x(), 2);
        assert_eq!(world.chunks_y(), 1);
        assert_eq!(world.chunk_count(), 2);
        assert_eq!(world.world_width(), Fx::from_int(8));
        assert_eq!(world.world_height(), Fx::from_int(4));
        assert_eq!(world.world_size(), Vec2::from_ints(8, 4));
        assert_eq!(world.iter_chunks().count(), 2);
        assert_eq!(world.chunk_rect(ChunkPos::new(1, 0)).unwrap().width, 1);
        assert!(world.chunk_rect(ChunkPos::new(2, 0)).is_none());
    }

    #[test]
    fn invalid_config_is_rejected() {
        let config = WorldConfig {
            width_cells: 0,
            ..WorldConfig::default()
        };
        assert_eq!(
            World::new(config),
            Err(WorldError::Config(WorldConfigError::ZeroDimensions))
        );
    }

    #[test]
    fn field_access_and_totals() {
        let mut world = World::new(WorldConfig::new(3, 3, Fx::ONE)).unwrap();
        world.set_field(FieldChannel::Light, 1, 2, Fx::from_int(4));
        assert_eq!(world.get_field(FieldChannel::Light, 1, 2), Fx::from_int(4));
        assert_eq!(world.try_get_field(FieldChannel::Light, 3, 2), None);
        assert_eq!(world.field_total_raw(FieldChannel::Light), 4 * 65536);
        world.set_field_next(FieldChannel::Light, 0, 0, Fx::ONE);
        assert_eq!(world.get_field_next(FieldChannel::Light, 0, 0), Fx::ONE);
        assert_eq!(world.get_field(FieldChannel::Light, 0, 0), Fx::ZERO);
        world.swap_field_buffers();
        assert_eq!(world.get_field(FieldChannel::Light, 0, 0), Fx::ONE);
        world.fill_field(FieldChannel::Nutrients, Fx::from_int(2));
        assert_eq!(
            world.field_totals_raw()[FieldChannel::Nutrients.index()],
            9 * 2 * 65536
        );
        world.fill_field(FieldChannel::Light, Fx::from_int(5));
        world.fill_field(FieldChannel::Toxins, Fx::from_int(1));
        assert_eq!(world.field_total_matter_raw(), 9 * (2 + 1) * 65536);
        world.set_flow(0, 1, Vec2::new(Fx::NEG_ONE, Fx::from_ratio(3, 2)));
        assert_eq!(world.max_abs_flow_component(), Fx::from_ratio(3, 2));
    }

    #[test]
    fn coordinate_helpers() {
        let mut torus =
            World::new(WorldConfig::new(4, 4, Fx::from_int(10)).with_boundary(Boundary::Toroidal))
                .unwrap();
        assert_eq!(torus.cell_center(0, 0), Some(Vec2::from_ints(5, 5)));
        assert_eq!(torus.cell_center(1, 0), Some(Vec2::from_ints(15, 5)));
        assert_eq!(torus.cell_center(4, 0), None);
        assert_eq!(torus.world_to_cell(Vec2::from_ints(-1, 25)), Some((3, 2)));
        assert_eq!(
            torus.normalize_position(Vec2::from_ints(-1, 41)),
            Vec2::from_ints(39, 1)
        );
        torus.set_field(FieldChannel::Light, 0, 0, Fx::ONE);

        let walled =
            World::new(WorldConfig::new(4, 4, Fx::from_int(10)).with_boundary(Boundary::Walled))
                .unwrap();
        assert_eq!(walled.world_to_cell(Vec2::from_ints(40, 5)), Some((3, 0)));
        assert_eq!(walled.world_to_cell(Vec2::from_ints(-1, 5)), None);
        assert_eq!(walled.world_to_cell(Vec2::from_ints(41, 5)), None);
    }

    #[test]
    fn bilinear_sampling_constant_and_gradient() {
        let mut world =
            World::new(WorldConfig::new(4, 4, Fx::from_int(10)).with_boundary(Boundary::Walled))
                .unwrap();
        world.fill_field(FieldChannel::Temperature, Fx::from_int(5));
        for pos in [
            Vec2::from_ints(0, 0),
            Vec2::from_ints(12, 17),
            Vec2::from_ints(40, 40),
            Vec2::from_ints(-50, 500),
        ] {
            assert_eq!(
                world.sample_field(FieldChannel::Temperature, pos),
                Fx::from_int(5)
            );
        }
        world.fill_field(FieldChannel::Temperature, Fx::ZERO);
        world.set_field(FieldChannel::Temperature, 0, 0, Fx::from_int(1));
        world.set_field(FieldChannel::Temperature, 1, 0, Fx::from_int(3));
        world.set_field(FieldChannel::Temperature, 0, 1, Fx::from_int(5));
        world.set_field(FieldChannel::Temperature, 1, 1, Fx::from_int(7));
        // Cell centers return exact values.
        assert_eq!(
            world.sample_field(FieldChannel::Temperature, Vec2::from_ints(5, 5)),
            Fx::from_int(1)
        );
        assert_eq!(
            world.sample_field(FieldChannel::Temperature, Vec2::from_ints(15, 15)),
            Fx::from_int(7)
        );
        // Center of the 2x2 block is the average of 1, 3, 5, 7 -> 4.
        assert_eq!(
            world.sample_field(FieldChannel::Temperature, Vec2::from_ints(10, 10)),
            Fx::from_int(4)
        );
        // Midpoint of the top edge (between 1 and 3) -> 2.
        assert_eq!(
            world.sample_field(FieldChannel::Temperature, Vec2::from_ints(10, 5)),
            Fx::from_int(2)
        );
    }

    #[test]
    fn toroidal_and_walled_interpolation_at_border() {
        for boundary in [Boundary::Toroidal, Boundary::Walled] {
            let mut world =
                World::new(WorldConfig::new(4, 1, Fx::from_int(10)).with_boundary(boundary))
                    .unwrap();
            world.set_field(FieldChannel::Light, 0, 0, Fx::from_int(1));
            world.set_field(FieldChannel::Light, 3, 0, Fx::from_int(3));
            let at_left_edge = world.sample_field(FieldChannel::Light, Vec2::from_ints(0, 5));
            if boundary == Boundary::Toroidal {
                assert_eq!(at_left_edge, Fx::from_int(2));
            } else {
                assert_eq!(at_left_edge, Fx::from_int(1));
            }
        }
    }

    #[test]
    fn nearest_sampling_rounds_ties_up() {
        let mut world =
            World::new(WorldConfig::new(2, 1, Fx::from_int(10)).with_boundary(Boundary::Walled))
                .unwrap();
        world.set_field(FieldChannel::Light, 0, 0, Fx::from_int(1));
        world.set_field(FieldChannel::Light, 1, 0, Fx::from_int(3));
        // Cell centers are at x=5 and x=15; x=10 is the exact tie between them.
        assert_eq!(
            world.sample_field_nearest(FieldChannel::Light, Vec2::from_ints(5, 5)),
            Fx::from_int(1)
        );
        assert_eq!(
            world.sample_field_nearest(FieldChannel::Light, Vec2::from_ints(9, 5)),
            Fx::from_int(1)
        );
        assert_eq!(
            world.sample_field_nearest(FieldChannel::Light, Vec2::from_ints(10, 5)),
            Fx::from_int(3)
        );
        assert_eq!(
            world.sample_field_nearest(FieldChannel::Light, Vec2::from_ints(15, 5)),
            Fx::from_int(3)
        );
    }

    #[test]
    fn flow_set_get_and_sampling() {
        let mut world =
            World::new(WorldConfig::new(2, 2, Fx::from_int(10)).with_boundary(Boundary::Walled))
                .unwrap();
        world.set_flow(0, 0, Vec2::from_ints(2, 0));
        world.set_flow(1, 0, Vec2::from_ints(4, 0));
        assert_eq!(world.get_flow(1, 0), Vec2::from_ints(4, 0));
        assert_eq!(world.flow().try_get(2, 0), None);
        // Midpoint between cell centers (5,5) and (15,5) is (10,5).
        assert_eq!(
            world.sample_flow(Vec2::from_ints(10, 5)),
            Vec2::from_ints(3, 0)
        );
        world.fill_flow(Vec2::from_ints(1, 1));
        assert_eq!(
            world.sample_flow(Vec2::from_ints(3, 7)),
            Vec2::from_ints(1, 1)
        );
    }

    #[test]
    fn entity_lifecycle_with_world_wrappers() {
        let mut world =
            World::new(WorldConfig::new(10, 10, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
        let a = CellId::new(1);
        let b = CellId::new(2);
        world.insert_cell(a, Vec2::from_ints(2, 2)).unwrap();
        world.insert_cell(b, Vec2::from_ints(3, 3)).unwrap();
        assert_eq!(
            world.query_radius(Vec2::from_ints(2, 2), Fx::from_int(2)),
            vec![a, b]
        );
        world.move_cell(a, Vec2::from_ints(8, 8)).unwrap();
        assert_eq!(world.cell_position(a), Some(Vec2::from_ints(8, 8)));
        assert_eq!(world.query_aabb(Vec2::ZERO, Vec2::from_ints(4, 4)), vec![b]);
        assert_eq!(world.remove_cell(b), Some(Vec2::from_ints(3, 3)));
        assert_eq!(world.remove_cell(b), None);
    }

    #[test]
    fn resize_preserves_fields_and_cells() {
        let mut world = World::new(
            WorldConfig::new(4, 4, Fx::ONE)
                .with_chunk_size(2)
                .with_boundary(Boundary::Walled),
        )
        .unwrap();
        world.set_field(FieldChannel::Nutrients, 1, 1, Fx::from_int(5));
        world.set_field(FieldChannel::Nutrients, 3, 3, Fx::from_int(9));
        world.set_flow(1, 1, Vec2::from_ints(2, 0));
        world
            .insert_cell(CellId::new(7), Vec2::from_ints(3, 3))
            .unwrap();
        world.resize(3, 5).unwrap();
        assert_eq!(world.width_cells(), 3);
        assert_eq!(world.height_cells(), 5);
        assert_eq!(
            world.get_field(FieldChannel::Nutrients, 1, 1),
            Fx::from_int(5)
        );
        assert_eq!(world.get_field(FieldChannel::Nutrients, 2, 2), Fx::ZERO);
        assert_eq!(world.get_flow(1, 1), Vec2::from_ints(2, 0));
        // The cell at (3,3) is clamped under the walled boundary of the smaller world.
        assert_eq!(
            world.cell_position(CellId::new(7)),
            Some(Vec2::from_ints(3, 3))
        );
        assert_eq!(world.chunks_x(), 2);
        assert_eq!(world.chunks_y(), 3);
    }

    #[test]
    fn min_image_delta_toroidal_and_walled() {
        let torus =
            World::new(WorldConfig::new(10, 8, Fx::ONE).with_boundary(Boundary::Toroidal)).unwrap();
        // Wrap across the positive/negative world borders.
        assert_eq!(
            torus.min_image_delta(Vec2::from_ints(9, 1), Vec2::from_ints(0, 2)),
            Vec2::from_ints(1, 1)
        );
        assert_eq!(
            torus.min_image_delta(Vec2::from_ints(1, 7), Vec2::from_ints(9, 0)),
            Vec2::from_ints(-2, 1)
        );
        // Exact half-extent ties keep the positive direction.
        assert_eq!(
            torus.min_image_delta(Vec2::from_ints(0, 0), Vec2::from_ints(5, 4)),
            Vec2::from_ints(5, 4)
        );
        // Interior deltas are unchanged.
        assert_eq!(
            torus.min_image_delta(
                Vec2::new(Fx::from_ratio(3, 2), Fx::from_ratio(1, 4)),
                Vec2::new(Fx::from_ratio(7, 2), Fx::from_ratio(5, 4)),
            ),
            Vec2::from_ints(2, 1)
        );
        // Free function matches the World method.
        assert_eq!(
            min_image_delta(
                Vec2::from_ints(10, 8),
                Boundary::Toroidal,
                Vec2::from_ints(9, 1),
                Vec2::from_ints(0, 2),
            ),
            Vec2::from_ints(1, 1)
        );

        let walled =
            World::new(WorldConfig::new(10, 8, Fx::ONE).with_boundary(Boundary::Walled)).unwrap();
        assert_eq!(
            walled.min_image_delta(Vec2::from_ints(9, 1), Vec2::from_ints(0, 2)),
            Vec2::from_ints(-9, 1)
        );
        // A delta plus its reverse adds to zero away from half-extent ties.
        let a = Vec2::from_ints(2, 6);
        let b = Vec2::from_ints(9, 1);
        let ab = torus.min_image_delta(a, b);
        let ba = torus.min_image_delta(b, a);
        assert_eq!(ab + ba, Vec2::ZERO);
    }

    #[test]
    fn default_world_is_valid() {
        let world = World::default();
        assert_eq!(world.width_cells(), 256);
        assert_eq!(world.height_cells(), 256);
        assert!(world.spatial().is_empty());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn resize_preserves_overlap(
            old_w in 1u32..=6,
            old_h in 1u32..=6,
            new_w in 1u32..=6,
            new_h in 1u32..=6,
            values in prop::collection::vec(-1000i32..=1000, 0..36),
        ) {
            let mut world = World::new(
                WorldConfig::new(old_w, old_h, Fx::ONE).with_boundary(Boundary::Walled),
            ).unwrap();
            let mut expected = vec![Fx::ZERO; (old_w * old_h) as usize];
            for (i, value) in values.iter().enumerate().take(expected.len()) {
                let x = i as u32 % old_w;
                let y = i as u32 / old_w;
                let fx = Fx::from_raw(*value);
                world.set_field(FieldChannel::Oxygen, x, y, fx);
                expected[i] = fx;
            }
            world.resize(new_w, new_h).unwrap();
            for y in 0..new_h {
                for x in 0..new_w {
                    let got = world.get_field(FieldChannel::Oxygen, x, y);
                    let want = if x < old_w && y < old_h {
                        expected[(y * old_w + x) as usize]
                    } else {
                        Fx::ZERO
                    };
                    prop_assert_eq!(got, want);
                }
            }
        }
    }
}
