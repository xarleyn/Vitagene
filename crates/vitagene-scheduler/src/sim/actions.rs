use super::*;

impl Simulation {
    pub(super) fn resolve_non_metabolic_envelope(
        &mut self,
        envelope: &ActionEnvelope,
    ) -> Result<(), SimError> {
        let cell_id = envelope.source_cell;
        match envelope.intent {
            ActionIntent::Replicate => {
                let Some(cell) = self.cells.get(cell_id) else {
                    self.counters.replication_rejections += 1;
                    return Ok(());
                };
                if !cell.is_alive() {
                    self.counters.replication_rejections += 1;
                    return Ok(());
                }
                let genome_id = cell.genome;
                let Some(genome) = self.genomes.get(genome_id) else {
                    return Err(SimError::MissingGenome(genome_id));
                };
                let length = u32::try_from(genome.instruction_count()).unwrap_or(u32::MAX);
                let cell_cfg = &self.config.cell;
                match self
                    .cells
                    .start_replication(cell_id, self.tick, length, cell_cfg)
                {
                    Ok(start) => {
                        self.counters.replication_starts += 1;
                        self.counters.replication_energy_spent_raw = self
                            .counters
                            .replication_energy_spent_raw
                            .saturating_add(start.copy_cost_raw);
                        self.heat_raw = self
                            .heat_raw
                            .checked_add(start.copy_cost_raw)
                            .ok_or(SimError::Overflow("heat"))?;
                    }
                    Err(_) => {
                        self.counters.replication_rejections += 1;
                    }
                }
            }
            ActionIntent::Divide => {
                let Some(cell) = self.cells.get(cell_id) else {
                    self.counters.action_rejected += 1;
                    return Ok(());
                };
                if !cell.is_alive() {
                    self.counters.action_rejected += 1;
                    return Ok(());
                }
                if cell.is_ready_to_divide() {
                    self.divide_requests.insert(cell_id);
                } else {
                    // A DIVIDE intent emitted on the base tick whose copying
                    // completes is validated by advancing the deterministic
                    // CellStore replication state machine to this tick; if it
                    // becomes ReadyToDivide the request is accepted.
                    let completes_now = match cell.lifecycle {
                        vitagene_cell::LifecycleState::Replicating {
                            started_tick,
                            duration_ticks,
                            ..
                        } => {
                            started_tick.get().saturating_add(u64::from(duration_ticks))
                                <= self.tick.get()
                        }
                        _ => false,
                    };
                    if completes_now {
                        let cell_cfg = &self.config.cell;
                        match self.cells.advance_replication(cell_id, self.tick, cell_cfg) {
                            Ok(ReplicationAdvance::Ready { .. }) => {
                                self.divide_requests.insert(cell_id);
                            }
                            Ok(_) | Err(_) => {
                                self.counters.action_rejected += 1;
                            }
                        }
                    } else {
                        self.counters.action_rejected += 1;
                    }
                }
            }
            ActionIntent::Express { .. } | ActionIntent::Silence { .. } => {
                // Already applied inside the VM tick (epigenome update);
                // scheduler accepts as no-op.
            }
            ActionIntent::Receive { slot } => {
                if usize::from(slot) >= vitagene_signaling::SIGNAL_ID_COUNT {
                    self.reject_mechanical_action();
                    return Ok(());
                }
                // The slot-specific receptor value was already read inside the
                // VM tick from `build_sense_inputs`; resolution accounts it.
                self.counters.receives = self.counters.receives.saturating_add(1);
            }
            ActionIntent::Move { heading, distance } => {
                self.handle_move(cell_id, heading, distance)?;
            }
            ActionIntent::Rotate { delta } => {
                self.handle_rotate(cell_id, delta)?;
            }
            ActionIntent::Thrust { force } => {
                self.handle_thrust(cell_id, force)?;
            }
            ActionIntent::Attach { target } => {
                self.handle_attach(cell_id, target)?;
            }
            ActionIntent::Detach { target } => {
                self.handle_detach(cell_id, target)?;
            }
            ActionIntent::Transfer {
                substance,
                amount,
                target,
            } => {
                self.handle_transfer(cell_id, substance, amount, target)?;
            }
            ActionIntent::Emit { channel, strength } => {
                self.handle_emit(cell_id, channel, strength)?;
            }
            ActionIntent::Repair { amount } => {
                self.handle_repair(cell_id, amount)?;
            }
            ActionIntent::Exchange { partner } => {
                self.handle_exchange(cell_id, partner)?;
            }
            ActionIntent::Integrate { locus } => {
                self.handle_integrate(cell_id, locus)?;
            }
            ActionIntent::Absorb { .. }
            | ActionIntent::Synthesize { .. }
            | ActionIntent::Convert { .. } => {
                // Metabolic intents never enter the non-metabolic resolver.
                self.reject_mechanical_action();
            }
            ActionIntent::Digest { target, amount }
                if self.config.ruleset == crate::Ruleset::Ecology =>
            {
                self.handle_contact(cell_id, target, Some(amount))?;
            }
            ActionIntent::Puncture { target } if self.config.ruleset == crate::Ruleset::Ecology => {
                self.handle_contact(cell_id, target, None)?;
            }
            ActionIntent::Reinforce { .. }
            | ActionIntent::Digest { .. }
            | ActionIntent::Puncture { .. } => {
                // Not implemented in this vertical slice; rejected atomically.
                self.counters.action_rejected += 1;
                self.counters.unsupported_actions += 1;
            }
        }
        Ok(())
    }

    pub(super) fn reject_mechanical_action(&mut self) {
        self.counters.action_rejected = self.counters.action_rejected.saturating_add(1);
    }

    pub(super) fn heading_of(&self, cell_id: CellId) -> i32 {
        self.headings.get(&cell_id).copied().unwrap_or(0)
    }

    pub(super) fn heading_direction_index(heading_raw: i32) -> u8 {
        ((heading_raw >> 12) & 15) as u8
    }

    /// Checks liveness and deducts `cost_raw` energy, crediting it to heat.
    pub(super) fn spend_action_energy(
        &mut self,
        cell_id: CellId,
        cost_raw: i64,
    ) -> Result<bool, SimError> {
        if cost_raw < 0 {
            return Ok(false);
        }
        let Some(cell) = self.cells.get_mut(cell_id) else {
            return Ok(false);
        };
        if !cell.is_alive() || i64::from(cell.energy_raw) < cost_raw {
            return Ok(false);
        }
        cell.energy_raw -= cost_raw as i32;
        self.heat_raw = self
            .heat_raw
            .checked_add(cost_raw)
            .ok_or(SimError::Overflow("heat"))?;
        Ok(true)
    }

    pub(super) fn cell_is_live(&self, cell_id: CellId) -> bool {
        self.cells.get(cell_id).is_some_and(Cell::is_alive)
    }

    /// Deterministic neighbor list within `partner_search_radius`, sorted by
    /// `(distance_sq, CellId)`. With `only_bonded`, only bonded partners are
    /// included.
    pub(super) fn selector_candidates(&self, cell_id: CellId, only_bonded: bool) -> Vec<CellId> {
        let Some(cell) = self.cells.get(cell_id) else {
            return Vec::new();
        };
        let radius = self.config.mechanics.partner_search_radius;
        let radius_sq = i128::from(radius.raw()) * i128::from(radius.raw());
        let mut candidates: Vec<(i128, CellId)> = Vec::new();
        for other_id in self.world.query_radius(cell.position, radius) {
            if other_id == cell_id {
                continue;
            }
            let Some(other) = self.cells.get(other_id) else {
                continue;
            };
            if !other.is_alive() {
                continue;
            }
            if only_bonded && !self.bonds.has_bond(cell_id, other_id) {
                continue;
            }
            let delta = self.world.min_image_delta(cell.position, other.position);
            let dx = i128::from(delta.x.raw());
            let dy = i128::from(delta.y.raw());
            let dist_sq = dx * dx + dy * dy;
            if dist_sq <= radius_sq {
                candidates.push((dist_sq, other_id));
            }
        }
        candidates.sort_unstable();
        candidates.into_iter().map(|(_, id)| id).collect()
    }

    /// Resolves a Q16.16 selector as a non-negative rank into the neighbor
    /// list. Negative selectors and out-of-range ranks fail.
    pub(super) fn resolve_partner_selector(
        &self,
        cell_id: CellId,
        selector: i32,
        only_bonded: bool,
    ) -> Option<CellId> {
        if selector < 0 {
            return None;
        }
        let rank = (selector as u32 >> 16) as usize;
        self.selector_candidates(cell_id, only_bonded)
            .get(rank)
            .copied()
    }

    pub(super) fn sync_body_position(&mut self, cell_id: CellId, pos: Vec2) {
        if let Ok(index) = self.bodies.binary_search_by_key(&cell_id, |body| body.id) {
            self.bodies[index].pos = pos;
        }
    }

    pub(super) fn sync_body_velocity(&mut self, cell_id: CellId, vel: Vec2) {
        if let Ok(index) = self.bodies.binary_search_by_key(&cell_id, |body| body.id) {
            self.bodies[index].vel = vel;
        }
    }

    pub(super) fn handle_move(
        &mut self,
        cell_id: CellId,
        heading: i32,
        distance: i32,
    ) -> Result<(), SimError> {
        if distance <= 0 || !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let max_distance = self.config.mechanics.move_max_distance.raw().max(0);
        let distance_raw = distance.min(max_distance);
        if distance_raw <= 0 {
            self.reject_mechanical_action();
            return Ok(());
        }
        let mech = self.config.mechanics;
        let cost_raw = proportional_energy_cost_raw(
            mech.move_base_cost_raw,
            mech.move_per_unit_cost_raw,
            distance_raw,
        );
        let Some(cell) = self.cells.get(cell_id) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        let from = cell.position;
        let old_velocity = cell.velocity;
        let distance_fx = Fx::from_raw(distance_raw);
        let direction = division_direction(Self::heading_direction_index(heading));
        let offset = Vec2::new(
            direction.x.saturating_mul(distance_fx),
            direction.y.saturating_mul(distance_fx),
        );
        let target = self.world.normalize_position(from.saturating_add(offset));
        if !self.spend_action_energy(cell_id, cost_raw)? {
            self.reject_mechanical_action();
            return Ok(());
        }
        self.world
            .move_cell(cell_id, target)
            .map_err(|error| SimError::World(WorldError::Spatial(error)))?;
        if let Some(cell) = self.cells.get_mut(cell_id) {
            cell.position = target;
            cell.velocity = old_velocity;
        }
        self.sync_body_position(cell_id, target);
        self.counters.moves = self.counters.moves.saturating_add(1);
        self.counters.move_energy_spent_raw =
            self.counters.move_energy_spent_raw.saturating_add(cost_raw);
        Ok(())
    }

    pub(super) fn handle_rotate(&mut self, cell_id: CellId, delta: i32) -> Result<(), SimError> {
        if delta == 0 || !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let cost_raw = i64::from(self.config.mechanics.rotate_cost_raw);
        if !self.spend_action_energy(cell_id, cost_raw)? {
            self.reject_mechanical_action();
            return Ok(());
        }
        let current = i64::from(self.heading_of(cell_id));
        let full = i64::from(HEADING_FULL_TURN_RAW.max(1));
        let updated = (current + i64::from(delta)).rem_euclid(full) as i32;
        self.headings.insert(cell_id, updated);
        self.counters.rotates = self.counters.rotates.saturating_add(1);
        self.counters.rotate_energy_spent_raw = self
            .counters
            .rotate_energy_spent_raw
            .saturating_add(cost_raw);
        Ok(())
    }

    pub(super) fn handle_thrust(&mut self, cell_id: CellId, force: i32) -> Result<(), SimError> {
        if force == 0 || !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let mech = self.config.mechanics;
        let max_force = mech.thrust_max_force.raw().max(0);
        let clamped = force.clamp(-max_force, max_force);
        if clamped == 0 {
            self.reject_mechanical_action();
            return Ok(());
        }
        let magnitude = clamped.abs();
        let cost_raw = proportional_energy_cost_raw(
            mech.thrust_base_cost_raw,
            mech.thrust_per_force_cost_raw,
            magnitude,
        );
        let Some(velocity_before) = self.cells.get(cell_id).map(|c| c.velocity) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        if !self.spend_action_energy(cell_id, cost_raw)? {
            self.reject_mechanical_action();
            return Ok(());
        }
        let direction = division_direction(Self::heading_direction_index(self.heading_of(cell_id)));
        let force_fx = Fx::from_raw(clamped);
        let delta = Vec2::new(
            direction.x.saturating_mul(force_fx),
            direction.y.saturating_mul(force_fx),
        );
        let mut velocity = velocity_before.saturating_add(delta);
        let max_speed = self.config.physics.max_speed;
        if velocity.length() > max_speed && max_speed > Fx::ZERO {
            velocity = velocity.normalized_or_zero().scale(max_speed);
        }
        if let Some(cell) = self.cells.get_mut(cell_id) {
            cell.velocity = velocity;
        }
        self.sync_body_velocity(cell_id, velocity);
        self.counters.thrusts = self.counters.thrusts.saturating_add(1);
        self.counters.thrust_energy_spent_raw = self
            .counters
            .thrust_energy_spent_raw
            .saturating_add(cost_raw);
        Ok(())
    }

    pub(super) fn handle_attach(&mut self, cell_id: CellId, target: i32) -> Result<(), SimError> {
        if !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let partner = if self.config.ruleset == crate::Ruleset::Ecology && target >= 0 {
            self.selector_candidates(cell_id, false)
                .into_iter()
                .filter(|&id| !self.bonds.has_bond(cell_id, id))
                .nth((target >> 16) as usize)
        } else {
            self.resolve_partner_selector(cell_id, target, false)
        };
        let Some(partner) = partner else {
            self.reject_mechanical_action();
            return Ok(());
        };
        let tick = self.tick;
        self.pending_attach
            .insert(cell_id, AttachRequest::new(cell_id, partner, tick));
        self.counters.attach_requests = self.counters.attach_requests.saturating_add(1);
        Ok(())
    }

    pub(super) fn clear_bond_slots_for(&mut self, cell_a: CellId, cell_b: CellId, bond_id: BondId) {
        for cell_id in [cell_a, cell_b] {
            if let Some(cell) = self.cells.get_mut(cell_id) {
                for slot in cell.bond_slots.iter_mut() {
                    if *slot == Some(bond_id) {
                        *slot = None;
                    }
                }
            }
        }
    }

    pub(super) fn handle_detach(&mut self, cell_id: CellId, target: i32) -> Result<(), SimError> {
        if !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let Some(partner) = self.resolve_partner_selector(cell_id, target, true) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        let Some(event) = detach_pair(&mut self.bonds, cell_id, partner, self.tick) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        self.clear_bond_slots_for(event.cell_a, event.cell_b, event.bond_id);
        self.components.remove_bond(event.cell_a, event.cell_b);
        let _ = self.components.resolve_removals(self.tick);
        self.counters.detaches = self.counters.detaches.saturating_add(1);
        Ok(())
    }

    pub(super) fn handle_transfer(
        &mut self,
        cell_id: CellId,
        substance: u8,
        amount: i32,
        target: i32,
    ) -> Result<(), SimError> {
        if amount <= 0 || !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let Some(resource) = ResourceKind::from_channel(substance) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        let Some(partner) = self.resolve_partner_selector(cell_id, target, true) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        if !self.cell_is_live(partner) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let amount_raw = i64::from(amount);
        let capacity = self
            .config
            .metabolism
            .capacity_raw(resource)
            .min(i64::from(i32::MAX));
        let source_pool = self
            .cells
            .get(cell_id)
            .map(|cell| cell_pool_raw(cell, resource))
            .unwrap_or(0);
        let target_pool = self
            .cells
            .get(partner)
            .map(|cell| cell_pool_raw(cell, resource))
            .unwrap_or(0);
        let available = if self.config.ruleset == crate::Ruleset::Ecology {
            let donor = self
                .cells
                .get(cell_id)
                .ok_or(SimError::MissingCell(cell_id))?;
            match resource {
                ResourceKind::Biomass => donor.free_biomass_raw(),
                ResourceKind::Membrane => donor.free_membrane_raw(),
                _ => source_pool,
            }
        } else {
            source_pool
        };
        if i64::from(available) < amount_raw || i64::from(target_pool) + amount_raw > capacity {
            self.reject_mechanical_action();
            return Ok(());
        }
        let cost_raw = i64::from(self.config.mechanics.transfer_cost_raw);
        if !self.spend_action_energy(cell_id, cost_raw)? {
            self.reject_mechanical_action();
            return Ok(());
        }
        if let Some(source) = self.cells.get_mut(cell_id) {
            set_cell_pool_raw(source, resource, source_pool - amount);
        }
        if let Some(destination) = self.cells.get_mut(partner) {
            set_cell_pool_raw(destination, resource, target_pool + amount);
        }
        self.activity.entry(cell_id).or_default().transfer = self.tick.get();
        self.counters.transfers = self.counters.transfers.saturating_add(1);
        self.counters.transfer_energy_spent_raw = self
            .counters
            .transfer_energy_spent_raw
            .saturating_add(cost_raw);
        Ok(())
    }

    pub(super) fn handle_emit(
        &mut self,
        cell_id: CellId,
        channel: u8,
        strength: i32,
    ) -> Result<(), SimError> {
        if strength <= 0 || channel >= 16 || !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let Some(species) = self.world.signaling().emit_target(channel) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        if usize::from(species) >= self.world.signal_channel_count() {
            self.reject_mechanical_action();
            return Ok(());
        }
        let mech = self.config.mechanics;
        let max_strength = mech.emit_max_strength.raw().max(0);
        let clamped = strength.min(max_strength);
        if clamped <= 0 {
            self.reject_mechanical_action();
            return Ok(());
        }
        let cost_raw = proportional_energy_cost_raw(
            mech.emit_base_cost_raw,
            mech.emit_per_strength_cost_raw,
            clamped,
        );
        let Some(pos) = self.cells.get(cell_id).map(|cell| cell.position) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        if !self.spend_action_energy(cell_id, cost_raw)? {
            self.reject_mechanical_action();
            return Ok(());
        }
        let (fx, fy, _) = field_cell_coords(&self.world, pos);
        let current = i64::from(self.world.get_signal_field(species, fx, fy).raw());
        let updated = current
            .saturating_add(i64::from(clamped))
            .clamp(0, i64::from(i32::MAX)) as i32;
        self.world
            .set_signal_field(species, fx, fy, Fx::from_raw(updated));
        self.counters.emits = self.counters.emits.saturating_add(1);
        self.counters.emit_energy_spent_raw =
            self.counters.emit_energy_spent_raw.saturating_add(cost_raw);
        Ok(())
    }

    pub(super) fn handle_repair(&mut self, cell_id: CellId, amount: i32) -> Result<(), SimError> {
        if amount <= 0 || !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let Some(cell) = self.cells.get(cell_id) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        let actual = amount.min(cell.damage_raw.max(0));
        if actual <= 0 {
            self.reject_mechanical_action();
            return Ok(());
        }
        let cost_raw = self.config.cell.repair_cost_raw(actual);
        if cost_raw <= 0 || cost_raw > i64::from(i32::MAX) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let outcome = match self
            .cells
            .get_mut(cell_id)
            .map(|cell| cell.repair(actual, cost_raw as i32))
        {
            Some(Ok(outcome)) => outcome,
            _ => {
                self.reject_mechanical_action();
                return Ok(());
            }
        };
        self.heat_raw = self
            .heat_raw
            .checked_add(i64::from(outcome.energy_paid_raw))
            .ok_or(SimError::Overflow("heat"))?;
        self.counters.repairs = self.counters.repairs.saturating_add(1);
        self.counters.repair_energy_spent_raw = self
            .counters
            .repair_energy_spent_raw
            .saturating_add(i64::from(outcome.energy_paid_raw));
        Ok(())
    }

    pub(super) fn in_contact(&self, source: &Cell, target: &Cell) -> bool {
        let delta = self.world.min_image_delta(source.position, target.position);
        let reach = self
            .config
            .mechanics
            .hgt_contact_factor
            .saturating_mul(source.radius.saturating_add(target.radius));
        reach > Fx::ZERO
            && i128::from(delta.x.raw()).pow(2) + i128::from(delta.y.raw()).pow(2)
                <= i128::from(reach.raw()).pow(2)
    }

    /// None denotes a puncture. Digestion moves existing stock, never the
    /// reserved daughter pools. Damage and energy loss precede death return.
    pub(super) fn handle_contact(
        &mut self,
        id: CellId,
        selector: i32,
        dose: Option<i32>,
    ) -> Result<(), SimError> {
        use crate::config::{
            DIGEST_BIOMASS_RATIO, DIGEST_COST, DIGEST_DAMAGE, DIGEST_ENERGY, DIGEST_HEAT_DIVISOR,
            PUNCTURE_COST, PUNCTURE_DAMAGE,
        };
        if !self.cell_is_live(id) || dose.is_some_and(|v| v <= 0) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let Some(partner) = self.resolve_partner_selector(id, selector, false) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        let source = self.cells.get(id).ok_or(SimError::MissingCell(id))?;
        let target = self
            .cells
            .get(partner)
            .ok_or(SimError::MissingCell(partner))?;
        if !self.in_contact(source, target) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let (cost, damage, b, m, energy) = if let Some(raw) = dose {
            let amount = raw.min(Fx::ONE.raw());
            let scaled = |rate: i32| (i64::from(rate) * i64::from(amount) / Q_RAW) as i32;
            let room = |pool: ResourceKind| {
                let cap = self
                    .config
                    .metabolism
                    .capacity_raw(pool)
                    .clamp(0, i64::from(i32::MAX)) as i32;
                cap.saturating_sub(cell_pool_raw(source, pool)).max(0)
            };
            let b = (amount * DIGEST_BIOMASS_RATIO)
                .min(target.free_biomass_raw())
                .min(room(ResourceKind::Biomass));
            let m = amount
                .min(target.free_membrane_raw())
                .min(room(ResourceKind::Membrane));
            let capacity = self
                .config
                .metabolism
                .max_energy_raw
                .min(i64::from(i32::MAX)) as i32;
            let energy = scaled(DIGEST_ENERGY)
                .min(target.energy_raw.max(0))
                .min(capacity.saturating_sub(source.energy_raw).max(0));
            (DIGEST_COST, scaled(DIGEST_DAMAGE).max(1), b, m, energy)
        } else {
            (PUNCTURE_COST, PUNCTURE_DAMAGE, 0, 0, 0)
        };
        if !self.spend_action_energy(id, cost)? {
            self.reject_mechanical_action();
            return Ok(());
        }
        let lost = (energy + DIGEST_HEAT_DIVISOR - 1) / DIGEST_HEAT_DIVISOR;
        let target = self
            .cells
            .get_mut(partner)
            .ok_or(SimError::MissingCell(partner))?;
        target.b_raw -= b;
        target.m_raw -= m;
        target.energy_raw -= energy;
        let damage_raw = target.apply_damage(damage)?;
        let cause = if target.membrane_integrity_raw <= 0 {
            Some(DeathCause::MembraneRuptured)
        } else if target.damage_raw >= self.config.cell.max_damage_raw.max(1) {
            Some(DeathCause::DamageLimitExceeded)
        } else {
            None
        };
        let source = self.cells.get_mut(id).ok_or(SimError::MissingCell(id))?;
        source.b_raw += b;
        source.m_raw += m;
        source.energy_raw += energy - lost;
        self.heat_raw = self
            .heat_raw
            .checked_add(i64::from(lost))
            .ok_or(SimError::Overflow("heat"))?;
        let activity = self.activity.entry(id).or_default();
        activity.strike = self.tick.get();
        if energy > lost || b > 0 || m > 0 {
            activity.feeding = self.tick.get();
        }
        self.tick_capture.contacts.push(crate::CapturedContact {
            source: id,
            target: partner,
            digest: dose.is_some(),
            damage_raw,
            energy_received_raw: energy - lost,
            biomass_raw: b,
            membrane_raw: m,
            ruptured: cause.is_some(),
        });
        if let Some(cause) = cause {
            self.kill_cell(partner, cause)?;
        }
        Ok(())
    }

    pub(super) fn handle_exchange(
        &mut self,
        cell_id: CellId,
        partner_selector: i32,
    ) -> Result<(), SimError> {
        if !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        let Some(partner) = self.resolve_partner_selector(cell_id, partner_selector, false) else {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        };
        let (Some(source), Some(target)) = (self.cells.get(cell_id), self.cells.get(partner))
        else {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        };
        if !target.is_alive() || partner == cell_id {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        if !self.in_contact(source, target) {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        let donor_genome = target.genome;
        if !self.genomes.contains(donor_genome) {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        let cost_raw = i64::from(self.config.mechanics.hgt_exchange_cost_raw);
        if !self.spend_action_energy(cell_id, cost_raw)? {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        self.pending_hgt.insert(
            cell_id,
            PendingHgt {
                donor_genome,
                donor_cell: partner,
                tick: self.tick,
            },
        );
        self.counters.hgt_exchanges = self.counters.hgt_exchanges.saturating_add(1);
        self.counters.hgt_energy_spent_raw =
            self.counters.hgt_energy_spent_raw.saturating_add(cost_raw);
        Ok(())
    }

    pub(super) fn handle_integrate(&mut self, cell_id: CellId, locus: u16) -> Result<(), SimError> {
        if !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        let Some(pending) = self.pending_hgt.get(&cell_id).copied() else {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        };
        let Some(recipient_id) = self.cells.get(cell_id).map(|cell| cell.genome) else {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        };
        let (Some(recipient), Some(donor)) = (
            self.genomes.get(recipient_id).cloned(),
            self.genomes.get(pending.donor_genome).cloned(),
        ) else {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        };
        let Some(recombined) = splice_hgt_genome(&recipient, &donor, locus) else {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        };
        if recombined == donor {
            // Avoid a self-referential donor edge in the lineage DAG.
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        let cost_raw = i64::from(self.config.mechanics.hgt_integrate_cost_raw);
        if !self.spend_action_energy(cell_id, cost_raw)? {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        let new_genome_id = self.genomes.intern_genome(&recombined)?;
        let digest = self.genomes.get_digest(new_genome_id);
        let lineage = self
            .lineage
            .record(recipient_id)
            .map_or(FOUNDER_LINEAGE_ID, |r| r.lineage_id);
        self.lineage.add_hgt_transfer(
            new_genome_id,
            recipient_id,
            &[pending.donor_genome],
            self.tick,
            cell_id,
            lineage,
            digest,
        )?;
        if let Some(cell) = self.cells.get_mut(cell_id) {
            cell.genome = new_genome_id;
        }
        if !self.cells.iter().any(|cell| cell.genome == recipient_id) {
            let _ = self.lineage.mark_extinct(recipient_id);
        }
        self.pending_hgt.remove(&cell_id);
        self.counters.hgt_integrations = self.counters.hgt_integrations.saturating_add(1);
        self.counters.hgt_energy_spent_raw =
            self.counters.hgt_energy_spent_raw.saturating_add(cost_raw);
        Ok(())
    }

    pub(super) fn resolve_attach_batch(&mut self) -> Result<(), SimError> {
        if self.pending_attach.is_empty() {
            return Ok(());
        }
        let tick = self.tick;
        let morpho = self.config.morphogenesis_config();
        let window = morpho.attach_intent_window_ticks;
        self.pending_attach.retain(|_, request| {
            request.tick <= tick && tick.get().saturating_sub(request.tick.get()) <= window
        });
        if self.pending_attach.is_empty() {
            return Ok(());
        }
        let requests: Vec<AttachRequest> = self.pending_attach.values().copied().collect();
        let mut balances: BTreeMap<CellId, CellBalance> = BTreeMap::new();
        for cell in self.cells.iter() {
            if cell.is_alive() {
                balances.insert(
                    cell.id,
                    CellBalance::new(
                        Fx::from_raw(cell.energy_raw.max(0)),
                        Fx::from_raw(cell.free_biomass_raw().max(0)),
                    ),
                );
            }
        }
        let report = resolve_attach_requests(
            &self.world,
            &self.bodies,
            &mut self.bonds,
            &mut balances,
            &requests,
            &morpho,
            tick,
        )?;
        let mut total_energy_spent = 0i64;
        let mut matter_deposits: Vec<(u32, u32, i64)> = Vec::new();
        for (&id, balance) in &balances {
            let Some(position) = self.cells.get(id).map(|cell| cell.position) else {
                continue;
            };
            let old_energy = self
                .cells
                .get(id)
                .map(|cell| i64::from(cell.energy_raw.max(0)))
                .unwrap_or(0);
            let new_energy = i64::from(balance.energy.raw().max(0));
            if new_energy < old_energy {
                let delta = old_energy - new_energy;
                if let Some(cell) = self.cells.get_mut(id) {
                    cell.energy_raw = new_energy as i32;
                }
                total_energy_spent = total_energy_spent.saturating_add(delta);
            }
            let old_matter = self
                .cells
                .get(id)
                .map(|cell| i64::from(cell.b_raw.max(0)))
                .unwrap_or(0);
            let reserved = if self.config.ruleset == crate::Ruleset::Ecology {
                self.cells
                    .get(id)
                    .map_or(0, |cell| i64::from(cell.reserved_b_raw()))
            } else {
                0
            };
            let new_matter = reserved + i64::from(balance.matter.raw().max(0));
            if new_matter < old_matter {
                let delta = old_matter - new_matter;
                if let Some(cell) = self.cells.get_mut(id) {
                    cell.b_raw = new_matter as i32;
                }
                let (fx, fy, _) = field_cell_coords(&self.world, position);
                matter_deposits.push((fx, fy, delta));
            }
        }
        if total_energy_spent > 0 {
            self.heat_raw = self
                .heat_raw
                .checked_add(total_energy_spent)
                .ok_or(SimError::Overflow("heat"))?;
            self.counters.attach_energy_spent_raw = self
                .counters
                .attach_energy_spent_raw
                .saturating_add(total_energy_spent);
        }
        let width = self.world.width_cells() as usize;
        for (fx, fy, delta) in matter_deposits {
            let grid_index = fy as usize * width + fx as usize;
            if let Some(slot) = self.organic_detritus.get_mut(grid_index) {
                *slot = slot
                    .checked_add(delta)
                    .ok_or(SimError::Overflow("organic detritus"))?;
            }
        }
        for bond in &report.formed {
            let bond_id = bond.bond_id;
            if let Some(cell_a) = self.cells.get_mut(bond.cell_a) {
                let _ = cell_a.attach_bond(bond.slot_a as usize, bond_id);
            }
            if let Some(cell_b) = self.cells.get_mut(bond.cell_b) {
                let _ = cell_b.attach_bond(bond.slot_b as usize, bond_id);
            }
            let _ = self.components.add_bond(bond.cell_a, bond.cell_b, tick);
            self.pending_attach.remove(&bond.cell_a);
            self.pending_attach.remove(&bond.cell_b);
            self.counters.attaches = self.counters.attaches.saturating_add(1);
        }
        for rejection in &report.rejected {
            self.pending_attach.remove(&rejection.cell_a);
            self.pending_attach.remove(&rejection.cell_b);
            self.counters.attach_rejections = self.counters.attach_rejections.saturating_add(1);
            self.reject_mechanical_action();
        }
        Ok(())
    }
}
