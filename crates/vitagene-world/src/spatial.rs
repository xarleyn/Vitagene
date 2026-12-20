//! Deterministic uniform-grid spatial index for cell positions.

use std::collections::BTreeMap;

use vitagene_core::{CellId, Fx, Vec2};

use crate::config::{Boundary, MAX_SPATIAL_BUCKETS};

/// Replay the original swap-removals, indexing a crowded bucket just once.
fn remove_from_bucket<T>(bucket: &mut Vec<T>, ids: &[CellId], key: impl Fn(&T) -> CellId) {
    if let [id] = ids {
        if let Some(index) = bucket.iter().position(|item| key(item) == *id) {
            bucket.swap_remove(index);
        }
        return;
    }
    let mut slots: BTreeMap<_, _> = bucket
        .iter()
        .enumerate()
        .map(|(index, item)| (key(item), index))
        .collect();
    for id in ids {
        if let Some(index) = slots.remove(id) {
            bucket.swap_remove(index);
            if let Some(moved) = bucket.get(index) {
                slots.insert(key(moved), index);
            }
        }
    }
}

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

    /// Delete IDs in order, preserving the exact bucket order produced by
    /// repeated `remove` calls even when many cells occupy the same position.
    pub fn remove_cells_in_order(&mut self, ids: &[CellId]) {
        let mut fine = BTreeMap::<usize, Vec<CellId>>::new();
        let mut coarse = BTreeMap::<usize, Vec<CellId>>::new();
        for &id in ids {
            if let Some(pos) = self.positions.remove(&id) {
                fine.entry(self.bucket_of_normalized(pos))
                    .or_default()
                    .push(id);
                coarse
                    .entry(self.coarse_bucket_of_normalized(pos))
                    .or_default()
                    .push(id);
            }
        }
        for (index, ids) in fine {
            remove_from_bucket(&mut self.buckets[index], &ids, |id| *id);
        }
        for (index, ids) in coarse {
            remove_from_bucket(&mut self.coarse_buckets[index], &ids, |(id, _)| *id);
        }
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
#[path = "../tests/unit/spatial.rs"]
mod tests;
