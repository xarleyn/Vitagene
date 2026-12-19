//! Deterministic uniform-grid spatial index for cell positions.

use std::collections::BTreeMap;

use vitagene_core::{CellId, Fx, Vec2};

use crate::config::{Boundary, MAX_SPATIAL_BUCKETS};

/// Errors from spatial index operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SpatialError {
    #[error("spatial index extent must be positive")]
    InvalidExtent,
    #[error("spatial cell size must be positive")]
    InvalidCellSize,
    #[error("spatial grid dimensions overflow")]
    GridOverflow,
    #[error("cell {0} is already present in the spatial index")]
    DuplicateId(CellId),
    #[error("cell {0} is not present in the spatial index")]
    UnknownId(CellId),
}

/// Uniform grid spatial index mapping stable cell IDs to fixed-point positions.
///
/// Buckets are dense vectors indexed by grid cell; positions are stored in a
/// `BTreeMap` so iteration and all query outputs are deterministic (sorted by
/// [`CellId`]). Queries only visit buckets overlapping the query region.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpatialIndex {
    extent: Vec2,
    cell_size: Fx,
    cells_x: u32,
    cells_y: u32,
    boundary: Boundary,
    buckets: Vec<Vec<CellId>>,
    coarse_cell_size: Fx,
    coarse_cells_x: u32,
    coarse_cells_y: u32,
    coarse_buckets: Vec<Vec<(CellId, Vec2)>>,
    positions: BTreeMap<CellId, Vec2>,
}

impl SpatialIndex {
    /// Creates an empty spatial index covering `extent` with the given cell size.
    pub fn new(extent: Vec2, cell_size: Fx, boundary: Boundary) -> Result<Self, SpatialError> {
        if extent.x <= Fx::ZERO || extent.y <= Fx::ZERO {
            return Err(SpatialError::InvalidExtent);
        }
        if cell_size <= Fx::ZERO {
            return Err(SpatialError::InvalidCellSize);
        }
        let cells_x = cells_for_extent(extent.x, cell_size)?;
        let cells_y = cells_for_extent(extent.y, cell_size)?;
        let bucket_count = (cells_x as u64)
            .checked_mul(cells_y as u64)
            .ok_or(SpatialError::GridOverflow)?;
        if bucket_count > usize::MAX as u64 || bucket_count > MAX_SPATIAL_BUCKETS {
            return Err(SpatialError::GridOverflow);
        }
        // Coarser secondary grid (8x cell size) used to answer radius queries
        // without scanning the 2r/cell_size squared fine-bucket rectangle.
        let coarse_raw = i64::from(cell_size.raw()).saturating_mul(8);
        let coarse_raw = coarse_raw.clamp(1, i64::from(i32::MAX)) as i32;
        let coarse_cell_size = Fx::from_raw(coarse_raw);
        let coarse_cells_x = cells_for_extent(extent.x, coarse_cell_size)?;
        let coarse_cells_y = cells_for_extent(extent.y, coarse_cell_size)?;
        let coarse_count = (coarse_cells_x as u64)
            .checked_mul(coarse_cells_y as u64)
            .ok_or(SpatialError::GridOverflow)?;
        if coarse_count > usize::MAX as u64 || coarse_count > MAX_SPATIAL_BUCKETS {
            return Err(SpatialError::GridOverflow);
        }
        Ok(Self {
            extent,
            cell_size,
            cells_x,
            cells_y,
            boundary,
            buckets: vec![Vec::new(); bucket_count as usize],
            coarse_cell_size,
            coarse_cells_x,
            coarse_cells_y,
            coarse_buckets: vec![Vec::new(); coarse_count as usize],
            positions: BTreeMap::new(),
        })
    }

    /// World extent covered by the index.
    pub fn extent(&self) -> Vec2 {
        self.extent
    }

    /// Spatial grid cell size.
    pub fn cell_size(&self) -> Fx {
        self.cell_size
    }

    /// Number of spatial grid cells along X.
    pub fn cells_x(&self) -> u32 {
        self.cells_x
    }

    /// Number of spatial grid cells along Y.
    pub fn cells_y(&self) -> u32 {
        self.cells_y
    }

    /// Boundary topology used for normalization and distance queries.
    pub fn boundary(&self) -> Boundary {
        self.boundary
    }

    /// Number of indexed cells.
    pub fn len(&self) -> usize {
        self.positions.len()
    }

    /// Returns `true` if the index contains no cells.
    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    /// Iterates `(CellId, Vec2)` pairs in ascending ID order.
    pub fn iter(&self) -> impl Iterator<Item = (CellId, Vec2)> + '_ {
        self.positions.iter().map(|(&id, &pos)| (id, pos))
    }

    /// Returns the normalized position of a cell.
    pub fn get(&self, id: CellId) -> Option<Vec2> {
        self.positions.get(&id).copied()
    }

    /// Returns `true` if the cell ID is present.
    pub fn contains(&self, id: CellId) -> bool {
        self.positions.contains_key(&id)
    }

    /// Normalizes a position according to the boundary topology.
    pub fn normalize(&self, pos: Vec2) -> Vec2 {
        let ex = self.extent.x.raw() as i64;
        let ey = self.extent.y.raw() as i64;
        Vec2::new(
            Fx::from_raw(normalize_raw(pos.x.raw() as i64, ex, self.boundary) as i32),
            Fx::from_raw(normalize_raw(pos.y.raw() as i64, ey, self.boundary) as i32),
        )
    }

    /// Spatial grid coordinates `(ix, iy)` of a position after normalization.
    pub fn cell_coords(&self, pos: Vec2) -> (u32, u32) {
        let normalized = self.normalize(pos);
        self.cell_coords_normalized(normalized)
    }

    fn cell_coords_normalized(&self, pos: Vec2) -> (u32, u32) {
        let cell_raw = self.cell_size.raw() as i64;
        let ix = (pos.x.raw() as i64 / cell_raw).clamp(0, self.cells_x as i64 - 1) as u32;
        let iy = (pos.y.raw() as i64 / cell_raw).clamp(0, self.cells_y as i64 - 1) as u32;
        (ix, iy)
    }

    fn bucket_of_normalized(&self, pos: Vec2) -> usize {
        let (ix, iy) = self.cell_coords_normalized(pos);
        iy as usize * self.cells_x as usize + ix as usize
    }

    fn coarse_bucket_of_normalized(&self, pos: Vec2) -> usize {
        let cell_raw = self.coarse_cell_size.raw() as i64;
        let ix = (pos.x.raw() as i64 / cell_raw).clamp(0, self.coarse_cells_x as i64 - 1);
        let iy = (pos.y.raw() as i64 / cell_raw).clamp(0, self.coarse_cells_y as i64 - 1);
        iy as usize * self.coarse_cells_x as usize + ix as usize
    }

    /// Inserts a new cell. Fails if the ID is already present.
    pub fn insert(&mut self, id: CellId, pos: Vec2) -> Result<(), SpatialError> {
        if self.positions.contains_key(&id) {
            return Err(SpatialError::DuplicateId(id));
        }
        let normalized = self.normalize(pos);
        let bucket = self.bucket_of_normalized(normalized);
        self.buckets[bucket].push(id);
        let coarse = self.coarse_bucket_of_normalized(normalized);
        self.coarse_buckets[coarse].push((id, normalized));
        self.positions.insert(id, normalized);
        Ok(())
    }

    /// Updates the position of an existing cell. Fails if the ID is unknown.
    pub fn update(&mut self, id: CellId, pos: Vec2) -> Result<(), SpatialError> {
        let old = *self.positions.get(&id).ok_or(SpatialError::UnknownId(id))?;
        let normalized = self.normalize(pos);
        if normalized == old {
            return Ok(());
        }
        let old_bucket = self.bucket_of_normalized(old);
        let new_bucket = self.bucket_of_normalized(normalized);
        if old_bucket != new_bucket {
            let bucket = &mut self.buckets[old_bucket];
            if let Some(index) = bucket.iter().position(|&candidate| candidate == id) {
                bucket.swap_remove(index);
            }
            self.buckets[new_bucket].push(id);
        }
        let old_coarse = self.coarse_bucket_of_normalized(old);
        let new_coarse = self.coarse_bucket_of_normalized(normalized);
        if old_coarse != new_coarse {
            let bucket = &mut self.coarse_buckets[old_coarse];
            if let Some(index) = bucket.iter().position(|&(candidate, _)| candidate == id) {
                bucket.swap_remove(index);
            }
            self.coarse_buckets[new_coarse].push((id, normalized));
        } else if let Some(entry) = self.coarse_buckets[old_coarse]
            .iter_mut()
            .find(|(candidate, _)| *candidate == id)
        {
            entry.1 = normalized;
        } else {
            self.coarse_buckets[old_coarse].push((id, normalized));
        }
        self.positions.insert(id, normalized);
        Ok(())
    }

    /// Inserts the cell if absent, otherwise updates its position.
    pub fn upsert(&mut self, id: CellId, pos: Vec2) -> Result<(), SpatialError> {
        if self.positions.contains_key(&id) {
            self.update(id, pos)
        } else {
            self.insert(id, pos)
        }
    }

    /// Removes a cell, returning its previously normalized position.
    pub fn remove(&mut self, id: CellId) -> Option<Vec2> {
        let old = self.positions.remove(&id)?;
        let bucket_index = self.bucket_of_normalized(old);
        let bucket = &mut self.buckets[bucket_index];
        if let Some(index) = bucket.iter().position(|&candidate| candidate == id) {
            bucket.swap_remove(index);
        }
        let coarse = self.coarse_bucket_of_normalized(old);
        let bucket = &mut self.coarse_buckets[coarse];
        if let Some(index) = bucket.iter().position(|&(candidate, _)| candidate == id) {
            bucket.swap_remove(index);
        }
        Some(old)
    }

    /// Removes all cells and clears all buckets.
    pub fn clear(&mut self) {
        for bucket in &mut self.buckets {
            bucket.clear();
        }
        for bucket in &mut self.coarse_buckets {
            bucket.clear();
        }
        self.positions.clear();
    }

    /// Returns IDs of cells inside the closed axis-aligned box `[min, max]`,
    /// sorted ascending by [`CellId`].
    ///
    /// For a toroidal world the rectangle wraps around world boundaries and
    /// coordinates are interpreted modulo the world extent. For a walled world
    /// the box is intersected with `[0, extent]`. Returns an empty vector when
    /// `min` exceeds `max` on either axis.
    pub fn query_aabb(&self, min: Vec2, max: Vec2) -> Vec<CellId> {
        let min_x = min.x.raw() as i64;
        let max_x = max.x.raw() as i64;
        let min_y = min.y.raw() as i64;
        let max_y = max.y.raw() as i64;
        if max_x < min_x || max_y < min_y || self.positions.is_empty() {
            return Vec::new();
        }
        let ex = self.extent.x.raw() as i64;
        let ey = self.extent.y.raw() as i64;
        let cell_raw = self.cell_size.raw() as i64;
        let xs = match self.boundary {
            Boundary::Toroidal => toroidal_axis_indices(min_x, max_x, cell_raw, self.cells_x, ex),
            Boundary::Walled => walled_axis_indices(min_x, max_x, cell_raw, self.cells_x, ex),
        };
        let ys = match self.boundary {
            Boundary::Toroidal => toroidal_axis_indices(min_y, max_y, cell_raw, self.cells_y, ey),
            Boundary::Walled => walled_axis_indices(min_y, max_y, cell_raw, self.cells_y, ey),
        };
        if xs.is_empty() || ys.is_empty() {
            return Vec::new();
        }
        let mut result = Vec::new();
        for &iy in &ys {
            let row = iy as usize * self.cells_x as usize;
            for &ix in &xs {
                for &id in &self.buckets[row + ix as usize] {
                    if let Some(&pos) = self.positions.get(&id) {
                        let px = pos.x.raw() as i64;
                        let py = pos.y.raw() as i64;
                        let inside_x = match self.boundary {
                            Boundary::Toroidal => axis_in_toroidal_span(px, min_x, max_x, ex),
                            Boundary::Walled => px >= min_x && px <= max_x,
                        };
                        let inside_y = match self.boundary {
                            Boundary::Toroidal => axis_in_toroidal_span(py, min_y, max_y, ey),
                            Boundary::Walled => py >= min_y && py <= max_y,
                        };
                        if inside_x && inside_y {
                            result.push(id);
                        }
                    }
                }
            }
        }
        result.sort_unstable();
        result
    }

    /// Returns IDs of cells within `radius` of `center`, sorted ascending by
    /// [`CellId`].
    ///
    /// Uses Euclidean distance for [`Boundary::Walled`] and shortest
    /// wrap-around (minimal image) distance for [`Boundary::Toroidal`]. A
    /// non-positive radius returns an empty vector.
    pub fn query_radius(&self, center: Vec2, radius: Fx) -> Vec<CellId> {
        let radius_raw = radius.raw();
        if radius_raw <= 0 || self.positions.is_empty() {
            return Vec::new();
        }
        let r = radius_raw as i64;
        let ex = self.extent.x.raw() as i64;
        let ey = self.extent.y.raw() as i64;
        let center_x = center.x.raw() as i64;
        let center_y = center.y.raw() as i64;
        let (bucket_cx, bucket_cy) = match self.boundary {
            Boundary::Toroidal => (center_x.rem_euclid(ex), center_y.rem_euclid(ey)),
            Boundary::Walled => (center_x, center_y),
        };
        let cell_raw = self.coarse_cell_size.raw() as i64;
        let xs = coarse_radius_axis_runs(
            bucket_cx - r,
            bucket_cx + r,
            cell_raw,
            self.coarse_cells_x,
            ex,
            self.boundary,
        );
        let ys = coarse_radius_axis_runs(
            bucket_cy - r,
            bucket_cy + r,
            cell_raw,
            self.coarse_cells_y,
            ey,
            self.boundary,
        );
        if xs.len == 0 || ys.len == 0 {
            return Vec::new();
        }
        let r_sq = r as i128 * r as i128;
        let mut result = Vec::new();
        for y_run in &ys.runs[..ys.len] {
            for iy in y_run.0..=y_run.1 {
                let row = iy as usize * self.coarse_cells_x as usize;
                for x_run in &xs.runs[..xs.len] {
                    for ix in x_run.0..=x_run.1 {
                        for &(id, pos) in &self.coarse_buckets[row + ix as usize] {
                            let mut dx = pos.x.raw() as i64 - center_x;
                            let mut dy = pos.y.raw() as i64 - center_y;
                            if self.boundary == Boundary::Toroidal {
                                dx = dx.rem_euclid(ex);
                                if dx > ex / 2 {
                                    dx -= ex;
                                }
                                dy = dy.rem_euclid(ey);
                                if dy > ey / 2 {
                                    dy -= ey;
                                }
                            }
                            let dist_sq = dx as i128 * dx as i128 + dy as i128 * dy as i128;
                            if dist_sq <= r_sq {
                                result.push(id);
                            }
                        }
                    }
                }
            }
        }
        result.sort_unstable();
        result
    }

    /// Counts cells within `radius` of `center`, optionally excluding one id.
    ///
    /// Matches the membership predicate and arithmetic of
    /// [`SpatialIndex::query_radius`] without allocating or sorting.
    pub fn count_radius_excluding(
        &self,
        center: Vec2,
        radius: Fx,
        exclude: Option<CellId>,
    ) -> usize {
        let radius_raw = radius.raw();
        if radius_raw <= 0 || self.positions.is_empty() {
            return 0;
        }
        let r = radius_raw as i64;
        let ex = self.extent.x.raw() as i64;
        let ey = self.extent.y.raw() as i64;
        let center_x = center.x.raw() as i64;
        let center_y = center.y.raw() as i64;
        let (bucket_cx, bucket_cy) = match self.boundary {
            Boundary::Toroidal => (center_x.rem_euclid(ex), center_y.rem_euclid(ey)),
            Boundary::Walled => (center_x, center_y),
        };
        let cell_raw = self.coarse_cell_size.raw() as i64;
        let xs = coarse_radius_axis_runs(
            bucket_cx - r,
            bucket_cx + r,
            cell_raw,
            self.coarse_cells_x,
            ex,
            self.boundary,
        );
        let ys = coarse_radius_axis_runs(
            bucket_cy - r,
            bucket_cy + r,
            cell_raw,
            self.coarse_cells_y,
            ey,
            self.boundary,
        );
        if xs.len == 0 || ys.len == 0 {
            return 0;
        }
        let r_sq = r as i128 * r as i128;
        let mut count = 0usize;
        for y_run in &ys.runs[..ys.len] {
            for iy in y_run.0..=y_run.1 {
                let row = iy as usize * self.coarse_cells_x as usize;
                for x_run in &xs.runs[..xs.len] {
                    for ix in x_run.0..=x_run.1 {
                        for &(id, pos) in &self.coarse_buckets[row + ix as usize] {
                            if Some(id) == exclude {
                                continue;
                            }
                            let mut dx = pos.x.raw() as i64 - center_x;
                            let mut dy = pos.y.raw() as i64 - center_y;
                            if self.boundary == Boundary::Toroidal {
                                dx = dx.rem_euclid(ex);
                                if dx > ex / 2 {
                                    dx -= ex;
                                }
                                dy = dy.rem_euclid(ey);
                                if dy > ey / 2 {
                                    dy -= ey;
                                }
                            }
                            let dist_sq = dx as i128 * dx as i128 + dy as i128 * dy as i128;
                            if dist_sq <= r_sq {
                                count += 1;
                            }
                        }
                    }
                }
            }
        }
        count
    }

    /// Visits cells within `radius` of `center` (ignoring `exclude`) and
    /// returns `true` as soon as `predicate` returns `true`.
    ///
    /// The candidate set uses the same geometry and distance arithmetic as
    /// [`SpatialIndex::query_radius`]; iteration order is unspecified.
    pub fn any_radius<F>(
        &self,
        center: Vec2,
        radius: Fx,
        exclude: Option<CellId>,
        mut predicate: F,
    ) -> bool
    where
        F: FnMut(CellId, i128) -> bool,
    {
        let radius_raw = radius.raw();
        if radius_raw <= 0 || self.positions.is_empty() {
            return false;
        }
        let r = radius_raw as i64;
        let ex = self.extent.x.raw() as i64;
        let ey = self.extent.y.raw() as i64;
        let center_x = center.x.raw() as i64;
        let center_y = center.y.raw() as i64;
        let (bucket_cx, bucket_cy) = match self.boundary {
            Boundary::Toroidal => (center_x.rem_euclid(ex), center_y.rem_euclid(ey)),
            Boundary::Walled => (center_x, center_y),
        };
        let cell_raw = self.coarse_cell_size.raw() as i64;
        let xs = coarse_radius_axis_runs(
            bucket_cx - r,
            bucket_cx + r,
            cell_raw,
            self.coarse_cells_x,
            ex,
            self.boundary,
        );
        let ys = coarse_radius_axis_runs(
            bucket_cy - r,
            bucket_cy + r,
            cell_raw,
            self.coarse_cells_y,
            ey,
            self.boundary,
        );
        if xs.len == 0 || ys.len == 0 {
            return false;
        }
        let r_sq = r as i128 * r as i128;
        let center_in_bounds = match self.boundary {
            Boundary::Toroidal => center_x >= 0 && center_x < ex && center_y >= 0 && center_y < ey,
            Boundary::Walled => true,
        };
        for y_run in &ys.runs[..ys.len] {
            for iy in y_run.0..=y_run.1 {
                let row = iy as usize * self.coarse_cells_x as usize;
                for x_run in &xs.runs[..xs.len] {
                    for ix in x_run.0..=x_run.1 {
                        for &(id, pos) in &self.coarse_buckets[row + ix as usize] {
                            if Some(id) == exclude {
                                continue;
                            }
                            let mut dx = pos.x.raw() as i64 - center_x;
                            let mut dy = pos.y.raw() as i64 - center_y;
                            if self.boundary == Boundary::Toroidal {
                                if center_in_bounds {
                                    if dx < 0 {
                                        dx += ex;
                                    }
                                    if dx > ex / 2 {
                                        dx -= ex;
                                    }
                                    if dy < 0 {
                                        dy += ey;
                                    }
                                    if dy > ey / 2 {
                                        dy -= ey;
                                    }
                                } else {
                                    dx = dx.rem_euclid(ex);
                                    if dx > ex / 2 {
                                        dx -= ex;
                                    }
                                    dy = dy.rem_euclid(ey);
                                    if dy > ey / 2 {
                                        dy -= ey;
                                    }
                                }
                            }
                            let dist_sq = dx as i128 * dx as i128 + dy as i128 * dy as i128;
                            if dist_sq <= r_sq && predicate(id, dist_sq) {
                                return true;
                            }
                        }
                    }
                }
            }
        }
        false
    }
}

fn cells_for_extent(extent: Fx, cell_size: Fx) -> Result<u32, SpatialError> {
    let e = extent.raw() as i128;
    let c = cell_size.raw() as i128;
    // Inputs are validated positive.
    let cells = (e + c - 1) / c;
    if cells <= 0 || cells > u32::MAX as i128 {
        return Err(SpatialError::GridOverflow);
    }
    Ok(cells as u32)
}

fn normalize_raw(value: i64, extent_raw: i64, boundary: Boundary) -> i64 {
    match boundary {
        Boundary::Toroidal => value.rem_euclid(extent_raw),
        Boundary::Walled => value.clamp(0, extent_raw),
    }
}

fn axis_in_toroidal_span(pos: i64, min: i64, max: i64, extent_raw: i64) -> bool {
    let span = max - min;
    if span >= extent_raw {
        true
    } else {
        (pos - min).rem_euclid(extent_raw) <= span
    }
}

fn toroidal_axis_indices(lo: i64, hi: i64, cell_raw: i64, cells: u32, extent_raw: i64) -> Vec<u32> {
    if hi - lo >= extent_raw {
        return (0..cells).collect();
    }
    let i0 = lo.div_euclid(cell_raw);
    let i1 = hi.div_euclid(cell_raw);
    let count = i1 - i0 + 1;
    if count >= cells as i64 {
        return (0..cells).collect();
    }
    let mut indices = Vec::with_capacity(count as usize);
    for k in 0..count {
        indices.push((i0 + k).rem_euclid(cells as i64) as u32);
    }
    indices
}

/// At most two inclusive bucket ranges along one axis (toroidal wrap splits
/// into two runs). Kept on the stack so radius queries do not allocate.
#[derive(Clone, Copy)]
struct AxisRuns {
    runs: [(u32, u32); 2],
    len: usize,
}

impl AxisRuns {
    const EMPTY: Self = Self {
        runs: [(0, 0); 2],
        len: 0,
    };

    fn single(start: u32, end: u32) -> Self {
        Self {
            runs: [(start, end), (0, 0)],
            len: 1,
        }
    }

    fn full(last: u32) -> Self {
        Self::single(0, last)
    }
}

fn coarse_radius_axis_runs(
    lo: i64,
    hi: i64,
    cell_raw: i64,
    cells: u32,
    extent_raw: i64,
    boundary: Boundary,
) -> AxisRuns {
    if cells == 0 || hi < lo {
        return AxisRuns::EMPTY;
    }
    let last = cells - 1;
    match boundary {
        Boundary::Walled => {
            if hi < 0 || lo > extent_raw {
                return AxisRuns::EMPTY;
            }
            let clamped_lo = lo.clamp(0, extent_raw);
            let clamped_hi = hi.clamp(0, extent_raw);
            let effective_hi = if clamped_hi == extent_raw {
                extent_raw - 1
            } else {
                clamped_hi
            };
            let i0 = (clamped_lo / cell_raw).clamp(0, i64::from(last)) as u32;
            let i1 = (effective_hi / cell_raw).clamp(0, i64::from(last)) as u32;
            AxisRuns::single(i0, i1)
        }
        Boundary::Toroidal => {
            if hi - lo >= extent_raw {
                return AxisRuns::full(last);
            }
            let start = lo.rem_euclid(extent_raw);
            let end = start + (hi - lo);
            let bucket =
                |coord: i64| -> u32 { (coord / cell_raw).clamp(0, i64::from(last)) as u32 };
            let i0 = bucket(start);
            if end < extent_raw {
                AxisRuns::single(i0, bucket(end))
            } else {
                let i1 = bucket(end - extent_raw);
                if i0 <= i1 {
                    // The wrapped runs touch/overlap: their union is all buckets.
                    AxisRuns::full(last)
                } else {
                    AxisRuns {
                        runs: [(i0, last), (0, i1)],
                        len: 2,
                    }
                }
            }
        }
    }
}

fn walled_axis_indices(lo: i64, hi: i64, cell_raw: i64, cells: u32, extent_raw: i64) -> Vec<u32> {
    if hi < 0 || lo > extent_raw || hi < lo {
        return Vec::new();
    }
    let clamped_lo = lo.clamp(0, extent_raw);
    let clamped_hi = hi.clamp(0, extent_raw);
    let effective_hi = if clamped_hi == extent_raw {
        extent_raw - 1
    } else {
        clamped_hi
    };
    let i0 = (clamped_lo / cell_raw).clamp(0, cells as i64 - 1) as u32;
    let i1 = (effective_hi / cell_raw).clamp(0, cells as i64 - 1) as u32;
    (i0..=i1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn id(n: u64) -> CellId {
        CellId::new(n)
    }

    fn pos(x: i32, y: i32) -> Vec2 {
        Vec2::from_ints(x, y)
    }

    #[test]
    fn constructor_validation() {
        assert_eq!(
            SpatialIndex::new(Vec2::ZERO, Fx::ONE, Boundary::Toroidal),
            Err(SpatialError::InvalidExtent)
        );
        assert_eq!(
            SpatialIndex::new(Vec2::from_ints(4, 4), Fx::ZERO, Boundary::Walled),
            Err(SpatialError::InvalidCellSize)
        );
        let index =
            SpatialIndex::new(Vec2::from_ints(10, 5), Fx::from_int(2), Boundary::Walled).unwrap();
        assert_eq!(index.cells_x(), 5);
        assert_eq!(index.cells_y(), 3);
        assert!(index.is_empty());
        assert_eq!(
            SpatialIndex::new(Vec2::from_ints(8, 8), Fx::from_raw(1), Boundary::Walled),
            Err(SpatialError::GridOverflow)
        );
    }

    #[test]
    fn insert_update_remove_lifecycle() {
        let mut index =
            SpatialIndex::new(Vec2::from_ints(10, 10), Fx::ONE, Boundary::Walled).unwrap();
        index.insert(id(1), pos(1, 1)).unwrap();
        assert_eq!(
            index.insert(id(1), pos(2, 2)),
            Err(SpatialError::DuplicateId(id(1)))
        );
        assert_eq!(index.len(), 1);
        assert!(index.contains(id(1)));
        assert_eq!(index.get(id(1)), Some(pos(1, 1)));
        assert_eq!(index.cell_coords(pos(1, 1)), (1, 1));

        index.update(id(1), pos(8, 9)).unwrap();
        assert_eq!(index.get(id(1)), Some(pos(8, 9)));
        assert_eq!(index.query_radius(pos(1, 1), Fx::from_int(2)), Vec::new());
        assert_eq!(index.query_radius(pos(8, 9), Fx::from_int(1)), vec![id(1)]);
        assert_eq!(
            index.update(id(2), pos(0, 0)),
            Err(SpatialError::UnknownId(id(2)))
        );

        assert_eq!(index.remove(id(1)), Some(pos(8, 9)));
        assert_eq!(index.remove(id(1)), None);
        assert!(index.is_empty());

        index.upsert(id(3), pos(3, 3)).unwrap();
        index.upsert(id(3), pos(4, 4)).unwrap();
        assert_eq!(index.get(id(3)), Some(pos(4, 4)));
        assert_eq!(index.len(), 1);
    }

    #[test]
    fn positions_normalize_by_boundary() {
        let torus =
            SpatialIndex::new(Vec2::from_ints(10, 10), Fx::ONE, Boundary::Toroidal).unwrap();
        let mut torus = torus;
        torus
            .insert(id(1), Vec2::new(Fx::from_int(-1), Fx::from_int(12)))
            .unwrap();
        assert_eq!(
            torus.get(id(1)),
            Some(Vec2::new(Fx::from_int(9), Fx::from_int(2)))
        );
        torus
            .insert(id(2), Vec2::new(Fx::from_int(10), Fx::from_int(10)))
            .unwrap();
        assert_eq!(torus.get(id(2)), Some(Vec2::ZERO));

        let mut walled =
            SpatialIndex::new(Vec2::from_ints(10, 10), Fx::ONE, Boundary::Walled).unwrap();
        walled
            .insert(id(1), Vec2::new(Fx::from_int(-3), Fx::from_int(20)))
            .unwrap();
        assert_eq!(
            walled.get(id(1)),
            Some(Vec2::new(Fx::ZERO, Fx::from_int(10)))
        );
    }

    #[test]
    fn queries_are_sorted_regardless_of_insertion_order() {
        let mut forward =
            SpatialIndex::new(Vec2::from_ints(10, 10), Fx::ONE, Boundary::Walled).unwrap();
        let mut reverse =
            SpatialIndex::new(Vec2::from_ints(10, 10), Fx::ONE, Boundary::Walled).unwrap();
        let entries = [(5u64, 2, 2), (1, 3, 3), (9, 2, 3), (3, 2, 2), (7, 0, 0)];
        for &(i, x, y) in &entries {
            forward.insert(id(i), pos(x, y)).unwrap();
        }
        for &(i, x, y) in entries.iter().rev() {
            reverse.insert(id(i), pos(x, y)).unwrap();
        }
        let expected = vec![id(1), id(3), id(5), id(9)];
        assert_eq!(forward.query_aabb(pos(2, 2), pos(3, 3)), expected);
        assert_eq!(reverse.query_aabb(pos(2, 2), pos(3, 3)), expected);
        let expected_radius = vec![id(1), id(3), id(5), id(9)];
        assert_eq!(
            reverse.query_radius(pos(2, 2), Fx::from_ratio(15, 10)),
            expected_radius
        );
        assert_eq!(
            forward.iter().collect::<Vec<_>>(),
            reverse.iter().collect::<Vec<_>>()
        );
    }

    #[test]
    fn toroidal_and_walled_radius_differ_across_boundary() {
        for boundary in [Boundary::Toroidal, Boundary::Walled] {
            let mut index = SpatialIndex::new(Vec2::from_ints(10, 10), Fx::ONE, boundary).unwrap();
            index.insert(id(1), pos(0, 5)).unwrap();
            index.insert(id(2), pos(9, 5)).unwrap();
            index
                .insert(id(3), Vec2::new(Fx::from_int(9), Fx::from_int(5)))
                .unwrap();
            let center = Vec2::new(Fx::from_int(9) + Fx::HALF, Fx::from_int(5));
            let hits = index.query_radius(center, Fx::ONE);
            if boundary == Boundary::Toroidal {
                assert_eq!(hits, vec![id(1), id(2), id(3)]);
            } else {
                assert!(hits.contains(&id(3)));
                assert!(!hits.contains(&id(1)));
            }
        }
    }

    #[test]
    fn toroidal_aabb_wraps_and_walled_clamps() {
        let extent = Vec2::from_ints(10, 10);
        let min = Vec2::new(-Fx::HALF, Fx::ZERO);
        let max = Vec2::new(Fx::HALF, Fx::from_int(10));
        for boundary in [Boundary::Toroidal, Boundary::Walled] {
            let mut index = SpatialIndex::new(extent, Fx::ONE, boundary).unwrap();
            index
                .insert(id(1), Vec2::new(Fx::from_raw(16384), Fx::from_int(5)))
                .unwrap(); // 0.25
            index
                .insert(
                    id(2),
                    Vec2::new(Fx::from_raw(9 * 65536 + 49152), Fx::from_int(5)),
                )
                .unwrap(); // 9.75
            let hits = index.query_aabb(min, max);
            if boundary == Boundary::Toroidal {
                assert_eq!(hits, vec![id(1), id(2)]);
            } else {
                assert_eq!(hits, vec![id(1)]);
            }
        }
    }

    #[test]
    fn invalid_queries_return_empty() {
        let mut index =
            SpatialIndex::new(Vec2::from_ints(4, 4), Fx::ONE, Boundary::Walled).unwrap();
        index.insert(id(1), pos(1, 1)).unwrap();
        assert!(index.query_radius(pos(1, 1), Fx::ZERO).is_empty());
        assert!(index.query_radius(pos(1, 1), Fx::NEG_ONE).is_empty());
        assert!(index.query_aabb(pos(3, 3), pos(1, 1)).is_empty());
        assert!(index.query_aabb(pos(10, 10), pos(20, 20)).is_empty());
    }

    #[test]
    fn dense_cluster_and_sparse_points() {
        let mut index =
            SpatialIndex::new(Vec2::from_ints(100, 100), Fx::ONE, Boundary::Walled).unwrap();
        // Dense cluster: 500 cells in the same spatial bucket.
        for i in 0..500u64 {
            let x = Fx::from_raw((i as i32 % 100) * 327);
            let y = Fx::from_raw((i as i32 % 25) * 327);
            index.insert(id(i + 1), Vec2::new(x, y)).unwrap();
        }
        // Sparse points elsewhere.
        for i in 0..50u64 {
            index
                .insert(
                    id(10_000 + i),
                    pos(50 + (i as i32 % 40), 50 + (i as i32 / 40)),
                )
                .unwrap();
        }
        let cluster_hits = index.query_aabb(pos(0, 0), pos(1, 1));
        assert_eq!(cluster_hits.len(), 500);
        assert!(cluster_hits.windows(2).all(|w| w[0] < w[1]));
        let sparse_hits = index.query_aabb(pos(50, 50), pos(50, 50));
        assert_eq!(sparse_hits, vec![id(10_000)]);
        // Query in an empty region only scans that bucket.
        assert!(index.query_aabb(pos(20, 20), pos(30, 30)).is_empty());
    }

    fn reference_normalize(value: i64, extent: i64, boundary: Boundary) -> i64 {
        match boundary {
            Boundary::Toroidal => value.rem_euclid(extent),
            Boundary::Walled => value.clamp(0, extent),
        }
    }

    fn reference_radius(
        entries: &[(CellId, i64, i64)],
        extent: (i64, i64),
        boundary: Boundary,
        center: (i64, i64),
        radius: i64,
    ) -> Vec<CellId> {
        if radius <= 0 {
            return Vec::new();
        }
        let mut out: Vec<CellId> = entries
            .iter()
            .filter(|&&(_, x, y)| {
                let mut dx = x - center.0;
                let mut dy = y - center.1;
                if boundary == Boundary::Toroidal {
                    dx = dx.rem_euclid(extent.0);
                    if dx > extent.0 / 2 {
                        dx -= extent.0;
                    }
                    dy = dy.rem_euclid(extent.1);
                    if dy > extent.1 / 2 {
                        dy -= extent.1;
                    }
                }
                let d2 = dx as i128 * dx as i128 + dy as i128 * dy as i128;
                d2 <= radius as i128 * radius as i128
            })
            .map(|&(id, _, _)| id)
            .collect();
        out.sort_unstable();
        out
    }

    fn reference_aabb(
        entries: &[(CellId, i64, i64)],
        extent: (i64, i64),
        boundary: Boundary,
        min: (i64, i64),
        max: (i64, i64),
    ) -> Vec<CellId> {
        if max.0 < min.0 || max.1 < min.1 {
            return Vec::new();
        }
        let inside = |p: i64, lo: i64, hi: i64, ext: i64| match boundary {
            Boundary::Walled => p >= lo && p <= hi,
            Boundary::Toroidal => {
                let span = hi - lo;
                if span >= ext {
                    true
                } else {
                    (p - lo).rem_euclid(ext) <= span
                }
            }
        };
        let mut out: Vec<CellId> = entries
            .iter()
            .filter(|&&(_, x, y)| {
                inside(x, min.0, max.0, extent.0) && inside(y, min.1, max.1, extent.1)
            })
            .map(|&(id, _, _)| id)
            .collect();
        out.sort_unstable();
        out
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn queries_match_brute_force(
            ext_x in 1i32..=12,
            ext_y in 1i32..=12,
            toroidal in any::<bool>(),
            raw_entries in prop::collection::vec((-2i32..=14, -2i32..=14), 0..24),
            qx in -3i32..=15,
            qy in -3i32..=15,
            qx2 in -3i32..=15,
            qy2 in -3i32..=15,
            radius_raw in -65536i32..=8 * 65536,
        ) {
            let extent = Vec2::from_ints(ext_x, ext_y);
            let boundary = if toroidal { Boundary::Toroidal } else { Boundary::Walled };
            let mut index = SpatialIndex::new(extent, Fx::ONE, boundary).unwrap();
            let mut entries = Vec::new();
            for (i, &(x, y)) in raw_entries.iter().enumerate() {
                let cell_id = id(i as u64 + 1);
                let p = Vec2::from_ints(x, y);
                index.insert(cell_id, p).unwrap();
                let normalized = index.get(cell_id).unwrap();
                entries.push((cell_id, normalized.x.raw() as i64, normalized.y.raw() as i64));
            }
            let ext = (ext_x as i64 * 65536, ext_y as i64 * 65536);
            let center_raw = (qx as i64 * 65536, qy as i64 * 65536);
            let expected_radius = reference_radius(&entries, ext, boundary, center_raw, radius_raw as i64);
            let actual_radius = index.query_radius(
                Vec2::from_ints(qx, qy),
                Fx::from_raw(radius_raw),
            );
            prop_assert_eq!(actual_radius, expected_radius);

            let min_out = Vec2::from_ints(qx.min(qx2), qy.min(qy2));
            let max_out = Vec2::from_ints(qx.max(qx2), qy.max(qy2));
            let expected_aabb = reference_aabb(
                &entries,
                ext,
                boundary,
                (min_out.x.raw() as i64, min_out.y.raw() as i64),
                (max_out.x.raw() as i64, max_out.y.raw() as i64),
            );
            prop_assert_eq!(index.query_aabb(min_out, max_out), expected_aabb);
        }

        #[test]
        fn normalized_positions_match_reference(
            x in -100_000i32..=100_000,
            y in -100_000i32..=100_000,
            toroidal in any::<bool>(),
        ) {
            let extent = Vec2::from_ints(10, 7);
            let boundary = if toroidal { Boundary::Toroidal } else { Boundary::Walled };
            let index = SpatialIndex::new(extent, Fx::ONE, boundary).unwrap();
            let p = Vec2::new(Fx::from_raw(x), Fx::from_raw(y));
            let normalized = index.normalize(p);
            prop_assert_eq!(
                normalized.x.raw() as i64,
                reference_normalize(x as i64, 10 * 65536, boundary)
            );
            prop_assert_eq!(
                normalized.y.raw() as i64,
                reference_normalize(y as i64, 7 * 65536, boundary)
            );
        }
    }
}
