//! Ephemeral execution plan for deterministic CPU scheduling.
//!
//! `ExecutionRuntime` is deliberately separate from `SimConfig`: workers,
//! chunking and scheduling are placement details and never affect simulation
//! state, `state_hash`, checkpoints, replay payloads or protocol DTOs.

use crate::error::SimError;

/// Runtime execution plan for deterministic multi-threaded phases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionRuntime {
    /// Requested worker threads (`>= 1`; `1` keeps the in-thread path).
    pub workers: u32,
    /// Canonical work chunk size in cells (`>= 1`), used as the parallel
    /// scheduling granularity. Results are merged in canonical `CellId`
    /// order, so chunking never changes simulation semantics.
    pub chunk_size: u32,
}

impl Default for ExecutionRuntime {
    fn default() -> Self {
        Self {
            workers: 1,
            chunk_size: 64,
        }
    }
}

impl ExecutionRuntime {
    /// Creates a validated execution plan.
    pub fn new(workers: u32, chunk_size: u32) -> Result<Self, SimError> {
        let runtime = Self {
            workers,
            chunk_size,
        };
        runtime.validate()?;
        Ok(runtime)
    }

    /// Validates positive worker and chunk counts.
    pub fn validate(&self) -> Result<(), SimError> {
        if self.workers == 0 {
            return Err(SimError::Invariant("execution workers must be positive"));
        }
        if self.chunk_size == 0 {
            return Err(SimError::Invariant("execution chunk size must be positive"));
        }
        Ok(())
    }

    /// True when more than one worker was requested.
    pub const fn is_parallel(&self) -> bool {
        self.workers > 1
    }
}
