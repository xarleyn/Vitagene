//! Typed errors of the deterministic scheduler.

use vitagene_cell::CellError;
use vitagene_chemistry::ChemistryError;
use vitagene_core::GenomeId;
use vitagene_evolution::EvolutionError;
use vitagene_genome::AsmError;
use vitagene_genome::GenomeError;
use vitagene_genome::store::StoreError;
use vitagene_lineage::LineageError;
use vitagene_metabolism::{CatalogError, MetabolismConfigError};
use vitagene_morphogenesis::MorphogenesisError;
use vitagene_physics::PhysicsError;
use vitagene_protocol::ProtocolError;
use vitagene_replay::ReplayError;
use vitagene_world::WorldError;

/// Fatal errors returned while constructing or stepping a [`crate::Simulation`].
///
/// Per-cell action/metabolic rejections are not fatal; they are counted and
/// observable through [`crate::SimCounters`]. Variants here indicate invalid
/// configuration, violated internal invariants, or a subsystem fatal error.
#[derive(Debug, thiserror::Error)]
pub enum SimError {
    /// External VM worker pool failed to complete the submitted batch.
    #[cfg(feature = "virtual-cluster")]
    #[error("VM transport error: {0}")]
    VmTransport(String),
    /// The virtual cluster stopped at a failed worker barrier.
    #[cfg(feature = "virtual-cluster")]
    #[error("{0}")]
    VirtualCluster(Box<crate::virtual_cluster::DivergenceV1>),
    /// Invalid simulation configuration.
    #[error("invalid simulation config: {0}")]
    Config(#[from] crate::SimConfigError),
    /// World construction or spatial-index error.
    #[error("world error: {0}")]
    World(#[from] WorldError),
    /// Chemistry fatal error.
    #[error("chemistry error: {0}")]
    Chemistry(#[from] ChemistryError),
    /// Chemistry reported a non-conserved field update.
    #[error("chemistry field conservation violated at tick {tick}: imbalance {imbalance_raw} raw")]
    ChemistryNotConserved {
        /// Tick of the failing step.
        tick: vitagene_core::Tick,
        /// Maximum absolute channel imbalance in raw units.
        imbalance_raw: i64,
    },
    /// Assembly error while loading a founder genome.
    #[error("genome assembly error: {0}")]
    Asm(#[from] AsmError),
    /// Canonical genome decoding/validation error.
    #[error("genome error: {0}")]
    Genome(#[from] GenomeError),
    /// Genome store error.
    #[error("genome store error: {0}")]
    GenomeStore(#[from] StoreError),
    /// Reaction catalog validation error against the configured metabolism capacities.
    #[error("reaction catalog error: {0}")]
    Catalog(#[from] CatalogError),
    /// Metabolism configuration error.
    #[error("metabolism config error: {0}")]
    MetabolismConfig(#[from] MetabolismConfigError),
    /// Cell lifecycle fatal error.
    #[error("cell error: {0}")]
    Cell(#[from] CellError),
    /// Physics fatal error.
    #[error("physics error: {0}")]
    Physics(#[from] PhysicsError),
    /// Morphogenesis fatal error.
    #[error("morphogenesis error: {0}")]
    Morphogenesis(#[from] MorphogenesisError),
    /// Lineage graph error.
    #[error("lineage error: {0}")]
    Lineage(#[from] LineageError),
    /// Evolution/reproduction error.
    #[error("evolution error: {0}")]
    Evolution(#[from] EvolutionError),
    /// Replay journal error.
    #[error("replay error: {0}")]
    Replay(#[from] ReplayError),
    /// Protocol frame construction/validation error.
    #[error("protocol error: {0}")]
    Protocol(#[from] ProtocolError),
    /// Snapshot encoding/decoding/invariant validation failed.
    #[error("snapshot error: {0}")]
    Snapshot(String),
    /// Genome handle is not interned in the simulation store.
    #[error("genome {0} is not interned")]
    MissingGenome(GenomeId),
    /// Cell id vanished unexpectedly.
    #[error("cell {0} is missing")]
    MissingCell(vitagene_core::CellId),
    /// Integer tick counter overflow.
    #[error("tick counter overflow")]
    TickOverflow,
    /// Integer overflow in an audit accumulator or field pool.
    #[error("integer overflow in {0}")]
    Overflow(&'static str),
    /// Internal invariant violation.
    #[error("internal invariant violated: {0}")]
    Invariant(&'static str),
}
