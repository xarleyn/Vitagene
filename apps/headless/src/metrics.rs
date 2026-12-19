//! Canonical metrics-series v1 export for headless runs.
//!
//! Raw integer/Q16.16 values are emitted unchanged; optional population
//! metrics are explicit JSON `null` with a matching `unavailable` reason at the
//! sample level, and metrics not produced by the scheduler are listed in
//! top-level `unavailable_metrics` with reasons instead of being omitted.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use vitagene_scheduler::Simulation;

/// Schema identifier for canonical metrics-series JSON.
pub const METRICS_SERIES_SCHEMA: &str = "vitagene.metrics-series";
/// Version of the metrics-series schema.
pub const METRICS_SERIES_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricsEngine {
    pub name: String,
    pub version: String,
    pub seed: u64,
    pub ticks: u64,
    pub state_hash_algorithm: String,
    pub state_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnavailableMetric {
    pub metric: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricsSample {
    pub tick: u64,
    pub cell_count: u32,
    pub organism_count: u32,
    pub unique_genomes: u32,
    pub median_birth_depth_raw: Option<i32>,
    pub median_birth_depth_x2: Option<u64>,
    pub p95_birth_depth_raw: Option<i32>,
    pub max_birth_depth: Option<u32>,
    pub mean_energy_raw: Option<i32>,
    pub median_energy_raw: Option<i32>,
    pub mean_age_ticks: Option<u64>,
    pub diversity_raw: Option<i32>,
    pub gini_simpson_raw: Option<i32>,
    pub shannon_entropy_bits_raw: Option<i32>,
    pub effective_genomes_raw: Option<i32>,
    pub largest_organism_size: Option<u32>,
    pub mean_organism_size_raw: Option<i32>,
    /// Reasons for every optional field serialized as `null` in this sample.
    pub unavailable: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricsSeries {
    pub schema: String,
    pub schema_version: u32,
    pub engine: MetricsEngine,
    pub sample_interval_ticks: u64,
    pub units: BTreeMap<String, String>,
    pub samples: Vec<MetricsSample>,
    pub unavailable_metrics: Vec<UnavailableMetric>,
}

/// Summary returned by [`validate_metrics_json`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetricsSummary {
    pub sample_count: u64,
    pub sample_interval_ticks: u64,
    pub last_tick: Option<u64>,
    pub last_cell_count: Option<u32>,
    pub null_fields_with_reasons: u64,
}

fn units_map() -> BTreeMap<String, String> {
    let entries = [
        ("tick", "ticks"),
        ("cell_count", "cells"),
        ("organism_count", "organisms"),
        ("unique_genomes", "genomes"),
        ("median_birth_depth_raw", "Q16.16 raw (birth depth)"),
        ("median_birth_depth_x2", "2x birth depth (integer)"),
        ("p95_birth_depth_raw", "Q16.16 raw (birth depth)"),
        ("max_birth_depth", "birth depth (integer)"),
        ("mean_energy_raw", "Q16.16 raw (energy units)"),
        ("median_energy_raw", "Q16.16 raw (energy units)"),
        ("mean_age_ticks", "ticks"),
        ("diversity_raw", "Q16.16 raw (ratio)"),
        ("gini_simpson_raw", "Q16.16 raw (dimensionless)"),
        ("shannon_entropy_bits_raw", "Q16.16 raw (bits)"),
        ("effective_genomes_raw", "Q16.16 raw (genome count)"),
        ("largest_organism_size", "cells"),
        ("mean_organism_size_raw", "Q16.16 raw (cells)"),
    ];
    entries
        .into_iter()
        .map(|(field, unit)| (field.to_owned(), unit.to_owned()))
        .collect()
}

fn unavailable_metrics() -> Vec<UnavailableMetric> {
    [
        (
            "chemical_potential_eta",
            "Unavailable: scheduler metrics-series does not expose a chemical-potential efficiency metric",
        ),
        (
            "chemotactic_index_ci",
            "Unavailable: chemotactic index is an experimental endpoint requiring sensor/action probes not exposed by headless",
        ),
        (
            "aggregate_confidence_intervals",
            "Unavailable: headless exports a single-run series; multi-seed aggregates/CI are outside this artifact",
        ),
    ]
    .into_iter()
    .map(|(metric, reason)| UnavailableMetric {
        metric: metric.to_owned(),
        reason: reason.to_owned(),
    })
    .collect()
}

fn reason_for_null(field: &str) -> String {
    format!("Unavailable: no living cells at sample tick (field `{field}` is undefined/empty)")
}

/// Builds the canonical metrics series from the finished simulation.
pub fn build_metrics_series(sim: &Simulation) -> MetricsSeries {
    let series = sim.metrics();
    let rows = series.rows();
    let mut samples = Vec::with_capacity(rows.len());
    for row in rows {
        let mut unavailable = BTreeMap::new();
        macro_rules! note {
            ($name:literal, $value:expr) => {
                if $value.is_none() {
                    unavailable.insert($name.to_owned(), reason_for_null($name));
                }
            };
        }
        note!("median_birth_depth_raw", row.median_birth_depth);
        note!("median_birth_depth_x2", row.median_birth_depth_x2);
        note!("p95_birth_depth_raw", row.p95_birth_depth);
        note!("max_birth_depth", row.max_birth_depth);
        note!("mean_energy_raw", row.mean_energy);
        note!("median_energy_raw", row.median_energy);
        note!("mean_age_ticks", row.mean_age);
        note!("diversity_raw", row.diversity);
        note!("gini_simpson_raw", row.gini_simpson);
        note!("shannon_entropy_bits_raw", row.shannon_entropy);
        note!("effective_genomes_raw", row.effective_genomes);
        note!("largest_organism_size", row.largest_organism_size);
        note!("mean_organism_size_raw", row.mean_organism_size);
        samples.push(MetricsSample {
            tick: row.tick.get(),
            cell_count: row.cell_count,
            organism_count: row.organism_count,
            unique_genomes: row.unique_genomes,
            median_birth_depth_raw: row.median_birth_depth.map(|value| value.raw()),
            median_birth_depth_x2: row.median_birth_depth_x2,
            p95_birth_depth_raw: row.p95_birth_depth.map(|value| value.raw()),
            max_birth_depth: row.max_birth_depth,
            mean_energy_raw: row.mean_energy.map(|value| value.raw()),
            median_energy_raw: row.median_energy.map(|value| value.raw()),
            mean_age_ticks: row.mean_age,
            diversity_raw: row.diversity.map(|value| value.raw()),
            gini_simpson_raw: row.gini_simpson.map(|value| value.raw()),
            shannon_entropy_bits_raw: row.shannon_entropy.map(|value| value.raw()),
            effective_genomes_raw: row.effective_genomes.map(|value| value.raw()),
            largest_organism_size: row.largest_organism_size,
            mean_organism_size_raw: row.mean_organism_size.map(|value| value.raw()),
            unavailable,
        });
    }
    MetricsSeries {
        schema: METRICS_SERIES_SCHEMA.to_owned(),
        schema_version: METRICS_SERIES_SCHEMA_VERSION,
        engine: MetricsEngine {
            name: "vitagene-headless".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            seed: sim.config().seed,
            ticks: sim.tick().get(),
            state_hash_algorithm: "blake3-256".to_owned(),
            state_hash: sim.state_hash_hex(),
        },
        sample_interval_ticks: series.sample_interval_ticks(),
        units: units_map(),
        samples,
        unavailable_metrics: unavailable_metrics(),
    }
}

/// Canonical deterministic pretty JSON with a trailing newline.
pub fn metrics_to_json(series: &MetricsSeries) -> Result<String, String> {
    let mut json = serde_json::to_string_pretty(series)
        .map_err(|error| format!("failed to serialize metrics series: {error}"))?;
    json.push('\n');
    Ok(json)
}

/// Validate schema/version/ordering and explicit-null reasons of a metrics
/// series file during artifact verification.
pub fn validate_metrics_json(text: &str) -> Result<MetricsSummary, String> {
    let series: MetricsSeries =
        serde_json::from_str(text).map_err(|error| format!("invalid metrics JSON: {error}"))?;
    if series.schema != METRICS_SERIES_SCHEMA {
        return Err(format!(
            "metrics schema mismatch: expected {METRICS_SERIES_SCHEMA}, got {}",
            series.schema
        ));
    }
    if series.schema_version != METRICS_SERIES_SCHEMA_VERSION {
        return Err(format!(
            "unsupported metrics schema_version {}",
            series.schema_version
        ));
    }
    let mut previous_tick: Option<u64> = None;
    let mut null_fields_with_reasons = 0u64;
    for sample in &series.samples {
        if let Some(previous) = previous_tick
            && sample.tick <= previous
        {
            return Err(format!(
                "metrics samples are not strictly increasing by tick ({} after {previous})",
                sample.tick
            ));
        }
        previous_tick = Some(sample.tick);
        let nullable = [
            (
                "median_birth_depth_raw",
                sample.median_birth_depth_raw.is_none(),
            ),
            (
                "median_birth_depth_x2",
                sample.median_birth_depth_x2.is_none(),
            ),
            ("p95_birth_depth_raw", sample.p95_birth_depth_raw.is_none()),
            ("max_birth_depth", sample.max_birth_depth.is_none()),
            ("mean_energy_raw", sample.mean_energy_raw.is_none()),
            ("median_energy_raw", sample.median_energy_raw.is_none()),
            ("mean_age_ticks", sample.mean_age_ticks.is_none()),
            ("diversity_raw", sample.diversity_raw.is_none()),
            ("gini_simpson_raw", sample.gini_simpson_raw.is_none()),
            (
                "shannon_entropy_bits_raw",
                sample.shannon_entropy_bits_raw.is_none(),
            ),
            (
                "effective_genomes_raw",
                sample.effective_genomes_raw.is_none(),
            ),
            (
                "largest_organism_size",
                sample.largest_organism_size.is_none(),
            ),
            (
                "mean_organism_size_raw",
                sample.mean_organism_size_raw.is_none(),
            ),
        ];
        for (field, is_null) in nullable {
            if is_null {
                null_fields_with_reasons += 1;
                let reason = sample.unavailable.get(field).ok_or_else(|| {
                    format!(
                        "metrics sample at tick {} has null `{field}` without an unavailable reason",
                        sample.tick
                    )
                })?;
                if reason.trim().is_empty() {
                    return Err(format!(
                        "metrics sample at tick {} has empty unavailable reason for `{field}`",
                        sample.tick
                    ));
                }
            }
        }
        for field in series.units.keys() {
            if !matches!(
                field.as_str(),
                "tick"
                    | "cell_count"
                    | "organism_count"
                    | "unique_genomes"
                    | "median_birth_depth_raw"
                    | "median_birth_depth_x2"
                    | "p95_birth_depth_raw"
                    | "max_birth_depth"
                    | "mean_energy_raw"
                    | "median_energy_raw"
                    | "mean_age_ticks"
                    | "diversity_raw"
                    | "gini_simpson_raw"
                    | "shannon_entropy_bits_raw"
                    | "effective_genomes_raw"
                    | "largest_organism_size"
                    | "mean_organism_size_raw"
            ) {
                return Err(format!("metrics units contains unknown field `{field}`"));
            }
        }
    }
    Ok(MetricsSummary {
        sample_count: series.samples.len() as u64,
        sample_interval_ticks: series.sample_interval_ticks,
        last_tick: series.samples.last().map(|sample| sample.tick),
        last_cell_count: series.samples.last().map(|sample| sample.cell_count),
        null_fields_with_reasons,
    })
}
