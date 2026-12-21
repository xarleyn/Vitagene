//! Deterministic phenotype preview portraits, keys and accessibility text
//! (VIT-141).
//!
//! The renderer is dependency-free and headless: it converts decoded
//! [`PhenotypeVisual`] fields (or a neutral default when phenotype data is
//! absent/invalid) into an RGBA8 portrait using only integer fixed-point
//! arithmetic. No RNG, wall-clock time, `f32`/`f64` or simulation state is
//! touched.
//!
//! Layout of a portrait:
//! - square RGBA8 tile on a theme background (`PreviewTheme`), row-major;
//! - cell silhouette uses the actual membrane shape class
//!   (`Round`/`Wavy`/`Lobed`/`Rod`/`Polygon`), shape parameter and waviness;
//! - the inner wall ring thickness uses `wall_thickness_q16` (quantized per
//!   LOD tier);
//! - pigments come from `rgb8`, with a non-colour surface pattern and
//!   contrast-aware membrane wall derived deterministically from the colour;
//! - `PreviewLod` selects boundary segment count, supersampling and wall
//!   quantization for compact (16 px), standard (24-32 px) and detailed
//!   (40 px+) previews.
//!
//! Golden artifacts live in `tests/goldens/preview/` and are verified by
//! `tests/preview_goldens.rs`. `PreviewCache` / `PreviewAtlas` are in
//! [`crate::preview_cache`].

use crate::atlas::encode_png_rgba;
use crate::phenotype_visual::{CellWallShape, PHENOTYPE_PALETTE_VERSION, PhenotypeVisual};

/// Palette version of the deterministic preview renderer.
pub const PREVIEW_PALETTE_VERSION: u16 = PHENOTYPE_PALETTE_VERSION;

/// Minimum accepted preview side length in pixels (smaller requests clamp up).
pub const PREVIEW_SIZE_MIN_PX: u16 = 8;
/// Maximum accepted preview side length in pixels (larger requests clamp down).
pub const PREVIEW_SIZE_MAX_PX: u16 = 256;
/// Canonical preview sizes covered by golden tests and UI layouts.
pub const PREVIEW_SIZES_PX: [u16; 4] = [16, 24, 40, 64];
/// Default LRU capacity of [`crate::preview_cache::PreviewAtlas`].
pub const PREVIEW_DEFAULT_CACHE_CAPACITY: usize = 1024;
/// Default grid gap between preview tiles.
pub const PREVIEW_DEFAULT_GAP_PX: u16 = 8;
/// Minimum pointer hit area from the design tokens (24 px).
pub const PREVIEW_MIN_HIT_PX: u16 = 24;

const Q16_ONE: i64 = 65_536;
const Q16_TURN: i64 = 65_536;
const HALF_PI_Q30: i128 = 1_686_629_715;
const QUARTER_SIN_Q30: [i64; 65] = build_quarter_sin_q30();

/// Wall thickness ratios matching `phenotype_visual` (`0.04..=0.22`).
const WALL_MIN_RATIO_Q16: i64 = 2_621;
const WALL_MAX_RATIO_Q16: i64 = 14_418;
/// Waviness amplitude (`0.04 + 0.14 * waviness`) in Q16.
const WAVINESS_BASE_Q16: i64 = 2_621;
const WAVINESS_RANGE_Q16: i64 = 9_175;
/// Radius fraction of the tile side (`0.38` -> 76% diameter with a 12% margin).
const PREVIEW_RADIUS_PER_MILLE: i64 = 380;

/// Background theme baked into the raster (part of the cache key).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum PreviewTheme {
    /// Dark laboratory background (`#05090F`).
    #[default]
    Dark,
    /// Light presentation background (`#F2F7FA`).
    Light,
}

impl PreviewTheme {
    pub const ALL: [Self; 2] = [Self::Dark, Self::Light];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub const fn background_rgb(self) -> [u8; 3] {
        match self {
            Self::Dark => [0x05, 0x09, 0x0F],
            Self::Light => [0xF2, 0xF7, 0xFA],
        }
    }

    pub const fn ink_rgb(self) -> [u8; 3] {
        match self {
            Self::Dark => [0xD7, 0xF3, 0xFF],
            Self::Light => [0x13, 0x20, 0x2E],
        }
    }
}

/// Geometry/detail tier chosen deterministically from the preview size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum PreviewLod {
    /// Up to 16 px: fewer boundary segments, 2x2 supersampling, coarse wall.
    Compact,
    /// 17-32 px: medium boundary segments, 3x3 supersampling, half-px wall.
    Standard,
    /// 33 px+: full boundary segments, 3x3 supersampling, fine wall.
    #[default]
    Detailed,
}

impl PreviewLod {
    pub const fn for_size(size_px: u16) -> Self {
        if size_px <= 16 {
            Self::Compact
        } else if size_px <= 32 {
            Self::Standard
        } else {
            Self::Detailed
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Standard => "standard",
            Self::Detailed => "detailed",
        }
    }

    pub const fn boundary_segments(self) -> usize {
        match self {
            Self::Compact => 24,
            Self::Standard => 32,
            Self::Detailed => 48,
        }
    }

    pub const fn supersampling(self) -> u32 {
        match self {
            Self::Compact => 2,
            Self::Standard => 3,
            Self::Detailed => 3,
        }
    }

    /// Quantization step applied to the wall ring width in Q16.16 pixels.
    pub const fn wall_quantum_q16(self) -> i64 {
        match self {
            Self::Compact => 32_768,
            Self::Standard => 16_384,
            Self::Detailed => 4_096,
        }
    }
}

/// Descriptive pigment cast derived from the actual rendered RGB (not a
/// gameplay/status label).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PreviewPigmentCast {
    Neutral,
    Warm,
    Cool,
    Dark,
}

impl PreviewPigmentCast {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Neutral => "neutral",
            Self::Warm => "warm-dominant",
            Self::Cool => "cool-dominant",
            Self::Dark => "low-luminance",
        }
    }

    pub const fn pattern(self) -> PreviewPattern {
        match self {
            Self::Neutral => PreviewPattern::Solid,
            Self::Warm => PreviewPattern::DiagonalHatch,
            Self::Cool => PreviewPattern::Stipple,
            Self::Dark => PreviewPattern::CrossHatch,
        }
    }
}

/// Deterministic non-colour texture cue over the cell body so pigment casts
/// remain distinguishable without relying on hue alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PreviewPattern {
    Solid,
    DiagonalHatch,
    Stipple,
    CrossHatch,
}

impl PreviewPattern {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Solid => "solid",
            Self::DiagonalHatch => "diagonal hatch",
            Self::Stipple => "stipple",
            Self::CrossHatch => "cross-hatch",
        }
    }
}

/// Accessible/non-colour description of a preview portrait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewDescription {
    pub aria_label: String,
    pub alt_text: String,
    pub shape_label: &'static str,
    pub shape_glyph: &'static str,
    pub shape_class: u8,
    pub pigment_cast: PreviewPigmentCast,
    pub pigment_label: &'static str,
    pub pattern: PreviewPattern,
    pub pattern_label: &'static str,
    pub wall_thickness_percent: u8,
    pub wall_waviness_percent: u8,
    pub color_hex: String,
    pub palette_version: u16,
    pub theme: PreviewTheme,
    pub size_px: u16,
    pub lod: PreviewLod,
}

impl PreviewDescription {
    /// Accessible role name used by the GPUI widget (`Role::Image`).
    pub const fn accessible_role(&self) -> &'static str {
        "img"
    }
}

/// Cache key of a deterministic preview portrait.
///
/// The explicit `shape` field participates in the key in addition to the
/// phenotype digest, as required for leaderboard thumbnail caches; missing
/// digests use a deterministic fingerprint over the sanitized phenotype
/// fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PreviewKey {
    pub phenotype_digest: [u8; 32],
    pub palette_version: u16,
    pub shape: CellWallShape,
    pub size_px: u16,
    pub theme: PreviewTheme,
}

impl PreviewKey {
    /// Construct a canonical key; zero palette falls back to v1 and the size
    /// clamps into [`PREVIEW_SIZE_MIN_PX`]..=[`PREVIEW_SIZE_MAX_PX`].
    pub fn new(
        phenotype_digest: [u8; 32],
        palette_version: u16,
        shape: CellWallShape,
        size_px: u16,
        theme: PreviewTheme,
    ) -> Self {
        Self {
            phenotype_digest,
            palette_version: if palette_version == 0 {
                PREVIEW_PALETTE_VERSION
            } else {
                palette_version
            },
            shape,
            size_px: sanitize_preview_size(size_px),
            theme,
        }
    }

    /// Canonical key for a decoded phenotype visual.
    ///
    /// Uses the supplied `phenotype_digest` when present; otherwise derives an
    /// opaque deterministic fingerprint from the sanitized phenotype fields.
    pub fn from_visual(visual: &PhenotypeVisual, size_px: u16, theme: PreviewTheme) -> Self {
        let visual = visual.sanitized();
        let digest = visual
            .phenotype_digest
            .unwrap_or_else(|| preview_fallback_digest(&visual));
        Self::new(
            digest,
            visual.palette_version,
            visual.shape(),
            size_px,
            theme,
        )
    }

    /// Canonical key for optional phenotype data; `None` maps to the neutral
    /// default (absent, malformed or truncated `PHN1` cassette).
    pub fn from_optional_visual(
        visual: Option<&PhenotypeVisual>,
        size_px: u16,
        theme: PreviewTheme,
    ) -> Self {
        match visual {
            Some(visual) => Self::from_visual(visual, size_px, theme),
            None => Self::from_visual(&PhenotypeVisual::default(), size_px, theme),
        }
    }

    pub const fn sanitized(self) -> Self {
        Self {
            phenotype_digest: self.phenotype_digest,
            palette_version: if self.palette_version == 0 {
                PREVIEW_PALETTE_VERSION
            } else {
                self.palette_version
            },
            shape: self.shape,
            size_px: sanitize_preview_size(self.size_px),
            theme: self.theme,
        }
    }
}

/// Clamp a requested preview side length into the supported range.
pub const fn sanitize_preview_size(size_px: u16) -> u16 {
    if size_px < PREVIEW_SIZE_MIN_PX {
        PREVIEW_SIZE_MIN_PX
    } else if size_px > PREVIEW_SIZE_MAX_PX {
        PREVIEW_SIZE_MAX_PX
    } else {
        size_px
    }
}

/// Sanitize optional phenotype input, mapping absent/malformed/truncated data
/// to the neutral palette-v1 default without panicking.
pub fn sanitize_preview_visual(visual: Option<&PhenotypeVisual>) -> PhenotypeVisual {
    visual.map(PhenotypeVisual::sanitized).unwrap_or_default()
}

/// One deterministic preview portrait: RGBA8 pixels, cache key and accessible
/// description ready for UI/GPUI embedding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewRaster {
    pub key: PreviewKey,
    /// Row-major RGBA8 pixels (`size * size * 4` bytes), alpha always 255.
    pub pixels: Vec<u8>,
    pub description: PreviewDescription,
}

impl PreviewRaster {
    pub fn size_px(&self) -> u16 {
        self.key.size_px
    }

    pub fn width(&self) -> u32 {
        u32::from(self.key.size_px)
    }

    pub fn height(&self) -> u32 {
        self.width()
    }

    pub fn theme(&self) -> PreviewTheme {
        self.key.theme
    }

    pub fn lod(&self) -> PreviewLod {
        PreviewLod::for_size(self.key.size_px)
    }

    /// Raw RGBA8 bytes (same slice as [`Self::pixels`]).
    pub fn rgba(&self) -> &[u8] {
        &self.pixels
    }

    /// Borrow one pixel; `None` when out of bounds.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        let size = self.width();
        if x >= size || y >= size {
            return None;
        }
        let offset = ((y * size + x) * 4) as usize;
        Some([
            self.pixels[offset],
            self.pixels[offset + 1],
            self.pixels[offset + 2],
            self.pixels[offset + 3],
        ])
    }

    /// Encode the portrait as an RGBA PNG using the dependency-free stored
    /// deflate encoder from [`crate::atlas`].
    pub fn to_png(&self) -> Vec<u8> {
        encode_png_rgba(self.width(), self.height(), &self.pixels)
    }

    /// Encode a simple binary PPM (P6) without alpha for human inspection or
    /// formats that do not need an alpha channel.
    pub fn to_ppm(&self) -> Vec<u8> {
        let size = self.width();
        let mut out = format!("P6\n{size} {size}\n255\n").into_bytes();
        out.reserve(self.pixels.len() / 4 * 3);
        for pixel in self.pixels.as_chunks::<4>().0 {
            out.extend_from_slice(&pixel[..3]);
        }
        out
    }
}

/// Layout descriptor for embedding preview tiles in the Inspector, Genome Lab
/// or the Leaderboard UI (VIT-142). Headless and independent of GPUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PreviewLayout {
    pub size_px: u16,
    pub gap_px: u16,
    pub theme: PreviewTheme,
    pub show_label: bool,
}

/// Integer tile rectangle inside a preview grid/sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PreviewRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PreviewLayout {
    /// Compact row thumbnail: 24 px (matches the minimum hit-area token).
    pub const fn leaderboard_row(theme: PreviewTheme) -> Self {
        Self {
            size_px: PREVIEW_MIN_HIT_PX,
            gap_px: PREVIEW_DEFAULT_GAP_PX,
            theme,
            show_label: false,
        }
    }

    /// Inspector/Genome Lab portrait with room for a caption.
    pub const fn inspector(theme: PreviewTheme) -> Self {
        Self {
            size_px: 64,
            gap_px: PREVIEW_DEFAULT_GAP_PX,
            theme,
            show_label: true,
        }
    }

    pub const fn thumbnail(size_px: u16, theme: PreviewTheme) -> Self {
        Self {
            size_px,
            gap_px: PREVIEW_DEFAULT_GAP_PX,
            theme,
            show_label: false,
        }
    }

    pub const fn sanitized(self) -> Self {
        Self {
            size_px: sanitize_preview_size(self.size_px),
            gap_px: if self.gap_px > 64 { 64 } else { self.gap_px },
            theme: self.theme,
            show_label: self.show_label,
        }
    }

    /// Pointer hit-target side length, respecting the 24 px design minimum.
    pub const fn hit_target_size_px(self) -> u16 {
        let size = sanitize_preview_size(self.size_px);
        if size < PREVIEW_MIN_HIT_PX {
            PREVIEW_MIN_HIT_PX
        } else {
            size
        }
    }

    /// Tile rectangle for `index` in a grid with `columns` columns.
    pub fn cell_rect(self, index: u32, columns: u32) -> PreviewRect {
        let layout = self.sanitized();
        let columns = columns.max(1);
        let column = index % columns;
        let row = index / columns;
        let size = u32::from(layout.size_px);
        let gap = u32::from(layout.gap_px);
        PreviewRect {
            x: column.saturating_mul(size.saturating_add(gap)),
            y: row.saturating_mul(size.saturating_add(gap)),
            width: size,
            height: size,
        }
    }

    /// Total grid dimensions for `count` tiles laid out in `columns` columns.
    pub fn sheet_size_px(self, count: u32, columns: u32) -> (u32, u32) {
        if count == 0 {
            return (0, 0);
        }
        let layout = self.sanitized();
        let columns = columns.max(1);
        let rows = count.div_ceil(columns);
        let size = u32::from(layout.size_px);
        let gap = u32::from(layout.gap_px);
        let width = columns
            .saturating_mul(size)
            .saturating_add(columns.saturating_sub(1).saturating_mul(gap));
        let height = rows
            .saturating_mul(size)
            .saturating_add(rows.saturating_sub(1).saturating_mul(gap));
        (width, height)
    }
}

/// Build the accessible/non-colour description from sanitized phenotype data.
pub fn describe_preview(
    visual: Option<&PhenotypeVisual>,
    size_px: u16,
    theme: PreviewTheme,
) -> PreviewDescription {
    let visual = sanitize_preview_visual(visual);
    let size = sanitize_preview_size(size_px);
    let shape = visual.shape();
    let (cast, pattern) = classify_pigment_cast(visual.rgb8);
    let hex = format!(
        "#{:02X}{:02X}{:02X}",
        visual.rgb8[0], visual.rgb8[1], visual.rgb8[2]
    );
    let thickness_percent = percent_q16(visual.wall_thickness_q16);
    let waviness_percent = percent_q16(visual.wall_waviness_q16);
    let lod = PreviewLod::for_size(size);
    let aria_label = format!(
        "Phenotype preview: {} ({}) shape, {} pigment {}, wall thickness {}%, waviness {}%, palette v{}, {} theme, {} px",
        shape.label(),
        shape.glyph(),
        cast.label(),
        hex,
        thickness_percent,
        waviness_percent,
        visual.palette_version,
        theme.label(),
        size
    );
    let alt_text = format!(
        "{} cell portrait with a {} membrane wall ring and {} surface pattern: {} pigment ({}), RGB {}, wall thickness {}% of radius, waviness {}%, shape class {}, palette v{}, {} background, {} px, {} LOD.",
        shape.label(),
        if thickness_percent == 0 {
            "thin"
        } else {
            "visible"
        },
        pattern.label(),
        cast.label(),
        shape.glyph(),
        hex,
        thickness_percent,
        waviness_percent,
        visual.shape_class,
        visual.palette_version,
        theme.label(),
        size,
        lod.label()
    );
    PreviewDescription {
        aria_label,
        alt_text,
        shape_label: shape.label(),
        shape_glyph: shape.glyph(),
        shape_class: visual.shape_class,
        pigment_cast: cast,
        pigment_label: cast.label(),
        pattern,
        pattern_label: pattern.label(),
        wall_thickness_percent: thickness_percent,
        wall_waviness_percent: waviness_percent,
        color_hex: hex,
        palette_version: visual.palette_version,
        theme,
        size_px: size,
        lod,
    }
}

/// Render a deterministic preview portrait. Invalid field values are sanitized
/// before rasterization; the result is stable across calls and platforms.
pub fn render_preview(
    visual: &PhenotypeVisual,
    size_px: u16,
    theme: PreviewTheme,
) -> PreviewRaster {
    let visual = visual.sanitized();
    let key = PreviewKey::from_visual(&visual, size_px, theme);
    render_preview_keyed(&visual, key)
}

/// Render a preview from optional phenotype data; `None` (absent/malformed/
/// truncated `PHN1`) renders the neutral default portrait.
pub fn render_preview_optional(
    visual: Option<&PhenotypeVisual>,
    size_px: u16,
    theme: PreviewTheme,
) -> PreviewRaster {
    match visual {
        Some(visual) => render_preview(visual, size_px, theme),
        None => render_preview(&PhenotypeVisual::default(), size_px, theme),
    }
}

pub(crate) fn render_preview_keyed(visual: &PhenotypeVisual, key: PreviewKey) -> PreviewRaster {
    let key = key.sanitized();
    let visual = visual.sanitized();
    let description = describe_preview(Some(&visual), key.size_px, key.theme);
    let pixels = rasterize_preview(&visual, &key);
    PreviewRaster {
        key,
        pixels,
        description,
    }
}

fn percent_q16(value: i32) -> u8 {
    let clamped = value.clamp(0, 65_536) as u64;
    ((clamped * 100 + 32_768) / 65_536) as u8
}

fn luma8(rgb: [u8; 3]) -> u32 {
    (299 * u32::from(rgb[0]) + 587 * u32::from(rgb[1]) + 114 * u32::from(rgb[2]) + 500) / 1000
}

fn mix_rgb(a: [u8; 3], b: [u8; 3], percent: u32) -> [u8; 3] {
    let p = percent.min(100);
    let q = 100 - p;
    [
        ((u32::from(a[0]) * q + u32::from(b[0]) * p + 50) / 100) as u8,
        ((u32::from(a[1]) * q + u32::from(b[1]) * p + 50) / 100) as u8,
        ((u32::from(a[2]) * q + u32::from(b[2]) * p + 50) / 100) as u8,
    ]
}

fn classify_pigment_cast(rgb: [u8; 3]) -> (PreviewPigmentCast, PreviewPattern) {
    let luma = luma8(rgb);
    let r = i32::from(rgb[0]);
    let b = i32::from(rgb[2]);
    let cast = if luma < 96 {
        PreviewPigmentCast::Dark
    } else if r - b >= 12 {
        PreviewPigmentCast::Warm
    } else if b - r >= 12 {
        PreviewPigmentCast::Cool
    } else {
        PreviewPigmentCast::Neutral
    };
    (cast, cast.pattern())
}

/// Derive a membrane wall colour that contrasts with both the body colour and
/// the theme background (integer luma proxy, no floats).
fn derive_wall_rgb(base: [u8; 3], theme: PreviewTheme) -> [u8; 3] {
    let bg_luma = luma8(theme.background_rgb());
    let base_luma = luma8(base);
    let mut best = base;
    let mut best_score = 0u32;
    for percent in [55u32, 75, 90] {
        for target in [[255u8, 255, 255], [0u8, 0, 0]] {
            let candidate = mix_rgb(base, target, percent);
            let candidate_luma = luma8(candidate);
            let score = candidate_luma
                .abs_diff(base_luma)
                .min(candidate_luma.abs_diff(bg_luma));
            if score > best_score {
                best_score = score;
                best = candidate;
            }
        }
        if best_score >= 64 {
            break;
        }
    }
    best
}

fn derive_pattern_rgb(base: [u8; 3]) -> [u8; 3] {
    let base_luma = luma8(base);
    let light = mix_rgb(base, [255, 255, 255], 35);
    let dark = mix_rgb(base, [0, 0, 0], 35);
    if luma8(light).abs_diff(base_luma) >= luma8(dark).abs_diff(base_luma) {
        light
    } else {
        dark
    }
}

fn pattern_matches(pattern: PreviewPattern, x: u32, y: u32) -> bool {
    match pattern {
        PreviewPattern::Solid => false,
        PreviewPattern::DiagonalHatch => (x + y) & 3 == 0,
        PreviewPattern::Stipple => (x & 3) == 1 && (y & 3) == 1,
        PreviewPattern::CrossHatch => {
            (x + y) & 3 == 0 || (x.wrapping_add(y.wrapping_mul(3))) & 3 == 0
        }
    }
}

const fn build_quarter_sin_q30() -> [i64; 65] {
    let mut table = [0i64; 65];
    let mut index = 0usize;
    while index <= 64 {
        let x = (index as i128 * HALF_PI_Q30) / 64;
        let x2 = (x * x) >> 30;
        let mut term = x;
        let mut sum = term;
        term = -((term * x2) >> 30) / 6;
        sum += term;
        term = -((term * x2) >> 30) / 20;
        sum += term;
        term = -((term * x2) >> 30) / 42;
        sum += term;
        term = -((term * x2) >> 30) / 72;
        sum += term;
        let one = 1i128 << 30;
        if sum < 0 {
            sum = 0;
        } else if sum > one {
            sum = one;
        }
        table[index] = sum as i64;
        index += 1;
    }
    table
}

fn quarter_sin_q16(frac_q14: i64) -> i64 {
    if frac_q14 <= 0 {
        return 0;
    }
    if frac_q14 >= 16_384 {
        return Q16_ONE;
    }
    let index = (frac_q14 >> 8) as usize;
    let remainder = frac_q14 & 0xFF;
    let s0 = QUARTER_SIN_Q30[index];
    let s1 = QUARTER_SIN_Q30[index + 1];
    let interpolated_q30 = (s0 * (256 - remainder) + s1 * remainder) >> 8;
    interpolated_q30 >> 14
}

/// Integer Q16.16 sine/cosine for an angle in turns (65536 = one full turn).
fn sin_cos_q16(turns_q16: i64) -> (i64, i64) {
    let angle = turns_q16.rem_euclid(Q16_TURN);
    let quadrant = (angle >> 14) as u8;
    let frac = angle & 0x3FFF;
    let sin = quarter_sin_q16(frac);
    let cos = quarter_sin_q16(16_384 - frac);
    match quadrant {
        0 => (sin, cos),
        1 => (cos, -sin),
        2 => (-sin, -cos),
        _ => (-cos, sin),
    }
}

#[derive(Debug, Clone, Copy)]
struct PreviewPoint {
    x: i64,
    y: i64,
}

#[derive(Debug)]
struct PreviewBoundary {
    points: Vec<PreviewPoint>,
    min_x: i64,
    max_x: i64,
    min_y: i64,
    max_y: i64,
}

fn build_boundary(
    shape: CellWallShape,
    radius_q16: i64,
    wall_waviness_q16: i32,
    shape_param_q16: i32,
    curve_segments: usize,
) -> PreviewBoundary {
    let param_q16 = i64::from(shape_param_q16.clamp(0, 65_536));
    let raw_param = if param_q16 >= Q16_ONE {
        65_535
    } else {
        param_q16
    };
    let waviness_q16 = i64::from(wall_waviness_q16.clamp(0, 65_536));
    let points = if radius_q16 <= 0 {
        Vec::new()
    } else if shape == CellWallShape::Polygon {
        let sides = 5 + (raw_param % 4) as usize;
        let mut points = Vec::with_capacity(sides);
        for index in 0..sides {
            let angle = (index as i64 * Q16_TURN) / sides as i64 - 16_384;
            let (sin, cos) = sin_cos_q16(angle);
            points.push(PreviewPoint {
                x: (radius_q16 * cos) >> 16,
                y: (radius_q16 * sin) >> 16,
            });
        }
        points
    } else {
        let segments = curve_segments.max(3);
        let amplitude_q16 = if waviness_q16 == 0 {
            0
        } else {
            WAVINESS_BASE_Q16 + (WAVINESS_RANGE_Q16 * waviness_q16) / Q16_ONE
        };
        let amplitude_px = (radius_q16 * amplitude_q16) / Q16_ONE;
        let mut points = Vec::with_capacity(segments);
        for index in 0..segments {
            let theta_turns = (index as i64 * Q16_TURN) / segments as i64;
            let (sin, cos) = sin_cos_q16(theta_turns);
            let (x_radius, y_radius) = match shape {
                CellWallShape::Round => (radius_q16, radius_q16),
                CellWallShape::Wavy => {
                    let k = 3 + raw_param % 5;
                    let wave_angle = k * theta_turns + param_q16;
                    let (wave_sin, _) = sin_cos_q16(wave_angle);
                    let radial = radius_q16 + (amplitude_px * wave_sin) / Q16_ONE;
                    (radial, radial)
                }
                CellWallShape::Lobed => {
                    let k = 5 + raw_param % 4;
                    let (_, lobe_cos) = sin_cos_q16(k * theta_turns);
                    let radial = radius_q16 - amplitude_px + (amplitude_px * lobe_cos) / Q16_ONE;
                    (radial, radial)
                }
                CellWallShape::Rod => {
                    let aspect_q16 = 85_197 + (58_982 * param_q16) / Q16_ONE;
                    let minor = (radius_q16 * Q16_ONE) / aspect_q16.max(1);
                    (radius_q16, minor)
                }
                CellWallShape::Polygon => (radius_q16, radius_q16),
            };
            points.push(PreviewPoint {
                x: (x_radius * cos) >> 16,
                y: (y_radius * sin) >> 16,
            });
        }
        points
    };
    let mut min_x = i64::MAX;
    let mut max_x = i64::MIN;
    let mut min_y = i64::MAX;
    let mut max_y = i64::MIN;
    for point in &points {
        min_x = min_x.min(point.x);
        max_x = max_x.max(point.x);
        min_y = min_y.min(point.y);
        max_y = max_y.max(point.y);
    }
    if points.is_empty() {
        min_x = 0;
        max_x = 0;
        min_y = 0;
        max_y = 0;
    }
    PreviewBoundary {
        points,
        min_x,
        max_x,
        min_y,
        max_y,
    }
}

fn point_in_polygon(px: i64, py: i64, points: &[PreviewPoint]) -> bool {
    if points.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut previous = points[points.len() - 1];
    for &current in points {
        if (current.y > py) != (previous.y > py) {
            let dy = previous.y - current.y;
            let lhs = (px - current.x) * dy;
            let rhs = (previous.x - current.x) * (py - current.y);
            let crosses = if dy > 0 { lhs < rhs } else { lhs > rhs };
            if crosses {
                inside = !inside;
            }
        }
        previous = current;
    }
    inside
}

fn inside_boundary(boundary: &PreviewBoundary, x: i64, y: i64) -> bool {
    if x < boundary.min_x || x > boundary.max_x || y < boundary.min_y || y > boundary.max_y {
        return false;
    }
    point_in_polygon(x, y, &boundary.points)
}

fn rasterize_preview(visual: &PhenotypeVisual, key: &PreviewKey) -> Vec<u8> {
    let size = key.size_px;
    let lod = PreviewLod::for_size(size);
    let radius_q16 = (i64::from(size) * PREVIEW_RADIUS_PER_MILLE * Q16_ONE) / 1000;
    let thickness_q16 = i64::from(visual.wall_thickness_q16.clamp(0, 65_536));
    let ratio_q16 =
        WALL_MIN_RATIO_Q16 + ((WALL_MAX_RATIO_Q16 - WALL_MIN_RATIO_Q16) * thickness_q16) / Q16_ONE;
    let mut wall_px_q16 = (radius_q16 * ratio_q16) / Q16_ONE;
    let quantum = lod.wall_quantum_q16();
    wall_px_q16 = ((wall_px_q16 + quantum / 2) / quantum) * quantum;
    wall_px_q16 = wall_px_q16.max(Q16_ONE);
    let inner_radius_q16 = (radius_q16 - wall_px_q16).max(0);

    let shape = visual.shape();
    let curve_segments = lod.boundary_segments();
    let outer = build_boundary(
        shape,
        radius_q16,
        visual.wall_waviness_q16,
        visual.shape_param_q16,
        curve_segments,
    );
    let inner = if inner_radius_q16 > 0 {
        Some(build_boundary(
            shape,
            inner_radius_q16,
            visual.wall_waviness_q16,
            visual.shape_param_q16,
            curve_segments,
        ))
    } else {
        None
    };

    let background = key.theme.background_rgb();
    let body = visual.rgb8;
    let wall = derive_wall_rgb(body, key.theme);
    let pattern = classify_pigment_cast(body).1;
    let pattern_color = derive_pattern_rgb(body);

    let sub = lod.supersampling() as usize;
    let denom = (2 * sub) as i64;
    let sample_count = (sub * sub) as u32;
    let center_q16 = (i64::from(size) * Q16_ONE) / 2;
    let size_usize = usize::from(size);
    let mut pixels = vec![0u8; size_usize * size_usize * 4];

    for py in 0..size_usize {
        for px in 0..size_usize {
            let mut sum = [0u32; 3];
            let pattern_here = pattern_matches(pattern, px as u32, py as u32);
            for sy in 0..sub {
                let y_q16 =
                    py as i64 * Q16_ONE + ((2 * sy as i64 + 1) * Q16_ONE) / denom - center_q16;
                for sx in 0..sub {
                    let x_q16 =
                        px as i64 * Q16_ONE + ((2 * sx as i64 + 1) * Q16_ONE) / denom - center_q16;
                    let color = if !inside_boundary(&outer, x_q16, y_q16) {
                        background
                    } else if inner
                        .as_ref()
                        .is_some_and(|inner| !inside_boundary(inner, x_q16, y_q16))
                    {
                        wall
                    } else if pattern_here {
                        pattern_color
                    } else {
                        body
                    };
                    sum[0] += u32::from(color[0]);
                    sum[1] += u32::from(color[1]);
                    sum[2] += u32::from(color[2]);
                }
            }
            let offset = (py * size_usize + px) * 4;
            pixels[offset] = ((sum[0] + sample_count / 2) / sample_count) as u8;
            pixels[offset + 1] = ((sum[1] + sample_count / 2) / sample_count) as u8;
            pixels[offset + 2] = ((sum[2] + sample_count / 2) / sample_count) as u8;
            pixels[offset + 3] = 255;
        }
    }
    pixels
}

fn feed_fallback_bytes(lanes: &mut [u64; 4], bytes: &[u8]) {
    const FNV_PRIME: u64 = 0x0000_0100_0000_01B3;
    for &byte in bytes {
        for (index, lane) in lanes.iter_mut().enumerate() {
            let tweak = (index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            *lane ^= u64::from(byte).wrapping_add(tweak);
            *lane = lane.wrapping_mul(FNV_PRIME);
        }
    }
}

/// Stable opaque cache digest for a phenotype without a host-supplied digest.
fn preview_fallback_digest(visual: &PhenotypeVisual) -> [u8; 32] {
    const FNV_OFFSET: u64 = 0xCBF2_9CE4_8422_2325;
    let mut lanes = [
        FNV_OFFSET ^ 0x5650_5245_5649_4557, // "VPREVIEW"
        FNV_OFFSET ^ 0x4C4F_4F4B_5550_3031, // "LOOKUP01"
        FNV_OFFSET ^ 0x1122_3344_5566_7788,
        FNV_OFFSET ^ 0x8877_6655_4433_2211,
    ];
    // Sequential field feeds avoid temporary slice lifetime issues.
    feed_fallback_bytes(&mut lanes, &visual.palette_version.to_le_bytes());
    feed_fallback_bytes(&mut lanes, &visual.rgb8);
    feed_fallback_bytes(&mut lanes, &visual.wall_thickness_q16.to_le_bytes());
    feed_fallback_bytes(&mut lanes, &visual.wall_waviness_q16.to_le_bytes());
    feed_fallback_bytes(&mut lanes, &[visual.shape_class]);
    feed_fallback_bytes(&mut lanes, &visual.shape_param_q16.to_le_bytes());
    let mut out = [0u8; 32];
    for (index, lane) in lanes.iter().enumerate() {
        out[index * 8..index * 8 + 8].copy_from_slice(&lane.to_le_bytes());
    }
    out
}

#[cfg(test)]
#[path = "../tests/unit/preview.rs"]
mod tests;
