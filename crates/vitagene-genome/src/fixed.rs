//! Deterministic parsing and formatting of Q16.16 fixed-point literals.
//!
//! Assembly literals may be integers (`20`) or decimal fractions (`0.8`).
//! Parsing is done with integer arithmetic only (no floating point) so the
//! result is identical on every platform.

use crate::isa::Q16_ONE;

/// Error returned when a text literal cannot be represented as Q16.16.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FixedParseError {
    /// Input was empty or contained unsupported characters.
    #[error("empty or malformed fixed-point literal `{0}`")]
    Malformed(String),
    /// Too many fractional digits were supplied.
    #[error("too many fractional digits in `{0}` (max 16)")]
    TooManyFractionDigits(String),
    /// Value lies outside the signed Q16.16 range.
    #[error("value `{0}` does not fit in Q16.16")]
    Overflow(String),
}

/// Parse a decimal literal into a signed Q16.16 raw value.
///
/// Accepts an optional sign, decimal digits, and an optional fractional part
/// with up to 16 digits. Values are rounded half away from zero.
pub fn parse_q16(text: &str) -> Result<i32, FixedParseError> {
    let s = text.trim();
    if s.is_empty() {
        return Err(FixedParseError::Malformed(text.to_string()));
    }
    let (negative, rest) = match s.as_bytes()[0] {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    if rest.is_empty() {
        return Err(FixedParseError::Malformed(text.to_string()));
    }

    let mut parts = rest.split('.');
    let int_part = parts.next().unwrap_or("");
    let frac_part = parts.next();
    if parts.next().is_some() {
        return Err(FixedParseError::Malformed(text.to_string()));
    }
    if int_part.is_empty() && frac_part.is_none() {
        return Err(FixedParseError::Malformed(text.to_string()));
    }
    if !int_part.bytes().all(|b| b.is_ascii_digit()) {
        return Err(FixedParseError::Malformed(text.to_string()));
    }
    let frac_str = frac_part.unwrap_or("");
    if frac_part.is_some() && frac_str.is_empty() {
        return Err(FixedParseError::Malformed(text.to_string()));
    }
    if !frac_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(FixedParseError::Malformed(text.to_string()));
    }
    // Trim trailing zeros so exact 16-digit outputs are accepted, and reject
    // anything still longer than 16 fractional digits.
    let frac_trimmed = frac_str.trim_end_matches('0');
    if frac_trimmed.len() > 16 {
        return Err(FixedParseError::TooManyFractionDigits(text.to_string()));
    }
    let frac_digits = frac_trimmed.len();

    let int_val: i128 = if int_part.is_empty() {
        0
    } else {
        int_part
            .parse::<i128>()
            .map_err(|_| FixedParseError::Overflow(text.to_string()))?
    };
    let frac_val: i128 = if frac_digits == 0 {
        0
    } else {
        frac_trimmed
            .parse::<i128>()
            .map_err(|_| FixedParseError::Malformed(text.to_string()))?
    };
    let ten_pow: i128 = 10_i128.pow(frac_digits as u32);

    // magnitude_q16 = int_val * 65536 + round_half_up(frac_val * 65536 / 10^d)
    let int_scaled = int_val
        .checked_mul(Q16_ONE as i128)
        .ok_or_else(|| FixedParseError::Overflow(text.to_string()))?;
    let frac_scaled = if frac_digits == 0 {
        0
    } else {
        let num = frac_val
            .checked_mul(Q16_ONE as i128)
            .ok_or_else(|| FixedParseError::Overflow(text.to_string()))?;
        (num + ten_pow / 2) / ten_pow
    };
    let magnitude = int_scaled
        .checked_add(frac_scaled)
        .ok_or_else(|| FixedParseError::Overflow(text.to_string()))?;

    let signed = if negative { -magnitude } else { magnitude };
    if signed < i32::MIN as i128 || signed > i32::MAX as i128 {
        return Err(FixedParseError::Overflow(text.to_string()));
    }
    Ok(signed as i32)
}

/// Format a Q16.16 raw value as a deterministic decimal literal.
///
/// The formatter first attempts a short decimal (up to 6 fractional digits)
/// that round-trips through [`parse_q16`] to the same raw value; otherwise it
/// emits the exact terminating decimal (at most 16 fractional digits).
pub fn format_q16(value: i32) -> String {
    format_q16_inner(value).unwrap_or_else(|| value.to_string())
}

fn format_q16_inner(value: i32) -> Option<String> {
    let negative = value < 0;
    let magnitude = (value as i64).unsigned_abs();

    for digits in 0..=6u32 {
        let scale = 10_i64.pow(digits);
        let scaled = (magnitude as i128 * scale as i128 + (Q16_ONE as i128) / 2) / Q16_ONE as i128;
        let candidate = format_scaled(scaled as u64, digits, negative);
        if parse_q16(&candidate).ok() == Some(value) {
            return Some(candidate);
        }
    }

    // Exact terminating decimal: remainder / 2^16 expanded to 16 decimal places.
    let mut frac = magnitude & 0xFFFF;
    let mut digits = String::with_capacity(16);
    for _ in 0..16 {
        frac *= 10;
        let digit = frac >> 16;
        digits.push(char::from(b'0' + digit as u8));
        frac &= 0xFFFF;
    }
    while digits.ends_with('0') {
        digits.pop();
    }
    let int_part = magnitude >> 16;
    let candidate = if digits.is_empty() {
        format!("{}{}", if negative { "-" } else { "" }, int_part)
    } else {
        format!("{}{}.{}", if negative { "-" } else { "" }, int_part, digits)
    };
    if parse_q16(&candidate).ok() == Some(value) {
        Some(candidate)
    } else {
        None
    }
}

fn format_scaled(scaled: u64, digits: u32, negative: bool) -> String {
    let scale = 10_u64.pow(digits);
    let int_part = scaled / scale;
    let frac_part = scaled % scale;
    let sign = if negative && scaled != 0 { "-" } else { "" };
    if digits == 0 || frac_part == 0 {
        format!("{sign}{int_part}")
    } else {
        let mut frac = format!("{frac_part:0width$}", width = digits as usize);
        while frac.ends_with('0') {
            frac.pop();
        }
        format!("{sign}{int_part}.{frac}")
    }
}
