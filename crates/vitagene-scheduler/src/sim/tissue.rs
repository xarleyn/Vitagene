//! Short-lived local mechanical stimuli and consumable bonded protection.
use super::*;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TissueTrace {
    pub(crate) impact_until: u64,
    pub(crate) gap_until: u64,
    pub(crate) site: Vec2,
}

pub(super) fn distance_sq(world: &World, a: Vec2, b: Vec2) -> i128 {
    let d = world.min_image_delta(a, b);
    i128::from(d.x.raw()).pow(2) + i128::from(d.y.raw()).pow(2)
}

impl Simulation {
    pub(super) fn refresh_tissue(&mut self) {
        if self.tissue.is_empty() {
            return;
        }
        let now = self.tick.get();
        let reach = i128::from(self.config.mechanics.surface_sensor_radius.raw()).pow(2);
        let radius = Fx::from_raw(self.config.cell.default_radius_raw);
        self.tissue.retain(|&id, trace| {
            let Some(cell) = self.cells.get(id) else {
                return false;
            };
            if trace.impact_until <= now {
                trace.impact_until = 0;
            }
            if trace.gap_until != 0
                && (trace.gap_until <= now
                    || distance_sq(&self.world, cell.position, trace.site) > reach
                    || self
                        .world
                        .any_cell_within_radius(trace.site, radius, Some(id), |_, _| true))
            {
                trace.gap_until = 0;
                trace.site = Vec2::default();
            }
            trace.gap_until != 0 || trace.impact_until != 0
        });
    }

    // Plan against the actual, current stocks. Commit only after the attacker
    // obtains its reservations and pays. No component traversal or pooled energy.
    pub(super) fn plan_membrane(
        &self,
        attacker: CellId,
        target: &Cell,
        damage: i32,
    ) -> Vec<(CellId, i32)> {
        if !self.config.ruleset.uses_living_membrane() || self.reinforcements.is_empty() {
            return Vec::new();
        }
        let mut neighbours: Vec<_> = target
            .bond_slots
            .iter()
            .flatten()
            .filter_map(|&id| self.bonds.get(id)?.other(target.id))
            .filter(|&id| {
                id != attacker
                    && self
                        .cells
                        .get(id)
                        .is_some_and(|c| c.is_alive() && self.in_contact(target, c))
            })
            .collect();
        if neighbours.is_empty() {
            return Vec::new();
        }
        neighbours.sort_unstable();
        neighbours.dedup();
        let mut remaining = damage;
        let mut plan = Vec::new();
        for id in std::iter::once(target.id).chain(neighbours) {
            if remaining <= 0 {
                break;
            }
            if let Some(shield) = self.reinforcements.get(&id)
                && shield.expires_tick > self.tick
            {
                let used = remaining.min(shield.amount_raw);
                plan.push((id, used));
                remaining -= used;
            }
        }
        plan
    }

    pub(super) fn commit_impact(&mut self, target: CellId, plan: &[(CellId, i32)]) {
        if !self.config.ruleset.uses_living_membrane() {
            return;
        }
        let cadence = self.config.cadence;
        let period = u64::from(cadence.base_hz / cadence.genevm_hz);
        self.tissue.entry(target).or_default().impact_until =
            self.tick.get().saturating_add(period + 1);
        for &(id, used) in plan {
            let shield = self
                .reinforcements
                .get_mut(&id)
                .expect("reserved local shield");
            shield.amount_raw -= used;
            if shield.amount_raw == 0 {
                self.reinforcements.remove(&id);
            }
            self.counters.damage_mitigated_raw = self
                .counters
                .damage_mitigated_raw
                .saturating_add(i64::from(used));
            self.careers
                .record(id, |c| credit(&mut c.mitigated_raw, used));
        }
    }
}
