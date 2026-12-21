//! Stable identifiers, ticks, and chunk coordinates used across the simulation.

use std::fmt;

macro_rules! define_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub u64);

        impl $name {
            /// Creates an identifier from its raw value.
            pub const fn new(raw: u64) -> Self {
                Self(raw)
            }

            /// Returns the raw numeric value.
            pub const fn raw(self) -> u64 {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

define_id!(
    /// Stable identifier of a cell.
    CellId
);
define_id!(
    /// Stable handle of an interned genome.
    GenomeId
);
define_id!(
    /// Stable identifier of an organism (a computed connected component, not an entity).
    OrganismId
);
define_id!(
    /// Stable identifier of a bond (edge) between two cells.
    BondId
);

/// Monotonic simulation tick counter (base tick is 60 Hz).
///
/// `Tick::default()` is tick zero and remains the canonical initial value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tick(pub u64);

impl Tick {
    /// Tick zero.
    pub const ZERO: Tick = Tick(0);

    /// Creates a tick from its raw counter value.
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Returns the raw counter value.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Advances by one tick, wrapping at `u64::MAX`.
    pub const fn wrapping_next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }

    /// Advances by one tick, returning `None` on overflow.
    pub const fn checked_next(self) -> Option<Self> {
        match self.0.checked_add(1) {
            Some(next) => Some(Self(next)),
            None => None,
        }
    }

    /// Advances by one tick, saturating at `u64::MAX`.
    pub const fn saturating_next(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    /// Returns `true` if this tick is on the schedule of a subsystem running at
    /// `rate_hz` when the base simulation runs at `base_hz`.
    ///
    /// Tick `0` is the fully materialized initial state and never runs any
    /// subsystem; the first processed tick is `1`. For ticks `>= 1`, a rate of
    /// zero never runs, a rate greater than or equal to `base_hz` runs on every
    /// tick, and otherwise a phase is due when `floor(tick * rate_hz / base_hz)`
    /// increases. This gives exactly `rate_hz` steps per second, even for rates
    /// that do not divide the base, without storing a fractional clock.
    pub const fn is_due(self, rate_hz: u32, base_hz: u32) -> bool {
        if self.0 == 0 || rate_hz == 0 || base_hz == 0 {
            return false;
        }
        if rate_hz >= base_hz {
            return true;
        }
        let base = base_hz as u128;
        let rate = rate_hz as u128;
        (self.0 as u128 * rate) % base < rate
    }

    /// Returns `true` if the tick counter is a multiple of `interval`.
    ///
    /// An interval of zero returns `false`.
    pub const fn is_multiple_of(self, interval: u64) -> bool {
        interval != 0 && self.0.is_multiple_of(interval)
    }
}

impl fmt::Display for Tick {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Coordinates of a chunk in the world chunk grid (inclusive origin, axis-aligned).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChunkPos {
    pub x: i32,
    pub y: i32,
}

impl ChunkPos {
    /// Creates chunk coordinates.
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

impl fmt::Display for ChunkPos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({}, {})", self.x, self.y)
    }
}

#[cfg(test)]
#[path = "../tests/unit/ids.rs"]
mod tests;
