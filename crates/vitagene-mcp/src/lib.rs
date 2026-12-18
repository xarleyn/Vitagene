//! Vitagene read-only local headless MCP adapter.
//!
//! The crate exposes a stdio MCP server (JSON-RPC 2.0 through the official
//! `rmcp` SDK, pinned to `3.16.0`) over an in-process, paused, deterministic
//! headless world owned by `vitagene-scheduler::SimHost`. It constructs only
//! `SimQueryV1` requests and never mutates the world.
#![forbid(unsafe_code)]

pub mod adapter;
pub mod args;
pub mod error;
pub mod formats;
pub mod host;
pub mod launch;
pub mod limits;
pub mod resources;
pub mod server;
pub mod tools;

pub use adapter::Adapter;
pub use host::WorldGateway;
pub use launch::build_gateway;
pub use server::VitageneMcpServer;
