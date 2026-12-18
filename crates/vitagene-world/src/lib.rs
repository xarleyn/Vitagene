//! Vitagene world state: chunks, field buffers, flow field, and spatial index.
//!
//! All authoritative coordinates, field values, and flow vectors use Q16.16
//! fixed point from `vitagene-core`. The crate is headless and contains no
//! species or organism behavior types.

#![forbid(unsafe_code)]

mod config;
mod field;
mod spatial;
mod world;

pub use config::{
    Boundary, ChunkCells, ChunkIter, ChunkRect, DEFAULT_CHUNK_SIZE, DEFAULT_HEIGHT_CELLS,
    DEFAULT_WIDTH_CELLS, MAX_SPATIAL_BUCKETS, WorldConfig, WorldConfigError, min_image_delta,
};
pub use field::{
    FieldChannel, FieldError, FieldStorage, FlowField, MATTER_CHANNEL_COUNT, MATTER_CHANNELS,
    NON_MATTER_CHANNEL_COUNT, NON_MATTER_CHANNELS,
};
pub use spatial::{SpatialError, SpatialIndex};
pub use world::{World, WorldError};
