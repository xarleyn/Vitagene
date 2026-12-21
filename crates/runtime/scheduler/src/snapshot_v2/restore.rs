use super::*;

impl Simulation {
    /// Reconstructs an isolated [`Simulation`] from a v2 snapshot.
    ///
    /// The function never mutates the caller's live world (the host only swaps
    /// it in after this returns `Ok`). It verifies that the recomputed
    /// authoritative `state_hash()` matches the hash recorded in the snapshot.
    pub fn from_snapshot_v2(snapshot: &WorldSnapshotV2) -> Result<Self, SimError> {
        // Direct DTO callers can bypass the wire decoder. The legacy hash
        // cannot detect a duplicate counter overwritten during collection.
        let long_state = snapshot.scheduler.long_state.as_ref();
        if let Some(state) = long_state {
            state.validate()?;
        }
        let config = sim_config_from_v2(&snapshot.world_config)?;
        config.validate()?;
        if snapshot.physics.solver_version != config.physics.solver_version
            || config.morphogenesis.physics.solver_version != config.physics.solver_version
        {
            return Err(snap_err("inconsistent physics solver versions in snapshot"));
        }
        let catalog = config.ruleset.reaction_catalog();
        catalog.validate(&config.metabolism)?;

        let tick = Tick(snapshot.scheduler.tick);
        let world = World::with_signaling(config.world, config.signaling)?;
        if snapshot.fields.width != world.width_cells()
            || snapshot.fields.height != world.height_cells()
        {
            return Err(snap_err(
                "snapshot field dimensions differ from world config",
            ));
        }
        let cell_count = usize::try_from(world.width_cells())
            .ok()
            .and_then(|w| {
                usize::try_from(world.height_cells())
                    .ok()
                    .and_then(|h| w.checked_mul(h))
            })
            .ok_or_else(|| snap_err("field cell count overflow"))?;
        let expected_channels = V2_FIELD_CHANNEL_COUNT + (world.signal_channel_count() - 1);
        if snapshot.fields.channels.len() != expected_channels {
            return Err(snap_err("snapshot field channel count mismatch"));
        }
        let mut world = world;
        for (index, channel_dto) in snapshot.fields.channels.iter().enumerate() {
            if channel_dto.channel_index as usize != index {
                return Err(snap_err("snapshot field channel order mismatch"));
            }
            if channel_dto.current_raw.len() != cell_count
                || channel_dto.next_raw.len() != cell_count
            {
                return Err(snap_err("snapshot field channel length mismatch"));
            }
            if index < V2_FIELD_CHANNEL_COUNT {
                let channel = FieldChannel::ALL[index];
                if config.ruleset.uses_gas_cycle()
                    && matches!(channel, FieldChannel::Oxygen | FieldChannel::CarbonDioxide)
                    && channel_dto
                        .current_raw
                        .iter()
                        .chain(&channel_dto.next_raw)
                        .any(|&value| value < 0)
                {
                    return Err(snap_err("negative gas stock in field buffer"));
                }
                let current = world.fields_mut().current_mut(channel);
                for (dst, raw) in current.iter_mut().zip(&channel_dto.current_raw) {
                    *dst = Fx::from_raw(*raw);
                }
                let next = world.fields_mut().next_mut(channel);
                for (dst, raw) in next.iter_mut().zip(&channel_dto.next_raw) {
                    *dst = Fx::from_raw(*raw);
                }
            } else {
                let species = (index - V2_FIELD_CHANNEL_COUNT + 1) as u8;
                let current = world.fields_mut().current_signal_mut(species);
                for (dst, raw) in current.iter_mut().zip(&channel_dto.current_raw) {
                    *dst = Fx::from_raw(*raw);
                }
                let next = world.fields_mut().next_signal_mut(species);
                for (dst, raw) in next.iter_mut().zip(&channel_dto.next_raw) {
                    *dst = Fx::from_raw(*raw);
                }
            }
        }
        if snapshot.fields.flow.len() != cell_count {
            return Err(snap_err("snapshot flow grid length mismatch"));
        }
        {
            let flow_data = world.flow_mut().data_mut();
            for (dst, raw) in flow_data.iter_mut().zip(&snapshot.fields.flow) {
                *dst = Vec2::new(Fx::from_raw(raw.x_raw), Fx::from_raw(raw.y_raw));
            }
        }
        if snapshot.fields.organic_fuel.len() != cell_count
            || snapshot.fields.organic_detritus.len() != cell_count
        {
            return Err(snap_err("snapshot organic grid length mismatch"));
        }
        if snapshot.fields.chemistry_cumulative_sinks_raw.len() != expected_channels {
            return Err(snap_err("snapshot chemistry sink count mismatch"));
        }
        let chemistry = restore_chemistry(
            &config.chemistry,
            &snapshot.fields.chemistry_cumulative_sinks_raw,
        )?;

        let mut cells = Vec::with_capacity(snapshot.cells.cells.len());
        for cell in &snapshot.cells.cells {
            cells.push(cell_from_v2(cell)?);
        }
        let mut cell_store = CellStore::restore(CellStoreSnapshot {
            next_cell_id: snapshot.cells.next_cell_id,
            cells,
        })?;
        apply_phenotype_to_cells(&mut cell_store, snapshot.scheduler.phenotype.as_ref())?;
        for cell in cell_store.iter() {
            if config.ruleset.uses_straits() {
                let (x, y, _) = crate::env::field_cell_coords(&world, cell.position);
                if crate::straits_reef(world.width_cells(), world.height_cells(), x, y) {
                    return Err(snap_err("cell center lies on a reef"));
                }
            }
            world
                .insert_cell(cell.id, cell.position)
                .map_err(|error| SimError::World(vitagene_world::WorldError::Spatial(error)))?;
        }

        let mut bodies = Vec::with_capacity(snapshot.physics.bodies.len());
        for body in &snapshot.physics.bodies {
            bodies.push(PhysicsBody {
                id: CellId(body.id),
                pos: Vec2::new(Fx::from_raw(body.pos_x_raw), Fx::from_raw(body.pos_y_raw)),
                vel: Vec2::new(Fx::from_raw(body.vel_x_raw), Fx::from_raw(body.vel_y_raw)),
                radius: Fx::from_raw(body.radius_raw),
                mass: Fx::from_raw(body.mass_raw),
                alive: body.alive,
                remainders: PhysicsRemainders {
                    pos_x: body.remainders.pos_x,
                    pos_y: body.remainders.pos_y,
                    vel_x: body.remainders.vel_x,
                    vel_y: body.remainders.vel_y,
                },
            });
        }
        bodies.sort_by_key(|body| body.id);
        if bodies.windows(2).any(|pair| pair[0].id == pair[1].id) {
            return Err(snap_err("duplicate physics body id"));
        }

        let mut bonds = BondStore::new();
        for bond in &snapshot.bonds.bonds {
            bonds
                .insert(Bond {
                    bond_id: BondId(bond.bond_id),
                    cell_a: CellId(bond.cell_a),
                    cell_b: CellId(bond.cell_b),
                    slot_a: bond.slot_a,
                    slot_b: bond.slot_b,
                    rest_length: Fx::from_raw(bond.rest_length_raw),
                    stiffness: Fx::from_raw(bond.stiffness_raw),
                    damping: Fx::from_raw(bond.damping_raw),
                    strain_ticks: bond.strain_ticks,
                })
                .map_err(|error| snap_err(format!("invalid bond in snapshot: {error}")))?;
        }
        bonds.set_next_bond_id_raw(snapshot.bonds.next_bond_id);
        if bonds.next_bond_id_raw() != snapshot.bonds.next_bond_id {
            return Err(snap_err("bond allocator does not match snapshot"));
        }
        let transmission_junctions = restore_transmission_junctions(
            snapshot.scheduler.transmission.as_ref(),
            &bonds,
            &config.transmission,
        )?;

        let genome_entries = snapshot
            .genomes
            .entries
            .iter()
            .map(|entry| GenomeStoreEntry {
                id: GenomeId(entry.id),
                digest: entry.digest,
                bytes: entry.bytes.clone(),
            })
            .collect();
        let genomes = GenomeStore::from_snapshot(GenomeStoreSnapshot {
            entries: genome_entries,
            next_id: snapshot.genomes.next_id,
        })?;
        if genomes.export_snapshot().next_id != snapshot.genomes.next_id {
            return Err(snap_err("genome allocator does not match snapshot"));
        }

        let mut vm_states = std::collections::BTreeMap::new();
        for state in &snapshot.vm.states {
            let (cell_id, vm) = vm_state_from_v2(state)?;
            if vm_states.insert(cell_id, vm).is_some() {
                return Err(snap_err("duplicate VM state cell id"));
            }
        }

        let mut pending_metabolic = std::collections::BTreeMap::new();
        for pending in &snapshot.scheduler.pending_metabolic {
            if pending.envelopes.len() > V2_MAX_ACTIONS_PER_CELL {
                return Err(snap_err("pending metabolic queue exceeds limit"));
            }
            let mut envelopes = Vec::with_capacity(pending.envelopes.len());
            for envelope in &pending.envelopes {
                envelopes.push(action_envelope_from_v2(envelope)?);
            }
            let cell_id = CellId(pending.cell_id);
            if pending_metabolic.insert(cell_id, envelopes).is_some() {
                return Err(snap_err("duplicate pending metabolic cell entry"));
            }
        }
        let mut divide_requests = std::collections::BTreeSet::new();
        for raw in &snapshot.scheduler.divide_requests {
            if !divide_requests.insert(CellId(*raw)) {
                return Err(snap_err("duplicate divide request cell id"));
            }
        }
        snapshot.scheduler.validate_obstructions()?;
        let mut obstructions = std::collections::BTreeMap::new();
        for contact in &snapshot.scheduler.obstructions {
            let id = CellId(contact.cell_id);
            if !config.ruleset.senses_obstacles()
                || !cell_store.get(id).is_some_and(|cell| cell.is_alive())
                || !crate::sim::valid_obstruction(&world, contact.mask)
            {
                return Err(snap_err("invalid obstacle contact owner or terrain"));
            }
            obstructions.insert(id, contact.mask);
        }
        let mut headings = std::collections::BTreeMap::new();
        for heading in &snapshot.scheduler.headings {
            if headings
                .insert(CellId(heading.cell_id), heading.heading_raw)
                .is_some()
            {
                return Err(snap_err("duplicate heading cell id"));
            }
        }
        let mut pending_attach = std::collections::BTreeMap::new();
        for attach in &snapshot.scheduler.pending_attach {
            let cell_id = CellId(attach.cell_id);
            if pending_attach
                .insert(
                    cell_id,
                    AttachRequest::new(cell_id, CellId(attach.partner_cell_id), Tick(attach.tick)),
                )
                .is_some()
            {
                return Err(snap_err("duplicate pending attach cell id"));
            }
        }
        let mut pending_hgt = std::collections::BTreeMap::new();
        for hgt in &snapshot.scheduler.pending_hgt {
            let cell_id = CellId(hgt.cell_id);
            if pending_hgt
                .insert(
                    cell_id,
                    PendingHgt {
                        donor_genome: GenomeId(hgt.donor_genome_id),
                        donor_cell: CellId(hgt.donor_cell_id),
                        tick: Tick(hgt.tick),
                    },
                )
                .is_some()
            {
                return Err(snap_err("duplicate pending HGT cell id"));
            }
        }
        let mut reinforcements = std::collections::BTreeMap::new();
        let mut tissue = std::collections::BTreeMap::new();
        if let Some(combat) = &snapshot.scheduler.combat {
            combat.validate()?;
            for trace in &combat.tissue {
                let id = CellId(trace.cell_id);
                let site = Vec2::new(Fx::from_raw(trace.x_raw), Fx::from_raw(trace.y_raw));
                let impulse = u64::from(config.cadence.base_hz / config.cadence.genevm_hz);
                let valid = |until: u64, ttl: u64| {
                    until == 0 || (until > tick.get() && until - tick.get() <= ttl)
                };
                if !config.ruleset.uses_living_membrane()
                    || !cell_store.get(id).is_some_and(|c| c.is_alive())
                    || world.normalize_position(site) != site
                    || !valid(trace.impact_until, impulse + 1)
                    || !valid(trace.gap_until, crate::config::VACANCY_TICKS)
                {
                    return Err(snap_err("invalid tissue trace owner, site or duration"));
                }
                let mut pending = Vec::new();
                for extra in &trace.pending {
                    let pos = Vec2::new(Fx::from_raw(extra.x_raw), Fx::from_raw(extra.y_raw));
                    if !config.ruleset.uses_wound_closure()
                        || world.normalize_position(pos) != pos
                        || !valid(extra.until, crate::config::VACANCY_TICKS)
                    {
                        return Err(snap_err("invalid pending wound"));
                    }
                    pending.push((pos, extra.until));
                }
                tissue.insert(
                    id,
                    crate::sim::TissueTrace {
                        site,
                        gap_until: trace.gap_until,
                        impact_until: trace.impact_until,
                        pending,
                    },
                );
            }
            for reinforcement in &combat.reinforcements {
                if reinforcement.amount_raw <= 0 {
                    return Err(snap_err("reinforcement amount must be positive"));
                }
                let cell_id = CellId(reinforcement.cell_id);
                if reinforcements
                    .insert(
                        cell_id,
                        Reinforcement {
                            amount_raw: reinforcement.amount_raw,
                            expires_tick: Tick(reinforcement.expires_tick),
                        },
                    )
                    .is_some()
                {
                    return Err(snap_err("duplicate reinforcement cell id"));
                }
            }
        }

        let reservations =
            restore_reservation_ledger(snapshot.scheduler.action_state.as_ref(), tick)?;
        let reng_stream = |stream_id: u64| -> Result<Pcg32, SimError> {
            let stream = snapshot
                .rng
                .streams
                .iter()
                .find(|stream| stream.stream_id == stream_id)
                .ok_or_else(|| snap_err(format!("missing RNG stream {stream_id}")))?;
            Pcg32::from_state(stream.state, stream.increment)
                .ok_or_else(|| snap_err(format!("invalid PCG32 increment for stream {stream_id}")))
        };
        for stream in &snapshot.rng.streams {
            if stream.stream_id != u64::from(STREAM_SIMULATION)
                && stream.stream_id != u64::from(STREAM_MUTATION)
            {
                return Err(snap_err(format!(
                    "unexpected RNG stream id {} in snapshot",
                    stream.stream_id
                )));
            }
        }
        let stream_simulation = reng_stream(u64::from(STREAM_SIMULATION))?;
        let rng_mutation = reng_stream(u64::from(STREAM_MUTATION))?;

        let mut lineage_records = Vec::with_capacity(snapshot.lineage.records.len());
        for record in &snapshot.lineage.records {
            lineage_records.push(lineage_record_from_v2(record)?);
        }
        let lineage = LineageGraph::import_records(lineage_records)?;
        if lineage.next_event_id().raw() != snapshot.lineage.next_event_id {
            return Err(snap_err("lineage allocator does not match snapshot"));
        }

        let component_snapshot = ComponentTrackerSnapshot {
            next_organism_id: snapshot.organisms.next_organism_id,
            components: snapshot
                .organisms
                .components
                .iter()
                .map(|component| OrganismComponent {
                    id: OrganismId(component.id),
                    cells: component.cells.iter().copied().map(CellId).collect(),
                    creation_tick: Tick(component.creation_tick),
                    predecessors: component
                        .predecessors
                        .iter()
                        .copied()
                        .map(OrganismId)
                        .collect(),
                })
                .collect(),
            edges: snapshot
                .organisms
                .edges
                .iter()
                .map(|edge| (CellId(edge.cell_a), CellId(edge.cell_b)))
                .collect(),
        };
        let components = ComponentTracker::from_snapshot(component_snapshot)?;
        // The split budget assumes the graph partitions exactly the live
        // cells. A hash over live-cell owners alone cannot reveal extras.
        if components.cell_count() != cell_store.len()
            || cell_store
                .ids()
                .any(|id| components.component_of(id).is_none())
        {
            return Err(snap_err(
                "organism graph does not cover exactly the live cells",
            ));
        }

        let limits = SegmentLimits::new(
            usize_from_u64(snapshot.replay.segment_target_bytes, "replay.target")?,
            usize_from_u64(snapshot.replay.segment_max_bytes, "replay.max")?,
        )?;
        let mut sealed_segments = Vec::with_capacity(snapshot.replay.sealed_segments.len());
        for segment in &snapshot.replay.sealed_segments {
            let mut records = Vec::with_capacity(segment.records.len());
            for record in &segment.records {
                records.push(replay_record_from_v2(record)?);
            }
            sealed_segments.push(JournalSegment::from_records(segment.index, records)?);
        }
        let mut active_records = Vec::with_capacity(snapshot.replay.active_records.len());
        for record in &snapshot.replay.active_records {
            active_records.push(replay_record_from_v2(record)?);
        }
        let replay = ReplayLog::restore(&ReplayLogSnapshot {
            limits,
            sealed_segments,
            active_records,
            cursor: snapshot.replay.cursor,
        })?;
        let external_matter_input_raw = match long_state {
            Some(state) => state.external_matter_input_raw,
            None => crate::intervention::external_matter_input_from_replay(&replay)?,
        };

        let metrics = match config.metrics_max_rows {
            Some(max_rows) => MetricsTimeSeries::bounded(
                if config.cadence.statistics_hz == 0 {
                    0
                } else {
                    u64::from(config.cadence.base_hz / config.cadence.statistics_hz.max(1)).max(1)
                },
                max_rows,
            ),
            None => MetricsTimeSeries::new(if config.cadence.statistics_hz == 0 {
                0
            } else {
                u64::from(config.cadence.base_hz / config.cadence.statistics_hz.max(1)).max(1)
            }),
        };
        let vm_slot = GeneVm::with_fuel(config.vm.clone(), 0);
        let mut sim = Self {
            config,
            tick,
            world,
            cells: cell_store,
            bodies,
            bonds,
            transmission_junctions,
            genomes,
            chemistry,
            catalog,
            components,
            lineage,
            vm_states,
            vm_slot: Some(vm_slot),
            action_buf: CellActions::new(),
            pending_metabolic,
            divide_requests,
            obstructions,
            headings,
            pending_attach,
            pending_hgt,
            reinforcements,
            tissue,
            reservations,
            organic_fuel: snapshot.fields.organic_fuel.clone(),
            organic_detritus: snapshot.fields.organic_detritus.clone(),
            weighted_matter_sum: 0,
            stream_simulation,
            rng_mutation,
            replay,
            metrics,
            last_metrics: None,
            counters: {
                let mut counters = counters_from_v2(&snapshot.scheduler.counters);
                apply_combat_to_counters(&mut counters, snapshot.scheduler.combat.as_ref());
                apply_surface_to_counters(&mut counters, snapshot.scheduler.surface.as_ref());
                apply_transmission_to_counters(
                    &mut counters,
                    snapshot.scheduler.transmission.as_ref(),
                );
                apply_abiotic_to_counters(&mut counters, snapshot.scheduler.abiotic.as_ref());
                apply_mutation_to_counters(&mut counters, snapshot.scheduler.mutation.as_ref());
                apply_conjugation_to_counters(
                    &mut counters,
                    snapshot.scheduler.conjugation.as_ref(),
                );
                apply_differentiation_to_counters(
                    &mut counters,
                    snapshot.scheduler.differentiation.as_ref(),
                );
                apply_phenotype_to_counters(&mut counters, snapshot.scheduler.phenotype.as_ref());
                counters
            },
            vm_instructions_u128: long_state
                .map(|state| state.vm_instructions_u128)
                .unwrap_or(u128::from(snapshot.scheduler.counters.vm_instructions)),
            instruction_counts: long_state
                .map(|state| {
                    state
                        .cell_instructions
                        .iter()
                        .map(|entry| (CellId(entry.cell_id), entry.instructions))
                        .collect()
                })
                .unwrap_or_default(),
            initial_matter_raw: snapshot.scheduler.initial_matter_raw,
            initial_energy_pool_raw: snapshot.scheduler.initial_energy_pool_raw,
            heat_raw: snapshot.scheduler.heat_raw,
            external_energy_input_raw: snapshot.scheduler.external_energy_input_raw,
            external_matter_input_raw,
            matter_decay_sink_raw: snapshot.scheduler.matter_decay_sink_raw,
            last_chemistry_report: None,
            capture_plan: TickCapturePlan::default(),
            tick_capture: TickCapture::default(),
            gas_activity: crate::GasActivity::default(),
            activity: Default::default(),
            phenotype_cache: std::sync::Mutex::new(crate::phenotype::PhenotypeCache::new()),
            careers: Default::default(),
            runtime: crate::runtime::ExecutionRuntime::default(),
        };
        sim.bind_replay_genesis()?;
        sim.restore_careers(snapshot.scheduler.careers.as_ref())?;
        sim.weighted_matter_sum = sim.recompute_weighted_matter_sum();
        if let Some(surface) = &snapshot.scheduler.surface {
            let recomputed = sim.kin_profile_table();
            if surface.markers.len() != recomputed.len() {
                return Err(snap_err("snapshot surface marker count mismatch"));
            }
            for marker in &surface.markers {
                let cell_id = CellId(marker.cell_id);
                let expected = recomputed
                    .get(&cell_id)
                    .ok_or_else(|| snap_err("snapshot surface marker references missing cell"))?;
                if expected.identity_hash() != *marker.identity_hash.as_bytes() {
                    return Err(snap_err("snapshot surface marker digest mismatch"));
                }
            }
        }
        let actual_hash = sim.state_hash();
        if digest_from_array(actual_hash) != snapshot.scheduler.sim_state_hash {
            return Err(snap_err(
                "restored simulation state_hash does not match snapshot recorded hash",
            ));
        }
        Ok(sim)
    }
}
