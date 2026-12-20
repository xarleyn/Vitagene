//! `ViewFrame`: the UI-agnostic output of the render pipeline.
//!
//! [`build_view_frame`] converts a [`WorldSnapshotLike`] plus a [`Camera`] into
//! screen-space, LOD-classified, culled, deterministically ordered draw lists
//! and a CPU picking index. [`build_view_frame_interpolated`] additionally
//! blends positions/radii/energy between a previous and a current snapshot.
//!
//! No GPUI types appear here; `apps/desktop` only consumes `ViewFrame`.

mod build;
mod lod;
pub(crate) mod topology;
mod view;

pub use build::{
    build_view_frame, build_view_frame_interpolated, build_view_frame_interpolated_with_lod_state,
    build_view_frame_interpolated_with_topology, build_view_frame_with_lod_state, raw_to_world,
};
pub use lod::{
    LOD_HYSTERESIS_RATIO, LodConfig, LodCounts, LodLevel, LodState, LodTier, PALETTE_SLOTS,
    TARGET_LOD_THRESHOLDS_PX, TargetLodConfig,
};
pub use view::{BondInstance, CellInstance, FieldLayerView, ViewFrame};

#[cfg(test)]
#[path = "../tests/unit/frame.rs"]
mod tests;
