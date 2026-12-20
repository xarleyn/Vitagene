//! Deterministic 60 Hz rigid soft-disc + elastic bond physics step.

use vitagene_core::{BondId, CellId, Fx, Tick, Vec2};
use vitagene_world::{Boundary, World};

use crate::body::PhysicsBody;
use crate::bond::{BondBreakCause, BondRuptureEvent, BondStore};
use crate::config::{PhysicsConfig, PhysicsConfigError};
use crate::math::{
    ONE_RAW, ONE_RAW_CUBED, ONE_RAW_SQ, clamp_i128_to_i32, clamp_vector_magnitude,
    deterministic_normal, fx_from_i128_raw, isqrt_u128, round_div_i128, unit_normal_from_raw,
};

/// Errors from running a physics step.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PhysicsError {
    #[error(transparent)]
    Config(#[from] PhysicsConfigError),
    #[error("duplicate physics body id {0}")]
    DuplicateBodyId(CellId),
    #[error("alive body {id} has invalid {field} (must be positive)")]
    InvalidBody {
        /// Body identifier.
        id: CellId,
        /// Invalid field name.
        field: &'static str,
    },
}

/// Diagnostics and events returned by one physics tick.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PhysicsStepReport {
    /// Tick that was stepped.
    pub tick: Tick,
    /// Number of bodies supplied.
    pub body_count: u32,
    /// Number of alive bodies integrated.
    pub alive_count: u32,
    /// Number of overlapping non-bonded alive pairs detected.
    pub contact_pairs: u32,
    /// Number of bonds that remained active after the bond phase.
    pub active_bonds: u32,
    /// Bond rupture events in ascending `BondId` order.
    pub ruptured_bonds: Vec<BondRuptureEvent>,
    /// Energy dissipated by medium drag during this tick.
    pub drag_heat: Fx,
    /// Energy dissipated by contact damping during this tick.
    pub contact_heat: Fx,
    /// Energy dissipated by bond damping during this tick.
    pub bond_heat: Fx,
    /// Sum of the three heat components.
    pub total_heat: Fx,
    /// Whether flow-relative velocity coupling was enabled for this step.
    pub flow_applied: bool,
}

/// Runs one deterministic physics tick without flow coupling.
///
/// Contacts are computed only for non-bonded alive pairs; bonded pairs are
/// governed exclusively by their bond spring/damper (no double counting).
/// Forces are evaluated from the start-of-step snapshot, then all alive bodies
/// are integrated with semi-implicit Euler. Bonds stretched beyond the
/// rupture threshold (or overstrained for the configured consecutive ticks,
/// measured on the start-of-step positions) are removed and reported. Bonds
/// touching dead or missing endpoints are removed with
/// [`BondBreakCause::Death`].
pub fn step_physics(
    world: &World,
    bodies: &mut [PhysicsBody],
    bonds: &mut BondStore,
    config: &PhysicsConfig,
    tick: Tick,
) -> Result<PhysicsStepReport, PhysicsError> {
    step_physics_impl(
        world,
        bodies,
        bonds,
        config,
        tick,
        false,
        #[cfg(test)]
        false,
    )
}

/// Same as [`step_physics`], but uses the world flow field at each body's
/// position: drag and damping act on `v - flow` (relative velocity).
pub fn step_physics_with_flow(
    world: &World,
    bodies: &mut [PhysicsBody],
    bonds: &mut BondStore,
    config: &PhysicsConfig,
    tick: Tick,
) -> Result<PhysicsStepReport, PhysicsError> {
    step_physics_impl(
        world,
        bodies,
        bonds,
        config,
        tick,
        true,
        #[cfg(test)]
        false,
    )
}

fn step_physics_impl(
    world: &World,
    bodies: &mut [PhysicsBody],
    bonds: &mut BondStore,
    config: &PhysicsConfig,
    tick: Tick,
    apply_flow: bool,
    #[cfg(test)] reverse_contacts: bool,
) -> Result<PhysicsStepReport, PhysicsError> {
    config.validate()?;

    let body_count = bodies.len();
    let mut order: Vec<usize> = (0..body_count).collect();
    // Bodies are usually maintained in ascending id order by the scheduler;
    // skip the sort in that common case but still validate duplicates.
    let already_sorted = order
        .windows(2)
        .all(|pair| bodies[pair[0]].id <= bodies[pair[1]].id);
    if !already_sorted {
        order.sort_unstable_by_key(|&index| bodies[index].id);
    }

    for pair in order.windows(2) {
        if bodies[pair[0]].id == bodies[pair[1]].id {
            return Err(PhysicsError::DuplicateBodyId(bodies[pair[0]].id));
        }
    }

    let mut alive_count = 0u32;
    for &index in &order {
        let body = &bodies[index];
        if body.alive {
            if body.radius <= Fx::ZERO {
                return Err(PhysicsError::InvalidBody {
                    id: body.id,
                    field: "radius",
                });
            }
            if body.mass <= Fx::ZERO {
                return Err(PhysicsError::InvalidBody {
                    id: body.id,
                    field: "mass",
                });
            }
            alive_count = alive_count.saturating_add(1);
        }
    }

    // Sampling an all-zero flow field always yields zero; skip per-body
    // coordinate interpolation in that common case.
    let has_flow = apply_flow && world.flow().data().iter().any(|value| *value != Vec2::ZERO);
    let flows: Vec<Vec2> = if has_flow {
        bodies
            .iter()
            .map(|body| {
                if body.alive {
                    world.sample_flow(body.pos)
                } else {
                    Vec2::ZERO
                }
            })
            .collect()
    } else {
        vec![Vec2::ZERO; body_count]
    };

    let hz = config.tick_hz as i64;
    let mut forces = vec![Vec2::ZERO; body_count];
    let mut ruptured_bonds: Vec<BondRuptureEvent> = Vec::new();
    let mut active_bonds = 0u32;
    let mut bond_heat_acc: i128 = 0;
    let mut contact_heat_acc: i128 = 0;
    let mut drag_heat_acc: i128 = 0;

    // ---- Bonds (deterministic BondId order) ----
    let bond_ids: Vec<BondId> = bonds.iter().map(|(id, _)| id).collect();
    for bond_id in bond_ids {
        let Some(bond) = bonds.get(bond_id).copied() else {
            continue;
        };
        let find_body = |id: CellId| -> Option<usize> {
            order
                .binary_search_by(|&index| bodies[index].id.cmp(&id))
                .ok()
                .map(|position| order[position])
        };
        let endpoints = match (find_body(bond.cell_a), find_body(bond.cell_b)) {
            (Some(ia), Some(ib)) => Some((ia, ib)),
            _ => None,
        };
        let Some((ia, ib)) = endpoints else {
            bonds.remove(bond_id);
            ruptured_bonds.push(BondRuptureEvent {
                tick,
                bond_id,
                cell_a: bond.cell_a,
                cell_b: bond.cell_b,
                cause: BondBreakCause::Death,
                strain_ticks: bond.strain_ticks,
            });
            continue;
        };
        if !bodies[ia].alive || !bodies[ib].alive {
            bonds.remove(bond_id);
            ruptured_bonds.push(BondRuptureEvent {
                tick,
                bond_id,
                cell_a: bond.cell_a,
                cell_b: bond.cell_b,
                cause: BondBreakCause::Death,
                strain_ticks: bond.strain_ticks,
            });
            continue;
        }

        let delta = world.min_image_delta(bodies[ia].pos, bodies[ib].pos);
        let dx = delta.x.raw() as i128;
        let dy = delta.y.raw() as i128;
        let d_sq = (dx * dx + dy * dy) as u128;

        let over_len = config
            .bond_overstrain_ratio
            .saturating_mul(bond.rest_length);
        let rupture_len = config.bond_rupture_ratio.saturating_mul(bond.rest_length);
        let over_sq = length_sq_raw(over_len);
        let rupture_sq = length_sq_raw(rupture_len);

        if d_sq > rupture_sq {
            bonds.remove(bond_id);
            ruptured_bonds.push(BondRuptureEvent {
                tick,
                bond_id,
                cell_a: bond.cell_a,
                cell_b: bond.cell_b,
                cause: BondBreakCause::Rupture,
                strain_ticks: bond.strain_ticks,
            });
            continue;
        }

        if d_sq > over_sq {
            let next_strain = bond.strain_ticks.saturating_add(1);
            if next_strain >= config.bond_overstrain_ticks {
                bonds.remove(bond_id);
                ruptured_bonds.push(BondRuptureEvent {
                    tick,
                    bond_id,
                    cell_a: bond.cell_a,
                    cell_b: bond.cell_b,
                    cause: BondBreakCause::Overstrain,
                    strain_ticks: next_strain,
                });
                continue;
            }
            if let Some(stored) = bonds.get_mut(bond_id) {
                stored.strain_ticks = next_strain;
            }
        } else if bond.strain_ticks != 0
            && let Some(stored) = bonds.get_mut(bond_id)
        {
            stored.strain_ticks = 0;
        }

        active_bonds = active_bonds.saturating_add(1);

        let d_raw = isqrt_u128(d_sq);
        let fallback = deterministic_normal(bond.cell_a, bond.cell_b);
        let normal = unit_normal_from_raw(delta, d_raw, fallback);
        let d_fx = Fx::from_raw(d_raw.min(i32::MAX as u128) as i32);
        let extension = d_fx.saturating_sub(bond.rest_length);
        let rel_vel = (bodies[ib].vel.saturating_sub(flows[ib]))
            .saturating_sub(bodies[ia].vel.saturating_sub(flows[ia]));
        let v_rel = rel_vel
            .x
            .saturating_mul(normal.x)
            .saturating_add(rel_vel.y.saturating_mul(normal.y));
        let tension = bond
            .stiffness
            .saturating_mul(extension)
            .saturating_add(bond.damping.saturating_mul(v_rel));
        let force_a = normal.scale(tension);
        forces[ia] = forces[ia].saturating_add(force_a);
        forces[ib] = forces[ib].saturating_sub(force_a);
        bond_heat_acc = bond_heat_acc.saturating_add(damping_heat_raw(
            bond.damping,
            i64::from(v_rel.raw()),
            config.tick_hz,
        ));
    }

    // ---- Contacts (uniform grid, canonical pair order, non-bonded only) ----
    let mut contact_pairs = 0u32;
    let max_alive_radius = order
        .iter()
        .filter(|&&index| bodies[index].alive)
        .map(|&index| bodies[index].radius)
        .max()
        .unwrap_or(Fx::ZERO);
    if max_alive_radius > Fx::ZERO {
        let grid_cell = config
            .neighbor_search_radius
            .max(max_alive_radius.saturating_add(max_alive_radius));
        let grid_raw = grid_cell.raw() as i64;
        let extent = world.world_size();
        let extent_x = extent.x.raw() as i64;
        let extent_y = extent.y.raw() as i64;
        if grid_raw > 0 && extent_x > 0 && extent_y > 0 {
            let cells_x = ceil_div_positive(extent_x, grid_raw).max(1);
            let cells_y = ceil_div_positive(extent_y, grid_raw).max(1);
            let boundary = world.boundary();
            let dense_buckets = usize::try_from(cells_x)
                .ok()
                .and_then(|cx| {
                    usize::try_from(cells_y)
                        .ok()
                        .and_then(|cy| cx.checked_mul(cy))
                })
                .filter(|&total| total <= 4_194_304);

            // Dense counting-sort bucket storage avoids per-tick BTreeMap
            // allocations while preserving the exact per-bucket id order.
            let dense = dense_buckets.map(|total| {
                let mut offsets = vec![0u32; total + 1];
                for &index in &order {
                    if !bodies[index].alive {
                        continue;
                    }
                    let normalized = world.normalize_position(bodies[index].pos);
                    let (bx, by) = bucket_of(normalized, grid_raw, cells_x, cells_y, boundary);
                    let slot = by as usize * cells_x as usize + bx as usize;
                    offsets[slot + 1] = offsets[slot + 1].saturating_add(1);
                }
                for slot in 0..total {
                    offsets[slot + 1] = offsets[slot + 1].saturating_add(offsets[slot]);
                }
                let mut cursor: Vec<u32> = offsets[..total].to_vec();
                let mut entries = vec![0usize; offsets[total] as usize];
                for &index in &order {
                    if !bodies[index].alive {
                        continue;
                    }
                    let normalized = world.normalize_position(bodies[index].pos);
                    let (bx, by) = bucket_of(normalized, grid_raw, cells_x, cells_y, boundary);
                    let slot = by as usize * cells_x as usize + bx as usize;
                    let at = cursor[slot] as usize;
                    entries[at] = index;
                    cursor[slot] += 1;
                }
                (offsets, entries)
            });

            #[cfg(test)]
            let order = if reverse_contacts {
                order.iter().rev().copied().collect()
            } else {
                order.clone()
            };
            let mut candidates: Vec<usize> = Vec::new();
            for &i in &order {
                if !bodies[i].alive {
                    continue;
                }
                let id_i = bodies[i].id;
                let pos_i = bodies[i].pos;
                let normalized_i = world.normalize_position(pos_i);
                let (bx, by) = bucket_of(normalized_i, grid_raw, cells_x, cells_y, boundary);
                candidates.clear();
                if let Some((ref offsets, ref entries)) = dense {
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            let Some((nx, ny)) =
                                neighbor_bucket(bx, by, dx, dy, cells_x, cells_y, boundary)
                            else {
                                continue;
                            };
                            let slot = ny as usize * cells_x as usize + nx as usize;
                            let start = offsets[slot] as usize;
                            let end = offsets[slot + 1] as usize;
                            for &j in &entries[start..end] {
                                if bodies[j].id > id_i {
                                    candidates.push(j);
                                }
                            }
                        }
                    }
                }
                candidates.sort_unstable_by_key(|&j| bodies[j].id);
                candidates.dedup_by_key(|&mut j| bodies[j].id);
                #[cfg(test)]
                if reverse_contacts {
                    candidates.reverse();
                }

                for j in candidates.iter().copied() {
                    let id_j = bodies[j].id;
                    if !bonds.is_empty() && bonds.has_bond(id_i, id_j) {
                        // Bonded pairs use bond mechanics only.
                        continue;
                    }
                    let delta = world.min_image_delta(pos_i, bodies[j].pos);
                    let dx = delta.x.raw() as i128;
                    let dy = delta.y.raw() as i128;
                    let d_sq = (dx * dx + dy * dy) as u128;
                    let sum_r = bodies[i].radius.saturating_add(bodies[j].radius);
                    let sum_raw = sum_r.raw() as i128;
                    if sum_raw <= 0 {
                        continue;
                    }
                    let sum_sq = (sum_raw as u128) * (sum_raw as u128);
                    if d_sq >= sum_sq {
                        continue;
                    }
                    contact_pairs = contact_pairs.saturating_add(1);
                    let d_raw = isqrt_u128(d_sq);
                    let delta_raw = sum_raw - d_raw as i128;
                    if delta_raw <= 0 {
                        continue;
                    }
                    let delta_fx = Fx::from_raw(clamp_i128_to_i32(delta_raw));
                    let fallback = deterministic_normal(id_i, id_j);
                    let normal = if d_sq == 0 {
                        fallback
                    } else {
                        unit_normal_from_raw(delta, d_raw, fallback)
                    };
                    let rel_vel = (bodies[j].vel.saturating_sub(flows[j]))
                        .saturating_sub(bodies[i].vel.saturating_sub(flows[i]));
                    let v_n = rel_vel
                        .x
                        .saturating_mul(normal.x)
                        .saturating_add(rel_vel.y.saturating_mul(normal.y));
                    let spring = config.contact_stiffness.saturating_mul(delta_fx);
                    let damping = config.contact_damping.saturating_mul(v_n);
                    let magnitude = spring.saturating_sub(damping).max(Fx::ZERO);
                    if magnitude > Fx::ZERO {
                        let force_b = normal.scale(magnitude);
                        forces[i] = forces[i].saturating_sub(force_b);
                        forces[j] = forces[j].saturating_add(force_b);
                        contact_heat_acc = contact_heat_acc.saturating_add(damping_heat_raw(
                            config.contact_damping,
                            i64::from(v_n.raw()),
                            config.tick_hz,
                        ));
                    }
                }
            }
        }
    }

    // ---- Semi-implicit Euler with serializable remainders ----
    let one = ONE_RAW as i64;
    let factor_num = (hz * one) as i128;
    let drag_denom = factor_num + i128::from(config.drag.raw());

    for &index in &order {
        if !bodies[index].alive {
            continue;
        }
        let old_vel = bodies[index].vel;
        let flow = flows[index];
        let rel_old = old_vel.saturating_sub(flow);
        let speed_sq = (rel_old.x.raw() as i128) * (rel_old.x.raw() as i128)
            + (rel_old.y.raw() as i128) * (rel_old.y.raw() as i128);
        drag_heat_acc = drag_heat_acc.saturating_add(drag_heat_raw(
            bodies[index].mass,
            config.drag,
            speed_sq,
            config.tick_hz,
        ));

        let force = forces[index];
        let mass = bodies[index].mass;
        let accel = Vec2::new(force.x.saturating_div(mass), force.y.saturating_div(mass));
        let accel = clamp_vector_magnitude(accel, config.max_acceleration);

        // Velocity kick: v += a / tick_hz with exact remainder carry.
        let total_kx = i64::from(accel.x.raw()) + i64::from(bodies[index].remainders.vel_x);
        let (dvx, rem_vx) = div_mod_euclid(total_kx, hz);
        bodies[index].remainders.vel_x = rem_vx as u32;
        let total_ky = i64::from(accel.y.raw()) + i64::from(bodies[index].remainders.vel_y);
        let (dvy, rem_vy) = div_mod_euclid(total_ky, hz);
        bodies[index].remainders.vel_y = rem_vy as u32;

        let kick_x = i64::from(old_vel.x.raw()) + dvx;
        let kick_y = i64::from(old_vel.y.raw()) + dvy;

        // Implicit drag relative to flow:
        // v' = flow + (v_kick - flow) / (1 + drag / tick_hz).
        let scaled_x = round_div_i128(
            (i128::from(kick_x) - i128::from(flow.x.raw())) * factor_num,
            drag_denom,
        );
        let scaled_y = round_div_i128(
            (i128::from(kick_y) - i128::from(flow.y.raw())) * factor_num,
            drag_denom,
        );
        let new_vx = clamp_i128_to_i32(i128::from(flow.x.raw()) + i128::from(scaled_x));
        let new_vy = clamp_i128_to_i32(i128::from(flow.y.raw()) + i128::from(scaled_y));
        let new_vel = clamp_vector_magnitude(
            Vec2::new(Fx::from_raw(new_vx), Fx::from_raw(new_vy)),
            config.max_speed,
        );
        bodies[index].vel = new_vel;

        // Position update: x += v / tick_hz with exact remainder carry.
        let total_px = i64::from(new_vel.x.raw()) + i64::from(bodies[index].remainders.pos_x);
        let (dpx, rem_px) = div_mod_euclid(total_px, hz);
        bodies[index].remainders.pos_x = rem_px as u32;
        let total_py = i64::from(new_vel.y.raw()) + i64::from(bodies[index].remainders.pos_y);
        let (dpy, rem_py) = div_mod_euclid(total_py, hz);
        bodies[index].remainders.pos_y = rem_py as u32;

        let moved_raw_x =
            clamp_i128_to_i32(i128::from(bodies[index].pos.x.raw()) + i128::from(dpx));
        let moved_raw_y =
            clamp_i128_to_i32(i128::from(bodies[index].pos.y.raw()) + i128::from(dpy));
        let moved = Vec2::new(Fx::from_raw(moved_raw_x), Fx::from_raw(moved_raw_y));
        bodies[index].pos = world.normalize_position(moved);
    }

    ruptured_bonds.sort_by_key(|event| (event.bond_id, event.cell_a, event.cell_b));

    let drag_heat = fx_from_i128_raw(drag_heat_acc);
    let contact_heat = fx_from_i128_raw(contact_heat_acc);
    let bond_heat = fx_from_i128_raw(bond_heat_acc);
    let total_heat = drag_heat
        .saturating_add(contact_heat)
        .saturating_add(bond_heat);

    Ok(PhysicsStepReport {
        tick,
        body_count: body_count.min(u32::MAX as usize) as u32,
        alive_count,
        contact_pairs,
        active_bonds,
        ruptured_bonds,
        drag_heat,
        contact_heat,
        bond_heat,
        total_heat,
        flow_applied: apply_flow,
    })
}

fn length_sq_raw(length: Fx) -> u128 {
    let raw = length.raw() as i128;
    if raw <= 0 {
        0
    } else {
        (raw as u128) * (raw as u128)
    }
}

fn ceil_div_positive(numerator: i64, denominator: i64) -> i64 {
    if numerator <= 0 || denominator <= 0 {
        return 1;
    }
    (numerator + denominator - 1) / denominator
}

fn div_mod_euclid(total: i64, divisor: i64) -> (i64, i64) {
    debug_assert!(divisor > 0);
    (total.div_euclid(divisor), total.rem_euclid(divisor))
}

fn bucket_of(
    normalized_pos: Vec2,
    grid_raw: i64,
    cells_x: i64,
    cells_y: i64,
    boundary: Boundary,
) -> (i64, i64) {
    let raw_x = normalized_pos.x.raw() as i64;
    let raw_y = normalized_pos.y.raw() as i64;
    match boundary {
        Boundary::Toroidal => (
            raw_x.div_euclid(grid_raw).rem_euclid(cells_x),
            raw_y.div_euclid(grid_raw).rem_euclid(cells_y),
        ),
        Boundary::Walled => (
            raw_x.div_euclid(grid_raw).clamp(0, cells_x - 1),
            raw_y.div_euclid(grid_raw).clamp(0, cells_y - 1),
        ),
    }
}

fn neighbor_bucket(
    bx: i64,
    by: i64,
    dx: i64,
    dy: i64,
    cells_x: i64,
    cells_y: i64,
    boundary: Boundary,
) -> Option<(i64, i64)> {
    match boundary {
        Boundary::Toroidal => Some(((bx + dx).rem_euclid(cells_x), (by + dy).rem_euclid(cells_y))),
        Boundary::Walled => {
            let nx = bx + dx;
            let ny = by + dy;
            if nx < 0 || ny < 0 || nx >= cells_x || ny >= cells_y {
                None
            } else {
                Some((nx, ny))
            }
        }
    }
}

fn damping_heat_raw(coeff: Fx, relative_speed_raw: i64, tick_hz: u32) -> i128 {
    let coeff_raw = coeff.raw() as i128;
    if coeff_raw <= 0 {
        return 0;
    }
    let velocity = relative_speed_raw as i128;
    let denominator = ONE_RAW_SQ * i128::from(tick_hz);
    coeff_raw.saturating_mul(velocity).saturating_mul(velocity) / denominator
}

fn drag_heat_raw(mass: Fx, drag: Fx, speed_sq_raw: i128, tick_hz: u32) -> i128 {
    let mass_raw = mass.raw() as i128;
    let drag_raw = drag.raw() as i128;
    if mass_raw <= 0 || drag_raw <= 0 || speed_sq_raw <= 0 {
        return 0;
    }
    let denominator = ONE_RAW_CUBED * i128::from(tick_hz);
    mass_raw
        .saturating_mul(drag_raw)
        .saturating_mul(speed_sq_raw)
        / denominator
}

#[test]
fn execution_plan_reversed_contacts_cross_four_chunk_corners() {
    // Four overlapping discs straddle both seams. Reverse the actual pair
    // loop after broadphase and deduplication, not just the input body array.
    let world =
        World::new(vitagene_world::WorldConfig::new(16, 16, Fx::ONE).with_chunk_size(8)).unwrap();
    let config = PhysicsConfig::default();
    let mut forward = [(15, 15), (17, 15), (15, 17), (17, 17)]
        .into_iter()
        .enumerate()
        .map(|(i, (x, y))| {
            PhysicsBody::new(
                CellId(i as u64 + 1),
                Vec2::new(Fx::from_ratio(x, 2), Fx::from_ratio(y, 2)),
                Fx::ONE,
                Fx::from_int(12),
            )
        })
        .collect::<Vec<_>>();
    let mut backward = forward.clone();
    let mut bonds = BondStore::new();
    let mut reversed_bonds = BondStore::new();
    for tick in 1..=12 {
        let expected = step_physics(&world, &mut forward, &mut bonds, &config, Tick(tick)).unwrap();
        let actual = step_physics_impl(
            &world,
            &mut backward,
            &mut reversed_bonds,
            &config,
            Tick(tick),
            false,
            true,
        )
        .unwrap();
        if tick == 1 {
            assert_eq!(expected.contact_pairs, 6);
        }
        assert_eq!(
            actual, expected,
            "tick={tick} phase=physics chunk=0..3 entity=world field=report"
        );
        for (lhs, rhs) in forward.iter().zip(&backward) {
            assert_eq!(
                lhs, rhs,
                "tick={tick} phase=physics chunk=0..3 entity={:?} field=body",
                lhs.id
            );
        }
    }
}
