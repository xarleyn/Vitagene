//! Milestone detectors with snapshot-friendly persisted state.
//!
//! Detectors only consume explicit observations and emit data (`MilestoneEvent`);
//! they never write files or mutate the simulation. `DetectorState` holds all
//! high-water marks, rolling baselines, cooldowns, caps, episode state and
//! once-only flags so a reload cannot duplicate already-emitted milestones.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use vitagene_core::{Fx, OrganismId, Tick};

use crate::metrics::depth_summary_x2;

/// Default generation threshold step in birth-depth units.
pub const DEFAULT_GENERATION_STEP: u32 = 100;
/// Default crash-detector sampling interval in base ticks (once per second).
pub const DEFAULT_CRASH_SAMPLE_INTERVAL_TICKS: u64 = 60;
/// Default crash baseline window size in samples (previous 60 seconds).
pub const DEFAULT_CRASH_WINDOW_SAMPLES: u32 = 60;
/// Legacy/default crash window duration in ticks (`60 * 60`).
pub const DEFAULT_CRASH_WINDOW_TICKS: u64 = 3600;
/// Default crash minimum baseline population (`baseline >= 20`).
pub const DEFAULT_CRASH_MIN_BASELINE: u32 = 20;
/// Default crash drop threshold: at least 80% drop (`P_now <= 0.2 * baseline`).
pub const DEFAULT_CRASH_DROP_PERCENT: u32 = 80;
/// Default crash detector cooldown in ticks before rearm samples count.
pub const DEFAULT_CRASH_COOLDOWN_TICKS: u64 = 3600;
/// Default crash rearm population ratio percentage (`>= 50% saved baseline`).
pub const DEFAULT_CRASH_REARM_PERCENT: u32 = 50;
/// Default consecutive samples required to rearm the crash detector.
pub const DEFAULT_CRASH_REARM_SAMPLES: u32 = 10;
/// Default cooldown for non-critical milestones (ticks).
pub const DEFAULT_COOLDOWN_TICKS: u64 = 1000;
/// Default minimum connected cell count for a multicellular organism.
pub const DEFAULT_MULTICELLULAR_MIN_CELLS: u32 = 4;
/// Default sustained duration for stable multicellularity (ticks).
pub const DEFAULT_MULTICELLULAR_SUSTAIN_TICKS: u64 = 1000;
/// Default distance threshold for new-lineage detection (`0.35` in Q16.16).
pub const DEFAULT_NEW_LINEAGE_DISTANCE_THRESHOLD: Fx = Fx::from_raw(22_937);
/// Backwards-compatible alias for [`DEFAULT_NEW_LINEAGE_DISTANCE_THRESHOLD`].
pub const DEFAULT_NEW_LINEAGE_NOVELTY_THRESHOLD: Fx = DEFAULT_NEW_LINEAGE_DISTANCE_THRESHOLD;
/// Default minimum living descendants for a new lineage (`>= 8`).
pub const DEFAULT_NEW_LINEAGE_MIN_DESCENDANTS: u32 = 8;
/// Default minimum successful vertical transmissions of the new trait (`>= 2`).
pub const DEFAULT_NEW_LINEAGE_MIN_VERTICAL_TRANSMISSIONS: u32 = 2;
/// Default persistence window for new-lineage novelty (ticks).
pub const DEFAULT_NEW_LINEAGE_PERSISTENCE_TICKS: u64 = 600;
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
        /// Latest novelty/distance score during the persistence window.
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
    /// Exact doubled median birth depth of the triggering sample, when available.
    pub median_birth_depth_x2: Option<u64>,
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
    /// Distance from nearest confirmed ancestor for new-lineage milestones.
    pub lineage_distance: Option<Fx>,
    /// Living descendant count for new-lineage milestones.
    pub living_descendants: Option<u32>,
    /// Successful vertical transmissions for new-lineage milestones.
    pub vertical_transmissions: Option<u32>,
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
    /// Cap for extinction milestones (default unlimited: one per episode).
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
            extinction: None,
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
    /// Legacy rolling window duration in ticks (kept for compatibility;
    /// crash window length in samples is [`DetectorConfig::crash_window_samples`]).
    pub crash_window_ticks: u64,
    /// Required drop percentage from rolling baseline (e.g. 80 for >=80%).
    pub crash_drop_percent: u32,
    /// Cooldown for non-critical milestones in ticks.
    pub cooldown_ticks: u64,
    /// Minimum connected cell count for multicellular qualification.
    pub multicellular_min_cells: u32,
    /// Sustained duration required for stable multicellularity (ticks).
    pub multicellular_sustain_ticks: u64,
    /// Distance threshold for new-lineage detection (Q16.16, default 0.35).
    pub new_lineage_novelty_threshold: Fx,
    /// Persistence window for new-lineage novelty (ticks).
    pub new_lineage_persistence_ticks: u64,
    /// Per-category event caps.
    pub category_caps: CategoryCaps,
    /// Crash observation interval in base ticks (default 60).
    pub sample_interval_ticks: u64,
    /// Crash baseline window size in samples (default 60).
    pub crash_window_samples: u32,
    /// Minimum baseline population required to fire a crash (default 20).
    pub crash_min_baseline: u32,
    /// Crash detector cooldown in ticks (default 3600).
    pub crash_cooldown_ticks: u64,
    /// Rearm minimum population as a percentage of saved baseline (default 50).
    pub crash_rearm_percent: u32,
    /// Consecutive qualifying samples required to rearm (default 10).
    pub crash_rearm_samples: u32,
    /// Minimum living descendants for a new lineage (default 8).
    pub new_lineage_min_descendants: u32,
    /// Minimum vertical transmissions for a new lineage (default 2).
    pub new_lineage_min_vertical_transmissions: u32,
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
            sample_interval_ticks: DEFAULT_CRASH_SAMPLE_INTERVAL_TICKS,
            crash_window_samples: DEFAULT_CRASH_WINDOW_SAMPLES,
            crash_min_baseline: DEFAULT_CRASH_MIN_BASELINE,
            crash_cooldown_ticks: DEFAULT_CRASH_COOLDOWN_TICKS,
            crash_rearm_percent: DEFAULT_CRASH_REARM_PERCENT,
            crash_rearm_samples: DEFAULT_CRASH_REARM_SAMPLES,
            new_lineage_min_descendants: DEFAULT_NEW_LINEAGE_MIN_DESCENDANTS,
            new_lineage_min_vertical_transmissions: DEFAULT_NEW_LINEAGE_MIN_VERTICAL_TRANSMISSIONS,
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

/// Observation for new-lineage detection.
///
/// `distance` is the Fx distance to the nearest confirmed ancestral
/// representative; `novelty` is a backwards-compatible alias used only when
/// `distance` is zero. A lineage qualifies only when the distance threshold,
/// minimum living descendants and minimum vertical transmissions are all met
/// for at least the persistence window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewLineageObservation {
    /// Observation tick.
    pub tick: Tick,
    /// Caller-provided stable lineage key.
    pub lineage_id: u64,
    /// Legacy generic novelty score (fallback when `distance` is zero).
    pub novelty: Fx,
    /// Distance to nearest confirmed ancestral representative (Q16.16).
    pub distance: Fx,
    /// Number of living descendant candidates in the lineage.
    pub living_descendants: u32,
    /// Successful vertical transmissions of the new trait.
    pub vertical_transmissions: u32,
}

impl NewLineageObservation {
    /// Creates an observation with distance mirrored into legacy `novelty`.
    pub const fn new(
        tick: Tick,
        lineage_id: u64,
        distance: Fx,
        living_descendants: u32,
        vertical_transmissions: u32,
    ) -> Self {
        Self {
            tick,
            lineage_id,
            novelty: distance,
            distance,
            living_descendants,
            vertical_transmissions,
        }
    }

    /// Effective distance used by the detector.
    pub const fn effective_distance(&self) -> Fx {
        if self.distance.to_raw() != 0 {
            self.distance
        } else {
            self.novelty
        }
    }
}

/// Generation detector persisted state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GenerationDetectorState {
    /// High-water mark of the overall median birth depth.
    pub overall_high_water: Option<Fx>,
    /// High-water mark of the overall exact doubled median birth depth.
    pub overall_high_water_x2: Option<u64>,
    /// High-water marks of per-lineage median birth depths.
    pub per_lineage_high_water: BTreeMap<u64, Fx>,
    /// Next overall threshold value to process (0 means derive from high-water).
    pub next_generation_threshold: u32,
    /// Highest overall generation threshold actually emitted (0 = none yet).
    pub highest_threshold_emitted: u32,
    /// Next threshold per lineage (0 means derive from its high-water).
    pub per_lineage_next_threshold: BTreeMap<u64, u32>,
    /// Highest emitted threshold per lineage.
    pub per_lineage_highest_threshold_emitted: BTreeMap<u64, u32>,
}

/// Crash detector persisted state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashDetectorState {
    /// Previous `(tick, population)` samples in the rolling baseline window.
    pub samples: VecDeque<(Tick, u32)>,
    /// Armed before the first trigger and after a complete rearm.
    pub armed: bool,
    /// Baseline saved at the last trigger (retained through cooldown/rearm).
    pub saved_baseline: Option<u32>,
    /// Consecutive qualifying samples counted toward rearm.
    pub rearm_streak: u32,
    /// Tick from which rearm samples are allowed (`trigger_tick + cooldown`).
    pub cooldown_until_tick: Option<Tick>,
    /// Tick of the last crash trigger.
    pub last_trigger_tick: Option<Tick>,
    /// Tick of the last accepted crash sample (guards duplicate/out-of-order ticks).
    pub last_sample_tick: Option<Tick>,
    /// Highest population observed by the detector.
    pub highest_population: u32,
}

impl Default for CrashDetectorState {
    fn default() -> Self {
        Self {
            samples: VecDeque::new(),
            armed: true,
            saved_baseline: None,
            rearm_streak: 0,
            cooldown_until_tick: None,
            last_trigger_tick: None,
            last_sample_tick: None,
            highest_population: 0,
        }
    }
}

/// Extinction detector persisted state (one event per extinction episode).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtinctionDetectorState {
    /// Whether a non-zero population was ever observed.
    pub seen_life: bool,
    /// Whether extinction was already emitted for the current zero episode.
    pub emitted: bool,
    /// Last non-zero population observed.
    pub last_nonzero_population: u32,
    /// Whether the previous observation had population > 0.
    pub previous_positive: bool,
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
    /// Tick when the lineage first qualified.
    pub start_tick: Tick,
    /// Last qualifying observation tick.
    pub last_tick: Tick,
    /// Latest novelty/distance score while qualifying.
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
    /// Restored high-water marks, rolling samples, thresholds, cooldown
    /// timestamps, caps and episode/once-only flags prevent duplicate
    /// milestones after a reload.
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

    /// Returns `true` when a crash sample is due at `tick` under the
    /// configured sample interval (tick 0 is a valid analytics observation).
    pub fn is_population_sample_due(&self, tick: Tick) -> bool {
        self.config.sample_interval_ticks > 0
            && self.config.crash_window_samples > 0
            && tick.get().is_multiple_of(self.config.sample_interval_ticks)
    }

    /// Observes birth-depth distributions, optionally per lineage.
    ///
    /// Empty distributions have no median and are ignored (high-water marks
    /// remain unchanged). Crossing one or more generation thresholds updates
    /// the corresponding high-water mark, advances `next_generation_threshold`
    /// past processed thresholds, and emits at most one coalesced reason per
    /// overall/lineage track carrying the highest crossed threshold. Exact
    /// doubled medians (`median_x2`) drive threshold comparisons so large
    /// depths are not affected by Q16.16 saturation.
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
            let (median, median_x2, max_depth) = depth_summary_x2(overall_depths);
            if let (Some(median), Some(median_x2)) = (median, median_x2) {
                metrics.population = u32::try_from(overall_depths.len()).unwrap_or(u32::MAX);
                metrics.median_birth_depth = Some(median);
                metrics.median_birth_depth_x2 = Some(median_x2);
                metrics.max_birth_depth = max_depth;

                if self.state.generation.next_generation_threshold == 0 {
                    self.state.generation.next_generation_threshold = initial_next_threshold(
                        self.state.generation.overall_high_water_x2,
                        self.state.generation.overall_high_water,
                        step,
                    );
                }
                let old_high = self.state.generation.overall_high_water;
                self.state.generation.overall_high_water =
                    Some(old_high.map_or(median, |value| value.max(median)));
                self.state.generation.overall_high_water_x2 = Some(
                    self.state
                        .generation
                        .overall_high_water_x2
                        .map_or(median_x2, |value| value.max(median_x2)),
                );
                let (threshold, next_after) = advance_thresholds(
                    self.state.generation.next_generation_threshold,
                    median_x2,
                    step,
                );
                self.state.generation.next_generation_threshold = next_after;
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
            let (median, median_x2, max_depth) = depth_summary_x2(&depths);
            let (Some(median), Some(median_x2)) = (median, median_x2) else {
                continue;
            };
            let next_entry = self
                .state
                .generation
                .per_lineage_next_threshold
                .entry(lineage_id)
                .or_insert(0);
            if *next_entry == 0 {
                *next_entry = initial_next_threshold(
                    None,
                    self.state
                        .generation
                        .per_lineage_high_water
                        .get(&lineage_id)
                        .copied(),
                    step,
                );
            }
            let old_high = self
                .state
                .generation
                .per_lineage_high_water
                .get(&lineage_id)
                .copied();
            self.state.generation.per_lineage_high_water.insert(
                lineage_id,
                old_high.map_or(median, |value| value.max(median)),
            );
            let (threshold, next_after) = advance_thresholds(*next_entry, median_x2, step);
            *next_entry = next_after;
            if let Some(threshold) = threshold {
                reasons.push(MilestoneReason::GenerationThreshold {
                    threshold,
                    median_birth_depth: median,
                    lineage_id: Some(lineage_id),
                });
                if metrics.median_birth_depth.is_none() {
                    metrics.population = u32::try_from(depths.len()).unwrap_or(u32::MAX);
                    metrics.median_birth_depth = Some(median);
                    metrics.median_birth_depth_x2 = Some(median_x2);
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

        let events = self.submit_reasons(tick, reasons, metrics);
        for event in &events {
            for reason in &event.reasons {
                if let MilestoneReason::GenerationThreshold {
                    threshold,
                    lineage_id,
                    ..
                } = reason
                {
                    match lineage_id {
                        None => {
                            if *threshold > self.state.generation.highest_threshold_emitted {
                                self.state.generation.highest_threshold_emitted = *threshold;
                            }
                        }
                        Some(lineage_id) => {
                            let entry = self
                                .state
                                .generation
                                .per_lineage_highest_threshold_emitted
                                .entry(*lineage_id)
                                .or_insert(0);
                            if *threshold > *entry {
                                *entry = *threshold;
                            }
                        }
                    }
                }
            }
        }
        events
    }

    /// Observes a population count for crash and extinction detection.
    ///
    /// Extinction is evaluated on every call (`previous > 0 && current == 0`,
    /// one event per extinction episode; an empty world at tick 0 emits
    /// nothing). Crash sampling only happens on ticks that are multiples of
    /// `sample_interval_ticks` (once per 60 ticks by default). The baseline is
    /// the floored median of the previous `crash_window_samples` samples,
    /// requiring a full window and `baseline >= crash_min_baseline`; crash
    /// fires when `population <= (100 - crash_drop_percent)%` of baseline
    /// (default `<= 20%`, equality included). After a trigger the baseline is
    /// saved, `armed = false`, and a cooldown of `crash_cooldown_ticks` starts.
    /// Rearm requires cooldown expiry and `crash_rearm_samples` consecutive
    /// samples at `>= crash_rearm_percent` of the saved baseline. Crash and
    /// extinction at the same tick coalesce into one event.
    pub fn observe_population(&mut self, tick: Tick, population: u32) -> Vec<MilestoneEvent> {
        let mut reasons = Vec::new();
        if population > self.state.crash.highest_population {
            self.state.crash.highest_population = population;
        }

        if population > 0 {
            self.state.extinction.seen_life = true;
            self.state.extinction.previous_positive = true;
            self.state.extinction.emitted = false;
            self.state.extinction.last_nonzero_population = population;
        } else if self.state.extinction.previous_positive && !self.state.extinction.emitted {
            self.state.extinction.emitted = true;
            self.state.extinction.previous_positive = false;
            reasons.push(MilestoneReason::Extinction {
                last_population: self.state.extinction.last_nonzero_population,
            });
        }

        let sample_due = self.is_population_sample_due(tick)
            && self
                .state
                .crash
                .last_sample_tick
                .is_none_or(|last| tick > last);
        let baseline = if sample_due {
            self.process_crash_sample(tick, population, &mut reasons)
        } else {
            None
        };

        let metrics = MilestoneMetrics {
            population,
            baseline_population: baseline,
            ..Default::default()
        };
        self.submit_reasons(tick, reasons, metrics)
    }

    fn process_crash_sample(
        &mut self,
        tick: Tick,
        population: u32,
        reasons: &mut Vec<MilestoneReason>,
    ) -> Option<u32> {
        let window_samples = usize::try_from(self.config.crash_window_samples)
            .unwrap_or(usize::MAX)
            .max(1);
        let full_window = self.state.crash.samples.len() >= window_samples;
        let baseline = if full_window {
            median_population(&self.state.crash.samples)
        } else {
            None
        };
        let baseline_qualifies =
            baseline.is_some_and(|value| value >= self.config.crash_min_baseline);

        if self.state.crash.armed {
            if let (Some(baseline_value), true) = (baseline, baseline_qualifies) {
                let remaining_percent =
                    100u32.saturating_sub(self.config.crash_drop_percent.min(100));
                let crashed = u128::from(population) * 100
                    <= u128::from(baseline_value) * u128::from(remaining_percent);
                if crashed {
                    self.state.crash.armed = false;
                    self.state.crash.saved_baseline = Some(baseline_value);
                    self.state.crash.rearm_streak = 0;
                    self.state.crash.last_trigger_tick = Some(tick);
                    self.state.crash.cooldown_until_tick = Some(Tick(
                        tick.get().saturating_add(self.config.crash_cooldown_ticks),
                    ));
                    let drop = baseline_value.saturating_sub(population);
                    let actual_drop_percent =
                        u32::try_from(u64::from(drop) * 100 / u64::from(baseline_value.max(1)))
                            .unwrap_or(u32::MAX);
                    reasons.push(MilestoneReason::PopulationCrash {
                        baseline: baseline_value,
                        population,
                        drop_percent: actual_drop_percent,
                    });
                }
            }
        } else {
            let cooldown_expired = self
                .state
                .crash
                .cooldown_until_tick
                .is_none_or(|until| tick.get() >= until.get());
            if cooldown_expired {
                let saved_baseline = self.state.crash.saved_baseline.unwrap_or(0);
                let rearm_percent = self.config.crash_rearm_percent.min(100);
                let strong_enough = u128::from(population) * 100
                    >= u128::from(saved_baseline) * u128::from(rearm_percent);
                if strong_enough {
                    self.state.crash.rearm_streak = self.state.crash.rearm_streak.saturating_add(1);
                    if self.state.crash.rearm_streak >= self.config.crash_rearm_samples.max(1) {
                        self.state.crash.armed = true;
                        self.state.crash.saved_baseline = None;
                        self.state.crash.rearm_streak = 0;
                        self.state.crash.cooldown_until_tick = None;
                    }
                } else {
                    self.state.crash.rearm_streak = 0;
                }
            } else {
                self.state.crash.rearm_streak = 0;
            }
        }

        self.state.crash.samples.push_back((tick, population));
        while self.state.crash.samples.len() > window_samples {
            self.state.crash.samples.pop_front();
        }
        self.state.crash.last_sample_tick = Some(tick);
        baseline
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

        if let Some(existing) = self.state.multicellular.streaks.get(&obs.organism_id)
            && obs.tick < existing.last_tick
        {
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
            let events = self.submit_reasons(obs.tick, vec![reason], metrics);
            if !events.is_empty() {
                self.state.multicellular.emitted = true;
                self.state.multicellular.streaks.clear();
            }
            return events;
        }
        Vec::new()
    }

    /// Observes one new-lineage sample.
    ///
    /// The milestone fires once per lineage when the distance threshold,
    /// minimum living descendants and minimum vertical transmissions all hold
    /// continuously for at least the persistence window (defaults: distance
    /// `>= 0.35`, descendants `>= 8`, transmissions `>= 2`, `600` ticks). A
    /// failure of any criterion resets the streak. A stale tick older than the
    /// lineage streak's last tick is ignored.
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
        if let Some(streak) = self.state.new_lineage.streaks.get(&obs.lineage_id)
            && obs.tick < streak.last_tick
        {
            return Vec::new();
        }
        let distance = obs.effective_distance();
        let threshold = self.config.new_lineage_novelty_threshold;
        let qualifies = distance >= threshold
            && obs.living_descendants >= self.config.new_lineage_min_descendants
            && obs.vertical_transmissions >= self.config.new_lineage_min_vertical_transmissions;
        if !qualifies {
            self.state.new_lineage.streaks.remove(&obs.lineage_id);
            return Vec::new();
        }

        let persistence = self.config.new_lineage_persistence_ticks;
        let streak = self
            .state
            .new_lineage
            .streaks
            .entry(obs.lineage_id)
            .or_insert(LineageNoveltyStreak {
                start_tick: obs.tick,
                last_tick: obs.tick,
                novelty: distance,
            });
        streak.last_tick = obs.tick;
        streak.novelty = distance;
        let sustained_ticks = streak
            .last_tick
            .get()
            .saturating_sub(streak.start_tick.get());

        if sustained_ticks >= persistence {
            let lineage_id = obs.lineage_id;
            let reason = MilestoneReason::NewLineage {
                lineage_id,
                novelty: distance,
                sustained_ticks,
            };
            let metrics = MilestoneMetrics {
                lineage_id: Some(lineage_id),
                lineage_distance: Some(distance),
                living_descendants: Some(obs.living_descendants),
                vertical_transmissions: Some(obs.vertical_transmissions),
                ..Default::default()
            };
            let events = self.submit_reasons(obs.tick, vec![reason], metrics);
            if !events.is_empty() {
                self.state.new_lineage.streaks.remove(&lineage_id);
                self.state.new_lineage.emitted_lineages.insert(lineage_id);
            }
            return events;
        }
        Vec::new()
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
        // Crash has its own dedicated cooldown and rearm state.
        if category != MilestoneCategory::PopulationCrash
            && !category.is_critical()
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

fn median_population(samples: &VecDeque<(Tick, u32)>) -> Option<u32> {
    if samples.is_empty() {
        return None;
    }
    let mut values: Vec<u32> = samples.iter().map(|(_, population)| *population).collect();
    values.sort_unstable();
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        Some(values[mid])
    } else {
        Some(
            u32::try_from((u64::from(values[mid - 1]) + u64::from(values[mid])) / 2)
                .unwrap_or(u32::MAX),
        )
    }
}

fn initial_next_threshold(high_water_x2: Option<u64>, high_water: Option<Fx>, step: u32) -> u32 {
    if step == 0 {
        return 0;
    }
    let whole = if let Some(x2) = high_water_x2 {
        x2 / 2
    } else if let Some(value) = high_water {
        u64::try_from(value.floor().max(0)).unwrap_or(0)
    } else {
        0
    };
    let level = whole / u64::from(step);
    let next = level.saturating_add(1).saturating_mul(u64::from(step));
    u32::try_from(next).unwrap_or(u32::MAX)
}

fn advance_thresholds(mut next: u32, median_x2: u64, step: u32) -> (Option<u32>, u32) {
    if step == 0 {
        return (None, next);
    }
    if next == 0 {
        next = step;
    }
    let mut highest: Option<u32> = None;
    loop {
        let threshold_x2 = u64::from(next).saturating_mul(2);
        if median_x2 < threshold_x2 {
            break;
        }
        highest = Some(next);
        match next.checked_add(step) {
            Some(value) => next = value,
            None => {
                next = u32::MAX;
                break;
            }
        }
    }
    (highest, next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crash_config() -> DetectorConfig {
        DetectorConfig {
            sample_interval_ticks: 1,
            crash_window_samples: 5,
            crash_min_baseline: 20,
            crash_cooldown_ticks: 10,
            crash_rearm_samples: 3,
            ..DetectorConfig::default()
        }
    }

    #[test]
    fn default_config_matches_target_policy() {
        let config = DetectorConfig::default();
        assert_eq!(config.generation_step, 100);
        assert_eq!(config.sample_interval_ticks, 60);
        assert_eq!(config.crash_window_samples, 60);
        assert_eq!(config.crash_min_baseline, 20);
        assert_eq!(config.crash_drop_percent, 80);
        assert_eq!(config.crash_cooldown_ticks, 3600);
        assert_eq!(config.crash_rearm_percent, 50);
        assert_eq!(config.crash_rearm_samples, 10);
        assert_eq!(config.new_lineage_novelty_threshold, Fx::from_raw(22_937));
        assert_eq!(config.new_lineage_persistence_ticks, 600);
        assert_eq!(config.new_lineage_min_descendants, 8);
        assert_eq!(config.new_lineage_min_vertical_transmissions, 2);
        assert_eq!(config.category_caps.extinction, None);
        assert_eq!(config.category_caps.multicellular, Some(1));
    }

    fn generation_config_with(cooldown_ticks: u64) -> DetectorConfig {
        DetectorConfig {
            cooldown_ticks,
            ..DetectorConfig::default()
        }
    }

    #[test]
    fn generation_thresholds_state_high_water_and_per_lineage_coalescing() {
        let mut detector = MilestoneDetector::new(generation_config_with(0));
        assert!(detector.observe_generation(Tick(1), &[], &[]).is_empty());
        assert_eq!(detector.state().generation.overall_high_water, None);
        assert_eq!(detector.state().generation.next_generation_threshold, 0);

        // Below the first threshold: high-water tracks 99, next threshold 100.
        assert!(
            detector
                .observe_generation(Tick(2), &[99, 99, 99], &[])
                .is_empty()
        );
        assert_eq!(
            detector.state().generation.overall_high_water,
            Some(Fx::from_int(99))
        );
        assert_eq!(detector.state().generation.next_generation_threshold, 100);
        assert_eq!(detector.state().generation.highest_threshold_emitted, 0);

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
        assert_eq!(events[0].metrics.median_birth_depth_x2, Some(200));
        assert_eq!(events[0].metrics.max_birth_depth, Some(100));
        assert_eq!(events[0].metrics.generation_threshold, Some(100));
        assert_eq!(detector.state().generation.next_generation_threshold, 200);
        assert_eq!(detector.state().generation.highest_threshold_emitted, 100);

        // Jump from level 1 to level 3: coalesces to highest 300 and advances next to 400.
        let events = detector.observe_generation(Tick(4), &[350, 350, 350], &[]);
        assert_eq!(
            events[0].reasons,
            vec![MilestoneReason::GenerationThreshold {
                threshold: 300,
                median_birth_depth: Fx::from_int(350),
                lineage_id: None,
            }]
        );
        assert_eq!(detector.state().generation.next_generation_threshold, 400);
        assert_eq!(detector.state().generation.highest_threshold_emitted, 300);
        // High-water is preserved: 250 does not regress or re-open thresholds.
        assert!(
            detector
                .observe_generation(Tick(5), &[250, 250, 250], &[])
                .is_empty()
        );

        // Exact doubled median comparison: [99, 100] -> median 99.5 does not cross 100.
        let mut exact = MilestoneDetector::new(generation_config_with(0));
        assert!(
            exact
                .observe_generation(Tick(1), &[99, 100], &[])
                .is_empty()
        );
        assert_eq!(exact.state().generation.next_generation_threshold, 100);
        let events = exact.observe_generation(Tick(2), &[100], &[]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].metrics.median_birth_depth_x2, Some(200));

        // Overall and per-lineage crossings at the same tick coalesce.
        let mut detector = MilestoneDetector::new(generation_config_with(0));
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
        assert!(
            detector
                .observe_generation(Tick(21), &[], &[(7, &[200, 200])])
                .is_empty()
        );
    }

    #[test]
    fn generation_large_depths_use_exact_x2_and_reload_continues_thresholds() {
        let mut detector = MilestoneDetector::new(generation_config_with(0));
        // Large depth beyond Fx saturation still crosses exact thresholds.
        let events = detector.observe_generation(Tick(1), &[40_000], &[]);
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].reasons,
            vec![MilestoneReason::GenerationThreshold {
                threshold: 40_000,
                median_birth_depth: Fx::MAX,
                lineage_id: None,
            }]
        );
        assert_eq!(events[0].metrics.median_birth_depth_x2, Some(80_000));
        assert_eq!(
            detector.state().generation.next_generation_threshold,
            40_100
        );
        assert_eq!(
            detector.state().generation.highest_threshold_emitted,
            40_000
        );

        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(generation_config_with(0), state);
        // Reload must not re-open 40_000.
        assert!(
            detector
                .observe_generation(Tick(2), &[40_000], &[])
                .is_empty()
        );
        let events = detector.observe_generation(Tick(3), &[40_100], &[]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].metrics.generation_threshold, Some(40_100));
    }

    #[test]
    fn high_water_cooldown_and_reload_survive_without_reopening_thresholds() {
        let config = DetectorConfig::default(); // cooldown 1000, step 100
        let mut detector = MilestoneDetector::new(config.clone());
        let events = detector.observe_generation(Tick(0), &[100, 100, 100], &[]);
        assert_eq!(events.len(), 1);
        assert_eq!(detector.state().generation.highest_threshold_emitted, 100);
        assert_eq!(detector.state().generation.next_generation_threshold, 200);

        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(config.clone(), state);
        assert!(
            detector
                .observe_generation(Tick(1000), &[100, 100, 100], &[])
                .is_empty()
        );
        let events = detector.observe_generation(Tick(1100), &[200, 200, 200], &[]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].metrics.generation_threshold, Some(200));

        // Threshold 300 within cooldown is suppressed and not re-opened later.
        assert!(
            detector
                .observe_generation(Tick(1200), &[300, 300, 300], &[])
                .is_empty()
        );
        assert_eq!(
            detector.state().generation.overall_high_water,
            Some(Fx::from_int(300))
        );
        assert_eq!(detector.state().generation.next_generation_threshold, 400);
        assert_eq!(detector.state().generation.highest_threshold_emitted, 200);

        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(config.clone(), state);
        // Suppressed 300 stays closed after reload even when cooldown elapsed.
        assert!(
            detector
                .observe_generation(Tick(2100), &[300, 300, 300], &[])
                .is_empty()
        );
        let events = detector.observe_generation(Tick(2100), &[400, 400, 400], &[]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].metrics.generation_threshold, Some(400));
        assert_eq!(detector.state().generation.highest_threshold_emitted, 400);

        // Per-lineage threshold state survives reload too.
        let lineage_config = generation_config_with(0);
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
    fn crash_requires_full_window_and_min_baseline_with_equality_trigger() {
        // Window of 5 samples; below baseline minimum 20.
        let config = DetectorConfig {
            sample_interval_ticks: 1,
            crash_window_samples: 5,
            crash_min_baseline: 20,
            ..DetectorConfig::default()
        };
        let mut low = MilestoneDetector::new(config.clone());
        for tick in 0..5 {
            assert!(low.observe_population(Tick(tick), 19).is_empty());
        }
        assert_eq!(low.state().crash.samples.len(), 5);
        // Full window now, but baseline 19 < 20 -> no crash (positive pop avoids extinction).
        assert!(low.observe_population(Tick(5), 1).is_empty());
        assert!(low.state().crash.armed);

        // Full window requirement: window not yet full at tick 4 with only 4 samples.
        let mut fill = MilestoneDetector::new(config.clone());
        for tick in 0..4 {
            assert!(fill.observe_population(Tick(tick), 100).is_empty());
        }
        assert!(fill.observe_population(Tick(4), 5).is_empty());
        assert!(fill.state().crash.armed);
        // Tick 5 sees the previous 5 samples (100 each) -> triggers.
        let events = fill.observe_population(Tick(5), 20);
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].reasons,
            vec![MilestoneReason::PopulationCrash {
                baseline: 100,
                population: 20,
                drop_percent: 80,
            }]
        );
        assert_eq!(events[0].metrics.baseline_population, Some(100));
        assert!(!fill.state().crash.armed);
        assert_eq!(fill.state().crash.saved_baseline, Some(100));
        assert_eq!(fill.state().crash.last_trigger_tick, Some(Tick(5)));
        assert_eq!(fill.state().crash.cooldown_until_tick, Some(Tick(3605)));

        // Equality boundary with a smaller config: baseline 20, threshold 4 fires.
        let small = DetectorConfig {
            crash_cooldown_ticks: 3,
            crash_rearm_samples: 2,
            ..config
        };
        let mut edge = MilestoneDetector::new(small.clone());
        for tick in 0..5 {
            assert!(edge.observe_population(Tick(tick), 20).is_empty());
        }
        // Baseline 20, population 5 > floor(20/5)=4 -> no trigger.
        assert!(edge.observe_population(Tick(5), 5).is_empty());
        assert!(edge.state().crash.armed);
        // Previous 5 samples are [20,20,20,20,5] -> median 20; population 4 fires.
        let events = edge.observe_population(Tick(6), 4);
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].reasons,
            vec![MilestoneReason::PopulationCrash {
                baseline: 20,
                population: 4,
                drop_percent: 80,
            }]
        );
    }

    #[test]
    fn crash_sampling_interval_window_and_custom_median() {
        let config = DetectorConfig {
            sample_interval_ticks: 60,
            crash_window_samples: 60,
            ..DetectorConfig::default()
        };
        let mut detector = MilestoneDetector::new(config);
        // Non-due ticks do not sample (extinction still follows every tick).
        for tick in 0..60 {
            assert!(detector.observe_population(Tick(tick), 100).is_empty());
        }
        assert_eq!(detector.state().crash.samples.len(), 1);
        assert_eq!(
            detector.state().crash.samples.front().copied(),
            Some((Tick(0), 100))
        );
        for step in 1..=59 {
            assert!(detector.observe_population(Tick(step * 60), 100).is_empty());
        }
        // 60 samples stored (ticks 0..3540), queue capacity is 60.
        assert_eq!(detector.state().crash.samples.len(), 60);
        // Tick 3600 sees 60 previous samples -> full window -> trigger on 10.
        let events = detector.observe_population(Tick(3600), 10);
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].reasons,
            vec![MilestoneReason::PopulationCrash {
                baseline: 100,
                population: 10,
                drop_percent: 90,
            }]
        );
        // Duplicate tick sample is ignored (no double trigger/rearm count).
        assert!(detector.observe_population(Tick(3600), 100).is_empty());
        // Second sample at 3660 with 100 (armed false, cooldown) does not crash.
        assert!(detector.observe_population(Tick(3660), 100).is_empty());
    }

    #[test]
    fn crash_cooldown_rearm_rules_and_reload() {
        let config = crash_config();
        let mut detector = MilestoneDetector::new(config.clone());
        for tick in 0..5 {
            assert!(detector.observe_population(Tick(tick), 100).is_empty());
        }
        // Trigger at tick 5: baseline 100, cooldown until tick 15.
        let events = detector.observe_population(Tick(5), 10);
        assert_eq!(events.len(), 1);
        assert!(!detector.state().crash.armed);
        assert_eq!(detector.state().crash.saved_baseline, Some(100));
        assert_eq!(detector.state().crash.cooldown_until_tick, Some(Tick(15)));

        // During cooldown even 100% population does not count toward rearm.
        for tick in 6..15 {
            assert!(detector.observe_population(Tick(tick), 100).is_empty());
        }
        assert_eq!(detector.state().crash.rearm_streak, 0);
        // At tick 15 cooldown expired: sample 1 of 3.
        assert!(detector.observe_population(Tick(15), 100).is_empty());
        assert_eq!(detector.state().crash.rearm_streak, 1);
        // 49% of saved baseline resets the streak.
        assert!(detector.observe_population(Tick(16), 49).is_empty());
        assert_eq!(detector.state().crash.rearm_streak, 0);
        // Exactly 50% counts again: 3 consecutive samples rearm.
        assert!(detector.observe_population(Tick(17), 50).is_empty());
        assert_eq!(detector.state().crash.rearm_streak, 1);
        // Reload mid-rearm preserves streak, saved baseline and cooldown.
        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(config.clone(), state);
        assert_eq!(detector.state().crash.rearm_streak, 1);
        assert!(detector.observe_population(Tick(18), 50).is_empty());
        assert_eq!(detector.state().crash.rearm_streak, 2);
        assert!(!detector.state().crash.armed);
        assert!(detector.observe_population(Tick(19), 50).is_empty());
        assert!(detector.state().crash.armed);
        assert_eq!(detector.state().crash.rearm_streak, 0);
        assert_eq!(detector.state().crash.saved_baseline, None);

        // Reload after rearm cannot duplicate the old crash; build a new steady
        // baseline and verify a later crash fires once more.
        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(config.clone(), state);
        for tick in 20..25 {
            assert!(detector.observe_population(Tick(tick), 100).is_empty());
        }
        let events = detector.observe_population(Tick(25), 20);
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].reasons,
            vec![MilestoneReason::PopulationCrash {
                baseline: 100,
                population: 20,
                drop_percent: 80,
            }]
        );
        // Disarmed: repeating the low value does not duplicate after reload.
        assert!(detector.observe_population(Tick(26), 20).is_empty());
        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(config, state);
        assert!(detector.observe_population(Tick(27), 20).is_empty());
    }

    #[test]
    fn crash_disabled_safely_with_zero_interval_or_window() {
        for config in [
            DetectorConfig {
                sample_interval_ticks: 0,
                ..DetectorConfig::default()
            },
            DetectorConfig {
                crash_window_samples: 0,
                ..DetectorConfig::default()
            },
        ] {
            let mut detector = MilestoneDetector::new(config);
            for tick in 0..200 {
                assert!(detector.observe_population(Tick(tick), 100).is_empty());
            }
            assert!(detector.state().crash.samples.is_empty());
            assert!(detector.state().crash.armed);
        }
    }

    #[test]
    fn extinction_once_per_episode_coalesces_with_crash_and_reloads() {
        let config = crash_config();
        // Empty world at tick 0: no extinction event.
        let mut empty = MilestoneDetector::new(config.clone());
        assert!(empty.observe_population(Tick(0), 0).is_empty());
        assert!(!empty.state().extinction.emitted);
        assert!(!empty.state().extinction.previous_positive);

        let mut detector = MilestoneDetector::new(config.clone());
        // Life appears and crash window fills to baseline 100.
        for tick in 0..5 {
            assert!(detector.observe_population(Tick(tick), 100).is_empty());
        }
        // At tick 5 population 0: crash + extinction coalesce into one event.
        let events = detector.observe_population(Tick(5), 0);
        assert_eq!(events.len(), 1);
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

        // Staying empty never re-emits extinction (same episode), even reloaded.
        assert!(detector.observe_population(Tick(6), 0).is_empty());
        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(config.clone(), state);
        assert!(detector.observe_population(Tick(7), 0).is_empty());
        assert!(!detector.state().extinction.previous_positive);

        // Life returns: new episode armed (previous_positive true, emitted reset).
        assert!(detector.observe_population(Tick(8), 30).is_empty());
        assert!(detector.state().extinction.previous_positive);
        assert!(!detector.state().extinction.emitted);
        let events = detector.observe_population(Tick(9), 0);
        assert_eq!(events.len(), 1);
        assert!(
            events[0]
                .reasons
                .iter()
                .any(|reason| matches!(reason, MilestoneReason::Extinction { .. }))
        );
        assert!(
            events[0]
                .reasons
                .iter()
                .all(|reason| !matches!(reason, MilestoneReason::PopulationCrash { .. }))
        );

        // One more episode fires once more; caps allow one per episode.
        assert!(detector.observe_population(Tick(10), 30).is_empty());
        let events = detector.observe_population(Tick(11), 0);
        assert_eq!(
            events[0]
                .reasons
                .iter()
                .filter(|reason| matches!(reason, MilestoneReason::Extinction { .. }))
                .count(),
            1
        );

        // Explicit cap of 1 still limits extinction globally.
        let capped = MilestoneDetector::new(DetectorConfig {
            category_caps: CategoryCaps {
                extinction: Some(1),
                ..CategoryCaps::default()
            },
            ..config
        });
        let mut capped = capped;
        assert!(capped.observe_population(Tick(0), 10).is_empty());
        assert_eq!(capped.observe_population(Tick(1), 0).len(), 1);
        assert!(capped.observe_population(Tick(2), 10).is_empty());
        assert!(capped.observe_population(Tick(3), 0).is_empty());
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

        for tick in [0, 1000, 2000] {
            assert!(
                detector
                    .observe_multicellular(&make(tick, 3, true, true))
                    .is_empty()
            );
        }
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

        let mut reset = MilestoneDetector::new(config);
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
    }

    #[test]
    fn new_lineage_requires_distance_descendants_transmissions_and_persistence() {
        let config = DetectorConfig {
            cooldown_ticks: 0,
            ..DetectorConfig::default()
        };
        let mut detector = MilestoneDetector::new(config.clone());
        let maybe = |tick: u64,
                     lineage: u64,
                     distance: Fx,
                     descendants: u32,
                     transmissions: u32| {
            NewLineageObservation::new(Tick(tick), lineage, distance, descendants, transmissions)
        };
        let distance_ok = Fx::from_ratio(7, 20);

        // Distance below 0.35 resets/no event.
        assert!(
            detector
                .observe_new_lineage(&maybe(0, 5, Fx::from_ratio(34, 100), 8, 2))
                .is_empty()
        );
        assert!(detector.state().new_lineage.streaks.is_empty());

        // Exact threshold 0.35 qualifies; started at tick 0.
        assert!(
            detector
                .observe_new_lineage(&maybe(0, 5, distance_ok, 8, 2))
                .is_empty()
        );
        // Descendants below 8 resets.
        assert!(
            detector
                .observe_new_lineage(&maybe(100, 5, distance_ok, 7, 2))
                .is_empty()
        );
        assert!(!detector.state().new_lineage.streaks.contains_key(&5));

        // Restart at tick 200, transmissions below 2 resets.
        assert!(
            detector
                .observe_new_lineage(&maybe(200, 5, distance_ok, 8, 2))
                .is_empty()
        );
        assert!(
            detector
                .observe_new_lineage(&maybe(300, 5, distance_ok, 8, 1))
                .is_empty()
        );
        assert!(!detector.state().new_lineage.streaks.contains_key(&5));

        // Restart at tick 400 and persist until 999 (<600 ticks): no event.
        assert!(
            detector
                .observe_new_lineage(&maybe(400, 5, distance_ok, 8, 2))
                .is_empty()
        );
        assert!(
            detector
                .observe_new_lineage(&maybe(999, 5, distance_ok, 10, 3))
                .is_empty()
        );
        // Reload mid-streak; stale tick is ignored; at 1000 sustained 600 emits.
        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(config.clone(), state);
        assert!(
            detector
                .observe_new_lineage(&maybe(900, 5, distance_ok, 10, 3))
                .is_empty()
        );
        let events = detector.observe_new_lineage(&maybe(1000, 5, distance_ok, 10, 3));
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].reasons,
            vec![MilestoneReason::NewLineage {
                lineage_id: 5,
                novelty: distance_ok,
                sustained_ticks: 600,
            }]
        );
        assert_eq!(events[0].metrics.lineage_id, Some(5));
        assert_eq!(events[0].metrics.lineage_distance, Some(distance_ok));
        assert_eq!(events[0].metrics.living_descendants, Some(10));
        assert_eq!(events[0].metrics.vertical_transmissions, Some(3));

        // Once per lineage, preserved across reload.
        assert!(
            detector
                .observe_new_lineage(&maybe(1100, 5, distance_ok, 10, 3))
                .is_empty()
        );
        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(config.clone(), state);
        assert!(
            detector
                .observe_new_lineage(&maybe(5000, 5, distance_ok, 10, 3))
                .is_empty()
        );

        // Legacy novelty field fallback works when distance is zero.
        let mut legacy = MilestoneDetector::new(DetectorConfig {
            new_lineage_persistence_ticks: 10,
            cooldown_ticks: 0,
            ..DetectorConfig::default()
        });
        let obs = NewLineageObservation {
            tick: Tick(0),
            lineage_id: 9,
            novelty: Fx::from_ratio(4, 10),
            distance: Fx::ZERO,
            living_descendants: 8,
            vertical_transmissions: 2,
        };
        assert!(legacy.observe_new_lineage(&obs).is_empty());
        let obs2 = NewLineageObservation {
            tick: Tick(10),
            ..obs
        };
        let events = legacy.observe_new_lineage(&obs2);
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].metrics.lineage_distance,
            Some(Fx::from_ratio(4, 10))
        );
    }

    #[test]
    fn category_caps_cooldowns_and_cloned_state_reproduce_identically() {
        let config = DetectorConfig {
            category_caps: CategoryCaps {
                generation: Some(2),
                ..CategoryCaps::default()
            },
            ..generation_config_with(0)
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
        let events = detector.observe_generation(Tick(3), &[300, 300], &[]);
        assert!(events.is_empty());
        let state = detector.state().clone();
        let mut detector = MilestoneDetector::from_state(config.clone(), state.clone());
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
        assert_eq!(
            detector.state().generation.overall_high_water,
            Some(Fx::from_int(400))
        );

        // Cooldown suppresses a second generation event within the window.
        let mut cooldown = MilestoneDetector::new(generation_config_with(1000));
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

        // Cloned/restored state evolves identically with no duplicate events.
        let mut a = MilestoneDetector::from_state(config.clone(), state.clone());
        let mut b = MilestoneDetector::from_state(config, state);
        let a_events = a.observe_generation(Tick(5), &[500, 500], &[]);
        let b_events = b.observe_generation(Tick(5), &[500, 500], &[]);
        assert_eq!(a_events, b_events);
        assert_eq!(a.state(), b.state());
        assert!(a_events.is_empty());

        // Critical extinction is not gated by the generic cooldown.
        let mut critical = MilestoneDetector::new(DetectorConfig {
            cooldown_ticks: 10_000,
            ..DetectorConfig::default()
        });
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
