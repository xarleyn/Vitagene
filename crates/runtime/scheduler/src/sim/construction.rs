use super::*;

impl Simulation {
    /// Creates a tick-0 simulation from a validated config and decoded founder
    /// genome.
    ///
    /// All initial cells reference the interned founder `GenomeId`; the
    /// founder is registered in the lineage graph and as a replay scenario
    /// input record. `config.initial_cells` founders are spawned on the
    /// deterministic lattice from [`founder_positions`].
    pub fn new(config: SimConfig, founder_genome: &Genome) -> Result<Self, SimError> {
        Self::new_with_founders(config, std::slice::from_ref(founder_genome))
    }

    /// Cycle through the ordered founder roster on the deterministic lattice.
    pub fn new_with_founders(config: SimConfig, founders: &[Genome]) -> Result<Self, SimError> {
        Self::new_with_founders_at(config, founders, None)
    }

    /// Creates a tick-0 simulation with an ordered founder roster and optional
    /// explicit deterministic founder positions.
    ///
    /// `positions == None` uses [`founder_positions`] on the configured
    /// lattice. `Some(positions)` must contain exactly `config.initial_cells`
    /// positions; founders are cycled over them in order. Positions are
    /// normalized by the world boundary and included in the genesis digest.
    pub fn new_with_founders_at(
        config: SimConfig,
        founders: &[Genome],
        positions: Option<&[Vec2]>,
    ) -> Result<Self, SimError> {
        if founders.is_empty()
            || (founders.len() > 1 && founders.len() > config.initial_cells as usize)
        {
            return Err(SimError::Invariant(
                "expected one genome or a nonempty roster fitting initial_cells",
            ));
        }
        if let Some(explicit) = positions
            && explicit.len() != config.initial_cells as usize
        {
            return Err(SimError::Invariant(
                "explicit founder position count must equal initial_cells",
            ));
        }
        config.validate()?;
        let world = World::with_signaling(config.world, config.signaling)?;
        let chemistry = Chemistry::new(config.chemistry)?;
        let catalog = config.ruleset.reaction_catalog();
        catalog.validate(&config.metabolism)?;
        let interval = if config.cadence.statistics_hz == 0 {
            0
        } else {
            u64::from(
                config
                    .cadence
                    .base_hz
                    .checked_div(config.cadence.statistics_hz)
                    .unwrap_or(0)
                    .max(1),
            )
        };
        let metrics = match config.metrics_max_rows {
            Some(max_rows) => MetricsTimeSeries::bounded(interval, max_rows),
            None => MetricsTimeSeries::new(interval),
        };
        let seed = config.seed;
        let initial_cells = config.initial_cells;
        let spacing = config.initial_spacing;
        let vm = GeneVm::with_fuel(config.vm.clone(), 0);
        let sim = Self {
            config,
            tick: Tick::ZERO,
            world,
            cells: CellStore::new(),
            bodies: Vec::new(),
            bonds: BondStore::new(),
            transmission_junctions: BTreeMap::new(),
            genomes: GenomeStore::new(),
            chemistry,
            catalog,
            components: ComponentTracker::new(),
            lineage: LineageGraph::new(),
            vm_states: BTreeMap::new(),
            vm_slot: Some(vm),
            action_buf: CellActions::new(),
            pending_metabolic: BTreeMap::new(),
            divide_requests: BTreeSet::new(),
            headings: BTreeMap::new(),
            obstructions: BTreeMap::new(),
            pending_attach: BTreeMap::new(),
            pending_hgt: BTreeMap::new(),
            reinforcements: BTreeMap::new(),
            tissue: BTreeMap::new(),
            reservations: ReservationLedger::new(),
            organic_fuel: Vec::new(),
            organic_detritus: Vec::new(),
            weighted_matter_sum: 0,
            stream_simulation: Pcg32::new(seed, u64::from(STREAM_SIMULATION)),
            rng_mutation: Pcg32::new(seed, u64::from(STREAM_MUTATION)),
            replay: ReplayLog::with_default_limits(),
            metrics,
            last_metrics: None,
            counters: SimCounters::default(),
            vm_instructions_u128: 0,
            instruction_counts: BTreeMap::new(),
            initial_matter_raw: 0,
            initial_energy_pool_raw: 0,
            heat_raw: 0,
            external_energy_input_raw: 0,
            external_matter_input_raw: 0,
            matter_decay_sink_raw: 0,
            last_chemistry_report: None,
            capture_plan: TickCapturePlan::default(),
            tick_capture: TickCapture::default(),
            gas_activity: crate::GasActivity::default(),
            activity: BTreeMap::new(),
            phenotype_cache: std::sync::Mutex::new(crate::phenotype::PhenotypeCache::new()),
            careers: Default::default(),
            runtime: ExecutionRuntime::default(),
        };
        let mut sim = sim;
        sim.initialize_fields()?;
        let ids = founders
            .iter()
            .map(|genome| sim.genomes.intern_genome(genome))
            .collect::<Result<Vec<_>, _>>()?;
        let resolved_positions: Vec<Vec2> = match positions {
            Some(explicit) => explicit
                .iter()
                .map(|&position| sim.world.normalize_position(position))
                .collect(),
            None if sim.config.ruleset.uses_straits() => {
                sim.straits_lattice(initial_cells, spacing)?
            }
            None => founder_positions(initial_cells, &sim.world, spacing),
        };
        for (position, &id) in resolved_positions.iter().copied().zip(ids.iter().cycle()) {
            sim.insert_founder(id, position)?;
        }
        let totals = sim.compute_totals();
        sim.weighted_matter_sum = totals.weighted_matter;
        sim.initial_matter_raw = totals.total_matter;
        sim.initial_energy_pool_raw = totals.free_energy.saturating_add(totals.potential);
        let mut payload = genesis_digest_bytes(&sim.config, ids[0]);
        let uses_roster_v3 = positions.is_some()
            || !crate::config::abiotic_config_is_default(&sim.config)
            || sim.config.ruleset.uses_gas_cycle();
        if uses_roster_v3 {
            let abiotic = &sim.config.abiotic;
            let mut genesis = blake3::Hasher::new();
            if sim.config.ruleset.uses_gas_cycle() {
                genesis.update(b"vitagene-genesis-roster-v4");
                for (channel, patches) in [
                    (FieldChannel::Oxygen, abiotic.oxygen_patches),
                    (FieldChannel::CarbonDioxide, abiotic.carbon_dioxide_patches),
                ] {
                    genesis.update(
                        &sim.config
                            .chemistry
                            .diffusion_rate(channel)
                            .raw()
                            .to_le_bytes(),
                    );
                    genesis.update(&[u8::from(patches.is_some())]);
                    if let Some(p) = patches {
                        genesis.update(&p.seed.to_le_bytes());
                        genesis.update(&p.count.to_le_bytes());
                        genesis.update(&p.radius.to_le_bytes());
                        genesis.update(&p.inside_raw.to_le_bytes());
                        genesis.update(&p.outside_raw.to_le_bytes());
                    }
                }
            } else {
                genesis.update(b"vitagene-genesis-roster-v3");
            }
            genesis.update(&payload);
            genesis.update(&(sim.config.ruleset as u32).to_le_bytes());
            genesis.update(&spacing.raw().to_le_bytes());
            genesis.update(&abiotic.decomposition_rate_q16.raw().to_le_bytes());
            genesis.update(&abiotic.oxygen_uniform_raw.to_le_bytes());
            genesis.update(&abiotic.carbon_dioxide_uniform_raw.to_le_bytes());
            let temp = &abiotic.temperature;
            genesis.update(&temp.reference_raw.to_le_bytes());
            genesis.update(&temp.safe_min_raw.to_le_bytes());
            genesis.update(&temp.safe_max_raw.to_le_bytes());
            genesis.update(&temp.reaction_min_factor_raw.to_le_bytes());
            genesis.update(&temp.maintenance_slope_raw.to_le_bytes());
            genesis.update(&temp.thermal_damage_per_span_raw.to_le_bytes());
            match abiotic.toxin_patches {
                Some(p) => {
                    genesis.update(b"toxin_patches");
                    genesis.update(&p.seed.to_le_bytes());
                    genesis.update(&p.count.to_le_bytes());
                    genesis.update(&p.radius.to_le_bytes());
                    genesis.update(&p.inside_raw.to_le_bytes());
                    genesis.update(&p.outside_raw.to_le_bytes());
                }
                None => {
                    genesis.update(b"no_toxin_patches");
                }
            };
            match abiotic.temperature_patches {
                Some(p) => {
                    genesis.update(b"temperature_patches");
                    genesis.update(&p.seed.to_le_bytes());
                    genesis.update(&p.count.to_le_bytes());
                    genesis.update(&p.radius.to_le_bytes());
                    genesis.update(&p.inside_raw.to_le_bytes());
                    genesis.update(&p.outside_raw.to_le_bytes());
                }
                None => {
                    genesis.update(b"no_temperature_patches");
                }
            };
            match abiotic.temperature_cycle {
                Some(c) => {
                    genesis.update(b"temperature_cycle");
                    genesis.update(&c.period_ticks.to_le_bytes());
                    genesis.update(&c.high_ticks.to_le_bytes());
                    genesis.update(&c.high_level_raw.to_le_bytes());
                    genesis.update(&c.low_level_raw.to_le_bytes());
                }
                None => {
                    genesis.update(b"no_temperature_cycle");
                }
            };
            genesis.update(&(ids.len() as u64).to_le_bytes());
            for &id in &ids {
                genesis.update(
                    &sim.genomes
                        .get_digest(id)
                        .ok_or(SimError::MissingGenome(id))?,
                );
            }
            if positions.is_some() {
                genesis.update(b"explicit_positions");
                genesis.update(&(resolved_positions.len() as u64).to_le_bytes());
                for position in &resolved_positions {
                    genesis.update(&position.x.raw().to_le_bytes());
                    genesis.update(&position.y.raw().to_le_bytes());
                }
            }
            payload = genesis.finalize().as_bytes().to_vec();
        } else if sim.config.ruleset != crate::Ruleset::Legacy || ids.len() > 1 {
            let mut genesis = blake3::Hasher::new();
            genesis.update(b"vitagene-genesis-roster-v2");
            genesis.update(&payload);
            genesis.update(&(sim.config.ruleset as u32).to_le_bytes());
            genesis.update(&spacing.raw().to_le_bytes());
            for id in ids {
                genesis.update(
                    &sim.genomes
                        .get_digest(id)
                        .ok_or(SimError::MissingGenome(id))?,
                );
            }
            payload = genesis.finalize().as_bytes().to_vec();
        }
        let seq = sim.replay.next_seq();
        sim.replay.append(InputRecord::new(
            seq,
            Tick::ZERO,
            Phase::INTAKE,
            ExternalInputKind::ScenarioChange,
            payload,
        ))?;
        sim.bind_replay_genesis()?;
        Ok(sim)
    }

    /// Assembles `source` and creates a tick-0 simulation with it as founder.
    pub fn from_asm(config: SimConfig, source: &str) -> Result<Self, SimError> {
        let genome = assemble(source)?;
        Self::new(config, &genome)
    }

    /// Decodes canonical VGEN bytes and creates a tick-0 simulation with the
    /// genome as founder.
    pub fn from_genome_bytes(config: SimConfig, bytes: &[u8]) -> Result<Self, SimError> {
        let genome = Genome::decode(bytes)?;
        Self::new(config, &genome)
    }

    /// Spawns an additional founder-depth cell at tick 0.
    ///
    /// Only allowed before the first [`Simulation::step`] so that the tick-0
    /// initial conservation ledger includes the cell. Later births happen only
    /// through validated evolution division.
    pub fn spawn_cell_at(&mut self, genome: GenomeId, position: Vec2) -> Result<CellId, SimError> {
        if self.tick != Tick::ZERO || self.counters.ticks_stepped != 0 {
            return Err(SimError::Invariant(
                "spawn_cell_at is only allowed at tick 0 before stepping",
            ));
        }
        let cell_id = self.insert_founder(genome, position)?;
        let totals = self.compute_totals();
        self.weighted_matter_sum = totals.weighted_matter;
        self.initial_matter_raw = totals.total_matter;
        self.initial_energy_pool_raw = totals.free_energy.saturating_add(totals.potential);
        Ok(cell_id)
    }

    pub(super) fn insert_founder(
        &mut self,
        genome: GenomeId,
        position: Vec2,
    ) -> Result<CellId, SimError> {
        if !self.genomes.contains(genome) {
            return Err(SimError::MissingGenome(genome));
        }
        self.components.ensure_organism_capacity(1)?;
        let normalized = self.world.normalize_position(position);
        if self.is_reef(normalized) {
            return Err(SimError::Invariant("founder center lies on a reef"));
        }
        let cell_id = self
            .cells
            .spawn(genome, normalized, self.tick, &self.config.cell)?;
        let physics = self.config.physics;
        let (radius, mass) = {
            let cell = self
                .cells
                .get_mut(cell_id)
                .ok_or(SimError::MissingCell(cell_id))?;
            cell.position = normalized;
            cell.radius = cell_radius(cell, &physics);
            (cell.radius, cell_mass(cell, &physics))
        };
        self.world
            .insert_cell(cell_id, normalized)
            .map_err(|error| SimError::World(WorldError::Spatial(error)))?;
        self.insert_body_sorted(PhysicsBody::new(cell_id, normalized, radius, mass));
        self.vm_states.insert(cell_id, VmState::new(0));
        self.headings.insert(cell_id, 0);
        self.components.try_add_cell(cell_id, self.tick)?;
        if !self.lineage.contains(genome) {
            let digest = self.genomes.get_digest(genome);
            let lineage = if self.config.ruleset.uses_ecology() {
                LineageId(cell_id.raw())
            } else {
                FOUNDER_LINEAGE_ID
            };
            self.lineage
                .add_founder(genome, self.tick, cell_id, lineage, digest)?;
        } else {
            let _ = self.lineage.mark_extant(genome);
        }
        self.observe_birth(cell_id, None);
        Ok(cell_id)
    }

    pub(super) fn initialize_fields(&mut self) -> Result<(), SimError> {
        let width = self.world.width_cells();
        let height = self.world.height_cells();
        for channel in FieldChannel::ALL {
            self.world.fill_field(channel, Fx::ZERO);
        }
        let light = self.config.light_uniform_raw;
        let gradient = self.config.light_gradient_raw_per_cell;
        let light_gradient = self.config.light_gradient;
        let light_cycle = self.config.light_cycle;
        let nutrient_patches = self.config.nutrient_patches;
        if self.config.ruleset.uses_straits() {
            self.apply_straits_currents(Tick::ZERO);
        }
        if self.config.ruleset.uses_seasonal_ecology() {
            self.apply_seasonal_light(Tick::ZERO);
        } else if let Some(cycle) = light_cycle {
            self.world.fill_field(
                FieldChannel::Light,
                Fx::from_raw(cycle.level_raw_at(Tick::ZERO)),
            );
        } else if let Some(linear) = light_gradient {
            for y in 0..height {
                for x in 0..width {
                    let raw = crate::config::light_gradient_raw_at(&linear, width, height, x, y);
                    self.world
                        .set_field(FieldChannel::Light, x, y, Fx::from_raw(raw));
                }
            }
        } else if gradient == 0 {
            self.world
                .fill_field(FieldChannel::Light, Fx::from_raw(light));
        } else {
            for y in 0..height {
                for x in 0..width {
                    let raw = i64::from(light) + i64::from(gradient) * i64::from(x);
                    let clamped = raw.clamp(0, i64::from(LIGHT_FULL_RAW)) as i32;
                    self.world
                        .set_field(FieldChannel::Light, x, y, Fx::from_raw(clamped));
                }
            }
        }
        if let Some(patches) = nutrient_patches {
            let centers = crate::config::nutrient_patch_centers(&patches, width, height);
            apply_field_patches(
                &mut self.world,
                FieldChannel::Nutrients,
                width,
                height,
                &centers,
                patches.radius,
                patches.inside_raw,
                patches.outside_raw,
            );
        } else {
            self.world.fill_field(
                FieldChannel::Nutrients,
                Fx::from_raw(self.config.nutrients_uniform_raw),
            );
        }
        if let Some(patches) = self.config.abiotic.toxin_patches {
            let centers = crate::config::toxin_patch_centers(&patches, width, height);
            apply_field_patches(
                &mut self.world,
                FieldChannel::Toxins,
                width,
                height,
                &centers,
                patches.radius,
                patches.inside_raw,
                patches.outside_raw,
            );
        } else {
            self.world.fill_field(
                FieldChannel::Toxins,
                Fx::from_raw(self.config.toxins_uniform_raw),
            );
        }
        let abiotic = self.config.abiotic;
        for (channel, level, pattern) in [
            (
                FieldChannel::Oxygen,
                abiotic.oxygen_uniform_raw,
                abiotic.oxygen_patches,
            ),
            (
                FieldChannel::CarbonDioxide,
                abiotic.carbon_dioxide_uniform_raw,
                abiotic.carbon_dioxide_patches,
            ),
        ] {
            if let Some(p) = pattern {
                let centers = crate::config::toxin_patch_centers(&p, width, height);
                apply_field_patches(
                    &mut self.world,
                    channel,
                    width,
                    height,
                    &centers,
                    p.radius,
                    p.inside_raw,
                    p.outside_raw,
                );
            } else {
                self.world.fill_field(channel, Fx::from_raw(level));
            }
        }
        if let Some(cycle) = self.config.abiotic.temperature_cycle {
            self.world.fill_field(
                FieldChannel::Temperature,
                Fx::from_raw(cycle.level_raw_at(Tick::ZERO)),
            );
        } else if let Some(patches) = self.config.abiotic.temperature_patches {
            let centers = crate::config::temperature_patch_centers(&patches, width, height);
            apply_field_patches(
                &mut self.world,
                FieldChannel::Temperature,
                width,
                height,
                &centers,
                patches.radius,
                patches.inside_raw,
                patches.outside_raw,
            );
        } else {
            self.world.fill_field(
                FieldChannel::Temperature,
                Fx::from_raw(self.config.temperature_uniform_raw),
            );
        }
        let total_fields = width as usize * height as usize;
        self.organic_fuel = vec![self.config.initial_fuel_raw_per_cell; total_fields];
        self.organic_detritus = vec![self.config.initial_detritus_raw_per_cell; total_fields];
        Ok(())
    }

    pub(crate) fn insert_body_sorted(&mut self, body: PhysicsBody) {
        // Sorted by stable `CellId`; append fast path covers increasing ids.
        match self.bodies.last() {
            Some(last) if last.id < body.id => self.bodies.push(body),
            None => self.bodies.push(body),
            _ => {
                let index = self.bodies.partition_point(|b| b.id < body.id);
                self.bodies.insert(index, body);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_field_patches(
    world: &mut World,
    channel: FieldChannel,
    width: u32,
    height: u32,
    centers: &[(u32, u32)],
    radius: u32,
    inside_raw: i32,
    outside_raw: i32,
) {
    world.fill_field(channel, Fx::from_raw(outside_raw));
    let radius_sq = i64::from(radius) * i64::from(radius);
    for &(cx, cy) in centers {
        let r = i64::from(radius);
        let y_start = i64::from(cy).saturating_sub(r).max(0) as u32;
        let y_end = (i64::from(cy) + r).min(i64::from(height) - 1);
        let x_start = i64::from(cx).saturating_sub(r).max(0) as u32;
        let x_end = (i64::from(cx) + r).min(i64::from(width) - 1);
        for y in y_start..=y_end as u32 {
            for x in x_start..=x_end as u32 {
                let dx = i64::from(x) - i64::from(cx);
                let dy = i64::from(y) - i64::from(cy);
                if dx * dx + dy * dy <= radius_sq {
                    world.set_field(channel, x, y, Fx::from_raw(inside_raw));
                }
            }
        }
    }
}
