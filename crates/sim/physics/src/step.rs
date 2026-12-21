//! Deterministic 60 Hz rigid soft-disc + elastic bond physics step.

use vitagene_core::{BondId, CellId, Fx, Tick, Vec2};
use vitagene_world::World;

use crate::body::PhysicsBody;
use crate::bond::{Bond, BondBreakCause, BondRuptureEvent, BondStore};
use crate::config::{PHYSICS_SOLVER_VERSION_V2, PhysicsConfig, PhysicsConfigError};
use crate::contact_grid::{Contact, ContactGrid, inside};
use crate::math::{
    ONE_RAW, ONE_RAW_CUBED, ONE_RAW_SQ, clamp_i128_to_i32, clamp_vector_magnitude,
    deterministic_normal, fx_from_i128_raw, round_div_i128, unit_normal_from_raw,
};

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Execution {
    Canonical,
    Reverse,
    Reference,
}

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
        Execution::Canonical,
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
        Execution::Canonical,
    )
}

fn step_physics_impl(
    world: &World,
    bodies: &mut [PhysicsBody],
    bonds: &mut BondStore,
    config: &PhysicsConfig,
    tick: Tick,
    apply_flow: bool,
    #[cfg(test)] execution: Execution,
) -> Result<PhysicsStepReport, PhysicsError> {
    config.validate()?;

    #[cfg(test)]
    let reference = execution == Execution::Reference;
    #[cfg(not(test))]
    let reference = false;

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
    let flows = has_flow.then(|| {
        bodies
            .iter()
            .map(|body| {
                if body.alive {
                    world.sample_flow(body.pos)
                } else {
                    Vec2::ZERO
                }
            })
            .collect::<Vec<_>>()
    });
    let flow_at = |i: usize| flows.as_ref().map_or(Vec2::ZERO, |samples| samples[i]);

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
        let rel_vel = (bodies[ib].vel.saturating_sub(flow_at(ib)))
            .saturating_sub(bodies[ia].vel.saturating_sub(flow_at(ia)));
        let outcome = bond_interaction(&bond, delta, rel_vel, config);
        if let Some(cause) = outcome.cause {
            bonds.remove(bond_id);
            ruptured_bonds.push(BondRuptureEvent {
                tick,
                bond_id,
                cell_a: bond.cell_a,
                cell_b: bond.cell_b,
                cause,
                strain_ticks: outcome.strain_ticks,
            });
            continue;
        }

        if outcome.strain_ticks != bond.strain_ticks
            && let Some(stored) = bonds.get_mut(bond_id)
        {
            stored.strain_ticks = outcome.strain_ticks;
        }

        active_bonds = active_bonds.saturating_add(1);

        forces[ia] = forces[ia].saturating_add(outcome.force_a);
        forces[ib] = forces[ib].saturating_sub(outcome.force_a);
        bond_heat_acc = bond_heat_acc.saturating_add(outcome.heat);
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
        let v2 = config.solver_version == PHYSICS_SOLVER_VERSION_V2;
        if let Some(grid) = ContactGrid::build(
            world,
            bodies,
            &order,
            config.neighbor_search_radius,
            max_alive_radius,
            v2,
        ) {
            #[cfg(test)]
            let order = if execution == Execution::Reverse {
                order.iter().rev().copied().collect()
            } else {
                order.clone()
            };
            let mut contacts = Vec::new();
            for &i in &order {
                if !bodies[i].alive {
                    continue;
                }
                let id_i = bodies[i].id;
                contacts.clear();
                if !reference {
                    grid.contacts(i, bodies, &mut contacts);
                }
                #[cfg(test)]
                if reference {
                    contacts = solver_equivalence::reference_contacts(&grid, world, i, bodies, v2);
                } else if execution == Execution::Reverse {
                    contacts.reverse();
                }

                for &contact in &contacts {
                    let j = contact.index;
                    let id_j = bodies[j].id;
                    if !bonds.is_empty() && bonds.has_bond(id_i, id_j) {
                        // Bonded pairs use bond mechanics only.
                        continue;
                    }
                    contact_pairs = contact_pairs.saturating_add(1);
                    let rel_vel = (bodies[j].vel.saturating_sub(flow_at(j)))
                        .saturating_sub(bodies[i].vel.saturating_sub(flow_at(i)));
                    let (force_b, heat) = contact_interaction(id_i, id_j, contact, rel_vel, config);
                    forces[i] = forces[i].saturating_sub(force_b);
                    forces[j] = forces[j].saturating_add(force_b);
                    contact_heat_acc = contact_heat_acc.saturating_add(heat);
                }
            }
        }
    }

    // ---- Semi-implicit Euler with serializable remainders ----
    let extent = world.spatial().extent();

    for &index in &order {
        if !bodies[index].alive {
            continue;
        }
        let old_vel = bodies[index].vel;
        let flow = flow_at(index);
        let force = forces[index];
        // A body at rest can keep a fractional carry indefinitely. Invalid
        // carries and non-normalized inputs still need the full update.
        if !reference && old_vel == Vec2::ZERO && flow == Vec2::ZERO && force == Vec2::ZERO {
            let r = bodies[index].remainders;
            if r.vel_x.max(r.vel_y).max(r.pos_x).max(r.pos_y) < config.tick_hz
                && inside(bodies[index].pos, extent)
            {
                continue;
            }
        }
        let (dx, dy, heat) = integrate(&mut bodies[index], flow, force, config);
        drag_heat_acc = drag_heat_acc.saturating_add(heat);
        bodies[index].pos = displaced(world, bodies[index].pos, dx, dy, config);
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

pub(crate) struct BondInteraction {
    pub cause: Option<BondBreakCause>,
    pub strain_ticks: u32,
    pub force_a: Vec2,
    pub heat: i128,
}

pub(crate) fn bond_interaction(
    bond: &Bond,
    delta: Vec2,
    rel_vel: Vec2,
    config: &PhysicsConfig,
) -> BondInteraction {
    let dx = delta.x.raw() as i128;
    let dy = delta.y.raw() as i128;
    let d_sq = (dx * dx + dy * dy) as u128;
    let over_len = config
        .bond_overstrain_ratio
        .saturating_mul(bond.rest_length);
    let rupture_len = config.bond_rupture_ratio.saturating_mul(bond.rest_length);
    let broken = |cause, strain_ticks| BondInteraction {
        cause: Some(cause),
        strain_ticks,
        force_a: Vec2::ZERO,
        heat: 0,
    };
    if d_sq > length_sq_raw(rupture_len) {
        return broken(BondBreakCause::Rupture, bond.strain_ticks);
    }
    let strain_ticks = if d_sq > length_sq_raw(over_len) {
        let next = bond.strain_ticks.saturating_add(1);
        if next >= config.bond_overstrain_ticks {
            return broken(BondBreakCause::Overstrain, next);
        }
        next
    } else {
        0
    };
    let d_raw = d_sq.isqrt();
    let normal = unit_normal_from_raw(delta, d_raw, deterministic_normal(bond.cell_a, bond.cell_b));
    let d_fx = Fx::from_raw(d_raw.min(i32::MAX as u128) as i32);
    let extension = d_fx.saturating_sub(bond.rest_length);
    let v_rel = rel_vel
        .x
        .saturating_mul(normal.x)
        .saturating_add(rel_vel.y.saturating_mul(normal.y));
    let tension = bond
        .stiffness
        .saturating_mul(extension)
        .saturating_add(bond.damping.saturating_mul(v_rel));
    BondInteraction {
        cause: None,
        strain_ticks,
        force_a: normal.scale(tension),
        heat: damping_heat_raw(bond.damping, i64::from(v_rel.raw()), config.tick_hz),
    }
}

pub(crate) fn contact_interaction(
    a: CellId,
    b: CellId,
    contact: Contact,
    rel_vel: Vec2,
    config: &PhysicsConfig,
) -> (Vec2, i128) {
    // The strict overlap test guarantees d < radius_sum_raw.
    let d_raw = contact.distance_sq.isqrt() as u32;
    let depth = contact.radius_sum_raw - d_raw;
    let normal = unit_normal_from_raw(contact.delta, u128::from(d_raw), deterministic_normal(a, b));
    let v_n = rel_vel
        .x
        .saturating_mul(normal.x)
        .saturating_add(rel_vel.y.saturating_mul(normal.y));
    let spring = contact_spring(config.contact_stiffness, depth);
    let damping = config.contact_damping.saturating_mul(v_n);
    let magnitude = spring.saturating_sub(damping).max(Fx::ZERO);
    if magnitude == Fx::ZERO {
        return (Vec2::ZERO, 0);
    }
    (
        normal.scale(magnitude),
        damping_heat_raw(config.contact_damping, i64::from(v_n.raw()), config.tick_hz),
    )
}

/// Shared semi-implicit Euler kernel. Validated callers supply a nonzero
/// tick rate and positive mass. Keep wide displacement until normalization.
pub(crate) fn integrate(
    body: &mut PhysicsBody,
    flow: Vec2,
    force: Vec2,
    config: &PhysicsConfig,
) -> (i64, i64, i128) {
    let hz = config.tick_hz as i64;
    let factor_num = (hz * ONE_RAW as i64) as i128;
    let drag_denom = factor_num + i128::from(config.drag.raw());
    let old_vel = body.vel;
    let rel_old = old_vel.saturating_sub(flow);
    let speed_sq = (rel_old.x.raw() as i128) * (rel_old.x.raw() as i128)
        + (rel_old.y.raw() as i128) * (rel_old.y.raw() as i128);
    let mass = body.mass;
    let heat = drag_heat_raw(mass, config.drag, speed_sq, config.tick_hz);
    let accel = Vec2::new(force.x.saturating_div(mass), force.y.saturating_div(mass));
    let accel = clamp_vector_magnitude(accel, config.max_acceleration);

    // Velocity kick: v += a / tick_hz with exact remainder carry.
    let total_kx = i64::from(accel.x.raw()) + i64::from(body.remainders.vel_x);
    let (dvx, rem_vx) = div_mod_euclid(total_kx, hz);
    body.remainders.vel_x = rem_vx as u32;
    let total_ky = i64::from(accel.y.raw()) + i64::from(body.remainders.vel_y);
    let (dvy, rem_vy) = div_mod_euclid(total_ky, hz);
    body.remainders.vel_y = rem_vy as u32;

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
    body.vel = new_vel;

    // Position update: x += v / tick_hz with exact remainder carry.
    let total_px = i64::from(new_vel.x.raw()) + i64::from(body.remainders.pos_x);
    let (dpx, rem_px) = div_mod_euclid(total_px, hz);
    body.remainders.pos_x = rem_px as u32;
    let total_py = i64::from(new_vel.y.raw()) + i64::from(body.remainders.pos_y);
    let (dpy, rem_py) = div_mod_euclid(total_py, hz);
    body.remainders.pos_y = rem_py as u32;
    (dpx, dpy, heat)
}

/// Apply the same historical narrowing and boundary policy to local and
/// remote Euler displacements.
pub fn displaced(world: &World, pos: Vec2, dpx: i64, dpy: i64, config: &PhysicsConfig) -> Vec2 {
    if config.solver_version == PHYSICS_SOLVER_VERSION_V2 {
        // A valid carry is less than tick_hz, so each displacement
        // fits in the velocity's Q16.16 domain. The sum may not.
        world.offset_position(
            pos,
            Vec2::new(
                Fx::from_raw(clamp_i128_to_i32(i128::from(dpx))),
                Fx::from_raw(clamp_i128_to_i32(i128::from(dpy))),
            ),
        )
    } else {
        let x = clamp_i128_to_i32(i128::from(pos.x.raw()) + i128::from(dpx));
        let y = clamp_i128_to_i32(i128::from(pos.y.raw()) + i128::from(dpy));
        world.normalize_position(Vec2::new(Fx::from_raw(x), Fx::from_raw(y)))
    }
}

fn contact_spring(stiffness: Fx, depth_raw: u32) -> Fx {
    if let Ok(raw) = i32::try_from(depth_raw) {
        return stiffness.saturating_mul(Fx::from_raw(raw));
    }
    // Only v2 can reach this depth. For a soft spring the force can still fit.
    let product = i128::from(stiffness.raw()) * i128::from(depth_raw);
    Fx::from_raw(round_div_i128(product, ONE_RAW))
}

fn length_sq_raw(length: Fx) -> u128 {
    let raw = length.raw() as i128;
    if raw <= 0 {
        0
    } else {
        (raw as u128) * (raw as u128)
    }
}

fn div_mod_euclid(total: i64, divisor: i64) -> (i64, i64) {
    debug_assert!(divisor > 0);
    (total.div_euclid(divisor), total.rem_euclid(divisor))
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

#[cfg(test)]
#[path = "../tests/unit/solver_equivalence.rs"]
mod solver_equivalence;

#[test]
fn execution_plan_reversed_contacts_cross_four_chunk_corners() {
    // Four overlapping discs straddle both seams. Reverse the actual pair
    // loop after contact discovery, not just the input body array.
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
            Execution::Reverse,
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
