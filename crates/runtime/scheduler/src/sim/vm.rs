use super::*;
use crate::actions::VmActionBatch;

// Most ordered maps already have one entry per live cell. Walk them in
// lockstep instead of searching each B-tree from its root for every cell.
// Preflight keeps sparse/legacy maps lazy and avoids traversing unbounded
// instruction history when archived records outnumber the live population.
enum CellSlots<'a, T> {
    Ordered(std::collections::btree_map::IterMut<'a, CellId, T>),
    ById(&'a mut BTreeMap<CellId, T>),
}

impl<'a, T> CellSlots<'a, T> {
    fn new(cells: &CellStore, map: &'a mut BTreeMap<CellId, T>) -> Self {
        if map.len() >= cells.len() && map.len() - cells.len() <= cells.len() {
            let mut keys = map.keys().copied().peekable();
            if cells.ids().all(|id| {
                while keys.next_if(|&key| key < id).is_some() {}
                keys.next_if_eq(&id).is_some()
            }) {
                return Self::Ordered(map.iter_mut());
            }
        }
        Self::ById(map)
    }

    fn next_slot(&mut self, id: CellId, create: impl FnOnce() -> T) -> Result<&mut T, SimError> {
        match self {
            Self::Ordered(entries) => entries
                .find(|&(&key, _)| key == id)
                .map(|(_, value)| value)
                .ok_or(SimError::Invariant("cell slots requested out of order")),
            Self::ById(map) => Ok(map.entry(id).or_insert_with(create)),
        }
    }
}

impl Simulation {
    // A single observer may read a neighbor that does not read anything
    // itself. If any live program can use kin, index all live cells before
    // a lane changes its mask. Do not walk the extinct genome archive.
    fn vm_kin_profiles(&self) -> KinProfileTable {
        if self.config.ruleset.uses_ecology()
            && self.cells.iter().any(|cell| {
                cell.is_alive()
                    && self
                        .genomes
                        .get_with_reads(cell.genome)
                        .is_some_and(|(_, reads)| reads_kin(reads))
            })
        {
            self.kin_profile_table()
        } else {
            BTreeMap::new()
        }
    }

    pub(super) fn vm_and_actions_phase(
        &mut self,
        observer: &mut impl StepProbe,
    ) -> Result<(), SimError> {
        if self.capture_plan.instruction_cells.is_empty() {
            #[cfg(feature = "virtual-cluster")]
            if observer.cluster().is_some() {
                return self.vm_and_actions_phase_parallel(observer);
            }
            #[cfg(test)]
            if execution_plan_tests::rayon_active() {
                return self.vm_and_actions_phase_parallel(observer);
            }
            if self.runtime.is_parallel() {
                return self.vm_and_actions_phase_parallel(observer);
            }
            return self.vm_and_actions_phase_fast(observer);
        }
        let tick = self.tick;
        let profile_table = self.kin_profile_table();
        let transmission_potentials = self.transmission_potentials();
        let transmission_receive_slot = self
            .config
            .transmission
            .enabled
            .then_some(self.config.transmission.receive_slot);
        let sensor_radius = self.config.mechanics.surface_sensor_radius;
        let ids: Vec<CellId> = self.cells.ids().collect();
        let mut outgoing_metabolic: Vec<ActionEnvelope> = Vec::new();
        let mut resolved: Vec<ActionEnvelope> = Vec::new();

        for id in ids {
            let Some(cell) = self.cells.get(id) else {
                continue;
            };
            if !cell.is_alive() {
                continue;
            }
            let genome_id = cell.genome;
            let energy_before = cell.energy_raw.max(0);
            let transmission_receive = transmission_receive_slot.map(|slot| {
                (
                    slot,
                    transmission_potentials.get(&cell.id).copied().unwrap_or(0),
                )
            });
            let inputs = sense_inputs_for_context(
                &self.world,
                cell,
                tick,
                self.config.ruleset,
                sensor_radius,
                self.config.mechanics.kin_relatedness_threshold_q16,
                Some(batch_relatedness(&profile_table, cell.id)),
                transmission_receive,
                Some(&self.obstructions),
                Some(&self.reinforcements),
                Some(tissue::TissueContext {
                    bonds: &self.bonds,
                    traces: &self.tissue,
                    cadence: self.config.cadence,
                }),
                SensorReads::ALL,
            );
            let capture_instructions = self.capture_plan.needs_instructions(id);
            let mut vm = self
                .vm_slot
                .take()
                .ok_or(SimError::Invariant("VM scratch slot missing"))?;
            vm.clear_trace();
            let state_slot = self.vm_states.entry(id).or_insert_with(|| VmState::new(0));
            std::mem::swap(&mut vm.state, state_slot);
            vm.state.fuel = energy_before;
            let (executed_instructions, faults, fuel_after) = {
                let Some(genome) = self.genomes.get(genome_id) else {
                    std::mem::swap(&mut vm.state, state_slot);
                    self.vm_slot = Some(vm);
                    return Err(SimError::MissingGenome(genome_id));
                };
                let (executed, faults) = if capture_instructions {
                    // Only subscribed cells (and cells targeted by active
                    // breakpoints) run through single-instruction stepping so
                    // debugger capture can compute per-instruction deltas. The
                    // VM tick still runs to its natural completed boundary.
                    let mut executed = 0u32;
                    let mut faults = 0u32;
                    let instruction_budget = self.config.vm.instructions_per_tick;
                    let mut last_promoter_reason: Option<SimV2PromoterReason> = None;
                    loop {
                        let before = vm.state.clone();
                        let executed_before = executed;
                        let outcome = vm.step_instruction(genome, &inputs, &mut self.action_buf);
                        if let Some(gene) = outcome.gene_activated {
                            last_promoter_reason =
                                Some(promoter_reason_for_activation(genome, gene));
                            self.tick_capture.activations.push(CapturedActivation {
                                cell_id: id.raw(),
                                gene_index: gene,
                            });
                        }
                        if outcome.executed {
                            executed = executed.saturating_add(1);
                            if outcome.fault {
                                faults = faults.saturating_add(1);
                            }
                            let budget_before = instruction_budget.saturating_sub(executed_before);
                            let budget_after = instruction_budget.saturating_sub(executed);
                            let entry = entry_from_step(
                                tick.get(),
                                id,
                                genome_id,
                                &before,
                                &vm.state,
                                &outcome,
                                budget_before,
                                budget_after,
                                last_promoter_reason.unwrap_or(SimV2PromoterReason::NotEvaluated),
                            );
                            self.tick_capture.entries.push(entry);
                        }
                        if outcome.tick_finished {
                            break;
                        }
                    }
                    (executed, faults)
                } else {
                    let report = vm.run_tick_summary(genome, &inputs, &mut self.action_buf);
                    (report.executed_instructions, report.faults)
                };
                let fuel_after = vm.state.fuel.max(0);
                std::mem::swap(&mut vm.state, state_slot);
                (executed, faults, fuel_after)
            };
            self.vm_slot = Some(vm);
            if let Some(cell) = self.cells.get_mut(id) {
                cell.energy_raw = fuel_after;
            }
            let spent = i64::from(energy_before).saturating_sub(i64::from(fuel_after));
            self.careers.record(id, |c| credit(&mut c.vm_raw, spent));
            if spent > 0 {
                self.heat_raw = self
                    .heat_raw
                    .checked_add(spent)
                    .ok_or(SimError::Overflow("heat"))?;
                self.counters.vm_energy_spent_raw =
                    self.counters.vm_energy_spent_raw.saturating_add(spent);
            }
            self.counters.vm_ticks += 1;
            self.counters.vm_instructions = self
                .counters
                .vm_instructions
                .saturating_add(u64::from(executed_instructions));
            self.vm_instructions_u128 = self
                .vm_instructions_u128
                .saturating_add(u128::from(executed_instructions));
            let scoped_instructions = self.instruction_counts.entry(id).or_insert(0);
            *scoped_instructions =
                scoped_instructions.saturating_add(u128::from(executed_instructions));
            self.counters.vm_faults = self.counters.vm_faults.saturating_add(u64::from(faults));

            if dormancy::asleep(self.config.ruleset, state_slot) {
                let intents = self.action_buf.as_slice();
                self.careers.intents(id, intents);
                self.counters.action_envelopes += intents.len() as u64;
                self.counters.action_rejected += intents.len() as u64;
                continue;
            }
            for (ordinal, intent) in self.action_buf.as_slice().iter().enumerate() {
                let ordinal = u16::try_from(ordinal).unwrap_or(u16::MAX);
                let envelope = ActionEnvelope::new(tick, id, ordinal, *intent);
                self.careers.intent(id, intent);
                self.counters.action_envelopes = self.counters.action_envelopes.saturating_add(1);
                if is_metabolic_intent(intent) {
                    outgoing_metabolic.push(envelope);
                } else {
                    resolved.push(envelope);
                }
            }
        }

        for envelope in outgoing_metabolic {
            let entry = self
                .pending_metabolic
                .entry(envelope.source_cell)
                .or_default();
            if entry.len() < PENDING_METABOLIC_LIMIT {
                entry.push(envelope);
            } else {
                self.counters.metabolic_rejected += 1;
            }
        }
        observer.completed(StepStage::GeneVm, self);
        self.obstructions.clear();
        self.resolve_action_batch(resolved)?;
        Ok(())
    }

    /// Deterministic multi-threaded VM hot path without debugger capture.
    ///
    /// Each chunk of canonically ordered live cells computes sensory inputs
    /// and executes its own GeneVM lanes against immutable world/genome/cell
    /// snapshots on a worker thread. Results are merged sequentially in
    /// canonical `CellId` order (chunk index, then lane order), so worker and
    /// chunk counts cannot affect state, counters, action order or hash.
    fn vm_and_actions_phase_parallel(
        &mut self,
        observer: &mut impl StepProbe,
    ) -> Result<(), SimError> {
        let tick = self.tick;
        let live_cells: Vec<&Cell> = self.cells.iter().filter(|cell| cell.is_alive()).collect();
        if live_cells.is_empty() {
            observer.completed(StepStage::GeneVm, self);
            return Ok(());
        }
        for cell in &live_cells {
            if !self.genomes.contains(cell.genome) {
                return Err(SimError::MissingGenome(cell.genome));
            }
        }
        let live_ids: Vec<CellId> = live_cells.iter().map(|cell| cell.id).collect();

        // Profiles depend on active genes. Read the masks before moving
        // VM states out to the worker lanes.
        let profile_table = self.vm_kin_profiles();

        // Extract VM states for live cells while preserving any extra entries
        // for non-live cells untouched, matching the sequential path.
        let old_states = std::mem::take(&mut self.vm_states);
        let mut states: Vec<VmState> = Vec::with_capacity(live_ids.len());
        let mut extras: Vec<(CellId, VmState)> = Vec::new();
        let mut live_pos = 0usize;
        for (id, state) in old_states {
            while live_pos < live_ids.len() && live_ids[live_pos] < id {
                states.push(VmState::new(0));
                live_pos += 1;
            }
            if live_pos < live_ids.len() && live_ids[live_pos] == id {
                states.push(state);
                live_pos += 1;
            } else {
                extras.push((id, state));
            }
        }
        while live_pos < live_ids.len() {
            states.push(VmState::new(0));
            live_pos += 1;
        }

        let chunk_size = self.runtime.chunk_size.max(1) as usize;
        let workers = self.runtime.workers.max(1) as usize;
        let chunk_count = live_ids.len().div_ceil(chunk_size);
        let effective_workers = workers.min(chunk_count.max(1));
        let mut buckets: Vec<Vec<VmChunkTask<'_>>> =
            (0..effective_workers).map(|_| Vec::new()).collect();
        {
            let mut cell_chunks = live_cells.chunks(chunk_size);
            let mut state_chunks = states.chunks_mut(chunk_size);
            for chunk_index in 0..chunk_count {
                let cells = cell_chunks.next().expect("cell chunk present");
                let state_slice = state_chunks.next().expect("state chunk present");
                buckets[chunk_index % effective_workers].push(VmChunkTask {
                    index: chunk_index,
                    cells,
                    states: state_slice,
                });
            }
        }

        let world = &self.world;
        let genomes = &self.genomes;
        let vm_config = &self.config.vm;
        let ruleset = self.config.ruleset;
        let sensor_radius = self.config.mechanics.surface_sensor_radius;
        let kin_relatedness_threshold_q16 = self.config.mechanics.kin_relatedness_threshold_q16;
        let profile_table_ref = &profile_table;
        let transmission_potentials = self.transmission_potentials();
        let transmission_potentials_ref = &transmission_potentials;
        let obstructions = &self.obstructions;
        let tissue = tissue::TissueContext {
            bonds: &self.bonds,
            traces: &self.tissue,
            cadence: self.config.cadence,
        };
        let transmission_receive_slot = self
            .config
            .transmission
            .enabled
            .then_some(self.config.transmission.receive_slot);
        let mut outputs = std::thread::scope(|scope| -> Result<Vec<VmChunkOutput>, SimError> {
            let surface = SurfaceSenseContext {
                sensor_radius,
                kin_relatedness_threshold_q16,
                profiles: profile_table_ref,
                transmission_receive_slot,
                transmission_potentials: transmission_potentials_ref,
                obstructions,
                reinforcements: &self.reinforcements,
                tissue,
            };
            #[cfg(feature = "virtual-cluster")]
            if let Some(cluster) = observer.cluster() {
                return virtual_cluster::dispatch(
                    cluster,
                    world,
                    tick,
                    buckets,
                    genomes,
                    vm_config,
                    |cell, reads| surface.sense(world, cell, tick, ruleset, reads),
                );
            }
            let execute = move |bucket| {
                run_vm_chunk_tasks(bucket, world, genomes, vm_config, ruleset, tick, surface)
            };
            #[cfg(test)]
            if execution_plan_tests::rayon_active() {
                return Ok(execution_plan_tests::dispatch(buckets, execute));
            }
            let mut handles = Vec::with_capacity(effective_workers);
            for bucket in buckets {
                handles.push(scope.spawn(move || execute(bucket)));
            }
            let mut all = Vec::new();
            for handle in handles {
                match handle.join() {
                    Ok(mut chunk_outputs) => all.append(&mut chunk_outputs),
                    Err(_) => return Err(SimError::Invariant("parallel VM worker panicked")),
                }
            }
            Ok(all)
        })?;
        drop(live_cells);
        outputs.sort_by_key(|output| output.chunk_index);

        // Rebuild the VM-state map in canonical CellId order from extras and
        // processed live states.
        let mut merged: Vec<(CellId, VmState)> = Vec::with_capacity(live_ids.len() + extras.len());
        let mut extras_iter = extras.into_iter().peekable();
        for (id, state) in live_ids.iter().copied().zip(states) {
            while let Some((extra_id, _)) = extras_iter.peek() {
                if *extra_id < id {
                    let (extra_id, extra_state) = extras_iter.next().expect("peeked extra");
                    merged.push((extra_id, extra_state));
                } else {
                    break;
                }
            }
            merged.push((id, state));
        }
        for (id, state) in extras_iter {
            merged.push((id, state));
        }
        self.vm_states = merged.into_iter().collect();

        let mut resolved = VmActionBatch::default();
        for output in outputs {
            let base = output.chunk_index * chunk_size;
            let mut action_cursor = 0usize;
            for (local, lane) in output.lanes.iter().enumerate() {
                let global_index = base + local;
                let id = live_ids[global_index];
                let energy_before = {
                    let cell = self.cells.get_mut(id).ok_or(SimError::MissingCell(id))?;
                    let energy_before = cell.energy_raw.max(0);
                    cell.energy_raw = lane.fuel_after;
                    energy_before
                };
                let spent = i64::from(energy_before).saturating_sub(i64::from(lane.fuel_after));
                self.careers.record(id, |c| credit(&mut c.vm_raw, spent));
                if spent > 0 {
                    self.heat_raw = self
                        .heat_raw
                        .checked_add(spent)
                        .ok_or(SimError::Overflow("heat"))?;
                    self.counters.vm_energy_spent_raw =
                        self.counters.vm_energy_spent_raw.saturating_add(spent);
                }
                self.counters.vm_ticks += 1;
                self.counters.vm_instructions = self
                    .counters
                    .vm_instructions
                    .saturating_add(u64::from(lane.executed_instructions));
                self.vm_instructions_u128 = self
                    .vm_instructions_u128
                    .saturating_add(u128::from(lane.executed_instructions));
                let scoped_instructions = self.instruction_counts.entry(id).or_insert(0);
                *scoped_instructions =
                    scoped_instructions.saturating_add(u128::from(lane.executed_instructions));
                self.counters.vm_faults = self
                    .counters
                    .vm_faults
                    .saturating_add(u64::from(lane.faults));

                let count = lane.action_count as usize;
                let action_slice = &output.actions[action_cursor..action_cursor + count];
                action_cursor += count;
                self.careers.intents(id, action_slice);
                if self.is_dormant(id) {
                    self.counters.action_envelopes += count as u64;
                    self.counters.action_rejected += count as u64;
                    continue;
                }
                let mut pending_entry: Option<&mut Vec<ActionEnvelope>> = None;
                for (ordinal, intent) in action_slice.iter().enumerate() {
                    let ordinal = u16::try_from(ordinal).unwrap_or(u16::MAX);
                    let envelope = ActionEnvelope::new(tick, id, ordinal, *intent);
                    self.counters.action_envelopes =
                        self.counters.action_envelopes.saturating_add(1);
                    if is_metabolic_intent(intent) {
                        let entry = match pending_entry {
                            Some(ref mut existing) => &mut **existing,
                            None => {
                                let inserted =
                                    self.pending_metabolic.entry(id).or_insert_with(|| {
                                        Vec::with_capacity(PENDING_METABOLIC_LIMIT.min(12))
                                    });
                                pending_entry = Some(inserted);
                                pending_entry.as_mut().expect("entry just inserted")
                            }
                        };
                        if entry.len() < PENDING_METABOLIC_LIMIT {
                            entry.push(envelope);
                        } else {
                            self.counters.metabolic_rejected += 1;
                        }
                    } else {
                        resolved.push(envelope);
                    }
                }
            }
        }

        observer.completed(StepStage::GeneVm, self);
        self.obstructions.clear();
        self.resolve_ordered_actions(resolved.ordered())?;
        Ok(())
    }

    /// Sequential VM hot path without debugger capture. Iterates the cell
    /// store directly in canonical `CellId` order, avoiding per-cell map
    /// lookups for cell fields and energy write-back.
    fn vm_and_actions_phase_fast(&mut self, observer: &mut impl StepProbe) -> Result<(), SimError> {
        let tick = self.tick;
        let profile_table = self.vm_kin_profiles();
        let transmission_potentials = self.transmission_potentials();
        let transmission_receive_slot = self
            .config
            .transmission
            .enabled
            .then_some(self.config.transmission.receive_slot);
        let sensor_radius = self.config.mechanics.surface_sensor_radius;
        let mut resolved = VmActionBatch::default();

        let mut states = CellSlots::new(&self.cells, &mut self.vm_states);
        let mut instructions = CellSlots::new(&self.cells, &mut self.instruction_counts);
        let mut metabolic = CellSlots::new(&self.cells, &mut self.pending_metabolic);
        for cell in self.cells.iter_mut() {
            if !cell.is_alive() {
                continue;
            }
            let id = cell.id;
            let genome_id = cell.genome;
            let energy_before = cell.energy_raw.max(0);
            let (genome, reads) = self
                .genomes
                .get_with_reads(genome_id)
                .ok_or(SimError::MissingGenome(genome_id))?;
            let transmission_receive =
                transmission_receive_slot
                    .filter(|_| reads.signals())
                    .map(|slot| {
                        (
                            slot,
                            transmission_potentials.get(&cell.id).copied().unwrap_or(0),
                        )
                    });
            let inputs = sense_inputs_for_context(
                &self.world,
                cell,
                tick,
                self.config.ruleset,
                sensor_radius,
                self.config.mechanics.kin_relatedness_threshold_q16,
                reads_kin(reads).then(|| batch_relatedness(&profile_table, cell.id)),
                transmission_receive,
                Some(&self.obstructions),
                Some(&self.reinforcements),
                Some(tissue::TissueContext {
                    bonds: &self.bonds,
                    traces: &self.tissue,
                    cadence: self.config.cadence,
                }),
                reads,
            );
            let vm = self
                .vm_slot
                .as_mut()
                .ok_or(SimError::Invariant("VM scratch slot missing"))?;
            vm.clear_trace();
            let (executed_instructions, faults, fuel_after, asleep) = {
                let state_slot = states.next_slot(id, || VmState::new(0))?;
                std::mem::swap(&mut vm.state, state_slot);
                vm.state.fuel = energy_before;
                let report = vm.run_tick_summary(genome, &inputs, &mut self.action_buf);
                let fuel_after = vm.state.fuel.max(0);
                std::mem::swap(&mut vm.state, state_slot);
                (
                    report.executed_instructions,
                    report.faults,
                    fuel_after,
                    dormancy::asleep(self.config.ruleset, state_slot),
                )
            };
            cell.energy_raw = fuel_after;
            let spent = i64::from(energy_before).saturating_sub(i64::from(fuel_after));
            self.careers.record(id, |c| credit(&mut c.vm_raw, spent));
            if spent > 0 {
                self.heat_raw = self
                    .heat_raw
                    .checked_add(spent)
                    .ok_or(SimError::Overflow("heat"))?;
                self.counters.vm_energy_spent_raw =
                    self.counters.vm_energy_spent_raw.saturating_add(spent);
            }
            self.counters.vm_ticks += 1;
            self.counters.vm_instructions = self
                .counters
                .vm_instructions
                .saturating_add(u64::from(executed_instructions));
            self.vm_instructions_u128 = self
                .vm_instructions_u128
                .saturating_add(u128::from(executed_instructions));
            let scoped_instructions = instructions.next_slot(id, || 0)?;
            *scoped_instructions =
                scoped_instructions.saturating_add(u128::from(executed_instructions));
            self.counters.vm_faults = self.counters.vm_faults.saturating_add(u64::from(faults));

            self.careers.intents(id, self.action_buf.as_slice());
            if asleep {
                self.counters.action_envelopes += self.action_buf.as_slice().len() as u64;
                self.counters.action_rejected += self.action_buf.as_slice().len() as u64;
                continue;
            }
            let mut pending_entry: Option<&mut Vec<ActionEnvelope>> = None;
            for (ordinal, intent) in self.action_buf.as_slice().iter().enumerate() {
                let ordinal = u16::try_from(ordinal).unwrap_or(u16::MAX);
                let envelope = ActionEnvelope::new(tick, id, ordinal, *intent);
                self.counters.action_envelopes = self.counters.action_envelopes.saturating_add(1);
                if is_metabolic_intent(intent) {
                    let entry = match pending_entry {
                        Some(ref mut existing) => &mut **existing,
                        None => {
                            let inserted = metabolic.next_slot(id, || {
                                Vec::with_capacity(PENDING_METABOLIC_LIMIT.min(12))
                            })?;
                            pending_entry = Some(inserted);
                            pending_entry.as_mut().expect("entry just inserted")
                        }
                    };
                    if entry.len() < PENDING_METABOLIC_LIMIT {
                        entry.push(envelope);
                    } else {
                        self.counters.metabolic_rejected += 1;
                    }
                } else {
                    resolved.push(envelope);
                }
            }
        }

        observer.completed(StepStage::GeneVm, self);
        self.obstructions.clear();
        self.resolve_ordered_actions(resolved.ordered())?;
        Ok(())
    }
}
