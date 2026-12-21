//! GeneVM execution engine, breakpoints, tick reports and single-step API.

mod engine;
mod helpers;
mod types;

pub use engine::GeneVm;
pub use types::{BreakCondition, Breakpoint, StepOutcome, StopReason, TickReport, TickSummary};

#[cfg(test)]
#[path = "../tests/unit/vm.rs"]
mod summary_tests;
