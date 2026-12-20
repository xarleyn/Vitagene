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

/// Raw Q16.16 value of one full revolution in cell headings.
pub const HEADING_FULL_TURN_RAW: i32 = 65_536;
/// Number of fixed division/heading directions.
pub const DIVISION_DIRECTION_COUNT: u8 = 16;

/// Returns the 16-direction vector for `index` (wraps modulo 16).
pub const fn division_direction(index: u8) -> Vec2 {
    DIVISION_DIRECTIONS[(index % 16) as usize]
}

/// Authoritative cell polarity/axis convenience view: a Q16.16 heading
/// (`1.0 = 65_536 = full revolution`) and its deterministic 16-direction
/// index. The heading itself remains stored in the scheduler's authoritative
/// `headings` map (hashed and snapshotted).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CellPolarity {
    /// Heading in raw Q16.16 turns.
    pub heading_raw: i32,
    /// Direction table index `0..16` derived from the heading.
    pub direction_index: u8,
}

impl CellPolarity {
    /// Builds a polarity view from a Q16.16 heading.
    pub const fn from_heading(heading_raw: i32) -> Self {
        Self {
            heading_raw,
            direction_index: heading_direction_index(heading_raw),
        }
    }

    /// Builds a polarity view pointing along a 16-direction index.
    pub const fn from_direction_index(index: u8) -> Self {
        let heading_raw = heading_for_direction_index(index);
        Self {
            heading_raw,
            direction_index: index % DIVISION_DIRECTION_COUNT,
        }
    }
}

/// Direction table index `0..16` for a Q16.16 heading (same convention as
/// `MOVE`/`ROTATE`/`THRUST`).
pub const fn heading_direction_index(heading_raw: i32) -> u8 {
    ((heading_raw >> 12) & 15) as u8
}

/// Canonical Q16.16 heading for a 16-direction index (`index` wraps modulo 16).
pub const fn heading_for_direction_index(index: u8) -> i32 {
    (index % DIVISION_DIRECTION_COUNT) as i32
        * (HEADING_FULL_TURN_RAW / DIVISION_DIRECTION_COUNT as i32)
}

/// Chooses the deterministic 16-direction index most aligned with the local
/// vector `(dx, dy)`. Zero vectors map to direction `0`; ties keep the lowest
/// index (matching nearest-direction sensing).
pub fn direction_from_vector(dx: i32, dy: i32) -> u8 {
    let mut best_index = 0u8;
    let mut best_score = i64::MIN;
    for (index, dir) in DIVISION_DIRECTIONS.iter().enumerate() {
        let score = i64::from(dx) * i64::from(dir.x.raw()) + i64::from(dy) * i64::from(dir.y.raw());
        if score > best_score {
            best_score = score;
            best_index = index as u8;
        }
    }
    best_index
}

/// Deterministic replication direction derived from the parent cell ID.
pub fn default_replication_direction(parent: CellId) -> u8 {
    let mut z = parent.raw().wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z & 15) as u8
}

/// Plans a deterministic daughter spawn position with the historical
/// geometry of rules 1 and 2. For checked placement use [`DivisionSearch`].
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
    DivisionSearch {
        parent_id,
        parent_radius_after,
        daughter_radius,
        preferred_direction,
        check_parent_clearance: false,
    }
    .plan_linear(world, bodies, config)
}

/// One search, with the same fixed-point geometry for the linear reference
/// and the scheduler's spatial index. No mutation or random sampling.
#[derive(Debug, Clone, Copy)]
pub struct DivisionSearch {
    pub parent_id: CellId,
    pub parent_radius_after: Fx,
    pub daughter_radius: Fx,
    pub preferred_direction: Option<u8>,
    /// Check the final, normalized position against the post-split parent.
    /// Rules 1 and 2 historically assumed the initial offset was enough.
    pub check_parent_clearance: bool,
}

impl DivisionSearch {
    /// Linear reference, including all live bodies other than the parent.
    pub fn plan_linear(
        self,
        world: &World,
        bodies: &[PhysicsBody],
        config: &MorphogenesisConfig,
    ) -> Result<DivisionPlacement, MorphogenesisError> {
        let parent = bodies.iter().find(|body| body.id == self.parent_id);
        self.plan_with(world, parent, config, |candidate| {
            candidate_overlaps_other(
                world,
                bodies,
                self.parent_id,
                candidate,
                self.daughter_radius,
            )
        })
    }

    /// The predicate checks other live bodies only. The parent has its new
    /// radius for this calculation, even though the split has not yet run.
    pub fn plan_with(
        self,
        world: &World,
        parent: Option<&PhysicsBody>,
        config: &MorphogenesisConfig,
        mut overlaps_other: impl FnMut(Vec2) -> bool,
    ) -> Result<DivisionPlacement, MorphogenesisError> {
        let Self {
            parent_id,
            parent_radius_after,
            daughter_radius,
            preferred_direction,
            check_parent_clearance,
        } = self;
        config.validate()?;
        if parent_radius_after <= Fx::ZERO || daughter_radius <= Fx::ZERO {
            return Err(MorphogenesisError::InvalidBody {
                id: parent_id,
                field: "division_radius",
            });
        }
        let parent = parent
            .filter(|body| body.id == parent_id && body.alive)
            .ok_or(MorphogenesisError::UnknownCell(parent_id))?;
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
            if check_parent_clearance {
                let delta = world.min_image_delta(parent.pos, candidate);
                let dx = i128::from(delta.x.raw());
                let dy = i128::from(delta.y.raw());
                let radii =
                    i128::from(parent_radius_after.raw()) + i128::from(daughter_radius.raw());
                if dx * dx + dy * dy < radii * radii {
                    continue;
                }
            }
            if overlaps_other(candidate) {
                continue;
            }
            return Ok(DivisionPlacement::Ready {
                position: candidate,
                direction_index,
            });
        }
        Ok(DivisionPlacement::NoSpace)
    }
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
