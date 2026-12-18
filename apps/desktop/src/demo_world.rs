//! Deterministic synthetic population generator for the desktop demo backend.
//!
//! **No simulation core is connected.** [`DemoWorld`] synthesizes drifting
//! bioluminescent cells and a few ring bonds from closed-form sine motion so
//! the protocol [`SimFrameV1`] pipeline, `SimBridge`, viewport interpolation,
//! picking and inspector can be exercised with real protocol DTOs. It is not an
//! ecology or a simulation model and is always labelled as synthetic in the UI.
//!
//! Frames are pure functions of `(tick, frame_id, revision, state, speed)`:
//! the same arguments always produce identical bytes/cells/bonds. Cells and
//! bonds are emitted strictly sorted by ID with canonical bond endpoints.

use std::f32::consts::TAU;

use vitagene_protocol::sim::{
    FrameBondV1, FrameCellV1, FrameKindV1, FrameSummaryV1, SIM_FRAME_SCHEMA_VERSION_V1, SimFrameV1,
    SimState,
};
use vitagene_protocol::{BranchId, WorldId};
use vitagene_render::{WorldRect, fixed_from_f32};

/// Stable protocol world ID of the synthetic demo.
pub const DEMO_WORLD_ID: WorldId = WorldId::from_bytes(*b"vitagene-demo-w1");
/// Stable protocol branch ID of the synthetic demo.
pub const DEMO_BRANCH_ID: BranchId = BranchId::from_bytes(*b"demo-branch-main");
/// Protocol world epoch of the synthetic demo.
pub const DEMO_WORLD_EPOCH: u64 = 0;
/// Synthetic base tick rate (ticks per second at speed `1/1`).
pub const DEMO_TICK_HZ: u32 = 30;

/// World extent of the demo (world units, y up).
pub const WORLD_BOUNDS: WorldRect = WorldRect::new(-640.0, -400.0, 640.0, 400.0);
/// World region framed by the initial camera (closer than the full world, so
/// the first view shows a mix of near/mid/far LOD cells).
pub const INITIAL_VIEW_BOUNDS: WorldRect = WorldRect::new(-560.0, -350.0, 560.0, 350.0);

/// Cell-count presets used by the synthetic-source tests (the desktop UI no
/// longer exposes synthetic density switches; the real scheduler world is
/// configured by `SimConfig`).
#[cfg(test)]
pub const DENSITY_PRESETS: [usize; 3] = [2_500, 5_000, 10_000];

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
    a_id: u64,
    b_id: u64,
    rest_length: f32,
    signal: u16,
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

/// Deterministic synthetic population; converts ticks into protocol
/// [`SimFrameV1`] full frames via [`DemoWorld::build_frame`].
pub struct DemoWorld {
    cell_count: usize,
    cells: Vec<DemoCell>,
    bonds: Vec<BondSpec>,
    clusters: Vec<Cluster>,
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
                let a_index = members[pair] as usize;
                let b_index = members[(pair + 1) % members.len()] as usize;
                let a = &cells[a_index];
                let b = &cells[b_index];
                if a.id == b.id {
                    continue;
                }
                let rest_length = ((a.home_x - b.home_x).powi(2) + (a.home_y - b.home_y).powi(2))
                    .sqrt()
                    .max(1.0);
                let (a_id, b_id) = if a.id < b.id {
                    (a.id, b.id)
                } else {
                    (b.id, a.id)
                };
                bonds.push(BondSpec {
                    id: bond_id,
                    a_id,
                    b_id,
                    rest_length,
                    signal,
                });
                bond_id += 1;
            }
        }
        bonds.sort_by_key(|bond| bond.id);

        Self {
            cell_count,
            cells,
            bonds,
            clusters,
        }
    }

    #[cfg(test)]
    pub fn cell_count(&self) -> usize {
        self.cell_count
    }

    #[cfg(test)]
    pub fn bond_count(&self) -> usize {
        self.bonds.len()
    }

    /// Builds a protocol full frame for synthetic tick `tick`.
    ///
    /// `frame_id` must be non-zero and increases per emitted frame; `revision`
    /// is the committed-state revision (the demo advances it with the tick).
    /// Position is in world units (Q16.16), velocity in world units per second
    /// (Q16.16), energy is a normalized Q16.16 frame value (`65536` = `1.0`).
    pub fn build_frame(
        &self,
        frame_id: u64,
        tick: u64,
        revision: u64,
        state: SimState,
        speed_numerator: u32,
        speed_denominator: u32,
    ) -> SimFrameV1 {
        let t = tick as f32 / DEMO_TICK_HZ as f32;

        let cluster_positions: Vec<(f32, f32)> = self
            .clusters
            .iter()
            .map(|cluster| {
                (
                    cluster.ax * (cluster.wx * t + cluster.px).sin(),
                    cluster.ay * (cluster.wy * t + cluster.py).sin(),
                )
            })
            .collect();
        let cluster_velocities: Vec<(f32, f32)> = self
            .clusters
            .iter()
            .map(|cluster| {
                (
                    cluster.ax * cluster.wx * (cluster.wx * t + cluster.px).cos(),
                    cluster.ay * cluster.wy * (cluster.wy * t + cluster.py).cos(),
                )
            })
            .collect();

        let mut positions: Vec<(f32, f32)> = Vec::with_capacity(self.cell_count);
        let mut cells: Vec<FrameCellV1> = Vec::with_capacity(self.cell_count);
        for cell in &self.cells {
            let (cluster_x, cluster_y, cluster_vx, cluster_vy) = match cell.cluster {
                Some(cluster) => {
                    let cluster = cluster as usize;
                    let (cx, cy) = cluster_positions[cluster];
                    let (cvx, cvy) = cluster_velocities[cluster];
                    (cx, cy, cvx, cvy)
                }
                None => (0.0, 0.0, 0.0, 0.0),
            };
            let phase_x = cell.wx * t + cell.px;
            let phase_y = cell.wy * t + cell.py;
            let x = cell.home_x + cluster_x + cell.ax * phase_x.sin();
            let y = cell.home_y + cluster_y + cell.ay * phase_y.sin();
            let vx = cluster_vx + cell.ax * cell.wx * phase_x.cos();
            let vy = cluster_vy + cell.ay * cell.wy * phase_y.cos();
            positions.push((x, y));

            let pulse = 0.90 + 0.10 * (0.83 * t + cell.px * 1.7).sin();
            let energy = (cell.base_energy * pulse).clamp(0.08, 1.0);
            cells.push(FrameCellV1 {
                cell_id: cell.id,
                render_id: cell.id,
                x_q16_16: fixed_from_f32(x),
                y_q16_16: fixed_from_f32(y),
                vx_q16_16: fixed_from_f32(vx),
                vy_q16_16: fixed_from_f32(vy),
                radius_q16_16: fixed_from_f32(cell.radius),
                energy_q16_16: fixed_from_f32(energy),
                kind: cell.kind,
                visual_flags: 0,
                phenotype_color_index: cell.kind,
            });
        }

        let mut bonds: Vec<FrameBondV1> = Vec::with_capacity(self.bonds.len());
        for bond in &self.bonds {
            let a_index = (bond.a_id - 1) as usize;
            let b_index = (bond.b_id - 1) as usize;
            let (ax, ay) = positions[a_index];
            let (bx, by) = positions[b_index];
            let distance = ((ax - bx).powi(2) + (ay - by).powi(2)).sqrt();
            let rest = bond.rest_length.max(1e-3);
            let strain = ((distance - rest) / rest * 65536.0)
                .round()
                .clamp(i32::MIN as f32, i32::MAX as f32) as i32;
            bonds.push(FrameBondV1 {
                bond_id: bond.id,
                cell_a_id: bond.a_id,
                cell_b_id: bond.b_id,
                rest_length_q16_16: fixed_from_f32(rest),
                strain_q16_16: strain,
                kind: bond.signal,
                visual_flags: 0,
            });
        }

        let sim_time_q32_32 = ((i128::from(tick) << 32) / i128::from(DEMO_TICK_HZ)) as i64;
        let summary = FrameSummaryV1 {
            cell_count: cells.len() as u32,
            bond_count: bonds.len() as u32,
            field_tile_count: 0,
            state,
            speed_numerator,
            speed_denominator,
            sim_time_q32_32,
            median_birth_depth_q16_16: None,
            max_birth_depth: 0,
        };

        SimFrameV1 {
            schema_version: SIM_FRAME_SCHEMA_VERSION_V1,
            frame_id,
            frame_kind: FrameKindV1::Full,
            base_frame_id: None,
            world_id: DEMO_WORLD_ID,
            branch_id: DEMO_BRANCH_ID,
            world_epoch: DEMO_WORLD_EPOCH,
            revision,
            tick,
            summary,
            cells,
            bonds,
            field_tiles: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_world_emits_valid_deterministic_sim_frames() {
        let a = DemoWorld::new(2500);
        let b = DemoWorld::new(2500);
        assert_eq!(a.cell_count(), 2500);
        assert_eq!(a.bond_count(), b.bond_count());
        assert!(a.bond_count() > 100, "demo should include visible bonds");

        let frame_a = a.build_frame(1, 0, 0, SimState::Paused, 1, 1);
        let frame_b = b.build_frame(1, 0, 0, SimState::Paused, 1, 1);
        assert_eq!(frame_a, frame_b);
        frame_a
            .validate()
            .expect("demo frame must satisfy protocol v1");

        assert_eq!(frame_a.world_id, DEMO_WORLD_ID);
        assert_eq!(frame_a.branch_id, DEMO_BRANCH_ID);
        assert_eq!(frame_a.world_epoch, DEMO_WORLD_EPOCH);
        assert_eq!(frame_a.frame_kind, FrameKindV1::Full);
        assert!(frame_a.base_frame_id.is_none());
        assert_eq!(frame_a.summary.cell_count as usize, 2500);
        assert_eq!(frame_a.summary.bond_count as usize, a.bond_count());
        assert_eq!(frame_a.cells.len(), 2500);
        assert_eq!(frame_a.bonds.len(), a.bond_count());
        assert!(frame_a.field_tiles.is_empty());

        // Strictly sorted IDs and canonical bond endpoints.
        assert!(
            frame_a
                .cells
                .windows(2)
                .all(|w| w[0].cell_id < w[1].cell_id)
        );
        assert!(
            frame_a
                .bonds
                .windows(2)
                .all(|w| w[0].bond_id < w[1].bond_id)
        );
        let ids: std::collections::HashSet<u64> =
            frame_a.cells.iter().map(|cell| cell.cell_id).collect();
        for bond in &frame_a.bonds {
            assert!(bond.cell_a_id < bond.cell_b_id);
            assert!(ids.contains(&bond.cell_a_id));
            assert!(ids.contains(&bond.cell_b_id));
            assert!(bond.rest_length_q16_16 >= 0);
        }

        for cell in &frame_a.cells {
            let x = vitagene_render::fixed_to_f32(cell.x_q16_16);
            let y = vitagene_render::fixed_to_f32(cell.y_q16_16);
            let radius = vitagene_render::fixed_to_f32(cell.radius_q16_16);
            let energy = vitagene_render::fixed_to_f32(cell.energy_q16_16);
            assert!(x.abs() < 800.0 && y.abs() < 500.0);
            assert!(radius > 0.5);
            assert!((0.0..=1.0).contains(&energy));
            assert!(cell.radius_q16_16 >= 0);
            assert!(cell.render_id == cell.cell_id);
        }
    }

    #[test]
    fn demo_frames_change_with_tick_and_expose_velocity() {
        let world = DemoWorld::new(400);
        let f0 = world.build_frame(1, 0, 0, SimState::Running, 1, 1);
        let f30 = world.build_frame(2, 30, 30, SimState::Running, 1, 1);
        f30.validate().unwrap();
        assert_ne!(f0.cells, f30.cells);
        assert_eq!(f30.tick, 30);
        assert_eq!(f30.revision, 30);
        // 30 synthetic ticks at 30 Hz = 1 second.
        assert!((f30.summary.sim_time_q32_32 - (1_i64 << 32)).abs() <= 1);
        assert!(
            f0.cells
                .iter()
                .any(|cell| cell.vx_q16_16 != 0 || cell.vy_q16_16 != 0),
            "synthetic drift must expose non-zero velocity"
        );

        // Summary envelope echoes state and speed; speed does not alter geometry.
        let running = world.build_frame(3, 30, 30, SimState::Running, 4, 1);
        running.validate().unwrap();
        assert_eq!(running.summary.state, SimState::Running);
        assert_eq!(running.summary.speed_numerator, 4);
        assert_eq!(running.summary.speed_denominator, 1);
        assert_eq!(running.cells, f30.cells);
    }

    #[test]
    fn density_presets_build_expected_sizes() {
        for count in DENSITY_PRESETS {
            let world = DemoWorld::new(count);
            let frame = world.build_frame(1, 0, 0, SimState::Paused, 1, 1);
            frame.validate().unwrap();
            assert_eq!(frame.cells.len(), count);
            assert_eq!(frame.summary.cell_count as usize, count);
            assert!(world.bond_count() > 0);
            // Cell ids are sequential from 1.
            for (index, cell) in frame.cells.iter().enumerate() {
                assert_eq!(cell.cell_id, index as u64 + 1);
            }
        }
    }
}
