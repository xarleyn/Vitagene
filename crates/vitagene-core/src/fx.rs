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
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn constants_and_conversions() {
        assert_eq!(Fx::ZERO.to_raw(), 0);
        assert_eq!(Fx::ONE.to_raw(), 65536);
        assert_eq!(Fx::NEG_ONE.to_raw(), -65536);
        assert_eq!(Fx::HALF.to_raw(), 32768);
        assert_eq!(Fx::from_int(3), Fx::from_raw(3 * 65536));
        assert_eq!(Fx::from_int(-2).to_f32(), -2.0);
        assert_eq!(Fx::from_raw(98304).to_f32(), 1.5);
        assert_eq!(Fx::from_int(i32::MAX), Fx::MAX);
        assert_eq!(Fx::from_int(i32::MIN), Fx::MIN);
        assert_eq!(Fx::checked_from_int(10), Some(Fx::from_raw(10 * 65536)));
        assert_eq!(Fx::checked_from_int(i32::MAX), None);
        assert_eq!(Fx::from_ratio(1, 2), Fx::HALF);
        assert_eq!(Fx::from_ratio(-1, 4).to_raw(), -16384);
        assert_eq!(Fx::from_ratio(3, 1), Fx::from_int(3));
        assert_eq!(Fx::checked_from_ratio(1, 0), None);
        assert_eq!(Fx::checked_from_ratio(i64::MAX, 1), None);
        assert_eq!(Fx::checked_from_ratio(1, 2), Some(Fx::HALF));
    }

    #[test]
    fn ratios_saturate_and_handle_zero_denominator() {
        assert_eq!(Fx::from_ratio(i64::MAX, 1), Fx::MAX);
        assert_eq!(Fx::from_ratio(i64::MIN, 1), Fx::MIN);
        assert_eq!(Fx::from_ratio(1, 0), Fx::MAX);
        assert_eq!(Fx::from_ratio(-1, 0), Fx::MIN);
        assert_eq!(Fx::from_ratio(0, 0), Fx::ZERO);
        let third = Fx::from_ratio(1, 3);
        assert_eq!(third.to_raw(), 21845);
    }

    #[test]
    fn arithmetic_is_exact_for_simple_values() {
        let one_and_half = Fx::from_raw(98304);
        assert_eq!(one_and_half + Fx::HALF, Fx::from_int(2));
        assert_eq!(Fx::from_int(5) - one_and_half, Fx::from_raw(229376));
        assert_eq!(one_and_half * Fx::from_int(2), Fx::from_int(3));
        assert_eq!(Fx::from_int(3) / Fx::from_int(2), one_and_half);
        assert_eq!(-one_and_half, Fx::from_raw(-98304));
        assert_eq!((-Fx::from_int(3)).saturating_abs(), Fx::from_int(3));
        assert_eq!(Fx::from_int(2).min(Fx::from_int(3)), Fx::from_int(2));
        assert_eq!(Fx::from_int(2).max(Fx::from_int(3)), Fx::from_int(3));
        assert_eq!(
            Fx::from_int(5).clamp(Fx::from_int(0), Fx::from_int(3)),
            Fx::from_int(3)
        );
        assert_eq!(
            Fx::lerp(Fx::from_int(2), Fx::from_int(4), Fx::HALF),
            Fx::from_int(3)
        );
    }

    #[test]
    fn multiplication_rounds_half_away_from_zero() {
        let tiny = Fx::from_raw(1);
        // 1 raw * 0.5 = 0.5 raw -> rounds to 1 raw away from zero.
        assert_eq!(tiny * Fx::HALF, Fx::from_raw(1));
        assert_eq!((-tiny) * Fx::HALF, Fx::from_raw(-1));
        assert_eq!(tiny * Fx::ONE, tiny);
        assert_eq!((-tiny) * Fx::ONE, -tiny);
    }

    #[test]
    fn division_truncates_and_handles_zero() {
        assert_eq!(Fx::ONE / Fx::ZERO, Fx::MAX);
        assert_eq!(Fx::NEG_ONE / Fx::ZERO, Fx::MIN);
        assert_eq!(Fx::ZERO / Fx::ZERO, Fx::ZERO);
        assert_eq!(Fx::ONE.checked_div(Fx::ZERO), None);
        assert_eq!(Fx::NEG_ONE.checked_div(Fx::ZERO), None);
        assert_eq!(Fx::ONE / Fx::from_int(3), Fx::from_raw(21845));
        assert_eq!((-Fx::ONE) / Fx::from_int(3), Fx::from_raw(-21845));
        assert_eq!(Fx::MIN / Fx::NEG_ONE, Fx::MAX);
        assert_eq!(Fx::MIN.checked_div(Fx::NEG_ONE), None);
    }

    #[test]
    fn isqrt_known_values_and_negative_inputs() {
        assert_eq!(Fx::ZERO.isqrt(), Fx::ZERO);
        // sqrt(1/65536) = 1/256 -> raw 256.
        assert_eq!(Fx::from_raw(1).isqrt(), Fx::from_raw(256));
        // sqrt(0.25) = 0.5.
        assert_eq!(Fx::from_raw(16_384).isqrt(), Fx::HALF);
        // sqrt(2) ~= 1.41421356 -> raw 92681.
        assert_eq!(Fx::from_int(2).isqrt(), Fx::from_raw(92_681));
        // sqrt(4) = 2 exactly.
        assert_eq!(Fx::from_int(4).isqrt(), Fx::from_int(2));
        // sqrt(Fx::MAX) ~= 181.01933 -> raw 11863283.
        assert_eq!(Fx::MAX.isqrt(), Fx::from_raw(11_863_283));
        // Negative inputs return zero by contract.
        assert_eq!(Fx::from_raw(-1).isqrt(), Fx::ZERO);
        assert_eq!(Fx::NEG_ONE.isqrt(), Fx::ZERO);
        assert_eq!(Fx::MIN.isqrt(), Fx::ZERO);
    }

    #[test]
    fn isqrt_floor_bound_holds_without_overflow() {
        // Verify floor(sqrt(raw << 16)) <= result < floor(...) + 1 in u128.
        for raw in [
            0i32,
            1,
            2,
            255,
            256,
            16_383,
            16_384,
            65_535,
            65_536,
            131_072,
            262_144,
            i32::MAX / 2,
            i32::MAX - 1,
            i32::MAX,
        ] {
            let root = Fx::from_raw(raw).isqrt().to_raw() as u128;
            let n = (raw as u128) << FRAC_BITS;
            assert!(root * root <= n, "raw={raw}");
            assert!((root + 1) * (root + 1) > n, "raw={raw}");
        }
    }

    #[test]
    fn saturation_and_checked_variants() {
        assert_eq!(Fx::MAX + Fx::ONE, Fx::MAX);
        assert_eq!(Fx::MIN - Fx::ONE, Fx::MIN);
        assert_eq!(Fx::MIN.saturating_neg(), Fx::MAX);
        assert_eq!(Fx::MIN.saturating_abs(), Fx::MAX);
        assert_eq!(Fx::MIN * Fx::MIN, Fx::MAX);
        assert_eq!(Fx::MAX.checked_add(Fx::ONE), None);
        assert_eq!(Fx::MAX.checked_add(Fx::ZERO), Some(Fx::MAX));
        assert_eq!(Fx::MIN.checked_sub(Fx::ONE), None);
        assert_eq!(Fx::MIN.checked_neg(), None);
        assert_eq!(Fx::MIN.checked_abs(), None);
        assert_eq!(Fx::MAX.checked_mul(Fx::from_int(2)), None);
        assert_eq!(
            Fx::from_int(2).checked_mul(Fx::from_int(3)),
            Some(Fx::from_int(6))
        );
        assert_eq!(Fx::ONE.saturating_mul_int(i64::MAX), Fx::MAX);
        assert_eq!(Fx::from_int(2).saturating_mul_int(3), Fx::from_int(6));
    }

    #[test]
    fn trunc_floor_ceil_fract() {
        let value = Fx::from_raw(-98304); // -1.5
        assert_eq!(value.trunc(), -1);
        assert_eq!(value.floor(), -2);
        assert_eq!(value.ceil(), -1);
        assert_eq!(value.fract(), Fx::HALF);
        let positive = Fx::from_raw(98304); // 1.5
        assert_eq!(positive.trunc(), 1);
        assert_eq!(positive.floor(), 1);
        assert_eq!(positive.ceil(), 2);
        assert_eq!(positive.fract(), Fx::HALF);
        assert_eq!(Fx::from_int(3).ceil(), 3);
        assert_eq!(Fx::from_int(3).fract(), Fx::ZERO);
    }

    proptest! {
        #[test]
        fn mul_one_and_add_zero_are_identity(a: i32) {
            let value = Fx::from_raw(a);
            prop_assert_eq!(value + Fx::ZERO, value);
            prop_assert_eq!(value - Fx::ZERO, value);
            prop_assert_eq!(value * Fx::ONE, value);
            prop_assert_eq!(Fx::ONE * value, value);
            prop_assert_eq!(value / Fx::ONE, value);
            prop_assert_eq!(value - value, Fx::ZERO);
            prop_assert_eq!(value.checked_neg(), Fx::from_raw(a).checked_neg());
        }

        #[test]
        fn operators_match_saturating_methods(a: i32, b: i32) {
            let x = Fx::from_raw(a);
            let y = Fx::from_raw(b);
            prop_assert_eq!(x + y, x.saturating_add(y));
            prop_assert_eq!(x - y, x.saturating_sub(y));
            prop_assert_eq!(x * y, x.saturating_mul(y));
            prop_assert_eq!(x / y, x.saturating_div(y));
            prop_assert_eq!(x * y, y * x);
            prop_assert_eq!(-x, x.saturating_neg());
        }

        #[test]
        fn checked_matches_saturating_when_in_range(a: i32, b: i32) {
            let x = Fx::from_raw(a);
            let y = Fx::from_raw(b);
            if let Some(c) = x.checked_add(y) {
                prop_assert_eq!(c, x.saturating_add(y));
            }
            if let Some(c) = x.checked_sub(y) {
                prop_assert_eq!(c, x.saturating_sub(y));
            }
            if let Some(c) = x.checked_mul(y) {
                prop_assert_eq!(c, x.saturating_mul(y));
            }
            if let Some(c) = x.checked_div(y) {
                prop_assert_eq!(c, x.saturating_div(y));
            }
        }

        #[test]
        fn floor_fract_decomposition(a: i32) {
            let x = Fx::from_raw(a);
            prop_assert_eq!(x * Fx::ONE, x);
            let recomposed = Fx::from_int(x.floor()) + x.fract();
            prop_assert_eq!(recomposed, x);
            prop_assert!(x.fract() >= Fx::ZERO);
            prop_assert!(x.fract() < Fx::ONE);
        }

        #[test]
        fn isqrt_is_floor_and_monotonic(a: i32, b: i32) {
            let x = Fx::from_raw(a);
            let y = Fx::from_raw(b);
            let n = (a as u128) << FRAC_BITS;
            if a <= 0 {
                prop_assert_eq!(x.isqrt(), Fx::ZERO);
            } else {
                let root = x.isqrt().to_raw() as u128;
                prop_assert!(root * root <= n);
                prop_assert!((root + 1) * (root + 1) > n);
            }
            if a <= b {
                prop_assert!(x.isqrt() <= y.isqrt());
            }
        }

        #[test]
        fn from_ratio_approximates_exact_ratio(num in -1_000_000i64..=1_000_000, den in 1i64..=1_000_000) {
            let fx = Fx::from_ratio(num, den);
            let expected = num as f64 / den as f64;
            let error = (fx.to_f64() - expected).abs();
            prop_assert!(error < 1.0 / 65536.0 + 1e-9, "num={num} den={den} fx={} err={error}", fx.to_f64());
        }
    }
}
