use super::*;

impl ValueMode {
    pub(crate) const ALL: [ValueMode; 2] = [ValueMode::Raw, ValueMode::Displayed];
}

impl AnalyticsMetric {
    pub(crate) const fn id(self) -> &'static str {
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
}

impl AnalyticsChart {
    /// Deterministic multi-line golden dump for headless snapshot tests.
    pub(crate) fn golden_dump(&self, lang: Language) -> String {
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

impl EventLogFilter {
    pub(crate) const fn id(self) -> &'static str {
        match self {
            EventLogFilter::All => "all",
            EventLogFilter::Birth => "birth",
            EventLogFilter::Division => "division",
            EventLogFilter::Death => "death",
            EventLogFilter::Mutation => "mutation",
            EventLogFilter::HorizontalTransfer => "horizontal_transfer",
        }
    }
}

impl TimelineState {
    pub(crate) fn needs_refresh(&self) -> bool {
        self.refresh_needed
    }
}
