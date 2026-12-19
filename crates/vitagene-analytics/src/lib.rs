//! Vitagene analytics subsystem: pure observations, fixed-point population
//! metrics, bounded time series, analytical species clustering and stateful
//! milestone detectors.
//!
//! The crate uses core identifiers, protocol observation DTOs and Q16.16
//! fixed-point arithmetic. It is a pure library with no I/O and no floating
//! point in stored metrics; all deterministic outputs use sorted vectors or
//! `BTreeMap`s.

#![forbid(unsafe_code)]

mod derived;
mod differentiation;
pub mod fitness;
pub mod leaderboard_archive;
mod metrics;
mod milestones;
mod observation;
mod species;

pub use derived::{
    LifespanObservation, LifespanStats, OrganismComplexity, effective_type_count,
    energy_efficiency, lifespan_stats, organism_complexity, reproduction_rate,
    shannon_entropy_bits,
};
pub use differentiation::{DifferentiationMarker, differentiation_marker};
pub use fitness::{
    DEFAULT_PARETO_AXES, ParetoAxes, career_age_ticks, career_observed_ticks, metric_key,
    metrics_for_career, metrics_for_group, pareto_flags, pareto_flags_from_keys,
    pareto_flags_metrics, pareto_keys, scorecard_pareto_keys,
};
pub use leaderboard_archive::{
    CompatibilityMismatchV1, HallOfFameArchiveV1, HallOfFameBestV1, HallOfFameBoardV1,
    HallOfFameCategoryValueV1, HallOfFameEvolutionPointV1, HallOfFameSnapshotRefV1,
    LeaderboardComparisonReportV1, LeaderboardComparisonRowV1, LeaderboardComparisonV1,
    LeaderboardExportCensoringV1, LeaderboardExportCounterV1, LeaderboardExportDocumentV1,
    LeaderboardExportFormat, LeaderboardExportMetricV1, LeaderboardExportRowV1,
    LeaderboardMetricDeltaV1, LeaderboardSnapshotBuildParams, METRIC_SPECS, MetricDerivedKind,
    MetricSpec, SnapshotIdentityV1, build_export_document, build_hall_of_fame,
    build_leaderboard_snapshot, compare_snapshots, export_leaderboard, export_units,
    format_q16_unsigned, hall_of_fame_to_json, snapshot_group_key,
};
pub use metrics::{
    DEFAULT_SAMPLE_INTERVAL_TICKS, MetricRow, MetricsTimeSeries, OrganismSizeStats,
    PopulationMetrics,
};
pub use milestones::{
    CategoryCaps, CooldownState, CrashDetectorState, DEFAULT_COOLDOWN_TICKS,
    DEFAULT_CRASH_COOLDOWN_TICKS, DEFAULT_CRASH_DROP_PERCENT, DEFAULT_CRASH_MIN_BASELINE,
    DEFAULT_CRASH_REARM_PERCENT, DEFAULT_CRASH_REARM_SAMPLES, DEFAULT_CRASH_SAMPLE_INTERVAL_TICKS,
    DEFAULT_CRASH_WINDOW_SAMPLES, DEFAULT_CRASH_WINDOW_TICKS, DEFAULT_GENERATION_STEP,
    DEFAULT_MULTICELLULAR_MIN_CELLS, DEFAULT_MULTICELLULAR_SUSTAIN_TICKS,
    DEFAULT_NEW_LINEAGE_DISTANCE_THRESHOLD, DEFAULT_NEW_LINEAGE_MIN_DESCENDANTS,
    DEFAULT_NEW_LINEAGE_MIN_VERTICAL_TRANSMISSIONS, DEFAULT_NEW_LINEAGE_NOVELTY_THRESHOLD,
    DEFAULT_NEW_LINEAGE_PERSISTENCE_TICKS, DetectorConfig, DetectorState, ExtinctionDetectorState,
    GenerationDetectorState, LineageNoveltyStreak, MilestoneCategory, MilestoneDetector,
    MilestoneEvent, MilestoneMetrics, MilestoneReason, MulticellularDetectorState,
    MulticellularObservation, MulticellularStreak, NewLineageDetectorState, NewLineageObservation,
    ONCE_CAP,
};
pub use observation::{
    CellObservation, FieldTotal, PopulationSample, WorldObservation, canonicalize_field_totals,
};
pub use species::{
    DEFAULT_MAX_BEHAVIOR_FLAG_BIT_DELTA, DEFAULT_MAX_CELL_SIZE_DELTA, DEFAULT_MAX_ENERGY_DELTA,
    DEFAULT_MAX_GENE_COUNT_DELTA, DEFAULT_MAX_GENOME_LENGTH_DELTA,
    DEFAULT_MAX_INSTRUCTION_HASH_BIT_DELTA, GenomeSketch, PhenotypeSignature, SpeciesCluster,
    SpeciesClustering, SpeciesObservation, SpeciesProfile, SpeciesThresholds, cluster_species,
};
