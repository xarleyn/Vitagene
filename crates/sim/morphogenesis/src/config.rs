//! Morphogenesis configuration and validation.

use vitagene_core::Fx;
use vitagene_physics::{
    BOND_CREATION_ENERGY_PER_SIDE, BOND_UPKEEP_ENERGY_PER_SIDE, BOND_UPKEEP_INTERVAL_TICKS,
    PhysicsConfig, PhysicsConfigError,
};

/// Version of the morphogenesis configuration schema.
pub const MORPHOGENESIS_CONFIG_VERSION: u16 = 1;
/// Default attach distance limit as a multiple of `r_a + r_b`.
pub const DEFAULT_ATTACH_MAX_DISTANCE_FACTOR: Fx = Fx::from_raw(78_643); // ~1.2
/// Default mutual ATTACH intent window in base ticks.
pub const DEFAULT_ATTACH_INTENT_WINDOW_TICKS: u64 = 2;
/// Default division separation gap beyond `r_parent + r_daughter` (0.05).
pub const DEFAULT_DIVISION_SPAWN_GAP: Fx = Fx::from_raw(3_277); // ~0.05

/// Morphogenesis tuning and action costs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MorphogenesisConfig {
    /// Configuration schema version (must equal [`MORPHOGENESIS_CONFIG_VERSION`]).
    pub version: u16,
    /// Physics tuning embedded so bond mechanics and slot limits have one
    /// source of truth.
    pub physics: PhysicsConfig,
    /// Maximum attach distance as a factor of `r_a + r_b` (default 1.2).
    pub attach_max_distance_factor: Fx,
    /// Maximum distance between two reciprocal ATTACH request ticks, and the
    /// age at which an intent expires relative to the resolution tick (base
    /// ticks; default 2).
    pub attach_intent_window_ticks: u64,
    /// Energy charged to each side when a bond is formed (default 8u).
    pub bond_creation_energy_per_side: Fx,
    /// Matter charged to each side when a bond is formed (default 0).
    pub bond_creation_matter_per_side: Fx,
    /// Energy charged to each side per upkeep period (default 1u).
    pub bond_upkeep_energy_per_side: Fx,
    /// Bond upkeep period in base ticks (default 6).
    pub bond_upkeep_interval_ticks: u64,
    /// Gap beyond `r_parent_after + r_daughter` for division spawn (default 0.05).
    pub division_spawn_gap: Fx,
}

impl Default for MorphogenesisConfig {
    fn default() -> Self {
        Self {
            version: MORPHOGENESIS_CONFIG_VERSION,
            physics: PhysicsConfig::default(),
            attach_max_distance_factor: DEFAULT_ATTACH_MAX_DISTANCE_FACTOR,
            attach_intent_window_ticks: DEFAULT_ATTACH_INTENT_WINDOW_TICKS,
            bond_creation_energy_per_side: BOND_CREATION_ENERGY_PER_SIDE,
            bond_creation_matter_per_side: Fx::ZERO,
            bond_upkeep_energy_per_side: BOND_UPKEEP_ENERGY_PER_SIDE,
            bond_upkeep_interval_ticks: BOND_UPKEEP_INTERVAL_TICKS,
            division_spawn_gap: DEFAULT_DIVISION_SPAWN_GAP,
        }
    }
}

impl MorphogenesisConfig {
    /// Validates versions, embedded physics config, thresholds and costs.
    pub fn validate(&self) -> Result<(), MorphogenesisConfigError> {
        if self.version != MORPHOGENESIS_CONFIG_VERSION {
            return Err(MorphogenesisConfigError::UnsupportedVersion(self.version));
        }
        self.physics
            .validate()
            .map_err(MorphogenesisConfigError::InvalidPhysics)?;
        if self.attach_max_distance_factor <= Fx::ZERO {
            return Err(MorphogenesisConfigError::InvalidAttachDistanceFactor);
        }
        if self.attach_intent_window_ticks == 0 {
            return Err(MorphogenesisConfigError::InvalidAttachWindow);
        }
        if self.bond_creation_energy_per_side < Fx::ZERO
            || self.bond_creation_matter_per_side < Fx::ZERO
            || self.bond_upkeep_energy_per_side < Fx::ZERO
        {
            return Err(MorphogenesisConfigError::NegativeCost);
        }
        if self.bond_upkeep_interval_ticks == 0 {
            return Err(MorphogenesisConfigError::InvalidUpkeepInterval);
        }
        if self.division_spawn_gap < Fx::ZERO {
            return Err(MorphogenesisConfigError::NegativeSpawnGap);
        }
        Ok(())
    }

    /// Returns a validated copy of the configuration.
    pub fn validated(&self) -> Result<Self, MorphogenesisConfigError> {
        self.validate()?;
        Ok(*self)
    }
}

/// Errors from [`MorphogenesisConfig::validate`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MorphogenesisConfigError {
    #[error("unsupported morphogenesis config version {0}")]
    UnsupportedVersion(u16),
    #[error(transparent)]
    InvalidPhysics(PhysicsConfigError),
    #[error("attach max distance factor must be positive")]
    InvalidAttachDistanceFactor,
    #[error("attach intent window must be at least one tick")]
    InvalidAttachWindow,
    #[error("morphogenesis costs must be non-negative")]
    NegativeCost,
    #[error("bond upkeep interval must be non-zero")]
    InvalidUpkeepInterval,
    #[error("division spawn gap must be non-negative")]
    NegativeSpawnGap,
}
