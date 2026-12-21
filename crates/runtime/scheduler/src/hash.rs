//! Canonical state hash for [`Simulation`] (BLAKE3-256).
//!
//! The hash is a deterministic, platform-independent byte serialization of
//! authoritative state fed to BLAKE3. It covers:
//! * format domain `"vitagene-sim-state-v1"` and key configuration scalars;
//! * tick, scheduler counters, audit ledger accumulators, RNG stream states;
//! * all world field current buffers (channel order), flow field, chemistry
//!   cumulative sinks, organic fuel/detritus grids;
//! * interned genomes sorted by `GenomeId` (id + canonical bytes);
//! * cells sorted by `CellId` (all pools/state/lifecycle/bond slots);
//! * per-cell VM states sorted by `CellId` (registers, memory, fuel, flags,
//!   faults, epigenome, tick);
//! * pending metabolic action envelopes and division requests;
//! * physics bodies sorted by `CellId` (pos/vel/radius/mass/remainders) and
//!   bonds sorted by `BondId`;
//! * component tracker cell→organism mapping and next organism id;
//! * lineage records in canonical `(birth_depth, genome_id, event_id)` order;
//!   repeated genome occurrences and Crossover edges are covered by an additive
//!   domain-separated extension active only for those new paths so legacy
//!   state hashes stay byte-identical.
//!
//! Derived analytics rows and the replay journal are intentionally excluded.
//! Any two runs with the same seed, configuration and external inputs produce
//! identical hashes at every tick boundary.

use vitagene_cell::LifecycleState;
use vitagene_core::{Fx, Tick};
use vitagene_genevm::VmState;
use vitagene_physics::PhysicsBody;
use vitagene_replay::Phase;

use crate::actions::encode_envelope;
use crate::audit::SimCounters;
use crate::sim::Simulation;

fn put_u8(h: &mut blake3::Hasher, value: u8) {
    h.update(&[value]);
}

fn put_bool(h: &mut blake3::Hasher, value: bool) {
    put_u8(h, u8::from(value));
}

fn put_u16(h: &mut blake3::Hasher, value: u16) {
    h.update(&value.to_le_bytes());
}

fn put_u32(h: &mut blake3::Hasher, value: u32) {
    h.update(&value.to_le_bytes());
}

fn put_u64(h: &mut blake3::Hasher, value: u64) {
    h.update(&value.to_le_bytes());
}

fn put_i32(h: &mut blake3::Hasher, value: i32) {
    h.update(&value.to_le_bytes());
}

fn put_i64(h: &mut blake3::Hasher, value: i64) {
    h.update(&value.to_le_bytes());
}

fn put_bytes(h: &mut blake3::Hasher, bytes: &[u8]) {
    put_u64(h, bytes.len() as u64);
    h.update(bytes);
}

fn put_str(h: &mut blake3::Hasher, text: &str) {
    put_bytes(h, text.as_bytes());
}

fn put_option_u64(h: &mut blake3::Hasher, value: Option<u64>) {
    match value {
        Some(v) => {
            put_u8(h, 1);
            put_u64(h, v);
        }
        None => put_u8(h, 0),
    }
}

fn put_option_tick(h: &mut blake3::Hasher, value: Option<Tick>) {
    put_option_u64(h, value.map(Tick::get));
}

fn put_fx(h: &mut blake3::Hasher, value: Fx) {
    put_i32(h, value.raw());
}

fn put_vec2(h: &mut blake3::Hasher, value: vitagene_core::Vec2) {
    put_i32(h, value.x.raw());
    put_i32(h, value.y.raw());
}

fn put_lifecycle(h: &mut blake3::Hasher, lifecycle: &LifecycleState) {
    match lifecycle {
        LifecycleState::Active => put_u8(h, 0),
        LifecycleState::Replicating {
            started_tick,
            genome_len_instructions,
            duration_ticks,
            elapsed_ticks,
            reserved_b_raw,
            reserved_m_raw,
        } => {
            put_u8(h, 1);
            put_u64(h, started_tick.get());
            put_u32(h, *genome_len_instructions);
            put_u32(h, *duration_ticks);
            put_u32(h, *elapsed_ticks);
            put_i32(h, *reserved_b_raw);
            put_i32(h, *reserved_m_raw);
        }
        LifecycleState::ReadyToDivide {
            started_tick,
            ready_tick,
            expires_tick,
            genome_len_instructions,
            duration_ticks,
            reserved_b_raw,
            reserved_m_raw,
        } => {
            put_u8(h, 2);
            put_u64(h, started_tick.get());
            put_u64(h, ready_tick.get());
            put_u64(h, expires_tick.get());
            put_u32(h, *genome_len_instructions);
            put_u32(h, *duration_ticks);
            put_i32(h, *reserved_b_raw);
            put_i32(h, *reserved_m_raw);
        }
        LifecycleState::Dead { cause } => {
            put_u8(h, 3);
            put_str(h, cause.name());
        }
    }
}

fn put_vm_state(h: &mut blake3::Hasher, state: &VmState) {
    for reg in &state.registers {
        put_i32(h, *reg);
    }
    put_bytes(h, &state.memory);
    put_u32(h, state.ip);
    put_u16(h, state.active_gene);
    put_i32(h, state.fuel);
    put_bool(h, state.flags.eq);
    put_bool(h, state.flags.lt);
    put_bool(h, state.flags.gt);
    put_u32(h, state.faults);
    match state.last_fault {
        Some(kind) => {
            put_u8(h, 1);
            put_str(h, kind.name());
        }
        None => put_u8(h, 0),
    }
    put_bool(h, state.halted);
    put_u64(h, state.epigenome.active.len() as u64);
    for active in &state.epigenome.active {
        put_bool(h, *active);
    }
    put_u64(h, state.tick);
}

fn put_counters(h: &mut blake3::Hasher, counters: &SimCounters, vgen_v2_domain: bool) {
    put_u64(h, counters.ticks_stepped);
    put_u64(h, counters.births);
    put_u64(h, counters.deaths);
    put_u64(h, counters.replication_starts);
    put_u64(h, counters.replication_rejections);
    put_u64(h, counters.division_attempts);
    put_u64(h, counters.division_rejections);
    put_u64(h, counters.mutation_events);
    put_option_tick(h, counters.last_birth_tick);
    put_option_tick(h, counters.last_death_tick);
    put_u64(h, counters.vm_ticks);
    put_u64(h, counters.vm_instructions);
    put_u64(h, counters.vm_faults);
    put_i64(h, counters.vm_energy_spent_raw);
    put_u64(h, counters.action_envelopes);
    put_u64(h, counters.action_rejected);
    put_i64(h, counters.replication_energy_spent_raw);
    put_i64(h, counters.division_energy_spent_raw);
    put_i64(h, counters.maintenance_paid_raw);
    put_u64(h, counters.metabolic_applied);
    put_u64(h, counters.metabolic_rejected);
    put_u64(h, counters.metabolic_deduplicated);
    put_u64(h, counters.unsupported_actions);
    put_u64(h, counters.moves);
    put_u64(h, counters.rotates);
    put_u64(h, counters.thrusts);
    put_u64(h, counters.attach_requests);
    put_u64(h, counters.attaches);
    put_u64(h, counters.attach_rejections);
    put_u64(h, counters.detaches);
    put_u64(h, counters.transfers);
    put_u64(h, counters.emits);
    put_u64(h, counters.receives);
    put_u64(h, counters.repairs);
    put_u64(h, counters.hgt_exchanges);
    put_u64(h, counters.hgt_integrations);
    put_u64(h, counters.hgt_rejections);
    put_u64(h, counters.bond_upkeep_charged);
    put_u64(h, counters.bond_upkeep_ruptures);
    put_i64(h, counters.move_energy_spent_raw);
    put_i64(h, counters.rotate_energy_spent_raw);
    put_i64(h, counters.thrust_energy_spent_raw);
    put_i64(h, counters.attach_energy_spent_raw);
    put_i64(h, counters.transfer_energy_spent_raw);
    put_i64(h, counters.emit_energy_spent_raw);
    put_i64(h, counters.repair_energy_spent_raw);
    put_i64(h, counters.hgt_energy_spent_raw);
    put_i64(h, counters.bond_upkeep_energy_spent_raw);
    put_u64(h, counters.chemistry_steps);
    put_u64(h, counters.metabolism_steps);
    put_u64(h, counters.evolution_steps);
    put_u64(h, counters.physics_steps);
    put_u64(h, counters.stats_samples);
    put_i64(h, counters.physics_heat_raw);
    if vgen_v2_domain {
        // Domain-separated VGEN v2 extension so legacy VGEN v1/v2 worlds keep
        // their exact state hashes while v2 mutator/fidelity state is covered.
        put_bytes(h, b"vitagene-sim-mutation-counters-v1");
        for count in counters.mutation_kind_counts {
            put_u64(h, count);
        }
        put_u64(h, counters.crossover_mutations);
        put_i64(h, counters.fidelity_energy_spent_raw);
    }
}

fn put_body(h: &mut blake3::Hasher, body: &PhysicsBody) {
    put_u64(h, body.id.raw());
    put_vec2(h, body.pos);
    put_vec2(h, body.vel);
    put_fx(h, body.radius);
    put_fx(h, body.mass);
    put_bool(h, body.alive);
    put_u32(h, body.remainders.pos_x);
    put_u32(h, body.remainders.pos_y);
    put_u32(h, body.remainders.vel_x);
    put_u32(h, body.remainders.vel_y);
}

impl Simulation {
    /// Computes the canonical BLAKE3-256 state hash for the committed tick.
    pub fn state_hash(&self) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        h.update(match self.config.ruleset {
            crate::Ruleset::Legacy => b"vitagene-sim-state-v1",
            crate::Ruleset::Ecology => b"vitagene-sim-state-v2",
            crate::Ruleset::EcologyV3 => b"vitagene-sim-state-v3",
            crate::Ruleset::EcologyV4 => b"vitagene-sim-state-v4",
            crate::Ruleset::EcologyV5 => b"vitagene-sim-state-v5",
            crate::Ruleset::EcologyV6 => b"vitagene-sim-state-v6",
            crate::Ruleset::EcologyV7 => b"vitagene-sim-state-v7",
            crate::Ruleset::EcologyV8 => b"vitagene-sim-state-v8",
            crate::Ruleset::EcologyV9 => b"vitagene-sim-state-v9",
            crate::Ruleset::EcologyV10 => b"vitagene-sim-state-v10",
            crate::Ruleset::EcologyV11 => b"vitagene-sim-state-v11",
            crate::Ruleset::EcologyV12 => b"vitagene-sim-state-v12",
        });

        let cfg = &self.config;
        put_u64(&mut h, cfg.seed);
        put_u32(&mut h, cfg.world.width_cells);
        put_u32(&mut h, cfg.world.height_cells);
        put_fx(&mut h, cfg.world.cell_size);
        put_u32(&mut h, cfg.world.chunk_size);
        put_u8(&mut h, u8::from(cfg.world.boundary.is_toroidal()));
        put_fx(&mut h, cfg.world.spatial_cell_size);
        put_u32(&mut h, cfg.initial_cells);
        put_u32(&mut h, cfg.max_cells);
        put_fx(&mut h, cfg.initial_spacing);
        put_i32(&mut h, cfg.light_uniform_raw);
        put_i32(&mut h, cfg.light_gradient_raw_per_cell);
        match cfg.light_gradient {
            Some(gradient) => {
                put_u8(&mut h, 1);
                put_i32(&mut h, gradient.min_raw);
                put_i32(&mut h, gradient.max_raw);
                put_u8(
                    &mut h,
                    match gradient.axis {
                        crate::config::LightAxis::X => 0,
                        crate::config::LightAxis::Y => 1,
                    },
                );
            }
            None => put_u8(&mut h, 0),
        }
        match cfg.light_cycle {
            Some(cycle) => {
                put_u8(&mut h, 1);
                put_u64(&mut h, cycle.period_ticks);
                put_u64(&mut h, cycle.on_ticks);
                put_i32(&mut h, cycle.on_level_raw);
                put_i32(&mut h, cycle.off_level_raw);
            }
            None => put_u8(&mut h, 0),
        }
        put_i32(&mut h, cfg.nutrients_uniform_raw);
        match cfg.nutrient_patches {
            Some(patches) => {
                put_u8(&mut h, 1);
                put_u64(&mut h, patches.seed);
                put_u32(&mut h, patches.count);
                put_u32(&mut h, patches.radius);
                put_i32(&mut h, patches.inside_raw);
                put_i32(&mut h, patches.outside_raw);
            }
            None => put_u8(&mut h, 0),
        }
        put_i32(&mut h, cfg.toxins_uniform_raw);
        put_i32(&mut h, cfg.temperature_uniform_raw);
        put_i64(&mut h, cfg.initial_fuel_raw_per_cell);
        put_i64(&mut h, cfg.initial_detritus_raw_per_cell);
        for rate in cfg.chemistry.diffusion_rates {
            put_fx(&mut h, rate);
        }
        for rate in cfg.chemistry.decay_rates {
            put_fx(&mut h, rate);
        }
        put_fx(&mut h, cfg.chemistry.advection_strength);
        // Legacy signaling configuration leaves the hash byte stream
        // unchanged; non-legacy multichannel configuration is appended.
        if !cfg.signaling.is_legacy() {
            put_u8(&mut h, 0x53);
            put_u8(&mut h, cfg.signaling.channel_count());
            for species in 0..cfg.signaling.channel_count() {
                match cfg.signaling.rate_overrides()[species as usize] {
                    Some(rate) => {
                        put_u8(&mut h, 1);
                        put_fx(&mut h, rate.diffusion_rate);
                        put_fx(&mut h, rate.decay_rate);
                    }
                    None => put_u8(&mut h, 0),
                }
            }
            for route in cfg.signaling.emit_routes() {
                put_u8(&mut h, *route);
            }
            for slot in cfg.signaling.receive_slots() {
                put_u8(&mut h, *slot);
            }
        }
        put_u32(&mut h, cfg.cadence.base_hz);
        put_u32(&mut h, cfg.cadence.environment_hz);
        put_u32(&mut h, cfg.cadence.perception_hz);
        put_u32(&mut h, cfg.cadence.genevm_hz);
        put_u32(&mut h, cfg.cadence.metabolism_hz);
        put_u32(&mut h, cfg.cadence.physics_hz);
        put_u32(&mut h, cfg.cadence.evolution_hz);
        put_u32(&mut h, cfg.cadence.statistics_hz);
        put_i32(&mut h, cfg.cell.initial_energy_raw);
        put_i32(&mut h, cfg.cell.initial_biomass_raw);
        put_i32(&mut h, cfg.cell.initial_membrane_raw);
        put_i32(&mut h, cfg.cell.maintenance_cost_raw);
        put_i32(&mut h, cfg.cell.replication_min_energy_raw);
        put_i32(&mut h, cfg.cell.division_cost_raw);
        put_i32(&mut h, cfg.cell.min_daughter_energy_raw);
        put_u32(&mut h, cfg.vm.instructions_per_tick);
        put_i32(&mut h, cfg.vm.gene_activation_base_cost);
        put_i32(&mut h, cfg.vm.fault_cost);
        for cost in cfg.vm.costs {
            put_i32(&mut h, cost);
        }
        put_bool(&mut h, cfg.offspring.mutation_enabled);
        put_u32(&mut h, cfg.offspring.mutation_rate_ppm);
        let vgen_v2_domain = cfg.offspring.fidelity_cost_per_full_raw
            != vitagene_evolution::DEFAULT_FIDELITY_COST_PER_FULL_RAW
            || self
                .genomes
                .iter()
                .any(|(_, genome)| genome.mutator_locus().is_some());
        if vgen_v2_domain {
            put_bytes(&mut h, b"vitagene-offspring-vgen-v2-v1");
            put_i32(&mut h, cfg.offspring.fidelity_cost_per_full_raw);
        }
        if cfg.physics.solver_version != vitagene_physics::PHYSICS_SOLVER_VERSION {
            put_bytes(&mut h, b"vitagene-contact-grid-v2");
            put_u16(&mut h, cfg.physics.solver_version);
        }
        put_fx(&mut h, cfg.physics.drag);
        put_fx(&mut h, cfg.physics.contact_stiffness);
        let morpho = cfg.morphogenesis_config();
        put_u16(&mut h, morpho.version);
        put_fx(&mut h, morpho.attach_max_distance_factor);
        put_u64(&mut h, morpho.attach_intent_window_ticks);
        put_fx(&mut h, morpho.bond_creation_energy_per_side);
        put_fx(&mut h, morpho.bond_creation_matter_per_side);
        put_fx(&mut h, morpho.bond_upkeep_energy_per_side);
        put_u64(&mut h, morpho.bond_upkeep_interval_ticks);
        put_fx(&mut h, morpho.division_spawn_gap);
        let mech = &cfg.mechanics;
        put_i32(&mut h, mech.move_base_cost_raw);
        put_i32(&mut h, mech.move_per_unit_cost_raw);
        put_fx(&mut h, mech.move_max_distance);
        put_i32(&mut h, mech.rotate_cost_raw);
        put_i32(&mut h, mech.thrust_base_cost_raw);
        put_i32(&mut h, mech.thrust_per_force_cost_raw);
        put_fx(&mut h, mech.thrust_max_force);
        put_i32(&mut h, mech.emit_base_cost_raw);
        put_i32(&mut h, mech.emit_per_strength_cost_raw);
        put_fx(&mut h, mech.emit_max_strength);
        put_i32(&mut h, mech.transfer_cost_raw);
        put_i32(&mut h, mech.hgt_exchange_cost_raw);
        put_i32(&mut h, mech.hgt_integrate_cost_raw);
        put_fx(&mut h, mech.hgt_contact_factor);
        put_fx(&mut h, mech.partner_search_radius);

        put_u64(&mut h, self.tick.get());
        put_counters(&mut h, &self.counters, vgen_v2_domain);
        put_i64(&mut h, self.initial_matter_raw);
        put_i64(&mut h, self.initial_energy_pool_raw);
        put_i64(&mut h, self.heat_raw);
        put_i64(&mut h, self.external_energy_input_raw);
        put_i64(&mut h, self.external_matter_input_raw);
        put_i64(&mut h, self.matter_decay_sink_raw);

        // RNG streams (stateful Pcg32 states are authoritative).
        put_u64(&mut h, self.stream_simulation.state());
        put_u64(&mut h, self.stream_simulation.increment());
        put_u64(&mut h, self.rng_mutation.state());
        put_u64(&mut h, self.rng_mutation.increment());

        // World scalar fields, flow field, chemistry sinks.
        for channel in vitagene_world::FieldChannel::ALL {
            let values = self.world.fields().current(channel);
            put_u64(&mut h, values.len() as u64);
            for value in values {
                put_i32(&mut h, value.raw());
            }
        }
        if !cfg.signaling.is_legacy() {
            for species in 1..self.world.signal_channel_count() {
                let values = self.world.fields().current_signal(species as u8);
                put_u64(&mut h, values.len() as u64);
                for value in values {
                    put_i32(&mut h, value.raw());
                }
            }
        }
        let flow = self.world.flow().data();
        put_u64(&mut h, flow.len() as u64);
        for value in flow {
            put_vec2(&mut h, *value);
        }
        for sink in self.chemistry.cumulative_sinks_raw() {
            put_i64(&mut h, *sink);
        }
        if !cfg.signaling.is_legacy() {
            for species in 1..self.world.signal_channel_count() {
                put_i64(
                    &mut h,
                    self.chemistry.cumulative_signal_sink_raw(species as u8),
                );
            }
        }
        put_u64(&mut h, self.organic_fuel.len() as u64);
        for value in &self.organic_fuel {
            put_i64(&mut h, *value);
        }
        put_u64(&mut h, self.organic_detritus.len() as u64);
        for value in &self.organic_detritus {
            put_i64(&mut h, *value);
        }

        // Genome store sorted by GenomeId.
        put_u64(&mut h, self.genomes.len() as u64);
        for (id, bytes) in self.genomes.iter_bytes() {
            put_u64(&mut h, id.raw());
            put_bytes(&mut h, bytes);
        }

        // Cells sorted by CellId.
        put_u64(&mut h, self.cells.len() as u64);
        for cell in self.cells.iter() {
            put_u64(&mut h, cell.id.raw());
            put_u64(&mut h, cell.genome.raw());
            put_vec2(&mut h, cell.position);
            put_vec2(&mut h, cell.velocity);
            put_fx(&mut h, cell.radius);
            put_i32(&mut h, cell.energy_raw);
            put_i32(&mut h, cell.n_raw);
            put_i32(&mut h, cell.f_raw);
            put_i32(&mut h, cell.b_raw);
            put_i32(&mut h, cell.m_raw);
            put_i32(&mut h, cell.d_raw);
            put_i32(&mut h, cell.x_raw);
            put_u64(&mut h, cell.age_ticks);
            put_u64(&mut h, cell.birth_tick.get());
            put_u32(&mut h, cell.birth_depth);
            put_i32(&mut h, cell.membrane_integrity_raw);
            put_i32(&mut h, cell.damage_raw);
            put_i32(&mut h, cell.light_accumulator_raw);
            put_bool(&mut h, cell.alive);
            put_lifecycle(&mut h, &cell.lifecycle);
            for slot in &cell.bond_slots {
                put_option_u64(&mut h, slot.map(|bond| bond.raw()));
            }
        }

        // Per-cell VM states sorted by CellId.
        put_u64(&mut h, self.vm_states.len() as u64);
        for (id, state) in &self.vm_states {
            put_u64(&mut h, id.raw());
            put_vm_state(&mut h, state);
        }

        // Pending metabolic envelopes sorted by CellId, FIFO within cell.
        put_u64(&mut h, self.pending_metabolic.len() as u64);
        for (id, list) in &self.pending_metabolic {
            put_u64(&mut h, id.raw());
            put_u32(&mut h, list.len() as u32);
            for envelope in list {
                let mut buffer = Vec::new();
                encode_envelope(envelope, &mut buffer);
                put_bytes(&mut h, &buffer);
            }
        }
        put_u64(&mut h, self.divide_requests.len() as u64);
        for id in &self.divide_requests {
            put_u64(&mut h, id.raw());
        }

        // Cell headings (Q16.16 turns) sorted by CellId.
        put_u64(&mut h, self.headings.len() as u64);
        for (id, heading) in &self.headings {
            put_u64(&mut h, id.raw());
            put_i32(&mut h, *heading);
        }

        // Pending mutual ATTACH requests sorted by source CellId.
        put_u64(&mut h, self.pending_attach.len() as u64);
        for (id, request) in &self.pending_attach {
            put_u64(&mut h, id.raw());
            put_u64(&mut h, request.partner.raw());
            put_u64(&mut h, request.tick.get());
        }

        // Pending HGT fragment acquisitions sorted by recipient CellId.
        put_u64(&mut h, self.pending_hgt.len() as u64);
        for (id, pending) in &self.pending_hgt {
            put_u64(&mut h, id.raw());
            put_u64(&mut h, pending.donor_genome.raw());
            put_u64(&mut h, pending.donor_cell.raw());
            put_u64(&mut h, pending.tick.get());
        }

        // Physics bodies sorted by CellId.
        let mut body_refs: Vec<&PhysicsBody> = self.bodies.iter().collect();
        body_refs.sort_by_key(|body| body.id);
        put_u64(&mut h, body_refs.len() as u64);
        for body in body_refs {
            put_body(&mut h, body);
        }

        // Bonds sorted by BondId (BondStore iterates in ascending order).
        put_u64(&mut h, self.bonds.len() as u64);
        for (bond_id, bond) in self.bonds.iter() {
            put_u64(&mut h, bond_id.raw());
            put_u64(&mut h, bond.cell_a.raw());
            put_u64(&mut h, bond.cell_b.raw());
            put_u8(&mut h, bond.slot_a);
            put_u8(&mut h, bond.slot_b);
            put_fx(&mut h, bond.rest_length);
            put_fx(&mut h, bond.stiffness);
            put_fx(&mut h, bond.damping);
            put_u32(&mut h, bond.strain_ticks);
        }

        // Component tracker: derived organism mapping for live cells + allocator.
        let mut organism_ids: Vec<(u64, u64)> = self
            .cells
            .iter()
            .map(|cell| {
                (
                    cell.id.raw(),
                    self.components
                        .component_of(cell.id)
                        .map(|organism| organism.raw())
                        .unwrap_or(0),
                )
            })
            .collect();
        organism_ids.sort_unstable();
        put_u64(&mut h, organism_ids.len() as u64);
        for (cell, organism) in organism_ids {
            put_u64(&mut h, cell);
            put_u64(&mut h, organism);
        }
        put_u64(&mut h, self.components.next_organism_id_raw());

        // Lineage records in canonical (birth_depth, genome_id, event_id) order.
        let records = self.lineage.records_sorted();
        put_u64(&mut h, records.len() as u64);
        for record in &records {
            put_u64(&mut h, record.genome_id.raw());
            put_u32(&mut h, record.parent_genome_ids.len() as u32);
            for parent in &record.parent_genome_ids {
                put_u64(&mut h, parent.raw());
            }
            put_str(&mut h, record.mutation_kind.as_str());
            put_u64(&mut h, record.tick.get());
            put_u64(&mut h, record.cell_id.raw());
            put_u64(&mut h, record.lineage_id.raw());
            put_u32(&mut h, record.birth_depth);
            put_str(&mut h, record.fate.as_str());
            match record.genome_digest {
                Some(digest) => {
                    put_u8(&mut h, 1);
                    h.update(&digest);
                }
                None => put_u8(&mut h, 0),
            }
        }
        // Additive provenance extension: active only when the same GenomeId has
        // repeated independent lineage occurrences (convergence/HGT) or when a
        // Crossover event/edge exists (VIT-112), preserving legacy hashes.
        let has_repeated_genome = {
            let mut seen = std::collections::BTreeSet::new();
            records.iter().any(|record| !seen.insert(record.genome_id))
        };
        let has_crossover = records.iter().any(|record| {
            record.mutation_kind == vitagene_lineage::MutationKind::Crossover
                || record
                    .edges
                    .iter()
                    .any(|edge| edge.kind == vitagene_lineage::EdgeKind::Crossover)
        });
        if has_repeated_genome || has_crossover {
            put_u8(&mut h, 0x4c);
            put_u64(&mut h, records.len() as u64);
            for record in &records {
                put_u64(&mut h, record.event_id.raw());
                put_u64(&mut h, record.genome_id.raw());
                put_u64(&mut h, record.parent_genome_ids.len() as u64);
                for parent in &record.parent_genome_ids {
                    put_u64(&mut h, parent.raw());
                }
                put_u64(&mut h, record.edges.len() as u64);
                for edge in &record.edges {
                    put_u64(&mut h, edge.parent_genome_id.raw());
                    put_u64(&mut h, edge.child_genome_id.raw());
                    put_str(&mut h, edge.kind.as_str());
                }
                put_str(&mut h, record.mutation_kind.as_str());
                put_u64(&mut h, record.tick.get());
                put_u64(&mut h, record.cell_id.raw());
                put_u64(&mut h, record.lineage_id.raw());
                put_u32(&mut h, record.birth_depth);
                put_str(&mut h, record.fate.as_str());
                match record.genome_digest {
                    Some(digest) => {
                        put_u8(&mut h, 1);
                        h.update(&digest);
                    }
                    None => put_u8(&mut h, 0),
                }
            }
        }

        // Additive combat configuration hashes only when non-default so the
        // canonical v2 stream for existing worlds remains byte-identical.
        if cfg.combat != crate::config::CombatConfig::default() {
            let combat = &cfg.combat;
            put_u8(&mut h, 0x43);
            put_i64(&mut h, combat.puncture_cost_raw);
            put_i32(&mut h, combat.puncture_damage_raw);
            put_i64(&mut h, combat.digest_cost_raw);
            put_i32(&mut h, combat.digest_max_dose_raw);
            put_i32(&mut h, combat.digest_damage_raw);
            put_i32(&mut h, combat.digest_energy_raw);
            put_i32(&mut h, combat.digest_heat_divisor);
            put_i32(&mut h, combat.digest_biomass_ratio);
            put_i32(&mut h, combat.reinforce_base_cost_raw);
            put_i32(&mut h, combat.reinforce_per_amount_cost_raw);
            put_i32(&mut h, combat.reinforce_max_amount_raw);
            put_u64(&mut h, combat.reinforce_duration_ticks);
            put_i32(&mut h, combat.toxin_excretion_base_cost_raw);
            put_i32(&mut h, combat.toxin_excretion_per_q_cost_raw);
            put_i32(&mut h, combat.toxin_excretion_max_raw);
            put_i32(&mut h, combat.toxin_damage_per_q_tick_raw);
        }
        // Additive surface/compatibility extension: only emitted when surface
        // configuration or compatibility activity is non-default, preserving
        // canonical bytes for legacy/default worlds.
        if self.surface_extension_active() {
            put_u8(&mut h, 0x54);
            put_fx(&mut h, cfg.mechanics.surface_sensor_radius);
            put_bool(&mut h, cfg.mechanics.surface_compatibility_enabled);
            put_i32(&mut h, cfg.mechanics.attach_min_surface_similarity_raw);
            put_i32(&mut h, cfg.mechanics.exchange_min_surface_similarity_raw);
            put_i32(&mut h, cfg.combat.puncture_min_surface_similarity_raw);
            put_i32(&mut h, cfg.combat.digest_min_surface_similarity_raw);
            put_u64(&mut h, self.counters.surface_compatibility_rejections);
            put_u64(&mut h, self.counters.attach_surface_rejections);
            put_u64(&mut h, self.counters.exchange_surface_rejections);
            put_u64(&mut h, self.counters.immune_rejections);
            let table = self.kin_profile_table();
            put_u64(&mut h, table.len() as u64);
            for (cell_id, markers) in &table {
                put_u64(&mut h, cell_id.raw());
                h.update(&markers.identity_hash());
            }
        }
        // Additive kin-recognition threshold extension: omitted at the legacy
        // default so existing canonical state hashes stay byte-identical.
        if !crate::config::kin_threshold_is_default(cfg) {
            put_u8(&mut h, 0x4b);
            put_i32(&mut h, cfg.mechanics.kin_relatedness_threshold_q16);
        }
        // Additive KIN1 mutation probability extension: omitted at the default
        // 5000 ppm so legacy/default state hashes stay byte-identical.
        if !crate::config::kin_mutation_probability_is_default(cfg) {
            put_u8(&mut h, 0x59);
            put_u32(&mut h, cfg.offspring.kin_mutation_probability_ppm);
        }
        // Additive transmission configuration hashes only when non-default so
        // legacy/default streams stay byte-identical.
        let transmission = &cfg.transmission;
        if transmission != &vitagene_signaling::TransmissionConfig::default() {
            put_u8(&mut h, 0x4e);
            put_bool(&mut h, transmission.enabled);
            put_u8(&mut h, transmission.emit_channel);
            put_u8(&mut h, transmission.receive_slot);
            put_fx(&mut h, transmission.default_weight);
            put_fx(&mut h, transmission.min_weight);
            put_fx(&mut h, transmission.max_weight);
            put_fx(&mut h, transmission.threshold);
            put_u32(&mut h, transmission.delay_ticks);
            put_u32(&mut h, transmission.max_delay_ticks);
            put_fx(&mut h, transmission.decay_rate);
            put_fx(&mut h, transmission.potential_cap);
            put_fx(&mut h, transmission.max_impulse_strength);
            put_i64(&mut h, transmission.maintenance_cost_per_side_raw);
            put_i64(&mut h, transmission.transmit_cost_raw);
            put_fx(&mut h, transmission.plasticity_rate);
            put_i64(&mut h, transmission.plasticity_cost_raw);
            put_u32(&mut h, transmission.max_pending_impulses);
        }
        // Additive bond-junction transmission state sorted by BondId
        // (omitted when disabled/inactive so legacy/default streams unchanged).
        if self.transmission_extension_active() {
            put_u8(&mut h, 0x4a);
            let c = &self.counters;
            put_u64(&mut h, c.transmission_emits);
            put_u64(&mut h, c.transmission_impulses_queued);
            put_u64(&mut h, c.transmission_impulses_delivered);
            put_u64(&mut h, c.transmission_impulses_dropped);
            put_u64(&mut h, c.transmission_fires);
            put_u64(&mut h, c.transmission_plasticity_updates);
            put_u64(&mut h, c.transmission_plasticity_strengthened);
            put_u64(&mut h, c.transmission_plasticity_weakened);
            put_u64(&mut h, c.transmission_rejections);
            put_i64(&mut h, c.transmission_energy_spent_raw);
            put_u64(&mut h, c.transmission_maintenance_charged);
            put_i64(&mut h, c.transmission_maintenance_energy_spent_raw);
            put_i64(&mut h, c.transmission_plasticity_energy_spent_raw);
            put_u64(&mut h, self.transmission_junctions.len() as u64);
            for (bond_id, junction) in &self.transmission_junctions {
                put_u64(&mut h, bond_id.raw());
                put_i32(&mut h, junction.weight_raw);
                put_i32(&mut h, junction.threshold_raw);
                put_u32(&mut h, junction.delay_ticks);
                put_i32(&mut h, junction.decay_rate_raw);
                for direction in [&junction.a_to_b, &junction.b_to_a] {
                    put_i32(&mut h, direction.potential_raw);
                    put_u64(&mut h, direction.pending.len() as u64);
                    for impulse in direction.pending.iter() {
                        put_u64(&mut h, impulse.due_tick);
                        put_i32(&mut h, impulse.amplitude_raw);
                    }
                }
            }
        }
        // Active reinforcement protection sorted by CellId (omitted when empty).
        if !self.reinforcements.is_empty() {
            put_u8(&mut h, 0x52);
            put_u64(&mut h, self.reinforcements.len() as u64);
            for (cell_id, entry) in &self.reinforcements {
                put_u64(&mut h, cell_id.raw());
                put_i32(&mut h, entry.amount_raw);
                put_u64(&mut h, entry.expires_tick.get());
            }
        }
        if cfg.ruleset.senses_obstacles() {
            put_u64(&mut h, self.obstructions.len() as u64);
            for (id, mask) in &self.obstructions {
                put_u64(&mut h, id.raw());
                put_u8(&mut h, *mask);
            }
        }
        if cfg.ruleset.uses_living_membrane() {
            put_u64(&mut h, self.tissue.len() as u64);
            for (id, trace) in &self.tissue {
                put_u64(&mut h, id.raw());
                put_u64(&mut h, trace.impact_until);
                put_u64(&mut h, trace.gap_until);
                put_i32(&mut h, trace.site.x.raw());
                put_i32(&mut h, trace.site.y.raw());
                if cfg.ruleset.uses_wound_closure() {
                    put_u64(&mut h, trace.pending.len() as u64);
                    for &(site, until) in &trace.pending {
                        put_u64(&mut h, until);
                        put_i32(&mut h, site.x.raw());
                        put_i32(&mut h, site.y.raw());
                    }
                }
            }
        }
        // Additive VIT-113 abiotic/config counters extension: omitted when the
        // config is neutral and all counters are zero so legacy/default state
        // hashes remain byte-identical.
        let abiotic = &cfg.abiotic;
        if cfg.ruleset.uses_gas_cycle() {
            for pattern in [abiotic.oxygen_patches, abiotic.carbon_dioxide_patches] {
                put_u8(&mut h, u8::from(pattern.is_some()));
                if let Some(p) = pattern {
                    put_u64(&mut h, p.seed);
                    put_u32(&mut h, p.count);
                    put_u32(&mut h, p.radius);
                    put_i32(&mut h, p.inside_raw);
                    put_i32(&mut h, p.outside_raw);
                }
            }
        }
        let counters = &self.counters;
        if !crate::config::abiotic_config_is_default(cfg)
            || counters.decomposition_processed_raw != 0
            || counters.thermal_damage_raw != 0
            || counters.metabolic_temperature_deferred != 0
        {
            put_u8(&mut h, 0x41);
            put_fx(&mut h, abiotic.decomposition_rate_q16);
            put_i32(&mut h, abiotic.oxygen_uniform_raw);
            put_i32(&mut h, abiotic.carbon_dioxide_uniform_raw);
            match abiotic.toxin_patches {
                Some(p) => {
                    put_u8(&mut h, 1);
                    put_u64(&mut h, p.seed);
                    put_u32(&mut h, p.count);
                    put_u32(&mut h, p.radius);
                    put_i32(&mut h, p.inside_raw);
                    put_i32(&mut h, p.outside_raw);
                }
                None => put_u8(&mut h, 0),
            }
            match abiotic.temperature_patches {
                Some(p) => {
                    put_u8(&mut h, 1);
                    put_u64(&mut h, p.seed);
                    put_u32(&mut h, p.count);
                    put_u32(&mut h, p.radius);
                    put_i32(&mut h, p.inside_raw);
                    put_i32(&mut h, p.outside_raw);
                }
                None => put_u8(&mut h, 0),
            }
            match abiotic.temperature_cycle {
                Some(c) => {
                    put_u8(&mut h, 1);
                    put_u64(&mut h, c.period_ticks);
                    put_u64(&mut h, c.high_ticks);
                    put_i32(&mut h, c.high_level_raw);
                    put_i32(&mut h, c.low_level_raw);
                }
                None => put_u8(&mut h, 0),
            }
            let temperature = &abiotic.temperature;
            put_i32(&mut h, temperature.reference_raw);
            put_i32(&mut h, temperature.safe_min_raw);
            put_i32(&mut h, temperature.safe_max_raw);
            put_i32(&mut h, temperature.reaction_min_factor_raw);
            put_i32(&mut h, temperature.maintenance_slope_raw);
            put_i32(&mut h, temperature.thermal_damage_per_span_raw);
            put_i64(&mut h, counters.decomposition_processed_raw);
            put_i64(&mut h, counters.thermal_damage_raw);
            put_u64(&mut h, counters.metabolic_temperature_deferred);
        }

        // Additive VIT-112 conjugation config/counters extension: omitted when
        // both are default/zero so legacy/default state hashes stay byte-identical.
        let conjugation = &cfg.conjugation;
        if !crate::config::conjugation_config_is_default(cfg)
            || counters.conjugation_crossovers != 0
            || counters.conjugation_energy_spent_raw != 0
        {
            put_u8(&mut h, 0x58);
            put_bool(&mut h, conjugation.enabled);
            put_i32(&mut h, conjugation.crossover_cost_raw);
            put_u64(&mut h, counters.conjugation_crossovers);
            put_i64(&mut h, counters.conjugation_energy_spent_raw);
        }

        // Additive VIT-110 differentiation/epigenome-inheritance extension:
        // omitted when the config is legacy-default and no new counters are
        // set, preserving legacy/default state hashes byte-identically.
        let differentiation = &cfg.differentiation;
        if !crate::config::differentiation_config_is_default(cfg)
            || counters.epigenome_inheritance_events != 0
            || counters.epigenome_inheritance_marks != 0
            || counters.epigenome_inheritance_energy_spent_raw != 0
            || counters.oriented_divisions != 0
        {
            put_u8(&mut h, 0x44);
            put_u8(&mut h, differentiation.epigenome_inheritance.as_u8());
            put_bool(&mut h, differentiation.oriented_division);
            put_i32(&mut h, differentiation.inheritance_cost_per_mark_raw);
            put_i32(&mut h, differentiation.division_energy_child_share_q16);
            put_i32(&mut h, differentiation.division_matter_child_share_q16);
            put_u64(&mut h, counters.epigenome_inheritance_events);
            put_u64(&mut h, counters.epigenome_inheritance_marks);
            put_i64(&mut h, counters.epigenome_inheritance_energy_spent_raw);
            put_u64(&mut h, counters.oriented_divisions);
        }

        // Additive VIT-87 phenotype/envelope extension: omitted when the
        // phenotype config is default, no wall state exists and all wall
        // counters are zero, so legacy/default hashes remain byte-identical.
        if self.phenotype_extension_active() {
            put_u8(&mut h, 0x50);
            put_bytes(&mut h, b"vitagene-phenotype-v1");
            let phenotype = &cfg.phenotype;
            put_u16(&mut h, phenotype.version);
            put_i64(&mut h, phenotype.envelope_full_mass_q_raw);
            put_i32(&mut h, phenotype.envelope_build_rate_q16);
            put_i64(&mut h, phenotype.envelope_build_energy_per_full_raw);
            put_i64(&mut h, phenotype.envelope_maint_linear_raw);
            put_i64(&mut h, phenotype.envelope_maint_quadratic_raw);
            put_i32(&mut h, phenotype.envelope_decay_rate_q16);
            put_i32(&mut h, phenotype.envelope_protect_k_q16);
            put_i32(&mut h, phenotype.envelope_diffusion_penalty_k_q16);
            put_i64(&mut h, counters.envelope_build_energy_spent_raw);
            put_i64(&mut h, counters.envelope_maint_paid_raw);
            put_u64(&mut h, counters.envelope_maint_unpaid_ticks);
            put_u64(&mut h, counters.envelope_thickness_degraded_q16);
            put_i64(&mut h, counters.envelope_repair_energy_spent_raw);
            put_u64(&mut h, self.cells.len() as u64);
            for cell in self.cells.iter() {
                put_u64(&mut h, cell.id.raw());
                put_i32(&mut h, cell.envelope_q16);
                put_i32(&mut h, cell.envelope_integrity_q16);
                put_bool(&mut h, cell.phenotype_maintained);
            }
            // Additive VIT-89 pigment/photodamage/combat phenotype extension:
            // only emitted when its config or counters are non-default, so
            // VIT-87 wall-only canonical hashes stay byte-identical.
            if self.phenotype_v2_extension_active() {
                put_u8(&mut h, 0x51);
                put_bytes(&mut h, b"vitagene-phenotype-v2");
                put_i64(&mut h, phenotype.pigment_warm_maint_raw);
                put_i64(&mut h, phenotype.pigment_cool_maint_raw);
                put_i64(&mut h, phenotype.pigment_dark_maint_raw);
                put_i32(&mut h, phenotype.pigment_warm_antenna_gain_q16);
                put_i32(&mut h, phenotype.pigment_dark_shade_q16);
                put_i32(&mut h, phenotype.pigment_dark_protect_k_q16);
                put_i32(&mut h, phenotype.pigment_cool_protect_k_q16);
                put_i32(&mut h, phenotype.photo_safe_threshold_q16);
                put_i64(&mut h, phenotype.photo_damage_per_excess_raw);
                put_i64(&mut h, counters.pigment_maint_paid_raw);
                put_u64(&mut h, counters.pigment_maint_unpaid_ticks);
                put_i64(&mut h, counters.photodamage_applied_raw);
                put_i64(&mut h, counters.toxin_damage_applied_raw);
                put_u64(&mut h, counters.puncture_attempts);
                put_i64(&mut h, counters.puncture_damage_applied_raw);
                put_i64(&mut h, counters.digest_damage_applied_raw);
            }
        }

        // Phase tag sanity: pending envelopes always use Phase::TICK; include
        // constant for domain separation of future phases.
        put_u8(&mut h, Phase::TICK.code());

        *h.finalize().as_bytes()
    }

    /// Lowercase hex encoding of [`Simulation::state_hash`] (64 chars).
    pub fn state_hash_hex(&self) -> String {
        use std::fmt::Write as _;
        let bytes = self.state_hash();
        let mut out = String::with_capacity(64);
        for byte in bytes {
            let _ = write!(out, "{byte:02x}");
        }
        out
    }
}
