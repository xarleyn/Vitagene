//! Geometry-only kernels for one region of a distributed world.

pub use crate::step::displaced;

use std::collections::BTreeSet;

use crate::contact_grid::ContactGrid;
use crate::math::fx_from_i128_raw;
use crate::step::{bond_interaction, contact_interaction, integrate};
use crate::{Bond, BondBreakCause, PHYSICS_SOLVER_VERSION_V2, PhysicsBody, PhysicsConfig};
use vitagene_core::{BondId, CellId, Fx, Vec2};
use vitagene_world::{Boundary, min_image_delta};

/// One local view, including read-only neighbors. The coordinator has
/// already subtracted sampled flow from velocities for the pair phase.
pub struct ForceRegion {
    pub extent: Vec2,
    pub boundary: Boundary,
    pub max_radius: Fx,
    pub bodies: Vec<PhysicsBody>,
    pub owned: Vec<bool>,
    pub bonds: Vec<Bond>,
}

pub struct BondResult {
    pub id: BondId,
    pub strain_ticks: u32,
    pub cause: Option<BondBreakCause>,
    pub force_a: Vec2,
}

#[derive(Default)]
pub struct PairResults {
    pub bonds: Vec<BondResult>,
    /// Ordered endpoints followed by the force on the higher endpoint.
    pub contacts: Vec<(CellId, CellId, Vec2)>,
    pub bond_heat: Fx,
    pub contact_heat: Fx,
}

impl ForceRegion {
    /// Compute only pairs owned by this region. A bond that ruptures can
    /// immediately participate in normal contact mechanics in the same step.
    pub fn solve(&self, config: &PhysicsConfig, limit: usize) -> Result<PairResults, &'static str> {
        config
            .validate()
            .map_err(|_| "invalid regional physics config")?;
        let bodies = &self.bodies;
        if self.extent.x <= Fx::ZERO
            || self.extent.y <= Fx::ZERO
            || self.owned.len() != bodies.len()
            || !bodies.windows(2).all(|p| p[0].id < p[1].id)
            || bodies.iter().any(|b| {
                !b.alive
                    || b.radius <= Fx::ZERO
                    || b.radius > self.max_radius
                    || b.pos.x < Fx::ZERO
                    || b.pos.y < Fx::ZERO
                    || b.pos.x > self.extent.x
                    || b.pos.y > self.extent.y
            })
        {
            return Err("invalid regional physics geometry");
        }
        let mut result = PairResults::default();
        let mut bonded = BTreeSet::new();
        let lookup = |id| bodies.binary_search_by_key(&id, |b| b.id).ok();
        for bond in &self.bonds {
            let (Some(a), Some(b)) = (lookup(bond.cell_a), lookup(bond.cell_b)) else {
                return Err("missing regional bond endpoint");
            };
            if a >= b || !self.owned[a] {
                return Err("invalid regional bond owner");
            }
            let delta = min_image_delta(self.extent, self.boundary, bodies[a].pos, bodies[b].pos);
            let relative = bodies[b].vel.saturating_sub(bodies[a].vel);
            let outcome = bond_interaction(bond, delta, relative, config);
            if outcome.cause.is_none() {
                bonded.insert((a, b));
            }
            result.bond_heat = result
                .bond_heat
                .saturating_add(fx_from_i128_raw(outcome.heat));
            result.bonds.push(BondResult {
                id: bond.bond_id,
                strain_ticks: outcome.strain_ticks,
                cause: outcome.cause,
                force_a: outcome.force_a,
            });
        }
        if !self.owned.iter().any(|&active| active) {
            return Ok(result);
        }
        let order: Vec<_> = (0..bodies.len()).collect();
        let Some(grid) = ContactGrid::build_in(
            (self.extent, self.boundary),
            bodies,
            &order,
            config.neighbor_search_radius,
            self.max_radius,
            config.solver_version == PHYSICS_SOLVER_VERSION_V2,
            |pos| pos,
        ) else {
            // Version 1 intentionally skips grids beyond its allocation cap.
            return Ok(result);
        };
        let mut contacts = Vec::new();
        for (i, body) in bodies.iter().enumerate() {
            if !self.owned[i] {
                continue;
            }
            contacts.clear();
            grid.contacts(i, bodies, &mut contacts);
            for &contact in &contacts {
                let j = contact.index;
                if bonded.contains(&(i, j)) {
                    continue;
                }
                if result.contacts.len() >= limit {
                    return Err("regional contact limit exceeded");
                }
                let relative = bodies[j].vel.saturating_sub(body.vel);
                let (force, heat) =
                    contact_interaction(body.id, bodies[j].id, contact, relative, config);
                result.contacts.push((body.id, bodies[j].id, force));
                result.contact_heat = result.contact_heat.saturating_add(fx_from_i128_raw(heat));
            }
        }
        Ok(result)
    }
}

/// Compute the velocity, displacement and exact carries of one owned body.
/// The caller applies the topology with [displaced] after all replies arrive.
pub fn motion(
    body: &mut PhysicsBody,
    flow: Vec2,
    force: Vec2,
    config: &PhysicsConfig,
) -> Result<(i64, i64, Fx), &'static str> {
    if config.tick_hz == 0 || body.mass <= Fx::ZERO || config.drag < Fx::ZERO {
        return Err("invalid regional motion parameters");
    }
    let (dx, dy, heat) = integrate(body, flow, force, config);
    Ok((dx, dy, fx_from_i128_raw(heat)))
}
