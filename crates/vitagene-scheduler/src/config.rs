//! Simulation configuration: world, fields, cadences, and subsystem configs.
//!
//! Every scalar is an integer or raw Q16.16 value; there are no floats in the
//! configuration or in authoritative simulation state.

use vitagene_cell::CellConfig;
use vitagene_chemistry::{ChemistryConfig, ChemistryError};
use vitagene_core::{
    BASE_TICK_HZ, ENVIRONMENT_TICK_HZ, Fx, GENEVM_TICK_HZ, METABOLISM_TICK_HZ, PERCEPTION_TICK_HZ,
    PHYSICS_TICK_HZ, Pcg32, STATISTICS_TICK_HZ, Tick,
};
use vitagene_evolution::{EvolutionError, OffspringConfig};
use vitagene_genevm::VmConfig;
use vitagene_metabolism::{MetabolismConfig, MetabolismConfigError};
use vitagene_physics::{PhysicsConfig, PhysicsConfigError};
use vitagene_world::{FieldChannel, WorldConfig, WorldConfigError};

/// Default evolution cadence in Hz (every second base tick at 60 Hz).
pub const EVOLUTION_TICK_HZ: u32 = 30;
/// Raw Q16.16 value of light intensity `1.0`.
pub const LIGHT_FULL_RAW: i32 = 65_536;
/// Default uniform light field value (`1.0` = full light every 10 Hz tick).
pub const DEFAULT_LIGHT_RAW: i32 = LIGHT_FULL_RAW;
/// Default uniform local nutrients per field cell (`24q`, raw Q16.16 matter).
pub const DEFAULT_NUTRIENTS_RAW: i32 = 24 * 65_536;
/// Default founder spacing in world units (`4.0`).
pub const DEFAULT_SPACING_RAW: i32 = 4 * 65_536;
/// Default world grid width/height in field cells.
pub const DEFAULT_WORLD_CELLS: u32 = 32;
/// Default maximum live cells.
pub const DEFAULT_MAX_CELLS: u32 = 4_096;
/// Default initial cell count (Genesis-like small world).
pub const DEFAULT_INITIAL_CELLS: u32 = 8;
/// PCG32 stream selector used to place deterministic nutrient patch centers.
pub const NUTRIENT_PATCH_STREAM: u64 = 0x4e50_4154_4348_0001;

/// Axis along which a deterministic linear light gradient is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightAxis {
    /// Gradient increases with field column `x`.
    X,
    /// Gradient increases with field row `y`.
    Y,
}

/// Deterministic linear light gradient across the initial field
/// (`0..=65536` raw Q16.16, inclusive endpoints).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightGradient {
    /// Light value at coordinate 0 (raw Q16.16 `0..=65536`).
    pub min_raw: i32,
    /// Light value at the last coordinate along `axis` (raw Q16.16).
    pub max_raw: i32,
    /// Gradient axis (X or Y field cells).
    pub axis: LightAxis,
}

/// Deterministic scattered nutrient patches on the initial field.
///
/// Centers are drawn with `Pcg32::new(seed, NUTRIENT_PATCH_STREAM)` using
/// `next_bounded_u32(width)` then `next_bounded_u32(height)` per patch. A
/// field cell belongs to a patch when `dx*dx + dy*dy <= radius*radius`
/// (grid-cell distance without wrapping).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NutrientPatchPattern {
    /// Seed for deterministic patch center placement.
    pub seed: u64,
    /// Number of patches.
    pub count: u32,
    /// Patch radius in field cells (inclusive).
    pub radius: u32,
    /// Nutrients value inside any patch (raw Q16.16 q per field cell).
    pub inside_raw: i32,
    /// Nutrients background value outside every patch (raw Q16.16 q).
    pub outside_raw: i32,
}

/// Deterministic periodic light schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightCycle {
    /// Cycle period in base ticks.
    pub period_ticks: u64,
    /// Number of bright ticks at the start of each period.
    pub on_ticks: u64,
    /// Light level on bright ticks (raw Q16.16 `0..=65536`).
    pub on_level_raw: i32,
    /// Light level on dark ticks (raw Q16.16 `0..=65536`).
    pub off_level_raw: i32,
}

impl LightCycle {
    /// Returns the light level at `tick` for this schedule.
    ///
    /// Phase is `tick % period_ticks`; ticks with phase `< on_ticks` are
    /// bright, the rest are dark. Tick 0 is bright when `on_ticks > 0`.
    pub const fn level_raw_at(&self, tick: Tick) -> i32 {
        if self.period_ticks == 0 {
            return self.off_level_raw;
        }
        if tick.get() % self.period_ticks < self.on_ticks {
            self.on_level_raw
        } else {
            self.off_level_raw
        }
    }
}

/// Returns the raw Q16.16 light level of `gradient` at field cell `(x, y)`.
///
/// Endpoints are exact (`min_raw` at coordinate 0, `max_raw` at the last
/// coordinate). Intermediate cells use deterministic integer interpolation
/// over `dimension - 1`; the result is clamped to `0..=65536`.
pub fn light_gradient_raw_at(
    gradient: &LightGradient,
    width: u32,
    height: u32,
    x: u32,
    y: u32,
) -> i32 {
    let (coord, max_index) = match gradient.axis {
        LightAxis::X => (x, width.saturating_sub(1)),
        LightAxis::Y => (y, height.saturating_sub(1)),
    };
    if max_index == 0 {
        return gradient.min_raw.clamp(0, LIGHT_FULL_RAW);
    }
    let span = i64::from(gradient.max_raw) - i64::from(gradient.min_raw);
    let delta = span * i64::from(coord) / i64::from(max_index);
    let raw = i64::from(gradient.min_raw) + delta;
    raw.clamp(0, i64::from(LIGHT_FULL_RAW)) as i32
}

/// Generates the deterministic patch centers for `pattern` in row-major draw
/// order (all X,Y pairs are returned even if patches overlap).
pub fn nutrient_patch_centers(
    pattern: &NutrientPatchPattern,
    width: u32,
    height: u32,
) -> Vec<(u32, u32)> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let mut rng = Pcg32::new(pattern.seed, NUTRIENT_PATCH_STREAM);
    let count = pattern.count as usize;
    let mut centers = Vec::with_capacity(count);
    for _ in 0..count {
        let x = rng.next_bounded_u32(width);
        let y = rng.next_bounded_u32(height);
        centers.push((x, y));
    }
    centers
}

/// Subsystem cadences in Hz relative to [`CadenceConfig::base_hz`].
///
/// The scheduler uses [`Tick::is_due`] on every phase, so tick 0 never runs a
/// subsystem and the first processed tick is always `Tick(1)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CadenceConfig {
    /// Base simulation rate (physics every base tick); default 60 Hz.
    pub base_hz: u32,
    /// Environment/chemistry field update rate; default 20 Hz (every 3rd tick).
    pub environment_hz: u32,
    /// Perception cadence; must equal [`CadenceConfig::genevm_hz`] in v1
    /// because perception and VM execution are one combined phase.
    pub perception_hz: u32,
    /// GeneVM + action-resolution rate; default 30 Hz (every 2nd tick).
    pub genevm_hz: u32,
    /// Metabolism/light-accumulator rate; default 10 Hz (every 6th tick).
    /// Maintenance is charged every base tick independently of this rate.
    pub metabolism_hz: u32,
    /// Physics rate; must equal [`CadenceConfig::base_hz`] in v1.
    pub physics_hz: u32,
    /// Evolution (replication advance / division) rate; default 30 Hz.
    pub evolution_hz: u32,
    /// Statistics / metrics sampling rate; default 1 Hz (every 60th tick).
    pub statistics_hz: u32,
}

impl Default for CadenceConfig {
    fn default() -> Self {
        Self {
            base_hz: BASE_TICK_HZ,
            environment_hz: ENVIRONMENT_TICK_HZ,
            perception_hz: PERCEPTION_TICK_HZ,
            genevm_hz: GENEVM_TICK_HZ,
            metabolism_hz: METABOLISM_TICK_HZ,
            physics_hz: PHYSICS_TICK_HZ,
            evolution_hz: EVOLUTION_TICK_HZ,
            statistics_hz: STATISTICS_TICK_HZ,
        }
    }
}

impl CadenceConfig {
    /// Returns true when a subsystem running at `rate_hz` is due on `tick`.
    pub const fn is_due(&self, tick: Tick, rate_hz: u32) -> bool {
        tick.is_due(rate_hz, self.base_hz)
    }

    /// Validates cadence relationships required by the combined phases.
    pub fn validate(&self, physics: &PhysicsConfig) -> Result<(), SimConfigError> {
        if self.base_hz == 0 || self.base_hz > 10_000 {
            return Err(SimConfigError::InvalidCadence(
                "base_hz must be in 1..=10000",
            ));
        }
        if physics.tick_hz != self.base_hz {
            return Err(SimConfigError::InvalidCadence(
                "physics.tick_hz must equal cadence.base_hz",
            ));
        }
        if self.physics_hz != self.base_hz {
            return Err(SimConfigError::InvalidCadence(
                "physics_hz must equal base_hz (physics runs every base tick)",
            ));
        }
        if self.perception_hz != self.genevm_hz {
            return Err(SimConfigError::InvalidCadence(
                "perception_hz must equal genevm_hz in v1 (combined phase)",
            ));
        }
        let rates = [
            ("environment_hz", self.environment_hz),
            ("perception_hz", self.perception_hz),
            ("genevm_hz", self.genevm_hz),
            ("metabolism_hz", self.metabolism_hz),
            ("evolution_hz", self.evolution_hz),
            ("statistics_hz", self.statistics_hz),
        ];
        for (name, rate) in rates {
            if rate > self.base_hz {
                return Err(SimConfigError::InvalidCadence(match name {
                    "environment_hz" => "environment_hz must not exceed base_hz",
                    "perception_hz" => "perception_hz must not exceed base_hz",
                    "genevm_hz" => "genevm_hz must not exceed base_hz",
                    "metabolism_hz" => "metabolism_hz must not exceed base_hz",
                    "evolution_hz" => "evolution_hz must not exceed base_hz",
                    _ => "statistics_hz must not exceed base_hz",
                }));
            }
        }
        Ok(())
    }
}

/// Complete configuration of a deterministic headless simulation.
///
/// Field initialization values are raw Q16.16 integers:
/// * light is `0..=65536` (`1.0` = full light per 10 Hz metabolic tick);
/// * field matter values (nutrients/toxins) are Q16.16 quanta where
///   `65536 raw = 1q` per field cell (so the default `24 * 65536` means `24q`
///   of local nutrient per field cell);
/// * `initial_fuel_raw_per_cell` / `initial_detritus_raw_per_cell` are raw
///   Q16.16 matter in the scheduler's local organic pools (`65536 = 1q`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimConfig {
    /// World grid geometry, boundary topology, chunking and spatial index.
    pub world: WorldConfig,
    /// Master RNG seed (seeds the stateful mutation/simulation streams).
    pub seed: u64,
    /// Number of founder cells spawned at tick 0 on a deterministic lattice.
    pub initial_cells: u32,
    /// Hard cap on live cells; division requests are rejected at the cap.
    pub max_cells: u32,
    /// Spacing between founder lattice positions in world units.
    pub initial_spacing: Fx,
    /// Uniform initial light field in raw Q16.16 (`0..=65536`).
    pub light_uniform_raw: i32,
    /// Optional per-column light gradient in raw Q16.16 per field cell along X.
    pub light_gradient_raw_per_cell: i32,
    /// Optional deterministic linear light gradient over the initial field.
    /// Takes precedence over `light_uniform_raw`/`light_gradient_raw_per_cell`.
    pub light_gradient: Option<LightGradient>,
    /// Optional deterministic periodic light schedule applied every base tick.
    /// Takes precedence over all other light field initialization.
    pub light_cycle: Option<LightCycle>,
    /// Uniform initial Nutrients field value in raw Q16.16 q per field cell.
    pub nutrients_uniform_raw: i32,
    /// Optional deterministic nutrient patches (overrides the uniform field).
    pub nutrient_patches: Option<NutrientPatchPattern>,
    /// Uniform initial Toxins field value in raw Q16.16 q per field cell.
    pub toxins_uniform_raw: i32,
    /// Uniform initial Temperature field value (not part of matter/energy audit).
    pub temperature_uniform_raw: i32,
    /// Initial local organic fuel `F` per field cell (raw Q16.16 matter).
    pub initial_fuel_raw_per_cell: i64,
    /// Initial local detritus `D` per field cell (raw Q16.16 matter).
    pub initial_detritus_raw_per_cell: i64,
    /// Field chemistry diffusion/decay configuration.
    pub chemistry: ChemistryConfig,
    /// Subsystem cadence configuration.
    pub cadence: CadenceConfig,
    /// Cell lifecycle, physical costs, and initial cell state.
    pub cell: CellConfig,
    /// Metabolism capacities and reaction rules.
    pub metabolism: MetabolismConfig,
    /// GeneVM configuration (costs, per-tick budget, trace capacity).
    pub vm: VmConfig,
    /// Physics tuning (also embedded into morphogenesis placement).
    pub physics: PhysicsConfig,
    /// Offspring genome mutation configuration.
    pub offspring: OffspringConfig,
    /// Optional bound on stored analytics metric rows (`None` = unbounded).
    pub metrics_max_rows: Option<usize>,
}

impl Default for SimConfig {
    fn default() -> Self {
        let mut chemistry = ChemistryConfig::default()
            .with_diffusion_rate(FieldChannel::Light, Fx::from_ratio(1, 16))
            .with_diffusion_rate(FieldChannel::Nutrients, Fx::from_ratio(1, 8))
            .with_diffusion_rate(FieldChannel::Toxins, Fx::from_ratio(1, 16))
            .with_diffusion_rate(FieldChannel::Signal, Fx::from_ratio(1, 4))
            .with_decay_rate(FieldChannel::Signal, Fx::from_ratio(1, 4));
        chemistry.advection_strength = Fx::ZERO;
        let vm = VmConfig {
            // The headless default disables the debugger trace ring buffer for
            // throughput; costs, budget and actions are unchanged.
            trace_capacity: 0,
            ..VmConfig::default()
        };
        Self {
            world: WorldConfig::new(DEFAULT_WORLD_CELLS, DEFAULT_WORLD_CELLS, Fx::ONE)
                .with_chunk_size(16),
            seed: 42,
            initial_cells: DEFAULT_INITIAL_CELLS,
            max_cells: DEFAULT_MAX_CELLS,
            initial_spacing: Fx::from_raw(DEFAULT_SPACING_RAW),
            light_uniform_raw: DEFAULT_LIGHT_RAW,
            light_gradient_raw_per_cell: 0,
            light_gradient: None,
            light_cycle: None,
            nutrients_uniform_raw: DEFAULT_NUTRIENTS_RAW,
            nutrient_patches: None,
            toxins_uniform_raw: 0,
            temperature_uniform_raw: 0,
            initial_fuel_raw_per_cell: 0,
            initial_detritus_raw_per_cell: 0,
            chemistry,
            cadence: CadenceConfig::default(),
            cell: CellConfig::default(),
            metabolism: MetabolismConfig::default(),
            vm,
            physics: PhysicsConfig::default(),
            offspring: OffspringConfig::default(),
            metrics_max_rows: Some(4_096),
        }
    }
}

impl SimConfig {
    /// Validates all embedded configurations and cross-field invariants.
    pub fn validate(&self) -> Result<(), SimConfigError> {
        self.world.validate()?;
        if self.max_cells == 0 {
            return Err(SimConfigError::ZeroMaxCells);
        }
        if self.initial_cells > self.max_cells {
            return Err(SimConfigError::InitialCellsExceedMax {
                initial_cells: self.initial_cells,
                max_cells: self.max_cells,
            });
        }
        if self.initial_spacing <= Fx::ZERO {
            return Err(SimConfigError::InvalidInitialSpacing);
        }
        if !(0..=LIGHT_FULL_RAW).contains(&self.light_uniform_raw) {
            return Err(SimConfigError::InvalidLight(self.light_uniform_raw));
        }
        if let Some(gradient) = &self.light_gradient {
            if !(0..=LIGHT_FULL_RAW).contains(&gradient.min_raw)
                || !(0..=LIGHT_FULL_RAW).contains(&gradient.max_raw)
            {
                return Err(SimConfigError::InvalidLightGradient);
            }
            if self.light_gradient_raw_per_cell != 0 || self.light_cycle.is_some() {
                return Err(SimConfigError::ConflictingLightPatterns);
            }
        }
        if let Some(cycle) = &self.light_cycle {
            if cycle.period_ticks == 0 || cycle.on_ticks > cycle.period_ticks {
                return Err(SimConfigError::InvalidLightCycle);
            }
            if !(0..=LIGHT_FULL_RAW).contains(&cycle.on_level_raw)
                || !(0..=LIGHT_FULL_RAW).contains(&cycle.off_level_raw)
            {
                return Err(SimConfigError::InvalidLightCycle);
            }
            if self.light_gradient_raw_per_cell != 0 {
                return Err(SimConfigError::ConflictingLightPatterns);
            }
        }
        if let Some(patches) = &self.nutrient_patches
            && (patches.count == 0
                || patches.radius == 0
                || patches.inside_raw < 0
                || patches.outside_raw < 0)
        {
            return Err(SimConfigError::InvalidNutrientPatchPattern);
        }
        if self.nutrients_uniform_raw < 0 {
            return Err(SimConfigError::NegativeFieldValue("nutrients_uniform_raw"));
        }
        if self.toxins_uniform_raw < 0 {
            return Err(SimConfigError::NegativeFieldValue("toxins_uniform_raw"));
        }
        if self.initial_fuel_raw_per_cell < 0 {
            return Err(SimConfigError::NegativeFieldValue(
                "initial_fuel_raw_per_cell",
            ));
        }
        if self.initial_detritus_raw_per_cell < 0 {
            return Err(SimConfigError::NegativeFieldValue(
                "initial_detritus_raw_per_cell",
            ));
        }
        self.chemistry.validate()?;
        if self.chemistry.decay_rate(FieldChannel::Nutrients) > Fx::ZERO
            || self.chemistry.decay_rate(FieldChannel::Toxins) > Fx::ZERO
        {
            return Err(SimConfigError::MatterDecayUnsupported);
        }
        self.cadence.validate(&self.physics)?;
        self.physics.validate()?;
        if self.cell.initial_energy_raw < 0
            || self.cell.maintenance_cost_raw < 0
            || self.cell.division_cost_raw < 0
            || self.cell.min_daughter_energy_raw < 0
            || self.cell.default_radius_raw <= 0
        {
            return Err(SimConfigError::InvalidCellConfig);
        }
        if self.vm.instructions_per_tick == 0 {
            return Err(SimConfigError::InvalidVmConfig);
        }
        self.metabolism.validate()?;
        self.offspring.validate()?;
        Ok(())
    }
}

/// Configuration validation errors.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SimConfigError {
    /// Invalid world configuration.
    #[error("invalid world config: {0}")]
    World(#[from] WorldConfigError),
    /// Invalid chemistry configuration.
    #[error("invalid chemistry config: {0}")]
    Chemistry(#[from] ChemistryError),
    /// Invalid physics configuration.
    #[error("invalid physics config: {0}")]
    Physics(#[from] PhysicsConfigError),
    /// Invalid metabolism configuration.
    #[error("invalid metabolism config: {0}")]
    Metabolism(#[from] MetabolismConfigError),
    /// Invalid offspring/mutation configuration.
    #[error("invalid offspring config: {0}")]
    Offspring(#[from] EvolutionError),
    /// `max_cells` was zero.
    #[error("max_cells must be positive")]
    ZeroMaxCells,
    /// More founders requested than the live-cell cap allows.
    #[error("initial_cells {initial_cells} exceeds max_cells {max_cells}")]
    InitialCellsExceedMax {
        /// Requested founder count.
        initial_cells: u32,
        /// Configured live-cell cap.
        max_cells: u32,
    },
    /// Founder spacing must be positive.
    #[error("initial_spacing must be positive")]
    InvalidInitialSpacing,
    /// Uniform light must be within Q16.16 `[0, 1]`.
    #[error("light_uniform_raw {0} must be in 0..=65536")]
    InvalidLight(i32),
    /// A linear light gradient endpoint was outside Q16.16 `[0, 1]`.
    #[error("light gradient endpoints must be in 0..=65536")]
    InvalidLightGradient,
    /// A periodic light cycle had a zero period, `on_ticks > period`, or an
    /// out-of-range level.
    #[error("light cycle requires period > 0, on_ticks <= period, and levels in 0..=65536")]
    InvalidLightCycle,
    /// More than one light pattern was configured (gradient, per-cell
    /// gradient, or cycle).
    #[error("light_gradient, light_gradient_raw_per_cell and light_cycle are mutually exclusive")]
    ConflictingLightPatterns,
    /// Nutrient patch pattern requires count > 0, radius > 0 and
    /// non-negative inside/outside values.
    #[error("nutrient patches require count > 0, radius > 0 and non-negative levels")]
    InvalidNutrientPatchPattern,
    /// Field/organic initial value was negative.
    #[error("initial value {0} must be non-negative")]
    NegativeFieldValue(&'static str),
    /// Chemistry decay on v1 matter channels is not part of the closed audit.
    #[error("chemistry decay on matter channels Nutrients/Toxins is not supported in v1")]
    MatterDecayUnsupported,
    /// Invalid cadence relationship.
    #[error("invalid cadence: {0}")]
    InvalidCadence(&'static str),
    /// Invalid cell lifecycle configuration.
    #[error("cell config contains negative costs or non-positive radius")]
    InvalidCellConfig,
    /// Invalid VM configuration.
    #[error("vm.instructions_per_tick must be positive")]
    InvalidVmConfig,
}
