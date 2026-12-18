//! Game modes, scenario catalog and the world-creation wizard.
//!
//! Scope (`docs/16-game-modes-and-scenarios.md`):
//! - the nine modes are UI session policy only (they never enter `state_hash`,
//!   checkpoints or the world and add no hidden mechanics);
//! - `Mode`, `Scenario` and `WorldConfig` are kept as three separate concepts;
//! - the wizard validates and stores a UI-local intent, but it never fakes a
//!   world launch: wire v1 / `SimBridge` have no `CreateWorld`/`LaunchScenario`
//!   command, so launch is always reported as explicitly `Unavailable`.

use std::fmt;

/// The nine game modes from `docs/01-vision.md` §1.6 (single source of truth).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GameMode {
    Genesis,
    GodMode,
    EvolutionLab,
    Survival,
    Arena,
    DirectedEvolution,
    Ecosystem,
    Observer,
    Multiverse,
}

impl GameMode {
    pub const ALL: [GameMode; 9] = [
        GameMode::Genesis,
        GameMode::GodMode,
        GameMode::EvolutionLab,
        GameMode::Survival,
        GameMode::Arena,
        GameMode::DirectedEvolution,
        GameMode::Ecosystem,
        GameMode::Observer,
        GameMode::Multiverse,
    ];

    /// Stable identifier (untranslated).
    pub const fn id(self) -> &'static str {
        match self {
            GameMode::Genesis => "genesis",
            GameMode::GodMode => "god_mode",
            GameMode::EvolutionLab => "evolution_lab",
            GameMode::Survival => "survival",
            GameMode::Arena => "arena",
            GameMode::DirectedEvolution => "directed_evolution",
            GameMode::Ecosystem => "ecosystem",
            GameMode::Observer => "observer",
            GameMode::Multiverse => "multiverse",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.id() == id)
    }

    /// Canonical mode name from `docs/01-vision.md` (kept stable, not
    /// translated; mode descriptions/statuses are localized).
    pub const fn canonical_name(self) -> &'static str {
        match self {
            GameMode::Genesis => "Genesis",
            GameMode::GodMode => "God Mode",
            GameMode::EvolutionLab => "Evolution Lab",
            GameMode::Survival => "Survival",
            GameMode::Arena => "Arena",
            GameMode::DirectedEvolution => "Directed Evolution",
            GameMode::Ecosystem => "Ecosystem",
            GameMode::Observer => "Observer",
            GameMode::Multiverse => "Multiverse",
        }
    }

    pub const fn description_key(self) -> &'static str {
        match self {
            GameMode::Genesis => "mode.genesis.desc",
            GameMode::GodMode => "mode.god_mode.desc",
            GameMode::EvolutionLab => "mode.evolution_lab.desc",
            GameMode::Survival => "mode.survival.desc",
            GameMode::Arena => "mode.arena.desc",
            GameMode::DirectedEvolution => "mode.directed_evolution.desc",
            GameMode::Ecosystem => "mode.ecosystem.desc",
            GameMode::Observer => "mode.observer.desc",
            GameMode::Multiverse => "mode.multiverse.desc",
        }
    }

    /// Honest status summary from `docs/16` §16.3 (protocol/world limits).
    pub const fn support_key(self) -> &'static str {
        match self {
            GameMode::Genesis => "mode.genesis.status",
            GameMode::GodMode => "mode.god_mode.status",
            GameMode::EvolutionLab => "mode.evolution_lab.status",
            GameMode::Survival => "mode.survival.status",
            GameMode::Arena => "mode.arena.status",
            GameMode::DirectedEvolution => "mode.directed_evolution.status",
            GameMode::Ecosystem => "mode.ecosystem.status",
            GameMode::Observer => "mode.observer.status",
            GameMode::Multiverse => "mode.multiverse.status",
        }
    }

    /// Suggested scenario for the wizard default (Mode ⊥ Scenario: this is
    /// only a hint, never a restriction).
    pub const fn recommended_scenario(self) -> ScenarioId {
        match self {
            GameMode::Genesis
            | GameMode::EvolutionLab
            | GameMode::Observer
            | GameMode::Multiverse => ScenarioId::GenesisPhototroph,
            GameMode::GodMode | GameMode::Survival | GameMode::DirectedEvolution => {
                ScenarioId::S3PeriodicStress
            }
            GameMode::Arena | GameMode::Ecosystem => ScenarioId::DarkStarvation,
        }
    }

    /// Explicit tool availability for this mode in the current desktop build.
    /// Every item maps to a real protocol/host fact from `docs/16` §16.3/§16.6.
    pub fn tools(self) -> Vec<ModeTool> {
        let time = ModeTool::available("time_control", "tool.time_control");
        let observe = ModeTool::available("observation", "tool.observation");
        let genome_read = ModeTool::available("genome_read", "tool.genome_read");
        let trace = ModeTool::available("trace_debug", "tool.trace_debug");
        let unavailable_edit_env = ModeTool::unavailable(
            "environment_edit",
            "tool.environment_edit",
            "unavailable.edit_environment",
        );
        let unavailable_apply = ModeTool::unavailable(
            "genome_apply",
            "tool.genome_apply",
            "unavailable.genome_apply",
        );
        let unavailable_inject = ModeTool::unavailable(
            "genome_inject",
            "tool.genome_inject",
            "unavailable.inject_genome",
        );
        let unavailable_multi_genome = ModeTool::unavailable(
            "multi_genome",
            "tool.multi_genome",
            "unavailable.multi_genome",
        );
        let unavailable_selection = ModeTool::unavailable(
            "selection",
            "tool.selection",
            "unavailable.selection_origin",
        );
        let unavailable_analytics =
            ModeTool::unavailable("analytics", "tool.analytics", "unavailable.analytics");
        let unavailable_multi_world =
            ModeTool::unavailable("multi_world", "tool.multi_world", "unavailable.multi_world");
        match self {
            GameMode::Genesis => vec![time, observe, genome_read, trace, unavailable_apply],
            GameMode::GodMode => vec![time, observe, genome_read, trace, unavailable_edit_env],
            GameMode::EvolutionLab => vec![
                time,
                observe,
                genome_read,
                trace,
                unavailable_apply,
                unavailable_inject,
            ],
            GameMode::Survival => vec![
                time,
                observe,
                genome_read,
                trace,
                unavailable_apply,
                unavailable_multi_genome,
            ],
            GameMode::Arena => vec![
                time,
                observe,
                genome_read,
                trace,
                unavailable_multi_genome,
                unavailable_inject,
            ],
            GameMode::DirectedEvolution => {
                vec![time, observe, genome_read, trace, unavailable_selection]
            }
            GameMode::Ecosystem => vec![
                time,
                observe,
                genome_read,
                trace,
                ModeTool::unavailable(
                    "ecosystem_mechanics",
                    "tool.environment_edit",
                    "unavailable.ecosystem_mechanics",
                ),
                unavailable_analytics,
            ],
            GameMode::Observer => vec![time, observe, genome_read, trace, unavailable_analytics],
            GameMode::Multiverse => vec![
                time,
                observe,
                genome_read,
                trace,
                unavailable_multi_world,
                unavailable_multi_genome,
            ],
        }
    }
}

/// Availability of a mode tool in this build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolAvailability {
    Available,
    Unavailable(&'static str),
}

impl ToolAvailability {
    pub const fn is_available(self) -> bool {
        matches!(self, ToolAvailability::Available)
    }

    pub const fn reason_key(self) -> Option<&'static str> {
        match self {
            ToolAvailability::Available => None,
            ToolAvailability::Unavailable(reason) => Some(reason),
        }
    }
}

/// One discoverable mode capability row for the wizard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeTool {
    pub id: &'static str,
    pub label_key: &'static str,
    pub availability: ToolAvailability,
}

impl ModeTool {
    const fn available(id: &'static str, label_key: &'static str) -> Self {
        Self {
            id,
            label_key,
            availability: ToolAvailability::Available,
        }
    }

    const fn unavailable(
        id: &'static str,
        label_key: &'static str,
        reason_key: &'static str,
    ) -> Self {
        Self {
            id,
            label_key,
            availability: ToolAvailability::Unavailable(reason_key),
        }
    }
}

/// Named scenario fixtures shipped in `scenarios/` (data catalog, no hidden
/// hooks; the wizard never launches them itself).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScenarioId {
    GenesisPhototroph,
    DarkStarvation,
    S1LightGradient,
    S1LightGradientG1,
    S2PatchyNutrients,
    S2UniformControl,
    S3PeriodicStress,
}

impl ScenarioId {
    pub const ALL: [ScenarioId; 7] = [
        ScenarioId::GenesisPhototroph,
        ScenarioId::DarkStarvation,
        ScenarioId::S1LightGradient,
        ScenarioId::S1LightGradientG1,
        ScenarioId::S2PatchyNutrients,
        ScenarioId::S2UniformControl,
        ScenarioId::S3PeriodicStress,
    ];

    /// Stable scenario id == JSON `name` (untranslated).
    pub const fn id(self) -> &'static str {
        match self {
            ScenarioId::GenesisPhototroph => "genesis_phototroph",
            ScenarioId::DarkStarvation => "dark_starvation",
            ScenarioId::S1LightGradient => "s1_light_gradient",
            ScenarioId::S1LightGradientG1 => "s1_light_gradient_g1",
            ScenarioId::S2PatchyNutrients => "s2_patchy_nutrients",
            ScenarioId::S2UniformControl => "s2_uniform_control",
            ScenarioId::S3PeriodicStress => "s3_periodic_stress",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|scenario| scenario.id() == id)
    }

    pub const fn description_key(self) -> &'static str {
        match self {
            ScenarioId::GenesisPhototroph => "scenario.genesis_phototroph.desc",
            ScenarioId::DarkStarvation => "scenario.dark_starvation.desc",
            ScenarioId::S1LightGradient => "scenario.s1_light_gradient.desc",
            ScenarioId::S1LightGradientG1 => "scenario.s1_light_gradient_g1.desc",
            ScenarioId::S2PatchyNutrients => "scenario.s2_patchy_nutrients.desc",
            ScenarioId::S2UniformControl => "scenario.s2_uniform_control.desc",
            ScenarioId::S3PeriodicStress => "scenario.s3_periodic_stress.desc",
        }
    }

    /// Draft input values mirroring the scenario fixture (validated as form
    /// fields; not a live world mutation).
    pub fn fixture(self) -> WorldConfigDraft {
        macro_rules! draft {
            ($seed:expr, $ticks:expr, $cells:expr, $w:expr, $h:expr, $light:expr, $nutrients:expr) => {
                WorldConfigDraft {
                    seed: $seed.to_string(),
                    ticks: $ticks.to_string(),
                    initial_cells: $cells.to_string(),
                    world_width_cells: $w.to_string(),
                    world_height_cells: $h.to_string(),
                    mutation_enabled: false,
                    mutation_rate_ppm: "0".to_string(),
                    light_q16: $light.to_string(),
                    nutrients_q16: $nutrients.to_string(),
                    toxins_q16: "0".to_string(),
                    temperature_q16: "0".to_string(),
                }
            };
        }
        match self {
            ScenarioId::GenesisPhototroph => {
                draft!("42", "120", "8", "32", "32", "65536", "1572864")
            }
            ScenarioId::DarkStarvation => draft!("7", "140", "8", "32", "32", "0", "0"),
            ScenarioId::S1LightGradient => {
                draft!("1000", "36000", "256", "512", "512", "6554", "1572864")
            }
            ScenarioId::S1LightGradientG1 => {
                draft!("1000", "36000", "256", "512", "512", "6554", "1572864")
            }
            ScenarioId::S2PatchyNutrients => {
                draft!("2000", "36000", "256", "512", "512", "65536", "131072")
            }
            ScenarioId::S2UniformControl => {
                draft!("2000", "36000", "256", "512", "512", "65536", "218709")
            }
            ScenarioId::S3PeriodicStress => {
                draft!("3000", "36000", "256", "512", "512", "0", "1572864")
            }
        }
    }
}

/// Draft of WorldConfig input fields owned by the UI wizard. All numeric
/// fields are strings so validation is explicit and never silently coerces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldConfigDraft {
    pub seed: String,
    pub ticks: String,
    pub initial_cells: String,
    pub world_width_cells: String,
    pub world_height_cells: String,
    pub mutation_enabled: bool,
    pub mutation_rate_ppm: String,
    pub light_q16: String,
    pub nutrients_q16: String,
    pub toxins_q16: String,
    pub temperature_q16: String,
}

impl WorldConfigDraft {
    pub fn from_scenario(scenario: ScenarioId) -> Self {
        scenario.fixture()
    }

    pub fn matches_scenario(&self, scenario: ScenarioId) -> bool {
        *self == scenario.fixture()
    }

    /// Pure form validation. Returns all errors in stable field order.
    pub fn validate(&self) -> Vec<WizardValidationError> {
        let mut errors = Vec::new();
        if let Err(error) = parse_unsigned(&self.seed, false) {
            errors.push(WizardValidationError::new(ConfigField::Seed, error));
        }
        if let Err(error) = parse_unsigned(&self.ticks, true) {
            errors.push(WizardValidationError::new(ConfigField::Ticks, error));
        }
        if let Err(error) = parse_unsigned(&self.initial_cells, true) {
            errors.push(WizardValidationError::new(ConfigField::InitialCells, error));
        }
        if let Err(error) = parse_unsigned(&self.world_width_cells, true) {
            errors.push(WizardValidationError::new(ConfigField::Width, error));
        }
        if let Err(error) = parse_unsigned(&self.world_height_cells, true) {
            errors.push(WizardValidationError::new(ConfigField::Height, error));
        }
        let mutation_rate = parse_unsigned(&self.mutation_rate_ppm, false);
        if let Err(error) = mutation_rate {
            errors.push(WizardValidationError::new(ConfigField::MutationRate, error));
        } else if self.mutation_enabled && mutation_rate == Ok(0) {
            errors.push(WizardValidationError::new(
                ConfigField::MutationRate,
                FieldError::MutationRateZero,
            ));
        }
        for (field, value) in [
            (ConfigField::Light, &self.light_q16),
            (ConfigField::Nutrients, &self.nutrients_q16),
            (ConfigField::Toxins, &self.toxins_q16),
            (ConfigField::Temperature, &self.temperature_q16),
        ] {
            if let Err(error) = parse_signed(value) {
                errors.push(WizardValidationError::new(field, error));
            }
        }
        errors
    }

    pub fn is_valid(&self) -> bool {
        self.validate().is_empty()
    }

    pub fn field_mut(&mut self, field: ConfigField) -> &mut String {
        match field {
            ConfigField::Seed => &mut self.seed,
            ConfigField::Ticks => &mut self.ticks,
            ConfigField::InitialCells => &mut self.initial_cells,
            ConfigField::Width => &mut self.world_width_cells,
            ConfigField::Height => &mut self.world_height_cells,
            ConfigField::MutationRate => &mut self.mutation_rate_ppm,
            ConfigField::Light => &mut self.light_q16,
            ConfigField::Nutrients => &mut self.nutrients_q16,
            ConfigField::Toxins => &mut self.toxins_q16,
            ConfigField::Temperature => &mut self.temperature_q16,
        }
    }
}

fn parse_unsigned(value: &str, positive: bool) -> Result<u64, FieldError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(FieldError::Empty);
    }
    let parsed = trimmed
        .parse::<u64>()
        .map_err(|_| FieldError::InvalidUnsigned)?;
    if positive && parsed == 0 {
        return Err(FieldError::NotPositive);
    }
    Ok(parsed)
}

fn parse_signed(value: &str) -> Result<i32, FieldError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(FieldError::Empty);
    }
    trimmed
        .parse::<i32>()
        .map_err(|_| FieldError::InvalidInteger)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldError {
    Empty,
    InvalidUnsigned,
    InvalidInteger,
    NotPositive,
    MutationRateZero,
}

impl FieldError {
    pub const fn key(self) -> &'static str {
        match self {
            FieldError::Empty => "wizard.error.empty",
            FieldError::InvalidUnsigned => "wizard.error.unsigned",
            FieldError::InvalidInteger => "wizard.error.integer",
            FieldError::NotPositive => "wizard.error.positive",
            FieldError::MutationRateZero => "wizard.error.mutation_rate",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigField {
    Seed,
    Ticks,
    InitialCells,
    Width,
    Height,
    MutationRate,
    Light,
    Nutrients,
    Toxins,
    Temperature,
}

impl ConfigField {
    pub const fn allows_minus(self) -> bool {
        matches!(
            self,
            ConfigField::Light
                | ConfigField::Nutrients
                | ConfigField::Toxins
                | ConfigField::Temperature
        )
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            ConfigField::Seed => "wizard.field.seed",
            ConfigField::Ticks => "wizard.field.ticks",
            ConfigField::InitialCells => "wizard.field.initial_cells",
            ConfigField::Width => "wizard.field.width",
            ConfigField::Height => "wizard.field.height",
            ConfigField::MutationRate => "wizard.field.mutation_rate",
            ConfigField::Light => "wizard.field.light",
            ConfigField::Nutrients => "wizard.field.nutrients",
            ConfigField::Toxins => "wizard.field.toxins",
            ConfigField::Temperature => "wizard.field.temperature",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WizardValidationError {
    pub field: ConfigField,
    pub error: FieldError,
}

impl WizardValidationError {
    const fn new(field: ConfigField, error: FieldError) -> Self {
        Self { field, error }
    }
}

/// Wizard steps; each maps 1:1 to the three separate concepts plus Review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WizardStep {
    Mode,
    Scenario,
    WorldConfig,
    Review,
}

impl WizardStep {
    pub const ALL: [WizardStep; 4] = [
        WizardStep::Mode,
        WizardStep::Scenario,
        WizardStep::WorldConfig,
        WizardStep::Review,
    ];

    pub const fn label_key(self) -> &'static str {
        match self {
            WizardStep::Mode => "wizard.step_mode",
            WizardStep::Scenario => "wizard.step_scenario",
            WizardStep::WorldConfig => "wizard.step_config",
            WizardStep::Review => "wizard.step_review",
        }
    }

    pub const fn next(self) -> Option<WizardStep> {
        match self {
            WizardStep::Mode => Some(WizardStep::Scenario),
            WizardStep::Scenario => Some(WizardStep::WorldConfig),
            WizardStep::WorldConfig => Some(WizardStep::Review),
            WizardStep::Review => None,
        }
    }

    pub const fn prev(self) -> Option<WizardStep> {
        match self {
            WizardStep::Mode => None,
            WizardStep::Scenario => Some(WizardStep::Mode),
            WizardStep::WorldConfig => Some(WizardStep::Scenario),
            WizardStep::Review => Some(WizardStep::WorldConfig),
        }
    }
}

/// UI-local session intent saved by the wizard. It is not sent to the world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionIntent {
    pub mode: GameMode,
    pub scenario: ScenarioId,
    pub draft: WorldConfigDraft,
    pub ui_local_only: bool,
}

/// Result of attempting to advance the wizard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WizardBlock {
    InvalidConfig(Vec<WizardValidationError>),
    ReviewIsLastStep,
}

/// Honest launch availability for the wizard. Wire v1 / `SimBridge` expose no
/// world-creation command, so this is always unavailable in this build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaunchAvailability {
    pub available: bool,
    pub reason_key: &'static str,
    pub protocol_commands_present: &'static [&'static str],
}

pub const WIZARD_LAUNCH_AVAILABILITY: LaunchAvailability = LaunchAvailability {
    available: false,
    reason_key: "unavailable.world_create",
    protocol_commands_present: &[
        "Play", "Pause", "Step", "SetSpeed", "Save", "Restore", "Fork",
    ],
};

/// Wizard state machine: Mode -> Scenario -> WorldConfig -> Review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldWizard {
    pub step: WizardStep,
    pub mode: GameMode,
    pub scenario: ScenarioId,
    pub draft: WorldConfigDraft,
    pub active_config_field: Option<ConfigField>,
    pub saved_intent: Option<SessionIntent>,
    pub notice: Option<WizardNotice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WizardNotice {
    InvalidConfig,
    IntentSaved,
}

impl Default for WorldWizard {
    fn default() -> Self {
        Self::new()
    }
}

impl WorldWizard {
    pub fn new() -> Self {
        let mode = GameMode::Genesis;
        let scenario = mode.recommended_scenario();
        Self {
            step: WizardStep::Mode,
            mode,
            scenario,
            draft: WorldConfigDraft::from_scenario(scenario),
            active_config_field: None,
            saved_intent: None,
            notice: None,
        }
    }

    pub fn set_mode(&mut self, mode: GameMode) {
        self.mode = mode;
        self.notice = None;
    }

    pub fn select_scenario(&mut self, scenario: ScenarioId) {
        self.scenario = scenario;
        self.draft = WorldConfigDraft::from_scenario(scenario);
        self.active_config_field = None;
        self.notice = None;
    }

    /// Applies the mode's recommended scenario (explicit user action only).
    pub fn use_recommended_scenario(&mut self) {
        self.select_scenario(self.mode.recommended_scenario());
    }

    pub fn validation(&self) -> Vec<WizardValidationError> {
        self.draft.validate()
    }

    pub fn can_advance(&self) -> bool {
        match self.step {
            WizardStep::Mode | WizardStep::Scenario => true,
            WizardStep::WorldConfig => self.draft.is_valid(),
            WizardStep::Review => false,
        }
    }

    /// Advances one step; Review cannot advance and Config is blocked by
    /// validation errors.
    pub fn advance(&mut self) -> Result<WizardStep, WizardBlock> {
        let Some(next) = self.step.next() else {
            return Err(WizardBlock::ReviewIsLastStep);
        };
        if self.step == WizardStep::WorldConfig {
            let errors = self.validation();
            if !errors.is_empty() {
                self.notice = Some(WizardNotice::InvalidConfig);
                return Err(WizardBlock::InvalidConfig(errors));
            }
        }
        self.step = next;
        self.active_config_field = None;
        self.notice = None;
        Ok(next)
    }

    pub fn back(&mut self) -> Option<WizardStep> {
        let previous = self.step.prev()?;
        self.step = previous;
        self.active_config_field = None;
        self.notice = None;
        Some(previous)
    }

    pub fn goto_step(&mut self, step: WizardStep) -> bool {
        // Review requires a valid draft; earlier steps are freely reachable.
        if step == WizardStep::Review && !self.draft.is_valid() {
            self.notice = Some(WizardNotice::InvalidConfig);
            return false;
        }
        self.step = step;
        self.active_config_field = None;
        self.notice = None;
        true
    }

    /// Applies one editing key to the active WorldConfig draft field. Returns
    /// true when the draft changed. Only digits, optional leading minus for
    /// signed q16 fields and Backspace are accepted.
    pub fn edit_active_field(&mut self, key: &str) -> bool {
        let Some(field) = self.active_config_field else {
            return false;
        };
        if key == "enter" {
            self.active_config_field = None;
            return false;
        }
        if key == "backspace" {
            self.draft.field_mut(field).pop();
            self.notice = None;
            return true;
        }
        if key.chars().count() != 1 {
            return false;
        }
        let ch = key.chars().next().unwrap_or_default();
        let accepted = ch.is_ascii_digit() || (ch == '-' && field.allows_minus());
        if !accepted {
            return false;
        }
        let value = self.draft.field_mut(field);
        if ch == '-' && !value.is_empty() {
            return false;
        }
        if value.len() >= 20 {
            return false;
        }
        value.push(ch);
        self.notice = None;
        true
    }

    /// Saves the UI-local session intent (validated draft required). This does
    /// not create a world or send any simulation command.
    pub fn apply_session_intent(&mut self) -> Result<SessionIntent, WizardBlock> {
        let errors = self.validation();
        if !errors.is_empty() {
            self.notice = Some(WizardNotice::InvalidConfig);
            return Err(WizardBlock::InvalidConfig(errors));
        }
        let intent = SessionIntent {
            mode: self.mode,
            scenario: self.scenario,
            draft: self.draft.clone(),
            ui_local_only: true,
        };
        self.saved_intent = Some(intent.clone());
        self.notice = Some(WizardNotice::IntentSaved);
        Ok(intent)
    }

    /// Always unavailable in this build (no CreateWorld/LaunchScenario wire
    /// command or SimBridge hook). Never fakes a launch.
    pub const fn launch_availability(&self) -> LaunchAvailability {
        WIZARD_LAUNCH_AVAILABILITY
    }

    pub fn attempt_launch(&self) -> Result<(), LaunchBlocked> {
        Err(LaunchBlocked {
            reason_key: WIZARD_LAUNCH_AVAILABILITY.reason_key,
        })
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaunchBlocked {
    pub reason_key: &'static str,
}

impl fmt::Display for LaunchBlocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "world launch unavailable: {}", self.reason_key)
    }
}
