//! CPU picking index over screen-space cell instances.
//!
//! Cells are inserted into a uniform bucket grid by their screen-space AABB
//! (expanded by the pick slop). Buckets are stored in compressed-row form
//! (offsets + flat entry array) so building the index performs a fixed number
//! of allocations regardless of viewport size. A pick only inspects the
//! buckets around the queried point, so picking stays O(1) on average and never
//! reads back GPU state. Ties are resolved deterministically: smallest centre
//! distance first, then smallest cell id.

use crate::frame::CellInstance;
use crate::math::{Vec2, ViewSize};

/// Result of a successful pick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PickHit {
    /// Stable id of the picked cell.
    pub cell_id: u64,
    /// Index of the cell inside `ViewFrame::cells`.
    pub cell_index: usize,
    /// Distance from the queried point to the cell centre, in pixels.
    pub distance_px: f32,
    /// `true` when the point lies inside the cell body radius (not just slop).
    pub inside_radius: bool,
}

/// Uniform screen-space grid indexing cell instances for picking.
#[derive(Debug, Clone, PartialEq)]
pub struct PickingIndex {
    grid_w: u32,
    grid_h: u32,
    bucket_px: f32,
    slop_px: f32,
    /// CSR offsets, length `grid_w * grid_h + 1`.
    bucket_offsets: Vec<u32>,
    /// CSR cell indices, length `bucket_offsets.last()`.
    entries: Vec<u32>,
}

impl Default for PickingIndex {
    fn default() -> Self {
        Self::empty(4.0, 32.0)
    }
}

impl PickingIndex {
    /// An index with no cells. `bucket_px` and `slop_px` are sanitized to safe
    /// positive defaults.
    pub fn empty(slop_px: f32, bucket_px: f32) -> Self {
        Self {
            grid_w: 1,
            grid_h: 1,
            bucket_px: sanitize_bucket(bucket_px),
            slop_px: sanitize_slop(slop_px),
            bucket_offsets: vec![0, 0],
            entries: Vec::new(),
        }
    }

    /// Builds an index over `cells` positioned in a `viewport`-sized screen.
    pub fn build(cells: &[CellInstance], viewport: ViewSize, bucket_px: f32, slop_px: f32) -> Self {
        let bucket_px = sanitize_bucket(bucket_px);
        let slop_px = sanitize_slop(slop_px);
        if cells.is_empty() || !viewport.is_valid() {
            return Self::empty(slop_px, bucket_px);
        }
        // Keep the grid bounded even if a caller passes an absurd viewport.
        let max_dim = 4096_u32;
        let grid_w = ((viewport.width / bucket_px).ceil() as u32).clamp(1, max_dim);
        let grid_h = ((viewport.height / bucket_px).ceil() as u32).clamp(1, max_dim);
        let bucket_count = (grid_w as usize) * (grid_h as usize);
        let grid_extent_x = grid_w as f32 * bucket_px;
        let grid_extent_y = grid_h as f32 * bucket_px;

        // Pass 1: count bucket entries.
        let mut counts = vec![0u32; bucket_count];
        let mut ranges: Vec<(u32, u32, u32, u32)> = Vec::with_capacity(cells.len());
        for cell in cells {
            let (bx0, by0, bx1, by1) = cell_bucket_range(
                cell,
                bucket_px,
                slop_px,
                grid_w,
                grid_h,
                grid_extent_x,
                grid_extent_y,
            );
            ranges.push((bx0, by0, bx1, by1));
            if bx0 > bx1 || by0 > by1 {
                continue;
            }
            for by in by0..=by1 {
                let row = by as usize * grid_w as usize;
                for bx in bx0..=bx1 {
                    counts[row + bx as usize] += 1;
                }
            }
        }

        // Prefix sum into CSR offsets.
        let mut bucket_offsets = Vec::with_capacity(bucket_count + 1);
        bucket_offsets.push(0u32);
        let mut total = 0u32;
        for count in &counts {
            total += *count;
            bucket_offsets.push(total);
        }

        // Pass 2: fill flat entries using a cursor per bucket.
        let mut cursor = bucket_offsets[..bucket_count].to_vec();
        let mut entries = vec![0u32; total as usize];
        for (index, &(bx0, by0, bx1, by1)) in ranges.iter().enumerate() {
            if bx0 > bx1 || by0 > by1 {
                continue;
            }
            for by in by0..=by1 {
                let row = by as usize * grid_w as usize;
                for bx in bx0..=bx1 {
                    let bucket = row + bx as usize;
                    let slot = cursor[bucket] as usize;
                    entries[slot] = index as u32;
                    cursor[bucket] += 1;
                }
            }
        }

        Self {
            grid_w,
            grid_h,
            bucket_px,
            slop_px,
            bucket_offsets,
            entries,
        }
    }

    #[inline]
    pub fn slop_px(&self) -> f32 {
        self.slop_px
    }

    #[inline]
    pub fn bucket_px(&self) -> f32 {
        self.bucket_px
    }

    /// Number of grid buckets (mostly useful for diagnostics/tests).
    #[inline]
    pub fn bucket_count(&self) -> usize {
        self.bucket_offsets.len().saturating_sub(1)
    }

    /// Finds the nearest cell under `point` (screen pixels) within
    /// `cell.screen_radius + slop_px`.
    pub fn pick(&self, point: Vec2, cells: &[CellInstance]) -> Option<PickHit> {
        if cells.is_empty() || self.entries.is_empty() || !point.is_finite() {
            return None;
        }
        let bx = (point.x / self.bucket_px).floor() as i64;
        let by = (point.y / self.bucket_px).floor() as i64;
        if bx < 0 || by < 0 || bx >= self.grid_w as i64 || by >= self.grid_h as i64 {
            return None;
        }

        let mut best: Option<(f32, u64, u32)> = None;
        let bx0 = (bx - 1).max(0);
        let by0 = (by - 1).max(0);
        let bx1 = (bx + 1).min(self.grid_w as i64 - 1);
        let by1 = (by + 1).min(self.grid_h as i64 - 1);
        for cy in by0..=by1 {
            let row = cy as usize * self.grid_w as usize;
            for cx in bx0..=bx1 {
                let bucket = row + cx as usize;
                let start = self.bucket_offsets[bucket] as usize;
                let end = self.bucket_offsets[bucket + 1] as usize;
                for &cell_index in &self.entries[start..end] {
                    let Some(cell) = cells.get(cell_index as usize) else {
                        continue;
                    };
                    let dx = cell.screen_x - point.x;
                    let dy = cell.screen_y - point.y;
                    let distance = (dx * dx + dy * dy).sqrt();
                    if !distance.is_finite() {
                        continue;
                    }
                    let reach = cell.screen_radius.max(0.0) + self.slop_px;
                    if distance > reach {
                        continue;
                    }
                    let better = match best {
                        None => true,
                        Some((best_distance, best_id, _)) => {
                            match distance.total_cmp(&best_distance) {
                                std::cmp::Ordering::Less => true,
                                std::cmp::Ordering::Equal => cell.id < best_id,
                                std::cmp::Ordering::Greater => false,
                            }
                        }
                    };
                    if better {
                        best = Some((distance, cell.id, cell_index));
                    }
                }
            }
        }

        best.map(|(distance_px, cell_id, cell_index)| {
            let cell = &cells[cell_index as usize];
            PickHit {
                cell_id,
                cell_index: cell_index as usize,
                distance_px,
                inside_radius: distance_px <= cell.screen_radius.max(0.0) + 1e-4,
            }
        })
    }
}

/// Inclusive bucket range touched by a cell's slop-expanded AABB, already
/// clamped to the grid. Returns `(1, 1, 0, 0)` (`bx0 > bx1`) when the cell is
/// entirely outside the grid.
fn cell_bucket_range(
    cell: &CellInstance,
    bucket_px: f32,
    slop_px: f32,
    grid_w: u32,
    grid_h: u32,
    grid_extent_x: f32,
    grid_extent_y: f32,
) -> (u32, u32, u32, u32) {
    let outside = (1, 1, 0, 0);
    if !cell.screen_x.is_finite() || !cell.screen_y.is_finite() || !cell.screen_radius.is_finite() {
        return outside;
    }
    let reach = cell.screen_radius.max(0.0) + slop_px;
    let min_x = cell.screen_x - reach;
    let max_x = cell.screen_x + reach;
    let min_y = cell.screen_y - reach;
    let max_y = cell.screen_y + reach;
    if max_x < 0.0 || max_y < 0.0 || min_x > grid_extent_x || min_y > grid_extent_y {
        return outside;
    }
    let bx0 = (min_x.max(0.0) / bucket_px).floor() as i64;
    let by0 = (min_y.max(0.0) / bucket_px).floor() as i64;
    let bx1 = (max_x.min(grid_extent_x) / bucket_px).floor() as i64;
    let by1 = (max_y.min(grid_extent_y) / bucket_px).floor() as i64;
    (
        bx0.clamp(0, grid_w as i64 - 1) as u32,
        by0.clamp(0, grid_h as i64 - 1) as u32,
        bx1.clamp(0, grid_w as i64 - 1) as u32,
        by1.clamp(0, grid_h as i64 - 1) as u32,
    )
}

fn sanitize_bucket(bucket_px: f32) -> f32 {
    if bucket_px.is_finite() && bucket_px >= 1.0 {
        bucket_px
    } else {
        32.0
    }
}

fn sanitize_slop(slop_px: f32) -> f32 {
    if slop_px.is_finite() && slop_px >= 0.0 {
        slop_px
    } else {
        0.0
    }
}
