use super::*;

impl Simulation {
    /// Advances the simulation by one processed base tick.
    ///
    /// Debugger capture (`tick_capture`) is cleared at the start of every step
    /// and also discarded when the step fails, so partial mid-tick captures
    /// never escape to the host.
    pub fn step(&mut self) -> Result<(), SimError> {
        self.tick_capture = TickCapture::default();
        let result = self.step_inner();
        if result.is_err() {
            self.tick_capture = TickCapture::default();
        }
        result
    }

    pub(super) fn step_inner(&mut self) -> Result<(), SimError> {
        let next = self.tick.checked_next().ok_or(SimError::TickOverflow)?;
        self.tick = next;
        if let Some(cycle) = self.config.light_cycle {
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
        // A test-only phase probe pinpoints the first differing computation.
        macro_rules! phase {
            ($name:ident) => {{
                self.$name()?;
                #[cfg(test)]
                execution_plan_tests::observe(self, stringify!($name));
            }};
        }
        if cadence.is_due(next, cadence.environment_hz) {
            phase!(environment_phase);
        }
        if cadence.is_due(next, cadence.genevm_hz) {
            phase!(vm_and_actions_phase);
        }
        phase!(transmission_phase);
        phase!(metabolism_phase);
        phase!(bond_upkeep_phase);
        if cadence.is_due(next, cadence.physics_hz) {
            phase!(physics_phase);
        }
        if cadence.is_due(next, cadence.evolution_hz) {
            phase!(evolution_phase);
        }
        if cadence.is_due(next, cadence.statistics_hz) {
            phase!(statistics_phase);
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

    pub(super) fn environment_phase(&mut self) -> Result<(), SimError> {
        let report = self.chemistry.step(&mut self.world)?;
        if !report.is_conserved() {
            return Err(SimError::ChemistryNotConserved {
                tick: self.tick,
                imbalance_raw: report.max_abs_imbalance_raw(),
            });
        }
        for channel in [FieldChannel::Nutrients, FieldChannel::Toxins] {
            let sink = report.audit(channel).sink_raw;
            if sink != 0 {
                self.matter_decay_sink_raw = self
                    .matter_decay_sink_raw
                    .checked_add(sink)
                    .ok_or(SimError::Overflow("matter decay sink"))?;
            }
        }
        if self.config.ruleset == crate::Ruleset::Ecology {
            self.abiotic_decomposition_step()?;
        }
        self.counters.chemistry_steps += 1;
        self.last_chemistry_report = Some(report);
        Ok(())
    }
}
