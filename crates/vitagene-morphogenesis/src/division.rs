//! Minimal deterministic division placement and daughter spawning.

use vitagene_core::{CellId, Fx, Vec2};
use vitagene_physics::PhysicsBody;
use vitagene_world::{Boundary, World};

use crate::attach::MorphogenesisError;
use crate::config::MorphogenesisConfig;

/// Fixed Q16.16 unit-ish direction table at 22.5-degree steps (no runtime
/// platform `sin`/`cos`). Index 0 points along +X; indices increase
/// counter-clockwise in world coordinates (Y up).
pub const DIVISION_DIRECTIONS: [Vec2; 16] = [
    Vec2::new(Fx::from_raw(65_536), Fx::from_raw(0)),
    Vec2::new(Fx::from_raw(60_547), Fx::from_raw(25_080)),
    Vec2::new(Fx::from_raw(46_341), Fx::from_raw(46_341)),
    Vec2::new(Fx::from_raw(25_080), Fx::from_raw(60_547)),
    Vec2::new(Fx::from_raw(0), Fx::from_raw(65_536)),
    Vec2::new(Fx::from_raw(-25_080), Fx::from_raw(60_547)),
    Vec2::new(Fx::from_raw(-46_341), Fx::from_raw(46_341)),
    Vec2::new(Fx::from_raw(-60_547), Fx::from_raw(25_080)),
    Vec2::new(Fx::from_raw(-65_536), Fx::from_raw(0)),
    Vec2::new(Fx::from_raw(-60_547), Fx::from_raw(-25_080)),
    Vec2::new(Fx::from_raw(-46_341), Fx::from_raw(-46_341)),
    Vec2::new(Fx::from_raw(-25_080), Fx::from_raw(-60_547)),
    Vec2::new(Fx::from_raw(0), Fx::from_raw(-65_536)),
    Vec2::new(Fx::from_raw(25_080), Fx::from_raw(-60_547)),
    Vec2::new(Fx::from_raw(46_341), Fx::from_raw(-46_341)),
    Vec2::new(Fx::from_raw(60_547), Fx::from_raw(-25_080)),
];

/// Outcome of searching the 16 deterministic division directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DivisionPlacement {
    /// A free spawn position was found; the caller may execute division.
    Ready {
        /// Daughter spawn position (normalized on toroidal worlds).
        position: Vec2,
        /// Direction table index used (0..16).
        direction_index: u8,
    },
    /// No direction had a free position; the parent must remain `Ready`
    /// (division is not executed and no state is changed).
    NoSpace,
}

/// Returns the 16-direction vector for `index` (wraps modulo 16).
pub const fn division_direction(index: u8) -> Vec2 {
    DIVISION_DIRECTIONS[(index % 16) as usize]
}

/// Deterministic replication direction derived from the parent cell ID.
pub fn default_replication_direction(parent: CellId) -> u8 {
    let mut z = parent.raw().wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z & 15) as u8
}

/// Plans a deterministic daughter spawn position for division.
///
/// The search starts at `preferred_direction` (or the deterministic
/// replication direction derived from `parent_id`) and checks all 16 fixed
/// directions. Candidate position is
/// `parent_pos + direction * (parent_radius_after + daughter_radius + gap)`.
/// On a torus the candidate wraps; in a walled world it must lie inside the
/// world rectangle. A candidate is rejected if it overlaps any other alive
/// body (`distance < r_other + daughter_radius`); touching is allowed.
/// Returns [`DivisionPlacement::NoSpace`] if all 16 directions are blocked;
/// this function never mutates the parent, so the parent stays `Ready`.
pub fn plan_division_spawn(
    world: &World,
    bodies: &[PhysicsBody],
    parent_id: CellId,
    parent_radius_after: Fx,
    daughter_radius: Fx,
    preferred_direction: Option<u8>,
    config: &MorphogenesisConfig,
) -> Result<DivisionPlacement, MorphogenesisError> {
    config.validate()?;
    if parent_radius_after <= Fx::ZERO || daughter_radius <= Fx::ZERO {
        return Err(MorphogenesisError::InvalidBody {
            id: parent_id,
            field: "division_radius",
        });
    }
    let parent = bodies
        .iter()
        .find(|body| body.id == parent_id)
        .ok_or(MorphogenesisError::UnknownCell(parent_id))?;
    if !parent.alive {
        return Err(MorphogenesisError::UnknownCell(parent_id));
    }
    let start = preferred_direction
        .map(|index| index % 16)
        .unwrap_or_else(|| default_replication_direction(parent_id));
    let spawn_distance = parent_radius_after
        .saturating_add(daughter_radius)
        .saturating_add(config.division_spawn_gap);
    let extent = world.world_size();
    let extent_x = i128::from(extent.x.raw());
    let extent_y = i128::from(extent.y.raw());

    for step in 0..16u8 {
        let direction_index = (start + step) % 16;
        let direction = DIVISION_DIRECTIONS[direction_index as usize];
        let offset = Vec2::new(
            direction.x.saturating_mul(spawn_distance),
            direction.y.saturating_mul(spawn_distance),
        );
        let raw_x = i128::from(parent.pos.x.raw()) + i128::from(offset.x.raw());
        let raw_y = i128::from(parent.pos.y.raw()) + i128::from(offset.y.raw());
        if raw_x > i128::from(i32::MAX)
            || raw_x < i128::from(i32::MIN)
            || raw_y > i128::from(i32::MAX)
            || raw_y < i128::from(i32::MIN)
        {
            continue;
        }
        let candidate_raw = Vec2::new(Fx::from_raw(raw_x as i32), Fx::from_raw(raw_y as i32));
        if world.boundary() == Boundary::Walled
            && (raw_x < 0 || raw_y < 0 || raw_x > extent_x || raw_y > extent_y)
        {
            continue;
        }
        let candidate = world.normalize_position(candidate_raw);
        if candidate_overlaps_other(world, bodies, parent_id, candidate, daughter_radius) {
            continue;
        }
        return Ok(DivisionPlacement::Ready {
            position: candidate,
            direction_index,
        });
    }
    Ok(DivisionPlacement::NoSpace)
}

fn candidate_overlaps_other(
    world: &World,
    bodies: &[PhysicsBody],
    parent_id: CellId,
    candidate: Vec2,
    daughter_radius: Fx,
) -> bool {
    for other in bodies {
        if !other.alive || other.id == parent_id {
            continue;
        }
        let delta = world.min_image_delta(candidate, other.pos);
        let dx = delta.x.raw() as i128;
        let dy = delta.y.raw() as i128;
        let d_sq = dx * dx + dy * dy;
        let min_r = other.radius.saturating_add(daughter_radius);
        let r_raw = min_r.raw() as i128;
        if r_raw > 0 && d_sq < r_raw * r_raw {
            return true;
        }
    }
    false
}

/// Creates the daughter's physics body at a planned spawn position.
///
/// The daughter starts alive at rest with zero remainders. No bonds are
/// created automatically: any bond must be established through the normal
/// mutual `ATTACH` flow.
pub fn spawn_daughter_body(
    daughter_id: CellId,
    position: Vec2,
    daughter_radius: Fx,
    daughter_mass: Fx,
) -> PhysicsBody {
    PhysicsBody::new(daughter_id, position, daughter_radius, daughter_mass)
}
