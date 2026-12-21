//! Candidate discovery only. Forces and their order are defined by the solver.

use std::collections::BTreeMap;

use vitagene_core::{Fx, Vec2};
use vitagene_world::{Boundary, World};

use crate::PhysicsBody;

// Historical allocation bound. V1 had no candidates beyond it. In v2 it
// selects the storage layout, never whether contacts are evaluated.
const MAX_DENSE_BUCKETS: u64 = 4_194_304;

type Bucket = (u32, u32);

/// Two validated positive Q16.16 radii sum to at most 2^32 - 2 raw units.
/// Solver 1 historically saturated the sum before testing for overlap.
fn radius_sum_raw(a: Fx, b: Fx, v2: bool) -> u32 {
    if v2 {
        a.raw() as u32 + b.raw() as u32
    } else {
        a.saturating_add(b).raw() as u32
    }
}

/// Geometry of an overlapping candidate, before checking for a bond.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Contact {
    pub index: usize,
    pub delta: Vec2,
    pub distance_sq: u64,
    pub radius_sum_raw: u32,
}

enum Storage {
    Dense {
        offsets: Vec<usize>,
        entries: Vec<usize>,
    },
    Sparse(BTreeMap<Bucket, Vec<usize>>),
}

pub(crate) struct ContactGrid {
    width: u32,
    height: u32,
    periodic: bool,
    v2: bool,
    extent: Vec2,
    coordinates: Vec<Bucket>,
    storage: Storage,
}

impl ContactGrid {
    pub(crate) fn build(
        world: &World,
        bodies: &[PhysicsBody],
        order: &[usize],
        search_radius: Fx,
        max_radius: Fx,
        v2: bool,
    ) -> Option<Self> {
        Self::build_in(
            (world.world_size(), world.boundary()),
            bodies,
            order,
            search_radius,
            max_radius,
            v2,
            |pos| world.normalize_position(pos),
        )
    }

    pub(crate) fn build_in(
        (extent, boundary): (Vec2, Boundary),
        bodies: &[PhysicsBody],
        order: &[usize],
        search_radius: Fx,
        max_radius: Fx,
        v2: bool,
        normalize: impl Fn(Vec2) -> Vec2,
    ) -> Option<Self> {
        let periodic = boundary == Boundary::Toroidal;
        let diameter = radius_sum_raw(max_radius, max_radius, v2);
        let size = diameter.max(search_radius.raw() as u32);
        // A short final strip can hide a seam contact one extra bucket away.
        // On a v2 torus join it to the last full strip. Every axis now has
        // either a single bucket or a minimum bucket width of one diameter.
        let count = |extent: Fx| {
            let raw = extent.raw() as u32;
            if periodic && v2 {
                (raw / size).max(1)
            } else {
                raw.div_ceil(size)
            }
        };
        let width = count(extent.x);
        let height = count(extent.y);
        let total = u64::from(width) * u64::from(height);
        if total > MAX_DENSE_BUCKETS && !v2 {
            return None;
        }
        let coordinates: Vec<Bucket> = bodies
            .iter()
            .map(|body| {
                if !body.alive {
                    return (0, 0);
                }
                let p = if inside(body.pos, extent) {
                    body.pos
                } else {
                    normalize(body.pos)
                };
                (
                    (p.x.raw() as u32 / size).min(width - 1),
                    (p.y.raw() as u32 / size).min(height - 1),
                )
            })
            .collect();

        let live = || order.iter().copied().filter(|&i| bodies[i].alive);
        let storage = if total > MAX_DENSE_BUCKETS {
            let mut buckets = BTreeMap::<Bucket, Vec<usize>>::new();
            for i in live() {
                buckets.entry(coordinates[i]).or_default().push(i);
            }
            Storage::Sparse(buckets)
        } else {
            // Counting sort. Fill from the back to reuse the prefix sums
            // as cursors and preserve ascending ID order in each bucket.
            let slot = |i: usize| {
                let (x, y) = coordinates[i];
                (y * width + x) as usize
            };
            let mut offsets = vec![0usize; total as usize + 1];
            for i in live() {
                offsets[slot(i)] += 1;
            }
            let mut sum = 0;
            for n in &mut offsets {
                sum += *n;
                *n = sum;
            }
            let mut entries = vec![0; sum];
            for i in live().rev() {
                let cursor = &mut offsets[slot(i)];
                *cursor -= 1;
                entries[*cursor] = i;
            }
            Storage::Dense { offsets, entries }
        };
        Some(Self {
            width,
            height,
            periodic,
            v2,
            extent,
            coordinates,
            storage,
        })
    }

    fn entries(&self, x: u32, y: u32) -> &[usize] {
        match &self.storage {
            Storage::Dense { offsets, entries } => {
                let slot = (y * self.width + x) as usize;
                &entries[offsets[slot]..offsets[slot + 1]]
            }
            Storage::Sparse(buckets) => buckets.get(&(x, y)).map_or(&[], Vec::as_slice),
        }
    }

    /// Each body occurs once, and neighbors yields distinct buckets on each
    /// axis even for one- and two-bucket grids. Visit each higher ID once.
    pub(crate) fn candidates(
        &self,
        i: usize,
        bodies: &[PhysicsBody],
        mut visit: impl FnMut(usize),
    ) {
        let (x, y) = self.coordinates[i];
        let xs = neighbors(x, self.width, self.periodic);
        let ys = neighbors(y, self.height, self.periodic);
        let first = bodies[i].id;
        for row in ys.into_iter().flatten() {
            for column in xs.into_iter().flatten() {
                for &j in self.entries(column, row) {
                    if bodies[j].id > first {
                        visit(j);
                    }
                }
            }
        }
    }

    /// Reject separated pairs before sorting. Only the order of overlapping
    /// pairs affects the solver's saturating force sums.
    pub(crate) fn contacts(&self, i: usize, bodies: &[PhysicsBody], out: &mut Vec<Contact>) {
        let a = &bodies[i];
        self.candidates(i, bodies, |j| {
            let b = &bodies[j];
            let limit = radius_sum_raw(a.radius, b.radius, self.v2);
            let dx = self.delta(a.pos.x, b.pos.x, self.extent.x);
            if dx.unsigned_abs() >= limit {
                return;
            }
            let dy = self.delta(a.pos.y, b.pos.y, self.extent.y);
            if dy.unsigned_abs() >= limit {
                return;
            }
            // Two i32::MIN components reach 2^63, one past i64::MAX.
            let distance_sq =
                u64::from(dx.unsigned_abs()).pow(2) + u64::from(dy.unsigned_abs()).pow(2);
            if distance_sq < u64::from(limit).pow(2) {
                out.push(Contact {
                    index: j,
                    delta: Vec2::new(Fx::from_raw(dx), Fx::from_raw(dy)),
                    distance_sq,
                    radius_sum_raw: limit,
                });
            }
        });
        out.sort_unstable_by_key(|c| bodies[c.index].id);
    }

    fn delta(&self, from: Fx, to: Fx, extent: Fx) -> i32 {
        if !self.periodic {
            return to.saturating_sub(from).raw();
        }
        let period = i64::from(extent.raw());
        let mut d = i64::from(to.raw()) - i64::from(from.raw());
        // Normalized positions need at most one wrap. External callers may
        // supply positions multiple periods apart. Exact half ties stay positive.
        if d < -period || d >= period {
            d = d.rem_euclid(period);
        } else if d < 0 {
            d += period;
        }
        if d > period / 2 {
            d -= period;
        }
        d as i32
    }
}

/// Strict upper bounds work for both topologies. A point on a wall takes
/// the regular normalization path.
pub(crate) fn inside(pos: Vec2, extent: Vec2) -> bool {
    (pos.x.raw() as u32) < extent.x.raw() as u32 && (pos.y.raw() as u32) < extent.y.raw() as u32
}

// One or two buckets on a toroidal axis would otherwise repeat the same
// neighbors. Walled axes have no neighbor beyond either end.
fn neighbors(at: u32, count: u32, periodic: bool) -> [Option<u32>; 3] {
    if count == 1 {
        return [Some(0), None, None];
    }
    if count == 2 {
        return [Some(0), Some(1), None];
    }
    let left = if at > 0 {
        Some(at - 1)
    } else {
        periodic.then_some(count - 1)
    };
    let right = if at + 1 < count {
        Some(at + 1)
    } else {
        periodic.then_some(0)
    };
    [left, Some(at), right]
}
