//! Economy units shared by the cell and metabolism crates.
//!
//! # Unit conventions (ADR-0009)
//!
//! * Energy is stored as Q16.16 raw: `1 E = 65_536 raw`, `1 u = 1/256 E =
//!   256 raw`. One *u* is the accounting unit used by the metabolism tables.
//! * Matter is stored as Q16.16 raw matter: `1 q = 65_536 raw`.
//! * Chemical potential is expressed in `u` per `q`. Converting a raw matter
//!   amount to raw energy truncates toward zero via [`potential_raw`]:
//!   `amount_raw * potential_u_per_q / (Q_RAW / U_RAW)`. For whole quanta this
//!   is exact (`1q` of `F` = `16_384 raw` = `64u`).
//!
//! All authoritative arithmetic uses these integer helpers; floating point is
//! used only by presentation code.

/// Raw Q16.16 units in one `u` (1/256 E).
pub const U_RAW: i64 = 256;
/// Raw Q16.16 units in one `E` (energy unit).
pub const E_RAW: i64 = 65_536;
/// Raw Q16.16 units in one `q` (matter quantum).
pub const Q_RAW: i64 = 65_536;

/// Potential of `N` in `u` per `q`.
pub const POTENTIAL_N_U_PER_Q: i64 = 0;
/// Potential of `F` in `u` per `q`.
pub const POTENTIAL_F_U_PER_Q: i64 = 64;
/// Potential of `B` in `u` per `q`.
pub const POTENTIAL_B_U_PER_Q: i64 = 48;
/// Potential of `M` in `u` per `q`.
pub const POTENTIAL_M_U_PER_Q: i64 = 48;
/// Potential of `D` in `u` per `q`.
pub const POTENTIAL_D_U_PER_Q: i64 = 48;
/// Potential of `X` in `u` per `q`.
pub const POTENTIAL_X_U_PER_Q: i64 = 32;

/// Converts `u` to raw Q16.16 energy (saturating on overflow is not expected
/// for realistic values; arithmetic is exact within `i64`).
pub const fn u_to_raw(u: i64) -> i64 {
    u.saturating_mul(U_RAW)
}

/// Converts `q` to raw Q16.16 matter.
pub const fn q_to_raw(q: i64) -> i64 {
    q.saturating_mul(Q_RAW)
}

/// Converts `u` to raw Q16.16 stored as `i32` (helper for default configs).
pub const fn u_raw(u: i32) -> i32 {
    (u as i64 * U_RAW) as i32
}

/// Converts `q` to raw Q16.16 stored as `i32` (helper for default configs).
pub const fn q_raw(q: i32) -> i32 {
    (q as i64 * Q_RAW) as i32
}

/// Raw energy (Q16.16) to integer `u`, truncating toward zero.
pub const fn raw_to_u_floor(raw: i64) -> i64 {
    raw / U_RAW
}

/// Chemical potential in raw Q16.16 energy for `amount_raw` matter.
///
/// The result is integer-truncated toward zero. For whole `q` amounts the
/// result equals `q * potential_u_per_q * U_RAW`.
pub const fn potential_raw(amount_raw: i64, potential_u_per_q: i64) -> i64 {
    potential_from_weighted_matter(amount_raw as i128 * potential_u_per_q as i128)
}

/// Converts `sum(amount_raw * potential_u_per_q)` to raw chemical energy.
/// Round the aggregate once so moving fractional amounts between pools of
/// equal potential (B, M and D) never creates or removes energy.
pub const fn potential_from_weighted_matter(weighted_matter: i128) -> i64 {
    let value = weighted_matter / ((Q_RAW / U_RAW) as i128);
    if value > i64::MAX as i128 {
        i64::MAX
    } else if value < i64::MIN as i128 {
        i64::MIN
    } else {
        value as i64
    }
}

#[cfg(test)]
#[path = "../tests/unit/units.rs"]
mod tests;
