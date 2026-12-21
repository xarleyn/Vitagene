//! Vitagene render subsystem: UI-agnostic world viewport preparation.
//!
//! This crate turns simulation snapshots into deterministic, screen-space draw
//! lists for the world viewport. It **never** depends on GPUI or the
//! simulation crates' internals: `apps/desktop` consumes [`ViewFrame`] and
//! paints it with GPUI primitives.
//!
//! Pipeline:
//! 1. [`WorldSnapshotLike`] supplies cells, bonds and field layers in Q16.16.
//! 2. [`Camera`] maps world units (y up) to screen pixels (y down).
//! 3. [`build_view_frame`] / [`build_view_frame_interpolated`] cull against the
//!    viewport, classify LOD tiers, interpolate between snapshots, and produce
//!    sorted [`CellInstance`] / [`BondInstance`] lists plus a CPU
//!    [`PickingIndex`].
//! 4. [`glow_atlas_rgba`] / [`glow_atlas_png`] generate the soft glow sprite
//!    atlas used by the GPUI-native renderer (stage A of ADR-0004).

#![forbid(unsafe_code)]

pub mod atlas;
pub mod bond_visual;
pub mod camera;
pub mod field_overlay;
pub mod frame;
pub mod fx;
pub mod math;
pub mod membrane;
pub mod phenotype_visual;
pub mod picking;
pub mod preview;
pub mod preview_cache;
pub mod snapshot;
pub mod visual_modes;

pub use atlas::{
    GLOW_PALETTE, GLOW_TILE_PX, GlowAtlasSpec, Rgb8, adler32, crc32, encode_png_rgba,
    glow_atlas_png, glow_atlas_rgba,
};
pub use bond_visual::{
    BondOverlayAvailability, arrowhead_points, bond_overlay_availability, bond_tension_ratio,
    directional_chevron_points, signal_pulse_point,
};
pub use camera::{Camera, MAX_ZOOM, MIN_ZOOM, ZOOM_STEP_FACTOR};
pub use field_overlay::{
    FIELD_PALETTE_VERSION, FieldHeatmap, FieldLegend, FieldOverlayPlan, FieldUnavailable,
    FieldUnavailableReason, MAX_FIELD_HEATMAP_PIXELS, MAX_FIELD_OVERLAY_LAYERS,
    MIN_FIELD_OVERLAY_LAYERS, RawFieldLayer, build_field_overlays_from_render_layers,
    build_field_overlays_raw, build_raw_field_heatmap, build_render_field_heatmap,
    field_ramp_color, field_range_label, field_scale_label, field_units_label, normalize_absolute,
};
pub use frame::{
    BondInstance, CellInstance, FieldLayerView, LOD_HYSTERESIS_RATIO, LodConfig, LodCounts,
    LodLevel, LodState, LodTier, PALETTE_SLOTS, TARGET_LOD_THRESHOLDS_PX, TargetLodConfig,
    ViewFrame, build_view_frame, build_view_frame_interpolated,
    build_view_frame_interpolated_with_lod_state, build_view_frame_interpolated_with_topology,
    build_view_frame_with_lod_state,
};
pub use math::{
    FIXED_FRAC_BITS, FIXED_ONE, ScreenRect, Vec2, ViewSize, WorldRect, fixed_from_f32,
    fixed_to_f32, lerp_f32,
};
pub use phenotype_visual::{
    CellPhenotypeInstance, CellWallShape, LOD_MIN_SHAPE_PX, PHENOTYPE_PALETTE_VERSION,
    PhenotypeLoci, PhenotypeShapeDetail, PhenotypeVisual, WALL_THICKNESS_MAX_RATIO,
    WALL_THICKNESS_MIN_RATIO, phenotype_boundary, phenotype_rgb8, q0_16_to_q16,
};
pub use picking::{PickHit, PickingIndex};
pub use preview::PREVIEW_DEFAULT_CACHE_CAPACITY;
pub use preview::{
    PREVIEW_DEFAULT_CACHE_CAPACITY as PREVIEW_CACHE_DEFAULT_CAPACITY, PREVIEW_DEFAULT_GAP_PX,
    PREVIEW_MIN_HIT_PX, PREVIEW_PALETTE_VERSION, PREVIEW_SIZE_MAX_PX, PREVIEW_SIZE_MIN_PX,
    PREVIEW_SIZES_PX, PreviewDescription, PreviewKey, PreviewLayout, PreviewLod, PreviewPattern,
    PreviewPigmentCast, PreviewRaster, PreviewRect, PreviewTheme, describe_preview, render_preview,
    render_preview_optional, sanitize_preview_size, sanitize_preview_visual,
};
pub use preview_cache::{PreviewAtlas, PreviewBatchStats, PreviewCache, PreviewCacheStats};
pub use snapshot::{
    FieldRange, FieldScale, RenderBond, RenderCell, RenderFieldLayer, WorldSnapshot,
    WorldSnapshotLike,
};
pub use visual_modes::{
    CELL_PALETTE_VERSION, CellColorMode, CellLifecycleStatus, CellVisualInput, CellVisualStyle,
    DAMAGE_MILD_MAX, DAMAGE_PRONOUNCED_MAX, DamageSeverity, ObservedBehavior, VisualPattern,
    compute_cell_visual, contains_role_class_label, damage_fraction_from_integrity,
    digest_short_hex, energy_fraction, genome_color, genome_palette_slot, stable_visual_hash,
};
