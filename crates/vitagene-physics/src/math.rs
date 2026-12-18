//! Deterministic fixed-point math helpers used by the physics solver.
//!
//! `vitagene-core` intentionally owns authoritative arithmetic. These helpers
//! are private to `vitagene-physics` for now (integer square root, magnitude
//! clamping, unit normals) and should be unified with core helpers once the
//! core `Fx::isqrt` / `Vec2` length APIs land. No floating point is used.

use vitagene_core::{CellId, Fx, Vec2};

pub(crate) const ONE_RAW: i128 = 1 << 16;
/// `ONE_RAW * ONE_RAW`, used by fixed-point heat formulas.
pub(crate) const ONE_RAW_SQ: i128 = ONE_RAW * ONE_RAW;
/// `ONE_RAW^3`, used by drag heat formulas.
pub(crate) const ONE_RAW_CUBED: i128 = ONE_RAW_SQ * ONE_RAW;

/// Floor of the integer square root of a `u128` (deterministic Newton method).
pub(crate) fn isqrt_u128(n: u128) -> u128 {
    if n < 2 {
        return n;
    }
    let bits = 128 - n.leading_zeros();
    let mut x = 1u128 << bits.div_ceil(2);
    loop {
        let y = (x + n / x) >> 1;
        if y >= x {
            return x;
        }
        x = y;
    }
}

/// Ceiling of the integer square root of a `u128`.
pub(crate) fn isqrt_ceil_u128(n: u128) -> u128 {
    let root = isqrt_u128(n);
    if root * root < n { root + 1 } else { root }
}

/// Fixed-point square root of a non-negative `Fx`, truncating toward zero.
pub(crate) fn fx_sqrt(value: Fx) -> Fx {
    if value.raw() <= 0 {
        return Fx::ZERO;
    }
    let scaled = value.raw() as u128 * ONE_RAW as u128;
    Fx::from_raw(isqrt_u128(scaled).min(i32::MAX as u128) as i32)
}

/// Rounds `numer / denom` to nearest, ties away from zero. `denom` must be
/// positive. Returns a saturated `i32`.
pub(crate) fn round_div_i128(numer: i128, denom: i128) -> i32 {
    debug_assert!(denom > 0);
    if denom <= 0 {
        return 0;
    }
    let negative = numer < 0;
    let abs_num = numer.unsigned_abs();
    let abs_den = denom.unsigned_abs();
    let quotient = abs_num / abs_den;
    let remainder = abs_num % abs_den;
    let rounded = if remainder >= abs_den - remainder {
        quotient + 1
    } else {
        quotient
    };
    let signed = if negative {
        -(rounded as i128)
    } else {
        rounded as i128
    };
    clamp_i128_to_i32(signed)
}

pub(crate) fn clamp_i128_to_i32(value: i128) -> i32 {
    value.clamp(i32::MIN as i128, i32::MAX as i128) as i32
}

pub(crate) fn fx_from_i128_raw(value: i128) -> Fx {
    Fx::from_raw(clamp_i128_to_i32(value.max(0)))
}

/// Clamps the Euclidean magnitude of `v` to `max`, preserving direction.
///
/// Uses an integer ceiling square root so the resulting magnitude never
/// exceeds `max`. Non-positive `max` yields the zero vector.
pub(crate) fn clamp_vector_magnitude(v: Vec2, max: Fx) -> Vec2 {
    let max_raw = max.raw() as i128;
    if max_raw <= 0 {
        return Vec2::ZERO;
    }
    let x = v.x.raw() as i128;
    let y = v.y.raw() as i128;
    if x == 0 && y == 0 {
        return Vec2::ZERO;
    }
    let sq = (x * x + y * y) as u128;
    if sq <= (max_raw as u128) * (max_raw as u128) {
        return v;
    }
    let len_ceil = isqrt_ceil_u128(sq) as i128;
    if len_ceil <= 0 {
        return Vec2::ZERO;
    }
    // Division truncates toward zero, so the result norm stays <= max.
    let new_x = x * max_raw / len_ceil;
    let new_y = y * max_raw / len_ceil;
    Vec2::new(
        Fx::from_raw(clamp_i128_to_i32(new_x)),
        Fx::from_raw(clamp_i128_to_i32(new_y)),
    )
}

/// Builds a Q16.16 unit normal from a raw displacement of length `d_raw`.
/// Falls back to `fallback` when the displacement is zero.
pub(crate) fn unit_normal_from_raw(delta: Vec2, d_raw: u128, fallback: Vec2) -> Vec2 {
    if d_raw == 0 {
        return fallback;
    }
    let scale = ONE_RAW;
    Vec2::new(
        Fx::from_raw(round_div_i128(delta.x.raw() as i128 * scale, d_raw as i128)),
        Fx::from_raw(round_div_i128(delta.y.raw() as i128 * scale, d_raw as i128)),
    )
}

/// Deterministic normal pointing from `cell_a` to `cell_b` when two centers
/// coincide (or a bond has zero length).
///
/// Derived solely from stable cell identifiers and always antisymmetric:
/// `deterministic_normal(a, b) == -deterministic_normal(b, a)`. The resulting
/// vector is one of the four exact Q16.16 cardinal unit vectors.
pub fn deterministic_normal(cell_a: CellId, cell_b: CellId) -> Vec2 {
    if cell_a == cell_b {
        return Vec2::new(Fx::ONE, Fx::ZERO);
    }
    let (lo, hi) = if cell_a < cell_b {
        (cell_a, cell_b)
    } else {
        (cell_b, cell_a)
    };
    let hash = mix64(lo.raw()) ^ mix64(hi.raw().rotate_left(17));
    let canonical = match hash & 3 {
        0 => Vec2::new(Fx::ONE, Fx::ZERO),
        1 => Vec2::new(Fx::ZERO, Fx::ONE),
        2 => Vec2::new(Fx::NEG_ONE, Fx::ZERO),
        _ => Vec2::new(Fx::ZERO, Fx::NEG_ONE),
    };
    if cell_a < cell_b {
        canonical
    } else {
        -canonical
    }
}

pub(crate) const fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}
