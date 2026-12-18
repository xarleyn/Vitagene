//! World geometry, topology, and chunk layout configuration.

use vitagene_core::{ChunkPos, Fx, Vec2};

/// Default number of field cells along one side of a chunk.
pub const DEFAULT_CHUNK_SIZE: u32 = 64;
/// Default field grid width in cells.
pub const DEFAULT_WIDTH_CELLS: u32 = 256;
/// Default field grid height in cells.
pub const DEFAULT_HEIGHT_CELLS: u32 = 256;
/// Upper bound on spatial index buckets accepted by configuration validation
/// and [`crate::SpatialIndex::new`] (guards against accidental huge
/// allocations from degenerate spatial cell sizes).
pub const MAX_SPATIAL_BUCKETS: u64 = 1 << 22;

/// Topology of the world boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Boundary {
    /// Opposite edges wrap around (periodic torus).
    Toroidal,
    /// Entities and fields are bounded; no flux crosses the border (walls).
    Walled,
}

impl Boundary {
    /// Returns `true` for [`Boundary::Toroidal`].
    pub const fn is_toroidal(self) -> bool {
        matches!(self, Boundary::Toroidal)
    }

    /// Returns `true` for [`Boundary::Walled`].
    pub const fn is_walled(self) -> bool {
        matches!(self, Boundary::Walled)
    }
}

/// Configuration of the world grid, chunks, and topology.
///
/// The continuous world rectangle is `[0, width_cells * cell_size] x
/// [0, height_cells * cell_size]` (`Fx` units). Field cell `(x, y)` covers
/// that rectangle in world units and has its sample point at its center.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WorldConfig {
    /// Number of field cells along X.
    pub width_cells: u32,
    /// Number of field cells along Y.
    pub height_cells: u32,
    /// Physical size of one field cell in world units (must be positive).
    pub cell_size: Fx,
    /// Number of field cells along one side of a chunk (must be non-zero).
    pub chunk_size: u32,
    /// World boundary topology.
    pub boundary: Boundary,
    /// Cell size of the uniform entity spatial index in world units (positive).
    pub spatial_cell_size: Fx,
}

impl Default for WorldConfig {
    fn default() -> Self {
        Self {
            width_cells: DEFAULT_WIDTH_CELLS,
            height_cells: DEFAULT_HEIGHT_CELLS,
            cell_size: Fx::ONE,
            chunk_size: DEFAULT_CHUNK_SIZE,
            boundary: Boundary::Toroidal,
            spatial_cell_size: Fx::ONE,
        }
    }
}

impl WorldConfig {
    /// Creates a configuration with default chunking, toroidal boundary, and
    /// spatial cell size equal to `cell_size`.
    pub const fn new(width_cells: u32, height_cells: u32, cell_size: Fx) -> Self {
        Self {
            width_cells,
            height_cells,
            cell_size,
            chunk_size: DEFAULT_CHUNK_SIZE,
            boundary: Boundary::Toroidal,
            spatial_cell_size: cell_size,
        }
    }

    /// Creates a configuration sized from a continuous world extent.
    ///
    /// The field grid is rounded up so that it covers the requested extent:
    /// `width_cells = ceil(width / cell_size)`. Invalid inputs yield a config
    /// that fails [`WorldConfig::validate`].
    pub fn from_world_size(width: Fx, height: Fx, cell_size: Fx) -> Self {
        let width_cells = ceil_div_positive(width, cell_size);
        let height_cells = ceil_div_positive(height, cell_size);
        Self {
            width_cells,
            height_cells,
            cell_size,
            chunk_size: DEFAULT_CHUNK_SIZE,
            boundary: Boundary::Toroidal,
            spatial_cell_size: cell_size,
        }
    }

    /// Sets the chunk side length in field cells.
    pub const fn with_chunk_size(mut self, chunk_size: u32) -> Self {
        self.chunk_size = chunk_size;
        self
    }

    /// Sets the boundary topology.
    pub const fn with_boundary(mut self, boundary: Boundary) -> Self {
        self.boundary = boundary;
        self
    }

    /// Sets the uniform spatial index cell size.
    pub const fn with_spatial_cell_size(mut self, spatial_cell_size: Fx) -> Self {
        self.spatial_cell_size = spatial_cell_size;
        self
    }

    /// Number of chunks along X.
    pub fn chunks_x(&self) -> u32 {
        if self.chunk_size == 0 {
            0
        } else {
            self.width_cells.div_ceil(self.chunk_size)
        }
    }

    /// Number of chunks along Y.
    pub fn chunks_y(&self) -> u32 {
        if self.chunk_size == 0 {
            0
        } else {
            self.height_cells.div_ceil(self.chunk_size)
        }
    }

    /// Total number of chunks.
    pub fn chunk_count(&self) -> usize {
        self.chunks_x() as usize * self.chunks_y() as usize
    }

    /// Total number of field cells (saturating for invalid configs).
    pub fn total_cells(&self) -> usize {
        (self.width_cells as usize).saturating_mul(self.height_cells as usize)
    }

    /// Continuous world width in fixed-point world units.
    pub fn world_width(&self) -> Fx {
        self.cell_size.saturating_mul_int(self.width_cells as i64)
    }

    /// Continuous world height in fixed-point world units.
    pub fn world_height(&self) -> Fx {
        self.cell_size.saturating_mul_int(self.height_cells as i64)
    }

    /// Continuous world size `(width, height)`.
    pub fn world_size(&self) -> Vec2 {
        Vec2::new(self.world_width(), self.world_height())
    }

    /// Rectangular extent of a chunk in field cell coordinates, clipped to the
    /// grid for partial edge chunks.
    pub fn chunk_rect(&self, pos: ChunkPos) -> Option<ChunkRect> {
        if self.chunk_size == 0 || pos.x < 0 || pos.y < 0 {
            return None;
        }
        let cx = self.chunks_x();
        let cy = self.chunks_y();
        let ux = pos.x as u32;
        let uy = pos.y as u32;
        if ux >= cx || uy >= cy {
            return None;
        }
        let x0 = ux.checked_mul(self.chunk_size)?;
        let y0 = uy.checked_mul(self.chunk_size)?;
        if x0 >= self.width_cells || y0 >= self.height_cells {
            return None;
        }
        let width = self.chunk_size.min(self.width_cells - x0);
        let height = self.chunk_size.min(self.height_cells - y0);
        Some(ChunkRect {
            pos,
            x0,
            y0,
            width,
            height,
        })
    }

    /// Iterates all chunks in row-major order (`y` ascending, then `x`).
    pub fn iter_chunks(&self) -> ChunkIter {
        ChunkIter {
            config: *self,
            next_x: 0,
            next_y: 0,
            chunks_x: self.chunks_x(),
            chunks_y: self.chunks_y(),
        }
    }

    /// Validates dimensions and fixed-point ranges.
    pub fn validate(&self) -> Result<(), WorldConfigError> {
        if self.width_cells == 0 || self.height_cells == 0 {
            return Err(WorldConfigError::ZeroDimensions);
        }
        if self.chunk_size == 0 {
            return Err(WorldConfigError::ZeroChunkSize);
        }
        if self.cell_size <= Fx::ZERO {
            return Err(WorldConfigError::InvalidCellSize);
        }
        if self.spatial_cell_size <= Fx::ZERO {
            return Err(WorldConfigError::InvalidSpatialCellSize);
        }
        let extent_x = self.width_cells as i128 * self.cell_size.raw() as i128;
        let extent_y = self.height_cells as i128 * self.cell_size.raw() as i128;
        if extent_x > Fx::MAX.raw() as i128 || extent_y > Fx::MAX.raw() as i128 {
            return Err(WorldConfigError::ExtentOverflow);
        }
        let area = self.width_cells as u64 * self.height_cells as u64;
        if area > usize::MAX as u64 {
            return Err(WorldConfigError::GridTooLarge);
        }
        let max_chunks = i32::MAX as u32;
        if self.chunks_x() > max_chunks || self.chunks_y() > max_chunks {
            return Err(WorldConfigError::ChunkOverflow);
        }
        let spatial_cell_raw = self.spatial_cell_size.raw() as i128;
        let spatial_x = ceil_div_i128(extent_x, spatial_cell_raw);
        let spatial_y = ceil_div_i128(extent_y, spatial_cell_raw);
        if spatial_x > u32::MAX as i128 || spatial_y > u32::MAX as i128 {
            return Err(WorldConfigError::SpatialGridTooLarge);
        }
        if spatial_x * spatial_y > MAX_SPATIAL_BUCKETS as i128 {
            return Err(WorldConfigError::SpatialGridTooLarge);
        }
        Ok(())
    }
}

/// Shortest vector from `from` to `to` under the boundary topology.
///
/// For [`Boundary::Toroidal`] each component of `to - from` is wrapped into
/// `(-extent/2, extent/2]` (the positive half-extent is kept on exact ties).
/// For [`Boundary::Walled`] the plain difference `to - from` is returned.
/// `extent` is expected to be positive; non-positive axes fall back to the
/// plain difference.
pub fn min_image_delta(extent: Vec2, boundary: Boundary, from: Vec2, to: Vec2) -> Vec2 {
    match boundary {
        Boundary::Toroidal => Vec2::new(
            Fx::from_raw(wrap_axis_delta(
                to.x.raw() as i64 - from.x.raw() as i64,
                extent.x.raw() as i64,
            )),
            Fx::from_raw(wrap_axis_delta(
                to.y.raw() as i64 - from.y.raw() as i64,
                extent.y.raw() as i64,
            )),
        ),
        Boundary::Walled => Vec2::new(to.x.saturating_sub(from.x), to.y.saturating_sub(from.y)),
    }
}

fn wrap_axis_delta(delta: i64, extent: i64) -> i32 {
    if extent <= 0 {
        return clamp_i64_to_i32(delta);
    }
    let mut wrapped = delta.rem_euclid(extent);
    if wrapped > extent / 2 {
        wrapped -= extent;
    }
    clamp_i64_to_i32(wrapped)
}

fn clamp_i64_to_i32(value: i64) -> i32 {
    value.clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

fn ceil_div_i128(numerator: i128, denominator: i128) -> i128 {
    (numerator + denominator - 1) / denominator
}

fn ceil_div_positive(extent: Fx, cell_size: Fx) -> u32 {
    let e = extent.raw() as i128;
    let c = cell_size.raw() as i128;
    if e <= 0 || c <= 0 {
        return 0;
    }
    let cells = (e + c - 1) / c;
    cells.min(u32::MAX as i128) as u32
}

/// Errors from world configuration validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WorldConfigError {
    #[error("world width and height must be non-zero")]
    ZeroDimensions,
    #[error("chunk size must be non-zero")]
    ZeroChunkSize,
    #[error("field cell size must be positive")]
    InvalidCellSize,
    #[error("spatial cell size must be positive")]
    InvalidSpatialCellSize,
    #[error("world extent exceeds the Q16.16 fixed-point range")]
    ExtentOverflow,
    #[error("world grid area overflows addressable memory")]
    GridTooLarge,
    #[error("chunk grid dimensions exceed ChunkPos range")]
    ChunkOverflow,
    #[error("spatial grid would require too many buckets")]
    SpatialGridTooLarge,
}

/// Axis-aligned cell rectangle covered by a chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChunkRect {
    /// Chunk coordinates.
    pub pos: ChunkPos,
    /// Inclusive first cell X.
    pub x0: u32,
    /// Inclusive first cell Y.
    pub y0: u32,
    /// Number of cells along X (positive; clipped for edge chunks).
    pub width: u32,
    /// Number of cells along Y (positive; clipped for edge chunks).
    pub height: u32,
}

impl ChunkRect {
    /// Exclusive end X.
    pub const fn x1(&self) -> u32 {
        self.x0 + self.width
    }

    /// Exclusive end Y.
    pub const fn y1(&self) -> u32 {
        self.y0 + self.height
    }

    /// Number of cells in the chunk.
    pub fn cell_count(&self) -> usize {
        self.width as usize * self.height as usize
    }

    /// Returns `true` if the cell coordinate lies inside this chunk rectangle.
    pub const fn contains(&self, x: u32, y: u32) -> bool {
        x >= self.x0 && x < self.x0 + self.width && y >= self.y0 && y < self.y0 + self.height
    }

    /// Iterates cells of the chunk in row-major order (`y` ascending, then `x`).
    pub fn cells(&self) -> ChunkCells {
        ChunkCells {
            x0: self.x0,
            y0: self.y0,
            width: self.width,
            height: self.height,
            dx: 0,
            dy: 0,
        }
    }
}

/// Deterministic row-major iterator over the chunks of a world grid.
#[derive(Debug, Clone, Copy)]
pub struct ChunkIter {
    config: WorldConfig,
    next_x: u32,
    next_y: u32,
    chunks_x: u32,
    chunks_y: u32,
}

impl Iterator for ChunkIter {
    type Item = ChunkRect;

    fn next(&mut self) -> Option<ChunkRect> {
        if self.next_y >= self.chunks_y {
            return None;
        }
        let pos = ChunkPos::new(self.next_x as i32, self.next_y as i32);
        let rect = self.config.chunk_rect(pos)?;
        self.next_x += 1;
        if self.next_x >= self.chunks_x {
            self.next_x = 0;
            self.next_y += 1;
        }
        Some(rect)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = if self.next_y >= self.chunks_y {
            0
        } else {
            (self.chunks_y - self.next_y) as usize * self.chunks_x as usize - self.next_x as usize
        };
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for ChunkIter {}

/// Deterministic row-major iterator over the cells of a [`ChunkRect`].
#[derive(Debug, Clone, Copy)]
pub struct ChunkCells {
    x0: u32,
    y0: u32,
    width: u32,
    height: u32,
    dx: u32,
    dy: u32,
}

impl Iterator for ChunkCells {
    type Item = (u32, u32);

    fn next(&mut self) -> Option<(u32, u32)> {
        if self.dy >= self.height {
            return None;
        }
        let cell = (self.x0 + self.dx, self.y0 + self.dy);
        self.dx += 1;
        if self.dx >= self.width {
            self.dx = 0;
            self.dy += 1;
        }
        Some(cell)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = if self.dy >= self.height {
            0
        } else {
            (self.height - self.dy) as usize * self.width as usize - self.dx as usize
        };
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for ChunkCells {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid() {
        let cfg = WorldConfig::default();
        assert_eq!(cfg.validate(), Ok(()));
        assert_eq!(cfg.chunks_x(), 4);
        assert_eq!(cfg.chunks_y(), 4);
        assert_eq!(cfg.chunk_count(), 16);
        assert_eq!(cfg.world_width(), Fx::from_int(256));
        assert_eq!(cfg.world_size(), Vec2::from_ints(256, 256));
        assert_eq!(cfg.boundary, Boundary::Toroidal);
    }

    #[test]
    fn validation_rejects_invalid_configs() {
        let base = WorldConfig::new(8, 8, Fx::ONE);
        let mut cfg = base;
        cfg.width_cells = 0;
        assert_eq!(cfg.validate(), Err(WorldConfigError::ZeroDimensions));
        let mut cfg = base;
        cfg.height_cells = 0;
        assert_eq!(cfg.validate(), Err(WorldConfigError::ZeroDimensions));
        let mut cfg = base;
        cfg.chunk_size = 0;
        assert_eq!(cfg.validate(), Err(WorldConfigError::ZeroChunkSize));
        let mut cfg = base;
        cfg.cell_size = Fx::ZERO;
        assert_eq!(cfg.validate(), Err(WorldConfigError::InvalidCellSize));
        let mut cfg = base;
        cfg.cell_size = Fx::NEG_ONE;
        assert_eq!(cfg.validate(), Err(WorldConfigError::InvalidCellSize));
        let mut cfg = base;
        cfg.spatial_cell_size = Fx::ZERO;
        assert_eq!(
            cfg.validate(),
            Err(WorldConfigError::InvalidSpatialCellSize)
        );
        let mut cfg = base;
        cfg.width_cells = 100_000;
        assert_eq!(cfg.validate(), Err(WorldConfigError::ExtentOverflow));
        // Smaller cells allow many more cells within the fixed-point range.
        let mut cfg = base;
        cfg.width_cells = 1000;
        cfg.cell_size = Fx::from_ratio(1, 100);
        assert_eq!(cfg.validate(), Ok(()));
        // Degenerate spatial cell size would allocate an enormous bucket grid.
        let mut cfg = WorldConfig::new(8, 8, Fx::ONE);
        cfg.spatial_cell_size = Fx::from_raw(1);
        assert_eq!(cfg.validate(), Err(WorldConfigError::SpatialGridTooLarge));
    }

    #[test]
    fn from_world_size_rounds_grid_up() {
        let cfg = WorldConfig::from_world_size(Fx::from_int(10), Fx::from_int(5), Fx::from_int(3));
        assert_eq!(cfg.width_cells, 4);
        assert_eq!(cfg.height_cells, 2);
        assert_eq!(cfg.validate(), Ok(()));
        let invalid = WorldConfig::from_world_size(Fx::ZERO, Fx::ONE, Fx::ONE);
        assert_eq!(invalid.validate(), Err(WorldConfigError::ZeroDimensions));
    }

    #[test]
    fn chunk_rects_cover_non_divisible_grid_once() {
        let cfg = WorldConfig::new(10, 5, Fx::ONE)
            .with_chunk_size(4)
            .with_boundary(Boundary::Walled);
        assert_eq!(cfg.validate(), Ok(()));
        assert_eq!(cfg.chunks_x(), 3);
        assert_eq!(cfg.chunks_y(), 2);
        let rects: Vec<ChunkRect> = cfg.iter_chunks().collect();
        assert_eq!(rects.len(), 6);
        assert_eq!(rects.len(), cfg.iter_chunks().len());
        // Row-major order.
        assert_eq!(rects[0].pos, ChunkPos::new(0, 0));
        assert_eq!(rects[1].pos, ChunkPos::new(1, 0));
        assert_eq!(rects[2].pos, ChunkPos::new(2, 0));
        assert_eq!(rects[3].pos, ChunkPos::new(0, 1));
        // Edge chunks are clipped.
        let last = rects[2];
        assert_eq!((last.x0, last.y0, last.width, last.height), (8, 0, 2, 4));
        let bottom = rects[5];
        assert_eq!(
            (bottom.x0, bottom.y0, bottom.width, bottom.height),
            (8, 4, 2, 1)
        );

        let mut seen = vec![0u8; cfg.total_cells()];
        for rect in &rects {
            assert_eq!(rect.cells().len(), rect.cell_count());
            for (x, y) in rect.cells() {
                assert!(rect.contains(x, y));
                seen[y as usize * cfg.width_cells as usize + x as usize] += 1;
            }
        }
        assert!(seen.iter().all(|&count| count == 1));
        assert!(cfg.chunk_rect(ChunkPos::new(3, 0)).is_none());
        assert!(cfg.chunk_rect(ChunkPos::new(-1, 0)).is_none());
        assert!(cfg.chunk_rect(ChunkPos::new(0, 2)).is_none());
    }

    #[test]
    fn chunk_cells_are_row_major() {
        let cfg = WorldConfig::new(5, 5, Fx::ONE).with_chunk_size(2);
        let rect = cfg.chunk_rect(ChunkPos::new(0, 0)).unwrap();
        let cells: Vec<(u32, u32)> = rect.cells().collect();
        assert_eq!(cells, vec![(0, 0), (1, 0), (0, 1), (1, 1)]);
    }
}
