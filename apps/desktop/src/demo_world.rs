//! Synthetic demo world for the GPUI lab shell (stage 3 visual foundation).
//!
//! **No simulation core is connected.** This module generates a deterministic
//! cloud of drifting bioluminescent "cells" and a handful of bonds so the
//! viewport, picking, inspector, timeline and status bar can be exercised with
//! real data flowing through `vitagene-render`. It is explicitly labelled as a
//! synthetic demo in the UI; it is not an ecology or a simulation model.

use std::collections::VecDeque;
use std::f32::consts::TAU;
use std::rc::Rc;

use vitagene_render::{RenderBond, RenderCell, WorldRect, WorldSnapshot};

/// Demo snapshot rate (Hz). The UI interpolates between consecutive snapshots.
pub const DEMO_SIM_HZ: f32 = 30.0;
/// Number of samples kept for the synthetic timeline chart.
pub const HISTORY_LEN: usize = 40;

/// World extent of the demo (world units, y up).
pub const WORLD_BOUNDS: WorldRect = WorldRect::new(-640.0, -400.0, 640.0, 400.0);
/// World region framed by the initial camera (closer than the full world, so
/// the first view shows a mix of near/mid/far LOD cells).
pub const INITIAL_VIEW_BOUNDS: WorldRect = WorldRect::new(-560.0, -350.0, 560.0, 350.0);

/// Selectable cell-count presets for the demo.
pub const DENSITY_PRESETS: [usize; 3] = [2_500, 5_000, 10_000];
/// Labels matching [`DENSITY_PRESETS`].
pub const DENSITY_LABELS: [&str; 3] = ["2.5K", "5K", "10K"];

/// Demo-only archetype labels. These describe the synthetic generator, not
/// simulation species (Vitagene has no hardcoded species).
#[derive(Debug, Clone, Copy)]
pub struct DemoKind {
    pub name: &'static str,
    pub role: &'static str,
}

pub const DEMO_KINDS: [DemoKind; 4] = [
    DemoKind {
        name: "CYAN",
        role: "motile drift",
    },
    DemoKind {
        name: "TEAL",
        role: "producer-like",
    },
    DemoKind {
        name: "AMBER",
        role: "spore-like",
    },
    DemoKind {
        name: "MAGENTA",
        role: "mutant-like",
    },
];

/// Static per-cell metadata used by the inspector.
#[derive(Debug, Clone, Copy)]
pub struct DemoCellMeta {
    pub radius_world: f32,
    pub bond_count: u32,
}

/// Current-step state of a demo cell, interpolated between snapshots.
#[derive(Debug, Clone, Copy)]
pub struct DemoCellState {
    pub kind: u16,
    pub energy: f32,
    pub world_x: f32,
    pub world_y: f32,
    pub radius_world: f32,
    pub bond_count: u32,
}

#[derive(Debug, Clone, Copy)]
struct Cluster {
    cx: f32,
    cy: f32,
    ax: f32,
    ay: f32,
    wx: f32,
    wy: f32,
    px: f32,
    py: f32,
}

#[derive(Debug, Clone, Copy)]
struct DemoCell {
    id: u64,
    kind: u16,
    radius: f32,
    base_energy: f32,
    /// Home position including cluster centre (before cluster/drift motion).
    home_x: f32,
    home_y: f32,
    cluster: Option<u16>,
    ax: f32,
    ay: f32,
    wx: f32,
    wy: f32,
    px: f32,
    py: f32,
}

#[derive(Debug, Clone, Copy)]
struct BondSpec {
    id: u64,
    a_index: u32,
    b_index: u32,
    signal: u16,
    strength: f32,
}

/// Deterministic xorshift64* PRNG local to the demo generator.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform `f32` in `[0, 1)`.
    fn unit(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u64 << 24) as f32)
    }

    fn range(&mut self, min: f32, max: f32) -> f32 {
        min + (max - min) * self.unit()
    }

    /// Roughly normal value with mean 0 and the given sigma (sum of 3 uniforms).
    fn gaussian(&mut self, sigma: f32) -> f32 {
        (self.unit() + self.unit() + self.unit() - 1.5) * 2.0 * sigma
    }
}

/// Owns the synthetic population, its motion parameters, precomputed bonds and
/// the two most recent snapshots for interpolation.
pub struct DemoWorld {
    cell_count: usize,
    cells: Vec<DemoCell>,
    bonds: Vec<BondSpec>,
    bond_counts: Vec<u32>,
    clusters: Vec<Cluster>,
    step: u64,
    accumulator: f32,
    prev: Rc<WorldSnapshot>,
    cur: Rc<WorldSnapshot>,
    history: VecDeque<f32>,
    avg_energy: f32,
    producer_fraction: f32,
}

impl DemoWorld {
    /// Builds a deterministic demo world with `cell_count` cells (minimum 1).
    pub fn new(cell_count: usize) -> Self {
        let cell_count = cell_count.max(1);
        let seed = 0x51A7_E5EED_u64 ^ (cell_count as u64).wrapping_mul(0x9E37_79B9);
        let mut rng = Rng::new(seed);

        const CLUSTER_TARGET: usize = 30;
        let cluster_count = (cell_count / CLUSTER_TARGET).clamp(4, 320).min(cell_count);
        let mut clusters = Vec::with_capacity(cluster_count);
        for _ in 0..cluster_count {
            clusters.push(Cluster {
                cx: rng.range(-545.0, 545.0),
                cy: rng.range(-305.0, 305.0),
                ax: rng.range(5.0, 16.0),
                ay: rng.range(4.0, 13.0),
                wx: rng.range(0.10, 0.32),
                wy: rng.range(0.08, 0.28),
                px: rng.range(0.0, TAU),
                py: rng.range(0.0, TAU),
            });
        }

        let clustered = ((cell_count as f32) * 0.78).round() as usize;
        let radius_scale = (2500.0 / cell_count as f32).powf(0.10);
        let mut cells = Vec::with_capacity(cell_count);
        for index in 0..cell_count {
            let roll = rng.unit();
            let kind: u16 = if roll < 0.32 {
                0
            } else if roll < 0.72 {
                1
            } else if roll < 0.87 {
                2
            } else {
                3
            };
            let radius = (1.4 + rng.unit().powf(1.6) * 5.0) * radius_scale;
            let base_energy = rng.range(0.35, 1.0);

            let (home_x, home_y, cluster) = if index < clustered {
                let cluster_index = index % cluster_count;
                let cluster = &clusters[cluster_index];
                let ox = rng.gaussian(17.0);
                let oy = rng.gaussian(15.0);
                (
                    (cluster.cx + ox).clamp(-620.0, 620.0),
                    (cluster.cy + oy).clamp(-380.0, 380.0),
                    Some(cluster_index as u16),
                )
            } else {
                (rng.range(-615.0, 615.0), rng.range(-375.0, 375.0), None)
            };

            cells.push(DemoCell {
                id: index as u64 + 1,
                kind,
                radius,
                base_energy,
                home_x,
                home_y,
                cluster,
                ax: rng.range(1.0, 4.0),
                ay: rng.range(1.0, 4.0),
                wx: rng.range(0.25, 1.0),
                wy: rng.range(0.25, 1.0),
                px: rng.range(0.0, TAU),
                py: rng.range(0.0, TAU),
            });
        }

        // Ring bonds inside a limited number of clusters ("a few connections").
        let bonded_clusters = cluster_count.min(20);
        let mut bond_members: Vec<Vec<u32>> = vec![Vec::new(); bonded_clusters];
        for (index, cell) in cells.iter().enumerate() {
            if let Some(cluster) = cell.cluster {
                let cluster = cluster as usize;
                if cluster < bonded_clusters {
                    bond_members[cluster].push(index as u32);
                }
            }
        }
        let mut bonds = Vec::new();
        let mut bond_id = 1u64;
        for (cluster_index, members) in bond_members.iter().enumerate() {
            if members.len() < 2 {
                continue;
            }
            let signal = (cluster_index % 4) as u16;
            for pair in 0..members.len() {
                let a = members[pair];
                let b = members[(pair + 1) % members.len()];
                bonds.push(BondSpec {
                    id: bond_id,
                    a_index: a,
                    b_index: b,
                    signal,
                    strength: rng.range(0.5, 1.0),
                });
                bond_id += 1;
            }
        }
        bonds.sort_by_key(|bond| bond.id);

        let mut bond_counts = vec![0u32; cell_count];
        for bond in &bonds {
            bond_counts[bond.a_index as usize] += 1;
            bond_counts[bond.b_index as usize] += 1;
        }

        let avg_energy = cells.iter().map(|c| c.base_energy).sum::<f32>() / cell_count as f32;
        let producers = cells.iter().filter(|c| c.kind == 1).count();
        let producer_fraction = producers as f32 / cell_count as f32;

        let mut world = Self {
            cell_count,
            cells,
            bonds,
            bond_counts,
            clusters,
            step: 0,
            accumulator: 0.0,
            prev: Rc::new(WorldSnapshot::new(0)),
            cur: Rc::new(WorldSnapshot::new(1)),
            history: VecDeque::with_capacity(HISTORY_LEN),
            avg_energy,
            producer_fraction,
        };
        world.prev = Rc::new(world.build_snapshot(0));
        world.cur = Rc::new(world.build_snapshot(1));
        // Pre-fill history so the timeline chart is populated at startup.
        for index in 0..HISTORY_LEN {
            let virtual_step = index as f32 - (HISTORY_LEN as f32 - 1.0);
            let sample = world.synthetic_sample(virtual_step);
            world.history.push_back(sample);
        }
        debug_assert_eq!(world.history.len(), HISTORY_LEN);
        world
    }

    pub fn cell_count(&self) -> usize {
        self.cell_count
    }

    pub fn bond_count(&self) -> usize {
        self.bonds.len()
    }

    /// Integer step index of the latest completed snapshot (tick counter).
    pub fn step(&self) -> u64 {
        self.step
    }

    /// Interpolation weight between `prev_snapshot()` and `cur_snapshot()`.
    pub fn alpha(&self) -> f32 {
        self.accumulator.clamp(0.0, 1.0)
    }

    pub fn prev_snapshot(&self) -> Rc<WorldSnapshot> {
        Rc::clone(&self.prev)
    }

    pub fn cur_snapshot(&self) -> Rc<WorldSnapshot> {
        Rc::clone(&self.cur)
    }

    pub fn history(&self) -> &VecDeque<f32> {
        &self.history
    }

    /// Advances the demo by `dt_seconds` of wall time. Emits as many 30 Hz
    /// snapshots as needed and returns how many were produced.
    pub fn advance(&mut self, dt_seconds: f32) -> u32 {
        if !dt_seconds.is_finite() || dt_seconds <= 0.0 {
            return 0;
        }
        self.accumulator += dt_seconds.clamp(0.0, 0.1) * DEMO_SIM_HZ;
        let mut produced = 0u32;
        while self.accumulator >= 1.0 && produced < 8 {
            self.accumulator -= 1.0;
            self.prev = Rc::clone(&self.cur);
            self.step += 1;
            self.cur = Rc::new(self.build_snapshot(self.step + 1));
            produced += 1;
            if self.history.len() >= HISTORY_LEN {
                self.history.pop_front();
            }
            let sample = self.synthetic_sample(self.step as f32);
            self.history.push_back(sample);
        }
        if self.accumulator > 1.0 {
            self.accumulator = self.accumulator.fract();
        }
        produced
    }

    /// Static per-cell metadata for the inspector.
    pub fn cell_meta(&self, id: u64) -> Option<DemoCellMeta> {
        let index = id.checked_sub(1)? as usize;
        let cell = self.cells.get(index)?;
        Some(DemoCellMeta {
            radius_world: cell.radius,
            bond_count: self.bond_counts[index],
        })
    }

    /// Current interpolated state of a cell (works even when the cell is
    /// currently outside the viewport and therefore absent from `ViewFrame`).
    pub fn cell_state(&self, id: u64) -> Option<DemoCellState> {
        let index = id.checked_sub(1)? as usize;
        let meta = self.cell_meta(id)?;
        let prev = self.prev.cells.get(index)?;
        let cur = self.cur.cells.get(index)?;
        let alpha = self.alpha();
        let p0 = prev.world_position();
        let p1 = cur.world_position();
        Some(DemoCellState {
            kind: cur.kind,
            energy: prev.energy_norm() + (cur.energy_norm() - prev.energy_norm()) * alpha,
            world_x: p0.x + (p1.x - p0.x) * alpha,
            world_y: p0.y + (p1.y - p0.y) * alpha,
            radius_world: prev.world_radius() + (cur.world_radius() - prev.world_radius()) * alpha,
            bond_count: meta.bond_count,
        })
    }

    /// Synthesizes the snapshot for snapshot index `index` (time = index / 30 s).
    fn build_snapshot(&self, index: u64) -> WorldSnapshot {
        let t = index as f32 / DEMO_SIM_HZ;
        // Cluster-level drift is shared by all cells of the cluster.
        let cluster_offsets: Vec<(f32, f32)> = self
            .clusters
            .iter()
            .map(|cluster| {
                (
                    cluster.ax * (cluster.wx * t + cluster.px).sin(),
                    cluster.ay * (cluster.wy * t + cluster.py).sin(),
                )
            })
            .collect();

        let mut snapshot = WorldSnapshot::new(index);
        snapshot.cells.reserve_exact(self.cell_count);
        for cell in &self.cells {
            let (cluster_x, cluster_y) = match cell.cluster {
                Some(cluster) => cluster_offsets[cluster as usize],
                None => (0.0, 0.0),
            };
            let x = cell.home_x + cluster_x + cell.ax * (cell.wx * t + cell.px).sin();
            let y = cell.home_y + cluster_y + cell.ay * (cell.wy * t + cell.py).sin();
            let pulse = 0.90 + 0.10 * (0.83 * t + cell.px * 1.7).sin();
            let energy = (cell.base_energy * pulse).clamp(0.08, 1.0);
            snapshot.cells.push(RenderCell::from_world(
                cell.id,
                x,
                y,
                cell.radius,
                cell.kind,
                energy,
            ));
        }
        snapshot.bonds.reserve_exact(self.bonds.len());
        for bond in &self.bonds {
            snapshot.bonds.push(RenderBond::from_strength(
                bond.id,
                bond.a_index as u64 + 1,
                bond.b_index as u64 + 1,
                bond.signal,
                bond.strength,
            ));
        }
        snapshot
    }

    /// Synthetic timeline sample in `0..=100`. Derived from the generator's
    /// energy/producer mix plus three slow sine waves; purely demo telemetry.
    fn synthetic_sample(&self, step: f32) -> f32 {
        let base = self.avg_energy * 55.0 + self.producer_fraction * 30.0;
        let wave = 14.0 * (step * 0.17).sin()
            + 9.0 * (step * 0.41 + 1.3).sin()
            + 5.0 * (step * 0.73 + 2.1).sin();
        (base + wave).clamp(5.0, 98.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_world_is_deterministic_and_populated() {
        let a = DemoWorld::new(2500);
        let b = DemoWorld::new(2500);
        assert_eq!(a.cell_count(), 2500);
        assert_eq!(a.bond_count(), b.bond_count());
        assert!(a.bond_count() > 100, "demo should include visible bonds");
        assert_eq!(a.prev_snapshot().cells, b.prev_snapshot().cells);
        assert_eq!(a.cur_snapshot().cells, b.cur_snapshot().cells);
        assert_eq!(a.cur_snapshot().bonds, b.cur_snapshot().bonds);
        assert_eq!(a.history().len(), HISTORY_LEN);
        assert_eq!(a.step(), 0);
        assert_eq!(a.alpha(), 0.0);
        assert!(a.history().iter().all(|s| (0.0..=100.0).contains(s)));

        // All cells stay inside a sane range of the demo world and have
        // non-zero radii and valid energy.
        for cell in &a.cur_snapshot().cells {
            let pos = cell.world_position();
            assert!(pos.x.abs() < 700.0 && pos.y.abs() < 460.0);
            assert!(cell.world_radius() > 0.5);
            assert!((0.0..=1.0).contains(&cell.energy_norm()));
        }

        // Bond endpoint ids reference existing cells.
        let cell_count = a.cell_count() as u64;
        for bond in &a.cur_snapshot().bonds {
            assert!(bond.a >= 1 && bond.a <= cell_count);
            assert!(bond.b >= 1 && bond.b <= cell_count);
            assert_ne!(bond.a, bond.b);
            assert!(bond.strength_norm() > 0.0);
        }

        // Bond counters on cell metadata are consistent.
        let total_bonds: u32 = (1..=cell_count)
            .map(|id| a.cell_meta(id).unwrap().bond_count)
            .sum();
        assert_eq!(total_bonds, (a.bond_count() * 2) as u32);
    }

    #[test]
    fn advance_emits_steps_and_keeps_history_bounded() {
        let mut world = DemoWorld::new(600);
        let first_cur = world.cur_snapshot();
        let before_history: Vec<f32> = world.history().iter().copied().collect();

        // One full 30 Hz step rolls `cur` into `prev` and generates a new `cur`.
        let produced = world.advance(1.0 / DEMO_SIM_HZ);
        assert_eq!(produced, 1);
        assert_eq!(world.step(), 1);
        assert!(world.alpha() < 1e-3);
        assert_eq!(world.prev_snapshot().as_ref(), first_cur.as_ref());
        assert_eq!(world.cur_snapshot().tick, 2);
        assert_eq!(world.history().len(), HISTORY_LEN);
        let after_history: Vec<f32> = world.history().iter().copied().collect();
        assert_eq!(&before_history[1..], &after_history[..HISTORY_LEN - 1]);
        assert_ne!(
            before_history[HISTORY_LEN - 1],
            after_history[HISTORY_LEN - 1]
        );

        // Half a step only advances the interpolation weight.
        let produced = world.advance(0.5 / DEMO_SIM_HZ);
        assert_eq!(produced, 0);
        assert!((world.alpha() - 0.5).abs() < 1e-3);
        assert_eq!(world.step(), 1);

        // Non-positive/non-finite deltas are ignored.
        assert_eq!(world.advance(0.0), 0);
        assert_eq!(world.advance(-1.0), 0);
        assert_eq!(world.advance(f32::NAN), 0);
        assert!((world.alpha() - 0.5).abs() < 1e-3);

        // Large deltas are clamped to 0.1 s (3 steps at 30 Hz).
        let produced = world.advance(10.0);
        assert!(produced <= 3);
        assert_eq!(world.step(), 1 + u64::from(produced));
        assert!((0.0..=1.0).contains(&world.alpha()));
    }

    #[test]
    fn cell_state_interpolates_between_snapshots() {
        let mut world = DemoWorld::new(400);
        let prev_x = world.prev_snapshot().cells[0].world_position().x;
        let cur_x = world.cur_snapshot().cells[0].world_position().x;
        let state0 = world.cell_state(1).unwrap();
        assert!((state0.world_x - prev_x).abs() < 1e-4);

        world.advance(0.5 / DEMO_SIM_HZ);
        assert!((world.alpha() - 0.5).abs() < 1e-3);
        let state = world.cell_state(1).unwrap();
        let expected = prev_x + (cur_x - prev_x) * world.alpha();
        assert!((state.world_x - expected).abs() < 1e-3);
        assert!((0.0..=1.0).contains(&state.energy));
        assert!(state.radius_world > 0.5);

        assert!(world.cell_meta(0).is_none());
        assert!(world.cell_state(0).is_none());
        assert!(world.cell_meta(401).is_none());
    }

    #[test]
    fn density_presets_build_expected_sizes() {
        for count in DENSITY_PRESETS {
            let world = DemoWorld::new(count);
            assert_eq!(world.cell_count(), count);
            assert_eq!(world.cur_snapshot().cells.len(), count);
            assert!(world.bond_count() > 0);
            // Cell ids are sequential from 1.
            for (index, cell) in world.cur_snapshot().cells.iter().enumerate() {
                assert_eq!(cell.id, index as u64 + 1);
            }
            // All four synthetic kinds are represented.
            let mut kinds = [false; 4];
            for cell in &world.cur_snapshot().cells {
                kinds[usize::from(cell.kind) % 4] = true;
            }
            assert!(kinds.iter().all(|present| *present), "count {count}");
        }
    }
}
