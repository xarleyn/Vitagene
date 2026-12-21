//! Pure presentation/value formatting helpers for the Leaderboard UI.
//!
//! Everything here is deterministic, headless and window-free so filters,
//! detail rows, efficiency breakdowns and comparisons can be tested without
//! GPUI. No simulation state is read or mutated.

use std::fmt::Write as _;

use vitagene_protocol::career::CareerCounters;
use vitagene_protocol::ids::Digest;
use vitagene_protocol::sim::GenomeRefV1;
use vitagene_protocol::sim_v2_queries::{
    FitnessMetricsV1, RankingGroup, RankingMetric, ScorecardV1,
};
use vitagene_render::PhenotypeVisual;

use crate::localization::{
    LeaderboardLanguage, LeaderboardTextKey, UnitKind, death_cause_key, metric_label, text,
};
use crate::model::{
    LeaderboardColumn, LeaderboardFilters, LeaderboardRow, LeaderboardRowKey, LeaderboardSort,
};

/// Protocol field names of [`FitnessMetricsV1`] in canonical wire order.
pub const FITNESS_METRIC_KEYS: [&str; 16] = [
    "lifespan_ticks",
    "seconds_q16",
    "efficiency_q16",
    "matter_efficiency_q16",
    "energy_per_child_raw",
    "matter_per_child_raw",
    "energy_rate_q16",
    "matter_rate_q16",
    "reproduction_q16",
    "foraging_q16",
    "defense_q16",
    "innovation_q16",
    "absorption_success_q16",
    "attack_success_q16",
    "repair_success_q16",
    "transfer_success_q16",
];

/// Candidate row identity derived from the current ranking group.
pub fn row_key(group: RankingGroup, score: &ScorecardV1) -> LeaderboardRowKey {
    match group {
        RankingGroup::Cells => LeaderboardRowKey::Cell(score.sample.cell_id),
        RankingGroup::Genomes => LeaderboardRowKey::Genome(score.sample.genome.clone()),
        RankingGroup::Lineages => LeaderboardRowKey::Lineage(score.sample.lineage_id),
    }
}

fn digest_prefix_hex(digest: &Digest, bytes: usize) -> String {
    let count = bytes.min(digest.as_bytes().len());
    let mut out = String::with_capacity(count * 2);
    for byte in &digest.as_bytes()[..count] {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Short deterministic genome id, e.g. `g1:3f9a21c4`.
pub fn genome_short_id(genome: &GenomeRefV1) -> String {
    format!(
        "g{}:{}",
        genome.isa_version,
        digest_prefix_hex(&genome.digest, 4)
    )
}

/// Full deterministic genome id, e.g. `g1:<64 hex>`.
pub fn genome_full_id(genome: &GenomeRefV1) -> String {
    format!("g{}:{}", genome.isa_version, genome.digest.to_hex())
}

/// Display label for a candidate (localized only for aria text; the visible
/// compact id is language-neutral).
pub fn candidate_label(group: RankingGroup, score: &ScorecardV1) -> String {
    match group {
        RankingGroup::Cells => format!("#{}", score.sample.cell_id),
        RankingGroup::Genomes => genome_short_id(&score.sample.genome),
        RankingGroup::Lineages => format!("#{}", score.sample.lineage_id),
    }
}

/// Localized accessible candidate label including group, genome and lineage.
pub fn candidate_aria_label(
    language: LeaderboardLanguage,
    group: RankingGroup,
    score: &ScorecardV1,
) -> String {
    let cell = text(language, LeaderboardTextKey::Cell);
    let genome = text(language, LeaderboardTextKey::Genome);
    let lineage = text(language, LeaderboardTextKey::Lineage);
    let genome_short = genome_short_id(&score.sample.genome);
    match group {
        RankingGroup::Cells => format!(
            "{cell} #{}, {genome} {genome_short}, {lineage} #{}",
            score.sample.cell_id, score.sample.lineage_id
        ),
        RankingGroup::Genomes => format!(
            "{genome} {genome_short}, {} #{}, {lineage} #{}",
            text(language, LeaderboardTextKey::RepresentativeCell),
            score.sample.cell_id,
            score.sample.lineage_id
        ),
        RankingGroup::Lineages => format!(
            "{lineage} #{}, {} #{}, {genome} {genome_short}",
            score.sample.lineage_id,
            text(language, LeaderboardTextKey::RepresentativeCell),
            score.sample.cell_id
        ),
    }
}

/// Format a value with 16 fractional bits as a deterministic decimal with 4 fractional
/// digits (truncated, integer arithmetic only).
pub fn format_q16(raw: u64) -> String {
    let whole = raw >> 16;
    let frac = ((raw & 0xFFFF) * 10_000) >> 16;
    format!("{whole}.{frac:04}")
}

/// Integer Q16.16 ratio saturated at `i32::MAX` raw, matching
/// `vitagene-analytics::fitness` for display-only breakdown shares.
pub fn q16_ratio(part: u64, total: u64) -> Option<u64> {
    if total == 0 {
        return None;
    }
    let raw = (u128::from(part) << 16) / u128::from(total);
    Some(raw.min(i64::from(i32::MAX) as u128) as u64)
}

/// Format a Q16.16 ratio as percent with one decimal (truncated).
pub fn format_q16_percent(raw: u64) -> String {
    let tenths = ((u128::from(raw) * 1000) >> 16) as u64;
    format!("{}.{}%", tenths / 10, tenths % 10)
}

fn unavailable_display(language: LeaderboardLanguage) -> String {
    format!("◇ {}", text(language, LeaderboardTextKey::Unavailable))
}

/// Only Q48.16 flows can reach the u64 saturation limit.
fn fixed_metric_text(raw: u64) -> String {
    let value = format_q16(raw);
    if raw == u64::MAX {
        format!("≥{value}")
    } else {
        value
    }
}

/// Value of one sortable main-table column (`ScorecardV1::key` policy).
pub fn column_value(score: &ScorecardV1, column: LeaderboardColumn) -> Option<u64> {
    score.key(column.metric())
}

/// Format a Q16.16 metric row value for compact table display.
fn format_q16_display(value: Option<u64>, language: LeaderboardLanguage) -> String {
    value.map_or_else(|| unavailable_display(language), fixed_metric_text)
}

/// Format one main-table column value with localized unavailable fallback.
pub fn column_value_text(
    language: LeaderboardLanguage,
    row: &LeaderboardRow,
    column: LeaderboardColumn,
) -> String {
    let value = column_value(&row.score, column);
    match column {
        LeaderboardColumn::Efficiency
        | LeaderboardColumn::EnergyRate
        | LeaderboardColumn::MatterRate => format_q16_display(value, language),
        LeaderboardColumn::Lifespan
        | LeaderboardColumn::Offspring
        | LeaderboardColumn::Actions
        | LeaderboardColumn::Mutations => {
            value.map_or_else(|| unavailable_display(language), |value| value.to_string())
        }
    }
}

/// Format a ranking metric key value (used by podium score badges; this is
/// the active metric value, never a weighted composite score).
pub fn ranking_metric_value_text(
    language: LeaderboardLanguage,
    score: &ScorecardV1,
    metric: RankingMetric,
) -> String {
    let value = score.key(metric);
    match metric {
        RankingMetric::Longevity
        | RankingMetric::Age
        | RankingMetric::Offspring
        | RankingMetric::Actions
        | RankingMetric::Mutations => {
            value.map_or_else(|| unavailable_display(language), |value| value.to_string())
        }
        RankingMetric::Efficiency
        | RankingMetric::Reproduction
        | RankingMetric::Foraging
        | RankingMetric::Defense
        | RankingMetric::Innovation
        | RankingMetric::EnergyRate
        | RankingMetric::MatterRate
        | RankingMetric::MatterEfficiency => format_q16_display(value, language),
    }
}

/// One metric row with raw/Q16.16/value/units columns for detail and compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetricRow {
    /// Protocol field name (`FitnessMetricsV1` camel/snake key or
    /// `totals.offspring`/`totals.actions`/`totals.mutations`).
    pub key: &'static str,
    /// Raw integer value when the metric is raw.
    pub raw: Option<u64>,
    /// Q16.16 raw integer when the metric is fixed-point.
    pub q16: Option<u64>,
    /// Human-readable value, `None` when unavailable (never a fake zero).
    pub value: Option<String>,
    /// Unit kind for localized display.
    pub unit: UnitKind,
}

impl MetricRow {
    /// True when the measurement exists.
    pub const fn available(&self) -> bool {
        self.raw.is_some() || self.q16.is_some()
    }

    /// Localized metric label.
    pub const fn label(&self, language: LeaderboardLanguage) -> &'static str {
        metric_label(language, self.key)
    }

    /// Localized value or the localized unavailable marker.
    pub fn value_text(&self, language: LeaderboardLanguage) -> String {
        match &self.value {
            Some(value) => value.clone(),
            None => unavailable_display(language),
        }
    }
}

fn raw_metric_row(key: &'static str, value: Option<u64>, unit: UnitKind) -> MetricRow {
    MetricRow {
        key,
        raw: value,
        q16: None,
        value: value.map(|value| value.to_string()),
        unit,
    }
}

fn q16_metric_row(key: &'static str, value: Option<u64>, unit: UnitKind) -> MetricRow {
    MetricRow {
        key,
        raw: None,
        q16: value,
        value: value.map(fixed_metric_text),
        unit,
    }
}

fn metric_row_from_metrics(metrics: &FitnessMetricsV1, key: &'static str) -> Option<MetricRow> {
    Some(match key {
        "lifespan_ticks" => raw_metric_row(key, metrics.lifespan_ticks, UnitKind::Ticks),
        "seconds_q16" => q16_metric_row(key, metrics.seconds_q16, UnitKind::Seconds),
        "efficiency_q16" => q16_metric_row(key, metrics.efficiency_q16, UnitKind::Ratio),
        "matter_efficiency_q16" => {
            q16_metric_row(key, metrics.matter_efficiency_q16, UnitKind::Ratio)
        }
        "energy_per_child_raw" => {
            raw_metric_row(key, metrics.energy_per_child_raw, UnitKind::RawPerChild)
        }
        "matter_per_child_raw" => {
            raw_metric_row(key, metrics.matter_per_child_raw, UnitKind::RawPerChild)
        }
        "energy_rate_q16" => q16_metric_row(key, metrics.energy_rate_q16, UnitKind::RawPerSecond),
        "matter_rate_q16" => q16_metric_row(key, metrics.matter_rate_q16, UnitKind::RawPerSecond),
        "reproduction_q16" => q16_metric_row(key, metrics.reproduction_q16, UnitKind::PerSecond),
        "foraging_q16" => q16_metric_row(key, metrics.foraging_q16, UnitKind::Ratio),
        "defense_q16" => q16_metric_row(key, metrics.defense_q16, UnitKind::Ratio),
        "innovation_q16" => q16_metric_row(key, metrics.innovation_q16, UnitKind::PerSecond),
        "absorption_success_q16" => {
            q16_metric_row(key, metrics.absorption_success_q16, UnitKind::Ratio)
        }
        "attack_success_q16" => q16_metric_row(key, metrics.attack_success_q16, UnitKind::Ratio),
        "repair_success_q16" => q16_metric_row(key, metrics.repair_success_q16, UnitKind::Ratio),
        "transfer_success_q16" => {
            q16_metric_row(key, metrics.transfer_success_q16, UnitKind::Ratio)
        }
        _ => return None,
    })
}

/// All 16 [`FitnessMetricsV1`] fields in protocol wire order.
pub fn fitness_metric_rows(score: &ScorecardV1) -> Vec<MetricRow> {
    FITNESS_METRIC_KEYS
        .iter()
        .filter_map(|key| metric_row_from_metrics(&score.metrics, key))
        .collect()
}

/// One raw career counter row (`CareerCounters::fields()` order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CounterRow {
    /// Protocol counter field name.
    pub field: &'static str,
    /// Raw value.
    pub value: u64,
    /// Unit kind (`Raw` for `*_raw`, `Count` otherwise).
    pub unit: UnitKind,
}

/// All career counters in protocol declaration order.
pub fn career_counter_rows(score: &ScorecardV1) -> Vec<CounterRow> {
    score
        .totals
        .fields()
        .map(|(field, value)| CounterRow {
            field,
            value,
            unit: if field.ends_with("_raw") {
                UnitKind::Raw
            } else {
                UnitKind::Count
            },
        })
        .collect()
}

/// One component of spent energy with its Q16.16 share of total spent raw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpentPart {
    /// Raw counter field name.
    pub field: &'static str,
    /// Raw spent value.
    pub raw: u64,
    /// Q16.16 share of total spent raw, `None` when nothing was spent.
    pub share_q16: Option<u64>,
}

/// Efficiency breakdown over raw counters and analytics Q16.16 metrics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EfficiencyBreakdown {
    /// `counts.useful_raw`.
    pub useful_raw: u64,
    /// `counts.external_raw`.
    pub external_raw: u64,
    /// `counts.chemical_raw`.
    pub chemical_raw: u64,
    /// Saturating sum `external_raw + chemical_raw` for display.
    pub consumed_raw: u64,
    /// `metrics.efficiency_q16`.
    pub efficiency_q16: Option<u64>,
    /// `counts.built_raw`.
    pub built_raw: u64,
    /// `counts.converted_raw`.
    pub converted_raw: u64,
    /// `metrics.matter_efficiency_q16`.
    pub matter_efficiency_q16: Option<u64>,
    /// `CareerCounters::spent_raw()`.
    pub spent_raw: u64,
    /// Per-category spent breakdown in canonical order.
    pub spent_parts: Vec<SpentPart>,
}

/// Build the efficiency breakdown for a scorecard.
pub fn efficiency_breakdown(score: &ScorecardV1) -> EfficiencyBreakdown {
    let counts = &score.totals;
    let spent_raw = counts.spent_raw();
    let categories = [
        ("vm_raw", counts.vm_raw),
        ("maintenance_raw", counts.maintenance_raw),
        ("movement_raw", counts.movement_raw),
        ("actions_raw", counts.actions_raw),
        ("bonds_raw", counts.bonds_raw),
        ("repair_raw", counts.repair_raw),
        ("reinforce_raw", counts.reinforce_raw),
        ("division_raw", counts.division_raw),
        ("envelope_raw", counts.envelope_raw),
        ("metabolism_raw", counts.metabolism_raw),
    ];
    let spent_parts = categories
        .into_iter()
        .map(|(field, raw)| SpentPart {
            field,
            raw,
            share_q16: q16_ratio(raw, spent_raw),
        })
        .collect();
    EfficiencyBreakdown {
        useful_raw: counts.useful_raw,
        external_raw: counts.external_raw,
        chemical_raw: counts.chemical_raw,
        consumed_raw: counts.external_raw.saturating_add(counts.chemical_raw),
        efficiency_q16: score.metrics.efficiency_q16,
        built_raw: counts.built_raw,
        converted_raw: counts.converted_raw,
        matter_efficiency_q16: score.metrics.matter_efficiency_q16,
        spent_raw,
        spent_parts,
    }
}

/// Death information for a representative career record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeathInfo {
    /// Death tick.
    pub tick: u64,
    /// Permanent protocol death code (`1..=7`).
    pub cause_code: u8,
}

impl DeathInfo {
    /// Stable death-cause key (`maintenance_unpaid`, …).
    pub const fn cause_key(&self) -> &'static str {
        death_cause_key(self.cause_code)
    }

    /// Localized death-cause label.
    pub const fn label(&self, language: LeaderboardLanguage) -> &'static str {
        crate::localization::death_cause_label(language, self.cause_code)
    }
}

/// Group/representative life state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateLifeState {
    /// All included records are living (or the single sample is censored).
    Alive,
    /// All included records are dead (or the single sample is dead).
    Dead,
    /// The group mixes living and dead records.
    Mixed,
}

/// Censoring/death summary for a candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifeSummary {
    /// Aggregate life state.
    pub state: CandidateLifeState,
    /// Living included records.
    pub living: u32,
    /// Dead included records.
    pub dead: u32,
    /// Partial included records.
    pub partial: u32,
    /// Representative sample is right-censored.
    pub sample_censored: bool,
    /// Representative sample is partial.
    pub sample_partial: bool,
    /// Any living/right-censored record takes part (lifespan not completed).
    pub any_censored: bool,
    /// Any partial record takes part (excluded from fitness metrics).
    pub any_partial: bool,
    /// Representative sample death, if dead.
    pub death: Option<DeathInfo>,
}

/// Aggregate counters/groups stats shown in the detail drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupStats {
    /// Living records.
    pub living: u32,
    /// Dead records.
    pub dead: u32,
    /// Partial records.
    pub partial: u32,
    /// Sum of ages in ticks.
    pub total_ticks: u64,
    /// Maximum age in ticks.
    pub max_age: u64,
    /// Integer median age in ticks.
    pub median_age: u64,
    /// Maximum birth depth.
    pub max_depth: u32,
}

/// Representative career record fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CareerSampleInfo {
    /// Representative cell id.
    pub cell_id: u64,
    /// Content-addressed genome reference.
    pub genome: GenomeRefV1,
    /// Lineage id.
    pub lineage_id: u64,
    /// Parent cell id, if recorded.
    pub parent: Option<u64>,
    /// Birth depth.
    pub birth_depth: u32,
    /// Birth tick.
    pub birth_tick: u64,
    /// First observed tick.
    pub observed_from: u64,
    /// Recorded age in ticks.
    pub age_ticks: u64,
    /// Death tick/code for the representative sample.
    pub death: Option<DeathInfo>,
    /// Representative sample is living/censored.
    pub censored: bool,
    /// Representative sample observation started after birth.
    pub partial: bool,
}

/// Candidate identity derived from the scorecard sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateIdentity {
    /// Stable row key.
    pub key: LeaderboardRowKey,
    /// Representative cell id.
    pub cell_id: u64,
    /// Content-addressed genome reference.
    pub genome: GenomeRefV1,
    /// Short deterministic genome id.
    pub genome_short: String,
    /// Lineage id.
    pub lineage_id: u64,
}

/// Complete headless detail model for one selected row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailView {
    /// Stable row key.
    pub key: LeaderboardRowKey,
    /// Current ranking group.
    pub group: RankingGroup,
    /// Global rank from the scorecard.
    pub rank: u32,
    /// Identity fields.
    pub identity: CandidateIdentity,
    /// Life/censoring summary.
    pub life: LifeSummary,
    /// Group counters/stats.
    pub group_stats: GroupStats,
    /// Representative sample fields.
    pub career: CareerSampleInfo,
    /// All raw career counters.
    pub counters: Vec<CounterRow>,
    /// All fitness metrics with raw/Q16.16/units.
    pub metrics: Vec<MetricRow>,
    /// Efficiency breakdown.
    pub efficiency: EfficiencyBreakdown,
    /// Pareto membership, if the host computed it.
    pub pareto: Option<bool>,
    /// Phenotype visual for the representative genome, if known.
    pub visual: Option<PhenotypeVisual>,
    /// Snapshot base frequency used by the host for Q16 seconds/rates.
    pub base_hz: u32,
}

/// Life summary from a scorecard.
pub fn life_summary(score: &ScorecardV1) -> LifeSummary {
    let alive = score.living > 0 || score.dead == 0;
    let dead = score.dead > 0;
    let state = match (alive, dead) {
        (true, true) => CandidateLifeState::Mixed,
        (false, true) => CandidateLifeState::Dead,
        _ => CandidateLifeState::Alive,
    };
    let death = score
        .sample
        .death
        .map(|(tick, cause_code)| DeathInfo { tick, cause_code });
    LifeSummary {
        state,
        living: score.living,
        dead: score.dead,
        partial: score.partial,
        sample_censored: score.sample.censored(),
        sample_partial: score.sample.partial(),
        any_censored: score.living > 0 || score.sample.censored(),
        any_partial: score.partial > 0 || score.sample.partial(),
        death,
    }
}

/// Build the complete headless detail model for a row.
pub fn build_detail(group: RankingGroup, row: &LeaderboardRow, base_hz: u32) -> DetailView {
    let score = &row.score;
    let death = score
        .sample
        .death
        .map(|(tick, cause_code)| DeathInfo { tick, cause_code });
    let identity = CandidateIdentity {
        key: row_key(group, score),
        cell_id: score.sample.cell_id,
        genome: score.sample.genome.clone(),
        genome_short: genome_short_id(&score.sample.genome),
        lineage_id: score.sample.lineage_id,
    };
    DetailView {
        key: identity.key.clone(),
        group,
        rank: score.rank,
        identity,
        life: life_summary(score),
        group_stats: GroupStats {
            living: score.living,
            dead: score.dead,
            partial: score.partial,
            total_ticks: score.total_ticks,
            max_age: score.max_age,
            median_age: score.median_age,
            max_depth: score.max_depth,
        },
        career: CareerSampleInfo {
            cell_id: score.sample.cell_id,
            genome: score.sample.genome.clone(),
            lineage_id: score.sample.lineage_id,
            parent: score.sample.parent,
            birth_depth: score.sample.birth_depth,
            birth_tick: score.sample.birth_tick,
            observed_from: score.sample.observed_from,
            age_ticks: score.sample.age_ticks,
            death,
            censored: score.sample.censored(),
            partial: score.sample.partial(),
        },
        counters: career_counter_rows(score),
        metrics: fitness_metric_rows(score),
        efficiency: efficiency_breakdown(score),
        pareto: score.pareto,
        visual: row.visual,
        base_hz,
    }
}

/// Stable identity of a compare slot (group + row key).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CompareKey {
    /// Ranking group the key was selected from.
    pub group: RankingGroup,
    /// Row key inside the group.
    pub key: LeaderboardRowKey,
}

/// Honest caveats shown for compare candidates/metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CompareCaveat {
    /// Candidate includes living/right-censored records.
    Censored,
    /// Candidate includes partial records.
    Partial,
    /// Candidates come from different ranking groups.
    DifferentGroup,
    /// Missing/unavailable measurement.
    MissingData,
    /// Overall or per-row comparison is not like-for-like.
    Incomparable,
}

/// One compare candidate column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareCandidate {
    /// Compare slot identity.
    pub key: CompareKey,
    /// True when the candidate still exists in the currently loaded rows.
    pub found: bool,
    /// Compact visible label.
    pub display_name: String,
    /// Localized accessible label.
    pub aria_label: String,
    /// Full detail model when found.
    pub detail: Option<DetailView>,
    /// Phenotype visual when found.
    pub visual: Option<PhenotypeVisual>,
    /// Per-candidate caveats.
    pub caveats: Vec<CompareCaveat>,
}

/// One cell in a compare metric row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareCell {
    /// Measurement exists.
    pub available: bool,
    /// Raw integer when applicable.
    pub raw: Option<u64>,
    /// Q16.16 raw integer when applicable.
    pub q16: Option<u64>,
    /// Localized value or unavailable marker.
    pub display: String,
}

/// One aligned metric row across compare candidates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareMetricRow {
    /// Metric key (`FitnessMetricsV1` field or `totals.*`).
    pub key: &'static str,
    /// Unit kind.
    pub unit: UnitKind,
    /// One cell per candidate, in candidate order.
    pub cells: Vec<CompareCell>,
    /// Row-level comparability.
    pub comparable: bool,
    /// Primary caveat for this row, if any.
    pub caveat: Option<CompareCaveat>,
}

/// Honest side-by-side comparison model with no better/worse verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareModel {
    /// Up to three candidate columns.
    pub candidates: Vec<CompareCandidate>,
    /// Aligned metric rows.
    pub metrics: Vec<CompareMetricRow>,
    /// Unique overall caveats in deterministic order.
    pub caveats: Vec<CompareCaveat>,
    /// True when the comparison is not like-for-like overall.
    pub incomparable: bool,
}

impl CompareModel {
    /// True when the model contains a caveat.
    pub fn has_caveat(&self, caveat: CompareCaveat) -> bool {
        self.caveats.contains(&caveat)
    }
}

fn push_unique(caveats: &mut Vec<CompareCaveat>, caveat: CompareCaveat) {
    if !caveats.contains(&caveat) {
        caveats.push(caveat);
    }
}

fn candidate_lookup<'a>(
    rows: &'a [(RankingGroup, &'a LeaderboardRow)],
    key: &CompareKey,
) -> Option<&'a LeaderboardRow> {
    rows.iter().find_map(|(group, row)| {
        (*group == key.group && row_key(*group, &row.score) == key.key).then_some(*row)
    })
}

fn compare_metric_spec(
    score: &ScorecardV1,
    key: &'static str,
    metric: Option<RankingMetric>,
) -> Option<u64> {
    match metric {
        Some(metric) => score.key(metric),
        None => metric_row_from_metrics(&score.metrics, key).and_then(|row| row.raw.or(row.q16)),
    }
}

const COMPARE_ROWS: [(&str, UnitKind, Option<RankingMetric>); 19] = [
    ("lifespan_ticks", UnitKind::Ticks, None),
    ("seconds_q16", UnitKind::Seconds, None),
    ("efficiency_q16", UnitKind::Ratio, None),
    ("matter_efficiency_q16", UnitKind::Ratio, None),
    ("energy_per_child_raw", UnitKind::RawPerChild, None),
    ("matter_per_child_raw", UnitKind::RawPerChild, None),
    ("energy_rate_q16", UnitKind::RawPerSecond, None),
    ("matter_rate_q16", UnitKind::RawPerSecond, None),
    ("reproduction_q16", UnitKind::PerSecond, None),
    ("foraging_q16", UnitKind::Ratio, None),
    ("defense_q16", UnitKind::Ratio, None),
    ("innovation_q16", UnitKind::PerSecond, None),
    ("absorption_success_q16", UnitKind::Ratio, None),
    ("attack_success_q16", UnitKind::Ratio, None),
    ("repair_success_q16", UnitKind::Ratio, None),
    ("transfer_success_q16", UnitKind::Ratio, None),
    (
        "totals.offspring",
        UnitKind::Count,
        Some(RankingMetric::Offspring),
    ),
    (
        "totals.actions",
        UnitKind::Count,
        Some(RankingMetric::Actions),
    ),
    (
        "totals.mutations",
        UnitKind::Count,
        Some(RankingMetric::Mutations),
    ),
];

/// Build the side-by-side comparison model for up to three keys.
///
/// The function never computes a composite score, winner, or better/worse
/// label. Missing data stays unavailable with explicit caveats.
pub fn build_compare_model(
    language: LeaderboardLanguage,
    keys: &[CompareKey],
    rows: &[(RankingGroup, &LeaderboardRow)],
    base_hz: u32,
) -> CompareModel {
    let mut overall_caveats = Vec::new();
    let distinct_groups = keys
        .first()
        .is_some_and(|first| keys.iter().any(|key| key.group != first.group));
    if distinct_groups {
        push_unique(&mut overall_caveats, CompareCaveat::DifferentGroup);
    }

    let mut candidates = Vec::with_capacity(keys.len());
    let mut found_rows: Vec<Option<&LeaderboardRow>> = Vec::with_capacity(keys.len());
    for key in keys.iter().take(3) {
        let row = candidate_lookup(rows, key);
        found_rows.push(row);
        let mut candidate_caveats = Vec::new();
        let (display_name, aria_label, detail, visual) = if let Some(row) = row {
            let name = candidate_label(key.group, &row.score);
            let aria = candidate_aria_label(language, key.group, &row.score);
            let detail = build_detail(key.group, row, base_hz);
            let caveats = &detail.life;
            if caveats.any_censored {
                push_unique(&mut candidate_caveats, CompareCaveat::Censored);
                push_unique(&mut overall_caveats, CompareCaveat::Censored);
            }
            if caveats.any_partial {
                push_unique(&mut candidate_caveats, CompareCaveat::Partial);
                push_unique(&mut overall_caveats, CompareCaveat::Partial);
            }
            (name, aria, Some(detail), row.visual)
        } else {
            push_unique(&mut candidate_caveats, CompareCaveat::MissingData);
            push_unique(&mut overall_caveats, CompareCaveat::MissingData);
            (
                format!("#{}", key.key.short_label()),
                text(language, LeaderboardTextKey::CompareNotLoaded).to_string(),
                None,
                None,
            )
        };
        candidates.push(CompareCandidate {
            key: key.clone(),
            found: row.is_some(),
            display_name,
            aria_label,
            detail,
            visual,
            caveats: candidate_caveats,
        });
    }

    let mut metrics = Vec::with_capacity(COMPARE_ROWS.len());
    for (key, unit, metric) in COMPARE_ROWS {
        let mut cells = Vec::with_capacity(candidates.len());
        let mut any_censored = false;
        let mut any_partial = false;
        let mut partial_missing = false;
        let mut missing_data = false;
        for row in &found_rows {
            let Some(row) = row else {
                missing_data = true;
                cells.push(CompareCell {
                    available: false,
                    raw: None,
                    q16: None,
                    display: unavailable_display(language),
                });
                continue;
            };
            let value = compare_metric_spec(&row.score, key, metric);
            let life = life_summary(&row.score);
            any_censored |= life.any_censored;
            any_partial |= life.any_partial;
            let (raw, q16, display) = match (metric, unit) {
                (Some(_), _) => match value {
                    Some(value) => (Some(value), None, value.to_string()),
                    None => (None, None, unavailable_display(language)),
                },
                (None, UnitKind::Ticks | UnitKind::RawPerChild) => match value {
                    Some(value) => (Some(value), None, value.to_string()),
                    None => (None, None, unavailable_display(language)),
                },
                (None, _) => match value {
                    Some(value) => (None, Some(value), fixed_metric_text(value)),
                    None => (None, None, unavailable_display(language)),
                },
            };
            if value.is_none() {
                if life.any_partial {
                    partial_missing = true;
                } else {
                    missing_data = true;
                }
            }
            cells.push(CompareCell {
                available: value.is_some(),
                raw,
                q16,
                display,
            });
        }
        let censor_sensitive = matches!(key, "lifespan_ticks" | "seconds_q16");
        let mut row_caveats = Vec::new();
        if distinct_groups {
            push_unique(&mut row_caveats, CompareCaveat::DifferentGroup);
        }
        if censor_sensitive && any_censored {
            push_unique(&mut row_caveats, CompareCaveat::Censored);
        }
        if (key.starts_with("totals.") && any_partial) || partial_missing {
            push_unique(&mut row_caveats, CompareCaveat::Partial);
        }
        if missing_data || !candidates.iter().all(|candidate| candidate.found) {
            push_unique(&mut row_caveats, CompareCaveat::MissingData);
        }
        let comparable = row_caveats.is_empty() && cells.iter().all(|cell| cell.available);
        let caveat = row_caveats.first().copied();
        if !comparable {
            push_unique(&mut overall_caveats, CompareCaveat::Incomparable);
        }
        for caveat in &row_caveats {
            push_unique(&mut overall_caveats, *caveat);
        }
        metrics.push(CompareMetricRow {
            key,
            unit,
            cells,
            comparable,
            caveat,
        });
    }

    if candidates.len() < 2 {
        push_unique(&mut overall_caveats, CompareCaveat::Incomparable);
    }
    let incomparable = overall_caveats.contains(&CompareCaveat::Incomparable);
    CompareModel {
        candidates,
        metrics,
        caveats: overall_caveats,
        incomparable,
    }
}

impl LeaderboardRowKey {
    fn short_label(&self) -> String {
        match self {
            Self::Cell(id) | Self::Lineage(id) => id.to_string(),
            Self::Genome(genome) => genome_short_id(genome),
        }
    }
}

/// True when a row matches a local search query (case-insensitive).
///
/// Search is a client-side filter over the currently loaded rows only; the
/// protocol has no free-text search field.
pub fn row_matches_search(row: &LeaderboardRow, query_lower: &str) -> bool {
    row.search_text().contains(query_lower)
}

/// Build the deterministic searchable text blob for one row.
pub fn row_search_text(group: RankingGroup, score: &ScorecardV1) -> String {
    let genome_hex = score.sample.genome.digest.to_hex();
    let genome_short = genome_short_id(&score.sample.genome);
    format!(
        "{} #{} {} {} {} {} #{} {}",
        score.sample.cell_id,
        score.sample.cell_id,
        score.sample.lineage_id,
        score.rank,
        genome_short,
        genome_hex,
        score.sample.lineage_id,
        match group {
            RankingGroup::Cells => "cell",
            RankingGroup::Genomes => "genome",
            RankingGroup::Lineages => "lineage",
        }
    )
    .to_lowercase()
}

/// Default filter construction helper for callers/tests.
pub fn default_filters(group: RankingGroup) -> LeaderboardFilters {
    LeaderboardFilters {
        group,
        ..LeaderboardFilters::default()
    }
}

/// Default sort helper (lifespan descending, the Hall of Fame order).
pub const fn default_sort() -> LeaderboardSort {
    LeaderboardSort {
        metric: RankingMetric::Longevity,
        descending: true,
    }
}

/// All sortable leaderboard columns in display order.
pub const MAIN_COLUMNS: [LeaderboardColumn; 7] = [
    LeaderboardColumn::Lifespan,
    LeaderboardColumn::Efficiency,
    LeaderboardColumn::Offspring,
    LeaderboardColumn::EnergyRate,
    LeaderboardColumn::MatterRate,
    LeaderboardColumn::Actions,
    LeaderboardColumn::Mutations,
];

/// Default visible metric columns in the main table (VIT-171). The secondary
/// columns (`EnergyRate`, `MatterRate`, `Mutations`) stay in the detail drawer
/// and remain sortable through the `Metrics` menu.
pub const VISIBLE_METRIC_COLUMNS: [LeaderboardColumn; 4] = [
    LeaderboardColumn::Lifespan,
    LeaderboardColumn::Efficiency,
    LeaderboardColumn::Offspring,
    LeaderboardColumn::Actions,
];

/// Expose `CareerCounters` merge utility direction for callers that build
/// aggregate fixtures without touching simulation state.
pub fn merged_counters(parts: &[&CareerCounters]) -> CareerCounters {
    let mut merged = CareerCounters::default();
    for part in parts {
        merged.merge(part);
    }
    merged
}
