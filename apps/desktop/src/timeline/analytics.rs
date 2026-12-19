#[allow(unused_imports)]
use super::*;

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

pub(super) const SPARK_CHARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

pub(super) fn spacing_gaps(samples: &[AnalyticsSampleV1]) -> (Option<u64>, Vec<(u64, u64)>) {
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
