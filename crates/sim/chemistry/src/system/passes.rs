//! Fixed-point diffusion, advection, and decay kernels over chunked fields.

use vitagene_core::{Fx, Vec2};
use vitagene_world::{Boundary, WorldConfig};

const ONE_RAW: i64 = 1 << 16;

fn add_raw_sat(target: &mut Fx, delta: i64) {
    let sum = target.raw() as i64 + delta;
    *target = Fx::from_raw(sum.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
}

/// Applies `flux` from cell `a` to cell `b` (`a -= flux`, `b += flux`).
fn apply_flux(next: &mut [Fx], a: usize, b: usize, flux: i64) {
    add_raw_sat(&mut next[a], -flux);
    add_raw_sat(&mut next[b], flux);
}

fn right_neighbor(x: u32, width: u32, boundary: Boundary) -> Option<u32> {
    if x + 1 < width {
        Some(x + 1)
    } else if boundary == Boundary::Toroidal && width > 1 {
        Some(0)
    } else {
        None
    }
}

fn down_neighbor(y: u32, height: u32, boundary: Boundary) -> Option<u32> {
    if y + 1 < height {
        Some(y + 1)
    } else if boundary == Boundary::Toroidal && height > 1 {
        Some(0)
    } else {
        None
    }
}

pub(super) fn diffuse_channel(
    current: &[Fx],
    next: &mut [Fx],
    world_config: &WorldConfig,
    alpha: Fx,
) {
    let width_cells = world_config.width_cells;
    let height_cells = world_config.height_cells;
    let width = width_cells as usize;
    let boundary = world_config.boundary;
    let alpha_raw = alpha.raw() as i128;
    let divisor = 4 * ONE_RAW as i128;

    for rect in world_config.iter_chunks() {
        for y in rect.y0..rect.y1() {
            let row = y as usize * width;
            for x in rect.x0..rect.x1() {
                let i = row + x as usize;
                let a_raw = current[i].raw() as i64;

                if let Some(nx) = right_neighbor(x, width_cells, boundary) {
                    let j = row + nx as usize;
                    let diff = a_raw - current[j].raw() as i64;
                    if diff != 0 {
                        let flux = ((diff as i128 * alpha_raw) / divisor) as i64;
                        if flux != 0 {
                            apply_flux(next, i, j, flux);
                        }
                    }
                }

                if let Some(ny) = down_neighbor(y, height_cells, boundary) {
                    let j = ny as usize * width + x as usize;
                    let diff = a_raw - current[j].raw() as i64;
                    if diff != 0 {
                        let flux = ((diff as i128 * alpha_raw) / divisor) as i64;
                        if flux != 0 {
                            apply_flux(next, i, j, flux);
                        }
                    }
                }
            }
        }
    }
}

fn advect_coeff_raw(velocity: Fx, strength_raw: i64) -> i64 {
    ((velocity.raw() as i128 * strength_raw as i128) / ONE_RAW as i128) as i64
}

fn transfer_amount(coeff_raw: i64, donor_raw: i64) -> i64 {
    if coeff_raw <= 0 || donor_raw <= 0 {
        return 0;
    }
    let amount = ((coeff_raw as i128 * donor_raw as i128) / ONE_RAW as i128) as i64;
    amount.clamp(0, donor_raw)
}

pub(super) fn advect_channel(
    current: &[Fx],
    next: &mut [Fx],
    flow: &[Vec2],
    world_config: &WorldConfig,
    strength: Fx,
) {
    let width_cells = world_config.width_cells;
    let height_cells = world_config.height_cells;
    let width = width_cells as usize;
    let boundary = world_config.boundary;
    let strength_raw = strength.raw() as i64;

    for rect in world_config.iter_chunks() {
        for y in rect.y0..rect.y1() {
            let row = y as usize * width;
            for x in rect.x0..rect.x1() {
                let i = row + x as usize;

                if let Some(nx) = right_neighbor(x, width_cells, boundary) {
                    let j = row + nx as usize;
                    let coeff = advect_coeff_raw(flow[i].x, strength_raw);
                    if coeff > 0 {
                        let amount = transfer_amount(coeff, current[i].raw() as i64);
                        if amount > 0 {
                            apply_flux(next, i, j, amount);
                        }
                    } else if coeff < 0 {
                        let amount = transfer_amount(-coeff, current[j].raw() as i64);
                        if amount > 0 {
                            apply_flux(next, j, i, amount);
                        }
                    }
                }

                if let Some(ny) = down_neighbor(y, height_cells, boundary) {
                    let j = ny as usize * width + x as usize;
                    let coeff = advect_coeff_raw(flow[i].y, strength_raw);
                    if coeff > 0 {
                        let amount = transfer_amount(coeff, current[i].raw() as i64);
                        if amount > 0 {
                            apply_flux(next, i, j, amount);
                        }
                    } else if coeff < 0 {
                        let amount = transfer_amount(-coeff, current[j].raw() as i64);
                        if amount > 0 {
                            apply_flux(next, j, i, amount);
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn decay_channel(next: &mut [Fx], world_config: &WorldConfig, decay: Fx) -> i64 {
    let width = world_config.width_cells as usize;
    let decay_raw = decay.raw() as i128;
    let mut sink = 0i64;
    for rect in world_config.iter_chunks() {
        for y in rect.y0..rect.y1() {
            let row = y as usize * width;
            for x in rect.x0..rect.x1() {
                let i = row + x as usize;
                let value = next[i];
                if value.is_positive() {
                    let value_raw = value.raw() as i64;
                    let removed = ((value_raw as i128 * decay_raw) / ONE_RAW as i128) as i64;
                    let removed = removed.clamp(0, value_raw);
                    if removed > 0 {
                        next[i] = Fx::from_raw((value_raw - removed) as i32);
                        sink += removed;
                    }
                }
            }
        }
    }
    sink
}
