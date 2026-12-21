use super::*;
use vitagene_core::mix64;

impl Simulation {
    pub(super) fn evolution_phase(&mut self) -> Result<(), SimError> {
        self.counters.evolution_steps += 1;
        let cell_cfg = &self.config.cell;
        let mut requests = self.divide_requests.iter().copied().peekable();
        let mut to_divide: Vec<CellId> = Vec::new();
        // Both stores are in CellId order. Timeouts still apply even with
        // no pending request or no free place for a daughter.
        for cell in self.cells.iter_mut() {
            if !cell.is_alive() {
                continue;
            }
            if let ReplicationAdvance::Ready { .. } = cell
                .advance_replication(self.tick, cell_cfg)
                .map_err(SimError::Cell)?
            {
                while requests.next_if(|&id| id < cell.id).is_some() {}
                if requests.next_if_eq(&cell.id).is_some() {
                    to_divide.push(cell.id);
                }
            }
        }
        // No intervening deaths in this phase can reopen a full world.
        // The entire ordered suffix would reject before geometry and RNG.
        if to_divide.is_empty() || self.cells.len() as u64 >= u64::from(self.config.max_cells) {
            self.counters.division_attempts += to_divide.len() as u64;
            self.counters.division_rejections += to_divide.len() as u64;
            self.clear_division_requests();
            return Ok(());
        }
        // ADR-0039: draw only when ready parents outnumber the open slots.
        // mix64 is bijective, so tickets cannot tie for distinct parents.
        // Keep the entire queue: a failed placement leaves the slot open.
        if (self.config.ruleset.uses_seasonal_ecology()
            || self.config.ruleset.uses_living_membrane())
            && to_divide.len() > self.config.max_cells as usize - self.cells.len()
        {
            let round = mix64(self.config.seed ^ mix64(self.tick.get()));
            to_divide.sort_unstable_by_key(|id| mix64(round ^ id.raw()));
        }
        // Radius upper bound for spatial broadphase queries during this phase;
        // daughters never exceed their parent's radius, so the start-of-phase
        // maximum remains valid while new children are appended.
        let max_body_radius = self
            .bodies
            .iter()
            .filter(|body| body.alive)
            .map(|body| body.radius)
            .max()
            .unwrap_or(Fx::ZERO);
        let body_index = BodyIndex::build(&self.bodies);
        for id in to_divide {
            let births_before = self.counters.births;
            let outcome = self.try_divide_cell(id, max_body_radius, &body_index);
            let key = ReservationKey::Division(id);
            if outcome.is_ok() && self.counters.births > births_before {
                self.reservations.settle_keys(&[key]);
            } else {
                self.reservations.release_keys(&[key]);
            }
            outcome?;
        }
        self.clear_division_requests();
        Ok(())
    }

    fn clear_division_requests(&mut self) {
        self.divide_requests.clear();
        self.reservations.release_divisions();
    }

    pub(super) fn try_divide_cell(
        &mut self,
        parent_id: CellId,
        max_body_radius: Fx,
        body_index: &BodyIndex,
    ) -> Result<(), SimError> {
        let Some(parent) = self.cells.get(parent_id) else {
            return Ok(());
        };
        if !parent.is_alive() || !parent.is_ready_to_divide() {
            return Ok(());
        }
        self.counters.division_attempts += 1;
        // Check for a slot after each earlier birth. A rejected request
        // still counts and releases its reservation without consuming RNG.
        if self.cells.len() as u64 >= u64::from(self.config.max_cells) {
            self.counters.division_rejections += 1;
            return Ok(());
        }
        let parent = parent.clone();
        let physics = self.config.physics;
        let morpho = self.config.morphogenesis_config();
        let differentiation = self.config.differentiation;
        let parent_heading = self.heading_of(parent_id);
        let gap = self
            .tissue
            .get(&parent_id)
            .filter(|t| t.gap_until > self.tick.get())
            .map(|t| t.site);
        let preferred_direction = gap
            .map(|site| scan_heading_toward(&self.world, parent.position, site))
            .or_else(|| differentiation.oriented_division.then_some(parent_heading))
            .map(vitagene_morphogenesis::heading_direction_index);
        let reserve_b = parent.reserved_b_raw().max(0);
        let reserve_m = parent.reserved_m_raw().max(0);
        let parent_b_after = (parent.b_raw - reserve_b).max(0);
        let parent_m_after = (parent.m_raw - reserve_m).max(0);
        let parent_radius_after = radius_from_components(
            Fx::from_raw(parent_b_after),
            Fx::from_raw(parent_m_after),
            &physics,
        );
        let daughter_radius =
            radius_from_components(Fx::from_raw(reserve_b), Fx::from_raw(reserve_m), &physics);
        let placement = plan_division_spawn_indexed(
            &self.world,
            &self.bodies,
            body_index,
            DivisionSearch {
                parent_id,
                parent_radius_after,
                daughter_radius,
                preferred_direction,
                check_parent_clearance: self.config.ruleset.uses_v3_mechanics(),
            },
            &morpho,
            max_body_radius,
            PlacementLimits {
                gap,
                reefs: self.config.ruleset.uses_straits(),
            },
        )?;
        let (position, direction_index) = match placement {
            DivisionPlacement::Ready {
                position,
                direction_index,
            } => (position, direction_index),
            DivisionPlacement::NoSpace => {
                self.counters.division_rejections += 1;
                return Ok(());
            }
        };
        let division_cost = i64::from(self.config.cell.division_cost_raw.max(0));
        let min_daughter = i64::from(self.config.cell.min_daughter_energy_raw.max(0));
        let parent_genome = self
            .genomes
            .get(parent.genome)
            .ok_or(SimError::MissingGenome(parent.genome))?;
        let parent_gene_count = parent_genome.genes.len();
        let fidelity_cost = parent_genome
            .effective_mutator_locus()
            .fidelity_cost_raw(i64::from(
                self.config.offspring.fidelity_cost_per_full_raw.max(0),
            ));
        let inheritance_marks = if differentiation.inherits_marks() {
            i64::try_from(parent_gene_count).unwrap_or(i64::MAX)
        } else {
            0
        };
        let inheritance_cost = if differentiation.inherits_marks() {
            i64::from(differentiation.inheritance_cost_per_mark_raw.max(0))
                .checked_mul(inheritance_marks)
                .ok_or(SimError::Overflow("epigenome inheritance cost"))?
        } else {
            0
        };
        let extra_parent_cost = fidelity_cost
            .checked_add(inheritance_cost)
            .ok_or(SimError::Overflow("division extra cost"))?;
        // Use the same rounded split as the store before consuming mutation
        // randomness. Only the parent pays fidelity and inheritance.
        let split_policy = vitagene_cell::DivisionSplitPolicy {
            energy_child_share_q16: differentiation.division_energy_child_share_q16,
            matter_child_share_q16: differentiation.division_matter_child_share_q16,
        };
        let remaining_energy = i64::from(parent.energy_raw) - division_cost;
        let (parent_energy_after, child_energy_after) = split_policy.split_energy(remaining_energy);
        if child_energy_after < min_daughter
            || parent_energy_after.saturating_sub(extra_parent_cost) < min_daughter
        {
            self.counters.division_rejections += 1;
            return Ok(());
        }
        self.components.ensure_organism_capacity(1)?;
        let offspring = reproduce_genome(
            &mut self.genomes,
            parent.genome,
            &self.config.offspring,
            &mut self.rng_mutation,
        )?;
        let child_gene_count = self
            .genomes
            .get(offspring.genome_id)
            .ok_or(SimError::MissingGenome(offspring.genome_id))?
            .genes
            .len();
        let mode = differentiation.epigenome_inheritance;
        let (parent_epigenome_after, child_epigenome) = if differentiation.inherits_marks() {
            let parent_mask = self
                .vm_states
                .get(&parent_id)
                .map(|state| state.epigenome.clone())
                .unwrap_or_default();
            let prepared_parent = parent_mask.inherited_symmetric(parent_gene_count);
            match mode {
                vitagene_genevm::EpigenomeInheritanceMode::Reset => (None, None),
                vitagene_genevm::EpigenomeInheritanceMode::Symmetric => (
                    Some(prepared_parent.clone()),
                    Some(prepared_parent.inherited_symmetric(child_gene_count)),
                ),
                vitagene_genevm::EpigenomeInheritanceMode::Asymmetric => (
                    Some(prepared_parent.asymmetric_pole(parent_gene_count, direction_index, 0)),
                    Some(prepared_parent.asymmetric_pole(child_gene_count, direction_index, 1)),
                ),
            }
        } else {
            (None, None)
        };
        let world_ref = &self.world;
        let bodies_ref = &self.bodies;
        let has_space = |candidate: &Cell| -> bool {
            if candidate.position != position {
                return false;
            }
            let candidate_radius = radius_from_components(
                Fx::from_raw(candidate.b_raw.max(0)),
                Fx::from_raw(candidate.m_raw.max(0)),
                &physics,
            );
            if candidate_radius <= Fx::ZERO {
                return false;
            }
            let query_radius = candidate_radius.saturating_add(max_body_radius);
            !world_ref.any_cell_within_radius(
                candidate.position,
                query_radius,
                Some(parent_id),
                |other_id, dist_sq| {
                    let Some(body) = body_index.get(bodies_ref, other_id) else {
                        return false;
                    };
                    if !body.alive || body.id == parent_id {
                        return false;
                    }
                    let min_r = body.radius.saturating_add(candidate_radius);
                    let r = i128::from(min_r.raw());
                    r > 0 && dist_sq < r * r
                },
            )
        };
        let outcome = self.cells.divide_with_policy(
            parent_id,
            self.tick,
            offspring.genome_id,
            position,
            has_space,
            &self.config.cell,
            split_policy,
        );
        match outcome {
            Ok(outcome) => {
                let total_division_cost = division_cost
                    .checked_add(fidelity_cost)
                    .and_then(|cost| cost.checked_add(inheritance_cost))
                    .ok_or(SimError::Overflow("division cost"))?;
                self.heat_raw = self
                    .heat_raw
                    .checked_add(total_division_cost)
                    .ok_or(SimError::Overflow("heat"))?;
                self.counters.division_energy_spent_raw = self
                    .counters
                    .division_energy_spent_raw
                    .saturating_add(division_cost);
                self.counters.fidelity_energy_spent_raw = self
                    .counters
                    .fidelity_energy_spent_raw
                    .saturating_add(fidelity_cost);
                if differentiation.inherits_marks() {
                    self.counters.epigenome_inheritance_events =
                        self.counters.epigenome_inheritance_events.saturating_add(1);
                    self.counters.epigenome_inheritance_marks = self
                        .counters
                        .epigenome_inheritance_marks
                        .saturating_add(inheritance_marks as u64);
                    self.counters.epigenome_inheritance_energy_spent_raw = self
                        .counters
                        .epigenome_inheritance_energy_spent_raw
                        .saturating_add(inheritance_cost);
                }
                if differentiation.oriented_division {
                    self.counters.oriented_divisions =
                        self.counters.oriented_divisions.saturating_add(1);
                }
                self.counters.births += 1;
                self.counters.last_birth_tick = Some(self.tick);
                self.tick_capture.dividing_cells.insert(parent_id.raw());
                if offspring.mutated {
                    self.counters.mutation_events += 1;
                    if offspring.crossover_used {
                        self.counters.crossover_mutations += 1;
                    } else if let Some(kind) = offspring.mutation_kind {
                        self.counters.mutation_kind_counts[kind.index()] += 1;
                    }
                }
                let child = outcome.child;
                self.careers.record(parent_id, |c| {
                    credit(&mut c.division_raw, total_division_cost);
                    credit(&mut c.offspring, 1);
                    if offspring.mutated {
                        credit(&mut c.mutations, 1)
                    }
                });
                self.observe_birth(child.id, Some(parent_id));
                self.tick_capture.divisions.push(CapturedDivision {
                    tick: self.tick.get(),
                    parent_cell_id: parent_id.raw(),
                    child_cell_id: child.id.raw(),
                    parent_genome_id: parent.genome,
                    child_genome_id: child.genome,
                });
                if let Some(cell) = self.cells.get_mut(parent_id) {
                    cell.radius = parent_radius_after;
                    if self.config.ruleset.uses_v3_mechanics() {
                        // Positions are unchanged, so the spatial index is
                        // still valid. Later candidates must see the new body.
                        let index = self
                            .bodies
                            .binary_search_by_key(&parent_id, |body| body.id)
                            .map_err(|_| MorphogenesisError::UnknownCell(parent_id))?;
                        let body = &mut self.bodies[index];
                        body.mass = cell_mass(cell, &physics);
                        body.radius = cell_radius(cell, &physics);
                        cell.radius = body.radius;
                    }
                    if extra_parent_cost > 0 {
                        let cost = i32::try_from(extra_parent_cost)
                            .map_err(|_| SimError::Overflow("division extra cost"))?;
                        cell.energy_raw = cell.energy_raw.saturating_sub(cost);
                    }
                }
                if let Some(parent_mask) = parent_epigenome_after {
                    if let Some(state) = self.vm_states.get_mut(&parent_id) {
                        state.epigenome = parent_mask;
                    } else {
                        let mut state = VmState::new(0);
                        state.epigenome = parent_mask;
                        self.vm_states.insert(parent_id, state);
                    }
                }
                if let Some(cell) = self.cells.get_mut(child.id) {
                    cell.radius = daughter_radius;
                    cell.position = position;
                }
                let child_mass = cell_mass(&child, &physics);
                let body = spawn_daughter_body(child.id, position, daughter_radius, child_mass);
                self.insert_body_sorted(body);
                self.world
                    .insert_cell(child.id, position)
                    .map_err(|error| SimError::World(WorldError::Spatial(error)))?;
                let mut child_vm_state = VmState::new(0);
                if let Some(child_mask) = child_epigenome {
                    child_vm_state.epigenome = child_mask;
                }
                self.vm_states.insert(child.id, child_vm_state);
                self.pending_metabolic.remove(&child.id);
                let inherited_heading = self.heading_of(parent_id);
                self.headings.insert(child.id, inherited_heading);
                self.components.try_add_cell(child.id, self.tick)?;
                if gap.is_some() {
                    self.inherit_wounds(parent_id, child.id, position);
                    self.activity.entry(child.id).or_default().regrown = self.tick.get();
                }
                if offspring.mutated {
                    if !self.lineage.contains(parent.genome) {
                        let digest = self.genomes.get_digest(parent.genome);
                        self.lineage.add_root(
                            parent.genome,
                            Tick::ZERO,
                            parent_id,
                            FOUNDER_LINEAGE_ID,
                            digest,
                        )?;
                    }
                    let kind = offspring
                        .lineage_kind()
                        .unwrap_or(LineageMutationKind::Point);
                    let digest = self.genomes.get_digest(offspring.genome_id);
                    let lineage = self
                        .lineage
                        .record(parent.genome)
                        .map_or(FOUNDER_LINEAGE_ID, |r| r.lineage_id);
                    // Every mutated birth is its own lineage event, even when
                    // convergent mutation reuses an already-known GenomeId.
                    self.lineage.add_mutation(
                        offspring.genome_id,
                        &[parent.genome],
                        kind,
                        self.tick,
                        child.id,
                        lineage,
                        digest,
                    )?;
                    let _ = self.lineage.mark_extant(offspring.genome_id);
                } else {
                    let _ = self.lineage.mark_extant(offspring.genome_id);
                }
            }
            Err(_) => {
                self.counters.division_rejections += 1;
            }
        }
        Ok(())
    }
}
