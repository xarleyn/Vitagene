//! Vitagene read-only local headless MCP adapter.
//!
//! The crate exposes a stdio MCP server (JSON-RPC 2.0 through the official
//! `rmcp` SDK, pinned to `3.16.0`) over an in-process, paused, deterministic
//! headless world owned by `vitagene-scheduler::SimHost`. It constructs only
//! read-only `SimQueryV1` and v2.1 `SimV2QueryPayloadV1` requests and never
//! mutates the world. Opt-in sidecar v2 policy/quota governance is enforced
//! before any gateway call.
#![forbid(unsafe_code)]

#[allow(dead_code)]
#[path = "../../../../apps/headless/src/assets.rs"]
pub(crate) mod assets;
#[allow(dead_code)]
#[path = "../../../../apps/headless/src/scenario_json.rs"]
pub(crate) mod scenario_json;
#[allow(dead_code)]
#[path = "../../../../apps/headless/src/scenario_shared.rs"]
pub(crate) mod scenario_shared;

pub mod adapter;
pub mod args;
pub mod build_info;
pub mod control_tools;
pub mod desktop;
pub mod error;
pub mod events;
pub mod formats;
pub mod governance;
pub mod host;
pub mod lab;
pub mod launch;
pub mod limits;
pub mod resources;
pub mod server;
pub mod tools;
pub mod v2_formats;

pub use adapter::Adapter;
pub use governance::{GovernanceConfig, RateLimitPolicy};
pub use host::WorldGateway;
pub use lab::{ControlOptions, WorldSpec, build_control_world, spawn_built_world};
pub use launch::{build_gateway, build_gateway_with_progress};
pub use server::VitageneMcpServer;
