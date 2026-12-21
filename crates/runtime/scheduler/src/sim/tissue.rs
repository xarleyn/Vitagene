//! Short-lived local mechanical stimuli and consumable bonded protection.
use super::*;

#[derive(Clone, Debug, Default)]
pub(crate) struct TissueTrace {
    pub(crate) impact_until: u64,
    pub(crate) gap_until: u64,
    pub(crate) site: Vec2,
    pub(crate) pending: Vec<(Vec2, u64)>,
}

pub(super) fn distance_sq(world: &World, a: Vec2, b: Vec2) -> i128 {
    let d = world.min_image_delta(a, b);
    i128::from(d.x.raw()).pow(2) + i128::from(d.y.raw()).pow(2)
}

impl TissueTrace {
    fn sites(&self) -> impl Iterator<Item = (Vec2, u64)> + '_ {
        std::iter::once((self.site, self.gap_until))
            .filter(|&(_, until)| until != 0)
            .chain(self.pending.iter().copied())
    }

    // Keep the focus first, never refresh a deadline when relaying a site.
    fn prioritize(&mut self, world: &World, origin: Vec2) {
        if self.gap_until != 0 {
            self.pending.push((self.site, self.gap_until));
        }
        self.pending.sort_unstable_by_key(|&(site, until)| {
            (
                distance_sq(world, origin, site),
                site.x.raw(),
                site.y.raw(),
                std::cmp::Reverse(until),
            )
        });
        self.pending.dedup_by_key(|(pos, _)| *pos);
        if self.pending.is_empty() {
            self.site = Vec2::default();
            self.gap_until = 0;
        } else {
            (self.site, self.gap_until) = self.pending.remove(0);
            self.pending
                .truncate(vitagene_protocol::snapshot_v2::MAX_PENDING_WOUNDS);
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct TissueContext<'a> {
    pub(crate) bonds: &'a BondStore,
    pub(crate) traces: &'a BTreeMap<CellId, TissueTrace>,
    pub(crate) cadence: CadenceConfig,
}

impl TissueContext<'_> {
    fn wounded(self, id: CellId, tick: Tick) -> bool {
        self.traces
            .get(&id)
            .is_some_and(|t| t.gap_until > tick.get())
    }

    fn neighbors(&self, id: CellId) -> impl Iterator<Item = CellId> + '_ {
        self.bonds
            .slots(id)
            .into_iter()
            .flatten()
            .filter_map(move |bond| self.bonds.get(bond)?.other(id))
    }

    // A donor sees a demand at the edge or through one intermediary.
    // Reject routes between two intermediaries to prevent circulation.
    fn route_strength(self, other: CellId, tick: Tick) -> i32 {
        if self.wounded(other, tick) {
            Fx::ONE.raw()
        } else if self.neighbors(other).any(|id| self.wounded(id, tick)) {
            Fx::HALF.raw()
        } else {
            0
        }
    }

    pub(super) fn demand(self, id: CellId, tick: Tick) -> i32 {
        if self.traces.is_empty() || self.wounded(id, tick) {
            return 0;
        }
        self.neighbors(id)
            .map(|other| self.route_strength(other, tick))
            .max()
            .unwrap_or(0)
    }
}

impl Simulation {
    // The last victim in a simultaneous cluster can already have lost every
    // bond. Only local survivors sensing the exact same freshly torn site
    // can detect its continuation. Old vacancies never bridge a new loss.
    pub(super) fn relay_isolated_loss(&mut self, pos: Vec2, prior: &TissueTrace) {
        let deadline = self.tick.get().saturating_add(crate::config::VACANCY_TICKS);
        if !prior.sites().any(|(_, until)| until == deadline) {
            return;
        }
        let mut witnesses = Vec::new();
        self.world.any_cell_within_radius(
            pos,
            self.config.mechanics.surface_sensor_radius,
            None,
            |other, _| {
                if self.cell_is_live(other)
                    && self.tissue.get(&other).is_some_and(|trace| {
                        trace.sites().any(|(site, until)| {
                            until == deadline && prior.sites().any(|p| p == (site, until))
                        })
                    })
                {
                    witnesses.push(other);
                }
                false
            },
        );
        for id in witnesses {
            self.mark_loss(id, pos, None);
        }
    }

    pub(super) fn supply_partner(
        &self,
        id: CellId,
        resource: ResourceKind,
        amount: i32,
    ) -> Option<CellId> {
        let context = TissueContext {
            bonds: &self.bonds,
            traces: &self.tissue,
            cadence: self.config.cadence,
        };
        let strength = context.demand(id, self.tick);
        if strength == 0 {
            return None;
        }
        let limit = match resource {
            ResourceKind::Biomass => self.config.cell.replication_min_biomass_raw,
            ResourceKind::Membrane => self.config.cell.replication_min_membrane_raw,
            _ => return None,
        };
        let origin = self.cells.get(id)?.position;
        let reach = i128::from(self.config.mechanics.partner_search_radius.raw()).pow(2);
        context
            .neighbors(id)
            .filter_map(|other| {
                let target = self.cells.get(other)?;
                let stock = cell_pool_raw(target, resource);
                let distance = distance_sq(&self.world, origin, target.position);
                (target.is_alive()
                    && distance <= reach
                    && context.route_strength(other, self.tick) == strength
                    && stock <= limit.saturating_sub(amount))
                .then_some((stock, distance, other))
            })
            .min()
            .map(|(_, _, other)| other)
    }

    pub(super) fn inherit_wounds(&mut self, parent: CellId, child: CellId, position: Vec2) {
        if !self.config.ruleset.uses_wound_closure() {
            return;
        }
        let Some(trace) = self.tissue.get(&parent) else {
            return;
        };
        if trace.pending.is_empty() {
            return;
        }
        let mut next = TissueTrace {
            pending: trace.pending.clone(),
            ..Default::default()
        };
        next.prioritize(&self.world, position);
        self.tissue.insert(child, next);
    }

    pub(super) fn mark_loss(&mut self, other: CellId, pos: Vec2, prior: Option<&TissueTrace>) {
        let until = self.tick.get().saturating_add(crate::config::VACANCY_TICKS);
        let trace = self.tissue.entry(other).or_default();
        if self.config.ruleset.uses_wound_closure() {
            if let Some(old) = prior {
                trace.pending.extend(old.sites());
            }
            trace.pending.push((pos, until));
            let origin = self.cells.get(other).expect("live neighbor").position;
            trace.prioritize(&self.world, origin);
        } else {
            trace.site = pos;
            trace.gap_until = until;
        }
    }

    pub(super) fn refresh_tissue(&mut self) {
        if self.tissue.is_empty() {
            return;
        }
        let now = self.tick.get();
        let reach = i128::from(self.config.mechanics.surface_sensor_radius.raw()).pow(2);
        let radius = Fx::from_raw(self.config.cell.default_radius_raw);
        let multi = self.config.ruleset.uses_wound_closure();
        let edge = i128::from(crate::config::WOUND_EDGE_RADIUS.raw()).pow(2);
        self.tissue.retain(|&id, trace| {
            let Some(cell) = self.cells.get(id) else {
                return false;
            };
            if trace.impact_until <= now {
                trace.impact_until = 0;
            }
            if multi && trace.gap_until != 0 {
                let open = |site: Vec2, until: u64| {
                    until > now
                        && distance_sq(&self.world, cell.position, site) <= reach
                        && !self.world.any_cell_within_radius(
                            site,
                            self.config.physics.max_radius,
                            None,
                            |other, d2| {
                                self.cells
                                    .get(other)
                                    .is_some_and(|c| d2 <= i128::from(c.radius.raw()).pow(2))
                            },
                        )
                };
                if !open(trace.site, trace.gap_until) {
                    trace.site = Vec2::default();
                    trace.gap_until = 0;
                }
                trace.pending.retain(|&(site, until)| open(site, until));
                if !trace.pending.is_empty() {
                    trace.prioritize(&self.world, cell.position);
                }
                // Deep sites are passed to the daughter before the old lip
                // stands down. Avoid drawing supplies past a healed layer.
                if trace.gap_until != 0
                    && distance_sq(&self.world, cell.position, trace.site) > edge
                {
                    trace.gap_until = 0;
                    trace.site = Vec2::default();
                    trace.pending.clear();
                }
            } else if trace.gap_until != 0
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
