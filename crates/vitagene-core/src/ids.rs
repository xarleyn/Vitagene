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
    /// tick, and otherwise the schedule is the exact rational phase
    /// `(tick * rate_hz) % base_hz == 0`, which matches integer subdivision for
    /// the default rates (60/30/20/10/1 Hz).
    pub const fn is_due(self, rate_hz: u32, base_hz: u32) -> bool {
        if self.0 == 0 || rate_hz == 0 || base_hz == 0 {
            return false;
        }
        if rate_hz >= base_hz {
            return true;
        }
        let base = base_hz as u128;
        let rate = rate_hz as u128;
        ((self.0 as u128 % base) * rate).is_multiple_of(base)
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
mod tests {
    use super::*;

    #[test]
    fn tick_default_is_zero_and_ordering_is_numeric() {
        assert_eq!(Tick::default(), Tick(0));
        assert_eq!(Tick::ZERO, Tick::new(0));
        assert!(Tick(1) > Tick(0));
        assert!(Tick(10) < Tick::new(11));
    }

    #[test]
    fn tick_helpers() {
        assert_eq!(Tick(u64::MAX).wrapping_next(), Tick(0));
        assert_eq!(Tick(u64::MAX).checked_next(), None);
        assert_eq!(Tick(5).checked_next(), Some(Tick(6)));
        assert_eq!(Tick(u64::MAX).saturating_next(), Tick(u64::MAX));
        assert!(Tick(0).is_multiple_of(3));
        assert!(!Tick(1).is_multiple_of(3));
        assert!(!Tick(1).is_multiple_of(0));
    }

    #[test]
    fn tick_schedule_matches_default_frequencies() {
        // Tick 0 is the fully materialized initial state: nothing is due.
        for (rate, base) in [
            (0, 60),
            (1, 60),
            (10, 60),
            (20, 60),
            (30, 60),
            (60, 60),
            (120, 60),
            (0, 0),
        ] {
            assert!(
                !Tick(0).is_due(rate, base),
                "tick 0 must not be due for {rate}/{base} Hz"
            );
        }

        // 20 Hz environment runs every 3rd 60 Hz tick starting at tick 3.
        for t in 1..120u64 {
            assert_eq!(Tick(t).is_due(20, 60), t % 3 == 0);
            assert_eq!(Tick(t).is_due(30, 60), t % 2 == 0);
            assert!(Tick(t).is_due(60, 60));
            assert_eq!(Tick(t).is_due(10, 60), t % 6 == 0);
            assert_eq!(Tick(t).is_due(1, 60), t % 60 == 0);
            assert!(!Tick(t).is_due(0, 60));
        }
        assert!(Tick(1).is_due(120, 60));
        assert!(Tick(1).is_due(60, 60));
        assert!(!Tick(1).is_due(30, 60));
        assert!(Tick(2).is_due(30, 60));
        assert!(Tick(3).is_due(20, 60));
        assert!(!Tick(2).is_due(20, 60));
    }

    #[test]
    fn ids_are_ordered_and_distinct_types() {
        assert!(CellId(1) < CellId(2));
        assert_eq!(CellId::new(7).raw(), 7);
        assert_eq!(GenomeId(3).to_string(), "3");
        assert_eq!(OrganismId(4).to_string(), "4");
        assert_eq!(BondId(5).to_string(), "5");
        assert_eq!(ChunkPos::new(-1, 2).to_string(), "(-1, 2)");
        assert_eq!(ChunkPos::default(), ChunkPos { x: 0, y: 0 });
    }
}
