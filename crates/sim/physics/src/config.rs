//! Physics tuning configuration and validated defaults.

use vitagene_core::{Fx, PHYSICS_TICK_HZ};

use crate::math::fx_sqrt;

/// Version of the physics configuration schema.
pub const PHYSICS_CONFIG_VERSION: u16 = 1;
/// Default solver. Keep earlier scenario and checkpoint trajectories intact.
pub const PHYSICS_SOLVER_VERSION: u16 = 1;
/// Complete periodic contact grid, sparse fallback and widened position sum.
pub const PHYSICS_SOLVER_VERSION_V2: u16 = 2;
/// Hard upper bound on bond slots per cell (slots `0..=5`).
pub const MAX_BOND_SLOTS: usize = 6;
/// Default maximum number of active bonds per cell.
pub const DEFAULT_MAX_BONDS_PER_CELL: u8 = 6;

/// One `u` of energy in Q16.16 energy units (`1u = 1/256 E = 256 raw`).
pub const ENERGY_U_RAW: i32 = 256;
/// Bond creation price per side: `8u` (ADR-0009 / research section 02.3).
pub const BOND_CREATION_ENERGY_PER_SIDE: Fx = Fx::from_raw(8 * ENERGY_U_RAW);
/// Bond upkeep price per side: `1u` every six base ticks (section 05.2).
pub const BOND_UPKEEP_ENERGY_PER_SIDE: Fx = Fx::from_raw(ENERGY_U_RAW);
/// Bond upkeep interval in base ticks.
pub const BOND_UPKEEP_INTERVAL_TICKS: u64 = 6;

/// Physics tuning parameters.
///
/// All lengths are in world units, masses in `q`, time in seconds, stiffness
/// in force/length, damping in force/velocity and drag in `1/s`. Energy costs
/// are Q16.16 values in `E` units (so `8u` is [`BOND_CREATION_ENERGY_PER_SIDE`]).
///
/// The caller owns the authoritative body state (`PhysicsBody`): positions,
/// velocities, radii and masses are supplied explicitly; the solver does not
/// guess `B`, `M`, `F`, `N`, `X`. Use [`mass_for_components`] and
/// [`radius_from_components`] to derive them from explicit component amounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicsConfig {
    /// Configuration schema version (must equal [`PHYSICS_CONFIG_VERSION`]).
    pub version: u16,
    /// Solver model version ([`PHYSICS_SOLVER_VERSION`] or [`PHYSICS_SOLVER_VERSION_V2`]).
    pub solver_version: u16,
    /// Base integration frequency in Hz (default 60).
    pub tick_hz: u32,
    /// Reference cell radius (default 1.0; documentation/helper scale).
    pub base_radius: Fx,
    /// Reference structural mass (default 12 q).
    pub base_structural_mass: Fx,
    /// Minimum cell radius (default 0.5).
    pub min_radius: Fx,
    /// Maximum cell radius (default 1.5).
    pub max_radius: Fx,
    /// Minimum effective inertial mass (default 0.5 q).
    pub min_mass: Fx,
    /// Divisor for mass/radius structural formulas (default 12).
    pub structural_mass_divisor: Fx,
    /// Contact stiffness `k_c` (force/length, default 120).
    pub contact_stiffness: Fx,
    /// Contact damping `c_c` (force/velocity, default 12).
    pub contact_damping: Fx,
    /// Default bond stiffness `k_b` (force/length, default 24).
    pub bond_stiffness: Fx,
    /// Default bond damping `c_b` (force/velocity, default 4).
    pub bond_damping: Fx,
    /// Medium drag coefficient `gamma` (1/s, default 2).
    pub drag: Fx,
    /// Maximum speed magnitude (default 8).
    pub max_speed: Fx,
    /// Maximum acceleration magnitude (default 32).
    pub max_acceleration: Fx,
    /// Maximum bonds per cell (`1..=6`, default 6).
    pub max_bonds_per_cell: u8,
    /// Neighbor search radius in world units (default 4; must be at least
    /// twice `max_radius`).
    pub neighbor_search_radius: Fx,
    /// Sustained overstrain ratio relative to rest length (default 1.5).
    pub bond_overstrain_ratio: Fx,
    /// Consecutive ticks above `bond_overstrain_ratio` before rupture (default 3).
    pub bond_overstrain_ticks: u32,
    /// Immediate rupture ratio relative to rest length (default 2.0).
    pub bond_rupture_ratio: Fx,
}

impl Default for PhysicsConfig {
    fn default() -> Self {
        Self {
            version: PHYSICS_CONFIG_VERSION,
            solver_version: PHYSICS_SOLVER_VERSION,
            tick_hz: PHYSICS_TICK_HZ,
            base_radius: Fx::ONE,
            base_structural_mass: Fx::from_int(12),
            min_radius: Fx::from_ratio(1, 2),
            max_radius: Fx::from_ratio(3, 2),
            min_mass: Fx::from_ratio(1, 2),
            structural_mass_divisor: Fx::from_int(12),
            contact_stiffness: Fx::from_int(120),
            contact_damping: Fx::from_int(12),
            bond_stiffness: Fx::from_int(24),
            bond_damping: Fx::from_int(4),
            drag: Fx::from_int(2),
            max_speed: Fx::from_int(8),
            max_acceleration: Fx::from_int(32),
            max_bonds_per_cell: DEFAULT_MAX_BONDS_PER_CELL,
            neighbor_search_radius: Fx::from_int(4),
            bond_overstrain_ratio: Fx::from_ratio(3, 2),
            bond_overstrain_ticks: 3,
            bond_rupture_ratio: Fx::from_int(2),
        }
    }
}

impl PhysicsConfig {
    /// Validates versions, numeric ranges, and cross-field invariants.
    pub fn validate(&self) -> Result<(), PhysicsConfigError> {
        if self.version != PHYSICS_CONFIG_VERSION {
            return Err(PhysicsConfigError::UnsupportedVersion(self.version));
        }
        if !matches!(
            self.solver_version,
            PHYSICS_SOLVER_VERSION | PHYSICS_SOLVER_VERSION_V2
        ) {
            return Err(PhysicsConfigError::UnsupportedSolverVersion(
                self.solver_version,
            ));
        }
        if self.tick_hz == 0 || self.tick_hz > 10_000 {
            return Err(PhysicsConfigError::InvalidTickRate(self.tick_hz));
        }
        if self.base_radius <= Fx::ZERO {
            return Err(PhysicsConfigError::InvalidBaseRadius);
        }
        if self.min_radius <= Fx::ZERO || self.max_radius < self.min_radius {
            return Err(PhysicsConfigError::InvalidRadiusRange);
        }
        if self.base_structural_mass <= Fx::ZERO || self.structural_mass_divisor <= Fx::ZERO {
            return Err(PhysicsConfigError::InvalidStructuralMass);
        }
        if self.min_mass <= Fx::ZERO {
            return Err(PhysicsConfigError::InvalidMinMass);
        }
        if self.contact_stiffness < Fx::ZERO
            || self.contact_damping < Fx::ZERO
            || self.bond_stiffness < Fx::ZERO
            || self.bond_damping < Fx::ZERO
            || self.drag < Fx::ZERO
        {
            return Err(PhysicsConfigError::NegativeTuning);
        }
        if self.max_speed <= Fx::ZERO {
            return Err(PhysicsConfigError::InvalidMaxSpeed);
        }
        if self.max_acceleration <= Fx::ZERO {
            return Err(PhysicsConfigError::InvalidMaxAcceleration);
        }
        if self.max_bonds_per_cell == 0 || self.max_bonds_per_cell as usize > MAX_BOND_SLOTS {
            return Err(PhysicsConfigError::InvalidMaxBonds(self.max_bonds_per_cell));
        }
        let min_search = self.max_radius.saturating_add(self.max_radius);
        if self.neighbor_search_radius < min_search || self.neighbor_search_radius <= Fx::ZERO {
            return Err(PhysicsConfigError::InvalidNeighborSearchRadius);
        }
        if self.bond_overstrain_ratio < Fx::ONE
            || self.bond_rupture_ratio < self.bond_overstrain_ratio
        {
            return Err(PhysicsConfigError::InvalidStrainThresholds);
        }
        if self.bond_overstrain_ticks == 0 {
            return Err(PhysicsConfigError::InvalidOverstrainTicks);
        }
        Ok(())
    }

    /// Returns a validated copy of the configuration.
    pub fn validated(&self) -> Result<Self, PhysicsConfigError> {
        self.validate()?;
        Ok(*self)
    }
}

/// Errors from [`PhysicsConfig::validate`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PhysicsConfigError {
    #[error("unsupported physics config version {0}")]
    UnsupportedVersion(u16),
    #[error("unsupported physics solver version {0}")]
    UnsupportedSolverVersion(u16),
    #[error("invalid physics tick rate {0} Hz")]
    InvalidTickRate(u32),
    #[error("base radius must be positive")]
    InvalidBaseRadius,
    #[error("radius bounds must satisfy 0 < min_radius <= max_radius")]
    InvalidRadiusRange,
    #[error("structural mass and divisor must be positive")]
    InvalidStructuralMass,
    #[error("minimum mass must be positive")]
    InvalidMinMass,
    #[error("force/damping/drag coefficients must be non-negative")]
    NegativeTuning,
    #[error("maximum speed must be positive")]
    InvalidMaxSpeed,
    #[error("maximum acceleration must be positive")]
    InvalidMaxAcceleration,
    #[error("maximum bonds per cell {0} is outside 1..=6")]
    InvalidMaxBonds(u8),
    #[error("neighbor search radius must be at least twice max_radius")]
    InvalidNeighborSearchRadius,
    #[error("strain thresholds must satisfy 1 <= overstrain <= rupture")]
    InvalidStrainThresholds,
    #[error("overstrain tick count must be non-zero")]
    InvalidOverstrainTicks,
}

/// Effective inertial mass from explicit cell component amounts:
/// `max(min_mass, (B + M + F + N + X) / divisor)`.
///
/// Component amounts are in `q`; negative inputs are treated as zero.
/// `B` = structural biomass, `M` = membrane, `F` = organic food,
/// `N` = nutrients, `X` = toxin.
pub fn mass_for_components(
    biomass: Fx,
    membrane: Fx,
    food: Fx,
    nutrients: Fx,
    toxin: Fx,
    config: &PhysicsConfig,
) -> Fx {
    let sum = biomass
        .max(Fx::ZERO)
        .saturating_add(membrane.max(Fx::ZERO))
        .saturating_add(food.max(Fx::ZERO))
        .saturating_add(nutrients.max(Fx::ZERO))
        .saturating_add(toxin.max(Fx::ZERO));
    let divisor = config.structural_mass_divisor;
    sum.saturating_div(divisor).max(config.min_mass)
}

/// Cell radius from structural components `B` (biomass) and `M` (membrane):
/// `clamp(sqrt((B + M) / divisor), min_radius, max_radius)`.
///
/// Food, nutrients and toxin affect inertial mass but not geometry.
pub fn radius_from_components(biomass: Fx, membrane: Fx, config: &PhysicsConfig) -> Fx {
    let structural = biomass.max(Fx::ZERO).saturating_add(membrane.max(Fx::ZERO));
    radius_from_structural_mass(structural, config)
}

/// Convenience helper deriving radius from `B + M` structural mass.
pub fn radius_from_structural_mass(structural_mass: Fx, config: &PhysicsConfig) -> Fx {
    let divisor = config.structural_mass_divisor;
    let scaled = structural_mass.max(Fx::ZERO).saturating_div(divisor);
    fx_sqrt(scaled).clamp(config.min_radius, config.max_radius)
}

/// Convenience helper deriving radius by treating total mass as structural.
/// Prefer [`radius_from_components`] when `B` and `M` are known separately.
pub fn radius_from_mass(mass: Fx, config: &PhysicsConfig) -> Fx {
    radius_from_structural_mass(mass, config)
}
