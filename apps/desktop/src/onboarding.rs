//! Contextual onboarding: UI guidance over existing tools, never a simulation
//! rule or bonus (`docs/16-game-modes-and-scenarios.md` §16.5).
//!
//! State is owned by the UI session only. Every method here is pure UI state
//! mutation: no bridge, host or world access is possible from this module.
//! Steps complete only from real UI events recorded by the desktop shell;
//! Next/Back navigate without marking anything completed.

/// Steps mirror the practical onboarding route in `docs/16` §16.5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OnboardingStep {
    LaunchObserve,
    ControlExperiment,
    TraceDebug,
    CheckpointBranch,
    GenomeLab,
    EnvironmentExperiment,
}

impl OnboardingStep {
    pub const ALL: [OnboardingStep; 6] = [
        OnboardingStep::LaunchObserve,
        OnboardingStep::ControlExperiment,
        OnboardingStep::TraceDebug,
        OnboardingStep::CheckpointBranch,
        OnboardingStep::GenomeLab,
        OnboardingStep::EnvironmentExperiment,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            OnboardingStep::LaunchObserve => "observe",
            OnboardingStep::ControlExperiment => "control",
            OnboardingStep::TraceDebug => "trace",
            OnboardingStep::CheckpointBranch => "checkpoint",
            OnboardingStep::GenomeLab => "genome_lab",
            OnboardingStep::EnvironmentExperiment => "environment",
        }
    }

    pub const fn title_key(self) -> &'static str {
        match self {
            OnboardingStep::LaunchObserve => "onboarding.step.observe.title",
            OnboardingStep::ControlExperiment => "onboarding.step.control.title",
            OnboardingStep::TraceDebug => "onboarding.step.trace.title",
            OnboardingStep::CheckpointBranch => "onboarding.step.checkpoint.title",
            OnboardingStep::GenomeLab => "onboarding.step.genome_lab.title",
            OnboardingStep::EnvironmentExperiment => "onboarding.step.environment.title",
        }
    }

    pub const fn body_key(self) -> &'static str {
        match self {
            OnboardingStep::LaunchObserve => "onboarding.step.observe.body",
            OnboardingStep::ControlExperiment => "onboarding.step.control.body",
            OnboardingStep::TraceDebug => "onboarding.step.trace.body",
            OnboardingStep::CheckpointBranch => "onboarding.step.checkpoint.body",
            OnboardingStep::GenomeLab => "onboarding.step.genome_lab.body",
            OnboardingStep::EnvironmentExperiment => "onboarding.step.environment.body",
        }
    }

    /// Game View title without protocol/developer jargon (VIT-192).
    pub const fn game_title_key(self) -> &'static str {
        match self {
            OnboardingStep::LaunchObserve => "onboarding.game.observe.title",
            OnboardingStep::ControlExperiment => "onboarding.game.control.title",
            OnboardingStep::TraceDebug => "onboarding.game.trace.title",
            OnboardingStep::CheckpointBranch => "onboarding.game.checkpoint.title",
            OnboardingStep::GenomeLab => "onboarding.game.genome_lab.title",
            OnboardingStep::EnvironmentExperiment => "onboarding.game.environment.title",
        }
    }

    /// Game View body without protocol/developer jargon (VIT-192).
    pub const fn game_body_key(self) -> &'static str {
        match self {
            OnboardingStep::LaunchObserve => "onboarding.game.observe.body",
            OnboardingStep::ControlExperiment => "onboarding.game.control.body",
            OnboardingStep::TraceDebug => "onboarding.game.trace.body",
            OnboardingStep::CheckpointBranch => "onboarding.game.checkpoint.body",
            OnboardingStep::GenomeLab => "onboarding.game.genome_lab.body",
            OnboardingStep::EnvironmentExperiment => "onboarding.game.environment.body",
        }
    }
}

/// Real UI events that complete onboarding steps. They are recorded only
/// after the corresponding UI action/reply actually happened (no simulated
/// or self-reported completion).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OnboardingEvent {
    Play,
    Pause,
    Step,
    CellDetailsLoaded,
    GenomeLoaded,
    TraceEnabled,
    BreakpointAdded,
    CheckpointCommitted,
    Forked,
    GenomeLabValidated,
    EnvironmentExperiment,
}

impl OnboardingEvent {
    pub const fn bit(self) -> u32 {
        match self {
            OnboardingEvent::Play => 1 << 0,
            OnboardingEvent::Pause => 1 << 1,
            OnboardingEvent::Step => 1 << 2,
            OnboardingEvent::CellDetailsLoaded => 1 << 3,
            OnboardingEvent::GenomeLoaded => 1 << 4,
            OnboardingEvent::TraceEnabled => 1 << 5,
            OnboardingEvent::BreakpointAdded => 1 << 6,
            OnboardingEvent::CheckpointCommitted => 1 << 7,
            OnboardingEvent::Forked => 1 << 8,
            OnboardingEvent::GenomeLabValidated => 1 << 9,
            OnboardingEvent::EnvironmentExperiment => 1 << 10,
        }
    }
}

/// Reason a step's Show-me target is currently blocked/unavailable. The
/// desktop computes this from honest bridge/selection state; the reason is
/// shown to the user and never hides the missing prerequisite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OnboardingBlock {
    NoFrame,
    SelectCell,
    CheckpointUnavailable,
    V2Unavailable,
}

impl OnboardingBlock {
    pub const fn reason_key(self) -> &'static str {
        match self {
            OnboardingBlock::NoFrame => "onboarding.blocked.no_frame",
            OnboardingBlock::SelectCell => "onboarding.blocked.select_cell",
            OnboardingBlock::CheckpointUnavailable => "onboarding.blocked.checkpoint_unavailable",
            OnboardingBlock::V2Unavailable => "onboarding.blocked.v2_unavailable",
        }
    }
}

const PLAY_PAUSE_STEP: u32 =
    OnboardingEvent::Play.bit() | OnboardingEvent::Pause.bit() | OnboardingEvent::Step.bit();
const CELL_OR_GENOME: u32 =
    OnboardingEvent::CellDetailsLoaded.bit() | OnboardingEvent::GenomeLoaded.bit();
const TRACE_AND_BREAKPOINT: u32 =
    OnboardingEvent::TraceEnabled.bit() | OnboardingEvent::BreakpointAdded.bit();
const SAVE_AND_FORK: u32 =
    OnboardingEvent::CheckpointCommitted.bit() | OnboardingEvent::Forked.bit();

/// Requirements per step: `(mask, require_all)`.
const STEP_REQUIREMENTS: [(u32, bool); 6] = [
    (PLAY_PAUSE_STEP, false),
    (CELL_OR_GENOME, false),
    (TRACE_AND_BREAKPOINT, true),
    (SAVE_AND_FORK, true),
    (OnboardingEvent::GenomeLabValidated.bit(), true),
    (OnboardingEvent::EnvironmentExperiment.bit(), true),
];

fn requirements_met(mask: u32, step: OnboardingStep) -> bool {
    let (required, all) = STEP_REQUIREMENTS[step as usize];
    if all {
        mask & required == required
    } else {
        mask & required != 0
    }
}

/// Onboarding session state: current step, completed flags, dismissal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardingState {
    pub current: usize,
    pub completed: [bool; 6],
    pub dismissed: bool,
    pub finished: bool,
    /// Transient in-session event mask used to require both trace+breakpoint
    /// and save+fork before completing those steps. Completed flags themselves
    /// are persisted through the UI session.
    pub event_mask: u32,
}

impl Default for OnboardingState {
    fn default() -> Self {
        Self::new()
    }
}

impl OnboardingState {
    pub const fn new() -> Self {
        Self {
            current: 0,
            completed: [false; 6],
            dismissed: false,
            finished: false,
            event_mask: 0,
        }
    }

    pub fn step(&self) -> OnboardingStep {
        OnboardingStep::ALL[self.current.min(OnboardingStep::ALL.len() - 1)]
    }

    pub fn step_index(&self) -> usize {
        self.current
    }

    pub fn progress(&self) -> (usize, usize) {
        (self.current + 1, OnboardingStep::ALL.len())
    }

    /// Onboarding banner is visible when not dismissed and not collapsed by
    /// the layout. `finished` still leaves the completion note visible until
    /// dismissed.
    pub fn is_visible(&self, panel_collapsed: bool) -> bool {
        !self.dismissed && !panel_collapsed
    }

    /// Navigation only: moves to the next step without changing completion.
    pub fn advance(&mut self) {
        if self.current + 1 < OnboardingStep::ALL.len() {
            self.current += 1;
        }
        // Never mark a step completed from navigation.
    }

    /// Moves back one step without clearing completed flags.
    pub fn back(&mut self) -> bool {
        if self.current == 0 {
            return false;
        }
        self.current -= 1;
        self.finished = false;
        true
    }

    /// Scroll to a specific step (e.g. from a command or test).
    pub fn goto(&mut self, index: usize) -> bool {
        if index >= OnboardingStep::ALL.len() {
            return false;
        }
        self.current = index;
        self.finished = false;
        true
    }

    /// Records one real UI event, sets its bit and completes any step whose
    /// requirements are now satisfied. Returns true if completion changed.
    pub fn record_event(&mut self, event: OnboardingEvent) -> bool {
        self.event_mask |= event.bit();
        let mut changed = false;
        for (index, step) in OnboardingStep::ALL.into_iter().enumerate() {
            if !self.completed[index] && requirements_met(self.event_mask, step) {
                self.completed[index] = true;
                changed = true;
            }
        }
        let all_done = self.completed.iter().all(|done| *done);
        if all_done && !self.finished {
            self.finished = true;
            changed = true;
        }
        changed
    }

    pub fn is_completed(&self, step: OnboardingStep) -> bool {
        self.completed[step as usize]
    }

    /// Requirement progress `(satisfied, total)` for a step, derived from real
    /// recorded events (or the persisted completed flag).
    pub fn requirement_progress(&self, step: OnboardingStep) -> (u8, u8) {
        if self.is_completed(step) {
            return (1, 1);
        }
        let (required, all) = STEP_REQUIREMENTS[step as usize];
        let total = required.count_ones() as u8;
        if all {
            let done = (self.event_mask & required).count_ones() as u8;
            (done, total)
        } else {
            let done = if self.event_mask & required != 0 {
                1
            } else {
                0
            };
            (done, 1)
        }
    }

    pub fn dismiss(&mut self) {
        self.dismissed = true;
    }

    /// Re-opens the tour at the current step without resetting progress.
    pub fn reopen(&mut self) {
        self.dismissed = false;
    }

    /// Toggles visibility from the UI (palette/top bar); toggling never
    /// touches simulation state.
    pub fn toggle(&mut self) {
        self.dismissed = !self.dismissed;
    }

    /// Resets to step 0 and clears progress (settings "Reset onboarding").
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn completed_count(&self) -> usize {
        self.completed.iter().filter(|done| **done).count()
    }
}

#[cfg(test)]
#[path = "../tests/unit/onboarding_tests.rs"]
mod onboarding_tests;
