//! Genome-driven visual phenotype (`PHN1`) rendering helpers.
//!
//! This module is dependency-free and UI-agnostic: it converts decoded
//! phenotype loci (or the wire `VisualPhenotypeV1` fields) into deterministic
//! colour, wall thickness and membrane shape geometry for each LOD tier.
//!
//! Invariants (docs/research/genome-visual-phenotype.md §4, §7):
//! - colour is a pure integer fixed-point function of the pigment loci; no
//!   RNG, no float in the authoritative mapping, identical to the host
//!   `phenotype_rgb8` palette-v1 formula;
//! - wall thickness is an inner stroke hidden below [`LOD_MIN_SHAPE_PX`] and
//!   never changes the physical cell radius;
//! - membrane shapes are pure functions of the decoded loci, shape parameter
//!   and cell heading (Rod), with deterministic LOD fallbacks
//!   (`Near` full, `Mid` simplified, `Far` flat colour);
//! - shape geometry is cosmetic in v1 (collision remains a circle).

use std::f32::consts::{FRAC_PI_2, TAU};

use crate::atlas::Rgb8;
use crate::frame::LodTier;
use crate::math::Vec2;

/// Palette version for the walkable natural phenotype colour formula.
pub const PHENOTYPE_PALETTE_VERSION: u16 = 1;

/// Screen radius (px) below which wall thickness and detailed membrane shapes
/// are hidden so tiny cells stay readable (`docs/research/genome-visual-phenotype.md` §4.2).
pub const LOD_MIN_SHAPE_PX: f32 = 4.0;

/// Minimum wall thickness as a fraction of the screen radius (locus 0).
pub const WALL_THICKNESS_MIN_RATIO: f32 = 0.04;
/// Maximum wall thickness as a fraction of the screen radius (locus 1).
pub const WALL_THICKNESS_MAX_RATIO: f32 = 0.22;

/// Palette-v1 neutral base colour.
const NEUTRAL_RGB: [i64; 3] = [0x80, 0x80, 0x80];
const WARM_DARK_RGB: [i64; 3] = [0x7A, 0x2E, 0x1F];
const WARM_LIGHT_RGB: [i64; 3] = [0xFF, 0xB1, 0x3B];
const COOL_DARK_RGB: [i64; 3] = [0x12, 0x3A, 0x5A];
const COOL_LIGHT_RGB: [i64; 3] = [0x35, 0xD6, 0xFF];
/// Dark pigment dimming factor (`0.75 * 65536`).
const DARK_DIM_Q16: i64 = 49_152;
/// Minimum saturation (`floor(0.35 * 65536)`).
const SAT_MIN_Q16: i64 = 22_937;
const Q0_16_MAX: i64 = 65_535;
const Q16_ONE: i64 = 65_536;

/// Discrete membrane shape class (`PHN1` `shape_class` 0..=4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum CellWallShape {
    #[default]
    Round,
    Wavy,
    Lobed,
    Rod,
    Polygon,
}

impl CellWallShape {
    pub const ALL: [Self; 5] = [
        Self::Round,
        Self::Wavy,
        Self::Lobed,
        Self::Rod,
        Self::Polygon,
    ];

    /// Decode `shape_class`; out-of-range values clamp to `Polygon` (4).
    pub const fn from_shape_class(value: u8) -> Self {
        match value {
            0 => Self::Round,
            1 => Self::Wavy,
            2 => Self::Lobed,
            3 => Self::Rod,
            _ => Self::Polygon,
        }
    }

    pub const fn shape_class(self) -> u8 {
        match self {
            Self::Round => 0,
            Self::Wavy => 1,
            Self::Lobed => 2,
            Self::Rod => 3,
            Self::Polygon => 4,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Round => "Round",
            Self::Wavy => "Wavy",
            Self::Lobed => "Lobed",
            Self::Rod => "Rod",
            Self::Polygon => "Polygon",
        }
    }

    /// Non-colour glyph used in labels/legends.
    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Round => "●",
            Self::Wavy => "≈",
            Self::Lobed => "✿",
            Self::Rod => "⬭",
            Self::Polygon => "⬠",
        }
    }
}

/// Decoded `PHN1` phenotype loci (raw Q0.16 values from the cassette).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PhenotypeLoci {
    pub pigment_warm: u16,
    pub pigment_cool: u16,
    pub pigment_dark: u16,
    pub pigment_sat: u16,
    pub wall_thickness: u16,
    pub wall_waviness: u16,
    pub shape_class: u8,
    pub shape_param: u16,
}

impl PhenotypeLoci {
    pub const fn clamped(self) -> Self {
        Self {
            shape_class: if self.shape_class > 4 {
                4
            } else {
                self.shape_class
            },
            ..self
        }
    }

    pub const fn shape(self) -> CellWallShape {
        CellWallShape::from_shape_class(self.shape_class)
    }
}

/// Convert a `PHN1` Q0.16 locus into Q16.16 (matches `vitagene_genome`).
pub const fn q0_16_to_q16(locus: u16) -> i32 {
    ((locus as u64 * Q16_ONE as u64) / Q0_16_MAX as u64) as i32
}

fn mix_weighted(lo: [i64; 3], hi: [i64; 3], locus: u16, channel: usize) -> i64 {
    let t = i64::from(locus);
    let mixed = lo[channel] + ((hi[channel] - lo[channel]) * t) / Q0_16_MAX;
    (mixed * t) / Q0_16_MAX
}

/// Palette-v1 natural phenotype colour from pigment loci.
///
/// Pure integer formula documented in
/// `docs/research/genome-visual-phenotype.md` §4.1 and shared with the host
/// `VisualPhenotypeV1` mapping:
/// ```text
/// warm = mix(#7A2E1F .. #FFB13B) * pigment_warm
/// cool = mix(#123A5A .. #35D6FF) * pigment_cool
/// base = (warm + cool + neutral) * (1 - pigment_dark * 0.75)
/// sat  = lerp(0.35, 1.0, pigment_sat)
/// rgb  = saturate(base * sat + neutral * (1 - sat))
/// ```
pub fn phenotype_rgb8(loci: &PhenotypeLoci) -> [u8; 3] {
    let loci = loci.clamped();
    let dark_factor = Q16_ONE - (i64::from(loci.pigment_dark) * DARK_DIM_Q16) / Q0_16_MAX;
    let sat_q16 = SAT_MIN_Q16 + ((Q16_ONE - SAT_MIN_Q16) * i64::from(loci.pigment_sat)) / Q0_16_MAX;
    let mut rgb = [0u8; 3];
    for (channel, slot) in rgb.iter_mut().enumerate() {
        let warm = mix_weighted(WARM_DARK_RGB, WARM_LIGHT_RGB, loci.pigment_warm, channel);
        let cool = mix_weighted(COOL_DARK_RGB, COOL_LIGHT_RGB, loci.pigment_cool, channel);
        let base = ((warm + cool + NEUTRAL_RGB[channel]) * dark_factor) / Q16_ONE;
        let final_channel = (base * sat_q16 + NEUTRAL_RGB[channel] * (Q16_ONE - sat_q16)) / Q16_ONE;
        *slot = final_channel.clamp(0, 255) as u8;
    }
    rgb
}

/// Render-ready visual phenotype: colour + wall/shape parameters.
///
/// Desktop maps `vitagene_protocol::sim_v2_queries::VisualPhenotypeV1` into
/// this type; tests can also derive it directly from [`PhenotypeLoci`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PhenotypeVisual {
    pub palette_version: u16,
    pub rgb8: [u8; 3],
    /// Q16.16 `0..=65_536`.
    pub wall_thickness_q16: i32,
    /// Q16.16 `0..=65_536`.
    pub wall_waviness_q16: i32,
    pub shape_class: u8,
    /// Q16.16 `0..=65_536`.
    pub shape_param_q16: i32,
    pub phenotype_digest: Option<[u8; 32]>,
}

impl Default for PhenotypeVisual {
    fn default() -> Self {
        Self::from_loci(&PhenotypeLoci::default())
    }
}

impl PhenotypeVisual {
    pub const fn new_unchecked(
        palette_version: u16,
        rgb8: [u8; 3],
        wall_thickness_q16: i32,
        wall_waviness_q16: i32,
        shape_class: u8,
        shape_param_q16: i32,
        phenotype_digest: Option<[u8; 32]>,
    ) -> Self {
        Self {
            palette_version,
            rgb8,
            wall_thickness_q16,
            wall_waviness_q16,
            shape_class,
            shape_param_q16,
            phenotype_digest,
        }
    }

    fn clamp_q16(value: i32) -> i32 {
        value.clamp(0, 65_536)
    }

    /// Build from wire `VisualPhenotypeV1`-style fields, clamping into the
    /// canonical domain. A zero palette version falls back to v1.
    pub fn from_parts(
        palette_version: u16,
        rgb8: [u8; 3],
        wall_thickness_q16: i32,
        wall_waviness_q16: i32,
        shape_class: u8,
        shape_param_q16: i32,
        phenotype_digest: Option<[u8; 32]>,
    ) -> Self {
        Self {
            palette_version: if palette_version == 0 {
                PHENOTYPE_PALETTE_VERSION
            } else {
                palette_version
            },
            rgb8,
            wall_thickness_q16: Self::clamp_q16(wall_thickness_q16),
            wall_waviness_q16: Self::clamp_q16(wall_waviness_q16),
            shape_class: shape_class.min(4),
            shape_param_q16: Self::clamp_q16(shape_param_q16),
            phenotype_digest,
        }
    }

    /// Canonicalized copy: palette v1 fallback, clamped Q16 fields and shape.
    pub fn sanitized(&self) -> Self {
        Self::from_parts(
            self.palette_version,
            self.rgb8,
            self.wall_thickness_q16,
            self.wall_waviness_q16,
            self.shape_class,
            self.shape_param_q16,
            self.phenotype_digest,
        )
    }

    /// Derive palette-v1 colour and Q16.16 shape/wall fields from raw loci.
    pub fn from_loci(loci: &PhenotypeLoci) -> Self {
        let loci = loci.clamped();
        Self {
            palette_version: PHENOTYPE_PALETTE_VERSION,
            rgb8: phenotype_rgb8(&loci),
            wall_thickness_q16: q0_16_to_q16(loci.wall_thickness),
            wall_waviness_q16: q0_16_to_q16(loci.wall_waviness),
            shape_class: loci.shape_class,
            shape_param_q16: q0_16_to_q16(loci.shape_param),
            phenotype_digest: None,
        }
    }

    pub const fn shape(&self) -> CellWallShape {
        CellWallShape::from_shape_class(self.shape_class)
    }

    pub const fn color(&self) -> Rgb8 {
        Rgb8::new(self.rgb8[0], self.rgb8[1], self.rgb8[2])
    }

    /// Wall thickness fraction of the screen radius (`0.04..=0.22`).
    pub fn wall_thickness_ratio(&self) -> f32 {
        let fraction = Self::clamp_q16(self.wall_thickness_q16) as f32 / 65_536.0;
        WALL_THICKNESS_MIN_RATIO + (WALL_THICKNESS_MAX_RATIO - WALL_THICKNESS_MIN_RATIO) * fraction
    }

    /// Waviness locus normalized to `0.0..=1.0`.
    pub fn wall_waviness_norm(&self) -> f32 {
        Self::clamp_q16(self.wall_waviness_q16) as f32 / 65_536.0
    }

    /// Shape parameter normalized to `0.0..=1.0`.
    pub fn shape_param_norm(&self) -> f32 {
        Self::clamp_q16(self.shape_param_q16) as f32 / 65_536.0
    }
}

/// LOD fallback level for membrane geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PhenotypeShapeDetail {
    /// Far LOD: flat colour quad/circle only.
    Flat,
    /// Mid LOD: simplified polygon (12-16 segments/ellipse).
    Simplified,
    /// Near LOD: full shape (24-48 boundary points).
    Full,
}

impl PhenotypeShapeDetail {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::Simplified => "simplified",
            Self::Full => "full",
        }
    }

    pub const fn for_tier(tier: LodTier) -> Self {
        match tier {
            LodTier::Far => Self::Flat,
            LodTier::Mid => Self::Simplified,
            LodTier::Near => Self::Full,
        }
    }
}

/// Per-cell phenotype draw metadata computed into a [`crate::ViewFrame`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellPhenotypeInstance {
    pub palette_version: u16,
    pub color: Rgb8,
    pub shape: CellWallShape,
    pub shape_class: u8,
    pub shape_param_q16: i32,
    pub wall_thickness_q16: i32,
    pub wall_waviness_q16: i32,
    /// Inner wall stroke width in pixels; `0.0` when hidden by Far LOD or
    /// below [`LOD_MIN_SHAPE_PX`].
    pub screen_wall_px: f32,
    pub detail: PhenotypeShapeDetail,
    /// Cell heading in radians (world y-up), used by `Rod` rotation.
    pub orientation_rad: f32,
    pub phenotype_digest: Option<[u8; 32]>,
}

impl CellPhenotypeInstance {
    pub fn from_visual(
        visual: &PhenotypeVisual,
        screen_radius: f32,
        tier: LodTier,
        orientation_rad: f32,
    ) -> Self {
        let detail = PhenotypeShapeDetail::for_tier(tier);
        let orientation_rad = if orientation_rad.is_finite() {
            orientation_rad
        } else {
            0.0
        };
        let radius = if screen_radius.is_finite() {
            screen_radius.max(0.0)
        } else {
            0.0
        };
        let screen_wall_px = if tier != LodTier::Far && radius >= LOD_MIN_SHAPE_PX && radius > 0.0 {
            (radius * visual.wall_thickness_ratio()).max(1.0)
        } else {
            0.0
        };
        Self {
            palette_version: visual.palette_version,
            color: visual.color(),
            shape: visual.shape(),
            shape_class: visual.shape().shape_class(),
            shape_param_q16: Self::clamp_q16(visual.shape_param_q16),
            wall_thickness_q16: Self::clamp_q16(visual.wall_thickness_q16),
            wall_waviness_q16: Self::clamp_q16(visual.wall_waviness_q16),
            screen_wall_px,
            detail,
            orientation_rad,
            phenotype_digest: visual.phenotype_digest,
        }
    }

    const fn clamp_q16(value: i32) -> i32 {
        if value < 0 {
            0
        } else if value > 65_536 {
            65_536
        } else {
            value
        }
    }

    /// `Some(stroke_px)` when the inner wall stroke is drawn at this LOD.
    pub fn wall_stroke_px(&self) -> Option<f32> {
        (self.screen_wall_px > 0.0).then_some(self.screen_wall_px)
    }

    /// Outer boundary offsets relative to the cell centre in screen pixels
    /// (y down). Empty for an invalid/zero radius.
    pub fn boundary(&self, radius_px: f32) -> Vec<Vec2> {
        phenotype_boundary(
            self.shape,
            radius_px,
            self.wall_waviness_q16,
            self.shape_param_q16,
            self.orientation_rad,
            self.detail,
        )
    }

    /// Inner wall stroke boundary offsets (slightly inset so the stroke stays
    /// inside the filled body). Empty when the wall stroke is hidden.
    pub fn inner_boundary(&self, radius_px: f32) -> Vec<Vec2> {
        if self.screen_wall_px <= 0.0 || !radius_px.is_finite() {
            return Vec::new();
        }
        let inner_radius = (radius_px - self.screen_wall_px * 0.5).max(0.0);
        phenotype_boundary(
            self.shape,
            inner_radius,
            self.wall_waviness_q16,
            self.shape_param_q16,
            self.orientation_rad,
            self.detail,
        )
    }
}

fn flat_boundary(radius: f32) -> Vec<Vec2> {
    vec![
        Vec2::new(-radius, -radius),
        Vec2::new(radius, -radius),
        Vec2::new(radius, radius),
        Vec2::new(-radius, radius),
    ]
}

fn regular_boundary(radius: f32, segments: usize) -> Vec<Vec2> {
    let count = segments.max(3);
    (0..count)
        .map(|index| {
            let angle = TAU * index as f32 / count as f32;
            Vec2::new(angle.cos() * radius, angle.sin() * radius)
        })
        .collect()
}

/// Deterministic membrane boundary offsets for a shape at a given LOD detail.
///
/// - `Round`: circle of radius `R`.
/// - `Wavy`: `r = R * (1 + a * sin(k * theta + phase))`, `a = 0` when
///   `wall_waviness == 0`, otherwise `a = 0.04 + 0.14 * waviness`, `k = 3..7`
///   and `phase` from `shape_param`.
/// - `Lobed`: `r = R * (1 - a + a * cos(k * theta))`, `k = 5..8`.
/// - `Rod`: ellipse with semi-axes `R` and `R / aspect` (`aspect = 1.3..2.2`),
///   major axis rotated by `orientation_rad` (world y-up heading mapped to
///   screen y-down).
/// - `Polygon`: regular n-gon, `n = 5 + raw_shape_param % 4`.
/// - `Flat` (Far LOD): axis-aligned 4-point quad.
///
/// Full detail uses 48 boundary points for curved shapes (16 for simplified);
/// `Polygon` uses its exact vertex count. The first point is not repeated.
pub fn phenotype_boundary(
    shape: CellWallShape,
    radius_px: f32,
    wall_waviness_q16: i32,
    shape_param_q16: i32,
    orientation_rad: f32,
    detail: PhenotypeShapeDetail,
) -> Vec<Vec2> {
    let radius = if radius_px.is_finite() {
        radius_px.max(0.0)
    } else {
        0.0
    };
    if radius <= 0.0 {
        return Vec::new();
    }
    if detail == PhenotypeShapeDetail::Flat {
        return flat_boundary(radius);
    }
    let param_q16 = shape_param_q16.clamp(0, 65_536) as u32;
    // Q16.16 -> the nearest canonical Q0.16 raw locus (`65535` for max).
    let raw_param = if param_q16 >= 65_536 {
        65_535
    } else {
        param_q16
    };
    let waviness = wall_waviness_q16.clamp(0, 65_536) as f32 / 65_536.0;
    let amplitude = if waviness <= 0.0 {
        0.0
    } else {
        0.04 + 0.14 * waviness
    };
    let segments = match detail {
        PhenotypeShapeDetail::Flat => 4,
        PhenotypeShapeDetail::Simplified => 16,
        PhenotypeShapeDetail::Full => 48,
    };

    match shape {
        CellWallShape::Round => regular_boundary(radius, segments),
        CellWallShape::Wavy => {
            let k = 3.0 + (raw_param % 5) as f32;
            let phase = (param_q16 as f32 / 65_536.0) * TAU;
            (0..segments)
                .map(|index| {
                    let theta = TAU * index as f32 / segments as f32;
                    let r = radius * (1.0 + amplitude * (k * theta + phase).sin());
                    Vec2::new(theta.cos() * r, theta.sin() * r)
                })
                .collect()
        }
        CellWallShape::Lobed => {
            let k = 5.0 + (raw_param % 4) as f32;
            (0..segments)
                .map(|index| {
                    let theta = TAU * index as f32 / segments as f32;
                    let r = radius * (1.0 - amplitude + amplitude * (k * theta).cos());
                    Vec2::new(theta.cos() * r, theta.sin() * r)
                })
                .collect()
        }
        CellWallShape::Rod => {
            let aspect = 1.3 + 0.9 * (param_q16 as f32 / 65_536.0);
            let minor = radius / aspect;
            let heading = if orientation_rad.is_finite() {
                orientation_rad
            } else {
                0.0
            };
            let cos_h = heading.cos();
            let sin_h = heading.sin();
            (0..segments)
                .map(|index| {
                    let theta = TAU * index as f32 / segments as f32;
                    let u = radius * theta.cos();
                    let v = minor * theta.sin();
                    // World heading (cos, sin) maps to screen (cos, -sin).
                    Vec2::new(u * cos_h - v * sin_h, -(u * sin_h + v * cos_h))
                })
                .collect()
        }
        CellWallShape::Polygon => {
            let sides = 5 + (raw_param % 4) as usize;
            (0..sides)
                .map(|index| {
                    let theta = TAU * index as f32 / sides as f32 - FRAC_PI_2;
                    Vec2::new(theta.cos() * radius, theta.sin() * radius)
                })
                .collect()
        }
    }
}
