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
use vitagene_cell::{
    BOND_SLOTS, Cell, CellStore, CellStoreSnapshot, DeathCause, LifecycleState,
    PhenotypeMechanicsConfig, Q16_ONE_RAW,
};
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
    AbioticConfigV2, ActionEnvelopeV2, ActionIntentV2, BondPageV2, BondStateV2, CadenceConfigV2,
    CellConfigV2, CellEnvelopeStateV2, CellInstructionCounterV2, CellLifecycleV2, CellPageV2,
    CellStateV2, ChemistryConfigV2, CmpFlagsV2, CombatConfigV2, DifferentiationConfigV2,
    FieldChannelBufferV2, FieldPatchPatternV2, FieldStateV2, GenomeEntryV2, GenomeStoreV2,
    HeadingV2, JunctionStateV2, KinRecognitionConfigV2, LightCycleV2, LightGradientV2,
    LineageEdgeV2, LineageRecordV2, LineageStateV2, MechanicsConfigV2, MetabolismConfigV2,
    MorphogenesisConfigV2, NutrientPatchPatternV2, OrganismComponentV2, OrganismEdgeV2,
    OrganismStateV2, PendingActionsV2, PendingAttachV2, PendingHgtV2, PhenotypeMechanicsConfigV2,
    PhysicsBodyV2, PhysicsConfigV2, PhysicsRemaindersV2, PhysicsStateV2, ReinforcementV2,
    ReplayInputRecordV2, ReplaySegmentV2, ReplayStateV2, ReservationV2, RngStateV2,
    RngStreamStateV2, SchedulerAbioticV2, SchedulerActionStateV2, SchedulerCombatV2,
    SchedulerConjugationV2, SchedulerDifferentiationV2, SchedulerLongStateV2, SchedulerMutationV2,
    SchedulerPhenotypeV2, SchedulerStateV2, SchedulerSurfaceV2, SchedulerTransmissionV2,
    SignalChannelRateV2, SignalingConfigV2, SimCountersV2, SurfaceConfigV2, SurfaceMarkerV2,
    TemperatureCycleV2, TransmissionConfigV2, TransmissionDirectionV2, TransmissionImpulseV2,
    V2_CELL_BOND_SLOTS, V2_FIELD_CHANNEL_COUNT, V2_MAX_ACTIONS_PER_CELL, V2_SIGNAL_ID_COUNT,
    V2_UNMAPPED_SIGNAL_ID, V2_VM_COST_COUNT, V2_VM_MEMORY_BYTES, V2_VM_REGISTER_COUNT, Vec2RawV2,
    VmConfigV2, VmPageV2, VmStateV2, WorldConfigV2, WorldGeometryV2, WorldSnapshotV2,
};
use vitagene_protocol::{Digest, WorldId};
use vitagene_replay::{
    ExternalInputKind, InputRecord, JournalSegment, Phase, ReplayLog, ReplayLogSnapshot,
    SegmentLimits,
};
use vitagene_signaling::{
    DirectionState, Impulse, ImpulseQueue, JunctionState, MAX_SIGNAL_CHANNELS, SignalChannelRate,
    SignalingConfig, TransmissionConfig,
};
use vitagene_world::{Boundary, FieldChannel, World, WorldConfig};

use crate::actions::{Reservation, ReservationKey, ReservationKind, ReservationLedger};
use crate::capture::{TickCapture, TickCapturePlan};
use crate::config::{
    AbioticConfig, CadenceConfig, CombatConfig, LightAxis, LightCycle, LightGradient,
    MechanicsConfig, NutrientPatchPattern, SimConfig, TemperatureConfig, TemperatureCycle,
    TemperaturePatchPattern, ToxinPatchPattern,
};
use crate::error::SimError;
use crate::sim::{PendingHgt, Reinforcement, Simulation};

mod config;
pub(crate) use config::world_config_to_v2;
use config::*;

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
        punctures: 0,
        digests: 0,
        reinforces: 0,
        toxin_excretions: 0,
        toxin_excreted_raw: 0,
        toxin_damage_raw: 0,
        damage_mitigated_raw: 0,
        puncture_energy_spent_raw: 0,
        digest_energy_spent_raw: 0,
        reinforce_energy_spent_raw: 0,
        toxin_excretion_energy_spent_raw: 0,
        surface_compatibility_rejections: 0,
        attach_surface_rejections: 0,
        exchange_surface_rejections: 0,
        immune_rejections: 0,
        transmission_emits: 0,
        transmission_impulses_queued: 0,
        transmission_impulses_delivered: 0,
        transmission_impulses_dropped: 0,
        transmission_fires: 0,
        transmission_plasticity_updates: 0,
        transmission_plasticity_strengthened: 0,
        transmission_plasticity_weakened: 0,
        transmission_rejections: 0,
        transmission_energy_spent_raw: 0,
        transmission_maintenance_charged: 0,
        transmission_maintenance_energy_spent_raw: 0,
        transmission_plasticity_energy_spent_raw: 0,
        decomposition_processed_raw: 0,
        thermal_damage_raw: 0,
        metabolic_temperature_deferred: 0,
        mutation_kind_counts: [0; 9],
        crossover_mutations: 0,
        fidelity_energy_spent_raw: 0,
        conjugation_crossovers: 0,
        conjugation_energy_spent_raw: 0,
        epigenome_inheritance_events: 0,
        epigenome_inheritance_marks: 0,
        epigenome_inheritance_energy_spent_raw: 0,
        oriented_divisions: 0,
        envelope_build_energy_spent_raw: 0,
        envelope_maint_paid_raw: 0,
        envelope_maint_unpaid_ticks: 0,
        envelope_thickness_degraded_q16: 0,
        envelope_repair_energy_spent_raw: 0,
        pigment_maint_paid_raw: 0,
        pigment_maint_unpaid_ticks: 0,
        photodamage_applied_raw: 0,
        toxin_damage_applied_raw: 0,
        puncture_attempts: 0,
        puncture_damage_applied_raw: 0,
        digest_damage_applied_raw: 0,
    }
}

fn scheduler_mutation_to_v2(sim: &Simulation) -> Option<SchedulerMutationV2> {
    let c = &sim.counters;
    let has_counts = c.mutation_kind_counts.iter().any(|count| *count != 0)
        || c.crossover_mutations != 0
        || c.fidelity_energy_spent_raw != 0;
    if !has_counts {
        return None;
    }
    Some(SchedulerMutationV2 {
        mutation_kind_counts: c.mutation_kind_counts,
        crossover_mutations: c.crossover_mutations,
        fidelity_energy_spent_raw: c.fidelity_energy_spent_raw,
    })
}

fn apply_mutation_to_counters(
    counters: &mut crate::audit::SimCounters,
    mutation: Option<&SchedulerMutationV2>,
) {
    if let Some(m) = mutation {
        counters.mutation_kind_counts = m.mutation_kind_counts;
        counters.crossover_mutations = m.crossover_mutations;
        counters.fidelity_energy_spent_raw = m.fidelity_energy_spent_raw;
    }
}

fn scheduler_conjugation_to_v2(sim: &Simulation) -> Option<SchedulerConjugationV2> {
    let c = &sim.counters;
    if c.conjugation_crossovers == 0 && c.conjugation_energy_spent_raw == 0 {
        return None;
    }
    Some(SchedulerConjugationV2 {
        conjugation_crossovers: c.conjugation_crossovers,
        conjugation_energy_spent_raw: c.conjugation_energy_spent_raw,
    })
}

fn apply_conjugation_to_counters(
    counters: &mut crate::audit::SimCounters,
    conjugation: Option<&SchedulerConjugationV2>,
) {
    let Some(c) = conjugation else {
        return;
    };
    counters.conjugation_crossovers = c.conjugation_crossovers;
    counters.conjugation_energy_spent_raw = c.conjugation_energy_spent_raw;
}

fn scheduler_differentiation_to_v2(sim: &Simulation) -> Option<SchedulerDifferentiationV2> {
    let c = &sim.counters;
    let active = !crate::config::differentiation_config_is_default(&sim.config)
        || c.epigenome_inheritance_events != 0
        || c.epigenome_inheritance_marks != 0
        || c.epigenome_inheritance_energy_spent_raw != 0
        || c.oriented_divisions != 0;
    if !active {
        return None;
    }
    Some(SchedulerDifferentiationV2 {
        epigenome_inheritance_events: c.epigenome_inheritance_events,
        epigenome_inheritance_marks: c.epigenome_inheritance_marks,
        epigenome_inheritance_energy_spent_raw: c.epigenome_inheritance_energy_spent_raw,
        oriented_divisions: c.oriented_divisions,
    })
}

fn apply_differentiation_to_counters(
    counters: &mut crate::audit::SimCounters,
    differentiation: Option<&SchedulerDifferentiationV2>,
) {
    let Some(d) = differentiation else {
        return;
    };
    counters.epigenome_inheritance_events = d.epigenome_inheritance_events;
    counters.epigenome_inheritance_marks = d.epigenome_inheritance_marks;
    counters.epigenome_inheritance_energy_spent_raw = d.epigenome_inheritance_energy_spent_raw;
    counters.oriented_divisions = d.oriented_divisions;
}

fn scheduler_phenotype_to_v2(sim: &Simulation) -> Option<SchedulerPhenotypeV2> {
    if !sim.phenotype_extension_active() {
        return None;
    }
    let c = &sim.counters;
    let cells = sim
        .cells
        .iter()
        .filter(|cell| {
            cell.envelope_q16 != 0
                || cell.envelope_integrity_q16 != Q16_ONE_RAW
                || cell.phenotype_maintained
        })
        .map(|cell| CellEnvelopeStateV2 {
            cell_id: cell.id.raw(),
            envelope_q16: cell.envelope_q16,
            envelope_integrity_q16: cell.envelope_integrity_q16,
            phenotype_maintained: cell.phenotype_maintained,
        })
        .collect();
    Some(SchedulerPhenotypeV2 {
        envelope_build_energy_spent_raw: c.envelope_build_energy_spent_raw,
        envelope_maint_paid_raw: c.envelope_maint_paid_raw,
        envelope_maint_unpaid_ticks: c.envelope_maint_unpaid_ticks,
        envelope_thickness_degraded_q16: c.envelope_thickness_degraded_q16,
        envelope_repair_energy_spent_raw: c.envelope_repair_energy_spent_raw,
        cells,
        pigment_maint_paid_raw: c.pigment_maint_paid_raw,
        pigment_maint_unpaid_ticks: c.pigment_maint_unpaid_ticks,
        photodamage_applied_raw: c.photodamage_applied_raw,
        toxin_damage_applied_raw: c.toxin_damage_applied_raw,
        puncture_attempts: c.puncture_attempts,
        puncture_damage_applied_raw: c.puncture_damage_applied_raw,
        digest_damage_applied_raw: c.digest_damage_applied_raw,
    })
}

fn apply_phenotype_to_counters(
    counters: &mut crate::audit::SimCounters,
    phenotype: Option<&SchedulerPhenotypeV2>,
) {
    let Some(p) = phenotype else {
        return;
    };
    counters.envelope_build_energy_spent_raw = p.envelope_build_energy_spent_raw;
    counters.envelope_maint_paid_raw = p.envelope_maint_paid_raw;
    counters.envelope_maint_unpaid_ticks = p.envelope_maint_unpaid_ticks;
    counters.envelope_thickness_degraded_q16 = p.envelope_thickness_degraded_q16;
    counters.envelope_repair_energy_spent_raw = p.envelope_repair_energy_spent_raw;
    counters.pigment_maint_paid_raw = p.pigment_maint_paid_raw;
    counters.pigment_maint_unpaid_ticks = p.pigment_maint_unpaid_ticks;
    counters.photodamage_applied_raw = p.photodamage_applied_raw;
    counters.toxin_damage_applied_raw = p.toxin_damage_applied_raw;
    counters.puncture_attempts = p.puncture_attempts;
    counters.puncture_damage_applied_raw = p.puncture_damage_applied_raw;
    counters.digest_damage_applied_raw = p.digest_damage_applied_raw;
}

fn apply_phenotype_to_cells(
    cells: &mut CellStore,
    phenotype: Option<&SchedulerPhenotypeV2>,
) -> Result<(), SimError> {
    let Some(p) = phenotype else {
        return Ok(());
    };
    let mut previous: Option<u64> = None;
    for state in &p.cells {
        if previous.is_some_and(|prior| state.cell_id <= prior) {
            return Err(snap_err("snapshot phenotype cells must be strictly sorted"));
        }
        previous = Some(state.cell_id);
        if !(0..=Q16_ONE_RAW).contains(&state.envelope_q16)
            || !(0..=Q16_ONE_RAW).contains(&state.envelope_integrity_q16)
        {
            return Err(snap_err(
                "snapshot phenotype envelope state outside Q16.16 [0, 1]",
            ));
        }
        let cell = cells
            .get_mut(CellId(state.cell_id))
            .ok_or_else(|| snap_err("snapshot phenotype references missing or dead cell"))?;
        cell.envelope_q16 = state.envelope_q16;
        cell.envelope_integrity_q16 = state.envelope_integrity_q16;
        cell.phenotype_maintained = state.phenotype_maintained;
    }
    Ok(())
}

fn scheduler_abiotic_to_v2(sim: &Simulation) -> Option<SchedulerAbioticV2> {
    let c = &sim.counters;
    if c.decomposition_processed_raw == 0
        && c.thermal_damage_raw == 0
        && c.metabolic_temperature_deferred == 0
    {
        return None;
    }
    Some(SchedulerAbioticV2 {
        decomposition_processed_raw: c.decomposition_processed_raw,
        thermal_damage_raw: c.thermal_damage_raw,
        metabolic_temperature_deferred: c.metabolic_temperature_deferred,
    })
}

fn apply_abiotic_to_counters(
    counters: &mut crate::audit::SimCounters,
    abiotic: Option<&SchedulerAbioticV2>,
) {
    let Some(a) = abiotic else {
        return;
    };
    counters.decomposition_processed_raw = a.decomposition_processed_raw;
    counters.thermal_damage_raw = a.thermal_damage_raw;
    counters.metabolic_temperature_deferred = a.metabolic_temperature_deferred;
}

fn scheduler_combat_to_v2(sim: &Simulation) -> Option<SchedulerCombatV2> {
    let c = &sim.counters;
    let has_counters = c.punctures != 0
        || c.digests != 0
        || c.reinforces != 0
        || c.toxin_excretions != 0
        || c.toxin_excreted_raw != 0
        || c.toxin_damage_raw != 0
        || c.damage_mitigated_raw != 0
        || c.puncture_energy_spent_raw != 0
        || c.digest_energy_spent_raw != 0
        || c.reinforce_energy_spent_raw != 0
        || c.toxin_excretion_energy_spent_raw != 0;
    if !has_counters && sim.reinforcements.is_empty() && sim.tissue.is_empty() {
        return None;
    }
    Some(SchedulerCombatV2 {
        punctures: c.punctures,
        digests: c.digests,
        reinforces: c.reinforces,
        toxin_excretions: c.toxin_excretions,
        toxin_excreted_raw: c.toxin_excreted_raw,
        toxin_damage_raw: c.toxin_damage_raw,
        damage_mitigated_raw: c.damage_mitigated_raw,
        puncture_energy_spent_raw: c.puncture_energy_spent_raw,
        digest_energy_spent_raw: c.digest_energy_spent_raw,
        reinforce_energy_spent_raw: c.reinforce_energy_spent_raw,
        toxin_excretion_energy_spent_raw: c.toxin_excretion_energy_spent_raw,
        tissue: sim
            .tissue
            .iter()
            .map(|(id, t)| vitagene_protocol::snapshot_v2::TissueTraceV2 {
                cell_id: id.raw(),
                impact_until: t.impact_until,
                gap_until: t.gap_until,
                x_raw: t.site.x.raw(),
                y_raw: t.site.y.raw(),
                pending: t
                    .pending
                    .iter()
                    .map(
                        |&(pos, until)| vitagene_protocol::snapshot_v2::WoundSiteV2 {
                            until,
                            x_raw: pos.x.raw(),
                            y_raw: pos.y.raw(),
                        },
                    )
                    .collect(),
            })
            .collect(),
        reinforcements: sim
            .reinforcements
            .iter()
            .map(|(cell_id, entry)| ReinforcementV2 {
                cell_id: cell_id.raw(),
                amount_raw: entry.amount_raw,
                expires_tick: entry.expires_tick.get(),
            })
            .collect(),
    })
}

fn apply_combat_to_counters(
    counters: &mut crate::audit::SimCounters,
    combat: Option<&SchedulerCombatV2>,
) {
    let Some(c) = combat else {
        return;
    };
    counters.punctures = c.punctures;
    counters.digests = c.digests;
    counters.reinforces = c.reinforces;
    counters.toxin_excretions = c.toxin_excretions;
    counters.toxin_excreted_raw = c.toxin_excreted_raw;
    counters.toxin_damage_raw = c.toxin_damage_raw;
    counters.damage_mitigated_raw = c.damage_mitigated_raw;
    counters.puncture_energy_spent_raw = c.puncture_energy_spent_raw;
    counters.digest_energy_spent_raw = c.digest_energy_spent_raw;
    counters.reinforce_energy_spent_raw = c.reinforce_energy_spent_raw;
    counters.toxin_excretion_energy_spent_raw = c.toxin_excretion_energy_spent_raw;
}
fn scheduler_surface_to_v2(sim: &Simulation) -> Option<SchedulerSurfaceV2> {
    if !sim.surface_extension_active() {
        return None;
    }
    let c = &sim.counters;
    let markers = sim
        .kin_profile_table()
        .into_iter()
        .map(|(cell_id, markers)| SurfaceMarkerV2 {
            cell_id: cell_id.raw(),
            identity_hash: digest_from_array(markers.identity_hash()),
        })
        .collect();
    Some(SchedulerSurfaceV2 {
        surface_compatibility_rejections: c.surface_compatibility_rejections,
        attach_surface_rejections: c.attach_surface_rejections,
        exchange_surface_rejections: c.exchange_surface_rejections,
        immune_rejections: c.immune_rejections,
        markers,
    })
}
fn apply_surface_to_counters(
    counters: &mut crate::audit::SimCounters,
    surface: Option<&SchedulerSurfaceV2>,
) {
    let Some(s) = surface else {
        return;
    };
    counters.surface_compatibility_rejections = s.surface_compatibility_rejections;
    counters.attach_surface_rejections = s.attach_surface_rejections;
    counters.exchange_surface_rejections = s.exchange_surface_rejections;
    counters.immune_rejections = s.immune_rejections;
}

fn junction_state_to_v2(junction: &JunctionState) -> JunctionStateV2 {
    let direction = |dir: &DirectionState| TransmissionDirectionV2 {
        potential_raw: dir.potential_raw,
        pending: dir
            .pending
            .iter()
            .map(|impulse| TransmissionImpulseV2 {
                due_tick: impulse.due_tick,
                amplitude_raw: impulse.amplitude_raw,
            })
            .collect(),
    };
    JunctionStateV2 {
        bond_id: junction.bond_id.raw(),
        weight_raw: junction.weight_raw,
        threshold_raw: junction.threshold_raw,
        delay_ticks: junction.delay_ticks,
        decay_rate_raw: junction.decay_rate_raw,
        a_to_b: direction(&junction.a_to_b),
        b_to_a: direction(&junction.b_to_a),
    }
}

fn scheduler_transmission_to_v2(sim: &Simulation) -> Option<SchedulerTransmissionV2> {
    if !sim.transmission_extension_active() {
        return None;
    }
    let c = &sim.counters;
    Some(SchedulerTransmissionV2 {
        transmission_emits: c.transmission_emits,
        transmission_impulses_queued: c.transmission_impulses_queued,
        transmission_impulses_delivered: c.transmission_impulses_delivered,
        transmission_impulses_dropped: c.transmission_impulses_dropped,
        transmission_fires: c.transmission_fires,
        transmission_plasticity_updates: c.transmission_plasticity_updates,
        transmission_plasticity_strengthened: c.transmission_plasticity_strengthened,
        transmission_plasticity_weakened: c.transmission_plasticity_weakened,
        transmission_rejections: c.transmission_rejections,
        transmission_energy_spent_raw: c.transmission_energy_spent_raw,
        transmission_maintenance_charged: c.transmission_maintenance_charged,
        transmission_maintenance_energy_spent_raw: c.transmission_maintenance_energy_spent_raw,
        transmission_plasticity_energy_spent_raw: c.transmission_plasticity_energy_spent_raw,
        junctions: sim
            .transmission_junctions
            .values()
            .map(junction_state_to_v2)
            .collect(),
    })
}

fn apply_transmission_to_counters(
    counters: &mut crate::audit::SimCounters,
    transmission: Option<&SchedulerTransmissionV2>,
) {
    let Some(t) = transmission else {
        return;
    };
    counters.transmission_emits = t.transmission_emits;
    counters.transmission_impulses_queued = t.transmission_impulses_queued;
    counters.transmission_impulses_delivered = t.transmission_impulses_delivered;
    counters.transmission_impulses_dropped = t.transmission_impulses_dropped;
    counters.transmission_fires = t.transmission_fires;
    counters.transmission_plasticity_updates = t.transmission_plasticity_updates;
    counters.transmission_plasticity_strengthened = t.transmission_plasticity_strengthened;
    counters.transmission_plasticity_weakened = t.transmission_plasticity_weakened;
    counters.transmission_rejections = t.transmission_rejections;
    counters.transmission_energy_spent_raw = t.transmission_energy_spent_raw;
    counters.transmission_maintenance_charged = t.transmission_maintenance_charged;
    counters.transmission_maintenance_energy_spent_raw =
        t.transmission_maintenance_energy_spent_raw;
    counters.transmission_plasticity_energy_spent_raw = t.transmission_plasticity_energy_spent_raw;
}

fn transmission_direction_from_v2(
    dto: &TransmissionDirectionV2,
    capacity: u32,
) -> Result<DirectionState, SimError> {
    if dto.pending.len() > capacity as usize {
        return Err(snap_err(
            "snapshot transmission pending queue capacity overflow",
        ));
    }
    let mut pending = ImpulseQueue::new(capacity);
    for impulse in &dto.pending {
        if !pending.push(Impulse {
            due_tick: impulse.due_tick,
            amplitude_raw: impulse.amplitude_raw,
        }) {
            return Err(snap_err("snapshot transmission pending queue overflow"));
        }
    }
    Ok(DirectionState {
        potential_raw: dto.potential_raw,
        pending,
    })
}

fn restore_transmission_junctions(
    transmission: Option<&SchedulerTransmissionV2>,
    bonds: &BondStore,
    config: &TransmissionConfig,
) -> Result<std::collections::BTreeMap<BondId, JunctionState>, SimError> {
    let mut junctions = std::collections::BTreeMap::new();
    let Some(transmission) = transmission else {
        return Ok(junctions);
    };
    for dto in &transmission.junctions {
        let bond_id = BondId(dto.bond_id);
        if bonds.get(bond_id).is_none() {
            return Err(snap_err(
                "snapshot transmission junction references missing bond",
            ));
        }
        let junction = JunctionState {
            bond_id,
            weight_raw: dto.weight_raw,
            threshold_raw: dto.threshold_raw,
            delay_ticks: dto.delay_ticks,
            decay_rate_raw: dto.decay_rate_raw,
            a_to_b: transmission_direction_from_v2(&dto.a_to_b, config.max_pending_impulses)?,
            b_to_a: transmission_direction_from_v2(&dto.b_to_a, config.max_pending_impulses)?,
        };
        junction.validate(config).map_err(|error| {
            snap_err(format!("invalid snapshot transmission junction: {error}"))
        })?;
        if junctions.insert(bond_id, junction).is_some() {
            return Err(snap_err("duplicate snapshot transmission junction bond id"));
        }
    }
    Ok(junctions)
}

pub(crate) fn action_intent_to_v2(intent: &ActionIntent) -> ActionIntentV2 {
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

pub(crate) fn action_intent_from_v2(intent: &ActionIntentV2) -> ActionIntent {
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

fn reservation_to_v2(reservation: &Reservation) -> ReservationV2 {
    let (kind, target_cell, channel) = match reservation.key {
        ReservationKey::EnergyDebit(_) => (ReservationKind::EnergyDebit, None, None),
        ReservationKey::PoolDebit { channel, .. } => {
            (ReservationKind::PoolDebit, None, Some(channel))
        }
        ReservationKey::PoolCredit { cell, channel } => {
            (ReservationKind::PoolCredit, Some(cell), Some(channel))
        }
        ReservationKey::BondSlot(_) => (ReservationKind::BondSlot, None, None),
        ReservationKey::Attachment { target, .. } => {
            (ReservationKind::Attachment, Some(target), None)
        }
        ReservationKey::Division(_) => (ReservationKind::Division, None, None),
        ReservationKey::ContactAttack { target, .. } => {
            (ReservationKind::ContactAttack, Some(target), None)
        }
        ReservationKey::ContactDefense(_) => (ReservationKind::ContactDefense, None, None),
    };
    ReservationV2 {
        id: reservation.id,
        tick: reservation.tick.get(),
        phase: reservation.phase.code(),
        source_cell: reservation.source_cell.raw(),
        action_ordinal: reservation.action_ordinal,
        kind: kind.code(),
        target_cell: target_cell.map(CellId::raw),
        channel,
        amount_raw: reservation.amount_raw,
    }
}

fn reservation_from_v2(dto: &ReservationV2) -> Result<Reservation, SimError> {
    if dto.phase > 3 {
        return Err(snap_err(format!(
            "reservation {} phase {} out of range",
            dto.id, dto.phase
        )));
    }
    let kind = ReservationKind::from_code(dto.kind).ok_or_else(|| {
        snap_err(format!(
            "reservation {} has unknown kind {}",
            dto.id, dto.kind
        ))
    })?;
    let source_cell = CellId(dto.source_cell);
    let channel_matches = matches!(dto.channel, Some(0..=5));
    let key = match kind {
        ReservationKind::EnergyDebit => {
            if dto.target_cell.is_some() || dto.channel.is_some() {
                return Err(snap_err("energy reservation must not carry target/channel"));
            }
            ReservationKey::EnergyDebit(source_cell)
        }
        ReservationKind::PoolDebit => {
            if dto.target_cell.is_some() || !channel_matches {
                return Err(snap_err("pool debit reservation requires channel 0..=5"));
            }
            ReservationKey::PoolDebit {
                cell: source_cell,
                channel: dto
                    .channel
                    .ok_or_else(|| snap_err("missing pool debit channel"))?,
            }
        }
        ReservationKind::PoolCredit => {
            if !channel_matches {
                return Err(snap_err("pool credit reservation requires channel 0..=5"));
            }
            let cell = dto
                .target_cell
                .map(CellId)
                .ok_or_else(|| snap_err("pool credit reservation requires target cell"))?;
            ReservationKey::PoolCredit {
                cell,
                channel: dto
                    .channel
                    .ok_or_else(|| snap_err("missing pool credit channel"))?,
            }
        }
        ReservationKind::BondSlot => {
            if dto.target_cell.is_some() || dto.channel.is_some() || dto.amount_raw <= 0 {
                return Err(snap_err("invalid bond slot reservation fields"));
            }
            ReservationKey::BondSlot(source_cell)
        }
        ReservationKind::Attachment => {
            if dto.channel.is_some() || dto.amount_raw <= 0 {
                return Err(snap_err("invalid attachment reservation fields"));
            }
            let target = dto
                .target_cell
                .map(CellId)
                .ok_or_else(|| snap_err("attachment reservation requires target cell"))?;
            ReservationKey::Attachment {
                source: source_cell,
                target,
            }
        }
        ReservationKind::Division => {
            if dto.target_cell.is_some() || dto.channel.is_some() || dto.amount_raw <= 0 {
                return Err(snap_err("invalid division reservation fields"));
            }
            ReservationKey::Division(source_cell)
        }
        ReservationKind::ContactAttack => {
            if dto.channel.is_some() || dto.amount_raw < 0 {
                return Err(snap_err("invalid contact attack reservation fields"));
            }
            let target = dto
                .target_cell
                .map(CellId)
                .ok_or_else(|| snap_err("contact attack reservation requires target cell"))?;
            ReservationKey::ContactAttack {
                source: source_cell,
                target,
            }
        }
        ReservationKind::ContactDefense => {
            if dto.target_cell.is_some() || dto.channel.is_some() || dto.amount_raw < 0 {
                return Err(snap_err("invalid contact defense reservation fields"));
            }
            ReservationKey::ContactDefense(source_cell)
        }
    };
    Ok(Reservation {
        id: dto.id,
        tick: Tick(dto.tick),
        phase: Phase::new(dto.phase),
        source_cell,
        action_ordinal: dto.action_ordinal,
        key,
        amount_raw: dto.amount_raw,
    })
}

fn scheduler_action_state_to_v2(sim: &Simulation) -> Result<SchedulerActionStateV2, SimError> {
    let tick = sim.tick.get();
    let next_tick = tick
        .checked_add(1)
        .ok_or_else(|| snap_err("scheduler tick overflow while capturing action state"))?;
    Ok(SchedulerActionStateV2 {
        phase: u16::from(Phase::COMMIT_BARRIER.code()),
        next_tick,
        next_reservation_id: sim.reservations.next_id(),
        settled_reservations: sim.reservations.settled_count(),
        released_reservations: sim.reservations.released_count(),
        reservations: sim.reservations.entries().map(reservation_to_v2).collect(),
    })
}

fn restore_reservation_ledger(
    action_state: Option<&SchedulerActionStateV2>,
    tick: Tick,
) -> Result<ReservationLedger, SimError> {
    let Some(action_state) = action_state else {
        return Ok(ReservationLedger::new());
    };
    if action_state.phase > 3 {
        return Err(snap_err("snapshot scheduler action phase out of range"));
    }
    let expected_next_tick = tick
        .get()
        .checked_add(1)
        .ok_or_else(|| snap_err("snapshot scheduler tick overflow"))?;
    if action_state.next_tick != expected_next_tick {
        return Err(snap_err(format!(
            "snapshot scheduler next_tick {} does not equal tick+1 {}",
            action_state.next_tick, expected_next_tick
        )));
    }
    let mut entries = Vec::with_capacity(action_state.reservations.len());
    for reservation in &action_state.reservations {
        entries.push(reservation_from_v2(reservation)?);
    }
    ReservationLedger::from_parts(
        action_state.next_reservation_id,
        action_state.settled_reservations,
        action_state.released_reservations,
        entries,
    )
    .map_err(|error| snap_err(format!("invalid snapshot reservation ledger: {error:?}")))
}

fn death_cause_code(cause: DeathCause) -> u8 {
    match cause {
        DeathCause::MaintenanceUnpaid => 0,
        DeathCause::MembraneRuptured => 1,
        DeathCause::DamageLimitExceeded => 2,
        DeathCause::BiomassCollapsed => 3,
        DeathCause::Environmental => 4,
        DeathCause::UserCommand => 5,
        DeathCause::ToxinDamage => 6,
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
        6 => DeathCause::ToxinDamage,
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
        envelope_q16: 0,
        envelope_integrity_q16: Q16_ONE_RAW,
        phenotype_maintained: false,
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

pub(crate) fn vm_state_to_v2(cell_id: CellId, state: &VmState) -> VmStateV2 {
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

pub(crate) fn vm_state_from_v2(dto: &VmStateV2) -> Result<(CellId, VmState), SimError> {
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

mod restore;
mod save;
impl Simulation {
    /// Computes the placement-independent logical `StateRootHash` v2 for the
    /// current committed simulation state (ADR-0022). This captures a v2
    /// snapshot DTO and hashes its normalized logical collections; it does not
    /// mutate the world, RNG, journal or legacy `state_hash` contract.
    pub fn state_root_v2(
        &self,
        world_id: WorldId,
    ) -> Result<vitagene_protocol::StateRootV2, SimError> {
        let snapshot = self.to_snapshot_v2_complete(world_id)?;
        snapshot
            .state_root_v2()
            .map_err(|error| snap_err(format!("state root v2: {error}")))
    }
}

impl Simulation {}
