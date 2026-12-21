use super::abiotic::GasExchange;
use super::*;
use crate::GasFailure;
use vitagene_metabolism::{
    REACTION_BIOMASS_CATABOLISM, REACTION_DETOXIFICATION, REACTION_DIGESTION,
    REACTION_PHOTOSYNTHESIS, REACTION_RESPIRATION,
};

#[cfg(test)]
#[path = "../../tests/unit/gas_cycle_tests.rs"]
mod gas_cycle_tests;

#[cfg(test)]
#[path = "../../tests/unit/metabolic_queue_tests.rs"]
mod metabolic_queue_tests;

#[cfg(test)]
#[path = "../../tests/unit/ordered_death_tests.rs"]
mod ordered_death_tests;

/// Deferred indexes only. Resource returns, captures, bonds and cell-local
/// state always change at the original point in the ordered death sequence.
#[derive(Default)]
pub(super) struct DeathBatch {
    pub(super) ids: Vec<CellId>,
    genomes: BTreeSet<GenomeId>,
}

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
            self.components.try_resolve_removals(self.tick)?;
        }
        Ok(())
    }

    pub(super) fn metabolism_phase(&mut self) -> Result<(), SimError> {
        // Temperature is read-only throughout metabolism and survival. Toxins
        // must be checked later, after exchanges and maintenance deaths.
        let temperature = if self.config.ruleset.uses_ecology() {
            self.uniform_field_raw(FieldChannel::Temperature)
        } else {
            None
        };
        let metabolic_due = self
            .config
            .cadence
            .is_due(self.tick, self.config.cadence.metabolism_hz);
        if metabolic_due {
            self.counters.metabolism_steps += 1;
            self.phenotype_maintenance_phase()?;
            self.accumulate_light_and_apply_pending(temperature)?;
            self.envelope_build_phase()?;
            self.photodamage_phase()?;
        }
        let mut deaths = DeathBatch::default();
        let result = self.survival_phase(&mut deaths, temperature);
        // Even when a later return overflows, commit the successful prefix.
        self.finish_death_indexes(deaths)?;
        result
    }

    fn survival_phase(
        &mut self,
        deaths: &mut DeathBatch,
        temperature: Option<i32>,
    ) -> Result<(), SimError> {
        let cell_cfg = self.config.cell.clone();
        self.maintenance_paid_part(&cell_cfg, deaths, temperature)?;
        self.expire_reinforcements();
        if self.config.ruleset.uses_ecology() {
            self.toxin_dose_phase(&cell_cfg, deaths)?;
            self.temperature_stress_phase(&cell_cfg, deaths, temperature)?;
        }
        self.sweep_unviable(&cell_cfg, deaths)
    }

    // A bilinear sample of a constant field is exact even at the seam.
    // Two 64-byte cache lines per live cell cover E10K's initial 448x448
    // fields. Sparse worlds keep sampling locally. Recheck the current
    // buffer each phase, including after restore or field edits.
    fn uniform_field_raw(&self, channel: FieldChannel) -> Option<i32> {
        const SAMPLES_PER_CELL: usize = 2 * 64 / size_of::<Fx>();
        let field = self.world.fields().current(channel);
        if field.len() > self.cells.len().saturating_mul(SAMPLES_PER_CELL) {
            return None;
        }
        let first = *field.first()?;
        field
            .iter()
            .all(|&value| value == first)
            .then_some(first.raw())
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
    fn toxin_dose_phase(
        &mut self,
        cell_cfg: &CellConfig,
        deaths: &mut DeathBatch,
    ) -> Result<(), SimError> {
        let rate = self.config.combat.toxin_damage_per_q_tick_raw;
        if rate <= 0 || self.uniform_field_raw(FieldChannel::Toxins) == Some(0) {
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
                self.kill_cell_in_batch(id, DeathCause::ToxinDamage, deaths)?;
            }
        }
        Ok(())
    }

    fn maintenance_paid_part(
        &mut self,
        cell_cfg: &CellConfig,
        batch: &mut DeathBatch,
        temperature: Option<i32>,
    ) -> Result<(), SimError> {
        let mut paid_total: i64 = 0;
        let mut deaths = Vec::new();
        let scale_cost = self.config.ruleset.uses_ecology()
            && temperature.is_none_or(|raw| {
                self.config.abiotic.temperature.maintenance_factor_q16(raw) != Fx::ONE_RAW
            });
        for cell in self.cells.iter_mut() {
            cell.advance_age(1);
            if !cell.is_alive() {
                continue;
            }
            let base_cost = self
                .config
                .ruleset
                .maintenance_at(cell_cfg.maintenance_cost_raw, cell.age_ticks);
            let cost = if scale_cost {
                let temperature_raw = temperature.unwrap_or_else(|| {
                    self.world
                        .sample_field(FieldChannel::Temperature, cell.position)
                        .raw()
                });
                self.config
                    .abiotic
                    .temperature
                    .maintenance_cost_at(base_cost, temperature_raw)
            } else {
                base_cost
            };
            let cost = if self.config.ruleset.uses_toxin_respiration()
                && self
                    .vm_states
                    .get(&cell.id)
                    .is_some_and(|s| dormancy::asleep(self.config.ruleset, s))
            {
                dormancy::upkeep(cost)
            } else {
                cost
            };
            if i64::from(cell.energy_raw) >= cost {
                self.careers.age(cell.id, cell.age_ticks, cost);
                cell.energy_raw -= cost as i32;
                paid_total = paid_total
                    .checked_add(cost)
                    .ok_or(SimError::Overflow("heat"))?;
            } else {
                self.careers.age(cell.id, cell.age_ticks, 0);
                deaths.push(cell.id);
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
        for id in deaths {
            self.kill_cell_in_batch(id, DeathCause::MaintenanceUnpaid, batch)?;
        }
        Ok(())
    }

    fn accumulate_light_and_apply_pending(
        &mut self,
        temperature: Option<i32>,
    ) -> Result<(), SimError> {
        let mut pending = std::mem::take(&mut self.pending_metabolic)
            .into_iter()
            .peekable();
        let mut cells_pending = Vec::with_capacity(pending.len().min(self.cells.len()));
        let phenotype = self.config.phenotype;
        let light = self
            .uniform_field_raw(FieldChannel::Light)
            .map(|raw| raw.clamp(0, LIGHT_FULL_RAW));
        let cache = self
            .phenotype_cache
            .get_mut()
            .unwrap_or_else(|e| e.into_inner());
        for cell in self.cells.iter_mut() {
            if !cell.is_alive() {
                continue;
            }
            let light_raw =
                light.unwrap_or_else(|| sample_local_light_raw(&self.world, cell.position));
            let active = super::envelope::ActivePigments::resolve(
                cache,
                &self.genomes,
                cell.genome,
                cell.phenotype_maintained,
            );
            let adjusted = active.map_or(light_raw, |active| {
                phenotype.adjusted_light_q16(light_raw, active.warm_q16, active.dark_q16)
            });
            let env = TestEnvironment::new().with_light_raw(adjusted);
            let _ = accumulate_light(cell, &env);

            // Both streams are ordered by CellId. Skip stale requests and
            // retain the actual cell, not a second lookup into the store.
            // Light is read-only; shared matter pools are read at execution.
            while pending.next_if(|(id, _)| *id < cell.id).is_some() {}
            if let Some((_, list)) = pending.next_if(|(id, _)| *id == cell.id) {
                let priority = list.iter().map(ActionEnvelope::priority).max().unwrap_or(0);
                cells_pending.push((std::cmp::Reverse(priority), cell, light_raw, list));
            }
        }
        if cells_pending.is_empty() {
            return Ok(());
        }
        // Stable priority sort preserves ascending CellId for ties. All light
        // accumulation is complete before any queued action is applied.
        // Within one cell, intents execute as Absorb (channel asc)
        // followed by reactions in the catalog's canonical execution order
        // (0, 2, 1, 3, 4, 5, 6, 8), at most one quantum per reaction kind and
        // one absorption per resource channel. The first (earliest tick /
        // lowest ordinal) pending intent for each key wins.
        cells_pending.sort_by_key(|entry| entry.0);
        let mut rank = [u8::MAX; 256];
        for (index, &reaction_id) in self.catalog.execution_order().iter().enumerate() {
            let slot = reaction_id as usize;
            if slot < rank.len() && rank[slot] == u8::MAX {
                rank[slot] = u8::try_from(index).unwrap_or(u8::MAX);
            }
        }
        let mut first_by_key: Vec<(MetabolicKey, &ActionEnvelope)> = Vec::new();

        let temperature_config = self.config.abiotic.temperature;
        let check_temperature = self.config.ruleset.uses_ecology()
            && temperature
                .is_none_or(|raw| temperature_config.reaction_factor_q16(raw) < Fx::ONE_RAW);
        let metabolic_ordinal = self.counters.metabolism_steps;
        let gas_cycle = self.config.ruleset.uses_gas_cycle();
        for (_, cell, light_raw, envelopes) in &mut cells_pending {
            let cell_id = cell.id;
            let pos = cell.position;
            first_by_key.clear();
            for envelope in envelopes.iter() {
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
            let temperature_raw = check_temperature.then(|| {
                temperature.unwrap_or_else(|| {
                    self.world
                        .sample_field(FieldChannel::Temperature, pos)
                        .raw()
                })
            });
            let mut deferred_here = 0u64;
            // Built wall mass is held implicitly outside `m_raw`, so free
            // membrane storage must retain the legacy whole-quantum capacity.
            // A fractional wall mass would otherwise leave a sub-quantum gap
            // at the pool cap and make whole-quantum `SYNTHESIZE 3` impossible
            // forever (for example 0.0625 wall = 0.25q stuck at 7.75q < 8q).
            // Rounding the wall's membrane allowance up to the next quantum
            // keeps cells without a wall (bonus 0) byte-identical.
            let wall_mass_raw = phenotype.envelope_mass_raw(cell.envelope_q16);
            let membrane_quantum_raw = vitagene_cell::units::Q_RAW;
            let membrane_bonus_raw = (membrane_quantum_raw - wall_mass_raw % membrane_quantum_raw)
                % membrane_quantum_raw;
            let mut cell_metabolism = self.config.metabolism.clone();
            cell_metabolism.max_membrane_raw = cell_metabolism
                .max_membrane_raw
                .saturating_add(membrane_bonus_raw);
            let mut env = WorldEnv::new(
                &mut self.world,
                &mut self.organic_fuel,
                &mut self.organic_detritus,
                fx,
                fy,
                *light_raw,
            );
            for &(key, envelope) in &first_by_key {
                // Re-check liveness: nothing in v1 metabolism kills the cell,
                // but keep the invariant explicit.
                if !cell.is_alive() {
                    break;
                }
                let gas_reaction = match key {
                    MetabolicKey::Reaction(
                        id @ (REACTION_PHOTOSYNTHESIS
                        | REACTION_RESPIRATION
                        | REACTION_DIGESTION
                        | REACTION_DETOXIFICATION
                        | REACTION_BIOMASS_CATABOLISM),
                    ) if gas_cycle => Some(id),
                    _ => None,
                };
                if let Some(temperature_raw) = temperature_raw
                    && let MetabolicKey::Reaction(reaction_id) = key
                {
                    let offset = crate::sim::abiotic::temperature_gate_offset(cell_id, reaction_id);
                    if !temperature_config.reaction_gate_open(
                        temperature_raw,
                        metabolic_ordinal,
                        offset,
                    ) {
                        deferred_here = deferred_here.saturating_add(1);
                        if let Some(id) = gas_reaction {
                            self.gas_activity.record(
                                Some(cell_id),
                                fx,
                                fy,
                                id,
                                0,
                                Some(GasFailure::Temperature),
                            );
                        }
                        continue;
                    }
                }
                let intent = match envelope.intent {
                    ActionIntent::Absorb { channel, amount } => {
                        let effective = cell.effective_envelope_q16();
                        let scaled = phenotype.scale_absorb_amount_raw(amount, effective);
                        ActionIntent::Absorb {
                            channel,
                            amount: scaled,
                        }
                    }
                    other => other,
                };
                // Metabolism validates and commits matter and energy atomically.
                // Its environment cannot change the two preflighted gas fields.
                let exchange = if let Some(id) = gas_reaction {
                    match GasExchange::plan(env.world, fx, fy, id, Q_RAW) {
                        Ok(exchange) => {
                            let reaction = self
                                .catalog
                                .get(id)
                                .ok_or(SimError::Invariant("gas reaction"))?;
                            self.heat_raw
                                .checked_add(reaction.heat_raw)
                                .ok_or(SimError::Overflow("heat"))?;
                            self.external_energy_input_raw
                                .checked_add(reaction.external_energy_raw)
                                .ok_or(SimError::Overflow("external energy"))?;
                            Some((id, exchange))
                        }
                        Err(reason) => {
                            // Count gas starvation only if providing that gas
                            // would actually let the reaction run (ADR-0034).
                            let amount = match intent {
                                ActionIntent::Convert { amount, .. }
                                | ActionIntent::Synthesize { amount, .. } => amount,
                                _ => return Err(SimError::Invariant("gas intent")),
                            };
                            let reason = if vitagene_metabolism::engine::check_reaction_quantum(
                                cell,
                                id,
                                amount,
                                &env,
                                &self.catalog,
                                &cell_metabolism,
                            )
                            .is_ok()
                            {
                                reason
                            } else {
                                GasFailure::Reaction
                            };
                            self.counters.metabolic_rejected += 1;
                            self.gas_activity
                                .record(Some(cell_id), fx, fy, id, 0, Some(reason));
                            continue;
                        }
                    }
                } else {
                    None
                };
                let result =
                    apply_intent_compact(cell, &intent, &mut env, &self.catalog, &cell_metabolism);
                match result {
                    Ok(summary) => {
                        if gas_cycle
                            && key == MetabolicKey::Absorb(vitagene_metabolism::CHANNEL_DETRITUS)
                        {
                            self.gas_activity.detritus_absorbed_raw += summary.absorbed_raw;
                        }
                        if summary.absorbed_raw > 0
                            && key == MetabolicKey::Absorb(vitagene_metabolism::CHANNEL_TOXIN)
                        {
                            self.activity.entry(cell_id).or_default().toxin_uptake =
                                self.tick.get();
                            if gas_cycle {
                                self.gas_activity.toxin_absorbed_raw += summary.absorbed_raw;
                                self.gas_activity.toxin_uptakes.push(crate::ToxinUptake {
                                    x: fx,
                                    y: fy,
                                    amount_raw: summary.absorbed_raw,
                                });
                            }
                        }
                        if let Some((id, exchange)) = exchange {
                            exchange.commit(env.world, fx, fy);
                            self.gas_activity
                                .record(Some(cell_id), fx, fy, id, Q_RAW, None);
                        }
                        self.careers.record(cell_id, |c| {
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
                                self.activity.entry(cell_id).or_default().light = self.tick.get();
                            }
                            Some(vitagene_metabolism::REACTION_DIGESTION) => {
                                self.activity.entry(cell_id).or_default().recycling =
                                    self.tick.get();
                            }
                            Some(REACTION_DETOXIFICATION) => {
                                self.activity.entry(cell_id).or_default().detoxification =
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
                        if let Some(id) = gas_reaction {
                            self.gas_activity.record(
                                Some(cell_id),
                                fx,
                                fy,
                                id,
                                0,
                                Some(GasFailure::Reaction),
                            );
                        }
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

    fn sweep_unviable(
        &mut self,
        cell_cfg: &CellConfig,
        deaths: &mut DeathBatch,
    ) -> Result<(), SimError> {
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
            self.kill_cell_in_batch(id, cause, deaths)?;
        }
        Ok(())
    }

    /// Kills a live cell, returns resources to local pools, and records death.
    /// If the local fields or ledgers cannot hold the entire return, this
    /// cell and all of its resources remain intact. Earlier deaths stand.
    pub fn kill_cell(
        &mut self,
        id: CellId,
        cause: DeathCause,
    ) -> Result<Option<DeathOutcome>, SimError> {
        self.components
            .ensure_cell_removal_capacity(id, self.tick)?;
        let mut deaths = DeathBatch::default();
        let result = self.kill_cell_in_batch(id, cause, &mut deaths)?;
        self.finish_death_indexes(deaths)?;
        Ok(result)
    }

    pub(super) fn kill_cell_in_batch(
        &mut self,
        id: CellId,
        cause: DeathCause,
        deaths: &mut DeathBatch,
    ) -> Result<Option<DeathOutcome>, SimError> {
        let Some(cell) = self.cells.get(id) else {
            return Ok(None);
        };
        if !cell.is_alive() {
            return Ok(None);
        }
        let phenotype = self.config.phenotype;
        let (matter_snapshot, energy_snapshot) = cell_matter_snapshot(cell, &phenotype);
        let mut outcome = cell.preview_death_with_config(cause, &phenotype)?;
        let (fx, fy, index) = field_cell_coords(&self.world, cell.position);
        let nutrients = self.field_after_delta(
            FieldChannel::Nutrients,
            fx,
            fy,
            outcome.to_field_nutrients_q,
        )?;
        let toxins =
            self.field_after_delta(FieldChannel::Toxins, fx, fy, outcome.to_field_toxin_q)?;
        let detritus = self
            .organic_detritus
            .get(index)
            .ok_or(SimError::Invariant("detritus grid index"))?
            .checked_add(outcome.to_detritus_q)
            .ok_or(SimError::Overflow("organic detritus"))?;
        let mut added_matter = [0i64; MATTER_RESOURCE_COUNT];
        added_matter[ResourceKind::Nutrients.index()] = outcome.to_field_nutrients_q;
        added_matter[ResourceKind::Detritus.index()] = outcome.to_detritus_q;
        added_matter[ResourceKind::Toxin.index()] = outcome.to_field_toxin_q;
        let weighted_before = self.weighted_matter_sum;
        let weighted_background = weighted_before - weighted_matter_of(&matter_snapshot);
        let weighted_after = weighted_background + weighted_matter_of(&added_matter);
        let potential_before = potential_from_weighted_matter(weighted_before);
        let potential_after = potential_from_weighted_matter(weighted_after);
        let potential_background = potential_from_weighted_matter(weighted_background);
        let heat = energy_snapshot
            .checked_add(potential_before - potential_after)
            .ok_or(SimError::Overflow("heat"))?;
        debug_assert!(
            heat >= 0,
            "death heat must be non-negative: energy={energy_snapshot} \
             potential_before={potential_before} potential_after={potential_after}"
        );
        let heat_after = self
            .heat_raw
            .checked_add(heat)
            .ok_or(SimError::Overflow("heat"))?;
        // Attribute both sides against the same background. Fractional
        // potential can round differently here than in an isolated cell.
        outcome.energy_in_raw = energy_snapshot
            .checked_add(potential_before - potential_background)
            .ok_or(SimError::Overflow("death energy"))?;
        outcome.energy_out_raw = heat
            .checked_add(potential_after - potential_background)
            .ok_or(SimError::Overflow("death energy"))?;
        outcome.heat_raw = heat;

        // All fallible arithmetic is complete. The cell's own death preview
        // is the exact return plan for this removal, including wall mass.
        let removed = self
            .cells
            .remove(id)
            .ok_or(SimError::Invariant("death cell missing"))?;
        if let Some(value) = nutrients {
            self.world.set_field(FieldChannel::Nutrients, fx, fy, value);
        }
        if let Some(value) = toxins {
            self.world.set_field(FieldChannel::Toxins, fx, fy, value);
        }
        self.organic_detritus[index] = detritus;
        self.weighted_matter_sum = weighted_after;
        self.heat_raw = heat_after;
        self.record_death(&removed, &outcome);
        deaths.ids.push(id);
        deaths.genomes.insert(removed.genome);
        Ok(Some(outcome))
    }

    fn record_death(&mut self, removed: &Cell, outcome: &DeathOutcome) {
        let id = removed.id;
        let pos = removed.position;
        let radius = removed.radius;
        let genome = removed.genome;
        self.activity.remove(&id);
        self.obstructions.remove(&id);
        let prior = self.tissue.remove(&id);
        let mut witnessed = false;
        for bond_id in self.bonds.bond_ids_for_cell_sorted(id) {
            if let Some(bond) = self.bonds.remove(bond_id) {
                if self.config.ruleset.uses_living_membrane()
                    && let Some(other) = bond.other(id)
                    && self.cell_is_live(other)
                {
                    self.mark_loss(other, pos, prior.as_ref());
                    witnessed = true;
                }
                self.clear_bond_slots_for(bond.cell_a, bond.cell_b, bond_id);
            }
        }
        if !witnessed
            && self.config.ruleset.uses_wound_closure()
            && let Some(trace) = &prior
        {
            self.relay_isolated_loss(pos, trace);
        }
        self.vm_states.remove(&id);
        self.pending_metabolic.remove(&id);
        self.divide_requests.remove(&id);
        self.headings.remove(&id);
        self.pending_attach.remove(&id);
        self.pending_hgt.remove(&id);
        self.reinforcements.remove(&id);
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
            outcome.matter_in_raw,
            i64::from(removed.energy_raw.max(0)),
        );
        self.counters.deaths += 1;
        self.counters.last_death_tick = Some(self.tick);
    }

    fn finish_death_indexes(&mut self, mut deaths: DeathBatch) -> Result<(), SimError> {
        match deaths.ids.as_slice() {
            [] => return Ok(()),
            &[id] => {
                self.world.remove_cell(id);
                self.remove_dead_bodies(&deaths.ids);
                self.components.try_remove_cells_batch(&[id], self.tick)?;
                self.pending_attach
                    .retain(|_, request| request.partner != id);
                self.reservations.release_involving_cell(id);
            }
            ids => {
                self.world.spatial_mut().remove_cells_in_order(ids);
                self.components.try_remove_cells_in_order(ids, self.tick)?;
                let dead: BTreeSet<_> = ids.iter().copied().collect();
                self.bodies.retain(|body| !dead.contains(&body.id));
                self.pending_attach
                    .retain(|_, request| !dead.contains(&request.partner));
                self.reservations.release_matching(|reservation| {
                    dead.contains(&reservation.source_cell)
                        || dead.contains(&reservation.key.cell())
                        || reservation
                            .key
                            .target_cell()
                            .is_some_and(|id| dead.contains(&id))
                });
            }
        }
        for cell in self.cells.iter() {
            deaths.genomes.remove(&cell.genome);
            if deaths.genomes.is_empty() {
                return Ok(());
            }
        }
        for genome in deaths.genomes {
            let _ = self.lineage.mark_extinct(genome);
        }
        Ok(())
    }

    /// Body positions and velocities are updated by stable ID during actions.
    /// Keep that order and compact only once before physics/attachment.
    pub(super) fn remove_dead_bodies(&mut self, ids: &[CellId]) {
        match ids {
            [] => {}
            &[id] => {
                if let Ok(index) = self.bodies.binary_search_by_key(&id, |body| body.id) {
                    self.bodies.remove(index);
                }
            }
            many => {
                let dead: BTreeSet<_> = many.iter().copied().collect();
                self.bodies.retain(|body| !dead.contains(&body.id));
            }
        }
    }

    fn field_after_delta(
        &self,
        channel: FieldChannel,
        x: u32,
        y: u32,
        delta_raw: i64,
    ) -> Result<Option<Fx>, SimError> {
        if delta_raw == 0 {
            return Ok(None);
        }
        let current = i64::from(self.world.get_field(channel, x, y).raw());
        let updated = current
            .checked_add(delta_raw)
            .ok_or(SimError::Overflow("field"))?;
        let raw = i32::try_from(updated).map_err(|_| SimError::Overflow("field"))?;
        Ok(Some(Fx::from_raw(raw)))
    }

    pub(super) fn add_field_raw(
        &mut self,
        channel: FieldChannel,
        x: u32,
        y: u32,
        delta_raw: i64,
    ) -> Result<(), SimError> {
        if let Some(value) = self.field_after_delta(channel, x, y, delta_raw)? {
            self.world.set_field(channel, x, y, value);
        }
        Ok(())
    }

    pub(super) fn physics_phase(&mut self, _observer: &mut impl StepProbe) -> Result<(), SimError> {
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
        #[cfg(feature = "virtual-cluster")]
        let report = match _observer.regions() {
            Some(executor) => regional_physics::step(
                &self.world,
                &mut self.bodies,
                &mut self.bonds,
                &physics,
                self.tick,
                executor,
            )?,
            None => step_physics_with_flow(
                &self.world,
                &mut self.bodies,
                &mut self.bonds,
                &physics,
                self.tick,
            )?,
        };
        #[cfg(not(feature = "virtual-cluster"))]
        let report = step_physics_with_flow(
            &self.world,
            &mut self.bodies,
            &mut self.bonds,
            &physics,
            self.tick,
        )?;
        self.counters.physics_steps += 1;
        if self.config.ruleset.uses_straits() {
            for body in &mut self.bodies {
                if let Some(cell) = self.cells.get(body.id) {
                    // Capture outward pressure before reef constraints zero velocity.
                    let (attempted, drive) = (body.pos, body.vel);
                    straits::constrain_body(&self.world, cell.position, body);
                    if self.config.ruleset.senses_obstacles() && body.alive {
                        let mask = straits::obstruction(&self.world, drive, attempted, body.pos);
                        straits::record_obstruction(&mut self.obstructions, body.id, mask);
                    }
                }
            }
        }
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
            self.components.try_resolve_removals(self.tick)?;
        }
        Ok(())
    }
}
