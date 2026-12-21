use super::*;

/// End markers for the optional benchmark observer. The step owns no clock,
/// retains no observer and accepts no return value from it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum StepStage {
    /// Preflight and cyclic field levels.
    Setup,
    Environment,
    /// Includes sensing and building the per-cell action queues.
    GeneVm,
    /// Sorting and resolving non-metabolic actions.
    Actions,
    Transmission,
    Metabolism,
    BondUpkeep,
    Physics,
    Evolution,
    Analytics,
}

// Statically dispatched. In normal builds this only forwards the benchmark
// marker (or the empty closure in step), with no plan in authoritative state.
pub(super) trait StepProbe {
    fn completed(&mut self, stage: StepStage, sim: &Simulation);

    #[cfg(feature = "virtual-cluster")]
    fn cluster(&mut self) -> Option<virtual_cluster::Link<'_>> {
        None
    }

    #[cfg(feature = "virtual-cluster")]
    fn regions(&mut self) -> Option<&mut dyn regions::RegionExecutor> {
        None
    }
}

impl<F: FnMut(StepStage)> StepProbe for F {
    fn completed(&mut self, stage: StepStage, _: &Simulation) {
        self(stage);
    }
}

impl Simulation {
    /// Advances the simulation by one processed base tick.
    ///
    /// Debugger capture (`tick_capture`) is cleared at the start of every step
    /// and also discarded when the step fails, so partial mid-tick captures
    /// never escape to the host.
    pub fn step(&mut self) -> Result<(), SimError> {
        self.step_impl(&mut |_| {})
    }

    /// Reports completed stages in execution order on the caller thread.
    /// Skipped stages emit no marker. Discard samples if the step fails.
    #[cfg(feature = "phase-timings")]
    pub fn step_observed(&mut self, mut observer: impl FnMut(StepStage)) -> Result<(), SimError> {
        self.step_impl(&mut observer)
    }

    pub(super) fn step_impl(&mut self, observer: &mut impl StepProbe) -> Result<(), SimError> {
        self.tick_capture = TickCapture::default();
        self.gas_activity.clear();
        let next = self.tick.checked_next().ok_or(SimError::TickOverflow)?;
        self.ensure_tick_organism_ids(next)?;
        let result = self.step_inner(next, observer);
        if result.is_err() {
            self.tick_capture = TickCapture::default();
            self.gas_activity.clear();
        }
        result
    }

    // With no merges, S new split IDs and E extinctions after D deaths
    // satisfy C + S - E <= N - D. Each extinction costs a distinct death.
    // This also bounds ordered removals with intermediate fragments.
    pub(super) fn split_id_bound(&self) -> Result<u64, SimError> {
        let cells = self.components.cell_count();
        let components = self.components.component_count();
        let bound = cells
            .checked_sub(components)
            .ok_or(SimError::Invariant("more organisms than tracked cells"))?;
        Ok(bound as u64)
    }

    fn ensure_tick_organism_ids(&self, next: Tick) -> Result<(), SimError> {
        let cadence = self.config.cadence;
        let vm_due = cadence.is_due(next, cadence.genevm_hz);
        let cells = self.cells.len() as u64;
        // A single attachment phase selects disjoint mutual pairs. Each
        // successful merge can enable at most one extra split later.
        let merges = if vm_due { cells / 2 } else { 0 };
        // Each surviving parent divides at most once. With K survivors,
        // births <= min(K, max_cells - K), even when deaths free slots
        // in an initially full world. Without VM only queued requests count.
        let births = if cadence.is_due(next, cadence.evolution_hz) {
            let candidates = if vm_due {
                cells
            } else {
                self.divide_requests.len() as u64
            };
            candidates
                .min(cells)
                .min(u64::from(self.config.max_cells) / 2)
        } else {
            0
        };
        let required = self
            .split_id_bound()?
            .checked_add(merges)
            .and_then(|count| count.checked_add(births))
            .ok_or(MorphogenesisError::OrganismIdExhausted)?;
        self.components.ensure_organism_capacity(required)?;
        Ok(())
    }

    fn step_inner(&mut self, next: Tick, observer: &mut impl StepProbe) -> Result<(), SimError> {
        self.tick = next;
        if self.config.ruleset.uses_straits() {
            self.apply_straits_currents(next);
        }
        if self.config.ruleset.uses_seasonal_ecology() {
            self.apply_seasonal_light(next);
        } else if let Some(cycle) = self.config.light_cycle {
            self.world
                .fill_field(FieldChannel::Light, Fx::from_raw(cycle.level_raw_at(next)));
        }
        if let Some(cycle) = self.config.abiotic.temperature_cycle {
            self.world.fill_field(
                FieldChannel::Temperature,
                Fx::from_raw(cycle.level_raw_at(next)),
            );
        }
        let cadence = self.config.cadence;
        observer.completed(StepStage::Setup, self);
        // A test-only phase probe pinpoints the first differing computation.
        macro_rules! phase {
            ($name:ident, $stage:ident $(, $arg:expr)?) => {{
                self.$name($($arg)?)?;
                observer.completed(StepStage::$stage, self);
                #[cfg(test)]
                execution_plan_tests::observe(self, stringify!($name));
            }};
        }
        if cadence.is_due(next, cadence.environment_hz) {
            phase!(environment_phase, Environment, &mut *observer);
        }
        if cadence.is_due(next, cadence.genevm_hz) {
            phase!(vm_and_actions_phase, Actions, &mut *observer);
        }
        phase!(transmission_phase, Transmission);
        phase!(metabolism_phase, Metabolism);
        phase!(bond_upkeep_phase, BondUpkeep);
        if cadence.is_due(next, cadence.physics_hz) {
            phase!(physics_phase, Physics, &mut *observer);
        }
        if cadence.is_due(next, cadence.evolution_hz) {
            phase!(evolution_phase, Evolution);
        }
        self.refresh_tissue();
        if cadence.is_due(next, cadence.statistics_hz) {
            phase!(statistics_phase, Analytics);
        }
        self.counters.ticks_stepped = self.counters.ticks_stepped.saturating_add(1);
        Ok(())
    }

    /// Steps `ticks` base ticks sequentially.
    pub fn run_ticks(&mut self, ticks: u64) -> Result<(), SimError> {
        for _ in 0..ticks {
            self.step()?;
        }
        Ok(())
    }

    pub(super) fn environment_phase(
        &mut self,
        _observer: &mut impl StepProbe,
    ) -> Result<(), SimError> {
        #[cfg(feature = "virtual-cluster")]
        let report = match _observer.regions() {
            Some(executor) => regional_fields::step(
                &mut self.chemistry,
                &mut self.world,
                self.tick.get(),
                executor,
            )?,
            None => self.chemistry.step(&mut self.world)?,
        };
        #[cfg(not(feature = "virtual-cluster"))]
        let report = self.chemistry.step(&mut self.world)?;
        if !report.is_conserved() {
            return Err(SimError::ChemistryNotConserved {
                tick: self.tick,
                imbalance_raw: report.max_abs_imbalance_raw(),
            });
        }
        self.migrate_nutrients();
        for channel in [FieldChannel::Nutrients, FieldChannel::Toxins] {
            let sink = report.audit(channel).sink_raw;
            if sink != 0 {
                self.matter_decay_sink_raw = self
                    .matter_decay_sink_raw
                    .checked_add(sink)
                    .ok_or(SimError::Overflow("matter decay sink"))?;
            }
        }
        if self.config.ruleset.uses_ecology() {
            self.abiotic_decomposition_step()?;
        }
        if self.config.ruleset.uses_photooxidation() {
            self.photooxidation_step()?;
        }
        self.counters.chemistry_steps += 1;
        self.last_chemistry_report = Some(report);
        Ok(())
    }
}
