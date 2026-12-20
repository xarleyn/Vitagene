//! CPU field-overlay planning, legends and low-resolution heatmaps.
//!
//! Implements the field part of `docs/research/visual-encoding.md` §5:
//! - metadata (`field_id`, `layer`, `channel`, `units`, `range`, `scale`,
//!   `derived`, `tick`) is carried into legends verbatim;
//! - `FieldScale::Absolute` is the only implemented display scale; reserved
//!   `Relative`/`Log` modes and invalid metadata produce an honest
//!   `Unavailable` reason instead of fabricated pixels;
//! - missing units are shown as `Unavailable (raw Q16.16)` while raw values and
//!   raw range stay visible;
//! - at most two field layers are rendered at once (UI-local limit);
//! - output is top-row-first RGBA8 or direct BGRA8 for desktop uploads.
//!
//! Raw values are Q16.16 integers, so there is no NaN/Inf sentinel to invent:
//! every sample in a valid layer is a real value. A missing or malformed layer
//! is rejected, never replaced with zero-filled pixels.

use crate::atlas::Rgb8;
use crate::math::WorldRect;
use crate::snapshot::{FieldRange, FieldScale, RenderFieldLayer};

/// Version of the field colour ramp and legend formatting rules.
pub const FIELD_PALETTE_VERSION: u16 = 1;

/// Minimum number of field layers the desktop may show at once.
pub const MIN_FIELD_OVERLAY_LAYERS: usize = 1;
/// Maximum number of field layers the desktop may show at once.
pub const MAX_FIELD_OVERLAY_LAYERS: usize = 2;
/// Area limit per layer, including rectangular grids. At four bytes per
/// pixel both active heatmaps together need at most 2 MiB of image data.
pub const MAX_FIELD_HEATMAP_PIXELS: usize = 512 * 512;

/// Sequential (single-family, brightness-increasing) field ramp stops.
const FIELD_RAMP_STOPS: [[u8; 3]; 3] = [[8, 32, 48], [30, 130, 150], [150, 240, 255]];

/// Raw (un-normalized) field layer, e.g. assembled from `FieldTileDataV1`
/// tiles and metadata once the host executes `GetField`.
#[derive(Debug, Clone, PartialEq)]
pub struct RawFieldLayer {
    pub id: u32,
    pub bounds: WorldRect,
    pub width: u16,
    pub height: u16,
    /// Row-major raw Q16.16 values, length `width * height`.
    pub values_q16_16: Vec<i32>,
    pub opacity: f32,
    pub field_id: u16,
    pub layer: u16,
    pub channel: u16,
    /// `None` or an empty/whitespace string means units are unavailable.
    pub units: Option<String>,
    pub range: FieldRange,
    pub scale: FieldScale,
    pub derived: bool,
    pub tick: u64,
}

/// Legend for one field layer. Every field required by the visual contract is
/// represented here; formatting helpers are deterministic.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldLegend {
    pub field_id: u16,
    pub layer: u16,
    pub channel: u16,
    pub units: Option<String>,
    pub units_label: String,
    pub range: FieldRange,
    pub range_label: String,
    pub scale: FieldScale,
    pub scale_label: &'static str,
    pub derived: bool,
    pub tick: u64,
    /// `true` when the layer tick differs from the frame tick.
    pub stale: bool,
    pub palette_version: u16,
    pub opacity: f32,
    pub width: u16,
    pub height: u16,
}

impl FieldLegend {
    /// Title line: `FIELD {field_id}/{layer} · CH {channel} · PALETTE vN`.
    pub fn format_title(&self) -> String {
        format!(
            "FIELD {}/{} · CH {} · PALETTE v{}",
            self.field_id, self.layer, self.channel, self.palette_version
        )
    }

    /// Metadata line with units, scale, raw range, tick/stale and derived flag.
    pub fn format_metadata(&self) -> String {
        let staleness = if self.stale {
            format!(" (STALE: frame tick differs from layer tick {})", self.tick)
        } else {
            String::new()
        };
        format!(
            "UNITS {} · SCALE {} · RANGE {} · DERIVED {} · TICK {}{} · {}x{} · OPACITY {:.2}",
            self.units_label,
            self.scale_label,
            self.range_label,
            if self.derived { "YES" } else { "NO" },
            self.tick,
            staleness,
            self.width,
            self.height,
            self.opacity
        )
    }

    /// Single-line legend combining title and metadata.
    pub fn format_line(&self) -> String {
        format!("{} · {}", self.format_title(), self.format_metadata())
    }
}

/// Why a field layer cannot be drawn honestly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldUnavailableReason {
    InvalidBounds,
    InvalidDimensions,
    TooLarge { width: u16, height: u16 },
    ValueCountMismatch { expected: usize, actual: usize },
    InvalidRange { min: i32, max: i32 },
    ReservedScale(FieldScale),
    InvalidOpacity,
}

impl FieldUnavailableReason {
    /// Human-readable reason without invented values.
    pub fn label(&self) -> String {
        match self {
            FieldUnavailableReason::InvalidBounds => "invalid world bounds".to_string(),
            FieldUnavailableReason::InvalidDimensions => "width/height is zero".to_string(),
            FieldUnavailableReason::TooLarge { width, height } => {
                format!("heatmap {width}x{height} exceeds {MAX_FIELD_HEATMAP_PIXELS} pixels")
            }
            FieldUnavailableReason::ValueCountMismatch { expected, actual } => {
                format!("value count {actual} does not match width*height {expected}")
            }
            FieldUnavailableReason::InvalidRange { min, max } => {
                format!("invalid range min {min} > max {max}")
            }
            FieldUnavailableReason::ReservedScale(scale) => format!(
                "scale {} is reserved and not implemented",
                field_scale_label(*scale)
            ),
            FieldUnavailableReason::InvalidOpacity => "opacity is non-finite or <= 0".to_string(),
        }
    }
}

/// Layer identity plus the reason it is unavailable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldUnavailable {
    pub field_id: u16,
    pub layer: u16,
    pub reason: FieldUnavailableReason,
}

impl FieldUnavailable {
    pub fn message(&self) -> String {
        format!(
            "FIELD {}/{} UNAVAILABLE · {}",
            self.field_id,
            self.layer,
            self.reason.label()
        )
    }
}

/// One CPU heatmap ready for `RenderImage` (straight RGBA8).
#[derive(Debug, Clone, PartialEq)]
pub struct FieldHeatmap {
    pub legend: FieldLegend,
    pub width: u16,
    pub height: u16,
    /// Row-major straight RGBA8, length `width * height * 4`.
    pub rgba: Vec<u8>,
}

impl FieldHeatmap {
    /// Encodes the heatmap as a PNG for GPUI's image decoder.
    pub fn to_png_rgba(&self) -> Vec<u8> {
        crate::atlas::encode_png_rgba(u32::from(self.width), u32::from(self.height), &self.rgba)
    }
}

/// Result of planning up to `max_layers` field overlays.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldOverlayPlan<T = FieldHeatmap> {
    pub active: Vec<T>,
    pub unavailable: Vec<FieldUnavailable>,
    /// Valid layers skipped only because of the 1-2 layer limit.
    pub skipped_due_to_limit: Vec<(u16, u16)>,
    pub max_layers: usize,
    pub requested_layers: usize,
}

impl<T> FieldOverlayPlan<T> {
    /// `true` when at least one field heatmap can be drawn.
    pub fn has_active(&self) -> bool {
        !self.active.is_empty()
    }

    /// Short deterministic status line for UI badges/legends.
    pub fn summary(&self) -> String {
        if self.active.is_empty() {
            if let Some(first) = self.unavailable.first() {
                return first.message();
            }
            return "FIELD OVERLAY UNAVAILABLE · no field layers supplied".to_string();
        }
        format!(
            "FIELD OVERLAY ACTIVE · {}/{} layer(s) shown · limit {}/{} · {} unavailable · {} over limit",
            self.active.len(),
            self.requested_layers,
            self.max_layers,
            MAX_FIELD_OVERLAY_LAYERS,
            self.unavailable.len(),
            self.skipped_due_to_limit.len()
        )
    }
}

/// Human-readable scale label; reserved modes are explicitly marked.
pub fn field_scale_label(scale: FieldScale) -> &'static str {
    match scale {
        FieldScale::Absolute => "ABSOLUTE",
        FieldScale::Relative => "RELATIVE (reserved)",
        FieldScale::Log => "LOG (reserved)",
    }
}

/// Units label: verbatim when present, otherwise `Unavailable (raw Q16.16)`.
pub fn field_units_label(units: Option<&str>) -> String {
    match units.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => value.to_string(),
        None => "Unavailable (raw Q16.16)".to_string(),
    }
}

/// Formats raw Q16.16 bounds plus their decimal fixed-point value.
pub fn field_range_label(range: FieldRange) -> String {
    if !range.is_valid() {
        return format!("INVALID raw {}..{} (min > max)", range.min, range.max);
    }
    let min = f64::from(range.min) / 65536.0;
    let max = f64::from(range.max) / 65536.0;
    format!(
        "raw {}..{} (Q16.16 {min:.4}..{max:.4})",
        range.min, range.max
    )
}

/// Sequential field colour for normalized intensity `u` in `0.0..=1.0`.
///
/// The ramp grows in brightness along a single teal/cyan family; it is not a
/// rainbow scale. Non-finite input falls back to the neutral mid stop.
pub fn field_ramp_color(u: f32) -> Rgb8 {
    let t = if u.is_finite() {
        u.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let last = FIELD_RAMP_STOPS.len() - 1;
    let scaled = t * last as f32;
    let index = (scaled.floor() as usize).min(last - 1);
    let frac = scaled - index as f32;
    let a = FIELD_RAMP_STOPS[index];
    let b = FIELD_RAMP_STOPS[index + 1];
    let mix = |x: u8, y: u8| -> u8 {
        (f32::from(x) + (f32::from(y) - f32::from(x)) * frac)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Rgb8::new(mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2]))
}

/// Absolute-scale normalization `clamp((raw - min) / (max - min))`.
///
/// Returns `None` for an invalid range (`min > max`). A flat range
/// (`min == max`) yields the neutral `0.5` value without dividing by zero.
pub fn normalize_absolute(raw: i32, range: FieldRange) -> Option<f32> {
    if !range.is_valid() {
        return None;
    }
    if range.min == range.max {
        return Some(0.5);
    }
    let raw = f64::from(raw);
    let min = f64::from(range.min);
    let max = f64::from(range.max);
    let normalized = ((raw - min) / (max - min)).clamp(0.0, 1.0);
    Some(normalized as f32)
}

struct FieldSpec<'a> {
    field_id: u16,
    layer: u16,
    channel: u16,
    units: Option<&'a str>,
    bounds: WorldRect,
    width: u16,
    height: u16,
    opacity: f32,
    range: FieldRange,
    scale: FieldScale,
    derived: bool,
    tick: u64,
}

fn make_legend(spec: &FieldSpec<'_>, frame_tick: u64) -> FieldLegend {
    let units_owned = spec
        .units
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    FieldLegend {
        field_id: spec.field_id,
        layer: spec.layer,
        channel: spec.channel,
        units: units_owned,
        units_label: field_units_label(spec.units),
        range: spec.range,
        range_label: field_range_label(spec.range),
        scale: spec.scale,
        scale_label: field_scale_label(spec.scale),
        derived: spec.derived,
        tick: spec.tick,
        stale: spec.tick != frame_tick,
        palette_version: FIELD_PALETTE_VERSION,
        opacity: spec.opacity.clamp(0.0, 1.0),
        width: spec.width,
        height: spec.height,
    }
}

fn validate_field_geometry(
    spec: &FieldSpec<'_>,
    values_len: usize,
) -> Result<(usize, f32), FieldUnavailable> {
    let fail = |reason: FieldUnavailableReason| FieldUnavailable {
        field_id: spec.field_id,
        layer: spec.layer,
        reason,
    };
    if !spec.bounds.is_valid() {
        return Err(fail(FieldUnavailableReason::InvalidBounds));
    }
    if spec.width == 0 || spec.height == 0 {
        return Err(fail(FieldUnavailableReason::InvalidDimensions));
    }
    let expected = usize::from(spec.width) * usize::from(spec.height);
    if expected > MAX_FIELD_HEATMAP_PIXELS {
        return Err(fail(FieldUnavailableReason::TooLarge {
            width: spec.width,
            height: spec.height,
        }));
    }
    if values_len != expected {
        return Err(fail(FieldUnavailableReason::ValueCountMismatch {
            expected,
            actual: values_len,
        }));
    }
    if !spec.range.is_valid() {
        return Err(fail(FieldUnavailableReason::InvalidRange {
            min: spec.range.min,
            max: spec.range.max,
        }));
    }
    if spec.scale != FieldScale::Absolute {
        return Err(fail(FieldUnavailableReason::ReservedScale(spec.scale)));
    }
    if !spec.opacity.is_finite() || spec.opacity <= 0.0 {
        return Err(fail(FieldUnavailableReason::InvalidOpacity));
    }
    Ok((expected, spec.opacity.clamp(0.0, 1.0)))
}

fn raw_field_spec(layer: &RawFieldLayer) -> FieldSpec<'_> {
    FieldSpec {
        field_id: layer.field_id,
        layer: layer.layer,
        channel: layer.channel,
        units: layer.units.as_deref(),
        bounds: layer.bounds,
        width: layer.width,
        height: layer.height,
        opacity: layer.opacity,
        range: layer.range,
        scale: layer.scale,
        derived: layer.derived,
        tick: layer.tick,
    }
}

fn render_field_spec(layer: &RenderFieldLayer) -> FieldSpec<'_> {
    FieldSpec {
        field_id: layer.field_id,
        layer: layer.layer,
        channel: layer.channel,
        units: Some(layer.units.as_str()),
        bounds: layer.bounds,
        width: layer.width,
        height: layer.height,
        opacity: layer.opacity,
        range: layer.range,
        scale: layer.scale,
        derived: layer.derived,
        tick: layer.tick,
    }
}

/// Builds a CPU heatmap from raw Q16.16 samples using the Absolute scale and
/// the layer's raw range.
pub fn build_raw_field_heatmap(
    layer: &RawFieldLayer,
    frame_tick: u64,
) -> Result<FieldHeatmap, FieldUnavailable> {
    let spec = raw_field_spec(layer);
    let (expected, opacity) = validate_field_geometry(&spec, layer.values_q16_16.len())?;
    let alpha = (opacity * 255.0).round().clamp(0.0, 255.0) as u8;
    let mut rgba = Vec::with_capacity(expected * 4);
    // Field rows start at world y=0. Image rows start at the top (max y).
    for &raw in layer
        .values_q16_16
        .rchunks_exact(usize::from(layer.width))
        .flatten()
    {
        let Some(u) = normalize_absolute(raw, layer.range) else {
            return Err(FieldUnavailable {
                field_id: layer.field_id,
                layer: layer.layer,
                reason: FieldUnavailableReason::InvalidRange {
                    min: layer.range.min,
                    max: layer.range.max,
                },
            });
        };
        let color = field_ramp_color(u);
        rgba.extend_from_slice(&[color.r, color.g, color.b, alpha]);
    }
    let legend = make_legend(&spec, frame_tick);
    Ok(FieldHeatmap {
        legend,
        width: layer.width,
        height: layer.height,
        rgba,
    })
}

/// A validated field borrowing its source. Planning never allocates pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedRenderField<'a> {
    source: &'a RenderFieldLayer,
    pub legend: FieldLegend,
}

impl<'a> PlannedRenderField<'a> {
    fn new(source: &'a RenderFieldLayer, frame_tick: u64) -> Result<Self, FieldUnavailable> {
        let spec = render_field_spec(source);
        validate_field_geometry(&spec, source.values.len())?;
        Ok(Self {
            source,
            legend: make_legend(&spec, frame_tick),
        })
    }

    pub fn source(&self) -> &'a RenderFieldLayer {
        self.source
    }

    /// Top row first, with straight alpha, for a BGRA8 texture upload.
    pub fn bgra8(&self) -> Vec<u8> {
        self.pixels::<true>()
    }

    fn pixels<const BGRA: bool>(&self) -> Vec<u8> {
        static RAMP: std::sync::LazyLock<[Rgb8; 256]> = std::sync::LazyLock::new(|| {
            std::array::from_fn(|value| field_ramp_color(value as f32 / 255.0))
        });
        let ramp = &*RAMP;
        let alpha = (self.legend.opacity * 255.0).round() as u8;
        let mut pixels = Vec::with_capacity(self.source.values.len() * 4);
        // Reverse whole rows, preserving the left-to-right order within each.
        for &value in self
            .source
            .values
            .rchunks_exact(usize::from(self.source.width))
            .flatten()
        {
            let color = ramp[usize::from(value)];
            let pixel = if BGRA {
                [color.b, color.g, color.r, alpha]
            } else {
                [color.r, color.g, color.b, alpha]
            };
            pixels.extend_from_slice(&pixel);
        }
        pixels
    }

    fn into_heatmap(self) -> FieldHeatmap {
        FieldHeatmap {
            rgba: self.pixels::<false>(),
            width: self.source.width,
            height: self.source.height,
            legend: self.legend,
        }
    }
}

/// Builds a CPU heatmap from an already-normalized [`RenderFieldLayer`].
///
/// The source snapshot contract stores `values` as normalized `0..=255`
/// intensities; metadata (`range`, `units`, `scale`, `derived`, `tick`) is
/// still validated and carried into the legend. Reserved scales are rejected.
pub fn build_render_field_heatmap(
    layer: &RenderFieldLayer,
    frame_tick: u64,
) -> Result<FieldHeatmap, FieldUnavailable> {
    Ok(PlannedRenderField::new(layer, frame_tick)?.into_heatmap())
}

/// Plans up to `max_layers` (clamped to 1..=2) raw field overlays.
///
/// Layers are processed in deterministic `(field_id, layer, id)` order so the
/// active selection does not depend on input iteration order.
pub fn build_field_overlays_raw(
    layers: &[RawFieldLayer],
    frame_tick: u64,
    max_layers: usize,
) -> FieldOverlayPlan {
    let max_layers = max_layers.clamp(MIN_FIELD_OVERLAY_LAYERS, MAX_FIELD_OVERLAY_LAYERS);
    let mut order: Vec<usize> = (0..layers.len()).collect();
    order.sort_by_key(|&index| {
        (
            layers[index].field_id,
            layers[index].layer,
            layers[index].id,
        )
    });
    let mut active = Vec::new();
    let mut unavailable = Vec::new();
    let mut skipped_due_to_limit = Vec::new();
    for index in order {
        let layer = &layers[index];
        // Keep invalid layers distinguishable from skipped valid layers
        // without allocating an image that cannot be displayed.
        if active.len() == max_layers {
            match validate_field_geometry(&raw_field_spec(layer), layer.values_q16_16.len()) {
                Ok(_) => skipped_due_to_limit.push((layer.field_id, layer.layer)),
                Err(reason) => unavailable.push(reason),
            }
            continue;
        }
        match build_raw_field_heatmap(layer, frame_tick) {
            Ok(heatmap) => active.push(heatmap),
            Err(reason) => unavailable.push(reason),
        }
    }
    FieldOverlayPlan {
        active,
        unavailable,
        skipped_due_to_limit,
        max_layers,
        requested_layers: layers.len(),
    }
}

/// Validates and selects normalized overlays without cloning the layer data or
/// generating a heatmap. Both the HUD and viewport use the same ordering.
pub fn plan_render_field_overlays<'a>(
    layers: impl IntoIterator<Item = &'a RenderFieldLayer>,
    frame_tick: u64,
    max_layers: usize,
) -> FieldOverlayPlan<PlannedRenderField<'a>> {
    let max_layers = max_layers.clamp(MIN_FIELD_OVERLAY_LAYERS, MAX_FIELD_OVERLAY_LAYERS);
    let mut order: Vec<_> = layers.into_iter().collect();
    order.sort_by_key(|layer| (layer.field_id, layer.layer, layer.id));
    let requested_layers = order.len();
    let mut active = Vec::new();
    let mut unavailable = Vec::new();
    let mut skipped_due_to_limit = Vec::new();
    for layer in order {
        match PlannedRenderField::new(layer, frame_tick) {
            Ok(field) if active.len() < max_layers => active.push(field),
            Ok(_) => skipped_due_to_limit.push((layer.field_id, layer.layer)),
            Err(reason) => unavailable.push(reason),
        }
    }
    FieldOverlayPlan {
        active,
        unavailable,
        skipped_due_to_limit,
        max_layers,
        requested_layers,
    }
}

/// Builds top-row-first RGBA images for the selected normalized overlays.
pub fn build_field_overlays_from_render_layers(
    layers: &[RenderFieldLayer],
    frame_tick: u64,
    max_layers: usize,
) -> FieldOverlayPlan {
    let plan = plan_render_field_overlays(layers, frame_tick, max_layers);
    FieldOverlayPlan {
        active: plan
            .active
            .into_iter()
            .map(PlannedRenderField::into_heatmap)
            .collect(),
        unavailable: plan.unavailable,
        skipped_due_to_limit: plan.skipped_due_to_limit,
        max_layers: plan.max_layers,
        requested_layers: plan.requested_layers,
    }
}
