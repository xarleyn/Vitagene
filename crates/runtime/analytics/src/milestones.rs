//! Milestone detectors with snapshot-friendly persisted state.
//!
//! Detectors only consume explicit observations and emit data (`MilestoneEvent`);
//! they never write files or mutate the simulation. `DetectorState` holds all
//! high-water marks, rolling baselines, cooldowns, caps, episode state and
//! once-only flags so a reload cannot duplicate already-emitted milestones.

mod detector;
mod helpers;
mod state;
mod types;

pub use detector::MilestoneDetector;
pub use state::*;
pub use types::*;

#[cfg(test)]
#[path = "../tests/unit/milestones.rs"]
mod tests;
