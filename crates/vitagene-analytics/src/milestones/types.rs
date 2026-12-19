use vitagene_core::{Fx, OrganismId, Tick};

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
