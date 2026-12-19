//! Persisted, canonical leaderboard snapshot artifacts (VIT-143, ADR-0021).
//!
//! A [`LeaderboardSnapshotV1`] records one read-only leaderboard query result
//! bound to a committed simulation snapshot. It is an archival/export DTO: it
//! is never written into checkpoints, `.vgo`/`.vgs` containers, `ObjectKind`
//! or `state_hash`, and building one never consumes simulation RNG.
//!
//! The canonical serialization is deterministic pretty JSON with a trailing
//! newline. `digest` is `BLAKE3(canonical_json_with_empty_digest)` in
//! lowercase hex, mirroring the experiment-bundle convention. The digest
//! checks integrity, not authorship (ADR-0021). Importers must accept only
//! byte-canonical JSON and re-verify the digest; artwork metadata and
//! binding to sidecar jobs live in `vitagene-persistence`.
//!
//! The archive carries the query filters/sort, top-N rows with explicit
//! career references and aggregates, the compatible-version table
//! (ruleset/ISA/palette/phenotype/fitness profile) used for cross-run
//! comparison and the honest censoring/partial/eviction counters.

use serde::{Deserialize, Serialize};

use crate::career::CellCareerSummary;
use crate::ids::{BranchId, Digest, WorldId};
use crate::sim::{GenomeRefV1, SnapshotRefV1};
use crate::sim_v2_queries::{
    FITNESS_VERSION, FitnessMetricsV1, LEADERBOARD_MINOR, LifeFilter, MAX_LEADERBOARD_PAGE,
    MAX_LEADERBOARD_SCAN, RankingGroup, RankingMetric, ScorecardV1,
    VISUAL_PHENOTYPE_SCHEMA_VERSION,
};
use crate::{ProtocolError, V2_SCHEMA_VERSION};

/// Schema identifier for canonical leaderboard snapshots.
pub const LEADERBOARD_SNAPSHOT_SCHEMA: &str = "vitagene.leaderboard-snapshot";
/// Version of the canonical leaderboard snapshot schema.
pub const LEADERBOARD_SNAPSHOT_SCHEMA_VERSION: u32 = 1;
/// Schema identifier for leaderboard export documents (JSON/CSV/Markdown).
pub const LEADERBOARD_EXPORT_SCHEMA: &str = "vitagene.leaderboard-export";
/// Version of leaderboard export documents.
pub const LEADERBOARD_EXPORT_SCHEMA_VERSION: u32 = 1;
/// Schema identifier for Hall of Fame archives.
pub const HALL_OF_FAME_SCHEMA: &str = "vitagene.hall-of-fame";
/// Version of Hall of Fame archives.
pub const HALL_OF_FAME_SCHEMA_VERSION: u32 = 1;

fn invalid(message: impl Into<String>) -> ProtocolError {
    ProtocolError::InvalidPayload(message.into())
}

/// Compatibility-relevant versions captured with a leaderboard snapshot.
///
/// Cross-world/branch/seed comparisons require equality of every field. The
/// archive accepts nonzero historical/future values structurally so an
/// incompatible snapshot can still be imported and reported as
/// `Incomparable` instead of silently diffed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardVersionsV1 {
    pub ruleset_version: u32,
    pub ruleset_hash: Digest,
    pub isa_version: u32,
    /// Source simulator snapshot schema version (currently v2 = 2).
    pub snapshot_schema_version: u16,
    /// Visual phenotype palette version used for presentation metadata.
    pub palette_version: u16,
    /// Visual phenotype schema version.
    pub phenotype_schema_version: u16,
    /// Career fitness/profile formula version (`FITNESS_VERSION`).
    pub fitness_version: u16,
    /// Read-only leaderboard protocol minor version (`0x400B..=0x400D`).
    pub leaderboard_protocol_minor: u16,
}

impl LeaderboardVersionsV1 {
    /// Versions of the current repository engine that produced a v2 snapshot.
    pub fn current(
        ruleset_version: u32,
        ruleset_hash: Digest,
        isa_version: u32,
        palette_version: u16,
    ) -> Self {
        Self {
            ruleset_version,
            ruleset_hash,
            isa_version,
            snapshot_schema_version: V2_SCHEMA_VERSION,
            palette_version,
            phenotype_schema_version: VISUAL_PHENOTYPE_SCHEMA_VERSION,
            fitness_version: FITNESS_VERSION,
            leaderboard_protocol_minor: LEADERBOARD_MINOR,
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.ruleset_version == 0
            || self.isa_version == 0
            || self.snapshot_schema_version == 0
            || self.palette_version == 0
            || self.phenotype_schema_version == 0
            || self.fitness_version == 0
            || self.leaderboard_protocol_minor == 0
        {
            return Err(invalid(
                "leaderboard snapshot versions must all be non-zero",
            ));
        }
        Ok(())
    }
}

/// Serializable query descriptor captured by a snapshot (without ephemeral
/// cursor or snapshot binding, which live at the snapshot level).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardSnapshotQueryV1 {
    pub group: RankingGroup,
    pub life: LifeFilter,
    pub cell_id: Option<u64>,
    pub genome: Option<GenomeRefV1>,
    pub lineage: Option<u64>,
    pub from_tick: u64,
    pub to_tick: Option<u64>,
    pub min_age: u64,
    pub min_observations: u32,
    pub sort: RankingMetric,
    pub descending: bool,
    pub pareto_x: RankingMetric,
    pub pareto_y: RankingMetric,
    /// Maximum rows retained in this snapshot (the request page limit).
    pub top_n: u32,
}

impl LeaderboardSnapshotQueryV1 {
    /// Convert a protocol query DTO into the archival descriptor.
    pub fn from_query(query: &crate::sim_v2_queries::LeaderboardQueryV1) -> Self {
        Self {
            group: query.group,
            life: query.life,
            cell_id: query.cell_id,
            genome: query.genome.clone(),
            lineage: query.lineage,
            from_tick: query.from_tick,
            to_tick: query.to_tick,
            min_age: query.min_age,
            min_observations: query.min_observations,
            sort: query.sort,
            descending: query.descending,
            pareto_x: query.pareto_x,
            pareto_y: query.pareto_y,
            top_n: query.page.limit,
        }
    }

    pub fn validate(&self, snapshot_tick: u64) -> Result<(), ProtocolError> {
        if !(1..=MAX_LEADERBOARD_PAGE as u32).contains(&self.top_n) {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "leaderboard.snapshot.query.top_n",
                actual: u64::from(self.top_n),
                limit: MAX_LEADERBOARD_PAGE as u64,
            });
        }
        let end = self.to_tick.unwrap_or(snapshot_tick);
        if self.from_tick > end
            || end > snapshot_tick
            || self.min_observations == 0
            || self.top_n == 0
        {
            return Err(invalid("invalid leaderboard snapshot query bounds"));
        }
        Ok(())
    }
}

/// Explicit reference to the canonical career record represented by a row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardCareerRefV1 {
    pub cell_id: u64,
    pub genome: GenomeRefV1,
    pub lineage_id: u64,
    pub parent: Option<u64>,
    pub birth_depth: u32,
    pub birth_tick: u64,
    pub death_tick: Option<u64>,
}

impl LeaderboardCareerRefV1 {
    pub fn from_sample(sample: &CellCareerSummary) -> Self {
        Self {
            cell_id: sample.cell_id,
            genome: sample.genome.clone(),
            lineage_id: sample.lineage_id,
            parent: sample.parent,
            birth_depth: sample.birth_depth,
            birth_tick: sample.birth_tick,
            death_tick: sample.death.map(|(tick, _)| tick),
        }
    }

    fn validate_against(&self, sample: &CellCareerSummary) -> Result<(), ProtocolError> {
        if self.cell_id != sample.cell_id
            || self.genome != sample.genome
            || self.lineage_id != sample.lineage_id
            || self.parent != sample.parent
            || self.birth_depth != sample.birth_depth
            || self.birth_tick != sample.birth_tick
            || self.death_tick != sample.death.map(|(tick, _)| tick)
        {
            return Err(invalid(
                "leaderboard snapshot career_ref does not match its scorecard sample",
            ));
        }
        Ok(())
    }
}

/// One ranked leaderboard row: the canonical protocol scorecard plus its
/// explicit career reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardSnapshotRowV1 {
    pub career_ref: LeaderboardCareerRefV1,
    pub scorecard: ScorecardV1,
}

/// Aggregate counters over the emitted top-N rows (never inferred zeros).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardSnapshotSummaryV1 {
    pub rows: u32,
    pub living_records: u64,
    pub dead_records: u64,
    /// Records that started observation after birth (`observed_from > birth_tick`).
    pub partial_records: u64,
    /// Right-censored records: living at the snapshot tick (`living_records`).
    pub right_censored_records: u64,
    pub pareto_front_rows: u32,
    pub total_ticks: u64,
    pub max_age: u64,
    pub max_depth: u32,
}

impl LeaderboardSnapshotSummaryV1 {
    fn from_rows(rows: &[LeaderboardSnapshotRowV1]) -> Self {
        let mut summary = Self {
            rows: u32::try_from(rows.len()).unwrap_or(u32::MAX),
            ..Self::default()
        };
        for row in rows {
            let scorecard = &row.scorecard;
            summary.living_records = summary
                .living_records
                .saturating_add(u64::from(scorecard.living));
            summary.dead_records = summary
                .dead_records
                .saturating_add(u64::from(scorecard.dead));
            summary.partial_records = summary
                .partial_records
                .saturating_add(u64::from(scorecard.partial));
            if scorecard.pareto == Some(true) {
                summary.pareto_front_rows = summary.pareto_front_rows.saturating_add(1);
            }
            summary.total_ticks = summary.total_ticks.saturating_add(scorecard.total_ticks);
            summary.max_age = summary.max_age.max(scorecard.max_age);
            summary.max_depth = summary.max_depth.max(scorecard.max_depth);
        }
        summary.right_censored_records = summary.living_records;
        summary
    }
}

/// Canonical archived leaderboard snapshot (`vitagene.leaderboard-snapshot` v1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaderboardSnapshotV1 {
    pub schema: String,
    pub schema_version: u32,
    /// BLAKE3 hex of the canonical JSON body with `digest = ""`.
    pub digest: String,
    pub world_id: WorldId,
    pub branch_id: BranchId,
    pub tick: u64,
    pub state_hash: Digest,
    pub snapshot_ref: SnapshotRefV1,
    pub versions: LeaderboardVersionsV1,
    pub query: LeaderboardSnapshotQueryV1,
    pub base_hz: u32,
    pub total: u32,
    pub evicted: u64,
    pub truncated: bool,
    pub summary: LeaderboardSnapshotSummaryV1,
    pub rows: Vec<LeaderboardSnapshotRowV1>,
}

impl LeaderboardSnapshotV1 {
    /// Create a snapshot with an empty digest ready for [`Self::seal`].
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        world_id: WorldId,
        branch_id: BranchId,
        tick: u64,
        state_hash: Digest,
        snapshot_ref: SnapshotRefV1,
        versions: LeaderboardVersionsV1,
        query: LeaderboardSnapshotQueryV1,
        base_hz: u32,
        total: u32,
        evicted: u64,
        rows: Vec<LeaderboardSnapshotRowV1>,
    ) -> Self {
        let truncated = total > rows.len() as u32;
        let summary = LeaderboardSnapshotSummaryV1::from_rows(&rows);
        Self {
            schema: LEADERBOARD_SNAPSHOT_SCHEMA.to_owned(),
            schema_version: LEADERBOARD_SNAPSHOT_SCHEMA_VERSION,
            digest: String::new(),
            world_id,
            branch_id,
            tick,
            state_hash,
            snapshot_ref,
            versions,
            query,
            base_hz,
            total,
            evicted,
            truncated,
            summary,
            rows,
        }
    }

    /// Compute the BLAKE3 hex digest of the canonical body with an empty
    /// digest field. Does not require `self.digest` to be valid yet.
    pub fn compute_digest(&self) -> Result<String, ProtocolError> {
        let mut body = self.clone();
        body.digest.clear();
        let json = serde_json::to_string_pretty(&body).map_err(|error| {
            invalid(format!("failed to serialize leaderboard snapshot: {error}"))
        })?;
        Ok(blake3::hash(format!("{json}\n").as_bytes())
            .to_hex()
            .to_string())
    }

    /// Fill `digest` from the canonical body and validate the result.
    pub fn seal(&mut self) -> Result<(), ProtocolError> {
        let digest = self.compute_digest()?;
        self.digest = digest;
        self.validate()
    }

    /// Seal a snapshot under construction and return it.
    pub fn sealed(mut self) -> Result<Self, ProtocolError> {
        self.seal()?;
        Ok(self)
    }

    /// Verify that `digest` is well-formed lowercase BLAKE3 hex and matches
    /// the canonical body, without performing structural validation.
    pub fn verify_digest(&self) -> Result<(), ProtocolError> {
        let expected = Digest::from_hex(&self.digest)?;
        if expected.to_hex() != self.digest {
            return Err(invalid(
                "leaderboard snapshot digest must be lowercase canonical hex",
            ));
        }
        let actual = self.compute_digest()?;
        let actual_digest = Digest::from_hex(&actual)?;
        if expected != actual_digest {
            return Err(ProtocolError::DigestMismatch {
                expected,
                actual: actual_digest,
            });
        }
        Ok(())
    }

    /// Validate schema, digest, bindings, query, rows and aggregates.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.schema != LEADERBOARD_SNAPSHOT_SCHEMA {
            return Err(invalid(format!(
                "unsupported leaderboard snapshot schema {:?}",
                self.schema
            )));
        }
        if self.schema_version != LEADERBOARD_SNAPSHOT_SCHEMA_VERSION {
            return Err(ProtocolError::UnsupportedMessageSchemaVersion {
                message: "leaderboard_snapshot",
                version: u16::try_from(self.schema_version).unwrap_or(u16::MAX),
            });
        }
        self.verify_digest()?;
        self.versions.validate()?;
        self.snapshot_ref.validate()?;
        if self.snapshot_ref.branch_id != self.branch_id || self.snapshot_ref.tick != self.tick {
            return Err(invalid(
                "leaderboard snapshot_ref branch/tick does not match snapshot",
            ));
        }
        self.query.validate(self.tick)?;
        if self.base_hz == 0 {
            return Err(invalid("leaderboard snapshot base_hz must be non-zero"));
        }
        if self.rows.len() > self.query.top_n as usize
            || self.rows.len() > MAX_LEADERBOARD_PAGE
            || self.total as usize > MAX_LEADERBOARD_SCAN
        {
            return Err(invalid("leaderboard snapshot exceeds row/scan limits"));
        }
        let expected_rows = (self.total as usize).min(self.query.top_n as usize);
        if self.rows.len() != expected_rows
            || self.truncated != (self.total as usize > self.rows.len())
        {
            return Err(invalid(
                "leaderboard snapshot total/truncated/rows are inconsistent",
            ));
        }
        for (index, row) in self.rows.iter().enumerate() {
            row.career_ref.validate_against(&row.scorecard.sample)?;
            row.scorecard.sample.validate(self.tick)?;
            let scorecard = &row.scorecard;
            let n = scorecard
                .living
                .checked_add(scorecard.dead)
                .ok_or_else(|| invalid("leaderboard scorecard record count overflow"))?;
            if n == 0
                || n as usize > MAX_LEADERBOARD_SCAN
                || scorecard.partial > n
                || scorecard.rank != u32::try_from(index + 1).unwrap_or(u32::MAX)
                || scorecard.rank > self.total
                || scorecard.median_age > scorecard.max_age
                || scorecard.max_age > scorecard.total_ticks
                || (scorecard.dead == 0 && scorecard.metrics.lifespan_ticks.is_some())
                || scorecard.preview.is_some()
            {
                return Err(invalid(format!(
                    "invalid leaderboard snapshot row at index {index}"
                )));
            }
        }
        if self.summary != LeaderboardSnapshotSummaryV1::from_rows(&self.rows) {
            return Err(invalid(
                "leaderboard snapshot summary does not match its rows",
            ));
        }
        Ok(())
    }

    /// Canonical deterministic JSON (pretty, struct field order, trailing
    /// newline). Requires a valid sealed snapshot.
    pub fn to_canonical_json(&self) -> Result<String, ProtocolError> {
        self.validate()?;
        let mut json = serde_json::to_string_pretty(self).map_err(|error| {
            invalid(format!("failed to serialize leaderboard snapshot: {error}"))
        })?;
        json.push('\n');
        Ok(json)
    }

    /// Parse and verify byte-canonical JSON. Non-canonical formatting, unknown
    /// fields, malformed digests and tampered content are rejected.
    pub fn from_canonical_json(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let text = std::str::from_utf8(bytes)
            .map_err(|error| invalid(format!("leaderboard snapshot is not UTF-8: {error}")))?;
        let snapshot: Self = serde_json::from_str(text).map_err(|error| {
            invalid(format!(
                "failed to parse leaderboard snapshot JSON: {error}"
            ))
        })?;
        snapshot.validate()?;
        let canonical = snapshot.to_canonical_json()?;
        if canonical != text {
            return Err(invalid(
                "leaderboard snapshot JSON is not in canonical byte form",
            ));
        }
        Ok(snapshot)
    }
}

impl LeaderboardSnapshotQueryV1 {
    /// Convenience: build a default query descriptor for a snapshot builder
    /// or CLI caller. Uses cells, all life, full history, age descending and
    /// the default Pareto axes (Efficiency vs Reproduction).
    pub fn default_cells() -> Self {
        Self {
            group: RankingGroup::Cells,
            life: LifeFilter::All,
            cell_id: None,
            genome: None,
            lineage: None,
            from_tick: 0,
            to_tick: None,
            min_age: 0,
            min_observations: 1,
            sort: RankingMetric::Age,
            descending: true,
            pareto_x: RankingMetric::Efficiency,
            pareto_y: RankingMetric::Reproduction,
            top_n: 256,
        }
    }
}

/// Convenience: expose fitness metrics by reference without consuming them.
pub fn scorecard_metrics(scorecard: &ScorecardV1) -> &FitnessMetricsV1 {
    &scorecard.metrics
}

/// Convenience: metrics unit name for a metric identifier.
pub const fn metric_unit(metric: RankingMetric) -> &'static str {
    match metric {
        RankingMetric::Longevity => "ticks",
        RankingMetric::Efficiency => "ratio_q16.16",
        RankingMetric::Reproduction => "offspring_per_second_q16.16",
        RankingMetric::Foraging => "ratio_q16.16",
        RankingMetric::Defense => "ratio_q16.16",
        RankingMetric::Innovation => "events_per_second_q16.16",
        RankingMetric::EnergyRate => "energy_raw_per_second_q16.16",
        RankingMetric::MatterRate => "matter_raw_per_second_q16.16",
        RankingMetric::Offspring => "offspring",
        RankingMetric::Actions => "count",
        RankingMetric::Mutations => "count",
        RankingMetric::MatterEfficiency => "ratio_q16.16",
        RankingMetric::Age => "ticks",
    }
}
