//! ADR-0043. Local drift for bodies, using the existing flow-relative solver.

use super::{Simulation, straits_reef};
use vitagene_core::{Fx, Tick, Vec2, mix64};

const UPDATE_TICKS: u64 = 30;
const PERIOD_TICKS: u64 = 2_400;
const STEPS: u64 = PERIOD_TICKS / UPDATE_TICKS;
const MAX_WAVELENGTH: u64 = 48;
const TURN: u64 = Fx::ONE_RAW as u64;
const PEAK_SPEED: i32 = 4;

/// One shear component in Q16.16 world units per second.
/// Subtracting a translated copy gives exactly zero net flow across an
/// unobstructed section, even when a period spans an odd number of sites.
fn shear(index: u32, extent: u32, phase: u64) -> Fx {
    let n = u64::from(extent);
    let cycles = n.div_ceil(MAX_WAVELENGTH);
    let half_wave = n.div_ceil(2 * cycles);
    let triangle = |i: u64| {
        let turn = (phase + (i * cycles % n) * TURN / n) % TURN;
        Fx::ONE_RAW - 4 * turn.abs_diff(TURN / 2) as i32
    };
    let i = u64::from(index);
    Fx::from_raw((triangle(i) - triangle(i + half_wave)) * (PEAK_SPEED / 2))
}

/// Water velocity at a ruleset 8 field-cell center. Indices are in grid
/// cells, velocities in Q16.16 world units per second (+Y points up).
/// Off-grid coordinates and reefs return zero. Physics interpolates the
/// sampled grid across cell boundaries, including the seam of a torus.
pub fn straits_current_at(seed: u64, tick: u64, width: u32, height: u32, x: u32, y: u32) -> Vec2 {
    if x >= width || y >= height || straits_reef(width, height, x, y) {
        return Vec2::ZERO;
    }
    let phase = mix64(seed);
    let advance = (tick / UPDATE_TICKS % STEPS) * TURN / STEPS;
    Vec2::new(
        shear(y, height, phase % TURN + advance),
        shear(x, width, (phase >> 32) % TURN + TURN - advance),
    )
}

impl Simulation {
    /// Called at genesis and before the ordinary phases of a base tick.
    pub(super) fn apply_straits_currents(&mut self, tick: Tick) {
        if !self.config.ruleset.uses_straits() || !tick.get().is_multiple_of(UPDATE_TICKS) {
            return;
        }
        let seed = self.config.seed;
        let width = self.world.width_cells();
        let height = self.world.height_cells();
        let field = self.world.flow_mut().data_mut();
        for (y, row) in field.chunks_exact_mut(width as usize).enumerate() {
            for (x, velocity) in row.iter_mut().enumerate() {
                *velocity = straits_current_at(seed, tick.get(), width, height, x as u32, y as u32);
            }
        }
    }
}
