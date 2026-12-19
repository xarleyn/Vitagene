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
use vitagene_lineage::MutationRecord;
use vitagene_protocol::sim::{
    GenomeRefV1, SimErrorCode, SimErrorV1, SimState, SimStatus, SnapshotRefV1, TraceFilterV1,
    TraceMemoryDeltaV1, TraceRegisterDeltaV1,
};
use vitagene_protocol::sim_v2::SimV2ErrorV1;
use vitagene_protocol::sim_v2_queries::{
    ActionIntentPayloadV1, AnalyticsFieldTotalV1, AnalyticsSampleV1, AnalyticsViewV1,
    BranchSummaryV1, BranchesViewV1, CellVmViewV1, CooldownEntryV1, CrashDetectorStateV1,
    CrashSampleV1, DetectorStateV1, EmittedCountEntryV1, ExtinctionDetectorStateV1,
    FieldCatalogEntryV1, FieldTileDataV1, FieldTilesResultV1, GenerationDetectorStateV1,
    GetAnalyticsQueryV1, GetBranchesQueryV1, GetCellVmQueryV1, GetFieldQueryV1, GetLineageQueryV1,
    GetMilestonesQueryV1, GetOrganismQueryV1, GetTraceV2QueryV1, LineageEventPayloadV1,
    LineageEventV1, LineageHighWaterV1, LineageNodeV1, LineageNoveltyStreakV1, LineageThresholdV1,
    LineageViewV1, MilestoneEventV1, MilestoneMetricsV1, MilestoneReasonV1, MilestonesResultV1,
    MulticellularDetectorStateV1, MulticellularStreakV1, NewLineageDetectorStateV1, OrganismViewV1,
    SIM_V2_QUERY_DETECTOR_STATE_SCHEMA_VERSION, SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES,
    SIM_V2_QUERY_MAX_BRANCHES, SIM_V2_QUERY_MAX_CRASH_SAMPLES, SIM_V2_QUERY_MAX_EMITTED_LINEAGES,
    SIM_V2_QUERY_MAX_FIELD_TILES, SIM_V2_QUERY_MAX_GENES, SIM_V2_QUERY_MAX_LINEAGE_EVENTS,
    SIM_V2_QUERY_MAX_LINEAGE_NODES, SIM_V2_QUERY_MAX_MILESTONE_EVENTS,
    SIM_V2_QUERY_MAX_ORGANISM_CELLS, SIM_V2_QUERY_MEMORY_BYTES, SIM_V2_QUERY_REGISTER_COUNT,
    SimV2FieldChannel, SimV2FieldScale, SimV2GeneState, SimV2MilestoneCategory,
    SimV2PromoterReason, SimV2QueryPayloadV1, SimV2QueryRequest, SimV2QueryResultV1,
    SimV2StopReason, SimV2Topology, SimV2VmFault, TraceEntryV2, TracePageV2, WorldMetadataViewV1,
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

impl HostCore {
    fn base_v2_query_reply(
        &self,
        request: &SimV2QueryRequest,
        status: SimStatus,
    ) -> vitagene_protocol::sim_v2_queries::SimV2QueryReply {
        vitagene_protocol::sim_v2_queries::SimV2QueryReply {
            request_id: request.request_id,
            message_type: request.message_type(),
            world_epoch: self.world_epoch,
            branch_id: self.branch_id,
            revision: self.revision,
            status,
            accepted_at_tick: None,
            applied_at_tick: None,
            effective_from_tick: None,
            body: vitagene_protocol::sim_v2_queries::SimV2QueryReplyBodyV1::Empty,
        }
    }

    fn v2_query_error_reply(
        &self,
        request: &SimV2QueryRequest,
        status: SimStatus,
        error: SimV2ErrorV1,
    ) -> vitagene_protocol::sim_v2_queries::SimV2QueryReply {
        let mut reply = self.base_v2_query_reply(request, status);
        reply.accepted_at_tick = Some(self.tick_u64());
        reply.body = vitagene_protocol::sim_v2_queries::SimV2QueryReplyBodyV1::Error(error);
        reply
    }

    fn v2_query_result_reply(
        &self,
        request: &SimV2QueryRequest,
        status: SimStatus,
        result: SimV2QueryResultV1,
    ) -> vitagene_protocol::sim_v2_queries::SimV2QueryReply {
        let mut reply = self.base_v2_query_reply(request, status);
        reply.accepted_at_tick = Some(self.tick_u64());
        reply.body = vitagene_protocol::sim_v2_queries::SimV2QueryReplyBodyV1::Result(result);
        reply
    }

    fn cache_v2_query(
        &mut self,
        request: &SimV2QueryRequest,
        reply: &vitagene_protocol::sim_v2_queries::SimV2QueryReply,
    ) {
        let key = (request.session_id, request.request_id);
        if self.v2_query_cache.contains_key(&key) {
            return;
        }
        while self.v2_query_cache.len() >= super::super::host::MAX_REQUEST_CACHE {
            if let Some(oldest) = self.v2_query_cache_order.pop_front() {
                self.v2_query_cache.remove(&oldest);
            } else {
                break;
            }
        }
        self.v2_query_cache_order.push_back(key);
        self.v2_query_cache
            .insert(key, (request.clone(), reply.clone()));
    }

    fn check_v2_query_snapshot(&self, snapshot: &SnapshotRefV1) -> Result<(), SimV2ErrorV1> {
        if snapshot.world_epoch != self.world_epoch || snapshot.branch_id != self.branch_id {
            return Err(qerr(
                SimErrorCode::StaleEpoch,
                true,
                format!(
                    "stale snapshot branch/epoch (expected branch {}, epoch {})",
                    self.branch_id, self.world_epoch
                ),
            ));
        }
        let tick = self.tick_u64();
        if snapshot.tick != tick || snapshot.revision != self.revision {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                true,
                format!(
                    "snapshot does not match committed state (tick {tick}, revision {})",
                    self.revision
                ),
            ));
        }
        if snapshot.snapshot_token.is_some() {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                true,
                "snapshot_token is not issued by this host snapshot",
            ));
        }
        Ok(())
    }

    fn cursor_prefix(&self, magic: &[u8; 4]) -> Vec<u8> {
        let mut out = Vec::with_capacity(96);
        out.extend_from_slice(magic);
        out.extend_from_slice(&self.world_epoch.to_le_bytes());
        out.extend_from_slice(self.branch_id.as_bytes());
        out.extend_from_slice(&self.tick_u64().to_le_bytes());
        out.extend_from_slice(&self.revision.to_le_bytes());
        out
    }

    fn parse_cursor_header(
        &self,
        cursor: &[u8],
        magic: &[u8; 4],
        expected_len: usize,
        what: &str,
    ) -> Result<(), SimV2ErrorV1> {
        if cursor.len() != expected_len || &cursor[0..4] != magic {
            return Err(qerr(
                SimErrorCode::InvalidPayload,
                false,
                format!("invalid {what} cursor"),
            ));
        }
        let epoch = read_cursor_u64(cursor, 4)?;
        let branch = cursor
            .get(12..28)
            .ok_or_else(|| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
        let tick = read_cursor_u64(cursor, 28)?;
        let revision = read_cursor_u64(cursor, 36)?;
        if epoch != self.world_epoch
            || branch != self.branch_id.as_bytes().as_slice()
            || tick != self.tick_u64()
            || revision != self.revision
        {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                true,
                format!("{what} cursor does not match the current snapshot, epoch or branch"),
            ));
        }
        Ok(())
    }

    pub(crate) fn handle_request_v2_query(
        &mut self,
        request: SimV2QueryRequest,
        reply_tx: SyncSender<vitagene_protocol::sim_v2_queries::SimV2QueryReply>,
    ) {
        if let Err(error) = request.validate() {
            let error = map_protocol_error_to_v2_query(&error);
            let reply = self.v2_query_error_reply(&request, SimStatus::Rejected, error);
            let _ = reply_tx.try_send(reply);
            return;
        }

        let key = (request.session_id, request.request_id);
        if let Some((cached_request, cached_reply)) = self.v2_query_cache.get(&key) {
            if cached_request == &request {
                let _ = reply_tx.try_send(cached_reply.clone());
            } else {
                let reply = self.v2_query_error_reply(
                    &request,
                    SimStatus::Rejected,
                    qerr(
                        SimErrorCode::RequestIdConflict,
                        false,
                        "request_id was already used with a different v2 query payload or envelope",
                    ),
                );
                let _ = reply_tx.try_send(reply);
            }
            return;
        }

        if self.state == SimState::Restoring || self.state == SimState::Stepping {
            let detail = if self.state == SimState::Restoring {
                "host is restoring; v2 queries require a committed tick boundary"
            } else {
                "host is stepping; v2 queries require a committed tick boundary"
            };
            let reply = self.v2_query_error_reply(
                &request,
                SimStatus::Rejected,
                qerr(SimErrorCode::Busy, true, detail),
            );
            let _ = reply_tx.try_send(reply);
            return;
        }
        if self.state == SimState::Error {
            let reply = self.v2_query_error_reply(
                &request,
                SimStatus::Rejected,
                qerr(
                    SimErrorCode::InvalidState,
                    false,
                    "host is in error state; restore a valid world first",
                ),
            );
            let _ = reply_tx.try_send(reply);
            return;
        }

        if request.world_id != self.world_id {
            let reply = self.v2_query_error_reply(
                &request,
                SimStatus::Rejected,
                qerr(SimErrorCode::NotFound, false, "unknown world_id"),
            );
            let _ = reply_tx.try_send(reply);
            return;
        }
        if request.branch_id != self.branch_id || request.world_epoch != self.world_epoch {
            let reply = self.v2_query_error_reply(
                &request,
                SimStatus::Rejected,
                qerr(
                    SimErrorCode::StaleEpoch,
                    true,
                    format!(
                        "stale branch/epoch (expected branch {}, epoch {})",
                        self.branch_id, self.world_epoch
                    ),
                ),
            );
            let _ = reply_tx.try_send(reply);
            return;
        }
        let snapshot = request.payload.snapshot().clone();
        if let Err(error) = self.check_v2_query_snapshot(&snapshot) {
            let reply = self.v2_query_error_reply(&request, SimStatus::Rejected, error);
            let _ = reply_tx.try_send(reply);
            return;
        }
        if request.revision != self.revision {
            let reply = self.v2_query_error_reply(
                &request,
                SimStatus::Rejected,
                qerr(
                    SimErrorCode::RevisionConflict,
                    true,
                    format!(
                        "request revision {} does not match current revision {}",
                        request.revision, self.revision
                    ),
                ),
            );
            let _ = reply_tx.try_send(reply);
            return;
        }

        match self.execute_v2_query(&request) {
            Ok(result) => match result.validate() {
                Ok(()) => {
                    let reply = self.v2_query_result_reply(&request, SimStatus::Completed, result);
                    self.cache_v2_query(&request, &reply);
                    debug_assert!(reply.validate().is_ok());
                    let _ = reply_tx.try_send(reply);
                }
                Err(error) => {
                    let reply = self.v2_query_error_reply(
                        &request,
                        SimStatus::Rejected,
                        qerr(
                            SimErrorCode::Internal,
                            false,
                            format!("host built invalid v2 query result: {error}"),
                        ),
                    );
                    let _ = reply_tx.try_send(reply);
                }
            },
            Err(error) => {
                let reply = self.v2_query_error_reply(&request, SimStatus::Rejected, error);
                let _ = reply_tx.try_send(reply);
            }
        }
    }

    fn execute_v2_query(
        &self,
        request: &SimV2QueryRequest,
    ) -> Result<SimV2QueryResultV1, SimV2ErrorV1> {
        match &request.payload {
            SimV2QueryPayloadV1::GetCellVm(query) => self
                .query_cell_vm(query)
                .map(|view| SimV2QueryResultV1::CellVm(Box::new(view))),
            SimV2QueryPayloadV1::GetField(query) => self
                .query_field(query)
                .map(|view| SimV2QueryResultV1::FieldTiles(Box::new(view))),
            SimV2QueryPayloadV1::GetOrganism(query) => self
                .query_organism(query)
                .map(|view| SimV2QueryResultV1::Organism(Box::new(view))),
            SimV2QueryPayloadV1::GetLineage(query) => self
                .query_lineage(query)
                .map(|view| SimV2QueryResultV1::Lineage(Box::new(view))),
            SimV2QueryPayloadV1::GetAnalytics(query) => self
                .query_analytics(query)
                .map(|view| SimV2QueryResultV1::Analytics(Box::new(view))),
            SimV2QueryPayloadV1::GetMilestones(query) => self
                .query_milestones(query)
                .map(|view| SimV2QueryResultV1::Milestones(Box::new(view))),
            SimV2QueryPayloadV1::GetBranches(query) => self
                .query_branches(query)
                .map(|view| SimV2QueryResultV1::Branches(Box::new(view))),
            SimV2QueryPayloadV1::GetTraceV2(query) => self
                .query_trace_v2(query)
                .map(|view| SimV2QueryResultV1::TraceV2(Box::new(view))),
        }
    }

    fn query_cell_vm(&self, query: &GetCellVmQueryV1) -> Result<CellVmViewV1, SimV2ErrorV1> {
        let cell_id = CellId::new(query.cell_id);
        let cell = self.sim.cells().get(cell_id).ok_or_else(|| {
            qerr(
                SimErrorCode::NotFound,
                false,
                format!("cell {} not found", query.cell_id),
            )
        })?;
        let genome = self.sim.genomes().get(cell.genome).ok_or_else(|| {
            qerr(
                SimErrorCode::Internal,
                false,
                "cell references a missing genome",
            )
        })?;
        let vm_state = self.sim.vm_state(cell_id).ok_or_else(|| {
            qerr(
                SimErrorCode::NotFound,
                false,
                format!("VM state for cell {} not found", query.cell_id),
            )
        })?;
        let gene_count_usize = genome.genes.len();
        if gene_count_usize > SIM_V2_QUERY_MAX_GENES {
            return Err(qerr(
                SimErrorCode::InvalidPayload,
                false,
                format!(
                    "cell genome has {gene_count_usize} genes, limit is {SIM_V2_QUERY_MAX_GENES}"
                ),
            ));
        }
        let gene_count = gene_count_usize as u16;
        let active_mask: Vec<bool> = (0..gene_count_usize)
            .map(|index| {
                vm_state
                    .epigenome
                    .active
                    .get(index)
                    .copied()
                    .unwrap_or(true)
            })
            .collect();
        let inputs = sense_inputs_for(
            self.sim.world(),
            cell,
            self.sim.tick(),
            self.sim.config().ruleset,
        );
        let mut gene_states = Vec::with_capacity(gene_count_usize);
        let mut promoter_reasons = Vec::with_capacity(gene_count_usize);
        for (index, gene) in genome.genes.iter().enumerate() {
            let active = active_mask.get(index).copied().unwrap_or(false);
            let satisfied = active
                && gene.promoter.is_satisfied(&inputs.channels, &|target| {
                    active_mask.get(target as usize).copied().unwrap_or(false)
                });
            let reason = if !active {
                SimV2PromoterReason::SilencedByEpigenome
            } else if gene.promoter.conditions.is_empty() {
                SimV2PromoterReason::NoConditions
            } else if satisfied {
                match gene.promoter.logic {
                    vitagene_genome::PromoterLogic::All => {
                        SimV2PromoterReason::AllConditionsSatisfied
                    }
                    vitagene_genome::PromoterLogic::Any => {
                        SimV2PromoterReason::AnyConditionSatisfied
                    }
                }
            } else {
                SimV2PromoterReason::ConditionsUnsatisfied
            };
            promoter_reasons.push(reason);
            let state = if !active {
                SimV2GeneState::Silenced
            } else if !satisfied {
                SimV2GeneState::PromoterFalse
            } else if vm_state.active_gene != NO_GENE && usize::from(vm_state.active_gene) == index
            {
                SimV2GeneState::Executing
            } else if vm_state.halted {
                SimV2GeneState::Halted
            } else {
                SimV2GeneState::NotReached
            };
            gene_states.push(state);
        }
        let epigenome_len = gene_count_usize.div_ceil(8);
        let mut epigenome = vec![0u8; epigenome_len];
        for (index, active) in active_mask.iter().enumerate() {
            if *active {
                epigenome[index / 8] |= 1u8 << (index % 8);
            }
        }
        let flags = (if vm_state.flags.eq { 1 } else { 0 })
            | (if vm_state.flags.lt { 2 } else { 0 })
            | (if vm_state.flags.gt { 4 } else { 0 });
        let active_gene = if vm_state.active_gene != NO_GENE
            && usize::from(vm_state.active_gene) < gene_count_usize
        {
            Some(vm_state.active_gene)
        } else {
            None
        };
        let registers = vm_state.registers.to_vec();
        let memory = vm_state.memory.to_vec();
        debug_assert_eq!(registers.len(), SIM_V2_QUERY_REGISTER_COUNT);
        debug_assert_eq!(memory.len(), SIM_V2_QUERY_MEMORY_BYTES);
        let view = CellVmViewV1 {
            snapshot: self.current_snapshot(),
            cell_id: query.cell_id,
            vm_tick: vm_state.tick,
            ip: vm_state.ip,
            active_gene,
            halted: vm_state.halted,
            // VmState does not retain the last tick's StopReason; None is the
            // honest availability value instead of inventing a reason.
            stop_reason: None::<SimV2StopReason>,
            flags,
            registers,
            memory,
            fuel_q16_16: vm_state.fuel.max(0) as u32,
            faults: vm_state.faults,
            last_fault: vm_state.last_fault.map(map_fault_kind),
            gene_count,
            gene_states,
            promoter_reasons,
            epigenome,
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid CellVmViewV1: {error}"),
            )
        })?;
        Ok(view)
    }

    /// Executes `GetField`.
    ///
    /// DTO tiles are always 64×64 values (`FIELD_TILE_WIDTH/HEIGHT`); a tile
    /// `(chunk_x, chunk_y)` maps to field cells
    /// `[chunk_x*64, chunk_x*64+64) × [chunk_y*64, chunk_y*64+64)` in row-major
    /// `(y, x)` order. Tiles outside the configured field grid are skipped
    /// (non-existent), and cells outside the grid inside a partial edge tile
    /// are encoded as zero padding. `field_id` is the stable `FieldChannel`
    /// index (`0..=6`); `layer` is `0` for base channels and `0..signal_channel_count`
    /// for the `Signal` channel (extra signal species). The full catalog is
    /// attached.
    fn query_field(&self, query: &GetFieldQueryV1) -> Result<FieldTilesResultV1, SimV2ErrorV1> {
        let field_id = query.range.field_id;
        let layer = query.range.layer;
        let is_signal = field_id == FieldChannel::Signal.index() as u16
            && usize::from(layer) < self.sim.world().signal_channel_count();
        let channel = if is_signal {
            FieldChannel::Signal
        } else {
            FieldChannel::ALL
                .into_iter()
                .find(|channel| channel.index() as u16 == field_id)
                .filter(|_| layer == 0)
                .ok_or_else(|| {
                    qerr(
                        SimErrorCode::NotFound,
                        false,
                        format!("field_id {field_id} layer {layer} not found"),
                    )
                })?
        };
        let catalog = build_field_catalog(&self.sim);
        let selected = catalog
            .iter()
            .find(|entry| entry.field_id == field_id && entry.layer == layer)
            .cloned()
            .ok_or_else(|| {
                qerr(
                    SimErrorCode::NotFound,
                    false,
                    format!("field_id {field_id} layer {layer} not found"),
                )
            })?;
        let after: Option<(i32, i32)> = match &query.page.cursor {
            Some(cursor) => {
                self.parse_cursor_header(cursor, FIELD_CURSOR_MAGIC, FIELD_CURSOR_LEN, "field")?;
                let stored_field_id = read_cursor_u16(cursor, 44)?;
                let stored_layer = read_cursor_u16(cursor, 46)?;
                let min_x = read_cursor_i32(cursor, 48)?;
                let min_y = read_cursor_i32(cursor, 52)?;
                let max_x = read_cursor_i32(cursor, 56)?;
                let max_y = read_cursor_i32(cursor, 60)?;
                if stored_field_id != field_id
                    || stored_layer != layer
                    || min_x != query.range.min_chunk_x
                    || min_y != query.range.min_chunk_y
                    || max_x != query.range.max_chunk_x
                    || max_y != query.range.max_chunk_y
                {
                    return Err(qerr(
                        SimErrorCode::InvalidPayload,
                        false,
                        "field cursor does not match the requested field range",
                    ));
                }
                let last_x = read_cursor_i32(cursor, 64)?;
                let last_y = read_cursor_i32(cursor, 68)?;
                Some((last_x, last_y))
            }
            None => None,
        };
        let width = i64::from(self.sim.world().width_cells());
        let height = i64::from(self.sim.world().height_cells());
        let tile_side = i64::from(vitagene_protocol::dto::FIELD_TILE_WIDTH as u32);
        let mut keys: Vec<(i32, i32)> = Vec::new();
        for chunk_x in i64::from(query.range.min_chunk_x)..=i64::from(query.range.max_chunk_x) {
            for chunk_y in i64::from(query.range.min_chunk_y)..=i64::from(query.range.max_chunk_y) {
                if chunk_x < 0 || chunk_y < 0 {
                    continue;
                }
                if chunk_x.saturating_mul(tile_side) >= width
                    || chunk_y.saturating_mul(tile_side) >= height
                {
                    continue;
                }
                let key = (chunk_x as i32, chunk_y as i32);
                if after.is_none_or(|last| key > last) {
                    keys.push(key);
                }
            }
        }
        if after.is_some() && keys.is_empty() {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                true,
                "field cursor does not reference a remaining tile",
            ));
        }
        let limit = (query.page.limit as usize).min(SIM_V2_QUERY_MAX_FIELD_TILES);
        let has_more = keys.len() > limit;
        if has_more {
            keys.truncate(limit);
        }
        let field_values = if channel == FieldChannel::Signal && layer > 0 {
            self.sim.world().fields().current_signal(layer as u8)
        } else {
            self.sim.world().fields().current(channel)
        };
        let width_usize = width as usize;
        let mut tiles = Vec::with_capacity(keys.len());
        for &(chunk_x, chunk_y) in &keys {
            let mut values = vec![0i32; vitagene_protocol::dto::FIELD_TILE_VALUES];
            let base_x = i64::from(chunk_x) * tile_side;
            let base_y = i64::from(chunk_y) * tile_side;
            for local_y in 0..vitagene_protocol::dto::FIELD_TILE_HEIGHT {
                let gy = base_y + local_y as i64;
                if gy < 0 || gy >= height {
                    continue;
                }
                for local_x in 0..vitagene_protocol::dto::FIELD_TILE_WIDTH {
                    let gx = base_x + local_x as i64;
                    if gx < 0 || gx >= width {
                        continue;
                    }
                    let source_index = gy as usize * width_usize + gx as usize;
                    if let Some(value) = field_values.get(source_index) {
                        values[local_y * vitagene_protocol::dto::FIELD_TILE_WIDTH + local_x] =
                            value.raw();
                    }
                }
            }
            tiles.push(FieldTileDataV1 {
                chunk_x,
                chunk_y,
                values_q16_16: values,
            });
        }
        let next_cursor = if has_more {
            let Some(last) = tiles.last() else {
                return Err(qerr(
                    SimErrorCode::Internal,
                    false,
                    "field page has more tiles but no last tile",
                ));
            };
            let mut cursor = self.cursor_prefix(FIELD_CURSOR_MAGIC);
            cursor.extend_from_slice(&field_id.to_le_bytes());
            cursor.extend_from_slice(&layer.to_le_bytes());
            cursor.extend_from_slice(&query.range.min_chunk_x.to_le_bytes());
            cursor.extend_from_slice(&query.range.min_chunk_y.to_le_bytes());
            cursor.extend_from_slice(&query.range.max_chunk_x.to_le_bytes());
            cursor.extend_from_slice(&query.range.max_chunk_y.to_le_bytes());
            cursor.extend_from_slice(&last.chunk_x.to_le_bytes());
            cursor.extend_from_slice(&last.chunk_y.to_le_bytes());
            Some(cursor)
        } else {
            None
        };
        let result = FieldTilesResultV1 {
            snapshot: self.current_snapshot(),
            field_id,
            layer,
            channel: selected.channel,
            units: selected.units.clone(),
            scale: selected.scale,
            derived: selected.derived,
            opacity_q16_16: selected.opacity_q16_16,
            range_min_q16_16: selected.range_min_q16_16,
            range_max_q16_16: selected.range_max_q16_16,
            tile_width: vitagene_protocol::dto::FIELD_TILE_WIDTH as u16,
            tile_height: vitagene_protocol::dto::FIELD_TILE_HEIGHT as u16,
            tiles,
            catalog,
            next_cursor,
        };
        result.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid FieldTilesResultV1: {error}"),
            )
        })?;
        Ok(result)
    }

    fn query_organism(&self, query: &GetOrganismQueryV1) -> Result<OrganismViewV1, SimV2ErrorV1> {
        let anchor = CellId::new(query.anchor_cell_id);
        if self.sim.cells().get(anchor).is_none() {
            return Err(qerr(
                SimErrorCode::NotFound,
                false,
                format!("cell {} not found", query.anchor_cell_id),
            ));
        }
        let cells_set: BTreeSet<u64> = self.sim.cells().ids().map(|id| id.raw()).collect();
        let mut adjacency: BTreeMap<u64, BTreeSet<u64>> =
            cells_set.iter().map(|&id| (id, BTreeSet::new())).collect();
        for (_, bond) in self.sim.bonds().iter() {
            let a = bond.cell_a.raw();
            let b = bond.cell_b.raw();
            if a != b && cells_set.contains(&a) && cells_set.contains(&b) {
                if let Some(neighbors) = adjacency.get_mut(&a) {
                    neighbors.insert(b);
                }
                if let Some(neighbors) = adjacency.get_mut(&b) {
                    neighbors.insert(a);
                }
            }
        }
        let mut visited: BTreeSet<u64> = BTreeSet::new();
        let mut queue: VecDeque<u64> = VecDeque::new();
        visited.insert(anchor.raw());
        queue.push_back(anchor.raw());
        while let Some(current) = queue.pop_front() {
            if let Some(neighbors) = adjacency.get(&current) {
                for &next in neighbors {
                    if visited.insert(next) {
                        queue.push_back(next);
                    }
                }
            }
        }
        let component: Vec<u64> = visited.into_iter().collect();
        let component_cell_count = u32::try_from(component.len()).unwrap_or(u32::MAX);
        let Some(&organism_id) = component.first() else {
            return Err(qerr(
                SimErrorCode::Internal,
                false,
                "connected component unexpectedly empty",
            ));
        };
        let after = match &query.page.cursor {
            Some(cursor) => {
                self.parse_cursor_header(
                    cursor,
                    ORGANISM_CURSOR_MAGIC,
                    ORGANISM_CURSOR_LEN,
                    "organism",
                )?;
                let stored_anchor = read_cursor_u64(cursor, 44)?;
                let stored_organism = read_cursor_u64(cursor, 52)?;
                let last_cell = read_cursor_u64(cursor, 60)?;
                if stored_anchor != query.anchor_cell_id || stored_organism != organism_id {
                    return Err(qerr(
                        SimErrorCode::StaleSnapshot,
                        true,
                        "organism cursor does not match the anchor or component",
                    ));
                }
                Some(last_cell)
            }
            None => None,
        };
        let mut ids: Vec<u64> = component
            .into_iter()
            .filter(|id| after.is_none_or(|last| *id > last))
            .collect();
        if after.is_some() && ids.is_empty() {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                true,
                "organism cursor does not reference a remaining cell",
            ));
        }
        let limit = (query.page.limit as usize).min(SIM_V2_QUERY_MAX_ORGANISM_CELLS);
        let has_more = ids.len() > limit;
        if has_more {
            ids.truncate(limit);
        }
        let next_cursor = if has_more {
            let Some(&last) = ids.last() else {
                return Err(qerr(
                    SimErrorCode::Internal,
                    false,
                    "organism page has more cells but no last cell",
                ));
            };
            let mut cursor = self.cursor_prefix(ORGANISM_CURSOR_MAGIC);
            cursor.extend_from_slice(&query.anchor_cell_id.to_le_bytes());
            cursor.extend_from_slice(&organism_id.to_le_bytes());
            cursor.extend_from_slice(&last.to_le_bytes());
            Some(cursor)
        } else {
            None
        };
        let view = OrganismViewV1 {
            snapshot: self.current_snapshot(),
            anchor_cell_id: query.anchor_cell_id,
            organism_id,
            component_cell_count,
            cell_ids: ids,
            next_cursor,
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid OrganismViewV1: {error}"),
            )
        })?;
        Ok(view)
    }

    fn query_lineage(&self, query: &GetLineageQueryV1) -> Result<LineageViewV1, SimV2ErrorV1> {
        let records: Vec<&MutationRecord> = {
            let mut records = self.sim.lineage().records_sorted();
            records.sort_by_key(|record| record.event_id.raw());
            records
        };
        let mut primary_by_genome: BTreeMap<GenomeId, u64> = BTreeMap::new();
        for record in &records {
            primary_by_genome
                .entry(record.genome_id)
                .or_insert(record.event_id.raw());
        }
        let mut mutation_counts: BTreeMap<u64, u32> = BTreeMap::new();
        let mut nodes: Vec<LineageNodeV1> = Vec::with_capacity(records.len());
        for record in &records {
            let event_id = record.event_id.raw();
            let Some(digest) = record
                .genome_digest
                .or_else(|| self.sim.genomes().get_digest(record.genome_id))
            else {
                continue;
            };
            let parent_lineage_id = record
                .parent_genome_ids
                .first()
                .and_then(|parent| primary_by_genome.get(parent).copied());
            let mutation_count = if record.is_origin() {
                0
            } else {
                parent_lineage_id
                    .and_then(|parent| mutation_counts.get(&parent).copied())
                    .unwrap_or(0)
                    .saturating_add(1)
            };
            mutation_counts.insert(event_id, mutation_count);
            nodes.push(LineageNodeV1 {
                lineage_id: event_id,
                parent_lineage_id,
                birth_tick: record.tick.get(),
                birth_depth: record.birth_depth,
                genome_digest: Digest::from_bytes(digest),
                mutation_count,
            });
        }
        nodes.sort_by_key(|node| node.lineage_id);

        struct PendingEvent {
            tick: u64,
            sort_key: (u8, u64, u64, u64),
            primary_lineage: u64,
            payload: LineageEventPayloadV1,
        }
        let mut pending_events: Vec<PendingEvent> = Vec::new();
        for record in &records {
            let event_id = record.event_id.raw();
            let Some(child_genome) = self.genome_ref(record.genome_id) else {
                continue;
            };
            if record.is_origin() {
                pending_events.push(PendingEvent {
                    tick: record.tick.get(),
                    sort_key: (0, event_id, record.cell_id.raw(), 0),
                    primary_lineage: event_id,
                    payload: LineageEventPayloadV1::Birth {
                        lineage_id: event_id,
                        cell_id: record.cell_id.raw(),
                        parent_lineage_id: None,
                        genome: child_genome,
                    },
                });
                continue;
            }
            if let Some(parent_genome_id) = record.parent_genome_ids.first()
                && let Some(parent_genome) = self.genome_ref(*parent_genome_id)
            {
                pending_events.push(PendingEvent {
                    tick: record.tick.get(),
                    sort_key: (3, event_id, record.cell_id.raw(), 0),
                    primary_lineage: event_id,
                    payload: LineageEventPayloadV1::Mutation {
                        lineage_id: event_id,
                        cell_id: record.cell_id.raw(),
                        from_genome: parent_genome,
                        to_genome: child_genome.clone(),
                    },
                });
            }
            for edge in record.hgt_edges() {
                let Some(donor_event) = primary_by_genome.get(&edge.parent_genome_id).copied()
                else {
                    continue;
                };
                pending_events.push(PendingEvent {
                    tick: record.tick.get(),
                    sort_key: (
                        4,
                        event_id,
                        edge.parent_genome_id.raw(),
                        record.cell_id.raw(),
                    ),
                    primary_lineage: event_id,
                    payload: LineageEventPayloadV1::HorizontalTransfer {
                        donor_lineage_id: donor_event,
                        recipient_lineage_id: event_id,
                        recipient_cell_id: record.cell_id.raw(),
                        genome: child_genome.clone(),
                    },
                });
            }
        }
        for observed in &self.observed_lineage_events {
            match *observed {
                ObservedLineageEvent::Division {
                    tick,
                    parent_cell_id,
                    child_cell_id,
                    parent_genome_id,
                    child_genome_id,
                } => {
                    let Some(parent_lineage) =
                        primary_by_genome.get(&GenomeId(parent_genome_id)).copied()
                    else {
                        continue;
                    };
                    let Some(child_lineage) =
                        primary_by_genome.get(&GenomeId(child_genome_id)).copied()
                    else {
                        continue;
                    };
                    let Some(genome) = self.genome_ref(GenomeId(child_genome_id)) else {
                        continue;
                    };
                    pending_events.push(PendingEvent {
                        tick,
                        sort_key: (1, parent_cell_id, child_cell_id, 0),
                        primary_lineage: child_lineage,
                        payload: LineageEventPayloadV1::Division {
                            parent_cell_id,
                            child_cell_id,
                            parent_lineage_id: parent_lineage,
                            child_lineage_id: child_lineage,
                            genome,
                        },
                    });
                }
                ObservedLineageEvent::Death {
                    tick,
                    cell_id,
                    genome_id,
                } => {
                    let Some(lineage_id) = primary_by_genome.get(&GenomeId(genome_id)).copied()
                    else {
                        continue;
                    };
                    pending_events.push(PendingEvent {
                        tick,
                        sort_key: (2, cell_id, tick, 0),
                        primary_lineage: lineage_id,
                        payload: LineageEventPayloadV1::Death {
                            lineage_id,
                            cell_id,
                        },
                    });
                }
            }
        }
        if let Some(start) = query.start_lineage_id {
            nodes.retain(|node| node.lineage_id >= start);
            pending_events.retain(|event| event.primary_lineage >= start);
        }
        pending_events.sort_by_key(|event| (event.tick, event.sort_key));
        let mut events: Vec<LineageEventV1> = pending_events
            .into_iter()
            .enumerate()
            .map(|(index, event)| LineageEventV1 {
                sequence: index as u64 + 1,
                tick: event.tick,
                payload: event.payload,
            })
            .collect();
        events.sort_by_key(|event| (event.tick, event.sequence));

        let (cursor_after_node, cursor_after_event) = match &query.page.cursor {
            Some(cursor) => {
                self.parse_cursor_header(
                    cursor,
                    LINEAGE_CURSOR_MAGIC,
                    LINEAGE_CURSOR_LEN,
                    "lineage",
                )?;
                let stored_start_present = read_cursor_bool(cursor, 44)?;
                let stored_start = read_cursor_u64(cursor, 45)?;
                let stored_include_events = read_cursor_bool(cursor, 53)?;
                let node_present = read_cursor_bool(cursor, 54)?;
                let stored_after_node = read_cursor_u64(cursor, 55)?;
                let event_present = read_cursor_bool(cursor, 63)?;
                let stored_after_tick = read_cursor_u64(cursor, 64)?;
                let stored_after_seq = read_cursor_u64(cursor, 72)?;
                let start_matches = match query.start_lineage_id {
                    Some(value) => stored_start_present && stored_start == value,
                    None => !stored_start_present,
                };
                if !start_matches || stored_include_events != query.include_events {
                    return Err(qerr(
                        SimErrorCode::InvalidPayload,
                        false,
                        "lineage cursor does not match the query filters",
                    ));
                }
                (
                    node_present.then_some(stored_after_node),
                    event_present.then_some((stored_after_tick, stored_after_seq)),
                )
            }
            None => (None, None),
        };
        if let Some(after_node) = cursor_after_node {
            nodes.retain(|node| node.lineage_id > after_node);
        }
        if let Some(after_event) = cursor_after_event {
            events.retain(|event| (event.tick, event.sequence) > after_event);
        }
        if cursor_after_node.is_some() && nodes.is_empty() && cursor_after_event.is_none() {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                true,
                "lineage cursor does not reference a remaining node",
            ));
        }
        let limit = (query.page.limit as usize).min(SIM_V2_QUERY_MAX_LINEAGE_NODES);
        let limit_events = (query.page.limit as usize).min(SIM_V2_QUERY_MAX_LINEAGE_EVENTS);
        let has_more_nodes = nodes.len() > limit;
        if has_more_nodes {
            nodes.truncate(limit);
        }
        if !query.include_events {
            events.clear();
        }
        let has_more_events = events.len() > limit_events;
        if has_more_events {
            events.truncate(limit_events);
        }
        let next_cursor = if has_more_nodes || has_more_events {
            let next_after_node = nodes
                .last()
                .map(|node| node.lineage_id)
                .or(cursor_after_node);
            let next_after_event = events
                .last()
                .map(|event| (event.tick, event.sequence))
                .or(cursor_after_event);
            let mut cursor = self.cursor_prefix(LINEAGE_CURSOR_MAGIC);
            match query.start_lineage_id {
                Some(value) => {
                    cursor.push(1);
                    cursor.extend_from_slice(&value.to_le_bytes());
                }
                None => {
                    cursor.push(0);
                    cursor.extend_from_slice(&0u64.to_le_bytes());
                }
            }
            cursor.push(u8::from(query.include_events));
            match next_after_node {
                Some(value) => {
                    cursor.push(1);
                    cursor.extend_from_slice(&value.to_le_bytes());
                }
                None => {
                    cursor.push(0);
                    cursor.extend_from_slice(&0u64.to_le_bytes());
                }
            }
            match next_after_event {
                Some((tick, sequence)) => {
                    cursor.push(1);
                    cursor.extend_from_slice(&tick.to_le_bytes());
                    cursor.extend_from_slice(&sequence.to_le_bytes());
                }
                None => {
                    cursor.push(0);
                    cursor.extend_from_slice(&0u64.to_le_bytes());
                    cursor.extend_from_slice(&0u64.to_le_bytes());
                }
            }
            Some(cursor)
        } else {
            None
        };
        let view = LineageViewV1 {
            snapshot: self.current_snapshot(),
            start_lineage_id: query.start_lineage_id,
            nodes,
            events,
            next_cursor,
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid LineageViewV1: {error}"),
            )
        })?;
        Ok(view)
    }

    fn query_analytics(
        &self,
        query: &GetAnalyticsQueryV1,
    ) -> Result<AnalyticsViewV1, SimV2ErrorV1> {
        let snapshot_tick = self.tick_u64();
        let mut rows: Vec<MetricRow> = self
            .sim
            .metrics()
            .iter()
            .copied()
            .filter(|row| {
                let tick = row.tick.get();
                tick >= query.from_tick && tick <= query.to_tick && tick <= snapshot_tick
            })
            .collect();
        rows.sort_by_key(|row| row.tick.get());
        let max_samples = (query.max_samples as usize).min(SIM_V2_QUERY_MAX_ANALYTICS_SAMPLES);
        let truncated = rows.len() > max_samples;
        if truncated {
            rows.truncate(max_samples);
        }
        let last_metrics = self.sim.last_metrics();
        let samples: Vec<AnalyticsSampleV1> = rows
            .iter()
            .map(|row| {
                let field_totals = match last_metrics {
                    Some(metrics) if metrics.tick.get() == row.tick.get() => metrics
                        .field_totals
                        .iter()
                        .take(vitagene_protocol::sim_v2_queries::SIM_V2_QUERY_MAX_ANALYTICS_FIELD_TOTALS)
                        .map(|total| AnalyticsFieldTotalV1 {
                            field_id: total.field_id,
                            total_q16_16: total.total.to_raw(),
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                AnalyticsSampleV1 {
                    tick: row.tick.get(),
                    cell_count: row.cell_count,
                    organism_count: row.organism_count,
                    unique_genomes: row.unique_genomes,
                    median_birth_depth_q16_16: row.median_birth_depth.map(Fx::to_raw),
                    median_birth_depth_x2: row.median_birth_depth_x2,
                    p95_birth_depth_q16_16: row.p95_birth_depth.map(Fx::to_raw),
                    max_birth_depth: row.max_birth_depth,
                    mean_energy_q16_16: row.mean_energy.map(Fx::to_raw),
                    median_energy_q16_16: row.median_energy.map(Fx::to_raw),
                    mean_age_ticks: row.mean_age,
                    diversity_q16_16: row.diversity.map(Fx::to_raw),
                    gini_simpson_q16_16: row.gini_simpson.map(Fx::to_raw),
                    shannon_entropy_q16_16: row.shannon_entropy.map(Fx::to_raw),
                    effective_genomes_q16_16: row.effective_genomes.map(Fx::to_raw),
                    largest_organism_size: row.largest_organism_size,
                    mean_organism_size_q16_16: row.mean_organism_size.map(Fx::to_raw),
                    field_totals,
                }
            })
            .collect();
        let view = AnalyticsViewV1 {
            snapshot: self.current_snapshot(),
            from_tick: query.from_tick,
            to_tick: query.to_tick,
            samples,
            truncated,
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid AnalyticsViewV1: {error}"),
            )
        })?;
        Ok(view)
    }

    fn query_milestones(
        &self,
        query: &GetMilestonesQueryV1,
    ) -> Result<MilestonesResultV1, SimV2ErrorV1> {
        let current_tick = self.tick_u64();
        let config = DetectorConfig::default();
        let mut detector = MilestoneDetector::new(config.clone());
        let mut dto_events: Vec<MilestoneEventV1> = Vec::new();
        let rows: Vec<MetricRow> = self
            .sim
            .metrics()
            .iter()
            .copied()
            .filter(|row| row.tick.get() <= current_tick)
            .collect();
        let mut last_population_tick: Option<u64> = None;
        for row in &rows {
            let tick = row.tick;
            for event in detector.observe_population(tick, row.cell_count) {
                dto_events.push(map_analytics_milestone_event(&event));
            }
            last_population_tick = Some(tick.get());
        }
        let live_cells = u32::try_from(self.sim.cells().len()).unwrap_or(u32::MAX);
        if last_population_tick != Some(current_tick) {
            for event in detector.observe_population(Tick(current_tick), live_cells) {
                dto_events.push(map_analytics_milestone_event(&event));
            }
        }

        // Generation high-water/threshold derivation from recorded metrics
        // plus the current live depth distribution at the snapshot tick.
        let current_depths: Vec<u32> = self
            .sim
            .cells()
            .iter()
            .map(|cell| cell.birth_depth)
            .collect();
        let current_depth_stats = depth_stats(&current_depths);
        type DepthObservation = (u64, u32, Option<(i32, u64, u32)>);
        let mut scheduled: Vec<DepthObservation> = rows
            .iter()
            .filter_map(|row| {
                let stats = match (row.median_birth_depth, row.median_birth_depth_x2) {
                    (Some(median), Some(x2)) => {
                        Some((median.to_raw(), x2, row.max_birth_depth.unwrap_or(0)))
                    }
                    _ => None,
                };
                (stats.is_some()).then_some((row.tick.get(), row.cell_count, stats))
            })
            .collect();
        if last_population_tick != Some(current_tick) {
            scheduled.push((current_tick, live_cells, current_depth_stats));
        }
        scheduled.sort_by_key(|(tick, _, _)| *tick);
        let step = config.generation_step;
        let cooldown_ticks = config.cooldown_ticks;
        let mut overall_high_water_q16: Option<i32> = None;
        let mut overall_high_water_x2: Option<u64> = None;
        let mut next_threshold: u32 = 0;
        let mut highest_emitted: u32 = 0;
        let mut last_generation_emit_tick: Option<u64> = None;
        let mut generation_emitted_count: u32 = 0;
        for (tick, population, stats) in scheduled {
            let Some((median_raw, median_x2, max_depth)) = stats else {
                continue;
            };
            overall_high_water_q16 =
                Some(overall_high_water_q16.map_or(median_raw, |value| value.max(median_raw)));
            overall_high_water_x2 =
                Some(overall_high_water_x2.map_or(median_x2, |value| value.max(median_x2)));
            if step == 0 {
                continue;
            }
            if next_threshold == 0 {
                next_threshold = step;
            }
            let mut tier = next_threshold;
            let mut highest: Option<u32> = None;
            loop {
                if median_x2 < u64::from(tier).saturating_mul(2) {
                    break;
                }
                highest = Some(tier);
                match tier.checked_add(step) {
                    Some(value) => tier = value,
                    None => {
                        tier = u32::MAX;
                        break;
                    }
                }
            }
            next_threshold = tier;
            if let Some(threshold) = highest {
                let cooldown_ok = last_generation_emit_tick
                    .is_none_or(|last| tick.saturating_sub(last) >= cooldown_ticks);
                if cooldown_ok {
                    dto_events.push(MilestoneEventV1 {
                        sequence: 0,
                        tick,
                        reasons: vec![MilestoneReasonV1::GenerationThreshold {
                            threshold,
                            median_birth_depth_q16_16: median_raw,
                            lineage_id: None,
                        }],
                        metrics: MilestoneMetricsV1 {
                            population,
                            baseline_population: None,
                            median_birth_depth_q16_16: Some(median_raw),
                            median_birth_depth_x2: Some(median_x2),
                            max_birth_depth: Some(max_depth),
                            generation_threshold: Some(threshold),
                            organism_id: None,
                            organism_cell_count: None,
                            lineage_id: None,
                            lineage_distance_q16_16: None,
                            living_descendants: None,
                            vertical_transmissions: None,
                        },
                    });
                    last_generation_emit_tick = Some(tick);
                    highest_emitted = highest_emitted.max(threshold);
                    generation_emitted_count = generation_emitted_count.saturating_add(1);
                }
            }
        }
        dto_events.sort_by_key(|event| {
            (
                event.tick,
                event
                    .reasons
                    .iter()
                    .map(|reason| reason.category().as_u16())
                    .min()
                    .unwrap_or(0),
            )
        });
        for (index, event) in dto_events.iter_mut().enumerate() {
            event.sequence = index as u64 + 1;
        }
        dto_events.sort_by_key(|event| (event.tick, event.sequence));

        let after = match &query.page.cursor {
            Some(cursor) => {
                self.parse_cursor_header(
                    cursor,
                    MILESTONES_CURSOR_MAGIC,
                    MILESTONES_CURSOR_LEN,
                    "milestones",
                )?;
                let last_tick = read_cursor_u64(cursor, 44)?;
                let last_sequence = read_cursor_u64(cursor, 52)?;
                Some((last_tick, last_sequence))
            }
            None => None,
        };
        if let Some(after_key) = after {
            dto_events.retain(|event| (event.tick, event.sequence) > after_key);
            if dto_events.is_empty() {
                return Err(qerr(
                    SimErrorCode::StaleSnapshot,
                    true,
                    "milestones cursor does not reference a remaining event",
                ));
            }
        }
        let limit = (query.page.limit as usize).min(SIM_V2_QUERY_MAX_MILESTONE_EVENTS);
        let has_more = dto_events.len() > limit;
        if has_more {
            dto_events.truncate(limit);
        }
        let next_cursor = if has_more {
            let Some(last) = dto_events.last() else {
                return Err(qerr(
                    SimErrorCode::Internal,
                    false,
                    "milestones page has more events but no last event",
                ));
            };
            let mut cursor = self.cursor_prefix(MILESTONES_CURSOR_MAGIC);
            cursor.extend_from_slice(&last.tick.to_le_bytes());
            cursor.extend_from_slice(&last.sequence.to_le_bytes());
            Some(cursor)
        } else {
            None
        };

        let detector_state = if query.include_detector_state {
            let config_step = config.generation_step;
            let mut per_lineage_depths: BTreeMap<u64, Vec<u32>> = BTreeMap::new();
            for cell in self.sim.cells().iter() {
                if let Some(record) = self.sim.lineage().record(cell.genome) {
                    per_lineage_depths
                        .entry(record.lineage_id.raw())
                        .or_default()
                        .push(cell.birth_depth);
                }
            }
            let mut per_lineage_high_water = Vec::new();
            let mut per_lineage_next_threshold = Vec::new();
            for (lineage_id, depths) in per_lineage_depths {
                let Some((median_q16, median_x2, _)) = depth_stats(&depths) else {
                    continue;
                };
                per_lineage_high_water.push(LineageHighWaterV1 {
                    lineage_id,
                    high_water_q16_16: median_q16,
                });
                per_lineage_next_threshold.push(LineageThresholdV1 {
                    lineage_id,
                    threshold: next_generation_threshold(
                        Some(median_x2),
                        Some(median_q16),
                        config_step,
                    ),
                });
            }
            let generation = GenerationDetectorStateV1 {
                overall_high_water_q16_16: overall_high_water_q16,
                overall_high_water_x2,
                per_lineage_high_water,
                next_generation_threshold: if overall_high_water_x2.is_none()
                    && overall_high_water_q16.is_none()
                {
                    0
                } else {
                    next_generation_threshold(
                        overall_high_water_x2,
                        overall_high_water_q16,
                        config_step,
                    )
                },
                highest_threshold_emitted: highest_emitted,
                per_lineage_next_threshold,
                per_lineage_highest_threshold_emitted: Vec::new(),
            };
            let analytics_state = detector.state();
            let mut cooldowns = analytics_state.cooldowns.last_emitted.clone();
            let mut emitted_counts = analytics_state.emitted_counts.clone();
            if generation_emitted_count > 0 {
                let count = emitted_counts
                    .entry(MilestoneCategory::Generation)
                    .or_insert(0);
                *count = count.saturating_add(generation_emitted_count);
                if let Some(tick) = last_generation_emit_tick {
                    cooldowns.insert(MilestoneCategory::Generation, Tick(tick));
                }
            }
            Some(detector_state_to_dto(
                analytics_state,
                generation,
                &cooldowns,
                &emitted_counts,
            ))
        } else {
            None
        };
        let result = MilestonesResultV1 {
            snapshot: self.current_snapshot(),
            events: dto_events,
            detector_state,
            next_cursor,
        };
        result.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid MilestonesResultV1: {error}"),
            )
        })?;
        Ok(result)
    }

    fn query_branches(&self, query: &GetBranchesQueryV1) -> Result<BranchesViewV1, SimV2ErrorV1> {
        let world_config = crate::snapshot_v2::world_config_to_v2(self.sim.config(), self.world_id)
            .map_err(|error| {
                qerr(
                    SimErrorCode::Internal,
                    false,
                    format!("world config mapping failed: {error}"),
                )
            })?;
        let tick_rate_hz = u16::try_from(world_config.cadence.base_hz).map_err(|_| {
            qerr(
                SimErrorCode::InvalidState,
                false,
                "world tick rate does not fit the query DTO u16 field",
            )
        })?;
        let chunk_size = u16::try_from(world_config.geometry.chunk_size).map_err(|_| {
            qerr(
                SimErrorCode::InvalidState,
                false,
                "world chunk size does not fit the query DTO u16 field",
            )
        })?;
        let world = WorldMetadataViewV1 {
            world_id: self.world_id,
            seed: self.sim.config().seed,
            tick_rate_hz,
            chunk_size,
            width_chunks: self.sim.world().chunks_x(),
            height_chunks: self.sim.world().chunks_y(),
            topology: if world_config.geometry.boundary_toroidal {
                SimV2Topology::Toroidal
            } else {
                SimV2Topology::Bounded
            },
            scenario_id: HOST_SCENARIO_ID.to_owned(),
            isa_version: world_config.isa_version,
            ruleset_version: world_config.ruleset_version,
            ruleset_hash: world_config.ruleset_hash,
            determinism_profile: world_config.determinism_profile.clone(),
        };
        let mut branch_map: BTreeMap<[u8; 16], BranchSummaryV1> = BTreeMap::new();
        if let Some(persistence) = &self.persistence {
            let rows = persistence.repo.list_branches().map_err(|error| {
                qerr(
                    SimErrorCode::PersistenceFailure,
                    false,
                    format!("failed to list branches: {error}"),
                )
            })?;
            for row in rows {
                if row.world_id != self.world_id {
                    continue;
                }
                branch_map.insert(
                    *row.id.as_bytes(),
                    BranchSummaryV1 {
                        branch_id: row.id,
                        branch_name: row.name,
                        parent_branch_id: None,
                        fork_checkpoint_id: row.fork_checkpoint,
                        head_checkpoint_id: row.head_checkpoint,
                        is_current: row.id == self.branch_id,
                    },
                );
            }
        }
        let current_key = *self.branch_id.as_bytes();
        branch_map
            .entry(current_key)
            .or_insert_with(|| BranchSummaryV1 {
                branch_id: self.branch_id,
                branch_name: if self.branch_id == HOST_BRANCH_ID {
                    "main".to_owned()
                } else {
                    format!("branch-{}", hex_prefix(self.branch_id.as_bytes(), 16))
                },
                parent_branch_id: None,
                fork_checkpoint_id: None,
                head_checkpoint_id: None,
                is_current: true,
            });
        let after = match &query.page.cursor {
            Some(cursor) => {
                self.parse_cursor_header(
                    cursor,
                    BRANCHES_CURSOR_MAGIC,
                    BRANCHES_CURSOR_LEN,
                    "branches",
                )?;
                let slice = cursor
                    .get(44..60)
                    .ok_or_else(|| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
                let stored: [u8; 16] = slice
                    .try_into()
                    .map_err(|_| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
                Some(stored)
            }
            None => None,
        };
        let mut branches: Vec<BranchSummaryV1> = branch_map
            .into_iter()
            .filter(|(key, _)| after.is_none_or(|last| *key > last))
            .map(|(_, entry)| entry)
            .collect();
        if after.is_some() && branches.is_empty() {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                true,
                "branches cursor does not reference a remaining branch",
            ));
        }
        let limit = (query.page.limit as usize).min(SIM_V2_QUERY_MAX_BRANCHES);
        let has_more = branches.len() > limit;
        if has_more {
            branches.truncate(limit);
        }
        let next_cursor = if has_more {
            let Some(last) = branches.last() else {
                return Err(qerr(
                    SimErrorCode::Internal,
                    false,
                    "branches page has more entries but no last entry",
                ));
            };
            let mut cursor = self.cursor_prefix(BRANCHES_CURSOR_MAGIC);
            cursor.extend_from_slice(last.branch_id.as_bytes());
            Some(cursor)
        } else {
            None
        };
        let view = BranchesViewV1 {
            snapshot: self.current_snapshot(),
            world,
            current_branch_id: self.branch_id,
            branches,
            next_cursor,
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid BranchesViewV1: {error}"),
            )
        })?;
        Ok(view)
    }

    fn query_trace_v2(&self, query: &GetTraceV2QueryV1) -> Result<TracePageV2, SimV2ErrorV1> {
        let Some(subscription) = self
            .trace_subscriptions
            .get(&query.subscription_id.as_u64())
        else {
            return Err(qerr(
                SimErrorCode::NotFound,
                false,
                "unknown trace subscription",
            ));
        };
        let after_sequence = match &query.page.cursor {
            Some(cursor) => {
                self.parse_cursor_header(
                    cursor,
                    TRACE_V2_CURSOR_MAGIC,
                    TRACE_V2_CURSOR_LEN,
                    "trace-v2",
                )?;
                let stored_subscription = read_cursor_u64(cursor, 44)?;
                let stored_after = read_cursor_u64(cursor, 52)?;
                if stored_subscription != query.subscription_id.as_u64() {
                    return Err(qerr(
                        SimErrorCode::StaleSnapshot,
                        true,
                        "trace-v2 cursor does not match the subscription",
                    ));
                }
                stored_after
            }
            None => 0,
        };
        let limit =
            (query.page.limit as usize).min(vitagene_protocol::sim::SIM_MAX_PAGE_LIMIT as usize);
        let mut iter = subscription
            .v2_ring
            .iter()
            .filter(|entry| entry.sequence > after_sequence);
        let mut entries = Vec::new();
        for entry in iter.by_ref().take(limit) {
            entries.push(entry.clone());
        }
        let has_more = iter.next().is_some();
        let next_cursor = if has_more {
            entries.last().map(|last| {
                let mut cursor = self.cursor_prefix(TRACE_V2_CURSOR_MAGIC);
                cursor.extend_from_slice(&query.subscription_id.as_u64().to_le_bytes());
                cursor.extend_from_slice(&last.sequence.to_le_bytes());
                cursor
            })
        } else {
            None
        };
        let page = TracePageV2 {
            subscription_id: query.subscription_id,
            world_epoch: self.world_epoch,
            branch_id: self.branch_id,
            capacity: subscription.capacity,
            dropped_count: subscription.dropped_count,
            entries,
            next_cursor,
        };
        page.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid TracePageV2: {error}"),
            )
        })?;
        Ok(page)
    }
}

impl SimHost {
    /// Sends a v2.1 read-only query request and waits for the correlated reply.
    pub fn request_v2_query(
        &self,
        request: SimV2QueryRequest,
    ) -> Result<vitagene_protocol::sim_v2_queries::SimV2QueryReply, SimErrorV1> {
        let Some(tx) = self.tx.as_ref() else {
            return Err(super::super::host::protocol_error(
                SimErrorCode::Internal,
                false,
                "scheduler host is shut down",
            ));
        };
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        tx.send(super::super::host::HostMessage::RequestV2Query {
            request: Box::new(request),
            reply: reply_tx,
        })
        .map_err(|_| {
            super::super::host::protocol_error(
                SimErrorCode::Internal,
                false,
                "scheduler host worker is not running",
            )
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
