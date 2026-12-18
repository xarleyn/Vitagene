//! Deterministic fixed-point 2D vector type.

use std::ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Neg, Sub, SubAssign};

use crate::Fx;

/// Two-dimensional vector with fixed-point components.
///
/// All operations use saturating [`Fx`] arithmetic and never touch floating
/// point or trigonometric functions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Vec2 {
    pub x: Fx,
    pub y: Fx,
}

impl Vec2 {
    /// The zero vector.
    pub const ZERO: Vec2 = Vec2 {
        x: Fx::ZERO,
        y: Fx::ZERO,
    };

    /// Creates a vector from fixed-point components.
    pub const fn new(x: Fx, y: Fx) -> Self {
        Self { x, y }
    }

    /// Creates a vector from integer components.
    pub const fn from_ints(x: i32, y: i32) -> Self {
        Self {
            x: Fx::from_int(x),
            y: Fx::from_int(y),
        }
    }

    /// Creates a vector with both components set to `value`.
    pub const fn splat(value: Fx) -> Self {
        Self { x: value, y: value }
    }

    /// Component-wise saturating addition.
    pub const fn saturating_add(self, rhs: Vec2) -> Vec2 {
        Vec2 {
            x: self.x.saturating_add(rhs.x),
            y: self.y.saturating_add(rhs.y),
        }
    }

    /// Component-wise saturating subtraction.
    pub const fn saturating_sub(self, rhs: Vec2) -> Vec2 {
        Vec2 {
            x: self.x.saturating_sub(rhs.x),
            y: self.y.saturating_sub(rhs.y),
        }
    }

    /// Scales both components by a fixed-point scalar.
    pub const fn scale(self, scalar: Fx) -> Vec2 {
        Vec2 {
            x: self.x.saturating_mul(scalar),
            y: self.y.saturating_mul(scalar),
        }
    }

    /// Dot product (saturating).
    pub const fn dot(self, rhs: Vec2) -> Fx {
        self.x
            .saturating_mul(rhs.x)
            .saturating_add(self.y.saturating_mul(rhs.y))
    }

    /// Squared Euclidean length (saturating). No square root is performed.
    pub const fn len_sq(self) -> Fx {
        self.dot(self)
    }

    /// Squared Euclidean distance between two points (saturating).
    pub const fn distance_sq(self, rhs: Vec2) -> Fx {
        self.saturating_sub(rhs).len_sq()
    }

    /// Component-wise minimum.
    pub const fn min(self, rhs: Vec2) -> Vec2 {
        Vec2 {
            x: self.x.min(rhs.x),
            y: self.y.min(rhs.y),
        }
    }

    /// Component-wise maximum.
    pub const fn max(self, rhs: Vec2) -> Vec2 {
        Vec2 {
            x: self.x.max(rhs.x),
            y: self.y.max(rhs.y),
        }
    }

    /// Component-wise absolute value (saturating).
    pub const fn abs(self) -> Vec2 {
        Vec2 {
            x: self.x.saturating_abs(),
            y: self.y.saturating_abs(),
        }
    }

    /// Returns `true` if both components are zero.
    pub const fn is_zero(self) -> bool {
        self.x.is_zero() && self.y.is_zero()
    }

    /// Component-wise linear interpolation.
    pub const fn lerp(a: Vec2, b: Vec2, t: Fx) -> Vec2 {
        Vec2 {
            x: Fx::lerp(a.x, b.x, t),
            y: Fx::lerp(a.y, b.y, t),
        }
    }
}

impl Add for Vec2 {
    type Output = Vec2;

    fn add(self, rhs: Vec2) -> Vec2 {
        self.saturating_add(rhs)
    }
}

impl Sub for Vec2 {
    type Output = Vec2;

    fn sub(self, rhs: Vec2) -> Vec2 {
        self.saturating_sub(rhs)
    }
}

impl Mul<Fx> for Vec2 {
    type Output = Vec2;

    fn mul(self, rhs: Fx) -> Vec2 {
        self.scale(rhs)
    }
}

impl Div<Fx> for Vec2 {
    type Output = Vec2;

    fn div(self, rhs: Fx) -> Vec2 {
        Vec2 {
            x: self.x.saturating_div(rhs),
            y: self.y.saturating_div(rhs),
        }
    }
}

impl Neg for Vec2 {
    type Output = Vec2;

    fn neg(self) -> Vec2 {
        Vec2 {
            x: self.x.saturating_neg(),
            y: self.y.saturating_neg(),
        }
    }
}

impl AddAssign for Vec2 {
    fn add_assign(&mut self, rhs: Vec2) {
        *self = self.saturating_add(rhs);
    }
}

impl SubAssign for Vec2 {
    fn sub_assign(&mut self, rhs: Vec2) {
        *self = self.saturating_sub(rhs);
    }
}

impl MulAssign<Fx> for Vec2 {
    fn mul_assign(&mut self, rhs: Fx) {
        *self = self.scale(rhs);
    }
}

impl DivAssign<Fx> for Vec2 {
    fn div_assign(&mut self, rhs: Fx) {
        *self = *self / rhs;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn basic_vector_algebra() {
        let a = Vec2::from_ints(3, 4);
        assert_eq!(a.len_sq(), Fx::from_int(25));
        assert_eq!(a.dot(Vec2::from_ints(1, 0)), Fx::from_int(3));
        assert_eq!(a + Vec2::from_ints(1, 1), Vec2::from_ints(4, 5));
        assert_eq!(a - Vec2::from_ints(1, 1), Vec2::from_ints(2, 3));
        assert_eq!(a * Fx::from_int(2), Vec2::from_ints(6, 8));
        assert_eq!(
            a.scale(Fx::HALF),
            Vec2::new(Fx::from_raw(98304), Fx::from_int(2))
        );
        assert_eq!(Vec2::from_ints(1, 2).dot(Vec2::from_ints(2, -1)), Fx::ZERO);
        assert_eq!(-a, Vec2::from_ints(-3, -4));
        assert_eq!(a.abs(), a);
        assert!(Vec2::ZERO.is_zero());
        assert_eq!(Vec2::splat(Fx::ONE), Vec2::from_ints(1, 1));
        assert_eq!(
            Vec2::lerp(Vec2::from_ints(0, 0), Vec2::from_ints(2, 4), Fx::HALF),
            Vec2::from_ints(1, 2)
        );
        assert_eq!(
            Vec2::from_ints(-1, 5).min(Vec2::from_ints(3, 2)),
            Vec2::from_ints(-1, 2)
        );
        assert_eq!(
            Vec2::from_ints(-1, 5).max(Vec2::from_ints(3, 2)),
            Vec2::from_ints(3, 5)
        );
    }

    #[test]
    fn saturation_never_panics() {
        let huge = Vec2::splat(Fx::MAX);
        assert_eq!(huge + huge, Vec2::splat(Fx::MAX));
        assert_eq!(-Vec2::splat(Fx::MIN), Vec2::splat(Fx::MAX));
        assert_eq!(huge / Fx::ZERO, Vec2::splat(Fx::MAX));
        assert_eq!(Vec2::ZERO.distance_sq(huge), Fx::MAX);
    }

    proptest! {
        #[test]
        fn dot_is_commutative_and_matches_len_sq(x: i32, y: i32) {
            let a = Vec2::new(Fx::from_raw(x), Fx::from_raw(y));
            let b = Vec2::new(Fx::from_raw(y), Fx::from_raw(x));
            prop_assert_eq!(a.dot(b), b.dot(a));
            prop_assert_eq!(a.len_sq(), a.dot(a));
            prop_assert_eq!(a.scale(Fx::ZERO), Vec2::ZERO);
            prop_assert_eq!(a.scale(Fx::ONE), a);
        }

        #[test]
        fn operators_match_explicit_methods(ax: i32, ay: i32, bx: i32, by: i32, s: i32) {
            let a = Vec2::new(Fx::from_raw(ax), Fx::from_raw(ay));
            let b = Vec2::new(Fx::from_raw(bx), Fx::from_raw(by));
            let scale = Fx::from_raw(s);
            prop_assert_eq!(a + b, a.saturating_add(b));
            prop_assert_eq!(a - b, a.saturating_sub(b));
            prop_assert_eq!(a * scale, a.scale(scale));
            prop_assert_eq!((-a).x, -a.x);
            prop_assert_eq!((-a).y, -a.y);
        }
    }
}
