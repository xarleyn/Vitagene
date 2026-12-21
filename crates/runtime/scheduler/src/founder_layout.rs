//! Deterministic, genome-independent founder placement at tick zero.

use vitagene_core::{Fx, Vec2};
use vitagene_physics::radius_from_components;

use crate::{SimConfig, SimError};

/// The scheduler's coordinate type for shared scenario loaders.
pub type FounderPosition = Vec2;

const SHOALS: u32 = 4;
// Match the upper bound for an MCP reset, before allocating any positions.
const MAX_SHOAL_FOUNDERS: u32 = u16::MAX as u32;
// A 512-unit axis puts each center 80 units away from the world's midpoint.
const CENTER_OFFSET_NUMERATOR: i64 = 5;
const CENTER_OFFSET_DENOMINATOR: i64 = 32;

fn shape(count: u32) -> (u32, u32) {
    let columns = count.saturating_sub(1).isqrt() + 1;
    (columns, count.div_ceil(columns))
}

/// Share the original row-major lattice and its rounding with all presets.
/// At most 65_536 rows or columns times an i32 spacing fit comfortably in i64.
pub(crate) fn centered_lattice(
    count: u32,
    extent: Vec2,
    spacing: Fx,
) -> impl Iterator<Item = Vec2> {
    let (columns, rows) = shape(count);
    let step = i64::from(spacing.raw());
    let origin = |extent: Fx, slots: u32| {
        (i64::from(extent.raw()) - i64::from(slots.saturating_sub(1)) * step) / 2
    };
    let left = origin(extent.x, columns);
    let top = origin(extent.y, rows);
    let coordinate = move |start: i64, index: u32| {
        let raw = start + i64::from(index) * step;
        Fx::from_raw(raw.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32)
    };
    (0..count).map(move |i| Vec2::new(coordinate(left, i % columns), coordinate(top, i / columns)))
}

/// Place up to four contiguous blocks of slots in (-,-), (+,-), (-,+),
/// (+,+) order. Earlier blocks receive the remainder. No world allocation,
/// normalization, random draws or dependence on genome contents is needed.
pub fn four_shoals(config: &SimConfig) -> Result<Vec<FounderPosition>, SimError> {
    config.validate()?;
    let count = config.initial_cells;
    if !(1..=MAX_SHOAL_FOUNDERS).contains(&count) {
        return Err(SimError::Invariant(
            "four_shoals requires 1..=65535 initial cells",
        ));
    }
    let size = config.world.world_size();
    let spacing = config.initial_spacing;
    let radius = radius_from_components(
        Fx::from_raw(config.cell.initial_biomass_raw),
        Fx::from_raw(config.cell.initial_membrane_raw),
        &config.physics,
    );
    let diameter = 2 * i64::from(radius.raw());
    let largest = count.div_ceil(SHOALS);
    if largest > 1 && i64::from(spacing.raw()) < diameter {
        return Err(SimError::Invariant(
            "four_shoals spacing is smaller than the founder diameter",
        ));
    }
    // Reserve a radius on either side of every block, also across a torus
    // seam. Odd spans round the inner gap up and the outer margin down.
    let offset = |extent: Fx, slots: u32, both_sides: bool| {
        let extent = i64::from(extent.raw());
        let span = i64::from(slots - 1) * i64::from(spacing.raw()) + diameter;
        let min = if both_sides { (span + 1) / 2 } else { 0 };
        if extent < span + 2 * min {
            return Err(SimError::Invariant(
                "four_shoals cannot fit the founders at this spacing and world size",
            ));
        }
        let target = extent * CENTER_OFFSET_NUMERATOR / CENTER_OFFSET_DENOMINATOR;
        Ok(Fx::from_raw(target.clamp(min, (extent - span) / 2) as i32))
    };
    let (columns, rows) = shape(largest);
    let x = offset(size.x, columns, count >= 2)?;
    let y = offset(size.y, rows, count >= 3)?;
    let mut positions = Vec::with_capacity(count as usize);
    for (index, shift) in [(-x, -y), (x, -y), (-x, y), (x, y)].into_iter().enumerate() {
        let slots = count / SHOALS + u32::from((index as u32) < count % SHOALS);
        let shift = Vec2::new(shift.0, shift.1);
        positions.extend(centered_lattice(slots, size, spacing).map(|p| p + shift));
    }
    Ok(positions)
}
