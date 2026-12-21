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
    assert_eq!(Fx::from_ratio(98_305, 1), Fx::MAX);
    assert_eq!(Fx::from_ratio(-98_305, 1), Fx::MIN);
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
        // A ratio outside the representable range must hit the exact bound.
        // Otherwise truncation leaves less than one raw unit of error.
        let scaled = num * i64::from(Fx::ONE.to_raw());
        if scaled > den * i64::from(i32::MAX) {
            prop_assert_eq!(fx, Fx::MAX);
        } else if scaled < den * i64::from(i32::MIN) {
            prop_assert_eq!(fx, Fx::MIN);
        } else {
            let remainder = scaled - den * i64::from(fx.to_raw());
            prop_assert!(remainder.abs() < den);
            prop_assert!(remainder == 0 || remainder.signum() == num.signum());
        }
    }
}
