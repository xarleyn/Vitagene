//! Game modes, scenario catalog and the world-creation wizard.
//!
//! Scope (`docs/16-game-modes-and-scenarios.md`):
//! - the nine modes are UI session policy only (they never enter `state_hash`,
//!   checkpoints or the world and add no hidden mechanics);
//! - `Mode`, `Scenario` and `WorldConfig` are kept as three separate concepts;
//! - tool availability is derived from real host facts (`GetCapabilities`
//!   plus attached source/checkpoint/repository capabilities), never stale
//!   hardcoded claims;
//! - the wizard validates a draft and hands it to the desktop launch pipeline,
//!   which starts a new local `SimHost` from the validated scenario + draft.

use std::fmt;

use vitagene_protocol::sim::CapabilitiesV1;

use crate::scenario_shared::{ScenarioFile, parse_scenario_str};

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
            GameMode::Arena => ScenarioId::DarkStarvation,
            GameMode::Ecosystem => ScenarioId::LivingStraits,
        }
    }

    /// Tool availability for this mode using the default capability facts of
    /// a fully wired desktop build. Runtime UI code must use
    /// [`GameMode::tools_with`] with facts derived from the attached host.
    pub fn tools(self) -> Vec<ModeTool> {
        self.tools_with(&HostCapabilityFacts::desktop_default())
    }

    /// Capability-driven tool availability. Every row is derived from real
    /// host facts: protocol limits from `GetCapabilities`, v2 host support and
    /// local scenario-launch wiring.
    pub fn tools_with(self, facts: &HostCapabilityFacts) -> Vec<ModeTool> {
        let tool = |id: &'static str, label_key: &'static str| ModeTool {
            id,
            label_key,
            availability: facts.tool_availability(id),
        };
        let base = || {
            vec![
                tool("time_control", "tool.time_control"),
                tool("observation", "tool.observation"),
                tool("genome_read", "tool.genome_read"),
                tool("trace_debug", "tool.trace_debug"),
                tool("analytics", "tool.analytics"),
            ]
        };
        let mut tools = base();
        match self {
            GameMode::Genesis => {
                tools.push(tool("genome_apply", "tool.genome_apply"));
            }
            GameMode::GodMode => {
                tools.push(tool("environment_edit", "tool.environment_edit"));
            }
            GameMode::EvolutionLab => {
                tools.push(tool("genome_apply", "tool.genome_apply"));
                tools.push(tool("genome_inject", "tool.genome_inject"));
            }
            GameMode::Survival => {
                tools.push(tool("genome_apply", "tool.genome_apply"));
                tools.push(tool("genome_inject", "tool.genome_inject"));
            }
            GameMode::Arena => {
                tools.push(tool("multi_genome", "tool.multi_genome"));
                tools.push(tool("genome_inject", "tool.genome_inject"));
            }
            GameMode::DirectedEvolution => {
                tools.push(tool("selection", "tool.selection"));
            }
            GameMode::Ecosystem => {
                tools.push(tool("environment_edit", "tool.environment_edit"));
                tools.push(tool("ecosystem_mechanics", "tool.ecosystem_mechanics"));
            }
            GameMode::Observer => {}
            GameMode::Multiverse => {
                tools.push(tool("multi_world", "tool.multi_world"));
                tools.push(tool("multi_genome", "tool.multi_genome"));
            }
        }
        tools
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

/// Real host/application facts used to derive mode tool availability.
///
/// `capabilities` is the validated `GetCapabilities` reply from the attached
/// `SimHost` (or `None` while unavailable/pending). `v2_host` is true only for
/// the real scheduler-backed source, which implements v2 interventions and
/// v2.1 query execution; `checkpoints` reflects the attached repository; and
/// `scenario_launch` reflects the desktop's configured scenario catalog/launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostCapabilityFacts {
    pub capabilities: Option<CapabilitiesV1>,
    pub v2_host: bool,
    pub checkpoints: bool,
    pub scenario_launch: bool,
}

impl HostCapabilityFacts {
    /// Default facts for a fully wired desktop build talking to a v1/v2 host.
    pub const fn desktop_default() -> Self {
        Self {
            capabilities: Some(CapabilitiesV1::v1()),
            v2_host: true,
            checkpoints: true,
            scenario_launch: true,
        }
    }

    /// No protocol capability reply yet (startup/pending or synthetic source).
    #[allow(dead_code)]
    pub const fn pending() -> Self {
        Self {
            capabilities: None,
            v2_host: false,
            checkpoints: false,
            scenario_launch: true,
        }
    }

    pub fn protocol_ready(&self) -> bool {
        self.capabilities
            .is_some_and(|capabilities| capabilities.validate().is_ok())
    }

    pub fn supports_trace(&self) -> bool {
        self.protocol_ready()
            && self
                .capabilities
                .is_some_and(|capabilities| capabilities.supports_trace)
    }

    pub fn supports_breakpoints(&self) -> bool {
        self.protocol_ready()
            && self
                .capabilities
                .is_some_and(|capabilities| capabilities.supports_breakpoints)
    }

    pub fn supports_v2_host(&self) -> bool {
        self.protocol_ready() && self.v2_host
    }

    pub fn tool_availability(&self, tool_id: &str) -> ToolAvailability {
        let unavailable = |reason: &'static str| ToolAvailability::Unavailable(reason);
        match tool_id {
            "time_control" | "observation" | "genome_read" => {
                if self.protocol_ready() {
                    ToolAvailability::Available
                } else {
                    unavailable("unavailable.capabilities")
                }
            }
            "trace_debug" => {
                if !self.protocol_ready() {
                    unavailable("unavailable.capabilities")
                } else if !self.supports_trace() || !self.supports_breakpoints() {
                    unavailable("unavailable.trace_capability")
                } else {
                    ToolAvailability::Available
                }
            }
            "environment_edit" | "genome_apply" | "genome_inject" | "analytics" => {
                if !self.protocol_ready() {
                    unavailable("unavailable.capabilities")
                } else if !self.v2_host {
                    unavailable("unavailable.v2_host")
                } else {
                    ToolAvailability::Available
                }
            }
            "multi_genome" => {
                if !self.protocol_ready() {
                    unavailable("unavailable.capabilities")
                } else if !self.scenario_launch {
                    unavailable("unavailable.scenario_launch")
                } else {
                    ToolAvailability::Available
                }
            }
            "selection" => unavailable("unavailable.selection_origin"),
            "multi_world" => unavailable("unavailable.multi_world"),
            "ecosystem_mechanics" => unavailable("unavailable.ecosystem_mechanics"),
            _ => unavailable("unavailable.not_wired_ui"),
        }
    }
}

/// Named scenario fixtures shipped in `scenarios/` (data catalog, no hidden
/// hooks; the wizard loads the validated file through the shared asset
/// resolver and launches a new local host from it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScenarioId {
    GenesisPhototroph,
    DarkStarvation,
    S1LightGradient,
    S1LightGradientG1,
    S2PatchyNutrients,
    S2UniformControl,
    S3PeriodicStress,
    S4PredationDetritus,
    S5ParasitismTransfer,
    S6MutualismCrossfeeding,
    S7ToxinInhibition,
    S8SeasonalClosedCycle,
    S9FamilyPredation,
    S10SwarmCohesion,
    S11GreenBeard,
    DesktopLiving,
    OpenLagoon,
    TidalArchipelago,
    LivingStraits,
    ReefContact,
    ToxinBloom,
    GuardedLagoon,
    FilterBay,
    FilterGarden,
    SunlitRefuge,
    BreathingLagoon,
    SolarCorona,
    LivingCorona,
    MendingCorona,
    PulseCorona,
}

impl ScenarioId {
    pub const ALL: [ScenarioId; 30] = [
        ScenarioId::GenesisPhototroph,
        ScenarioId::DarkStarvation,
        ScenarioId::S1LightGradient,
        ScenarioId::S1LightGradientG1,
        ScenarioId::S2PatchyNutrients,
        ScenarioId::S2UniformControl,
        ScenarioId::S3PeriodicStress,
        ScenarioId::S4PredationDetritus,
        ScenarioId::S5ParasitismTransfer,
        ScenarioId::S6MutualismCrossfeeding,
        ScenarioId::S7ToxinInhibition,
        ScenarioId::S8SeasonalClosedCycle,
        ScenarioId::S9FamilyPredation,
        ScenarioId::S10SwarmCohesion,
        ScenarioId::S11GreenBeard,
        ScenarioId::DesktopLiving,
        ScenarioId::OpenLagoon,
        ScenarioId::TidalArchipelago,
        ScenarioId::LivingStraits,
        ScenarioId::ReefContact,
        ScenarioId::ToxinBloom,
        ScenarioId::GuardedLagoon,
        ScenarioId::FilterBay,
        ScenarioId::FilterGarden,
        ScenarioId::SunlitRefuge,
        ScenarioId::BreathingLagoon,
        ScenarioId::SolarCorona,
        ScenarioId::LivingCorona,
        ScenarioId::MendingCorona,
        ScenarioId::PulseCorona,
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
            ScenarioId::S4PredationDetritus => "s4_predation_detritus",
            ScenarioId::S5ParasitismTransfer => "s5_parasitism_transfer",
            ScenarioId::S6MutualismCrossfeeding => "s6_mutualism_crossfeeding",
            ScenarioId::S7ToxinInhibition => "s7_toxin_inhibition",
            ScenarioId::S8SeasonalClosedCycle => "s8_seasonal_closed_cycle",
            ScenarioId::S9FamilyPredation => "s9_family_predation",
            ScenarioId::S10SwarmCohesion => "s10_swarm_cohesion",
            ScenarioId::S11GreenBeard => "s11_green_beard",
            ScenarioId::DesktopLiving => "desktop_living",
            ScenarioId::OpenLagoon => "open_lagoon",
            ScenarioId::TidalArchipelago => "tidal_archipelago",
            ScenarioId::LivingStraits => "living_straits",
            ScenarioId::ReefContact => "reef_contact",
            ScenarioId::ToxinBloom => "toxin_bloom",
            ScenarioId::GuardedLagoon => "guarded_lagoon",
            ScenarioId::FilterBay => "filter_bay",
            ScenarioId::FilterGarden => "filter_garden",
            ScenarioId::SunlitRefuge => "sunlit_refuge",
            ScenarioId::BreathingLagoon => "breathing_lagoon",
            ScenarioId::SolarCorona => "solar_corona",
            ScenarioId::LivingCorona => "living_corona",
            ScenarioId::MendingCorona => "mending_corona",
            ScenarioId::PulseCorona => "pulse_corona",
        }
    }

    /// Repository-relative scenario path resolved through [`crate::assets::AssetResolver`].
    pub const fn asset_path(self) -> &'static str {
        match self {
            ScenarioId::GenesisPhototroph => "scenarios/genesis_phototroph.json",
            ScenarioId::DarkStarvation => "scenarios/dark_starvation.json",
            ScenarioId::S1LightGradient => "scenarios/s1_light_gradient.json",
            ScenarioId::S1LightGradientG1 => "scenarios/s1_light_gradient_g1.json",
            ScenarioId::S2PatchyNutrients => "scenarios/s2_patchy_nutrients.json",
            ScenarioId::S2UniformControl => "scenarios/s2_uniform_control.json",
            ScenarioId::S3PeriodicStress => "scenarios/s3_periodic_stress.json",
            ScenarioId::S4PredationDetritus => "scenarios/s4_predation_detritus.json",
            ScenarioId::S5ParasitismTransfer => "scenarios/s5_parasitism_transfer.json",
            ScenarioId::S6MutualismCrossfeeding => "scenarios/s6_mutualism_crossfeeding.json",
            ScenarioId::S7ToxinInhibition => "scenarios/s7_toxin_inhibition.json",
            ScenarioId::S8SeasonalClosedCycle => "scenarios/s8_seasonal_closed_cycle.json",
            ScenarioId::S9FamilyPredation => "scenarios/s9_family_predation.json",
            ScenarioId::S10SwarmCohesion => "scenarios/s10_swarm_cohesion.json",
            ScenarioId::S11GreenBeard => "scenarios/s11_green_beard.json",
            ScenarioId::DesktopLiving => "scenarios/desktop_living.json",
            ScenarioId::OpenLagoon => "scenarios/open_lagoon.json",
            ScenarioId::TidalArchipelago => "scenarios/tidal_archipelago.json",
            ScenarioId::LivingStraits => "scenarios/living_straits.json",
            ScenarioId::ReefContact => "scenarios/reef_contact.json",
            ScenarioId::ToxinBloom => "scenarios/toxin_bloom.json",
            ScenarioId::GuardedLagoon => "scenarios/guarded_lagoon.json",
            ScenarioId::FilterBay => "scenarios/filter_bay.json",
            ScenarioId::FilterGarden => "scenarios/filter_garden.json",
            ScenarioId::SunlitRefuge => "scenarios/sunlit_refuge.json",
            ScenarioId::BreathingLagoon => "scenarios/breathing_lagoon.json",
            ScenarioId::SolarCorona => "scenarios/solar_corona.json",
            ScenarioId::LivingCorona => "scenarios/living_corona.json",
            ScenarioId::MendingCorona => "scenarios/mending_corona.json",
            ScenarioId::PulseCorona => "scenarios/pulse_corona.json",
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
            ScenarioId::S4PredationDetritus => "scenario.s4_predation_detritus.desc",
            ScenarioId::S5ParasitismTransfer => "scenario.s5_parasitism_transfer.desc",
            ScenarioId::S6MutualismCrossfeeding => "scenario.s6_mutualism_crossfeeding.desc",
            ScenarioId::S7ToxinInhibition => "scenario.s7_toxin_inhibition.desc",
            ScenarioId::S8SeasonalClosedCycle => "scenario.s8_seasonal_closed_cycle.desc",
            ScenarioId::S9FamilyPredation => "scenario.s9_family_predation.desc",
            ScenarioId::S10SwarmCohesion => "scenario.s10_swarm_cohesion.desc",
            ScenarioId::S11GreenBeard => "scenario.s11_green_beard.desc",
            ScenarioId::DesktopLiving => "scenario.desktop_living.desc",
            ScenarioId::OpenLagoon => "scenario.open_lagoon.desc",
            ScenarioId::TidalArchipelago => "scenario.tidal_archipelago.desc",
            ScenarioId::LivingStraits => "scenario.living_straits.desc",
            ScenarioId::ReefContact => "scenario.reef_contact.desc",
            ScenarioId::ToxinBloom => "scenario.toxin_bloom.desc",
            ScenarioId::GuardedLagoon => "scenario.guarded_lagoon.desc",
            ScenarioId::FilterBay => "scenario.filter_bay.desc",
            ScenarioId::FilterGarden => "scenario.filter_garden.desc",
            ScenarioId::SunlitRefuge => "scenario.sunlit_refuge.desc",
            ScenarioId::BreathingLagoon => "scenario.breathing_lagoon.desc",
            ScenarioId::SolarCorona => "scenario.solar_corona.desc",
            ScenarioId::LivingCorona => "scenario.living_corona.desc",
            ScenarioId::MendingCorona => "scenario.mending_corona.desc",
            ScenarioId::PulseCorona => "scenario.pulse_corona.desc",
        }
    }

    /// Draft input values derived from the embedded scenario JSON (single
    /// source of truth; no hardcoded field table).
    pub fn fixture(self) -> WorldConfigDraft {
        let asset = crate::assets::EMBEDDED_SCENARIOS
            .iter()
            .find(|asset| asset.relative_path == self.asset_path());
        if let Some(asset) = asset
            && let Ok(file) = parse_scenario_str(asset.source)
            && let Ok(draft) = WorldConfigDraft::from_scenario_file(&file)
        {
            return draft;
        }
        WorldConfigDraft::from_scenario_file(&ScenarioFile::default())
            .unwrap_or_else(|_| WorldConfigDraft::empty())
    }
}

/// Draft of WorldConfig input fields owned by the UI wizard. All numeric
/// fields are strings so validation is explicit and never silently coerces.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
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

    /// Builds the draft from a validated `ScenarioFile` (shared schema). The
    /// draft only exposes the WorldConfig subset; remaining scenario fields
    /// stay untouched in the file and are used verbatim at launch.
    pub fn from_scenario_file(scenario: &ScenarioFile) -> Result<Self, String> {
        let defaults = vitagene_scheduler::SimConfig::default();
        let initial_cells = match scenario.initial_cells {
            Some(cells) => cells,
            None => {
                if let Some(specs) = &scenario.founders {
                    let total = specs.iter().fold(0u64, |acc, spec| {
                        acc.saturating_add(u64::from(spec.count.unwrap_or(1)))
                    });
                    u32::try_from(total).unwrap_or(u32::MAX)
                } else {
                    defaults.initial_cells
                }
            }
        };
        Ok(Self {
            seed: scenario.seed.unwrap_or(defaults.seed).to_string(),
            ticks: scenario
                .ticks
                .unwrap_or(crate::scenario_shared::DEFAULT_SCENARIO_TICKS)
                .to_string(),
            initial_cells: initial_cells.to_string(),
            world_width_cells: scenario
                .world_width_cells
                .unwrap_or(defaults.world.width_cells)
                .to_string(),
            world_height_cells: scenario
                .world_height_cells
                .unwrap_or(defaults.world.height_cells)
                .to_string(),
            mutation_enabled: scenario
                .mutation_enabled
                .unwrap_or(defaults.offspring.mutation_enabled),
            mutation_rate_ppm: scenario
                .mutation_rate_ppm
                .unwrap_or(defaults.offspring.mutation_rate_ppm)
                .to_string(),
            light_q16: scenario
                .light_q16
                .unwrap_or(defaults.light_uniform_raw)
                .to_string(),
            nutrients_q16: scenario
                .nutrients_q16
                .unwrap_or(defaults.nutrients_uniform_raw)
                .to_string(),
            toxins_q16: scenario
                .toxins_q16
                .unwrap_or(defaults.toxins_uniform_raw)
                .to_string(),
            temperature_q16: scenario
                .temperature_q16
                .unwrap_or(defaults.temperature_uniform_raw)
                .to_string(),
        })
    }

    /// Empty safe fallback used only when an embedded asset is unreadable.
    pub fn empty() -> Self {
        Self {
            seed: "0".to_string(),
            ticks: "1".to_string(),
            initial_cells: "1".to_string(),
            world_width_cells: "32".to_string(),
            world_height_cells: "32".to_string(),
            mutation_enabled: false,
            mutation_rate_ppm: "0".to_string(),
            light_q16: "0".to_string(),
            nutrients_q16: "0".to_string(),
            toxins_q16: "0".to_string(),
            temperature_q16: "0".to_string(),
        }
    }

    pub fn matches_scenario(&self, scenario: ScenarioId) -> bool {
        *self == scenario.fixture()
    }

    /// Produces an effective `ScenarioFile` with validated draft overrides
    /// applied. The original scenario file is cloned; no live world is
    /// touched. Semantic validation of the merged file still runs through the
    /// shared schema before a host is spawned.
    pub fn apply_to_scenario(&self, scenario: &ScenarioFile) -> Result<ScenarioFile, String> {
        if let Some(error) = self.validate().first() {
            return Err(format!(
                "invalid WorldConfig draft field {}: {}",
                error.field.label_key(),
                error.error.key()
            ));
        }
        let parse_u64 = |value: &str, field: &str| -> Result<u64, String> {
            value
                .trim()
                .parse::<u64>()
                .map_err(|_| format!("invalid unsigned integer for {field}: `{value}`"))
        };
        let parse_u32 = |value: &str, field: &str| -> Result<u32, String> {
            value
                .trim()
                .parse::<u32>()
                .map_err(|_| format!("invalid u32 value for {field}: `{value}`"))
        };
        let parse_i32 = |value: &str, field: &str| -> Result<i32, String> {
            value
                .trim()
                .parse::<i32>()
                .map_err(|_| format!("invalid signed integer for {field}: `{value}`"))
        };
        let mut effective = scenario.clone();
        effective.seed = Some(parse_u64(&self.seed, "seed")?);
        effective.ticks = Some(parse_u64(&self.ticks, "ticks")?);
        effective.initial_cells = Some(parse_u32(&self.initial_cells, "initial_cells")?);
        effective.world_width_cells = Some(parse_u32(&self.world_width_cells, "width")?);
        effective.world_height_cells = Some(parse_u32(&self.world_height_cells, "height")?);
        effective.mutation_enabled = Some(self.mutation_enabled);
        effective.mutation_rate_ppm = Some(parse_u32(&self.mutation_rate_ppm, "mutation_rate")?);
        effective.light_q16 = Some(parse_i32(&self.light_q16, "light_q16")?);
        effective.nutrients_q16 = Some(parse_i32(&self.nutrients_q16, "nutrients_q16")?);
        effective.toxins_q16 = Some(parse_i32(&self.toxins_q16, "toxins_q16")?);
        effective.temperature_q16 = Some(parse_i32(&self.temperature_q16, "temperature_q16")?);
        Ok(effective)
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

/// Honest launch availability for the wizard. The desktop launches a new
/// local `SimHost` (without changing wire v1) from the validated scenario
/// file + draft; the existing session remains intact until the new host is
/// ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaunchAvailability {
    pub available: bool,
    pub reason_key: &'static str,
    pub protocol_commands_present: &'static [&'static str],
}

pub const WIZARD_LAUNCH_AVAILABILITY: LaunchAvailability = LaunchAvailability {
    available: true,
    reason_key: "wizard.launch_ready",
    protocol_commands_present: &[
        "Play",
        "Pause",
        "Step",
        "SetSpeed",
        "Save",
        "Restore",
        "Fork",
        "GetCapabilities",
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
    pub confirmation_pending: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WizardNotice {
    InvalidConfig,
    IntentSaved,
    ScenarioUnavailable,
    Launching,
    Launched,
    LaunchFailed,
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
            confirmation_pending: false,
        }
    }

    pub fn set_mode(&mut self, mode: GameMode) {
        self.mode = mode;
        self.confirmation_pending = false;
        self.notice = None;
    }

    pub fn select_scenario(&mut self, scenario: ScenarioId) {
        let draft = WorldConfigDraft::from_scenario(scenario);
        self.select_scenario_with_draft(scenario, draft);
    }

    /// Selects a scenario with the draft derived from the catalog's validated
    /// scenario file (asset-resolver source of truth).
    pub fn select_scenario_with_draft(&mut self, scenario: ScenarioId, draft: WorldConfigDraft) {
        self.scenario = scenario;
        self.draft = draft;
        self.active_config_field = None;
        self.confirmation_pending = false;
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

    pub const fn launch_availability(&self) -> LaunchAvailability {
        WIZARD_LAUNCH_AVAILABILITY
    }

    /// Validates the draft before the runtime starts a new local host. The
    /// desktop runtime additionally checks the scenario catalog entry and
    /// runs the real launch in the background; this method itself only
    /// performs the pure validation gate.
    pub fn attempt_launch(&self) -> Result<(), LaunchBlocked> {
        if !WIZARD_LAUNCH_AVAILABILITY.available {
            return Err(LaunchBlocked {
                reason_key: WIZARD_LAUNCH_AVAILABILITY.reason_key,
            });
        }
        if !self.draft.validate().is_empty() {
            return Err(LaunchBlocked {
                reason_key: "wizard.invalid",
            });
        }
        Ok(())
    }

    /// Review confirmation token: a valid draft at the Review step (or a
    /// pending confirmation) permits the runtime to launch on explicit click.
    pub fn request_confirmation(&mut self) -> Result<(), LaunchBlocked> {
        if self.step != WizardStep::Review {
            return Err(LaunchBlocked {
                reason_key: "wizard.review_required",
            });
        }
        self.attempt_launch()?;
        self.confirmation_pending = true;
        self.notice = None;
        Ok(())
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaunchBlocked {
    pub reason_key: &'static str,
}

impl LaunchBlocked {
    pub fn message(self, lang: crate::i18n::Language) -> String {
        crate::i18n::tr(lang, self.reason_key)
    }
}

impl fmt::Display for LaunchBlocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "world launch unavailable: {}", self.reason_key)
    }
}
