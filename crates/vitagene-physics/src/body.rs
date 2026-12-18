//! Authoritative cell body state for the physics solver.

use vitagene_core::{CellId, Fx, Vec2};

use crate::config::{PhysicsConfig, mass_for_components, radius_from_components};

/// Serializable sub-unit remainders for exact integer integration.
///
/// Values are numerators in `0..tick_hz` carried between ticks so that
/// dividing acceleration and velocity by the tick rate never silently loses
/// low-order bits (and never pre-rounds `1/tick_hz`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct PhysicsRemainders {
    /// Remainder numerator for X position integration (`0..tick_hz`).
    pub pos_x: u32,
    /// Remainder numerator for Y position integration (`0..tick_hz`).
    pub pos_y: u32,
    /// Remainder numerator for X acceleration kick (`0..tick_hz`).
    pub vel_x: u32,
    /// Remainder numerator for Y acceleration kick (`0..tick_hz`).
    pub vel_y: u32,
}

impl PhysicsRemainders {
    /// Zero remainders.
    pub const ZERO: Self = Self {
        pos_x: 0,
        pos_y: 0,
        vel_x: 0,
        vel_y: 0,
    };

    /// Resets all remainders to zero.
    pub fn clear(&mut self) {
        *self = Self::ZERO;
    }
}

/// Caller-supplied mechanical state of one cell.
///
/// `radius` and `mass` are explicit authoritative values. Use
/// [`PhysicsBody::from_components`] with [`mass_for_components`] and
/// [`radius_from_components`] when deriving them from `B/M/F/N/X` amounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicsBody {
    /// Stable cell identifier.
    pub id: CellId,
    /// Continuous world position (normalized by the solver after each step).
    pub pos: Vec2,
    /// Current velocity.
    pub vel: Vec2,
    /// Collision/bond geometry radius.
    pub radius: Fx,
    /// Effective inertial mass.
    pub mass: Fx,
    /// Dead bodies are not integrated and rupture their bonds with `Death`.
    pub alive: bool,
    /// Serializable division remainders for deterministic 60 Hz integration.
    pub remainders: PhysicsRemainders,
}

impl PhysicsBody {
    /// Creates a live body at rest with zero remainders.
    pub const fn new(id: CellId, pos: Vec2, radius: Fx, mass: Fx) -> Self {
        Self {
            id,
            pos,
            vel: Vec2::ZERO,
            radius,
            mass,
            alive: true,
            remainders: PhysicsRemainders::ZERO,
        }
    }

    /// Creates a live body with an initial velocity and zero remainders.
    pub const fn with_velocity(mut self, vel: Vec2) -> Self {
        self.vel = vel;
        self
    }

    /// Creates a live body from explicit `B/M/F/N/X` component amounts.
    ///
    /// Component amounts are in `q`; radius uses `B + M`, inertial mass uses
    /// all five components plus the configured minimum mass.
    #[allow(clippy::too_many_arguments)]
    pub fn from_components(
        id: CellId,
        pos: Vec2,
        biomass: Fx,
        membrane: Fx,
        food: Fx,
        nutrients: Fx,
        toxin: Fx,
        config: &PhysicsConfig,
    ) -> Self {
        let radius = radius_from_components(biomass, membrane, config);
        let mass = mass_for_components(biomass, membrane, food, nutrients, toxin, config);
        Self::new(id, pos, radius, mass)
    }
}
