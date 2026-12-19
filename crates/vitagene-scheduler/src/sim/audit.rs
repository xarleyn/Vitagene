use super::*;

impl Simulation {
    pub(super) fn statistics_phase(&mut self) -> Result<(), SimError> {
        let tick = self.tick;
        let mut observations: Vec<CellObservation> = Vec::with_capacity(self.cells.len());
        for cell in self.cells.iter() {
            let organism_id = self
                .components
                .component_of(cell.id)
                .unwrap_or(OrganismId(cell.id.raw()));
            let kind = if crate::config::differentiation_config_is_default(&self.config) {
                0
            } else {
                self.differentiation_state(cell.id)
                    .map(|marker| marker.kind_tag())
                    .unwrap_or(0)
            };
            observations.push(CellObservation {
                cell_id: cell.id,
                genome_id: cell.genome,
                organism_id,
                birth_depth: cell.birth_depth,
                energy: Fx::from_raw(cell.energy_raw),
                age: cell.age_at(tick),
                kind,
            });
        }
        let mut field_totals: Vec<FieldTotal> = Vec::with_capacity(FieldChannel::COUNT);
        for channel in FieldChannel::ALL {
            let raw = self
                .world
                .field_total_raw(channel)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            field_totals.push(FieldTotal {
                field_id: channel.index() as u16,
                total: Fx::from_raw(raw),
            });
        }
        let sample =
            PopulationSample::from_cells(tick, observations).with_field_totals(&field_totals);
        let metrics = PopulationMetrics::from_sample(&sample);
        self.metrics.record_metrics(&metrics);
        self.last_metrics = Some(metrics);
        self.counters.stats_samples += 1;
        Ok(())
    }

    pub(super) fn compute_totals(&self) -> Totals {
        let mut matter = [0i64; MATTER_RESOURCE_COUNT];
        let mut matter_cells = 0i64;
        let mut free_energy = 0i64;
        let phenotype = self.config.phenotype;
        for cell in self.cells.iter() {
            let wall = cell.envelope_mass_raw(&phenotype);
            matter[0] += i64::from(cell.n_raw);
            matter[1] += i64::from(cell.f_raw);
            matter[2] += i64::from(cell.b_raw);
            matter[3] += i64::from(cell.m_raw) + wall;
            matter[4] += i64::from(cell.d_raw);
            matter[5] += i64::from(cell.x_raw);
            matter_cells += i64::from(cell.n_raw)
                + i64::from(cell.f_raw)
                + i64::from(cell.b_raw)
                + i64::from(cell.m_raw)
                + wall
                + i64::from(cell.d_raw)
                + i64::from(cell.x_raw);
            free_energy += i64::from(cell.energy_raw);
        }
        let fields_n = self.world.field_total_raw(FieldChannel::Nutrients);
        let fields_x = self.world.field_total_raw(FieldChannel::Toxins);
        matter[0] += fields_n;
        matter[5] += fields_x;
        let organic_fuel_total: i64 = self.organic_fuel.iter().copied().sum();
        let detritus_pool: i64 = self.organic_detritus.iter().copied().sum();
        matter[1] += organic_fuel_total;
        matter[4] += detritus_pool;
        let matter_fields = fields_n + fields_x;
        let matter_organic = organic_fuel_total + detritus_pool;
        let mut total_matter = 0i64;
        for raw in matter {
            total_matter += raw;
        }
        let weighted_matter = weighted_matter_of(&matter);
        let potential = potential_from_weighted_matter(weighted_matter);
        Totals {
            matter,
            matter_cells,
            matter_fields,
            matter_organic,
            detritus_pool,
            free_energy,
            weighted_matter,
            potential,
            total_matter,
        }
    }

    pub(super) fn compute_bounds(&self) -> Option<WorldBounds> {
        let mut iter = self.cells.iter();
        let first = iter.next()?;
        let r = i64::from(first.radius.raw().max(0));
        let mut min_x = i64::from(first.position.x.raw()) - r;
        let mut max_x = i64::from(first.position.x.raw()) + r;
        let mut min_y = i64::from(first.position.y.raw()) - r;
        let mut max_y = i64::from(first.position.y.raw()) + r;
        let mut max_radius = i64::from(first.radius.raw().max(0));
        for cell in iter {
            let r = i64::from(cell.radius.raw().max(0));
            let x = i64::from(cell.position.x.raw());
            let y = i64::from(cell.position.y.raw());
            min_x = min_x.min(x - r);
            max_x = max_x.max(x + r);
            min_y = min_y.min(y - r);
            max_y = max_y.max(y + r);
            max_radius = max_radius.max(r);
        }
        let clamp = |value: i64| value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        Some(WorldBounds {
            min_x_raw: clamp(min_x),
            min_y_raw: clamp(min_y),
            max_x_raw: clamp(max_x),
            max_y_raw: clamp(max_y),
            max_radius_raw: clamp(max_radius),
        })
    }

    /// Computes the exact matter and energy conservation audit for the
    /// current committed tick.
    pub fn audit(&self) -> BalanceAudit {
        let totals = self.compute_totals();
        debug_assert_eq!(
            self.weighted_matter_sum, totals.weighted_matter,
            "derived weighted matter cache out of sync"
        );
        let matter_residual = totals
            .total_matter
            .saturating_add(self.matter_decay_sink_raw)
            .saturating_sub(self.initial_matter_raw)
            .saturating_sub(self.external_matter_input_raw);
        let energy_pool = totals.free_energy.saturating_add(totals.potential);
        let energy_residual = self
            .initial_energy_pool_raw
            .saturating_add(self.external_energy_input_raw)
            .saturating_sub(energy_pool)
            .saturating_sub(self.heat_raw);
        BalanceAudit {
            tick: self.tick,
            live_cells: u32::try_from(self.cells.len()).unwrap_or(u32::MAX),
            matter_by_resource: totals.matter,
            matter_cells_raw: totals.matter_cells,
            matter_fields_raw: totals.matter_fields,
            matter_organic_raw: totals.matter_organic,
            matter_detritus_pool_raw: totals.detritus_pool,
            matter_total_raw: totals.total_matter,
            matter_initial_raw: self.initial_matter_raw,
            external_matter_input_raw: self.external_matter_input_raw,
            matter_decay_sink_raw: self.matter_decay_sink_raw,
            matter_residual_raw: matter_residual,
            cell_free_energy_raw: totals.free_energy,
            potential_raw: totals.potential,
            energy_pool_raw: energy_pool,
            initial_energy_pool_raw: self.initial_energy_pool_raw,
            external_energy_input_raw: self.external_energy_input_raw,
            heat_raw: self.heat_raw,
            energy_residual_raw: energy_residual,
            balanced: matter_residual == 0 && energy_residual == 0,
            bounds: self.compute_bounds(),
        }
    }

    /// Builds the compact CLI/status summary (audit + counters + metrics).
    pub fn summary(&self) -> SimSummary {
        let audit = self.audit();
        SimSummary {
            tick: self.tick,
            live_cells: audit.live_cells,
            births: self.counters.births,
            deaths: self.counters.deaths,
            genomes: self.genomes.len(),
            lineage_nodes: self.lineage.len(),
            bonds: self.bonds.len(),
            free_energy_raw: audit.cell_free_energy_raw,
            matter_total_raw: audit.matter_total_raw,
            heat_raw: audit.heat_raw,
            external_energy_input_raw: audit.external_energy_input_raw,
            matter_residual_raw: audit.matter_residual_raw,
            energy_residual_raw: audit.energy_residual_raw,
            balanced: audit.balanced,
            bounds: audit.bounds,
            last_birth_tick: self.counters.last_birth_tick,
            median_birth_depth_raw: self
                .last_metrics
                .as_ref()
                .and_then(|metrics| metrics.median_birth_depth)
                .map(|value| value.raw()),
            max_birth_depth: self
                .last_metrics
                .as_ref()
                .and_then(|metrics| metrics.max_birth_depth),
            surface_compatibility_rejections: self.counters.surface_compatibility_rejections,
        }
    }

    /// Recomputes the derived weighted-matter cache from authoritative state.
    pub(crate) fn recompute_weighted_matter_sum(&self) -> i128 {
        self.compute_totals().weighted_matter
    }

    /// Current committed tick (0 at construction).
    pub fn tick(&self) -> Tick {
        self.tick
    }

    /// Simulation configuration.
    pub fn config(&self) -> &SimConfig {
        &self.config
    }

    /// Cadence configuration (convenience).
    pub fn cadence(&self) -> &CadenceConfig {
        &self.config.cadence
    }

    /// Current ephemeral execution plan (workers/chunking).
    pub fn execution_runtime(&self) -> ExecutionRuntime {
        self.runtime
    }

    /// Replaces the ephemeral execution plan. Placement is not part of
    /// authoritative state, `state_hash`, checkpoints or replay.
    pub fn set_execution_runtime(&mut self, runtime: ExecutionRuntime) -> Result<(), SimError> {
        runtime.validate()?;
        self.runtime = runtime;
        Ok(())
    }

    /// Convenience setter for the worker count, preserving chunk size.
    pub fn set_workers(&mut self, workers: u32) -> Result<(), SimError> {
        let mut runtime = self.runtime;
        runtime.workers = workers;
        self.set_execution_runtime(runtime)
    }

    /// World fields, flow field and spatial index.
    pub fn world(&self) -> &World {
        &self.world
    }

    /// Cell store in ascending `CellId` order.
    pub fn cells(&self) -> &CellStore {
        &self.cells
    }

    /// Physics bodies sorted by `CellId`.
    pub fn bodies(&self) -> &[PhysicsBody] {
        &self.bodies
    }

    /// Active bond store.
    pub fn bonds(&self) -> &BondStore {
        &self.bonds
    }

    /// Interned genome store.
    pub fn genomes(&self) -> &GenomeStore {
        &self.genomes
    }

    /// Chemistry driver and cumulative sinks.
    pub fn chemistry(&self) -> &Chemistry {
        &self.chemistry
    }

    /// Validated v1 reaction catalog.
    pub fn catalog(&self) -> &ReactionCatalog {
        &self.catalog
    }

    /// Connected-component tracker (derived stable organism IDs).
    pub fn components(&self) -> &ComponentTracker {
        &self.components
    }

    /// Lineage DAG of genome origins and mutations.
    pub fn lineage(&self) -> &LineageGraph {
        &self.lineage
    }

    /// Scheduler counters (births, deaths, rejections, phase counts).
    pub fn counters(&self) -> &SimCounters {
        &self.counters
    }

    /// Number of active reinforcement entries (including not-yet-swept ones).
    pub fn active_reinforcement_count(&self) -> usize {
        self.reinforcements.len()
    }

    /// Analytics metrics time series.
    pub fn metrics(&self) -> &MetricsTimeSeries {
        &self.metrics
    }

    /// Most recent 1 Hz population metrics sample, if any.
    pub fn last_metrics(&self) -> Option<&PopulationMetrics> {
        self.last_metrics.as_ref()
    }

    /// Replay external-input journal (seeded with the genesis scenario record).
    pub fn replay_log(&self) -> &ReplayLog {
        &self.replay
    }

    /// Canonical BLAKE3-256 digest of the genesis roster record
    /// (`ExternalInputKind::ScenarioChange` at sequence zero).
    pub fn genesis_digest(&self) -> [u8; 32] {
        match self.replay.record_at(0) {
            Some(record) if record.payload.len() == 32 => {
                let mut out = [0u8; 32];
                out.copy_from_slice(&record.payload);
                out
            }
            Some(record) => *blake3::hash(&record.payload).as_bytes(),
            None => *blake3::hash(b"").as_bytes(),
        }
    }

    /// Lowercase hex encoding of [`Simulation::genesis_digest`].
    pub fn genesis_digest_hex(&self) -> String {
        let mut out = String::with_capacity(64);
        use std::fmt::Write as _;
        for byte in self.genesis_digest() {
            let _ = write!(out, "{byte:02x}");
        }
        out
    }

    /// Per-cell GeneVM architectural state at the last VM tick, if live.
    pub fn vm_state(&self, id: CellId) -> Option<&VmState> {
        self.vm_states.get(&id)
    }

    /// Installs the debugger capture plan used by subsequent steps. Cells not
    /// listed keep the untraced `GeneVm::run_tick` path and `trace_capacity=0`.
    pub fn set_capture_plan(&mut self, plan: TickCapturePlan) {
        self.capture_plan = plan;
    }

    /// Current debugger capture plan.
    pub fn capture_plan(&self) -> &TickCapturePlan {
        &self.capture_plan
    }

    /// Capture collected during the last completed step.
    pub fn tick_capture(&self) -> &TickCapture {
        &self.tick_capture
    }

    /// Takes the capture of the last completed step, leaving an empty capture.
    pub fn take_tick_capture(&mut self) -> TickCapture {
        std::mem::take(&mut self.tick_capture)
    }

    /// Last 20 Hz chemistry step report, if any.
    pub fn last_chemistry_report(&self) -> Option<&StepReport> {
        self.last_chemistry_report.as_ref()
    }

    /// Local organic fuel grid (`F`) raw values per field cell.
    pub fn organic_fuel(&self) -> &[i64] {
        &self.organic_fuel
    }

    /// Local detritus grid (`D`) raw values per field cell.
    pub fn organic_detritus(&self) -> &[i64] {
        &self.organic_detritus
    }

    /// Cumulative heat sink in raw Q16.16 energy.
    pub fn heat_raw(&self) -> i64 {
        self.heat_raw
    }

    /// Cumulative external energy input in raw Q16.16 energy.
    pub fn external_energy_input_raw(&self) -> i64 {
        self.external_energy_input_raw
    }

    /// Cumulative explicit external matter input/sink from audited v2
    /// interventions in raw q units.
    pub fn external_matter_input_raw(&self) -> i64 {
        self.external_matter_input_raw
    }

    /// Number of pending metabolic envelopes awaiting the next 10 Hz tick.
    pub fn pending_metabolic_count(&self) -> usize {
        self.pending_metabolic.values().map(Vec::len).sum()
    }
    /// Deterministic action admission/reservation ledger (active entries are
    /// persisted in the v2 snapshot action-state extension).
    pub fn reservation_ledger(&self) -> &crate::actions::ReservationLedger {
        &self.reservations
    }
    /// Iterates pending metabolic envelopes in canonical `(CellId, FIFO)`
    /// order. Each envelope preserves tick/phase/ordinal/provenance fields.
    pub fn pending_action_envelopes(&self) -> impl Iterator<Item = &ActionEnvelope> {
        self.pending_metabolic.values().flat_map(|list| list.iter())
    }

    /// Current orientation heading of a live cell in raw Q16.16 turns
    /// (`1.0 = 65_536 = one full revolution`; new founders start at 0).
    pub fn cell_heading_raw(&self, id: CellId) -> Option<i32> {
        self.headings.get(&id).copied()
    }

    /// Authoritative cell polarity/axis view (Q16.16 heading plus its
    /// deterministic 16-direction index; ADR-0019).
    pub fn cell_polarity(&self, id: CellId) -> Option<vitagene_morphogenesis::CellPolarity> {
        self.headings
            .get(&id)
            .map(|heading| vitagene_morphogenesis::CellPolarity::from_heading(*heading))
    }

    /// Deterministic analytical differentiation marker derived from the
    /// cell's effective active-gene mask (missing entries default to active,
    /// matching `Epigenome::prepare_for`). Returns `None` for absent/dead
    /// cells or missing genomes.
    pub fn differentiation_state(
        &self,
        id: CellId,
    ) -> Option<vitagene_analytics::DifferentiationMarker> {
        let cell = self.cells.get(id).filter(|cell| cell.is_alive())?;
        let genome = self.genomes.get(cell.genome)?;
        let mask: Vec<bool> = (0..genome.genes.len())
            .map(|index| {
                self.vm_states
                    .get(&id)
                    .map(|state| state.epigenome.effective_active(index))
                    .unwrap_or(true)
            })
            .collect();
        Some(vitagene_analytics::differentiation_marker(&mask))
    }

    /// Genome staged by a successful `EXCHANGE` for `id`, pending `INTEGRATE`.
    pub fn pending_hgt_genome(&self, id: CellId) -> Option<GenomeId> {
        self.pending_hgt
            .get(&id)
            .map(|pending| pending.donor_genome)
    }

    /// Active `REINFORCE` protection as `(remaining_raw, expires_tick)`.
    pub fn reinforcement_of(&self, id: CellId) -> Option<(i32, Tick)> {
        self.reinforcements
            .get(&id)
            .filter(|entry| entry.amount_raw > 0 && self.tick < entry.expires_tick)
            .map(|entry| (entry.amount_raw, entry.expires_tick))
    }
}
