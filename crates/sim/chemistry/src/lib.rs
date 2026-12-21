//! Vitagene chemistry: deterministic diffusion, advection, decay, and
//! conservation auditing over world field grids.
//!
//! Authoritative state is fixed-point (`Fx`) and all updates are deterministic
//! and double-buffered. No organism or species behavior lives here.

#![forbid(unsafe_code)]

mod config;
mod report;
mod system;

pub use config::{ChemistryConfig, ChemistryError};
pub use report::{ChannelAudit, MAX_EXTRA_SIGNAL_CHANNELS, SignalChannelAudit, StepReport};
#[cfg(feature = "virtual-cluster")]
pub use system::regions;
pub use system::{Chemistry, update_fields, update_fields_checked};
