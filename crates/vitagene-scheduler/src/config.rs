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

/// Validated configuration of physical cell mechanics owned by the scheduler.
///
/// All costs are raw Q16.16 energy (`1u = 256 raw`); distances, forces and
/// signal strengths are raw Q16.16 world units. Selector-based mechanics
/// (`ATTACH`/`DETACH`/`TRANSFER`/`EXCHANGE`) resolve their Q16.16 selector as
/// a non-negative integer rank (integer part) into the deterministic neighbor
/// list within `partner_search_radius`, ordered by `(distance_sq, CellId)`.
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
        Ok(())
    }
}

/// Simulation rules, independent of the ISA and snapshot format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Ruleset {
    Legacy = 1,
    Ecology = 2,
}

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
    pub fn maintenance_at(self, base_raw: i32, age_ticks: u64) -> i64 {
        let wear = match self {
            Self::Legacy => 0,
            Self::Ecology => age_ticks.saturating_sub(WEAR_START_TICKS) / WEAR_INTERVAL_TICKS,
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
            initial_fuel_raw_per_cell: 0,
            initial_detritus_raw_per_cell: 0,
            chemistry,
            signaling: SignalingConfig::default(),
            transmission: TransmissionConfig::default(),
            cadence: CadenceConfig::default(),
            cell: CellConfig::default(),
            metabolism: MetabolismConfig::default(),
            vm,
            physics: PhysicsConfig::default(),
            morphogenesis: MorphogenesisConfig::default(),
            mechanics: MechanicsConfig::default(),
            combat: CombatConfig::default(),
            offspring: OffspringConfig::default(),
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

/// Mixed founder ecosystem. Mirrored by `scenarios/desktop_living.json`.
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
impl SimConfig {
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
