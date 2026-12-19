//! Leaderboard archive helpers: snapshot building, unit-aware exports,
//! cross-run comparison and Hall of Fame aggregation.
//!
//! Everything here is pure and deterministic: no simulation state or RNG is
//! touched, no wall-clock time is read, and no floats are used in decisions or
//! derived values. Missing observations stay `None`/`Unavailable`; they are
//! never replaced by fabricated zeros.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use vitagene_protocol::career::{CareerCounters, CellCareerSummary};
use vitagene_protocol::leaderboard_archive::{
    HALL_OF_FAME_SCHEMA, HALL_OF_FAME_SCHEMA_VERSION, LEADERBOARD_EXPORT_SCHEMA,
    LEADERBOARD_EXPORT_SCHEMA_VERSION, LeaderboardCareerRefV1, LeaderboardSnapshotQueryV1,
    LeaderboardSnapshotRowV1, LeaderboardSnapshotSummaryV1, LeaderboardSnapshotV1,
    LeaderboardVersionsV1, metric_unit,
};
use vitagene_protocol::sim::{GenomeRefV1, SnapshotRefV1};
use vitagene_protocol::sim_v2_queries::{
    FitnessMetricsV1, MAX_LEADERBOARD_SCAN, RankingGroup, RankingMetric, ScorecardV1,
};
use vitagene_protocol::{BranchId, Digest, ProtocolError, WorldId};

use crate::fitness::{ParetoAxes, career_age_ticks, metrics_for_group, pareto_flags};

/// Metadata needed to build one leaderboard snapshot from career records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaderboardSnapshotBuildParams {
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub tick: u64,
    pub state_hash: Digest,
    pub snapshot_ref: SnapshotRefV1,
    pub versions: LeaderboardVersionsV1,
    pub query: LeaderboardSnapshotQueryV1,
    pub base_hz: u32,
    pub evicted: u64,
}

fn invalid(message: impl Into<String>) -> ProtocolError {
    ProtocolError::InvalidPayload(message.into())
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum GroupKey {
    Cell(u64),
    Genome(GenomeRefV1),
    Lineage(u64),
}

fn median_age(sorted: &[u64]) -> u64 {
    let len = sorted.len();
    if len == 0 {
        return 0;
    }
    let mid = len / 2;
    if len % 2 == 1 {
        sorted[mid]
    } else {
        let lo = sorted[mid - 1];
        let hi = sorted[mid];
        lo + (hi - lo) / 2
    }
}

fn scorecard_from_group(
    mut careers: Vec<CellCareerSummary>,
    snapshot_tick: u64,
    base_hz: u32,
) -> ScorecardV1 {
    careers.sort_unstable_by_key(|career| career.cell_id);
    let sample = careers[0].clone();
    let living = careers
        .iter()
        .filter(|career| career.death.is_none())
        .count();
    let dead = careers
        .iter()
        .filter(|career| career.death.is_some())
        .count();
    let partial = careers.iter().filter(|career| career.partial()).count();
    let mut ages: Vec<u64> = careers
        .iter()
        .map(|career| career_age_ticks(career, snapshot_tick))
        .collect();
    ages.sort_unstable();
    let max_age = *ages.last().unwrap_or(&0);
    let median_age = median_age(&ages);
    let total_ticks = ages
        .iter()
        .fold(0u64, |total, age| total.saturating_add(*age));
    let max_depth = careers
        .iter()
        .map(|career| career.birth_depth)
        .max()
        .unwrap_or(0);
    let mut totals = CareerCounters::default();
    for career in &careers {
        totals.merge(&career.counts);
    }
    let metrics = metrics_for_group(&careers, snapshot_tick, base_hz);
    ScorecardV1 {
        sample,
        living: living as u32,
        dead: dead as u32,
        partial: partial as u32,
        total_ticks,
        max_age,
        median_age,
        max_depth,
        totals,
        metrics,
        rank: 0,
        pareto: None,
        preview: None,
    }
}

/// Build a canonical sealed [`LeaderboardSnapshotV1`] from career records.
///
/// Filtering/grouping/sort/Pareto semantics match the host v2.2 leaderboard
/// query (`0x400B..=0x400D`) without touching simulation state or RNG.
pub fn build_leaderboard_snapshot(
    params: &LeaderboardSnapshotBuildParams,
    careers: &[CellCareerSummary],
) -> Result<LeaderboardSnapshotV1, ProtocolError> {
    if params.base_hz == 0 {
        return Err(invalid("leaderboard snapshot base_hz must be non-zero"));
    }
    if params.snapshot_ref.branch_id != params.branch_id || params.snapshot_ref.tick != params.tick
    {
        return Err(invalid(
            "snapshot_ref branch/tick must match snapshot build parameters",
        ));
    }
    params.versions.validate()?;
    params.query.validate(params.tick)?;
    if careers.len() > MAX_LEADERBOARD_SCAN {
        return Err(ProtocolError::LengthLimitExceeded {
            field: "leaderboard.snapshot.careers",
            actual: careers.len() as u64,
            limit: MAX_LEADERBOARD_SCAN as u64,
        });
    }
    let query = &params.query;
    let snapshot_tick = params.tick;
    let to_tick = query.to_tick.unwrap_or(snapshot_tick);
    let mut filtered: Vec<CellCareerSummary> = careers
        .iter()
        .filter(|career| {
            if let Some(cell_id) = query.cell_id
                && career.cell_id != cell_id
            {
                return false;
            }
            if let Some(genome) = &query.genome
                && &career.genome != genome
            {
                return false;
            }
            if let Some(lineage) = query.lineage
                && career.lineage_id != lineage
            {
                return false;
            }
            let life_ok = match query.life {
                vitagene_protocol::sim_v2_queries::LifeFilter::All => true,
                vitagene_protocol::sim_v2_queries::LifeFilter::Alive => career.death.is_none(),
                vitagene_protocol::sim_v2_queries::LifeFilter::Dead => career.death.is_some(),
            };
            if !life_ok {
                return false;
            }
            let end_tick = career
                .death
                .map_or(snapshot_tick, |(death_tick, _)| death_tick);
            if career.birth_tick > to_tick || end_tick < query.from_tick {
                return false;
            }
            career_age_ticks(career, snapshot_tick) >= query.min_age
        })
        .cloned()
        .collect();

    let mut groups: BTreeMap<GroupKey, Vec<CellCareerSummary>> = BTreeMap::new();
    for career in filtered.drain(..) {
        let key = match query.group {
            RankingGroup::Cells => GroupKey::Cell(career.cell_id),
            RankingGroup::Genomes => GroupKey::Genome(career.genome.clone()),
            RankingGroup::Lineages => GroupKey::Lineage(career.lineage_id),
        };
        groups.entry(key).or_default().push(career);
    }
    let mut rows: Vec<ScorecardV1> = Vec::with_capacity(groups.len());
    for (group_len, group) in groups.into_values().map(|g| (g.len() as u64, g)) {
        if group_len < u64::from(query.min_observations) {
            continue;
        }
        rows.push(scorecard_from_group(group, snapshot_tick, params.base_hz));
    }
    if rows.len() > MAX_LEADERBOARD_SCAN {
        return Err(ProtocolError::LengthLimitExceeded {
            field: "leaderboard.snapshot.groups",
            actual: rows.len() as u64,
            limit: MAX_LEADERBOARD_SCAN as u64,
        });
    }
    let axes = ParetoAxes {
        x: query.pareto_x,
        y: query.pareto_y,
    };
    let flags = pareto_flags(&rows, axes);
    for (row, flag) in rows.iter_mut().zip(flags) {
        row.pareto = Some(flag);
    }
    rows.sort_by(|left, right| {
        let left_key = left.key(query.sort);
        let right_key = right.key(query.sort);
        match (left_key, right_key) {
            (Some(a), Some(b)) => {
                let order = if query.descending {
                    b.cmp(&a)
                } else {
                    a.cmp(&b)
                };
                order.then_with(|| left.sample.cell_id.cmp(&right.sample.cell_id))
            }
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => left.sample.cell_id.cmp(&right.sample.cell_id),
        }
    });
    let total = u32::try_from(rows.len())
        .map_err(|_| invalid("leaderboard snapshot total does not fit u32"))?;
    for (index, row) in rows.iter_mut().enumerate() {
        row.rank = u32::try_from(index + 1)
            .map_err(|_| invalid("leaderboard snapshot rank does not fit u32"))?;
    }
    rows.truncate(query.top_n as usize);
    let snapshot_rows: Vec<LeaderboardSnapshotRowV1> = rows
        .into_iter()
        .map(|scorecard| LeaderboardSnapshotRowV1 {
            career_ref: LeaderboardCareerRefV1::from_sample(&scorecard.sample),
            scorecard,
        })
        .collect();
    LeaderboardSnapshotV1::new(
        params.world_id,
        params.branch_id,
        params.tick,
        params.state_hash,
        params.snapshot_ref.clone(),
        params.versions.clone(),
        params.query.clone(),
        params.base_hz,
        total,
        params.evicted,
        snapshot_rows,
    )
    .sealed()
}

// ---------------------------------------------------------------------------
// Units and deterministic derived formatting
// ---------------------------------------------------------------------------

/// How a raw fitness metric is turned into a human-readable derived string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricDerivedKind {
    Ticks,
    SecondsQ16,
    Q16Ratio,
    Q16PerSecond,
    RawPerChild,
}

/// One fitness metric's canonical name/unit/format metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MetricSpec {
    pub name: &'static str,
    pub unit: &'static str,
    pub kind: MetricDerivedKind,
}

/// Fitness metric specs in declaration/canonical order.
pub const METRIC_SPECS: [MetricSpec; 16] = [
    MetricSpec {
        name: "lifespan_ticks",
        unit: "ticks",
        kind: MetricDerivedKind::Ticks,
    },
    MetricSpec {
        name: "seconds_q16",
        unit: "seconds_q16.16",
        kind: MetricDerivedKind::SecondsQ16,
    },
    MetricSpec {
        name: "efficiency_q16",
        unit: "ratio_q16.16",
        kind: MetricDerivedKind::Q16Ratio,
    },
    MetricSpec {
        name: "matter_efficiency_q16",
        unit: "ratio_q16.16",
        kind: MetricDerivedKind::Q16Ratio,
    },
    MetricSpec {
        name: "energy_per_child_raw",
        unit: "energy_raw/offspring",
        kind: MetricDerivedKind::RawPerChild,
    },
    MetricSpec {
        name: "matter_per_child_raw",
        unit: "matter_raw/offspring",
        kind: MetricDerivedKind::RawPerChild,
    },
    MetricSpec {
        name: "energy_rate_q16",
        unit: "energy_raw/s_q16.16",
        kind: MetricDerivedKind::Q16PerSecond,
    },
    MetricSpec {
        name: "matter_rate_q16",
        unit: "matter_raw/s_q16.16",
        kind: MetricDerivedKind::Q16PerSecond,
    },
    MetricSpec {
        name: "reproduction_q16",
        unit: "offspring/s_q16.16",
        kind: MetricDerivedKind::Q16PerSecond,
    },
    MetricSpec {
        name: "foraging_q16",
        unit: "ratio_q16.16",
        kind: MetricDerivedKind::Q16Ratio,
    },
    MetricSpec {
        name: "defense_q16",
        unit: "ratio_q16.16",
        kind: MetricDerivedKind::Q16Ratio,
    },
    MetricSpec {
        name: "innovation_q16",
        unit: "events/s_q16.16",
        kind: MetricDerivedKind::Q16PerSecond,
    },
    MetricSpec {
        name: "absorption_success_q16",
        unit: "ratio_q16.16",
        kind: MetricDerivedKind::Q16Ratio,
    },
    MetricSpec {
        name: "attack_success_q16",
        unit: "ratio_q16.16",
        kind: MetricDerivedKind::Q16Ratio,
    },
    MetricSpec {
        name: "repair_success_q16",
        unit: "ratio_q16.16",
        kind: MetricDerivedKind::Q16Ratio,
    },
    MetricSpec {
        name: "transfer_success_q16",
        unit: "ratio_q16.16",
        kind: MetricDerivedKind::Q16Ratio,
    },
];

fn metric_unavailable_reason(name: &str) -> &'static str {
    match name {
        "lifespan_ticks" | "seconds_q16" => "no_completed_lifespans",
        "efficiency_q16" => "no_consumed_energy_observed",
        "matter_efficiency_q16" => "no_converted_matter_observed",
        "energy_per_child_raw" | "matter_per_child_raw" | "offspring" => "no_offspring_observed",
        "energy_rate_q16" | "matter_rate_q16" | "reproduction_q16" | "innovation_q16" => {
            "no_observed_time"
        }
        "foraging_q16" => "no_invested_energy_observed",
        "defense_q16" => "no_damage_observed",
        "absorption_success_q16" => "no_absorb_attempts",
        "attack_success_q16" => "no_attack_attempts",
        "repair_success_q16" => "no_repair_attempts",
        "transfer_success_q16" => "no_transfer_attempts",
        "age" => "no_rows",
        "actions" | "mutations" => "partial_or_no_rows",
        _ => "no_observations",
    }
}

fn counter_unit(name: &str) -> &'static str {
    if name.ends_with("_raw") {
        "raw"
    } else {
        "count"
    }
}

/// Deterministic six-fractional-digit rendering of unsigned Q16.16 raw.
pub fn format_q16_unsigned(raw: u64) -> String {
    let whole = raw >> 16;
    let frac = raw & 0xffff;
    let scaled = (u128::from(frac) * 1_000_000) / 65_536;
    format!("{whole}.{scaled:06}")
}

fn derived_value(spec: &MetricSpec, raw: u64) -> String {
    match spec.kind {
        MetricDerivedKind::Ticks => format!("{raw} ticks"),
        MetricDerivedKind::RawPerChild => format!("{raw} {}", spec.unit),
        MetricDerivedKind::SecondsQ16 => format!("{} s", format_q16_unsigned(raw)),
        MetricDerivedKind::Q16Ratio => format!("{} ratio", format_q16_unsigned(raw)),
        MetricDerivedKind::Q16PerSecond => format!("{} /s", format_q16_unsigned(raw)),
    }
}

fn metric_raw_map(metrics: &FitnessMetricsV1) -> BTreeMap<&'static str, Option<u64>> {
    metrics.fields().collect()
}

/// Unit map for every metric/counter/aggregate emitted by export documents.
pub fn export_units() -> BTreeMap<String, String> {
    let mut units = BTreeMap::new();
    for spec in METRIC_SPECS {
        units.insert(spec.name.to_owned(), spec.unit.to_owned());
    }
    for (name, _) in CareerCounters::default().fields() {
        units.insert(format!("counter_{name}"), counter_unit(name).to_owned());
    }
    for (name, unit) in [
        ("rank", "order"),
        ("living_records", "records"),
        ("dead_records", "records"),
        ("partial_records", "records"),
        ("right_censored_records", "records"),
        ("total_ticks", "ticks"),
        ("max_age", "ticks"),
        ("median_age", "ticks"),
        ("max_depth", "generations"),
        ("total", "groups"),
        ("evicted", "records"),
    ] {
        units.insert(name.to_owned(), unit.to_owned());
    }
    units
}

// ---------------------------------------------------------------------------
// Export document and renderers
// ---------------------------------------------------------------------------

/// Supported deterministic export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LeaderboardExportFormat {
    Json,
    Csv,
    Markdown,
}

impl LeaderboardExportFormat {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "json" => Self::Json,
            "csv" => Self::Csv,
            "markdown" | "md" => Self::Markdown,
            _ => return None,
        })
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
            Self::Markdown => "markdown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardExportMetricV1 {
    pub name: String,
    pub unit: String,
    pub raw: Option<u64>,
    pub derived: Option<String>,
    /// `"available"` or `"Unavailable: <reason>"`.
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardExportCounterV1 {
    pub name: String,
    pub unit: String,
    pub raw: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardExportCensoringV1 {
    pub living_records: u32,
    pub dead_records: u32,
    pub partial_records: u32,
    pub right_censored_records: u32,
    pub censored: bool,
    pub partial: bool,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardExportRowV1 {
    pub rank: u32,
    pub group_key: String,
    pub career_ref: LeaderboardCareerRefV1,
    pub censoring: LeaderboardExportCensoringV1,
    pub counters: Vec<LeaderboardExportCounterV1>,
    pub metrics: Vec<LeaderboardExportMetricV1>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardExportDocumentV1 {
    pub schema: String,
    pub schema_version: u32,
    pub snapshot_digest: String,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub tick: u64,
    pub state_hash: Digest,
    pub versions: LeaderboardVersionsV1,
    pub query: LeaderboardSnapshotQueryV1,
    pub base_hz: u32,
    pub total: u32,
    pub evicted: u64,
    pub truncated: bool,
    pub summary: LeaderboardSnapshotSummaryV1,
    pub units: BTreeMap<String, String>,
    pub notes: Vec<String>,
    pub rows: Vec<LeaderboardExportRowV1>,
}

/// Canonical key identifying a scorecard group row.
pub fn snapshot_group_key(snapshot: &LeaderboardSnapshotV1, sample: &CellCareerSummary) -> String {
    match snapshot.query.group {
        RankingGroup::Cells => format!("cell:{}", sample.cell_id),
        RankingGroup::Genomes => format!(
            "genome:{}:{}",
            sample.genome.isa_version,
            sample.genome.digest.to_hex()
        ),
        RankingGroup::Lineages => format!("lineage:{}", sample.lineage_id),
    }
}

fn metric_document(spec: &MetricSpec, raw: Option<u64>) -> LeaderboardExportMetricV1 {
    match raw {
        Some(value) => LeaderboardExportMetricV1 {
            name: spec.name.to_owned(),
            unit: spec.unit.to_owned(),
            raw: Some(value),
            derived: Some(derived_value(spec, value)),
            status: "available".to_owned(),
        },
        None => LeaderboardExportMetricV1 {
            name: spec.name.to_owned(),
            unit: spec.unit.to_owned(),
            raw: None,
            derived: None,
            status: format!("Unavailable: {}", metric_unavailable_reason(spec.name)),
        },
    }
}

/// Build the deterministic export document for one snapshot.
pub fn build_export_document(
    snapshot: &LeaderboardSnapshotV1,
) -> Result<LeaderboardExportDocumentV1, ProtocolError> {
    snapshot.validate()?;
    let mut snapshot_notes = vec![
        format!(
            "right_censored_records: {} living records (right-censored at tick {})",
            snapshot.summary.right_censored_records, snapshot.tick
        ),
        format!(
            "partial_records: {} (observation started after birth; excluded from metrics and completed lifespan)",
            snapshot.summary.partial_records
        ),
        format!("evicted_records: {}", snapshot.evicted),
        format!(
            "truncated: {} (top_n={} total={} emitted={})",
            snapshot.truncated,
            snapshot.query.top_n,
            snapshot.total,
            snapshot.rows.len()
        ),
        "metric_policy: partial records are excluded from metrics; completed lifespan uses complete dead records only; right-censored living records never contribute to lifespan".to_owned(),
    ];
    if snapshot.truncated {
        snapshot_notes.push(format!(
            "Unavailable: {} lower-ranked groups were not emitted because this snapshot is truncated to top-N",
            snapshot.total.saturating_sub(snapshot.rows.len() as u32)
        ));
    }
    let mut rows = Vec::with_capacity(snapshot.rows.len());
    for row in &snapshot.rows {
        let scorecard = &row.scorecard;
        let censored = scorecard.living > 0;
        let partial = scorecard.partial > 0;
        let censoring_note = format!(
            "censored={} living={} dead={} partial={} right_censored_records={} (living records are right-censored at tick {})",
            censored,
            scorecard.living,
            scorecard.dead,
            scorecard.partial,
            scorecard.living,
            snapshot.tick
        );
        let raw_metrics = metric_raw_map(&scorecard.metrics);
        let mut metrics = Vec::with_capacity(METRIC_SPECS.len());
        for spec in METRIC_SPECS {
            let raw = raw_metrics.get(spec.name).copied().flatten();
            metrics.push(metric_document(&spec, raw));
        }
        let counters = scorecard
            .totals
            .fields()
            .map(|(name, raw)| LeaderboardExportCounterV1 {
                name: name.to_owned(),
                unit: counter_unit(name).to_owned(),
                raw,
            })
            .collect();
        let mut notes = vec!["metric_policy: partial ignored, right-censored excluded".to_owned()];
        if partial {
            notes.push(format!(
                "partial: {} record(s) missed early history and are excluded from metrics",
                scorecard.partial
            ));
        }
        if censored {
            notes.push(format!(
                "censored: {} living record(s) are right-censored at tick {}",
                scorecard.living, snapshot.tick
            ));
        }
        rows.push(LeaderboardExportRowV1 {
            rank: scorecard.rank,
            group_key: snapshot_group_key(snapshot, &scorecard.sample),
            career_ref: row.career_ref.clone(),
            censoring: LeaderboardExportCensoringV1 {
                living_records: scorecard.living,
                dead_records: scorecard.dead,
                partial_records: scorecard.partial,
                right_censored_records: scorecard.living,
                censored,
                partial,
                note: censoring_note,
            },
            counters,
            metrics,
            notes,
        });
    }
    Ok(LeaderboardExportDocumentV1 {
        schema: LEADERBOARD_EXPORT_SCHEMA.to_owned(),
        schema_version: LEADERBOARD_EXPORT_SCHEMA_VERSION,
        snapshot_digest: snapshot.digest.clone(),
        world_id: snapshot.world_id,
        branch_id: snapshot.branch_id,
        tick: snapshot.tick,
        state_hash: snapshot.state_hash,
        versions: snapshot.versions.clone(),
        query: snapshot.query.clone(),
        base_hz: snapshot.base_hz,
        total: snapshot.total,
        evicted: snapshot.evicted,
        truncated: snapshot.truncated,
        summary: snapshot.summary.clone(),
        units: export_units(),
        notes: snapshot_notes,
        rows,
    })
}

fn csv_escape(value: &str) -> String {
    if value
        .chars()
        .any(|ch| matches!(ch, ',' | '"' | '\n' | '\r'))
    {
        let mut out = String::with_capacity(value.len() + 2);
        out.push('"');
        for ch in value.chars() {
            if ch == '"' {
                out.push('"');
            }
            out.push(ch);
        }
        out.push('"');
        out
    } else {
        value.to_owned()
    }
}

fn markdown_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '|' => out.push_str("\\|"),
            '\r' | '\n' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

fn export_csv_from_document(document: &LeaderboardExportDocumentV1) -> String {
    let counter_names: Vec<String> = CareerCounters::default()
        .fields()
        .map(|(name, _)| name.to_owned())
        .collect();
    let mut header: Vec<String> = vec![
        "rank".to_owned(),
        "group_key".to_owned(),
        "cell_id".to_owned(),
        "genome_isa_version".to_owned(),
        "genome_digest".to_owned(),
        "lineage_id".to_owned(),
        "parent_cell_id".to_owned(),
        "birth_depth".to_owned(),
        "birth_tick".to_owned(),
        "death_tick".to_owned(),
        "censored".to_owned(),
        "partial".to_owned(),
        "living_records".to_owned(),
        "dead_records".to_owned(),
        "partial_records".to_owned(),
        "right_censored_records".to_owned(),
        "censoring_note".to_owned(),
    ];
    for spec in METRIC_SPECS {
        header.push(format!("metric_{}_raw[{}]", spec.name, spec.unit));
        header.push(format!("metric_{}_derived[{}]", spec.name, spec.unit));
    }
    for name in &counter_names {
        header.push(format!("counter_{name}[{}]", counter_unit(name)));
    }
    header.push("row_notes".to_owned());

    let mut lines = vec![
        header
            .iter()
            .map(|cell| csv_escape(cell))
            .collect::<Vec<_>>()
            .join(","),
    ];
    for row in &document.rows {
        let mut cells: Vec<String> = vec![
            row.rank.to_string(),
            row.group_key.clone(),
            row.career_ref.cell_id.to_string(),
            row.career_ref.genome.isa_version.to_string(),
            row.career_ref.genome.digest.to_hex(),
            row.career_ref.lineage_id.to_string(),
            row.career_ref
                .parent
                .map_or_else(String::new, |value| value.to_string()),
            row.career_ref.birth_depth.to_string(),
            row.career_ref.birth_tick.to_string(),
            row.career_ref
                .death_tick
                .map_or_else(String::new, |value| value.to_string()),
            row.censoring.censored.to_string(),
            row.censoring.partial.to_string(),
            row.censoring.living_records.to_string(),
            row.censoring.dead_records.to_string(),
            row.censoring.partial_records.to_string(),
            row.censoring.right_censored_records.to_string(),
            row.censoring.note.clone(),
        ];
        let metrics: BTreeMap<&str, &LeaderboardExportMetricV1> = row
            .metrics
            .iter()
            .map(|metric| (metric.name.as_str(), metric))
            .collect();
        for spec in METRIC_SPECS {
            match metrics.get(spec.name) {
                Some(metric) => match (metric.raw, metric.derived.as_deref()) {
                    (Some(raw), Some(derived)) => {
                        cells.push(raw.to_string());
                        cells.push(derived.to_owned());
                    }
                    _ => {
                        let status = metric.status.clone();
                        cells.push(status.clone());
                        cells.push(status);
                    }
                },
                None => {
                    let status = format!("Unavailable: {}", metric_unavailable_reason(spec.name));
                    cells.push(status.clone());
                    cells.push(status);
                }
            }
        }
        let counters: BTreeMap<&str, u64> = row
            .counters
            .iter()
            .map(|counter| (counter.name.as_str(), counter.raw))
            .collect();
        for name in &counter_names {
            match counters.get(name.as_str()) {
                Some(raw) => cells.push(raw.to_string()),
                None => cells.push("Unavailable: missing_counter".to_owned()),
            }
        }
        cells.push(row.notes.join(" | "));
        lines.push(
            cells
                .iter()
                .map(|cell| csv_escape(cell))
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn export_markdown_from_document(document: &LeaderboardExportDocumentV1) -> String {
    let mut out = String::new();
    out.push_str("# Vitagene leaderboard snapshot\n\n");
    out.push_str("| Field | Value |\n| --- | --- |\n");
    let meta_rows = [
        ("schema", document.schema.clone()),
        ("schema_version", document.schema_version.to_string()),
        ("snapshot_digest", document.snapshot_digest.clone()),
        ("world_id", document.world_id.to_hex()),
        ("branch_id", document.branch_id.to_hex()),
        ("tick", document.tick.to_string()),
        ("state_hash", document.state_hash.to_hex()),
        (
            "ruleset_version",
            document.versions.ruleset_version.to_string(),
        ),
        ("ruleset_hash", document.versions.ruleset_hash.to_hex()),
        ("isa_version", document.versions.isa_version.to_string()),
        (
            "palette_version",
            document.versions.palette_version.to_string(),
        ),
        (
            "phenotype_schema_version",
            document.versions.phenotype_schema_version.to_string(),
        ),
        (
            "fitness_version",
            document.versions.fitness_version.to_string(),
        ),
        (
            "leaderboard_protocol_minor",
            document.versions.leaderboard_protocol_minor.to_string(),
        ),
        ("base_hz", document.base_hz.to_string()),
        ("group", document.query.group.name().to_owned()),
        ("sort", document.query.sort.name().to_owned()),
        ("top_n", document.query.top_n.to_string()),
        ("total", document.total.to_string()),
        ("emitted", document.rows.len().to_string()),
        ("evicted", document.evicted.to_string()),
        ("truncated", document.truncated.to_string()),
        (
            "right_censored_records",
            document.summary.right_censored_records.to_string(),
        ),
        (
            "partial_records",
            document.summary.partial_records.to_string(),
        ),
    ];
    for (key, value) in meta_rows {
        out.push_str(&format!(
            "| {} | {} |\n",
            markdown_escape(key),
            markdown_escape(&value)
        ));
    }
    out.push_str("\n## Notes\n\n");
    for note in &document.notes {
        out.push_str(&format!("- {}\n", markdown_escape(note)));
    }
    out.push_str("\n## Units\n\n| Name | Unit |\n| --- | --- |\n");
    for (name, unit) in &document.units {
        out.push_str(&format!(
            "| {} | {} |\n",
            markdown_escape(name),
            markdown_escape(unit)
        ));
    }
    out.push_str("\n## Rows\n");
    if document.rows.is_empty() {
        out.push_str("\n_No rows (total=0)._\n");
    }
    for row in &document.rows {
        out.push_str(&format!(
            "\n### Rank {} — {}\n\n",
            row.rank,
            markdown_escape(&row.group_key)
        ));
        out.push_str(&format!(
            "- career_ref: cell_id={} genome={} (isa {}) lineage_id={} parent={} birth_depth={} birth_tick={} death_tick={}\n",
            row.career_ref.cell_id,
            row.career_ref.genome.digest.to_hex(),
            row.career_ref.genome.isa_version,
            row.career_ref.lineage_id,
            row.career_ref
                .parent
                .map_or_else(|| "-".to_owned(), |value| value.to_string()),
            row.career_ref.birth_depth,
            row.career_ref.birth_tick,
            row.career_ref
                .death_tick
                .map_or_else(|| "-".to_owned(), |value| value.to_string()),
        ));
        out.push_str(&format!(
            "- censoring: {}\n",
            markdown_escape(&row.censoring.note)
        ));
        for note in &row.notes {
            out.push_str(&format!("- note: {}\n", markdown_escape(note)));
        }
        out.push_str(
            "\n| Metric | Unit | Raw | Derived | Status |\n| --- | --- | --- | --- | --- |\n",
        );
        for metric in &row.metrics {
            let raw = metric
                .raw
                .map_or_else(|| "Unavailable".to_owned(), |value| value.to_string());
            let derived = metric
                .derived
                .clone()
                .unwrap_or_else(|| "Unavailable".to_owned());
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                markdown_escape(&metric.name),
                markdown_escape(&metric.unit),
                markdown_escape(&raw),
                markdown_escape(&derived),
                markdown_escape(&metric.status),
            ));
        }
        out.push_str("\n| Counter | Unit | Raw |\n| --- | --- | --- |\n");
        for counter in &row.counters {
            out.push_str(&format!(
                "| {} | {} | {} |\n",
                markdown_escape(&counter.name),
                markdown_escape(&counter.unit),
                counter.raw
            ));
        }
    }
    out
}

/// Export one snapshot as canonical deterministic JSON/CSV/Markdown.
pub fn export_leaderboard(
    snapshot: &LeaderboardSnapshotV1,
    format: LeaderboardExportFormat,
) -> Result<String, ProtocolError> {
    let document = build_export_document(snapshot)?;
    match format {
        LeaderboardExportFormat::Json => {
            let mut json = serde_json::to_string_pretty(&document).map_err(|error| {
                invalid(format!("failed to serialize leaderboard export: {error}"))
            })?;
            json.push('\n');
            Ok(json)
        }
        LeaderboardExportFormat::Csv => Ok(export_csv_from_document(&document)),
        LeaderboardExportFormat::Markdown => Ok(export_markdown_from_document(&document)),
    }
}

// ---------------------------------------------------------------------------
// Cross-run comparison
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompatibilityMismatchV1 {
    pub field: String,
    pub left: String,
    pub right: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotIdentityV1 {
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub tick: u64,
    pub state_hash: Digest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardMetricDeltaV1 {
    pub name: String,
    pub unit: String,
    pub left: Option<u64>,
    pub right: Option<u64>,
    /// Signed decimal delta only when both sides are available.
    pub delta: Option<String>,
    /// `"available"` or `"Unavailable: missing_left|missing_right|missing_both"`.
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardComparisonRowV1 {
    pub group_key: String,
    pub left_rank: Option<u32>,
    pub right_rank: Option<u32>,
    pub left_cell_id: Option<u64>,
    pub right_cell_id: Option<u64>,
    pub left_pareto: Option<bool>,
    pub right_pareto: Option<bool>,
    pub metrics: Vec<LeaderboardMetricDeltaV1>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardComparisonReportV1 {
    pub schema: String,
    pub schema_version: u32,
    pub left_digest: String,
    pub right_digest: String,
    pub left: SnapshotIdentityV1,
    pub right: SnapshotIdentityV1,
    pub versions: LeaderboardVersionsV1,
    pub query: LeaderboardSnapshotQueryV1,
    pub base_hz: u32,
    pub left_summary: LeaderboardSnapshotSummaryV1,
    pub right_summary: LeaderboardSnapshotSummaryV1,
    pub rows: Vec<LeaderboardComparisonRowV1>,
    pub notes: Vec<String>,
}

/// Result of comparing two snapshots. Incompatible rules/versions/query are
/// reported explicitly as [`LeaderboardComparisonV1::Incomparable`], never as
/// a silent row diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LeaderboardComparisonV1 {
    Comparable {
        report: Box<LeaderboardComparisonReportV1>,
    },
    Incomparable {
        reasons: Vec<CompatibilityMismatchV1>,
        note: String,
    },
}

impl LeaderboardComparisonV1 {
    pub fn is_comparable(&self) -> bool {
        matches!(self, Self::Comparable { .. })
    }
}

fn push_mismatch(
    reasons: &mut Vec<CompatibilityMismatchV1>,
    field: &str,
    left: String,
    right: String,
) {
    if left != right {
        reasons.push(CompatibilityMismatchV1 {
            field: field.to_owned(),
            left,
            right,
        });
    }
}

fn query_mismatches(
    left: &LeaderboardSnapshotQueryV1,
    right: &LeaderboardSnapshotQueryV1,
    reasons: &mut Vec<CompatibilityMismatchV1>,
) {
    push_mismatch(
        reasons,
        "query.group",
        left.group.name().to_owned(),
        right.group.name().to_owned(),
    );
    push_mismatch(
        reasons,
        "query.life",
        left.life.name().to_owned(),
        right.life.name().to_owned(),
    );
    push_mismatch(
        reasons,
        "query.cell_id",
        format!("{:?}", left.cell_id),
        format!("{:?}", right.cell_id),
    );
    push_mismatch(
        reasons,
        "query.genome",
        format!("{:?}", left.genome),
        format!("{:?}", right.genome),
    );
    push_mismatch(
        reasons,
        "query.lineage",
        format!("{:?}", left.lineage),
        format!("{:?}", right.lineage),
    );
    push_mismatch(
        reasons,
        "query.from_tick",
        left.from_tick.to_string(),
        right.from_tick.to_string(),
    );
    push_mismatch(
        reasons,
        "query.to_tick",
        format!("{:?}", left.to_tick),
        format!("{:?}", right.to_tick),
    );
    push_mismatch(
        reasons,
        "query.min_age",
        left.min_age.to_string(),
        right.min_age.to_string(),
    );
    push_mismatch(
        reasons,
        "query.min_observations",
        left.min_observations.to_string(),
        right.min_observations.to_string(),
    );
    push_mismatch(
        reasons,
        "query.sort",
        left.sort.name().to_owned(),
        right.sort.name().to_owned(),
    );
    push_mismatch(
        reasons,
        "query.descending",
        left.descending.to_string(),
        right.descending.to_string(),
    );
    push_mismatch(
        reasons,
        "query.pareto_x",
        left.pareto_x.name().to_owned(),
        right.pareto_x.name().to_owned(),
    );
    push_mismatch(
        reasons,
        "query.pareto_y",
        left.pareto_y.name().to_owned(),
        right.pareto_y.name().to_owned(),
    );
    push_mismatch(
        reasons,
        "query.top_n",
        left.top_n.to_string(),
        right.top_n.to_string(),
    );
}

fn version_mismatches(
    left: &LeaderboardVersionsV1,
    right: &LeaderboardVersionsV1,
    reasons: &mut Vec<CompatibilityMismatchV1>,
) {
    push_mismatch(
        reasons,
        "versions.ruleset_version",
        left.ruleset_version.to_string(),
        right.ruleset_version.to_string(),
    );
    // `ruleset_hash` is the full v2 WorldConfig payload hash (it includes
    // seed and world geometry), so it is provenance metadata rather than a
    // cross-seed compatibility criterion. Compatibility is decided by the
    // explicit rules/ISA/phenotype/fitness/protocol versions below.
    push_mismatch(
        reasons,
        "versions.isa_version",
        left.isa_version.to_string(),
        right.isa_version.to_string(),
    );
    push_mismatch(
        reasons,
        "versions.snapshot_schema_version",
        left.snapshot_schema_version.to_string(),
        right.snapshot_schema_version.to_string(),
    );
    push_mismatch(
        reasons,
        "versions.palette_version",
        left.palette_version.to_string(),
        right.palette_version.to_string(),
    );
    push_mismatch(
        reasons,
        "versions.phenotype_schema_version",
        left.phenotype_schema_version.to_string(),
        right.phenotype_schema_version.to_string(),
    );
    push_mismatch(
        reasons,
        "versions.fitness_version",
        left.fitness_version.to_string(),
        right.fitness_version.to_string(),
    );
    push_mismatch(
        reasons,
        "versions.leaderboard_protocol_minor",
        left.leaderboard_protocol_minor.to_string(),
        right.leaderboard_protocol_minor.to_string(),
    );
}

fn signed_delta(left: u64, right: u64) -> String {
    let delta = i128::from(left) - i128::from(right);
    delta.to_string()
}

fn scorecard_compare_values(
    scorecard: &ScorecardV1,
) -> Vec<(&'static str, &'static str, Option<u64>)> {
    let raw_metrics = metric_raw_map(&scorecard.metrics);
    let mut values = Vec::with_capacity(METRIC_SPECS.len() + 8);
    for spec in METRIC_SPECS {
        values.push((
            spec.name,
            spec.unit,
            raw_metrics.get(spec.name).copied().flatten(),
        ));
    }
    values.push(("max_age", "ticks", Some(scorecard.max_age)));
    values.push(("median_age", "ticks", Some(scorecard.median_age)));
    values.push(("total_ticks", "ticks", Some(scorecard.total_ticks)));
    values.push((
        "living_records",
        "records",
        Some(u64::from(scorecard.living)),
    ));
    values.push(("dead_records", "records", Some(u64::from(scorecard.dead))));
    values.push((
        "partial_records",
        "records",
        Some(u64::from(scorecard.partial)),
    ));
    values.push((
        "max_depth",
        "generations",
        Some(u64::from(scorecard.max_depth)),
    ));
    values.push(("pareto", "bool", scorecard.pareto.map(u64::from)));
    values
}

fn metric_delta(
    name: &str,
    unit: &str,
    left: Option<u64>,
    right: Option<u64>,
) -> LeaderboardMetricDeltaV1 {
    let (delta, status) = match (left, right) {
        (Some(a), Some(b)) => (Some(signed_delta(a, b)), "available".to_owned()),
        (None, Some(_)) => (None, "Unavailable: missing_left".to_owned()),
        (Some(_), None) => (None, "Unavailable: missing_right".to_owned()),
        (None, None) => (None, "Unavailable: missing_both".to_owned()),
    };
    LeaderboardMetricDeltaV1 {
        name: name.to_owned(),
        unit: unit.to_owned(),
        left,
        right,
        delta,
        status,
    }
}

fn comparison_notes(label: &str, snapshot: &LeaderboardSnapshotV1) -> Vec<String> {
    let mut notes = vec![format!(
        "{label}: censored={} right_censored_records={} partial_records={} evicted={} truncated={}",
        snapshot.summary.right_censored_records > 0,
        snapshot.summary.right_censored_records,
        snapshot.summary.partial_records,
        snapshot.evicted,
        snapshot.truncated
    )];
    if snapshot.truncated {
        notes.push(format!(
            "{label}: truncated top-N={} total={} emitted={}; missing rows are not zeros",
            snapshot.query.top_n,
            snapshot.total,
            snapshot.rows.len()
        ));
    }
    if snapshot.evicted > 0 {
        notes.push(format!(
            "{label}: {} career records were evicted and are unavailable",
            snapshot.evicted
        ));
    }
    notes
}

/// Compare two snapshots. Different worlds/branches/seeds are comparable only
/// when versions, cadence and query descriptors match; otherwise the result is
/// [`LeaderboardComparisonV1::Incomparable`].
pub fn compare_snapshots(
    left: &LeaderboardSnapshotV1,
    right: &LeaderboardSnapshotV1,
) -> Result<LeaderboardComparisonV1, ProtocolError> {
    left.validate()?;
    right.validate()?;
    let mut reasons = Vec::new();
    version_mismatches(&left.versions, &right.versions, &mut reasons);
    query_mismatches(&left.query, &right.query, &mut reasons);
    push_mismatch(
        &mut reasons,
        "base_hz",
        left.base_hz.to_string(),
        right.base_hz.to_string(),
    );
    if !reasons.is_empty() {
        return Ok(LeaderboardComparisonV1::Incomparable {
            reasons,
            note: "snapshots have different rules/versions/query/cadence; no diff was computed"
                .to_owned(),
        });
    }

    let left_rows: BTreeMap<String, &ScorecardV1> = left
        .rows
        .iter()
        .map(|row| {
            (
                snapshot_group_key(left, &row.scorecard.sample),
                &row.scorecard,
            )
        })
        .collect();
    let right_rows: BTreeMap<String, &ScorecardV1> = right
        .rows
        .iter()
        .map(|row| {
            (
                snapshot_group_key(right, &row.scorecard.sample),
                &row.scorecard,
            )
        })
        .collect();
    let keys: BTreeSet<String> = left_rows.keys().chain(right_rows.keys()).cloned().collect();
    let mut rows = Vec::with_capacity(keys.len());
    for key in keys {
        let left_scorecard = left_rows.get(&key).copied();
        let right_scorecard = right_rows.get(&key).copied();
        let left_values: BTreeMap<&str, (&'static str, Option<u64>)> = left_scorecard
            .map(|scorecard| {
                scorecard_compare_values(scorecard)
                    .into_iter()
                    .map(|(name, unit, value)| (name, (unit, value)))
                    .collect()
            })
            .unwrap_or_default();
        let right_values: BTreeMap<&str, (&'static str, Option<u64>)> = right_scorecard
            .map(|scorecard| {
                scorecard_compare_values(scorecard)
                    .into_iter()
                    .map(|(name, unit, value)| (name, (unit, value)))
                    .collect()
            })
            .unwrap_or_default();
        let mut metrics = Vec::new();
        let mut names: Vec<&'static str> = METRIC_SPECS.iter().map(|spec| spec.name).collect();
        names.extend_from_slice(&[
            "max_age",
            "median_age",
            "total_ticks",
            "living_records",
            "dead_records",
            "partial_records",
            "max_depth",
            "pareto",
        ]);
        for name in names {
            let (unit, left_value) = left_values.get(name).copied().unwrap_or(("", None));
            let (right_unit, right_value) = right_values.get(name).copied().unwrap_or((unit, None));
            if unit.is_empty() && !right_unit.is_empty() {
                metrics.push(metric_delta(name, right_unit, left_value, right_value));
            } else {
                metrics.push(metric_delta(name, unit, left_value, right_value));
            }
        }
        let mut notes = Vec::new();
        match (left_scorecard, right_scorecard) {
            (Some(_), None) => notes.push("only_in_left".to_owned()),
            (None, Some(_)) => notes.push("only_in_right".to_owned()),
            _ => {}
        }
        if let Some(scorecard) = left_scorecard {
            if scorecard.living > 0 {
                notes.push(format!(
                    "left censored: {} living record(s) right-censored",
                    scorecard.living
                ));
            }
            if scorecard.partial > 0 {
                notes.push(format!(
                    "left partial: {} record(s) excluded from metrics",
                    scorecard.partial
                ));
            }
        }
        if let Some(scorecard) = right_scorecard {
            if scorecard.living > 0 {
                notes.push(format!(
                    "right censored: {} living record(s) right-censored",
                    scorecard.living
                ));
            }
            if scorecard.partial > 0 {
                notes.push(format!(
                    "right partial: {} record(s) excluded from metrics",
                    scorecard.partial
                ));
            }
        }
        rows.push(LeaderboardComparisonRowV1 {
            group_key: key,
            left_rank: left_scorecard.map(|scorecard| scorecard.rank),
            right_rank: right_scorecard.map(|scorecard| scorecard.rank),
            left_cell_id: left_scorecard.map(|scorecard| scorecard.sample.cell_id),
            right_cell_id: right_scorecard.map(|scorecard| scorecard.sample.cell_id),
            left_pareto: left_scorecard.and_then(|scorecard| scorecard.pareto),
            right_pareto: right_scorecard.and_then(|scorecard| scorecard.pareto),
            metrics,
            notes,
        });
    }
    let mut notes = comparison_notes("left", left);
    notes.extend(comparison_notes("right", right));
    notes.push(
        "comparison policy: unavailable/missing metrics produce null deltas, never fabricated zeros".to_owned(),
    );
    Ok(LeaderboardComparisonV1::Comparable {
        report: Box::new(LeaderboardComparisonReportV1 {
            schema: "vitagene.leaderboard-comparison".to_owned(),
            schema_version: 1,
            left_digest: left.digest.clone(),
            right_digest: right.digest.clone(),
            left: SnapshotIdentityV1 {
                world_id: left.world_id,
                branch_id: left.branch_id,
                tick: left.tick,
                state_hash: left.state_hash,
            },
            right: SnapshotIdentityV1 {
                world_id: right.world_id,
                branch_id: right.branch_id,
                tick: right.tick,
                state_hash: right.state_hash,
            },
            versions: left.versions.clone(),
            query: left.query.clone(),
            base_hz: left.base_hz,
            left_summary: left.summary.clone(),
            right_summary: right.summary.clone(),
            rows,
            notes,
        }),
    })
}

// ---------------------------------------------------------------------------
// Hall of Fame archive
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HallOfFameSnapshotRefV1 {
    pub digest: String,
    pub tick: u64,
    pub group: RankingGroup,
    pub sort: RankingMetric,
    pub rows: u32,
    pub total: u32,
    pub evicted: u64,
    pub truncated: bool,
    pub summary: LeaderboardSnapshotSummaryV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HallOfFameCategoryValueV1 {
    pub category: RankingMetric,
    pub unit: String,
    pub value: Option<u64>,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HallOfFameBestV1 {
    pub category: RankingMetric,
    pub unit: String,
    pub value: Option<u64>,
    /// `"available"` or `"Unavailable: <reason>"`.
    pub status: String,
    pub snapshot_digest: Option<String>,
    pub tick: Option<u64>,
    pub generation: Option<u32>,
    pub rank: Option<u32>,
    pub cell_id: Option<u64>,
    pub lineage_id: Option<u64>,
    pub genome: Option<GenomeRefV1>,
    pub partial_records: Option<u32>,
    pub right_censored_records: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HallOfFameEvolutionPointV1 {
    pub tick: u64,
    pub generation: u32,
    pub snapshot_digest: String,
    pub rows: u32,
    pub total: u32,
    pub evicted: u64,
    pub truncated: bool,
    pub summary: LeaderboardSnapshotSummaryV1,
    pub category_bests: Vec<HallOfFameCategoryValueV1>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HallOfFameBoardV1 {
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub versions: LeaderboardVersionsV1,
    pub query: LeaderboardSnapshotQueryV1,
    pub base_hz: u32,
    pub snapshot_count: u32,
    pub snapshots: Vec<HallOfFameSnapshotRefV1>,
    pub best_by_category: Vec<HallOfFameBestV1>,
    pub evolution: Vec<HallOfFameEvolutionPointV1>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HallOfFameArchiveV1 {
    pub schema: String,
    pub schema_version: u32,
    pub boards: Vec<HallOfFameBoardV1>,
}

type BoardKey = (
    WorldId,
    BranchId,
    LeaderboardVersionsV1,
    LeaderboardSnapshotQueryV1,
    u32,
);

fn snapshot_category_bests(snapshot: &LeaderboardSnapshotV1) -> Vec<HallOfFameCategoryValueV1> {
    let mut out = Vec::with_capacity(RankingMetric::ALL.len());
    for category in RankingMetric::ALL.iter().copied() {
        let mut best: Option<u64> = None;
        for row in &snapshot.rows {
            if let Some(value) = row.scorecard.key(category)
                && best.is_none_or(|current| value > current)
            {
                best = Some(value);
            }
        }
        let (value, status) = match best {
            Some(value) => (Some(value), "available".to_owned()),
            None => (
                None,
                format!(
                    "Unavailable: {}",
                    metric_unavailable_reason(category.name())
                ),
            ),
        };
        out.push(HallOfFameCategoryValueV1 {
            category,
            unit: metric_unit(category).to_owned(),
            value,
            status,
        });
    }
    out
}

fn snapshot_generation(snapshot: &LeaderboardSnapshotV1) -> u32 {
    snapshot
        .rows
        .iter()
        .map(|row| row.scorecard.max_depth)
        .max()
        .unwrap_or(0)
}

/// Aggregate snapshots into deterministic Hall of Fame boards grouped by
/// world/branch/versions/query/cadence, with best-by-category records and an
/// evolution timeline over ticks and generations.
pub fn build_hall_of_fame(
    snapshots: &[LeaderboardSnapshotV1],
) -> Result<HallOfFameArchiveV1, ProtocolError> {
    let mut grouped: BTreeMap<BoardKey, Vec<&LeaderboardSnapshotV1>> = BTreeMap::new();
    for snapshot in snapshots {
        snapshot.validate()?;
        grouped
            .entry((
                snapshot.world_id,
                snapshot.branch_id,
                snapshot.versions.clone(),
                snapshot.query.clone(),
                snapshot.base_hz,
            ))
            .or_default()
            .push(snapshot);
    }
    let mut boards = Vec::with_capacity(grouped.len());
    for ((world_id, branch_id, versions, query, base_hz), mut group) in grouped {
        group.sort_by(|left, right| {
            left.tick
                .cmp(&right.tick)
                .then_with(|| left.digest.cmp(&right.digest))
        });
        // Deduplicate identical snapshot digests deterministically.
        group.dedup_by(|left, right| left.digest == right.digest);
        let snapshots: Vec<&LeaderboardSnapshotV1> = group;

        let mut snapshot_refs = Vec::with_capacity(snapshots.len());
        let mut evolution = Vec::with_capacity(snapshots.len());
        for snapshot in &snapshots {
            snapshot_refs.push(HallOfFameSnapshotRefV1 {
                digest: snapshot.digest.clone(),
                tick: snapshot.tick,
                group: snapshot.query.group,
                sort: snapshot.query.sort,
                rows: snapshot.rows.len() as u32,
                total: snapshot.total,
                evicted: snapshot.evicted,
                truncated: snapshot.truncated,
                summary: snapshot.summary.clone(),
            });
            evolution.push(HallOfFameEvolutionPointV1 {
                tick: snapshot.tick,
                generation: snapshot_generation(snapshot),
                snapshot_digest: snapshot.digest.clone(),
                rows: snapshot.rows.len() as u32,
                total: snapshot.total,
                evicted: snapshot.evicted,
                truncated: snapshot.truncated,
                summary: snapshot.summary.clone(),
                category_bests: snapshot_category_bests(snapshot),
            });
        }

        let mut best_by_category = Vec::with_capacity(RankingMetric::ALL.len());
        for category in RankingMetric::ALL.iter().copied() {
            let mut best: Option<(u64, &LeaderboardSnapshotV1, &LeaderboardSnapshotRowV1)> = None;
            for snapshot in &snapshots {
                for row in &snapshot.rows {
                    let Some(value) = row.scorecard.key(category) else {
                        continue;
                    };
                    if best.is_none_or(|(current, _, _)| value > current) {
                        best = Some((value, snapshot, row));
                    }
                }
            }
            let unit = metric_unit(category).to_owned();
            match best {
                Some((value, snapshot, row)) => best_by_category.push(HallOfFameBestV1 {
                    category,
                    unit,
                    value: Some(value),
                    status: "available".to_owned(),
                    snapshot_digest: Some(snapshot.digest.clone()),
                    tick: Some(snapshot.tick),
                    generation: Some(row.scorecard.max_depth),
                    rank: Some(row.scorecard.rank),
                    cell_id: Some(row.scorecard.sample.cell_id),
                    lineage_id: Some(row.scorecard.sample.lineage_id),
                    genome: Some(row.scorecard.sample.genome.clone()),
                    partial_records: Some(row.scorecard.partial),
                    right_censored_records: Some(row.scorecard.living),
                }),
                None => best_by_category.push(HallOfFameBestV1 {
                    category,
                    unit,
                    value: None,
                    status: format!(
                        "Unavailable: {}",
                        metric_unavailable_reason(category.name())
                    ),
                    snapshot_digest: None,
                    tick: None,
                    generation: None,
                    rank: None,
                    cell_id: None,
                    lineage_id: None,
                    genome: None,
                    partial_records: None,
                    right_censored_records: None,
                }),
            }
        }
        boards.push(HallOfFameBoardV1 {
            world_id,
            branch_id,
            versions,
            query,
            base_hz,
            snapshot_count: snapshots.len() as u32,
            snapshots: snapshot_refs,
            best_by_category,
            evolution,
        });
    }
    Ok(HallOfFameArchiveV1 {
        schema: HALL_OF_FAME_SCHEMA.to_owned(),
        schema_version: HALL_OF_FAME_SCHEMA_VERSION,
        boards,
    })
}

/// Canonical deterministic JSON for a Hall of Fame archive.
pub fn hall_of_fame_to_json(archive: &HallOfFameArchiveV1) -> Result<String, ProtocolError> {
    let mut json = serde_json::to_string_pretty(archive)
        .map_err(|error| invalid(format!("failed to serialize hall of fame: {error}")))?;
    json.push('\n');
    Ok(json)
}
