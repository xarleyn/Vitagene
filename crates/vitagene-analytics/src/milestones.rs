//! Milestone detectors with snapshot-friendly persisted state.
//!
//! Detectors only consume explicit observations and emit data (`MilestoneEvent`);
//! they never write files or mutate the simulation. `DetectorState` holds all
//! high-water marks, rolling baselines, cooldowns, caps and once-only flags so a
//! reload cannot duplicate already-emitted milestones.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use vitagene_core::{Fx, OrganismId, Tick};

use crate::metrics::depth_summary;

/// Default generation threshold step in birth-depth units.
pub const DEFAULT_GENERATION_STEP: u32 = 100;
/// Default rolling baseline window for population-crash detection (ticks).
pub const DEFAULT_CRASH_WINDOW_TICKS: u64 = 600;
/// Default crash threshold: a drop of at least 80% from the rolling baseline.
pub const DEFAULT_CRASH_DROP_PERCENT: u32 = 80;
/// Default cooldown for non-critical milestones (ticks).
pub const DEFAULT_COOLDOWN_TICKS: u64 = 1000;
/// Default minimum connected cell count for a multicellular organism.
pub const DEFAULT_MULTICELLULAR_MIN_CELLS: u32 = 4;
/// Default sustained duration for stable multicellularity (ticks).
pub const DEFAULT_MULTICELLULAR_SUSTAIN_TICKS: u64 = 1000;
/// Default novelty threshold for new-lineage detection.
pub const DEFAULT_NEW_LINEAGE_NOVELTY_THRESHOLD: Fx = Fx::HALF;
/// Default persistence window for new-lineage novelty (ticks).
pub const DEFAULT_NEW_LINEAGE_PERSISTENCE_TICKS: u64 = 1000;
/// Default per-category cap for once-only categories.
pub const ONCE_CAP: u32 = 1;

/// Milestone categories used for cooldowns, caps and coalescing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MilestoneCategory {
    /// Median birth-depth high-water threshold crossed.
    Generation,
    /// Population dropped sharply from its rolling baseline.
    PopulationCrash,
    /// Population reached zero after previously being non-empty.
    Extinction,
    /// First stable multicellular lineage confirmed.
    Multicellular,
    /// A novel lineage persisted past the novelty window.
    NewLineage,
}

impl MilestoneCategory {
    /// Stable snake_case name.
    pub const fn as_str(self) -> &'static str {
        match self {
            MilestoneCategory::Generation => "generation",
            MilestoneCategory::PopulationCrash => "population_crash",
            MilestoneCategory::Extinction => "extinction",
            MilestoneCategory::Multicellular => "multicellular",
            MilestoneCategory::NewLineage => "new_lineage",
        }
    }

    /// Critical categories bypass cooldown (but still obey once/caps).
    pub const fn is_critical(self) -> bool {
        matches!(
            self,
            MilestoneCategory::Extinction | MilestoneCategory::Multicellular
        )
    }
}

impl std::fmt::Display for MilestoneCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Structured reason(s) carried by a milestone event.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum MilestoneReason {
    /// Median birth depth reached a new multiple of the generation step.
    GenerationThreshold {
        /// Highest crossed threshold (`level * generation_step`).
        threshold: u32,
        /// Median birth depth that triggered the crossing.
        median_birth_depth: Fx,
        /// Optional per-lineage identifier; `None` means the whole population.
        lineage_id: Option<u64>,
    },
    /// Population fell by at least the configured percentage from its rolling baseline.
    PopulationCrash {
        /// Rolling baseline population before this observation.
        baseline: u32,
        /// Current population.
        population: u32,
        /// Actual integer drop percentage from the baseline.
        drop_percent: u32,
    },
    /// Population reached zero after having been non-empty.
    Extinction {
        /// Last non-zero population observed before extinction.
        last_population: u32,
    },
    /// A connected organism with enough cells persisted long enough and reproduced multicellularly.
    FirstStableMulticellularLineage {
        /// Organism that satisfied the stability conditions.
        organism_id: OrganismId,
        /// Maximum connected cell count observed during the sustained streak.
        cell_count: u32,
        /// Duration of the qualifying sustained streak in ticks.
        sustained_ticks: u64,
        /// Explicit multicellular reproduction signal was observed.
        reproduced: bool,
    },
    /// A novel lineage stayed above the novelty threshold for the persistence window.
    NewLineage {
        /// Caller-provided lineage key.
        lineage_id: u64,
        /// Latest novelty score during the persistence window.
        novelty: Fx,
        /// Duration above the threshold in ticks.
        sustained_ticks: u64,
    },
}

impl MilestoneReason {
    /// Category of this reason.
    pub const fn category(&self) -> MilestoneCategory {
        match self {
            MilestoneReason::GenerationThreshold { .. } => MilestoneCategory::Generation,
            MilestoneReason::PopulationCrash { .. } => MilestoneCategory::PopulationCrash,
            MilestoneReason::Extinction { .. } => MilestoneCategory::Extinction,
            MilestoneReason::FirstStableMulticellularLineage { .. } => {
                MilestoneCategory::Multicellular
            }
            MilestoneReason::NewLineage { .. } => MilestoneCategory::NewLineage,
        }
    }
}

/// Compact fixed-point/integer metric context attached to a milestone event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MilestoneMetrics {
    /// Population (or generation sample size) at the trigger.
    pub population: u32,
    /// Rolling baseline population for crash detection, when available.
    pub baseline_population: Option<u32>,
    /// Median birth depth of the triggering sample, when available.
    pub median_birth_depth: Option<Fx>,
    /// Maximum birth depth of the triggering sample, when available.
    pub max_birth_depth: Option<u32>,
    /// Highest generation threshold carried by this event, when any.
    pub generation_threshold: Option<u32>,
    /// organism identifier for multicellular milestones.
    pub organism_id: Option<OrganismId>,
    /// Organism cell count for multicellular milestones.
    pub organism_cell_count: Option<u32>,
    /// Lineage identifier for per-lineage generation/novelty milestones.
    pub lineage_id: Option<u64>,
}

/// Emitted milestone event (data only; persistence/UI decides what to do).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneEvent {
    /// Tick at which the event was emitted.
    pub tick: Tick,
    /// All allowed reasons coalesced for this tick, sorted deterministically.
    pub reasons: Vec<MilestoneReason>,
    /// Metric context for the event.
    pub metrics: MilestoneMetrics,
}

/// Per-category maximum number of emitted events; `None` means unlimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CategoryCaps {
    /// Cap for generation milestones.
    pub generation: Option<u32>,
    /// Cap for population-crash milestones.
    pub population_crash: Option<u32>,
    /// Cap for extinction milestones (default once).
    pub extinction: Option<u32>,
    /// Cap for stable-multicellular milestones (default once).
    pub multicellular: Option<u32>,
    /// Cap for new-lineage milestones.
    pub new_lineage: Option<u32>,
}

impl Default for CategoryCaps {
    fn default() -> Self {
        Self {
            generation: None,
            population_crash: None,
            extinction: Some(ONCE_CAP),
            multicellular: Some(ONCE_CAP),
            new_lineage: None,
        }
    }
}

impl CategoryCaps {
    /// Returns the configured cap for a category.
    pub const fn cap(&self, category: MilestoneCategory) -> Option<u32> {
        match category {
            MilestoneCategory::Generation => self.generation,
            MilestoneCategory::PopulationCrash => self.population_crash,
            MilestoneCategory::Extinction => self.extinction,
            MilestoneCategory::Multicellular => self.multicellular,
            MilestoneCategory::NewLineage => self.new_lineage,
        }
    }
}

/// Detector configuration (tuning defaults, not biological truths).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectorConfig {
    /// Generation threshold step; zero disables generation milestones.
    pub generation_step: u32,
    /// Rolling baseline window for population crash detection (ticks).
    pub crash_window_ticks: u64,
    /// Required drop percentage from rolling baseline (e.g. 80 for >=80%).
    pub crash_drop_percent: u32,
    /// Cooldown for non-critical milestones in ticks.
    pub cooldown_ticks: u64,
    /// Minimum connected cell count for multicellular qualification.
    pub multicellular_min_cells: u32,
    /// Sustained duration required for stable multicellularity (ticks).
    pub multicellular_sustain_ticks: u64,
    /// Novelty threshold for new-lineage detection.
    pub new_lineage_novelty_threshold: Fx,
    /// Persistence window for new-lineage novelty (ticks).
    pub new_lineage_persistence_ticks: u64,
    /// Per-category event caps.
    pub category_caps: CategoryCaps,
}

impl Default for DetectorConfig {
    fn default() -> Self {
        Self {
            generation_step: DEFAULT_GENERATION_STEP,
            crash_window_ticks: DEFAULT_CRASH_WINDOW_TICKS,
            crash_drop_percent: DEFAULT_CRASH_DROP_PERCENT,
            cooldown_ticks: DEFAULT_COOLDOWN_TICKS,
            multicellular_min_cells: DEFAULT_MULTICELLULAR_MIN_CELLS,
            multicellular_sustain_ticks: DEFAULT_MULTICELLULAR_SUSTAIN_TICKS,
            new_lineage_novelty_threshold: DEFAULT_NEW_LINEAGE_NOVELTY_THRESHOLD,
            new_lineage_persistence_ticks: DEFAULT_NEW_LINEAGE_PERSISTENCE_TICKS,
            category_caps: CategoryCaps::default(),
        }
    }
}

/// Explicit signal for a potentially multicellular organism.
///
/// The detector never computes graph connectivity itself; the caller supplies
/// the connected flag, cell count and multicellular-reproduction signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MulticellularObservation {
    /// Observation tick.
    pub tick: Tick,
    /// Organism identifier (computed connected component).
    pub organism_id: OrganismId,
    /// Number of cells in the organism.
    pub cell_count: u32,
    /// Explicit connectivity signal; `false` resets the stability streak.
    pub connected: bool,
    /// Explicit signal that multicellular reproduction was observed.
    pub reproduced_multicellular: bool,
}

/// Observation for optional new-lineage novelty detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewLineageObservation {
    /// Observation tick.
    pub tick: Tick,
    /// Caller-provided stable lineage key.
    pub lineage_id: u64,
    /// Novelty score (higher means more novel).
    pub novelty: Fx,
}

/// Generation detector persisted state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GenerationDetectorState {
    /// High-water mark of the overall median birth depth.
    pub overall_high_water: Option<Fx>,
    /// High-water marks of per-lineage median birth depths.
    pub per_lineage_high_water: BTreeMap<u64, Fx>,
}

/// Crash detector persisted state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashDetectorState {
    /// Recent `(tick, population)` samples inside the rolling window.
    pub samples: VecDeque<(Tick, u32)>,
    /// Armed after recovery/drift; disarmed after a crash trigger.
    pub armed: bool,
}

impl Default for CrashDetectorState {
    fn default() -> Self {
        Self {
            samples: VecDeque::new(),
            armed: true,
        }
    }
}

/// Extinction detector persisted state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtinctionDetectorState {
    /// Whether a non-zero population was ever observed.
    pub seen_life: bool,
    /// Whether extinction was already detected (fires once).
    pub emitted: bool,
    /// Last non-zero population observed.
    pub last_nonzero_population: u32,
}

/// In-progress multicellular stability streak for one organism.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MulticellularStreak {
    /// Tick of the first qualifying observation in the streak.
    pub start_tick: Tick,
    /// Last qualifying observation tick.
    pub last_tick: Tick,
    /// Whether multicellular reproduction was observed in this streak.
    pub reproduced: bool,
    /// Maximum connected cell count observed in this streak.
    pub max_cell_count: u32,
}

/// Multicellular detector persisted state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MulticellularDetectorState {
    /// Whether a stable multicellular lineage has already been emitted.
    pub emitted: bool,
    /// Active qualifying streaks by organism.
    pub streaks: BTreeMap<OrganismId, MulticellularStreak>,
}

/// In-progress novelty streak for one lineage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineageNoveltyStreak {
    /// Tick when the lineage first crossed the novelty threshold.
    pub start_tick: Tick,
    /// Last qualifying observation tick.
    pub last_tick: Tick,
    /// Latest novelty score while qualifying.
    pub novelty: Fx,
}

/// New-lineage detector persisted state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewLineageDetectorState {
    /// Lineages for which a milestone was already emitted.
    pub emitted_lineages: BTreeSet<u64>,
    /// Active novelty streaks by lineage key.
    pub streaks: BTreeMap<u64, LineageNoveltyStreak>,
}

/// Per-category cooldown timestamps.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CooldownState {
    /// Last tick at which a category emitted an event.
    pub last_emitted: BTreeMap<MilestoneCategory, Tick>,
}

/// Snapshot-friendly persisted state of all milestone detectors.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DetectorState {
    /// Generation detector state.
    pub generation: GenerationDetectorState,
    /// Population crash detector state.
    pub crash: CrashDetectorState,
    /// Extinction detector state.
    pub extinction: ExtinctionDetectorState,
    /// Multicellular detector state.
    pub multicellular: MulticellularDetectorState,
    /// New-lineage detector state.
    pub new_lineage: NewLineageDetectorState,
    /// Cooldowns by category.
    pub cooldowns: CooldownState,
    /// Number of emitted events per category (for caps).
    pub emitted_counts: BTreeMap<MilestoneCategory, u32>,
}

/// Stateful milestone detector facade emitting data-only events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneDetector {
    config: DetectorConfig,
    state: DetectorState,
}

impl Default for MilestoneDetector {
    fn default() -> Self {
        Self::new(DetectorConfig::default())
    }
}

impl MilestoneDetector {
    /// Creates a detector with fresh state and the supplied configuration.
    pub fn new(config: DetectorConfig) -> Self {
        Self {
            config,
            state: DetectorState::default(),
        }
    }

    /// Restores a detector from persisted state.
    ///
    /// Restored high-water marks, rolling samples, cooldown timestamps, caps
    /// and once-only flags prevent duplicate milestones after a reload.
    pub fn from_state(config: DetectorConfig, state: DetectorState) -> Self {
        Self { config, state }
    }

    /// Current configuration.
    pub fn config(&self) -> &DetectorConfig {
        &self.config
    }

    /// Borrows persisted detector state for snapshots.
    pub fn state(&self) -> &DetectorState {
        &self.state
    }

    /// Consumes the detector and returns its persisted state.
    pub fn into_state(self) -> DetectorState {
        self.state
    }

    /// Replaces persisted detector state.
    pub fn restore_state(&mut self, state: DetectorState) {
        self.state = state;
    }

    /// Observes birth-depth distributions, optionally per lineage.
    ///
    /// Empty distributions have no median and are ignored (high-water marks
    /// remain unchanged). Crossing one or more generation thresholds updates the
    /// corresponding high-water mark and emits at most one coalesced reason per
    /// overall/lineage track, carrying the highest crossed threshold.
    pub fn observe_generation(
        &mut self,
        tick: Tick,
        overall_depths: &[u32],
        per_lineage_depths: &[(u64, &[u32])],
    ) -> Vec<MilestoneEvent> {
        let step = self.config.generation_step;
        if step == 0 {
            return Vec::new();
        }
        let mut reasons = Vec::new();
        let mut metrics = MilestoneMetrics::default();

        if !overall_depths.is_empty() {
            let (median, max_depth) = depth_summary(overall_depths);
            if let Some(median) = median {
                metrics.population = u32::try_from(overall_depths.len()).unwrap_or(u32::MAX);
                metrics.median_birth_depth = Some(median);
                metrics.max_birth_depth = max_depth;

                let old_high = self.state.generation.overall_high_water;
                let threshold = next_generation_threshold(old_high, median, step);
                self.state.generation.overall_high_water =
                    Some(old_high.map_or(median, |value| value.max(median)));
                if let Some(threshold) = threshold {
                    reasons.push(MilestoneReason::GenerationThreshold {
                        threshold,
                        median_birth_depth: median,
                        lineage_id: None,
                    });
                    metrics.generation_threshold = Some(threshold);
                }
            }
        }

        // Merge duplicate lineage entries deterministically.
        let mut lineage_map: BTreeMap<u64, Vec<u32>> = BTreeMap::new();
        for (lineage_id, depths) in per_lineage_depths {
            lineage_map
                .entry(*lineage_id)
                .or_default()
                .extend_from_slice(depths);
        }

        for (lineage_id, depths) in lineage_map {
            if depths.is_empty() {
                continue;
            }
            let (median, max_depth) = depth_summary(&depths);
            let Some(median) = median else { continue };
            let old_high = self
                .state
                .generation
                .per_lineage_high_water
                .get(&lineage_id)
                .copied();
            let threshold = next_generation_threshold(old_high, median, step);
            self.state.generation.per_lineage_high_water.insert(
                lineage_id,
                old_high.map_or(median, |value| value.max(median)),
            );
            if let Some(threshold) = threshold {
                reasons.push(MilestoneReason::GenerationThreshold {
                    threshold,
                    median_birth_depth: median,
                    lineage_id: Some(lineage_id),
                });
                if metrics.median_birth_depth.is_none() {
                    metrics.population = u32::try_from(depths.len()).unwrap_or(u32::MAX);
                    metrics.median_birth_depth = Some(median);
                    metrics.max_birth_depth = max_depth;
                    metrics.lineage_id = Some(lineage_id);
                }
                if metrics
                    .generation_threshold
                    .is_none_or(|current| threshold > current)
                {
                    metrics.generation_threshold = Some(threshold);
                }
            }
        }

        self.submit_reasons(tick, reasons, metrics)
    }

    /// Observes a population count for crash and extinction detection.
    ///
    /// The crash baseline is the integer floor of the mean population over
    /// prior samples in the rolling window. A drop of at least
    /// `crash_drop_percent` arms a single crash reason; the detector re-arms
    /// when the population is back within the non-crash band relative to the
    /// current baseline (so a drifting baseline does not refire endlessly).
    /// Extinction fires once when population reaches zero after previously
    /// having been non-zero. Crash and extinction at the same tick are
    /// coalesced into one event with multiple reasons.
    pub fn observe_population(&mut self, tick: Tick, population: u32) -> Vec<MilestoneEvent> {
        let mut reasons = Vec::new();

        if population > 0 {
            self.state.extinction.seen_life = true;
            self.state.extinction.last_nonzero_population = population;
        } else if self.state.extinction.seen_life && !self.state.extinction.emitted {
            self.state.extinction.emitted = true;
            reasons.push(MilestoneReason::Extinction {
                last_population: self.state.extinction.last_nonzero_population,
            });
        }

        let window = self.config.crash_window_ticks;
        let baseline = self.crash_baseline(tick, window);
        let crashed = baseline.is_some_and(|baseline| {
            if baseline == 0 {
                return false;
            }
            let drop_percent = self.config.crash_drop_percent.min(100);
            let remaining_percent = 100 - drop_percent;
            u64::from(population) * 100 <= u64::from(baseline) * u64::from(remaining_percent)
        });

        if crashed {
            if self.state.crash.armed {
                self.state.crash.armed = false;
                if let Some(baseline) = baseline {
                    let drop = baseline.saturating_sub(population);
                    let actual_drop_percent = if baseline == 0 {
                        0
                    } else {
                        u32::try_from(u64::from(drop) * 100 / u64::from(baseline))
                            .unwrap_or(u32::MAX)
                    };
                    reasons.push(MilestoneReason::PopulationCrash {
                        baseline,
                        population,
                        drop_percent: actual_drop_percent,
                    });
                }
            }
        } else {
            self.state.crash.armed = true;
        }

        if window > 0 {
            self.state.crash.samples.push_back((tick, population));
            let min_tick = tick.get().saturating_sub(window);
            self.state
                .crash
                .samples
                .retain(|(sample_tick, _)| sample_tick.get() >= min_tick && *sample_tick <= tick);
        }

        let metrics = MilestoneMetrics {
            population,
            baseline_population: baseline,
            ..Default::default()
        };
        self.submit_reasons(tick, reasons, metrics)
    }

    /// Observes an explicit multicellular signal.
    ///
    /// An organism qualifies only while `connected` and `cell_count >=
    /// multicellular_min_cells`; breaks reset its streak. A milestone is
    /// emitted once when the streak lasts at least
    /// `multicellular_sustain_ticks` and multicellular reproduction has been
    /// observed during that same streak.
    pub fn observe_multicellular(
        &mut self,
        observation: &MulticellularObservation,
    ) -> Vec<MilestoneEvent> {
        if self.state.multicellular.emitted {
            return Vec::new();
        }
        let obs = *observation;
        let min_cells = self.config.multicellular_min_cells;
        let sustain_ticks = self.config.multicellular_sustain_ticks;
        let qualifies = obs.connected && obs.cell_count >= min_cells;
        if !qualifies {
            self.state.multicellular.streaks.remove(&obs.organism_id);
            return Vec::new();
        }

        let streak = self
            .state
            .multicellular
            .streaks
            .entry(obs.organism_id)
            .or_insert(MulticellularStreak {
                start_tick: obs.tick,
                last_tick: obs.tick,
                reproduced: false,
                max_cell_count: 0,
            });
        if obs.tick < streak.last_tick {
            return Vec::new();
        }
        streak.last_tick = obs.tick;
        if obs.reproduced_multicellular {
            streak.reproduced = true;
        }
        streak.max_cell_count = streak.max_cell_count.max(obs.cell_count);
        let sustained_ticks = streak
            .last_tick
            .get()
            .saturating_sub(streak.start_tick.get());
        let reproduced = streak.reproduced;
        let cell_count = streak.max_cell_count;

        if reproduced && sustained_ticks >= sustain_ticks {
            self.state.multicellular.emitted = true;
            self.state.multicellular.streaks.clear();
            let reason = MilestoneReason::FirstStableMulticellularLineage {
                organism_id: obs.organism_id,
                cell_count,
                sustained_ticks,
                reproduced: true,
            };
            let metrics = MilestoneMetrics {
                organism_id: Some(obs.organism_id),
                organism_cell_count: Some(cell_count),
                ..Default::default()
            };
            return self.submit_reasons(obs.tick, vec![reason], metrics);
        }
        Vec::new()
    }

    /// Observes one new-lineage novelty sample.
    ///
    /// The milestone fires once per lineage when novelty stays at or above the
    /// configured threshold for at least the persistence window. A dip below
    /// the threshold resets the streak.
    pub fn observe_new_lineage(
        &mut self,
        observation: &NewLineageObservation,
    ) -> Vec<MilestoneEvent> {
        let obs = *observation;
        if self
            .state
            .new_lineage
            .emitted_lineages
            .contains(&obs.lineage_id)
        {
            return Vec::new();
        }
        let threshold = self.config.new_lineage_novelty_threshold;
        let persistence = self.config.new_lineage_persistence_ticks;
        if obs.novelty < threshold {
            self.state.new_lineage.streaks.remove(&obs.lineage_id);
            return Vec::new();
        }

        let streak = self
            .state
            .new_lineage
            .streaks
            .entry(obs.lineage_id)
            .or_insert(LineageNoveltyStreak {
                start_tick: obs.tick,
                last_tick: obs.tick,
                novelty: obs.novelty,
            });
        if obs.tick < streak.last_tick {
            return Vec::new();
        }
        streak.last_tick = obs.tick;
        streak.novelty = obs.novelty;
        let sustained_ticks = streak
            .last_tick
            .get()
            .saturating_sub(streak.start_tick.get());
        let novelty = streak.novelty;

        if sustained_ticks >= persistence {
            let lineage_id = obs.lineage_id;
            self.state.new_lineage.streaks.remove(&lineage_id);
            self.state.new_lineage.emitted_lineages.insert(lineage_id);
            let reason = MilestoneReason::NewLineage {
                lineage_id,
                novelty,
                sustained_ticks,
            };
            let metrics = MilestoneMetrics {
                lineage_id: Some(lineage_id),
                ..Default::default()
            };
            return self.submit_reasons(obs.tick, vec![reason], metrics);
        }
        Vec::new()
    }

    fn crash_baseline(&self, tick: Tick, window: u64) -> Option<u32> {
        if window == 0 {
            return None;
        }
        let min_tick = tick.get().saturating_sub(window);
        let mut sum: u64 = 0;
        let mut count: u64 = 0;
        for (sample_tick, population) in &self.state.crash.samples {
            if *sample_tick <= tick && sample_tick.get() >= min_tick {
                sum = sum.saturating_add(u64::from(*population));
                count += 1;
            }
        }
        sum.checked_div(count)
            .map(|mean| u32::try_from(mean).unwrap_or(u32::MAX))
    }

    fn category_allowed(&self, category: MilestoneCategory, tick: Tick) -> bool {
        if let Some(cap) = self.config.category_caps.cap(category) {
            let emitted = self
                .state
                .emitted_counts
                .get(&category)
                .copied()
                .unwrap_or(0);
            if emitted >= cap {
                return false;
            }
        }
        if !category.is_critical()
            && let Some(last_tick) = self.state.cooldowns.last_emitted.get(&category)
            && tick.get().saturating_sub(last_tick.get()) < self.config.cooldown_ticks
        {
            return false;
        }
        true
    }

    fn submit_reasons(
        &mut self,
        tick: Tick,
        mut reasons: Vec<MilestoneReason>,
        metrics: MilestoneMetrics,
    ) -> Vec<MilestoneEvent> {
        if reasons.is_empty() {
            return Vec::new();
        }
        reasons.sort();
        let mut emitted_reasons = Vec::with_capacity(reasons.len());
        let mut emitted_categories: BTreeSet<MilestoneCategory> = BTreeSet::new();
        for reason in reasons {
            let category = reason.category();
            if self.category_allowed(category, tick) {
                emitted_categories.insert(category);
                emitted_reasons.push(reason);
            }
        }
        if emitted_reasons.is_empty() {
            return Vec::new();
        }
        for category in emitted_categories {
            let count = self.state.emitted_counts.entry(category).or_insert(0);
            *count = count.saturating_add(1);
            self.state.cooldowns.last_emitted.insert(category, tick);
        }
        vec![MilestoneEvent {
            tick,
            reasons: emitted_reasons,
            metrics,
        }]
    }
}

fn generation_level(median: Fx, step: u32) -> u32 {
    if step == 0 {
        return 0;
    }
    let whole = median.floor();
    if whole <= 0 {
        return 0;
    }
    u32::try_from(whole).unwrap_or(u32::MAX) / step
}

fn next_generation_threshold(high_water: Option<Fx>, median: Fx, step: u32) -> Option<u32> {
    if step == 0 {
        return None;
    }
    let old_level = high_water.map_or(0, |value| generation_level(value, step));
    let new_level = generation_level(median, step);
    if new_level > old_level {
        Some(new_level.saturating_mul(step))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config_with(cooldown_ticks: u64) -> DetectorConfig {
        DetectorConfig {
            cooldown_ticks,
            ..DetectorConfig::default()
        }
    }

    #[test]
    fn generation_thresholds_high_water_and_per_lineage_coalescing() {
        let mut detector = MilestoneDetector::new(config_with(1000));
        // Empty population has no median and emits nothing.
        assert!(detector.observe_generation(Tick(1), &[], &[]).is_empty());
        assert_eq!(detector.state().generation.overall_high_water, None);
        // Below the first threshold: high-water tracks 99 but no event.
        assert!(
            detector
                .observe_generation(Tick(2), &[99, 99, 99], &[])
                .is_empty()
        );
        assert_eq!(
            detector.state().generation.overall_high_water,
            Some(Fx::from_int(99))
        );
        let events = detector.observe_generation(Tick(3), &[100, 100, 100], &[]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].tick, Tick(3));
        assert_eq!(
            events[0].reasons,
            vec![MilestoneReason::GenerationThreshold {
                threshold: 100,
                median_birth_depth: Fx::from_int(100),
                lineage_id: None,
            }]
        );
        assert_eq!(events[0].metrics.population, 3);
        assert_eq!(
            events[0].metrics.median_birth_depth,
            Some(Fx::from_int(100))
        );
        assert_eq!(events[0].metrics.max_birth_depth, Some(100));
        assert_eq!(events[0].metrics.generation_threshold, Some(100));

        // Jump from level 1 to level 3 after cooldown: coalesces to highest 300.
        let events = detector.observe_generation(Tick(1500), &[350, 350, 350], &[]);
        assert_eq!(
            events[0].reasons,
            vec![MilestoneReason::GenerationThreshold {
                threshold: 300,
                median_birth_depth: Fx::from_int(350),
                lineage_id: None,
            }]
        );
        // High-water is preserved: 250 does not regress the threshold track.
        assert!(
            detector
                .observe_generation(Tick(3000), &[250, 250, 250], &[])
                .is_empty()
        );

        // Overall and per-lineage crossings at the same tick coalesce.
        let mut detector = MilestoneDetector::new(config_with(0));
        let events = detector.observe_generation(
            Tick(10),
            &[100, 100, 100],
            &[(7, &[200, 200]), (8, &[50, 50])],
        );
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].reasons.len(), 2);
        assert!(
            events[0]
                .reasons
                .contains(&MilestoneReason::GenerationThreshold {
                    threshold: 100,
                    median_birth_depth: Fx::from_int(100),
                    lineage_id: None,
                })
        );
        assert!(
            events[0]
                .reasons
                .contains(&MilestoneReason::GenerationThreshold {
                    threshold: 200,
                    median_birth_depth: Fx::from_int(200),
                    lineage_id: Some(7),
                })
        );
        assert_eq!(events[0].metrics.generation_threshold, Some(200));
        // Empty per-lineage slice ignores missing medians.
        assert!(
            detector
                .observe_generation(Tick(20), &[], &[(7, &[])])
                .is_empty()
        );
    }

    #[test]
    fn high_water_and_cooldown_survive_reload() {
        let config = DetectorConfig::default(); // cooldown 1000, step 100
        let mut detector = MilestoneDetector::new(config.clone());
        let events = detector.observe_generation(Tick(0), &[100, 100, 100], &[]);
        assert_eq!(events.len(), 1);

        // Reload persisted state.
        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(config.clone(), state);
        // Same threshold after reload must not duplicate, even after cooldown.
        assert!(
            detector
                .observe_generation(Tick(1000), &[100, 100, 100], &[])
                .is_empty()
        );
        // New threshold 200 after enough time emits.
        let events = detector.observe_generation(Tick(1100), &[200, 200, 200], &[]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].metrics.generation_threshold, Some(200));

        // Threshold 300 within cooldown is suppressed but high-water advances.
        assert!(
            detector
                .observe_generation(Tick(1200), &[300, 300, 300], &[])
                .is_empty()
        );
        assert_eq!(
            detector.state().generation.overall_high_water,
            Some(Fx::from_int(300))
        );

        // Reload again and verify no replay of the suppressed 300 threshold.
        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(config.clone(), state);
        assert!(
            detector
                .observe_generation(Tick(2100), &[300, 300, 300], &[])
                .is_empty()
        );
        // Cooldown from tick 1100 has elapsed at tick 2100 -> threshold 400 emits.
        let events = detector.observe_generation(Tick(2100), &[400, 400, 400], &[]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].metrics.generation_threshold, Some(400));

        // Per-lineage high-water survives reload too.
        let lineage_config = config_with(0);
        let mut lineage_detector = MilestoneDetector::new(lineage_config.clone());
        let events = lineage_detector.observe_generation(Tick(1), &[], &[(42, &[100, 100, 100])]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].metrics.lineage_id, Some(42));
        let state = lineage_detector.state().clone();
        let mut lineage_detector = MilestoneDetector::from_state(lineage_config, state);
        assert!(
            lineage_detector
                .observe_generation(Tick(2), &[], &[(42, &[100, 100, 100])])
                .is_empty()
        );
        let events = lineage_detector.observe_generation(Tick(3), &[], &[(42, &[250, 250, 250])]);
        assert_eq!(events.len(), 1);
        assert!(
            events[0]
                .reasons
                .contains(&MilestoneReason::GenerationThreshold {
                    threshold: 200,
                    median_birth_depth: Fx::from_int(250),
                    lineage_id: Some(42),
                })
        );
    }

    #[test]
    fn crash_sudden_vs_gradual_decline_and_baseline_drift() {
        let config = DetectorConfig {
            crash_window_ticks: 10,
            crash_drop_percent: 80,
            cooldown_ticks: 0,
            ..DetectorConfig::default()
        };

        // Sudden decline: steady 100 then 10 (90% drop) triggers once.
        let mut sudden = MilestoneDetector::new(config.clone());
        for tick in 0..6 {
            assert!(sudden.observe_population(Tick(tick), 100).is_empty());
        }
        let events = sudden.observe_population(Tick(6), 10);
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].reasons,
            vec![MilestoneReason::PopulationCrash {
                baseline: 100,
                population: 10,
                drop_percent: 90,
            }]
        );
        assert_eq!(events[0].metrics.population, 10);
        assert_eq!(events[0].metrics.baseline_population, Some(100));
        // Still crashed next tick: disarmed, no duplicate.
        assert!(sudden.observe_population(Tick(7), 10).is_empty());
        // Reloading the disarmed state must not re-emit the crash either.
        let reloaded_state = sudden.state().clone();
        let mut reloaded = MilestoneDetector::from_state(config.clone(), reloaded_state);
        assert!(reloaded.observe_population(Tick(8), 10).is_empty());

        // Baseline drifts down as the window fills with low values; detector re-arms.
        for tick in 8..=19 {
            let _ = sudden.observe_population(Tick(tick), 10);
        }
        assert!(sudden.state().crash.armed);
        // A new sudden drop from drifted baseline ~10 to 1 triggers a new crash.
        let events = sudden.observe_population(Tick(20), 1);
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].reasons,
            vec![MilestoneReason::PopulationCrash {
                baseline: 10,
                population: 1,
                drop_percent: 90,
            }]
        );

        // Gradual decline: baseline tracks the rolling mean, so no crash fires.
        let mut gradual = MilestoneDetector::new(DetectorConfig {
            crash_window_ticks: 20,
            ..config.clone()
        });
        for step in 0..=40u32 {
            let population = 100u32.saturating_sub(step * 2);
            let events = gradual.observe_population(Tick(u64::from(step)), population);
            assert!(
                events.is_empty(),
                "gradual decline must not trigger crash at step {step}: {events:?}"
            );
        }
        assert_eq!(
            gradual
                .state()
                .emitted_counts
                .get(&MilestoneCategory::PopulationCrash),
            None
        );

        // Window zero disables crash detection safely.
        let mut disabled = MilestoneDetector::new(DetectorConfig {
            crash_window_ticks: 0,
            ..config
        });
        assert!(disabled.observe_population(Tick(0), 100).is_empty());
        assert!(disabled.observe_population(Tick(1), 50).is_empty());
        assert!(disabled.state().crash.samples.is_empty());
    }

    #[test]
    fn extinction_once_and_multiple_reasons_with_reload() {
        let config = DetectorConfig {
            crash_window_ticks: 60,
            cooldown_ticks: 1000,
            ..DetectorConfig::default()
        };
        // Empty at genesis: no extinction and no crash.
        let mut empty = MilestoneDetector::new(config.clone());
        assert!(empty.observe_population(Tick(0), 0).is_empty());
        assert!(empty.observe_population(Tick(1), 0).is_empty());
        assert!(!empty.state().extinction.emitted);

        let mut detector = MilestoneDetector::new(config.clone());
        // Life appears, then suddenly vanishes: crash + extinction coalesce.
        assert!(detector.observe_population(Tick(1), 100).is_empty());
        assert!(detector.observe_population(Tick(2), 100).is_empty());
        let events = detector.observe_population(Tick(3), 0);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].reasons.len(), 2);
        assert_eq!(
            events[0].reasons,
            vec![
                MilestoneReason::PopulationCrash {
                    baseline: 100,
                    population: 0,
                    drop_percent: 100,
                },
                MilestoneReason::Extinction {
                    last_population: 100,
                },
            ]
        );
        assert_eq!(events[0].metrics.population, 0);
        assert_eq!(events[0].metrics.baseline_population, Some(100));

        // Extinction never repeats while empty.
        assert!(detector.observe_population(Tick(4), 0).is_empty());
        // Reload and stay empty: no duplicate.
        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(config, state);
        assert!(detector.observe_population(Tick(5), 0).is_empty());

        // Life returns and vanishes again: extinction still fires only once.
        assert!(detector.observe_population(Tick(6), 50).is_empty());
        let events = detector.observe_population(Tick(7), 0);
        assert!(
            events
                .iter()
                .flat_map(|event| &event.reasons)
                .all(|reason| !matches!(reason, MilestoneReason::Extinction { .. }))
        );
    }

    #[test]
    fn multicellular_requires_sustain_connectivity_size_and_reproduction() {
        let config = DetectorConfig::default();
        let mut detector = MilestoneDetector::new(config.clone());
        let make = |tick: u64, cell_count: u32, connected: bool, reproduced: bool| {
            MulticellularObservation {
                tick: Tick(tick),
                organism_id: OrganismId(1),
                cell_count,
                connected,
                reproduced_multicellular: reproduced,
            }
        };

        // Not enough cells: ignored even if sustained and reproducing.
        for tick in [0, 1000, 2000] {
            assert!(
                detector
                    .observe_multicellular(&make(tick, 3, true, true))
                    .is_empty()
            );
        }
        // Four cells connected from tick 0, reproduction at 500, sustained 1000.
        assert!(
            detector
                .observe_multicellular(&make(0, 4, true, false))
                .is_empty()
        );
        assert!(
            detector
                .observe_multicellular(&make(500, 4, true, true))
                .is_empty()
        );
        assert!(
            detector
                .observe_multicellular(&make(999, 4, true, false))
                .is_empty()
        );
        let events = detector.observe_multicellular(&make(1000, 5, true, false));
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].reasons,
            vec![MilestoneReason::FirstStableMulticellularLineage {
                organism_id: OrganismId(1),
                cell_count: 5,
                sustained_ticks: 1000,
                reproduced: true,
            }]
        );
        assert_eq!(events[0].metrics.organism_id, Some(OrganismId(1)));
        assert_eq!(events[0].metrics.organism_cell_count, Some(5));

        // Once only, including after reload.
        assert!(
            detector
                .observe_multicellular(&make(1500, 5, true, true))
                .is_empty()
        );
        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(config.clone(), state);
        assert!(
            detector
                .observe_multicellular(&make(2000, 5, true, true))
                .is_empty()
        );

        // Disconnect resets the streak.
        let mut reset = MilestoneDetector::new(config.clone());
        let make_org = |tick: u64, cell_count: u32, connected: bool, reproduced: bool| {
            MulticellularObservation {
                tick: Tick(tick),
                organism_id: OrganismId(2),
                cell_count,
                connected,
                reproduced_multicellular: reproduced,
            }
        };
        assert!(
            reset
                .observe_multicellular(&make_org(0, 4, true, true))
                .is_empty()
        );
        assert!(
            reset
                .observe_multicellular(&make_org(500, 4, false, false))
                .is_empty()
        );
        assert!(
            reset
                .observe_multicellular(&make_org(1000, 4, true, false))
                .is_empty()
        );
        assert!(
            reset
                .observe_multicellular(&make_org(1999, 4, true, false))
                .is_empty()
        );
        // Streak restarted at 1000, so tick 2000 satisfies 1000 ticks and
        // reproduction observed at 2000 completes the conditions.
        let events = reset.observe_multicellular(&make_org(2000, 4, true, true));
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].reasons,
            vec![MilestoneReason::FirstStableMulticellularLineage {
                organism_id: OrganismId(2),
                cell_count: 4,
                sustained_ticks: 1000,
                reproduced: true,
            }]
        );

        // Sustained and connected but never reproduced: no event.
        let mut no_repro = MilestoneDetector::new(config);
        assert!(
            no_repro
                .observe_multicellular(&MulticellularObservation {
                    tick: Tick(0),
                    organism_id: OrganismId(3),
                    cell_count: 4,
                    connected: true,
                    reproduced_multicellular: false,
                })
                .is_empty()
        );
        assert!(
            no_repro
                .observe_multicellular(&MulticellularObservation {
                    tick: Tick(1000),
                    organism_id: OrganismId(3),
                    cell_count: 4,
                    connected: true,
                    reproduced_multicellular: false,
                })
                .is_empty()
        );
        assert!(!no_repro.state().multicellular.emitted);
    }

    #[test]
    fn new_lineage_threshold_persistence_and_reset() {
        let config = DetectorConfig {
            cooldown_ticks: 0,
            new_lineage_novelty_threshold: Fx::HALF,
            new_lineage_persistence_ticks: 100,
            ..DetectorConfig::default()
        };
        let mut detector = MilestoneDetector::new(config.clone());
        let obs = |tick: u64, lineage_id: u64, novelty: Fx| NewLineageObservation {
            tick: Tick(tick),
            lineage_id,
            novelty,
        };

        // Below threshold: ignored.
        assert!(
            detector
                .observe_new_lineage(&obs(0, 5, Fx::from_ratio(2, 5)))
                .is_empty()
        );
        // At threshold (>=) starts streak at tick 10.
        assert!(
            detector
                .observe_new_lineage(&obs(10, 5, Fx::from_ratio(3, 5)))
                .is_empty()
        );
        assert!(
            detector
                .observe_new_lineage(&obs(109, 5, Fx::from_ratio(7, 10)))
                .is_empty()
        );
        let events = detector.observe_new_lineage(&obs(110, 5, Fx::from_ratio(3, 5)));
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].reasons,
            vec![MilestoneReason::NewLineage {
                lineage_id: 5,
                novelty: Fx::from_ratio(3, 5),
                sustained_ticks: 100,
            }]
        );
        assert_eq!(events[0].metrics.lineage_id, Some(5));

        // Once per lineage, preserved across reload.
        assert!(
            detector
                .observe_new_lineage(&obs(500, 5, Fx::from_ratio(3, 5)))
                .is_empty()
        );
        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(config.clone(), state);
        assert!(
            detector
                .observe_new_lineage(&obs(1000, 5, Fx::from_ratio(3, 5)))
                .is_empty()
        );

        // A dip below threshold resets the persistence streak.
        assert!(
            detector
                .observe_new_lineage(&obs(0, 6, Fx::from_ratio(3, 5)))
                .is_empty()
        );
        assert!(
            detector
                .observe_new_lineage(&obs(50, 6, Fx::from_ratio(1, 10)))
                .is_empty()
        );
        assert!(
            detector
                .observe_new_lineage(&obs(60, 6, Fx::from_ratio(3, 5)))
                .is_empty()
        );
        assert!(
            detector
                .observe_new_lineage(&obs(159, 6, Fx::from_ratio(3, 5)))
                .is_empty()
        );
        let events = detector.observe_new_lineage(&obs(160, 6, Fx::from_ratio(3, 5)));
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].reasons,
            vec![MilestoneReason::NewLineage {
                lineage_id: 6,
                novelty: Fx::from_ratio(3, 5),
                sustained_ticks: 100,
            }]
        );
    }

    #[test]
    fn category_caps_and_cooldowns_persist() {
        let config = DetectorConfig {
            category_caps: CategoryCaps {
                generation: Some(2),
                ..CategoryCaps::default()
            },
            ..config_with(0)
        };
        let mut detector = MilestoneDetector::new(config.clone());
        assert_eq!(
            detector.observe_generation(Tick(1), &[100, 100], &[]).len(),
            1
        );
        assert_eq!(
            detector.observe_generation(Tick(2), &[200, 200], &[]).len(),
            1
        );
        // Cap of 2 reached: further thresholds are suppressed.
        let events = detector.observe_generation(Tick(3), &[300, 300], &[]);
        assert!(events.is_empty());
        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(config.clone(), state);
        assert!(
            detector
                .observe_generation(Tick(4), &[400, 400], &[])
                .is_empty()
        );
        assert_eq!(
            detector
                .state()
                .emitted_counts
                .get(&MilestoneCategory::Generation),
            Some(&2)
        );
        // High-water still advanced despite suppression.
        assert_eq!(
            detector.state().generation.overall_high_water,
            Some(Fx::from_int(400))
        );

        // Cooldown suppresses a second generation event within the window.
        let mut cooldown = MilestoneDetector::new(config_with(1000));
        assert_eq!(
            cooldown.observe_generation(Tick(0), &[100, 100], &[]).len(),
            1
        );
        assert!(
            cooldown
                .observe_generation(Tick(500), &[200, 200], &[])
                .is_empty()
        );
        let events = cooldown.observe_generation(Tick(1000), &[400, 400], &[]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].metrics.generation_threshold, Some(400));

        // Critical extinction category is not gated by cooldown.
        let mut critical = MilestoneDetector::new(config_with(10_000));
        assert!(critical.observe_population(Tick(0), 10).is_empty());
        let events = critical.observe_population(Tick(1), 0);
        assert!(
            events[0]
                .reasons
                .iter()
                .any(|reason| matches!(reason, MilestoneReason::Extinction { .. }))
        );
        assert!(MilestoneCategory::Extinction.is_critical());
        assert!(!MilestoneCategory::Generation.is_critical());
        assert_eq!(MilestoneCategory::Generation.as_str(), "generation");
        assert_eq!(MilestoneCategory::NewLineage.to_string(), "new_lineage");
    }
}
