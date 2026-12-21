//! Bond overlay honesty and directional event geometry.
//!
//! `SimFrameV1` v1 carries `FrameBondV1` endpoints as cell centers, `strain`
//! (not physical force/tension) and no `EMIT`/`RECEIVE`/`TRANSFER` DTOs.
//! This module keeps availability explicit and provides deterministic
//! directional geometry for the moment those DTOs exist:
//! - tension is `clamp(|F| / F_break)` only with real `F` and `F_break`;
//! - the strain-derived strength is a visual estimate, never tension;
//! - signal pulses and transport chevrons are direction-aware and only shown
//!   when a directional event is supplied.

use crate::math::Vec2;

/// Human-readable availability of each bond visual channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BondOverlayAvailability {
    pub endpoints: &'static str,
    pub tension: &'static str,
    pub signal: &'static str,
    pub transport: &'static str,
}

impl BondOverlayAvailability {
    /// Deterministic lines for the inspector legend.
    pub fn lines(&self) -> [&'static str; 4] {
        [self.endpoints, self.tension, self.signal, self.transport]
    }
}

/// Tension ratio `clamp(|F| / F_break)`; `None` when `F_break` is invalid.
pub fn bond_tension_ratio(force_raw: i32, f_break_raw: i32) -> Option<f32> {
    if f_break_raw <= 0 {
        return None;
    }
    let ratio = f64::from(force_raw).abs() / f64::from(f_break_raw);
    if !ratio.is_finite() {
        return None;
    }
    Some((ratio as f32).clamp(0.0, 1.0))
}

/// Computes honest availability strings for bond visuals.
pub fn bond_overlay_availability(
    has_attachment_points: bool,
    force_raw: Option<i32>,
    f_break_raw: Option<i32>,
    has_signal_event: bool,
    has_transfer_event: bool,
) -> BondOverlayAvailability {
    let endpoints = if has_attachment_points {
        "endpoints: attachment points supplied by frame DTO"
    } else {
        "endpoints: cell centers (attachment points Unavailable in v1 FrameBondV1)"
    };
    let tension = match (force_raw, f_break_raw) {
        (Some(_), Some(f_break)) if f_break > 0 => {
            "tension: |F| / F_break available from force DTO"
        }
        _ => {
            "tension: Unavailable (no force F / F_break; strain-based strength is a visual estimate, not tension)"
        }
    };
    let signal = if has_signal_event {
        "signal: directional EMIT/RECEIVE event available"
    } else {
        "signal: Unavailable (no EMIT/RECEIVE event DTO in v1)"
    };
    let transport = if has_transfer_event {
        "transport: directional TRANSFER event available"
    } else {
        "transport: Unavailable (no TRANSFER event DTO in v1)"
    };
    BondOverlayAvailability {
        endpoints,
        tension,
        signal,
        transport,
    }
}

/// Deterministic chevron/arrow positions along `a -> b` for transport flow.
///
/// `count` is clamped to `1..=8`; positions are evenly spaced strictly inside
/// the segment so endpoints remain readable. A degenerate segment yields no
/// positions.
pub fn directional_chevron_points(a: Vec2, b: Vec2, count: usize) -> Vec<Vec2> {
    let count = count.clamp(1, 8);
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = (dx * dx + dy * dy).sqrt();
    if !len.is_finite() || len <= f32::EPSILON {
        return Vec::new();
    }
    (0..count)
        .map(|index| {
            let t = (index as f32 + 1.0) / (count as f32 + 1.0);
            Vec2::new(a.x + dx * t, a.y + dy * t)
        })
        .collect()
}

/// Position of a discrete signal pulse at `progress` (`0 = a`, `1 = b`).
pub fn signal_pulse_point(a: Vec2, b: Vec2, progress: f32) -> Vec2 {
    let t = if progress.is_finite() {
        progress.clamp(0.0, 1.0)
    } else {
        0.0
    };
    Vec2::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
}

/// Three-point arrowhead at `at`, pointing along `a -> b`.
///
/// Returns `None` for a degenerate segment; callers then skip the marker
/// instead of inventing a direction.
pub fn arrowhead_points(a: Vec2, b: Vec2, at: Vec2, size: f32) -> Option<[Vec2; 3]> {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = (dx * dx + dy * dy).sqrt();
    if !len.is_finite() || len <= f32::EPSILON || !size.is_finite() || size <= 0.0 {
        return None;
    }
    let ux = dx / len;
    let uy = dy / len;
    let px = -uy;
    let py = ux;
    let base = Vec2::new(at.x - ux * size, at.y - uy * size);
    let half = size * 0.5;
    Some([
        at,
        Vec2::new(base.x + px * half, base.y + py * half),
        Vec2::new(base.x - px * half, base.y - py * half),
    ])
}
