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

    /// Euclidean length computed with the deterministic integer square root:
    /// `sqrt(len_sq())`.
    ///
    /// Because `len_sq()` saturates before the root, extreme vectors saturate
    /// to `Fx::MAX.isqrt()`. No floating point is used.
    pub const fn length(self) -> Fx {
        self.len_sq().isqrt()
    }

    /// Unit-length vector in the same direction, or [`Vec2::ZERO`] for the
    /// zero vector (including vectors whose squared length rounds to zero).
    ///
    /// Normalization divides each component by [`Vec2::length`] with
    /// truncating fixed-point division; no floating point is used.
    pub const fn normalized_or_zero(self) -> Vec2 {
        let len = self.length();
        if len.is_zero() {
            Self::ZERO
        } else {
            Vec2 {
                x: self.x.saturating_div(len),
                y: self.y.saturating_div(len),
            }
        }
    }

    /// Squared Euclidean distance between two points (saturating).
    pub const fn distance_sq(self, rhs: Vec2) -> Fx {
        self.saturating_sub(rhs).len_sq()
    }

    /// Counter-clockwise perpendicular vector `(-y, x)` (saturating negation).
    pub const fn perp(self) -> Vec2 {
        Vec2 {
            x: self.y.saturating_neg(),
            y: self.x,
        }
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
#[path = "../tests/unit/vec2.rs"]
mod tests;
