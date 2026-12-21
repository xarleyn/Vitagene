use std::collections::{BTreeMap, BTreeSet, VecDeque};

use vitagene_core::{Fx, OrganismId, Tick};

use super::types::MilestoneCategory;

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
