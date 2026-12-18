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
pub mod camera;
pub mod frame;
pub mod math;
pub mod picking;
pub mod snapshot;

pub use atlas::{
    GLOW_PALETTE, GLOW_TILE_PX, GlowAtlasSpec, Rgb8, adler32, crc32, encode_png_rgba,
    glow_atlas_png, glow_atlas_rgba,
};
pub use camera::{Camera, MAX_ZOOM, MIN_ZOOM, ZOOM_STEP_FACTOR};
pub use frame::{
    BondInstance, CellInstance, FieldLayerView, LOD_HYSTERESIS_RATIO, LodConfig, LodCounts,
    LodLevel, LodState, LodTier, PALETTE_SLOTS, TARGET_LOD_THRESHOLDS_PX, TargetLodConfig,
    ViewFrame, build_view_frame, build_view_frame_interpolated,
    build_view_frame_interpolated_with_lod_state, build_view_frame_with_lod_state,
};
pub use math::{
    FIXED_FRAC_BITS, FIXED_ONE, ScreenRect, Vec2, ViewSize, WorldRect, fixed_from_f32,
    fixed_to_f32, lerp_f32,
};
pub use picking::{PickHit, PickingIndex};
pub use snapshot::{
    FieldRange, FieldScale, RenderBond, RenderCell, RenderFieldLayer, WorldSnapshot,
    WorldSnapshotLike,
};
