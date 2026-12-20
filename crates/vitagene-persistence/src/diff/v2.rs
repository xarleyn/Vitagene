use std::collections::BTreeMap;

use vitagene_protocol::snapshot_v2::{
    CellStateV2, FieldStateV2, GenomeStoreV2, LineageRecordV2, OrganismComponentV2, PhysicsBodyV2,
    ReplayInputRecordV2, ReplayStateV2, SchedulerStateV2, SignalingConfigV2, VmStateV2,
    WorldConfigV2, WorldSnapshotV2,
};

use super::common::{
    CollectionAccumulator, diff_keyed_maps, diff_scalar_fields, field_modified, push_bytes_field,
    push_generic_field, push_slice_field, summarize_value,
};
use super::{CollectionDiff, DiffKey, DiffOptions, FieldChange};

pub(crate) fn diff_v2(
    left: &WorldSnapshotV2,
    right: &WorldSnapshotV2,
    options: DiffOptions,
) -> Vec<CollectionDiff> {
    vec![
        diff_world_config(left, right, options),
        diff_scheduler(left, right, options),
        diff_cells(left, right, options),
        diff_vm(left, right, options),
        diff_bonds(left, right, options),
        diff_fields(left, right, options),
        diff_genomes(left, right, options),
        diff_rng(left, right, options),
        diff_lineage(left, right, options),
        diff_physics(left, right, options),
        diff_evolution(left, right, options),
        diff_replay(left, right, options),
        empty_collection(super::DiffCollection::Analytics, options),
    ]
}

fn empty_collection(collection: super::DiffCollection, options: DiffOptions) -> CollectionDiff {
    CollectionAccumulator::new(collection, options).finish()
}

fn singleton_result(
    collection: super::DiffCollection,
    options: DiffOptions,
    equal: bool,
    left_summary: impl FnOnce() -> String,
    right_summary: impl FnOnce() -> String,
    fields: Vec<FieldChange>,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(collection, options);
    if !fields.is_empty() {
        acc.push_modified(DiffKey::Section, fields);
    }
    acc.ensure_changed(equal, left_summary, right_summary);
    acc.finish()
}

fn diff_world_config(
    left: &WorldSnapshotV2,
    right: &WorldSnapshotV2,
    options: DiffOptions,
) -> CollectionDiff {
    let fields = world_config_fields(&left.world_config, &right.world_config);
    singleton_result(
        super::DiffCollection::WorldConfig,
        options,
        left.world_config == right.world_config,
        || summarize_value(&left.world_config),
        || summarize_value(&right.world_config),
        fields,
    )
}

fn world_config_fields(left: &WorldConfigV2, right: &WorldConfigV2) -> Vec<FieldChange> {
    let mut out = Vec::new();
    diff_scalar_fields!(
        left,
        right,
        "",
        &mut out,
        [
            world_id,
            isa_version,
            ruleset_version,
            ruleset_hash,
            determinism_profile,
            seed,
            initial_cells,
            max_cells,
            initial_spacing_raw,
            light_uniform_raw,
            light_gradient_raw_per_cell,
            nutrients_uniform_raw,
            toxins_uniform_raw,
            temperature_uniform_raw,
            initial_fuel_raw_per_cell,
            initial_detritus_raw_per_cell,
            metrics_max_rows,
        ]
    );

    diff_scalar_fields!(
        left.geometry,
        right.geometry,
        "geometry",
        &mut out,
        [
            width_cells,
            height_cells,
            cell_size_raw,
            chunk_size,
            boundary_toroidal,
            spatial_cell_size_raw,
        ]
    );

    diff_scalar_fields!(
        left.chemistry,
        right.chemistry,
        "chemistry",
        &mut out,
        [advection_strength_raw]
    );
    push_slice_field(
        &mut out,
        "chemistry.diffusion_rates_raw",
        &left.chemistry.diffusion_rates_raw,
        &right.chemistry.diffusion_rates_raw,
    );
    push_slice_field(
        &mut out,
        "chemistry.decay_rates_raw",
        &left.chemistry.decay_rates_raw,
        &right.chemistry.decay_rates_raw,
    );

    diff_scalar_fields!(
        left.cadence,
        right.cadence,
        "cadence",
        &mut out,
        [
            base_hz,
            environment_hz,
            perception_hz,
            genevm_hz,
            metabolism_hz,
            physics_hz,
            evolution_hz,
            statistics_hz,
        ]
    );

    diff_cell_config(&left.cell, &right.cell, &mut out);
    diff_metabolism_config(&left.metabolism, &right.metabolism, &mut out);
    diff_vm_config(&left.vm, &right.vm, &mut out);
    diff_physics_config("physics", &left.physics, &right.physics, &mut out);
    diff_morphogenesis_config(&left.morphogenesis, &right.morphogenesis, &mut out);
    diff_scalar_fields!(
        left.mechanics,
        right.mechanics,
        "mechanics",
        &mut out,
        [
            move_base_cost_raw,
            move_per_unit_cost_raw,
            move_max_distance_raw,
            rotate_cost_raw,
            thrust_base_cost_raw,
            thrust_per_force_cost_raw,
            thrust_max_force_raw,
            emit_base_cost_raw,
            emit_per_strength_cost_raw,
            emit_max_strength_raw,
            transfer_cost_raw,
            hgt_exchange_cost_raw,
            hgt_integrate_cost_raw,
            hgt_contact_factor_raw,
            partner_search_radius_raw,
        ]
    );
    diff_scalar_fields!(
        left.offspring,
        right.offspring,
        "offspring",
        &mut out,
        [mutation_enabled, mutation_rate_ppm]
    );

    match (&left.light_gradient, &right.light_gradient) {
        (Some(left_value), Some(right_value)) => {
            diff_scalar_fields!(
                left_value,
                right_value,
                "light_gradient",
                &mut out,
                [min_raw, max_raw, axis]
            );
        }
        (left_value, right_value) if left_value != right_value => {
            out.push(field_modified(
                "light_gradient",
                summarize_value(left_value),
                summarize_value(right_value),
            ));
        }
        _ => {}
    }
    match (&left.light_cycle, &right.light_cycle) {
        (Some(left_value), Some(right_value)) => {
            diff_scalar_fields!(
                left_value,
                right_value,
                "light_cycle",
                &mut out,
                [period_ticks, on_ticks, on_level_raw, off_level_raw]
            );
        }
        (left_value, right_value) if left_value != right_value => {
            out.push(field_modified(
                "light_cycle",
                summarize_value(left_value),
                summarize_value(right_value),
            ));
        }
        _ => {}
    }
    match (&left.nutrient_patches, &right.nutrient_patches) {
        (Some(left_value), Some(right_value)) => {
            diff_scalar_fields!(
                left_value,
                right_value,
                "nutrient_patches",
                &mut out,
                [seed, count, radius, inside_raw, outside_raw]
            );
        }
        (left_value, right_value) if left_value != right_value => {
            out.push(field_modified(
                "nutrient_patches",
                summarize_value(left_value),
                summarize_value(right_value),
            ));
        }
        _ => {}
    }
    match (&left.signaling, &right.signaling) {
        (Some(left_value), Some(right_value)) => {
            diff_signaling_config(left_value, right_value, &mut out);
        }
        (left_value, right_value) if left_value != right_value => {
            out.push(field_modified(
                "signaling",
                summarize_value(left_value),
                summarize_value(right_value),
            ));
        }
        _ => {}
    }
    match (&left.combat, &right.combat) {
        (Some(left_value), Some(right_value)) => {
            diff_scalar_fields!(
                left_value,
                right_value,
                "combat",
                &mut out,
                [
                    puncture_cost_raw,
                    puncture_damage_raw,
                    digest_cost_raw,
                    digest_max_dose_raw,
                    digest_damage_raw,
                    digest_energy_raw,
                    digest_heat_divisor,
                    digest_biomass_ratio,
                    reinforce_base_cost_raw,
                    reinforce_per_amount_cost_raw,
                    reinforce_max_amount_raw,
                    reinforce_duration_ticks,
                    toxin_excretion_base_cost_raw,
                    toxin_excretion_per_q_cost_raw,
                    toxin_excretion_max_raw,
                    toxin_damage_per_q_tick_raw,
                ]
            );
        }
        (left_value, right_value) if left_value != right_value => {
            out.push(field_modified(
                "combat",
                summarize_value(left_value),
                summarize_value(right_value),
            ));
        }
        _ => {}
    }
    out
}

fn diff_signaling_config(
    left: &SignalingConfigV2,
    right: &SignalingConfigV2,
    out: &mut Vec<FieldChange>,
) {
    diff_scalar_fields!(left, right, "signaling", out, [channel_count]);
    push_slice_field(
        out,
        "signaling.channel_rates",
        &left.channel_rates,
        &right.channel_rates,
    );
    push_slice_field(
        out,
        "signaling.emit_routes",
        &left.emit_routes,
        &right.emit_routes,
    );
    push_slice_field(
        out,
        "signaling.receive_slots",
        &left.receive_slots,
        &right.receive_slots,
    );
}

fn diff_cell_config(
    left: &vitagene_protocol::snapshot_v2::CellConfigV2,
    right: &vitagene_protocol::snapshot_v2::CellConfigV2,
    out: &mut Vec<FieldChange>,
) {
    diff_scalar_fields!(
        left,
        right,
        "cell",
        out,
        [
            initial_energy_raw,
            initial_biomass_raw,
            initial_membrane_raw,
            default_radius_raw,
            maintenance_cost_raw,
            replication_copy_base_cost_raw,
            replication_copy_cost_per_instruction_raw,
            replication_min_energy_raw,
            replication_min_biomass_raw,
            replication_min_membrane_raw,
            replication_reserve_biomass_raw,
            replication_reserve_membrane_raw,
            replication_min_instructions,
            replication_max_instructions,
            replication_duration_instruction_divisor,
            replication_duration_factor,
            replication_timeout_ticks,
            division_cost_raw,
            min_daughter_energy_raw,
            max_membrane_integrity_raw,
            max_damage_raw,
            repair_cost_per_unit_raw,
        ]
    );
}

fn diff_metabolism_config(
    left: &vitagene_protocol::snapshot_v2::MetabolismConfigV2,
    right: &vitagene_protocol::snapshot_v2::MetabolismConfigV2,
    out: &mut Vec<FieldChange>,
) {
    diff_scalar_fields!(
        left,
        right,
        "metabolism",
        out,
        [
            max_energy_raw,
            max_nutrients_raw,
            max_fuel_raw,
            max_biomass_raw,
            max_membrane_raw,
            max_detritus_raw,
            max_toxin_raw,
            start_energy_raw,
            start_nutrients_raw,
            start_fuel_raw,
            start_biomass_raw,
            start_membrane_raw,
            start_detritus_raw,
            start_toxin_raw,
        ]
    );
}

fn diff_vm_config(
    left: &vitagene_protocol::snapshot_v2::VmConfigV2,
    right: &vitagene_protocol::snapshot_v2::VmConfigV2,
    out: &mut Vec<FieldChange>,
) {
    diff_scalar_fields!(
        left,
        right,
        "vm",
        out,
        [
            instructions_per_tick,
            max_actions_per_tick,
            gene_activation_base_cost,
            fault_cost,
            trace_capacity,
        ]
    );
    push_slice_field(out, "vm.costs", &left.costs, &right.costs);
}

fn diff_physics_config(
    prefix: &str,
    left: &vitagene_protocol::snapshot_v2::PhysicsConfigV2,
    right: &vitagene_protocol::snapshot_v2::PhysicsConfigV2,
    out: &mut Vec<FieldChange>,
) {
    diff_scalar_fields!(
        left,
        right,
        prefix,
        out,
        [
            version,
            solver_version,
            tick_hz,
            base_radius_raw,
            base_structural_mass_raw,
            min_radius_raw,
            max_radius_raw,
            min_mass_raw,
            structural_mass_divisor_raw,
            contact_stiffness_raw,
            contact_damping_raw,
            bond_stiffness_raw,
            bond_damping_raw,
            drag_raw,
            max_speed_raw,
            max_acceleration_raw,
            max_bonds_per_cell,
            neighbor_search_radius_raw,
            bond_overstrain_ratio_raw,
            bond_overstrain_ticks,
            bond_rupture_ratio_raw,
        ]
    );
}

fn diff_morphogenesis_config(
    left: &vitagene_protocol::snapshot_v2::MorphogenesisConfigV2,
    right: &vitagene_protocol::snapshot_v2::MorphogenesisConfigV2,
    out: &mut Vec<FieldChange>,
) {
    diff_scalar_fields!(
        left,
        right,
        "morphogenesis",
        out,
        [
            version,
            attach_max_distance_factor_raw,
            attach_intent_window_ticks,
            bond_creation_energy_per_side_raw,
            bond_creation_matter_per_side_raw,
            bond_upkeep_energy_per_side_raw,
            bond_upkeep_interval_ticks,
            division_spawn_gap_raw,
        ]
    );
    diff_physics_config("morphogenesis.physics", &left.physics, &right.physics, out);
}

fn diff_scheduler(
    left: &WorldSnapshotV2,
    right: &WorldSnapshotV2,
    options: DiffOptions,
) -> CollectionDiff {
    let fields = scheduler_fields(&left.scheduler, &right.scheduler);
    singleton_result(
        super::DiffCollection::Scheduler,
        options,
        left.scheduler == right.scheduler,
        || summarize_value(&left.scheduler),
        || summarize_value(&right.scheduler),
        fields,
    )
}

fn scheduler_fields(left: &SchedulerStateV2, right: &SchedulerStateV2) -> Vec<FieldChange> {
    let mut out = Vec::new();
    diff_scalar_fields!(
        left,
        right,
        "",
        &mut out,
        [
            tick,
            sim_time_q32_32,
            sim_state_hash,
            initial_matter_raw,
            initial_energy_pool_raw,
            heat_raw,
            external_energy_input_raw,
            matter_decay_sink_raw,
        ]
    );
    diff_scalar_fields!(
        left.counters,
        right.counters,
        "counters",
        &mut out,
        [
            ticks_stepped,
            births,
            deaths,
            replication_starts,
            replication_rejections,
            division_attempts,
            division_rejections,
            mutation_events,
            last_birth_tick,
            last_death_tick,
            vm_ticks,
            vm_instructions,
            vm_faults,
            vm_energy_spent_raw,
            action_envelopes,
            action_rejected,
            replication_energy_spent_raw,
            division_energy_spent_raw,
            maintenance_paid_raw,
            metabolic_applied,
            metabolic_rejected,
            metabolic_deduplicated,
            unsupported_actions,
            moves,
            rotates,
            thrusts,
            attach_requests,
            attaches,
            attach_rejections,
            detaches,
            transfers,
            emits,
            receives,
            repairs,
            hgt_exchanges,
            hgt_integrations,
            hgt_rejections,
            bond_upkeep_charged,
            bond_upkeep_ruptures,
            move_energy_spent_raw,
            rotate_energy_spent_raw,
            thrust_energy_spent_raw,
            attach_energy_spent_raw,
            transfer_energy_spent_raw,
            emit_energy_spent_raw,
            repair_energy_spent_raw,
            hgt_energy_spent_raw,
            bond_upkeep_energy_spent_raw,
            chemistry_steps,
            metabolism_steps,
            evolution_steps,
            physics_steps,
            stats_samples,
            physics_heat_raw,
        ]
    );
    push_generic_field(
        &mut out,
        "pending_metabolic",
        &left.pending_metabolic,
        &right.pending_metabolic,
    );
    push_slice_field(
        &mut out,
        "divide_requests",
        &left.divide_requests,
        &right.divide_requests,
    );
    push_generic_field(&mut out, "headings", &left.headings, &right.headings);
    push_generic_field(
        &mut out,
        "pending_attach",
        &left.pending_attach,
        &right.pending_attach,
    );
    push_generic_field(
        &mut out,
        "pending_hgt",
        &left.pending_hgt,
        &right.pending_hgt,
    );
    match (&left.combat, &right.combat) {
        (Some(left_value), Some(right_value)) => {
            diff_scalar_fields!(
                left_value,
                right_value,
                "combat",
                &mut out,
                [
                    punctures,
                    digests,
                    reinforces,
                    toxin_excretions,
                    toxin_excreted_raw,
                    toxin_damage_raw,
                    damage_mitigated_raw,
                    puncture_energy_spent_raw,
                    digest_energy_spent_raw,
                    reinforce_energy_spent_raw,
                    toxin_excretion_energy_spent_raw,
                ]
            );
            push_slice_field(
                &mut out,
                "combat.reinforcements",
                &left_value.reinforcements,
                &right_value.reinforcements,
            );
        }
        (left_value, right_value) if left_value != right_value => {
            push_generic_field(&mut out, "combat", left_value, right_value);
        }
        _ => {}
    }
    match (&left.careers, &right.careers) {
        (Some(a), Some(b)) => {
            diff_scalar_fields!(a, b, "careers", &mut out, [capacity, evicted]);
            push_slice_field(&mut out, "careers.live", &a.live, &b.live);
            push_slice_field(&mut out, "careers.archived", &a.archived, &b.archived);
            // The v2 root keys records by cell ID. Retention evicts in
            // stored queue order, even for deaths within the same tick.
            // A counter difference can precede the first differing ID.
            if let Some((index, (before, after))) = a
                .archived
                .iter()
                .zip(&b.archived)
                .enumerate()
                .find(|(_, (x, y))| x.cell_id != y.cell_id)
            {
                out.push(field_modified(
                    format!("careers.archived[{index}].cell_id"),
                    before.cell_id.to_string(),
                    after.cell_id.to_string(),
                ));
            }
        }
        (a, b) => push_generic_field(&mut out, "careers.present", &a.is_some(), &b.is_some()),
    }
    if left.long_state != right.long_state {
        match (&left.long_state, &right.long_state) {
            (Some(left_value), Some(right_value)) => {
                diff_scalar_fields!(
                    left_value,
                    right_value,
                    "long_state",
                    &mut out,
                    [external_matter_input_raw, vm_instructions_u128]
                );
                push_slice_field(
                    &mut out,
                    "long_state.cell_instructions",
                    &left_value.cell_instructions,
                    &right_value.cell_instructions,
                );
            }
            (left_value, right_value) => {
                push_generic_field(&mut out, "long_state", left_value, right_value);
            }
        }
    }
    out
}

fn diff_cells(
    left: &WorldSnapshotV2,
    right: &WorldSnapshotV2,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(super::DiffCollection::Cells, options);
    if left.cells.next_cell_id != right.cells.next_cell_id {
        acc.metadata_field(
            "next_cell_id",
            left.cells.next_cell_id.to_string(),
            right.cells.next_cell_id.to_string(),
        );
    }
    let left_map: BTreeMap<DiffKey, &CellStateV2> = left
        .cells
        .cells
        .iter()
        .map(|cell| (DiffKey::Cell(cell.id), cell))
        .collect();
    let right_map: BTreeMap<DiffKey, &CellStateV2> = right
        .cells
        .cells
        .iter()
        .map(|cell| (DiffKey::Cell(cell.id), cell))
        .collect();
    diff_keyed_maps(&mut acc, &left_map, &right_map, cell_fields);
    acc.ensure_changed(
        left.cells == right.cells,
        || summarize_value(&left.cells),
        || summarize_value(&right.cells),
    );
    acc.finish()
}

fn cell_fields(left: &CellStateV2, right: &CellStateV2) -> Vec<FieldChange> {
    let mut out = Vec::new();
    diff_scalar_fields!(
        left,
        right,
        "",
        &mut out,
        [
            genome,
            position_x_raw,
            position_y_raw,
            velocity_x_raw,
            velocity_y_raw,
            radius_raw,
            energy_raw,
            n_raw,
            f_raw,
            b_raw,
            m_raw,
            d_raw,
            x_raw,
            age_ticks,
            birth_tick,
            birth_depth,
            membrane_integrity_raw,
            damage_raw,
            light_accumulator_raw,
            alive,
        ]
    );
    push_generic_field(&mut out, "lifecycle", &left.lifecycle, &right.lifecycle);
    push_slice_field(&mut out, "bond_slots", &left.bond_slots, &right.bond_slots);
    out
}

fn diff_vm(
    left: &WorldSnapshotV2,
    right: &WorldSnapshotV2,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(super::DiffCollection::Vm, options);
    let left_map: BTreeMap<DiffKey, &VmStateV2> = left
        .vm
        .states
        .iter()
        .map(|state| (DiffKey::VmState(state.cell_id), state))
        .collect();
    let right_map: BTreeMap<DiffKey, &VmStateV2> = right
        .vm
        .states
        .iter()
        .map(|state| (DiffKey::VmState(state.cell_id), state))
        .collect();
    diff_keyed_maps(&mut acc, &left_map, &right_map, vm_state_fields);
    acc.ensure_changed(
        left.vm == right.vm,
        || summarize_value(&left.vm),
        || summarize_value(&right.vm),
    );
    acc.finish()
}

fn vm_state_fields(left: &VmStateV2, right: &VmStateV2) -> Vec<FieldChange> {
    let mut out = Vec::new();
    push_slice_field(&mut out, "registers", &left.registers, &right.registers);
    push_bytes_field(&mut out, "memory", &left.memory, &right.memory);
    diff_scalar_fields!(
        left,
        right,
        "",
        &mut out,
        [ip, active_gene, fuel, faults, last_fault, halted, tick,]
    );
    diff_scalar_fields!(left.flags, right.flags, "flags", &mut out, [eq, lt, gt]);
    push_slice_field(&mut out, "epigenome", &left.epigenome, &right.epigenome);
    out
}

fn diff_bonds(
    left: &WorldSnapshotV2,
    right: &WorldSnapshotV2,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(super::DiffCollection::Bonds, options);
    if left.bonds.next_bond_id != right.bonds.next_bond_id {
        acc.metadata_field(
            "next_bond_id",
            left.bonds.next_bond_id.to_string(),
            right.bonds.next_bond_id.to_string(),
        );
    }
    let left_map: BTreeMap<DiffKey, &vitagene_protocol::snapshot_v2::BondStateV2> = left
        .bonds
        .bonds
        .iter()
        .map(|bond| (DiffKey::Bond(bond.bond_id), bond))
        .collect();
    let right_map: BTreeMap<DiffKey, &vitagene_protocol::snapshot_v2::BondStateV2> = right
        .bonds
        .bonds
        .iter()
        .map(|bond| (DiffKey::Bond(bond.bond_id), bond))
        .collect();
    diff_keyed_maps(&mut acc, &left_map, &right_map, |left, right| {
        let mut out = Vec::new();
        diff_scalar_fields!(
            left,
            right,
            "",
            &mut out,
            [
                cell_a,
                cell_b,
                slot_a,
                slot_b,
                rest_length_raw,
                stiffness_raw,
                damping_raw,
                strain_ticks,
            ]
        );
        out
    });
    acc.ensure_changed(
        left.bonds == right.bonds,
        || summarize_value(&left.bonds),
        || summarize_value(&right.bonds),
    );
    acc.finish()
}

fn diff_fields(
    left: &WorldSnapshotV2,
    right: &WorldSnapshotV2,
    options: DiffOptions,
) -> CollectionDiff {
    let fields = field_state_fields(&left.fields, &right.fields);
    singleton_result(
        super::DiffCollection::Fields,
        options,
        left.fields == right.fields,
        || summarize_value(&left.fields),
        || summarize_value(&right.fields),
        fields,
    )
}

fn field_state_fields(left: &FieldStateV2, right: &FieldStateV2) -> Vec<FieldChange> {
    let mut out = Vec::new();
    diff_scalar_fields!(left, right, "", &mut out, [width, height]);
    let max_channels = left.channels.len().max(right.channels.len());
    for index in 0..max_channels {
        match (left.channels.get(index), right.channels.get(index)) {
            (Some(left_channel), Some(right_channel)) => {
                if left_channel != right_channel {
                    if left_channel.channel_index != right_channel.channel_index {
                        out.push(field_modified(
                            format!("channels[{index}].channel_index"),
                            left_channel.channel_index.to_string(),
                            right_channel.channel_index.to_string(),
                        ));
                    }
                    push_slice_field(
                        &mut out,
                        format!("channels[{index}].current_raw"),
                        &left_channel.current_raw,
                        &right_channel.current_raw,
                    );
                    push_slice_field(
                        &mut out,
                        format!("channels[{index}].next_raw"),
                        &left_channel.next_raw,
                        &right_channel.next_raw,
                    );
                    if left_channel.current_raw == right_channel.current_raw
                        && left_channel.next_raw == right_channel.next_raw
                        && left_channel.channel_index == right_channel.channel_index
                    {
                        out.push(field_modified(
                            format!("channels[{index}]"),
                            summarize_value(left_channel),
                            summarize_value(right_channel),
                        ));
                    }
                }
            }
            (Some(left_channel), None) => {
                out.push(FieldChange::removed(
                    format!("channels[{index}]"),
                    summarize_value(left_channel),
                ));
            }
            (None, Some(right_channel)) => {
                out.push(FieldChange::added(
                    format!("channels[{index}]"),
                    summarize_value(right_channel),
                ));
            }
            (None, None) => {}
        }
    }
    push_slice_field(&mut out, "flow", &left.flow, &right.flow);
    push_slice_field(
        &mut out,
        "organic_fuel",
        &left.organic_fuel,
        &right.organic_fuel,
    );
    push_slice_field(
        &mut out,
        "organic_detritus",
        &left.organic_detritus,
        &right.organic_detritus,
    );
    push_slice_field(
        &mut out,
        "chemistry_cumulative_sinks_raw",
        &left.chemistry_cumulative_sinks_raw,
        &right.chemistry_cumulative_sinks_raw,
    );
    out
}

fn diff_genomes(
    left: &WorldSnapshotV2,
    right: &WorldSnapshotV2,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(super::DiffCollection::Genomes, options);
    genome_metadata(&mut acc, &left.genomes, &right.genomes);
    let left_map: BTreeMap<DiffKey, &vitagene_protocol::snapshot_v2::GenomeEntryV2> = left
        .genomes
        .entries
        .iter()
        .map(|entry| (DiffKey::Genome(entry.id), entry))
        .collect();
    let right_map: BTreeMap<DiffKey, &vitagene_protocol::snapshot_v2::GenomeEntryV2> = right
        .genomes
        .entries
        .iter()
        .map(|entry| (DiffKey::Genome(entry.id), entry))
        .collect();
    diff_keyed_maps(&mut acc, &left_map, &right_map, |left, right| {
        let mut out = Vec::new();
        push_generic_field(&mut out, "digest", &left.digest, &right.digest);
        push_bytes_field(&mut out, "bytes", &left.bytes, &right.bytes);
        out
    });
    acc.ensure_changed(
        left.genomes == right.genomes,
        || summarize_value(&left.genomes),
        || summarize_value(&right.genomes),
    );
    acc.finish()
}

fn genome_metadata(acc: &mut CollectionAccumulator, left: &GenomeStoreV2, right: &GenomeStoreV2) {
    if left.next_id != right.next_id {
        acc.metadata_field(
            "next_id",
            left.next_id.to_string(),
            right.next_id.to_string(),
        );
    }
}

fn diff_rng(
    left: &WorldSnapshotV2,
    right: &WorldSnapshotV2,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(super::DiffCollection::Rng, options);
    let left_map: BTreeMap<DiffKey, &vitagene_protocol::snapshot_v2::RngStreamStateV2> = left
        .rng
        .streams
        .iter()
        .map(|stream| (DiffKey::RngStream(stream.stream_id), stream))
        .collect();
    let right_map: BTreeMap<DiffKey, &vitagene_protocol::snapshot_v2::RngStreamStateV2> = right
        .rng
        .streams
        .iter()
        .map(|stream| (DiffKey::RngStream(stream.stream_id), stream))
        .collect();
    diff_keyed_maps(&mut acc, &left_map, &right_map, |left, right| {
        let mut out = Vec::new();
        diff_scalar_fields!(left, right, "", &mut out, [state, increment]);
        out
    });
    acc.ensure_changed(
        left.rng == right.rng,
        || summarize_value(&left.rng),
        || summarize_value(&right.rng),
    );
    acc.finish()
}

fn diff_lineage(
    left: &WorldSnapshotV2,
    right: &WorldSnapshotV2,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(super::DiffCollection::Lineage, options);
    if left.lineage.next_event_id != right.lineage.next_event_id {
        acc.metadata_field(
            "next_event_id",
            left.lineage.next_event_id.to_string(),
            right.lineage.next_event_id.to_string(),
        );
    }
    let left_map: BTreeMap<DiffKey, &LineageRecordV2> = left
        .lineage
        .records
        .iter()
        .map(|record| (DiffKey::LineageEvent(record.event_id), record))
        .collect();
    let right_map: BTreeMap<DiffKey, &LineageRecordV2> = right
        .lineage
        .records
        .iter()
        .map(|record| (DiffKey::LineageEvent(record.event_id), record))
        .collect();
    diff_keyed_maps(&mut acc, &left_map, &right_map, lineage_record_fields);
    acc.ensure_changed(
        left.lineage == right.lineage,
        || summarize_value(&left.lineage),
        || summarize_value(&right.lineage),
    );
    acc.finish()
}

fn lineage_record_fields(left: &LineageRecordV2, right: &LineageRecordV2) -> Vec<FieldChange> {
    let mut out = Vec::new();
    diff_scalar_fields!(
        left,
        right,
        "",
        &mut out,
        [
            genome_id,
            mutation_kind,
            tick,
            cell_id,
            lineage_id,
            birth_depth,
            fate,
            genome_digest,
        ]
    );
    push_slice_field(
        &mut out,
        "parent_genome_ids",
        &left.parent_genome_ids,
        &right.parent_genome_ids,
    );
    push_slice_field(&mut out, "edges", &left.edges, &right.edges);
    out
}

fn diff_physics(
    left: &WorldSnapshotV2,
    right: &WorldSnapshotV2,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(super::DiffCollection::Physics, options);
    if left.physics.solver_version != right.physics.solver_version {
        acc.metadata_field(
            "solver_version",
            left.physics.solver_version.to_string(),
            right.physics.solver_version.to_string(),
        );
    }
    let left_map: BTreeMap<DiffKey, &PhysicsBodyV2> = left
        .physics
        .bodies
        .iter()
        .map(|body| (DiffKey::PhysicsBody(body.id), body))
        .collect();
    let right_map: BTreeMap<DiffKey, &PhysicsBodyV2> = right
        .physics
        .bodies
        .iter()
        .map(|body| (DiffKey::PhysicsBody(body.id), body))
        .collect();
    diff_keyed_maps(&mut acc, &left_map, &right_map, physics_body_fields);
    acc.ensure_changed(
        left.physics == right.physics,
        || summarize_value(&left.physics),
        || summarize_value(&right.physics),
    );
    acc.finish()
}

fn physics_body_fields(left: &PhysicsBodyV2, right: &PhysicsBodyV2) -> Vec<FieldChange> {
    let mut out = Vec::new();
    diff_scalar_fields!(
        left,
        right,
        "",
        &mut out,
        [
            pos_x_raw, pos_y_raw, vel_x_raw, vel_y_raw, radius_raw, mass_raw, alive,
        ]
    );
    diff_scalar_fields!(
        left.remainders,
        right.remainders,
        "remainders",
        &mut out,
        [pos_x, pos_y, vel_x, vel_y]
    );
    out
}

fn diff_evolution(
    left: &WorldSnapshotV2,
    right: &WorldSnapshotV2,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(super::DiffCollection::Evolution, options);
    if left.organisms.next_organism_id != right.organisms.next_organism_id {
        acc.metadata_field(
            "next_organism_id",
            left.organisms.next_organism_id.to_string(),
            right.organisms.next_organism_id.to_string(),
        );
    }
    if left.organisms.edges != right.organisms.edges {
        let (before, after) =
            super::common::slice_pair(&left.organisms.edges, &right.organisms.edges);
        acc.metadata_field("edges", before, after);
    }
    let left_map: BTreeMap<DiffKey, &OrganismComponentV2> = left
        .organisms
        .components
        .iter()
        .map(|component| (DiffKey::Organism(component.id), component))
        .collect();
    let right_map: BTreeMap<DiffKey, &OrganismComponentV2> = right
        .organisms
        .components
        .iter()
        .map(|component| (DiffKey::Organism(component.id), component))
        .collect();
    diff_keyed_maps(&mut acc, &left_map, &right_map, |left, right| {
        let mut out = Vec::new();
        push_slice_field(&mut out, "cells", &left.cells, &right.cells);
        push_slice_field(
            &mut out,
            "predecessors",
            &left.predecessors,
            &right.predecessors,
        );
        diff_scalar_fields!(left, right, "", &mut out, [creation_tick]);
        out
    });
    acc.ensure_changed(
        left.organisms == right.organisms,
        || summarize_value(&left.organisms),
        || summarize_value(&right.organisms),
    );
    acc.finish()
}

fn diff_replay(
    left: &WorldSnapshotV2,
    right: &WorldSnapshotV2,
    options: DiffOptions,
) -> CollectionDiff {
    let mut acc = CollectionAccumulator::new(super::DiffCollection::Replay, options);
    replay_metadata(&mut acc, &left.replay, &right.replay);
    let left_records = replay_records(&left.replay);
    let right_records = replay_records(&right.replay);
    diff_keyed_maps(&mut acc, &left_records, &right_records, |left, right| {
        let mut out = Vec::new();
        diff_scalar_fields!(
            left,
            right,
            "",
            &mut out,
            [tick, phase, kind_code, kind_other_tag]
        );
        push_bytes_field(&mut out, "payload", &left.payload, &right.payload);
        out
    });
    acc.ensure_changed(
        left.replay == right.replay,
        || summarize_value(&left.replay),
        || summarize_value(&right.replay),
    );
    acc.finish()
}

fn replay_records(state: &ReplayStateV2) -> BTreeMap<DiffKey, &ReplayInputRecordV2> {
    let mut out = BTreeMap::new();
    for segment in &state.sealed_segments {
        for record in &segment.records {
            out.insert(DiffKey::ReplayRecord(record.seq), record);
        }
    }
    for record in &state.active_records {
        out.insert(DiffKey::ReplayRecord(record.seq), record);
    }
    out
}

fn replay_layout(state: &ReplayStateV2) -> String {
    let sealed: Vec<String> = state
        .sealed_segments
        .iter()
        .map(|segment| {
            let seqs: Vec<String> = segment
                .records
                .iter()
                .map(|record| record.seq.to_string())
                .collect();
            format!("{}:[{}]", segment.index, seqs.join(","))
        })
        .collect();
    let active: Vec<String> = state
        .active_records
        .iter()
        .map(|record| record.seq.to_string())
        .collect();
    format!(
        "sealed=[{}];active=[{}]",
        sealed.join(";"),
        active.join(",")
    )
}

fn replay_metadata(acc: &mut CollectionAccumulator, left: &ReplayStateV2, right: &ReplayStateV2) {
    if left.segment_target_bytes != right.segment_target_bytes {
        acc.metadata_field(
            "segment_target_bytes",
            left.segment_target_bytes.to_string(),
            right.segment_target_bytes.to_string(),
        );
    }
    if left.segment_max_bytes != right.segment_max_bytes {
        acc.metadata_field(
            "segment_max_bytes",
            left.segment_max_bytes.to_string(),
            right.segment_max_bytes.to_string(),
        );
    }
    if left.cursor != right.cursor {
        acc.metadata_field("cursor", left.cursor.to_string(), right.cursor.to_string());
    }
    let left_layout = replay_layout(left);
    let right_layout = replay_layout(right);
    if left_layout != right_layout {
        acc.metadata_field("layout", left_layout, right_layout);
    }
}

#[cfg(test)]
#[path = "../../tests/unit/diff_v2.rs"]
mod tests;
