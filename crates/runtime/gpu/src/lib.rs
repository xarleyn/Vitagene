//! Vitagene gpu subsystem.
//!
//! The crate is headless: it owns an offscreen `wgpu` device and never touches
//! windowing or UI crates. The gradient and instanced-cell examples share
//! the same synchronous path to a CPU BGRA8 frame.
#![forbid(unsafe_code)]

pub mod offscreen;

pub use offscreen::{
    FramePixelFormat, OffscreenError, OffscreenRenderer, RenderedFrame, SWIZZLE_NOTE,
};
