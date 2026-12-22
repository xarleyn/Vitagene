use super::lifecycle::DeathBatch;
use super::*;

#[cfg(test)]
#[path = "../../tests/unit/contact_death_tests.rs"]
mod contact_death_tests;

#[cfg(test)]
#[path = "../../tests/unit/gas_bite_tests.rs"]
mod gas_bite_tests;

#[derive(Default)]
struct Dependents {
    reservations: Vec<u64>,
    applicants: Vec<CellId>,
}

/// Temporary indexes for the ordered non-metabolic phase. No cells are born
/// here. The only new persistent requests after contact starts are ATTACH
/// (DIVIDE has higher priority). HGT can change a survivor's genome.
#[derive(Default)]
struct ContactDeaths {
    batch: DeathBatch,
    components_done: usize,
    dependents: BTreeMap<CellId, Dependents>,
    living: BTreeMap<GenomeId, usize>,
    #[cfg(test)]
    immediate: bool,
}

impl ContactDeaths {
    // Either integration or a death can remove the last carrier. Count
    // before the first change and keep zero entries until the phase ends.
    fn ensure_genome_counts(&mut self, sim: &Simulation) {
        if !self.living.is_empty() {
            return;
        }
        for cell in sim.cells.iter() {
            *self.living.entry(cell.genome).or_default() += 1;
        }
    }

    fn index_before_first_death(&mut self, sim: &Simulation) {
        self.ensure_genome_counts(sim);
        for (&source, request) in &sim.pending_attach {
            self.dependents
                .entry(request.partner)
                .or_default()
                .applicants
                .push(source);
        }
        for reservation in sim.reservations.entries() {
            let source = reservation.source_cell;
            let owner = reservation.key.cell();
            self.dependents
                .entry(source)
                .or_default()
                .reservations
                .push(reservation.id);
            if owner != source {
                self.dependents
                    .entry(owner)
                    .or_default()
                    .reservations
                    .push(reservation.id);
            }
            if let Some(target) = reservation.key.target_cell()
                && target != owner
                && target != source
            {
                self.dependents
                    .entry(target)
                    .or_default()
                    .reservations
                    .push(reservation.id);
            }
        }
    }

    fn track_attachment(&mut self, source: CellId, target: CellId, reservation: u64) {
        if !self.batch.ids.is_empty() {
            self.dependents
                .entry(source)
                .or_default()
                .reservations
                .push(reservation);
            let incoming = self.dependents.entry(target).or_default();
            incoming.reservations.push(reservation);
            incoming.applicants.push(source);
        }
    }

    fn retire_genome(&mut self, sim: &mut Simulation, genome: GenomeId) {
        let count = self.living.get_mut(&genome).expect("indexed live genome");
        *count -= 1;
        if *count == 0 {
            let _ = sim.lineage.mark_extinct(genome);
        }
    }

    fn replace_genome(&mut self, sim: &mut Simulation, id: CellId, to: GenomeId) {
        #[cfg(test)]
        if self.immediate {
            let cell = sim.cells.get_mut(id).expect("live recipient");
            let from = std::mem::replace(&mut cell.genome, to);
            if !sim.cells.iter().any(|cell| cell.genome == from) {
                let _ = sim.lineage.mark_extinct(from);
            }
            return;
        }
        self.ensure_genome_counts(sim);
        let cell = sim.cells.get_mut(id).expect("live recipient");
        let from = std::mem::replace(&mut cell.genome, to);
        *self.living.entry(to).or_default() += 1;
        self.retire_genome(sim, from);
    }

    fn kill(
        &mut self,
        sim: &mut Simulation,
        id: CellId,
        cause: DeathCause,
    ) -> Result<(), SimError> {
        #[cfg(test)]
        if self.immediate {
            sim.kill_cell(id, cause)?;
            return Ok(());
        }
        if self.batch.ids.is_empty() {
            self.index_before_first_death(sim);
        }
        let genome = sim.cells.get(id).ok_or(SimError::MissingCell(id))?.genome;
        if sim
            .kill_cell_in_batch(id, cause, &mut self.batch)?
            .is_some()
        {
            // Preserve spatial swap-removal order across intervening MOVE.
            sim.world.remove_cell(id);
            if let Some(entries) = self.dependents.remove(&id) {
                // Reservation IDs are never reused. An applicant can, however,
                // already have replaced its pending request with a new target.
                sim.reservations.release_batch(&entries.reservations);
                for source in entries.applicants {
                    if sim
                        .pending_attach
                        .get(&source)
                        .is_some_and(|r| r.partner == id)
                    {
                        sim.pending_attach.remove(&source);
                    }
                }
            }
            self.retire_genome(sim, genome);
        }
        Ok(())
    }

    fn flush_components(&mut self, sim: &mut Simulation) -> Result<(), SimError> {
        let pending = &self.batch.ids[self.components_done..];
        if !pending.is_empty() {
            sim.components
                .try_remove_cells_in_order(pending, sim.tick)?;
            self.components_done = self.batch.ids.len();
        }
        Ok(())
    }

    fn finish(mut self, sim: &mut Simulation) -> Result<(), SimError> {
        self.flush_components(sim)?;
        sim.remove_dead_bodies(&self.batch.ids);
        Ok(())
    }
}

impl Simulation {
    /// Resolves a batch of canonical action envelopes deterministically.
    ///
    /// Envelopes are sorted by the v1 conflict order (`priority -> source
    /// CellId -> tick -> action_ordinal -> phase -> payload bytes`) and then
    /// applied through the reservation ledger. Used by all VM execution paths
    /// and exposed for deterministic resolution tests/trace tooling.
    pub fn resolve_action_envelopes(
        &mut self,
        envelopes: &[ActionEnvelope],
    ) -> Result<(), SimError> {
        // This entry point can run outside step(). Contacts and detachments
        // precede the single merge phase; no births occur in this batch.
        let bound = self.split_id_bound()?;
        if self.components.ensure_organism_capacity(bound).is_err()
            && envelopes.iter().any(|e| {
                matches!(
                    e.intent,
                    ActionIntent::Detach { .. }
                        | ActionIntent::Digest { .. }
                        | ActionIntent::Puncture { .. }
                )
            })
        {
            return Err(MorphogenesisError::OrganismIdExhausted.into());
        }
        for e in envelopes {
            self.careers.intent(e.source_cell, &e.intent);
        }
        self.resolve_action_batch(envelopes.to_vec())
    }
    pub(crate) fn resolve_action_batch(
        &mut self,
        mut envelopes: Vec<ActionEnvelope>,
    ) -> Result<(), SimError> {
        order_action_envelopes(&mut envelopes);
        self.resolve_ordered_actions(envelopes.iter())
    }

    pub(super) fn resolve_ordered_actions<'a>(
        &mut self,
        mut envelopes: impl Iterator<Item = &'a ActionEnvelope>,
    ) -> Result<(), SimError> {
        let mut deaths = ContactDeaths::default();
        let mut pulse = circulation::Pulse::default();
        let result = envelopes.try_for_each(|envelope| {
            if self.config.ruleset.uses_circulation()
                && let ActionIntent::Transfer {
                    substance,
                    amount,
                    target: crate::config::CIRCULATION_SELECTOR,
                } = envelope.intent
            {
                if !pulse.open(
                    envelope.source_cell,
                    substance,
                    amount,
                    envelope.action_ordinal,
                ) {
                    self.reject_mechanical_action();
                }
                return Ok(());
            }
            self.resolve_non_metabolic_envelope(envelope, &mut deaths)
        });
        // A later failure never rolls back an already committed death.
        deaths.finish(self)?;
        result?;
        pulse.resolve(self)?;
        self.resolve_attach_batch()
    }
    pub(super) fn reserve_action(
        &mut self,
        source_cell: CellId,
        action_ordinal: u16,
        requests: &[ReservationRequest],
    ) -> Option<Vec<u64>> {
        match self.reservations.reserve_batch(
            requests,
            self.tick,
            Phase::TICK,
            source_cell,
            action_ordinal,
        ) {
            Ok(ids) => Some(ids),
            Err(_) => {
                self.reject_mechanical_action();
                None
            }
        }
    }
    pub(super) fn available_cell_energy_raw(&self, cell_id: CellId) -> i64 {
        let raw = self
            .cells
            .get(cell_id)
            .map(|cell| i64::from(cell.energy_raw.max(0)))
            .unwrap_or(0);
        raw.saturating_sub(self.reservations.reserved_energy(cell_id))
    }
    fn resolve_non_metabolic_envelope(
        &mut self,
        envelope: &ActionEnvelope,
        deaths: &mut ContactDeaths,
    ) -> Result<(), SimError> {
        let cell_id = envelope.source_cell;
        let action_ordinal = envelope.action_ordinal;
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
                        self.careers.record(cell_id, |c| {
                            credit(&mut c.division_raw, start.copy_cost_raw)
                        });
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
                let mut ready = cell.is_ready_to_divide();
                if !ready {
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
                                ready = true;
                            }
                            Ok(_) | Err(_) => {
                                self.counters.action_rejected += 1;
                            }
                        }
                    } else {
                        self.counters.action_rejected += 1;
                    }
                }
                if ready && !self.divide_requests.contains(&cell_id) {
                    if self
                        .reservations
                        .ensure_division(cell_id, self.tick, action_ordinal)
                        .is_ok()
                    {
                        self.divide_requests.insert(cell_id);
                    } else {
                        self.reject_mechanical_action();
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
                self.handle_attach(cell_id, target, action_ordinal, deaths)?;
            }
            ActionIntent::Detach { target } => {
                self.handle_detach(cell_id, target, deaths)?;
            }
            ActionIntent::Transfer {
                substance,
                amount,
                target,
            } => {
                self.handle_transfer(cell_id, substance, amount, target, action_ordinal)?;
            }
            ActionIntent::Emit { channel, strength }
                if self.config.transmission.enabled
                    && channel == self.config.transmission.emit_channel =>
            {
                self.handle_transmission_emit(cell_id, strength)?;
            }
            ActionIntent::Emit { channel, strength }
                if self.config.ruleset.uses_ecology()
                    && channel == crate::config::TOXIN_EXCRETION_CHANNEL =>
            {
                self.handle_excrete_toxin(cell_id, strength, action_ordinal)?;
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
                self.handle_integrate(cell_id, locus, deaths)?;
            }
            ActionIntent::Absorb { .. }
            | ActionIntent::Synthesize { .. }
            | ActionIntent::Convert { .. } => {
                // Metabolic intents never enter the non-metabolic resolver.
                self.reject_mechanical_action();
            }
            ActionIntent::Digest { target, amount } if self.config.ruleset.uses_ecology() => {
                self.handle_contact(cell_id, target, Some(amount), action_ordinal, deaths)?;
            }
            ActionIntent::Puncture { target } if self.config.ruleset.uses_ecology() => {
                self.counters.puncture_attempts = self.counters.puncture_attempts.saturating_add(1);
                self.handle_contact(cell_id, target, None, action_ordinal, deaths)?;
            }
            ActionIntent::Reinforce { amount } if self.config.ruleset.uses_ecology() => {
                self.handle_reinforce(cell_id, amount, action_ordinal)?;
            }
            ActionIntent::Reinforce { .. }
            | ActionIntent::Digest { .. }
            | ActionIntent::Puncture { .. } => {
                // Legacy ruleset preserves inert attack/defense intents.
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
        vitagene_morphogenesis::heading_direction_index(heading_raw)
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
    fn selector_candidates_with_distance(
        &self,
        cell: &Cell,
        only_bonded: bool,
        exclude_bonded: bool,
    ) -> Vec<(i128, CellId)> {
        let radius = self.config.mechanics.partner_search_radius;
        let mut candidates = Vec::new();
        // The spatial index already computes exact minimum-image distances.
        // Requery it for each action: MOVE and deaths can change the ranking.
        self.world
            .any_cell_within_radius(cell.position, radius, Some(cell.id), |id, sq| {
                if self.cell_is_live(id)
                    && (!only_bonded || self.bonds.has_bond(cell.id, id))
                    && (!exclude_bonded || !self.bonds.has_bond(cell.id, id))
                {
                    candidates.push((sq, id));
                }
                false
            });
        #[cfg(test)]
        execution_plan_tests::pair_order(self, cell.id, &mut candidates);
        candidates.sort_unstable();
        candidates
    }

    /// Parsed partner-selector flags (lower 16 bits of the Q16.16 selector).
    fn partner_selector_flags(selector: i32) -> Option<(usize, u16)> {
        if selector < 0 {
            return None;
        }
        let raw = selector as u32;
        let rank = (raw >> 16) as usize;
        let flags = (raw & 0xFFFF) as u16;
        if flags & !0x0007 != 0 {
            return None;
        }
        let mode = flags & 0x0007;
        if mode > 4 {
            return None;
        }
        Some((rank, mode))
    }

    /// Resolves a Q16.16 selector into the deterministic candidate list.
    ///
    /// Upper 16 bits encode a non-negative rank into the filtered candidate
    /// list. Lower 16 bits encode flags: bits `[2:0]` select the mode (`0`
    /// any, `1` kin-only `r >= threshold`, `2` non-kin-only `r < threshold`,
    /// `3` closest kin, `4` most different by minimal `r` with `(distance,
    /// CellId)` tie-break); bits `[15:3]` must be zero. Negative selectors,
    /// reserved flag bits and unknown modes fail without panicking.
    pub(super) fn resolve_partner_selector(
        &self,
        cell_id: CellId,
        selector: i32,
        only_bonded: bool,
    ) -> Option<CellId> {
        self.resolve_partner_selector_excluding_bonds(cell_id, selector, only_bonded, false)
    }

    pub(super) fn resolve_partner_selector_excluding_bonds(
        &self,
        cell_id: CellId,
        selector: i32,
        only_bonded: bool,
        exclude_bonded: bool,
    ) -> Option<CellId> {
        let (rank, mode) = Self::partner_selector_flags(selector)?;
        let source = self.cells.get(cell_id)?;
        let candidates =
            self.selector_candidates_with_distance(source, only_bonded, exclude_bonded);
        if mode == 0 {
            return candidates.get(rank).map(|(_, id)| *id);
        }
        let threshold = self.config.mechanics.kin_relatedness_threshold_q16;
        let mut related_q16 = self.selector_relatedness(source);
        match mode {
            1 | 3 => {
                let kin = candidates
                    .into_iter()
                    .filter(|(_, id)| related_q16(*id) >= threshold);
                if mode == 3 {
                    kin.map(|(_, id)| id).next()
                } else {
                    kin.map(|(_, id)| id).nth(rank)
                }
            }
            2 => candidates
                .into_iter()
                .filter(|(_, id)| related_q16(*id) < threshold)
                .map(|(_, id)| id)
                .nth(rank),
            4 => candidates
                .into_iter()
                .map(|(dist_sq, id)| (related_q16(id), dist_sq, id))
                .min()
                .map(|(_, _, id)| id),
            _ => None,
        }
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
        let target = if self.config.ruleset.uses_straits() {
            straits::travel(&self.world, from, offset)
        } else if self.config.ruleset.uses_v3_mechanics() {
            self.world.offset_position(from, offset)
        } else {
            self.world.normalize_position(from.saturating_add(offset))
        };
        if !self.spend_action_energy(cell_id, cost_raw)? {
            self.reject_mechanical_action();
            return Ok(());
        }
        self.world
            .move_cell(cell_id, target)
            .map_err(|error| SimError::World(WorldError::Spatial(error)))?;
        if self.config.ruleset.senses_obstacles() {
            let attempted = self.world.offset_position(from, offset);
            let mask = straits::obstruction(&self.world, offset, attempted, target);
            straits::record_obstruction(&mut self.obstructions, cell_id, mask);
        }
        if let Some(cell) = self.cells.get_mut(cell_id) {
            cell.position = target;
            cell.velocity = old_velocity;
        }
        self.sync_body_position(cell_id, target);
        self.careers
            .record(cell_id, |c| credit(&mut c.movement_raw, cost_raw));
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
        self.careers
            .record(cell_id, |c| credit(&mut c.movement_raw, cost_raw));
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
        self.careers
            .record(cell_id, |c| credit(&mut c.movement_raw, cost_raw));
        self.counters.thrusts = self.counters.thrusts.saturating_add(1);
        self.counters.thrust_energy_spent_raw = self
            .counters
            .thrust_energy_spent_raw
            .saturating_add(cost_raw);
        Ok(())
    }

    pub(super) fn release_attachment_reservation(&mut self, source: CellId, target: CellId) {
        let key = ReservationKey::Attachment { source, target };
        self.reservations.release_keys(&[key]);
    }

    fn attachment_keys(a: CellId, b: CellId) -> [ReservationKey; 2] {
        [
            ReservationKey::Attachment {
                source: a,
                target: b,
            },
            ReservationKey::Attachment {
                source: b,
                target: a,
            },
        ]
    }

    pub(super) fn settle_attachment_reservations_for_pair(
        &mut self,
        cell_a: CellId,
        cell_b: CellId,
    ) -> usize {
        self.reservations
            .settle_keys(&Self::attachment_keys(cell_a, cell_b))
    }
    pub(super) fn release_attachment_reservations_for_pair(
        &mut self,
        cell_a: CellId,
        cell_b: CellId,
    ) -> usize {
        self.reservations
            .release_keys(&Self::attachment_keys(cell_a, cell_b))
    }
    fn handle_attach(
        &mut self,
        cell_id: CellId,
        target: i32,
        action_ordinal: u16,
        deaths: &mut ContactDeaths,
    ) -> Result<(), SimError> {
        if !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let partner = self.resolve_partner_selector_excluding_bonds(
            cell_id,
            target,
            false,
            self.config.ruleset.uses_ecology(),
        );
        let Some(partner) = partner else {
            self.reject_mechanical_action();
            return Ok(());
        };
        let threshold = self.config.mechanics.attach_min_surface_similarity_raw;
        if !self.surface_compatibility_allows(
            cell_id,
            partner,
            CompatibilityAction::Attach,
            threshold,
        ) {
            return Ok(());
        }
        if let Some(old) = self.pending_attach.remove(&cell_id) {
            self.release_attachment_reservation(old.cell, old.partner);
        }
        let request = ReservationRequest::new(
            ReservationKey::Attachment {
                source: cell_id,
                target: partner,
            },
            1,
        );
        let Some(ids) = self.reserve_action(cell_id, action_ordinal, &[request]) else {
            return Ok(());
        };
        deaths.track_attachment(cell_id, partner, ids[0]);
        let tick = self.tick;
        self.pending_attach
            .insert(cell_id, AttachRequest::new(cell_id, partner, tick));
        self.counters.attach_requests = self.counters.attach_requests.saturating_add(1);
        Ok(())
    }

    pub(super) fn clear_bond_slots_for(&mut self, cell_a: CellId, cell_b: CellId, bond_id: BondId) {
        let _ = self.transmission_junctions.remove(&bond_id);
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

    fn handle_detach(
        &mut self,
        cell_id: CellId,
        target: i32,
        deaths: &mut ContactDeaths,
    ) -> Result<(), SimError> {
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
        deaths.flush_components(self)?;
        self.components.remove_bond(event.cell_a, event.cell_b);
        self.components.try_resolve_removals(self.tick)?;
        self.counters.detaches = self.counters.detaches.saturating_add(1);
        Ok(())
    }

    pub(super) fn handle_transfer(
        &mut self,
        cell_id: CellId,
        substance: u8,
        amount: i32,
        target: i32,
        action_ordinal: u16,
    ) -> Result<(), SimError> {
        if amount <= 0 || !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let Some(resource) = ResourceKind::from_channel(substance) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        let recipient = if target == crate::config::SUPPLY_SELECTOR
            && self.config.ruleset.uses_wound_closure()
        {
            self.supply_partner(cell_id, resource, amount)
        } else {
            self.resolve_partner_selector(cell_id, target, true)
        };
        let Some(partner) = recipient else {
            self.reject_mechanical_action();
            return Ok(());
        };
        self.transfer_matter(cell_id, partner, resource, amount, action_ordinal)
            .map(|_| ())
    }

    pub(super) fn transfer_matter(
        &mut self,
        cell_id: CellId,
        partner: CellId,
        resource: ResourceKind,
        amount: i32,
        action_ordinal: u16,
    ) -> Result<bool, SimError> {
        if !self.cell_is_live(partner) {
            self.reject_mechanical_action();
            return Ok(false);
        }
        let amount_raw = i64::from(amount);
        let channel = resource.channel();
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
        let available = if self.config.ruleset.uses_ecology() {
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
        let reserved_debit = self.reservations.reserved_pool_debit(cell_id, channel);
        let reserved_credit = self.reservations.reserved_pool_credit(partner, channel);
        if i64::from(available).saturating_sub(reserved_debit) < amount_raw
            || i64::from(target_pool)
                .saturating_add(reserved_credit)
                .saturating_add(amount_raw)
                > capacity
        {
            self.reject_mechanical_action();
            return Ok(false);
        }
        let cost_raw = i64::from(self.config.mechanics.transfer_cost_raw);
        if self.available_cell_energy_raw(cell_id) < cost_raw {
            self.reject_mechanical_action();
            return Ok(false);
        }
        let requests = [
            ReservationRequest::new(ReservationKey::EnergyDebit(cell_id), cost_raw),
            ReservationRequest::new(
                ReservationKey::PoolDebit {
                    cell: cell_id,
                    channel,
                },
                amount_raw,
            ),
            ReservationRequest::new(
                ReservationKey::PoolCredit {
                    cell: partner,
                    channel,
                },
                amount_raw,
            ),
        ];
        let Some(ids) = self.reserve_action(cell_id, action_ordinal, &requests) else {
            return Ok(false);
        };
        let spent = match self.spend_action_energy(cell_id, cost_raw) {
            Ok(spent) => spent,
            Err(error) => {
                self.reservations.release_batch(&ids);
                return Err(error);
            }
        };
        if !spent {
            self.reservations.release_batch(&ids);
            self.reject_mechanical_action();
            return Ok(false);
        }
        if let Some(source) = self.cells.get_mut(cell_id) {
            set_cell_pool_raw(source, resource, source_pool - amount);
        }
        if let Some(destination) = self.cells.get_mut(partner) {
            set_cell_pool_raw(destination, resource, target_pool + amount);
        }
        self.reservations.settle_batch(&ids);
        self.record_transfer(cell_id, partner, channel, amount_raw, cost_raw);
        Ok(true)
    }

    pub(super) fn record_transfer(
        &mut self,
        cell_id: CellId,
        partner: CellId,
        channel: u8,
        amount_raw: i64,
        cost_raw: i64,
    ) {
        self.activity.entry(cell_id).or_default().transfer = self.tick.get();
        self.careers.record(cell_id, |c| {
            credit(&mut c.transfers, 1);
            credit(&mut c.actions_raw, cost_raw);
            if channel != vitagene_protocol::sim::SIM_TRANSFER_ENERGY {
                credit(&mut c.transferred_raw, amount_raw);
            }
        });
        if channel != vitagene_protocol::sim::SIM_TRANSFER_ENERGY {
            self.careers
                .record(partner, |c| credit(&mut c.received_raw, amount_raw));
        }
        self.counters.transfers = self.counters.transfers.saturating_add(1);
        self.counters.transfer_energy_spent_raw = self
            .counters
            .transfer_energy_spent_raw
            .saturating_add(cost_raw);
        self.tick_capture.transfers.push(crate::CapturedTransfer {
            tick: self.tick.get(),
            source: cell_id,
            target: partner,
            bond_id: self.bonds.bond_between(cell_id, partner).map(|id| id.raw()),
            substance: channel,
            amount_raw: u64::try_from(amount_raw).unwrap_or(0),
        });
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
        if self
            .tissue
            .get(&cell_id)
            .is_some_and(|t| t.impact_until > self.tick.get())
        {
            self.activity.entry(cell_id).or_default().alarm = self.tick.get();
        }
        self.careers.record(cell_id, |c| {
            credit(&mut c.signals, 1);
            credit(&mut c.actions_raw, cost_raw)
        });
        self.counters.emits = self.counters.emits.saturating_add(1);
        self.counters.emit_energy_spent_raw =
            self.counters.emit_energy_spent_raw.saturating_add(cost_raw);
        self.tick_capture
            .signal_emits
            .push(crate::CapturedSignalEmit {
                tick: self.tick.get(),
                cell_id,
                channel,
                strength_raw: clamped,
            });
        Ok(())
    }

    /// Moves toxin `X` from a live cell into the local Toxins field cell and
    /// charges the configured energy cost to heat. Mass is preserved exactly:
    /// the same `X` resource changes bucket (cell -> field), so the global
    /// weighted-matter potential is unchanged.
    pub(super) fn handle_excrete_toxin(
        &mut self,
        cell_id: CellId,
        strength: i32,
        action_ordinal: u16,
    ) -> Result<(), SimError> {
        if strength <= 0 || !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let Some(cell) = self.cells.get(cell_id) else {
            self.reject_mechanical_action();
            return Ok(());
        };
        let reserved_x = self
            .reservations
            .reserved_pool_debit(cell_id, ResourceKind::Toxin.channel());
        let available = i64::from(cell.x_raw.max(0)).saturating_sub(reserved_x);
        if available <= 0 {
            self.reject_mechanical_action();
            return Ok(());
        }
        let available = i32::try_from(available).unwrap_or(i32::MAX);
        let combat = self.config.combat;
        let requested = strength.min(combat.toxin_excretion_max_raw.max(0));
        let actual = requested.min(available);
        if actual <= 0 {
            self.reject_mechanical_action();
            return Ok(());
        }
        let pos = cell.position;
        let (fx, fy, _) = field_cell_coords(&self.world, pos);
        let current = i64::from(self.world.get_field(FieldChannel::Toxins, fx, fy).raw());
        if current.saturating_add(i64::from(actual)) > i64::from(i32::MAX) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let cost_raw = proportional_energy_cost_raw(
            combat.toxin_excretion_base_cost_raw,
            combat.toxin_excretion_per_q_cost_raw,
            actual,
        );
        if self.available_cell_energy_raw(cell_id) < cost_raw {
            self.reject_mechanical_action();
            return Ok(());
        }
        let requests = [
            ReservationRequest::new(ReservationKey::EnergyDebit(cell_id), cost_raw),
            ReservationRequest::new(
                ReservationKey::PoolDebit {
                    cell: cell_id,
                    channel: ResourceKind::Toxin.channel(),
                },
                i64::from(actual),
            ),
        ];
        let Some(ids) = self.reserve_action(cell_id, action_ordinal, &requests) else {
            return Ok(());
        };
        let spent = match self.spend_action_energy(cell_id, cost_raw) {
            Ok(spent) => spent,
            Err(error) => {
                self.reservations.release_batch(&ids);
                return Err(error);
            }
        };
        if !spent {
            self.reservations.release_batch(&ids);
            self.reject_mechanical_action();
            return Ok(());
        }
        if let Some(cell) = self.cells.get_mut(cell_id) {
            cell.x_raw -= actual;
        }
        self.add_field_raw(FieldChannel::Toxins, fx, fy, i64::from(actual))?;
        self.reservations.settle_batch(&ids);
        self.careers.record(cell_id, |c| {
            credit(&mut c.lost_raw, actual);
            credit(&mut c.actions_raw, cost_raw)
        });
        self.counters.toxin_excretions = self.counters.toxin_excretions.saturating_add(1);
        self.activity.entry(cell_id).or_default().toxin_release = self.tick.get();
        self.counters.toxin_excreted_raw = self
            .counters
            .toxin_excreted_raw
            .saturating_add(i64::from(actual));
        self.counters.toxin_excretion_energy_spent_raw = self
            .counters
            .toxin_excretion_energy_spent_raw
            .saturating_add(cost_raw);
        self.tick_capture.excretions.push(crate::CapturedExcretion {
            cell_id,
            amount_raw: actual,
            energy_spent_raw: cost_raw,
        });
        Ok(())
    }

    /// `REINFORCE`: pay energy into bounded, time-limited membrane protection.
    /// Protection stacks up to `reinforce_max_amount_raw` and refreshes the
    /// expiry to `tick + reinforce_duration_ticks`.
    pub(super) fn handle_reinforce(
        &mut self,
        cell_id: CellId,
        amount: i32,
        action_ordinal: u16,
    ) -> Result<(), SimError> {
        let combat = self.config.combat;
        if amount <= 0 || !self.cell_is_live(cell_id) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let granted = amount.min(combat.reinforce_max_amount_raw.max(0));
        if granted <= 0 {
            self.reject_mechanical_action();
            return Ok(());
        }
        let cost_raw = proportional_energy_cost_raw(
            combat.reinforce_base_cost_raw,
            combat.reinforce_per_amount_cost_raw,
            granted,
        );
        if self.available_cell_energy_raw(cell_id) < cost_raw {
            self.reject_mechanical_action();
            return Ok(());
        }
        let requests = [
            ReservationRequest::new(ReservationKey::EnergyDebit(cell_id), cost_raw),
            ReservationRequest::new(ReservationKey::ContactDefense(cell_id), i64::from(granted)),
        ];
        let Some(ids) = self.reserve_action(cell_id, action_ordinal, &requests) else {
            return Ok(());
        };
        let spent = match self.spend_action_energy(cell_id, cost_raw) {
            Ok(spent) => spent,
            Err(error) => {
                self.reservations.release_batch(&ids);
                return Err(error);
            }
        };
        if !spent {
            self.reservations.release_batch(&ids);
            self.reject_mechanical_action();
            return Ok(());
        }
        let tick = self.tick;
        let existing = self
            .reinforcements
            .get(&cell_id)
            .filter(|entry| tick < entry.expires_tick)
            .map_or(0, |entry| entry.amount_raw.max(0));
        let total = existing
            .saturating_add(granted)
            .min(combat.reinforce_max_amount_raw.max(0));
        let expires_tick = Tick::new(tick.get().saturating_add(combat.reinforce_duration_ticks));
        self.reinforcements.insert(
            cell_id,
            Reinforcement {
                amount_raw: total,
                expires_tick,
            },
        );
        self.reservations.settle_batch(&ids);
        self.careers
            .record(cell_id, |c| credit(&mut c.reinforce_raw, cost_raw));
        self.counters.reinforces = self.counters.reinforces.saturating_add(1);
        self.activity.entry(cell_id).or_default().reinforced = self.tick.get();
        self.counters.reinforce_energy_spent_raw = self
            .counters
            .reinforce_energy_spent_raw
            .saturating_add(cost_raw);
        self.tick_capture
            .reinforcements
            .push(crate::CapturedReinforcement {
                cell_id,
                granted_raw: granted,
                total_raw: total,
                expires_tick: expires_tick.get(),
                energy_spent_raw: cost_raw,
            });
        Ok(())
    }

    /// Applies incoming damage through wall protection/absorption and active
    /// `REINFORCE` protection (ADR-0013 §3.4) without pigment multipliers.
    /// Returns `(applied_raw, mitigated_raw)`, where `applied_raw` is cell
    /// damage bounded by the remaining membrane integrity (matching
    /// `Cell::apply_damage`) and `mitigated_raw` is damage absorbed by
    /// `REINFORCE`.
    pub(super) fn apply_mitigated_damage(
        &mut self,
        cell_id: CellId,
        requested_raw: i32,
        damage_kind: crate::DamageKind,
    ) -> Result<(i32, i32), SimError> {
        self.apply_damage_chain(cell_id, requested_raw, true, 0, 0, Some(damage_kind))
    }

    /// Shared incoming-damage chain:
    ///
    /// 1. saturating wall protection `D_after_wall` (when `wall_protection`),
    /// 2. `dark` pigment protection residual,
    /// 3. `cool` pigment protection residual,
    /// 4. wall-integrity absorption (first `envelope_integrity_q16`, then the
    ///    cell; skipped for light-driven photodamage),
    /// 5. active `REINFORCE` mitigation (counted in `mitigated_raw`),
    /// 6. `Cell::apply_damage` on the remainder.
    ///
    /// With zero pigments and `wall_protection = true` this is byte-for-byte
    /// the VIT-87/VIT-107 damage path. Returns `(applied_raw, mitigated_raw)`.
    ///
    /// When `capture_kind` is `Some`, the observable per-layer stages are
    /// appended to `tick_capture.damage` for a live target. Contact call sites
    /// pass `None` because contact damage is already captured once via
    /// `CapturedContact`; `CapturedDamage` is not a second source for it.
    pub(crate) fn apply_damage_chain(
        &mut self,
        cell_id: CellId,
        requested_raw: i32,
        wall_protection: bool,
        dark_q16: i32,
        cool_q16: i32,
        capture_kind: Option<crate::DamageKind>,
    ) -> Result<(i32, i32), SimError> {
        if requested_raw <= 0 {
            return Ok((0, 0));
        }
        let tick = self.tick;
        let phenotype = self.config.phenotype;
        let mut remaining = requested_raw;
        let mut envelope_mitigated = 0i32;
        let mut pigment_mitigated = 0i32;
        let mut live_target = false;
        if let Some(cell) = self.cells.get_mut(cell_id)
            && cell.is_alive()
        {
            live_target = true;
            let after_wall_protection = if wall_protection {
                let effective = cell.effective_envelope_q16();
                phenotype.protection_residual_raw(i64::from(remaining), effective)
            } else {
                i64::from(remaining)
            };
            let mut residual = after_wall_protection;
            if dark_q16 > 0 {
                residual = phenotype.dark_protection_residual_raw(residual, dark_q16);
            }
            if cool_q16 > 0 {
                residual = phenotype.cool_protection_residual_raw(residual, cool_q16);
            }
            let residual = residual.clamp(0, i64::from(remaining)) as i32;
            let after_wall_protection = after_wall_protection.clamp(0, i64::from(remaining)) as i32;
            pigment_mitigated = after_wall_protection.saturating_sub(residual);
            let mut envelope_absorbed = 0i32;
            if wall_protection
                && cell.envelope_q16 > 0
                && cell.envelope_integrity_q16 > 0
                && residual > 0
            {
                let integrity = cell.envelope_integrity_q16.clamp(0, Q16_ONE_RAW);
                let absorbed = residual.min(integrity);
                cell.envelope_integrity_q16 = integrity - absorbed;
                remaining = residual - absorbed;
                envelope_absorbed = absorbed;
            } else {
                remaining = residual;
            }
            envelope_mitigated = requested_raw
                .saturating_sub(after_wall_protection)
                .saturating_add(envelope_absorbed);
        }
        let wall_mitigated = requested_raw - remaining;
        let mut mitigated = 0i32;
        if let Some(entry) = self.reinforcements.get_mut(&cell_id)
            && tick < entry.expires_tick
            && entry.amount_raw > 0
        {
            mitigated = remaining.min(entry.amount_raw);
            entry.amount_raw -= mitigated;
        }
        if self
            .reinforcements
            .get(&cell_id)
            .is_some_and(|entry| entry.amount_raw <= 0 || tick >= entry.expires_tick)
        {
            self.reinforcements.remove(&cell_id);
        }
        if mitigated > 0 {
            self.counters.damage_mitigated_raw = self
                .counters
                .damage_mitigated_raw
                .saturating_add(i64::from(mitigated));
        }
        let remaining = remaining - mitigated;
        let applied = if remaining > 0 {
            match self.cells.get_mut(cell_id) {
                Some(cell) if cell.is_alive() => cell.apply_damage(remaining)?,
                _ => 0,
            }
        } else {
            0
        };
        if live_target && let Some(kind) = capture_kind {
            self.tick_capture.damage.push(crate::CapturedDamage {
                tick: self.tick.get(),
                cell_id,
                kind,
                requested_raw,
                envelope_mitigated_raw: envelope_mitigated,
                pigment_mitigated_raw: pigment_mitigated,
                reinforcement_mitigated_raw: mitigated,
                applied_raw: applied,
            });
        }
        self.careers.record(cell_id, |c| {
            credit(&mut c.damage_taken_raw, applied);
            credit(&mut c.mitigated_raw, wall_mitigated + mitigated);
        });
        Ok((applied, mitigated))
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
        // REPAIR restores wall integrity first, then cell damage (ADR-0013
        // §3.6); cost uses the existing combined per-unit rate.
        let integrity = cell.envelope_integrity_q16.clamp(0, Q16_ONE_RAW);
        let envelope_actual = amount.min(Q16_ONE_RAW - integrity);
        let remaining = amount - envelope_actual;
        let cell_actual = remaining.min(cell.damage_raw.max(0));
        let total_actual = envelope_actual + cell_actual;
        if total_actual <= 0 {
            self.reject_mechanical_action();
            return Ok(());
        }
        let cost_raw = self.config.cell.repair_cost_raw(total_actual);
        if cost_raw <= 0 || cost_raw > i64::from(i32::MAX) {
            self.reject_mechanical_action();
            return Ok(());
        }
        if i64::from(cell.energy_raw) < cost_raw {
            self.reject_mechanical_action();
            return Ok(());
        }
        let outcome =
            match self.cells.get_mut(cell_id).map(|cell| {
                cell.repair_with_envelope(envelope_actual, cell_actual, cost_raw as i32)
            }) {
                Some(Ok(outcome)) => outcome,
                _ => {
                    self.reject_mechanical_action();
                    return Ok(());
                }
            };
        self.heat_raw = self
            .heat_raw
            .checked_add(cost_raw)
            .ok_or(SimError::Overflow("heat"))?;
        self.careers.record(cell_id, |c| {
            credit(&mut c.repairs, 1);
            credit(&mut c.repair_raw, outcome.energy_paid_raw);
            credit(
                &mut c.healed_raw,
                outcome.cell_repaired_raw + outcome.envelope_repaired_raw,
            );
        });
        self.counters.repairs = self.counters.repairs.saturating_add(1);
        self.counters.repair_energy_spent_raw = self
            .counters
            .repair_energy_spent_raw
            .saturating_add(i64::from(outcome.energy_paid_raw));
        if outcome.envelope_repaired_raw > 0 {
            let envelope_cost = cost_raw.min(
                self.config
                    .cell
                    .repair_cost_raw(outcome.envelope_repaired_raw),
            );
            self.counters.envelope_repair_energy_spent_raw = self
                .counters
                .envelope_repair_energy_spent_raw
                .saturating_add(envelope_cost);
        }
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
    fn handle_contact(
        &mut self,
        id: CellId,
        selector: i32,
        dose: Option<i32>,
        action_ordinal: u16,
        deaths: &mut ContactDeaths,
    ) -> Result<(), SimError> {
        let combat = self.config.combat;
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
        if !target.is_alive() || !self.in_contact(source, target) {
            self.reject_mechanical_action();
            return Ok(());
        }
        let digest = dose.is_some();
        let target_position = target.position;
        // DIGEST carries an enzymatic/oxidative component reduced by the
        // target's active `cool` pigment; PUNCTURE is physical and ignores
        // pigment multipliers (ADR-0013 §5).
        let target_cool_q16 = if digest {
            self.active_pigments_for_cell(partner)?.cool_q16
        } else {
            0
        };
        let target_energy_available = i64::from(target.energy_raw.max(0))
            .saturating_sub(self.reservations.reserved_energy(partner));
        let (cost, damage, f, b, m, energy) = if let Some(raw) = dose {
            let amount = raw.min(combat.digest_max_dose_raw.max(1)).max(0);
            let scaled = |rate: i32| -> i32 {
                let value = i64::from(rate).saturating_mul(i64::from(amount)) / Q_RAW;
                value.clamp(0, i64::from(i32::MAX)) as i32
            };
            let room = |pool: ResourceKind| {
                let cap = self
                    .config
                    .metabolism
                    .capacity_raw(pool)
                    .clamp(0, i64::from(i32::MAX)) as i32;
                let credit = self
                    .reservations
                    .reserved_pool_credit(id, pool.channel())
                    .min(i64::from(i32::MAX)) as i32;
                cap.saturating_sub(cell_pool_raw(source, pool))
                    .saturating_sub(credit)
                    .max(0)
            };
            let available = |pool: ResourceKind, stock: i32| {
                let reserved = self
                    .reservations
                    .reserved_pool_debit(partner, pool.channel())
                    .min(i64::from(i32::MAX)) as i32;
                stock.saturating_sub(reserved).max(0)
            };
            let biomass_requested = i32::try_from(
                i64::from(amount).saturating_mul(i64::from(combat.digest_biomass_ratio)),
            )
            .unwrap_or(i32::MAX);
            // Only fuel actually delivered replaces biomass in the bite (ADR-0034).
            let f = if self.config.ruleset.uses_gas_cycle() {
                amount
                    .min(biomass_requested)
                    .min(available(ResourceKind::Fuel, target.f_raw))
                    .min(room(ResourceKind::Fuel))
            } else {
                0
            };
            let b = (biomass_requested - f)
                .min(available(ResourceKind::Biomass, target.free_biomass_raw()))
                .min(room(ResourceKind::Biomass));
            let m = amount
                .min(available(
                    ResourceKind::Membrane,
                    target.free_membrane_raw(),
                ))
                .min(room(ResourceKind::Membrane));
            let capacity = self
                .config
                .metabolism
                .max_energy_raw
                .min(i64::from(i32::MAX)) as i32;
            let energy = scaled(combat.digest_energy_raw)
                .min(i32::try_from(target_energy_available.max(0)).unwrap_or(i32::MAX))
                .min(capacity.saturating_sub(source.energy_raw).max(0));
            (
                combat.digest_cost_raw,
                scaled(combat.digest_damage_raw).max(1),
                f,
                b,
                m,
                energy,
            )
        } else {
            (
                combat.puncture_cost_raw,
                combat.puncture_damage_raw,
                0,
                0,
                0,
                0,
            )
        };
        let source_energy_available = i64::from(source.energy_raw.max(0))
            .saturating_sub(self.reservations.reserved_energy(id));
        let shield = self.plan_membrane(id, target, damage);
        let blocked: i32 = shield.iter().map(|(_, amount)| amount).sum();
        let passed = damage - blocked;
        let through = |v: i32| {
            if blocked == 0 {
                v
            } else {
                (i64::from(v) * i64::from(passed) / i64::from(damage)) as i32
            }
        };
        let (energy, f, b, m) = (through(energy), through(f), through(b), through(m));
        let (action, threshold) = if digest {
            (
                CompatibilityAction::Digest,
                combat.digest_min_surface_similarity_raw,
            )
        } else {
            (
                CompatibilityAction::Puncture,
                combat.puncture_min_surface_similarity_raw,
            )
        };
        if !self.surface_compatibility_allows(id, partner, action, threshold) {
            return Ok(());
        }
        if source_energy_available < cost {
            self.reject_mechanical_action();
            return Ok(());
        }
        let mut requests = Vec::with_capacity(5 + usize::from(f > 0));
        requests.push(ReservationRequest::new(
            ReservationKey::EnergyDebit(id),
            cost,
        ));
        requests.push(ReservationRequest::new(
            ReservationKey::ContactAttack {
                source: id,
                target: partner,
            },
            i64::from(damage),
        ));
        if energy > 0 {
            requests.push(ReservationRequest::new(
                ReservationKey::EnergyDebit(partner),
                i64::from(energy),
            ));
        }
        for (pool, amount) in [
            (ResourceKind::Fuel, f),
            (ResourceKind::Biomass, b),
            (ResourceKind::Membrane, m),
        ] {
            if amount > 0 {
                requests.push(ReservationRequest::new(
                    ReservationKey::PoolDebit {
                        cell: partner,
                        channel: pool.channel(),
                    },
                    i64::from(amount),
                ));
            }
        }
        let Some(ids) = self.reserve_action(id, action_ordinal, &requests) else {
            return Ok(());
        };
        let spent = match self.spend_action_energy(id, cost) {
            Ok(spent) => spent,
            Err(error) => {
                self.reservations.release_batch(&ids);
                return Err(error);
            }
        };
        if !spent {
            self.reservations.release_batch(&ids);
            self.reject_mechanical_action();
            return Ok(());
        }
        self.commit_impact(partner, &shield);
        let lost = if energy > 0 {
            // Positive operands: ceil without adding two i32 inputs.
            1 + (energy - 1) / combat.digest_heat_divisor
        } else {
            0
        };
        if let Some(target) = self.cells.get_mut(partner) {
            target.f_raw -= f;
            target.b_raw -= b;
            target.m_raw -= m;
            target.energy_raw -= energy;
        }
        // Contact damage is captured once via `CapturedContact`; do not
        // duplicate it in `CapturedDamage`.
        let (damage_raw, mitigated_raw) =
            match self.apply_damage_chain(partner, passed, true, 0, target_cool_q16, None) {
                Ok(result) => result,
                Err(error) => {
                    self.reservations.release_batch(&ids);
                    return Err(error);
                }
            };
        let cause = match self.cells.get(partner) {
            Some(target) if target.is_alive() => {
                if target.membrane_integrity_raw <= 0 {
                    Some(DeathCause::MembraneRuptured)
                } else if target.damage_raw >= self.config.cell.max_damage_raw.max(1) {
                    Some(DeathCause::DamageLimitExceeded)
                } else {
                    None
                }
            }
            _ => None,
        };
        let source = self.cells.get_mut(id).ok_or(SimError::MissingCell(id))?;
        source.f_raw += f;
        source.b_raw += b;
        source.m_raw += m;
        source.energy_raw += energy - lost;
        let matter = i64::from(f) + i64::from(b) + i64::from(m);
        let fed = energy > lost || matter > 0;
        self.careers.record(id, |c| {
            credit(&mut c.actions_raw, cost);
            if damage_raw > 0 || fed {
                credit(&mut c.attacks, 1)
            }
            credit(&mut c.damage_dealt_raw, damage_raw);
            credit(&mut c.prey_energy_raw, energy - lost);
            credit(&mut c.absorbed_raw, matter);
        });
        self.careers.record(partner, |c| {
            credit(&mut c.energy_lost_raw, energy);
            credit(&mut c.lost_raw, matter);
        });
        self.heat_raw = self
            .heat_raw
            .checked_add(i64::from(lost))
            .ok_or(SimError::Overflow("heat"))?;
        let activity = self.activity.entry(id).or_default();
        activity.strike = self.tick.get();
        if fed {
            activity.feeding = self.tick.get();
        }
        self.reservations.settle_batch(&ids);
        if digest {
            if self.config.ruleset.uses_gas_cycle() {
                let (x, y, _) = field_cell_coords(&self.world, target_position);
                self.gas_activity.record_bite(
                    id,
                    partner,
                    i64::from(f),
                    i64::from(b),
                    i64::from(m),
                    (x, y),
                );
            }
            self.counters.digests = self.counters.digests.saturating_add(1);
            self.counters.digest_energy_spent_raw =
                self.counters.digest_energy_spent_raw.saturating_add(cost);
            self.counters.digest_damage_applied_raw = self
                .counters
                .digest_damage_applied_raw
                .saturating_add(i64::from(damage_raw));
        } else {
            self.counters.punctures = self.counters.punctures.saturating_add(1);
            self.counters.puncture_energy_spent_raw =
                self.counters.puncture_energy_spent_raw.saturating_add(cost);
            self.counters.puncture_damage_applied_raw = self
                .counters
                .puncture_damage_applied_raw
                .saturating_add(i64::from(damage_raw));
        }
        self.tick_capture.contacts.push(crate::CapturedContact {
            source: id,
            target: partner,
            digest,
            damage_raw,
            mitigated_raw: mitigated_raw + blocked,
            energy_received_raw: energy - lost,
            biomass_raw: b,
            membrane_raw: m,
            ruptured: cause.is_some(),
        });
        if let Some(cause) = cause {
            deaths.kill(self, partner, cause)?;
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
        let (target_alive, in_contact, donor_genome) = {
            let (Some(source), Some(target)) = (self.cells.get(cell_id), self.cells.get(partner))
            else {
                self.reject_mechanical_action();
                self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
                return Ok(());
            };
            (
                target.is_alive(),
                self.in_contact(source, target),
                target.genome,
            )
        };
        if !target_alive || partner == cell_id {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        if !in_contact {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        let threshold = self.config.mechanics.exchange_min_surface_similarity_raw;
        if !self.surface_compatibility_allows(
            cell_id,
            partner,
            CompatibilityAction::Exchange,
            threshold,
        ) {
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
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
        self.careers.record(cell_id, |c| {
            credit(&mut c.hgt_exchanges, 1);
            credit(&mut c.actions_raw, cost_raw)
        });
        self.counters.hgt_exchanges = self.counters.hgt_exchanges.saturating_add(1);
        self.counters.hgt_energy_spent_raw =
            self.counters.hgt_energy_spent_raw.saturating_add(cost_raw);
        Ok(())
    }

    fn accept_gene_transfer(
        &mut self,
        deaths: &mut ContactDeaths,
        cell_id: CellId,
        genome_id: GenomeId,
        recipient_indices: Option<Vec<Option<usize>>>,
    ) {
        deaths.replace_genome(self, cell_id, genome_id);
        if let Some(indices) = recipient_indices {
            let mask = &mut self
                .vm_states
                .entry(cell_id)
                .or_insert_with(|| VmState::new(0))
                .epigenome;
            mask.active = indices
                .iter()
                .map(|source| source.is_none_or(|old| mask.effective_active(old)))
                .collect();
            let _ = self.lineage.mark_extant(genome_id);
        }
        self.pending_hgt.remove(&cell_id);
        self.observe_genome(cell_id, genome_id);
    }

    fn handle_integrate(
        &mut self,
        cell_id: CellId,
        locus: u16,
        deaths: &mut ContactDeaths,
    ) -> Result<(), SimError> {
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
        let crossover_conjugation = self.config.conjugation.enabled
            && recipient.effective_mutator_locus().crossover_weight > 0
            && donor.effective_mutator_locus().crossover_weight > 0;
        if crossover_conjugation {
            let integrate_cost_raw = i64::from(self.config.mechanics.hgt_integrate_cost_raw);
            let crossover_cost_raw = i64::from(self.config.conjugation.crossover_cost_raw);
            let total_cost_raw = integrate_cost_raw
                .checked_add(crossover_cost_raw)
                .ok_or(SimError::Overflow("conjugation cost"))?;
            let can_pay = self.cells.get(cell_id).is_some_and(|cell| {
                cell.is_alive() && i64::from(cell.energy_raw) >= total_cost_raw
            });
            if !can_pay {
                self.reject_mechanical_action();
                self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
                return Ok(());
            }
            let (recombined, origins) = if self.config.ruleset.uses_v3_mechanics() {
                let mut rng = vitagene_genome::FnRng(|| self.rng_mutation.next_u64());
                let Some(change) = recipient.checked_crossover(&donor, &mut rng) else {
                    self.reject_mechanical_action();
                    self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
                    return Ok(());
                };
                (change.genome, Some(change.recipient_indices))
            } else {
                (
                    recombine_genomes_with_crossover(&recipient, &donor, &mut self.rng_mutation),
                    None,
                )
            };
            // A typed lineage record cannot repeat a parent genome. Keep
            // the existing split draws for rejected crossover attempts.
            if recipient_id == pending.donor_genome
                || recombined == recipient
                || recombined == donor
                || recombined.validate().is_err()
            {
                self.reject_mechanical_action();
                self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
                return Ok(());
            }
            if !self.spend_action_energy(cell_id, total_cost_raw)? {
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
            self.lineage.add_mutation(
                new_genome_id,
                &[recipient_id, pending.donor_genome],
                LineageMutationKind::Crossover,
                self.tick,
                cell_id,
                lineage,
                digest,
            )?;
            self.accept_gene_transfer(deaths, cell_id, new_genome_id, origins);
            self.tick_capture.gene_transfers.push(CapturedGeneTransfer {
                tick: self.tick.get(),
                recipient_cell: cell_id,
                donor_cell: pending.donor_cell,
                recipient_genome: recipient_id,
                donor_genome: pending.donor_genome,
                child_genome: new_genome_id,
                crossover: true,
            });
            self.careers.record(cell_id, |c| {
                credit(&mut c.hgt_integrations, 1);
                credit(&mut c.actions_raw, total_cost_raw)
            });
            self.counters.hgt_integrations = self.counters.hgt_integrations.saturating_add(1);
            self.counters.hgt_energy_spent_raw = self
                .counters
                .hgt_energy_spent_raw
                .saturating_add(integrate_cost_raw);
            self.counters.conjugation_crossovers =
                self.counters.conjugation_crossovers.saturating_add(1);
            self.counters.conjugation_energy_spent_raw = self
                .counters
                .conjugation_energy_spent_raw
                .saturating_add(crossover_cost_raw);
            self.tick_capture.conjugations.push(CapturedConjugation {
                tick: self.tick.get(),
                recipient_cell: cell_id,
                donor_cell: pending.donor_cell,
                recipient_genome: recipient_id,
                donor_genome: pending.donor_genome,
                child_genome: new_genome_id,
                crossover_cost_raw,
            });
            return Ok(());
        }
        // A vertical recipient and a horizontal donor must be distinct in
        // the current lineage format. Reject before spending or interning.
        if recipient_id == pending.donor_genome {
            self.reject_mechanical_action();
            self.counters.hgt_rejections = self.counters.hgt_rejections.saturating_add(1);
            return Ok(());
        }
        let change = if self.config.ruleset.uses_v3_mechanics() {
            vitagene_genome::mutate::checked_gene_transfer(&recipient, &donor, locus)
                .map(|change| (change.genome, Some(change.recipient_indices)))
        } else {
            integrate_donor_gene(&recipient, &donor, locus).map(|child| (child, None))
        };
        let Some((recombined, origins)) = change else {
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
        self.accept_gene_transfer(deaths, cell_id, new_genome_id, origins);
        self.tick_capture.gene_transfers.push(CapturedGeneTransfer {
            tick: self.tick.get(),
            recipient_cell: cell_id,
            donor_cell: pending.donor_cell,
            recipient_genome: recipient_id,
            donor_genome: pending.donor_genome,
            child_genome: new_genome_id,
            crossover: false,
        });
        self.careers.record(cell_id, |c| {
            credit(&mut c.hgt_integrations, 1);
            credit(&mut c.actions_raw, cost_raw)
        });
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
        let expired: Vec<(CellId, CellId)> = self
            .pending_attach
            .iter()
            .filter(|(_, request)| {
                !(request.tick <= tick && tick.get().saturating_sub(request.tick.get()) <= window)
            })
            .map(|(cell_id, request)| (*cell_id, request.partner))
            .collect();
        for (cell_id, partner) in expired {
            self.pending_attach.remove(&cell_id);
            self.release_attachment_reservation(cell_id, partner);
        }
        if self.pending_attach.is_empty() {
            return Ok(());
        }
        let all_requests: Vec<AttachRequest> = self.pending_attach.values().copied().collect();
        let threshold = self.config.mechanics.attach_min_surface_similarity_raw;
        let mut requests = Vec::with_capacity(all_requests.len());
        for request in all_requests {
            if !self.pending_attach.contains_key(&request.cell) {
                continue;
            }
            if !self.surface_compatibility_allows(
                request.cell,
                request.partner,
                CompatibilityAction::Attach,
                threshold,
            ) {
                if let Some(removed) = self.pending_attach.remove(&request.cell) {
                    self.release_attachment_reservation(removed.cell, removed.partner);
                }
                // Rules 1 and 2 also cancelled an unrelated pending edge
                // from this partner. Preserve that history only for replay.
                let reciprocal = self
                    .pending_attach
                    .get(&request.partner)
                    .is_some_and(|back| back.partner == request.cell);
                if (reciprocal || !self.config.ruleset.uses_v3_mechanics())
                    && let Some(removed) = self.pending_attach.remove(&request.partner)
                {
                    self.release_attachment_reservation(removed.cell, removed.partner);
                }
                continue;
            }
            requests.push(request);
        }
        if requests.is_empty() {
            return Ok(());
        }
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
        #[cfg(test)]
        if execution_plan_tests::rayon_active() {
            requests.reverse();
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
                self.careers.record(id, |c| credit(&mut c.bonds_raw, delta));
            }
            let old_matter = self
                .cells
                .get(id)
                .map(|cell| i64::from(cell.b_raw.max(0)))
                .unwrap_or(0);
            let reserved = if self.config.ruleset.uses_ecology() {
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
                self.careers.record(id, |c| credit(&mut c.lost_raw, delta));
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
            for id in [bond.cell_a, bond.cell_b] {
                self.careers.record(id, |c| credit(&mut c.bonds, 1));
            }
            if let Some(cell_a) = self.cells.get_mut(bond.cell_a) {
                let _ = cell_a.attach_bond(bond.slot_a as usize, bond_id);
            }
            if let Some(cell_b) = self.cells.get_mut(bond.cell_b) {
                let _ = cell_b.attach_bond(bond.slot_b as usize, bond_id);
            }
            self.components
                .try_add_bond(bond.cell_a, bond.cell_b, tick)?;
            self.pending_attach.remove(&bond.cell_a);
            self.pending_attach.remove(&bond.cell_b);
            self.settle_attachment_reservations_for_pair(bond.cell_a, bond.cell_b);
            self.counters.attaches = self.counters.attaches.saturating_add(1);
            self.ensure_transmission_junction(bond_id);
        }
        for rejection in &report.rejected {
            self.pending_attach.remove(&rejection.cell_a);
            self.pending_attach.remove(&rejection.cell_b);
            self.release_attachment_reservations_for_pair(rejection.cell_a, rejection.cell_b);
            self.counters.attach_rejections = self.counters.attach_rejections.saturating_add(1);
            self.reject_mechanical_action();
        }
        Ok(())
    }
}
