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
    assert_eq!(huge.length(), Fx::MAX.isqrt());
    let unit = huge.normalized_or_zero();
    assert!(unit.x >= Fx::ZERO && unit.y >= Fx::ZERO);
    assert_eq!(Vec2::splat(Fx::MIN).perp(), Vec2::new(Fx::MAX, Fx::MIN));
}

#[test]
fn length_and_normalization_use_integer_sqrt() {
    let a = Vec2::from_ints(3, 4);
    assert_eq!(a.length(), Fx::from_int(5));
    assert_eq!(Vec2::ZERO.length(), Fx::ZERO);
    assert_eq!(Vec2::from_ints(-3, -4).length(), Fx::from_int(5));
    // (1, 1): length = sqrt(2) ~= 1.41421356 -> raw 92681.
    assert_eq!(Vec2::from_ints(1, 1).length(), Fx::from_raw(92_681));
    // 3/5 = 0.6 -> raw 39321, 4/5 = 0.8 -> raw 52428 (truncated to zero).
    let unit = a.normalized_or_zero();
    assert_eq!(unit, Vec2::new(Fx::from_raw(39_321), Fx::from_raw(52_428)));
    let unit_len = unit.length().to_raw();
    assert!((unit_len - Fx::ONE.to_raw()).abs() <= 2);
    assert_eq!(Vec2::ZERO.normalized_or_zero(), Vec2::ZERO);
    // Components too small to survive len_sq rounding collapse to zero.
    assert_eq!(
        Vec2::new(Fx::from_raw(1), Fx::ZERO).normalized_or_zero(),
        Vec2::ZERO
    );
    let neg = Vec2::from_ints(-3, -4).normalized_or_zero();
    assert_eq!(neg, Vec2::new(Fx::from_raw(-39_321), Fx::from_raw(-52_428)));
    let p = a.perp();
    assert_eq!(p, Vec2::from_ints(-4, 3));
    assert_eq!(a.dot(p), Fx::ZERO);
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
    fn length_normalization_and_perp_are_safe(ax: i32, ay: i32) {
        let v = Vec2::new(Fx::from_raw(ax), Fx::from_raw(ay));
        let len_sq = v.len_sq();
        prop_assert_eq!(v.length(), len_sq.isqrt());
        let unit = v.normalized_or_zero();
        if v.is_zero() || len_sq <= Fx::ZERO {
            prop_assert_eq!(unit, Vec2::ZERO);
        } else if !unit.is_zero() {
            if v.x > Fx::ZERO {
                prop_assert!(unit.x >= Fx::ZERO);
            } else if v.x < Fx::ZERO {
                prop_assert!(unit.x <= Fx::ZERO);
            }
            if v.y > Fx::ZERO {
                prop_assert!(unit.y >= Fx::ZERO);
            } else if v.y < Fx::ZERO {
                prop_assert!(unit.y <= Fx::ZERO);
            }
        }
        prop_assert_eq!(v.perp(), Vec2::new(v.y.saturating_neg(), v.x));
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
