//! Protocol v2.4 cell-lineage explorer backend (VIT-254..257).
//!
//! All queries read one committed snapshot and its observational host data.
//! Nothing here mutates the simulation, RNG streams, command journal, pause
//! state or `state_hash`.

use super::*;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use vitagene_core::{CellId, GenomeId};
use vitagene_genome::{CompareOp, Condition, ConditionSource, Genome, ISA_VERSION, PromoterLogic};
use vitagene_genome_lab::compare::{
    self as genome_compare, AlignmentBasis, ConstantDiffKind as LabConstantKind,
    GeneDiffKind as LabGeneKind, InstructionChangeKind as LabWordKind,
};
use vitagene_lineage::MutationKind as LineageMutationKind;
use vitagene_protocol::career::CareerCounters;
use vitagene_protocol::sim_v2_queries::{
    CompareLineageGenomesQueryV1, EvaluateLineagePromotersQueryV1, GetLineageHeadQueryV1,
    GetLineageJournalQueryV1, GetLineageMapQueryV1, GetLineageRelationshipQueryV1,
    LineageAlignmentBasisV1, LineageBranchFateV1, LineageBranchV1, LineageCommonAncestorV1,
    LineageCompareOpV1, LineageCompareProvenanceV1, LineageCompletenessV1,
    LineageConditionSourceKindV1, LineageConstantDiffKindV1, LineageConstantDiffV1,
    LineageCountKindV1, LineageCountV1, LineageDeathCauseV1, LineageEnergyDivisionV1,
    LineageEnergySampleV1, LineageEnergySeriesV1, LineageEventKindV1, LineageFamilySummaryV1,
    LineageGeneComparisonV1, LineageGeneDiffKindV1, LineageGenomeChangeSummaryV1,
    LineageGenomeComparisonViewV1, LineageGenomeDescriptorV1, LineageGenomeSideV1,
    LineageHeadViewV1, LineageInputOriginV1, LineageInstructionDiffV1, LineageJournalEventV1,
    LineageJournalViewV1, LineageLifeStatusV1, LineageMapNodeV1, LineageMapViewV1,
    LineageMutatorLocusV1, LineageNoncodingDiffV1, LineageNoticeV1, LineageOriginKindV1,
    LineagePassportV1, LineageProgramChangeKindV1, LineageProgramChangeV1,
    LineagePromoterConditionEvaluationV1, LineagePromoterConditionV1,
    LineagePromoterEvaluationViewV1, LineagePromoterInputV1, LineagePromoterLogicV1,
    LineagePromoterOutcomeV1, LineagePromoterTargetResultV1, LineagePromoterV1,
    LineageRelationKindV1, LineageRelationV1, LineageRelationshipKindV1, LineageRelationshipViewV1,
    LineageTruthV1, LineageUnavailableReasonV1, LineageWordDiffKindV1, SIM_V2_LINEAGE_MAX_BRANCHES,
    SIM_V2_LINEAGE_MAX_COMMON_ANCESTORS, SIM_V2_LINEAGE_MAX_COMPARE_ROWS,
    SIM_V2_LINEAGE_MAX_DIVISIONS, SIM_V2_LINEAGE_MAX_ENERGY_SAMPLES, SIM_V2_LINEAGE_MAX_EVENTS,
    SIM_V2_LINEAGE_MAX_FOCUS_EVENTS, SIM_V2_LINEAGE_MAX_RELATIONS, SIM_V2_LINEAGE_MAX_TEXT_BYTES,
};

use crate::capture::CapturedGeneTransfer;
use crate::sim::Simulation;

/// Observational energy sampling cadence in base ticks. Samples are recorded
/// at the observation start (baseline) and then every 60 ticks of the current
/// host observation session. This is host-local observation only.
pub(crate) const LINEAGE_ENERGY_SAMPLE_INTERVAL_TICKS: u32 = 60;
/// Bounded energy history per cell. Matches the protocol wire cap.
pub(crate) const LINEAGE_ENERGY_CAPACITY_PER_CELL: usize = SIM_V2_LINEAGE_MAX_ENERGY_SAMPLES;
/// Bounded energy history across all cells of one host session.
pub(crate) const LINEAGE_ENERGY_GLOBAL_CAPACITY: usize = 65_536;
/// Bounded number of cells whose energy/division history is retained in one
/// host session (oldest tracked cell entries are evicted first).
pub(crate) const LINEAGE_ENERGY_MAX_TRACKED_CELLS: usize = 16_384;
/// Bounded division markers across all cells of one host session.
pub(crate) const LINEAGE_DIVISIONS_GLOBAL_CAPACITY: usize = 65_536;
/// Bounded set of evicted cell ids remembered for honest eviction gaps.
pub(crate) const LINEAGE_EVICTED_CELL_IDS_CAPACITY: usize = 65_536;
/// Internal traversal cap: beyond this many visited cells/events a query stops
/// with an explicit `WorkLimitReached` gap instead of blocking a tick.
pub(crate) const LINEAGE_TRAVERSAL_WORK_LIMIT: usize = 4096;

const MAP_CURSOR_MAGIC: &[u8; 4] = b"VG2T";
const MAP_CURSOR_LEN: usize = 44 + 8 + 1 + 8 + 4 + 4 + 8;
const JOURNAL_CURSOR_MAGIC: &[u8; 4] = b"VG2J";
const JOURNAL_CURSOR_LEN: usize = 44 + 8 + 4 + 8 + 8;
const COMPARE_CURSOR_MAGIC: &[u8; 4] = b"VG2C";
const COMPARE_CURSOR_LEN: usize = 44 + 4 + 32 + 4 + 32 + 1 + 8 + 1 + 8 + 4 + 4;

/// One observed horizontal transfer/crossover captured by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ObservedLineageTransfer {
    pub tick: u64,
    pub recipient_cell_id: u64,
    pub donor_cell_id: u64,
    pub recipient_genome_id: u64,
    pub donor_genome_id: u64,
    pub child_genome_id: u64,
    pub crossover: bool,
}

#[derive(Debug, Clone)]
struct CellEnergyHistory {
    samples: VecDeque<LineageEnergySampleV1>,
    divisions: VecDeque<LineageEnergyDivisionV1>,
    evicted_samples: u64,
    evicted_divisions: u64,
}

/// Host-local observational lineage/energy state. Never enters authoritative
/// simulation state or `state_hash`.
#[derive(Default)]
pub(crate) struct LineageObservations {
    session_start_tick: u64,
    segment: u32,
    last_sampled_tick: u64,
    global_samples: usize,
    global_divisions: usize,
    observed_events_evicted: u64,
    transfers: Vec<ObservedLineageTransfer>,
    transfers_evicted: u64,
    energy: BTreeMap<u64, CellEnergyHistory>,
    energy_queue: VecDeque<(u64, u64)>,
    energy_cells: VecDeque<u64>,
    division_queue: VecDeque<(u64, u64, Option<u64>)>,
    evicted_energy_cells: BTreeSet<u64>,
}

fn live_measurements(sim: &Simulation) -> Vec<(u64, i32, Option<i32>)> {
    sim.cells()
        .iter()
        .filter(|cell| cell.is_alive())
        .map(|cell| {
            let energy = (i64::from(cell.energy_raw.max(0)) * 256)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            (cell.id.raw(), energy, Some(cell.b_raw))
        })
        .collect()
}

impl LineageObservations {
    pub(crate) fn start_new(tick: u64, sim: &Simulation) -> Self {
        let mut state = Self {
            session_start_tick: tick,
            last_sampled_tick: tick,
            ..Self::default()
        };
        state.sample_at(tick, &live_measurements(sim));
        state
    }

    pub(crate) fn start_restored(&mut self, tick: u64, sim: &Simulation) {
        self.session_start_tick = tick;
        self.segment = self.segment.saturating_add(1);
        self.last_sampled_tick = tick;
        self.global_samples = 0;
        self.global_divisions = 0;
        self.observed_events_evicted = 0;
        self.transfers.clear();
        self.transfers_evicted = 0;
        self.energy.clear();
        self.energy_queue.clear();
        self.energy_cells.clear();
        self.division_queue.clear();
        self.evicted_energy_cells.clear();
        self.sample_at(tick, &live_measurements(sim));
    }

    fn ensure_energy_entry(&mut self, cell_id: u64) {
        if self.energy.contains_key(&cell_id) {
            return;
        }
        self.energy.insert(
            cell_id,
            CellEnergyHistory {
                samples: VecDeque::new(),
                divisions: VecDeque::new(),
                evicted_samples: 0,
                evicted_divisions: 0,
            },
        );
        self.energy_cells.push_back(cell_id);
        self.evicted_energy_cells.remove(&cell_id);
        while self.energy.len() > LINEAGE_ENERGY_MAX_TRACKED_CELLS {
            let Some(oldest) = self.energy_cells.pop_front() else {
                break;
            };
            let Some(entry) = self.energy.remove(&oldest) else {
                continue;
            };
            self.global_samples = self.global_samples.saturating_sub(entry.samples.len());
            self.global_divisions = self.global_divisions.saturating_sub(entry.divisions.len());
            self.evicted_energy_cells.insert(oldest);
            while self.evicted_energy_cells.len() > LINEAGE_EVICTED_CELL_IDS_CAPACITY {
                if let Some(first) = self.evicted_energy_cells.first().copied() {
                    self.evicted_energy_cells.remove(&first);
                } else {
                    break;
                }
            }
        }
    }

    pub(crate) fn record_observed_events_evicted(&mut self, count: u64) {
        self.observed_events_evicted = self.observed_events_evicted.saturating_add(count);
    }

    pub(crate) fn record_gene_transfer(&mut self, transfer: &CapturedGeneTransfer) {
        let previous_len = self.transfers.len();
        if previous_len >= MAX_OBSERVED_LINEAGE_EVENTS {
            let excess = previous_len + 1 - MAX_OBSERVED_LINEAGE_EVENTS;
            self.transfers.drain(..excess);
            self.transfers_evicted = self.transfers_evicted.saturating_add(excess as u64);
        }
        self.transfers.push(ObservedLineageTransfer {
            tick: transfer.tick,
            recipient_cell_id: transfer.recipient_cell.raw(),
            donor_cell_id: transfer.donor_cell.raw(),
            recipient_genome_id: transfer.recipient_genome.raw(),
            donor_genome_id: transfer.donor_genome.raw(),
            child_genome_id: transfer.child_genome.raw(),
            crossover: transfer.crossover,
        });
    }

    pub(crate) fn record_tick(
        &mut self,
        tick: u64,
        divisions: &[(u64, u64, u64, Option<GenomeRefV1>)],
        live: &[(u64, i32, Option<i32>)],
    ) {
        for (parent_cell_id, child_cell_id, division_tick, child_genome) in divisions {
            self.ensure_energy_entry(*parent_cell_id);
            let Some(entry) = self.energy.get_mut(parent_cell_id) else {
                continue;
            };
            if !entry
                .divisions
                .iter()
                .any(|d| d.tick == *division_tick && d.child_cell_id == Some(*child_cell_id))
            {
                entry.divisions.push_back(LineageEnergyDivisionV1 {
                    tick: *division_tick,
                    child_cell_id: Some(*child_cell_id),
                    child_genome: child_genome.clone(),
                });
                self.division_queue.push_back((
                    *parent_cell_id,
                    *division_tick,
                    Some(*child_cell_id),
                ));
                self.global_divisions = self.global_divisions.saturating_add(1);
                while entry.divisions.len() > SIM_V2_LINEAGE_MAX_DIVISIONS {
                    if let Some(removed) = entry.divisions.pop_front() {
                        entry.evicted_divisions = entry.evicted_divisions.saturating_add(1);
                        self.global_divisions = self.global_divisions.saturating_sub(1);
                        let _ = removed;
                    }
                }
                while self.global_divisions > LINEAGE_DIVISIONS_GLOBAL_CAPACITY {
                    let Some((old_cell, old_tick, old_child)) = self.division_queue.pop_front()
                    else {
                        break;
                    };
                    if let Some(old_entry) = self.energy.get_mut(&old_cell)
                        && let Some(pos) = old_entry
                            .divisions
                            .iter()
                            .position(|d| d.tick == old_tick && d.child_cell_id == old_child)
                    {
                        old_entry.divisions.remove(pos);
                        old_entry.evicted_divisions = old_entry.evicted_divisions.saturating_add(1);
                        self.global_divisions = self.global_divisions.saturating_sub(1);
                    }
                }
            }
        }
        if tick > self.last_sampled_tick
            && tick.saturating_sub(self.last_sampled_tick)
                >= u64::from(LINEAGE_ENERGY_SAMPLE_INTERVAL_TICKS)
        {
            self.last_sampled_tick = tick;
            self.sample_at(tick, live);
        }
    }

    fn sample_at(&mut self, tick: u64, live: &[(u64, i32, Option<i32>)]) {
        for (cell_id, energy, biomass) in live {
            self.push_sample(*cell_id, tick, *energy, *biomass);
        }
    }

    fn push_sample(&mut self, cell_id: u64, tick: u64, energy: i32, biomass: Option<i32>) {
        let segment = self.segment;
        self.ensure_energy_entry(cell_id);
        let Some(entry) = self.energy.get_mut(&cell_id) else {
            return;
        };
        if let Some(last) = entry.samples.back()
            && last.tick >= tick
        {
            return;
        }
        entry.samples.push_back(LineageEnergySampleV1 {
            tick,
            energy_q16_16: energy,
            biomass_q16_16: biomass,
            segment,
        });
        self.energy_queue.push_back((cell_id, tick));
        self.global_samples = self.global_samples.saturating_add(1);
        while entry.samples.len() > LINEAGE_ENERGY_CAPACITY_PER_CELL {
            entry.samples.pop_front();
            entry.evicted_samples = entry.evicted_samples.saturating_add(1);
            self.global_samples = self.global_samples.saturating_sub(1);
        }
        while self.global_samples > LINEAGE_ENERGY_GLOBAL_CAPACITY {
            let Some((old_cell, old_tick)) = self.energy_queue.pop_front() else {
                break;
            };
            if let Some(old_entry) = self.energy.get_mut(&old_cell)
                && old_entry
                    .samples
                    .front()
                    .is_some_and(|s| s.tick == old_tick)
            {
                old_entry.samples.pop_front();
                old_entry.evicted_samples = old_entry.evicted_samples.saturating_add(1);
                self.global_samples = self.global_samples.saturating_sub(1);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LineageCacheKey {
    world_epoch: u64,
    branch_id: vitagene_protocol::BranchId,
    tick: u64,
    revision: u64,
    observed_len: usize,
    observed_evicted: u64,
    transfers_len: usize,
    transfers_evicted: u64,
}

pub(crate) struct LineageIndexCache {
    key: LineageCacheKey,
    index: Arc<LineageIndex>,
}

// ---------------------------------------------------------------------------
// Derived read-only lineage index
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct CaptureDivisionInfo {
    parent_cell_id: u64,
    parent_genome_id: u64,
    child_genome_id: u64,
}

#[derive(Debug, Clone)]
struct ExtraSource {
    kind: LineageRelationKindV1,
    from_cell_id: Option<u64>,
    from_genome: Option<GenomeRefV1>,
    from_lineage_id: Option<u64>,
    confirmed: bool,
    gaps: BTreeSet<LineageUnavailableReasonV1>,
}

#[derive(Debug, Clone)]
struct IndexedEvent {
    preferred_id: Option<u64>,
    event_id: u64,
    tick: u64,
    sequence: u32,
    kind: LineageEventKindV1,
    cell_id: u64,
    related_cell_id: Option<u64>,
    donor_genome: Option<GenomeRefV1>,
    genome_before: Option<GenomeRefV1>,
    genome_after: Option<GenomeRefV1>,
    change: Option<LineageProgramChangeV1>,
    branch_id: Option<u64>,
    gaps: BTreeSet<LineageUnavailableReasonV1>,
    is_birth: bool,
    extra_sources: Vec<ExtraSource>,
}

#[derive(Debug, Clone)]
struct IndexedCell {
    id: u64,
    details_available: bool,
    career_present: bool,
    alive_now: bool,
    genome: Option<GenomeRefV1>,
    birth_genome: Option<GenomeRefV1>,
    birth_tick: Option<u64>,
    observed_from: Option<u64>,
    death_tick: Option<u64>,
    death_cause: Option<LineageDeathCauseV1>,
    birth_depth: Option<u32>,
    parent_cell_id: Option<u64>,
    parent_genome_at_division: Option<GenomeRefV1>,
    origin: LineageOriginKindV1,
    origin_confirmed: bool,
    origin_event_id: Option<u64>,
    lineage_id: Option<u64>,
    branch_id: Option<u64>,
    gaps: BTreeSet<LineageUnavailableReasonV1>,
    counters: CareerCounters,
    energy_q16_16: Option<i32>,
    biomass_q16_16: Option<i32>,
    observed_genome_change: bool,
}

#[derive(Debug, Clone)]
struct RawRelation {
    tick: Option<u64>,
    event_id: u64,
    slot: u8,
    kind: LineageRelationKindV1,
    from_cell_id: Option<u64>,
    from_genome: Option<GenomeRefV1>,
    from_lineage_id: Option<u64>,
    to_cell_id: u64,
    genome: Option<GenomeRefV1>,
    confirmed: bool,
    gaps: Vec<LineageUnavailableReasonV1>,
}

pub(super) struct LineageIndex {
    cells: BTreeMap<u64, IndexedCell>,
    events: Vec<IndexedEvent>,
    relations: Vec<LineageRelationV1>,
    children: BTreeMap<u64, BTreeSet<u64>>,
    parents: BTreeMap<u64, u64>,
    branches: BTreeMap<u64, BTreeSet<u64>>,
    careers_evicted: u64,
    any_partial_career: bool,
    max_partial_observed_from: Option<u64>,
    observed_events_evicted: u64,
    transfers_evicted: u64,
    observation_start_tick: u64,
}

fn map_death_cause(code: u8) -> LineageDeathCauseV1 {
    match code {
        1 => LineageDeathCauseV1::MaintenanceUnpaid,
        2 => LineageDeathCauseV1::MembraneRuptured,
        3 => LineageDeathCauseV1::DamageLimitExceeded,
        4 => LineageDeathCauseV1::BiomassCollapsed,
        5 => LineageDeathCauseV1::Environmental,
        6 => LineageDeathCauseV1::ToxinDamage,
        7 => LineageDeathCauseV1::UserCommand,
        _ => LineageDeathCauseV1::Unknown,
    }
}

fn empty_change(kind: LineageProgramChangeKindV1, unavailable: bool) -> LineageProgramChangeV1 {
    LineageProgramChangeV1 {
        kind,
        gene_index: None,
        gene_name: None,
        genes_added: 0,
        genes_removed: 0,
        genes_modified: 0,
        promoter_changes: 0,
        priority_changes: 0,
        cost_changes: 0,
        instruction_changes: 0,
        constant_changes: 0,
        noncoding_changed: false,
        mutator_changed: false,
        alignment_assumed: true,
        energy_threshold_before_q16_16: None,
        energy_threshold_after_q16_16: None,
        unavailable,
    }
}

fn identical_change() -> LineageProgramChangeV1 {
    empty_change(LineageProgramChangeKindV1::Identical, false)
}

fn unavailable_change() -> LineageProgramChangeV1 {
    empty_change(LineageProgramChangeKindV1::Unavailable, true)
}

fn promoter_channel_threshold(
    promoter: &vitagene_genome::Promoter,
    channel_index: u8,
) -> Option<i32> {
    promoter
        .conditions
        .iter()
        .find_map(|condition| match condition.source {
            ConditionSource::Channel(index) if index == channel_index => Some(condition.threshold),
            _ => None,
        })
}

impl HostCore {
    fn program_change_for_refs(
        &self,
        left: Option<&GenomeRefV1>,
        right: Option<&GenomeRefV1>,
    ) -> (
        Option<LineageProgramChangeV1>,
        Option<LineageUnavailableReasonV1>,
    ) {
        match (left, right) {
            (Some(l), Some(r)) if l == r => (Some(identical_change()), None),
            (Some(l), Some(r)) => {
                let Some(lb) = self.find_genome_bytes(l) else {
                    return (
                        Some(unavailable_change()),
                        Some(LineageUnavailableReasonV1::MissingGenome),
                    );
                };
                let Some(rb) = self.find_genome_bytes(r) else {
                    return (
                        Some(unavailable_change()),
                        Some(LineageUnavailableReasonV1::MissingGenome),
                    );
                };
                let (Ok(lg), Ok(rg)) = (Genome::decode(&lb), Genome::decode(&rb)) else {
                    return (
                        Some(unavailable_change()),
                        Some(LineageUnavailableReasonV1::GenomeUndecodable),
                    );
                };
                let Ok(report) = genome_compare::compare(&lg, &rg) else {
                    return (
                        Some(unavailable_change()),
                        Some(LineageUnavailableReasonV1::UnsupportedGenome),
                    );
                };
                let mut change = empty_change(LineageProgramChangeKindV1::Identical, false);
                change.genes_added =
                    u16::try_from(report.summary.distance.genes_added).unwrap_or(u16::MAX);
                change.genes_removed =
                    u16::try_from(report.summary.distance.genes_removed).unwrap_or(u16::MAX);
                change.genes_modified =
                    u16::try_from(report.summary.distance.genes_modified).unwrap_or(u16::MAX);
                change.promoter_changes =
                    u16::try_from(report.summary.distance.promoter_changes).unwrap_or(u16::MAX);
                change.priority_changes =
                    u16::try_from(report.summary.distance.priority_changes).unwrap_or(u16::MAX);
                change.cost_changes =
                    u16::try_from(report.summary.distance.expression_cost_changes)
                        .unwrap_or(u16::MAX);
                change.instruction_changes = u16::try_from(
                    report
                        .summary
                        .distance
                        .instructions_replaced
                        .saturating_add(report.summary.distance.instructions_inserted)
                        .saturating_add(report.summary.distance.instructions_removed),
                )
                .unwrap_or(u16::MAX);
                change.constant_changes =
                    u16::try_from(report.summary.distance.constant_pool_changes)
                        .unwrap_or(u16::MAX);
                change.noncoding_changed = report.summary.noncoding_changed;
                change.mutator_changed = lg.mutator != rg.mutator
                    || lg.effective_mutator_locus() != rg.effective_mutator_locus();
                change.alignment_assumed = report.alignment.is_assumed();
                let categories = [
                    change.genes_added > 0,
                    change.genes_removed > 0,
                    change.promoter_changes > 0,
                    change.priority_changes > 0,
                    change.cost_changes > 0,
                    change.instruction_changes > 0,
                    change.constant_changes > 0,
                    change.noncoding_changed,
                    change.mutator_changed,
                ];
                let active = categories.iter().filter(|flag| **flag).count();
                change.kind = if active == 0 {
                    LineageProgramChangeKindV1::Identical
                } else if active > 1 {
                    LineageProgramChangeKindV1::Multiple
                } else if change.genes_added > 0 {
                    LineageProgramChangeKindV1::GeneAdded
                } else if change.genes_removed > 0 {
                    LineageProgramChangeKindV1::GeneRemoved
                } else if change.promoter_changes > 0 {
                    LineageProgramChangeKindV1::PromoterChanged
                } else if change.priority_changes > 0 {
                    LineageProgramChangeKindV1::PriorityChanged
                } else if change.cost_changes > 0 {
                    LineageProgramChangeKindV1::ExpressionCostChanged
                } else if change.instruction_changes > 0 {
                    LineageProgramChangeKindV1::InstructionChanged
                } else if change.constant_changes > 0 {
                    LineageProgramChangeKindV1::ConstantChanged
                } else if change.noncoding_changed {
                    LineageProgramChangeKindV1::NoncodingChanged
                } else if change.mutator_changed {
                    LineageProgramChangeKindV1::MutatorChanged
                } else {
                    // genes_modified without a more specific counter.
                    LineageProgramChangeKindV1::GeneModified
                };
                if let Some(first) = report.genes.first() {
                    change.gene_index = u16::try_from(first.index).ok();
                    change.gene_name = first.name_right.clone().or_else(|| first.name_left.clone());
                }
                for diff in &report.genes {
                    if !diff.promoter_changed {
                        continue;
                    }
                    let (Some(lp), Some(rp)) = (&diff.promoter_left, &diff.promoter_right) else {
                        continue;
                    };
                    let before = promoter_channel_threshold(lp, 1);
                    let after = promoter_channel_threshold(rp, 1);
                    if before.is_some() || after.is_some() {
                        change.energy_threshold_before_q16_16 = before;
                        change.energy_threshold_after_q16_16 = after;
                        break;
                    }
                }
                (Some(change), None)
            }
            (None, _) | (_, None) => (
                Some(unavailable_change()),
                Some(LineageUnavailableReasonV1::MissingGenome),
            ),
        }
    }
}

fn new_indexed_cell(id: u64, details_available: bool, alive_now: bool) -> IndexedCell {
    IndexedCell {
        id,
        details_available,
        career_present: false,
        alive_now,
        genome: None,
        birth_genome: None,
        birth_tick: None,
        observed_from: None,
        death_tick: None,
        death_cause: None,
        birth_depth: None,
        parent_cell_id: None,
        parent_genome_at_division: None,
        origin: LineageOriginKindV1::Unknown,
        origin_confirmed: false,
        origin_event_id: None,
        lineage_id: None,
        branch_id: None,
        gaps: BTreeSet::new(),
        counters: CareerCounters::default(),
        energy_q16_16: None,
        biomass_q16_16: None,
        observed_genome_change: false,
    }
}

fn ref_equal(left: &Option<GenomeRefV1>, right: &Option<GenomeRefV1>) -> bool {
    left.is_some() && left == right
}

impl HostCore {
    fn lineage_cache_key(&self) -> LineageCacheKey {
        LineageCacheKey {
            world_epoch: self.world_epoch,
            branch_id: self.branch_id,
            tick: self.tick_u64(),
            revision: self.revision,
            observed_len: self.observed_lineage_events.len(),
            observed_evicted: self.lineage_observations.observed_events_evicted,
            transfers_len: self.lineage_observations.transfers.len(),
            transfers_evicted: self.lineage_observations.transfers_evicted,
        }
    }

    fn lineage_index(&self) -> Result<Arc<LineageIndex>, SimV2ErrorV1> {
        let key = self.lineage_cache_key();
        if let Some(cache) = self.lineage_index_cache.borrow().as_ref()
            && cache.key == key
        {
            return Ok(Arc::clone(&cache.index));
        }
        let index = Arc::new(self.build_lineage_index(key)?);
        *self.lineage_index_cache.borrow_mut() = Some(LineageIndexCache {
            key,
            index: Arc::clone(&index),
        });
        Ok(index)
    }

    fn build_lineage_index(&self, key: LineageCacheKey) -> Result<LineageIndex, SimV2ErrorV1> {
        let _ = key;
        let career_snapshot = self.sim.career_snapshot();
        let observation_start_tick = self.lineage_observations.session_start_tick;
        let sim_alive: BTreeMap<u64, (Option<GenomeRefV1>, i32, Option<i32>)> = self
            .sim
            .cells()
            .iter()
            .filter(|cell| cell.is_alive())
            .map(|cell| {
                let reference = self.genome_ref(cell.genome);
                let energy = (i64::from(cell.energy_raw.max(0)) * 256)
                    .clamp(i64::from(i32::MIN), i64::from(i32::MAX))
                    as i32;
                (cell.id.raw(), (reference, energy, Some(cell.b_raw)))
            })
            .collect();

        let mut cells: BTreeMap<u64, IndexedCell> = BTreeMap::new();
        let mut any_partial_career = false;
        let mut max_partial_observed_from: Option<u64> = None;

        for row in career_snapshot.live.iter() {
            let id = row.cell_id;
            let alive_now = sim_alive.contains_key(&id);
            let mut cell = new_indexed_cell(id, true, alive_now);
            cell.career_present = true;
            cell.birth_tick = Some(row.birth_tick);
            cell.observed_from = Some(row.observed_from);
            cell.death_tick = row.death.map(|(tick, _)| tick);
            cell.death_cause = row.death.map(|(_, code)| map_death_cause(code));
            cell.birth_depth = Some(row.birth_depth);
            cell.parent_cell_id = row.parent;
            cell.lineage_id = Some(row.lineage_id);
            cell.counters = row.counts.clone();
            if alive_now {
                let (reference, energy, biomass) = &sim_alive[&id];
                cell.genome = reference.clone().or_else(|| Some(row.genome.clone()));
                cell.energy_q16_16 = Some(*energy);
                cell.biomass_q16_16 = *biomass;
            } else {
                cell.genome = Some(row.genome.clone());
            }
            if row.observed_from > row.birth_tick {
                any_partial_career = true;
                max_partial_observed_from = Some(
                    max_partial_observed_from
                        .map_or(row.observed_from, |old| old.max(row.observed_from)),
                );
            }
            cells.insert(id, cell);
        }
        for row in career_snapshot.archived.iter() {
            let id = row.cell_id;
            let mut cell = new_indexed_cell(id, true, false);
            cell.career_present = true;
            cell.birth_tick = Some(row.birth_tick);
            cell.observed_from = Some(row.observed_from);
            cell.death_tick = row.death.map(|(tick, _)| tick);
            cell.death_cause = row.death.map(|(_, code)| map_death_cause(code));
            cell.birth_depth = Some(row.birth_depth);
            cell.parent_cell_id = row.parent;
            cell.lineage_id = Some(row.lineage_id);
            cell.genome = Some(row.genome.clone());
            cell.counters = row.counts.clone();
            if row.observed_from > row.birth_tick {
                any_partial_career = true;
                max_partial_observed_from = Some(
                    max_partial_observed_from
                        .map_or(row.observed_from, |old| old.max(row.observed_from)),
                );
            }
            cells.insert(id, cell);
        }

        let mut observed_divisions: BTreeMap<(u64, u64), CaptureDivisionInfo> = BTreeMap::new();
        for event in &self.observed_lineage_events {
            match *event {
                ObservedLineageEvent::Division {
                    tick,
                    parent_cell_id,
                    child_cell_id,
                    parent_genome_id,
                    child_genome_id,
                } => {
                    observed_divisions.insert(
                        (child_cell_id, tick),
                        CaptureDivisionInfo {
                            parent_cell_id,
                            parent_genome_id,
                            child_genome_id,
                        },
                    );
                    let child = cells.entry(child_cell_id).or_insert_with(|| {
                        let mut c = new_indexed_cell(
                            child_cell_id,
                            false,
                            sim_alive.contains_key(&child_cell_id),
                        );
                        c.birth_tick = Some(tick);
                        c.observed_from = Some(tick);
                        c
                    });
                    if child.parent_cell_id.is_none() {
                        child.parent_cell_id = Some(parent_cell_id);
                    }
                    if child.birth_tick.is_none() {
                        child.birth_tick = Some(tick);
                    }
                    if child.observed_from.is_none() {
                        child.observed_from = Some(tick);
                    }
                }
                ObservedLineageEvent::Death {
                    tick,
                    cell_id,
                    genome_id,
                } => {
                    let cell = cells.entry(cell_id).or_insert_with(|| {
                        let mut c = new_indexed_cell(cell_id, false, false);
                        c.observed_from = Some(observation_start_tick);
                        c
                    });
                    if cell.death_tick.is_none() {
                        cell.death_tick = Some(tick);
                    }
                    if cell.death_cause.is_none() {
                        cell.death_cause = Some(LineageDeathCauseV1::Unknown);
                    }
                    if cell.genome.is_none() {
                        cell.genome = self.genome_ref(GenomeId(genome_id));
                    }
                }
            }
        }

        let mut last_refs: BTreeMap<u64, GenomeRefV1> = BTreeMap::new();
        for division in observed_divisions.values() {
            if let Some(reference) = self.genome_ref(GenomeId(division.child_genome_id)) {
                last_refs.insert(division.child_genome_id, reference);
            }
        }

        let records: Vec<_> = self.sim.lineage().iter_by_event().collect();
        let mut max_graph_event_id = 0u64;
        let mut events: Vec<IndexedEvent> = Vec::new();
        let mut matched_divisions: BTreeSet<(u64, u64)> = BTreeSet::new();
        let mut matched_transfers: BTreeSet<usize> = BTreeSet::new();
        let transfer_observations: Vec<ObservedLineageTransfer> =
            self.lineage_observations.transfers.clone();
        let mut known_ids: BTreeSet<u64> = cells.keys().copied().collect();
        known_ids.extend(records.iter().map(|record| record.cell_id.raw()));

        for record in &records {
            max_graph_event_id = max_graph_event_id.max(record.event_id.raw());
            let record_cell_id = record.cell_id.raw();
            known_ids.insert(record_cell_id);
            let record_tick = record.tick.get();
            let record_genome = self.genome_ref(record.genome_id);
            let alive_now = sim_alive.contains_key(&record_cell_id);
            let cell = cells
                .entry(record_cell_id)
                .or_insert_with(|| new_indexed_cell(record_cell_id, false, alive_now));
            if cell.lineage_id.is_none() {
                cell.lineage_id = Some(record.lineage_id.raw());
            }
            if cell.observed_from.is_none()
                && cell.birth_tick.is_some()
                && cell.birth_tick == Some(record_tick)
            {
                cell.observed_from = Some(record_tick);
            }
            if record.mutation_kind.is_origin() {
                let born_now = cell.birth_tick.is_none_or(|birth| birth == record_tick)
                    && cell.origin != LineageOriginKindV1::Division;
                let existed_before = cell.birth_tick.is_some_and(|birth| birth < record_tick)
                    || (cell.origin_confirmed
                        && matches!(
                            cell.origin,
                            LineageOriginKindV1::Founder
                                | LineageOriginKindV1::Injection
                                | LineageOriginKindV1::Division
                        ))
                    || cell.parent_cell_id.is_some();
                match record.mutation_kind {
                    LineageMutationKind::Founder | LineageMutationKind::Root => {
                        if born_now && cell.birth_tick.is_none_or(|birth| birth == record_tick) {
                            cell.origin = LineageOriginKindV1::Founder;
                            cell.origin_confirmed = true;
                            cell.birth_tick = Some(record_tick);
                            if cell.birth_genome.is_none() {
                                cell.birth_genome = record_genome.clone();
                            }
                            if cell.genome.is_none() {
                                cell.genome = record_genome.clone();
                            }
                            if cell.birth_depth.is_none() {
                                cell.birth_depth = Some(0);
                            }
                            if let Some(reference) = &record_genome {
                                last_refs.insert(record_cell_id, reference.clone());
                            }
                            events.push(IndexedEvent {
                                preferred_id: Some(record.event_id.raw()),
                                event_id: record.event_id.raw(),
                                tick: record_tick,
                                sequence: 0,
                                kind: LineageEventKindV1::Founder,
                                cell_id: record_cell_id,
                                related_cell_id: None,
                                donor_genome: None,
                                genome_before: None,
                                genome_after: record_genome.clone(),
                                change: None,
                                branch_id: None,
                                gaps: BTreeSet::new(),
                                is_birth: true,
                                extra_sources: Vec::new(),
                            });
                        }
                        // Retroactive genome-root records (tick before the
                        // cell's birth) do not create a new cell birth.
                    }
                    LineageMutationKind::UserInjection => {
                        if existed_before {
                            let before = last_refs.get(&record_cell_id).cloned();
                            let (change, reason) = self
                                .program_change_for_refs(before.as_ref(), record_genome.as_ref());
                            let mut gaps = BTreeSet::new();
                            if let Some(reason) = reason {
                                gaps.insert(reason);
                            }
                            if before.is_none() && record_genome.is_some() {
                                gaps.insert(LineageUnavailableReasonV1::MissingEventHistory);
                            }
                            events.push(IndexedEvent {
                                preferred_id: Some(record.event_id.raw()),
                                event_id: record.event_id.raw(),
                                tick: record_tick,
                                sequence: 0,
                                kind: LineageEventKindV1::ProgramReplacement,
                                cell_id: record_cell_id,
                                related_cell_id: None,
                                donor_genome: None,
                                genome_before: before,
                                genome_after: record_genome.clone(),
                                change,
                                branch_id: None,
                                gaps,
                                is_birth: false,
                                extra_sources: Vec::new(),
                            });
                            cell.observed_genome_change = true;
                            if let Some(reference) = &record_genome {
                                cell.genome = Some(reference.clone());
                                last_refs.insert(record_cell_id, reference.clone());
                            }
                        } else {
                            cell.origin = LineageOriginKindV1::Injection;
                            cell.origin_confirmed = true;
                            if cell.birth_tick.is_none() {
                                cell.birth_tick = Some(record_tick);
                            }
                            if cell.birth_genome.is_none() {
                                cell.birth_genome = record_genome.clone();
                            }
                            if cell.genome.is_none() {
                                cell.genome = record_genome.clone();
                            }
                            if cell.birth_depth.is_none() {
                                cell.birth_depth = Some(0);
                            }
                            if cell.observed_from.is_none() {
                                cell.observed_from = Some(record_tick);
                            }
                            if let Some(reference) = &record_genome {
                                last_refs.insert(record_cell_id, reference.clone());
                            }
                            events.push(IndexedEvent {
                                preferred_id: Some(record.event_id.raw()),
                                event_id: record.event_id.raw(),
                                tick: record_tick,
                                sequence: 0,
                                kind: LineageEventKindV1::Injection,
                                cell_id: record_cell_id,
                                related_cell_id: None,
                                donor_genome: None,
                                genome_before: None,
                                genome_after: record_genome.clone(),
                                change: None,
                                branch_id: None,
                                gaps: BTreeSet::new(),
                                is_birth: true,
                                extra_sources: Vec::new(),
                            });
                        }
                    }
                    _ => {}
                }
                continue;
            }

            let division = observed_divisions
                .get(&(record_cell_id, record_tick))
                .cloned();
            let is_birth = division.is_some()
                || cell.birth_tick == Some(record_tick)
                || (cell.birth_tick.is_none() && cell.parent_cell_id.is_none());
            if division.is_some() {
                matched_divisions.insert((record_cell_id, record_tick));
            }
            if is_birth {
                if cell.birth_tick.is_none() {
                    cell.birth_tick = Some(record_tick);
                }
                if cell.observed_from.is_none() {
                    cell.observed_from = Some(record_tick);
                }
                let parent_cell_id = division
                    .as_ref()
                    .map(|d| d.parent_cell_id)
                    .or(cell.parent_cell_id);
                if cell.parent_cell_id.is_none() {
                    cell.parent_cell_id = parent_cell_id;
                }
                let before_from_division = division
                    .as_ref()
                    .and_then(|d| self.genome_ref(GenomeId(d.parent_genome_id)));
                let before = before_from_division.or_else(|| {
                    record
                        .parent_genome_ids
                        .first()
                        .and_then(|id| self.genome_ref(*id))
                });
                let kind = match record.mutation_kind {
                    LineageMutationKind::Crossover => LineageEventKindV1::Crossover,
                    LineageMutationKind::HorizontalTransfer => {
                        LineageEventKindV1::HorizontalTransfer
                    }
                    _ => LineageEventKindV1::Mutation,
                };
                let (change, reason) =
                    self.program_change_for_refs(before.as_ref(), record_genome.as_ref());
                let mut gaps = BTreeSet::new();
                if let Some(reason) = reason {
                    gaps.insert(reason);
                }
                if parent_cell_id.is_some() && before.is_none() {
                    gaps.insert(LineageUnavailableReasonV1::MissingParentGenome);
                }
                if record_genome.is_none() {
                    gaps.insert(LineageUnavailableReasonV1::MissingGenome);
                }
                if let Some(parent) = parent_cell_id
                    && !known_ids.contains(&parent)
                {
                    gaps.insert(LineageUnavailableReasonV1::MissingParentRecord);
                    if career_snapshot.evicted > 0 {
                        gaps.insert(LineageUnavailableReasonV1::ArchiveEvicted);
                    }
                }
                let mut extra_sources = Vec::new();
                if record.mutation_kind == LineageMutationKind::Crossover {
                    let mut second = None;
                    for parent_id in &record.parent_genome_ids {
                        let reference = self.genome_ref(*parent_id);
                        if (reference != before || before.is_none()) && second.is_none() {
                            second = reference;
                        }
                    }
                    if second.is_none() && record.parent_genome_ids.len() >= 2 {
                        second = self.genome_ref(record.parent_genome_ids[1]);
                    }
                    let mut source_gaps = BTreeSet::new();
                    source_gaps.insert(LineageUnavailableReasonV1::DonorCellUnknown);
                    extra_sources.push(ExtraSource {
                        kind: LineageRelationKindV1::CrossoverSource,
                        from_cell_id: None,
                        from_genome: second,
                        from_lineage_id: None,
                        confirmed: true,
                        gaps: source_gaps,
                    });
                } else if record.mutation_kind == LineageMutationKind::HorizontalTransfer {
                    let donor_genome = record
                        .hgt_edges()
                        .first()
                        .and_then(|edge| self.genome_ref(edge.parent_genome_id));
                    let mut source_gaps = BTreeSet::new();
                    source_gaps.insert(LineageUnavailableReasonV1::DonorCellUnknown);
                    extra_sources.push(ExtraSource {
                        kind: LineageRelationKindV1::HorizontalTransfer,
                        from_cell_id: None,
                        from_genome: donor_genome,
                        from_lineage_id: None,
                        confirmed: true,
                        gaps: source_gaps,
                    });
                }
                cell.origin = if division.is_some() || parent_cell_id.is_some() {
                    LineageOriginKindV1::Division
                } else {
                    LineageOriginKindV1::Unknown
                };
                cell.origin_confirmed = false;
                if cell.birth_genome.is_none() {
                    cell.birth_genome = record_genome.clone();
                }
                if cell.parent_genome_at_division.is_none() {
                    cell.parent_genome_at_division = before.clone();
                }
                if cell.genome.is_none() || division.is_some() {
                    cell.genome = record_genome.clone();
                }
                if cell.birth_depth.is_none() && cell.parent_cell_id.is_none() {
                    cell.birth_depth = Some(record.birth_depth);
                }
                if let Some(reference) = &record_genome {
                    last_refs.insert(record_cell_id, reference.clone());
                }
                events.push(IndexedEvent {
                    preferred_id: Some(record.event_id.raw()),
                    event_id: record.event_id.raw(),
                    tick: record_tick,
                    sequence: 0,
                    kind,
                    cell_id: record_cell_id,
                    related_cell_id: parent_cell_id,
                    donor_genome: record
                        .hgt_edges()
                        .first()
                        .and_then(|edge| self.genome_ref(edge.parent_genome_id)),
                    genome_before: before,
                    genome_after: record_genome.clone(),
                    change,
                    branch_id: None,
                    gaps,
                    is_birth: true,
                    extra_sources,
                });
            } else {
                let transfer_match = transfer_observations
                    .iter()
                    .enumerate()
                    .find(|(_, transfer)| {
                        transfer.recipient_cell_id == record_cell_id
                            && transfer.tick == record_tick
                            && self.genome_ref(GenomeId(transfer.child_genome_id)) == record_genome
                    })
                    .map(|(index, transfer)| (index, *transfer));
                if let Some((index, _)) = transfer_match {
                    matched_transfers.insert(index);
                }
                let kind = match record.mutation_kind {
                    LineageMutationKind::HorizontalTransfer => {
                        LineageEventKindV1::HorizontalTransfer
                    }
                    LineageMutationKind::Crossover => LineageEventKindV1::Crossover,
                    _ => LineageEventKindV1::ProgramReplacement,
                };
                let observed_transfer = transfer_match.map(|(_, transfer)| transfer);
                let vertical_before = record
                    .parent_genome_ids
                    .first()
                    .and_then(|id| self.genome_ref(*id));
                let before = if let Some(transfer) = observed_transfer {
                    self.genome_ref(GenomeId(transfer.recipient_genome_id))
                        .or(vertical_before)
                } else {
                    vertical_before.or_else(|| last_refs.get(&record_cell_id).cloned())
                };
                let donor_genome = if let Some(transfer) = observed_transfer {
                    self.genome_ref(GenomeId(transfer.donor_genome_id))
                } else {
                    match record.mutation_kind {
                        LineageMutationKind::Crossover => record
                            .parent_genome_ids
                            .iter()
                            .filter_map(|id| self.genome_ref(*id))
                            .find(|reference| Some(reference) != before.as_ref()),
                        LineageMutationKind::HorizontalTransfer => record
                            .hgt_edges()
                            .first()
                            .and_then(|edge| self.genome_ref(edge.parent_genome_id)),
                        _ => None,
                    }
                };
                let related_cell_id = observed_transfer.map(|transfer| transfer.donor_cell_id);
                let (change, reason) =
                    self.program_change_for_refs(before.as_ref(), record_genome.as_ref());
                let mut gaps = BTreeSet::new();
                if let Some(reason) = reason {
                    gaps.insert(reason);
                }
                if before.is_none() {
                    gaps.insert(LineageUnavailableReasonV1::MissingEventHistory);
                }
                if record_genome.is_none() {
                    gaps.insert(LineageUnavailableReasonV1::MissingGenome);
                }
                let mut extra_sources = Vec::new();
                if matches!(
                    kind,
                    LineageEventKindV1::HorizontalTransfer | LineageEventKindV1::Crossover
                ) {
                    let mut source_gaps = BTreeSet::new();
                    if related_cell_id.is_none() {
                        source_gaps.insert(LineageUnavailableReasonV1::DonorCellUnknown);
                    }
                    extra_sources.push(ExtraSource {
                        kind: if kind == LineageEventKindV1::Crossover {
                            LineageRelationKindV1::CrossoverSource
                        } else {
                            LineageRelationKindV1::HorizontalTransfer
                        },
                        from_cell_id: related_cell_id,
                        from_genome: donor_genome.clone(),
                        from_lineage_id: None,
                        confirmed: true,
                        gaps: source_gaps,
                    });
                }
                cell.observed_genome_change = true;
                if let Some(reference) = &record_genome {
                    cell.genome = Some(reference.clone());
                    last_refs.insert(record_cell_id, reference.clone());
                }
                events.push(IndexedEvent {
                    preferred_id: Some(record.event_id.raw()),
                    event_id: record.event_id.raw(),
                    tick: record_tick,
                    sequence: 0,
                    kind,
                    cell_id: record_cell_id,
                    related_cell_id,
                    donor_genome,
                    genome_before: before,
                    genome_after: record_genome.clone(),
                    change,
                    branch_id: None,
                    gaps,
                    is_birth: false,
                    extra_sources,
                });
            }
        }

        for ((child_id, tick), division) in &observed_divisions {
            if matched_divisions.contains(&(*child_id, *tick)) {
                continue;
            }
            let parent_ref = self.genome_ref(GenomeId(division.parent_genome_id));
            let child_ref = self.genome_ref(GenomeId(division.child_genome_id));
            let same = ref_equal(&parent_ref, &child_ref);
            let kind = if same {
                LineageEventKindV1::BirthUnchanged
            } else {
                LineageEventKindV1::Birth
            };
            let (change, reason) =
                self.program_change_for_refs(parent_ref.as_ref(), child_ref.as_ref());
            let mut gaps = BTreeSet::new();
            if let Some(reason) = reason {
                gaps.insert(reason);
            }
            if parent_ref.is_none() {
                gaps.insert(LineageUnavailableReasonV1::MissingParentGenome);
            }
            if child_ref.is_none() {
                gaps.insert(LineageUnavailableReasonV1::MissingGenomeAtBirth);
            }
            let parent_known = cells.contains_key(&division.parent_cell_id);
            if !parent_known {
                gaps.insert(LineageUnavailableReasonV1::MissingParentRecord);
                if career_snapshot.evicted > 0 {
                    gaps.insert(LineageUnavailableReasonV1::ArchiveEvicted);
                }
            }
            let cell = cells.entry(*child_id).or_insert_with(|| {
                let mut c = new_indexed_cell(*child_id, false, sim_alive.contains_key(child_id));
                c.birth_tick = Some(*tick);
                c.observed_from = Some(*tick);
                c
            });
            if cell.birth_tick.is_none() {
                cell.birth_tick = Some(*tick);
            }
            if cell.observed_from.is_none() {
                cell.observed_from = Some(*tick);
            }
            if cell.parent_cell_id.is_none() {
                cell.parent_cell_id = Some(division.parent_cell_id);
            }
            if cell.birth_genome.is_none() {
                cell.birth_genome = child_ref.clone();
            }
            if cell.parent_genome_at_division.is_none() {
                cell.parent_genome_at_division = parent_ref.clone();
            }
            if cell.genome.is_none() {
                cell.genome = child_ref.clone();
            }
            cell.origin = LineageOriginKindV1::Division;
            if let Some(reference) = &child_ref {
                last_refs.insert(*child_id, reference.clone());
            }
            if parent_known {
                events.push(IndexedEvent {
                    preferred_id: None,
                    event_id: 0,
                    tick: *tick,
                    sequence: 0,
                    kind,
                    cell_id: *child_id,
                    related_cell_id: Some(division.parent_cell_id),
                    donor_genome: None,
                    genome_before: parent_ref,
                    genome_after: child_ref,
                    change,
                    branch_id: None,
                    gaps,
                    is_birth: true,
                    extra_sources: Vec::new(),
                });
            }
        }

        // Additional tick-0 founders that reuse an already interned genome
        // have no second graph origin record; their biography still confirms
        // a founder (parentless, observed from birth).
        let mut secondary_founders = Vec::new();
        for cell in cells.values_mut() {
            if cell.parent_cell_id.is_none()
                && cell.origin == LineageOriginKindV1::Unknown
                && !cell.origin_confirmed
                && cell.birth_tick == Some(0)
                && cell.observed_from == Some(0)
                && cell.details_available
            {
                cell.origin = LineageOriginKindV1::Founder;
                cell.origin_confirmed = true;
                cell.birth_depth = Some(0);
                if cell.birth_genome.is_none() {
                    cell.birth_genome = cell.genome.clone();
                }
                secondary_founders.push((cell.id, cell.genome.clone()));
            }
        }
        for (cell_id, genome) in secondary_founders {
            events.push(IndexedEvent {
                preferred_id: None,
                event_id: 0,
                tick: 0,
                sequence: 0,
                kind: LineageEventKindV1::Founder,
                cell_id,
                related_cell_id: None,
                donor_genome: None,
                genome_before: None,
                genome_after: genome,
                change: None,
                branch_id: None,
                gaps: BTreeSet::new(),
                is_birth: true,
                extra_sources: Vec::new(),
            });
        }

        let cells_with_birth_event: BTreeSet<u64> = events
            .iter()
            .filter(|event| {
                event.is_birth
                    && matches!(
                        event.kind,
                        LineageEventKindV1::Founder
                            | LineageEventKindV1::Injection
                            | LineageEventKindV1::Birth
                            | LineageEventKindV1::BirthUnchanged
                            | LineageEventKindV1::Mutation
                            | LineageEventKindV1::Crossover
                    )
            })
            .map(|event| event.cell_id)
            .collect();
        for cell in cells.values() {
            if cells_with_birth_event.contains(&cell.id) {
                continue;
            }
            let Some(parent_id) = cell.parent_cell_id else {
                continue;
            };
            if !cells.contains_key(&parent_id) {
                continue;
            }
            let Some(birth_tick) = cell.birth_tick else {
                continue;
            };
            let mut gaps = BTreeSet::new();
            gaps.insert(LineageUnavailableReasonV1::MissingEventHistory);
            if cell.parent_genome_at_division.is_none() {
                gaps.insert(LineageUnavailableReasonV1::MissingParentGenome);
            }
            if cell.birth_genome.is_none() {
                gaps.insert(LineageUnavailableReasonV1::MissingGenomeAtBirth);
            }
            events.push(IndexedEvent {
                preferred_id: None,
                event_id: 0,
                tick: birth_tick,
                sequence: 0,
                kind: LineageEventKindV1::Birth,
                cell_id: cell.id,
                related_cell_id: Some(parent_id),
                donor_genome: None,
                genome_before: cell.parent_genome_at_division.clone(),
                genome_after: cell.birth_genome.clone(),
                change: None,
                branch_id: None,
                gaps,
                is_birth: true,
                extra_sources: Vec::new(),
            });
        }

        let dead_cells: Vec<(u64, u64, Option<GenomeRefV1>)> = cells
            .values()
            .filter_map(|cell| {
                cell.death_tick
                    .map(|tick| (cell.id, tick, cell.genome.clone()))
            })
            .collect();
        for (cell_id, tick, genome) in dead_cells {
            events.push(IndexedEvent {
                preferred_id: None,
                event_id: 0,
                tick,
                sequence: 0,
                kind: LineageEventKindV1::Death,
                cell_id,
                related_cell_id: None,
                donor_genome: None,
                genome_before: genome,
                genome_after: None,
                change: None,
                branch_id: None,
                gaps: BTreeSet::new(),
                is_birth: false,
                extra_sources: Vec::new(),
            });
        }

        for (index, transfer) in transfer_observations.iter().enumerate() {
            if matched_transfers.contains(&index) {
                continue;
            }
            let recipient_ref = self.genome_ref(GenomeId(transfer.recipient_genome_id));
            let donor_ref = self.genome_ref(GenomeId(transfer.donor_genome_id));
            let child_ref = self.genome_ref(GenomeId(transfer.child_genome_id));
            let kind = if transfer.crossover {
                LineageEventKindV1::Crossover
            } else {
                LineageEventKindV1::HorizontalTransfer
            };
            let (change, reason) =
                self.program_change_for_refs(recipient_ref.as_ref(), child_ref.as_ref());
            let mut gaps = BTreeSet::new();
            if let Some(reason) = reason {
                gaps.insert(reason);
            }
            gaps.insert(LineageUnavailableReasonV1::MissingEventHistory);
            let cell = cells.entry(transfer.recipient_cell_id).or_insert_with(|| {
                let mut c = new_indexed_cell(
                    transfer.recipient_cell_id,
                    false,
                    sim_alive.contains_key(&transfer.recipient_cell_id),
                );
                c.observed_from = Some(transfer.tick);
                c
            });
            cell.observed_genome_change = true;
            if child_ref.is_some() {
                cell.genome = child_ref.clone();
            }
            let extra_sources = vec![ExtraSource {
                kind: if transfer.crossover {
                    LineageRelationKindV1::CrossoverSource
                } else {
                    LineageRelationKindV1::HorizontalTransfer
                },
                from_cell_id: Some(transfer.donor_cell_id),
                from_genome: donor_ref.clone(),
                from_lineage_id: cells
                    .get(&transfer.donor_cell_id)
                    .and_then(|donor| donor.lineage_id),
                confirmed: true,
                gaps: BTreeSet::new(),
            }];
            events.push(IndexedEvent {
                preferred_id: None,
                event_id: 0,
                tick: transfer.tick,
                sequence: 0,
                kind,
                cell_id: transfer.recipient_cell_id,
                related_cell_id: Some(transfer.donor_cell_id),
                donor_genome: donor_ref,
                genome_before: recipient_ref,
                genome_after: child_ref,
                change,
                branch_id: None,
                gaps,
                is_birth: false,
                extra_sources,
            });
        }

        let cell_ids: Vec<u64> = cells.keys().copied().collect();
        for id in &cell_ids {
            let parent_known = cells
                .get(id)
                .and_then(|cell| cell.parent_cell_id)
                .and_then(|parent| cells.get(&parent))
                .is_some_and(|parent| parent.details_available);
            let cell = cells.get_mut(id).expect("cell exists");
            if let Some(parent_id) = cell.parent_cell_id {
                let _ = parent_id;
                if !parent_known {
                    cell.origin = LineageOriginKindV1::Unknown;
                    cell.origin_confirmed = false;
                    cell.gaps
                        .insert(LineageUnavailableReasonV1::MissingParentRecord);
                    if career_snapshot.evicted > 0 {
                        cell.gaps.insert(LineageUnavailableReasonV1::ArchiveEvicted);
                    }
                } else {
                    cell.origin = LineageOriginKindV1::Division;
                    cell.origin_confirmed = true;
                    if cell.parent_genome_at_division.is_none() {
                        cell.gaps
                            .insert(LineageUnavailableReasonV1::MissingParentGenome);
                    }
                }
            } else {
                match cell.origin {
                    LineageOriginKindV1::Founder | LineageOriginKindV1::Injection => {
                        cell.origin_confirmed = true;
                    }
                    _ => {
                        cell.origin = LineageOriginKindV1::Unknown;
                        cell.origin_confirmed = false;
                        if cell.details_available {
                            if let (Some(birth), Some(observed)) =
                                (cell.birth_tick, cell.observed_from)
                                && observed > birth
                            {
                                cell.gaps
                                    .insert(LineageUnavailableReasonV1::ObservationStartedLater);
                            } else {
                                cell.gaps
                                    .insert(LineageUnavailableReasonV1::MissingEventHistory);
                            }
                        }
                    }
                }
            }
            if cell.details_available && cell.birth_genome.is_none() {
                cell.gaps
                    .insert(LineageUnavailableReasonV1::MissingGenomeAtBirth);
            }
            if cell.genome.is_none() {
                cell.gaps.insert(LineageUnavailableReasonV1::MissingGenome);
            }
            if !cell.details_available {
                cell.gaps
                    .insert(LineageUnavailableReasonV1::MissingEventHistory);
                if career_snapshot.evicted > 0 {
                    cell.gaps.insert(LineageUnavailableReasonV1::ArchiveEvicted);
                }
                if cell
                    .birth_tick
                    .is_some_and(|birth| birth < observation_start_tick)
                {
                    cell.gaps
                        .insert(LineageUnavailableReasonV1::ObservationStartedLater);
                }
            }
            if let (Some(birth), Some(observed)) = (cell.birth_tick, cell.observed_from)
                && observed > birth
            {
                any_partial_career = true;
                max_partial_observed_from =
                    Some(max_partial_observed_from.map_or(observed, |old| old.max(observed)));
            }
        }

        for id in &cell_ids {
            let parent_depth = cells
                .get(id)
                .and_then(|cell| cell.parent_cell_id)
                .and_then(|parent| cells.get(&parent))
                .and_then(|parent| parent.birth_depth);
            let cell = cells.get_mut(id).expect("cell exists");
            if cell.birth_depth.is_none() {
                if let Some(depth) = parent_depth {
                    cell.birth_depth = depth.checked_add(1);
                } else if matches!(
                    cell.origin,
                    LineageOriginKindV1::Founder | LineageOriginKindV1::Injection
                ) && cell.origin_confirmed
                {
                    cell.birth_depth = Some(0);
                }
            }
        }

        for cell in cells.values_mut() {
            if cell.birth_genome.is_none()
                && !cell.observed_genome_change
                && cell.origin == LineageOriginKindV1::Division
                && cell.origin_confirmed
                && cell.career_present
            {
                cell.birth_genome = cell.genome.clone();
            }
        }

        let mut branches: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
        let mut parent_links: BTreeMap<u64, u64> = BTreeMap::new();
        let mut children_links: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
        for id in &cell_ids {
            let (parent_confirmed, inherit_branch) = {
                let cell = cells.get(id).expect("cell exists");
                let parent_confirmed = cell
                    .parent_cell_id
                    .filter(|parent| cells.contains_key(parent))
                    .filter(|_| {
                        cell.origin == LineageOriginKindV1::Division && cell.origin_confirmed
                    });
                let inherit_branch = parent_confirmed.filter(|_| {
                    let same_genome = cell
                        .birth_genome
                        .as_ref()
                        .zip(cell.parent_genome_at_division.as_ref())
                        .is_some_and(|(left, right)| left == right);
                    same_genome && !cell.observed_genome_change
                });
                (parent_confirmed, inherit_branch)
            };
            if let Some(parent) = parent_confirmed {
                parent_links.insert(*id, parent);
                children_links.entry(parent).or_default().insert(*id);
            }
            let branch_id = inherit_branch
                .and_then(|parent| cells.get(&parent).and_then(|p| p.branch_id))
                .unwrap_or(*id);
            let cell = cells.get_mut(id).expect("cell exists");
            cell.branch_id = Some(branch_id);
            branches.entry(branch_id).or_default().insert(*id);
        }

        let mut synthetic_indices: Vec<usize> = events
            .iter()
            .enumerate()
            .filter(|(_, event)| event.preferred_id.is_none())
            .map(|(index, _)| index)
            .collect();
        synthetic_indices.sort_by_key(|index| {
            let event = &events[*index];
            (
                event.tick,
                event.kind.as_u16(),
                event.cell_id,
                event.related_cell_id.unwrap_or(0),
                event.genome_after.as_ref().map(|g| g.digest),
            )
        });
        let mut next_synthetic = max_graph_event_id.saturating_add(1);
        for index in synthetic_indices {
            events[index].event_id = next_synthetic;
            next_synthetic = next_synthetic.saturating_add(1);
        }
        for event in &mut events {
            if let Some(id) = event.preferred_id {
                event.event_id = id;
            }
            event.branch_id = cells.get(&event.cell_id).and_then(|cell| cell.branch_id);
        }
        events.sort_by_key(|event| (event.tick, event.event_id));
        let mut last_tick = None;
        let mut sequence = 0u32;
        for event in &mut events {
            if last_tick == Some(event.tick) {
                sequence = sequence.saturating_add(1);
            } else {
                sequence = 0;
                last_tick = Some(event.tick);
            }
            event.sequence = sequence;
        }

        for cell in cells.values_mut() {
            if cell.origin_event_id.is_some() {
                continue;
            }
            let Some(birth_tick) = cell.birth_tick else {
                continue;
            };
            let found = events
                .iter()
                .filter(|event| {
                    event.cell_id == cell.id
                        && event.tick == birth_tick
                        && event.is_birth
                        && matches!(
                            event.kind,
                            LineageEventKindV1::Founder
                                | LineageEventKindV1::Injection
                                | LineageEventKindV1::Birth
                                | LineageEventKindV1::BirthUnchanged
                                | LineageEventKindV1::Mutation
                                | LineageEventKindV1::Crossover
                        )
                })
                .min_by_key(|event| event.event_id)
                .map(|event| event.event_id);
            cell.origin_event_id = found;
        }

        let mut raw_relations: Vec<RawRelation> = Vec::new();
        for id in &cell_ids {
            let cell = cells.get(id).expect("cell exists");
            if cell.origin != LineageOriginKindV1::Division || !cell.origin_confirmed {
                continue;
            }
            let Some(parent) = cell
                .parent_cell_id
                .filter(|parent| cells.contains_key(parent))
            else {
                continue;
            };
            let birth_event = events
                .iter()
                .filter(|event| {
                    event.cell_id == *id
                        && event.is_birth
                        && event.tick == cell.birth_tick.unwrap_or(event.tick)
                        && matches!(
                            event.kind,
                            LineageEventKindV1::Birth
                                | LineageEventKindV1::BirthUnchanged
                                | LineageEventKindV1::Mutation
                                | LineageEventKindV1::Crossover
                                | LineageEventKindV1::HorizontalTransfer
                        )
                })
                .min_by_key(|event| (event.tick, event.event_id));
            let (tick, event_id) = birth_event
                .map(|event| (Some(event.tick), event.event_id))
                .unwrap_or((cell.birth_tick, cell.origin_event_id.unwrap_or(0)));
            let mut gaps = Vec::new();
            if cell.parent_genome_at_division.is_none() {
                gaps.push(LineageUnavailableReasonV1::MissingParentGenome);
            }
            if cell.birth_genome.is_none() {
                gaps.push(LineageUnavailableReasonV1::MissingGenomeAtBirth);
            }
            raw_relations.push(RawRelation {
                tick,
                event_id,
                slot: 0,
                kind: LineageRelationKindV1::Birth,
                from_cell_id: Some(parent),
                from_genome: cell.parent_genome_at_division.clone(),
                from_lineage_id: cells.get(&parent).and_then(|p| p.lineage_id),
                to_cell_id: *id,
                genome: cell.birth_genome.clone(),
                confirmed: true,
                gaps,
            });
        }
        for event in &events {
            for source in &event.extra_sources {
                if source.from_cell_id.is_none()
                    && source.from_genome.is_none()
                    && source.from_lineage_id.is_none()
                {
                    continue;
                }
                let from_lineage_id = source.from_lineage_id.or_else(|| {
                    source
                        .from_cell_id
                        .and_then(|id| cells.get(&id).and_then(|cell| cell.lineage_id))
                });
                raw_relations.push(RawRelation {
                    tick: Some(event.tick),
                    event_id: event.event_id,
                    slot: 1,
                    kind: source.kind,
                    from_cell_id: source.from_cell_id,
                    from_genome: source.from_genome.clone(),
                    from_lineage_id,
                    to_cell_id: event.cell_id,
                    genome: event.genome_after.clone(),
                    confirmed: source.confirmed,
                    gaps: source.gaps.iter().copied().collect(),
                });
            }
        }
        raw_relations.sort_by_key(|relation| {
            (
                relation.tick.unwrap_or(u64::MAX),
                relation.event_id,
                relation.slot,
                relation.kind.as_u16(),
                relation.from_cell_id.unwrap_or(0),
                relation.to_cell_id,
            )
        });
        let relations: Vec<LineageRelationV1> = raw_relations
            .into_iter()
            .enumerate()
            .map(|(index, relation)| LineageRelationV1 {
                relation_id: index as u64 + 1,
                kind: relation.kind,
                from_cell_id: relation.from_cell_id,
                from_genome: relation.from_genome,
                from_lineage_id: relation.from_lineage_id,
                to_cell_id: relation.to_cell_id,
                genome: relation.genome,
                tick: relation.tick,
                confirmed: relation.confirmed,
                gaps: relation.gaps,
            })
            .collect();

        let work = (cells.len() as u64)
            .saturating_add(events.len() as u64)
            .saturating_add(relations.len() as u64)
            .max(1);
        self.charge_query_work_v2(work)?;

        Ok(LineageIndex {
            cells,
            events,
            relations,
            children: children_links,
            parents: parent_links,
            branches,
            careers_evicted: career_snapshot.evicted,
            any_partial_career,
            max_partial_observed_from,
            observed_events_evicted: self.lineage_observations.observed_events_evicted,
            transfers_evicted: self.lineage_observations.transfers_evicted,
            observation_start_tick,
        })
    }
}

fn read_cursor_u32(cursor: &[u8], offset: usize) -> Result<u32, SimV2ErrorV1> {
    let slice = cursor
        .get(offset..offset + 4)
        .ok_or_else(|| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
    let bytes: [u8; 4] = slice
        .try_into()
        .map_err(|_| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
    Ok(u32::from_le_bytes(bytes))
}

fn append_cursor_u32(cursor: &mut Vec<u8>, value: u32) {
    cursor.extend_from_slice(&value.to_le_bytes());
}

fn map_gap_tick(cell: &IndexedCell, gap: LineageUnavailableReasonV1) -> Option<u64> {
    match gap {
        LineageUnavailableReasonV1::ObservationStartedLater => {
            cell.observed_from.or(cell.birth_tick)
        }
        LineageUnavailableReasonV1::MissingParentRecord
        | LineageUnavailableReasonV1::MissingParentGenome
        | LineageUnavailableReasonV1::MissingGenomeAtBirth
        | LineageUnavailableReasonV1::MissingEventHistory => cell.birth_tick,
        _ => None,
    }
}

fn is_ancestry_gap(reason: LineageUnavailableReasonV1) -> bool {
    matches!(
        reason,
        LineageUnavailableReasonV1::ArchiveEvicted
            | LineageUnavailableReasonV1::ObservationStartedLater
            | LineageUnavailableReasonV1::MissingParentRecord
            | LineageUnavailableReasonV1::MissingGenome
            | LineageUnavailableReasonV1::MissingParentGenome
            | LineageUnavailableReasonV1::MissingEventHistory
            | LineageUnavailableReasonV1::UnsupportedGenome
            | LineageUnavailableReasonV1::GenomeUndecodable
            | LineageUnavailableReasonV1::MissingGenomeAtBirth
            | LineageUnavailableReasonV1::WorkLimitReached
            | LineageUnavailableReasonV1::MultipleCandidates
            | LineageUnavailableReasonV1::ConfirmationsIncomplete
    )
}

fn build_completeness(
    index: &LineageIndex,
    component: &BTreeSet<u64>,
    work_limited: bool,
    extra_notices: Vec<LineageNoticeV1>,
) -> LineageCompletenessV1 {
    let mut notices: BTreeMap<(Option<u64>, u16), LineageNoticeV1> = BTreeMap::new();
    let mut add = |reason: LineageUnavailableReasonV1, at_tick: Option<u64>| {
        let key = (at_tick, reason.as_u16());
        notices
            .entry(key)
            .or_insert(LineageNoticeV1 { reason, at_tick });
    };
    let mut reliable_from: Option<u64> = None;
    let mut reliable_boundary_unknown = false;
    let mut component_partial = false;
    let mut component_partial_at: Option<u64> = None;
    for id in component {
        let Some(cell) = index.cells.get(id) else {
            continue;
        };
        // A cell merely born later in the family is not a reliability
        // boundary: its own history is complete from birth. Only actual late
        // observation/archive loss narrows the window from which the whole
        // returned section is reliable.
        if cell
            .observed_from
            .zip(cell.birth_tick)
            .is_some_and(|(observed, birth)| observed > birth)
        {
            component_partial = true;
            if let Some(observed) = cell.observed_from {
                component_partial_at =
                    Some(component_partial_at.map_or(observed, |old| old.max(observed)));
                reliable_from = Some(reliable_from.map_or(observed, |old| old.max(observed)));
            } else {
                reliable_boundary_unknown = true;
            }
        }
        if cell
            .gaps
            .contains(&LineageUnavailableReasonV1::ObservationStartedLater)
        {
            if let Some(observed) = cell.observed_from {
                reliable_from = Some(reliable_from.map_or(observed, |old| old.max(observed)));
            } else {
                reliable_boundary_unknown = true;
            }
        }
        if cell
            .gaps
            .contains(&LineageUnavailableReasonV1::ArchiveEvicted)
        {
            reliable_boundary_unknown = true;
        }
        if !cell.details_available && cell.birth_tick.is_none() {
            if let Some(observed) = cell.observed_from {
                reliable_from = Some(reliable_from.map_or(observed, |old| old.max(observed)));
            } else {
                reliable_boundary_unknown = true;
            }
        }
        for gap in &cell.gaps {
            if !is_ancestry_gap(*gap)
                || matches!(
                    gap,
                    LineageUnavailableReasonV1::MissingEventHistory
                        | LineageUnavailableReasonV1::ObservationStartedLater
                ) && !cell.details_available
            {
                // Still report MissingEventHistory/ObservationStartedLater for
                // lost or late observation when the cell itself is known.
                if !matches!(
                    gap,
                    LineageUnavailableReasonV1::MissingEventHistory
                        | LineageUnavailableReasonV1::ObservationStartedLater
                ) {
                    continue;
                }
            }
            if matches!(
                gap,
                LineageUnavailableReasonV1::MissingEventHistory
                    | LineageUnavailableReasonV1::ObservationStartedLater
            ) && cell.details_available
                && cell.origin_confirmed
                && cell
                    .parent_cell_id
                    .is_some_and(|p| index.cells.contains_key(&p))
            {
                // Incomplete event/detail history is still a real gap.
            }
            add(*gap, map_gap_tick(cell, *gap));
        }
    }
    if component_partial {
        add(
            LineageUnavailableReasonV1::ObservationStartedLater,
            component_partial_at.or(index.max_partial_observed_from),
        );
    }
    if index.careers_evicted > 0 && !component.is_empty() {
        add(LineageUnavailableReasonV1::ArchiveEvicted, None);
        // The archive cut-off tick is not retained, so no honest boundary
        // can be claimed for the whole section.
        reliable_boundary_unknown = true;
    }
    if index.observed_events_evicted > 0 || index.transfers_evicted > 0 {
        add(LineageUnavailableReasonV1::MissingEventHistory, None);
        reliable_boundary_unknown = true;
    }
    if work_limited {
        // Truncating one traversal/list is an explicit notice of this page,
        // not evidence that history before a later tick is unreliable.
        add(LineageUnavailableReasonV1::WorkLimitReached, None);
    }
    for notice in extra_notices {
        add(notice.reason, notice.at_tick);
    }
    let notices: Vec<LineageNoticeV1> = notices.into_values().collect();
    LineageCompletenessV1 {
        complete: notices.is_empty(),
        reliable_from_tick: if reliable_boundary_unknown {
            None
        } else {
            reliable_from.or({
                if component.is_empty() {
                    None
                } else {
                    Some(index.observation_start_tick)
                }
            })
        },
        notices,
    }
}

fn family_adjacency(index: &LineageIndex) -> BTreeMap<u64, BTreeSet<u64>> {
    let mut adjacency: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for (child, parent) in &index.parents {
        adjacency.entry(*child).or_default().insert(*parent);
        adjacency.entry(*parent).or_default().insert(*child);
    }
    for relation in &index.relations {
        if let Some(from) = relation.from_cell_id
            && from != relation.to_cell_id
            && index.cells.contains_key(&from)
            && index.cells.contains_key(&relation.to_cell_id)
        {
            adjacency
                .entry(from)
                .or_default()
                .insert(relation.to_cell_id);
            adjacency
                .entry(relation.to_cell_id)
                .or_default()
                .insert(from);
        }
    }
    adjacency
}

fn family_component(adjacency: &BTreeMap<u64, BTreeSet<u64>>, focus: u64) -> (BTreeSet<u64>, bool) {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(focus);
    visited.insert(focus);
    let mut work = 0usize;
    let mut work_limited = false;
    while let Some(id) = queue.pop_front() {
        work = work.saturating_add(1);
        if work > LINEAGE_TRAVERSAL_WORK_LIMIT {
            work_limited = true;
            break;
        }
        if let Some(neighbors) = adjacency.get(&id) {
            for neighbor in neighbors {
                if visited.insert(*neighbor) {
                    queue.push_back(*neighbor);
                }
            }
        }
    }
    (visited, work_limited)
}

impl HostCore {
    fn child_counts_for(
        &self,
        index: &LineageIndex,
        cell: &IndexedCell,
    ) -> (LineageCountV1, LineageCountV1) {
        if !cell.details_available {
            return (LineageCountV1::unknown(), LineageCountV1::unknown());
        }
        let children = index.children.get(&cell.id);
        let total = children.map_or(0, |set| set.len() as u64);
        let living = children.map_or(0, |set| {
            set.iter()
                .filter(|id| index.cells.get(id).is_some_and(|c| c.alive_now))
                .count() as u64
        });
        let exact = index.careers_evicted == 0
            && index.observed_events_evicted == 0
            && !index.any_partial_career
            && !cell
                .gaps
                .contains(&LineageUnavailableReasonV1::ObservationStartedLater)
            && !cell
                .gaps
                .contains(&LineageUnavailableReasonV1::MissingEventHistory)
            && !cell
                .gaps
                .contains(&LineageUnavailableReasonV1::MissingParentRecord);
        if exact {
            (LineageCountV1::exact(total), LineageCountV1::exact(living))
        } else {
            (
                LineageCountV1::lower_bound(total),
                LineageCountV1::lower_bound(living),
            )
        }
    }

    fn descendant_counts_for(
        &self,
        index: &LineageIndex,
        root: u64,
    ) -> (LineageCountV1, LineageCountV1, bool) {
        let mut visited = BTreeSet::new();
        let mut queue = VecDeque::new();
        if let Some(children) = index.children.get(&root) {
            for child in children {
                if visited.insert(*child) {
                    queue.push_back(*child);
                }
            }
        }
        let mut total = 0u64;
        let mut living = 0u64;
        let mut all_details_exact = index.careers_evicted == 0
            && index.observed_events_evicted == 0
            && !index.any_partial_career;
        let mut work_limited = false;
        let mut work = 0usize;
        while let Some(id) = queue.pop_front() {
            work = work.saturating_add(1);
            if work > LINEAGE_TRAVERSAL_WORK_LIMIT {
                work_limited = true;
                break;
            }
            total = total.saturating_add(1);
            if let Some(cell) = index.cells.get(&id) {
                if cell.alive_now {
                    living = living.saturating_add(1);
                }
                if !cell.details_available
                    || cell
                        .gaps
                        .contains(&LineageUnavailableReasonV1::MissingParentRecord)
                    || cell
                        .gaps
                        .contains(&LineageUnavailableReasonV1::ObservationStartedLater)
                    || cell
                        .gaps
                        .contains(&LineageUnavailableReasonV1::MissingEventHistory)
                {
                    all_details_exact = false;
                }
            } else {
                all_details_exact = false;
            }
            if let Some(children) = index.children.get(&id) {
                for child in children {
                    if visited.insert(*child) {
                        queue.push_back(*child);
                    }
                }
            }
        }
        if work_limited {
            return (
                LineageCountV1::lower_bound(total),
                LineageCountV1::lower_bound(living),
                true,
            );
        }
        if all_details_exact {
            (
                LineageCountV1::exact(total),
                LineageCountV1::exact(living),
                false,
            )
        } else {
            (
                LineageCountV1::lower_bound(total),
                LineageCountV1::lower_bound(living),
                false,
            )
        }
    }

    fn energy_series_for(&self, index: &LineageIndex, cell: &IndexedCell) -> LineageEnergySeriesV1 {
        let mut gaps: BTreeSet<LineageUnavailableReasonV1> = BTreeSet::new();
        let entry = self.lineage_observations.energy.get(&cell.id);
        let whole_cell_evicted = !self.lineage_observations.energy.contains_key(&cell.id)
            && self
                .lineage_observations
                .evicted_energy_cells
                .contains(&cell.id);
        if whole_cell_evicted {
            gaps.insert(LineageUnavailableReasonV1::EnergyHistoryEvicted);
        }
        let (samples, divisions, evicted) = match entry {
            Some(entry) => {
                if entry.evicted_samples > 0 || entry.evicted_divisions > 0 {
                    gaps.insert(LineageUnavailableReasonV1::EnergyHistoryEvicted);
                }
                let mut divisions: Vec<LineageEnergyDivisionV1> =
                    entry.divisions.iter().cloned().collect();
                divisions.sort_by_key(|d| (d.tick, d.child_cell_id.unwrap_or(0)));
                (
                    entry.samples.iter().copied().collect::<Vec<_>>(),
                    divisions,
                    entry.evicted_samples,
                )
            }
            None => (
                Vec::new(),
                Vec::new(),
                if whole_cell_evicted { 1 } else { 0 },
            ),
        };
        let observed_from_tick = samples.first().map(|sample| sample.tick);
        let observed_until_tick = samples.last().map(|sample| sample.tick);
        let known_start = cell.birth_tick.or(cell.observed_from);
        let started_late = known_start.is_some_and(|start| index.observation_start_tick > start)
            && cell.alive_now
            || known_start.is_some_and(|start| index.observation_start_tick > start);
        if started_late {
            gaps.insert(LineageUnavailableReasonV1::ObservationStartedLater);
        }
        if samples.is_empty() && evicted == 0 {
            let observed_during_session = cell
                .birth_tick
                .is_some_and(|birth| birth >= index.observation_start_tick)
                || cell.alive_now;
            if observed_during_session && cell.details_available {
                gaps.insert(LineageUnavailableReasonV1::NoEnergySeries);
            } else {
                gaps.insert(LineageUnavailableReasonV1::MissingEnergyHistory);
            }
        }
        LineageEnergySeriesV1 {
            cell_id: cell.id,
            samples,
            divisions,
            sampling_interval_ticks: LINEAGE_ENERGY_SAMPLE_INTERVAL_TICKS,
            capacity: LINEAGE_ENERGY_CAPACITY_PER_CELL as u32,
            evicted_samples: evicted,
            observed_from_tick,
            observed_until_tick,
            gaps: gaps.into_iter().collect(),
        }
    }

    fn build_branches(
        &self,
        index: &LineageIndex,
        component: &BTreeSet<u64>,
        work_limited: &mut bool,
    ) -> (Vec<LineageBranchV1>, BTreeMap<u64, u32>) {
        let mut branch_ids: BTreeSet<u64> = BTreeSet::new();
        for id in component {
            if let Some(branch) = index.cells.get(id).and_then(|cell| cell.branch_id) {
                branch_ids.insert(branch);
            }
        }
        if branch_ids.len() > SIM_V2_LINEAGE_MAX_BRANCHES {
            *work_limited = true;
        }
        let mut branches = Vec::new();
        let mut lanes = BTreeMap::new();
        for (lane, branch_id) in branch_ids
            .into_iter()
            .take(SIM_V2_LINEAGE_MAX_BRANCHES)
            .enumerate()
        {
            lanes.insert(branch_id, lane as u32);
            let members = index.branches.get(&branch_id);
            let members_in_component: Vec<u64> = members
                .map(|set| {
                    set.iter()
                        .copied()
                        .filter(|id| component.contains(id))
                        .collect()
                })
                .unwrap_or_default();
            let cells_known = members_in_component.len() as u64;
            let living_known = members_in_component
                .iter()
                .filter(|id| index.cells.get(id).is_some_and(|cell| cell.alive_now))
                .count() as u64;
            let exact = index.careers_evicted == 0
                && index.observed_events_evicted == 0
                && !index.any_partial_career
                && !*work_limited
                && members_in_component.iter().all(|id| {
                    index.cells.get(id).is_some_and(|cell| {
                        cell.details_available
                            && !cell
                                .gaps
                                .contains(&LineageUnavailableReasonV1::ObservationStartedLater)
                            && !cell
                                .gaps
                                .contains(&LineageUnavailableReasonV1::MissingParentRecord)
                            && !cell
                                .gaps
                                .contains(&LineageUnavailableReasonV1::MissingEventHistory)
                    })
                });
            let living_cells = if exact {
                LineageCountV1::exact(living_known)
            } else {
                LineageCountV1::lower_bound(living_known)
            };
            let (fate, fate_confirmed) = if living_known > 0 {
                (LineageBranchFateV1::Alive, true)
            } else if cells_known > 0 && exact {
                (LineageBranchFateV1::Extinct, true)
            } else {
                (LineageBranchFateV1::Unknown, false)
            };
            branches.push(LineageBranchV1 {
                branch_id,
                lane: lane as u32,
                root_cell_id: Some(branch_id),
                fate,
                fate_confirmed,
                cells_known,
                living_cells,
            });
        }
        branches.sort_by_key(|branch| branch.branch_id);
        for (index_lane, branch) in branches.iter().enumerate() {
            lanes.insert(branch.branch_id, index_lane as u32);
        }
        (branches, lanes)
    }

    fn family_summary_for(
        &self,
        index: &LineageIndex,
        component: &BTreeSet<u64>,
        branches: &[LineageBranchV1],
        complete: bool,
    ) -> LineageFamilySummaryV1 {
        let known_cells = component.len() as u64;
        let living_known = component
            .iter()
            .filter(|id| index.cells.get(id).is_some_and(|cell| cell.alive_now))
            .count() as u64;
        let exact = complete && index.careers_evicted == 0 && !index.any_partial_career;
        let living_cells = if exact {
            LineageCountV1::exact(living_known)
        } else {
            LineageCountV1::lower_bound(living_known)
        };
        LineageFamilySummaryV1 {
            known_cells,
            living_cells,
            branch_count: branches.len() as u64,
            extinct_branches: branches
                .iter()
                .filter(|branch| {
                    branch.fate == LineageBranchFateV1::Extinct && branch.fate_confirmed
                })
                .count() as u64,
            complete,
        }
    }

    fn node_for(
        &self,
        index: &LineageIndex,
        id: u64,
        lanes: &BTreeMap<u64, u32>,
    ) -> LineageMapNodeV1 {
        let cell = index.cells.get(&id).expect("node cell exists");
        let status = if cell.alive_now {
            LineageLifeStatusV1::Alive
        } else if cell.death_tick.is_some() {
            LineageLifeStatusV1::Dead
        } else {
            LineageLifeStatusV1::Unknown
        };
        let (children, living_children) = self.child_counts_for(index, cell);
        let latest_change = index
            .events
            .iter()
            .rev()
            .find(|event| {
                event.cell_id == id
                    && matches!(
                        event.kind,
                        LineageEventKindV1::Mutation
                            | LineageEventKindV1::ProgramReplacement
                            | LineageEventKindV1::HorizontalTransfer
                            | LineageEventKindV1::Crossover
                    )
                    && event
                        .change
                        .as_ref()
                        .is_some_and(|change| change.kind != LineageProgramChangeKindV1::Identical)
            })
            .and_then(|event| event.change.clone());
        LineageMapNodeV1 {
            cell_id: id,
            status,
            details_available: cell.details_available,
            genome: cell.genome.clone(),
            birth_genome: cell.birth_genome.clone(),
            birth_tick: cell.birth_tick,
            death_tick: cell.death_tick,
            birth_depth: cell.birth_depth,
            parent_cell_id: cell.parent_cell_id,
            origin: cell.origin,
            origin_confirmed: cell.origin_confirmed,
            lineage_id: cell.lineage_id,
            branch_id: cell.branch_id,
            branch_lane: cell
                .branch_id
                .and_then(|branch| lanes.get(&branch).copied())
                .unwrap_or(0),
            children,
            living_children,
            latest_change,
            gaps: cell.gaps.iter().copied().collect(),
        }
    }

    fn passport_for(
        &self,
        index: &LineageIndex,
        cell: &IndexedCell,
        work_limited: &mut bool,
    ) -> LineagePassportV1 {
        let status = if cell.alive_now {
            LineageLifeStatusV1::Alive
        } else if cell.death_tick.is_some() {
            LineageLifeStatusV1::Dead
        } else {
            LineageLifeStatusV1::Unknown
        };
        let snapshot_tick = self.tick_u64();
        let end_tick = cell.death_tick.unwrap_or(snapshot_tick);
        let (age_ticks, age_lower_bound) = if let Some(birth) = cell.birth_tick {
            (Some(end_tick.saturating_sub(birth)), false)
        } else if let Some(observed) = cell.observed_from {
            (Some(end_tick.saturating_sub(observed)), true)
        } else {
            (None, true)
        };
        let (energy_q16_16, biomass_q16_16, measured_at_tick) = if cell.alive_now {
            (cell.energy_q16_16, cell.biomass_q16_16, Some(snapshot_tick))
        } else if let Some(last) = self
            .lineage_observations
            .energy
            .get(&cell.id)
            .and_then(|entry| entry.samples.back().copied())
        {
            (
                Some(last.energy_q16_16),
                last.biomass_q16_16,
                Some(last.tick),
            )
        } else {
            (None, None, None)
        };
        let (direct_children, living_children) = self.child_counts_for(index, cell);
        let (direct_descendants, living_descendants, descendant_work) =
            self.descendant_counts_for(index, cell.id);
        if descendant_work {
            *work_limited = true;
        }
        let (branch_fate, branch_fate_confirmed) = if cell.alive_now
            || (living_descendants.kind != LineageCountKindV1::Unknown
                && living_descendants.value > 0)
        {
            (LineageBranchFateV1::Alive, true)
        } else if direct_descendants.kind == LineageCountKindV1::Exact
            && index.careers_evicted == 0
            && index.observed_events_evicted == 0
            && !index.any_partial_career
            && !*work_limited
        {
            (LineageBranchFateV1::Extinct, true)
        } else {
            (LineageBranchFateV1::Unknown, false)
        };
        LineagePassportV1 {
            cell_id: cell.id,
            status,
            origin: cell.origin,
            origin_confirmed: cell.origin_confirmed,
            birth_tick: cell.birth_tick,
            observed_from: cell.observed_from,
            death_tick: cell.death_tick,
            death_cause: cell.death_cause,
            birth_depth: cell.birth_depth,
            age_ticks,
            age_lower_bound,
            energy_q16_16,
            biomass_q16_16,
            measured_at_tick,
            genome: cell.genome.clone(),
            birth_genome: cell.birth_genome.clone(),
            parent_cell_id: cell.parent_cell_id,
            parent_genome_at_division: cell.parent_genome_at_division.clone(),
            origin_event_id: cell.origin_event_id,
            direct_children,
            living_children,
            direct_descendants,
            living_descendants,
            branch_fate,
            branch_fate_confirmed,
            counters: cell.counters.clone(),
            gaps: cell.gaps.iter().copied().collect(),
        }
    }

    fn event_dto(&self, event: &IndexedEvent, lanes: &BTreeMap<u64, u32>) -> LineageJournalEventV1 {
        LineageJournalEventV1 {
            event_id: event.event_id,
            tick: event.tick,
            sequence: event.sequence,
            kind: event.kind,
            cell_id: event.cell_id,
            related_cell_id: event.related_cell_id,
            donor_genome: event.donor_genome.clone(),
            genome_before: event.genome_before.clone(),
            genome_after: event.genome_after.clone(),
            change: event.change.clone(),
            branch_id: event.branch_id,
            lane: event
                .branch_id
                .and_then(|branch| lanes.get(&branch).copied())
                .unwrap_or(0),
            gaps: event.gaps.iter().copied().collect(),
        }
    }

    fn encode_map_cursor(&self, query: &GetLineageMapQueryV1, after_cell_id: u64) -> Vec<u8> {
        let mut cursor = self.cursor_prefix(MAP_CURSOR_MAGIC);
        cursor.extend_from_slice(&query.cell_id.to_le_bytes());
        match query.expand_cell_id {
            Some(expand) => {
                cursor.push(1);
                cursor.extend_from_slice(&expand.to_le_bytes());
            }
            None => {
                cursor.push(0);
                cursor.extend_from_slice(&0u64.to_le_bytes());
            }
        }
        append_cursor_u32(&mut cursor, query.max_depth);
        append_cursor_u32(&mut cursor, query.page.limit);
        cursor.extend_from_slice(&after_cell_id.to_le_bytes());
        debug_assert_eq!(cursor.len(), MAP_CURSOR_LEN);
        cursor
    }

    fn decode_map_cursor(
        &self,
        query: &GetLineageMapQueryV1,
        cursor: &[u8],
    ) -> Result<u64, SimV2ErrorV1> {
        self.parse_cursor_header(cursor, MAP_CURSOR_MAGIC, MAP_CURSOR_LEN, "lineage map")?;
        let focus = read_cursor_u64(cursor, 44)?;
        let expand_present = read_cursor_bool(cursor, 52)?;
        let expand = read_cursor_u64(cursor, 53)?;
        let max_depth = read_cursor_u32(cursor, 61)?;
        let limit = read_cursor_u32(cursor, 65)?;
        let after = read_cursor_u64(cursor, 69)?;
        let expand_matches = match query.expand_cell_id {
            Some(value) => expand_present && expand == value,
            None => !expand_present,
        };
        if focus != query.cell_id
            || !expand_matches
            || max_depth != query.max_depth
            || limit != query.page.limit
        {
            return Err(qerr(
                SimErrorCode::InvalidPayload,
                false,
                "lineage map cursor does not match query parameters",
            ));
        }
        Ok(after)
    }

    fn encode_journal_cursor(
        &self,
        query: &GetLineageJournalQueryV1,
        last_tick: u64,
        last_event_id: u64,
    ) -> Vec<u8> {
        let mut cursor = self.cursor_prefix(JOURNAL_CURSOR_MAGIC);
        cursor.extend_from_slice(&query.focus_cell_id.to_le_bytes());
        append_cursor_u32(&mut cursor, query.page.limit);
        cursor.extend_from_slice(&last_tick.to_le_bytes());
        cursor.extend_from_slice(&last_event_id.to_le_bytes());
        debug_assert_eq!(cursor.len(), JOURNAL_CURSOR_LEN);
        cursor
    }

    fn decode_journal_cursor(
        &self,
        query: &GetLineageJournalQueryV1,
        cursor: &[u8],
    ) -> Result<(u64, u64), SimV2ErrorV1> {
        self.parse_cursor_header(
            cursor,
            JOURNAL_CURSOR_MAGIC,
            JOURNAL_CURSOR_LEN,
            "lineage journal",
        )?;
        let focus = read_cursor_u64(cursor, 44)?;
        let limit = read_cursor_u32(cursor, 52)?;
        let last_tick = read_cursor_u64(cursor, 56)?;
        let last_event_id = read_cursor_u64(cursor, 64)?;
        if focus != query.focus_cell_id || limit != query.page.limit {
            return Err(qerr(
                SimErrorCode::InvalidPayload,
                false,
                "lineage journal cursor does not match query parameters",
            ));
        }
        Ok((last_tick, last_event_id))
    }

    pub(crate) fn query_lineage_head(
        &self,
        _query: &GetLineageHeadQueryV1,
    ) -> Result<LineageHeadViewV1, SimV2ErrorV1> {
        self.charge_query_work_v2(1)?;
        let view = LineageHeadViewV1 {
            snapshot: self.current_snapshot(),
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid LineageHeadViewV1: {error}"),
            )
        })?;
        Ok(view)
    }

    pub(crate) fn query_lineage_map(
        &self,
        query: &GetLineageMapQueryV1,
    ) -> Result<LineageMapViewV1, SimV2ErrorV1> {
        let index = self.lineage_index()?;
        let focus = query.cell_id;
        if !index.cells.contains_key(&focus) {
            return Err(qerr(
                SimErrorCode::NotFound,
                false,
                format!("cell {focus} not found"),
            ));
        }
        let expanded = query.expand_cell_id.unwrap_or(focus);
        if !index.cells.contains_key(&expanded) {
            return Err(qerr(
                SimErrorCode::NotFound,
                false,
                format!("expanded cell {expanded} not found"),
            ));
        }
        let after_cursor = match &query.page.cursor {
            Some(cursor) => Some(self.decode_map_cursor(query, cursor)?),
            None => None,
        };

        // Reuse the same sorted neighbors for family counts, the depth
        // cutoff and expansion. Never scan every edge for each visible node.
        let adjacency = family_adjacency(&index);
        let (component, mut work_limited) = family_component(&adjacency, focus);
        let (branches, lanes) = self.build_branches(&index, &component, &mut work_limited);
        let mut neighborhood_limited = false;

        // Bounded neighborhood around focus plus the expanded node's direct
        // children/relations.
        let mut candidates: BTreeSet<u64> = BTreeSet::new();
        let mut visited_depth: BTreeMap<u64, u32> = BTreeMap::new();
        let mut queue = VecDeque::new();
        visited_depth.insert(focus, 0);
        queue.push_back(focus);
        let mut work = 0usize;
        while let Some(current) = queue.pop_front() {
            work = work.saturating_add(1);
            if work > LINEAGE_TRAVERSAL_WORK_LIMIT {
                work_limited = true;
                break;
            }
            let depth = visited_depth[&current];
            candidates.insert(current);
            let Some(neighbors) = adjacency.get(&current) else {
                continue;
            };
            if depth >= query.max_depth {
                if neighbors.iter().any(|neighbor| {
                    index.cells.contains_key(neighbor) && !visited_depth.contains_key(neighbor)
                }) {
                    // Explicit depth/work cutoff: the visible map neighbourhood
                    // is truncated and says so instead of silently dropping it.
                    neighborhood_limited = true;
                }
                continue;
            }
            for &neighbor in neighbors {
                if !index.cells.contains_key(&neighbor) {
                    continue;
                }
                if visited_depth
                    .get(&neighbor)
                    .is_none_or(|old| depth.saturating_add(1) < *old)
                {
                    visited_depth.insert(neighbor, depth.saturating_add(1));
                    queue.push_back(neighbor);
                }
            }
        }
        if query.expand_cell_id.is_some() {
            candidates.insert(expanded);
            if let Some(neighbors) = adjacency.get(&expanded) {
                candidates.extend(
                    neighbors
                        .iter()
                        .copied()
                        .filter(|id| index.cells.contains_key(id)),
                );
            }
        }
        let mut anchors: BTreeSet<u64> = BTreeSet::new();
        anchors.insert(focus);
        anchors.insert(expanded);
        let limit = query.page.limit as usize;
        let first_page = after_cursor.is_none();
        if first_page && limit < anchors.len() {
            return Err(qerr(
                SimErrorCode::InvalidPayload,
                false,
                "lineage map page limit is too small for focus and expanded cells",
            ));
        }
        let extras_all: Vec<u64> = candidates
            .iter()
            .copied()
            .filter(|id| !anchors.contains(id))
            .collect();
        let prior_extras: Vec<u64> = match after_cursor {
            Some(after) => extras_all
                .iter()
                .copied()
                .filter(|id| *id <= after)
                .collect(),
            None => Vec::new(),
        };
        let extras_available: Vec<u64> = match after_cursor {
            Some(after) => extras_all
                .iter()
                .copied()
                .filter(|id| *id > after)
                .collect(),
            None => extras_all.clone(),
        };
        if after_cursor.is_some() && extras_available.is_empty() {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                false,
                "lineage map cursor does not reference remaining nodes",
            ));
        }
        let extra_capacity = if first_page {
            limit - anchors.len()
        } else {
            limit
        };
        if !extras_available.is_empty() && extra_capacity == 0 {
            return Err(qerr(
                SimErrorCode::InvalidPayload,
                false,
                "lineage map page limit leaves no room to paginate nodes",
            ));
        }
        let has_more = extras_available.len() > extra_capacity;
        let page_extras: Vec<u64> = extras_available.into_iter().take(extra_capacity).collect();
        let next_cursor = if has_more {
            let after = page_extras.last().copied().or(after_cursor).unwrap_or(0);
            Some(self.encode_map_cursor(query, after))
        } else {
            None
        };
        // Anchors (focus/expanded) are returned only on the first page so a
        // multi-page read never repeats cell records. Later pages carry only
        // the newly reached cells; the client merges pages by cell_id.
        let mut page_ids: BTreeSet<u64> = BTreeSet::new();
        if first_page {
            page_ids.extend(anchors.iter().copied());
        }
        page_ids.extend(page_extras.iter().copied());
        let mut nodes: Vec<LineageMapNodeV1> = page_ids
            .iter()
            .map(|id| self.node_for(&index, *id, &lanes))
            .collect();
        nodes.sort_by_key(|node| node.cell_id);

        // Relations are emitted once, when at least one endpoint first appears
        // on this page; the other endpoint must be known from this or earlier
        // pages. This avoids both dangling edges to unloaded cells and repeats.
        let mut known_so_far: BTreeSet<u64> = anchors.clone();
        known_so_far.extend(prior_extras.iter().copied());
        known_so_far.extend(page_ids.iter().copied());
        let mut relations: Vec<LineageRelationV1> = index
            .relations
            .iter()
            .filter(|relation| {
                let touches_page = page_ids.contains(&relation.to_cell_id)
                    || relation
                        .from_cell_id
                        .is_some_and(|from| page_ids.contains(&from));
                let endpoints_known = known_so_far.contains(&relation.to_cell_id)
                    && relation
                        .from_cell_id
                        .is_none_or(|from| known_so_far.contains(&from));
                touches_page && endpoints_known
            })
            .cloned()
            .collect();
        relations.sort_by_key(|relation| relation.relation_id);
        if relations.len() > SIM_V2_LINEAGE_MAX_RELATIONS {
            relations.truncate(SIM_V2_LINEAGE_MAX_RELATIONS);
            work_limited = true;
        }

        let focus_cell = index.cells.get(&focus).expect("focus exists");
        let energy = self.energy_series_for(&index, focus_cell);
        let mut energy_notices = Vec::new();
        for gap in &energy.gaps {
            // "No samples yet" for a freshly observed short life is visible on
            // the energy series itself; only lost/late history narrows the
            // snapshot reliability window.
            if matches!(gap, LineageUnavailableReasonV1::NoEnergySeries) {
                continue;
            }
            let at_tick = match gap {
                LineageUnavailableReasonV1::ObservationStartedLater => Some(
                    energy
                        .observed_from_tick
                        .unwrap_or(index.observation_start_tick),
                ),
                _ => None,
            };
            energy_notices.push(LineageNoticeV1 {
                reason: *gap,
                at_tick,
            });
        }
        let mut passport = self.passport_for(&index, focus_cell, &mut work_limited);
        // The passport is calculated from the family index, independently of
        // the display radius. A hidden cousin cannot invalidate its counts.
        if work_limited {
            passport
                .gaps
                .push(LineageUnavailableReasonV1::WorkLimitReached);
            passport.gaps.sort_by_key(|reason| reason.as_u16());
            passport.gaps.dedup();
        }
        // Expansion can fill the last gap left by the initial breadth limit.
        // Keep real work caps and archive losses independent of that limit.
        if neighborhood_limited && !component.is_subset(&candidates) {
            energy_notices.push(LineageNoticeV1 {
                reason: LineageUnavailableReasonV1::WorkLimitReached,
                at_tick: None,
            });
        }
        let mut focus_events: Vec<LineageJournalEventV1> = index
            .events
            .iter()
            .filter(|event| event.cell_id == focus || event.related_cell_id == Some(focus))
            .map(|event| self.event_dto(event, &lanes))
            .collect();
        if focus_events.len() > SIM_V2_LINEAGE_MAX_FOCUS_EVENTS {
            let skip = focus_events.len() - SIM_V2_LINEAGE_MAX_FOCUS_EVENTS;
            focus_events.drain(..skip);
            work_limited = true;
        }
        let base_completeness = build_completeness(&index, &component, work_limited, Vec::new());
        let completeness = build_completeness(&index, &component, work_limited, energy_notices);
        let family =
            self.family_summary_for(&index, &component, &branches, base_completeness.complete);
        let view = LineageMapViewV1 {
            snapshot: self.current_snapshot(),
            focus_cell_id: focus,
            expanded_cell_id: expanded,
            nodes,
            relations,
            focus_events,
            energy,
            passport,
            family,
            branches,
            completeness,
            next_cursor,
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid LineageMapViewV1: {error}"),
            )
        })?;
        Ok(view)
    }

    pub(crate) fn query_lineage_journal(
        &self,
        query: &GetLineageJournalQueryV1,
    ) -> Result<LineageJournalViewV1, SimV2ErrorV1> {
        let index = self.lineage_index()?;
        let focus = query.focus_cell_id;
        if !index.cells.contains_key(&focus) {
            return Err(qerr(
                SimErrorCode::NotFound,
                false,
                format!("cell {focus} not found"),
            ));
        }
        let after = match &query.page.cursor {
            Some(cursor) => Some(self.decode_journal_cursor(query, cursor)?),
            None => None,
        };
        let (component, mut work_limited) = family_component(&family_adjacency(&index), focus);
        let (branches, lanes) = self.build_branches(&index, &component, &mut work_limited);
        let all_events: Vec<&IndexedEvent> = index
            .events
            .iter()
            .filter(|event| {
                component.contains(&event.cell_id)
                    || event
                        .related_cell_id
                        .is_some_and(|related| component.contains(&related))
            })
            .collect();
        let available_events: Vec<&IndexedEvent> = match after {
            Some((last_tick, last_event_id)) => all_events
                .iter()
                .copied()
                .filter(|event| (event.tick, event.event_id) > (last_tick, last_event_id))
                .collect(),
            None => all_events.clone(),
        };
        if after.is_some() && available_events.is_empty() {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                false,
                "lineage journal cursor does not reference remaining events",
            ));
        }
        let limit = (query.page.limit as usize).min(SIM_V2_LINEAGE_MAX_EVENTS);
        let has_more = available_events.len() > limit;
        let page_events: Vec<LineageJournalEventV1> = available_events
            .iter()
            .take(limit)
            .map(|event| self.event_dto(event, &lanes))
            .collect();
        let next_cursor = if has_more {
            page_events
                .last()
                .map(|event| self.encode_journal_cursor(query, event.tick, event.event_id))
        } else {
            None
        };
        let completeness = build_completeness(&index, &component, work_limited, Vec::new());
        let family = self.family_summary_for(&index, &component, &branches, completeness.complete);
        let view = LineageJournalViewV1 {
            snapshot: self.current_snapshot(),
            focus_cell_id: focus,
            events: page_events,
            branches,
            family,
            completeness,
            next_cursor,
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid LineageJournalViewV1: {error}"),
            )
        })?;
        Ok(view)
    }

    fn ancestry_for(
        &self,
        index: &LineageIndex,
        start: u64,
    ) -> (
        BTreeMap<u64, u32>,
        bool,
        bool,
        BTreeSet<LineageUnavailableReasonV1>,
    ) {
        let mut ancestors = BTreeMap::new();
        let mut queue = VecDeque::new();
        ancestors.insert(start, 0u32);
        queue.push_back(start);
        let mut chain_complete = true;
        let mut work_limited = false;
        let mut gaps = BTreeSet::new();
        let mut work = 0usize;
        while let Some(id) = queue.pop_front() {
            work = work.saturating_add(1);
            if work > LINEAGE_TRAVERSAL_WORK_LIMIT {
                work_limited = true;
                gaps.insert(LineageUnavailableReasonV1::WorkLimitReached);
                chain_complete = false;
                break;
            }
            let Some(cell) = index.cells.get(&id) else {
                chain_complete = false;
                continue;
            };
            for gap in &cell.gaps {
                if matches!(
                    gap,
                    LineageUnavailableReasonV1::MissingParentRecord
                        | LineageUnavailableReasonV1::ArchiveEvicted
                        | LineageUnavailableReasonV1::ObservationStartedLater
                        | LineageUnavailableReasonV1::MissingParentGenome
                        | LineageUnavailableReasonV1::MissingEventHistory
                ) {
                    gaps.insert(*gap);
                }
            }
            if let Some(parent) = index.parents.get(&id) {
                let distance = ancestors[&id].saturating_add(1);
                if !ancestors.contains_key(parent) {
                    ancestors.insert(*parent, distance);
                    queue.push_back(*parent);
                }
            } else if !cell.origin_confirmed
                || !matches!(
                    cell.origin,
                    LineageOriginKindV1::Founder | LineageOriginKindV1::Injection
                )
            {
                chain_complete = false;
            }
        }
        (ancestors, chain_complete, work_limited, gaps)
    }

    pub(crate) fn query_lineage_relationship(
        &self,
        query: &GetLineageRelationshipQueryV1,
    ) -> Result<LineageRelationshipViewV1, SimV2ErrorV1> {
        let index = self.lineage_index()?;
        let left = query.left_cell_id;
        let right = query.right_cell_id;
        if !index.cells.contains_key(&left) {
            return Err(qerr(
                SimErrorCode::NotFound,
                false,
                format!("cell {left} not found"),
            ));
        }
        if !index.cells.contains_key(&right) {
            return Err(qerr(
                SimErrorCode::NotFound,
                false,
                format!("cell {right} not found"),
            ));
        }
        if left == right {
            let component: BTreeSet<u64> = [left].into_iter().collect();
            let completeness = build_completeness(&index, &component, false, Vec::new());
            let view = LineageRelationshipViewV1 {
                snapshot: self.current_snapshot(),
                left_cell_id: left,
                right_cell_id: right,
                kind: LineageRelationshipKindV1::SameCell,
                common_ancestors: vec![LineageCommonAncestorV1 {
                    cell_id: left,
                    generation_gap_left: 0,
                    generation_gap_right: 0,
                    confirmed: true,
                }],
                complete: completeness.complete,
                completeness,
            };
            view.validate().map_err(|error| {
                qerr(
                    SimErrorCode::Internal,
                    false,
                    format!("invalid LineageRelationshipViewV1: {error}"),
                )
            })?;
            return Ok(view);
        }
        let (left_ancestors, left_complete, left_work, left_gaps) = self.ancestry_for(&index, left);
        let (right_ancestors, right_complete, right_work, right_gaps) =
            self.ancestry_for(&index, right);
        let mut common: Vec<(u64, u32, u32)> = left_ancestors
            .iter()
            .filter_map(|(cell_id, left_gap)| {
                right_ancestors
                    .get(cell_id)
                    .map(|right_gap| (*cell_id, *left_gap, *right_gap))
            })
            .collect();
        let work_limited = left_work || right_work;
        let mut candidate_truncated = false;
        if !common.is_empty() {
            let min_sum = common
                .iter()
                .map(|(_, l, r)| l.saturating_add(*r))
                .min()
                .unwrap_or(0);
            common.retain(|(_, l, r)| l.saturating_add(*r) == min_sum);
            common.sort_by_key(|(cell_id, _, _)| *cell_id);
            if common.len() > SIM_V2_LINEAGE_MAX_COMMON_ANCESTORS {
                common.truncate(SIM_V2_LINEAGE_MAX_COMMON_ANCESTORS);
                candidate_truncated = true;
            }
        }
        let direct_ancestor = common
            .iter()
            .any(|(cell_id, _, _)| *cell_id == left || *cell_id == right);
        let siblings = common.iter().any(|(_, l, r)| *l == 1 && *r == 1);
        let kind = if !common.is_empty() {
            if direct_ancestor {
                LineageRelationshipKindV1::DirectAncestor
            } else if siblings {
                LineageRelationshipKindV1::Siblings
            } else {
                LineageRelationshipKindV1::Related
            }
        } else if left_complete && right_complete && !work_limited {
            LineageRelationshipKindV1::Unrelated
        } else {
            LineageRelationshipKindV1::Unknown
        };
        let common_ancestors: Vec<LineageCommonAncestorV1> = common
            .into_iter()
            .map(|(cell_id, left_gap, right_gap)| LineageCommonAncestorV1 {
                cell_id,
                generation_gap_left: left_gap,
                generation_gap_right: right_gap,
                confirmed: true,
            })
            .collect();
        let mut notices: BTreeMap<(Option<u64>, u16), LineageNoticeV1> = BTreeMap::new();
        {
            let mut add = |reason: LineageUnavailableReasonV1, at_tick: Option<u64>| {
                notices
                    .entry((at_tick, reason.as_u16()))
                    .or_insert(LineageNoticeV1 { reason, at_tick });
            };
            if kind != LineageRelationshipKindV1::Unrelated {
                for gap in left_gaps.iter().chain(right_gaps.iter()) {
                    if matches!(gap, LineageUnavailableReasonV1::WorkLimitReached)
                        || !left_complete
                        || !right_complete
                        || common_ancestors.is_empty()
                    {
                        add(*gap, None);
                    }
                }
            }
            if work_limited {
                add(LineageUnavailableReasonV1::WorkLimitReached, None);
            }
            if candidate_truncated {
                add(LineageUnavailableReasonV1::MultipleCandidates, None);
            }
        }
        let complete = if kind == LineageRelationshipKindV1::Unrelated {
            true
        } else {
            !work_limited && !candidate_truncated && left_complete && right_complete
        };
        if kind == LineageRelationshipKindV1::Unknown && notices.is_empty() {
            notices.insert(
                (
                    None,
                    LineageUnavailableReasonV1::MissingEventHistory.as_u16(),
                ),
                LineageNoticeV1 {
                    reason: LineageUnavailableReasonV1::MissingEventHistory,
                    at_tick: None,
                },
            );
        }
        let notices: Vec<LineageNoticeV1> = notices.into_values().collect();
        let reliable_from = [
            index.cells.get(&left).and_then(|cell| cell.observed_from),
            index.cells.get(&right).and_then(|cell| cell.observed_from),
        ]
        .into_iter()
        .flatten()
        .max();
        let completeness = LineageCompletenessV1 {
            complete,
            reliable_from_tick: reliable_from,
            notices,
        };
        let view = LineageRelationshipViewV1 {
            snapshot: self.current_snapshot(),
            left_cell_id: left,
            right_cell_id: right,
            kind,
            common_ancestors,
            complete,
            completeness,
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid LineageRelationshipViewV1: {error}"),
            )
        })?;
        Ok(view)
    }
}

fn wire_promoter_condition(condition: &Condition) -> LineagePromoterConditionV1 {
    let (source_kind, source_index) = match condition.source {
        ConditionSource::Channel(index) => (LineageConditionSourceKindV1::Channel, index),
        ConditionSource::GeneActive(index) => (LineageConditionSourceKindV1::GeneActive, index),
    };
    let op = match condition.op {
        CompareOp::Lt => LineageCompareOpV1::Lt,
        CompareOp::Le => LineageCompareOpV1::Le,
        CompareOp::Gt => LineageCompareOpV1::Gt,
        CompareOp::Ge => LineageCompareOpV1::Ge,
        CompareOp::Eq => LineageCompareOpV1::Eq,
        CompareOp::Ne => LineageCompareOpV1::Ne,
    };
    LineagePromoterConditionV1 {
        source_kind,
        source_index,
        op,
        threshold_q16_16: condition.threshold,
    }
}

fn wire_promoter(promoter: &vitagene_genome::Promoter) -> LineagePromoterV1 {
    LineagePromoterV1 {
        logic: match promoter.logic {
            PromoterLogic::All => LineagePromoterLogicV1::All,
            PromoterLogic::Any => LineagePromoterLogicV1::Any,
        },
        conditions: promoter
            .conditions
            .iter()
            .map(wire_promoter_condition)
            .collect(),
    }
}

fn native_condition(condition: &LineagePromoterConditionV1) -> Condition {
    let source = match condition.source_kind {
        LineageConditionSourceKindV1::Channel => ConditionSource::Channel(condition.source_index),
        LineageConditionSourceKindV1::GeneActive => {
            ConditionSource::GeneActive(condition.source_index)
        }
    };
    let op = match condition.op {
        LineageCompareOpV1::Lt => CompareOp::Lt,
        LineageCompareOpV1::Le => CompareOp::Le,
        LineageCompareOpV1::Gt => CompareOp::Gt,
        LineageCompareOpV1::Ge => CompareOp::Ge,
        LineageCompareOpV1::Eq => CompareOp::Eq,
        LineageCompareOpV1::Ne => CompareOp::Ne,
    };
    Condition {
        source,
        op,
        threshold: condition.threshold_q16_16,
    }
}

fn disassembly_gene_blocks(genome: &Genome) -> Vec<Vec<String>> {
    let text = vitagene_genome::disassemble(genome);
    let lines: Vec<String> = text.lines().map(|line| line.to_owned()).collect();
    let mut blocks = Vec::new();
    let mut current: Option<Vec<String>> = None;
    for line in lines {
        let is_gene = line.trim().starts_with("GENE ");
        let is_end = line.trim() == "END";
        if is_gene {
            if let Some(block) = current.take() {
                blocks.push(block);
            }
            current = Some(vec![line]);
        } else if let Some(block) = current.as_mut() {
            block.push(line);
            if is_end {
                blocks.push(current.take().unwrap());
            }
        }
    }
    if let Some(block) = current {
        blocks.push(block);
    }
    if blocks.len() == genome.genes.len() {
        return blocks;
    }
    // Defensive fallback: disassemble one gene at a time so line numbers and
    // context still point to concrete lines even if parsing above drifted.
    genome
        .genes
        .iter()
        .map(|gene| {
            let single = Genome::new(vec![gene.clone()]);
            vitagene_genome::disassemble(&single)
                .lines()
                .map(|line| line.to_owned())
                .collect()
        })
        .collect()
}

fn instruction_line_info(
    blocks: &[Vec<String>],
    gene_index: u16,
    pc: u32,
) -> (Option<String>, Option<u32>, Vec<String>) {
    let Some(block) = blocks.get(gene_index as usize) else {
        return (None, None, Vec::new());
    };
    let mut instruction_pc = 0u32;
    let mut target_line: Option<usize> = None;
    for (line_index, line) in block.iter().enumerate().skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || (trimmed.starts_with('L') && trimmed.ends_with(':')) {
            continue;
        }
        if instruction_pc == pc {
            target_line = Some(line_index);
            break;
        }
        instruction_pc = instruction_pc.saturating_add(1);
    }
    let Some(line_index) = target_line else {
        return (None, None, Vec::new());
    };
    let text = truncate_utf8(block[line_index].trim(), SIM_V2_LINEAGE_MAX_TEXT_BYTES).to_owned();
    let line_number = u32::try_from(line_index + 1).ok();
    let mut context = Vec::new();
    let start = line_index.saturating_sub(2);
    let end = (line_index + 2).min(block.len().saturating_sub(1));
    for (index, raw_line) in block.iter().enumerate().take(end + 1).skip(start) {
        if index == line_index {
            continue;
        }
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        context.push(truncate_utf8(line, SIM_V2_LINEAGE_MAX_TEXT_BYTES).to_owned());
        if context.len() >= 4 {
            break;
        }
    }
    (Some(text), line_number, context)
}

fn descriptor_for(reference: &GenomeRefV1, genome: &Genome) -> LineageGenomeDescriptorV1 {
    LineageGenomeDescriptorV1 {
        genome: reference.clone(),
        format_version: genome.format_version(),
        gene_count: genome.genes.len() as u32,
        instruction_count: genome.instruction_count() as u32,
        constant_count: genome.constants.len() as u32,
        noncoding_bytes: genome.noncoding.len() as u32,
        founder_sized: genome.is_founder_sized(),
        mutator: genome.mutator.map(|locus| LineageMutatorLocusV1 {
            fidelity_q16: locus.fidelity_q16,
            weights: locus.weights.to_vec(),
            crossover_weight: locus.crossover_weight,
        }),
    }
}

impl HostCore {
    fn decode_genome_ref(
        &self,
        reference: &GenomeRefV1,
    ) -> Result<Genome, LineageUnavailableReasonV1> {
        if reference.isa_version != u32::from(ISA_VERSION) {
            return Err(LineageUnavailableReasonV1::UnsupportedGenome);
        }
        let bytes = self
            .find_genome_bytes(reference)
            .ok_or(LineageUnavailableReasonV1::MissingGenome)?;
        Genome::decode(&bytes).map_err(|_| LineageUnavailableReasonV1::GenomeUndecodable)
    }

    fn encode_compare_cursor(
        &self,
        query: &CompareLineageGenomesQueryV1,
        next_offset: u32,
    ) -> Vec<u8> {
        let mut cursor = self.cursor_prefix(COMPARE_CURSOR_MAGIC);
        append_cursor_u32(&mut cursor, query.left.isa_version);
        cursor.extend_from_slice(query.left.digest.as_bytes());
        append_cursor_u32(&mut cursor, query.right.isa_version);
        cursor.extend_from_slice(query.right.digest.as_bytes());
        match &query.context {
            Some(context) => {
                cursor.push(1);
                cursor.extend_from_slice(&context.cell_id.to_le_bytes());
                match context.parent_cell_id {
                    Some(parent) => {
                        cursor.push(1);
                        cursor.extend_from_slice(&parent.to_le_bytes());
                    }
                    None => {
                        cursor.push(0);
                        cursor.extend_from_slice(&0u64.to_le_bytes());
                    }
                }
            }
            None => {
                cursor.push(0);
                cursor.extend_from_slice(&0u64.to_le_bytes());
                cursor.push(0);
                cursor.extend_from_slice(&0u64.to_le_bytes());
            }
        }
        append_cursor_u32(&mut cursor, query.page.limit);
        append_cursor_u32(&mut cursor, next_offset);
        debug_assert_eq!(cursor.len(), COMPARE_CURSOR_LEN);
        cursor
    }

    fn decode_compare_cursor(
        &self,
        query: &CompareLineageGenomesQueryV1,
        cursor: &[u8],
    ) -> Result<u32, SimV2ErrorV1> {
        self.parse_cursor_header(cursor, COMPARE_CURSOR_MAGIC, COMPARE_CURSOR_LEN, "compare")?;
        let left_isa = read_cursor_u32(cursor, 44)?;
        let left_digest = cursor
            .get(48..80)
            .ok_or_else(|| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
        let right_isa = read_cursor_u32(cursor, 80)?;
        let right_digest = cursor
            .get(84..116)
            .ok_or_else(|| qerr(SimErrorCode::InvalidPayload, false, "truncated cursor"))?;
        let context_present = read_cursor_bool(cursor, 116)?;
        let context_cell = read_cursor_u64(cursor, 117)?;
        let parent_present = read_cursor_bool(cursor, 125)?;
        let parent = read_cursor_u64(cursor, 126)?;
        let limit = read_cursor_u32(cursor, 134)?;
        let offset = read_cursor_u32(cursor, 138)?;
        let left_matches = left_isa == query.left.isa_version
            && left_digest == query.left.digest.as_bytes().as_slice();
        let right_matches = right_isa == query.right.isa_version
            && right_digest == query.right.digest.as_bytes().as_slice();
        let context_matches = match &query.context {
            Some(context) => {
                context_present
                    && context_cell == context.cell_id
                    && match context.parent_cell_id {
                        Some(parent_id) => parent_present && parent == parent_id,
                        None => !parent_present,
                    }
            }
            None => !context_present,
        };
        if !left_matches || !right_matches || !context_matches || limit != query.page.limit {
            return Err(qerr(
                SimErrorCode::InvalidPayload,
                false,
                "compare cursor does not match query parameters",
            ));
        }
        Ok(offset)
    }

    pub(crate) fn query_compare_genomes(
        &self,
        query: &CompareLineageGenomesQueryV1,
    ) -> Result<LineageGenomeComparisonViewV1, SimV2ErrorV1> {
        let left_genome = self.decode_genome_ref(&query.left);
        let right_genome = self.decode_genome_ref(&query.right);
        if left_genome.is_err() || right_genome.is_err() {
            let (side, reason) = match (&left_genome, &right_genome) {
                (Err(reason), _) => (LineageGenomeSideV1::Left, *reason),
                (_, Err(reason)) => (LineageGenomeSideV1::Right, *reason),
                _ => unreachable!(),
            };
            let mut view = LineageGenomeComparisonViewV1 {
                snapshot: self.current_snapshot(),
                left: query.left.clone(),
                right: query.right.clone(),
                available: false,
                unavailable_side: Some(side),
                unavailable_reason: Some(reason),
                left_description: left_genome
                    .as_ref()
                    .ok()
                    .map(|genome| descriptor_for(&query.left, genome)),
                right_description: right_genome
                    .as_ref()
                    .ok()
                    .map(|genome| descriptor_for(&query.right, genome)),
                alignment: LineageAlignmentBasisV1::AssumedByPosition,
                provenance: LineageCompareProvenanceV1 {
                    event_id: None,
                    event_kind: None,
                    event_tick: None,
                    confirmed: false,
                },
                summary: LineageGenomeChangeSummaryV1::default(),
                genes: Vec::new(),
                instructions: Vec::new(),
                constants: Vec::new(),
                noncoding: LineageNoncodingDiffV1 {
                    changed: false,
                    left_len: 0,
                    right_len: 0,
                    differing_bytes: 0,
                    bytes_added: 0,
                    bytes_removed: 0,
                },
                total_instruction_diffs: 0,
                next_cursor: None,
                gaps: vec![reason],
            };
            let _ = &mut view;
            self.charge_query_work_v2(1)?;
            view.validate().map_err(|error| {
                qerr(
                    SimErrorCode::Internal,
                    false,
                    format!("invalid LineageGenomeComparisonViewV1: {error}"),
                )
            })?;
            return Ok(view);
        }
        let left_genome = left_genome.expect("checked");
        let right_genome = right_genome.expect("checked");
        let offset = match &query.page.cursor {
            Some(cursor) => self.decode_compare_cursor(query, cursor)?,
            None => 0,
        };
        let compare_work = (left_genome.instruction_count() as u64)
            .saturating_add(right_genome.instruction_count() as u64)
            .saturating_add(left_genome.genes.len() as u64)
            .saturating_add(right_genome.genes.len() as u64)
            .saturating_add(1);
        self.charge_query_work_v2(compare_work)?;
        let report = genome_compare::compare(&left_genome, &right_genome).map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("genome compare failed: {error}"),
            )
        })?;
        let left_blocks = disassembly_gene_blocks(&left_genome);
        let right_blocks = disassembly_gene_blocks(&right_genome);
        let mut diff_by_index: BTreeMap<u32, &vitagene_genome_lab::compare::GeneDiff> =
            BTreeMap::new();
        for diff in &report.genes {
            diff_by_index.insert(diff.index, diff);
        }
        let gene_count = left_genome.genes.len().max(right_genome.genes.len());
        let mut genes = Vec::with_capacity(gene_count);
        for index in 0..gene_count {
            let left_gene = left_genome.genes.get(index);
            let right_gene = right_genome.genes.get(index);
            let diff = diff_by_index.get(&(index as u32)).copied();
            let kind = match diff.map(|d| d.kind) {
                Some(LabGeneKind::Added) => LineageGeneDiffKindV1::Added,
                Some(LabGeneKind::Removed) => LineageGeneDiffKindV1::Removed,
                Some(LabGeneKind::Modified) => LineageGeneDiffKindV1::Modified,
                None => LineageGeneDiffKindV1::Identical,
            };
            let promoter_changed = diff.is_some_and(|d| d.promoter_changed);
            genes.push(LineageGeneComparisonV1 {
                index: u16::try_from(index).unwrap_or(u16::MAX),
                kind,
                name_left: left_gene.map(|gene| gene.name.clone()),
                name_right: right_gene.map(|gene| gene.name.clone()),
                name_changed: diff.is_some_and(|d| d.name_changed),
                promoter_changed,
                // Promoters are always reported for a gene that exists on
                // that side, including identical genes/conditions. `None`
                // means only that the gene is absent on that side.
                promoter_left: left_gene.map(|gene| wire_promoter(&gene.promoter)),
                promoter_right: right_gene.map(|gene| wire_promoter(&gene.promoter)),
                priority_changed: diff.is_some_and(|d| d.priority_changed),
                priority_left: left_gene.map(|gene| gene.priority),
                priority_right: right_gene.map(|gene| gene.priority),
                expression_cost_changed: diff.is_some_and(|d| d.expression_cost_changed),
                expression_cost_left: left_gene.map(|gene| gene.expression_cost),
                expression_cost_right: right_gene.map(|gene| gene.expression_cost),
                instruction_count_left: left_gene.map(|gene| gene.instructions.len() as u32),
                instruction_count_right: right_gene.map(|gene| gene.instructions.len() as u32),
                instruction_diff_count: diff.map_or(0, |d| d.instruction_diffs.len() as u32),
            });
        }
        let mut instruction_rows: Vec<LineageInstructionDiffV1> = Vec::new();
        for diff in &report.genes {
            let left_gene = left_genome.genes.get(diff.index as usize);
            let right_gene = right_genome.genes.get(diff.index as usize);
            for word in &diff.instruction_diffs {
                let kind = match word.kind {
                    LabWordKind::Replaced => LineageWordDiffKindV1::Replaced,
                    LabWordKind::Inserted => LineageWordDiffKindV1::Inserted,
                    LabWordKind::Removed => LineageWordDiffKindV1::Removed,
                };
                let (left_text, left_line, left_context) =
                    instruction_line_info(&left_blocks, diff.index as u16, word.pc);
                let (right_text, right_line, right_context) =
                    instruction_line_info(&right_blocks, diff.index as u16, word.pc);
                instruction_rows.push(LineageInstructionDiffV1 {
                    gene_index: u16::try_from(diff.index).unwrap_or(u16::MAX),
                    gene_name_left: left_gene.map(|gene| gene.name.clone()),
                    gene_name_right: right_gene.map(|gene| gene.name.clone()),
                    pc: word.pc,
                    kind,
                    left_word: word.left,
                    right_word: word.right,
                    left_text,
                    right_text,
                    left_line,
                    right_line,
                    left_context,
                    right_context,
                });
            }
        }
        instruction_rows.sort_by_key(|row| (row.gene_index, row.pc));
        let constants: Vec<LineageConstantDiffV1> = report
            .constants
            .iter()
            .map(|constant| LineageConstantDiffV1 {
                index: constant.index,
                kind: match constant.kind {
                    LabConstantKind::Changed => LineageConstantDiffKindV1::Changed,
                    LabConstantKind::Inserted => LineageConstantDiffKindV1::Inserted,
                    LabConstantKind::Removed => LineageConstantDiffKindV1::Removed,
                },
                left: constant.left,
                right: constant.right,
            })
            .collect();
        let noncoding = LineageNoncodingDiffV1 {
            changed: report.noncoding.changed,
            left_len: report.noncoding.left_len,
            right_len: report.noncoding.right_len,
            differing_bytes: report.noncoding.differing_bytes,
            bytes_added: report.noncoding.bytes_added,
            bytes_removed: report.noncoding.bytes_removed,
        };
        let mutator_changed = left_genome.mutator != right_genome.mutator
            || left_genome.effective_mutator_locus() != right_genome.effective_mutator_locus();
        let summary = LineageGenomeChangeSummaryV1 {
            identical: report.summary.identical,
            gene_diffs: report.summary.gene_diffs,
            instruction_diffs: report.summary.instruction_diffs,
            metadata_changes: report.summary.metadata_changes,
            constant_diffs: report.summary.constant_diffs,
            noncoding_changed: report.summary.noncoding_changed,
            genes_added: report.summary.distance.genes_added,
            genes_removed: report.summary.distance.genes_removed,
            genes_modified: report.summary.distance.genes_modified,
            instructions_replaced: report.summary.distance.instructions_replaced,
            instructions_inserted: report.summary.distance.instructions_inserted,
            instructions_removed: report.summary.distance.instructions_removed,
            name_changes: report.summary.distance.name_changes,
            promoter_changes: report.summary.distance.promoter_changes,
            priority_changes: report.summary.distance.priority_changes,
            expression_cost_changes: report.summary.distance.expression_cost_changes,
            constant_pool_changes: report.summary.distance.constant_pool_changes,
            noncoding_differing_bytes: report.summary.distance.noncoding_differing_bytes,
            noncoding_bytes_added: report.summary.distance.noncoding_bytes_added,
            noncoding_bytes_removed: report.summary.distance.noncoding_bytes_removed,
            mutator_changed,
        };
        let total_instruction_diffs = instruction_rows.len() as u32;
        let limit = (query.page.limit as usize).min(SIM_V2_LINEAGE_MAX_COMPARE_ROWS);
        if offset as usize > instruction_rows.len() {
            return Err(qerr(
                SimErrorCode::StaleSnapshot,
                false,
                "compare cursor offset is past the instruction diff list",
            ));
        }
        let start = offset as usize;
        let end = start.saturating_add(limit).min(instruction_rows.len());
        let has_more = end < instruction_rows.len();
        let page_rows = instruction_rows[start..end].to_vec();
        let next_cursor = if has_more {
            Some(self.encode_compare_cursor(query, u32::try_from(end).unwrap_or(u32::MAX)))
        } else {
            None
        };
        let mut provenance = LineageCompareProvenanceV1 {
            event_id: None,
            event_kind: None,
            event_tick: None,
            confirmed: false,
        };
        if let Some(context) = &query.context
            && let Ok(index) = self.lineage_index()
        {
            let matched = index
                .events
                .iter()
                .filter(|event| {
                    event.cell_id == context.cell_id
                        && event.genome_before.as_ref() == Some(&query.left)
                        && event.genome_after.as_ref() == Some(&query.right)
                        && matches!(
                            event.kind,
                            LineageEventKindV1::Mutation
                                | LineageEventKindV1::Crossover
                                | LineageEventKindV1::HorizontalTransfer
                                | LineageEventKindV1::Injection
                                | LineageEventKindV1::Birth
                                | LineageEventKindV1::BirthUnchanged
                        )
                        && match context.parent_cell_id {
                            Some(parent) => event.related_cell_id == Some(parent),
                            None => event.related_cell_id.is_none(),
                        }
                })
                .min_by_key(|event| (event.tick, event.event_id));
            if let Some(event) = matched {
                provenance = LineageCompareProvenanceV1 {
                    event_id: Some(event.event_id),
                    event_kind: Some(event.kind),
                    event_tick: Some(event.tick),
                    confirmed: true,
                };
            }
        }
        let alignment = if report.alignment == AlignmentBasis::ConfirmedByProvenance {
            LineageAlignmentBasisV1::ConfirmedByProvenance
        } else {
            LineageAlignmentBasisV1::AssumedByPosition
        };
        let view = LineageGenomeComparisonViewV1 {
            snapshot: self.current_snapshot(),
            left: query.left.clone(),
            right: query.right.clone(),
            available: true,
            unavailable_side: None,
            unavailable_reason: None,
            left_description: Some(descriptor_for(&query.left, &left_genome)),
            right_description: Some(descriptor_for(&query.right, &right_genome)),
            alignment,
            provenance,
            summary,
            genes,
            instructions: page_rows,
            constants,
            noncoding,
            total_instruction_diffs,
            next_cursor,
            gaps: Vec::new(),
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid LineageGenomeComparisonViewV1: {error}"),
            )
        })?;
        Ok(view)
    }

    fn promoter_unavailable_target(
        genome: &GenomeRefV1,
        cell_id: Option<u64>,
        gene_index: u16,
        reason: LineageUnavailableReasonV1,
    ) -> LineagePromoterTargetResultV1 {
        LineagePromoterTargetResultV1 {
            genome: genome.clone(),
            cell_id,
            gene_index,
            gene_name: None,
            promoter: None,
            logic: None,
            outcome: LineagePromoterOutcomeV1::Unavailable,
            unavailable_reason: Some(reason),
            conditions: Vec::new(),
            inputs: Vec::new(),
        }
    }

    pub(crate) fn query_evaluate_promoters(
        &self,
        query: &EvaluateLineagePromotersQueryV1,
    ) -> Result<LineagePromoterEvaluationViewV1, SimV2ErrorV1> {
        let mut targets = Vec::with_capacity(query.targets.len());
        for target in &query.targets {
            self.charge_query_work_v2(1)?;
            let genome = match self.decode_genome_ref(&target.genome) {
                Ok(genome) => genome,
                Err(reason) => {
                    targets.push(Self::promoter_unavailable_target(
                        &target.genome,
                        target.cell_id,
                        target.gene_index,
                        reason,
                    ));
                    continue;
                }
            };
            self.charge_query_work_v2((genome.genes.len() as u64).saturating_add(1))?;
            let Some(gene) = genome.genes.get(target.gene_index as usize) else {
                targets.push(Self::promoter_unavailable_target(
                    &target.genome,
                    target.cell_id,
                    target.gene_index,
                    LineageUnavailableReasonV1::GeneNotFound,
                ));
                continue;
            };
            let (snapshot_channels, active_mask) = match target.cell_id {
                Some(cell_id) => {
                    let id = CellId::new(cell_id);
                    match self.sim.cells().get(id).filter(|cell| cell.is_alive()) {
                        Some(cell) => {
                            let inputs = self.sim.sense_inputs(id).unwrap_or_else(|| {
                                sense_inputs_for(
                                    self.sim.world(),
                                    cell,
                                    self.sim.tick(),
                                    self.sim.config().ruleset,
                                )
                            });
                            let mask = self.sim.vm_state(id).map(|state| {
                                let gene_count = self
                                    .sim
                                    .cells()
                                    .get(id)
                                    .and_then(|cell| self.sim.genomes().get(cell.genome))
                                    .map_or(0, |g| g.genes.len());
                                let mut active = Vec::with_capacity(gene_count);
                                for index in 0..gene_count {
                                    active.push(
                                        state.epigenome.active.get(index).copied().unwrap_or(true),
                                    );
                                }
                                active
                            });
                            (Some(inputs.channels), mask)
                        }
                        None => (None, None),
                    }
                }
                None => (None, None),
            };
            let mut channels = [0i32; 16];
            if let Some(snapshot) = &snapshot_channels {
                channels = *snapshot;
            }
            channels[1] = query.energy_q16_16;
            let active_closure = active_mask.as_ref();
            let active_for = |index: u8| -> bool {
                active_closure
                    .is_some_and(|mask| mask.get(index as usize).copied().unwrap_or(false))
            };
            let mut condition_results = Vec::with_capacity(gene.promoter.conditions.len());
            let mut inputs: Vec<LineagePromoterInputV1> = Vec::new();
            let mut input_index: BTreeMap<(u8, u8), usize> = BTreeMap::new();
            let mut first_unavailable: Option<LineageUnavailableReasonV1> = None;
            for condition in &gene.promoter.conditions {
                let wire_condition = wire_promoter_condition(condition);
                let (value, origin, reason) = match condition.source {
                    ConditionSource::Channel(1) => (
                        Some(query.energy_q16_16),
                        LineageInputOriginV1::PlayerOverride,
                        None,
                    ),
                    ConditionSource::Channel(index) => {
                        if let Some(snapshot) = &snapshot_channels {
                            (
                                Some(snapshot[index as usize]),
                                LineageInputOriginV1::Snapshot,
                                None,
                            )
                        } else {
                            (
                                None,
                                LineageInputOriginV1::Missing,
                                Some(LineageUnavailableReasonV1::MissingChannelInput),
                            )
                        }
                    }
                    ConditionSource::GeneActive(index) => {
                        if genome.genes.get(index as usize).is_none() {
                            (
                                None,
                                LineageInputOriginV1::Missing,
                                Some(LineageUnavailableReasonV1::MissingGeneActivity),
                            )
                        } else if active_mask.is_some() {
                            let active = active_for(index);
                            (
                                Some(if active { 65_536 } else { 0 }),
                                LineageInputOriginV1::Snapshot,
                                None,
                            )
                        } else {
                            (
                                None,
                                LineageInputOriginV1::Missing,
                                Some(LineageUnavailableReasonV1::MissingGeneActivity),
                            )
                        }
                    }
                };
                let outcome = if reason.is_some() {
                    if first_unavailable.is_none() {
                        first_unavailable = reason;
                    }
                    LineageTruthV1::Unknown
                } else {
                    let native = native_condition(&wire_condition);
                    let truth = native.eval(&channels, &active_for);
                    if truth {
                        LineageTruthV1::True
                    } else {
                        LineageTruthV1::False
                    }
                };
                condition_results.push(LineagePromoterConditionEvaluationV1 {
                    condition: wire_condition,
                    outcome,
                    value_q16_16: value,
                    origin,
                    unavailable_reason: reason,
                });
                let kind_key = match condition.source {
                    ConditionSource::Channel(_) => 0u8,
                    ConditionSource::GeneActive(_) => 1u8,
                };
                let key = (kind_key, condition.source.index());
                if let std::collections::btree_map::Entry::Vacant(entry) = input_index.entry(key) {
                    entry.insert(inputs.len());
                    inputs.push(LineagePromoterInputV1 {
                        source_kind: match condition.source {
                            ConditionSource::Channel(_) => LineageConditionSourceKindV1::Channel,
                            ConditionSource::GeneActive(_) => {
                                LineageConditionSourceKindV1::GeneActive
                            }
                        },
                        source_index: condition.source.index(),
                        value_q16_16: value,
                        origin,
                        unavailable_reason: reason,
                    });
                }
            }
            let promoter = wire_promoter(&gene.promoter);
            let logic = Some(promoter.logic);
            let (outcome, unavailable_reason) = if let Some(reason) = first_unavailable {
                (LineagePromoterOutcomeV1::Unavailable, Some(reason))
            } else if gene.promoter.is_satisfied(&channels, &active_for) {
                (LineagePromoterOutcomeV1::Satisfied, None)
            } else {
                (LineagePromoterOutcomeV1::Unsatisfied, None)
            };
            targets.push(LineagePromoterTargetResultV1 {
                genome: target.genome.clone(),
                cell_id: target.cell_id,
                gene_index: target.gene_index,
                gene_name: Some(gene.name.clone()),
                promoter: Some(promoter),
                logic,
                outcome,
                unavailable_reason,
                conditions: condition_results,
                inputs,
            });
        }
        let view = LineagePromoterEvaluationViewV1 {
            snapshot: self.current_snapshot(),
            energy_q16_16: query.energy_q16_16,
            targets,
        };
        view.validate().map_err(|error| {
            qerr(
                SimErrorCode::Internal,
                false,
                format!("invalid LineagePromoterEvaluationViewV1: {error}"),
            )
        })?;
        Ok(view)
    }
}

#[cfg(test)]
mod lineage_observation_bounds_tests {
    use super::*;

    #[test]
    fn energy_and_division_history_caps_are_enforced() {
        let mut obs = LineageObservations::default();
        let cells = LINEAGE_ENERGY_MAX_TRACKED_CELLS as u64 + 5;
        for cell_id in 1..=cells {
            obs.push_sample(cell_id, 60, 1, None);
        }
        assert_eq!(obs.energy.len(), LINEAGE_ENERGY_MAX_TRACKED_CELLS);
        assert_eq!(obs.global_samples, LINEAGE_ENERGY_MAX_TRACKED_CELLS);
        assert!(obs.evicted_energy_cells.contains(&1));
        assert!(!obs.energy.contains_key(&1));
        assert!(obs.energy.contains_key(&cells));

        let mut obs = LineageObservations::default();
        for index in 0..300u64 {
            obs.push_sample(1, 60 * (index + 1), 1, None);
        }
        let entry = obs.energy.get(&1).unwrap();
        assert_eq!(entry.samples.len(), LINEAGE_ENERGY_CAPACITY_PER_CELL);
        assert_eq!(
            entry.evicted_samples,
            300 - LINEAGE_ENERGY_CAPACITY_PER_CELL as u64
        );
        assert_eq!(obs.global_samples, LINEAGE_ENERGY_CAPACITY_PER_CELL);

        let mut obs = LineageObservations::default();
        let mut divisions = Vec::new();
        for index in 0..300u64 {
            divisions.push((9, 1000 + index, index + 1, None));
        }
        obs.record_tick(60, &divisions, &[]);
        let entry = obs.energy.get(&9).unwrap();
        assert_eq!(entry.divisions.len(), SIM_V2_LINEAGE_MAX_DIVISIONS);
        assert_eq!(
            entry.evicted_divisions,
            300 - SIM_V2_LINEAGE_MAX_DIVISIONS as u64
        );
        assert_eq!(obs.global_divisions, SIM_V2_LINEAGE_MAX_DIVISIONS);

        // Cross-cell division cap: each cell is individually below its cap,
        // but the session-wide total is bounded.
        let mut obs = LineageObservations::default();
        let per_cell = 100u64;
        for cell in 1..=700u64 {
            let batch: Vec<_> = (0..per_cell)
                .map(|index| (cell, 10_000 + index, index + 1, None))
                .collect();
            obs.record_tick(60, &batch, &[]);
        }
        assert!(obs.global_divisions <= LINEAGE_DIVISIONS_GLOBAL_CAPACITY);
        let stored: usize = obs.energy.values().map(|entry| entry.divisions.len()).sum();
        assert_eq!(stored, obs.global_divisions);
    }

    fn completeness_test_index() -> LineageIndex {
        LineageIndex {
            cells: BTreeMap::new(),
            events: Vec::new(),
            relations: Vec::new(),
            children: BTreeMap::new(),
            parents: BTreeMap::new(),
            branches: BTreeMap::new(),
            careers_evicted: 0,
            any_partial_career: false,
            max_partial_observed_from: None,
            observed_events_evicted: 0,
            transfers_evicted: 0,
            observation_start_tick: 0,
        }
    }

    #[test]
    fn completeness_uses_real_boundary_not_focus_birth_or_work_limit() {
        let mut index = completeness_test_index();
        let mut founder = new_indexed_cell(1, true, false);
        founder.birth_tick = Some(0);
        founder.observed_from = Some(0);
        let mut late_born = new_indexed_cell(78, true, true);
        late_born.birth_tick = Some(388);
        late_born.observed_from = Some(388);
        index.cells.insert(1, founder);
        index.cells.insert(78, late_born);
        let component: BTreeSet<u64> = [1, 78].into_iter().collect();

        // The later birth tick of the focus does not shift reliability.
        let complete = build_completeness(&index, &component, false, Vec::new());
        assert!(complete.complete);
        assert_eq!(complete.reliable_from_tick, Some(0));

        // A work-limited traversal is an explicit notice of that page.
        let limited = build_completeness(&index, &component, true, Vec::new());
        assert!(!limited.complete);
        assert_eq!(limited.reliable_from_tick, Some(0));
        assert!(
            limited
                .notices
                .iter()
                .any(|n| n.reason == LineageUnavailableReasonV1::WorkLimitReached)
        );

        // Actual late observation moves the boundary to the observation tick.
        let mut observed_late = new_indexed_cell(79, true, true);
        observed_late.birth_tick = Some(10);
        observed_late.observed_from = Some(388);
        observed_late
            .gaps
            .insert(LineageUnavailableReasonV1::ObservationStartedLater);
        index.cells.insert(79, observed_late);
        let mut component_late = component.clone();
        component_late.insert(79);
        let late = build_completeness(&index, &component_late, false, Vec::new());
        assert!(!late.complete);
        assert_eq!(late.reliable_from_tick, Some(388));
        assert!(late.notices.iter().any(|n| {
            n.reason == LineageUnavailableReasonV1::ObservationStartedLater
                && n.at_tick == Some(388)
        }));

        // Evicted archive/observations leave the boundary unknown.
        index.careers_evicted = 1;
        let evicted = build_completeness(&index, &component, false, Vec::new());
        assert_eq!(evicted.reliable_from_tick, None);
        index.careers_evicted = 0;
        index.observed_events_evicted = 1;
        let evicted_events = build_completeness(&index, &component, false, Vec::new());
        assert_eq!(evicted_events.reliable_from_tick, None);
    }
}
