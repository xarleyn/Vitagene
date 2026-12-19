use super::*;

impl Simulation {
    pub(super) fn bond_upkeep_phase(&mut self) -> Result<(), SimError> {
        let morpho = self.config.morphogenesis_config();
        if self.bonds.is_empty() || !bond_upkeep_due(self.tick, &morpho) {
            return Ok(());
        }
        let mut balances: BTreeMap<CellId, CellBalance> = BTreeMap::new();
        for cell in self.cells.iter() {
            if cell.is_alive() {
                balances.insert(
                    cell.id,
                    CellBalance::new(Fx::from_raw(cell.energy_raw.max(0)), Fx::ZERO),
                );
            }
        }
        let report = charge_bond_upkeep(&mut self.bonds, &mut balances, &morpho, self.tick)?;
        if !report.applied {
            return Ok(());
        }
        let mut total_spent = 0i64;
        for (&id, balance) in &balances {
            let Some(cell) = self.cells.get_mut(id) else {
                continue;
            };
            let old_energy = i64::from(cell.energy_raw.max(0));
            let new_energy = i64::from(balance.energy.raw().max(0));
            if new_energy < old_energy {
                let delta = old_energy - new_energy;
                cell.energy_raw = new_energy as i32;
                self.careers.record(id, |c| credit(&mut c.bonds_raw, delta));
                total_spent = total_spent.saturating_add(delta);
            }
        }
        if total_spent > 0 {
            self.heat_raw = self
                .heat_raw
                .checked_add(total_spent)
                .ok_or(SimError::Overflow("heat"))?;
        }
        self.counters.bond_upkeep_energy_spent_raw = self
            .counters
            .bond_upkeep_energy_spent_raw
            .saturating_add(total_spent);
        self.counters.bond_upkeep_charged = self
            .counters
            .bond_upkeep_charged
            .saturating_add(u64::from(report.charged_bonds));
        for event in &report.ruptured_bonds {
            self.clear_bond_slots_for(event.cell_a, event.cell_b, event.bond_id);
            self.components.remove_bond(event.cell_a, event.cell_b);
            self.counters.bond_upkeep_ruptures =
                self.counters.bond_upkeep_ruptures.saturating_add(1);
        }
        if !report.ruptured_bonds.is_empty() {
            let _ = self.components.resolve_removals(self.tick);
        }
        Ok(())
    }

    pub(super) fn metabolism_phase(&mut self) -> Result<(), SimError> {
        let metabolic_due = self
            .config
            .cadence
            .is_due(self.tick, self.config.cadence.metabolism_hz);
        if metabolic_due {
            self.counters.metabolism_steps += 1;
            self.phenotype_maintenance_phase()?;
            self.accumulate_light_for_cells();
            self.apply_pending_metabolic()?;
            self.envelope_build_phase()?;
            self.photodamage_phase()?;
        }
        let cell_cfg = self.config.cell.clone();
        self.maintenance_paid_part(&cell_cfg)?;
        self.expire_reinforcements();
        if self.config.ruleset == crate::Ruleset::Ecology {
            self.toxin_dose_phase(&cell_cfg)?;
            self.temperature_stress_phase(&cell_cfg)?;
        }
        self.sweep_unviable(&cell_cfg)?;
        Ok(())
    }

    pub(super) fn expire_reinforcements(&mut self) {
        let tick = self.tick;
        self.reinforcements
            .retain(|_, entry| entry.amount_raw > 0 && tick < entry.expires_tick);
    }

    /// Deterministic per-base-tick dose-response damage from the local
    /// `Toxins` field sample (bilinear), passed through the ADR-0013 incoming
    /// damage chain: saturating wall protection, `dark` then `cool` pigment
    /// protection, wall-integrity absorption, active `REINFORCE` mitigation
    /// and finally cell damage.
    pub(super) fn toxin_dose_phase(&mut self, cell_cfg: &CellConfig) -> Result<(), SimError> {
        let rate = self.config.combat.toxin_damage_per_q_tick_raw;
        if rate <= 0 {
            return Ok(());
        }
        let ids: Vec<CellId> = self.cells.ids().collect();
        for id in ids {
            let Some(position) = self
                .cells
                .get(id)
                .filter(|cell| cell.is_alive())
                .map(|cell| cell.position)
            else {
                continue;
            };
            let local = self
                .world
                .sample_field(FieldChannel::Toxins, position)
                .raw()
                .max(0);
            if local <= 0 {
                continue;
            }
            let numerator = i128::from(local) * i128::from(rate);
            let q = i128::from(Q_RAW);
            let dose_i128 = if numerator <= 0 {
                0
            } else {
                (numerator + q - 1) / q
            };
            let dose = dose_i128.clamp(0, i128::from(i32::MAX)) as i32;
            if dose <= 0 {
                continue;
            }
            let active = self.active_pigments_for_cell(id)?;
            let (applied, mitigated) = self.apply_damage_chain(
                id,
                dose,
                true,
                active.dark_q16,
                active.cool_q16,
                Some(crate::DamageKind::Toxin),
            )?;
            // Keep the legacy counter and the ADR-0013 applied counter aligned.
            if applied > 0 {
                self.counters.toxin_damage_raw = self
                    .counters
                    .toxin_damage_raw
                    .saturating_add(i64::from(applied));
                self.counters.toxin_damage_applied_raw = self
                    .counters
                    .toxin_damage_applied_raw
                    .saturating_add(i64::from(applied));
            }
            if applied > 0 || mitigated > 0 {
                self.tick_capture
                    .toxin_damage
                    .push(crate::CapturedToxinDamage {
                        cell_id: id,
                        requested_raw: dose,
                        applied_raw: applied,
                        mitigated_raw: mitigated,
                    });
            }
            let lethal = self.cells.get(id).is_some_and(|cell| {
                cell.membrane_integrity_raw <= 0
                    || cell.damage_raw >= cell_cfg.max_damage_raw.max(1)
            });
            if lethal {
                let _ = self.kill_cell(id, DeathCause::ToxinDamage)?;
            }
        }
        Ok(())
    }

    pub(super) fn maintenance_paid_part(&mut self, cell_cfg: &CellConfig) -> Result<(), SimError> {
        let phenotype = self.config.phenotype;
        let mut paid_total: i64 = 0;
        let mut deaths: Vec<(
            CellId,
            Vec2,
            GenomeId,
            Fx,
            [i64; MATTER_RESOURCE_COUNT],
            i64,
        )> = Vec::new();
        for cell in self.cells.iter_mut() {
            cell.advance_age(1);
            if !cell.is_alive() {
                continue;
            }
            let base_cost = self
                .config
                .ruleset
                .maintenance_at(cell_cfg.maintenance_cost_raw, cell.age_ticks);
            let cost = if self.config.ruleset == crate::Ruleset::Ecology {
                let temperature_raw = self
                    .world
                    .sample_field(FieldChannel::Temperature, cell.position)
                    .raw();
                self.config
                    .abiotic
                    .temperature
                    .maintenance_cost_at(base_cost, temperature_raw)
            } else {
                base_cost
            };
            if i64::from(cell.energy_raw) >= cost {
                self.careers.age(cell.id, cell.age_ticks, cost);
                cell.energy_raw -= cost as i32;
                paid_total = paid_total
                    .checked_add(cost)
                    .ok_or(SimError::Overflow("heat"))?;
            } else {
                self.careers.age(cell.id, cell.age_ticks, 0);
                let (matter_snapshot, energy_snapshot) = cell_matter_snapshot(cell, &phenotype);
                deaths.push((
                    cell.id,
                    cell.position,
                    cell.genome,
                    cell.radius,
                    matter_snapshot,
                    energy_snapshot,
                ));
            }
        }
        if paid_total > 0 {
            self.heat_raw = self
                .heat_raw
                .checked_add(paid_total)
                .ok_or(SimError::Overflow("heat"))?;
            self.counters.maintenance_paid_raw = self
                .counters
                .maintenance_paid_raw
                .saturating_add(paid_total);
        }
        for (id, pos, genome, radius, matter_snapshot, energy_snapshot) in deaths {
            let outcome =
                self.cells
                    .kill_cell_with_config(id, DeathCause::MaintenanceUnpaid, &phenotype)?;
            self.finish_death(
                id,
                pos,
                genome,
                radius,
                &outcome,
                &matter_snapshot,
                energy_snapshot,
            )?;
        }
        Ok(())
    }

    pub(super) fn accumulate_light_for_cells(&mut self) {
        let phenotype = self.config.phenotype;
        let ids: Vec<CellId> = self.cells.ids().collect();
        for id in ids {
            let Some((position, genome, maintained)) = self
                .cells
                .get(id)
                .filter(|cell| cell.is_alive())
                .map(|cell| (cell.position, cell.genome, cell.phenotype_maintained))
            else {
                continue;
            };
            let light_raw = sample_local_light_raw(&self.world, position);
            let adjusted = match self.active_pigments_for_genome(genome, maintained) {
                Ok(active) => {
                    phenotype.adjusted_light_q16(light_raw, active.warm_q16, active.dark_q16)
                }
                Err(_) => light_raw,
            };
            let env = TestEnvironment::new().with_light_raw(adjusted);
            if let Some(cell) = self.cells.get_mut(id) {
                let _ = accumulate_light(cell, &env);
            }
        }
    }

    pub(super) fn apply_pending_metabolic(&mut self) -> Result<(), SimError> {
        let pending = std::mem::take(&mut self.pending_metabolic);
        if pending.is_empty() {
            return Ok(());
        }
        // Cell order: highest pending intent priority descending, then CellId
        // ascending. Within one cell, intents execute as Absorb (channel asc)
        // followed by reactions in the catalog's canonical execution order
        // (0, 2, 1, 3, 4, 5, 6, 8), at most one quantum per reaction kind and
        // one absorption per resource channel. The first (earliest tick /
        // lowest ordinal) pending intent for each key wins.
        let mut cells_pending: Vec<(CellId, u8, Vec<ActionEnvelope>)> = pending
            .into_iter()
            .map(|(cell_id, list)| {
                let priority = list.iter().map(ActionEnvelope::priority).max().unwrap_or(0);
                (cell_id, priority, list)
            })
            .collect();
        cells_pending.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let execution_positions: Vec<u8> = self.catalog.execution_order().to_vec();
        let mut rank = [u8::MAX; 256];
        for (index, &reaction_id) in execution_positions.iter().enumerate() {
            let slot = reaction_id as usize;
            if slot < rank.len() && rank[slot] == u8::MAX {
                rank[slot] = u8::try_from(index).unwrap_or(u8::MAX);
            }
        }
        let mut first_by_key: Vec<(MetabolicKey, &ActionEnvelope)> = Vec::new();

        for (cell_id, _priority, envelopes) in &cells_pending {
            let Some(cell_ref) = self.cells.get(*cell_id) else {
                continue;
            };
            if !cell_ref.is_alive() {
                continue;
            }
            let pos = cell_ref.position;
            first_by_key.clear();
            for envelope in envelopes {
                match metabolic_key(&self.catalog, &envelope.intent) {
                    Ok(key) => {
                        if first_by_key.iter().any(|(existing, _)| *existing == key) {
                            self.counters.metabolic_deduplicated += 1;
                        } else {
                            first_by_key.push((key, envelope));
                        }
                    }
                    Err(_) => {
                        self.counters.metabolic_rejected += 1;
                    }
                }
            }
            first_by_key.sort_by_key(|(key, _)| match key {
                MetabolicKey::Absorb(channel) => (0u8, *channel),
                MetabolicKey::Reaction(reaction_id) => {
                    let slot = *reaction_id as usize;
                    let rank = if slot < rank.len() {
                        rank[slot]
                    } else {
                        u8::MAX
                    };
                    (1u8, rank)
                }
            });
            let (fx, fy, _index) = field_cell_coords(&self.world, pos);
            let light_raw = sample_local_light_raw(&self.world, pos);
            let temperature_raw = self
                .world
                .sample_field(FieldChannel::Temperature, pos)
                .raw();
            let ecology = self.config.ruleset == crate::Ruleset::Ecology;
            let temperature_config = self.config.abiotic.temperature;
            let phenotype_config = self.config.phenotype;
            let metabolic_ordinal = self.counters.metabolism_steps;
            let mut deferred_here = 0u64;
            let cell = self
                .cells
                .get_mut(*cell_id)
                .ok_or(SimError::MissingCell(*cell_id))?;
            // Built wall mass is held implicitly outside `m_raw`, so free
            // membrane storage must retain the legacy whole-quantum capacity.
            // A fractional wall mass would otherwise leave a sub-quantum gap
            // at the pool cap and make whole-quantum `SYNTHESIZE 3` impossible
            // forever (for example 0.0625 wall = 0.25q stuck at 7.75q < 8q).
            // Rounding the wall's membrane allowance up to the next quantum
            // keeps cells without a wall (bonus 0) byte-identical.
            let wall_mass_raw = phenotype_config.envelope_mass_raw(cell.envelope_q16);
            let membrane_quantum_raw = vitagene_cell::units::Q_RAW;
            let membrane_bonus_raw = (membrane_quantum_raw - wall_mass_raw % membrane_quantum_raw)
                % membrane_quantum_raw;
            let mut cell_metabolism = self.config.metabolism.clone();
            cell_metabolism.max_membrane_raw = cell_metabolism
                .max_membrane_raw
                .saturating_add(membrane_bonus_raw);
            for &(key, envelope) in &first_by_key {
                // Re-check liveness: nothing in v1 metabolism kills the cell,
                // but keep the invariant explicit.
                if !cell.is_alive() {
                    break;
                }
                if ecology && let MetabolicKey::Reaction(reaction_id) = key {
                    let offset =
                        crate::sim::abiotic::temperature_gate_offset(*cell_id, reaction_id);
                    if !temperature_config.reaction_gate_open(
                        temperature_raw,
                        metabolic_ordinal,
                        offset,
                    ) {
                        deferred_here = deferred_here.saturating_add(1);
                        continue;
                    }
                }
                let intent = match envelope.intent {
                    ActionIntent::Absorb { channel, amount } => {
                        let effective = cell.effective_envelope_q16();
                        let scaled = phenotype_config.scale_absorb_amount_raw(amount, effective);
                        ActionIntent::Absorb {
                            channel,
                            amount: scaled,
                        }
                    }
                    other => other,
                };
                let result = {
                    let mut env = WorldEnv::new(
                        &mut self.world,
                        &mut self.organic_fuel,
                        &mut self.organic_detritus,
                        fx,
                        fy,
                        light_raw,
                    );
                    apply_intent_compact(cell, &intent, &mut env, &self.catalog, &cell_metabolism)
                };
                let _ = key;
                match result {
                    Ok(summary) => {
                        self.careers.record(*cell_id, |c| {
                            credit(&mut c.absorbed_raw, summary.absorbed_raw);
                            credit(&mut c.converted_raw, summary.converted_raw);
                            credit(&mut c.built_raw, summary.built_raw);
                            credit(&mut c.lost_raw, summary.released_raw);
                            credit(&mut c.external_raw, summary.external_energy_raw);
                            credit(
                                &mut c.chemical_raw,
                                potential_from_weighted_matter(-summary.weighted_matter_delta),
                            );
                            credit(&mut c.useful_raw, summary.energy_delta_raw);
                            credit(&mut c.metabolism_raw, -summary.energy_delta_raw);
                            if summary.reaction_id.is_some() {
                                credit(&mut c.reactions, 1)
                            } else if summary.absorbed_raw > 0 {
                                credit(&mut c.absorptions, 1)
                            }
                        });
                        self.counters.metabolic_applied += 1;
                        match summary.reaction_id {
                            Some(vitagene_metabolism::REACTION_PHOTOSYNTHESIS) => {
                                self.activity.entry(*cell_id).or_default().light = self.tick.get();
                            }
                            Some(vitagene_metabolism::REACTION_DIGESTION) => {
                                self.activity.entry(*cell_id).or_default().recycling =
                                    self.tick.get();
                            }
                            _ => {}
                        }
                        if summary.reaction_id.is_some() {
                            self.heat_raw = self
                                .heat_raw
                                .checked_add(summary.heat_raw)
                                .ok_or(SimError::Overflow("heat"))?;
                            self.external_energy_input_raw = self
                                .external_energy_input_raw
                                .checked_add(summary.external_energy_raw)
                                .ok_or(SimError::Overflow("external energy"))?;
                            // Reactions transmute matter between resource
                            // kinds. Track the exact weighted matter delta.
                            self.weighted_matter_sum += summary.weighted_matter_delta;
                        }
                    }
                    Err(_) => {
                        self.counters.metabolic_rejected += 1;
                    }
                }
            }
            if deferred_here > 0 {
                self.counters.metabolic_temperature_deferred = self
                    .counters
                    .metabolic_temperature_deferred
                    .saturating_add(deferred_here);
            }
        }
        Ok(())
    }

    pub(super) fn sweep_unviable(&mut self, cell_cfg: &CellConfig) -> Result<(), SimError> {
        let mut to_kill: Vec<(CellId, DeathCause)> = Vec::new();
        for cell in self.cells.iter() {
            if !cell.is_alive() {
                continue;
            }
            let cause = if cell.energy_raw <= 0 {
                Some(DeathCause::MaintenanceUnpaid)
            } else if cell.membrane_integrity_raw <= 0 {
                Some(DeathCause::MembraneRuptured)
            } else if cell.damage_raw >= cell_cfg.max_damage_raw.max(1) {
                Some(DeathCause::DamageLimitExceeded)
            } else {
                None
            };
            if let Some(cause) = cause {
                to_kill.push((cell.id, cause));
            }
        }
        for (id, cause) in to_kill {
            let _ = self.kill_cell(id, cause)?;
        }
        Ok(())
    }

    /// Kills a live cell, returns resources to local pools, and records death.
    pub fn kill_cell(
        &mut self,
        id: CellId,
        cause: DeathCause,
    ) -> Result<Option<DeathOutcome>, SimError> {
        let Some(cell) = self.cells.get(id) else {
            return Ok(None);
        };
        if !cell.is_alive() {
            return Ok(None);
        }
        let pos = cell.position;
        let genome = cell.genome;
        let radius = cell.radius;
        let phenotype = self.config.phenotype;
        let (matter_snapshot, energy_snapshot) = cell_matter_snapshot(cell, &phenotype);
        let mut outcome = self.cells.kill_cell_with_config(id, cause, &phenotype)?;
        let local_heat = outcome.heat_raw;
        let exact_heat = self.finish_death(
            id,
            pos,
            genome,
            radius,
            &outcome,
            &matter_snapshot,
            energy_snapshot,
        )?;
        // Keep the returned diagnosis aligned with the exact ledger heat.
        // The cell crate's local conversion potential is rounded per cell;
        // the scheduler ledger rounds the global weighted matter stock, so
        // fractional-F deaths may differ by one raw unit.
        outcome.heat_raw = exact_heat;
        outcome.energy_out_raw = outcome
            .energy_out_raw
            .saturating_sub(local_heat)
            .saturating_add(exact_heat);
        Ok(Some(outcome))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish_death(
        &mut self,
        id: CellId,
        pos: Vec2,
        genome: GenomeId,
        radius: Fx,
        outcome: &DeathOutcome,
        matter_snapshot: &[i64; MATTER_RESOURCE_COUNT],
        energy_snapshot: i64,
    ) -> Result<i64, SimError> {
        let mut added_matter = [0i64; MATTER_RESOURCE_COUNT];
        added_matter[ResourceKind::Nutrients.index()] = outcome.to_field_nutrients_q;
        added_matter[ResourceKind::Detritus.index()] = outcome.to_detritus_q;
        added_matter[ResourceKind::Toxin.index()] = outcome.to_field_toxin_q;
        let weighted_before = self.weighted_matter_sum;
        let weighted_after = weighted_before - weighted_matter_of(matter_snapshot)
            + weighted_matter_of(&added_matter);
        let potential_before = potential_from_weighted_matter(weighted_before);
        let potential_after = potential_from_weighted_matter(weighted_after);
        let heat = energy_snapshot
            .checked_add(potential_before)
            .and_then(|value| value.checked_sub(potential_after))
            .ok_or(SimError::Overflow("heat"))?;
        debug_assert!(
            heat >= 0,
            "death heat must be non-negative: energy={energy_snapshot} \
             potential_before={potential_before} potential_after={potential_after}"
        );
        self.weighted_matter_sum = weighted_after;
        let (fx, fy, index) = field_cell_coords(&self.world, pos);
        self.add_field_raw(
            FieldChannel::Nutrients,
            fx,
            fy,
            outcome.to_field_nutrients_q,
        )?;
        self.add_field_raw(FieldChannel::Toxins, fx, fy, outcome.to_field_toxin_q)?;
        {
            let slot = self
                .organic_detritus
                .get_mut(index)
                .ok_or(SimError::Invariant("detritus grid index"))?;
            *slot = slot
                .checked_add(outcome.to_detritus_q)
                .ok_or(SimError::Overflow("organic detritus"))?;
        }
        self.heat_raw = self
            .heat_raw
            .checked_add(heat)
            .ok_or(SimError::Overflow("heat"))?;
        self.activity.remove(&id);
        self.world.remove_cell(id);
        if let Some(position) = self.bodies.iter().position(|b| b.id == id) {
            self.bodies.remove(position);
        }
        let bond_ids: Vec<BondId> = self
            .bonds
            .iter()
            .filter(|(_, bond)| bond.contains(id))
            .map(|(bond_id, _)| bond_id)
            .collect();
        for bond_id in bond_ids {
            if let Some(bond) = self.bonds.remove(bond_id) {
                self.clear_bond_slots_for(bond.cell_a, bond.cell_b, bond_id);
                self.components.remove_bond(bond.cell_a, bond.cell_b);
            }
        }
        self.components.remove_cell(id);
        let _ = self.components.resolve_removals(self.tick);
        self.vm_states.remove(&id);
        self.pending_metabolic.remove(&id);
        self.divide_requests.remove(&id);
        self.headings.remove(&id);
        self.pending_attach.remove(&id);
        self.pending_attach
            .retain(|_, request| request.partner != id);
        self.pending_hgt.remove(&id);
        self.reinforcements.remove(&id);
        self.reservations.release_involving_cell(id);
        self.tick_capture.dead_cells.insert(id.raw());
        self.tick_capture.deaths.push(CapturedDeath {
            tick: self.tick.get(),
            cell_id: id.raw(),
            genome_id: genome,
            cause: outcome.cause,
            x_q16_16: pos.x.raw(),
            y_q16_16: pos.y.raw(),
            radius_q16_16: radius.raw(),
        });
        self.careers.seal(
            id,
            self.tick,
            outcome.cause,
            matter_snapshot.iter().sum(),
            energy_snapshot,
        );
        self.counters.deaths += 1;
        self.counters.last_death_tick = Some(self.tick);
        if !self.cells.iter().any(|cell| cell.genome == genome) {
            let _ = self.lineage.mark_extinct(genome);
        }
        Ok(heat)
    }

    pub(super) fn add_field_raw(
        &mut self,
        channel: FieldChannel,
        x: u32,
        y: u32,
        delta_raw: i64,
    ) -> Result<(), SimError> {
        if delta_raw == 0 {
            return Ok(());
        }
        let current = i64::from(self.world.get_field(channel, x, y).raw());
        let updated = current
            .checked_add(delta_raw)
            .ok_or(SimError::Overflow("field"))?;
        let raw = i32::try_from(updated).map_err(|_| SimError::Overflow("field"))?;
        self.world.set_field(channel, x, y, Fx::from_raw(raw));
        Ok(())
    }

    pub(super) fn physics_phase(&mut self) -> Result<(), SimError> {
        let physics = self.config.physics;
        let paired = self.cells.len() == self.bodies.len()
            && self
                .cells
                .iter()
                .zip(self.bodies.iter())
                .all(|(cell, body)| cell.id == body.id);
        if paired {
            for (cell, body) in self.cells.iter_mut().zip(self.bodies.iter_mut()) {
                let radius = cell_radius(cell, &physics);
                let mass = cell_mass(cell, &physics);
                body.pos = cell.position;
                body.vel = cell.velocity;
                body.radius = radius;
                body.mass = mass;
                body.alive = cell.is_alive();
                cell.radius = radius;
            }
        } else {
            for index in 0..self.bodies.len() {
                let id = self.bodies[index].id;
                let Some(cell) = self.cells.get(id) else {
                    continue;
                };
                let radius = cell_radius(cell, &physics);
                let mass = cell_mass(cell, &physics);
                let pos = cell.position;
                let vel = cell.velocity;
                let alive = cell.is_alive();
                {
                    let body = &mut self.bodies[index];
                    body.pos = pos;
                    body.vel = vel;
                    body.radius = radius;
                    body.mass = mass;
                    body.alive = alive;
                }
                if let Some(cell_mut) = self.cells.get_mut(id) {
                    cell_mut.radius = radius;
                }
            }
        }
        let report = step_physics_with_flow(
            &self.world,
            &mut self.bodies,
            &mut self.bonds,
            &physics,
            self.tick,
        )?;
        self.counters.physics_steps += 1;
        self.counters.physics_heat_raw = self
            .counters
            .physics_heat_raw
            .saturating_add(i64::from(report.total_heat.raw()));
        if paired {
            for (cell, body) in self.cells.iter_mut().zip(self.bodies.iter()) {
                let moved = cell.position != body.pos;
                cell.position = body.pos;
                cell.velocity = body.vel;
                cell.radius = body.radius;
                if moved {
                    self.world
                        .move_cell(cell.id, body.pos)
                        .map_err(|error| SimError::World(WorldError::Spatial(error)))?;
                }
            }
        } else {
            for index in 0..self.bodies.len() {
                let (id, pos, vel, radius) = {
                    let body = &self.bodies[index];
                    (body.id, body.pos, body.vel, body.radius)
                };
                let moved = if let Some(cell) = self.cells.get_mut(id) {
                    let moved = cell.position != pos;
                    cell.position = pos;
                    cell.velocity = vel;
                    cell.radius = radius;
                    Some(moved)
                } else {
                    None
                };
                match moved {
                    Some(false) => {}
                    Some(true) | None => self
                        .world
                        .move_cell(id, pos)
                        .map_err(|error| SimError::World(WorldError::Spatial(error)))?,
                }
            }
        }
        for event in &report.ruptured_bonds {
            self.bonds.remove(event.bond_id);
            self.clear_bond_slots_for(event.cell_a, event.cell_b, event.bond_id);
            self.components.remove_bond(event.cell_a, event.cell_b);
        }
        if !report.ruptured_bonds.is_empty() {
            let _ = self.components.resolve_removals(self.tick);
        }
        Ok(())
    }
}
