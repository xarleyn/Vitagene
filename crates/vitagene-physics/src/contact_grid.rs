//! Candidate discovery only. Forces and their order are defined by the solver.

use std::collections::BTreeMap;

use vitagene_core::Fx;
use vitagene_world::{Boundary, World};

use crate::PhysicsBody;

// Historical allocation bound. V1 had no candidates beyond it. In v2 it
// selects the storage layout, never whether contacts are evaluated.
const MAX_DENSE_BUCKETS: u64 = 4_194_304;

type Bucket = (u32, u32);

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
    coordinates: Vec<Bucket>,
    storage: Storage,
}

impl ContactGrid {
    pub(crate) fn build(
        world: &World,
        bodies: &[PhysicsBody],
        order: &[usize],
        step: Fx,
        v2: bool,
    ) -> Option<Self> {
        let periodic = world.boundary() == Boundary::Toroidal;
        let size = step.raw() as u32;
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
        let width = count(world.world_width());
        let height = count(world.world_height());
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
                let p = world.normalize_position(body.pos);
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

    /// The caller orders candidates by cell ID and removes duplicates.
    pub(crate) fn candidates(&self, i: usize, bodies: &[PhysicsBody], out: &mut Vec<usize>) {
        let (x, y) = self.coordinates[i];
        let xs = neighbors(x, self.width, self.periodic);
        let ys = neighbors(y, self.height, self.periodic);
        let first = bodies[i].id;
        for row in ys.into_iter().flatten() {
            for column in xs.into_iter().flatten() {
                for &j in self.entries(column, row) {
                    if bodies[j].id > first {
                        out.push(j);
                    }
                }
            }
        }
    }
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
