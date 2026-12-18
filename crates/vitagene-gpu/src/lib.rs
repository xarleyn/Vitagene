//! Vitagene gpu subsystem.
//!
//! The crate is headless: it owns an offscreen `wgpu` device and never touches
//! windowing or UI crates. The current spike renders a test frame offscreen,
//! reads it back to CPU memory in the BGRA8 layout expected by
//! `gpui::RenderImage`, and exposes the readback path for measurement.
#![forbid(unsafe_code)]

pub mod offscreen;

pub use offscreen::{
    FramePixelFormat, OffscreenError, OffscreenRenderer, RenderedFrame, SWIZZLE_NOTE,
};
