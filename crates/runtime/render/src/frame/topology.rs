//! Shortest paths inside one displayed copy of a periodic world.

use crate::fx::{FxWorldSize, toroidal_wrap_delta};
use crate::math::{Vec2, lerp_f32};

pub(crate) fn wrap(p: Vec2, size: FxWorldSize) -> Vec2 {
    let axis = |v: f32, period: f32| {
        if (0.0..period).contains(&v) {
            return v;
        }
        let wrapped = v.rem_euclid(period);
        // A tiny negative remainder can round up to the period.
        if wrapped >= period { 0.0 } else { wrapped }
    };
    Vec2::new(axis(p.x, size.width), axis(p.y, size.height))
}

pub(crate) fn shortest(a: Vec2, b: Vec2, size: FxWorldSize) -> Vec2 {
    let direct = Vec2::new(b.x - a.x, b.y - a.y);
    if direct.x.abs() < size.width * 0.5 && direct.y.abs() < size.height * 0.5 {
        return direct;
    }
    let mut delta = toroidal_wrap_delta(a, b, size).unwrap_or(direct);
    // Physics uses the positive displacement on an exact half-period tie.
    if delta.x == -size.width * 0.5 {
        delta.x = -delta.x;
    }
    if delta.y == -size.height * 0.5 {
        delta.y = -delta.y;
    }
    delta
}

pub(super) fn position(
    previous: Option<Vec2>,
    current: Vec2,
    alpha: f32,
    torus: Option<FxWorldSize>,
) -> Vec2 {
    let Some(size) = torus else {
        return previous.map_or(current, |p| {
            Vec2::new(
                lerp_f32(p.x, current.x, alpha),
                lerp_f32(p.y, current.y, alpha),
            )
        });
    };
    let current = wrap(current, size);
    let Some(previous) = previous else {
        return current;
    };
    let from = wrap(previous, size);
    let delta = shortest(from, current, size);
    wrap(
        Vec2::new(from.x + alpha * delta.x, from.y + alpha * delta.y),
        size,
    )
}

/// One shortest segment can cross each axis at most once. Split in time
/// order, translating the remaining path at each edge, including corners.
pub(crate) fn bond_segments(a: Vec2, b: Vec2, size: FxWorldSize, mut emit: impl FnMut(Vec2, Vec2)) {
    let d = shortest(a, b, size);
    let crossing = |from: f32, to: f32, delta: f32, period: f32| {
        if to < from && delta > 0.0 {
            (((period - from) / delta).clamp(0.0, 1.0), -period)
        } else if to > from && delta < 0.0 {
            ((-from / delta).clamp(0.0, 1.0), period)
        } else {
            (1.0, 0.0)
        }
    };
    let (tx, sx) = crossing(a.x, b.x, d.x, size.width);
    let (ty, sy) = crossing(a.y, b.y, d.y, size.height);
    if sx == 0.0 && sy == 0.0 {
        emit(a, b);
        return;
    }

    let mut start = a;
    let mut offset = Vec2::ZERO;
    let mut cuts = [(tx, Vec2::new(sx, 0.0)), (ty, Vec2::new(0.0, sy))];
    if tx > ty {
        cuts.swap(0, 1);
    } else if tx == ty {
        cuts = [(tx, Vec2::new(sx, sy)), (ty, Vec2::ZERO)];
    }
    for (t, shift) in cuts {
        if shift == Vec2::ZERO {
            continue;
        }
        let edge = |value: f32, shift: f32, period: f32, end: f32| {
            if shift < 0.0 {
                period
            } else if shift > 0.0 {
                0.0
            } else if t == 1.0 {
                end
            } else {
                value.clamp(0.0, period)
            }
        };
        let stop = Vec2::new(
            edge(a.x + t * d.x + offset.x, shift.x, size.width, b.x),
            edge(a.y + t * d.y + offset.y, shift.y, size.height, b.y),
        );
        if start != stop {
            emit(start, stop);
        }
        offset.x += shift.x;
        offset.y += shift.y;
        start = Vec2::new(stop.x + shift.x, stop.y + shift.y);
    }
    if start != b {
        emit(start, b);
    }
}
