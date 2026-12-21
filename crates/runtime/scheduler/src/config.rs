//! Simulation configuration: world, fields, cadences, and subsystem configs.
//!
//! Every scalar is an integer or raw Q16.16 value; there are no floats in the
//! configuration or in authoritative simulation state.

use vitagene_cell::{CellConfig, PhenotypeMechanicsConfig};
use vitagene_chemistry::{ChemistryConfig, ChemistryError};
use vitagene_core::{
    BASE_TICK_HZ, ENVIRONMENT_TICK_HZ, Fx, GENEVM_TICK_HZ, METABOLISM_TICK_HZ, PERCEPTION_TICK_HZ,
    PHYSICS_TICK_HZ, Pcg32, STATISTICS_TICK_HZ, Tick,
};
use vitagene_evolution::{EvolutionError, OffspringConfig};
use vitagene_genevm::{EpigenomeInheritanceMode, VmConfig};
use vitagene_metabolism::{MetabolismConfig, MetabolismConfigError};
use vitagene_morphogenesis::{MorphogenesisConfig, MorphogenesisConfigError};
use vitagene_physics::{PhysicsConfig, PhysicsConfigError};
use vitagene_signaling::{SignalingConfig, SignalingError, TransmissionConfig, TransmissionError};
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
/// PCG32 stream selector used to place deterministic toxin patch centers.
pub const TOXIN_PATCH_STREAM: u64 = 0x5458_5041_5443_4801;
/// PCG32 stream selector used to place deterministic temperature patch centers.
pub const TEMPERATURE_PATCH_STREAM: u64 = 0x5445_4d50_4154_0001;
/// Default abiotic decomposition rate (zero disables the process and preserves
/// v1/v2 calibration hashes; ecology scenarios opt in explicitly).
pub const DEFAULT_DECOMPOSITION_RATE_Q16_RAW: i32 = 0;
/// Default temperature reference (`0` is neutral: reaction factor 1.0,
/// maintenance factor 1.0, zero thermal damage).
pub const DEFAULT_TEMPERATURE_REFERENCE_RAW: i32 = 0;
/// Default temperature safe-range lower bound.
pub const DEFAULT_TEMPERATURE_SAFE_MIN_RAW: i32 = -LIGHT_FULL_RAW;
/// Default temperature safe-range upper bound.
pub const DEFAULT_TEMPERATURE_SAFE_MAX_RAW: i32 = LIGHT_FULL_RAW;
/// Default reaction factor at the cold safe bound (`0.5` Q16.16).
pub const DEFAULT_TEMPERATURE_REACTION_MIN_FACTOR_RAW: i32 = Fx::HALF.raw();
/// Default maintenance multiplier slope per full safe half-range (`0.5`).
pub const DEFAULT_TEMPERATURE_MAINTENANCE_SLOPE_RAW: i32 = Fx::HALF.raw();
/// Default thermal damage per base tick at the hot safe bound (Q16.16 damage
/// units, `512 = 1/128` membrane integrity per tick, matching toxin scale).
pub const DEFAULT_THERMAL_DAMAGE_PER_SPAN_RAW: i32 = 512;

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

/// Deterministic periodic temperature schedule applied every base tick.
///
/// Phase is `tick % period_ticks`; ticks with phase `< high_ticks` use
/// `high_level_raw`, the rest use `low_level_raw`. Tick 0 uses the high level
/// when `high_ticks > 0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemperatureCycle {
    /// Cycle period in base ticks.
    pub period_ticks: u64,
    /// Number of high-temperature ticks at the start of each period.
    pub high_ticks: u64,
    /// Temperature level on high ticks (raw Q16.16 state value).
    pub high_level_raw: i32,
    /// Temperature level on low ticks (raw Q16.16 state value).
    pub low_level_raw: i32,
}

impl TemperatureCycle {
    /// Returns the temperature raw value at `tick` for this schedule.
    pub const fn level_raw_at(&self, tick: Tick) -> i32 {
        if self.period_ticks == 0 {
            return self.low_level_raw;
        }
        if tick.get() % self.period_ticks < self.high_ticks {
            self.high_level_raw
        } else {
            self.low_level_raw
        }
    }
}

/// Deterministic scattered toxin patches on the initial Toxins field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToxinPatchPattern {
    /// Seed for deterministic patch center placement.
    pub seed: u64,
    /// Number of patches.
    pub count: u32,
    /// Patch radius in field cells (inclusive).
    pub radius: u32,
    /// Toxins value inside any patch (raw Q16.16 q per field cell).
    pub inside_raw: i32,
    /// Toxins background value outside every patch (raw Q16.16 q).
    pub outside_raw: i32,
}

/// Deterministic scattered temperature patches on the initial Temperature
/// field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemperaturePatchPattern {
    /// Seed for deterministic patch center placement.
    pub seed: u64,
    /// Number of patches.
    pub count: u32,
    /// Patch radius in field cells (inclusive).
    pub radius: u32,
    /// Temperature value inside any patch (raw Q16.16 state value).
    pub inside_raw: i32,
    /// Temperature background value outside every patch (raw Q16.16 state).
    pub outside_raw: i32,
}

/// Configurable Q16.16 temperature response for ecology ruleset 2.
///
/// The response is linear and monotone within `[safe_min_raw, safe_max_raw]`
/// and saturates outside it:
/// * reaction speed factor is `1.0` at and above `reference_raw`, decreasing
///   linearly to `reaction_min_factor_raw` at `safe_min_raw`;
/// * maintenance cost factor is `1.0` at `reference_raw`, linearly rising by
///   `maintenance_slope_raw / 1.0` at `safe_max_raw` and falling by the same
///   slope at `safe_min_raw`;
/// * thermal damage per base tick is zero at/below `reference_raw` and rises
///   linearly to `thermal_damage_per_span_raw` at `safe_max_raw`.
///
/// With the default reference `0` all effects are neutral at temperature 0,
/// preserving existing calibrated worlds and hashes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemperatureConfig {
    /// Reference temperature raw value (neutral point).
    pub reference_raw: i32,
    /// Lower bound of the safe linear response range.
    pub safe_min_raw: i32,
    /// Upper bound of the safe linear response range.
    pub safe_max_raw: i32,
    /// Reaction factor at the cold safe bound (Q16.16 in `[0, 1]`).
    pub reaction_min_factor_raw: i32,
    /// Maintenance multiplier slope per normalized half-range (`[0, 1]`).
    pub maintenance_slope_raw: i32,
    /// Thermal damage per base tick at the hot safe bound (Q16.16 damage).
    pub thermal_damage_per_span_raw: i32,
}

impl Default for TemperatureConfig {
    fn default() -> Self {
        Self {
            reference_raw: DEFAULT_TEMPERATURE_REFERENCE_RAW,
            safe_min_raw: DEFAULT_TEMPERATURE_SAFE_MIN_RAW,
            safe_max_raw: DEFAULT_TEMPERATURE_SAFE_MAX_RAW,
            reaction_min_factor_raw: DEFAULT_TEMPERATURE_REACTION_MIN_FACTOR_RAW,
            maintenance_slope_raw: DEFAULT_TEMPERATURE_MAINTENANCE_SLOPE_RAW,
            thermal_damage_per_span_raw: DEFAULT_THERMAL_DAMAGE_PER_SPAN_RAW,
        }
    }
}

impl TemperatureConfig {
    const Q16_ONE: i64 = Fx::ONE_RAW as i64;

    /// Normalizes `temperature_raw` into `[-Q16.16_ONE, Q16.16_ONE]` across
    /// the configured safe range around `reference_raw`.
    fn normalized_signed_q16(&self, temperature_raw: i32) -> i64 {
        let clamped = temperature_raw.clamp(self.safe_min_raw, self.safe_max_raw);
        if clamped < self.reference_raw {
            let span = i64::from(self.reference_raw) - i64::from(self.safe_min_raw);
            if span <= 0 {
                return -Self::Q16_ONE;
            }
            let delta = i64::from(clamped) - i64::from(self.reference_raw);
            delta.saturating_mul(Self::Q16_ONE) / span
        } else if clamped > self.reference_raw {
            let span = i64::from(self.safe_max_raw) - i64::from(self.reference_raw);
            if span <= 0 {
                return Self::Q16_ONE;
            }
            let delta = i64::from(clamped) - i64::from(self.reference_raw);
            delta.saturating_mul(Self::Q16_ONE) / span
        } else {
            0
        }
    }

    /// Reaction-speed factor in Q16.16 (monotone nondecreasing in temperature;
    /// exactly `1.0` at/above `reference_raw`).
    pub fn reaction_factor_q16(&self, temperature_raw: i32) -> i32 {
        let x = self.normalized_signed_q16(temperature_raw);
        if x >= 0 {
            return Fx::ONE_RAW;
        }
        // x in [-ONE, 0]; cold deficit = -x in [0, ONE].
        let cold = -x;
        let loss_range =
            Self::Q16_ONE - i64::from(self.reaction_min_factor_raw.clamp(0, Fx::ONE_RAW));
        let loss = loss_range.saturating_mul(cold) / Self::Q16_ONE;
        (Self::Q16_ONE - loss).clamp(0, Self::Q16_ONE) as i32
    }

    /// Maintenance cost multiplier in Q16.16 (monotone nondecreasing in
    /// temperature; exactly `1.0` at `reference_raw`).
    pub fn maintenance_factor_q16(&self, temperature_raw: i32) -> i32 {
        let x = self.normalized_signed_q16(temperature_raw);
        let slope = i64::from(self.maintenance_slope_raw.clamp(0, Fx::ONE_RAW));
        let factor = Self::Q16_ONE + x.saturating_mul(slope) / Self::Q16_ONE;
        factor.clamp(0, i64::from(i32::MAX)) as i32
    }

    /// Thermal damage applied per base tick in Q16.16 damage units (monotone
    /// nondecreasing in temperature; zero at/below `reference_raw`).
    pub fn thermal_damage_raw_per_tick(&self, temperature_raw: i32) -> i32 {
        let x = self.normalized_signed_q16(temperature_raw);
        if x <= 0 || self.thermal_damage_per_span_raw <= 0 {
            return 0;
        }
        let damage = i128::from(self.thermal_damage_per_span_raw) * i128::from(x)
            / i128::from(Self::Q16_ONE);
        damage.clamp(0, i128::from(i32::MAX)) as i32
    }

    /// Applies the temperature maintenance multiplier to a base raw cost,
    /// rounding up so any positive base cost stays positive.
    pub fn maintenance_cost_at(&self, base_raw: i64, temperature_raw: i32) -> i64 {
        let base = i128::from(base_raw.max(0));
        let factor = i128::from(self.maintenance_factor_q16(temperature_raw));
        let scaled = (base * factor + i128::from(Self::Q16_ONE) - 1) / i128::from(Self::Q16_ONE);
        i64::try_from(scaled.max(0)).unwrap_or(i64::MAX)
    }

    /// Deterministic reaction-rate gate: returns true on the exact fraction of
    /// metabolic ticks dictated by `reaction_factor_q16`. At factor `1.0` the
    /// gate is always open; at `0` it is always closed. Over `N` metabolic
    /// ticks the number of open gates is monotone in the factor.
    pub fn reaction_gate_open(
        &self,
        temperature_raw: i32,
        metabolic_tick_ordinal: u64,
        gate_offset_q16: i32,
    ) -> bool {
        let factor = i64::from(self.reaction_factor_q16(temperature_raw));
        if factor >= Self::Q16_ONE {
            return true;
        }
        if factor <= 0 {
            return false;
        }
        let offset = i64::from(gate_offset_q16.clamp(0, Fx::ONE_RAW - 1));
        let factor = i128::from(factor);
        let offset = i128::from(offset);
        let one = i128::from(Self::Q16_ONE);
        let ordinal = i128::from(metabolic_tick_ordinal);
        let current = (ordinal * factor + offset) / one;
        let previous = ((ordinal - 1).max(0) * factor + offset) / one;
        current > previous
    }

    /// Validates bounds and monotone-response parameters.
    pub fn validate(&self) -> Result<(), SimConfigError> {
        if self.safe_min_raw >= self.reference_raw || self.reference_raw >= self.safe_max_raw {
            return Err(SimConfigError::InvalidTemperatureConfig(
                "require safe_min_raw < reference_raw < safe_max_raw",
            ));
        }
        if !(0..=Fx::ONE_RAW).contains(&self.reaction_min_factor_raw) {
            return Err(SimConfigError::InvalidTemperatureConfig(
                "reaction_min_factor_raw must be within Q16.16 [0, 1]",
            ));
        }
        if !(0..=Fx::ONE_RAW).contains(&self.maintenance_slope_raw) {
            return Err(SimConfigError::InvalidTemperatureConfig(
                "maintenance_slope_raw must be within Q16.16 [0, 1]",
            ));
        }
        if self.thermal_damage_per_span_raw < 0 {
            return Err(SimConfigError::InvalidTemperatureConfig(
                "thermal_damage_per_span_raw must be non-negative",
            ));
        }
        Ok(())
    }
}

/// Abiotic environment configuration (VIT-113, ecology ruleset 2).
///
/// All fields default to neutral values so legacy/calibrated worlds and
/// hashes stay unchanged unless a scenario/config opts in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbioticConfig {
    /// Fraction of each field cell's local detritus `D` converted to local
    /// `Nutrients` `N` per environment step, Q16.16 in `[0, 1]`.
    pub decomposition_rate_q16: Fx,
    /// Initial oxygen level. Used as a finite local pool by ruleset 4.
    pub oxygen_uniform_raw: i32,
    /// Initial carbon dioxide level, in Q16.16 equivalents.
    pub carbon_dioxide_uniform_raw: i32,
    /// Gas patches use the same geometry and seed stream as toxin patches.
    pub oxygen_patches: Option<ToxinPatchPattern>,
    pub carbon_dioxide_patches: Option<ToxinPatchPattern>,
    /// Optional deterministic toxin patches (overrides uniform Toxins).
    pub toxin_patches: Option<ToxinPatchPattern>,
    /// Optional deterministic temperature patches (mutually exclusive with
    /// `temperature_cycle`).
    pub temperature_patches: Option<TemperaturePatchPattern>,
    /// Optional periodic temperature cycle (overrides uniform/patches).
    pub temperature_cycle: Option<TemperatureCycle>,
    /// Temperature-dependent reaction/maintenance/damage response.
    pub temperature: TemperatureConfig,
}

impl Default for AbioticConfig {
    fn default() -> Self {
        Self {
            decomposition_rate_q16: Fx::from_raw(DEFAULT_DECOMPOSITION_RATE_Q16_RAW),
            oxygen_uniform_raw: 0,
            carbon_dioxide_uniform_raw: 0,
            oxygen_patches: None,
            carbon_dioxide_patches: None,
            toxin_patches: None,
            temperature_patches: None,
            temperature_cycle: None,
            temperature: TemperatureConfig::default(),
        }
    }
}

impl AbioticConfig {
    /// Validates decomposition rate, static gas values, patterns and
    /// temperature response configuration.
    pub fn validate(&self) -> Result<(), SimConfigError> {
        if self.decomposition_rate_q16 < Fx::ZERO || self.decomposition_rate_q16 > Fx::ONE {
            return Err(SimConfigError::InvalidAbioticConfig(
                "decomposition_rate_q16 must be within Q16.16 [0, 1]",
            ));
        }
        if self.oxygen_uniform_raw < 0 {
            return Err(SimConfigError::NegativeFieldValue("oxygen_uniform_raw"));
        }
        if self.carbon_dioxide_uniform_raw < 0 {
            return Err(SimConfigError::NegativeFieldValue(
                "carbon_dioxide_uniform_raw",
            ));
        }
        for patches in [self.oxygen_patches, self.carbon_dioxide_patches]
            .into_iter()
            .flatten()
        {
            if !(1..=MAX_GAS_PATCHES).contains(&patches.count)
                || patches.radius == 0
                || patches.radius > i32::MAX as u32
                || patches.inside_raw < 0
                || patches.outside_raw < 0
            {
                return Err(SimConfigError::InvalidAbioticConfig(
                    "invalid gas patch count, radius or level",
                ));
            }
        }
        if let Some(patches) = &self.toxin_patches
            && (patches.count == 0
                || patches.radius == 0
                || patches.inside_raw < 0
                || patches.outside_raw < 0)
        {
            return Err(SimConfigError::InvalidToxinPatchPattern);
        }
        if let Some(patches) = &self.temperature_patches
            && (patches.count == 0 || patches.radius == 0)
        {
            return Err(SimConfigError::InvalidTemperaturePatchPattern);
        }
        if let Some(cycle) = &self.temperature_cycle {
            if cycle.period_ticks == 0 || cycle.high_ticks > cycle.period_ticks {
                return Err(SimConfigError::InvalidTemperatureCycle);
            }
            if self.temperature_patches.is_some() {
                return Err(SimConfigError::ConflictingTemperaturePatterns);
            }
        }
        self.temperature.validate()?;
        Ok(())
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

fn patch_centers(seed: u64, stream: u64, count: u32, width: u32, height: u32) -> Vec<(u32, u32)> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let mut rng = Pcg32::new(seed, stream);
    let count = count as usize;
    let mut centers = Vec::with_capacity(count);
    for _ in 0..count {
        let x = rng.next_bounded_u32(width);
        let y = rng.next_bounded_u32(height);
        centers.push((x, y));
    }
    centers
}

/// Generates the deterministic patch centers for `pattern` in row-major draw
/// order (all X,Y pairs are returned even if patches overlap).
pub fn nutrient_patch_centers(
    pattern: &NutrientPatchPattern,
    width: u32,
    height: u32,
) -> Vec<(u32, u32)> {
    patch_centers(
        pattern.seed,
        NUTRIENT_PATCH_STREAM,
        pattern.count,
        width,
        height,
    )
}

/// Generates deterministic toxin patch centers using `TOXIN_PATCH_STREAM`.
pub fn toxin_patch_centers(
    pattern: &ToxinPatchPattern,
    width: u32,
    height: u32,
) -> Vec<(u32, u32)> {
    patch_centers(
        pattern.seed,
        TOXIN_PATCH_STREAM,
        pattern.count,
        width,
        height,
    )
}

/// Generates deterministic temperature patch centers using
/// `TEMPERATURE_PATCH_STREAM`.
pub fn temperature_patch_centers(
    pattern: &TemperaturePatchPattern,
    width: u32,
    height: u32,
) -> Vec<(u32, u32)> {
    patch_centers(
        pattern.seed,
        TEMPERATURE_PATCH_STREAM,
        pattern.count,
        width,
        height,
    )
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

/// Raw Q16.16 value of a full orientation turn (`360 degrees`).
///
/// Headings and `ROTATE` deltas are expressed in Q16.16 turns: `1.0` is one
/// full revolution. Movement and thrust use the 16-direction fixed table
/// `{index = (heading_raw >> 12) & 15}` (22.5-degree steps, index 0 = `+X`).
pub const HEADING_FULL_TURN_RAW: i32 = 65_536;
/// Default `MOVE` base cost (`0.25u` raw energy).
pub const DEFAULT_MOVE_BASE_COST_RAW: i32 = 64;
/// Default `MOVE` cost per Q16.16 world unit of distance (`1u` per unit).
pub const DEFAULT_MOVE_PER_UNIT_COST_RAW: i32 = 256;
/// Default `MOVE` maximum distance (`2.0` world units).
pub const DEFAULT_MOVE_MAX_DISTANCE_RAW: i32 = 2 * 65_536;
/// Default `ROTATE` cost (`0.25u` raw energy).
pub const DEFAULT_ROTATE_COST_RAW: i32 = 64;
/// Default `THRUST` base cost (`0.25u` raw energy).
pub const DEFAULT_THRUST_BASE_COST_RAW: i32 = 64;
/// Default `THRUST` cost per Q16.16 force unit (`1u` per unit).
pub const DEFAULT_THRUST_PER_FORCE_COST_RAW: i32 = 256;
/// Default `THRUST` maximum force magnitude (`4.0` velocity units).
pub const DEFAULT_THRUST_MAX_FORCE_RAW: i32 = 4 * 65_536;
/// Default `EMIT` base cost (`0.5u` raw energy).
pub const DEFAULT_EMIT_BASE_COST_RAW: i32 = 128;
/// Default `EMIT` cost per Q16.16 strength unit (`1u` per full signal).
pub const DEFAULT_EMIT_PER_STRENGTH_COST_RAW: i32 = 256;
/// Default `EMIT` maximum strength (`1.0` Q16.16 signal raw).
pub const DEFAULT_EMIT_MAX_STRENGTH_RAW: i32 = 65_536;
/// Default `TRANSFER` cost (`0.25u` raw energy).
pub const DEFAULT_TRANSFER_COST_RAW: i32 = 64;
/// Default `EXCHANGE` (HGT request) cost (`0.5u` raw energy).
pub const DEFAULT_HGT_EXCHANGE_COST_RAW: i32 = 128;
/// Default `INTEGRATE` (HGT genome integration) cost (`2u` raw energy).
pub const DEFAULT_HGT_INTEGRATE_COST_RAW: i32 = 512;
/// Default HGT contact distance factor (`~1.2` times `r_a + r_b`).
pub const DEFAULT_HGT_CONTACT_FACTOR_RAW: i32 = 78_643;
/// Default partner search radius for selector resolution (`4.0` world units).
pub const DEFAULT_PARTNER_SEARCH_RADIUS_RAW: i32 = 4 * 65_536;
/// Default local radius for nearest-neighbor and kin surface sensing (`6.0`).
pub const DEFAULT_SURFACE_SENSOR_RADIUS_RAW: i32 = 6 * 65_536;
/// Default minimum surface-marker Jaccard similarity for compatible contact
/// (`0.5` Q16.16).
pub const DEFAULT_SURFACE_MIN_SIMILARITY_RAW: i32 = 32_768;
/// Default surface-marker relatedness threshold separating kin (`r >=
/// threshold`) from non-kin (`r < threshold`), `0.5` Q16.16.
pub const DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16: i32 = 32_768;
/// Default extra raw energy/heat cost of an obligate crossover conjugation
/// (`1u`) charged on top of the `INTEGRATE` cost.
pub const DEFAULT_CONJUGATION_CROSSOVER_COST_RAW: i32 = 256;
/// Default raw energy/heat cost per inherited epigenome mark (`1u`).
pub const DEFAULT_EPIGENOME_INHERITANCE_COST_PER_MARK_RAW: i32 = 256;
/// Default child share of division energy/free matter (Q16.16 `0.5`).
pub const DEFAULT_DIVISION_CHILD_SHARE_Q16: i32 = 32_768;

/// Additive conjugation/crossover configuration (VIT-112, ADR-0017).
///
/// Disabled by default so legacy HGT fragment integration, state hashes and
/// snapshots remain byte-identical. When enabled, an `INTEGRATE` whose
/// recipient and staged donor genomes both encode a positive VGEN v2
/// `crossover_weight` performs a deterministic two-parent crossover instead of
/// single-gene fragment integration. Contact, surface compatibility and
/// `EXCHANGE` costs remain enforced by the existing HGT path; the crossover
/// additionally charges `crossover_cost_raw` into heat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConjugationConfig {
    /// Master switch for the obligate crossover conjugation path.
    pub enabled: bool,
    /// Extra non-negative raw energy/heat cost of a successful crossover.
    pub crossover_cost_raw: i32,
}

impl Default for ConjugationConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            crossover_cost_raw: DEFAULT_CONJUGATION_CROSSOVER_COST_RAW,
        }
    }
}

impl ConjugationConfig {
    /// True when the conjugation configuration is the legacy default.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Validates the non-negative crossover cost.
    pub fn validate(&self) -> Result<(), SimConfigError> {
        if self.crossover_cost_raw < 0 {
            return Err(SimConfigError::InvalidMechanics(
                "conjugation crossover cost must be non-negative",
            ));
        }
        Ok(())
    }
}

/// Additive differentiation / oriented-division configuration (VIT-110,
/// ADR-0019).
///
/// All fields default to the legacy v1 behavior (`Reset` epigenome
/// inheritance, hash-derived division direction, equal energy/matter split,
/// no inheritance cost) so cfg-default worlds omit snapshot/hash extensions
/// and keep their canonical bytes and `state_hash` unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DifferentiationConfig {
    /// Epigenome inheritance mode across division (`Reset` by default).
    pub epigenome_inheritance: EpigenomeInheritanceMode,
    /// When true, division prefers the cell's heading direction instead of
    /// the legacy deterministic hash of `CellId`.
    pub oriented_division: bool,
    /// Raw energy/heat cost charged per inherited epigenome mark.
    pub inheritance_cost_per_mark_raw: i32,
    /// Child share of remaining energy after division cost (Q16.16 `[0, 1]`).
    pub division_energy_child_share_q16: i32,
    /// Child share of free pools `N/F/D/X` (Q16.16 `[0, 1]`).
    pub division_matter_child_share_q16: i32,
}

impl Default for DifferentiationConfig {
    fn default() -> Self {
        Self {
            epigenome_inheritance: EpigenomeInheritanceMode::Reset,
            oriented_division: false,
            inheritance_cost_per_mark_raw: DEFAULT_EPIGENOME_INHERITANCE_COST_PER_MARK_RAW,
            division_energy_child_share_q16: DEFAULT_DIVISION_CHILD_SHARE_Q16,
            division_matter_child_share_q16: DEFAULT_DIVISION_CHILD_SHARE_Q16,
        }
    }
}

impl DifferentiationConfig {
    /// True when the configuration equals the legacy default.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Validates cost and share bounds.
    pub fn validate(&self) -> Result<(), SimConfigError> {
        if self.inheritance_cost_per_mark_raw < 0 {
            return Err(SimConfigError::InvalidDifferentiationConfig(
                "inheritance_cost_per_mark_raw must be non-negative",
            ));
        }
        for share in [
            self.division_energy_child_share_q16,
            self.division_matter_child_share_q16,
        ] {
            if !(0..=LIGHT_FULL_RAW).contains(&share) {
                return Err(SimConfigError::InvalidDifferentiationConfig(
                    "division child shares must be within Q16.16 [0, 1]",
                ));
            }
        }
        Ok(())
    }

    /// True when epigenome marks are inherited (and inheritance costs apply).
    pub const fn inherits_marks(&self) -> bool {
        !matches!(self.epigenome_inheritance, EpigenomeInheritanceMode::Reset)
    }
}

/// Validated configuration of physical cell mechanics owned by the scheduler.
///
/// All costs are raw Q16.16 energy (`1u = 256 raw`); distances, forces and
/// signal strengths are raw Q16.16 world units. Selector-based mechanics
/// (`DIGEST`/`PUNCTURE`/`ATTACH`/`DETACH`/`TRANSFER`/`EXCHANGE`) resolve their
/// Q16.16 selector as `rank = selector >> 16` (upper 16 bits) plus `flags =
/// selector & 0xFFFF` (lower 16 bits). Flags bits `[2:0]` select the candidate
/// mode (`0` any, `1` kin-only, `2` non-kin-only, `3` closest kin, `4` most
/// different); bits `[15:3]` must be zero. Candidates are ordered by
/// `(distance_sq, CellId)` within `partner_search_radius`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MechanicsConfig {
    /// Base energy cost of `MOVE` per intent.
    pub move_base_cost_raw: i32,
    /// Additional `MOVE` energy per Q16.16 world unit of distance.
    pub move_per_unit_cost_raw: i32,
    /// Maximum distance per `MOVE` intent (Q16.16 world units).
    pub move_max_distance: Fx,
    /// Energy cost of `ROTATE`.
    pub rotate_cost_raw: i32,
    /// Base energy cost of `THRUST`.
    pub thrust_base_cost_raw: i32,
    /// Additional `THRUST` energy per Q16.16 force unit.
    pub thrust_per_force_cost_raw: i32,
    /// Maximum `|force|` per `THRUST` intent (Q16.16 velocity units).
    pub thrust_max_force: Fx,
    /// Base energy cost of `EMIT`.
    pub emit_base_cost_raw: i32,
    /// Additional `EMIT` energy per Q16.16 strength unit.
    pub emit_per_strength_cost_raw: i32,
    /// Maximum signal strength per `EMIT` (Q16.16 raw).
    pub emit_max_strength: Fx,
    /// Energy cost of `TRANSFER`.
    pub transfer_cost_raw: i32,
    /// Energy cost of a successful `EXCHANGE` request.
    pub hgt_exchange_cost_raw: i32,
    /// Energy cost of a successful `INTEGRATE` integration.
    pub hgt_integrate_cost_raw: i32,
    /// HGT contact distance included between two cells (`*(r_a + r_b)`).
    pub hgt_contact_factor: Fx,
    /// Radius within which selector ranks are collected.
    pub partner_search_radius: Fx,
    /// Local radius used for nearest-neighbor and kin surface sensing.
    pub surface_sensor_radius: Fx,
    /// Enables marker-based receptor compatibility checks for contact actions.
    pub surface_compatibility_enabled: bool,
    /// Minimum Jaccard marker similarity required for `ATTACH` (Q16.16).
    pub attach_min_surface_similarity_raw: i32,
    /// Minimum Jaccard marker similarity required for `EXCHANGE` (Q16.16).
    pub exchange_min_surface_similarity_raw: i32,
    /// Relatedness threshold (`r >= threshold` means kin) for kin scan
    /// channels and partner-selector flags (Q16.16 in `[0, 1]`).
    pub kin_relatedness_threshold_q16: i32,
}

impl Default for MechanicsConfig {
    fn default() -> Self {
        Self {
            move_base_cost_raw: DEFAULT_MOVE_BASE_COST_RAW,
            move_per_unit_cost_raw: DEFAULT_MOVE_PER_UNIT_COST_RAW,
            move_max_distance: Fx::from_raw(DEFAULT_MOVE_MAX_DISTANCE_RAW),
            rotate_cost_raw: DEFAULT_ROTATE_COST_RAW,
            thrust_base_cost_raw: DEFAULT_THRUST_BASE_COST_RAW,
            thrust_per_force_cost_raw: DEFAULT_THRUST_PER_FORCE_COST_RAW,
            thrust_max_force: Fx::from_raw(DEFAULT_THRUST_MAX_FORCE_RAW),
            emit_base_cost_raw: DEFAULT_EMIT_BASE_COST_RAW,
            emit_per_strength_cost_raw: DEFAULT_EMIT_PER_STRENGTH_COST_RAW,
            emit_max_strength: Fx::from_raw(DEFAULT_EMIT_MAX_STRENGTH_RAW),
            transfer_cost_raw: DEFAULT_TRANSFER_COST_RAW,
            hgt_exchange_cost_raw: DEFAULT_HGT_EXCHANGE_COST_RAW,
            hgt_integrate_cost_raw: DEFAULT_HGT_INTEGRATE_COST_RAW,
            hgt_contact_factor: Fx::from_raw(DEFAULT_HGT_CONTACT_FACTOR_RAW),
            partner_search_radius: Fx::from_raw(DEFAULT_PARTNER_SEARCH_RADIUS_RAW),
            surface_sensor_radius: Fx::from_raw(DEFAULT_SURFACE_SENSOR_RADIUS_RAW),
            surface_compatibility_enabled: false,
            attach_min_surface_similarity_raw: DEFAULT_SURFACE_MIN_SIMILARITY_RAW,
            exchange_min_surface_similarity_raw: DEFAULT_SURFACE_MIN_SIMILARITY_RAW,
            kin_relatedness_threshold_q16: DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16,
        }
    }
}

impl MechanicsConfig {
    /// Validates non-negative costs and strictly positive limits.
    pub fn validate(&self) -> Result<(), SimConfigError> {
        if self.move_base_cost_raw < 0
            || self.move_per_unit_cost_raw < 0
            || self.rotate_cost_raw < 0
            || self.thrust_base_cost_raw < 0
            || self.thrust_per_force_cost_raw < 0
            || self.emit_base_cost_raw < 0
            || self.emit_per_strength_cost_raw < 0
            || self.transfer_cost_raw < 0
            || self.hgt_exchange_cost_raw < 0
            || self.hgt_integrate_cost_raw < 0
        {
            return Err(SimConfigError::InvalidMechanics(
                "mechanics costs must be non-negative",
            ));
        }
        if self.move_max_distance <= Fx::ZERO {
            return Err(SimConfigError::InvalidMechanics(
                "move_max_distance must be positive",
            ));
        }
        if self.thrust_max_force <= Fx::ZERO {
            return Err(SimConfigError::InvalidMechanics(
                "thrust_max_force must be positive",
            ));
        }
        if self.emit_max_strength <= Fx::ZERO {
            return Err(SimConfigError::InvalidMechanics(
                "emit_max_strength must be positive",
            ));
        }
        if self.hgt_contact_factor <= Fx::ZERO {
            return Err(SimConfigError::InvalidMechanics(
                "hgt_contact_factor must be positive",
            ));
        }
        if self.partner_search_radius <= Fx::ZERO {
            return Err(SimConfigError::InvalidMechanics(
                "partner_search_radius must be positive",
            ));
        }
        if self.surface_sensor_radius <= Fx::ZERO {
            return Err(SimConfigError::InvalidMechanics(
                "surface_sensor_radius must be positive",
            ));
        }
        if !(0..=LIGHT_FULL_RAW).contains(&self.attach_min_surface_similarity_raw)
            || !(0..=LIGHT_FULL_RAW).contains(&self.exchange_min_surface_similarity_raw)
        {
            return Err(SimConfigError::InvalidMechanics(
                "surface similarity thresholds must be within Q16.16 [0, 1]",
            ));
        }
        if !(0..=LIGHT_FULL_RAW).contains(&self.kin_relatedness_threshold_q16) {
            return Err(SimConfigError::InvalidMechanics(
                "kin_relatedness_threshold_q16 must be within Q16.16 [0, 1]",
            ));
        }
        Ok(())
    }
}

/// Simulation rules, independent of the ISA and snapshot format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Ruleset {
    Legacy = 1,
    Ecology = 2,
    /// Opt-in division geometry, pair-scoped attachment and checked gene
    /// transfer (ADR-0029 and ADR-0030).
    EcologyV3 = 3,
    /// Finite local gas cycle and fuel grazing on top of v3 (ADR-0034).
    EcologyV4 = vitagene_protocol::snapshot_v2::GAS_CYCLE_RULESET,
    /// Local, oxygen-limited photooxidation in water on top of v4 (ADR-0037).
    EcologyV5 = vitagene_protocol::snapshot_v2::PHOTOOXIDATION_RULESET,
    /// Seasonal light, local contamination and division arbitration (ADR-0038).
    EcologyV6 = vitagene_protocol::snapshot_v2::SEASONAL_ECOLOGY_RULESET,
    /// Bonded reinforcement and wound-directed division on v4 (ADR-0042).
    EcologyV7 = vitagene_protocol::snapshot_v2::LIVING_MEMBRANE_RULESET,
    /// Reefs, moving water and seasonal nutrient transport (ADR-0046).
    EcologyV8 = vitagene_protocol::snapshot_v2::STRAITS_RULESET,
    /// Multi-site repair and bonded supply on v7 (ADR-0051).
    EcologyV9 = vitagene_protocol::snapshot_v2::WOUND_CLOSURE_RULESET,
    /// Straits with a directional mechanoreceptor for solid obstacles (ADR-0052).
    EcologyV10 = vitagene_protocol::snapshot_v2::OBSTACLE_CONTACT_RULESET,
    /// Demand-driven circulation on v9 (ADR-0053).
    EcologyV11 = vitagene_protocol::snapshot_v2::CIRCULATION_RULESET,
    /// Straits with toxin respiration and reversible dormancy (ADR-0064).
    EcologyV12 = vitagene_protocol::snapshot_v2::TOXIN_RESPIRATION_RULESET,
}

pub const SHIELD_RECEPTOR: u8 = 15;
pub const DORMANCY_WORD: usize = vitagene_genome::MEMORY_BYTES / 4 - 1;
pub(crate) const DORMANT_UPKEEP_DIVISOR: i64 = 8;

pub(crate) const METABOLIC_BEAT_RECEPTOR: u8 = 10;
pub(crate) const FREE_MEMBRANE_RECEPTOR: u8 = 11;
pub(crate) const SUPPLY_RECEPTOR: u8 = 12;
pub(crate) const GAP_DISTANCE_RECEPTOR: u8 = 13;
pub(crate) const GAP_DIRECTION_RECEPTOR: u8 = 14;
pub(crate) const SUPPLY_SELECTOR: i32 = 5;
pub(crate) const CIRCULATION_SELECTOR: i32 = 6;
pub(crate) const PULSE_ENERGY_RAW: i32 = 96 * vitagene_cell::units::U_RAW as i32;
pub(crate) const PULSE_MATTER_RAW: i32 = Fx::ONE.raw();
/// A former edge can stand down once the next tear is beyond local reach.
pub(crate) const WOUND_EDGE_RADIUS: Fx = Fx::from_int(3);
pub(crate) const IMPACT_RECEPTOR: u8 = 15;
pub(crate) const VACANCY_TICKS: u64 = 600;
// In the tissue profile excess structural stock increases inertia but not
// the mature footprint. A daughter receives half a founder's B and M.
const TISSUE_BUD_B_RAW: i32 = 4 * Fx::ONE.raw();
const TISSUE_BUD_M_RAW: i32 = 2 * Fx::ONE.raw();

/// At full light a water site can oxidize this fraction (1 / divisor)
/// of its X stock per environment step, subject to Q16.16 resolution.
pub(crate) const PHOTOOXIDATION_DIVISOR: i64 = 2_048;

/// Bound the per-site work at genesis. Patch coordinates are never recomputed during a tick.
pub const MAX_GAS_PATCHES: u32 = vitagene_protocol::snapshot_v2::MAX_GAS_PATCHES;

// Ruleset 2 contact constants (ADR-0014). One energy unit is 256 raw.
pub(crate) const PUNCTURE_COST: i64 = 8 * vitagene_cell::units::U_RAW;
pub(crate) const DIGEST_COST: i64 = 4 * vitagene_cell::units::U_RAW;
pub(crate) const DIGEST_ENERGY: i32 = 192 * vitagene_cell::units::U_RAW as i32;
pub(crate) const DIGEST_HEAT_DIVISOR: i32 = 4;
pub(crate) const DIGEST_BIOMASS_RATIO: i32 = 2;
pub(crate) const PUNCTURE_DAMAGE: i32 = Fx::ONE.raw() / 2;
pub(crate) const DIGEST_DAMAGE: i32 = Fx::ONE.raw() / 4;
const WEAR_START_TICKS: u64 = 2400;
const WEAR_INTERVAL_TICKS: u64 = 120;

/// Default base energy cost of `REINFORCE` (`2u`).
pub const DEFAULT_REINFORCE_BASE_COST_RAW: i32 = 2 * vitagene_cell::units::U_RAW as i32;
/// Default `REINFORCE` cost per Q16.16 protection unit (`2u` per full `1.0`).
pub const DEFAULT_REINFORCE_PER_AMOUNT_COST_RAW: i32 = 2 * vitagene_cell::units::U_RAW as i32;
/// Default maximum accumulated membrane protection (`1.0` damage unit).
pub const DEFAULT_REINFORCE_MAX_AMOUNT_RAW: i32 = Fx::ONE.raw();
/// Default protection duration in base ticks (`2s` at 60 Hz).
pub const DEFAULT_REINFORCE_DURATION_TICKS: u64 = 120;
/// Default base energy cost of material toxin excretion via `EMIT TOXINS`.
pub const DEFAULT_TOXIN_EXCRETION_BASE_COST_RAW: i32 = vitagene_cell::units::U_RAW as i32;
/// Default excretion cost per full `1q` of toxin (`2u`).
pub const DEFAULT_TOXIN_EXCRETION_PER_Q_COST_RAW: i32 = 2 * vitagene_cell::units::U_RAW as i32;
/// Default maximum toxin amount moved by one excretion action (`1q`).
pub const DEFAULT_TOXIN_EXCRETION_MAX_RAW: i32 = Fx::ONE.raw();
/// Default toxin damage per full `1q` local concentration per base tick.
///
/// `512` raw Q16.16 damage units = `1/128` membrane integrity per base tick
/// at `1q` concentration (lethal from full integrity after 128 ticks).
pub const DEFAULT_TOXIN_DAMAGE_PER_Q_TICK_RAW: i32 = 512;
/// Genome `Channel::Toxins` id (5) used as the material `EMIT` excretion channel.
pub const TOXIN_EXCRETION_CHANNEL: u8 = vitagene_genome::Channel::Toxins as u8;

/// Validated configuration of base attack/defense primitives and toxin
/// dose-response. All values are raw integer/Q16.16 units; defaults preserve
/// the ADR-0014 contact-feeding constants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CombatConfig {
    /// Successful `PUNCTURE` energy cost (raw energy, charged to heat).
    pub puncture_cost_raw: i64,
    /// Membrane integrity damage of one unmitigated `PUNCTURE` (Q16.16).
    pub puncture_damage_raw: i32,
    /// Successful `DIGEST` energy cost (raw energy, charged to heat).
    pub digest_cost_raw: i64,
    /// Maximum `DIGEST` dose (Q16.16, `1.0` full dose).
    pub digest_max_dose_raw: i32,
    /// Membrane integrity damage at full `DIGEST` dose (Q16.16).
    pub digest_damage_raw: i32,
    /// Maximum free energy extracted at full `DIGEST` dose (raw energy).
    pub digest_energy_raw: i32,
    /// Heat dissipation divisor for extracted energy (ceil(energy / divisor)).
    pub digest_heat_divisor: i32,
    /// Biomass transfer multiplier per Q16.16 dose (`2q` at full dose).
    pub digest_biomass_ratio: i32,
    /// `REINFORCE` base energy cost (raw energy, charged to heat).
    pub reinforce_base_cost_raw: i32,
    /// `REINFORCE` energy cost per Q16.16 protection unit.
    pub reinforce_per_amount_cost_raw: i32,
    /// Upper bound on active membrane protection (Q16.16 damage units).
    pub reinforce_max_amount_raw: i32,
    /// Reinforcement duration in base ticks from the last `REINFORCE`.
    pub reinforce_duration_ticks: u64,
    /// Material toxin excretion base energy cost (raw energy).
    pub toxin_excretion_base_cost_raw: i32,
    /// Material toxin excretion energy cost per Q16.16 `q` excreted.
    pub toxin_excretion_per_q_cost_raw: i32,
    /// Maximum toxin `X` amount moved per excretion action (Q16.16 `q`).
    pub toxin_excretion_max_raw: i32,
    /// Toxin damage per full `1q` local concentration per base tick (Q16.16).
    pub toxin_damage_per_q_tick_raw: i32,
    /// Minimum Jaccard marker similarity required for `PUNCTURE` (Q16.16).
    pub puncture_min_surface_similarity_raw: i32,
    /// Minimum Jaccard marker similarity required for `DIGEST` (Q16.16).
    pub digest_min_surface_similarity_raw: i32,
}

impl Default for CombatConfig {
    fn default() -> Self {
        Self {
            puncture_cost_raw: PUNCTURE_COST,
            puncture_damage_raw: PUNCTURE_DAMAGE,
            digest_cost_raw: DIGEST_COST,
            digest_max_dose_raw: Fx::ONE.raw(),
            digest_damage_raw: DIGEST_DAMAGE,
            digest_energy_raw: DIGEST_ENERGY,
            digest_heat_divisor: DIGEST_HEAT_DIVISOR,
            digest_biomass_ratio: DIGEST_BIOMASS_RATIO,
            reinforce_base_cost_raw: DEFAULT_REINFORCE_BASE_COST_RAW,
            reinforce_per_amount_cost_raw: DEFAULT_REINFORCE_PER_AMOUNT_COST_RAW,
            reinforce_max_amount_raw: DEFAULT_REINFORCE_MAX_AMOUNT_RAW,
            reinforce_duration_ticks: DEFAULT_REINFORCE_DURATION_TICKS,
            toxin_excretion_base_cost_raw: DEFAULT_TOXIN_EXCRETION_BASE_COST_RAW,
            toxin_excretion_per_q_cost_raw: DEFAULT_TOXIN_EXCRETION_PER_Q_COST_RAW,
            toxin_excretion_max_raw: DEFAULT_TOXIN_EXCRETION_MAX_RAW,
            toxin_damage_per_q_tick_raw: DEFAULT_TOXIN_DAMAGE_PER_Q_TICK_RAW,
            puncture_min_surface_similarity_raw: DEFAULT_SURFACE_MIN_SIMILARITY_RAW,
            digest_min_surface_similarity_raw: DEFAULT_SURFACE_MIN_SIMILARITY_RAW,
        }
    }
}

impl CombatConfig {
    /// Validates non-negative costs/damage and positive bounds/durations.
    pub fn validate(&self) -> Result<(), SimConfigError> {
        if self.puncture_cost_raw < 0
            || self.digest_cost_raw < 0
            || self.puncture_damage_raw < 0
            || self.digest_max_dose_raw <= 0
            || self.digest_damage_raw < 0
            || self.digest_energy_raw < 0
            || self.digest_heat_divisor <= 0
            || self.digest_biomass_ratio < 0
            || self.reinforce_base_cost_raw < 0
            || self.reinforce_per_amount_cost_raw < 0
            || self.reinforce_max_amount_raw <= 0
            || self.reinforce_duration_ticks == 0
            || self.toxin_excretion_base_cost_raw < 0
            || self.toxin_excretion_per_q_cost_raw < 0
            || self.toxin_excretion_max_raw <= 0
            || self.toxin_damage_per_q_tick_raw < 0
        {
            return Err(SimConfigError::InvalidCombat(
                "combat costs/damage must be non-negative and bounds/durations positive",
            ));
        }
        if !(0..=LIGHT_FULL_RAW).contains(&self.puncture_min_surface_similarity_raw)
            || !(0..=LIGHT_FULL_RAW).contains(&self.digest_min_surface_similarity_raw)
        {
            return Err(SimConfigError::InvalidCombat(
                "surface similarity thresholds must be within Q16.16 [0, 1]",
            ));
        }
        Ok(())
    }
}

impl Ruleset {
    /// Decode a persisted or requested rule version, independent of the ISA.
    pub const fn from_version(version: u32) -> Option<Self> {
        match version {
            1 => Some(Self::Legacy),
            2 => Some(Self::Ecology),
            3 => Some(Self::EcologyV3),
            vitagene_protocol::snapshot_v2::GAS_CYCLE_RULESET => Some(Self::EcologyV4),
            vitagene_protocol::snapshot_v2::PHOTOOXIDATION_RULESET => Some(Self::EcologyV5),
            vitagene_protocol::snapshot_v2::SEASONAL_ECOLOGY_RULESET => Some(Self::EcologyV6),
            vitagene_protocol::snapshot_v2::LIVING_MEMBRANE_RULESET => Some(Self::EcologyV7),
            vitagene_protocol::snapshot_v2::STRAITS_RULESET => Some(Self::EcologyV8),
            vitagene_protocol::snapshot_v2::WOUND_CLOSURE_RULESET => Some(Self::EcologyV9),
            vitagene_protocol::snapshot_v2::OBSTACLE_CONTACT_RULESET => Some(Self::EcologyV10),
            vitagene_protocol::snapshot_v2::CIRCULATION_RULESET => Some(Self::EcologyV11),
            vitagene_protocol::snapshot_v2::TOXIN_RESPIRATION_RULESET => Some(Self::EcologyV12),
            _ => None,
        }
    }

    pub const fn uses_ecology(self) -> bool {
        !matches!(self, Self::Legacy)
    }

    pub const fn uses_v3_mechanics(self) -> bool {
        matches!(self, Self::EcologyV3) || self.uses_gas_cycle()
    }

    pub const fn uses_gas_cycle(self) -> bool {
        matches!(self, Self::EcologyV4) || self.uses_photooxidation() || self.uses_living_membrane()
    }

    pub const fn uses_living_membrane(self) -> bool {
        matches!(self, Self::EcologyV7) || self.uses_wound_closure()
    }

    pub const fn uses_wound_closure(self) -> bool {
        matches!(self, Self::EcologyV9) || self.uses_circulation()
    }

    pub const fn uses_circulation(self) -> bool {
        matches!(self, Self::EcologyV11)
    }

    pub const fn uses_photooxidation(self) -> bool {
        matches!(self, Self::EcologyV5) || self.uses_seasonal_ecology()
    }

    pub const fn uses_seasonal_ecology(self) -> bool {
        matches!(self, Self::EcologyV6) || self.uses_straits()
    }

    pub const fn uses_straits(self) -> bool {
        matches!(self, Self::EcologyV8 | Self::EcologyV10 | Self::EcologyV12)
    }

    pub const fn uses_toxin_respiration(self) -> bool {
        matches!(self, Self::EcologyV12)
    }

    pub(crate) fn reaction_catalog(self) -> vitagene_metabolism::ReactionCatalog {
        if self.uses_toxin_respiration() {
            vitagene_metabolism::ReactionCatalog::toxin_respiration()
        } else {
            vitagene_metabolism::ReactionCatalog::default_v1()
        }
    }

    pub const fn senses_obstacles(self) -> bool {
        matches!(self, Self::EcologyV10)
    }

    pub fn maintenance_at(self, base_raw: i32, age_ticks: u64) -> i64 {
        let wear = match self {
            Self::Legacy => 0,
            Self::Ecology
            | Self::EcologyV3
            | Self::EcologyV4
            | Self::EcologyV5
            | Self::EcologyV6
            | Self::EcologyV7
            | Self::EcologyV8
            | Self::EcologyV9
            | Self::EcologyV10
            | Self::EcologyV11
            | Self::EcologyV12 => age_ticks.saturating_sub(WEAR_START_TICKS) / WEAR_INTERVAL_TICKS,
        };
        i64::from(base_raw.max(0)).saturating_mul(1 + wear as i64)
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
    /// Physical territory, independent of the number of connected workers.
    pub territory_side: u8,
    pub ruleset: Ruleset,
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
    /// Abiotic environment settings (decomposition, static gas fields,
    /// toxin/temperature patches/cycles and temperature response).
    pub abiotic: AbioticConfig,
    /// Initial local organic fuel `F` per field cell (raw Q16.16 matter).
    pub initial_fuel_raw_per_cell: i64,
    /// Initial local detritus `D` per field cell (raw Q16.16 matter).
    pub initial_detritus_raw_per_cell: i64,
    /// Field chemistry diffusion/decay configuration.
    pub chemistry: ChemistryConfig,
    /// Configurable chemical signal species, diffusion/decay overrides and
    /// EMIT/RECEIVE channel/receptor routing.
    pub signaling: SignalingConfig,
    /// Bond-mediated neural-like transmission v1 configuration (VIT-114).
    /// Disabled by default; when disabled behavior, hashes and snapshots are
    /// byte-for-byte legacy-compatible.
    pub transmission: TransmissionConfig,
    /// Subsystem cadence configuration.
    pub cadence: CadenceConfig,
    /// Cell lifecycle, physical costs, and initial cell state.
    pub cell: CellConfig,
    /// Functional cell-wall/envelope mechanics (VIT-87, ADR-0013). Neutral
    /// defaults preserve legacy genomes without a `PHN1` cassette exactly.
    pub phenotype: PhenotypeMechanicsConfig,
    /// Metabolism capacities and reaction rules.
    pub metabolism: MetabolismConfig,
    /// GeneVM configuration (costs, per-tick budget, trace capacity).
    pub vm: VmConfig,
    /// Physics tuning (also embedded into morphogenesis placement).
    pub physics: PhysicsConfig,
    /// Morphogenesis configuration (embedding `physics` is derived from
    /// [`SimConfig::physics`] at resolution time; keeping a separate copy here
    /// lets callers override morphogenesis-specific limits).
    pub morphogenesis: MorphogenesisConfig,
    /// Physical cell mechanics costs and limits (move/rotate/thrust, bonds,
    /// transfer, signaling, HGT).
    pub mechanics: MechanicsConfig,
    /// Base attack/defense primitives and toxin dose-response parameters.
    pub combat: CombatConfig,
    /// Offspring genome mutation configuration.
    pub offspring: OffspringConfig,
    /// Additive conjugation/crossover configuration (VIT-112). Disabled by
    /// default; when default it is omitted from hashes and snapshots.
    pub conjugation: ConjugationConfig,
    /// Additive epigenome inheritance / differentiation / oriented division
    /// configuration (VIT-110). Legacy default keeps hashes and bytes
    /// unchanged.
    pub differentiation: DifferentiationConfig,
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
            territory_side: 1,
            ruleset: Ruleset::Ecology,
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
            abiotic: AbioticConfig::default(),
            initial_fuel_raw_per_cell: 0,
            initial_detritus_raw_per_cell: 0,
            chemistry,
            signaling: SignalingConfig::default(),
            transmission: TransmissionConfig::default(),
            cadence: CadenceConfig::default(),
            cell: CellConfig::default(),
            phenotype: PhenotypeMechanicsConfig::default(),
            metabolism: MetabolismConfig::default(),
            vm,
            physics: PhysicsConfig::default(),
            morphogenesis: MorphogenesisConfig::default(),
            mechanics: MechanicsConfig::default(),
            combat: CombatConfig::default(),
            offspring: OffspringConfig::default(),
            conjugation: ConjugationConfig::default(),
            differentiation: DifferentiationConfig::default(),
            metrics_max_rows: Some(4_096),
        }
    }
}

/// Desktop "living world" preset dimensions (256x256 field cells).
pub const DESKTOP_LIVING_WORLD_CELLS: u32 = 256;
/// Desktop living preset initial founder count.
pub const DESKTOP_LIVING_INITIAL_CELLS: u32 = 64;
/// Desktop living preset population cap (keeps the live UI responsive).
pub const DESKTOP_LIVING_MAX_CELLS: u32 = 1024;
/// Desktop living preset mutation probability per division (2% = 20,000 ppm).
pub const DESKTOP_LIVING_MUTATION_RATE_PPM: u32 = 20_000;

/// Mixed founder ecosystem. Mirrored by `assets/scenarios/desktop_living.json`.
pub fn desktop_living_config() -> SimConfig {
    let mut config = SimConfig {
        seed: 42,
        initial_cells: DESKTOP_LIVING_INITIAL_CELLS,
        max_cells: DESKTOP_LIVING_MAX_CELLS,
        light_cycle: Some(LightCycle {
            period_ticks: 600,
            on_ticks: 480,
            on_level_raw: LIGHT_FULL_RAW,
            off_level_raw: 0,
        }),
        offspring: OffspringConfig::with_mutation(DESKTOP_LIVING_MUTATION_RATE_PPM),
        ..SimConfig::default()
    };
    config.world = WorldConfig::new(
        DESKTOP_LIVING_WORLD_CELLS,
        DESKTOP_LIVING_WORLD_CELLS,
        Fx::ONE,
    )
    .with_chunk_size(16);
    config
}

/// True when all additive surface-identity/compatibility settings equal their
/// legacy defaults. Such worlds omit the surface snapshot/hash extension so
/// existing canonical bytes and hashes stay unchanged.
pub(crate) fn surface_config_is_default(config: &SimConfig) -> bool {
    let mech = &config.mechanics;
    let combat = &config.combat;
    mech.surface_sensor_radius == Fx::from_raw(DEFAULT_SURFACE_SENSOR_RADIUS_RAW)
        && !mech.surface_compatibility_enabled
        && mech.attach_min_surface_similarity_raw == DEFAULT_SURFACE_MIN_SIMILARITY_RAW
        && mech.exchange_min_surface_similarity_raw == DEFAULT_SURFACE_MIN_SIMILARITY_RAW
        && combat.puncture_min_surface_similarity_raw == DEFAULT_SURFACE_MIN_SIMILARITY_RAW
        && combat.digest_min_surface_similarity_raw == DEFAULT_SURFACE_MIN_SIMILARITY_RAW
}
/// True when the additive kin-recognition threshold equals its legacy default.
/// Default worlds omit the `0x4b` hash/extended config bytes.
pub(crate) fn kin_threshold_is_default(config: &SimConfig) -> bool {
    config.mechanics.kin_relatedness_threshold_q16 == DEFAULT_KIN_RELATEDNESS_THRESHOLD_Q16
}

/// True when the additive `KIN1` mutation probability equals its default
/// (`5000` ppm). Default worlds omit the `0x59` hash/config bytes.
pub(crate) fn kin_mutation_probability_is_default(config: &SimConfig) -> bool {
    config.offspring.kin_mutation_probability_ppm
        == vitagene_evolution::DEFAULT_KIN_MUTATION_PROBABILITY_PPM
}

/// True when both additive kin-recognition settings equal their legacy
/// defaults. Default worlds omit the snapshot world-config extension v11 so
/// canonical bytes and hashes stay unchanged.
pub(crate) fn kin_config_is_default(config: &SimConfig) -> bool {
    kin_threshold_is_default(config) && kin_mutation_probability_is_default(config)
}
impl SimConfig {
    /// Selects the scenario profile. Low-level callers may still compare
    /// solver versions independently with the same biological rules.
    pub fn set_ruleset_profile(&mut self, ruleset: Ruleset) {
        if ruleset.uses_living_membrane() {
            self.physics.max_radius = Fx::ONE;
            self.cell.replication_reserve_biomass_raw = TISSUE_BUD_B_RAW;
            self.cell.replication_reserve_membrane_raw = TISSUE_BUD_M_RAW;
        } else if self.ruleset.uses_living_membrane() {
            let cell = vitagene_cell::CellConfig::default();
            self.physics.max_radius = vitagene_physics::PhysicsConfig::default().max_radius;
            self.cell.replication_reserve_biomass_raw = cell.replication_reserve_biomass_raw;
            self.cell.replication_reserve_membrane_raw = cell.replication_reserve_membrane_raw;
        }
        self.ruleset = ruleset;
        self.physics.solver_version = if ruleset.uses_v3_mechanics() {
            vitagene_physics::PHYSICS_SOLVER_VERSION_V2
        } else {
            vitagene_physics::PHYSICS_SOLVER_VERSION
        };
        self.morphogenesis.physics = self.physics;
    }

    /// Returns the effective morphogenesis configuration with its embedded
    /// physics copy synchronized from [`SimConfig::physics`].
    pub const fn morphogenesis_config(&self) -> MorphogenesisConfig {
        let mut config = self.morphogenesis;
        config.physics = self.physics;
        config
    }

    /// Validates all embedded configurations and cross-field invariants.
    pub fn validate(&self) -> Result<(), SimConfigError> {
        self.world.validate()?;
        if !matches!(self.territory_side, 1 | 3 | 5 | 7)
            || !self
                .world
                .width_cells
                .is_multiple_of(u32::from(self.territory_side))
            || !self
                .world
                .height_cells
                .is_multiple_of(u32::from(self.territory_side))
        {
            return Err(SimConfigError::InvalidTerritory);
        }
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
        self.signaling.validate()?;
        self.transmission.validate(&self.signaling)?;
        if self.ruleset.uses_toxin_respiration()
            && self.transmission.enabled
            && self.transmission.receive_slot == SHIELD_RECEPTOR
        {
            return Err(SimConfigError::InvalidCombat(
                "transmission slot conflicts with the shield receptor",
            ));
        }
        if (self.ruleset.uses_living_membrane() || self.ruleset.senses_obstacles())
            && self.transmission.enabled
            && (self.transmission.receive_slot == IMPACT_RECEPTOR
                || (self.ruleset.uses_wound_closure()
                    && self.transmission.receive_slot >= FREE_MEMBRANE_RECEPTOR)
                || (self.ruleset.uses_circulation()
                    && self.transmission.receive_slot == METABOLIC_BEAT_RECEPTOR))
        {
            return Err(SimConfigError::InvalidCombat(
                "transmission slot conflicts with a mechanical receptor",
            ));
        }
        if self.ruleset.uses_straits() && self.chemistry.advection_strength != Fx::ZERO {
            return Err(SimConfigError::InvalidMechanics(
                "straits use dedicated nutrient transport and require zero bulk advection",
            ));
        }
        self.chemistry
            .validate_with_flow_and_signaling(Fx::ZERO, &self.signaling)?;
        if self.chemistry.decay_rate(FieldChannel::Nutrients) > Fx::ZERO
            || self.chemistry.decay_rate(FieldChannel::Toxins) > Fx::ZERO
        {
            return Err(SimConfigError::MatterDecayUnsupported);
        }
        self.cadence.validate(&self.physics)?;
        self.physics.validate()?;
        self.morphogenesis_config().validate()?;
        self.mechanics.validate()?;
        self.combat.validate()?;
        if self.cell.initial_energy_raw < 0
            || self.cell.maintenance_cost_raw < 0
            || self.cell.replication_copy_base_cost_raw < 0
            || self.cell.replication_copy_cost_per_instruction_raw < 0
            || self.cell.repair_cost_per_unit_raw < 0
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
        self.phenotype
            .validate()
            .map_err(SimConfigError::InvalidPhenotypeConfig)?;
        self.offspring.validate()?;
        self.conjugation.validate()?;
        self.abiotic.validate()?;
        if self.ruleset.uses_gas_cycle() {
            if self.chemistry.decay_rate(FieldChannel::Oxygen) != Fx::ZERO
                || self.chemistry.decay_rate(FieldChannel::CarbonDioxide) != Fx::ZERO
            {
                return Err(SimConfigError::InvalidAbioticConfig(
                    "gas decay is not permitted in a closed gas cycle",
                ));
            }
        } else if self.abiotic.oxygen_patches.is_some()
            || self.abiotic.carbon_dioxide_patches.is_some()
        {
            return Err(SimConfigError::InvalidAbioticConfig(
                "gas patches require the gas cycle",
            ));
        }
        self.differentiation.validate()?;
        Ok(())
    }
}

/// True when all VIT-113 abiotic settings equal their neutral defaults.
pub(crate) fn abiotic_config_is_default(config: &SimConfig) -> bool {
    config.abiotic == AbioticConfig::default()
}

/// True when all VIT-112 conjugation settings equal their legacy defaults.
pub(crate) fn conjugation_config_is_default(config: &SimConfig) -> bool {
    config.conjugation.is_default()
}

/// True when all VIT-110 differentiation settings equal their legacy defaults.
pub(crate) fn differentiation_config_is_default(config: &SimConfig) -> bool {
    config.differentiation.is_default()
}

/// True when all VIT-87 phenotype/envelope mechanics settings equal their
/// neutral defaults.
pub(crate) fn phenotype_config_is_default(config: &SimConfig) -> bool {
    config.phenotype.is_default()
}

/// Configuration validation errors.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SimConfigError {
    #[error("territory size does not match world geometry")]
    InvalidTerritory,
    /// Invalid world configuration.
    #[error("invalid world config: {0}")]
    World(#[from] WorldConfigError),
    /// Invalid chemistry configuration.
    #[error("invalid chemistry config: {0}")]
    Chemistry(#[from] ChemistryError),
    /// Invalid signaling configuration.
    #[error("invalid signaling config: {0}")]
    Signaling(#[from] SignalingError),
    /// Invalid transmission configuration.
    #[error("invalid transmission config: {0}")]
    Transmission(#[from] TransmissionError),
    /// Invalid physics configuration.
    #[error("invalid physics config: {0}")]
    Physics(#[from] PhysicsConfigError),
    /// Invalid morphogenesis configuration.
    #[error("invalid morphogenesis config: {0}")]
    Morphogenesis(#[from] MorphogenesisConfigError),
    /// Invalid mechanics configuration.
    #[error("invalid mechanics config: {0}")]
    InvalidMechanics(&'static str),
    /// Invalid combat/defense configuration.
    #[error("invalid combat config: {0}")]
    InvalidCombat(&'static str),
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
    /// Invalid abiotic configuration.
    #[error("invalid abiotic config: {0}")]
    InvalidAbioticConfig(&'static str),
    /// Invalid temperature response configuration.
    #[error("invalid temperature config: {0}")]
    InvalidTemperatureConfig(&'static str),
    /// Toxin patch pattern requires count > 0, radius > 0 and non-negative
    /// inside/outside values.
    #[error("toxin patches require count > 0, radius > 0 and non-negative levels")]
    InvalidToxinPatchPattern,
    /// Temperature patch pattern requires count > 0 and radius > 0.
    #[error("temperature patches require count > 0 and radius > 0")]
    InvalidTemperaturePatchPattern,
    /// Temperature cycle requires period > 0 and high_ticks <= period.
    #[error("temperature cycle requires period > 0 and high_ticks <= period")]
    InvalidTemperatureCycle,
    /// Both temperature cycle and temperature patches were configured.
    #[error("temperature_cycle and temperature_patches are mutually exclusive")]
    ConflictingTemperaturePatterns,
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
    /// Invalid differentiation/oriented-division configuration.
    #[error("invalid differentiation config: {0}")]
    InvalidDifferentiationConfig(&'static str),
    /// Invalid functional phenotype/envelope mechanics configuration.
    #[error("invalid phenotype mechanics config: {0}")]
    InvalidPhenotypeConfig(&'static str),
}
