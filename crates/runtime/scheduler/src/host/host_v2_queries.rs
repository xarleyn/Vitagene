//! Simulation Gateway v2.1 read-only query execution for [`HostCore`].
//!
//! Additive and separate from v1 [`super::super::host::SimHost::request`] and
//! v2 intervention [`SimHost::request_v2`]. Every query is derived from the
//! committed simulation/analytics/lineage/field/trace state on the host worker
//! thread; queries never mutate the world, consume RNG or change `state_hash`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::mpsc::{self, SyncSender};

use vitagene_analytics::{
    DetectorConfig, DetectorState as AnalyticsDetectorState, MetricRow, MilestoneCategory,
    MilestoneDetector, MilestoneEvent as AnalyticsMilestoneEvent,
    MilestoneMetrics as AnalyticsMilestoneMetrics, MilestoneReason as AnalyticsMilestoneReason,
};
use vitagene_core::{CellId, Fx, GenomeId, Tick};
use vitagene_genevm::{ActionIntent, FaultKind, NO_GENE};
use vitagene_protocol::sim::{
    GenomeRefV1, SimErrorCode, SimErrorV1, SimState, SimStatus, SnapshotRefV1, TraceFilterV1,
    TraceMemoryDeltaV1, TraceRegisterDeltaV1,
};
use vitagene_protocol::sim_v2::SimV2ErrorV1;
use vitagene_protocol::sim_v2_queries::{
    ActionIntentPayloadV1, AnalyticsFieldTotalV1, AnalyticsSampleV1, AnalyticsViewV1,
    BranchSummaryV1, BranchesViewV1, CellPhenotypeSlotV1, CellVmViewV1, CooldownEntryV1,
    CrashDetectorStateV1, CrashSampleV1, DetectorStateV1, EmittedCountEntryV1,
    EnergyLedgerCostEntryV1, EnergyLedgerResourceV1, EnergyLedgerViewV1, ExtinctionDetectorStateV1,
    FieldCatalogEntryV1, FieldTileDataV1, FieldTilesResultV1, GenerationDetectorStateV1,
    GenomeSlotV1, GetAnalyticsQueryV1, GetBranchesQueryV1, GetCellVmQueryV1,
    GetEnergyLedgerQueryV1, GetFieldQueryV1, GetLineageQueryV1, GetMilestonesQueryV1,
    GetOrganismQueryV1, GetPhenotypeQueryV1, GetPhenotypeTableQueryV1, GetTraceV2QueryV1,
    LineageEventPayloadV1, LineageEventV1, LineageHighWaterV1, LineageNodeV1,
    LineageNoveltyStreakV1, LineageThresholdV1, LineageViewV1, MilestoneEventV1,
    MilestoneMetricsV1, MilestoneReasonV1, MilestonesResultV1, MulticellularDetectorStateV1,
    MulticellularStreakV1, NewLineageDetectorStateV1, OrganismViewV1, PhenotypeResultV1,
    PhenotypeSlotV1, PhenotypeTableV1, PhenotypeTargetV1,
    SIM_V2_QUERY_DETECTOR_STATE_SCHEMA_VERSION, SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES,
    SIM_V2_QUERY_MAX_BRANCHES, SIM_V2_QUERY_MAX_CRASH_SAMPLES, SIM_V2_QUERY_MAX_EMITTED_LINEAGES,
    SIM_V2_QUERY_MAX_FIELD_TILES, SIM_V2_QUERY_MAX_GENES, SIM_V2_QUERY_MAX_LINEAGE_EVENTS,
    SIM_V2_QUERY_MAX_LINEAGE_NODES, SIM_V2_QUERY_MAX_MILESTONE_EVENTS,
    SIM_V2_QUERY_MAX_ORGANISM_CELLS, SIM_V2_QUERY_MAX_PHENOTYPE_TABLE_CELLS,
    SIM_V2_QUERY_MEMORY_BYTES, SIM_V2_QUERY_REGISTER_COUNT, SimV2EnergyCostCategory,
    SimV2FieldChannel, SimV2FieldScale, SimV2GeneState, SimV2MilestoneCategory,
    SimV2PromoterReason, SimV2QueryPayloadV1, SimV2QueryRequest, SimV2QueryResultV1,
    SimV2StopReason, SimV2Topology, SimV2VmFault, TraceEntryV2, TracePageV2,
    VISUAL_PHENOTYPE_SCHEMA_VERSION, VisualPhenotypeV1, WorldMetadataViewV1,
    visual_phenotype_color_index,
};
use vitagene_protocol::{Digest, ProtocolError};
use vitagene_world::FieldChannel;

use super::super::capture::CapturedTraceEntry;
use super::super::host::{HOST_BRANCH_ID, HostCore, SimHost, truncate_utf8};
use super::super::sim::sense_inputs_for;

/// Cap for ephemeral host-side lineage division/death observations (not
/// persisted; oldest observations are dropped first).
pub(crate) const MAX_OBSERVED_LINEAGE_EVENTS: usize = 65_536;

const CURSOR_HEADER_LEN: usize = 44;
const FIELD_CURSOR_MAGIC: &[u8; 4] = b"VG2F";
const ORGANISM_CURSOR_MAGIC: &[u8; 4] = b"VG2O";
const LINEAGE_CURSOR_MAGIC: &[u8; 4] = b"VG2L";
const MILESTONES_CURSOR_MAGIC: &[u8; 4] = b"VG2M";
const BRANCHES_CURSOR_MAGIC: &[u8; 4] = b"VG2B";
const TRACE_V2_CURSOR_MAGIC: &[u8; 4] = b"VG2T";

const FIELD_CURSOR_LEN: usize = CURSOR_HEADER_LEN + 28;
const ORGANISM_CURSOR_LEN: usize = CURSOR_HEADER_LEN + 24;
const LINEAGE_CURSOR_LEN: usize = CURSOR_HEADER_LEN + 36;
const MILESTONES_CURSOR_LEN: usize = CURSOR_HEADER_LEN + 16;
const BRANCHES_CURSOR_LEN: usize = CURSOR_HEADER_LEN + 16;
const TRACE_V2_CURSOR_LEN: usize = CURSOR_HEADER_LEN + 16;

/// Field display scale default copied from the protocol contract.
/// Default layer opacity (0.5): lets two overlay layers blend visibly under
/// the cells instead of the top layer fully hiding the lower one.
const HOST_FIELD_OPACITY_Q16_16: u32 = 32_768;
/// Host default scenario identifier (SimConfig has no scenario field).
const HOST_SCENARIO_ID: &str = "default";

/// Ephemeral division/death observation captured at completed host ticks and
/// used to derive typed lineage events without persisting new state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ObservedLineageEvent {
    Division {
        tick: u64,
        parent_cell_id: u64,
        child_cell_id: u64,
        parent_genome_id: u64,
        child_genome_id: u64,
    },
    Death {
        tick: u64,
        cell_id: u64,
        genome_id: u64,
    },
}

fn qerr(code: SimErrorCode, retryable: bool, detail: impl Into<String>) -> SimV2ErrorV1 {
    SimV2ErrorV1::core(
        code,
        retryable,
        truncate_utf8(&detail.into(), vitagene_protocol::sim::SIM_MAX_DETAIL_BYTES),
    )
}

fn map_protocol_error_to_v2_query(error: &ProtocolError) -> SimV2ErrorV1 {
    match error {
        ProtocolError::UnsupportedProtocolVersion { .. }
        | ProtocolError::UnsupportedMessageSchemaVersion { .. } => SimV2ErrorV1::core(
            SimErrorCode::UnsupportedVersion,
            false,
            truncate_utf8(
                &error.to_string(),
                vitagene_protocol::sim::SIM_MAX_DETAIL_BYTES,
            ),
        ),
        _ => qerr(SimErrorCode::InvalidPayload, false, error.to_string()),
    }
}

fn map_fault_kind(kind: FaultKind) -> SimV2VmFault {
    match kind {
        FaultKind::DivisionByZero => SimV2VmFault::DivisionByZero,
        FaultKind::UnknownOpcode => SimV2VmFault::UnknownOpcode,
        FaultKind::InvalidAddress => SimV2VmFault::InvalidAddress,
        FaultKind::InvalidJump => SimV2VmFault::InvalidJump,
        FaultKind::InvalidOperand => SimV2VmFault::InvalidOperand,
    }
}

fn map_captured_fault(id: u16) -> Option<SimV2VmFault> {
    match id {
        0 => Some(SimV2VmFault::DivisionByZero),
        1 => Some(SimV2VmFault::UnknownOpcode),
        2 => Some(SimV2VmFault::InvalidAddress),
        3 => Some(SimV2VmFault::InvalidJump),
        4 => Some(SimV2VmFault::InvalidOperand),
        _ => None,
    }
}

fn map_action_intent(intent: ActionIntent) -> ActionIntentPayloadV1 {
    match intent {
        ActionIntent::Move { heading, distance } => {
            ActionIntentPayloadV1::Move { heading, distance }
        }
        ActionIntent::Rotate { delta } => ActionIntentPayloadV1::Rotate { delta },
        ActionIntent::Thrust { force } => ActionIntentPayloadV1::Thrust { force },
        ActionIntent::Absorb { channel, amount } => {
            ActionIntentPayloadV1::Absorb { channel, amount }
        }
        ActionIntent::Synthesize { product, amount } => {
            ActionIntentPayloadV1::Synthesize { product, amount }
        }
        ActionIntent::Convert { from, to, amount } => {
            ActionIntentPayloadV1::Convert { from, to, amount }
        }
        ActionIntent::Emit { channel, strength } => {
            ActionIntentPayloadV1::Emit { channel, strength }
        }
        ActionIntent::Receive { slot } => ActionIntentPayloadV1::Receive { slot },
        ActionIntent::Attach { target } => ActionIntentPayloadV1::Attach { target },
        ActionIntent::Detach { target } => ActionIntentPayloadV1::Detach { target },
        ActionIntent::Transfer {
            substance,
            amount,
            target,
        } => ActionIntentPayloadV1::Transfer {
            substance,
            amount,
            target,
        },
        ActionIntent::Replicate => ActionIntentPayloadV1::Replicate,
        ActionIntent::Divide => ActionIntentPayloadV1::Divide,
        ActionIntent::Express { gene } => ActionIntentPayloadV1::Express { gene },
        ActionIntent::Silence { gene } => ActionIntentPayloadV1::Silence { gene },
        ActionIntent::Repair { amount } => ActionIntentPayloadV1::Repair { amount },
        ActionIntent::Reinforce { amount } => ActionIntentPayloadV1::Reinforce { amount },
        ActionIntent::Digest { target, amount } => ActionIntentPayloadV1::Digest { target, amount },
        ActionIntent::Puncture { target } => ActionIntentPayloadV1::Puncture { target },
        ActionIntent::Exchange { partner } => ActionIntentPayloadV1::Exchange { partner },
        ActionIntent::Integrate { locus } => ActionIntentPayloadV1::Integrate { locus },
    }
}

/// Builds a [`TraceEntryV2`] from one captured instruction record, keeping the
/// subscription filter's `include_*` switches and filling v2-only fields from
/// genuinely captured data (never inventing unavailable values).
pub(crate) fn build_trace_entry_v2(
    filter: &TraceFilterV1,
    entry: &CapturedTraceEntry,
    genome: GenomeRefV1,
    sequence: u64,
    hit_count: u32,
) -> TraceEntryV2 {
    let register_deltas = if filter.include_registers {
        entry
            .register_deltas
            .iter()
            .map(|delta| TraceRegisterDeltaV1 {
                register_index: delta.register_index,
                before_q16_16: delta.before_q16_16,
                after_q16_16: delta.after_q16_16,
            })
            .collect()
    } else {
        Vec::new()
    };
    let memory_deltas = if filter.include_memory_writes {
        entry
            .memory_deltas
            .iter()
            .map(|delta| TraceMemoryDeltaV1 {
                address: delta.address,
                before_raw: delta.before_raw,
                after_raw: delta.after_raw,
            })
            .collect()
    } else {
        Vec::new()
    };
    TraceEntryV2 {
        sequence,
        tick: entry.tick,
        cell_id: entry.cell_id,
        genome,
        gene_index: entry.gene_index,
        ip_before: entry.ip_before,
        ip_after: entry.ip_after,
        instruction_word: entry.instruction_word,
        flags_before: entry.flags_before,
        flags_after: entry.flags_after,
        fuel_before: entry.fuel_before,
        fuel_after: entry.fuel_after,
        budget_before: entry.budget_before,
        budget_after: entry.budget_after,
        energy_before_q16_16: entry.energy_before_q16_16,
        energy_after_q16_16: entry.energy_after_q16_16,
        register_deltas,
        memory_deltas,
        intent: if filter.include_intents {
            entry.intent_action.map(map_action_intent)
        } else {
            None
        },
        fault: entry.fault.and_then(map_captured_fault),
        promoter_reason: entry.promoter_reason,
        hit_count,
    }
}

fn map_field_channel(channel: FieldChannel) -> SimV2FieldChannel {
    match channel {
        FieldChannel::Light => SimV2FieldChannel::Light,
        FieldChannel::Nutrients => SimV2FieldChannel::Nutrients,
        FieldChannel::Temperature => SimV2FieldChannel::Temperature,
        FieldChannel::Toxins => SimV2FieldChannel::Toxins,
        FieldChannel::Oxygen => SimV2FieldChannel::Oxygen,
        FieldChannel::CarbonDioxide => SimV2FieldChannel::CarbonDioxide,
        FieldChannel::Signal => SimV2FieldChannel::Signal,
    }
}

fn field_units(channel: FieldChannel) -> &'static str {
    match channel {
        FieldChannel::Light => "Q16.16 fraction",
        FieldChannel::Nutrients => "q Q16.16",
        FieldChannel::Temperature => "Q16.16 raw",
        FieldChannel::Toxins => "q Q16.16",
        FieldChannel::Oxygen => "q Q16.16",
        FieldChannel::CarbonDioxide => "q Q16.16",
        FieldChannel::Signal => "Q16.16 raw",
    }
}

fn field_catalog_entry(sim: &crate::sim::Simulation, channel: FieldChannel) -> FieldCatalogEntryV1 {
    let values = sim.world().fields().current(channel);
    let mut min_raw = i32::MAX;
    let mut max_raw = i32::MIN;
    for value in values {
        let raw = value.raw();
        min_raw = min_raw.min(raw);
        max_raw = max_raw.max(raw);
    }
    if values.is_empty() {
        min_raw = 0;
        max_raw = 0;
    }
    FieldCatalogEntryV1 {
        field_id: channel.index() as u16,
        layer: 0,
        channel: map_field_channel(channel),
        units: Some(field_units(channel).to_owned()),
        scale: SimV2FieldScale::Absolute,
        derived: false,
        opacity_q16_16: HOST_FIELD_OPACITY_Q16_16,
        range_min_q16_16: min_raw,
        range_max_q16_16: max_raw,
    }
}

fn build_field_catalog(sim: &crate::sim::Simulation) -> Vec<FieldCatalogEntryV1> {
    let mut catalog: Vec<FieldCatalogEntryV1> = FieldChannel::ALL
        .into_iter()
        .map(|channel| field_catalog_entry(sim, channel))
        .collect();
    // Extra chemical signal species are exposed as additional layers of the
    // `Signal` field (field_id 6, layer = species index). Legacy single-channel
    // worlds add no entries and keep the 7-entry catalog unchanged.
    let signal_field_id = FieldChannel::Signal.index() as u16;
    for species in 1..sim.world().signal_channel_count() {
        let values = sim.world().fields().current_signal(species as u8);
        let mut min_raw = i32::MAX;
        let mut max_raw = i32::MIN;
        for value in values {
            let raw = value.raw();
            min_raw = min_raw.min(raw);
            max_raw = max_raw.max(raw);
        }
        if values.is_empty() {
            min_raw = 0;
            max_raw = 0;
        }
        catalog.push(FieldCatalogEntryV1 {
            field_id: signal_field_id,
            layer: species as u16,
            channel: SimV2FieldChannel::Signal,
            units: Some(field_units(FieldChannel::Signal).to_owned()),
            scale: SimV2FieldScale::Absolute,
            derived: false,
            opacity_q16_16: HOST_FIELD_OPACITY_Q16_16,
            range_min_q16_16: min_raw,
            range_max_q16_16: max_raw,
        });
    }
    catalog.sort_by_key(|entry| (entry.field_id, entry.layer));
    catalog
}

fn read_cursor_u64(cursor: &[u8], offset: usize) -> Result<u64, SimV2ErrorV1> {
    let slice = cursor
        .get(offset..offset + 8)
        .ok_or_else(|| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
    let bytes: [u8; 8] = slice
        .try_into()
        .map_err(|_| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
    Ok(u64::from_le_bytes(bytes))
}

fn read_cursor_i32(cursor: &[u8], offset: usize) -> Result<i32, SimV2ErrorV1> {
    let slice = cursor
        .get(offset..offset + 4)
        .ok_or_else(|| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
    let bytes: [u8; 4] = slice
        .try_into()
        .map_err(|_| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
    Ok(i32::from_le_bytes(bytes))
}

fn read_cursor_u16(cursor: &[u8], offset: usize) -> Result<u16, SimV2ErrorV1> {
    let slice = cursor
        .get(offset..offset + 2)
        .ok_or_else(|| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
    let bytes: [u8; 2] = slice
        .try_into()
        .map_err(|_| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
    Ok(u16::from_le_bytes(bytes))
}

fn read_cursor_bool(cursor: &[u8], offset: usize) -> Result<bool, SimV2ErrorV1> {
    match cursor.get(offset).copied() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        Some(_) => Err(qerr(
            SimErrorCode::InvalidPayload,
            false,
            "invalid cursor bool",
        )),
        None => Err(qerr(
            SimErrorCode::InvalidPayload,
            false,
            "truncated cursor",
        )),
    }
}

fn hex_prefix(bytes: &[u8], hex_chars: usize) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(hex_chars);
    for byte in bytes {
        for nibble in [byte >> 4, byte & 0x0f] {
            if out.len() >= hex_chars {
                break;
            }
            out.push(HEX[usize::from(nibble)] as char);
        }
        if out.len() >= hex_chars {
            break;
        }
    }
    out
}

fn depth_stats(depths: &[u32]) -> Option<(i32, u64, u32)> {
    if depths.is_empty() {
        return None;
    }
    let mut sorted = depths.to_vec();
    sorted.sort_unstable();
    let len = sorted.len();
    let mid = len / 2;
    let median = if len % 2 == 1 {
        i64::from(sorted[mid]).saturating_mul(65_536)
    } else {
        (i64::from(sorted[mid - 1]) + i64::from(sorted[mid])).saturating_mul(32_768)
    };
    let median_q16 = median.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let median_x2 = if len % 2 == 1 {
        u64::from(sorted[mid]).saturating_mul(2)
    } else {
        u64::from(sorted[mid - 1]).saturating_add(u64::from(sorted[mid]))
    };
    Some((median_q16, median_x2, sorted[len - 1]))
}

fn next_generation_threshold(
    high_water_x2: Option<u64>,
    high_water_q16: Option<i32>,
    step: u32,
) -> u32 {
    if step == 0 {
        return 0;
    }
    let whole = if let Some(x2) = high_water_x2 {
        x2 / 2
    } else if let Some(raw) = high_water_q16 {
        if raw <= 0 {
            0
        } else {
            (i64::from(raw) >> 16) as u64
        }
    } else {
        0
    };
    let level = whole / u64::from(step);
    let next = level.saturating_add(1).saturating_mul(u64::from(step));
    u32::try_from(next).unwrap_or(u32::MAX)
}

fn map_milestone_category(category: MilestoneCategory) -> SimV2MilestoneCategory {
    match category {
        MilestoneCategory::Generation => SimV2MilestoneCategory::Generation,
        MilestoneCategory::PopulationCrash => SimV2MilestoneCategory::PopulationCrash,
        MilestoneCategory::Extinction => SimV2MilestoneCategory::Extinction,
        MilestoneCategory::Multicellular => SimV2MilestoneCategory::Multicellular,
        MilestoneCategory::NewLineage => SimV2MilestoneCategory::NewLineage,
    }
}

fn map_milestone_reason(reason: &AnalyticsMilestoneReason) -> MilestoneReasonV1 {
    match reason {
        AnalyticsMilestoneReason::GenerationThreshold {
            threshold,
            median_birth_depth,
            lineage_id,
        } => MilestoneReasonV1::GenerationThreshold {
            threshold: *threshold,
            median_birth_depth_q16_16: median_birth_depth.to_raw(),
            lineage_id: *lineage_id,
        },
        AnalyticsMilestoneReason::PopulationCrash {
            baseline,
            population,
            drop_percent,
        } => MilestoneReasonV1::PopulationCrash {
            baseline: *baseline,
            population: *population,
            drop_percent: *drop_percent,
        },
        AnalyticsMilestoneReason::Extinction { last_population } => MilestoneReasonV1::Extinction {
            last_population: *last_population,
        },
        AnalyticsMilestoneReason::FirstStableMulticellularLineage {
            organism_id,
            cell_count,
            sustained_ticks,
            reproduced,
        } => MilestoneReasonV1::FirstStableMulticellularLineage {
            organism_id: organism_id.raw(),
            cell_count: *cell_count,
            sustained_ticks: *sustained_ticks,
            reproduced: *reproduced,
        },
        AnalyticsMilestoneReason::NewLineage {
            lineage_id,
            novelty,
            sustained_ticks,
        } => MilestoneReasonV1::NewLineage {
            lineage_id: *lineage_id,
            novelty_q16_16: novelty.to_raw(),
            sustained_ticks: *sustained_ticks,
        },
    }
}

fn map_milestone_metrics(metrics: &AnalyticsMilestoneMetrics) -> MilestoneMetricsV1 {
    MilestoneMetricsV1 {
        population: metrics.population,
        baseline_population: metrics.baseline_population,
        median_birth_depth_q16_16: metrics.median_birth_depth.map(Fx::to_raw),
        median_birth_depth_x2: metrics.median_birth_depth_x2,
        max_birth_depth: metrics.max_birth_depth,
        generation_threshold: metrics.generation_threshold,
        organism_id: metrics.organism_id.map(|id| id.raw()),
        organism_cell_count: metrics.organism_cell_count,
        lineage_id: metrics.lineage_id,
        lineage_distance_q16_16: metrics.lineage_distance.map(Fx::to_raw),
        living_descendants: metrics.living_descendants,
        vertical_transmissions: metrics.vertical_transmissions,
    }
}

fn map_analytics_milestone_event(event: &AnalyticsMilestoneEvent) -> MilestoneEventV1 {
    MilestoneEventV1 {
        sequence: 0,
        tick: event.tick.get(),
        reasons: event.reasons.iter().map(map_milestone_reason).collect(),
        metrics: map_milestone_metrics(&event.metrics),
    }
}

fn detector_state_to_dto(
    state: &AnalyticsDetectorState,
    generation: GenerationDetectorStateV1,
    cooldowns: &BTreeMap<MilestoneCategory, Tick>,
    emitted_counts: &BTreeMap<MilestoneCategory, u32>,
) -> DetectorStateV1 {
    let skip_samples = state
        .crash
        .samples
        .len()
        .saturating_sub(SIM_V2_QUERY_MAX_CRASH_SAMPLES);
    let crash = CrashDetectorStateV1 {
        samples: state
            .crash
            .samples
            .iter()
            .skip(skip_samples)
            .map(|(tick, population)| CrashSampleV1 {
                tick: tick.get(),
                population: *population,
            })
            .collect(),
        armed: state.crash.armed,
        saved_baseline: state.crash.saved_baseline,
        rearm_streak: state.crash.rearm_streak,
        cooldown_until_tick: state.crash.cooldown_until_tick.map(Tick::get),
        last_trigger_tick: state.crash.last_trigger_tick.map(Tick::get),
        last_sample_tick: state.crash.last_sample_tick.map(Tick::get),
        highest_population: state.crash.highest_population,
    };
    let extinction = ExtinctionDetectorStateV1 {
        seen_life: state.extinction.seen_life,
        emitted: state.extinction.emitted,
        last_nonzero_population: state.extinction.last_nonzero_population,
        previous_positive: state.extinction.previous_positive,
    };
    let multicellular = MulticellularDetectorStateV1 {
        emitted: state.multicellular.emitted,
        streaks: state
            .multicellular
            .streaks
            .iter()
            .take(4096)
            .map(|(organism_id, streak)| MulticellularStreakV1 {
                organism_id: organism_id.raw(),
                start_tick: streak.start_tick.get(),
                last_tick: streak.last_tick.get(),
                reproduced: streak.reproduced,
                max_cell_count: streak.max_cell_count,
            })
            .collect(),
    };
    let new_lineage = NewLineageDetectorStateV1 {
        emitted_lineages: state
            .new_lineage
            .emitted_lineages
            .iter()
            .copied()
            .take(SIM_V2_QUERY_MAX_EMITTED_LINEAGES)
            .collect(),
        streaks: state
            .new_lineage
            .streaks
            .iter()
            .take(4096)
            .map(|(lineage_id, streak)| LineageNoveltyStreakV1 {
                lineage_id: *lineage_id,
                start_tick: streak.start_tick.get(),
                last_tick: streak.last_tick.get(),
                novelty_q16_16: streak.novelty.to_raw(),
            })
            .collect(),
    };
    let cooldown_entries: Vec<CooldownEntryV1> = cooldowns
        .iter()
        .map(|(category, tick)| CooldownEntryV1 {
            category: map_milestone_category(*category),
            last_emitted_tick: tick.get(),
        })
        .collect();
    let count_entries: Vec<EmittedCountEntryV1> = emitted_counts
        .iter()
        .map(|(category, count)| EmittedCountEntryV1 {
            category: map_milestone_category(*category),
            count: *count,
        })
        .collect();
    DetectorStateV1 {
        schema_version: SIM_V2_QUERY_DETECTOR_STATE_SCHEMA_VERSION,
        generation,
        crash,
        extinction,
        multicellular,
        new_lineage,
        cooldowns: cooldown_entries,
        emitted_counts: count_entries,
    }
}

mod leaderboard;
mod lineage_explorer;
mod protocol;
mod views;
pub(crate) use lineage_explorer::{LineageIndexCache, LineageObservations};
impl HostCore {}

impl SimHost {
    /// Sends a v2.1 read-only query request and waits for the correlated reply.
    pub fn request_v2_query(
        &self,
        request: SimV2QueryRequest,
    ) -> Result<vitagene_protocol::sim_v2_queries::SimV2QueryReply, SimErrorV1> {
        self.request_v2_query_cancellable(request, super::super::host::CancelToken::new())
    }

    /// Sends a v2.1 read-only query with cooperative cancellation.
    pub fn request_v2_query_cancellable(
        &self,
        request: SimV2QueryRequest,
        cancel: super::super::host::CancelToken,
    ) -> Result<vitagene_protocol::sim_v2_queries::SimV2QueryReply, SimErrorV1> {
        self.dispatch_v2_query(request, cancel, false)
    }

    /// Allows in-process UI reads of cell phenotypes, whole phenotype tables
    /// and complete single-page field overlays to follow ordinary ticks
    /// within the original world/branch/epoch.
    /// The result carries the snapshot actually read. All other queries keep
    /// exact snapshot semantics, including reads with explicit snapshot tokens.
    pub fn request_v2_query_latest(
        &self,
        request: SimV2QueryRequest,
    ) -> Result<vitagene_protocol::sim_v2_queries::SimV2QueryReply, SimErrorV1> {
        self.dispatch_v2_query(request, super::super::host::CancelToken::new(), true)
    }

    fn dispatch_v2_query(
        &self,
        request: SimV2QueryRequest,
        cancel: super::super::host::CancelToken,
        follow_visual: bool,
    ) -> Result<vitagene_protocol::sim_v2_queries::SimV2QueryReply, SimErrorV1> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.enqueue_message(super::super::host::HostMessage::RequestV2Query {
            request: Box::new(request),
            follow_visual,
            reply: reply_tx,
            cancel,
        })?;
        reply_rx.recv().map_err(|_| {
            super::super::host::protocol_error(
                SimErrorCode::Internal,
                false,
                "scheduler host worker stopped before replying",
            )
        })
    }

    /// Sends a framed v2.1 query message: a `Request` is dispatched and the
    /// matching `Reply` message is returned. A `Reply` passed as input is
    /// rejected with a typed error.
    pub fn request_v2_query_message(
        &self,
        message: vitagene_protocol::sim_v2_queries::SimV2QueryMessage,
    ) -> Result<vitagene_protocol::sim_v2_queries::SimV2QueryMessage, SimErrorV1> {
        match message {
            vitagene_protocol::sim_v2_queries::SimV2QueryMessage::Request(request) => {
                let reply = self.request_v2_query(*request)?;
                Ok(vitagene_protocol::sim_v2_queries::SimV2QueryMessage::Reply(
                    Box::new(reply),
                ))
            }
            vitagene_protocol::sim_v2_queries::SimV2QueryMessage::Reply(_) => {
                Err(super::super::host::protocol_error(
                    SimErrorCode::InvalidArgument,
                    false,
                    "v2 query message sent to host must be a Request",
                ))
            }
        }
    }

    /// Decodes one framed v2.1 query message, dispatches it and returns the
    /// encoded framed reply. Codec errors (unknown IDs, malformed/oversized
    /// bytes) are rejected as typed `SimErrorV1` (`UnsupportedVersion` for
    /// version/schema mismatches, `InvalidPayload` otherwise).
    pub fn request_v2_query_bytes(&self, bytes: &[u8]) -> Result<Vec<u8>, SimErrorV1> {
        let message = vitagene_protocol::sim_v2_queries::SimV2QueryMessage::decode(bytes).map_err(
            |error| {
                let code = match &error {
                    ProtocolError::UnsupportedProtocolVersion { .. }
                    | ProtocolError::UnsupportedMessageSchemaVersion { .. } => {
                        SimErrorCode::UnsupportedVersion
                    }
                    _ => SimErrorCode::InvalidPayload,
                };
                super::super::host::protocol_error(
                    code,
                    false,
                    format!("invalid v2 query message: {error}"),
                )
            },
        )?;
        let reply = self.request_v2_query_message(message)?;
        reply.encode().map_err(|error| {
            super::super::host::protocol_error(
                SimErrorCode::Internal,
                false,
                format!("failed to encode v2 query reply: {error}"),
            )
        })
    }
}
