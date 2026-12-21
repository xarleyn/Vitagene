//! Deterministic Q16.16 signed fixed-point arithmetic.
//!
//! The raw representation is a signed 32-bit integer `raw` whose real value is
//! `raw / 65536`. All operations are deterministic across platforms and use
//! wrapping-free saturating or checked semantics as documented per method.
//!
//! # Semantics summary
//!
//! * Addition/subtraction/negation: saturating on overflow.
//! * Multiplication: computes the exact 64-bit product, rounds to nearest with
//!   ties away from zero (`round half away from zero`), then saturates. This
//!   is the canonical Q16.16 `MUL` semantics shared with GeneVM.
//! * Integer square root (`isqrt`): floor of the real square root using pure
//!   integer arithmetic; negative inputs return zero.
//! * Division: computes the exact quotient truncated toward zero, then
//!   saturates. Division by zero returns `Fx::MAX` for a positive numerator,
//!   `Fx::MIN` for a negative numerator, and `Fx::ZERO` for a zero numerator.
//!   Use [`Fx::checked_div`] when division by zero should be an error.
//! * `from_int` multiplies by 65536 and saturates; `from_ratio` truncates toward
//!   zero and saturates (zero denominator follows the division-by-zero rule).
//! * Operator traits (`+`, `-`, `*`, `/`, unary `-`) use the saturating methods
//!   and never panic.

use std::fmt;
use std::ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Neg, Sub, SubAssign};

/// Number of fractional bits in the Q16.16 representation.
pub const FRAC_BITS: u32 = 16;
/// Multiplicative scale of the fixed-point format (`1 << 16`).
pub const SCALE: i64 = 1 << FRAC_BITS;
const ONE_RAW: i32 = 1 << FRAC_BITS;
const HALF_RAW: i32 = 1 << (FRAC_BITS - 1);

const fn clamp_i128(value: i128) -> i32 {
    if value > i32::MAX as i128 {
        i32::MAX
    } else if value < i32::MIN as i128 {
        i32::MIN
    } else {
        value as i32
    }
}

const fn clamp_i64(value: i64) -> i32 {
    if value > i32::MAX as i64 {
        i32::MAX
    } else if value < i32::MIN as i64 {
        i32::MIN
    } else {
        value as i32
    }
}

/// Deterministic Q16.16 fixed-point number.
///
/// The tuple field stores the raw Q16.16 representation (`real = raw / 65536`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fx(pub i32);

impl Fx {
    /// Number of fractional bits (16).
    pub const FRAC_BITS: u32 = FRAC_BITS;
    /// Raw representation of `1.0` (`65536`).
    pub const ONE_RAW: i32 = ONE_RAW;
    /// Zero (`0.0`).
    pub const ZERO: Fx = Fx(0);
    /// One (`1.0`).
    pub const ONE: Fx = Fx(ONE_RAW);
    /// Negative one (`-1.0`).
    pub const NEG_ONE: Fx = Fx(-ONE_RAW);
    /// One half (`0.5`).
    pub const HALF: Fx = Fx(HALF_RAW);
    /// Smallest representable value (`-32768.0`).
    pub const MIN: Fx = Fx(i32::MIN);
    /// Largest representable value (`32767.99998474121`).
    pub const MAX: Fx = Fx(i32::MAX);

    /// Creates a fixed-point value from its raw Q16.16 representation.
    pub const fn from_raw(raw: i32) -> Self {
        Self(raw)
    }

    /// Returns the raw Q16.16 representation.
    pub const fn to_raw(self) -> i32 {
        self.0
    }

    /// Alias for [`Fx::to_raw`].
    pub const fn raw(self) -> i32 {
        self.0
    }

    /// Converts an integer to fixed-point, saturating when the result is out of range.
    pub const fn from_int(value: i32) -> Self {
        Self(clamp_i64((value as i64) << FRAC_BITS))
    }

    /// Converts an integer to fixed-point, returning `None` on overflow.
    pub const fn checked_from_int(value: i32) -> Option<Self> {
        let scaled = (value as i64) << FRAC_BITS;
        if scaled > i32::MAX as i64 || scaled < i32::MIN as i64 {
            None
        } else {
            Some(Self(scaled as i32))
        }
    }

    /// Computes `num / den` as fixed-point, truncating toward zero and
    /// saturating on overflow.
    ///
    /// If `den == 0`, returns `Fx::MAX` for `num > 0`, `Fx::MIN` for `num < 0`,
    /// and `Fx::ZERO` for `num == 0`. See [`Fx::checked_from_ratio`] for a
    /// non-saturating variant that rejects division by zero.
    pub fn from_ratio(num: i64, den: i64) -> Self {
        if den == 0 {
            return if num > 0 {
                Fx::MAX
            } else if num < 0 {
                Fx::MIN
            } else {
                Fx::ZERO
            };
        }
        let scaled = (num as i128) << FRAC_BITS;
        let quotient = scaled / (den as i128);
        Self(clamp_i128(quotient))
    }

    /// Computes `num / den` as fixed-point, returning `None` on division by
    /// zero or overflow. Truncates toward zero.
    pub fn checked_from_ratio(num: i64, den: i64) -> Option<Self> {
        if den == 0 {
            return None;
        }
        let scaled = (num as i128) << FRAC_BITS;
        let quotient = scaled / (den as i128);
        if quotient > i32::MAX as i128 || quotient < i32::MIN as i128 {
            None
        } else {
            Some(Self(quotient as i32))
        }
    }

    /// Converts to `f32` for UI/tests only. Never use in authoritative state.
    pub fn to_f32(self) -> f32 {
        self.0 as f32 / 65536.0
    }

    /// Converts to `f64` for UI/tests only. Never use in authoritative state.
    pub fn to_f64(self) -> f64 {
        self.0 as f64 / 65536.0
    }

    /// Integer part truncated toward zero.
    pub const fn trunc(self) -> i32 {
        self.0 / ONE_RAW
    }

    /// Largest integer less than or equal to `self`.
    pub const fn floor(self) -> i32 {
        self.0 >> FRAC_BITS
    }

    /// Smallest integer greater than or equal to `self`.
    pub const fn ceil(self) -> i32 {
        let whole = self.0 >> FRAC_BITS;
        if (self.0 & 0xFFFF) != 0 {
            whole + 1
        } else {
            whole
        }
    }

    /// Fractional part in `[0, 1)` (i.e. `self - floor(self)`).
    pub const fn fract(self) -> Self {
        Self(self.0 & 0xFFFF)
    }

    /// Returns `true` if the value is exactly zero.
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` if the value is strictly positive.
    pub const fn is_positive(self) -> bool {
        self.0 > 0
    }

    /// Returns `true` if the value is strictly negative.
    pub const fn is_negative(self) -> bool {
        self.0 < 0
    }

    /// Saturating fixed-point addition.
    pub const fn saturating_add(self, rhs: Self) -> Self {
        Self(self.0.saturating_add(rhs.0))
    }

    /// Saturating fixed-point subtraction.
    pub const fn saturating_sub(self, rhs: Self) -> Self {
        Self(self.0.saturating_sub(rhs.0))
    }

    /// Saturating negation (`Fx::MIN` negates to `Fx::MAX`).
    pub const fn saturating_neg(self) -> Self {
        Self(self.0.saturating_neg())
    }

    /// Saturating absolute value (`Fx::MIN` maps to `Fx::MAX`).
    pub const fn saturating_abs(self) -> Self {
        Self(self.0.saturating_abs())
    }

    /// Absolute value (saturating; `Fx::MIN` maps to `Fx::MAX`).
    pub const fn abs(self) -> Self {
        self.saturating_abs()
    }

    /// Floor square root of the fixed-point value, returned as fixed-point.
    ///
    /// For a non-negative raw value `r`, computes `floor(sqrt(r << 16))` as a
    /// raw Q16.16 result using only integer arithmetic (no floating point).
    /// Negative inputs (raw `< 0`) return [`Fx::ZERO`]. The intermediate
    /// `r << 16` fits in `u64` for every non-negative `i32` raw value and the
    /// result fits in `i32`, so internal arithmetic cannot overflow.
    pub const fn isqrt(self) -> Self {
        if self.0 <= 0 {
            return Fx::ZERO;
        }
        // Binary restoring integer square root of `raw * 2^16`.
        let mut op = (self.0 as u64) << FRAC_BITS;
        let mut res = 0u64;
        let mut one = 1u64 << 62;
        while one > op {
            one >>= 2;
        }
        while one != 0 {
            if op >= res + one {
                op -= res + one;
                res = (res >> 1) + one;
            } else {
                res >>= 1;
            }
            one >>= 2;
        }
        Fx(res as i32)
    }

    /// Saturating fixed-point multiplication.
    ///
    /// The exact product is rounded to nearest, ties away from zero, and then
    /// clamped to the representable range. This is the canonical Q16.16 `MUL`
    /// rule used by GeneVM as well.
    pub const fn saturating_mul(self, rhs: Self) -> Self {
        let product = (self.0 as i64) * (rhs.0 as i64);
        let rounded = if product >= 0 {
            (product + (HALF_RAW as i64)) >> FRAC_BITS
        } else {
            -(((-product) + (HALF_RAW as i64)) >> FRAC_BITS)
        };
        Self(clamp_i64(rounded))
    }

    /// Saturating fixed-point division.
    ///
    /// The exact quotient is truncated toward zero, then clamped. Division by
    /// zero returns `Fx::MAX`, `Fx::MIN`, or `Fx::ZERO` depending on the sign
    /// of the numerator.
    pub const fn saturating_div(self, rhs: Self) -> Self {
        if rhs.0 == 0 {
            return if self.0 > 0 {
                Fx::MAX
            } else if self.0 < 0 {
                Fx::MIN
            } else {
                Fx::ZERO
            };
        }
        let numerator = (self.0 as i64) << FRAC_BITS;
        let quotient = numerator / (rhs.0 as i64);
        Self(clamp_i64(quotient))
    }

    /// Multiplies by an integer scalar using exact raw arithmetic before
    /// saturating. Useful for scaling by counts that exceed the Q16.16 integer
    /// range (for example, large grid dimensions).
    pub const fn saturating_mul_int(self, scalar: i64) -> Self {
        Self(clamp_i128(self.0 as i128 * scalar as i128))
    }

    /// Checked fixed-point addition.
    pub const fn checked_add(self, rhs: Self) -> Option<Self> {
        match self.0.checked_add(rhs.0) {
            Some(raw) => Some(Self(raw)),
            None => None,
        }
    }

    /// Checked fixed-point subtraction.
    pub const fn checked_sub(self, rhs: Self) -> Option<Self> {
        match self.0.checked_sub(rhs.0) {
            Some(raw) => Some(Self(raw)),
            None => None,
        }
    }

    /// Checked negation.
    pub const fn checked_neg(self) -> Option<Self> {
        match self.0.checked_neg() {
            Some(raw) => Some(Self(raw)),
            None => None,
        }
    }

    /// Checked absolute value.
    pub const fn checked_abs(self) -> Option<Self> {
        match self.0.checked_abs() {
            Some(raw) => Some(Self(raw)),
            None => None,
        }
    }

    /// Checked fixed-point multiplication; returns `None` on overflow.
    pub const fn checked_mul(self, rhs: Self) -> Option<Self> {
        let product = (self.0 as i64) * (rhs.0 as i64);
        let rounded = if product >= 0 {
            (product + (HALF_RAW as i64)) >> FRAC_BITS
        } else {
            -(((-product) + (HALF_RAW as i64)) >> FRAC_BITS)
        };
        if rounded > i32::MAX as i64 || rounded < i32::MIN as i64 {
            None
        } else {
            Some(Self(rounded as i32))
        }
    }

    /// Checked fixed-point division; returns `None` on division by zero or
    /// overflow. Truncates toward zero.
    pub const fn checked_div(self, rhs: Self) -> Option<Self> {
        if rhs.0 == 0 {
            return None;
        }
        let numerator = (self.0 as i64) << FRAC_BITS;
        let quotient = numerator / (rhs.0 as i64);
        if quotient > i32::MAX as i64 || quotient < i32::MIN as i64 {
            None
        } else {
            Some(Self(quotient as i32))
        }
    }

    /// Minimum of two fixed-point values.
    pub const fn min(self, other: Self) -> Self {
        if self.0 < other.0 { self } else { other }
    }

    /// Maximum of two fixed-point values.
    pub const fn max(self, other: Self) -> Self {
        if self.0 > other.0 { self } else { other }
    }

    /// Clamps the value to `[min, max]`.
    pub const fn clamp(self, min: Self, max: Self) -> Self {
        if self.0 < min.0 {
            min
        } else if self.0 > max.0 {
            max
        } else {
            self
        }
    }

    /// Linear interpolation `a + (b - a) * t` using saturating fixed-point
    /// operations. `t` is not clamped.
    pub const fn lerp(a: Self, b: Self, t: Self) -> Self {
        a.saturating_add(b.saturating_sub(a).saturating_mul(t))
    }
}

impl fmt::Display for Fx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_f64())
    }
}

impl Add for Fx {
    type Output = Fx;

    fn add(self, rhs: Fx) -> Fx {
        self.saturating_add(rhs)
    }
}

impl Sub for Fx {
    type Output = Fx;

    fn sub(self, rhs: Fx) -> Fx {
        self.saturating_sub(rhs)
    }
}

impl Mul for Fx {
    type Output = Fx;

    fn mul(self, rhs: Fx) -> Fx {
        self.saturating_mul(rhs)
    }
}

impl Div for Fx {
    type Output = Fx;

    fn div(self, rhs: Fx) -> Fx {
        self.saturating_div(rhs)
    }
}

impl Neg for Fx {
    type Output = Fx;

    fn neg(self) -> Fx {
        self.saturating_neg()
    }
}

impl AddAssign for Fx {
    fn add_assign(&mut self, rhs: Fx) {
        *self = self.saturating_add(rhs);
    }
}

impl SubAssign for Fx {
    fn sub_assign(&mut self, rhs: Fx) {
        *self = self.saturating_sub(rhs);
    }
}

impl MulAssign for Fx {
    fn mul_assign(&mut self, rhs: Fx) {
        *self = self.saturating_mul(rhs);
    }
}

impl DivAssign for Fx {
    fn div_assign(&mut self, rhs: Fx) {
        *self = self.saturating_div(rhs);
    }
}

impl From<i32> for Fx {
    fn from(value: i32) -> Fx {
        Fx::from_int(value)
    }
}

impl From<Fx> for f32 {
    fn from(value: Fx) -> f32 {
        value.to_f32()
    }
}

#[cfg(test)]
#[path = "../tests/unit/fx.rs"]
mod tests;
