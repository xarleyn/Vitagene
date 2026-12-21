use super::*;

impl Simulation {
    /// Captures the legacy v2 snapshot representation (byte-identical to
    /// pre-ADR-0022 captures; `SchedulerStateV2.long_state = None`). This
    /// preserves existing checkpoint IDs and golden fixtures.
    pub fn to_snapshot_v2(&self, world_id: WorldId) -> Result<WorldSnapshotV2, SimError> {
        self.to_snapshot_v2_impl(world_id, false)
    }

    /// Captures the complete v2 authoritative snapshot including the additive
    /// scheduler extension v12 (`external_matter_input_raw`, global `u128`
    /// instructions and scoped per-cell instruction counters) when non-default
    /// (ADR-0022). Use this for new checkpoints that must carry every
    /// authoritative field; legacy `to_snapshot_v2` remains unchanged.
    pub fn to_snapshot_v2_complete(&self, world_id: WorldId) -> Result<WorldSnapshotV2, SimError> {
        self.to_snapshot_v2_impl(world_id, true)
    }

    fn to_snapshot_v2_impl(
        &self,
        world_id: WorldId,
        include_long_state: bool,
    ) -> Result<WorldSnapshotV2, SimError> {
        let world_config = world_config_to_v2(&self.config, world_id)?;
        let cell_snapshot = self.cells.snapshot();
        let cells = CellPageV2 {
            next_cell_id: cell_snapshot.next_cell_id,
            cells: cell_snapshot.cells.iter().map(cell_to_v2).collect(),
        };
        let vm = VmPageV2 {
            states: self
                .vm_states
                .iter()
                .map(|(cell_id, state)| vm_state_to_v2(*cell_id, state))
                .collect(),
        };
        let bonds = BondPageV2 {
            next_bond_id: self.bonds.next_bond_id_raw(),
            bonds: self
                .bonds
                .iter()
                .map(|(_, bond)| BondStateV2 {
                    bond_id: bond.bond_id.raw(),
                    cell_a: bond.cell_a.raw(),
                    cell_b: bond.cell_b.raw(),
                    slot_a: bond.slot_a,
                    slot_b: bond.slot_b,
                    rest_length_raw: bond.rest_length.raw(),
                    stiffness_raw: bond.stiffness.raw(),
                    damping_raw: bond.damping.raw(),
                    strain_ticks: bond.strain_ticks,
                })
                .collect(),
        };
        let mut bodies: Vec<PhysicsBodyV2> = self
            .bodies
            .iter()
            .map(|body| PhysicsBodyV2 {
                id: body.id.raw(),
                pos_x_raw: body.pos.x.raw(),
                pos_y_raw: body.pos.y.raw(),
                vel_x_raw: body.vel.x.raw(),
                vel_y_raw: body.vel.y.raw(),
                radius_raw: body.radius.raw(),
                mass_raw: body.mass.raw(),
                alive: body.alive,
                remainders: PhysicsRemaindersV2 {
                    pos_x: body.remainders.pos_x,
                    pos_y: body.remainders.pos_y,
                    vel_x: body.remainders.vel_x,
                    vel_y: body.remainders.vel_y,
                },
            })
            .collect();
        bodies.sort_by_key(|body| body.id);
        let physics = PhysicsStateV2 {
            solver_version: self.config.physics.solver_version,
            bodies,
        };
        let width = self.world.width_cells();
        let height = self.world.height_cells();
        let mut channels: Vec<FieldChannelBufferV2> = FieldChannel::ALL
            .into_iter()
            .map(|channel| FieldChannelBufferV2 {
                channel_index: channel.index() as u8,
                current_raw: self
                    .world
                    .fields()
                    .current(channel)
                    .iter()
                    .map(|value| value.raw())
                    .collect(),
                next_raw: self
                    .world
                    .fields()
                    .next(channel)
                    .iter()
                    .map(|value| value.raw())
                    .collect(),
            })
            .collect();
        // Extra signal species are stored as additional channel buffers with
        // stable indices V2_FIELD_CHANNEL_COUNT.. (legacy leaves this empty).
        for species in 1..self.world.signal_channel_count() {
            let channel_index = (V2_FIELD_CHANNEL_COUNT + species - 1) as u8;
            channels.push(FieldChannelBufferV2 {
                channel_index,
                current_raw: self
                    .world
                    .fields()
                    .current_signal(species as u8)
                    .iter()
                    .map(|value| value.raw())
                    .collect(),
                next_raw: self
                    .world
                    .fields()
                    .next_signal(species as u8)
                    .iter()
                    .map(|value| value.raw())
                    .collect(),
            });
        }
        let mut chemistry_sinks = self.chemistry.cumulative_sinks_raw().to_vec();
        for species in 1..self.world.signal_channel_count() {
            chemistry_sinks.push(self.chemistry.cumulative_signal_sink_raw(species as u8));
        }
        let fields = FieldStateV2 {
            width,
            height,
            channels,
            flow: self
                .world
                .flow()
                .data()
                .iter()
                .map(|value| Vec2RawV2 {
                    x_raw: value.x.raw(),
                    y_raw: value.y.raw(),
                })
                .collect(),
            organic_fuel: self.organic_fuel.clone(),
            organic_detritus: self.organic_detritus.clone(),
            chemistry_cumulative_sinks_raw: chemistry_sinks,
        };
        let genome_snapshot = self.genomes.export_snapshot();
        let genomes = GenomeStoreV2 {
            next_id: genome_snapshot.next_id,
            entries: genome_snapshot
                .entries
                .iter()
                .map(|entry| GenomeEntryV2 {
                    id: entry.id.raw(),
                    digest: entry.digest,
                    bytes: entry.bytes.clone(),
                })
                .collect(),
        };
        let mut rng_streams = vec![
            RngStreamStateV2 {
                stream_id: u64::from(STREAM_SIMULATION),
                state: self.stream_simulation.state(),
                increment: self.stream_simulation.increment(),
            },
            RngStreamStateV2 {
                stream_id: u64::from(STREAM_MUTATION),
                state: self.rng_mutation.state(),
                increment: self.rng_mutation.increment(),
            },
        ];
        rng_streams.sort_by_key(|stream| stream.stream_id);
        let rng = RngStateV2 {
            streams: rng_streams,
        };
        let mut lineage_records: Vec<LineageRecordV2> = self
            .lineage
            .export_records()
            .iter()
            .map(lineage_record_to_v2)
            .collect();
        lineage_records.sort_by_key(|record| record.event_id);
        let lineage = LineageStateV2 {
            next_event_id: self.lineage.next_event_id().raw(),
            records: lineage_records,
        };
        // Capture directly from the live graph. An intermediate tracker
        // snapshot would clone every predecessor list before conversion.
        let organisms = OrganismStateV2 {
            next_organism_id: self.components.next_organism_id_raw(),
            components: self
                .components
                .components()
                .map(|component| OrganismComponentV2 {
                    id: component.id.raw(),
                    cells: component.cells.iter().map(|cell| cell.raw()).collect(),
                    creation_tick: component.creation_tick.get(),
                    predecessors: component
                        .predecessors
                        .iter()
                        .map(|organism| organism.raw())
                        .collect(),
                })
                .collect(),
            edges: self
                .components
                .edges()
                .map(|(a, b)| OrganismEdgeV2 {
                    cell_a: a.raw(),
                    cell_b: b.raw(),
                })
                .collect(),
        };
        let replay_snapshot = self.replay.snapshot();
        let replay = ReplayStateV2 {
            segment_target_bytes: u64_from_usize(replay_snapshot.limits.target_bytes()),
            segment_max_bytes: u64_from_usize(replay_snapshot.limits.max_bytes()),
            sealed_segments: replay_snapshot
                .sealed_segments
                .iter()
                .map(|segment| ReplaySegmentV2 {
                    index: segment.index(),
                    records: segment.records().iter().map(replay_record_to_v2).collect(),
                })
                .collect(),
            active_records: replay_snapshot
                .active_records
                .iter()
                .map(replay_record_to_v2)
                .collect(),
            cursor: replay_snapshot.cursor,
        };
        let pending_metabolic: Vec<PendingActionsV2> = self
            .pending_metabolic
            .iter()
            .map(|(cell_id, envelopes)| PendingActionsV2 {
                cell_id: cell_id.raw(),
                envelopes: envelopes.iter().map(action_envelope_to_v2).collect(),
            })
            .collect();
        if pending_metabolic
            .iter()
            .any(|pending| pending.envelopes.len() > V2_MAX_ACTIONS_PER_CELL)
        {
            return Err(snap_err("pending metabolic queue exceeds v2 limit"));
        }
        let divide_requests: Vec<u64> = self.divide_requests.iter().map(|id| id.raw()).collect();
        let headings: Vec<HeadingV2> = self
            .headings
            .iter()
            .map(|(cell_id, heading)| HeadingV2 {
                cell_id: cell_id.raw(),
                heading_raw: *heading,
            })
            .collect();
        let pending_attach: Vec<PendingAttachV2> = self
            .pending_attach
            .iter()
            .map(|(cell_id, request)| PendingAttachV2 {
                cell_id: cell_id.raw(),
                partner_cell_id: request.partner.raw(),
                tick: request.tick.get(),
            })
            .collect();
        let pending_hgt: Vec<PendingHgtV2> = self
            .pending_hgt
            .iter()
            .map(|(cell_id, pending)| PendingHgtV2 {
                cell_id: cell_id.raw(),
                donor_genome_id: pending.donor_genome.raw(),
                donor_cell_id: pending.donor_cell.raw(),
                tick: pending.tick.get(),
            })
            .collect();
        let cell_instructions: Vec<CellInstructionCounterV2> = self
            .instruction_counts
            .iter()
            .map(|(cell_id, instructions)| CellInstructionCounterV2 {
                cell_id: cell_id.raw(),
                instructions: *instructions,
            })
            .collect();
        let long_state = if include_long_state
            && (self.external_matter_input_raw != 0
                || self.vm_instructions_u128 != u128::from(self.counters.vm_instructions)
                || !cell_instructions.is_empty())
        {
            Some(SchedulerLongStateV2 {
                external_matter_input_raw: self.external_matter_input_raw,
                vm_instructions_u128: self.vm_instructions_u128,
                cell_instructions,
            })
        } else {
            None
        };
        let scheduler = SchedulerStateV2 {
            tick: self.tick.get(),
            sim_time_q32_32: sim_time_q32_32(self.tick.get(), self.config.cadence.base_hz),
            sim_state_hash: digest_from_array(self.state_hash()),
            counters: counters_to_v2(&self.counters),
            initial_matter_raw: self.initial_matter_raw,
            initial_energy_pool_raw: self.initial_energy_pool_raw,
            heat_raw: self.heat_raw,
            external_energy_input_raw: self.external_energy_input_raw,
            matter_decay_sink_raw: self.matter_decay_sink_raw,
            pending_metabolic,
            divide_requests,
            obstructions: self
                .obstructions
                .iter()
                .map(
                    |(id, &mask)| vitagene_protocol::snapshot_v2::ObstructionV2 {
                        cell_id: id.raw(),
                        mask,
                    },
                )
                .collect(),
            headings,
            pending_attach,
            pending_hgt,
            combat: scheduler_combat_to_v2(self),
            surface: scheduler_surface_to_v2(self),
            transmission: scheduler_transmission_to_v2(self),
            abiotic: scheduler_abiotic_to_v2(self),
            mutation: scheduler_mutation_to_v2(self),
            conjugation: scheduler_conjugation_to_v2(self),
            differentiation: scheduler_differentiation_to_v2(self),
            action_state: Some(scheduler_action_state_to_v2(self)?),
            phenotype: scheduler_phenotype_to_v2(self),
            careers: Some(self.career_snapshot()),
            long_state,
        };
        Ok(WorldSnapshotV2 {
            world_config,
            scheduler,
            cells,
            vm,
            bonds,
            fields,
            genomes,
            rng,
            lineage,
            physics,
            organisms,
            replay,
        })
    }
}
