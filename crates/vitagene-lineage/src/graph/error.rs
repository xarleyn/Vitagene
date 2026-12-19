use vitagene_core::GenomeId;

use crate::mutation::{LineageEventId, MutationKind};

/// Maximum number of vertical inheritance parents supported by one record.
pub const MAX_PARENTS: usize = 2;
/// Maximum number of non-vertical (HGT/injection) provenance edges per record.
pub const MAX_NON_VERTICAL_PARENTS: usize = 2;

/// Errors returned when building or validating a lineage graph.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LineageError {
    /// A genome with the same identifier is already registered.
    #[error("genome {0} is already registered in the lineage graph")]
    DuplicateGenome(GenomeId),
    /// An event with the same identifier is already registered.
    #[error("lineage event {0} is already registered")]
    DuplicateEvent(LineageEventId),
    /// A parent genome is not registered.
    #[error("parent genome {0} is unknown")]
    UnknownParent(GenomeId),
    /// A genome cannot list itself as a parent.
    #[error("genome {genome} cannot be its own parent")]
    SelfParent {
        /// Genome that attempted to parent itself.
        genome: GenomeId,
    },
    /// A parent is listed more than once.
    #[error("genome {genome} lists parent {parent} more than once")]
    DuplicateParent {
        /// Child genome.
        genome: GenomeId,
        /// Repeated parent.
        parent: GenomeId,
    },
    /// A record has an unsupported number of vertical parents.
    #[error("genome {genome} has {count} vertical parents; expected at most {max}")]
    InvalidParentCount {
        /// Genome with the invalid parent count.
        genome: GenomeId,
        /// Supplied parent count.
        count: usize,
        /// Maximum supported parent count.
        max: usize,
    },
    /// A record has an unsupported number of non-vertical provenance edges.
    #[error("genome {genome} has {count} non-vertical edges; expected at most {max}")]
    TooManyNonVerticalEdges {
        /// Genome with the invalid edge count.
        genome: GenomeId,
        /// Supplied non-vertical edge count.
        count: usize,
        /// Maximum supported non-vertical edge count.
        max: usize,
    },
    /// An edge's child does not match the owning record's genome.
    #[error("edge for genome {genome} has mismatched child {child}")]
    InvalidEdgeChild {
        /// Owning record genome.
        genome: GenomeId,
        /// Child identifier stored on the edge.
        child: GenomeId,
    },
    /// A mutation kind that requires parents was given none.
    #[error("genome {genome} ({kind}) requires at least one parent or provenance edge")]
    MissingParents {
        /// Genome with missing parents.
        genome: GenomeId,
        /// Mutation kind.
        kind: MutationKind,
    },
    /// An origin kind was given parents.
    #[error("origin genome {genome} ({kind}) must not have parents")]
    OriginWithParents {
        /// Origin genome.
        genome: GenomeId,
        /// Origin kind.
        kind: MutationKind,
    },
    /// An origin kind was passed to a non-origin insertion method.
    #[error("origin kind {kind} cannot be added as a mutation for genome {genome}")]
    OriginKindInMutation {
        /// Genome identifier.
        genome: GenomeId,
        /// Origin kind passed to an insertion method.
        kind: MutationKind,
    },
    /// Stored birth depth does not match the depth implied by the vertical edges.
    #[error("genome {genome} has birth depth {actual}, expected {expected}")]
    InvalidBirthDepth {
        /// Genome with the invalid depth.
        genome: GenomeId,
        /// Depth stored in the record.
        actual: u32,
        /// Depth computed from the vertical parents.
        expected: u32,
    },
    /// Birth depth would overflow `u32`.
    #[error("birth depth overflow for genome {0}")]
    DepthOverflow(GenomeId),
    /// Event identifier sequence would overflow `u64`.
    #[error("lineage event identifier overflow")]
    EventIdOverflow,
    /// A genome identifier is not registered.
    #[error("genome {0} is not registered in the lineage graph")]
    UnknownGenome(GenomeId),
    /// A cycle was detected while importing records.
    #[error("lineage cycle detected involving genome {genome}")]
    CycleDetected {
        /// Smallest genome identifier still unresolved in the cycle.
        genome: GenomeId,
    },
}
