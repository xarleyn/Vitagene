//! Contextual onboarding: UI guidance over existing tools, never a simulation
//! rule or bonus (`docs/16-game-modes-and-scenarios.md` §16.5).
//!
//! State is owned by the UI session only. Every method here is pure UI state
//! mutation: no bridge, host or world access is possible from this module.

/// Steps mirror the practical onboarding route in `docs/16` §16.5, including
/// honest mentions of features that are not wired yet.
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
}

/// Onboarding session state: current step, completed flags, dismissal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardingState {
    pub current: usize,
    pub completed: [bool; 6],
    pub dismissed: bool,
    pub finished: bool,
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

    /// Marks the current step completed and moves to the next step, or marks
    /// the tour finished on the last step.
    pub fn advance(&mut self) {
        if self.current < OnboardingStep::ALL.len() {
            self.completed[self.current] = true;
        }
        if self.current + 1 < OnboardingStep::ALL.len() {
            self.current += 1;
        } else {
            self.finished = true;
        }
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
