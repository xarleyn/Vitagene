//! Cell lineage explorer state, deterministic layout, localization helpers
//! and read-only query coordination (VIT-258…VIT-262).
//!
//! This module is pure UI state: it never imports simulation internals and
//! never mutates the world. All data comes from protocol v2.4 DTOs delivered
//! through `SimBridge`; tests drive the same state with the shared protocol
//! test fixture supplied only by test/dev dependencies.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use vitagene_protocol::sim::{GenomeRefV1, PageRequestV1, SnapshotRefV1};
use vitagene_protocol::sim_v2_queries::{
    CompareLineageGenomesQueryV1, EvaluateLineagePromotersQueryV1, LineageAlignmentBasisV1,
    LineageBranchFateV1, LineageBranchV1, LineageCompareContextV1, LineageConditionSourceKindV1,
    LineageConstantDiffKindV1, LineageCountKindV1, LineageCountV1, LineageDeathCauseV1,
    LineageEnergySampleV1, LineageEnergySeriesV1, LineageEventKindV1, LineageGeneComparisonV1,
    LineageGeneDiffKindV1, LineageGenomeChangeSummaryV1, LineageGenomeComparisonViewV1,
    LineageGenomeSideV1, LineageInputOriginV1, LineageInstructionDiffV1, LineageJournalEventV1,
    LineageJournalViewV1, LineageLifeStatusV1, LineageMapNodeV1, LineageMapViewV1,
    LineageOriginKindV1, LineagePassportV1, LineageProgramChangeKindV1, LineageProgramChangeV1,
    LineagePromoterConditionV1, LineagePromoterEvaluationViewV1, LineagePromoterLogicV1,
    LineagePromoterOutcomeV1, LineagePromoterTargetResultV1, LineagePromoterTargetV1,
    LineagePromoterV1, LineageRelationKindV1, LineageRelationV1, LineageRelationshipViewV1,
    LineageTruthV1, LineageUnavailableReasonV1, LineageWordDiffKindV1, PhenotypeResultV1,
    SIM_V2_LINEAGE_MAX_COMPARE_ROWS, SIM_V2_LINEAGE_MAX_EVENTS, SIM_V2_LINEAGE_MAX_NODES,
};
use vitagene_protocol::{BranchId, WorldId};

use crate::i18n::{Language, sanitize_display, tr, tr_fmt};
use crate::timeline::format_q16_16;
use crate::ui_session::{FocusRegion, Overlay};

/// One whole energy unit in Q16.16.
pub(crate) const LINEAGE_Q16_ONE: i32 = 65_536;
/// Energy slider keyboard / pointer step (one energy unit in Q16.16).
pub(crate) const LINEAGE_SLIDER_STEP_Q16_16: i32 = LINEAGE_Q16_ONE;
/// Page size for map requests.
pub(crate) const LINEAGE_MAP_PAGE_LIMIT: u32 = SIM_V2_LINEAGE_MAX_NODES as u32;
/// Page size for journal requests.
pub(crate) const LINEAGE_JOURNAL_PAGE_LIMIT: u32 = SIM_V2_LINEAGE_MAX_EVENTS as u32;
/// Page size for genome comparison requests.
pub(crate) const LINEAGE_COMPARE_PAGE_LIMIT: u32 = SIM_V2_LINEAGE_MAX_COMPARE_ROWS as u32;
/// Default bounded pedigree depth requested around the focus cell.
pub(crate) const LINEAGE_MAP_MAX_DEPTH: u32 = 4;
/// Maximum automatic regenerations after a stale snapshot/epoch/revision.
pub(crate) const LINEAGE_HEAD_MAX_ATTEMPTS: u8 = 3;

// ---------------------------------------------------------------------------
// Layout constants (logical pixels before map zoom/pan)
// ---------------------------------------------------------------------------

pub(crate) const MAP_COLUMN_WIDTH: f32 = 196.0;
pub(crate) const MAP_ROW_HEIGHT: f32 = 118.0;
pub(crate) const MAP_NODE_RADIUS: f32 = 27.0;
pub(crate) const MAP_MARGIN_X: f32 = 96.0;
pub(crate) const MAP_MARGIN_Y: f32 = 86.0;
pub(crate) const MAP_LABEL_WIDTH: f32 = 162.0;
pub(crate) const MAP_LABEL_HEIGHT: f32 = 38.0;
pub(crate) const MAP_LABEL_OFFSET_Y: f32 = 34.0;
pub(crate) const MAP_HEADER_HEIGHT: f32 = 22.0;
pub(crate) const MAP_FOCUS_OUTSET: f32 = 4.0;
pub(crate) const MAP_LABEL_LINE: f32 = 14.0;
const MAP_LABEL_SCREEN_WIDTH: f32 = 184.0;
const MAP_FRAME_PADDING: f32 = 8.0;
pub(crate) const MAP_MIN_ZOOM: f32 = 0.28;
pub(crate) const MAP_MAX_ZOOM: f32 = 2.4;
/// Maximum number of cached world positions before old off-screen cells are
/// dropped (large families stay bounded).
pub(crate) const MAP_LAYOUT_CACHE_LIMIT: usize = 4096;

/// Deterministic branch palette; each branch colour is paired with a glyph or
/// line style in the legend so colour is never the only signal.
pub(crate) const LINEAGE_BRANCH_COLORS: [u32; 8] = [
    0x3F_D8_F2, // cyan
    0x4C_E3_9B, // green
    0xFF_7B_D5, // magenta
    0xFF_C8_57, // amber
    0xA7_8B_FF, // violet
    0xFF_8B_5C, // orange
    0x6C_D5_FF, // sky
    0xBC_E7_6A, // lime
];

pub(crate) fn branch_color_index(branch_id: Option<u64>, lane: u32) -> usize {
    match branch_id {
        Some(id) => {
            ((id.wrapping_add(u64::from(lane))) % LINEAGE_BRANCH_COLORS.len() as u64) as usize
        }
        None => (lane as usize) % LINEAGE_BRANCH_COLORS.len(),
    }
}

pub(crate) fn branch_color(branch_id: Option<u64>, lane: u32) -> u32 {
    LINEAGE_BRANCH_COLORS[branch_color_index(branch_id, lane)]
}

// ---------------------------------------------------------------------------
// Key / mode / return point
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LineageMode {
    Map,
    Journal,
}

impl LineageMode {
    pub(crate) const ALL: [LineageMode; 2] = [LineageMode::Map, LineageMode::Journal];

    pub(crate) const fn id(self) -> &'static str {
        match self {
            LineageMode::Map => "map",
            LineageMode::Journal => "journal",
        }
    }

    pub(crate) const fn label_key(self) -> &'static str {
        match self {
            LineageMode::Map => "lineage.mode.map",
            LineageMode::Journal => "lineage.mode.journal",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineageEntryOrigin {
    Inspector,
    Chronicle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LineageReturnPoint {
    pub origin: LineageEntryOrigin,
    pub overlay: Overlay,
    pub focus_region: FocusRegion,
    pub was_paused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct LineageWorldKey {
    pub world_id: Option<WorldId>,
    pub branch_id: Option<BranchId>,
    pub world_epoch: Option<u64>,
}

impl LineageWorldKey {
    pub(crate) fn from_snapshot(world_id: Option<WorldId>, snapshot: &SnapshotRefV1) -> Self {
        Self {
            world_id,
            branch_id: Some(snapshot.branch_id),
            world_epoch: Some(snapshot.world_epoch),
        }
    }

    pub(crate) fn matches_snapshot(&self, snapshot: &SnapshotRefV1) -> bool {
        self.branch_id == Some(snapshot.branch_id) && self.world_epoch == Some(snapshot.world_epoch)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineageLoadState {
    Idle,
    Loading,
    Loaded,
    Error,
    Stale,
    WorldChanged,
}

/// Keyboard focus area inside the lineage screen (cycles with Tab).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineageFocusArea {
    Map,
    JournalList,
    PromoterSlider,
    EnergyChart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PassportCompareTarget {
    ParentAtDivision,
    FounderGenome,
    OtherCell(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LineageCompareBlocker {
    FounderBaseGenome,
    MissingParentGenome,
    MissingPassportGenome,
    MissingGenome { cell_id: u64 },
    MissingAnchors,
    NoSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LineagePromoterBlocker {
    NeedComparison,
    NeedMoreData,
    GeneNotFound,
    NoPromoter { side: LineageGenomeSideV1 },
    MissingGenome { side: LineageGenomeSideV1 },
}

// ---------------------------------------------------------------------------
// Pending request correlation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingMap {
    pub request_id: u128,
    pub snapshot: SnapshotRefV1,
    pub cell_id: u64,
    pub merge: MapMergeKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MapMergeKind {
    Fresh,
    Expand(u64),
    More,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingJournal {
    pub request_id: u128,
    pub snapshot: SnapshotRefV1,
    pub focus_cell_id: u64,
    pub append: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompareSource {
    Passport,
    Journal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingCompare {
    pub request_id: u128,
    pub snapshot: SnapshotRefV1,
    pub source: CompareSource,
    pub left: GenomeRefV1,
    pub right: GenomeRefV1,
    pub context: Option<LineageCompareContextV1>,
    pub cursor: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingRelationship {
    pub request_id: u128,
    pub snapshot: SnapshotRefV1,
    pub left_cell_id: u64,
    pub right_cell_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PromoterSideKey {
    pub cell_id: u64,
    pub genome: GenomeRefV1,
    pub gene_index: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingPromoter {
    pub request_id: u128,
    pub snapshot: SnapshotRefV1,
    pub energy_q16_16: i32,
    pub left: PromoterSideKey,
    pub right: PromoterSideKey,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum CompareSpec {
    Ready {
        query: CompareLineageGenomesQueryV1,
        left: GenomeRefV1,
        right: GenomeRefV1,
        context: Option<LineageCompareContextV1>,
    },
    Blocked(LineageCompareBlocker),
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum PromoterSpec {
    Ready {
        query: EvaluateLineagePromotersQueryV1,
        left: PromoterSideKey,
        right: PromoterSideKey,
    },
    Blocked(LineagePromoterBlocker),
}

// ---------------------------------------------------------------------------
// Layout geometry
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LineageRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl LineageRect {
    pub(crate) fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }

    pub(crate) fn intersects(&self, other: &LineageRect) -> bool {
        self.x < other.x + other.w
            && self.x + self.w > other.x
            && self.y < other.y + other.h
            && self.y + self.h > other.y
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LineageNodeLayout {
    pub cell_id: u64,
    pub depth: u32,
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub label_rect: LineageRect,
    pub branch_id: Option<u64>,
    pub branch_lane: u32,
    pub parent_in_map: Option<u64>,
    pub is_focus: bool,
    pub is_path: bool,
    pub collapsed: bool,
    pub hidden_descendants: u64,
    pub has_more_children: bool,
    pub mutation: bool,
    pub dead: bool,
    pub death_tick: Option<u64>,
    pub branch_fate: Option<LineageBranchFateV1>,
    pub branch_fate_confirmed: bool,
    pub branch_end: bool,
    /// World-space point where the incoming-edge mutation marker is drawn
    /// (kept away from the A/B portrait badges).
    pub mutation_point: Option<(f32, f32)>,
    pub transfer_target: bool,
    pub crossover_target: bool,
    pub unknown_source: bool,
}

impl LineageNodeLayout {
    pub(crate) fn hit(&self, x: f32, y: f32) -> bool {
        let dx = x - self.x;
        let dy = y - self.y;
        dx * dx + dy * dy <= (self.radius + 8.0) * (self.radius + 8.0)
            || self.label_rect.contains(x, y)
    }
}

/// Dimensions in logical pixels. Text and focus rings stay readable when the
/// tree is fitted to a short window. At overview scales drop detail rows before
/// they reach the next portrait in this column.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LineageMapMetrics {
    pub radius: f32,
    pub label_width: f32,
    pub label_rows: usize,
}

impl LineageMapMetrics {
    pub(crate) fn new(zoom: f32, column_width: f32) -> Self {
        let row_height = MAP_ROW_HEIGHT * zoom;
        let min_radius = 12.0;
        let label_space = row_height - 2.0 * (min_radius + MAP_FOCUS_OUTSET) - 2.0;
        let label_rows = (label_space / MAP_LABEL_LINE).floor().clamp(0.0, 2.0) as usize;
        let radius_limit =
            (row_height - label_rows as f32 * MAP_LABEL_LINE - 2.0) * 0.5 - MAP_FOCUS_OUTSET;
        Self {
            radius: (MAP_NODE_RADIUS * zoom)
                .min(radius_limit)
                .clamp(min_radius, 52.0),
            label_width: (column_width * zoom - 12.0).clamp(40.0, MAP_LABEL_SCREEN_WIDTH),
            label_rows,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LineageEdgeLayout {
    pub relation_id: u64,
    pub kind: LineageRelationKindV1,
    pub from: Option<u64>,
    pub to: u64,
    pub from_point: (f32, f32),
    pub to_point: (f32, f32),
    pub control: (f32, f32),
    pub on_path: bool,
    pub confirmed: bool,
    pub tick: Option<u64>,
    pub synthetic: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct LineageLayout {
    pub nodes: Vec<LineageNodeLayout>,
    pub edges: Vec<LineageEdgeLayout>,
    pub path_cells: BTreeSet<u64>,
    pub path_edges: BTreeSet<u64>,
    pub columns: Vec<u32>,
    pub min_x: f32,
    pub max_x: f32,
    pub min_y: f32,
    pub max_y: f32,
}

impl LineageLayout {
    pub(crate) fn node(&self, cell_id: u64) -> Option<&LineageNodeLayout> {
        self.nodes.iter().find(|node| node.cell_id == cell_id)
    }

    /// Count centres on screen, excluding the portrait prefetch margin.
    pub(crate) fn visible_count(&self, state: &LineageScreenState, viewport: (f32, f32)) -> usize {
        let (width, height) = viewport;
        if width <= 1.0 || height <= 1.0 {
            return self.nodes.len();
        }
        self.nodes
            .iter()
            .filter(|node| {
                let (x, y) = state.world_to_screen(node.x, node.y);
                (0.0..width).contains(&x) && (MAP_HEADER_HEIGHT..height).contains(&y)
            })
            .count()
    }

    /// Reveal known hidden descendants before requesting additional pages.
    pub(crate) fn next_expansion(&self) -> Option<&LineageNodeLayout> {
        self.nodes
            .iter()
            .find(|node| node.collapsed && node.hidden_descendants > 0)
            .or_else(|| {
                self.nodes
                    .iter()
                    .find(|node| !node.collapsed && node.has_more_children)
            })
    }

    pub(crate) fn hit_test(&self, x: f32, y: f32) -> Option<u64> {
        // Reverse order keeps the most recently painted (focus/top) node first.
        self.nodes
            .iter()
            .rev()
            .find(|node| node.hit(x, y))
            .map(|node| node.cell_id)
    }

    /// Nodes whose visible circle/label intersects the map viewport.
    pub(crate) fn visible_nodes(
        &self,
        zoom: f32,
        pan_x: f32,
        pan_y: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) -> Vec<&LineageNodeLayout> {
        let margin = 80.0;
        self.nodes
            .iter()
            .filter(|node| {
                let sx = node.x * zoom + pan_x;
                let sy = node.y * zoom + pan_y;
                let r = node.radius * zoom + margin;
                sx + r >= 0.0 && sy + r >= 0.0 && sx - r <= viewport_w && sy - r <= viewport_h
            })
            .collect()
    }
}

/// Persistent per-cell world positions so updates/ticks do not move nodes.
#[derive(Debug, Clone, Default)]
pub(crate) struct LineageLayoutCache {
    pub positions: BTreeMap<u64, (u32, f32)>,
}

impl LineageLayoutCache {
    pub(crate) fn clear(&mut self) {
        self.positions.clear();
    }

    fn prune(&mut self, current: &BTreeSet<u64>) {
        if self.positions.len() <= MAP_LAYOUT_CACHE_LIMIT {
            return;
        }
        self.positions.retain(|id, _| current.contains(id));
        while self.positions.len() > MAP_LAYOUT_CACHE_LIMIT {
            let Some(first) = self.positions.keys().next().copied() else {
                break;
            };
            self.positions.remove(&first);
        }
    }
}

/// One rendered sample point of the energy chart in normalized [0,1] chart
/// coordinates (x right, y down).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct EnergyChartPoint {
    pub tick: u64,
    pub energy_q16_16: i32,
    pub biomass_q16_16: Option<i32>,
    pub segment: u32,
    pub x_norm: f32,
    pub y_norm: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EnergyDivisionMarker {
    pub tick: u64,
    pub child_cell_id: Option<u64>,
    pub x_norm: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EnergyChartKind {
    Empty,
    SinglePoint,
    Line,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EnergyChartModel {
    pub cell_id: u64,
    pub kind: EnergyChartKind,
    pub points: Vec<EnergyChartPoint>,
    /// Consecutive compatible samples grouped into polylines (segment changes
    /// and archive gaps break the line).
    pub segments: Vec<Vec<usize>>,
    pub divisions: Vec<EnergyDivisionMarker>,
    pub min_tick: u64,
    pub max_tick: u64,
    pub min_energy_q16_16: i32,
    pub max_energy_q16_16: i32,
    pub all_zero: bool,
    pub gaps: Vec<LineageUnavailableReasonV1>,
    pub observed_from_tick: Option<u64>,
    pub observed_until_tick: Option<u64>,
    pub evicted_samples: u64,
    pub sampling_interval_ticks: u32,
    pub capacity: u32,
    pub last_known_energy_q16_16: Option<i32>,
    pub last_known_tick: Option<u64>,
}

impl EnergyChartModel {
    pub(crate) fn from_series(
        series: &LineageEnergySeriesV1,
        passport: Option<&LineagePassportV1>,
    ) -> Self {
        let mut samples: Vec<LineageEnergySampleV1> = series.samples.clone();
        samples.sort_by_key(|sample| sample.tick);

        let last_known_energy_q16_16 = samples
            .last()
            .map(|sample| sample.energy_q16_16)
            .or_else(|| passport.and_then(|p| p.energy_q16_16));
        let last_known_tick = samples
            .last()
            .map(|sample| sample.tick)
            .or_else(|| passport.and_then(|p| p.measured_at_tick));

        if samples.is_empty() {
            return Self {
                cell_id: series.cell_id,
                kind: EnergyChartKind::Empty,
                points: Vec::new(),
                segments: Vec::new(),
                divisions: Vec::new(),
                min_tick: series.observed_from_tick.unwrap_or(0),
                max_tick: series.observed_until_tick.unwrap_or(0),
                min_energy_q16_16: 0,
                max_energy_q16_16: 0,
                all_zero: false,
                gaps: series.gaps.clone(),
                observed_from_tick: series.observed_from_tick,
                observed_until_tick: series.observed_until_tick,
                evicted_samples: series.evicted_samples,
                sampling_interval_ticks: series.sampling_interval_ticks,
                capacity: series.capacity,
                last_known_energy_q16_16,
                last_known_tick,
            };
        }

        let mut min_tick = samples.first().map_or(0, |s| s.tick);
        let mut max_tick = samples.last().map_or(0, |s| s.tick);
        for division in &series.divisions {
            min_tick = min_tick.min(division.tick);
            max_tick = max_tick.max(division.tick);
        }
        if let Some(from) = series.observed_from_tick {
            min_tick = min_tick.min(from);
        }
        if let Some(until) = series.observed_until_tick {
            max_tick = max_tick.max(until);
        }
        for gap in [
            passport.and_then(|p| p.birth_tick),
            passport.and_then(|p| p.death_tick),
        ]
        .into_iter()
        .flatten()
        {
            min_tick = min_tick.min(gap);
            max_tick = max_tick.max(gap);
        }
        if min_tick == max_tick {
            // Single-point histories still map to the centre of the chart.
            let tick = min_tick;
            min_tick = tick.saturating_sub(1);
            max_tick = tick.saturating_add(1);
        }
        let span = (max_tick - min_tick).max(1) as f32;

        let min_energy = samples.iter().map(|s| s.energy_q16_16).min().unwrap_or(0);
        let max_energy = samples.iter().map(|s| s.energy_q16_16).max().unwrap_or(0);
        let (scale_min, scale_max) = if min_energy == max_energy {
            (min_energy, max_energy.saturating_add(LINEAGE_Q16_ONE))
        } else {
            (min_energy, max_energy)
        };
        let energy_span = (i64::from(scale_max) - i64::from(scale_min)).max(1) as f32;

        let mut points: Vec<EnergyChartPoint> = samples
            .iter()
            .map(|sample| {
                let x_norm = ((sample.tick - min_tick) as f32 / span).clamp(0.0, 1.0);
                let y =
                    (i64::from(sample.energy_q16_16) - i64::from(scale_min)) as f32 / energy_span;
                EnergyChartPoint {
                    tick: sample.tick,
                    energy_q16_16: sample.energy_q16_16,
                    biomass_q16_16: sample.biomass_q16_16,
                    segment: sample.segment,
                    x_norm,
                    y_norm: (1.0 - y).clamp(0.0, 1.0),
                }
            })
            .collect();

        // Break polylines at explicit segment changes or non-increasing ticks;
        // incompatible measurements are never connected.
        let mut segments: Vec<Vec<usize>> = Vec::new();
        for (index, point) in points.iter().enumerate() {
            let start_new = if index == 0 {
                true
            } else {
                let previous = &points[index - 1];
                previous.segment != point.segment || point.tick <= previous.tick
            };
            if start_new {
                segments.push(vec![index]);
            } else if let Some(segment) = segments.last_mut() {
                segment.push(index);
            }
        }
        // A single isolated sample per segment is still represented as a dot.
        points.shrink_to_fit();

        let divisions = series
            .divisions
            .iter()
            .map(|division| EnergyDivisionMarker {
                tick: division.tick,
                child_cell_id: division.child_cell_id,
                x_norm: ((division.tick.saturating_sub(min_tick)) as f32 / span).clamp(0.0, 1.0),
            })
            .collect();
        let kind = if points.len() <= 1 {
            EnergyChartKind::SinglePoint
        } else {
            EnergyChartKind::Line
        };
        Self {
            cell_id: series.cell_id,
            kind,
            points,
            segments,
            divisions,
            min_tick,
            max_tick,
            min_energy_q16_16: scale_min,
            max_energy_q16_16: scale_max,
            all_zero: samples.iter().all(|s| s.energy_q16_16 == 0),
            gaps: series.gaps.clone(),
            observed_from_tick: series.observed_from_tick,
            observed_until_tick: series.observed_until_tick,
            evicted_samples: series.evicted_samples,
            sampling_interval_ticks: series.sampling_interval_ticks,
            capacity: series.capacity,
            last_known_energy_q16_16,
            last_known_tick,
        }
    }
}

// ---------------------------------------------------------------------------
// Journal git-like branch track model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JournalTrackDot {
    Founder,
    Birth,
    Event,
    Death,
    Replacement,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JournalTrackRow {
    pub event_id: u64,
    pub cell_id: u64,
    pub lane: u32,
    pub branch_id: Option<u64>,
    pub lanes_before: Vec<u32>,
    pub lanes_after: Vec<u32>,
    pub fork_from: Option<(u32, u32)>,
    /// Fork curves that leave this row's dot towards a child lane. The child
    /// lane then continues vertically through every intermediate row down to
    /// the child event row.
    pub fork_out: Vec<(u32, u32)>,
    /// True when there is no earlier parent row, so the renderer draws the
    /// legacy short inline fork on the child row itself.
    pub fork_from_inline: bool,
    pub dot: JournalTrackDot,
    pub branch_extinct_confirmed: bool,
    pub branch_fate_unknown: bool,
    pub ends_lane: bool,
}

/// Builds continuous lane spans and confirmed birth forks for every loaded
/// journal row. Runs over all loaded events so pagination/scroll never splits
/// a branch line; no edges are invented from unconfirmed relations.
pub(crate) fn build_journal_track(
    events: &[LineageJournalEventV1],
    branches: &[LineageBranchV1],
) -> Vec<JournalTrackRow> {
    if events.is_empty() {
        return Vec::new();
    }
    let mut cell_lane: BTreeMap<u64, u32> = BTreeMap::new();
    for event in events {
        let lane = event.lane.min(5);
        match event.kind {
            LineageEventKindV1::Death => {
                cell_lane.entry(event.cell_id).or_insert(lane);
            }
            _ => {
                cell_lane.insert(event.cell_id, lane);
            }
        }
    }
    let mut cell_rows: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    for (index, event) in events.iter().enumerate() {
        cell_rows.entry(event.cell_id).or_default().push(index);
    }
    let mut lane_first: BTreeMap<u32, usize> = BTreeMap::new();
    let mut lane_last: BTreeMap<u32, usize> = BTreeMap::new();
    for (index, event) in events.iter().enumerate() {
        let lane = event.lane.min(5);
        lane_first.entry(lane).or_insert(index);
        lane_last.insert(lane, index);
    }
    // Confirmed birth forks: the branch lane starts on the parent cell's row
    // (last parent event at or before the birth) instead of appearing only as
    // a short arc on the child row. Extending the lane span makes the branch
    // line continuous through every intermediate row, including down to a
    // later death row of the same branch.
    let mut fork_plans: Vec<(usize, usize, u32, u32, u32)> = Vec::new();
    let mut forks_at_row: BTreeMap<usize, Vec<(u32, u32)>> = BTreeMap::new();
    let mut inline_fork_rows: BTreeSet<usize> = BTreeSet::new();
    for (index, event) in events.iter().enumerate() {
        let child_lane = event.lane.min(5);
        let wants_fork = matches!(
            event.kind,
            LineageEventKindV1::Birth
                | LineageEventKindV1::BirthUnchanged
                | LineageEventKindV1::Mutation
        );
        if !wants_fork {
            continue;
        }
        let Some(parent) = event.related_cell_id else {
            continue;
        };
        let parent_cell_lane = cell_lane.get(&parent).copied();
        let parent_row = cell_rows
            .get(&parent)
            .and_then(|rows| rows.iter().rev().find(|row| **row < index).copied());
        if let Some(parent_row) = parent_row {
            let parent_lane = events[parent_row].lane.min(5);
            if parent_lane != child_lane {
                fork_plans.push((parent_row, index, parent_lane, child_lane, parent_lane));
                let entry = forks_at_row.entry(parent_row).or_default();
                if !entry.contains(&(parent_lane, child_lane)) {
                    entry.push((parent_lane, child_lane));
                }
                let first = lane_first.entry(child_lane).or_insert(parent_row);
                if parent_row < *first {
                    *first = parent_row;
                }
            }
        } else if parent_cell_lane.is_some_and(|parent_lane| parent_lane != child_lane) {
            inline_fork_rows.insert(index);
            // No earlier event row for the parent is loaded: keep the old
            // honest inline fork on the child row (no invented parent row).
        }
    }
    let mut rows = Vec::with_capacity(events.len());
    for (index, event) in events.iter().enumerate() {
        let lane = event.lane.min(5);
        let lanes_before: Vec<u32> = lane_first
            .iter()
            .filter_map(|(lane_id, first)| {
                let last = *lane_last.get(lane_id).unwrap_or(first);
                (*first < index && last >= index).then_some(*lane_id)
            })
            .collect();
        let lanes_after: Vec<u32> = lane_first
            .iter()
            .filter_map(|(lane_id, first)| {
                let last = *lane_last.get(lane_id).unwrap_or(first);
                (*first <= index && last > index).then_some(*lane_id)
            })
            .collect();
        let plan_parent_lane = fork_plans
            .iter()
            .find(|(_, child_row, _, _, _)| *child_row == index)
            .map(|(_, _, parent_lane, _, _)| *parent_lane);
        let fork_from = match event.kind {
            LineageEventKindV1::Birth
            | LineageEventKindV1::BirthUnchanged
            | LineageEventKindV1::Mutation => event
                .related_cell_id
                .and_then(|parent| {
                    plan_parent_lane
                        .or_else(|| cell_lane.get(&parent).copied())
                        .map(|parent_lane| (parent_lane, lane))
                })
                .filter(|(parent_lane, child_lane)| parent_lane != child_lane),
            _ => None,
        };
        let branch = event
            .branch_id
            .and_then(|branch_id| branches.iter().find(|branch| branch.branch_id == branch_id));
        let branch_extinct_confirmed = branch.is_some_and(|branch| {
            branch.fate == LineageBranchFateV1::Extinct && branch.fate_confirmed
        });
        let branch_fate_unknown = branch.is_none_or(|branch| {
            branch.fate == LineageBranchFateV1::Unknown || !branch.fate_confirmed
        });
        let ends_lane = lane_last.get(&lane).copied() == Some(index);
        let dot = match event.kind {
            LineageEventKindV1::Founder | LineageEventKindV1::Injection => JournalTrackDot::Founder,
            LineageEventKindV1::Death => JournalTrackDot::Death,
            LineageEventKindV1::ProgramReplacement => JournalTrackDot::Replacement,
            LineageEventKindV1::Birth
            | LineageEventKindV1::BirthUnchanged
            | LineageEventKindV1::Mutation => {
                if fork_from.is_some() || !lanes_before.contains(&lane) {
                    JournalTrackDot::Birth
                } else {
                    JournalTrackDot::Event
                }
            }
            _ => JournalTrackDot::Event,
        };
        rows.push(JournalTrackRow {
            event_id: event.event_id,
            cell_id: event.cell_id,
            lane,
            branch_id: event.branch_id,
            lanes_before,
            lanes_after,
            fork_from,
            fork_out: forks_at_row.remove(&index).unwrap_or_default(),
            fork_from_inline: inline_fork_rows.contains(&index),
            dot,
            branch_extinct_confirmed,
            branch_fate_unknown,
            ends_lane,
        });
    }
    rows
}

// ---------------------------------------------------------------------------
// Promoter slider model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PromoterSliderModel {
    pub min_q16_16: i32,
    pub max_q16_16: i32,
    pub step_q16_16: i32,
    pub value_q16_16: i32,
}

impl PromoterSliderModel {
    /// Accept localized unit values at the same precision as the readout.
    /// Reject out-of-range edits instead of silently checking another value.
    pub(crate) fn parse_input(&self, input: &str) -> Option<i32> {
        let normalized = input.replace(',', ".");
        let number = normalized.strip_prefix('-').unwrap_or(&normalized);
        let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
        if fraction.len() > 2 || !fraction.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let hundredths = whole
            .parse::<i64>()
            .ok()?
            .checked_mul(100)?
            .checked_add(format!("{fraction:0<2}").parse::<i64>().ok()?)?;
        let raw = hundredths
            .checked_mul(i64::from(LINEAGE_Q16_ONE))?
            .checked_add(50)?
            / 100;
        let raw = i32::try_from(if normalized.starts_with('-') {
            -raw
        } else {
            raw
        })
        .ok()?;
        (self.clamp_value(raw) == raw).then_some(raw)
    }

    pub(crate) fn clamp_value(&self, value: i32) -> i32 {
        value.clamp(self.min_q16_16, self.max_q16_16)
    }

    pub(crate) fn fraction(&self) -> f32 {
        let span = (i64::from(self.max_q16_16) - i64::from(self.min_q16_16)).max(1) as f32;
        ((i64::from(self.value_q16_16) - i64::from(self.min_q16_16)) as f32 / span).clamp(0.0, 1.0)
    }

    pub(crate) fn value_for_fraction(&self, fraction: f32) -> i32 {
        let fraction = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let span = i64::from(self.max_q16_16) - i64::from(self.min_q16_16);
        let raw = i64::from(self.min_q16_16) + (fraction as f64 * span as f64).round() as i64;
        let raw = raw.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        // Snap to the same whole-unit step used by keyboard control.
        let step = self.step_q16_16.max(1);
        let offset = raw.saturating_sub(self.min_q16_16);
        let snapped = if offset <= 0 {
            self.min_q16_16
        } else {
            let units = (i64::from(offset) + i64::from(step) / 2) / i64::from(step);
            self.min_q16_16
                .saturating_add(units.saturating_mul(i64::from(step)) as i32)
        };
        self.clamp_value(snapped)
    }

    /// Applies one keyboard step; returns `true` when the value changed.
    pub(crate) fn apply_key(&mut self, key: &str) -> bool {
        let before = self.value_q16_16;
        let page = self.step_q16_16.saturating_mul(4);
        let next = match key {
            "left" | "down" => self.value_q16_16.saturating_sub(self.step_q16_16),
            "right" | "up" => self.value_q16_16.saturating_add(self.step_q16_16),
            "pageup" => self.value_q16_16.saturating_add(page),
            "pagedown" => self.value_q16_16.saturating_sub(page),
            "home" => self.min_q16_16,
            "end" => self.max_q16_16,
            _ => return false,
        };
        self.value_q16_16 = self.clamp_value(next);
        self.value_q16_16 != before
    }
}

// ---------------------------------------------------------------------------
// Main screen state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) struct LineageScreenState {
    pub key: LineageWorldKey,
    pub return_point: Option<LineageReturnPoint>,
    pub mode: LineageMode,
    pub focus_cell_id: Option<u64>,
    pub selected_event_id: Option<u64>,
    pub anchor_a: Option<u64>,
    pub anchor_b: Option<u64>,
    pub selected_gene: Option<u16>,
    pub passport_target: PassportCompareTarget,
    pub passport_picker_open: bool,
    pub active_snapshot: Option<SnapshotRefV1>,
    pub world_changed_notice: bool,

    // Map data and viewport
    pub map: Option<LineageMapViewV1>,
    pub map_nodes: BTreeMap<u64, LineageMapNodeV1>,
    pub map_relations: BTreeMap<u64, LineageRelationV1>,
    pub map_state: LineageLoadState,
    pub map_error: Option<String>,
    pub map_loading_more: bool,
    pub map_expand_cell: Option<u64>,
    pub map_more_requested: bool,
    pub collapsed: BTreeSet<u64>,
    pub layout_cache: LineageLayoutCache,
    pub map_column_width: f32,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    pub map_view_initialized: bool,
    pub map_fitted_viewport: Option<(f32, f32)>,
    pub map_fit_pending: bool,
    pub map_view_manual: bool,
    pub last_window_size: Option<(f32, f32)>,
    pub pending_map: Option<PendingMap>,

    // Journal data
    pub journal: Option<LineageJournalViewV1>,
    pub journal_events: Vec<LineageJournalEventV1>,
    pub journal_focus_cell_id: Option<u64>,
    pub journal_state: LineageLoadState,
    pub journal_error: Option<String>,
    pub journal_next_cursor: Option<Vec<u8>>,
    pub journal_scroll: f32,
    pub journal_page: u32,
    pub journal_append_requested: bool,
    pub pending_journal: Option<PendingJournal>,

    // Passport genome comparison (map right panel)
    pub passport_compare: Option<LineageGenomeComparisonViewV1>,
    pub passport_compare_state: LineageLoadState,
    pub passport_compare_error: Option<String>,
    pub passport_compare_blocker: Option<LineageCompareBlocker>,
    pub passport_compare_more_requested: bool,
    pub pending_passport_compare: Option<PendingCompare>,

    // Journal A/B genome comparison (journal right panel)
    pub journal_compare: Option<LineageGenomeComparisonViewV1>,
    pub journal_compare_state: LineageLoadState,
    pub journal_compare_error: Option<String>,
    pub journal_compare_blocker: Option<LineageCompareBlocker>,
    pub journal_compare_more_requested: bool,
    pub pending_journal_compare: Option<PendingCompare>,

    // Relationship
    pub relationship: Option<LineageRelationshipViewV1>,
    pub relationship_state: LineageLoadState,
    pub relationship_error: Option<String>,
    pub pending_relationship: Option<PendingRelationship>,

    // Promoter check
    pub promoter_evaluation: Option<LineagePromoterEvaluationViewV1>,
    pub promoter_state: LineageLoadState,
    pub promoter_error: Option<String>,
    pub promoter_blocker: Option<LineagePromoterBlocker>,
    pub promoter_energy_q16_16: i32,
    pub promoter_energy_user_set: bool,
    pub promoter_energy_initialized: bool,
    pub promoter_input: Option<String>,
    pub promoter_details_open: bool,
    pub journal_picker: Option<char>,
    pub promoter_min_q16_16: i32,
    pub promoter_max_q16_16: i32,
    pub pending_promoter: Option<PendingPromoter>,

    // Request outbox flags
    pub map_request_needed: bool,
    pub journal_request_needed: bool,
    pub passport_compare_request_needed: bool,
    pub journal_compare_request_needed: bool,
    pub relationship_request_needed: bool,
    pub promoter_request_needed: bool,

    // Live-world head snapshot generation (VIT-257/258): one generation is
    // bound to one SnapshotRefV1 obtained from GetLineageHead.
    pub head_request_id: Option<u128>,
    pub head_request_needed: bool,
    pub head_attempts: u8,
    pub head_exhausted: bool,
    pub head_error: Option<String>,
    pub pause_and_open_requested: bool,
    pub paused_for_open: bool,
    pub generation_snapshot: Option<SnapshotRefV1>,

    // UI-local toggles and chart interaction
    pub help_open: bool,
    pub details_open: bool,
    pub energy_selected_index: Option<usize>,
    pub energy_hover_index: Option<usize>,

    // UI-local focus and real phenotype portraits (by content-addressed genome)
    pub focus_area: LineageFocusArea,
    pub portraits: BTreeMap<GenomeRefV1, PhenotypeResultV1>,
    pub pending_portraits: BTreeMap<u128, GenomeRefV1>,
    pub failed_portraits: BTreeSet<GenomeRefV1>,
}

impl Default for LineageScreenState {
    fn default() -> Self {
        Self {
            key: LineageWorldKey::default(),
            return_point: None,
            mode: LineageMode::Map,
            focus_cell_id: None,
            selected_event_id: None,
            anchor_a: None,
            anchor_b: None,
            selected_gene: None,
            passport_target: PassportCompareTarget::ParentAtDivision,
            passport_picker_open: false,
            active_snapshot: None,
            world_changed_notice: false,
            map: None,
            map_nodes: BTreeMap::new(),
            map_relations: BTreeMap::new(),
            map_state: LineageLoadState::Idle,
            map_error: None,
            map_loading_more: false,
            map_expand_cell: None,
            map_more_requested: false,
            collapsed: BTreeSet::new(),
            layout_cache: LineageLayoutCache::default(),
            map_column_width: MAP_COLUMN_WIDTH,
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            map_view_initialized: false,
            map_fitted_viewport: None,
            map_fit_pending: false,
            map_view_manual: false,
            last_window_size: None,
            pending_map: None,
            journal: None,
            journal_events: Vec::new(),
            journal_focus_cell_id: None,
            journal_state: LineageLoadState::Idle,
            journal_error: None,
            journal_next_cursor: None,
            journal_scroll: 0.0,
            journal_page: 0,
            journal_append_requested: false,
            pending_journal: None,
            passport_compare: None,
            passport_compare_state: LineageLoadState::Idle,
            passport_compare_error: None,
            passport_compare_blocker: None,
            passport_compare_more_requested: false,
            pending_passport_compare: None,
            journal_compare: None,
            journal_compare_state: LineageLoadState::Idle,
            journal_compare_error: None,
            journal_compare_blocker: None,
            journal_compare_more_requested: false,
            pending_journal_compare: None,
            relationship: None,
            relationship_state: LineageLoadState::Idle,
            relationship_error: None,
            pending_relationship: None,
            promoter_evaluation: None,
            promoter_state: LineageLoadState::Idle,
            promoter_error: None,
            promoter_blocker: None,
            promoter_energy_q16_16: 0,
            promoter_energy_user_set: false,
            promoter_energy_initialized: false,
            promoter_input: None,
            promoter_details_open: false,
            journal_picker: None,
            promoter_min_q16_16: 0,
            promoter_max_q16_16: LINEAGE_Q16_ONE,
            pending_promoter: None,
            map_request_needed: false,
            journal_request_needed: false,
            passport_compare_request_needed: false,
            journal_compare_request_needed: false,
            relationship_request_needed: false,
            promoter_request_needed: false,
            head_request_id: None,
            head_request_needed: false,
            head_attempts: 0,
            head_exhausted: false,
            head_error: None,
            pause_and_open_requested: false,
            paused_for_open: false,
            generation_snapshot: None,
            help_open: false,
            details_open: false,
            energy_selected_index: None,
            energy_hover_index: None,
            focus_area: LineageFocusArea::Map,
            portraits: BTreeMap::new(),
            pending_portraits: BTreeMap::new(),
            failed_portraits: BTreeSet::new(),
        }
    }
}

impl LineageScreenState {
    // ------------------------------------------------------------------
    // Session / context lifecycle
    // ------------------------------------------------------------------

    pub(crate) fn clear_loaded_selection(&mut self) {
        self.focus_cell_id = None;
        self.selected_event_id = None;
        self.anchor_a = None;
        self.anchor_b = None;
        self.selected_gene = None;
        self.passport_target = PassportCompareTarget::ParentAtDivision;
        self.passport_picker_open = false;
        self.active_snapshot = None;
        self.map = None;
        self.map_nodes.clear();
        self.map_relations.clear();
        self.map_state = LineageLoadState::Idle;
        self.map_error = None;
        self.map_loading_more = false;
        self.map_expand_cell = None;
        self.map_more_requested = false;
        self.collapsed.clear();
        self.layout_cache.clear();
        self.zoom = 1.0;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
        self.map_view_initialized = false;
        self.map_fitted_viewport = None;
        self.map_column_width = MAP_COLUMN_WIDTH;
        self.map_fit_pending = false;
        self.map_view_manual = false;
        self.last_window_size = None;
        self.pending_map = None;
        self.journal = None;
        self.journal_events.clear();
        self.journal_focus_cell_id = None;
        self.journal_state = LineageLoadState::Idle;
        self.journal_error = None;
        self.journal_next_cursor = None;
        self.journal_scroll = 0.0;
        self.journal_page = 0;
        self.journal_append_requested = false;
        self.pending_journal = None;
        self.passport_compare = None;
        self.passport_compare_state = LineageLoadState::Idle;
        self.passport_compare_error = None;
        self.passport_compare_blocker = None;
        self.passport_compare_more_requested = false;
        self.pending_passport_compare = None;
        self.journal_compare = None;
        self.journal_compare_state = LineageLoadState::Idle;
        self.journal_compare_error = None;
        self.journal_compare_blocker = None;
        self.journal_compare_more_requested = false;
        self.pending_journal_compare = None;
        self.relationship = None;
        self.relationship_state = LineageLoadState::Idle;
        self.relationship_error = None;
        self.pending_relationship = None;
        self.promoter_evaluation = None;
        self.promoter_state = LineageLoadState::Idle;
        self.promoter_error = None;
        self.promoter_blocker = None;
        self.promoter_energy_q16_16 = 0;
        self.promoter_energy_user_set = false;
        self.promoter_energy_initialized = false;
        self.promoter_input = None;
        self.promoter_details_open = false;
        self.journal_picker = None;
        self.promoter_min_q16_16 = 0;
        self.promoter_max_q16_16 = LINEAGE_Q16_ONE;
        self.pending_promoter = None;
        self.map_request_needed = false;
        self.journal_request_needed = false;
        self.passport_compare_request_needed = false;
        self.journal_compare_request_needed = false;
        self.relationship_request_needed = false;
        self.promoter_request_needed = false;
        self.head_request_id = None;
        self.head_request_needed = false;
        self.head_attempts = 0;
        self.head_exhausted = false;
        self.head_error = None;
        self.pause_and_open_requested = false;
        self.paused_for_open = false;
        self.generation_snapshot = None;
        self.energy_selected_index = None;
        self.energy_hover_index = None;
        self.focus_area = LineageFocusArea::Map;
        self.pending_portraits.clear();
    }

    pub(crate) fn reset_for_world(&mut self, key: LineageWorldKey) -> bool {
        self.portraits.clear();
        self.failed_portraits.clear();
        let changed = self.key != key;
        self.key = key;
        self.clear_loaded_selection();
        self.mode = LineageMode::Map;
        if changed {
            self.world_changed_notice = true;
        }
        changed
    }

    /// Opens the lineage screen for one selected cell. Repeated opens reset
    /// transient/selection state but never touch the world or the camera.
    pub(crate) fn open(
        &mut self,
        key: LineageWorldKey,
        cell_id: u64,
        return_point: LineageReturnPoint,
    ) {
        if self.key != key {
            self.key = key;
            self.world_changed_notice = false;
        }
        self.clear_loaded_selection();
        self.world_changed_notice = false;
        self.mode = LineageMode::Map;
        self.focus_area = LineageFocusArea::Map;
        self.focus_cell_id = Some(cell_id);
        self.return_point = Some(return_point);
        self.map_state = LineageLoadState::Loading;
        self.map_request_needed = true;
        self.head_request_needed = true;
        self.head_attempts = 0;
    }

    pub(crate) fn close(&mut self) -> Option<LineageReturnPoint> {
        // Any in-flight lineage reply becomes stale once the screen closes.
        self.pending_map = None;
        self.pending_journal = None;
        self.pending_passport_compare = None;
        self.pending_journal_compare = None;
        self.pending_relationship = None;
        self.pending_promoter = None;
        self.pending_portraits.clear();
        self.head_request_id = None;
        self.head_request_needed = false;
        self.pause_and_open_requested = false;
        self.map_loading_more = false;
        self.journal_append_requested = false;
        self.map_expand_cell = None;
        self.map_more_requested = false;
        self.passport_compare_more_requested = false;
        self.journal_compare_more_requested = false;
        self.return_point.take()
    }

    /// Observes the live world/branch/epoch key. A change clears selection and
    /// discards in-flight replies from the previous context.
    pub(crate) fn observe_context(&mut self, key: &LineageWorldKey) -> bool {
        if &self.key == key {
            return false;
        }
        self.reset_for_world(key.clone());
        true
    }

    /// Clears all snapshot-bound data of the current generation while keeping
    /// selection/return point/anchors/mode. Used before every fresh head
    /// generation so partial replies from an old tick never mix in.
    pub(crate) fn clear_generation_data(&mut self) {
        self.pending_map = None;
        self.pending_journal = None;
        self.pending_passport_compare = None;
        self.pending_journal_compare = None;
        self.pending_relationship = None;
        self.pending_promoter = None;
        self.pending_portraits.clear();
        self.map = None;
        self.map_nodes.clear();
        self.map_relations.clear();
        self.map_state = LineageLoadState::Idle;
        self.map_error = None;
        self.map_loading_more = false;
        self.map_expand_cell = None;
        self.map_more_requested = false;
        self.journal = None;
        self.journal_events.clear();
        self.journal_focus_cell_id = None;
        self.journal_state = LineageLoadState::Idle;
        self.journal_error = None;
        self.journal_next_cursor = None;
        self.journal_page = 0;
        self.journal_append_requested = false;
        self.passport_compare = None;
        self.passport_compare_state = LineageLoadState::Idle;
        self.passport_compare_error = None;
        self.passport_compare_blocker = None;
        self.passport_compare_more_requested = false;
        self.journal_compare = None;
        self.journal_compare_state = LineageLoadState::Idle;
        self.journal_compare_error = None;
        self.journal_compare_blocker = None;
        self.journal_compare_more_requested = false;
        self.relationship = None;
        self.relationship_state = LineageLoadState::Idle;
        self.relationship_error = None;
        self.promoter_evaluation = None;
        self.promoter_state = LineageLoadState::Idle;
        self.promoter_error = None;
        self.promoter_blocker = None;
        self.promoter_energy_user_set = false;
        self.promoter_energy_initialized = false;
        self.promoter_input = None;
        self.promoter_details_open = false;
        self.journal_picker = None;
        self.energy_selected_index = None;
        self.energy_hover_index = None;
        self.map_request_needed = false;
        self.journal_request_needed = false;
        self.passport_compare_request_needed = false;
        self.journal_compare_request_needed = false;
        self.relationship_request_needed = false;
        self.promoter_request_needed = false;
        self.active_snapshot = None;
        self.generation_snapshot = None;
    }

    pub(crate) fn begin_head_request(&mut self, request_id: u128) {
        self.head_request_needed = false;
        self.head_request_id = Some(request_id);
        self.head_error = None;
    }

    /// Applies a head snapshot for the current world/branch/epoch. All later
    /// queries of this generation are pinned to the returned snapshot.
    pub(crate) fn apply_head_reply(&mut self, request_id: u128, snapshot: SnapshotRefV1) -> bool {
        if self.head_request_id != Some(request_id) {
            return false;
        }
        self.head_request_id = None;
        if !self.key.matches_snapshot(&snapshot) || snapshot.snapshot_token.is_some() {
            self.head_request_needed = true;
            return false;
        }
        if self.focus_cell_id.is_none() {
            return false;
        }
        self.clear_generation_data();
        self.generation_snapshot = Some(snapshot.clone());
        self.active_snapshot = Some(snapshot);
        self.head_exhausted = false;
        self.head_error = None;
        self.map_state = LineageLoadState::Loading;
        self.map_request_needed = true;
        if self.mode == LineageMode::Journal {
            self.journal_request_needed = true;
        }
        true
    }

    pub(crate) fn fail_head_request(&mut self, message: String) {
        self.head_request_id = None;
        self.head_error = Some(message);
        if self.head_attempts >= LINEAGE_HEAD_MAX_ATTEMPTS {
            self.head_exhausted = true;
            self.head_request_needed = false;
            self.map_state = LineageLoadState::Error;
        } else {
            self.head_attempts = self.head_attempts.saturating_add(1);
            self.head_request_needed = true;
            self.map_state = LineageLoadState::Loading;
        }
    }

    /// Handles a stale snapshot/epoch/revision error from any query of the
    /// current generation: drop every reply of this generation and request a
    /// fresh head, up to a bounded number of attempts. Never pauses the world.
    pub(crate) fn note_stale_generation(&mut self, raw_error: String) {
        self.clear_generation_data();
        self.head_request_id = None;
        self.head_error = Some(raw_error);
        self.pending_map = None;
        self.pending_journal = None;
        if self.head_attempts >= LINEAGE_HEAD_MAX_ATTEMPTS {
            self.head_exhausted = true;
            self.head_request_needed = false;
            self.map_state = LineageLoadState::Error;
            self.journal_state = LineageLoadState::Error;
        } else {
            self.head_attempts = self.head_attempts.saturating_add(1);
            self.head_request_needed = true;
            self.map_state = LineageLoadState::Loading;
            self.journal_state = LineageLoadState::Loading;
        }
    }

    /// Explicit player action "Pause and open": resets the bounded retry
    /// budget and requests a fresh head (the runtime sends Pause first).
    pub(crate) fn prepare_pause_and_open(&mut self) {
        self.pause_and_open_requested = true;
        self.paused_for_open = true;
    }

    pub(crate) fn begin_paused_generation(&mut self) -> bool {
        if !self.pause_and_open_requested {
            return false;
        }
        self.pause_and_open_requested = false;
        self.head_attempts = 0;
        self.head_exhausted = false;
        self.head_error = None;
        self.head_request_id = None;
        self.clear_generation_data();
        self.map_state = LineageLoadState::Loading;
        self.journal_state = LineageLoadState::Loading;
        self.head_request_needed = true;
        true
    }

    pub(crate) fn retry_generation(&mut self) {
        self.head_attempts = 0;
        self.head_exhausted = false;
        self.head_error = None;
        self.head_request_id = None;
        self.clear_generation_data();
        self.map_state = LineageLoadState::Loading;
        self.journal_state = LineageLoadState::Loading;
        self.head_request_needed = true;
    }

    pub(crate) fn generation_exhausted(&self) -> bool {
        self.head_exhausted
    }

    /// Until the explicit pause is acknowledged, keep the same selection and
    /// comparison pair for the next consistent snapshot.
    pub(crate) fn awaiting_recovery(&self) -> bool {
        self.generation_exhausted() || self.pause_and_open_requested
    }

    pub(crate) fn has_pending_work(&self) -> bool {
        self.head_request_id.is_some()
            || self.head_request_needed
            || self.pending_map.is_some()
            || self.pending_journal.is_some()
            || self.pending_passport_compare.is_some()
            || self.pending_journal_compare.is_some()
            || self.pending_relationship.is_some()
            || self.pending_promoter.is_some()
    }

    /// Correlation ids of every in-flight generation query (portraits are
    /// visual best-effort and deliberately excluded).
    pub(crate) fn pending_generation_request_ids(&self) -> Vec<u128> {
        let mut ids = Vec::new();
        if let Some(id) = self.head_request_id {
            ids.push(id);
        }
        if let Some(pending) = &self.pending_map {
            ids.push(pending.request_id);
        }
        if let Some(pending) = &self.pending_journal {
            ids.push(pending.request_id);
        }
        if let Some(pending) = &self.pending_passport_compare {
            ids.push(pending.request_id);
        }
        if let Some(pending) = &self.pending_journal_compare {
            ids.push(pending.request_id);
        }
        if let Some(pending) = &self.pending_relationship {
            ids.push(pending.request_id);
        }
        if let Some(pending) = &self.pending_promoter {
            ids.push(pending.request_id);
        }
        ids
    }

    pub(crate) fn is_pending(&self, request_id: u128) -> bool {
        self.head_request_id == Some(request_id)
            || self
                .pending_map
                .as_ref()
                .is_some_and(|p| p.request_id == request_id)
            || self
                .pending_journal
                .as_ref()
                .is_some_and(|p| p.request_id == request_id)
            || self
                .pending_passport_compare
                .as_ref()
                .is_some_and(|p| p.request_id == request_id)
            || self
                .pending_journal_compare
                .as_ref()
                .is_some_and(|p| p.request_id == request_id)
            || self
                .pending_relationship
                .as_ref()
                .is_some_and(|p| p.request_id == request_id)
            || self
                .pending_promoter
                .as_ref()
                .is_some_and(|p| p.request_id == request_id)
            || self.pending_portraits.contains_key(&request_id)
    }

    pub(crate) fn is_pending_portrait(&self, request_id: u128) -> bool {
        self.pending_portraits.contains_key(&request_id)
    }

    pub(crate) fn begin_portrait_request(&mut self, request_id: u128, genome: GenomeRefV1) {
        self.pending_portraits.insert(request_id, genome);
    }

    pub(crate) fn apply_portrait_reply(
        &mut self,
        request_id: u128,
        result: Result<PhenotypeResultV1, String>,
    ) -> bool {
        let Some(genome) = self.pending_portraits.remove(&request_id) else {
            return false;
        };
        match result {
            Ok(portrait) if portrait.genome == genome => {
                self.portraits.insert(genome, portrait);
                true
            }
            Ok(_) => {
                self.failed_portraits.insert(genome);
                false
            }
            Err(_) => {
                self.failed_portraits.insert(genome);
                false
            }
        }
    }

    pub(crate) fn portrait_for_genome(
        &self,
        genome: Option<&GenomeRefV1>,
    ) -> Option<&PhenotypeResultV1> {
        genome.and_then(|genome| self.portraits.get(genome))
    }

    pub(crate) fn cycle_focus_area(&mut self, forward: bool) {
        match self.mode {
            LineageMode::Map => {
                self.focus_area = match (self.focus_area, forward) {
                    (LineageFocusArea::Map, true) => LineageFocusArea::EnergyChart,
                    (LineageFocusArea::EnergyChart, false) => LineageFocusArea::Map,
                    _ => LineageFocusArea::Map,
                };
            }
            LineageMode::Journal => {
                let slider_available = self.selected_journal_gene().is_some();
                self.focus_area = match (self.focus_area, forward, slider_available) {
                    (LineageFocusArea::JournalList, true, true) => LineageFocusArea::PromoterSlider,
                    (LineageFocusArea::PromoterSlider, true, _) => LineageFocusArea::JournalList,
                    (LineageFocusArea::JournalList, false, _) => LineageFocusArea::JournalList,
                    (LineageFocusArea::PromoterSlider, false, _) => LineageFocusArea::JournalList,
                    (_, true, true) => LineageFocusArea::PromoterSlider,
                    _ => LineageFocusArea::JournalList,
                };
            }
        }
    }

    /// Cycles the keyboard-selected energy sample (and hover index) for the
    /// chart tooltip. Returns the newly selected index.
    pub(crate) fn energy_step_selection(&mut self, delta: i32) -> Option<usize> {
        let chart = self.energy_chart()?;
        if chart.points.is_empty() {
            return None;
        }
        let last = chart.points.len() - 1;
        let next = match self.energy_selected_index {
            None if delta >= 0 => 0,
            None => last,
            Some(current) => (current as i32 + delta).clamp(0, last as i32) as usize,
        };
        self.energy_selected_index = Some(next);
        self.energy_hover_index = Some(next);
        Some(next)
    }

    pub(crate) fn energy_select_endpoint(&mut self, last: bool) -> Option<usize> {
        let chart = self.energy_chart()?;
        if chart.points.is_empty() {
            return None;
        }
        let index = if last { chart.points.len() - 1 } else { 0 };
        self.energy_selected_index = Some(index);
        self.energy_hover_index = Some(index);
        Some(index)
    }

    pub(crate) fn energy_point_for_x(&self, x_fraction: f32) -> Option<usize> {
        let chart = self.energy_chart()?;
        chart
            .points
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (a.x_norm - x_fraction)
                    .abs()
                    .total_cmp(&(b.x_norm - x_fraction).abs())
            })
            .map(|(index, _)| index)
    }

    pub(crate) fn energy_active_point(&self) -> Option<(usize, EnergyChartPoint)> {
        let chart = self.energy_chart()?;
        let index = self
            .energy_hover_index
            .or(self.energy_selected_index)
            .or_else(|| (chart.points.len() == 1).then_some(0))?;
        chart.points.get(index).map(|point| (index, *point))
    }

    /// Division marker at or nearest to the active chart sample.
    pub(crate) fn energy_division_for_tick(&self, tick: u64) -> Option<EnergyDivisionMarker> {
        let chart = self.energy_chart()?;
        chart
            .divisions
            .iter()
            .find(|division| division.tick == tick)
            .cloned()
    }

    /// Division marker at the same tick or horizontally close to the selected
    /// sample (so keyboard/hover selection can reveal and open the child).
    pub(crate) fn energy_division_near_point(
        &self,
        point: &EnergyChartPoint,
    ) -> Option<EnergyDivisionMarker> {
        let chart = self.energy_chart()?;
        chart
            .divisions
            .iter()
            .filter(|division| {
                division.tick == point.tick || (division.x_norm - point.x_norm).abs() <= 0.06
            })
            .min_by(|a, b| {
                (a.x_norm - point.x_norm)
                    .abs()
                    .total_cmp(&(b.x_norm - point.x_norm).abs())
            })
            .cloned()
    }

    pub(crate) fn cycle_journal_selection(&mut self, forward: bool) {
        if self.journal_events.is_empty() {
            self.selected_event_id = None;
            return;
        }
        let current = self.selected_event_id.and_then(|id| {
            self.journal_events
                .iter()
                .position(|event| event.event_id == id)
        });
        let next = match (current, forward) {
            (None, true) => 0,
            (None, false) => self.journal_events.len() - 1,
            (Some(index), true) => (index + 1).min(self.journal_events.len() - 1),
            (Some(index), false) => index.saturating_sub(1),
        };
        let event = self.journal_events[next].clone();
        self.selected_event_id = Some(event.event_id);
    }

    pub(crate) fn selected_event_cell(&self) -> Option<u64> {
        let id = self.selected_event_id?;
        self.journal_events
            .iter()
            .find(|event| event.event_id == id)
            .map(|event| event.cell_id)
    }

    /// Nearest node in one direction from the current focus, in layout space.
    pub(crate) fn navigate_map_direction(&self, key: &str) -> Option<u64> {
        let layout = self.layout();
        let current_id = self.focus_cell_id?;
        let current = layout.node(current_id)?;
        let mut best: Option<(u64, f32)> = None;
        for node in &layout.nodes {
            if node.cell_id == current_id {
                continue;
            }
            let dx = node.x - current.x;
            let dy = node.y - current.y;
            let (along, across) = match key {
                "left" => (-dx, dy.abs()),
                "right" => (dx, dy.abs()),
                "up" => (-dy, dx.abs()),
                "down" => (dy, dx.abs()),
                _ => continue,
            };
            if along <= 1.0 {
                continue;
            }
            let score = along + across * 2.0;
            if best.is_none_or(|(_, best_score)| score < best_score) {
                best = Some((node.cell_id, score));
            }
        }
        best.map(|(id, _)| id)
    }

    pub(crate) fn fit_map_to_viewport(
        &mut self,
        viewport_w: f32,
        viewport_h: f32,
        layout: &LineageLayout,
    ) {
        if layout.nodes.is_empty() || viewport_w <= 1.0 || viewport_h <= 1.0 {
            return;
        }
        // Fit portrait centres into the free space between the fixed-size
        // generation strip and captions. Spread only the generation columns
        // across the spare width; portraits, row cache and text stay undistorted.
        let first = layout.nodes.first().unwrap().depth as f32;
        let last = layout.nodes.last().unwrap().depth as f32;
        let min_y = layout
            .nodes
            .iter()
            .map(|n| n.y)
            .fold(f32::INFINITY, f32::min);
        let max_y = layout
            .nodes
            .iter()
            .map(|n| n.y)
            .fold(f32::NEG_INFINITY, f32::max);
        let avail_w = viewport_w - 2.0 * MAP_FRAME_PADDING - MAP_LABEL_SCREEN_WIDTH;
        let avail_h = viewport_h
            - MAP_HEADER_HEIGHT
            - 2.0 * (MAP_LABEL_LINE + MAP_FRAME_PADDING + MAP_FOCUS_OUTSET);
        let span = last - first;
        // Both limits matter. Fixed-pixel labels dominate in short windows,
        // while scaled world-space labels and markers can extend farther in
        // tall ones. Keep both footprints inside the viewport.
        let world_height = (layout.max_y - layout.min_y).max(1.0);
        let zoom = (avail_h / (max_y - min_y + 2.0 * MAP_NODE_RADIUS))
            .min((viewport_h - 2.0 * MAP_FRAME_PADDING) / world_height)
            .min(avail_w / (span * MAP_COLUMN_WIDTH).max(1.0))
            .clamp(MAP_MIN_ZOOM, 1.15);
        self.map_column_width = if span > 0.0 {
            (avail_w / (span * zoom)).max(MAP_COLUMN_WIDTH)
        } else {
            MAP_COLUMN_WIDTH
        };
        self.zoom = zoom;
        let center_x = MAP_MARGIN_X + (first + last) * 0.5 * self.map_column_width;
        let center_y = (min_y + max_y) * 0.5;
        self.pan_x = viewport_w * 0.5 - center_x * zoom;
        self.pan_y = (viewport_h + MAP_HEADER_HEIGHT) * 0.5 - MAP_LABEL_LINE - center_y * zoom;
        self.map_view_initialized = true;
        self.map_fitted_viewport = Some((viewport_w, viewport_h));
        self.map_fit_pending = false;
        self.map_view_manual = false;
    }

    pub(crate) fn fit_all_to_viewport(
        &mut self,
        viewport_w: f32,
        viewport_h: f32,
        layout: &LineageLayout,
    ) {
        self.fit_map_to_viewport(viewport_w, viewport_h, layout);
    }

    /// Observes the real window size on each render. A resize schedules one
    /// fresh auto-fit frame unless the player already chose a manual view.
    pub(crate) fn observe_window_size(&mut self, width: f32, height: f32) -> bool {
        let changed = self.last_window_size.is_some_and(|(old_w, old_h)| {
            (old_w - width).abs() > 0.5 || (old_h - height).abs() > 0.5
        });
        self.last_window_size = Some((width, height));
        if changed && !self.map_view_manual {
            self.map_fit_pending = true;
        }
        changed
    }

    /// True while the map must be fitted on the next runtime frame once its
    /// canvas has reported its real viewport.
    pub(crate) fn map_auto_fit_wanted(&self) -> bool {
        self.map.is_some() && !self.map_view_manual && self.map_fit_pending
    }

    pub(crate) fn center_on_focus(&mut self, viewport_w: f32, viewport_h: f32) {
        let layout = self.layout();
        let Some(focus) = self.focus_cell_id.and_then(|id| layout.node(id)) else {
            return;
        };
        self.pan_x = viewport_w * 0.5 - focus.x * self.zoom;
        self.pan_y = viewport_h * 0.5 - focus.y * self.zoom;
    }

    pub(crate) fn zoom_at(&mut self, cursor_local_x: f32, cursor_local_y: f32, factor: f32) {
        let old = self.zoom;
        let next = (old * factor).clamp(MAP_MIN_ZOOM, MAP_MAX_ZOOM);
        if (next - old).abs() < f32::EPSILON {
            return;
        }
        let world_x = (cursor_local_x - self.pan_x) / old;
        let world_y = (cursor_local_y - self.pan_y) / old;
        self.zoom = next;
        self.pan_x = cursor_local_x - world_x * next;
        self.pan_y = cursor_local_y - world_y * next;
        self.map_view_initialized = true;
        self.map_fit_pending = false;
        self.map_view_manual = true;
    }

    pub(crate) fn pan_by_screen_delta(&mut self, dx: f32, dy: f32) {
        self.pan_x += dx;
        self.pan_y += dy;
        self.map_view_initialized = true;
        self.map_fit_pending = false;
        self.map_view_manual = true;
    }

    /// Keep a portrait reachable even after zooming into empty space.
    /// Correct only the excess translation, without undoing manual zoom.
    pub(crate) fn keep_tree_visible(&mut self, width: f32, height: f32) {
        let metrics = LineageMapMetrics::new(self.zoom, self.map_column_width);
        let inset = metrics.radius + MAP_FOCUS_OUTSET + MAP_FRAME_PADDING;
        let top = MAP_HEADER_HEIGHT + inset;
        let bottom = height - inset - MAP_LABEL_LINE;
        if width < 2.0 * inset || bottom < top {
            return;
        }
        let mut closest = (f32::INFINITY, 0.0, 0.0);
        for node in self.layout().nodes {
            let (x, y) = self.world_to_screen(node.x, node.y);
            let dx = x.clamp(inset, width - inset) - x;
            let dy = y.clamp(top, bottom) - y;
            let distance = dx * dx + dy * dy;
            if distance == 0.0 {
                return;
            }
            if distance < closest.0 {
                closest = (distance, dx, dy);
            }
        }
        self.pan_x += closest.1;
        self.pan_y += closest.2;
    }

    pub(crate) fn world_to_screen(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.zoom + self.pan_x, y * self.zoom + self.pan_y)
    }

    pub(crate) fn screen_to_world(&self, sx: f32, sy: f32) -> (f32, f32) {
        ((sx - self.pan_x) / self.zoom, (sy - self.pan_y) / self.zoom)
    }

    pub(crate) fn hit_test_screen(&self, sx: f32, sy: f32) -> Option<u64> {
        let (wx, wy) = self.screen_to_world(sx, sy);
        self.layout().hit_test(wx, wy)
    }

    pub(crate) fn request_flags_any(&self) -> bool {
        self.map_request_needed
            || self.journal_request_needed
            || self.passport_compare_request_needed
            || self.journal_compare_request_needed
            || self.relationship_request_needed
            || self.promoter_request_needed
            || self.map_expand_cell.is_some()
            || self.map_more_requested
            || self.journal_append_requested
            || self.passport_compare_more_requested
            || self.journal_compare_more_requested
    }

    // ------------------------------------------------------------------
    // Mode / focus / anchors
    // ------------------------------------------------------------------

    pub(crate) fn set_mode(&mut self, mode: LineageMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.promoter_input = None;
        self.journal_picker = None;
        self.focus_area = match mode {
            LineageMode::Map => LineageFocusArea::Map,
            LineageMode::Journal => LineageFocusArea::JournalList,
        };
        if mode == LineageMode::Journal {
            self.ensure_journal_for_focus();
            if self.anchors_need_default() {
                self.assign_default_anchors();
                self.invalidate_journal_compare();
                self.request_journal_compare();
            }
            // The shared selected gene index must exist in the journal pair;
            // otherwise choose a valid journal gene and refresh promoter data.
            if self.journal_compare.is_some() {
                if self.selected_journal_gene().is_none() {
                    self.selected_gene = None;
                    self.ensure_selected_gene_for_journal();
                    self.promoter_evaluation = None;
                    self.pending_promoter = None;
                    self.promoter_state = LineageLoadState::Idle;
                    self.promoter_blocker = None;
                    self.promoter_energy_user_set = false;
                    self.promoter_energy_initialized = false;
                }
                self.ensure_promoter_energy();
                if self.selected_journal_gene().is_some() {
                    self.promoter_request_needed = true;
                }
            }
            self.request_secondary_queries();
        }
    }

    fn ensure_journal_for_focus(&mut self) {
        let Some(focus) = self.focus_cell_id else {
            return;
        };
        let fresh_ready = self.journal_state == LineageLoadState::Loaded
            && self.journal_focus_cell_id == Some(focus)
            && self.journal.as_ref().is_some_and(|view| {
                self.active_snapshot
                    .as_ref()
                    .is_none_or(|snapshot| view.snapshot == *snapshot)
            });
        if !fresh_ready && self.pending_journal.is_none() {
            self.journal_error = None;
            if self.journal_focus_cell_id != Some(focus) {
                self.journal = None;
                self.journal_events.clear();
                self.journal_next_cursor = None;
                self.journal_focus_cell_id = None;
                self.journal_page = 0;
            }
            self.journal_state = LineageLoadState::Loading;
            self.journal_request_needed = true;
        }
    }

    pub(crate) fn anchors_need_default(&self) -> bool {
        self.anchor_a.is_none() || self.anchor_b.is_none()
    }

    fn assign_default_anchors(&mut self) {
        let Some(focus) = self.focus_cell_id else {
            return;
        };
        if self.anchor_b.is_none() {
            self.anchor_b = Some(focus);
        }
        if self.anchor_a.is_none() {
            let parent = self
                .map
                .as_ref()
                .map(|map| &map.passport)
                .filter(|passport| passport.cell_id == focus)
                .and_then(|passport| passport.parent_cell_id)
                .filter(|parent| *parent != focus)
                .or_else(|| {
                    self.map_nodes
                        .values()
                        .find(|node| node.cell_id != focus)
                        .map(|node| node.cell_id)
                })
                .or_else(|| {
                    self.journal_events
                        .iter()
                        .find(|event| event.cell_id != focus)
                        .map(|event| event.cell_id)
                });
            self.anchor_a = parent.or(Some(focus));
        }
    }

    /// Selects another cell on the map. Clears the previous passport/energy
    /// immediately so stale data never appears under the new number.
    pub(crate) fn select_cell(&mut self, cell_id: u64) {
        if self.focus_cell_id == Some(cell_id) && self.map.is_some() {
            return;
        }
        self.focus_cell_id = Some(cell_id);
        self.selected_event_id = None;
        self.selected_gene = None;
        self.energy_selected_index = None;
        self.energy_hover_index = None;
        self.passport_target = PassportCompareTarget::ParentAtDivision;
        self.passport_picker_open = false;
        self.map = None;
        self.map_nodes.clear();
        self.map_relations.clear();
        self.map_expand_cell = None;
        self.map_more_requested = false;
        self.map_loading_more = false;
        self.pending_map = None;
        self.map_error = None;
        self.map_state = LineageLoadState::Loading;
        self.map_request_needed = true;
        self.passport_compare = None;
        self.passport_compare_state = LineageLoadState::Idle;
        self.passport_compare_error = None;
        self.passport_compare_blocker = None;
        self.pending_passport_compare = None;
        self.passport_compare_request_needed = false;
        self.promoter_evaluation = None;
        self.pending_promoter = None;
        self.promoter_state = LineageLoadState::Idle;
        self.promoter_error = None;
        self.promoter_blocker = None;
        self.promoter_energy_user_set = false;
        self.promoter_energy_initialized = false;
        self.promoter_input = None;
        if self.journal_focus_cell_id != Some(cell_id) {
            // Keep journal scroll/selection; the journal is re-fetched for the
            // new focus lazily on the next Journal visit.
            self.journal_state = LineageLoadState::Idle;
            self.pending_journal = None;
            self.journal_append_requested = false;
        }
        if self.anchors_need_default() {
            self.assign_default_anchors();
        }
        self.focus_area = LineageFocusArea::Map;
        if self.mode == LineageMode::Journal {
            self.ensure_journal_for_focus();
            // Journal pair stays intact across focus changes, but any passport
            // derivation is already cleared above.
        }
    }

    /// Selects a journal event and focuses its cell on the map (mode switches
    /// to Map so the cell/event is revealed).
    pub(crate) fn select_event_open_map(&mut self, event_id: u64) {
        let Some(event) = self
            .journal_events
            .iter()
            .find(|event| event.event_id == event_id)
            .cloned()
        else {
            return;
        };
        if self.focus_cell_id != Some(event.cell_id) {
            self.select_cell(event.cell_id);
        }
        self.selected_event_id = Some(event_id);
        self.mode = LineageMode::Map;
        self.focus_area = LineageFocusArea::Map;
        self.map_expand_cell = Some(event.cell_id);
    }

    pub(crate) fn pin_anchor(&mut self, slot: char, cell_id: u64) {
        match slot {
            'a' | 'A' => self.anchor_a = Some(cell_id),
            'b' | 'B' => self.anchor_b = Some(cell_id),
            _ => return,
        }
        self.invalidate_journal_compare();
        self.request_journal_compare();
        self.relationship = None;
        self.relationship_state = LineageLoadState::Idle;
        self.relationship_error = None;
        self.pending_relationship = None;
        self.relationship_request_needed = true;
        if self.mode == LineageMode::Journal {
            self.request_secondary_queries();
        }
    }

    pub(crate) fn swap_anchors(&mut self) {
        std::mem::swap(&mut self.anchor_a, &mut self.anchor_b);
        self.invalidate_journal_compare();
        self.request_journal_compare();
        // Swap flips A/B results; old relationship pair is symmetric but the
        // candidates' gap_left/gap_right must follow the new sides.
        self.relationship = None;
        self.relationship_state = LineageLoadState::Idle;
        self.relationship_error = None;
        self.pending_relationship = None;
        self.relationship_request_needed = true;
        if self.mode == LineageMode::Journal {
            self.request_secondary_queries();
        }
    }

    pub(crate) fn set_passport_target(&mut self, target: PassportCompareTarget) {
        self.passport_picker_open = false;
        if self.passport_target == target {
            return;
        }
        self.passport_target = target;
        self.passport_compare = None;
        self.passport_compare_state = LineageLoadState::Idle;
        self.passport_compare_error = None;
        self.passport_compare_blocker = None;
        self.pending_passport_compare = None;
        self.passport_compare_more_requested = false;
        self.passport_compare_request_needed = true;
    }

    pub(crate) fn select_gene(&mut self, gene_index: u16) {
        if self.selected_gene == Some(gene_index) {
            return;
        }
        self.selected_gene = Some(gene_index);
        self.promoter_evaluation = None;
        self.pending_promoter = None;
        self.promoter_error = None;
        self.promoter_blocker = None;
        self.promoter_state = LineageLoadState::Idle;
        self.promoter_energy_user_set = false;
        self.promoter_energy_initialized = false;
        self.promoter_input = None;
        if self.journal_compare.is_some() {
            self.ensure_promoter_energy();
            self.promoter_request_needed = true;
        }
    }

    pub(crate) fn toggle_collapse(&mut self, cell_id: u64) {
        if !self.collapsed.remove(&cell_id) {
            self.collapsed.insert(cell_id);
        }
    }

    // ------------------------------------------------------------------
    // Map requests / replies
    // ------------------------------------------------------------------

    pub(crate) fn begin_map_request(
        &mut self,
        request_id: u128,
        snapshot: SnapshotRefV1,
        cell_id: u64,
        _expand_cell_id: Option<u64>,
        merge: MapMergeKind,
    ) {
        let merge_for_pending = merge.clone();
        match merge {
            MapMergeKind::Fresh => {
                self.map_request_needed = false;
                self.map_state = LineageLoadState::Loading;
                self.map_error = None;
            }
            MapMergeKind::Expand(cell) => {
                self.map_expand_cell = None;
                self.map_loading_more = true;
                let _ = cell;
            }
            MapMergeKind::More => {
                self.map_more_requested = false;
                self.map_loading_more = true;
            }
        }
        self.pending_map = Some(PendingMap {
            request_id,
            snapshot,
            cell_id,
            merge: merge_for_pending,
        });
    }

    pub(crate) fn fail_map_request(&mut self, message: String) {
        self.pending_map = None;
        self.map_loading_more = false;
        self.map_request_needed = false;
        self.map_error = Some(message);
        if self.map.is_none() {
            self.map_state = LineageLoadState::Error;
        }
    }

    pub(crate) fn apply_map_reply(&mut self, request_id: u128, view: LineageMapViewV1) -> bool {
        let Some(pending) = self.pending_map.clone() else {
            return false;
        };
        if pending.request_id != request_id {
            return false;
        }
        if !self.key.matches_snapshot(&pending.snapshot)
            || view.snapshot != pending.snapshot
            || view.focus_cell_id != pending.cell_id
            || view.focus_cell_id != self.focus_cell_id.unwrap_or(u64::MAX)
        {
            // Late reply for an old cell or foreign world/snapshot is dropped.
            self.pending_map = None;
            if matches!(pending.merge, MapMergeKind::Fresh) {
                self.map_state = LineageLoadState::Stale;
                self.map_request_needed = true;
            } else {
                self.map_loading_more = false;
            }
            return false;
        }
        if let Err(error) = view.validate() {
            self.pending_map = None;
            self.map_loading_more = false;
            self.map_error = Some(error.to_string());
            if matches!(pending.merge, MapMergeKind::Fresh) {
                self.map_state = LineageLoadState::Error;
            }
            return false;
        }
        self.pending_map = None;
        self.map_loading_more = false;
        let is_fresh = matches!(pending.merge, MapMergeKind::Fresh);
        if is_fresh {
            self.active_snapshot = Some(view.snapshot.clone());
            self.generation_snapshot = Some(view.snapshot.clone());
            self.head_request_needed = false;
            self.head_request_id = None;
            self.head_exhausted = false;
            self.head_error = None;
            self.map_nodes.clear();
            self.map_relations.clear();
        }
        for node in &view.nodes {
            self.map_nodes.insert(node.cell_id, node.clone());
        }
        for relation in &view.relations {
            self.map_relations
                .insert(relation.relation_id, relation.clone());
        }
        let mut merged = view.clone();
        merged.nodes = self.map_nodes.values().cloned().collect();
        merged.relations = self.map_relations.values().cloned().collect();
        self.map_error = None;
        self.map_state = LineageLoadState::Loaded;
        self.map = Some(merged);
        self.map_view_initialized = false;
        self.map_fit_pending = true;
        self.map_view_manual = false;

        if is_fresh {
            if self.anchors_need_default() {
                self.assign_default_anchors();
            }
            // Founder gets the original genome without a fictitious parent.
            let passport = &view.passport;
            if passport.origin == LineageOriginKindV1::Founder
                && passport.parent_genome_at_division.is_none()
            {
                self.passport_target = PassportCompareTarget::FounderGenome;
            }
            self.passport_compare = None;
            self.passport_compare_state = LineageLoadState::Idle;
            self.passport_compare_error = None;
            self.passport_compare_blocker = None;
            self.passport_compare_request_needed = true;
            self.promoter_energy_user_set = false;
            self.promoter_energy_initialized = false;
            if self.mode == LineageMode::Journal {
                self.ensure_journal_for_focus();
                self.request_secondary_queries();
            }
        }
        true
    }

    pub(crate) fn map_next_cursor(&self) -> Option<Vec<u8>> {
        self.map.as_ref().and_then(|map| map.next_cursor.clone())
    }

    pub(crate) fn request_expand(&mut self, cell_id: u64) {
        if self.map_nodes.contains_key(&cell_id) {
            self.map_expand_cell = Some(cell_id);
        }
    }

    pub(crate) fn request_map_more(&mut self) {
        if self.map_next_cursor().is_some() && self.pending_map.is_none() {
            self.map_more_requested = true;
        }
    }

    pub(crate) fn node_layout_incomplete(&self, cell_id: u64) -> bool {
        let Some(node) = self.map_nodes.get(&cell_id) else {
            return false;
        };
        if node.gaps.iter().any(|reason| {
            matches!(
                reason,
                LineageUnavailableReasonV1::NeedMoreData
                    | LineageUnavailableReasonV1::WorkLimitReached
                    | LineageUnavailableReasonV1::ArchiveEvicted
                    | LineageUnavailableReasonV1::MissingEventHistory
            )
        }) {
            return true;
        }
        if node.children.kind != LineageCountKindV1::Exact {
            return true;
        }
        let rendered = self
            .map_nodes
            .values()
            .filter(|child| child.parent_cell_id == Some(cell_id))
            .count() as u64;
        rendered < node.children.value
    }

    // ------------------------------------------------------------------
    // Journal requests / replies
    // ------------------------------------------------------------------

    pub(crate) fn begin_journal_request(
        &mut self,
        request_id: u128,
        snapshot: SnapshotRefV1,
        focus_cell_id: u64,
        append: bool,
    ) {
        if append {
            self.journal_append_requested = false;
        } else {
            self.journal_request_needed = false;
            self.journal_state = LineageLoadState::Loading;
            self.journal_error = None;
        }
        self.pending_journal = Some(PendingJournal {
            request_id,
            snapshot,
            focus_cell_id,
            append,
        });
    }

    pub(crate) fn fail_journal_request(&mut self, append: bool, message: String) {
        self.pending_journal = None;
        self.journal_append_requested = false;
        if append && !self.journal_events.is_empty() {
            self.journal_error = Some(message);
        } else {
            self.journal_request_needed = false;
            self.journal_error = Some(message);
            self.journal_state = LineageLoadState::Error;
        }
    }

    pub(crate) fn apply_journal_reply(
        &mut self,
        request_id: u128,
        view: LineageJournalViewV1,
    ) -> bool {
        let Some(pending) = self.pending_journal.clone() else {
            return false;
        };
        if pending.request_id != request_id {
            return false;
        }
        if !self.key.matches_snapshot(&pending.snapshot) || view.snapshot != pending.snapshot {
            self.pending_journal = None;
            if !pending.append {
                self.journal_state = LineageLoadState::Stale;
            }
            return false;
        }
        if view.focus_cell_id != pending.focus_cell_id
            || self.focus_cell_id != Some(view.focus_cell_id)
        {
            self.pending_journal = None;
            if !pending.append {
                self.journal_state = LineageLoadState::Stale;
            }
            return false;
        }
        if let Err(error) = view.validate() {
            self.pending_journal = None;
            self.journal_error = Some(error.to_string());
            if !pending.append {
                self.journal_state = LineageLoadState::Error;
            }
            return false;
        }
        self.pending_journal = None;
        if !pending.append {
            self.journal_events.clear();
            self.journal_page = 0;
        }
        self.journal_next_cursor = view.next_cursor.clone();
        self.journal = Some(view.clone());
        self.journal_focus_cell_id = Some(view.focus_cell_id);
        for event in &view.events {
            if !self
                .journal_events
                .iter()
                .any(|existing| existing.event_id == event.event_id)
            {
                self.journal_events.push(event.clone());
            }
        }
        self.journal_events
            .sort_by_key(|event| (event.tick, event.sequence, event.event_id));
        self.journal_page = self.journal_page.saturating_add(1);
        self.journal_error = None;
        self.journal_state = LineageLoadState::Loaded;
        if !pending.append {
            if self.anchors_need_default() {
                self.assign_default_anchors();
                self.invalidate_journal_compare();
            }
            self.request_journal_compare();
            self.relationship_request_needed = true;
            self.request_secondary_queries();
            if self.mode == LineageMode::Journal && self.pending_map.is_none() && self.map.is_none()
            {
                self.map_request_needed = true;
            }
        }
        true
    }

    pub(crate) fn request_journal_more(&mut self) {
        if self.journal_next_cursor.is_some() && self.pending_journal.is_none() {
            self.journal_append_requested = true;
        }
    }

    // ------------------------------------------------------------------
    // Comparisons
    // ------------------------------------------------------------------

    pub(crate) fn resolve_cell_genome(&self, cell_id: u64) -> Option<GenomeRefV1> {
        if let Some(node) = self.map_nodes.get(&cell_id) {
            if let Some(genome) = &node.genome {
                return Some(genome.clone());
            }
            if let Some(genome) = &node.birth_genome {
                return Some(genome.clone());
            }
        }
        self.journal_events
            .iter()
            .filter(|event| event.cell_id == cell_id)
            .max_by_key(|event| (event.tick, event.sequence, event.event_id))
            .and_then(|event| {
                event
                    .genome_after
                    .clone()
                    .or_else(|| event.genome_before.clone())
            })
    }

    pub(crate) fn passport_compare_spec(&self, snapshot: SnapshotRefV1) -> CompareSpec {
        let Some(map) = self.map.as_ref() else {
            return CompareSpec::Blocked(LineageCompareBlocker::NoSnapshot);
        };
        let passport = &map.passport;
        let right = match &passport.genome {
            Some(genome) => genome.clone(),
            None => return CompareSpec::Blocked(LineageCompareBlocker::MissingPassportGenome),
        };
        let (left, context) = match self.passport_target {
            PassportCompareTarget::FounderGenome => {
                return CompareSpec::Blocked(LineageCompareBlocker::FounderBaseGenome);
            }
            PassportCompareTarget::ParentAtDivision => {
                if passport.origin == LineageOriginKindV1::Founder
                    && passport.parent_genome_at_division.is_none()
                {
                    return CompareSpec::Blocked(LineageCompareBlocker::FounderBaseGenome);
                }
                let Some(parent_genome) = &passport.parent_genome_at_division else {
                    return CompareSpec::Blocked(LineageCompareBlocker::MissingParentGenome);
                };
                (
                    parent_genome.clone(),
                    Some(LineageCompareContextV1 {
                        cell_id: passport.cell_id,
                        parent_cell_id: passport.parent_cell_id,
                    }),
                )
            }
            PassportCompareTarget::OtherCell(cell_id) => {
                let Some(genome) = self.resolve_cell_genome(cell_id) else {
                    return CompareSpec::Blocked(LineageCompareBlocker::MissingGenome { cell_id });
                };
                (genome, None)
            }
        };
        CompareSpec::Ready {
            query: CompareLineageGenomesQueryV1 {
                snapshot,
                left: left.clone(),
                right: right.clone(),
                context: context.clone(),
                page: PageRequestV1 {
                    limit: LINEAGE_COMPARE_PAGE_LIMIT,
                    cursor: None,
                },
            },
            left,
            right,
            context,
        }
    }

    pub(crate) fn journal_compare_spec(&self, snapshot: SnapshotRefV1) -> CompareSpec {
        let (Some(a), Some(b)) = (self.anchor_a, self.anchor_b) else {
            return CompareSpec::Blocked(LineageCompareBlocker::MissingAnchors);
        };
        let Some(left) = self.resolve_cell_genome(a) else {
            return CompareSpec::Blocked(LineageCompareBlocker::MissingGenome { cell_id: a });
        };
        let Some(right) = self.resolve_cell_genome(b) else {
            return CompareSpec::Blocked(LineageCompareBlocker::MissingGenome { cell_id: b });
        };
        CompareSpec::Ready {
            query: CompareLineageGenomesQueryV1 {
                snapshot,
                left: left.clone(),
                right: right.clone(),
                context: None,
                page: PageRequestV1 {
                    limit: LINEAGE_COMPARE_PAGE_LIMIT,
                    cursor: None,
                },
            },
            left,
            right,
            context: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_compare_request(
        &mut self,
        request_id: u128,
        snapshot: SnapshotRefV1,
        source: CompareSource,
        left: GenomeRefV1,
        right: GenomeRefV1,
        context: Option<LineageCompareContextV1>,
        cursor: Option<Vec<u8>>,
    ) {
        let append = cursor.is_some();
        let pending = PendingCompare {
            request_id,
            snapshot,
            source,
            left,
            right,
            context,
            cursor,
        };
        match source {
            CompareSource::Passport => {
                if append {
                    self.passport_compare_more_requested = false;
                } else {
                    self.passport_compare_request_needed = false;
                    self.passport_compare_state = LineageLoadState::Loading;
                    self.passport_compare_error = None;
                }
                self.pending_passport_compare = Some(pending);
            }
            CompareSource::Journal => {
                if append {
                    self.journal_compare_more_requested = false;
                } else {
                    self.journal_compare_request_needed = false;
                    self.journal_compare_state = LineageLoadState::Loading;
                    self.journal_compare_error = None;
                }
                self.pending_journal_compare = Some(pending);
            }
        }
    }

    pub(crate) fn fail_compare_request(
        &mut self,
        source: CompareSource,
        append: bool,
        message: String,
    ) {
        match source {
            CompareSource::Passport => {
                self.pending_passport_compare = None;
                self.passport_compare_more_requested = false;
                self.passport_compare_error = Some(message);
                if !append {
                    self.passport_compare_request_needed = false;
                    self.passport_compare_state = LineageLoadState::Error;
                }
            }
            CompareSource::Journal => {
                self.pending_journal_compare = None;
                self.journal_compare_more_requested = false;
                self.journal_compare_error = Some(message);
                if !append {
                    self.journal_compare_request_needed = false;
                    self.journal_compare_state = LineageLoadState::Error;
                }
            }
        }
    }

    pub(crate) fn apply_compare_reply(
        &mut self,
        request_id: u128,
        view: LineageGenomeComparisonViewV1,
    ) -> bool {
        let passport_pending = self.pending_passport_compare.clone();
        let journal_pending = self.pending_journal_compare.clone();
        let (source, pending) = if let Some(pending) = passport_pending {
            if pending.request_id == request_id {
                (CompareSource::Passport, pending)
            } else if let Some(pending) = journal_pending {
                if pending.request_id == request_id {
                    (CompareSource::Journal, pending)
                } else {
                    return false;
                }
            } else {
                return false;
            }
        } else if let Some(pending) = journal_pending {
            if pending.request_id == request_id {
                (CompareSource::Journal, pending)
            } else {
                return false;
            }
        } else {
            return false;
        };
        if !self.key.matches_snapshot(&pending.snapshot) {
            match source {
                CompareSource::Passport => {
                    self.pending_passport_compare = None;
                }
                CompareSource::Journal => {
                    self.pending_journal_compare = None;
                }
            }
            return false;
        }
        if view.snapshot != pending.snapshot
            || view.left != pending.left
            || view.right != pending.right
        {
            // Stale / mismatched snapshot or sides: drop instead of mixing.
            match source {
                CompareSource::Passport => {
                    self.pending_passport_compare = None;
                    self.passport_compare_state = LineageLoadState::Stale;
                    self.passport_compare_request_needed = true;
                }
                CompareSource::Journal => {
                    self.pending_journal_compare = None;
                    self.journal_compare_state = LineageLoadState::Stale;
                    self.journal_compare_request_needed = true;
                }
            }
            return false;
        }
        if let Err(error) = view.validate() {
            self.fail_compare_request(source, pending.cursor.is_some(), error.to_string());
            return false;
        }
        let append = pending.cursor.is_some();
        match source {
            CompareSource::Passport => {
                self.pending_passport_compare = None;
                if append {
                    if let Some(existing) = self.passport_compare.as_mut() {
                        merge_compare_page(existing, view);
                    } else {
                        self.passport_compare = Some(view);
                    }
                } else {
                    self.passport_compare = Some(view);
                    self.passport_compare_error = None;
                    self.passport_compare_state = LineageLoadState::Loaded;
                    self.passport_compare_blocker = None;
                    self.ensure_selected_gene_for_passport();
                }
            }
            CompareSource::Journal => {
                self.pending_journal_compare = None;
                if append {
                    if let Some(existing) = self.journal_compare.as_mut() {
                        merge_compare_page(existing, view);
                    } else {
                        self.journal_compare = Some(view);
                    }
                } else {
                    self.journal_compare = Some(view);
                    self.journal_compare_error = None;
                    self.journal_compare_state = LineageLoadState::Loaded;
                    self.journal_compare_blocker = None;
                    self.ensure_selected_gene_for_journal();
                    self.ensure_promoter_energy();
                    self.promoter_evaluation = None;
                    self.pending_promoter = None;
                    self.promoter_state = LineageLoadState::Idle;
                    self.promoter_blocker = None;
                    self.promoter_request_needed = true;
                }
            }
        }
        true
    }

    fn ensure_selected_gene_for_passport(&mut self) {
        let gene_choices: Vec<u16> = self
            .passport_compare
            .as_ref()
            .filter(|view| view.available)
            .map(|view| view.genes.iter().map(|gene| gene.index).collect())
            .unwrap_or_default();
        if gene_choices.is_empty() {
            return;
        }
        if self
            .selected_gene
            .is_some_and(|index| gene_choices.contains(&index))
        {
            return;
        }
        let latest = self
            .map
            .as_ref()
            .and_then(|map| map.passport.cell_id.checked_sub(0).map(|_| &map.passport))
            .and_then(|_| self.map_nodes.get(&self.focus_cell_id.unwrap_or(0)))
            .and_then(|node| node.latest_change.as_ref())
            .and_then(|change| change.gene_index);
        let chosen = self
            .passport_compare
            .as_ref()
            .and_then(|view| default_gene_index(view, latest))
            .or_else(|| gene_choices.first().copied());
        self.selected_gene = chosen;
    }

    fn ensure_selected_gene_for_journal(&mut self) {
        let gene_choices: Vec<u16> = self
            .journal_compare
            .as_ref()
            .filter(|view| view.available)
            .map(|view| view.genes.iter().map(|gene| gene.index).collect())
            .unwrap_or_default();
        if gene_choices.is_empty() {
            return;
        }
        if self
            .selected_gene
            .is_some_and(|index| gene_choices.contains(&index))
        {
            return;
        }
        let chosen = self
            .journal_compare
            .as_ref()
            .and_then(|view| default_gene_index(view, None))
            .or_else(|| gene_choices.first().copied());
        self.selected_gene = chosen;
    }

    pub(crate) fn request_passport_compare_more(&mut self) {
        let has_more = self
            .passport_compare
            .as_ref()
            .is_some_and(|view| view.next_cursor.is_some());
        if has_more && self.pending_passport_compare.is_none() {
            self.passport_compare_more_requested = true;
        }
    }

    pub(crate) fn request_journal_compare_more(&mut self) {
        let has_more = self
            .journal_compare
            .as_ref()
            .is_some_and(|view| view.next_cursor.is_some());
        if has_more && self.pending_journal_compare.is_none() {
            self.journal_compare_more_requested = true;
        }
    }

    pub(crate) fn invalidate_journal_compare(&mut self) {
        self.journal_picker = None;
        self.promoter_input = None;
        self.journal_compare = None;
        self.journal_compare_state = LineageLoadState::Idle;
        self.journal_compare_error = None;
        self.journal_compare_blocker = None;
        self.pending_journal_compare = None;
        self.journal_compare_more_requested = false;
        self.promoter_evaluation = None;
        self.pending_promoter = None;
        self.promoter_state = LineageLoadState::Idle;
        self.promoter_error = None;
        self.promoter_blocker = None;
        self.promoter_request_needed = false;
    }

    pub(crate) fn request_journal_compare(&mut self) {
        self.journal_compare_request_needed = true;
        self.relationship_request_needed = true;
        if self.mode == LineageMode::Journal {
            self.request_secondary_queries();
        }
    }

    pub(crate) fn request_secondary_queries(&mut self) {
        if self.mode == LineageMode::Journal {
            self.journal_compare_request_needed = true;
            self.relationship_request_needed = true;
        }
    }

    // ------------------------------------------------------------------
    // Relationship
    // ------------------------------------------------------------------

    pub(crate) fn begin_relationship_request(
        &mut self,
        request_id: u128,
        snapshot: SnapshotRefV1,
        left_cell_id: u64,
        right_cell_id: u64,
    ) {
        self.relationship_request_needed = false;
        self.relationship_state = LineageLoadState::Loading;
        self.relationship_error = None;
        self.pending_relationship = Some(PendingRelationship {
            request_id,
            snapshot,
            left_cell_id,
            right_cell_id,
        });
    }

    pub(crate) fn fail_relationship_request(&mut self, message: String) {
        self.pending_relationship = None;
        self.relationship_request_needed = false;
        self.relationship_error = Some(message);
        self.relationship_state = LineageLoadState::Error;
    }

    pub(crate) fn apply_relationship_reply(
        &mut self,
        request_id: u128,
        view: LineageRelationshipViewV1,
    ) -> bool {
        let Some(pending) = self.pending_relationship.clone() else {
            return false;
        };
        if pending.request_id != request_id {
            return false;
        }
        if !self.key.matches_snapshot(&pending.snapshot) || view.snapshot != pending.snapshot {
            self.pending_relationship = None;
            self.relationship_state = LineageLoadState::Stale;
            self.relationship_request_needed = true;
            return false;
        }
        if view.left_cell_id != pending.left_cell_id
            || view.right_cell_id != pending.right_cell_id
            || self.anchor_a != Some(view.left_cell_id)
            || self.anchor_b != Some(view.right_cell_id)
        {
            self.pending_relationship = None;
            return false;
        }
        if let Err(error) = view.validate() {
            self.pending_relationship = None;
            self.relationship_error = Some(error.to_string());
            self.relationship_state = LineageLoadState::Error;
            return false;
        }
        self.pending_relationship = None;
        self.relationship = Some(view);
        self.relationship_error = None;
        self.relationship_state = LineageLoadState::Loaded;
        true
    }

    // ------------------------------------------------------------------
    // Promoter check + slider
    // ------------------------------------------------------------------

    pub(crate) fn snapshot_energy_q16_16(&self) -> Option<i32> {
        self.promoter_measurement().map(|(value, _)| value)
    }

    pub(crate) fn promoter_measurement(&self) -> Option<(i32, Option<u64>)> {
        let focus = self.focus_cell_id?;
        let map = self.map.as_ref().filter(|map| map.focus_cell_id == focus)?;
        if let Some(energy) = map.passport.energy_q16_16 {
            return Some((energy, map.passport.measured_at_tick));
        }
        map.energy
            .samples
            .last()
            .map(|sample| (sample.energy_q16_16, Some(sample.tick)))
    }

    pub(crate) fn selected_gene_row_for(
        &self,
        source: CompareSource,
    ) -> Option<&LineageGeneComparisonV1> {
        let index = self.selected_gene?;
        let view = match source {
            CompareSource::Passport => self.passport_compare.as_ref(),
            CompareSource::Journal => self.journal_compare.as_ref(),
        }?;
        if !view.available {
            return None;
        }
        view.genes.iter().find(|gene| gene.index == index)
    }

    pub(crate) fn selected_journal_gene(&self) -> Option<&LineageGeneComparisonV1> {
        self.selected_gene_row_for(CompareSource::Journal)
    }

    pub(crate) fn promoter_energy_thresholds(&self) -> Vec<i32> {
        let Some(gene) = self.selected_journal_gene() else {
            return Vec::new();
        };
        let mut thresholds = Vec::new();
        for promoter in [&gene.promoter_left, &gene.promoter_right]
            .into_iter()
            .flatten()
        {
            for condition in &promoter.conditions {
                if condition.source_kind == LineageConditionSourceKindV1::Channel
                    && condition.source_index == 1
                {
                    thresholds.push(condition.threshold_q16_16);
                }
            }
        }
        thresholds
    }

    pub(crate) fn promoter_slider(&self) -> PromoterSliderModel {
        PromoterSliderModel {
            min_q16_16: self.promoter_min_q16_16,
            max_q16_16: self.promoter_max_q16_16,
            step_q16_16: LINEAGE_SLIDER_STEP_Q16_16,
            value_q16_16: self
                .promoter_energy_q16_16
                .clamp(self.promoter_min_q16_16, self.promoter_max_q16_16),
        }
    }

    pub(crate) fn ensure_promoter_energy(&mut self) {
        let thresholds = self.promoter_energy_thresholds();
        let Some(_gene) = self.selected_journal_gene().cloned() else {
            self.promoter_blocker = Some(LineagePromoterBlocker::GeneNotFound);
            self.promoter_min_q16_16 = 0;
            self.promoter_max_q16_16 = LINEAGE_Q16_ONE;
            return;
        };
        let margin = LINEAGE_Q16_ONE.saturating_mul(8);
        let mut values = thresholds.clone();
        if values.is_empty() {
            // No ENERGY threshold in either promoter: range still covers zero
            // and the real snapshot energy.
            values.push(0);
        }
        let min_thr = *values.iter().min().unwrap_or(&0);
        let max_thr = *values.iter().max().unwrap_or(&0);
        let snapshot_energy = self.snapshot_energy_q16_16();
        let mut lo = min_thr.saturating_sub(margin).min(0);
        let mut hi = max_thr.saturating_add(margin).max(0);
        if let Some(energy) = snapshot_energy {
            lo = lo.min(energy.saturating_sub(margin));
            hi = hi.max(energy.saturating_add(margin));
        }
        if self.promoter_energy_initialized {
            lo = lo.min(self.promoter_energy_q16_16);
            hi = hi.max(self.promoter_energy_q16_16);
        }
        if hi <= lo {
            hi = lo.saturating_add(LINEAGE_Q16_ONE.saturating_mul(16));
        }
        self.promoter_min_q16_16 = lo;
        self.promoter_max_q16_16 = hi;
        if !self.promoter_energy_user_set || !self.promoter_energy_initialized {
            let initial = snapshot_energy.unwrap_or_else(|| {
                let mid = (i64::from(min_thr) + i64::from(max_thr)) / 2;
                mid as i32
            });
            self.promoter_energy_q16_16 = initial.clamp(lo, hi);
            self.promoter_energy_initialized = true;
        } else {
            self.promoter_energy_q16_16 = self.promoter_energy_q16_16.clamp(lo, hi);
        }
        // A gene present on both sides may legitimately have identical or
        // even empty (constitutive) promoters; only the absence of the gene
        // row/comparison blocks the check. Missing-gene absence per side is
        // reported from CompareGenomes (`promoter_* = None`).
        self.promoter_blocker = None;
    }

    pub(crate) fn set_promoter_energy(&mut self, value_q16_16: i32) -> bool {
        self.promoter_input = None;
        let slider = self.promoter_slider();
        let clamped = slider.clamp_value(value_q16_16);
        if clamped == self.promoter_energy_q16_16 && self.promoter_evaluation.is_some() {
            return false;
        }
        self.promoter_energy_user_set |= clamped != self.promoter_energy_q16_16;
        self.promoter_energy_q16_16 = clamped;
        self.promoter_energy_initialized = true;
        // Invalidate the previous evaluation: latest request wins, old values
        // are never shown as the outcome for the new energy.
        self.promoter_evaluation = None;
        self.pending_promoter = None;
        self.promoter_error = None;
        self.promoter_state = LineageLoadState::Idle;
        self.promoter_request_needed = true;
        true
    }

    /// Exact un-clamped value assignment for the Q16.16 truth-table tests.
    pub(crate) fn set_promoter_energy_exact(&mut self, value_q16_16: i32) -> bool {
        self.set_promoter_energy(value_q16_16)
    }

    pub(crate) fn promoter_apply_key(&mut self, key: &str) -> bool {
        let mut slider = self.promoter_slider();
        let changed = slider.apply_key(key);
        if changed {
            self.set_promoter_energy(slider.value_q16_16);
        }
        changed
    }

    pub(crate) fn promoter_spec(&self, snapshot: SnapshotRefV1) -> PromoterSpec {
        if self.journal_compare.is_none() {
            return PromoterSpec::Blocked(LineagePromoterBlocker::NeedComparison);
        }
        let Some(gene) = self.selected_journal_gene() else {
            return PromoterSpec::Blocked(LineagePromoterBlocker::GeneNotFound);
        };
        let view = self.journal_compare.as_ref().expect("checked above");
        let (Some(a), Some(b)) = (self.anchor_a, self.anchor_b) else {
            return PromoterSpec::Blocked(LineagePromoterBlocker::MissingGenome {
                side: LineageGenomeSideV1::Left,
            });
        };
        // Both sides are always evaluated together with one shared energy
        // value, including identical promoters and promoters with no
        // conditions; the host reports a missing gene per side.
        let left = PromoterSideKey {
            cell_id: a,
            genome: view.left.clone(),
            gene_index: gene.index,
        };
        let right = PromoterSideKey {
            cell_id: b,
            genome: view.right.clone(),
            gene_index: gene.index,
        };
        let energy_q16_16 = self.promoter_energy_q16_16;
        PromoterSpec::Ready {
            query: EvaluateLineagePromotersQueryV1 {
                snapshot,
                targets: vec![
                    LineagePromoterTargetV1 {
                        cell_id: Some(left.cell_id),
                        genome: left.genome.clone(),
                        gene_index: left.gene_index,
                    },
                    LineagePromoterTargetV1 {
                        cell_id: Some(right.cell_id),
                        genome: right.genome.clone(),
                        gene_index: right.gene_index,
                    },
                ],
                energy_q16_16,
            },
            left,
            right,
        }
    }

    pub(crate) fn begin_promoter_request(
        &mut self,
        request_id: u128,
        snapshot: SnapshotRefV1,
        energy_q16_16: i32,
        left: PromoterSideKey,
        right: PromoterSideKey,
    ) {
        self.promoter_request_needed = false;
        self.promoter_error = None;
        self.promoter_state = LineageLoadState::Loading;
        self.pending_promoter = Some(PendingPromoter {
            request_id,
            snapshot,
            energy_q16_16,
            left,
            right,
        });
    }

    pub(crate) fn fail_promoter_request(&mut self, message: String) {
        self.pending_promoter = None;
        self.promoter_request_needed = false;
        self.promoter_error = Some(message);
        self.promoter_state = LineageLoadState::Error;
    }

    pub(crate) fn apply_promoter_reply(
        &mut self,
        request_id: u128,
        view: LineagePromoterEvaluationViewV1,
    ) -> bool {
        let Some(pending) = self.pending_promoter.clone() else {
            return false;
        };
        if pending.request_id != request_id {
            return false;
        }
        if !self.key.matches_snapshot(&pending.snapshot) || view.snapshot != pending.snapshot {
            self.pending_promoter = None;
            self.promoter_state = LineageLoadState::Stale;
            self.promoter_request_needed = false;
            return false;
        }
        let pair_changed = self.anchor_a != Some(pending.left.cell_id)
            || self.anchor_b != Some(pending.right.cell_id)
            || self.selected_gene != Some(pending.left.gene_index)
            || self.selected_gene != Some(pending.right.gene_index)
            || self.journal_compare.as_ref().is_none_or(|view| {
                view.left != pending.left.genome || view.right != pending.right.genome
            });
        if view.energy_q16_16 != pending.energy_q16_16
            || self.promoter_energy_q16_16 != pending.energy_q16_16
            || pair_changed
        {
            // Latest energy/gene/pair wins: drop the old outcome without
            // restarting the whole snapshot generation.
            self.pending_promoter = None;
            self.promoter_state = LineageLoadState::Idle;
            self.promoter_request_needed = !pair_changed;
            return false;
        }
        if let Err(error) = view.validate() {
            self.pending_promoter = None;
            self.promoter_error = Some(error.to_string());
            self.promoter_state = LineageLoadState::Error;
            return false;
        }
        self.pending_promoter = None;
        self.promoter_blocker = None;
        self.promoter_error = None;
        self.promoter_state = LineageLoadState::Loaded;
        self.promoter_evaluation = Some(view);
        true
    }

    /// Result lookup by anchor cell + index; works after reply even when the
    /// pending correlation was cleared on accept.
    pub(crate) fn promoter_target_for_side(
        &self,
        side_left: bool,
    ) -> Option<&LineagePromoterTargetResultV1> {
        let view = self.promoter_evaluation.as_ref()?;
        let gene_index = self.selected_gene?;
        let compare = self.journal_compare.as_ref()?;
        let (cell, genome) = if side_left {
            (self.anchor_a?, &compare.left)
        } else {
            (self.anchor_b?, &compare.right)
        };
        view.targets
            .iter()
            .find(|target| {
                target.genome == *genome
                    && target.gene_index == gene_index
                    && target.cell_id.is_none_or(|id| id == cell)
            })
            .or_else(|| {
                // Some hosts omit cell_id; match genome+gene only when unique.
                let matches: Vec<_> = view
                    .targets
                    .iter()
                    .filter(|target| {
                        target.genome == *genome
                            && target.gene_index == gene_index
                            && target.cell_id.is_none()
                    })
                    .collect();
                (matches.len() == 1).then(|| matches[0])
            })
    }

    // ------------------------------------------------------------------
    // Derived views
    // ------------------------------------------------------------------

    pub(crate) fn layout(&self) -> LineageLayout {
        if self.map.is_none() || self.map_nodes.is_empty() {
            return LineageLayout::default();
        }
        let branches = self
            .map
            .as_ref()
            .map(|map| map.branches.as_slice())
            .unwrap_or(&[]);
        compute_layout(
            &self.map_nodes,
            &self.map_relations,
            branches,
            self.focus_cell_id,
            &self.collapsed,
            &self.layout_cache,
            self.map_column_width,
        )
    }

    pub(crate) fn layout_mut_cache(&mut self) {
        let focus = self.focus_cell_id;
        let Some(map) = self.map.as_ref() else {
            return;
        };
        let branches = map.branches.as_slice();
        if self.map_nodes.is_empty() {
            return;
        }
        let layout = compute_layout(
            &self.map_nodes,
            &self.map_relations,
            branches,
            focus,
            &self.collapsed,
            &self.layout_cache,
            self.map_column_width,
        );
        let current: BTreeSet<u64> = self.map_nodes.keys().copied().collect();
        for node in &layout.nodes {
            self.layout_cache
                .positions
                .insert(node.cell_id, (node.depth, node.y));
        }
        self.layout_cache.prune(&current);
    }

    pub(crate) fn update_layout_cache(&mut self) {
        self.layout_mut_cache();
    }

    pub(crate) fn energy_chart(&self) -> Option<EnergyChartModel> {
        let map = self.map.as_ref()?;
        Some(EnergyChartModel::from_series(
            &map.energy,
            Some(&map.passport),
        ))
    }

    /// Passport-derived selected gene row. Reads ONLY `passport_compare` so
    /// journal state/focus can never leak into the passport card.
    pub(crate) fn selected_gene_row(&self) -> Option<&LineageGeneComparisonV1> {
        self.selected_gene_row_for(CompareSource::Passport)
    }

    pub(crate) fn branch_for_node(&self, node: &LineageMapNodeV1) -> Option<&LineageBranchV1> {
        let branches = self
            .map
            .as_ref()
            .map(|map| map.branches.as_slice())
            .or_else(|| {
                self.journal
                    .as_ref()
                    .map(|journal| journal.branches.as_slice())
            })?;
        let branch_id = node.branch_id?;
        branches.iter().find(|branch| branch.branch_id == branch_id)
    }

    /// True when the visible node is the end of its branch line (no rendered
    /// children, collapsed children or an incomplete count).
    pub(crate) fn node_is_branch_end(&self, cell_id: u64) -> bool {
        let Some(node) = self.map_nodes.get(&cell_id) else {
            return false;
        };
        if self.collapsed.contains(&cell_id) {
            return true;
        }
        let rendered_children = self
            .map_nodes
            .values()
            .filter(|child| child.parent_cell_id == Some(cell_id))
            .count() as u64;
        rendered_children == 0 && node.children.value == 0
    }

    pub(crate) fn focus_passport(&self) -> Option<&LineagePassportV1> {
        let focus = self.focus_cell_id?;
        let map = self.map.as_ref()?;
        (map.passport.cell_id == focus).then_some(&map.passport)
    }

    pub(crate) fn focus_parent_cell(&self) -> Option<u64> {
        let focus = self.focus_cell_id?;
        if let Some(parent) = self
            .map_nodes
            .get(&focus)
            .and_then(|node| node.parent_cell_id)
            .filter(|parent| self.map_nodes.contains_key(parent))
        {
            return Some(parent);
        }
        self.map_relations
            .values()
            .find(|relation| {
                relation.kind == LineageRelationKindV1::Birth && relation.to_cell_id == focus
            })
            .and_then(|relation| relation.from_cell_id)
            .filter(|from| self.map_nodes.contains_key(from))
    }

    pub(crate) fn focus_children_cells(&self) -> Vec<u64> {
        let Some(focus) = self.focus_cell_id else {
            return Vec::new();
        };
        let mut children: BTreeSet<u64> = self
            .map_nodes
            .values()
            .filter(|node| node.parent_cell_id == Some(focus))
            .map(|node| node.cell_id)
            .collect();
        for relation in self.map_relations.values() {
            if relation.kind == LineageRelationKindV1::Birth
                && relation.from_cell_id == Some(focus)
                && self.map_nodes.contains_key(&relation.to_cell_id)
            {
                children.insert(relation.to_cell_id);
            }
        }
        children.into_iter().collect()
    }

    pub(crate) fn focus_donor_cells(&self) -> Vec<u64> {
        let Some(focus) = self.focus_cell_id else {
            return Vec::new();
        };
        let mut donors: BTreeSet<u64> = BTreeSet::new();
        for relation in self.map_relations.values() {
            if matches!(
                relation.kind,
                LineageRelationKindV1::HorizontalTransfer | LineageRelationKindV1::CrossoverSource
            ) && relation.to_cell_id == focus
                && let Some(from) = relation.from_cell_id
                && self.map_nodes.contains_key(&from)
            {
                donors.insert(from);
            }
        }
        donors.into_iter().collect()
    }

    pub(crate) fn passport_compare_options(&self) -> Vec<PassportCompareOption> {
        let mut options = Vec::new();
        if let Some(map) = self.map.as_ref() {
            let passport = &map.passport;
            if !(passport.origin == LineageOriginKindV1::Founder
                && passport.parent_genome_at_division.is_none())
                && passport.parent_genome_at_division.is_some()
            {
                options.push(PassportCompareOption {
                    target: PassportCompareTarget::ParentAtDivision,
                    label_key: "lineage.compare.parent_at_division",
                    cell_id: passport.parent_cell_id,
                });
            }
            for node in self.map_nodes.values() {
                if Some(node.cell_id) == self.focus_cell_id {
                    continue;
                }
                if self.resolve_cell_genome(node.cell_id).is_some() {
                    options.push(PassportCompareOption {
                        target: PassportCompareTarget::OtherCell(node.cell_id),
                        label_key: "lineage.compare.other_cell",
                        cell_id: Some(node.cell_id),
                    });
                }
            }
        }
        options
    }

    pub(crate) fn journal_comparison_cells(&self) -> Vec<u64> {
        let mut cells = BTreeSet::new();
        if let Some(a) = self.anchor_a {
            cells.insert(a);
        }
        if let Some(b) = self.anchor_b {
            cells.insert(b);
        }
        for node in self.map_nodes.values() {
            if self.resolve_cell_genome(node.cell_id).is_some() {
                cells.insert(node.cell_id);
            }
        }
        for event in &self.journal_events {
            if self.resolve_cell_genome(event.cell_id).is_some() {
                cells.insert(event.cell_id);
            }
        }
        cells.into_iter().collect()
    }

    #[allow(dead_code)]
    pub(crate) fn history_notices(&self) -> Vec<String> {
        let mut notices = Vec::new();
        if let Some(map) = self.map.as_ref() {
            for notice in &map.completeness.notices {
                notices.push(reason_key(notice.reason).to_owned());
            }
        }
        notices
    }

    fn map_radius_limited(&self) -> bool {
        self.map.as_ref().is_some_and(|map| {
            map.family.complete
                && map.next_cursor.is_none()
                && self.map_nodes.len() < map.family.known_cells as usize
        })
    }

    /// A display radius alone is not an archive loss or a journal warning.
    pub(crate) fn only_map_radius_limited(&self) -> bool {
        self.map_radius_limited()
            && self.map.as_ref().is_some_and(|map| {
                map.passport.gaps.is_empty()
                    && map.completeness.reliable_from_tick == Some(0)
                    && matches!(map.completeness.notices.as_slice(), [notice]
                    if notice.reason == LineageUnavailableReasonV1::WorkLimitReached)
            })
            && self
                .journal
                .as_ref()
                .is_none_or(|journal| journal.completeness.complete)
    }

    /// Report real archive gaps per section, independently of display limits.
    pub(crate) fn completeness_lines(&self, lang: Language) -> Vec<String> {
        if self.only_map_radius_limited() {
            return match self.mode {
                LineageMode::Map => vec![tr(lang, "lineage.incomplete.radius")],
                LineageMode::Journal => Vec::new(),
            };
        }
        let mut lines: Vec<String> = Vec::new();
        if let Some(map) = self.map.as_ref() {
            if !map.completeness.complete
                || !map.completeness.notices.is_empty()
                || !map.family.complete
            {
                let section = tr(lang, "lineage.incomplete.section.map");
                let section = section.as_str();
                let more = tr(lang, "lineage.reason.need_more_data");
                if map.completeness.notices.is_empty() && !map.family.complete {
                    lines.push(tr_fmt(
                        lang,
                        "lineage.incomplete.generic",
                        &[section, more.as_str()],
                    ));
                }
                for notice in &map.completeness.notices {
                    if notice.reason == LineageUnavailableReasonV1::WorkLimitReached
                        && self.map_radius_limited()
                    {
                        lines.push(tr(lang, "lineage.incomplete.radius"));
                        continue;
                    }
                    let reason = reason_label(lang, notice.reason);
                    let text = match notice.at_tick {
                        Some(tick) => tr_fmt(
                            lang,
                            "lineage.incomplete.at_tick",
                            &[section, reason.as_str(), &tick.to_string()],
                        ),
                        None => tr_fmt(
                            lang,
                            "lineage.incomplete.generic",
                            &[section, reason.as_str()],
                        ),
                    };
                    if !lines.contains(&text) {
                        lines.push(text);
                    }
                }
                if let Some(from) = map.completeness.reliable_from_tick
                    && from > 0
                {
                    lines.push(tr_fmt(
                        lang,
                        "lineage.incomplete.reliable_tail",
                        &[section, &from.to_string()],
                    ));
                }
                if map.next_cursor.is_some() {
                    lines.push(tr_fmt(lang, "lineage.incomplete.continue_map", &[section]));
                }
            }
            if !map.passport.gaps.is_empty() {
                let section = tr(lang, "lineage.incomplete.section.passport");
                let reasons: Vec<String> = map
                    .passport
                    .gaps
                    .iter()
                    .map(|reason| reason_label(lang, *reason))
                    .collect();
                let joined = reasons.join(" · ");
                lines.push(tr_fmt(
                    lang,
                    "lineage.incomplete.generic",
                    &[section.as_str(), joined.as_str()],
                ));
            }
        }
        if let Some(journal) = self.journal.as_ref()
            && (!journal.completeness.complete || !journal.completeness.notices.is_empty())
        {
            {
                let section = tr(lang, "lineage.incomplete.section.journal");
                let section = section.as_str();
                let more = tr(lang, "lineage.reason.need_more_data");
                if journal.completeness.notices.is_empty() {
                    lines.push(tr_fmt(
                        lang,
                        "lineage.incomplete.generic",
                        &[section, more.as_str()],
                    ));
                }
                for notice in &journal.completeness.notices {
                    let reason = reason_label(lang, notice.reason);
                    let text = match notice.at_tick {
                        Some(tick) => tr_fmt(
                            lang,
                            "lineage.incomplete.at_tick",
                            &[section, reason.as_str(), &tick.to_string()],
                        ),
                        None => tr_fmt(
                            lang,
                            "lineage.incomplete.generic",
                            &[section, reason.as_str()],
                        ),
                    };
                    if !lines.contains(&text) {
                        lines.push(text);
                    }
                }
                if let Some(from) = journal.completeness.reliable_from_tick
                    && from > 0
                {
                    lines.push(tr_fmt(
                        lang,
                        "lineage.incomplete.reliable_tail",
                        &[section, &from.to_string()],
                    ));
                }
                if journal.next_cursor.is_some() {
                    // Journal events already loaded may start earlier than the
                    // reliable tail; say so explicitly instead of hiding them.
                    if let Some(first) = self.journal_events.first() {
                        lines.push(tr_fmt(
                            lang,
                            "lineage.incomplete.journal_loaded_from",
                            &[&first.tick.to_string()],
                        ));
                    }
                    lines.push(tr_fmt(
                        lang,
                        "lineage.incomplete.continue_journal",
                        &[section],
                    ));
                }
            }
        }
        lines
    }

    pub(crate) fn selected_gene_name(&self, source: CompareSource) -> String {
        self.selected_gene_row_for(source)
            .and_then(|gene| {
                gene.name_right
                    .as_deref()
                    .or(gene.name_left.as_deref())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| {
                self.selected_gene
                    .map(|index| format!("G{index}"))
                    .unwrap_or_else(|| tr(Language::En, "lineage.gene.unnamed"))
            })
    }

    fn comparison_pair(&self, source: CompareSource) -> Option<(Option<u64>, u64)> {
        match source {
            CompareSource::Passport => {
                let passport = &self.map.as_ref()?.passport;
                let left = match self.passport_target {
                    PassportCompareTarget::ParentAtDivision => passport.parent_cell_id,
                    PassportCompareTarget::OtherCell(id) => Some(id),
                    PassportCompareTarget::FounderGenome => return None,
                };
                Some((left, passport.cell_id))
            }
            CompareSource::Journal => Some((Some(self.anchor_a?), self.anchor_b?)),
        }
    }

    pub(crate) fn comparison_headline(
        &self,
        lang: Language,
        source: CompareSource,
    ) -> Option<String> {
        let (left, right) = self.comparison_pair(source)?;
        let left = left
            .map(|id| id.to_string())
            .unwrap_or_else(|| "?".to_owned());
        Some(tr_fmt(
            lang,
            "lineage.mutation.comparison",
            &[&left, &right.to_string()],
        ))
    }

    /// Only a confirmed event can date a mutation. Swapping the two compared
    /// versions must never reverse the historical parent and child.
    pub(crate) fn mutation_headline(
        &self,
        lang: Language,
        source: CompareSource,
    ) -> Option<String> {
        let view = match source {
            CompareSource::Passport => self.passport_compare.as_ref()?,
            CompareSource::Journal => self.journal_compare.as_ref()?,
        };
        if !view.available || view.left == view.right {
            return None;
        }
        let gene_row = self.selected_gene_row_for(source)?;
        if gene_row.kind == LineageGeneDiffKindV1::Identical {
            return None;
        }
        let gene = gene_row
            .name_right
            .as_deref()
            .or(gene_row.name_left.as_deref())
            .unwrap_or("?");
        let (left, right) = self.comparison_pair(source)?;
        let left = left?;
        let (parent, child, tick) = if view.provenance.confirmed
            && view.provenance.event_kind == Some(LineageEventKindV1::Mutation)
        {
            (left, right, view.provenance.event_tick?)
        } else {
            // Free comparisons carry no event context. Match both cell IDs
            // and both genome versions against the actual journal entries.
            self.journal_events.iter().find_map(|event| {
                if event.kind != LineageEventKindV1::Mutation {
                    return None;
                }
                let parent = event.related_cell_id?;
                let versions = match (parent, event.cell_id) {
                    pair if pair == (left, right) => (&view.left, &view.right),
                    pair if pair == (right, left) => (&view.right, &view.left),
                    _ => return None,
                };
                (event.genome_before.as_ref()? == versions.0
                    && event.genome_after.as_ref()? == versions.1)
                    .then_some((parent, event.cell_id, event.tick))
            })?
        };
        Some(tr_fmt(
            lang,
            "lineage.mutation.headline_tick",
            &[
                &format!("#{parent}"),
                &format!("#{child}"),
                &tick.to_string(),
                gene,
            ],
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PassportCompareOption {
    pub target: PassportCompareTarget,
    pub label_key: &'static str,
    pub cell_id: Option<u64>,
}

fn merge_compare_page(
    existing: &mut LineageGenomeComparisonViewV1,
    page: LineageGenomeComparisonViewV1,
) {
    for row in page.instructions {
        let duplicate = existing.instructions.iter().any(|current| {
            current.gene_index == row.gene_index && current.pc == row.pc && current.kind == row.kind
        });
        if !duplicate {
            existing.instructions.push(row);
        }
    }
    existing
        .instructions
        .sort_by_key(|row| (row.gene_index, row.pc, row.kind as u8));
    for constant in page.constants {
        if !existing
            .constants
            .iter()
            .any(|current| current.index == constant.index)
        {
            existing.constants.push(constant);
        }
    }
    existing.constants.sort_by_key(|row| row.index);
    existing.next_cursor = page.next_cursor;
    existing.total_instruction_diffs = existing
        .total_instruction_diffs
        .max(page.total_instruction_diffs);
}

fn default_gene_index(view: &LineageGenomeComparisonViewV1, preferred: Option<u16>) -> Option<u16> {
    if let Some(index) = preferred
        && view.genes.iter().any(|gene| gene.index == index)
    {
        return Some(index);
    }
    view.genes
        .iter()
        .find(|gene| gene.promoter_changed)
        .map(|gene| gene.index)
        .or_else(|| {
            view.genes
                .iter()
                .find(|gene| gene.kind != LineageGeneDiffKindV1::Identical)
                .map(|gene| gene.index)
        })
        .or_else(|| view.genes.first().map(|gene| gene.index))
}

// ---------------------------------------------------------------------------
// Deterministic layout
// ---------------------------------------------------------------------------

fn compute_layout(
    nodes: &BTreeMap<u64, LineageMapNodeV1>,
    relations: &BTreeMap<u64, LineageRelationV1>,
    branches: &[LineageBranchV1],
    focus: Option<u64>,
    collapsed: &BTreeSet<u64>,
    cache: &LineageLayoutCache,
    column_width: f32,
) -> LineageLayout {
    if nodes.is_empty() {
        return LineageLayout::default();
    }
    let focus_id = focus.filter(|id| nodes.contains_key(id));
    // Parent links come from the node itself, falling back to a confirmed
    // Birth relation. Unknown parent ids that are not in the map stay `None`.
    let mut parent_of: BTreeMap<u64, u64> = BTreeMap::new();
    for node in nodes.values() {
        if let Some(parent) = node.parent_cell_id
            && parent != node.cell_id
            && nodes.contains_key(&parent)
        {
            parent_of.insert(node.cell_id, parent);
        }
    }
    for relation in relations.values() {
        if relation.kind == LineageRelationKindV1::Birth
            && let Some(from) = relation.from_cell_id
            && from != relation.to_cell_id
            && nodes.contains_key(&from)
            && nodes.contains_key(&relation.to_cell_id)
        {
            parent_of.entry(relation.to_cell_id).or_insert(from);
        }
    }
    let mut children_of: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for (&child, &parent) in &parent_of {
        children_of.entry(parent).or_default().push(child);
    }
    for list in children_of.values_mut() {
        list.sort_by_key(|id| {
            let node = &nodes[id];
            (node.branch_lane, node.branch_id, *id)
        });
    }

    // Path from focus to the root (only within known nodes; never invented).
    let mut path_cells = BTreeSet::new();
    let mut cursor = focus_id;
    let mut guard = 0usize;
    while let Some(id) = cursor {
        if !path_cells.insert(id) || guard > nodes.len() {
            break;
        }
        guard += 1;
        cursor = parent_of.get(&id).copied();
    }

    // Depth via parent chain; cached depths keep positions stable across updates.
    let mut depths: BTreeMap<u64, u32> = BTreeMap::new();
    for id in nodes.keys().copied() {
        let mut depth = 0u32;
        let mut walk = parent_of.get(&id).copied();
        let mut seen = BTreeSet::new();
        seen.insert(id);
        while let Some(parent) = walk {
            if !seen.insert(parent) || depth > nodes.len() as u32 {
                break;
            }
            depth += 1;
            walk = parent_of.get(&parent).copied();
        }
        depth = nodes
            .get(&id)
            .and_then(|node| node.birth_depth)
            .unwrap_or(depth);
        if let Some((cached_depth, _)) = cache.positions.get(&id) {
            depth = *cached_depth;
        }
        depths.insert(id, depth);
    }

    // Collapse hides descendants, but never hides the focus path.
    let mut hidden = BTreeSet::new();
    let mut hidden_count: BTreeMap<u64, u64> = BTreeMap::new();
    if !collapsed.is_empty() {
        let mut stack: Vec<u64> = collapsed
            .iter()
            .copied()
            .filter(|id| nodes.contains_key(id))
            .collect();
        while let Some(current) = stack.pop() {
            if let Some(children) = children_of.get(&current) {
                for &child in children {
                    if path_cells.contains(&child) {
                        continue;
                    }
                    if hidden.insert(child) {
                        *hidden_count.entry(current).or_default() += 1;
                        stack.push(child);
                    }
                }
            }
        }
    }
    let visible: BTreeSet<u64> = nodes
        .keys()
        .copied()
        .filter(|id| !hidden.contains(id))
        .collect();

    let mut positions: BTreeMap<u64, (u32, f32)> = BTreeMap::new();
    let mut placed_by_column: BTreeMap<u32, Vec<f32>> = BTreeMap::new();

    // Start from cached positions for visible nodes.
    for &id in &visible {
        if let Some((depth, y)) = cache.positions.get(&id) {
            positions.insert(id, (*depth, *y));
            placed_by_column.entry(*depth).or_default().push(*y);
        }
    }

    // Fresh layout for cells without a cached position: tidy tree rows.
    let new_nodes: Vec<u64> = visible
        .iter()
        .copied()
        .filter(|id| !positions.contains_key(id))
        .collect();
    if !new_nodes.is_empty() {
        // Order leaves with DFS from roots so related branches stay grouped.
        let mut roots: Vec<u64> = visible
            .iter()
            .copied()
            .filter(|id| {
                parent_of
                    .get(id)
                    .is_none_or(|parent| !visible.contains(parent))
            })
            .collect();
        roots.sort_by_key(|id| {
            let node = &nodes[id];
            (node.branch_lane, node.branch_id, *id)
        });
        let mut row_of: BTreeMap<u64, f32> = BTreeMap::new();
        let mut next_leaf_row = 0u64;
        fn assign_rows(
            id: u64,
            children_of: &BTreeMap<u64, Vec<u64>>,
            visible: &BTreeSet<u64>,
            visiting: &mut BTreeSet<u64>,
            row_of: &mut BTreeMap<u64, f32>,
            next_leaf_row: &mut u64,
        ) -> f32 {
            if let Some(row) = row_of.get(&id) {
                return *row;
            }
            if !visiting.insert(id) {
                return *next_leaf_row as f32;
            }
            let children: Vec<u64> = children_of
                .get(&id)
                .map(|list| {
                    list.iter()
                        .copied()
                        .filter(|child| visible.contains(child))
                        .collect()
                })
                .unwrap_or_default();
            let row = if children.is_empty() {
                let row = *next_leaf_row as f32;
                *next_leaf_row += 1;
                row
            } else {
                let mut sum = 0.0f32;
                let mut count = 0.0f32;
                for child in children {
                    if !visiting.contains(&child) {
                        sum += assign_rows(
                            child,
                            children_of,
                            visible,
                            visiting,
                            row_of,
                            next_leaf_row,
                        );
                        count += 1.0;
                    }
                }
                if count > 0.0 { sum / count } else { 0.0 }
            };
            visiting.remove(&id);
            row_of.insert(id, row);
            row
        }
        let mut visiting = BTreeSet::new();
        for root in roots {
            assign_rows(
                root,
                &children_of,
                &visible,
                &mut visiting,
                &mut row_of,
                &mut next_leaf_row,
            );
        }
        // Nodes hidden under a collapsed/unreachable parent (cycle safety).
        for &id in &visible {
            row_of.entry(id).or_insert_with(|| {
                let row = next_leaf_row as f32;
                next_leaf_row += 1;
                row
            });
        }
        let mut fresh: Vec<u64> = new_nodes.clone();
        fresh.sort_by(|a, b| {
            let ra = row_of.get(a).copied().unwrap_or(0.0);
            let rb = row_of.get(b).copied().unwrap_or(0.0);
            ra.partial_cmp(&rb)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.cmp(b))
        });
        for id in fresh {
            let depth = depths[&id];
            let desired_row = row_of.get(&id).copied().unwrap_or(0.0);
            let desired_y = MAP_MARGIN_Y + desired_row * MAP_ROW_HEIGHT;
            let parent_y = parent_of
                .get(&id)
                .and_then(|parent| positions.get(parent).map(|(_, y)| *y));
            let preferred_y = parent_y
                .map(|py| py + ((id as i64 % 3) - 1) as f32 * MAP_ROW_HEIGHT * 0.5)
                .unwrap_or(desired_y);
            let column = placed_by_column.entry(depth).or_default();
            let y = find_free_y(column, preferred_y, desired_y);
            column.push(y);
            positions.insert(id, (depth, y));
        }
    }

    // Stable columns: xs from depth; include all columns that have nodes.
    let mut columns: Vec<u32> = positions.values().map(|(depth, _)| *depth).collect();
    columns.sort_unstable();
    columns.dedup();
    let column_x = |depth: u32| MAP_MARGIN_X + depth as f32 * column_width;

    // Relations for edges, plus the focus path edge set.
    let mut edges: Vec<LineageEdgeLayout> = Vec::new();
    let mut path_edges = BTreeSet::new();
    let mut birth_covered: BTreeSet<(u64, u64)> = BTreeSet::new();
    for relation in relations.values() {
        let Some(&(from_depth, from_y)) = relation
            .from_cell_id
            .as_ref()
            .and_then(|from| positions.get(from))
        else {
            continue;
        };
        let Some(&(to_depth, to_y)) = positions.get(&relation.to_cell_id) else {
            continue;
        };
        let from_id = relation.from_cell_id.unwrap_or(0);
        let from_x = column_x(from_depth);
        let to_x = column_x(to_depth);
        let (from_point, to_point, control) =
            edge_curve(from_x, from_y, to_x, to_y, relation.kind, MAP_NODE_RADIUS);
        let on_path = relation.kind == LineageRelationKindV1::Birth
            && path_cells.contains(&from_id)
            && path_cells.contains(&relation.to_cell_id);
        if on_path {
            path_edges.insert(relation.relation_id);
        }
        if relation.kind == LineageRelationKindV1::Birth {
            birth_covered.insert((from_id, relation.to_cell_id));
        }
        edges.push(LineageEdgeLayout {
            relation_id: relation.relation_id,
            kind: relation.kind,
            from: Some(from_id),
            to: relation.to_cell_id,
            from_point,
            to_point,
            control,
            on_path,
            confirmed: relation.confirmed,
            tick: relation.tick,
            synthetic: false,
        });
    }
    // Synthesize birth edges when only node.parent_cell_id is known.
    for (&child, &parent) in &parent_of {
        if birth_covered.contains(&(parent, child)) {
            continue;
        }
        let (Some(&(from_depth, from_y)), Some(&(to_depth, to_y))) =
            (positions.get(&parent), positions.get(&child))
        else {
            continue;
        };
        let from_x = column_x(from_depth);
        let to_x = column_x(to_depth);
        let (from_point, to_point, control) = edge_curve(
            from_x,
            from_y,
            to_x,
            to_y,
            LineageRelationKindV1::Birth,
            MAP_NODE_RADIUS,
        );
        let on_path = path_cells.contains(&parent) && path_cells.contains(&child);
        edges.push(LineageEdgeLayout {
            relation_id: u64::MAX - child,
            kind: LineageRelationKindV1::Birth,
            from: Some(parent),
            to: child,
            from_point,
            to_point,
            control,
            on_path,
            confirmed: true,
            tick: None,
            synthetic: true,
        });
    }

    // Transfer/crossover markers per target node (never fabricated sources).
    let mut transfer_targets = BTreeSet::new();
    let mut crossover_targets = BTreeSet::new();
    let mut unknown_sources = BTreeSet::new();
    for relation in relations.values() {
        let known_source = relation.from_cell_id.filter(|from| visible.contains(from));
        match relation.kind {
            LineageRelationKindV1::HorizontalTransfer => {
                transfer_targets.insert(relation.to_cell_id);
                if known_source.is_none() {
                    unknown_sources.insert(relation.to_cell_id);
                }
            }
            LineageRelationKindV1::CrossoverSource => {
                crossover_targets.insert(relation.to_cell_id);
                if known_source.is_none() {
                    unknown_sources.insert(relation.to_cell_id);
                }
            }
            LineageRelationKindV1::Birth => {}
        }
        if let Some(source) = relation.from_cell_id {
            let source_in_map = visible.contains(&source)
                && (relation.kind == LineageRelationKindV1::Birth
                    || positions.contains_key(&source));
            if source_in_map
                && matches!(
                    self_relation_kind(relation),
                    LineageRelationKindV1::HorizontalTransfer
                        | LineageRelationKindV1::CrossoverSource
                )
            {
                // Special edges are already in `edges` above.
            }
        }
    }
    // Also mark target nodes that only have genome-level transfer relations.
    for relation in relations.values() {
        if matches!(
            relation.kind,
            LineageRelationKindV1::HorizontalTransfer | LineageRelationKindV1::CrossoverSource
        ) && positions.contains_key(&relation.to_cell_id)
        {
            if relation.kind == LineageRelationKindV1::HorizontalTransfer {
                transfer_targets.insert(relation.to_cell_id);
            } else {
                crossover_targets.insert(relation.to_cell_id);
            }
        }
    }

    let branch_fates: BTreeMap<u64, (LineageBranchFateV1, bool)> = branches
        .iter()
        .map(|branch| (branch.branch_id, (branch.fate, branch.fate_confirmed)))
        .collect();
    let mut node_layouts: Vec<LineageNodeLayout> = Vec::with_capacity(positions.len());
    for (&id, &(depth, y)) in &positions {
        let node = &nodes[&id];
        let x = column_x(depth);
        let label_rect = LineageRect {
            x: x - MAP_LABEL_WIDTH / 2.0,
            y: y + MAP_LABEL_OFFSET_Y,
            w: MAP_LABEL_WIDTH,
            h: MAP_LABEL_HEIGHT,
        };
        let hidden_children = *hidden_count.get(&id).unwrap_or(&0);
        let rendered_children = children_of
            .get(&id)
            .map(|list| list.iter().filter(|child| visible.contains(child)).count() as u64)
            .unwrap_or(0);
        let has_more_children = node.children.kind != LineageCountKindV1::Exact
            || rendered_children < node.children.value
            || node.gaps.iter().any(|reason| {
                matches!(
                    reason,
                    LineageUnavailableReasonV1::NeedMoreData
                        | LineageUnavailableReasonV1::WorkLimitReached
                        | LineageUnavailableReasonV1::MissingEventHistory
                )
            });
        let mutation = node.latest_change.as_ref().is_some_and(is_mutating_change)
            || node.origin == LineageOriginKindV1::Division
                && node
                    .latest_change
                    .as_ref()
                    .is_some_and(|change| change.kind != LineageProgramChangeKindV1::Identical);
        // Place the mutation marker on the incoming confirmed birth edge, far
        // from the A (top-left) and B (top-right) portrait badges.
        let mutation_point = mutation.then(|| {
            let edge = edges.iter().find(|edge| {
                edge.kind == LineageRelationKindV1::Birth && edge.to == id && edge.from.is_some()
            });
            if let Some(edge) = edge {
                let mt = 0.5f32;
                let t = 0.5f32;
                let px = mt * mt * edge.from_point.0
                    + 2.0 * mt * t * edge.control.0
                    + t * t * edge.to_point.0;
                let py = mt * mt * edge.from_point.1
                    + 2.0 * mt * t * edge.control.1
                    + t * t * edge.to_point.1;
                (px, py)
            } else {
                (x - MAP_NODE_RADIUS - 14.0, y - MAP_NODE_RADIUS - 10.0)
            }
        });
        let (branch_fate, branch_fate_confirmed) = node
            .branch_id
            .and_then(|branch_id| branch_fates.get(&branch_id).copied())
            .map_or(
                (Some(LineageBranchFateV1::Unknown), false),
                |(fate, confirmed)| (Some(fate), confirmed),
            );
        let branch_end = rendered_children == 0 && !has_more_children && !collapsed.contains(&id);
        node_layouts.push(LineageNodeLayout {
            cell_id: id,
            depth,
            x,
            y,
            radius: MAP_NODE_RADIUS,
            label_rect,
            branch_id: node.branch_id,
            branch_lane: node.branch_lane,
            parent_in_map: parent_of.get(&id).copied(),
            is_focus: focus_id == Some(id),
            is_path: path_cells.contains(&id),
            collapsed: collapsed.contains(&id),
            hidden_descendants: hidden_children,
            has_more_children,
            mutation,
            dead: node.status == LineageLifeStatusV1::Dead,
            death_tick: node.death_tick,
            branch_fate,
            branch_fate_confirmed,
            branch_end,
            mutation_point,
            transfer_target: transfer_targets.contains(&id),
            crossover_target: crossover_targets.contains(&id),
            unknown_source: unknown_sources.contains(&id),
        });
    }
    node_layouts.sort_by(|a, b| {
        a.depth
            .cmp(&b.depth)
            .then_with(|| a.y.total_cmp(&b.y))
            .then_with(|| a.cell_id.cmp(&b.cell_id))
    });

    // Include the generation strip above the top row in the world bounds.
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for node in &node_layouts {
        // Include the full visual decoration footprint: portrait radius,
        // A/B badges above the sides, death tick/labels below, mutation
        // marker on the edge, and extra bottom rows in the caption block.
        min_x = min_x
            .min(node.label_rect.x)
            .min(node.x - node.radius - 14.0);
        max_x = max_x
            .max(node.x + node.radius + 14.0)
            .max(node.label_rect.x + node.label_rect.w);
        min_y = min_y.min(node.y - MAP_LABEL_OFFSET_Y - MAP_HEADER_HEIGHT - MAP_FRAME_PADDING);
        max_y = max_y.max(node.label_rect.y + node.label_rect.h);
        if let Some((mx, my)) = node.mutation_point {
            min_x = min_x.min(mx - 12.0);
            max_x = max_x.max(mx + 12.0);
            min_y = min_y.min(my - 12.0);
            max_y = max_y.max(my + 12.0);
        }
    }
    if !min_x.is_finite() {
        min_x = 0.0;
        max_x = 1.0;
        min_y = 0.0;
        max_y = 1.0;
    }
    LineageLayout {
        nodes: node_layouts,
        edges,
        path_cells,
        path_edges,
        columns,
        min_x,
        max_x,
        min_y,
        max_y,
    }
}

fn self_relation_kind(relation: &LineageRelationV1) -> LineageRelationKindV1 {
    relation.kind
}

fn is_mutating_change(change: &LineageProgramChangeV1) -> bool {
    !change.unavailable
        && !matches!(
            change.kind,
            LineageProgramChangeKindV1::Identical | LineageProgramChangeKindV1::Unavailable
        )
}

fn find_free_y(column: &[f32], preferred_y: f32, desired_y: f32) -> f32 {
    let spacing = MAP_ROW_HEIGHT;
    let is_free = |y: f32| {
        y >= MAP_MARGIN_Y - 0.5
            && column
                .iter()
                .all(|existing| (existing - y).abs() >= spacing)
    };
    // Start with the desired tidy row then alternate around the preferred y.
    for (base_rank, base) in [(0, desired_y), (1, preferred_y)] {
        if is_free(base) {
            return base.max(MAP_MARGIN_Y);
        }
        for step in 1..=column.len() as i32 + 2 {
            for direction in [1.0f32, -1.0] {
                let candidate = base + direction * step as f32 * MAP_ROW_HEIGHT;
                if is_free(candidate) {
                    return candidate;
                }
            }
        }
        let _ = base_rank;
    }
    let max_existing = column
        .iter()
        .copied()
        .fold(MAP_MARGIN_Y - MAP_ROW_HEIGHT, f32::max);
    max_existing + MAP_ROW_HEIGHT
}

fn edge_curve(
    from_x: f32,
    from_y: f32,
    to_x: f32,
    to_y: f32,
    kind: LineageRelationKindV1,
    radius: f32,
) -> ((f32, f32), (f32, f32), (f32, f32)) {
    match kind {
        LineageRelationKindV1::Birth => {
            let start = (from_x + radius, from_y);
            let end = (to_x - radius, to_y);
            let mid_x = (start.0 + end.0) * 0.5;
            (start, end, (mid_x, start.1))
        }
        LineageRelationKindV1::CrossoverSource => {
            // Second genetic source: curve above/below the birth line without
            // adding a generation.
            let start = (from_x + radius * 0.7, from_y - radius * 0.7);
            let end = (to_x - radius * 0.7, to_y + radius * 0.7);
            let control = ((start.0 + end.0) * 0.5, (start.1 + end.1) * 0.5 - 42.0);
            (start, end, control)
        }
        LineageRelationKindV1::HorizontalTransfer => {
            let start = (from_x + radius * 0.7, from_y + radius * 0.7);
            let end = (to_x - radius * 0.7, to_y - radius * 0.7);
            let control = ((start.0 + end.0) * 0.5, (start.1 + end.1) * 0.5 + 44.0);
            (start, end, control)
        }
    }
}

// ---------------------------------------------------------------------------
// Localized labels and event descriptions
// ---------------------------------------------------------------------------

pub(crate) fn format_energy_u(raw: i32) -> String {
    let mut text = format_q16_16(i64::from(raw), 2);
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    text
}

pub(crate) fn localize_decimal(lang: Language, text: &str) -> String {
    if lang == Language::Ru {
        text.replace('.', ",")
    } else {
        text.to_owned()
    }
}

pub(crate) fn format_energy_u_lang(lang: Language, raw: i32) -> String {
    localize_decimal(lang, &format_energy_u(raw))
}

pub(crate) fn format_biomass_q(raw: i32) -> String {
    format_energy_u(raw)
}

pub(crate) fn format_biomass_q_lang(lang: Language, raw: i32) -> String {
    localize_decimal(lang, &format_biomass_q(raw))
}

pub(crate) fn format_units_q16_lang(lang: Language, raw: i32) -> String {
    localize_decimal(lang, &format_units_q16(raw))
}

/// Russian (and English) plural noun selection by exact count.
pub(crate) fn plural_form(lang: Language, value: u64, one: &str, few: &str, many: &str) -> String {
    if lang == Language::Ru {
        let n100 = value % 100;
        let n10 = value % 10;
        if (11..=14).contains(&n100) {
            many.to_owned()
        } else if n10 == 1 {
            one.to_owned()
        } else if (2..=4).contains(&n10) {
            few.to_owned()
        } else {
            many.to_owned()
        }
    } else if value == 1 {
        one.to_owned()
    } else {
        many.to_owned()
    }
}

pub(crate) fn format_count_precision(lang: Language, count: &LineageCountV1) -> String {
    match count.kind {
        LineageCountKindV1::Exact => count.value.to_string(),
        LineageCountKindV1::LowerBound => tr_fmt(
            lang,
            "lineage.count.lower_bound",
            &[&count.value.to_string()],
        ),
        LineageCountKindV1::Unknown => tr(lang, "lineage.count.unknown"),
    }
}

pub(crate) fn format_life_status(lang: Language, status: LineageLifeStatusV1) -> String {
    tr(
        lang,
        match status {
            LineageLifeStatusV1::Alive => "lineage.status.alive",
            LineageLifeStatusV1::Dead => "lineage.status.dead",
            LineageLifeStatusV1::Unknown => "lineage.status.unknown",
        },
    )
}

pub(crate) fn format_origin(lang: Language, origin: LineageOriginKindV1) -> String {
    tr(
        lang,
        match origin {
            LineageOriginKindV1::Founder => "lineage.origin.founder",
            LineageOriginKindV1::Injection => "lineage.origin.injection",
            LineageOriginKindV1::Division => "lineage.origin.division",
            LineageOriginKindV1::Unknown => "lineage.origin.unknown",
        },
    )
}

pub(crate) fn format_death_cause(lang: Language, cause: LineageDeathCauseV1) -> String {
    tr(
        lang,
        match cause {
            LineageDeathCauseV1::MaintenanceUnpaid => "lineage.death.maintenance_unpaid",
            LineageDeathCauseV1::MembraneRuptured => "lineage.death.membrane_ruptured",
            LineageDeathCauseV1::DamageLimitExceeded => "lineage.death.damage_limit",
            LineageDeathCauseV1::BiomassCollapsed => "lineage.death.biomass_collapsed",
            LineageDeathCauseV1::Environmental => "lineage.death.environmental",
            LineageDeathCauseV1::ToxinDamage => "lineage.death.toxin_damage",
            LineageDeathCauseV1::UserCommand => "lineage.death.user_command",
            LineageDeathCauseV1::Unknown => "lineage.death.unknown",
        },
    )
}

pub(crate) fn format_branch_fate(lang: Language, fate: LineageBranchFateV1) -> String {
    tr(
        lang,
        match fate {
            LineageBranchFateV1::Alive => "lineage.fate.alive",
            LineageBranchFateV1::Extinct => "lineage.fate.extinct",
            LineageBranchFateV1::Unknown => "lineage.fate.unknown",
        },
    )
}

pub(crate) fn format_relation_kind(lang: Language, kind: LineageRelationKindV1) -> String {
    tr(
        lang,
        match kind {
            LineageRelationKindV1::Birth => "lineage.relation.birth",
            LineageRelationKindV1::CrossoverSource => "lineage.relation.crossover",
            LineageRelationKindV1::HorizontalTransfer => "lineage.relation.transfer",
        },
    )
}

pub(crate) fn format_event_kind(lang: Language, kind: LineageEventKindV1) -> String {
    tr(
        lang,
        match kind {
            LineageEventKindV1::Founder => "lineage.event.founder",
            LineageEventKindV1::Injection => "lineage.event.injection",
            LineageEventKindV1::Birth => "lineage.event.birth",
            LineageEventKindV1::BirthUnchanged => "lineage.event.birth_unchanged",
            LineageEventKindV1::Mutation => "lineage.event.mutation",
            LineageEventKindV1::HorizontalTransfer => "lineage.event.transfer",
            LineageEventKindV1::Crossover => "lineage.event.crossover",
            LineageEventKindV1::Death => "lineage.event.death",
            LineageEventKindV1::ProgramReplacement => "lineage.event.program_replacement",
        },
    )
}

pub(crate) fn format_change_kind(lang: Language, kind: LineageProgramChangeKindV1) -> String {
    tr(
        lang,
        match kind {
            LineageProgramChangeKindV1::Identical => "lineage.change.identical",
            LineageProgramChangeKindV1::GeneAdded => "lineage.change.gene_added",
            LineageProgramChangeKindV1::GeneRemoved => "lineage.change.gene_removed",
            LineageProgramChangeKindV1::GeneModified => "lineage.change.gene_modified",
            LineageProgramChangeKindV1::PromoterChanged => "lineage.change.promoter_changed",
            LineageProgramChangeKindV1::PriorityChanged => "lineage.change.priority_changed",
            LineageProgramChangeKindV1::ExpressionCostChanged => "lineage.change.cost_changed",
            LineageProgramChangeKindV1::InstructionChanged => "lineage.change.instruction_changed",
            LineageProgramChangeKindV1::ConstantChanged => "lineage.change.constant_changed",
            LineageProgramChangeKindV1::NoncodingChanged => "lineage.change.noncoding_changed",
            LineageProgramChangeKindV1::MutatorChanged => "lineage.change.mutator_changed",
            LineageProgramChangeKindV1::Multiple => "lineage.change.multiple",
            LineageProgramChangeKindV1::Unavailable => "lineage.change.unavailable",
        },
    )
}

pub(crate) fn format_gene_diff_kind(lang: Language, kind: LineageGeneDiffKindV1) -> String {
    tr(
        lang,
        match kind {
            LineageGeneDiffKindV1::Identical => "lineage.gene.identical",
            LineageGeneDiffKindV1::Added => "lineage.gene.added",
            LineageGeneDiffKindV1::Removed => "lineage.gene.removed",
            LineageGeneDiffKindV1::Modified => "lineage.gene.modified",
        },
    )
}

pub(crate) fn format_word_diff_kind(lang: Language, kind: LineageWordDiffKindV1) -> String {
    tr(
        lang,
        match kind {
            LineageWordDiffKindV1::Replaced => "lineage.word.replaced",
            LineageWordDiffKindV1::Inserted => "lineage.word.inserted",
            LineageWordDiffKindV1::Removed => "lineage.word.removed",
        },
    )
}

pub(crate) fn format_constant_diff_kind(lang: Language, kind: LineageConstantDiffKindV1) -> String {
    tr(
        lang,
        match kind {
            LineageConstantDiffKindV1::Changed => "lineage.constant.changed",
            LineageConstantDiffKindV1::Inserted => "lineage.constant.inserted",
            LineageConstantDiffKindV1::Removed => "lineage.constant.removed",
        },
    )
}

pub(crate) fn format_alignment_basis(lang: Language, basis: LineageAlignmentBasisV1) -> String {
    tr(
        lang,
        match basis {
            LineageAlignmentBasisV1::AssumedByPosition => "lineage.alignment.assumed",
            LineageAlignmentBasisV1::ConfirmedByProvenance => "lineage.alignment.confirmed",
        },
    )
}

pub(crate) fn format_promoter_logic(lang: Language, logic: LineagePromoterLogicV1) -> String {
    tr(
        lang,
        match logic {
            LineagePromoterLogicV1::All => "lineage.logic.all",
            LineagePromoterLogicV1::Any => "lineage.logic.any",
        },
    )
}

pub(crate) fn compare_op_symbol(
    op: vitagene_protocol::sim_v2_queries::LineageCompareOpV1,
) -> &'static str {
    use vitagene_protocol::sim_v2_queries::LineageCompareOpV1 as Op;
    match op {
        Op::Lt => "<",
        Op::Le => "≤",
        Op::Gt => ">",
        Op::Ge => "≥",
        Op::Eq => "=",
        Op::Ne => "≠",
    }
}

pub(crate) fn format_outcome(lang: Language, outcome: LineagePromoterOutcomeV1) -> String {
    tr(
        lang,
        match outcome {
            LineagePromoterOutcomeV1::Satisfied => "lineage.promoter.satisfied",
            LineagePromoterOutcomeV1::Unsatisfied => "lineage.promoter.unsatisfied",
            LineagePromoterOutcomeV1::Unavailable => "lineage.promoter.unavailable",
        },
    )
}

pub(crate) fn format_truth(lang: Language, truth: LineageTruthV1) -> String {
    tr(
        lang,
        match truth {
            LineageTruthV1::True => "lineage.truth.true",
            LineageTruthV1::False => "lineage.truth.false",
            LineageTruthV1::Unknown => "lineage.truth.unknown",
        },
    )
}

pub(crate) fn format_input_origin(lang: Language, origin: LineageInputOriginV1) -> String {
    tr(
        lang,
        match origin {
            LineageInputOriginV1::PlayerOverride => "lineage.origin.input.player",
            LineageInputOriginV1::Snapshot => "lineage.origin.input.snapshot",
            LineageInputOriginV1::Missing => "lineage.origin.input.missing",
        },
    )
}

pub(crate) fn channel_name(index: u8) -> String {
    vitagene_genome::Channel::from_u8(index)
        .map(|channel| channel.name().to_owned())
        .unwrap_or_else(|| format!("CH{index}"))
}

pub(crate) fn condition_source_label(condition: &LineagePromoterConditionV1) -> String {
    match condition.source_kind {
        LineageConditionSourceKindV1::Channel => channel_name(condition.source_index),
        LineageConditionSourceKindV1::GeneActive => {
            format!("GENE_ACTIVE#{}", condition.source_index)
        }
    }
}

pub(crate) fn format_promoter_value(
    lang: Language,
    kind: LineageConditionSourceKindV1,
    index: u8,
    raw: i32,
) -> String {
    use vitagene_genome::Channel;
    if kind == LineageConditionSourceKindV1::GeneActive {
        return format_truth_value(raw);
    }
    let value = format_units_q16_lang(lang, raw);
    match Channel::from_u8(index) {
        Some(Channel::Energy) => tr_fmt(lang, "lineage.unit.energy", &[&value]),
        Some(Channel::Biomass | Channel::Nutrients | Channel::Toxins | Channel::Waste) => {
            tr_fmt(lang, "lineage.unit.biomass", &[&value])
        }
        Some(Channel::Age) => {
            let unit = plural_form(
                lang,
                u64::from(raw.unsigned_abs()) / LINEAGE_Q16_ONE as u64,
                &tr(lang, "lineage.promoter.age_one"),
                &tr(lang, "lineage.promoter.age_few"),
                &tr(lang, "lineage.promoter.age_many"),
            );
            format!("{value} {unit}")
        }
        _ => value,
    }
}

pub(crate) fn format_condition(lang: Language, condition: &LineagePromoterConditionV1) -> String {
    match condition.source_kind {
        LineageConditionSourceKindV1::Channel => {
            format!(
                "{} {} {}",
                channel_name(condition.source_index),
                compare_op_symbol(condition.op),
                format_promoter_value(
                    lang,
                    condition.source_kind,
                    condition.source_index,
                    condition.threshold_q16_16
                )
            )
        }
        LineageConditionSourceKindV1::GeneActive => format!(
            "{} {} {}",
            tr_fmt(
                lang,
                "lineage.promoter.gene_active",
                &[&condition.source_index.to_string()]
            ),
            compare_op_symbol(condition.op),
            format_truth_value(condition.threshold_q16_16)
        ),
    }
}

fn format_truth_value(raw: i32) -> String {
    if raw == 0 {
        "0".to_owned()
    } else {
        "1".to_owned()
    }
}

pub(crate) fn format_units_q16(raw: i32) -> String {
    format_energy_u(raw)
}

pub(crate) fn reason_label(lang: Language, reason: LineageUnavailableReasonV1) -> String {
    tr(lang, reason_key(reason))
}

trait ReasonKey {
    fn reason_key(&self) -> &'static str;
}

impl ReasonKey for LineageUnavailableReasonV1 {
    fn reason_key(&self) -> &'static str {
        match self {
            LineageUnavailableReasonV1::ArchiveEvicted => "lineage.reason.archive_evicted",
            LineageUnavailableReasonV1::ObservationStartedLater => {
                "lineage.reason.observation_started_later"
            }
            LineageUnavailableReasonV1::MissingParentRecord => {
                "lineage.reason.missing_parent_record"
            }
            LineageUnavailableReasonV1::MissingGenome => "lineage.reason.missing_genome",
            LineageUnavailableReasonV1::UnsupportedGenome => "lineage.reason.unsupported_genome",
            LineageUnavailableReasonV1::MissingEventHistory => {
                "lineage.reason.missing_event_history"
            }
            LineageUnavailableReasonV1::MissingEnergyHistory => {
                "lineage.reason.missing_energy_history"
            }
            LineageUnavailableReasonV1::EnergyHistoryEvicted => {
                "lineage.reason.energy_history_evicted"
            }
            LineageUnavailableReasonV1::WorkLimitReached => "lineage.reason.work_limit",
            LineageUnavailableReasonV1::MissingChannelInput => {
                "lineage.reason.missing_channel_input"
            }
            LineageUnavailableReasonV1::MissingGeneActivity => {
                "lineage.reason.missing_gene_activity"
            }
            LineageUnavailableReasonV1::GeneNotFound => "lineage.reason.gene_not_found",
            LineageUnavailableReasonV1::NoHistory => "lineage.reason.no_history",
            LineageUnavailableReasonV1::NeedMoreData => "lineage.reason.need_more_data",
            LineageUnavailableReasonV1::WorldChanged => "lineage.reason.world_changed",
            LineageUnavailableReasonV1::CellNotFound => "lineage.reason.cell_not_found",
            LineageUnavailableReasonV1::InvalidCursor => "lineage.reason.invalid_cursor",
            LineageUnavailableReasonV1::GenomeUndecodable => "lineage.reason.genome_undecodable",
            LineageUnavailableReasonV1::ConfirmationsIncomplete => {
                "lineage.reason.confirmations_incomplete"
            }
            LineageUnavailableReasonV1::MultipleCandidates => "lineage.reason.multiple_candidates",
            LineageUnavailableReasonV1::DonorCellUnknown => "lineage.reason.donor_cell_unknown",
            LineageUnavailableReasonV1::MissingGenomeAtBirth => {
                "lineage.reason.missing_genome_at_birth"
            }
            LineageUnavailableReasonV1::MissingParentGenome => {
                "lineage.reason.missing_parent_genome"
            }
            LineageUnavailableReasonV1::NoEnergySeries => "lineage.reason.no_energy_series",
        }
    }
}

pub(crate) fn reason_key(reason: LineageUnavailableReasonV1) -> &'static str {
    reason.reason_key()
}

pub(crate) fn compare_blocker_label(lang: Language, blocker: &LineageCompareBlocker) -> String {
    match blocker {
        LineageCompareBlocker::FounderBaseGenome => tr(lang, "lineage.compare.blocker.founder"),
        LineageCompareBlocker::MissingParentGenome => {
            tr(lang, "lineage.compare.blocker.missing_parent_genome")
        }
        LineageCompareBlocker::MissingPassportGenome => {
            tr(lang, "lineage.compare.blocker.missing_passport_genome")
        }
        LineageCompareBlocker::MissingGenome { cell_id } => tr_fmt(
            lang,
            "lineage.compare.blocker.missing_cell_genome",
            &[&cell_id.to_string()],
        ),
        LineageCompareBlocker::MissingAnchors => {
            tr(lang, "lineage.compare.blocker.missing_anchors")
        }
        LineageCompareBlocker::NoSnapshot => tr(lang, "lineage.compare.blocker.no_snapshot"),
    }
}

pub(crate) fn promoter_blocker_label(lang: Language, blocker: &LineagePromoterBlocker) -> String {
    match blocker {
        LineagePromoterBlocker::NeedComparison => tr(lang, "lineage.promoter.blocker.need_compare"),
        LineagePromoterBlocker::NeedMoreData => tr(lang, "lineage.promoter.blocker.need_more"),
        LineagePromoterBlocker::GeneNotFound => tr(lang, "lineage.promoter.blocker.gene_not_found"),
        LineagePromoterBlocker::NoPromoter { side } => tr_fmt(
            lang,
            "lineage.promoter.blocker.no_promoter",
            &[side_label(lang, *side).as_str()],
        ),
        LineagePromoterBlocker::MissingGenome { side } => tr_fmt(
            lang,
            "lineage.promoter.blocker.missing_genome",
            &[side_label(lang, *side).as_str()],
        ),
    }
}

pub(crate) fn side_label(lang: Language, side: LineageGenomeSideV1) -> String {
    match side {
        LineageGenomeSideV1::Left => tr(lang, "lineage.side.a"),
        LineageGenomeSideV1::Right => tr(lang, "lineage.side.b"),
    }
}

/// Concise localized summary of one structured program change.
pub(crate) fn describe_program_change(lang: Language, change: &LineageProgramChangeV1) -> String {
    if change.unavailable {
        return tr(lang, "lineage.change.unavailable");
    }
    let gene = change
        .gene_name
        .as_deref()
        .map(sanitize_display)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| {
            change
                .gene_index
                .map(|index| format!("G{index}"))
                .unwrap_or_else(|| tr(lang, "lineage.gene.unnamed"))
        });
    match change.kind {
        LineageProgramChangeKindV1::Identical => tr(lang, "lineage.change.identical"),
        LineageProgramChangeKindV1::GeneAdded => {
            tr_fmt(lang, "lineage.change.gene_added_named", &[&gene])
        }
        LineageProgramChangeKindV1::GeneRemoved => {
            tr_fmt(lang, "lineage.change.gene_removed_named", &[&gene])
        }
        LineageProgramChangeKindV1::GeneModified => {
            tr_fmt(lang, "lineage.change.gene_modified_named", &[&gene])
        }
        LineageProgramChangeKindV1::PromoterChanged => {
            if let (Some(before), Some(after)) = (
                change.energy_threshold_before_q16_16,
                change.energy_threshold_after_q16_16,
            ) {
                tr_fmt(
                    lang,
                    "lineage.change.threshold",
                    &[
                        &format_units_q16_lang(lang, before),
                        &format_units_q16_lang(lang, after),
                    ],
                )
            } else {
                tr_fmt(lang, "lineage.change.promoter_named", &[&gene])
            }
        }
        LineageProgramChangeKindV1::PriorityChanged => {
            tr_fmt(lang, "lineage.change.priority_named", &[&gene])
        }
        LineageProgramChangeKindV1::ExpressionCostChanged => {
            tr_fmt(lang, "lineage.change.cost_named", &[&gene])
        }
        LineageProgramChangeKindV1::InstructionChanged => {
            if change.instruction_changes == 1 {
                tr_fmt(lang, "lineage.change.instruction_replaced_named", &[&gene])
            } else {
                tr_fmt(lang, "lineage.change.instructions_changed_named", &[&gene])
            }
        }
        LineageProgramChangeKindV1::ConstantChanged => tr_fmt(
            lang,
            "lineage.change.constant_named",
            &[&gene, &change.constant_changes.to_string()],
        ),
        LineageProgramChangeKindV1::NoncodingChanged => {
            tr(lang, "lineage.change.noncoding_changed")
        }
        LineageProgramChangeKindV1::MutatorChanged => tr(lang, "lineage.change.mutator_changed"),
        LineageProgramChangeKindV1::Multiple => {
            if change.genes_added > 0 && change.genes_removed == 0 && change.genes_modified == 0 {
                tr_fmt(lang, "lineage.change.gene_added_named", &[&gene])
            } else if change.genes_removed > 0
                && change.genes_added == 0
                && change.genes_modified == 0
            {
                tr_fmt(lang, "lineage.change.gene_removed_named", &[&gene])
            } else if change.promoter_changes > 0
                && let (Some(before), Some(after)) = (
                    change.energy_threshold_before_q16_16,
                    change.energy_threshold_after_q16_16,
                )
            {
                tr_fmt(
                    lang,
                    "lineage.change.threshold",
                    &[
                        &format_units_q16_lang(lang, before),
                        &format_units_q16_lang(lang, after),
                    ],
                )
            } else {
                tr_fmt(lang, "lineage.change.multiple_gene", &[&gene])
            }
        }
        LineageProgramChangeKindV1::Unavailable => tr(lang, "lineage.change.unavailable"),
    }
}

pub(crate) fn describe_event_title(lang: Language, event: &LineageJournalEventV1) -> String {
    let change = event.change.as_ref();
    let related = event
        .related_cell_id
        .map(|id| id.to_string())
        .unwrap_or_else(|| tr(lang, "lineage.unknown"));
    match event.kind {
        LineageEventKindV1::Founder => tr(lang, "lineage.event.founder"),
        LineageEventKindV1::Injection => tr(lang, "lineage.event.injection"),
        LineageEventKindV1::Birth => {
            if let Some(change) = change
                && !matches!(
                    change.kind,
                    LineageProgramChangeKindV1::Identical | LineageProgramChangeKindV1::Unavailable
                )
            {
                describe_program_change(lang, change)
            } else {
                tr_fmt(lang, "lineage.event.birth_from", &[&related])
            }
        }
        LineageEventKindV1::BirthUnchanged => tr(lang, "lineage.event.birth_unchanged"),
        LineageEventKindV1::Mutation => match change {
            Some(change) if !change.unavailable => describe_program_change(lang, change),
            _ => tr(lang, "lineage.event.mutation"),
        },
        LineageEventKindV1::HorizontalTransfer => {
            if event.related_cell_id.is_some() {
                tr_fmt(lang, "lineage.event.transfer_from", &[&related])
            } else {
                tr(lang, "lineage.event.transfer_unknown")
            }
        }
        LineageEventKindV1::Crossover => tr_fmt(lang, "lineage.event.crossover_from", &[&related]),
        LineageEventKindV1::Death => tr(lang, "lineage.event.death"),
        LineageEventKindV1::ProgramReplacement => match change {
            Some(change) => tr_fmt(
                lang,
                "lineage.event.program_replacement_detail",
                &[&describe_program_change(lang, change)],
            ),
            None => tr(lang, "lineage.event.program_replacement"),
        },
    }
}

pub(crate) fn describe_event_detail(lang: Language, event: &LineageJournalEventV1) -> String {
    let mut parts = Vec::new();
    match event.kind {
        LineageEventKindV1::BirthUnchanged => {
            if let Some(parent) = event.related_cell_id {
                parts.push(tr_fmt(
                    lang,
                    "lineage.event.detail.parent",
                    &[&parent.to_string()],
                ));
            }
        }
        LineageEventKindV1::Birth => {
            let mutating = event.change.as_ref().is_some_and(|change| {
                !matches!(
                    change.kind,
                    LineageProgramChangeKindV1::Identical | LineageProgramChangeKindV1::Unavailable
                )
            });
            if mutating && let Some(parent) = event.related_cell_id {
                parts.push(tr_fmt(
                    lang,
                    "lineage.event.detail.parent",
                    &[&parent.to_string()],
                ));
            }
            if let Some(change) = &event.change
                && mutating
            {
                parts.push(describe_program_change(lang, change));
            }
        }
        LineageEventKindV1::HorizontalTransfer => {
            if let Some(genome) = &event.donor_genome {
                parts.push(tr_fmt(
                    lang,
                    "lineage.event.detail.donor_genome",
                    &[&short_genome(genome)],
                ));
            }
            if event.related_cell_id.is_none() {
                parts.push(tr(lang, "lineage.reason.donor_cell_unknown"));
            }
        }
        LineageEventKindV1::Crossover => {
            if let Some(genome) = &event.donor_genome {
                parts.push(tr_fmt(
                    lang,
                    "lineage.event.detail.second_source",
                    &[&short_genome(genome)],
                ));
            }
        }
        LineageEventKindV1::Mutation => {
            if let Some(change) = &event.change
                && change.kind == LineageProgramChangeKindV1::Multiple
            {
                parts.push(describe_program_change(lang, change));
            }
        }
        _ => {}
    }
    if !event.gaps.is_empty() {
        let reasons: Vec<String> = event
            .gaps
            .iter()
            .map(|reason| reason_label(lang, *reason))
            .collect();
        parts.push(reasons.join(" · "));
    }
    parts.join(" · ")
}

pub(crate) fn short_genome(genome: &GenomeRefV1) -> String {
    let hex = genome.digest.to_hex();
    let short: String = hex.chars().take(12).collect();
    format!("v{} · {short}…", genome.isa_version)
}

pub(crate) fn summarize_journal_event(lang: Language, event: &LineageJournalEventV1) -> String {
    let title = describe_event_title(lang, event);
    let detail = describe_event_detail(lang, event);
    if detail.is_empty() {
        title
    } else {
        format!("{title} · {detail}")
    }
}

/// Localized one-sentence explanation for a genome comparison summary/gene.
pub(crate) fn explain_gene_difference(
    lang: Language,
    comparison: &LineageGenomeComparisonViewV1,
    selected_gene: Option<u16>,
    snapshot_energy_q16_16: Option<i32>,
) -> String {
    if !comparison.available {
        return tr(lang, "lineage.compare.unavailable");
    }
    let Some(gene) = selected_gene
        .and_then(|index| comparison.genes.iter().find(|gene| gene.index == index))
        .or_else(|| comparison.genes.first())
    else {
        return tr(lang, "lineage.compare.no_genes");
    };
    let name = gene
        .name_right
        .as_deref()
        .or(gene.name_left.as_deref())
        .map(sanitize_display)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("G{}", gene.index));
    if gene.promoter_changed
        && let (Some(left), Some(right)) = (&gene.promoter_left, &gene.promoter_right)
    {
        let threshold = |promoter: &LineagePromoterV1| {
            promoter
                .conditions
                .iter()
                .find(|condition| {
                    condition.source_kind == LineageConditionSourceKindV1::Channel
                        && condition.source_index == 1
                })
                .map(|condition| condition.threshold_q16_16)
        };
        if let (Some(before), Some(after)) = (threshold(left), threshold(right)) {
            if let Some(energy) = snapshot_energy_q16_16 {
                let left_met = compare_threshold(energy, left, before);
                let right_met = compare_threshold(energy, right, after);
                if !left_met && right_met && before > after {
                    let shortfall = before.saturating_sub(energy);
                    return tr_fmt(
                        lang,
                        "lineage.explain.promoter_now_on",
                        &[
                            &format_units_q16_lang(lang, energy),
                            &name,
                            &format_units_q16_lang(lang, before),
                            &format_units_q16_lang(lang, shortfall),
                        ],
                    );
                }
                return tr_fmt(
                    lang,
                    "lineage.explain.promoter_status",
                    &[
                        &name,
                        &format_units_q16_lang(lang, before),
                        &format_units_q16_lang(lang, after),
                        &format_units_q16_lang(lang, energy),
                        &tr(
                            lang,
                            if left_met {
                                "lineage.promoter.satisfied"
                            } else {
                                "lineage.promoter.unsatisfied"
                            },
                        ),
                        &tr(
                            lang,
                            if right_met {
                                "lineage.promoter.satisfied"
                            } else {
                                "lineage.promoter.unsatisfied"
                            },
                        ),
                    ],
                );
            }
            return tr_fmt(
                lang,
                "lineage.explain.promoter_threshold",
                &[
                    &name,
                    &format_units_q16_lang(lang, before),
                    &format_units_q16_lang(lang, after),
                ],
            );
        }
        return tr_fmt(lang, "lineage.explain.promoter_named", &[&name]);
    }
    if gene.kind == LineageGeneDiffKindV1::Identical
        && !gene.promoter_changed
        && !gene.name_changed
        && !gene.priority_changed
        && !gene.expression_cost_changed
        && gene.instruction_diff_count == 0
    {
        return tr_fmt(lang, "lineage.explain.identical_gene", &[&name]);
    }
    if gene.instruction_diff_count > 0 {
        return tr_fmt(
            lang,
            "lineage.explain.instructions",
            &[&name, &gene.instruction_diff_count.to_string()],
        );
    }
    tr_fmt(
        lang,
        "lineage.explain.changed_gene",
        &[&name, &format_gene_diff_kind(lang, gene.kind)],
    )
}

fn compare_threshold(energy: i32, promoter: &LineagePromoterV1, threshold: i32) -> bool {
    let condition = promoter.conditions.iter().find(|condition| {
        condition.source_kind == LineageConditionSourceKindV1::Channel
            && condition.source_index == 1
    });
    let Some(condition) = condition else {
        return false;
    };
    use vitagene_protocol::sim_v2_queries::LineageCompareOpV1 as Op;
    match condition.op {
        Op::Lt => energy < threshold,
        Op::Le => energy <= threshold,
        Op::Gt => energy > threshold,
        Op::Ge => energy >= threshold,
        Op::Eq => energy == threshold,
        Op::Ne => energy != threshold,
    }
}

pub(crate) fn gene_row_changed(gene: &LineageGeneComparisonV1) -> bool {
    gene.kind != LineageGeneDiffKindV1::Identical
        || gene.promoter_changed
        || gene.name_changed
        || gene.priority_changed
        || gene.expression_cost_changed
        || gene.instruction_diff_count > 0
}

pub(crate) fn comparison_summary_line(
    lang: Language,
    view: &LineageGenomeComparisonViewV1,
) -> String {
    if !view.available {
        return tr(lang, "lineage.compare.unavailable");
    }
    if view.summary.identical {
        return tr(lang, "lineage.compare.identical");
    }
    let total = view.genes.len() as u32;
    let changed_from_rows = view
        .genes
        .iter()
        .filter(|gene| gene_row_changed(gene))
        .count() as u32;
    let changed = if !view.genes.is_empty() {
        changed_from_rows
    } else {
        view.summary
            .genes_added
            .saturating_add(view.summary.genes_removed)
            .saturating_add(view.summary.genes_modified)
            .max(view.summary.gene_diffs)
    };
    let key = if changed == 1 {
        "lineage.compare.genes_differ_one"
    } else {
        "lineage.compare.genes_differ_many"
    };
    tr_fmt(lang, key, &[&changed.to_string(), &total.to_string()])
}

pub(crate) fn comparison_summary_details(
    lang: Language,
    summary: &LineageGenomeChangeSummaryV1,
) -> Vec<String> {
    let mut parts = Vec::new();
    if summary.genes_added > 0 {
        parts.push(tr_fmt(
            lang,
            "lineage.compare.summary.added",
            &[&summary.genes_added.to_string()],
        ));
    }
    if summary.genes_removed > 0 {
        parts.push(tr_fmt(
            lang,
            "lineage.compare.summary.removed",
            &[&summary.genes_removed.to_string()],
        ));
    }
    if summary.genes_modified > 0 {
        parts.push(tr_fmt(
            lang,
            "lineage.compare.summary.modified",
            &[&summary.genes_modified.to_string()],
        ));
    }
    if summary.promoter_changes > 0 {
        parts.push(tr_fmt(
            lang,
            "lineage.compare.summary.promoter",
            &[&summary.promoter_changes.to_string()],
        ));
    }
    if summary.instruction_diffs > 0 {
        parts.push(tr_fmt(
            lang,
            "lineage.compare.summary.instructions",
            &[&summary.instruction_diffs.to_string()],
        ));
    }
    if summary.constant_diffs > 0 {
        parts.push(tr_fmt(
            lang,
            "lineage.compare.summary.constants",
            &[&summary.constant_diffs.to_string()],
        ));
    }
    if summary.noncoding_changed {
        parts.push(tr(lang, "lineage.compare.summary.noncoding"));
    }
    if summary.mutator_changed {
        parts.push(tr(lang, "lineage.compare.summary.mutator"));
    }
    parts
}

pub(crate) fn count_summary_line(lang: Language, count: &LineageCountV1) -> String {
    format_count_precision(lang, count)
}

pub(crate) fn branch_summary(lang: Language, branches: &[LineageBranchV1]) -> String {
    let living = branches
        .iter()
        .filter(|branch| branch.fate == LineageBranchFateV1::Alive)
        .count() as u64;
    let extinct = branches
        .iter()
        .filter(|branch| branch.fate == LineageBranchFateV1::Extinct && branch.fate_confirmed)
        .count() as u64;
    let unknown = branches
        .iter()
        .filter(|branch| branch.fate == LineageBranchFateV1::Unknown || !branch.fate_confirmed)
        .count() as u64;
    let total = branches.len() as u64;
    let branch_word = plural_form(
        lang,
        total,
        &tr(lang, "lineage.plural.branch.one"),
        &tr(lang, "lineage.plural.branch.few"),
        &tr(lang, "lineage.plural.branch.many"),
    );
    let living_word = plural_form(
        lang,
        living,
        &tr(lang, "lineage.plural.living.one"),
        &tr(lang, "lineage.plural.living.few"),
        &tr(lang, "lineage.plural.living.many"),
    );
    let extinct_word = plural_form(
        lang,
        extinct,
        &tr(lang, "lineage.plural.extinct.one"),
        &tr(lang, "lineage.plural.extinct.few"),
        &tr(lang, "lineage.plural.extinct.many"),
    );
    tr_fmt(
        lang,
        "lineage.branch.summary",
        &[
            &total.to_string(),
            branch_word.as_str(),
            &living.to_string(),
            living_word.as_str(),
            &extinct.to_string(),
            extinct_word.as_str(),
            &unknown.to_string(),
        ],
    )
}

/// Header family summary with correct plural forms in RU and EN.
pub(crate) fn family_summary(
    lang: Language,
    known_cells: u64,
    branches: u64,
    extinct: u64,
) -> String {
    let cell_word = plural_form(
        lang,
        known_cells,
        &tr(lang, "lineage.plural.cell.one"),
        &tr(lang, "lineage.plural.cell.few"),
        &tr(lang, "lineage.plural.cell.many"),
    );
    let branch_word = plural_form(
        lang,
        branches,
        &tr(lang, "lineage.plural.branch.one"),
        &tr(lang, "lineage.plural.branch.few"),
        &tr(lang, "lineage.plural.branch.many"),
    );
    tr_fmt(
        lang,
        "lineage.summary",
        &[
            &known_cells.to_string(),
            cell_word.as_str(),
            &branches.to_string(),
            branch_word.as_str(),
            &extinct.to_string(),
        ],
    )
}

/// "Дети · 3, жив 1" / "Все потомки · 7, живы 4" preserving count precision.
pub(crate) fn paired_count_summary(
    lang: Language,
    total: &LineageCountV1,
    living: &LineageCountV1,
    children: bool,
) -> String {
    let label = if children {
        "lineage.passport.children"
    } else {
        "lineage.passport.all_descendants"
    };
    format!(
        "{} · {}",
        tr(lang, label),
        paired_count_value(lang, total, living)
    )
}

pub(crate) fn paired_count_value(
    lang: Language,
    total: &LineageCountV1,
    living: &LineageCountV1,
) -> String {
    let total_text = format_count_precision(lang, total);
    if total.kind == LineageCountKindV1::Exact && total.value == 0 {
        return total_text;
    }
    if living.kind == LineageCountKindV1::Unknown {
        return tr_fmt(lang, "lineage.passport.count_unknown", &[&total_text]);
    }
    let living_text = format_count_precision(lang, living);
    let form = if living.kind == LineageCountKindV1::LowerBound {
        "many".to_owned()
    } else {
        plural_form(lang, living.value, "one", "few", "many")
    };
    tr_fmt(
        lang,
        &format!("lineage.passport.count_{form}"),
        &[&total_text, &living_text],
    )
}

/// Plain-language mutation essence: one-command replacement sentence.
pub(crate) fn instruction_opcode(text: &str) -> String {
    text.split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .to_ascii_uppercase()
}

pub(crate) fn opcode_description(lang: Language, opcode: &str) -> String {
    let key = match opcode {
        "CONVERT" => Some("lineage.opcode.convert"),
        "CMP" => Some("lineage.opcode.cmp"),
        "MOVE" => Some("lineage.opcode.move"),
        "ADD" => Some("lineage.opcode.add"),
        "SUB" => Some("lineage.opcode.sub"),
        "MUL" => Some("lineage.opcode.mul"),
        "DIV" => Some("lineage.opcode.div"),
        "LOAD" => Some("lineage.opcode.load"),
        "STORE" => Some("lineage.opcode.store"),
        "JUMP" => Some("lineage.opcode.jump"),
        "CALL" => Some("lineage.opcode.call"),
        "RET" => Some("lineage.opcode.ret"),
        "DIVIDE" => Some("lineage.opcode.divide"),
        "SENSE" => Some("lineage.opcode.sense"),
        _ => None,
    };
    match key {
        Some(key) => tr(lang, key),
        None => tr_fmt(lang, "lineage.opcode.generic", &[opcode]),
    }
}

pub(crate) fn gene_instruction_diffs(
    view: &LineageGenomeComparisonViewV1,
    gene_index: u16,
) -> Vec<&LineageInstructionDiffV1> {
    view.instructions
        .iter()
        .filter(|row| row.gene_index == gene_index)
        .collect()
}

pub(crate) fn gene_replacement_ops(
    view: &LineageGenomeComparisonViewV1,
    gene_index: u16,
) -> Option<(String, String)> {
    let rows = gene_instruction_diffs(view, gene_index);
    let reached = rows.iter().find(|row| {
        matches!(
            row.kind,
            LineageWordDiffKindV1::Replaced
                | LineageWordDiffKindV1::Inserted
                | LineageWordDiffKindV1::Removed
        )
    })?;
    let left = reached
        .left_text
        .as_deref()
        .map(instruction_opcode)
        .filter(|op| !op.is_empty());
    let right = reached
        .right_text
        .as_deref()
        .map(instruction_opcode)
        .filter(|op| !op.is_empty());
    match (left, right) {
        (Some(l), Some(r)) => Some((l, r)),
        _ => None,
    }
}

/// Explanation of what actually changed in a gene, without causal claims.
pub(crate) fn explain_mutation_essence(
    lang: Language,
    view: &LineageGenomeComparisonViewV1,
    gene_index: Option<u16>,
    snapshot_energy_q16_16: Option<i32>,
) -> String {
    if !view.available {
        return tr(lang, "lineage.compare.unavailable");
    }
    let Some(gene) = gene_index
        .and_then(|index| view.genes.iter().find(|gene| gene.index == index))
        .or_else(|| view.genes.first())
    else {
        return tr(lang, "lineage.compare.no_genes");
    };
    let name = gene
        .name_right
        .as_deref()
        .or(gene.name_left.as_deref())
        .unwrap_or("?");
    let rows = gene_instruction_diffs(view, gene.index);
    if rows.len() == 1 && gene.instruction_diff_count == 1 {
        let row = rows[0];
        if row.kind == LineageWordDiffKindV1::Replaced
            && let (Some(left), Some(right)) = (row.left_text.as_deref(), row.right_text.as_deref())
        {
            let old_op = instruction_opcode(left);
            let new_op = instruction_opcode(right);
            let condition = if gene.promoter_changed {
                tr(lang, "lineage.mutation.condition_changed")
            } else {
                tr(lang, "lineage.mutation.condition_same")
            };
            if old_op == new_op {
                return tr_fmt(lang, "lineage.mutation.operands", &[&old_op, &condition]);
            }
            return tr_fmt(
                lang,
                "lineage.mutation.one_replaced",
                &[
                    &opcode_description(lang, &old_op),
                    &opcode_description(lang, &new_op),
                    &condition,
                ],
            );
        }
    }
    if !rows.is_empty() {
        let condition = if gene.promoter_changed {
            tr(lang, "lineage.mutation.condition_changed")
        } else {
            tr(lang, "lineage.mutation.condition_same")
        };
        return tr_fmt(
            lang,
            "lineage.mutation.many_instructions",
            &[&gene.instruction_diff_count.to_string(), name, &condition],
        );
    }
    if gene.kind == LineageGeneDiffKindV1::Identical
        && !gene.promoter_changed
        && !gene.name_changed
        && !gene.priority_changed
        && !gene.expression_cost_changed
        && gene.instruction_diff_count == 0
    {
        return tr_fmt(lang, "lineage.explain.identical_gene", &[name]);
    }
    explain_gene_difference(lang, view, Some(gene.index), snapshot_energy_q16_16)
}
