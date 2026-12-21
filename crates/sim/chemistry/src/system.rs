//! Deterministic, mass-conserving field update system.
//!
//! One update step combines three double-buffered passes over the chunked
//! world grid:
//!
//! 1. **Diffusion** — pairwise flux exchange across right/down cell edges
//!    (`rate * (a - b) / 4` per edge). Every flux is subtracted from one cell
//!    and added to the other, so the total is conserved exactly.
//! 2. **Advection** (optional) — upwind pairwise flux across the same edges
//!    driven by the world flow field and scaled by `advection_strength`. Every
//!    flux is again applied symmetrically, so mass is conserved exactly.
//! 3. **Decay** — removes a fixed-point fraction of positive cell values and
//!    records the removed amount in the sink ledger.
//!
//! Diffusion and advection deltas are accumulated into the next buffer from
//! the immutable current buffer (Jacobi style); decay is applied to the next
//! buffer before the buffers are swapped.

mod driver;
mod passes;
#[cfg(feature = "virtual-cluster")]
pub mod regions;
mod update;

pub use driver::Chemistry;
pub use update::{update_fields, update_fields_checked};

#[cfg(test)]
#[path = "../tests/unit/system.rs"]
mod tests;
