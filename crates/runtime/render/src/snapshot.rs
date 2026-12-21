//! Input snapshot model consumed by `build_view_frame`.
//!
//! These types are deliberately independent from both GPUI and the simulation
//! crates' ECS memory. The desktop app (or `SimBridge` in the future) converts
//! simulation frames into `RenderCell`/`RenderBond`/`RenderFieldLayer` records.
//!
//! Fixed-point conversion:
//! - `RenderCell::x`, `y` and `radius` are **Q16.16 world units**.
//! - `RenderCell::energy` is **Q16.16 normalized energy**, where `65536` = `1.0`.
//! - `RenderBond::strength` is **Q16.16 normalized strength**, `65536` = `1.0`.
//!
//! Use [`crate::fixed_from_f32`] / [`crate::fixed_to_f32`] (or the helper
//! constructors on the types) to convert at the boundary.

use crate::math::{Vec2, WorldRect, fixed_from_f32, fixed_to_f32};
use crate::phenotype_visual::PhenotypeVisual;

/// A cell as seen by the renderer.
///
/// Positions and radius use Q16.16 world units; `energy` uses Q16.16 normalized
/// units (`0` = empty, `FIXED_ONE` = full).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RenderCell {
    pub id: u64,
    pub x: i32,
    pub y: i32,
    pub radius: i32,
    pub kind: u16,
    pub energy: i32,
    /// Cell heading in Q16.16 radians (world y-up); `0` when unknown. Used by
    /// the Rod membrane shape.
    pub orientation_q16_16: i32,
    /// Derived visual phenotype (`PHN1`/`VisualPhenotypeV1`) when available.
    pub phenotype: Option<PhenotypeVisual>,
}

impl RenderCell {
    /// Builds a cell from `f32` world/energy values, converting to Q16.16.
    pub fn from_world(id: u64, x: f32, y: f32, radius: f32, kind: u16, energy: f32) -> Self {
        Self {
            id,
            x: crate::math::fixed_from_f32(x),
            y: crate::math::fixed_from_f32(y),
            radius: crate::math::fixed_from_f32(radius),
            kind,
            energy: crate::math::fixed_from_f32(energy.clamp(0.0, 1.0)),
            orientation_q16_16: 0,
            phenotype: None,
        }
    }

    /// Attaches a cell heading in radians (Q16.16 encoded).
    #[must_use]
    pub fn with_orientation_rad(mut self, orientation_rad: f32) -> Self {
        self.orientation_q16_16 = crate::math::fixed_from_f32(orientation_rad);
        self
    }

    /// Attaches derived visual phenotype data.
    #[must_use]
    pub fn with_phenotype(mut self, phenotype: Option<PhenotypeVisual>) -> Self {
        self.phenotype = phenotype;
        self
    }

    /// Cell heading in radians (world y-up).
    #[inline]
    pub fn orientation_rad(&self) -> f32 {
        let value = crate::math::fixed_to_f32(self.orientation_q16_16);
        if value.is_finite() { value } else { 0.0 }
    }

    /// Interpolated world position in `f32` world units.
    #[inline]
    pub fn world_position(&self) -> Vec2 {
        Vec2::new(fixed_to_f32(self.x), fixed_to_f32(self.y))
    }

    /// World radius in `f32` world units.
    #[inline]
    pub fn world_radius(&self) -> f32 {
        fixed_to_f32(self.radius).max(0.0)
    }

    /// Normalized energy clamped to `0.0..=1.0`.
    #[inline]
    pub fn energy_norm(&self) -> f32 {
        fixed_to_f32(self.energy).clamp(0.0, 1.0)
    }
}

/// A connection between two cells (`a` and `b` reference [`RenderCell::id`]).
///
/// `signal` is an opaque palette/type selector (the renderer keeps it for the
/// UI); `strength` is Q16.16 normalized strength (`0` = none, `FIXED_ONE` = full).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RenderBond {
    pub id: u64,
    pub a: u64,
    pub b: u64,
    pub signal: u16,
    pub strength: i32,
}

impl RenderBond {
    /// Builds a bond from an `f32` strength, converting to Q16.16.
    pub fn from_strength(id: u64, a: u64, b: u64, signal: u16, strength: f32) -> Self {
        Self {
            id,
            a,
            b,
            signal,
            strength: crate::math::fixed_from_f32(strength.clamp(0.0, 1.0)),
        }
    }

    /// Normalized strength clamped to `0.0..=1.0`.
    #[inline]
    pub fn strength_norm(&self) -> f32 {
        fixed_to_f32(self.strength).clamp(0.0, 1.0)
    }
}

/// Display scale for field-layer values (docs/06).
///
/// `Absolute` is the default for stage A; `Relative` and `Log` are reserved
/// for future visualization modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FieldScale {
    #[default]
    Absolute,
    Relative,
    Log,
}

/// Raw value range of a field layer in Q16.16 fixed point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FieldRange {
    /// Minimum raw value in Q16.16 fixed point.
    pub min: i32,
    /// Maximum raw value in Q16.16 fixed point.
    pub max: i32,
}

impl FieldRange {
    /// Builds a range from raw Q16.16 bounds.
    pub const fn new(min: i32, max: i32) -> Self {
        Self { min, max }
    }

    /// Builds a range from `f32` raw bounds, converting to Q16.16.
    pub fn from_f32(min: f32, max: f32) -> Self {
        Self {
            min: fixed_from_f32(min),
            max: fixed_from_f32(max),
        }
    }

    /// Returns `true` when the range is ordered (`min <= max`).
    #[inline]
    pub fn is_valid(self) -> bool {
        self.min <= self.max
    }
}

/// Low-resolution scalar field overlay (light, nutrients, toxins, ...).
///
/// In this stage the field carries its raw row-major `values` so a future image
/// upload path can consume them; `build_view_frame` only culls and positions
/// the layer descriptor. Invalid layers (`width == 0`, `height == 0` or
/// `values.len() != width * height`) are skipped by the frame builder.
///
/// Metadata fields (`field_id`, `layer`, `channel`, `units`, `range`, `scale`,
/// `derived`, `tick`) are copied verbatim into [`FieldLayerView`]; use
/// `..RenderFieldLayer::default()` when constructing legacy layers that do not
/// carry metadata yet.
///
/// [`FieldLayerView`]: crate::frame::FieldLayerView
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RenderFieldLayer {
    pub id: u32,
    pub bounds: WorldRect,
    pub width: u16,
    pub height: u16,
    /// Row-major normalized intensities, length `width * height`.
    pub values: Vec<u8>,
    /// Display opacity `0.0..=1.0`.
    pub opacity: f32,
    /// Stable field identifier from the simulation field catalog.
    pub field_id: u16,
    /// Layer index within the field.
    pub layer: u16,
    /// Scalar channel selector (opaque to the renderer).
    pub channel: u16,
    /// Human-readable units for legends and tooltips.
    pub units: String,
    /// Raw value range of the source values.
    pub range: FieldRange,
    /// Display scale mode.
    pub scale: FieldScale,
    /// `true` when the field is derived rather than authoritative state.
    pub derived: bool,
    /// Simulation tick the layer values belong to.
    pub tick: u64,
}

/// Owned world snapshot handed to the renderer.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WorldSnapshot {
    pub tick: u64,
    pub cells: Vec<RenderCell>,
    pub bonds: Vec<RenderBond>,
    pub field_layers: Vec<RenderFieldLayer>,
}

impl WorldSnapshot {
    pub fn new(tick: u64) -> Self {
        Self {
            tick,
            ..Self::default()
        }
    }
}

/// Minimal interface `build_view_frame` needs from a snapshot.
///
/// Implemented for [`WorldSnapshot`]; tests and future `SimFrame` wrappers can
/// implement it without copying data into a `WorldSnapshot`.
pub trait WorldSnapshotLike {
    fn tick(&self) -> u64;
    fn cells(&self) -> &[RenderCell];
    fn bonds(&self) -> &[RenderBond];
    fn field_layers(&self) -> &[RenderFieldLayer];
}

impl WorldSnapshotLike for WorldSnapshot {
    fn tick(&self) -> u64 {
        self.tick
    }

    fn cells(&self) -> &[RenderCell] {
        &self.cells
    }

    fn bonds(&self) -> &[RenderBond] {
        &self.bonds
    }

    fn field_layers(&self) -> &[RenderFieldLayer] {
        &self.field_layers
    }
}
