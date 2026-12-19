//! Simulation <-> `WorldSnapshotV2` mapping for exact live checkpointing.
//!
//! Every authoritative field of [`Simulation`] is captured into the versioned
//! v2 snapshot DTO and restored without replay from genesis. The canonical
//! `Simulation::state_hash()` is stored in the snapshot as a restore integrity
//! check and recomputed after restore; a mismatch rejects the restored world.
//!
//! Explicit, documented derived/excluded fields (see
//! `docs/research/state-root-hash-v2.md` §2.4):
//! * `weighted_matter_sum` is a derived cache recomputed from cells/fields/
//!   organic grids on restore;
//! * `metrics` / `last_metrics` / `last_chemistry_report` are observational
//!   analytics/report snapshots and do not affect future ticks or
//!   `Simulation::state_hash`;
//! * `vm_slot`, `action_buf`, `capture_plan` and `tick_capture` are scratch or
//!   session-debugger buffers recreated empty on restore;
//! * `World` spatial index is derived and rebuilt from restored cell positions.

use std::array;

use vitagene_analytics::MetricsTimeSeries;
use vitagene_cell::{BOND_SLOTS, Cell, CellStore, CellStoreSnapshot, DeathCause, LifecycleState};
use vitagene_chemistry::{Chemistry, ChemistryConfig};
use vitagene_core::{
    BondId, CellId, Fx, GenomeId, OrganismId, Pcg32, STREAM_MUTATION, STREAM_SIMULATION, Tick, Vec2,
};
use vitagene_genevm::{ActionIntent, CellActions, CmpFlags, Epigenome, FaultKind, GeneVm, VmState};
use vitagene_genome::store::{GenomeStoreEntry, GenomeStoreSnapshot};
use vitagene_genome::{GenomeStore, ISA_VERSION};
use vitagene_lineage::{
    EdgeKind, LineageEdge, LineageEventId, LineageFate, LineageGraph, LineageId, MutationKind,
    MutationRecord,
};
use vitagene_metabolism::ReactionCatalog;
use vitagene_morphogenesis::{
    AttachRequest, ComponentTracker, ComponentTrackerSnapshot, OrganismComponent,
};
use vitagene_physics::{Bond, BondStore, PhysicsBody, PhysicsRemainders};
use vitagene_protocol::snapshot_v2::{
    ActionEnvelopeV2, ActionIntentV2, BondPageV2, BondStateV2, CadenceConfigV2, CellConfigV2,
    CellLifecycleV2, CellPageV2, CellStateV2, ChemistryConfigV2, CmpFlagsV2, FieldChannelBufferV2,
    FieldStateV2, GenomeEntryV2, GenomeStoreV2, HeadingV2, LightCycleV2, LightGradientV2,
    LineageEdgeV2, LineageRecordV2, LineageStateV2, MechanicsConfigV2, MetabolismConfigV2,
    MorphogenesisConfigV2, NutrientPatchPatternV2, OrganismComponentV2, OrganismEdgeV2,
    OrganismStateV2, PendingActionsV2, PendingAttachV2, PendingHgtV2, PhysicsBodyV2,
    PhysicsConfigV2, PhysicsRemaindersV2, PhysicsStateV2, ReplayInputRecordV2, ReplaySegmentV2,
    ReplayStateV2, RngStateV2, RngStreamStateV2, SchedulerStateV2, SignalChannelRateV2,
    SignalingConfigV2, SimCountersV2, V2_CELL_BOND_SLOTS, V2_FIELD_CHANNEL_COUNT,
    V2_MAX_ACTIONS_PER_CELL, V2_SIGNAL_ID_COUNT, V2_UNMAPPED_SIGNAL_ID, V2_VM_COST_COUNT,
    V2_VM_MEMORY_BYTES, V2_VM_REGISTER_COUNT, Vec2RawV2, VmConfigV2, VmPageV2, VmStateV2,
    WorldConfigV2, WorldGeometryV2, WorldSnapshotV2,
};
use vitagene_protocol::{Digest, WorldId};
use vitagene_replay::{
    ExternalInputKind, InputRecord, JournalSegment, Phase, ReplayLog, ReplayLogSnapshot,
    SegmentLimits,
};
use vitagene_signaling::{MAX_SIGNAL_CHANNELS, SignalChannelRate, SignalingConfig};
use vitagene_world::{Boundary, FieldChannel, World, WorldConfig};

use crate::capture::{TickCapture, TickCapturePlan};
use crate::config::{
    CadenceConfig, LightAxis, LightCycle, LightGradient, MechanicsConfig, NutrientPatchPattern,
    SimConfig,
};
use crate::error::SimError;
use crate::sim::{PendingHgt, Simulation};

fn snap_err(detail: impl Into<String>) -> SimError {
    SimError::Snapshot(detail.into())
}

fn usize_from_u64(value: u64, field: &'static str) -> Result<usize, SimError> {
    usize::try_from(value).map_err(|_| snap_err(format!("{field} overflows usize: {value}")))
}

fn u32_from_usize(value: usize, field: &'static str) -> Result<u32, SimError> {
    u32::try_from(value).map_err(|_| snap_err(format!("{field} overflows u32: {value}")))
}

fn u64_from_usize(value: usize) -> u64 {
    value as u64
}

fn digest_from_array(bytes: [u8; 32]) -> Digest {
    Digest::from_bytes(bytes)
}

fn signaling_to_v2(config: &SignalingConfig) -> Option<SignalingConfigV2> {
    if config.is_legacy() {
        return None;
    }
    let channel_rates = (0..config.channel_count())
        .map(|species| {
            config.rate_overrides()[species as usize].map(|rate| SignalChannelRateV2 {
                diffusion_rate_raw: rate.diffusion_rate.raw(),
                decay_rate_raw: rate.decay_rate.raw(),
            })
        })
        .collect();
    Some(SignalingConfigV2 {
        channel_count: config.channel_count(),
        channel_rates,
        emit_routes: config.emit_routes().to_vec(),
        receive_slots: config.receive_slots().to_vec(),
    })
}

fn signaling_from_v2(dto: Option<&SignalingConfigV2>) -> Result<SignalingConfig, SimError> {
    let Some(dto) = dto else {
        return Ok(SignalingConfig::default());
    };
    let mut rates = [None; MAX_SIGNAL_CHANNELS];
    if dto.channel_rates.len() > rates.len() {
        return Err(snap_err("snapshot signaling channel rate count overflow"));
    }
    for (index, rate) in dto.channel_rates.iter().enumerate() {
        rates[index] = rate.map(|rate| {
            SignalChannelRate::new(
                Fx::from_raw(rate.diffusion_rate_raw),
                Fx::from_raw(rate.decay_rate_raw),
            )
        });
    }
    let mut emit_routes = [V2_UNMAPPED_SIGNAL_ID; V2_SIGNAL_ID_COUNT];
    let mut receive_slots = [V2_UNMAPPED_SIGNAL_ID; V2_SIGNAL_ID_COUNT];
    if dto.emit_routes.len() != V2_SIGNAL_ID_COUNT || dto.receive_slots.len() != V2_SIGNAL_ID_COUNT
    {
        return Err(snap_err("snapshot signaling route table length mismatch"));
    }
    emit_routes.copy_from_slice(&dto.emit_routes);
    receive_slots.copy_from_slice(&dto.receive_slots);
    SignalingConfig::from_parts(dto.channel_count, &rates, &emit_routes, &receive_slots)
        .map_err(|error| snap_err(format!("invalid snapshot signaling config: {error}")))
}

// ---------------------------------------------------------------------------
// Config mapping
// ---------------------------------------------------------------------------

fn physics_config_to_v2(config: &vitagene_physics::PhysicsConfig) -> PhysicsConfigV2 {
    PhysicsConfigV2 {
        version: config.version,
        solver_version: config.solver_version,
        tick_hz: config.tick_hz,
        base_radius_raw: config.base_radius.raw(),
        base_structural_mass_raw: config.base_structural_mass.raw(),
        min_radius_raw: config.min_radius.raw(),
        max_radius_raw: config.max_radius.raw(),
        min_mass_raw: config.min_mass.raw(),
        structural_mass_divisor_raw: config.structural_mass_divisor.raw(),
        contact_stiffness_raw: config.contact_stiffness.raw(),
        contact_damping_raw: config.contact_damping.raw(),
        bond_stiffness_raw: config.bond_stiffness.raw(),
        bond_damping_raw: config.bond_damping.raw(),
        drag_raw: config.drag.raw(),
        max_speed_raw: config.max_speed.raw(),
        max_acceleration_raw: config.max_acceleration.raw(),
        max_bonds_per_cell: config.max_bonds_per_cell,
        neighbor_search_radius_raw: config.neighbor_search_radius.raw(),
        bond_overstrain_ratio_raw: config.bond_overstrain_ratio.raw(),
        bond_overstrain_ticks: config.bond_overstrain_ticks,
        bond_rupture_ratio_raw: config.bond_rupture_ratio.raw(),
    }
}

fn physics_config_from_v2(config: &PhysicsConfigV2) -> vitagene_physics::PhysicsConfig {
    vitagene_physics::PhysicsConfig {
        version: config.version,
        solver_version: config.solver_version,
        tick_hz: config.tick_hz,
        base_radius: Fx::from_raw(config.base_radius_raw),
        base_structural_mass: Fx::from_raw(config.base_structural_mass_raw),
        min_radius: Fx::from_raw(config.min_radius_raw),
        max_radius: Fx::from_raw(config.max_radius_raw),
        min_mass: Fx::from_raw(config.min_mass_raw),
        structural_mass_divisor: Fx::from_raw(config.structural_mass_divisor_raw),
        contact_stiffness: Fx::from_raw(config.contact_stiffness_raw),
        contact_damping: Fx::from_raw(config.contact_damping_raw),
        bond_stiffness: Fx::from_raw(config.bond_stiffness_raw),
        bond_damping: Fx::from_raw(config.bond_damping_raw),
        drag: Fx::from_raw(config.drag_raw),
        max_speed: Fx::from_raw(config.max_speed_raw),
        max_acceleration: Fx::from_raw(config.max_acceleration_raw),
        max_bonds_per_cell: config.max_bonds_per_cell,
        neighbor_search_radius: Fx::from_raw(config.neighbor_search_radius_raw),
        bond_overstrain_ratio: Fx::from_raw(config.bond_overstrain_ratio_raw),
        bond_overstrain_ticks: config.bond_overstrain_ticks,
        bond_rupture_ratio: Fx::from_raw(config.bond_rupture_ratio_raw),
    }
}

pub(crate) fn world_config_to_v2(
    config: &SimConfig,
    world_id: WorldId,
) -> Result<WorldConfigV2, SimError> {
    let world = &config.world;
    let geometry = WorldGeometryV2 {
        width_cells: world.width_cells,
        height_cells: world.height_cells,
        cell_size_raw: world.cell_size.raw(),
        chunk_size: world.chunk_size,
        boundary_toroidal: world.boundary.is_toroidal(),
        spatial_cell_size_raw: world.spatial_cell_size.raw(),
    };
    let cadence = &config.cadence;
    let cell = &config.cell;
    let metabolism = &config.metabolism;
    let vm = &config.vm;
    let morphogenesis = &config.morphogenesis;
    let mechanics = &config.mechanics;
    let offspring = &config.offspring;
    let mut dto = WorldConfigV2 {
        world_id,
        isa_version: u32::from(ISA_VERSION),
        ruleset_version: config.ruleset as u32,
        ruleset_hash: Digest::from_bytes([0; 32]),
        determinism_profile: "cpu-reference-q16.16".to_owned(),
        geometry,
        seed: config.seed,
        initial_cells: config.initial_cells,
        max_cells: config.max_cells,
        initial_spacing_raw: config.initial_spacing.raw(),
        light_uniform_raw: config.light_uniform_raw,
        light_gradient_raw_per_cell: config.light_gradient_raw_per_cell,
        light_gradient: config.light_gradient.map(|gradient| LightGradientV2 {
            min_raw: gradient.min_raw,
            max_raw: gradient.max_raw,
            axis: match gradient.axis {
                LightAxis::X => 0,
                LightAxis::Y => 1,
            },
        }),
        light_cycle: config.light_cycle.map(|cycle| LightCycleV2 {
            period_ticks: cycle.period_ticks,
            on_ticks: cycle.on_ticks,
            on_level_raw: cycle.on_level_raw,
            off_level_raw: cycle.off_level_raw,
        }),
        nutrients_uniform_raw: config.nutrients_uniform_raw,
        nutrient_patches: config
            .nutrient_patches
            .map(|patches| NutrientPatchPatternV2 {
                seed: patches.seed,
                count: patches.count,
                radius: patches.radius,
                inside_raw: patches.inside_raw,
                outside_raw: patches.outside_raw,
            }),
        toxins_uniform_raw: config.toxins_uniform_raw,
        temperature_uniform_raw: config.temperature_uniform_raw,
        initial_fuel_raw_per_cell: config.initial_fuel_raw_per_cell,
        initial_detritus_raw_per_cell: config.initial_detritus_raw_per_cell,
        chemistry: ChemistryConfigV2 {
            diffusion_rates_raw: config
                .chemistry
                .diffusion_rates
                .iter()
                .map(|rate| rate.raw())
                .collect(),
            decay_rates_raw: config
                .chemistry
                .decay_rates
                .iter()
                .map(|rate| rate.raw())
                .collect(),
            advection_strength_raw: config.chemistry.advection_strength.raw(),
        },
        cadence: CadenceConfigV2 {
            base_hz: cadence.base_hz,
            environment_hz: cadence.environment_hz,
            perception_hz: cadence.perception_hz,
            genevm_hz: cadence.genevm_hz,
            metabolism_hz: cadence.metabolism_hz,
            physics_hz: cadence.physics_hz,
            evolution_hz: cadence.evolution_hz,
            statistics_hz: cadence.statistics_hz,
        },
        cell: CellConfigV2 {
            initial_energy_raw: cell.initial_energy_raw,
            initial_biomass_raw: cell.initial_biomass_raw,
            initial_membrane_raw: cell.initial_membrane_raw,
            default_radius_raw: cell.default_radius_raw,
            maintenance_cost_raw: cell.maintenance_cost_raw,
            replication_copy_base_cost_raw: cell.replication_copy_base_cost_raw,
            replication_copy_cost_per_instruction_raw: cell
                .replication_copy_cost_per_instruction_raw,
            replication_min_energy_raw: cell.replication_min_energy_raw,
            replication_min_biomass_raw: cell.replication_min_biomass_raw,
            replication_min_membrane_raw: cell.replication_min_membrane_raw,
            replication_reserve_biomass_raw: cell.replication_reserve_biomass_raw,
            replication_reserve_membrane_raw: cell.replication_reserve_membrane_raw,
            replication_min_instructions: cell.replication_min_instructions,
            replication_max_instructions: cell.replication_max_instructions,
            replication_duration_instruction_divisor: cell.replication_duration_instruction_divisor,
            replication_duration_factor: cell.replication_duration_factor,
            replication_timeout_ticks: cell.replication_timeout_ticks,
            division_cost_raw: cell.division_cost_raw,
            min_daughter_energy_raw: cell.min_daughter_energy_raw,
            max_membrane_integrity_raw: cell.max_membrane_integrity_raw,
            max_damage_raw: cell.max_damage_raw,
            repair_cost_per_unit_raw: cell.repair_cost_per_unit_raw,
        },
        metabolism: MetabolismConfigV2 {
            max_energy_raw: metabolism.max_energy_raw,
            max_nutrients_raw: metabolism.max_nutrients_raw,
            max_fuel_raw: metabolism.max_fuel_raw,
            max_biomass_raw: metabolism.max_biomass_raw,
            max_membrane_raw: metabolism.max_membrane_raw,
            max_detritus_raw: metabolism.max_detritus_raw,
            max_toxin_raw: metabolism.max_toxin_raw,
            start_energy_raw: metabolism.start_energy_raw,
            start_nutrients_raw: metabolism.start_nutrients_raw,
            start_fuel_raw: metabolism.start_fuel_raw,
            start_biomass_raw: metabolism.start_biomass_raw,
            start_membrane_raw: metabolism.start_membrane_raw,
            start_detritus_raw: metabolism.start_detritus_raw,
            start_toxin_raw: metabolism.start_toxin_raw,
        },
        vm: VmConfigV2 {
            instructions_per_tick: vm.instructions_per_tick,
            max_actions_per_tick: u32_from_usize(
                vm.max_actions_per_tick,
                "vm.max_actions_per_tick",
            )?,
            gene_activation_base_cost: vm.gene_activation_base_cost,
            fault_cost: vm.fault_cost,
            costs: vm.costs.to_vec(),
            trace_capacity: u32_from_usize(vm.trace_capacity, "vm.trace_capacity")?,
        },
        physics: physics_config_to_v2(&config.physics),
        morphogenesis: MorphogenesisConfigV2 {
            version: morphogenesis.version,
            physics: physics_config_to_v2(&morphogenesis.physics),
            attach_max_distance_factor_raw: morphogenesis.attach_max_distance_factor.raw(),
            attach_intent_window_ticks: morphogenesis.attach_intent_window_ticks,
            bond_creation_energy_per_side_raw: morphogenesis.bond_creation_energy_per_side.raw(),
            bond_creation_matter_per_side_raw: morphogenesis.bond_creation_matter_per_side.raw(),
            bond_upkeep_energy_per_side_raw: morphogenesis.bond_upkeep_energy_per_side.raw(),
            bond_upkeep_interval_ticks: morphogenesis.bond_upkeep_interval_ticks,
            division_spawn_gap_raw: morphogenesis.division_spawn_gap.raw(),
        },
        mechanics: MechanicsConfigV2 {
            move_base_cost_raw: mechanics.move_base_cost_raw,
            move_per_unit_cost_raw: mechanics.move_per_unit_cost_raw,
            move_max_distance_raw: mechanics.move_max_distance.raw(),
            rotate_cost_raw: mechanics.rotate_cost_raw,
            thrust_base_cost_raw: mechanics.thrust_base_cost_raw,
            thrust_per_force_cost_raw: mechanics.thrust_per_force_cost_raw,
            thrust_max_force_raw: mechanics.thrust_max_force.raw(),
            emit_base_cost_raw: mechanics.emit_base_cost_raw,
            emit_per_strength_cost_raw: mechanics.emit_per_strength_cost_raw,
            emit_max_strength_raw: mechanics.emit_max_strength.raw(),
            transfer_cost_raw: mechanics.transfer_cost_raw,
            hgt_exchange_cost_raw: mechanics.hgt_exchange_cost_raw,
            hgt_integrate_cost_raw: mechanics.hgt_integrate_cost_raw,
            hgt_contact_factor_raw: mechanics.hgt_contact_factor.raw(),
            partner_search_radius_raw: mechanics.partner_search_radius.raw(),
        },
        offspring: vitagene_protocol::snapshot_v2::OffspringConfigV2 {
            mutation_enabled: offspring.mutation_enabled,
            mutation_rate_ppm: offspring.mutation_rate_ppm,
        },
        metrics_max_rows: config.metrics_max_rows.map(u64_from_usize),
        signaling: signaling_to_v2(&config.signaling),
    };
    // Derive the manifest ruleset hash deterministically from the canonical
    // config payload (placeholder zero digest first, then final digest).
    let placeholder = dto.encode_payload().map_err(SimError::from)?;
    let ruleset_digest = *blake3::hash(&placeholder).as_bytes();
    dto.ruleset_hash = Digest::from_bytes(ruleset_digest);
    Ok(dto)
}

fn sim_config_from_v2(dto: &WorldConfigV2) -> Result<SimConfig, SimError> {
    if dto.chemistry.diffusion_rates_raw.len() != V2_FIELD_CHANNEL_COUNT
        || dto.chemistry.decay_rates_raw.len() != V2_FIELD_CHANNEL_COUNT
    {
        return Err(snap_err("world config chemistry channel count mismatch"));
    }
    if dto.vm.costs.len() != V2_VM_COST_COUNT {
        return Err(snap_err("world config vm cost count mismatch"));
    }
    if let Some(gradient) = dto.light_gradient
        && gradient.axis > 1
    {
        return Err(snap_err("world config light gradient axis must be 0 or 1"));
    }
    let diffusion_rates =
        array::from_fn(|index| Fx::from_raw(dto.chemistry.diffusion_rates_raw[index]));
    let decay_rates = array::from_fn(|index| Fx::from_raw(dto.chemistry.decay_rates_raw[index]));
    let mut vm_costs = [0i32; V2_VM_COST_COUNT];
    vm_costs.copy_from_slice(&dto.vm.costs);
    let metrics_max_rows = dto
        .metrics_max_rows
        .map(|value| usize_from_u64(value, "metrics_max_rows"))
        .transpose()?;
    Ok(SimConfig {
        ruleset: match dto.ruleset_version {
            1 => crate::Ruleset::Legacy,
            2 => crate::Ruleset::Ecology,
            _ => return Err(snap_err("unsupported simulation ruleset")),
        },
        world: WorldConfig {
            width_cells: dto.geometry.width_cells,
            height_cells: dto.geometry.height_cells,
            cell_size: Fx::from_raw(dto.geometry.cell_size_raw),
            chunk_size: dto.geometry.chunk_size,
            boundary: if dto.geometry.boundary_toroidal {
                Boundary::Toroidal
            } else {
                Boundary::Walled
            },
            spatial_cell_size: Fx::from_raw(dto.geometry.spatial_cell_size_raw),
        },
        seed: dto.seed,
        initial_cells: dto.initial_cells,
        max_cells: dto.max_cells,
        initial_spacing: Fx::from_raw(dto.initial_spacing_raw),
        light_uniform_raw: dto.light_uniform_raw,
        light_gradient_raw_per_cell: dto.light_gradient_raw_per_cell,
        light_gradient: dto.light_gradient.map(|gradient| {
            let axis = match gradient.axis {
                0 => LightAxis::X,
                1 => LightAxis::Y,
                _ => LightAxis::X,
            };
            LightGradient {
                min_raw: gradient.min_raw,
                max_raw: gradient.max_raw,
                axis,
            }
        }),
        light_cycle: dto.light_cycle.map(|cycle| LightCycle {
            period_ticks: cycle.period_ticks,
            on_ticks: cycle.on_ticks,
            on_level_raw: cycle.on_level_raw,
            off_level_raw: cycle.off_level_raw,
        }),
        nutrients_uniform_raw: dto.nutrients_uniform_raw,
        nutrient_patches: dto.nutrient_patches.map(|patches| NutrientPatchPattern {
            seed: patches.seed,
            count: patches.count,
            radius: patches.radius,
            inside_raw: patches.inside_raw,
            outside_raw: patches.outside_raw,
        }),
        toxins_uniform_raw: dto.toxins_uniform_raw,
        temperature_uniform_raw: dto.temperature_uniform_raw,
        initial_fuel_raw_per_cell: dto.initial_fuel_raw_per_cell,
        initial_detritus_raw_per_cell: dto.initial_detritus_raw_per_cell,
        chemistry: ChemistryConfig {
            diffusion_rates,
            decay_rates,
            advection_strength: Fx::from_raw(dto.chemistry.advection_strength_raw),
        },
        signaling: signaling_from_v2(dto.signaling.as_ref())?,
        cadence: CadenceConfig {
            base_hz: dto.cadence.base_hz,
            environment_hz: dto.cadence.environment_hz,
            perception_hz: dto.cadence.perception_hz,
            genevm_hz: dto.cadence.genevm_hz,
            metabolism_hz: dto.cadence.metabolism_hz,
            physics_hz: dto.cadence.physics_hz,
            evolution_hz: dto.cadence.evolution_hz,
            statistics_hz: dto.cadence.statistics_hz,
        },
        cell: vitagene_cell::CellConfig {
            initial_energy_raw: dto.cell.initial_energy_raw,
            initial_biomass_raw: dto.cell.initial_biomass_raw,
            initial_membrane_raw: dto.cell.initial_membrane_raw,
            default_radius_raw: dto.cell.default_radius_raw,
            maintenance_cost_raw: dto.cell.maintenance_cost_raw,
            replication_copy_base_cost_raw: dto.cell.replication_copy_base_cost_raw,
            replication_copy_cost_per_instruction_raw: dto
                .cell
                .replication_copy_cost_per_instruction_raw,
            replication_min_energy_raw: dto.cell.replication_min_energy_raw,
            replication_min_biomass_raw: dto.cell.replication_min_biomass_raw,
            replication_min_membrane_raw: dto.cell.replication_min_membrane_raw,
            replication_reserve_biomass_raw: dto.cell.replication_reserve_biomass_raw,
            replication_reserve_membrane_raw: dto.cell.replication_reserve_membrane_raw,
            replication_min_instructions: dto.cell.replication_min_instructions,
            replication_max_instructions: dto.cell.replication_max_instructions,
            replication_duration_instruction_divisor: dto
                .cell
                .replication_duration_instruction_divisor,
            replication_duration_factor: dto.cell.replication_duration_factor,
            replication_timeout_ticks: dto.cell.replication_timeout_ticks,
            division_cost_raw: dto.cell.division_cost_raw,
            min_daughter_energy_raw: dto.cell.min_daughter_energy_raw,
            max_membrane_integrity_raw: dto.cell.max_membrane_integrity_raw,
            max_damage_raw: dto.cell.max_damage_raw,
            repair_cost_per_unit_raw: dto.cell.repair_cost_per_unit_raw,
        },
        metabolism: vitagene_metabolism::MetabolismConfig {
            max_energy_raw: dto.metabolism.max_energy_raw,
            max_nutrients_raw: dto.metabolism.max_nutrients_raw,
            max_fuel_raw: dto.metabolism.max_fuel_raw,
            max_biomass_raw: dto.metabolism.max_biomass_raw,
            max_membrane_raw: dto.metabolism.max_membrane_raw,
            max_detritus_raw: dto.metabolism.max_detritus_raw,
            max_toxin_raw: dto.metabolism.max_toxin_raw,
            start_energy_raw: dto.metabolism.start_energy_raw,
            start_nutrients_raw: dto.metabolism.start_nutrients_raw,
            start_fuel_raw: dto.metabolism.start_fuel_raw,
            start_biomass_raw: dto.metabolism.start_biomass_raw,
            start_membrane_raw: dto.metabolism.start_membrane_raw,
            start_detritus_raw: dto.metabolism.start_detritus_raw,
            start_toxin_raw: dto.metabolism.start_toxin_raw,
        },
        vm: vitagene_genevm::VmConfig {
            instructions_per_tick: dto.vm.instructions_per_tick,
            max_actions_per_tick: usize_from_u64(
                u64::from(dto.vm.max_actions_per_tick),
                "vm.max_actions_per_tick",
            )?,
            gene_activation_base_cost: dto.vm.gene_activation_base_cost,
            fault_cost: dto.vm.fault_cost,
            costs: vm_costs,
            trace_capacity: usize_from_u64(u64::from(dto.vm.trace_capacity), "vm.trace_capacity")?,
        },
        physics: physics_config_from_v2(&dto.physics),
        morphogenesis: vitagene_morphogenesis::MorphogenesisConfig {
            version: dto.morphogenesis.version,
            physics: physics_config_from_v2(&dto.morphogenesis.physics),
            attach_max_distance_factor: Fx::from_raw(
                dto.morphogenesis.attach_max_distance_factor_raw,
            ),
            attach_intent_window_ticks: dto.morphogenesis.attach_intent_window_ticks,
            bond_creation_energy_per_side: Fx::from_raw(
                dto.morphogenesis.bond_creation_energy_per_side_raw,
            ),
            bond_creation_matter_per_side: Fx::from_raw(
                dto.morphogenesis.bond_creation_matter_per_side_raw,
            ),
            bond_upkeep_energy_per_side: Fx::from_raw(
                dto.morphogenesis.bond_upkeep_energy_per_side_raw,
            ),
            bond_upkeep_interval_ticks: dto.morphogenesis.bond_upkeep_interval_ticks,
            division_spawn_gap: Fx::from_raw(dto.morphogenesis.division_spawn_gap_raw),
        },
        mechanics: MechanicsConfig {
            move_base_cost_raw: dto.mechanics.move_base_cost_raw,
            move_per_unit_cost_raw: dto.mechanics.move_per_unit_cost_raw,
            move_max_distance: Fx::from_raw(dto.mechanics.move_max_distance_raw),
            rotate_cost_raw: dto.mechanics.rotate_cost_raw,
            thrust_base_cost_raw: dto.mechanics.thrust_base_cost_raw,
            thrust_per_force_cost_raw: dto.mechanics.thrust_per_force_cost_raw,
            thrust_max_force: Fx::from_raw(dto.mechanics.thrust_max_force_raw),
            emit_base_cost_raw: dto.mechanics.emit_base_cost_raw,
            emit_per_strength_cost_raw: dto.mechanics.emit_per_strength_cost_raw,
            emit_max_strength: Fx::from_raw(dto.mechanics.emit_max_strength_raw),
            transfer_cost_raw: dto.mechanics.transfer_cost_raw,
            hgt_exchange_cost_raw: dto.mechanics.hgt_exchange_cost_raw,
            hgt_integrate_cost_raw: dto.mechanics.hgt_integrate_cost_raw,
            hgt_contact_factor: Fx::from_raw(dto.mechanics.hgt_contact_factor_raw),
            partner_search_radius: Fx::from_raw(dto.mechanics.partner_search_radius_raw),
        },
        offspring: vitagene_evolution::OffspringConfig {
            mutation_enabled: dto.offspring.mutation_enabled,
            mutation_rate_ppm: dto.offspring.mutation_rate_ppm,
        },
        metrics_max_rows,
    })
}

// ---------------------------------------------------------------------------
// State component mappings
// ---------------------------------------------------------------------------

fn counters_to_v2(counters: &crate::audit::SimCounters) -> SimCountersV2 {
    SimCountersV2 {
        ticks_stepped: counters.ticks_stepped,
        births: counters.births,
        deaths: counters.deaths,
        replication_starts: counters.replication_starts,
        replication_rejections: counters.replication_rejections,
        division_attempts: counters.division_attempts,
        division_rejections: counters.division_rejections,
        mutation_events: counters.mutation_events,
        last_birth_tick: counters.last_birth_tick.map(Tick::get),
        last_death_tick: counters.last_death_tick.map(Tick::get),
        vm_ticks: counters.vm_ticks,
        vm_instructions: counters.vm_instructions,
        vm_faults: counters.vm_faults,
        vm_energy_spent_raw: counters.vm_energy_spent_raw,
        action_envelopes: counters.action_envelopes,
        action_rejected: counters.action_rejected,
        replication_energy_spent_raw: counters.replication_energy_spent_raw,
        division_energy_spent_raw: counters.division_energy_spent_raw,
        maintenance_paid_raw: counters.maintenance_paid_raw,
        metabolic_applied: counters.metabolic_applied,
        metabolic_rejected: counters.metabolic_rejected,
        metabolic_deduplicated: counters.metabolic_deduplicated,
        unsupported_actions: counters.unsupported_actions,
        moves: counters.moves,
        rotates: counters.rotates,
        thrusts: counters.thrusts,
        attach_requests: counters.attach_requests,
        attaches: counters.attaches,
        attach_rejections: counters.attach_rejections,
        detaches: counters.detaches,
        transfers: counters.transfers,
        emits: counters.emits,
        receives: counters.receives,
        repairs: counters.repairs,
        hgt_exchanges: counters.hgt_exchanges,
        hgt_integrations: counters.hgt_integrations,
        hgt_rejections: counters.hgt_rejections,
        bond_upkeep_charged: counters.bond_upkeep_charged,
        bond_upkeep_ruptures: counters.bond_upkeep_ruptures,
        move_energy_spent_raw: counters.move_energy_spent_raw,
        rotate_energy_spent_raw: counters.rotate_energy_spent_raw,
        thrust_energy_spent_raw: counters.thrust_energy_spent_raw,
        attach_energy_spent_raw: counters.attach_energy_spent_raw,
        transfer_energy_spent_raw: counters.transfer_energy_spent_raw,
        emit_energy_spent_raw: counters.emit_energy_spent_raw,
        repair_energy_spent_raw: counters.repair_energy_spent_raw,
        hgt_energy_spent_raw: counters.hgt_energy_spent_raw,
        bond_upkeep_energy_spent_raw: counters.bond_upkeep_energy_spent_raw,
        chemistry_steps: counters.chemistry_steps,
        metabolism_steps: counters.metabolism_steps,
        evolution_steps: counters.evolution_steps,
        physics_steps: counters.physics_steps,
        stats_samples: counters.stats_samples,
        physics_heat_raw: counters.physics_heat_raw,
    }
}

fn counters_from_v2(dto: &SimCountersV2) -> crate::audit::SimCounters {
    crate::audit::SimCounters {
        ticks_stepped: dto.ticks_stepped,
        births: dto.births,
        deaths: dto.deaths,
        replication_starts: dto.replication_starts,
        replication_rejections: dto.replication_rejections,
        division_attempts: dto.division_attempts,
        division_rejections: dto.division_rejections,
        mutation_events: dto.mutation_events,
        last_birth_tick: dto.last_birth_tick.map(Tick),
        last_death_tick: dto.last_death_tick.map(Tick),
        vm_ticks: dto.vm_ticks,
        vm_instructions: dto.vm_instructions,
        vm_faults: dto.vm_faults,
        vm_energy_spent_raw: dto.vm_energy_spent_raw,
        action_envelopes: dto.action_envelopes,
        action_rejected: dto.action_rejected,
        replication_energy_spent_raw: dto.replication_energy_spent_raw,
        division_energy_spent_raw: dto.division_energy_spent_raw,
        maintenance_paid_raw: dto.maintenance_paid_raw,
        metabolic_applied: dto.metabolic_applied,
        metabolic_rejected: dto.metabolic_rejected,
        metabolic_deduplicated: dto.metabolic_deduplicated,
        unsupported_actions: dto.unsupported_actions,
        moves: dto.moves,
        rotates: dto.rotates,
        thrusts: dto.thrusts,
        attach_requests: dto.attach_requests,
        attaches: dto.attaches,
        attach_rejections: dto.attach_rejections,
        detaches: dto.detaches,
        transfers: dto.transfers,
        emits: dto.emits,
        receives: dto.receives,
        repairs: dto.repairs,
        hgt_exchanges: dto.hgt_exchanges,
        hgt_integrations: dto.hgt_integrations,
        hgt_rejections: dto.hgt_rejections,
        bond_upkeep_charged: dto.bond_upkeep_charged,
        bond_upkeep_ruptures: dto.bond_upkeep_ruptures,
        move_energy_spent_raw: dto.move_energy_spent_raw,
        rotate_energy_spent_raw: dto.rotate_energy_spent_raw,
        thrust_energy_spent_raw: dto.thrust_energy_spent_raw,
        attach_energy_spent_raw: dto.attach_energy_spent_raw,
        transfer_energy_spent_raw: dto.transfer_energy_spent_raw,
        emit_energy_spent_raw: dto.emit_energy_spent_raw,
        repair_energy_spent_raw: dto.repair_energy_spent_raw,
        hgt_energy_spent_raw: dto.hgt_energy_spent_raw,
        bond_upkeep_energy_spent_raw: dto.bond_upkeep_energy_spent_raw,
        chemistry_steps: dto.chemistry_steps,
        metabolism_steps: dto.metabolism_steps,
        evolution_steps: dto.evolution_steps,
        physics_steps: dto.physics_steps,
        stats_samples: dto.stats_samples,
        physics_heat_raw: dto.physics_heat_raw,
    }
}

fn action_intent_to_v2(intent: &ActionIntent) -> ActionIntentV2 {
    match *intent {
        ActionIntent::Move { heading, distance } => ActionIntentV2::Move { heading, distance },
        ActionIntent::Rotate { delta } => ActionIntentV2::Rotate { delta },
        ActionIntent::Thrust { force } => ActionIntentV2::Thrust { force },
        ActionIntent::Absorb { channel, amount } => ActionIntentV2::Absorb { channel, amount },
        ActionIntent::Synthesize { product, amount } => {
            ActionIntentV2::Synthesize { product, amount }
        }
        ActionIntent::Convert { from, to, amount } => ActionIntentV2::Convert { from, to, amount },
        ActionIntent::Emit { channel, strength } => ActionIntentV2::Emit { channel, strength },
        ActionIntent::Receive { slot } => ActionIntentV2::Receive { slot },
        ActionIntent::Attach { target } => ActionIntentV2::Attach { target },
        ActionIntent::Detach { target } => ActionIntentV2::Detach { target },
        ActionIntent::Transfer {
            substance,
            amount,
            target,
        } => ActionIntentV2::Transfer {
            substance,
            amount,
            target,
        },
        ActionIntent::Replicate => ActionIntentV2::Replicate,
        ActionIntent::Divide => ActionIntentV2::Divide,
        ActionIntent::Express { gene } => ActionIntentV2::Express { gene },
        ActionIntent::Silence { gene } => ActionIntentV2::Silence { gene },
        ActionIntent::Repair { amount } => ActionIntentV2::Repair { amount },
        ActionIntent::Reinforce { amount } => ActionIntentV2::Reinforce { amount },
        ActionIntent::Digest { target, amount } => ActionIntentV2::Digest { target, amount },
        ActionIntent::Puncture { target } => ActionIntentV2::Puncture { target },
        ActionIntent::Exchange { partner } => ActionIntentV2::Exchange { partner },
        ActionIntent::Integrate { locus } => ActionIntentV2::Integrate { locus },
    }
}

fn action_intent_from_v2(intent: &ActionIntentV2) -> ActionIntent {
    match *intent {
        ActionIntentV2::Move { heading, distance } => ActionIntent::Move { heading, distance },
        ActionIntentV2::Rotate { delta } => ActionIntent::Rotate { delta },
        ActionIntentV2::Thrust { force } => ActionIntent::Thrust { force },
        ActionIntentV2::Absorb { channel, amount } => ActionIntent::Absorb { channel, amount },
        ActionIntentV2::Synthesize { product, amount } => {
            ActionIntent::Synthesize { product, amount }
        }
        ActionIntentV2::Convert { from, to, amount } => ActionIntent::Convert { from, to, amount },
        ActionIntentV2::Emit { channel, strength } => ActionIntent::Emit { channel, strength },
        ActionIntentV2::Receive { slot } => ActionIntent::Receive { slot },
        ActionIntentV2::Attach { target } => ActionIntent::Attach { target },
        ActionIntentV2::Detach { target } => ActionIntent::Detach { target },
        ActionIntentV2::Transfer {
            substance,
            amount,
            target,
        } => ActionIntent::Transfer {
            substance,
            amount,
            target,
        },
        ActionIntentV2::Replicate => ActionIntent::Replicate,
        ActionIntentV2::Divide => ActionIntent::Divide,
        ActionIntentV2::Express { gene } => ActionIntent::Express { gene },
        ActionIntentV2::Silence { gene } => ActionIntent::Silence { gene },
        ActionIntentV2::Repair { amount } => ActionIntent::Repair { amount },
        ActionIntentV2::Reinforce { amount } => ActionIntent::Reinforce { amount },
        ActionIntentV2::Digest { target, amount } => ActionIntent::Digest { target, amount },
        ActionIntentV2::Puncture { target } => ActionIntent::Puncture { target },
        ActionIntentV2::Exchange { partner } => ActionIntent::Exchange { partner },
        ActionIntentV2::Integrate { locus } => ActionIntent::Integrate { locus },
    }
}

fn action_envelope_to_v2(envelope: &crate::actions::ActionEnvelope) -> ActionEnvelopeV2 {
    ActionEnvelopeV2 {
        tick: envelope.tick.get(),
        phase: envelope.phase.code(),
        source_cell: envelope.source_cell.raw(),
        source_gene_reference: envelope.source_gene_reference,
        source_instruction_address: envelope.source_instruction_address,
        action_ordinal: envelope.action_ordinal,
        intent: action_intent_to_v2(&envelope.intent),
        reservation_ref: envelope.reservation_ref,
    }
}

fn action_envelope_from_v2(
    envelope: &ActionEnvelopeV2,
) -> Result<crate::actions::ActionEnvelope, SimError> {
    if envelope.phase > 3 {
        return Err(snap_err(format!(
            "action envelope phase {} out of known range",
            envelope.phase
        )));
    }
    Ok(crate::actions::ActionEnvelope {
        tick: Tick(envelope.tick),
        phase: Phase::new(envelope.phase),
        source_cell: CellId(envelope.source_cell),
        source_gene_reference: envelope.source_gene_reference,
        source_instruction_address: envelope.source_instruction_address,
        action_ordinal: envelope.action_ordinal,
        intent: action_intent_from_v2(&envelope.intent),
        reservation_ref: envelope.reservation_ref,
    })
}

fn death_cause_code(cause: DeathCause) -> u8 {
    match cause {
        DeathCause::MaintenanceUnpaid => 0,
        DeathCause::MembraneRuptured => 1,
        DeathCause::DamageLimitExceeded => 2,
        DeathCause::BiomassCollapsed => 3,
        DeathCause::Environmental => 4,
        DeathCause::UserCommand => 5,
    }
}

fn death_cause_from_code(code: u8) -> Result<DeathCause, SimError> {
    Ok(match code {
        0 => DeathCause::MaintenanceUnpaid,
        1 => DeathCause::MembraneRuptured,
        2 => DeathCause::DamageLimitExceeded,
        3 => DeathCause::BiomassCollapsed,
        4 => DeathCause::Environmental,
        5 => DeathCause::UserCommand,
        other => return Err(snap_err(format!("unknown death cause code {other}"))),
    })
}

fn lifecycle_to_v2(lifecycle: &LifecycleState) -> CellLifecycleV2 {
    match lifecycle {
        LifecycleState::Active => CellLifecycleV2::Active,
        LifecycleState::Replicating {
            started_tick,
            genome_len_instructions,
            duration_ticks,
            elapsed_ticks,
            reserved_b_raw,
            reserved_m_raw,
        } => CellLifecycleV2::Replicating {
            started_tick: started_tick.get(),
            genome_len_instructions: *genome_len_instructions,
            duration_ticks: *duration_ticks,
            elapsed_ticks: *elapsed_ticks,
            reserved_b_raw: *reserved_b_raw,
            reserved_m_raw: *reserved_m_raw,
        },
        LifecycleState::ReadyToDivide {
            started_tick,
            ready_tick,
            expires_tick,
            genome_len_instructions,
            duration_ticks,
            reserved_b_raw,
            reserved_m_raw,
        } => CellLifecycleV2::ReadyToDivide {
            started_tick: started_tick.get(),
            ready_tick: ready_tick.get(),
            expires_tick: expires_tick.get(),
            genome_len_instructions: *genome_len_instructions,
            duration_ticks: *duration_ticks,
            reserved_b_raw: *reserved_b_raw,
            reserved_m_raw: *reserved_m_raw,
        },
        LifecycleState::Dead { cause } => CellLifecycleV2::Dead {
            cause: death_cause_code(*cause),
        },
    }
}

fn lifecycle_from_v2(lifecycle: CellLifecycleV2) -> Result<LifecycleState, SimError> {
    Ok(match lifecycle {
        CellLifecycleV2::Active => LifecycleState::Active,
        CellLifecycleV2::Replicating {
            started_tick,
            genome_len_instructions,
            duration_ticks,
            elapsed_ticks,
            reserved_b_raw,
            reserved_m_raw,
        } => LifecycleState::Replicating {
            started_tick: Tick(started_tick),
            genome_len_instructions,
            duration_ticks,
            elapsed_ticks,
            reserved_b_raw,
            reserved_m_raw,
        },
        CellLifecycleV2::ReadyToDivide {
            started_tick,
            ready_tick,
            expires_tick,
            genome_len_instructions,
            duration_ticks,
            reserved_b_raw,
            reserved_m_raw,
        } => LifecycleState::ReadyToDivide {
            started_tick: Tick(started_tick),
            ready_tick: Tick(ready_tick),
            expires_tick: Tick(expires_tick),
            genome_len_instructions,
            duration_ticks,
            reserved_b_raw,
            reserved_m_raw,
        },
        CellLifecycleV2::Dead { cause } => LifecycleState::Dead {
            cause: death_cause_from_code(cause)?,
        },
    })
}

fn cell_to_v2(cell: &Cell) -> CellStateV2 {
    CellStateV2 {
        id: cell.id.raw(),
        genome: cell.genome.raw(),
        position_x_raw: cell.position.x.raw(),
        position_y_raw: cell.position.y.raw(),
        velocity_x_raw: cell.velocity.x.raw(),
        velocity_y_raw: cell.velocity.y.raw(),
        radius_raw: cell.radius.raw(),
        energy_raw: cell.energy_raw,
        n_raw: cell.n_raw,
        f_raw: cell.f_raw,
        b_raw: cell.b_raw,
        m_raw: cell.m_raw,
        d_raw: cell.d_raw,
        x_raw: cell.x_raw,
        age_ticks: cell.age_ticks,
        birth_tick: cell.birth_tick.get(),
        birth_depth: cell.birth_depth,
        membrane_integrity_raw: cell.membrane_integrity_raw,
        damage_raw: cell.damage_raw,
        light_accumulator_raw: cell.light_accumulator_raw,
        alive: cell.alive,
        lifecycle: lifecycle_to_v2(&cell.lifecycle),
        bond_slots: cell
            .bond_slots
            .iter()
            .map(|slot| slot.map(BondId::raw))
            .collect(),
    }
}

fn cell_from_v2(dto: &CellStateV2) -> Result<Cell, SimError> {
    if dto.bond_slots.len() != BOND_SLOTS || dto.bond_slots.len() != V2_CELL_BOND_SLOTS {
        return Err(snap_err("cell bond_slots length mismatch"));
    }
    let mut bond_slots = [None; BOND_SLOTS];
    for (slot, value) in bond_slots.iter_mut().zip(&dto.bond_slots) {
        *slot = value.map(BondId);
    }
    Ok(Cell {
        id: CellId(dto.id),
        genome: GenomeId(dto.genome),
        position: Vec2::new(
            Fx::from_raw(dto.position_x_raw),
            Fx::from_raw(dto.position_y_raw),
        ),
        velocity: Vec2::new(
            Fx::from_raw(dto.velocity_x_raw),
            Fx::from_raw(dto.velocity_y_raw),
        ),
        radius: Fx::from_raw(dto.radius_raw),
        energy_raw: dto.energy_raw,
        n_raw: dto.n_raw,
        f_raw: dto.f_raw,
        b_raw: dto.b_raw,
        m_raw: dto.m_raw,
        d_raw: dto.d_raw,
        x_raw: dto.x_raw,
        age_ticks: dto.age_ticks,
        birth_tick: Tick(dto.birth_tick),
        birth_depth: dto.birth_depth,
        membrane_integrity_raw: dto.membrane_integrity_raw,
        damage_raw: dto.damage_raw,
        light_accumulator_raw: dto.light_accumulator_raw,
        alive: dto.alive,
        lifecycle: lifecycle_from_v2(dto.lifecycle)?,
        bond_slots,
    })
}

fn fault_code(fault: FaultKind) -> u8 {
    match fault {
        FaultKind::DivisionByZero => 0,
        FaultKind::UnknownOpcode => 1,
        FaultKind::InvalidAddress => 2,
        FaultKind::InvalidJump => 3,
        FaultKind::InvalidOperand => 4,
    }
}

fn fault_from_code(code: u8) -> Result<FaultKind, SimError> {
    Ok(match code {
        0 => FaultKind::DivisionByZero,
        1 => FaultKind::UnknownOpcode,
        2 => FaultKind::InvalidAddress,
        3 => FaultKind::InvalidJump,
        4 => FaultKind::InvalidOperand,
        other => return Err(snap_err(format!("unknown fault kind code {other}"))),
    })
}

fn vm_state_to_v2(cell_id: CellId, state: &VmState) -> VmStateV2 {
    VmStateV2 {
        cell_id: cell_id.raw(),
        registers: state.registers.to_vec(),
        memory: state.memory.to_vec(),
        ip: state.ip,
        active_gene: state.active_gene,
        fuel: state.fuel,
        flags: CmpFlagsV2 {
            eq: state.flags.eq,
            lt: state.flags.lt,
            gt: state.flags.gt,
        },
        faults: state.faults,
        last_fault: state.last_fault.map(fault_code),
        halted: state.halted,
        epigenome: state.epigenome.mask().to_vec(),
        tick: state.tick,
    }
}

fn vm_state_from_v2(dto: &VmStateV2) -> Result<(CellId, VmState), SimError> {
    if dto.registers.len() != V2_VM_REGISTER_COUNT {
        return Err(snap_err("vm register count mismatch"));
    }
    if dto.memory.len() != V2_VM_MEMORY_BYTES {
        return Err(snap_err("vm memory length mismatch"));
    }
    let mut registers = [0i32; V2_VM_REGISTER_COUNT];
    registers.copy_from_slice(&dto.registers);
    let mut memory = [0u8; V2_VM_MEMORY_BYTES];
    memory.copy_from_slice(&dto.memory);
    let last_fault = dto.last_fault.map(fault_from_code).transpose()?;
    Ok((
        CellId(dto.cell_id),
        VmState {
            registers,
            memory,
            ip: dto.ip,
            active_gene: dto.active_gene,
            fuel: dto.fuel,
            flags: CmpFlags {
                eq: dto.flags.eq,
                lt: dto.flags.lt,
                gt: dto.flags.gt,
            },
            faults: dto.faults,
            last_fault,
            halted: dto.halted,
            epigenome: Epigenome {
                active: dto.epigenome.clone(),
            },
            tick: dto.tick,
        },
    ))
}

fn edge_kind_code(kind: EdgeKind) -> u8 {
    match kind {
        EdgeKind::VerticalMutation => 0,
        EdgeKind::Replication => 1,
        EdgeKind::Crossover => 2,
        EdgeKind::HorizontalTransfer => 3,
        EdgeKind::UserInjection => 4,
    }
}

fn edge_kind_from_code(code: u8) -> Result<EdgeKind, SimError> {
    Ok(match code {
        0 => EdgeKind::VerticalMutation,
        1 => EdgeKind::Replication,
        2 => EdgeKind::Crossover,
        3 => EdgeKind::HorizontalTransfer,
        4 => EdgeKind::UserInjection,
        other => return Err(snap_err(format!("unknown lineage edge kind code {other}"))),
    })
}

fn lineage_fate_code(fate: LineageFate) -> u8 {
    match fate {
        LineageFate::Extant => 0,
        LineageFate::Extinct => 1,
        LineageFate::Fixed => 2,
    }
}

fn lineage_fate_from_code(code: u8) -> Result<LineageFate, SimError> {
    Ok(match code {
        0 => LineageFate::Extant,
        1 => LineageFate::Extinct,
        2 => LineageFate::Fixed,
        other => return Err(snap_err(format!("unknown lineage fate code {other}"))),
    })
}

fn lineage_record_to_v2(record: &MutationRecord) -> LineageRecordV2 {
    LineageRecordV2 {
        event_id: record.event_id.raw(),
        genome_id: record.genome_id.raw(),
        parent_genome_ids: record.parent_genome_ids.iter().map(|id| id.raw()).collect(),
        edges: record
            .edges
            .iter()
            .map(|edge| LineageEdgeV2 {
                parent_genome_id: edge.parent_genome_id.raw(),
                child_genome_id: edge.child_genome_id.raw(),
                edge_kind: edge_kind_code(edge.kind),
            })
            .collect(),
        mutation_kind: record.mutation_kind.as_str().to_owned(),
        tick: record.tick.get(),
        cell_id: record.cell_id.raw(),
        lineage_id: record.lineage_id.raw(),
        birth_depth: record.birth_depth,
        fate: lineage_fate_code(record.fate),
        genome_digest: record.genome_digest,
    }
}

fn lineage_record_from_v2(record: &LineageRecordV2) -> Result<MutationRecord, SimError> {
    let mutation_kind = MutationKind::from_name(&record.mutation_kind).ok_or_else(|| {
        snap_err(format!(
            "unknown lineage mutation kind {:?}",
            record.mutation_kind
        ))
    })?;
    let mut edges = Vec::with_capacity(record.edges.len());
    for edge in &record.edges {
        edges.push(LineageEdge::new(
            GenomeId(edge.parent_genome_id),
            GenomeId(edge.child_genome_id),
            edge_kind_from_code(edge.edge_kind)?,
        ));
    }
    Ok(MutationRecord {
        event_id: LineageEventId(record.event_id),
        genome_id: GenomeId(record.genome_id),
        parent_genome_ids: record
            .parent_genome_ids
            .iter()
            .copied()
            .map(GenomeId)
            .collect(),
        edges,
        mutation_kind,
        tick: Tick(record.tick),
        cell_id: CellId(record.cell_id),
        lineage_id: LineageId(record.lineage_id),
        birth_depth: record.birth_depth,
        fate: lineage_fate_from_code(record.fate)?,
        genome_digest: record.genome_digest,
    })
}

fn replay_record_to_v2(record: &InputRecord) -> ReplayInputRecordV2 {
    let (kind_code, kind_other_tag) = match record.kind {
        ExternalInputKind::Command => (0, None),
        ExternalInputKind::EnvironmentEdit => (1, None),
        ExternalInputKind::ScenarioChange => (2, None),
        ExternalInputKind::GenomeInject => (3, None),
        ExternalInputKind::Other(tag) => (4, Some(tag)),
    };
    ReplayInputRecordV2 {
        seq: record.seq,
        tick: record.tick.get(),
        phase: record.phase.code(),
        kind_code,
        kind_other_tag,
        payload: record.payload.clone(),
    }
}

fn replay_record_from_v2(record: &ReplayInputRecordV2) -> Result<InputRecord, SimError> {
    let kind = match record.kind_code {
        0 => ExternalInputKind::Command,
        1 => ExternalInputKind::EnvironmentEdit,
        2 => ExternalInputKind::ScenarioChange,
        3 => ExternalInputKind::GenomeInject,
        4 => ExternalInputKind::Other(
            record
                .kind_other_tag
                .ok_or_else(|| snap_err("replay Other input kind requires tag"))?,
        ),
        other => return Err(snap_err(format!("unknown replay input kind code {other}"))),
    };
    Ok(InputRecord::new(
        record.seq,
        Tick(record.tick),
        Phase::new(record.phase),
        kind,
        record.payload.clone(),
    ))
}

fn restore_chemistry(config: &ChemistryConfig, sinks: &[i64]) -> Result<Chemistry, SimError> {
    if sinks.len() < V2_FIELD_CHANNEL_COUNT {
        return Err(snap_err("chemistry sink count mismatch"));
    }
    if sinks.iter().any(|value| *value < 0) {
        return Err(snap_err("chemistry cumulative sinks must be non-negative"));
    }
    Chemistry::restore_sinks(
        *config,
        &sinks[..V2_FIELD_CHANNEL_COUNT],
        &sinks[V2_FIELD_CHANNEL_COUNT..],
    )
    .map_err(|error| snap_err(format!("invalid chemistry sink state: {error}")))
}

fn sim_time_q32_32(tick: u64, base_hz: u32) -> i64 {
    let hz = u128::from(base_hz.max(1));
    let value = (u128::from(tick) << 32) / hz;
    value.min(i64::MAX as u128) as i64
}

impl Simulation {
    /// Captures the full authoritative simulation state into a v2 snapshot.
    pub fn to_snapshot_v2(&self, world_id: WorldId) -> Result<WorldSnapshotV2, SimError> {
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
        let component_snapshot = self.components.snapshot();
        let organisms = OrganismStateV2 {
            next_organism_id: component_snapshot.next_organism_id,
            components: component_snapshot
                .components
                .iter()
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
            edges: component_snapshot
                .edges
                .iter()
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
            headings,
            pending_attach,
            pending_hgt,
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

    /// Reconstructs an isolated [`Simulation`] from a v2 snapshot.
    ///
    /// The function never mutates the caller's live world (the host only swaps
    /// it in after this returns `Ok`). It verifies that the recomputed
    /// authoritative `state_hash()` matches the hash recorded in the snapshot.
    pub fn from_snapshot_v2(snapshot: &WorldSnapshotV2) -> Result<Self, SimError> {
        let config = sim_config_from_v2(&snapshot.world_config)?;
        config.validate()?;
        let catalog = ReactionCatalog::default_v1();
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
        let cell_store = CellStore::restore(CellStoreSnapshot {
            next_cell_id: snapshot.cells.next_cell_id,
            cells,
        })?;
        for cell in cell_store.iter() {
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
        let external_matter_input_raw =
            crate::intervention::external_matter_input_from_replay(&replay)?;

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
            headings,
            pending_attach,
            pending_hgt,
            organic_fuel: snapshot.fields.organic_fuel.clone(),
            organic_detritus: snapshot.fields.organic_detritus.clone(),
            weighted_matter_sum: 0,
            stream_simulation,
            rng_mutation,
            replay,
            metrics,
            last_metrics: None,
            counters: counters_from_v2(&snapshot.scheduler.counters),
            initial_matter_raw: snapshot.scheduler.initial_matter_raw,
            initial_energy_pool_raw: snapshot.scheduler.initial_energy_pool_raw,
            heat_raw: snapshot.scheduler.heat_raw,
            external_energy_input_raw: snapshot.scheduler.external_energy_input_raw,
            external_matter_input_raw,
            matter_decay_sink_raw: snapshot.scheduler.matter_decay_sink_raw,
            last_chemistry_report: None,
            capture_plan: TickCapturePlan::default(),
            tick_capture: TickCapture::default(),
            activity: Default::default(),
            runtime: crate::runtime::ExecutionRuntime::default(),
        };
        sim.weighted_matter_sum = sim.recompute_weighted_matter_sum();
        let actual_hash = sim.state_hash();
        if digest_from_array(actual_hash) != snapshot.scheduler.sim_state_hash {
            return Err(snap_err(
                "restored simulation state_hash does not match snapshot recorded hash",
            ));
        }
        Ok(sim)
    }
}
