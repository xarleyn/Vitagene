//! Desktop Timeline / Analytics / Milestones / Event Log state and view models
//! (VIT-69).
//!
//! Pure, deterministic UI state over the protocol v2.1 read-only query DTOs
//! (VIT-54 codec, VIT-81 host execution). Nothing here talks to the simulation
//! directly: correlated requests are issued through `SimBridge` and typed
//! replies are fed back into these handlers. Every displayed metric carries
//! explicit units, window, source query, aggregation and gap metadata; `None`
//! values are shown as absent, never as zero or fabricated numbers.

use std::collections::BTreeSet;

use vitagene_protocol::sim::{
    CheckpointSummaryV1, SimErrorCode, SimErrorV1, SimState, SnapshotRefV1,
};
use vitagene_protocol::sim_v2_queries::{
    AnalyticsSampleV1, AnalyticsViewV1, BranchesViewV1, DetectorStateV1, LineageEventPayloadV1,
    LineageNodeV1, MilestoneEventV1, MilestoneMetricsV1, MilestoneReasonV1, SimV2LineageEventKind,
    SimV2MilestoneCategory, WorldMetadataViewV1,
};
use vitagene_protocol::{BranchId, WorldId};

use crate::i18n::{Language, sanitize_display, tr};
use crate::sim_bridge::{CheckpointSupport, V2BridgeError, V2BridgeResult};

/// Page size requested for paged Timeline queries (milestones / lineage).
pub const TIMELINE_PAGE_LIMIT: u32 = 256;
/// Page size requested for `GetBranches` (protocol max 1024 branches).
pub const TIMELINE_BRANCH_PAGE_LIMIT: u32 = 1024;
/// Maximum analytics samples accepted by the protocol (`1..=1024`).
pub const TIMELINE_ANALYTICS_MAX_SAMPLES: u32 = 1024;

fn tf(lang: Language, key: &str, args: &[&str]) -> String {
    let mut out = tr(lang, key);
    for arg in args {
        out = out.replacen("{}", arg, 1);
    }
    out
}

fn short_hex(hex: &str, chars: usize) -> String {
    hex.chars().take(chars).collect()
}

/// Which representation of a metric value the Analytics view shows. Raw is
/// always preserved in the chart model and shown next to the displayed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ValueMode {
    #[default]
    Raw,
    Displayed,
}

impl ValueMode {
    #[cfg(test)]
    pub const ALL: [ValueMode; 2] = [ValueMode::Raw, ValueMode::Displayed];

    pub const fn label_key(self) -> &'static str {
        match self {
            ValueMode::Raw => "timeline.value.raw",
            ValueMode::Displayed => "timeline.value.displayed",
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            ValueMode::Raw => "raw",
            ValueMode::Displayed => "displayed",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "raw" => Some(ValueMode::Raw),
            "displayed" => Some(ValueMode::Displayed),
            _ => None,
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            ValueMode::Raw => ValueMode::Displayed,
            ValueMode::Displayed => ValueMode::Raw,
        }
    }
}

/// Tabs inside the Timeline overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TimelineTab {
    #[default]
    Analytics,
    Milestones,
    EventLog,
    Timeline,
}

impl TimelineTab {
    pub const ALL: [TimelineTab; 4] = [
        TimelineTab::Analytics,
        TimelineTab::Milestones,
        TimelineTab::EventLog,
        TimelineTab::Timeline,
    ];

    pub const fn index(self) -> usize {
        match self {
            TimelineTab::Analytics => 0,
            TimelineTab::Milestones => 1,
            TimelineTab::EventLog => 2,
            TimelineTab::Timeline => 3,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            TimelineTab::Analytics => "analytics",
            TimelineTab::Milestones => "milestones",
            TimelineTab::EventLog => "event_log",
            TimelineTab::Timeline => "timeline",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            TimelineTab::Analytics => "timeline.tab.analytics",
            TimelineTab::Milestones => "timeline.tab.milestones",
            TimelineTab::EventLog => "timeline.tab.event_log",
            TimelineTab::Timeline => "timeline.tab.timeline",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tab| tab.id() == id)
    }

    pub const fn next(self) -> Self {
        let index = self.index();
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub const fn prev(self) -> Self {
        let index = self.index();
        Self::ALL[(index + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

/// Keyboard focus inside the Timeline overlay (visible focus ring).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimelineFocus {
    Tabs,
    Metrics,
    Milestones,
    Events,
    Checkpoints,
    ForkName,
}

impl TimelineFocus {
    pub const ALL: [TimelineFocus; 6] = [
        TimelineFocus::Tabs,
        TimelineFocus::Metrics,
        TimelineFocus::Milestones,
        TimelineFocus::Events,
        TimelineFocus::Checkpoints,
        TimelineFocus::ForkName,
    ];

    pub const fn label_key(self) -> &'static str {
        match self {
            TimelineFocus::Tabs => "timeline.focus.tabs",
            TimelineFocus::Metrics => "timeline.focus.metrics",
            TimelineFocus::Milestones => "timeline.focus.milestones",
            TimelineFocus::Events => "timeline.focus.events",
            TimelineFocus::Checkpoints => "timeline.focus.checkpoints",
            TimelineFocus::ForkName => "timeline.focus.fork_name",
        }
    }

    pub fn cycle(self, forward: bool) -> Self {
        let index = Self::ALL.iter().position(|item| *item == self).unwrap_or(0);
        let next = if forward {
            (index + 1) % Self::ALL.len()
        } else {
            (index + Self::ALL.len() - 1) % Self::ALL.len()
        };
        Self::ALL[next]
    }
}

/// Loading/lifecycle state of one Timeline query slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimelineLoadState {
    Idle,
    Loading,
    Loaded,
    Empty,
    Unavailable,
    Error,
}

impl TimelineLoadState {
    pub const fn label_key(self) -> &'static str {
        match self {
            TimelineLoadState::Idle => "timeline.state.idle",
            TimelineLoadState::Loading => "timeline.state.loading",
            TimelineLoadState::Loaded => "timeline.state.loaded",
            TimelineLoadState::Empty => "timeline.state.empty",
            TimelineLoadState::Unavailable => "timeline.state.unavailable",
            TimelineLoadState::Error => "timeline.state.error",
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            TimelineLoadState::Idle => "·",
            TimelineLoadState::Loading => "…",
            TimelineLoadState::Loaded => "●",
            TimelineLoadState::Empty => "○",
            TimelineLoadState::Unavailable => "◇",
            TimelineLoadState::Error => "⚠",
        }
    }
}

/// Which section a pending correlated v2 query belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimelineQueryKind {
    Analytics,
    Milestones,
    MilestonesMore,
    Lineage,
    LineageMore,
    Branches,
}

impl TimelineQueryKind {
    pub const fn label_key(self) -> &'static str {
        match self {
            TimelineQueryKind::Analytics => "timeline.source.get_analytics",
            TimelineQueryKind::Milestones | TimelineQueryKind::MilestonesMore => {
                "timeline.source.get_milestones"
            }
            TimelineQueryKind::Lineage | TimelineQueryKind::LineageMore => {
                "timeline.source.get_lineage"
            }
            TimelineQueryKind::Branches => "timeline.source.get_branches",
        }
    }
}

fn query_error_state(error: &V2BridgeError) -> TimelineLoadState {
    match error {
        V2BridgeError::Sim(SimErrorV1 {
            code: SimErrorCode::CheckpointUnavailable,
            ..
        }) => TimelineLoadState::Unavailable,
        _ => TimelineLoadState::Error,
    }
}

fn unexpected_query(detail: &str) -> V2BridgeError {
    V2BridgeError::Sim(SimErrorV1 {
        code: SimErrorCode::Internal,
        retryable: false,
        detail: detail.to_owned(),
    })
}

pub fn is_unavailable_error(error: &V2BridgeError) -> bool {
    query_error_state(error) == TimelineLoadState::Unavailable
}

/// Localized, non-color status line for a typed v2 query error.
pub fn format_query_error(lang: Language, operation_key: &str, error: &V2BridgeError) -> String {
    let class_key = if is_unavailable_error(error) {
        "timeline.error.class.unavailable"
    } else if error.retryable() {
        "timeline.error.class.retryable"
    } else {
        "timeline.error.class.terminal"
    };
    format!(
        "⚠ {}: {} · {} · {} · {}",
        tr(lang, "timeline.error"),
        tr(lang, operation_key),
        error.code_name(),
        tr(lang, class_key),
        sanitize_display(error.detail())
    )
}

// ---------------------------------------------------------------------------
// Analytics metrics, formatting and deterministic chart models
// ---------------------------------------------------------------------------

/// Numeric representation of an analytics metric value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MetricFormat {
    Integer,
    Q16_16,
    HalfDepth,
}

/// Metrics exposed by `AnalyticsSampleV1` (all raw fixed-point/integer fields;
/// no UI-side aggregation or smoothing).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AnalyticsMetric {
    CellCount,
    OrganismCount,
    UniqueGenomes,
    MedianBirthDepth,
    MedianBirthDepthX2,
    P95BirthDepth,
    MaxBirthDepth,
    MeanEnergy,
    MedianEnergy,
    MeanAgeTicks,
    Diversity,
    GiniSimpson,
    ShannonEntropy,
    EffectiveGenomes,
    LargestOrganismSize,
    MeanOrganismSize,
}

impl AnalyticsMetric {
    pub const ALL: [AnalyticsMetric; 16] = [
        AnalyticsMetric::CellCount,
        AnalyticsMetric::OrganismCount,
        AnalyticsMetric::UniqueGenomes,
        AnalyticsMetric::MedianBirthDepth,
        AnalyticsMetric::MedianBirthDepthX2,
        AnalyticsMetric::P95BirthDepth,
        AnalyticsMetric::MaxBirthDepth,
        AnalyticsMetric::MeanEnergy,
        AnalyticsMetric::MedianEnergy,
        AnalyticsMetric::MeanAgeTicks,
        AnalyticsMetric::Diversity,
        AnalyticsMetric::GiniSimpson,
        AnalyticsMetric::ShannonEntropy,
        AnalyticsMetric::EffectiveGenomes,
        AnalyticsMetric::LargestOrganismSize,
        AnalyticsMetric::MeanOrganismSize,
    ];

    #[cfg(test)]
    pub const fn id(self) -> &'static str {
        match self {
            AnalyticsMetric::CellCount => "cell_count",
            AnalyticsMetric::OrganismCount => "organism_count",
            AnalyticsMetric::UniqueGenomes => "unique_genomes",
            AnalyticsMetric::MedianBirthDepth => "median_birth_depth",
            AnalyticsMetric::MedianBirthDepthX2 => "median_birth_depth_x2",
            AnalyticsMetric::P95BirthDepth => "p95_birth_depth",
            AnalyticsMetric::MaxBirthDepth => "max_birth_depth",
            AnalyticsMetric::MeanEnergy => "mean_energy",
            AnalyticsMetric::MedianEnergy => "median_energy",
            AnalyticsMetric::MeanAgeTicks => "mean_age_ticks",
            AnalyticsMetric::Diversity => "diversity",
            AnalyticsMetric::GiniSimpson => "gini_simpson",
            AnalyticsMetric::ShannonEntropy => "shannon_entropy",
            AnalyticsMetric::EffectiveGenomes => "effective_genomes",
            AnalyticsMetric::LargestOrganismSize => "largest_organism_size",
            AnalyticsMetric::MeanOrganismSize => "mean_organism_size",
        }
    }

    pub const fn field_name(self) -> &'static str {
        match self {
            AnalyticsMetric::CellCount => "cell_count",
            AnalyticsMetric::OrganismCount => "organism_count",
            AnalyticsMetric::UniqueGenomes => "unique_genomes",
            AnalyticsMetric::MedianBirthDepth => "median_birth_depth_q16_16",
            AnalyticsMetric::MedianBirthDepthX2 => "median_birth_depth_x2",
            AnalyticsMetric::P95BirthDepth => "p95_birth_depth_q16_16",
            AnalyticsMetric::MaxBirthDepth => "max_birth_depth",
            AnalyticsMetric::MeanEnergy => "mean_energy_q16_16",
            AnalyticsMetric::MedianEnergy => "median_energy_q16_16",
            AnalyticsMetric::MeanAgeTicks => "mean_age_ticks",
            AnalyticsMetric::Diversity => "diversity_q16_16",
            AnalyticsMetric::GiniSimpson => "gini_simpson_q16_16",
            AnalyticsMetric::ShannonEntropy => "shannon_entropy_q16_16",
            AnalyticsMetric::EffectiveGenomes => "effective_genomes_q16_16",
            AnalyticsMetric::LargestOrganismSize => "largest_organism_size",
            AnalyticsMetric::MeanOrganismSize => "mean_organism_size_q16_16",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            AnalyticsMetric::CellCount => "timeline.metric.cell_count",
            AnalyticsMetric::OrganismCount => "timeline.metric.organism_count",
            AnalyticsMetric::UniqueGenomes => "timeline.metric.unique_genomes",
            AnalyticsMetric::MedianBirthDepth => "timeline.metric.median_birth_depth",
            AnalyticsMetric::MedianBirthDepthX2 => "timeline.metric.median_birth_depth_x2",
            AnalyticsMetric::P95BirthDepth => "timeline.metric.p95_birth_depth",
            AnalyticsMetric::MaxBirthDepth => "timeline.metric.max_birth_depth",
            AnalyticsMetric::MeanEnergy => "timeline.metric.mean_energy",
            AnalyticsMetric::MedianEnergy => "timeline.metric.median_energy",
            AnalyticsMetric::MeanAgeTicks => "timeline.metric.mean_age_ticks",
            AnalyticsMetric::Diversity => "timeline.metric.diversity",
            AnalyticsMetric::GiniSimpson => "timeline.metric.gini_simpson",
            AnalyticsMetric::ShannonEntropy => "timeline.metric.shannon_entropy",
            AnalyticsMetric::EffectiveGenomes => "timeline.metric.effective_genomes",
            AnalyticsMetric::LargestOrganismSize => "timeline.metric.largest_organism_size",
            AnalyticsMetric::MeanOrganismSize => "timeline.metric.mean_organism_size",
        }
    }

    pub const fn format(self) -> MetricFormat {
        match self {
            AnalyticsMetric::CellCount
            | AnalyticsMetric::OrganismCount
            | AnalyticsMetric::UniqueGenomes
            | AnalyticsMetric::MaxBirthDepth
            | AnalyticsMetric::MeanAgeTicks
            | AnalyticsMetric::LargestOrganismSize => MetricFormat::Integer,
            AnalyticsMetric::MedianBirthDepthX2 => MetricFormat::HalfDepth,
            _ => MetricFormat::Q16_16,
        }
    }

    pub const fn raw_unit_key(self) -> &'static str {
        match self {
            AnalyticsMetric::CellCount | AnalyticsMetric::LargestOrganismSize => {
                "timeline.unit.cells"
            }
            AnalyticsMetric::OrganismCount => "timeline.unit.organisms",
            AnalyticsMetric::UniqueGenomes => "timeline.unit.genomes",
            AnalyticsMetric::MedianBirthDepth | AnalyticsMetric::P95BirthDepth => {
                "timeline.unit.q16_depth"
            }
            AnalyticsMetric::MedianBirthDepthX2 => "timeline.unit.depth_x2",
            AnalyticsMetric::MaxBirthDepth => "timeline.unit.depth",
            AnalyticsMetric::MeanEnergy | AnalyticsMetric::MedianEnergy => "timeline.unit.q16_e",
            AnalyticsMetric::MeanAgeTicks => "timeline.unit.ticks",
            AnalyticsMetric::Diversity | AnalyticsMetric::GiniSimpson => "timeline.unit.q16_ratio",
            AnalyticsMetric::ShannonEntropy => "timeline.unit.q16_bits",
            AnalyticsMetric::EffectiveGenomes => "timeline.unit.q16_genomes",
            AnalyticsMetric::MeanOrganismSize => "timeline.unit.q16_cells",
        }
    }

    pub const fn displayed_unit_key(self) -> &'static str {
        match self {
            AnalyticsMetric::CellCount | AnalyticsMetric::LargestOrganismSize => {
                "timeline.unit.cells"
            }
            AnalyticsMetric::OrganismCount => "timeline.unit.organisms",
            AnalyticsMetric::UniqueGenomes => "timeline.unit.genomes",
            AnalyticsMetric::MedianBirthDepth
            | AnalyticsMetric::P95BirthDepth
            | AnalyticsMetric::MedianBirthDepthX2
            | AnalyticsMetric::MaxBirthDepth => "timeline.unit.depth",
            AnalyticsMetric::MeanEnergy | AnalyticsMetric::MedianEnergy => "timeline.unit.e",
            AnalyticsMetric::MeanAgeTicks => "timeline.unit.ticks",
            AnalyticsMetric::Diversity | AnalyticsMetric::GiniSimpson => "timeline.unit.ratio",
            AnalyticsMetric::ShannonEntropy => "timeline.unit.bits",
            AnalyticsMetric::EffectiveGenomes => "timeline.unit.genomes",
            AnalyticsMetric::MeanOrganismSize => "timeline.unit.cells",
        }
    }

    /// Exact raw value of this metric for one sample; `None` stays absent.
    pub fn value(self, sample: &AnalyticsSampleV1) -> Option<i64> {
        let wide = |value: u64| i64::try_from(value).unwrap_or(i64::MAX);
        let opt_i32 = |value: Option<i32>| value.map(i64::from);
        match self {
            AnalyticsMetric::CellCount => Some(i64::from(sample.cell_count)),
            AnalyticsMetric::OrganismCount => Some(i64::from(sample.organism_count)),
            AnalyticsMetric::UniqueGenomes => Some(i64::from(sample.unique_genomes)),
            AnalyticsMetric::MedianBirthDepth => opt_i32(sample.median_birth_depth_q16_16),
            AnalyticsMetric::MedianBirthDepthX2 => sample.median_birth_depth_x2.map(wide),
            AnalyticsMetric::P95BirthDepth => opt_i32(sample.p95_birth_depth_q16_16),
            AnalyticsMetric::MaxBirthDepth => sample.max_birth_depth.map(i64::from),
            AnalyticsMetric::MeanEnergy => opt_i32(sample.mean_energy_q16_16),
            AnalyticsMetric::MedianEnergy => opt_i32(sample.median_energy_q16_16),
            AnalyticsMetric::MeanAgeTicks => sample.mean_age_ticks.map(wide),
            AnalyticsMetric::Diversity => opt_i32(sample.diversity_q16_16),
            AnalyticsMetric::GiniSimpson => opt_i32(sample.gini_simpson_q16_16),
            AnalyticsMetric::ShannonEntropy => opt_i32(sample.shannon_entropy_q16_16),
            AnalyticsMetric::EffectiveGenomes => opt_i32(sample.effective_genomes_q16_16),
            AnalyticsMetric::LargestOrganismSize => sample.largest_organism_size.map(i64::from),
            AnalyticsMetric::MeanOrganismSize => opt_i32(sample.mean_organism_size_q16_16),
        }
    }
}

/// Deterministic fixed-point Q16.16 formatting using rounded integer math only
/// (no floating point in the value path).
pub fn format_q16_16(raw: i64, decimals: usize) -> String {
    let decimals = decimals.min(6);
    let scale = 10i128.pow(decimals as u32);
    let value = i128::from(raw);
    let sign = if value < 0 { "-" } else { "" };
    let abs = value.abs();
    let mut whole = abs >> 16;
    let frac_raw = abs & 0xFFFF;
    let mut frac = (frac_raw * scale + 32_768) / 65_536;
    if frac >= scale {
        whole += 1;
        frac -= scale;
    }
    if decimals == 0 {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{frac:0width$}", width = decimals)
    }
}

/// Formats one metric value in the selected mode (number only, no unit).
pub fn format_metric_number(metric: AnalyticsMetric, raw: i64, mode: ValueMode) -> String {
    match mode {
        ValueMode::Raw => raw.to_string(),
        ValueMode::Displayed => match metric.format() {
            MetricFormat::Integer => raw.to_string(),
            MetricFormat::Q16_16 => format_q16_16(raw, 3),
            MetricFormat::HalfDepth => {
                if raw % 2 == 0 {
                    format!("{}", raw / 2)
                } else {
                    format!("{}.5", raw / 2)
                }
            }
        },
    }
}

/// Formats one metric value including its unit for the selected mode.
pub fn format_metric_value(
    metric: AnalyticsMetric,
    raw: i64,
    mode: ValueMode,
    lang: Language,
) -> String {
    let unit_key = match mode {
        ValueMode::Raw => metric.raw_unit_key(),
        ValueMode::Displayed => metric.displayed_unit_key(),
    };
    format!(
        "{} {}",
        format_metric_number(metric, raw, mode),
        tr(lang, unit_key)
    )
}

/// Stable technical metadata source query for analytics.
pub fn analytics_source(field_name: &str) -> String {
    format!("GetAnalytics (0x4005) -> AnalyticsViewV1 -> AnalyticsSampleV1.{field_name}")
}

const SPARK_CHARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

fn spacing_gaps(samples: &[AnalyticsSampleV1]) -> (Option<u64>, Vec<(u64, u64)>) {
    let mut min_delta: Option<u64> = None;
    for pair in samples.windows(2) {
        let delta = pair[1].tick.saturating_sub(pair[0].tick);
        if delta > 0 {
            min_delta = Some(min_delta.map_or(delta, |current| current.min(delta)));
        }
    }
    let mut gaps = Vec::new();
    if let Some(min) = min_delta {
        for pair in samples.windows(2) {
            let delta = pair[1].tick.saturating_sub(pair[0].tick);
            if delta > min {
                gaps.push((pair[0].tick, pair[1].tick));
            }
        }
    }
    (min_delta, gaps)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyticsChartPoint {
    pub tick: u64,
    pub raw: Option<i64>,
    pub bar_level: Option<u8>,
    /// Formatted value + unit in the active [`ValueMode`]; `None` stays absent.
    pub formatted: Option<String>,
}

/// Deterministic, headless-testable chart model for one analytics metric.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyticsChart {
    pub metric: AnalyticsMetric,
    pub label: String,
    pub raw_unit: String,
    pub displayed_unit: String,
    pub unit: String,
    pub source: String,
    pub aggregation: String,
    pub window_from: u64,
    pub window_to: u64,
    pub snapshot_tick: u64,
    pub sample_count: usize,
    pub present_count: usize,
    pub missing_count: usize,
    pub min_raw: Option<i64>,
    pub max_raw: Option<i64>,
    pub latest_tick: Option<u64>,
    pub latest_raw: Option<i64>,
    pub latest_value_raw: Option<String>,
    pub latest_value_displayed: Option<String>,
    pub latest_display: Option<String>,
    pub points: Vec<AnalyticsChartPoint>,
    /// One glyph per sample in tick order: block height for present raw values
    /// (`▁..█`), `·` for absent `None` values (never zero).
    pub sparkline: String,
    pub min_sample_delta_ticks: Option<u64>,
    pub spacing_gaps: Vec<(u64, u64)>,
    pub value_mode: ValueMode,
    pub truncated: bool,
}

impl AnalyticsChart {
    /// Metadata lines required by docs/06 §6.8/§6.9: units, window, source,
    /// aggregation, sample counts, exact raw value availability and gaps.
    pub fn metadata_lines(&self, lang: Language) -> Vec<String> {
        let mut lines = vec![
            format!("{}: {}", tr(lang, "timeline.field.unit"), self.unit),
            format!("{}: {}", tr(lang, "timeline.field.raw_unit"), self.raw_unit),
            format!(
                "{}: {}",
                tr(lang, "timeline.field.displayed_unit"),
                self.displayed_unit
            ),
            format!("{}: {}", tr(lang, "timeline.field.source"), self.source),
            format!(
                "{}: {}",
                tr(lang, "timeline.field.aggregation"),
                self.aggregation
            ),
            format!(
                "{}: {}..={} ({} {})",
                tr(lang, "timeline.field.window"),
                self.window_from,
                self.window_to,
                tr(lang, "timeline.field.snapshot_tick"),
                self.snapshot_tick
            ),
            format!(
                "{}: {} ({}: {} · {}: {})",
                tr(lang, "timeline.field.samples"),
                self.sample_count,
                tr(lang, "timeline.field.present"),
                self.present_count,
                tr(lang, "timeline.field.missing"),
                self.missing_count
            ),
        ];
        let raw_latest = self
            .latest_value_raw
            .clone()
            .unwrap_or_else(|| tr(lang, "timeline.value.unavailable"));
        let displayed_latest = self
            .latest_value_displayed
            .clone()
            .unwrap_or_else(|| tr(lang, "timeline.value.unavailable"));
        lines.push(format!(
            "{}: {} ({}) · {}: {} · {}: {}",
            tr(lang, "timeline.field.latest_raw"),
            raw_latest,
            self.latest_tick
                .map_or_else(|| "—".to_owned(), |tick| tick.to_string()),
            tr(lang, "timeline.field.latest_displayed"),
            displayed_latest,
            tr(lang, "timeline.field.shown"),
            self.value_mode.shown_label(lang),
        ));
        lines.push(format!(
            "{}: {}..{} (raw min..max) · {}: {}",
            tr(lang, "timeline.field.range"),
            self.min_raw
                .map_or_else(|| "—".to_owned(), |v| v.to_string()),
            self.max_raw
                .map_or_else(|| "—".to_owned(), |v| v.to_string()),
            tr(lang, "timeline.field.spacing_min_delta"),
            self.min_sample_delta_ticks
                .map_or_else(|| "—".to_owned(), |delta| delta.to_string())
        ));
        if !self.spacing_gaps.is_empty() {
            let gaps = self
                .spacing_gaps
                .iter()
                .take(4)
                .map(|(a, b)| format!("{a}->{b}"))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!(
                "{}: {} ({}{})",
                tr(lang, "timeline.field.spacing_gaps"),
                self.spacing_gaps.len(),
                gaps,
                if self.spacing_gaps.len() > 4 {
                    ", …"
                } else {
                    ""
                }
            ));
        }
        if self.truncated {
            lines.push(format!(
                "▲ {}",
                tr(lang, "timeline.analytics.gap.truncated_short")
            ));
        }
        lines
    }

    /// Deterministic multi-line golden dump for headless snapshot tests.
    #[cfg(test)]
    pub fn golden_dump(&self, lang: Language) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "{} = {}\n",
            self.label,
            self.latest_display
                .clone()
                .unwrap_or_else(|| tr(lang, "timeline.value.unavailable"))
        ));
        out.push_str(&format!("sparkline = {}\n", self.sparkline));
        for line in self.metadata_lines(lang) {
            out.push_str(&line);
            out.push('\n');
        }
        out
    }
}

impl ValueMode {
    /// Localized short name used in metadata lines.
    pub fn shown_label(self, lang: Language) -> String {
        tr(lang, self.label_key())
    }
}

/// Builds deterministic chart models for every analytics metric from one real
/// `AnalyticsViewV1`.
pub fn build_analytics_charts(
    view: &AnalyticsViewV1,
    lang: Language,
    mode: ValueMode,
) -> Vec<AnalyticsChart> {
    let (min_delta, gaps) = spacing_gaps(&view.samples);
    let aggregation = tr(lang, "timeline.analytics.aggregation");
    AnalyticsMetric::ALL
        .into_iter()
        .map(|metric| {
            let raw_values: Vec<Option<i64>> = view
                .samples
                .iter()
                .map(|sample| metric.value(sample))
                .collect();
            let present: Vec<i64> = raw_values.iter().flatten().copied().collect();
            let min_raw = present.iter().copied().min();
            let max_raw = present.iter().copied().max();
            let points: Vec<AnalyticsChartPoint> = view
                .samples
                .iter()
                .zip(raw_values.iter())
                .map(|(sample, raw)| {
                    let bar_level = match raw {
                        None => None,
                        Some(value) => {
                            let level = match (min_raw, max_raw) {
                                (Some(min), Some(max)) if max > min => {
                                    let span = i128::from(max) - i128::from(min);
                                    let offset = i128::from(*value) - i128::from(min);
                                    ((offset * 7) / span).clamp(0, 7) as u8
                                }
                                _ => 3,
                            };
                            Some(level)
                        }
                    };
                    AnalyticsChartPoint {
                        tick: sample.tick,
                        raw: *raw,
                        bar_level,
                        formatted: raw.map(|value| format_metric_value(metric, value, mode, lang)),
                    }
                })
                .collect();
            let sparkline: String = points
                .iter()
                .map(|point| match point.bar_level {
                    Some(level) => SPARK_CHARS[usize::from(level.min(7))],
                    None => '·',
                })
                .collect();
            let latest_point = view
                .samples
                .last()
                .map(|sample| (sample.tick, metric.value(sample)));
            let latest_tick = latest_point.map(|(tick, _)| tick);
            let latest_raw = latest_point.and_then(|(_, raw)| raw);
            let latest_value_raw =
                latest_raw.map(|value| format_metric_value(metric, value, ValueMode::Raw, lang));
            let latest_value_displayed = latest_raw
                .map(|value| format_metric_value(metric, value, ValueMode::Displayed, lang));
            let latest_display =
                latest_raw.map(|value| format_metric_value(metric, value, mode, lang));
            let raw_unit = tr(lang, metric.raw_unit_key());
            let displayed_unit = tr(lang, metric.displayed_unit_key());
            let unit = match mode {
                ValueMode::Raw => raw_unit.clone(),
                ValueMode::Displayed => displayed_unit.clone(),
            };
            AnalyticsChart {
                metric,
                label: tr(lang, metric.label_key()),
                raw_unit,
                displayed_unit,
                unit,
                source: analytics_source(metric.field_name()),
                aggregation: aggregation.clone(),
                window_from: view.from_tick,
                window_to: view.to_tick,
                snapshot_tick: view.snapshot.tick,
                sample_count: view.samples.len(),
                present_count: present.len(),
                missing_count: view.samples.len().saturating_sub(present.len()),
                min_raw,
                max_raw,
                latest_tick,
                latest_raw,
                latest_value_raw,
                latest_value_displayed,
                latest_display,
                points,
                sparkline,
                min_sample_delta_ticks: min_delta,
                spacing_gaps: gaps.clone(),
                value_mode: mode,
                truncated: view.truncated,
            }
        })
        .collect()
}

/// Explicit gap/history notices for the Analytics panel.
pub fn analytics_gap_notices(view: &AnalyticsViewV1, lang: Language) -> Vec<String> {
    let mut notices = Vec::new();
    if view.samples.is_empty() {
        notices.push(tf(
            lang,
            "timeline.analytics.gap.empty",
            &[
                &view.from_tick.to_string(),
                &view.to_tick.to_string(),
                &view.snapshot.tick.to_string(),
            ],
        ));
    }
    if view.truncated {
        notices.push(tf(
            lang,
            "timeline.analytics.gap.truncated",
            &[
                &view.samples.len().to_string(),
                &view.from_tick.to_string(),
                &view.to_tick.to_string(),
            ],
        ));
    }
    notices.push(tr(lang, "timeline.analytics.gap.history_limited"));
    notices.push(tr(lang, "timeline.analytics.gap.missing"));
    notices.push(tr(lang, "timeline.analytics.gap.field_totals_history"));
    let (min_delta, gaps) = spacing_gaps(&view.samples);
    if let Some(min) = min_delta
        && !gaps.is_empty()
    {
        let (a, b) = gaps[0];
        notices.push(tf(
            lang,
            "timeline.analytics.gap.spacing",
            &[
                &gaps.len().to_string(),
                &a.to_string(),
                &b.to_string(),
                &min.to_string(),
            ],
        ));
    }
    notices
}

// ---------------------------------------------------------------------------
// Milestones / DetectorState view models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectorStatusView {
    pub category: SimV2MilestoneCategory,
    pub label: String,
    pub emitted_count: u32,
    pub cooldown_last_tick: Option<u64>,
    pub status_line: String,
    pub detail_lines: Vec<String>,
    pub selection_origin: String,
    pub provisional_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneReasonView {
    pub category_label: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneEvidenceRow {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneCardView {
    pub sequence: u64,
    pub tick: u64,
    pub categories: Vec<String>,
    pub reasons: Vec<MilestoneReasonView>,
    pub evidence: Vec<MilestoneEvidenceRow>,
    pub source: String,
    pub selection_origin: String,
    pub provenance: String,
    pub provisional_note: String,
}

pub fn milestone_category_label(lang: Language, category: SimV2MilestoneCategory) -> String {
    let key = match category {
        SimV2MilestoneCategory::Generation => "timeline.category.generation",
        SimV2MilestoneCategory::PopulationCrash => "timeline.category.population_crash",
        SimV2MilestoneCategory::Extinction => "timeline.category.extinction",
        SimV2MilestoneCategory::Multicellular => "timeline.category.multicellular",
        SimV2MilestoneCategory::NewLineage => "timeline.category.new_lineage",
    };
    tr(lang, key)
}

fn unavailable(lang: Language) -> String {
    tr(lang, "timeline.value.unavailable")
}

fn opt_u64(v: Option<u64>, lang: Language) -> String {
    v.map_or_else(|| unavailable(lang), |value| value.to_string())
}

fn opt_u32(v: Option<u32>, lang: Language) -> String {
    v.map_or_else(|| unavailable(lang), |value| value.to_string())
}

fn opt_q16(v: Option<i32>, lang: Language) -> String {
    v.map_or_else(
        || unavailable(lang),
        |raw| format!("{} (raw {raw} Q16.16)", format_q16_16(i64::from(raw), 3)),
    )
}

fn selection_origin_unavailable(lang: Language) -> String {
    format!(
        "{}: {}",
        tr(lang, "timeline.milestones.selection_origin"),
        tr(lang, "timeline.milestones.selection_origin_unavailable")
    )
}

fn provenance_unavailable(lang: Language) -> String {
    format!(
        "{}: {}",
        tr(lang, "timeline.milestones.provenance"),
        tr(lang, "timeline.milestones.provenance_unavailable")
    )
}

fn milestone_reason_view(lang: Language, reason: &MilestoneReasonV1) -> MilestoneReasonView {
    let category_label = milestone_category_label(lang, reason.category());
    let summary = match reason {
        MilestoneReasonV1::GenerationThreshold {
            threshold,
            median_birth_depth_q16_16,
            lineage_id,
        } => format!(
            "{}: threshold={threshold} · median_birth_depth={} · lineage_id={}",
            tr(lang, "timeline.reason.generation_threshold"),
            opt_q16(Some(*median_birth_depth_q16_16), lang),
            opt_u64(*lineage_id, lang)
        ),
        MilestoneReasonV1::PopulationCrash {
            baseline,
            population,
            drop_percent,
        } => format!(
            "{}: baseline={baseline} · population={population} · drop_percent={drop_percent}%",
            tr(lang, "timeline.reason.population_crash"),
        ),
        MilestoneReasonV1::Extinction { last_population } => format!(
            "{}: last_population={last_population}",
            tr(lang, "timeline.reason.extinction"),
        ),
        MilestoneReasonV1::FirstStableMulticellularLineage {
            organism_id,
            cell_count,
            sustained_ticks,
            reproduced,
        } => format!(
            "{}: organism_id={organism_id} · cell_count={cell_count} · sustained_ticks={sustained_ticks} · reproduced={reproduced}",
            tr(lang, "timeline.reason.first_stable_multicellular"),
        ),
        MilestoneReasonV1::NewLineage {
            lineage_id,
            novelty_q16_16,
            sustained_ticks,
        } => format!(
            "{}: lineage_id={lineage_id} · novelty={} · sustained_ticks={sustained_ticks}",
            tr(lang, "timeline.reason.new_lineage"),
            opt_q16(Some(*novelty_q16_16), lang)
        ),
    };
    MilestoneReasonView {
        category_label,
        summary,
    }
}

fn milestone_evidence(lang: Language, metrics: &MilestoneMetricsV1) -> Vec<MilestoneEvidenceRow> {
    let row = |label_key, value| MilestoneEvidenceRow {
        label: tr(lang, label_key),
        value,
    };
    vec![
        row(
            "timeline.metrics.population",
            format!("{} {}", metrics.population, tr(lang, "unit.cells")),
        ),
        row(
            "timeline.metrics.baseline_population",
            opt_u32(metrics.baseline_population, lang),
        ),
        row(
            "timeline.metrics.median_birth_depth",
            opt_q16(metrics.median_birth_depth_q16_16, lang),
        ),
        row(
            "timeline.metrics.median_birth_depth_x2",
            metrics.median_birth_depth_x2.map_or_else(
                || unavailable(lang),
                |x2| {
                    let displayed = if x2 % 2 == 0 {
                        format!("{}", x2 / 2)
                    } else {
                        format!("{}.5", x2 / 2)
                    };
                    format!("{x2} (depth {displayed})")
                },
            ),
        ),
        row(
            "timeline.metrics.max_birth_depth",
            opt_u32(metrics.max_birth_depth, lang),
        ),
        row(
            "timeline.metrics.generation_threshold",
            opt_u32(metrics.generation_threshold, lang),
        ),
        row(
            "timeline.metrics.organism_id",
            opt_u64(metrics.organism_id, lang),
        ),
        row(
            "timeline.metrics.organism_cell_count",
            opt_u32(metrics.organism_cell_count, lang),
        ),
        row(
            "timeline.metrics.lineage_id",
            opt_u64(metrics.lineage_id, lang),
        ),
        row(
            "timeline.metrics.lineage_distance",
            opt_q16(metrics.lineage_distance_q16_16, lang),
        ),
        row(
            "timeline.metrics.living_descendants",
            opt_u32(metrics.living_descendants, lang),
        ),
        row(
            "timeline.metrics.vertical_transmissions",
            opt_u32(metrics.vertical_transmissions, lang),
        ),
    ]
}

/// Builds detector status cards from canonical `DetectorStateV1`.
pub fn build_detector_statuses(state: &DetectorStateV1, lang: Language) -> Vec<DetectorStatusView> {
    let emitted_for = |category: SimV2MilestoneCategory| {
        state
            .emitted_counts
            .iter()
            .find(|entry| entry.category == category)
            .map(|entry| entry.count)
            .unwrap_or(0)
    };
    let cooldown_for = |category: SimV2MilestoneCategory| {
        state
            .cooldowns
            .iter()
            .find(|entry| entry.category == category)
            .map(|entry| entry.last_emitted_tick)
    };
    let provisional = tr(lang, "timeline.milestones.card_provisional");
    let origin = selection_origin_unavailable(lang);
    let category = |cat: SimV2MilestoneCategory| {
        (
            milestone_category_label(lang, cat),
            emitted_for(cat),
            cooldown_for(cat),
        )
    };
    let generation = category(SimV2MilestoneCategory::Generation);
    let crash = category(SimV2MilestoneCategory::PopulationCrash);
    let extinction = category(SimV2MilestoneCategory::Extinction);
    let multicellular = category(SimV2MilestoneCategory::Multicellular);
    let new_lineage = category(SimV2MilestoneCategory::NewLineage);
    vec![
        DetectorStatusView {
            category: SimV2MilestoneCategory::Generation,
            label: generation.0,
            emitted_count: generation.1,
            cooldown_last_tick: generation.2,
            status_line: format!(
                "next_generation_threshold={} · highest_threshold_emitted={} · high_water={} · per_lineage_high_water={} · per_lineage_next_threshold={}",
                state.generation.next_generation_threshold,
                state.generation.highest_threshold_emitted,
                opt_q16(state.generation.overall_high_water_q16_16, lang),
                state.generation.per_lineage_high_water.len(),
                state.generation.per_lineage_next_threshold.len(),
            ),
            detail_lines: vec![
                format!(
                    "overall_high_water_x2={} · per_lineage_highest_emitted={}",
                    opt_u64(state.generation.overall_high_water_x2, lang),
                    state.generation.per_lineage_highest_threshold_emitted.len()
                ),
                format!(
                    "per_lineage_high_water={} · per_lineage_next_threshold={}",
                    state.generation.per_lineage_high_water.len(),
                    state.generation.per_lineage_next_threshold.len()
                ),
            ],
            selection_origin: origin.clone(),
            provisional_note: provisional.clone(),
        },
        DetectorStatusView {
            category: SimV2MilestoneCategory::PopulationCrash,
            label: crash.0,
            emitted_count: crash.1,
            cooldown_last_tick: crash.2,
            status_line: format!(
                "armed={} · saved_baseline={} · rearm_streak={} · highest_population={} · samples={}",
                state.crash.armed,
                opt_u32(state.crash.saved_baseline, lang),
                state.crash.rearm_streak,
                state.crash.highest_population,
                state.crash.samples.len(),
            ),
            detail_lines: vec![
                format!(
                    "cooldown_until_tick={} · last_trigger_tick={} · last_sample_tick={}",
                    opt_u64(state.crash.cooldown_until_tick, lang),
                    opt_u64(state.crash.last_trigger_tick, lang),
                    opt_u64(state.crash.last_sample_tick, lang)
                ),
                format!("crash_samples={}", state.crash.samples.len()),
            ],
            selection_origin: origin.clone(),
            provisional_note: provisional.clone(),
        },
        DetectorStatusView {
            category: SimV2MilestoneCategory::Extinction,
            label: extinction.0,
            emitted_count: extinction.1,
            cooldown_last_tick: extinction.2,
            status_line: format!(
                "seen_life={} · emitted={} · last_nonzero_population={} · previous_positive={}",
                state.extinction.seen_life,
                state.extinction.emitted,
                state.extinction.last_nonzero_population,
                state.extinction.previous_positive,
            ),
            detail_lines: Vec::new(),
            selection_origin: origin.clone(),
            provisional_note: provisional.clone(),
        },
        DetectorStatusView {
            category: SimV2MilestoneCategory::Multicellular,
            label: multicellular.0,
            emitted_count: multicellular.1,
            cooldown_last_tick: multicellular.2,
            status_line: format!(
                "emitted={} · streaks={}",
                state.multicellular.emitted,
                state.multicellular.streaks.len(),
            ),
            detail_lines: state
                .multicellular
                .streaks
                .iter()
                .take(4)
                .map(|streak| {
                    format!(
                        "organism_id={} · start_tick={} · last_tick={} · reproduced={} · max_cell_count={}",
                        streak.organism_id,
                        streak.start_tick,
                        streak.last_tick,
                        streak.reproduced,
                        streak.max_cell_count
                    )
                })
                .collect(),
            selection_origin: origin.clone(),
            provisional_note: provisional.clone(),
        },
        DetectorStatusView {
            category: SimV2MilestoneCategory::NewLineage,
            label: new_lineage.0,
            emitted_count: new_lineage.1,
            cooldown_last_tick: new_lineage.2,
            status_line: format!(
                "emitted_lineages={} · streaks={}",
                state.new_lineage.emitted_lineages.len(),
                state.new_lineage.streaks.len(),
            ),
            detail_lines: state
                .new_lineage
                .streaks
                .iter()
                .take(4)
                .map(|streak| {
                    format!(
                        "lineage_id={} · start_tick={} · last_tick={} · novelty={}",
                        streak.lineage_id,
                        streak.start_tick,
                        streak.last_tick,
                        format_q16_16(i64::from(streak.novelty_q16_16), 3)
                    )
                })
                .collect(),
            selection_origin: origin.clone(),
            provisional_note: provisional.clone(),
        },
    ]
}

/// Builds milestone cards with detector category, typed reason, exact evidence
/// metrics and honest Unavailable provenance/SelectionOrigin markers.
pub fn build_milestone_cards(
    events: &[MilestoneEventV1],
    lang: Language,
) -> Vec<MilestoneCardView> {
    events
        .iter()
        .map(|event| {
            let reasons: Vec<MilestoneReasonView> = event
                .reasons
                .iter()
                .map(|reason| milestone_reason_view(lang, reason))
                .collect();
            let mut category_set = BTreeSet::new();
            let mut categories = Vec::new();
            for reason in &event.reasons {
                let category = reason.category();
                if category_set.insert(category) {
                    categories.push(milestone_category_label(lang, category));
                }
            }
            MilestoneCardView {
                sequence: event.sequence,
                tick: event.tick,
                categories,
                reasons,
                evidence: milestone_evidence(lang, &event.metrics),
                source: "GetMilestones (0x4006) -> MilestonesResultV1 -> MilestoneEventV1"
                    .to_owned(),
                selection_origin: selection_origin_unavailable(lang),
                provenance: provenance_unavailable(lang),
                provisional_note: tr(lang, "timeline.milestones.card_provisional"),
            }
        })
        .collect()
}

/// Explicit provenance/history gaps for the Milestones panel.
pub fn milestone_gap_notices(lang: Language) -> Vec<String> {
    vec![
        tr(lang, "timeline.milestones.gap.replay"),
        tr(lang, "timeline.milestones.gap.provisional"),
        tr(lang, "timeline.milestones.gap.origin"),
    ]
}

// ---------------------------------------------------------------------------
// Event Log view models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum EventLogFilter {
    #[default]
    All,
    Birth,
    Division,
    Death,
    Mutation,
    HorizontalTransfer,
}

impl EventLogFilter {
    pub const ALL: [EventLogFilter; 6] = [
        EventLogFilter::All,
        EventLogFilter::Birth,
        EventLogFilter::Division,
        EventLogFilter::Death,
        EventLogFilter::Mutation,
        EventLogFilter::HorizontalTransfer,
    ];

    #[cfg(test)]
    pub const fn id(self) -> &'static str {
        match self {
            EventLogFilter::All => "all",
            EventLogFilter::Birth => "birth",
            EventLogFilter::Division => "division",
            EventLogFilter::Death => "death",
            EventLogFilter::Mutation => "mutation",
            EventLogFilter::HorizontalTransfer => "horizontal_transfer",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            EventLogFilter::All => "timeline.events.filter.all",
            EventLogFilter::Birth => "timeline.events.filter.birth",
            EventLogFilter::Division => "timeline.events.filter.division",
            EventLogFilter::Death => "timeline.events.filter.death",
            EventLogFilter::Mutation => "timeline.events.filter.mutation",
            EventLogFilter::HorizontalTransfer => "timeline.events.filter.hgt",
        }
    }

    pub fn matches(self, kind: SimV2LineageEventKind) -> bool {
        match self {
            EventLogFilter::All => true,
            EventLogFilter::Birth => kind == SimV2LineageEventKind::Birth,
            EventLogFilter::Division => kind == SimV2LineageEventKind::Division,
            EventLogFilter::Death => kind == SimV2LineageEventKind::Death,
            EventLogFilter::Mutation => kind == SimV2LineageEventKind::Mutation,
            EventLogFilter::HorizontalTransfer => kind == SimV2LineageEventKind::HorizontalTransfer,
        }
    }

    pub const fn next(self) -> Self {
        let index = match self {
            EventLogFilter::All => 0,
            EventLogFilter::Birth => 1,
            EventLogFilter::Division => 2,
            EventLogFilter::Death => 3,
            EventLogFilter::Mutation => 4,
            EventLogFilter::HorizontalTransfer => 5,
        };
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub const fn prev(self) -> Self {
        let index = match self {
            EventLogFilter::All => 0,
            EventLogFilter::Birth => 1,
            EventLogFilter::Division => 2,
            EventLogFilter::Death => 3,
            EventLogFilter::Mutation => 4,
            EventLogFilter::HorizontalTransfer => 5,
        };
        Self::ALL[(index + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

pub fn lineage_event_kind_label(lang: Language, kind: SimV2LineageEventKind) -> String {
    let key = match kind {
        SimV2LineageEventKind::Birth => "timeline.events.kind.birth",
        SimV2LineageEventKind::Division => "timeline.events.kind.division",
        SimV2LineageEventKind::Death => "timeline.events.kind.death",
        SimV2LineageEventKind::Mutation => "timeline.events.kind.mutation",
        SimV2LineageEventKind::HorizontalTransfer => "timeline.events.kind.hgt",
    };
    tr(lang, key)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventLogEntryView {
    pub world_epoch: u64,
    pub branch_id_hex: String,
    pub tick: u64,
    pub sequence: u64,
    pub kind: SimV2LineageEventKind,
    pub kind_label: String,
    pub glyph: &'static str,
    pub detail: String,
}

impl EventLogEntryView {
    /// Stable event identity required by VIT-69: world_epoch, branch_id, tick
    /// and sequence from the real `LineageEventV1` + snapshot envelope.
    pub fn identity_line(&self) -> String {
        format!(
            "world_epoch={} · branch_id={} · tick={} · seq={}",
            self.world_epoch, self.branch_id_hex, self.tick, self.sequence
        )
    }
}

fn genome_short(genome: &vitagene_protocol::sim::GenomeRefV1) -> String {
    format!(
        "isa{}:{}…",
        genome.isa_version,
        short_hex(&genome.digest.to_hex(), 12)
    )
}

fn lineage_event_detail(payload: &LineageEventPayloadV1, lang: Language) -> String {
    match payload {
        LineageEventPayloadV1::Birth {
            lineage_id,
            cell_id,
            parent_lineage_id,
            genome,
        } => format!(
            "lineage_id={lineage_id} · cell_id={cell_id} · parent_lineage_id={} · genome={}",
            opt_u64(*parent_lineage_id, lang),
            genome_short(genome)
        ),
        LineageEventPayloadV1::Division {
            parent_cell_id,
            child_cell_id,
            parent_lineage_id,
            child_lineage_id,
            genome,
        } => format!(
            "parent_cell_id={parent_cell_id} · child_cell_id={child_cell_id} · parent_lineage_id={parent_lineage_id} · child_lineage_id={child_lineage_id} · genome={}",
            genome_short(genome)
        ),
        LineageEventPayloadV1::Death {
            lineage_id,
            cell_id,
        } => format!("lineage_id={lineage_id} · cell_id={cell_id}"),
        LineageEventPayloadV1::Mutation {
            lineage_id,
            cell_id,
            from_genome,
            to_genome,
        } => format!(
            "lineage_id={lineage_id} · cell_id={cell_id} · from={} · to={}",
            genome_short(from_genome),
            genome_short(to_genome)
        ),
        LineageEventPayloadV1::HorizontalTransfer {
            donor_lineage_id,
            recipient_lineage_id,
            recipient_cell_id,
            genome,
        } => format!(
            "donor_lineage_id={donor_lineage_id} · recipient_lineage_id={recipient_lineage_id} · recipient_cell_id={recipient_cell_id} · genome={}",
            genome_short(genome)
        ),
    }
}

/// Builds filtered Event Log rows from real typed lineage events bound to the
/// snapshot identity (`world_epoch`, `branch_id`).
pub fn build_event_log_entries(
    snapshot: &SnapshotRefV1,
    events: &[vitagene_protocol::sim_v2_queries::LineageEventV1],
    lang: Language,
    filter: EventLogFilter,
) -> Vec<EventLogEntryView> {
    let branch_id_hex = snapshot.branch_id.to_hex();
    events
        .iter()
        .filter_map(|event| {
            let kind = event.payload.kind();
            if !filter.matches(kind) {
                return None;
            }
            let glyph = match kind {
                SimV2LineageEventKind::Birth => "✚",
                SimV2LineageEventKind::Division => "⑂",
                SimV2LineageEventKind::Death => "✖",
                SimV2LineageEventKind::Mutation => "✱",
                SimV2LineageEventKind::HorizontalTransfer => "⇄",
            };
            Some(EventLogEntryView {
                world_epoch: snapshot.world_epoch,
                branch_id_hex: branch_id_hex.clone(),
                tick: event.tick,
                sequence: event.sequence,
                kind,
                kind_label: lineage_event_kind_label(lang, kind),
                glyph,
                detail: lineage_event_detail(&event.payload, lang),
            })
        })
        .collect()
}

/// Explicit Event Log gap notices (no full journal, session-scoped capture).
pub fn event_log_gap_notices(lang: Language) -> Vec<String> {
    vec![
        tr(lang, "timeline.events.gap.no_journal"),
        tr(lang, "timeline.events.gap.session_capture"),
        tr(lang, "timeline.events.gap.lineage_incomplete"),
    ]
}

// ---------------------------------------------------------------------------
// Replay / checkpoint compatibility metadata
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayAvailability {
    /// Replay is never available through v1/v2.1 (no replay command/journal
    /// segment API); the field exists so the UI can show it honestly.
    pub available: bool,
    pub reason: String,
    pub compatibility_lines: Vec<String>,
}

/// Replay stays `Unavailable` (no replay query/command/journal API in
/// v1/v2.1); this function only compares the metadata fields that exist on
/// `CheckpointSummaryV1` and `WorldMetadataViewV1` to show a compatibility
/// preview, never claiming replay support.
pub fn replay_availability(
    checkpoint: Option<&CheckpointSummaryV1>,
    world: Option<&WorldMetadataViewV1>,
    lang: Language,
) -> ReplayAvailability {
    let mut compatibility_lines = Vec::new();
    match (checkpoint, world) {
        (Some(checkpoint), Some(world)) => {
            let ruleset_match = checkpoint.ruleset_hash == world.ruleset_hash;
            compatibility_lines.push(format!(
                "{}: {} ({} / {}, checkpoint={}…, world={}…)",
                tr(lang, "timeline.replay.compat.ruleset_hash"),
                if ruleset_match {
                    tr(lang, "timeline.replay.match")
                } else {
                    tr(lang, "timeline.replay.mismatch")
                },
                tr(lang, "timeline.replay.compat.metadata_only"),
                "ruleset_hash",
                short_hex(&checkpoint.ruleset_hash.to_hex(), 12),
                short_hex(&world.ruleset_hash.to_hex(), 12),
            ));
            let isa_match = checkpoint.isa_version == world.isa_version;
            compatibility_lines.push(format!(
                "{}: {} (checkpoint={}, world={})",
                tr(lang, "timeline.replay.compat.isa_version"),
                if isa_match {
                    tr(lang, "timeline.replay.match")
                } else {
                    tr(lang, "timeline.replay.mismatch")
                },
                checkpoint.isa_version,
                world.isa_version,
            ));
            let profile_match = checkpoint.determinism_profile == world.determinism_profile;
            compatibility_lines.push(format!(
                "{}: {} (checkpoint={}, world={})",
                tr(lang, "timeline.replay.compat.determinism_profile"),
                if profile_match {
                    tr(lang, "timeline.replay.match")
                } else {
                    tr(lang, "timeline.replay.mismatch")
                },
                sanitize_display(&checkpoint.determinism_profile),
                sanitize_display(&world.determinism_profile),
            ));
            compatibility_lines.push(format!(
                "snapshot_schema_version={} · isa_version={} · engine_build_id={}",
                checkpoint.snapshot_schema_version,
                checkpoint.isa_version,
                sanitize_display(&checkpoint.engine_build_id),
            ));
            compatibility_lines.push(format!(
                "ruleset_version={} · scenario_id={}",
                world.ruleset_version,
                sanitize_display(&world.scenario_id)
            ));
        }
        _ => compatibility_lines.push(tr(lang, "timeline.replay.compat.unavailable")),
    }
    compatibility_lines.push(tr(lang, "timeline.replay.compat.journal_unavailable"));
    ReplayAvailability {
        available: false,
        reason: tr(lang, "timeline.replay.unavailable_detail"),
        compatibility_lines,
    }
}

// ---------------------------------------------------------------------------
// Timeline state machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineState {
    pub tab: TimelineTab,
    pub focus: TimelineFocus,
    pub value_mode: ValueMode,
    pub event_filter: EventLogFilter,
    pub active_world: Option<WorldId>,
    pub active_branch: Option<BranchId>,
    pub active_epoch: Option<u64>,
    pub active_tick: u64,
    pub active_revision: u64,
    pub host_state: SimState,
    pub checkpoint_support: CheckpointSupport,
    pub waiting_for_snapshot: bool,

    // Analytics
    pub analytics_view: Option<AnalyticsViewV1>,
    pub analytics_state: TimelineLoadState,
    pub analytics_error: Option<V2BridgeError>,
    pub analytics_request: Option<u128>,
    pub analytics_from_tick: Option<u64>,
    pub analytics_to_tick: Option<u64>,
    pub analytics_max_samples: u32,

    // Milestones
    pub milestones_events: Vec<MilestoneEventV1>,
    pub milestones_detector: Option<DetectorStateV1>,
    pub milestones_snapshot: Option<SnapshotRefV1>,
    pub milestones_next_cursor: Option<Vec<u8>>,
    pub milestones_loaded: bool,
    pub milestones_loading_more: bool,
    pub milestones_state: TimelineLoadState,
    pub milestones_error: Option<V2BridgeError>,
    pub milestones_request: Option<u128>,

    // Event Log / lineage
    pub lineage_nodes: Vec<LineageNodeV1>,
    pub lineage_events: Vec<vitagene_protocol::sim_v2_queries::LineageEventV1>,
    pub lineage_snapshot: Option<SnapshotRefV1>,
    pub lineage_next_cursor: Option<Vec<u8>>,
    pub lineage_loaded: bool,
    pub lineage_loading_more: bool,
    pub lineage_state: TimelineLoadState,
    pub lineage_error: Option<V2BridgeError>,
    pub lineage_request: Option<u128>,

    // World metadata / branches
    pub branches_view: Option<BranchesViewV1>,
    pub branches_state: TimelineLoadState,
    pub branches_error: Option<V2BridgeError>,
    pub branches_request: Option<u128>,

    pending: Vec<(u128, TimelineQueryKind)>,
    refresh_needed: bool,
}

impl Default for TimelineState {
    fn default() -> Self {
        Self::new()
    }
}

impl TimelineState {
    pub fn new() -> Self {
        Self {
            tab: TimelineTab::Analytics,
            focus: TimelineFocus::Tabs,
            value_mode: ValueMode::Raw,
            event_filter: EventLogFilter::All,
            active_world: None,
            active_branch: None,
            active_epoch: None,
            active_tick: 0,
            active_revision: 0,
            host_state: SimState::Paused,
            checkpoint_support: CheckpointSupport::Unavailable(
                "timeline opened before the bridge status was available".to_owned(),
            ),
            waiting_for_snapshot: false,
            analytics_view: None,
            analytics_state: TimelineLoadState::Idle,
            analytics_error: None,
            analytics_request: None,
            analytics_from_tick: None,
            analytics_to_tick: None,
            analytics_max_samples: TIMELINE_ANALYTICS_MAX_SAMPLES,
            milestones_events: Vec::new(),
            milestones_detector: None,
            milestones_snapshot: None,
            milestones_next_cursor: None,
            milestones_loaded: false,
            milestones_loading_more: false,
            milestones_state: TimelineLoadState::Idle,
            milestones_error: None,
            milestones_request: None,
            lineage_nodes: Vec::new(),
            lineage_events: Vec::new(),
            lineage_snapshot: None,
            lineage_next_cursor: None,
            lineage_loaded: false,
            lineage_loading_more: false,
            lineage_state: TimelineLoadState::Idle,
            lineage_error: None,
            lineage_request: None,
            branches_view: None,
            branches_state: TimelineLoadState::Idle,
            branches_error: None,
            branches_request: None,
            pending: Vec::new(),
            refresh_needed: false,
        }
    }

    pub fn clear_data(&mut self) {
        self.pending.clear();
        self.waiting_for_snapshot = false;
        self.analytics_view = None;
        self.analytics_state = TimelineLoadState::Idle;
        self.analytics_error = None;
        self.analytics_request = None;
        self.milestones_events.clear();
        self.milestones_detector = None;
        self.milestones_snapshot = None;
        self.milestones_next_cursor = None;
        self.milestones_loaded = false;
        self.milestones_loading_more = false;
        self.milestones_state = TimelineLoadState::Idle;
        self.milestones_error = None;
        self.milestones_request = None;
        self.lineage_nodes.clear();
        self.lineage_events.clear();
        self.lineage_snapshot = None;
        self.lineage_next_cursor = None;
        self.lineage_loaded = false;
        self.lineage_loading_more = false;
        self.lineage_state = TimelineLoadState::Idle;
        self.lineage_error = None;
        self.lineage_request = None;
        self.branches_view = None;
        self.branches_state = TimelineLoadState::Idle;
        self.branches_error = None;
        self.branches_request = None;
    }

    /// Observes authoritative host context. A world/branch/epoch change clears
    /// all cached query data (including stale cursors) and requests a refresh.
    /// Returns true when an existing context changed.
    #[allow(clippy::too_many_arguments)]
    pub fn observe_context(
        &mut self,
        world_id: Option<WorldId>,
        branch_id: Option<BranchId>,
        world_epoch: Option<u64>,
        tick: u64,
        revision: u64,
        host_state: SimState,
        checkpoint_support: CheckpointSupport,
    ) -> bool {
        self.host_state = host_state;
        self.checkpoint_support = checkpoint_support;
        self.active_tick = tick;
        self.active_revision = revision;
        let (Some(world), Some(branch), Some(epoch)) = (world_id, branch_id, world_epoch) else {
            return false;
        };
        let had_context = self.active_world.is_some();
        let changed = had_context
            && (self.active_world != Some(world)
                || self.active_branch != Some(branch)
                || self.active_epoch != Some(epoch));
        self.active_world = Some(world);
        self.active_branch = Some(branch);
        self.active_epoch = Some(epoch);
        if changed {
            self.clear_data();
            self.refresh_needed = true;
        }
        changed
    }

    pub fn is_available(&self) -> bool {
        self.checkpoint_support.is_available()
    }

    pub fn request_refresh(&mut self) {
        self.refresh_needed = true;
    }

    pub fn take_refresh_needed(&mut self) -> bool {
        let needed = self.refresh_needed;
        self.refresh_needed = false;
        needed
    }

    #[cfg(test)]
    pub fn needs_refresh(&self) -> bool {
        self.refresh_needed
    }

    pub fn needs_attention(&self) -> bool {
        self.refresh_needed || self.waiting_for_snapshot
    }

    pub fn has_pending_requests(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn mark_waiting_for_snapshot(&mut self) {
        self.waiting_for_snapshot = true;
    }

    pub fn clear_waiting_for_snapshot(&mut self) {
        self.waiting_for_snapshot = false;
    }

    pub fn is_pending(&self, request_id: u128) -> bool {
        self.pending
            .iter()
            .any(|(pending, _)| *pending == request_id)
    }

    pub fn take_pending(&mut self, request_id: u128) -> Option<TimelineQueryKind> {
        let index = self
            .pending
            .iter()
            .position(|(pending, _)| *pending == request_id)?;
        Some(self.pending.remove(index).1)
    }

    pub fn mark_request(&mut self, kind: TimelineQueryKind, request_id: u128) {
        self.waiting_for_snapshot = false;
        self.pending.push((request_id, kind));
        match kind {
            TimelineQueryKind::Analytics => {
                self.analytics_request = Some(request_id);
                self.analytics_state = TimelineLoadState::Loading;
                self.analytics_error = None;
                self.analytics_view = None;
            }
            TimelineQueryKind::Milestones => {
                self.milestones_request = Some(request_id);
                self.milestones_state = TimelineLoadState::Loading;
                self.milestones_error = None;
                self.milestones_events.clear();
                self.milestones_detector = None;
                self.milestones_snapshot = None;
                self.milestones_next_cursor = None;
                self.milestones_loaded = false;
                self.milestones_loading_more = false;
            }
            TimelineQueryKind::MilestonesMore => {
                self.milestones_request = Some(request_id);
                self.milestones_loading_more = true;
                self.milestones_error = None;
            }
            TimelineQueryKind::Lineage => {
                self.lineage_request = Some(request_id);
                self.lineage_state = TimelineLoadState::Loading;
                self.lineage_error = None;
                self.lineage_nodes.clear();
                self.lineage_events.clear();
                self.lineage_snapshot = None;
                self.lineage_next_cursor = None;
                self.lineage_loaded = false;
                self.lineage_loading_more = false;
            }
            TimelineQueryKind::LineageMore => {
                self.lineage_request = Some(request_id);
                self.lineage_loading_more = true;
                self.lineage_error = None;
            }
            TimelineQueryKind::Branches => {
                self.branches_request = Some(request_id);
                self.branches_state = TimelineLoadState::Loading;
                self.branches_error = None;
                self.branches_view = None;
            }
        }
    }

    fn apply_send_error(&mut self, kind: TimelineQueryKind, error: V2BridgeError) {
        let state = query_error_state(&error);
        match kind {
            TimelineQueryKind::Analytics => {
                self.analytics_request = None;
                self.analytics_error = Some(error);
                self.analytics_state = state;
            }
            TimelineQueryKind::Milestones => {
                self.milestones_request = None;
                self.milestones_error = Some(error);
                self.milestones_state = state;
            }
            TimelineQueryKind::MilestonesMore => {
                self.milestones_request = None;
                self.milestones_loading_more = false;
                self.milestones_error = Some(error);
                if self.milestones_events.is_empty() {
                    self.milestones_state = state;
                }
            }
            TimelineQueryKind::Lineage => {
                self.lineage_request = None;
                self.lineage_error = Some(error);
                self.lineage_state = state;
            }
            TimelineQueryKind::LineageMore => {
                self.lineage_request = None;
                self.lineage_loading_more = false;
                self.lineage_error = Some(error);
                if self.lineage_events.is_empty() {
                    self.lineage_state = state;
                }
            }
            TimelineQueryKind::Branches => {
                self.branches_request = None;
                self.branches_error = Some(error);
                self.branches_state = state;
            }
        }
    }

    pub fn on_send_error(&mut self, kind: TimelineQueryKind, error: V2BridgeError) {
        self.apply_send_error(kind, error);
    }

    /// Feeds one correlated `SimBridge` v2 reply into the matching slot.
    /// Returns false for unsolicited/late request ids (ignored).
    pub fn on_query_reply(
        &mut self,
        request_id: u128,
        result: Result<V2BridgeResult, V2BridgeError>,
    ) -> bool {
        let Some(kind) = self.take_pending(request_id) else {
            return false;
        };
        let append = matches!(
            kind,
            TimelineQueryKind::MilestonesMore | TimelineQueryKind::LineageMore
        );
        match kind {
            TimelineQueryKind::Analytics => {
                self.analytics_request = None;
                match result {
                    Ok(V2BridgeResult::Analytics(view)) => match view.validate() {
                        Ok(()) => {
                            let empty = view.samples.is_empty();
                            self.analytics_view = Some(*view);
                            self.analytics_error = None;
                            self.analytics_state = if empty {
                                TimelineLoadState::Empty
                            } else {
                                TimelineLoadState::Loaded
                            };
                        }
                        Err(error) => {
                            self.analytics_view = None;
                            self.analytics_error = Some(unexpected_query(&format!(
                                "invalid AnalyticsViewV1: {error}"
                            )));
                            self.analytics_state = TimelineLoadState::Error;
                        }
                    },
                    Ok(other) => {
                        self.analytics_view = None;
                        self.analytics_error = Some(unexpected_query(&format!(
                            "GetAnalytics returned an unexpected bridge payload: {}",
                            bridge_result_name(&other)
                        )));
                        self.analytics_state = TimelineLoadState::Error;
                    }
                    Err(error) => {
                        self.analytics_view = None;
                        self.analytics_state = query_error_state(&error);
                        self.analytics_error = Some(error);
                    }
                }
            }
            TimelineQueryKind::Milestones | TimelineQueryKind::MilestonesMore => {
                self.milestones_request = None;
                self.milestones_loading_more = false;
                match result {
                    Ok(V2BridgeResult::Milestones(view)) => match view.validate() {
                        Ok(()) => {
                            let view = *view;
                            if append {
                                let last_key = self
                                    .milestones_events
                                    .iter()
                                    .map(|event| (event.tick, event.sequence))
                                    .max();
                                for event in view.events {
                                    let key = (event.tick, event.sequence);
                                    if last_key.is_none_or(|last| key > last)
                                        && !self.milestones_events.iter().any(|existing| {
                                            (existing.tick, existing.sequence) == key
                                        })
                                    {
                                        self.milestones_events.push(event);
                                    }
                                }
                            } else {
                                self.milestones_events = view.events;
                            }
                            if view.detector_state.is_some() {
                                self.milestones_detector = view.detector_state;
                            }
                            self.milestones_snapshot = Some(view.snapshot);
                            self.milestones_next_cursor = view.next_cursor;
                            self.milestones_loaded = true;
                            self.milestones_error = None;
                            self.milestones_state = if self.milestones_events.is_empty() {
                                TimelineLoadState::Empty
                            } else {
                                TimelineLoadState::Loaded
                            };
                        }
                        Err(error) => {
                            self.milestones_error = Some(unexpected_query(&format!(
                                "invalid MilestonesResultV1: {error}"
                            )));
                            if self.milestones_events.is_empty() {
                                self.milestones_state = TimelineLoadState::Error;
                            }
                        }
                    },
                    Ok(other) => {
                        self.milestones_error = Some(unexpected_query(&format!(
                            "GetMilestones returned an unexpected bridge payload: {}",
                            bridge_result_name(&other)
                        )));
                        if self.milestones_events.is_empty() {
                            self.milestones_state = TimelineLoadState::Error;
                        }
                    }
                    Err(error) => {
                        self.milestones_error = Some(error.clone());
                        if self.milestones_events.is_empty() {
                            self.milestones_state = query_error_state(&error);
                        }
                    }
                }
            }
            TimelineQueryKind::Lineage | TimelineQueryKind::LineageMore => {
                self.lineage_request = None;
                self.lineage_loading_more = false;
                match result {
                    Ok(V2BridgeResult::Lineage(view)) => match view.validate() {
                        Ok(()) => {
                            let view = *view;
                            if append {
                                for node in view.nodes {
                                    if !self
                                        .lineage_nodes
                                        .iter()
                                        .any(|existing| existing.lineage_id == node.lineage_id)
                                    {
                                        self.lineage_nodes.push(node);
                                    }
                                }
                                let last_key = self
                                    .lineage_events
                                    .iter()
                                    .map(|event| (event.tick, event.sequence))
                                    .max();
                                for event in view.events {
                                    let key = (event.tick, event.sequence);
                                    if last_key.is_none_or(|last| key > last)
                                        && !self.lineage_events.iter().any(|existing| {
                                            (existing.tick, existing.sequence) == key
                                        })
                                    {
                                        self.lineage_events.push(event);
                                    }
                                }
                                self.lineage_nodes.sort_by_key(|node| node.lineage_id);
                                self.lineage_events
                                    .sort_by_key(|event| (event.tick, event.sequence));
                            } else {
                                self.lineage_nodes = view.nodes;
                                self.lineage_events = view.events;
                            }
                            self.lineage_snapshot = Some(view.snapshot);
                            self.lineage_next_cursor = view.next_cursor;
                            self.lineage_loaded = true;
                            self.lineage_error = None;
                            self.lineage_state = if self.lineage_events.is_empty() {
                                TimelineLoadState::Empty
                            } else {
                                TimelineLoadState::Loaded
                            };
                        }
                        Err(error) => {
                            self.lineage_error =
                                Some(unexpected_query(&format!("invalid LineageViewV1: {error}")));
                            if self.lineage_events.is_empty() {
                                self.lineage_state = TimelineLoadState::Error;
                            }
                        }
                    },
                    Ok(other) => {
                        self.lineage_error = Some(unexpected_query(&format!(
                            "GetLineage returned an unexpected bridge payload: {}",
                            bridge_result_name(&other)
                        )));
                        if self.lineage_events.is_empty() {
                            self.lineage_state = TimelineLoadState::Error;
                        }
                    }
                    Err(error) => {
                        self.lineage_error = Some(error.clone());
                        if self.lineage_events.is_empty() {
                            self.lineage_state = query_error_state(&error);
                        }
                    }
                }
            }
            TimelineQueryKind::Branches => {
                self.branches_request = None;
                match result {
                    Ok(V2BridgeResult::Branches(view)) => match view.validate() {
                        Ok(()) => {
                            let empty = view.branches.is_empty();
                            self.branches_view = Some(*view);
                            self.branches_error = None;
                            self.branches_state = if empty {
                                TimelineLoadState::Empty
                            } else {
                                TimelineLoadState::Loaded
                            };
                        }
                        Err(error) => {
                            self.branches_view = None;
                            self.branches_error = Some(unexpected_query(&format!(
                                "invalid BranchesViewV1: {error}"
                            )));
                            self.branches_state = TimelineLoadState::Error;
                        }
                    },
                    Ok(other) => {
                        self.branches_view = None;
                        self.branches_error = Some(unexpected_query(&format!(
                            "GetBranches returned an unexpected bridge payload: {}",
                            bridge_result_name(&other)
                        )));
                        self.branches_state = TimelineLoadState::Error;
                    }
                    Err(error) => {
                        self.branches_view = None;
                        self.branches_state = query_error_state(&error);
                        self.branches_error = Some(error);
                    }
                }
            }
        }
        true
    }

    pub fn lineage_event_entries(&self, lang: Language) -> Vec<EventLogEntryView> {
        let Some(snapshot) = &self.lineage_snapshot else {
            return Vec::new();
        };
        build_event_log_entries(snapshot, &self.lineage_events, lang, self.event_filter)
    }
}

fn bridge_result_name(result: &V2BridgeResult) -> &'static str {
    match result {
        V2BridgeResult::Host(_) => "Host",
        V2BridgeResult::Proposal(_) => "Proposal",
        V2BridgeResult::ProposalPayload(_) => "ProposalPayload",
        V2BridgeResult::Proposals(_) => "Proposals",
        V2BridgeResult::Approval(_) => "Approval",
        V2BridgeResult::Provenance(_) => "Provenance",
        V2BridgeResult::ProvenanceRow(_) => "ProvenanceRow",
        V2BridgeResult::Capabilities(_) => "Capabilities",
        V2BridgeResult::Grant(_) => "Grant",
        V2BridgeResult::Ack => "Ack",
        V2BridgeResult::Quota(_) => "Quota",
        V2BridgeResult::Idempotency(_) => "Idempotency",
        V2BridgeResult::Analytics(_) => "Analytics",
        V2BridgeResult::Milestones(_) => "Milestones",
        V2BridgeResult::Lineage(_) => "Lineage",
        V2BridgeResult::Branches(_) => "Branches",
        V2BridgeResult::Organism(_) => "Organism",
        V2BridgeResult::FieldTiles(_) => "FieldTiles",
        V2BridgeResult::CellVm(_) => "CellVm",
        V2BridgeResult::TraceV2(_) => "TraceV2",
        V2BridgeResult::V2Query(_) => "V2Query",
        V2BridgeResult::WorldCatalog(_) => "WorldCatalog",
        V2BridgeResult::WorldVerify(_) => "WorldVerify",
        V2BridgeResult::VgsImportPreview(_) => "VgsImportPreview",
        V2BridgeResult::VgsExportPreview(_) => "VgsExportPreview",
        V2BridgeResult::AiActivity(_) => "AiActivity",
    }
}
