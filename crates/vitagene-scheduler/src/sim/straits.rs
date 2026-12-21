//! Straits reefs. Cell centers and resource parcels use the same grid.
use super::*;
use std::sync::OnceLock;
use vitagene_world::Boundary;

#[cfg(test)]
#[path = "../../tests/unit/straits.rs"]
mod tests;

/// Width and height of the reference grid in field sites.
const REFERENCE: i64 = 96;
const MIN_SIDE: u32 = 32;

// ADR-0052. In heading order, starting at zero turns (+X).
const POS_X: u8 = 1;
const POS_Y: u8 = 2;
const NEG_X: u8 = 4;
const NEG_Y: u8 = 8;
const WALL_MASK: u8 = POS_X | POS_Y | NEG_X | NEG_Y;
const REEF_SHIFT: u32 = WALL_MASK.count_ones();

pub(crate) fn valid_obstruction(world: &World, mask: u8) -> bool {
    (world.boundary().is_walled() || mask & WALL_MASK == 0)
        && (world.width_cells().min(world.height_cells()) >= MIN_SIDE || mask & !WALL_MASK == 0)
}

/// Compare the boundary-normalized attempt with the actual endpoint. This
/// distinguishes a cancelled axis from a successful slide or a torus wrap.
pub(super) fn obstruction(world: &World, drive: Vec2, attempted: Vec2, target: Vec2) -> u8 {
    let axis = |motion: Fx, wanted: Fx, reached: Fx, limit: Fx, pos: u8, neg: u8| {
        if motion == Fx::ZERO {
            return 0;
        }
        let (bit, edge) = if motion > Fx::ZERO {
            (pos, limit)
        } else {
            (neg, Fx::ZERO)
        };
        if wanted != reached {
            return bit << REEF_SHIFT;
        }
        if world.boundary().is_walled() && reached == edge {
            return bit;
        }
        0
    };
    let size = world.world_size();
    axis(drive.x, attempted.x, target.x, size.x, POS_X, NEG_X)
        | axis(drive.y, attempted.y, target.y, size.y, POS_Y, NEG_Y)
}

pub(super) fn record_obstruction(pending: &mut BTreeMap<CellId, u8>, id: CellId, mask: u8) {
    if mask != 0 {
        *pending.entry(id).or_default() |= mask;
    }
}

/// Ellipses in reference map units (center, radii). Their union leaves
/// passages between the four shoals and unobstructed seams around the map.
const REEFS: [(i64, i64, i64, i64); 19] = [
    (14, 19, 7, 4),
    (19, 22, 6, 4),
    (23, 25, 4, 3),
    (44, 17, 3, 9),
    (47, 23, 4, 7),
    (50, 31, 2, 6),
    (71, 14, 9, 3),
    (79, 18, 5, 6),
    (81, 25, 3, 5),
    (24, 48, 11, 3),
    (34, 46, 5, 3),
    (42, 43, 3, 2),
    (64, 50, 8, 3),
    (73, 52, 5, 3),
    (82, 55, 3, 2),
    (18, 73, 4, 8),
    (23, 78, 6, 4),
    (48, 74, 3, 12),
    (72, 79, 10, 5),
];

/// Whether the field site is a porous rock in the Living Straits map.
/// Only call for rules that opt into this geography.
pub fn straits_reef(width: u32, height: u32, x: u32, y: u32) -> bool {
    if width.min(height) < MIN_SIDE || x >= width || y >= height {
        return false;
    }
    // Work in half-site units, sampling at cell centers.
    let center = |i: u32, n: u32| (2 * i64::from(i) + 1) * REFERENCE / i64::from(n);
    let (a, b) = (center(x, width), center(y, height));
    const SIDE: usize = 2 * REFERENCE as usize;
    static ROCK: OnceLock<[[bool; SIDE]; SIDE]> = OnceLock::new();
    let map = ROCK.get_or_init(|| {
        std::array::from_fn(|y| std::array::from_fn(|x| rock_at(x as i64, y as i64)))
    });
    map[b as usize][a as usize]
}

fn rock_at(a: i64, b: i64) -> bool {
    REEFS.iter().any(|&(cx, cy, rx, ry)| {
        let dx = a - 2 * cx;
        let dy = b - 2 * cy;
        dx.abs() <= 2 * rx
            && dy.abs() <= 2 * ry
            && (dx * ry).pow(2) + (dy * rx).pow(2) <= 4 * (rx * ry).pow(2)
    })
}

/// Walk the crossed grid faces in exact order. For a corner we also test
/// the two incident sites, so diagonal moves cannot cut through a cape.
pub(super) fn clear(world: &World, from: Vec2, delta: Vec2) -> bool {
    let (w, h) = (world.width_cells(), world.height_cells());
    if w.min(h) < MIN_SIDE {
        return true;
    }
    let span = i64::from(world.cell_size().raw());
    let torus = world.boundary() == Boundary::Toroidal;
    let limit = |v: i64, n: u32| {
        if torus {
            v
        } else {
            v.clamp(0, span * i64::from(n) - 1)
        }
    };
    let (x0, y0) = (
        limit(i64::from(from.x.raw()), w),
        limit(i64::from(from.y.raw()), h),
    );
    let (dx, dy) = (i64::from(delta.x.raw()), i64::from(delta.y.raw()));
    let (mut x, mut y) = (x0.div_euclid(span), y0.div_euclid(span));
    let (tx, ty) = (
        limit(x0 + dx, w).div_euclid(span),
        limit(y0 + dy, h).div_euclid(span),
    );
    if x == tx && y == ty {
        return true;
    }
    // Pathological custom MOVE lengths must not induce unbounded multi-lap work.
    if (x - tx).abs() > i64::from(w) || (y - ty).abs() > i64::from(h) {
        return false;
    }
    let blocked = |a: i64, b: i64| {
        straits_reef(
            w,
            h,
            a.rem_euclid(i64::from(w)) as u32,
            b.rem_euclid(i64::from(h)) as u32,
        )
    };
    let (sx, sy) = (dx.signum(), dy.signum());
    let next = |v: i64, d: i64| {
        if d > 0 {
            span - v.rem_euclid(span)
        } else {
            v.rem_euclid(span)
        }
    };
    let (mut nx, mut ny) = (next(x0, dx), next(y0, dy));
    while (x, y) != (tx, ty) {
        let step_x = x != tx && (y == ty || nx * dy.abs() <= ny * dx.abs());
        let step_y = y != ty && (x == tx || ny * dx.abs() <= nx * dy.abs());
        if step_x && step_y && (blocked(x + sx, y) || blocked(x, y + sy)) {
            return false;
        }
        if step_x {
            x += sx;
            nx += span;
        }
        if step_y {
            y += sy;
            ny += span;
        }
        if blocked(x, y) {
            return false;
        }
    }
    true
}

/// Slide along a free axis when a straight segment hits a reef.
pub(super) fn travel(world: &World, from: Vec2, delta: Vec2) -> Vec2 {
    if clear(world, from, delta) {
        return world.offset_position(from, delta);
    }
    if delta.x != Fx::ZERO && delta.y != Fx::ZERO {
        let mut axes = [Vec2::new(delta.x, Fx::ZERO), Vec2::new(Fx::ZERO, delta.y)];
        if delta.x.raw().unsigned_abs() < delta.y.raw().unsigned_abs() {
            axes.swap(0, 1);
        }
        for axis in axes {
            if clear(world, from, axis) {
                return world.offset_position(from, axis);
            }
        }
    }
    from
}

pub(super) fn constrain_body(world: &World, from: Vec2, body: &mut PhysicsBody) {
    if from == body.pos {
        return;
    }
    let delta = world.min_image_delta(from, body.pos);
    let target = travel(world, from, delta);
    if target.x != body.pos.x {
        body.vel.x = Fx::ZERO;
        body.remainders.pos_x = 0;
        body.remainders.vel_x = 0;
    }
    if target.y != body.pos.y {
        body.vel.y = Fx::ZERO;
        body.remainders.pos_y = 0;
        body.remainders.vel_y = 0;
    }
    body.pos = target;
}

impl Simulation {
    /// Only the automatic layout may search for additional slots. Preserve
    /// the original positions when they fit and the requested spacing when
    /// extending. Each attempt doubles its area, bounding total work.
    pub(super) fn straits_lattice(&self, count: u32, spacing: Fx) -> Result<Vec<Vec2>, SimError> {
        let initial = founder_positions(count, &self.world, spacing);
        if initial.iter().all(|&p| !self.is_reef(p)) {
            return Ok(initial);
        }
        let size = self.world.world_size();
        let step = spacing.raw();
        let cols = (size.x.raw() / step).max(1) as u32;
        let rows = (size.y.raw() / step).max(1) as u32;
        let capacity = cols.saturating_mul(rows);
        let mut area = count;
        while area < capacity {
            area = area.saturating_mul(2).min(capacity);
            let nx = ((area - 1).isqrt() + 1).clamp(area.div_ceil(rows), cols);
            let ny = area.div_ceil(nx);
            let origin = |extent: Fx, n: u32| (extent.raw() - (n - 1) as i32 * step) / 2;
            let left = origin(size.x, nx);
            let bottom = origin(size.y, ny);
            let positions: Vec<_> = (0..area)
                .map(|i| {
                    Vec2::new(
                        Fx::from_raw(left + (i % nx) as i32 * step),
                        Fx::from_raw(bottom + (i / nx) as i32 * step),
                    )
                })
                .filter(|&p| !self.is_reef(p))
                .take(count as usize)
                .collect();
            if positions.len() == count as usize {
                return Ok(positions);
            }
        }
        Err(SimError::Invariant(
            "not enough open water for the requested founder spacing",
        ))
    }

    /// Local rock test for a normalized or wrapped position.
    pub fn is_reef(&self, position: Vec2) -> bool {
        if !self.config.ruleset.uses_straits() {
            return false;
        }
        let (x, y, _) = field_cell_coords(&self.world, self.world.normalize_position(position));
        straits_reef(self.world.width_cells(), self.world.height_cells(), x, y)
    }
}
